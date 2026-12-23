import { useEffect, useRef, useState, type ReactNode } from 'react'
import { listen } from '@tauri-apps/api/event'

import { describeError, extensionScriptWidget, widgetRpcReply } from '@/core/api'
import { ExtensionRuntimeManager, defaultRuntimeDeps } from '@/core/extensions/runtime'
import './script-widget.css'

/**
 * 脚本型小工具（E3）内容区
 *
 * 扩展脚本在沙箱 Worker 里运行（无 DOM / 无 fetch，权限经 Rust 裁决），只能通过
 * `bridge.render(view)` 描述「受限视图树」交给宿主渲染；宿主不解析 HTML、不用 innerHTML，
 * 每种节点都按白名单字段取值并截断长度。点击按钮通过 `widget:action` 事件回传给脚本，
 * 脚本重新 `bridge.render()` 刷新内容。
 */

const MAX_DEPTH = 8
const MAX_CHILDREN = 64
const MAX_TEXT = 400

type ScriptView = { type: string; [key: string]: unknown }

function asView(value: unknown): ScriptView | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null
  const record = value as Record<string, unknown>
  if (typeof record.type !== 'string') return null
  return record as ScriptView
}

export function ScriptWidgetBody({
  extensionId,
  widgetId,
}: {
  extensionId: string
  widgetId: string
}) {
  const [view, setView] = useState<ScriptView | null>(null)
  const [error, setError] = useState('')
  const [rev, setRev] = useState(0)
  const managerRef = useRef<ExtensionRuntimeManager | null>(null)
  const extensionRef = useRef(extensionId)
  extensionRef.current = extensionId

  // 扩展安装 / 启停 / 开发模式热重载都会广播 extension:changed：重新拉脚本并重建 Worker
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    void listen('extension:changed', () => {
      if (alive) setRev((value) => value + 1)
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [])

  // P1：Rust Widget Broker 通过 `widget:rpc` 事件请求脚本小工具的 state / action
  // （AI 工具、扩展间 bridge.widget.call、状态摘要注入都走这里；只处理发给本窗口的请求）
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    void listen<{
      requestId: string
      extensionId: string
      widgetId: string
      instanceId: string
      op: string
      action: string | null
      args: unknown
    }>('widget:rpc', (event) => {
      const payload = event.payload
      if (!payload || payload.extensionId !== extensionId || payload.widgetId !== widgetId) return
      const manager = managerRef.current
      if (!manager) {
        void widgetRpcReply(payload.requestId, false, null, '脚本小工具尚未就绪').catch(
          () => undefined,
        )
        return
      }
      const op: 'state' | 'action' | 'describe' =
        payload.op === 'action' ? 'action' : payload.op === 'describe' ? 'describe' : 'state'
      const args =
        payload.args && typeof payload.args === 'object' && !Array.isArray(payload.args)
          ? (payload.args as Record<string, unknown>)
          : {}
      const params =
        op === 'action'
          ? {
              widgetId,
              instanceId: payload.instanceId,
              action: payload.action ?? '',
              args,
            }
          : { widgetId, instanceId: payload.instanceId }
      void manager.callWidget(extensionId, op, params).then(
        (value) => {
          void widgetRpcReply(payload.requestId, true, value ?? null, null).catch(() => undefined)
        },
        (err: unknown) => {
          void widgetRpcReply(payload.requestId, false, null, describeError(err)).catch(
            () => undefined,
          )
        },
      )
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [extensionId, widgetId])

  useEffect(() => {
    let disposed = false
    let manager: ExtensionRuntimeManager | null = null
    setView(null)
    setError('')
    void extensionScriptWidget(extensionId, widgetId)
      .then((info) => {
        if (disposed) return
        manager = new ExtensionRuntimeManager({
          deps: defaultRuntimeDeps,
          widgetId,
          onRender: (id, next) => {
            if (disposed || id !== extensionId) return
            const parsed = asView(next)
            if (parsed) setView(parsed)
          },
        })
        managerRef.current = manager
        manager.applyState({ allDisabled: false, extensions: [{ ...info, id: extensionId }] })
      })
      .catch((err) => {
        if (!disposed) setError(describeError(err))
      })
    return () => {
      disposed = true
      manager?.dispose()
      managerRef.current = null
    }
  }, [extensionId, widgetId, rev])

  if (error) return <p className="widget-error">{error}</p>
  if (!view) return <p className="widget-hint">脚本正在启动…</p>

  const emitAction = (action: string): void => {
    managerRef.current?.emit(extensionRef.current, 'widget:action', { action })
  }

  return <div className="sw-root">{renderView(view, emitAction, 0)}</div>
}

function renderView(node: unknown, onAction: (action: string) => void, depth: number): ReactNode {
  const view = asView(node)
  if (!view || depth > MAX_DEPTH) return null
  const children = Array.isArray(view.children) ? view.children.slice(0, MAX_CHILDREN) : []

  switch (view.type) {
    case 'stack':
    case 'row': {
      const gap =
        typeof view.gap === 'number' && Number.isFinite(view.gap)
          ? Math.max(0, Math.min(24, view.gap))
          : 6
      return (
        <div
          key={`${depth}-${view.type}`}
          className={view.type === 'row' ? 'sw-row' : 'sw-stack'}
          style={{ gap }}
        >
          {children.map((child, index) => (
            <span key={index} className="sw-cell">
              {renderView(child, onAction, depth + 1)}
            </span>
          ))}
        </div>
      )
    }
    case 'text': {
      const text = typeof view.text === 'string' ? view.text.slice(0, MAX_TEXT) : ''
      const size =
        view.size === 'xl' ? 'xl' : view.size === 'lg' ? 'lg' : view.size === 'sm' ? 'sm' : 'md'
      const tone =
        view.tone === 'muted' || view.tone === 'accent' || view.tone === 'danger'
          ? view.tone
          : view.tone === 'success'
            ? 'success'
            : 'default'
      return (
        <span
          className={`sw-text sw-size-${size} sw-tone-${tone}${view.bold === true ? ' is-bold' : ''}`}
        >
          {text}
        </span>
      )
    }
    case 'bar': {
      const percent =
        typeof view.percent === 'number' && Number.isFinite(view.percent)
          ? Math.max(0, Math.min(100, view.percent))
          : 0
      const label = typeof view.label === 'string' ? view.label.slice(0, 120) : ''
      const text = typeof view.text === 'string' ? view.text.slice(0, 120) : ''
      return (
        <span className="sw-bar-row">
          {label && <span className="sw-bar-label">{label}</span>}
          <span className="sw-bar-track" role="presentation">
            <span className="sw-bar-fill" style={{ width: `${percent}%` }} />
          </span>
          {text && <span className="sw-bar-text numeric">{text}</span>}
        </span>
      )
    }
    case 'button': {
      const label = typeof view.label === 'string' ? view.label.slice(0, 60) : '按钮'
      const action = typeof view.action === 'string' ? view.action.slice(0, 60) : ''
      const disabled = view.disabled === true
      return (
        <button
          type="button"
          className={`sw-button${view.primary === true ? ' is-primary' : ''}`}
          disabled={disabled || !action}
          onClick={() => {
            if (action) onAction(action)
          }}
        >
          {label}
        </button>
      )
    }
    case 'spacer':
      return <span className="sw-spacer" />
    default:
      return (
        <span className="sw-text sw-tone-muted">
          未知视图节点：{String(view.type).slice(0, 20)}
        </span>
      )
  }
}
