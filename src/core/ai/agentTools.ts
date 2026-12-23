/**
 * Agent 模式的 26 个内置工具（A3 21 个 + 小工具能力契约 4 个 + 动态网页渲染 1 个，docs/05 §17 / §22 / §26）
 *
 * 口径：
 *   - 工具表与 Rust `src-tauri/src/agent.rs` 的 `TOOLS` 一一对应（名称、参数、用途）
 *   - 这里只声明工具 schema 并把调用原样转发给 Rust `agent_call`；
 *     **权限裁决、审批弹窗、执行、审计和宠物文件夹隔离都在 Rust 侧完成**
 *   - 前端 `beforeToolCall` 仍做一次白名单校验与单轮步数上限（双保险）
 *   - 不引入 pi 运行时（只 `import type`），预览 / 工具卡片可直接引用展示元数据
 */

import type { AgentTool } from '@mariozechner/pi-agent-core'

import { agentCall } from '../api'
import { L1_PET_CUES } from './tools'

export type AgentToolTier = 'auto' | 'confirm'

export type AgentToolName =
  | 'get_time'
  | 'get_system_status'
  | 'say_to_user'
  | 'set_pet_cue'
  | 'list_pet_actions'
  | 'play_pet_action'
  | 'list_skins'
  | 'set_skin'
  | 'list_dock_items'
  | 'launch_app'
  | 'list_recent_files'
  | 'read_file'
  | 'write_file'
  | 'edit_file'
  | 'list_dir'
  | 'search_files'
  | 'run_command'
  | 'http_fetch'
  | 'render_page'
  | 'memory_search'
  | 'memory_write'
  | 'list_extensions'
  | 'list_widgets'
  | 'widget_describe'
  | 'widget_read'
  | 'widget_call'

export interface AgentToolMeta {
  label: string
  /** 仅用于卡片展示 / 前端提示；实际是否弹窗由 Rust 按权限模式决定 */
  tier: AgentToolTier
  description: string
}

/** 工具卡片 / 系统提示词用的中文短名与说明（与 Rust `TOOLS` 同名同序） */
export const AGENT_TOOL_META: Record<AgentToolName, AgentToolMeta> = {
  get_time: {
    label: '查看时间',
    tier: 'auto',
    description: '获取本机当前的本地日期、时间、星期与时区。',
  },
  get_system_status: {
    label: '查看系统状态',
    tier: 'auto',
    description: '查看电脑当前状态摘要：CPU 占用、内存、磁盘与电池。只读，不修改任何设置。',
  },
  say_to_user: {
    label: '说句话',
    tier: 'auto',
    description: '让桌面宠物用头顶气泡对用户说一句话（简短提醒、问候或反馈，最多 100 字）。',
  },
  set_pet_cue: {
    label: '表演',
    tier: 'auto',
    description:
      '让宠物做一个语义表演：think（思考）、success（成功）、error（出错）、idle（回待机）、click（点击回应）、doubleClick（双击回应）、drop（拖放反馈）。可带 holdSec（1–60 秒，到点自动回待机）。',
  },
  list_pet_actions: {
    label: '查看可播动作',
    tier: 'auto',
    description: '列出当前皮肤可以播放的动作 id 与名字，供 play_pet_action 使用。',
  },
  play_pet_action: {
    label: '播放动作',
    tier: 'auto',
    description:
      '播放当前皮肤的一个预设动作。actionId 必须来自 list_pet_actions 的返回结果（或保留值 __idle__ 回到待机）。',
  },
  list_skins: {
    label: '查看皮肤',
    tier: 'auto',
    description: '列出已导入的皮肤（id、名称、类型），并标出当前正在使用的皮肤。',
  },
  set_skin: {
    label: '切换皮肤',
    tier: 'confirm',
    description: '把桌宠当前的皮肤切换为指定皮肤。id 必须来自 list_skins 的返回结果。',
  },
  list_dock_items: {
    label: '查看快捷通道',
    tier: 'auto',
    description:
      '列出快捷通道坞里的条目（id、名称、类型、分组）。不返回完整目标路径或命令行；用于找到用户想打开的应用 / 文件 / 目录 / 网址。',
  },
  launch_app: {
    label: '打开快捷通道条目',
    tier: 'confirm',
    description:
      '打开快捷通道坞里的某一个条目。只能传 list_dock_items 返回的 id，不能传路径、网址或命令行。',
  },
  list_recent_files: {
    label: '查看最近文件',
    tier: 'auto',
    description: '查看 Windows「最近使用的文件」列表（最近 15 条文件名与大致时间），只读。',
  },
  read_file: {
    label: '读取文件',
    tier: 'auto',
    description:
      '读取当前宠物文件夹内的文本文件（相对路径默认相对工作目录 workspace，可用 ../skills/<技能名>/SKILL.md 访问宠物自己的技能目录；最大 256 KB）。可传 offset（起始行，从 1 开始）与 limit（最多 400 行，默认 200）。不能读取宠物文件夹之外或绝对路径。',
  },
  write_file: {
    label: '写入文件',
    tier: 'confirm',
    description:
      '在当前宠物文件夹内写入文本文件（相对路径默认相对工作目录 workspace；写 ../skills/<技能名>/SKILL.md 即可给自己添加专属技能；最大 512 KB）。append 为 true 时追加到末尾，否则覆盖。会自动创建需要的子目录；不能写到宠物文件夹之外。',
  },
  edit_file: {
    label: '编辑文件',
    tier: 'confirm',
    description:
      '在当前宠物文件夹内的文本文件中，把 oldText 替换为 newText（默认相对工作目录 workspace，也可用 ../skills/... 编辑自己的技能）。默认要求 oldText 只出现一次；replaceAll 为 true 时替换全部。oldText 必须与文件内容完全一致。',
  },
  list_dir: {
    label: '列出目录',
    tier: 'auto',
    description:
      '列出当前宠物文件夹内某个目录（默认工作目录 workspace，相对路径；可用 .. 查看宠物文件夹根与 skills 目录）的文件与子目录。',
  },
  search_files: {
    label: '搜索文件',
    tier: 'auto',
    description:
      '在当前宠物文件夹（或其子目录 path，默认工作目录 workspace）内按文件名与文本内容搜索关键词 query，最多返回 50 条结果。',
  },
  run_command: {
    label: '执行命令',
    tier: 'confirm',
    description:
      '在 Agent 工作目录内执行一个程序（command 是程序名，例如 git、python、node，不能带路径或 shell 语法；参数放在 args 数组里，15 秒超时）。cwd 可选，是工作目录内的相对子目录。危险命令会强制单独确认。',
  },
  http_fetch: {
    label: '抓取网页',
    tier: 'confirm',
    description:
      '发起 HTTPS GET 请求并读取响应文本（最多 256 KB，不跟随重定向）。适合静态页面与 API；动态加载的网页改用 render_page。主机必须在设置的「允许访问的主机」白名单里。',
  },
  render_page: {
    label: '渲染网页',
    tier: 'confirm',
    description:
      '用本机无头浏览器（Edge / Chrome）打开 HTTPS 网页，等脚本异步加载完成后提取正文文本（适合单页应用 / 动态加载内容，返回文本上限 12000 字）。主机必须在设置的「允许访问的主机」白名单里；找不到浏览器时回退静态抓取。',
  },
  memory_search: {
    label: '搜索记忆',
    tier: 'auto',
    description:
      '根据关键词搜索本地记忆（global 全局 / workspace 工作区 / session 当前会话；默认全部），返回匹配的记忆条目。',
  },
  memory_write: {
    label: '写入记忆',
    tier: 'confirm',
    description:
      '把一条信息写入本地记忆（最多 2000 字）。scope 可选 global（全局，默认）/ workspace（工作区）/ session（当前会话）。相同内容重复写入不会产生重复条目。',
  },
  list_extensions: {
    label: '查看扩展',
    tier: 'auto',
    description: '列出已安装的第三方扩展（名称、版本、类型、是否启用），只读。',
  },
  list_widgets: {
    label: '查看小工具',
    tier: 'auto',
    description:
      '列出已向 AI 开放能力的桌面小工具实例（待办、番茄钟、天气、系统、磁盘、时钟）及每个实例可用的动作摘要。只读。',
  },
  widget_describe: {
    label: '小工具能力',
    tier: 'auto',
    description:
      '查看某个小工具的完整能力契约（动作列表、每个动作的参数 JSON Schema 与权限档位）。在不确定 widget_call 的参数时先调用它。',
  },
  widget_read: {
    label: '读取小工具状态',
    tier: 'auto',
    description:
      '读取一个小工具实例的当前状态（如待办列表、番茄钟剩余时间、系统占用、天气）。widget 传小工具类型（如 todo / pomodoro / weather）；同类有多个实例时用 instanceId 指定（来自 list_widgets）。天气读取需要联网。',
  },
  widget_call: {
    label: '操作小工具',
    tier: 'confirm',
    description:
      '执行小工具声明的动作，例如待办 add / toggle / remove / clear_done / clear，番茄钟 start / stop / set_mode / set_durations，天气 set_city。参数与权限档位见 widget_describe；写操作会按权限模式请求确认，危险动作（如清空待办）每次单独确认。',
  },
}

export const AGENT_TOOL_NAMES = Object.keys(AGENT_TOOL_META) as AgentToolName[]

/** 是否在 Agent 工具白名单里 */
export function isAgentToolName(name: string): name is AgentToolName {
  return Object.prototype.hasOwnProperty.call(AGENT_TOOL_META, name)
}

/** 工具的 UI 短名；未知工具返回原名 */
export function agentToolLabel(name: string): string {
  return isAgentToolName(name) ? AGENT_TOOL_META[name].label : name
}

/** 工具展示层级；未知工具返回 null */
export function agentToolTier(name: string): AgentToolTier | null {
  return isAgentToolName(name) ? AGENT_TOOL_META[name].tier : null
}

/* -------------------------------------------------------------------------- */
/* 展示与审计摘要                                                              */
/* -------------------------------------------------------------------------- */

function asRecord(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {}
}

function asText(value: unknown): string {
  return typeof value === 'string' ? value.trim() : ''
}

function oneLine(value: string, max: number): string {
  const flat = value.replace(/\s+/g, ' ').trim()
  return flat.length > max ? `${flat.slice(0, max)}…` : flat
}

const ACTION_IDLE = '__idle__'

/** 工具卡片用的简短参数描述（如「读取文件 notes/todo.md」「执行命令 git status」） */
export function describeAgentToolCall(name: string, args: unknown): string {
  const a = asRecord(args)
  switch (name) {
    case 'say_to_user':
      return a.text ? `说：${oneLine(asText(a.text), 28)}` : ''
    case 'set_pet_cue': {
      const cue = oneLine(asText(a.cue), 20)
      const hold =
        typeof a.holdSec === 'number' && Number.isFinite(a.holdSec)
          ? `，保持 ${Math.round(a.holdSec)} 秒`
          : ''
      return cue ? `表演 ${cue}${hold}` : ''
    }
    case 'play_pet_action': {
      const id = oneLine(asText(a.actionId), 32)
      if (!id) return ''
      return id === ACTION_IDLE ? '回到待机' : id
    }
    case 'get_time':
      return '本地日期 / 时间 / 星期'
    case 'get_system_status':
      return 'CPU / 内存 / 磁盘 / 电池'
    case 'list_pet_actions':
      return '当前皮肤可播动作'
    case 'list_skins':
      return '已导入皮肤'
    case 'set_skin': {
      const id = oneLine(asText(a.id), 28)
      return id ? `切换到 ${id}` : ''
    }
    case 'list_dock_items':
      return '快捷通道坞条目'
    case 'launch_app': {
      const id = oneLine(asText(a.id), 24)
      return id ? `条目 ${id}` : ''
    }
    case 'list_recent_files':
      return 'Windows 最近使用的文件'
    case 'read_file': {
      const path = oneLine(asText(a.path), 36)
      if (!path) return ''
      const offset =
        typeof a.offset === 'number' && a.offset > 1 ? `（第 ${Math.round(a.offset)} 行起）` : ''
      return `${path}${offset}`
    }
    case 'write_file': {
      const path = oneLine(asText(a.path), 36)
      if (!path) return ''
      const bytes = typeof a.content === 'string' ? new TextEncoder().encode(a.content).length : 0
      return `${a.append === true ? '追加' : '写入'} ${path}（${bytes} 字节）`
    }
    case 'edit_file': {
      const path = oneLine(asText(a.path), 36)
      return path ? `编辑 ${path}` : ''
    }
    case 'list_dir': {
      const path = oneLine(asText(a.path), 36)
      return path || '工作目录'
    }
    case 'search_files': {
      const query = oneLine(asText(a.query), 24)
      const path = oneLine(asText(a.path), 20)
      if (!query) return ''
      return `搜「${query}」${path ? ` · ${path}` : ''}`
    }
    case 'run_command': {
      const command = oneLine(asText(a.command), 24)
      if (!command) return ''
      const list = Array.isArray(a.args) ? a.args.map((item) => oneLine(String(item), 40)) : []
      const argv = [command, ...list].join(' ')
      const cwd = oneLine(asText(a.cwd), 20)
      return oneLine(`${argv}${cwd ? `（在 ${cwd}）` : ''}`, 56)
    }
    case 'http_fetch':
      return oneLine(asText(a.url), 48)
    case 'render_page': {
      const url = oneLine(asText(a.url), 48)
      const wait =
        typeof a.waitMs === 'number' && a.waitMs > 0 ? `（等待 ${Math.round(a.waitMs)} ms）` : ''
      return url ? `${url}${wait}` : ''
    }
    case 'memory_search': {
      const query = oneLine(asText(a.query), 28)
      return query ? `搜记忆「${query}」` : ''
    }
    case 'memory_write': {
      const content = oneLine(asText(a.content), 28)
      const scope = a.scope === 'workspace' ? '工作区' : a.scope === 'session' ? '会话' : '全局'
      return content ? `写入记忆（${scope}）：${content}` : `写入记忆（${scope}）`
    }
    case 'list_extensions':
      return '已安装扩展'
    case 'list_widgets':
      return '桌面小工具能力目录'
    case 'widget_describe': {
      const widget = oneLine(asText(a.widget), 24)
      return widget ? `查看 ${widget} 的能力` : '查看小工具能力'
    }
    case 'widget_read': {
      const widget = oneLine(asText(a.widget), 24)
      const instance = oneLine(asText(a.instanceId), 28)
      return widget ? `读取 ${widget}${instance ? `（${instance}）` : ''} 状态` : ''
    }
    case 'widget_call': {
      const widget = oneLine(asText(a.widget), 20)
      const action = oneLine(asText(a.action), 20)
      return widget && action ? `${widget} · ${action}` : widget || action || ''
    }
    default:
      return ''
  }
}

/** 前端审计日志用的脱敏参数摘要（单行、≤100 字，不含大段文本全文） */
export function agentAuditDigest(name: string, args: unknown): string {
  const a = asRecord(args)
  let raw = ''
  switch (name) {
    case 'say_to_user':
      raw = `text=${asText(a.text)}`
      break
    case 'set_pet_cue':
      raw = `cue=${asText(a.cue)} holdSec=${typeof a.holdSec === 'number' ? Math.round(a.holdSec) : ''}`
      break
    case 'play_pet_action':
      raw = `actionId=${asText(a.actionId)}`
      break
    case 'set_skin':
      raw = `id=${asText(a.id)}`
      break
    case 'launch_app':
      raw = `id=${asText(a.id)}`
      break
    case 'read_file':
    case 'write_file':
    case 'edit_file':
    case 'list_dir':
      raw = `path=${asText(a.path)}${typeof a.content === 'string' ? ` bytes=${a.content.length}` : ''}`
      break
    case 'search_files':
      raw = `query=${asText(a.query)} path=${asText(a.path)}`
      break
    case 'run_command':
      raw = `command=${asText(a.command)} args=${Array.isArray(a.args) ? a.args.length : 0} cwd=${asText(a.cwd)}`
      break
    case 'http_fetch':
      raw = `url=${asText(a.url)}`
      break
    case 'render_page':
      raw = `url=${asText(a.url)} waitMs=${typeof a.waitMs === 'number' ? Math.round(a.waitMs) : ''}`
      break
    case 'memory_search':
      raw = `query=${asText(a.query)} scope=${asText(a.scope) || 'all'}`
      break
    case 'memory_write':
      raw = `scope=${asText(a.scope) || 'global'} chars=${asText(a.content).length}`
      break
    case 'widget_describe':
      raw = `widget=${asText(a.widget)}`
      break
    case 'widget_read':
      raw = `widget=${asText(a.widget)} instance=${asText(a.instanceId)}`
      break
    case 'widget_call':
      raw = `widget=${asText(a.widget)} action=${asText(a.action)} instance=${asText(a.instanceId)}`
      break
    default:
      return ''
  }
  return oneLine(raw, 100)
}

/* -------------------------------------------------------------------------- */
/* 工具声明与执行                                                              */
/* -------------------------------------------------------------------------- */

export interface AgentToolDeps {
  /** 转发给 Rust `agent_call`；失败时 reject（中文原因） */
  agentCall: (sessionId: string, name: string, args: unknown) => Promise<string>
}

const DEFAULT_DEPS: AgentToolDeps = { agentCall }

const NO_PARAMS: Record<string, unknown> = {
  type: 'object',
  properties: {},
  additionalProperties: false,
}

interface AgentToolSpec {
  name: AgentToolName
  parameters: Record<string, unknown>
}

const AGENT_TOOL_SPECS: AgentToolSpec[] = [
  { name: 'get_time', parameters: NO_PARAMS },
  { name: 'get_system_status', parameters: NO_PARAMS },
  {
    name: 'say_to_user',
    parameters: {
      type: 'object',
      properties: {
        text: { type: 'string', description: '要对用户说的话，1–100 字，适合一行气泡显示' },
      },
      required: ['text'],
      additionalProperties: false,
    },
  },
  {
    name: 'set_pet_cue',
    parameters: {
      type: 'object',
      properties: {
        cue: { type: 'string', enum: [...L1_PET_CUES], description: '语义表演类型' },
        holdSec: {
          type: 'number',
          minimum: 1,
          maximum: 60,
          description: '可选：保持秒数（1–60），到点自动回待机',
        },
      },
      required: ['cue'],
      additionalProperties: false,
    },
  },
  { name: 'list_pet_actions', parameters: NO_PARAMS },
  {
    name: 'play_pet_action',
    parameters: {
      type: 'object',
      properties: {
        actionId: {
          type: 'string',
          description: '动作 id，必须来自 list_pet_actions 的返回结果；或用 __idle__ 回到待机',
        },
      },
      required: ['actionId'],
      additionalProperties: false,
    },
  },
  { name: 'list_skins', parameters: NO_PARAMS },
  {
    name: 'set_skin',
    parameters: {
      type: 'object',
      properties: {
        id: { type: 'string', description: '皮肤 id，必须来自 list_skins 的返回结果' },
      },
      required: ['id'],
      additionalProperties: false,
    },
  },
  { name: 'list_dock_items', parameters: NO_PARAMS },
  {
    name: 'launch_app',
    parameters: {
      type: 'object',
      properties: {
        id: {
          type: 'string',
          description: '快捷通道条目 id，必须来自 list_dock_items 的返回结果',
        },
      },
      required: ['id'],
      additionalProperties: false,
    },
  },
  { name: 'list_recent_files', parameters: NO_PARAMS },
  {
    name: 'read_file',
    parameters: {
      type: 'object',
      properties: {
        path: {
          type: 'string',
          description:
            '相对路径，默认相对工作目录 workspace（如 notes/todo.md）；../skills/<技能名>/SKILL.md 指向当前宠物自己的技能目录',
        },
        offset: { type: 'integer', minimum: 1, description: '可选：从第几行开始读取（从 1 开始）' },
        limit: {
          type: 'integer',
          minimum: 1,
          maximum: 400,
          description: '可选：最多读取多少行（默认 200，上限 400）',
        },
      },
      required: ['path'],
      additionalProperties: false,
    },
  },
  {
    name: 'write_file',
    parameters: {
      type: 'object',
      properties: {
        path: { type: 'string', description: '相对工作目录的文件路径，例如 notes/todo.md' },
        content: { type: 'string', description: '要写入的文本内容（最大 512 KB）' },
        append: { type: 'boolean', description: '可选：true 时追加到文件末尾，默认覆盖' },
      },
      required: ['path', 'content'],
      additionalProperties: false,
    },
  },
  {
    name: 'edit_file',
    parameters: {
      type: 'object',
      properties: {
        path: {
          type: 'string',
          description:
            '相对路径，默认相对工作目录 workspace；../skills/<技能名>/SKILL.md 指向当前宠物自己的技能目录',
        },
        oldText: { type: 'string', description: '要被替换的原文（必须与文件内容完全一致）' },
        newText: { type: 'string', description: '替换后的新文本' },
        replaceAll: {
          type: 'boolean',
          description: '可选：true 时替换所有匹配，默认只允许唯一匹配',
        },
      },
      required: ['path', 'oldText', 'newText'],
      additionalProperties: false,
    },
  },
  {
    name: 'list_dir',
    parameters: {
      type: 'object',
      properties: {
        path: {
          type: 'string',
          description: '可选：相对路径（默认相对工作目录 workspace）；.. 表示宠物文件夹根',
        },
      },
      additionalProperties: false,
    },
  },
  {
    name: 'search_files',
    parameters: {
      type: 'object',
      properties: {
        query: { type: 'string', description: '搜索关键词（文件名或文本内容，最多 100 字）' },
        path: {
          type: 'string',
          description:
            '可选：相对工作目录的起始子目录，省略表示整个工作目录；.. 表示整个宠物文件夹',
        },
      },
      required: ['query'],
      additionalProperties: false,
    },
  },
  {
    name: 'run_command',
    parameters: {
      type: 'object',
      properties: {
        command: {
          type: 'string',
          description: '程序名，例如 git、python、node（不能带路径或 shell 语法）',
        },
        args: {
          type: 'array',
          items: { type: 'string' },
          description: '可选：传给程序的参数列表（每个参数一个字符串，不经 shell 解析）',
        },
        cwd: { type: 'string', description: '可选：相对工作目录的工作子目录，默认工作目录根' },
      },
      required: ['command'],
      additionalProperties: false,
    },
  },
  {
    name: 'http_fetch',
    parameters: {
      type: 'object',
      properties: {
        url: { type: 'string', description: 'https:// 开头的完整网址，主机必须在白名单里' },
      },
      required: ['url'],
      additionalProperties: false,
    },
  },
  {
    name: 'render_page',
    parameters: {
      type: 'object',
      properties: {
        url: { type: 'string', description: 'https:// 开头的完整网址，主机必须在白名单里' },
        waitMs: {
          type: 'integer',
          minimum: 0,
          maximum: 15000,
          description: '可选：等待异步加载的毫秒数（默认 4000，上限 15000）',
        },
      },
      required: ['url'],
      additionalProperties: false,
    },
  },
  {
    name: 'memory_search',
    parameters: {
      type: 'object',
      properties: {
        query: { type: 'string', description: '搜索关键词（多个词用空格分隔，需同时命中）' },
        scope: {
          type: 'string',
          enum: ['global', 'workspace', 'session'],
          description: '可选：限定记忆范围，省略表示全部',
        },
        limit: {
          type: 'integer',
          minimum: 1,
          maximum: 10,
          description: '可选：返回条数（默认 5，上限 10）',
        },
      },
      required: ['query'],
      additionalProperties: false,
    },
  },
  {
    name: 'memory_write',
    parameters: {
      type: 'object',
      properties: {
        content: { type: 'string', description: '要记住的内容（最多 2000 字）' },
        scope: {
          type: 'string',
          enum: ['global', 'workspace', 'session'],
          description: '可选：global 全局（默认）/ workspace 工作区 / session 当前会话',
        },
      },
      required: ['content'],
      additionalProperties: false,
    },
  },
  { name: 'list_extensions', parameters: NO_PARAMS },
  { name: 'list_widgets', parameters: NO_PARAMS },
  {
    name: 'widget_describe',
    parameters: {
      type: 'object',
      properties: {
        widget: {
          type: 'string',
          description:
            '小工具类型 id，来自 list_widgets 的 widget 字段（如 todo、pomodoro、weather）',
        },
      },
      required: ['widget'],
      additionalProperties: false,
    },
  },
  {
    name: 'widget_read',
    parameters: {
      type: 'object',
      properties: {
        widget: {
          type: 'string',
          description: '小工具类型 id（如 todo、pomodoro、weather、sys、disk、clock）',
        },
        instanceId: {
          type: 'string',
          description: '可选：实例 id（同类有多个实例时必须指定，来自 list_widgets）',
        },
      },
      required: ['widget'],
      additionalProperties: false,
    },
  },
  {
    name: 'widget_call',
    parameters: {
      type: 'object',
      properties: {
        widget: { type: 'string', description: '小工具类型 id（如 todo、pomodoro、weather）' },
        action: {
          type: 'string',
          description:
            '动作名，必须来自 list_widgets / widget_describe（如 add、toggle、start、set_city）',
        },
        instanceId: {
          type: 'string',
          description: '可选：实例 id（同类有多个实例时必填）',
        },
        args: { type: 'object', description: '可选：动作参数对象（字段见 widget_describe）' },
      },
      required: ['widget', 'action'],
      additionalProperties: false,
    },
  },
]

/** 把一次工具调用转给 Rust 后端；处理 signal 中止（避免刚中止又发起审批窗） */
async function callAgentBackend(
  sessionId: string,
  name: string,
  params: unknown,
  signal: AbortSignal | undefined,
  deps: AgentToolDeps,
): Promise<string> {
  if (signal?.aborted) throw new Error('操作已取消，未执行。')
  const args = asRecord(params)
  const pending = deps.agentCall(sessionId, name, args)
  if (!signal) return pending
  return new Promise<string>((resolve, reject) => {
    let settled = false
    const onAbort = (): void => {
      if (settled) return
      settled = true
      reject(new Error('操作已取消，未执行。'))
    }
    signal.addEventListener('abort', onAbort, { once: true })
    if (signal.aborted) onAbort()
    pending.then(
      (value) => {
        if (settled) return
        settled = true
        signal.removeEventListener('abort', onAbort)
        resolve(value)
      },
      (err: unknown) => {
        if (settled) return
        settled = true
        signal.removeEventListener('abort', onAbort)
        reject(err instanceof Error ? err : new Error(String(err)))
      },
    )
  })
}

function toAgentTool(spec: AgentToolSpec, sessionId: string, deps: AgentToolDeps): AgentTool {
  const meta = AGENT_TOOL_META[spec.name]
  return {
    name: spec.name,
    label: meta.label,
    description: meta.description,
    parameters: spec.parameters as unknown as AgentTool['parameters'],
    execute: async (_toolCallId, params, signal) => {
      let text: string
      try {
        text = await callAgentBackend(sessionId, spec.name, params, signal, deps)
      } catch (err) {
        const message =
          typeof err === 'string'
            ? err
            : err instanceof Error && err.message
              ? err.message
              : `工具 ${spec.name} 执行失败`
        throw new Error(message)
      }
      return {
        content: [{ type: 'text' as const, text }],
        details: { ok: true },
      }
    },
  }
}

/* -------------------------------------------------------------------------- */
/* A4：扩展贡献的 AI 工具与渐进披露技能工具                                     */
/* -------------------------------------------------------------------------- */

/** 技能加载工具名（前端本地工具，不经过 Rust agent_call） */
export const LOAD_SKILL_TOOL_NAME = 'load_skill'

/** 扩展工具的结构形状（与 `AgentExtensionTool` 兼容） */
export interface AgentExtensionToolInfo {
  name: string
  label: string
  description: string
  tier: 'read' | 'write'
  parameters: Record<string, unknown>
  extensionId?: string
  extensionName?: string
}

/**
 * 扩展贡献的声明式 AI 工具（A4）：与内置工具同一套展示与执行链路，
 * 执行委托给 Rust `agent_call`（权限 / 审批 / 审计都在 Rust；这里只转发）。
 */
export function createExtensionAgentTools(
  infos: AgentExtensionToolInfo[],
  sessionId: string,
  overrides: Partial<AgentToolDeps> = {},
): AgentTool[] {
  const deps: AgentToolDeps = { ...DEFAULT_DEPS, ...overrides }
  return infos.map((info): AgentTool => {
    const raw = asRecord(info.parameters)
    const properties = asRecord(raw.properties)
    const required = Array.isArray(raw.required)
      ? raw.required.filter((item): item is string => typeof item === 'string')
      : []
    return {
      name: info.name,
      label: info.label,
      description: info.extensionName
        ? `${info.description}（来自扩展「${info.extensionName}」）`
        : info.description,
      parameters: {
        type: 'object',
        properties,
        ...(required.length > 0 ? { required } : {}),
        additionalProperties: false,
      } as unknown as AgentTool['parameters'],
      execute: async (_toolCallId, params, signal) => {
        let text: string
        try {
          text = await callAgentBackend(sessionId, info.name, params, signal, deps)
        } catch (err) {
          const message =
            typeof err === 'string'
              ? err
              : err instanceof Error && err.message
                ? err.message
                : `工具 ${info.name} 执行失败`
          throw new Error(message)
        }
        return {
          content: [{ type: 'text' as const, text }],
          details: { ok: true },
        }
      },
    }
  })
}

export interface AgentSkillLookup {
  loadSkill: (name: string) => Promise<{
    name: string
    title?: string
    description?: string
    content: string
  }>
}

/**
 * 技能加载工具（A4 渐进披露）：系统提示词里只列技能目录，模型需要时调用本工具读取全文。
 * 直接读 Rust `agent_skill_get`，不占用 Rust 的 Agent 工具白名单。
 */
export function createLoadSkillTool(opts: AgentSkillLookup): AgentTool {
  return {
    name: LOAD_SKILL_TOOL_NAME,
    label: '加载技能',
    description:
      '读取一个可用技能的完整说明（渐进披露：先看系统提示词的技能目录，判断与当前任务相关时再用技能名加载完整内容）。',
    parameters: {
      type: 'object',
      properties: {
        name: { type: 'string', description: '技能名，必须来自系统提示词里的技能目录' },
      },
      required: ['name'],
      additionalProperties: false,
    } as unknown as AgentTool['parameters'],
    execute: async (_toolCallId, params, signal) => {
      if (signal?.aborted) throw new Error('操作已取消，未执行。')
      const name = asText(asRecord(params).name)
      if (!name) throw new Error('缺少技能名 name')
      const detail = await opts.loadSkill(name)
      const header = `# 技能：${detail.title || detail.name}${
        detail.description ? `\n> ${detail.description}` : ''
      }\n\n`
      return {
        content: [{ type: 'text' as const, text: `${header}${detail.content}` }],
        details: { ok: true },
      }
    },
  }
}

/**
 * 创建 Agent 模式的工具表（每次 `stream()` 新建一份）
 *
 * `sessionId` 随 `agent_call` 一起传给 Rust，用于会话级授权与 session 记忆。
 */
export function createAgentTools(
  sessionId: string,
  overrides: Partial<AgentToolDeps> = {},
): AgentTool[] {
  const deps: AgentToolDeps = { ...DEFAULT_DEPS, ...overrides }
  return AGENT_TOOL_SPECS.map((spec) => toAgentTool(spec, sessionId, deps))
}

/** 工具表里的工具名（用于测试 / 文档核对白名单） */
export function agentToolNames(): AgentToolName[] {
  return [...AGENT_TOOL_NAMES]
}
