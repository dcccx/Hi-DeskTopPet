# Hi-DesktopPet Manuals · 手册与教程

Bilingual, task-oriented guides for end users and extension developers.
面向终端用户与扩展开发者的双语实用指南。

| Document | 中文 | English | 内容 |
|---|---|---|---|
| **User Manual** / 用户手册 | [USER-MANUAL.zh-CN.md](./USER-MANUAL.zh-CN.md) | [USER-MANUAL.en.md](./USER-MANUAL.en.md) | 安装、首次设置、11 个设置页逐项说明、AI（模型 / 人格 / Agent / 技能 / 上下文 / 定时任务 / 记忆 / 预算 / 离线）、扩展安装、数据备份、隐私、FAQ |
| **Extension Tutorial** / 扩展开发教程 | [EXTENSION-TUTORIAL.zh-CN.md](./EXTENSION-TUTORIAL.zh-CN.md) | [EXTENSION-TUTORIAL.en.md](./EXTENSION-TUTORIAL.en.md) | 脚手架与开发目录热重载、脚本型 / 声明式小工具、交互行为、小工具能力契约、扩展间命令、AI 工具与技能、皮肤 / 通道包、调试、打包分发、权限安全、速查表 |

## Which document should I read? / 该看哪一篇？

| I want to… | 我想… | Read |
|---|---|---|
| Install the app and configure settings | 安装软件、配置设置项 | User Manual |
| Configure an AI model, Agent permissions, scheduled tasks, or offline Ollama | 配置模型、Agent 权限、定时任务或离线 Ollama | User Manual §6 |
| Install, inspect permissions, or remove `.petpack` extensions | 安装 / 查看权限 / 移除扩展 | User Manual §7 |
| Build my first extension | 写第一个扩展 | Extension Tutorial §3–§5 |
| Let the AI read or control my widget | 让 AI 读写我的小工具 | Extension Tutorial §7 |
| Contribute AI tools, skills, skins, or dock packs | 贡献 AI 工具 / 技能 / 皮肤 / 通道包 | Extension Tutorial §9–§10 |
| Build `.petpack` and share it | 打包并分享扩展 | Extension Tutorial §12 |
| Look up every field or API method | 查字段与 API 定义 | [13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md)（reference） |

## Note on UI labels / 界面语言说明

Hi-DesktopPet v1.0 ships with Simplified Chinese UI strings. The English documents give every setting as **English (中文界面标签)**
so they can be used side by side with the current UI. The language preference under Settings → General is stored but does not translate the UI yet.

Hi-DesktopPet v1.0 的界面文案为简体中文。英文手册中的设置项均写成 **中文标签（English）**，可与实际界面对照使用；
「设置 → 通用 → 界面语言」当前只保存偏好，不会切换界面文案。

## Related reference documents / 相关参考

- [13-EXTENSION-SDK.md](../13-EXTENSION-SDK.md) — Extension API 1 field & API reference
- [04-EXTENSION-SYSTEM.md](../04-EXTENSION-SYSTEM.md) — extension system design & security
- [11-WIDGET-PLATFORM.md](../11-WIDGET-PLATFORM.md) — widget platform & Widget Contract
- [12-RUNTIME-IMPORT-GUIDE.md](../12-RUNTIME-IMPORT-GUIDE.md) — Spine / Live2D runtime import guide
- [14-USER-GUIDE.md](../14-USER-GUIDE.md) — original condensed Chinese user guide
- [docs/schema/ext.schema.json](../schema/ext.schema.json) — manifest JSON Schema
