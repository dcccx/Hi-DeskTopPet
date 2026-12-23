import { useEffect, useState } from 'react'

import { sysStats, type DiskInfo, type SysStats } from '@/core/api'
import './builtin.css'

const KIND_LABEL: Record<string, string> = {
  fixed: '固定盘',
  removable: '可移动',
  network: '网络盘',
  cdrom: '光驱',
  ram: '内存盘',
  other: '磁盘',
}

/**
 * 磁盘状态内容（内置 widget）
 *
 * 列出本机所有已知磁盘 / 分区的空间占用；与「系统状态」拆开，避免系统卡片行数过多。
 * 磁盘列表变化不频繁，可见时 5s 刷新、隐藏时 15s，切回可见立刻补一次。
 */
export function DiskBody() {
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
          // 采样失败保持上一次数据，不弹红框
        })
        .finally(() => {
          if (stopped) return
          timer = window.setTimeout(tick, document.hidden ? 15_000 : 5_000)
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

  if (!stats) return <p className="bw-note">正在读取磁盘信息…</p>
  const disks = stats.disks ?? []
  if (disks.length === 0) return <p className="bw-note">未检测到可用磁盘</p>

  return (
    <div className="bw-disks">
      {disks.map((disk) => (
        <DiskRow key={disk.name} disk={disk} />
      ))}
    </div>
  )
}

function DiskRow({ disk }: { disk: DiskInfo }) {
  const percent = disk.total > 0 ? (disk.used / disk.total) * 100 : 0
  const filled = Math.max(0, Math.min(100, percent))
  const kind = KIND_LABEL[disk.kind] ?? disk.kind
  const label = disk.label.trim()
  const tip = `${disk.name}（${kind}${label ? ` · ${label}` : ''}）已用 ${formatBytes(
    disk.used,
  )} / 共 ${formatBytes(disk.total)}，剩余 ${formatBytes(disk.free)}（${Math.round(percent)}%）`
  return (
    <div className="bw-disk-row" title={tip}>
      <span className="bw-disk-name">
        <span className="bw-disk-drive">{disk.name}</span>
        <span className="bw-disk-meta">{label || kind}</span>
      </span>
      <span className="bw-meter" role="presentation">
        <span className="bw-meter-fill" style={{ width: `${filled}%` }} />
      </span>
      <span className="bw-meter-value numeric">
        {formatBytes(disk.used)} / {formatBytes(disk.total)}
      </span>
    </div>
  )
}

function formatBytes(bytes: number): string {
  if (!bytes) return '—'
  const gb = bytes / 1024 ** 3
  if (gb >= 100) return `${Math.round(gb)} GB`
  if (gb >= 1) return `${gb.toFixed(1)} GB`
  return `${Math.round(bytes / 1024 ** 2)} MB`
}
