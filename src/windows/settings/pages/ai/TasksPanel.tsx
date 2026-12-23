/**
 * AI 设置 → 定时任务面板（A5，docs/05 §20）
 *
 * 任务属于当前宠物：触发器支持 cron / interval / event / manual；
 * 到点由后端调度线程广播，宠物窗口里的任务运行器静默用只读工具执行并汇报。
 */

import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { Clock, Pencil, Play, Plus, RefreshCw, Trash2 } from 'lucide-react'

import {
  describeError,
  getConfig,
  taskCreate,
  taskDelete,
  taskList,
  taskRunNow,
  taskRuns,
  taskSetEnabled,
  taskUpdate,
  type AiProfile,
  type ScheduledTask,
  type TaskInput,
  type TaskRunInfo,
  type TaskTriggerType,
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

const TRIGGER_OPTIONS: readonly {
  id: TaskTriggerType
  label: string
  hint: string
  defaultSchedule: string
  placeholder: string
}[] = [
  {
    id: 'cron',
    label: '定时（cron）',
    hint: '5 字段本地时间：分 时 日 月 周。例如 0 9 * * 1-5 表示工作日 9:00；*/30 * * * * 表示每 30 分钟。',
    defaultSchedule: '0 9 * * *',
    placeholder: '0 9 * * *',
  },
  {
    id: 'interval',
    label: '间隔（秒）',
    hint: '每隔多少秒触发一次（60–2592000，即 1 分钟到 30 天）。每次触发后重新计时。',
    defaultSchedule: '3600',
    placeholder: '3600',
  },
  {
    id: 'event',
    label: '事件触发',
    hint: '内置事件：startup（启动约 8 秒后）、daily（本地日期变更）、widget:pomodoro:finished（番茄钟阶段结束）、widget:todo:completed（完成一条待办）；也可以填自定义事件名（小写字母开头）。',
    defaultSchedule: 'startup',
    placeholder: 'startup',
  },
  {
    id: 'manual',
    label: '仅手动',
    hint: '不自动触发，只在列表里点「立即运行」时执行。',
    defaultSchedule: '',
    placeholder: '',
  },
]

interface TaskFormState {
  id: string | null
  name: string
  prompt: string
  trigger: TaskTriggerType
  schedule: string
  silent: boolean
  enabled: boolean
  /** 执行连接 id（空串 = 跟随宠物绑定 / 全局默认连接） */
  profileId: string
}

const EMPTY_FORM: TaskFormState = {
  id: null,
  name: '',
  prompt: '',
  trigger: 'cron',
  schedule: '0 9 * * *',
  silent: false,
  enabled: true,
  profileId: '',
}

function pad2(value: number): string {
  return String(value).padStart(2, '0')
}

function formatTime(ms: number | null): string {
  if (!ms) return '—'
  const d = new Date(ms)
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}

function describeInterval(secs: number): string {
  if (!Number.isFinite(secs) || secs <= 0) return `${secs} 秒`
  if (secs % 86400 === 0) return `每 ${secs / 86400} 天`
  if (secs % 3600 === 0) return `每 ${secs / 3600} 小时`
  if (secs % 60 === 0) return `每 ${secs / 60} 分钟`
  return `每 ${secs} 秒`
}

function describeSchedule(task: Pick<ScheduledTask, 'trigger' | 'schedule'>): string {
  switch (task.trigger) {
    case 'cron':
      return `cron：${task.schedule}`
    case 'interval':
      return describeInterval(Number(task.schedule))
    case 'event':
      return `事件：${task.schedule}`
    default:
      return '仅手动'
  }
}

function statusBadge(task: Pick<ScheduledTask, 'lastStatus'>) {
  switch (task.lastStatus) {
    case 'ok':
      return <Badge variant="success">上次成功</Badge>
    case 'error':
      return <Badge variant="danger">上次失败</Badge>
    case 'skipped':
      return <Badge variant="warning">上次跳过</Badge>
    case 'running':
      return <Badge variant="default">运行中…</Badge>
    default:
      return <Badge variant="outline">尚未运行</Badge>
  }
}

function runStatusBadge(status: string) {
  if (status === 'ok') return <Badge variant="success">完成</Badge>
  if (status === 'error') return <Badge variant="danger">失败</Badge>
  return <Badge variant="warning">已跳过</Badge>
}

export function TasksPanel() {
  const [tasks, setTasks] = useState<ScheduledTask[]>([])
  const [runs, setRuns] = useState<TaskRunInfo[]>([])
  const [loaded, setLoaded] = useState(false)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  const [busyId, setBusyId] = useState<string | null>(null)
  const [formOpen, setFormOpen] = useState(false)
  const [form, setForm] = useState<TaskFormState>(EMPTY_FORM)
  const [formError, setFormError] = useState('')
  const [saving, setSaving] = useState(false)
  const [profiles, setProfiles] = useState<AiProfile[]>([])

  const refresh = useCallback(async () => {
    try {
      const [list, runList, cfg] = await Promise.all([
        taskList(),
        taskRuns(null, 30),
        getConfig().catch(() => null),
      ])
      setTasks(list)
      setRuns(runList)
      if (cfg) setProfiles(normalizeAiConfig(cfg.ai).profiles)
      setError('')
    } catch (err) {
      setError(`读取定时任务失败：${describeError(err)}`)
    } finally {
      setLoaded(true)
    }
  }, [])

  useEffect(() => {
    void refresh()
    let alive = true
    let unlistenReported: (() => void) | undefined
    let unlistenConfig: (() => void) | undefined
    const reload = (): void => {
      void refresh()
    }
    void listen('task:reported', reload).then((fn) => {
      if (alive) unlistenReported = fn
      else fn()
    })
    // 切换皮肤 / 宠物后任务列表随之变化
    void listen('config:changed', reload).then((fn) => {
      if (alive) unlistenConfig = fn
      else fn()
    })
    return () => {
      alive = false
      unlistenReported?.()
      unlistenConfig?.()
    }
  }, [refresh])

  const openCreate = (): void => {
    setForm(EMPTY_FORM)
    setFormError('')
    setFormOpen(true)
  }

  const openEdit = (task: ScheduledTask): void => {
    setForm({
      id: task.id,
      name: task.name,
      prompt: task.prompt,
      trigger: task.trigger,
      schedule: task.schedule,
      silent: task.silent,
      enabled: task.enabled,
      profileId: task.profileId ?? '',
    })
    setFormError('')
    setFormOpen(true)
  }

  const changeTrigger = (trigger: TaskTriggerType): void => {
    const option = TRIGGER_OPTIONS.find((item) => item.id === trigger)
    setForm((prev) => ({
      ...prev,
      trigger,
      schedule: option?.defaultSchedule ?? '',
    }))
  }

  const submitForm = async (): Promise<void> => {
    const input: TaskInput = {
      name: form.name,
      prompt: form.prompt,
      trigger: form.trigger,
      schedule: form.trigger === 'manual' ? '' : form.schedule,
      enabled: form.enabled,
      silent: form.silent,
      profileId: form.profileId || null,
    }
    setSaving(true)
    setFormError('')
    try {
      if (form.id) {
        await taskUpdate(form.id, input)
        setHint('任务已更新')
      } else {
        await taskCreate(input)
        setHint('任务已创建')
      }
      setFormOpen(false)
      await refresh()
    } catch (err) {
      setFormError(describeError(err))
    } finally {
      setSaving(false)
    }
  }

  const toggleEnabled = async (task: ScheduledTask, enabled: boolean): Promise<void> => {
    setError('')
    try {
      await taskSetEnabled(task.id, enabled)
      await refresh()
    } catch (err) {
      setError(describeError(err))
    }
  }

  const runNow = async (task: ScheduledTask): Promise<void> => {
    setError('')
    setHint('')
    setBusyId(task.id)
    try {
      await taskRunNow(task.id)
      setHint(`已触发「${task.name}」：完成后会在这里显示运行结果`)
      await refresh()
    } catch (err) {
      setError(describeError(err))
    } finally {
      setBusyId(null)
    }
  }

  const removeTask = async (task: ScheduledTask): Promise<void> => {
    setError('')
    try {
      await taskDelete(task.id)
      setHint(`已删除任务「${task.name}」`)
      await refresh()
    } catch (err) {
      setError(describeError(err))
    }
  }

  const currentTrigger = TRIGGER_OPTIONS.find((item) => item.id === form.trigger)!

  return (
    <div role="tabpanel" id="ai-panel-tasks" aria-labelledby="ai-tab-tasks">
      <SettingGroup
        title="定时任务"
        description="到点后由桌宠在后台静默执行，完成后用人格口吻汇报（或在静默模式下只更新托盘提示）。任务只使用只读工具（查时间 / 系统状态 / 文件只读 / 记忆搜索），写操作与联网会被拒绝；任务按当前宠物分别保存。"
      >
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

        <div className="mb-3 flex flex-wrap items-center justify-between gap-2 px-1">
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <Clock className="size-3.5" />共 {tasks.length} 个任务
          </div>
          <div className="flex items-center gap-2">
            <Button variant="outline" size="sm" onClick={() => void refresh()}>
              <RefreshCw className="size-3.5" />
              刷新
            </Button>
            <Button size="sm" onClick={openCreate}>
              <Plus className="size-3.5" />
              新建任务
            </Button>
          </div>
        </div>

        {!loaded ? (
          <LoadingBlock text="正在读取定时任务…" />
        ) : tasks.length === 0 ? (
          <div className="rounded-md border border-dashed border-border px-3 py-6 text-center text-xs text-muted-foreground">
            还没有定时任务。点「新建任务」创建一个，例如每天早上 9 点汇报天气与待办（提示：需要先在
            Agent 模式里配置好可用的 AI）。
          </div>
        ) : (
          <div className="space-y-2">
            {tasks.map((task) => (
              <div
                key={task.id}
                className="rounded-md border border-border bg-card p-3"
                data-task-id={task.id}
              >
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="truncate text-sm font-medium text-foreground">
                        {task.name}
                      </span>
                      {statusBadge(task)}
                      {task.silent && <Badge variant="neutral">静默</Badge>}
                      {task.profileId && (
                        <Badge variant="default">
                          连接：
                          {profiles.find((item) => item.id === task.profileId)?.name ??
                            task.profileId}
                        </Badge>
                      )}
                      {!task.enabled && <Badge variant="outline">已关闭</Badge>}
                    </div>
                    <div className="mt-1 text-[11px] leading-relaxed text-muted-foreground">
                      {describeSchedule(task)}
                      {' · '}
                      {task.trigger === 'event' || task.trigger === 'manual'
                        ? '无固定下次时间'
                        : `下次：${formatTime(task.nextRunAt)}`}
                      {task.lastRunAt ? ` · 上次：${formatTime(task.lastRunAt)}` : ''}
                    </div>
                    <div className="mt-1 line-clamp-2 text-xs text-foreground/80">
                      {task.prompt}
                    </div>
                    {task.lastSummary && (
                      <div className="mt-1 line-clamp-2 rounded bg-secondary/50 px-2 py-1 text-[11px] text-muted-foreground">
                        最近结果：{task.lastSummary}
                      </div>
                    )}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <Switch
                      checked={task.enabled}
                      onCheckedChange={(value) => void toggleEnabled(task, value)}
                      aria-label={`启用任务 ${task.name}`}
                    />
                    <Button
                      variant="outline"
                      size="sm"
                      disabled={busyId === task.id || task.lastStatus === 'running'}
                      onClick={() => void runNow(task)}
                      aria-label={`立即运行 ${task.name}`}
                    >
                      <Play className="size-3.5" />
                      立即运行
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      onClick={() => openEdit(task)}
                      aria-label={`编辑 ${task.name}`}
                    >
                      <Pencil className="size-3.5" />
                    </Button>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      onClick={() => void removeTask(task)}
                      aria-label={`删除 ${task.name}`}
                    >
                      <Trash2 className="size-3.5 text-destructive" />
                    </Button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}

        <div className="mt-5 px-1 text-xs font-medium text-foreground">最近运行记录</div>
        {runs.length === 0 ? (
          <div className="mt-2 rounded-md border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground">
            还没有运行记录。
          </div>
        ) : (
          <div className="mt-2 space-y-1.5">
            {runs.map((run) => (
              <div key={run.id} className="rounded-md border border-border bg-card/60 px-3 py-2">
                <div className="flex flex-wrap items-center gap-1.5 text-xs">
                  <span className="font-medium text-foreground">{run.taskName}</span>
                  {runStatusBadge(run.status)}
                  <span className="text-[11px] text-muted-foreground">
                    {formatTime(run.finishedAt ?? run.startedAt)}
                  </span>
                </div>
                <div className="mt-1 whitespace-pre-wrap break-words text-[11px] leading-relaxed text-muted-foreground">
                  {run.summary || '（无摘要）'}
                </div>
              </div>
            ))}
          </div>
        )}
      </SettingGroup>

      <Dialog open={formOpen} onOpenChange={(open) => !open && setFormOpen(false)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{form.id ? '编辑定时任务' : '新建定时任务'}</DialogTitle>
            <DialogDescription>
              任务到点后由桌宠自动执行「要做什么」里的指令，完成后汇报结果。静默模式下只在托盘提示，不弹气泡。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-3">
            {formError && <Alert variant="danger">{formError}</Alert>}
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground" htmlFor="task-name">
                任务名称
              </label>
              <Input
                id="task-name"
                aria-label="任务名称"
                value={form.name}
                onChange={(event) => setForm((prev) => ({ ...prev, name: event.target.value }))}
                placeholder="例如：每日晨间简报"
                maxLength={60}
              />
            </div>
            <div className="space-y-1">
              <label className="text-xs font-medium text-foreground" htmlFor="task-prompt">
                要做什么
              </label>
              <Textarea
                id="task-prompt"
                aria-label="任务内容"
                value={form.prompt}
                onChange={(event) => setForm((prev) => ({ ...prev, prompt: event.target.value }))}
                placeholder="例如：用两句话汇报今天的日期、待办数量与电脑状态"
                rows={3}
                maxLength={2000}
              />
            </div>
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1">
                <span className="text-xs font-medium text-foreground">触发器</span>
                <Select
                  value={form.trigger}
                  onValueChange={(v) => changeTrigger(v as TaskTriggerType)}
                >
                  <SelectTrigger aria-label="触发器">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {TRIGGER_OPTIONS.map((option) => (
                      <SelectItem key={option.id} value={option.id}>
                        {option.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
              <div className="space-y-1">
                <span className="text-xs font-medium text-foreground">
                  {form.trigger === 'cron'
                    ? 'cron 表达式'
                    : form.trigger === 'interval'
                      ? '间隔秒数'
                      : form.trigger === 'event'
                        ? '事件名'
                        : '计划'}
                </span>
                {form.trigger === 'manual' ? (
                  <Input value="仅手动运行" disabled aria-label="计划（仅手动）" />
                ) : (
                  <Input
                    aria-label={
                      form.trigger === 'cron'
                        ? 'cron 表达式'
                        : form.trigger === 'interval'
                          ? '间隔秒数'
                          : '事件名'
                    }
                    value={form.schedule}
                    onChange={(event) =>
                      setForm((prev) => ({ ...prev, schedule: event.target.value }))
                    }
                    placeholder={currentTrigger.placeholder}
                    spellCheck={false}
                    autoComplete="off"
                  />
                )}
              </div>
            </div>
            <div className="text-[11px] leading-relaxed text-muted-foreground">
              {currentTrigger.hint}
            </div>
            <div className="space-y-1">
              <span className="text-xs font-medium text-foreground">执行连接（AI 接入）</span>
              <Select
                value={form.profileId || '__follow__'}
                onValueChange={(value) =>
                  setForm((prev) => ({ ...prev, profileId: value === '__follow__' ? '' : value }))
                }
              >
                <SelectTrigger aria-label="执行连接">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="__follow__">跟随宠物绑定 / 全局默认连接</SelectItem>
                  {profiles.map((profile) => (
                    <SelectItem key={profile.id} value={profile.id}>
                      {profile.name}（{profile.model}）
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <div className="text-[11px] leading-relaxed text-muted-foreground">
                任务执行时使用哪条 AI 连接；不指定时按「当前宠物绑定连接 →
                全局默认连接」解析。轻量任务模型仍可在「用量与预算」里单独设置。
              </div>
            </div>
            <div className="flex items-center justify-between rounded-md border border-border px-3 py-2">
              <div>
                <div className="text-xs font-medium text-foreground">静默模式</div>
                <div className="text-[11px] text-muted-foreground">
                  完成后不弹宠物气泡，只在托盘图标悬停提示里显示结果
                </div>
              </div>
              <Switch
                checked={form.silent}
                onCheckedChange={(value) => setForm((prev) => ({ ...prev, silent: value }))}
                aria-label="静默模式"
              />
            </div>
            <div className="flex items-center justify-between rounded-md border border-border px-3 py-2">
              <div>
                <div className="text-xs font-medium text-foreground">启用任务</div>
                <div className="text-[11px] text-muted-foreground">
                  关闭后不会自动触发，仍可手动「立即运行」
                </div>
              </div>
              <Switch
                checked={form.enabled}
                onCheckedChange={(value) => setForm((prev) => ({ ...prev, enabled: value }))}
                aria-label="启用任务"
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setFormOpen(false)}>
              取消
            </Button>
            <Button disabled={saving} onClick={() => void submitForm()}>
              {saving ? '保存中…' : '保存任务'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
