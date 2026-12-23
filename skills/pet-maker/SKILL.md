---
name: pet-maker
description: 通过问答为 Hi-DesktopPet（桌面宠物）制作一只新宠物 Mod：采集外形、动作与人格描述，生成透明序列帧/视频/静态图皮肤与 persona.yaml，构建、校验并安装到桌宠的 pet_skin/ 与 personas/。当用户提到“做一只宠物 / 生成宠物 / 捏桌宠 / 宠物 mod / 宠物模板 / 给桌面宠物换形象、加动作、写人格 / 导入皮肤到桌面宠物”时使用。
---

# pet-maker — 桌面宠物 Mod 制作（问答 → 生成 → 导入）

把用户的一句话想法，通过问答补全成一只完整宠物 Mod：**外形 + 动作 + 人格**，产出可导入的皮肤目录、`persona.yaml` 与（可选）`.petpack` 分享包，并安装到 Hi-DesktopPet。

## 技能目录与工作目录

本技能目录（下文记为 `$SKILL`，即本文件所在目录；导入到其它项目后自动随位置变化）：

```
$SKILL/
├─ SKILL.md                    # 本文件：Agent 技能定义与工作流
├─ petmaker.py                 # 统一调用入口（所有子命令透传 scripts/ 下脚本）
├─ requirements.txt            # 运行依赖
├─ config.example.json         # 可选配置样例（复制为 config.json 生效）
├─ README.md / IMPORT.md       # 维护说明 / 导入到其他 AI agent 的指南
├─ assets/pet-template/        # 宠物制作模板（pet-mod.json / persona.yaml / LICENSE / README）
├─ references/
│  ├─ questionnaire.md         # 问答轮次、字段映射、示例
│  ├─ asset-pipeline.md        # 外形/动作素材生成、抠像、提示词模板
│  ├─ persona-guide.md         # 人格字段、限长、写作规范
│  └─ import-guide.md          # 宿主目录、安装/卸载、排错
├─ scripts/                    # 可复用模块（可由统一入口或直接调用）
│  ├─ pet_common.py            # 共享常量、配置加载、人格归一化与 YAML 生成
│  ├─ init_pet.py              # 模板初始化
│  ├─ frames_tool.py           # 抠像 / 切网格图 / 统一画布
│  ├─ build_pet.py             # 生成 persona.yaml + skin/ (+ .petpack)
│  ├─ validate_pet.py          # 按宿主口径校验
│  └─ install_pet.py           # 安装到 pet_skin/ 与 personas/
└─ tests/test_petmaker.py      # 回归测试（unittest）
```

宠物 Mod 工作目录默认放在工作区 `PetMods/<slug>/`（相对当前工作区，例：`PetMods/bubble-cat/`）。
脚本用 `python` 运行，依赖 Pillow + numpy（可选 PyYAML、ffmpeg），详见 `requirements.txt` 与 `README.md`；首次使用可跑 `python "$SKILL/petmaker.py" doctor` 自检环境。

**统一入口**：所有操作都通过 `python "$SKILL/petmaker.py" <命令> [参数]` 完成，参数原样透传给 `scripts/` 下对应脚本，生成效果与直接运行脚本完全一致：

| 命令 | 作用 | 对应脚本 |
| --- | --- | --- |
| `init` | 初始化 Mod 目录 | `init_pet.py` |
| `key` / `slice` / `normalize` | 抠像 / 切网格 / 统一画布 | `frames_tool.py` |
| `build` | 构建 `skin/` 与 `persona.yaml`（`--petpack` 出分享包） | `build_pet.py` |
| `validate` | 按宿主口径校验 | `validate_pet.py` |
| `install` / `detect` | 安装到桌宠 / 检测宿主位置 | `install_pet.py` |
| `doctor` / `selftest` | 环境与依赖自检 / 端到端冒烟自测 | `petmaker.py` |

## 红线

- **不启停 Hi-DesktopPet 进程、不修改它的 `data.db`**：安装脚本只复制文件，最后由用户在设置页点几下切换（脚本会打印步骤）。
- **不直接覆盖旧文件**：`install_pet.py` 会把同名旧皮肤目录/旧人格文件移到隐藏备份（`.backup-*` / `*.bak-*`）并打印路径。
- **素材版权**：只用用户提供或有权使用的素材；图像生成时不要要求模仿特定在世艺术家或复刻受版权保护的角色；默认许可 `CC-BY-NC-SA-4.0`，提醒用户勿分发无权素材。
- 全程用简体中文与用户沟通；确认设定后再开始生成素材，避免白做。

## 工作流程

### 第 1 步：问答采集设定

先读 `references/questionnaire.md`，按轮次发问。原则：

1. 每轮 **3–5 个问题**，给示例/默认值；用户答「你定」就自主设计并在摘要里注明。
2. 至少问清四件事：**名字与一句话点子、外形、动作、人格说话风格**；导入位置与许可可用默认值。
3. **快速模式**：用户只给一句想法（如「做一只爱吐槽的像素猫」）→ 先回一句方案「名字 + 形态 + 动作个数 + 性格」→ 用户确认后直接起草完整 `pet-mod.json`，不再逐项追问。
4. **详细模式**：按 ①外形 → ②动作 → ③人格 → ④导入/许可 的顺序问。
5. 用户提供现成素材（PNG 序列 / 网格图 / WebM 视频 / 单张立绘）时记录路径与形态，直接采用，不强行生成。

采集完成后，用 5–8 行摘要向用户确认（名字、外形、动作清单、性格、形态），确认后进入下一步。

### 第 2 步：初始化 Mod 目录

```bash
python "$SKILL/petmaker.py" init "PetMods/<slug>" --name "<宠物名>" --id "com.petforge.<slug>" --renderer frames
```

然后用 Edit 把问答结果写进 `PetMods/<slug>/pet-mod.json`（字段说明见模板与 `references/questionnaire.md`）。`init` 已按动作建好 `assets/<dir>/` 子目录。

- `renderer` 选择：用户给多帧图 → `frames`；用户给视频 → `video`；只有单张图或想最快 → `static`；否则默认 `frames`（推荐，透明效果最可控）。
- 动作最少保留「待机 + 点击回应」；模板里的 6 个动作可按需删减。

### 第 3 步：制作外形与动作素材

详细方法、提示词模板与质检清单见 `references/asset-pipeline.md`。要点：

- **frames**：每个动作 2–24 张**等尺寸透明 PNG**（推荐 640×360 画布，底部居中，6–10 fps；待机 4–8 帧、其他 2–4 帧），放进 `assets/<dir>/`。
- **video**：每个动作一个 `.webm`（带透明需 VP9 `yuva420p`）/ `.mp4` / `.mov`，放进 `assets/`，文件名用动作 label（如 `待机.webm`）；构建时会复制为 `skin/<label>.<ext>`。
- **static**：`assets/pet.png` 单张透明 PNG，无动作。

如果环境有图像生成能力（如 ImageGen 工具），按参考里的提示词模板生成：先出待机首帧确认形象，再以它为参考图生成其余帧；统一使用**纯色背景 `#00FF00`**，然后抠像：

```bash
python "$SKILL/petmaker.py" key "PetMods/<slug>/raw/<dir>" "PetMods/<slug>/assets/<dir>" --key auto --tol 42 --size 640x360 --anchor bottom
# 一张网格图切成帧（顺带抠像）：
python "$SKILL/petmaker.py" slice sheet.png "PetMods/<slug>/assets/<dir>" --cols 4 --rows 2 --key "#00FF00" --size 640x360
```

生成后用 ViewImage 检查：四角透明、无绿色残边、角色完整不裁切、各帧形象一致。不合格就重生成该帧，不要带病进入构建。若没有可用的图像生成能力，明确告诉用户，请其把素材放进 `assets/`（或改用 `static` 先跑通流程）。

### 第 4 步：构建

```bash
python "$SKILL/petmaker.py" build "PetMods/<slug>"
# 需要可分享的 .petpack（皮肤 + 人格，可在 设置→扩展 安装）时加 --petpack
python "$SKILL/petmaker.py" build "PetMods/<slug>" --petpack
```

产物：`skin/`（`frames.json` + 动作帧目录 / 视频 / 单图）、`persona.yaml`、可选 `dist/<名>.petpack`。

### 第 5 步：校验

```bash
python "$SKILL/petmaker.py" validate "PetMods/<slug>"
```

逐条修掉 `[ERROR]`；`[WARN]` 尽量处理（如帧没透明通道、cues 关键词匹配不到动作 label、persona 字段超长会被宿主截断）。

### 第 6 步：安装到桌面宠物

```bash
python "$SKILL/petmaker.py" detect                    # 可选：只看检测到的安装位置
python "$SKILL/petmaker.py" install "PetMods/<slug>"  # 自动识别便携版（--root / HIPET_HOME / 配置）
# 手动指定便携版目录：加 --root "<便携版目录>"；只看计划：加 --dry-run
```

脚本行为：便携版把 `skin/` 复制到 `<root>/pet_skin/<skinName>/`、`persona.yaml` 复制到 `<root>/data/appdata/personas/<personaId>.yaml`；非便携版写 `%APPDATA%/com.desktoppet.app/personas/` 并提示在设置页导入 `skin/` 目录。它**不改数据库、不重启应用**。

安装后把脚本打印的下一步转述给用户（必须包含）：

1. 打开 Hi-DesktopPet → **设置 → 皮肤** → 刷新/找到「<宠物名>」→ **设为当前**。
2. **设置 → AI → 人格与聊天** → 人格下拉选择「<人格显示名>」（对话框关闭重开可刷新列表）。
3. 若应用未启动，先启动再操作；非便携版按脚本提示用「导入皮肤」选择 `PetMods/<slug>/skin`。

### 第 7 步：汇报与迭代

向用户汇报：宠物名与 id、形态与动作清单（帧数/fps 或视频文件）、人格要点、产物路径（`pet-mod.json` / `skin/` / `persona.yaml` / `.petpack`）、安装位置与备份路径、上述切换步骤。

后续修改：
- 改人格/台词 → 改 `pet-mod.json` 的 `personality` → `build` → `validate` → `install`（旧版本自动备份）。
- 改外形/动作 → 替换 `assets/` → 同样重跑三步；更新已有同名皮肤后若设置页动作列表未刷新，移除旧皮肤后重新导入或重启应用。
- 排错读 `references/import-guide.md`；维护与测试读 `README.md`；导入到其它 AI agent 读 `IMPORT.md`。
