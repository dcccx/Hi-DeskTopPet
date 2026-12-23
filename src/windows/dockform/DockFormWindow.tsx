import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

import {
  describeError,
  dockActions,
  dockAdd,
  dockFormClose,
  dockFormFit,
  dockGroups,
  dockList,
  dockRemoveGroup,
  dockRenameGroup,
  dockUpdate,
  pickDirectory,
  pickFile,
  type DockActionInfo,
  type DockItem,
  type DockKind,
} from '@/core/api'
import { resolveDockFormArgs } from '@/core/windows/role'
import {
  KIND_LABELS,
  basename,
  canSubmit,
  defaultLabel,
  emptyDraft,
  normalizeTarget,
  type DockDraft,
} from '@/widgets/builtin/dock-shared'
import './dockform.css'

/**
 * 快捷通道的表单浮窗（`dock-form-<坞 id>`）
 *
 * **为什么是独立窗口**：坞的窗口宽度就是内容宽度 —— 单列 56、四列 200、带名称再加 16。
 * 第 4 步把「添加 / 编辑 / 分组」表单留在坞里，结果就是控件纵向堆叠、下边缘被窗口裁掉
 * （实测 56×148 的坞里只剩「应用 / Steam / C:/Use…」三行半截控件，图标列表被完全挤没）。
 * 这跟右键菜单必须走原生菜单是同一个约束：**坞的宽度是稀缺资源，任何横向展开的 UI
 * 都不能放在坞的窗口里**。
 *
 * 三种模式共用一套骨架（标题 / 字段 / 底部按钮），差别只在字段与提交动作。
 * 提交后自己关窗；坞那边收到 `dock:changed` 会重新拉列表，不需要额外同步。
 */
export function DockFormWindow() {
  const args = useMemo(() => resolveDockFormArgs(window.location.search), [])

  const [groups, setGroups] = useState<string[]>(['默认'])
  const [actions, setActions] = useState<DockActionInfo[]>([])
  const [draft, setDraft] = useState<DockDraft>(() => emptyDraft('app'))
  const [editing, setEditing] = useState<DockItem | null>(null)
  const [groupName, setGroupName] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  /** 删除分组要两次点击：一次误触就把整组并走，代价太大 */
  const [confirmDrop, setConfirmDrop] = useState(false)

  const cardRef = useRef<HTMLDivElement>(null)
  const lastHeight = useRef(0)

  const close = useCallback(() => {
    if (!args) return
    void dockFormClose(args.dockId).catch(() => {})
  }, [args])

  /* 取上下文：分组列表 + 编辑目标 + 当前组 */
  const missing = useRef(false)
  useEffect(() => {
    if (!args || missing.current) return
    missing.current = true
    const params = new URLSearchParams(window.location.search)
    const currentGroup = params.get('group') ?? '默认'
    setGroupName(currentGroup)

    void (async () => {
      try {
        const [list, names, actionList] = await Promise.all([
          dockList(),
          dockGroups(),
          dockActions().catch(() => [] as DockActionInfo[]),
        ])
        setGroups(names)
        setActions(actionList)
        if (args.mode === 'edit') {
          const target = list.find((item) => item.id === args.itemId)
          if (target) {
            setEditing({ ...target })
            setDraft({ kind: target.kind, target: target.target, label: target.label })
          } else {
            setError('这一项已经不在了')
          }
        }
      } catch (err) {
        setError(describeError(err))
      }
    })()
  }, [args])

  /* 高度跟着内容走：窗口写死高度会在底部留一块透明区，而透明区照样挡鼠标 */
  useEffect(() => {
    const el = cardRef.current
    if (!el || !args) return
    const report = (): void => {
      const want = Math.ceil(el.offsetHeight) + 2
      if (want <= 0 || want === lastHeight.current) return
      lastHeight.current = want
      void dockFormFit(args.dockId, want).catch(() => {})
    }
    const observer = new ResizeObserver(report)
    observer.observe(el)
    report()
    return () => observer.disconnect()
  }, [args])

  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault()
        close()
      }
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [close])

  const browse = async (kind: DockKind): Promise<void> => {
    try {
      if (kind === 'action') {
        setDraft((prev) => ({
          ...prev,
          kind,
          target: prev.kind === 'action' ? prev.target : '',
          label: prev.kind === 'action' ? prev.label : '',
        }))
        return
      }
      setDraft((prev) => ({
        ...prev,
        kind,
        target: prev.kind === 'action' ? '' : prev.target,
        label: prev.kind === 'action' ? '' : prev.label,
      }))
      if (kind === 'folder') {
        const dir = await pickDirectory('选择文件夹')
        if (dir)
          setDraft((prev) => ({ ...prev, kind, target: dir, label: prev.label || basename(dir) }))
        return
      }
      const file = await pickFile(
        kind === 'app' ? '选择要启动的程序' : '选择文件',
        kind === 'app' ? [{ name: '程序', extensions: ['exe', 'bat', 'cmd', 'lnk'] }] : undefined,
      )
      if (file) {
        setDraft((prev) => ({ ...prev, kind, target: file, label: prev.label || basename(file) }))
      }
    } catch (err) {
      setError(describeError(err))
    }
  }

  const submit = (): void => {
    if (!args || busy) return
    setBusy(true)
    setError('')

    const finish = (): void => {
      setBusy(false)
      close()
    }
    const fail = (err: unknown): void => {
      setBusy(false)
      setError(describeError(err))
    }

    if (args.mode === 'group') {
      const next = groupName.trim()
      const from = new URLSearchParams(window.location.search).get('group') ?? '默认'
      if (!next || next === from) {
        close()
        return
      }
      void dockRenameGroup(from, next).then(finish).catch(fail)
      return
    }

    const target = normalizeTarget(draft.kind, draft.target)
    if (!canSubmit({ ...draft, target })) {
      setBusy(false)
      setError(
        draft.kind === 'url'
          ? '网址要以 http:// 或 https:// 开头'
          : draft.kind === 'action'
            ? '还没选择内置动作'
            : '还没选目标',
      )
      return
    }
    const actionInfo = actions.find((item) => item.id === target)
    const label =
      draft.label.trim() ||
      (draft.kind === 'action' ? (actionInfo?.label ?? target) : defaultLabel(draft.kind, target))

    if (args.mode === 'edit') {
      if (!editing) {
        setBusy(false)
        return
      }
      void dockUpdate({ ...editing, target, label })
        .then(finish)
        .catch(fail)
      return
    }

    const group = (editing?.groupName ?? groupName.trim()) || '默认'
    const item: DockItem = {
      id: crypto.randomUUID(),
      label,
      kind: draft.kind,
      target,
      args: null,
      groupName: group,
      sort: 0,
      icon: null,
      hidden: false,
    }
    void dockAdd(item).then(finish).catch(fail)
  }

  const dropGroup = (): void => {
    if (!args) return
    const from = new URLSearchParams(window.location.search).get('group') ?? '默认'
    if (from === '默认') return
    if (!confirmDrop) {
      setConfirmDrop(true)
      return
    }
    setBusy(true)
    void dockRemoveGroup(from)
      .then(() => {
        setBusy(false)
        close()
      })
      .catch((err) => {
        setBusy(false)
        setError(describeError(err))
      })
  }

  if (!args) {
    return <div className="df-card">表单参数不完整</div>
  }

  const title =
    args.mode === 'add'
      ? '添加快捷方式'
      : args.mode === 'edit'
        ? `编辑「${editing?.label ?? ''}」`
        : '分组管理'

  return (
    <div className="df-card" ref={cardRef}>
      <div className="df-head">
        <span className="df-title">{title}</span>
        <button type="button" className="df-x" onClick={close} aria-label="关闭">
          ×
        </button>
      </div>

      {args.mode !== 'group' && (
        <>
          <div className="df-kinds">
            {KIND_LABELS.map(([kind, label]) => (
              <button
                key={kind}
                type="button"
                className={draft.kind === kind ? 'df-kind df-kind-on' : 'df-kind'}
                // 编辑已存在的条目时不换类型：kind 决定了后端怎么启动它，
                // 从「应用」改成「网址」等于换一项，走删除重加更清楚
                disabled={args.mode === 'edit'}
                onClick={() => void browse(kind)}
              >
                {label}
              </button>
            ))}
          </div>

          {draft.kind === 'action' ? (
            <select
              className="df-input"
              aria-label="内置动作"
              value={draft.target}
              onChange={(event) => {
                const id = event.target.value
                const info = actions.find((item) => item.id === id)
                setDraft((prev) => {
                  const keepLabel =
                    prev.label.trim() && !actions.some((item) => item.label === prev.label.trim())
                  return {
                    ...prev,
                    target: id,
                    label: keepLabel ? prev.label : (info?.label ?? ''),
                  }
                })
              }}
            >
              <option value="">选择内置动作…</option>
              {actions.map((action) => (
                <option key={action.id} value={action.id}>
                  {action.label}
                </option>
              ))}
            </select>
          ) : draft.kind === 'url' ? (
            <input
              className="df-input"
              type="url"
              inputMode="url"
              spellCheck={false}
              autoFocus
              aria-label="网址"
              placeholder="example.com"
              value={draft.target}
              onChange={(event) => setDraft({ ...draft, target: event.target.value })}
              onKeyDown={(event) => {
                if (event.key === 'Enter') submit()
              }}
            />
          ) : (
            <button type="button" className="df-pick" onClick={() => void browse(draft.kind)}>
              {draft.target ? (
                <>
                  <span className="df-pick-name">{basename(draft.target) || draft.target}</span>
                  <span className="df-pick-hint">点击重选</span>
                </>
              ) : (
                <span className="df-pick-hint">
                  选择{draft.kind === 'folder' ? '文件夹' : '文件'}…
                </span>
              )}
            </button>
          )}

          <label className="df-field">
            <span className="df-label">名称</span>
            <input
              className="df-input"
              maxLength={40}
              placeholder={draft.target ? basename(draft.target) : '可留空'}
              value={draft.label}
              onChange={(event) => setDraft({ ...draft, label: event.target.value })}
              onKeyDown={(event) => {
                if (event.key === 'Enter') submit()
              }}
            />
          </label>

          <label className="df-field">
            <span className="df-label">分组</span>
            <select
              className="df-input"
              value={editing ? editing.groupName : groupName}
              onChange={(event) => {
                if (editing) setEditing({ ...editing, groupName: event.target.value })
                else setGroupName(event.target.value)
              }}
            >
              {[...new Set([groupName, ...groups])].filter(Boolean).map((name) => (
                <option key={name} value={name}>
                  {name}
                </option>
              ))}
            </select>
          </label>
        </>
      )}

      {args.mode === 'group' && (
        <>
          <label className="df-field">
            <span className="df-label">组名</span>
            <input
              className="df-input"
              maxLength={20}
              autoFocus
              placeholder="分组名"
              value={groupName}
              onChange={(event) => setGroupName(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === 'Enter') submit()
              }}
            />
          </label>
          <p className="df-note">改名后，这一组的所有图标一起换到新名下。</p>
        </>
      )}

      {error && <div className="df-error">{error}</div>}

      <div className="df-actions">
        {args.mode === 'group' && (
          <button
            type="button"
            className={confirmDrop ? 'df-btn df-btn-danger df-btn-armed' : 'df-btn df-btn-danger'}
            disabled={busy || groupName.trim() === '默认'}
            onClick={dropGroup}
            title={
              groupName.trim() === '默认'
                ? '「默认」分组不能删除'
                : '图标会并入「默认」，不会被删掉'
            }
          >
            {confirmDrop ? '确认删除组' : '删除分组'}
          </button>
        )}
        <span className="df-grow" />
        <button type="button" className="df-btn" onClick={close} disabled={busy}>
          取消
        </button>
        <button type="button" className="df-btn df-btn-primary" onClick={submit} disabled={busy}>
          {args.mode === 'group' ? '保存' : args.mode === 'edit' ? '保存' : '添加'}
        </button>
      </div>
    </div>
  )
}
