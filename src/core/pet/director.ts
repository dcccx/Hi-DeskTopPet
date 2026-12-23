import type { ActionSpec, SkinManifest, PetRenderer } from '@/core/renderer/types'
import { ACTION_IDLE_ID } from '@/core/renderer/types'
import { normalizePetBehavior } from './behavior'
import type { PetBehaviorConfig } from '@/core/api'

/**
 * PetDirector —— 宠物表演统一调度器
 *
 * 为什么从各渲染器里收出来：
 *   1. 随机节奏（开关 / 间隔 / 表情概率）与手动保持策略是**用户可配**的，渲染器各自
 *      计时会出现「设置改了但有的类型没反应」；
 *   2. 视频 / 序列帧 / 3D 原来没有随机池，每种都抄一份随机逻辑会越来越分叉；
 *   3. 将来的 AI（思考）、拖图标到宠物、点击反馈都需要一个**语义入口**，而不是让
 *      调用方记住某只皮肤的视频文件名。
 *
 * 职责边界：
 *   - 渲染器只负责「播」：`playAction(spec)` / `setExpression(name|null)`，不随机、不计时
 *   - 这里负责「何时播、播什么、保持多久」：随机轮播、手动保持、点击/双击、
 *     以及 `think` / `drop` / `success` / `error` 这类语义 cue 的动作解析
 *
 * 动作池全部从 `manifest.actions` 现算（见 `buildActionPools`）：换肤/重新导入后
 * 由 PetWindow 重建 director，没有第二份需要同步的缓存。
 */

/** 语义 cue：交互与将来的 AI / 拖放都走这一套名字 */
export type PetCueKind =
  'click' | 'doubleClick' | 'dragEnd' | 'think' | 'drop' | 'success' | 'error' | 'idle'

export interface PetCueOptions {
  /** 保持秒数。省略时：语义 cue 的循环动作保持到下一次 cue / 回待机；点击反馈不保持 */
  holdSec?: number
  /**
   * 人格给的动作 / 表情名关键词（A1 `persona.cues`）：命中当前皮肤的动作优先于默认池。
   * 例如人格把 `think` 设为「摸鱼」，思考时就优先播名字带「摸鱼」的动作/表情。
   */
  hint?: string
  /** 调试日志里的来源标记 */
  source?: string
}

export interface PetDirectorOptions {
  /** 注入随机数（测试用），默认 Math.random */
  rng?: () => number
  /** 调试日志回调（PetWindow 接到 devTrace） */
  trace?: (message: string) => void
}

/** 随机表情保持多久后自动复位（秒） */
export const RANDOM_EXPRESSION_HOLD_SEC = 12

/** 动作池：一次算好，随机与 cue 都从这里取 */
export interface ActionPools {
  byId: Map<string, ActionSpec>
  idle: ActionSpec | null
  /** Live2D 独立表情（叠加层） */
  expressions: ActionSpec[]
  /** 随机动作池（已按皮肤类型筛过；不含表情与待机基准） */
  random: ActionSpec[]
  click: ActionSpec[]
  doubleClick: ActionSpec[]
  think: ActionSpec[]
  drop: ActionSpec[]
  success: ActionSpec[]
  error: ActionSpec[]
  thinkExpressions: ActionSpec[]
  dropExpressions: ActionSpec[]
  successExpressions: ActionSpec[]
  errorExpressions: ActionSpec[]
}

/** 氛围动作关键词：只让「待机 / 悠闲 / 碎碎念」这类不抢戏的片段参与视频 / 帧随机 */
const AMBIENT_RE =
  /待机|呼吸|悠闲|东张西望|张望|踱步|碎碎念|小憩|发呆|伸懒腰|摇摆|摇晃|哼歌|哼唱|idle|breathe|breath|hum|wander|relax|sway|daydream|doodle|look[\s_-]*around/i

/** 明确不适合作为氛围随机的片段（彩蛋、点击回应、工作状态之外的大动作等） */
const NOT_AMBIENT_RE =
  /点击回应|彩蛋|侧边栏|睡觉[\s_-]*(开始|起来)|被弹飞|哈气|攻击|受击|死亡|attack|hit|die|dead|skill/i

const CUE_ACTION_PATTERNS = {
  click: /点击回应|点击|click|tap|poke/i,
  doubleClick: /双击|double[\s_-]*click|跃动|欢呼|cheer/i,
  think: /思考|think|ponder/i,
  drop: /拖拽|悬空|drop|drag|接住/i,
  success: /庆祝|雀跃|成功|celebrate|success/i,
  error: /失败|出错|生气|沮丧|叹气|冒汗|气急|error|fail/i,
} as const

const CUE_EXPRESSION_PATTERNS = {
  think: /问号|疑惑|思考|发呆|晕/,
  drop: /被吓|惊讶|震惊|感叹号/,
  success: /开心兴奋|爱心眼|星星眼|冒爱心/,
  error: /生气|悲伤|大哭|阴暗|流汗/,
} as const

function actionText(action: ActionSpec): string {
  return `${action.label} ${action.name ?? ''} ${action.src ?? ''}`
}

/** 从动作清单里挑出待机基准：优先 manifest 给的 id，其次按命名习惯猜 */
function pickIdle(actions: ActionSpec[], manifest: SkinManifest): ActionSpec | null {
  const byId = new Map(actions.map((a) => [a.id, a]))
  if (manifest.idleActionId) {
    const hit = byId.get(manifest.idleActionId)
    if (hit) return hit
  }
  const motions = actions.filter((a) => a.kind !== 'expression')
  return (
    motions.find((a) => a.looping && /idle|待机|呼吸|wait|stand|loop/i.test(actionText(a))) ??
    motions.find((a) => a.kind === 'frames') ??
    motions[0] ??
    null
  )
}

/**
 * 由 manifest 现算动作池
 *
 * 随机池按皮肤类型分别处理：
 *   - Spine / Live2D / 3D：动作本身有「一次性 / 循环」语义，可以随机非待机动作
 *     （3D 与 Spine 一次性播完自动回待机，Live2D 动作组由库收尾）
 *   - Video：每段都是循环换源，只收名字像氛围待机的片段（不含彩蛋 / 点击回应 /
 *     睡觉起止等），没有匹配就不随机（宁可不随机，不乱切）
 *   - Frames：多组素材把所有组（含待机组）放进池里轮换，抽到待机组等于回待机；
 *     单组素材没有可轮换的，池子为空
 */
export function buildActionPools(manifest: SkinManifest): ActionPools {
  const actions = manifest.actions ?? []
  const byId = new Map(actions.map((a) => [a.id, a]))
  const idle = pickIdle(actions, manifest)
  const expressions = actions.filter((a) => a.kind === 'expression')
  const allMotions = actions.filter((a) => a.kind !== 'expression')
  const motions = allMotions.filter((a) => a.id !== idle?.id)

  let random: ActionSpec[]
  if (manifest.type === 'video') {
    random = allMotions.filter((a) => {
      const text = actionText(a)
      return AMBIENT_RE.test(text) && !NOT_AMBIENT_RE.test(text)
    })
  } else if (manifest.type === 'frames') {
    random = motions.length > 0 ? allMotions : []
  } else if (manifest.type === 'static') {
    random = []
  } else {
    // 上限防素材里上百个动画把菜单/池子撑爆，顺序保持素材原序便于预期
    random = motions.slice(0, 24)
  }

  const matchActions = (re: RegExp): ActionSpec[] => motions.filter((a) => re.test(actionText(a)))
  const matchExpressions = (re: RegExp): ActionSpec[] =>
    expressions.filter((a) => re.test(actionText(a)))

  return {
    byId,
    idle,
    expressions,
    random,
    click: matchActions(CUE_ACTION_PATTERNS.click),
    doubleClick: matchActions(CUE_ACTION_PATTERNS.doubleClick),
    think: matchActions(CUE_ACTION_PATTERNS.think),
    drop: matchActions(CUE_ACTION_PATTERNS.drop),
    success: matchActions(CUE_ACTION_PATTERNS.success),
    error: matchActions(CUE_ACTION_PATTERNS.error),
    thinkExpressions: matchExpressions(CUE_EXPRESSION_PATTERNS.think),
    dropExpressions: matchExpressions(CUE_EXPRESSION_PATTERNS.drop),
    successExpressions: matchExpressions(CUE_EXPRESSION_PATTERNS.success),
    errorExpressions: matchExpressions(CUE_EXPRESSION_PATTERNS.error),
  }
}

function pickFromPool<T extends { id: string }>(
  pool: T[],
  rng: () => number,
  excludeId?: string | null,
): T | undefined {
  if (pool.length === 0) return undefined
  const filtered = excludeId ? pool.filter((item) => item.id !== excludeId) : pool
  const source = filtered.length > 0 ? filtered : pool
  const index = Math.min(source.length - 1, Math.max(0, Math.floor(rng() * source.length)))
  return source[index]
}

interface ActiveExpression {
  action: ActionSpec
  /** null = 一直保持到被替换 / 回待机 */
  remaining: number | null
  manual: boolean
}

interface ManualPin {
  action: ActionSpec
  /** null = 保持到被替换 / 回待机 */
  remaining: number | null
}

export class PetDirector {
  private readonly manifest: SkinManifest
  private readonly renderer: PetRenderer
  private readonly pools: ActionPools
  private readonly rng: () => number
  private readonly trace: (message: string) => void

  private behavior: PetBehaviorConfig
  private randomTimer = 0
  /** 当前叠在动作上的 Live2D 表情（有值时随机轮播暂停，等它退场） */
  private activeExpression: ActiveExpression | null = null
  /** 手动选中的循环动作（视频 / 帧 / 循环骨骼）保持期间暂停随机 */
  private manualPin: ManualPin | null = null
  private currentAction: ActionSpec | null = null

  constructor(
    manifest: SkinManifest,
    renderer: PetRenderer,
    behavior?: Partial<PetBehaviorConfig> | null,
    options: PetDirectorOptions = {},
  ) {
    this.manifest = manifest
    this.renderer = renderer
    this.behavior = normalizePetBehavior(behavior)
    this.pools = buildActionPools(manifest)
    this.rng = options.rng ?? Math.random
    this.trace = options.trace ?? (() => {})
    this.randomTimer = this.pickDelay()
    // 视频等需要上层回收的一次性动作：片尾由渲染器回报，回待机基准并恢复随机计时
    this.renderer.onActionEnded = (actionId) => this.handleActionEnded(actionId)
  }

  /**
   * 渲染器报告一次性动作播完
   *
   * 只认「当前动作 + 非循环」：过期的 ended（换肤 / 用户已手动切到别的动作）直接忽略，
   * 否则会把用户刚点的动作顶掉。
   */
  private handleActionEnded(actionId: string): void {
    const current = this.currentAction
    if (!current || current.id !== actionId || current.looping) return
    this.trace(`${current.label} 播完`)
    this.playIdleNow('动作结束')
  }

  /** 读当前行为配置的副本（调试 / HUD 用） */
  behaviorSnapshot(): PetBehaviorConfig {
    return { ...this.behavior }
  }

  /** 配置热更新：不重载皮肤，只换节奏与保持策略 */
  setBehavior(next?: Partial<PetBehaviorConfig> | null): void {
    const was = this.behavior
    const normalized = normalizePetBehavior(next)
    this.behavior = normalized

    if (!normalized.randomEnabled) return
    if (!was.randomEnabled) {
      this.randomTimer = this.pickDelay()
      return
    }
    // 间隔改短时别让旧的长计时继续等下去
    if (this.randomTimer > normalized.maxIntervalSec) {
      this.randomTimer = normalized.maxIntervalSec
    }
    // 正在手动保持的表情/循环动作：把「一直保持」接到新的定时策略上
    if (this.activeExpression?.manual && this.activeExpression.remaining === null) {
      if (normalized.manualHoldSec > 0) this.activeExpression.remaining = normalized.manualHoldSec
    }
    if (this.manualPin && this.manualPin.remaining === null && normalized.manualHoldSec > 0) {
      this.manualPin.remaining = normalized.manualHoldSec
    }
  }

  /** 每帧推进计时：表情保持、手动保持、随机轮播 */
  tick(dt: number): void {
    const step = Math.min(Math.max(Number.isFinite(dt) ? dt : 0, 0), 0.5)

    this.tickExpression(step)
    this.tickManualPin(step)

    if (!this.behavior.randomEnabled) return
    if (this.activeExpression || this.manualPin) return

    this.randomTimer -= step
    if (this.randomTimer > 0) return
    this.randomTimer = this.pickDelay()
    this.playRandom()
  }

  private tickExpression(step: number): void {
    const active = this.activeExpression
    if (!active || active.remaining === null) return
    active.remaining -= step
    if (active.remaining > 0) return

    const name = active.action.name ?? active.action.label
    this.activeExpression = null
    this.renderer.setExpression(null)
    this.randomTimer = this.pickDelay()
    this.trace(`表情 ${name} 到期复位（${active.manual ? '手动保持' : '随机'}）`)
  }

  private tickManualPin(step: number): void {
    const pin = this.manualPin
    if (!pin || pin.remaining === null) return
    pin.remaining -= step
    if (pin.remaining > 0) return
    this.trace(`手动保持到期：${pin.action.label}`)
    this.playIdleNow('手动保持到期')
  }

  /**
   * 菜单 / 命令 / 将来的 AI 指定具体动作入口
   *
   * 返回 false 表示 id 不在当前皮肤的清单里（例如换肤途中点了旧菜单）。
   */
  performAction(actionId: string, options: { source?: string } = {}): boolean {
    const source = options.source ?? 'manual'
    if (actionId === ACTION_IDLE_ID) {
      this.resetToIdle(source)
      return true
    }
    const action = this.pools.byId.get(actionId)
    if (!action) {
      this.trace(`未知动作 id: ${actionId}`)
      return false
    }

    if (this.pools.idle && action.id === this.pools.idle.id) {
      this.resetToIdle(source)
      return true
    }

    if (action.kind === 'expression') {
      const hold = this.behavior.manualHoldSec > 0 ? this.behavior.manualHoldSec : null
      this.applyExpression(action, { remaining: hold, manual: true, source })
      return true
    }

    // 手动选循环动作：按策略保持（0 = 一直保持到被替换 / 回待机）；
    // 一次性动作播完自己回待机，不占随机轮播
    const pinSec = action.looping
      ? this.behavior.manualHoldSec > 0
        ? this.behavior.manualHoldSec
        : null
      : undefined
    this.dispatchAction(action, { source, pinSec })
    return true
  }

  /**
   * 语义 cue 入口：点击 / 双击 / AI 思考 / 拖放 / 成功 / 失败 / 回待机
   *
   * 当前按动作清单的命名习惯挑池子（`点击回应…`、`思考…`、`拖拽…`），
   * 将来接入 AI 与拖放时直接调这个方法，不需要知道皮肤素材细节。
   */
  performCue(cue: PetCueKind, options: PetCueOptions = {}): boolean {
    const source = options.source ?? cue
    if (cue === 'idle') {
      this.resetToIdle(source)
      return true
    }
    if (cue === 'click' || cue === 'doubleClick') {
      return this.performInteractiveCue(cue, source, options.hint)
    }
    if (cue === 'dragEnd') {
      // 拖动结束目前没有专属池：有 `双击/跃动` 类反馈就播一个，否则不打扰
      return this.performInteractiveCue('doubleClick', source, options.hint)
    }
    return this.performSemanticCue(cue, options)
  }

  /**
   * 按人格关键词从当前皮肤里挑动作/表情（动作优先于表情，保持素材顺序）
   *
   * 关键词大小写不敏感，匹配 `label / name / src`；没配置或没命中返回 undefined，
   * 交给默认命名池兜底。
   */
  private pickByHint(hint: string | undefined, excludeId?: string | null): ActionSpec | undefined {
    const needle = hint?.trim().toLowerCase()
    if (!needle) return undefined
    const matches = [...this.pools.byId.values()].filter((action) =>
      actionText(action).toLowerCase().includes(needle),
    )
    if (matches.length === 0) return undefined
    const motions = matches.filter((action) => action.kind !== 'expression')
    const expressions = matches.filter((action) => action.kind === 'expression')
    return (
      pickFromPool(motions, this.rng, excludeId) ?? pickFromPool(expressions, this.rng, excludeId)
    )
  }

  /** 回到待机：清掉表情与手动保持，让随机轮播重新开始计时 */
  resetToIdle(source = 'reset'): void {
    this.playIdleNow(source)
  }

  /* ---------------------------------------------------------------------- */
  /* 内部：随机与分发                                                        */
  /* ---------------------------------------------------------------------- */

  private pickDelay(): number {
    const min = this.behavior.minIntervalSec
    const max = Math.max(min, this.behavior.maxIntervalSec)
    return min + this.rng() * (max - min)
  }

  private playRandom(): void {
    const hasExpressions = this.pools.expressions.length > 0
    const hasActions = this.pools.random.length > 0
    if (!hasExpressions && !hasActions) return

    const wantExpression =
      hasExpressions && (!hasActions || this.rng() < this.behavior.expressionChance)

    if (wantExpression) {
      const expression = pickFromPool(
        this.pools.expressions,
        this.rng,
        this.activeExpression?.action.id,
      )
      if (expression) {
        this.applyExpression(expression, {
          remaining: RANDOM_EXPRESSION_HOLD_SEC,
          manual: false,
          source: '随机',
        })
        return
      }
    }

    if (hasActions) {
      const action = pickFromPool(this.pools.random, this.rng, this.currentAction?.id)
      if (action) {
        this.dispatchAction(action, { source: '随机' })
        return
      }
    }

    if (hasExpressions) {
      const expression = pickFromPool(
        this.pools.expressions,
        this.rng,
        this.activeExpression?.action.id,
      )
      if (expression) {
        this.applyExpression(expression, {
          remaining: RANDOM_EXPRESSION_HOLD_SEC,
          manual: false,
          source: '随机',
        })
      }
    }
  }

  private performInteractiveCue(
    cue: 'click' | 'doubleClick',
    source: string,
    hint?: string,
  ): boolean {
    const hinted = this.pickByHint(hint, this.currentAction?.id)
    if (hinted) {
      if (hinted.kind === 'expression') {
        this.applyExpression(hinted, {
          remaining: RANDOM_EXPRESSION_HOLD_SEC,
          manual: false,
          source,
        })
        return true
      }
      this.dispatchAction(hinted, { source })
      return true
    }
    const pool = cue === 'click' ? this.pools.click : this.pools.doubleClick
    const fromPool = pickFromPool(pool, this.rng, this.currentAction?.id)
    if (fromPool) {
      this.dispatchAction(fromPool, { source })
      return true
    }
    // Live2D：单击默认换一个随机表情（保持 12s 后复位），与原来行为一致；
    // 双击则优先随机一个动作组，播放完由库回到待机
    if (cue === 'click' && this.pools.expressions.length > 0) {
      const expression = pickFromPool(
        this.pools.expressions,
        this.rng,
        this.activeExpression?.action.id,
      )
      if (expression) {
        this.applyExpression(expression, {
          remaining: RANDOM_EXPRESSION_HOLD_SEC,
          manual: false,
          source,
        })
        return true
      }
    }
    const fallback = pickFromPool(this.pools.random, this.rng, this.currentAction?.id)
    if (fallback) {
      this.dispatchAction(fallback, { source })
      return true
    }
    // 帧序列 / 单组素材没有别的动作时：重播当前帧组，至少看得到一次反馈
    if (this.manifest.type === 'frames' && this.currentAction && this.renderer.playAction) {
      this.renderer.playAction(this.currentAction)
      this.randomTimer = this.pickDelay()
      this.trace(`${source} -> 重播 ${this.currentAction.label}`)
      return true
    }
    return false
  }

  private performSemanticCue(
    cue: 'think' | 'drop' | 'success' | 'error',
    options: PetCueOptions,
  ): boolean {
    const source = options.source ?? cue
    const hinted = this.pickByHint(options.hint, this.currentAction?.id)
    if (hinted) {
      if (hinted.kind === 'expression') {
        this.applyExpression(hinted, {
          remaining: typeof options.holdSec === 'number' ? options.holdSec : null,
          manual: false,
          source,
        })
        return true
      }
      const pinSec = hinted.looping
        ? typeof options.holdSec === 'number'
          ? options.holdSec
          : null
        : undefined
      this.dispatchAction(hinted, { source, pinSec })
      return true
    }
    const actionPool = this.pools[cue]
    const action = pickFromPool(actionPool, this.rng, this.currentAction?.id)
    if (action) {
      // 语义 cue 的循环动作默认保持到下一次 cue / 回待机；给 holdSec 则定时让回
      const pinSec = action.looping
        ? typeof options.holdSec === 'number'
          ? options.holdSec
          : null
        : undefined
      this.dispatchAction(action, { source, pinSec })
      return true
    }

    const expressionPool =
      cue === 'think'
        ? this.pools.thinkExpressions
        : cue === 'drop'
          ? this.pools.dropExpressions
          : cue === 'success'
            ? this.pools.successExpressions
            : this.pools.errorExpressions
    const expression = pickFromPool(expressionPool, this.rng, this.activeExpression?.action.id)
    if (expression) {
      this.applyExpression(expression, {
        remaining: typeof options.holdSec === 'number' ? options.holdSec : null,
        manual: false,
        source,
      })
      return true
    }

    this.trace(`cue ${cue}: 当前皮肤没有匹配的动作或表情`)
    return false
  }

  private dispatchAction(
    action: ActionSpec,
    options: { source: string; pinSec?: number | null },
  ): void {
    const renderer = this.renderer
    if (!renderer.playAction) return

    // 动作开始会覆盖表情（Live2D 库内部会 resetExpression），本地状态也要同步清掉
    if (this.activeExpression) {
      this.activeExpression = null
      renderer.setExpression(null)
    }
    this.manualPin = null
    renderer.playAction(action)
    this.currentAction = action
    this.randomTimer = this.pickDelay()
    if (options.pinSec !== undefined && action.looping) {
      this.manualPin = { action, remaining: options.pinSec }
    }
    this.trace(`${options.source} -> ${action.label}`)
  }

  private applyExpression(
    action: ActionSpec,
    options: { remaining: number | null; manual: boolean; source: string },
  ): void {
    const name = action.name ?? action.label
    if (!name) return
    this.manualPin = null
    this.renderer.setExpression(name)
    this.activeExpression = { action, remaining: options.remaining, manual: options.manual }
    const hold = options.remaining === null ? '直到替换' : `hold=${options.remaining.toFixed(0)}s`
    this.trace(`${options.source} 表情 -> ${name}（${hold}）`)
  }

  private playIdleNow(source: string): void {
    if (this.activeExpression) {
      this.activeExpression = null
      this.renderer.setExpression(null)
    }
    this.manualPin = null

    const renderer = this.renderer
    const idle = this.pools.idle
    if (renderer.playAction) {
      if (idle) {
        // 待机基准永远循环：即使素材首段名字不像「待机」，也不能播一遍就停
        renderer.playAction(idle.looping ? idle : { ...idle, looping: true })
        this.currentAction = idle
      } else {
        renderer.playAction({ id: ACTION_IDLE_ID, label: '待机', kind: 'spine' })
        this.currentAction = null
      }
    }
    this.randomTimer = this.pickDelay()
    this.trace(`${source} -> 待机`)
  }
}
