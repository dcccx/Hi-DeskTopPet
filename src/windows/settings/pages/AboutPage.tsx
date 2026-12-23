import { useEffect, useState } from 'react'
import { FolderOpen } from 'lucide-react'

import { appInfo, describeError, openDataDir, type AppInfo } from '@/core/api'
import { Badge, Button, SettingGroup, SettingRow, cn } from '@/ui'
import { PageHeader } from '../parts'

/**
 * 关于
 *
 * 只放**能验证**的事实：版本号、许可证、依赖、数据目录。检查更新与反馈入口要等
 * 远程仓库建好（见工程记忆「全部做完才推」），在那之前不做按钮 —— 点了没反应的
 * 入口比没有入口更让人困惑。
 */
export function AboutPage() {
  const [info, setInfo] = useState<AppInfo | null>(null)
  const [error, setError] = useState('')

  useEffect(() => {
    void appInfo()
      .then(setInfo)
      .catch((err: unknown) => setError(describeError(err)))
  }, [])

  return (
    <div>
      <PageHeader title="关于" description="版本信息、许可证与数据位置。" />

      <div className="mb-7 flex items-center gap-3 rounded-lg border border-border bg-card p-4">
        <div className="flex size-11 shrink-0 items-center justify-center rounded-xl bg-primary/10 text-lg font-semibold text-primary">
          H
        </div>
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <span className="text-sm font-semibold text-foreground">
              {info?.name ?? 'Hi-DesktopPet'}
            </span>
            <Badge variant="neutral">v{info?.version ?? '—'}</Badge>
          </div>
          <p className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
            桌面伴侣应用 · 多形态宠物 / 快捷通道 / 小工具
          </p>
        </div>
      </div>

      <SettingGroup title="构建">
        <SettingRow label="版本" description="随每次发版递增，与安装包文件名一致。">
          <span className="numeric text-[13px] text-foreground">{info?.version ?? '—'}</span>
        </SettingRow>
        <SettingRow label="平台" description="由系统信息读取，用于确认拿到的是对应架构的安装包。">
          <span className="text-[13px] text-muted-foreground">
            {info ? `${info.os} · ${info.arch}` : '—'}
          </span>
        </SettingRow>
        <SettingRow
          label="构建类型"
          description="开发构建带 devtools 与调试输出；正式构建关闭，体积更小、启动更快。"
        >
          <span className="text-[13px] text-muted-foreground">
            {info ? (info.debug ? '开发版（debug）' : '正式版（release）') : '—'}
          </span>
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="许可证">
        <SettingRow
          label="应用本体 · MIT"
          description="可自由使用、修改与再分发，需保留版权声明与许可证全文。"
        />
        <SettingRow
          label="第三方组件"
          description="Tauri 2（Apache-2.0 / MIT）· React 18（MIT）· PixiJS 6（MIT）· three.js（MIT）·
          spine-core（Spine Runtimes License）· Live2D Cubism Core（Live2D 专有许可，不随包分发）·
          SQLite（Public Domain）"
        />
        <SettingRow
          label="角色素材"
          description="第三方角色皮肤（如「大肥鱼」）为 CC BY-NC-SA 4.0 二创，不得商用、须署名并按同协议共享。
          素材版权归原作者，选项在本应用的皮肤目录里，不随安装包分发。"
        />
      </SettingGroup>

      <SettingGroup title="数据与日志">
        <SettingRow
          label="数据目录"
          description={
            info ? (
              <span className="break-all font-mono text-[11px]">{info.dataDir}</span>
            ) : (
              '读取中…'
            )
          }
        >
          <Button
            variant="outline"
            size="sm"
            onClick={() => void openDataDir().catch((err) => setError(describeError(err)))}
          >
            <FolderOpen />
            打开
          </Button>
        </SettingRow>
        <SettingRow
          label="日志"
          description={
            info?.debug
              ? '日志按天写入数据目录的 logs/ 文件夹（本地日期命名，保留 7 天），开发版同时输出到启动它的终端。要换级别时设环境变量 DESKTOPPET_LOG（如 info、debug、desktoppet=debug）再启动。'
              : '日志按天写入数据目录的 logs/ 文件夹（本地日期命名，保留 7 天，不包含任何聊天内容或密钥）。排查问题时把对应日期的日志文件发给开发者即可。'
          }
        />
        <SettingRow
          label="检查更新"
          description="尚未接入更新源：这个版本随安装包手动升级。接入后这里会显示「有新版本」并给下载入口。"
        >
          <span className="text-xs text-muted-foreground">未接入</span>
        </SettingRow>
      </SettingGroup>

      {error && (
        <p className="text-[11px] leading-relaxed text-destructive" role="alert">
          {error}
        </p>
      )}

      <p className={cn('mt-2 text-[11px] leading-relaxed text-muted-foreground')}>
        © 2026 Hi-DesktopPet · 本应用默认不发送任何数据。
      </p>
    </div>
  )
}
