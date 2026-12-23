import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import {
  Check,
  Clock,
  Hand,
  Images,
  Lock,
  MessageCircle,
  Play,
  Trophy,
  Utensils,
} from 'lucide-react'

import {
  describeError,
  growthAction,
  growthGet,
  type GrowthActionResult,
  type GrowthSnapshot,
} from '@/core/api'
import { Alert, Badge, Button, LoadingBlock, SettingGroup, Spinner, cn } from '@/ui'
import { PageHeader } from '../parts'

/**
 * 养成页（docs/15-PET-GROWTH.md）
 *
 * 每只宠物独立档案（当前宠物 data.db）：等级 / 经验、今日互动（每日上限）、成就墙、皮肤图鉴。
 * 互动也可从宠物右键「养成」子菜单触发；单击宠物 = 摸摸头、双击 = 陪玩、聊天 / 定时任务自动计数。
 */

const ACTION_ICONS: Record<string, React.ComponentType<{ className?: string }>> = {
  pet: Hand,
  feed: Utensils,
  play: Play,
  chat: MessageCircle,
  task: Clock,
}

function formatTime(ms: number): string {
  const d = new Date(ms)
  const p = (n: number): string => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`
}

function resultHint(result: GrowthActionResult): string {
  if (result.capped) {
    return `今天已经${result.label}很多次啦，明天再来吧`
  }
  const parts = [`${result.label}：经验 +${result.gainedExp}`]
  if (result.checkinBonus > 0) {
    parts.push(`含连续签到 +${result.checkinBonus}（已连续 ${result.streak} 天）`)
  }
  if (result.levelUp) {
    parts.push(`升到 Lv.${result.levelAfter} 啦！`)
  }
  for (const achievement of result.newlyUnlocked) {
    parts.push(`解锁成就「${achievement.title}」`)
  }
  return parts.join(' · ')
}

export function GrowthPage() {
  const [snapshot, setSnapshot] = useState<GrowthSnapshot | null>(null)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  const [busy, setBusy] = useState<string | null>(null)

  const refresh = useCallback(async (): Promise<void> => {
    try {
      const next = await growthGet()
      setSnapshot(next)
      setError('')
    } catch (err) {
      setError(`读取养成档案失败：${describeError(err)}`)
    }
  }, [])

  useEffect(() => {
    void refresh()
    let alive = true
    let unlisten: (() => void) | undefined
    // 切换皮肤 = 切换当前宠物：皮肤图鉴与养成档案随之刷新
    void listen('config:changed', () => {
      if (alive) void refresh()
    }).then((fn) => {
      if (alive) unlisten = fn
      else fn()
    })
    return () => {
      alive = false
      unlisten?.()
    }
  }, [refresh])

  const interact = useCallback(
    async (action: string): Promise<void> => {
      setBusy(action)
      setError('')
      setHint('')
      try {
        const result = await growthAction(action)
        setHint(resultHint(result))
        await refresh()
      } catch (err) {
        setError(describeError(err))
      } finally {
        setBusy(null)
      }
    },
    [refresh],
  )

  if (!snapshot) {
    return (
      <div>
        <PageHeader
          title="养成"
          description="每只宠物独立的养成档案：互动升级、每日小目标、成就与皮肤图鉴。"
        />
        {error && (
          <Alert variant="danger" className="mb-4">
            {error}
          </Alert>
        )}
        <LoadingBlock text="正在读取养成档案…" />
      </div>
    )
  }

  const profile = snapshot.profile
  const currentSkin = snapshot.skins.find((item) => item.current)
  const unlockedCount = snapshot.achievements.filter((item) => item.unlocked).length
  const percent = Math.round(profile.progress * 100)

  return (
    <div>
      <PageHeader
        title="养成"
        description="每只宠物独立的养成档案：互动升级、每日小目标、成就与皮肤图鉴。全部数据只保存在本机的当前宠物文件里，不联网、不上报。"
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

      <section
        data-growth-profile
        className="mb-5 rounded-lg border border-border bg-card p-4"
        aria-label="养成档案概览"
      >
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-semibold text-foreground">
                {currentSkin?.name ?? '当前宠物'}
              </span>
              <Badge variant="default">Lv.{profile.level}</Badge>
              <span className="text-[13px] text-foreground">{profile.title}</span>
            </div>
            <div className="mt-1 text-[11px] leading-relaxed text-muted-foreground">
              累计互动 {profile.totalActions} 次 · 连续签到 {profile.streak} 天（最长{' '}
              {profile.bestStreak} 天）
            </div>
          </div>
          <div className="text-right text-[11px] leading-relaxed text-muted-foreground">
            <div className="text-foreground">
              经验 {profile.exp}
              {profile.nextExp !== null ? ` / ${profile.nextExp}` : '（已满级）'}
            </div>
            <div className="mt-0.5">
              {profile.maxLevel
                ? '已达到最高等级'
                : `距离下一级还差 ${Math.max(0, (profile.nextExp ?? profile.exp) - profile.exp)}`}
            </div>
          </div>
        </div>
        <div
          className="mt-3 h-2 w-full overflow-hidden rounded-full bg-secondary"
          role="progressbar"
          aria-label="养成经验进度"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent}
        >
          <div
            className="h-full rounded-full bg-primary transition-all duration-300"
            style={{ width: `${percent}%` }}
          />
        </div>
        <div className="mt-1.5 flex justify-between text-[10px] text-muted-foreground">
          <span>
            Lv.{profile.level} · {profile.levelExp}
          </span>
          <span>{profile.maxLevel ? '满级' : `Lv.${profile.level + 1} · ${profile.nextExp}`}</span>
        </div>
        <div className="mt-3 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-muted-foreground">
          <span>摸摸头 {profile.petCount}</span>
          <span>投喂 {profile.feedCount}</span>
          <span>陪玩 {profile.playCount}</span>
          <span>聊天 {profile.chatCount}</span>
          <span>任务 {profile.taskCount}</span>
        </div>
      </section>

      <SettingGroup
        title="今日互动"
        description="每天的有效互动有上限（防止刷、不逼肝）；跨日首次互动会自动签到并额外获得连续签到经验。聊天与定时任务由事件自动计数。"
      >
        <div className="space-y-2">
          {snapshot.today.items.map((item) => {
            const Icon = ACTION_ICONS[item.action] ?? Hand
            const full = item.count >= item.cap
            return (
              <div
                key={item.action}
                data-growth-action={item.action}
                className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2.5"
              >
                <div className="flex min-w-0 flex-1 items-start gap-2.5">
                  <span className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-md bg-secondary text-muted-foreground">
                    <Icon className="size-3.5" />
                  </span>
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-[13px] font-medium text-foreground">{item.label}</span>
                      <Badge variant="outline">+{item.exp} 经验</Badge>
                      {!item.manual && <Badge variant="neutral">自动计数</Badge>}
                      {full && <Badge variant="success">今日已满</Badge>}
                    </div>
                    <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                      {item.description}
                    </p>
                    <p className="mt-0.5 text-[11px] text-muted-foreground">
                      今日 {item.count} / {item.cap}
                    </p>
                  </div>
                </div>
                {item.manual ? (
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={busy !== null || full}
                    aria-label={`养成互动 ${item.label}`}
                    onClick={() => void interact(item.action)}
                  >
                    {busy === item.action ? <Spinner /> : <Icon className="size-3.5" />}
                    {full ? '今日已满' : item.label}
                  </Button>
                ) : null}
              </div>
            )
          })}
        </div>
      </SettingGroup>

      <SettingGroup
        title={`皮肤图鉴（${snapshot.skinsTotal} 款）`}
        description="已导入的皮肤都会收藏在这里；切换皮肤 = 切换当前宠物，每只宠物有独立的养成档案。"
      >
        {snapshot.skins.length === 0 ? (
          <div className="flex items-center gap-2 rounded-md border border-dashed border-border px-3 py-4 text-[11px] text-muted-foreground">
            <Images className="size-4 shrink-0" />
            还没有导入皮肤；到「皮肤」页导入后会出现在图鉴里。
          </div>
        ) : (
          <div className="grid grid-cols-2 gap-2">
            {snapshot.skins.map((skin) => (
              <div
                key={skin.id}
                data-growth-skin={skin.id}
                className={cn(
                  'flex items-center justify-between gap-2 rounded-md border px-3 py-2',
                  skin.current ? 'border-primary/50 bg-primary/5' : 'border-border bg-card',
                )}
              >
                <span className="truncate text-[13px] text-foreground">{skin.name}</span>
                {skin.current ? (
                  <Badge variant="default">
                    <Check className="size-3" />
                    当前
                  </Badge>
                ) : (
                  <Badge variant="outline">已收藏</Badge>
                )}
              </div>
            ))}
          </div>
        )}
      </SettingGroup>

      <SettingGroup
        title={`成就（已解锁 ${unlockedCount} / ${snapshot.achievements.length}）`}
        description="互动、连续签到、等级与皮肤收集会自动解锁成就；已解锁的成就会显示解锁时间。"
      >
        <div className="grid grid-cols-2 gap-2">
          {snapshot.achievements.map((achievement) => (
            <div
              key={achievement.id}
              data-growth-achievement={achievement.id}
              data-unlocked={achievement.unlocked ? 'true' : 'false'}
              className={cn(
                'flex items-start gap-2 rounded-md border px-3 py-2.5',
                achievement.unlocked
                  ? 'border-border bg-card'
                  : 'border-dashed border-border bg-secondary/30',
              )}
            >
              <span
                className={cn(
                  'mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-md',
                  achievement.unlocked
                    ? 'bg-primary/15 text-primary'
                    : 'bg-secondary text-muted-foreground',
                )}
              >
                {achievement.unlocked ? (
                  <Trophy className="size-3.5" />
                ) : (
                  <Lock className="size-3.5" />
                )}
              </span>
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span
                    className={cn(
                      'text-xs font-medium',
                      achievement.unlocked ? 'text-foreground' : 'text-muted-foreground',
                    )}
                  >
                    {achievement.title}
                  </span>
                  {achievement.unlocked && <Badge variant="success">已解锁</Badge>}
                </div>
                <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                  {achievement.description}
                </p>
                {achievement.unlocked && achievement.unlockedAt && (
                  <p className="mt-0.5 text-[10px] text-muted-foreground">
                    解锁于 {formatTime(achievement.unlockedAt)}
                  </p>
                )}
              </div>
            </div>
          ))}
        </div>
      </SettingGroup>
    </div>
  )
}
