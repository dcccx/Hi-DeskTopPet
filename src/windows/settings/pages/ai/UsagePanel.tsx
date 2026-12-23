/**
 * AI 设置 → 用量与预算面板（A5，docs/05 §6.3 / §20）
 *
 * - 用量统计：今日 / 本月 / 近 7 天 / 按模型（请求数、输入输出 token、估算费用）
 * - 每日预算：token 上限 + 超出后的动作（仅提示 / 降级轻量模型 / 停止请求与自动任务）
 * - 模型分级：轻量任务模型（定时任务与预算降级使用；留空沿用主模型）
 */

import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { Coins, RefreshCw } from 'lucide-react'

import {
  aiUsageRecent,
  aiUsageSummary,
  describeError,
  getConfig,
  patchConfig,
  type AiConfig,
  type AiProfile,
  type BudgetAction,
  type UsageLogRow,
  type UsageSummary,
} from '@/core/api'
import { normalizeAiConfig } from '@/core/ai'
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
  SettingRow,
} from '@/ui'

const ACTION_OPTIONS: readonly { id: BudgetAction; label: string; hint: string }[] = [
  { id: 'warn', label: '仅提示', hint: '继续正常请求，只在用量里标出已超出预算' },
  {
    id: 'downgrade',
    label: '降级轻量模型',
    hint: '聊天请求改用「轻量任务模型」；未配置时仍用主模型',
  },
  {
    id: 'stop',
    label: '停止请求与自动任务',
    hint: '聊天请求直接拒绝；定时任务跳过并在运行记录里说明原因',
  },
]

function formatNumber(value: number): string {
  return Math.round(value).toLocaleString('zh-CN')
}

function formatCost(micros: number): string {
  const usd = micros / 1_000_000
  return `$${usd.toFixed(usd > 0 && usd < 0.01 ? 6 : 4)}`
}

function formatRequestTime(ms: number): string {
  const d = new Date(ms)
  const p = (n: number): string => String(n).padStart(2, '0')
  return `${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}

function actionLabel(action: BudgetAction): string {
  return ACTION_OPTIONS.find((item) => item.id === action)?.label ?? action
}

export function UsagePanel() {
  const [summary, setSummary] = useState<UsageSummary | null>(null)
  const [recent, setRecent] = useState<UsageLogRow[]>([])
  const [loaded, setLoaded] = useState(false)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  const [saving, setSaving] = useState(false)
  const [fastModelDraft, setFastModelDraft] = useState('')
  const [fastProfileIdDraft, setFastProfileIdDraft] = useState('')
  const [profiles, setProfiles] = useState<AiProfile[]>([])
  const [budgetDraft, setBudgetDraft] = useState('0')
  const [actionDraft, setActionDraft] = useState<BudgetAction>('warn')

  const applyAi = useCallback((ai: AiConfig): void => {
    setFastModelDraft(ai.fastModel ?? '')
    setFastProfileIdDraft(ai.fastProfileId ?? '')
    setProfiles(ai.profiles)
    setBudgetDraft(String(ai.dailyTokenBudget))
    setActionDraft(ai.budgetAction)
  }, [])

  const refreshUsage = useCallback(async (): Promise<void> => {
    try {
      const [data, log] = await Promise.all([
        aiUsageSummary(7),
        aiUsageRecent(30).catch(() => [] as UsageLogRow[]),
      ])
      setSummary(data)
      setRecent(log)
      setError('')
    } catch (err) {
      setError(`读取用量失败：${describeError(err)}`)
    } finally {
      setLoaded(true)
    }
  }, [])

  useEffect(() => {
    void (async () => {
      try {
        const cfg = await getConfig()
        applyAi(normalizeAiConfig(cfg.ai))
      } catch {
        // 配置读取失败不阻塞用量展示
      }
      await refreshUsage()
    })()
    let alive = true
    let unlisten: (() => void) | undefined
    // 设置页保存预算 / 聊天产生新用量后刷新（task:reported 也顺带刷新一次）
    void listen('task:reported', () => void refreshUsage()).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [applyAi, refreshUsage])

  const saveBilling = async (): Promise<void> => {
    setError('')
    setHint('')
    const raw = budgetDraft.trim()
    const budget = raw === '' ? 0 : Number(raw)
    if (!Number.isFinite(budget) || budget < 0 || !Number.isInteger(budget)) {
      setError('每日 token 预算需为不小于 0 的整数（0 表示不限制）')
      return
    }
    if (budget > 100_000_000) {
      setError('每日 token 预算上限为 100000000（1 亿）')
      return
    }
    setSaving(true)
    try {
      const cfg = await getConfig()
      const next = normalizeAiConfig({
        ...cfg.ai,
        fastModel: fastModelDraft.trim() || null,
        fastProfileId: fastProfileIdDraft || null,
        dailyTokenBudget: budget,
        budgetAction: actionDraft,
      })
      const saved = await patchConfig({ ai: next })
      applyAi(normalizeAiConfig(saved.ai))
      setHint('计费设置已保存')
      await refreshUsage()
    } catch (err) {
      setError(describeError(err))
    } finally {
      setSaving(false)
    }
  }

  const today = summary?.today
  const budget = summary?.budget

  return (
    <div role="tabpanel" id="ai-panel-usage" aria-labelledby="ai-tab-usage">
      <SettingGroup
        title="用量与预算"
        description="统计每次模型请求的 token 消耗与估算费用（按 pi-ai 模型目录里的单价换算，本地模型为 0）。数据只存在本机主库，不随对话上传。"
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

        {!loaded ? (
          <LoadingBlock text="正在读取用量…" />
        ) : (
          <>
            <div className="mb-4 grid grid-cols-3 gap-2">
              <div className="rounded-md border border-border bg-card p-3">
                <div className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                  <Coins className="size-3.5" />
                  今日用量
                </div>
                <div className="mt-1 text-lg font-semibold text-foreground">
                  {formatNumber((today?.inputTokens ?? 0) + (today?.outputTokens ?? 0))}
                  <span className="ml-1 text-[11px] font-normal text-muted-foreground">tokens</span>
                </div>
                <div className="mt-1 text-[11px] text-muted-foreground">
                  {formatNumber(today?.requests ?? 0)} 次请求 · 估算{' '}
                  {formatCost(today?.costMicros ?? 0)}
                </div>
              </div>
              <div className="rounded-md border border-border bg-card p-3">
                <div className="text-[11px] text-muted-foreground">本月累计</div>
                <div className="mt-1 text-lg font-semibold text-foreground">
                  {formatNumber(
                    (summary?.month.inputTokens ?? 0) + (summary?.month.outputTokens ?? 0),
                  )}
                  <span className="ml-1 text-[11px] font-normal text-muted-foreground">tokens</span>
                </div>
                <div className="mt-1 text-[11px] text-muted-foreground">
                  {formatNumber(summary?.month.requests ?? 0)} 次请求 · 估算{' '}
                  {formatCost(summary?.month.costMicros ?? 0)}
                </div>
              </div>
              <div className="rounded-md border border-border bg-card p-3">
                <div className="flex items-center justify-between text-[11px] text-muted-foreground">
                  <span>今日预算</span>
                  {budget?.dailyTokens ? (
                    budget.exceeded ? (
                      <Badge variant="danger">已超出</Badge>
                    ) : (
                      <Badge variant="success">正常</Badge>
                    )
                  ) : (
                    <Badge variant="outline">未设置</Badge>
                  )}
                </div>
                <div className="mt-1 text-lg font-semibold text-foreground">
                  {formatNumber(budget?.usedTokens ?? 0)}
                  <span className="ml-1 text-[11px] font-normal text-muted-foreground">
                    / {budget?.dailyTokens ? formatNumber(budget.dailyTokens) : '不限'} tokens
                  </span>
                </div>
                <div className="mt-1 text-[11px] text-muted-foreground">
                  {budget?.dailyTokens
                    ? `超出后：${actionLabel(budget.action)}`
                    : '设置每日预算后可限制自动任务与聊天开销'}
                </div>
              </div>
            </div>

            <div className="mb-2 flex items-center justify-between px-1">
              <span className="text-xs font-medium text-foreground">近 7 天</span>
              <Button variant="outline" size="sm" onClick={() => void refreshUsage()}>
                <RefreshCw className="size-3.5" />
                刷新
              </Button>
            </div>
            <div className="overflow-hidden rounded-md border border-border">
              <table className="w-full text-left text-[11px]">
                <thead className="bg-secondary/50 text-muted-foreground">
                  <tr>
                    <th className="px-2 py-1.5 font-medium">日期</th>
                    <th className="px-2 py-1.5 text-right font-medium">请求</th>
                    <th className="px-2 py-1.5 text-right font-medium">输入 tokens</th>
                    <th className="px-2 py-1.5 text-right font-medium">输出 tokens</th>
                    <th className="px-2 py-1.5 text-right font-medium">估算费用</th>
                  </tr>
                </thead>
                <tbody>
                  {(summary?.days ?? []).map((day) => (
                    <tr key={day.day} className="border-t border-border">
                      <td className="px-2 py-1.5 text-foreground">{day.day}</td>
                      <td className="px-2 py-1.5 text-right text-muted-foreground">
                        {formatNumber(day.requests)}
                      </td>
                      <td className="px-2 py-1.5 text-right text-muted-foreground">
                        {formatNumber(day.inputTokens)}
                      </td>
                      <td className="px-2 py-1.5 text-right text-muted-foreground">
                        {formatNumber(day.outputTokens)}
                      </td>
                      <td className="px-2 py-1.5 text-right text-muted-foreground">
                        {formatCost(day.costMicros)}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>

            {(summary?.models?.length ?? 0) > 0 && (
              <>
                <div className="mb-2 mt-4 px-1 text-xs font-medium text-foreground">
                  近 7 天按模型
                </div>
                <div className="space-y-1.5">
                  {summary!.models.map((row) => (
                    <div
                      key={row.model}
                      className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 text-[11px]"
                    >
                      <span className="font-medium text-foreground">{row.model}</span>
                      <span className="text-muted-foreground">
                        {formatNumber(row.requests)} 次 ·{' '}
                        {formatNumber(row.inputTokens + row.outputTokens)} tokens · 估算{' '}
                        {formatCost(row.costMicros)}
                      </span>
                    </div>
                  ))}
                </div>
              </>
            )}
          </>
        )}
      </SettingGroup>

      <SettingGroup
        title="最近请求（按次明细）"
        description="每次模型请求的 token 与估算费用（新 → 旧，最多保留本机最近 500 条，页面显示最近 30 条）；仅保存在本机主库。"
      >
        {recent.length === 0 ? (
          <div className="rounded-md border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground">
            还没有请求明细；完成一轮对话或定时任务后会出现在这里。
          </div>
        ) : (
          <div className="overflow-hidden rounded-md border border-border">
            <table className="w-full text-left text-[11px]">
              <thead className="bg-secondary/50 text-muted-foreground">
                <tr>
                  <th className="px-2 py-1.5 font-medium">时间</th>
                  <th className="px-2 py-1.5 font-medium">模型</th>
                  <th className="px-2 py-1.5 text-right font-medium">输入</th>
                  <th className="px-2 py-1.5 text-right font-medium">输出</th>
                  <th className="px-2 py-1.5 text-right font-medium">估算费用</th>
                </tr>
              </thead>
              <tbody>
                {recent.map((row) => (
                  <tr key={row.id} data-usage-log className="border-t border-border">
                    <td className="px-2 py-1.5 text-muted-foreground">
                      {formatRequestTime(row.ts)}
                    </td>
                    <td className="px-2 py-1.5 text-foreground">{row.model}</td>
                    <td className="px-2 py-1.5 text-right text-muted-foreground">
                      {formatNumber(row.inputTokens)}
                    </td>
                    <td className="px-2 py-1.5 text-right text-muted-foreground">
                      {formatNumber(row.outputTokens)}
                    </td>
                    <td className="px-2 py-1.5 text-right text-muted-foreground">
                      {formatCost(row.costMicros)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </SettingGroup>

      <SettingGroup
        title="成本控制"
        description="模型分级与每日预算：简单任务（定时任务）走轻量模型，主对话用主模型；超出每日预算后按所选动作处理。"
      >
        <SettingRow
          label="轻量模型连接"
          description="轻量任务模型使用哪条 AI 连接。默认跟随全局默认连接；也可以单独指定一条（例如更便宜或本地的连接）。"
        >
          <Select
            value={fastProfileIdDraft || '__follow__'}
            onValueChange={(value) => setFastProfileIdDraft(value === '__follow__' ? '' : value)}
          >
            <SelectTrigger className="w-[240px]" aria-label="轻量模型连接">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="__follow__">跟随全局默认连接</SelectItem>
              {profiles.map((item) => (
                <SelectItem key={item.id} value={item.id}>
                  {item.name}（{item.model}）
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingRow>
        <SettingRow
          label="轻量任务模型"
          description="定时任务默认使用这个模型；预算动作选「降级轻量模型」时聊天请求也会改用它。填写所选连接（未指定连接时是全局默认连接）上的模型名（例如 deepseek-chat、qwen2.5:7b）；留空沿用该连接的默认模型。"
        >
          <Input
            aria-label="轻量任务模型"
            value={fastModelDraft}
            onChange={(event) => setFastModelDraft(event.target.value)}
            placeholder="留空沿用主模型"
            className="w-[240px]"
            spellCheck={false}
            autoComplete="off"
          />
        </SettingRow>
        <SettingRow
          label="每日 token 预算"
          description="按本地日期累计的输入 + 输出 token 总量；0 表示不限制。上限 1 亿。"
        >
          <Input
            aria-label="每日 token 预算"
            inputMode="numeric"
            value={budgetDraft}
            onChange={(event) => setBudgetDraft(event.target.value.replace(/[^\d]/g, ''))}
            placeholder="0"
            className="w-[140px]"
          />
        </SettingRow>
        <SettingRow
          label="超出预算后的动作"
          description={
            ACTION_OPTIONS.find((item) => item.id === actionDraft)?.hint ?? '超出后按所选动作处理'
          }
        >
          <Select value={actionDraft} onValueChange={(v) => setActionDraft(v as BudgetAction)}>
            <SelectTrigger className="w-[220px]" aria-label="超出预算后的动作">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {ACTION_OPTIONS.map((option) => (
                <SelectItem key={option.id} value={option.id}>
                  {option.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingRow>
        <div className="flex justify-end px-1 pb-1">
          <Button size="sm" disabled={saving} onClick={() => void saveBilling()}>
            {saving ? '保存中…' : '保存计费设置'}
          </Button>
        </div>
      </SettingGroup>
    </div>
  )
}
