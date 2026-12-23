import type { ActionSpec, Bounds, PetRenderer, RenderContext, SkinManifest } from './types'
import { ACTION_IDLE_ID } from './types'
import type { RuntimePack, SpineRuntime } from './runtime-loader'
import { loadSpineRuntime } from './runtime-loader'
import { createCompat, joinUrl } from './spine-compat'
import type { SpineCompat } from './spine-compat'
import type { TextureSource } from './spine-atlas-mip'
import { hardenSpineCanvasRenderer, SEAM_OUTSET } from './spine-canvas-draw'

/** 自动适配时四周留白（每边 4%） */
const FIT_MARGIN = 0.96

/**
 * Spine 渲染适配器
 *
 * 支持 3.8 / 4.0 / 4.3（实测通过）。版本差异全部收敛在 spine-compat.ts，
 * 且以「能力探测」而非版本号分派 —— 4.0 的 API 介于 3.8 与 4.3 之间，
 * 按主版本号二分必然出错。本类只负责生命周期、动画调度与布局。
 *
 * 素材要求：
 *   - 骨骼：`.json`（文本）或 `.skel` / `.skel.bytes`（二进制）
 *   - 图集：与骨骼同目录、同名的 `.atlas`
 *   - 贴图：atlas 引用的 PNG，相对路径基于 atlas 所在目录
 */

type Dict = Record<string, unknown>

interface SpineSkeleton {
  x: number
  y: number
  scaleX: number
  scaleY: number
  data: {
    animations: { name: string; duration: number }[]
    /** 3.8 与 4.x 都有，用于按名查动画时长 */
    findAnimation(name: string): { duration: number } | null
  }
  findBone(name: string): unknown
}

interface SpineAnimationState {
  update(dt: number): void
  setAnimation(track: number, name: string, loop: boolean): unknown
  clearTracks(): void
}

interface SpineAnimationStateData {
  /** 可选：4.x 才有，3.8 缺这个方法是正常的，不要依赖 */
  getAnimation?(name: string): { duration: number } | null
}

interface SpineSkeletonJson {
  /** .json 传字符串；.skel 传 Uint8Array（ArrayBuffer 在 3.8/4.0 会崩） */
  readSkeletonData(data: string | ArrayBuffer | Uint8Array): unknown
}

interface SpineRendererLike {
  draw(skeleton: unknown): void
}

export interface SpineRendererOptions {
  /** 已导入的运行时包 */
  pack: RuntimePack
  /** 素材声明的期望主版本；与实际包不符时直接报错，避免花屏 */
  expectedMajor?: number
}

export class SpineRenderer implements PetRenderer {
  readonly type = 'spine' as const

  private ctx: RenderContext | null = null
  private manifest: SkinManifest | null = null
  private runtime: SpineRuntime | null = null
  private compat: SpineCompat | null = null

  private skeleton: SpineSkeleton | null = null
  private state: SpineAnimationState | null = null
  private stateData: SpineAnimationStateData | null = null
  private renderer: SpineRendererLike | null = null
  /** 图集各页贴图：按最终渲染比例换分辨率，消掉缩小时的抖动 */
  private textures: TextureSource[] = []
  /** 图集里最大的区域边长（图集像素）。用来把「骨骼单位」换算成「图集像素」 */
  private maxRegionSpan = 0
  /** 骨架本地包围盒高度（骨骼单位，不含 skeleton.scale）。缩放时不变的量 */
  private localBoundsHeight = 0

  private dpr = 1
  /** 复用的 2D 上下文：画布不变就一直有效 */
  private ctx2d: CanvasRenderingContext2D | null = null
  private canvasWidth = 0
  private canvasHeight = 0
  /**
   * 世界坐标（骨骼单位）→ 画布 CSS 像素的缩放与平移
   *
   * 只做在 2D 上下文变换上，**不写 `skeleton.scaleX/scaleY/x/y`**（原因见 applyTransform）。
   * 上下文里坐标已翻转 y（见 tick），所以 (viewTx, viewTy) 是翻转后坐标系里的平移。
   */
  private viewScale = 1
  private viewTx = 0
  private viewTy = 0

  private idleName = 'idle'
  private mixDuration = 0.25
  private lookAtEnabled = false
  /** NaN 包围盒只提示一次，避免每帧刷屏 */
  private warnedNaN = false
  /** 姿势已判坏（NaN）：停用动画、退回静态姿态，避免整块画面空白 */
  private poseBroken = false
  /** 包围盒自检节流计数（帧） */
  private poseCheckCountdown = 0

  private currentAction: string | null = null
  /** 一次性动作剩余时间；> 0 时不切随机动作 */
  private actionRemaining = 0
  private lookTarget: { x: number; y: number } | null = null

  constructor(private options: SpineRendererOptions) {}

  async load(manifest: SkinManifest, ctx: RenderContext): Promise<void> {
    this.ctx = ctx
    this.manifest = manifest
    // 换皮肤要重新判定：上一个素材坏掉不代表这一个也坏
    this.poseBroken = false
    this.warnedNaN = false
    this.poseCheckCountdown = 0

    const { pack, expectedMajor } = this.options
    if (expectedMajor !== undefined && expectedMajor !== pack.major) {
      const who = manifest.spineVersion ? `Spine ${manifest.spineVersion} 的素材` : `素材`
      throw new Error(
        `${who}需要 Spine ${expectedMajor}.x 运行时，当前选中的是 ${pack.version}。` +
          `请到「设置 → 渲染器」导入 Spine ${expectedMajor}.x 的运行时。`,
      )
    }

    this.runtime = await loadSpineRuntime(pack)
    this.compat = createCompat(this.runtime.ns, pack)

    const animation = manifest.animation
    this.idleName = animation?.idle ?? 'idle'
    this.mixDuration = animation?.transitionMix ?? 0.25
    this.lookAtEnabled = animation?.lookAt ?? false

    const base = manifest.assetDir ?? ctx.assetBase
    const entryUrl = joinUrl(base, manifest.entry)
    const dirUrl = entryUrl.slice(0, entryUrl.lastIndexOf('/') + 1)
    const atlasUrl = entryUrl.replace(/\.(json|skel|skel\.bytes|bytes)$/i, '.atlas')

    const atlasText = await fetchText(atlasUrl)
    this.maxRegionSpan = maxAtlasRegionSpan(atlasText)
    const loaded = await this.compat.createAtlas(atlasText, dirUrl, loadImage)
    this.textures = loaded.textures

    const skeletonData = await this.readSkeletonData(entryUrl, loaded.atlas)
    const ns = this.runtime.ns
    const Skeleton = requireCtor(ns, 'Skeleton')
    const AnimationState = requireCtor(ns, 'AnimationState')
    const AnimationStateData = requireCtor(ns, 'AnimationStateData')

    this.skeleton = new Skeleton(skeletonData) as SpineSkeleton
    this.stateData = new AnimationStateData(skeletonData) as SpineAnimationStateData
    this.state = new AnimationState(this.stateData) as SpineAnimationState

    this.compat.resetPose(this.skeleton)

    const ctx2d = ctx.canvas.getContext('2d')
    if (!ctx2d) throw new Error('无法获取 Canvas 2D 上下文')
    this.ctx2d = ctx2d
    // 预降采样后的贴图几乎总是 1:1 采样，这里再让浏览器用最好的插值收尾
    ctx2d.imageSmoothingEnabled = true
    ctx2d.imageSmoothingQuality = 'high'
    this.renderer = this.compat.createCanvasRenderer(ctx2d) as SpineRendererLike

    // 必须开三角形渲染：现代素材（含本项目的游戏导出素材）几乎全是 MeshAttachment，
    // 默认的 drawImages 只处理 RegionAttachment，会把整个角色跳过，表现为「加载成功但画布全空」。
    ;(this.renderer as { triangleRendering?: boolean }).triangleRendering = true

    // 接管三角形绘制：修掉官方实现里「粘 globalAlpha」「忽略混合模式」「三角形缝」三个问题，
    // 详见 spine-canvas-draw.ts。运行时结构不符时保持官方实现，不影响出图。
    // 三角形裁剪外扩量按「0.5 CSS 像素」折算到骨骼单位：缩放现在由画布变换完成，
    // 直接写死 0.5 骨骼单位会在小缩放（0.25×）下只剩 0.13px，闭缝失效。
    const outsetFor = (): number => SEAM_OUTSET / this.viewScale
    if (!hardenSpineCanvasRenderer(this.renderer, ns, outsetFor)) {
      console.warn(`[spine] 运行时 ${pack.version} 未暴露三角形绘制内部方法，画质加固跳过`)
    }

    // canvas 缓冲区尺寸必须在这里建立。
    // 调用方习惯在 load() 之前先 resize()，但那时 ctx 还没绑定，resize 会提前返回，
    // 缓冲区就停在 HTML 默认的 300×150，随后被 CSS 拉伸到 320×320（垂直放大 2.1 倍），
    // 表现为「角色变形、位置偏下、底部被裁」。所以尺寸的最终落点放在 load 内部。
    this.resize(
      ctx.canvas.clientWidth || 320,
      ctx.canvas.clientHeight || 320,
      ctx.dpr || window.devicePixelRatio || 1,
    )

    // 待机可能不存在（素材动画命名各异），退化为第一个动画
    const first = this.skeleton.data.animations[0]?.name
    const idle = this.findAnimation(this.idleName) ? this.idleName : first
    if (idle) {
      this.state.setAnimation(0, idle, true)
      this.currentAction = idle
      // 先落地待机首帧再摆放：包围盒按「用户实际看到的姿态」算。
      // 用 setup pose 算，在坐姿 / 侧躺 / 带位移的素材上会偏出一大截。
      // update(0) 只把 track 初始化到 0 秒，姿势要再 apply 一次才会写到骨骼上。
      this.state.update(0)
      this.compat.applyState(this.state, this.skeleton)
      this.compat.updateWorldTransform(this.skeleton)
    }

    // 首帧就自检：坏素材不该等到第一次 tick 才发现，那时已经按 NaN 摆过位了
    this.guardPose()

    this.applyTransform()
    this.syncTextureScale()
  }

  private async readSkeletonData(entryUrl: string, atlas: unknown): Promise<unknown> {
    const ns = this.runtime!.ns
    const attachmentLoader = this.compat!.createAttachmentLoader(atlas)
    const res = await fetch(entryUrl)
    if (!res.ok) {
      throw new Error(`骨骼文件加载失败 (${res.status})：${entryUrl}`)
    }

    if (/\.json$/i.test(entryUrl)) {
      const SkeletonJson = requireCtor(ns, 'SkeletonJson')
      const parser = new SkeletonJson(attachmentLoader) as SpineSkeletonJson
      return parser.readSkeletonData(await res.text())
    }

    const SkeletonBinary = requireCtor(ns, 'SkeletonBinary')
    const parser = new SkeletonBinary(attachmentLoader) as SpineSkeletonJson
    // 必须传 Uint8Array 而不是 ArrayBuffer：
    // 3.8 / 4.0 的 BinaryInput 是 new DataView(data.buffer)，收到 ArrayBuffer 时
    // .buffer 为 undefined，报「First argument to DataView constructor must be an ArrayBuffer」。
    // 4.3 写成了 `data instanceof ArrayBuffer ? data : data.buffer`，两者都吃。
    // 传 Uint8Array 是三个版本唯一都正确的方式。
    return parser.readSkeletonData(new Uint8Array(await res.arrayBuffer()))
  }

  /**
   * 摆放骨架
   *
   * **缩放和定位一律做在 2D 上下文的变换上，绝不写 `skeleton.scaleX/scaleY/x/y`。**
   * 实测（3.8.75 运行时 + 某 4.1 降级素材）：只要 `skeleton.scaleX/scaleY != 1`，
   * 带 `noScale` 的骨骼在 3.8 约束链（IK）里会被按未缩放的骨骼长度计算 —— 双腿被折弯、
   * 整个人「蹲下去」，看起来像降级把素材搞坏了，实际降级数据与 3.8 运行时单独跑都正常。
   * 负 scaleY 更糟：`noRotationOrReflection` 骨骼整条链翻转（头发立起来）。
   * 世界单位保持 1:1，姿势就与 Spine 编辑器 / 官方播放器完全一致，各版本运行时都不受缩放影响。
   *
   * 两种情况：
   *   - manifest 给了 scale：按「骨架原点 = 锚点」定位，便于逐像素精调
   *   - 没给 scale（默认）：按包围盒自动适配，居中 + 底对齐
   */
  private applyTransform(): void {
    const skeleton = this.skeleton
    const compat = this.compat
    if (!skeleton || !compat) return

    // 骨骼空间永远 1:1（也清掉旧状态可能留下的缩放/位移）
    skeleton.scaleX = 1
    skeleton.scaleY = 1
    skeleton.x = 0
    skeleton.y = 0
    compat.updateWorldTransform(skeleton)

    const box = compat.bounds(skeleton)
    this.localBoundsHeight = box.height

    const spec = this.manifest?.render
    const anchor = spec?.anchor ?? { x: 0.5, y: 1 }
    const offset = spec?.offset ?? { x: 0, y: 0 }
    const manualScale = spec?.scale

    let scale: number
    let tx: number
    let ty: number
    if (manualScale !== undefined) {
      // 画布翻转后：世界原点画在屏幕 (W*ax + ox, H*ay + oy)，
      // 与旧实现逐像素一致（旧实现改的是 skeleton.x/y，现在改成上下文平移）。
      scale = manualScale
      tx = this.canvasWidth * anchor.x + offset.x
      ty = this.canvasHeight * (1 - anchor.y) - offset.y
    } else {
      // 默认：包围盒的 (anchor.x, anchor.y) 落在画布 (anchor.x, anchor.y)（与 StaticImageRenderer 一致）
      const fit =
        box.width > 0 && box.height > 0
          ? Math.min(
              (this.canvasWidth * FIT_MARGIN) / box.width,
              (this.canvasHeight * FIT_MARGIN) / box.height,
            )
          : 1
      scale = Number.isFinite(fit) && fit > 0 ? fit : 1
      tx = this.canvasWidth * anchor.x + offset.x - scale * (box.x + box.width * anchor.x)
      ty =
        this.canvasHeight * (1 - anchor.y) -
        offset.y -
        scale * (box.y + box.height * (1 - anchor.y))
    }

    this.viewScale = scale
    this.viewTx = tx
    this.viewTy = ty
  }

  /**
   * 按当前渲染比例调整贴图分辨率
   *
   * `skeleton.scaleX` 是「骨骼单位 → CSS 像素」，乘 dpr 得到「骨骼单位 → 设备像素」。
   * 但**骨骼单位不一定等于图集像素**（某商业素材相差 4.36 倍），必须先乘上
   * `unitsPerTexel` 才是「图集像素 → 设备像素」。
   *
   * 为什么必须做：Canvas2D 没有 mipmap，2409px 的图集缩到 400px 宽时每帧只做 2×2 双线性采样，
   * 细线（发丝、HUD 边框）会在两帧之间来回跳，看起来半透明地在闪。详见 spine-atlas-mip.ts。
   */
  private syncTextureScale(): void {
    if (this.textures.length === 0) return
    const compat = this.compat
    if (!compat) return

    const scale = this.viewScale
    if (!(scale > 0)) return

    // `viewScale` 是「骨骼单位 → CSS 像素」，乘 dpr 得到「骨骼单位 → 设备像素」。
    // 但**骨骼单位不一定等于图集像素**（某商业素材相差 4.36 倍），必须先乘上
    // `unitsPerTexel` 才是「图集像素 → 设备像素」。
    //
    // 为什么必须做：Canvas2D 没有 mipmap，2409px 的图集缩到 400px 宽时每帧只做 2×2 双线性采样，
    // 细线（发丝、HUD 边框）会在两帧之间来回跳，看起来半透明地在闪。详见 spine-atlas-mip.ts。
    //
    // 用「骨架包围盒高度 ÷ 图集最大区域边长」估出单位换算系数。估偏大只会少降采样
    // （更锐利、轻微闪烁），估偏小会糊得没法看，所以宁可偏大。
    let unitsPerTexel = 1
    if (this.maxRegionSpan > 0 && this.localBoundsHeight > 0) {
      unitsPerTexel = Math.min(16, Math.max(0.25, this.localBoundsHeight / this.maxRegionSpan))
    }

    const ratio = scale * unitsPerTexel * this.dpr
    if (!(ratio > 0)) return
    for (const texture of this.textures) {
      try {
        texture.setRatio(ratio)
      } catch (err) {
        // 贴图换分辨率失败只是画质退化，不影响出图
        console.warn('[spine] 贴图分辨率调整失败：', err)
      }
    }
  }

  tick(dt: number): void {
    const { skeleton, state, renderer, compat, ctx } = this
    if (!skeleton || !state || !renderer || !compat || !ctx) return

    // 切后台回来 dt 可能很大，钳住避免动作跳帧
    const step = Math.min(Math.max(dt, 0), 0.1)

    if (this.actionRemaining > 0) {
      this.actionRemaining -= step
      if (this.actionRemaining <= 0) {
        this.playIdle()
      }
    }

    // 三段式缺一不可：update 推进时间轴 → apply 写姿势 → updateWorldTransform 算世界坐标。
    // 少了 apply 就是「动画计时在走、画面定在 setup pose」，看起来完全静态。
    // 姿势判坏之后不再写动画，否则每帧都会把 NaN 重新盖回骨骼上。
    if (!this.poseBroken) {
      state.update(step)
      compat.applyState(state, skeleton)
    }
    compat.updateWorldTransform(skeleton)
    this.guardPose()

    const canvas = ctx.canvas
    const ctx2d = this.ctx2d ?? (this.ctx2d = canvas.getContext('2d'))
    if (!ctx2d) return

    ctx2d.setTransform(1, 0, 0, 1, 0, 0)
    ctx2d.clearRect(0, 0, canvas.width, canvas.height)
    ctx2d.save()
    ctx2d.scale(this.dpr, this.dpr)
    // y 轴翻转、缩放、定位全在这里做：Spine 世界坐标 y 向上，Canvas y 向下，
    // 所以把绘制坐标系整体翻一次，再套上「世界坐标 → CSS 像素」的缩放与平移。
    // **不要把这些写回 `skeleton.scaleX/scaleY/x/y`**（带约束的素材会变形，见 applyTransform）。
    ctx2d.translate(0, this.canvasHeight)
    ctx2d.scale(1, -1)
    ctx2d.translate(this.viewTx, this.viewTy)
    ctx2d.scale(this.viewScale, this.viewScale)
    renderer.draw(skeleton)
    ctx2d.restore()
  }

  resize(width: number, height: number, dpr: number): void {
    this.canvasWidth = width
    this.canvasHeight = height
    this.dpr = dpr

    const canvas = this.ctx?.canvas
    if (!canvas) return

    // 只改缓冲区，**不写 inline style**。
    // 写死 `canvas.style.width` 会让画布脱离容器：窗口缩小后 canvas 仍是旧宽度，
    // 溢出部分被窗口裁掉，表现为「角色只露出一半」。CSS 那边已经给了 100%×100%，
    // 让元素尺寸跟着容器走，ResizeObserver 才能在窗口变化时触发重排。
    canvas.width = Math.round(width * dpr)
    canvas.height = Math.round(height * dpr)

    this.applyTransform()
    this.syncTextureScale()
  }

  hitTest(x: number, y: number): boolean {
    if (!this.skeleton || !this.compat) return false
    const box = this.getBounds()
    return x >= box.x && x <= box.x + box.width && y >= box.y && y <= box.y + box.height
  }

  /** 播放一次性动作，结束后回待机 */
  private playOneShot(name: string): void {
    if (!this.state || !this.stateData) return
    const anim = this.findAnimation(name)
    if (!anim) return

    this.state.setAnimation(0, name, false)
    this.currentAction = name
    this.actionRemaining = Math.max(0.2, anim.duration + this.mixDuration)
  }

  /**
   * 播放素材里的一个预设动作
   *
   * 右键「动作」菜单、随机轮播、点击反馈与将来的 AI / 拖放 cue 都由上层
   * `PetDirector` 选好后走这里；Spine 的动作就是时间轴名字，只决定循环还是播一次。
   */
  playAction(action: ActionSpec): void {
    if (!this.state) return
    if (action.id === ACTION_IDLE_ID) {
      this.playIdle()
      return
    }
    const name = action.name
    if (!name) return
    const anim = this.findAnimation(name)
    if (!anim) return

    const looping = action.looping === true
    this.state.setAnimation(0, name, looping)
    this.currentAction = name
    // 循环动作没有「剩余时间」：一直播到下一次动作或切皮肤
    this.actionRemaining = looping ? 0 : Math.max(0.2, anim.duration + this.mixDuration)
  }

  /** 按名查动画。两个大版本都用 SkeletonData.findAnimation，避免依赖 4.x 专有 API */
  private findAnimation(name: string): { duration: number } | null {
    return this.skeleton?.data.findAnimation(name) ?? null
  }

  private playIdle(): void {
    if (!this.state) return
    const idle = this.idleName
    if (this.findAnimation(idle)) {
      this.state.setAnimation(0, idle, true)
      this.currentAction = idle
    }
    this.actionRemaining = 0
  }

  setExpression(name: string | null): void {
    if (name) {
      this.playOneShot(name)
    } else {
      this.playIdle()
    }
  }

  setLookAt(target: { x: number; y: number } | null): void {
    this.lookTarget = target
    // 真正的注视需要 IK 约束（Spine 侧配置 look-at 或代码里挂 IkConstraint），
    // 通用素材没有这个骨架，M2 阶段做骨骼级实现。此处仅记录目标，
    // 避免出现「点了没反应但也没坏」的伪实现。
    if (!this.lookAtEnabled) return
    void this.lookTarget
  }

  getBounds(): Bounds {
    if (!this.skeleton || !this.compat) return { x: 0, y: 0, width: 0, height: 0 }
    const box = this.compat.bounds(this.skeleton)
    // 姿势算出 NaN 时通常不是渲染器的事，而是素材动画的曲线写法与运行时版本不匹配
    // （例如 4.3 的 JSON 里曲线只认四数字数组，写成 "linear" 会被解析成 NaN）。
    // 画面会整块空白，控制台留一条能直接定位的线索，比让用户猜「为什么加载成功没图像」有用。
    if (!Number.isFinite(box.x) || !Number.isFinite(box.width) || !Number.isFinite(box.height)) {
      if (!this.warnedNaN) {
        this.warnedNaN = true
        this.warnNaNOnce()
      }
    }
    // 世界包围盒（骨骼单位、y 向上）按当前视图变换换算成画布 CSS 像素（y 向下）：
    // 上下文坐标已翻 y，屏幕 y = canvasHeight - 上下文 y。
    const s = this.viewScale
    return {
      x: this.viewTx + s * box.x,
      y: this.canvasHeight - (this.viewTy + s * (box.y + box.height)),
      width: s * box.width,
      height: s * box.height,
    }
  }

  /** 警告 NaN 姿势（节流为一次） */
  private warnNaNOnce(): void {
    console.warn(
      `[spine] 骨骼姿势算出 NaN（运行时 ${this.runtime?.pack.version ?? '?'}）。` +
        '多半是素材动画曲线与运行时版本不匹配：4.2+ 的 JSON 用四数字数组表示贝塞尔，' +
        '线性曲线应省略 curve 字段，不能写 "linear"。已退回静态姿态。',
    )
  }

  /**
   * 姿势自检：世界变换坏成 NaN 就退回静态姿态
   *
   * 这不是防御性编程的洁癖 —— 坏姿势的后果是**整块画面空白**，而加载过程一切正常，
   * 用户只会以为「皮肤导入坏了」。退回 setup pose 至少还能看到角色，配合控制台一条
   * 可定位的说明，比空白画布有用得多。
   *
   * 成本上，包围盒要遍历全部附件（某素材 336 槽），所以节流到约 4 次/秒；
   * 首帧立即检查，坏素材不用等半秒才恢复。
   */
  private guardPose(): void {
    const skeleton = this.skeleton
    const compat = this.compat
    if (!skeleton || !compat || this.poseBroken) return

    if (this.poseCheckCountdown > 0) {
      this.poseCheckCountdown -= 1
      return
    }
    this.poseCheckCountdown = 15

    const box = compat.bounds(skeleton)
    const finite =
      Number.isFinite(box.x) &&
      Number.isFinite(box.y) &&
      Number.isFinite(box.width) &&
      Number.isFinite(box.height)
    if (finite) return

    this.poseBroken = true
    this.state?.clearTracks()
    this.compat?.resetPose(skeleton)
    compat.updateWorldTransform(skeleton)
    // 静态姿态的包围盒和动画首帧不是一个，重新按锚点摆放，否则角色会偏出画面
    this.applyTransform()
    this.warnNaNOnce()
  }

  dispose(): void {
    this.state?.clearTracks()
    this.state = null
    this.stateData = null
    this.skeleton = null
    this.renderer = null
    this.runtime = null
    this.compat = null
    this.ctx = null
    this.ctx2d = null
    this.viewScale = 1
    this.viewTx = 0
    this.viewTy = 0
    // 贴图是预缩放出来的画布，不清掉会一直压在内存里
    this.textures = []
  }

  /** 当前动画名（调试用） */
  get currentAnimation(): string | null {
    return this.currentAction
  }

  /**
   * 素材诊断信息
   *
   * 用于排查「加载成功但画不出东西」这一类问题：最常见原因是骨架没有默认皮肤，
   * 或附件全是 mesh（3.8 的 drawImages 只画 region）。设置页也用它展示素材概况。
   */
  get debugInfo(): {
    /** 探测到的运行时形态，不是声明的版本 */
    flavor: string
    runtimeVersion: string
    bones: number
    slots: number
    skins: number
    animations: string[]
    attachedSlots: number
    attachmentKinds: Record<string, number>
    /** 当前世界包围盒（画不出来时先看这三个数字里的 scale 是不是 NaN） */
    bounds: Bounds
    scale: number
    canvas: { width: number; height: number; dpr: number }
  } {
    const skeleton = this.skeleton as unknown as {
      drawOrder?: unknown
      data: {
        bones?: unknown[]
        slots?: unknown[]
        skins?: unknown[]
        animations: { name: string }[]
      }
    }
    // 3.8 的 drawOrder 是数组；4.x 变成了 Pose 对象，实际顺序在 appliedPose 里
    const raw = skeleton?.drawOrder
    const order: { getAttachment?(): unknown }[] = Array.isArray(raw)
      ? (raw as { getAttachment?(): unknown }[])
      : (((raw as { appliedPose?: unknown } | undefined)?.appliedPose as
          { getAttachment?(): unknown }[] | undefined) ?? [])
    const kinds: Record<string, number> = {}
    // 压缩过的构建（4.0 的 iife 是 esbuild --minify）会把类名压成 kt / ke / In，
    // 这类名字对排查素材毫无意义。用「构造器引用比对」换回运行时的真实导出名。
    const ctorNames = attachmentCtorNames(this.runtime?.ns)
    let attached = 0
    for (const slot of order) {
      // 4.x 的附件挂在 slot.appliedPose 上，且不一定还有 getAttachment()
      const typed = slot as {
        getAttachment?(): unknown
        appliedPose?: { attachment?: unknown }
      }
      const attachment = typed.getAttachment?.() ?? typed.appliedPose?.attachment
      if (!attachment) continue
      attached += 1
      const ctor = (attachment as { constructor?: unknown }).constructor
      const name = ctorNames.get(ctor as object) ?? 'unknown'
      kinds[name] = (kinds[name] ?? 0) + 1
    }

    return {
      flavor: this.compat?.flavor ?? 'unknown',
      runtimeVersion: this.runtime?.pack.version ?? 'unknown',
      bones: skeleton?.data.bones?.length ?? 0,
      slots: skeleton?.data.slots?.length ?? 0,
      skins: skeleton?.data.skins?.length ?? 0,
      animations: (skeleton?.data.animations ?? []).map((a) => a.name),
      attachedSlots: attached,
      attachmentKinds: kinds,
      bounds: this.getBounds(),
      scale: this.viewScale,
      canvas: { width: this.canvasWidth, height: this.canvasHeight, dpr: this.dpr },
    }
  }
}

/**
 * 建立「构造器 → 导出名」映射
 *
 * 压缩构建（如 4.0 的 iife 是 esbuild --minify 产物）里 `constructor.name` 是
 * `kt` / `In` 这类无意义短名。运行时的导出名才是可靠的，所以反过来比对引用。
 */
function attachmentCtorNames(ns: Dict | undefined): Map<object, string> {
  const map = new Map<object, string>()
  if (!ns) return map
  for (const [name, value] of Object.entries(ns)) {
    if (typeof value !== 'function') continue
    if (!/Attachment$/.test(name)) continue
    map.set(value as object, name)
  }
  return map
}

function requireCtor(ns: Dict, key: string): new (...args: unknown[]) => unknown {
  const value = ns[key]
  if (typeof value !== 'function') {
    throw new Error(`运行时缺少 ${key} 构造器`)
  }
  return value as new (...args: unknown[]) => unknown
}

async function fetchText(url: string): Promise<string> {
  const res = await fetch(url)
  if (!res.ok) {
    throw new Error(`文件加载失败 (${res.status})：${url}`)
  }
  return res.text()
}

/**
 * 图集里最大区域边长（像素）
 *
 * 只统计**缩进**的 `size:` 行 —— 顶格的 `size:` 是整页尺寸（2409,2409），
 * 拿它当区域会把单位换算系数压到 1/3，又变成过度降采样。
 * Spine 的区域都写在缩进块里，这条判据对 3.8 / 4.x 的 atlas 都成立。
 */
function maxAtlasRegionSpan(text: string): number {
  let max = 0
  for (const line of text.split(/\r?\n/)) {
    if (!/^\s+/.test(line)) continue
    const match = /^\s+size\s*:\s*(\d+)\s*,\s*(\d+)\s*$/.exec(line)
    if (!match) continue
    max = Math.max(max, Number(match[1]), Number(match[2]))
  }
  return max
}

function loadImage(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image()
    img.crossOrigin = 'anonymous'
    img.onload = () => resolve(img)
    img.onerror = () => reject(new Error(`贴图加载失败：${url}`))
    img.src = url
  })
}
