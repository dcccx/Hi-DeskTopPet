//! Spine 高版本骨架自动降级到 3.8
//!
//! 导入的 Spine 素材版本高于 3.8（4.0–4.2）且用户在确认弹窗里同意降级时，用内置的
//! [wang606/SpineSkeletonDataConverter](https://github.com/wang606/SpineSkeletonDataConverter) `v3.8`
//! 转成 3.8.99，并同步把 4.x 图集与按 `scale` 缩放的贴图降回 3.x 格式，现有 3.8 运行时可直接加载。
//! 不同意降级（或直接放进 `pet_skin`）的素材原样保留，不会被静默改写。
//!
//! 两个转换器（PolyForm Noncommercial 1.0.0，见 `tools/spine-converter/LICENSE`）以
//! `include_bytes!` 嵌在主程序里，首次需要时释放到 `<appdata>/tools/spine-converter/` 运行：
//! 不依赖网络、不增加发版目录文件，整目录拷走即可迁移。
//!
//! 转换器支持范围 3.5–4.2；遇到 4.3+ 会明确报错而不是写出不完整的素材。
//! 交叉版本转换固有语义差异（4.x 曲线归一化、路径间距 Proportional → Length、大角度旋转插值等）
//! 由转换器处理，详见 `docs/08-SPINE-INTEGRATION.md` 与转换器仓库的「版本差异记录.md」。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Runtime};

use crate::skins;

const SKELETON_EXE: &[u8] =
    include_bytes!("../tools/spine-converter/SpineSkeletonDataConverter.exe");
const ATLAS_EXE: &[u8] = include_bytes!("../tools/spine-converter/SpineAtlasDowngrade.exe");
const LICENSE_TEXT: &[u8] = include_bytes!("../tools/spine-converter/LICENSE");

const TOOL_DIR: &str = "spine-converter";

/// 降级目标版本（与常见 3.8 兼容素材保持一致；3.8 运行时只校验 major.minor）
pub const TARGET_VERSION: &str = "3.8.99";

/// 版本是否高于 3.8（按 major.minor 判断；3.8.x 不降级，4.x 及以上降级）
pub fn needs_downgrade(version: &str) -> bool {
    let (major, minor) = major_minor(version);
    major > 3 || (major == 3 && minor > 8)
}

/// 内置转换器是否支持从该版本降级（覆盖 4.0–4.2）
fn supported_for_downgrade(version: &str) -> bool {
    let (major, minor) = major_minor(version);
    if major == 4 {
        minor <= 2
    } else {
        major == 3 && minor > 8
    }
}

fn major_minor(version: &str) -> (u32, u32) {
    let mut parts = version.trim().split('.');
    let major = parts
        .next()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    (major, minor)
}

struct Tools {
    skeleton: PathBuf,
    atlas: PathBuf,
}

/// 若素材版本高于 3.8，就地把 `skin_dir` 下的骨架与图集降级到 3.8.99
///
/// 返回被降级的原版本号；版本 <= 3.8 时不做事返回 `None`。
/// 调用方负责放在暂存目录里跑，或确认用户已同意原地修改目录（`pet_skin` 下重复导入）。
pub fn downgrade_if_needed<R: Runtime>(
    app: &AppHandle<R>,
    skin_dir: &Path,
    entry_rel: &str,
    version: &str,
) -> Result<Option<String>, String> {
    if !needs_downgrade(version) {
        return Ok(None);
    }
    if !supported_for_downgrade(version) {
        return Err(format!(
            "Spine {version} 暂不支持降级（内置转换器支持最高 Spine 4.2）"
        ));
    }
    let tools = ensure_tools(app)?;
    downgrade_with_tools(&tools, skin_dir, entry_rel, version)?;
    Ok(Some(version.to_string()))
}

/// 把两个转换器 exe 与许可证释放到 `<appdata>/tools/spine-converter/`
///
/// 文件已存在且长度一致时跳过（版本升级后长度不同会覆盖）；写入先落临时文件再改名，
/// 避免上次中断留下的半个 exe。
fn ensure_tools<R: Runtime>(app: &AppHandle<R>) -> Result<Tools, String> {
    let dir = crate::paths::app_data_dir(app)?
        .join("tools")
        .join(TOOL_DIR);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("创建 Spine 降级工具目录失败（{}）：{e}", dir.display()))?;
    let skeleton = dir.join("SpineSkeletonDataConverter.exe");
    let atlas = dir.join("SpineAtlasDowngrade.exe");
    write_if_needed(&skeleton, SKELETON_EXE)?;
    write_if_needed(&atlas, ATLAS_EXE)?;
    write_if_needed(&dir.join("LICENSE"), LICENSE_TEXT)?;
    Ok(Tools { skeleton, atlas })
}

fn write_if_needed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() == bytes.len() as u64 {
            return Ok(());
        }
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tool");
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    fs::write(&tmp, bytes).map_err(|e| format!("写入降级工具失败（{}）：{e}", tmp.display()))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("放置降级工具失败（{}）：{e}", path.display()))?;
    Ok(())
}

fn run_tool(exe: &Path, args: &[&str], label: &str) -> Result<String, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：GUI 应用里拉起控制台子进程不弹黑框
        cmd.creation_flags(0x0800_0000);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("启动 Spine 降级工具失败（{label}）：{e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim());
        let tail: String = combined
            .chars()
            .rev()
            .take(400)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return Err(format!(
            "Spine 降级失败（{label}，退出码 {:?}）：{}",
            output.status.code(),
            tail.trim()
        ));
    }
    Ok(stdout)
}

fn downgrade_with_tools(
    tools: &Tools,
    skin_dir: &Path,
    entry_rel: &str,
    version: &str,
) -> Result<(), String> {
    let entry = skin_dir.join(entry_rel);
    if !entry.is_file() {
        return Err(format!("Spine 入口文件不存在：{}", entry.display()));
    }
    let parent = entry
        .parent()
        .ok_or_else(|| format!("无法确定入口所在目录：{}", entry.display()))?;
    let lower = entry_rel.to_ascii_lowercase();
    // 转换器按输出扩展名判断格式：.json / .skel。`.skel.bytes` 先输出成 .skel 再覆盖回去
    let out_ext = if lower.ends_with(".json") {
        "json"
    } else {
        "skel"
    };
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_out = parent.join(format!(
        ".spine-downgrade-{}-{stamp}.{out_ext}",
        std::process::id()
    ));

    let entry_str = entry.to_string_lossy().to_string();
    let out_str = temp_out.to_string_lossy().to_string();
    let result = run_tool(
        &tools.skeleton,
        &[entry_str.as_str(), out_str.as_str(), "-v", TARGET_VERSION],
        "骨架版本转换",
    );
    if let Err(err) = result {
        let _ = fs::remove_file(&temp_out);
        return Err(err);
    }
    let converted = match skins::detect_spine_version(&temp_out) {
        Ok(v) => v,
        Err(err) => {
            let _ = fs::remove_file(&temp_out);
            return Err(format!("降级产物无法识别：{err}"));
        }
    };
    if converted.major != 3 {
        let _ = fs::remove_file(&temp_out);
        return Err(format!(
            "降级产物版本异常：{}（期望 3.8.x）",
            converted.version
        ));
    }
    if let Err(err) = fs::copy(&temp_out, &entry) {
        let _ = fs::remove_file(&temp_out);
        return Err(format!("替换降级后的骨架文件失败：{err}"));
    }
    let _ = fs::remove_file(&temp_out);

    // 同目录的 4.x 图集与贴图同步降级（3.x 图集保持原样）
    let mut atlases: Vec<PathBuf> = fs::read_dir(parent)
        .map_err(|e| format!("读取图集目录失败：{e}"))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("atlas"))
        })
        .collect();
    atlases.sort();
    for atlas in atlases {
        let text = fs::read_to_string(&atlas)
            .map_err(|e| format!("读取图集失败（{}）：{e}", atlas.display()))?;
        if !crate::skin_import::looks_like_spine4_atlas(&text) {
            continue;
        }
        convert_atlas(tools, &atlas)?;
    }

    log::info!(
        "Spine 素材已降级：{} {version} → {}",
        entry_rel,
        converted.version
    );
    Ok(())
}

/// 调用 `SpineAtlasDowngrade.exe` 并把结果移回图集所在目录
///
/// 工具要求输出目录与输入目录分开（scale=1 时它会对同名文件直接 copy_file，输入输出同目录会报错）。
fn convert_atlas(tools: &Tools, atlas: &Path) -> Result<(), String> {
    let parent = atlas
        .parent()
        .ok_or_else(|| format!("无法确定图集所在目录：{}", atlas.display()))?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = parent.join(format!(
        ".spine-atlas-downgrade-{}-{stamp}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建图集降级临时目录失败：{e}"))?;

    let atlas_str = atlas.to_string_lossy().to_string();
    let tmp_str = tmp_dir.to_string_lossy().to_string();
    let result = run_tool(
        &tools.atlas,
        &[atlas_str.as_str(), tmp_str.as_str()],
        "图集降级",
    );
    if let Err(err) = result {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }
    if let Err(err) = move_tree_overwrite(&tmp_dir, parent) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!("写回降级图集失败：{err}"));
    }
    let _ = fs::remove_dir_all(&tmp_dir);
    Ok(())
}

fn move_tree_overwrite(from: &Path, to: &Path) -> Result<(), String> {
    let entries = fs::read_dir(from).map_err(|e| format!("读取 {} 失败：{e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败：{e}"))?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|e| format!("创建目录失败（{}）：{e}", target.display()))?;
            move_tree_overwrite(&path, &target)?;
        } else {
            if target.exists() {
                fs::remove_file(&target)
                    .map_err(|e| format!("覆盖旧文件失败（{}）：{e}", target.display()))?;
            }
            fs::rename(&path, &target)
                .map_err(|e| format!("移动文件失败（{}）：{e}", target.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{needs_downgrade, supported_for_downgrade};
    use crate::skin_import::looks_like_spine4_atlas;

    #[test]
    fn version_threshold_is_3_8() {
        assert!(!needs_downgrade("3.6.53"));
        assert!(!needs_downgrade("3.8.75"));
        assert!(!needs_downgrade("3.8.99"));
        assert!(needs_downgrade("3.9.0"));
        assert!(needs_downgrade("4.0.47"));
        assert!(needs_downgrade("4.2.33"));
        assert!(needs_downgrade("4.3.13"));
    }

    #[test]
    fn converter_supports_up_to_4_2() {
        assert!(supported_for_downgrade("4.0.47"));
        assert!(supported_for_downgrade("4.1.20"));
        assert!(supported_for_downgrade("4.2.33"));
        assert!(!supported_for_downgrade("4.3.13"));
        assert!(!supported_for_downgrade("5.0.0"));
    }

    #[test]
    fn atlas_detection_matches_4x_format() {
        assert!(looks_like_spine4_atlas(
            "hero.png\nsize:2048,2048\nfilter:Linear,Linear\nscale:1.3\nhand\nbounds:0,0,10,10\n"
        ));
        assert!(!looks_like_spine4_atlas(
            "hero.png\nsize: 512, 512\nformat: RGBA8888\nhand\n  rotate: false\n  xy: 0, 0\n"
        ));
    }

    /// 真跑内置转换器：最小 4.0.47 JSON 骨架应转成 3.8.99
    #[cfg(windows)]
    #[test]
    fn bundled_converter_downgrades_minimal_json() {
        use super::{downgrade_with_tools, Tools};
        use std::fs;
        use std::path::PathBuf;

        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/spine-converter");
        let tools = Tools {
            skeleton: base.join("SpineSkeletonDataConverter.exe"),
            atlas: base.join("SpineAtlasDowngrade.exe"),
        };
        let dir = std::env::temp_dir().join(format!(
            "desktoppet-downgrade-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let entry = dir.join("hero.json");
        fs::write(
            &entry,
            r#"{"skeleton":{"hash":"abc","spine":"4.0.47","x":0,"y":0,"width":100,"height":100},"bones":[{"name":"root"}],"slots":[],"skins":[],"animations":{"idle":{}}}"#,
        )
        .unwrap();

        downgrade_with_tools(&tools, &dir, "hero.json", "4.0.47").unwrap();
        let text = fs::read_to_string(&entry).unwrap();
        assert!(text.contains("\"spine\":\"3.8.99\""), "output: {text}");
        assert!(!text.contains("4.0.47"));
        let _ = fs::remove_dir_all(&dir);
    }

    /// 真跑内置转换器：4.x 图集降级为 3.x 格式并按 scale 缩放贴图
    #[cfg(windows)]
    #[test]
    fn bundled_atlas_downgrade_converts_format_and_scales_png() {
        use super::{downgrade_with_tools, Tools};
        use std::fs;
        use std::path::PathBuf;

        // 4×4 红色 RGBA PNG
        const PNG_4X4: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x08, 0x06, 0x00, 0x00,
            0x00, 0xa9, 0xf1, 0x9e, 0x7e, 0x00, 0x00, 0x00, 0x15, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xfc, 0xcf, 0xc0, 0xf0, 0x9f, 0x01, 0x09, 0x30, 0x21, 0x73, 0x88, 0x13,
            0x00, 0x00, 0x83, 0xd1, 0x02, 0x06, 0x04, 0xbc, 0x24, 0x47, 0x00, 0x00, 0x00, 0x00,
            0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ];

        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/spine-converter");
        let tools = Tools {
            skeleton: base.join("SpineSkeletonDataConverter.exe"),
            atlas: base.join("SpineAtlasDowngrade.exe"),
        };
        let dir = std::env::temp_dir().join(format!(
            "desktoppet-atlas-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("hero.json"),
            r#"{"skeleton":{"hash":"abc","spine":"4.0.47","x":0,"y":0,"width":4,"height":4},"bones":[{"name":"root"}],"slots":[],"skins":[],"animations":{"idle":{}}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("hero.atlas"),
            "hero.png\nsize:4,4\nfilter:Linear,Linear\npma:true\nscale:0.5\nreg\nbounds:0,0,4,4\n",
        )
        .unwrap();
        fs::write(dir.join("hero.png"), PNG_4X4).unwrap();

        downgrade_with_tools(&tools, &dir, "hero.json", "4.0.47").unwrap();
        let atlas = fs::read_to_string(dir.join("hero.atlas")).unwrap();
        assert!(
            atlas.contains("xy:") && atlas.contains("size: 8, 8"),
            "atlas: {atlas}"
        );
        assert!(!atlas.contains("bounds:"));
        let png = fs::read(dir.join("hero.png")).unwrap();
        assert!(png.starts_with(&[0x89, 0x50, 0x4e, 0x47]));
        let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!((width, height), (8, 8));
        // 临时文件不残留
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
