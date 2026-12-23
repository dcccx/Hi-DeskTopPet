import { useCallback, useEffect, useState } from 'react'
import { Boxes, ChevronRight, FolderOpen, Info, Trash2 } from 'lucide-react'

import {
  describeError,
  pickDirectory,
  runtimesImportSpine,
  runtimesList,
  runtimesRemove,
  type RuntimePack,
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

/**
 * 渲染器（Spine 运行时）
 *
 * Spine 运行时受 Editor 许可约束，不能随安装包分发，所以由用户自备、
 * 导入到应用数据目录。
 *
 * **2026-12-14 起不再是独立页**：Spine / Live2D 适配器是开发概念，不该占一级导航。
 * 整块内容降级为「皮肤」页底部的「诊断信息」折叠区，`embedded` 为真时省掉自己的大标题，
 * 只保留导入按钮与清单 —— 折叠区的标题已经说明了这里是什么。
 */
export function RuntimesPage({ embedded = false }: { embedded?: boolean } = {}) {
  const [packs, setPacks] = useState<RuntimePack[] | null>(null)
  const [busy, setBusy] = useState(false)
  const [pendingDelete, setPendingDelete] = useState<RuntimePack | null>(null)
  // 导入指南（许可说明 + 三步教程 + 版本对照 + 排查）默认收起，点「导入指南」才展开
  const [guideOpen, setGuideOpen] = useState(false)
  const [notice, setNotice] = useState<{
    kind: 'success' | 'warning' | 'danger'
    text: string
    details?: string[]
  } | null>(null)

  const refresh = useCallback(async () => {
    try {
      setPacks(await runtimesList('spine'))
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
      setPacks([])
    }
  }, [])

  useEffect(() => {
    void refresh()
  }, [refresh])

  const handleImport = async (): Promise<void> => {
    const dir = await pickDirectory('选择 Spine 运行时目录（含 spine-canvas.min.js）')
    if (!dir) return

    setBusy(true)
    setNotice(null)
    try {
      const result = await runtimesImportSpine(dir)
      await refresh()
      setNotice({
        kind: result.warnings.length > 0 ? 'warning' : 'success',
        text: `已导入 Spine ${result.pack.version}（${result.pack.renderer}）`,
        details: result.warnings,
      })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    } finally {
      setBusy(false)
    }
  }

  const handleDelete = async (): Promise<void> => {
    const pack = pendingDelete
    setPendingDelete(null)
    if (!pack) return
    try {
      await runtimesRemove('spine', pack.version)
      await refresh()
      setNotice({ kind: 'success', text: `已删除运行时 ${pack.version}` })
    } catch (err) {
      setNotice({ kind: 'danger', text: describeError(err) })
    }
  }

  return (
    <div>
      <header
        className={
          embedded
            ? 'mb-4 flex items-center justify-between gap-4'
            : 'mb-5 flex items-start justify-between gap-6'
        }
      >
        {embedded ? (
          <p className="text-[11px] leading-relaxed text-muted-foreground">
            Spine 素材需要对应主版本的运行时：3.8 / 4.0 / 4.3 均已支持，可同时安装多个。
          </p>
        ) : (
          <div>
            <h1 className="text-base font-semibold text-foreground">渲染器</h1>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
              Spine 素材需要对应主版本的运行时。3.8 / 4.0 / 4.3 均已支持，可同时安装多个；
              导入步骤见「导入指南」。
            </p>
          </div>
        )}
        <div className="flex shrink-0 items-center gap-2">
          <Button
            variant="outline"
            size={embedded ? 'sm' : 'default'}
            aria-expanded={guideOpen}
            onClick={() => setGuideOpen((open) => !open)}
          >
            <ChevronRight
              className={cn('transition-transform duration-150', guideOpen && 'rotate-90')}
            />
            导入指南
          </Button>
          <Button
            onClick={() => void handleImport()}
            disabled={busy}
            size={embedded ? 'sm' : 'default'}
          >
            {busy ? <Spinner className="text-primary-foreground" /> : <FolderOpen />}
            导入运行时
          </Button>
        </div>
      </header>

      {guideOpen && (
        <Alert variant="info" className="mb-4" title="为什么需要你自己准备运行时">
          Spine Runtime 采用 Editor 许可：使用它需要你本人持有 Spine Editor
          许可，且再分发时必须附带许可声明。
          因此本应用不内置运行时，只从你指定的目录复制到应用数据目录。素材（.json / .skel / .atlas /
          .png） 不需要这一步，可以直接导入。
        </Alert>
      )}

      {notice && (
        <Alert
          variant={
            notice.kind === 'success' ? 'success' : notice.kind === 'danger' ? 'danger' : 'warning'
          }
          className="mb-4"
        >
          <div>{notice.text}</div>
          {notice.details && notice.details.length > 0 && (
            <ul className="mt-1 list-disc space-y-0.5 pl-4">
              {notice.details.map((d) => (
                <li key={d}>{d}</li>
              ))}
            </ul>
          )}
        </Alert>
      )}

      {packs === null ? (
        <LoadingBlock text="正在读取运行时…" />
      ) : packs.length === 0 ? (
        <EmptyState
          icon={<Boxes className="size-6" />}
          title="还没有安装运行时"
          description="导入 npm 包 @esotericsoftware/spine-canvas 的 dist/iife 目录即可（同目录或上层的 package.json 请一并保留，用于识别版本）。三步做法见上方「导入指南」。"
          action={
            <Button size="sm" variant="outline" onClick={() => void handleImport()}>
              <FolderOpen />
              选择目录
            </Button>
          }
        />
      ) : (
        <ul className="space-y-2">
          {packs.map((pack) => (
            <li
              key={`${pack.kind}-${pack.version}`}
              className={cn('rounded-lg border border-border bg-card px-3.5 py-3')}
            >
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="numeric text-[13px] font-medium text-foreground">
                      Spine {pack.version}
                    </span>
                    <Badge variant="neutral">{pack.major}.x</Badge>
                    <Badge variant="outline">{pack.renderer}</Badge>
                    {pack.self_contained && <Badge variant="success">自包含</Badge>}
                    {!pack.license_present && <Badge variant="warning">缺 LICENSE</Badge>}
                  </div>

                  <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11px] text-muted-foreground">
                    <span className="numeric">{formatBytes(pack.size_bytes)}</span>
                    <span>{pack.files.length} 个脚本</span>
                    <span className="truncate" title={pack.dir}>
                      {pack.dir}
                    </span>
                  </div>
                </div>

                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label={`删除运行时 ${pack.version}`}
                  title="删除"
                  onClick={() => setPendingDelete(pack)}
                >
                  <Trash2 className="size-3.5 text-muted-foreground" />
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}

      {guideOpen && (
        <section className="mt-6 rounded-lg border border-border bg-secondary/40 px-3.5 py-3">
          <div className="mb-2 flex items-center gap-1.5 text-[12px] font-medium text-foreground">
            <Info className="size-3.5 text-primary" />
            导入教程：三步
          </div>
          <ol className="space-y-2 text-[11px] leading-relaxed text-muted-foreground">
            <li>
              <span className="font-medium text-foreground">① 取文件</span> —— 装了 Node.js
              的话，在任意空目录执行
              <code className="numeric mx-1 rounded bg-muted px-1 py-px">
                npm i @esotericsoftware/spine-canvas@4.3
              </code>
              把 <code className="numeric rounded bg-muted px-1 py-px">4.3</code>{' '}
              换成素材对应版本（见下表）。 没有 Node.js 就用官方发布包里自带的{' '}
              <code className="numeric rounded bg-muted px-1 py-px">dist/iife</code>。
            </li>
            <li>
              <span className="font-medium text-foreground">② 找目录</span> —— 打开
              <code className="numeric mx-1 rounded bg-muted px-1 py-px">
                node_modules/@esotericsoftware/spine-canvas/dist/iife
              </code>
              ，里面应有{' '}
              <code className="numeric rounded bg-muted px-1 py-px">spine-canvas.min.js</code>
              （3.8 是 <code className="numeric rounded bg-muted px-1 py-px">spine-canvas.js</code>
              ）和 <code className="numeric rounded bg-muted px-1 py-px">LICENSE</code>。
            </li>
            <li>
              <span className="font-medium text-foreground">③ 导入</span> ——
              点右上角「导入运行时」，
              <span className="text-foreground">选中 iife 这一层目录</span>
              （选到 <code className="numeric rounded bg-muted px-1 py-px">spine-canvas</code> 或
              <code className="numeric mx-1 rounded bg-muted px-1 py-px">dist</code>{' '}
              也能识别，程序会向上找
              <code className="numeric mx-1 rounded bg-muted px-1 py-px">package.json</code>{' '}
              判断版本）。 成功后上方列表出现条目，即可导入该版本素材。
            </li>
          </ol>

          <table className="mt-3 w-full border-collapse text-[11px]">
            <caption className="pb-1 text-left text-[11px] text-muted-foreground">
              素材版本与来源对照（一个主版本装一个就够，多个可并存）
            </caption>
            <thead>
              <tr className="text-left text-muted-foreground">
                <th className="border-b border-border py-1 pr-2 font-medium">素材版本</th>
                <th className="border-b border-border py-1 pr-2 font-medium">取哪里</th>
                <th className="border-b border-border py-1 font-medium">说明</th>
              </tr>
            </thead>
            <tbody className="align-top text-muted-foreground">
              <tr>
                <td className="border-b border-border py-1 pr-2 text-foreground">4.2 / 4.3</td>
                <td className="border-b border-border py-1 pr-2">
                  <code className="numeric rounded bg-muted px-1 py-px">
                    npm i @esotericsoftware/spine-canvas
                  </code>
                </td>
                <td className="border-b border-border py-1">装的就是 4.3.x，直接用</td>
              </tr>
              <tr>
                <td className="border-b border-border py-1 pr-2 text-foreground">4.0 / 4.1</td>
                <td className="border-b border-border py-1 pr-2">
                  <code className="numeric rounded bg-muted px-1 py-px">
                    npm i @esotericsoftware/spine-canvas@4.0
                  </code>
                </td>
                <td className="border-b border-border py-1">指定版本号，别用 latest</td>
              </tr>
              <tr>
                <td className="py-1 pr-2 text-foreground">3.8</td>
                <td className="py-1 pr-2">
                  GitHub <code className="numeric rounded bg-muted px-1 py-px">spine-runtimes</code>{' '}
                  仓库
                  <code className="numeric mx-1 rounded bg-muted px-1 py-px">3.8</code> 分支的
                  <code className="numeric mx-1 rounded bg-muted px-1 py-px">spine-ts/build</code>
                </td>
                <td className="py-1">npm 上 3.8 的包结构不同，别混用</td>
              </tr>
            </tbody>
          </table>

          <p className="mt-2 border-t border-border pt-2 text-[11px] leading-relaxed text-muted-foreground">
            <span className="font-medium text-foreground">不知道自己素材是哪一版？</span>{' '}
            <code className="numeric rounded bg-muted px-1 py-px">.json</code> 用记事本打开看顶层{' '}
            <code className="numeric rounded bg-muted px-1 py-px">skeleton.spine</code>；
            <code className="numeric rounded bg-muted px-1 py-px">.skel</code>{' '}
            看不到，但导入皮肤时程序会识别出来，缺运行时会直接告诉你「这份素材是 Spine 4.2.13，需要
            4.2.x 运行时」。
          </p>

          <details className="group mt-3 border-t border-border pt-2">
            <summary className="cursor-pointer list-none text-[11px] font-medium text-foreground">
              导入后皮肤仍提示「尚未导入运行时」？
            </summary>
            <ul className="mt-1.5 list-disc space-y-1 pl-4 text-[11px] leading-relaxed text-muted-foreground">
              <li>
                <span className="text-foreground">主版本不匹配</span>：素材是 4.3，装的却是
                4.0（或反过来）。 版本号看上方列表里的徽标，与素材导出时用的 Spine 版本比对。
              </li>
              <li>
                <span className="text-foreground">选错了层级</span>：选到了
                <code className="numeric mx-1 rounded bg-muted px-1 py-px">dist/esm</code>或{' '}
                <code className="numeric rounded bg-muted px-1 py-px">dist/player</code> ——
                本应用用经典脚本加载，必须是{' '}
                <code className="numeric rounded bg-muted px-1 py-px">iife</code>
                （3.8 是 <code className="numeric rounded bg-muted px-1 py-px">build</code>）。
              </li>
              <li>
                <span className="text-foreground">缺 LICENSE 警告</span>
                ：包已装好、能正常用，但再分发时 必须带上许可声明，建议把 npm 包里的 LICENSE
                一起复制进来后重导一次。
              </li>
            </ul>
          </details>
        </section>
      )}

      <Dialog
        open={pendingDelete !== null}
        onOpenChange={(open) => !open && setPendingDelete(null)}
      >
        <DialogContent className="max-w-[420px]">
          <DialogHeader>
            <DialogTitle>删除运行时？</DialogTitle>
            <DialogDescription>
              将从应用数据目录删除 Spine {pendingDelete?.version}。使用该主版本的皮肤会加载失败，
              直到你重新导入。原始文件（npm 包 / 官方发布包）不受影响。
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setPendingDelete(null)}>
              取消
            </Button>
            <Button variant="destructive" onClick={() => void handleDelete()}>
              删除
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}

function formatBytes(bytes: number): string {
  if (!bytes) return '—'
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`
}
