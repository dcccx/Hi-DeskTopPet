/**
 * 单次短对话（P2：扩展 `ai.chat` 能力、P2：记忆自动抽取共用）
 *
 * 复用当前 AI 连接 / 密钥 / 预算与用量统计：不流式推给界面、不写聊天记录；
 * 返回模型回复文本。预算超出按 `budgetAction` 处理（warn 继续 / downgrade 切轻量 / stop 拒绝）。
 */

import { streamSimple } from '@mariozechner/pi-ai'

import { aiBudgetCheck, aiRecordUsage, getConfig, petAiProfileGet, type AiConfig } from '../api'
import { installAiFetchBridge } from './bridge'
import {
  applyProfile,
  estimateCostMicros,
  normalizeAiConfig,
  profileById,
  resolveAiKeySecretName,
  resolveAiModel,
  withProfileModel,
} from './catalog'
import { tauriNetStreamTransport } from './tauriTransport'

const PLACEHOLDER_KEY = 'desktop-pet-rust-managed'
const QUICK_TIMEOUT_MS = 30_000
const QUICK_MAX_TOKENS = 400

export interface QuickChatOptions {
  maxTokens?: number
  timeoutMs?: number
  signal?: AbortSignal
  /** 测试注入：跳过预算检查 */
  skipBudget?: boolean
}

/** 用给定配置发一次短对话，返回纯文本 */
export async function quickChatWithConfig(
  aiInput: AiConfig,
  prompt: string,
  system?: string | null,
  options: QuickChatOptions = {},
): Promise<string> {
  const config = normalizeAiConfig(aiInput)
  if (!config.enabled) {
    throw new Error('AI 功能未开启：请在「设置 → AI」打开总开关')
  }
  const text = prompt.trim()
  if (!text) throw new Error('prompt 不能为空')

  let runAi = config
  let modelId = config.model
  if (!options.skipBudget) {
    const budget = await aiBudgetCheck().catch(() => null)
    if (budget?.exceeded) {
      if (budget.action === 'stop') {
        throw new Error(
          '今日 token 预算已用尽（预算动作：停止）。可到「设置 → AI → 用量与预算」调整预算',
        )
      }
      if (budget.action === 'downgrade') {
        if (config.fastProfileId && profileById(config, config.fastProfileId)) {
          const fastAi = applyProfile(config, config.fastProfileId)
          runAi = fastAi
          modelId = config.fastModel?.trim() || fastAi.model
        } else if (config.fastModel && config.fastModel !== modelId) {
          modelId = config.fastModel
        }
      }
    }
  }

  const resolved = resolveAiModel(
    modelId === runAi.model ? runAi : withProfileModel(runAi, modelId),
  )
  const secretName = resolved.needsKey
    ? await resolveAiKeySecretName({
        id: runAi.activeProfileId,
        provider: runAi.provider,
        localOllama: runAi.localOllama,
      })
    : null
  const uninstall = installAiFetchBridge({
    baseUrl: resolved.baseUrl,
    auth:
      resolved.needsKey && secretName && resolved.authStyle
        ? { secret: secretName, style: resolved.authStyle }
        : null,
    transport: tauriNetStreamTransport,
    idleTimeoutSec: 60,
  })

  const controller = new AbortController()
  const timeoutMs = options.timeoutMs ?? QUICK_TIMEOUT_MS
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  const forwardAbort = (): void => controller.abort()
  if (options.signal?.aborted) controller.abort()
  options.signal?.addEventListener('abort', forwardAbort, { once: true })

  try {
    const stream = streamSimple(
      resolved.model,
      {
        systemPrompt:
          (system ?? '').trim() || '你是一个简洁的中文助手，直接回答问题，不要寒暄或多余解释。',
        messages: [{ role: 'user', content: text, timestamp: Date.now() }],
      },
      {
        apiKey: PLACEHOLDER_KEY,
        maxRetries: 0,
        maxTokens: options.maxTokens ?? QUICK_MAX_TOKENS,
        timeoutMs,
        signal: controller.signal,
      },
    )
    let reply = ''
    let failure: string | null = null
    let inputTokens = 0
    let outputTokens = 0
    for await (const event of stream) {
      if (event.type === 'text_delta') reply += event.delta
      if (event.type === 'error') failure = event.error.errorMessage || '模型返回错误'
      if (event.type === 'done') {
        const usage = (event as { message?: { usage?: { input?: number; output?: number } } })
          .message?.usage
        inputTokens += usage?.input ?? 0
        outputTokens += usage?.output ?? 0
      }
    }
    if (failure) {
      throw new Error(
        controller.signal.aborted && !options.signal?.aborted
          ? `AI 请求超时（${Math.round(timeoutMs / 1000)} 秒）`
          : failure,
      )
    }
    const trimmed = reply.trim()
    if (!trimmed) throw new Error('AI 返回了空回复')
    if (inputTokens > 0 || outputTokens > 0) {
      const costMicros = estimateCostMicros(resolved.model, inputTokens, outputTokens)
      await aiRecordUsage(resolved.model.id, inputTokens, outputTokens, costMicros).catch(
        () => undefined,
      )
    }
    return trimmed
  } finally {
    clearTimeout(timer)
    options.signal?.removeEventListener('abort', forwardAbort)
    uninstall()
  }
}

/** 扩展 `ai.chat` 能力入口：按「当前宠物绑定连接 → 全局默认连接」解析配置后发短对话 */
export async function quickChatForExtension(
  prompt: string,
  system?: string | null,
): Promise<string> {
  const cfg = await getConfig()
  const ai = normalizeAiConfig(cfg.ai)
  const petProfile = await petAiProfileGet().catch(() => null)
  const profileId = petProfile && profileById(ai, petProfile) ? petProfile : ai.activeProfileId
  return quickChatWithConfig(applyProfile(ai, profileId), prompt, system)
}
