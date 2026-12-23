import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'

import {
  describeError,
  getConfig,
  widgetFit,
  widgetGet,
  widgetKinds,
  widgetMenu,
  widgetRemove,
  widgetSetFlags,
  type AppConfig,
  type WidgetCapability,
  type WidgetInstance,
} from '@/core/api'
import { resolveWidgetId } from '@/core/windows/role'
import { ClockBody, type ClockConfig } from '@/widgets/builtin/ClockBody'
import { DockBody, clampDockCols } from '@/widgets/builtin/DockBody'
import { DiskBody } from '@/widgets/builtin/DiskBody'
import { PomodoroBody, type PomodoroConfig } from '@/widgets/builtin/PomodoroBody'
import { SysBody } from '@/widgets/builtin/SysBody'
import { TodoBody, type TodoConfig } from '@/widgets/builtin/TodoBody'
import { WeatherBody, type WeatherConfig } from '@/widgets/builtin/WeatherBody'
import { ExtensionBody } from '@/widgets/extension/ExtensionBody'
import { ScriptWidgetBody } from '@/widgets/extension/ScriptWidgetBody'
import { useInstanceConfig } from './instance-config'
import { WidgetFit, fitBaseContent } from './WidgetFit'
import './widget.css'

/** 定位闪烁的持续时长，必须与 widget.css 里 `widget-ping` 动画时长一致 */
const PING_MS = 720

/**
 * 小工具宿主
 *
 * 每个实例一个独立窗口，窗口 label 就是实例 id（`widget-clock-1`）。
 * 宿主只负责四件事：**读实例 → 渲染内容 → 量高度回报 → 关闭即移除**。
 * 内容组件（时钟 / 系统状态 / 坞）在 `src/widgets/builtin/*`，不关心窗口。
 *
 * **坞是例外**：它自己就是一张完整的胶囊卡片（自带圆角、底色、投影），
 * 再套一层 `.widget-card` 会变成「卡片套卡片」，所以 dock 走 `is-bare` 外壳，
 * 也不给宿主的 ×（56 宽塞不下，会盖住图标）—— 移除坞从库窗口的「−」走。
 *
 * 三条纪律：
 *   - **不加窗口级底色**：窗口是 transparent 的，四角靠 css 圆角，底色只能画在卡片上
 *   - **fixed 类不许量高度**：后端的 `widget_fit` 也只认 `content-height`，
 *     否则「量到 100% 窗口高 → 写回 → 再量」会自锁
 *   - **配置是实例级的**：`config` 存在实例上，不走全局配置（见 `instance-config.ts`）
 */
export function WidgetWindow() {
  const id = useMemo(() => resolveWidgetId(window.location.search), [])
  const [inst, setInst] = useState<WidgetInstance | null>(null)
  const [cap, setCap] = useState<WidgetCapability | null>(null)
  const [error, setError] = useState('')
  /** 外壳（`.widget-frame`）：content-height 类量它的高度回报给后端 */
  const frameRef = useRef<HTMLDivElement>(null)

  const {
    config,
    ready: configReady,
    patch: patchConfig,
    error: configError,
  } = useInstanceConfig(inst)

  /**
   * 两个实例级开关（存在 config 里，见 `widget_set_flags`）
   *
   * - **锁定**：位置与大小一起锁 —— 前端不挂 `data-tauri-drag-region`（拖不动），
   *   后端同时把原生窗口的 resizable 关掉（非坞）；坞的自绘拖宽把手也按它隐藏。
   * - **穿透**：窗口属性（`set_ignore_cursor_events`）由后端设，前端读它只为了
   *   把右键菜单禁掉 —— 反正点不到，留着反而是个永远不会响的入口。
   */
  const locked = config.locked === true
  const clickThrough = config.clickThrough === true

  /**
   * 右键菜单：**原生菜单**，不是 HTML 菜单
   *
   * 时钟窗口只有 220×96，一张 HTML 菜单放不下，会被窗口边缘裁掉一半。
   * `widgetMenu` 会一直阻塞到菜单关闭才 resolve（`popup_menu` 是模态的），
   * 所以这里不用再猜「用户点没点」—— 后端改完 config 会广播 `widget:changed`，
   * `useInstanceConfig` 收到后自动 refresh。
   */
  const openMenu = useCallback(
    (event: React.MouseEvent) => {
      event.preventDefault()
      void widgetMenu(id).catch((err) => setError(describeError(err)))
    },
    [id],
  )

  /** 锁定态下从卡片上的小锁解锁：比每次右键少两步 */
  const unlock = useCallback(() => {
    void widgetSetFlags(id, { locked: false }).catch((err) => setError(describeError(err)))
  }, [id])

  useEffect(() => {
    if (!id) {
      setError('窗口缺少实例 id')
      return
    }
    let alive = true
    Promise.all([widgetGet(id), widgetKinds()])
      .then(([found, kinds]) => {
        if (!alive) return
        if (!found) {
          setError('这个实例已经不存在了')
          return
        }
        setInst(found)
        setCap(kinds.find((k) => k.id === found.kind) ?? null)
      })
      .catch((err) => {
        if (alive) setError(describeError(err))
      })
    return () => {
      alive = false
    }
  }, [id])

  const kind = inst?.kind ?? ''
  /** 声明式扩展小工具按宿主内置种类渲染（`cap.baseKind`），其余按自身 kind */
  const renderKind = cap?.baseKind ?? kind
  /** `contrib:<扩展id>:<贡献id>` → 贡献 id（脚本型小工具取入口用） */
  const scriptWidgetId =
    cap?.extensionId && kind.startsWith(`contrib:${cap.extensionId}:`)
      ? kind.slice(`contrib:${cap.extensionId}:`.length)
      : ''
  const isDock = kind === 'dock'

  /**
   * 全局「小工具默认不透明度」（设置 → 小工具）
   *
   * 是**全局**值而不是实例 config：用户调这个是为了「一排小工具整体淡一点」，
   * 逐个实例去调太啰嗦。实例 config 里的同名字段留作将来的逐项覆盖。
   */
  const [globalOpacity, setGlobalOpacity] = useState(1)
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    const apply = (cfg: AppConfig) => {
      const value = cfg.widgetOpacity ?? 1
      setGlobalOpacity(Number.isFinite(value) ? Math.min(Math.max(value, 0.3), 1) : 1)
    }
    void getConfig()
      .then((cfg) => {
        if (alive) apply(cfg)
      })
      .catch(() => {})
    void listen<AppConfig>('config:changed', ({ payload }) => apply(payload)).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [])

  // content-height：量**外壳**高度回报给后端（后端夹进能力表范围并落库）
  //
  // 量外壳而不是卡片：卡片四周留了 8px 给投影（`.widget-frame` 的 padding），
  // 窗口高度必须等于「卡片 + 上下各 8px」。早先量的是卡片，窗口就少了 16px，
  // 卡片底部被窗口边缘切掉一截（实测系统状态卡片底边贴着窗口下沿、圆角没了）。
  // 坞除外 —— DockBody 自己量 `.dock` 的高度，且坞的外壳 padding 是 0。
  useEffect(() => {
    const el = frameRef.current
    if (!el || !inst || isDock || cap?.sizing.mode !== 'content-height') return

    const report = () => {
      const height = el.getBoundingClientRect().height
      if (height > 0) void widgetFit(inst.id, height)
    }
    report()
    const observer = new ResizeObserver(report)
    observer.observe(el)
    return () => observer.disconnect()
  }, [inst, cap, isDock])

  const close = useCallback(() => {
    // 关闭键直接移除：确认框会被置顶的小工具窗口挡住，点了等于没反应；
    // 库里的卡片仍可重新添加，右键菜单里的「移除」也仍保留二次确认。
    void widgetRemove(id).catch((err) => setError(describeError(err)))
  }, [id])

  /**
   * 「定位到这个小工具」的提示：库窗口点已添加的卡片时，后端发 `widget:ping`
   *
   * 只在本窗口上闪一圈高亮 —— 用户此刻已经知道是哪个了，不需要额外弹字。
   * 定时器要在卸载/重入时清掉，否则连点几次会在旧定时器上提前关掉新动画。
   */
  const [pinging, setPinging] = useState(false)
  const pingTimer = useRef<number | undefined>(undefined)
  useEffect(() => {
    let unlisten: (() => void) | undefined
    let alive = true
    void listen('widget:ping', () => {
      setPinging(false)
      // 下一帧再加 class：同一帧里先卸再装浏览器会合并掉，动画不会重播
      window.requestAnimationFrame(() => setPinging(true))
      window.clearTimeout(pingTimer.current)
      pingTimer.current = window.setTimeout(() => setPinging(false), PING_MS)
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
      window.clearTimeout(pingTimer.current)
    }
  }, [])

  // 坞：整张胶囊就是卡片，宿主不再包一层
  if (isDock) {
    const group = typeof config.group === 'string' ? config.group : '默认'
    // 列数 / 名称开关都是实例 config 里的字段，由后端右键菜单写入；
    // 这里只做取值与硬夹范围（实际可容纳列数由 DockBody 按 `widget_limits` 再夹）
    const cols = clampDockCols(config.cols)
    const showName = config.showName === true
    const orientation: 'vertical' | 'horizontal' =
      config.orientation === 'horizontal' ? 'horizontal' : 'vertical'
    return (
      <div className="widget-frame is-bare" style={{ opacity: globalOpacity }}>
        <div
          className={`widget-dock-host${pinging ? ' is-pinged' : ''}${locked ? ' is-locked' : ''}`}
          {...(locked ? {} : { 'data-tauri-drag-region': '' })}
          onContextMenu={clickThrough ? undefined : openMenu}
        >
          {error ? (
            <p className="widget-error">{error}</p>
          ) : configReady ? (
            <DockBody
              id={id}
              group={group}
              cols={cols}
              showName={showName}
              orientation={orientation}
              locked={locked}
              onPatch={(patch) => patchConfig(patch)}
            />
          ) : null}
        </div>
      </div>
    )
  }

  const fixed = cap?.sizing.mode === 'fixed'
  // `fit` 是组件制作方在能力表/扩展清单里声明的适配方式（缺省 scale）；
  // 基准内容区由默认窗口尺寸推出（见 WidgetFit 的 FIT_CHROME_*）
  const fit = cap?.sizing.fit ?? 'scale'
  const base = cap ? fitBaseContent(cap.sizing) : { w: 175, h: 55 }

  return (
    <div
      className={`widget-frame${fixed ? ' is-fixed' : ''}`}
      ref={frameRef}
      style={{ opacity: globalOpacity }}
    >
      <div
        className={`widget-card${fixed ? ' is-fixed' : ''}${pinging ? ' is-pinged' : ''}${
          locked ? ' is-locked' : ''
        }`}
        {...(locked ? {} : { 'data-tauri-drag-region': '' })}
        onContextMenu={clickThrough ? undefined : openMenu}
      >
        <div className="widget-actions">
          {/* 锁定后常驻一个小锁：既是状态提示，也是「一点就解锁」的快捷方式。
              穿透时不显示 —— 那个状态收不到 hover，状态在库窗口的卡片上看。
              用 SVG 不用汉字：18px 的圆里 9px 的「锁」笔画会糊成一团。 */}
          {locked && !clickThrough && (
            <button
              type="button"
              className="widget-lock"
              onClick={unlock}
              title="位置已锁定，点击解锁"
              aria-label="解锁位置"
            >
              <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true">
                <rect x="2.6" y="5.4" width="6.8" height="5" rx="1.2" fill="currentColor" />
                <path
                  d="M4.1 5.4V3.9a1.9 1.9 0 0 1 3.8 0v1.5"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.2"
                  strokeLinecap="round"
                />
              </svg>
            </button>
          )}
          <button
            type="button"
            className="widget-close"
            onClick={close}
            title="移除这个小工具"
            aria-label={`移除${inst?.title ?? '这个小工具'}`}
          >
            ×
          </button>
        </div>

        <div className="widget-body">
          {error || configError ? (
            <p className="widget-error">{error || configError}</p>
          ) : !cap ? (
            <p className="widget-hint">…</p>
          ) : (
            <WidgetFit mode={fit} baseW={base.w} baseH={base.h}>
              {renderKind === 'clock' ? (
                // 配置就绪前不渲染：否则默认的 24h 会先闪一下再被实例配置覆盖
                configReady ? (
                  <ClockBody
                    config={config as ClockConfig}
                    onChange={(delta) => patchConfig({ ...delta })}
                  />
                ) : (
                  <p className="widget-hint">…</p>
                )
              ) : renderKind === 'sys' ? (
                <SysBody />
              ) : renderKind === 'disk' ? (
                <DiskBody />
              ) : renderKind === 'weather' ? (
                <WeatherBody
                  config={config as WeatherConfig}
                  onChange={(delta) => patchConfig({ ...delta })}
                />
              ) : renderKind === 'todo' ? (
                <TodoBody
                  config={config as TodoConfig}
                  onChange={(delta) => patchConfig({ ...delta })}
                />
              ) : renderKind === 'pomodoro' ? (
                <PomodoroBody
                  config={config as PomodoroConfig}
                  onChange={(delta) => patchConfig({ ...delta })}
                />
              ) : cap.source === 'extension' && !cap.baseKind ? (
                cap.scriptEntry && cap.extensionId ? (
                  <ScriptWidgetBody extensionId={cap.extensionId} widgetId={scriptWidgetId} />
                ) : (
                  // 扩展：非锁定时窗口可自由拉伸，`fit` 决定内容等比缩放还是响应式重排；
                  // 参数覆盖从实例 config 的 `params` 读（没有就用清单默认值）
                  <ExtensionBody
                    widgetId={id}
                    kind={kind}
                    params={config.params as Record<string, string> | undefined}
                  />
                )
              ) : (
                <p className="widget-hint">
                  「{inst?.title ?? kind}」的内容还在接入中
                  <br />
                  当前只有时钟、系统状态、磁盘状态、天气、待办、番茄钟与快捷通道
                </p>
              )}
            </WidgetFit>
          )}
        </div>
      </div>
    </div>
  )
}
