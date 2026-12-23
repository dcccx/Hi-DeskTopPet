/**
 * 聊天窗里的工具卡片与审批卡片（A2，docs/05 §12.2 / §12.3）
 *
 * 两类卡片分开导出：
 *   - `ToolStepCard`：紧凑的「做了什么 + 一句话结果」工具步骤（自动执行 / 已确认 / 已拒绝 / 超时）
 *   - `ApprovalCard`：写操作的本地确认卡片（「允许一次」/「拒绝」，60 秒无响应默认拒绝，没有永久允许）
 *
 * 只依赖 `core/ai/tools` 的展示元数据与 `@/ui`，不引 pi。
 */

import { Check, CircleAlert, Clock, LoaderCircle, ShieldQuestion, Wrench, X } from 'lucide-react'

import { agentToolLabel, describeAgentToolCall, isAgentToolName } from '@/core/ai/agentTools'
import { describeL1ToolCall, l1ToolLabel, l1ToolTier } from '@/core/ai/tools'
import { Button, cn } from '@/ui'

/** 工具短名：先查聊天模式 L1 工具，再查 Agent 模式工具，未知回原名 */
export function toolLabel(name: string): string {
  if (l1ToolTier(name) !== null) return l1ToolLabel(name)
  if (isAgentToolName(name)) return agentToolLabel(name)
  if (name === 'load_skill') return '加载技能'
  return name
}

/** 工具卡片的一句话参数描述：两种工具集共用一套展示 */
export function describeToolCall(name: string, args: unknown): string {
  if (l1ToolTier(name) !== null) return describeL1ToolCall(name, args)
  if (isAgentToolName(name)) return describeAgentToolCall(name, args)
  return ''
}

/** 工具步骤状态：运行中 / 等待确认 / 成功 / 失败 / 被拒绝 / 确认超时 */
export type ToolStepStatus = 'running' | 'pending' | 'ok' | 'error' | 'denied' | 'timeout'

export interface ToolStep {
  callId: string
  name: string
  args: unknown
  tier: 'auto' | 'confirm'
  status: ToolStepStatus
  /** 工具返回的一句话结果（`tool-result` 的 summary） */
  summary?: string
}

/** 待确认的写操作（ChatWindow 维护；审批卡片只读） */
export interface ApprovalView {
  callId: string
  name: string
  args: unknown
  /** 超时时间（epoch ms）：到点后前端按「超时拒绝」收起卡片，后端定时器兜底 */
  expiresAt: number
  /** `open_dock_item` 的条目详情（用于确认框显示名称与目标）；null 表示条目不存在 */
  dockItem?: { label: string; target: string } | null
}

const STATUS_META: Record<
  ToolStepStatus,
  { label: string; icon: typeof Check; cls: string; spin?: boolean }
> = {
  running: { label: '执行中', icon: LoaderCircle, cls: 'text-muted-foreground', spin: true },
  pending: { label: '等待确认', icon: ShieldQuestion, cls: 'text-warning' },
  ok: { label: '完成', icon: Check, cls: 'text-success' },
  error: { label: '失败', icon: CircleAlert, cls: 'text-destructive' },
  denied: { label: '已拒绝', icon: X, cls: 'text-muted-foreground' },
  timeout: { label: '已超时', icon: Clock, cls: 'text-muted-foreground' },
}

function firstLine(text: string, max: number): string {
  const line = text.split(/\r?\n/).find((item) => item.trim()) ?? ''
  const flat = line.replace(/\s+/g, ' ').trim()
  return flat.length > max ? `${flat.slice(0, max)}…` : flat
}

/** 工具步骤卡片的「一句话结果」：成功时取工具返回首行；拒绝 / 超时给固定说明 */
export function toolStepDetail(step: ToolStep): string {
  if (step.status === 'denied') return '已拒绝，没有执行'
  if (step.status === 'timeout') return '60 秒内没有确认，已自动拒绝'
  if (step.status === 'error' && step.summary) {
    // Agent 模式下拒绝 / 超时由 Rust 返回错误文案：保留完整原因，但压成一行
    return firstLine(step.summary, 72)
  }
  if (!step.summary) return ''
  return firstLine(step.summary, 64)
}

/** 紧凑工具步骤卡片（在助手消息内按调用顺序排列） */
export function ToolStepCard({ step }: { step: ToolStep }) {
  const meta = STATUS_META[step.status]
  const Icon = meta.icon
  const label = toolLabel(step.name)
  const desc = describeToolCall(step.name, step.args)
  const detail = toolStepDetail(step)
  return (
    <div className="flex flex-col gap-0.5 rounded-lg border border-border/70 bg-secondary/35 px-2.5 py-1.5 text-[11px] leading-4">
      <div className="flex min-w-0 items-center gap-1.5">
        <Wrench className="size-3 shrink-0 text-muted-foreground" aria-hidden />
        <span className="shrink-0 font-medium text-foreground">{label}</span>
        {desc && <span className="min-w-0 flex-1 truncate text-muted-foreground">{desc}</span>}
        <span className={cn('ml-auto flex shrink-0 items-center gap-1', meta.cls)}>
          <Icon className={cn('size-3', meta.spin && 'animate-spin')} aria-hidden />
          <span>{meta.label}</span>
        </span>
      </div>
      {detail && (
        <p className="truncate pl-[18px] text-muted-foreground/90" title={detail}>
          {detail}
        </p>
      )}
    </div>
  )
}

/** 审批卡片的标题与说明（按工具名给出人类可读的确认文案） */
export function approvalCopy(approval: ApprovalView): { title: string; detail: string } {
  if (approval.name === 'open_dock_item') {
    const id = (approval.args as { id?: unknown } | null)?.id
    const rawId = typeof id === 'string' ? id : ''
    if (approval.dockItem === undefined) {
      return { title: '打开快捷通道条目', detail: '正在读取条目信息…' }
    }
    if (approval.dockItem === null) {
      return {
        title: `打开快捷通道条目（${rawId || '未知 id'}）`,
        detail: '这个条目可能已被删除，确认后会返回失败。',
      }
    }
    return {
      title: `打开「${approval.dockItem.label || approval.dockItem.target}」`,
      detail: `目标：${approval.dockItem.target}`,
    }
  }
  if (approval.name === 'list_dock_items') {
    return {
      title: '查看快捷通道条目列表',
      detail: '只读取条目名称、类型与分组，不会打开任何东西。',
    }
  }
  return {
    title: toolLabel(approval.name),
    detail: '这个操作需要你确认后才会执行。',
  }
}

/**
 * 写操作确认卡片
 *
 * 「允许一次」/「拒绝」；没有「一律允许」。`secondsLeft` 由 ChatWindow 的倒计时提供。
 */
export function ApprovalCard({
  approval,
  secondsLeft,
  onAllow,
  onDeny,
}: {
  approval: ApprovalView
  secondsLeft: number
  onAllow: () => void
  onDeny: () => void
}) {
  const { title, detail } = approvalCopy(approval)
  return (
    <div
      className="rounded-xl border border-warning/45 bg-warning/10 p-2.5"
      role="group"
      aria-label="需要确认的操作"
    >
      <div className="flex items-start gap-2">
        <ShieldQuestion className="mt-0.5 size-4 shrink-0 text-warning" aria-hidden />
        <div className="min-w-0 flex-1">
          <p className="text-[12px] font-medium leading-5 break-words text-foreground">{title}</p>
          <p className="mt-0.5 text-[11px] leading-4 break-all text-muted-foreground">{detail}</p>
          <p className="mt-1 text-[10px] leading-4 text-muted-foreground/85">
            {secondsLeft} 秒后自动拒绝 · 只允许这一次，不会记住「一律允许」
          </p>
        </div>
      </div>
      <div className="mt-2 flex justify-end gap-1.5">
        <Button size="sm" variant="outline" onClick={onDeny}>
          拒绝
        </Button>
        <Button size="sm" onClick={onAllow}>
          允许一次
        </Button>
      </div>
    </div>
  )
}
