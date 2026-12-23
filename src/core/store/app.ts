import { create } from 'zustand'

/**
 * 全局配置（对应 SQLite `kv` 表里的 `config` 键）
 *
 * v1.0 的配置项会持续增加，这里先放 M0 需要的骨架。
 */
export interface AppConfig {
  /** 宠物窗口位置（物理像素） */
  petPosition?: { x: number; y: number }
  /** 宠物缩放 */
  petScale?: number
  /** 点击穿透（整窗） */
  clickThrough?: boolean
  /** 主题 */
  theme?: 'system' | 'light' | 'dark'
  /** 当前皮肤 id */
  currentSkin?: string
}

interface AppStore {
  config: AppConfig
  setConfig: (patch: Partial<AppConfig>) => void
}

export const useAppStore = create<AppStore>((set) => ({
  config: {},
  setConfig: (patch) => set((s) => ({ config: { ...s.config, ...patch } })),
}))
