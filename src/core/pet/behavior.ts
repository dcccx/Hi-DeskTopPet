import type { PetBehaviorConfig } from '@/core/api'

/**
 * 宠物表演节奏：预设、范围与归一化
 *
 * 这里只做「纯数据」的事情，不碰渲染器：
 *   - 后端存原始值（`config.petBehavior`），旧配置缺字段时回落到标准档
 *   - 预设（安静 / 标准 / 活泼）只改节奏三件套（间隔下限、间隔上限、表情概率），
 *     手动保持策略是独立开关，不随预设一起被重置
 *   - 前端所有读配置的地方都先过 `normalizePetBehavior`，避免手改配置或旧值
 *     把调度器推进除零 / 负计时
 */

/** 随机间隔下限范围（秒） */
export const MIN_INTERVAL_RANGE = { min: 4, max: 120, step: 1 } as const
/** 随机间隔上限范围（秒） */
export const MAX_INTERVAL_RANGE = { min: 4, max: 300, step: 1 } as const

/** 手动保持档位（秒）：0 = 一直保持到被替换；其余是「定时让回随机」 */
export const MANUAL_HOLD_OPTIONS = [
  { value: 0, label: '一直保持', hint: '直到换动作或「回到待机」' },
  { value: 15, label: '15 秒' },
  { value: 30, label: '30 秒' },
  { value: 60, label: '60 秒' },
] as const

export const PET_BEHAVIOR_DEFAULTS: PetBehaviorConfig = {
  randomEnabled: true,
  minIntervalSec: 9,
  maxIntervalSec: 26,
  expressionChance: 0.5,
  manualHoldSec: 0,
}

export type BehaviorPresetId = 'quiet' | 'standard' | 'lively'

export interface BehaviorPreset {
  id: BehaviorPresetId
  label: string
  description: string
  minIntervalSec: number
  maxIntervalSec: number
  expressionChance: number
}

/** 三档节奏：只描述「多久动一次 / 轮到表情的概率」 */
export const PET_BEHAVIOR_PRESETS: readonly BehaviorPreset[] = [
  {
    id: 'quiet',
    label: '安静',
    description: '隔半分钟才动一下，适合专注',
    minIntervalSec: 18,
    maxIntervalSec: 45,
    expressionChance: 0.5,
  },
  {
    id: 'standard',
    label: '标准',
    description: '随机动作与表情交错，默认节奏',
    minIntervalSec: 9,
    maxIntervalSec: 26,
    expressionChance: 0.5,
  },
  {
    id: 'lively',
    label: '活泼',
    description: '更频繁地换动作，表情也更常冒出来',
    minIntervalSec: 5,
    maxIntervalSec: 14,
    expressionChance: 0.55,
  },
] as const

function finiteOr(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value))
}

/** 归一化：补默认、夹范围、保证 min ≤ max，全部按整数秒取整 */
export function normalizePetBehavior(raw?: Partial<PetBehaviorConfig> | null): PetBehaviorConfig {
  const d = PET_BEHAVIOR_DEFAULTS
  const minIntervalSec = clamp(
    Math.round(finiteOr(raw?.minIntervalSec, d.minIntervalSec)),
    MIN_INTERVAL_RANGE.min,
    MIN_INTERVAL_RANGE.max,
  )
  const maxIntervalSec = clamp(
    Math.round(finiteOr(raw?.maxIntervalSec, d.maxIntervalSec)),
    minIntervalSec,
    MAX_INTERVAL_RANGE.max,
  )
  const expressionChance = clamp(finiteOr(raw?.expressionChance, d.expressionChance), 0, 1)
  const rawHold = finiteOr(raw?.manualHoldSec, d.manualHoldSec)
  const manualHoldSec = rawHold <= 0 ? 0 : clamp(Math.round(rawHold), 5, 600)

  return {
    randomEnabled: typeof raw?.randomEnabled === 'boolean' ? raw.randomEnabled : d.randomEnabled,
    minIntervalSec,
    maxIntervalSec,
    expressionChance,
    manualHoldSec,
  }
}

/** 当前配置对应的预设 id；三项节奏都不匹配时为 `custom` */
export function presetOf(config: PetBehaviorConfig): BehaviorPresetId | 'custom' {
  const hit = PET_BEHAVIOR_PRESETS.find(
    (p) =>
      p.minIntervalSec === config.minIntervalSec &&
      p.maxIntervalSec === config.maxIntervalSec &&
      Math.abs(p.expressionChance - config.expressionChance) < 0.005,
  )
  return hit?.id ?? 'custom'
}

/** 应用某个预设：保留手动保持策略与随机总开关不变 */
export function applyPreset(config: PetBehaviorConfig, preset: BehaviorPreset): PetBehaviorConfig {
  return normalizePetBehavior({
    ...config,
    minIntervalSec: preset.minIntervalSec,
    maxIntervalSec: preset.maxIntervalSec,
    expressionChance: preset.expressionChance,
  })
}
