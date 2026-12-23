import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import {
  CheckCircle2,
  Copy,
  FlaskConical,
  FolderOpen,
  ImagePlus,
  KeyRound,
  Pencil,
  Plus,
  RotateCcw,
  ShieldCheck,
  Trash2,
  X,
} from 'lucide-react'

import {
  agentOpenWorkspace,
  agentWorkspaceInfo,
  describeError,
  getConfig,
  mcpServerTools,
  patchConfig,
  personaDelete,
  personaList,
  personaSave,
  personaTemplate,
  petAiProfileGet,
  petAiProfileSet,
  petAvatarClear,
  petAvatarSet,
  petInfo,
  petPersonaApply,
  petPersonaGet,
  petPersonaSave,
  pickDirectory,
  pickFile,
  secretDelete,
  secretSet,
  type AgentPermissionMode,
  type AgentWorkspaceInfo,
  type AiConfig,
  type AiProfile,
  type AppConfig,
  type ChatForm,
  type McpServerConfig,
  type PersonaSummary,
  type PetInfo,
} from '@/core/api'
import {
  AGENT_PERMISSION_OPTIONS,
  AI_CONFIG_DEFAULTS,
  AI_CUSTOM_PROVIDER,
  AI_PROFILES_MAX,
  AI_PROVIDER_OPTIONS,
  activeProfile,
  agentPermissionLabel,
  aiLegacyKeySecretName,
  aiProfileKeySecretName,
  applyProfile,
  discoveredModels,
  fetchProviderModels,
  hasProfileKey,
  isFullyOffline,
  isValidBaseUrl,
  makeProfileId,
  MODEL_DISCOVERY_TTL_MS,
  modelsFor,
  normalizeAiConfig,
  normalizeAiProfile,
  normalizeAllowedHosts,
  OLLAMA_DEFAULT_BASE_URL,
  profileById,
  providerLabel,
  resolveAiKeySecretName,
  supportsModelDiscovery,
  testLocalAi,
} from '@/core/ai'
import {
  Alert,
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  LoadingBlock,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingGroup,
  SettingRow,
  Spinner,
  Switch,
  Textarea,
  cn,
} from '@/ui'
import { PageFooter, PageHeader } from '../parts'
import { MemoryPanel } from './ai/MemoryPanel'
import { SkillsPanel } from './ai/SkillsPanel'
import { TasksPanel } from './ai/TasksPanel'
import { UsagePanel } from './ai/UsagePanel'

/**
 * AI（本地轻量伴侣，A0 + A1 + A3）
 *
 * 配置界面：开关、厂商 / 模型 / 自定义端点、本地 Ollama、API Key（DPAPI）与测试连接；
 * A1 增加人格（persona.yaml 选择 / 查看 / 新建 / 编辑 / 删除自定义人格）与聊天窗形态
 * （侧边面板 / 宠物头顶气泡）；A3 增加 Agent 模式：开关（带授权说明确认）、权限模式、
 * 工作目录、允许访问的主机、单轮最大步数与本地记忆开关。真正的对话在聊天窗；默认关闭，
 * 不配置也不会影响桌宠任何既有功能。
 *
 * Key 永远不回显：输入框只写不读，保存后只显示「已保存 / 未保存」徽标。
 * 每个厂商独立存一个密钥（`ai_key_<provider>`），切换厂商不会拿错别人的 Key。
 */

interface TestResult {
  ok: boolean
  message: string
}

/** 厂商模型列表实时刷新状态（docs/05 §28） */
type ModelDiscoveryState =
  | { status: 'idle' }
  | { status: 'loading' }
  | { status: 'done'; count: number; at: number; source: 'cache' | 'network' }
  | { status: 'error'; message: string }

/** 模型列表刷新时间（时:分，本地时区） */
function formatModelListTime(at: number): string {
  try {
    return new Date(at).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })
  } catch {
    return ''
  }
}

/** 人格编辑对话框状态（编辑内置人格时只读，可「复制为新人格」） */
interface PersonaEditorState {
  mode: 'edit' | 'create'
  /** 编辑时是目标 id；新建时是用户填写的 id */
  id: string
  yaml: string
  builtin: boolean
}

/** AI 设置页的分类标签（9 个一级分组：A5 后续增加「技能」管理） */
type AiTabId =
  'model' | 'chat' | 'agent' | 'skills' | 'context' | 'tasks' | 'memory' | 'usage' | 'pet'

const AI_TABS: readonly { id: AiTabId; label: string }[] = [
  { id: 'model', label: '模型与连接' },
  { id: 'chat', label: '人格与聊天' },
  { id: 'agent', label: 'Agent 模式' },
  { id: 'skills', label: '技能' },
  { id: 'context', label: '上下文' },
  { id: 'tasks', label: '定时任务' },
  { id: 'memory', label: '记忆' },
  { id: 'usage', label: '用量与预算' },
  { id: 'pet', label: '宠物数据' },
]

function editingProfileOf(ai: AiConfig, editingId: string): AiProfile {
  return profileById(ai, editingId) ?? activeProfile(ai)
}

export function AiPage() {
  const [ai, setAi] = useState<AiConfig>(AI_CONFIG_DEFAULTS)
  const [loaded, setLoaded] = useState(false)
  /* ---- A6：多 AI 连接（列表 / 编辑 / 密钥状态 / 宠物绑定） ---- */
  const [editingId, setEditingId] = useState('default')
  const [connectionNameDraft, setConnectionNameDraft] = useState('')
  const [keyMap, setKeyMap] = useState<Record<string, boolean>>({})
  const [petProfileId, setPetProfileId] = useState<string | null>(null)
  const [keyInput, setKeyInput] = useState('')
  const [keyBusy, setKeyBusy] = useState(false)
  const [baseUrlDraft, setBaseUrlDraft] = useState('')
  const [modelDraft, setModelDraft] = useState('')
  const [testing, setTesting] = useState(false)
  const [testResult, setTestResult] = useState<TestResult | null>(null)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  /** 当前选中的分类标签 */
  const [tab, setTab] = useState<AiTabId>('model')
  /** 厂商模型列表实时刷新状态（docs/05 §28） */
  const [discovery, setDiscovery] = useState<ModelDiscoveryState>({ status: 'idle' })

  /* ---- A1：人格与聊天形态 ---- */
  const [personas, setPersonas] = useState<PersonaSummary[]>([])
  const [personasLoaded, setPersonasLoaded] = useState(false)
  const [editor, setEditor] = useState<PersonaEditorState | null>(null)
  const [editorError, setEditorError] = useState('')
  const [editorBusy, setEditorBusy] = useState(false)
  const [deleteOpen, setDeleteOpen] = useState(false)

  /* ---- A3：Agent 模式 ---- */
  const [agentInfo, setAgentInfo] = useState<AgentWorkspaceInfo | null>(null)
  const [pet, setPet] = useState<PetInfo | null>(null)
  const [contextBudgetDraft, setContextBudgetDraft] = useState('0')
  const [agentEnableOpen, setAgentEnableOpen] = useState(false)
  const [fullAutoOpen, setFullAutoOpen] = useState(false)
  const [allowAllOpen, setAllowAllOpen] = useState(false)
  const [workspaceBusy, setWorkspaceBusy] = useState(false)
  const [avatarBusy, setAvatarBusy] = useState(false)
  /* ---- A4：MCP 服务（stdio） ---- */
  const [mcpFormOpen, setMcpFormOpen] = useState(false)
  const [mcpId, setMcpId] = useState('')
  const [mcpName, setMcpName] = useState('')
  const [mcpCommand, setMcpCommand] = useState('')
  const [mcpArgs, setMcpArgs] = useState('')
  const [mcpError, setMcpError] = useState('')
  const [mcpTesting, setMcpTesting] = useState<string | null>(null)
  const [mcpProbe, setMcpProbe] = useState<Record<string, { tools?: string[]; error?: string }>>({})

  const aiRef = useRef<AiConfig>(AI_CONFIG_DEFAULTS)
  const editingIdRef = useRef('default')
  const testAbortRef = useRef<AbortController | null>(null)
  /** 工作目录查询序号：只采用最后一次请求的结果，避免慢响应覆盖新状态 */
  const infoSeqRef = useRef(0)
  /** 模型列表刷新序号：切换连接 / 厂商后丢弃旧请求的结果 */
  const discoverySeqRef = useRef(0)

  const refreshAgentInfo = useCallback(async () => {
    const seq = ++infoSeqRef.current
    try {
      const info = await agentWorkspaceInfo()
      if (seq === infoSeqRef.current) setAgentInfo(info)
    } catch {
      if (seq === infoSeqRef.current) setAgentInfo(null)
    }
  }, [])

  const refreshPet = useCallback(async () => {
    try {
      setPet(await petInfo())
    } catch {
      setPet(null)
    }
  }, [])

  const applyAi = useCallback(
    (next: AiConfig) => {
      aiRef.current = next
      setAi(next)
      // 正在编辑的连接被删除时回落到全局默认连接
      let id = editingIdRef.current
      if (!profileById(next, id)) {
        id = next.activeProfileId
        editingIdRef.current = id
        setEditingId(id)
      }
      const profile = profileById(next, id) ?? activeProfile(next)
      setBaseUrlDraft(profile.baseUrl ?? '')
      setModelDraft(profile.model)
      setConnectionNameDraft(profile.name)
      setContextBudgetDraft(String(next.contextBudgetTokens || 0))
      void refreshAgentInfo()
      void refreshPet()
    },
    [refreshAgentInfo, refreshPet],
  )

  const refreshKeyMap = useCallback(async (profiles: AiProfile[]) => {
    const entries = await Promise.all(
      profiles.map(async (profile) => [profile.id, await hasProfileKey(profile)] as const),
    )
    setKeyMap(Object.fromEntries(entries) as Record<string, boolean>)
  }, [])

  const refreshPetProfile = useCallback(async () => {
    try {
      setPetProfileId(await petAiProfileGet())
    } catch {
      setPetProfileId(null)
    }
  }, [])

  useEffect(() => {
    let alive = true
    void (async () => {
      try {
        const cfg = await getConfig()
        if (!alive) return
        const next = normalizeAiConfig(cfg.ai)
        applyAi(next)
        await refreshKeyMap(next.profiles)
        if (alive) setLoaded(true)
      } catch (err) {
        if (!alive) return
        setError(describeError(err))
        setLoaded(true)
      }
    })()
    void refreshPetProfile()

    let unlisten: (() => void) | undefined
    let unlistenPet: (() => void) | undefined
    void listen<AppConfig>('config:changed', ({ payload }) => {
      if (!alive) return
      const next = normalizeAiConfig(payload.ai)
      applyAi(next)
      void refreshKeyMap(next.profiles)
      // 切换皮肤 = 切换当前宠物：宠物绑定的连接 / 工作目录 / 人格一起刷新
      void refreshPetProfile()
      void refreshPet()
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    void listen('pet:changed', () => {
      if (!alive) return
      void refreshPetProfile()
      void refreshPet()
    }).then((fn) => {
      if (alive) unlistenPet = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
      unlistenPet?.()
      testAbortRef.current?.abort()
    }
  }, [applyAi, refreshKeyMap, refreshPetProfile, refreshPet])

  const editProfile = profileById(ai, editingId) ?? activeProfile(ai)
  const editAi = useMemo(() => applyProfile(ai, editProfile.id), [ai, editProfile.id])
  const secretName = aiProfileKeySecretName(editProfile)
  const hasKey = keyMap[editProfile.id] ?? editProfile.localOllama
  const showFreeModel = editAi.localOllama || editAi.provider === AI_CUSTOM_PROVIDER
  /** 当前连接是否支持实时拉取模型列表（自定义 / 本地 Ollama 为手填模型名，不拉） */
  const discoveryTarget = useMemo(
    () =>
      showFreeModel
        ? null
        : {
            provider: editAi.provider,
            baseUrl: editAi.baseUrl ?? null,
          },
    [editAi.baseUrl, editAi.provider, showFreeModel],
  )
  /**
   * 当前厂商 / 端点最近一次实时发现的模型与下拉选项
   *
   * 直接每次渲染现取（O(模型数)，几百条以内）：实时列表写入缓存后（discovery 状态变化）
   * 必须立刻反映到下拉，用 memo 反而要多挂一个仅用于触发重算的依赖。
   */
  const discovered = showFreeModel ? null : discoveredModels(editAi.provider, editAi.baseUrl)
  const modelOptions = showFreeModel ? [] : modelsFor(editAi.provider, editAi.baseUrl)

  /** 向厂商 /models 接口刷新当前编辑连接的模型列表（force=false 时新鲜缓存直接回填） */
  const refreshModels = useCallback(async (force: boolean) => {
    const editing = editingProfileOf(aiRef.current, editingIdRef.current)
    if (editing.localOllama || !supportsModelDiscovery(editing.provider)) return
    const seq = ++discoverySeqRef.current
    const cached = discoveredModels(editing.provider, editing.baseUrl)
    if (!force && cached && Date.now() - cached.at < MODEL_DISCOVERY_TTL_MS) {
      setDiscovery({ status: 'done', count: cached.models.length, at: cached.at, source: 'cache' })
      return
    }
    if (!(await hasProfileKey(editing).catch(() => false))) {
      if (seq !== discoverySeqRef.current) return
      setDiscovery({
        status: 'error',
        message: `还没有保存 ${providerLabel(editing.provider)} 的 API Key，保存后再刷新模型列表`,
      })
      return
    }
    const secret = await resolveAiKeySecretName(editing).catch(() => null)
    if (seq !== discoverySeqRef.current) return
    setDiscovery({ status: 'loading' })
    try {
      const result = await fetchProviderModels({
        provider: editing.provider,
        baseUrl: editing.baseUrl,
        secretName: secret,
      })
      if (seq !== discoverySeqRef.current) return
      setDiscovery({
        status: 'done',
        count: result.models.length,
        at: result.at,
        source: 'network',
      })
    } catch (err) {
      if (seq !== discoverySeqRef.current) return
      setDiscovery({ status: 'error', message: describeError(err) })
    }
  }, [])

  // 进入页面 / 切换连接·厂商·端点 / 保存 Key 后：有缓存先显示，缺缓存或过期则自动后台刷新
  useEffect(() => {
    if (!loaded || !discoveryTarget) {
      discoverySeqRef.current += 1
      setDiscovery({ status: 'idle' })
      return
    }
    const cached = discoveredModels(editAi.provider, editAi.baseUrl)
    const fresh = cached !== null && Date.now() - cached.at < MODEL_DISCOVERY_TTL_MS
    if (fresh && cached) {
      discoverySeqRef.current += 1
      setDiscovery({ status: 'done', count: cached.models.length, at: cached.at, source: 'cache' })
      return
    }
    if (!hasKey) {
      discoverySeqRef.current += 1
      setDiscovery(
        cached
          ? { status: 'done', count: cached.models.length, at: cached.at, source: 'cache' }
          : { status: 'idle' },
      )
      return
    }
    void refreshModels(true)
  }, [loaded, discoveryTarget, editAi.provider, editAi.baseUrl, hasKey, refreshModels])
  const defaultBaseUrl = (() => {
    if (editAi.localOllama) return OLLAMA_DEFAULT_BASE_URL
    if (editAi.provider === AI_CUSTOM_PROVIDER) return ''
    return (
      modelOptions.find((m) => m.id === editAi.model)?.baseUrl ?? modelOptions[0]?.baseUrl ?? ''
    )
  })()

  /** 写入 ai 对象；先归一化再保存，返回值方便后续继续更新 Key 状态 */
  const persist = useCallback(
    async (patch: Partial<AiConfig>, notice?: string): Promise<AiConfig> => {
      const next = normalizeAiConfig({ ...aiRef.current, ...patch })
      applyAi(next)
      setError('')
      if (notice) setHint(notice)
      try {
        await patchConfig({ ai: next })
      } catch (err) {
        setError(describeError(err))
      }
      // 保存完成后再查一次工作目录（配置落库后实际生效路径可能变化）
      void refreshAgentInfo()
      void refreshPet()
      return next
    },
    [applyAi, refreshAgentInfo, refreshPet],
  )

  /** 选中某条连接进行编辑（不改变全局默认 / 宠物绑定） */
  const selectConnection = useCallback((id: string) => {
    const current = aiRef.current
    const profile = profileById(current, id)
    if (!profile) return
    editingIdRef.current = id
    setEditingId(id)
    setBaseUrlDraft(profile.baseUrl ?? '')
    setModelDraft(profile.model)
    setConnectionNameDraft(profile.name)
    setTestResult(null)
    setError('')
    setKeyInput('')
  }, [])

  /** 写入正在编辑的连接（只改 profiles 里的这一条；顶层字段由归一化同步全局默认连接） */
  const persistConnection = useCallback(
    async (patch: Partial<AiProfile>, notice?: string): Promise<AiConfig> => {
      const current = aiRef.current
      const editing = editingProfileOf(current, editingIdRef.current)
      const updated =
        normalizeAiProfile({ ...editing, ...patch }, current.profiles.length) ?? editing
      const profiles = current.profiles.some((item) => item.id === updated.id)
        ? current.profiles.map((item) => (item.id === updated.id ? updated : item))
        : [...current.profiles, updated]
      const next = normalizeAiConfig({ ...current, profiles })
      applyAi(next)
      setError('')
      if (notice) setHint(notice)
      try {
        const saved = await patchConfig({ ai: next })
        applyAi(normalizeAiConfig(saved.ai))
      } catch (err) {
        setError(describeError(err))
      }
      await refreshKeyMap(next.profiles)
      return next
    },
    [applyAi, refreshKeyMap],
  )

  /** 设为全局默认连接（顶层 provider/model/baseUrl/localOllama 随之切换） */
  const setActiveConnection = useCallback(
    async (id: string) => {
      const current = aiRef.current
      const profile = profileById(current, id)
      if (!profile) return
      const next = normalizeAiConfig({ ...current, activeProfileId: id })
      applyAi(next)
      setError('')
      setHint(`全局默认连接已设为「${profile.name}」`)
      try {
        const saved = await patchConfig({ ai: next })
        applyAi(normalizeAiConfig(saved.ai))
      } catch (err) {
        setError(describeError(err))
      }
      await refreshKeyMap(next.profiles)
    },
    [applyAi, refreshKeyMap],
  )

  /** 新建一条空白连接（默认 DeepSeek / deepseek-v4-flash），随后自动进入编辑 */
  const addConnection = useCallback(async () => {
    const current = aiRef.current
    if (current.profiles.length >= AI_PROFILES_MAX) {
      setError(`最多保存 ${AI_PROFILES_MAX} 条连接；请先删除不用的连接`)
      return
    }
    const id = makeProfileId(current.profiles)
    const profile = normalizeAiProfile(
      {
        id,
        name: `新连接 ${current.profiles.length + 1}`,
        provider: AI_CONFIG_DEFAULTS.provider,
        model: AI_CONFIG_DEFAULTS.model,
        baseUrl: null,
        localOllama: false,
      },
      current.profiles.length,
    )
    if (!profile) return
    editingIdRef.current = id
    setEditingId(id)
    const next = await persistConnection(
      { ...profile },
      `已新建连接「${profile.name}」，可在此修改名称与配置`,
    )
    selectConnection(id)
    await refreshKeyMap(next.profiles)
  }, [persistConnection, refreshKeyMap, selectConnection])

  /** 复制一条连接（新的 id / 名称，端点与模型沿用） */
  const duplicateConnection = useCallback(
    async (sourceId: string) => {
      const current = aiRef.current
      const source = profileById(current, sourceId)
      if (!source) return
      if (current.profiles.length >= AI_PROFILES_MAX) {
        setError(`最多保存 ${AI_PROFILES_MAX} 条连接；请先删除不用的连接`)
        return
      }
      const id = makeProfileId(current.profiles)
      const name = `${source.name} 副本`.slice(0, 40)
      const copy = normalizeAiProfile({ ...source, id, name }, current.profiles.length)
      if (!copy) return
      const profiles = [...current.profiles, copy]
      const next = normalizeAiConfig({ ...current, profiles })
      editingIdRef.current = id
      setEditingId(id)
      applyAi(next)
      setError('')
      setHint(`已复制为「${name}」（密钥需单独保存）`)
      try {
        const saved = await patchConfig({ ai: next })
        applyAi(normalizeAiConfig(saved.ai))
      } catch (err) {
        setError(describeError(err))
      }
      selectConnection(id)
      await refreshKeyMap(profiles)
    },
    [applyAi, refreshKeyMap, selectConnection],
  )

  /** 删除一条连接（至少保留一条；删默认则顺延第一条；解除当前宠物绑定；删除该连接密钥） */
  const removeConnection = useCallback(
    async (id: string) => {
      const current = aiRef.current
      if (current.profiles.length <= 1) {
        setError('至少保留一条 AI 连接')
        return
      }
      const target = profileById(current, id)
      if (!target) return
      const profiles = current.profiles.filter((item) => item.id !== id)
      const activeProfileId =
        current.activeProfileId === id ? (profiles[0]?.id ?? 'default') : current.activeProfileId
      const fastProfileId = current.fastProfileId === id ? null : current.fastProfileId
      const next = normalizeAiConfig({ ...current, profiles, activeProfileId, fastProfileId })
      if (editingIdRef.current === id) {
        editingIdRef.current = next.activeProfileId
        setEditingId(next.activeProfileId)
      }
      applyAi(next)
      setError('')
      setHint(`已删除连接「${target.name}」`)
      try {
        const saved = await patchConfig({ ai: next })
        applyAi(normalizeAiConfig(saved.ai))
      } catch (err) {
        setError(describeError(err))
      }
      // 解除当前宠物绑定（如果绑定的正是被删连接）
      if (petProfileId === id) {
        try {
          setPetProfileId(await petAiProfileSet(null))
        } catch {
          setPetProfileId(null)
        }
      }
      const primary = aiProfileKeySecretName(target)
      if (primary) await secretDelete(primary).catch(() => false)
      selectConnection(editingIdRef.current)
      await refreshKeyMap(profiles)
    },
    [applyAi, petProfileId, refreshKeyMap, selectConnection],
  )

  /** 设置当前宠物绑定的默认连接（空 = 跟随全局默认连接） */
  const changePetProfile = useCallback(async (value: string) => {
    const id = value === '__follow__' ? null : value
    setError('')
    try {
      const saved = await petAiProfileSet(id)
      setPetProfileId(saved)
      if (saved) {
        const profile = profileById(aiRef.current, saved)
        setHint(`当前宠物的默认连接已设为「${profile?.name ?? saved}」`)
      } else {
        setHint('当前宠物已改为跟随全局默认连接')
      }
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const toggleEnabled = useCallback(
    async (enabled: boolean) => {
      setTestResult(null)
      await persist(
        { enabled },
        enabled ? 'AI 已启用：聊天窗可以开始对话' : 'AI 已关闭：聊天窗不再发送任何请求',
      )
    },
    [persist],
  )

  /* ---- A3：Agent 模式设置 ---- */

  const persistAgent = useCallback(
    async (patch: Partial<AiConfig['agent']>, notice?: string): Promise<AiConfig> => {
      const next = await persist({ agent: { ...aiRef.current.agent, ...patch } }, notice)
      return next
    },
    [persist],
  )

  const toggleAgentEnabled = useCallback(
    async (enabled: boolean) => {
      if (enabled) {
        void refreshAgentInfo()
        setAgentEnableOpen(true)
        return
      }
      await persistAgent(
        { enabled: false },
        'Agent 模式已关闭：聊天窗回到只聊天模式（下次在聊天窗可重新开启）',
      )
    },
    [persistAgent, refreshAgentInfo],
  )

  const confirmEnableAgent = useCallback(async () => {
    setAgentEnableOpen(false)
    if (!aiRef.current.enabled) {
      // Agent 依赖 AI 总开关；未开启时顺手提示，不擅自打开总开关
      setHint('Agent 模式已允许：请先打开上方「启用本地 AI 助手」并完成配置')
    }
    await persistAgent({ enabled: true }, 'Agent 模式已开启：聊天窗顶部可在「聊天 | Agent」间切换')
  }, [persistAgent])

  const changePermissionMode = useCallback(
    async (mode: AgentPermissionMode) => {
      if (mode === 'full-auto') {
        setFullAutoOpen(true)
        return
      }
      await persistAgent(
        { permissionMode: mode },
        `Agent 权限模式已设为「${agentPermissionLabel(mode)}」`,
      )
    },
    [persistAgent],
  )

  const confirmFullAuto = useCallback(async () => {
    setFullAutoOpen(false)
    await persistAgent(
      { permissionMode: 'full-auto' },
      'Agent 权限模式已设为「完全自动（危险）」：危险操作仍会强制单独确认',
    )
  }, [persistAgent])

  const chooseWorkspace = useCallback(async () => {
    setWorkspaceBusy(true)
    setError('')
    try {
      const picked = await pickDirectory('选择宠物数据目录（工作目录根目录）')
      if (!picked) return
      await persistAgent({ workingDir: picked }, `宠物数据目录已设为 ${picked}`)
    } catch (err) {
      setError(describeError(err))
    } finally {
      setWorkspaceBusy(false)
    }
  }, [persistAgent])

  const resetWorkspace = useCallback(async () => {
    setWorkspaceBusy(true)
    setError('')
    try {
      await persistAgent(
        { workingDir: null },
        '宠物数据目录已恢复默认（文档目录下的 DesktopPetWorkspace）',
      )
    } catch (err) {
      setError(describeError(err))
    } finally {
      setWorkspaceBusy(false)
    }
  }, [persistAgent])

  /* ---- 上下文预算与压缩 ---- */

  const commitContextBudget = useCallback(async () => {
    const raw = contextBudgetDraft.trim()
    const value = raw === '' ? 0 : Number(raw)
    if (!Number.isFinite(value) || value < 0) {
      setError('上下文预算需为不小于 0 的整数（0 表示自动取模型上下文窗口）')
      return
    }
    const budget = Math.min(1_000_000, Math.round(value))
    if (budget === aiRef.current.contextBudgetTokens) {
      setContextBudgetDraft(String(budget))
      return
    }
    await persist(
      { contextBudgetTokens: budget },
      budget > 0
        ? `上下文预算已设为 ${budget} tokens`
        : '上下文预算已设为自动（跟随所选模型的上下文窗口）',
    )
  }, [contextBudgetDraft, persist])

  const changeContextKeepTurns = useCallback(
    async (value: string) => {
      const turns = Number(value)
      if (!Number.isFinite(turns)) return
      await persist({ contextKeepTurns: turns }, `压缩上下文时保留最近 ${Math.round(turns)} 轮对话`)
    },
    [persist],
  )

  /* ---- 聊天头像（A3 后续：按宠物保存） ---- */

  const chooseAvatar = useCallback(async () => {
    setAvatarBusy(true)
    setError('')
    try {
      const picked = await pickFile('选择聊天头像', [
        { name: '图片', extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp'] },
      ])
      if (!picked) return
      const info = await petAvatarSet(picked)
      setPet(info)
      setHint('聊天头像已更换（只作用于当前宠物）')
    } catch (err) {
      setError(describeError(err))
    } finally {
      setAvatarBusy(false)
    }
  }, [])

  const clearAvatar = useCallback(async () => {
    setAvatarBusy(true)
    setError('')
    try {
      const info = await petAvatarClear()
      setPet(info)
      setHint('已恢复使用当前皮肤缩略图作为聊天头像')
    } catch (err) {
      setError(describeError(err))
    } finally {
      setAvatarBusy(false)
    }
  }, [])

  const openWorkspaceFolder = useCallback(async () => {
    try {
      await agentOpenWorkspace()
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const toggleAllowAllHosts = useCallback(
    async (enabled: boolean) => {
      if (enabled) {
        setAllowAllOpen(true)
        return
      }
      await persistAgent(
        { allowAllHosts: false },
        '已恢复白名单模式：http_fetch / render_page 只能访问「允许访问的主机」里的地址',
      )
    },
    [persistAgent],
  )

  const confirmAllowAllHosts = useCallback(async () => {
    setAllowAllOpen(false)
    await persistAgent(
      { allowAllHosts: true },
      '已开启全局联网访问：除黑名单里的主机外，http_fetch / render_page 可以访问任意 HTTPS 主机',
    )
  }, [persistAgent])

  const updateAllowedHosts = useCallback(
    async (list: string[]) => {
      await persistAgent(
        { allowedHosts: list },
        list.length > 0
          ? `已保存 ${list.length} 个允许访问的主机`
          : '已清空白名单（http_fetch / render_page 将全部被拒绝）',
      )
    },
    [persistAgent],
  )

  const updateBlockedHosts = useCallback(
    async (list: string[]) => {
      await persistAgent(
        { blockedHosts: list },
        list.length > 0
          ? `已保存 ${list.length} 个禁止访问的主机`
          : '已清空禁止访问的主机（黑名单不限制任何主机）',
      )
    },
    [persistAgent],
  )

  const changeMaxSteps = useCallback(
    async (value: string) => {
      const steps = Number(value)
      if (!Number.isFinite(steps)) return
      await persistAgent(
        { maxSteps: steps },
        `单轮最多调用工具 ${Math.min(64, Math.max(4, Math.round(steps)))} 步`,
      )
    },
    [persistAgent],
  )

  const toggleMemory = useCallback(
    async (enabled: boolean) => {
      await persistAgent(
        { memoryEnabled: enabled },
        enabled
          ? '本地记忆已启用：Agent 可搜索与写入记忆'
          : '本地记忆已关闭：Agent 不能使用记忆工具',
      )
    },
    [persistAgent],
  )

  /* ---- A4：MCP 服务 ---- */

  const persistMcp = useCallback(
    async (next: McpServerConfig[], notice: string) => {
      await persist({ mcpServers: next }, notice)
    },
    [persist],
  )

  const addMcpServer = useCallback(async () => {
    const name = mcpName.trim()
    const command = mcpCommand.trim()
    if (!command) {
      setMcpError('请填写启动命令（可执行文件名或绝对路径）')
      return
    }
    let id = mcpId.trim().toLowerCase()
    if (!id) id = `mcp-${Date.now().toString(36).slice(-5)}`
    if (!/^[a-z0-9][a-z0-9-]{0,23}$/.test(id) || id.endsWith('-')) {
      setMcpError('标识 id 只能用小写字母、数字与 -（不能以 - 结尾，最长 24 字符）')
      return
    }
    const current = aiRef.current.mcpServers
    if (current.some((server) => server.id === id)) {
      setMcpError(`标识「${id}」已被使用`)
      return
    }
    if (current.length >= 12) {
      setMcpError('最多配置 12 个 MCP 服务')
      return
    }
    const args = mcpArgs.trim() ? mcpArgs.trim().split(/\s+/).slice(0, 16) : []
    const server: McpServerConfig = {
      id,
      name: name || id,
      command,
      args,
      env: {},
      enabled: true,
    }
    setMcpError('')
    await persistMcp(
      [...current, server],
      `已添加 MCP 服务「${server.name}」（${id}）：Agent 下一轮对话起会看到它的工具`,
    )
    setMcpFormOpen(false)
    setMcpId('')
    setMcpName('')
    setMcpCommand('')
    setMcpArgs('')
  }, [mcpArgs, mcpCommand, mcpId, mcpName, persistMcp])

  const toggleMcpServer = useCallback(
    async (id: string, enabled: boolean) => {
      const current = aiRef.current.mcpServers
      await persistMcp(
        current.map((server) => (server.id === id ? { ...server, enabled } : server)),
        enabled ? `已启用 MCP 服务「${id}」` : `已停用 MCP 服务「${id}」`,
      )
    },
    [persistMcp],
  )

  const removeMcpServer = useCallback(
    async (id: string) => {
      const current = aiRef.current.mcpServers
      await persistMcp(
        current.filter((server) => server.id !== id),
        `已删除 MCP 服务「${id}」`,
      )
      setMcpProbe((prev) => {
        const next = { ...prev }
        delete next[id]
        return next
      })
    },
    [persistMcp],
  )

  const testMcpServer = useCallback(async (id: string) => {
    setMcpTesting(id)
    setMcpProbe((prev) => {
      const next = { ...prev }
      delete next[id]
      return next
    })
    try {
      const tools = await mcpServerTools(id)
      setMcpProbe((prev) => ({
        ...prev,
        [id]: { tools: tools.map((tool) => tool.exposedName) },
      }))
    } catch (err) {
      setMcpProbe((prev) => ({ ...prev, [id]: { error: describeError(err) } }))
    } finally {
      setMcpTesting(null)
    }
  }, [])

  const changeProvider = useCallback(
    async (provider: string) => {
      const list = modelsFor(provider)
      const editing = editingProfileOf(aiRef.current, editingIdRef.current)
      const nextModel = list.some((m) => m.id === editing.model)
        ? editing.model
        : (list[0]?.id ?? '')
      setTestResult(null)
      await persistConnection(
        { provider, model: nextModel, baseUrl: null },
        `厂商已切换为 ${providerLabel(provider)}，端点恢复默认`,
      )
    },
    [persistConnection],
  )

  const changeModel = useCallback(
    async (model: string) => {
      setTestResult(null)
      await persistConnection({ model }, `模型已切换为 ${model}`)
    },
    [persistConnection],
  )

  const commitConnectionName = useCallback(async () => {
    const editing = editingProfileOf(aiRef.current, editingIdRef.current)
    const value = connectionNameDraft.trim()
    if (!value) {
      setConnectionNameDraft(editing.name)
      setError('连接名称不能为空')
      return
    }
    if (value === editing.name) {
      setError('')
      return
    }
    await persistConnection({ name: value }, `连接名称已改为「${value}」`)
  }, [connectionNameDraft, persistConnection])

  const commitModelInput = useCallback(async () => {
    const value = modelDraft.trim()
    if (!value) {
      setError('模型名不能为空')
      return
    }
    if (value === editingProfileOf(aiRef.current, editingIdRef.current).model) return
    setTestResult(null)
    await persistConnection({ model: value }, `模型已设为 ${value}`)
  }, [modelDraft, persistConnection])

  const commitBaseUrl = useCallback(async () => {
    const raw = baseUrlDraft.trim()
    const editing = editingProfileOf(aiRef.current, editingIdRef.current)
    if (raw && !isValidBaseUrl(raw)) {
      setError('端点只支持 https；明文 http 仅允许本机 127.0.0.1 / localhost')
      return
    }
    if (!raw && editing.provider === AI_CUSTOM_PROVIDER && !editing.localOllama) {
      setError('自定义端点需要填写 Base URL')
      return
    }
    if ((raw || null) === (editing.baseUrl ?? null)) {
      setError('')
      return
    }
    setTestResult(null)
    await persistConnection({ baseUrl: raw || null }, raw ? '自定义端点已保存' : '已恢复默认端点')
  }, [baseUrlDraft, persistConnection])

  const toggleOllama = useCallback(
    async (enabled: boolean) => {
      setTestResult(null)
      setError('')
      const editing = editingProfileOf(aiRef.current, editingIdRef.current)
      if (enabled) {
        // 云端厂商的模型名（如 deepseek-v4-flash）不是本地 Ollama 模型，别带过去误导用户
        const current = editing.model
        const isCloudModel = modelsFor(editing.provider).some((m) => m.id === current)
        await persistConnection(
          { localOllama: true, baseUrl: null, model: isCloudModel ? '' : current },
          '已启用本地 Ollama：请填写本机已拉取的模型名，不需要 API Key',
        )
        return
      }
      const list = modelsFor(editing.provider)
      const current = editing.model
      const nextModel = list.some((m) => m.id === current) ? current : (list[0]?.id ?? '')
      await persistConnection(
        { localOllama: false, baseUrl: null, model: nextModel },
        '已关闭本地 Ollama，改回厂商 API',
      )
    },
    [persistConnection],
  )

  const saveKey = useCallback(async () => {
    if (!secretName) return
    const value = keyInput.trim()
    if (!value) {
      setError('请输入 API Key')
      return
    }
    setKeyBusy(true)
    setError('')
    try {
      await secretSet(secretName, value)
      setKeyInput('')
      setKeyMap((prev) => ({ ...prev, [editProfile.id]: true }))
      setTestResult(null)
      setHint(
        `${providerLabel(editProfile.provider)} 的 API Key 已加密保存到本机（连接「${editProfile.name}」）`,
      )
    } catch (err) {
      setError(describeError(err))
    } finally {
      setKeyBusy(false)
    }
  }, [editProfile, keyInput, secretName])

  const clearKey = useCallback(async () => {
    if (!secretName) return
    setKeyBusy(true)
    setError('')
    try {
      await secretDelete(secretName)
      // 旧版按厂商存的回退密钥一并清除，否则界面仍显示「已保存」
      await secretDelete(aiLegacyKeySecretName(editProfile.provider)).catch(() => false)
      setKeyMap((prev) => ({ ...prev, [editProfile.id]: false }))
      setKeyInput('')
      setTestResult(null)
      setHint(`已删除连接「${editProfile.name}」保存的 API Key`)
    } catch (err) {
      setError(describeError(err))
    } finally {
      setKeyBusy(false)
    }
  }, [editProfile, secretName])

  const runTest = useCallback(async () => {
    if (testing) return
    setError('')
    setTestResult(null)
    const current = aiRef.current
    const editing = editingProfileOf(current, editingIdRef.current)
    const draftProfile: AiProfile = {
      ...editing,
      baseUrl: baseUrlDraft.trim() || null,
      model: (showFreeModel ? modelDraft.trim() : editing.model) || editing.model,
    }
    const draft = applyProfile(
      normalizeAiConfig({
        ...current,
        profiles: current.profiles.map((item) =>
          item.id === draftProfile.id ? draftProfile : item,
        ),
        activeProfileId: draftProfile.id,
      }),
      draftProfile.id,
    )
    const controller = new AbortController()
    testAbortRef.current = controller
    setTesting(true)
    try {
      const result = await testLocalAi(draft, controller.signal)
      setTestResult({
        ok: true,
        message: `连接成功 · ${result.model} · ${result.latencyMs} ms${
          result.text ? ` · 回复「${result.text.slice(0, 40)}」` : ''
        }`,
      })
    } catch (err) {
      setTestResult({ ok: false, message: describeError(err) })
    } finally {
      if (testAbortRef.current === controller) testAbortRef.current = null
      setTesting(false)
    }
  }, [baseUrlDraft, modelDraft, showFreeModel, testing])

  const resetPage = useCallback(async () => {
    setKeyBusy(true)
    setError('')
    setTestResult(null)
    setAgentEnableOpen(false)
    setFullAutoOpen(false)
    setAllowAllOpen(false)
    setMcpFormOpen(false)
    setMcpError('')
    setMcpProbe({})
    setTab('model')
    try {
      const active = activeProfile(aiRef.current)
      const primary = aiProfileKeySecretName(active)
      if (primary) await secretDelete(primary).catch(() => false)
      await secretDelete(aiLegacyKeySecretName(active.provider)).catch(() => false)
      editingIdRef.current = 'default'
      setEditingId('default')
      await patchConfig({ ai: AI_CONFIG_DEFAULTS })
      applyAi(normalizeAiConfig(AI_CONFIG_DEFAULTS))
      await petPersonaApply('default').catch(() => {})
      await petAiProfileSet(null).catch(() => null)
      setPetProfileId(null)
      void refreshPet()
      setKeyMap({ default: false })
      setKeyInput('')
      setHint('AI 设置已恢复默认并删除当前连接的 API Key')
    } catch (err) {
      setError(describeError(err))
    } finally {
      setKeyBusy(false)
    }
  }, [applyAi, refreshPet])

  const refreshPersonas = useCallback(async (): Promise<PersonaSummary[]> => {
    try {
      const list = await personaList()
      setPersonas(list)
      return list
    } catch (err) {
      setError(describeError(err))
      return []
    } finally {
      setPersonasLoaded(true)
    }
  }, [])

  // 人格列表：进页加载一次（增删改后刷新）
  useEffect(() => {
    void refreshPersonas()
  }, [refreshPersonas])

  const activePersona = useMemo(
    () => personas.find((item) => item.id === ai.persona) ?? null,
    [ai.persona, personas],
  )
  const personaMissing = personasLoaded && personas.length > 0 && !activePersona

  const changePersona = useCallback(
    async (id: string) => {
      const target = personas.find((item) => item.id === id)
      await persist({ persona: id }, `人格已切换为「${target?.name ?? id}」，下一轮对话立即生效`)
      try {
        await petPersonaApply(id)
        void refreshPet()
      } catch (err) {
        setError(`同步当前宠物人格失败：${describeError(err)}`)
      }
    },
    [persist, personas, refreshPet],
  )

  const changeChatForm = useCallback(
    async (form: ChatForm) => {
      await persist(
        { chatForm: form },
        form === 'bubble'
          ? '聊天窗已切换为「宠物头顶气泡」形态'
          : '聊天窗已切换为「侧边面板」形态（400×600）',
      )
    },
    [persist],
  )

  const openEditPersona = useCallback(async () => {
    setEditorError('')
    setError('')
    try {
      // 编辑的是当前宠物文件夹里的 persona.yaml（每只宠物独立的人格）
      const detail = await petPersonaGet()
      setEditor({
        mode: 'edit',
        id: activePersona?.id ?? pet?.petId ?? 'pet',
        yaml: detail.yaml,
        builtin: false,
      })
    } catch (err) {
      setError(`读取人格失败：${describeError(err)}`)
    }
  }, [activePersona?.id, pet?.petId])

  const openCreatePersona = useCallback(async () => {
    setEditorError('')
    setError('')
    try {
      const template = await personaTemplate()
      setEditor({ mode: 'create', id: '', yaml: template, builtin: false })
    } catch (err) {
      setError(`读取模板失败：${describeError(err)}`)
    }
  }, [])

  const savePersonaEditor = useCallback(async () => {
    if (!editor) return
    if (editor.mode === 'edit') {
      setEditorBusy(true)
      setEditorError('')
      try {
        const saved = await petPersonaSave(editor.yaml)
        setEditor(null)
        setHint(`当前宠物的人格「${saved.persona.name}」已保存，下一轮对话生效`)
        void refreshPet()
      } catch (err) {
        setEditorError(describeError(err))
      } finally {
        setEditorBusy(false)
      }
      return
    }
    const id = editor.id.trim()
    if (!id) {
      setEditorError('请填写人格 id（可用中文、小写字母、数字、- 或 _）')
      return
    }
    setEditorBusy(true)
    setEditorError('')
    try {
      const saved = await personaSave(id, editor.yaml)
      setEditor(null)
      await refreshPersonas()
      await persist({ persona: saved.id }, `已创建人格「${saved.persona.name}」并应用到当前宠物`)
      await petPersonaApply(saved.id).catch(() => {})
      void refreshPet()
    } catch (err) {
      setEditorError(describeError(err))
    } finally {
      setEditorBusy(false)
    }
  }, [editor, persist, refreshPersonas, refreshPet])

  const removePersona = useCallback(async () => {
    const target = activePersona
    if (!target || target.builtin) return
    setDeleteOpen(false)
    setError('')
    try {
      await personaDelete(target.id)
      const list = await refreshPersonas()
      const fallback = list.find((item) => item.builtin)?.id ?? 'default'
      await persist(
        { persona: fallback },
        `已删除人格「${target.name}」，切回「${list.find((item) => item.id === fallback)?.name ?? fallback}」`,
      )
      await petPersonaApply(fallback).catch(() => {})
      void refreshPet()
    } catch (err) {
      setError(describeError(err))
    }
  }, [activePersona, persist, refreshPersonas, refreshPet])

  if (!loaded) {
    return (
      <div>
        <PageHeader
          title="AI"
          description="本地轻量伴侣的模型与密钥配置。默认关闭，不配置也能正常使用桌宠。"
        />
        <LoadingBlock text="正在读取 AI 配置…" />
      </div>
    )
  }

  const canTest =
    !testing &&
    modelDraft.trim().length > 0 &&
    (editAi.localOllama || hasKey) &&
    !(editAi.provider === AI_CUSTOM_PROVIDER && !editAi.localOllama && !baseUrlDraft.trim()) &&
    !(
      editAi.localOllama === false &&
      editAi.provider === AI_CUSTOM_PROVIDER &&
      !baseUrlDraft.trim()
    )

  return (
    <div>
      <PageHeader
        title="AI"
        description="本地轻量伴侣的完整配置：模型接入与密钥、人格与聊天外观、Agent 权限与联网访问、上下文压缩，以及每只宠物的独立数据目录。默认关闭，不配置也不影响桌宠其它功能。"
      />

      {error && (
        <Alert variant="danger" className="mb-4">
          {error}
        </Alert>
      )}
      {hint && !error && (
        <Alert variant="success" className="mb-4">
          {hint}
        </Alert>
      )}

      <div
        role="tablist"
        aria-label="AI 设置分类"
        className="mb-6 flex flex-wrap items-center gap-1 rounded-lg border border-border bg-secondary/40 p-1"
      >
        {AI_TABS.map((item) => {
          const active = tab === item.id
          const dot =
            (item.id === 'model' && ai.enabled) || (item.id === 'agent' && ai.agent.enabled)
          return (
            <button
              key={item.id}
              type="button"
              role="tab"
              id={`ai-tab-${item.id}`}
              aria-selected={active}
              aria-controls={`ai-panel-${item.id}`}
              onClick={() => setTab(item.id)}
              className={cn(
                'inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                active
                  ? 'bg-background text-foreground shadow-sm'
                  : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {dot && <span className="size-1.5 rounded-full bg-success" aria-hidden />}
              {item.label}
            </button>
          )
        })}
      </div>

      {tab === 'model' && (
        <div role="tabpanel" id="ai-panel-model" aria-labelledby="ai-tab-model">
          <SettingGroup
            title="模型与连接"
            description="是否启用本地 AI 助手，以及保存的多条 AI 接入连接（厂商 / 模型 / 端点 / 密钥）。全局默认连接用于未单独指定连接的对话；每只宠物、每个聊天会话和定时任务都可以选择其它连接。"
          >
            <SettingRow
              label="启用本地 AI 助手"
              description="关闭时聊天窗只显示配置引导，不发任何请求；现有皮肤、小工具、快捷键等功能不受影响。开启后可纯聊天，也可在聊天窗顶部切换到 Agent 模式（需先在这里配置权限与工作目录）。"
            >
              <Switch
                checked={ai.enabled}
                onCheckedChange={(value) => void toggleEnabled(value)}
                aria-label="启用本地 AI 助手"
              />
            </SettingRow>

            <div className="border-t border-border pt-3">
              <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                <div className="text-xs font-medium text-foreground">
                  AI 连接（{ai.profiles.length} / {AI_PROFILES_MAX}）
                </div>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => void addConnection()}
                  aria-label="新建连接"
                >
                  <Plus className="size-3.5" />
                  新建连接
                </Button>
              </div>
              <div className="space-y-2">
                {ai.profiles.map((profile) => {
                  const isActive = profile.id === ai.activeProfileId
                  const isEditing = profile.id === editProfile.id
                  const isPetBound = profile.id === petProfileId
                  const offline = isFullyOffline(profile)
                  const keyOk = keyMap[profile.id] ?? profile.localOllama
                  return (
                    <div
                      key={profile.id}
                      data-profile-id={profile.id}
                      className={cn(
                        'rounded-md border px-3 py-2.5',
                        isEditing ? 'border-primary/50 bg-primary/5' : 'border-border bg-card',
                      )}
                    >
                      <div className="flex flex-wrap items-start justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="text-[13px] font-medium text-foreground">
                              {profile.name}
                            </span>
                            {isActive && <Badge variant="success">全局默认</Badge>}
                            {isPetBound && <Badge variant="default">当前宠物</Badge>}
                            {offline && <Badge variant="success">完全离线</Badge>}
                            {profile.localOllama ? (
                              <Badge variant="neutral">本地 Ollama</Badge>
                            ) : keyOk ? (
                              <Badge variant="outline">密钥已保存</Badge>
                            ) : (
                              <Badge variant="outline">未保存密钥</Badge>
                            )}
                          </div>
                          <div className="mt-0.5 truncate text-[11px] leading-relaxed text-muted-foreground">
                            {providerLabel(profile.provider)} · {profile.model || '未填模型'}
                            {profile.baseUrl ? ` · ${profile.baseUrl}` : ''}
                          </div>
                        </div>
                        <div className="flex flex-wrap items-center gap-1">
                          <Button
                            variant={isEditing ? 'default' : 'outline'}
                            size="sm"
                            aria-label={`编辑连接 ${profile.name}`}
                            onClick={() => selectConnection(profile.id)}
                          >
                            <Pencil className="size-3" />
                            {isEditing ? '编辑中' : '编辑'}
                          </Button>
                          {!isActive && (
                            <Button
                              variant="outline"
                              size="sm"
                              aria-label={`设为默认 ${profile.name}`}
                              onClick={() => void setActiveConnection(profile.id)}
                            >
                              设为默认
                            </Button>
                          )}
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            title="复制连接"
                            aria-label={`复制连接 ${profile.name}`}
                            onClick={() => void duplicateConnection(profile.id)}
                          >
                            <Copy className="size-3.5" />
                          </Button>
                          <Button
                            variant="ghost"
                            size="icon-sm"
                            title="删除连接"
                            aria-label={`删除连接 ${profile.name}`}
                            disabled={ai.profiles.length <= 1}
                            onClick={() => void removeConnection(profile.id)}
                          >
                            <Trash2 className="size-3.5 text-destructive" />
                          </Button>
                        </div>
                      </div>
                    </div>
                  )
                })}
              </div>
            </div>

            <SettingRow
              label="当前宠物的默认连接"
              description="这只宠物聊天、Agent 与未指定连接的定时任务默认使用哪条连接（定时任务可按任务单独指定；聊天窗顶部还可按会话临时切换）。未绑定时跟随全局默认连接。"
            >
              <Select
                value={petProfileId ?? '__follow__'}
                onValueChange={(value) => void changePetProfile(value)}
              >
                <SelectTrigger className="w-[240px]" aria-label="当前宠物默认连接">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__follow__">跟随全局默认连接</SelectItem>
                  {ai.profiles.map((profile) => (
                    <SelectItem key={profile.id} value={profile.id}>
                      {profile.name}（{profile.model}）
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingRow>
          </SettingGroup>

          <SettingGroup
            title={`编辑连接：${editProfile.name}`}
            description="下面的设置只作用于当前选中的连接；保存后若是全局默认连接，其它窗口会在下一轮对话使用新配置。"
          >
            <SettingRow
              label="连接名称"
              description="用于在连接列表、聊天窗和定时任务里区分不同接入（最多 40 字）。"
            >
              <Input
                value={connectionNameDraft}
                onChange={(event) => setConnectionNameDraft(event.target.value)}
                onBlur={() => void commitConnectionName()}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') event.currentTarget.blur()
                }}
                maxLength={40}
                className="w-[240px]"
                aria-label="连接名称"
                spellCheck={false}
                autoComplete="off"
              />
            </SettingRow>
            <SettingRow
              label={
                <span className="inline-flex items-center gap-1.5">
                  使用本地 Ollama
                  {isFullyOffline(editAi) && <Badge variant="success">完全离线</Badge>}
                </span>
              }
              description={`开启后请求发往本机 Ollama（默认 ${OLLAMA_DEFAULT_BASE_URL}），不需要 API Key，也不会把对话发到外网。需要先在本机安装并启动 Ollama，并拉取对应模型。`}
            >
              <Switch
                checked={editAi.localOllama}
                onCheckedChange={(value) => void toggleOllama(value)}
                aria-label="使用本地 Ollama"
              />
            </SettingRow>
            <SettingRow
              label="厂商"
              description={
                editAi.localOllama
                  ? '本地 Ollama 固定走 OpenAI 兼容接口，此选项目前不生效。'
                  : '列表来自 pi-ai 的模型目录；只列出能用本应用传输层访问的厂商。'
              }
            >
              <Select
                value={editAi.provider}
                disabled={editAi.localOllama}
                onValueChange={(value) => void changeProvider(value)}
              >
                <SelectTrigger className="w-[220px]" aria-label="厂商">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {AI_PROVIDER_OPTIONS.map((option) => (
                    <SelectItem key={option.id} value={option.id}>
                      {option.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingRow>

            {showFreeModel ? (
              <SettingRow
                label="模型名"
                description={
                  editAi.localOllama
                    ? '填写本机 Ollama 里已拉取的模型名，例如 qwen2.5:7b、llama3.1:8b（可用 ollama list 查看）。'
                    : '填写自定义端点上的模型 id，例如 deepseek-chat、gpt-4o-mini。'
                }
              >
                <Input
                  value={modelDraft}
                  onChange={(event) => setModelDraft(event.target.value)}
                  onBlur={() => void commitModelInput()}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter') event.currentTarget.blur()
                  }}
                  placeholder={editAi.localOllama ? 'qwen2.5:7b' : 'deepseek-chat'}
                  className="w-[220px]"
                  spellCheck={false}
                  autoComplete="off"
                />
              </SettingRow>
            ) : (
              <SettingRow
                label="模型"
                description={
                  <>
                    {providerLabel(editAi.provider)} 可用模型共 {modelOptions.length} 个（pi-ai
                    内置目录 + 厂商 /models 实时列表
                    {discovery.status === 'done' && discovered
                      ? `，最近 ${formatModelListTime(discovery.at)} 刷新到 ${discovery.count} 个`
                      : ''}
                    ）。
                    {discovery.status === 'loading' && (
                      <span className="mt-1 block text-muted-foreground">
                        正在向厂商接口获取最新模型列表…
                      </span>
                    )}
                    {discovery.status === 'error' && (
                      <span className="mt-1 block text-destructive">
                        实时列表获取失败：{discovery.message}
                        （仍可选择内置目录里的模型，或稍后点「刷新列表」重试）
                      </span>
                    )}
                  </>
                }
              >
                <div className="flex items-center gap-2">
                  <Select value={editAi.model} onValueChange={(value) => void changeModel(value)}>
                    <SelectTrigger className="w-[220px]" aria-label="模型">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {modelOptions.map((model) => (
                        <SelectItem key={model.id} value={model.id}>
                          {model.name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => void refreshModels(true)}
                    disabled={discovery.status === 'loading'}
                    title="向厂商模型列表接口（/models）拉取最新模型，使用已保存的 API Key"
                    aria-label="刷新模型列表"
                  >
                    <RotateCcw
                      className={discovery.status === 'loading' ? 'animate-spin' : undefined}
                    />
                    刷新列表
                  </Button>
                </div>
              </SettingRow>
            )}

            <SettingRow
              label={editAi.localOllama ? 'Ollama 地址' : '自定义端点（Base URL）'}
              description={
                editAi.localOllama
                  ? `留空使用 ${OLLAMA_DEFAULT_BASE_URL}；也可以填本机其它端口的 OpenAI 兼容地址。明文 http 仅允许 127.0.0.1 / localhost。`
                  : editAi.provider === AI_CUSTOM_PROVIDER
                    ? '必填。OpenAI 兼容端点的 Base URL（如 https://api.example.com/v1），只允许 https 或本机回环 http。'
                    : `留空使用厂商默认${defaultBaseUrl ? `（${defaultBaseUrl}）` : ''}。只允许 https，或本机回环的 http 代理。`
              }
            >
              <Input
                value={baseUrlDraft}
                onChange={(event) => setBaseUrlDraft(event.target.value)}
                onBlur={() => void commitBaseUrl()}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') event.currentTarget.blur()
                }}
                placeholder={
                  editAi.localOllama ? OLLAMA_DEFAULT_BASE_URL : defaultBaseUrl || 'https://…'
                }
                className="w-[260px]"
                spellCheck={false}
                autoComplete="off"
              />
            </SettingRow>
            {isFullyOffline(editAi) && (
              <Alert variant="info">
                当前为<strong>完全离线模式</strong>：模型请求只发往本机 （
                {editAi.localOllama ? editAi.baseUrl || OLLAMA_DEFAULT_BASE_URL : editAi.baseUrl}
                ），不会访问外网； 联网类工具（网页抓取、天气查询、扩展 HTTP 工具与 MCP
                工具）会被禁用。
              </Alert>
            )}
            {editAi.localOllama ? (
              <Alert variant="info">
                当前使用本地 Ollama，不需要 API Key。关闭「使用本地 Ollama」后才会使用厂商 Key。
              </Alert>
            ) : (
              <>
                <SettingRow
                  label={
                    <span className="inline-flex items-center gap-1.5">
                      <KeyRound className="size-3.5 text-muted-foreground" />
                      {providerLabel(editProfile.provider)} API Key
                      {hasKey ? (
                        <Badge variant="success">已保存</Badge>
                      ) : (
                        <Badge variant="outline">未保存</Badge>
                      )}
                    </span>
                  }
                  description={`密钥只以 Windows DPAPI 密文保存在本机（secrets/${secretName ?? 'ai_key_conn_*'}.dpapi），不写进配置文件、不进日志、不会显示回前端；发请求时由后端解密并注入。每条连接单独保存一份（升级前按厂商保存的旧密钥会自动沿用）。`}
                >
                  <div className="flex items-center gap-1.5">
                    <Input
                      type="password"
                      value={keyInput}
                      onChange={(event) => setKeyInput(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === 'Enter') {
                          event.preventDefault()
                          void saveKey()
                        }
                      }}
                      placeholder={hasKey ? '已保存（不回显）' : 'sk-…'}
                      className="w-[190px]"
                      autoComplete="new-password"
                      spellCheck={false}
                      disabled={keyBusy}
                      aria-label={`${providerLabel(editProfile.provider)} API Key`}
                    />
                    <Button
                      size="sm"
                      onClick={() => void saveKey()}
                      disabled={keyBusy || !keyInput.trim()}
                    >
                      {keyBusy ? <Spinner /> : null}
                      保存
                    </Button>
                    {hasKey && (
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        title="清除已保存的 Key"
                        aria-label="清除已保存的 Key"
                        disabled={keyBusy}
                        onClick={() => void clearKey()}
                      >
                        <Trash2 className="size-3.5 text-muted-foreground" />
                      </Button>
                    )}
                  </div>
                </SettingRow>
              </>
            )}
            <SettingRow
              label="测试连接"
              description="发送一个最小请求（最多 16 token）验证 Key、端点与流式通道；结果不写入聊天记录。保存密钥 / 修改模型后请重新测试。"
            >
              <Button
                variant="outline"
                size="sm"
                onClick={() => void runTest()}
                disabled={!canTest}
              >
                {testing ? <Spinner /> : <FlaskConical className="size-3.5" />}
                {testing ? '测试中…' : '测试连接'}
              </Button>
            </SettingRow>
            {testResult && (
              <div className="pt-2">
                <Alert
                  variant={testResult.ok ? 'success' : 'danger'}
                  title={testResult.ok ? '连接正常' : '连接失败'}
                >
                  <span className="flex items-start gap-1.5 select-text break-words">
                    {testResult.ok && (
                      <CheckCircle2 className="mt-0.5 size-3.5 shrink-0 text-success" />
                    )}
                    <span>{testResult.message}</span>
                  </span>
                </Alert>
              </div>
            )}
          </SettingGroup>
        </div>
      )}

      {tab === 'chat' && (
        <div role="tabpanel" id="ai-panel-chat" aria-labelledby="ai-tab-chat">
          <SettingGroup
            title="人格与聊天"
            description="桌宠说话的性格、聊天头像，以及聊天窗的显示形态。"
          >
            <SettingRow
              label="人格"
              description={
                activePersona
                  ? `${activePersona.description || '自定义人格'} · 已复制到当前宠物文件夹的 persona.yaml（每只宠物独立，可在「编辑…」里单独改）。`
                  : '选择桌宠说话的性格；选择后会把人格复制到当前宠物文件夹的 persona.yaml，全局人格库在数据目录 personas/ 下。'
              }
            >
              <div className="flex flex-wrap items-center justify-end gap-1.5">
                <Select
                  value={activePersona ? activePersona.id : ''}
                  onValueChange={(value) => void changePersona(value)}
                >
                  <SelectTrigger className="w-[170px]">
                    <SelectValue placeholder="选择人格" />
                  </SelectTrigger>
                  <SelectContent>
                    {personas.map((item) => (
                      <SelectItem key={item.id} value={item.id}>
                        {item.name}
                        {item.builtin ? '（内置）' : ''}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                <Button size="sm" variant="outline" onClick={() => void openEditPersona()}>
                  <Pencil className="size-3.5" />
                  编辑…
                </Button>
                <Button size="sm" variant="outline" onClick={() => void openCreatePersona()}>
                  <Plus className="size-3.5" />
                  新建…
                </Button>
                {activePersona && !activePersona.builtin && (
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    title="删除当前自定义人格"
                    aria-label="删除当前自定义人格"
                    onClick={() => setDeleteOpen(true)}
                  >
                    <Trash2 className="size-3.5 text-muted-foreground" />
                  </Button>
                )}
              </div>
            </SettingRow>
            {personaMissing && (
              <div className="pt-2">
                <Alert
                  variant="warning"
                  title="当前人格不存在"
                  action={
                    <Button
                      size="sm"
                      variant="outline"
                      onClick={() => void changePersona('default')}
                    >
                      改用默认人格
                    </Button>
                  }
                >
                  配置里选的人格「{ai.persona}
                  」在数据目录里找不到对应文件，对话会退回默认人格。可以改选其它人格或改用默认。
                </Alert>
              </div>
            )}
            <SettingRow
              label="聊天头像"
              description={
                pet?.avatarPath
                  ? `当前使用自定义头像（${pet.avatarPath}）。头像只作用于当前宠物，保存在宠物文件夹的 avatar.* 里。`
                  : '默认使用当前皮肤缩略图（3:4 竖图里人物偏小，聊天窗会放大裁切填满圆形头像）；也可以选一张本地图片（png / jpg / webp / gif / bmp，≤5 MB），只作用于当前宠物。'
              }
            >
              <div className="flex flex-wrap items-center justify-end gap-1.5">
                {pet?.avatarPath && (
                  <span className="block size-9 shrink-0 overflow-hidden rounded-full border border-border bg-secondary/50">
                    <img
                      src={convertFileSrc(pet.avatarPath)}
                      alt=""
                      draggable={false}
                      className="size-full object-cover object-center"
                    />
                  </span>
                )}
                <Button
                  size="sm"
                  variant="outline"
                  disabled={avatarBusy}
                  onClick={() => void chooseAvatar()}
                >
                  <ImagePlus className="size-3.5" />
                  选择图片…
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={avatarBusy || !pet?.avatarPath}
                  onClick={() => void clearAvatar()}
                >
                  <RotateCcw className="size-3.5" />
                  用皮肤缩略图
                </Button>
              </div>
            </SettingRow>
            <SettingRow
              label="聊天窗形态"
              description={
                ai.chatForm === 'bubble'
                  ? '宠物头顶气泡：宽 340，高随内容自适应（最高 420），双击宠物或托盘打开时贴在头顶，上方放不下自动翻到脚下。'
                  : '侧边面板：标准 400×600 独立窗，可拖动摆放。'
              }
            >
              <Select
                value={ai.chatForm}
                onValueChange={(value) => void changeChatForm(value as ChatForm)}
              >
                <SelectTrigger className="w-[170px]">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="panel">侧边面板（400×600）</SelectItem>
                  <SelectItem value="bubble">宠物头顶气泡</SelectItem>
                </SelectContent>
              </Select>
            </SettingRow>
          </SettingGroup>
        </div>
      )}

      {tab === 'agent' && (
        <div role="tabpanel" id="ai-panel-agent" aria-labelledby="ai-tab-agent">
          <SettingGroup
            title="Agent 模式"
            description="是否允许 Agent 调用工具、写操作确认策略、单轮步数上限、本地记忆与联网访问范围。"
          >
            <SettingRow
              label={
                <span className="inline-flex items-center gap-1.5">
                  <ShieldCheck className="size-3.5 text-muted-foreground" />
                  Agent 模式
                  {ai.agent.enabled ? (
                    <Badge variant="success">已开启</Badge>
                  ) : (
                    <Badge variant="outline">未开启</Badge>
                  )}
                </span>
              }
              description="开启后聊天窗顶部可切到「Agent」，让桌宠调用文件、命令、联网等工具多步完成任务。首次开启会说明授权范围；聊天窗里也会再次确认。关闭后聊天窗只剩纯聊天与少量安全工具。"
            >
              <Switch
                checked={ai.agent.enabled}
                onCheckedChange={(value) => void toggleAgentEnabled(value)}
                aria-label="Agent 模式"
              />
            </SettingRow>

            <SettingRow
              label="权限模式"
              description="决定哪些工具调用需要弹窗确认。无论哪种模式，危险操作都强制单独确认且不支持「本次会话允许」。"
            >
              <Select
                value={ai.agent.permissionMode}
                onValueChange={(value) => void changePermissionMode(value as AgentPermissionMode)}
              >
                <SelectTrigger className="w-[220px]" aria-label="Agent 权限模式">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {AGENT_PERMISSION_OPTIONS.map((option) => (
                    <SelectItem key={option.id} value={option.id}>
                      {option.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingRow>
            <div className="px-1 pb-2 text-[11px] leading-relaxed text-muted-foreground">
              {
                AGENT_PERMISSION_OPTIONS.find((item) => item.id === ai.agent.permissionMode)
                  ?.description
              }
            </div>
            {ai.agent.permissionMode === 'full-auto' && (
              <div className="pb-2">
                <Alert variant="danger" className="py-2 text-[11px]">
                  完全自动模式已开启：非危险的写操作、命令和联网请求不再询问，模型会直接读写当前宠物文件夹内文件并执行程序。
                  危险操作（递归删除、格式化、系统目录写入、git 破坏性操作等）仍会强制单独确认。
                </Alert>
              </div>
            )}

            <SettingRow
              label="单轮最大步数"
              description="一轮对话里 Agent 最多调用多少次工具；用完后再调用会被拒绝，需要你让它继续。范围 4–64，默认 24。"
            >
              <Select
                value={String(ai.agent.maxSteps)}
                onValueChange={(value) => void changeMaxSteps(value)}
              >
                <SelectTrigger className="w-[140px]" aria-label="单轮最大步数">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {[8, 12, 16, 24, 32, 48, 64].map((steps) => (
                    <SelectItem key={steps} value={String(steps)}>
                      {steps} 步{steps === 24 ? '（默认）' : ''}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingRow>

            <SettingRow
              label="启用本地记忆"
              description="允许 Agent 用 memory_write / memory_search 记住你的偏好与重要信息（存在本地 SQLite 的 memories 表，按 global / workspace / session 区分）。关闭后记忆工具会被拒绝。"
            >
              <Switch
                checked={ai.agent.memoryEnabled}
                onCheckedChange={(value) => void toggleMemory(value)}
                aria-label="启用本地记忆"
              />
            </SettingRow>

            <div className="px-1 pt-2 text-xs font-medium text-foreground">联网访问</div>
            <SettingRow
              label={
                <span className="inline-flex items-center gap-1.5">
                  允许访问任意主机（全局联网）
                  {ai.agent.allowAllHosts ? (
                    <Badge variant="default">已开启</Badge>
                  ) : (
                    <Badge variant="outline">白名单模式</Badge>
                  )}
                </span>
              }
              description="关闭时 http_fetch / render_page 只能访问下方白名单里的主机；开启后改用黑名单，除黑名单外任意 HTTPS 主机均可访问。仅支持 443 端口；http_fetch 不跟随重定向，render_page 由本机无头浏览器渲染。"
            >
              <Switch
                checked={ai.agent.allowAllHosts}
                onCheckedChange={(value) => void toggleAllowAllHosts(value)}
                aria-label="允许访问任意主机"
              />
            </SettingRow>
            {ai.agent.allowAllHosts && (
              <div className="px-1 pb-2">
                <Alert variant="danger" className="py-2 text-[11px]">
                  全局联网已开启：Agent 可以抓取 / 渲染任意 HTTPS
                  网页，仅受下方黑名单限制。请只在信任当前任务时使用，并留意提示词注入风险。
                </Alert>
              </div>
            )}

            <SettingRow
              label="允许访问的主机（白名单）"
              description={
                ai.agent.allowAllHosts
                  ? '仅在关闭「允许访问任意主机」时生效；当前全局联网已开启，白名单暂不生效（条目会保留）。'
                  : 'http_fetch / render_page 只能访问这里列出的 HTTPS 主机（精确域名，或用 *.example.com 匹配子域），最多 32 个。留空表示禁止联网抓取。'
              }
            >
              <HostsEditor
                hosts={ai.agent.allowedHosts}
                ariaLabel="允许访问的主机"
                placeholder="api.example.com 或 *.open-meteo.com"
                onChange={(list) => void updateAllowedHosts(list)}
              />
            </SettingRow>

            <SettingRow
              label="禁止访问的主机（黑名单）"
              description="仅在开启「允许访问任意主机」时生效：命中的主机一律拒绝（精确域名或 *.example.com 匹配子域），最多 32 个；黑名单之外的主机均可访问。"
            >
              <HostsEditor
                hosts={ai.agent.blockedHosts}
                ariaLabel="禁止访问的主机"
                placeholder="tracker.example.com 或 *.ads.example.com"
                tone="block"
                onChange={(list) => void updateBlockedHosts(list)}
              />
            </SettingRow>

            <div className="px-1 pt-2 text-xs font-medium text-foreground">MCP 服务（stdio）</div>
            <div className="px-1 pb-2 text-[11px] leading-relaxed text-muted-foreground">
              配置本机 MCP 服务器后，它们提供的工具会自动进入 Agent 工具表（工具名以 mcp_
              开头，调用前同样按权限确认）。命令直接启动、不经过
              shell；每次列工具或调用时按需启动、用完退出，服务响应超时 20 秒。
            </div>
            {ai.mcpServers.length === 0 ? (
              <div className="px-1 pb-2 text-[11px] text-muted-foreground">
                还没有配置 MCP 服务。
              </div>
            ) : (
              <ul className="space-y-2 px-1 pb-3">
                {ai.mcpServers.map((server) => {
                  const probe = mcpProbe[server.id]
                  return (
                    <li
                      key={server.id}
                      className="rounded-lg border border-border bg-card px-3 py-2"
                    >
                      <div className="flex items-start justify-between gap-2">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="text-xs font-medium text-foreground">
                              {server.name}
                            </span>
                            <Badge variant="outline">{server.id}</Badge>
                            {!server.enabled && <Badge variant="warning">已停用</Badge>}
                          </div>
                          <p className="mt-1 font-mono text-[11px] leading-relaxed break-all text-muted-foreground">
                            {[server.command, ...server.args].join(' ')}
                          </p>
                          {probe?.tools && (
                            <p
                              className="mt-1 text-[11px] leading-relaxed text-success"
                              role="status"
                            >
                              发现 {probe.tools.length} 个工具：
                              {probe.tools.slice(0, 8).join('、')}
                              {probe.tools.length > 8 ? ' …' : ''}
                            </p>
                          )}
                          {probe?.error && (
                            <p
                              className="mt-1 text-[11px] leading-relaxed text-destructive"
                              role="alert"
                            >
                              测试失败：{probe.error}
                            </p>
                          )}
                        </div>
                        <div className="flex shrink-0 items-center gap-1">
                          <Button
                            size="sm"
                            variant="outline"
                            disabled={mcpTesting === server.id}
                            onClick={() => void testMcpServer(server.id)}
                          >
                            {mcpTesting === server.id ? '测试中…' : '测试'}
                          </Button>
                          <Switch
                            checked={server.enabled}
                            onCheckedChange={(value) => void toggleMcpServer(server.id, value)}
                            aria-label={`启用 MCP 服务 ${server.name}`}
                          />
                          <Button
                            size="icon-sm"
                            variant="ghost"
                            title="删除 MCP 服务"
                            aria-label={`删除 MCP 服务 ${server.name}`}
                            onClick={() => void removeMcpServer(server.id)}
                          >
                            <Trash2 className="size-3.5 text-muted-foreground" />
                          </Button>
                        </div>
                      </div>
                    </li>
                  )
                })}
              </ul>
            )}
            {mcpFormOpen ? (
              <div className="mx-1 mb-3 space-y-2 rounded-lg border border-border bg-secondary/30 p-3">
                <div className="grid grid-cols-2 gap-2">
                  <label className="flex flex-col gap-1 text-[11px] text-muted-foreground">
                    标识 id（小写字母 / 数字 / -，可留空自动生成）
                    <Input
                      value={mcpId}
                      onChange={(event) => setMcpId(event.target.value)}
                      placeholder="例如 filesystem"
                      className="h-8"
                      spellCheck={false}
                      autoComplete="off"
                      aria-label="MCP 服务标识"
                    />
                  </label>
                  <label className="flex flex-col gap-1 text-[11px] text-muted-foreground">
                    显示名
                    <Input
                      value={mcpName}
                      onChange={(event) => setMcpName(event.target.value)}
                      placeholder="例如 文件系统"
                      className="h-8"
                      spellCheck={false}
                      autoComplete="off"
                      aria-label="MCP 服务名称"
                    />
                  </label>
                </div>
                <label className="flex flex-col gap-1 text-[11px] text-muted-foreground">
                  启动命令（可执行文件名或绝对路径，不经 shell）
                  <Input
                    value={mcpCommand}
                    onChange={(event) => setMcpCommand(event.target.value)}
                    placeholder="npx / node / C:\\Tools\\mcp.exe"
                    className="h-8"
                    spellCheck={false}
                    autoComplete="off"
                    aria-label="MCP 启动命令"
                  />
                </label>
                <label className="flex flex-col gap-1 text-[11px] text-muted-foreground">
                  参数（空格分隔，最多 16 个）
                  <Input
                    value={mcpArgs}
                    onChange={(event) => setMcpArgs(event.target.value)}
                    placeholder="-y @modelcontextprotocol/server-filesystem C:\\Notes"
                    className="h-8"
                    spellCheck={false}
                    autoComplete="off"
                    aria-label="MCP 启动参数"
                  />
                </label>
                {mcpError && (
                  <p className="text-[11px] text-destructive" role="alert">
                    {mcpError}
                  </p>
                )}
                <div className="flex justify-end gap-1.5">
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => {
                      setMcpFormOpen(false)
                      setMcpError('')
                    }}
                  >
                    取消
                  </Button>
                  <Button size="sm" onClick={() => void addMcpServer()}>
                    保存服务
                  </Button>
                </div>
              </div>
            ) : (
              <div className="px-1 pb-3">
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    setMcpFormOpen(true)
                    setMcpError('')
                  }}
                >
                  <Plus className="size-3.5" />
                  添加 MCP 服务
                </Button>
              </div>
            )}

            <div className="pt-1">
              <Alert variant="info" className="text-[11px]">
                工具执行、权限裁决、审批与审计全部在 Rust
                后端完成：审批窗口与扩展权限共用同一个窗口（中风险可选「本次会话允许」，只存内存；高风险每次单独确认）。
                危险操作包括递归删除、格式化 / 分区 / 磁盘写入、系统目录写入、结束进程、改注册表 /
                服务 / 计划任务，以及 git reset --hard、push --force、branch -D 等破坏性操作。
              </Alert>
            </div>
          </SettingGroup>
        </div>
      )}

      {tab === 'skills' && <SkillsPanel />}

      {tab === 'context' && (
        <div role="tabpanel" id="ai-panel-context" aria-labelledby="ai-tab-context">
          <SettingGroup
            title="上下文"
            description="聊天模式与 Agent 模式共用：控制每轮发给模型的上下文预算，以及超预算时的自动压缩策略。"
          >
            <SettingRow
              label="上下文预算（tokens）"
              description="每一轮发给模型的上下文上限（含系统提示词、工具定义与历史）。0 = 自动取所选模型的上下文窗口（如 DeepSeek 128K）；自定义端点 / Ollama 的元数据按 128K 兜底，小窗口模型可在这里手动填小。可用预算会先扣除 4096 预留输出 token。"
            >
              <Input
                value={contextBudgetDraft}
                onChange={(event) => setContextBudgetDraft(event.target.value)}
                onBlur={() => void commitContextBudget()}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') event.currentTarget.blur()
                }}
                inputMode="numeric"
                placeholder="0 = 自动"
                className="w-[140px]"
                spellCheck={false}
                autoComplete="off"
                aria-label="上下文预算"
              />
            </SettingRow>
            <SettingRow
              label="压缩时保留最近轮数"
              description="估算 token 超过可用预算的 75% 时，会自动把更早的对话合并成摘要（写入该宠物的 data.db），只保留最近 N 轮原文。摘要失败时退化为直接丢弃较早轮次。聊天窗底部会显示上下文占用，顶部可手动「压缩上下文」。"
            >
              <Select
                value={String(ai.contextKeepTurns)}
                onValueChange={(value) => void changeContextKeepTurns(value)}
              >
                <SelectTrigger className="w-[140px]" aria-label="上下文保留轮数">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {[2, 4, 6, 8, 12, 16, 24].map((turns) => (
                    <SelectItem key={turns} value={String(turns)}>
                      {turns} 轮{turns === 6 ? '（默认）' : ''}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </SettingRow>
          </SettingGroup>
        </div>
      )}

      {tab === 'tasks' && <TasksPanel />}

      {tab === 'memory' && <MemoryPanel />}

      {tab === 'usage' && <UsagePanel />}

      {tab === 'pet' && (
        <div role="tabpanel" id="ai-panel-pet" aria-labelledby="ai-tab-pet">
          <SettingGroup
            title="宠物数据"
            description="每只宠物（当前皮肤）一个独立文件夹：数据根目录下 pets/<petId>/ 保存 workspace、persona.yaml、skills、data.db 与可选头像；旧版默认目录里的文件首次会迁移到当前宠物 workspace 内。"
          >
            <SettingRow
              label="宠物数据目录（根目录）"
              description="Agent 只能读写、搜索与执行当前宠物 workspace 内的内容；data.db 存该宠物的会话与记忆，persona.yaml 是人格，skills/ 是单独设置的技能。默认根目录在文档目录下的 DesktopPetWorkspace，需要时会自动创建。"
            >
              <div className="flex flex-wrap items-center justify-end gap-1.5">
                <span
                  className="max-w-[280px] truncate rounded-md border border-border bg-secondary/40 px-2 py-1 font-mono text-[11px] text-foreground"
                  title={agentInfo?.root ?? ai.agent.workingDir ?? ''}
                >
                  {agentInfo?.root ?? ai.agent.workingDir ?? '默认宠物数据目录'}
                </span>
                {agentInfo && (
                  <Badge variant={agentInfo.isDefault ? 'outline' : 'default'}>
                    {agentInfo.isDefault ? '默认' : '自定义'}
                  </Badge>
                )}
              </div>
            </SettingRow>
            {agentInfo && (
              <div className="px-1 pb-2 text-[11px] leading-relaxed break-all text-muted-foreground">
                当前宠物：{agentInfo.petId || 'default'} · 工作目录：{agentInfo.path}
              </div>
            )}
            <div className="flex flex-wrap items-center gap-1.5 px-1 pb-3">
              <Button
                size="sm"
                variant="outline"
                disabled={workspaceBusy}
                onClick={() => void chooseWorkspace()}
              >
                <FolderOpen className="size-3.5" />
                选择目录…
              </Button>
              <Button
                size="sm"
                variant="outline"
                disabled={workspaceBusy}
                onClick={() => void openWorkspaceFolder()}
              >
                打开工作目录
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={workspaceBusy || !ai.agent.workingDir}
                aria-label="恢复默认工作目录"
                onClick={() => void resetWorkspace()}
              >
                <RotateCcw className="size-3.5" />
                恢复默认
              </Button>
            </div>
          </SettingGroup>
        </div>
      )}

      <Alert variant="info" title="隐私与本地边界">
        API Key 只以 DPAPI 密文保存在本机；聊天内容只会发送给你在「厂商 / 端点」里配置的模型服务。
        Agent 模式的工具在本地 Rust 侧执行：文件限制在当前宠物文件夹内（默认工作目录
        workspace）、命令限制在工作目录内，联网抓取默认只允许白名单里的 HTTPS
        主机（可在上方开启全局联网并设置黑名单）。日志只记录错误摘要、工具名与脱敏参数，不记录对话正文、API
        Key 或请求头。关闭 AI 开关后聊天窗不会发起任何网络请求。
      </Alert>

      <PageFooter
        items={[
          'AI 开关 → 关闭',
          '厂商 / 模型 / 端点 → 默认（DeepSeek · deepseek-v4-flash）',
          '关闭本地 Ollama',
          '人格 → 贴心小助手（内置默认并应用当前宠物），聊天窗形态 → 侧边面板',
          '上下文预算 → 0（自动）；压缩保留轮数 → 6 轮',
          'Agent 模式 → 关闭；权限 → 每次操作都确认；宠物数据目录 → 默认；全局联网关闭、白/黑名单清空；最大步数 → 24；本地记忆 → 开；MCP 服务清空',
          '删除当前厂商已保存的 API Key',
        ]}
        onReset={() => void resetPage()}
        notice="所有改动即时生效并自动保存；保存 API Key 需点「保存」按钮。"
      />

      {/* 人格编辑对话框（YAML 原文；内置人格只读，可复制为自定义） */}
      <Dialog
        open={editor !== null}
        onOpenChange={(open) => {
          if (!open) {
            setEditor(null)
            setEditorError('')
          }
        }}
      >
        <DialogContent className="max-w-[580px]">
          <DialogHeader>
            <DialogTitle>
              {editor?.mode === 'create'
                ? '新建人格'
                : `人格 · ${activePersona?.name ?? editor?.id ?? ''}`}
            </DialogTitle>
            <DialogDescription>
              {editor?.builtin
                ? '内置人格为只读。可以「复制为新人格」后修改，或直接新建。'
                : '编辑的是当前宠物文件夹里的 persona.yaml（只影响这一只宠物）；保存后下一轮对话立即生效。'}
            </DialogDescription>
          </DialogHeader>
          {editor?.mode === 'create' && (
            <div className="mb-3 flex items-center gap-2">
              <span className="shrink-0 text-xs text-muted-foreground">人格 id</span>
              <Input
                value={editor.id}
                onChange={(event) =>
                  setEditor((prev) => (prev ? { ...prev, id: event.target.value } : prev))
                }
                placeholder="例如 大肥鱼 / my-pet"
                className="w-[200px]"
                spellCheck={false}
                autoComplete="off"
                aria-label="人格 id"
              />
              <span className="text-[11px] text-muted-foreground">
                中文 / 小写字母 / 数字 / - / _，1–32 字符；也是文件名，显示名写 YAML 里的 name
              </span>
            </div>
          )}
          <Textarea
            value={editor?.yaml ?? ''}
            onChange={(event) =>
              setEditor((prev) => (prev ? { ...prev, yaml: event.target.value } : prev))
            }
            readOnly={editor?.builtin === true}
            spellCheck={false}
            aria-label="人格 YAML"
            className="h-[300px] min-h-[240px] resize-none font-mono text-xs leading-relaxed"
          />
          {editorError && (
            <Alert variant="danger" className="mt-3">
              {editorError}
            </Alert>
          )}
          <DialogFooter>
            {editor?.builtin && (
              <Button
                variant="outline"
                size="sm"
                onClick={() =>
                  setEditor((prev) =>
                    prev ? { mode: 'create', id: '', yaml: prev.yaml, builtin: false } : prev,
                  )
                }
              >
                复制为新人格
              </Button>
            )}
            <Button variant="ghost" size="sm" onClick={() => setEditor(null)}>
              取消
            </Button>
            {!editor?.builtin && (
              <Button size="sm" onClick={() => void savePersonaEditor()} disabled={editorBusy}>
                {editorBusy ? <Spinner /> : null}
                保存人格
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 开启 Agent 模式的授权范围确认 */}
      <Dialog open={agentEnableOpen} onOpenChange={setAgentEnableOpen}>
        <DialogContent className="max-w-[420px]">
          <DialogHeader>
            <DialogTitle>开启 Agent 模式？</DialogTitle>
            <DialogDescription>
              开启后聊天窗顶部可切到「Agent」，桌宠会调用工具多步完成任务；所有工具执行、权限裁决与审批都由本地后端负责。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-2 text-xs leading-relaxed text-foreground">
            <ul className="list-disc space-y-1 pl-4 text-muted-foreground">
              <li>
                读写、编辑、搜索当前宠物文件夹内的文件（默认工作目录 workspace，可用 ../skills/...
                访问自己的技能目录，不能越出宠物文件夹）
              </li>
              <li>在工作目录内执行程序（参数列表，不经命令行外壳，15 秒超时）</li>
              <li>
                {ai.agent.allowAllHosts
                  ? `抓取任意 HTTPS 网页（全局联网已开启；禁止：${
                      ai.agent.blockedHosts.length > 0 ? ai.agent.blockedHosts.join('、') : '无'
                    }）`
                  : `抓取白名单内的 HTTPS 网页（当前允许主机：${
                      ai.agent.allowedHosts.length > 0 ? ai.agent.allowedHosts.join('、') : '未配置'
                    }）`}
              </li>
              <li>
                切换皮肤、打开快捷通道条目、调用宠物说话 / 表演与本地记忆（当前
                {ai.agent.memoryEnabled ? '已启用' : '已关闭'}）
              </li>
            </ul>
            <Alert variant="info" className="text-[11px]">
              <p>
                当前权限模式：<strong>{agentPermissionLabel(ai.agent.permissionMode)}</strong>。
                写操作与危险操作会弹出确认窗口；递归删除、格式化、系统目录写入、git
                破坏性操作等危险操作无论哪种模式都必须单独确认。
              </p>
            </Alert>
            <p className="text-[11px] break-all text-muted-foreground">
              工作目录：
              {agentInfo?.path ?? ai.agent.workingDir ?? '默认工作目录 DesktopPetWorkspace'}
            </p>
          </div>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setAgentEnableOpen(false)}>
              取消
            </Button>
            <Button size="sm" onClick={() => void confirmEnableAgent()}>
              确认开启
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 切换到「完全自动」的二次确认 */}
      <Dialog open={fullAutoOpen} onOpenChange={setFullAutoOpen}>
        <DialogContent className="max-w-[420px]">
          <DialogHeader>
            <DialogTitle>切换到「完全自动（危险）」？</DialogTitle>
            <DialogDescription>
              除危险操作外，Agent 的写文件、执行命令和联网抓取将不再弹窗询问，会直接执行。
            </DialogDescription>
          </DialogHeader>
          <Alert variant="danger" className="text-[11px]">
            只有在你信任当前任务时再开启：模型可能修改当前宠物文件夹内的文件或运行程序。危险操作（递归删除、格式化、系统目录写入、结束进程、git
            破坏性操作等）仍会强制单独确认，且不支持「本次会话允许」。
          </Alert>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setFullAutoOpen(false)}>
              取消
            </Button>
            <Button variant="destructive" size="sm" onClick={() => void confirmFullAuto()}>
              开启完全自动
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 开启全局联网访问的二次确认 */}
      <Dialog open={allowAllOpen} onOpenChange={setAllowAllOpen}>
        <DialogContent className="max-w-[420px]">
          <DialogHeader>
            <DialogTitle>开启全局联网访问？</DialogTitle>
            <DialogDescription>
              开启后 http_fetch / render_page 可以抓取任意 HTTPS
              主机，不再受白名单限制，只受黑名单约束。
            </DialogDescription>
          </DialogHeader>
          <Alert variant="danger" className="text-[11px]">
            Agent
            能把抓回来的网页内容交给模型；访问不可信页面可能带来提示词注入风险。建议在需要时临时开启，用完关回白名单模式。
          </Alert>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setAllowAllOpen(false)}>
              取消
            </Button>
            <Button variant="destructive" size="sm" onClick={() => void confirmAllowAllHosts()}>
              开启全局访问
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 删除自定义人格确认 */}
      <Dialog open={deleteOpen} onOpenChange={setDeleteOpen}>
        <DialogContent className="max-w-[420px]">
          <DialogHeader>
            <DialogTitle>删除人格「{activePersona?.name}」？</DialogTitle>
            <DialogDescription>
              会删除数据目录里的 personas/{activePersona?.id}
              .yaml，并切回内置默认人格。对话历史不受影响。
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setDeleteOpen(false)}>
              取消
            </Button>
            <Button variant="destructive" size="sm" onClick={() => void removePersona()}>
              删除
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}

/** 主机模式列表编辑器（chip/tag）：输入 + 添加 / Enter，逐条删除，非法格式就地提示 */
function HostsEditor({
  hosts,
  ariaLabel,
  placeholder,
  tone,
  onChange,
}: {
  hosts: string[]
  ariaLabel: string
  placeholder: string
  tone?: 'block'
  onChange: (next: string[]) => void
}) {
  const [draft, setDraft] = useState('')
  const [error, setError] = useState('')

  const add = (): void => {
    const tokens = draft
      .split(/[\s,，]+/)
      .map((item) => item.trim())
      .filter(Boolean)
    if (tokens.length === 0) return
    const bad: string[] = []
    const next = [...hosts]
    for (const token of tokens) {
      const normalized = normalizeAllowedHosts([token])[0]
      if (!normalized || (normalized.includes('*') && !normalized.startsWith('*.'))) {
        bad.push(token)
        continue
      }
      if (!next.includes(normalized)) {
        if (next.length >= 32) {
          setError('最多 32 个主机，请先移除不用的')
          return
        }
        next.push(normalized)
      }
    }
    if (bad.length > 0) {
      setError(`格式不合法：${bad.join('、')}（支持精确域名或 *.example.com）`)
      return
    }
    setError('')
    setDraft('')
    onChange(next)
  }

  const remove = (target: string): void => {
    setError('')
    onChange(hosts.filter((item) => item !== target))
  }

  return (
    <div className="flex w-full max-w-[340px] flex-col gap-1.5">
      <div className="flex flex-wrap justify-end gap-1.5">
        {hosts.length === 0 ? (
          <span className="text-[11px] text-muted-foreground">（空）</span>
        ) : (
          hosts.map((host) => (
            <span
              key={host}
              className={
                tone === 'block'
                  ? 'inline-flex items-center gap-1 rounded-md border border-destructive/30 bg-destructive/5 px-2 py-0.5 font-mono text-[11px] text-destructive'
                  : 'inline-flex items-center gap-1 rounded-md border border-border bg-secondary/50 px-2 py-0.5 font-mono text-[11px] text-foreground'
              }
            >
              {host}
              <button
                type="button"
                aria-label={`移除主机 ${host}`}
                title={`移除 ${host}`}
                onClick={() => remove(host)}
                className="rounded-sm p-0.5 opacity-70 transition-opacity hover:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <X className="size-3" />
              </button>
            </span>
          ))
        )}
      </div>
      <div className="flex items-center justify-end gap-1.5">
        <Input
          value={draft}
          onChange={(event) => {
            setDraft(event.target.value)
            if (error) setError('')
          }}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              add()
            }
          }}
          placeholder={placeholder}
          className="w-[220px]"
          spellCheck={false}
          autoComplete="off"
          aria-label={ariaLabel}
        />
        <Button
          size="sm"
          variant="outline"
          onClick={add}
          disabled={!draft.trim()}
          aria-label={`添加${ariaLabel}`}
        >
          添加
        </Button>
      </div>
      {error && (
        <p className="text-right text-[11px] text-destructive" role="alert">
          {error}
        </p>
      )}
    </div>
  )
}
