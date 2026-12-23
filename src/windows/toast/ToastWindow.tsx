import { useCallback, useEffect, useRef, useState } from 'react'

import { hideToast, type ToastPayload } from '@/core/api'
import './toast.css'

/**
 * 全局吐司窗口（M6 第 7 步 · 路线 B）
 *
 * 定位（docs/02 §9）：窗口内能就地显示的反馈留在各窗口，这里只承接
 * 「跨窗口 / 后台 / 菜单动作」这类没有归属窗口的提示。
 *
 * 它是**只读**窗口：后端把整窗设为 `ignore_cursor_events(true)`、不抢焦点；
 * 页面里不放任何按钮（带「撤销」的反馈都在坞 / 库窗口就地显示）。
 *
 * 载荷怎么进来：同气泡窗口 —— 主进程直接 `eval` 调 `window.__toastShow(payload)`。
 * 页面还没挂好时后端先写进 `window.__toastPending`，挂载后由这里排空。
 */

/** 同时最多叠 3 条（与 docs/02 §9、窗口 380×420 对应） */
const MAX_VISIBLE = 3
/** 退场动画时长，必须与 toast.css 的 toast-out 保持一致 */
const EXIT_MS = 160

interface ToastBridge {
  __toastShow?: (payload: ToastPayload) => void
  __toastPending?: ToastPayload[]
}

export function ToastWindow() {
  const [items, setItems] = useState<ToastPayload[]>([])
  const hadItems = useRef(false)
  /** 最近收到的一条 id：隐藏窗口时带给后端，防止晚到的 hide 把新吐司一起藏掉 */
  const lastShownId = useRef(0)

  const add = useCallback((payload: ToastPayload) => {
    lastShownId.current = payload.id
    setItems((prev) => {
      const next = [...prev, payload]
      // 超出上限丢最旧的：新来的留在视线底部，旧的向上挤掉
      return next.length > MAX_VISIBLE ? next.slice(next.length - MAX_VISIBLE) : next
    })
  }, [])

  // 挂上后端注入入口，并补放「页面未就绪时」积压的吐司
  useEffect(() => {
    const bridge = window as unknown as ToastBridge
    bridge.__toastShow = add
    const pending = bridge.__toastPending
    bridge.__toastPending = undefined
    if (pending && pending.length > 0) {
      for (const payload of pending) add(payload)
    }
    return () => {
      delete bridge.__toastShow
    }
  }, [add])

  const remove = useCallback((id: number) => {
    setItems((prev) => prev.filter((item) => item.id !== id))
  }, [])

  // 全部退场后隐藏窗口（保留 webview 下次复用）；首次挂载的空列表不算
  useEffect(() => {
    if (items.length > 0) {
      hadItems.current = true
      return
    }
    if (!hadItems.current) return
    hadItems.current = false
    void hideToast(lastShownId.current).catch(() => {})
  }, [items.length])

  return (
    <div className="toast-window" aria-live="polite">
      {items.map((toast) => (
        <ToastItem key={toast.id} toast={toast} onDone={remove} />
      ))}
    </div>
  )
}

function ToastItem({ toast, onDone }: { toast: ToastPayload; onDone: (id: number) => void }) {
  const [closing, setClosing] = useState(false)

  // 到点开始退场
  useEffect(() => {
    const id = window.setTimeout(() => setClosing(true), toast.durationMs)
    return () => window.clearTimeout(id)
  }, [toast.durationMs])

  // 退场结束后从队列移除
  useEffect(() => {
    if (!closing) return
    const id = window.setTimeout(() => onDone(toast.id), EXIT_MS)
    return () => window.clearTimeout(id)
  }, [closing, onDone, toast.id])

  return (
    <div
      className="toast-item"
      data-level={toast.level}
      data-closing={closing ? 'true' : 'false'}
      role="status"
    >
      {toast.text}
    </div>
  )
}
