# pet-extension-types

Hi-DesktopPet 扩展类型定义与 JSON Schema（Extension API v1）。

## 包含什么

| 文件 | 用途 |
|---|---|
| `index.d.ts` | `PetExtensionManifest`（ext.json）、`PetBridge`（沙箱 Worker 全局 `bridge`）、`PetViewNode`（脚本型小工具受限视图树）、宿主能力 / 事件 / 权限类型 |
| `global.d.ts` | 声明全局 `bridge: PetBridge`，扩展脚本里自动补全 |
| `schema/ext.schema.json` | ext.json 的 JSON Schema（draft 2020-12），与仓库 `docs/schema/ext.schema.json` 完全一致 |

## 安装

```bash
npm i -D pet-extension-types
```

在 VS Code 的 `settings.json` 里把 schema 关联到 `ext.json`：

```json
{
  "json.schemas": [
    {
      "fileMatch": ["**/ext.json"],
      "url": "./node_modules/pet-extension-types/schema/ext.schema.json"
    }
  ]
}
```

扩展脚本（`.js` / `.ts`）顶部加一行即可获得 `bridge` 补全：

```ts
/// <reference types="pet-extension-types/global" />
```

## 最小示例

```ts
/// <reference types="pet-extension-types/global" />
import type { PetExtensionManifest, PetViewNode } from 'pet-extension-types'

export const manifest: PetExtensionManifest = {
  schemaVersion: 1,
  id: 'com.example.hello',
  name: '你好小工具',
  version: '1.0.0',
  type: 'widget',
  requires: { desktoppet: '>=0.1.0 <2.0.0', api: 1 },
  contributes: {
    widgets: [{ id: 'hello', title: '你好', kind: 'script', entry: 'widget/index.js', size: { w: 240, h: 120 } }],
  },
  runtime: { permissions: [] },
}

const view: PetViewNode = {
  type: 'stack',
  gap: 6,
  children: [
    { type: 'text', text: '你好，桌面！', size: 'lg', bold: true },
    { type: 'button', label: '点我', action: 'hi', primary: true },
  ],
}
bridge.on('widget:action', () => bridge.render(view))
bridge.render(view)
```

完整 API 参考见仓库 `docs/13-EXTENSION-SDK.md`。
