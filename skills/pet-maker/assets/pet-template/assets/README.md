把素材放进本目录：

- renderer = frames：按 pet-mod.json 的 actions[].dir 建子目录，每个子目录放 2–24 张等尺寸透明 PNG（如 idle/0001.png …）。
- renderer = video：把每个动作的 .webm / .mp4 / .mov 放这里（文件名建议直接用动作 label，如 待机.webm）。
- renderer = static：放一张透明 PNG（文件名对应 appearance.entry，默认 pet.png）。

提示：如果生成图带纯色背景（如 #00FF00），先用 scripts/frames_tool.py key 抠成透明 PNG。
