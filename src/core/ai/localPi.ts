/**
 * `local-pi` 后端：本地 pi-ai + pi-agent-core（docs/05 §12.5）
 *
 * A2 起启用 L1 白名单工具（docs/05 §12.2）：
 *   - 工具表硬编码为 `createL1Tools()` 的 8 个工具；模型只能看到 / 调用这些工具
 *   - 只读 / 表现类（auto）自动执行；写操作（confirm）在 `beforeToolCall` 里发
 *     `approval-required` 并等待 `respondApproval(callId, allowed)`；60 秒无响应、
 *     取消或拒绝都按「不执行」返回错误结果给模型
 *   - 白名单外的工具名直接 block（不弹确认框）；工具执行按 sequential 顺序进行，
 *     一次只弹一个确认
 *   - 每轮按数据库历史重建一次 Agent（窗口重开后对话仍能续上）
 *   - API Key 始终是占位串；真正密钥由 Rust `net_stream_start(authSecret)` 从 DPAPI 读出注入
 *   - 流式文本通过 `net:stream` → fetch 桥 → pi-ai SDK 解析 → Agent 事件转成 `PetAgentEvent`
 *   - 每次工具调用写一条审计日志（工具名 / 脱敏摘要 / 决策 / 耗时）
 */

import { Agent, type AgentMessage } from '@mariozechner/pi-agent-core'
import {
  streamSimple,
  type AssistantMessage,
  type Model,
  type Api,
  type TextContent,
} from '@mariozechner/pi-ai'

import {
  agentCall,
  agentCancel,
  agentExtensionTools,
  agentMcpTools,
  agentSkillGet,
  agentSkills,
  agentWidgetCatalog,
  aiAudit,
  aiBudgetCheck,
  aiRecordUsage,
  chatCompactionGet,
  chatCompactionSave,
  memoryPrompt,
  type AgentExtensionTool,
  type AgentMcpTool,
  type AgentSkillSummary,
  type AiConfig,
  type BudgetStatus,
  type WidgetAiActionBrief,
  type WidgetAiInstance,
} from '../api'
import { installAiFetchBridge } from './bridge'
import {
  applyProfile,
  estimateCostMicros,
  isFullyOffline,
  normalizeAiConfig,
  OFFLINE_BLOCKED_TOOLS,
  profileById,
  resolveAiKeySecretName,
  resolveAiModel,
  withProfileModel,
  type ResolvedAiModel,
} from './catalog'
import { prepareContext, splitHistory, summarizeHistory } from './context'
import { buildAgentSystemPrompt, buildSystemPrompt } from './persona'
import { tauriNetStreamTransport } from './tauriTransport'
import {
  AGENT_TOOL_META,
  agentAuditDigest,
  agentToolTier,
  createAgentTools,
  createExtensionAgentTools,
  createLoadSkillTool,
  isAgentToolName,
  LOAD_SKILL_TOOL_NAME,
  type AgentToolDeps,
  type AgentToolTier,
} from './agentTools'
import { auditArgsDigest, createL1Tools, l1ToolTier, type L1ToolDeps } from './tools'
import {
  APPROVAL_TIMEOUT_SEC,
  type PetAgentBackend,
  type PetAgentEvent,
  type PetAgentHistoryMessage,
  type PetAgentStreamInput,
  type PetAgentTestResult,
} from './types'

/** 占位 Key：只用于让 pi-ai 不报「缺少 Key」；发请求时会被 fetch 桥剥掉 */
const PLACEHOLDER_KEY = 'desktop-pet-rust-managed'
/** 流式空闲超时（秒）：覆盖模型长时间思考，与 netstream 默认一致 */
const STREAM_IDLE_TIMEOUT_SEC = 180
/** 测试连接超时（毫秒） */
const TEST_TIMEOUT_MS = 30_000

/** 审计决策（与 Rust `ai_audit` 的白名单一致） */
export type L1AuditDecision = 'auto' | 'approved' | 'denied' | 'timeout' | 'aborted' | 'blocked'

export interface L1AuditEntry {
  tool: string
  decision: L1AuditDecision
  ok: boolean
  durationMs: number
  /** 脱敏参数摘要（不含对话全文 / 完整路径） */
  detail: string
}

export interface LocalPiOptions {
  /** 覆盖工具依赖（测试用）；默认直接调 Tauri 命令 */
  toolDeps?: Partial<L1ToolDeps>
  /** 覆盖 Agent 工具依赖（测试用）；默认转发到 Rust `agent_call` */
  agentDeps?: Partial<AgentToolDeps>
  /** 覆盖取消 Agent 调用的动作（测试用）；默认调 Rust `agent_cancel` */
  agentCancel?: () => Promise<void>
  /** 强制运行模式（测试用）；默认按 `ai.agent.enabled` 决定 chat / agent */
  mode?: 'chat' | 'agent'
  /** 审批等待上限（毫秒，默认 60 秒；测试可调小） */
  approvalTimeoutMs?: number
  /** 审计出口（测试用）；默认写 Rust 日志（`ai_audit`，release 也落盘） */
  audit?: (entry: L1AuditEntry) => void
  /** A4：覆盖扩展 AI 工具列表（测试用）；默认调 Rust `agent_extension_tools` */
  extensionTools?: () => Promise<AgentExtensionTool[]>
  /** A4：覆盖技能目录（测试用）；默认调 Rust `agent_skills` */
  skills?: () => Promise<AgentSkillSummary[]>
  /** A4：覆盖技能全文读取（测试用）；默认调 Rust `agent_skill_get` */
  loadSkill?: (name: string) => Promise<{
    name: string
    title?: string
    description?: string
    content: string
  }>
  /** A4：覆盖 MCP 工具列表（测试用）；默认调 Rust `agent_mcp_tools` */
  mcpTools?: () => Promise<AgentMcpTool[]>
  /** A5：覆盖记忆检索（测试用）；默认调 Rust `memory_prompt`，返回要注入的系统提示段落 */
  memoryPrompt?: (query: string, sessionId: string) => Promise<string>
  /** A5：覆盖预算检查（测试用）；默认调 Rust `ai_budget_check` */
  budgetCheck?: () => Promise<BudgetStatus>
  /** A5：覆盖用量记录（测试用）；默认调 Rust `ai_record_usage` */
  recordUsage?: (entry: {
    model: string
    inputTokens: number
    outputTokens: number
    costMicros: number
  }) => Promise<void>
  /** A5：本次请求改用指定模型（定时任务用快速模型 / 预算降级） */
  modelOverride?: string
  /** A5：定时任务无人值守模式：只用内置只读工具，不加载扩展 / MCP 工具，不弹审批 */
  taskMode?: boolean
  /** 小工具能力目录（测试用）；默认调 Rust `agent_widget_catalog` */
  widgetCatalog?: () => Promise<WidgetAiInstance[]>
}

function emptyUsage(): AssistantMessage['usage'] {
  return {
    input: 0,
    output: 0,
    cacheRead: 0,
    cacheWrite: 0,
    totalTokens: 0,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
  }
}

function historyToMessages(
  history: PetAgentHistoryMessage[] | undefined,
  model: Model<Api>,
): AgentMessage[] {
  const out: AgentMessage[] = []
  for (const item of history ?? []) {
    const content = item.content
    if (!content.trim()) continue
    if (item.role === 'assistant') {
      out.push({
        role: 'assistant',
        content: [{ type: 'text', text: content }],
        api: model.api,
        provider: model.provider,
        model: model.id,
        usage: emptyUsage(),
        stopReason: 'stop',
        timestamp: Date.now(),
      })
    } else {
      out.push({ role: 'user', content, timestamp: Date.now() })
    }
  }
  return out
}

function errorText(err: unknown): string {
  if (err instanceof Error && err.message) return err.message
  if (typeof err === 'string' && err.trim()) return err
  return '请求失败'
}

function bridgeRouteFor(resolved: ResolvedAiModel, secret: string | null) {
  return {
    baseUrl: resolved.baseUrl,
    auth:
      resolved.needsKey && secret && resolved.authStyle
        ? { secret, style: resolved.authStyle }
        : null,
    transport: tauriNetStreamTransport,
    idleTimeoutSec: STREAM_IDLE_TIMEOUT_SEC,
  } as const
}

/** 连接当前实际可用的密钥名（新名 `ai_key_conn_<id>` 优先，回退旧版 `ai_key_<provider>`） */
async function secretForConfig(
  config: AiConfig,
  resolved: ResolvedAiModel,
): Promise<string | null> {
  if (!resolved.needsKey) return null
  return resolveAiKeySecretName({
    id: config.activeProfileId,
    provider: config.provider,
    localOllama: config.localOllama,
  })
}

function defaultAudit(entry: L1AuditEntry): void {
  void aiAudit(entry).catch(() => {})
}

/**
 * 本地 pi 后端
 *
 * 每次 `stream()` 独立创建 Agent；`dispose()` 取消进行中的请求并等待收尾。
 */
export function createLocalPiBackend(ai: AiConfig, options: LocalPiOptions = {}): PetAgentBackend {
  let abortActive: (() => void) | null = null
  /** 等待用户决定的审批：callId → 决议回调（允许 / 拒绝） */
  const pendingApprovals = new Map<string, (allowed: boolean) => void>()

  return {
    kind: 'local-pi',
    stream(input) {
      const config = normalizeAiConfig(ai)
      if (!config.enabled) {
        return (async function* (): AsyncGenerator<PetAgentEvent> {
          yield { type: 'error', message: 'AI 未启用。到「设置 → AI」打开开关后再试。' }
          yield { type: 'done' }
        })()
      }
      return runLocalPiStream(config, input, options, pendingApprovals, (abort) => {
        abortActive = abort
        return () => {
          if (abortActive === abort) abortActive = null
        }
      })
    },
    respondApproval(callId, allowed) {
      const resolve = pendingApprovals.get(callId)
      if (!resolve) return
      pendingApprovals.delete(callId)
      resolve(allowed)
    },
    async dispose() {
      abortActive?.()
      abortActive = null
      // 还在等确认的调用一并按拒绝收尾，避免留下悬挂 Promise
      for (const resolve of [...pendingApprovals.values()]) resolve(false)
      pendingApprovals.clear()
    },
  }
}

async function* runLocalPiStream(
  config: AiConfig,
  input: PetAgentStreamInput,
  options: LocalPiOptions,
  pendingApprovals: Map<string, (allowed: boolean) => void>,
  trackAbort: (abort: () => void) => () => void,
): AsyncGenerator<PetAgentEvent> {
  const taskMode = options.taskMode === true

  // A5：预算检查（超预算按配置：warn 仅提示 / downgrade 且配了快速模型则降级 / stop 直接拒绝）
  let budget: BudgetStatus | null = null
  if (!options.modelOverride) {
    try {
      budget = await (options.budgetCheck ?? aiBudgetCheck)()
    } catch {
      budget = null
    }
  }
  // A6：本次请求实际使用的连接（预算降级可切到轻量连接）
  let runConfig = config
  let modelId = options.modelOverride?.trim() || config.model
  let budgetNote = ''
  if (budget?.exceeded) {
    if (budget.action === 'stop') {
      yield {
        type: 'error',
        message:
          '今日 token 预算已用尽（预算动作：停止）。可到「设置 → AI → 用量与预算」调整预算，或明天再试。',
      }
      yield { type: 'done' }
      return
    }
    if (budget.action === 'downgrade') {
      const fastProfileId = config.fastProfileId
      if (fastProfileId && profileById(config, fastProfileId)) {
        const fastAi = applyProfile(config, fastProfileId)
        const fastId = config.fastModel?.trim() || fastAi.model
        runConfig = fastAi
        if (fastId !== modelId || fastAi.activeProfileId !== config.activeProfileId) {
          modelId = fastId
          budgetNote = '已超出今日预算，本次降级为轻量连接'
        }
      } else if (config.fastModel && config.fastModel !== modelId) {
        modelId = config.fastModel
        budgetNote = '已超出今日预算，本次降级为快速模型'
      } else if (!config.fastModel) {
        budgetNote = '已超出今日预算，但未配置快速模型'
      }
    }
  }
  // A6：离线判定跟随本次实际使用的连接
  const offline = isFullyOffline(runConfig)
  let resolved: ResolvedAiModel
  try {
    resolved = resolveAiModel(
      modelId === runConfig.model ? runConfig : withProfileModel(runConfig, modelId),
    )
  } catch (err) {
    yield { type: 'error', message: errorText(err) }
    yield { type: 'done' }
    return
  }

  // 每轮临时注册 fetch 路由：结束时立刻卸载，避免拦住其它请求
  const secretName = await secretForConfig(runConfig, resolved)
  const uninstall = installAiFetchBridge(bridgeRouteFor(resolved, secretName))
  let userAborted = input.signal?.aborted ?? false
  let finished = false
  let wake: (() => void) | null = null
  const queue: PetAgentEvent[] = []
  let lastUsage: { inputTokens: number; outputTokens: number } | undefined
  let totalInput = 0
  let totalOutput = 0

  const approvalTimeoutMs = options.approvalTimeoutMs ?? APPROVAL_TIMEOUT_SEC * 1000
  const approvalTimeoutSec = Math.max(1, Math.round(approvalTimeoutMs / 1000))
  /** A3：Agent 模式（聊天窗顶部切到「Agent」后 ai.agent.enabled 为 true）；A5 定时任务恒为 Agent 工具循环 */
  const agentMode =
    taskMode || (options.mode ?? (config.agent.enabled ? 'agent' : 'chat')) === 'agent'
  const agentConfig = config.agent
  const maxSteps = agentConfig.maxSteps
  let toolCallCount = 0
  // A6：agent_call 带上本次实际生效的连接 id，Rust 侧按该连接判定是否完全离线
  const agentDeps: AgentToolDeps = {
    agentCall: (sessionId, name, args) =>
      agentCall(sessionId, name, args, runConfig.activeProfileId),
    ...options.agentDeps,
  }
  const cancelAgent = options.agentCancel ?? agentCancel
  // Agent 模式的审计由 Rust `agent_call` 落库，这里默认不再重复写 ai_audit
  const audit = options.audit ?? (agentMode ? () => {} : defaultAudit)
  /** 工具调用决策（toolCallId → 决策），供 tool_execution_end 写审计 */
  const decisions = new Map<string, L1AuditDecision>()
  /** 工具开始时间与参数摘要（toolCallId → ...） */
  const started = new Map<string, { at: number; digest: string }>()

  const push = (event: PetAgentEvent): void => {
    queue.push(event)
    wake?.()
    wake = null
  }
  const finish = (): void => {
    finished = true
    wake?.()
    wake = null
  }

  /** 等待用户确认（写操作）；超时 / 取消 / 拒绝都会 resolve 成对应结果 */
  const requestApproval = (
    callId: string,
    name: string,
    args: unknown,
    signal?: AbortSignal,
  ): Promise<'allowed' | 'denied' | 'timeout' | 'aborted'> =>
    new Promise((resolve) => {
      if (signal?.aborted) {
        resolve('aborted')
        return
      }
      let settled = false
      let timer: ReturnType<typeof setTimeout> | null = null
      const settle = (outcome: 'allowed' | 'denied' | 'timeout' | 'aborted'): void => {
        if (settled) return
        settled = true
        if (timer !== null) clearTimeout(timer)
        signal?.removeEventListener('abort', onAbort)
        pendingApprovals.delete(callId)
        resolve(outcome)
      }
      const onAbort = (): void => settle('aborted')
      timer = setTimeout(() => settle('timeout'), approvalTimeoutMs)
      signal?.addEventListener('abort', onAbort, { once: true })
      pendingApprovals.set(callId, (allowed) => settle(allowed ? 'allowed' : 'denied'))
      push({ type: 'approval-required', callId, name, args, timeoutSec: approvalTimeoutSec })
    })

  const model = resolved.model
  // A4：扩展贡献的 AI 工具（声明式 HTTP 工具）与技能目录（渐进披露，只给名称与描述）
  // A5：完全离线模式不加载扩展 HTTP 工具与 MCP 工具；定时任务无人值守模式同样不加载
  const allowNetworkTools = !offline && !taskMode
  let extTools: AgentExtensionTool[] = []
  let skillList: AgentSkillSummary[] = []
  let mcpList: AgentMcpTool[] = []
  let widgetList: WidgetAiInstance[] = []
  if (agentMode) {
    const loadExt = options.extensionTools ?? agentExtensionTools
    const loadSkills = options.skills ?? agentSkills
    const loadMcp = options.mcpTools ?? agentMcpTools
    const loadWidgets = options.widgetCatalog ?? agentWidgetCatalog
    try {
      const [loadedTools, loadedSkills, loadedMcp, loadedWidgets] = await Promise.all([
        allowNetworkTools ? loadExt().catch(() => []) : Promise.resolve([] as AgentExtensionTool[]),
        loadSkills().catch(() => []),
        allowNetworkTools ? loadMcp().catch(() => []) : Promise.resolve([] as AgentMcpTool[]),
        // 小工具能力目录是本地契约（不依赖联网），离线与定时任务模式同样加载
        loadWidgets().catch(() => []),
      ])
      extTools = Array.isArray(loadedTools) ? loadedTools : []
      skillList = Array.isArray(loadedSkills) ? loadedSkills : []
      widgetList = Array.isArray(loadedWidgets) ? loadedWidgets : []
      // MCP 工具与扩展工具走同一条执行链（前端只转发，审批与调用在 Rust）：统一映射为扩展工具形状
      mcpList = Array.isArray(loadedMcp) ? loadedMcp : []
      extTools = [
        ...extTools,
        ...mcpList.map((tool): AgentExtensionTool => ({
          name: tool.exposedName,
          label: tool.originalName,
          description: `${tool.description}（MCP 服务「${tool.serverName}」）`,
          tier: 'write',
          parameters: tool.inputSchema,
          extensionId: `mcp:${tool.serverId}`,
          extensionName: tool.serverName,
        })),
      ]
    } catch {
      extTools = []
      skillList = []
      widgetList = []
    }
  }
  const extToolTiers = new Map(extTools.map((tool) => [tool.name, tool.tier]))
  const skillToolEnabled = agentMode && skillList.length > 0
  const offlineBlocked = (toolName: string): boolean =>
    offline && OFFLINE_BLOCKED_TOOLS.includes(toolName)
  const allowTool = (toolName: string): boolean => {
    if (offlineBlocked(toolName)) return false
    if (isAgentToolName(toolName)) return true
    if (skillToolEnabled && toolName === LOAD_SKILL_TOOL_NAME) return true
    return !taskMode && extToolTiers.has(toolName)
  }
  const toolTierForUi = (toolName: string): AgentToolTier => {
    if (isAgentToolName(toolName)) return AGENT_TOOL_META[toolName].tier
    if (toolName === LOAD_SKILL_TOOL_NAME) return 'auto'
    return extToolTiers.get(toolName) === 'write' ? 'confirm' : 'auto'
  }
  let baseSystemPrompt = agentMode
    ? buildAgentSystemPrompt(input.persona, {
        permissionMode: agentConfig.permissionMode,
        maxSteps,
        memoryEnabled: agentConfig.memoryEnabled,
        allowedHosts: agentConfig.allowedHosts,
        allowAllHosts: agentConfig.allowAllHosts,
        blockedHosts: agentConfig.blockedHosts,
        workingDir: agentConfig.workingDir,
      })
    : buildSystemPrompt(input.persona)
  if (agentMode) {
    const extras: string[] = []
    if (extTools.length > 0) {
      const lines = extTools
        .slice(0, 30)
        .map(
          (tool) =>
            `- \`${tool.name}\`：${tool.description}${
              tool.extensionName && !tool.extensionId?.startsWith('mcp:')
                ? `（来自扩展「${tool.extensionName}」）`
                : ''
            }`,
        )
      extras.push(
        `## 扩展工具\n以下工具由已启用的扩展提供（调用同样会按权限确认）：\n${lines.join('\n')}`,
      )
    }
    if (skillToolEnabled) {
      const lines = skillList
        .slice(0, 30)
        .map((skill) => `- \`${skill.name}\`：${skill.description}`)
      extras.push(
        `## 可用技能（渐进披露）\n技能正文不会一次性加载：判断与当前任务相关时，先调用 \`${LOAD_SKILL_TOOL_NAME}\`（参数 name）读取完整说明，再按说明执行；不相关的技能不要加载。用户让你把一套做法记下来时，可以用 write_file 写入 ../skills/<技能名>/SKILL.md 给自己新增宠物专属技能（front matter 写 name / title / description，后面是正文）。\n${lines.join('\n')}`,
      )
    }
    if (widgetList.length > 0) {
      const tierLabel = (action: WidgetAiActionBrief): string => {
        if (action.dangerous) return '写·危险'
        if (action.tier === 'read') return '读'
        if (action.tier === 'external') return '联网'
        return '写'
      }
      const lines = widgetList.slice(0, 20).map((inst) => {
        const acts =
          inst.actions.length > 0
            ? inst.actions
                .slice(0, 12)
                .map((action) => `${action.name}(${tierLabel(action)})`)
                .join(' / ')
            : '无动作（仅可读取状态）'
        const external = inst.stateExternal ? '，读取状态需联网' : ''
        const context =
          typeof inst.context === 'string' && inst.context.trim()
            ? `；当前状态：${inst.context.trim()}`
            : ''
        return `- [${inst.widget}] 「${inst.title}」（实例 ${inst.instanceId}${external}）：${acts}${context}`
      })
      extras.push(
        `## 小工具（能力目录）\n桌面上这些小组件已向 AI 开放能力：读取状态用 \`widget_read\`，执行动作用 \`widget_call\`（不确定参数时先调 \`widget_describe\`）；调用同样按权限确认，未列出的小工具不可操作。\n${lines.join('\n')}`,
      )
    }
    if (extras.length > 0) baseSystemPrompt = `${baseSystemPrompt}\n\n${extras.join('\n\n')}`
  }
  // A5：完全离线模式说明（联网工具已禁用）
  if (offline) {
    baseSystemPrompt +=
      '\n\n## 完全离线模式\n当前使用本地模型，不能访问外网：`http_fetch`、`render_page`、扩展联网工具与 MCP 工具已禁用，联网类小工具（如天气）的状态读取也被禁用，不要尝试调用。'
  }
  // A5：定时任务无人值守说明
  if (taskMode) {
    baseSystemPrompt +=
      '\n\n## 定时任务（无人值守）\n你在无人值守状态下执行这个任务：不要调用说话 / 表演 / 动作类工具，也不要做写操作或联网操作（会被直接拒绝）。只用只读工具收集信息，完成后用 1–4 句简短结论汇报结果。'
  }
  if (budgetNote) {
    baseSystemPrompt += `\n\n（计费提示：${budgetNote}）`
  }
  // A5：长期记忆检索注入（memoryEnabled 时每轮按当前消息检索 top-K 拼进系统提示）
  if (config.agent.memoryEnabled) {
    try {
      const section = await (options.memoryPrompt ?? memoryPrompt)(input.text, input.sessionId)
      if (typeof section === 'string' && section.trim()) {
        baseSystemPrompt = `${baseSystemPrompt}\n\n${section.trim()}`
      }
    } catch {
      // 记忆检索失败不阻塞对话
    }
  }
  const loadSkill = options.loadSkill ?? ((name: string) => agentSkillGet(name))
  const tools = agentMode
    ? [
        ...createAgentTools(input.sessionId, agentDeps),
        ...createExtensionAgentTools(extTools, input.sessionId, agentDeps),
        ...(skillToolEnabled ? [createLoadSkillTool({ loadSkill })] : []),
      ]
    : createL1Tools(options.toolDeps ?? {})

  // 上下文预算与压缩：超过预算 75% 时把较早轮次压成摘要（落库到 chat_compactions），保留最近 keepTurns 轮
  let systemPrompt = baseSystemPrompt
  let historyForAgent = input.history
  let contextInfo: { usedTokens: number; budgetTokens: number; compacted: boolean } | null = null
  try {
    const cachedRaw = await chatCompactionGet(input.sessionId).catch(() => null)
    const cached =
      cachedRaw && cachedRaw.covered > 0
        ? { summary: cachedRaw.summary, covered: cachedRaw.covered }
        : null
    const prepared = await prepareContext({
      model,
      systemPrompt: baseSystemPrompt,
      tools,
      history: input.history ?? [],
      inputText: input.text,
      budgetTokens: config.contextBudgetTokens,
      keepTurns: config.contextKeepTurns,
      cachedSummary: cached,
      signal: input.signal,
      onCompaction: async (summary, covered) => {
        await chatCompactionSave(input.sessionId, summary, covered).catch(() => {})
      },
    })
    systemPrompt = prepared.systemPrompt
    historyForAgent = prepared.history
    contextInfo = {
      usedTokens: prepared.usedTokens,
      budgetTokens: prepared.budgetTokens,
      compacted: prepared.compacted,
    }
  } catch {
    // 上下文准备失败不阻塞对话：退回原始历史与提示词
  }
  if (contextInfo) push({ type: 'context', ...contextInfo })

  const agent = new Agent({
    initialState: {
      // 每轮按当前人格现拼（人格切换后下一轮立即生效）
      systemPrompt,
      model,
      thinkingLevel: 'off',
      // 聊天模式：L1 白名单工具表；Agent 模式：完整的 21 个内置工具（执行委托给 Rust）
      tools,
      messages: historyToMessages(historyForAgent, model),
    },
    // 一次只执行 / 确认一个工具调用，确认卡片顺序稳定
    toolExecution: 'sequential',
    // 审批关卡：白名单外的调用直接拒绝；聊天模式 confirm 层等用户点「允许一次」；
    // Agent 模式的权限裁决 / 审批窗 / 执行全部在 Rust `agent_call` 内完成（这里只做白名单与步数兜底）
    beforeToolCall: async ({ toolCall, args }, signal) => {
      if (agentMode) {
        if (offlineBlocked(toolCall.name)) {
          decisions.set(toolCall.id, 'blocked')
          return {
            block: true,
            reason: '当前为完全离线模式（本地模型），不能访问外网，已拒绝执行。',
          }
        }
        if (!allowTool(toolCall.name)) {
          decisions.set(toolCall.id, 'blocked')
          return {
            block: true,
            reason: `工具 ${toolCall.name} 不在 Agent 工具白名单里，已拒绝执行。`,
          }
        }
        if (toolCallCount >= maxSteps) {
          decisions.set(toolCall.id, 'blocked')
          return {
            block: true,
            reason: `已达到本轮工具调用上限（${maxSteps} 步），未执行。请先汇报目前进展，或让用户继续下一轮。`,
          }
        }
        toolCallCount += 1
        decisions.set(toolCall.id, toolTierForUi(toolCall.name) === 'confirm' ? 'approved' : 'auto')
        return undefined
      }
      const tier = l1ToolTier(toolCall.name)
      if (!tier) {
        decisions.set(toolCall.id, 'blocked')
        return { block: true, reason: `工具 ${toolCall.name} 不在允许的工具列表里，已拒绝执行。` }
      }
      if (tier === 'auto') {
        decisions.set(toolCall.id, 'auto')
        return undefined
      }
      const outcome = await requestApproval(toolCall.id, toolCall.name, args, signal)
      if (outcome === 'allowed') {
        decisions.set(toolCall.id, 'approved')
        return undefined
      }
      decisions.set(toolCall.id, outcome)
      const reason =
        outcome === 'denied'
          ? '用户拒绝了这个操作，未执行。'
          : outcome === 'timeout'
            ? `等待用户确认超时（${approvalTimeoutSec} 秒），操作未执行。`
            : '操作已取消，未执行。'
      return { block: true, reason }
    },
    // 占位 Key：真 Key 由 Rust 注入鉴权头
    getApiKey: () => PLACEHOLDER_KEY,
    // 不自动重试：失败由界面显式给「重试」，避免悄悄重复计费
    streamFn: (m, context, streamOptions) =>
      streamSimple(m, context, { ...streamOptions, maxRetries: 0, timeoutMs: 60_000 }),
  })

  const unsubscribe = agent.subscribe((event) => {
    if (event.type === 'message_update') {
      const inner = event.assistantMessageEvent
      if (inner.type === 'text_delta' && inner.delta) {
        push({ type: 'text-delta', delta: inner.delta })
      }
      return
    }
    if (event.type === 'message_end' && event.message.role === 'assistant') {
      const message = event.message as AssistantMessage
      // A5：多步 Agent 循环里每一步都会产生 usage，累加成本轮总量
      totalInput += message.usage.input ?? 0
      totalOutput += message.usage.output ?? 0
      lastUsage = { inputTokens: totalInput, outputTokens: totalOutput }
      if (message.stopReason === 'error') {
        push({ type: 'error', message: message.errorMessage || '模型返回了错误' })
      }
      return
    }
    if (event.type === 'tool_execution_start') {
      started.set(event.toolCallId, {
        at: Date.now(),
        digest: agentMode
          ? agentAuditDigest(event.toolName, event.args) ||
            (event.toolName === LOAD_SKILL_TOOL_NAME
              ? `name=${String((event.args as { name?: unknown } | null)?.name ?? '')}`
              : JSON.stringify(event.args ?? {}).slice(0, 80))
          : auditArgsDigest(event.toolName, event.args),
      })
      push({
        type: 'tool-call',
        callId: event.toolCallId,
        name: event.toolName,
        args: event.args,
        tier: agentMode
          ? (agentToolTier(event.toolName) ?? toolTierForUi(event.toolName))
          : (l1ToolTier(event.toolName) ?? 'confirm'),
      })
      return
    }
    if (event.type === 'tool_execution_end') {
      const result = event.result as { content?: TextContent[] } | undefined
      const text =
        result?.content
          ?.map((block) => block.text)
          .join(' ')
          .trim() ?? ''
      push({
        type: 'tool-result',
        callId: event.toolCallId,
        ok: !event.isError,
        summary: text.slice(0, 200),
      })
      // 审计：一条调用一条记录（工具名、脱敏摘要、决策、耗时、成功与否）
      const info = started.get(event.toolCallId)
      started.delete(event.toolCallId)
      const decision = decisions.get(event.toolCallId) ?? (event.isError ? 'blocked' : 'auto')
      decisions.delete(event.toolCallId)
      audit({
        tool: event.toolName,
        decision,
        ok: !event.isError,
        durationMs: info ? Math.max(0, Date.now() - info.at) : 0,
        detail: info?.digest ?? '',
      })
      return
    }
    if (event.type === 'agent_end') finish()
  })

  const abort = (): void => {
    userAborted = true
    // Agent 模式：可能正挂在 Rust 审批窗上，顺手让后端把挂起的确认按拒绝收尾
    if (agentMode) void cancelAgent().catch(() => {})
    agent.abort()
  }
  const untrack = trackAbort(abort)
  const onAbort = (): void => abort()
  input.signal?.addEventListener('abort', onAbort, { once: true })
  if (input.signal?.aborted) abort()

  const run = agent
    .prompt(input.text)
    .catch((err: unknown) => {
      if (!userAborted) push({ type: 'error', message: errorText(err) })
    })
    .finally(() => finish())

  try {
    while (true) {
      const next = queue.shift()
      if (next) {
        // 一旦确定已停止，不再把底层接着产生的 delta 发给界面
        if (userAborted && next.type === 'text-delta') continue
        yield next
        continue
      }
      if (finished) break
      await new Promise<void>((resolve) => {
        wake = resolve
      })
    }
    const finalUsage = userAborted ? undefined : lastUsage
    // A5：用量落库（费用按模型目录单价换算为美元微元；记录失败不影响对话）
    if (finalUsage && (finalUsage.inputTokens > 0 || finalUsage.outputTokens > 0)) {
      const costMicros = estimateCostMicros(
        resolved.model,
        finalUsage.inputTokens,
        finalUsage.outputTokens,
      )
      const record =
        options.recordUsage ??
        ((entry: {
          model: string
          inputTokens: number
          outputTokens: number
          costMicros: number
        }) => aiRecordUsage(entry.model, entry.inputTokens, entry.outputTokens, entry.costMicros))
      await Promise.resolve(
        record({
          model: resolved.model.id,
          inputTokens: finalUsage.inputTokens,
          outputTokens: finalUsage.outputTokens,
          costMicros,
        }),
      ).catch(() => {})
    }
    yield { type: 'done', usage: finalUsage }
  } finally {
    input.signal?.removeEventListener('abort', onAbort)
    unsubscribe()
    untrack()
    // prompt 可能还差一拍收尾；cancelled 时 abort 已让它尽快结束
    await run.catch(() => undefined)
    uninstall()
  }
}

/**
 * 测试连接：用最小请求（maxTokens 16）走完整链路，验证 Key / 端点 / 流式通道
 *
 * 不检查 `enabled`（用户往往先测试再打开开关）；不落库、不显示在聊天里。
 */
export async function testLocalAi(ai: AiConfig, signal?: AbortSignal): Promise<PetAgentTestResult> {
  const config = normalizeAiConfig(ai)
  const resolved = resolveAiModel(config)
  const secretName = await secretForConfig(config, resolved)
  const uninstall = installAiFetchBridge(bridgeRouteFor(resolved, secretName))

  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), TEST_TIMEOUT_MS)
  const forwardAbort = (): void => controller.abort()
  if (signal?.aborted) controller.abort()
  signal?.addEventListener('abort', forwardAbort, { once: true })

  const startedAt = Date.now()
  try {
    const stream = streamSimple(
      resolved.model,
      {
        systemPrompt: '这是一次连接测试。只回复 OK，不要输出其它内容。',
        messages: [{ role: 'user', content: 'ping', timestamp: Date.now() }],
      },
      {
        apiKey: PLACEHOLDER_KEY,
        maxRetries: 0,
        maxTokens: 16,
        timeoutMs: TEST_TIMEOUT_MS,
        signal: controller.signal,
      },
    )
    let text = ''
    let failure: string | null = null
    for await (const event of stream) {
      if (event.type === 'text_delta') text += event.delta
      if (event.type === 'error') failure = event.error.errorMessage || '连接失败'
    }
    if (failure) {
      throw new Error(controller.signal.aborted && !signal?.aborted ? '连接超时（30 秒）' : failure)
    }
    return {
      ok: true,
      model: resolved.displayName,
      text: text.trim(),
      latencyMs: Date.now() - startedAt,
    }
  } finally {
    clearTimeout(timer)
    signal?.removeEventListener('abort', forwardAbort)
    uninstall()
  }
}

/**
 * 手动压缩当前会话上下文：把最近 `keepTurns` 轮之前的历史合并成摘要并落库
 *
 * 返回 null 表示没有可压缩的较早历史；失败时抛中文错误。
 */
export async function compactChatNow(
  ai: AiConfig,
  sessionId: string,
  history: PetAgentHistoryMessage[],
  signal?: AbortSignal,
): Promise<{ summary: string; covered: number } | null> {
  const config = normalizeAiConfig(ai)
  const resolved = resolveAiModel(config)
  const secretName = await secretForConfig(config, resolved)
  const uninstall = installAiFetchBridge(bridgeRouteFor(resolved, secretName))
  try {
    const cachedRaw = await chatCompactionGet(sessionId).catch(() => null)
    const cacheUsable =
      cachedRaw !== null && cachedRaw.covered > 0 && cachedRaw.covered <= history.length
    const previous = cacheUsable ? cachedRaw.summary : null
    const coveredBefore = cacheUsable ? cachedRaw.covered : 0
    const { older } = splitHistory(history.slice(coveredBefore), config.contextKeepTurns)
    if (older.length === 0) return null
    const summary = await summarizeHistory(resolved.model, previous, older, signal)
    const covered = coveredBefore + older.length
    await chatCompactionSave(sessionId, summary, covered).catch(() => {})
    return { summary, covered }
  } finally {
    uninstall()
  }
}
