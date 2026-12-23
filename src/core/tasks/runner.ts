/**
 * 定时任务运行器（A5，docs/05 §20）
 *
 * 流程：调度线程广播 `task:trigger`（payload = 任务定义）→ 本模块用本地 pi 后端
 * 以「无人值守 Agent」方式静默执行：
 *   - 连接（A6）：任务指定连接 > 当前宠物绑定连接 > 全局默认连接（`resolveProfileId`）
 *   - 模型分级：定时任务默认用轻量连接（`fastProfileId`）或 `ai.fastModel || 当前连接模型`
 *   - 预算：执行前查 `ai_budget_check`；预算动作 `stop` 时直接跳过并汇报
 *   - 工具：仅内置只读工具（Rust 对 `task-` 会话不弹审批窗、写/联网/扩展/MCP 一律拒绝）
 *   - 完成后调 `task_report`：非静默任务弹宠物气泡（人格口吻 = 模型回复原文），
 *     静默任务只更新托盘提示
 *
 * 运行器在常驻的宠物窗口里懒加载（见 `TaskRunnerHost`），首屏不加载 pi 运行时。
 */

import {
  aiBudgetCheck,
  getConfig,
  personaGet,
  petAiProfileGet,
  petPersonaGet,
  taskReport,
  type AiConfig,
  type AppConfig,
  type BudgetStatus,
  type PersonaDoc,
  type TaskReportResult,
  type TaskRunStatus,
  type TaskTriggerPayload,
} from '@/core/api'
import {
  applyProfile,
  createLocalPiBackend,
  normalizeAiConfig,
  profileById,
  resolveProfileId,
  type LocalPiOptions,
  type PetAgentBackend,
} from '@/core/ai'

/** 单个任务的最长执行时间（毫秒） */
export const TASK_TIMEOUT_MS = 90_000

export interface TaskRunnerDeps {
  /** 读取配置（测试注入） */
  loadConfig?: () => Promise<AppConfig>
  /** 读取当前宠物人格（测试注入） */
  loadPersona?: (ai: AiConfig) => Promise<PersonaDoc | null>
  /** 读取当前宠物绑定的连接 id（测试注入；默认调 Rust `pet_ai_profile_get`） */
  loadPetProfile?: () => Promise<string | null>
  /** 预算检查（测试注入） */
  budgetCheck?: () => Promise<BudgetStatus>
  /** 构造 Agent 后端（测试注入，便于观察选项） */
  createBackend?: (ai: AiConfig, options: LocalPiOptions) => PetAgentBackend
  /** 透传给后端的额外选项（测试注入 memoryPrompt / recordUsage 等） */
  backendOptions?: Partial<LocalPiOptions>
  /** 回执上报（测试注入） */
  report?: (taskId: string, status: TaskRunStatus, summary: string) => Promise<TaskReportResult>
  /** 超时（测试可调小） */
  timeoutMs?: number
}

async function defaultLoadPersona(ai: AiConfig): Promise<PersonaDoc | null> {
  try {
    const detail = await petPersonaGet()
    return detail.persona
  } catch {
    try {
      const detail = await personaGet(ai.persona).catch(() => personaGet('default'))
      return detail.persona
    } catch {
      return null
    }
  }
}

/**
 * 执行一次定时任务并上报结果
 *
 * 不抛异常：所有失败都转成 `error` / `skipped` 汇报（上报本身失败才抛出）。
 */
export async function runScheduledTask(
  payload: TaskTriggerPayload,
  deps: TaskRunnerDeps = {},
): Promise<TaskReportResult> {
  const task = payload.task
  const report =
    deps.report ??
    ((taskId: string, status: TaskRunStatus, summary: string) =>
      taskReport(taskId, status, summary))

  let ai: AiConfig
  try {
    const cfg = await (deps.loadConfig ?? getConfig)()
    ai = normalizeAiConfig(cfg.ai)
  } catch (err) {
    return report(
      task.id,
      'error',
      `读取 AI 配置失败：${err instanceof Error ? err.message : String(err)}`,
    )
  }
  if (!ai.enabled) {
    return report(task.id, 'skipped', 'AI 未启用，定时任务已跳过。')
  }

  // 每日预算：动作 stop 时停止自动任务（downgrade 由「定时任务默认用快速模型」自然满足）
  let budget: BudgetStatus | null = null
  try {
    budget = await (deps.budgetCheck ?? aiBudgetCheck)()
  } catch {
    budget = null
  }
  if (budget?.exceeded && budget.action === 'stop') {
    return report(task.id, 'skipped', '今日 token 预算已用尽（预算动作：停止），定时任务已跳过。')
  }

  const persona = await (deps.loadPersona ?? defaultLoadPersona)(ai).catch(() => null)
  const runId = `r${Date.now().toString(36)}`
  const sessionId = `task-${task.id}-${runId}`
  // A6：连接优先级 任务指定 > 当前宠物绑定 > 全局默认；未知 / 已删除的连接自动回落
  const petProfile = await (deps.loadPetProfile ?? petAiProfileGet)().catch(() => null)
  const effectiveId = resolveProfileId(ai, { task: task.profileId ?? null, pet: petProfile })
  const effectiveAi = applyProfile(ai, effectiveId)
  // 模型分级：定时任务优先走轻量连接（配置了且存在），否则走当前连接的轻量模型 / 主模型
  let runAi = effectiveAi
  let modelOverride = ai.fastModel || effectiveAi.model
  if (ai.fastProfileId && profileById(ai, ai.fastProfileId)) {
    runAi = applyProfile(ai, ai.fastProfileId)
    modelOverride = ai.fastModel || runAi.model
  }
  const createBackend = deps.createBackend ?? ((cfg, options) => createLocalPiBackend(cfg, options))
  const backend = createBackend(runAi, {
    mode: 'agent',
    taskMode: true,
    modelOverride,
    ...deps.backendOptions,
  })

  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), deps.timeoutMs ?? TASK_TIMEOUT_MS)
  let acc = ''
  let failure: string | null = null
  try {
    for await (const event of backend.stream({
      sessionId,
      text: task.prompt,
      history: [],
      persona,
      signal: controller.signal,
    })) {
      if (event.type === 'text-delta') acc += event.delta
      else if (event.type === 'error') failure = event.message
    }
  } catch (err) {
    failure = err instanceof Error ? err.message : String(err)
  } finally {
    clearTimeout(timer)
    await backend.dispose().catch(() => undefined)
  }

  let status: TaskRunStatus
  let summary: string
  if (controller.signal.aborted && !failure) {
    status = 'error'
    summary = `任务执行超时（${Math.round((deps.timeoutMs ?? TASK_TIMEOUT_MS) / 1000)} 秒），已中止。`
  } else if (failure) {
    status = 'error'
    summary = failure
  } else if (!acc.trim()) {
    status = 'error'
    summary = '任务执行完成，但模型没有返回任何内容。'
  } else {
    status = 'ok'
    summary = acc.trim()
  }
  return report(task.id, status, summary)
}
