import { useCallback, useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'

import {
  describeError,
  getConfig,
  widgetGet,
  widgetSetConfig,
  type WidgetInstance,
} from '@/core/api'
import { FEEDBACK_MS } from '@/core/feedback'

/**
 * 实例级配置（M6 第 3 步）
 *
 * 每个 widget 实例有自己的 `config`（存在 `widget_instances.config`，JSON 字符串），
 * 而不是共用一份全局配置 —— 两个时钟可以一个 24h 一个 12h，这是「实例」该有的语义。
 *
 * **旧数据要能读**：M6 之前的时钟把 `clock24h` / `clockSeconds` 写在全局配置里。
 * 实例 config 里没有这两个键时，回落读一次全局配置，把老用户的设置带过来。
 * 只补内存、不立刻写库：用户没动过的东西不该在启动时被改写一遍。
 */

export type InstanceConfig = Record<string, unknown>

function parseConfig(raw: string): InstanceConfig {
  if (!raw) return {}
  try {
    const value: unknown = JSON.parse(raw)
    if (value && typeof value === 'object' && !Array.isArray(value)) {
      return value as InstanceConfig
    }
  } catch {
    // 库里的脏 JSON 不该让整个窗口白屏：当作「没有配置」
  }
  return {}
}

/**
 * 老实例的配置迁移
 *
 * 只对时钟做：那是唯一一个在 M6 之前就有可调开关的内置件。新种类需要回落时
 * 在这里加一个 case，别让它去猜。
 */
async function withFallback(kind: string, config: InstanceConfig): Promise<InstanceConfig> {
  if (kind !== 'clock') return config
  if (typeof config.h24 === 'boolean' && typeof config.seconds === 'boolean') return config

  try {
    const global = await getConfig()
    return {
      h24: typeof global.clock24h === 'boolean' ? global.clock24h : (config.h24 ?? true),
      seconds:
        typeof global.clockSeconds === 'boolean' ? global.clockSeconds : (config.seconds ?? false),
      ...config,
    }
  } catch {
    // 读不到全局配置就用默认值，不值得为它挡住时钟显示
    return { h24: true, seconds: false, ...config }
  }
}

export function useInstanceConfig(inst: WidgetInstance | null) {
  const [config, setConfig] = useState<InstanceConfig>({})
  const [ready, setReady] = useState(false)
  const [error, setError] = useState('')
  /** 当前配置的镜像：`patch` 要同步算出 next 再发请求，不能把它写在 setState 的 updater 里 */
  const current = useRef<InstanceConfig>({})
  const errorTimer = useRef<number | undefined>(undefined)
  /** 已经初始化过的实例 id：同一个窗口里 inst 刷新时不要重置配置 */
  const loadedFor = useRef<string | null>(null)

  useEffect(() => {
    if (!inst || loadedFor.current === inst.id) return
    loadedFor.current = inst.id
    let alive = true
    void withFallback(inst.kind, parseConfig(inst.config)).then((merged) => {
      if (!alive) return
      current.current = merged
      setConfig(merged)
      setReady(true)
    })
    return () => {
      alive = false
    }
  }, [inst])

  useEffect(
    () => () => {
      window.clearTimeout(errorTimer.current)
    },
    [],
  )

  /**
   * 合并写回
   *
   * 先改本地再发请求：开关点下去要立刻响应，等 IPC 往返会有肉眼可见的迟滞。
   * 失败时把错误显示出来，但不回滚本地状态 —— 用户再点一次就会重发。
   */
  const patch = useCallback(
    (delta: InstanceConfig) => {
      const next = { ...current.current, ...delta }
      current.current = next
      setConfig(next)

      const id = inst?.id
      if (!id) return
      void widgetSetConfig(id, JSON.stringify(next)).catch((err) => {
        setError(describeError(err))
        window.clearTimeout(errorTimer.current)
        errorTimer.current = window.setTimeout(() => setError(''), FEEDBACK_MS.error)
      })
    },
    [inst?.id],
  )

  /**
   * 以后端为准重新拉一次配置
   *
   * 给「锁定 / 鼠标穿透」用：这两个开关由后端改（右键菜单、库窗口卡片），
   * 窗口属性已经生效了，但前端要读到新值才能决定要不要挂 `data-tauri-drag-region`。
   *
   * 与 `patch` 的区别是**不做乐观更新**：调用方已经知道后端改完了（菜单关闭、
   * 或收到 `widget:changed`），此时以后端为准才是对的。
   */
  const refresh = useCallback(async () => {
    const id = inst?.id
    if (!id) return
    try {
      const latest = await widgetGet(id)
      if (!latest) return
      const merged = await withFallback(latest.kind, parseConfig(latest.config))
      current.current = merged
      setConfig(merged)
    } catch {
      // 拉不到就保持现状：为一次刷新失败清空配置，用户会看到开关全跳回默认
    }
  }, [inst?.id])

  /**
   * 后端改了实例配置就同步过来
   *
   * 主要来源是「锁定 / 鼠标穿透」—— 右键菜单和库窗口卡片都直接改库，不走 `patch`。
   * 防抖 120ms：一次操作可能连发多条 `widget:changed`，逐条拉库没必要。
   *
   * 用户点时钟开关时这条也会触发，但那时库里的值就是刚写进去的值，
   * 拉回来与乐观状态一致，不会出现「点了又跳回去」。
   */
  const refreshTimer = useRef<number | undefined>(undefined)
  useEffect(() => {
    let unlisten: (() => void) | undefined
    let alive = true
    void listen('widget:changed', () => {
      window.clearTimeout(refreshTimer.current)
      refreshTimer.current = window.setTimeout(() => void refresh(), 120)
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
      window.clearTimeout(refreshTimer.current)
    }
  }, [refresh])

  return { config, ready, patch, refresh, error }
}
