# Hi-DesktopPet — 扩展与插件体系

- 版本：v0.3
- 日期：2026-12-24
- 作者：开发小助手
- 状态：E0–E4a 已落地（2026-12-16）

---

## 0. 为什么扩展体系是核心而不是附加

Hi-DesktopPet 的扩展包可能来自**远程下载、来源不可信**的渠道（仓库分享、链接安装，以及未来的远程订阅分发）。一旦开放第三方扩展安装，**任何用户上传的扩展包都可能在别人的机器上运行代码**。这决定了三件事：

1. 扩展包格式必须在 v1 就定死，不能先做「本地导入」再补「远程加载」
2. 扩展的代码执行必须**默认进沙箱**，不能靠「约定大家都是好人」
3. 宿主与扩展之间必须有**显式权限模型**，而不是「扩展想干什么就干什么」

同时，扩展体系是把「一款桌宠」变成「一个平台」的唯一路径：皮肤、快捷通道、小工具、交互行为、AI 人格，全部走同一套扩展机制，扩展分发也就有了统一的包形态。

## 1. 双轨设计：声明式优先，命令式兜底

绝大多数扩展是**纯数据**（一份 JSON + 若干素材文件），不需要执行任何代码 —— 这类扩展零沙箱成本、零安全风险、零审核负担。

只有需要写逻辑的扩展（小工具组件、交互行为、AI 工具）才进入沙箱。

| 轨道 | 内容 | 执行方式 | 安全等级 |
|---|---|---|---|
| **声明式** | 皮肤、通道包、widget 的静态配置 | 宿主直接解释 JSON | 无代码执行，最安全 |
| **命令式** | widget 的动态组件、交互行为脚本、AI 工具、Agent 扩展 | 沙箱 Worker 中执行 JS | 受限 API + 权限声明 |

**设计原则**：能声明式就不命令式。宿主 API 要让声明式能覆盖 80% 场景，命令式只作为逃生舱。

## 2. 扩展包格式

### 2.1 目录结构

```
my-extension/
├─ ext.json              ← 必需，manifest
├─ icon.png              ← 列表图标（128×128）
├─ preview.png           ← 预览图（分享展示用，640×360 或更大）
├─ LICENSE               ← 许可
├─ README.md             ← 说明（扩展描述可由此生成）
├─ assets/               ← 任意素材
├─ widget/
│  └─ index.js           ← 命令式 widget（可选）
├─ behavior/
│  └─ click.js           ← 交互行为（可选）
└─ agent/
   ├─ tools.js           ← AI 工具定义（可选）
   └─ skills/            ← Agent 技能包（可选）
```

**统一打包格式**：`.petpack` = ZIP，根目录含 `ext.json`。可直接分享，也用于仓库 / Release 分发。

### 2.2 manifest 规范

```jsonc
{
  "schemaVersion": 1,
  "id": "com.example.whale-girl",       // 全局唯一，建议反向域名
  "name": "DS鲸鱼娘",
  "version": "1.2.0",
  "author": { "name": "游小侠", "url": "https://..." },
  "license": { "spdx": "CC-BY-NC-SA-4.0" },
  "icon": "icon.png",
  "preview": "preview.png",
  "description": "一只住在桌面右下角的鲸鱼娘",
  "tags": ["live2d", "whale"],

  "type": "bundle",        // skin | dockPack | widget | behavior | aiPack | bundle

  "requires": {
    "desktoppet": ">=1.0.0 <2.0.0",   // 宿主版本约束
    "api": 1                          // 扩展 API 版本
  },

  "contributes": {
    // ── 皮肤 ──────────────────────────────────
    "skin": {
      "renderer": "live2d",                       // live2d|spine|model3d|video|frames
      "entry": "assets/c_0120.model3.json",
      "thumbnail": "assets/thumb.png",
      "render": {
        "scale": 1.0,
        "anchor": { "x": 0.5, "y": 1.0 },
        "padding": 12,
        "fps": 60
      },
      "animation": {
        "idle": "Idle",
        "randomActions": ["Hammer", "BubbleGum"],
        "randomIntervalSec": { "min": 8, "max": 30 },
        "transitionMix": 0.25,
        "lookAt": true
      },
      "expressions": {
        "click": "脸红",
        "doubleClick": "爱心眼",
        "available": ["脸红", "爱心眼", "星星眼", "生气", "悲伤"]
      },
      "lines": {                       // 台词池，继承/覆盖宿主默认
        "click": ["诶？", "怎么啦"],
        "doubleClick": ["嘿嘿"],
        "idle": ["今天也要加油哦"],
        "morning": ["早上好~"]
      }
    },

    // ── 快捷通道包 ──────────────────────────────
    "dock": {
      "groups": [
        {
          "name": "常用",
          "items": [
            { "type": "app", "target": "C:\\Program Files\\...\\app.exe",
              "icon": "assets/ide.png", "label": "IDE" },
            { "type": "url", "target": "https://github.com", "label": "GitHub" },
            { "type": "action", "action": "pet.next-skin", "label": "换肤" }
          ]
        }
      ]
    },

    // ── 小工具（声明式） ─────────────────────────
    "widgets": [
      { "id": "pomodoro", "title": "番茄钟", "kind": "builtin.pomodoro",
        "options": { "focusMin": 25, "breakMin": 5 } },
      // 脚本型：E3 起支持（沙箱 Worker 中执行），见 §15.1
      { "id": "my-gauge", "title": "网络延迟", "kind": "script",
        "entry": "widget/index.js", "size": { "w": 280, "h": 90 } }
    ],

    // ── 交互行为（命令式） ───────────────────────
    "behaviors": [
      { "id": "on-click", "on": "click", "entry": "behavior/click.js" },
      { "id": "on-idle", "on": "idle", "entry": "behavior/idle.js" }
    ],

    // ── AI 能力 ─────────────────────────────────
    "ai": {
      "persona": "persona.yaml",         // 人格定义（可选）
      "tools": ["agent/tools.js"],        // 自定义工具（可选）
      "skills": ["agent/skills/"],        // Agent 技能目录（可选）
      "model": { "provider": "anthropic", "model": "claude-sonnet-4" }  // 可选覆盖
    }
  },

  // ── 运行时与权限 ───────────────────────────────
  "runtime": {
    "entry": "widget/index.js",           // 命令式入口（多入口则每个 contributes 项各自指定）
    "permissions": [
      "pet:read",                          // 读取当前皮肤/表情/位置
      "pet:act",                           // 换肤、播动作、说话
      "widget:read-config",
      "widget:write-config",
      "http:fetch",                        // 访问网络（受 host 白名单限制）
      "fs:read:appdata",                   // 读应用数据目录
      "fs:write:appdata",
      "shell:exec"                         // 执行命令 —— 默认拒绝，需用户显式授权
    ],
    "network": { "allowedHosts": ["api.open-meteo.com"] },
    "commands": ["pet:hello"]             // 可被其他扩展调用的命令
  }
}
```

### 2.3 字段规范要点

| 字段 | 规则 |
|---|---|
| `id` | 全局唯一，建议 `反向域名.包名`；安装时冲突则拒绝并提示 |
| `version` | SemVer |
| `requires.api` | 扩展 API 版本，宿主按此提供兼容层；不匹配则拒绝加载 |
| `requires.desktoppet` | 宿主版本范围 |
| `type` | `bundle` 表示一个包同时贡献多种能力；单类型包更易分发 |
| `contributes.*.entry` | 相对 manifest 的路径，禁止 `..` 与绝对路径 |
| `runtime.permissions` | 白名单式声明，**未声明即禁止** |
| `runtime.network.allowedHosts` | 精确到 host，不支持通配符（`*.example.com` 允许，但需通配符声明） |
| `license` | SPDX 标识，公开分发时建议填写 |

## 3. 沙箱与权限模型

### 3.1 执行环境

命令式扩展运行在**独立 Web Worker** 中：

```
┌─────────────────────────────────────────┐
│ 主窗口 (Trusted)                        │
│  ├─ 渲染宿主                            │
│  ├─ 权限裁决器 PermissionBroker         │
│  └─ API 桥 (postMessage, 结构化克隆)     │
└──────────┬──────────────────────────────┘
           │ 仅结构化克隆消息，无对象引用
┌──────────▼──────────────────────────────┐
│ Sandbox Worker (Untrusted)              │
│  ├─ 无 DOM、无 window、无 localStorage   │
│  ├─ 无 fetch / XMLHttpRequest           │
│  ├─ 仅能调用宿主注入的 bridge.postMessage│
│  └─ 超时/内存上限，可被随时 terminate     │
└─────────────────────────────────────────┘
```

**硬性约束**：
- 扩展 JS 以 `blob:` URL 形式在 Worker 中加载，宿主不提供任何 Node/Electron 集成
- 桥接只接受 JSON 可序列化的消息，**不接受回调函数**（不能传引用）
- Worker 有 30 秒无响应超时；主窗口可强制 terminate
- 单个扩展 Worker 内存上限软性监控（超限告警）

### 3.2 权限裁决

所有宿主 API 调用经 `PermissionBroker`：

```
扩展 Worker ──(请求)──> PermissionBroker ──(裁决)──> 宿主实现
                            │
                            ├─ manifest.permissions 是否包含该能力？
                            ├─ 该能力是否需要用户确认？
                            │    ├─ 静态授权（用户此前勾选「允许此扩展执行命令」）→ 直接放行
                            │    └─ 动态授权 → 弹确认窗（一次性 / 本次会话 / 永久）
                            └─ 记录审计日志
```

**权限分级**：

| 级别 | 能力 | 默认 |
|---|---|---|
| 低 | `pet:read`、`widget:read-config`、`fs:read:appdata` | 静默放行 |
| 中 | `pet:act`、`widget:write-config`、`fs:write:appdata`、`http:fetch` | 首次弹窗（可永久授权） |
| 高 | `shell:exec`、`fs:read:arbitrary` | **每次**弹窗确认，不支持永久授权 |

`shell:exec` 采用「每次确认」是有意的：这类命令的破坏性无法靠白名单预判。

**落地口径（2026-12-15，详见 §13）**：低风险静默放行（审计 `auto`）；中风险首次弹审批窗口，
可选「拒绝 / 始终允许 / 允许一次」，选「始终允许」写入 `extension_grants` 表（后续记 `granted`，
卸载扩展或连续崩溃自动禁用时清除），「允许一次」不落授权；高风险（`shell:exec`）只给「允许一次 / 拒绝」，
每次都弹，后端收到 `allow_always` 也会降级为单次。审批 60 秒未确认按拒绝（`timeout`）。
未声明权限直接拒绝（`blocked`）；所有裁决与执行结果都写审计日志。

### 3.3 远程扩展的双层审核

因为远程扩展内容来自陌生开发者，宿主必须假设**所有远程扩展都是恶意的**：

| 防护 | 说明 |
|---|---|
| 静态扫描 | 安装前解析 manifest，检测 `..` 路径穿越、可疑二进制、声明与实际不符 |
| 沙箱执行 | 所有 JS 在受限 Worker，宿主 API 全部经裁决 |
| 权限最小化 | 未声明即禁止；高危能力需逐次确认 |
| 网络白名单 | 精确 host 匹配，默认无网络 |
| 审计日志 | 所有调用记录，可导出供用户检查 |
| 一键禁用 | 设置页可「全部禁用第三方扩展」，或按包禁用 |
| 崩溃隔离 | 扩展崩溃不影响宿主；连续崩溃自动禁用该扩展 |

### 3.4 扩展间通信

扩展之间**默认不互通**。需要协作时通过显式的 `commands` 声明：

```json
"runtime": { "commands": ["weather:get"] }
```

宿主提供命令注册表：`扩展A 注册命令 → 扩展B 通过 bridge.call("weather:get", args) 调用`。调用同样经裁决，且被调扩展的权限不因此提升（B 只能用 A 声明导出的能力，A 需自行在导出时做过滤）。

### 3.5 应用命令窗口守卫（2026-12-15 已补；原「应用命令不受 ACL 管辖」缺口）

**事实**：`src-tauri/gen/schemas/acl-manifests.json` 里只有各**插件**的权限条目，
我们自己用 `#[tauri::command]` 注册的命令（`dock_launch`、`config` 系列、`skins_import` …）
**完全不在 ACL 里**。也就是说 Tauri 2 的 capability 只约束插件命令，应用命令对
**任何已建窗口**都可达——包括将来加载第三方 HTML 的 `widget-ext-*`。

**后果**：本文 §3 写的「第三方扩展天然零权限」**目前只对插件命令成立**。
一个恶意 `.petwidget` 只要在脚本里 `invoke('dock_launch', …)`，就能启动任意进程，
绕开 PermissionBroker 与审计日志。这条必须在 E1 沙箱阶段之前修掉，否则沙箱是纸糊的。

**候选修法**（按代价排序，E1 时择一）：

1. **运行时守卫（最小改动）**：所有敏感命令签名加 `window: tauri::WebviewWindow`，
   进来先查 `window.label()`；`widget-ext-*` / `widget-*` 一律拒绝，
   只在 `pet`/`dock`/`library`/`chat`/`settings` 放行。约 20 行 + 每个敏感命令一行调用。
2. **搬进 local plugin**：把敏感命令做成 Tauri 插件（哪怕同进程），ACL 立刻生效，
   可以用 capability 精确到「哪个窗口能调哪个命令」。工作量中等，但这是官方正解。
3. **拆进程**：第三方 widget 走独立 webview 进程 + 自定义 IPC，最彻底也最重。

**已落地（2026-12-15，方案 1 加强版）**：不逐个改命令签名，而是在 `lib.rs` 的
`invoke_handler` 外层统一包一层守卫（`src-tauri/src/ipc_guard.rs`），用
`invoke.message.webview_ref().label()` 判调用方窗口，**默认拒绝**：
- 放行：`pet` / `library` / `chat` / `settings` / `bubble` / `toast` / `approval` / `widget-ghost`、
  `dock-form-*`（非空后缀）、`widget-<内置种类>-<序号>`（内置种类：`clock` / `sys` / `dock`）；
  旧 label `dock` / `panel` 也保留放行。
- 拒绝：`widget-ext-*`（外部导入小工具）以及任何不在名单里的窗口；拒绝时记 WARN
  `IPC 拒绝：窗口「…」不能调用应用命令「…」` 并 reject 给前端。
- 2 条单测（放行名单 / 拒绝名单）。

注意：E1 时仍建议按方案 2 把敏感命令搬进 local plugin 用官方 ACL 做精细到命令的授权；
当前守卫已堵住第三方窗口直达应用命令的缺口。**新增内置小工具种类时**要往
`ipc_guard.rs` 的 `BUILTIN_WIDGET_KINDS` 补一项，否则该 widget 调应用命令会被拒。
内置 `widget-*` 的 `capabilities/widget.json` 仍只给插件级最小能力（窗口拖动与几何查询，
不含 shell/dialog/剪贴板/自启）。

## 4. 扩展的安装与生命周期

### 4.1 安装流程

```
来源：本地 zip / .petpack / GitHub 链接下载
  → 解压到临时目录
  → 静态扫描（manifest 校验 + 路径安全 + 体积上限）
  → 显示「这个扩展想要什么权限」清单（人类可读）
  → 用户确认安装（高危权限需单独勾选）
  → 复制到 extensions/<id>/
  → 索引写入 SQLite
  → 发送事件 extension:installed → 相关窗口热重载
```

**体积上限**：单个扩展包 ≤ 100 MB，解压后总占用 ≤ 300 MB。

### 4.2 生命周期

```
installed → enabled → active（被使用中） → disabled → removed
```

- `disabled`：已安装但不加载（不影响宿主）
- `active`：被当前皮肤 / 面板 / 事件引用，正在加载
- 引用计数：皮肤被选中时其扩展 active；切换走则降级
- 卸载：若有其他扩展依赖它 → 提示；被当前皮肤引用 → 先切回默认皮肤

### 4.3 热重载

开发模式下改扩展文件 → 监听文件变化 → 重建该扩展的 Worker → 重新注册贡献项，无需重启应用。生产模式下不监听。

## 5. 扩展 API（宿主提供给声明式与命令式）

### 5.1 声明式 API

宿主解释 manifest 直接生成 UI，无需扩展写代码：

```ts
// 宿主侧，扩展作者在 manifest 里声明即可
type WidgetSpec = {
  id: string
  title: string
  kind: 'builtin.clock' | 'builtin.sys' | 'builtin.disk'
      | 'builtin.weather' | 'builtin.todo' | 'builtin.pomodoro'
      | 'script'                        // 指向命令式扩展
  options?: Record<string, unknown>
  size?: { w: number; h: number }
}
```

内置 widget 种类由宿主提供，扩展只需带参数（如「番茄钟 25/5」「天气城市=北京」）。**大部分小工具扩展根本不需要写代码。**

> **2026-12-14 边界调整**：widget 的形态已改为「每个 widget 一个独立桌面窗口」，可由用户从小工具库
> 添加 / 拖到桌面。**脚本型 widget（`kind: "script"`）推迟到 E1 沙箱完成后**；在此之前只支持声明式，
> 包格式统一收敛到 [11-WIDGET-PLATFORM.md](./11-WIDGET-PLATFORM.md) §10 的 `.petwidget`：
> `widget.json` + `thumbnail.png`（+ 可选静态 `template.html`，含 `<script>` 直接拒绝）。
> 外部 widget 跑在 `widget-ext-*` 窗口里，capability 零权限，数据由宿主按 `hosts` 白名单代取。
> **2026-12-16 更新**：E3 已落地脚本型小工具（§15.1），`kind: "script"` + `entry` 通过校验后
> 在沙箱 Worker 中执行，经 `bridge.render` 提交受限视图树。

### 5.2 命令式 API（bridge）

```ts
// 注入到 sandbox worker 全局的 bridge 对象
interface Bridge {
  // 请求-响应
  call<T>(method: string, params?: unknown): Promise<T>

  // 事件订阅（宿主 → 扩展）
  on(event: string, handler: (payload: unknown) => void): () => void

  // 日志（进宿主日志，用户可见）
  log(level: 'debug' | 'info' | 'warn' | 'error', message: string): void
}

// 可用方法（受 permissions 约束）
'pet.info'        → { skinId, name, type, bounds, position }
'pet.setSkin'     (id)                        [pet:act]
'pet.playAction'  (name, loop?)               [pet:act]
'pet.setExpression'(name)                      [pet:act]
'pet.say'         (text, ms?)                 [pet:act]
'pet.speak'       (text)          → 让宠物用气泡说出任意文本
'pet.setLookAt'   (x, y | null)                [pet:act]
'pet.onInteraction'(cb)         → 订阅单击/双击/拖拽事件

'config.get'      (key)                       [widget:read-config]
'config.set'      (key, value)                [widget:write-config]
'storage.get'     (ns, key)                   [fs:read:appdata]
'storage.set'     (ns, key, value)            [fs:write:appdata]

'http.fetch'      (url, opts)                 [http:fetch]
'shell.exec'      (cmd, args)                 [shell:exec，每次确认]

'ai.chat'         (messages, opts)            [见 AI 层文档]
'ai.tool.register'(def)                       [aiPack]
'ai.skill.list'   ()                          [aiPack]

'notify'          (level, text)               // 右下角吐司
'window.open'     (target)                    // 与宿主同一套启动逻辑
'clipboard.read'  () / 'clipboard.write'(text)
```

**注意**：`pet.say` 与 `pet.speak` 的区别 —— `say` 从台词池随机取一句，`speak` 说指定内容。后者给 AI 用。

**E1 实际实现（2026-12-15）**：上面是目标接口；E1 先落地了 15 个方法与 11 项权限：
`pet.info`（`pet:read`）、`pet.setSkin` / `pet.playAction` / `pet.setExpression` / `pet.say` / `pet.speak`
（`pet:act`）、`config.get` / `config.set`、`storage.get` / `storage.set`（写扩展数据目录下的
`config.json` / `storage.json`）、`http.fetch`、`shell.exec`、`notify`、`clipboard.read` / `clipboard.write`。
`pet.setLookAt` / `pet.onInteraction` / `window.open` / `ai.*` 与扩展间 `commands` 调用尚未实现
（随 E3 / A3 / E2 落地）；`bridge.on` 事件订阅通道已保留，宿主暂无事件推送。详见 §13。

## 6. 皮肤作为扩展

原有设计里的「皮肤」概念，现在是扩展体系的一个子类型。**迁移路径**：

| 旧设计 | 新设计 |
|---|---|
| `skins/<id>/skin.json` | `extensions/<id>/ext.json`（`type: "skin"` 或 `bundle`） |
| `skin.json` 的 `render`/`animation`/`expressions`/`lines` | `contributes.skin.*`（字段一一对应） |
| `dock` 字段 | `contributes.dock`（可独立成 `dockPack`） |
| `lines.json` 独立文件 | 合并进 `contributes.skin.lines`（保留独立文件作为可选） |

**保留旧格式兼容**：`skins/` 目录继续被扫描，作为「内置皮肤」处理（等价于预装的扩展）。这样已有的 Live2D / Spine 素材目录可以直接用，不必立刻迁移。

## 7. 扩展的组合与冲突

| 场景 | 规则 |
|---|---|
| 两个皮肤声明同一 `id` | 安装时拒绝后者，提示已存在 |
| 两个 widget 声明同一 `id` | 后者拒绝，需改名 |
| 多个扩展给同一事件注册 behavior | 全部执行，按扩展安装顺序，可被用户禁用单个 |
| 多个扩展注册同一命令 | 后者覆盖前者，警告 |
| 扩展依赖未安装的扩展 | 标记为「依赖缺失」，禁用并提示 |
| 扩展要求不兼容的宿主版本 | 拒绝安装，说明版本要求 |

## 8. 官方内置扩展

宿主自带一批「官方扩展」，既是功能也是示范：

| 扩展 | 类型 | 说明 |
|---|---|---|
| 内置皮肤集 | bundle | Live2D 鲸鱼娘、序列帧示例、3D 示例 |
| 内置小工具集 | widget | 时钟、天气、系统状态、待办、番茄钟、便签、剪贴板 |
| 内置通道集 | dockPack | 常用应用预设（浏览器、终端、文件管理器） |
| 天气查询 | widget | 供其他扩展复用的 `weather:get` 命令提供者 |
| 待办服务 | widget | 供其他扩展复用的待办读写命令提供者 |

设计意图：把「数据提供者」也做成扩展，其他扩展就能通过命令复用它们，而不是各自实现一遍。

## 9. 开发者体验

目标是让扩展作者**不需要读源码**就能写出来。

### 9.1 脚手架

```bash
node packages/create-pet-extension/bin.js my-widget            # 或 npm run new:extension -- my-widget
node packages/create-pet-extension/bin.js my-clicker -t behavior --name "点击反应"
node packages/create-pet-extension/bin.js my-clock -t widget-declarative
```

模板：`widget-script`（默认，脚本型小工具）、`behavior`（交互行为）、`widget-declarative`（复用内置时钟）。
生成：

```
my-widget/
├─ ext.json         # 模板（经宿主真实校验）
├─ icon.png         # 128×128 图标
├─ types.d.ts       # /// <reference types="pet-extension-types/global" />
├─ package.json     # devDependencies: pet-extension-types（仅类型补全）
├─ widget/index.js  # 仅脚本型小工具模板
└─ behavior/click.js# 仅行为模板
```

完整开发指南见 [13-EXTENSION-SDK.md](./13-EXTENSION-SDK.md)（对应本文 §15.4）。

### 9.2 本地调试

```bash
npm run dev          # 启动宿主
# 在设置 → 扩展 → 开发模式 → 添加本地目录
# 修改文件 → 自动热重载
```

调试辅助 API（仅开发模式）：
```js
bridge.log('info', '状态: ' + state)
bridge.inspect(widget)   // 在宿主开发者面板里可视化检查
```

### 9.3 类型定义

`packages/pet-extension-types/`（npm 包 `pet-extension-types`，v1.0.0）提供 `ext.json` 的 JSON Schema
（与 `docs/schema/ext.schema.json` 完全一致，Rust 单测保证同步）与 `bridge` / 清单 / 视图树的 TypeScript 定义，
VSCode 可自动补全与校验。用法与完整 API 见 [13-EXTENSION-SDK.md](./13-EXTENSION-SDK.md)。

## 10. 兼容性与版本策略

| 变更类型 | 是否破坏 | 处理 |
|---|---|---|
| 新增 manifest 字段 | 否 | 宿主忽略未知字段 |
| 新增 API 方法 | 否 | `requires.api` 不变 |
| 修改字段语义 | 是 | 提升 `api` 主版本号 |
| 删除 API 方法 | 是 | 提升 `api` 主版本号，宿主保留旧版兼容层至少一个大版本 |

**宿主提供多版本 API 兼容层**：扩展声明 `requires.api: 1` 的，宿主按 v1 语义提供 `bridge`；未来 v2 引入新方法时，v1 扩展继续可用。

## 11. 安全清单（发布前逐项核对）

- [ ] 扩展代码不进入主窗口上下文
- [ ] 桥接消息只接受 JSON 可序列化值，不传对象引用
- [ ] 路径解析拒绝 `..`、绝对路径、符号链接逃逸
- [ ] 网络请求强制走宿主代理，白名单精确匹配
- [ ] `shell:exec` 每次确认，且在用户指定的工作目录内执行
- [ ] 扩展崩溃不影响宿主
- [ ] 连续崩溃自动禁用
- [ ] 所有权限调用有审计日志，用户可查看与导出
- [ ] 设置页有「一键禁用所有第三方扩展」
- [ ] 卸载扩展时彻底清理 Worker、缓存、存储命名空间

