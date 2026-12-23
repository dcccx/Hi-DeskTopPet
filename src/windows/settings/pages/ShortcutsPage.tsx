import { useCallback, useEffect, useMemo, useState } from 'react'
import { Keyboard, Undo2 } from 'lucide-react'

import {
  describeError,
  shortcutsList,
  shortcutsReset,
  shortcutsSet,
  type HotkeyState,
} from '@/core/api'
import { Badge, Button, LoadingBlock, Switch, cn } from '@/ui'
import { PageFooter, PageHeader } from '../parts'

/**
 * 快捷键
 *
 * 表格每行一个动作：动作 / 当前组合 / 状态 / 启用。
 * 点组合进入**录制态**：按下「修饰键 + 主键」立即生效，Esc 取消。
 *
 * 三条规则（docs/02 §8）：
 *   - 只接受「至少一个修饰键 + 一个主键」—— 否则会和正常打字抢键
 *   - 与本应用其它动作冲突 → 前端直接拒绝，并说明撞的是哪一个
 *   - 被系统或其它程序占用 → 后端注册失败，**回滚到上一个可用组合**并红字提示
 *
 * 「停用」不是屏蔽回调而是真的注销：键位要还给系统，否则用户把 `Ctrl+Alt+S`
 * 分给浏览器之后，会发现浏览器那个快捷键永远失灵。
 */
export function ShortcutsPage() {
  const [states, setStates] = useState<HotkeyState[] | null>(null)
  const [capturing, setCapturing] = useState<string | null>(null)
  const [hint, setHint] = useState('')
  const [error, setError] = useState('')

  const reload = useCallback(async () => {
    try {
      setStates(await shortcutsList())
    } catch (err) {
      setError(describeError(err))
      setStates([])
    }
  }, [])

  useEffect(() => {
    void reload()
  }, [reload])

  /** 已被占用的组合 → 动作名，用于录制时的前端冲突检测 */
  const byKeys = useMemo(() => {
    const map = new Map<string, string>()
    for (const item of states ?? []) {
      if (item.enabled) map.set(normalize(item.keys), item.label)
    }
    return map
  }, [states])

  /** 应用新组合；失败时后端已回滚，这里只负责把错误摆出来 */
  const applyKeys = useCallback(async (id: string, keys: string) => {
    setCapturing(null)
    setError('')
    try {
      const result = await shortcutsSet({ id, keys })
      setStates(result.states)
      if (result.error) setError(result.error)
      else setHint(`已设为 ${formatKeys(keys)}，立即生效`)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  /**
   * 录制监听
   *
   * 用 **capture 阶段**并 `stopPropagation`：录制时按下的键只该被这里吃掉，
   * 不能让页面上的其它快捷键顺手响应一下。
   */
  useEffect(() => {
    if (!capturing) return

    const handler = (event: KeyboardEvent) => {
      event.preventDefault()
      event.stopPropagation()

      if (event.key === 'Escape') {
        setCapturing(null)
        setHint('已取消录制')
        return
      }

      const accelerator = acceleratorOf(event)
      if (!accelerator) {
        setError('需要至少一个修饰键（Ctrl / Alt / Shift），再加字母、数字或 F1–F12')
        return
      }

      const clash = byKeys.get(normalize(accelerator))
      if (clash) {
        setError(`「${formatKeys(accelerator)}」已经分配给「${clash}」，换一个或先改那一项`)
        return
      }

      void applyKeys(capturing, accelerator)
    }

    window.addEventListener('keydown', handler, true)
    return () => window.removeEventListener('keydown', handler, true)
  }, [capturing, byKeys, applyKeys])

  const toggleEnabled = useCallback(async (item: HotkeyState, enabled: boolean) => {
    setError('')
    try {
      const result = await shortcutsSet({ id: item.id, enabled })
      setStates(result.states)
      if (result.error) setError(result.error)
      else setHint(enabled ? `已启用「${item.label}」` : `已停用「${item.label}」，键位已还给系统`)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const resetOne = useCallback(async (item: HotkeyState) => {
    setError('')
    try {
      const result = await shortcutsSet({ id: item.id, keys: item.defaultKeys, enabled: true })
      setStates(result.states)
      if (result.error) setError(result.error)
      else setHint(`「${item.label}」已恢复默认 ${formatKeys(item.defaultKeys)}`)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const resetPage = useCallback(async () => {
    setError('')
    try {
      const result = await shortcutsReset()
      setStates(result.states)
      if (result.error) setError(result.error)
      else setHint('全部快捷键已恢复默认并重新注册')
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  return (
    <div>
      <PageHeader
        title="快捷键"
        description="全局快捷键在任何窗口都能用。被别的软件占用时会注册失败，这里会如实显示并保留上一个可用组合。"
      />

      {states === null ? (
        <LoadingBlock text="读取快捷键…" />
      ) : (
        <div className="overflow-hidden rounded-lg border border-border">
          <table className="w-full text-left">
            <thead>
              <tr className="border-b border-border bg-secondary/40 text-[11px] text-muted-foreground">
                <th className="px-3 py-2 font-medium">动作</th>
                <th className="w-[150px] px-3 py-2 font-medium">组合</th>
                <th className="w-[86px] px-3 py-2 font-medium">状态</th>
                <th className="w-[62px] px-3 py-2 font-medium">启用</th>
              </tr>
            </thead>
            <tbody>
              {states.map((item) => {
                const recording = capturing === item.id
                // 实际生效的组合与配置不同 = 用了退让候选，得让用户看见
                const fellBack = Boolean(
                  item.registered && item.active && item.active !== item.keys,
                )
                return (
                  <tr key={item.id} className="border-b border-border last:border-b-0">
                    <td className="px-3 py-2.5 align-top">
                      <div className="flex items-center gap-2">
                        <Keyboard className="size-3.5 shrink-0 text-muted-foreground" />
                        <span className="text-[13px] text-foreground">{item.label}</span>
                      </div>
                      <p className="mt-0.5 pl-[22px] text-[11px] leading-relaxed text-muted-foreground">
                        {item.description}
                      </p>
                    </td>

                    <td className="px-3 py-2.5 align-top">
                      <div className="flex items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => {
                            setError('')
                            setHint('')
                            setCapturing(recording ? null : item.id)
                          }}
                          className={cn(
                            'rounded-md border px-2 py-1 font-mono text-[12px] transition-colors',
                            'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                            recording
                              ? 'border-primary bg-primary/10 text-primary'
                              : 'border-border bg-card text-foreground hover:bg-accent',
                          )}
                          aria-label={`录制「${item.label}」的组合键`}
                        >
                          {recording ? '按下组合…' : formatKeys(item.active ?? item.keys)}
                        </button>
                        {item.custom && !recording && (
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            title={`恢复默认 ${formatKeys(item.defaultKeys)}`}
                            aria-label={`恢复「${item.label}」的默认组合`}
                            onClick={() => void resetOne(item)}
                          >
                            <Undo2 />
                          </Button>
                        )}
                      </div>
                      {fellBack && (
                        <p className="mt-1 text-[10px] leading-tight text-warning">
                          默认键被占用，实际用 {formatKeys(item.active ?? '')}
                        </p>
                      )}
                    </td>

                    <td className="px-3 py-2.5 align-top">
                      <StatusBadge item={item} />
                    </td>

                    <td className="px-3 py-2.5 align-top">
                      <Switch
                        checked={item.enabled}
                        onCheckedChange={(value) => void toggleEnabled(item, value)}
                        aria-label={`启用「${item.label}」`}
                      />
                    </td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      )}

      <p className="mt-2 text-[11px] leading-relaxed text-muted-foreground">
        点组合进入录制，按 Esc 取消。组合必须带至少一个修饰键；停用会把键位真正还给系统。
      </p>

      {(hint || error) && (
        <p
          className={cn(
            'mt-2 text-[11px] leading-relaxed',
            error ? 'text-destructive' : 'text-muted-foreground',
          )}
          role={error ? 'alert' : 'status'}
        >
          {error || hint}
        </p>
      )}

      <PageFooter items={['全部快捷键 → 默认组合并全部启用']} onReset={resetPage} />
    </div>
  )
}

/* -------------------------------------------------------------------------- */

function StatusBadge({ item }: { item: HotkeyState }) {
  if (!item.enabled) return <Badge variant="outline">已停用</Badge>
  if (item.registered) return <Badge variant="neutral">已生效</Badge>
  return (
    <Badge variant="outline" className="text-destructive">
      未生效
    </Badge>
  )
}

/** 后端报 `CommandOrControl+Alt+C`，界面按 Windows 习惯显示 */
function formatKeys(keys: string): string {
  return keys
    .replace(/CommandOrControl|Command|Control/g, 'Ctrl')
    .replace(/\+Key([A-Z])/g, '+$1')
    .replace(/^Key([A-Z])$/, '$1')
    .replace(/\+Digit(\d)/g, '+$1')
}

/**
 * 把按键事件转成 tauri 加速器写法
 *
 * 只接受 **至少一个修饰键**：无修饰键的组合会跟正常打字抢键。
 * 主键只放行字母 / 数字 / F1–F12 —— 标点与媒体键在不同键盘布局上的 code 不一致，
 * 与其绑一个「我这能用、你那不能用」的键，不如明确拒绝并提示。
 */
function acceleratorOf(event: KeyboardEvent): string | null {
  const mods: string[] = []
  if (event.ctrlKey || event.metaKey) mods.push('CommandOrControl')
  if (event.altKey) mods.push('Alt')
  if (event.shiftKey) mods.push('Shift')
  if (mods.length === 0) return null

  const code = event.code
  let key: string | null = null

  if (/^Key[A-Z]$/.test(code)) key = code.slice(3)
  else if (/^Digit[0-9]$/.test(code)) key = `Digit${code.slice(5)}`
  else if (/^F([1-9]|1[0-2])$/.test(code)) key = code

  return key ? [...mods, key].join('+') : null
}

/** 比较用：把 `KeyC` / `C` 视为同一个键，修饰键顺序无关 */
function normalize(keys: string): string {
  return keys
    .split('+')
    .map((part) => part.trim())
    .map((part) => part.replace(/^Key([A-Z])$/, '$1'))
    .sort()
    .join('+')
    .toLowerCase()
}
