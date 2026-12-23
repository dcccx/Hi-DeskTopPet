import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'

import { hideBubble, type BubblePayload } from '@/core/api'
import './bubble.css'

/**
 * 气泡台词窗口
 *
 * 这是个纯展示窗口（后端设了 `ignore_cursor_events`），所以没有关闭按钮 ——
 * 说完整句自动消失。
 *
 * 台词怎么进来：**主进程直接 eval 注入 `window.__bubbleSay(payload)`**，
 * 不用 Tauri 事件。原因：这个窗口上 `listen('bubble:say')` 的注册虽然 IPC 正常，
 * 但事件始终收不到（同一个 bundle 在宠物窗口上完全正常）。单目标窗口也不需要广播，
 * 注入脚本更直接、也没有「监听还没挂好就发事件」的时序问题。
 */

/** 退场动画时长，必须与 bubble.css 的 bubble-out 保持一致 */
const EXIT_MS = 150
/** 尾巴尖离卡片左右边缘的最小留白，避免压到圆角上 */
const TAIL_INSET = 14
/** 卡片离气泡窗口左右边缘的最小留白 */
const CARD_INSET = 8

interface BubbleBridge {
  __bubbleSay?: (payload: BubblePayload) => void
  __bubblePending?: BubblePayload[]
}

export function BubbleWindow() {
  const [payload, setPayload] = useState<BubblePayload | null>(null)
  const [closing, setClosing] = useState(false)
  const cardRef = useRef<HTMLDivElement | null>(null)
  /** 当前这条台词的后端序号：隐藏窗口时带回，防止旧 hide 把新气泡连窗销毁 */
  const lastSeq = useRef<number | undefined>(undefined)

  const show = useCallback((next: BubblePayload) => {
    // 新台词打断旧的：直接换内容，不留退场动画，否则会闪一下
    lastSeq.current = next.seq
    setClosing(false)
    setPayload(next)
  }, [])

  // 把入口挂到 window 上，供主进程 eval 调用；并补放页面未就绪时积压的台词
  useEffect(() => {
    const bridge = window as unknown as BubbleBridge
    bridge.__bubbleSay = show
    const pending = bridge.__bubblePending
    bridge.__bubblePending = undefined
    if (pending && pending.length > 0) {
      for (const item of pending) show(item)
    }
    return () => {
      delete bridge.__bubbleSay
    }
  }, [show])

  // 尾巴对齐宠物头顶
  //
  // 后端给的是「宠物中心距气泡窗口左边缘」的距离，而尾巴是卡片的伪元素，
  // 所以要把卡片整体挪到「让尾巴正好指在 tailX 上」的位置：
  //   卡片左缘 = tailX - 卡片宽/2，再夹进窗口内。
  // 文案短时卡片比窗口窄得多，不这样做尾巴会明显偏离头顶。
  useLayoutEffect(() => {
    const card = cardRef.current
    if (!card || !payload) return

    const win = card.parentElement
    const winW = win ? win.clientWidth : window.innerWidth
    const cardW = card.offsetWidth
    const left = Math.min(
      Math.max(payload.tailX - cardW / 2, CARD_INSET),
      Math.max(winW - cardW - CARD_INSET, CARD_INSET),
    )
    const tail = Math.min(
      Math.max(payload.tailX - left, TAIL_INSET),
      Math.max(cardW - TAIL_INSET, TAIL_INSET),
    )

    card.style.marginLeft = `${Math.round(left)}px`
    card.style.setProperty('--tail-x', `${Math.round(tail)}px`)
  }, [payload])

  // 到点开始退场
  useEffect(() => {
    if (!payload) return
    const id = window.setTimeout(() => setClosing(true), payload.durationMs)
    return () => window.clearTimeout(id)
  }, [payload])

  // 退场结束后真正隐藏窗口
  useEffect(() => {
    if (!closing) return
    const id = window.setTimeout(() => {
      setPayload(null)
      setClosing(false)
      void hideBubble(lastSeq.current).catch(() => {})
    }, EXIT_MS)
    return () => window.clearTimeout(id)
  }, [closing])

  if (!payload) return <div className="bubble-window" />

  return (
    <div className="bubble-window" data-placement={payload.placement}>
      <div className="bubble-card" ref={cardRef} data-closing={closing ? 'true' : 'false'}>
        {payload.text}
      </div>
    </div>
  )
}
