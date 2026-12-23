import { useCallback, useEffect, useState } from 'react'
import { FolderOpen } from 'lucide-react'

import {
  appInfo,
  autostartStatus,
  describeError,
  getConfig,
  openDataDir,
  patchConfig,
  resetConfig,
  setAutostart,
  type AppConfig,
  type AppInfo,
} from '@/core/api'
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingGroup,
  SettingRow,
  Slider,
  Switch,
  cn,
} from '@/ui'
import {
  FONT_SCALE_FIELDS,
  FONT_SCALE_MAX_BY_TARGET,
  FONT_SCALE_MIN,
  FONT_SCALE_STEP,
  clampFontScale,
  fontScaleOf,
  previewFontScale,
  type FontScaleTarget,
} from '@/core/fontScale'
import { PageFooter, PageHeader } from '../parts'

const FONT_SCALE_LABELS: Record<FontScaleTarget, string> = {
  settings: '设置窗口',
  chat: '聊天框',
  widget: '小组件',
}

/**
 * 通用
 *
 * 这一页全是「应用怎么活」的设置：开机自启、启动形态、语言、数据位置。
 * 刻意不混入宠物 / 外观 / 小工具的任何开关 —— 找「开机自启」时不必先想它在哪一页。
 */
export function GeneralPage() {
  const [config, setConfig] = useState<AppConfig | null>(null)
  const [info, setInfo] = useState<AppInfo | null>(null)
  const [autostart, setAutostartState] = useState<boolean | null>(null)
  const [hint, setHint] = useState('')
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  /** 「恢复全部默认」要二次确认：它会连宠物大小与位置一起清掉 */
  const [confirmAll, setConfirmAll] = useState(false)

  const reload = useCallback(async () => {
    const [cfg, meta, auto] = await Promise.all([
      getConfig().catch((err: unknown) => {
        setError(describeError(err))
        return null
      }),
      appInfo().catch(() => null),
      // 自启状态以系统为准：用户可能在任务管理器里禁用过，读配置会骗人
      autostartStatus().catch(() => null),
    ])
    if (cfg) setConfig(cfg)
    if (meta) setInfo(meta)
    setAutostartState(auto)
  }, [])

  useEffect(() => {
    void reload()
  }, [reload])

  const startMinimized = config?.startMinimized ?? false
  const language = config?.language ?? 'zh-CN'
  const settingsScale = fontScaleOf(config, 'settings')
  const chatScale = fontScaleOf(config, 'chat')
  const widgetScale = fontScaleOf(config, 'widget')

  const toggleAutostart = useCallback(async (enabled: boolean) => {
    setError('')
    try {
      const actual = await setAutostart(enabled)
      setAutostartState(actual)
      setHint(actual ? '已加入开机启动项' : '已从开机启动项移除')
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const toggleStartMinimized = useCallback(async (enabled: boolean) => {
    setConfig((prev) => (prev ? { ...prev, startMinimized: enabled } : prev))
    try {
      await patchConfig({ startMinimized: enabled })
      setHint(enabled ? '下次启动只显示托盘图标' : '下次启动会正常显示宠物')
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  const changeLanguage = useCallback(async (value: string) => {
    setConfig((prev) => (prev ? { ...prev, language: value } : prev))
    try {
      await patchConfig({ language: value })
      setHint('语言偏好已保存。当前版本仅有中文文案，English 界面随 v1.0 提供。')
    } catch (err) {
      setError(describeError(err))
    }
  }, [])

  /**
   * 调整某一处的字体大小
   *
   * 先本地乐观更新并即时预览当前窗口（设置窗口自己会立刻变大 / 变小），再 patch 配置；
   * 失败时回滚字号与配置显示。聊天框与小组件通过 `config:changed` 跟随。
   */
  const changeFontScale = async (target: FontScaleTarget, next: number) => {
    const value = clampFontScale(next, target)
    const field = FONT_SCALE_FIELDS[target]
    const previous = fontScaleOf(config, target)
    setConfig((prev) => (prev ? { ...prev, [field]: value } : prev))
    previewFontScale(target, value)
    try {
      await patchConfig({ [field]: value })
      setError('')
      setHint(`${FONT_SCALE_LABELS[target]}字体大小已设为 ${Math.round(value * 100)}%`)
    } catch (err) {
      setConfig((prev) => (prev ? { ...prev, [field]: previous } : prev))
      previewFontScale(target, previous)
      setError(describeError(err))
    }
  }

  /** 只重置本页：自启、启动形态、语言、三处字体大小 */
  const resetPage = useCallback(async () => {
    setError('')
    try {
      await patchConfig({
        startMinimized: false,
        language: 'zh-CN',
        fontScaleSettings: 1,
        fontScaleChat: 1,
        fontScaleWidget: 1,
      })
      await setAutostart(false).catch(() => null)
      previewFontScale('settings', 1)
      await reload()
      setHint('本页已恢复默认')
    } catch (err) {
      setError(describeError(err))
    }
  }, [reload])

  /** 整份配置清空：危险操作，按钮在「数据」组里单独放 */
  const resetAll = useCallback(async () => {
    setBusy(true)
    setError('')
    try {
      await resetConfig()
      previewFontScale('settings', 1)
      await reload()
      setHint('全部设置已恢复默认（皮肤、坞条目与小工具不受影响）')
    } catch (err) {
      setError(describeError(err))
    } finally {
      setBusy(false)
      setConfirmAll(false)
    }
  }, [reload])

  return (
    <div>
      <PageHeader
        title="通用"
        description="启动方式、语言、字体大小与数据位置。字体调整即时生效，其余设置通常要下次启动才体现。"
      />

      <SettingGroup title="启动">
        <SettingRow
          label="开机自启"
          description="登录 Windows 后自动启动 Hi-DesktopPet。状态以系统启动项为准 —— 在任务管理器里禁用过的话，这里会如实显示为关闭。"
        >
          <Switch
            checked={autostart === true}
            disabled={autostart === null}
            onCheckedChange={(value) => void toggleAutostart(value)}
            aria-label="开机自启"
          />
        </SettingRow>
        <SettingRow
          label="启动时最小化"
          description="启动后只留托盘图标，不显示宠物。适合把 Hi-DesktopPet 当成常驻后台的服务用。"
        >
          <Switch
            checked={startMinimized}
            onCheckedChange={(value) => void toggleStartMinimized(value)}
            aria-label="启动时最小化"
          />
        </SettingRow>
        <SettingRow
          label="只允许一个实例"
          description="再次打开会唤醒已运行的窗口，而不是起第二个进程。此项始终开启，不提供关闭 —— 两个实例会同时写同一份配置库。"
        >
          <span className="text-xs text-muted-foreground">始终开启</span>
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="语言">
        <SettingRow
          label="界面语言"
          description="当前版本只有中文文案。选 English 会先记住偏好，界面文案随 v1.0 的 i18n 一起到位。"
        >
          <Select value={language} onValueChange={(value) => void changeLanguage(value)}>
            <SelectTrigger className="w-[150px]">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="zh-CN">简体中文</SelectItem>
              <SelectItem value="en-US">English</SelectItem>
            </SelectContent>
          </Select>
        </SettingRow>
      </SettingGroup>

      <SettingGroup
        title="字体大小"
        description="设置窗口、聊天框与小组件分开调整，只放大文字，不改窗口尺寸；100% 为标准（设置 / 聊天最高 150%，小组件最高 130%）。"
      >
        <SettingRow label="设置窗口" description="设置页与各类弹窗中的标题、正文、按钮和说明文字。">
          <FontScaleControl
            target="settings"
            value={settingsScale}
            onChange={(next) => void changeFontScale('settings', next)}
          />
        </SettingRow>
        <SettingRow
          label="聊天框"
          description="聊天面板与宠物头顶气泡形态的消息、工具卡片和输入区文字。"
        >
          <FontScaleControl
            target="chat"
            value={chatScale}
            onChange={(next) => void changeFontScale('chat', next)}
          />
        </SettingRow>
        <SettingRow
          label="小组件"
          description="时钟、系统状态、待办等小工具以及快捷通道坞的文字。窗口较小时可适当放大窗口。"
        >
          <FontScaleControl
            target="widget"
            value={widgetScale}
            onChange={(next) => void changeFontScale('widget', next)}
          />
        </SettingRow>
      </SettingGroup>

      <SettingGroup title="数据">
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
          label="恢复全部默认"
          description="把整份设置清空（宠物大小与位置、主题、不透明度、开关）。已导入的皮肤、坞条目与小工具实例都会保留。"
        >
          <Button variant="outline" size="sm" disabled={busy} onClick={() => setConfirmAll(true)}>
            {busy ? '正在恢复…' : '恢复全部默认'}
          </Button>
        </SettingRow>
      </SettingGroup>

      {(hint || error) && (
        <p
          className={cn(
            'text-[11px] leading-relaxed',
            error ? 'text-destructive' : 'text-muted-foreground',
          )}
          role={error ? 'alert' : 'status'}
        >
          {error || hint}
        </p>
      )}

      <Dialog open={confirmAll} onOpenChange={setConfirmAll}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>恢复全部默认？</DialogTitle>
            <DialogDescription>
              所有设置会回到初始状态：宠物回到右下角且大小为 100%，主题跟随系统，
              不透明度、气泡、点击穿透与三处字体大小都会重置。
            </DialogDescription>
          </DialogHeader>
          <p className="text-xs leading-relaxed text-muted-foreground">
            已导入的皮肤、坞里的图标与小工具实例<strong className="text-foreground">不会</strong>
            被删除。
          </p>
          <DialogFooter>
            <Button variant="ghost" onClick={() => setConfirmAll(false)} disabled={busy}>
              取消
            </Button>
            <Button variant="destructive" onClick={() => void resetAll()} disabled={busy}>
              {busy ? '正在恢复…' : '全部恢复'}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <PageFooter
        items={[
          '开机自启 → 关闭',
          '启动时最小化 → 关闭',
          '界面语言 → 简体中文',
          '字体大小（设置 / 聊天框 / 小组件）→ 100%',
        ]}
        onReset={resetPage}
      />
    </div>
  )
}

/** 字号滑块：右侧固定百分比读数，三行宽度一致便于对比 */
function FontScaleControl({
  target,
  value,
  onChange,
}: {
  target: FontScaleTarget
  value: number
  onChange: (value: number) => void
}) {
  return (
    <div className="flex w-[200px] items-center gap-2.5">
      <Slider
        className="min-w-0 flex-1"
        value={[value]}
        min={FONT_SCALE_MIN}
        max={FONT_SCALE_MAX_BY_TARGET[target]}
        step={FONT_SCALE_STEP}
        onValueChange={([next]) => onChange(next ?? value)}
        aria-label={`${FONT_SCALE_LABELS[target]}字体大小`}
      />
      <span className="numeric w-10 shrink-0 text-right text-[12px] text-muted-foreground">
        {Math.round(value * 100)}%
      </span>
    </div>
  )
}
