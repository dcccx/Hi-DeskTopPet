import * as React from 'react'
import { AlertTriangle, CheckCircle2, Info, Loader2 } from 'lucide-react'

import { cn } from '../lib/cn'

/* -------------------------------------------------------------------------- */
/* 设置项行：左标题 + 说明，右控件                                             */
/* -------------------------------------------------------------------------- */

export interface SettingRowProps {
  label: React.ReactNode
  /** 说明文字，可为多行 */
  description?: React.ReactNode
  /** 右侧控件 */
  children?: React.ReactNode
  /** 控件在下方整行铺开，而不是靠右 */
  stacked?: boolean
  /** 标签与控件的关联 id（无障碍） */
  htmlFor?: string
  className?: string
}

export function SettingRow({
  label,
  description,
  children,
  stacked = false,
  htmlFor,
  className,
}: SettingRowProps) {
  return (
    <div
      className={cn(
        'flex gap-6 py-3',
        stacked ? 'flex-col gap-2' : 'items-start justify-between',
        className,
      )}
    >
      <div className="min-w-0 flex-1">
        <label
          htmlFor={htmlFor}
          className="block text-[13px] font-medium leading-5 text-foreground"
        >
          {label}
        </label>
        {description && (
          <p className="mt-0.5 max-w-[52ch] text-xs leading-relaxed text-muted-foreground">
            {description}
          </p>
        )}
      </div>
      {children && <div className={cn('shrink-0', stacked && 'w-full')}>{children}</div>}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 设置分组                                                                    */
/* -------------------------------------------------------------------------- */

export interface SettingGroupProps {
  title?: React.ReactNode
  description?: React.ReactNode
  children: React.ReactNode
  className?: string
}

export function SettingGroup({ title, description, children, className }: SettingGroupProps) {
  return (
    <section className={cn('mb-7 last:mb-0', className)}>
      {title && (
        <div className="mb-1">
          <h2 className="text-[13px] font-semibold text-foreground">{title}</h2>
          {description && (
            <p className="mt-0.5 text-xs leading-relaxed text-muted-foreground">{description}</p>
          )}
        </div>
      )}
      {/* 行之间用细线分隔，最后一行不画 */}
      <div className="divide-y divide-border [&>*:first-child]:pt-2">{children}</div>
    </section>
  )
}

/* -------------------------------------------------------------------------- */
/* 提示条                                                                      */
/* -------------------------------------------------------------------------- */

const alertVariants = {
  info: {
    icon: Info,
    cls: 'border-border bg-secondary/60 text-foreground',
    iconCls: 'text-primary',
  },
  success: {
    icon: CheckCircle2,
    cls: 'border-success/30 bg-success/10 text-foreground',
    iconCls: 'text-success',
  },
  warning: {
    icon: AlertTriangle,
    cls: 'border-warning/35 bg-warning/10 text-foreground',
    iconCls: 'text-warning',
  },
  danger: {
    icon: AlertTriangle,
    cls: 'border-destructive/35 bg-destructive/10 text-foreground',
    iconCls: 'text-destructive',
  },
} as const

export type AlertVariant = keyof typeof alertVariants

export interface AlertProps {
  variant?: AlertVariant
  title?: React.ReactNode
  children?: React.ReactNode
  /** 右侧操作（如「去导入」按钮） */
  action?: React.ReactNode
  className?: string
}

export function Alert({ variant = 'info', title, children, action, className }: AlertProps) {
  const { icon: Icon, cls, iconCls } = alertVariants[variant]
  return (
    <div className={cn('flex gap-2.5 rounded-lg border px-3 py-2.5', cls, className)}>
      <Icon className={cn('mt-0.5 size-4 shrink-0', iconCls)} />
      <div className="min-w-0 flex-1">
        {title && <div className="text-[13px] font-medium leading-5">{title}</div>}
        {children && (
          <div className="text-xs leading-relaxed text-muted-foreground">{children}</div>
        )}
      </div>
      {action && <div className="shrink-0 self-center">{action}</div>}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 加载态                                                                      */
/* -------------------------------------------------------------------------- */

export function Spinner({ className }: { className?: string }) {
  return <Loader2 className={cn('size-4 animate-spin text-muted-foreground', className)} />
}

export function LoadingBlock({ text = '加载中…' }: { text?: string }) {
  return (
    <div className="flex items-center justify-center gap-2 py-10 text-xs text-muted-foreground">
      <Spinner />
      {text}
    </div>
  )
}

/* -------------------------------------------------------------------------- */
/* 空状态                                                                      */
/* -------------------------------------------------------------------------- */

export interface EmptyStateProps {
  icon?: React.ReactNode
  title: React.ReactNode
  description?: React.ReactNode
  action?: React.ReactNode
}

export function EmptyState({ icon, title, description, action }: EmptyStateProps) {
  return (
    <div className="flex flex-col items-center gap-2 rounded-lg border border-dashed border-border px-6 py-10 text-center">
      {icon && <div className="text-muted-foreground/70">{icon}</div>}
      <div className="text-[13px] font-medium text-foreground">{title}</div>
      {description && (
        <p className="max-w-[40ch] text-xs leading-relaxed text-muted-foreground">{description}</p>
      )}
      {action && <div className="mt-1">{action}</div>}
    </div>
  )
}
