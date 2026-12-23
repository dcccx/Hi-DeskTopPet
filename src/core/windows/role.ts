/**
 * 窗口角色解析
 *
 * 所有窗口共用同一个前端 bundle，靠 URL query 区分角色：
 *   ?win=pet | bubble | toast | approval | library | chat | settings | widget | ghost | dockform
 *
 * widget 窗口额外带 `&id=widget-clock-1`（窗口 label 就是实例 id），
 * 用 `resolveWidgetId()` 取。**坞也是 widget**（`widget-dock-1`），没有独立的 dock 角色：
 * 内容由 `WidgetWindow` 按 `kind` 分派给 `widgets/builtin/DockBody`。
 *
 * `dockform` 是坞的表单浮窗（`dock-form-<坞 id>`）：坞只有 56 宽，表单放不进去，
 * 所以「添加 / 编辑 / 分组管理」都在这个独立窗口里做。带 `&dock=<坞 id>&mode=add|edit|group`。
 *
 * `ghost` 是拖拽落地时跟着光标走的那个小胶囊（docs/11 §6），生命周期只有一次拖拽。
 *
 * `toast` 是全局吐司宿主：只读、整窗点击穿透，只承接跨窗口 / 后台 / 菜单动作的提示（docs/02 §9）。
 *
 * `approval` 是扩展权限审批窗口（E1）：由主进程 `eval` 注入待确认请求，用户点允许 / 拒绝后回传结果。
 *
 * 这样所有窗口共享同一份 store 与渲染引擎，无需跨窗口同步状态。
 */
export type WindowRole =
  | 'pet'
  | 'bubble'
  | 'toast'
  | 'approval'
  | 'library'
  | 'chat'
  | 'settings'
  | 'widget'
  | 'ghost'
  | 'dockform'

const VALID_ROLES: readonly WindowRole[] = [
  'pet',
  'bubble',
  'toast',
  'approval',
  'library',
  'chat',
  'settings',
  'widget',
  'ghost',
  'dockform',
]

export function resolveWindowRole(search: string): WindowRole {
  const params = new URLSearchParams(search)
  const raw = params.get('win')
  if (raw && (VALID_ROLES as readonly string[]).includes(raw)) {
    return raw as WindowRole
  }
  // 未指定时默认小工具库（开发调试最方便看到界面）
  return 'library'
}

/** 取 widget 窗口对应的实例 id（不是 widget 窗口时为空串） */
export function resolveWidgetId(search: string): string {
  const params = new URLSearchParams(search)
  return params.get('id') ?? ''
}

export type DockFormMode = 'add' | 'edit' | 'group'

export interface DockFormArgs {
  /** 哪个坞实例打开了这个表单 */
  dockId: string
  mode: DockFormMode
  /** `edit` 模式下要改的条目 id */
  itemId: string
}

/** 解析表单浮窗的启动参数；缺 `dock` 或 `mode` 非法时返回 null（窗口直接渲染空态） */
export function resolveDockFormArgs(search: string): DockFormArgs | null {
  const params = new URLSearchParams(search)
  const dockId = params.get('dock') ?? ''
  const mode = params.get('mode') ?? ''
  if (!dockId) return null
  if (mode !== 'add' && mode !== 'edit' && mode !== 'group') return null
  return { dockId, mode, itemId: params.get('item') ?? '' }
}
