import { useEffect, useState } from 'react'

import { sysStats, type SysStats } from '@/core/api'
import './builtin.css'

/**
 * 系统状态内容（内置 widget 的「身子」）
 *
 * 只展示 CPU / 内存 / GPU（占用 + 功耗）与电池；磁盘空间由独立的「磁盘状态」小工具展示。
 * 刷新节奏：可见时 2s，窗口被隐藏时降到 10s —— 采样本身很轻，但没必要在用户
 * 看不见的时候还每两秒去问系统。切回可见时立刻补一次，避免先看到旧数据。
 */
export function SysBody() {
  const [stats, setStats] = useState<SysStats | null>(null)

  useEffect(() => {
    let timer: number | undefined
    let stopped = false

    const tick = (): void => {
      void sysStats()
        .then((next) => {
          if (!stopped) setStats(next)
        })
        .catch(() => {
          // 采样失败不弹错：卡片里少一行数字，比弹一个红框更不打扰
        })
        .finally(() => {
          if (stopped) return
          timer = window.setTimeout(tick, document.hidden ? 10_000 : 2_000)
        })
    }

    const onVisibility = (): void => {
      if (document.hidden) return
      window.clearTimeout(timer)
      tick()
    }

    tick()
    document.addEventListener('visibilitychange', onVisibility)
    return () => {
      stopped = true
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', onVisibility)
    }
  }, [])

  if (!stats) return <p className="bw-note">正在读取系统信息…</p>

  const memoryPercent = ratio(stats.memoryUsed, stats.memoryTotal)

  return (
    <div className="bw-meters">
      <MeterRow
        label="CPU"
        percent={stats.cpu}
        value={`${stats.cpu === null ? '—' : `${Math.round(stats.cpu)}%`} · ${formatPower(
          stats.cpuPower,
        )}`}
      />
      <MeterRow
        label="内存"
        percent={memoryPercent}
        value={`${formatBytes(stats.memoryUsed)} / ${formatBytes(stats.memoryTotal)}`}
      />
      <MeterRow
        label="GPU"
        percent={stats.gpu}
        value={`${stats.gpu === null ? '—' : `${Math.round(stats.gpu)}%`} · ${formatPower(
          stats.gpuPower,
        )}`}
        title={stats.gpu === null ? '未检测到 GPU，或占用暂时未知' : undefined}
      />
      {stats.batteryPercent !== null && (
        <MeterRow
          label={stats.onAc ? '电池 ⚡' : '电池'}
          percent={stats.batteryPercent}
          value={
            stats.batterySeconds !== null
              ? `${stats.batteryPercent}% · ${formatDuration(stats.batterySeconds)}`
              : `${stats.batteryPercent}%`
          }
        />
      )}
    </div>
  )
}

function MeterRow({
  label,
  percent,
  value,
  title,
}: {
  label: string
  percent: number | null
  value: string
  title?: string
}) {
  const filled = percent === null ? 0 : Math.max(0, Math.min(100, percent))
  return (
    <div className="bw-meter-row" title={title}>
      <span className="bw-meter-label">{label}</span>
      <span className="bw-meter" role="presentation">
        <span className="bw-meter-fill" style={{ width: `${filled}%` }} />
      </span>
      <span className="bw-meter-value numeric">{value}</span>
    </div>
  )
}

/** 百分比；分母为 0（读不到）时返回 null，让进度条留空而不是画满 */
function ratio(used: number | undefined, total: number | undefined): number | null {
  if (!used || !total) return null
  return (used / total) * 100
}

/** 功耗：不可用时用 `—` 占位，避免整行消失 */
function formatPower(watts: number | null | undefined): string {
  if (typeof watts !== 'number' || !Number.isFinite(watts)) return '—'
  return `${watts.toFixed(1)}W`
}

/**
 * 字节 → `12.3 GB`
 *
 * 三位数的量不带小数：`352.5 GB / 650.0 GB` 这种写法会把数值列挤爆，
 * 而 0.5 GB 的精度在大盘上本来也没有意义。
 */
function formatBytes(bytes: number): string {
  if (!bytes) return '—'
  const gb = bytes / 1024 ** 3
  if (gb >= 100) return `${Math.round(gb)} GB`
  if (gb >= 1) return `${gb.toFixed(1)} GB`
  return `${Math.round(bytes / 1024 ** 2)} MB`
}

function formatDuration(seconds: number): string {
  const hours = Math.floor(seconds / 3600)
  const minutes = Math.round((seconds % 3600) / 60)
  return hours > 0 ? `${hours}:${String(minutes).padStart(2, '0')}` : `${minutes} 分`
}
