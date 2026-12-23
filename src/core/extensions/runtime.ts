/**
 * 扩展运行时（E1）：前端 Worker 沙箱管理器
 *
 * 设计见 docs/04 §3.1：
 *   - 扩展入口脚本以 `blob:` URL 起独立 Web Worker，宿主不提供 Node/Electron 集成；
 *   - Worker 里禁掉 fetch / XMLHttpRequest / WebSocket / importScripts / Worker 等网络与嵌套能力，
 *     只留一个宿主注入的 `bridge` 对象；
 *   - bridge 只接受 JSON 可序列化数据（无函数 / 回调 / 对象引用），参数与结果都限大小；
 *   - 宿主侧每次调用都有超时（自动能力 30 秒，可能弹审批的能力 90 秒）与 30 秒启动就绪超时；
 *   - Worker 崩溃 / 启动失败 / 超时都会 terminate 并回报 Rust；连续崩溃由 Rust 自动禁用扩展。
 *
 * 真正的权限裁决、审批与能力执行都在 Rust（`permissions.rs`），这里只做消息搬运与生命周期管理。
 */

import {
  describeError,
  extensionBridgeCall,
  extensionCrashReport,
  extensionLog,
  extensionRuntimeState,
  type ExtensionCrashOutcome,
  type ExtensionRuntimeExtension,
  type ExtensionRuntimeState,
} from '@/core/api'

/** 自动能力调用超时（毫秒） */
export const BRIDGE_TIMEOUT_MS = 30_000
/** 可能弹审批的能力：要等用户最多 60 秒 + 执行，超时放宽到 90 秒 */
export const CONFIRM_TIMEOUT_MS = 90_000
/** Worker 启动就绪超时 */
export const BOOT_TIMEOUT_MS = 30_000
/** 崩溃后的重启延迟 */
export const RESTART_DELAY_MS = 1_200
/** bridge 参数 / 结果 / 单条消息的 JSON 字节上限 */
export const MAX_PARAM_BYTES = 64 * 1024
export const MAX_RESULT_BYTES = 256 * 1024
export const MAX_MESSAGE_BYTES = 320 * 1024

/** 需要用户确认（中/高风险）的方法：调用超时按 90 秒算 */
const CONFIRM_METHODS = new Set([
  'pet.setSkin',
  'pet.playAction',
  'pet.setExpression',
  'pet.say',
  'pet.speak',
  'config.set',
  'storage.set',
  'http.fetch',
  'shell.exec',
  'clipboard.read',
  'clipboard.write',
])

/** 宿主内置能力（由 Rust 裁决）；其它 `a:b` 形式的 method 走扩展间命令注册表 */
const HOST_METHODS = new Set([
  'pet.info',
  'pet.setSkin',
  'pet.playAction',
  'pet.setExpression',
  'pet.say',
  'pet.speak',
  'config.get',
  'config.set',
  'storage.get',
  'storage.set',
  'http.fetch',
  'shell.exec',
  'clipboard.read',
  'clipboard.write',
])

/** 扩展命令名格式（与 Rust `runtime.commands` 校验保持一致：`weather:get`） */
const COMMAND_NAME_RE = /^[a-z0-9][a-z0-9-]{0,31}:[a-z0-9][a-z0-9-]{0,31}$/
/** 扩展间命令调用超时（毫秒） */
export const COMMAND_TIMEOUT_MS = 15_000

export interface RuntimeDeps {
  runtimeState: () => Promise<ExtensionRuntimeState>
  bridgeCall: (id: string, method: string, params: unknown) => Promise<unknown>
  log: (id: string, level: string, message: string) => Promise<unknown>
  crashReport: (id: string, detail: string) => Promise<ExtensionCrashOutcome>
}

export const defaultRuntimeDeps: RuntimeDeps = {
  runtimeState: extensionRuntimeState,
  bridgeCall: extensionBridgeCall,
  log: (id, level, message) => extensionLog(id, level, message),
  crashReport: extensionCrashReport,
}

/** 最小 Worker 接口：浏览器真实 Worker 与测试替身都满足 */
export interface WorkerLike {
  postMessage(message: unknown): void
  terminate(): void
  addEventListener(type: string, listener: (event: unknown) => void): void
}

export interface WorkerHandle {
  worker: WorkerLike
  dispose?: () => void
}

export interface RuntimeOptions {
  deps?: RuntimeDeps
  timeoutMs?: number
  confirmTimeoutMs?: number
  bootTimeoutMs?: number
  restartDelayMs?: number
  createWorker?: (script: string) => WorkerHandle
  /** 脚本型小工具调用 `bridge.render(view)` 时回调（仅宿主小工具窗口使用） */
  onRender?: (id: string, view: unknown) => void
  /** 脚本型小工具的贡献 id（`bridge.widget.emit` 使用） */
  widgetId?: string | null
}

function browserCreateWorker(script: string): WorkerHandle {
  const url = URL.createObjectURL(new Blob([script], { type: 'text/javascript' }))
  const worker = new Worker(url)
  return {
    worker,
    dispose: () => URL.revokeObjectURL(url),
  }
}

/**
 * 校验值是否只含 JSON 可序列化内容（不带函数、Map/Set、TypedArray、循环引用、非有限数）
 *
 * 注意主线程与 Worker 之间是结构化克隆，Map / Date / ArrayBuffer 能穿过来，
 * 但契约要求只收 JSON，所以这里递归检查普通对象 / 数组 / 原始值。
 */
export function isJsonSafe(value: unknown, depth = 0, budget = { left: 4096 }): boolean {
  if (depth > 8) return false
  if (budget.left <= 0) return false
  budget.left -= 1
  if (value === null || typeof value === 'boolean' || typeof value === 'string') return true
  if (typeof value === 'number') return Number.isFinite(value)
  if (Array.isArray(value)) {
    if (value.length > 256) return false
    if (value.length > budget.left) return false
    for (const item of value) {
      if (!isJsonSafe(item, depth + 1, budget)) return false
    }
    return true
  }
  if (typeof value === 'object') {
    const proto = Object.getPrototypeOf(value)
    if (proto !== Object.prototype && proto !== null) return false
    const entries = Object.entries(value as Record<string, unknown>)
    if (entries.length > 128) return false
    if (entries.length > budget.left) return false
    for (const [key, item] of entries) {
      if (key.length > 64) return false
      if (!isJsonSafe(item, depth + 1, budget)) return false
    }
    return true
  }
  return false
}

function jsonByteLength(value: unknown): number {
  try {
    const text = JSON.stringify(value)
    return typeof text === 'string' ? text.length : -1
  } catch {
    return -1
  }
}

/** 生成沙箱 Worker 脚本：先封死危险全局，再注入 bridge，最后执行扩展入口 */
export function buildWorkerScript(
  code: string,
  commands: string[] = [],
  widgetId: string | null = null,
): string {
  const body = JSON.stringify(`"use strict";\n${code}`)
  const declaredCommands = JSON.stringify(commands ?? [])
  const declaredWidgetId = JSON.stringify(widgetId ?? '')
  return `(function () {
  "use strict";
  var DECLARED_COMMANDS = ${declaredCommands};
  var WIDGET_ID = ${declaredWidgetId};
  var hostPost = self.postMessage.bind(self);
  var hostAddListener = self.addEventListener.bind(self);
  var hostSetTimeout = self.setTimeout.bind(self);
  var hostClearTimeout = self.clearTimeout.bind(self);
  var BLOCKED = ["fetch", "XMLHttpRequest", "WebSocket", "EventSource", "importScripts", "Worker", "SharedWorker", "indexedDB", "caches", "BroadcastChannel", "WebTransport", "RTCPeerConnection", "close", "postMessage"];
  function deny(name) {
    return function () { throw new Error("沙箱禁止访问 " + name); };
  }
  for (var i = 0; i < BLOCKED.length; i++) {
    var name = BLOCKED[i];
    var cur = self;
    while (cur) {
      var desc = Object.getOwnPropertyDescriptor(cur, name);
      if (desc) {
        try {
          Object.defineProperty(cur, name, { value: deny(name), configurable: false, writable: false });
        } catch (e) {}
        break;
      }
      cur = Object.getPrototypeOf(cur);
    }
    try {
      Object.defineProperty(self, name, { value: deny(name), configurable: false, writable: false });
    } catch (e) {}
  }
  try {
    Object.defineProperty(self, "navigator", { value: Object.freeze({}), configurable: false, writable: false });
  } catch (e) {}
  var seq = 0;
  var pending = new Map();
  var listeners = new Map();
  var commandHandlers = new Map();
  var widgetStateHandler = null;
  var widgetDescribeHandler = null;
  var widgetActionHandlers = new Map();
  var widgetWildcardHandler = null;
  function send(msg) {
    try { hostPost(msg); } catch (e) {}
  }
  function toJsonSafe(value, maxBytes) {
    if (value === undefined) return null;
    var text;
    try { text = JSON.stringify(value); } catch (e) {
      throw new Error("bridge 参数必须可 JSON 序列化（不能含函数、循环引用或 BigInt）");
    }
    if (text === undefined) throw new Error("bridge 参数必须可 JSON 序列化");
    if (text.length > maxBytes) throw new Error("bridge 参数超过 " + Math.round(maxBytes / 1024) + " KB 上限");
    return JSON.parse(text);
  }
  function onMessage(ev) {
    var msg = ev && ev.data;
    if (!msg || msg.__dpet !== 1) return;
    if (msg.kind === "result") {
      var entry = pending.get(msg.id);
      if (!entry) return;
      pending.delete(msg.id);
      hostClearTimeout(entry.timer);
      if (msg.ok) entry.resolve(msg.value);
      else entry.reject(new Error(String(msg.error || "调用失败")));
    } else if (msg.kind === "command") {
      var handler = commandHandlers.get(msg.command);
      if (!handler) {
        send({ __dpet: 1, kind: "command-result", id: msg.id, ok: false, error: "未注册命令 " + msg.command });
        return;
      }
      var resultId = msg.id;
      Promise.resolve()
        .then(function () { return handler(msg.params); })
        .then(function (value) {
          var safe;
          try { safe = toJsonSafe(value === undefined ? null : value, ${MAX_RESULT_BYTES}); }
          catch (e) {
            send({ __dpet: 1, kind: "command-result", id: resultId, ok: false, error: String(e && e.message || e) });
            return;
          }
          send({ __dpet: 1, kind: "command-result", id: resultId, ok: true, value: safe });
        }, function (err) {
          send({ __dpet: 1, kind: "command-result", id: resultId, ok: false, error: String(err && err.message || err) });
        });
    } else if (msg.kind === "widget-request") {
      var wreqId = msg.id;
      (function (requestId, op, action, params) {
        function replyWidget(ok, value, error) {
          if (ok) {
            var safeOut;
            try { safeOut = toJsonSafe(value === undefined ? null : value, ${MAX_RESULT_BYTES}); }
            catch (e) { send({ __dpet: 1, kind: "widget-response", id: requestId, ok: false, value: null, error: String(e && e.message || e) }); return; }
            send({ __dpet: 1, kind: "widget-response", id: requestId, ok: true, value: safeOut });
          } else {
            send({ __dpet: 1, kind: "widget-response", id: requestId, ok: false, value: null, error: String(error || "脚本执行失败") });
          }
        }
        try {
          var ctx = params && typeof params === "object" ? params : {};
          var pendingResult;
          if (op === "state") {
            if (typeof widgetStateHandler !== "function") throw new Error("脚本未注册 bridge.widget.state 处理器");
            pendingResult = Promise.resolve().then(function () { return widgetStateHandler(ctx); });
          } else if (op === "describe") {
            if (typeof widgetDescribeHandler !== "function") throw new Error("脚本未注册 bridge.widget.describe 处理器");
            pendingResult = Promise.resolve().then(function () { return widgetDescribeHandler(); });
          } else if (op === "action") {
            var handler = widgetActionHandlers.get(action) || widgetWildcardHandler;
            if (typeof handler !== "function") throw new Error("脚本未处理动作 " + action);
            var callArgs = ctx.args && typeof ctx.args === "object" ? ctx.args : {};
            pendingResult = Promise.resolve().then(function () { return handler(callArgs, ctx, action); });
          } else {
            throw new Error("未知的 widget RPC 操作 " + op);
          }
          Promise.resolve(pendingResult).then(function (value) { replyWidget(true, value, null); },
            function (err) { replyWidget(false, null, String(err && err.message || err)); });
        } catch (err) {
          replyWidget(false, null, String(err && err.message || err));
        }
      })(wreqId, msg.op, msg.action, msg.params);
    } else if (msg.kind === "event" && typeof msg.event === "string") {
      var set = listeners.get(msg.event);
      if (set) {
        var handlers = Array.from(set);
        for (var j = 0; j < handlers.length; j++) {
          try { handlers[j](msg.payload); } catch (err) {
            send({ __dpet: 1, kind: "error", message: "事件处理器异常: " + String(err && err.message || err) });
          }
        }
      }
    }
  }
  hostAddListener("message", onMessage);
  self.addEventListener("unhandledrejection", function (ev) {
    var reason = ev && ev.reason;
    send({ __dpet: 1, kind: "error", message: "未处理的 Promise 异常: " + String(reason && reason.message || reason) });
  });
  var widgetApi = {
    describe: function (handler) {
      if (typeof handler !== "function") throw new Error("bridge.widget.describe 的 handler 必须是函数");
      widgetDescribeHandler = handler;
      return function () { if (widgetDescribeHandler === handler) widgetDescribeHandler = null; };
    },
    state: function (handler) {
      if (typeof handler !== "function") throw new Error("bridge.widget.state 的 handler 必须是函数");
      widgetStateHandler = handler;
      return function () { if (widgetStateHandler === handler) widgetStateHandler = null; };
    },
    action: function (nameOrHandler, maybeHandler) {
      if (typeof nameOrHandler === "function") {
        widgetWildcardHandler = nameOrHandler;
        return function () { if (widgetWildcardHandler === nameOrHandler) widgetWildcardHandler = null; };
      }
      if (typeof nameOrHandler !== "string" || !nameOrHandler || nameOrHandler.length > 32) {
        throw new Error("bridge.widget.action 的动作名不合法");
      }
      if (typeof maybeHandler !== "function") throw new Error("bridge.widget.action 的 handler 必须是函数");
      if (widgetActionHandlers.has(nameOrHandler)) throw new Error("动作 " + nameOrHandler + " 已注册");
      widgetActionHandlers.set(nameOrHandler, maybeHandler);
      return function () { if (widgetActionHandlers.get(nameOrHandler) === maybeHandler) widgetActionHandlers.delete(nameOrHandler); };
    },
    emit: function (event, payload) {
      if (typeof event !== "string" || !event || event.length > 64) {
        return Promise.reject(new Error("bridge.widget.emit 的 event 不合法"));
      }
      if (!WIDGET_ID) {
        return Promise.reject(new Error("只有脚本小工具可以调用 bridge.widget.emit"));
      }
      return bridge.call("widget.emit", { widgetId: WIDGET_ID, event: event, payload: payload === undefined ? null : payload });
    },
    call: function (targetWidget, action, args) {
      if (typeof targetWidget !== "string" || !targetWidget || targetWidget.length > 80) {
        return Promise.reject(new Error("bridge.widget.call 的 widget 不合法"));
      }
      if (typeof action !== "string" || !action || action.length > 40) {
        return Promise.reject(new Error("bridge.widget.call 的 action 不合法"));
      }
      return bridge.call("widget.call", { widget: targetWidget, action: action, args: args === undefined ? null : args });
    }
  };
  Object.freeze(widgetApi);
  var bridge = {
    call: function (method, params) {
      if (typeof method !== "string" || !method || method.length > 64) {
        return Promise.reject(new Error("bridge.call 的 method 必须是非空字符串（最多 64 字符）"));
      }
      var safe;
      try { safe = toJsonSafe(params === undefined ? null : params, ${MAX_PARAM_BYTES}); }
      catch (e) { return Promise.reject(e); }
      return new Promise(function (resolve, reject) {
        var id = ++seq;
        var timer = hostSetTimeout(function () {
          if (!pending.has(id)) return;
          pending.delete(id);
          reject(new Error("bridge 调用超时"));
        }, ${CONFIRM_TIMEOUT_MS + 5_000});
        pending.set(id, { resolve: resolve, reject: reject, timer: timer });
        send({ __dpet: 1, kind: "call", id: id, method: method, params: safe });
      });
    },
    on: function (event, handler) {
      if (typeof event !== "string" || !event || event.length > 64) {
        throw new Error("bridge.on 的 event 不合法");
      }
      if (typeof handler !== "function") throw new Error("bridge.on 的 handler 必须是函数");
      var set = listeners.get(event);
      if (!set) { set = new Set(); listeners.set(event, set); }
      set.add(handler);
      return function () { set.delete(handler); };
    },
    render: function (view) {
      var safe;
      try { safe = toJsonSafe(view === undefined ? null : view, ${MAX_RESULT_BYTES}); }
      catch (e) { throw new Error(String(e && e.message || e)); }
      send({ __dpet: 1, kind: "render", view: safe });
    },
    handle: function (command, handler) {
      if (typeof command !== "string" || !command || command.length > 64) {
        throw new Error("bridge.handle 的 command 必须是非空字符串（最多 64 字符）");
      }
      if (DECLARED_COMMANDS.indexOf(command) < 0) {
        throw new Error("命令 " + command + " 未在 runtime.commands 中声明");
      }
      if (typeof handler !== "function") throw new Error("bridge.handle 的 handler 必须是函数");
      if (commandHandlers.has(command)) throw new Error("命令 " + command + " 已注册");
      commandHandlers.set(command, handler);
      return function () { commandHandlers.delete(command); };
    },
    log: function (level, message) {
      var lv = typeof level === "string" && level ? level.slice(0, 16) : "info";
      var text = String(message === undefined ? "" : message).slice(0, 400);
      send({ __dpet: 1, kind: "log", level: lv, message: text });
    },
    widget: widgetApi
  };
  Object.freeze(bridge);
  try {
    Object.defineProperty(self, "bridge", { value: bridge, configurable: false, writable: false });
  } catch (e) {}
  try {
    (new Function("bridge", ${body}))(bridge);
  } catch (err) {
    send({ __dpet: 1, kind: "boot-error", message: String(err && err.message || err) });
    return;
  }
  send({ __dpet: 1, kind: "ready" });
})();`
}

interface PendingCall {
  timer: number
}

interface ActiveExtension {
  info: ExtensionRuntimeExtension
  signature: string
  workerGen: number
  handle: WorkerHandle | null
  dead: boolean
  bootTimer: number | null
  pending: Map<string, PendingCall>
  restarts: number
}

/** 扩展间命令调用（调用方等待提供方 Worker 返回） */
interface CommandCall {
  provider: ActiveExtension
  caller: ActiveExtension
  callerKey: string
  callerId: unknown
  timer: number
}

function signatureOf(info: ExtensionRuntimeExtension): string {
  return JSON.stringify([
    info.id,
    info.version,
    info.entry,
    info.code.length,
    info.code,
    info.permissions.join(','),
    info.allowedHosts.join(','),
    info.commands.join(','),
  ])
}

/**
 * 扩展 Worker 管理器（每个扩展一个 Worker）
 *
 * `applyState` 按后端返回的运行列表做增量 diff：新增启动、移除/变更重启、全部禁用时全停。
 */
export class ExtensionRuntimeManager {
  private readonly deps: RuntimeDeps
  private readonly timeoutMs: number
  private readonly confirmTimeoutMs: number
  private readonly bootTimeoutMs: number
  private readonly restartDelayMs: number
  private readonly createWorker: (script: string) => WorkerHandle
  private readonly onRender?: (id: string, view: unknown) => void
  private readonly widgetId: string | null
  private readonly active = new Map<string, ActiveExtension>()
  /** 宿主发起的 widget RPC 挂起表：requestId → 等待中的 Promise */
  private readonly widgetPending = new Map<
    string,
    {
      instance: ActiveExtension
      resolve: (value: unknown) => void
      reject: (err: Error) => void
      timer: number
    }
  >()
  private widgetSeq = 0
  /** 扩展间命令挂起表：requestId → 调用上下文 */
  private readonly commandCalls = new Map<string, CommandCall>()
  private commandSeq = 0
  private workerSeq = 0
  private reloadSeq = 0
  private disposed = false

  constructor(options: RuntimeOptions = {}) {
    this.deps = options.deps ?? defaultRuntimeDeps
    this.timeoutMs = options.timeoutMs ?? BRIDGE_TIMEOUT_MS
    this.confirmTimeoutMs = options.confirmTimeoutMs ?? CONFIRM_TIMEOUT_MS
    this.bootTimeoutMs = options.bootTimeoutMs ?? BOOT_TIMEOUT_MS
    this.restartDelayMs = options.restartDelayMs ?? RESTART_DELAY_MS
    this.createWorker = options.createWorker ?? browserCreateWorker
    this.onRender = options.onRender
    this.widgetId = options.widgetId ?? null
  }

  /**
   * 宿主调用脚本小工具的 `bridge.widget.state/action/describe` 处理器（P1）
   *
   * 由脚本小工具窗口在收到 Rust `widget:rpc` 事件后调用，结果回传给 Rust（`widget_rpc_reply`）。
   */
  callWidget(
    id: string,
    op: 'state' | 'action' | 'describe',
    params: unknown = {},
  ): Promise<unknown> {
    const instance = this.active.get(id)
    if (!instance || instance.dead || !instance.handle) {
      return Promise.reject(new Error('脚本小工具当前没有运行'))
    }
    if (!isJsonSafe(params) || jsonByteLength(params) > MAX_PARAM_BYTES) {
      return Promise.reject(new Error('小工具 RPC 参数不合法或过大'))
    }
    const requestId = `w-${++this.widgetSeq}`
    const payload =
      op === 'action' && params && typeof params === 'object' && !Array.isArray(params)
        ? {
            ...(params as Record<string, unknown>),
            action: (params as Record<string, unknown>).action ?? '',
          }
        : params
    return new Promise((resolve, reject) => {
      const timer = window.setTimeout(() => {
        const entry = this.widgetPending.get(requestId)
        if (!entry) return
        this.widgetPending.delete(requestId)
        reject(new Error('脚本小工具响应超时'))
      }, this.timeoutMs)
      this.widgetPending.set(requestId, { instance, resolve, reject, timer })
      this.sendToWorker(instance, {
        __dpet: 1,
        kind: 'widget-request',
        id: requestId,
        op,
        action:
          payload &&
          typeof payload === 'object' &&
          typeof (payload as Record<string, unknown>).action === 'string'
            ? (payload as Record<string, unknown>).action
            : '',
        params: payload,
      })
    })
  }

  /** 向全部运行中的扩展 Worker 广播事件（宠物点击 / 悬停 / 空闲等） */
  broadcast(event: string, payload: unknown = null): void {
    if (!isJsonSafe(payload) || jsonByteLength(payload) > MAX_PARAM_BYTES) return
    for (const instance of this.active.values()) {
      if (instance.dead || !instance.handle) continue
      this.sendToWorker(instance, { __dpet: 1, kind: 'event', event, payload })
    }
  }

  /** 向指定扩展 Worker 推送事件（脚本型小工具的点击等宿主事件） */
  emit(id: string, event: string, payload: unknown = null): boolean {
    const instance = this.active.get(id)
    if (!instance || instance.dead || !instance.handle) return false
    if (!isJsonSafe(payload) || jsonByteLength(payload) > MAX_PARAM_BYTES) return false
    this.sendToWorker(instance, { __dpet: 1, kind: 'event', event, payload })
    return true
  }

  /** 当前正在运行的扩展 id（测试 / 调试用） */
  activeIds(): string[] {
    return [...this.active.keys()]
  }

  /** 从 Rust 拉取最新运行时状态并应用 */
  async reload(): Promise<void> {
    if (this.disposed) return
    const seq = ++this.reloadSeq
    try {
      const state = await this.deps.runtimeState()
      if (this.disposed || seq !== this.reloadSeq) return
      this.applyState(state)
    } catch (err) {
      console.warn('[ext-runtime] 读取扩展运行时状态失败：', describeError(err))
    }
  }

  /** 应用一份运行时状态（增量 diff） */
  applyState(state: ExtensionRuntimeState): void {
    if (this.disposed) return
    const desired = new Map<string, ExtensionRuntimeExtension>()
    if (!state.allDisabled) {
      for (const ext of state.extensions) desired.set(ext.id, ext)
    }

    for (const [id, instance] of [...this.active.entries()]) {
      const next = desired.get(id)
      const nextSig = next ? signatureOf(next) : ''
      if (!next || nextSig !== instance.signature) {
        this.stopInstance(id)
      }
    }
    for (const ext of desired.values()) {
      if (!this.active.has(ext.id)) this.startInstance(ext)
    }
  }

  /** 停止并清理全部扩展 */
  stopAll(): void {
    for (const id of [...this.active.keys()]) this.stopInstance(id)
  }

  /** 销毁管理器（宿主窗口卸载时调用） */
  dispose(): void {
    this.disposed = true
    this.stopAll()
  }

  private startInstance(info: ExtensionRuntimeExtension): void {
    const instance: ActiveExtension = {
      info,
      signature: signatureOf(info),
      workerGen: 0,
      handle: null,
      dead: true,
      bootTimer: null,
      pending: new Map(),
      restarts: 0,
    }
    this.active.set(info.id, instance)
    this.spawn(instance)
  }

  private stopInstance(id: string): void {
    const instance = this.active.get(id)
    if (!instance) return
    this.active.delete(id)
    instance.dead = true
    this.clearTimers(instance)
    this.failCommandCalls(instance, `扩展「${instance.info.name}」已停止`)
    this.disposeHandle(instance)
  }

  /** 清理与某个扩展相关的挂起命令调用（作为调用方或提供方） */
  private failCommandCalls(instance: ActiveExtension, reason: string): void {
    for (const [requestId, call] of [...this.commandCalls.entries()]) {
      if (call.caller !== instance && call.provider !== instance) continue
      this.commandCalls.delete(requestId)
      window.clearTimeout(call.timer)
      if (call.caller === instance) {
        call.caller.pending.delete(call.callerKey)
      } else {
        this.failPendingCommandCall(call, reason)
      }
    }
  }

  private failPendingCommandCall(call: CommandCall, reason: string): void {
    if (!call.caller.dead && call.caller.pending.delete(call.callerKey)) {
      this.sendResult(call.caller, call.callerId, false, null, reason)
    }
  }

  /** 找一个声明了该命令的已运行扩展（多个提供者时后者覆盖前者） */
  private findCommandProvider(command: string): ActiveExtension | null {
    let found: ActiveExtension | null = null
    for (const instance of this.active.values()) {
      if (instance.dead || !instance.handle) continue
      if (instance.info.commands.includes(command)) found = instance
    }
    return found
  }

  private clearTimers(instance: ActiveExtension): void {
    if (instance.bootTimer !== null) {
      window.clearTimeout(instance.bootTimer)
      instance.bootTimer = null
    }
    for (const call of instance.pending.values()) window.clearTimeout(call.timer)
    instance.pending.clear()
    for (const [key, entry] of [...this.widgetPending.entries()]) {
      if (entry.instance !== instance) continue
      this.widgetPending.delete(key)
      window.clearTimeout(entry.timer)
      entry.reject(new Error('扩展已停止'))
    }
  }

  private disposeHandle(instance: ActiveExtension): void {
    const handle = instance.handle
    instance.handle = null
    if (!handle) return
    try {
      handle.worker.terminate()
    } catch {
      // 已终止的 worker terminate 可能抛错，忽略
    }
    try {
      handle.dispose?.()
    } catch {
      // 忽略 revokeObjectURL 失败
    }
  }

  private spawn(instance: ActiveExtension): void {
    if (this.disposed || this.active.get(instance.info.id) !== instance) return
    const generation = ++this.workerSeq
    instance.workerGen = generation
    instance.dead = false
    let handle: WorkerHandle
    try {
      handle = this.createWorker(
        buildWorkerScript(instance.info.code, instance.info.commands, this.widgetId),
      )
    } catch (err) {
      this.handleCrash(instance, `创建 Worker 失败：${describeError(err)}`)
      return
    }
    instance.handle = handle

    const isCurrent = (): boolean =>
      !this.disposed &&
      !instance.dead &&
      instance.workerGen === generation &&
      this.active.get(instance.info.id) === instance

    handle.worker.addEventListener('message', (event: unknown) => {
      if (!isCurrent()) return
      const data = (event as { data?: unknown } | null)?.data
      this.onWorkerMessage(instance, data)
    })
    handle.worker.addEventListener('error', (event: unknown) => {
      if (!isCurrent()) return
      const message =
        (event as { message?: unknown } | null)?.message ??
        (event as { error?: { message?: unknown } } | null)?.error?.message
      this.handleCrash(
        instance,
        `运行错误：${typeof message === 'string' && message ? message : '未知错误'}`,
      )
    })
    handle.worker.addEventListener('messageerror', () => {
      if (!isCurrent()) return
      this.handleCrash(instance, '消息无法反序列化')
    })

    instance.bootTimer = window.setTimeout(() => {
      if (!isCurrent()) return
      this.handleCrash(instance, `启动超时（${Math.round(this.bootTimeoutMs / 1000)} 秒）`)
    }, this.bootTimeoutMs)
  }

  private onWorkerMessage(instance: ActiveExtension, data: unknown): void {
    if (!data || typeof data !== 'object') return
    const msg = data as Record<string, unknown>
    if (msg.__dpet !== 1) return

    // 单条消息整体上限（防止恶意 / 失控扩展撑爆宿主内存）
    const size = jsonByteLength(msg)
    if (size < 0 || size > MAX_MESSAGE_BYTES) {
      this.handleCrash(instance, '消息过大或无法序列化')
      return
    }

    switch (msg.kind) {
      case 'ready': {
        if (instance.bootTimer !== null) {
          window.clearTimeout(instance.bootTimer)
          instance.bootTimer = null
        }
        return
      }
      case 'boot-error': {
        const text = typeof msg.message === 'string' ? msg.message.slice(0, 300) : '未知错误'
        this.handleCrash(instance, `启动失败：${text}`)
        return
      }
      case 'error': {
        const text = typeof msg.message === 'string' ? msg.message.slice(0, 300) : '未知错误'
        this.handleCrash(instance, text)
        return
      }
      case 'log': {
        const level = typeof msg.level === 'string' ? msg.level.slice(0, 16) : 'info'
        const message = typeof msg.message === 'string' ? msg.message.slice(0, 400) : ''
        if (!message.trim()) return
        void Promise.resolve(this.deps.log(instance.info.id, level, message)).catch(() => {})
        return
      }
      case 'call': {
        this.onWorkerCall(instance, msg)
        return
      }
      case 'command-result': {
        this.onCommandResult(instance, msg)
        return
      }
      case 'widget-response': {
        const requestId = typeof msg.id === 'string' ? msg.id : ''
        const entry = requestId ? this.widgetPending.get(requestId) : undefined
        if (!entry || entry.instance !== instance) return
        this.widgetPending.delete(requestId)
        window.clearTimeout(entry.timer)
        if (msg.ok === true) {
          const value = msg.value ?? null
          if (!isJsonSafe(value) || jsonByteLength(value) > MAX_RESULT_BYTES) {
            entry.reject(new Error('脚本小工具返回了无法序列化或过大的结果'))
            return
          }
          entry.resolve(value)
        } else {
          const error =
            typeof msg.error === 'string' && msg.error.trim()
              ? msg.error.slice(0, 300)
              : '脚本小工具执行失败'
          entry.reject(new Error(error))
        }
        return
      }
      case 'render': {
        if (!this.onRender) return
        if (!isJsonSafe(msg.view) || jsonByteLength(msg.view) > MAX_RESULT_BYTES) return
        this.onRender(instance.info.id, msg.view)
        return
      }
      default:
        return
    }
  }

  private sendToWorker(instance: ActiveExtension, payload: unknown): void {
    try {
      instance.handle?.worker.postMessage(payload)
    } catch {
      // Worker 已终止 / postMessage 失败：忽略，崩溃事件会另行处理
    }
  }

  private sendResult(
    instance: ActiveExtension,
    id: unknown,
    ok: boolean,
    value: unknown,
    error?: string,
  ): void {
    if (typeof id !== 'number' && typeof id !== 'string') return
    this.sendToWorker(
      instance,
      ok
        ? { __dpet: 1, kind: 'result', id, ok: true, value }
        : { __dpet: 1, kind: 'result', id, ok: false, error },
    )
  }

  private onWorkerCall(instance: ActiveExtension, msg: Record<string, unknown>): void {
    const id = msg.id
    const method = msg.method
    const params = msg.params ?? null
    if (
      (typeof id !== 'number' && typeof id !== 'string') ||
      (typeof id === 'string' && id.length > 64)
    ) {
      return
    }
    if (typeof method !== 'string' || !method || method.length > 64) {
      this.sendResult(instance, id, false, null, 'method 必须是非空字符串（最多 64 字符）')
      return
    }
    if (!isJsonSafe(params)) {
      this.sendResult(instance, id, false, null, 'bridge 参数必须是 JSON 可序列化数据')
      return
    }
    const paramBytes = jsonByteLength(params)
    if (paramBytes < 0 || paramBytes > MAX_PARAM_BYTES) {
      this.sendResult(
        instance,
        id,
        false,
        null,
        `bridge 参数超过 ${Math.round(MAX_PARAM_BYTES / 1024)} KB 上限`,
      )
      return
    }

    const key = String(id)
    if (instance.pending.has(key)) {
      this.sendResult(instance, id, false, null, '重复的调用 id')
      return
    }

    const timeoutMs = CONFIRM_METHODS.has(method) ? this.confirmTimeoutMs : this.timeoutMs
    const timer = window.setTimeout(() => {
      if (instance.dead || !instance.pending.has(key)) return
      instance.pending.delete(key)
      this.handleCrash(
        instance,
        `调用 ${method} 超过 ${Math.round(timeoutMs / 1000)} 秒未完成，已终止 Worker`,
      )
    }, timeoutMs)
    instance.pending.set(key, { timer })

    // 扩展间命令：非宿主能力且匹配 `a:b` 形式时，先从命令注册表找提供者
    if (!HOST_METHODS.has(method) && COMMAND_NAME_RE.test(method)) {
      const provider = this.findCommandProvider(method)
      if (!provider) {
        instance.pending.delete(key)
        window.clearTimeout(timer)
        this.sendResult(
          instance,
          id,
          false,
          null,
          `没有扩展提供命令「${method}」（提供者未启用或未安装）`,
        )
        return
      }
      window.clearTimeout(timer)
      this.invokeCommand(instance, provider, key, id, method, params)
      return
    }

    const extId = instance.info.id
    void Promise.resolve(this.deps.bridgeCall(extId, method, params)).then(
      (value) => {
        if (!instance.pending.has(key)) return
        instance.pending.delete(key)
        window.clearTimeout(timer)
        if (instance.dead || this.active.get(extId) !== instance) return
        const safe = value ?? null
        if (!isJsonSafe(safe) || jsonByteLength(safe) > MAX_RESULT_BYTES) {
          this.sendResult(instance, id, false, null, '宿主返回了无法序列化或过大的结果')
          return
        }
        this.sendResult(instance, id, true, safe)
      },
      (err: unknown) => {
        if (!instance.pending.has(key)) return
        instance.pending.delete(key)
        window.clearTimeout(timer)
        if (instance.dead || this.active.get(extId) !== instance) return
        this.sendResult(instance, id, false, null, describeError(err))
      },
    )
  }

  /** 把调用方的命令请求转发给提供方 Worker，并挂起等待结果 */
  private invokeCommand(
    caller: ActiveExtension,
    provider: ActiveExtension,
    callerKey: string,
    callerId: unknown,
    command: string,
    params: unknown,
  ): void {
    const requestId = `cmd-${++this.commandSeq}`
    const timer = window.setTimeout(() => {
      const call = this.commandCalls.get(requestId)
      if (!call) return
      this.commandCalls.delete(requestId)
      this.failPendingCommandCall(call, `命令「${command}」调用超时`)
    }, COMMAND_TIMEOUT_MS)
    this.commandCalls.set(requestId, {
      provider,
      caller,
      callerKey,
      callerId,
      timer,
    })
    this.sendToWorker(provider, {
      __dpet: 1,
      kind: 'command',
      id: requestId,
      command,
      params,
    })
  }

  /** 提供方 Worker 返回命令结果：校验后回给调用方 */
  private onCommandResult(provider: ActiveExtension, msg: Record<string, unknown>): void {
    const requestId = typeof msg.id === 'string' ? msg.id : ''
    const call = requestId ? this.commandCalls.get(requestId) : undefined
    if (!call) return
    // 结果只能由被选中的提供方返回，防止其它扩展伪造 requestId 抢答
    if (call.provider !== provider) return
    this.commandCalls.delete(requestId)
    window.clearTimeout(call.timer)
    if (call.caller.dead || call.provider.dead) return
    if (!call.caller.pending.delete(call.callerKey)) return
    if (msg.ok !== true) {
      const error =
        typeof msg.error === 'string' && msg.error.trim() ? msg.error.slice(0, 300) : '命令执行失败'
      this.sendResult(call.caller, call.callerId, false, null, error)
      return
    }
    const value = msg.value ?? null
    if (!isJsonSafe(value) || jsonByteLength(value) > MAX_RESULT_BYTES) {
      this.sendResult(call.caller, call.callerId, false, null, '命令返回了无法序列化或过大的结果')
      return
    }
    this.sendResult(call.caller, call.callerId, true, value)
  }

  private handleCrash(instance: ActiveExtension, detail: string): void {
    if (this.disposed || instance.dead) return
    instance.dead = true
    const id = instance.info.id
    this.clearTimers(instance)
    this.failCommandCalls(instance, `提供命令的扩展「${instance.info.name}」异常：${detail}`)
    this.disposeHandle(instance)
    console.warn(`[ext-runtime] 扩展 ${id} 异常：${detail}`)

    void Promise.resolve(this.deps.crashReport(id, detail)).then(
      (outcome) => {
        if (this.active.get(id) !== instance) return
        if (outcome.disabled) {
          // Rust 已自动禁用该扩展（并发 extension:changed 会刷新列表）
          this.active.delete(id)
          console.warn(`[ext-runtime] 扩展 ${id} 连续崩溃，已自动禁用`)
          return
        }
        this.scheduleRestart(instance)
      },
      (err: unknown) => {
        console.warn('[ext-runtime] 崩溃回报失败：', describeError(err))
        if (this.active.get(id) !== instance) return
        instance.restarts += 1
        // 后端不可达时本地兜底：连续 3 次后不再重启，避免无限崩溃循环
        if (instance.restarts >= 3) {
          this.active.delete(id)
          return
        }
        this.scheduleRestart(instance)
      },
    )
  }

  private scheduleRestart(instance: ActiveExtension): void {
    const id = instance.info.id
    window.setTimeout(() => {
      if (this.disposed || this.active.get(id) !== instance) return
      this.spawn(instance)
    }, this.restartDelayMs)
  }
}
