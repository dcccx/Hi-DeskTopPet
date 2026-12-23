/**
 * Hi-DesktopPet 扩展类型定义（Extension API v1）
 *
 * - 清单类型 `PetExtensionManifest` 与 `docs/schema/ext.schema.json`、Rust `extensions.rs::Manifest` 对齐；
 * - `PetBridge` 是扩展沙箱 Worker 里唯一可用的全局对象 `bridge` 的类型；
 * - `PetViewNode` 是脚本型小工具 `bridge.render(view)` 可提交的受限视图树节点。
 *
 * 用法：
 * ```ts
 * import type { PetExtensionManifest, PetViewNode } from 'pet-extension-types'
 * ```
 * 在 `ext.json` 旁边放一个 `types.d.ts`（`/// <reference types="pet-extension-types/global" />`）
 * 可让 `.js` 脚本里的 `bridge` 获得自动补全。
 */

export const EXTENSION_API_VERSION: 1
export const EXTENSION_SCHEMA_VERSION: 1

/* -------------------------------------------------------------------------- */
/* 清单 ext.json                                                               */
/* -------------------------------------------------------------------------- */

export type ExtensionType = 'skin' | 'dockPack' | 'widget' | 'behavior' | 'aiPack' | 'bundle'

export type PermissionId =
  | 'pet:read'
  | 'pet:act'
  | 'widget:read-config'
  | 'widget:write-config'
  | 'http:fetch'
  | 'fs:read:appdata'
  | 'fs:write:appdata'
  | 'shell:exec'
  | 'notify'
  | 'clipboard:read'
  | 'clipboard:write'

/** 声明式小工具可用的宿主内置种类 */
export type BuiltinWidgetKind = 'clock' | 'sys' | 'disk' | 'weather' | 'todo' | 'pomodoro'

export type SkinRenderer = 'live2d' | 'spine' | 'model3d' | 'video' | 'frames' | 'static'

/** 交互行为触发事件（对应 Worker 收到的 pet:* 事件） */
export type BehaviorOn = 'click' | 'dblclick' | 'idle' | 'hover'

export interface PetExtensionManifest {
  schemaVersion: 1
  /** 反域名写法，3–64 字符，小写字母数字与 . _ -，至少两段 */
  id: string
  /** 1–60 字符 */
  name: string
  /** SemVer，如 1.2.0 */
  version: string
  author?: { name: string; url?: string }
  license?: { spdx: string }
  /** 相对 ext.json 的路径，PNG / JPEG / WebP，≤ 1 MB */
  icon?: string
  preview?: string
  description?: string
  tags?: string[]
  type: ExtensionType
  requires: {
    /** 宿主版本范围，如 ">=0.1.0 <2.0.0" */
    desktoppet: string
    api: 1
  }
  contributes?: PetContributes
  runtime?: PetRuntimeSpec
}

export interface PetContributes {
  skin?: {
    renderer: SkinRenderer
    entry: string
    thumbnail?: string
    render?: Record<string, unknown>
    animation?: Record<string, unknown>
    expressions?: Record<string, unknown>
    lines?: Record<string, unknown>
  }
  dock?: {
    groups: {
      /** 1–32 字符 */
      name: string
      items?: PetDockItem[]
    }[]
  }
  widgets?: PetWidgetContribution[]
  behaviors?: PetBehaviorContribution[]
  ai?: {
    persona?: string
    tools?: string[]
    skills?: string[]
    model?: Record<string, unknown>
  }
}

export interface PetDockItem {
  type: 'app' | 'url' | 'file' | 'action'
  label?: string
  target?: string
  action?: string
  icon?: string
}

/**
 * 小工具贡献项：
 * - 声明式：`kind: "builtin.clock"` 等，由宿主内置组件渲染，`options` 作为实例初始 config；
 * - 脚本型：`kind: "script"` 且 `entry` 指向包内 `.js`，在沙箱 Worker 里运行并调用 `bridge.render()`。
 */
export type PetWidgetContribution =
  | {
      id: string
      title: string
      kind: `builtin.${BuiltinWidgetKind}`
      options?: Record<string, unknown>
      size?: PetWidgetSize
      entry?: never
    }
  | {
      id: string
      title: string
      kind: 'script'
      /** 相对 ext.json 的路径，必须是 .js 文件 */
      entry: string
      options?: Record<string, unknown>
      size?: PetWidgetSize
    }

export interface PetWidgetSize {
  /** 40–2000 */
  w: number
  /** 40–2000 */
  h: number
}

export interface PetBehaviorContribution {
  id: string
  on: BehaviorOn
  /** 相对 ext.json 的 .js 路径 */
  entry: string
}

export interface PetRuntimeSpec {
  /** 运行时入口脚本；脚本型小工具的 entry 写在 contributes.widgets[] 里即可，不必重复 */
  entry?: string
  permissions?: PermissionId[]
  network?: {
    /** 精确 host 或 *.example.com（只能是前导通配），仅与 http:fetch 搭配 */
    allowedHosts?: string[]
  }
  /** 扩展间命令名（a:b，小写字母数字与 _-），须与 `bridge.handle` 注册的一致 */
  commands?: string[]
}

/* -------------------------------------------------------------------------- */
/* 沙箱 Worker 内的 bridge                                                     */
/* -------------------------------------------------------------------------- */

export type JsonPrimitive = string | number | boolean | null
export type JsonValue = JsonPrimitive | JsonValue[] | { [key: string]: JsonValue }
export type JsonObject = { [key: string]: JsonValue }

/** 宿主内置能力：由 Rust 按权限裁决（需要对应权限声明，见 `PetHostMethods` 注释里的权限名） */
export interface PetHostMethods {
  /** 权限：pet:read */
  'pet.info': { params: void | Record<string, never>; result: PetInfo }
  /** 权限：pet:act */
  'pet.setSkin': { params: { id: string }; result: { skinId: string } }
  /** 权限：pet:act */
  'pet.playAction': { params: { name: string }; result: { actionId: string } }
  /** 权限：pet:act */
  'pet.setExpression': { params: { name: string }; result: { actionId: string } }
  /** 权限：pet:act；text 最长 200 字符 */
  'pet.say': { params: { text: string; ms?: number }; result: { result?: unknown } }
  /** 权限：pet:act；text 最长 200 字符 */
  'pet.speak': { params: { text: string; ms?: number }; result: { result?: unknown } }
  /** 权限：widget:read-config */
  'config.get': { params: { key: string }; result: { value: JsonValue | null } }
  /** 权限：widget:write-config */
  'config.set': { params: { key: string; value: JsonValue }; result: { ok: boolean } }
  /** 权限：fs:read:appdata */
  'storage.get': { params: { ns: string; key: string }; result: { value: JsonValue | null } }
  /** 权限：fs:write:appdata */
  'storage.set': {
    params: { ns: string; key: string; value: JsonValue }
    result: { ok: boolean }
  }
  /** 权限：http:fetch（且主机必须命中 runtime.network.allowedHosts；目前仅支持 GET，响应上限 256 KB） */
  'http.fetch': {
    params: { url: string; opts?: { method?: 'GET' } }
    result: { status: number; body: string }
  }
  /** 权限：shell:exec（每次确认，工作目录为扩展数据目录，15 秒超时） */
  'shell.exec': {
    params: { cmd: string; args?: string[]; cwd?: string }
    result: { code: number | null; stdout: string; stderr: string; timedOut: boolean }
  }
  /** 权限：notify；text 最长 100 字符，level 如 info / success / warning / error */
  notify: { params: { text: string; level?: string }; result: { ok: boolean } }
  /** 权限：clipboard:read */
  'clipboard.read': { params: void | Record<string, never>; result: { text: string } }
  /** 权限：clipboard:write；text 最长 100 KB */
  'clipboard.write': { params: { text: string }; result: { ok: boolean } }
}

/** 宿主当前提供的宠物状态（字段可能随版本增加） */
export interface PetInfo {
  skinId?: string | null
  [key: string]: unknown
}

export type HostMethodName = keyof PetHostMethods

/** 宿主推给扩展 Worker 的事件 */
export interface PetEventMap {
  /** 单击宠物 */
  'pet:click': null
  /** 双击宠物 */
  'pet:dblclick': null
  /** 悬停进入 / 离开宠物窗口 */
  'pet:hover': { inside: boolean }
  /** 45 秒无交互（每次触发后重新计时） */
  'pet:idle': { seconds: number }
  /** 脚本型小工具里的按钮被点击（宿主发送） */
  'widget:action': { action: string }
}

export type LogLevel = 'debug' | 'info' | 'warn' | 'error'

export interface PetBridge {
  /**
   * 调用宿主能力（`pet.*` / `config.*` / `storage.*` / `http.fetch` / `shell.exec` / `clipboard.*`），
   * 或另一个扩展通过 `bridge.handle` 提供的命令（`a:b` 形式）。
   * 需要权限的调用由 Rust 裁决（可能弹审批）；参数与结果只支持 JSON 可序列化值（参数 ≤ 64 KB，结果 ≤ 256 KB）。
   */
  call<M extends HostMethodName>(
    method: M,
    params?: PetHostMethods[M]['params'],
  ): Promise<PetHostMethods[M]['result']>
  call<T = unknown>(method: string, params?: JsonValue): Promise<T>

  /** 订阅宿主事件，返回取消订阅函数 */
  on<E extends keyof PetEventMap>(event: E, handler: (payload: PetEventMap[E]) => void): () => void
  on(event: string, handler: (payload: unknown) => void): () => void

  /**
   * 声明并实现一个扩展间命令（必须先在 manifest `runtime.commands` 里声明）。
   * 返回值是 Promise 或普通值；异常会以错误消息回传给调用方。返回取消注册函数。
   */
  handle(
    command: string,
    handler: (params: JsonValue | null) => JsonValue | void | Promise<JsonValue | void>,
  ): () => void

  /** 脚本型小工具提交受限视图树（宿主按白名单渲染 text/bar/button/stack/row/spacer） */
  render(view: PetViewNode): void

  /** 写入扩展调试日志（扩展页「扩展调试日志」可见），message 最长 400 字符 */
  log(level: LogLevel, message: string): void
}

/* -------------------------------------------------------------------------- */
/* 脚本型小工具的受限视图树                                                     */
/* -------------------------------------------------------------------------- */

export type TextViewSize = 'sm' | 'md' | 'lg' | 'xl'
export type TextViewTone = 'default' | 'muted' | 'accent' | 'success' | 'danger'

export type PetViewNode =
  PetStackNode | PetRowNode | PetTextNode | PetBarNode | PetButtonNode | PetSpacerNode

export interface PetStackNode {
  type: 'stack'
  /** 子节点间距（px），0–24，默认 6 */
  gap?: number
  children?: PetViewNode[]
}

export interface PetRowNode {
  type: 'row'
  /** 子节点间距（px），0–24，默认 6 */
  gap?: number
  children?: PetViewNode[]
}

export interface PetTextNode {
  type: 'text'
  /** 最长 400 字符，超出截断 */
  text: string
  size?: TextViewSize
  tone?: TextViewTone
  bold?: boolean
}

export interface PetBarNode {
  type: 'bar'
  /** 0–100，超出夹取 */
  percent: number
  /** 左侧标签，最长 120 字符 */
  label?: string
  /** 右侧文字，最长 120 字符 */
  text?: string
}

export interface PetButtonNode {
  type: 'button'
  /** 按钮文字，最长 60 字符 */
  label: string
  /** 点击后回传 `widget:action` 的 action 值；为空则禁用 */
  action: string
  primary?: boolean
  disabled?: boolean
}

export interface PetSpacerNode {
  type: 'spacer'
}

/** 视图树限制：嵌套深度 ≤ 8，每层子节点 ≤ 64；未知节点类型会显示提示文字 */
export const VIEW_LIMITS: {
  readonly maxDepth: 8
  readonly maxChildren: 64
  readonly maxText: 400
}

declare global {
  /** 沙箱 Worker 内唯一可用的宿主对象（无 DOM / 无 fetch / 无 storage） */
  const bridge: PetBridge
}
