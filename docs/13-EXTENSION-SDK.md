# Hi-DesktopPet 扩展 SDK 与开发者指南

- 版本：v1.0（对应 Extension API 1）
- 日期：2026-12-16
- 作者：开发小助手
- 适用：Hi-DesktopPet v1.0.0+（E3 落地后）

> 设计与安全边界见 [04-EXTENSION-SYSTEM.md](./04-EXTENSION-SYSTEM.md)；小工具平台见
> [11-WIDGET-PLATFORM.md](./11-WIDGET-PLATFORM.md)。本文只讲「怎么写出一个能跑的扩展」。

---

## 1. 两种扩展轨道

| 轨道 | 你要写什么 | 执行方式 | 典型场景 |
|---|---|---|---|
| **声明式** | `ext.json` + 素材，不写代码 | 宿主直接解释 | 皮肤、通道包、复用内置组件的小工具（`builtin.clock` 等）、AI 人格 |
| **命令式** | `ext.json` + JS 脚本 | 沙箱 Worker（无 DOM / 无 fetch） | 脚本型小工具、交互行为、扩展间命令提供者 |

能声明式解决就不要写脚本；脚本只在 Worker 里跑，想访问宿主能力必须声明权限并经 Rust 裁决。

## 2. 五分钟上手

### 2.1 生成扩展目录

仓库自带脚手架（未发布到 npm 时直接跑本地脚本）：

```bash
node packages/create-pet-extension/bin.js my-widget
# 或：npm run new:extension -- my-widget
```

三个模板：

| 模板 | 命令 | 生成内容 |
|---|---|---|
| `widget-script`（默认） | `... my-widget` | `ext.json` + `widget/index.js` + `icon.png` + `types.d.ts` + `package.json` |
| `behavior` | `... my-clicker -t behavior --name "点击反应"` | `ext.json` + `behavior/click.js` + `icon.png` + `types.d.ts` |
| `widget-declarative` | `... my-clock -t widget-declarative` | `ext.json`（声明式 `builtin.clock`）+ `icon.png` |

常用选项：`--template/-t`、`--name/-n`、`--id`（默认 `com.example.<目录名 slug>`）、`--list`、`--help`。
脚手架输出的 `ext.json` 与模板都通过宿主 `validate_manifest` 校验（Rust 单测覆盖）。

`package.json` 仅列出 `devDependencies: { "pet-extension-types": "^1.0.0" }`，供编辑器类型补全，不是运行依赖。

### 2.2 在宿主里加载（开发模式）

1. 启动应用（工程根目录 `START-DEV.bat` 或 `npm run tauri:dev`）。
2. 打开「设置 → 扩展」→ 点「开发目录」→ 选择生成的目录。
3. 修改目录里的文件并保存：宿主每 1.5 秒轮询一次，检测到变化自动重新校验、更新索引并重建 Worker；
   脚本型小工具窗口会监听 `extension:changed` 重新加载脚本。
4. 扩展卡片带「开发」徽标；可以点「重载」手动刷新，或「移除开发目录」（只删索引，不删磁盘文件）。
5. 脚本里用 `bridge.log('info', '...')` 输出调试信息，扩展页底部「扩展调试日志」面板显示最近 20 条（3 秒刷新）。

脚本型小工具添加后要在「小工具库」里把它加到桌面才会运行。

### 2.3 打包分发

目录内所有文件压成 zip，根目录直接包含 `ext.json`（不要多一层未知前缀），把扩展名改成 `.petpack`，
在扩展页用「导入 .petpack」安装。体积上限：包体 100 MB、解压后 300 MB、文件数 1024、`icon.png` ≤ 1 MB。

## 3. 目录与清单

```
my-extension/
├─ ext.json          必需：清单（schema 见 docs/schema/ext.schema.json）
├─ icon.png          清单引用的图标（PNG / JPEG / WebP，≤ 1 MB）
├─ types.d.ts        可选：/// <reference types="pet-extension-types/global" />
├─ widget/index.js   脚本型小工具入口（kind=script）
├─ behavior/click.js 交互行为入口
└─ package.json      可选：类型补全用 devDependencies
```

### 3.1 必填字段

| 字段 | 规则 |
|---|---|
| `schemaVersion` | 固定 `1` |
| `id` | 反域名，3–64 字符，小写字母 / 数字 / `. _ -`，至少两段，不能有 `..`，首尾不能是 `. _ -` |
| `name` | 1–60 字符，无控制字符 |
| `version` | SemVer（`1.2.0`） |
| `type` | `skin` / `dockPack` / `widget` / `behavior` / `aiPack` / `bundle`，且必须声明对应贡献 |
| `requires` | `{ "desktoppet": ">=0.1.0 <2.0.0", "api": 1 }`；`api` 当前必须是 `1` |

可选：`author{name,url}`、`license{spdx}`、`icon`、`preview`、`description`（≤ 2000）、`tags`（≤ 12 个，每个 ≤ 24 字符）、
`contributes`、`runtime`。未知字段直接拒绝（`additionalProperties: false` / `deny_unknown_fields`）。

### 3.2 贡献项 `contributes`

| 键 | 说明 |
|---|---|
| `skin` | `{ renderer, entry, thumbnail?, render?, animation?, expressions?, lines? }`；`renderer` 为 `live2d / spine / model3d / video / frames / static` |
| `dock` | `{ groups: [{ name, items: [{ type: "app" \| "url" \| "file" \| "action", target?, action?, label?, icon? }] }] }` |
| `widgets` | 小工具贡献数组，见下 |
| `behaviors` | `{ id, on: "click" \| "dblclick" \| "idle" \| "hover", entry }` |
| `ai` | `{ persona?, tools?: ["ai/tools.json"], skills?: ["skills/note"], model? }`（A4：声明式 AI 工具与技能包，见 §11 / §12） |

小工具贡献有两种写法：

```jsonc
// 声明式：复用宿主内置组件，options 即实例初始 config
{ "id": "clock", "title": "时钟", "kind": "builtin.clock",
  "options": { "h24": true, "seconds": false }, "size": { "w": 240, "h": 110 } }

// 脚本型：entry 指向包内 .js；不要重复写 runtime.entry，否则主窗口会再起一份 Worker
{ "id": "counter", "title": "计数器", "kind": "script",
  "entry": "widget/index.js", "size": { "w": 240, "h": 120 } }
```

当前宿主支持的内置种类与 `options`：

| `kind` | 内容 | `options` |
|---|---|---|
| `builtin.clock` | 时钟 | `{ h24?: boolean, seconds?: boolean }` |
| `builtin.sys` | 系统状态：CPU / 内存 / GPU 占用与功耗、电池 | `{}` |
| `builtin.disk` | 全部已知磁盘空间 | `{}` |
| `builtin.weather` | 天气（Open-Meteo） | `{ city?: string }` |
| `builtin.todo` | 待办清单 | `{ items?: [{ id, text, done }] }` |
| `builtin.pomodoro` | 番茄钟 | `{ workMin?, breakMin?, mode?, running?, endsAt? }` |

### 3.3 运行时声明 `runtime`

```jsonc
"runtime": {
  "entry": "index.js",                 // 可选；脚本型小工具 / 纯行为扩展不需要写
  "permissions": ["pet:read", "http:fetch"],
  "network": { "allowedHosts": ["api.example.com", "*.open-meteo.com"] },
  "commands": ["weather:get", "todo:add"]
}
```

- `permissions` 必须来自权限白名单（见 §7）；`http:fetch` 与 `network.allowedHosts` 必须同时出现；
  主机只填域名（精确匹配或前导 `*.` 通配），不能带协议 / 端口 / 路径，最多 50 个。
- `commands` 为扩展间命令名：`a:b`，小写字母数字与 `_ -`，`a` 最长 32、`b` 最长 40，不能重复。

## 4. 脚本型小工具

入口是普通 JS 脚本，在独立 Worker 中运行：**没有 DOM、没有 `fetch` / `XHR` / `WebSocket` / `localStorage`**，
唯一可用的宿主对象是全局 `bridge`（已被冻结）。顶层代码直接执行，异常会导致启动失败并在卡片上显示错误。

### 4.1 受限视图树 `bridge.render(view)`

宿主按白名单渲染，不解析 HTML、不用 `innerHTML`；每次 `render` 整棵替换。节点字段按类型取值并截断：

| 节点 | 字段 |
|---|---|
| `stack` / `row` | `gap?: number`（0–24，默认 6）、`children?: ViewNode[]` |
| `text` | `text: string`（≤ 400 字符）、`size?: "sm" \| "md" \| "lg" \| "xl"`、`tone?: "default" \| "muted" \| "accent" \| "success" \| "danger"`、`bold?: boolean` |
| `bar` | `percent: number`（0–100，超出夹取）、`label?: string`（≤ 120）、`text?: string`（≤ 120） |
| `button` | `label: string`（≤ 60）、`action: string`（≤ 60，为空则禁用）、`primary?: boolean`、`disabled?: boolean` |
| `spacer` | 无字段，占位撑开 |

限制：嵌套深度 ≤ 8，每层子节点 ≤ 64，整棵视图 ≤ 256 KB；未知 `type` 会显示「未知视图节点：xxx」而不崩溃。

点击按钮时宿主向脚本发 `widget:action`，`payload = { action }`：

```js
// widget/index.js
var count = 0
function draw() {
  bridge.render({
    type: 'stack',
    gap: 6,
    children: [
      { type: 'text', text: '点击次数：' + count, size: 'lg', bold: true },
      { type: 'row', gap: 6, children: [
        { type: 'button', label: '+1', action: 'inc', primary: true },
        { type: 'button', label: '-1', action: 'dec' }
      ] }
    ]
  })
}
bridge.on('widget:action', function (p) {
  if (p && p.action === 'inc') count += 1
  if (p && p.action === 'dec') count -= 1
  draw()
})
draw()
```

脚本需要持久化时用 `bridge.call('storage.get' / 'storage.set', { ns, key, value })`（声明 `fs:read:appdata` /
`fs:write:appdata`），或 `config.get` / `config.set` 读写实例配置（声明 `widget:read-config` / `widget:write-config`）。

## 5. 交互行为

`contributes.behaviors[]` 的入口脚本与 `runtime.entry` **合并在同一个 Worker** 里执行，每个行为文件包在
`try/catch` 中（单个行为抛错只写日志，不会拖垮扩展）。纯行为扩展可以不写 `runtime.entry`。

宿主广播的事件：

| 事件 | payload | 触发时机 |
|---|---|---|
| `pet:click` | `null` | 单击宠物 |
| `pet:dblclick` | `null` | 双击宠物 |
| `pet:hover` | `{ inside: boolean }` | 鼠标进入 / 离开宠物窗口 |
| `pet:idle` | `{ seconds: 45 }` | 45 秒无交互后触发，触发后重新计时 |

```js
// behavior/click.js（清单 runtime.permissions 声明 "pet:read"）
bridge.on('pet:click', function () {
  bridge.log('info', '宠物被单击了')
  bridge.call('pet.info', {}).then(function (info) {
    bridge.log('info', '宠物状态：' + JSON.stringify(info))
  }).catch(function (err) {
    bridge.log('warn', '读取宠物状态失败：' + String((err && err.message) || err))
  })
})
```

> 注意：`contributes.behaviors[].on` 写的是事件短名（`click` / `dblclick` / `idle` / `hover`），
> 脚本里 `bridge.on` 订阅的是带前缀的 `pet:*` 事件名。

## 6. 扩展间命令（数据服务）

**提供方**：在 `runtime.commands` 声明命令名，并在脚本里 `bridge.handle(name, handler)` 实现（未声明的命令
`handle` 会直接抛错；同名不能重复注册）。handler 接收 `params`，可返回普通值或 Promise；抛错会以错误消息
回传给调用方；返回值必须 JSON 可序列化且 ≤ 256 KB。

**调用方**：`bridge.call('weather:get', { city: '上海' })`。不是宿主能力且形如 `a:b` 的 method 会查命令注册表，
找到声明并正在运行的提供方 Worker 执行；多个提供方时后者覆盖前者；没有提供方时报
「没有扩展提供命令 X（提供方未启用或未安装）」。调用超时 15 秒；提供方崩溃 / 停用 / 卸载会立即让挂起调用失败。

```js
// 提供方（清单 runtime.commands: ["weather:get"]）
bridge.handle('weather:get', async function (params) {
  var res = await bridge.call('http.fetch', {
    url: 'https://api.example.com/weather?city=' + encodeURIComponent(params.city)
  })
  return { weather: JSON.parse(res.body) }
})
```

宿主能力名（见 §7）不会被命令路由截获，始终走 Rust 裁决。

## 7. `bridge` API 与宿主能力

```ts
bridge.call(method, params?): Promise<unknown>  // 调用宿主能力或扩展命令
bridge.on(event, handler): () => void           // 订阅事件，返回取消函数
bridge.handle(command, handler): () => void     // 注册扩展命令，返回取消函数
bridge.render(view): void                       // 提交视图树（仅脚本型小工具）
bridge.log(level, message): void                // level: debug/info/warn/error，message ≤ 400 字符
```

限制：参数 ≤ 64 KB、结果 ≤ 256 KB、单次调用超时 30 秒（需要用户确认的能力 90 秒）、命令调用 15 秒。

宿主能力表（括号内为所需权限）：

| 方法 | 参数 | 返回 | 权限 |
|---|---|---|---|
| `pet.info` | `{}` | `{ skinId?, ... }` | `pet:read` |
| `pet.setSkin` | `{ id }` | `{ skinId }` | `pet:act` |
| `pet.playAction` | `{ name }` | `{ actionId }` | `pet:act` |
| `pet.setExpression` | `{ name }` | `{ actionId }` | `pet:act` |
| `pet.say` / `pet.speak` | `{ text, ms? }` | `{ result? }` | `pet:act` |
| `config.get` | `{ key }` | `{ value }` | `widget:read-config` |
| `config.set` | `{ key, value }` | `{ ok: true }` | `widget:write-config` |
| `storage.get` | `{ ns, key }` | `{ value }` | `fs:read:appdata` |
| `storage.set` | `{ ns, key, value }` | `{ ok: true }` | `fs:write:appdata` |
| `http.fetch` | `{ url, opts?: { method?: "GET" } }` | `{ status, body }` | `http:fetch` + `allowedHosts` |
| `shell.exec` | `{ cmd, args?, cwd? }` | `{ code, stdout, stderr, timedOut }` | `shell:exec`（高危，每次确认） |
| `notify` | `{ text, level? }` | `{ ok: true }` | `notify` |
| `clipboard.read` | `{}` | `{ text }` | `clipboard:read` |
| `clipboard.write` | `{ text }` | `{ ok: true }` | `clipboard:write` |

> `widget.emit` / `widget.call` / `ai.chat` 三个能力见 §13.2（分别需要 `widget:emit` / `widget:call` / `ai:chat` 权限）。

- `http.fetch`：只支持 HTTPS + GET、不跟随重定向、响应上限 512 KB；主机必须命中清单 `allowedHosts`，
  否则报「请求的主机 X 不在扩展声明的 allowedHosts 白名单里」。
- `shell.exec`：命令名不带路径、参数列表不经 shell、工作目录限定在扩展数据目录、15 秒超时，**每次调用都需要用户确认**。
- 低风险权限（`pet:read`、`widget:read-config`、`fs:read:appdata`、`clipboard:read`、`notify` 等）按扩展授权策略放行；
  `pet:act`、`widget:write-config`、`fs:write:appdata`、`http:fetch`、`clipboard:write` 等中 / 高风险能力可能弹审批窗。

权限白名单（14 项，清单只能从这里选）：
`pet:read`、`pet:act`、`widget:read-config`、`widget:write-config`、`http:fetch`、`fs:read:appdata`、
`fs:write:appdata`、`shell:exec`、`notify`、`clipboard:read`、`clipboard:write`、
`widget:emit`、`widget:call`、`ai:chat`。

## 8. 类型包与编辑器支持

`packages/pet-extension-types/`（npm 包名 `pet-extension-types`，v1.0.0）提供：

- `index.d.ts`：`PetExtensionManifest`、`PetContributes`、`PetRuntimeSpec`、`PetBridge`、`PetHostMethods`、
  `PetEventMap`、`PetViewNode`、`PermissionId` 等全部类型，以及全局 `bridge: PetBridge` 声明；
- `global.d.ts`：`/// <reference types="pet-extension-types/global" />` 即可在扩展脚本里获得 `bridge` 补全；
- `schema/ext.schema.json`：与 `docs/schema/ext.schema.json` 完全一致（Rust 单测保证同步）。

VS Code `settings.json` 关联 schema：

```json
{
  "json.schemas": [
    { "fileMatch": ["**/ext.json"], "url": "./node_modules/pet-extension-types/schema/ext.schema.json" }
  ]
}
```

校验类型文件：

```bash
npx tsc --noEmit --strict packages/pet-extension-types/index.d.ts packages/pet-extension-types/global.d.ts
```

## 9. 常见错误与排查

| 现象 / 报错 | 原因与改法 |
|---|---|
| 安装 / 加载报「contributes.widgets[0].entry 指向的文件不存在」 | `kind=script` 的 `entry` 路径写错或文件没打进包；路径相对 `ext.json` |
| 「contributes.widgets[0].entry 只能用于 kind=script」 | 声明式小工具不要写 `entry` |
| 「声明了 http:fetch 但没有 network.allowedHosts」 | 两者必须成对出现；主机只写域名 |
| 「runtime.commands「X」不合法」 | 命令必须是 `a:b` 小写字母数字（可带 `_` `-`），且不能重复 |
| 脚本卡片显示「脚本正在启动…」不消失 | 脚本顶层抛错或没调用 `bridge.render`；看扩展调试日志 / 宿主日志 |
| `bridge.handle` 抛「未在 runtime.commands 中声明」 | 先在清单 `runtime.commands` 列出命令名 |
| 调用命令报「没有扩展提供命令 X」 | 提供方未安装 / 被禁用 / 未运行，或命令名拼写不一致 |
| 日志面板没输出 | 确认脚本调用了 `bridge.log`，扩展已启用且运行（开发目录会自动重建 Worker） |
| 修改文件没热重载 | 只对「开发目录」加载的扩展生效；确认目录在扩展卡片上带「开发」徽标；等 1.5 秒轮询 |

## 10. 提交前自测清单

- [ ] `ext.json` 在编辑器里按 schema 无报错（或对照 `docs/schema/ext.schema.json`）
- [ ] 用「开发目录」加载成功，卡片显示版本 / 类型 / 权限清单
- [ ] 脚本型小工具：添加到桌面后能渲染视图，按钮点击有反应
- [ ] 行为脚本：触发对应事件后调试日志有输出
- [ ] 修改脚本保存后 2 秒内生效（热重载）
- [ ] 只声明实际用到的权限；`shell:exec` / `http:fetch` / `clipboard.write` 等高风险权限有充分理由
- [ ] 打包成 `.petpack` 能在「导入 .petpack」里预览并安装
- [ ] 声明了 `contributes.ai.tools` 时：`ai/tools.json` 通过预览校验，Agent 工具表出现对应工具（`docs/05 §19`）
- [ ] 声明了 `contributes.ai.skills` 时：系统提示词技能目录出现你的技能，`load_skill` 能读到正文


## 11. 贡献 AI 工具（`contributes.ai.tools`，A4）

扩展可以贡献**声明式 AI 工具**（Agent 模式下由 Rust 校验、审批并直接发起 HTTPS GET，不执行扩展 JS）。
在 `ext.json` 里引用一个 JSON 清单：

```jsonc
"type": "aiPack",
"contributes": { "ai": { "tools": ["ai/tools.json"] } },
"runtime": {
  "permissions": ["http:fetch"],
  "network": { "allowedHosts": ["api.example.com"] }
}
```

`ai/tools.json`：

```json
{
  "schemaVersion": 1,
  "tools": [
    {
      "name": "weather_lookup",
      "label": "查天气",
      "description": "查询城市当前天气（只读）",
      "tier": "read",
      "url": "https://api.example.com/v1/weather?city={{city}}",
      "parameters": {
        "type": "object",
        "properties": { "city": { "type": "string", "description": "城市名" } },
        "required": ["city"],
        "additionalProperties": false
      }
    }
  ]
}
```

规则（安装扫描与运行时收集同一套校验）：

| 字段 | 规则 |
|---|---|
| `schemaVersion` | 固定 `1`；清单 ≤ 128 KB，`tools` 1–16 个 |
| `name` | `^[a-z][a-z0-9_]{1,40}$`；不能与内置 Agent 工具重名、不能是 `load_skill`、不能以 `mcp_` 开头；跨扩展重名先启用者优先 |
| `label` | 可选，≤ 20 字（默认 = name） |
| `description` | 1–240 字（模型靠它决定何时调用） |
| `tier` | `read`（只读，ask 时仍会确认）或 `write`（默认，视为写操作） |
| `url` | `https://`、≤ 1000 字符、无空白；`{{参数名}}` 里的名字必须在 `parameters.properties` 声明 |
| `parameters` | `type: object`；`properties` ≤ 12 个，属性只支持 `type: string / number / integer / boolean` + 可选 `description`；`required` 必须是已声明属性 |

组合要求：

- 扩展必须声明 `runtime.permissions: ["http:fetch"]`，且 `runtime.network.allowedHosts` 命中工具 URL 的主机，否则安装时直接拒绝；
- 调用时参数会按声明类型校验并百分号编码后填入模板；请求只支持 HTTPS GET、不跟随重定向、响应 ≤ 256 KB；
- 权限模式：`ask` 下 read / write 都弹审批窗；`auto-low` 下 read 自动、write 弹窗；`full-auto` 下自动；审批窗可「本次会话允许」（仅内存）；
- 结果文本回给模型（截断 12000 字符），审计记入 Agent 日志（工具名与 `GET https://主机/路径` 摘要）。

## 12. 贡献技能包（`contributes.ai.skills`，A4）

技能是给 Agent 的操作指导，采用**渐进式披露**：系统提示词只列技能目录（名称 + 描述），模型判断相关后调用
`load_skill` 读取正文，不相关不加载。

```jsonc
"contributes": { "ai": { "skills": ["skills/note-helper"] } }
```

`skills/note-helper/SKILL.md`：

```markdown
---
title: 笔记助手
description: 把用户说的话整理到 notes/ 下的 Markdown 笔记
---

# 笔记助手

1. 先用 list_dir 看 notes/ 目录……
```

- `contributes.ai.skills` 每项可以是一个技能目录（含 `SKILL.md`，技能名 = 目录名），也可以是一个技能容器目录
  （里面放若干 `<技能名>/SKILL.md` 或 `<技能名>.md`）；校验要求路径是包内已存在的目录；
- 技能名 `^[a-z][a-z0-9-]{1,39}$`（不以 `-` 结尾）；文件 ≤ 64 KB；正文返回时截断 12000 字符；
- 同名技能覆盖优先级：宠物 `pets/<petId>/skills/` > 全局技能池 `<数据根>/skills/` > 扩展贡献 > 内置 4 个技能
  （daily-briefing / system-doctor / note-taking / code-helper）。
- 扩展贡献的技能安装后对所有宠物默认**关闭**：需要在「设置 → AI → 技能」里选择宠物后点「安装」才会进入该宠物的
  Agent 技能目录（内置 4 个默认技能与宠物专属目录技能默认开启；技能管理见 docs/05 §21）。

## 13. 小工具能力契约（Widget Contract v1，标准接口）

> 状态（2026-12-16 更新）：**协议 v1 已冻结并已实现 P1/P2**；内置 6 类小工具已完成接入并作为参考实现（docs/11 §27）。
> **内置事件**已接入定时任务事件触发器：`widget:pomodoro:finished`、`widget:todo:completed`（前端到点 / 勾选完成时经
> `task_emit_event` 上报；第三方事件默认仍不允许触发任务）。扩展小工具（声明式 / 脚本）的 `contributes.widgets[].contract`
> 声明校验、`bridge.widget.*` 宿主执行、`bridge.widget.call` 跨小工具调用、`widget.emit` 事件与 `ai.chat` 均已开放
> （2026-12-16，落地记录见 docs/05 §25）。
> 默认口径：**第三方小工具默认不向 AI 导出**，必须在契约里显式声明导出，用户也可以在设置里关闭。

### 13.1 契约结构

每个小工具对外声明一份契约（JSON）：

```json
{
  "protocolVersion": 1,
  "widget": "todo",
  "title": "待办",
  "description": "读写桌面待办小工具里的同一份待办清单",
  "stateExternal": false,
  "aiExposed": true,
  "stateSchema": {
    "type": "object",
    "properties": {
      "items": { "type": "array", "items": { "type": "object" } },
      "total": { "type": "number" },
      "open": { "type": "number" }
    }
  },
  "actions": [
    {
      "name": "add",
      "title": "添加待办",
      "description": "新增一条未完成待办",
      "tier": "write",
      "dangerous": false,
      "input": {
        "type": "object",
        "properties": { "text": { "type": "string", "description": "1–120 字" } },
        "required": ["text"],
        "additionalProperties": false
      }
    }
  ],
  "events": [
    { "name": "completed", "description": "完成一条待办" }
  ]
}
```

| 字段 | 必填 | 说明 |
|---|---|---|
| `protocolVersion` | 是 | 固定 `1`；破坏性变更升版本号 |
| `widget` | 是 | 小工具种类 id；内置为 `todo` / `pomodoro` / `weather` / `sys` / `disk` / `clock` |
| `title` / `description` | 是 | 给用户与 AI 看的中文名与一句话说明（description ≤ 160 字） |
| `stateExternal` | 是 | 读取 state 是否需要联网（`true` 时完全离线模式禁止读取） |
| `aiExposed` | 是 | 是否允许 AI 访问；第三方默认 `false`，显式 `true` 后用户在设置里仍可关闭 |
| `stateSchema` | 是 | state 快照的 JSON Schema（对象，≤ 16 KB） |
| `actions[]` | 是 | 动作列表（0–16 个）：`name`（`^[a-z][a-z0-9_]{1,31}$` 且不重名）、`title`、`description`、`tier`、`dangerous`、`input`（参数 JSON Schema） |
| `events[]` | 否 | 事件列表：`name`（`^[a-z][a-z0-9_]{1,31}$`）+ `description` |
| `aiContext` | 否 | 可选状态摘要提示（≤160 字）；开启「状态摘要注入」时在没有实时状态时作为兜底文案（P2） |

**动作 tier 与权限口径**（与 Agent 内置工具同一套 `needs_approval`）：

| tier | 含义 | ask | auto-low | full-auto | 定时任务（无人值守） | 完全离线 |
|---|---|---|---|---|---|---|
| `read` | 只读查询动作（通常无需，state 已经能读） | 确认 | 自动 | 自动 | 允许 | 允许 |
| `write` | 修改小工具数据 / 配置 | 确认 | 确认 | 自动 | 拒绝 | 允许 |
| `external` | 动作会联网 | 确认 | 确认 | 自动 | 拒绝 | **拒绝** |

- `dangerous: true`：无论哪种权限模式都强制高风险单独确认（如「清空待办」）。
- 会话授权（「本次会话允许」）按 `widget_call:<widget>:<action>` 粒度记录，不连带同小工具的其它动作；重启失效。

### 13.2 通讯协议（宿主 ↔ 小工具 ↔ 调用方）

宿主侧统一协议（AI 通过 4 个内置工具调用，其它调用方走同一套 Broker 语义）：

| 方法 | 作用 | 说明 |
|---|---|---|
| `widget_list` / `list_widgets` | 列目录 | 只返回已导出且用户开启的**实例**与动作摘要（不含完整 schema） |
| `widget_describe` | 查契约 | 按需取完整契约（渐进披露，省 context） |
| `widget_read` / `state` | 读状态 | 返回 state JSON 快照；该类仅一个实例时 `instanceId` 可省略，多实例必须指定 |
| `widget_call` / `action` | 执行动作 | 入参 `{ widget, instanceId?, action, args? }`，返回动作结果 JSON |

**错误码**（统一返回中文可读原因，并在错误码字段使用下列值）：

| 错误码 | 含义 |
|---|---|
| `not_found` | 小工具类型 / 实例 / 待办 id 不存在 |
| `not_supported` | 未知动作、未导出、暂不支持的小工具 |
| `permission_denied` | AI 能力被用户在设置里关闭 / 缺少权限 |
| `approval_denied` | 用户拒绝或等待确认超时 |
| `invalid_args` | 参数缺失或类型 / 范围不合法 |
| `offline_blocked` | 完全离线模式禁止联网类状态 / 动作 |
| `rate_limited` / `timeout` | 频率限制 / 超时（P1 跨进程调用时使用；默认 15 秒与扩展命令一致） |

**扩展侧接入方式（已实现，2026-12-16）**

- 声明式 / 脚本小工具的清单 `contributes.widgets[]` 增加可选 `contract`（内联对象，同 13.1 结构）或 `contract: "widget.json"`
  （包内相对路径）。安装扫描期会解析并校验契约；`contract.widget` 需与 `contributes.widgets[].id` 一致。
  声明式 `builtin.*` 的契约只覆盖展示 / `aiExposed` / `aiContext`，状态与动作沿用宿主内置实现。
- 脚本小工具的 `bridge` 新增（在扩展脚本入口里**注册处理器**，宿主按需远程调用；处理器返回值须可 JSON 序列化且 ≤256KB）：
  - `bridge.widget.describe(handler)` → 注册契约补充 / 动态能力函数（返回对象，可为 Promise）；
  - `bridge.widget.state(handler)` → 注册读状态处理器，`handler({ widgetId, instanceId })` 返回状态快照对象；
  - `bridge.widget.action(name, handler)` → 注册指定动作的处理器（`handler(args, ctx)`，`ctx = { widgetId, instanceId, action, args }`）；
    也支持 `bridge.widget.action(handler)` 注册通配处理器（`handler(args, ctx, action)`）；每个动作名只能注册一次；
  - `bridge.widget.emit(event, payload)` → 返回 Promise，向事件总线发事件（需在契约 `events[]` 声明，载荷 ≤1KB，
    需 `runtime.permissions` 声明 `widget:emit`）；宿主广播 `widget:event` 并以完整事件名
    `widget:<扩展id>:<贡献id>:<事件>` 触发定时任务事件（用户需在任务里显式填完整事件名）；
  - `bridge.widget.call(widget, action, args?)` → 返回 Promise，受控调用其它小工具契约里声明的动作
    （`widget` 是种类 id，如 `todo` 或 `contrib:<扩展id>:<贡献id>`；需权限 `widget:call`，首次弹中等风险审批；
    若目标小工具有多个实例，可改调 `bridge.call("widget.call", { widget, action, args, instanceId })` 指定实例）；
  - `bridge.call("ai.chat", { prompt, system? })`（P2）→ 让宿主用当前 AI 连接发一次短对话，返回 `{ text }`；
    需 `runtime.permissions` 声明 `ai:chat`（中等风险审批，可「始终允许」），受每日预算、每分钟 10 次限流与
    45 秒超时约束；不写聊天记录。
- 宿主保证：请求在 Worker 超时（15 秒）/ 返回体积（256 KB）内，行为与原 `bridge.handle` 命令一致；
  宿主不信任脚本返回值（状态/结果按 JSON 解析并二次校验）；脚本无法绕过 Broker 直接读写其它小工具存储；
- 事件总线（P1）：宿主广播 `widget:event { widgetId, instanceId, event, payload, ts }`；第三方事件**默认不允许**
  触发定时任务，需内置白名单或用户在任务设置里显式授权。
  - 目前内置白名单已接入定时任务 `event` 触发器：`widget:pomodoro:finished`（番茄钟阶段结束）、
    `widget:todo:completed`（完成一条待办）；由宿主小工具组件在对应动作发生时经 `task_emit_event` 上报。
  - 第三方脚本小工具的 `bridge.widget.emit` 已开放（见本节上方）；事件不会自动触发任务，需在任务里显式订阅
    `widget:<扩展id>:<贡献id>:<事件>`。

### 13.3 开发者对接清单（契约作者）

1. 先确定「只读 state」能覆盖 AI 的查询需求（例如待办给出 `items[].id` 供后续动作引用）；
2. 动作名用稳定动词（`add` / `toggle` / `remove` / `clear_done` / `start` / `stop` / `set_mode` / `set_city`），
   参数与返回尽量结构化（JSON 对象），不要返回大段纯文本；
3. 写动作必须声明 `tier: "write"`；不可恢复的操作标 `dangerous: true`；会联网的动作标 `tier: "external"`；
4. 可选 `events[]` 只声明 ID 化载荷（≤ 1 KB），不携带大段文本或隐私数据；
5. 第三方小工具默认 `aiExposed: false`；确认能力可被 AI 安全调用后再开 `true`，并写清楚 `description`；
6. 在设置页「小工具 → AI 可调用的小工具」能看到并关闭该类型（内置与扩展显式 `aiExposed: true` 的契约均会列出）。
