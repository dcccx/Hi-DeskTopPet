import type { ActionSpec, Bounds, PetRenderer, RenderContext, SkinManifest } from './types'
import { ACTION_IDLE_ID } from './types'
import { currentLive2DRuntime, loadLive2DRuntime } from './live2d/loader'
import { devTrace } from '@/core/api'

/**
 * Live2D 渲染适配器（Cubism 4 Core，兼容 Cubism 3 素材）
 *
 * 与 Spine 适配器的分工完全一致：只管生命周期、布局与「播」，
 * 何时播、播什么、保持多久由上层 `PetDirector` 统一调度。
 *
 * ## 为什么不自己写 Cubism Core 调用
 *
 * Core 只提供「读 moc3 + 算变形」这一层，WebGL 绘制、mask、混合模式、贴图管理
 * 全部要自己写。`pixi-live2d-display` 已经把这些做完了，且是 MIT，
 * 我们只需要把 Core 当全局塞给它。
 *
 * ## 坐标系
 *
 * Cubism 的模型画布是「左上下原点、y 向下」，与 Canvas 一致，
 * 因此这里**不需要**像 Spine 那样翻转 y。模型的宽高由 `internalModel.width/height`
 * 给出（已经算进 model3.json 里的 Layout 缩放）。
 */

/* -------------------------------------------------------------------------- */
/* 结构性接口                                                                  */
/* -------------------------------------------------------------------------- */

/** `.model3.json` 里本适配器用到的字段 */
interface Model3Settings {
  FileReferences?: {
    Moc?: string
    Motions?: Record<string, { File?: string }[]>
    Expressions?: { Name?: string; File?: string }[]
  }
  Groups?: { Target?: string; Name?: string; Ids?: string[] }[]
}

/** `pixi-live2d-display` 的 Live2DModel，只声明用到的成员 */
interface Live2DModelLike {
  readonly width: number
  readonly height: number
  x: number
  y: number
  scale: { x: number; y: number; set(x: number, y: number): void }
  anchor: { set(x: number, y: number): void }
  position: { set(x: number, y: number): void }
  internalModel: {
    width: number
    height: number
    originalWidth: number
    originalHeight: number
    motionManager?: {
      expressionManager?: { resetExpression?(): void }
    }
  }
  /** PIXI 贴图数组（诊断用：看它们到底有没有上传到 GPU） */
  textures?: {
    width: number
    height: number
    valid: boolean
    baseTexture?: { valid?: boolean; width: number; height: number }
  }[]
  update(dt: number): void
  destroy(options?: Record<string, boolean>): void
  expression(id?: number | string): Promise<boolean>
  motion(group: string, index?: number, priority?: number): Promise<boolean>
  focus(x: number, y: number, instant?: boolean): void
  hitTest(x: number, y: number): string[]
}

/** PIXI.Application 里用到的成员 */
interface PixiAppLike {
  stage: { addChild(child: unknown): void }
  renderer: { resolution: number; resize(width: number, height: number): void }
  render(): void
  destroy(removeView?: boolean, options?: Record<string, boolean>): void
}

/* -------------------------------------------------------------------------- */
/* 常量                                                                        */
/* -------------------------------------------------------------------------- */

/** 动作优先级（与库里的 MotionPriority 数值一致） */
const PRIORITY_NORMAL = 2
const PRIORITY_FORCE = 3

/** 布局留白：0.98 表示角色占画布 98% */
const FIT_MARGIN = 0.98

/* -------------------------------------------------------------------------- */
/* 工具                                                                        */
/* -------------------------------------------------------------------------- */

function joinUrl(base: string, entry: string): string {
  const left = base.replace(/\\/g, '/').replace(/\/+$/, '')
  const right = entry.replace(/\\/g, '/').replace(/^\/+/, '')
  return `${left}/${right}`
}

/** 读 `.model3.json`。自己读一遍是为了拿表情名单，且能在模型库报错前给出可读错误 */
async function fetchSettings(url: string): Promise<Model3Settings> {
  const res = await fetch(url)
  if (!res.ok) {
    throw new Error(`模型配置文件读取失败 (${res.status})：${url}`)
  }
  try {
    return (await res.json()) as Model3Settings
  } catch {
    throw new Error(`模型配置文件不是合法 JSON：${url}`)
  }
}

/* -------------------------------------------------------------------------- */
/* 适配器                                                                      */
/* -------------------------------------------------------------------------- */

export class Live2DRenderer implements PetRenderer {
  readonly type = 'live2d' as const

  private manifest: SkinManifest | null = null
  private app: PixiAppLike | null = null
  private model: Live2DModelLike | null = null

  private canvasWidth = 0
  private canvasHeight = 0

  /** model3.json 里声明的表情名（顺序即索引） */
  private expressionNames: string[] = []
  /** 动作组名（Idle / Hammer / …） */
  private motionGroups: string[] = []
  private idleGroup = 'Idle'

  private currentExpression: string | null = null
  /** 表情异步应用令牌：连续切换时旧 Promise 回来后不再覆盖新状态 */
  private expressionSeq = 0

  private coreVersion = 'unknown'
  private modelUrl = ''

  async load(manifest: SkinManifest, ctx: RenderContext): Promise<void> {
    this.manifest = manifest

    const runtime = await loadLive2DRuntime()
    this.coreVersion = runtime.coreVersion
    const { PIXI, lib } = runtime

    const base = manifest.assetDir ?? ctx.assetBase
    this.modelUrl = joinUrl(base, manifest.entry)

    const settings = await fetchSettings(this.modelUrl)
    if (!settings.FileReferences?.Moc) {
      throw new Error(
        `这不是标准的 Live2D 模型配置（缺少 FileReferences.Moc）：\n${this.modelUrl}\n` +
          '请确认入口文件是 .model3.json。',
      )
    }

    this.expressionNames = (settings.FileReferences.Expressions ?? [])
      .map((e) => e.Name ?? '')
      .filter((n) => n.length > 0)
    this.motionGroups = Object.keys(settings.FileReferences.Motions ?? {})
    this.idleGroup =
      this.motionGroups.find((g) => /^idle$/i.test(g)) ??
      this.motionGroups.find((g) => /idle|wait|loop|stand/i.test(g)) ??
      this.motionGroups[0] ??
      'Idle'

    const width = ctx.canvas.clientWidth || 320
    const height = ctx.canvas.clientHeight || 320

    // preserveDrawingBuffer：缩略图在渲染后若干帧才去读像素，
    // 不保留缓冲会拿到一张全透明的图。
    // autoStart:false：帧驱动权交给 PetWindow 的 rAF，与 Spine 适配器一致。
    this.app = new PIXI.Application({
      view: ctx.canvas,
      width,
      height,
      resolution: ctx.dpr || 1,
      autoDensity: true,
      autoStart: false,
      backgroundAlpha: 0,
      antialias: true,
      preserveDrawingBuffer: true,
      powerPreference: 'high-performance',
    }) as unknown as PixiAppLike

    const model = (await lib.Live2DModel.from(this.modelUrl, {
      // 自己处理点击，不让库再挂一套 DOM 事件（会和拖拽冲突）
      autoInteract: false,
      // 自己按 rAF 调 update()
      autoUpdate: false,
      idleMotionGroup: this.idleGroup,
    })) as unknown as Live2DModelLike

    this.model = model
    this.app.stage.addChild(model)

    // 尺寸最终落点与 Spine 适配器一致：load 内部建立，因为调用方可能在 load 前
    // 就调过 resize（那时 app 还没建，尺寸只能先记着）
    this.resize(width, height, ctx.dpr || 1)
  }

  tick(dt: number): void {
    const model = this.model
    const app = this.app
    if (!model || !app) return

    // 切后台回来 dt 可能很大，钳住避免动作跳帧
    const step = Math.min(Math.max(dt, 0), 0.1)

    // 单位是**毫秒**：库内部 `update(dt, now)` 一进来就 `dt /= 1e3`。
    // 传秒会让动作慢 1000 倍，表现为「加载成功但像一张静止的图」。
    model.update(step * 1000)
    app.render()
  }

  resize(width: number, height: number, dpr: number): void {
    this.canvasWidth = width
    this.canvasHeight = height

    const app = this.app
    if (app) {
      // 换显示器（DPI 变化）时分辨率也要跟着改，只 resize 会糊
      if (Math.abs(app.renderer.resolution - dpr) > 0.01) {
        app.renderer.resolution = dpr
      }
      app.renderer.resize(Math.max(1, width), Math.max(1, height))
    }

    this.layout()
  }

  /**
   * 摆放模型
   *
   * 与 Spine 相同的两种模式：给了 `render.scale` 就按「锚点 = 模型锚点」精调，
   * 没给就按模型画布等比装进画布。Live2D 的 model3.json 可能带 Layout 缩放，
   * `internalModel.width/height` 已经把这一层算进去了。
   */
  private layout(): void {
    const model = this.model
    if (!model) return

    const spec = this.manifest?.render
    const anchor = spec?.anchor ?? { x: 0.5, y: 1 }
    const offset = spec?.offset ?? { x: 0, y: 0 }

    const im = model.internalModel
    const modelWidth = im.width || im.originalWidth || 1
    const modelHeight = im.height || im.originalHeight || 1

    const scale =
      spec?.scale ??
      Math.min(
        (this.canvasWidth * FIT_MARGIN) / modelWidth,
        (this.canvasHeight * FIT_MARGIN) / modelHeight,
      )

    // 顺序有讲究：anchor 会写 pivot，必须在 position 之前定下来
    model.anchor.set(anchor.x, anchor.y)
    model.scale.set(scale, scale)
    model.position.set(
      this.canvasWidth * anchor.x + offset.x,
      this.canvasHeight * anchor.y + offset.y,
    )
  }

  hitTest(x: number, y: number): boolean {
    const model = this.model
    if (!model) return false

    // 素材若定义了 HitAreas（Head / Body 之类），优先用它的精确命中
    try {
      if (model.hitTest(x, y).length > 0) return true
    } catch {
      // 某些模型没有 hit area 定义，库内部会抛，直接退到包围盒
    }

    const box = this.getBounds()
    return x >= box.x && x <= box.x + box.width && y >= box.y && y <= box.y + box.height
  }

  /**
   * 播一个动作
   *
   * 动作开始后库会 `resetExpression()`（动作覆盖表情），本地记录的表情状态同步清掉，
   * 否则调试面板会一直显示旧表情。保持时长与随机轮播由上层 `PetDirector` 管。
   */
  private playMotion(group: string, priority: number): void {
    if (!this.model) return
    if (this.currentExpression) {
      devTrace('live2d', `动作 ${group} 覆盖表情（原 ${this.currentExpression}）`)
    }
    this.currentExpression = null
    void this.model.motion(group, undefined, priority)
  }

  /**
   * 设置 / 清除叠加表情
   *
   * 只负责「应用这一张脸」，不自己计时 —— 手动保持多久、随机表情 12 秒复位，
   * 都由 `PetDirector` 到点调 `setExpression(null)`。
   * 异步令牌挡住连续切换时旧 Promise 回来后把新状态覆盖掉。
   */
  setExpression(name: string | null): void {
    this.expressionSeq += 1
    const seq = this.expressionSeq
    if (!name) {
      this.currentExpression = null
      this.model?.internalModel.motionManager?.expressionManager?.resetExpression?.()
      return
    }
    const model = this.model
    if (!model) return
    void model.expression(name).then((ok) => {
      if (seq !== this.expressionSeq) return
      if (!ok) {
        // 不静默：素材里没有这个表情名时，库只回 false。设置页与菜单都看不出来，
        // 于是用户看到的是「点了没反应」——这条日志是唯一能区分「名字不对」与「帧没刷」的地方。
        devTrace('live2d', `expression 未应用（素材里没有该表情）：${name}`)
        return
      }
      this.currentExpression = name
      devTrace('live2d', `expression -> ${name}`)
    })
  }

  /**
   * 播放素材里的一个预设动作 / 表情
   *
   * Live2D 的「动作」是按组组织的（一个组可能含多条 motion），组内挑哪一条只有
   * 运行时知道，所以这里只传组名，由 pixi-live2d-display 随机取。
   * 表情与动作是两套叠加关系：动作开始会重置表情，回到待机时也要顺手清掉。
   */
  playAction(action: ActionSpec): void {
    if (!this.model) return

    if (action.id === ACTION_IDLE_ID) {
      this.setExpression(null)
      this.playMotion(this.idleGroup, PRIORITY_NORMAL)
      return
    }

    const name = action.name
    if (!name) return

    if (action.kind === 'expression') {
      this.setExpression(name)
      return
    }
    this.setExpression(null)
    this.playMotion(name, PRIORITY_FORCE)
  }

  /**
   * 视线跟随
   *
   * 入参是**归一化坐标**（-1..1，0 为画布中心），与命中测试收的画布像素不同：
   * 调用方只知道光标相对窗口的位置，换算由渲染器负责。
   * `model.focus()` 吃的是舞台坐标（等同画布 CSS 像素），必须先换算回像素，
   * 否则传 -1 会被当成画布左上角外侧，视线直接飘到角落。
   */
  setLookAt(target: { x: number; y: number } | null): void {
    const model = this.model
    if (!model) return

    if (!target) {
      // 焦点放在模型正前方 → 视线回正
      model.focus(this.canvasWidth / 2, this.canvasHeight / 2, true)
      return
    }

    const px = ((Math.max(-1, Math.min(1, target.x)) + 1) / 2) * this.canvasWidth
    const py = ((Math.max(-1, Math.min(1, target.y)) + 1) / 2) * this.canvasHeight
    model.focus(px, py)
  }

  getBounds(): Bounds {
    const model = this.model
    if (!model) return { x: 0, y: 0, width: 0, height: 0 }

    const anchor = this.manifest?.render?.anchor ?? { x: 0.5, y: 1 }
    const im = model.internalModel
    const width = (im.width || im.originalWidth || 0) * model.scale.x
    const height = (im.height || im.originalHeight || 0) * model.scale.y

    return {
      x: model.x - width * anchor.x,
      y: model.y - height * anchor.y,
      width,
      height,
    }
  }

  dispose(): void {
    // **不能销毁 texture / baseTexture**。
    // pixi 的 `Texture.fromURL` 按 URL 全局缓存，模型 A 与模型 B 拿到的是同一批
    // Texture 对象；A 释放时把 baseTexture 一起销毁，B 就会变成一张全黑剪影
    // （实测：贴图 baseTexture 被置 null，Cubism 采样到黑色）。
    // GL 资源随 PIXI.Application 销毁连带释放，不需要逐个 texture 处理。
    //
    // 先放模型再放 app：模型持有 Cubism 的 GL 资源，顺序反了会访问已销毁的上下文。
    try {
      this.model?.destroy({ children: true, texture: false, baseTexture: false })
    } catch {
      // 上下文已丢失时销毁会抛，忽略即可，反正窗口要重建
    }
    try {
      this.app?.destroy(false, { children: false, texture: false, baseTexture: false })
    } catch {
      // 同上
    }

    this.model = null
    this.app = null
    this.manifest = null
  }

  /** 素材诊断信息（设置页 / HUD 用） */
  get debugInfo(): {
    coreVersion: string
    modelUrl: string
    modelSize: { width: number; height: number }
    motionGroups: string[]
    idleGroup: string
    expressions: number
    currentExpression: string | null
    textures: string
  } {
    const im = this.model?.internalModel
    const list = this.model?.textures ?? []
    const textures = list
      .map((t) => {
        try {
          const bt = t.baseTexture as unknown as {
            width: number
            height: number
            resource?: unknown
            valid?: boolean
          }
          if (!bt) return 'noBase'
          const res = bt.resource ? 'res' : 'Nores'
          return `${bt.width}x${bt.height}/${res}`
        } catch (err) {
          return `err ${String(err).slice(0, 40)}`
        }
      })
      .join(' ')

    return {
      coreVersion: this.coreVersion,
      modelUrl: this.modelUrl,
      modelSize: {
        width: im ? im.width || im.originalWidth || 0 : 0,
        height: im ? im.height || im.originalHeight || 0 : 0,
      },
      motionGroups: this.motionGroups,
      idleGroup: this.idleGroup,
      expressions: this.expressionNames.length,
      currentExpression: this.currentExpression,
      textures: `${list.length}: ${textures || 'none'}`,
    }
  }
}

/** 当前已加载的 Cubism Core 版本（未加载时为 null），诊断用 */
export function live2dCoreVersion(): string | null {
  return currentLive2DRuntime()?.coreVersion ?? null
}
