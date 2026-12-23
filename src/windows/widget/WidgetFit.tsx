import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'

/**
 * 小工具内容适配外壳（docs/11 §4 / §25）
 *
 * 每个组件的「内容随窗口拉伸怎么变」由能力声明里的 `fit` 决定，这里实现两种模式：
 *
 * - **`scale`（整体等比缩放）**：内容按基准设计尺寸排好，再整张 canvas 用 transform
 *   等比缩放到窗口可用区域（居中，保持宽高比）。适合时钟、声明式扩展卡这类
 *   「放大就是整张卡片变大」的排版；不会出现字号、边框、图标各自漂移。
 * - **`responsive`（响应式重排）**：容器填满可用区域，内容用容器查询单位（cqw/cqh）
 *   调整字号/间距，并可按宽高重排（系统状态行距、坞的列网格）。字号有上下限，
 *   拉大后仍是可读的桌面小工具，而不是一张海报。
 *
 * 基准内容区 = 能力表默认窗口尺寸去掉「外壳 8px×2 + 卡片边框 0.5px×2 + 卡片内边距
 * 左右 14×2 / 上下 12×2」。这几个数字与 `widget.css` 的 `.widget-frame` /
 * `.widget-card` 绑定：改那边的 padding 要同步改 `FIT_CHROME_W/H`，否则默认尺寸下
 * scale 模式会不是 1:1（内容差一圈）。
 */

/** 默认窗口尺寸 → 卡片内容区：外壳 16 + 边框 1 + 内边距 28 / 24 */
const FIT_CHROME_W = 8 * 2 + 1 + 14 * 2
const FIT_CHROME_H = 8 * 2 + 1 + 12 * 2

export function fitBaseContent(sizing: { w: number; h: number }): { w: number; h: number } {
  return {
    w: Math.max(24, sizing.w - FIT_CHROME_W),
    h: Math.max(16, sizing.h - FIT_CHROME_H),
  }
}

export function WidgetFit({
  mode,
  baseW,
  baseH,
  children,
}: {
  mode: 'scale' | 'responsive'
  /** scale 模式的设计稿内容区尺寸（由 `fitBaseContent` 从能力表默认窗口算出） */
  baseW: number
  baseH: number
  children: ReactNode
}) {
  const hostRef = useRef<HTMLDivElement>(null)
  const [scale, setScale] = useState(1)

  useLayoutEffect(() => {
    if (mode !== 'scale') return
    const host = hostRef.current
    if (!host) return
    let alive = true
    const measure = (): void => {
      if (!alive) return
      const rect = host.getBoundingClientRect()
      if (rect.width <= 0 || rect.height <= 0) return
      const next = Math.min(rect.width / Math.max(1, baseW), rect.height / Math.max(1, baseH))
      setScale((prev) => (Math.abs(prev - next) < 0.0005 ? prev : next))
    }
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(host)
    return () => {
      alive = false
      observer.disconnect()
    }
  }, [mode, baseW, baseH])

  if (mode === 'responsive') {
    return <div className="widget-fit is-responsive">{children}</div>
  }

  return (
    <div ref={hostRef} className="widget-fit is-scale">
      <div
        className="widget-fit-canvas"
        style={{
          width: baseW,
          height: baseH,
          transform: `translate(-50%, -50%) scale(${scale})`,
        }}
      >
        {children}
      </div>
    </div>
  )
}
