# 扩展模板说明（create-pet-extension）

由 `packages/create-pet-extension/bin.js` 复制并替换 `ext.json` 的 `id` / `name` 后使用。
每个模板目录下的 `ext.json` 本身都是可通过宿主 `validate_manifest` 校验的合法清单（Rust 单测覆盖）。

## 模板

| 模板 | 目录 | 类型 | 说明 |
|---|---|---|---|
| `widget-script`（默认） | `templates/widget-script/` | `widget` | 脚本型小工具：沙箱 Worker 里调用 `bridge.render()` 提交受限视图树，按钮点击回传 `widget:action` |
| `behavior` | `templates/behavior/` | `behavior` | 交互行为：监听 `pet:click` / `pet:dblclick` / `pet:hover` / `pet:idle`，示例读取 `pet.info` |
| `widget-declarative` | `templates/widget-declarative/` | `widget` | 声明式小工具：复用宿主内置 `builtin.clock` 组件，`options` 作为实例初始配置 |

## 模板规则

- `ext.json` 必须符合 `docs/schema/ext.schema.json`（`pet-extension-types` 包内有同一份）。
- 每个模板目录带 `icon.png`（128×128，`ext.json` 的 `icon` 指向它）。
- 脚本型小工具只写 `contributes.widgets[].entry`，不要重复写 `runtime.entry`（否则主窗口会再启动一份 Worker）；
  纯行为扩展同样不需要 `runtime.entry`。
- 权限按需在 `runtime.permissions` 声明；`http:fetch` 必须同时写 `runtime.network.allowedHosts`。
