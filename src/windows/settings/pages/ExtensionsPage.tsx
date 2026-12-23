import { useCallback, useEffect, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import {
  Download,
  FileArchive,
  FolderOpen,
  Link2,
  Puzzle,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Trash2,
  Upload,
} from 'lucide-react'

import {
  describeError,
  dockList,
  extensionAllDisabled,
  extensionAuditExport,
  extensionAuditList,
  extensionDevAdd,
  extensionDevLogs,
  extensionDevReload,
  extensionDevRemove,
  extensionDiscardDownload,
  extensionDownloadPack,
  extensionExport,
  extensionExportDock,
  extensionExportSkin,
  extensionInspect,
  extensionInstall,
  extensionLegacyScan,
  extensionList,
  extensionSetAllDisabled,
  extensionSetEnabled,
  extensionUninstall,
  getConfig,
  pickDirectory,
  pickFile,
  pickSaveFile,
  skinsList,
  type DockItem,
  type ExtensionAuditEntry,
  type ExtensionLogEntry,
  type ExtensionPermission,
  type ExtensionPreview,
  type ExtensionSummary,
  type LegacySkinEntry,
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
  EmptyState,
  Input,
  LoadingBlock,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  Spinner,
  Switch,
  cn,
} from '@/ui'

/**
 * 扩展（E0：安装包格式 + 静态扫描 + 索引管理）
 *
 * 流程与皮肤页一致：选文件 → 后端扫描预览（清单 / 权限清单 / 体积）→ 用户确认 → 安装入库。
 * **E0 不执行包内任何代码**：这里只做安装、启停、卸载与导出；命令式扩展要等 E1 沙箱。
 * 权限清单在确认弹窗与卡片里都用人类可读文案展示（高危权限需要单独勾选确认）。
 */

const KIND_LABEL: Record<string, string> = {
  skin: '皮肤',
  dockPack: '通道包',
  widget: '小工具',
  behavior: '交互行为',
  aiPack: 'AI 包',
  bundle: '组合包',
}

const RISK_LABEL: Record<ExtensionPermission['risk'], string> = {
  low: '低风险',
  medium: '中风险',
  high: '高风险',
}

/** 导出通道包时「全部用户条目」的分组选项值 */
const ALL_DOCK_GROUPS = '__all__'

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`
  if (bytes >= 1024) return `${Math.round(bytes / 1024)} KB`
  return `${bytes} B`
}

function riskBadge(risk: ExtensionPermission['risk']) {
  return risk === 'high' ? 'danger' : risk === 'medium' ? 'warning' : 'outline'
}

/** 审计决策的短标签与徽章配色 */
function decisionMeta(decision: string): {
  label: string
  variant: 'default' | 'neutral' | 'outline' | 'success' | 'warning' | 'danger'
} {
  switch (decision) {
    case 'auto':
      return { label: '自动放行', variant: 'neutral' }
    case 'granted':
      return { label: '已授权', variant: 'neutral' }
    case 'approved':
      return { label: '已批准', variant: 'success' }
    case 'denied':
      return { label: '已拒绝', variant: 'warning' }
    case 'timeout':
      return { label: '超时拒绝', variant: 'warning' }
    case 'blocked':
      return { label: '已阻止', variant: 'danger' }
    case 'error':
      return { label: '执行失败', variant: 'danger' }
    case 'crash':
      return { label: '崩溃', variant: 'warning' }
    case 'auto_disabled':
      return { label: '自动禁用', variant: 'danger' }
    default:
      return { label: decision || '未知', variant: 'outline' }
  }
}

function formatAuditTime(ts: number): string {
  const d = new Date(ts)
  const pad = (n: number): string => String(n).padStart(2, '0')
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`
}

function ExtensionIcon({
  dataUrl,
  size = 40,
  className,
}: {
  dataUrl: string | null
  size?: number
  className?: string
}) {
  if (dataUrl) {
    return (
      <img
        src={dataUrl}
        alt=""
        width={size}
        height={size}
        className={cn(
          'shrink-0 rounded-lg border border-border bg-secondary/40 object-contain',
          className,
        )}
        style={{ width: size, height: size }}
      />
    )
  }
  return (
    <div
      aria-hidden
      className={cn(
        'flex shrink-0 items-center justify-center rounded-lg border border-dashed border-border bg-secondary/30 text-muted-foreground',
        className,
      )}
      style={{ width: size, height: size }}
    >
      <Puzzle className="size-[45%]" />
    </div>
  )
}

/** 权限清单：人类可读的标题 + 说明 + 风险级别 */
function PermissionList({ permissions }: { permissions: ExtensionPermission[] }) {
  if (permissions.length === 0) {
    return (
      <p className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
        <ShieldCheck className="size-3.5 shrink-0" />
        不需要任何权限（纯声明式内容）
      </p>
    )
  }
  return (
    <ul className="space-y-1">
      {permissions.map((perm) => (
        <li key={perm.id} className="flex items-start gap-1.5 text-[11px] leading-relaxed">
          {perm.risk === 'high' ? (
            <ShieldAlert className="mt-px size-3.5 shrink-0 text-destructive" />
          ) : (
            <ShieldCheck className="mt-px size-3.5 shrink-0 text-muted-foreground" />
          )}
          <span className="min-w-0">
            <span className="font-medium text-foreground">{perm.title}</span>
            <span className="text-muted-foreground"> · {perm.description}</span>{' '}
            <Badge variant={riskBadge(perm.risk)} title={perm.id}>
              {RISK_LABEL[perm.risk]}
            </Badge>
          </span>
        </li>
      ))}
    </ul>
  )
}

interface PendingImport {
  path: string
  preview: ExtensionPreview
  /** 来自「从链接安装」的临时下载文件：取消或安装完成后删除 */
  fromDownload?: boolean
}

export function ExtensionsPage() {
  const [extensions, setExtensions] = useState<ExtensionSummary[] | null>(null)
  const [legacy, setLegacy] = useState<LegacySkinEntry[]>([])
  const [allDisabled, setAllDisabled] = useState<boolean | null>(null)
  const [audit, setAudit] = useState<ExtensionAuditEntry[]>([])
  const [globalBusy, setGlobalBusy] = useState(false)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState<{
    kind: 'success' | 'warning' | 'danger'
    text: string
  } | null>(null)
  const [pendingImport, setPendingImport] = useState<PendingImport | null>(null)
  const [ackHighRisk, setAckHighRisk] = useState(false)
  const [pendingDelete, setPendingDelete] = useState<ExtensionSummary | null>(null)
  const [devLogs, setDevLogs] = useState<ExtensionLogEntry[]>([])
  const [query, setQuery] = useState('')
  const [listFilter, setListFilter] = useState<'all' | 'enabled' | 'disabled'>('all')
  const [exportOpen, setExportOpen] = useState(false)
  const [exportSkin, setExportSkin] = useState<{ id: string; name: string } | null>(null)
  const [exportSkinError, setExportSkinError] = useState('')
  const [dockItems, setDockItems] = useState<DockItem[] | null>(null)
  const [exportGroup, setExportGroup] = useState(ALL_DOCK_GROUPS)
  const [linkOpen, setLinkOpen] = useState(false)
  const [linkUrl, setLinkUrl] = useState('')
  const [linkError, setLinkError] = useState('')
  const [linkBusy, setLinkBusy] = useState(false)

  const refresh = useCallback(async () => {
    try {
      const [list, legacyList, disabled, auditList] = await Promise.all([
        extensionList(),
        extensionLegacyScan().catch(() => [] as LegacySkinEntry[]),
        extensionAllDisabled().catch(() => false),
        extensionAuditList(80).catch(() => [] as ExtensionAuditEntry[]),
      ])
      setExtensions(list)
      setLegacy(legacyList)
      setAllDisabled(disabled)
      setAudit(auditList)
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
      setExtensions([])
    }
  }, [])

  useEffect(() => {
    void refresh()
    let unlisten: (() => void) | undefined
    void listen('extension:changed', () => void refresh()).then((fn) => {
      unlisten = fn
    })
    return () => unlisten?.()
  }, [refresh])

  // 开发模式调试日志（bridge.log 环形缓冲）：3 秒刷新一次
  useEffect(() => {
    let alive = true
    const load = (): void => {
      void extensionDevLogs()
        .then((list) => {
          if (alive) setDevLogs(list)
        })
        .catch(() => {})
    }
    load()
    const timer = window.setInterval(load, 3000)
    return () => {
      alive = false
      window.clearInterval(timer)
    }
  }, [])

  /** 开发模式：选本地目录并加载（不复制文件，目录变化自动热重载） */
  const handleAddDev = async (): Promise<void> => {
    const dir = await pickDirectory('选择扩展开发目录（含 ext.json）')
    if (!dir) return
    setBusy(true)
    setNotice(null)
    try {
      const added = await extensionDevAdd(dir)
      await refresh()
      setNotice({
        kind: 'success',
        text: `已加载开发目录「${added.name}」(${added.id})，修改文件后会自动热重载`,
      })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  const handleDevReload = async (ext: ExtensionSummary): Promise<void> => {
    setNotice(null)
    try {
      const next = await extensionDevReload(ext.id)
      await refresh()
      setNotice({ kind: 'success', text: `已重载「${next.name}」v${next.version}` })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    }
  }

  const handleDevRemove = async (ext: ExtensionSummary): Promise<void> => {
    setNotice(null)
    try {
      await extensionDevRemove(ext.id)
      await refresh()
      setNotice({ kind: 'success', text: `已移除开发目录「${ext.name}」（磁盘文件未删除）` })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    }
  }

  /** 第一步：选包并扫描预览，不落盘 */
  const handlePick = async (): Promise<void> => {
    const path = await pickFile('选择扩展包（.petpack）', [
      { name: 'PetPack 扩展包', extensions: ['petpack'] },
    ])
    if (!path) return
    setBusy(true)
    setNotice(null)
    setAckHighRisk(false)
    try {
      const preview = await extensionInspect(path)
      setPendingImport({ path, preview })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  /** 第二步：确认后安装（后端会重新完整校验） */
  const handleInstall = async (): Promise<void> => {
    const pending = pendingImport
    if (!pending) return
    setBusy(true)
    setNotice(null)
    try {
      const installed = await extensionInstall(pending.path)
      discardIfDownloaded(pending)
      setPendingImport(null)
      await refresh()
      setNotice({
        kind: 'success',
        text: pending.preview.isUpgrade
          ? `已${pending.preview.installedVersion === installed.version ? '重装' : '升级'}「${installed.name}」v${installed.version}`
          : `已安装「${installed.name}」v${installed.version}`,
      })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  /** 来自链接下载的临时包在取消 / 安装完成后删除 */
  const discardIfDownloaded = (pending: PendingImport | null): void => {
    if (pending?.fromDownload) {
      void extensionDiscardDownload(pending.path).catch(() => {})
    }
  }

  const closePendingImport = (): void => {
    discardIfDownloaded(pendingImport)
    setPendingImport(null)
  }

  /** 打开「导出为 .petpack」对话框并读取当前皮肤 / 用户通道分组 */
  const openExportDialog = async (): Promise<void> => {
    setNotice(null)
    setExportOpen(true)
    setExportSkin(null)
    setExportSkinError('')
    setDockItems(null)
    setExportGroup(ALL_DOCK_GROUPS)
    try {
      const [cfg, skins] = await Promise.all([getConfig(), skinsList()])
      const current = skins.find((item) => item.id === cfg.currentSkin)
      if (current) {
        setExportSkin({ id: current.id, name: current.name })
      } else {
        setExportSkinError('当前没有可用皮肤，请先在皮肤页选择一个皮肤')
      }
    } catch (err) {
      setExportSkinError(describeError(err))
    }
    try {
      const items = await dockList()
      setDockItems(items.filter((item) => !item.id.startsWith('ext:')))
    } catch (err) {
      setDockItems([])
      setNotice({ kind: 'danger', text: `读取通道池失败：${describeError(err)}` })
    }
  }

  const handleExportSkin = async (): Promise<void> => {
    if (!exportSkin) return
    const target = await pickSaveFile(
      '导出当前皮肤为扩展包',
      `${exportSkin.name || exportSkin.id}.petpack`,
      [{ name: 'PetPack 扩展包', extensions: ['petpack'] }],
    )
    if (!target) return
    setBusy(true)
    setExportSkinError('')
    try {
      const bytes = await extensionExportSkin(exportSkin.id, target)
      setExportOpen(false)
      setNotice({
        kind: 'success',
        text: `已导出当前皮肤「${exportSkin.name}」(${formatBytes(bytes)})：${target}`,
      })
    } catch (err) {
      setExportSkinError(describeError(err))
    } finally {
      setBusy(false)
    }
  }

  const handleExportDock = async (): Promise<void> => {
    const group = exportGroup === ALL_DOCK_GROUPS ? null : exportGroup
    const safeName = group ? group.replace(/[\\/:*?"<>|]/g, '_') : '全部'
    const target = await pickSaveFile('导出通道包为扩展包', `dock-${safeName}.petpack`, [
      { name: 'PetPack 扩展包', extensions: ['petpack'] },
    ])
    if (!target) return
    setBusy(true)
    setNotice(null)
    try {
      const bytes = await extensionExportDock(group, target)
      setExportOpen(false)
      setNotice({
        kind: 'success',
        text: `已导出通道包${group ? `「${group}」` : '（全部用户条目）'} (${formatBytes(bytes)})：${target}`,
      })
    } catch (err) {
      setExportOpen(false)
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  /** 从 GitHub Release / Issue 附件链接下载 .petpack，随后走与本地导入相同的预览确认流程 */
  const handleLinkSubmit = async (): Promise<void> => {
    const url = linkUrl.trim()
    if (!url) return
    setLinkBusy(true)
    setLinkError('')
    let path = ''
    try {
      path = await extensionDownloadPack(url)
      const preview = await extensionInspect(path)
      setAckHighRisk(false)
      setPendingImport({ path, preview, fromDownload: true })
      setLinkOpen(false)
      setLinkUrl('')
    } catch (err) {
      if (path) void extensionDiscardDownload(path).catch(() => {})
      setLinkError(describeError(err))
    } finally {
      setLinkBusy(false)
    }
  }

  const handleToggle = async (ext: ExtensionSummary, enabled: boolean): Promise<void> => {
    setNotice(null)
    try {
      await extensionSetEnabled(ext.id, enabled)
      await refresh()
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    }
  }

  const handleExport = async (ext: ExtensionSummary): Promise<void> => {
    const target = await pickSaveFile('导出扩展包', `${ext.id}-${ext.version}.petpack`, [
      { name: 'PetPack 扩展包', extensions: ['petpack'] },
    ])
    if (!target) return
    setBusy(true)
    setNotice(null)
    try {
      const bytes = await extensionExport(ext.id, target)
      setNotice({
        kind: 'success',
        text: `已导出「${ext.name}」(${formatBytes(bytes)})：${target}`,
      })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  const handleDelete = async (): Promise<void> => {
    const ext = pendingDelete
    setPendingDelete(null)
    if (!ext) return
    setBusy(true)
    setNotice(null)
    try {
      await extensionUninstall(ext.id)
      await refresh()
      setNotice({ kind: 'success', text: `已卸载「${ext.name}」` })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  /** 一键禁用 / 恢复所有第三方扩展（运行时不再加载任何扩展脚本） */
  const handleToggleAll = async (disabled: boolean): Promise<void> => {
    setGlobalBusy(true)
    setNotice(null)
    try {
      const next = await extensionSetAllDisabled(disabled)
      setAllDisabled(next)
      await refresh()
      setNotice({
        kind: disabled ? 'warning' : 'success',
        text: disabled
          ? '已禁用所有第三方扩展：扩展脚本都不会加载，已安装内容与配置保留。'
          : '已恢复第三方扩展：已启用的扩展会重新加载。',
      })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setGlobalBusy(false)
    }
  }

  /** 导出权限审计日志为 CSV */
  const handleExportAudit = async (): Promise<void> => {
    const stamp = new Date()
    const pad = (n: number): string => String(n).padStart(2, '0')
    const name = `extensions-audit-${stamp.getFullYear()}${pad(stamp.getMonth() + 1)}${pad(stamp.getDate())}.csv`
    const target = await pickSaveFile('导出权限审计日志', name, [
      { name: 'CSV 表格', extensions: ['csv'] },
    ])
    if (!target) return
    setBusy(true)
    setNotice(null)
    try {
      const bytes = await extensionAuditExport(target)
      setNotice({
        kind: 'success',
        text: `已导出权限审计日志（${formatBytes(bytes)}）：${target}`,
      })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  const preview = pendingImport?.preview ?? null
  const hasHighRisk = preview?.permissions.some((p) => p.risk === 'high') ?? false

  const allExtensions = extensions ?? []
  const keyword = query.trim().toLowerCase()
  const filteredExtensions = allExtensions.filter((ext) => {
    if (listFilter === 'enabled' && !ext.enabled) return false
    if (listFilter === 'disabled' && ext.enabled) return false
    if (!keyword) return true
    return [ext.name, ext.id, ext.description ?? '', ext.author ?? ''].some((text) =>
      text.toLowerCase().includes(keyword),
    )
  })
  const userDockItems = dockItems ?? []
  const dockGroupCounts = userDockItems.reduce<Record<string, number>>((acc, item) => {
    const name = item.groupName.trim() || '默认'
    acc[name] = (acc[name] ?? 0) + 1
    return acc
  }, {})
  const dockGroupNames = Object.keys(dockGroupCounts)

  return (
    <div>
      <header className="mb-5">
        <div className="flex items-start justify-between gap-4">
          <div>
            <h1 className="text-base font-semibold text-foreground">扩展</h1>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
              安装与管理 .petpack 扩展包。含 runtime.entry 的扩展由沙箱 Worker
              运行，桥调用全部经宿主权限裁决。
            </p>
          </div>
          <Button
            variant="ghost"
            size="icon"
            aria-label="刷新扩展列表"
            title="刷新"
            onClick={() => void refresh()}
          >
            <RefreshCw className={cn('size-4', busy && 'animate-spin')} />
          </Button>
        </div>
        <div className="mt-3 flex flex-wrap items-center justify-end gap-1.5">
          <Button variant="outline" onClick={() => void openExportDialog()} disabled={busy}>
            <Download />
            导出
          </Button>
          <Button
            variant="outline"
            onClick={() => {
              setLinkOpen(true)
              setLinkError('')
              setLinkUrl('')
            }}
            disabled={busy}
          >
            <Link2 />
            从链接安装
          </Button>
          <Button variant="outline" onClick={() => void handleAddDev()} disabled={busy}>
            <FolderOpen />
            开发目录
          </Button>
          <Button onClick={() => void handlePick()} disabled={busy}>
            {busy ? <Spinner className="text-primary-foreground" /> : <Upload />}
            导入 .petpack
          </Button>
        </div>
      </header>

      <section className="mb-4 flex items-start justify-between gap-4 rounded-lg border border-border bg-card px-3.5 py-2.5">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-1.5 text-xs font-medium text-foreground">
            <ShieldAlert className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
            一键禁用所有第三方扩展
            {allDisabled && <Badge variant="warning">已全部禁用</Badge>}
          </div>
          <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
            开启后所有扩展脚本都不会加载，已安装内容与配置保留，可随时恢复。
          </p>
        </div>
        <Switch
          checked={allDisabled === true}
          disabled={globalBusy || allDisabled === null}
          onCheckedChange={(value) => void handleToggleAll(value)}
          aria-label="一键禁用所有第三方扩展"
        />
      </section>

      {notice && (
        <Alert
          variant={
            notice.kind === 'success' ? 'success' : notice.kind === 'warning' ? 'warning' : 'danger'
          }
          className="mb-4 whitespace-pre-line"
        >
          {notice.text}
        </Alert>
      )}

      {extensions !== null && extensions.length > 0 && (
        <div className="mb-3 flex flex-wrap items-center gap-2">
          <Input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="按名称 / id / 描述搜索"
            className="h-8 min-w-[180px] flex-1"
            spellCheck={false}
            autoComplete="off"
            aria-label="搜索扩展"
          />
          <div
            className="flex items-center gap-0.5 rounded-md border border-border bg-secondary/40 p-0.5"
            role="group"
            aria-label="按启用状态筛选"
          >
            {(
              [
                ['all', '全部'],
                ['enabled', '已启用'],
                ['disabled', '已禁用'],
              ] as const
            ).map(([value, label]) => (
              <button
                key={value}
                type="button"
                aria-pressed={listFilter === value}
                onClick={() => setListFilter(value)}
                className={cn(
                  'rounded px-2 py-1 text-[11px] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring',
                  listFilter === value
                    ? 'bg-background text-foreground shadow-sm'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {label}
              </button>
            ))}
          </div>
          <span className="text-[11px] text-muted-foreground">
            {filteredExtensions.length} / {allExtensions.length}
          </span>
        </div>
      )}

      {extensions === null ? (
        <LoadingBlock text="正在读取扩展列表…" />
      ) : extensions.length === 0 ? (
        <EmptyState
          icon={<Puzzle className="size-6" />}
          title="还没有安装扩展"
          description="选择一个 .petpack 扩展包（zip，根目录含 ext.json）。安装前会先扫描并列出它请求的权限。"
          action={
            <Button size="sm" variant="outline" onClick={() => void handlePick()} disabled={busy}>
              <FileArchive />
              选择 .petpack
            </Button>
          }
        />
      ) : filteredExtensions.length === 0 ? (
        <EmptyState
          icon={<Puzzle className="size-6" />}
          title="没有匹配的扩展"
          description="换个关键词，或把启用状态筛选切回「全部」。"
          action={
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                setQuery('')
                setListFilter('all')
              }}
            >
              清除筛选
            </Button>
          }
        />
      ) : (
        <ul className="space-y-2">
          {filteredExtensions.map((ext) => (
            <li
              key={ext.id}
              className={cn(
                'rounded-lg border border-border bg-card px-3.5 py-3 transition-opacity',
                !ext.enabled && 'opacity-65',
              )}
            >
              <div className="flex items-start gap-3">
                <ExtensionIcon dataUrl={ext.iconDataUrl} />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="truncate text-[13px] font-medium text-foreground">
                      {ext.name}
                    </span>
                    <Badge variant="outline">v{ext.version}</Badge>
                    {ext.source === 'builtin' && <Badge variant="default">官方</Badge>}
                    {ext.source === 'dev' && <Badge variant="warning">开发</Badge>}
                    <Badge variant="neutral">{KIND_LABEL[ext.type] ?? ext.type}</Badge>
                    {!ext.enabled && <Badge variant="warning">已禁用</Badge>}
                  </div>
                  <div className="mt-1 flex flex-wrap items-center gap-x-2.5 gap-y-0.5 text-[11px] text-muted-foreground">
                    {ext.author && <span>{ext.author}</span>}
                    <span className="font-mono">{ext.id}</span>
                    {ext.license && <span>{ext.license}</span>}
                  </div>
                  {ext.description && (
                    <p className="mt-1.5 text-xs leading-relaxed text-muted-foreground">
                      {ext.description}
                    </p>
                  )}
                  {ext.highlights.length > 0 && (
                    <p className="mt-1 flex flex-wrap gap-x-2 gap-y-0.5 text-[11px] text-muted-foreground">
                      {ext.highlights.map((line) => (
                        <span key={line}>{line}</span>
                      ))}
                    </p>
                  )}
                  <div className="mt-2 border-t border-border/70 pt-2">
                    <PermissionList permissions={ext.permissions} />
                  </div>
                </div>
                <div className="flex shrink-0 flex-col items-end gap-2">
                  <Switch
                    checked={ext.enabled}
                    onCheckedChange={(value) => void handleToggle(ext, value)}
                    aria-label={`${ext.enabled ? '禁用' : '启用'} ${ext.name}`}
                  />
                  {ext.source === 'dev' ? (
                    <div className="flex items-center gap-0.5">
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        title="重新加载开发目录"
                        aria-label={`重载 ${ext.name}`}
                        disabled={busy}
                        onClick={() => void handleDevReload(ext)}
                      >
                        <RefreshCw className="size-3.5 text-muted-foreground" />
                      </Button>
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        title="移除开发目录（不删磁盘文件）"
                        aria-label={`移除开发目录 ${ext.name}`}
                        disabled={busy}
                        onClick={() => void handleDevRemove(ext)}
                      >
                        <Trash2 className="size-3.5 text-muted-foreground" />
                      </Button>
                    </div>
                  ) : (
                    ext.source !== 'builtin' && (
                      <div className="flex items-center gap-0.5">
                        <Button
                          size="icon-sm"
                          variant="ghost"
                          title="导出为 .petpack"
                          aria-label={`导出 ${ext.name}`}
                          disabled={busy}
                          onClick={() => void handleExport(ext)}
                        >
                          <Download className="size-3.5 text-muted-foreground" />
                        </Button>
                        <Button
                          size="icon-sm"
                          variant="ghost"
                          title="卸载扩展"
                          aria-label={`卸载 ${ext.name}`}
                          disabled={busy}
                          onClick={() => setPendingDelete(ext)}
                        >
                          <Trash2 className="size-3.5 text-muted-foreground" />
                        </Button>
                      </div>
                    )
                  )}
                </div>
              </div>
            </li>
          ))}
        </ul>
      )}

      {legacy.length > 0 && (
        <section className="mt-8">
          <h2 className="text-[13px] font-medium text-foreground">旧版皮肤目录（兼容扫描）</h2>
          <p className="mt-1 text-[11px] leading-relaxed text-muted-foreground">
            在数据目录 <span className="font-mono">skins/&lt;id&gt;/skin.json</span>{' '}
            发现以下旧格式皮肤。此处只读展示，它们仍由「皮肤」页管理，尚未迁移为扩展。
          </p>
          <ul className="mt-2 space-y-1.5">
            {legacy.map((skin) => (
              <li
                key={skin.dir}
                className="flex items-start justify-between gap-3 rounded-md border border-dashed border-border px-3 py-2"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5">
                    <span className="truncate text-xs font-medium text-foreground">
                      {skin.name}
                    </span>
                    <Badge variant="outline">{skin.skinType}</Badge>
                    <Badge variant="neutral">旧格式</Badge>
                  </div>
                  <div className="mt-0.5 truncate text-[11px] text-muted-foreground">
                    <span className="font-mono">{skin.id}</span>
                    {skin.entry && (
                      <>
                        {' · '}
                        <span className="font-mono">{skin.entry}</span>
                      </>
                    )}
                  </div>
                </div>
                <span
                  className="max-w-[40%] shrink-0 truncate text-[11px] text-muted-foreground"
                  title={skin.dir}
                >
                  {skin.dir}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}

      {devLogs.length > 0 && (
        <section className="mt-8">
          <div className="mb-2 flex items-center justify-between gap-3">
            <h2 className="text-[13px] font-medium text-foreground">扩展调试日志</h2>
            <span className="text-[11px] text-muted-foreground">
              来自 bridge.log（最新 20 条，3 秒刷新）
            </span>
          </div>
          <ul className="max-h-[180px] space-y-1 overflow-y-auto rounded-lg border border-border bg-card px-3 py-2 font-mono text-[11px]">
            {devLogs.slice(0, 20).map((entry, index) => (
              <li key={`${entry.at}-${index}`} className="flex items-start gap-2">
                <Badge
                  variant={
                    entry.level === 'error'
                      ? 'danger'
                      : entry.level === 'warn'
                        ? 'warning'
                        : 'outline'
                  }
                >
                  {entry.level}
                </Badge>
                <span className="shrink-0 text-muted-foreground">{entry.id}</span>
                <span className="min-w-0 break-all text-foreground">{entry.message}</span>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section className="mt-8">
        <div className="flex items-start justify-between gap-4">
          <div>
            <h2 className="text-[13px] font-medium text-foreground">权限审计日志</h2>
            <p className="mt-1 text-[11px] leading-relaxed text-muted-foreground">
              每次扩展桥调用与自动禁用都会记一条（时间、扩展、能力、决策与脱敏摘要）。导出为 CSV
              便于检查，最新 80 条展示在这里。
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => void refresh()}
              title="刷新审计日志"
            >
              <RefreshCw className={cn('size-3.5', busy && 'animate-spin')} />
              刷新
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => void handleExportAudit()}
            >
              <Download className="size-3.5" />
              导出 CSV
            </Button>
          </div>
        </div>
        {audit.length === 0 ? (
          <p className="mt-2 rounded-lg border border-dashed border-border px-3 py-4 text-center text-[11px] text-muted-foreground">
            暂无权限调用记录
          </p>
        ) : (
          <div className="mt-2 max-h-[260px] divide-y divide-border overflow-y-auto rounded-lg border border-border bg-card">
            {audit.map((entry) => {
              const meta = decisionMeta(entry.decision)
              return (
                <div key={entry.id} className="flex items-start gap-2 px-3 py-1.5 text-[11px]">
                  <span
                    className="w-[104px] shrink-0 whitespace-nowrap font-mono text-muted-foreground"
                    title={new Date(entry.ts).toLocaleString()}
                  >
                    {formatAuditTime(entry.ts)}
                  </span>
                  <span
                    className="w-[128px] shrink-0 truncate font-mono text-foreground"
                    title={entry.extensionId}
                  >
                    {entry.extensionId}
                  </span>
                  <span
                    className="w-[92px] shrink-0 truncate font-mono text-muted-foreground"
                    title={entry.capability}
                  >
                    {entry.capability}
                  </span>
                  <span
                    className="min-w-0 flex-1 truncate text-muted-foreground"
                    title={entry.detail}
                  >
                    {entry.detail || '—'}
                  </span>
                  <Badge variant={meta.variant} className="shrink-0">
                    {meta.label}
                  </Badge>
                </div>
              )
            })}
          </div>
        )}
      </section>

      <p className="mt-5 text-[11px] leading-relaxed text-muted-foreground">
        扩展包来自第三方时请自行判断来源与授权。权限列表只是声明：运行期由宿主 PermissionBroker
        逐次裁决，中风险首次确认、高风险每次确认，桥调用全部记入上方审计日志。
      </p>

      {/* 安装确认：展示清单摘要、贡献项与人类可读权限清单 */}
      <Dialog
        open={pendingImport !== null}
        onOpenChange={(open) => {
          if (!open && !busy) closePendingImport()
        }}
      >
        <DialogContent className="max-w-[480px]">
          <DialogHeader>
            <DialogTitle>{preview?.isUpgrade ? '确认覆盖安装' : '确认安装扩展'}</DialogTitle>
            <DialogDescription>
              已通过静态扫描。请确认扩展身份、贡献内容与它请求的权限后再安装。
            </DialogDescription>
          </DialogHeader>

          {preview && (
            <div className="space-y-3">
              <div className="flex items-start gap-3">
                <ExtensionIcon dataUrl={preview.iconDataUrl} size={44} />
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="truncate text-[13px] font-medium text-foreground">
                      {preview.name}
                    </span>
                    <Badge variant="outline">v{preview.version}</Badge>
                    <Badge variant="neutral">{KIND_LABEL[preview.type] ?? preview.type}</Badge>
                  </div>
                  <div className="mt-0.5 text-[11px] text-muted-foreground">
                    {preview.author ?? '未署名作者'} ·{' '}
                    <span className="font-mono">{preview.id}</span>
                    {preview.license && <> · {preview.license}</>}
                  </div>
                  {preview.description && (
                    <p className="mt-1.5 text-xs leading-relaxed text-muted-foreground">
                      {preview.description}
                    </p>
                  )}
                </div>
              </div>

              <dl className="space-y-1 rounded-md border border-border bg-secondary/40 px-3 py-2.5 text-[12px]">
                <div className="flex gap-2">
                  <dt className="w-[58px] shrink-0 text-muted-foreground">包含内容</dt>
                  <dd className="min-w-0 flex-1 text-foreground">
                    {preview.highlights.length > 0 ? preview.highlights.join('、') : '—'}
                  </dd>
                </div>
                <div className="flex gap-2">
                  <dt className="w-[58px] shrink-0 text-muted-foreground">体积</dt>
                  <dd className="min-w-0 flex-1 text-foreground">
                    {preview.fileCount} 个文件 · 包体 {formatBytes(preview.packageBytes)} · 解压后{' '}
                    {formatBytes(preview.unpackedBytes)}
                  </dd>
                </div>
                <div className="flex gap-2">
                  <dt className="w-[58px] shrink-0 text-muted-foreground">版本要求</dt>
                  <dd className="min-w-0 flex-1 text-foreground">
                    宿主 {preview.requires.desktoppet} · 扩展 API v{preview.requires.api}
                  </dd>
                </div>
                {preview.installedVersion && (
                  <div className="flex gap-2">
                    <dt className="w-[58px] shrink-0 text-muted-foreground">已安装</dt>
                    <dd className="min-w-0 flex-1 text-foreground">v{preview.installedVersion}</dd>
                  </div>
                )}
              </dl>

              <div>
                <div className="mb-1.5 text-[12px] font-medium text-foreground">
                  这个扩展请求的权限
                </div>
                <div className="rounded-md border border-border px-3 py-2.5">
                  <PermissionList permissions={preview.permissions} />
                </div>
              </div>

              {preview.warnings.map((warning) => (
                <Alert key={warning} variant="warning">
                  {warning}
                </Alert>
              ))}

              {hasHighRisk && (
                <Alert variant="danger" title="包含高风险权限">
                  <p className="leading-relaxed">
                    它请求了「执行系统命令」等高危能力。即使安装，运行期也会逐次确认；请只安装你信任来源的扩展。
                  </p>
                  <label className="mt-2 flex items-center justify-between gap-3 rounded-md border border-border bg-card px-2.5 py-2">
                    <span className="text-[12px] text-foreground">我已了解风险并信任这个扩展</span>
                    <Switch
                      checked={ackHighRisk}
                      onCheckedChange={setAckHighRisk}
                      aria-label="确认信任并接受高风险权限"
                    />
                  </label>
                </Alert>
              )}
            </div>
          )}

          <DialogFooter>
            <Button variant="ghost" disabled={busy} onClick={closePendingImport}>
              取消
            </Button>
            <Button
              disabled={busy || (hasHighRisk && !ackHighRisk)}
              onClick={() => void handleInstall()}
            >
              {busy && <Spinner className="text-primary-foreground" />}
              {preview?.isUpgrade ? '覆盖安装' : '安装'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 卸载确认 */}
      <Dialog
        open={pendingDelete !== null}
        onOpenChange={(open) => !open && setPendingDelete(null)}
      >
        <DialogContent className="max-w-[420px]">
          <DialogHeader>
            <DialogTitle>卸载扩展？</DialogTitle>
            <DialogDescription>
              「{pendingDelete?.name}」及其扩展目录（extensions/{pendingDelete?.id}
              ）会一起删除，且不可恢复。已导出的 .petpack 不受影响。
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setPendingDelete(null)}>
              取消
            </Button>
            <Button variant="destructive" onClick={() => void handleDelete()}>
              卸载
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 导出为 .petpack：当前皮肤 / 通道包 */}
      <Dialog
        open={exportOpen}
        onOpenChange={(open) => {
          if (!open && !busy) setExportOpen(false)
        }}
      >
        <DialogContent className="max-w-[480px]">
          <DialogHeader>
            <DialogTitle>导出为 .petpack</DialogTitle>
            <DialogDescription>
              导出当前宠物皮肤素材，或你通道池里自己的条目（扩展贡献的条目不会导出）。导出物会自检一遍，确保能重新安装。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-3">
            <div className="rounded-lg border border-border bg-card p-3">
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="text-xs font-medium text-foreground">当前皮肤</div>
                  <p className="mt-0.5 truncate text-[11px] text-muted-foreground">
                    {exportSkin
                      ? `${exportSkin.name}（${exportSkin.id}）`
                      : exportSkinError
                        ? '不可用'
                        : '正在读取当前皮肤…'}
                  </p>
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy || !exportSkin}
                  onClick={() => void handleExportSkin()}
                >
                  导出皮肤
                </Button>
              </div>
              {exportSkinError && (
                <p className="mt-2 text-[11px] leading-relaxed text-destructive" role="alert">
                  {exportSkinError}
                </p>
              )}
            </div>
            <div className="rounded-lg border border-border bg-card p-3">
              <div className="text-xs font-medium text-foreground">通道包</div>
              <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
                {dockItems === null
                  ? '正在读取通道池…'
                  : `你自己的通道条目共 ${userDockItems.length} 项；app 启动参数不会保留，folder 会导出为 file。`}
              </p>
              <div className="mt-2 flex items-center gap-2">
                <Select
                  value={exportGroup}
                  onValueChange={setExportGroup}
                  disabled={busy || dockItems === null || userDockItems.length === 0}
                >
                  <SelectTrigger aria-label="通道包分组" className="min-w-0 flex-1">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value={ALL_DOCK_GROUPS}>
                      全部用户条目（{userDockItems.length}）
                    </SelectItem>
                    {dockGroupNames.map((name) => (
                      <SelectItem key={name} value={name}>
                        {name}（{dockGroupCounts[name]}）
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy || userDockItems.length === 0}
                  onClick={() => void handleExportDock()}
                >
                  导出通道包
                </Button>
              </div>
            </div>
          </div>
          <DialogFooter>
            <Button variant="ghost" disabled={busy} onClick={() => setExportOpen(false)}>
              关闭
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 从 GitHub 链接安装 */}
      <Dialog
        open={linkOpen}
        onOpenChange={(open) => {
          if (!open && !linkBusy) {
            setLinkOpen(false)
            setLinkError('')
          }
        }}
      >
        <DialogContent className="max-w-[480px]">
          <DialogHeader>
            <DialogTitle>从链接安装扩展</DialogTitle>
            <DialogDescription>
              粘贴 GitHub Release 资源或 Issue 附件里的 .petpack
              直链。下载后仍会先扫描预览、列出权限，确认后才安装。
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-2">
            <Input
              value={linkUrl}
              onChange={(event) => {
                setLinkUrl(event.target.value)
                if (linkError) setLinkError('')
              }}
              placeholder="https://github.com/<owner>/<repo>/releases/download/<tag>/<name>.petpack"
              spellCheck={false}
              autoComplete="off"
              aria-label="扩展包下载链接"
            />
            <p className="text-[11px] leading-relaxed text-muted-foreground">
              只允许 github.com 与 *.githubusercontent.com 的 HTTPS 地址（最多跟随 6 次重定向，最大
              100 MB）。下载文件只作临时缓存，取消或安装完成后自动删除。
            </p>
            {linkError && (
              <p className="text-[11px] leading-relaxed text-destructive" role="alert">
                {linkError}
              </p>
            )}
          </div>
          <DialogFooter>
            <Button variant="ghost" disabled={linkBusy} onClick={() => setLinkOpen(false)}>
              取消
            </Button>
            <Button disabled={linkBusy || !linkUrl.trim()} onClick={() => void handleLinkSubmit()}>
              {linkBusy ? <Spinner className="text-primary-foreground" /> : <Link2 />}
              下载并校验
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
