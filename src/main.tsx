import React from 'react'
import ReactDOM from 'react-dom/client'

import { App } from './App'
import { bootFontScale } from './core/fontScale'
import { bootTheme, installThemeListeners, syncThemeFromConfig } from './core/theme'
import { resolveWindowRole } from './core/windows/role'
import './styles/global.css'

// 首帧前套上主题与字号，避免先渲染一帧默认外观再跳变
bootTheme()
bootFontScale(resolveWindowRole(window.location.search))
installThemeListeners()
void syncThemeFromConfig()

/**
 * 开发期错误覆盖层
 *
 * widget 窗口没有 devtools 入口（`widget-*` 的 capability 不给），渲染期抛错就是
 * 一片白 —— 看不见 console 时完全没法定位。这里把未捕获的错误直接画到页面上：
 * 开发期至少能截图读到错误信息，生产构建不会进这个分支。
 */
if (import.meta.env.DEV) {
  const paint = (text: string): void => {
    const box = document.createElement('pre')
    box.id = 'dev-error'
    box.style.cssText = [
      'position:fixed',
      'inset:0',
      'margin:0',
      'padding:8px',
      'z-index:2147483647',
      'background:#fff7f7',
      'color:#a00',
      'font:11px/1.35 monospace',
      'white-space:pre-wrap',
      'overflow:auto',
      'pointer-events:none',
    ].join(';')
    box.textContent = text
    document.body.replaceChildren(box)
  }
  window.addEventListener('error', (event) => {
    paint(`${event.message}\n${event.filename}:${event.lineno}:${event.colno}`)
  })
  window.addEventListener('unhandledrejection', (event) => {
    paint(`Promise rejected:\n${String(event.reason)}`)
  })
}

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
)
