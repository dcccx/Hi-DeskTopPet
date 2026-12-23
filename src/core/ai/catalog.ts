/**
 * AI 厂商 / 模型目录与配置归一（A0）
 *
 * 模型清单以 pi-ai 的注册表（`getModels`）为底，再合并厂商 `/models` 接口实时
 * 发现的新模型（`modelDiscovery.ts` 拉取 → 这里的实时缓存；docs/05 §28），
 * 这样厂商发新模型（如 DeepSeek V4.1）不用等 pi-ai 发版。这里只放行**能用本应用传输层访问**的厂商：
 *   - OpenAI 兼容（Bearer 鉴权）：deepseek / openai / openrouter / groq / cerebras / xai / moonshotai / zai
 *   - Anthropic Messages（`x-api-key` 鉴权）：anthropic / minimax
 *   - 自定义 OpenAI 兼容端点 / 本地 Ollama（免 Key，仅本机回环）
 *
 * 暂不放行：aws bedrock / google / vertex / azure / codex / copilot —— 它们的鉴权
 * 与传输方式（query key、OAuth、AWS 签名）超出了 A0 的 Rust 流式代理能力。
 */

import { getModel, getModels, type Api, type KnownProvider, type Model } from '@mariozechner/pi-ai'

import { secretHas } from '../api'
import type { AgentConfig, AgentPermissionMode, AiConfig, AiProfile, McpServerConfig } from '../api'
import { normalizePersonaId } from './persona'

export interface AiProviderOption {
  id: string
  label: string
  /** 设置页下拉里的补充说明 */
  hint?: string
}

/** 放行的厂商（顺序即设置页下拉顺序：国内常用在前） */
export const AI_PROVIDERS: readonly AiProviderOption[] = [
  { id: 'deepseek', label: 'DeepSeek' },
  { id: 'openai', label: 'OpenAI' },
  { id: 'anthropic', label: 'Anthropic', hint: 'x-api-key 鉴权' },
  { id: 'moonshotai', label: 'Moonshot（月之暗面）' },
  { id: 'moonshotai-cn', label: 'Moonshot 中国区' },
  { id: 'minimax', label: 'MiniMax', hint: 'Anthropic 兼容' },
  { id: 'minimax-cn', label: 'MiniMax 中国区', hint: 'Anthropic 兼容' },
  { id: 'zai', label: 'Z.ai' },
  { id: 'openrouter', label: 'OpenRouter', hint: '聚合平台，模型较多' },
  { id: 'groq', label: 'Groq' },
  { id: 'cerebras', label: 'Cerebras' },
  { id: 'xai', label: 'xAI' },
]

/** 自定义 OpenAI 兼容端点（模型名手填） */
export const AI_CUSTOM_PROVIDER = 'custom'

export const AI_CUSTOM_PROVIDER_OPTION: AiProviderOption = {
  id: AI_CUSTOM_PROVIDER,
  label: '自定义（OpenAI 兼容）',
  hint: '填写 Base URL 与模型名',
}

/** 设置页可选的厂商（pi 支持的放行列表 + 自定义） */
export const AI_PROVIDER_OPTIONS: readonly AiProviderOption[] = [
  ...AI_PROVIDERS,
  AI_CUSTOM_PROVIDER_OPTION,
]

/** 本地 Ollama 默认端点（OpenAI 兼容） */
export const OLLAMA_DEFAULT_BASE_URL = 'http://127.0.0.1:11434/v1'

export const AGENT_CONFIG_DEFAULTS: AgentConfig = {
  enabled: false,
  workingDir: null,
  maxSteps: 24,
  permissionMode: 'ask',
  allowedHosts: [],
  allowAllHosts: false,
  blockedHosts: [],
  memoryEnabled: true,
}

/** Agent 权限模式说明（设置页与聊天窗授权确认弹窗共用） */
export const AGENT_PERMISSION_OPTIONS: readonly {
  id: AgentPermissionMode
  label: string
  description: string
}[] = [
  {
    id: 'ask',
    label: '每次操作都确认',
    description: '包括只读查询在内的工具调用都会弹窗询问（说话、表演等表现类除外）。',
  },
  {
    id: 'auto-low',
    label: '只读自动放行',
    description: '读取文件、查看时间 / 系统状态等只读操作自动执行；写入、命令与联网仍逐个确认。',
  },
  {
    id: 'full-auto',
    label: '完全自动（危险）',
    description: '除危险操作外不再询问；危险操作仍会强制单独确认。适合信任的任务。',
  },
]

export function agentPermissionLabel(mode: AgentPermissionMode): string {
  return AGENT_PERMISSION_OPTIONS.find((item) => item.id === mode)?.label ?? mode
}

/** 默认连接（旧配置迁移 / 新建配置时使用） */
export const AI_DEFAULT_PROFILE: AiProfile = {
  id: 'default',
  name: '默认连接',
  provider: 'deepseek',
  model: 'deepseek-v4-flash',
  baseUrl: null,
  localOllama: false,
}

export const AI_CONFIG_DEFAULTS: AiConfig = {
  enabled: false,
  provider: 'deepseek',
  model: 'deepseek-v4-flash',
  baseUrl: null,
  localOllama: false,
  persona: 'default',
  chatForm: 'panel',
  contextBudgetTokens: 0,
  contextKeepTurns: 6,
  agent: AGENT_CONFIG_DEFAULTS,
  mcpServers: [],
  fastModel: null,
  dailyTokenBudget: 0,
  budgetAction: 'warn',
  profiles: [AI_DEFAULT_PROFILE],
  activeProfileId: 'default',
  fastProfileId: null,
  autoMemorySummary: false,
}

/** 上下文压缩默认保留最近轮数 / 预算上下限 */
export const CONTEXT_KEEP_TURNS_DEFAULT = 6
export const CONTEXT_BUDGET_MAX = 1_000_000
/** 每日 token 预算上限（与 Rust `usage::MAX_DAILY_BUDGET_TOKENS` 一致） */
export const DAILY_TOKEN_BUDGET_MAX = 100_000_000

/** 完全离线模式下禁用的内置工具（联网类；天气小工具 / 扩展 HTTP 工具 / MCP 另有开关） */
export const OFFLINE_BLOCKED_TOOLS: readonly string[] = ['http_fetch', 'render_page']

/** 超预算动作归一：warn / downgrade / stop */
export function normalizeBudgetAction(raw: unknown): AiConfig['budgetAction'] {
  return raw === 'downgrade' || raw === 'stop' ? raw : 'warn'
}

/** 端点是否指向本机回环（与 Rust `config::is_loopback_endpoint` 同口径） */
export function isLoopbackBaseUrl(url: string | null | undefined): boolean {
  if (!url) return false
  const trimmed = url.trim()
  if (!/^https?:\/\//i.test(trimmed)) return false
  try {
    const parsed = new URL(trimmed)
    return ['127.0.0.1', 'localhost', '::1', '[::1]'].includes(parsed.hostname)
  } catch {
    return false
  }
}

/**
 * 是否「完全离线」模式（A5）：本地 Ollama 或自定义端点指向本机回环
 *
 * 离线模式下模型请求只发往本机；联网工具（http_fetch / render_page / 天气 / 扩展 HTTP 工具 / MCP）禁用。
 */
export function isFullyOffline(ai: Pick<AiConfig, 'localOllama' | 'baseUrl'>): boolean {
  // 填了自定义端点时以实际端点为准；未填时本地 Ollama 即离线
  if (ai.baseUrl && ai.baseUrl.trim()) return isLoopbackBaseUrl(ai.baseUrl)
  return ai.localOllama === true
}

/** 按模型单价（USD / 1M tokens）估算本次请求费用，返回美元微元（1e-6 USD） */
export function estimateCostMicros(
  model: { cost?: { input?: number; output?: number } },
  inputTokens: number,
  outputTokens: number,
): number {
  const inputPrice = model.cost?.input ?? 0
  const outputPrice = model.cost?.output ?? 0
  const micros = inputTokens * inputPrice + outputTokens * outputPrice
  return Number.isFinite(micros) && micros > 0 ? Math.round(micros) : 0
}

export interface AiModelOption {
  id: string
  name: string
  api: string
  baseUrl: string
  reasoning: boolean
}

/** 从厂商 `/models` 接口实时发现的模型（补充 pi-ai 打包时的静态目录，docs/05 §28） */
export interface DiscoveredModelOption {
  id: string
  name: string
  contextWindow?: number
  maxTokens?: number
  reasoning?: boolean
}

/** 某厂商 / 端点最近一次实时发现的结果 */
export interface DiscoveredModelCacheEntry {
  /** 最近一次成功刷新的时间（毫秒时间戳） */
  at: number
  models: DiscoveredModelOption[]
}

/** 实时发现列表的本地缓存（localStorage；按「厂商|端点」分开存） */
const DISCOVERED_STORAGE_KEY = 'dshpet.ai.discoveredModels.v1'
const DISCOVERED_CACHE_LIMIT = 600

let discoveredCacheLoaded = false
const discoveredCache = new Map<string, DiscoveredModelCacheEntry>()

function discoveredKey(provider: string, baseUrl: string): string {
  return `${provider}|${baseUrl.toLowerCase()}`
}

function toOptionalPositiveInt(value: unknown): number | undefined {
  const n = typeof value === 'number' ? value : Number(value)
  if (!Number.isFinite(n) || n <= 0) return undefined
  return Math.min(Math.round(n), 100_000_000)
}

function sanitizeDiscoveredModels(raw: unknown): DiscoveredModelOption[] {
  if (!Array.isArray(raw)) return []
  const out: DiscoveredModelOption[] = []
  const seen = new Set<string>()
  for (const item of raw) {
    if (!item || typeof item !== 'object') continue
    const record = item as Record<string, unknown>
    const id = typeof record.id === 'string' ? record.id.trim().slice(0, 160) : ''
    if (!id || seen.has(id)) continue
    seen.add(id)
    const nameRaw = typeof record.name === 'string' ? record.name.trim().slice(0, 160) : ''
    const contextWindow = toOptionalPositiveInt(record.contextWindow)
    const maxTokens = toOptionalPositiveInt(record.maxTokens)
    out.push({
      id,
      name: nameRaw || id,
      ...(contextWindow ? { contextWindow } : {}),
      ...(maxTokens ? { maxTokens } : {}),
      ...(typeof record.reasoning === 'boolean' ? { reasoning: record.reasoning } : {}),
    })
    if (out.length >= DISCOVERED_CACHE_LIMIT) break
  }
  return out
}

function loadDiscoveredCache(): void {
  if (discoveredCacheLoaded) return
  discoveredCacheLoaded = true
  if (typeof localStorage === 'undefined') return
  try {
    const raw = localStorage.getItem(DISCOVERED_STORAGE_KEY)
    if (!raw) return
    const parsed: unknown = JSON.parse(raw)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!value || typeof value !== 'object') continue
      const record = value as Record<string, unknown>
      const at = toOptionalPositiveInt(record.at)
      const models = sanitizeDiscoveredModels(record.models)
      if (at && models.length > 0) discoveredCache.set(key, { at, models })
    }
  } catch {
    // 缓存损坏直接丢掉，下次刷新会重建
  }
}

function persistDiscoveredCache(): void {
  if (typeof localStorage === 'undefined') return
  try {
    const out: Record<string, DiscoveredModelCacheEntry> = {}
    for (const [key, value] of discoveredCache) out[key] = value
    localStorage.setItem(DISCOVERED_STORAGE_KEY, JSON.stringify(out))
  } catch {
    // 存储不可用（配额 / 隐私模式）不影响本次会话内使用
  }
}

/** 厂商实际使用的默认端点（取 pi-ai 静态目录第一条；自定义 / 未知返回 null） */
export function providerDefaultBaseUrl(provider: string): string | null {
  if (provider === AI_CUSTOM_PROVIDER || !isKnownProvider(provider)) return null
  try {
    const first = (getModels(provider as KnownProvider) as readonly Model<Api>[])[0]
    return first ? trimBaseUrl(first.baseUrl) : null
  } catch {
    return null
  }
}

/** 连接实际解析到的厂商端点：用户覆盖优先，否则厂商默认端点（去掉末尾斜杠） */
export function resolveProviderBaseUrl(provider: string, override?: string | null): string | null {
  const raw = (override ?? '').trim()
  if (raw) return trimBaseUrl(raw)
  return providerDefaultBaseUrl(provider)
}

/** 某厂商 / 端点最近一次实时发现的模型与刷新时间（没有则 null） */
export function discoveredModels(
  provider: string,
  baseUrl?: string | null,
): DiscoveredModelCacheEntry | null {
  loadDiscoveredCache()
  const resolved = resolveProviderBaseUrl(provider, baseUrl)
  if (!resolved) return null
  return discoveredCache.get(discoveredKey(provider, resolved)) ?? null
}

/**
 * 记住某厂商 / 端点最近一次实时发现的模型（成功拉取后调用；空列表忽略）
 *
 * 供设置页下拉（modelsFor 合并）与 resolveAiModel（目录外模型合成）复用，
 * 并写入 localStorage 让重启后仍能解析已选的实时模型。
 */
export function rememberDiscoveredModels(
  provider: string,
  baseUrl: string | null | undefined,
  models: readonly DiscoveredModelOption[],
): void {
  if (provider === AI_CUSTOM_PROVIDER || !isKnownProvider(provider)) return
  const resolved = resolveProviderBaseUrl(provider, baseUrl)
  if (!resolved) return
  const cleaned = sanitizeDiscoveredModels(models)
  if (cleaned.length === 0) return
  loadDiscoveredCache()
  discoveredCache.set(discoveredKey(provider, resolved), { at: Date.now(), models: cleaned })
  persistDiscoveredCache()
}

export function isKnownProvider(id: string): boolean {
  return AI_PROVIDERS.some((p) => p.id === id)
}

export function providerLabel(id: string): string {
  return AI_PROVIDER_OPTIONS.find((p) => p.id === id)?.label ?? id
}

/**
 * 某厂商可用模型：pi-ai 内置静态目录 + 该厂商 / 端点最近一次实时发现的模型（去重）
 *
 * `baseUrl` 传连接的端点覆盖；不传按厂商默认端点取实时缓存。
 */
export function modelsFor(provider: string, baseUrl?: string | null): AiModelOption[] {
  if (provider === AI_CUSTOM_PROVIDER || !isKnownProvider(provider)) return []
  try {
    const list = getModels(provider as KnownProvider) as readonly Model<Api>[]
    const out: AiModelOption[] = list.map((m) => ({
      id: m.id,
      name: m.name,
      api: m.api,
      baseUrl: m.baseUrl,
      reasoning: m.reasoning,
    }))
    const discovered = discoveredModels(provider, baseUrl)
    const template = out[0]
    if (discovered && template) {
      const known = new Set(out.map((m) => m.id))
      for (const item of discovered.models) {
        if (known.has(item.id)) continue
        known.add(item.id)
        out.push({
          id: item.id,
          name: item.name,
          api: template.api,
          baseUrl: template.baseUrl,
          reasoning: item.reasoning ?? template.reasoning,
        })
      }
    }
    return out
  } catch {
    return []
  }
}

/** 归一化主机白名单：与 Rust `AgentConfig::normalized` 同一口径（最多 32 个，去重） */
export function normalizeAllowedHosts(raw: unknown): string[] {
  if (!Array.isArray(raw)) return []
  const out: string[] = []
  for (const item of raw) {
    if (typeof item !== 'string') continue
    const host = item.trim().toLowerCase().replace(/\.+$/, '')
    if (!host || host.length > 255) continue
    if (!/^[a-z0-9.*-]+$/.test(host)) continue
    if (host.includes('..')) continue
    if (host.includes('*') && !host.startsWith('*.')) continue
    if (host.startsWith('*.')) {
      const rest = host.slice(2)
      if (!rest.includes('.') || rest.startsWith('.') || rest.endsWith('.')) continue
    } else if (host.startsWith('.') || host.endsWith('.')) {
      continue
    }
    if (!out.includes(host)) out.push(host)
    if (out.length >= 32) break
  }
  return out
}

/** 归一化 Agent 配置（缺省字段回落默认；步数夹到 4–64；hosts 清洗去重） */
export function normalizeAgentConfig(raw?: Partial<AgentConfig> | null): AgentConfig {
  const modeRaw = typeof raw?.permissionMode === 'string' ? raw.permissionMode : ''
  const permissionMode: AgentPermissionMode =
    modeRaw === 'auto-low' || modeRaw === 'full-auto' ? modeRaw : 'ask'
  const stepsRaw = typeof raw?.maxSteps === 'number' ? raw.maxSteps : Number(raw?.maxSteps)
  const maxSteps = Number.isFinite(stepsRaw)
    ? Math.min(64, Math.max(4, Math.round(stepsRaw)))
    : AGENT_CONFIG_DEFAULTS.maxSteps
  const dirRaw = typeof raw?.workingDir === 'string' ? raw.workingDir.trim().slice(0, 1024) : ''
  return {
    enabled: raw?.enabled === true,
    workingDir: dirRaw || null,
    maxSteps,
    permissionMode,
    allowedHosts: normalizeAllowedHosts(raw?.allowedHosts),
    allowAllHosts: raw?.allowAllHosts === true,
    blockedHosts: normalizeAllowedHosts(raw?.blockedHosts),
    memoryEnabled: raw?.memoryEnabled !== false,
  }
}

/** 归一化 AI 配置（缺省字段回落默认；空白端点归 null；未知厂商回落默认） */
/** MCP 服务器配置归一（与 Rust `normalize_mcp_servers` 同口径） */
export function normalizeMcpServers(raw: unknown): McpServerConfig[] {
  if (!Array.isArray(raw)) return []
  const out: McpServerConfig[] = []
  const seen = new Set<string>()
  for (const item of raw.slice(0, 12)) {
    if (!item || typeof item !== 'object') continue
    const record = item as Record<string, unknown>
    const id = typeof record.id === 'string' ? record.id.trim().toLowerCase() : ''
    if (!/^[a-z0-9][a-z0-9-]{0,23}$/.test(id) || id.endsWith('-') || seen.has(id)) continue
    const command = typeof record.command === 'string' ? record.command.trim().slice(0, 260) : ''
    if (!command) continue
    seen.add(id)
    const rawName = typeof record.name === 'string' ? record.name.trim() : ''
    const rawArgs = Array.isArray(record.args) ? record.args : []
    const args = rawArgs
      .filter((arg): arg is string => typeof arg === 'string')
      .map((arg) => arg.trim().slice(0, 260))
      .filter(Boolean)
      .slice(0, 16)
    const env: Record<string, string> = {}
    if (record.env && typeof record.env === 'object' && !Array.isArray(record.env)) {
      for (const [key, value] of Object.entries(record.env as Record<string, unknown>).slice(
        0,
        12,
      )) {
        if (
          /^[A-Za-z_][A-Za-z0-9_]{0,47}$/.test(key) &&
          typeof value === 'string' &&
          value.length <= 400
        ) {
          env[key] = value
        }
      }
    }
    out.push({
      id,
      name: rawName ? rawName.slice(0, 40) : id,
      command,
      args,
      env,
      enabled: record.enabled !== false,
    })
  }
  return out
}

/** 最多保存的连接数（与 Rust `AI_PROFILES_MAX` 一致） */
export const AI_PROFILES_MAX = 12

/** 连接 id 合法：小写字母 / 数字 / -，1–24 字符，首尾不能是 -（与 Rust 同口径） */
export function isValidProfileId(raw: string): boolean {
  const id = raw.trim()
  if (!/^[a-z0-9][a-z0-9-]{0,23}$/.test(id)) return false
  return !id.endsWith('-')
}

/** 生成一个不与现有连接冲突的连接 id（conn-xxxxxx） */
export function makeProfileId(existing: readonly { id: string }[]): string {
  for (let i = 0; i < 32; i += 1) {
    const id = `conn-${Math.random().toString(36).slice(2, 8)}`
    if (isValidProfileId(id) && !existing.some((item) => item.id === id)) return id
  }
  let n = existing.length + 1
  while (existing.some((item) => item.id === `conn-${n}`)) n += 1
  return `conn-${n}`
}

/** 归一单条连接（非法 id / 缺字段回落默认；返回 null 表示丢弃） */
export function normalizeAiProfile(raw: unknown, index = 0): AiProfile | null {
  if (!raw || typeof raw !== 'object') return null
  const record = raw as Record<string, unknown>
  const id = typeof record.id === 'string' ? record.id.trim().toLowerCase() : ''
  if (!isValidProfileId(id)) return null
  const providerRaw = typeof record.provider === 'string' ? record.provider.trim() : ''
  const provider =
    providerRaw === AI_CUSTOM_PROVIDER || isKnownProvider(providerRaw)
      ? providerRaw
      : AI_CONFIG_DEFAULTS.provider
  const fallbackModel =
    provider === AI_CONFIG_DEFAULTS.provider
      ? AI_CONFIG_DEFAULTS.model
      : (modelsFor(provider)[0]?.id ?? '')
  const modelRaw = typeof record.model === 'string' ? record.model.trim().slice(0, 160) : ''
  const baseUrlRaw = typeof record.baseUrl === 'string' ? record.baseUrl.trim().slice(0, 512) : ''
  const nameRaw = typeof record.name === 'string' ? record.name.trim().slice(0, 40) : ''
  return {
    id,
    name: nameRaw || `连接 ${index + 1}`,
    provider,
    model: modelRaw || fallbackModel,
    baseUrl: baseUrlRaw || null,
    localOllama: record.localOllama === true,
  }
}

/** 归一连接列表（去重、上限 12；空列表返回空数组，由 normalizeAiConfig 负责迁移） */
export function normalizeProfiles(raw: unknown): AiProfile[] {
  if (!Array.isArray(raw)) return []
  const out: AiProfile[] = []
  const seen = new Set<string>()
  for (const item of raw.slice(0, AI_PROFILES_MAX)) {
    const profile = normalizeAiProfile(item, out.length)
    if (!profile || seen.has(profile.id)) continue
    seen.add(profile.id)
    out.push(profile)
  }
  return out
}

export function normalizeAiConfig(raw?: Partial<AiConfig> | null): AiConfig {
  const providerRaw = typeof raw?.provider === 'string' ? raw.provider.trim() : ''
  const provider =
    providerRaw === AI_CUSTOM_PROVIDER || isKnownProvider(providerRaw)
      ? providerRaw
      : AI_CONFIG_DEFAULTS.provider
  const fallbackModel =
    provider === AI_CONFIG_DEFAULTS.provider
      ? AI_CONFIG_DEFAULTS.model
      : (modelsFor(provider)[0]?.id ?? '')
  const modelRaw = typeof raw?.model === 'string' ? raw.model.trim() : ''
  const baseUrlRaw = typeof raw?.baseUrl === 'string' ? raw.baseUrl.trim() : ''
  // 多连接（A6）：旧配置没有 profiles 时由顶层字段迁移生成 default；顶层连接字段始终是全局默认连接的镜像
  let profiles = normalizeProfiles(raw?.profiles)
  if (profiles.length === 0) {
    profiles = [
      {
        id: AI_DEFAULT_PROFILE.id,
        name: AI_DEFAULT_PROFILE.name,
        provider,
        model: modelRaw || fallbackModel,
        baseUrl: baseUrlRaw || null,
        localOllama: raw?.localOllama === true,
      },
    ]
  }
  const wantedActive = typeof raw?.activeProfileId === 'string' ? raw.activeProfileId.trim() : ''
  const active =
    profiles.find((item) => item.id === wantedActive) ?? profiles[0] ?? AI_DEFAULT_PROFILE
  const wantedFast = typeof raw?.fastProfileId === 'string' ? raw.fastProfileId.trim() : ''
  return {
    enabled: raw?.enabled === true,
    provider: active.provider,
    model: active.model,
    baseUrl: active.baseUrl ?? null,
    localOllama: active.localOllama,
    persona: normalizePersonaId(raw?.persona),
    chatForm: raw?.chatForm === 'bubble' ? 'bubble' : 'panel',
    contextBudgetTokens: (() => {
      const n =
        typeof raw?.contextBudgetTokens === 'number'
          ? raw.contextBudgetTokens
          : Number(raw?.contextBudgetTokens)
      return Number.isFinite(n) && n > 0 ? Math.min(CONTEXT_BUDGET_MAX, Math.round(n)) : 0
    })(),
    contextKeepTurns: (() => {
      const n =
        typeof raw?.contextKeepTurns === 'number'
          ? raw.contextKeepTurns
          : Number(raw?.contextKeepTurns)
      return Number.isFinite(n) && n >= 1 ? Math.min(50, Math.round(n)) : CONTEXT_KEEP_TURNS_DEFAULT
    })(),
    agent: normalizeAgentConfig(raw?.agent),
    mcpServers: normalizeMcpServers(raw?.mcpServers),
    fastModel: (() => {
      const value = typeof raw?.fastModel === 'string' ? raw.fastModel.trim().slice(0, 160) : ''
      return value || null
    })(),
    dailyTokenBudget: (() => {
      const n =
        typeof raw?.dailyTokenBudget === 'number'
          ? raw.dailyTokenBudget
          : Number(raw?.dailyTokenBudget)
      return Number.isFinite(n) && n > 0 ? Math.min(DAILY_TOKEN_BUDGET_MAX, Math.round(n)) : 0
    })(),
    budgetAction: normalizeBudgetAction(raw?.budgetAction),
    profiles,
    activeProfileId: active.id,
    fastProfileId: profiles.some((item) => item.id === wantedFast) ? wantedFast : null,
    autoMemorySummary: raw?.autoMemorySummary === true,
  }
}

/** 按 id 找连接（找不到返回 null） */
export function profileById(
  ai: Pick<AiConfig, 'profiles'>,
  id: string | null | undefined,
): AiProfile | null {
  if (!id) return null
  return ai.profiles.find((item) => item.id === id) ?? null
}

/** 全局默认连接（归一后的配置一定有） */
export function activeProfile(ai: Pick<AiConfig, 'profiles' | 'activeProfileId'>): AiProfile {
  return profileById(ai, ai.activeProfileId) ?? ai.profiles[0] ?? AI_DEFAULT_PROFILE
}

/**
 * 解析实际生效的连接 id（A6 优先级：定时任务 > 会话 > 宠物 > 全局默认）
 *
 * 未知 / 已删除的连接 id 自动跳过，逐级回落到全局默认。
 */
export function resolveProfileId(
  ai: Pick<AiConfig, 'profiles' | 'activeProfileId'>,
  overrides: { task?: string | null; session?: string | null; pet?: string | null } = {},
): string {
  for (const candidate of [overrides.task, overrides.session, overrides.pet]) {
    if (candidate && profileById(ai, candidate)) return candidate
  }
  const active = activeProfile(ai)
  return active.id
}

/** 生成「当前连接换用另一个模型」的配置副本（不修改原配置；用于快速模型 / 预算降级） */
export function withProfileModel(ai: AiConfig, modelId: string): AiConfig {
  const normalized = normalizeAiConfig(ai)
  const activeId = normalized.activeProfileId
  const profiles = normalized.profiles.map((item) =>
    item.id === activeId ? { ...item, model: modelId } : item,
  )
  return normalizeAiConfig({ ...normalized, profiles, activeProfileId: activeId })
}

/**
 * 以某个连接视角生成配置副本：顶层 provider/model/baseUrl/localOllama 换成该连接，
 * `activeProfileId` 指向它（供密钥名、离线判定、agent_call 的 profileId 使用）。
 * 未知 id 回落全局默认连接。
 */
export function applyProfile(ai: AiConfig, profileId: string | null | undefined): AiConfig {
  const normalized = normalizeAiConfig(ai)
  const chosen =
    profileId && profileById(normalized, profileId) ? profileId : normalized.activeProfileId
  const profile = profileById(normalized, chosen)
  if (!profile) return normalized
  return {
    ...normalized,
    activeProfileId: profile.id,
    provider: profile.provider,
    model: profile.model,
    baseUrl: profile.baseUrl ?? null,
    localOllama: profile.localOllama,
  }
}

/**
 * 端点校验：与 Rust `netstream::parse_url` 同一口径
 * —— 只允许 https；明文 http 只允许本机回环（本地 Ollama / 本地网关）。
 */
export function isValidBaseUrl(value: string): boolean {
  const trimmed = value.trim()
  if (!trimmed) return false
  let url: URL
  try {
    url = new URL(trimmed)
  } catch {
    return false
  }
  if (url.protocol === 'https:') return true
  if (url.protocol !== 'http:') return false
  return ['127.0.0.1', 'localhost', '::1', '[::1]'].includes(url.hostname)
}

/** 单条连接的密钥名：`ai_key_conn_<id>`（每条连接独立一份，切连接不会拿错 Key） */
export function aiProfileKeySecretName(
  profile: Pick<AiProfile, 'id' | 'localOllama'>,
): string | null {
  if (profile.localOllama) return null
  const slug =
    profile.id
      .toLowerCase()
      .replace(/[^a-z0-9_-]/g, '')
      .slice(0, 24) || 'default'
  return `ai_key_conn_${slug}`
}

/** 旧版按厂商存的密钥名（`ai_key_<provider>`），多连接迁移后作为回退读取 */
export function aiLegacyKeySecretName(provider: string): string {
  const slug =
    provider
      .toLowerCase()
      .replace(/[^a-z0-9_-]/g, '')
      .slice(0, 20) || 'custom'
  return `ai_key_${slug}`
}

/** 配置当前生效连接的密钥名（`ai_key_conn_<activeProfileId>`；本地 Ollama 返回 null） */
export function aiKeySecretName(
  ai: Pick<AiConfig, 'activeProfileId' | 'provider' | 'localOllama' | 'profiles'>,
): string | null {
  const profile = profileById(ai, ai.activeProfileId)
  if (profile) return aiProfileKeySecretName(profile)
  if (ai.localOllama) return null
  const slug =
    (ai.activeProfileId || 'default')
      .toLowerCase()
      .replace(/[^a-z0-9_-]/g, '')
      .slice(0, 24) || 'default'
  return `ai_key_conn_${slug}`
}

/**
 * 解析连接实际可用的密钥名：优先新名 `ai_key_conn_<id>`；
 * 未保存时回退旧版 `ai_key_<provider>`（升级用户不用重新填 Key）
 */
export async function resolveAiKeySecretName(
  profile: Pick<AiProfile, 'id' | 'provider' | 'localOllama'>,
): Promise<string | null> {
  const primary = aiProfileKeySecretName(profile)
  if (!primary) return null
  if (await secretHas(primary).catch(() => false)) return primary
  const legacy = aiLegacyKeySecretName(profile.provider)
  if (await secretHas(legacy).catch(() => false)) return legacy
  return primary
}

/** 某个连接是否已有可用密钥（新名或旧版厂商密钥；本地 Ollama 视为不需要） */
export async function hasProfileKey(
  profile: Pick<AiProfile, 'id' | 'provider' | 'localOllama'>,
): Promise<boolean> {
  const name = await resolveAiKeySecretName(profile)
  if (!name) return true
  return secretHas(name).catch(() => false)
}

/** 本地 Ollama / 自定义端点用的 OpenAI 兼容模型对象（pi-ai 的 custom model 写法） */
function customOpenAiModel(
  id: string,
  baseUrl: string,
  provider: 'ollama' | 'custom',
): Model<'openai-completions'> {
  return {
    id,
    name: id,
    api: 'openai-completions',
    provider,
    baseUrl,
    reasoning: false,
    input: ['text'],
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    contextWindow: 128_000,
    maxTokens: 8192,
    compat: {
      // 本地 / 第三方兼容端点通常不支持这些 OpenAI 专有字段
      supportsStore: false,
      supportsDeveloperRole: false,
      supportsReasoningEffort: false,
      supportsUsageInStreaming: false,
      maxTokensField: 'max_tokens',
    },
  }
}

export interface ResolvedAiModel {
  model: Model<Api>
  /** 给人看的显示名 */
  displayName: string
  /** 实际请求的 base URL（已去掉尾部斜杠） */
  baseUrl: string
  api: string
  /** 需要注入鉴权头时的方式；本地 Ollama 为 null */
  authStyle: 'bearer' | 'x-api-key' | null
  /** 是否必须已保存 API Key */
  needsKey: boolean
}

function trimBaseUrl(url: string): string {
  return url.trim().replace(/\/+$/, '')
}

/**
 * 把设置页的 AI 配置解析成 pi-ai 的 Model
 *
 * 配置不完整 / 端点不合法时抛中文错误，调用方直接显示在聊天窗或测试连接结果里。
 */
export function resolveAiModel(ai: AiConfig): ResolvedAiModel {
  const config = normalizeAiConfig(ai)
  const override = config.baseUrl ? trimBaseUrl(config.baseUrl) : null
  if (override && !isValidBaseUrl(override)) {
    throw new Error('端点只支持 https；明文 http 仅允许本机 127.0.0.1 / localhost')
  }

  if (config.localOllama) {
    const id = config.model.trim()
    if (!id) throw new Error('请填写本地 Ollama 的模型名（例如 qwen2.5:7b）')
    const baseUrl = override ?? OLLAMA_DEFAULT_BASE_URL
    return {
      model: customOpenAiModel(id, baseUrl, 'ollama'),
      displayName: `${id} · Ollama`,
      baseUrl,
      api: 'openai-completions',
      authStyle: null,
      needsKey: false,
    }
  }

  if (config.provider === AI_CUSTOM_PROVIDER) {
    const id = config.model.trim()
    if (!id) throw new Error('请填写自定义模型名（例如 deepseek-chat）')
    if (!override) throw new Error('自定义端点需要填写 Base URL')
    return {
      model: customOpenAiModel(id, override, 'custom'),
      displayName: id,
      baseUrl: override,
      api: 'openai-completions',
      authStyle: 'bearer',
      needsKey: true,
    }
  }

  const label = providerLabel(config.provider)
  const id = config.model.trim()
  if (!id) throw new Error(`请选择 ${label} 的模型`)
  const option = modelsFor(config.provider, override).find((m) => m.id === id)
  if (!option) throw new Error(`${label} 下找不到模型「${id}」`)

  // pi-ai 的泛型 getModel 需要字面量厂商/模型类型；这里已校验过目录，按函数签名收窄一次
  const lookup = getModel as (provider: string, modelId: string) => Model<Api> | undefined
  let model = lookup(config.provider, id)
  if (!model) {
    // 目录外、但厂商 /models 实时列表里有的模型：借该厂商第一条静态模型当模板合成
    const template = (getModels(config.provider as KnownProvider) as readonly Model<Api>[])[0]
    if (!template) throw new Error(`${label} 下找不到模型「${id}」`)
    const info = discoveredModels(config.provider, override)?.models.find((m) => m.id === id)
    model = {
      ...template,
      id,
      name: info?.name || option.name || id,
      reasoning: info?.reasoning ?? template.reasoning,
      contextWindow: info?.contextWindow ?? template.contextWindow,
      maxTokens: info?.maxTokens ?? template.maxTokens,
      // 实时发现的模型没有可信单价：费用按 0 记，不冒用模板模型的价格
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    }
  }
  if (override) model = { ...model, baseUrl: override }

  const baseUrl = trimBaseUrl(model.baseUrl)
  if (!isValidBaseUrl(baseUrl)) {
    throw new Error('厂商端点为明文 http，本应用只允许 https 或本机回环')
  }
  const authStyle = model.api === 'anthropic-messages' ? 'x-api-key' : 'bearer'
  return {
    model,
    displayName: option.name || id,
    baseUrl,
    api: model.api,
    authStyle,
    needsKey: true,
  }
}

export interface AiReadiness {
  ready: boolean
  /** 未就绪的原因（直接展示给用户） */
  reason?: string
  /** 就绪时的模型显示名 */
  displayName?: string
}

/** 聊天窗判断当前配置能不能直接发消息（不访问网络，只校验配置 + Key 是否存在） */
export function checkAiReadiness(ai: AiConfig, hasKey: boolean): AiReadiness {
  const config = normalizeAiConfig(ai)
  if (!config.enabled) {
    return { ready: false, reason: 'AI 未启用。到「设置 → AI」打开开关并完成配置后即可对话。' }
  }
  if (!config.localOllama && !hasKey) {
    return {
      ready: false,
      reason: `还没有保存 ${providerLabel(config.provider)} 的 API Key。到「设置 → AI」填写并保存密钥。`,
    }
  }
  try {
    const resolved = resolveAiModel(config)
    return { ready: true, displayName: resolved.displayName }
  } catch (err) {
    return {
      ready: false,
      reason: err instanceof Error ? err.message : String(err),
    }
  }
}
