/**
 * 上下文预算与压缩（A3 后续，docs/05 §18）
 *
 * pi-agent-core / pi-ai 不做上下文裁剪也不做 compaction：
 *   - 模型窗口来自 pi-ai 模型元数据 `contextWindow`（自定义端点 / Ollama 在 catalog 里按 128k 兜底）
 *   - 发请求前估算 `systemPrompt + 工具 schema + 历史消息 + 本轮输入` 的 token
 *   - 超过预算的触发比例（75%）时，把「较早」的轮次压缩成摘要，只保留最近 `keepTurns` 轮原文
 *   - 摘要写进 system prompt（不破坏 user/assistant 角色交替），并落库到 `chat_compactions`
 * 估算为启发式：ASCII 约 4 字符 1 token，非 ASCII 约 0.75 字 1 token（偏保守）。
 */

import { streamSimple, type Api, type Model } from '@mariozechner/pi-ai'

import type { PetAgentHistoryMessage } from './types'

/** 为模型回复预留的 token（窗口预算里先扣掉） */
export const CONTEXT_RESERVE_TOKENS = 4096
/** 达到可用预算的该比例时触发压缩 */
export const CONTEXT_TRIGGER_RATIO = 0.75
/** 摘要请求最大输出 token */
const SUMMARY_MAX_TOKENS = 700
/** 摘要请求超时（毫秒） */
const SUMMARY_TIMEOUT_MS = 30_000
/** 占位 Key：真正鉴权由 Rust 流式代理注入 */
const SUMMARY_PLACEHOLDER_KEY = 'desktop-pet-rust-managed'

/** 粗估文本 token */
export function estimateTokens(text: string): number {
  if (!text) return 0
  let ascii = 0
  let nonAscii = 0
  for (const ch of text) {
    if ((ch.codePointAt(0) ?? 0) > 0x7f) nonAscii += 1
    else ascii += 1
  }
  return Math.ceil(ascii / 4 + nonAscii * 0.75)
}

export function estimateMessagesTokens(messages: readonly PetAgentHistoryMessage[]): number {
  let total = 0
  for (const message of messages) total += estimateTokens(message.content) + 4
  return total
}

export function estimateToolsTokens(tools: readonly unknown[]): number {
  try {
    return estimateTokens(JSON.stringify(tools))
  } catch {
    return 0
  }
}

/** 可用上下文预算（已扣除预留输出 token） */
export function contextBudget(
  model: Pick<Model<Api>, 'contextWindow'>,
  budgetTokens: number,
): number {
  const window =
    Number.isFinite(model.contextWindow) && model.contextWindow > 0 ? model.contextWindow : 128_000
  const raw = budgetTokens > 0 ? budgetTokens : window
  return Math.max(1024, raw - CONTEXT_RESERVE_TOKENS)
}

/**
 * 把历史切成「较早（older）」与「保留最近 keepTurns 轮（recent）」
 * 一轮以 user 消息开始；不足 keepTurns 轮时全部保留。历史不含当前正在发送的这条用户消息。
 */
export function splitHistory(
  history: PetAgentHistoryMessage[],
  keepTurns: number,
): { older: PetAgentHistoryMessage[]; recent: PetAgentHistoryMessage[] } {
  const keep = Math.max(1, Math.floor(keepTurns))
  let userSeen = 0
  let boundary = -1
  for (let i = history.length - 1; i >= 0; i -= 1) {
    if (history[i]?.role === 'user') {
      userSeen += 1
      if (userSeen === keep) {
        boundary = i
        break
      }
    }
  }
  if (boundary <= 0) return { older: [], recent: history }
  return { older: history.slice(0, boundary), recent: history.slice(boundary) }
}

/** 把较早的对话（+ 已有摘要）交给模型生成一段新的摘要 */
export async function summarizeHistory(
  model: Model<Api>,
  previousSummary: string | null,
  older: PetAgentHistoryMessage[],
  signal?: AbortSignal,
): Promise<string> {
  const transcript = older
    .map(
      (message) =>
        `${message.role === 'user' ? '用户' : '助手'}：${message.content.slice(0, 4000)}`,
    )
    .join('\n')
  const prompt = [
    previousSummary ? `之前已压缩的摘要（请把新的对话一并合并进去）：\n${previousSummary}\n` : '',
    '请把下面这段较早的对话压缩成简洁摘要（中文，不超过 600 字），保留：用户的目标与偏好、重要事实与结论、未完成的事项、已经产生的文件或操作。不要编造未出现的信息。',
    '----',
    transcript,
  ]
    .filter(Boolean)
    .join('\n\n')

  const stream = streamSimple(
    model,
    {
      systemPrompt: '你是一个对话摘要助手。只输出摘要正文，不要寒暄或额外说明。',
      messages: [{ role: 'user', content: prompt, timestamp: Date.now() }],
    },
    {
      apiKey: SUMMARY_PLACEHOLDER_KEY,
      maxRetries: 0,
      maxTokens: SUMMARY_MAX_TOKENS,
      timeoutMs: SUMMARY_TIMEOUT_MS,
      signal,
    },
  )
  let text = ''
  let failure: string | null = null
  for await (const event of stream) {
    if (event.type === 'text_delta') text += event.delta
    if (event.type === 'error') failure = event.error.errorMessage || '摘要生成失败'
  }
  if (failure) throw new Error(failure)
  const summary = text.trim()
  if (!summary) throw new Error('摘要为空')
  return summary
}

/** 会话里已保存的压缩记录 */
export interface CachedCompaction {
  summary: string
  covered: number
}

export interface PrepareContextInput {
  model: Model<Api>
  systemPrompt: string
  tools: readonly unknown[]
  history: PetAgentHistoryMessage[]
  /** 本轮将要发送的用户消息 */
  inputText: string
  /** 设置项：0 = 自动取模型窗口 */
  budgetTokens: number
  /** 设置项：保留最近轮数 */
  keepTurns: number
  /** 上次落库的压缩记录（可将 old summary 与新的较早消息合并） */
  cachedSummary?: CachedCompaction | null
  /** 新摘要生成后回调（用于落库） */
  onCompaction?: (summary: string, covered: number) => void | Promise<void>
  signal?: AbortSignal
}

export interface PreparedContext {
  /** 可能已附加「较早对话摘要」段的 system prompt */
  systemPrompt: string
  /** 实际带给模型的最近历史 */
  history: PetAgentHistoryMessage[]
  summary: string | null
  /** 已被压缩 / 丢弃覆盖的原历史消息条数 */
  covered: number
  compacted: boolean
  usedTokens: number
  budgetTokens: number
}

/**
 * 计算本轮实际发送的上下文：超预算时压缩较早历史（摘要 + 丢弃兜底）
 *
 * - 摘要生成失败时退化为直接丢弃较早轮流，保证请求能发出去
 * - 仍超预算时继续从最前面丢弃（至少保留末尾 2 条）
 */
export async function prepareContext(input: PrepareContextInput): Promise<PreparedContext> {
  const budget = contextBudget(input.model, input.budgetTokens)
  const fixed = estimateTokens(input.systemPrompt) + estimateToolsTokens(input.tools)
  const cacheUsable =
    input.cachedSummary &&
    input.cachedSummary.covered > 0 &&
    input.cachedSummary.covered <= input.history.length
  let summary = cacheUsable ? (input.cachedSummary?.summary ?? null) : null
  let covered = cacheUsable ? (input.cachedSummary?.covered ?? 0) : 0
  let active = input.history.slice(covered)

  const usage = (): number =>
    fixed +
    estimateMessagesTokens(active) +
    estimateTokens(input.inputText) +
    (summary ? estimateTokens(summary) + 8 : 0)

  let compacted = false
  const trigger = Math.floor(budget * CONTEXT_TRIGGER_RATIO)
  if (usage() > trigger) {
    const { older, recent } = splitHistory(active, input.keepTurns)
    if (older.length > 0) {
      try {
        const next = await summarizeHistory(input.model, summary, older, input.signal)
        summary = next
        covered += older.length
        active = recent
        compacted = true
        await input.onCompaction?.(next, covered)
      } catch {
        // 摘要失败：丢弃较早轮次，保证本轮请求能发出去
        active = recent
        covered += older.length
        compacted = true
      }
    }
    // 仍超预算（保留轮太长 / 工具定义过大）：继续从最前面丢弃，至少保留末尾两条
    while (usage() > budget && active.length > 2) {
      active = active.slice(1)
      covered += 1
      compacted = true
    }
  }

  const systemPrompt = summary
    ? `${input.systemPrompt}\n\n## 较早对话摘要（原始消息已压缩）\n${summary}`
    : input.systemPrompt
  const usedTokens =
    estimateTokens(systemPrompt) +
    estimateToolsTokens(input.tools) +
    estimateMessagesTokens(active) +
    estimateTokens(input.inputText)
  return {
    systemPrompt,
    history: active,
    summary,
    covered,
    compacted,
    usedTokens,
    budgetTokens: budget,
  }
}
