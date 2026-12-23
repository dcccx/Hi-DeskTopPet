/**
 * 主题运行时
 *
 * 「跟随系统」需要同时处理三件事，所以单独抽一层，不让每个窗口各写一遍：
 *   1. 启动瞬间就要有正确配色（防止白闪）—— 用 localStorage 缓存先套上，再用后端配置校正
 *   2. 系统深浅色切换时实时跟随 —— matchMedia 监听
 *   3. 设置页改了主题，其它窗口立刻跟着变 —— Tauri 事件广播
 *
 * 后端配置是唯一权威来源，localStorage 只是首帧缓存。
 */

import { emit, listen } from '@tauri-apps/api/event'

import {
  applyTheme,
  getPack,
  resolveTheme,
  type ThemePack,
  type ThemePreference,
} from '@/ui/lib/theme'
import { getConfig, patchConfig } from './api'

const CACHE_KEY = 'desktoppet.theme'
const THEME_EVENT = 'theme:changed'

const media = window.matchMedia('(prefers-color-scheme: dark)')

let current: ThemePreference = 'system'
let currentPack: ThemePack = resolveTheme('system', media.matches)
const listeners = new Set<() => void>()

function notify(): void {
  for (const fn of listeners) fn()
}

function normalize(raw: string | null | undefined): ThemePreference {
  if (!raw) return 'system'
  if (raw === 'system') return 'system'
  // 历史配置里可能存的是 light / dark，映射到对应主题包
  if (raw === 'dark') return 'midnight'
  if (raw === 'light') return 'paper'
  return getPack(raw) ? (raw as ThemePreference) : 'system'
}

function readCache(): ThemePreference {
  try {
    return normalize(localStorage.getItem(CACHE_KEY))
  } catch {
    return 'system'
  }
}

function writeCache(pref: ThemePreference): void {
  try {
    localStorage.setItem(CACHE_KEY, pref)
  } catch {
    // 隐私模式 / 存储被禁用时忽略，不影响功能
  }
}

function apply(): void {
  currentPack = resolveTheme(current, media.matches)
  applyTheme(currentPack)
}

/** 首帧前调用，尽量消除主题闪变 */
export function bootTheme(): void {
  current = readCache()
  apply()
}

export function getThemePreference(): ThemePreference {
  return current
}

export function getActivePack(): ThemePack {
  return currentPack
}

export function subscribeTheme(fn: () => void): () => void {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}

/** 用户主动切换（设置页调用） */
export async function setThemePreference(pref: ThemePreference): Promise<void> {
  current = pref
  writeCache(pref)
  apply()
  notify()

  // 广播给其它窗口，并落到配置。
  // 浏览器里（设计系统预览页）没有 Tauri 运行时，这里的调用会抛，
  // 属于预期情况 —— 主题已经应用，持久化失败不影响本次会话。
  try {
    await emit(THEME_EVENT, pref)
  } catch {
    /* 非 Tauri 环境 */
  }
  try {
    await patchConfig({ theme: pref })
  } catch {
    /* 非 Tauri 环境或写盘失败 */
  }
}

/** 从后端配置拉一次，作为权威值校正缓存 */
export async function syncThemeFromConfig(): Promise<void> {
  try {
    const config = await getConfig()
    const pref = normalize(config.theme)
    if (pref === current) return
    current = pref
    writeCache(pref)
    apply()
    notify()
  } catch {
    // 读不到配置时保留当前（缓存）设置，不影响使用
  }
}

/**
 * 安装全局监听，返回清理函数
 *
 * 每个窗口都调用一次（各窗口是独立 WebView 上下文）。
 */
export function installThemeListeners(): () => void {
  const onSystemChange = (): void => {
    if (current !== 'system') return
    apply()
    notify()
  }

  const onBroadcast = (event: { payload: unknown }): void => {
    const pref = normalize(typeof event.payload === 'string' ? event.payload : null)
    if (pref === current) return
    current = pref
    writeCache(pref)
    apply()
    notify()
  }

  media.addEventListener('change', onSystemChange)

  let unlisten: (() => void) | undefined
  void listen<ThemePreference>(THEME_EVENT, onBroadcast).then((fn) => {
    unlisten = fn
  })

  return () => {
    media.removeEventListener('change', onSystemChange)
    unlisten?.()
  }
}
