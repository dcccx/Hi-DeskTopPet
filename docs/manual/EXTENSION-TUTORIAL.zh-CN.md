# Hi-DesktopPet 扩展开发教程

- 适用版本：Hi-DesktopPet v1.0（应用版本 1.0.0，Extension API 1）
- 读者：想给桌宠写扩展的开发者（会基础 JavaScript 即可）
- 维护：开发小助手
- 更新日期：2026-12-17

> 本教程是**手把手实战**：从生成脚手架、在宿主里热重载调试，到打包 `.petpack` 分发给别人。
> 字段级完整参考见 [13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md)，小工具平台设计见 [11-WIDGET-PLATFORM.md](../11-WIDGET-PLATFORM.md)，
> 仅使用软件的用户请看 [USER-MANUAL.zh-CN.md](./USER-MANUAL.zh-CN.md)。
> 英文版：[EXTENSION-TUTORIAL.en.md](./EXTENSION-TUTORIAL.en.md)。

---

## 目录

1. [你会做出什么](#1-你会做出什么)
2. [先理解扩展模型](#2-先理解扩展模型)
3. [准备开发环境](#3-准备开发环境)
4. [实战 A：脚本型小工具（计数器）](#4-实战-a脚本型小工具计数器)
5. [实战 B：交互行为（点击宠物说话）](#5-实战-b交互行为点击宠物说话)
6. [实战 C：声明式小工具（复用内置时钟）](#6-实战-c声明式小工具复用内置时钟)
7. [进阶 A：小工具能力契约（让 AI 调用你的小工具）](#7-进阶-a小工具能力契约让-ai-调用你的小工具)
8. [进阶 B：扩展间命令](#8-进阶-b扩展间命令)
9. [进阶 C：贡献 AI 工具与技能](#9-进阶-c贡献-ai-工具与技能)
10. [进阶 D：皮肤包与通道包](#10-进阶-d皮肤包与通道包)
11. [调试与排错](#11-调试与排错)
12. [打包、分发与安装](#12-打包分发与安装)
13. [权限与安全模型](#13-权限与安全模型)
14. [速查表](#14-速查表)
15. [下一步与参考](#15-下一步与参考)

---

## 1. 你会做出什么

按顺序跟着做，你会完成 3 个可运行的小扩展，并掌握 4 类进阶贡献：

| 章节 | 成果 | 学到什么 |
|---|---|---|
| 实战 A | **计数器**：桌面小工具，点击 +1 / -1，重启后保留数字 | `ext.json`、沙箱脚本、`bridge.render` 视图树、事件、`bridge.call` 与权限 |
| 实战 B | **点击反应**：单击宠物随机说一句台词 | 交互行为、`pet:click`、`pet.say`、调试日志 |
| 实战 C | **我的时钟**：复用宿主内置时钟组件 | 声明式扩展，零代码 |
| 进阶 A | 给计数器加**能力契约**，让 AI 读取计数并 +1 / 清零 | Widget Contract v1、`bridge.widget.*`、AI 暴露开关 |
| 进阶 B | 扩展间命令 `counter:get` | `runtime.commands`、`bridge.handle`、`bridge.call` |
| 进阶 C | **AI 工具 + 技能包**：查天气的 Agent 工具与技能 | `contributes.ai.tools` / `skills`、HTTP 白名单、按宠物安装技能 |
| 进阶 D | 皮肤包 / 通道包扩展 | `contributes.skin` / `dock` |

**前置条件**：

- Windows 10 1803+ / Windows 11；
- Node.js 20+（跑脚手架与前端门禁用）；
- 一份能启动的工程源码（开发模式：`START-DEV.bat` 或 `npm run tauri:dev`）或已安装的 v1.0 应用；
- 基础 JavaScript（本教程脚本都是普通 ES5 风格的 JS，不需要构建工具）。

---

## 2. 先理解扩展模型

### 2.1 两种轨道

| 轨道 | 你写什么 | 宿主怎么执行 | 适合 |
|---|---|---|---|
| **声明式** | 只有 `ext.json` + 素材 | 宿主直接解释清单 | 皮肤、通道包、复用内置组件的小工具（如 `builtin.clock`） |
| **命令式** | `ext.json` + 普通 `.js` 脚本 | 独立**沙箱 Worker**（无 DOM、无 `fetch` / `XHR` / `WebSocket`、无本地存储） | 脚本型小工具、交互行为、扩展间命令 |

能声明式解决就不要写脚本。写脚本时，脚本只能看到全局对象 `bridge`（已冻结），所有宿主能力调用都经宿主校验、按权限裁决、记录审计。

### 2.2 扩展目录结构

```
my-extension/
├─ ext.json            必需：清单（校验规则见 docs/schema/ext.schema.json）
├─ icon.png            清单引用的图标（PNG / JPEG / WebP，≤ 1 MB；建议 128×128）
├─ types.d.ts          可选：给编辑器补全用（见 3.4）
├─ package.json        可选：只是包作者的 devDependencies，不参与运行
├─ widget/index.js     脚本型小工具入口
├─ widget/contract.json 小工具能力契约（进阶 A）
├─ behavior/click.js   交互行为入口
├─ ai/tools.json       AI 工具声明（进阶 C）
└─ skills/xxx/SKILL.md 技能包（进阶 C）
```

### 2.3 生命周期与热重载

- **安装 / 开发目录加载** → 校验清单与文件 → 启用后加载对应贡献。
- **开发目录**（Settings → Extensions → **Dev Directory / 开发目录**）：宿主直接读取你选的本地目录，**不复制文件**；
  每约 1.5 秒检查一次文件变更，自动重新校验、重建 Worker、刷新已打开的小工具。
- 脚本顶层异常会导致启动失败（卡片显示错误）；行为脚本里的异常只写日志，不会拖垮整个扩展。
- 禁用 / 卸载扩展时，它贡献的小工具、通道条目、皮肤记录与技能会一并移除（你的个人数据不受影响）。

### 2.4 `.petpack` 是什么

一个 zip：**根目录直接包含 `ext.json`**（也兼容整包只有一层顶层目录），把扩展名改成 `.petpack` 即可分发/安装。
上限：包体 100 MB、解压后 300 MB、文件数 1024、`ext.json` 256 KB、图标 1 MB、契约文件 16 KB。

---

## 3. 准备开发环境

### 3.1 启动应用（开发模式或安装版均可）

工程根目录：

```bash
npm install
npm run tauri:dev
```

或安装版直接打开 Hi-DesktopPet。桌宠出现后，右键托盘（或宠物）→ **设置**（Settings）→ **扩展**（Extensions）。

### 3.2 用脚手架生成扩展目录

工程根目录已内置脚手架 `packages/create-pet-extension`：

```bash
# 在工程根目录执行；第一个参数是输出目录
npm run new:extension -- my-counter

# 等价于：
node packages/create-pet-extension/bin.js my-counter

# 其它模板：
node packages/create-pet-extension/bin.js my-clicker -t behavior --name "点击反应"
node packages/create-pet-extension/bin.js my-clock -t widget-declarative
```

可用选项：

| 选项 | 说明 |
|---|---|
| `-t, --template <name>` | 模板：`widget-script`（默认）/ `behavior` / `widget-declarative` |
| `-n, --name <显示名>` | `ext.json` 的 `name`（默认取目录名） |
| `--id <反域名>` | `ext.json` 的 `id`（默认 `com.example.<目录名>`） |
| `--list` | 列出可用模板 |
| `-h, --help` | 帮助 |

生成的目录可以直接加载：

1. 设置 → 扩展 → 点 **开发目录**（Dev Directory），选择刚生成的 `my-counter` 目录；
2. 扩展列表出现卡片，带 **开发**（Dev）徽标；
3. 打开 **小工具库**（托盘菜单或 `Ctrl+Alt+L`），找到「计数器」，拖到桌面或点 + 添加。

### 3.3 常用调试手段

- **扩展调试日志**（扩展页底部）：脚本里 `bridge.log(level, message)` 的最后 20 条输出，约 3 秒自动刷新；`level` 为 `debug / info / warn / error`，`message` ≤ 400 字符。
- **权限审计日志**（扩展页底部）：每次桥调用的时间、扩展、能力、决策（自动放行 / 已批准 / 已拒绝 / 超时拒绝 / 自动禁用 / 崩溃等）与摘要，可导出 CSV。
- **手动重载**：卡片上的刷新按钮「重新加载开发目录」；修改文件保存后通常 1.5 秒内自动生效。
- **移除开发目录**：只删除扩展索引，不删磁盘文件。
- **一键禁用所有第三方扩展**（扩展页顶部开关）：出问题时先一键关掉所有扩展脚本，便于定位。

### 3.4 编辑器类型补全（可选）

`packages/pet-extension-types/` 提供 `pet-extension-types`（类型与 `ext.json` JSON Schema）。在扩展目录里：

```bash
npm i -D pet-extension-types
```

在 `.js` / `.ts` 第一行加：

```js
/// <reference types="pet-extension-types/global" />
```

在 VS Code 的 `.vscode/settings.json` 关联 schema：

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

> 类型包与 schema 随宿主的 Extension API 1 同步；`widget:emit` / `widget:call` / `ai:chat` 三项较新权限以宿主安装扫描结果为准。

---

## 4. 实战 A：脚本型小工具（计数器）

### 4.1 看模板生成的文件

`my-counter/` 里应有：

```
my-counter/
├─ ext.json
├─ icon.png
├─ types.d.ts
└─ widget/index.js
```

**ext.json**（模板内容）：

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-counter",
  "name": "我的脚本小工具",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "脚本型小工具示例：点击按钮计数，演示 bridge.render 受限视图树。",
  "tags": ["widget", "example"],
  "type": "widget",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "widgets": [
      {
        "id": "counter",
        "title": "计数器",
        "kind": "script",
        "entry": "widget/index.js",
        "size": { "w": 240, "h": 120 }
      }
    ]
  },
  "runtime": { "permissions": [] }
}
```

逐项解释：

| 字段 | 说明 |
|---|---|
| `schemaVersion` | 固定 `1` |
| `id` | 全局唯一、反域名写法（至少两段，小写字母 / 数字 / `. _ -`，3–64 字符，不能有 `..`，首尾不能是 `. _ -`） |
| `name` | 显示名，1–60 字符 |
| `version` | SemVer（`1.0.0`） |
| `type` | `widget`；`type` 必须与贡献匹配（有 `contributes.widgets` 就用 `widget`；多种贡献混用可用 `bundle`） |
| `requires.desktoppet` | 宿主版本范围，如 `>=0.1.0 <2.0.0` |
| `requires.api` | 固定 `1` |
| `contributes.widgets[].kind` | `script`（脚本型）或 `builtin.<内置种类>`（声明式） |
| `contributes.widgets[].entry` | 仅 `script` 可用，相对 `ext.json` 的 `.js` 文件；**不要**再写 `runtime.entry` |
| `size` | 初始窗口宽高（40–2000）；用户仍可自由缩放 |
| `runtime.permissions` | 需要的宿主权限，按需声明；这里暂无 |

> 注意：清单里**不允许未知字段**（写错字段名会被直接拒绝）。JSON 不能写注释。

**widget/index.js**（模板内容）：

```js
// 运行在沙箱 Worker 中：没有 DOM / fetch，只能通过 bridge 与宿主交互
var count = 0

function draw() {
  bridge.render({
    type: 'stack',
    gap: 6,
    children: [
      { type: 'text', text: '点击次数：' + count, size: 'lg', bold: true },
      {
        type: 'row',
        gap: 6,
        children: [
          { type: 'button', label: '+1', action: 'inc', primary: true },
          { type: 'button', label: '-1', action: 'dec' }
        ]
      }
    ]
  })
}

bridge.on('widget:action', function (payload) {
  var action = payload && payload.action
  if (action === 'inc') count += 1
  else if (action === 'dec') count -= 1
  draw()
})

draw()
```

### 4.2 关键概念：受限视图树 `bridge.render(view)`

宿主按白名单渲染你提交的 JSON 视图树，**不解析 HTML、不用 innerHTML**；每次 `render` 替换整棵树。
可用节点：

| 节点 `type` | 字段 | 说明 |
|---|---|---|
| `stack` / `row` | `children[]`、`gap?`（0–24） | 纵向 / 横向排列 |
| `text` | `text`（≤400 字）、`size?`（`sm/md/lg/xl`）、`tone?`（`default/muted/accent/success/danger`）、`bold?` | 文本 |
| `bar` | `percent`（0–100）、`label?`、`text?` | 进度条 |
| `button` | `label`（≤60）、`action`（≤60，为空则禁用）、`primary?`、`disabled?` | 点击后宿主发 `widget:action` 事件，`payload = { action }` |
| `spacer` | 无 | 占位 |

限制：嵌套深度 ≤ 8，每层子节点 ≤ 64，整棵树 ≤ 256 KB；未知 `type` 显示「未知视图节点」而不崩溃。

### 4.3 改造：让计数在重启后保留

模板的 `count` 只在内存里，窗口重建就归零。用 `bridge.call('storage.get' / 'storage.set')` 持久化到**扩展自己的数据目录**：

**第一步**：在 `ext.json` 的 `runtime.permissions` 里声明读写扩展数据权限：

```json
"runtime": { "permissions": ["fs:read:appdata", "fs:write:appdata"] }
```

**第二步**：把 `my-counter/widget/index.js` 改成：

```js
var NS = 'counter'
var KEY = 'count'

var count = 0
var ready = false

function draw() {
  bridge.render({
    type: 'stack',
    gap: 6,
    children: [
      { type: 'text', text: ready ? '点击次数：' + count : '读取中…', size: 'lg', bold: true },
      {
        type: 'row',
        gap: 6,
        children: [
          { type: 'button', label: '+1', action: 'inc', primary: true },
          { type: 'button', label: '-1', action: 'dec' }
        ]
      }
    ]
  })
}

function save() {
  return bridge
    .call('storage.set', { ns: NS, key: KEY, value: count })
    .catch(function (err) {
      bridge.log('warn', '保存计数失败：' + String((err && err.message) || err))
    })
}

bridge.on('widget:action', function (payload) {
  if (!ready) return
  var action = payload && payload.action
  if (action === 'inc') count += 1
  else if (action === 'dec') count -= 1
  else return
  draw()
  save()
})

draw()

bridge
  .call('storage.get', { ns: NS, key: KEY })
  .then(function (res) {
    if (typeof res.value === 'number') count = res.value
    ready = true
    draw()
  })
  .catch(function (err) {
    bridge.log('warn', '读取计数失败：' + String((err && err.message) || err))
    ready = true
    draw()
  })
```

保存文件，等约 2 秒自动热重载（或点卡片上的重载按钮）；此时小工具窗口会重新加载脚本。
点「+1」几次，关闭该小工具再从小工具库重新添加，计数仍然保留。

**要点**：

- `storage.get` 返回 `{ value }`，键不存在时为 `null`；`storage.set` 返回 `{ ok: true }`。
- `ns`（命名空间）与 `key` 只能用安全 token 字符（字母、数字、`_ - .` 等，避免路径分隔符与 `..`）。
- `fs:read:appdata` 是低风险；`fs:write:appdata` 是中风险，**首次调用可能弹审批窗**（允许一次 / 本次会话允许 / 拒绝），允许后才写入。
- 所有 `bridge.call` 参数 ≤ 64 KB、结果 ≤ 256 KB；超时 30 秒（需确认的能力 90 秒）。
- 如果在数据读取完成前用户就点了按钮，`ready` 为 false 会忽略，避免加载完成后覆盖用户操作；这是可选的体验优化。

### 4.4 自己验证

- [ ] 扩展卡片显示名称、版本、类型与权限清单（读写扩展数据）
- [ ] 小工具库出现「计数器」，添加到桌面后显示「读取中…」再变为「点击次数：0」
- [ ] 点 +1 / -1 数字变化；重新加载扩展后数字保留
- [ ] 首次写入时出现审批窗（若此前未授权），拒绝后数字仍变但保存失败日志出现在扩展调试日志
- [ ] 扩展调试日志中无未处理异常

---

## 5. 实战 B：交互行为（点击宠物说话）

### 5.1 生成目录

```bash
npm run new:extension -- my-clicker -t behavior --name "点击反应"
```

目录：

```
my-clicker/
├─ ext.json
├─ icon.png
├─ types.d.ts
└─ behavior/click.js
```

`ext.json`：

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-clicker",
  "name": "点击反应",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "交互行为示例：单击宠物时随机说一句台词。",
  "tags": ["behavior", "example"],
  "type": "behavior",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "behaviors": [{ "id": "on-click", "on": "click", "entry": "behavior/click.js" }]
  },
  "runtime": { "permissions": ["pet:act"] }
}
```

- `contributes.behaviors[].on` 用**短名**：`click` / `dblclick` / `hover` / `idle`。
- `runtime.permissions` 只申请真正用到的：让宠物说话需要 `pet:act`（中风险，首次调用会弹审批窗）。

### 5.2 写行为脚本

`my-clicker/behavior/click.js`：

```js
var LINES = ['干嘛戳我？', '在呢在呢。', '再点就要收费啦。', '今天也要开心哦。']

bridge.on('pet:click', function () {
  var line = LINES[Math.floor(Math.random() * LINES.length)]
  bridge
    .call('pet.say', { text: line, ms: 2500 })
    .then(function () {
      bridge.log('info', '已说：' + line)
    })
    .catch(function (err) {
      bridge.log('warn', '说话失败：' + String((err && err.message) || err))
    })
})
```

行为脚本的规则：

- 所有行为脚本与 `runtime.entry` **合并在同一个 Worker** 里执行；每个行为文件被 `try/catch` 包裹，单个行为抛错只写日志，不影响扩展其他部分。
- 纯行为扩展**不需要**写 `runtime.entry`。
- 宿主广播的事件名带 `pet:` 前缀：

  | 事件 | payload | 时机 |
  |---|---|---|
  | `pet:click` | `null` | 单击宠物 |
  | `pet:dblclick` | `null` | 双击宠物 |
  | `pet:hover` | `{ inside: boolean }` | 鼠标进入 / 离开宠物窗口 |
  | `pet:idle` | `{ seconds: 45 }` | 45 秒无交互后触发，随后重新计时 |

### 5.3 加载与验证

1. 设置 → 扩展 → **开发目录** → 选择 `my-clicker`；
2. 首次单击宠物会弹出「AI 请求确认」风格的中等风险审批（扩展请求控制宠物），选择允许；
3. 宠物冒气泡说出台词；扩展页底部「扩展调试日志」出现 `已说：…`；
4. 修改台词保存后，约 1.5 秒自动重载，再点宠物验证。

### 5.4 再加一个双击行为（练习）

在 `ext.json` 的 `contributes.behaviors` 增加一项：

```json
[
  { "id": "on-click", "on": "click", "entry": "behavior/click.js" },
  { "id": "on-dblclick", "on": "dblclick", "entry": "behavior/dblclick.js" }
]
```

新建 `behavior/dblclick.js`：

```js
bridge.on('pet:dblclick', function () {
  bridge
    .call('pet.playAction', { name: '待机' })
    .catch(function (err) {
      bridge.log('debug', '当前皮肤没有这个动作：' + String((err && err.message) || err))
    })
})
```

> `pet.playAction` 的 `name` 是动作 id 或标签，不同皮肤动作名不同；找不到会返回错误，属于正常情况。

---

## 6. 实战 C：声明式小工具（复用内置时钟）

```bash
npm run new:extension -- my-clock -t widget-declarative
```

`my-clock/ext.json`：

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-clock",
  "name": "我的时钟",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "声明式小工具示例：复用宿主内置时钟组件，通过 options 预设初始配置。",
  "tags": ["widget", "example"],
  "type": "widget",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "widgets": [
      {
        "id": "clock",
        "title": "时钟",
        "kind": "builtin.clock",
        "options": { "h24": true, "seconds": false },
        "size": { "w": 240, "h": 110 }
      }
    ]
  }
}
```

- 声明式小工具**没有脚本、没有权限、没有 `entry`**；宿主直接实例化内置组件（或同名覆盖）。
- `options` 是该小工具实例的初始配置。宿主当前支持的内置种类：

  | `kind` | 内容 | `options` |
  |---|---|---|
  | `builtin.clock` | 时钟 | `{ h24?: boolean, seconds?: boolean }` |
  | `builtin.sys` | 系统状态（CPU / 内存 / GPU / 电池） | `{}` |
  | `builtin.disk` | 全部已知磁盘 | `{}` |
  | `builtin.weather` | 天气（Open-Meteo） | `{ city?: string }` |
  | `builtin.todo` | 待办清单 | `{ items?: [{ id, text, done }] }` |
  | `builtin.pomodoro` | 番茄钟 | `{ workMin?, breakMin?, mode?, running?, endsAt? }` |

- 与内置同名的声明式小工具会**覆盖**小工具库里的内置条目；扩展禁用 / 卸载后内置条目自动恢复。
- 声明式能解决时优先声明式：零权限、零沙箱开销、复用经过测试的宿主组件。

---

## 7. 进阶 A：小工具能力契约（让 AI 调用你的小工具）

扩展小工具默认**不向 AI 导出**。要让 Agent 的 `widget_read` / `widget_call` 能读写你的小工具，需要在 `contributes.widgets[]` 声明一份**能力契约（Widget Contract v1）**，并在脚本里注册处理器。

### 7.1 写契约文件

在 `my-counter/widget/contract.json` 新建（`widget` 必须与贡献的 `id` 一致，这里是 `counter`）：

```json
{
  "protocolVersion": 1,
  "widget": "counter",
  "title": "计数器",
  "description": "读写桌面计数器小工具的当前计数",
  "stateExternal": false,
  "aiExposed": true,
  "aiContext": "计数器小工具保存一个整数 count。",
  "stateSchema": {
    "type": "object",
    "properties": {
      "count": { "type": "number" }
    },
    "required": ["count"]
  },
  "actions": [
    {
      "name": "inc",
      "title": "加一",
      "description": "把计数加 1",
      "tier": "write",
      "dangerous": false,
      "input": { "type": "object", "properties": {}, "additionalProperties": false }
    },
    {
      "name": "dec",
      "title": "减一",
      "description": "把计数减 1",
      "tier": "write",
      "dangerous": false,
      "input": { "type": "object", "properties": {}, "additionalProperties": false }
    },
    {
      "name": "reset",
      "title": "清零",
      "description": "把计数重置为 0（不可恢复）",
      "tier": "write",
      "dangerous": true,
      "input": { "type": "object", "properties": {}, "additionalProperties": false }
    }
  ],
  "events": []
}
```

字段与限制：

- 必填：`protocolVersion`（固定 1）、`widget`、`title`（1–40 字）、`description`（1–160 字）、`stateSchema`（JSON Schema 对象）。
- `aiExposed`：第三方默认 `false`，显式写 `true` 才向 AI 导出（用户仍可在设置里关闭）。
- `stateExternal`：状态读取是否需要联网；`true` 时完全离线模式禁止读取。
- `actions` 0–16 个：`name` 小写字母开头、小写字母 / 数字 / `_`、2–32 字符且不重复；`title` 必填 1–40 字；`tier` = `read` / `write` / `external`；
  `dangerous: true` 表示每次强制确认（即使权限模式为完全自动或写了「本次会话允许」）。
- `events` 0–8 个：`name` 规则同动作名；发送事件前必须在契约里声明。
- `input` 必填（即使无参数也要写 `{ "type": "object", ... }`）。
- 契约可以内联成对象，也可以像这里一样写成包内 `.json` 文件路径（≤ 16 KB）。

### 7.2 在 ext.json 中挂上契约

把 `my-counter/ext.json` 的 `contributes.widgets[0]` 改成：

```json
{
  "id": "counter",
  "title": "计数器",
  "kind": "script",
  "entry": "widget/index.js",
  "size": { "w": 240, "h": 120 },
  "contract": "widget/contract.json"
}
```

保存等待热重载。卡片如果提示契约错误，会写明具体哪个字段不合法。

### 7.3 在脚本里注册状态与动作处理器

在 `my-counter/widget/index.js` 末尾追加（复用前面的 `count`、`ready`、`draw`、`save`）：

```js
function snapshot() {
  return { count: count }
}

bridge.widget.state(function () {
  return snapshot()
})

bridge.widget.action('inc', function () {
  if (!ready) return Promise.reject(new Error('计数器尚未加载完成'))
  count += 1
  draw()
  return save().then(snapshot)
})

bridge.widget.action('dec', function () {
  if (!ready) return Promise.reject(new Error('计数器尚未加载完成'))
  count -= 1
  draw()
  return save().then(snapshot)
})

bridge.widget.action('reset', function () {
  count = 0
  ready = true
  draw()
  return save().then(snapshot)
})
```

说明：

- `bridge.widget.state(handler)`：注册读状态处理器，`handler({ widgetId, instanceId })` 返回状态快照对象（可返回 Promise）。
- `bridge.widget.action(name, handler)`：注册指定动作，`handler(args, ctx)`，其中 `ctx` 含 `widgetId`、`instanceId`、`action`、`args`；返回结果必须可 JSON 序列化且 ≤ 256 KB。
  也支持 `bridge.widget.action(handler)` 注册通配处理器 `handler(args, ctx, action)`；同一动作名只能注册一次。
- `bridge.widget.describe(handler)` 可选，用于返回契约补充 / 动态能力对象。
- 这些处理器由宿主**按需远程调用**，脚本无法绕过 Broker 直接读写其它小工具的存储。

### 7.4 开关与验证

1. 确保扩展已启用，且 **设置 → 小工具 → AI 可调用的小工具** 里对应类型开关为开（扩展契约 `aiExposed: true` 后会出现在列表里，可随时关闭）；
2. 桌面上要有这个计数器小工具实例（没有实例时 AI 会提示先添加）；
3. 在聊天窗切到 **Agent** 模式，问它：
   - 「桌面上计数器现在是多少？」
   - 「把计数器加一，然后告诉我现在的值。」
   - 「把计数器清零。」（应弹出危险动作确认，不能「本次会话允许」）
4. 对照小工具界面，数字应同步变化；扩展页审计日志中出现对应决策记录。

权限口径（与 Agent 内置工具一致）：

| `tier` | ask（默认） | auto-low | full-auto | 定时任务 | 完全离线 |
|---|---|---|---|---|---|
| `read` | 确认 | 自动 | 自动 | 允许 | 允许 |
| `write` | 确认 | 确认 | 自动 | 拒绝 | 允许 |
| `external` | 确认 | 确认 | 自动 | 拒绝 | 拒绝 |

### 7.5 可选：发事件与调用其它小工具

```js
// 需要在 ext.json 的 runtime.permissions 里加 "widget:emit"，并在契约 events[] 声明 "reset"
bridge.widget.emit('reset', { count: 0 }).then(function () {
  bridge.log('info', '已发送 reset 事件')
})
```

- 完整事件名是 `widget:<扩展id>:<贡献id>:<事件>`（例如 `widget:com.example.my-counter:counter:reset`）。
- 用户需在定时任务的「事件触发」里显式填这个完整事件名才会触发；第三方事件默认不允许触发任务。
- 跨小工具调用：`bridge.widget.call('todo', 'add', { text: '买牛奶' })`（需 `runtime.permissions` 加 `"widget:call"`，属中风险，首次可能审批；
  目标动作受其契约 `tier` / `dangerous` 约束；多个实例时用 `bridge.call('widget.call', { widget, action, args, instanceId })` 指定实例）。
- 调用 AI：`bridge.call('ai.chat', { prompt: '用一句话总结：…', system: '…' })`（需 `"ai:chat"`，受预算、每分钟 10 次限流与 45 秒超时约束，不写聊天记录）。

---

## 8. 进阶 B：扩展间命令

适合把「数据服务」拆成一个扩展，供另一个扩展调用。

### 8.1 提供方

`ext.json`：

```json
{
  "schemaVersion": 1,
  "id": "com.example.counter-service",
  "name": "计数器服务",
  "version": "1.0.0",
  "type": "behavior",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "behaviors": [{ "id": "service", "on": "idle", "entry": "service.js" }]
  },
  "runtime": {
    "permissions": [],
    "commands": ["counter:get"]
  }
}
```

> 宿主要求扩展至少声明一项贡献，且只有 `runtime.entry` 与 `contributes.behaviors[].entry` 会被合并进同一个 Worker 执行。
> 纯命令提供方直接把自己的脚本写在行为入口里即可（不需要 `runtime.entry`，也**不要**把同一文件同时写进两处，否则会被加载两次、命令重复注册）；
> 事件 `idle`/`click` 用不上也没关系，服务脚本里只注册 `bridge.handle`，不监听事件即可。

`service.js`：

```js
var value = 0
bridge.handle('counter:get', function (params) {
  var step = params && typeof params.step === 'number' ? params.step : 0
  value += step
  return { value: value, at: Date.now() }
})
```

### 8.2 调用方

任何扩展脚本里直接调用：

```js
bridge.call('counter:get', { step: 1 })
  .then(function (res) {
    bridge.log('info', 'counter:get 返回 ' + JSON.stringify(res))
  })
  .catch(function (err) {
    bridge.log('warn', '调用失败：' + String((err && err.message) || err))
  })
```

规则：

- 命令名格式为 `a:b`：小写字母数字，可带 `-`（建议不要用 `_`，保证各版本路由一致），`a` 1–32 字符、`b` 1–40 字符，不能重复。
- `runtime.commands` 必须先声明，脚本里 `bridge.handle` 未声明的命令会直接抛错；同一 Worker 内不能重复注册同名命令。
- handler 接收 `params`，可返回普通值或 Promise；返回值必须 JSON 可序列化且 ≤ 256 KB；抛错会以错误消息回传给调用方。
- 调用超时 15 秒；多个提供方时后启用者覆盖前者；提供方崩溃 / 停用 / 卸载会让挂起调用立即失败，未安装时返回「没有扩展提供命令 X」。
- 宿主能力名（`pet.info`、`http.fetch` 等）不会被命令路由截获，始终走权限裁决。

---

## 9. 进阶 C：贡献 AI 工具与技能

### 9.1 新建 aiPack 目录

AI 扩展没有专用脚手架模板。新建目录 `my-weather-ai` 并创建以下文件即可（`icon.png` 可以直接复制脚手架模板目录里的 128×128 图标）：

```
my-weather-ai/
├─ ext.json
├─ icon.png
├─ ai/tools.json
└─ skills/weather-brief/SKILL.md
```

`ext.json`：

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-weather-ai",
  "name": "天气小助手",
  "version": "1.0.0",
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "为 Agent 提供经纬度天气查询工具与天气简报技能。",
  "tags": ["ai", "weather"],
  "type": "aiPack",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "ai": {
      "tools": ["ai/tools.json"],
      "skills": ["skills/weather-brief"]
    }
  },
  "runtime": {
    "permissions": ["http:fetch"],
    "network": { "allowedHosts": ["api.open-meteo.com"] }
  }
}
```

### 9.2 `ai/tools.json`：声明式 AI 工具

```json
{
  "schemaVersion": 1,
  "tools": [
    {
      "name": "weather_at",
      "label": "查天气",
      "description": "查询给定经纬度当前位置的天气（只读，联网）",
      "tier": "read",
      "url": "https://api.open-meteo.com/v1/forecast?latitude={{lat}}&longitude={{lon}}&current_weather=true",
      "parameters": {
        "type": "object",
        "properties": {
          "lat": { "type": "number", "description": "纬度，例如 31.23" },
          "lon": { "type": "number", "description": "经度，例如 121.47" }
        },
        "required": ["lat", "lon"],
        "additionalProperties": false
      }
    }
  ]
}
```

规则（安装扫描与运行时使用同一套校验）：

| 字段 | 规则 |
|---|---|
| `schemaVersion` | 固定 `1`；文件 ≤ 128 KB，`tools` 1–16 个 |
| `name` | `^[a-z][a-z0-9_]{1,40}$`；不能与内置 Agent 工具重名、不能是 `load_skill`、不能以 `mcp_` 开头；跨扩展重名先启用者优先 |
| `label` | 可选，≤ 20 字（默认等于 `name`） |
| `description` | 1–240 字，模型靠它判断何时调用，写清楚用途与是否联网 |
| `tier` | `read`（只读）或 `write`（默认视为写操作） |
| `url` | `https://`、≤ 1000 字符、无空白；`{{参数名}}` 必须在 `parameters.properties` 声明 |
| `parameters` | `type: object`；`properties` ≤ 12 个，属性只支持 `string / number / integer / boolean` 与可选 `description`；`required` 只能是已声明属性 |

- 扩展必须声明 `runtime.permissions: ["http:fetch"]`，且 `runtime.network.allowedHosts` 命中工具 URL 的主机（这里 `api.open-meteo.com`），否则安装时直接拒绝。
- 调用时参数按声明类型校验、百分号编码后填入模板；请求仅 HTTPS GET、不跟随重定向、响应 ≤ 256 KB，结果文本回给模型（截断 12000 字符）。
- 工具调用遵循 Agent 权限模式并写入审计日志；在 `ask` 下 `read` / `write` 都会弹审批窗，`auto-low` 下 read 自动、write 弹窗，`full-auto` 下自动。
- 示例使用 Open-Meteo 公共接口，不需要 API Key；城市到经纬度的转换这里留给模型或用户直接提供坐标（或再声明一个地理编码工具）。

### 9.3 `skills/weather-brief/SKILL.md`：技能包

```markdown
---
title: 天气简报
description: 用经纬度查询当前天气，并用三句话给出中文简报
---

# 天气简报

当用户询问某地天气时：

1. 先向用户确认地点对应的经纬度（lat / lon）；已有坐标则直接使用。
2. 调用 `weather_at` 工具，传入 `lat` 与 `lon`。
3. 读取返回结果中的 `current_weather`（温度、风速、天气代码等）。
4. 用三句话输出简报：地点、当前温度与风况、一句出行或穿衣建议。
5. 不编造预报；工具失败时如实告知并给出错误原因。

边界：每次只查询一个地点；不发送与天气无关的用户隐私。
```

- 技能采用**渐进式披露**：系统提示词只列目录（名称 + 描述），模型判断相关后调用 `load_skill` 读取正文。
- 技能名规则：`^[a-z][a-z0-9-]{1,39}$`（不以 `-` 结尾）；`SKILL.md` ≤ 64 KB；读取时正文截断 12000 字符。
- `contributes.ai.skills` 的每一项可以是技能目录本身（含 `SKILL.md`，名称 = 目录名），也可以是包含多个 `<技能名>/SKILL.md` 或 `<技能名>.md` 的容器目录；路径必须是包内已存在的目录。
- 同名优先级：宠物专属目录 `pets/<petId>/skills/` > 全局技能池 `<数据根>/skills/` > 扩展贡献 > 内置 4 个技能。
- **扩展贡献的技能安装后默认关闭**：在 **设置 → AI → 技能** 选好宠物（管理对象）后，在「其他技能」里找到「天气简报」，点 **安装** 才对这只宠物启用；之后可开关。
- 修改 `SKILL.md` 保存后热重载，技能正文更新在下一轮对话生效。

### 9.4 验证

1. 把 `my-weather-ai` 加入开发目录（或打包安装）；
2. 设置 → AI → 技能 → 选择宠物 → 找到扩展技能点「安装」；
3. 在聊天窗用 Agent 模式提问：「我在北纬 31.23、东经 121.47，现在天气怎么样？」
4. 应看到审批窗（工具联网审批）→ 批准后返回天气；可查看工具步骤卡片与扩展审计日志。

> 扩展也可以贡献 AI 人格：`contributes.ai.persona: "persona.yaml"`（可选），格式与内置 `persona.yaml` 一致；通常直接复用宿主人格时不需要写。

---

## 10. 进阶 D：皮肤包与通道包

### 10.1 皮肤包（`contributes.skin`）

声明式皮肤扩展把一份皮肤素材目录打包分发。最稳妥的起点是**在应用里导出当前皮肤**，查看真实生成的 `ext.json` 与目录布局，再改成自己的路径。

最小清单形态：

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-skin",
  "name": "我的桌面宠物",
  "version": "1.0.0",
  "type": "skin",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "skin": {
      "renderer": "live2d",
      "entry": "assets/pet.model3.json",
      "thumbnail": "assets/thumb.png"
    }
  }
}
```

- `renderer` 取值：`live2d` / `spine` / `model3d` / `video` / `frames` / `static`。
- `entry` 是相对 `ext.json` 的入口路径（Live2D 为 `.model3.json`；Spine 为骨架 `.json` / `.skel`；素材相关文件必须实际打进包内）。
- `thumbnail` 可选，PNG / JPEG / WebP，≤ 1 MB。
- 可选字段：`render`（缩放 / 锚点 / 内边距 / fps）、`animation`（待机、随机动作、过渡混合、lookAt）、
  `expressions`（点击 / 双击表情与可选表情表）、`lines`（台词池）——字段与 `docs/04-EXTENSION-SYSTEM.md` 中的 `skin.json` 一一对应。
- 皮肤扩展记录 id 为 `ext:<扩展id>`；在 **设置 → 皮肤** 里显示「扩展」徽标，可「设为当前」；禁用 / 卸载扩展时会从列表移除。
- 素材许可必须由你负责：商业游戏角色素材不可随包分发；二创素材请遵守原许可（如 CC BY-NC-SA 4.0 要求署名、非商用、相同方式共享）。
- Spine 素材仍需要用户自行导入运行时的版本要求不变（在设置 → 皮肤底部诊断区导入）。

### 10.2 通道包（`contributes.dock`）

```json
{
  "schemaVersion": 1,
  "id": "com.example.my-dock",
  "name": "开发者常用通道",
  "version": "1.0.0",
  "type": "dockPack",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "dock": {
      "groups": [
        {
          "name": "常用",
          "items": [
            { "type": "url", "target": "https://github.com", "label": "GitHub" },
            { "type": "file", "target": "C:\\Users\\Public\\Desktop\\notes.txt", "label": "笔记" },
            { "type": "action", "action": "open-settings", "label": "打开设置" }
          ]
        }
      ]
    }
  }
}
```

- `groups` 1–20 组，组名 1–32 字符；每组 `items` 最多 200 项。
- 条目 `type`：`app` / `url` / `file` 需要 `target`；`action` 需要 `action`（内置动作 id，例如打开设置、切换皮肤等，可在设置 → 快捷通道的「内置动作」下拉里查看当前可用项）。
- 可选 `label`（≤ 60 字符）、`icon`（包内相对路径）。
- 扩展贡献的条目以 `ext:` 开头，不与用户自己的条目混淆；扩展禁用 / 卸载时自动移除，重新启用后恢复。
- 用户自己也可以从 **设置 → 扩展 → 导出 → 通道包** 导出一个可用模板。

---

## 11. 调试与排错

### 11.1 排查顺序

1. 卡片是否带 **已禁用** / **开发** 徽标？扩展是否启用？
2. 是否打开了 **一键禁用所有第三方扩展**？
3. 扩展调试日志有没有 `bridge.log` 输出或错误？
4. 权限审计日志里对应调用是「自动放行」「已批准」还是「已拒绝 / 超时拒绝」？
5. 开发目录是否选对（直接选含 `ext.json` 的那层）；保存后等 2 秒或点「重新加载开发目录」。
6. 涉及 AI 工具 / 技能 / 契约：确认设置里的开关（AI 可调用的小工具、技能已安装、Agent 模式已开）。

### 11.2 常见错误对照表

| 现象 / 报错 | 原因与改法 |
|---|---|
| 「contributes.widgets[0].entry 指向的文件不存在」 | `entry` 写错或文件没打进包；路径相对 `ext.json`，用 `/` 分隔 |
| 「contributes.widgets[0].entry 只能用于 kind=script」 | 声明式小工具（`builtin.*`）不能写 `entry` |
| 「声明了 http:fetch 但没有 network.allowedHosts」 | 两者必须成对出现；主机只写域名（可 `*.example.com`），不带协议 / 端口 / 路径 |
| 「声明了 network.allowedHosts 但没有 http:fetch 权限」 | 去掉多余主机或补上权限 |
| 「runtime.commands「X」不合法」 | 命令必须是 `a:b` 格式，小写字母数字与 `-`（建议不用 `_`），不重复 |
| 「runtime.permissions 里的「X」不在宿主白名单内」 | 检查拼写；可用权限见第 13 节 |
| 「未知字段 `xxx`」 | 清单 `deny_unknown_fields`：字段名区分大小写，拼错的字段会被拒 |
| 小工具卡片一直显示「脚本正在启动…」 | 脚本顶层抛错或没有调用 `bridge.render`；看扩展调试日志 |
| `bridge.handle` 抛「未在 runtime.commands 中声明」 | 先在清单 `runtime.commands` 列出命令名 |
| 调用命令报「没有扩展提供命令 X」 | 提供方未安装 / 被禁用 / 未运行，或命令名拼写不一致 |
| `bridge.call('storage.get')` 被拒绝 | 未声明 `fs:read:appdata`，或审批被拒绝 / 超时 |
| 契约校验报「契约 widget「X」需与 contributes.widgets[].id「Y」一致」 | 契约里的 `widget` 要写贡献 id（如 `counter`），不是扩展 id |
| 契约报字段不合法 | 字段名严格 camelCase，未知字段被拒；`input` 与 `stateSchema` 必须是对象 |
| AI 看不到你的小工具 | 契约 `aiExposed` 不是 `true`；设置里该小工具被关；桌面没有该小工具实例 |
| AI 调用小工具返回 `permission_denied` | 用户在设置 → 小工具 → AI 可调用里关闭了该类型 |
| AI 工具不出现 | `contributes.ai.tools` 路径不对；`runtime.permissions` 缺 `http:fetch` 或 `allowedHosts` 未命中工具 URL 主机；名字与内置工具冲突 |
| 技能列表没有你的技能 | 技能目录路径未在 `contributes.ai.skills` 声明；安装后默认关闭，需在设置 → AI → 技能里选宠物后点「安装」 |
| 改了文件没热重载 | 只有「开发目录」加载的扩展支持自动热重载；确认卡片带「开发」徽标；等 1.5 秒或手动重载 |

---

## 12. 打包、分发与安装

### 12.1 打包成 `.petpack`

确保 `ext.json` 在 zip 根目录（不要多包一层文件夹，虽然宿主兼容单层顶层目录，但根目录最稳妥）。
在**扩展目录的上一级**执行（PowerShell）：

```powershell
# 先准备输出目录
New-Item -ItemType Directory -Force -Path .\dist | Out-Null

# 把 my-counter 目录里的内容压到 zip 根目录（Linux/macOS 的 zip 命令同理）
Compress-Archive -Path .\my-counter\* -DestinationPath .\dist\my-counter.zip -Force
Rename-Item .\dist\my-counter.zip my-counter.petpack
```

或用 macOS / Linux / Git Bash 的 `zip`：

```bash
cd my-counter
zip -r ../dist/my-counter.petpack . -x '.*' -x 'node_modules/*'
```

> 不要把 `node_modules/`、`.git/`、TypeScript 源文件（除非需要）打进包；入口脚本必须是普通 `.js`。

检查包根：

```text
my-counter.petpack
├─ ext.json
├─ icon.png
├─ widget/index.js
└─ widget/contract.json
```

体积上限：包体 ≤ 100 MB、解压后 ≤ 300 MB、文件数 ≤ 1024、`ext.json` ≤ 256 KB、`icon` ≤ 1 MB、契约 ≤ 16 KB。

### 12.2 在应用里安装与预览

1. 设置 → 扩展 → **导入 .petpack** → 选择 `dist/my-counter.petpack`；
2. 预览显示名称、id、版本、体积、包含内容与权限清单；含高风险权限必须勾选信任；
3. 点「安装」或「覆盖安装」（同 id 覆盖升级）；
4. 卡片上可以启用 / 禁用 / 导出 / 卸载；验证功能与开发目录一致。

### 12.3 从链接安装（GitHub）

- 把 `.petpack` 上传为 GitHub Release 资源或 Issue 附件，复制**直链**；
- 扩展页「**从链接安装**」粘贴直链，应用下载到数据目录 `downloads/`（自动只保留最新 10 个），先预览再安装；
- 仅允许 `https://github.com/...` 与 `https://*.githubusercontent.com/...`，路径需包含 `.petpack`，最多 6 次跳转、≤ 100 MB；其他来源请下载后本地导入。

### 12.4 版本与升级

- 保持 `id` 不变，升级时递增 SemVer `version`；覆盖安装会替换旧版本并保留用户为实例保存的配置 / 存储数据（按扩展 id 隔离）。
- 用户卸载扩展时，会移除它贡献的小工具、通道条目、皮肤记录与技能；扩展独立存储与配置随卸载清理（具体以安装预览与审计为准，重要数据不建议只存在扩展里）。

### 12.5 发布前自测清单

- [ ] `ext.json` 在编辑器按 schema 无报错（或对照 `docs/schema/ext.schema.json`）
- [ ] 开发目录加载成功，卡片显示正确版本 / 类型 / 权限，无调试日志异常
- [ ] 脚本型小工具：添加到桌面后渲染正常，按钮点击有反应，重启小工具 / 重载扩展状态正确
- [ ] 行为脚本：每个事件触发有预期效果与日志
- [ ] 权限最小化：只声明用到的权限；`http:fetch` 与 `allowedHosts` 成对；`shell:exec` 有充分理由
- [ ] 契约：`aiExposed` 符合预期，`dangerous` 标在不可恢复动作上，AI 读写与小工具界面同步
- [ ] AI 工具 / 技能：预览校验通过；技能按宠物安装后可用
- [ ] 打包后 `.petpack` 能在干净的扩展页导入、预览并运行
- [ ] 禁用 / 重新启用 / 卸载后无残留条目或报错

---

## 13. 权限与安全模型

### 13.1 权限清单

宿主可校验的权限（`runtime.permissions` 只能从这里选，声明了才可调用对应能力）：

| 权限 | 风险 | 能做什么 | 对应 `bridge` 方法 |
|---|---|---|---|
| `pet:read` | 低 | 读取当前皮肤、位置、表情、窗口范围等 | `pet.info` |
| `pet:act` | 中 | 换肤、播放动作、设置表情、气泡说话 | `pet.setSkin`、`pet.playAction`、`pet.setExpression`、`pet.say`、`pet.speak` |
| `widget:read-config` | 低 | 读取小工具实例配置 | `config.get` |
| `widget:write-config` | 中 | 修改小工具实例配置 | `config.set` |
| `http:fetch` | 中 | 向 `allowedHosts` 内主机发 HTTPS GET | `http.fetch` |
| `fs:read:appdata` | 低 | 读取扩展自己的存储 | `storage.get` |
| `fs:write:appdata` | 中 | 写入扩展自己的存储 | `storage.set` |
| `shell:exec` | **高** | 运行本机命令（命令名不带路径，参数不经 shell，cwd 限扩展数据目录，15 秒超时） | `shell.exec` |
| `notify` | 低 | 桌面吐司通知 | `notify` |
| `clipboard:read` | 中 | 读取剪贴板文本 | `clipboard.read` |
| `clipboard:write` | 中 | 写入剪贴板文本 | `clipboard.write` |
| `widget:emit` | 低 | 按契约声明的事件名发事件（载荷 ≤ 1 KB） | `widget.emit` / `bridge.widget.emit` |
| `widget:call` | 中 | 调用其它小工具契约动作 | `widget.call` / `bridge.widget.call` |
| `ai:chat` | 中 | 用当前 AI 连接发一次短对话（受预算与限流） | `ai.chat` |

> 前 11 项在 `docs/schema/ext.schema.json` 的 `permission` 枚举中；后 3 项为 Widget Contract P2 新增权限，由宿主 `PERMISSIONS` 表校验，安装扫描以宿主结果为准。

### 13.2 执行边界

- **沙箱 Worker**：无 DOM、无 `fetch` / `XHR` / `WebSocket` / `importScripts`、无本地存储；全局只有冻结的 `bridge`。
- **数据边界**：`storage.*` 只能访问本扩展自己的 namespaced 存储；`http.fetch` 只能 HTTPS GET、不跟随重定向、响应 ≤ 256 KB，主机必须在 `network.allowedHosts`；
  `shell.exec` 命令名不允许带路径、参数数组不经 shell、每次调用单独确认。
- **返回值校验**：宿主不信任脚本返回值，桥调用结果与契约状态 / 动作结果都会按 JSON 解析、校验体积并二次校验。
- **审批**：中 / 高风险能力首次调用弹审批窗（允许一次 / 本次会话允许 / 拒绝）；`shell:exec` 与标记 `dangerous` 的动作每次单独确认，不提供「本次会话允许」；
  60 秒无操作自动拒绝；会话授权仅内存，重启失效。
- **自动禁用**：Worker 崩溃 / 启动失败 / 超时会终止并按策略自动禁用扩展，原因写入审计日志；扩展页「一键禁用所有第三方扩展」可立即停掉全部脚本。
- **隐私**：不要把 API Key、Token、剪贴板内容写入日志或发往未声明的主机；不要在扩展里收集用户数据。

### 13.3 调试权限的建议顺序

1. 先只用低风险权限跑通核心功能（`pet:read`、`widget:read-config`、`fs:read:appdata`）；
2. 需要写操作时再逐项加 `pet:act` / `fs:write:appdata`；观察审批与审计记录是否如预期；
3. `shell:exec`、`clipboard:write`、`http:fetch` 等敏感权限必须有必要理由，并在扩展说明里写清用途。

---

## 14. 速查表

### 14.1 `bridge` API

```ts
bridge.call(method, params?): Promise<unknown>  // 宿主能力或扩展命令
bridge.on(event, handler): () => void           // 订阅事件，返回取消函数
bridge.handle(command, handler): () => void     // 注册扩展命令（需 runtime.commands 声明）
bridge.render(view): void                       // 提交视图树（仅脚本型小工具）
bridge.log(level, message): void                // debug | info | warn | error；≤ 400 字符
```

脚本型小工具额外提供（冻结对象 `bridge.widget`）：

```ts
bridge.widget.describe(handler): () => void             // 契约补充 / 动态能力
bridge.widget.state(handler): () => void                // handler(ctx) => state
bridge.widget.action(name, handler): () => void         // handler(args, ctx) => result
bridge.widget.action(handler): () => void               // 通配：handler(args, ctx, action)
bridge.widget.emit(event, payload?): Promise<unknown>   // 需 widget:emit，事件需已声明
bridge.widget.call(widget, action, args?): Promise<unknown> // 需 widget:call
```

限制：参数 ≤ 64 KB、结果 ≤ 256 KB；调用超时 30 秒（需确认的能力 90 秒）；扩展间命令 15 秒；Worker 启动就绪 30 秒。

### 14.2 宿主能力

| 方法 | 参数 | 返回 | 权限 |
|---|---|---|---|
| `pet.info` | `{}` | `{ skinId, name, type, bounds, position, ... }` | `pet:read` |
| `pet.setSkin` | `{ id }` | `{ skinId }` | `pet:act` |
| `pet.playAction` | `{ name }` | `{ actionId }` | `pet:act` |
| `pet.setExpression` | `{ name }` | `{ actionId }` | `pet:act` |
| `pet.say` / `pet.speak` | `{ text, ms? }`（text ≤ 200 字） | `{ result }` | `pet:act` |
| `config.get` | `{ key }` | `{ value }` | `widget:read-config` |
| `config.set` | `{ key, value }` | `{ ok: true }` | `widget:write-config` |
| `storage.get` | `{ ns, key }` | `{ value }` | `fs:read:appdata` |
| `storage.set` | `{ ns, key, value }` | `{ ok: true }` | `fs:write:appdata` |
| `http.fetch` | `{ url, opts?: { method?: "GET" } }` | `{ status, body }` | `http:fetch` + `allowedHosts` |
| `shell.exec` | `{ cmd, args?, cwd? }` | `{ code, stdout, stderr, timedOut }` | `shell:exec`（每次确认） |
| `notify` | `{ text, level? }` | `{ ok: true }` | `notify` |
| `clipboard.read` | `{}` | `{ text }` | `clipboard:read` |
| `clipboard.write` | `{ text }` | `{ ok: true }` | `clipboard:write` |

### 14.3 事件

| 事件 | payload | 说明 |
|---|---|---|
| `pet:click` / `pet:dblclick` | `null` | 单击 / 双击宠物 |
| `pet:hover` | `{ inside: boolean }` | 鼠标进入 / 离开 |
| `pet:idle` | `{ seconds: 45 }` | 空闲 45 秒 |
| `widget:action` | `{ action }` | 脚本小工具按钮点击 |
| `widget:event` | `{ widgetId, instanceId, event, payload, ts }` | 小工具事件广播 |

### 14.4 脚手架 CLI

```bash
npm run new:extension -- <目录> [-t widget-script|behavior|widget-declarative] [-n 显示名] [--id com.example.xxx]
node packages/create-pet-extension/bin.js --list
node packages/create-pet-extension/bin.js --help
```

### 14.5 校对命令

```bash
npm run check        # tsc + eslint + prettier（工程自身改动）
npm run check:rust   # cargo fmt / clippy / test（工程自身改动）
```

---

## 15. 下一步与参考

- 字段级参考：[13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md)（清单字段、视图节点、`bridge` 权限表、契约、AI 工具 / 技能）
- 扩展体系设计与安全：[04-EXTENSION-SYSTEM.md](../04-EXTENSION-SYSTEM.md)
- 小工具平台与契约：[11-WIDGET-PLATFORM.md](../11-WIDGET-PLATFORM.md)
- 用户使用与设置：[USER-MANUAL.zh-CN.md](./USER-MANUAL.zh-CN.md)
- JSON Schema：[docs/schema/ext.schema.json](../schema/ext.schema.json)
- 类型包：`packages/pet-extension-types/`（`index.d.ts`、`global.d.ts`、`schema/ext.schema.json`）
- 脚手架模板：`packages/create-pet-extension/templates/`（`widget-script` / `behavior` / `widget-declarative`）
- 旧 `.petwidget` 兼容包格式：`docs/examples/README.md`

写好了扩展想做贡献？欢迎按仓库 `CONTRIBUTING.md` 提交；涉及第三方角色素材请先确认授权与许可要求。
