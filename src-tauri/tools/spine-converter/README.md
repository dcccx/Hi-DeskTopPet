# Spine 降级工具（导入时把 > 3.8 的 Spine 素材转为 3.8.99）

来源：<https://github.com/wang606/SpineSkeletonDataConverter>（发布标签 `v3.8`）

| 文件                         | 用途                                                         | 原仓库路径                       |
| ---------------------------- | ------------------------------------------------------------ | -------------------------------- |
| `SpineSkeletonDataConverter.exe` | 骨架数据跨版本转换（`.skel` / `.json` → 3.5–4.2）           | release `v3.8` 附件              |
| `SpineAtlasDowngrade.exe`        | Spine 4.x `.atlas` 转 3.x 格式，并按 `scale` 缩放 PNG 贴图   | release `v3.8` 附件              |
| `LICENSE`                        | PolyForm Noncommercial License 1.0.0（原样附带，不得删除）  | 仓库根目录 `LICENSE`             |

sha256：

- `SpineSkeletonDataConverter.exe`：`b2ca82e46f1f4ca463abf0ccfab32e3c01eb0dd89fc7289b6478f728ca8ed68a`
- `SpineAtlasDowngrade.exe`：`116a2c515650fde2077c8f679ff5680afb584fc0aa47279fe589f181377d72ce`

说明：

- 两个可执行文件由 `src-tauri/src/spine_convert.rs` 用 `include_bytes!` 嵌入主程序，首次需要时释放到
  `<应用数据目录>/tools/spine-converter/` 运行，不依赖网络，也不随发版 zip 单独携带。
- **许可为 PolyForm Noncommercial 1.0.0，仅限非商业用途**；若将来要商用分发本应用，必须移除这两个二进制
  并替换为可商用方案，同时同步移除 `NOTICE` 中对应声明。详见 `LICENSE` 与项目根目录 `NOTICE`。
