import type { ActionSpec, Bounds, PetRenderer, RenderContext, SkinManifest } from './types'
import { ACTION_IDLE_ID } from './types'

/** 采样点（模型归一化后的世界坐标） */
interface Point3 {
  x: number
  y: number
  z: number
}

/**
 * 轮廓最多占画面的比例
 *
 * 0.84 而不是 1.0：包围盒与顶点都量的是绑定姿势，骨骼动画会把耳朵/尾巴抬出去
 * （实测 Fox 的 Survey 把头顶抬起一截）。留 16% 余量，同时视觉上也不至于贴边。
 */
const FILL = 0.84

/** 视线偏转的采样角（弧度）：静态 + 左右看。取景按最不利的那个方向量 */
const YAW_SAMPLES = [0, 0.3, -0.3]

/** 窗口宽高比的允许范围：太窄点不到，太宽像块板 */
const clampAspect = (a: number): number => Math.min(2.2, Math.max(0.4, a))

/**
 * 3D 模型渲染器（glTF / GLB）
 *
 * ## 为什么整包动态 import
 *
 * three.js 压缩后仍有数百 KB，而绝大多数用户只用 2D 皮肤。所有 three 相关代码都在
 * `load()` 里 `await import()`，Vite 会把它拆成独立 chunk —— Spine / Live2D 用户
 * 一辈子不会下载这段代码。
 *
 * ## 取景策略
 *
 * 素材来源五花八门：单位可能是米、也可能是厘米；原点可能在脚底、也可能在模型
 * 正中。这里统一做一次归一化：把包围盒缩放到「高度 = 1 世界单位、脚底贴 y=0、
 * 水平居中」，之后相机按画布比例算距离即可。用户在 manifest 里给 `render.scale`
 * 时按倍数在此之上叠加。
 *
 * ## 与其它渲染器的一致性
 *
 * - 帧驱动仍是 `tick(dt)`，dt 单位为**秒**（three 的 mixer 也用秒，不用换算）
 * - 命中测试用 raycaster，比像素采样更适合 3D
 * - `preserveDrawingBuffer` 必开，否则缩略图截出来是全透明
 */
export class Model3DRenderer implements PetRenderer {
  readonly type = 'model3d' as const
  readonly boundsAuthoritative = true

  private THREElib: typeof import('three') | null = null
  private ctx: RenderContext | null = null
  private manifest: SkinManifest | null = null

  private renderer: import('three').WebGLRenderer | null = null
  private scene: import('three').Scene | null = null
  private camera: import('three').PerspectiveCamera | null = null
  private model: import('three').Object3D | null = null
  private mixer: import('three').AnimationMixer | null = null
  private clips: import('three').AnimationClip[] = []

  private idleClipName: string | null = null
  private currentAction: import('three').AnimationAction | null = null
  /** 一次性动作的剩余时间（秒）；> 0 时播完回待机 */
  private actionRemaining = 0

  private dpr = 1
  private width = 0
  private height = 0
  /** 归一化后模型的包围盒（世界单位，高度已缩放到 1） */
  private boxSize = { x: 1, y: 1, z: 1 }
  /**
   * 取景与窗口共用的宽高比（模型自身宽高比，留一个下限）
   *
   * 下限 0.45 是给「正面很窄」的模型留出左右留白：狐狸正面只有身高的 0.32 倍，
   * 按真实比例开窗会变成一条 100px 宽的竖条，桌面上既不好点也看不见。
   */
  private fitAspect = 1
  /**
   * 报给窗口的标称高度（px）
   *
   * 3D 的「内容尺寸」是相机决定的：相机按世界单位取景，跟画布有多少像素无关。
   * 如果拿投影出来的像素包围盒去收窗口，就成了正反馈 ——「窗口变窄 → 画布变窄 →
   * 投影变窄 → 窗口更窄」，实测从 320 一路缩到 103 都没收敛。
   * 所以这里给一个固定标称值（随素材自带 scale 放大），窗口尺寸一次定死。
   */
  private nominalHeight = 320
  /** 采样到的轮廓点（归一化后的世界坐标），量取景用 */
  private points: Point3[] = []
  /** 轮廓中心（世界坐标），相机对它平视 */
  private centerX = 0
  private centerY = 0.5
  /** 当前相机距离，供取景失败时兜底 */
  private camDist = 3
  /** 视线偏移（-1..1），用旋转模拟「侧头看光标」 */
  private look = { x: 0, y: 0 }
  /** 待机浮动相位 */
  private elapsed = 0
  /** 归一化时写入的 y 偏移（无骨骼动画时的浮动在此基础上加减） */
  private baseModelY = 0

  async load(manifest: SkinManifest, ctx: RenderContext): Promise<void> {
    this.ctx = ctx
    this.manifest = manifest

    this.resize(
      ctx.canvas.clientWidth || 320,
      ctx.canvas.clientHeight || 320,
      ctx.dpr || window.devicePixelRatio || 1,
    )

    const THREE = await import('three')
    const { GLTFLoader } = await import('three/examples/jsm/loaders/GLTFLoader.js')
    this.THREElib = THREE

    const scene = new THREE.Scene()
    const camera = new THREE.PerspectiveCamera(32, this.aspect(), 0.01, 100)
    const renderer = new THREE.WebGLRenderer({
      canvas: ctx.canvas,
      alpha: true,
      antialias: true,
      // 缩略图靠 canvas 截图，必须保留绘制缓冲
      preserveDrawingBuffer: true,
    })
    renderer.setPixelRatio(this.dpr)
    renderer.setSize(this.width || 320, this.height || 320, false)
    renderer.setClearColor(0x000000, 0)

    // 两盏灯够了：半球光给环境色，方向光给轮廓。再加会显得塑料
    scene.add(new THREE.HemisphereLight(0xffffff, 0x404050, 2.2))
    const key = new THREE.DirectionalLight(0xffffff, 2.0)
    key.position.set(1.5, 3, 2.5)
    scene.add(key)

    this.scene = scene
    this.camera = camera
    this.renderer = renderer

    const base = manifest.assetDir ?? ctx.assetBase
    const url = joinUrl(base, manifest.entry)

    const gltf = await new GLTFLoader().loadAsync(url)
    const model = gltf.scene
    model.traverse((obj) => {
      const mesh = obj as import('three').Mesh
      if (!mesh.isMesh) return
      // 双面渲染：不少角色模型是单层网格，背面剔除会露出空洞
      const mat = mesh.material as import('three').Material | import('three').Material[]
      for (const m of Array.isArray(mat) ? mat : [mat]) {
        if (m) m.side = THREE.DoubleSide
      }
    })

    // 归一化：高度 1、脚底 y=0、水平居中
    const box = new THREE.Box3().setFromObject(model)
    const size = new THREE.Vector3()
    box.getSize(size)
    const height = size.y || 1
    const center = new THREE.Vector3()
    box.getCenter(center)

    const scale = this.manifest?.render?.scale ?? 1
    model.scale.setScalar((1 / height) * scale)
    model.position.set(
      -center.x * (1 / height),
      -box.min.y * (1 / height),
      -center.z * (1 / height),
    )
    this.baseModelY = model.position.y

    // 用归一化后的尺寸算取景，后续 resize 不再重新量
    this.boxSize = {
      x: (size.x / height) * scale,
      y: scale,
      z: (size.z / height) * scale,
    }
    // 素材声明的 scale 直接放大窗口（模型高度已归一化成 1，scale 只体现在这里）
    this.nominalHeight = Math.round(320 * scale)

    this.scene.add(model)
    this.model = model
    // 取景必须在挂进场景之后量：采样点要用到最终的世界矩阵
    this.measureFraming(THREE, model)

    if (gltf.animations.length > 0) {
      this.clips = gltf.animations
      this.mixer = new THREE.AnimationMixer(model)
      this.idleClipName = pickClipName(gltf.animations, manifest.animation?.idle)
      this.playClip(this.idleClipName)
    }

    this.frameCamera()
    renderer.render(scene, camera)
  }

  private aspect(): number {
    const w = this.width || 320
    const h = this.height || 320
    return h > 0 ? w / h : 1
  }

  /**
   * 量出「模型实际占多大、该从多远看」
   *
   * 为什么不用包围盒角点：角点是长方体顶点，模型却是斜的（狐狸尾巴往后伸，深度
   * 近乎身高两倍），八个角投出来的矩形比真实轮廓大得多 —— 按它取景会剩一大圈空白，
   * 桌面上就是个小不点；只按高度取景又会因为近侧面被透视放大而切头切脚。
   *
   * 所以这里采样**真实顶点**，用解析式反解距离（相机轴对齐平视时，投影比例正比于
   * `1/(dist - z)`，逐点求所需距离取最大即可，不用迭代渲染）。
   * 宽高比同样由真实轮廓量出来：先按 X/Y 试算，再按投影结果修正，几次就收敛。
   */
  private measureFraming(THREE: typeof import('three'), model: import('three').Object3D): void {
    model.updateWorldMatrix(true, true)

    const pts: Point3[] = []
    model.traverse((obj) => {
      const mesh = obj as import('three').Mesh
      if (!mesh.isMesh || !mesh.geometry) return
      const pos = mesh.geometry.getAttribute('position')
      if (!pos) return
      // 上千个点足够定取景；全量采样会让重模型启动卡出毛刺
      const step = Math.max(1, Math.floor(pos.count / 1500))
      const v = new THREE.Vector3()
      for (let i = 0; i < pos.count; i += step) {
        v.fromBufferAttribute(pos, i).applyMatrix4(mesh.matrixWorld)
        pts.push({ x: v.x, y: v.y, z: v.z })
      }
    })

    if (pts.length === 0) {
      // 拿不到顶点（压缩几何 / 自定义 geometry）就退回包围盒的八个角，别把皮肤判死
      for (const dx of [-1, 1]) {
        for (const dy of [0, 1]) {
          for (const dz of [-1, 1]) {
            pts.push({
              x: (dx * this.boxSize.x) / 2,
              y: dy * this.boxSize.y,
              z: (dz * this.boxSize.z) / 2,
            })
          }
        }
      }
    }

    this.points = pts

    let minY = Infinity
    let maxY = -Infinity
    let minX = Infinity
    let maxX = -Infinity
    for (const p of pts) {
      if (p.y < minY) minY = p.y
      if (p.y > maxY) maxY = p.y
      if (p.x < minX) minX = p.x
      if (p.x > maxX) maxX = p.x
    }
    this.centerY = (minY + maxY) / 2
    this.centerX = (minX + maxX) / 2

    // 轮廓宽高比：迭代几次让「窗口比例」和「投影比例」自洽
    let aspect = clampAspect(this.boxSize.x / this.boxSize.y)
    for (let i = 0; i < 4; i += 1) {
      const dist = this.solveDist(aspect)
      const { ndcX, ndcY } = this.projectExtent(dist, aspect)
      const next = clampAspect((ndcX * aspect) / Math.max(1e-4, ndcY))
      const settled = Math.abs(next - aspect) < 0.005
      aspect = next
      if (settled) break
    }

    this.fitAspect = aspect
    this.camDist = this.solveDist(aspect)
  }

  /** 竖直半视角的正切：tan(fov / 2) */
  private tanHalfFov(): number {
    const fov = this.camera?.fov ?? 32
    return Math.tan((fov * Math.PI) / 360)
  }

  /** 反解相机距离：每个点都要落在 1/FILL 的画面内 */
  private solveDist(aspect: number): number {
    const tanV = this.tanHalfFov()
    const tanH = tanV * aspect
    let dist = 0.5
    // 角色会随视线左右偏转，取景按「转到底」的样子量，否则看向屏幕边缘时会被切角
    for (const yaw of YAW_SAMPLES) {
      const c = Math.cos(yaw)
      const s = Math.sin(yaw)
      for (const p of this.points) {
        const rx = p.x * c + p.z * s
        const rz = -p.x * s + p.z * c
        const dy = Math.abs(p.y - this.centerY) / FILL
        const dx = Math.abs(rx - this.centerX) / FILL
        dist = Math.max(dist, rz + dy / tanV, rz + dx / tanH)
      }
    }
    return dist
  }

  /** 给定距离与比例，量出轮廓的 NDC 宽高（1.0 = 贴到画面边缘） */
  private projectExtent(dist: number, aspect: number): { ndcX: number; ndcY: number } {
    const tanV = this.tanHalfFov()
    const tanH = tanV * aspect
    let ndcX = 0
    let ndcY = 0
    for (const yaw of YAW_SAMPLES) {
      const c = Math.cos(yaw)
      const s = Math.sin(yaw)
      for (const p of this.points) {
        const rx = p.x * c + p.z * s
        const rz = -p.x * s + p.z * c
        const depth = Math.max(0.05, dist - rz)
        ndcX = Math.max(ndcX, Math.abs(rx - this.centerX) / (depth * tanH))
        ndcY = Math.max(ndcY, Math.abs(p.y - this.centerY) / (depth * tanV))
      }
    }
    return { ndcX, ndcY }
  }

  /**
   * 摆相机
   *
   * 距离只跟「模型有多大」和「画布什么比例」有关，跟画布有多少像素无关 ——
   * 这是窗口尺寸能稳定的前提（见 `nominalHeight`）。
   */
  private frameCamera(): void {
    const camera = this.camera
    if (!camera) return

    // 目标比例是窗口最终比例，当前画布比例在过渡期可能不同；取窄的那个保证两边都不切
    const aspect = Math.max(0.2, Math.min(this.fitAspect, this.aspect()))
    const dist = this.points.length > 0 ? this.solveDist(aspect) : this.camDist
    this.camDist = dist

    // 平视模型的几何中心：加俯角会让上下余量不对称，好不容易解出来的取景又被吃掉一截
    camera.position.set(0, this.centerY, dist)
    camera.lookAt(0, this.centerY, 0)
    camera.aspect = this.aspect()
    camera.updateProjectionMatrix()
  }

  /** 播放指定名字的动作；失败则静默回退到第一个 */
  private playClip(name: string | null, looping = true): number | null {
    const mixer = this.mixer
    const THREE = this.THREElib
    if (!mixer || !THREE) return null

    const clip = name ? this.clips.find((c) => c.name === name) : this.clips[0]
    const target = clip ?? this.clips[0]
    if (!target) return null

    const action = mixer.clipAction(target)
    // 一次性动作播到末帧就停住，由 tick 的剩余时间把它送回待机；
    // 循环动作则一直重复（idle / walk 这类）。
    action.setLoop(looping ? THREE.LoopRepeat : THREE.LoopOnce, looping ? Infinity : 1)
    action.clampWhenFinished = !looping

    if (this.currentAction === action) {
      action.reset().play()
      return target.duration
    }

    this.currentAction?.fadeOut(0.2)
    action.reset().setEffectiveWeight(1).fadeIn(0.2).play()
    this.currentAction = action
    return target.duration
  }

  tick(dt: number): void {
    const scene = this.scene
    const camera = this.camera
    const renderer = this.renderer
    const model = this.model
    if (!scene || !camera || !renderer || !model) return

    const step = Number.isFinite(dt) && dt > 0 ? Math.min(dt, 0.1) : 0
    this.elapsed += step
    this.mixer?.update(step)

    // 一次性动作播完自动回待机（与 Spine / Live2D 的行为对齐）
    if (this.actionRemaining > 0) {
      this.actionRemaining -= step
      if (this.actionRemaining <= 0) {
        this.actionRemaining = 0
        this.playClip(this.idleClipName)
      }
    }

    // 没有骨骼动画的静态模型补一点浮动，否则放在桌面上像贴图
    if (!this.mixer) {
      model.position.y = this.baseModelY + Math.sin(this.elapsed * 1.6) * 0.012
    }

    // 视线：整体偏转一点比真做 IK 便宜得多，视觉上也够
    model.rotation.y = this.look.x * 0.3
    model.rotation.x = this.look.y * 0.08

    renderer.render(scene, camera)
  }

  resize(width: number, height: number, dpr: number): void {
    this.width = width
    this.height = height
    this.dpr = dpr

    const renderer = this.renderer
    if (renderer) {
      renderer.setPixelRatio(dpr)
      renderer.setSize(width, height, false)
    }
    const canvas = this.ctx?.canvas
    if (canvas) {
      // three 的 setSize(…, false) 不写样式，但缓冲区尺寸要自己保证
      canvas.width = Math.round(width * dpr)
      canvas.height = Math.round(height * dpr)
    }
    this.frameCamera()
  }

  hitTest(x: number, y: number): boolean {
    const camera = this.camera
    const model = this.model
    const THREE = this.THREElib
    if (!camera || !model || !THREE) return false

    const w = this.width || 320
    const h = this.height || 320
    const ndc = new THREE.Vector2((x / w) * 2 - 1, -(y / h) * 2 + 1)
    const raycaster = new THREE.Raycaster()
    raycaster.setFromCamera(ndc, camera)
    return raycaster.intersectObject(model, true).length > 0
  }

  /**
   * 播放素材里的一个预设 clip
   *
   * 与 Spine / Live2D 同一入口：一次性动作播完由 tick 的剩余时间送回待机，
   * 循环动作（idle 等）一直跑。
   */
  playAction(action: ActionSpec): void {
    if (!this.mixer) return

    if (action.id === ACTION_IDLE_ID) {
      this.actionRemaining = 0
      this.playClip(this.idleClipName)
      return
    }

    const name = action.name
    if (!name) return
    const looping = action.looping === true
    const duration = this.playClip(name, looping)
    this.actionRemaining = looping || duration === null ? 0 : Math.max(0.2, duration)
  }

  setExpression(): void {
    // 表情需要 morph target 映射，留到 M3 之后按素材能力做
  }

  setLookAt(target: { x: number; y: number } | null): void {
    if (!target) {
      this.look = { x: 0, y: 0 }
      return
    }
    const clamp = (v: number): number => Math.max(-1, Math.min(1, v))
    this.look = { x: clamp(target.x), y: clamp(target.y) }
  }

  /**
   * 窗口尺寸（px）
   *
   * 固定标称值而不是投影测量：3D 的取景是世界单位决定的，投影出来多少像素只取决于
   * 画布本身有多大。拿它去收窗口会形成正反馈（见 `nominalHeight` 的注释）。
   * 相机把「带余量的包围盒」刚好装进这个比例的画布，所以角色稳定占满窗口的
   * 1/1.35 左右 —— 与 2D 皮肤的「按内容收紧 + 留边」是同一种观感。
   */
  getBounds(): Bounds {
    const height = this.nominalHeight
    return { x: 0, y: 0, width: Math.round(height * this.fitAspect), height }
  }

  /** 诊断信息（HUD 用） */
  debugInfo(): { clips: number; idle: string | null } | null {
    if (!this.model) return null
    return { clips: this.clips.length, idle: this.idleClipName }
  }

  dispose(): void {
    const model = this.model
    if (model) {
      model.traverse((obj) => {
        const mesh = obj as import('three').Mesh
        if (!mesh.isMesh) return
        mesh.geometry?.dispose()
        const mat = mesh.material as import('three').Material | import('three').Material[]
        for (const m of Array.isArray(mat) ? mat : [mat]) {
          if (!m) continue
          // 贴图要单独释放，material.dispose() 不会连带处理
          for (const value of Object.values(m as unknown as Record<string, unknown>)) {
            if (value && typeof value === 'object' && 'isTexture' in value) {
              const tex = value as import('three').Texture
              tex.dispose()
            }
          }
          m.dispose()
        }
      })
    }

    this.mixer?.stopAllAction()
    this.renderer?.dispose()
    // 显式丢上下文：不调用的话同一 canvas 换肤会触发 WebGL 上下文上限告警
    this.renderer?.forceContextLoss()

    this.model = null
    this.scene = null
    this.camera = null
    this.renderer = null
    this.mixer = null
    this.clips = []
    this.currentAction = null
    this.manifest = null
    this.ctx = null
  }
}

/** 从 clip 名单里挑待机动作 */
function pickClipName(clips: import('three').AnimationClip[], hint?: string): string | null {
  if (hint) {
    const exact = clips.find((c) => c.name === hint)
    if (exact) return exact.name
  }
  const idle = clips.find((c) => /idle|survey|stand|wait|breath/i.test(c.name))
  return idle?.name ?? clips[0]?.name ?? null
}

function joinUrl(base: string, path: string): string {
  if (/^(https?:|asset:|blob:|data:)/i.test(path)) return path
  const b = base.endsWith('/') ? base : `${base}/`
  return b + path.replace(/^\/+/, '')
}
