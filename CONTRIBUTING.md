# 贡献指南

感谢你考虑参与 Hi-DesktopPet。这个文档说明如何参与，以及我们会怎么审查。

## 目录

- [开发环境](#开发环境)
- [分支与提交](#分支与提交)
- [代码规范](#代码规范)
- [素材许可（重要）](#素材许可重要)
- [扩展开发](#扩展开发)
- [Pull Request 检查清单](#pull-request-检查清单)
- [安全问题](#安全问题)

## 开发环境

### 依赖

| 工具 | 版本 | 说明 |
|---|---|---|
| Node.js | 20+ | 前端构建 |
| Rust | 1.77+ | `rustup` 安装 |
| Visual Studio Build Tools | 2022 | Windows 下 Tauri 必需，需勾选「使用 C++ 的桌面开发」 |
| WebView2 | 运行时 | Win10 1803+ 自带 |

### 起步

```bash
git clone <repo-url>
cd DesktopPet
npm install
npm run fetch:cubism    # 抓取 Live2D Cubism Core 运行时（专有文件，不入库；构建必需）
npm run tauri:dev
```

首次运行会编译 Rust 依赖，耗时较长属正常。

### 常用命令

```bash
npm run dev          # 仅前端（Vite dev server，浏览器打开 http://localhost:24720）
npm run tauri:dev    # 完整应用
npm run typecheck    # TypeScript 类型检查
npm run lint         # ESLint
npm run build        # 前端生产构建
npm run tauri:build  # 完整安装包
```

Rust 侧检查（推荐直接用 `npm run check:rust`，等价于下面三条）：

```bash
cd src-tauri
cargo fmt --check                          # 格式
cargo clippy --all-targets --offline -- -D warnings   # lint（警告视为错误）
cargo test --lib --offline                 # 测试
```

> 本机依赖缓存不全时 cargo 会尝试联网下载并报错，因此 clippy / test 带 `--offline`；
> 要加新依赖时先确认它已在本机缓存里。

## 分支与提交

- 主分支：`main`（始终可构建）
- 开发分支：`feat/<简述>`、`fix/<简述>`、`docs/<简述>`，可从 `main` 直接切出

提交信息用中文或英文均可，格式：

```
<type>(<scope>): <简述>

<正文：为什么改、怎么改、有什么影响>

type: feat | fix | docs | style | refactor | perf | test | build | ci | chore
scope: 变更的模块，如 renderer / store / windows / extensions / ai
```

示例：

```
feat(renderer): 支持 Spine 3.8 与 4.x 双运行时分支

素材版本检测放在运行时加载前，避免解析失败后才知道版本不匹配。
```

## 代码规范

### TypeScript

- `strict` 模式，不留 `any`（确实需要时用 `unknown` + 类型收窄）
- 组件用函数式 + hooks
- 不引入重量级 UI 框架 —— Tauri + 少量自定义 CSS 是刻意的选择
- 导入用 `@/` 别名

### Rust

- `clippy` 警告视为错误
- 错误信息用中文，面向终端用户可读
- 权限相关代码集中在 `src-tauri/src/permissions.rs`（E1 阶段建立），不要散落在业务模块

### 通用

- 注释解释**为什么**，不解释**做了什么**
- 公开函数写文档注释；复杂算法写清楚理由与取舍

## 素材许可（重要）

**本仓库不存放第三方角色素材。** 这是硬性规则，原因见 [`docs/07-LICENSING-STRATEGY.md`](./docs/07-LICENSING-STRATEGY.md) 与下文说明。

如果你要贡献一个皮肤或扩展包，必须在 PR 描述中声明：

```
### 素材来源与许可

- 角色模型：[来源链接]
- 作者 / 版权方：[名字]
- 许可：[CC-BY-4.0 / CC-BY-NC-SA-4.0 / MIT / 自有版权 ...]
- 是否允许商用：[是 / 否]
- 是否允许再分发：[是 / 否]
- 是否有署名要求：[是 / 否，如何署名]
```

### 我们会拒绝的素材

| 情况 | 原因 |
|---|---|
| 商业游戏角色（NIKKE、明日方舟等） | 无再分发授权，侵权 |
| 素材来源不明或「网上找的」 | 无法核实许可 |
| 非商业许可（NC）但用于收费分发场景 | 与许可冲突 |
| 允许再分发但要求额外条款 | 条款需逐条评估 |

### 关于 NC（非商业）素材

开源免费分发通常不构成「商业使用」，但一旦未来做收费版本，NC 素材必须移出。**贡献 NC 素材时请明确标注**，我们会记录在素材台账里。

## 扩展开发

扩展规范见 [`docs/04-EXTENSION-SYSTEM.md`](./docs/04-EXTENSION-SYSTEM.md)。

要点：

- 扩展包格式 `.petpack`（ZIP + `ext.json`）
- **声明式优先**：能用 JSON 表达的不要写代码
- 命令式扩展的代码运行在沙箱 Worker 中，**无权访问** `window`、`document`、`fetch`
- 权限必须在 `ext.json` 中声明，未声明即禁止
- `shell:exec` 权限属于高危，用户每次调用都会看到确认弹窗

贡献扩展示例时，请一并提供：

- `ext.json`（最小可运行版本）
- `README.md`（说明用途、权限申请理由）
- 截图或 GIF

## Pull Request 检查清单

提交前请确认：

- [ ] `npm run typecheck` 通过
- [ ] `npm run lint` 通过
- [ ] `cargo clippy -- -D warnings` 通过
- [ ] `npm run build` 成功
- [ ] 手动验证过改动涉及的功能
- [ ] 新增依赖已更新 `NOTICE` 与 `package.json` / `Cargo.toml`
- [ ] **如涉及素材**，已在 PR 描述中声明来源与许可
- [ ] 涉及 Rust 侧时，在 Windows 100% / 125% / 150% 缩放下检查过透明窗口表现
- [ ] 涉及 UI 时，在浅色与深色主题下都看过

## 安全问题

**不要用公开 Issue 报告安全漏洞。** 请通过私下渠道联系维护者（GitHub Security Advisory 或仓库设置里的私下报告功能）。

我们会对安全问题给出 90 天内的修复承诺。

以下改动会被特别严格审查：

- `src-tauri/src/permissions.rs` 的权限裁决逻辑
- 扩展沙箱的边界处理
- 网络请求的白名单检查
- 凭据读取与存储逻辑

## 行为准则

- 尊重其他贡献者
- 讨论技术，不针对人
- 接受建设性的批评；给出批评时说明理由

## 许可

你贡献的内容将按项目的 [MIT 许可](./LICENSE) 发布。若贡献内容涉及第三方素材，则需同时符合该素材的许可条款。
