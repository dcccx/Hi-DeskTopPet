/**
 * 主题包注册表
 *
 * 「换皮」的实现方式：每个主题包只是 tokens.css 里一个 `[data-theme="…"]` 块。
 * 这里维护的是**元信息**（名称、明暗、预览色），供设置页渲染选择器。
 *
 * 新增主题的步骤：
 *   1. tokens.css 加一个 `[data-theme="xxx"]` 块，重新赋值语义令牌
 *   2. 这里加一条 THEME_PACKS 记录
 * 组件代码不需要任何改动。
 */

export type ThemeId = 'midnight' | 'graphite' | 'paper' | 'sakura'

export type ThemeScheme = 'light' | 'dark'

export interface ThemePack {
  id: ThemeId
  name: string
  /** 一句话说明，展示在选择器里 */
  description: string
  scheme: ThemeScheme
  /** 预览用的两个色块：底色 + 强调色，值与 tokens.css 保持一致 */
  swatch: { base: string; accent: string }
  /** 是否是内置包（内置不可删除，第三方皮肤未来从扩展目录加载） */
  builtin: boolean
}

// 非空元组：保证 THEME_PACKS[0] 一定存在，可作为最终兜底
export const THEME_PACKS: readonly [ThemePack, ...ThemePack[]] = [
  {
    id: 'midnight',
    name: '午夜',
    description: '深色毛玻璃，默认',
    scheme: 'dark',
    swatch: { base: 'oklch(0.185 0.011 265)', accent: 'oklch(0.69 0.152 275)' },
    builtin: true,
  },
  {
    id: 'graphite',
    name: '石墨',
    description: '深色扁平，小圆角无模糊',
    scheme: 'dark',
    swatch: { base: 'oklch(0.205 0 0)', accent: 'oklch(0.83 0.01 265)' },
    builtin: true,
  },
  {
    id: 'paper',
    name: '纸白',
    description: '浅色，柔和阴影',
    scheme: 'light',
    swatch: { base: 'oklch(0.98 0.002 265)', accent: 'oklch(0.55 0.17 273)' },
    builtin: true,
  },
  {
    id: 'sakura',
    name: '樱',
    description: '浅色暖粉，大圆角',
    scheme: 'light',
    swatch: { base: 'oklch(0.985 0.008 350)', accent: 'oklch(0.65 0.16 358)' },
    builtin: true,
  },
]

/** 用户可选值：跟随系统 + 具体主题包 */
export type ThemePreference = 'system' | ThemeId

export const DEFAULT_THEME: ThemePreference = 'system'

export function getPack(id: string): ThemePack | undefined {
  return THEME_PACKS.find((p) => p.id === id)
}

/** 把「跟随系统」解析成具体主题包 */
export function resolveTheme(preference: ThemePreference, prefersDark: boolean): ThemePack {
  const explicit = preference === 'system' ? undefined : getPack(preference)
  const byScheme = getPack(prefersDark ? 'midnight' : 'paper')
  return explicit ?? byScheme ?? THEME_PACKS[0]
}

/**
 * 应用到 DOM
 *
 * 同时设置两个属性：
 *   data-theme   —— 主题包（配色 / 圆角 / 材质）
 *   data-scheme  —— light | dark，供 color-scheme 与 `dark:` 变体使用
 */
export function applyTheme(pack: ThemePack): void {
  const root = document.documentElement
  if (root.dataset.theme !== pack.id) root.dataset.theme = pack.id
  if (root.dataset.scheme !== pack.scheme) root.dataset.scheme = pack.scheme
}
