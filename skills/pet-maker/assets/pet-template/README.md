# 宠物 Mod 模板（pet-template）

这份模板只描述「一只宠物 Mod 需要什么」，实际制作由 `pet-maker` 技能的脚本完成：

| 文件/目录 | 作用 | 谁来写 |
| --- | --- | --- |
| `pet-mod.json` | **唯一事实来源**：外形、动作、人格、导入信息 | 问答后由你/AI 填写 |
| `assets/` | 原始素材：`frames` 模式按动作放子目录（`idle/`、`click/`…），`video` 模式放视频，`static` 模式放单张图 | 你提供，或用图像生成 + `frames_tool.py` 处理 |
| `persona.yaml` | 人格文件（构建时按 `pet-mod.json` 重新生成，不需要手改） | `build_pet.py` 生成 |
| `skin/` | 最终可导入目录（带 `frames.json` 或视频/单图） | `build_pet.py` 生成 |
| `dist/` | 构建摘要、可选 `.petpack` 分享包 | `build_pet.py` 生成 |

## 快速命令

```bash
# 1) 用模板初始化一只宠物的工作目录
python <skill>/petmaker.py init PetMods/my-pet

# 2) 填入素材后构建（生成 persona.yaml + skin/）
python <skill>/petmaker.py build PetMods/my-pet

# 3) 校验
python <skill>/petmaker.py validate PetMods/my-pet

# 4) 安装到 Hi-DesktopPet（便携版 / 非便携版自动识别）
python <skill>/petmaker.py install PetMods/my-pet
```

## 三种皮肤形态

- **frames（推荐，动作丰富）**：每个动作一个子目录，2–24 张等尺寸透明 PNG；`build_pet.py` 生成 `frames.json` 分组。帧率 6–12 fps，待机 4–8 帧、其余 2–6 帧。
- **video（最省事、最流畅）**：每个动作一个视频文件（`.webm` / `.mp4` / `.mov`），带透明通道请用 VP9 + `yuva420p` 的 WebM。文件名就是动作名；文件名含 `待机`/`呼吸`/`idle` 等关键词会循环播。
- **static（最简）**：单张透明 PNG，没有动作，但导入最快、最稳。

## 动作 → 人格 cue 对应

`pet-mod.json` 里动作的 `cue` 字段会自动写进人格的 `cues`（未手填时），让 AI 思考/成功/出错时优先播放对应动作：

| cue | 推荐动作 label | 触发场景 |
| --- | --- | --- |
| `click` | 点击回应 | 左键单击宠物 |
| `doubleClick` | 双击回应 | 双击宠物 |
| `think` | 思考 | AI 思考中 |
| `success` | 成功 | 任务成功 / 夸奖 |
| `error` | 出错 | 失败 / 拒绝 |
| `drop` | 惊讶 | 被拖拽放下 |

人格台词池触发源：`click` / `doubleClick` / `idle` / `dragEnd` / `greet`（在 `personality.lines` 中填写）。
