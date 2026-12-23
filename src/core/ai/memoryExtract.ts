/**
 * 对话自动摘要抽取记忆（A5 补遗，默认关闭）
 *
 * 每 4 轮成功回复（由调用方计数）用一次轻量短对话从最近对话里抽取值得长期记住的
 * 事实 / 偏好，写入当前宠物的「工作区」作用域记忆。默认关闭（会额外消耗 token），
 * 开关在「设置 → AI → 记忆」；遵守每日预算（quickChatWithConfig 内处理），
 * 失败静默忽略，绝不打断正常聊天。
 */

import { memoryAdd, memoryList, type AiConfig } from '../api'
import { quickChatWithConfig } from './quickChat'

/** 每多少轮成功回复抽取一次 */
export const MEMORY_EXTRACT_EVERY_TURNS = 4
/** 单次最多抽取条数 */
export const MEMORY_EXTRACT_MAX_ITEMS = 3
/** 单条最大长度 */
export const MEMORY_EXTRACT_MAX_CHARS = 120

/** 从模型回复里解析 JSON 字符串数组（容忍 ```json 代码块与前后说明文字） */
export function parseExtractedMemories(raw: string): string[] {
  const text = raw.trim()
  if (!text) return []
  const start = text.indexOf('[')
  const end = text.lastIndexOf(']')
  if (start < 0 || end <= start) return []
  const slice = text.slice(start, end + 1)
  let parsed: unknown
  try {
    parsed = JSON.parse(slice)
  } catch {
    return []
  }
  if (!Array.isArray(parsed)) return []
  const out: string[] = []
  for (const item of parsed) {
    if (typeof item !== 'string') continue
    const cleaned = item.replace(/\s+/g, ' ').trim()
    if (cleaned.length < 3 || cleaned.length > MEMORY_EXTRACT_MAX_CHARS) continue
    if (out.includes(cleaned)) continue
    out.push(cleaned)
    if (out.length >= MEMORY_EXTRACT_MAX_ITEMS) break
  }
  return out
}

export interface MemoryExtractMessage {
  role: 'user' | 'assistant'
  content: string
}

let inFlight = false

/** 是否已满足自动抽取的前置开关（不含轮次判断） */
export function autoMemoryEnabled(
  ai: Pick<AiConfig, 'enabled' | 'autoMemorySummary'> & { agent: { memoryEnabled: boolean } },
): boolean {
  return ai.enabled && ai.autoMemorySummary === true && ai.agent.memoryEnabled
}

/**
 * 尝试从最近对话里抽取记忆；返回新增条数（不满足条件 / 失败 / 已在进行中返回 0）
 *
 * 用 `skipDuplicate` 对比已有记忆，避免重复写入；新记忆写入 `workspace` 作用域。
 */
export async function maybeExtractMemories(
  ai: AiConfig,
  history: readonly MemoryExtractMessage[],
): Promise<number> {
  if (!autoMemoryEnabled(ai)) return 0
  if (inFlight) return 0
  const recent = history
    .filter((m) => (m.role === 'user' || m.role === 'assistant') && m.content.trim().length > 0)
    .slice(-6)
  if (recent.length < 2) return 0
  inFlight = true
  try {
    const existing = await memoryList(null, null, 60).catch(() => [])
    const existingText = existing
      .slice(0, 40)
      .map((item) => `- ${item.content.replace(/\s+/g, ' ').slice(0, 100)}`)
      .join('\n')
    const transcript = recent
      .map(
        (m) =>
          `${m.role === 'user' ? '用户' : '助手'}：${m.content.replace(/\s+/g, ' ').slice(0, 600)}`,
      )
      .join('\n')
    const system =
      '你是一个长期记忆抽取助手。只输出 JSON 字符串数组，不要输出解释、代码块标记或其它文字。'
    const prompt = [
      '从下面的对话片段中抽取值得长期记住的、关于用户的事实 / 稳定偏好 / 长期目标 / 重要约定。',
      `要求：每条不超过 ${MEMORY_EXTRACT_MAX_CHARS} 字，最多 ${MEMORY_EXTRACT_MAX_ITEMS} 条；不要记录一次性闲聊、密码 / 密钥等敏感凭据；已有记忆里已经包含的不要重复。没有值得记住的就返回 []。`,
      '',
      `已有记忆：\n${existingText || '（无）'}`,
      '',
      `对话片段：\n${transcript}`,
      '',
      '只返回 JSON 字符串数组。',
    ].join('\n')
    const raw = await quickChatWithConfig(ai, prompt, system, {
      maxTokens: 240,
      timeoutMs: 25_000,
    })
    const items = parseExtractedMemories(raw)
    if (items.length === 0) return 0
    const known = new Set(existing.map((item) => item.content.replace(/\s+/g, ' ').trim()))
    let added = 0
    for (const item of items) {
      if (known.has(item)) continue
      try {
        await memoryAdd(item, 'workspace')
        known.add(item)
        added += 1
      } catch {
        // 单条写入失败不影响其它条
      }
    }
    return added
  } catch {
    return 0
  } finally {
    inFlight = false
  }
}
