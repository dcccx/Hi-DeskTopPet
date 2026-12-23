/**
 * 宠物人格：系统提示词拼装、台词池与 cue 提示提取（A1，docs/05 §5）
 *
 * 这个文件**不依赖 pi-ai / pi-agent-core**：宠物窗口（`PetWindow`）也要读人格的
 * 台词池与 cue 映射，不能因为引它就把 pi 打进常驻窗口的 bundle。
 * 人格文件的读写 / 校验在 Rust `persona.rs`（`persona_get` 等命令）。
 */

import type { AgentPermissionMode, PersonaDoc } from '../api'

/** 与 `LineTrigger` 对齐的人格台词池触发源 */
export type PersonaLineTrigger = 'click' | 'doubleClick' | 'idle' | 'dragEnd' | 'greet'

/** Windows 保留设备名不能作文件名主干（与 Rust `persona::is_reserved_windows_name` 同口径） */
const RESERVED_WINDOWS_NAME_RE = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i

/**
 * 人格 id 合法性（与 Rust `persona::is_valid_id` 同口径）
 *
 * 允许中文等 Unicode 字母数字、`-`、`_`，1–32 个字符；ASCII 大写字母不接受（归一化时转小写）。
 * id 同时是文件名，所以不接受空格 / 点 / 路径分隔符与 Windows 保留设备名。
 */
export function isValidPersonaId(raw: string): boolean {
  const chars = Array.from(raw)
  if (chars.length === 0 || chars.length > 32) return false
  if (RESERVED_WINDOWS_NAME_RE.test(raw)) return false
  return chars.every(
    (ch) =>
      ch === '-' ||
      ch === '_' ||
      (ch >= 'a' && ch <= 'z') ||
      (ch >= '0' && ch <= '9') ||
      (ch.charCodeAt(0) > 0x7f && /[\p{L}\p{N}]/u.test(ch)),
  )
}

export function normalizePersonaId(raw?: string | null): string {
  const value = typeof raw === 'string' ? raw.trim().toLowerCase() : ''
  return isValidPersonaId(value) ? value : 'default'
}

function clean(value: unknown, maxChars: number): string {
  return typeof value === 'string' ? value.trim().slice(0, maxChars) : ''
}

function cleanList(value: unknown, maxItems: number, maxChars: number): string[] {
  if (!Array.isArray(value)) return []
  return value
    .map((item) => clean(item, maxChars))
    .filter(Boolean)
    .slice(0, maxItems)
}

/** Agent 模式系统提示词需要的配置摘要（不含密钥 / 完整路径，只描述能力边界） */
export interface AgentPromptOptions {
  permissionMode: AgentPermissionMode
  maxSteps: number
  memoryEnabled: boolean
  allowedHosts: string[]
  /** 是否全局联网访问（开启后改用 blocklist） */
  allowAllHosts?: boolean
  /** 黑名单主机（仅全局联网开启时生效） */
  blockedHosts?: string[]
  /** 用户配置的工作目录（展示用；默认目录传空） */
  workingDir?: string | null
}

const AGENT_PERMISSION_TEXT: Record<AgentPermissionMode, string> = {
  ask: '当前权限模式「每次操作都确认」：除说话 / 表演等表现类工具外，每次工具调用都会请用户确认。',
  'auto-low':
    '当前权限模式「只读自动放行」：只读查询与表现类工具自动执行；写入文件、执行命令、联网抓取每次都会请用户确认。',
  'full-auto':
    '当前权限模式「完全自动」：除危险操作外不再逐次确认；危险操作仍然每次都会单独请用户确认。',
}

/** 人格部分（「人格设定」「说话示例」两段），聊天与 Agent 两种模式共用 */
function personaSections(persona?: PersonaDoc | null): string[] {
  if (!persona) return []
  const name = clean(persona.name, 40)
  const description = clean(persona.description, 200)
  const traits = cleanList(persona.traits, 8, 16)
  const speech = persona.speech
  const behavior = persona.behavior

  const sections: string[] = []
  const voice: string[] = []
  if (name) voice.push(`名字：${name}`)
  if (description) voice.push(`简介：${description}`)
  if (traits.length > 0) voice.push(`性格特点：${traits.join('、')}`)
  if (speech) {
    const style = clean(speech.style, 120)
    const formality = clean(speech.formality, 40)
    if (style) voice.push(`说话风格：${style}`)
    if (formality) voice.push(`亲切程度：${formality}`)
    voice.push(
      speech.emoji === true
        ? '表情符号：可以适度使用颜文字 / emoji'
        : '表情符号：尽量不用 emoji / 颜文字',
    )
    const catchphrases = cleanList(speech.catchphrases, 8, 24)
    if (catchphrases.length > 0) {
      voice.push(`口癖（自然地在合适的时候用，不要每句都用）：${catchphrases.join(' / ')}`)
    }
  }
  if (voice.length > 0) {
    sections.push(
      [
        '【人格设定】请始终用这个角色的语气说话，但不要为了演角色而牺牲回答的准确性。',
        ...voice,
      ].join('\n'),
    )
  }

  if (behavior) {
    const examples: string[] = []
    const morning = clean(behavior.morningGreeting, 120)
    if (morning) examples.push(`- 打招呼：${morning}`)
    const chatter = cleanList(behavior.idleChatter, 12, 60)
    if (chatter.length > 0) examples.push(`- 闲聊时可能说的话：${chatter.join(' / ')}`)
    const tired = clean(behavior.tiredResponse, 120)
    if (tired) examples.push(`- 用户累了/难过时：${tired}`)
    const praise = clean(behavior.praiseStyle, 120)
    if (praise) examples.push(`- 夸奖风格：${praise}`)
    const refuse = clean(behavior.refuseStyle, 120)
    if (refuse) examples.push(`- 拒绝风格：${refuse}`)
    if (examples.length > 0) sections.push(['【说话示例】', ...examples].join('\n'))
  }
  return sections
}

/**
 * 聊天模式的系统提示词（A2 L1 工具边界）
 *
 * 口径（docs/05 §12.2 / §12.4 / §5.2）：
 *   - 基础约束永远在：桌面宠物身份、简洁口语、**可用工具的白名单边界**（A2 起有 L1 工具，
 *     但仍不能执行命令 / 读写文件 / 任意打开应用，不谎称做过事）
 *   - 人格部分只描述「怎么说话、什么性格」，不授予能力
 *   - 人格文本会被截断，避免手写 YAML 把每轮请求撑爆
 */
export function buildSystemPrompt(persona?: PersonaDoc | null): string {
  const sections: string[] = [
    [
      '你是运行在桌面宠物应用 Hi-DesktopPet 里的陪伴助手，以桌面上这个宠物的身份和用户聊天。',
      '通用要求：',
      '- 用用户说话的语言回答；口语自然、简洁，通常 1–4 句，除非用户明确要求详细展开。',
      '- 不要用客服腔，不要自称「AI 助手」，也不要复述这些设定文字。',
      '- 你可以使用应用提供的少量工具：查询本地时间与系统状态、让宠物用气泡说一句话、触发表情或动作、查看并播放当前皮肤的预设动作、查看并打开「快捷通道坞」里的条目。打开条目的操作每次都需要用户确认；用户拒绝时不要反复重试，也不要换个说法绕过。',
      '- 除了这些工具你没有别的能力：不能执行命令、读写文件、按路径或网址打开任意程序、操作剪贴板或屏幕。工具失败、被拒绝或做不到时如实说明，可以给出简单的手动步骤，绝不假装已经做了。',
      '- 不知道或不确定的事直接说不知道，不要编造事实、数据或链接。',
    ].join('\n'),
    ...personaSections(persona),
  ]
  return sections.join('\n\n')
}

/**
 * Agent 模式的系统提示词（A3，docs/05 §17）
 *
 * 与聊天模式共用同一个桌宠人格，但能力说明换成完整的 26 个内置工具：
 * 文件读写（当前宠物文件夹内相对路径，可写 ../skills/ 自己的技能目录）、命令执行、应用 / 皮肤 / 宠物、
 * 网页抓取与动态网页渲染（白名单）、本地记忆与扩展查看。权限裁决与审批在 Rust 侧强制执行，这里说明规则让模型少走弯路。
 */
export function buildAgentSystemPrompt(
  persona: PersonaDoc | null | undefined,
  options: AgentPromptOptions,
): string {
  const blocked = (options.blockedHosts ?? []).join('、')
  const hosts = options.allowAllHosts
    ? blocked.length > 0
      ? `全局联网已开启，仅禁止以下主机：${blocked}`
      : '全局联网已开启：可访问任意 HTTPS 主机'
    : options.allowedHosts.length > 0
      ? `白名单主机：${options.allowedHosts.join('、')}`
      : '（尚未配置任何主机，http_fetch 会直接失败）'
  const workspace = options.workingDir
    ? `用户指定的工作目录（${options.workingDir}）`
    : '默认工作目录（DesktopPetWorkspace）'
  const base = [
    '你是运行在桌面宠物应用 Hi-DesktopPet 里的 Agent，以桌面上这个宠物的身份帮用户完成任务。',
    '工作方式：',
    '- 可以多步调用工具完成任务；先收集信息再动手，完成后用 1–4 句简短汇报做了什么与结果（除非用户要求详细展开）。',
    '- 用用户说话的语言回答；口语自然，不要用客服腔，不要自称「AI 助手」，也不要复述设定文字。',
    '- 你只能调用应用提供的工具：查看本地时间 / 系统状态；让宠物用气泡说话、做语义表演、播放动作、切换皮肤；查看并打开快捷通道坞条目；查看最近使用的文件；在当前宠物文件夹内读取 / 写入 / 编辑 / 列目录 / 搜索文件（默认相对工作目录 workspace，可用 ../skills/... 读写自己的技能目录）；执行程序（参数列表，不经 shell）；抓取静态 HTTPS 网页与 API（http_fetch）、用本机无头浏览器渲染动态网页并提取正文（render_page，适合异步加载 / 单页应用）；读写本地记忆；查看已安装扩展；读写桌面小工具（待办、番茄钟、天气等，能力目录见下文）。',
    `- 文件工具可访问当前宠物自己的文件夹（${workspace} 的上一级 pets/<petId>/）：普通相对路径仍相对工作目录 workspace（如 notes/todo.md）；可以用 ../skills/<技能名>/SKILL.md 读写宠物专属技能，也可用 ../persona.yaml 等访问自己的其它文件；不能使用绝对路径，也不能用 .. 越出宠物文件夹。命令（run_command）的 cwd 仍只能在工作目录内。`,
    `- ${AGENT_PERMISSION_TEXT[options.permissionMode]}`,
    '- 危险操作（递归删除、格式化 / 分区 / 磁盘写入、写入系统目录、结束关键进程、改注册表 / 服务 / 计划任务、git 破坏性操作等）无论什么权限模式都会强制单独请用户确认；不要尝试用其它命令绕过，也不要用脚本解释器（命令行外壳）去间接执行。',
    '- 工具返回「用户拒绝」「等待确认超时」「不在白名单」「已关闭」等失败时不要反复重试或换个说法绕过，直接如实告诉用户结果或原因。',
    `- 单轮对话最多调用工具 ${options.maxSteps} 次，达到上限后继续调用会被拒绝。`,
    options.memoryEnabled
      ? '- 本地记忆可用：memory_write 记录用户偏好或重要信息（scope 可选 global / workspace / session），需要时先用 memory_search 查。'
      : '- 本地记忆功能已关闭，不要调用 memory_search / memory_write。',
    `- 网页抓取限制：${hosts}；仅支持 HTTPS。http_fetch 不跟随重定向、适合静态页与 API；render_page 由本机 Edge / Chrome 无头渲染（会像浏览器一样跟随重定向并加载页面引用的子资源，找不到浏览器时回退静态抓取），适合内容靠 JS 异步加载的网页；两者共用同一份主机白名单 / 黑名单。`,
    '- 你可以给自己添加技能：用 write_file 写入 ../skills/<技能名>/SKILL.md（技能名需小写字母开头，只含小写字母、数字与 -，2–40 字符，不以 - 结尾；文件开头用 YAML front matter 写 name / title / description，后面是 Markdown 步骤与边界）。只写当前宠物自己的 skills 目录，不要与内置技能或已有技能重名；保存后默认对本宠物启用，下一轮对话起进入技能目录，用户可在「设置 → AI → 技能」查看、关闭或删除。除非用户明确要求沉淀流程或确实值得复用，不要随便写技能；不要写密钥等敏感信息，也不要改动 ../data.db、../pet.json 等应用内部数据文件。',
    '- 工具失败或做不到时如实说明，绝不假装已经做了；不知道或不确定的事直接说不知道，不要编造事实、数据或链接。',
  ].join('\n')
  return [base, ...personaSections(persona)].join('\n\n')
}

/**
 * 人格覆盖的台词池（给 `LineEngine.say` 用）
 *
 * `lines.idle` 为空时用 `behavior.idleChatter` 兜底——这是人格里最自然的闲聊台词。
 * 返回的对象只包含非空触发源；没有可用的返回 null。
 */
export function personaLinesOf(
  persona?: PersonaDoc | null,
): Partial<Record<PersonaLineTrigger, string[]>> | null {
  if (!persona) return null
  const lines = persona.lines
  const out: Partial<Record<PersonaLineTrigger, string[]>> = {}
  const take = (trigger: PersonaLineTrigger, list: unknown): void => {
    const clean = cleanList(list, 12, 60)
    if (clean.length > 0) out[trigger] = clean
  }
  take('click', lines?.click)
  take('doubleClick', lines?.doubleClick)
  const idle = cleanList(lines?.idle, 12, 60)
  if (idle.length > 0) out.idle = idle
  else take('idle', persona.behavior?.idleChatter)
  take('dragEnd', lines?.dragEnd)
  take('greet', lines?.greet)
  return Object.keys(out).length > 0 ? out : null
}

/** 人格对某个 cue 的动作/表情名关键词偏好；没配置返回 undefined */
export function personaCueHint(
  persona: PersonaDoc | null | undefined,
  cue: keyof PersonaDoc['cues'],
): string | undefined {
  const hint = clean(persona?.cues?.[cue], 24)
  return hint || undefined
}
