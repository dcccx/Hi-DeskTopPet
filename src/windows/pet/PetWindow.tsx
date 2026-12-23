import { useCallback, useEffect, useRef, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'

import {
  growthAction,
  describeError,
  devTrace,
  getConfig,
  openAppWindow,
  patchConfig,
  personaGet,
  petOpacityOf,
  petPersonaGet,
  runtimesResolve,
  sayBubble,
  setPetFrame,
  showPetMenu,
  skinsList,
  skinsSetThumbnail,
  type AppConfig,
  type PersonaDoc,
  type SkinRecord,
} from '@/core/api'
import { normalizePersonaId, personaCueHint, personaLinesOf } from '@/core/ai/persona'
import { PetInteractionMachine } from '@/core/pet/interaction'
import { LineEngine, type LineTrigger } from '@/core/lines'
import { AiQuickChatHost } from './AiQuickChatHost'
import { TaskRunnerHost } from './TaskRunnerHost'
import { normalizePetBehavior } from '@/core/pet/behavior'
import { PetDirector, type PetCueKind } from '@/core/pet/director'
import {
  createRenderer,
  type ActionSpec,
  type PetRenderer,
  type SkinManifest,
  type SkinType,
} from '@/core/renderer'
import { captureThumbnail } from '@/core/thumbnail'
import './pet.css'

/**
 * 宠物窗口
 *
 * 职责：
 *   - 加载「当前皮肤」并驱动渲染循环
 *   - 按内容包围盒收紧窗口（不留大片透明区，点击穿透边界才准确）
 *   - 点击 / 双击 / 拖拽 / 滚轮缩放 / 右键菜单
 *   - 说话（气泡窗口在另一个窗口里，见 commands/bubble.rs）
 *
 * 刻意不在这里放常驻 UI —— 宠物是主角，控制入口统一在托盘与右键菜单。
 */

type PetStatus =
  { kind: 'loading' } | { kind: 'ready' } | { kind: 'empty' } | { kind: 'error'; message: string }

/** 缩放 1.0 时角色在屏幕上的高度（逻辑像素） */
const BASE_CONTENT_HEIGHT = 320
/** 与后端 min_inner_size 保持一致 */
const MIN_SIDE = 64
const MAX_SIDE = 2000
const SCALE_MIN = 0.4
const SCALE_MAX = 2.5
const SCALE_STEP = 0.1

/** 面板（角色本体）不透明度：再低就近乎看不见了，留 30% 作为下限 */
const OPACITY_MIN = 0.3
const OPACITY_MAX = 1
const OPACITY_STEP = 0.05

/** 滚轮一次缩放的节流窗口（毫秒）——不加节流，一格滚轮会连发 3~5 个事件 */
const WHEEL_GAP_MS = 70
/**
 * 缩放阻尼时间常数（秒）
 *
 * 缩放是靠改窗口尺寸实现的，一格滚轮直接跳 10% 会「啪」地一胀。
 * 改成每帧只走剩余差值的一部分（指数阻尼），越小越跟手、越大越沉。
 *
 * 取值依据：一格 10% 要落成 5~6 个可见台阶才像滑动，而每次窗口 resize 本身要
 * 10~25ms，台阶间隔又不能小于 `SCALE_REFRAME_MS`。0.09 时整格约 250ms 走完、
 * 5 个台阶；放到 0.12 会拖到 400ms、7 个台阶，手感反而发黏。
 */
const SCALE_DAMPING_SEC = 0.09
/** 阻尼期间两次窗口重排的最小间隔（毫秒）：窗口 resize 比画面重排贵得多 */
const SCALE_REFRAME_MS = 55
/** 与目标差小于这个值就收尾，避免无限微调 */
const SCALE_SNAP = 0.004
/** 两句话的最小间隔：防止双击时「单击台词」刚冒出就被「双击台词」顶掉 */
const SPEAK_GAP_MS = 900
/** 闲置多久才自言自语 */
const IDLE_TALK_MS = 150_000

const lineEngine = new LineEngine()

function clampScale(value: number): number {
  return Math.min(SCALE_MAX, Math.max(SCALE_MIN, value))
}

function clampOpacity(value: number): number {
  return Math.min(OPACITY_MAX, Math.max(OPACITY_MIN, value))
}

function round2(value: number): number {
  return Math.round(value * 100) / 100
}

/** 把素材目录转成 asset 协议前缀（统一正斜杠，避免 %5C 干扰后续拼接） */
function toAssetBase(dir: string): string {
  return convertFileSrc(dir.replace(/\\/g, '/'))
}

/** 从动画列表里挑一个适合待机的 */
function pickIdle(animations: string[]): string | undefined {
  return (
    animations.find((a) => /idle|wait|stand|loop/i.test(a)) ??
    animations.find((a) => !/attack|hit|die|dead|skill/i.test(a)) ??
    animations[0]
  )
}

/**
 * 扫描画布像素，求「真正画出来」的包围盒（alpha 阈值以上）
 *
 * Spine 的 `getBounds()` 会把 alpha=0 的附件也算进去，壁纸导出素材里这类
 * 透明图层很常见，直接用会把角色框得又小又偏。像素扫描的结果才是用户看到的轮廓，
 * 窗口收紧必须按它来算。
 */
function pixelBounds(
  canvas: HTMLCanvasElement,
  threshold = 8,
): { x: number; y: number; width: number; height: number } | null {
  const ctx2d = canvas.getContext('2d')
  if (!ctx2d) return null
  let data: Uint8ClampedArray
  try {
    data = ctx2d.getImageData(0, 0, canvas.width, canvas.height).data
  } catch {
    // 贴图跨源污染画布，读不到像素
    return null
  }
  const { width, height } = canvas
  let minX = width
  let minY = height
  let maxX = -1
  let maxY = -1
  for (let y = 0; y < height; y += 1) {
    const row = y * width * 4
    for (let x = 0; x < width; x += 1) {
      if ((data[row + x * 4 + 3] ?? 0) > threshold) {
        if (x < minX) minX = x
        if (x > maxX) maxX = x
        if (y < minY) minY = y
        if (y > maxY) maxY = y
      }
    }
  }
  if (maxX < 0) return null
  return { x: minX, y: minY, width: maxX - minX + 1, height: maxY - minY + 1 }
}

/**
 * 待机基准动作
 *
 * 视频 / 序列帧的「回到待机」必须回到真正的基准素材（不能靠 ACTION_IDLE_ID
 * 占位，它们的 playAction 只认具体动作）。视频优先找名字像待机的片段，
 * 帧素材对回 manifest.frames 那一组；Spine / Live2D / 3D 来找原名。
 */
function pickIdleActionId(record: SkinRecord, actions: ActionSpec[]): string | undefined {
  const motions = actions.filter((a) => a.kind !== 'expression')
  if (motions.length === 0) return undefined

  if (record.skinType === 'frames') {
    const current = record.frames ? JSON.stringify(record.frames) : null
    const match = current
      ? motions.find((a) => a.frames && JSON.stringify(a.frames) === current)
      : undefined
    return match?.id ?? motions[0]?.id
  }
  if (record.skinType === 'video') {
    return (
      motions.find((a) => /待机|呼吸|idle|wait|stand|loop/i.test(a.label))?.id ??
      motions.find((a) => a.src === record.entry)?.id ??
      motions[0]?.id
    )
  }
  const idleName = pickIdle(record.animations)
  return (
    (idleName ? motions.find((a) => a.name === idleName)?.id : undefined) ??
    motions.find((a) => a.looping)?.id ??
    motions[0]?.id
  )
}

function buildManifest(record: SkinRecord): SkinManifest {
  const idle = pickIdle(record.animations)
  const actions = record.actions ?? []

  return {
    id: record.id,
    name: record.name,
    type: record.skinType,
    entry: record.entry,
    // 不传 render.scale —— 交给渲染器按包围盒自动适配
    expectedMajor: record.expectedMajor ?? undefined,
    spineVersion: record.spineVersion ?? undefined,
    frames: record.frames ?? undefined,
    actions,
    idleActionId: pickIdleActionId(record, actions),
    // 随机轮播的间隔 / 概率由用户配置与 PetDirector 决定，manifest 只带待机与过渡
    animation: {
      idle,
      transitionMix: 0.25,
    },
  }
}

export function PetWindow() {
  /**
   * 画布宿主
   *
   * canvas 不写在 JSX 里：一张 canvas 只能拿到**一种**上下文，一旦某个渲染器
   * 先取了 `2d`，后面的 Live2D 就再也要不到 `webgl`（`getContext` 返回 null，
   * 且不会抛错）。所以换肤时按皮肤类型决定是否换一张新的 canvas。
   */
  const stageRef = useRef<HTMLDivElement>(null)
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const rendererRef = useRef<PetRenderer | null>(null)
  /** 表演调度器：随机轮播、手动保持、点击 / 双击与语义 cue 都走它 */
  const directorRef = useRef<PetDirector | null>(null)
  const lastTsRef = useRef(0)
  const [status, setStatus] = useState<PetStatus>({ kind: 'loading' })
  const [debug] = useState(() => new URLSearchParams(location.search).has('debug'))
  const [hud, setHud] = useState('')
  /**
   * 角色本体的不透明度
   *
   * 只作用在 canvas 上，不作用在窗口根节点：窗口里还有加载失败提示与调试 HUD，
   * 跟着一起变淡会看不清（透明度调到 30% 时几乎读不出来）。
   */
  const [opacity, setOpacity] = useState(1)

  const scaleRef = useRef(1)
  /** 滚轮累积出来的目标比例，真正的比例由阻尼逐帧靠近它 */
  const scaleTargetRef = useRef(1)
  const lastReframeRef = useRef(0)
  /** 最后一次真正提交给窗口的比例。-1 表示「尺寸不可信，下一帧重试」 */
  const committedScaleRef = useRef(-1)
  const opacityRef = useRef(1)
  const showBubblesRef = useRef(true)
  const lastFrameRef = useRef({ width: 0, height: 0 })
  /** 本次 frame 是按像素包围盒（px）还是按引擎包围盒（gb）算的，调试用 */
  const frameSourceRef = useRef<'px' | 'gb' | 'none'>('none')
  const relayoutBusyRef = useRef(false)
  const relayoutPendingRef = useRef<number | null>(null)
  const lastSpeakRef = useRef(0)
  const lastInteractRef = useRef(0)
  const persistScaleTimer = useRef<number | undefined>(undefined)
  const persistOpacityTimer = useRef<number | undefined>(undefined)
  /** 调试用：累计点击数与本轮最后一次 invoke 错误 */
  const clickCountRef = useRef(0)
  const lastErrorRef = useRef('')

  /** 当前人格（A1）：台词池与 cue 表情偏好；配置 / 宠物切换后立即生效 */
  const personaRef = useRef<PersonaDoc | null>(null)
  const personaIdRef = useRef('default')
  const personaSeqRef = useRef(0)
  /** 当前皮肤 id：用于识别 config:changed 里的切宠物（换人格） */
  const skinIdRef = useRef<string | null>(null)
  /** 当前皮肤 manifest 自带的台词池（人格未覆盖时使用） */
  const skinLinesRef = useRef<Record<string, string[]> | null>(null)

  /** 重新载入当前宠物的人格：以宠物文件夹的 persona.yaml 为准（可被「编辑…」单独修改），
   *  读不到再回落全局人格库的 id（幂等：只认最后一次请求的结果） */
  const refreshPersona = useCallback(async (idRaw?: string | null) => {
    const id = normalizePersonaId(idRaw)
    personaIdRef.current = id
    const seq = (personaSeqRef.current += 1)
    try {
      const detail = await petPersonaGet()
      if (personaSeqRef.current === seq) personaRef.current = detail.persona
      return
    } catch {
      /* 宠物人格文件缺失 / 损坏：回落全局人格库 */
    }
    try {
      const detail = await personaGet(id)
      if (personaSeqRef.current === seq) personaRef.current = detail.persona
    } catch {
      try {
        const fallback = await personaGet('default')
        if (personaSeqRef.current === seq) personaRef.current = fallback.persona
      } catch {
        if (personaSeqRef.current === seq) personaRef.current = null
      }
    }
  }, [])

  /**
   * 按皮肤类型准备画布
   *
   * 只有 Live2D 与 3D 走 WebGL，其余（Spine / 静态图 / 视频 / 序列帧）都用 Canvas2D。
   * 类型没变就复用同一张，变了就换新的 —— 旧画布上的上下文无法切换类型。
   * 注意换画布**不动窗口尺寸**：尺寸由随后的 relayout 按新内容重新算。
   */
  const ensureCanvas = useCallback((kind: SkinType): HTMLCanvasElement | null => {
    const host = stageRef.current
    if (!host) return null

    const want = kind === 'live2d' || kind === 'model3d' ? 'webgl' : '2d'
    const current = canvasRef.current
    // WebGL 上下文一旦销毁就无法在同一张 canvas 上重建（getContext 会拿到丢上下文），
    // 所以 webgl 每次都换新画布；2D 的画布可以放心复用。
    if (
      want === '2d' &&
      current &&
      current.dataset.mode === want &&
      current.parentElement === host
    ) {
      return current
    }

    // 旧画布必须真的从 DOM 摘掉：WebGL 上下文不释放会一直占着显存
    current?.remove()

    const canvas = document.createElement('canvas')
    canvas.className = 'pet-canvas'
    canvas.dataset.mode = want
    host.appendChild(canvas)
    canvasRef.current = canvas
    return canvas
  }, [])

  /**
   * 按内容包围盒把窗口收到刚好装下角色
   *
   * 为什么必须先 `tick` 一帧：新皮肤 `load()` 完成后画布上还没有内容（首帧在 tick 里画），
   * 此时取像素包围盒会读到全透明，直接 return，窗口就永远停在初始的 320×320。
   *
   * 为什么串行：换肤与缩放可能在同一帧各调一次，两次 `setPetFrame` 交错会让窗口
   * 「先变高再变矮」，位置（脚底锚定）也跟着算错一截。排队执行，后到的覆盖先到的。
   */
  const relayout = useCallback(async (nextScale?: number) => {
    // 不传参数表示「按当前比例重排」。这里必须落一个具体值：
    // 否则 pending 为 null，下面的 while 一次都不执行，窗口永远不会收紧。
    relayoutPendingRef.current = nextScale ?? scaleRef.current
    if (relayoutBusyRef.current) return
    relayoutBusyRef.current = true

    try {
      while (relayoutPendingRef.current !== null) {
        const target = relayoutPendingRef.current
        relayoutPendingRef.current = null
        await applyFrame(target)
      }
    } finally {
      relayoutBusyRef.current = false
    }

    async function applyFrame(target: number): Promise<void> {
      const canvas = canvasRef.current
      const renderer = rendererRef.current
      if (!canvas || !renderer) return

      renderer.tick(1 / 60)

      // 3D 声明了 boundsAuthoritative：相机按画布比例取景，用像素测量会形成
      // 「窗口变窄 → 模型变小 → 更窄」的正反馈，所以直接采信渲染器报告的框
      const measured = renderer.boundsAuthoritative ? null : pixelBounds(canvas)
      const reported = renderer.getBounds()
      const fallback = reported.width > 0 && reported.height > 0 ? reported : null
      const source = measured ?? fallback
      frameSourceRef.current = measured ? 'px' : fallback ? 'gb' : 'none'
      // 量不到内容就当作「没提交」：让阻尼下一帧再试，否则这次比例会被记成已提交、
      // 窗口永远停在旧尺寸上（画布刚切、首帧还没画出来时就是这种状态）
      if (!source) {
        committedScaleRef.current = -1
        return
      }

      const aspect = source.width / source.height
      if (!Number.isFinite(aspect) || aspect <= 0) {
        committedScaleRef.current = -1
        return
      }

      const height = Math.min(
        MAX_SIDE,
        Math.max(MIN_SIDE, Math.round(BASE_CONTENT_HEIGHT * target)),
      )
      const width = Math.min(MAX_SIDE, Math.max(MIN_SIDE, Math.round(height * aspect)))

      const last = lastFrameRef.current
      if (Math.abs(width - last.width) < 2 && Math.abs(height - last.height) < 2) return
      // 首帧（last 为 0）说明刚启动、窗口还是默认尺寸：
      // 此时要沿用配置里的左上角，不能按底部中心重算，否则每次启动都向右漂。
      const isFirstFrame = last.width === 0
      lastFrameRef.current = { width, height }

      try {
        await setPetFrame(width, height, isFirstFrame)
      } catch {
        // 窗口尺寸改不动不影响渲染，角色只是待在原尺寸窗口里；允许下次重试
        committedScaleRef.current = -1
      }
    }
  }, [])

  /**
   * 截一张皮肤缩略图交给皮肤库
   *
   * 为什么在宠物窗口做：缩略图必须长得和真实渲染一致，而只有这里才有渲染器。
   * 后端重新解析素材再画一遍等于把整套渲染逻辑复制一份，且每种类型都要写一次。
   */
  const captureSkinThumbnail = useCallback(async (skinId: string) => {
    const canvas = canvasRef.current
    if (!canvas) return

    // 等两帧：`load()` 之后首帧才画上去，紧接着截会拿到一张全透明的图
    await new Promise<void>((resolve) => {
      window.requestAnimationFrame(() => window.requestAnimationFrame(() => resolve()))
    })

    try {
      await skinsSetThumbnail(skinId, await captureThumbnail(canvas))
    } catch (err) {
      // 缩略图只是列表里的小图，失败不影响宠物使用
      lastErrorRef.current = `thumb ${describeError(err)}`
    }
  }, [])

  /**
   * 缩放阻尼：把实际比例逐帧靠近滚轮累积的目标值
   *
   * 只改 `scaleRef` 而不重排没有意义（画面不会变），所以每走一步都要提交窗口重排；
   * 但 resize 比画面重排贵得多，按 `SCALE_REFRAME_MS` 节流。`relayout` 内部本身
   * 是串行合并的（后到的覆盖先到的），节流期间不会堆积。
   *
   * 两条不能省的规则（都是实测踩过的）：
   *   1. **收敛那一帧必须无视节流提交**。否则最后一步正好落在节流窗口内时会被丢掉，
   *      而下一帧 `scaleRef === target` 直接走人，窗口就永远停在半路（实测：滚一格
   *      放大，窗口从 736 停在 739，差 29px 再也不动）。
   *   2. **中间值不许四舍五入**。阻尼每帧只走剩余差值的 4%~15%，一格约 0.005~0.015，
   *      一旦 round 到两位小数就会把一小步压回原值，看起来像「卡住」，于是被判成收敛
   *      直接跳到终点 —— 180Hz 下实测整格位移 26ms 内一跳到底，阻尼形同不存在。
   *      收尾只靠 `SCALE_SNAP` 与写入配置时的 `round2`。
   */
  const stepScaleDamping = useCallback(
    (dt: number) => {
      const target = scaleTargetRef.current

      if (scaleRef.current !== target) {
        // 指数阻尼：与帧率无关，30fps 与 60fps 手感一致
        const k = 1 - Math.exp(-Math.max(dt, 0) / SCALE_DAMPING_SEC)
        const next = scaleRef.current + (target - scaleRef.current) * k
        scaleRef.current = Math.abs(target - next) < SCALE_SNAP ? target : next
      }

      const settled = scaleRef.current === target
      const now = performance.now()
      if (!settled && now - lastReframeRef.current < SCALE_REFRAME_MS) return
      if (committedScaleRef.current === scaleRef.current) return

      lastReframeRef.current = now
      committedScaleRef.current = scaleRef.current
      void relayout(scaleRef.current)
    },
    [relayout],
  )

  const persistScale = useCallback((value: number) => {
    if (persistScaleTimer.current !== undefined) window.clearTimeout(persistScaleTimer.current)
    persistScaleTimer.current = window.setTimeout(() => {
      persistScaleTimer.current = undefined
      void patchConfig({ petScale: value }).catch(() => {})
    }, 400)
  }, [])

  /** 写不透明度：先改本地 state 让画面立刻变，再防抖落盘 */
  const applyOpacity = useCallback((value: number, persist = true) => {
    const next = round2(clampOpacity(value))
    if (Math.abs(next - opacityRef.current) < 0.001) return
    opacityRef.current = next
    setOpacity(next)
    if (!persist) return
    if (persistOpacityTimer.current !== undefined) window.clearTimeout(persistOpacityTimer.current)
    persistOpacityTimer.current = window.setTimeout(() => {
      persistOpacityTimer.current = undefined
      void patchConfig({ petOpacity: next }).catch(() => {})
    }, 400)
  }, [])

  const speak = useCallback((trigger: LineTrigger) => {
    if (!showBubblesRef.current) {
      lastErrorRef.current = `mute:${trigger}`
      return
    }
    const now = performance.now()
    if (now - lastSpeakRef.current < SPEAK_GAP_MS) {
      lastErrorRef.current = `gap:${Math.round(now - lastSpeakRef.current)}`
      return
    }
    lastSpeakRef.current = now

    // 台词池优先级：人格 lines（idle 空时用 idleChatter）> 皮肤 manifest.lines > 内置默认
    const line = lineEngine.say(trigger, personaLinesOf(personaRef.current), skinLinesRef.current)
    if (!line) {
      lastErrorRef.current = `noline:${trigger}`
      return
    }
    void sayBubble(line)
      .then((status) => {
        lastErrorRef.current = `say ${status}`
      })
      .catch((err) => {
        // 气泡窗口起不来不影响宠物本身，静默降级；调试时把原因留在 HUD 上
        lastErrorRef.current = `say ${describeError(err)}`
      })
  }, [])

  /** 载入当前皮肤。失败时不留半成品渲染器 */
  const doLoadSkin = useCallback(async () => {
    setStatus({ kind: 'loading' })

    try {
      const [config, list] = await Promise.all([getConfig(), skinsList()])
      const record = list.find((s) => s.id === config.currentSkin) ?? list[0]

      showBubblesRef.current = config.showBubbles ?? true
      applyOpacity(petOpacityOf(config), false)
      skinIdRef.current = config.currentSkin ?? null
      void refreshPersona(config.ai?.persona)

      if (!record) {
        directorRef.current = null
        rendererRef.current?.dispose()
        rendererRef.current = null
        setStatus({ kind: 'empty' })
        return
      }

      // 画布类型跟着皮肤走（Live2D 要 WebGL，其余用 2D）
      const canvas = ensureCanvas(record.skinType)
      if (!canvas) return

      // Spine 素材必须匹配对应主版本的运行时
      const spinePack =
        record.skinType === 'spine' ? await runtimesResolve(record.expectedMajor ?? 4) : null

      const manifest = buildManifest(record)
      const assetBase = toAssetBase(record.dir)
      const dpr = window.devicePixelRatio || 1

      const ctx = { canvas, assetBase, dpr }
      const renderer = await createRenderer(manifest, ctx, {
        spinePack: spinePack ?? undefined,
        assetBase,
      })

      // 尺寸由 load() 内部建立（那时 ctx 才绑定），这里不再预先 resize
      await renderer.load(manifest, ctx)
      skinLinesRef.current = manifest.lines ?? null

      // 先挂新的再释放旧的，避免中间出现一帧空白闪烁
      rendererRef.current?.dispose()
      rendererRef.current = renderer
      directorRef.current = new PetDirector(
        manifest,
        renderer,
        normalizePetBehavior(config.petBehavior),
        { trace: (message) => devTrace('pet', message) },
      )
      lastFrameRef.current = { width: 0, height: 0 }
      setStatus({ kind: 'ready' })

      // 换肤后按新内容重新收紧窗口
      void relayout()

      // 皮肤列表还没有缩略图时顺手补一张（只在「从未启用过」时做一次）
      if (!record.thumbPath) void captureSkinThumbnail(record.id)
    } catch (err) {
      directorRef.current = null
      rendererRef.current?.dispose()
      rendererRef.current = null
      setStatus({ kind: 'error', message: describeError(err) })
    }
  }, [applyOpacity, captureSkinThumbnail, ensureCanvas, refreshPersona, relayout])

  /**
   * 载入当前皮肤（串行 + 只保留最新一次）
   *
   * 为什么必须串行：StrictMode 会把 effect 跑两遍，`skin:changed` 与 `skins:changed`
   * 也可能同时到。两次并发加载会在**同一张 canvas** 上建两个 WebGL 上下文，
   * 先完成的那个被 dispose 时把上下文一起销毁，后一个就只能画出黑块。
   * 队列保证同一时刻只有一次加载在跑，令牌保证排队中的旧请求直接作废。
   */
  const loadTokenRef = useRef(0)
  const loadQueueRef = useRef<Promise<void>>(Promise.resolve())

  const loadSkin = useCallback(() => {
    const token = (loadTokenRef.current += 1)
    const next = loadQueueRef.current.then(async () => {
      // 排队期间又来了新请求，本次直接跳过（新请求会做同样的活）
      if (token !== loadTokenRef.current) return
      await doLoadSkin()
    })
    loadQueueRef.current = next.catch(() => {})
    return next
  }, [doLoadSkin])

  // 首次加载 + 皮肤变更时热切换
  useEffect(() => {
    void loadSkin()

    const unlisteners: (() => void)[] = []
    let disposed = false
    // 监听注册是异步的（invoke 返回 unlisten）；若注册完成前 effect 已清理
    // （StrictMode 双挂载 / 窗口卸载），立刻退订，否则会留下重复监听：
    // 同一条 pet:cue 被处理两次，日志里能看到两个动作被连续触发。
    const keep = (fn: () => void): void => {
      if (disposed) fn()
      else unlisteners.push(fn)
    }
    void listen('skin:changed', () => void loadSkin()).then(keep)
    void listen('skins:changed', () => void loadSkin()).then(keep)
    // 设置页保存 / 应用人格后立即刷新台词池与 cue 偏好（人格是宠物文件夹里的独立副本）
    void listen('pet:changed', () => {
      void refreshPersona(personaIdRef.current)
    }).then(keep)
    // 右键「动作」菜单 / 命令 / 将来的交互与 AI：统一经调度器落到渲染器
    void listen<{ actionId: string }>('pet:action', (event) => {
      const actionId = event.payload?.actionId
      if (!actionId) return
      const ok = directorRef.current?.performAction(actionId, { source: '菜单' })
      if (ok === false) {
        console.warn('[pet] 收到未知动作 id：', actionId)
      }
    }).then(keep)
    // 语义 cue 通道（AI 思考/完成/出错、拖放、工具状态）
    void listen<{ cue: PetCueKind; holdSec?: number }>('pet:cue', (event) => {
      const cue = event.payload?.cue
      if (!cue) return
      const holdSec = typeof event.payload?.holdSec === 'number' ? event.payload.holdSec : undefined
      // 人格可给 cue 指定动作/表情名关键词（dragEnd / idle 没有对应 cue 映射）
      const hint =
        cue === 'dragEnd' || cue === 'idle' ? undefined : personaCueHint(personaRef.current, cue)
      directorRef.current?.performCue(cue, { holdSec, hint, source: `cue:${cue}` })
    }).then(keep)

    return () => {
      disposed = true
      for (const fn of unlisteners) fn()
      unlisteners.length = 0
      directorRef.current = null
      rendererRef.current?.dispose()
      rendererRef.current = null
    }
  }, [loadSkin, refreshPersona])

  // 初始缩放与不透明度：读配置
  useEffect(() => {
    void getConfig()
      .then((cfg) => {
        const next = clampScale(cfg.petScale ?? 1)
        scaleRef.current = next
        scaleTargetRef.current = next
        opacityRef.current = clampOpacity(petOpacityOf(cfg))
        setOpacity(opacityRef.current)
      })
      .catch(() => {})
  }, [])

  // 配置变更（右键菜单改缩放/透明度、设置页改开关、其它窗口写配置）
  useEffect(() => {
    let unlisten: (() => void) | undefined
    void listen<AppConfig>('config:changed', ({ payload }) => {
      showBubblesRef.current = payload.showBubbles ?? true
      // 随机节奏 / 手动保持策略热更新：不重载皮肤，下一帧生效
      directorRef.current?.setBehavior(normalizePetBehavior(payload.petBehavior))
      // 切换皮肤 / 人格切换立即生效（台词池 / cue 表情偏好）；皮肤变了必须重读（切到新宠物的人格）
      const nextSkin = payload.currentSkin ?? null
      const nextPersona = normalizePersonaId(payload.ai?.persona)
      if (nextSkin !== skinIdRef.current || nextPersona !== personaIdRef.current) {
        skinIdRef.current = nextSkin
        void refreshPersona(nextPersona)
      }
      // 透明度与缩放互不影响，先各自处理完再做缩放的重排判断，
      // 否则改透明度时会被下面「缩放没变」的提前 return 吞掉。
      const nextOpacity = round2(clampOpacity(petOpacityOf(payload)))
      if (Math.abs(nextOpacity - opacityRef.current) >= 0.001) {
        opacityRef.current = nextOpacity
        setOpacity(nextOpacity)
      }

      const next = clampScale(payload.petScale ?? 1)
      // 只接管「别人改的」缩放。`persistScale` 把自己刚写下去的值原样送回来，
      // 那一路已经由 `stepScaleDamping` 在走了；这里若也跟着把 scale 拉到终点，
      // 阻尼就变成一跳到底（实测 2.41 → 2.5 只用 34ms，肉眼就是硬切换）。
      if (Math.abs(next - scaleTargetRef.current) >= 0.001) {
        // 托盘菜单 / 设置页改的值也走阻尼，和滚轮同一种手感
        scaleTargetRef.current = next
      }
    }).then((fn) => {
      unlisten = fn
    })
    return () => unlisten?.()
  }, [refreshPersona])

  // 尺寸跟随窗口（多显示器 / DPI 变化时也要重算）。这里只重排渲染，不改窗口尺寸，
  // 否则会和 relayout 形成互相触发的死循环。
  // 观察宿主而不是 canvas 本身：换肤可能换掉 canvas，观察旧元素会失效。
  useEffect(() => {
    const host = stageRef.current
    if (!host) return

    const apply = (): void => {
      rendererRef.current?.resize(
        host.clientWidth || 320,
        host.clientHeight || 320,
        window.devicePixelRatio || 1,
      )
    }

    const observer = new ResizeObserver(apply)
    observer.observe(host)
    return () => observer.disconnect()
  }, [])

  // 渲染循环
  useEffect(() => {
    // 句柄必须是本 effect 私有的，不能放共享 ref：
    // 这个 effect 在依赖变化（换肤后 stepScaleDamping 换新）与 HMR 时会重跑，
    // 若句柄共用同一个 ref，旧循环的最后一次赋值会覆盖新句柄，cleanup 只取消得掉一个，
    // 剩下的循环继续跑 —— 实测每个旧循环都还在 tick，累计到 170fps、动画 3 倍速。
    let raf: number | null = null
    let running = true

    const loop = (ts: number): void => {
      const prev = lastTsRef.current
      lastTsRef.current = ts
      const dt = prev ? (ts - prev) / 1000 : 1 / 60
      rendererRef.current?.tick(dt)
      directorRef.current?.tick(dt)
      stepScaleDamping(dt)
      raf = running ? requestAnimationFrame(loop) : null
    }

    const start = (): void => {
      if (!running || raf !== null) return
      // 重新起跑时基准时间已过期，丢掉上一段的时间差，否则第一帧会拿到一个巨大的 dt
      lastTsRef.current = 0
      raf = requestAnimationFrame(loop)
    }

    const stop = (): void => {
      if (raf !== null) cancelAnimationFrame(raf)
      raf = null
    }

    start()

    // 窗口隐藏时停掉循环，别让后台窗口白烧 CPU
    const onVisibility = (): void => {
      if (document.hidden) stop()
      else start()
    }

    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      running = false
      document.removeEventListener('visibilitychange', onVisibility)
      stop()
    }
  }, [stepScaleDamping])

  // 闲置自言自语：别的窗口可见性变化不参与，只认「有没有人戳过它」
  useEffect(() => {
    lastInteractRef.current = performance.now()
    const id = window.setInterval(() => {
      if (performance.now() - lastInteractRef.current < IDLE_TALK_MS) return
      // 不是每次检查都开口，否则会变成定时播报
      if (Math.random() > 0.35) return
      lastInteractRef.current = performance.now()
      speak('idle')
    }, 20_000)
    return () => window.clearInterval(id)
  }, [speak])

  // 启动问候：延迟一点，等窗口定位与首帧渲染稳定
  useEffect(() => {
    if (status.kind !== 'ready') return
    const id = window.setTimeout(() => speak('greet'), 1400)
    return () => window.clearTimeout(id)
  }, [status.kind, speak])

  // 调试 HUD：实时回报包围盒与画布尺寸，排查「角色偏小 / 被裁」用
  useEffect(() => {
    if (!debug) return
    const id = window.setInterval(() => {
      const r = rendererRef.current
      const c = canvasRef.current
      if (!r) {
        setHud('no renderer')
        return
      }
      const b = r.getBounds()
      const p = c ? pixelBounds(c) : null
      let tex = ''
      try {
        const info = (
          r as unknown as {
            debugInfo?: { textures: string; currentExpression: string | null; coreVersion: string }
          }
        ).debugInfo
        if (info) {
          tex = `${info.textures} · core ${info.coreVersion} · exp ${info.currentExpression ?? '-'}`
        }
      } catch (err) {
        tex = `throw ${describeError(err)}`
      }
      const rect = c?.getBoundingClientRect()
      setHud(
        `gb ${b.x.toFixed(0)},${b.y.toFixed(0)} ${b.width.toFixed(0)}×${b.height.toFixed(0)}` +
          ` · px ${p ? `${p.x},${p.y} ${p.width}×${p.height}` : 'n/a'}` +
          ` · rect ${rect ? `${rect.left.toFixed(0)},${rect.top.toFixed(0)} ${rect.width.toFixed(0)}×${rect.height.toFixed(0)}` : 'n/a'}` +
          ` · cbuf ${c?.width ?? 0}×${c?.height ?? 0}` +
          ` · win ${window.innerWidth}×${window.innerHeight}` +
          ` · scale ${scaleRef.current.toFixed(2)}` +
          ` · op ${opacityRef.current.toFixed(2)}` +
          ` · from ${frameSourceRef.current}` +
          ` · tex ${tex}` +
          ` · clk ${clickCountRef.current}` +
          (lastErrorRef.current ? ` · err ${lastErrorRef.current}` : ''),
      )
    }, 400)
    return () => window.clearInterval(id)
  }, [debug])

  // 位置记忆：拖动结束后把物理坐标写回配置，下次启动在原地出现。
  // 用窗口的 moved 事件而不是 pointerup —— 拖动交给系统拖拽循环后，
  // 窗口收不到 pointerup。坐标单位是物理像素，与后端 set_position 一致。
  useEffect(() => {
    let timer: number | undefined
    let unlisten: (() => void) | undefined

    void getCurrentWindow()
      .onMoved(({ payload }) => {
        if (timer !== undefined) window.clearTimeout(timer)
        timer = window.setTimeout(() => {
          void patchConfig({ petPosition: [payload.x, payload.y] }).catch(() => {
            // 位置写不进去不影响宠物运行，静默降级
          })
        }, 600)
      })
      .then((fn) => {
        unlisten = fn
      })

    return () => {
      if (timer !== undefined) window.clearTimeout(timer)
      unlisten?.()
    }
  }, [])

  // ---- 交互 ----

  /** M4：显式交互状态机（IDLE / REACTING / DRAGGING） */
  const interactionRef = useRef<PetInteractionMachine>(new PetInteractionMachine())
  const lastUpRef = useRef(0)
  const lastWheelRef = useRef(0)

  const onPointerDown = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return
    interactionRef.current.pointerDown(e.clientX, e.clientY, performance.now())
    lastInteractRef.current = performance.now()
  }, [])

  const onPointerMove = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    // 眼神跟随：光标相对画布的归一化坐标（-1..1），中心为 0。
    // 放在拖拽判断之前 —— 拖动过程中角色也应该看着光标。
    const canvas = canvasRef.current
    const renderer = rendererRef.current
    if (canvas && renderer) {
      const rect = canvas.getBoundingClientRect()
      if (rect.width > 0 && rect.height > 0) {
        const nx = ((e.clientX - rect.left) / rect.width) * 2 - 1
        const ny = ((e.clientY - rect.top) / rect.height) * 2 - 1
        renderer.setLookAt({ x: Math.max(-1, Math.min(1, nx)), y: Math.max(-1, Math.min(1, ny)) })
      }
    }

    // 超过 4px 才从 REACTING 进入 DRAGGING；状态机返回 true 时启动系统拖拽
    if (!interactionRef.current.pointerMove(e.clientX, e.clientY, 4)) return
    void getCurrentWindow().startDragging()
  }, [])

  /** 光标离开窗口时视线回到正中，否则角色会一直盯着最后那个方向 */
  const onPointerLeave = useCallback(() => {
    rendererRef.current?.setLookAt(null)
  }, [])

  const onPointerCancel = useCallback(() => {
    interactionRef.current.cancel()
  }, [])

  const onPointerUp = useCallback(() => {
    const result = interactionRef.current.pointerUp(performance.now())
    if (result.outcome === 'none') return
    if (result.outcome === 'drag-end') {
      speak('dragEnd')
      return
    }

    const director = directorRef.current
    if (!director) return

    const now = performance.now()
    const isDouble = now - lastUpRef.current < 320
    // 双击后清零，避免「三连击」被算成两次双击
    lastUpRef.current = isDouble ? 0 : now
    lastInteractRef.current = now
    clickCountRef.current += 1

    // 双击只发 doubleClick，不再顺带发一次 click：
    // 两个事件几乎同时到达，「单击换表情 + 双击播动作」会互相顶掉
    // （Live2D 侧表现为动作刚起来就被表情复位）。
    try {
      const cue = isDouble ? 'doubleClick' : 'click'
      // 人格可给点击 / 双击指定动作或表情名关键词
      const hint = personaCueHint(personaRef.current, cue)
      if (!director.performCue(cue, { hint })) lastErrorRef.current = `cue ${cue}: 无可用动作`
    } catch (err) {
      lastErrorRef.current = `act ${describeError(err)}`
    }

    try {
      speak(isDouble ? 'doubleClick' : 'click')
    } catch (err) {
      lastErrorRef.current = `spk ${describeError(err)}`
    }

    // 养成：单击 = 摸摸头，双击 = 陪玩（每日上限由后端控制；失败不打扰交互）
    void growthAction(isDouble ? 'play' : 'pet').catch(() => undefined)

    // 双击唤起聊天窗（A0：基础聊天窗入口；单击仍只做点击回应）
    if (isDouble) {
      void openAppWindow('chat').catch((err: unknown) => {
        lastErrorRef.current = `chat ${describeError(err)}`
      })
    }
  }, [speak])

  const onWheel = useCallback(
    (e: React.WheelEvent<HTMLDivElement>) => {
      const now = performance.now()
      if (now - lastWheelRef.current < WHEEL_GAP_MS) return
      lastWheelRef.current = now

      // 横向滚轮 / 触控板的 deltaY=0 不该被当成「放大」
      if (e.deltaY === 0) return
      const dir = e.deltaY > 0 ? -1 : 1

      // Ctrl + 滚轮改不透明度，普通滚轮改缩放。
      //
      // WebView2 自带 Ctrl+滚轮缩放网页，会让整个界面（含宠物）被放大，
      // 必须在窗口配置里关掉 browser zoom 热键才轮到我们接管，
      // 见 tauri.conf.json 的 zoomHotkeysEnabled。
      if (e.ctrlKey) {
        lastInteractRef.current = now
        applyOpacity(opacityRef.current + dir * OPACITY_STEP)
        return
      }

      // 只累积目标值，真正的缩放由帧循环里的阻尼逐帧推进（见 stepScaleDamping）
      const next = clampScale(round2(scaleTargetRef.current + dir * SCALE_STEP))
      if (next === scaleTargetRef.current) return

      scaleTargetRef.current = next
      lastInteractRef.current = now
      persistScale(next)
    },
    [applyOpacity, persistScale],
  )

  return (
    <div
      className="pet-window window-transparent"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerCancel}
      onPointerLeave={onPointerLeave}
      onWheel={onWheel}
      onContextMenu={(e) => {
        // 原生菜单由后端构建，这里只负责拦住浏览器的默认菜单
        e.preventDefault()
        void showPetMenu().catch((err) => {
          lastErrorRef.current = `menu ${describeError(err)}`
        })
      }}
    >
      {/* 画布由 ensureCanvas 按皮肤类型创建并挂在这里（见上方注释） */}
      <div ref={stageRef} className="pet-canvas-host" style={{ opacity }} />

      {status.kind === 'error' && (
        <div className="pet-notice" role="alert">
          <div className="pet-notice-title">皮肤加载失败</div>
          <div className="pet-notice-body">{status.message}</div>
          <div className="pet-notice-hint">
            右键菜单 →「设置…」→「渲染器」导入对应主版本的运行时，或换一份素材
          </div>
        </div>
      )}

      {status.kind === 'empty' && (
        <div className="pet-notice">
          <div className="pet-notice-title">还没有皮肤</div>
          <div className="pet-notice-hint">托盘右键 →「设置」→「皮肤」，导入自己的素材</div>
        </div>
      )}

      {debug && (
        <div className="pet-hud">
          <span>{status.kind}</span>
          <span className="numeric">{hud}</span>
        </div>
      )}

      {/* A5：定时任务宿主（仅在收到 task:trigger 时懒加载 AI 运行器） */}
      <TaskRunnerHost />
      <AiQuickChatHost />
    </div>
  )
}
