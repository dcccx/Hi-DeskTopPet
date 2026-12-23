/**
 * 本地轻量伴侣 Agent 适配层（docs/05 §12.5）
 *
 * 业务 UI（聊天窗 / 设置页）只依赖这里的接口，不直接 import pi-ai / pi-agent-core：
 * 以后换底座（例如 L2 远端入口后端）只改 `src/core/ai/` 内部实现。
 *
 * A2 起 `local-pi` 启用 L1 白名单工具（docs/05 §12.2）：
 *   - 工具调用先发 `tool-call`，只读/表现类自动执行，写操作再发 `approval-required`；
 *   - 调用方用 `respondApproval(callId, allowed)` 答复（`允许一次` / `拒绝`）；
 *   - 执行完发 `tool-result`（ok / 一句话结果摘要）。
 */

import type { PersonaDoc } from '../api'

export type PetAgentBackendKind = 'local-pi' | 'remote'

/** 写操作确认等待上限（秒）：超过后按拒绝处理（docs/05 §12.3） */
export const APPROVAL_TIMEOUT_SEC = 60

/** 语义表演 cue（与后端 `commands::window::canonical_cue`、PetDirector 对齐） */
export type PetCueKind =
  'think' | 'drop' | 'success' | 'error' | 'click' | 'doubleClick' | 'dragEnd' | 'idle'

/** 传给模型的对话历史（来自 SQLite，只含纯文本） */
export interface PetAgentHistoryMessage {
  role: 'user' | 'assistant'
  content: string
}

export interface PetAgentStreamInput {
  /** 会话 id（用于 provider 的会话缓存 / 日志关联） */
  sessionId: string
  /** 本次要发送的用户消息 */
  text: string
  /** 本次之前的历史（不含 text）；省略表示从空白开始 */
  history?: PetAgentHistoryMessage[]
  /** 本轮生效的人格（A1）：后端据此拼 system prompt；省略用通用提示词 */
  persona?: PersonaDoc | null
  signal?: AbortSignal
}

export type PetAgentEvent =
  | { type: 'text-delta'; delta: string }
  | { type: 'tool-call'; callId: string; name: string; args: unknown; tier: 'auto' | 'confirm' }
  | { type: 'tool-result'; callId: string; ok: boolean; summary: string }
  | {
      type: 'approval-required'
      callId: string
      name: string
      args: unknown
      /** 超时按拒绝处理的秒数（不传按 `APPROVAL_TIMEOUT_SEC`） */
      timeoutSec?: number
    }
  | { type: 'cue'; cue: PetCueKind; holdSec?: number }
  | {
      type: 'context'
      /** 本轮估算输入 token（含系统提示词、工具定义、历史与本轮输入） */
      usedTokens: number
      /** 可用上下文预算（已扣除预留输出） */
      budgetTokens: number
      /** 本轮是否触发了压缩 */
      compacted: boolean
    }
  | { type: 'done'; usage?: { inputTokens: number; outputTokens: number } }
  | { type: 'error'; message: string }

export interface PetAgentBackend {
  readonly kind: PetAgentBackendKind
  /** 流式发出一条消息；消费完毕即表示本轮结束（含 error / done） */
  stream(input: PetAgentStreamInput): AsyncIterable<PetAgentEvent>
  /**
   * 对 `approval-required` 作出决定（`true` 允许一次 / `false` 拒绝）
   *
   * 未知或已结束的 callId 直接忽略；前端超时也会调用 `respondApproval(callId, false)`，
   * 后端自己的超时定时器兜底。
   */
  respondApproval(callId: string, allowed: boolean): void
  dispose(): Promise<void>
}

export interface PetAgentTestResult {
  ok: boolean
  /** 给人看的模型显示名 */
  model: string
  /** 模型返回的短文本（测试连接只要求最小回复） */
  text: string
  latencyMs: number
}
