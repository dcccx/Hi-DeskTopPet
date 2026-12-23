/**
 * 快捷通道的纯逻辑：坞本体与表单浮窗共用
 *
 * 抽出来的直接原因：第 4 步把表单塞在坞里，第 5 步把它搬进独立浮窗
 * （`dock-form-*`），「能不能提交」「目标要不要补协议」「没填名字时叫什么」
 * 这些判断两边都要 —— 抄一份进浮窗，是下一次两边不一致的起点。
 *
 * 这里只放不依赖 React 的函数与常量。
 */

import type { DockKind } from '@/core/api'

/** 新增 / 编辑表单的草稿 */
export interface DockDraft {
  kind: DockKind
  target: string
  label: string
}

/** 五种来源：与后端 `dock_items.kind` 的取值一一对应 */
export const KIND_LABELS: [DockKind, string][] = [
  ['app', '应用'],
  ['file', '文件'],
  ['folder', '目录'],
  ['url', '网址'],
  ['action', '内置动作'],
]

export function emptyDraft(kind: DockKind): DockDraft {
  return { kind, target: '', label: '' }
}

/** 表单能不能提交：非网址只要有目标就算；网址必须是 http(s) */
export function canSubmit(draft: DockDraft): boolean {
  const target = draft.target.trim()
  if (!target) return false
  if (draft.kind !== 'url') return true
  try {
    const url = new URL(normalizeTarget('url', target))
    return url.protocol === 'http:' || url.protocol === 'https:'
  } catch {
    return false
  }
}

/** 用户往往只输 example.com：补上 https://，别让后端直接报错 */
export function normalizeTarget(kind: DockKind, target: string): string {
  const value = target.trim()
  if (kind !== 'url' || /^https?:\/\//i.test(value)) return value
  return `https://${value}`
}

export function defaultLabel(kind: DockKind, target: string): string {
  if (kind === 'url') {
    try {
      return new URL(target).hostname.replace(/^www\./, '')
    } catch {
      return target
    }
  }
  return basename(target) || target
}

/** 去掉目录与扩展名：`C:\x\Steam.lnk` → `Steam` */
export function basename(path: string): string {
  const normalized = path.replace(/[\\/]+$/, '')
  const index = Math.max(normalized.lastIndexOf('\\'), normalized.lastIndexOf('/'))
  return (index >= 0 ? normalized.slice(index + 1) : normalized).replace(/\.[^.]+$/, '')
}

/** 没有图标素材时用首字母块，比空白方块好认 */
export function glyphOf(label: string, target: string): string {
  const source = label || basename(target) || '?'
  return source.trim().slice(0, 1).toUpperCase()
}
