import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { open as openFileDialog } from '@tauri-apps/plugin-dialog'

import {
  describeError,
  petwidgetImport,
  petwidgetRemove,
  widgetAdd,
  widgetDragBegin,
  widgetDragCancel,
  widgetKinds,
  widgetList,
  widgetPing,
  widgetRemove,
  widgetRestore,
  widgetSetFlags,
  type WidgetCapability,
  type WidgetInstance,
} from '@/core/api'
import { FEEDBACK_MS } from '@/core/feedback'
import './library.css'

/**
 * 小工具库（M6 第 2 步）
 *
 * 它是 `panel` 窗口的继任者：面板里「堆卡片」的形态改成「每 widget 一个桌面窗口」后，
 * 这个窗口只剩一件事 —— **把卡片放到桌面上**。所以它是库，不是面板：
 * 左边选分类，右边点卡片，点完桌面上多一个独立窗口。
 *
 * 三条约定：
 *   - **不做乐观更新**：添加/移除都等后端回 `widget:changed` 再刷新列表。
 *     webview 里窗口说没就没（用户点 × 也会删实例），本地先改一半必然对不上。
 *   - **已添加的卡片点击 = 定位，不是再加一个**：用户想「看看它在哪」的次数远多于
 *     想再开一个同样的小工具。要再加，卡片右下角另有「＋」。
 *   - **搜索框按需出现**（> 8 张卡片）：三个内置小工具时搜索框纯属噪音。
 */

/** 卡片多到这个数才给搜索框（docs/11 §5） */
const SEARCH_THRESHOLD = 8

/**
 * 卡片按住多久进入拖拽（docs/11 §6）
 *
 * 短于这个时长视为普通点击 —— 卡片本身没有点击行为，但这个阈值让「想点按钮却按到卡片」
 * 不会意外拖出一个 ghost。
 */
const DRAG_HOLD_MS = 120
/** 长按期间光标移动超过这个距离就不再算「按住」，避免拖动窗口时误起拖 */
const DRAG_SLOP_PX = 6

type Category = 'all' | 'builtin' | 'imported'

const CATEGORIES: { id: Category; label: string }[] = [
  { id: 'all', label: '全部' },
  { id: 'builtin', label: '内置' },
  { id: 'imported', label: '已导入' },
]

export function LibraryWindow() {
  const [kinds, setKinds] = useState<WidgetCapability[]>([])
  const [instances, setInstances] = useState<WidgetInstance[]>([])
  const [category, setCategory] = useState<Category>('all')
  const [query, setQuery] = useState('')
  const [loading, setLoading] = useState(true)
  const [busyKind, setBusyKind] = useState('')
  const [error, setError] = useState('')
  const [flash, setFlash] = useState('')
  /** 正在拖的种类 id：拖拽期间库窗口降到 0.45，让用户看得到「东西已经搬出去了」 */
  const [draggingKind, setDraggingKind] = useState('')
  /** 刚移除的实例：底部会出现「撤销移除」，过期就真的没了 */
  const [undo, setUndo] = useState<WidgetInstance | null>(null)
  const flashTimer = useRef<number | undefined>(undefined)
  const undoTimer = useRef<number | undefined>(undefined)
  /** 正在导入（读包 + 校验 + 解包） */
  const [importing, setImporting] = useState(false)
  /** 待确认卸载的扩展 id：第一下只是「举起来」，第二下才真删 */
  const [uninstallId, setUninstallId] = useState('')
  const uninstallTimer = useRef<number | undefined>(undefined)

  const reload = useCallback(
    () =>
      Promise.all([widgetKinds(), widgetList()])
        .then(([nextKinds, nextInstances]) => {
          setKinds(nextKinds)
          setInstances(nextInstances)
        })
        .catch((err) => setError(describeError(err)))
        .finally(() => setLoading(false)),
    [],
  )

  useEffect(() => {
    void reload()
    // 别的窗口也会改实例（widget 自己点 × 移除、拖拽落库），只信后端广播
    let unlisten: (() => void) | undefined
    let alive = true
    void listen('widget:changed', () => {
      void reload()
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
      window.clearTimeout(flashTimer.current)
      window.clearTimeout(undoTimer.current)
      window.clearTimeout(uninstallTimer.current)
    }
  }, [reload])

  // Esc 关闭：无边框窗口没有系统关闭按钮。
  // 拖拽进行中时 Esc 先取消拖拽 —— 用户此刻的「退出」意图是退出拖拽，不是关库
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape') return
      if (draggingKind) {
        void widgetDragCancel()
        setDraggingKind('')
        return
      }
      close()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [draggingKind])

  const showFlash = useCallback((text: string) => {
    setFlash(text)
    window.clearTimeout(flashTimer.current)
    flashTimer.current = window.setTimeout(() => setFlash(''), FEEDBACK_MS.brief)
  }, [])

  const add = useCallback(
    (cap: WidgetCapability) => {
      setBusyKind(cap.id)
      setError('')
      void widgetAdd({ kind: cap.id })
        .then(() => showFlash(`已把「${cap.title}」放到桌面右上角`))
        .catch((err) => setError(describeError(err)))
        .finally(() => setBusyKind(''))
    },
    [showFlash],
  )

  /**
   * 导入一个 `.petwidget`
   *
   * 文件对话框放前端（库窗口本来就有 `dialog:default` 权限），校验与解包在后端。
   * 后端拒绝时抛出的是**一份多行问题清单**，原样贴进错误条 —— 包作者需要一次看到全部
   * 问题，而不是「修一个又冒一个」。
   */
  const importPack = useCallback(
    async (path?: string) => {
      let target = path
      if (!target) {
        const picked = await openFileDialog({
          multiple: false,
          directory: false,
          title: '选择要导入的小工具包',
          filters: [{ name: '小工具包', extensions: ['petwidget'] }],
        }).catch((err) => {
          setError(describeError(err))
          return null
        })
        if (!picked || Array.isArray(picked)) return
        target = picked
      }
      setImporting(true)
      setError('')
      try {
        const result = await petwidgetImport(target)
        showFlash(
          result.upgraded
            ? `已更新「${result.name}」到 v${result.version}`
            : `已导入「${result.name}」v${result.version}`,
        )
        await reload()
      } catch (err) {
        setError(describeError(err))
      } finally {
        setImporting(false)
      }
    },
    [reload, showFlash],
  )

  /**
   * 拖一个 `.petwidget` 进窗口就导入
   *
   * 用 Tauri 的 drag-drop 事件而不是 HTML5 `drop`：WebView2 里 `dataTransfer.files`
   * 只给 File 对象，拿不到本地路径，没法交给后端解包。
   */
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type !== 'drop') return
        const file = event.payload.paths.find((p) => p.toLowerCase().endsWith('.petwidget'))
        if (!file) {
          showFlash('拖进来的不是 .petwidget 包')
          return
        }
        void importPack(file)
      })
      .then((fn) => {
        if (alive) unlisten = fn
        else fn()
      })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [importPack, showFlash])

  /**
   * 卸载扩展包：两段式（第一下按钮变红，再点才真删）
   *
   * 不用原生确认框：库窗口是 WebView，`window.confirm` 会冻住渲染进程；
   * 后端 `MessageDialog` 对这个低频操作又太重。两段式足够防手滑。
   */
  const uninstall = useCallback(
    (cap: WidgetCapability) => {
      if (uninstallId !== cap.id) {
        setUninstallId(cap.id)
        window.clearTimeout(uninstallTimer.current)
        uninstallTimer.current = window.setTimeout(() => setUninstallId(''), 4000)
        return
      }
      window.clearTimeout(uninstallTimer.current)
      setUninstallId('')
      setError('')
      void petwidgetRemove(cap.id)
        .then((res) =>
          showFlash(
            res.removedInstances > 0
              ? `已卸载「${cap.title}」，同时移除 ${res.removedInstances} 个桌面小工具`
              : `已卸载「${cap.title}」`,
          ),
        )
        .catch((err) => setError(describeError(err)))
    },
    [uninstallId, showFlash],
  )

  /**
   * 起拖（docs/11 §6）
   *
   * 只调后端：ghost 窗口、光标跟随、松手落地全在 Rust 侧。前端把窗口降透明度，
   * 等 `widget:drag-end` 回来复原 —— 落点结果由后端在事件里给出。
   */
  const beginDrag = useCallback((cap: WidgetCapability) => {
    setDraggingKind(cap.id)
    setError('')
    void widgetDragBegin(cap.id, cap.title).catch((err) => {
      setDraggingKind('')
      setError(describeError(err))
    })
  }, [])

  // 拖拽结束（成功 / 取消都走这条）：复原透明度，把后端给的结论显示出来。
  // 成功时列表刷新由后端 `widget:changed` 广播触发，这里不重复拉。
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    void listen<{ ok: boolean; message: string }>('widget:drag-end', (event) => {
      setDraggingKind('')
      const { ok, message } = event.payload
      if (message) showFlash(message)
      if (!ok) setError(message === '已取消' ? '' : message)
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [showFlash])

  const ping = useCallback((inst: WidgetInstance) => {
    setError('')
    void widgetPing(inst.id).catch((err) => setError(describeError(err)))
  }, [])

  /**
   * 移除一个实例
   *
   * 为什么放在库里：坞这种容器型 widget 没有标题栏，桌面上的 × 会盖住它的图标；
   * 而「从库里减掉一个」对所有种类都是同一个动作，一个入口覆盖全部。
   */
  const remove = useCallback(
    (inst: WidgetInstance) => {
      setError('')
      // 快照要**在删除前**取：删完再读库就查不到这一行了，
      // 撤销只能凭空重建一个默认配置的实例，位置和开关全丢
      const snapshot: WidgetInstance = { ...inst }
      void widgetRemove(inst.id)
        .then(() => {
          setUndo(snapshot)
          showFlash(`已移除「${inst.title}」`)
          window.clearTimeout(undoTimer.current)
          undoTimer.current = window.setTimeout(() => setUndo(null), FEEDBACK_MS.undo)
        })
        .catch((err) => setError(describeError(err)))
    },
    [showFlash],
  )

  /** 撤销移除：按快照把实例和窗口一起重建 */
  const restore = useCallback(() => {
    const target = undo
    if (!target) return
    setUndo(null)
    window.clearTimeout(undoTimer.current)
    void widgetRestore(target)
      .then(() => showFlash(`「${target.title}」已恢复`))
      .catch((err) => setError(describeError(err)))
  }, [undo, showFlash])

  /**
   * 改「锁定 / 鼠标穿透」
   *
   * **这是穿透唯一的退出入口**：窗口一旦 `set_ignore_cursor_events(true)`，鼠标就再也
   * 点不到它、右键也弹不出菜单。所以库窗口必须留着这两个开关 —— 桌面上的右键菜单
   * 只是「顺手」，不是「唯一」。
   *
   * 不做乐观更新：勾选态要从实例 config 里读，后端改完广播 `widget:changed`，
   * 上面的 `reload` 会一起刷新，本地先改一半容易和库里的值对不上。
   */
  const setFlags = useCallback(
    (list: WidgetInstance[], flags: { locked?: boolean; clickThrough?: boolean }) => {
      setError('')
      void Promise.all(list.map((inst) => widgetSetFlags(inst.id, flags))).catch((err) =>
        setError(describeError(err)),
      )
    },
    [],
  )

  /** kind → 该类已存在的实例（按 z 从下到上，定位时取最上面那个） */
  const byKind = useMemo(() => {
    const map = new Map<string, WidgetInstance[]>()
    for (const inst of [...instances].sort((a, b) => a.z - b.z)) {
      const list = map.get(inst.kind)
      if (list) list.push(inst)
      else map.set(inst.kind, [inst])
    }
    return map
  }, [instances])

  const countOf = useCallback(
    (cat: Category) => kinds.filter((k) => matches(k, cat)).length,
    [kinds],
  )

  const shown = useMemo(
    () =>
      kinds
        .filter((k) => matches(k, category))
        .filter((k) => {
          const q = query.trim().toLowerCase()
          if (!q) return true
          return k.title.toLowerCase().includes(q) || k.description.toLowerCase().includes(q)
        }),
    [kinds, category, query],
  )

  const showSearch = kinds.length > SEARCH_THRESHOLD
  const emptyAll = !loading && kinds.length === 0

  return (
    <div className={draggingKind ? 'lib is-dragging' : 'lib'}>
      <header className="lib-head" data-tauri-drag-region="true">
        <span className="lib-head-title" data-tauri-drag-region="true">
          小工具库
        </span>
        {showSearch && (
          <input
            className="lib-search"
            type="search"
            value={query}
            placeholder="搜索小工具"
            aria-label="搜索小工具"
            onChange={(event) => setQuery(event.target.value)}
          />
        )}
        <button
          type="button"
          className="lib-close"
          title="关闭（Esc）"
          aria-label="关闭小工具库"
          onClick={close}
        >
          ×
        </button>
      </header>

      <div className="lib-main">
        <nav className="lib-side" aria-label="分类">
          {CATEGORIES.map((cat) => (
            <button
              key={cat.id}
              type="button"
              className={`lib-cat${category === cat.id ? ' is-active' : ''}`}
              aria-current={category === cat.id ? 'true' : undefined}
              onClick={() => setCategory(cat.id)}
            >
              <span>{cat.label}</span>
              <span className="lib-cat-count">{countOf(cat.id)}</span>
            </button>
          ))}
        </nav>

        <div className="lib-content">
          {error && (
            <p className="lib-error" role="alert">
              {error}
            </p>
          )}

          {loading && <p className="lib-note">正在读取小工具…</p>}

          {emptyAll && (
            <div className="lib-empty">
              <p className="lib-empty-title">还没有任何小工具</p>
              <p className="lib-empty-text">从这里把需要的小工具拖到桌面</p>
            </div>
          )}

          {!loading && !emptyAll && shown.length === 0 && (
            <div className="lib-empty">
              <p className="lib-empty-title">
                {query.trim() ? `没有匹配「${query.trim()}」的小工具` : '这个分类下还没有小工具'}
              </p>
              <p className="lib-empty-text">
                {query.trim()
                  ? '换个词试试，或者清空搜索看全部。'
                  : '导入的扩展小工具会出现在「已导入」里。'}
              </p>
            </div>
          )}

          {shown.length > 0 && (
            <div className="lib-grid">
              {shown.map((cap) => (
                <Card
                  key={cap.id}
                  cap={cap}
                  instances={byKind.get(cap.id) ?? []}
                  busy={busyKind === cap.id}
                  onAdd={() => add(cap)}
                  onPing={ping}
                  onRemove={remove}
                  onSetFlags={setFlags}
                  onDragStart={() => beginDrag(cap)}
                  confirmUninstall={uninstallId === cap.id}
                  onUninstall={() => uninstall(cap)}
                />
              ))}
            </div>
          )}
        </div>
      </div>

      <footer className="lib-foot">
        <button
          type="button"
          className={`lib-import${emptyAll ? ' is-highlight' : ''}`}
          title="导入 .petwidget 扩展包"
          disabled={importing}
          onClick={() => void importPack()}
        >
          {importing ? '正在导入…' : '导入小工具…'}
        </button>
        <span className="lib-foot-hint">{flash || '也可以把 .petwidget 文件拖进这个窗口'}</span>
        {undo && (
          <button
            type="button"
            className="lib-undo"
            title={`把「${undo.title}」放回桌面`}
            onClick={restore}
          >
            撤销移除
          </button>
        )}
      </footer>
    </div>
  )
}

/** 分类归属：`source` 是后端能力表给的，不在前端猜种类 */
function matches(cap: WidgetCapability, cat: Category): boolean {
  if (cat === 'all') return true
  if (cat === 'builtin') return cap.source === 'builtin'
  return cap.source === 'extension'
}

function Card({
  cap,
  instances,
  busy,
  onAdd,
  onPing,
  onRemove,
  onSetFlags,
  onDragStart,
  confirmUninstall,
  onUninstall,
}: {
  cap: WidgetCapability
  instances: WidgetInstance[]
  busy: boolean
  onAdd: () => void
  onPing: (inst: WidgetInstance) => void
  onRemove: (inst: WidgetInstance) => void
  onSetFlags: (list: WidgetInstance[], flags: { locked?: boolean; clickThrough?: boolean }) => void
  onDragStart: () => void
  /** 卸载按钮已进入「再点一下确认」态 */
  confirmUninstall: boolean
  onUninstall: () => void
}) {
  const count = instances.length
  const limit = cap.maxInstances
  const full = limit !== null && count >= limit
  const added = count > 0

  /**
   * 锁定 / 穿透的卡片状态：**按「这一类」算，不是按某一个实例**
   *
   * 一张卡片代表一个种类，可能有好几个实例（两个时钟看不同时区）。早先取 z 最大的
   * 那个实例做代表，结果出现「clock-1 已经穿透了，卡片却显示未穿透」—— 状态必须诚实。
   * 现在：全部开启才高亮；部分开启画成半高亮；点击统一设成相反值（不是逐个反转），
   * 这样「点一下全开、再点一下全关」是可预测的。
   */
  const flagsOf = useCallback((inst: WidgetInstance) => {
    try {
      const parsed = JSON.parse(inst.config) as Record<string, unknown>
      return { locked: parsed.locked === true, clickThrough: parsed.clickThrough === true }
    } catch {
      // 脏 JSON 当作「两个都没开」：宁可显示成可拖可点，也别把开关画成已开
      return { locked: false, clickThrough: false }
    }
  }, [])

  const lockedCount = instances.filter((inst) => flagsOf(inst).locked).length
  const throughCount = instances.filter((inst) => flagsOf(inst).clickThrough).length
  const locked = count > 0 && lockedCount === count
  const through = count > 0 && throughCount === count

  const flagClass = (on: boolean, part: boolean): string =>
    `lib-flag${on ? ' is-on' : part ? ' is-part' : ''}`

  /**
   * 按住 120ms 起拖
   *
   * 计时器挂在卡片上而不是按钮上：按钮的 pointerdown 不该起拖（用户是要点它）。
   * 移动超过 6px 也撤销计时 —— 用户可能只是在拖库窗口，鼠标扫过卡片。
   */
  const holdTimer = useRef<number | undefined>(undefined)
  const pressAt = useRef<{ x: number; y: number } | null>(null)

  const cancelHold = (): void => {
    window.clearTimeout(holdTimer.current)
    holdTimer.current = undefined
    pressAt.current = null
  }

  useEffect(() => cancelHold, [])

  return (
    <article
      className={`lib-card${added ? ' is-added' : ''}`}
      onPointerDown={(event) => {
        if (event.button !== 0) return
        // 按在按钮上是「点按钮」，不是「搬卡片」
        if ((event.target as HTMLElement).closest('button')) return
        pressAt.current = { x: event.clientX, y: event.clientY }
        window.clearTimeout(holdTimer.current)
        holdTimer.current = window.setTimeout(() => {
          holdTimer.current = undefined
          if (pressAt.current) onDragStart()
        }, DRAG_HOLD_MS)
      }}
      onPointerMove={(event) => {
        const start = pressAt.current
        if (!start || holdTimer.current === undefined) return
        const moved = Math.hypot(event.clientX - start.x, event.clientY - start.y)
        if (moved > DRAG_SLOP_PX) cancelHold()
      }}
      onPointerUp={cancelHold}
      onPointerLeave={cancelHold}
      onPointerCancel={cancelHold}
    >
      <Thumb cap={cap} />

      {/* 锁定 / 穿透：浮在缩略图右上角，不占底部那一行 —— 底部已经被
          「− ＋ 已添加 1/9」占满，实测再塞两个按钮会被裁掉一个（只剩「锁」）。
          穿透之后桌面上点不到窗口，这里是唯一的退出入口，所以不做 hover 才出现。 */}
      {added && (
        <div className="lib-card-flags">
          <button
            type="button"
            className={flagClass(locked, lockedCount > 0)}
            title={
              locked
                ? `已锁定 ${lockedCount} 个的位置与大小，点击解锁`
                : '锁定位置与大小（拖不动、不可调大小，内容仍可点）'
            }
            aria-pressed={locked}
            aria-label={locked ? '解锁位置与大小' : '锁定位置与大小'}
            disabled={busy}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => onSetFlags(instances, { locked: !locked })}
          >
            锁
          </button>
          <button
            type="button"
            className={flagClass(through, throughCount > 0)}
            title={
              through
                ? `已开启鼠标穿透（点它等于点下面的窗口），点击关闭`
                : '鼠标穿透：点它等于点下面的窗口，它会浮在最上层'
            }
            aria-pressed={through}
            aria-label={through ? '关闭鼠标穿透' : '开启鼠标穿透'}
            disabled={busy}
            onPointerDown={(event) => event.stopPropagation()}
            onClick={() => onSetFlags(instances, { clickThrough: !through })}
          >
            透
          </button>
        </div>
      )}

      <div className="lib-card-body">
        <div className="lib-card-line">
          <h3 className="lib-card-title" title={cap.title}>
            {cap.title}
          </h3>
          <span className={`lib-badge lib-badge-${cap.source}`}>
            {cap.source === 'builtin' ? '内置' : '扩展'}
          </span>
        </div>
        <p className="lib-card-desc" title={cap.description}>
          {cap.description}
        </p>
      </div>
      <div className="lib-card-foot">
        {/* 已添加时不再写「上限 N 个」：按钮里的「已添加 1/9」已经表达了上限，
            两个都写会把「− ＋」挤成一团（实测坞卡片被压到只剩一个「上」字） */}
        <span className="lib-card-meta">
          {cap.source === 'extension' && !cap.extensionId ? (
            <button
              type="button"
              className={`lib-card-uninstall${confirmUninstall ? ' is-armed' : ''}`}
              title={
                confirmUninstall
                  ? `再点一次卸载「${cap.title}」，桌面上的实例会一起移除`
                  : '卸载这个扩展包'
              }
              disabled={busy}
              onPointerDown={(event) => event.stopPropagation()}
              onClick={onUninstall}
            >
              {confirmUninstall ? '确认卸载？' : '卸载'}
            </button>
          ) : !added && limit !== null ? (
            `上限 ${limit} 个`
          ) : (
            ''
          )}
        </span>
        <span className="lib-card-actions">
          {/* 减一个：取最上面那个实例，与「已添加」点了定位到的是同一个 */}
          {added && (
            <button
              type="button"
              className="lib-card-more"
              title="移除一个"
              aria-label={`移除一个${cap.title}`}
              disabled={busy}
              onClick={() => {
                const target = instances[count - 1]
                if (target) onRemove(target)
              }}
            >
              −
            </button>
          )}
          {/* 已添加、且还能再加：给一个明确的「再加一个」，别让用户以为加了就没了 */}
          {added && !full && (
            <button
              type="button"
              className="lib-card-more"
              title="再添加一个"
              aria-label="再添加一个"
              disabled={busy}
              onClick={onAdd}
            >
              ＋
            </button>
          )}
          <button
            type="button"
            className={`lib-card-add${added ? ' is-added' : ''}`}
            disabled={busy || (added && full)}
            onClick={() => {
              // 取最上面那个实例：用户刚添加的通常就是它
              const target = instances[count - 1]
              if (target) onPing(target)
              else onAdd()
            }}
          >
            {busy
              ? '添加中…'
              : added
                ? limit !== null
                  ? `已添加 ${count}/${limit}`
                  : `已添加 ${count}`
                : '添加'}
          </button>
        </span>
      </div>
    </article>
  )
}

/**
 * 卡片缩略图（16:10）
 *
 * 内置小工具用 CSS 画示意图，不引图片：三种缩略图加起来不到 40 行 CSS，
 * 换成 PNG 要 3 个文件、3 套 2x 资源，还要在换主题时重新出图。
 * 外部扩展的缩略图走包里的 `thumbnail.png`（M6 第 6 步），这里先给通用占位。
 */
function Thumb({ cap }: { cap: WidgetCapability }) {
  // 扩展包自带 256×160 缩略图，走 asset 协议读（与皮肤同一套白名单）
  if (cap.thumbnail) {
    return (
      <div className="lib-thumb lib-thumb-image" aria-hidden="true">
        <img src={convertFileSrc(cap.thumbnail)} alt="" draggable={false} />
      </div>
    )
  }
  const kind = cap.id
  if (kind === 'clock') {
    return (
      <div className="lib-thumb lib-thumb-clock" aria-hidden="true">
        <span className="numeric">12:00</span>
      </div>
    )
  }
  if (kind === 'sys') {
    return (
      <div className="lib-thumb lib-thumb-sys" aria-hidden="true">
        {['72%', '48%', '26%'].map((width) => (
          <span key={width} className="lib-thumb-bar">
            <span style={{ width }} />
          </span>
        ))}
      </div>
    )
  }
  if (kind === 'dock') {
    return (
      <div className="lib-thumb lib-thumb-dock" aria-hidden="true">
        {[0, 1, 2, 3].map((i) => (
          <span key={i} className="lib-thumb-icon" />
        ))}
      </div>
    )
  }
  return (
    <div className="lib-thumb lib-thumb-generic" aria-hidden="true">
      <span>?</span>
    </div>
  )
}

function close(): void {
  void getCurrentWindow()
    .hide()
    .catch(() => {})
}
