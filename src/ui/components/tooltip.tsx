import * as React from 'react'
import { Tooltip as TooltipPrimitive } from 'radix-ui'

import { cn } from '../lib/cn'

/** 需要在一棵树的根部放一次 */
export const TooltipProvider = TooltipPrimitive.Provider

export const TooltipRoot = TooltipPrimitive.Root

export const TooltipTrigger = TooltipPrimitive.Trigger

export interface TooltipProps {
  content: React.ReactNode
  children: React.ReactNode
  side?: 'top' | 'right' | 'bottom' | 'left'
  delay?: number
}

/** 常用形态：包一层触发元素 + 一条提示文本 */
export function Tooltip({ content, children, side = 'bottom', delay = 400 }: TooltipProps) {
  return (
    <TooltipRoot delayDuration={delay}>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      <TooltipPrimitive.Portal>
        <TooltipPrimitive.Content
          side={side}
          sideOffset={6}
          className={cn(
            'anim-pop z-[60] max-w-[240px] rounded-md border border-border bg-popover px-2 py-1',
            'text-[11px] leading-relaxed text-popover-foreground shadow-lg',
          )}
        >
          {content}
        </TooltipPrimitive.Content>
      </TooltipPrimitive.Portal>
    </TooltipRoot>
  )
}
