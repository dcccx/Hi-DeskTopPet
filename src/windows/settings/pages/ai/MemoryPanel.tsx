/**
 * AI 设置 → 记忆审查面板（A5，docs/05 §4.5 / §20）
 *
 * 浏览 / 新增 / 编辑 / 删除当前宠物记忆库（data.db 的 memories 表）里的条目；
 * 每轮对话开始前 localPi 会按当前消息检索相关记忆注入系统提示。
 */

import { useCallback, useEffect, useState } from 'react'
import { Pencil, Plus, RefreshCw, Search, Trash2 } from 'lucide-react'

import {
  describeError,
  getConfig,
  memoryAdd,
  memoryClear,
  memoryDelete,
  memoryList,
  memoryUpdate,
  patchConfig,
  type AiConfig,
  type MemoryRecord,
  type MemoryScope,
} from '@/core/api'
import { normalizeAiConfig } from '@/core/ai'
import {
  Alert,
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  LoadingBlock,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingGroup,
  Switch,
  Textarea,
} from '@/ui'

const SCOPE_OPTIONS: readonly { id: MemoryScope; label: string }[] = [
  { id: 'global', label: '全局' },
  { id: 'workspace', label: '工作区' },
  { id: 'session', label: '会话' },
]

function scopeLabel(scope: MemoryScope): string {
  return SCOPE_OPTIONS.find((item) => item.id === scope)?.label ?? scope
}

function scopeVariant(scope: MemoryScope): 'default' | 'neutral' | 'outline' {
  if (scope === 'global') return 'default'
  if (scope === 'workspace') return 'neutral'
  return 'outline'
}

function pad2(value: number): string {
  return String(value).padStart(2, '0')
}

function formatTime(ms: number): string {
  const d = new Date(ms)
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}

export function MemoryPanel() {
  const [items, setItems] = useState<MemoryRecord[]>([])
  const [loaded, setLoaded] = useState(false)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  const [scopeFilter, setScopeFilter] = useState<'all' | MemoryScope>('all')
  const [query, setQuery] = useState('')
  const [searchInput, setSearchInput] = useState('')

  const [newContent, setNewContent] = useState('')
  const [newScope, setNewScope] = useState<MemoryScope>('global')
  const [adding, setAdding] = useState(false)

  const [editingId, setEditingId] = useState<number | null>(null)
  const [editContent, setEditContent] = useState('')
  const [savingEdit, setSavingEdit] = useState(false)
  const [confirmDeleteId, setConfirmDeleteId] = useState<number | null>(null)
  const [clearOpen, setClearOpen] = useState(false)
  const [clearing, setClearing] = useState(false)
  /** 自动摘要抽取记忆开关（默认关闭） */
  const [autoSummary, setAutoSummary] = useState(false)
  const [autoSaving, setAutoSaving] = useState(false)
  const [memoryEnabled, setMemoryEnabled] = useState(true)

  // 搜索框输入防抖 250ms
  useEffect(() => {
    const timer = setTimeout(() => setQuery(searchInput.trim()), 250)
    return () => clearTimeout(timer)
  }, [searchInput])

  const refresh = useCallback(async () => {
    try {
      const list = await memoryList(scopeFilter === 'all' ? null : scopeFilter, query || null, 300)
      setItems(list)
      setError('')
    } catch (err) {
      setError(`读取记忆失败：${describeError(err)}`)
    } finally {
      setLoaded(true)
    }
  }, [scopeFilter, query])

  useEffect(() => {
    void refresh()
  }, [refresh])

  useEffect(() => {
    let alive = true
    void getConfig()
      .then((cfg) => {
        if (!alive) return
        const ai = normalizeAiConfig(cfg.ai)
        setAutoSummary(ai.autoMemorySummary === true)
        setMemoryEnabled(ai.agent.memoryEnabled !== false)
      })
      .catch(() => undefined)
    return () => {
      alive = false
    }
  }, [])

  const toggleAutoSummary = async (enabled: boolean): Promise<void> => {
    setAutoSaving(true)
    setError('')
    setHint('')
    try {
      const cfg = await getConfig()
      const next: AiConfig = normalizeAiConfig({ ...cfg.ai, autoMemorySummary: enabled })
      await patchConfig({ ai: next })
      setAutoSummary(enabled)
      setHint(
        enabled
          ? '已开启自动抽取记忆：每 4 轮成功回复后会额外调用一次轻量模型抽取值得记住的内容'
          : '已关闭自动抽取记忆',
      )
    } catch (err) {
      setError(describeError(err))
    } finally {
      setAutoSaving(false)
    }
  }

  const addMemory = async (): Promise<void> => {
    setError('')
    setHint('')
    setAdding(true)
    try {
      await memoryAdd(newContent, newScope)
      setNewContent('')
      setHint('已添加记忆：下一轮对话起会参与检索注入')
      await refresh()
    } catch (err) {
      setError(describeError(err))
    } finally {
      setAdding(false)
    }
  }

  const startEdit = (item: MemoryRecord): void => {
    setEditingId(item.id)
    setEditContent(item.content)
    setConfirmDeleteId(null)
    setError('')
  }

  const saveEdit = async (id: number): Promise<void> => {
    setSavingEdit(true)
    setError('')
    try {
      await memoryUpdate(id, editContent)
      setEditingId(null)
      setHint('记忆已更新')
      await refresh()
    } catch (err) {
      setError(describeError(err))
    } finally {
      setSavingEdit(false)
    }
  }

  const removeMemory = async (id: number): Promise<void> => {
    setError('')
    try {
      await memoryDelete(id)
      setConfirmDeleteId(null)
      setHint('记忆已删除')
      await refresh()
    } catch (err) {
      setError(describeError(err))
    }
  }

  const clearMemories = async (): Promise<void> => {
    setClearing(true)
    setError('')
    try {
      const removed = await memoryClear(scopeFilter === 'all' ? null : scopeFilter)
      setClearOpen(false)
      setConfirmDeleteId(null)
      setHint(`已清空 ${removed} 条记忆`)
      await refresh()
    } catch (err) {
      setError(describeError(err))
    } finally {
      setClearing(false)
    }
  }

  const clearTargetLabel =
    scopeFilter === 'all' ? '全部作用域' : `「${scopeLabel(scopeFilter)}」作用域`

  return (
    <div role="tabpanel" id="ai-panel-memory" aria-labelledby="ai-tab-memory">
      <SettingGroup
        title="长期记忆"
        description="Agent 记住的事都在这里：每轮对话开始前会按你的提问自动检索相关记忆注入系统提示；Agent 也能通过 memory_write 主动记录。记忆存在当前宠物的 data.db 里，按作用域区分（全局 / 工作区 / 会话）。"
      >
        <div
          data-memory-auto-summary
          className="mb-3 flex items-center justify-between gap-3 rounded-md border border-border bg-secondary/40 px-3 py-2"
        >
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <span className="text-[13px] font-medium text-foreground">自动抽取记忆</span>
              <Badge variant={autoSummary ? 'success' : 'outline'}>
                {autoSummary ? '已开启' : '已关闭'}
              </Badge>
              {!memoryEnabled && <Badge variant="warning">记忆总开关已关</Badge>}
            </div>
            <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
              开启后每 4 轮成功回复会用轻量模型从最近对话里抽取值得长期记住的事实 /
              偏好，写入当前宠物的「工作区」记忆（遵循每日预算，默认关闭以免额外消耗
              token）。也可以继续让 Agent 在对话里用 memory_write 主动记录。
            </p>
          </div>
          <Switch
            checked={autoSummary}
            disabled={autoSaving}
            onCheckedChange={(value) => void toggleAutoSummary(value)}
            aria-label="自动抽取记忆"
          />
        </div>
        {error && (
          <Alert variant="danger" className="mb-3">
            {error}
          </Alert>
        )}
        {hint && !error && (
          <Alert variant="success" className="mb-3">
            {hint}
          </Alert>
        )}

        {/* 新增记忆 */}
        <div className="mb-4 rounded-md border border-border bg-card p-3">
          <div className="mb-2 text-xs font-medium text-foreground">手动添加一条记忆</div>
          <Textarea
            aria-label="新记忆内容"
            value={newContent}
            onChange={(event) => setNewContent(event.target.value)}
            placeholder="例如：用户习惯在周五下午整理这周的待办；回答尽量简短"
            rows={2}
            maxLength={2000}
          />
          <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <span className="text-[11px] text-muted-foreground">作用域</span>
              <Select value={newScope} onValueChange={(v) => setNewScope(v as MemoryScope)}>
                <SelectTrigger className="h-7 w-[110px]" aria-label="新记忆作用域">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="global">全局</SelectItem>
                  <SelectItem value="workspace">工作区</SelectItem>
                </SelectContent>
              </Select>
              <span className="text-[11px] text-muted-foreground">
                （会话作用域的临时记忆由 Agent 自动记录）
              </span>
            </div>
            <Button
              size="sm"
              disabled={adding || !newContent.trim()}
              onClick={() => void addMemory()}
            >
              <Plus className="size-3.5" />
              {adding ? '添加中…' : '添加记忆'}
            </Button>
          </div>
        </div>

        {/* 筛选栏 */}
        <div className="mb-3 flex flex-wrap items-center gap-2">
          <div className="relative flex-1 min-w-[180px]">
            <Search className="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              aria-label="搜索记忆"
              value={searchInput}
              onChange={(event) => setSearchInput(event.target.value)}
              placeholder="按关键词搜索记忆内容"
              className="h-8 pl-7"
            />
          </div>
          <Select
            value={scopeFilter}
            onValueChange={(v) => setScopeFilter(v as 'all' | MemoryScope)}
          >
            <SelectTrigger className="h-8 w-[130px]" aria-label="按作用域筛选">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">全部作用域</SelectItem>
              {SCOPE_OPTIONS.map((option) => (
                <SelectItem key={option.id} value={option.id}>
                  {option.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Button variant="outline" size="sm" onClick={() => void refresh()}>
            <RefreshCw className="size-3.5" />
            刷新
          </Button>
          <Button
            variant="outline"
            size="sm"
            disabled={items.length === 0 && !loaded}
            onClick={() => setClearOpen(true)}
          >
            <Trash2 className="size-3.5 text-destructive" />
            清空
          </Button>
        </div>

        <div className="mb-2 px-1 text-[11px] text-muted-foreground">
          共 {items.length} 条{query ? `（搜索「${query}」）` : ''}
        </div>

        {!loaded ? (
          <LoadingBlock text="正在读取记忆…" />
        ) : items.length === 0 ? (
          <div className="rounded-md border border-dashed border-border px-3 py-6 text-center text-xs text-muted-foreground">
            {query || scopeFilter !== 'all'
              ? '没有符合条件的记忆，换个关键词或作用域试试。'
              : '还没有记忆。可以让 Agent 在聊天里用 memory_write 记录，或在上方手动添加。'}
          </div>
        ) : (
          <div className="space-y-2">
            {items.map((item) => (
              <div
                key={item.id}
                className="rounded-md border border-border bg-card p-3"
                data-memory-id={item.id}
              >
                {editingId === item.id ? (
                  <div className="space-y-2">
                    <Textarea
                      aria-label="编辑记忆内容"
                      value={editContent}
                      onChange={(event) => setEditContent(event.target.value)}
                      rows={3}
                      maxLength={2000}
                    />
                    <div className="flex items-center justify-between">
                      <Badge variant={scopeVariant(item.scope)}>{scopeLabel(item.scope)}</Badge>
                      <div className="flex items-center gap-1.5">
                        <Button
                          variant="outline"
                          size="sm"
                          onClick={() => setEditingId(null)}
                          disabled={savingEdit}
                        >
                          取消
                        </Button>
                        <Button
                          size="sm"
                          disabled={savingEdit || !editContent.trim()}
                          onClick={() => void saveEdit(item.id)}
                        >
                          {savingEdit ? '保存中…' : '保存修改'}
                        </Button>
                      </div>
                    </div>
                  </div>
                ) : (
                  <>
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Badge variant={scopeVariant(item.scope)}>{scopeLabel(item.scope)}</Badge>
                          <span className="text-[11px] text-muted-foreground">
                            更新于 {formatTime(item.updatedAt)}
                          </span>
                        </div>
                        <div className="mt-1.5 whitespace-pre-wrap break-words text-xs leading-relaxed text-foreground">
                          {item.content}
                        </div>
                      </div>
                      <div className="flex shrink-0 items-center gap-1">
                        {confirmDeleteId === item.id ? (
                          <>
                            <Button
                              variant="destructive"
                              size="sm"
                              onClick={() => void removeMemory(item.id)}
                            >
                              确认删除
                            </Button>
                            <Button
                              variant="ghost"
                              size="sm"
                              onClick={() => setConfirmDeleteId(null)}
                            >
                              取消
                            </Button>
                          </>
                        ) : (
                          <>
                            <Button
                              variant="ghost"
                              size="icon-sm"
                              onClick={() => startEdit(item)}
                              aria-label={`编辑记忆 ${item.id}`}
                            >
                              <Pencil className="size-3.5" />
                            </Button>
                            <Button
                              variant="ghost"
                              size="icon-sm"
                              onClick={() => setConfirmDeleteId(item.id)}
                              aria-label={`删除记忆 ${item.id}`}
                            >
                              <Trash2 className="size-3.5 text-destructive" />
                            </Button>
                          </>
                        )}
                      </div>
                    </div>
                  </>
                )}
              </div>
            ))}
          </div>
        )}
      </SettingGroup>

      <Dialog open={clearOpen} onOpenChange={setClearOpen}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>清空记忆</DialogTitle>
            <DialogDescription>
              将删除{clearTargetLabel}的记忆，删除后无法恢复。Agent 下次对话时就记不起这些内容了。
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="outline" onClick={() => setClearOpen(false)} disabled={clearing}>
              取消
            </Button>
            <Button variant="destructive" disabled={clearing} onClick={() => void clearMemories()}>
              {clearing ? '清空中…' : '确认清空'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
