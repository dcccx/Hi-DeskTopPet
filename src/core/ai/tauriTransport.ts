/** Tauri 事件 + `net_stream_*` 命令实现的浏览器桥传输（只在真实窗口里加载） */

import { listen } from '@tauri-apps/api/event'

import { netStreamCancel, netStreamStart } from '../api'
import type { BridgeStreamTransport } from './bridge'

export const tauriNetStreamTransport: BridgeStreamTransport = {
  start(req) {
    return netStreamStart({
      id: req.id,
      url: req.url,
      method: req.method,
      headers: req.headers,
      body: req.body,
      authSecret: req.authSecret,
      authStyle: req.authStyle,
      idleTimeoutSec: req.idleTimeoutSec,
    })
  },
  cancel(id) {
    return netStreamCancel(id)
  },
  async subscribe(handler) {
    return listen<{
      id: string
      kind: 'open' | 'data' | 'end' | 'error'
      status?: number
      headers?: Record<string, string>
      data?: string
      error?: string
    }>('net:stream', (event) => handler(event.payload))
  },
}
