# 把 pet-maker 导入到自己的 AI Agent

`pet-maker` 遵循通用的 **Agent Skill** 目录规范：一个含 `SKILL.md`（YAML frontmatter 声明 `name` / `description` + 正文工作流）的目录，配套 `scripts/`（可执行模块）、`assets/`（模板）、`references/`（按需加载的参考资料）。只要目标 AI Agent 支持「读取技能目录中的 `SKILL.md` 并按需执行脚本」这一模式，即可导入。

下面给出通用步骤与常见 Agent 的具体落位。

## 1. 通用导入步骤（适用于任何支持 Skill 的 Agent）

1. **复制整个目录**：把本目录 `skills/pet-maker/` 完整复制到目标 Agent 的技能搜索路径下（保持目录名 `pet-maker` 不变，且 `SKILL.md` 位于目录根）。
   - 复制时**不需要修改任何文件内部路径**：`pet_common.py` 用 `Path(__file__).resolve().parent.parent` 自动定位技能根目录，`petmaker.py` 也以自身位置解析 `scripts/`。
2. **安装依赖**：在目标环境执行
   ```bash
   python -m pip install -r <skill>/requirements.txt
   ```
   并确认 `python <skill>/petmaker.py doctor` 输出「核心依赖齐全」。
3. **（可选）配置宿主**：若桌宠不是装在 `~/Hi-DesktopPet`，复制 `<skill>/config.example.json` 为 `<skill>/config.json`，在 `host.portableRoots` 填入便携版目录；或设置环境变量 `HIPET_HOME`。也可在调用 `install` 时直接加 `--root <目录>`。
4. **验证**：`python <skill>/petmaker.py selftest` 与 `python -m unittest discover -s <skill>/tests -v` 全过即完成导入。
5. **触发**：在对话中说出触发词（「做一只宠物 / 生成宠物 / 捏桌宠 / 宠物 mod / 导入皮肤到桌面宠物」等），Agent 读取 `SKILL.md` 后按工作流执行。

> 目录可整体拷贝、软链接或作为 git 子模块引用；`SKILL.md` 的 `description` 决定 Agent 何时激活本技能，可按目标 Agent 的规范微调触发词，其余文件无需改动。

## 2. 常见 Agent 的落位

| Agent | 技能目录（项目级 / 用户级） | 说明 |
| --- | --- | --- |
| **WorkBuddy** | `<工作区>/.workbuddy/skills/pet-maker/` 或 `~/.workbuddy/skills/pet-maker/` | 项目级随工作区共享，用户级跨项目生效；重启/新会话后自动发现 |
| **Claude Code** | `.claude/skills/pet-maker/` 或 `~/.claude/skills/pet-maker/` | 遵循 Agent Skills 规范，`SKILL.md` frontmatter 即被识别 |
| **Cursor / 其他 IDE Agent** | 项目 `.cursor/skills/pet-maker/` 或自定义规则目录 | 在规则中注明「处理宠物制作时读取 `skills/pet-maker/SKILL.md`」 |
| **通用 / 自研 Agent** | 任意目录 | 在 system prompt 或工具描述中声明技能索引，指向 `SKILL.md` 与 `<skill>/petmaker.py` |

以 WorkBuddy 为例，把本目录复制到 `<工作区>/.workbuddy/skills/pet-maker/`（或在 `~/.workbuddy/skills/` 下建软链接指向本代码库目录），即可在本工作区用「生成宠物」触发。

## 3. 作为纯命令行工具使用（不依赖 Agent）

即使目标环境没有 Agent，也可直接用统一入口完成全套流程：

```bash
python petmaker.py init PetMods/my-pet --name "泡泡猫" --renderer frames
# 把透明 PNG 放到 PetMods/my-pet/assets/idle/ 与 assets/click/
python petmaker.py build PetMods/my-pet --petpack
python petmaker.py validate PetMods/my-pet
python petmaker.py install PetMods/my-pet --dry-run   # 确认计划
python petmaker.py install PetMods/my-pet             # 实际安装
```

## 4. 导入后的宿主集成说明

- 安装脚本只复制文件到桌宠的 `pet_skin/` 与 `personas/`，**不改数据库、不启停应用进程**；切换皮肤与人格由用户在桌面宠物设置页完成（脚本会打印具体步骤）。
- 宿主目录判定与人格/皮肤规范详见 [references/import-guide.md](./references/import-guide.md) 与 [references/persona-guide.md](./references/persona-guide.md)。
- 若目标 Agent 运行在非 Windows 环境，`install_pet.py` 的便携版/非便携版探测仍可用；%APPDATA% 分支仅在 Windows 命中，其它平台请用 `--root` 或 `HIPET_HOME` 指定便携版目录。

## 5. 迁移与更新

本技能不依赖任何硬编码的本机路径，导入后与外部代码库解耦。上游更新时直接覆盖技能目录并重新运行 `doctor` / 回归测试即可；用户自定义配置保留在 `config.json`（独立于技能脚本，建议加入目标项目的 `.gitignore` 或按需纳入版本管理）。
