import { useMemo } from 'react'

import './ghost.css'

/**
 * 拖拽预览（M6 §6）
 *
 * 起拖时由后端创建，跟着光标走，松手即销毁。它只负责「看起来像正在搬一个东西」：
 * 一个半透明胶囊 + 种类小图标 + 名字。
 *
 * 两条约束：
 *   - **窗口点击穿透**（Rust 侧设的）：不穿透的话鼠标点哪都打在 ghost 上
 *   - **不接收任何输入**：这里没有按钮、没有 hover 态，纯展示
 */

/** 种类 → 一个字的代号。不用 emoji：不同系统字体下大小与基线差别太大 */
const GLYPH: Record<string, string> = {
  clock: '时',
  sys: '系',
  dock: '坞',
}

export function GhostWindow() {
  const params = useMemo(() => new URLSearchParams(window.location.search), [])
  const kind = params.get('kind') ?? ''
  const title = params.get('title') ?? ''

  return (
    <div className="ghost">
      <span className="ghost-glyph" aria-hidden="true">
        {GLYPH[kind] ?? '·'}
      </span>
      <span className="ghost-title">{title || '小工具'}</span>
    </div>
  )
}
