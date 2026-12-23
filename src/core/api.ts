/**
 * 后端接口封装
 *
 * 约定：
 *   - 所有 `invoke` 都只在这里出现，业务代码调用具名函数。
 *   - 新记录的 Rust 结构用 camelCase（serde rename_all），
 *     早期 `RuntimeManifest` 仍是 snake_case，见下方 `RuntimePack` 注释。
 *   - 错误统一转成 `Error(message)`，message 已是中文可读文案，可直接展示。
 */

import { invoke } from '@tauri-apps/api/core'
import { open, save } from '@tauri-apps/plugin-dialog'
import type { ActionSpec, FrameSpec } from './renderer/types'

import type { RuntimePack } from './renderer/runtime-loader'

export type { RuntimePack }

/* -------------------------------------------------------------------------- */
/* 配置                                                                        */
/* -------------------------------------------------------------------------- */

export interface AppConfig {
  petPosition?: [number, number] | null
  petScale?: number | null
  clickThrough?: boolean | null
  /** 主题包 id：system / midnight / graphite / paper / sakura */
  theme?: string | null
  currentSkin?: string | null
  /** @deprecated 旧字段（早期叫「面板透明度」），只为读老库；新写入用 `petOpacity` */
  panelOpacity?: number | null
  /** 宠物不透明度 0.3–1.0 */
  petOpacity?: number | null
  /** 小工具默认不透明度 0.3–1.0 */
  widgetOpacity?: number | null
  showBubbles?: boolean | null
  /** 面板时钟：24 小时制 */
  clock24h?: boolean | null
  /** 面板时钟：显示秒 */
  clockSeconds?: boolean | null
  /** 界面语言：zh-CN / en-US（当前只有中文文案） */
  language?: string | null
  /** 启动时只留托盘，不显示宠物 */
  startMinimized?: boolean | null
  /** 字体大小缩放：设置窗口（1.0 = 标准，0.85–1.5） */
  fontScaleSettings?: number | null
  /** 字体大小缩放：聊天框（含头顶气泡形态） */
  fontScaleChat?: number | null
  /** 字体大小缩放：小组件（内置小工具与快捷通道坞） */
  fontScaleWidget?: number | null
  /** 宠物表演节奏：随机动作 / 表情开关、间隔、表情概率、手动保持策略 */
  petBehavior?: PetBehaviorConfig | null
  /** 本地轻量伴侣 AI 配置（默认关闭；缺省 / 老配置为 null） */
  ai?: AiConfig | null
}

/** 聊天窗形态：panel 侧边面板 400×600 / bubble 宠物头顶气泡 340 宽自适应高 */
export type ChatForm = 'panel' | 'bubble'

/** Agent 权限模式：每次确认 / 只读自动 / 完全自动（危险操作仍强制确认） */
export type AgentPermissionMode = 'ask' | 'auto-low' | 'full-auto'

/** Agent 模式配置（后端 `config::AgentConfig` 一一对应） */
export interface AgentConfig {
  /** Agent 模式开关：默认关闭；在聊天窗顶部切到「Agent」并确认授权范围后才打开 */
  enabled: boolean
  /** 工作目录（绝对路径）；null / 省略表示默认 <文档目录>/DesktopPetWorkspace */
  workingDir?: string | null
  /** 单轮对话最多工具调用步数（4–64，默认 24） */
  maxSteps: number
  /** 权限模式：ask（默认，逐次确认）/ auto-low（只读自动）/ full-auto（全部自动，危险操作仍确认） */
  permissionMode: AgentPermissionMode
  /** http_fetch / render_page 允许访问的主机白名单（精确域名或 *.example.com；全局访问关闭时生效） */
  allowedHosts: string[]
  /** 是否允许访问任意主机（全局联网）；开启后改用黑名单 blockedHosts */
  allowAllHosts: boolean
  /** http_fetch / render_page 禁止访问的主机黑名单（精确域名或 *.example.com；仅全局访问开启时生效） */
  blockedHosts: string[]
  /** 是否启用本地记忆工具（memory_write / memory_search） */
  memoryEnabled: boolean
}

/** 超出每日预算后的动作（A5）：仅提示 / 降级快速模型 / 停止自动任务与请求 */
export type BudgetAction = 'warn' | 'downgrade' | 'stop'

/** 一条独立的 AI 接入连接（A6：后端 `config::AiProfile` 一一对应） */
export interface AiProfile {
  /** 标识：小写字母 / 数字 / -，1–24 字符 */
  id: string
  /** 显示名 */
  name: string
  /** pi-ai provider id（deepseek / openai / anthropic / … / custom） */
  provider: string
  /** model id；Ollama / 自定义端点时是手填的模型名 */
  model: string
  /** 自定义端点（缺省用厂商默认；Ollama 省略时用 127.0.0.1:11434/v1） */
  baseUrl?: string | null
  /** 使用本机 Ollama（不需要 API Key） */
  localOllama: boolean
}

/** AI 配置（后端 `config::AiConfig` 一一对应） */
/** MCP 服务器（A4：本机 stdio JSON-RPC；命令不经 shell，按需启动短连接） */
export interface McpServerConfig {
  /** 标识：小写字母 / 数字 / `-`，1–24 字符（也用作工具名前缀 mcp_<id>_） */
  id: string
  name: string
  /** 可执行文件或绝对路径 */
  command: string
  args: string[]
  /** 额外环境变量（键名合法、最多 12 个、值 ≤ 400 字符） */
  env: Record<string, string>
  enabled: boolean
}

export interface AiConfig {
  /** 总开关；关闭时聊天窗不发任何请求 */
  enabled: boolean
  /** pi-ai provider id（deepseek / openai / anthropic / openrouter / … / custom） */
  provider: string
  /** model id；Ollama / 自定义端点时是手填的模型名 */
  model: string
  /** 自定义端点（缺省用厂商默认；Ollama 省略时用 127.0.0.1:11434/v1） */
  baseUrl?: string | null
  /** 使用本机 Ollama（不需要 API Key） */
  localOllama: boolean
  /** 当前人格 id（内置 default / whale 或自定义人格文件名） */
  persona: string
  /** 聊天窗形态：panel（默认）/ bubble */
  chatForm: ChatForm
  /** 上下文预算（token）：0 = 自动取所选模型的上下文窗口 */
  contextBudgetTokens: number
  /** 上下文压缩时保留的最近轮数（1–50，默认 6） */
  contextKeepTurns: number
  /** Agent 模式配置（A3） */
  agent: AgentConfig
  /** MCP 服务器（A4；默认空） */
  mcpServers: McpServerConfig[]
  /** 轻量任务模型（A5 模型分级：定时任务与预算降级使用；null = 沿用 model） */
  fastModel: string | null
  /** 每日 token 预算（A5；0 = 不限制） */
  dailyTokenBudget: number
  /** 超出每日预算后的动作（A5） */
  budgetAction: BudgetAction
  /** 全部 AI 接入连接（A6；旧配置归一化时由顶层 provider/model/baseUrl/localOllama 迁移生成 default） */
  profiles: AiProfile[]
  /** 全局默认连接 id（归一后一定指向 profiles 里的一条） */
  activeProfileId: string
  /** 轻量任务模型使用的连接 id（null = 跟随全局默认连接） */
  fastProfileId: string | null
  /** 对话自动摘要抽取记忆（A5 补遗；默认关闭，会额外消耗 token） */
  autoMemorySummary: boolean
}

/** 宠物表演节奏配置（后端 `config::PetBehavior` 一一对应） */
export interface PetBehaviorConfig {
  /** 是否自动随机播放动作 / 表情 */
  randomEnabled: boolean
  /** 随机间隔下限（秒） */
  minIntervalSec: number
  /** 随机间隔上限（秒） */
  maxIntervalSec: number
  /** 有独立表情时，随机轮到表情的概率 0–1（仅 Live2D 生效） */
  expressionChance: number
  /** 手动选的动作 / 表情保持秒数；0 = 一直保持到被替换或回到待机 */
  manualHoldSec: number
}

/** 宠物不透明度：新字段优先，回落旧字段，再回落 1 */
export function petOpacityOf(config: AppConfig | null): number {
  const value = config?.petOpacity ?? config?.panelOpacity ?? 1
  return Number.isFinite(value) ? Math.min(Math.max(value, 0.3), 1) : 1
}

export function getConfig(): Promise<AppConfig> {
  return invoke<AppConfig>('get_config')
}

/** 局部更新。后端合并后返回完整配置 */
export function patchConfig(patch: Partial<AppConfig>): Promise<AppConfig> {
  return invoke<AppConfig>('patch_config', { delta: patch })
}

/** 整份恢复默认（只动配置，不碰皮肤 / 坞条目 / widget 实例） */
export function resetConfig(): Promise<AppConfig> {
  return invoke<AppConfig>('reset_config')
}

/* -------------------------------------------------------------------------- */
/* 应用信息与系统集成                                                           */
/* -------------------------------------------------------------------------- */

export interface AppInfo {
  name: string
  version: string
  /** 配置库 `data.db` 所在目录 */
  dataDir: string
  os: string
  arch: string
  /** debug 构建：日志只输出到终端，不落文件 */
  debug: boolean
}

export function appInfo(): Promise<AppInfo> {
  return invoke<AppInfo>('app_info')
}

export function openDataDir(): Promise<void> {
  return invoke<void>('open_data_dir')
}

/** 打开库 / 聊天 / 设置窗口（设置页里「打开小工具库」用） */
export function openAppWindow(role: 'library' | 'chat' | 'settings'): Promise<void> {
  return invoke<void>('open_app_window', { role })
}

/** 取走「设置窗口要定位到哪个小工具实例」的目标（扩展右键「参数…」入口） */
export function settingsTakeFocus(): Promise<string | null> {
  return invoke<string | null>('settings_take_focus')
}

/** 设置页 id（与 `SettingsWindow` 的 PAGES、后端 `SETTINGS_PAGES` 一致） */
export type SettingsPageId =
  | 'pet'
  | 'growth'
  | 'ai'
  | 'tools'
  | 'dock'
  | 'skins'
  | 'extensions'
  | 'appearance'
  | 'general'
  | 'shortcuts'
  | 'about'

/** 打开设置窗口并跳到指定页（聊天窗「打开 AI 设置」等入口用） */
export function openSettingsPage(page: SettingsPageId): Promise<void> {
  return invoke<void>('open_settings_page', { page })
}

/** 取走「设置窗口要打开哪一页」的目标（窗口刚创建时兜底认领） */
export function settingsTakePage(): Promise<SettingsPageId | null> {
  return invoke<SettingsPageId | null>('settings_take_page')
}

/* -------------------------------------------------------------------------- */
/* AI 基础设施（对接前预埋，A0 启用）                                          */
/* -------------------------------------------------------------------------- */

/** 写入一个密钥（DPAPI 加密落盘；明文不返回给前端） */
export function secretSet(name: string, value: string): Promise<void> {
  return invoke<void>('secret_set', { name, value })
}

/** 密钥是否已保存（不解密、不读明文） */
export function secretHas(name: string): Promise<boolean> {
  return invoke<boolean>('secret_has', { name })
}

/** 删除已保存的密钥，返回是否删掉了文件 */
export function secretDelete(name: string): Promise<boolean> {
  return invoke<boolean>('secret_delete', { name })
}

/** 流式请求事件（`net:stream` 推送的 payload） */
export interface NetStreamEvent {
  id: string
  kind: 'open' | 'data' | 'end' | 'error'
  status?: number
  headers?: Record<string, string>
  data?: string
  error?: string
}

/**
 * 发起 Rust 侧流式 HTTPS 请求（AI 的 SSE 走这里）
 *
 * 结果通过窗口事件 `net:stream` 推送（见 `NetStreamEvent`）。参数错误同步抛出；
 * 网络/HTTP 错误异步以 `kind: 'error'` 事件给出。`headers` 用 `[名称, 值]` 二元组数组。
 */
export function netStreamStart(input: {
  id: string
  url: string
  method?: string
  headers?: [string, string][]
  body?: string
  /** 已保存的密钥名：Rust 解密后注入鉴权头，Key 不经过前端 */
  authSecret?: string
  /** 鉴权头方式：省略 / bearer = Authorization: Bearer；x-api-key 给 Anthropic 系 */
  authStyle?: 'bearer' | 'x-api-key'
  /** 空闲超时秒数（默认 180，夹 5–900） */
  idleTimeoutSec?: number
}): Promise<void> {
  return invoke<void>('net_stream_start', { req: input })
}

/** 取消进行中的流式请求，返回是否找到该请求 */
export function netStreamCancel(id: string): Promise<boolean> {
  return invoke<boolean>('net_stream_cancel', { id })
}

/**
 * 读操作系统的开机自启状态
 *
 * 以系统注册表为准而不是我们的配置：用户可能在任务管理器里直接禁用了自启项，
 * 那时配置说「开」而系统说「关」，界面必须显示后者。
 */
export function autostartStatus(): Promise<boolean> {
  return invoke<boolean>('autostart_status')
}

export function setAutostart(enabled: boolean): Promise<boolean> {
  return invoke<boolean>('set_autostart', { enabled })
}

/* -------------------------------------------------------------------------- */
/* 皮肤                                                                        */
/* -------------------------------------------------------------------------- */

export interface SkinRecord {
  id: string
  name: string
  skinType: 'live2d' | 'spine' | 'model3d' | 'video' | 'frames' | 'static'
  /** 素材目录绝对路径 */
  dir: string
  /** 入口文件（相对 dir） */
  entry: string
  spineVersion?: string | null
  expectedMajor?: number | null
  animations: string[]
  /** 可播放的预设动作（跨渲染类型统一列表，右键「动作」菜单读它） */
  actions?: ActionSpec[]
  /** 序列帧的帧来源（仅 frames 类型） */
  frames?: FrameSpec | null
  addedAt: number
  /** 缩略图绝对路径；从未启用过的皮肤为空 */
  thumbPath?: string | null
  /** 由哪个扩展贡献（contributes.skin）；用户导入的皮肤为空 */
  extensionId?: string | null
}

export interface SkinScanResult {
  skinType: SkinRecord['skinType']
  entry: string
  spineVersion?: { major: number; version: string; detectedFrom: string } | null
  candidates: string[]
  /** 动作名：spine 是动画名，live2d 是动作组名 */
  animations: string[]
  /** Live2D 表情名（仅 live2d 类型有） */
  expressions?: string[]
  /** 序列帧的帧来源（仅 frames 类型有） */
  frames?: FrameSpec | null
  /** 可播放的预设动作（扫描时就已生成，导入预览可报个数） */
  actions?: ActionSpec[]
}

export function scanSkinDir(dir: string): Promise<SkinScanResult> {
  return invoke<SkinScanResult>('scan_skin_dir', { dir })
}

export function skinsList(): Promise<SkinRecord[]> {
  return invoke<SkinRecord[]>('skins_list')
}

export function skinsImport(dir: string, downgrade = false): Promise<SkinRecord> {
  return invoke<SkinRecord>('skins_import', { dir, downgrade })
}

export function skinsRemove(id: string): Promise<void> {
  return invoke<void>('skins_remove', { id })
}

export function skinsActivate(id: string): Promise<void> {
  return invoke<void>('skins_activate', { id })
}

/**
 * 保存皮肤缩略图
 *
 * 由宠物窗口在加载成功后截取画布调用。`png` 是原始字节数组，
 * 不走 base64 —— 省掉一次编解码，也不用为此引入新依赖。
 */
export function skinsSetThumbnail(id: string, png: number[]): Promise<SkinRecord> {
  return invoke<SkinRecord>('skins_set_thumbnail', { id, png })
}

/* -------------------------------------------------------------------------- */
/* 宠物窗口                                                                    */
/* -------------------------------------------------------------------------- */

/**
 * 调整宠物窗口尺寸（逻辑像素）
 *
 * `keepPosition` 用于**启动后的第一次**重排：那时窗口还是默认 320×320，
 * 而配置里的坐标是按上次的最终尺寸存的，按「底部中心」重算会每次启动向右漂
 * (320 - 实际宽)/2。首帧直接沿用配置坐标。
 */
export function setPetFrame(width: number, height: number, keepPosition = false): Promise<void> {
  return invoke<void>('set_pet_frame', { width, height, keepPosition })
}

/** 弹出原生右键菜单 */
export function showPetMenu(): Promise<void> {
  return invoke<void>('show_pet_menu')
}

/**
 * 播放当前皮肤的一个预设动作
 *
 * 与右键「动作」菜单走同一条通道。`actionId` 取 `SkinRecord.actions[].id`
 * （如 `spine:idle` / `live2d:motion:TapBody`），`__idle__` 表示回待机。
 * 这是将来桌面交互事件、小工具与 AI 接入的唯一入口。
 */
export function petPlayAction(actionId: string): Promise<void> {
  return invoke<void>('pet_play_action', { actionId })
}

/** 列出当前皮肤可播放的动作（工具 / AI 先问「你能做什么」） */
export function petActions(): Promise<{ skinId: string | null; actions: ActionSpec[] }> {
  return invoke<{ skinId: string | null; actions: ActionSpec[] }>('pet_actions')
}

/**
 * 触发语义表演 cue（供 AI / 拖放 / 工具状态使用）
 *
 * `cue`：`think`（AI 思考）、`drop`（拖图标到宠物）、`success` / `error`、
 * `click` / `doubleClick`、`idle`（回待机）。具体播哪个动作或表情由 `PetDirector`
 * 按当前皮肤的动作池解析；`holdSec` 给定时循环动作按秒回退，否则保持到下一次 cue。
 */
export function petCue(cue: string, holdSec?: number): Promise<void> {
  return invoke<void>('pet_cue', { cue, holdSec })
}

/**
 * 设置点击穿透（作用于宠物窗口）
 *
 * 设置页也要用它 —— 因此后端把目标窗口写死成 `pet`，
 * 不会把发起调用的设置窗口自己设成穿透。
 */
export function setClickThrough(enabled: boolean): Promise<boolean> {
  return invoke<boolean>('set_click_through', { enabled })
}

/** 穿透救命键的状态 */
export interface HotkeyStatus {
  /** 实际生效的组合（如 `CommandOrControl+Alt+C`）；未注册成功为 null */
  shortcut: string | null
  registered: boolean
}

/**
 * 查询穿透救命键
 *
 * 穿透开启后宠物收不到鼠标事件，只能靠系统级热键切回来。热键可能被别的软件占用，
 * 所以设置页要如实显示当前到底有没有注册上，不能假设它一定有。
 */
export function passthroughHotkey(): Promise<HotkeyStatus> {
  return invoke<HotkeyStatus>('passthrough_hotkey')
}

/* -------------------------------------------------------------------------- */
/* 全局快捷键                                                                  */
/* -------------------------------------------------------------------------- */

/** 一个可绑定动作的当前状态（后端 hotkey.rs 的 ACTIONS 表） */
export interface HotkeyState {
  id: string
  label: string
  description: string
  /** 配置里的组合；用户没改过就是默认值 */
  keys: string
  defaultKeys: string
  /** 实际注册成功的组合；停用或注册失败时为 null */
  active: string | null
  registered: boolean
  enabled: boolean
  /** 是否改过默认值 */
  custom: boolean
}

export interface ShortcutsResult {
  states: HotkeyState[]
  /** 本次操作的失败说明（后端已回滚时也在这里） */
  error: string | null
}

export function shortcutsList(): Promise<HotkeyState[]> {
  return invoke<HotkeyState[]>('shortcuts_list')
}

/**
 * 改一个动作的绑定
 *
 * 只传 `enabled` 就是启用 / 停用（停用会把键位还给系统，不是屏蔽回调）；
 * 只传 `keys` 就是改键。注册失败时后端自动回滚到上一个可用组合，并把原因放进 `error`。
 */
export function shortcutsSet(args: {
  id: string
  keys?: string
  enabled?: boolean
}): Promise<ShortcutsResult> {
  return invoke<ShortcutsResult>('shortcuts_set', {
    id: args.id,
    keys: args.keys ?? null,
    enabled: args.enabled ?? null,
  })
}

export function shortcutsReset(): Promise<ShortcutsResult> {
  return invoke<ShortcutsResult>('shortcuts_reset')
}

/** 重置宠物：缩放回 100%、位置回到工作区右下角 */
export function resetPet(): Promise<void> {
  return invoke<void>('reset_pet')
}

/* -------------------------------------------------------------------------- */
/* 气泡台词                                                                    */
/* -------------------------------------------------------------------------- */

export interface BubblePayload {
  /** 后端递增序号（隐藏窗口时回传，防止旧隐藏请求误伤新气泡） */
  seq?: number
  text: string
  durationMs: number
  /** above：气泡在宠物上方，尾巴朝下 */
  placement: 'above' | 'below'
  /** 尾巴尖相对气泡窗口左边缘的水平位置（逻辑像素） */
  tailX: number
}

/** 让宠物说一句话。返回状态串：`ok:above` / `skip:hidden`，失败时抛错 */
export function sayBubble(text: string, durationMs?: number): Promise<string> {
  return invoke<string>('say_bubble', { text, durationMs })
}

export function hideBubble(seq?: number): Promise<void> {
  return invoke<void>('hide_bubble', { seq })
}

/* -------------------------------------------------------------------------- */
/* 全局吐司（只给跨窗口 / 后台事件；窗口内反馈留在各窗口，docs/02 §9）          */
/* -------------------------------------------------------------------------- */

export type ToastLevel = 'info' | 'success' | 'warning' | 'error'

export interface ToastPayload {
  id: number
  level: ToastLevel
  text: string
  durationMs: number
}

/** 弹一条全局吐司；后端会折叠空白、截断到 100 字符并按级别给默认时长 */
export function toastShow(level: ToastLevel, text: string, durationMs?: number): Promise<void> {
  return invoke<void>('toast_show', { level, text, durationMs })
}

/**
 * 吐司队列排空后隐藏窗口（由吐司组件自己调用）
 *
 * `lastId` 传最后退场那条的 id：隐藏请求若晚于新吐司到达，后端会跳过隐藏。
 */
export function hideToast(lastId?: number): Promise<void> {
  return invoke<void>('hide_toast', { lastId })
}

/* -------------------------------------------------------------------------- */
/* 运行时                                                                      */
/* -------------------------------------------------------------------------- */

export interface RuntimeImportResult {
  pack: RuntimePack
  /** 非致命提醒（缺 LICENSE、版本靠推断等） */
  warnings: string[]
}

export function runtimesList(kind: 'spine' | 'live2d' = 'spine'): Promise<RuntimePack[]> {
  return invoke<RuntimePack[]>('runtimes_list', { kind })
}

export function runtimesImportSpine(dir: string): Promise<RuntimeImportResult> {
  return invoke<RuntimeImportResult>('runtimes_import_spine', { dir })
}

export function runtimesRemove(kind: 'spine' | 'live2d', version: string): Promise<void> {
  return invoke<void>('runtimes_remove', { kind, version })
}

export function runtimesResolve(
  major: number,
  kind: 'spine' | 'live2d' = 'spine',
): Promise<RuntimePack | null> {
  return invoke<RuntimePack | null>('runtimes_resolve', { kind, major })
}

/* -------------------------------------------------------------------------- */
/* 快捷通道坞                                                                  */
/* -------------------------------------------------------------------------- */

/** 通道类型：启动程序 / 打开文件 / 打开目录 / 打开网址 */
export type DockKind = 'app' | 'file' | 'folder' | 'url' | 'action'

export interface DockItem {
  id: string
  label: string
  kind: DockKind
  target: string
  /** 仅 app：启动参数（后端按空白切分） */
  args?: string | null
  groupName: string
  sort: number
  icon?: string | null
  hidden: boolean
}

export function dockList(): Promise<DockItem[]> {
  return invoke<DockItem[]>('dock_list')
}

/** 内置动作（通道表单「内置动作」下拉用） */
export interface DockActionInfo {
  id: string
  label: string
}

export function dockActions(): Promise<DockActionInfo[]> {
  return invoke<DockActionInfo[]>('dock_actions')
}

/** 新增：`sort` 由后端排在所在分组末尾，传 0 即可 */
export function dockAdd(item: DockItem): Promise<DockItem> {
  return invoke<DockItem>('dock_add', { item })
}

export function dockUpdate(item: DockItem): Promise<void> {
  return invoke<void>('dock_update', { item })
}

export function dockRemove(id: string): Promise<void> {
  return invoke<void>('dock_remove', { id })
}

/** 按给定顺序重排（传本组全部 id） */
export function dockReorder(ids: string[]): Promise<void> {
  return invoke<void>('dock_reorder', { ids })
}

export function dockLaunch(id: string): Promise<void> {
  return invoke<void>('dock_launch', { id })
}

/**
 * 从资源管理器拖进来的路径批量新增（类型由后端按 stat 判定）
 *
 * 返回实际新增条数：重复目标会被跳过，所以可能小于 `paths.length`。
 */
export function dockAddPaths(paths: string[], group: string): Promise<number> {
  return invoke<number>('dock_add_paths', { paths, group })
}

/**
 * 取通道项的图标（后端落盘的 PNG 绝对路径）
 *
 * 返回 `null` 表示取不到（网址、路径已失效、非 Windows）：调用方回落到首字母块，
 * 不当成错误弹提示。
 */
export function dockIcon(target: string): Promise<string | null> {
  return invoke<string | null>('dock_icon', { target })
}

/* -------------------------------------------------------------------------- */
/* 快捷通道：表单浮窗                                                           */
/* -------------------------------------------------------------------------- */

/**
 * 打开坞的表单浮窗
 *
 * 表单必须放在独立窗口里：坞本体宽度就是内容宽度（单列 56 / 四列 216，带名称再加 16），
 * 输入框和按钮一旦塞进去就是「纵向堆叠、下边缘被裁」——这正是第 4 步的界面事故。
 */
export function dockFormOpen(
  dockId: string,
  mode: 'add' | 'edit' | 'group',
  itemId?: string,
): Promise<void> {
  return invoke<void>('dock_form_open', { dockId, mode, itemId: itemId ?? null })
}

/** 浮窗量到内容高后回报，后端据此把窗口调到正好 */
export function dockFormFit(dockId: string, height: number): Promise<void> {
  return invoke<void>('dock_form_fit', { dockId, height })
}

/** 关闭浮窗（提交 / 取消 / Esc） */
export function dockFormClose(dockId: string): Promise<void> {
  return invoke<void>('dock_form_close', { dockId })
}

/**
 * 切换快捷通道坞
 *
 * 坞是 widget 实例（`widget-dock-N`）：已有一个就切显隐，一个都没有就建一个。
 * 高度自适应走通用的 `widgetFit(id, height)`，不再有坞专用命令。
 */
export function toggleDock(): Promise<boolean> {
  return invoke<boolean>('toggle_dock')
}

/* -------------------------------------------------------------------------- */
/* 快捷通道：分组、撤销与右键菜单动作                                            */
/* -------------------------------------------------------------------------- */

/** 删除后撤销：按原 id / 原 sort 插回去（不会变成「追加到末尾」） */
export function dockRestore(item: DockItem): Promise<void> {
  return invoke<void>('dock_restore', { item })
}

/** 现有分组名（「默认」永远第一） */
export function dockGroups(): Promise<string[]> {
  return invoke<string[]>('dock_groups')
}

/** 重命名分组；目标名已存在时等于把两组并成一组 */
export function dockRenameGroup(from: string, to: string): Promise<void> {
  return invoke<void>('dock_rename_group', { from, to })
}

/** 删除分组：组里的条目并入「默认」组，返回移动的条数 */
export function dockRemoveGroup(group: string): Promise<number> {
  return invoke<number>('dock_remove_group', { group })
}

/** 在资源管理器里定位条目（文件选中它、目录直接打开） */
export function dockReveal(id: string): Promise<void> {
  return invoke<void>('dock_reveal', { id })
}

/** 复制条目目标（url 是链接、其余是路径）。剪贴板在后端，widget 窗口没有该权限 */
export function dockCopyTarget(id: string): Promise<void> {
  return invoke<void>('dock_copy_target', { id })
}

/** 以管理员身份运行（只对 app 有意义，会弹 UAC） */
export function dockRunAsAdmin(id: string): Promise<void> {
  return invoke<void>('dock_run_as_admin', { id })
}

/**
 * 弹出某个通道项的右键菜单（原生菜单，挂在坞窗口上）
 *
 * 与 `widgetMenu` 一样是模态的：resolve 时菜单已关闭。菜单里的 UI 类动作
 * （编辑 / 隐藏 / 删除 / 移组）不会在这里返回，而是通过 `dock:item-action`
 * 事件定向发给那个坞窗口 —— 那些动作要改的是前端状态。
 */
export function dockItemMenu(widgetId: string, itemId: string): Promise<void> {
  return invoke<void>('dock_item_menu', { widgetId, itemId })
}

/* -------------------------------------------------------------------------- */
/* 系统状态                                                                    */
/* -------------------------------------------------------------------------- */

export interface DiskInfo {
  /** 盘符 / 挂载点，如 C: */
  name: string
  /** 卷标（可能为空） */
  label: string
  kind: 'fixed' | 'removable' | 'network' | 'cdrom' | 'ram' | 'other'
  total: number
  free: number
  used: number
}

export interface SysStats {
  /** CPU 总占用（0–100）；第一次采样没有历史值时为 null */
  cpu: number | null
  /** CPU 功耗（瓦）；当前未接入硬件传感器，恒为 null */
  cpuPower: number | null
  memoryUsed: number
  memoryTotal: number
  /** 应用所在盘（保留字段）；完整列表见 disks */
  diskUsed: number
  diskTotal: number
  /** 本机所有已知磁盘 / 分区 */
  disks: DiskInfo[]
  /** GPU 占用（0–100） */
  gpu: number | null
  /** GPU 功耗（瓦）；仅 NVIDIA 可用 */
  gpuPower: number | null
  batteryPercent: number | null
  onAc: boolean
  batterySeconds: number | null
}

export function sysStats(): Promise<SysStats> {
  return invoke<SysStats>('sys_stats')
}

export interface WeatherNow {
  city: string
  region: string
  temperature: number | null
  humidity: number | null
  windSpeed: number | null
  weatherCode: number | null
  /** 1 白天 / 0 夜间；读不到为 null */
  isDay: number | null
  description: string
}

/** 查询城市当前天气（Open-Meteo，免 Key） */
export function weatherNow(city: string): Promise<WeatherNow> {
  return invoke<WeatherNow>('weather_now', { city })
}

/* -------------------------------------------------------------------------- */
/* AI 聊天会话（A0）                                                           */
/* -------------------------------------------------------------------------- */

export interface ChatSummary {
  id: string
  title: string
  createdAt: number
  updatedAt: number
}

export interface ChatMessage {
  id: string
  chatId: string
  role: 'user' | 'assistant'
  content: string
  createdAt: number
}

export function chatList(): Promise<ChatSummary[]> {
  return invoke<ChatSummary[]>('chat_list')
}

/** 新建对话；不传标题为「新对话」（第一条用户消息会自动改成摘要） */
export function chatCreate(title?: string): Promise<ChatSummary> {
  return invoke<ChatSummary>('chat_create', { title: title ?? null })
}

export function chatMessages(chatId: string): Promise<ChatMessage[]> {
  return invoke<ChatMessage[]>('chat_messages', { chatId })
}

/** 追加一条消息（user / assistant），返回落库后的记录 */
export function chatAppendMessage(
  chatId: string,
  role: 'user' | 'assistant',
  content: string,
): Promise<ChatMessage> {
  return invoke<ChatMessage>('chat_append_message', { chatId, role, content })
}

/** 删除对话（连同消息），返回是否删掉了会话 */
export function chatDelete(chatId: string): Promise<boolean> {
  return invoke<boolean>('chat_delete', { chatId })
}

/** 会话的上下文压缩记录（较早 covered 条消息以 summary 形式带给模型） */
export interface ChatCompaction {
  chatId: string
  summary: string
  covered: number
  updatedAt: number
}

export function chatCompactionGet(chatId: string): Promise<ChatCompaction | null> {
  return invoke<ChatCompaction | null>('chat_compaction_get', { chatId })
}

export function chatCompactionSave(
  chatId: string,
  summary: string,
  covered: number,
): Promise<void> {
  return invoke<void>('chat_compaction_save', { chatId, summary, covered })
}

export function chatCompactionClear(chatId: string): Promise<boolean> {
  return invoke<boolean>('chat_compaction_clear', { chatId })
}

/**
 * 气泡形态下回报聊天窗内容高度（逻辑像素）
 *
 * 后端只在配置为 `ai.chatForm = 'bubble'` 时生效：把窗口设成 340 宽、夹在 220–420 高，
 * 并贴到宠物头顶（上方放不下翻到脚下）。面板形态下调用会被忽略。
 */
export function chatFit(height: number): Promise<void> {
  return invoke<void>('chat_fit', { height })
}

/** 按当前配置的聊天形态重新摆放聊天窗（窗口挂载 / 配置切换形态后调用） */
export function chatApplyForm(): Promise<void> {
  return invoke<void>('chat_apply_form')
}

/** 气泡形态下用户手动拖动后告知后端：之后只随内容调高，不再自动吸回宠物头顶 */
export function chatSetManual(manual: boolean): Promise<void> {
  return invoke<void>('chat_set_manual', { manual })
}

/* -------------------------------------------------------------------------- */
/* 宠物人格（A1，persona.yaml）                                                */
/* -------------------------------------------------------------------------- */

export interface PersonaSpeech {
  style: string
  emoji: boolean
  formality: string
  catchphrases: string[]
}

export interface PersonaBehavior {
  morningGreeting: string
  idleChatter: string[]
  tiredResponse: string
  praiseStyle: string
  refuseStyle: string
}

/** 人格覆盖的台词池（与 LineTrigger 对齐；空数组 = 不覆盖） */
export interface PersonaLines {
  click: string[]
  doubleClick: string[]
  idle: string[]
  dragEnd: string[]
  greet: string[]
}

/** 语义 cue → 当前皮肤动作/表情名关键词（空串 = 用默认命名匹配） */
export interface PersonaCues {
  think: string
  drop: string
  success: string
  error: string
  click: string
  doubleClick: string
}

/** 人格文档（后端 `persona::PersonaDoc` 一一对应） */
export interface PersonaDoc {
  name: string
  description: string
  traits: string[]
  speech: PersonaSpeech
  behavior: PersonaBehavior
  lines: PersonaLines
  cues: PersonaCues
}

export interface PersonaSummary {
  id: string
  name: string
  description: string
  builtin: boolean
}

export interface PersonaDetail {
  id: string
  builtin: boolean
  /** 规范 YAML 文本（编辑对话框直接展示） */
  yaml: string
  persona: PersonaDoc
}

export function personaList(): Promise<PersonaSummary[]> {
  return invoke<PersonaSummary[]>('persona_list')
}

export function personaGet(id: string): Promise<PersonaDetail> {
  return invoke<PersonaDetail>('persona_get', { id })
}

/** 新建或覆盖自定义人格（内置人格只读，后端会拒绝）；返回归一后的详情 */
export function personaSave(id: string, yaml: string): Promise<PersonaDetail> {
  return invoke<PersonaDetail>('persona_save', { id, yaml })
}

/** 删除自定义人格，返回是否删掉了文件 */
export function personaDelete(id: string): Promise<boolean> {
  return invoke<boolean>('persona_delete', { id })
}

/** 新建人格对话框的初始 YAML 模板 */
export function personaTemplate(): Promise<string> {
  return invoke<string>('persona_template')
}

/* -------------------------------------------------------------------------- */
/* 调试输出                                                                    */
/* -------------------------------------------------------------------------- */

/**
 * 往终端打一行前端日志（只在 debug 构建里真的输出）
 *
 * 宠物窗口没有 devtools，`console.log` 看不到；窗口里的 HUD 一秒才刷一次，
 * 抓不住一帧内的状态变化。排查帧循环类问题时用它。
 */
export function devTrace(scope: string, detail: string): void {
  void invoke<void>('dev_trace', { scope, detail }).catch(() => {})
}

/**
 * AI 工具审计日志（A2，docs/05 §12.3）
 *
 * 只写工具名、脱敏参数摘要、审批决策、成功与否和耗时；不写对话全文、Key 或完整路径。
 * Rust 侧清洗限长后经日志落盘（release 构建也生效）。
 */
export function aiAudit(entry: {
  tool: string
  detail: string
  decision: string
  durationMs: number
  ok: boolean
}): Promise<void> {
  return invoke<void>('ai_audit', entry)
}

/* -------------------------------------------------------------------------- */
/* 文件对话框                                                                  */
/* -------------------------------------------------------------------------- */

/** 选择目录，取消返回 null */
export async function pickDirectory(title: string): Promise<string | null> {
  const picked = await open({ directory: true, multiple: false, title })
  return typeof picked === 'string' ? picked : null
}

/** 选择单个文件；不传 filters 表示任意文件 */
export async function pickFile(
  title: string,
  filters?: { name: string; extensions: string[] }[],
): Promise<string | null> {
  const picked = await open({ directory: false, multiple: false, title, filters })
  return typeof picked === 'string' ? picked : null
}

/** 选择保存位置（导出文件用），取消返回 null */
export async function pickSaveFile(
  title: string,
  defaultPath?: string,
  filters?: { name: string; extensions: string[] }[],
): Promise<string | null> {
  const picked = await save({ title, defaultPath, filters })
  return typeof picked === 'string' ? picked : null
}

/* -------------------------------------------------------------------------- */
/* 小工具（widget）                                                             */
/* -------------------------------------------------------------------------- */

/** 尺寸策略：fixed 由用户拖动并落库；content-height 由前端量完回报（仅坞） */
export interface WidgetSizing {
  mode: 'fixed' | 'content-height'
  /** 内容随窗口拉伸时的适配方式（组件制作方声明）：scale 等比缩放 / responsive 响应式重排 */
  fit: 'scale' | 'responsive'
  /** 默认 / 基准窗口尺寸（scale 模式同时是设计稿尺寸） */
  w: number
  h: number
  minW: number
  maxW: number
  minH: number
  maxH: number
}

/** 当前显示器工作区下实际可拖动的尺寸范围（逻辑像素） */
export interface WidgetLimits {
  minW: number
  maxW: number
  minH: number
  maxH: number
}

/** 种类能力声明（docs/11 §4） */
export interface WidgetCapability {
  id: string
  title: string
  description: string
  source: 'builtin' | 'extension'
  sizing: WidgetSizing
  resizable: 'none' | 'horizontal' | 'both'
  anchor: 'free' | 'follow-pet-right'
  accepts: ('files' | 'text')[]
  /** 同类实例上限，`null` 表示不限 */
  maxInstances: number | null
  /** 缩略图绝对路径（只有扩展有；内置用 CSS 画的示意图） */
  thumbnail: string | null
  /** 版本号（只有扩展有） */
  version: string | null
  /** 声明式扩展小工具的宿主渲染种类（clock / sys）；内置与 .petwidget 为空 */
  baseKind?: string | null
  /** 提供该小工具的通用扩展 id（contributes.widgets）；据此不在库里显示 .petwidget 的卸载按钮 */
  extensionId?: string | null
  /** 脚本型小工具的入口文件（相对扩展目录）；声明式 / 内置为空 */
  scriptEntry?: string | null
}

/** 一个实例 = 桌面上一个窗口；`id` 同时是窗口 label */
export interface WidgetInstance {
  id: string
  kind: string
  title: string
  monitor: string | null
  /** 逻辑像素，相对所在显示器工作区左上角 */
  x: number
  y: number
  w: number
  h: number
  visible: boolean
  z: number
  /** 种类私有参数（JSON 字符串） */
  config: string
}

export function widgetKinds(): Promise<WidgetCapability[]> {
  return invoke<WidgetCapability[]>('widget_kinds')
}

export function widgetList(): Promise<WidgetInstance[]> {
  return invoke<WidgetInstance[]>('widget_list')
}

export function widgetGet(id: string): Promise<WidgetInstance | null> {
  return invoke<WidgetInstance | null>('widget_get', { id })
}

/**
 * 添加实例并立刻建窗
 *
 * `at` 是相对当前显示器工作区左上角的**逻辑**坐标（拖拽落点用）；
 * 不传则由后端按「右上角往内排 + 避开已有实例」自己找位置。
 */
export function widgetAdd(args: {
  kind: string
  config?: string
  at?: [number, number]
}): Promise<WidgetInstance> {
  return invoke<WidgetInstance>('widget_add', {
    kind: args.kind,
    config: args.config,
    at: args.at,
  })
}

/** 移除实例：窗口销毁 + 删库（不是隐藏） */
export function widgetRemove(id: string): Promise<void> {
  return invoke<void>('widget_remove', { id })
}

/**
 * 移除前弹一次原生确认（小工具窗口自己的 × 与右键菜单走这条）
 *
 * widget 窗口的 capability 刻意不含对话框，所以确认框只能由后端弹。
 * 库窗口卡片上的「−」不走这条：那是盯着缩略图做的显式操作。
 */
export function widgetRemoveConfirm(id: string): Promise<void> {
  return invoke<void>('widget_remove_confirm', { id })
}

/** 撤销移除：按移除前的快照重建实例与窗口 */
export function widgetRestore(inst: WidgetInstance): Promise<void> {
  return invoke<void>('widget_restore', { inst })
}

/**
 * 当前实例的可拖动尺寸范围（能力表 + 当前显示器工作区 90% / 80%）
 *
 * 前端坞拖宽用它把预览列数夹到与后端一致；其余 widget 的实际缩放由系统
 * 按同一份范围约束（后端建窗时已写进 min/max track）。
 */
export function widgetLimits(id: string): Promise<WidgetLimits> {
  return invoke<WidgetLimits>('widget_limits', { id })
}

/**
 * 改坞的宽度（拖宽松手 / 列数变化）
 *
 * 只有 dock 接受：其余 widget 的窗口尺寸由系统原生缩放或能力表约束，后端会直接报错。
 * 后端会把宽度夹进能力表与工作区范围，并按「还贴着宠物 / 已被拖走」两种情形重新摆位。
 */
export function widgetSetWidth(id: string, width: number): Promise<void> {
  return invoke<void>('widget_set_width', { id, width })
}

export function widgetSetVisible(id: string, visible: boolean): Promise<void> {
  return invoke<void>('widget_set_visible', { id, visible })
}

export function widgetSetConfig(id: string, config: string): Promise<void> {
  return invoke<void>('widget_set_config', { id, config })
}

/**
 * 设置「锁定位置与大小 / 鼠标穿透」
 *
 * 两个参数都可选：只改一个时另一个传 `undefined`，后端不会碰它。
 * 状态存在实例 config 里（`locked` / `clickThrough`），`widget:changed` 会广播出去，
 * 库窗口据此刷新卡片上的图标。
 *
 * 穿透是**窗口属性**（`set_ignore_cursor_events`），后端会同时强制置顶；
 * 重启后由 `ensure_window` 重新应用 —— 窗口属性不随数据库自动还原。
 */
export function widgetSetFlags(
  id: string,
  flags: { locked?: boolean; clickThrough?: boolean },
): Promise<void> {
  return invoke<void>('widget_set_flags', {
    id,
    locked: flags.locked,
    clickThrough: flags.clickThrough,
  })
}

/**
 * 弹出小工具的原生右键菜单（锁定 / 穿透 / 小工具库 / 关闭并移除）
 *
 * 用原生菜单而不是 HTML 菜单：时钟窗口只有 220×96，HTML 菜单会被窗口边缘裁掉。
 */
export function widgetMenu(id: string): Promise<void> {
  return invoke<void>('widget_menu', { id })
}

/** `content-height` 类 widget 算完高度回报（逻辑像素），后端夹进能力表范围并落库 */
export function widgetFit(id: string, height: number): Promise<void> {
  return invoke<void>('widget_fit', { id, height })
}

/**
 * 开始拖拽落地（docs/11 §6）
 *
 * 后端会建一个跟随光标的 ghost 窗口，并在松手时自己把实例建出来 ——
 * 前端只要监听 `widget:drag-end` 收结果，不用管坐标。
 */
export function widgetDragBegin(kind: string, title: string): Promise<void> {
  return invoke<void>('widget_drag_begin', { kind, title })
}

/** 取消拖拽（按 Esc）。后端另有 45s 超时兜底 */
export function widgetDragCancel(): Promise<void> {
  return invoke<void>('widget_drag_cancel')
}

/**
 * 把某个已存在的实例提到眼前并闪一下（库窗口「已添加」卡片点击用）
 *
 * 后端只负责 show + focus + 发 `widget:ping` 事件，闪烁动画在 widget 窗口里做。
 */
export function widgetPing(id: string): Promise<void> {
  return invoke<void>('widget_ping', { id })
}

/* -------------------------------------------------------------------------- */
/* .petwidget 扩展包（docs/11 §10）                                             */
/* -------------------------------------------------------------------------- */

export interface PetWidgetImportResult {
  /** 包 id（反域名），同时是实例的 `kind` */
  id: string
  name: string
  version: string
  /** 缩略图绝对路径（走 asset 协议显示） */
  thumbnail?: string
  /** 覆盖安装了同 id 的旧版本 */
  upgraded: boolean
}

/**
 * 导入一个 `.petwidget` 包
 *
 * 路径在前端用系统对话框选（库窗口有 `dialog:default`），校验、解包、落库全在后端。
 * 失败时抛出的字符串可能有多行 —— 那是校验器一次列全的问题清单，直接展示。
 */
export function petwidgetImport(path: string): Promise<PetWidgetImportResult> {
  return invoke<PetWidgetImportResult>('petwidget_import', { path })
}

/** 卸载扩展包（同时移除桌面上属于它的实例） */
export function petwidgetRemove(id: string): Promise<{ removedInstances: number }> {
  return invoke<{ removedInstances: number }>('petwidget_remove', { id })
}

/** 视图的一行：标签 + 值（值里可以有 `{{字段}}` 占位符） */
export interface PetWidgetField {
  label: string
  value: string
  align?: 'left' | 'right' | null
}

export interface PetWidgetView {
  type: 'fields' | 'text'
  title?: string | null
  fields: PetWidgetField[]
  text?: string | null
}

export interface PetWidgetParam {
  key: string
  label: string
  default: string
}

export interface PetWidgetSource {
  id: string
  params: PetWidgetParam[]
  fields: string[]
}

export interface PetWidgetViewSpec {
  kind: string
  name: string
  version: string
  author?: string | null
  /** 刷新间隔（秒），后端已夹进 30–86400 */
  refresh: number
  view: PetWidgetView
  sources: PetWidgetSource[]
}

/** 取扩展小工具的渲染规格（不含 url 与参数默认值，那些留在后端） */
export function petwidgetViewSpec(kind: string): Promise<PetWidgetViewSpec> {
  return invoke<PetWidgetViewSpec>('petwidget_view', { kind })
}

export interface PetWidgetFetchResult {
  /** pick 出来的字段：键 → 可直接显示的字符串 */
  values: Record<string, string>
  /** 秒级时间戳 */
  fetchedAt: number
  /** 命中后端缓存（同一 widget 的多个窗口共享一次请求） */
  cached: boolean
}

/**
 * 拉一次小工具数据
 *
 * 网络请求只在后端发生：widget 窗口的 capability 与 CSP 都不允许 webview 自己出网，
 * 于是「主机白名单」只有一处实现。
 */
export function petwidgetFetch(
  id: string,
  data: string,
  params?: Record<string, string>,
): Promise<PetWidgetFetchResult> {
  return invoke<PetWidgetFetchResult>('petwidget_fetch', { id, data, params })
}

/* -------------------------------------------------------------------------- */
/* 通用扩展（E0，docs/04）                                                     */
/* -------------------------------------------------------------------------- */

export type ExtensionKind = 'skin' | 'dockPack' | 'widget' | 'behavior' | 'aiPack' | 'bundle'

export interface ExtensionPermission {
  id: string
  title: string
  description: string
  risk: 'low' | 'medium' | 'high'
}

export interface ExtensionRequires {
  desktoppet: string
  api: number
}

export interface ExtensionSummary {
  id: string
  name: string
  version: string
  type: ExtensionKind
  author: string | null
  description: string | null
  license: string | null
  tags: string[]
  enabled: boolean
  source: string
  installedAt: number
  dir: string
  permissions: ExtensionPermission[]
  iconDataUrl: string | null
  highlights: string[]
}

export interface ExtensionPreview {
  id: string
  name: string
  version: string
  type: ExtensionKind
  author: string | null
  description: string | null
  license: string | null
  tags: string[]
  permissions: ExtensionPermission[]
  requires: ExtensionRequires
  fileCount: number
  unpackedBytes: number
  packageBytes: number
  iconDataUrl: string | null
  highlights: string[]
  installedVersion: string | null
  isUpgrade: boolean
  warnings: string[]
}

export interface LegacySkinEntry {
  id: string
  name: string
  skinType: string
  entry: string
  dir: string
}

export function extensionList(): Promise<ExtensionSummary[]> {
  return invoke<ExtensionSummary[]>('extension_list')
}

/** 安装前预览（只读扫描，不落盘）；校验不过会返回多行中文原因 */
export function extensionInspect(path: string): Promise<ExtensionPreview> {
  return invoke<ExtensionPreview>('extension_inspect', { path })
}

/** 确认后安装（后端会重新执行完整校验） */
export function extensionInstall(path: string): Promise<ExtensionSummary> {
  return invoke<ExtensionSummary>('extension_install', { path })
}

export function extensionSetEnabled(id: string, enabled: boolean): Promise<ExtensionSummary> {
  return invoke<ExtensionSummary>('extension_set_enabled', { id, enabled })
}

export function extensionUninstall(id: string): Promise<void> {
  return invoke<void>('extension_uninstall', { id })
}

/** 把已安装扩展导出为 .petpack，返回写入字节数 */
export interface ExtensionLogEntry {
  id: string
  level: 'debug' | 'info' | 'warn' | 'error' | string
  message: string
  at: number
}

/** 开发模式：添加本地扩展目录（不复制文件，目录变化自动热重载） */
export function extensionDevAdd(dir: string): Promise<ExtensionSummary> {
  return invoke<ExtensionSummary>('extension_dev_add', { dir })
}

/** 开发模式：手动重载开发目录扩展 */
export function extensionDevReload(id: string): Promise<ExtensionSummary> {
  return invoke<ExtensionSummary>('extension_dev_reload', { id })
}

/** 开发模式：移除开发目录记录（不删磁盘文件） */
export function extensionDevRemove(id: string): Promise<void> {
  return invoke<void>('extension_dev_remove', { id })
}

/** 开发模式：最近的扩展调试日志（bridge.log） */
export function extensionDevLogs(id?: string): Promise<ExtensionLogEntry[]> {
  return invoke<ExtensionLogEntry[]>('extension_dev_logs', { id: id ?? null })
}

export function extensionExport(id: string, path: string): Promise<number> {
  return invoke<number>('extension_export', { id, path })
}

/** 把当前（或指定）皮肤导出为 .petpack，返回写入字节数 */
export function extensionExportSkin(skinId: string | null, path: string): Promise<number> {
  return invoke<number>('extension_export_skin', { skinId, path })
}

/** 把用户通道池（group 为 null 表示全部）导出为通道包 .petpack，返回写入字节数 */
export function extensionExportDock(group: string | null, path: string): Promise<number> {
  return invoke<number>('extension_export_dock', { group, path })
}

/** 从 GitHub Release / Issue 附件直链下载 .petpack 到临时目录，返回本地路径（仍需 inspect → 确认 → install） */
export function extensionDownloadPack(url: string): Promise<string> {
  return invoke<string>('extension_download_pack', { url })
}

/** 删除下载到临时目录的 .petpack（取消预览 / 安装完成后调用） */
export function extensionDiscardDownload(path: string): Promise<void> {
  return invoke<void>('extension_discard_download', { path })
}

/** 旧 skins/<id>/skin.json 兼容扫描（只读展示） */
export function extensionLegacyScan(): Promise<LegacySkinEntry[]> {
  return invoke<LegacySkinEntry[]>('extension_legacy_scan')
}

/* -------------------------------------------------------------------------- */
/* 扩展沙箱与权限（E1）                                                         */
/* -------------------------------------------------------------------------- */

export interface ExtensionRuntimeExtension {
  id: string
  name: string
  version: string
  entry: string
  /** 入口脚本原文（宿主包成 Worker 运行） */
  code: string
  permissions: string[]
  allowedHosts: string[]
  commands: string[]
}

export interface ExtensionRuntimeState {
  allDisabled: boolean
  extensions: ExtensionRuntimeExtension[]
}

export interface ExtensionApprovalRequest {
  requestId: string
  /** 请求来源：extension（沙箱扩展）/ agent（Agent 模式工具调用），两者共用同一审批窗 */
  kind: 'extension' | 'agent'
  extensionId: string
  extensionName: string
  permission: string
  title: string
  description: string
  risk: 'low' | 'medium' | 'high'
  method: string
  summary: string
  /** 中风险才提供「始终允许」；高风险每次确认 */
  allowAlways: boolean
  timeoutSec: number
}

export type ExtensionApprovalDecision = 'allow_once' | 'allow_always' | 'deny'

export interface ExtensionAuditEntry {
  id: number
  /** Unix 毫秒 */
  ts: number
  extensionId: string
  capability: string
  decision: string
  detail: string
}

export interface ExtensionCrashOutcome {
  crashCount: number
  disabled: boolean
}

/** 当前需要加载的命令式扩展（含入口脚本）；前端 Worker 管理器据此启动 */
export function extensionRuntimeState(): Promise<ExtensionRuntimeState> {
  return invoke<ExtensionRuntimeState>('extension_runtime_state')
}

/** 沙箱桥调用：权限裁决 / 审批 / 能力执行都由 Rust 侧完成 */
export function extensionBridgeCall(id: string, method: string, params: unknown): Promise<unknown> {
  return invoke<unknown>('extension_bridge_call', { id, method, params })
}

/** 审批窗口回传用户选择 */
export function extensionApprovalRespond(
  requestId: string,
  decision: ExtensionApprovalDecision,
): Promise<void> {
  return invoke<void>('extension_approval_respond', { requestId, decision })
}

/** 扩展日志（bridge.log） */
export function extensionLog(id: string, level: string, message: string): Promise<void> {
  return invoke<void>('extension_log', { id, level, message })
}

/** Worker 崩溃回报；连续崩溃达到阈值由后端自动禁用扩展 */
/** 脚本型小工具的运行时信息（入口脚本 + 权限） */
export function extensionScriptWidget(
  id: string,
  widgetId: string,
): Promise<ExtensionRuntimeExtension> {
  return invoke<ExtensionRuntimeExtension>('extension_script_widget', { id, widgetId })
}

export function extensionCrashReport(id: string, detail: string): Promise<ExtensionCrashOutcome> {
  return invoke<ExtensionCrashOutcome>('extension_crash_report', { id, detail })
}

/** 权限审计日志（最新在前） */
export function extensionAuditList(limit = 100): Promise<ExtensionAuditEntry[]> {
  return invoke<ExtensionAuditEntry[]>('extension_audit_list', { limit })
}

/** 导出审计日志为 CSV，返回写入字节数 */
export function extensionAuditExport(path: string): Promise<number> {
  return invoke<number>('extension_audit_export', { path })
}

/* -------------------------------------------------------------------------- */
/* Agent 模式（A3）                                                            */
/* -------------------------------------------------------------------------- */

export interface AgentWorkspaceInfo {
  /** 当前宠物生效的工作目录（`<宠物数据根>/pets/<petId>/workspace`，自动创建） */
  path: string
  /** 宠物数据根目录（设置里的「宠物数据目录 / 工作目录」） */
  root: string
  /** 当前宠物 id（目前等于当前皮肤 id） */
  petId: string
  /** 宠物数据根是否为默认目录（未在设置里指定） */
  isDefault: boolean
}

/** 当前宠物信息与文件夹布局（A3 后续：每宠物独立文件夹） */
export interface PetInfo {
  petId: string
  /** 宠物数据根目录 */
  root: string
  /** 当前宠物文件夹 */
  petDir: string
  /** 当前宠物工作目录 */
  workspace: string
  /** 当前宠物人格文件 */
  personaPath: string
  /** 当前宠物的 SQLite（会话 / 记忆） */
  dataPath: string
  /** 自定义聊天头像路径；null 表示使用当前皮肤缩略图 */
  avatarPath: string | null
  isDefaultRoot: boolean
}

export function petInfo(): Promise<PetInfo> {
  return invoke<PetInfo>('pet_info')
}

export function petPersonaGet(): Promise<PersonaDetail> {
  return invoke<PersonaDetail>('pet_persona_get')
}

export function petPersonaSave(yaml: string): Promise<PersonaDetail> {
  return invoke<PersonaDetail>('pet_persona_save', { yaml })
}

/** 把全局人格库里的某个人格复制到当前宠物（切换人格 / 新建后应用） */
export function petPersonaApply(id: string): Promise<PersonaDetail> {
  return invoke<PersonaDetail>('pet_persona_apply', { id })
}

/** 把当前宠物人格恢复为全局默认（ai.persona） */
export function petPersonaReset(): Promise<PersonaDetail> {
  return invoke<PersonaDetail>('pet_persona_reset')
}

/** 设置当前宠物的自定义聊天头像（复制图片到宠物文件夹） */
export function petAvatarSet(source: string): Promise<PetInfo> {
  return invoke<PetInfo>('pet_avatar_set', { source })
}

/** 清除自定义聊天头像，恢复使用当前皮肤缩略图 */
export function petAvatarClear(): Promise<PetInfo> {
  return invoke<PetInfo>('pet_avatar_clear')
}

/** 当前宠物绑定的默认 AI 连接 id（null = 跟随全局默认连接；A6） */
export function petAiProfileGet(): Promise<string | null> {
  return invoke<string | null>('pet_ai_profile_get')
}

/** 绑定 / 解除当前宠物的默认 AI 连接（null = 跟随全局默认连接；A6） */
export function petAiProfileSet(profileId: string | null): Promise<string | null> {
  return invoke<string | null>('pet_ai_profile_set', { profileId })
}

/* -------------------------------------------------------------------------- */
/* 宠物养成（v1.2：等级 / 每日互动 / 成就 / 皮肤图鉴）                           */
/* -------------------------------------------------------------------------- */

export interface GrowthProfileView {
  exp: number
  level: number
  title: string
  levelExp: number
  nextExp: number | null
  maxLevel: boolean
  progress: number
  totalActions: number
  petCount: number
  feedCount: number
  playCount: number
  chatCount: number
  taskCount: number
  streak: number
  bestStreak: number
  lastActiveDay: string | null
}

export interface GrowthDailyItem {
  action: string
  label: string
  description: string
  exp: number
  cap: number
  count: number
  /** 是否可在养成页 / 右键菜单手动触发 */
  manual: boolean
}

export interface GrowthTodayView {
  day: string
  items: GrowthDailyItem[]
}

export interface GrowthAchievementView {
  id: string
  title: string
  description: string
  unlocked: boolean
  unlockedAt: number | null
}

export interface GrowthSkinItem {
  id: string
  name: string
  current: boolean
}

export interface GrowthSnapshot {
  profile: GrowthProfileView
  today: GrowthTodayView
  achievements: GrowthAchievementView[]
  skins: GrowthSkinItem[]
  skinsTotal: number
}

export interface GrowthActionResult {
  action: string
  label: string
  gainedExp: number
  checkinBonus: number
  capped: boolean
  levelBefore: number
  levelAfter: number
  levelUp: boolean
  streak: number
  newlyUnlocked: GrowthAchievementView[]
}

/** 当前宠物的养成档案快照 */
export function growthGet(): Promise<GrowthSnapshot> {
  return invoke<GrowthSnapshot>('growth_get')
}

/** 记录一次养成互动（pet / feed / play / chat / task） */
export function growthAction(action: string): Promise<GrowthActionResult> {
  return invoke<GrowthActionResult>('growth_action', { action })
}

/**
 * 调一次 Agent 工具（A3）
 *
 * 工具白名单校验、权限裁决、审批弹窗、执行与审计全部在 Rust 侧完成；
 * 前端只把模型给出的工具名与参数原样传过去，拿到返回文本（失败时 invoke 抛中文原因）。
 */
export function agentCall(
  sessionId: string,
  name: string,
  args: unknown,
  profileId?: string | null,
): Promise<string> {
  return invoke<string>('agent_call', { sessionId, name, args, profileId: profileId ?? null })
}

/** 当前生效的 Agent 工作目录与实际路径 */
export function agentWorkspaceInfo(): Promise<AgentWorkspaceInfo> {
  return invoke<AgentWorkspaceInfo>('agent_workspace_info')
}

/** 在资源管理器里打开 Agent 工作目录 */
export function agentOpenWorkspace(): Promise<void> {
  return invoke<void>('agent_open_workspace')
}

/** 取消正在等待确认的 Agent 工具调用（按拒绝收尾） */
/** 扩展贡献的声明式 AI 工具（A4；参数 schema 由 Rust 规范化） */
export interface AgentExtensionTool {
  name: string
  label: string
  description: string
  tier: 'read' | 'write'
  parameters: Record<string, unknown>
  extensionId: string
  extensionName: string
}

/** 已启用扩展贡献的 AI 工具列表 */
export function agentExtensionTools(): Promise<AgentExtensionTool[]> {
  return invoke<AgentExtensionTool[]>('agent_extension_tools')
}

/** 可用技能摘要（A4 渐进披露：只含名称 / 标题 / 描述 / 来源） */
export interface AgentSkillSummary {
  name: string
  title: string
  description: string
  /** pet / global / extension / builtin */
  source: string
  extensionId?: string | null
}

export interface AgentSkillDetail extends AgentSkillSummary {
  content: string
}

/** 当前可用技能目录（按优先级合并内置 / 扩展 / 全局 / 宠物单独设置） */
export function agentSkills(): Promise<AgentSkillSummary[]> {
  return invoke<AgentSkillSummary[]>('agent_skills')
}

/** 读取指定技能全文（`load_skill` 工具用） */
export function agentSkillGet(name: string): Promise<AgentSkillDetail> {
  return invoke<AgentSkillDetail>('agent_skill_get', { name })
}

/* -------------------------------------------------------------------------- */
/* 技能管理（按宠物打开 / 关闭 / 安装 / 导入）                                  */
/* -------------------------------------------------------------------------- */

/** 技能管理页的宠物选项 */
export interface PetSkillPet {
  petId: string
  name: string
  isCurrent: boolean
  /** 对这只宠物已启用的技能数 */
  enabledCount: number
  /** 可获取的技能总数 */
  totalCount: number
}

/** 某只宠物视角下的一项技能 */
export interface PetSkillItem {
  name: string
  title: string
  description: string
  source: 'builtin' | 'pet' | 'global' | 'extension'
  extensionId: string | null
  /** 是否 Agent 默认技能（内置） */
  builtin: boolean
  /** 是否已安装到这只宠物（内置与宠物专属恒为 true） */
  installed: boolean
  /** 是否对这只宠物启用 */
  enabled: boolean
}

/** 可管理的宠物列表（当前宠物置顶） */
export function skillPets(): Promise<PetSkillPet[]> {
  return invoke<PetSkillPet[]>('skill_pets')
}

/** 某只宠物视角的技能列表（含未安装 / 已关闭状态） */
export function skillListForPet(petId: string): Promise<PetSkillItem[]> {
  return invoke<PetSkillItem[]>('skill_list_for_pet', { petId })
}

/** 为某只宠物安装 / 卸载非内置技能（安装即启用）；返回刷新后的列表 */
export function skillSetInstalled(
  petId: string,
  name: string,
  installed: boolean,
): Promise<PetSkillItem[]> {
  return invoke<PetSkillItem[]>('skill_set_installed', { petId, name, installed })
}

/** 对某只宠物打开 / 关闭技能；返回刷新后的列表 */
export function skillSetEnabled(
  petId: string,
  name: string,
  enabled: boolean,
): Promise<PetSkillItem[]> {
  return invoke<PetSkillItem[]>('skill_set_enabled', { petId, name, enabled })
}

/** 读取某只宠物可获取技能的全文（技能管理页「查看」） */
export function skillDetailForPet(petId: string, name: string): Promise<AgentSkillDetail> {
  return invoke<AgentSkillDetail>('skill_detail_for_pet', { petId, name })
}

/** 把技能文件 / 技能目录导入全局技能池（导入后对所有宠物默认关闭） */
export function skillImport(source: string): Promise<AgentSkillSummary> {
  return invoke<AgentSkillSummary>('skill_import', { source })
}

/** 删除某只宠物专属目录里的技能（AI 自建 / 宠物专属技能可删；其它来源拒绝） */
export function skillDeleteForPet(petId: string, name: string): Promise<PetSkillItem[]> {
  return invoke<PetSkillItem[]>('skill_delete_for_pet', { petId, name })
}

/* -------------------------------------------------------------------------- */
/* 小工具能力契约与 AI 互通（Widget Broker，P0）                                */
/* -------------------------------------------------------------------------- */

/** 小工具动作摘要（系统提示词目录 / 设置页用） */
export interface WidgetAiActionBrief {
  name: string
  title: string
  /** read / write / external（动作危险标记由 dangerous 表示） */
  tier: string
  dangerous: boolean
}

/** 已向 AI 导出的小工具实例 */
export interface WidgetAiInstance {
  instanceId: string
  /** 小工具类型 id：todo / pomodoro / weather / sys / disk / clock */
  widget: string
  title: string
  visible: boolean
  /** 读取状态是否需要联网（离线模式下不可读） */
  stateExternal: boolean
  actions: WidgetAiActionBrief[]
  /** P2：开启「状态摘要注入」时的简短状态（未开启或读取失败为 null） */
  context?: string | null
}

/** 设置页「AI 可调用的小工具」一项 */
export interface WidgetAiSetting {
  widget: string
  title: string
  description: string
  enabled: boolean
  instanceCount: number
  stateExternal: boolean
  actions: WidgetAiActionBrief[]
}

/** 已向 AI 导出的小工具实例目录（Agent 系统提示词用） */
export function agentWidgetCatalog(): Promise<WidgetAiInstance[]> {
  return invoke<WidgetAiInstance[]>('agent_widget_catalog')
}

/** 设置页「AI 可调用的小工具」总览 */
export function widgetAiOverview(): Promise<WidgetAiSetting[]> {
  return invoke<WidgetAiSetting[]>('widget_ai_overview')
}

/** 开关某个小工具类型的 AI 能力，返回最新总览 */
export function widgetAiSetEnabled(widget: string, enabled: boolean): Promise<WidgetAiSetting[]> {
  return invoke<WidgetAiSetting[]>('widget_ai_set_enabled', { widget, enabled })
}

/** 是否开启「状态摘要注入」（P2；默认关闭） */
export function widgetAiContextGet(): Promise<boolean> {
  return invoke<boolean>('widget_ai_context_get')
}

/** 开关「状态摘要注入」 */
export function widgetAiContextSet(enabled: boolean): Promise<boolean> {
  return invoke<boolean>('widget_ai_context_set', { enabled })
}

/** 脚本小工具 Worker 回复 `widget:rpc`（bridge.widget.state/action） */
export function widgetRpcReply(
  requestId: string,
  ok: boolean,
  value: unknown,
  error: string | null,
): Promise<void> {
  return invoke<void>('widget_rpc_reply', { requestId, ok, value, error })
}

/** 已启用 MCP 服务器贡献的工具（A4；启动发现，失败的服务跳过） */
export interface AgentMcpTool {
  /** 暴露给模型的工具名：mcp_<服务器id>_<工具名> */
  exposedName: string
  /** MCP 服务器里的原始工具名 */
  originalName: string
  description: string
  inputSchema: Record<string, unknown>
  serverId: string
  serverName: string
}

export function agentMcpTools(): Promise<AgentMcpTool[]> {
  return invoke<AgentMcpTool[]>('agent_mcp_tools')
}

/** 测试一个已配置的 MCP 服务器并返回它的工具（设置页「测试」按钮） */
export function mcpServerTools(id: string): Promise<AgentMcpTool[]> {
  return invoke<AgentMcpTool[]>('mcp_server_tools', { id })
}

/** 前端回复 `ai:quick-chat`（扩展 `ai.chat` 能力宿主 RPC） */
export function aiQuickChatReply(
  requestId: string,
  ok: boolean,
  text: string | null,
  error: string | null,
): Promise<void> {
  return invoke<void>('ai_quick_chat_reply', { requestId, ok, text, error })
}

export function agentCancel(): Promise<void> {
  return invoke<void>('agent_cancel')
}

/** 是否已「一键禁用所有第三方扩展」 */
export function extensionAllDisabled(): Promise<boolean> {
  return invoke<boolean>('extension_all_disabled')
}

/** 切换「一键禁用所有第三方扩展」；会广播 extension:changed */
export function extensionSetAllDisabled(disabled: boolean): Promise<boolean> {
  return invoke<boolean>('extension_set_all_disabled', { disabled })
}

/* -------------------------------------------------------------------------- */
/* 定时任务（A5）                                                              */
/* -------------------------------------------------------------------------- */

export type TaskTriggerType = 'cron' | 'interval' | 'event' | 'manual'
export type TaskRunStatus = 'ok' | 'error' | 'skipped'

/** 定时任务（属于当前宠物；存储在其 data.db 的 tasks 表） */
export interface ScheduledTask {
  id: string
  name: string
  /** 触发后交给 AI 执行的内容 */
  prompt: string
  trigger: TaskTriggerType
  /** cron 表达式 / 间隔秒数 / 事件名（manual 为空串） */
  schedule: string
  enabled: boolean
  /** 静默模式：完成后只在托盘提示，不弹宠物气泡 */
  silent: boolean
  /** 执行连接 id（A6；null = 跟随宠物绑定 / 全局默认连接） */
  profileId: string | null
  /** 下次触发时间（ms）；manual / event / 关闭时为 null */
  nextRunAt: number | null
  lastRunAt: number | null
  lastStatus: TaskRunStatus | 'running' | null
  lastSummary: string | null
  createdAt: number
  updatedAt: number
}

export interface TaskInput {
  name: string
  prompt: string
  trigger: TaskTriggerType
  schedule: string
  enabled?: boolean
  silent?: boolean
  /** 执行连接 id（A6；null = 跟随宠物绑定 / 全局默认连接） */
  profileId?: string | null
}

export interface TaskRunInfo {
  id: number
  taskId: string
  taskName: string
  startedAt: number
  finishedAt: number | null
  status: TaskRunStatus
  summary: string
}

/** 调度线程广播的触发负载（事件 `task:trigger`） */
export interface TaskTriggerPayload {
  task: ScheduledTask
  runAt: number
  manual: boolean
}

export interface TaskReportResult {
  run: TaskRunInfo
  /** bubble（宠物气泡）/ tray（托盘提示） */
  mode: 'bubble' | 'tray'
  text: string
}

export function taskList(): Promise<ScheduledTask[]> {
  return invoke<ScheduledTask[]>('task_list')
}

export function taskCreate(input: TaskInput): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('task_create', { input })
}

export function taskUpdate(id: string, input: TaskInput): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('task_update', { id, input })
}

export function taskDelete(id: string): Promise<boolean> {
  return invoke<boolean>('task_delete', { id })
}

export function taskSetEnabled(id: string, enabled: boolean): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('task_set_enabled', { id, enabled })
}

/** 立即运行一次（未启用的任务也可以手动运行） */
export function taskRunNow(id: string): Promise<ScheduledTask> {
  return invoke<ScheduledTask>('task_run_now', { id })
}

export function taskRuns(taskId?: string | null, limit?: number): Promise<TaskRunInfo[]> {
  return invoke<TaskRunInfo[]>('task_runs', { taskId: taskId ?? null, limit: limit ?? null })
}

/** 任务执行完成回执（前端任务运行器调用）：写运行记录并汇报 */
export function taskReport(
  taskId: string,
  status: TaskRunStatus,
  summary: string,
): Promise<TaskReportResult> {
  return invoke<TaskReportResult>('task_report', { taskId, status, summary })
}

/** 触发一次自定义事件（触发源为 event 的任务） */
export function taskEmitEvent(name: string): Promise<void> {
  return invoke<void>('task_emit_event', { name })
}

/* -------------------------------------------------------------------------- */
/* 长期记忆审查（A5）                                                          */
/* -------------------------------------------------------------------------- */

export type MemoryScope = 'global' | 'workspace' | 'session'

export interface MemoryRecord {
  id: number
  scope: MemoryScope
  content: string
  createdAt: number
  updatedAt: number
}

export function memoryList(
  scope?: MemoryScope | null,
  query?: string | null,
  limit?: number,
): Promise<MemoryRecord[]> {
  return invoke<MemoryRecord[]>('memory_list', {
    scope: scope ?? null,
    query: query ?? null,
    limit: limit ?? null,
  })
}

export function memoryAdd(content: string, scope: MemoryScope): Promise<MemoryRecord> {
  return invoke<MemoryRecord>('memory_add', { content, scope })
}

export function memoryUpdate(id: number, content: string): Promise<MemoryRecord> {
  return invoke<MemoryRecord>('memory_update', { id, content })
}

export function memoryDelete(id: number): Promise<boolean> {
  return invoke<boolean>('memory_delete', { id })
}

/** 清空记忆（可按作用域）；返回删除条数 */
export function memoryClear(scope?: MemoryScope | null): Promise<number> {
  return invoke<number>('memory_clear', { scope: scope ?? null })
}

/** 检索要注入 system prompt 的记忆段落（空串 = 没有记忆） */
export function memoryPrompt(query: string, sessionId: string, limit?: number): Promise<string> {
  return invoke<string>('memory_prompt', { query, sessionId, limit: limit ?? null })
}

/* -------------------------------------------------------------------------- */
/* AI 用量与每日预算（A5）                                                     */
/* -------------------------------------------------------------------------- */

export interface UsageDay {
  day: string
  requests: number
  inputTokens: number
  outputTokens: number
  /** 估算费用（美元微元，1e-6 USD） */
  costMicros: number
}

export interface UsageModelRow {
  model: string
  requests: number
  inputTokens: number
  outputTokens: number
  costMicros: number
}

export interface BudgetStatus {
  dailyTokens: number
  action: BudgetAction
  usedTokens: number
  exceeded: boolean
}

export interface UsageSummary {
  today: UsageDay
  month: UsageDay
  /** 近 N 天（含今天），倒序 */
  days: UsageDay[]
  models: UsageModelRow[]
  budget: BudgetStatus
}

/** 记录一次模型请求用量（localPi 在 done 时调用；费用由前端按模型单价换算） */
export function aiRecordUsage(
  model: string,
  inputTokens: number,
  outputTokens: number,
  costMicros: number,
): Promise<void> {
  return invoke<void>('ai_record_usage', {
    model,
    inputTokens: Math.max(0, Math.round(inputTokens)),
    outputTokens: Math.max(0, Math.round(outputTokens)),
    costMicros: Math.max(0, Math.round(costMicros)),
  })
}

export interface UsageLogRow {
  id: number
  ts: number
  model: string
  inputTokens: number
  outputTokens: number
  costMicros: number
}

export function aiUsageSummary(days?: number): Promise<UsageSummary> {
  return invoke<UsageSummary>('ai_usage_summary', { days: days ?? null })
}

/** 最近按次用量明细（新 → 旧） */
export function aiUsageRecent(limit?: number): Promise<UsageLogRow[]> {
  return invoke<UsageLogRow[]>('ai_usage_recent', { limit: limit ?? null })
}

export function aiBudgetCheck(): Promise<BudgetStatus> {
  return invoke<BudgetStatus>('ai_budget_check')
}

/* -------------------------------------------------------------------------- */
/* 错误信息                                                                    */
/* -------------------------------------------------------------------------- */

/** 把任意异常转成可展示文案 */
export function describeError(err: unknown): string {
  if (err instanceof Error) return err.message
  if (typeof err === 'string') return err
  return String(err)
}
