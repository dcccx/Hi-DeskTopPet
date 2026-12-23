import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { RotateCcw } from 'lucide-react'

import {
  Button,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  Slider,
  Switch,
  cn,
} from '@/ui'
import {
  getConfig,
  patchConfig,
  passthroughHotkey,
  petOpacityOf,
  resetPet,
  sayBubble,
  setClickThrough,
  describeError,
  type AppConfig,
  type HotkeyStatus,
  type PetBehaviorConfig,
} from '@/core/api'
import {
  MAX_INTERVAL_RANGE,
  MIN_INTERVAL_RANGE,
  MANUAL_HOLD_OPTIONS,
  PET_BEHAVIOR_DEFAULTS,
  PET_BEHAVIOR_PRESETS,
  applyPreset,
  normalizePetBehavior,
  presetOf,
  type BehaviorPreset,
} from '@/core/pet/behavior'
import { PageFooter } from '../parts'

/**
 * 宠物
 *
 * 这里放的都是「影响桌面上那只宠物」的开关，和外观页刻意分开：
 * 外观决定界面长什么样，这一页决定宠物怎么动、怎么被点到。
 *
 * 为什么要设置页也能开「点击穿透」：开启后宠物不再接收鼠标事件，
 * 右键菜单就点不出来了。设置窗口是唯一还能操作它的入口。
 */

const SCALE_MIN = 0.4
const SCALE_MAX = 2.5
const SCALE_STEP = 0.1

const OPACITY_MIN = 0.3
const OPACITY_MAX = 1
const OPACITY_STEP = 0.05

export function PetPage() {
  const [config, setConfig] = useState<AppConfig | null>(null)
  const [hotkey, setHotkey] = useState<HotkeyStatus | null>(null)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')

  const reload = useCallback(async () => {
    // 热键状态拿不到不影响设置页使用，各自兜住
    const [cfg, status] = await Promise.all([
      getConfig().catch((err: unknown) => {
        setError(describeError(err))
        return null
      }),
      passthroughHotkey().catch(() => null),
    ])
    if (cfg) setConfig(cfg)
    setHotkey(status)
  }, [])

  useEffect(() => {
    void reload()
  }, [reload])

  // 右键菜单也会改这些值，跟着广播同步，避免页面显示与真实状态不一致
  useEffect(() => {
    let unlisten: (() => void) | undefined
    void listen<AppConfig>('config:changed', ({ payload }) => setConfig(payload)).then((fn) => {
      unlisten = fn
    })
    return () => unlisten?.()
  }, [])

  const scale = clampScale(config?.petScale ?? 1)
  const opacity = clampOpacity(petOpacityOf(config))
  const clickThrough = config?.clickThrough ?? false
  const bubbles = config?.showBubbles ?? true
  const behavior = normalizePetBehavior(config?.petBehavior)
  const preset = presetOf(behavior)
  const holdOptions = (() => {
    const base: { value: number; label: string }[] = MANUAL_HOLD_OPTIONS.map((o) => ({
      value: o.value,
      label: o.label,
    }))
    if (!base.some((o) => o.value === behavior.manualHoldSec)) {
      base.push({ value: behavior.manualHoldSec, label: `${behavior.manualHoldSec} 秒` })
    }
    return base.sort((a, b) => a.value - b.value)
  })()

  /** 写表演节奏：先更新本地让控件立刻跟手，再整对象 patch */
  const saveBehavior = useCallback(async (next: PetBehaviorConfig, hintText?: string) => {
    const normalized = normalizePetBehavior(next)
    setConfig((prev) => (prev ? { ...prev, petBehavior: normalized } : prev))
    try {
      await patchConfig({ petBehavior: normalized })
      setError('')
      if (hintText) setHint(hintText)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const choosePreset = useCallback(
    (next: BehaviorPreset) => {
      void saveBehavior(applyPreset(behavior, next), `节奏已切换为「${next.label}」`)
    },
    [behavior, saveBehavior],
  )

  const changeScale = useCallback(async (next: number) => {
    const value = round1(clampScale(next))
    setConfig((prev) => (prev ? { ...prev, petScale: value } : prev))
    try {
      await patchConfig({ petScale: value })
      setHint(`已设为 ${Math.round(value * 100)}%`)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const changeOpacity = useCallback(async (next: number) => {
    const value = round2(clampOpacity(next))
    setConfig((prev) => (prev ? { ...prev, petOpacity: value } : prev))
    try {
      await patchConfig({ petOpacity: value })
      setHint(`不透明度 ${Math.round(value * 100)}%`)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const toggleClickThrough = useCallback(
    async (enabled: boolean) => {
      try {
        await setClickThrough(enabled)
        setHint(
          enabled
            ? `已开启点击穿透（右键菜单不再响应${hotkey?.shortcut ? `，按 ${formatShortcut(hotkey.shortcut)} 可切回` : ''}）`
            : '已关闭点击穿透',
        )
      } catch (err) {
        setError(describeError(err))
      }
    },
    [hotkey],
  )

  const toggleBubbles = useCallback(async (enabled: boolean) => {
    try {
      await patchConfig({ showBubbles: enabled })
      setHint(enabled ? '已开启气泡台词' : '已关闭气泡台词')
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  /** 只重置本页的字段，不动主题、小工具、快捷键 */
  const resetPage = useCallback(async () => {
    try {
      await setClickThrough(false).catch(() => null)
      await patchConfig({
        petScale: 1,
        petOpacity: 1,
        showBubbles: true,
        petBehavior: PET_BEHAVIOR_DEFAULTS,
      })
      await reload()
      setHint('本页已恢复默认')
    } catch (err) {
      setError(describeError(err))
    }
  }, [reload])

  return (
    <div>
      <header className="mb-6">
        <h1 className="text-base font-semibold text-foreground">宠物</h1>
        <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
          调整宠物的大小、不透明度、位置与交互行为。改动立即生效，不需要重启。
        </p>
      </header>

      <section className="mb-7">
        <div className="mb-2.5 flex items-baseline justify-between">
          <h2 className="text-[13px] font-semibold text-foreground">大小</h2>
          <span className="numeric text-[13px] font-medium text-foreground">
            {Math.round(scale * 100)}%
          </span>
        </div>

        <div className="rounded-lg border border-border bg-card p-3.5">
          <Slider
            value={[scale]}
            min={SCALE_MIN}
            max={SCALE_MAX}
            step={SCALE_STEP}
            onValueChange={([next]) => void changeScale(next ?? scale)}
            aria-label="宠物缩放"
          />
          <div className="mt-1.5 flex justify-between text-[11px] text-muted-foreground">
            <span>{Math.round(SCALE_MIN * 100)}%</span>
            <span>{Math.round(SCALE_MAX * 100)}%</span>
          </div>
          <p className="mt-2.5 text-[11px] leading-relaxed text-muted-foreground">
            缩放时宠物的脚底与水平中心保持不动，只朝头顶方向长，不会突然跳一下。
          </p>
        </div>
      </section>

      <section className="mb-7">
        <div className="mb-2.5 flex items-baseline justify-between">
          <h2 className="text-[13px] font-semibold text-foreground">不透明度</h2>
          <span className="numeric text-[13px] font-medium text-foreground">
            {Math.round(opacity * 100)}%
          </span>
        </div>

        <div className="rounded-lg border border-border bg-card p-3.5">
          <Slider
            value={[opacity]}
            min={OPACITY_MIN}
            max={OPACITY_MAX}
            step={OPACITY_STEP}
            onValueChange={([next]) => void changeOpacity(next ?? opacity)}
            aria-label="宠物不透明度"
          />
          <div className="mt-1.5 flex justify-between text-[11px] text-muted-foreground">
            <span>{Math.round(OPACITY_MIN * 100)}%</span>
            <span>{Math.round(OPACITY_MAX * 100)}%</span>
          </div>
          <p className="mt-2.5 text-[11px] leading-relaxed text-muted-foreground">
            让宠物半透明，不挡住后面的窗口内容。在宠物上按住
            <kbd className="mx-1 rounded border border-border bg-muted px-1 py-0.5 text-[10px]">
              Ctrl
            </kbd>
            滚轮，或用右键菜单里的「不透明度」都能调整。加载提示与调试图标不受影响，调淡了也还看得清。
          </p>
        </div>
      </section>

      <section className="mb-7">
        <h2 className="mb-2.5 text-[13px] font-semibold text-foreground">表演节奏</h2>
        <div className="divide-y divide-border rounded-lg border border-border bg-card">
          <Row
            title="随机动作与表情"
            description="空闲时按下方节奏自动换动作；Live2D 素材还会随机换表情。关闭后只在你点击、选动作或外部触发时变化。"
            control={
              <Switch
                checked={behavior.randomEnabled}
                onCheckedChange={(enabled) =>
                  void saveBehavior(
                    { ...behavior, randomEnabled: enabled },
                    enabled ? '已开启随机表演' : '已关闭随机表演',
                  )
                }
                aria-label="随机动作与表情"
              />
            }
          />

          <div className="px-3.5 py-3">
            <div className="flex items-baseline justify-between gap-3">
              <div>
                <div className="text-[13px] font-medium text-foreground">节奏</div>
                <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                  预设会同时改写间隔与表情概率；手动拖滑块后会变成自定义。
                </p>
              </div>
              <span className="shrink-0 text-[11px] text-muted-foreground">
                {preset === 'custom'
                  ? '自定义'
                  : PET_BEHAVIOR_PRESETS.find((p) => p.id === preset)?.label}
              </span>
            </div>

            <div className="mt-2.5 grid grid-cols-3 gap-2">
              {PET_BEHAVIOR_PRESETS.map((item) => {
                const selected = preset === item.id
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => choosePreset(item)}
                    disabled={!behavior.randomEnabled}
                    aria-pressed={selected}
                    className={cn(
                      'rounded-md border px-2.5 py-2 text-left transition-colors duration-150',
                      'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                      'disabled:cursor-not-allowed disabled:opacity-45',
                      selected
                        ? 'border-primary bg-accent/40'
                        : 'border-border bg-background/40 hover:border-border-strong',
                    )}
                  >
                    <div className="text-[12px] font-medium text-foreground">{item.label}</div>
                    <div className="mt-0.5 text-[10px] leading-snug text-muted-foreground">
                      {item.description}
                    </div>
                  </button>
                )
              })}
            </div>
          </div>

          <div className="space-y-4 px-3.5 py-3">
            <div>
              <div className="flex items-baseline justify-between gap-3">
                <span className="text-[13px] font-medium text-foreground">随机间隔</span>
                <span className="numeric text-[12px] font-medium text-foreground">
                  {behavior.minIntervalSec}–{behavior.maxIntervalSec} 秒
                </span>
              </div>
              <div className="mt-2 space-y-2.5">
                <div>
                  <div className="mb-1 flex justify-between text-[11px] text-muted-foreground">
                    <span>最短</span>
                    <span className="numeric">{behavior.minIntervalSec} 秒</span>
                  </div>
                  <Slider
                    value={[behavior.minIntervalSec]}
                    min={MIN_INTERVAL_RANGE.min}
                    max={MIN_INTERVAL_RANGE.max}
                    step={MIN_INTERVAL_RANGE.step}
                    disabled={!behavior.randomEnabled}
                    onValueChange={([next]) => {
                      const value = Math.round(next ?? behavior.minIntervalSec)
                      void saveBehavior({
                        ...behavior,
                        minIntervalSec: value,
                        maxIntervalSec: Math.max(behavior.maxIntervalSec, value),
                      })
                    }}
                    aria-label="随机间隔下限"
                  />
                </div>
                <div>
                  <div className="mb-1 flex justify-between text-[11px] text-muted-foreground">
                    <span>最长</span>
                    <span className="numeric">{behavior.maxIntervalSec} 秒</span>
                  </div>
                  <Slider
                    value={[behavior.maxIntervalSec]}
                    min={behavior.minIntervalSec}
                    max={Math.max(120, behavior.maxIntervalSec)}
                    step={MAX_INTERVAL_RANGE.step}
                    disabled={!behavior.randomEnabled}
                    onValueChange={([next]) => {
                      const value = Math.round(next ?? behavior.maxIntervalSec)
                      void saveBehavior({
                        ...behavior,
                        maxIntervalSec: Math.max(behavior.minIntervalSec, value),
                      })
                    }}
                    aria-label="随机间隔上限"
                  />
                </div>
              </div>
            </div>

            <div className="border-t border-border pt-3">
              <div className="mb-1.5 flex items-baseline justify-between gap-3">
                <span className="text-[13px] font-medium text-foreground">随机表情概率</span>
                <span className="numeric text-[12px] font-medium text-foreground">
                  {Math.round(behavior.expressionChance * 100)}%
                </span>
              </div>
              <Slider
                value={[behavior.expressionChance * 100]}
                min={0}
                max={100}
                step={5}
                disabled={!behavior.randomEnabled}
                onValueChange={([next]) => {
                  const value = Math.round((next ?? behavior.expressionChance * 100) / 5) * 5
                  void saveBehavior({ ...behavior, expressionChance: value / 100 })
                }}
                aria-label="随机表情概率"
              />
              <p className="mt-1.5 text-[11px] leading-relaxed text-muted-foreground">
                只有 Live2D 素材带独立表情；其它皮肤没有表情，随机时只会播动作（或待机氛围片段）。
                随机表情出现 12 秒后自动复位。
              </p>
            </div>
          </div>

          <Row
            title="手动选择后的保持"
            description="从右键「动作」里选的表情或循环动作保持多久；到点回到待机并恢复随机。选「一直保持」则撑到换动作或「回到待机」。"
            control={
              <Select
                value={String(behavior.manualHoldSec)}
                onValueChange={(value) => {
                  const sec = Number(value)
                  void saveBehavior(
                    { ...behavior, manualHoldSec: sec },
                    sec === 0 ? '手动选择将一直保持' : `手动选择将保持 ${sec} 秒`,
                  )
                }}
              >
                <SelectTrigger className="w-[124px]" aria-label="手动选择保持时间">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {holdOptions.map((option) => (
                    <SelectItem key={option.value} value={String(option.value)}>
                      {option.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />
        </div>
      </section>

      <section className="mb-7">
        <h2 className="mb-2.5 text-[13px] font-semibold text-foreground">交互</h2>
        <div className="divide-y divide-border rounded-lg border border-border bg-card">
          <Row
            title="点击穿透"
            description={
              <>
                开启后鼠标事件穿透宠物，桌面上点不到它。此时按
                {hotkey?.shortcut ? (
                  <kbd className="mx-1 rounded border border-border bg-muted px-1 py-0.5 text-[10px]">
                    {formatShortcut(hotkey.shortcut)}
                  </kbd>
                ) : (
                  ' 全局热键 '
                )}
                可把点击要回来，设置页也能关。
              </>
            }
            control={
              <Switch
                checked={clickThrough}
                onCheckedChange={(value) => void toggleClickThrough(value)}
                aria-label="点击穿透"
              />
            }
          />
          <Row
            title="气泡台词"
            description="点击、双击、长时间无操作时会说一句短话，几秒后自动消失。"
            control={
              <Switch
                checked={bubbles}
                onCheckedChange={(value) => void toggleBubbles(value)}
                aria-label="气泡台词"
              />
            }
          />
        </div>
        {hotkey && !hotkey.registered && (
          <p className="mt-2 text-[11px] leading-relaxed text-destructive">
            穿透救命键没能注册（组合被其他软件占用），开启穿透后请用托盘或本页关闭。
          </p>
        )}
      </section>

      <section className="mb-7">
        <h2 className="mb-2.5 text-[13px] font-semibold text-foreground">位置</h2>
        <div className="rounded-lg border border-border bg-card p-3.5">
          <p className="text-[11px] leading-relaxed text-muted-foreground">
            直接把宠物拖到想去的地方即可，位置会自动记住。找不到它的时候用下面的按钮。
          </p>
          <div className="mt-3 flex flex-wrap gap-2">
            <Button variant="outline" size="sm" onClick={() => void resetPet().then(reload)}>
              <RotateCcw />
              回到右下角并复位大小
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => {
                void sayBubble('我在这儿呢')
                  .then((status) => setHint(`气泡状态：${status}`))
                  .catch((err) => setError(describeError(err)))
              }}
            >
              试说一句
            </Button>
          </div>
        </div>
      </section>

      {(hint || error) && (
        <p
          className={cn(
            'text-[11px] leading-relaxed',
            error ? 'text-destructive' : 'text-muted-foreground',
          )}
          role={error ? 'alert' : 'status'}
        >
          {error || hint}
        </p>
      )}

      <PageFooter
        items={[
          '宠物大小 → 100%',
          '宠物不透明度 → 100%',
          '随机表演 → 开启（标准节奏 9–26 秒，表情概率 50%）',
          '手动选择保持 → 一直保持',
          '点击穿透 → 关闭',
          '气泡台词 → 开启',
        ]}
        onReset={resetPage}
        notice="位置不在此列：要把它找回来用上面的「回到右下角并复位大小」。"
      />
    </div>
  )
}

/* -------------------------------------------------------------------------- */

function Row({
  title,
  description,
  control,
}: {
  title: string
  description: React.ReactNode
  control: React.ReactNode
}) {
  return (
    <div className="flex items-start justify-between gap-4 px-3.5 py-3">
      <div className="min-w-0">
        <div className="text-[13px] font-medium text-foreground">{title}</div>
        <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">{description}</p>
      </div>
      <div className="shrink-0 pt-0.5">{control}</div>
    </div>
  )
}

/** 后端报的是 `CommandOrControl+Alt+C`，界面上按 Windows 习惯显示成 `Ctrl+Alt+C` */
function formatShortcut(shortcut: string): string {
  return shortcut.replace(/CommandOrControl|Command|Control/g, 'Ctrl')
}

function clampScale(value: number): number {
  if (!Number.isFinite(value)) return 1
  return Math.min(Math.max(value, SCALE_MIN), SCALE_MAX)
}

function clampOpacity(value: number): number {
  if (!Number.isFinite(value)) return 1
  return Math.min(Math.max(value, OPACITY_MIN), OPACITY_MAX)
}

function round1(value: number): number {
  return Math.round(value * 10) / 10
}

function round2(value: number): number {
  return Math.round(value * 100) / 100
}
