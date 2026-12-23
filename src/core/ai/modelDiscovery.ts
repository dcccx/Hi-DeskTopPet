/**
 * 厂商模型列表实时刷新（docs/05 §28）
 *
 * 为什么需要：pi-ai 的模型目录是打包时生成的静态表（`models.generated.js`），
 * 厂商发布新模型（例如 DeepSeek V4.1）只能等 pi-ai 发新版。这里改为直接请求
 * 厂商自己的模型列表接口，拿到最新 id：
 *   - OpenAI 兼容（deepseek / openai / moonshot / zai / openrouter / groq / cerebras / xai）：
 *     `GET {baseUrl}/models`（Bearer 鉴权）
 *   - Anthropic Messages 兼容（anthropic / minimax）：`GET {baseUrl}/v1/models?limit=1000`
 *     （`x-api-key` 鉴权 + `anthropic-version` 头）
 *
 * 复用聊天同一条 fetch 桥（`bridge.ts` + Rust `net_stream_start`）：API Key 不出 Rust，
 * 由 `authSecret` 指定 DPAPI 里的密钥名注入；同样支持 https 与回环 http 校验。
 * 成功结果写入 `catalog.ts` 的实时缓存（modelsFor 合并下拉、resolveAiModel 合成模型）。
 */

import { installAiFetchBridge, type BridgeStreamTransport } from './bridge'
import {
  AI_CUSTOM_PROVIDER,
  isKnownProvider,
  isValidBaseUrl,
  modelsFor,
  rememberDiscoveredModels,
  resolveProviderBaseUrl,
  type DiscoveredModelOption,
} from './catalog'
import { tauriNetStreamTransport } from './tauriTransport'

/** 自动刷新的有效期：超过后再次打开设置页会在后台重拉一次（毫秒） */
export const MODEL_DISCOVERY_TTL_MS = 12 * 60 * 60 * 1000
/** 单次响应的模型数量上限（OpenRouter 这类聚合平台也够用） */
const MAX_MODELS = 600
/** 拉取模型列表的超时（毫秒） */
const DISCOVERY_TIMEOUT_MS = 20_000

export interface FetchProviderModelsInput {
  /** 已知厂商 id（不能是 custom；本地 Ollama 另走手动填模型名） */
  provider: string
  /** 连接的 Base URL 覆盖（留空用厂商默认端点） */
  baseUrl?: string | null
  /** 已保存的密钥名（DPAPI 名称；由前端解析后传入，Key 本身不过前端） */
  secretName: string | null
  /** 鉴权头方式：Anthropic 系 x-api-key，其余 bearer；默认按厂商模板推断 */
  authStyle?: 'bearer' | 'x-api-key' | null
  signal?: AbortSignal
  /** 测试用：覆盖网络传输（默认走 Tauri net_stream） */
  transport?: BridgeStreamTransport
}

export interface FetchProviderModelsResult {
  models: DiscoveredModelOption[]
  /** 实际请求的模型列表地址（用于界面提示） */
  endpoint: string
  /** 成功时间（毫秒时间戳，与缓存一致） */
  at: number
}

function positiveInt(...values: unknown[]): number | undefined {
  for (const value of values) {
    const n = typeof value === 'number' ? value : Number(value)
    if (Number.isFinite(n) && n > 0) return Math.min(Math.round(n), 100_000_000)
  }
  return undefined
}

/**
 * 解析厂商返回的模型列表 JSON
 *
 * 同时兼容 OpenAI（`{ data: [{ id, name?, context_window?, max_output_tokens? }] }`）、
 * Anthropic（`{ data: [{ id, display_name }] }`）与裸数组；字段缺失时回落到 id。
 */
export function parseModelList(json: unknown): DiscoveredModelOption[] {
  const root = json && typeof json === 'object' ? (json as Record<string, unknown>) : null
  const list = root && Array.isArray(root.data) ? root.data : Array.isArray(json) ? json : []
  const out: DiscoveredModelOption[] = []
  const seen = new Set<string>()
  for (const item of list) {
    if (!item || typeof item !== 'object') continue
    const record = item as Record<string, unknown>
    const id = typeof record.id === 'string' ? record.id.trim() : ''
    if (!id || seen.has(id)) continue
    seen.add(id)
    const nameRaw = [record.name, record.display_name, record.displayName].find(
      (value): value is string => typeof value === 'string' && value.trim().length > 0,
    )
    const contextWindow = positiveInt(
      record.context_window,
      record.max_input_tokens,
      record.context_length,
      record.contextWindow,
      record.max_context_length,
    )
    const maxTokens = positiveInt(
      record.max_output_tokens,
      record.max_tokens,
      record.maxTokens,
      record.maxOutputTokens,
    )
    let reasoning: boolean | undefined
    if (typeof record.reasoning === 'boolean') reasoning = record.reasoning
    else if (record.effort && typeof record.effort === 'object') reasoning = true
    out.push({
      id: id.slice(0, 160),
      name: (nameRaw?.trim() || id).slice(0, 160),
      ...(contextWindow ? { contextWindow } : {}),
      ...(maxTokens ? { maxTokens } : {}),
      ...(reasoning !== undefined ? { reasoning } : {}),
    })
    if (out.length >= MAX_MODELS) break
  }
  return out
}

/** 从非 2xx 响应体里摘一句可读错误（不含请求头，不会带出密钥） */
function errorSnippet(text: string): string {
  const trimmed = text.trim()
  if (!trimmed) return ''
  try {
    const parsed = JSON.parse(trimmed) as Record<string, unknown>
    const err = parsed.error
    let message = ''
    if (typeof err === 'string') message = err
    else if (err && typeof err === 'object') {
      const inner = (err as Record<string, unknown>).message
      if (typeof inner === 'string') message = inner
    }
    if (!message && typeof parsed.message === 'string') message = parsed.message
    if (message.trim()) return ` · ${message.trim().slice(0, 140)}`
  } catch {
    // 非 JSON 错误体，退回截断原文
  }
  return ` · ${trimmed.replace(/\s+/g, ' ').slice(0, 140)}`
}

/** 该厂商是否支持实时拉取模型列表（自定义端点与本地 Ollama 不在内） */
export function supportsModelDiscovery(provider: string): boolean {
  return provider !== AI_CUSTOM_PROVIDER && isKnownProvider(provider)
}

/**
 * 向厂商模型列表接口拉取最新模型（失败抛中文错误；成功同时写入 catalog 实时缓存）
 *
 * 调用前请确认该连接已保存 API Key（没有 Key 时厂商会返回 401）。
 */
export async function fetchProviderModels(
  input: FetchProviderModelsInput,
): Promise<FetchProviderModelsResult> {
  const provider = input.provider
  if (!supportsModelDiscovery(provider)) {
    throw new Error('当前厂商不支持自动获取模型列表，请手动填写模型名')
  }
  const template = modelsFor(provider)[0]
  const baseUrl = resolveProviderBaseUrl(provider, input.baseUrl)
  if (!template || !baseUrl) throw new Error('当前厂商缺少默认端点，无法获取模型列表')
  if (!isValidBaseUrl(baseUrl)) {
    throw new Error('端点只支持 https；明文 http 仅允许本机 127.0.0.1 / localhost')
  }

  const anthropicStyle = template.api === 'anthropic-messages'
  const authStyle = input.authStyle ?? (anthropicStyle ? 'x-api-key' : 'bearer')
  // 多数 OpenAI 兼容端点是 …/v1，DeepSeek 是根地址也支持 /models；Anthropic 必须带 /v1
  const endpoint = anthropicStyle
    ? `${baseUrl.endsWith('/v1') ? baseUrl : `${baseUrl}/v1`}/models?limit=1000`
    : `${baseUrl}/models`

  const transport = input.transport ?? tauriNetStreamTransport
  const uninstall = installAiFetchBridge({
    baseUrl,
    auth: input.secretName ? { secret: input.secretName, style: authStyle } : null,
    transport,
    idleTimeoutSec: 20,
  })

  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), DISCOVERY_TIMEOUT_MS)
  const forwardAbort = (): void => controller.abort()
  if (input.signal?.aborted) controller.abort()
  input.signal?.addEventListener('abort', forwardAbort, { once: true })

  try {
    const headers: Record<string, string> = { Accept: 'application/json' }
    if (anthropicStyle) headers['anthropic-version'] = '2023-06-01'
    const response = await fetch(endpoint, {
      method: 'GET',
      headers,
      signal: controller.signal,
    })
    const text = await response.text().catch(() => '')
    if (controller.signal.aborted) {
      throw new Error(input.signal?.aborted ? '已取消' : '获取模型列表超时（20 秒）')
    }
    if (!response.ok) {
      throw new Error(`获取模型列表失败：HTTP ${response.status}${errorSnippet(text)}`)
    }
    let json: unknown
    try {
      json = JSON.parse(text)
    } catch {
      throw new Error('模型列表响应不是合法 JSON（端点可能不是 OpenAI / Anthropic 兼容接口）')
    }
    const models = parseModelList(json)
    if (models.length === 0) {
      throw new Error('厂商返回的模型列表为空（该端点可能不提供 /models 接口）')
    }
    rememberDiscoveredModels(provider, baseUrl, models)
    return { models, endpoint, at: Date.now() }
  } finally {
    clearTimeout(timer)
    input.signal?.removeEventListener('abort', forwardAbort)
    uninstall()
  }
}
