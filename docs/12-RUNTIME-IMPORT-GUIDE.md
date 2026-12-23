# 渲染引擎导入指南（面向用户）

> **这份文档给谁看**：安装/使用 Hi-DesktopPet，想加载 Live2D 或 Spine 皮肤的用户。
> **什么时候需要读**：加载 Live2D 皮肤时**不需要读**（开箱即用）；加载 Spine 皮肤遇到「缺运行时」提示时，按本文第 3 节操作即可，全程约 5 分钟。
>
> 背景与许可依据：[07-LICENSING-STRATEGY](./07-LICENSING-STRATEGY.md)。

---

## 1. 30 秒看懂：哪些引擎要自己装

| 渲染类型 | 是否需要你动手 | 原因 |
| --- | --- | --- |
| 静态图片 / 序列帧 / 视频 / 3D 模型 | ❌ 不需要 | 引擎随应用内置（MIT 开源） |
| **Live2D** | ❌ 不需要 | Cubism Core 属于 EULA 允许的 Redistributable Code，**已随安装包分发** |
| **Spine** | ✅ **需要自己导入一次** | Spine Runtime 的许可要求每个用户自备运行时，应用不能代为分发 |

所以只有 **Spine** 存在「导入引擎」这一步。Live2D 用户唯一要知道的是：

> ⚠️ Live2D 用于商业用途时，按 Live2D 官方条款需要在官网完成注册（个人与年营收低于 1000 万日元的小规模主体免费）。个人自用无需任何操作。

---

## 2. 为什么 Spine 运行时要用户自备

Spine Runtime 的官方许可（Spine Runtimes License）规定：把运行时集成进软件分发给他人时，**每个用户都必须自己持有 Spine Editor 许可**。Hi-DesktopPet 是 MIT 开源应用，不能替你承担这条义务，所以采用「应用不含运行时 + 你自行导入官方文件」的模式。

这带来两个对你有利的结果：

- 许可链条清晰：你从 Esoteric Software 官方渠道拿文件，应用只负责加载；
- 版本由你掌控：Spine 各版本素材差异大，自己导入可以精确匹配你手头素材的版本。

---

## 3. Spine 运行时导入（逐步操作）

### 3.1 第一步：确认你的素材需要哪个版本

不用猜。**直接把皮肤导入应用**，如果缺运行时，提示会写明版本，例如：

> 这份素材是 Spine 4.3.13，需要 4.3.x 运行时，请到「设置 → 渲染器」导入。

版本兼容规则：**主版本.次版本一致即可**（如素材 4.0.47 用 4.0.x 运行时；patch 号不必相同）。3.8 素材必须用 3.8 运行时，4.3 运行时**不能**加载 3.8 素材。

### 3.2 第二步：下载官方运行时

| 你的素材版本 | 去哪下载 | 拿到什么 |
| --- | --- | --- |
| **Spine 4.0 – 4.3** | npm 包 [`@esotericsoftware/spine-canvas`](https://www.npmjs.com/package/@esotericsoftware/spine-canvas)，在 npm 页面「Versions」选对应次版本下载 tarball 并解压 | 包根目录（应用会自动找到其中的 `dist/iife/spine-canvas.min.js`） |
| **Spine 3.6 / 3.8** | GitHub 仓库 [EsotericSoftware/spine-runtimes](https://github.com/EsotericSoftware/spine-runtimes)，切换到 `3.8` 分支下载 zip | 解压后的 `spine-ts/build/` 目录（内含 `spine-core.js` + `spine-canvas.js`） |

两个注意点：

- 下载时**版本次要号尽量对齐素材**（素材 4.0.x 就选 4.0.x 的包）；
- 如果你有 Spine Editor，也可以用编辑器自带的运行时文件，效果相同。

### 3.3 第三步：在应用中导入

1. 打开 **「设置…」→「皮肤」**，展开页面底部的 **「诊断信息 · Spine 运行时」**（说明文字默认收起，点 **「导入指南」** 可随时查看）；
2. 点击 **「导入运行时」**，选择第 3.2 步准备的**目录**（不是单个文件）；
3. 应用自动识别文件、生成版本清单（manifest）并显示识别结果，确认即可。

**应用支持四种目录形态**（选其中任意一种都能识别）：

| 目录形态 | 例子 |
| --- | --- |
| 扁平目录 | 直接装着 `spine-canvas.min.js` 的文件夹 |
| npm 包根目录 | `@esotericsoftware/spine-canvas/` 解压后的根目录 |
| GitHub 3.8 分支 | `spine-runtimes-3.8/spine-ts/build/` |
| Spine Editor「导出 → Web」目录 | ⚠️ 能识别但**会拒绝**，见下 |

**唯一会被拒绝的形态**：Spine Editor「导出 → Web」产出的 `spine-player.js` 是 WebGL 播放器，与桌面宠物使用的 Canvas 2D 渲染路径不兼容。此时提示会明确告诉你改用 npm 包里的 `spine-canvas.min.js`；素材本身（`.json/.skel/.atlas/.png`）不受影响，正常导入皮肤即可。

### 3.4 第四步：验证

回到「设置 → 渲染器」，应看到对应版本显示**已加载**及版本号。然后重新加载刚才的皮肤，角色正常出现且动画在动即成功。

### 3.5 常见问题

| 现象 | 原因与处理 |
| --- | --- |
| 提示「素材是 Spine 4.3.13，需要 4.3.x」 | 导入的运行时主次版本与素材不符，按 3.2 重新下载对应版本 |
| 提示「spine-player.js 不能使用」 | 拿的是 Editor「导出 → Web」包，改用 npm 包（见 3.3） |
| 皮肤加载成功但画面全空 | 极少数素材曲线写法异常触发保护，应用会自动退回静态姿态显示；确认素材来自可靠导出，或用 Spine Editor 重新导出 |
| 想同时用 3.8 和 4.x 素材 | 没问题。两个版本可以共存，应用按每个皮肤的版本自动切换，无需手动卸载 |
| 找不到「渲染器」设置项 | 确认应用版本 ≥ v1.0；旧版本请先升级 |

---

## 4. 许可义务速查（务必读这一节）

| 组件 | 你的义务 |
| --- | --- |
| 应用本体（MIT） | 无，保留 LICENSE 即可 |
| Live2D Cubism Core（随包分发） | 个人自用无义务；**商业用途**需按 Live2D 条款在官网注册（个人/年营收 < 1000 万日元免费） |
| Spine Runtime（你自行导入） | 按 Spine Runtimes License，使用运行时通常**需要你持有 Spine Editor 许可**；导入的运行时包内自带 LICENSE 文件，应用会原样保留，请勿删除 |

本应用不收集任何数据，也不校验你是否持有上述许可——义务完全按各官方条款由你自行遵守。

---

## 5. 相关文档

- 内部许可与分发策略全量分析：[07-LICENSING-STRATEGY](./07-LICENSING-STRATEGY.md)
- 皮肤制作与导入：见主 [README](../README.md)
