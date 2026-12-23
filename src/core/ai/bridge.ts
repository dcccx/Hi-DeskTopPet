/**
 * pi-ai ↔ Rust 流式 HTTPS 通道 的浏览器 fetch 桥
 *
 * 为什么需要：pi-ai 在 WebView2 里走各厂商 SDK，SDK 最终调用全局 `fetch`。
 * 直接让它们联网会撞 CORS，而且 API Key 必须留在 Rust 侧（DPAPI 密文）。
 * 这里安装一个全局 fetch 包装（只拦截匹配 `AiFetchRoute.baseUrl` 的请求）：
 *
 *   SDK fetch(url, init)
 *     → 去掉 SDK 生成的 Authorization / x-api-key
 *     → 调 Rust `net_stream_start`（带 authSecret = DPAPI 名称，Key 不过前端）
 *     → 把 `net:stream` 的 open/data/end/error 事件拼成 `Response` + `ReadableStream`
 *
 * 非 AI 请求（素材 fetch、其它网络）原样交给原生 fetch，不受影响。
 * 响应为非 2xx / 网络错误时返回带真实状态码的合成 Response（而不是 reject）：
 * pi-ai 的 SDK 会把 response body 当成 APIError 文案，直接 reject 只会得到
 * 一句无信息的 "Connection error."。
 */

export interface BridgeStreamEvent {
  id: string
  kind: 'open' | 'data' | 'end' | 'error'
  status?: number
  headers?: Record<string, string>
  data?: string
  error?: string
}

export interface BridgeStreamRequest {
  id: string
  url: string
  method: string
  headers: [string, string][]
  body?: string
  authSecret?: string
  authStyle?: 'bearer' | 'x-api-key'
  idleTimeoutSec?: number
}

export interface BridgeStreamTransport {
  start(req: BridgeStreamRequest): Promise<void>
  cancel(id: string): Promise<boolean>
  subscribe(handler: (event: BridgeStreamEvent) => void): Promise<() => void>
}

export interface AiFetchRoute {
  /** 该路由接管的请求前缀（pi-ai Model.baseUrl） */
  baseUrl: string
  /** 由 Rust 注入鉴权头：密钥名 + 方式；本地 Ollama 为 null */
  auth: { secret: string; style: 'bearer' | 'x-api-key' } | null
  transport: BridgeStreamTransport
  idleTimeoutSec?: number
}

/* -------------------------------------------------------------------------- */
/* 全局 fetch 包装                                                             */
/* -------------------------------------------------------------------------- */

const routes: AiFetchRoute[] = []
let installed = false
let originalFetch: typeof fetch | null = null
let requestSeq = 0

function normalizeBase(url: string): string {
  return url.trim().replace(/\/+$/, '')
}

function matchBase(url: string, baseUrl: string): boolean {
  const base = normalizeBase(baseUrl)
  if (!base || !url.startsWith(base)) return false
  const rest = url.slice(base.length)
  return rest === '' || rest.startsWith('/') || rest.startsWith('?')
}

function findRoute(url: string): AiFetchRoute | null {
  for (let i = routes.length - 1; i >= 0; i -= 1) {
    const route = routes[i]
    if (route && matchBase(url, route.baseUrl)) return route
  }
  return null
}

function ensureInstalled(): void {
  if (installed) return
  installed = true
  originalFetch = globalThis.fetch.bind(globalThis)
  globalThis.fetch = ((input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url
    const route = findRoute(url)
    if (!route) return originalFetch!(input, init)
    return bridgedFetch(route, input, init)
  }) as typeof fetch
}

/** 注册一条 AI 路由；返回卸载函数（本轮请求结束 / 组件卸载时调用） */
export function installAiFetchBridge(route: AiFetchRoute): () => void {
  ensureInstalled()
  const entry: AiFetchRoute = { ...route, baseUrl: normalizeBase(route.baseUrl) }
  routes.push(entry)
  return () => {
    const index = routes.indexOf(entry)
    if (index >= 0) routes.splice(index, 1)
  }
}

/* -------------------------------------------------------------------------- */
/* 请求 / 响应桥接                                                             */
/* -------------------------------------------------------------------------- */

const DROP_REQUEST_HEADERS = new Set([
  // 鉴权由 Rust 注入，SDK 拿到的只是占位 Key
  'authorization',
  'proxy-authorization',
  'x-api-key',
  'api-key',
  'x-goog-api-key',
  // 由 Rust 客户端接管
  'host',
  'content-length',
  'transfer-encoding',
  'connection',
  'accept-encoding',
  'proxy-connection',
  'upgrade',
  'te',
  'trailer',
  // fetch 自动加的内容协商头，保留反而容易撞上非 ASCII
  'accept-language',
  'cookie',
])

/** Rust 侧只接受可打印 ASCII 的请求头值；不合规的 SDK 头直接丢掉而不是让整次请求失败 */
function asciiHeaderValue(value: string): string | null {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i)
    if (code !== 0x09 && (code < 0x20 || code > 0x7e)) return null
  }
  return value
}

function errorMessageOf(err: unknown): string {
  if (err instanceof Error && err.message) return err.message
  if (typeof err === 'string' && err.trim()) return err
  return '请求失败'
}

/** 构造合成错误响应：尽量保留真实 HTTP 状态与 JSON 错误体，让 SDK 的文案可读 */
function errorResponse(message: string): Response {
  const trimmed = message.trim() || '请求失败'
  const matched = /^HTTP\s+(\d{3})(?:\s*:?\s*)?([\s\S]*)$/.exec(trimmed)
  let status = 502
  let body = trimmed
  if (matched) {
    const code = Number(matched[1])
    if (code >= 400 && code <= 599) {
      status = code
      body = matched[2]?.trim() || trimmed
    }
  }
  const contentType = body.trimStart().startsWith('{')
    ? 'application/json; charset=utf-8'
    : 'text/plain; charset=utf-8'
  try {
    return new Response(body, { status, headers: { 'content-type': contentType } })
  } catch {
    return new Response(trimmed, {
      status: 502,
      headers: { 'content-type': 'text/plain; charset=utf-8' },
    })
  }
}

async function bridgedFetch(
  route: AiFetchRoute,
  input: RequestInfo | URL,
  init?: RequestInit,
): Promise<Response> {
  const request = new Request(input, init)
  const url = request.url
  const method = (request.method || 'GET').toUpperCase()

  const headers: [string, string][] = []
  request.headers.forEach((value, key) => {
    const lower = key.toLowerCase()
    if (DROP_REQUEST_HEADERS.has(lower)) return
    const safe = asciiHeaderValue(value)
    if (safe !== null) headers.push([key, safe])
  })

  let body: string | undefined
  if (method !== 'GET' && method !== 'HEAD') {
    try {
      const text = await request.text()
      if (text.length > 0) body = text
    } catch (err) {
      return errorResponse(`读取请求体失败：${errorMessageOf(err)}`)
    }
  }

  requestSeq += 1
  const id = `ai_${Date.now().toString(36)}_${requestSeq}`
  const encoder = new TextEncoder()

  return new Promise<Response>((resolve) => {
    let streamController: ReadableStreamDefaultController<Uint8Array> | null = null
    let settled = false
    let closed = false
    let unlisten: (() => void) | null = null
    let abortHandler: (() => void) | null = null
    let cancelledBeforeStart = false

    const cleanup = (): void => {
      if (unlisten) {
        const fn = unlisten
        unlisten = null
        fn()
      }
      if (abortHandler) {
        request.signal.removeEventListener('abort', abortHandler)
        abortHandler = null
      }
    }

    const failBeforeOpen = (message: string): void => {
      if (settled) return
      settled = true
      cleanup()
      resolve(errorResponse(message))
    }

    const onEvent = (event: BridgeStreamEvent): void => {
      if (event.id !== id) return
      switch (event.kind) {
        case 'open': {
          if (settled) return
          settled = true
          const stream = new ReadableStream<Uint8Array>({
            start(controller) {
              streamController = controller
            },
            cancel() {
              void route.transport.cancel(id).catch(() => undefined)
            },
          })
          resolve(
            new Response(stream, {
              status: event.status ?? 200,
              headers: new Headers(event.headers ?? {}),
            }),
          )
          return
        }
        case 'data': {
          if (closed || !event.data) return
          streamController?.enqueue(encoder.encode(event.data))
          return
        }
        case 'end': {
          if (closed) return
          closed = true
          try {
            streamController?.close()
          } catch {
            /* 已关闭 */
          }
          cleanup()
          return
        }
        case 'error': {
          const message = event.error || '网络请求失败'
          if (!settled) {
            failBeforeOpen(message)
            return
          }
          if (closed) return
          closed = true
          try {
            streamController?.error(new Error(message))
          } catch {
            /* 流已结束 */
          }
          cleanup()
          return
        }
      }
    }

    abortHandler = () => {
      void route.transport.cancel(id).catch(() => undefined)
      const abortError = new DOMException('The operation was aborted.', 'AbortError')
      if (!settled) {
        if (cancelledBeforeStart) return
        failBeforeOpen('已取消')
        return
      }
      if (!closed) {
        closed = true
        try {
          streamController?.error(abortError)
        } catch {
          /* 已关闭 */
        }
        cleanup()
      }
    }

    if (request.signal.aborted) {
      cancelledBeforeStart = true
      resolve(errorResponse('已取消'))
      return
    }
    request.signal.addEventListener('abort', abortHandler, { once: true })

    void route.transport
      .subscribe(onEvent)
      .then(async (unsubscribe) => {
        // 订阅回来之前可能已经 abort / 报错结算：不要再发起 Rust 请求
        if (settled) {
          unsubscribe()
          return
        }
        unlisten = unsubscribe
        try {
          await route.transport.start({
            id,
            url,
            method,
            headers,
            body,
            authSecret: route.auth?.secret,
            authStyle: route.auth?.style,
            idleTimeoutSec: route.idleTimeoutSec ?? 180,
          })
        } catch (err) {
          failBeforeOpen(errorMessageOf(err))
        }
      })
      .catch((err: unknown) => failBeforeOpen(errorMessageOf(err)))
  })
}

/** 仅供开发期单测：重置全局 fetch 安装状态 */
export function __resetFetchBridgeForTests(): void {
  if (originalFetch) {
    globalThis.fetch = originalFetch
    originalFetch = null
  }
  installed = false
  routes.length = 0
  requestSeq = 0
}
