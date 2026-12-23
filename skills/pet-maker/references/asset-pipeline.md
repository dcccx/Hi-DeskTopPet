# 外形与动作素材管线（asset-pipeline）

宿主支持的宠物皮肤形态里，本技能负责生成与整理三种：`frames`（序列帧，推荐）、`video`（视频）、`static`（单张静态图）。Live2D / Spine / 3D 需要专业建模素材，不在生成范围内（用户自带时请直接用宿主「导入皮肤」）。

## 目录约定（构建前）

```
PetMods/<slug>/
├─ pet-mod.json
├─ assets/                    # 构建输入
│  ├─ idle/0001.png …         # frames：每动作一个子目录，2–24 张等尺寸透明 PNG
│  ├─ click/0001.png …
│  ├─ 待机.webm               # video：每动作一个视频（也可放子目录里）
│  └─ pet.png                 # static：单张透明 PNG（文件名对应 appearance.entry）
├─ raw/                       # 可选：生成出来的未抠像原图 / 网格图
├─ skin/                      # build_pet.py 生成，不要手改
├─ persona.yaml               # build_pet.py 生成，不要手改
└─ dist/<名>.petpack          # --petpack 时生成
```

## 规格建议

| 形态 | 尺寸 / 帧率 | 说明 |
| --- | --- | --- |
| `static` | 单张透明 PNG，建议 640×360 或等比 | 无动作；宿主按包围盒自动缩放、底部对齐 |
| `frames` | **同一动作内所有帧尺寸必须一致**；推荐 640×360 画布、角色底部居中 | 每动作至少 2 帧；待机 4–8 帧、其他 2–4 帧；fps 6–10；单个动作 ≤24 帧（上限 60 会警告） |
| `video` | 640×360，VP9 + `yuva420p` WebM（带透明） | 每个动作一个文件，文件名 = 动作 label（如 `待机.webm`、`点击回应.webm`）；文件名含 `待机/呼吸/idle/摇/晃` 等关键词会自动循环 |

- 角色高度占画布高度 55%–80% 最好看；四周留透明边，不要贴边裁切。
- `frames` 所有动作的帧都建议先归一化到同一画布（`frames_tool.py normalize` / `key --size`），否则切动作时角色会跳大小。
- 不要在 `skin/` 里手工放说明文件、图标等杂物：`static` 模式下 `skin/` 里出现第二张图片会被宿主误判成序列帧。
- `.petpack` 包体上限 100 MB、解压后 300 MB、文件数 1024；帧图保持小尺寸（640×360 PNG 通常 20–80 KB/帧）。

## 用图像生成工具画帧（ImageGen 等）

关键：**角色一致性**优先于单帧精致度。先固定一段「角色锁定描述」，每个提示词都原样带上；生成待机首帧确认后，用它做参考图生成其余帧。

### 1）写角色锁定块（示例）

```
Character (keep identical in every frame): a round chubby blue baby shark, big shiny black dot eyes,
tiny white belly, red knitted scarf, sleepy half-closed eyes, short stubby fins, clean bold dark outline,
soft cel shading, chibi sticker style, cute and simple.
Background: flat solid pure green #00FF00, no gradients, no shadows, no props.
```

把 `[物种/体型/配色/服饰/表情/画风]` 换成本次问答得到的外形；颜色尽量给具体描述或十六进制。若角色本身有大面积绿色（绿龙、青蛙），把背景改成洋红 `#FF00FF`，并把 `--key` 参数改成 `"#FF00FF"`。

### 2）待机首帧提示词模板

```
{角色锁定块}
Pose: standing relaxed at bottom center, gentle breathing idle pose, front three-quarter view, full body visible.
Composition: full body centered horizontally, feet near bottom, generous margin, single character.
Style: clean 2D sticker illustration, crisp outline, flat colors, no text, no watermark, no border, no frame.
Aspect: 16:9 canvas (640x360 composition).
```

### 3）动作帧提示词模板（逐帧）

```
{角色锁定块}
This is frame {i} of {N} for the action "{动作名}".
Pose: {该帧姿态描述，例如 "tilt head slightly to the left, one fin raised, mouth open in a small happy smile"}.
Keep the same character design, same colors, same proportions, same camera, same canvas position as the reference image.
Composition: full body centered horizontally, feet near bottom, generous margin, single character.
No text, no watermark, no border, no frame, flat solid #00FF00 background.
```

动作姿态拆解参考：

| 动作 | 帧序列建议（N=4 为例） |
| --- | --- |
| 待机 | 站立 → 身体轻微上移/膨胀 → 回到站立 → 轻微下沉（首尾能平滑循环） |
| 点击回应 | 站立 → 被戳得缩一下/眨眼 → 歪头看过来 |
| 双击回应 | 站立 → 惊喜睁大眼 → 开心蹦起/挥手 → 落地微笑 |
| 思考 | 站立 → 托腮/歪头 → 头上冒出问号/眼神上瞟（问号可保留或用纯符号，不要文字） |
| 成功 | 站立 → 举手 → 跳起比耶/星星眼 |
| 出错 | 站立 → 垂耳/鼓脸 → 冒汗/扭头 |
| 惊讶 | 站立 → 吓一跳弹起 → 睁大眼捂住嘴 |

### 4）一次生成网格图（更省事，但需检查每格一致）

提示词：

```
{角色锁定块}
A 4x2 sprite sheet of the SAME character showing 8 consecutive frames of the action "{动作名}",
exactly 8 equal-size cells in a 4-column by 2-row grid, row-major order left-to-right then top-to-bottom,
each cell shows the full body of the same character in the same scale and position, {动作名} animation progression:
{各格姿态，如 "1 stand, 2 crouch slightly, 3 wave fin, 4 happy smile, ..."}.
Flat solid #00FF00 background, no grid lines, no borders, no text, no labels, no gutters.
```

生成后若格子大小不均或格子间有缝，切片会切歪——优先用逐帧生成；网格图可用 `frames_tool.py slice`：

```bash
python "$SKILL/petmaker.py" slice raw/click_sheet.png assets/click \
  --cols 4 --rows 2 --key "#00FF00" --tol 42 --size 640x360 --anchor bottom
```

（`--major row` 行优先，`col` 列优先；`--skip-empty` 跳过全透明格。）

### 5）抠像与统一画布

生成图放到 `raw/<动作>/`，执行：

```bash
python "$SKILL/petmaker.py" key raw/idle assets/idle --key auto --tol 42 --soft 18 --size 640x360 --anchor bottom
```

- `--key auto` 取四角中位数估计背景色；纯绿背景显式写 `"#00FF00"` 更稳。
- 抠像用「从边框连通域泛洪」：角色内部与背景同色的细节（绿眼睛、绿围巾）不会被挖掉。
- 若边缘还有绿边：加大 `--tol`（如 55）或先提高生成图分辨率、换更纯的背景色。
- 帧尺寸不一致时单独归一化：

```bash
python "$SKILL/petmaker.py" normalize raw/click --out assets/click --size 640x360 --anchor bottom --key auto
```

### 6）质检（生成后必做）

用 ViewImage 逐张/抽帧检查：

- [ ] 四角与角色周围透明，没有残留绿底/白底/渐变；
- [ ] 轮廓无绿色描边、无半透明脏边（必要时调 `--tol`/`--soft` 重抠）；
- [ ] 角色完整：头、手/鳍、脚/尾没有被裁切；
- [ ] 各帧角色大小、位置、配色一致（不一致就重生成那一帧或统一 `normalize`）；
- [ ] 没有任何文字、水印、边框、多余物体、多余角色；
- [ ] 待机首尾能接上，循环不闪跳；
- [ ] 把缩略图缩到 120–200 px 高看一眼：剪影仍可辨认、表情读得出来。

不合格的帧不要带病进入构建；告诉用户重生成或换参考图。

## 用户自带素材怎么接

| 用户给的 | 做法 |
| --- | --- |
| 一个目录的 PNG/JPG 序列帧 | 检查尺寸是否一致；不一致用 `frames_tool.py normalize ... --in-place --size 640x360`；放进 `assets/<dir>/` |
| 一张网格图（spritesheet） | `frames_tool.py slice` 切帧后放进 `assets/<dir>/`；记下 `cols/rows` 与帧序 |
| 带透明通道的 WebM（VP9 `yuva420p`） | `renderer: "video"`；文件放 `assets/`，`actions[].file` 写文件名；label 用与内容相符的中文名 |
| 只有 MP4/MOV（无 alpha） | 转换或抠帧：`ffmpeg -i in.mp4 -vf chromakey=0x00FF00:0.25:0.1 -c:v libvpx-vp9 -pix_fmt yuva420p -auto-alt-ref 0 out.webm`，或抽帧成 PNG 走 `frames` |
| 单张透明立绘 | `renderer: "static"`，放 `assets/pet.png`；想要动作就再多生成/提供几张 |
| Live2D / Spine / 3D / Live 素材 | 不转换成 frames；直接用宿主「设置 → 皮肤 → 导入皮肤」导入原目录 |

把帧序列编码成透明 WebM（可选，想走 `video` 形态时）：

```bash
ffmpeg -framerate 8 -i assets/idle/%04d.png -c:v libvpx-vp9 -pix_fmt yuva420p -auto-alt-ref 0 -b:v 0 -crf 30 -an assets/待机.webm
```

验证 WebM 是否真有 alpha（**不要信 ffprobe 的 pix_fmt**，它只报 `yuv420p`）：

```bash
ffmpeg -v error -c:v libvpx-vp9 -i assets/待机.webm -frames:v 1 -f rawvideo -pix_fmt rgba - \
  | python -c "import sys; d=sys.stdin.buffer.read(); a=d[3::4]; print('min alpha =', min(a), '(255 = 无透明)')"
```

## 没有图像生成能力时

不要用纯色方块/emoji 拼图冒充成品。直接告诉用户当前环境没有可用的图像生成工具，并提供选项：
1) 用户自己把图片放进 `assets/<dir>/`（可先放 2 张占位验证流程，之后替换）；
2) 先用 `static` 模式 + 用户提供的单张透明 PNG 跑通；
3) 等图像生成能力可用时再继续。
