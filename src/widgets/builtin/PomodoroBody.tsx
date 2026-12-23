import { useEffect, useRef, useState } from 'react'

import { taskEmitEvent } from '@/core/api'

import './builtin.css'

export interface PomodoroConfig {
  workMin?: number
  breakMin?: number
  mode?: 'work' | 'break'
  running?: boolean
  /** 运行中时记录结束时间戳（毫秒），窗口重载后也能接着走 */
  endsAt?: number | null
}

const DEFAULT_WORK = 25
const DEFAULT_BREAK = 5

function clampMinutes(value: unknown, fallback: number): number {
  const num = typeof value === 'number' && Number.isFinite(value) ? Math.round(value) : fallback
  return Math.min(180, Math.max(1, num))
}

function formatClock(totalSeconds: number): string {
  const safe = Math.max(0, Math.round(totalSeconds))
  const minutes = Math.floor(safe / 60)
  const seconds = safe % 60
  return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`
}

/**
 * 番茄钟内容（内置 widget）
 *
 * 专注 / 休息倒计时：默认 25 + 5 分钟。状态（模式、是否运行、结束时间戳）存在实例 config，
 * 运行中用本地时钟计算剩余时间，结束自动切到另一模式并停下，等用户再次开始。
 */
export function PomodoroBody({
  config,
  onChange,
}: {
  config: PomodoroConfig
  onChange: (patch: PomodoroConfig) => void
}) {
  const workMin = clampMinutes(config.workMin, DEFAULT_WORK)
  const breakMin = clampMinutes(config.breakMin, DEFAULT_BREAK)
  const mode: 'work' | 'break' = config.mode === 'break' ? 'break' : 'work'
  const running = config.running === true && typeof config.endsAt === 'number'
  const totalSec = (mode === 'work' ? workMin : breakMin) * 60
  const [now, setNow] = useState(() => Date.now())
  /** 已上报完成的结束时间戳，避免同一轮倒计时重复触发事件任务 */
  const finishedKeyRef = useRef<number | null>(null)

  // 运行中每秒刷新剩余时间；到点自动切模式并停下
  useEffect(() => {
    if (!running) return
    const timer = window.setInterval(() => setNow(Date.now()), 500)
    return () => window.clearInterval(timer)
  }, [running])

  const remainingSec = running
    ? Math.max(0, Math.ceil(((config.endsAt as number) - now) / 1000))
    : totalSec

  useEffect(() => {
    if (!running) return
    if (remainingSec > 0) return
    const key = config.endsAt as number
    if (finishedKeyRef.current !== key) {
      finishedKeyRef.current = key
      // 事件联动（P1 内置白名单）：番茄钟阶段结束 → widget:pomodoro:finished
      void taskEmitEvent('widget:pomodoro:finished').catch(() => undefined)
    }
    onChange({
      running: false,
      endsAt: null,
      mode: mode === 'work' ? 'break' : 'work',
    })
  }, [running, remainingSec, mode, onChange, config.endsAt])

  const start = (): void => {
    onChange({
      running: true,
      endsAt: Date.now() + totalSec * 1000,
    })
    setNow(Date.now())
  }

  const pause = (): void => {
    onChange({ running: false, endsAt: null, mode })
  }

  const reset = (): void => {
    onChange({ running: false, endsAt: null, mode })
  }

  const switchMode = (next: 'work' | 'break'): void => {
    if (next === mode) return
    onChange({ mode: next, running: false, endsAt: null })
  }

  return (
    <div className={mode === 'break' ? 'bw-pomo is-break' : 'bw-pomo'}>
      <div className="bw-pomo-head">
        <button
          type="button"
          className={mode === 'work' ? 'bw-chip is-on' : 'bw-chip'}
          onClick={() => switchMode('work')}
        >
          专注 {workMin}
        </button>
        <button
          type="button"
          className={mode === 'break' ? 'bw-chip is-on' : 'bw-chip'}
          onClick={() => switchMode('break')}
        >
          休息 {breakMin}
        </button>
      </div>
      <div className="bw-pomo-time numeric" aria-live="off">
        {formatClock(remainingSec)}
      </div>
      <div className="bw-pomo-actions">
        {running ? (
          <button type="button" className="bw-chip is-on" onClick={pause}>
            暂停
          </button>
        ) : (
          <button type="button" className="bw-chip" onClick={start}>
            开始
          </button>
        )}
        <button
          type="button"
          className="bw-chip"
          onClick={reset}
          disabled={!running && remainingSec === totalSec}
        >
          重置
        </button>
      </div>
    </div>
  )
}
