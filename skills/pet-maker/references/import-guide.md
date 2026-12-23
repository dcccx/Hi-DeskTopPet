# 导入与排错指南（import-guide）

## 宿主目录（Hi-DesktopPet）

**便携版**（推荐，目录自包含，例如 `<某目录>/Hi-DesktopPet`）：

```
<root>/
├─ Hi-DesktopPet.exe
├─ data/appdata/          # 配置库 data.db、personas/、extensions/、thumbnails/ …
├─ data/petworkspace/     # 宠物工作区（每只宠物一个文件夹）
├─ pet_skin/              # 固定皮肤目录：子目录自动登记进皮肤库
└─ portable.flag 或 data/appdata 存在即判定便携
```

**非便携版**：`%APPDATA%\com.desktoppet.app`（配置/人格库/皮肤副本），宠物工作区在 `文档\DesktopPetWorkspace`；皮肤通过应用内「设置 → 皮肤 → 导入皮肤」复制到 `<appdata>/pet_skin/` 并登记。

本技能安装脚本的检测顺序：`--root` 参数 → 环境变量 `HIPET_HOME` → 可选 `config.json` 的 `host.portableRoots` → `~/Hi-DesktopPet` → `%APPDATA%/com.desktoppet.app`。用 `python petmaker.py detect` 查看结果。

## install_pet.py 做了什么

1. 依次运行一次构建态校验（等价 `validate_pet.py`），有 ERROR 就拒绝安装。
2. **便携版**：
   - 把 `PetMods/<slug>/skin/` 复制为 `<root>/pet_skin/<skinName>/`（若同名目录已存在，先移动到 `pet_skin/.backup-<skinName>-<时间>/`——点开头的隐藏目录不会被打包/扫描）。
   - 把 `persona.yaml` 写入 `<root>/data/appdata/personas/<personaId>.yaml`（旧文件备份为 `*.yaml.bak-<时间>`）。
   - 宿主打开「设置 → 皮肤」调用 `skins_list` 时会自动扫描 `pet_skin/` 并登记新皮肤；应用启动时也会扫描。
   - 人格列表来自 `personas/` 目录实时读取，重新打开设置页即可见。
3. **非便携版**：
   - 只写 `<appdata>/personas/<personaId>.yaml`；**不写 pet_skin**（该模式不会自动扫描固定皮肤目录），打印提示让用户在应用内「设置 → 皮肤 → 导入皮肤」选择 `PetMods/<slug>/skin` 目录（宿主会把必需文件复制进 pet_skin 并登记）。
4. **不修改 `data.db`、不启动/关闭/重启应用进程**。切换当前宠物与人格由用户在设置页完成。

安装脚本打印的后续步骤：

1. 打开 设置 → 皮肤，刷新/找到 `<宠物名>` → 设为当前；
2. 打开 设置 → AI → 人格与聊天 → 人格下拉选 `<人格显示名>`（列表没刷新就关掉设置重开）；
3. 没启动应用就先启动。

## 更新已有宠物

- 改完 `pet-mod.json` / 素材后重跑 `build_pet.py` → `validate_pet.py` → `install_pet.py`。
- **同名皮肤覆盖更新**：便携版目录被替换后，如果动作数量/帧内容变化了，宿主可能仍显示旧记录（`sync_fixed_skins` 对已登记的同一目录会跳过重扫）。处理方式：在 设置 → 皮肤 里**移除**旧皮肤，再让脚本重装一次（或重启应用后重新导入 `skin/` 目录）。
- 脚本自动生成的隐藏备份（`pet_skin/.backup-*`、`personas/*.bak-*`）确认新版本正常后可手动删掉。

## 卸载

- 皮肤：设置 → 皮肤 → 对应皮肤「移除」（会同时删除 `pet_skin/` 下的副本；原始 `PetMods/` 目录不动）。
- 人格：设置 → AI → 人格与聊天 → 选中自定义人格旁的删除按钮（内置人格不可删）；或手动删除 `personas/<id>.yaml`。
- 宠物数据（会话、记忆、养成、工作区）在该宠物文件夹 `<工作区>/pets/<petId>/`，需要彻底清理时在应用关闭后手动删除该文件夹。

## `.petpack` 分享包

- `build_pet.py --petpack` 生成 `dist/<名>.petpack`（根目录 `ext.json` + 皮肤文件 + `persona.yaml` + README/LICENSE）。
- 接收方在 设置 → 扩展 →「导入 .petpack」安装后，皮肤以 `ext:<id>` 出现在皮肤列表（类型由 `contributes.skin` 决定）。
- **注意**：宿主当前对 `contributes.ai.persona` 只做格式校验，不会自动把包内人格应用到宠物。分享包里带 `persona.yaml` 是为了方便接收方把它复制到 `personas/<id>.yaml`（或直接把整个 `PetMods/<slug>/` 给对方用 `install_pet.py` 安装）。自己本机用 `install_pet.py` 安装则皮肤与人格都会就位。
- 扩展包限制：包体 ≤100 MB、解压后 ≤300 MB、文件数 ≤1024；不能包含 `..`、绝对路径、反斜杠等路径；同一 `id` 已存在时报错。

## 排错

| 现象 | 可能原因与处理 |
| --- | --- |
| 设置 → 皮肤里没有新皮肤 | 便携版：确认 `<root>/pet_skin/<名>/` 存在且名字不是点开头；重开设置页或重启应用。非便携版：必须用应用内「导入皮肤」选 `skin/` 目录 |
| 皮肤显示了但只有静态图/没有动作 | `frames` 模式要求 `skin/frames.json` 且每个分组目录 ≥2 张图；重新跑 `build_pet.py` 并检查 `validate_pet.py` 输出 |
| 动作点了一直不换 / 动作列表是旧的 | 同名覆盖更新后宿主没有重扫：设置 → 皮肤 移除旧皮肤后重装、或重启应用 |
| 切动作时角色大小/位置跳 | 各动作帧尺寸不一致：用 `frames_tool.py normalize --in-place --size 640x360` 统一后重建 |
| 宠物四周有绿幕/白底矩形 | 帧图没透明通道或抠像不干净：跑 `frames_tool.py key`，检查 alpha；静态图/视频同理（WebM 要 VP9 `yuva420p`） |
| 宠物显示巨大/被裁切 | 画布留白太少或角色贴边：重新生成/归一化时给角色四周留透明边（底部居中、占高 55–80%）；静态图确认是透明 PNG |
| 视频素材带黑底/不透明 | WebM 不是真 alpha 或用了 MP4：用 `ffmpeg ... -c:v libvpx-vp9 -pix_fmt yuva420p -auto-alt-ref 0` 重编码，或改走 `frames` 模式；验证用 `ffmpeg -c:v libvpx-vp9` 解码实测，不要信 ffprobe `pix_fmt` |
| AI 人格下拉里没有新人格 | 确认 `data/appdata/personas/<id>.yaml` 存在；id 不能含大写/空格/点、不能是 `default`/`whale`；YAML 需合法；重开设置页 |
| 选了人格但宠物台词没变 | 宠物台词读的是当前宠物文件夹的 `persona.yaml`；在 设置 → AI → 人格 里重新选择一次该人格即可覆盖副本 |
| AI 思考/成功时没播对应动作 | `cues` 关键词没有匹配任何动作 label/id（或被删掉的动作用了默认关键词）：改 `cues` 或补回对应动作后重建 |
| `install_pet.py` 说找不到安装目录 | 用 `--root "<便携版目录>"` 显式指定便携版目录，或设置 `HIPET_HOME`，或确认 `%APPDATA%/com.desktoppet.app` 存在 |
| 校验报「帧尺寸不一致 / 少于 2 张 / 缺少 frames.json」 | 按提示补素材或重跑 `build_pet.py`；常规修复顺序：素材 → build → validate → install |

## 不要做

- 不要在应用运行时手改 `data.db` 来「直接切换皮肤/人格」——脚本不这么做，设置页点两下最安全。
- 不要把整个 `target/release` 之类的构建目录当发版内容；宠物 Mod 只需要 `PetMods/<slug>/` 与 `skin/` / `persona.yaml`。
- 不要上传或分发无授权的角色素材；分享前确认 `license` 与 `LICENSE` 文件一致。
