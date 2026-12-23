import { clsx, type ClassValue } from 'clsx'
import { twMerge } from 'tailwind-merge'

/** 合并类名。后写的 Tailwind 类覆盖同族前写的（避免样式冲突靠顺序猜） */
export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs))
}
