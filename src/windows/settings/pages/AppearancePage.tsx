import { Check, Monitor } from 'lucide-react'

import { cn, THEME_PACKS, type ThemePack, type ThemePreference, useThemePreference } from '@/ui'
import { setThemePreference } from '@/core/theme'
import { PageFooter } from '../parts'

/**
 * 外观
 *
 * 主题切换是「换皮」能力的第一层：配色、圆角、材质（模糊/阴影）都跟着换。
 * 页面里放一块实时预览，让用户当场看到控件的变化，而不是选完回宠物窗口才发现。
 */

export function AppearancePage() {
  const preference = useThemePreference()

  return (
    <div>
      <header className="mb-6">
        <h1 className="text-base font-semibold text-foreground">外观</h1>
        <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
          主题包同时决定配色、圆角与面板材质。切换立即生效，宠物窗口也会一起跟随。
        </p>
      </header>

      <section className="mb-7">
        <h2 className="mb-2.5 text-[13px] font-semibold text-foreground">主题</h2>
        <div className="grid grid-cols-2 gap-2.5">
          <SystemCard selected={preference === 'system'} />
          {THEME_PACKS.map((pack) => (
            <PackCard key={pack.id} pack={pack} selected={preference === pack.id} />
          ))}
        </div>
      </section>

      <section className="mb-7">
        <h2 className="mb-2.5 text-[13px] font-semibold text-foreground">实时预览</h2>
        <PreviewPanel />
      </section>

      <section>
        <h2 className="mb-1.5 text-[13px] font-semibold text-foreground">关于换皮</h2>
        <p className="text-xs leading-relaxed text-muted-foreground">
          界面只消费语义令牌（背景、前景、主色、圆角、模糊量…），主题包负责给这些令牌赋值。
          因此新增一套皮肤只需增加一个主题定义，业务代码零改动。第三方皮肤包将在扩展体系落地后支持。
        </p>
      </section>

      <PageFooter items={['主题 → 跟随系统']} onReset={() => void setThemePreference('system')} />
    </div>
  )
}

/* -------------------------------------------------------------------------- */

function SystemCard({ selected }: { selected: boolean }) {
  const box = selectionClass(selected)

  return (
    <button
      type="button"
      onClick={() => void setThemePreference('system')}
      className={cn(
        'group relative overflow-hidden rounded-lg border text-left transition-colors duration-150',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
        box,
      )}
      aria-pressed={selected}
    >
      <div className="flex h-12 items-center justify-center gap-2 border-b border-border bg-linear-to-br from-muted to-muted-foreground">
        <Monitor className="size-4 text-background drop-shadow" />
      </div>
      <div className="flex items-center justify-between gap-2 px-2.5 py-2">
        <div className="min-w-0">
          <div className="truncate text-[13px] font-medium text-foreground">跟随系统</div>
          <div className="truncate text-[11px] text-muted-foreground">
            按 Windows 深浅色自动切换
          </div>
        </div>
        {selected && <Check className="size-4 shrink-0 text-primary" />}
      </div>
    </button>
  )
}

function PackCard({ pack, selected }: { pack: ThemePack; selected: boolean }) {
  const box = selectionClass(selected)

  return (
    <button
      type="button"
      onClick={() => void setThemePreference(pack.id as ThemePreference)}
      className={cn(
        'group relative overflow-hidden rounded-lg border text-left transition-colors duration-150',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
        box,
      )}
      aria-pressed={selected}
    >
      {/* 配色示意：底色 + 主色的三种浓度，比画个假界面更直观 */}
      <div
        className="flex h-12 items-center justify-center gap-1.5 border-b border-border"
        style={{ background: pack.swatch.base }}
      >
        <span
          className="h-5 w-9 rounded"
          style={{ background: pack.swatch.accent, opacity: 0.95 }}
        />
        <span
          className="h-5 w-4 rounded"
          style={{ background: pack.swatch.accent, opacity: 0.5 }}
        />
        <span className="size-2 rounded-full" style={{ background: pack.swatch.accent }} />
      </div>
      <div className="flex items-center justify-between gap-2 px-2.5 py-2">
        <div className="min-w-0">
          <div className="truncate text-[13px] font-medium text-foreground">{pack.name}</div>
          <div className="truncate text-[11px] text-muted-foreground">{pack.description}</div>
        </div>
        {selected && <Check className="size-4 shrink-0 text-primary" />}
      </div>
    </button>
  )
}

function selectionClass(selected: boolean): string {
  return selected
    ? 'border-primary ring-1 ring-primary/40 bg-accent/40'
    : 'border-border hover:border-border-strong hover:bg-secondary/50'
}

/* -------------------------------------------------------------------------- */

/** 用真实组件搭的小面板，主题一换这里立刻能看到效果 */
function PreviewPanel() {
  return (
    <div className="rounded-lg border border-border bg-background p-3">
      <div className="window-surface p-3">
        <div className="mb-2.5 flex items-center justify-between">
          <span className="text-[12px] font-medium">鲸鱼娘</span>
          <span className="rounded-sm bg-primary/15 px-1.5 py-px text-[10px] font-medium text-primary">
            当前皮肤
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            className="h-7 rounded-md bg-primary px-2.5 text-[12px] font-medium text-primary-foreground"
          >
            主要操作
          </button>
          <button
            type="button"
            className="h-7 rounded-md bg-secondary px-2.5 text-[12px] font-medium text-secondary-foreground"
          >
            次要
          </button>
          <button
            type="button"
            className="h-7 rounded-md border border-border-strong px-2.5 text-[12px] font-medium"
          >
            描边
          </button>

          <span className="ml-auto inline-flex h-5 w-9 items-center rounded-full bg-primary px-0.5">
            <span className="ml-auto size-4 rounded-full bg-white shadow-sm" />
          </span>
        </div>

        <div className="mt-2.5 flex items-center gap-2">
          <span className="rounded-sm bg-success/15 px-1.5 py-px text-[10px] font-medium text-success">
            运行时就绪
          </span>
          <span className="rounded-sm bg-warning/15 px-1.5 py-px text-[10px] font-medium text-warning">
            缺少许可
          </span>
          <span className="numeric ml-auto text-[11px] text-muted-foreground">4.3.13</span>
        </div>
      </div>
      <p className="mt-2 text-[11px] leading-relaxed text-muted-foreground">
        这块面板用的是真实组件，你选的圆角、模糊与强调色都会同步体现。
      </p>
    </div>
  )
}
