/**
 * AI 设置 → 技能管理面板（A5 后续）
 *
 * 会话人格与宠物皮肤绑定，技能也按宠物分别管理：
 *   - Agent 默认技能（内置）：默认对每只宠物开启，可按宠物关闭 / 打开
 *   - 宠物专属技能（pets/<petId>/skills/）：属于这只宠物，默认开启，可关闭 / 打开 / 删除；
 *     其中也包括 AI 通过文件工具（write_file 等）写入 ../skills/ 的技能
 *   - 全局技能池 / 扩展贡献 / 本轮导入的技能：对所有宠物默认关闭（未安装）；
 *     需要在下方选择宠物后点「安装」，才会进入它的 Agent 技能目录
 */

import { useCallback, useEffect, useState } from 'react'
import { BookOpen, Eye, FolderOpen, RefreshCw, Trash2, Upload } from 'lucide-react'

import {
  describeError,
  pickDirectory,
  pickFile,
  skillDeleteForPet,
  skillDetailForPet,
  skillImport,
  skillListForPet,
  skillPets,
  skillSetEnabled,
  skillSetInstalled,
  type AgentSkillDetail,
  type PetSkillItem,
  type PetSkillPet,
} from '@/core/api'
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
  LoadingBlock,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingGroup,
  Switch,
} from '@/ui'

function sourceLabel(item: PetSkillItem): string {
  if (item.source === 'builtin') return 'Agent 默认'
  if (item.source === 'pet') return '宠物专属'
  if (item.source === 'global') return '全局技能池'
  return item.extensionId ? `扩展：${item.extensionId}` : '扩展贡献'
}

function stateBadge(item: PetSkillItem) {
  if (!item.installed) return <Badge variant="outline">未安装</Badge>
  return item.enabled ? (
    <Badge variant="success">已启用</Badge>
  ) : (
    <Badge variant="neutral">已关闭</Badge>
  )
}

function SkillCard(props: {
  item: PetSkillItem
  busy: boolean
  confirming: boolean
  onInstall: (item: PetSkillItem) => void
  onToggle: (item: PetSkillItem, enabled: boolean) => void
  onView: (item: PetSkillItem) => void
  onAskDelete: (item: PetSkillItem) => void
  onCancelDelete: () => void
  onDelete: (item: PetSkillItem) => void
}) {
  const {
    item,
    busy,
    confirming,
    onInstall,
    onToggle,
    onView,
    onAskDelete,
    onCancelDelete,
    onDelete,
  } = props
  const deletable = item.source === 'pet'
  return (
    <div className="rounded-md border border-border bg-card p-3" data-skill-name={item.name}>
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-1.5">
            <span className="truncate text-sm font-medium text-foreground">{item.title}</span>
            <span className="font-mono text-[11px] text-muted-foreground">{item.name}</span>
            <Badge variant="neutral">{sourceLabel(item)}</Badge>
            {stateBadge(item)}
          </div>
          <div className="mt-1 whitespace-pre-wrap break-words text-xs leading-relaxed text-foreground/80">
            {item.description}
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          {deletable && confirming ? (
            <>
              <Button
                variant="destructive"
                size="sm"
                disabled={busy}
                onClick={() => onDelete(item)}
                aria-label={`确认删除技能 ${item.name}`}
              >
                确认删除
              </Button>
              <Button variant="ghost" size="sm" disabled={busy} onClick={onCancelDelete}>
                取消
              </Button>
            </>
          ) : (
            <>
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => onView(item)}
                aria-label={`查看技能 ${item.name}`}
              >
                <Eye className="size-3.5" />
              </Button>
              {deletable && (
                <Button
                  variant="ghost"
                  size="icon-sm"
                  disabled={busy}
                  onClick={() => onAskDelete(item)}
                  aria-label={`删除技能 ${item.name}`}
                  title="删除该宠物专属技能目录里的文件"
                >
                  <Trash2 className="size-3.5 text-destructive" />
                </Button>
              )}
              {item.installed ? (
                <Switch
                  checked={item.enabled}
                  disabled={busy}
                  onCheckedChange={(value) => onToggle(item, value)}
                  aria-label={`启用技能 ${item.name}`}
                />
              ) : (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  onClick={() => onInstall(item)}
                  aria-label={`安装技能 ${item.name}`}
                >
                  安装
                </Button>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  )
}

export function SkillsPanel() {
  const [pets, setPets] = useState<PetSkillPet[]>([])
  const [selectedPetId, setSelectedPetId] = useState('')
  const [items, setItems] = useState<PetSkillItem[]>([])
  const [loaded, setLoaded] = useState(false)
  const [loadingItems, setLoadingItems] = useState(false)
  const [error, setError] = useState('')
  const [hint, setHint] = useState('')
  const [busyName, setBusyName] = useState<string | null>(null)
  const [importing, setImporting] = useState(false)
  const [confirmDeleteName, setConfirmDeleteName] = useState<string | null>(null)
  const [detail, setDetail] = useState<AgentSkillDetail | null>(null)
  const [detailOpen, setDetailOpen] = useState(false)

  const refreshPets = useCallback(async (): Promise<PetSkillPet[]> => {
    const list = await skillPets()
    setPets(list)
    return list
  }, [])

  useEffect(() => {
    let alive = true
    void (async () => {
      try {
        const list = await skillPets()
        if (!alive) return
        setPets(list)
        const current = list.find((pet) => pet.isCurrent) ?? list[0]
        if (current) {
          setSelectedPetId(current.petId)
          const rows = await skillListForPet(current.petId)
          if (alive) setItems(rows)
        }
      } catch (err) {
        if (alive) setError(describeError(err))
      } finally {
        if (alive) setLoaded(true)
      }
    })()
    return () => {
      alive = false
    }
  }, [])

  const selectedPet = pets.find((pet) => pet.petId === selectedPetId) ?? null

  const changePet = useCallback(async (petId: string): Promise<void> => {
    setSelectedPetId(petId)
    setError('')
    setHint('')
    setConfirmDeleteName(null)
    setLoadingItems(true)
    try {
      setItems(await skillListForPet(petId))
    } catch (err) {
      setError(describeError(err))
    } finally {
      setLoadingItems(false)
    }
  }, [])

  const refresh = useCallback(async (): Promise<void> => {
    setError('')
    setConfirmDeleteName(null)
    try {
      await refreshPets()
      if (selectedPetId) setItems(await skillListForPet(selectedPetId))
    } catch (err) {
      setError(describeError(err))
    }
  }, [refreshPets, selectedPetId])

  const install = useCallback(
    async (item: PetSkillItem): Promise<void> => {
      if (!selectedPetId) return
      setBusyName(item.name)
      setError('')
      setHint('')
      try {
        setItems(await skillSetInstalled(selectedPetId, item.name, true))
        await refreshPets()
        setHint(`已为「${selectedPet?.name ?? selectedPetId}」安装并启用技能「${item.title}」`)
      } catch (err) {
        setError(describeError(err))
      } finally {
        setBusyName(null)
      }
    },
    [refreshPets, selectedPet, selectedPetId],
  )

  const toggle = useCallback(
    async (item: PetSkillItem, enabled: boolean): Promise<void> => {
      if (!selectedPetId) return
      setBusyName(item.name)
      setError('')
      setHint('')
      try {
        setItems(await skillSetEnabled(selectedPetId, item.name, enabled))
        await refreshPets()
        setHint(
          enabled
            ? `已为「${selectedPet?.name ?? selectedPetId}」打开技能「${item.title}」`
            : `已为「${selectedPet?.name ?? selectedPetId}」关闭技能「${item.title}」`,
        )
      } catch (err) {
        setError(describeError(err))
      } finally {
        setBusyName(null)
      }
    },
    [refreshPets, selectedPet, selectedPetId],
  )

  const removeSkill = useCallback(
    async (item: PetSkillItem): Promise<void> => {
      if (!selectedPetId) return
      setBusyName(item.name)
      setError('')
      setHint('')
      try {
        setItems(await skillDeleteForPet(selectedPetId, item.name))
        setConfirmDeleteName(null)
        await refreshPets()
        setHint(
          `已删除「${selectedPet?.name ?? selectedPetId}」的宠物专属技能「${item.title}」（${item.name}）`,
        )
      } catch (err) {
        setError(describeError(err))
      } finally {
        setBusyName(null)
      }
    },
    [refreshPets, selectedPet, selectedPetId],
  )

  const viewDetail = useCallback(
    async (item: PetSkillItem): Promise<void> => {
      if (!selectedPetId) return
      setError('')
      try {
        const found = await skillDetailForPet(selectedPetId, item.name)
        setDetail(found)
        setDetailOpen(true)
      } catch (err) {
        setError(describeError(err))
      }
    },
    [selectedPetId],
  )

  const doImport = useCallback(
    async (mode: 'file' | 'dir'): Promise<void> => {
      setImporting(true)
      setError('')
      setHint('')
      try {
        const path =
          mode === 'file'
            ? await pickFile('选择技能文件（SKILL.md 或 <技能名>.md）', [
                { name: 'Markdown 技能', extensions: ['md', 'MD', 'markdown'] },
              ])
            : await pickDirectory('选择技能目录（含 SKILL.md）')
        if (!path) return
        const imported = await skillImport(path)
        await refreshPets()
        if (selectedPetId) setItems(await skillListForPet(selectedPetId))
        setHint(
          `已导入技能「${imported.title}」（${imported.name}）到全局技能池：默认对所有宠物关闭，请为需要的宠物点「安装」`,
        )
      } catch (err) {
        setError(describeError(err))
      } finally {
        setImporting(false)
      }
    },
    [refreshPets, selectedPetId],
  )

  const builtinItems = items.filter((item) => item.builtin)
  const otherItems = items.filter((item) => !item.builtin)
  const enabledCount = items.filter((item) => item.enabled).length

  return (
    <div role="tabpanel" id="ai-panel-skills" aria-labelledby="ai-tab-skills">
      <SettingGroup
        title="技能管理"
        description="会话人格与宠物皮肤绑定，技能也按宠物分别管理：Agent 默认技能与宠物专属技能默认开启；宠物专属目录里的技能（含 AI 用 write_file 写入 ../skills/ 自己添加的）可查看、关闭或删除；全局技能池、扩展贡献与导入的技能默认对所有宠物关闭，需要为某只宠物安装后才会进入它的 Agent 技能目录。"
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

        <div className="mb-3 flex flex-wrap items-end justify-between gap-2 px-1">
          <div className="flex min-w-0 flex-1 basis-[240px] flex-col gap-1">
            <span className="text-xs font-medium text-foreground">管理对象（宠物）</span>
            <Select value={selectedPetId} onValueChange={(value) => void changePet(value)}>
              <SelectTrigger className="w-full max-w-[320px]" aria-label="选择宠物">
                <SelectValue placeholder="选择宠物" />
              </SelectTrigger>
              <SelectContent>
                {pets.map((pet) => (
                  <SelectItem key={pet.petId} value={pet.petId}>
                    {pet.name}
                    {pet.isCurrent ? '（当前）' : ''} · 已启用 {pet.enabledCount}/{pet.totalCount}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <Button variant="outline" size="sm" onClick={() => void refresh()}>
              <RefreshCw className="size-3.5" />
              刷新
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={importing}
              onClick={() => void doImport('file')}
            >
              <Upload className="size-3.5" />
              导入 .md
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={importing}
              onClick={() => void doImport('dir')}
            >
              <FolderOpen className="size-3.5" />
              导入技能目录
            </Button>
          </div>
        </div>
        <div className="mb-4 px-1 text-[11px] leading-relaxed text-muted-foreground">
          切换这里的宠物只改变管理对象，不会切换桌面皮肤。当前管理对象：
          <span className="font-medium text-foreground">{selectedPet?.name ?? '—'}</span>
          {selectedPet?.isCurrent ? '（当前宠物）' : ''}；已启用 {enabledCount} / {items.length}{' '}
          个技能。 导入与保存后的改动在下一轮对话生效；Agent 在对话里也可以用 write_file 写入{' '}
          {'../skills/<技能名>/SKILL.md'}{' '}
          给自己添加专属技能，保存后出现在下方「其他技能」里（来源：宠物专属）。
        </div>

        {!loaded ? (
          <LoadingBlock text="正在读取技能…" />
        ) : loadingItems ? (
          <LoadingBlock text="正在读取该宠物的技能…" />
        ) : (
          <>
            <div className="mb-2 flex items-center gap-1.5 px-1 text-xs font-medium text-foreground">
              <BookOpen className="size-3.5 text-muted-foreground" />
              Agent 默认技能
              <span className="text-[11px] font-normal text-muted-foreground">
                内置技能，默认对每只宠物开启，可按宠物关闭
              </span>
            </div>
            <div className="space-y-2">
              {builtinItems.map((item) => (
                <SkillCard
                  key={item.name}
                  item={item}
                  busy={busyName === item.name}
                  confirming={confirmDeleteName === item.name}
                  onInstall={(target) => void install(target)}
                  onToggle={(target, enabled) => void toggle(target, enabled)}
                  onView={(target) => void viewDetail(target)}
                  onAskDelete={(target) => setConfirmDeleteName(target.name)}
                  onCancelDelete={() => setConfirmDeleteName(null)}
                  onDelete={(target) => void removeSkill(target)}
                />
              ))}
            </div>

            <div className="mb-2 mt-5 px-1 text-xs font-medium text-foreground">
              其他技能（全局技能池 / 扩展贡献 / 宠物专属）
              <div className="mt-0.5 text-[11px] font-normal text-muted-foreground">
                宠物专属目录里的技能（含 AI
                自己写入的）默认开启、可删除；其余默认关闭（未安装），点「安装」后启用
              </div>
            </div>
            {otherItems.length === 0 ? (
              <div className="rounded-md border border-dashed border-border px-3 py-5 text-center text-xs text-muted-foreground">
                没有其他技能。可以在上方「导入 .md / 导入技能目录」把技能放进全局技能池，给扩展添加
                contributes.ai.skills，或让 Agent 在对话里用 write_file 写入{' '}
                {'../skills/<技能名>/SKILL.md'} 给自己添加一个宠物专属技能。
              </div>
            ) : (
              <div className="space-y-2">
                {otherItems.map((item) => (
                  <SkillCard
                    key={item.name}
                    item={item}
                    busy={busyName === item.name}
                    confirming={confirmDeleteName === item.name}
                    onInstall={(target) => void install(target)}
                    onToggle={(target, enabled) => void toggle(target, enabled)}
                    onView={(target) => void viewDetail(target)}
                    onAskDelete={(target) => setConfirmDeleteName(target.name)}
                    onCancelDelete={() => setConfirmDeleteName(null)}
                    onDelete={(target) => void removeSkill(target)}
                  />
                ))}
              </div>
            )}
          </>
        )}
      </SettingGroup>

      <Dialog open={detailOpen} onOpenChange={setDetailOpen}>
        <DialogContent className="max-w-[560px]">
          <DialogHeader>
            <DialogTitle>{detail?.title ?? '技能'}</DialogTitle>
            <DialogDescription>
              {detail?.name ? `${detail.name} · ` : ''}
              {detail?.description ?? ''}
            </DialogDescription>
          </DialogHeader>
          <pre className="max-h-[50vh] overflow-auto whitespace-pre-wrap break-words rounded-md border border-border bg-secondary/40 p-3 text-xs leading-relaxed text-foreground">
            {detail?.content ?? ''}
          </pre>
          <DialogFooter>
            <Button variant="outline" onClick={() => setDetailOpen(false)}>
              关闭
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
