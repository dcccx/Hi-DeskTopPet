import * as React from 'react'
import { Slider as SliderPrimitive } from 'radix-ui'

import { cn } from '../lib/cn'

/**
 * 滑块
 *
 * 视觉依据：Win11 / Fluent 的轨道厚度与滑块尺寸，交互沿用 Radix 的键盘与无障碍实现。
 * 轨道用 `input` 令牌、已选段用 `primary`，主题包切换后自动跟随。
 */
export const Slider = React.forwardRef<
  React.ElementRef<typeof SliderPrimitive.Root>,
  React.ComponentPropsWithoutRef<typeof SliderPrimitive.Root>
>(({ className, ...props }, ref) => (
  <SliderPrimitive.Root
    ref={ref}
    className={cn(
      'relative flex h-5 w-full touch-none select-none items-center',
      'disabled:cursor-not-allowed disabled:opacity-45',
      className,
    )}
    {...props}
  >
    <SliderPrimitive.Track className="relative h-1 w-full grow overflow-hidden rounded-full bg-input">
      <SliderPrimitive.Range className="absolute h-full bg-primary" />
    </SliderPrimitive.Track>
    <SliderPrimitive.Thumb
      className={cn(
        'block size-3.5 rounded-full border border-border-strong bg-background shadow-sm',
        'transition-colors duration-150',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
      )}
    />
  </SliderPrimitive.Root>
))
Slider.displayName = 'Slider'
