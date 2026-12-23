import { useCallback, useEffect, useMemo, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { Trash2 } from 'lucide-react'

import {
  describeError,
  dockActions,
  dockAdd,
  dockGroups,
  dockIcon,
  dockList,
  dockRemove,
  dockRemoveGroup,
  dockRenameGroup,
  dockReorder,
  dockUpdate,
  widgetAdd,
  widgetList,
  widgetRemove,
  widgetSetVisible,
  type DockActionInfo,
  type DockItem,
  type DockKind,
  type WidgetInstance,
} from '@/core/api'
import { KIND_LABELS, glyphOf } from '@/widgets/builtin/dock-shared'
import {
  Alert,
  Badge,
  Button,
  Input,
  LoadingBlock,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingGroup,
  Switch,
} from '@/ui'
import { PageHeader, PageFooter } from '../parts'

const KIND_OPTIONS = KIND_LABELS

function kindLabel(kind: string): string {
  return KIND_OPTIONS.find(([id]) => id === kind)?.[1] ?? kind
}

export function DocksPage() {
  const [items, setItems] = useState<DockItem[]>([])
  const [groups, setGroups] = useState<string[]>(['默认'])
  const [actions, setActions] = useState<DockActionInfo[]>([])
  const [docks, setDocks] = useState<WidgetInstance[]>([])
  const [icons, setIcons] = useState<Record<string, string>>({})
  const [loaded, setLoaded] = useState(false)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  const [busy, setBusy] = useState(false)

  /* ---- 新增条目表单 ---- */
  const [newKind, setNewKind] = useState<DockKind>('app')
  const [newLabel, setNewLabel] = useState('')
  const [newTarget, setNewTarget] = useState('')
  const [newGroup, setNewGroup] = useState('默认')

  /* ---- 分组重命名 ---- */
  const [renaming, setRenaming] = useState<string | null>(null)
  const [renameDraft, setRenameDraft] = useState('')

  /* ---- 条目编辑弹窗（行内展开） ---- */
  const [editingId, setEditingId] = useState<string | null>(null)
  const [editLabel, setEditLabel] = useState('')
  const [editTarget, setEditTarget] = useState('')
  const [editGroup, setEditGroup] = useState('默认')

  const reload = useCallback(async () => {
    try {
      const [list, names, actionList, widgets] = await Promise.all([
        dockList(),
        dockGroups(),
        dockActions().catch(() => [] as DockActionInfo[]),
        widgetList().catch(() => [] as WidgetInstance[]),
      ])
      setItems(list)
      setGroups(names.length > 0 ? names : ['默认'])
      setActions(actionList)
      setDocks(widgets.filter((item) => item.kind === 'dock'))
      setError('')
    } catch (err) {
      setError(describeError(err))
    } finally {
      setLoaded(true)
    }
  }, [])

  useEffect(() => {
    void reload()
    const unlisten: (() => void)[] = []
    let alive = true
    for (const event of ['dock:changed', 'widget:changed']) {
      void listen(event, () => {
        if (alive) void reload()
      }).then((fn) => {
        if (alive) unlisten.push(fn)
        else fn()
      })
    }
    return () => {
      alive = false
      for (const fn of unlisten) fn()
    }
  }, [reload])

  // 给非网址条目取图标（取不到就显示首字母块）
  useEffect(() => {
    let alive = true
    for (const item of items) {
      if (item.kind === 'url' || item.kind === 'action') continue
      const key = `${item.id}|${item.target}`
      if (icons[key] !== undefined) continue
      void dockIcon(item.target)
        .then((path) => {
          if (alive) setIcons((prev) => ({ ...prev, [key]: path ? convertFileSrc(path) : '' }))
        })
        .catch(() => {
          if (alive) setIcons((prev) => ({ ...prev, [key]: '' }))
        })
    }
    return () => {
      alive = false
    }
  }, [items, icons])

  const grouped = useMemo(() => {
    const map = new Map<string, DockItem[]>()
    for (const group of groups) map.set(group, [])
    for (const item of items) {
      const key = groups.includes(item.groupName) ? item.groupName : '默认'
      if (!map.has(key)) map.set(key, [])
      map.get(key)!.push(item)
    }
    for (const list of map.values()) list.sort((a, b) => a.sort - b.sort)
    return map
  }, [groups, items])

  const actionLabel = useCallback(
    (id: string) => actions.find((item) => item.id === id)?.label ?? id,
    [actions],
  )

  const run = useCallback(
    async (task: () => Promise<unknown>, notice?: string): Promise<void> => {
      setBusy(true)
      setError('')
      setHint('')
      try {
        await task()
        if (notice) setHint(notice)
        await reload()
      } catch (err) {
        setError(describeError(err))
      } finally {
        setBusy(false)
      }
    },
    [reload],
  )

  const submitAdd = (): void => {
    const target = newTarget.trim()
    if (!target) {
      setError('请填写目标（程序 / 文件 / 目录路径、网址或选择内置动作）')
      return
    }
    const label =
      newLabel.trim() ||
      (newKind === 'action' ? actionLabel(target) : target.split(/[\\/]/).pop() || target)
    const group = newGroup || '默认'
    void run(
      () =>
        dockAdd({
          id: crypto.randomUUID(),
          label,
          kind: newKind,
          target,
          args: null,
          groupName: group,
          sort: 0,
          icon: null,
          hidden: false,
        }),
      `已添加「${label}」到分组「${group}」`,
    ).then(() => {
      setNewLabel('')
      setNewTarget('')
    })
  }

  const moveItem = (group: string, item: DockItem, delta: -1 | 1): void => {
    const list = [...(grouped.get(group) ?? [])]
    const index = list.findIndex((it) => it.id === item.id)
    const next = index + delta
    if (index < 0 || next < 0 || next >= list.length) return
    const [moved] = list.splice(index, 1)
    if (!moved) return
    list.splice(next, 0, moved)
    void run(() => dockReorder(list.map((it) => it.id)))
  }

  const startEdit = (item: DockItem): void => {
    setEditingId(item.id)
    setEditLabel(item.label)
    setEditTarget(item.target)
    setEditGroup(item.groupName)
    setError('')
    setHint('')
  }

  const saveEdit = (item: DockItem): void => {
    const label = editLabel.trim()
    const target = editTarget.trim()
    if (!label || !target) {
      setError('名称与目标不能为空')
      return
    }
    void run(async () => {
      await dockUpdate({ ...item, label, target, groupName: editGroup || '默认' })
      setEditingId(null)
    }, `已更新「${label}」`)
  }

  const renameGroup = (from: string): void => {
    const to = renameDraft.trim()
    if (!to || to === from) {
      setRenaming(null)
      return
    }
    void run(async () => {
      await dockRenameGroup(from, to)
      if (newGroup === from) setNewGroup(to)
      setRenaming(null)
    }, `分组已重命名为「${to}」`)
  }

  const removeGroup = (group: string): void => {
    if (group === '默认') return
    void run(() => dockRemoveGroup(group), `已删除分组「${group}」（组内条目并入「默认」）`).then(
      () => {
        if (newGroup === group) setNewGroup('默认')
      },
    )
  }

  return (
    <div className="settings-page" data-page="dock">
      <PageHeader
        title="快捷通道"
        description="管理桌面快捷通道坞的窗口与图标条目：按分组增删改、排序、隐藏，或添加新的坞窗口。改动即时生效并同步到桌面坞。"
      />
      {error && (
        <Alert variant="danger" className="mb-4">
          {error}
        </Alert>
      )}
      {hint && !error && (
        <Alert variant="success" className="mb-4">
          {hint}
        </Alert>
      )}

      <SettingGroup
        title="通道坞窗口"
        description="桌面上每个快捷通道坞都是一个独立小工具实例（最多 9 个）。这里可以切换显示 / 隐藏、新建或移除；右键桌面的坞还能调横向模式、列数、显示名称与贴住宠物。托盘「显示快捷通道」会整体显示 / 隐藏全部坞。"
      >
        {docks.length === 0 ? (
          <div className="flex items-center justify-between gap-3 rounded-md border border-dashed border-border px-3 py-3 text-xs text-muted-foreground">
            <span>桌面上还没有快捷通道坞</span>
            <Button
              size="sm"
              disabled={busy}
              onClick={() => void run(() => widgetAdd({ kind: 'dock' }), '已添加一个快捷通道坞')}
            >
              添加一个坞窗口
            </Button>
          </div>
        ) : (
          <div className="space-y-1">
            {docks.map((dock, index) => (
              <div
                key={dock.id}
                data-dock-window={dock.id}
                className="flex items-center justify-between gap-3 border-t border-border py-2 first:border-t-0"
              >
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[13px] font-medium text-foreground">
                      {dock.title} #{index + 1}
                    </span>
                    <Badge variant={dock.visible ? 'success' : 'outline'}>
                      {dock.visible ? '显示中' : '已隐藏'}
                    </Badge>
                    <Badge variant="neutral">{dock.id}</Badge>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-2">
                  <Switch
                    checked={dock.visible}
                    disabled={busy}
                    aria-label={`显示 ${dock.title} #${index + 1}`}
                    onCheckedChange={(value) => void run(() => widgetSetVisible(dock.id, value))}
                  />
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={busy}
                    onClick={() => void run(() => widgetRemove(dock.id), '已移除一个通道坞窗口')}
                  >
                    <Trash2 />
                    移除
                  </Button>
                </div>
              </div>
            ))}
            <div className="pt-1">
              <Button
                variant="outline"
                size="sm"
                disabled={busy || docks.length >= 9}
                onClick={() => void run(() => widgetAdd({ kind: 'dock' }), '已添加一个快捷通道坞')}
              >
                添加一个坞窗口
              </Button>
            </div>
          </div>
        )}
      </SettingGroup>

      <SettingGroup
        title="添加通道条目"
        description="向某个分组新增一个图标：应用 / 文件 / 目录填本机绝对路径，网址以 https:// 开头，内置动作由宿主执行（打开设置、切换皮肤等）。"
      >
        <div className="grid gap-2 sm:grid-cols-2">
          <div className="space-y-1">
            <span className="text-[11px] text-muted-foreground">类型</span>
            <Select value={newKind} onValueChange={(value) => setNewKind(value as DockKind)}>
              <SelectTrigger aria-label="通道类型">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {KIND_OPTIONS.map(([id, label]) => (
                  <SelectItem key={id} value={id}>
                    {label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          <div className="space-y-1">
            <span className="text-[11px] text-muted-foreground">分组</span>
            <Select value={newGroup} onValueChange={setNewGroup}>
              <SelectTrigger aria-label="目标分组">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {groups.map((group) => (
                  <SelectItem key={group} value={group}>
                    {group}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          <div className="space-y-1">
            <span className="text-[11px] text-muted-foreground">
              名称（留空自动取文件名 / 动作名）
            </span>
            <Input
              aria-label="通道名称"
              value={newLabel}
              placeholder="例如：浏览器"
              onChange={(event) => setNewLabel(event.target.value)}
            />
          </div>
          {newKind === 'action' ? (
            <div className="space-y-1">
              <span className="text-[11px] text-muted-foreground">内置动作</span>
              <Select value={newTarget} onValueChange={setNewTarget}>
                <SelectTrigger aria-label="内置动作">
                  <SelectValue placeholder="选择内置动作…" />
                </SelectTrigger>
                <SelectContent>
                  {actions.map((action) => (
                    <SelectItem key={action.id} value={action.id}>
                      {action.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          ) : (
            <div className="space-y-1">
              <span className="text-[11px] text-muted-foreground">
                {newKind === 'url' ? '网址' : '绝对路径'}
              </span>
              <Input
                aria-label="通道目标"
                value={newTarget}
                placeholder={
                  newKind === 'url'
                    ? 'https://example.com'
                    : newKind === 'app'
                      ? 'C:/Windows/System32/notepad.exe'
                      : newKind === 'folder'
                        ? 'D:/Projects'
                        : 'D:/notes/readme.md'
                }
                onChange={(event) => setNewTarget(event.target.value)}
              />
            </div>
          )}
        </div>
        <div className="mt-2">
          <Button size="sm" disabled={busy} onClick={submitAdd}>
            添加条目
          </Button>
        </div>
      </SettingGroup>

      {!loaded ? (
        <LoadingBlock text="读取快捷通道…" />
      ) : (
        groups.map((group) => {
          const list = grouped.get(group) ?? []
          return (
            <SettingGroup
              key={group}
              title={
                renaming === group ? (
                  <span className="flex items-center gap-1.5">
                    <Input
                      aria-label="分组新名称"
                      className="h-7 w-[160px]"
                      value={renameDraft}
                      onChange={(event) => setRenameDraft(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === 'Enter') renameGroup(group)
                        if (event.key === 'Escape') setRenaming(null)
                      }}
                    />
                    <Button size="sm" onClick={() => renameGroup(group)}>
                      保存
                    </Button>
                    <Button variant="ghost" size="sm" onClick={() => setRenaming(null)}>
                      取消
                    </Button>
                  </span>
                ) : (
                  <span className="flex items-center gap-2" data-dock-group={group}>
                    {group}
                    <Badge variant="neutral">{list.length} 项</Badge>
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={busy}
                      onClick={() => {
                        setRenaming(group)
                        setRenameDraft(group)
                      }}
                    >
                      重命名
                    </Button>
                    {group !== '默认' && (
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={busy}
                        onClick={() => removeGroup(group)}
                      >
                        删除分组
                      </Button>
                    )}
                  </span>
                )
              }
              description="条目顺序即坞中显示顺序；删除条目可随时重新添加。"
            >
              {list.length === 0 ? (
                <div className="rounded-md border border-dashed border-border px-3 py-3 text-center text-[11px] text-muted-foreground">
                  这个分组还没有条目
                </div>
              ) : (
                <div className="space-y-1">
                  {list.map((item, index) => {
                    const editing = editingId === item.id
                    const iconUrl = icons[`${item.id}|${item.target}`]
                    return (
                      <div
                        key={item.id}
                        data-dock-item={item.id}
                        className="border-t border-border py-2 first:border-t-0"
                      >
                        <div className="flex items-center gap-2.5">
                          <div className="flex size-8 shrink-0 items-center justify-center overflow-hidden rounded-md border border-border bg-secondary/60 text-xs font-semibold text-foreground">
                            {iconUrl ? (
                              <img className="size-5 object-contain" src={iconUrl} alt="" />
                            ) : (
                              glyphOf(item.label, item.target)
                            )}
                          </div>
                          <div className="min-w-0 flex-1">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="truncate text-[13px] font-medium text-foreground">
                                {item.label}
                              </span>
                              <Badge variant="outline">{kindLabel(item.kind)}</Badge>
                              {item.hidden && <Badge variant="warning">已隐藏</Badge>}
                            </div>
                            <p className="truncate text-[11px] text-muted-foreground">
                              {item.kind === 'action' ? actionLabel(item.target) : item.target}
                            </p>
                          </div>
                          <div className="flex shrink-0 items-center gap-0.5">
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={busy || index === 0}
                              aria-label={`上移 ${item.label}`}
                              onClick={() => moveItem(group, item, -1)}
                            >
                              ↑
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={busy || index === list.length - 1}
                              aria-label={`下移 ${item.label}`}
                              onClick={() => moveItem(group, item, 1)}
                            >
                              ↓
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={busy}
                              onClick={() => (editing ? setEditingId(null) : startEdit(item))}
                            >
                              {editing ? '取消' : '编辑'}
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={busy}
                              onClick={() =>
                                void run(
                                  () => dockUpdate({ ...item, hidden: !item.hidden }),
                                  item.hidden
                                    ? `已显示「${item.label}」`
                                    : `已隐藏「${item.label}」`,
                                )
                              }
                            >
                              {item.hidden ? '显示' : '隐藏'}
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              disabled={busy}
                              aria-label={`删除 ${item.label}`}
                              onClick={() =>
                                void run(() => dockRemove(item.id), `已删除「${item.label}」`)
                              }
                            >
                              <Trash2 />
                            </Button>
                          </div>
                        </div>
                        {editing && (
                          <div className="mt-2 grid gap-2 rounded-md border border-border bg-secondary/40 p-2 sm:grid-cols-3">
                            <div className="space-y-1">
                              <span className="text-[11px] text-muted-foreground">名称</span>
                              <Input
                                aria-label="编辑名称"
                                value={editLabel}
                                onChange={(event) => setEditLabel(event.target.value)}
                              />
                            </div>
                            <div className="space-y-1">
                              <span className="text-[11px] text-muted-foreground">
                                {item.kind === 'action' ? '内置动作' : '目标'}
                              </span>
                              {item.kind === 'action' ? (
                                <Select value={editTarget} onValueChange={setEditTarget}>
                                  <SelectTrigger aria-label="编辑内置动作">
                                    <SelectValue />
                                  </SelectTrigger>
                                  <SelectContent>
                                    {actions.map((action) => (
                                      <SelectItem key={action.id} value={action.id}>
                                        {action.label}
                                      </SelectItem>
                                    ))}
                                  </SelectContent>
                                </Select>
                              ) : (
                                <Input
                                  aria-label="编辑目标"
                                  value={editTarget}
                                  onChange={(event) => setEditTarget(event.target.value)}
                                />
                              )}
                            </div>
                            <div className="space-y-1">
                              <span className="text-[11px] text-muted-foreground">所在分组</span>
                              <Select value={editGroup} onValueChange={setEditGroup}>
                                <SelectTrigger aria-label="编辑分组">
                                  <SelectValue />
                                </SelectTrigger>
                                <SelectContent>
                                  {groups.map((name) => (
                                    <SelectItem key={name} value={name}>
                                      {name}
                                    </SelectItem>
                                  ))}
                                </SelectContent>
                              </Select>
                            </div>
                            <div className="sm:col-span-3">
                              <Button size="sm" disabled={busy} onClick={() => saveEdit(item)}>
                                保存修改
                              </Button>
                            </div>
                          </div>
                        )}
                      </div>
                    )
                  })}
                </div>
              )}
            </SettingGroup>
          )
        })
      )}

      <PageFooter
        items={['刷新快捷通道列表']}
        notice="快捷通道条目保存在本机；分组与排序改动会立即同步到桌面上的坞。"
        onReset={async () => {
          setRenaming(null)
          setEditingId(null)
          setError('')
          setHint('')
          await reload()
          setHint('列表已刷新')
        }}
      />
    </div>
  )
}
