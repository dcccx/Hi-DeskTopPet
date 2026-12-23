import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'

import {
  describeError,
  dockAddPaths,
  dockFormOpen,
  dockIcon,
  dockItemMenu,
  dockLaunch,
  dockList,
  dockRemove,
  dockReorder,
  dockRestore,
  dockUpdate,
  toastShow,
  widgetFit,
  widgetLimits,
  widgetSetWidth,
  type DockItem,
  type WidgetLimits,
} from '@/core/api'
import { FEEDBACK_MS } from '@/core/feedback'
import { glyphOf } from './dock-shared'
import './dock.css'

/**
 * 快捷通道坞（容器型 widget 的「身子」）
 *
 * 设计见 docs/02-UI-UX.md §4 与 docs/11 §7 / §20。一条记录一个图标，点开就启动 / 打开。
 *
 * **坞是一个 widget 实例**（M6 第 3 步）：窗口 label 是 `widget-dock-N`，多个坞共享
 * 同一个 `dock_items` 池，各自用自己的 `config.group` 决定「这一个坞显示哪组」。
 * 所以这里不碰窗口位置 —— 贴宠物、翻侧、夹进工作区全在 Rust 侧算。
 *
 * 三条约束都来自「坞是贴着宠物的一根窄胶囊」这个前提：
 *   - **窗口尺寸由内容算**：多一层留白就是一块看不见但挡鼠标的透明区，
 *     所以列表一变就量一遍高度报给后端（`widgetFit`），列数 / 名称开关一变就报宽度
 *     （`widgetSetWidth`），由后端顺带重新贴位
 *   - **不做悬停弹出层**：单列时窗口只有 56 宽，任何溢出都会被裁掉，
 *     要展示完整信息只能靠系统原生 tooltip（`title`）
 *   - **编辑态用 HTML5 原生拖拽，不引 dnd 库**：坞里最多十几个图标，
 *     少一个依赖就少一份「拖拽库与窗口级拖放事件打架」的风险
 *
 * 第 4 步把交互补全成「坞」该有的样子（§7 的表格）：滚轮滚列表而不是切组、
 * 长按 600ms、编辑态先选中再改、右键走原生菜单、删除可撤销、多列网格 + 拖宽。
 */

/** 长按多久进入编辑态。§7 从 400ms 抬到 600ms：坞贴着桌面用，误触比慢半拍更烦 */
const LONG_PRESS_MS = 600
/** 拖宽时两次 `setWidth` 的最小间隔：跨进程调用，按帧发会把主线程占满 */
const RESIZE_THROTTLE_MS = 60

/**
 * 宽度公式（与后端 `widgets::dock_width` **必须一致**）
 *
 * 前端留一份是因为拖宽时要本地预览列数：不能每拖动一像素就问一次后端。
 * 两边不一致的表现很具体 —— 松手后窗口宽度回弹一下。
 */
const COL_W = 48
const PAD_W = 8
const NAME_EXTRA = 16
const COLS_MIN = 1
/** 与后端 `widgets::DOCK_COLS_MAX` 一致的硬顶；实际可用列数由工作区宽 × 90% 算 */
const COLS_HARD_MAX = 64

/** 横向模式的固定 chrome 宽（左右 padding + 把手 + 组条 + 工具栏 + 间隔） */
const H_CHROME_W = 64

/** 横向模式窗口宽：内容宽由可见图标数算（单个 40、间隙 8）；空态至少留 80 给提示字 */
function horizontalDockWidth(itemCount: number): number {
  const n = Math.max(1, Math.min(64, itemCount))
  const items = itemCount === 0 ? 80 : n * 40 + (n - 1) * 8
  return H_CHROME_W + items
}

function dockWidth(cols: number, showName: boolean): number {
  const n = Math.min(COLS_HARD_MAX, Math.max(COLS_MIN, cols))
  return COL_W * n + PAD_W + (showName ? NAME_EXTRA : 0)
}

/** 给定窗口宽最多能摆下几列（floor，与后端 `dock_cols_limit` 同一公式） */
function maxColsForWidth(width: number, showName: boolean): number {
  const extra = showName ? NAME_EXTRA : 0
  const usable = Math.max(COL_W, width - PAD_W - extra)
  return clampCols(Math.floor(usable / COL_W))
}

/** 还没拿到后端 limits 时的保守上限：按当前屏工作区宽估（WebView 的 screen 是逻辑像素） */
function fallbackMaxWidth(): number {
  const avail = typeof window !== 'undefined' ? window.screen?.availWidth : 0
  return avail && Number.isFinite(avail) ? avail * 0.9 : 1200
}

interface Toast {
  text: string
  /** 只有「删除条目」有撤销；删分组是把条目挪走，没有可撤销的删除 */
  undo?: () => void
}

export function DockBody({
  id,
  group,
  cols,
  showName,
  orientation = 'vertical',
  locked = false,
  onPatch,
}: {
  /** 实例 id，也是窗口 label：尺寸回报与「移除」都要用 */
  id: string
  /** 这个坞显示哪一组（存在实例 config 里） */
  group: string
  /** 列数（1–64，实际上限按工作区宽 90% 算），存在实例 config 里 */
  cols: number
  /** 图标下方显示名称，存在实例 config 里 */
  showName: boolean
  /** 布局方向：vertical 竖排多列（默认）/ horizontal 单行横排 */
  orientation?: 'vertical' | 'horizontal'
  /** 锁定位置与大小：不挂 `data-tauri-drag-region`、隐藏拖宽把手（内容仍可交互） */
  locked?: boolean
  /** 改实例 config（直接落到 `widget_set_config`） */
  onPatch: (patch: Record<string, unknown>) => void
}) {
  const [items, setItems] = useState<DockItem[]>([])
  const [loaded, setLoaded] = useState(false)
  const [editing, setEditing] = useState(false)
  /** 编辑态下选中的那一项（先选中、再改，避免点一下就把表单顶出来） */
  const [selectedId, setSelectedId] = useState<string | null>(null)
  /** 有文件正被拖到坞上方 */
  const [dropActive, setDropActive] = useState(false)
  const [error, setError] = useState('')
  const [toast, setToast] = useState<Toast | null>(null)
  const [draggingId, setDraggingId] = useState<string | null>(null)
  /** 拖宽过程中的列数预览（松手前的网格列数） */
  const [previewCols, setPreviewCols] = useState<number | null>(null)
  /** 当前显示器下可拖范围（后端按工作区 90% / 80% 算；没回来前用屏幕宽估） */
  const [limits, setLimits] = useState<WidgetLimits | null>(null)
  const horizontal = orientation === 'horizontal'

  useEffect(() => {
    let alive = true
    void widgetLimits(id)
      .then((next) => {
        if (alive) setLimits(next)
      })
      .catch(() => {
        // 取不到就继续用 fallbackMaxWidth，不挡坞的基本使用
      })
    return () => {
      alive = false
    }
  }, [id])

  const maxWidth = limits?.maxW ?? fallbackMaxWidth()
  const maxCols = useMemo(() => maxColsForWidth(maxWidth, showName), [maxWidth, showName])
  /** 当前配置列数夹到当前显示器可容纳范围（配置可能是大屏写的，换到小屏要收） */
  const currentCols = clampCols(cols, maxCols)

  /* ---- 最新值的镜像：原生事件监听与定时器里不能读闭包里的旧 state ---- */

  const itemsRef = useRef<DockItem[]>([])
  const groupsRef = useRef<string[]>([])
  const activeGroupRef = useRef('默认')
  const previewRef = useRef<number | null>(null)
  const lastWidth = useRef(0)

  /** 分组名按出现顺序去重（后端已按 group_name 排过序） */
  const groups = useMemo(() => {
    const seen: string[] = []
    for (const item of items) {
      if (!seen.includes(item.groupName)) seen.push(item.groupName)
    }
    return seen.length > 0 ? seen : ['默认']
  }, [items])

  /**
   * 当前组：config 里记的组可能已经被删掉了（用户删光了那一组的所有条目），
   * 这时回落到第一组，而不是显示一个空白坞。
   */
  const activeGroup = groups.includes(group) ? group : (groups[0] ?? '默认')

  /**
   * 本组要显示的条目
   *
   * **编辑态把隐藏项也列出来**，否则「隐藏此项」就成了单向门：隐藏之后再也点不到它，
   * 只能改数据库。非编辑态仍然只显示可见项。
   */
  const visibleItems = useMemo(
    () => items.filter((item) => item.groupName === activeGroup && (editing || !item.hidden)),
    [items, activeGroup, editing],
  )

  useEffect(() => {
    itemsRef.current = items
  }, [items])
  useEffect(() => {
    groupsRef.current = groups
  }, [groups])
  useEffect(() => {
    activeGroupRef.current = activeGroup
  }, [activeGroup])

  /** 图标地址：`itemId|target` → asset URL（空串表示「取不到，用首字母块」） */
  const [icons, setIcons] = useState<Record<string, string>>({})
  /** 已经问过后端的键：避免每次渲染都把取图标再发一遍 */
  const askedIcons = useRef<Set<string>>(new Set())

  const errorTimer = useRef<number | undefined>(undefined)
  const toastTimer = useRef<number | undefined>(undefined)

  const showInlineError = useCallback((message: string) => {
    setError(message)
    if (errorTimer.current !== undefined) window.clearTimeout(errorTimer.current)
    errorTimer.current = window.setTimeout(() => {
      errorTimer.current = undefined
      setError('')
    }, FEEDBACK_MS.error)
  }, [])

  /**
   * 错误提示。
   *
   * 1 列坞只有 56px 宽，9px 内联红字没人读得出（docs/02 §9）：这种情况改走全局吐司，
   * 多列才就地显示。全局吐司也失败时回落到就地，尽量不让错误静默消失。
   */
  const showError = useCallback(
    (err: unknown) => {
      const message = describeError(err)
      if (currentCols <= 1) {
        setError('')
        void toastShow('error', message).catch(() => showInlineError(message))
        return
      }
      showInlineError(message)
    },
    [currentCols, showInlineError],
  )

  const showToast = useCallback((next: Toast) => {
    setToast(next)
    if (toastTimer.current !== undefined) window.clearTimeout(toastTimer.current)
    toastTimer.current = window.setTimeout(() => {
      toastTimer.current = undefined
      setToast(null)
    }, FEEDBACK_MS.undo)
  }, [])

  const reload = useCallback(() => {
    void dockList()
      .then((rows) => {
        setItems(rows)
        setError('')
      })
      .catch(showError)
      .finally(() => setLoaded(true))
  }, [showError])

  useEffect(() => {
    reload()
    const unlisten: (() => void)[] = []
    void listen('dock:changed', reload).then((fn) => unlisten.push(fn))
    return () => {
      for (const fn of unlisten) fn()
    }
  }, [reload])

  /**
   * 逐个取图标
   *
   * 图标是锦上添花：取不到（网址 / 路径失效 / 后端不支持）就保留首字母块，
   * 所以这里一路吞异常。键里带上 target，改过目标的项会自动重新取。
   */
  useEffect(() => {
    for (const item of items) {
      if (item.kind === 'url') continue
      const key = `${item.id}|${item.target}`
      if (askedIcons.current.has(key)) continue
      askedIcons.current.add(key)
      void dockIcon(item.target)
        .then((path) => {
          setIcons((prev) => ({ ...prev, [key]: path ? convertFileSrc(path) : '' }))
        })
        .catch(() => {
          setIcons((prev) => ({ ...prev, [key]: '' }))
        })
    }
  }, [items])

  /**
   * 高度跟着内容走：量 `.dock` 的真实高度报给后端
   *
   * 之前是按常量手算（40+8、18、97/196…），CSS 一改就跟内容对不上。改成量真值后
   * 增删图标、展开表单、出现分组条、显示错误提示，全都自动对上，不用再维护公式。
   * `lastHeight` 挡住「窗口变化 → 观察器再触发」的回环。
   */
  const rootRef = useRef<HTMLDivElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  /**
   * 高度跟着内容走：报告「固定部分 + 列表内容高」
   *
   * **不能再量 `.dock` 了** —— 它现在是 `height: 100%`（铺满窗口），量出来永远等于
   * 窗口高，于是「内容变多 → 窗口长高 → 再量还是窗口高」这条链断在第一环，
   * 坞永远停在最初那个高度。
   *
   * 现在的口径：
   *   `chrome`（把手 + 组条 + 工具栏 + 内边距 + 间隔）= 坞高 − 列表可视高；
   *   `want` = chrome + 列表的 `scrollHeight`（内容总高，被压缩时也是完整内容）。
   * 后端把 want 夹进「工作区 × 80%」，超出部分交给列表自己滚。
   *
   * 用 effect 而不是 ResizeObserver：窗口高度由这里算出来，再拿窗口尺寸反过来触发
   * 就会自锁；真正需要重算的时机是「内容/编辑态/表单变了」。
   */
  const lastHeight = useRef(0)
  const reportHeight = useCallback(() => {
    const dock = rootRef.current
    const list = listRef.current
    if (!dock || !list) return
    // 横向模式：窗口高 = 上下 padding(12) + 图标行高（最多 ±名称行）
    const want = horizontal
      ? Math.ceil(12 + Math.max(40, list.scrollHeight))
      : Math.ceil(dock.clientHeight - list.clientHeight + list.scrollHeight)
    if (want <= 0 || want === lastHeight.current) return
    lastHeight.current = want
    void widgetFit(id, want).catch(() => {})
  }, [id, horizontal])

  useEffect(() => {
    // 等一帧：这一帧里 DOM 刚变（新增/删除/切换列数），布局还没结算
    const frame = window.requestAnimationFrame(reportHeight)
    return () => window.cancelAnimationFrame(frame)
  }, [reportHeight, items, editing, showName, currentCols, previewCols, activeGroup, horizontal])

  /**
   * 宽度跟着列数走：`cols` / `showName` 变了就报一次
   *
   * 坞的窗口宽度不能靠 CSS（窗口是独立的一层，CSS 撑不开它），只能由后端 `set_size`。
   * `lastWidth` 挡住「配置刷新 → 再报一次同样宽度」的无意义跨进程调用。
   */
  useEffect(() => {
    const width = horizontal
      ? horizontalDockWidth(visibleItems.length)
      : dockWidth(currentCols, showName)
    if (Math.abs(width - lastWidth.current) < 0.5) return
    lastWidth.current = width
    void widgetSetWidth(id, width).catch(() => {
      // 后端拒绝（实例已不在）时不必提示：窗口本身马上就会消失
    })
  }, [id, currentCols, showName, horizontal, visibleItems.length])

  /**
   * 从资源管理器拖入添加
   *
   * 走 Tauri 的窗口级拖放事件（不是 HTML5 DnD）：HTML5 的 `dataTransfer.files` 在
   * WebView2 里拿不到真实路径。类型判定放后端做，前端只负责把路径递过去。
   */
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        const payload = event.payload
        if (payload.type === 'enter' || payload.type === 'over') {
          setDropActive(true)
          return
        }
        if (payload.type === 'leave') {
          setDropActive(false)
          return
        }
        setDropActive(false)
        if (payload.type !== 'drop' || payload.paths.length === 0) return
        void dockAddPaths(payload.paths, activeGroup)
          .then((added) => {
            if (added === 0) {
              showError('这些路径已经在坞里了')
              return
            }
            reload()
          })
          .catch(showError)
      })
      .then((fn) => {
        if (alive) unlisten = fn
        else fn()
      })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [activeGroup, reload, showError])

  /** 长按判定：600ms 内没抬手就进编辑态 */
  const pressTimer = useRef<number | undefined>(undefined)
  /** 长按已经生效时，抬手后的 click 不能再当成「打开」 */
  const longPressed = useRef(false)

  useEffect(
    () => () => {
      window.clearTimeout(pressTimer.current)
      window.clearTimeout(errorTimer.current)
      window.clearTimeout(toastTimer.current)
    },
    [],
  )

  // Esc：退出编辑态。坞没有标题栏，这是唯一的「取消」快捷键
  // （表单有自己的 Esc，在浮窗里处理）
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape') return
      setEditing(false)
      setSelectedId(null)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  /**
   * 滚轮：**优先滚列表**，`Shift` / `Ctrl` + 滚轮或点箭头才切组
   *
   * §7 的原话是「滚轮切组，多图标时永远滚不动」。滚轮是最自然的滚动手势，
   * 用切组占了它，图标一多就只剩「把坞拖高」这一条路。
   *
   * 为什么用原生监听：React 的 `onWheel` 是 passive 的，`preventDefault` 不生效；
   * 而且这里要读 `scrollHeight`（是否真的滚得动），只能拿到真实 DOM。
   */
  useEffect(() => {
    const el = rootRef.current
    if (!el) return

    const cycle = (delta: number): void => {
      const list = groupsRef.current
      if (list.length < 2) return
      const current = Math.max(0, list.indexOf(activeGroupRef.current))
      const next = list[(current + delta + list.length) % list.length]
      if (next) onPatch({ group: next })
    }

    const onWheel = (event: WheelEvent): void => {
      if (event.deltaY === 0) return
      if ((event.target as HTMLElement | null)?.closest('input, textarea')) return

      const delta = event.deltaY > 0 ? 1 : -1
      if (event.shiftKey || event.ctrlKey) {
        event.preventDefault()
        cycle(delta)
        return
      }

      const list = listRef.current
      if (horizontal) {
        const scrollableX = list !== null && list.scrollWidth > list.clientWidth + 1
        if (scrollableX) {
          event.preventDefault()
          list.scrollLeft += event.deltaY
          return
        }
      }
      const scrollable = list !== null && list.scrollHeight > list.clientHeight + 1
      if (scrollable) {
        event.preventDefault()
        list.scrollTop += event.deltaY
        return
      }
      // 列表本来就装得下（大多数时候）：滚轮改成翻组，比「滚了但什么都没发生」有用
      cycle(delta)
    }

    el.addEventListener('wheel', onWheel, { passive: false })
    return () => el.removeEventListener('wheel', onWheel)
  }, [onPatch, horizontal])

  /* ---------------------------------------------------------------------- */
  /* 动作                                                                    */
  /* ---------------------------------------------------------------------- */

  const removeItem = useCallback(
    (item: DockItem): void => {
      // 先留一份完整快照（含 id 与 sort）：「撤销」要把它插回原位，
      // 只记 id 的话后端只能追加到组尾
      const snapshot: DockItem = { ...item }
      void dockRemove(item.id)
        .then(() => {
          reload()
          showToast({
            text: `已删除「${snapshot.label}」`,
            undo: () => {
              void dockRestore(snapshot)
                .then(reload)
                .catch((err) => showError(err))
            },
          })
        })
        .catch(showError)
    },
    [reload, showError, showToast],
  )

  /**
   * 原生菜单的 UI 类动作
   *
   * 后端只发 `dock:item-action` 事件（菜单点击在 Rust 侧发生），这里负责改前端状态。
   * 用 `itemsRef` 而不是闭包里的 `items`：事件监听的 effect 只挂一次，
   * 闭包会一直指向第一次渲染时的空列表。
   */
  useEffect(() => {
    let alive = true
    let unlisten: (() => void) | undefined
    void listen<{ action: string; itemId: string; group?: string }>('dock:item-action', (event) => {
      const { action, itemId } = event.payload
      const item = itemsRef.current.find((it) => it.id === itemId)
      if (!item) return

      if (action === 'edit') {
        setEditing(true)
        setSelectedId(item.id)
        void dockFormOpen(id, 'edit', item.id).catch(showError)
        return
      }
      if (action === 'hide' || action === 'unhide') {
        void dockUpdate({ ...item, hidden: action === 'hide' })
          .then(reload)
          .catch(showError)
        return
      }
      if (action === 'delete') {
        removeItem(item)
        return
      }
      if (action === 'move' && event.payload.group) {
        const next = event.payload.group
        void dockUpdate({ ...item, groupName: next })
          .then(() => {
            reload()
            showToast({ text: `已移到「${next}」` })
          })
          .catch(showError)
      }
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [id, reload, removeItem, showError, showToast])

  const startPress = (event: React.PointerEvent): void => {
    if (event.button !== 0) return
    longPressed.current = false
    window.clearTimeout(pressTimer.current)
    pressTimer.current = window.setTimeout(() => {
      longPressed.current = true
      setEditing(true)
    }, LONG_PRESS_MS)
  }
  const cancelPress = (): void => window.clearTimeout(pressTimer.current)

  /**
   * 打开表单浮窗（定义在动作区最前，下面几个动作都要用）
   *
   * **表单不在坞里**：坞的窗口宽度就是内容宽度（56–216），任何输入框和按钮塞进来
   * 都只能纵向堆叠、然后被窗口裁掉。第 4 步就是这么翻的车 —— 用户看到的坞变成
   * 「应用 / Steam / C:/Use…」三行半截控件，图标列表被完全挤没。
   * 现在 `add / edit / group` 三种表单统一走 `dock-form-*` 独立窗口（见 DockFormWindow）。
   */
  const openForm = useCallback(
    (mode: 'add' | 'edit' | 'group', itemId?: string): void => {
      void dockFormOpen(id, mode, itemId).catch(showError)
    },
    [id, showError],
  )

  const openMenu = (item: DockItem): void => {
    // 原生菜单是模态的：`dockItemMenu` 会挂到菜单关闭才 resolve。
    // 所以这里不用等结果，UI 动作会以 `dock:item-action` 事件的形式回来。
    void dockItemMenu(id, item.id).catch(showError)
  }

  const openEdit = (item: DockItem): void => {
    setSelectedId(item.id)
    openForm('edit', item.id)
  }

  const activate = (item: DockItem): void => {
    if (longPressed.current) {
      longPressed.current = false
      return
    }
    // 编辑态下点图标 = 选中（再点一次取消）。改一项要双击或走右键菜单 ——
    // 「点一下就弹出表单」会把拖拽、选中、打开三种意图全挤在同一次点击上
    if (editing) {
      setSelectedId((prev) => (prev === item.id ? null : item.id))
      return
    }
    void dockLaunch(item.id).catch(showError)
  }

  const onDrop = (targetId: string): void => {
    const from = items.findIndex((it) => it.id === draggingId)
    const to = items.findIndex((it) => it.id === targetId)
    setDraggingId(null)
    if (from < 0 || to < 0 || from === to) return

    // 只在同组内重排：跨组拖拽等于「改 group + 重排」两个动作，等有真实需求再做
    const source = items[from]
    const target = items[to]
    if (!source || !target || source.groupName !== target.groupName) return

    const next = [...items]
    next.splice(from, 1)
    next.splice(to, 0, source)
    setItems(next)
    void dockReorder(
      next.filter((it) => it.groupName === source.groupName).map((it) => it.id),
    ).catch(showError)
  }

  const cycleGroup = (delta: number): void => {
    if (groups.length < 2) return
    const current = Math.max(0, groups.indexOf(activeGroup))
    const next = groups[(current + delta + groups.length) % groups.length]
    if (next) onPatch({ group: next })
  }

  /**
   * 拖宽：读 `screenX` 而不是 `clientX`
   *
   * 窗口是**左边缘不动、往右长**的，`clientX` 相对窗口算，窗口自己变宽之后
   * 这个值就原地打转了（拖到一半会开始反向）。`screenX` 是屏幕坐标，不受影响。
   *
   * 拖动中每 60ms 报一次宽度（跨进程，按帧发太浪费），松手吸附到最近的列数：
   * 「1.5 列」的坞右半边永远空着，不如干脆吸到整列。
   */
  const startResize = (event: React.PointerEvent<HTMLDivElement>): void => {
    if (event.button !== 0) return
    event.preventDefault()
    event.stopPropagation()

    const handle = event.currentTarget
    handle.setPointerCapture(event.pointerId)
    const startX = event.screenX
    const startWidth =
      rootRef.current?.getBoundingClientRect().width ?? dockWidth(currentCols, showName)
    const minWidth = dockWidth(1, showName)
    const limitWidth = maxWidth
    const limitCols = maxCols
    let lastSent = 0

    const setPreview = (value: number | null): void => {
      previewRef.current = value
      setPreviewCols(value)
    }

    const onMove = (moveEvent: PointerEvent): void => {
      // 夹进 [单列宽, 工作区 90%]：拖出屏幕外时窗口停在边界，不跟着鼠标跑
      const raw = Math.min(
        limitWidth,
        Math.max(minWidth, startWidth + (moveEvent.screenX - startX)),
      )
      const next = clampCols(
        Math.round((raw - PAD_W - (showName ? NAME_EXTRA : 0)) / COL_W),
        limitCols,
      )
      setPreview(next)
      const now = performance.now()
      if (now - lastSent < RESIZE_THROTTLE_MS) return
      lastSent = now
      void widgetSetWidth(id, raw).catch(() => {})
    }

    const finish = (): void => {
      handle.removeEventListener('pointermove', onMove)
      handle.removeEventListener('pointerup', finish)
      handle.removeEventListener('pointercancel', finish)
      const next = clampCols(previewRef.current ?? currentCols, limitCols)
      setPreview(null)
      // 松手一律按整列再设一次：拖动过程中宽度是连续值，不吸附的话
      // 会停在「一列半」，网格右侧留一条永远空着的边
      void widgetSetWidth(id, dockWidth(next, showName)).catch(() => {})
      if (next !== cols) onPatch({ cols: next })
    }

    handle.addEventListener('pointermove', onMove)
    handle.addEventListener('pointerup', finish)
    handle.addEventListener('pointercancel', finish)
  }

  const effectiveCols = previewCols ?? currentCols

  /* ---------------------------------------------------------------------- */
  /* 渲染                                                                    */
  /* ---------------------------------------------------------------------- */

  return (
    <div
      className={`dock${dropActive ? ' dock-drop' : ''}${showName ? ' dock-named' : ''}${
        editing ? ' dock-editing' : ''
      }${horizontal ? ' dock-horizontal' : ''}`}
      ref={rootRef}
      style={{ '--dock-cols': effectiveCols } as React.CSSProperties}
      /*
       * **根元素不能挂 `data-tauri-drag-region`**（2026-12-14 修正）
       *
       * 之前的注释写着「按钮是子元素、不受影响」，这个假设是错的：Tauri 的拖动
       * 代理按「事件目标是否位于拖动区内」判断，点在按钮上同样命中 —— 于是
       * 每次 mousedown 都被换成了 `start_dragging`，按钮只拿到焦点圈，
       * `click` 永远不触发。表现就是「坞看得见、点不动」。
       *
       * 拖动入口只留顶部那条 8px 的 `.dock-grip`（坞几乎全是按钮，
       * 它是唯一一块不会误触的空白）。
       */
      onClick={(event) => {
        // 只有点在坞自己的留白上才算「点空白」：点子元素时编辑态要保留
        if (event.target !== event.currentTarget) return
        setEditing(false)
        setSelectedId(null)
      }}
    >
      {/* 拖动把手：坞几乎全是按钮，没有一块干净的空白能拖窗口，所以留一条细条 */}
      <div className="dock-grip" {...(locked ? {} : { 'data-tauri-drag-region': '' })}>
        <span />
      </div>

      {/* 组条：组名 + 左右箭头。点组名开组管理（重命名 / 删除） */}
      <div className="dock-groups">
        <button
          type="button"
          className="dock-nav"
          disabled={groups.length < 2}
          title="上一组（Shift+滚轮也可）"
          aria-label="上一组"
          onClick={() => cycleGroup(-1)}
        >
          ‹
        </button>
        <button
          type="button"
          className="dock-group-name"
          title={`分组：${activeGroup}（点击管理）`}
          onClick={() => openForm('group')}
        >
          {activeGroup}
        </button>
        <button
          type="button"
          className="dock-nav"
          disabled={groups.length < 2}
          title="下一组（Shift+滚轮也可）"
          aria-label="下一组"
          onClick={() => cycleGroup(1)}
        >
          ›
        </button>
      </div>

      <div className="dock-items" ref={listRef}>
        {visibleItems.map((item) => (
          <div key={item.id} className="dock-item-wrap">
            <button
              type="button"
              className={itemClass({
                editing,
                dragging: draggingId === item.id,
                selected: selectedId === item.id,
                hidden: item.hidden,
              })}
              title={`${item.label}\n${item.target}`}
              aria-label={`打开 ${item.label}`}
              aria-pressed={editing ? selectedId === item.id : undefined}
              draggable={editing}
              onPointerDown={startPress}
              onPointerUp={cancelPress}
              onPointerCancel={cancelPress}
              onPointerLeave={cancelPress}
              onClick={() => activate(item)}
              onDoubleClick={() => {
                if (editing) openEdit(item)
              }}
              onContextMenu={(event) => {
                event.preventDefault()
                event.stopPropagation()
                openMenu(item)
              }}
              onDragStart={(event) => {
                event.dataTransfer.setData('text/plain', item.id)
                event.dataTransfer.effectAllowed = 'move'
                setDraggingId(item.id)
              }}
              onDragEnd={() => setDraggingId(null)}
              onDragOver={(event) => {
                event.preventDefault()
                event.dataTransfer.dropEffect = 'move'
              }}
              onDrop={() => onDrop(item.id)}
            >
              {(() => {
                const url = icons[`${item.id}|${item.target}`]
                return url ? (
                  <img className="dock-glyph-img" src={url} alt="" draggable={false} />
                ) : (
                  <span className="dock-glyph">{glyphOf(item.label, item.target)}</span>
                )
              })()}
            </button>
            {showName && <span className="dock-name">{item.label}</span>}
            {editing && selectedId === item.id && (
              <button
                type="button"
                className="dock-remove"
                title="删除（5 秒内可撤销）"
                aria-label={`删除 ${item.label}`}
                onClick={(event) => {
                  event.stopPropagation()
                  removeItem(item)
                }}
              >
                ×
              </button>
            )}
          </div>
        ))}

        {loaded && visibleItems.length === 0 && (
          <div className="dock-empty">{editing ? '点 ⋯ 退出编辑' : '点下方 + 添加'}</div>
        )}
      </div>

      <div className="dock-toolbar">
        <button
          type="button"
          className="dock-tool"
          title={editing ? '完成' : '编辑（也可长按图标）'}
          aria-label={editing ? '完成编辑' : '编辑通道'}
          onClick={() => {
            setEditing((prev) => !prev)
            setSelectedId(null)
          }}
        >
          {editing ? '✓' : '⋯'}
        </button>
        <button
          type="button"
          className="dock-tool"
          title="添加通道"
          aria-label="添加通道"
          onClick={() => openForm('add')}
        >
          +
        </button>
      </div>

      {toast && (
        <div className="dock-toast" role="status">
          <span className="dock-toast-text">{toast.text}</span>
          {toast.undo && (
            <button type="button" className="dock-toast-undo" onClick={toast.undo}>
              撤销
            </button>
          )}
        </div>
      )}

      {error && (
        <div className="dock-error" role="alert">
          {error}
        </div>
      )}

      {/* 拖宽把手：右缘居中一段；非编辑/非锁定可用（编辑态整块都在拖图标） */}
      {!locked && !editing && !horizontal && (
        <div
          className="dock-resizer"
          title="拖动调整列数（上限为工作区宽度 90%）"
          role="separator"
          aria-orientation="vertical"
          aria-label="拖动调整列数"
          onPointerDown={startResize}
        />
      )}
    </div>
  )
}

function clampCols(cols: number, maxCols: number = COLS_HARD_MAX): number {
  if (!Number.isFinite(cols)) return COLS_MIN
  const cap = Math.max(COLS_MIN, Math.min(COLS_HARD_MAX, Math.floor(maxCols)))
  return Math.min(cap, Math.max(COLS_MIN, Math.round(cols)))
}

/**
 * 把 config 里的 `cols` 夹成合法列数（宿主也用它）
 *
 * config 是用户可能改坏的 JSON：字符串、负数、缺键都要落到 1 列，
 * 而不是让网格变成 `repeat(NaN, 40px)` 然后整个坞空白。
 */
export function clampDockCols(value: unknown): number {
  return clampCols(typeof value === 'number' ? value : Number.NaN)
}

function itemClass(state: {
  editing: boolean
  dragging: boolean
  selected: boolean
  hidden: boolean
}): string {
  const parts = ['dock-item']
  if (state.editing) parts.push('dock-item-editing')
  if (state.dragging) parts.push('dock-item-dragging')
  if (state.selected) parts.push('dock-item-selected')
  if (state.hidden) parts.push('dock-item-hidden')
  return parts.join(' ')
}
