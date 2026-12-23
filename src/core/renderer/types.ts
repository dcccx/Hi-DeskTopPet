/**
 * 渲染适配层核心接口
 *
 * 设计见 docs/01-ARCHITECTURE.md §3。
 * 上层 UI（交互、通道、小工具）完全不关心底下跑的是 Live2D 还是 three.js 场景。
 */

/** 皮肤类型 */
export type SkinType = 'live2d' | 'spine' | 'model3d' | 'video' | 'frames' | 'static'

/** 渲染上下文 */
export interface RenderContext {
  canvas: HTMLCanvasElement
  /** 皮肤素材根目录的 URL 前缀（asset:// 或 http://） */
  assetBase: string
  /** 设备像素比 */
  dpr: number
}

/** 包围盒（画布坐标） */
export interface Bounds {
  x: number
  y: number
  width: number
  height: number
}

/**
 * 统一渲染器接口
 *
 * 五个适配器（Live2D / Spine / 3D / 视频 / 序列帧）都实现这一套，
 * 切换皮肤时上层零改动。
 */
export interface PetRenderer {
  readonly type: SkinType

  /**
   * 包围盒是否以 `getBounds()` 为准（跳过画布像素测量）
   *
   * 2D 渲染器都靠像素测量收紧窗口：内容画到哪，窗口收到哪。3D 不行 —— 相机是
   * 按画布比例取景的，窗口一收窄模型就跟着变小，像素测量再给出更窄的框，
   * 形成正反馈（实测 320 → 103 且角色越缩越小）。3D 由渲染器自己按模型比例
   * 报一个带左右留白的框，窗口尺寸只跟这个比例走，与画布解耦。
   */
  readonly boundsAuthoritative?: boolean

  /**
   * 加载皮肤。resolve 后即可渲染
   *
   * 约定：canvas 绘制缓冲区（`canvas.width/height`）由实现方在 load 内部建立，
   * 因为调用方通常在 load 之前还不知道画布真实尺寸，且实现方此时才持有 ctx。
   * 在 load 之前调用 `resize()` 允许，但只记尺寸、不动缓冲区。
   */
  load(manifest: SkinManifest, ctx: RenderContext): Promise<void>

  /** 每帧调用，dt 为秒。切后台回来时 dt 会被 clamp，避免跳帧 */
  tick(dt: number): void

  /** 画布尺寸变化（窗口缩放 / DPR 变化）。load 之后调用必定生效 */
  resize(width: number, height: number, dpr: number): void

  /** 命中测试：判断点击是否落在角色本体上 */
  hitTest(x: number, y: number): boolean

  /**
   * 设置表情 / 动作。null 表示回到待机
   *
   * 只给「表情是叠加层」的渲染器用（当前仅 Live2D）；调度与保持时长由上层
   * `PetDirector` 管，渲染器不自己计时，也不自己随机。
   */
  setExpression(name: string | null): void

  /**
   * 播放一个预设动作（可选实现）
   *
   * 右键「动作」菜单、随机轮播、点击反馈、将来的 AI / 拖放 cue 全都走这一个入口，
   * 调度与时机由 `PetDirector` 决定，渲染器只管播。
   * 未实现 = 该类型没有可切换动作（例如静态图），上层据此把菜单项置灰。
   *
   * 约定：
   * - 一次性动作（`looping !== true`）播完自动回待机
   * - `frames` / `video` 的切换是**换素材源**，允许异步生效（先保持旧画面直到新素材就绪）
   * - 收到不认识的 id 时静默忽略，不抛错（用户可能在切换皮肤途中点旧菜单）
   */
  playAction?(action: ActionSpec): void

  /**
   * 渲染器侧动作播完通知（可选实现）
   *
   * 目前只有 `VideoRenderer` 用：视频动作 `looping === false` 时设为不循环，
   * 片尾 `ended` 后把 action id 报给 `PetDirector`，由它切回待机基准片段。
   * Spine / Live2D / 3D 的库内部已经自己回待机，不需要这个回调。
   */
  onActionEnded?: (actionId: string) => void

  /**
   * 眼睛跟随。null 表示关闭（视线回正）
   *
   * `target` 是**归一化坐标**：-1..1，0 为画布中心。调用方只掌握光标相对窗口的
   * 位置，换算成各自的内部坐标（舞台像素 / 骨骼角度）是各适配器自己的事。
   */
  setLookAt(target: { x: number; y: number } | null): void

  /** 渲染内容包围盒，供窗口裁剪与穿透计算 */
  getBounds(): Bounds

  /** 释放 GPU / 内存资源。切换皮肤时必须调用 */
  dispose(): void
}

/** 渲染参数 */
export interface RenderSpec {
  /**
   * 缩放系数。
   * 省略时按包围盒自动适配画布（推荐，不同素材骨架尺度差异极大）；
   * 填了则按「骨架原点 = 锚点」精调。
   */
  scale?: number
  /** 锚点，0-1。y=1 表示脚底贴底 */
  anchor: { x: number; y: number }
  /** 偏移（逻辑像素） */
  offset?: { x: number; y: number }
  /** 帧率（序列帧 / 视频） */
  fps?: number
}

/**
 * 动画配置
 *
 * 随机轮播不再由各渲染器自己计时（时长 / 表情概率 / 手动保持都是用户可配的），
 * 统一由 `PetDirector` 调度后经 `playAction` / `setExpression` 下发。
 */
export interface AnimationSpec {
  /** 待机动作名 */
  idle?: string
  /** 过渡混合时长（秒） */
  transitionMix?: number
  /** 是否启用眼睛跟随 */
  lookAt?: boolean
}

/**
 * 序列帧的帧来源
 *
 * 与后端 `skins::FrameSpec` 一一对应（`mode` 作 tag，camelCase）。
 * - `sequence`：一个目录里若干张等尺寸图，`files` 已按自然序排好
 * - `grid`：一张等距网格图，靠 cols/rows/fps/major 切片
 */
export type FrameSpec =
  | { mode: 'sequence'; files: string[]; fps: number }
  | {
      mode: 'grid'
      sheet: string
      cols: number
      rows: number
      fps: number
      major: 'row' | 'col'
    }

/**
 * 动作来源类型
 *
 * 五种素材的「动作」语义完全不同（时间轴 / motion 组 / 帧序列 / 视频文件 / 骨骼动画），
 * 但对上层必须长得一样：右键菜单、交互映射、将来的工具与 AI 都只认 `ActionSpec`。
 */
export type ActionKind = 'spine' | 'motion' | 'expression' | 'frames' | 'video' | 'clip'

/** 「回到待机」的保留动作 id（不是素材里的动作） */
export const ACTION_IDLE_ID = '__idle__'

/**
 * 一个可播放的预设动作
 *
 * 与后端 `skins::ActionSpec` 一一对应。`id` 是跨渲染器的稳定标识（带类型前缀，
 * 如 `spine:idle` / `live2d:motion:TapBody`），也是菜单 id 与事件参数。
 */
export interface ActionSpec {
  id: string
  /** 菜单显示名 */
  label: string
  kind: ActionKind
  /** 动画名 / motion 组名 / 表情名 / glTF clip 名 */
  name?: string
  /** 视频文件相对路径（仅 video） */
  src?: string
  /** 帧来源（仅 frames） */
  frames?: FrameSpec
  /** 是否循环。待机类为 true；一次性动作播完回待机 */
  looping?: boolean
}

/** 皮肤清单 */
export interface SkinManifest {
  id: string
  name: string
  type: SkinType
  /** 入口文件，相对于素材根目录 */
  entry: string
  render?: RenderSpec
  animation?: AnimationSpec
  /**
   * 可播放的预设动作清单（后端 `SkinRecord.actions` 原样带入）
   *
   * 随机池、点击反馈与将来的 AI / 拖放 cue 都从这一份里挑动作；
   * 渲染器不认识它，只有上层 `PetDirector` 读。
   */
  actions?: ActionSpec[]
  /** 待机基准动作 id（与 `actions` 里的某一项对应；没有动作的静态素材为空） */
  idleActionId?: string
  /** 交互 → 表情/动作映射 */
  expressions?: Record<string, string>
  /** 可用的表情/动作列表 */
  available?: string[]
  /** 台词池 */
  lines?: Record<string, string[]>
  /** 素材根目录（运行时由后端注入） */
  assetDir?: string
  /** 期望的 Spine 主版本（3 或 4）；由素材版本检测得出 */
  expectedMajor?: number
  /**
   * 素材声明的完整 Spine 版本（形如 `4.3.13`）
   *
   * 只用于提示文案：告诉用户「这份素材是 4.3.13，要装 4.3.x 运行时」，
   * 比只说「版本不匹配」有用得多。渲染决策仍看 `expectedMajor`。
   */
  spineVersion?: string
  /** 序列帧的帧来源（仅 frames 类型） */
  frames?: FrameSpec
}
