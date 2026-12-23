import { useState } from 'react'
import { RotateCcw } from 'lucide-react'

import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  cn,
} from '@/ui'

/**
 * 设置页的公共零件
 *
 * 七个页面统一用这一套页头 / 页脚，避免每页各写一份「标题 + 说明 + 恢复默认」，
 * 也保证「恢复本页默认」的位置与文案在每页一致（用户第二次就能找到它在哪）。
 */

export function PageHeader({ title, description }: { title: string; description: string }) {
  return (
    <header className="mb-6">
      <h1 className="text-base font-semibold text-foreground">{title}</h1>
      <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{description}</p>
    </header>
  )
}

export interface PageFooterProps {
  /** 本页会被重置的项目，确认框里逐条列出 */
  items: string[]
  /** 至少要重置哪些字段——由页面自己决定（有的字段在后端，有的在前端主题） */
  onReset: () => Promise<void> | void
  /** 重置成功后的提示，显示在页脚 */
  notice?: string
  className?: string
}

/**
 * 「恢复本页默认」
 *
 * 只重置**本页**的字段，不是整份配置 —— 在「外观」页点恢复默认不该顺手把宠物的
 * 不透明度也改回去。确认框必须列出会重置哪几项：用户点这个按钮时通常已经记不清
 * 这页上有多少个开关了。
 */
export function PageFooter({ items, onReset, notice, className }: PageFooterProps) {
  const [open, setOpen] = useState(false)
  const [busy, setBusy] = useState(false)

  const confirmed = async () => {
    setBusy(true)
    try {
      await onReset()
      setOpen(false)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className={cn('mt-8 border-t border-border pt-4', className)}>
      <div className="flex items-start justify-between gap-4">
        <p className="max-w-[46ch] text-[11px] leading-relaxed text-muted-foreground">
          {notice || '所有改动即时生效并自动保存。'}
        </p>
        <Button
          variant="ghost"
          size="sm"
          className="shrink-0 text-muted-foreground"
          onClick={() => setOpen(true)}
        >
          <RotateCcw />
          恢复本页默认
        </Button>
      </div>

      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>恢复本页默认？</DialogTitle>
            <DialogDescription>下面这些项目会回到初始值，其它页面不受影响。</DialogDescription>
          </DialogHeader>
          <ul className="my-1 space-y-1.5">
            {items.map((item) => (
              <li key={item} className="flex items-start gap-2 text-[13px] text-foreground">
                <span className="mt-[7px] size-1 shrink-0 rounded-full bg-muted-foreground/60" />
                {item}
              </li>
            ))}
          </ul>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setOpen(false)} disabled={busy}>
              取消
            </Button>
            <Button onClick={() => void confirmed()} disabled={busy}>
              {busy ? '正在恢复…' : '恢复默认'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
