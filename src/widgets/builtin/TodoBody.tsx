import { useState } from 'react'

import { taskEmitEvent } from '@/core/api'

import './builtin.css'

export interface TodoItem {
  id: string
  text: string
  done: boolean
}

export interface TodoConfig {
  /** 待办列表，存在实例 config 里 */
  items?: TodoItem[]
}

const MAX_ITEMS = 100

/**
 * 待办内容（内置 widget）
 *
 * 数据存在实例 config（每个待办小工具独立）；添加后按 Enter 提交，点复选框切换完成，
 * 右侧 × 删除。外部扩展复用待办数据请调用官方 `official.todo` 的 `todo:*` 命令。
 */
export function TodoBody({
  config,
  onChange,
}: {
  config: TodoConfig
  onChange: (patch: TodoConfig) => void
}) {
  const items = Array.isArray(config.items) ? config.items : []
  const [draft, setDraft] = useState('')

  const save = (next: TodoItem[]): void => onChange({ items: next })

  const add = (): void => {
    const text = draft.trim().slice(0, 120)
    if (!text) return
    if (items.length >= MAX_ITEMS) return
    const item: TodoItem = {
      id: `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`,
      text,
      done: false,
    }
    save([...items, item])
    setDraft('')
  }

  const toggle = (id: string): void => {
    const target = items.find((item) => item.id === id)
    const nextDone = target ? !target.done : false
    save(items.map((item) => (item.id === id ? { ...item, done: !item.done } : item)))
    // 事件联动（P1 内置白名单）：完成一条待办 → widget:todo:completed
    if (nextDone) void taskEmitEvent('widget:todo:completed').catch(() => undefined)
  }

  const remove = (id: string): void => {
    save(items.filter((item) => item.id !== id))
  }

  const remaining = items.filter((item) => !item.done).length

  return (
    <div className="bw-todo">
      <div className="bw-todo-head">
        <span>待办</span>
        <span className="bw-todo-count numeric">
          {remaining}/{items.length}
        </span>
      </div>
      <div className="bw-todo-list">
        {items.length === 0 ? (
          <p className="bw-note">还没有待办，在下面输入一条吧</p>
        ) : (
          items.map((item) => (
            <div key={item.id} className={item.done ? 'bw-todo-item is-done' : 'bw-todo-item'}>
              <button
                type="button"
                className={item.done ? 'bw-todo-check is-on' : 'bw-todo-check'}
                aria-label={item.done ? `标记未完成：${item.text}` : `标记完成：${item.text}`}
                aria-pressed={item.done}
                onClick={() => toggle(item.id)}
              >
                {item.done ? '✓' : ''}
              </button>
              <span className="bw-todo-text" title={item.text}>
                {item.text}
              </span>
              <button
                type="button"
                className="bw-todo-del"
                aria-label={`删除待办：${item.text}`}
                title="删除"
                onClick={() => remove(item.id)}
              >
                ×
              </button>
            </div>
          ))
        )}
      </div>
      <div className="bw-todo-add">
        <input
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') add()
          }}
          maxLength={120}
          placeholder="添加待办，回车保存"
          aria-label="添加待办"
          className="bw-todo-input"
        />
        <button type="button" className="bw-chip" onClick={add} disabled={!draft.trim()}>
          添加
        </button>
      </div>
    </div>
  )
}
