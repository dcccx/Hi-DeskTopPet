import { lazy, Suspense, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import {
  Blocks,
  Bot,
  Heart,
  Info,
  Keyboard,
  Palette,
  PawPrint,
  SlidersHorizontal,
  Sparkles,
  Wrench,
} from 'lucide-react'

import { settingsTakeFocus, settingsTakePage, type SettingsPageId } from '@/core/api'
import { cn } from '@/ui'
import { AboutPage } from './pages/AboutPage'
import { AppearancePage } from './pages/AppearancePage'
import { DocksPage } from './pages/DocksPage'
import { ExtensionsPage } from './pages/ExtensionsPage'
import { GeneralPage } from './pages/GeneralPage'
import { GrowthPage } from './pages/GrowthPage'
import { PetPage } from './pages/PetPage'
import { ShortcutsPage } from './pages/ShortcutsPage'
import { SkinsPage } from './pages/SkinsPage'
import { ToolsPage } from './pages/ToolsPage'

// AI 页依赖 pi-ai 模型目录与测试连接：只在点开「AI」页时加载
const AiPage = lazy(() => import('./pages/AiPage').then((m) => ({ default: m.AiPage })))

/**
 * 设置窗口
 *
 * 布局参照 Windows 11 设置 / macOS 系统设置：左侧固定导航，右侧内容滚动。
 *
 * **2026-12-14 重排（docs/02 §6、docs/11 §13 第 5 步）**：
 *   - 七项全部可点，没有置灰的假页签 —— 「后续版本提供」的入口比没有入口更让人困惑
 *   - 旧的「渲染器」并入皮肤页底部的「诊断信息」折叠区（Spine / Live2D 适配器是开发概念）
 *   - 「扩展」页在 E0（2026-12-15）落地：安装 / 启停 / 卸载 / 权限清单（沙箱在 E1 后启用）
 *
 * 页面顺序按使用频率：宠物排第一 —— 开了点击穿透后，这里是唯一还能把它找回来的地方。
 * 2026-12-15（A0）：新增「AI」页（本地轻量伴侣的厂商 / 模型 / Key / 测试连接）。
 */

interface NavEntry {
  id: string
  label: string
  icon: React.ComponentType<{ className?: string }>
}

const NAV: NavEntry[] = [
  { id: 'pet', label: '宠物', icon: PawPrint },
  { id: 'growth', label: '养成', icon: Heart },
  { id: 'ai', label: 'AI', icon: Bot },
  { id: 'tools', label: '小工具', icon: Wrench },
  { id: 'dock', label: '快捷通道', icon: Blocks },
  { id: 'skins', label: '皮肤', icon: Sparkles },
  { id: 'extensions', label: '扩展', icon: Blocks },
  { id: 'appearance', label: '外观', icon: Palette },
  { id: 'general', label: '通用', icon: SlidersHorizontal },
  { id: 'shortcuts', label: '快捷键', icon: Keyboard },
  { id: 'about', label: '关于', icon: Info },
]

type PageProps = { focusWidgetId?: string }

const PAGES: Record<string, React.ComponentType<PageProps>> = {
  pet: PetPage,
  growth: GrowthPage,
  ai: AiPage,
  tools: ToolsPage,
  dock: DocksPage,
  skins: SkinsPage,
  extensions: ExtensionsPage,
  appearance: AppearancePage,
  general: GeneralPage,
  shortcuts: ShortcutsPage,
  about: AboutPage,
}

export interface SettingsWindowProps {
  /** 初始页面。省略时读 URL 的 ?page=，便于托盘菜单直接跳到某一页 */
  initialPage?: string
}

export function SettingsWindow({ initialPage }: SettingsWindowProps = {}) {
  const [active, setActive] = useState(() => {
    const fromUrl = new URLSearchParams(location.search).get('page')
    const candidate = initialPage ?? fromUrl ?? 'pet'
    return candidate in PAGES ? candidate : 'pet'
  })
  /** 从扩展右键「参数…」跳过来时要定位的实例（设置页自动切到「小工具」并高亮该行） */
  const [focusWidgetId, setFocusWidgetId] = useState<string | undefined>(undefined)
  const Page = PAGES[active]

  useEffect(() => {
    let alive = true
    const claimFocus = (fallbackId?: string): void => {
      void settingsTakeFocus()
        .then((id) => {
          if (!alive) return
          const target = id ?? fallbackId
          if (!target) return
          setActive('tools')
          setFocusWidgetId(target)
        })
        .catch(() => undefined)
    }
    const claimPage = (fallbackPage?: SettingsPageId | null): void => {
      // 无论事件先到还是挂载先到都取一次并清空：否则已打开的设置窗收到事件后，
      // 后端残留的页面目标会在下次新建窗口时把默认页顶掉
      void settingsTakePage()
        .then((stored) => {
          if (!alive) return
          const page = fallbackPage ?? stored
          if (!page || !(page in PAGES)) return
          setActive(page)
          setFocusWidgetId(undefined)
        })
        .catch(() => {
          if (!alive || !fallbackPage || !(fallbackPage in PAGES)) return
          setActive(fallbackPage)
          setFocusWidgetId(undefined)
        })
    }
    // 刚挂载时各认领一次：窗口若刚被创建，事件可能早于监听器到达
    claimFocus()
    claimPage()
    let unlistenFocus: (() => void) | undefined
    let unlistenPage: (() => void) | undefined
    void listen<string>('settings:focus-widget', (event) => claimFocus(event.payload)).then(
      (fn) => {
        if (alive) unlistenFocus = fn
        else fn()
      },
    )
    void listen<string>('settings:open-page', (event) =>
      claimPage(event.payload as SettingsPageId),
    ).then((fn) => {
      if (alive) unlistenPage = fn
      else fn()
    })
    return () => {
      alive = false
      unlistenFocus?.()
      unlistenPage?.()
    }
  }, [])

  return (
    <div className="window-solid">
      <div className="flex min-h-0 flex-1">
        <nav
          aria-label="设置导航"
          className="flex w-[188px] shrink-0 flex-col gap-0.5 border-r border-border bg-secondary/40 p-2.5"
        >
          <div className="px-2.5 pb-2.5 pt-1.5 text-[11px] font-medium uppercase tracking-wide text-muted-foreground">
            Hi-DesktopPet
          </div>

          {NAV.map((item) => {
            const Icon = item.icon
            const selected = active === item.id
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => {
                  setActive(item.id)
                  // 手动切页后清掉「参数…」定位目标，别下次再回小工具页时重复高亮
                  setFocusWidgetId(undefined)
                }}
                aria-current={selected ? 'page' : undefined}
                className={cn(
                  'flex h-8 items-center gap-2 rounded-md px-2.5 text-left text-[13px]',
                  'transition-colors duration-150',
                  'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                  selected
                    ? 'bg-accent font-medium text-accent-foreground'
                    : 'text-muted-foreground hover:bg-secondary hover:text-foreground',
                )}
              >
                <Icon className="size-4 shrink-0" />
                {item.label}
              </button>
            )
          })}

          <div className="mt-auto px-2.5 pb-1 text-[11px] leading-relaxed text-muted-foreground/70">
            v0.1.0 · MIT
          </div>
        </nav>

        <main className="min-w-0 flex-1 overflow-y-auto">
          <div className="mx-auto w-full max-w-[640px] px-8 py-7">
            {Page ? (
              <Suspense
                fallback={
                  <div className="py-10 text-center text-xs text-muted-foreground">加载中…</div>
                }
              >
                <Page focusWidgetId={focusWidgetId} />
              </Suspense>
            ) : null}
          </div>
        </main>
      </div>
    </div>
  )
}
