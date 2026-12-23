import { useEffect } from 'react'
import { listen } from '@tauri-apps/api/event'

import { aiQuickChatReply, describeError } from '@/core/api'

/**
 * 扩展 `ai.chat` 能力的隐藏宿主（P2）
 *
 * Rust 侧 `ai.chat` 能力通过 `ai:quick-chat` 事件把请求发到宠物窗口；
 * 这里用当前 AI 连接发一次短对话（预算 / 用量都在 `quickChatForExtension` 里处理），
 * 再把结果经 `ai_quick_chat_reply` 回给 Rust。不写聊天记录、不弹界面。
 */
export function AiQuickChatHost() {
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    void listen<{
      requestId: string
      extensionId: string
      prompt: string
      system?: string | null
    }>('ai:quick-chat', (event) => {
      const payload = event.payload
      if (!payload || typeof payload.requestId !== 'string') return
      const prompt = typeof payload.prompt === 'string' ? payload.prompt : ''
      const system = typeof payload.system === 'string' ? payload.system : null
      // pi-ai 模型目录体积很大（500KB+）：扩展真正调用 ai.chat 时才加载，宠物窗口启动不付这笔成本
      const reply = import('@/core/ai/quickChat').then(({ quickChatForExtension }) =>
        quickChatForExtension(prompt, system),
      )
      void reply.then(
        (text) => {
          if (!alive) return
          void aiQuickChatReply(payload.requestId, true, text, null).catch(() => undefined)
        },
        (err: unknown) => {
          if (!alive) return
          void aiQuickChatReply(payload.requestId, false, null, describeError(err)).catch(
            () => undefined,
          )
        },
      )
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [])
  return null
}
