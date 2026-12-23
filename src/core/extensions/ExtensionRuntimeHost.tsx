import { useEffect } from 'react'
import { listen } from '@tauri-apps/api/event'

import { ExtensionRuntimeManager, defaultRuntimeDeps } from './runtime'

/**
 * 挂在宠物窗口里的扩展运行宿主（不可见）
 *
 * 宠物窗口常驻，扩展 Worker 由它托管；`extension:changed` 时重新拉取运行时状态：
 * 启用 / 卸载 / 一键禁用都会在这里体现为 Worker 启动 / 终止。
 */
export function ExtensionRuntimeHost() {
  useEffect(() => {
    const manager = new ExtensionRuntimeManager({ deps: defaultRuntimeDeps })
    void manager.reload()
    let disposed = false
    let unlisten: (() => void) | undefined
    void listen('extension:changed', () => {
      void manager.reload()
    }).then((fn) => {
      if (disposed) fn()
      else unlisten = fn
    })

    // E3 行为事件：把宠物上的交互广播给所有行为脚本（bridge.on('pet:click' | 'pet:dblclick' | 'pet:hover' | 'pet:idle')）
    const IDLE_MS = 45_000
    let idleTimer = window.setTimeout(() => {}, 0)
    window.clearTimeout(idleTimer)
    const emit = (event: string, payload?: unknown): void =>
      manager.broadcast(event, payload ?? null)
    const resetIdle = (): void => {
      window.clearTimeout(idleTimer)
      idleTimer = window.setTimeout(() => {
        emit('pet:idle', { seconds: Math.round(IDLE_MS / 1000) })
        resetIdle()
      }, IDLE_MS)
    }
    const onClick = (): void => {
      emit('pet:click')
      resetIdle()
    }
    const onDblClick = (): void => {
      emit('pet:dblclick')
      resetIdle()
    }
    const onEnter = (): void => {
      emit('pet:hover', { inside: true })
      resetIdle()
    }
    const onLeave = (): void => {
      emit('pet:hover', { inside: false })
    }
    let hoverRaf = 0
    const onMove = (): void => {
      if (hoverRaf) return
      hoverRaf = window.requestAnimationFrame(() => {
        hoverRaf = 0
        resetIdle()
      })
    }
    document.addEventListener('click', onClick, true)
    document.addEventListener('dblclick', onDblClick, true)
    document.documentElement.addEventListener('mouseenter', onEnter)
    document.documentElement.addEventListener('mouseleave', onLeave)
    document.addEventListener('pointermove', onMove, { passive: true })
    resetIdle()
    return () => {
      disposed = true
      unlisten?.()
      window.clearTimeout(idleTimer)
      if (hoverRaf) window.cancelAnimationFrame(hoverRaf)
      document.removeEventListener('click', onClick, true)
      document.removeEventListener('dblclick', onDblClick, true)
      document.documentElement.removeEventListener('mouseenter', onEnter)
      document.documentElement.removeEventListener('mouseleave', onLeave)
      document.removeEventListener('pointermove', onMove)
      manager.dispose()
    }
  }, [])
  return null
}
