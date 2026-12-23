/**
 * 界面字体缩放
 *
 * 「设置窗口 / 聊天框 / 小组件」三处字号分开保存，各自独立生效：
 *   - 配置字段：`fontScaleSettings` / `fontScaleChat` / `fontScaleWidget`（1.0 = 标准）
 *   - 样式入口：每个窗口文档根元素上的 `--dp-font-scale`，由本模块按窗口角色写入
 *   - 首帧先用 localStorage 缓存套上（防止先按 100% 渲染再跳大），再用后端配置校正
 *   - 设置页拖动滑块时由当前窗口即时预览；其它窗口通过 `config:changed` 广播跟随
 *
 * 只影响字号（Tailwind 字号令牌、`text-[Npx]` 覆写与小组件 CSS 的 font-size），
 * 不改窗口尺寸与布局间距 —— 放大后内容自然换行或滚动。
 */

import { listen } from '@tauri-apps/api/event'

import { getConfig, type AppConfig } from './api'
import type { WindowRole } from './windows/role'

export type FontScaleTarget = 'settings' | 'chat' | 'widget'

/** 配置字段名（与后端 `AppConfig` 的 camelCase 序列化一一对应） */
export const FONT_SCALE_FIELDS = {
  settings: 'fontScaleSettings',
  chat: 'fontScaleChat',
  widget: 'fontScaleWidget',
} as const satisfies Record<FontScaleTarget, keyof AppConfig>

export const FONT_SCALE_DEFAULT = 1
export const FONT_SCALE_MIN = 0.85
export const FONT_SCALE_STEP = 0.05
/** 设置窗口 / 聊天框可放大到 150%；小组件默认窗口尺寸小，上限 130% 以保排版完整 */
export const FONT_SCALE_MAX_BY_TARGET: Record<FontScaleTarget, number> = {
  settings: 1.5,
  chat: 1.5,
  widget: 1.3,
}
export const FONT_SCALE_MAX = FONT_SCALE_MAX_BY_TARGET.settings

/** 只有这三类窗口吃字号设置，其余窗口保持 100% */
const ROLE_TARGET: Partial<Record<WindowRole, FontScaleTarget>> = {
  settings: 'settings',
  chat: 'chat',
  widget: 'widget',
}

let activeTarget: FontScaleTarget | null = null

export function clampFontScale(value: unknown, target: FontScaleTarget = 'settings'): number {
  const num = typeof value === 'number' ? value : Number(value)
  if (!Number.isFinite(num)) return FONT_SCALE_DEFAULT
  const max = FONT_SCALE_MAX_BY_TARGET[target]
  return Math.round(Math.min(Math.max(num, FONT_SCALE_MIN), max) * 100) / 100
}

export function fontScaleOf(config: AppConfig | null | undefined, target: FontScaleTarget): number {
  return clampFontScale(config?.[FONT_SCALE_FIELDS[target]] ?? FONT_SCALE_DEFAULT, target)
}

function cacheKey(target: FontScaleTarget): string {
  return `desktoppet.fontScale.${target}`
}

function readCache(target: FontScaleTarget): number {
  try {
    const raw = localStorage.getItem(cacheKey(target))
    return raw === null ? FONT_SCALE_DEFAULT : clampFontScale(raw, target)
  } catch {
    return FONT_SCALE_DEFAULT
  }
}

function writeCache(target: FontScaleTarget, value: number): void {
  try {
    localStorage.setItem(cacheKey(target), String(value))
  } catch {
    // 存储被禁用时忽略：配置仍是权威来源
  }
}

function applyToDocument(value: number): void {
  document.documentElement.style.setProperty('--dp-font-scale', String(value))
}

/**
 * 设置页拖动时调用：立刻写缓存，并在当前窗口就是该目标时即时预览
 *
 * 返回夹好范围的值，调用方用它更新本地 state 与 patch 配置。
 */
export function previewFontScale(target: FontScaleTarget, value: unknown): number {
  const next = clampFontScale(value, target)
  writeCache(target, next)
  if (activeTarget === target) applyToDocument(next)
  return next
}

/**
 * 绑定窗口角色并开始同步
 *
 * 在 `main.tsx` 渲染前调用一次；非设置 / 聊天 / 小组件窗口直接返回，不订阅配置。
 */
export function bootFontScale(role: WindowRole): void {
  const target = ROLE_TARGET[role]
  if (!target) return
  activeTarget = target

  applyToDocument(readCache(target))

  const sync = (config: AppConfig | null | undefined): void => {
    if (!config) return
    const value = fontScaleOf(config, target)
    writeCache(target, value)
    applyToDocument(value)
  }

  void getConfig()
    .then(sync)
    .catch(() => {
      // 读不到配置时沿用缓存值，不影响使用
    })
  void listen<AppConfig>('config:changed', ({ payload }) => sync(payload)).catch(() => {
    // 非 Tauri 环境（浏览器预览）没有事件系统
  })
}
