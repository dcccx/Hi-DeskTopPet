import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

import {
  describeError,
  petwidgetFetch,
  petwidgetViewSpec,
  type PetWidgetViewSpec,
} from '@/core/api'

/**
 * 声明式扩展小工具的内容区（M6 第 6 步）
 *
 * 这里**不执行包里任何代码**：包的 `widget.json` 只声明「取哪个地址、挑哪些字段、
 * 怎么排两栏」，渲染全部由这个组件按 `view.type` 完成。所以一个来源不明的包最多
 * 只可能显示它自己那几个字段，拿不到 webview 的任何能力。
 *
 * 三条实现约定：
 *
 * 1. **取数串行成链**（`setTimeout` 而不是 `setInterval`）：网络慢的时候定时器不会
 *    堆起来连打同一个数据源。
 * 2. **失败不清空已有数据**：只把错误标在角落。一个「看着还是上次数值、但标了
 *    『未更新』」的卡片，比一张突然变成错误信息的卡片有用得多。
 * 3. **窗口隐藏时停止刷新**：`visibilitychange` 回来时立刻补一次。桌面上摆着八个
 *    widget 时，这一条能省掉大半后台请求。
 */

/** 取数失败后的重试间隔：既不走 `refresh`（可能是一小时），也不连着打 */
const RETRY_MS = 30_000
/** 缺字段时显示什么 */
const MISSING = '—'

export function ExtensionBody({
  widgetId,
  kind,
  params,
}: {
  widgetId: string
  kind: string
  /** 实例 config 里的参数覆盖（`{"symbol":"ETHUSDT"}`），没配就走清单默认值 */
  params?: Record<string, string>
}) {
  const [spec, setSpec] = useState<PetWidgetViewSpec | null>(null)
  const [values, setValues] = useState<Record<string, string>>({})
  const [error, setError] = useState('')
  const [ready, setReady] = useState(false)

  // params 每次渲染都是新对象，用序列化后的键做依赖，避免无限重启取数链
  const paramsKey = useMemo(() => JSON.stringify(params ?? {}), [params])
  const paramsRef = useRef(params)
  paramsRef.current = params

  useEffect(() => {
    let cancelled = false
    let timer: number | undefined
    let seen: PetWidgetViewSpec | null = null
    /** 一轮取数还没回来时不再起下一轮（切回前台可能连触发两次） */
    let inFlight = false

    const pull = async (next: PetWidgetViewSpec) => {
      const overrides = paramsRef.current ?? {}
      // 多个数据源并发拉：它们之间没有依赖，串行只会让「两个字段」等到两次超时
      const results = await Promise.all(
        next.sources.map((source) =>
          petwidgetFetch(widgetId, source.id, overrides).then((res) => res.values),
        ),
      )
      if (cancelled) return
      setValues(Object.assign({}, ...results) as Record<string, string>)
      setError('')
      setReady(true)
    }

    const cycle = async () => {
      if (inFlight) return
      inFlight = true
      try {
        if (!seen) {
          seen = await petwidgetViewSpec(kind)
          if (cancelled) return
          setSpec(seen)
        }
        await pull(seen)
        if (cancelled) return
        timer = window.setTimeout(() => void cycle(), Math.max(seen.refresh, 30) * 1000)
      } catch (err) {
        if (cancelled) return
        setError(describeError(err))
        setReady(true)
        timer = window.setTimeout(() => void cycle(), RETRY_MS)
      } finally {
        inFlight = false
      }
    }

    void cycle()

    const onVisibility = (): void => {
      if (document.hidden) return
      // 回到前台：立刻补一次，并把下一次推到完整的 refresh 之后
      window.clearTimeout(timer)
      void cycle()
    }
    document.addEventListener('visibilitychange', onVisibility)

    return () => {
      cancelled = true
      window.clearTimeout(timer)
      document.removeEventListener('visibilitychange', onVisibility)
    }
    // paramsKey 变化要重新取数（用户改了交易对这类参数）
  }, [widgetId, kind, paramsKey])

  /** 把 `{{key}}` 换成值：`{{name}}` 特指小工具名，取不到的字段显示 `—` */
  const render = useCallback(
    (text: string) =>
      text.replace(/\{\{([\w-]+)\}\}/g, (_, key: string) => {
        if (key === 'name') return spec?.name ?? ''
        return values[key] ?? MISSING
      }),
    [spec, values],
  )

  if (!ready) return <p className="widget-hint">…</p>

  if (error && Object.keys(values).length === 0) {
    return (
      <p className="widget-error" title={error}>
        {error}
      </p>
    )
  }

  const view = spec?.view
  const stale = error !== ''

  return (
    <div className="ext" title={stale ? error : undefined}>
      {view?.title && <p className="ext-title">{render(view.title)}</p>}

      {view?.type === 'text' ? (
        <p className="ext-text">{render(view.text ?? '')}</p>
      ) : (
        <dl className="ext-fields">
          {(view?.fields ?? []).map((row) => (
            <div className="ext-row" key={row.label}>
              <dt className="ext-label">{row.label}</dt>
              <dd className={`ext-value${row.align === 'right' ? ' is-right' : ''}`}>
                {render(row.value)}
              </dd>
            </div>
          ))}
        </dl>
      )}

      {/* 失败时只标一个角标：数值还留在屏幕上，用户至少知道「这是旧的」 */}
      {stale && (
        <span className="ext-stale" aria-label="数据未更新">
          未更新
        </span>
      )}
    </div>
  )
}
