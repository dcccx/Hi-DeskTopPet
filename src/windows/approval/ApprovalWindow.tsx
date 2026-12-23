import { useCallback, useEffect, useRef, useState } from 'react'
import { ShieldAlert, ShieldCheck, ShieldQuestion, TimerReset } from 'lucide-react'

import {
  describeError,
  extensionApprovalRespond,
  type ExtensionApprovalDecision,
  type ExtensionApprovalRequest,
} from '@/core/api'
import { Alert, Badge, Button, Spinner } from '@/ui'

/**
 * 权限审批窗口（E1 扩展 + A3 Agent 共用）
 *
 * 由主进程在沙箱桥调用 / Agent 工具调用需要确认时显示，并通过 `eval` 注入
 * `window.__approvalShow(request)`。页面还没挂好时后端把请求放进 `window.__approvalPending`，
 * 挂载后在这里排空（同吐司窗口）。
 *
 * 规则（docs/04 §3.2、docs/05 §17）：
 *   - `kind === 'extension'`：标题「扩展请求权限」，中风险允许一次 / 始终允许 / 拒绝，
 *     高风险（`shell:exec`）只有允许一次 / 拒绝，每次调用都要重新确认；
 *   - `kind === 'agent'`：标题「AI 请求确认」，中风险提供「本次会话允许」（只存内存、
 *     不写扩展授权表）；高风险（危险命令）每次都必须单独确认；
 *   - 倒计时到 0 自动按拒绝处理，后端另有 60 秒超时兜底。
 */

interface ApprovalBridge {
  __approvalShow?: (request: ExtensionApprovalRequest) => void
  __approvalClose?: (requestId?: string) => void
  __approvalPending?: ExtensionApprovalRequest[]
}

const RISK_LABEL: Record<ExtensionApprovalRequest['risk'], string> = {
  low: '低风险',
  medium: '中风险',
  high: '高风险',
}

export function ApprovalWindow() {
  const [request, setRequest] = useState<ExtensionApprovalRequest | null>(null)
  const [secondsLeft, setSecondsLeft] = useState(0)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const expiresAtRef = useRef(0)
  const settledRef = useRef(false)

  const show = useCallback((next: ExtensionApprovalRequest) => {
    settledRef.current = false
    expiresAtRef.current = Date.now() + Math.max(1, next.timeoutSec) * 1000
    setSecondsLeft(Math.max(1, next.timeoutSec))
    setBusy(false)
    setError(null)
    setRequest(next)
  }, [])

  const close = useCallback((requestId?: string) => {
    setRequest((prev) => {
      if (!prev) return null
      if (requestId && prev.requestId !== requestId) return prev
      return null
    })
  }, [])

  useEffect(() => {
    const bridge = window as unknown as ApprovalBridge
    bridge.__approvalShow = show
    bridge.__approvalClose = close
    const pending = bridge.__approvalPending
    bridge.__approvalPending = undefined
    if (pending && pending.length > 0) {
      const last = pending[pending.length - 1]
      if (last) show(last)
    }
    return () => {
      delete bridge.__approvalShow
      delete bridge.__approvalClose
    }
  }, [show, close])

  const respond = useCallback(
    async (decision: ExtensionApprovalDecision) => {
      const current = request
      if (!current || settledRef.current) return
      settledRef.current = true
      setBusy(true)
      setError(null)
      try {
        await extensionApprovalRespond(current.requestId, decision)
        setRequest(null)
      } catch (err) {
        settledRef.current = false
        setError(describeError(err))
      } finally {
        setBusy(false)
      }
    },
    [request],
  )

  // 倒计时：到 0 自动拒绝（后端也有超时兜底）
  useEffect(() => {
    if (!request) return
    const tick = (): void => {
      const left = Math.max(0, Math.ceil((expiresAtRef.current - Date.now()) / 1000))
      setSecondsLeft(left)
      if (left <= 0) void respond('deny')
    }
    tick()
    const timer = window.setInterval(tick, 250)
    return () => window.clearInterval(timer)
  }, [request, respond])

  if (!request) {
    return (
      <div className="flex h-full w-full items-center justify-center bg-transparent p-2">
        <div className="flex w-full items-center gap-2 rounded-xl border border-border bg-background px-3 py-2 text-xs text-muted-foreground shadow-xl">
          <ShieldCheck className="size-4" />
          没有待确认的权限请求
        </div>
      </div>
    )
  }

  const isHigh = request.risk === 'high'
  const isAgent = request.kind === 'agent'
  const RiskIcon = isHigh ? ShieldAlert : ShieldQuestion

  return (
    <div className="flex h-full w-full items-center justify-center bg-transparent p-2">
      <div className="flex w-full flex-col rounded-xl border border-border bg-background text-foreground shadow-2xl">
        <header
          data-tauri-drag-region
          className="flex items-start gap-2.5 border-b border-border px-4 py-3"
        >
          <span
            className={`mt-0.5 flex size-8 shrink-0 items-center justify-center rounded-lg ${
              isHigh ? 'bg-destructive/12 text-destructive' : 'bg-warning/15 text-warning'
            }`}
          >
            <RiskIcon className="size-4" aria-hidden />
          </span>
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <h1 className="text-[13px] font-semibold">
                {isAgent ? 'AI 请求确认' : '扩展请求权限'}
              </h1>
              <Badge variant={isHigh ? 'danger' : 'warning'}>{RISK_LABEL[request.risk]}</Badge>
              {isAgent && <Badge variant="outline">Agent 模式</Badge>}
            </div>
            <p className="mt-0.5 truncate text-[11px] text-muted-foreground">
              {isAgent ? (
                <>{request.extensionName}</>
              ) : (
                <>
                  {request.extensionName} · <span className="font-mono">{request.extensionId}</span>
                </>
              )}
            </p>
          </div>
        </header>

        <div className="space-y-2.5 px-4 py-3">
          <div>
            <p className="text-[13px] font-medium text-foreground">{request.title}</p>
            <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
              {request.description}
            </p>
          </div>

          <div className="rounded-lg border border-border bg-secondary/45 px-3 py-2">
            <p className="break-all text-[12px] leading-snug text-foreground">{request.summary}</p>
            <p className="mt-1 font-mono text-[10px] text-muted-foreground">
              {request.method} · {request.permission}
            </p>
          </div>

          {isHigh && (
            <Alert variant="danger" className="py-2 text-[11px]">
              {isAgent
                ? '高风险 / 危险操作：每次调用都必须单独确认，不支持「本次会话允许」。'
                : '高风险能力：每次调用都会单独确认，不支持「始终允许」。'}
            </Alert>
          )}

          {error && (
            <Alert variant="danger" className="py-2 text-[11px]">
              {error}
            </Alert>
          )}

          <p className="flex items-center gap-1.5 text-[10px] leading-relaxed text-muted-foreground">
            <TimerReset className="size-3.5 shrink-0" aria-hidden />
            {secondsLeft} 秒后自动拒绝 ·{' '}
            {isAgent
              ? request.allowAlways && !isHigh
                ? '本次会话允许在重启后失效'
                : '每次调用都需单独确认'
              : '只读/操作都按你选择执行'}
          </p>
        </div>

        <footer className="flex items-center justify-end gap-1.5 border-t border-border px-4 py-2.5">
          {busy && <Spinner className="mr-auto text-muted-foreground" />}
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void respond('deny')}>
            拒绝
          </Button>
          {request.allowAlways && !isHigh && (
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => void respond('allow_always')}
            >
              {isAgent ? '本次会话允许' : '始终允许'}
            </Button>
          )}
          <Button size="sm" disabled={busy} onClick={() => void respond('allow_once')}>
            允许一次
          </Button>
        </footer>
      </div>
    </div>
  )
}
