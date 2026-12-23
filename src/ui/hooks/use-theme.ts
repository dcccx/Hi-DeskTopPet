import { useSyncExternalStore } from 'react'

import { getActivePack, getThemePreference, subscribeTheme } from '@/core/theme'
import type { ThemePack, ThemePreference } from '@/ui/lib/theme'

/** 当前主题偏好（含「跟随系统」） */
export function useThemePreference(): ThemePreference {
  return useSyncExternalStore(subscribeTheme, getThemePreference, () => 'system')
}

/** 当前实际生效的主题包 */
export function useActiveThemePack(): ThemePack {
  useSyncExternalStore(subscribeTheme, getThemePreference, () => 'system')
  return getActivePack()
}
