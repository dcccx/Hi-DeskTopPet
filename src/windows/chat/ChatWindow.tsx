import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWindow } from '@tauri-apps/api/window'
import {
  Bot,
  History,
  Minimize2,
  RotateCcw,
  Send,
  Settings2,
  ShieldCheck,
  Square,
  SquarePen,
  Trash2,
  X,
} from 'lucide-react'

import {
  agentCancel,
  agentWorkspaceInfo,
  growthAction,
  chatAppendMessage,
  chatApplyForm,
  chatCreate,
  chatDelete,
  chatFit,
  chatList,
  chatMessages,
  chatSetManual,
  describeError,
  dockList,
  getConfig,
  openSettingsPage,
  patchConfig,
  personaGet,
  petAiProfileGet,
  petCue,
  petInfo,
  petPersonaGet,
  skinsList,
  type AiConfig,
  type AppConfig,
  type ChatSummary,
  type PersonaDoc,
} from '@/core/api'
import { maybeExtractMemories } from '@/core/ai/memoryExtract'
import {
  AI_CONFIG_DEFAULTS,
  APPROVAL_TIMEOUT_SEC,
  activeProfile,
  agentPermissionLabel,
  applyProfile,
  checkAiReadiness,
  compactChatNow,
  createLocalPiBackend,
  hasProfileKey,
  normalizeAiConfig,
  normalizePersonaId,
  profileById,
  resolveProfileId,
  type PetAgentBackend,
  type PetAgentHistoryMessage,
} from '@/core/ai'
import {
  Alert,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  Textarea,
  cn,
} from '@/ui'
import { ApprovalCard, ToolStepCard, type ApprovalView, type ToolStep } from './tool-cards'
import './chat.css'

/**
 * 聊天窗（A0 基础 + A1 人格 / 两种形态 + A2 工具卡片与审批 + A3 Agent 模式）
 *
 * 口径（docs/05 §12 / §17）：
 *   - 默认不配置也能打开：显示「去设置 → AI」的引导，不发任何网络请求
 *   - 流式回复来自 `core/ai` 的 `PetAgentBackend`（当前只有 local-pi 后端），
 *     这里不直接接触 pi-ai / HTTP / API Key
 *   - 人格（A1）：每轮把当前人格交给后端拼 system prompt；切换人格后下一轮立即生效
 *   - 形态（A1）：`ai.chatForm` 为 `bubble` 时窗口贴宠物头顶、宽 340、高随内容自适应
 *     （在此量高后 `chat_fit` 回报后端）；`panel` 时是 400×600 侧边面板
 *   - 表演联动：一轮开始时发 `think` cue，成功 / 失败发 `success` / `error`（6 秒后回待机），
 *     停止发 `idle`，宠物按当前人格的 cue 偏好选动作 / 表情
 *   - 工具（A2）：`tool-call` 先显示紧凑卡片；`approval-required` 弹确认卡片
 *     （「允许一次」/「拒绝」，60 秒倒计时到点按超时拒绝）；`tool-result` 回填一句话结果
 *   - Agent 模式（A3）：头部「聊天 | Agent」切换；首次开启弹窗说明授权范围与当前权限模式；
 *     工具由后端 `agent_call` 执行，写操作 / 危险操作的确认走独立的审批窗口（与扩展共用），
 *     聊天窗里只显示工具步骤卡片；停止生成时通知后端取消挂起的确认
 *   - 历史会话落 SQLite（`chat_list` 等命令）；流式结束才写 assistant 消息，
 *     失败的半截回复不落库，界面给「重试」按原历史 + 原用户消息重发；
 *     工具卡片只在本会话内存展示，重开窗口从库里恢复的纯文本不含工具步骤
 *   - 窗口可关闭重开：消息从库里恢复；流式进行中关闭窗口由卸载 abort 收尾
 */

interface UiMessage {
  key: string
  role: 'user' | 'assistant'
  content: string
  /** 本轮执行过的工具步骤（仅内存展示；从库里恢复的历史消息没有） */
  tools?: ToolStep[]
}

interface FailedTurn {
  message: string
  /** 已收到的半截回复（可能为空），重试时丢弃 */
  partial: string
  /** 失败前已经发生的工具步骤（仅展示；重试时重新执行） */
  tools?: ToolStep[]
}

interface TurnRequest {
  chatId: string
  text: string
  history: PetAgentHistoryMessage[]
}

function formatTime(ms: number): string {
  const date = new Date(ms)
  const now = new Date()
  const time = date.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })
  if (date.toDateString() === now.toDateString()) return time
  return `${date.toLocaleDateString('zh-CN', { month: '2-digit', day: '2-digit' })} ${time}`
}

export function ChatWindow() {
  const [ai, setAi] = useState<AiConfig>(AI_CONFIG_DEFAULTS)
  const [hasKey, setHasKey] = useState(false)
  /** A6：本次对话临时选择的连接（null = 跟随宠物绑定 / 全局默认；不落库） */
  const [sessionProfileId, setSessionProfileId] = useState<string | null>(null)
  /** A6：当前宠物绑定的连接 id（pet.json） */
  const [petProfileId, setPetProfileId] = useState<string | null>(null)
  const [chats, setChats] = useState<ChatSummary[]>([])
  const [currentChatId, setCurrentChatId] = useState<string | null>(null)
  const [messages, setMessages] = useState<UiMessage[]>([])
  const [draft, setDraft] = useState('')
  const [historyOpen, setHistoryOpen] = useState(false)
  const [busy, setBusy] = useState(false)
  const [streamingText, setStreamingText] = useState('')
  const [failed, setFailed] = useState<FailedTurn | null>(null)
  const [error, setError] = useState('')
  const [avatarUrl, setAvatarUrl] = useState<string | null>(null)
  /** 当前头像是皮肤缩略图时裁得较松（3:4 竖图里角色只占中段），显示时放大裁切 */
  const [avatarZoom, setAvatarZoom] = useState(false)
  /** 当前皮肤 id：切皮肤 = 切当前宠物，需要重新加载会话 / 人格 / 头像 */
  const [skinId, setSkinId] = useState<string | null>(null)
  /** 首次配置读取完成（即使没有皮肤也要触发一次「自动打开最近对话」） */
  const [skinReady, setSkinReady] = useState(false)
  const skinRef = useRef<string | null>(null)
  const skinInitRef = useRef(false)
  /** 切皮肤后自动打开该宠物最近对话的令牌：用户一操作就作废旧请求 */
  const autoOpenRef = useRef(0)
  /** 上下文占用与压缩提示 */
  const [contextInfo, setContextInfo] = useState<{
    usedTokens: number
    budgetTokens: number
    compacted: boolean
  } | null>(null)
  const [contextNotice, setContextNotice] = useState('')
  /** 本轮流式中的工具步骤（结束后副本会附到 assistant 消息上） */
  const [toolSteps, setToolSteps] = useState<ToolStep[]>([])
  /** 当前等待用户确认的写操作（同一时间最多一个：工具按 sequential 执行） */
  const [approval, setApproval] = useState<ApprovalView | null>(null)
  /** 审批卡片倒计时剩余秒数 */
  const [approvalSeconds, setApprovalSeconds] = useState(0)
  /** 首次开启 Agent 模式的授权说明弹窗 */
  const [agentDialogOpen, setAgentDialogOpen] = useState(false)
  /** 弹窗里展示的工作目录（打开弹窗时向后端查一次实际路径） */
  const [agentWorkspace, setAgentWorkspace] = useState<string | null>(null)
  /** 模式切换写入中，避免连点 */
  const [modeBusy, setModeBusy] = useState(false)

  const aiRef = useRef<AiConfig>(AI_CONFIG_DEFAULTS)
  const sessionProfileRef = useRef<string | null>(null)
  const petProfileRef = useRef<string | null>(null)
  const personaRef = useRef<PersonaDoc | null>(null)
  const personaSeqRef = useRef(0)
  const currentChatIdRef = useRef<string | null>(null)
  const messagesRef = useRef<UiMessage[]>([])
  /** 自动记忆抽取轮次计数（每 4 轮成功回复抽取一次） */
  const memoryTurnRef = useRef(0)
  const busyRef = useRef(false)
  const backendRef = useRef<PetAgentBackend | null>(null)
  const abortRef = useRef<AbortController | null>(null)
  const lastAttemptRef = useRef<TurnRequest | null>(null)
  const toolStepsRef = useRef<ToolStep[]>([])
  const approvalRef = useRef<ApprovalView | null>(null)
  /** 本次运行中各审批的本地决议（用于把随后的 tool-result 标成拒绝 / 超时） */
  const decisionsRef = useRef(new Map<string, 'allowed' | 'denied' | 'timeout'>())
  const bodyRef = useRef<HTMLDivElement | null>(null)
  const textareaRef = useRef<HTMLTextAreaElement | null>(null)
  const headerRef = useRef<HTMLElement | null>(null)
  const footerRef = useRef<HTMLElement | null>(null)
  const historyRef = useRef<HTMLDivElement | null>(null)
  const contentRef = useRef<HTMLDivElement | null>(null)

  // A6：实际生效的连接 = 会话临时选择 > 当前宠物绑定 > 全局默认；未知连接自动回落
  const effectiveProfileId = resolveProfileId(ai, {
    session: sessionProfileId,
    pet: petProfileId,
  })
  const effectiveAi = useMemo(() => applyProfile(ai, effectiveProfileId), [ai, effectiveProfileId])
  const effectiveProfileRef = useRef(effectiveProfileId)
  effectiveProfileRef.current = effectiveProfileId
  const readiness = useMemo(() => checkAiReadiness(effectiveAi, hasKey), [effectiveAi, hasKey])
  const bubble = ai.chatForm === 'bubble'
  const agentActive = ai.agent.enabled

  const applyAi = useCallback((next: AiConfig) => {
    aiRef.current = next
    setAi(next)
  }, [])

  /** 切到 Agent 模式前先弹授权说明；切回聊天直接保存 */
  const requestAgentMode = useCallback(() => {
    if (busyRef.current || modeBusy) return
    if (aiRef.current.agent.enabled) return
    if (!readiness.ready) {
      setError('请先完成 AI 配置，再开启 Agent 模式。')
      return
    }
    setError('')
    setAgentWorkspace(null)
    void agentWorkspaceInfo()
      .then((info) => setAgentWorkspace(info.path))
      .catch(() => setAgentWorkspace(null))
    setAgentDialogOpen(true)
  }, [modeBusy, readiness.ready])

  /** 切换 聊天 / Agent 模式：保存 `ai.agent.enabled` 并更新本地配置 */
  const switchMode = useCallback(
    async (mode: 'chat' | 'agent') => {
      if (busyRef.current || modeBusy) return
      const current = aiRef.current
      if ((mode === 'agent') === current.agent.enabled) {
        setAgentDialogOpen(false)
        return
      }
      if (mode === 'agent' && !readiness.ready) {
        setError('请先完成 AI 配置，再开启 Agent 模式。')
        return
      }
      setModeBusy(true)
      setError('')
      const optimistic = normalizeAiConfig({
        ...current,
        agent: { ...current.agent, enabled: mode === 'agent' },
      })
      applyAi(optimistic)
      try {
        const saved = await patchConfig({ ai: optimistic })
        applyAi(normalizeAiConfig(saved.ai))
        setAgentDialogOpen(false)
      } catch (err) {
        applyAi(current)
        setError(describeError(err))
      } finally {
        setModeBusy(false)
      }
    },
    [applyAi, modeBusy, readiness.ready],
  )

  const applyMessages = useCallback((next: UiMessage[]) => {
    messagesRef.current = next
    setMessages(next)
  }, [])

  const replaceToolSteps = useCallback((next: ToolStep[]) => {
    toolStepsRef.current = next
    setToolSteps(next)
  }, [])

  const upsertToolStep = useCallback((step: ToolStep) => {
    const current = toolStepsRef.current
    const exists = current.some((item) => item.callId === step.callId)
    const next = exists
      ? current.map((item) => (item.callId === step.callId ? { ...item, ...step } : item))
      : [...current, step]
    toolStepsRef.current = next
    setToolSteps(next)
  }, [])

  const patchToolStep = useCallback((callId: string, patch: Partial<ToolStep>) => {
    const next = toolStepsRef.current.map((item) =>
      item.callId === callId ? { ...item, ...patch } : item,
    )
    toolStepsRef.current = next
    setToolSteps(next)
  }, [])

  const applyApproval = useCallback((next: ApprovalView | null) => {
    approvalRef.current = next
    setApproval(next)
  }, [])

  /** 审批卡片按钮：允许一次 / 拒绝 */
  const respondApproval = useCallback(
    (allowed: boolean) => {
      const request = approvalRef.current
      if (!request) return
      decisionsRef.current.set(request.callId, allowed ? 'allowed' : 'denied')
      backendRef.current?.respondApproval(request.callId, allowed)
      applyApproval(null)
      patchToolStep(request.callId, { status: allowed ? 'running' : 'denied' })
    },
    [applyApproval, patchToolStep],
  )

  const refreshPetProfile = useCallback(async (): Promise<string | null> => {
    try {
      const id = await petAiProfileGet()
      petProfileRef.current = id
      setPetProfileId(id)
      return id
    } catch {
      petProfileRef.current = null
      setPetProfileId(null)
      return null
    }
  }, [])

  const refreshKey = useCallback(async (nextAi: AiConfig) => {
    const id = resolveProfileId(nextAi, {
      session: sessionProfileRef.current,
      pet: petProfileRef.current,
    })
    const profile = profileById(nextAi, id) ?? activeProfile(nextAi)
    try {
      setHasKey(await hasProfileKey(profile))
    } catch {
      setHasKey(false)
    }
  }, [])

  const changeSessionProfile = useCallback((value: string) => {
    const next = value === '__follow__' ? null : value
    sessionProfileRef.current = next
    setSessionProfileId(next)
    setError('')
  }, [])

  const refreshChats = useCallback(async () => {
    try {
      setChats(await chatList())
    } catch {
      /* 列表刷新失败不打断当前对话 */
    }
  }, [])

  /**
   * 头像：优先当前宠物的自定义头像（`pets/<petId>/avatar.*`），
   * 否则回落当前皮肤缩略图（宠物加载成功时截的 canvas 图），都没有就退回占位图标
   */
  const refreshAvatar = useCallback(async () => {
    try {
      const info = await petInfo().catch(() => null)
      if (info?.avatarPath) {
        setAvatarUrl(convertFileSrc(info.avatarPath))
        setAvatarZoom(false)
        return
      }
    } catch {
      /* ignore */
    }
    try {
      const cfg = await getConfig()
      const skin = cfg.currentSkin
      if (!skin) {
        setAvatarUrl(null)
        setAvatarZoom(false)
        return
      }
      const list = await skinsList()
      const record = list.find((item) => item.id === skin)
      setAvatarUrl(record?.thumbPath ? convertFileSrc(record.thumbPath) : null)
      setAvatarZoom(Boolean(record?.thumbPath))
    } catch {
      setAvatarUrl(null)
      setAvatarZoom(false)
    }
  }, [])

  /** 重新载入当前宠物的人格（宠物文件夹的 persona.yaml 为准；读不到再回落 ai.persona / 内置默认） */
  const refreshPersona = useCallback(async () => {
    const seq = (personaSeqRef.current += 1)
    try {
      const detail = await petPersonaGet()
      if (personaSeqRef.current === seq) personaRef.current = detail.persona
      return
    } catch {
      /* 宠物人格读不到：回落全局人格库 */
    }
    try {
      const id = normalizePersonaId(aiRef.current.persona)
      const fallback = await personaGet(id).catch(() => personaGet('default'))
      if (personaSeqRef.current === seq) personaRef.current = fallback.persona
    } catch {
      if (personaSeqRef.current === seq) personaRef.current = null
    }
  }, [])

  // 首次加载：配置、当前厂商的 Key 状态、历史会话列表
  useEffect(() => {
    let alive = true
    void (async () => {
      try {
        const cfg = await getConfig()
        if (!alive) return
        skinRef.current = cfg.currentSkin ?? null
        skinInitRef.current = true
        setSkinId(cfg.currentSkin ?? null)
        setSkinReady(true)
        const next = normalizeAiConfig(cfg.ai)
        aiRef.current = next
        setAi(next)
        await refreshPetProfile()
        await refreshKey(next)
      } catch (err) {
        if (alive) setError(describeError(err))
      }
    })()
    void refreshChats()
    void refreshAvatar()

    const kept: (() => void)[] = []
    const keep = (fn: () => void): void => {
      if (alive) kept.push(fn)
      else fn()
    }
    void listen<AppConfig>('config:changed', ({ payload }) => {
      if (!alive) return
      const next = normalizeAiConfig(payload.ai)
      aiRef.current = next
      setAi(next)
      void refreshPetProfile().then(() => refreshKey(next))
      void refreshAvatar()
      // 切皮肤 = 切当前宠物：会话列表 / 人格 / 工作目录随之切换
      if ((payload.currentSkin ?? null) !== skinRef.current) {
        skinRef.current = payload.currentSkin ?? null
        setSkinId(payload.currentSkin ?? null)
      }
    }).then(keep)
    void listen<string>('secret:changed', () => {
      if (alive) void refreshKey(aiRef.current)
    }).then(keep)
    void listen('skins:changed', () => {
      if (alive) void refreshAvatar()
    }).then(keep)
    void listen<string>('skin:changed', (event) => {
      if (!alive) return
      void refreshAvatar()
      // config:changed 也会带来 currentSkin；这里直接按 skin:changed 的载荷兜底切宠物
      const nextSkin = typeof event.payload === 'string' && event.payload ? event.payload : null
      if (nextSkin && nextSkin !== skinRef.current) {
        skinRef.current = nextSkin
        setSkinId(nextSkin)
      }
    }).then(keep)
    void listen('skins:thumbnail', () => {
      if (alive) void refreshAvatar()
    }).then(keep)
    void listen('pet:changed', () => {
      if (!alive) return
      void refreshAvatar()
      void refreshPetProfile().then(() => refreshKey(aiRef.current))
      // 每只宠物的人格是独立副本：设置页保存 / 应用人格后要重新读当前宠物的人格
      void refreshPersona()
    }).then(keep)
    return () => {
      alive = false
      for (const fn of kept) fn()
    }
  }, [refreshAvatar, refreshKey, refreshChats, refreshPetProfile, refreshPersona])

  // 生效连接变化（宠物绑定 / 会话临时切换）时重新检查该连接的密钥状态
  useEffect(() => {
    void refreshKey(aiRef.current)
  }, [effectiveProfileId, refreshKey])

  // 配置或生效连接变了就换一个后端实例：旧实例 dispose 会中断进行中的请求
  useEffect(() => {
    const backend = createLocalPiBackend(effectiveAi)
    backendRef.current = backend
    return () => {
      void backend.dispose()
    }
  }, [effectiveAi])

  // 当前人格：切皮肤 / 切人格 / 宠物人格被编辑后都重读
  useEffect(() => {
    void refreshPersona()
  }, [ai.persona, skinId, refreshPersona])

  // 聊天形态变化（设置页切换）：通知后端重新摆放窗口（面板 400×600 / 气泡贴宠物头顶）
  useEffect(() => {
    void chatApplyForm().catch(() => {})
  }, [bubble])

  // 气泡形态：把「头部 + 历史面板 + 正文内容 + 输入区」的自然高度回报给后端，
  // 窗口高度随之在 220–420 间自适应（面板形态下后端会忽略该调用，这里也不必算）
  useEffect(() => {
    if (!bubble) return
    const measure = (): void => {
      const header = headerRef.current?.offsetHeight ?? 0
      const history = historyRef.current?.offsetHeight ?? 0
      const footer = footerRef.current?.offsetHeight ?? 0
      // 正文容器上下 padding 各 12px
      const content = (contentRef.current?.scrollHeight ?? 0) + 24
      const desired = Math.ceil(header + history + content + footer)
      if (desired > 0) void chatFit(desired).catch(() => {})
    }
    let frame = 0
    const schedule = (): void => {
      cancelAnimationFrame(frame)
      frame = requestAnimationFrame(measure)
    }
    schedule()
    const observer = new ResizeObserver(schedule)
    for (const el of [
      headerRef.current,
      footerRef.current,
      historyRef.current,
      contentRef.current,
    ]) {
      if (el) observer.observe(el)
    }
    return () => {
      cancelAnimationFrame(frame)
      observer.disconnect()
    }
  }, [
    bubble,
    messages,
    streamingText,
    failed,
    busy,
    historyOpen,
    error,
    readiness.ready,
    toolSteps,
    approval,
  ])

  // 审批倒计时：每 250ms 刷新剩余秒数；到点按「超时拒绝」收起卡片（后端 60 秒定时器兜底）
  useEffect(() => {
    if (!approval) {
      setApprovalSeconds(0)
      return
    }
    const callId = approval.callId
    const expiresAt = approval.expiresAt
    const update = (): boolean => {
      const left = Math.max(0, Math.ceil((expiresAt - Date.now()) / 1000))
      setApprovalSeconds(left)
      return left > 0
    }
    update()
    const timer = window.setInterval(() => {
      if (update()) return
      window.clearInterval(timer)
      const current = approvalRef.current
      if (!current || current.callId !== callId) return
      decisionsRef.current.set(callId, 'timeout')
      backendRef.current?.respondApproval(callId, false)
      patchToolStep(callId, { status: 'timeout' })
      applyApproval(null)
    }, 250)
    return () => window.clearInterval(timer)
  }, [approval, applyApproval, patchToolStep])

  // 卸载时中断进行中的流式请求（关闭窗口不留下悬挂的 net_stream）
  useEffect(
    () => () => {
      abortRef.current?.abort()
    },
    [],
  )

  // 消息 / 流式内容变化时滚到底部
  useEffect(() => {
    const el = bodyRef.current
    if (el) el.scrollTop = el.scrollHeight
  }, [messages, streamingText, failed, busy, toolSteps, approval])

  // 输入框随内容长高（最多 120px，超出内部滚动）
  useEffect(() => {
    const el = textareaRef.current
    if (!el) return
    el.style.height = 'auto'
    el.style.height = `${Math.min(el.scrollHeight, 120)}px`
  }, [draft])

  const ensureChatId = useCallback(async (): Promise<string> => {
    const existing = currentChatIdRef.current
    if (existing) return existing
    const created = await chatCreate()
    currentChatIdRef.current = created.id
    setCurrentChatId(created.id)
    setChats((prev) => [created, ...prev.filter((item) => item.id !== created.id)])
    return created.id
  }, [])

  const runTurn = useCallback(
    async (request: TurnRequest) => {
      const backend = backendRef.current
      if (!backend) {
        setFailed({ message: 'AI 后端未就绪，请重新打开聊天窗。', partial: '' })
        return
      }
      const controller = new AbortController()
      abortRef.current = controller
      busyRef.current = true
      setBusy(true)
      setFailed(null)
      setStreamingText('')
      replaceToolSteps([])
      applyApproval(null)
      decisionsRef.current.clear()

      let acc = ''
      let failure: string | null = null
      // 思考表演：开始请求时让宠物进入 think（下一轮 success/error/idle 会替换它）
      void petCue('think').catch(() => {})
      try {
        for await (const event of backend.stream({
          sessionId: request.chatId,
          text: request.text,
          history: request.history,
          persona: personaRef.current,
          signal: controller.signal,
        })) {
          if (event.type === 'text-delta') {
            acc += event.delta
            setStreamingText(acc)
          } else if (event.type === 'error') {
            failure = event.message
          } else if (event.type === 'context') {
            setContextInfo({
              usedTokens: event.usedTokens,
              budgetTokens: event.budgetTokens,
              compacted: event.compacted,
            })
            if (event.compacted) setContextNotice('较早历史已压缩为摘要')
          } else if (event.type === 'tool-call') {
            upsertToolStep({
              callId: event.callId,
              name: event.name,
              args: event.args,
              tier: event.tier,
              status: 'running',
            })
          } else if (event.type === 'approval-required') {
            const timeoutSec = event.timeoutSec ?? APPROVAL_TIMEOUT_SEC
            // tool-call 正常先到；这里再 upsert 一次做防御（保证步骤卡片与审批同 callId）
            upsertToolStep({
              callId: event.callId,
              name: event.name,
              args: event.args,
              tier: 'confirm',
              status: 'pending',
            })
            applyApproval({
              callId: event.callId,
              name: event.name,
              args: event.args,
              expiresAt: Date.now() + timeoutSec * 1000,
            })
            if (event.name === 'open_dock_item') {
              // 确认卡片要显示条目名与目标：按 id 查一次快捷通道（不查也能确认，只是信息少）
              const rawId = (event.args as { id?: unknown } | null)?.id
              const itemId = typeof rawId === 'string' ? rawId : ''
              void dockList()
                .then((items) => {
                  const current = approvalRef.current
                  if (!current || current.callId !== event.callId) return
                  const item = items.find((it) => it.id === itemId)
                  applyApproval({
                    ...current,
                    dockItem: item ? { label: item.label, target: item.target } : null,
                  })
                })
                .catch(() => {
                  const current = approvalRef.current
                  if (current && current.callId === event.callId) {
                    applyApproval({ ...current, dockItem: null })
                  }
                })
            }
          } else if (event.type === 'tool-result') {
            const decision = decisionsRef.current.get(event.callId)
            decisionsRef.current.delete(event.callId)
            // Agent 模式下拒绝 / 超时由 Rust 以错误文案返回，这里按文案回标成对应状态
            const summary = event.summary
            const deniedByBackend = !event.ok && /拒绝/.test(summary)
            const timedOutByBackend = !event.ok && /超时/.test(summary)
            patchToolStep(event.callId, {
              status:
                decision === 'denied' || deniedByBackend
                  ? 'denied'
                  : decision === 'timeout' || timedOutByBackend
                    ? 'timeout'
                    : event.ok
                      ? 'ok'
                      : 'error',
              summary: event.summary,
            })
            if (approvalRef.current?.callId === event.callId) applyApproval(null)
          }
        }
      } catch (err) {
        failure = describeError(err)
      } finally {
        if (abortRef.current === controller) abortRef.current = null
        busyRef.current = false
        setBusy(false)
        setStreamingText('')
      }

      // 本轮工具步骤快照：收尾后清空流式区，把步骤附到本轮消息上
      const stepsSnapshot: ToolStep[] | undefined =
        toolStepsRef.current.length > 0
          ? toolStepsRef.current.map((step) =>
              step.status === 'pending' || step.status === 'running'
                ? { ...step, status: 'error' as const, summary: step.summary ?? '操作没有完成' }
                : step,
            )
          : undefined
      replaceToolSteps([])
      applyApproval(null)
      decisionsRef.current.clear()

      const aborted = controller.signal.aborted
      // 本轮表演收尾：停止回待机；出错/成功给 6 秒反馈后自动回待机
      if (aborted) void petCue('idle').catch(() => {})
      else if (failure) void petCue('error', 6).catch(() => {})
      else void petCue('success', 6).catch(() => {})
      // 流式期间用户可能切到别的会话 / 新建 / 删除当前会话：
      // 那时旧请求的收尾不能再往当前界面里塞消息或错误
      const stillCurrent = currentChatIdRef.current === request.chatId
      if (!stillCurrent) return

      if (failure && !aborted) {
        // 失败轮：半截文本只展示不落库，等用户「重试」或重新发消息
        setFailed({ message: failure, partial: acc, tools: stepsSnapshot })
        lastAttemptRef.current = request
        return
      }

      if (acc.trim()) {
        const next = [
          ...messagesRef.current,
          {
            key: `local-a-${Date.now()}`,
            role: 'assistant' as const,
            content: acc,
            tools: stepsSnapshot,
          },
        ]
        applyMessages(next)
        // 养成：一轮成功回复计一次「聊天互动」（中止的半截回复不计）
        if (!aborted) void growthAction('chat').catch(() => undefined)
        // 自动记忆抽取（默认关闭）：每 4 轮成功回复用轻量模型抽一次，静默失败
        if (!aborted) {
          memoryTurnRef.current += 1
          const aiNow = aiRef.current
          if (
            aiNow.autoMemorySummary &&
            aiNow.agent.memoryEnabled &&
            memoryTurnRef.current % 4 === 0
          ) {
            const snapshot = next
              .filter((item) => item.role === 'user' || item.role === 'assistant')
              .map((item) => ({ role: item.role, content: item.content }))
            void maybeExtractMemories(aiNow, snapshot).catch(() => undefined)
          }
        }
        try {
          await chatAppendMessage(request.chatId, 'assistant', acc)
          void refreshChats()
        } catch (err) {
          setError(`保存回复失败：${describeError(err)}`)
        }
      } else if (stepsSnapshot && stepsSnapshot.length > 0) {
        // 只有工具步骤、没有文字回复：只在界面展示步骤（空内容不写库）
        applyMessages([
          ...messagesRef.current,
          {
            key: `local-t-${Date.now()}`,
            role: 'assistant' as const,
            content: '',
            tools: stepsSnapshot,
          },
        ])
      }
      if (!aborted) lastAttemptRef.current = null
    },
    [applyApproval, applyMessages, patchToolStep, refreshChats, replaceToolSteps, upsertToolStep],
  )

  const stopCurrent = useCallback(() => {
    // 停止时若正等确认：按拒绝收起卡片（后端 abort 后也会按「已取消」结束）
    const pending = approvalRef.current
    if (pending) {
      decisionsRef.current.set(pending.callId, 'denied')
      patchToolStep(pending.callId, { status: 'denied' })
      applyApproval(null)
    }
    // Agent 模式：可能正挂在 Rust 审批窗上，通知后端把挂起的确认按拒绝收尾
    if (aiRef.current.agent.enabled) void agentCancel().catch(() => {})
    abortRef.current?.abort()
  }, [applyApproval, patchToolStep])

  const resetConversation = useCallback(() => {
    stopCurrent()
    currentChatIdRef.current = null
    setCurrentChatId(null)
    applyMessages([])
    setFailed(null)
    setStreamingText('')
    lastAttemptRef.current = null
    setError('')
    setSessionProfileId(null)
    sessionProfileRef.current = null
    replaceToolSteps([])
    applyApproval(null)
    decisionsRef.current.clear()
  }, [applyApproval, applyMessages, replaceToolSteps, stopCurrent])

  const newChat = useCallback(() => {
    autoOpenRef.current += 1
    resetConversation()
    setDraft('')
    setHistoryOpen(false)
    setContextInfo(null)
    setContextNotice('')
  }, [resetConversation])

  /**
   * 切换宠物（皮肤）后：清掉旧会话，自动打开新宠物最近一次对话（该宠物的人格对应的对话）
   *
   * 没有历史对话就保持新对话空态。用令牌防止异步加载盖掉用户随后的操作（新对话 / 点历史 / 发消息）。
   */
  useEffect(() => {
    if (!skinInitRef.current || !skinReady) return
    const token = (autoOpenRef.current += 1)
    resetConversation()
    setContextInfo(null)
    setContextNotice('')
    void (async () => {
      let list: ChatSummary[] = []
      try {
        list = await chatList()
      } catch {
        /* 列表读取失败保持空态 */
      }
      if (autoOpenRef.current !== token) return
      setChats(list)
      const latest = list[0]
      if (!latest) return
      try {
        const loaded = await chatMessages(latest.id)
        if (autoOpenRef.current !== token || currentChatIdRef.current) return
        currentChatIdRef.current = latest.id
        setCurrentChatId(latest.id)
        applyMessages(
          loaded.map((message) => ({
            key: message.id,
            role: message.role,
            content: message.content,
          })),
        )
      } catch {
        /* 打不开就保持空态，用户可从历史里重试 */
      }
    })()
    return () => {
      // 卸载 / 再次切换皮肤：作废尚未完成的自动打开
      if (autoOpenRef.current === token) autoOpenRef.current += 1
    }
  }, [applyMessages, resetConversation, skinId, skinReady])

  /** 手动压缩上下文：把最近 keepTurns 轮之前的历史合并成摘要并落库 */
  const compressContext = useCallback(async () => {
    if (busyRef.current) return
    const chatId = currentChatIdRef.current
    if (!chatId) {
      setContextNotice('还没有可压缩的对话')
      return
    }
    setError('')
    setContextNotice('正在压缩上下文…')
    try {
      const history: PetAgentHistoryMessage[] = messagesRef.current
        .filter((message) => message.content.trim().length > 0)
        .map((message) => ({ role: message.role, content: message.content }))
      const result = await compactChatNow(
        applyProfile(aiRef.current, effectiveProfileRef.current),
        chatId,
        history,
      )
      if (!result) {
        setContextNotice('没有更早的历史需要压缩')
        return
      }
      setContextInfo((prev) => (prev ? { ...prev, compacted: true } : prev))
      setContextNotice(`已把较早的 ${result.covered} 条消息压缩为摘要`)
    } catch (err) {
      setContextNotice('')
      setError(`压缩上下文失败：${describeError(err)}`)
    }
  }, [])

  const openChat = useCallback(
    async (chat: ChatSummary) => {
      autoOpenRef.current += 1
      stopCurrent()
      setError('')
      setFailed(null)
      setStreamingText('')
      lastAttemptRef.current = null
      setHistoryOpen(false)
      setContextInfo(null)
      setContextNotice('')
      setSessionProfileId(null)
      sessionProfileRef.current = null
      replaceToolSteps([])
      applyApproval(null)
      decisionsRef.current.clear()
      try {
        const list = await chatMessages(chat.id)
        currentChatIdRef.current = chat.id
        setCurrentChatId(chat.id)
        applyMessages(
          list.map((message) => ({
            key: message.id,
            role: message.role,
            content: message.content,
          })),
        )
      } catch (err) {
        setError(describeError(err))
      }
    },
    [applyApproval, applyMessages, replaceToolSteps, stopCurrent],
  )

  const removeChat = useCallback(
    async (chat: ChatSummary) => {
      setError('')
      if (currentChatIdRef.current === chat.id) resetConversation()
      try {
        await chatDelete(chat.id)
        setChats((prev) => prev.filter((item) => item.id !== chat.id))
      } catch (err) {
        setError(describeError(err))
      }
    },
    [resetConversation],
  )

  const submit = useCallback(async () => {
    const text = draft.trim()
    if (!text || busyRef.current || !readiness.ready) return

    setError('')
    setFailed(null)
    setDraft('')
    const history: PetAgentHistoryMessage[] = messagesRef.current
      .filter((message) => message.content.trim().length > 0)
      .map((message) => ({ role: message.role, content: message.content }))
    applyMessages([
      ...messagesRef.current,
      { key: `local-u-${Date.now()}`, role: 'user', content: text },
    ])

    try {
      const chatId = await ensureChatId()
      await chatAppendMessage(chatId, 'user', text)
      void refreshChats()
      await runTurn({ chatId, text, history })
    } catch (err) {
      setError(describeError(err))
    }
  }, [applyMessages, draft, ensureChatId, readiness.ready, refreshChats, runTurn])

  const retry = useCallback(() => {
    const attempt = lastAttemptRef.current
    if (!attempt || busyRef.current) return
    setFailed(null)
    void runTurn(attempt)
  }, [runTurn])

  const openAiSettings = useCallback(() => {
    void openSettingsPage('ai').catch((err: unknown) => setError(describeError(err)))
  }, [])

  /** 收起聊天窗（不销毁页面：历史与流式状态保留，下次打开还在） */
  const hideWindow = useCallback(() => {
    void getCurrentWindow()
      .hide()
      .catch(() => {})
  }, [])

  /** 头部拖动状态：按下后移动超过 4px 才算拖动（避免点一下标题就被记成「手动摆放」） */
  const dragRef = useRef<{ x: number; y: number; dragging: boolean } | null>(null)

  const onHeaderPointerDown = useCallback((event: React.PointerEvent<HTMLElement>) => {
    if (event.button !== 0) return
    const target = event.target as HTMLElement | null
    if (target?.closest('button, a, input, textarea, select')) return
    dragRef.current = { x: event.clientX, y: event.clientY, dragging: false }
  }, [])

  const onHeaderPointerMove = useCallback((event: React.PointerEvent<HTMLElement>) => {
    const state = dragRef.current
    if (!state || state.dragging) return
    if (Math.hypot(event.clientX - state.x, event.clientY - state.y) <= 4) return
    state.dragging = true
    // 后端记下用户拖过：面板保留位置 / 气泡不再吸回宠物头顶
    void chatSetManual(true).catch(() => {})
    void getCurrentWindow()
      .startDragging()
      .catch(() => {})
  }, [])

  const onHeaderPointerUp = useCallback(() => {
    dragRef.current = null
  }, [])

  const onKeyDown = useCallback(
    (event: React.KeyboardEvent<HTMLTextAreaElement>) => {
      if (event.key !== 'Enter' || event.shiftKey) return
      // 中文 IME 组合输入里的 Enter 是选词，不是发送
      if (event.nativeEvent.isComposing) return
      event.preventDefault()
      void submit()
    },
    [submit],
  )

  const statusText = readiness.ready
    ? (readiness.displayName ?? '已配置')
    : ai.enabled
      ? '配置不完整'
      : 'AI 已关闭'
  const showSetup = !readiness.ready && messages.length === 0 && !busy && !failed

  return (
    <div
      className={cn(
        'window-surface flex h-full w-full flex-col',
        bubble && 'chat-bubble shadow-xl',
      )}
    >
      <header
        ref={headerRef}
        onPointerDown={onHeaderPointerDown}
        onPointerMove={onHeaderPointerMove}
        onPointerUp={onHeaderPointerUp}
        onPointerCancel={onHeaderPointerUp}
        className={cn(
          'flex shrink-0 cursor-default select-none items-center justify-between gap-2 border-b border-border',
          bubble ? 'px-3 py-1.5' : 'px-3.5 py-2.5',
        )}
      >
        <div className="flex min-w-0 items-center gap-2">
          <PetAvatar src={avatarUrl} zoom={avatarZoom} className="size-9" />
          <div className="min-w-0">
            <div className="flex items-center gap-1" role="tablist" aria-label="对话模式">
              <button
                type="button"
                role="tab"
                aria-selected={!agentActive}
                title="聊天模式：只能查询、说话、表演与打开快捷通道条目"
                disabled={busy || modeBusy}
                onClick={() => void switchMode('chat')}
                className={cn(
                  'rounded-md px-1.5 py-0.5 text-[12px] leading-4 font-medium transition-colors disabled:opacity-60',
                  !agentActive
                    ? 'bg-secondary text-foreground'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                聊天
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={agentActive}
                title="Agent 模式：可读写当前宠物文件夹内文件、执行命令、抓取 / 渲染白名单网页（写操作前会确认）"
                disabled={busy || modeBusy}
                onClick={() => {
                  if (agentActive) void switchMode('chat')
                  else requestAgentMode()
                }}
                className={cn(
                  'flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[12px] leading-4 font-medium transition-colors disabled:opacity-60',
                  agentActive
                    ? 'bg-primary/12 text-primary'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                <ShieldCheck className="size-3" aria-hidden />
                Agent
              </button>
            </div>
            <p
              className={cn(
                'truncate text-[11px] leading-4',
                readiness.ready ? 'text-muted-foreground' : 'text-muted-foreground/80',
              )}
              title={readiness.reason ?? statusText}
            >
              {statusText}
            </p>
            {ai.profiles.length > 1 && (
              <Select
                value={sessionProfileId ?? '__follow__'}
                onValueChange={changeSessionProfile}
                disabled={busy || modeBusy}
              >
                <SelectTrigger
                  className={cn(
                    'mt-0.5 h-5 max-w-full gap-1 px-1.5 py-0 text-[11px]',
                    bubble ? 'w-[100px]' : 'w-[132px]',
                  )}
                  aria-label="对话连接"
                  title="本次对话使用的 AI 连接（临时生效，不修改全局与宠物设置）"
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__follow__">
                    跟随默认（
                    {
                      (
                        profileById(ai, resolveProfileId(ai, { pet: petProfileId })) ??
                        activeProfile(ai)
                      ).name
                    }
                    ）
                  </SelectItem>
                  {ai.profiles.map((profile) => (
                    <SelectItem key={profile.id} value={profile.id}>
                      {profile.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          <Button
            size="icon-sm"
            variant="ghost"
            title="压缩上下文（把较早历史合并成摘要）"
            aria-label="压缩上下文"
            disabled={busy || messages.length === 0}
            onClick={() => void compressContext()}
          >
            <Minimize2 className="size-3.5" />
          </Button>
          <Button
            size="icon-sm"
            variant="ghost"
            title="历史对话"
            aria-label="历史对话"
            aria-expanded={historyOpen}
            onClick={() => setHistoryOpen((open) => !open)}
          >
            <History className="size-3.5" />
          </Button>
          <Button
            size="icon-sm"
            variant="ghost"
            title="新对话"
            aria-label="新对话"
            onClick={newChat}
          >
            <SquarePen className="size-3.5" />
          </Button>
          <Button
            size="icon-sm"
            variant="ghost"
            title="AI 设置"
            aria-label="AI 设置"
            onClick={openAiSettings}
          >
            <Settings2 className="size-3.5" />
          </Button>
          <Button
            size="icon-sm"
            variant="ghost"
            title="收起聊天窗"
            aria-label="收起聊天窗"
            onClick={hideWindow}
          >
            <X className="size-3.5" />
          </Button>
        </div>
      </header>

      {historyOpen && (
        <div
          ref={historyRef}
          className="max-h-[220px] shrink-0 overflow-y-auto border-b border-border bg-secondary/30 p-1.5"
        >
          {chats.length === 0 ? (
            <p className="px-2 py-3 text-center text-[11px] text-muted-foreground">
              还没有历史对话
            </p>
          ) : (
            <ul className="space-y-0.5">
              {chats.map((chat) => (
                <li
                  key={chat.id}
                  className={cn(
                    'flex items-center gap-1 rounded-md px-1 transition-colors',
                    chat.id === currentChatId
                      ? 'bg-accent text-accent-foreground'
                      : 'text-foreground hover:bg-secondary',
                  )}
                >
                  <button
                    type="button"
                    className="min-w-0 flex-1 rounded-sm px-1.5 py-1 text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    title={chat.title}
                    onClick={() => void openChat(chat)}
                  >
                    <span className="block truncate text-xs">{chat.title}</span>
                    <span className="block text-[10px] leading-4 text-muted-foreground">
                      {formatTime(chat.updatedAt)}
                    </span>
                  </button>
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    className="size-6 shrink-0"
                    title="删除对话"
                    aria-label={`删除对话 ${chat.title}`}
                    onClick={() => void removeChat(chat)}
                  >
                    <Trash2 className="size-3 text-muted-foreground" />
                  </Button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}

      <div
        ref={bodyRef}
        className={cn('min-h-0 flex-1 overflow-y-auto', bubble ? 'px-3 py-2.5' : 'px-3.5 py-3')}
      >
        <div ref={contentRef} className="flex flex-col gap-2.5">
          {error && (
            <Alert variant="danger" className="mb-1">
              {error}
            </Alert>
          )}

          {!readiness.ready && !showSetup && (
            <Alert
              variant="warning"
              className="mb-1"
              title="AI 现在还不能发消息"
              action={
                <Button size="sm" variant="outline" onClick={openAiSettings}>
                  去设置
                </Button>
              }
            >
              {readiness.reason}
            </Alert>
          )}

          {showSetup ? (
            <div className="flex flex-col items-center justify-center gap-3 px-4 py-6 text-center">
              <div className="flex size-11 items-center justify-center rounded-full bg-primary/12 text-primary">
                <Bot className="size-5" />
              </div>
              <div>
                <p className="text-sm font-medium text-foreground">
                  {ai.enabled ? 'AI 还差一项配置' : 'AI 还没有开启'}
                </p>
                <p className="mt-1 max-w-[280px] text-xs leading-relaxed text-muted-foreground">
                  {readiness.reason}
                </p>
              </div>
              <Button size="sm" onClick={openAiSettings}>
                <Settings2 className="size-3.5" />
                打开 AI 设置
              </Button>
              <p className="max-w-[280px] text-[11px] leading-relaxed text-muted-foreground/80">
                API Key 使用 Windows DPAPI 加密保存在本机；聊天内容只发给你配置的模型服务。
              </p>
            </div>
          ) : (
            <>
              {messages.map((message) => (
                <MessageBubble
                  key={message.key}
                  role={message.role}
                  content={message.content}
                  avatarUrl={avatarUrl}
                  avatarZoom={avatarZoom}
                  tools={message.tools}
                />
              ))}

              {busy && (
                <div className="flex flex-col gap-1.5">
                  {toolSteps.length > 0 && (
                    <div className="flex flex-col gap-1 pl-[38px]">
                      {toolSteps.map((step) => (
                        <ToolStepCard key={step.callId} step={step} />
                      ))}
                    </div>
                  )}
                  {approval && (
                    <div className="pl-[38px]">
                      <ApprovalCard
                        approval={approval}
                        secondsLeft={approvalSeconds}
                        onAllow={() => respondApproval(true)}
                        onDeny={() => respondApproval(false)}
                      />
                    </div>
                  )}
                  {(streamingText || toolSteps.length === 0) && (
                    <MessageBubble
                      role="assistant"
                      content={streamingText}
                      streaming={!streamingText}
                      avatarUrl={avatarUrl}
                      avatarZoom={avatarZoom}
                    />
                  )}
                </div>
              )}

              {failed && (
                <div className="flex flex-col gap-1.5">
                  {failed.tools && failed.tools.length > 0 && (
                    <div className="flex flex-col gap-1 pl-[38px]">
                      {failed.tools.map((step) => (
                        <ToolStepCard key={step.callId} step={step} />
                      ))}
                    </div>
                  )}
                  {failed.partial.trim() && (
                    <MessageBubble
                      role="assistant"
                      content={failed.partial}
                      avatarUrl={avatarUrl}
                      avatarZoom={avatarZoom}
                    />
                  )}
                  <Alert
                    variant="danger"
                    className="mr-auto max-w-[92%]"
                    title="这条回复没有完成"
                    action={
                      <Button size="sm" variant="outline" onClick={retry}>
                        <RotateCcw className="size-3" />
                        重试
                      </Button>
                    }
                  >
                    <span className="select-text break-words">{failed.message}</span>
                  </Alert>
                </div>
              )}

              {messages.length === 0 && !busy && !failed && (
                <div className="flex flex-col items-center justify-center gap-1.5 py-8 text-center">
                  <p className="text-sm font-medium text-foreground">
                    {agentActive ? '交给 Agent 来办吧' : '开始和桌宠聊聊吧'}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {agentActive
                      ? '会调用工具一步步完成，写操作与危险操作前先征求你的确认'
                      : 'Enter 发送 · Shift+Enter 换行'}
                  </p>
                  {agentActive && (
                    <p className="max-w-[270px] text-[11px] leading-4 text-muted-foreground/85">
                      当前权限：{agentPermissionLabel(ai.agent.permissionMode)} ·
                      工作目录与白名单到「设置 → AI → Agent 模式」调整
                    </p>
                  )}
                </div>
              )}
            </>
          )}
        </div>
      </div>

      <footer
        ref={footerRef}
        className={cn('shrink-0 border-t border-border', bubble ? 'p-2' : 'p-2.5')}
      >
        <div className="flex items-end gap-2">
          <Textarea
            ref={textareaRef}
            rows={1}
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={onKeyDown}
            disabled={!readiness.ready}
            placeholder={
              readiness.ready ? (agentActive ? '告诉我你想做什么…' : '说点什么…') : '先完成 AI 配置'
            }
            aria-label="输入消息"
            className="max-h-[120px] min-h-[36px] flex-1 resize-none py-2"
          />
          {busy ? (
            <Button
              variant="outline"
              size="sm"
              className="h-9"
              onClick={stopCurrent}
              title="停止生成"
            >
              <Square className="size-3 fill-current" />
              停止
            </Button>
          ) : (
            <Button
              size="icon"
              className="size-9 shrink-0"
              onClick={() => void submit()}
              disabled={!readiness.ready || !draft.trim()}
              title="发送"
              aria-label="发送"
            >
              <Send className="size-4" />
            </Button>
          )}
        </div>
        {(contextInfo || contextNotice) && (
          <div className="mt-1 flex items-center justify-between gap-2 px-0.5 text-[10px] leading-4 text-muted-foreground">
            <span>
              {contextInfo
                ? `上下文约 ${formatTokenCount(contextInfo.usedTokens)} / ${formatTokenCount(
                    contextInfo.budgetTokens,
                  )} tokens${contextInfo.compacted ? ' · 较早历史已压缩' : ''}`
                : ''}
            </span>
            <span className="truncate" title={contextNotice}>
              {contextNotice}
            </span>
          </div>
        )}
      </footer>

      {/* 首次开启 Agent 模式：授权范围说明（确认后才写入 ai.agent.enabled） */}
      <Dialog open={agentDialogOpen} onOpenChange={setAgentDialogOpen}>
        <DialogContent className="max-h-[calc(100vh-24px)] max-w-[380px] overflow-y-auto">
          <DialogHeader>
            <DialogTitle>开启 Agent 模式？</DialogTitle>
            <DialogDescription>
              开启后桌宠可以调用工具帮你多步完成任务。所有工具执行、权限裁决与审批都由本地后端负责。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-2 text-xs leading-relaxed text-foreground">
            <p className="font-medium">授权范围：</p>
            <ul className="list-disc space-y-1 pl-4 text-muted-foreground">
              <li>
                读写、编辑、搜索当前宠物文件夹内的文件（默认工作目录 workspace，可用 ../skills/...
                访问自己的技能目录，不能越出宠物文件夹）
              </li>
              <li>在工作目录内执行程序（参数列表，不经命令行外壳，15 秒超时）</li>
              <li>
                {ai.agent.allowAllHosts
                  ? `抓取 / 渲染任意 HTTPS 网页（全局联网已开启；禁止：${
                      ai.agent.blockedHosts.length > 0 ? ai.agent.blockedHosts.join('、') : '无'
                    }）`
                  : `抓取 / 渲染白名单内的 HTTPS 网页（当前允许主机：${
                      ai.agent.allowedHosts.length > 0 ? ai.agent.allowedHosts.join('、') : '未配置'
                    }）`}
              </li>
              <li>切换皮肤、打开快捷通道条目、调用宠物说话 / 表演与本地记忆</li>
            </ul>
            <Alert variant="info" className="text-[11px]">
              <p>
                当前权限模式：<strong>{agentPermissionLabel(ai.agent.permissionMode)}</strong>。
                写操作与危险操作会弹出确认窗口；递归删除、格式化、系统目录写入、git
                破坏性操作等危险操作无论哪种模式都必须单独确认。
              </p>
            </Alert>
            <p className="text-[11px] break-all text-muted-foreground">
              工作目录：{agentWorkspace ?? '默认工作目录 DesktopPetWorkspace'}
            </p>
          </div>
          <DialogFooter>
            <Button
              variant="ghost"
              size="sm"
              disabled={modeBusy}
              onClick={() => setAgentDialogOpen(false)}
            >
              取消
            </Button>
            <Button size="sm" disabled={modeBusy} onClick={() => void switchMode('agent')}>
              开启 Agent 模式
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}

function formatTokenCount(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return '0'
  if (value >= 1000) return `${(value / 1000).toFixed(1)}k`
  return String(Math.round(value))
}

function PetAvatar({
  src,
  zoom = false,
  className,
}: {
  src: string | null
  /** 皮肤缩略图是 3:4 竖图且角色只占中段，放大裁切让人物填满圆形头像 */
  zoom?: boolean
  className?: string
}) {
  if (src) {
    return (
      <span
        className={cn(
          'relative block shrink-0 overflow-hidden rounded-full border border-border bg-secondary/50',
          className,
        )}
      >
        <img
          src={src}
          alt=""
          draggable={false}
          className={cn('size-full object-cover object-center', zoom && 'scale-[1.6]')}
        />
      </span>
    )
  }
  return (
    <span
      className={cn(
        'flex shrink-0 items-center justify-center rounded-full bg-primary/12 text-primary',
        className,
      )}
    >
      <Bot className="size-4" />
    </span>
  )
}

function MessageBubble({
  role,
  content,
  streaming = false,
  avatarUrl = null,
  avatarZoom = false,
  tools,
}: {
  role: 'user' | 'assistant'
  content: string
  streaming?: boolean
  avatarUrl?: string | null
  avatarZoom?: boolean
  tools?: ToolStep[]
}) {
  if (role === 'user') {
    return (
      <div className="ml-auto max-w-[85%] rounded-2xl rounded-br-md bg-primary px-3 py-2 text-[13px] leading-relaxed whitespace-pre-wrap break-words text-primary-foreground select-text">
        {content}
      </div>
    )
  }
  return (
    <div className="flex items-start gap-1.5">
      <PetAvatar src={avatarUrl} zoom={avatarZoom} className="mt-0.5 size-8" />
      <div className="flex min-w-0 max-w-[92%] flex-col items-start gap-1">
        {tools && tools.length > 0 && (
          <div className="flex w-full min-w-[200px] flex-col gap-1">
            {tools.map((step) => (
              <ToolStepCard key={step.callId} step={step} />
            ))}
          </div>
        )}
        {(content || streaming) && (
          <div
            className={cn(
              'min-w-0 max-w-full rounded-2xl rounded-bl-md border border-border bg-secondary/60 px-3 py-2',
              'text-[13px] leading-relaxed whitespace-pre-wrap break-words text-foreground select-text',
            )}
          >
            {content}
            {streaming && <span className="chat-caret" aria-label="正在生成" />}
          </div>
        )}
      </div>
    </div>
  )
}
