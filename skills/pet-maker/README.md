# pet-maker — 桌宠 Mod 制作技能包

面向 [Hi-DesktopPet](../../README.md) 的「问答 → 生成 → 导入」宠物制作技能，遵循通用 Agent Skill 目录规范（`SKILL.md` + `scripts/` + `assets/` + `references/`），可直接被支持该规范的 AI Agent 加载，也可作为独立 Python 工具链使用。

- **技能定义**：[SKILL.md](./SKILL.md)（frontmatter + 7 步工作流与红线）
- **导入到其他 AI Agent**：[IMPORT.md](./IMPORT.md)
- **素材管线 / 人格写作 / 问答 / 导入排错**：[references/](./references/)

## 目录与模块归类

```
pet-maker/
├─ SKILL.md                    Agent 技能定义（入口，含触发词）
├─ petmaker.py                 ★ 统一调用入口（透传 scripts/，参数与产物等价）
├─ requirements.txt            运行依赖声明
├─ config.example.json         可选配置样例（复制为 config.json 生效）
├─ README.md / IMPORT.md       维护说明 / 跨 Agent 导入指南
├─ scripts/                    可复用模块（按职责分层）
│  ├─ pet_common.py            核心层：常量、配置加载、人格归一化/YAML、路径清洗、ffmpeg 封装
│  ├─ frames_tool.py           素材层：抠像 key / 切网格 slice / 统一画布 normalize
│  ├─ init_pet.py              流程层：用模板初始化 Mod 目录
│  ├─ build_pet.py             流程层：生成 skin/ + persona.yaml（+ .petpack）
│  ├─ validate_pet.py          流程层：按宿主口径校验（ERROR/WARN）
│  └─ install_pet.py           集成层：检测宿主、备份旧文件、安装皮肤与人格
├─ assets/pet-template/        宠物 Mod 模板（唯一事实来源 pet-mod.json）
└─ tests/test_petmaker.py      回归测试（unittest）
```

分层原则：`pet_common.py` 只放共享常量与纯函数；`frames_tool.py` 只处理素材；`init/build/validate/install` 各自对应工作流一步，均可单独运行；`petmaker.py` 只做命令分发，不含业务逻辑，因此**统一入口与直接调用脚本的生成结果逐字节一致**。

## 依赖与配置

**运行依赖**（Python 3.10+，`python -m pip install -r requirements.txt`）：

| 依赖 | 用途 | 必需 |
| --- | --- | --- |
| Pillow | 帧图处理、尺寸/透明通道检查 | 是 |
| numpy | 泛洪抠像与去溢色 | 是 |
| PyYAML | `persona.yaml` 语法校验（缺失时跳过该项，不阻断） | 否 |
| ffmpeg / ffprobe | `video` 形态的 VP9 alpha 解码实测与转码 | 否 |

**环境自检**：`python petmaker.py doctor` 检查 Python 版本、依赖、模板完整性与宿主检测；`python petmaker.py selftest` 在临时目录跑一遍完整流程，不改动真实宿主。

**可选配置**（优先级从高到低）：

1. 命令行参数：`--root <便携版目录>` 等；
2. 环境变量：`HIPET_HOME`（便携版根目录）、`PETMAKER_CONFIG`（配置文件路径）；
3. 配置文件：`$SKILL/config.json`（从 `config.example.json` 复制修改）；
4. 内置默认值：`~/Hi-DesktopPet` → `%APPDATA%/com.desktoppet.app`。

无配置时行为与历史版本完全一致。`config.json` / `config.example.json` 之外的本机路径不写入代码库，迁移/导入时无需手工改路径。

## 统一调用入口

```bash
python petmaker.py <命令> [参数 ...]
```

| 命令 | 作用 | 常用示例 |
| --- | --- | --- |
| `init` | 初始化 Mod 目录 | `init PetMods/my-pet --name "泡泡猫" --renderer frames` |
| `key` | 纯色背景抠像 | `key raw/idle assets/idle --key auto --size 640x360` |
| `slice` | 切网格图 | `slice sheet.png assets/click --cols 4 --rows 2 --key "#00FF00"` |
| `normalize` | 统一画布 | `normalize raw/click --out assets/click --size 640x360` |
| `build` | 构建产物 | `build PetMods/my-pet --petpack` |
| `validate` | 校验 | `validate PetMods/my-pet` |
| `install` | 安装到桌宠 | `install PetMods/my-pet --dry-run` |
| `detect` | 检测宿主 | `detect` |
| `doctor` / `selftest` | 自检 | `doctor` |

任一命令追加 `--help` 可查看对应脚本的完整参数，例如 `python petmaker.py build --help`。也保留直接调用 `python scripts/<脚本>.py ...` 的向后兼容方式。

## 验证要求

改动本技能后，须通过以下验证再提交：

```bash
python petmaker.py doctor                                        # 依赖与宿主自检
python petmaker.py selftest                                      # 端到端冒烟
python -m unittest discover -s skills/pet-maker/tests -v         # 9 项回归测试
```

回归测试覆盖：默认配置与环境变量覆盖、无本机硬编码扫描、模板完整性、`frames` / `video` / `static` 三种形态端到端构建与校验、`--petpack` 结构、`install --dry-run` 不写宿主、`doctor`/`selftest`。生成效果以迁移前基线为准逐文件比对（21 个产物中 19 个逐字节一致，仅模板作者占位符由个人署名改为「你的名字」）。

## 维护约定

- **唯一事实来源**是 `pet-mod.json`；`persona.yaml` / `skin/` / `dist/` 均由 `build` 生成，不手改。
- 修改口径需与宿主 Rust 实现保持一致：`src-tauri/src/persona.rs`（人格限长/id 规则）、`src-tauri/src/skins.rs`（帧分组/视频扩展名）、`src-tauri/src/skin_import.rs`（目录名清洗）、`docs/schema/ext.schema.json`（扩展元数据）。
- 新增/调整脚本时：业务逻辑放 `scripts/`，统一入口 `petmaker.py` 只加映射；同步更新 `SKILL.md`、本 README 与 `tests/test_petmaker.py`。
- 严禁写入本机绝对路径、用户名或个人署名；用 `config.json` / `--root` / 环境变量承载环境差异（回归测试会拦截）。
- 与宿主交互的红线不变：不改 `data.db`、不启停应用进程，切换由用户在设置页完成。

---

开发小助手 · 遵循项目 [LICENSE](../../LICENSE)（MIT）；模板默认素材许可见 `assets/pet-template/LICENSE`（CC BY-NC-SA 4.0）。
