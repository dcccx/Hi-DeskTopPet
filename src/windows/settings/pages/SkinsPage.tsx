import { useCallback, useEffect, useState } from 'react'
import { convertFileSrc } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { CheckCircle2, ChevronRight, FolderOpen, ImageOff, Plus, Trash2 } from 'lucide-react'

import {
  describeError,
  getConfig,
  pickDirectory,
  runtimesResolve,
  scanSkinDir,
  skinsActivate,
  skinsImport,
  skinsList,
  skinsRemove,
  type SkinRecord,
  type SkinScanResult,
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
  LoadingBlock,
  Spinner,
  cn,
} from '@/ui'
import { RuntimesPage } from './RuntimesPage'

/**
 * 皮肤
 *
 * 流程：选目录 → **扫描预览**（类型 / 入口 / 版本 / 动画）→ 确认 → 复制必需文件到
 * 应用皮肤目录（`pet_skin/`）并入库。中间那步不能省：扫错目录（比如选到了上一级）时，
 * 直接入库等于往列表里塞一条永远加载不出来的记录，用户还得自己找出是哪条删掉。
 *
 * 导入后不再依赖原目录（只复制这份皮肤真正用到的文件）；Spine 素材版本高于 3.8 时
 * 在确认弹窗里询问是否降级到 3.8.99（骨架 + 4.x 图集与贴图缩放）：同意才降级，
 * 不同意则原样导入，按素材自身主版本选运行时。
 */
export function SkinsPage() {
  const [skins, setSkins] = useState<SkinRecord[] | null>(null)
  const [currentId, setCurrentId] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [pendingDelete, setPendingDelete] = useState<SkinRecord | null>(null)
  const [pendingImport, setPendingImport] = useState<{
    dir: string
    scan: SkinScanResult
    /** Spine 素材 >3.8：原版本，供用户选择是否降级 */
    downgradeFrom: string | null
    /** 版本 >3.8 但超出内置转换器范围（最高 4.2），无法降级，只能原样导入 */
    downgradeUnsupported: boolean
    /** 同意降级后目标为 3.8.99（主版本 3），本机是否缺 3.x 运行时 */
    downgradeMissing: boolean
    /** 原样导入的目标版本（素材自身主版本），本机是否缺失 */
    directTarget: { major: number; version: string } | null
    directMissing: boolean
  } | null>(null)
  const [notice, setNotice] = useState<{
    kind: 'success' | 'warning' | 'danger'
    text: string
  } | null>(null)

  const refresh = useCallback(async () => {
    try {
      const [list, config] = await Promise.all([skinsList(), getConfig()])
      setSkins(list)
      setCurrentId(config.currentSkin ?? null)
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
      setSkins([])
    }
  }, [])

  useEffect(() => {
    void refresh()
    const unlisteners: (() => void)[] = []
    void listen('skins:changed', () => void refresh()).then((fn) => unlisteners.push(fn))
    // 缩略图是宠物窗口异步补上的，单独一个事件，避免与「列表变化」混在一起
    void listen('skins:thumbnail', () => void refresh()).then((fn) => unlisteners.push(fn))
    return () => {
      for (const fn of unlisteners) fn()
    }
  }, [refresh])

  /** 第一步：选目录并扫描，先不落库 */
  const handlePick = async (): Promise<void> => {
    const dir = await pickDirectory('选择皮肤素材目录（Spine / Live2D / 图片）')
    if (!dir) return

    setBusy(true)
    setNotice(null)
    try {
      const scan = await scanSkinDir(dir)
      const version = scan.spineVersion
      const downgradeFrom =
        version && scan.skinType === 'spine' && spineWillDowngrade(version.version)
          ? version.version
          : null
      const downgradeUnsupported = downgradeFrom ? !spineCanDowngrade(downgradeFrom) : false
      const directTarget = version ? { major: version.major, version: version.version } : null
      // 两路目标版本分别查本机运行时：降级后是 3.8.99（主版本 3），原样导入用素材自身主版本
      const [downgradePack, directPack] = await Promise.all([
        downgradeFrom && !downgradeUnsupported
          ? runtimesResolve(3).catch(() => null)
          : Promise.resolve(null),
        directTarget
          ? runtimesResolve(directTarget.major).catch(() => null)
          : Promise.resolve(null),
      ])
      setPendingImport({
        dir,
        scan,
        downgradeFrom,
        downgradeUnsupported,
        downgradeMissing: Boolean(downgradeFrom && !downgradeUnsupported && !downgradePack),
        directTarget,
        directMissing: Boolean(directTarget && !directPack),
      })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  /** 第二步：确认后入库（`downgrade` 为用户在弹窗里的选择，仅 >3.8 的 Spine 素材会询问） */
  const handleConfirmImport = async (downgrade: boolean): Promise<void> => {
    const pending = pendingImport
    setPendingImport(null)
    if (!pending) return

    const useDowngrade = Boolean(
      downgrade && pending.downgradeFrom && !pending.downgradeUnsupported,
    )
    setBusy(true)
    try {
      const record = await skinsImport(pending.dir, useDowngrade)
      await refresh()
      const gap = useDowngrade
        ? pending.downgradeMissing
          ? { major: 3, version: '3.8.99' }
          : null
        : pending.directMissing
          ? pending.directTarget
          : null
      const downgradedFrom =
        useDowngrade &&
        pending.downgradeFrom &&
        record.spineVersion &&
        record.spineVersion !== pending.downgradeFrom
          ? pending.downgradeFrom
          : null
      const skippedDowngrade =
        !useDowngrade && pending.downgradeFrom && record.spineVersion === pending.downgradeFrom
      const detail = downgradedFrom
        ? ` · Spine ${downgradedFrom} 已降级到 ${record.spineVersion}`
        : skippedDowngrade
          ? ` · Spine ${record.spineVersion} 原样导入（未降级）`
          : describeKind(record)
      setNotice(
        gap
          ? {
              kind: 'warning',
              text:
                `已导入「${record.name}」${detail}，但还缺 Spine ${gap.major}.x 运行时` +
                `（需要 ${gap.version}）。到「渲染器」页导入后再切到它。`,
            }
          : {
              kind: 'success',
              text: `已导入「${record.name}」${detail}（已复制到 pet_skin）`,
            },
      )
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  const handleActivate = async (record: SkinRecord): Promise<void> => {
    setNotice(null)
    try {
      await skinsActivate(record.id)
      setCurrentId(record.id)
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    }
  }

  const handleDelete = async (): Promise<void> => {
    const record = pendingDelete
    setPendingDelete(null)
    if (!record) return
    try {
      await skinsRemove(record.id)
      await refresh()
      setNotice({ kind: 'success', text: `已从列表移除「${record.name}」（pet_skin 副本已删除）` })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    }
  }

  return (
    <div>
      <header className="mb-5 flex items-start justify-between gap-6">
        <div>
          <h1 className="text-base font-semibold text-foreground">皮肤</h1>
          <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
            导入时把必需文件复制到应用目录（pet_skin），不再指向原始目录；Spine 高于 3.8
            会先询问是否降级到 3.8.99。
          </p>
        </div>
        <Button onClick={() => void handlePick()} disabled={busy}>
          {busy ? <Spinner className="text-primary-foreground" /> : <Plus />}
          导入皮肤
        </Button>
      </header>

      {notice && (
        <Alert
          variant={
            notice.kind === 'success' ? 'success' : notice.kind === 'warning' ? 'warning' : 'danger'
          }
          className="mb-4"
        >
          {notice.text}
        </Alert>
      )}

      {skins === null ? (
        <LoadingBlock text="正在读取皮肤列表…" />
      ) : skins.length === 0 ? (
        <EmptyState
          icon={<ImageOff className="size-6" />}
          title="还没有导入任何皮肤"
          description="选择一个包含 Spine 素材（.json / .skel + .atlas + 贴图）或 Live2D 模型（.model3.json）的目录。"
          action={
            <Button size="sm" variant="outline" onClick={() => void handlePick()}>
              <FolderOpen />
              选择目录
            </Button>
          }
        />
      ) : (
        <ul className="space-y-2">
          {skins.map((skin) => {
            const active = skin.id === currentId
            return (
              <li
                key={skin.id}
                className={cn(
                  'rounded-lg border px-3.5 py-3 transition-colors duration-150',
                  active ? 'border-primary/50 bg-accent/40' : 'border-border bg-card',
                )}
              >
                <div className="flex items-start justify-between gap-3">
                  <SkinThumb record={skin} />
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="truncate text-[13px] font-medium text-foreground">
                        {skin.name}
                      </span>
                      {/* Spine 用版本徽标即可，再叠一个类型徽标会变成「Spine Spine 4.0.47」 */}
                      {skin.skinType === 'spine' ? (
                        skin.spineVersion ? (
                          <Badge variant="outline">Spine {skin.spineVersion}</Badge>
                        ) : (
                          <Badge variant="outline">Spine</Badge>
                        )
                      ) : (
                        <Badge variant="neutral">{typeLabel(skin.skinType)}</Badge>
                      )}
                      {skin.extensionId && <Badge variant="outline">扩展</Badge>}
                      {active && (
                        <Badge variant="default">
                          <CheckCircle2 className="size-3" />
                          当前
                        </Badge>
                      )}
                    </div>

                    <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] text-muted-foreground">
                      <span className="numeric">{skin.entry}</span>
                      {skin.animations.length > 0 && <span>{skin.animations.length} 个动画</span>}
                      <span className="truncate" title={skin.dir}>
                        {skin.dir}
                      </span>
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-1.5">
                    {!active && (
                      <Button size="sm" variant="outline" onClick={() => void handleActivate(skin)}>
                        设为当前
                      </Button>
                    )}
                    {!skin.extensionId && (
                      <Button
                        size="icon-sm"
                        variant="ghost"
                        aria-label={`移除 ${skin.name}`}
                        title="从列表移除"
                        onClick={() => setPendingDelete(skin)}
                      >
                        <Trash2 className="size-3.5 text-muted-foreground" />
                      </Button>
                    )}
                  </div>
                </div>
              </li>
            )
          })}
        </ul>
      )}

      <p className="mt-5 text-[11px] leading-relaxed text-muted-foreground">
        素材版权由你自行负责。来自商业游戏的角色资源请仅本地自用， 不要随皮肤包或应用分发。
      </p>

      <Dialog
        open={pendingImport !== null}
        onOpenChange={(open) => !open && setPendingImport(null)}
      >
        <DialogContent className="max-w-[440px]">
          <DialogHeader>
            <DialogTitle>确认导入</DialogTitle>
            <DialogDescription>
              已扫描到下列素材。确认后会把这份皮肤必需的文件复制到应用皮肤目录（pet_skin）并登记，
              之后不再依赖原目录。
            </DialogDescription>
          </DialogHeader>

          {pendingImport && <ScanSummary dir={pendingImport.dir} scan={pendingImport.scan} />}

          {pendingImport?.downgradeFrom &&
            (pendingImport.downgradeUnsupported ? (
              <Alert
                variant="warning"
                className="mt-3"
                title={`Spine ${pendingImport.downgradeFrom} 高于 3.8`}
              >
                内置转换器最高支持 Spine 4.2，无法降级，将按原样导入。
              </Alert>
            ) : (
              <Alert
                variant="info"
                className="mt-3"
                title={`是否把 Spine ${pendingImport.downgradeFrom} 降级到 3.8.99？`}
              >
                同意：自动转换骨架、4.x 图集与贴图（版本差异可能带来轻微动画细节变化），复用 3.8
                运行时；不同意：原样导入，需要 Spine {pendingImport.directTarget?.major ?? 4}.x
                运行时。
              </Alert>
            ))}

          {pendingImport?.downgradeFrom &&
            !pendingImport.downgradeUnsupported &&
            (pendingImport.downgradeMissing || pendingImport.directMissing) && (
              <Alert variant="warning" className="mt-3" title="缺失的运行时">
                <ul className="list-disc space-y-0.5 pl-4">
                  {pendingImport.downgradeMissing && (
                    <li>
                      本机缺 Spine 3.x 运行时（需要 3.8.99）：同意降级后需先到「渲染器」页导入 3.x
                      运行时才能加载。
                    </li>
                  )}
                  {pendingImport.directMissing && pendingImport.directTarget && (
                    <li>
                      本机缺 Spine {pendingImport.directTarget.major}.x 运行时（需要{' '}
                      {pendingImport.directTarget.version}）：不降级直接导入后需先到「渲染器」页导入{' '}
                      {pendingImport.directTarget.major}.x 运行时才能加载。
                    </li>
                  )}
                </ul>
              </Alert>
            )}

          {pendingImport?.directMissing &&
            (!pendingImport.downgradeFrom || pendingImport.downgradeUnsupported) && (
              <Alert variant="warning" className="mt-3" title="还缺运行时">
                需要 Spine {pendingImport.directTarget?.major}.x 运行时 （
                {pendingImport.directTarget?.version}），本机还没有。现在可以照常导入，
                但切到它之前要先到「渲染器」页导入 {pendingImport.directTarget?.major}.x
                的运行时，否则宠物会提示「皮肤加载失败」。
              </Alert>
            )}

          <DialogFooter>
            <Button variant="ghost" onClick={() => setPendingImport(null)}>
              取消
            </Button>
            {pendingImport?.downgradeFrom && !pendingImport.downgradeUnsupported ? (
              <>
                <Button variant="outline" onClick={() => void handleConfirmImport(false)}>
                  不降级，直接导入
                </Button>
                <Button onClick={() => void handleConfirmImport(true)}>同意并降级导入</Button>
              </>
            ) : (
              <Button onClick={() => void handleConfirmImport(false)}>导入</Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog
        open={pendingDelete !== null}
        onOpenChange={(open) => !open && setPendingDelete(null)}
      >
        <DialogContent className="max-w-[420px]">
          <DialogHeader>
            <DialogTitle>从列表移除？</DialogTitle>
            <DialogDescription>
              「{pendingDelete?.name}」会从列表移除，并删除复制到 pet_skin
              的素材副本（原始素材目录不受影响； 如果是直接放进 pet_skin 的目录，该目录会被删除）。
              如果它正在使用中，宠物会回退到第一个可用皮肤。
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setPendingDelete(null)}>
              取消
            </Button>
            <Button variant="destructive" onClick={() => void handleDelete()}>
              移除
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* 诊断信息：原先独立的「渲染器」页整块搬到这里（docs/02 §6）。
          只有 Spine 素材需要装运行时，Live2D / 视频 / 序列帧用户永远不用展开它。 */}
      <section className="mt-9">
        <details className="group rounded-lg border border-border bg-card">
          <summary className="flex cursor-pointer list-none items-center gap-2 px-3.5 py-3 text-[13px] font-medium text-foreground [&::-webkit-details-marker]:hidden">
            <ChevronRight className="size-3.5 shrink-0 text-muted-foreground transition-transform group-open:rotate-90" />
            诊断信息 · Spine 运行时
            <span className="ml-auto text-[11px] font-normal text-muted-foreground">
              只有 Spine 素材才需要
            </span>
          </summary>
          <div className="border-t border-border px-3.5 py-4">
            <RuntimesPage embedded />
          </div>
        </details>
      </section>
    </div>
  )
}

function typeLabel(type: SkinRecord['skinType']): string {
  const map: Record<SkinRecord['skinType'], string> = {
    spine: 'Spine',
    live2d: 'Live2D',
    model3d: '3D',
    video: '视频',
    frames: '序列帧',
    static: '静态图',
  }
  return map[type]
}

/**
 * 皮肤缩略图
 *
 * 缩略图由宠物窗口在加载成功后截取。从未启用过的皮肤没有图，
 * 显示类型占位符 —— 比画一张与实物不符的示意图诚实。
 */
function SkinThumb({ record }: { record: SkinRecord }) {
  if (record.thumbPath) {
    return (
      <img
        src={convertFileSrc(record.thumbPath)}
        alt=""
        width={44}
        height={58}
        loading="lazy"
        className="shrink-0 rounded-md border border-border bg-secondary/40 object-contain"
      />
    )
  }
  return (
    <div
      aria-hidden
      className="flex h-[58px] w-11 shrink-0 items-center justify-center rounded-md border border-dashed border-border bg-secondary/30 text-[10px] text-muted-foreground"
      title="设为当前后自动生成缩略图"
    >
      {typeLabel(record.skinType)}
    </div>
  )
}

/** 导入前的扫描结果摘要 */
function ScanSummary({ dir, scan }: { dir: string; scan: SkinScanResult }) {
  const version = scan.spineVersion
    ? `Spine ${scan.spineVersion.version}（${scan.spineVersion.detectedFrom} 推断）`
    : null

  return (
    <dl className="mb-1 space-y-1.5 rounded-md border border-border bg-secondary/40 px-3 py-2.5 text-[12px]">
      <Row label="类型" value={typeLabel(scan.skinType)} />
      <Row label="入口" value={scan.entry} numeric />
      {version && <Row label="版本" value={version} />}
      <Row
        label={scan.skinType === 'live2d' ? '动作组' : '动画'}
        value={`${scan.animations.length} 个`}
      />
      {scan.expressions && scan.expressions.length > 0 && (
        <Row label="表情" value={`${scan.expressions.length} 个`} />
      )}
      {scan.frames && <Row label="帧数" value={describeFrames(scan.frames)} />}
      {scan.actions && scan.actions.length > 0 && (
        <Row label="可切换动作" value={`${scan.actions.length} 个（右键「动作」）`} />
      )}
      {scan.candidates.length > 1 && (
        <Row label="其它候选" value={scan.candidates.slice(1).join('、')} numeric />
      )}
      <Row label="目录" value={dir} numeric />
    </dl>
  )
}

function Row({ label, value, numeric }: { label: string; value: string; numeric?: boolean }) {
  return (
    <div className="flex gap-3">
      <dt className="w-14 shrink-0 text-muted-foreground">{label}</dt>
      <dd className={cn('min-w-0 break-all text-foreground', numeric && 'numeric')}>{value}</dd>
    </div>
  )
}

/** Spine 版本是否高于 3.8（与后端 `spine_convert::needs_downgrade` 同口径） */
function spineWillDowngrade(version: string): boolean {
  const [major, minor] = parseSpineVersion(version)
  return major > 3 || (major === 3 && minor > 8)
}

/** 内置转换器是否支持降级（与后端 `spine_convert::supported_for_downgrade` 同口径，覆盖 4.0–4.2） */
function spineCanDowngrade(version: string): boolean {
  const [major, minor] = parseSpineVersion(version)
  return (major === 4 && minor <= 2) || (major === 3 && minor > 8)
}

function parseSpineVersion(version: string): [number, number] {
  const [major = 0, minor = 0] = version.split('.').map((part) => Number(part) || 0)
  return [major, minor]
}

function describeKind(record: SkinRecord): string {
  if (record.skinType === 'frames' && record.frames) {
    return ` · ${describeFrames(record.frames)}`
  }
  if (record.skinType !== 'spine') return ''
  const version = record.spineVersion ? ` · Spine ${record.spineVersion}` : ''
  return `${version} · ${record.animations.length} 个动画`
}

/** 帧配置的人类可读描述，例如「12 帧 · 12 fps · 网格 4×3」 */
function describeFrames(spec: NonNullable<SkinRecord['frames']>): string {
  if (spec.mode === 'grid') {
    return `${spec.cols * spec.rows} 帧 · ${spec.fps} fps · 网格 ${spec.cols}×${spec.rows}`
  }
  return `${spec.files.length} 帧 · ${spec.fps} fps`
}
