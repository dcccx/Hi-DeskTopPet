/**
 * L1 轻量伴侣：白名单工具（A2，docs/05 §12.2）
 *
 * 口径：
 *   - 工具表**硬编码**在本文件，不随扩展 / 人格 / 配置增加
 *   - `auto` 层（只读 / 表现类）静默执行；`confirm` 层（写 / 外部副作用）每次都要
 *     用户在聊天窗里点「允许一次」，没有「一律允许」
 *   - 模型只能看到并调用这里列出的工具；白名单外的调用会被 `localPi` 的
 *     `beforeToolCall` 直接拒绝（不弹确认框）
 *   - 工具本身不依赖模型厂商：换后端只影响调度层，不影响这里
 *
 * 这个文件会 import `@/core/api`（只在真实窗口 / 测试注入 deps 时执行），
 * 不引入 pi 运行时（只 `import type`），宠物窗口 / 预览不会因此加载 pi。
 */

import type { AgentTool } from '@mariozechner/pi-agent-core'

import {
  dockLaunch,
  dockList,
  petActions,
  petCue,
  petPlayAction,
  sayBubble,
  sysStats,
  type DockItem,
  type SysStats,
} from '../api'

/* -------------------------------------------------------------------------- */
/* 类型与常量                                                                  */
/* -------------------------------------------------------------------------- */

export type L1ToolTier = 'auto' | 'confirm'

export type L1ToolName =
  | 'get_time'
  | 'get_system_status'
  | 'say_to_user'
  | 'set_pet_cue'
  | 'list_pet_actions'
  | 'play_pet_action'
  | 'list_dock_items'
  | 'open_dock_item'

/** 允许 `set_pet_cue` 使用的语义 cue（与 Rust `canonical_cue` / PetDirector 对齐） */
export const L1_PET_CUES = [
  'think',
  'success',
  'error',
  'idle',
  'click',
  'doubleClick',
  'drop',
] as const

/** 「回到待机」的保留动作 id（与 `core/renderer/types.ts` 一致） */
const ACTION_IDLE = '__idle__'

/** 工具卡片 / 审批卡片用的中文短名与审批层级 */
export interface L1ToolMeta {
  label: string
  tier: L1ToolTier
  /** 发给模型的说明（也用于无障碍描述） */
  description: string
}

export const L1_TOOL_META: Record<L1ToolName, L1ToolMeta> = {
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
    description: '让桌面宠物用头顶气泡对用户说一句话（适合简短提醒、问候或反馈，最多 100 字）。',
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
  list_dock_items: {
    label: '查看快捷通道',
    tier: 'confirm',
    description:
      '列出快捷通道坞里的条目（id、名称、类型、分组）。不返回完整目标路径或命令行；用于找到用户想打开的应用 / 文件 / 目录 / 网址。',
  },
  open_dock_item: {
    label: '打开快捷通道条目',
    tier: 'confirm',
    description:
      '打开快捷通道坞里的某一个条目。需要用户每次都确认；只能传 list_dock_items 返回的 id，不能传路径、网址或命令行。',
  },
}

export const L1_TOOL_NAMES = Object.keys(L1_TOOL_META) as L1ToolName[]

/** 工具的审批层级；不在白名单里返回 null */
export function l1ToolTier(name: string): L1ToolTier | null {
  return name in L1_TOOL_META ? L1_TOOL_META[name as L1ToolName].tier : null
}

/** 工具的 UI 短名；未知工具返回原名 */
export function l1ToolLabel(name: string): string {
  return name in L1_TOOL_META ? L1_TOOL_META[name as L1ToolName].label : name
}

/* -------------------------------------------------------------------------- */
/* 依赖注入（测试在 Node 里替换成 mock；生产直接走 Tauri 命令）                  */
/* -------------------------------------------------------------------------- */

export interface L1ActionInfo {
  id: string
  label: string
  kind: string
}

export interface L1ToolDeps {
  now: () => Date
  sysStats: () => Promise<SysStats>
  sayBubble: (text: string, durationMs?: number) => Promise<string>
  petCue: (cue: string, holdSec?: number) => Promise<void>
  petActions: () => Promise<{ skinId: string | null; actions: L1ActionInfo[] }>
  petPlayAction: (actionId: string) => Promise<void>
  dockList: () => Promise<DockItem[]>
  dockLaunch: (id: string) => Promise<void>
}

/** 生产默认依赖：直接调 `core/api` 的 Tauri 命令 */
const DEFAULT_DEPS: L1ToolDeps = {
  now: () => new Date(),
  sysStats,
  sayBubble,
  petCue,
  petActions,
  petPlayAction,
  dockList,
  dockLaunch,
}

/* -------------------------------------------------------------------------- */
/* 审计摘要（只留可安全写日志的短字段，不含对话全文 / 完整路径）                  */
/* -------------------------------------------------------------------------- */

/** 给工具卡片用的简短参数描述（如「表演 success」「说：该喝水啦」） */
export function describeL1ToolCall(name: string, args: unknown): string {
  const a = asRecord(args)
  switch (name) {
    case 'say_to_user':
      return `说：${oneLine(asText(a.text), 28)}`
    case 'set_pet_cue': {
      const cue = oneLine(asText(a.cue), 20)
      const hold =
        typeof a.holdSec === 'number' && Number.isFinite(a.holdSec)
          ? `，保持 ${Math.round(a.holdSec)} 秒`
          : ''
      return cue ? `表演 ${cue}${hold}` : ''
    }
    case 'play_pet_action': {
      const id = oneLine(asText(a.actionId), 36)
      if (!id) return ''
      return id === ACTION_IDLE ? '回到待机' : id
    }
    case 'open_dock_item':
      return `条目 ${oneLine(asText(a.id), 24)}`
    case 'get_time':
      return '本地日期 / 时间 / 星期'
    case 'get_system_status':
      return 'CPU / 内存 / 磁盘 / 电池'
    case 'list_pet_actions':
      return '当前皮肤可播动作'
    case 'list_dock_items':
      return '快捷通道坞条目'
    default:
      return ''
  }
}

/** 审计日志用的脱敏参数摘要（单行、限长） */
export function auditArgsDigest(name: string, args: unknown): string {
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
    case 'open_dock_item':
      raw = `id=${asText(a.id)}`
      break
    default:
      return ''
  }
  return oneLine(raw, 100)
}

/* -------------------------------------------------------------------------- */
/* 工具实现                                                                    */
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

function pad2(value: number): string {
  return String(value).padStart(2, '0')
}

const WEEKDAYS = ['星期日', '星期一', '星期二', '星期三', '星期四', '星期五', '星期六']

function formatLocalTime(date: Date): string {
  const offsetMin = -date.getTimezoneOffset()
  const sign = offsetMin >= 0 ? '+' : '-'
  const abs = Math.abs(offsetMin)
  const tz = Intl.DateTimeFormat().resolvedOptions().timeZone || '未知时区'
  return (
    `本机本地时间：${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ` +
    `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())} ` +
    `${WEEKDAYS[date.getDay()] ?? ''}（UTC${sign}${pad2(Math.floor(abs / 60))}:${pad2(abs % 60)}，时区 ${tz}）`
  )
}

function toGb(bytes: number): string {
  return (bytes / 1024 ** 3).toFixed(1)
}

function percent(used: number, total: number): string {
  return total > 0 ? `${Math.round((used / total) * 100)}%` : '未知'
}

function formatSystemStatus(s: SysStats): string {
  const lines: string[] = []
  const power = (value: number | null | undefined, reason: string): string =>
    typeof value === 'number' ? `${value.toFixed(1)} W` : `不可用（${reason}）`
  lines.push(
    `CPU 占用：${typeof s.cpu === 'number' ? `${Math.round(s.cpu)}%` : '暂时未知（首次采样）'}，功耗：${power(
      s.cpuPower,
      '未接入硬件传感器',
    )}`,
  )
  lines.push(
    `内存：已用 ${toGb(s.memoryUsed)} GB / 共 ${toGb(s.memoryTotal)} GB（${percent(s.memoryUsed, s.memoryTotal)}）`,
  )
  lines.push(
    `GPU：占用 ${typeof s.gpu === 'number' ? `${Math.round(s.gpu)}%` : '未检测到或暂时未知'}，功耗：${power(
      s.gpuPower,
      '仅支持 NVIDIA',
    )}`,
  )
  if (s.disks && s.disks.length > 0) {
    lines.push(`磁盘（共 ${s.disks.length} 个）：`)
    for (const d of s.disks) {
      const label = d.label.trim() ? ` ${d.label.trim()}` : ''
      lines.push(
        `- ${d.name}（${d.kind}${label}）：已用 ${toGb(d.used)} GB / 共 ${toGb(d.total)} GB，剩余 ${toGb(
          d.free,
        )} GB（${percent(d.used, d.total)}）`,
      )
    }
  } else {
    lines.push(
      `磁盘（应用所在盘）：已用 ${toGb(s.diskUsed)} GB / 共 ${toGb(s.diskTotal)} GB（${percent(s.diskUsed, s.diskTotal)}）`,
    )
  }
  if (typeof s.batteryPercent === 'number') {
    const charging = s.onAc ? '，已接电源' : ''
    const remain =
      typeof s.batterySeconds === 'number' && s.batterySeconds > 0 && !s.onAc
        ? `，预计剩余 ${Math.floor(s.batterySeconds / 3600)} 小时 ${Math.round((s.batterySeconds % 3600) / 60)} 分`
        : ''
    lines.push(`电池：${s.batteryPercent}%${charging}${remain}`)
  } else {
    lines.push('电池：未检测到电池（台式机或读不到）')
  }
  return lines.join('\n')
}

function kindLabel(kind: string): string {
  switch (kind) {
    case 'app':
      return '程序'
    case 'file':
      return '文件'
    case 'folder':
    case 'dir':
      return '目录'
    case 'url':
      return '网址'
    default:
      return kind || '未知'
  }
}

type L1ToolExecute = (
  args: Record<string, unknown>,
  signal?: AbortSignal,
) => Promise<{ text: string; details?: Record<string, unknown> }>

interface L1ToolSpec {
  name: L1ToolName
  label: string
  tier: L1ToolTier
  description: string
  parameters: Record<string, unknown>
  execute: L1ToolExecute
}

const NO_PARAMS: Record<string, unknown> = {
  type: 'object',
  properties: {},
  additionalProperties: false,
}

function buildSpecs(deps: L1ToolDeps): L1ToolSpec[] {
  const meta = (name: L1ToolName): L1ToolMeta => L1_TOOL_META[name]

  return [
    {
      name: 'get_time',
      ...meta('get_time'),
      parameters: NO_PARAMS,
      async execute() {
        return { text: formatLocalTime(deps.now()) }
      },
    },
    {
      name: 'get_system_status',
      ...meta('get_system_status'),
      parameters: NO_PARAMS,
      async execute() {
        const stats = await deps.sysStats()
        return { text: formatSystemStatus(stats) }
      },
    },
    {
      name: 'say_to_user',
      ...meta('say_to_user'),
      parameters: {
        type: 'object',
        properties: {
          text: {
            type: 'string',
            description: '要对用户说的话，1–100 字，适合一行气泡显示',
          },
        },
        required: ['text'],
        additionalProperties: false,
      },
      async execute(args) {
        const text = oneLine(asText(args.text), 100)
        if (!text) throw new Error('text 不能为空')
        const status = await deps.sayBubble(text)
        if (status.startsWith('ok')) {
          return { text: `已用气泡对用户显示：「${text}」` }
        }
        return {
          text: '气泡当前没有显示（宠物窗口可能已隐藏或不可用），这句话用户没看到；请直接在回复正文里告诉他。',
        }
      },
    },
    {
      name: 'set_pet_cue',
      ...meta('set_pet_cue'),
      parameters: {
        type: 'object',
        properties: {
          cue: {
            type: 'string',
            enum: [...L1_PET_CUES],
            description: '语义表演类型',
          },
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
      async execute(args) {
        const cue = asText(args.cue)
        if (!(L1_PET_CUES as readonly string[]).includes(cue)) {
          throw new Error(`不支持的 cue：${cue || '(空)'}；可用：${L1_PET_CUES.join(' / ')}`)
        }
        let holdSec: number | undefined
        if (args.holdSec !== undefined && args.holdSec !== null) {
          const n = typeof args.holdSec === 'number' ? args.holdSec : Number(args.holdSec)
          if (!Number.isFinite(n) || n < 1 || n > 60) {
            throw new Error('holdSec 必须是 1–60 之间的秒数')
          }
          holdSec = Math.round(n)
        }
        await deps.petCue(cue, holdSec)
        return {
          text: `已触发宠物表演：${cue}${holdSec ? `（保持 ${holdSec} 秒）` : ''}`,
        }
      },
    },
    {
      name: 'list_pet_actions',
      ...meta('list_pet_actions'),
      parameters: NO_PARAMS,
      async execute() {
        const result = await deps.petActions()
        const actions = Array.isArray(result.actions) ? result.actions : []
        if (actions.length === 0) {
          return {
            text: `当前皮肤（${result.skinId ?? '未选择'}）没有可播放的预设动作。`,
          }
        }
        const max = 40
        const rows = actions.slice(0, max).map((action) => `- ${action.id}：${action.label}`)
        const more = actions.length > max ? `\n…另有 ${actions.length - max} 个未列出` : ''
        return {
          text: `当前皮肤 ${result.skinId ?? '未选择'} 的可播放动作（共 ${actions.length} 个）：
${rows.join('\n')}${more}
另有保留值 ${ACTION_IDLE} 表示回到待机。`,
          details: { skinId: result.skinId, count: actions.length },
        }
      },
    },
    {
      name: 'play_pet_action',
      ...meta('play_pet_action'),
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
      async execute(args) {
        const actionId = asText(args.actionId)
        if (!actionId) throw new Error('actionId 不能为空')
        if (actionId !== ACTION_IDLE) {
          const result = await deps.petActions()
          const found = (result.actions ?? []).some((action) => action.id === actionId)
          if (!found) {
            throw new Error(
              `动作「${actionId}」不在当前皮肤的动作列表里；请先调用 list_pet_actions 查看可用的 id。`,
            )
          }
        }
        await deps.petPlayAction(actionId)
        return {
          text: actionId === ACTION_IDLE ? '已回到待机。' : `已播放动作：${actionId}`,
        }
      },
    },
    {
      name: 'list_dock_items',
      ...meta('list_dock_items'),
      parameters: NO_PARAMS,
      async execute() {
        const items = await deps.dockList()
        const visible = items.filter((item) => !item.hidden)
        if (visible.length === 0) {
          return { text: '快捷通道坞里还没有条目（或都处于隐藏状态）。' }
        }
        const max = 60
        const rows = visible.slice(0, max).map((item) => {
          const label = item.label || '（未命名）'
          const group = item.groupName || '默认'
          return `- ${item.id}：${label}（${kindLabel(item.kind)}，分组：${group}）`
        })
        const more = visible.length > max ? `\n…另有 ${visible.length - max} 个未列出` : ''
        return {
          text:
            `快捷通道坞条目（共 ${visible.length} 个；打开时用 open_dock_item 并传 id）：\n` +
            `${rows.join('\n')}${more}`,
          details: { count: visible.length },
        }
      },
    },
    {
      name: 'open_dock_item',
      ...meta('open_dock_item'),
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
      async execute(args) {
        const id = asText(args.id)
        if (!id) throw new Error('id 不能为空')
        const items = await deps.dockList()
        const item = items.find((it) => it.id === id)
        if (!item) {
          throw new Error(
            `快捷通道坞里找不到 id 为「${id}」的条目；请用 list_dock_items 重新查看。`,
          )
        }
        await deps.dockLaunch(id)
        return {
          text: `已打开快捷通道条目「${item.label || item.target}」`,
          details: { id, kind: item.kind },
        }
      },
    },
  ]
}

function toAgentTool(spec: L1ToolSpec): AgentTool {
  return {
    name: spec.name,
    label: spec.label,
    description: spec.description,
    parameters: spec.parameters as unknown as AgentTool['parameters'],
    execute: async (_toolCallId, params, signal) => {
      const out = await spec.execute(asRecord(params), signal)
      return {
        content: [{ type: 'text' as const, text: out.text }],
        details: out.details ?? { ok: true },
      }
    },
  }
}

/**
 * 创建 L1 白名单工具表（给 `localPi` 用；测试可传 `overrides` 替换依赖）
 *
 * 每次调用都新建工具数组（pi 的 `Agent` 会浅拷贝 `tools`）。
 */
export function createL1Tools(overrides: Partial<L1ToolDeps> = {}): AgentTool[] {
  const deps: L1ToolDeps = { ...DEFAULT_DEPS, ...overrides }
  return buildSpecs(deps).map(toAgentTool)
}

/** 工具表里的工具名（用于测试 / 文档核对白名单） */
export function l1ToolNames(): L1ToolName[] {
  return [...L1_TOOL_NAMES]
}
