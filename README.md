# Hi-DesktopPet

> A desktop companion application — Live2D / Spine / 3D / video / sprite-frame pet rendering, quick-launch dock, desktop widgets, and an AI chat & agent layer.

[English](./README.en.md) | 简体中文

---

## 这是什么

Hi-DesktopPet 是一款常驻 Windows 桌面的宠物应用。宠物本体可热替换为 **Live2D / Spine / 3D 模型 / 视频 / 序列帧** 五种形态中的任意一种，并附带：

- **快捷应用通道** —— 一排图标，点一下直接启动常用软件
- **桌面小工具** —— 时钟、天气、系统状态、待办、番茄钟
- **交互反馈** —— 点击/拖拽/双击都有表情与台词响应
- **养成与收集** —— 每只宠物独立的等级 / 每日互动 / 连续签到 / 成就 / 皮肤图鉴（v1.2）
- **AI 对话与 Agent** —— 聊天模式轻量，Agent 模式能干活（v1.1+）
- **扩展体系** —— 皮肤、通道包、小工具、交互行为、AI 人格都可自制与分发（v1.0+）

**当前状态（v1.0 开发完成）**：M0–M7 主体、E0–E4a（扩展体系：`.petpack` 安装 / 沙箱与权限 / 声明式与命令式扩展 / 本地目录开发模式 / 皮肤与通道包导出 / GitHub 链接安装）、A0–A5（本地 AI 聊天、人格、L1 工具、**Agent 模式** 26 个内置工具与审批窗、上下文预算与自动压缩、每宠物独立文件夹、主机白 / 黑名单、扩展 AI 工具 / Skills / MCP、定时任务与长期记忆、用量预算与本地完全离线模型）、多 AI 连接（每条连接独立密钥，按定时任务 / 会话 / 宠物 / 全局默认选择）、养成系统（每宠物独立等级 / 互动 / 成就 / 皮肤图鉴）、Widget Broker P1/P2（第三方小工具契约 / `bridge.widget.*` / 跨工具调用 / `ai.chat` / 状态摘要注入）、对话自动抽取记忆（默认关闭）与设置页快捷通道管理（横向模式 / 贴边吸附 / 整体显隐）已完成；`docs/` 下有用户手册、扩展 SDK 与许可文档，远程仓库与 GitHub Release 待发布。

## 核心特性

| 能力 | 说明 | 状态 |
|---|---|---|
| 多形态渲染 | 一套 `PetRenderer` 接口适配五种渲染类型 | ✅ 已完成 |
| 透明置顶窗口 | 无边框、置顶、可鼠标穿透 | ✅ 已完成 |
| 角色包围盒穿透 | 窗口收紧到角色像素范围，其余区域不挡桌面 | ✅ 已实现 |
| 桌面小工具 | 时钟 / 系统状态（CPU / 内存 / GPU 占用与功耗）/ 磁盘状态（全部磁盘）/ 天气（动态图标）/ 待办 / 番茄钟 / 快捷通道坞，独立窗口自由缩放；官方与第三方扩展可继续贡献 | ✅ 已完成 |
| 全局吐司与设置 | 分层反馈、设置页、快捷键录制、开机自启、日志与崩溃恢复 | ✅ 已完成 |
| 扩展体系 | `.petpack` 安装 / 导出（皮肤 / 通道包）、GitHub 链接安装、`.petwidget` 兼容；声明式小工具 / 皮肤 / 通道包与命令式脚本小工具 / 行为脚本 / 扩展间命令；沙箱 Worker + 权限裁决 + 审计 + 开发目录热重载 + 脚手架与类型包 | ✅ E0–E4a |
| 本地 AI 对话与 Agent | pi-ai / pi-agent-core 流式聊天；设置 → AI 九个标签页（模型与连接 / 人格与聊天 / Agent 模式 / 技能 / 上下文 / 定时任务 / 记忆 / 用量与预算 / 宠物数据）；多 AI 连接（独立密钥，任务 > 会话 > 宠物 > 全局默认，支持轻量连接）；人格 `persona.yaml`、聊天头像、两种聊天窗形态；L1 工具与 Agent 模式 26 个内置工具（文件 / 命令 / 联网 / 应用 / 宠物 / 记忆 / 小工具能力契约）、权限模式与危险操作强制确认、审批窗、上下文预算与自动压缩、联网白 / 黑名单、每宠物独立文件夹；扩展 AI 工具 / Skills / MCP、定时任务、长期记忆、用量预算与本地完全离线模型；默认关闭 | ✅ A0–A5 + 多连接 |
| 零遥测 | 默认不发送任何数据，AI 需用户显式配置 | ✅ 已实现 |

## 技术栈

- **外壳**：Tauri 2（Rust）
- **前端**：React 18 + TypeScript + Vite
- **渲染**：PixiJS v6（Live2D）/ Spine 运行时（用户自备，见 docs/07）/ three.js（3D）
- **存储**：SQLite（bundled，无需外部安装）
- **AI**：[pi](https://pi.dev) 的 `pi-ai` + `pi-agent-core`（纯 TypeScript，MIT）

技术栈选型兼顾体积、许可与离线能力，许可与分发策略见 [`docs/07-LICENSING-STRATEGY.md`](./docs/07-LICENSING-STRATEGY.md)。

## 快速开始

### 环境要求

- Windows 10 1803+ / Windows 11（需 WebView2 运行时，Win10 1803+ 默认自带）
- Node.js 20+
- Rust 1.77+（`rustup`）
- Visual Studio Build Tools（C++ 生成工具，Windows 下 Tauri 必需）

### 开发

**快速启动（Windows，发布前验证用）**：双击项目根目录的 `START-DEV.bat`。
它会先清掉上次会话残留的 Vite 进程（占用 24720 端口）与 debug 版宠物窗口
——只清理本项目的残留，不误伤其它 node/正式版进程——然后自动启动 `tauri dev`。
首次 Rust 编译稍慢，之后会快很多。该入口是纯开发脚本，不会被打进发布包。

**手动启动**：

```bash
git clone <repo-url>
cd DesktopPet
npm install
npm run fetch:cubism    # 抓取 Live2D Cubism Core 运行时（专有文件，不入库）
npm run tauri:dev
```

**调试某个窗口时不必去点托盘菜单**（仅 debug 构建生效）：

```bash
DESKTOPPET_DEV_WINDOW=library npm run tauri:dev   # library / chat / settings
```

启动后直接把对应窗口打开；名字拼错会在日志里提示可选值，不会静默失败。

> `runtimes/live2d-cubism-core/` 是 Live2D 的专有运行时（EULA 中的 Redistributable
> Code），不进仓库。缺少这个文件时整个构建都会失败 —— 包括只用 Spine 的情况，因为
> Vite 在构建期就要解析该资源。`npm run build` 的 `prebuild` 会自动补这一步，离线
> 失败时脚本会打印手动下载地址与存放路径。许可说明见
> `docs/07-LICENSING-STRATEGY.md` §2.1。

### 门禁

改完代码先跑这两条（提交前必过）：

```bash
npm run check        # tsc --noEmit + eslint --max-warnings 0 + prettier --check
npm run check:rust   # cargo fmt --check + clippy -D warnings + cargo test --lib
```

后端那条带 `--offline`：本机依赖缓存不全（`dirs v6` 只有编译产物没有 `.crate`），
不加离线开关时 cargo 会去下载并报错。要加新依赖时先确认它已在本机缓存里。

### 构建

```bash
npm run tauri:build
```

产物在 `src-tauri/target/release/bundle/`（NSIS 安装包、MSI）。

便携版（免安装 zip，含 exe、LICENSE、NOTICE 与中英 README）：

```bash
npm run package:portable
```

输出在 `src-tauri/target/release/bundle/portable/`。

### 日志

运行日志按本地日期写到数据目录的 `logs/desktoppet-YYYY-MM-DD.log`，保留 7 天（设置 → 关于可打开数据目录）。默认级别 `info`，可用环境变量 `DESKTOPPET_LOG` 调整。

## 手册与扩展开发

- **用户手册（中 / 英）**：[`docs/manual/USER-MANUAL.zh-CN.md`](./docs/manual/USER-MANUAL.zh-CN.md) · [`docs/manual/USER-MANUAL.en.md`](./docs/manual/USER-MANUAL.en.md)
- **扩展开发教程（中 / 英）**：[`docs/manual/EXTENSION-TUTORIAL.zh-CN.md`](./docs/manual/EXTENSION-TUTORIAL.zh-CN.md) · [`docs/manual/EXTENSION-TUTORIAL.en.md`](./docs/manual/EXTENSION-TUTORIAL.en.md)
- **手册索引**：[`docs/manual/README.md`](./docs/manual/README.md)
- **扩展 SDK 与开发者指南（字段参考）**：见 [`docs/13-EXTENSION-SDK.md`](./docs/13-EXTENSION-SDK.md)（`.petpack` 清单、脚本型小工具视图树、行为事件、扩展间命令、`bridge` 权限表）
- **精简用户指南**：[`docs/14-USER-GUIDE.md`](./docs/14-USER-GUIDE.md)
- **脚手架**：`npm run new:extension -- my-widget`（或 `node packages/create-pet-extension/bin.js my-widget`），生成 `widget-script` / `behavior` / `widget-declarative` 模板，在「设置 → 扩展 → 开发目录」加载即可热重载
- **类型与 Schema**：`packages/pet-extension-types/`（`ext.schema.json` 与 TypeScript 类型）
- **旧 `.petwidget` 兼容**：写法见 `docs/examples/README.md`，`python docs/examples/make-demo-petwidget.py demo.petwidget`

## 项目结构

```
DesktopPet/
├─ docs/              用户手册、扩展 SDK、许可与导入指南等公开文档
├─ src/               前端
│  ├─ core/           渲染器、皮肤、扩展沙箱、AI（adapter/catalog/bridge）、事件总线
│  ├─ windows/        pet / dockform / library / chat / settings / widget 宿主等
│  ├─ widgets/        各 widget 内容（时钟 / 系统 / 天气 / 待办 / 番茄钟 / 坞）
│  └─ store/          Zustand 状态
├─ packages/          扩展脚手架（create-pet-extension）与类型包（pet-extension-types）
├─ src-tauri/         Rust 后端
│  ├─ src/commands/   Tauri 命令
│  ├─ src/store.rs    SQLite
│  └─ src/windows.rs  窗口管理
└─ assets/            图标与运行时静态资源
```

## 文档

| 文档 | 内容 |
|---|---|
| [04-EXTENSION-SYSTEM](./docs/04-EXTENSION-SYSTEM.md) | 扩展体系：包格式、沙箱与权限模型、扩展 API |
| [07-LICENSING-STRATEGY](./docs/07-LICENSING-STRATEGY.md) | 第三方运行时许可与分发策略（Live2D 随包 / Spine 用户自备） |
| [11-WIDGET-PLATFORM](./docs/11-WIDGET-PLATFORM.md) | 桌面小工具平台：独立窗口、权限批零、数据协议与小工具契约 |
| [12-RUNTIME-IMPORT-GUIDE](./docs/12-RUNTIME-IMPORT-GUIDE.md) | 渲染引擎导入指南（用户向）：Spine 运行时如何下载与导入 |
| [13-EXTENSION-SDK](./docs/13-EXTENSION-SDK.md) | 扩展 SDK 字段级参考：清单、脚本视图树、行为事件、命令、bridge 与权限表 |
| [14-USER-GUIDE](./docs/14-USER-GUIDE.md) | 用户手册（精简版）：安装、桌宠 / 小工具 / 扩展 / AI 使用、数据备份与常见问题 |
| [manual/](./docs/manual/README.md) | **用户手册与扩展开发教程（中英双语）**：设置全流程与二次开发实战 |

## 贡献

欢迎参与。开始前请读 [CONTRIBUTING.md](./CONTRIBUTING.md)。

**关于素材**：应用自带一只原创 MIT 默认宠物「小星团」（由代码绘制，见 `src-tauri/resources/builtin-pet/` 与生成脚本 `src-tauri/tools/gen_builtin_pet.py`），首次启动即可见到，可在「设置 → 皮肤」随时替换；本仓库**不包含**任何第三方角色素材。贡献皮肤时必须在 PR 中声明素材来源与许可（参考 [CONTRIBUTING.md](./CONTRIBUTING.md) 的素材许可一节）。

## 隐私

- **零遥测**：不收集任何使用数据，不上报崩溃信息（除非用户主动开启）。
- **AI 功能需显式配置**：API Key 用 Windows DPAPI 加密存于本机数据目录（`secrets/`），不落盘明文、不进日志、明文不下发前端；对话内容本地存储。
- **本地模型可用**：接入 Ollama 等本地端点后可完全离线运行。
- **扩展沙箱**：第三方扩展代码在受限环境中运行，权限需用户逐项确认。

## 许可

项目本体采用 [MIT](./LICENSE) 许可。

第三方依赖各自保留原许可，详见 [NOTICE](./NOTICE)。其中 Live2D Cubism Web SDK 与 Spine Runtime 有各自的商用条款，使用前请核对。

## 路线

| 版本 | 目标 |
|---|---|
| v0.5 | 换肤 + 交互 + 气泡台词 |
| v0.9 | 五种渲染类型 + 通道 + 桌面小工具 + 扩展体系 |
| **v1.0** | **可安装的开源版本**（M0–M7 + E0–E4a + A0–A3） |
| v1.1 | 扩展贡献工具 + Skills + MCP（A4） |
| v1.2 | 定时任务 + 长期记忆与记忆审查（A5）+ 养成系统 |

## 致谢

- [Tauri](https://tauri.app) — 应用外壳
- [pi](https://pi.dev) — 轻量 Agent 内核
- [PixiJS](https://pixijs.com) / [three.js](https://threejs.org) — 渲染
