import { useEffect, useMemo, useState } from 'react'

import './builtin.css'

/**
 * 时钟内容（内置 widget 的「身子」）
 *
 * 这里**只有内容**，没有卡片外壳 —— 外壳由 widget 宿主提供（`windows/widget`）。
 * 之前它长在 `panel` 窗口的 `.panel-card` 里，M6 第 2 步拆出来，第 3 步接进 widget 宿主。
 *
 * **配置由宿主通过 props 传入**（M6 第 3 步改动）：每个时钟实例可以有各自的 12/24 小时制，
 * 存在实例的 `config` 里而不是全局配置。组件本身不碰 `getConfig` / `patchConfig` ——
 * 这样同一个组件既能给桌面实例用，也能给将来「设置页里的预览」用。
 */

export interface ClockConfig {
  /** 24 小时制；缺省 true */
  h24?: boolean
  /** 显示秒；缺省 false */
  seconds?: boolean
}

export function ClockBody({
  config,
  onChange,
}: {
  config: ClockConfig
  onChange: (patch: ClockConfig) => void
}) {
  const h24 = config.h24 ?? true
  const seconds = config.seconds ?? false
  const [now, setNow] = useState(() => new Date())

  /**
   * 时钟心跳
   *
   * 不能固定 20s 一次：分钟变化会最多晚 20s 才显示，看起来像时钟停了。
   * 这里对齐到「下一个整秒 / 整分」再触发，关秒时每分钟只醒一次。
   */
  useEffect(() => {
    let timer: number | undefined
    let stopped = false

    const tick = (): void => {
      if (stopped) return
      const current = new Date()
      setNow(current)
      const delay = seconds
        ? 1000 - current.getMilliseconds()
        : 60_000 - (current.getSeconds() * 1000 + current.getMilliseconds())
      timer = window.setTimeout(tick, Math.max(250, delay + 20))
    }

    tick()
    return () => {
      stopped = true
      if (timer !== undefined) window.clearTimeout(timer)
    }
  }, [seconds])

  // 窗口重新可见时立刻刷新一次：后台窗口的定时器会被节流
  useEffect(() => {
    const onVisibility = (): void => {
      if (!document.hidden) setNow(new Date())
    }
    document.addEventListener('visibilitychange', onVisibility)
    return () => document.removeEventListener('visibilitychange', onVisibility)
  }, [])

  const time = useMemo(() => formatTime(now, h24, seconds), [now, h24, seconds])

  return (
    <div className="bw-clock">
      <div className="bw-clock-line">
        <span className="bw-clock-time numeric">{time}</span>
      </div>
      <div className="bw-clock-controls">
        <button
          type="button"
          className="bw-chip"
          title="切换 12/24 小时制"
          aria-pressed={h24}
          onClick={() => onChange({ h24: !h24 })}
        >
          {h24 ? '24h' : '12h'}
        </button>
        <button
          type="button"
          className={seconds ? 'bw-chip is-on' : 'bw-chip'}
          title="显示秒"
          aria-pressed={seconds}
          onClick={() => onChange({ seconds: !seconds })}
        >
          秒
        </button>
      </div>
    </div>
  )
}

function formatTime(now: Date, use24h: boolean, withSeconds: boolean): string {
  const minute = String(now.getMinutes()).padStart(2, '0')
  const second = String(now.getSeconds()).padStart(2, '0')

  if (use24h) {
    const hour = String(now.getHours()).padStart(2, '0')
    return withSeconds ? `${hour}:${minute}:${second}` : `${hour}:${minute}`
  }

  const hour12 = now.getHours() % 12 || 12
  const suffix = now.getHours() < 12 ? 'AM' : 'PM'
  return withSeconds ? `${hour12}:${minute}:${second} ${suffix}` : `${hour12}:${minute} ${suffix}`
}
