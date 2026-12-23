import { lazy, Suspense, useMemo } from 'react'
import { resolveWindowRole, type WindowRole } from './core/windows/role'

// 所有窗口角色按需加载（docs/01 §2「所有窗口共用同一个前端 bundle」）：
// 气泡 / 吐司 / 审批 / 小工具是常驻的轻量窗口，不该为设置页、渲染引擎与 AI 层付费；
// 宠物窗口也只在真正渲染时才加载渲染适配器与扩展运行宿主。
const PetWindow = lazy(() =>
  import('./windows/pet/PetWindow').then((m) => ({ default: m.PetWindow })),
)
const ExtensionRuntimeHost = lazy(() =>
  import('./core/extensions/ExtensionRuntimeHost').then((m) => ({
    default: m.ExtensionRuntimeHost,
  })),
)
const BubbleWindow = lazy(() =>
  import('./windows/bubble/BubbleWindow').then((m) => ({ default: m.BubbleWindow })),
)
const ToastWindow = lazy(() =>
  import('./windows/toast/ToastWindow').then((m) => ({ default: m.ToastWindow })),
)
const ApprovalWindow = lazy(() =>
  import('./windows/approval/ApprovalWindow').then((m) => ({ default: m.ApprovalWindow })),
)
const LibraryWindow = lazy(() =>
  import('./windows/library/LibraryWindow').then((m) => ({ default: m.LibraryWindow })),
)
const ChatWindow = lazy(() =>
  import('./windows/chat/ChatWindow').then((m) => ({ default: m.ChatWindow })),
)
const SettingsWindow = lazy(() =>
  import('./windows/settings/SettingsWindow').then((m) => ({ default: m.SettingsWindow })),
)
const WidgetWindow = lazy(() =>
  import('./windows/widget/WidgetWindow').then((m) => ({ default: m.WidgetWindow })),
)
const GhostWindow = lazy(() =>
  import('./windows/ghost/GhostWindow').then((m) => ({ default: m.GhostWindow })),
)
const DockFormWindow = lazy(() =>
  import('./windows/dockform/DockFormWindow').then((m) => ({ default: m.DockFormWindow })),
)

function renderRole(role: WindowRole) {
  switch (role) {
    case 'pet':
      return (
        <>
          <PetWindow />
          <ExtensionRuntimeHost />
        </>
      )
    case 'bubble':
      return <BubbleWindow />
    case 'toast':
      return <ToastWindow />
    case 'approval':
      return <ApprovalWindow />
    case 'library':
      return <LibraryWindow />
    case 'chat':
      return <ChatWindow />
    case 'settings':
      return <SettingsWindow />
    case 'widget':
      return <WidgetWindow />
    case 'ghost':
      return <GhostWindow />
    case 'dockform':
      return <DockFormWindow />
  }
}

export function App() {
  const role = useMemo(() => resolveWindowRole(window.location.search), [])
  return <Suspense fallback={null}>{renderRole(role)}</Suspense>
}
