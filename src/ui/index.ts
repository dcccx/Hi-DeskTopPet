/**
 * 设计系统出口
 *
 * 约定：业务代码只从这里 import，不直接引 `radix-ui` 或写 Tailwind 原语组装控件。
 * 这样换皮肤 / 换实现时只需改这一层。
 */

export * from './lib/cn'
export * from './lib/theme'
export * from './hooks/use-theme'

export * from './components/button'
export * from './components/input'
export * from './components/switch'
export * from './components/slider'
export * from './components/select'
export * from './components/dialog'
export * from './components/tooltip'
export * from './components/primitives'
export * from './components/feedback'
