import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { LayoutGrid, LocateFixed, Trash2 } from 'lucide-react'

import {
  describeError,
  getConfig,
  openAppWindow,
  patchConfig,
  petwidgetViewSpec,
  widgetKinds,
  widgetList,
  widgetPing,
  widgetRemoveConfirm,
  widgetAiContextGet,
  widgetAiContextSet,
  widgetAiOverview,
  widgetAiSetEnabled,
  widgetSetConfig,
  widgetSetVisible,
  type AppConfig,
  type PetWidgetViewSpec,
  type WidgetAiSetting,
  type WidgetCapability,
  type WidgetInstance,
} from '@/core/api'
import {
  Badge,
  Button,
  EmptyState,
  Input,
  LoadingBlock,
  Slider,
  Switch,
  SettingGroup,
  SettingRow,
  cn,
} from '@/ui'
import { PageFooter, PageHeader } from '../parts'

/**
 * 小工具
 *
 * 这一页管的是**全局默认**与**已添加清单**：默认不透明度、逐个显示/隐藏/移除。
 * 「有没有这个小工具」是小工具库窗口的事，这里只给一个入口。
 *
 * 文档里写的「天气城市 / 番茄钟时长」暂不落地 —— 天气与番茄钟这两个 widget
 * 还没实现（`widgets.rs` 的 BUILTIN 只有时钟 / 系统状态 / 快捷通道），
 * 放一个改不动任何东西的输入框就是假控件。
 */

const OPACITY_MIN = 0.3
const OPACITY_MAX = 1

export function ToolsPage({ focusWidgetId }: { focusWidgetId?: string } = {}) {
  const [instances, setInstances] = useState<WidgetInstance[] | null>(null)
  /** 被「参数…」入口定位到的那一行（短暂高亮，滚动到可见） */
  const [highlightId, setHighlightId] = useState<string | null>(null)
  const rowRefs = useRef<Record<string, HTMLDivElement | null>>({})
  const [kinds, setKinds] = useState<WidgetCapability[]>([])
  const [config, setConfig] = useState<AppConfig | null>(null)
  /** 扩展小工具的参数声明（按 kind 缓存；内置 kind 不在里面） */
  const [specs, setSpecs] = useState<Record<string, PetWidgetViewSpec>>({})
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  /** AI 可调用的小工具总览（内置 6 类契约） */
  const [aiSettings, setAiSettings] = useState<WidgetAiSetting[] | null>(null)
  const [aiBusy, setAiBusy] = useState<string | null>(null)
  /** P2：是否向 AI 注入小工具状态摘要（默认关闭） */
  const [contextSummary, setContextSummary] = useState(false)

  const reload = useCallback(async () => {
    try {
      const [list, caps, cfg, aiList, contextOn] = await Promise.all([
        widgetList(),
        widgetKinds(),
        getConfig(),
        widgetAiOverview().catch(() => []),
        widgetAiContextGet().catch(() => false),
      ])
      setInstances(list)
      setKinds(caps)
      setContextSummary(contextOn)
      setConfig(cfg)
      setAiSettings(aiList)

      // 扩展实例的参数声明：只对「桌面上真的有实例」的扩展去读清单，
      // 没人用的包不产生额外 IO
      const extKinds = [
        ...new Set(
          list
            .map((inst) => caps.find((cap) => cap.id === inst.kind))
            .filter((cap) => cap?.source === 'extension')
            .map((cap) => cap!.id),
        ),
      ]
      const loaded = await Promise.all(
        extKinds.map((kind) =>
          petwidgetViewSpec(kind)
            .then((spec) => [kind, spec] as const)
            .catch(() => null),
        ),
      )
      setSpecs(Object.fromEntries(loaded.filter((entry) => entry !== null)))
    } catch (err) {
      setError(describeError(err))
      setInstances([])
    }
  }, [])

  useEffect(() => {
    void reload()
    const unlisteners: (() => void)[] = []
    void listen('widget:changed', () => void reload()).then((fn) => unlisteners.push(fn))
    void listen<AppConfig>('config:changed', ({ payload }) => setConfig(payload)).then((fn) =>
      unlisteners.push(fn),
    )
    return () => {
      for (const fn of unlisteners) fn()
    }
  }, [reload])

  /** 已处理过的定位目标：参数保存触发 reload 后不要反复高亮同一行 */
  const handledFocusRef = useRef<string | undefined>(undefined)

  useEffect(() => {
    if (!focusWidgetId || handledFocusRef.current === focusWidgetId) return
    if (!instances?.some((inst) => inst.id === focusWidgetId)) return
    handledFocusRef.current = focusWidgetId
    setHighlightId(focusWidgetId)
    rowRefs.current[focusWidgetId]?.scrollIntoView({ block: 'center', behavior: 'smooth' })
    const timer = window.setTimeout(() => setHighlightId(null), 2600)
    return () => window.clearTimeout(timer)
  }, [focusWidgetId, instances])

  const titleOf = useMemo(() => {
    const map = new Map(kinds.map((k) => [k.id, k.title]))
    return (kind: string) => map.get(kind) ?? kind
  }, [kinds])

  const opacity = clampOpacity(config?.widgetOpacity ?? 1)

  const changeOpacity = useCallback(async (next: number) => {
    const value = Math.round(clampOpacity(next) * 100) / 100
    setConfig((prev) => (prev ? { ...prev, widgetOpacity: value } : prev))
    try {
      await patchConfig({ widgetOpacity: value })
      setHint(`小工具不透明度 ${Math.round(value * 100)}%`)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const toggleVisible = useCallback(
    async (inst: WidgetInstance, visible: boolean) => {
      try {
        await widgetSetVisible(inst.id, visible)
        await reload()
      } catch (err) {
        setError(describeError(err))
      }
    },
    [reload],
  )

  const locate = useCallback(async (inst: WidgetInstance) => {
    try {
      await widgetPing(inst.id)
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const remove = useCallback(
    async (inst: WidgetInstance) => {
      try {
        // 二次确认由后端弹原生对话框（设置窗口的 capability 不含 dialog 时也能用）
        await widgetRemoveConfirm(inst.id)
        await reload()
      } catch (err) {
        setError(describeError(err))
      }
    },
    [reload],
  )

  /**
   * 改一个扩展参数
   *
   * 写回的是实例 `config.params`：**先读原 config 再合并**，否则会把
   * `locked` / `clickThrough` / `anchor` 这些同住一个 JSON 的字段一起抹掉。
   * 值清空表示「回默认」，把键删掉而不是存空串。
   */
  const setParam = useCallback(
    async (inst: WidgetInstance, key: string, value: string) => {
      try {
        let parsed: Record<string, unknown> = {}
        try {
          parsed = JSON.parse(inst.config || '{}') as Record<string, unknown>
        } catch {
          // 脏 JSON 当空对象：用户此刻要做的是改参数，不是修 JSON
        }
        const current = { ...(parsed.params as Record<string, string> | undefined) }
        if (value.trim() === '') delete current[key]
        else current[key] = value.trim()
        const next = { ...parsed, params: current }
        await widgetSetConfig(inst.id, JSON.stringify(next))
        // 不显示参数名（是英文 key），用户只需要知道「存上了」
        setHint(
          value.trim() === '' ? '参数已恢复默认，下一轮取数生效' : '参数已保存，下一轮取数生效',
        )
        await reload()
      } catch (err) {
        setError(describeError(err))
      }
    },
    [reload],
  )

  const toggleWidgetAi = useCallback(
    async (item: WidgetAiSetting, enabled: boolean): Promise<void> => {
      setAiBusy(item.widget)
      setError('')
      try {
        const next = await widgetAiSetEnabled(item.widget, enabled)
        setAiSettings(next)
        setHint(`已${enabled ? '开启' : '关闭'}「${item.title}」的 AI 能力`)
      } catch (err) {
        setError(describeError(err))
      } finally {
        setAiBusy(null)
      }
    },
    [],
  )

  const toggleContextSummary = useCallback(async (enabled: boolean): Promise<void> => {
    setError('')
    try {
      const saved = await widgetAiContextSet(enabled)
      setContextSummary(saved)
      setHint(enabled ? '已开启小工具状态摘要注入（下一轮对话生效）' : '已关闭小工具状态摘要注入')
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const resetPage = useCallback(async () => {
    try {
      await patchConfig({ widgetOpacity: 1 })
      await reload()
      setHint('本页已恢复默认')
    } catch (err) {
      setError(describeError(err))
    }
  }, [reload])

  return (
    <div>
      <PageHeader
        title="小工具"
        description="桌面小工具的总览：在这里统一调不透明度、显示或隐藏某一项。添加新的小工具去库窗口。"
      />

      <div className="mb-7 flex items-center justify-between gap-4 rounded-lg border border-border bg-card p-4">
        <div className="min-w-0">
          <div className="text-[13px] font-medium text-foreground">小工具库</div>
          <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
            时钟、系统状态、快捷通道都在库里，点卡片即可放到桌面。
          </p>
        </div>
        <Button
          variant="outline"
          size="sm"
          className="shrink-0"
          onClick={() => void openAppWindow('library').catch((err) => setError(describeError(err)))}
        >
          <LayoutGrid />
          打开库
        </Button>
      </div>

      <SettingGroup title="已添加">
        {instances === null ? (
          <LoadingBlock text="读取小工具…" />
        ) : instances.length === 0 ? (
          <EmptyState
            icon={<LayoutGrid />}
            title="桌面上还没有小工具"
            description="到小工具库里挑一个，比如时钟或系统状态。"
            action={
              <Button
                variant="outline"
                size="sm"
                onClick={() =>
                  void openAppWindow('library').catch((err) => setError(describeError(err)))
                }
              >
                打开小工具库
              </Button>
            }
          />
        ) : (
          instances.map((inst) => (
            <div
              key={inst.id}
              ref={(el) => {
                rowRefs.current[inst.id] = el
              }}
              className={cn(
                'flex items-center justify-between gap-3 border-t border-border py-2.5 transition-colors duration-700 first:border-t-0',
                highlightId === inst.id && 'rounded-md bg-accent/70',
              )}
            >
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <span className="truncate text-[13px] font-medium text-foreground">
                    {inst.title}
                  </span>
                  {/* 实例可改名，改过之后才需要种类徽标；没改名时「时钟 时钟」是噪音 */}
                  {inst.title !== titleOf(inst.kind) && (
                    <Badge variant="neutral">{titleOf(inst.kind)}</Badge>
                  )}
                  {inst.kind === 'dock' && <Badge variant="outline">贴宠物</Badge>}
                </div>
                <p className="mt-0.5 text-[11px] text-muted-foreground">
                  {inst.visible ? '显示中' : '已隐藏'}
                </p>

                {/* 扩展包声明的参数：改完立刻写进实例 config，卡片会在下一轮取数用上新值。
                    没有声明参数的扩展（以及内置 widget）这里不渲染任何东西。 */}
                <ExtensionParams
                  inst={inst}
                  spec={specs[inst.kind]}
                  onCommit={(key, value) => void setParam(inst, key, value)}
                />
              </div>

              <div className="flex shrink-0 items-center gap-1.5">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  title="在桌面上定位"
                  aria-label={`定位${inst.title}`}
                  onClick={() => void locate(inst)}
                >
                  <LocateFixed />
                </Button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  title="移除这个小工具"
                  aria-label={`移除${inst.title}`}
                  onClick={() => void remove(inst)}
                >
                  <Trash2 />
                </Button>
                <Switch
                  checked={inst.visible}
                  onCheckedChange={(value) => void toggleVisible(inst, value)}
                  aria-label={`显示${inst.title}`}
                />
              </div>
            </div>
          ))
        )}
      </SettingGroup>

      <SettingGroup title="外观">
        <SettingRow
          stacked
          label={
            <span className="flex items-baseline justify-between gap-3">
              <span>默认不透明度</span>
              <span className="numeric text-[13px] font-medium text-foreground">
                {Math.round(opacity * 100)}%
              </span>
            </span>
          }
          description="作用于桌面上的全部小工具（时钟、系统状态、快捷通道）。需要某个小工具更淡时先调这里，逐个实例覆盖在后续版本提供。"
        >
          <Slider
            value={[opacity]}
            min={OPACITY_MIN}
            max={OPACITY_MAX}
            step={0.05}
            onValueChange={([next]) => void changeOpacity(next ?? opacity)}
            aria-label="小工具默认不透明度"
          />
        </SettingRow>
        <SettingRow
          label="快捷通道数量上限"
          description="同时最多 9 个坞实例。上限写在后端能力表里，暂不提供修改。"
        >
          <span className="text-xs text-muted-foreground">9</span>
        </SettingRow>
      </SettingGroup>

      <SettingGroup
        title="AI 可调用的小工具"
        description="向桌宠的 AI 助手开放小工具能力：AI 可读取这些小组件的状态并执行它们声明的动作（如读写待办、开始番茄钟、切换天气城市）。开关只影响 AI 能否看到和调用该类型小工具，不影响小工具本身使用；改动在下一轮对话生效。"
      >
        <div
          data-widget-ai-context
          className="mb-1 flex items-center justify-between gap-3 rounded-md border border-border bg-secondary/40 px-3 py-2"
        >
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="text-[13px] font-medium text-foreground">向 AI 注入状态摘要</span>
              <Badge variant={contextSummary ? 'success' : 'outline'}>
                {contextSummary ? '已开启' : '已关闭'}
              </Badge>
            </div>
            <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
              开启后每轮对话会把已导出小工具的简短状态（如待办未完成数、番茄钟剩余时间、系统占用）附在能力目录里，方便
              AI 直接回答「现在…」；联网类（天气）不注入，默认关闭；改动在下一轮对话生效。
            </p>
          </div>
          <Switch
            checked={contextSummary}
            onCheckedChange={(value) => void toggleContextSummary(value)}
            aria-label="向 AI 注入状态摘要"
          />
        </div>
        {aiSettings === null ? (
          <LoadingBlock text="读取小工具 AI 能力…" />
        ) : (
          aiSettings.map((item) => (
            <div
              key={item.widget}
              data-widget-ai={item.widget}
              className="flex items-center justify-between gap-3 border-t border-border py-2.5 first:border-t-0"
            >
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-[13px] font-medium text-foreground">{item.title}</span>
                  <Badge variant={item.enabled ? 'success' : 'outline'}>
                    {item.enabled ? '已开启' : '已关闭'}
                  </Badge>
                  {item.stateExternal && <Badge variant="warning">联网</Badge>}
                  <Badge variant="neutral">实例 {item.instanceCount}</Badge>
                </div>
                <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                  {item.description}
                </p>
                {item.actions.length > 0 && (
                  <p className="mt-0.5 text-[11px] text-muted-foreground">
                    动作：{item.actions.map((action) => action.name).join(' / ')}
                  </p>
                )}
              </div>
              <Switch
                checked={item.enabled}
                disabled={aiBusy === item.widget}
                onCheckedChange={(value) => void toggleWidgetAi(item, value)}
                aria-label={`允许 AI 调用 ${item.widget}`}
              />
            </div>
          ))
        )}
      </SettingGroup>

      {(hint || error) && (
        <p
          className={cn(
            'text-[11px] leading-relaxed',
            error ? 'text-destructive' : 'text-muted-foreground',
          )}
          role={error ? 'alert' : 'status'}
        >
          {error || hint}
        </p>
      )}

      <PageFooter items={['小工具默认不透明度 → 100%']} onReset={resetPage} />
    </div>
  )
}

function clampOpacity(value: number): number {
  if (!Number.isFinite(value)) return 1
  return Math.min(Math.max(value, OPACITY_MIN), OPACITY_MAX)
}

/**
 * 扩展实例的参数编辑器
 *
 * 只在设置了「有参数」的扩展上出现。受控输入的重置来源是实例 config ——
 * 保存后 `widget:changed` 会让整页重载，所以不需要本地维护「已保存」状态。
 */
function ExtensionParams({
  inst,
  spec,
  onCommit,
}: {
  inst: WidgetInstance
  /** 只有扩展有这个；内置 widget 传 undefined */
  spec: PetWidgetViewSpec | undefined
  onCommit: (key: string, value: string) => void
}) {
  // 多个数据源可能声明同名参数，按 key 去重（后声明的 label/default 不覆盖先声明的）
  const declared = useMemo(() => {
    const map = new Map<string, { key: string; label: string; default: string }>()
    for (const source of spec?.sources ?? []) {
      for (const param of source.params) {
        if (!map.has(param.key)) map.set(param.key, param)
      }
    }
    return [...map.values()]
  }, [spec])

  const saved = useMemo(() => {
    try {
      const parsed = JSON.parse(inst.config || '{}') as { params?: Record<string, string> }
      return parsed.params ?? {}
    } catch {
      return {}
    }
  }, [inst.config])

  if (declared.length === 0) return null

  return (
    <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5">
      {declared.map((param) => (
        <label key={param.key} className="flex items-center gap-1.5 text-[11px]">
          <span className="text-muted-foreground">{param.label}</span>
          <Input
            className="h-6 w-36 px-2 py-0 text-[11px]"
            defaultValue={saved[param.key] ?? ''}
            placeholder={param.default}
            aria-label={param.label}
            // Enter 立即提交；失焦提交（Blur 时值没变就不必打一次 IO）
            onKeyDown={(event) => {
              if (event.key !== 'Enter') return
              onCommit(param.key, event.currentTarget.value)
            }}
            onBlur={(event) => {
              const next = event.currentTarget.value
              if (next === (saved[param.key] ?? '')) return
              onCommit(param.key, next)
            }}
          />
        </label>
      ))}
      <span className="text-[11px] text-muted-foreground">回车保存，留空用默认值</span>
    </div>
  )
}
