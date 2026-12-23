# Hi-DesktopPet — 第三方运行时许可与分发策略

- 版本：v0.2
- 日期：2026-12-24
- 作者：开发小助手
- 状态：已评审并落地（Cubism Core 随包分发，Spine 运行时用户自备）

---

## 0. 核心问题

项目本体是 MIT 开源，但**渲染运行时不能全部随包分发**。这必须在写代码前想清楚，否则会出现「仓库开源了但含违规依赖」的问题。

## 1. 逐个依赖核实结果

| 组件                                | 许可                   | 能否随包分发                                    | 结论     |
| ----------------------------------- | ---------------------- | ----------------------------------------------- | -------- |
| Tauri 2 / React / Vite / TypeScript | MIT / Apache-2.0       | ✅ 可以                                         | 直接依赖 |
| PixiJS v6                           | MIT                    | ✅ 可以                                         | 直接依赖 |
| three.js                            | MIT                    | ✅ 可以                                         | 直接依赖 |
| rusqlite / serde / flate2           | MIT / Apache-2.0       | ✅ 可以                                         | 直接依赖 |
| **Live2D Cubism Web SDK Core**      | Live2D Proprietary     | ⚠️ **受限**（可随包分发，不可改不可单独再分发） | 见 §2.1  |
| **Spine Runtime**                   | Spine Runtimes License | ❌ **不能随包分发**                             | 见 §2.2  |
| pi (`pi-ai` / `pi-agent-core`)      | MIT                    | ✅ 可以                                         | 直接依赖 |
| Rust `windows` / `rustls` 等        | MIT / Apache-2.0       | ✅ 可以                                         | 直接依赖 |

## 2. 两个专有运行时的处理

### 2.1 Live2D Cubism Web SDK Core

许可要点：

- 「免费」但**商用需在 Live2D 官网注册**并遵守其协议
- SDK 文件本身**不能修改**，也不能作为独立库再分发
- 官方允许集成到自有软件并分发该软件
- `live2dcubismcore.min.js` 文件头明确标注自己属于 EULA 中的 **"Redistributable Code"** ——
  即「可以随宿主应用一起分发」，这正是上面第三条的技术含义

**处理方式**：

```
方案 C（已采用）：随应用分发 + 源码仓库不含该文件
  - 文件存放在仓库根 runtimes/live2d-cubism-core/，被 .gitignore 排除
  - scripts/fetch-cubism-core.mjs 从官方 CDN 抓取，npm prebuild 自动调用
  - 构建时由 Vite 以 ?url 原样发出（不打包、不混淆、不修改 → 满足「不得修改」）
  - 随安装包分发（满足 Redistributable Code 条款），保留文件自带的版权头
  - 设置页「渲染器」页显示实测 Core 版本与许可提示，商用注册提醒常驻文档

方案 A（原计划，已放弃）：运行时不入包，用户自备
  - 放弃原因：会逼用户手动找文件，而 EULA 本就允许随包分发；
    真正的义务是「不得修改 / 不得单独再分发 / 商用注册」，随包分发不违反其中任何一条

方案 B（不采用）：CI 密钥拉取后内嵌
  - 与方案 C 等价但对 CI 提出额外要求，没有必要
```

**实际实现**（2026-12-13）：

| 项       | 值                                                                        |
| -------- | ------------------------------------------------------------------------- |
| 来源     | `https://cubism.live2d.com/sdk-web/cubismcore/live2dcubismcore.min.js`    |
| 体积     | 207 155 字节                                                              |
| md5      | `d96ca1fe247a5fd0bd5cbf5711466c42`                                        |
| 实测版本 | Cubism Core **5.1.0**（运行期读 `csmGetVersion()`）                       |
| 构建产物 | `dist/assets/live2dcubismcore.min-*.js`（原样 207.16 kB，未经过压缩改写） |
| 抓取脚本 | `npm run fetch:cubism`（幂等，`--force` 强制重下）                        |

包体影响：Live2D 运行时不进主包，而是独立 chunk + 动态 import，Spine / 静态图用户
不会为首屏付这份体积。

### 2.2 Spine Runtime

许可要点（原文核对自官方 `spine-ts/LICENSE`）：

> Integration of the Spine Runtimes into software or otherwise creating derivative works of the Spine Runtimes is permitted under the terms and conditions of **Section 2 of the Spine Editor License Agreement** ...
>
> Otherwise, it is permitted to integrate the Spine Runtimes into software ... **provided that each user of the Products must obtain their own Spine Editor license** and redistribution of the Products in any form must include this license and copyright notice.

**关键约束**：

1. 集成进软件本身是允许的
2. 但**每个用户都必须自己持有 Spine Editor 许可**（商业软件，非免费）
3. 再分发时必须包含该 LICENSE 与版权声明

**这意味着**：把 Spine Runtime 打进 MIT 开源的安装包，要求每个用户都购买 Spine Editor 许可 —— **对开源项目不成立**。开源用户群体与「需要购买 Spine Editor」的门槛冲突。

**处理方式**：

```
方案 A（推荐）：运行时由用户自行放置
  - 发行包不含 spine-core.js
  - 设置页 → 渲染器设置 → 「指定 Spine 运行时路径」
  - 用户从官网下载官方 zip（spine-ts 3.8 / 4.x），放入应用数据目录
  - 应用读取并加载，读取前校验 SHA-256 并显示来源提示
  - 未配置时 Spine 皮肤类型置灰

方案 B：作为可选组件分发
  - 提供单独的「Spine 运行时组件」下载
  - 组件包内含官方 LICENSE 与版权声明
  - 用户明示同意 Spine Editor 许可条款后才可安装
```

**结论**：采用方案 A + B 组合 —— 官方 zip 需用户自备（保证许可链条清晰），应用提供一键引导与完整性校验。

#### 2.2.1 开发期内置（2026-12-14，临时，不进发布）

开发时每台机器都手动导入一遍太碍事，所以允许**本机开发环境**内置一份官方运行时：

```
public/probe/spine-builtin/<version>/     ← npm run fetch:spine 从 npm 官方包生成
  spine-canvas.min.js  LICENSE  package.json  manifest.json
public/probe/spine-builtin/catalog.json
```

前端 `src/core/renderer/spine-builtin.ts` 读 `catalog.json`，**只在用户没导入对应主版本时**才用它
（用户导入的包永远优先：来源可审计、版本更贴素材）。

**「发布时排除」是结构性的，不靠人记**，三道独立拦截任一成立都进不了安装包：

| #   | 拦截                                                               | 位置               |
| --- | ------------------------------------------------------------------ | ------------------ |
| 1   | `import.meta.env.DEV` 为假时本模块返回空数组（生产包里这段被折叠） | `spine-builtin.ts` |
| 2   | `public/probe/` 整个目录在 `.gitignore` 里，不进仓库               | `.gitignore`       |
| 3   | `publicDir` 只在 serve 时为 `public`，**build 时为 `false`**       | `vite.config.ts`   |

第 3 条是根本保证：`dist/` 里根本没有这些文件，请求只会 404；所以任何 `tauri build` 的产物
都不可能带上运行时，即使有人忘了检查。发布前复核：

```bash
npm run build
find dist -name "spine-*" -o -name "*probe*"   # 应当无输出
```

（不要用 `grep SkeletonRenderer`：我们自己代码里的 `ctor(host, 'SkeletonRenderer')` 也会命中，
那是在拿运行时的类，不代表运行时被打进了包。）

**3.8 不内置**：官方 3.8 不在 npm 上（GitHub 分支打包，产物是 `spine-core.js` + `spine-canvas.js`
两个文件必须按序加载），脚本不处理这个形态；需要 3.x 时仍按 §2.2 方案 A 导入一次。

### 2.3 npm 上的版本问题

**spine-core 在 npm 上没有 3.x**（官方从 4.0 才开始发布）：

```
$ npm view @esotericsoftware/spine-core versions
  → 最早 4.0.1，无 3.x
```

官方论坛确认的做法是从 GitHub `spine-runtimes` 分支 3.8 获取。

**本项目的处理**：

| 素材版本  | 运行时文件                                        | 获取方式                                                                         |
| --------- | ------------------------------------------------- | -------------------------------------------------------------------------------- |
| 3.6 / 3.8 | `spine-core.js` + `spine-canvas.js`（须按序加载） | GitHub `spine-runtimes@3.8` 的 `spine-ts/build/`                                 |
| 4.0 – 4.3 | `spine-canvas.min.js`（单文件自包含）             | npm `@esotericsoftware/spine-canvas` 的 `dist/iife/`（4.0.31 / 4.3.13 均已实测） |

> **实测补充（2026-12-13）**：4.x 的 npm 主入口是多文件 ESM（含 `@esotericsoftware/spine-core` 这类裸模块名，浏览器无法直接加载），但官方构建脚本同时产出 `dist/iife/` 目录，esbuild 已把 core 内联成**单文件**。因此 4.x 与 3.8 一样用普通 `<script>` 即可加载，无需 importmap 或打包器。
>
> 4.x 与 3.8 一样用普通 `<script>` 即可加载；用户导入运行时的操作步骤见 [12-RUNTIME-IMPORT-GUIDE](./12-RUNTIME-IMPORT-GUIDE.md)。

**版本检测**：运行时必须与素材版本匹配。加载前先读素材版本：

- `.skel` 二进制：头部含版本字符串（如 `4.1.20`）
- `.json` 骨架：顶层 `skeleton.spine` 字段

检测结果与可用运行时比对，不匹配则明确报错。

## 3. 发行物构成

### 3.1 MIT 开源主包（GitHub Releases）

```
Hi-DesktopPet-1.0.0-x64-setup.exe
├─ 应用本体（MIT）
├─ 可选：内置扩展（官方自研，MIT）
├─ Live2D Cubism Core（Redistributable Code，随包分发，见 §2.1）
└─ 不含：Spine Runtime、任何第三方角色素材
```

### 3.2 用户自行获取的可选组件

| 组件                       | 获取方式           | 许可                   | 使用者义务                   |
| -------------------------- | ------------------ | ---------------------- | ---------------------------- |
| Spine Runtime 3.8 / 4.x    | Spine 官网下载 zip | Spine Runtimes License | **需持有 Spine Editor 许可** |

> Live2D Cubism Core 已按 §2.1 方案 C 随包分发，不在此列；商用仍需在 Live2D 官网注册并遵守其协议。

### 3.3 皮肤素材

仓库不含任何第三方角色素材。用户在本地安装自己的皮肤，或通过第三方渠道分享。

## 4. 对功能设计的影响

### 4.1 渲染器可用性是动态的

UI 不能假设「所有渲染类型都可用」。设置页与皮肤导入界面需要：

```
Spine 渲染器
  状态：可用 / 未配置运行时
  操作：[选择运行时路径…]
  说明：Spine Runtime 需从 https://esotericsoftware.com/spine-runtime 获取，
        并遵守 Spine Editor 许可条款。
```

### 4.2 首次运行引导

首次启动时检测各运行时可用性，形成一份「渲染器状态」清单：

```
✓ 静态 PNG        始终可用
✓ 序列帧          始终可用
✓ 视频            始终可用
✓ 3D 模型         始终可用（three.js 内置）
✓ Live2D          始终可用（Cubism Core 随包分发，见 §2.1）
⚠ Spine           需要 Spine Runtime —— [设置]
```

### 4.3 扩展体系不受影响

`.petpack` 扩展包可以声明 `renderer: "spine"`，但**扩展本身不带运行时**——
用户装了 Spine 运行时才能用这类扩展。这样扩展分发不涉及第三方许可问题。

## 5. NOTICE 文件的更新

`NOTICE` 必须区分两类依赖：

```markdown
## 随包分发（MIT / Apache-2.0）

... 列出全部 ...

## 随包分发的专有运行时

- Live2D Cubism Web SDK Core — Live2D Proprietary License
  （EULA 中的 Redistributable Code：不修改、不作为独立库单独再分发，商用需注册）

## 不随包分发（用户自行获取）

- Spine Runtime — Spine Runtimes License Agreement
  每个用户须自行持有 Spine Editor 许可
```

## 6. 对「开源主线」决策的影响 —— 复盘

用户定的是「GitHub 开源」主线。这个决策**与运行时许可冲突**，处理方式：

| 冲突点                             | 处理                                                     |
| ---------------------------------- | -------------------------------------------------------- |
| Spine Runtime 要求每个用户购买许可 | 运行时不由项目分发，用户自备                             |
| Cubism SDK 有再分发限制            | 按 Redistributable Code 条款随包分发：不修改、不单独再分发（§2.1） |
| 项目本体 MIT                       | 保持。专有运行时是**可选的外部依赖**，不影响本体的开源性 |

**结论**：项目本体保持 MIT 开源不变；**Spine 运行时作为「用户自备的可选组件」**处理，
Cubism Core 按官方 Redistributable Code 条款随包分发。这既守住了许可合规，也不牺牲开源目标。

## 7. 待确认

| #   | 问题                                         | 建议                                      |
| --- | -------------------------------------------- | ----------------------------------------- |
| L1  | Spine Runtime 的引导是否做成一键下载官方 zip | 做。但必须从官网域名下载，不做镜像        |
| L2  | 是否提供「从官方 zip 校验并安装」的流程      | 做，附 SHA-256 提示                       |
| L3  | Live2D SDK 的引导同上                        | 已随方案 C 解决：构建时自动抓取并随包分发，无需用户引导 |
| L4  | 没有 Spine 运行时时，导入 Spine 皮肤的行为   | 允许导入，标记为「运行时未就绪」而非报错  |
| L5  | 是否在 CI 中提供「不含专有依赖」的构建检查   | 做：CI 检查发行包内不含 cubism/spine 文件 |
