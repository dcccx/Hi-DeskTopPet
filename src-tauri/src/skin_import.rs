//! 导入皮肤时的文件筛选与复制
//!
//! 导入不再「只记路径」：把所选目录里**这份皮肤真正需要的文件**复制到应用皮肤目录
//! （便携模式 `pet_skin/`，否则 `<appdata>/pet_skin/`），之后原目录可以移动或删除。
//!
//! 只挑必需文件而不是整目录复制：Wallpaper Engine 等素材包常在一个目录里塞几十个角色、
//! 几百 MB 无关文件，而一次导入通常只用其中一个骨骼 / 模型。规则按 `scan_skin` 推断
//! 出的类型走，复制时保留相对路径（记录里的 `entry` 与运行时的相对引用都基于它）：
//!
//!   - Spine：入口骨架 + 同名 `.atlas`（名字不同时统一复制成入口同名）+ 图集引用的贴图页
//!   - Live2D：`.model3.json` + 它引用的 moc3 / 贴图 / motions / expressions / physics 等
//!   - 3D：`.glb` 单文件；`.gltf` 额外带上 buffers / images 引用的外部资源
//!   - 视频 / 序列帧 / 静态图：视频或图片文件本身，序列帧另带 `frames.json`

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::skins::{self, ScanResult, SkinType};

/// 待复制的文件：源路径 + 相对皮肤根的目标相对路径（统一 `/`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFile {
    pub src: PathBuf,
    pub rel: String,
}

/// 计算导入某皮肤目录必须复制的文件
pub fn required_files(dir: &Path, scan: &ScanResult) -> Result<Vec<PlannedFile>, String> {
    let mut files: Vec<PlannedFile> = Vec::new();
    match scan.skin_type {
        SkinType::Spine => plan_spine(dir, scan, &mut files)?,
        SkinType::Live2d => plan_live2d(dir, scan, &mut files)?,
        SkinType::Model3d => plan_model3d(dir, scan, &mut files)?,
        SkinType::Video => plan_by_ext(dir, &["webm", "mp4", "mov"], &mut files)?,
        SkinType::Frames | SkinType::Static => {
            plan_by_ext(dir, &["png", "jpg", "jpeg"], &mut files)?;
            let sidecar = dir.join(skins::FRAMES_SIDECAR);
            if sidecar.is_file() {
                push_file(dir, &sidecar, None, &mut files)?;
            }
        }
    }

    // 去重（Windows 目标不区分大小写）
    let mut seen: HashSet<String> = HashSet::new();
    files.retain(|f| seen.insert(f.rel.to_lowercase()));
    if files.is_empty() {
        return Err("没有找到需要复制的素材文件".into());
    }
    Ok(files)
}

/// 把文件按相对路径复制到目标目录，返回总字节数
pub fn copy_files(files: &[PlannedFile], dest_root: &Path) -> Result<u64, String> {
    fs::create_dir_all(dest_root)
        .map_err(|e| format!("创建目录失败（{}）：{e}", dest_root.display()))?;
    let mut total = 0u64;
    for file in files {
        validate_rel(&file.rel)?;
        let target = dest_root.join(&file.rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录失败（{}）：{e}", parent.display()))?;
        }
        let bytes = fs::copy(&file.src, &target)
            .map_err(|e| format!("复制素材失败（{} → {}）：{e}", file.src.display(), file.rel))?;
        total += bytes;
    }
    Ok(total)
}

/// 目录名清洗：去掉 Windows 非法字符与尾部点 / 空格，避开保留名
pub fn sanitize_dir_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let mut name = cleaned
        .trim()
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();
    if name.is_empty() || name == "." || name == ".." {
        return "未命名皮肤".into();
    }
    if name.chars().count() > 80 {
        name = name.chars().take(80).collect();
    }
    let upper = name.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        name = format!("skin-{name}");
    }
    name
}

/// 从 atlas 文本里取贴图页文件名（与前端 `atlasPageNames` 同一判据：
/// 页名行不缩进，且下一行是 `size:`）
pub fn atlas_pages(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if line.chars().next().is_some_and(|c| c.is_whitespace()) {
            continue;
        }
        let next_is_size = lines
            .get(i + 1)
            .map(|next| {
                let lower = next.trim_start().to_ascii_lowercase();
                lower.starts_with("size:") || lower.starts_with("size :")
            })
            .unwrap_or(false);
        if next_is_size {
            out.push(line.trim().to_string());
        }
    }
    out
}

/// Spine 4.x 图集特征（3.x 是 `xy:` / `offset:`，4.x 改成 `bounds:` / `offsets:`）
pub fn looks_like_spine4_atlas(text: &str) -> bool {
    text.lines().any(|line| {
        let t = line.trim();
        t.starts_with("bounds:") || t.starts_with("offsets:")
    })
}

fn plan_spine(dir: &Path, scan: &ScanResult, out: &mut Vec<PlannedFile>) -> Result<(), String> {
    let entry_abs = dir.join(&scan.entry);
    if !entry_abs.is_file() {
        return Err(format!("入口文件不存在：{}", scan.entry));
    }
    push_file(dir, &entry_abs, None, out)?;

    let entry_dir = entry_abs.parent().unwrap_or(dir);
    let entry_name = entry_abs
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("skeleton");
    let stem = spine_entry_stem(entry_name);
    let want_atlas = format!("{stem}.atlas");

    let mut atlases: Vec<PathBuf> = fs::read_dir(entry_dir)
        .map_err(|e| format!("读取目录失败（{}）：{e}", entry_dir.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("atlas"))
        })
        .collect();
    atlases.sort();
    if atlases.is_empty() {
        return Err(format!(
            "Spine 入口 {} 同目录下没有 .atlas 图集文件",
            scan.entry
        ));
    }
    let picked = atlases
        .iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(&want_atlas))
        })
        .cloned()
        .or_else(|| (atlases.len() == 1).then(|| atlases[0].clone()))
        .ok_or_else(|| {
            format!(
                "目录里有多个 .atlas 文件，无法判断 {} 对应哪一个",
                scan.entry
            )
        })?;

    // 前端 SpineRenderer 固定按入口同名找 `.atlas`：源图集名字不同时复制成入口同名
    let entry_parent_rel = Path::new(&scan.entry)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let dest_rel = if entry_parent_rel.is_empty() {
        want_atlas.clone()
    } else {
        format!("{entry_parent_rel}/{want_atlas}")
    };
    let atlas_rel = rel_of(dir, &picked)?;
    let atlas_dest = if atlas_rel == dest_rel {
        None
    } else {
        Some(dest_rel)
    };
    push_file(dir, &picked, atlas_dest, out)?;

    let text = fs::read_to_string(&picked)
        .map_err(|e| format!("读取图集失败（{}）：{e}", picked.display()))?;
    let pages = atlas_pages(&text);
    if pages.is_empty() {
        return Err(format!("图集中没有找到贴图页：{atlas_rel}"));
    }
    for page in pages {
        let page_path = resolve_ref(dir, entry_dir, &page)?;
        push_file(dir, &page_path, None, out)
            .map_err(|e| format!("{e}（图集 {atlas_rel} 引用）"))?;
    }
    Ok(())
}

fn spine_entry_stem(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".skel.bytes") {
        return file_name[..file_name.len() - ".skel.bytes".len()].to_string();
    }
    Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name)
        .to_string()
}

fn plan_live2d(dir: &Path, scan: &ScanResult, out: &mut Vec<PlannedFile>) -> Result<(), String> {
    let entry_abs = dir.join(&scan.entry);
    push_file(dir, &entry_abs, None, out)?;
    let base_dir = entry_abs.parent().unwrap_or(dir);
    let text = fs::read_to_string(&entry_abs)
        .map_err(|e| format!("读取 Live2D 配置失败（{}）：{e}", scan.entry))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析 Live2D 配置失败（{}）：{e}", scan.entry))?;
    let mut refs: Vec<String> = Vec::new();
    if let Some(file_refs) = value.get("FileReferences") {
        collect_live2d_refs(file_refs, &mut refs);
    }
    for reference in refs {
        if reference.trim().is_empty() {
            continue;
        }
        let src = resolve_ref(dir, base_dir, &reference)?;
        push_file(dir, &src, None, out)
            .map_err(|e| format!("{e}（Live2D 配置 {} 引用）", scan.entry))?;
    }
    Ok(())
}

fn collect_live2d_refs(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, val) in map {
                match key.as_str() {
                    "Textures" => {
                        if let Some(list) = val.as_array() {
                            for item in list {
                                if let Some(s) = item.as_str() {
                                    out.push(s.to_string());
                                }
                            }
                        }
                    }
                    "Moc" | "Physics" | "Pose" | "DisplayInfo" | "UserData" | "File" | "Sound" => {
                        if let Some(s) = val.as_str() {
                            out.push(s.to_string());
                        }
                    }
                    _ => collect_live2d_refs(val, out),
                }
            }
        }
        Value::Array(list) => {
            for item in list {
                collect_live2d_refs(item, out);
            }
        }
        _ => {}
    }
}

fn plan_model3d(dir: &Path, scan: &ScanResult, out: &mut Vec<PlannedFile>) -> Result<(), String> {
    let entry_abs = dir.join(&scan.entry);
    push_file(dir, &entry_abs, None, out)?;
    let is_gltf = entry_abs
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gltf"));
    if !is_gltf {
        return Ok(());
    }
    let entry_dir = entry_abs.parent().unwrap_or(dir);
    let text = fs::read_to_string(&entry_abs)
        .map_err(|e| format!("读取 glTF 失败（{}）：{e}", scan.entry))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("解析 glTF 失败（{}）：{e}", scan.entry))?;
    let mut refs: Vec<String> = Vec::new();
    for key in ["buffers", "images"] {
        if let Some(list) = value.get(key).and_then(|v| v.as_array()) {
            for item in list {
                if let Some(uri) = item.get("uri").and_then(|u| u.as_str()) {
                    if !uri.is_empty() && !uri.starts_with("data:") {
                        refs.push(uri.to_string());
                    }
                }
            }
        }
    }
    for reference in refs {
        let decoded = percent_decode(&reference);
        let src = resolve_ref(dir, entry_dir, &decoded)?;
        push_file(dir, &src, None, out).map_err(|e| format!("{e}（glTF {} 引用）", scan.entry))?;
    }
    Ok(())
}

fn plan_by_ext(dir: &Path, exts: &[&str], out: &mut Vec<PlannedFile>) -> Result<(), String> {
    let mut found: Vec<PathBuf> = Vec::new();
    collect_by_ext(dir, exts, &mut found)?;
    found.sort();
    for path in found {
        push_file(dir, &path, None, out)?;
    }
    Ok(())
}

fn collect_by_ext(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|e| format!("读取目录失败（{}）：{e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败：{e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_by_ext(&path, exts, out)?;
        } else {
            let matched = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| exts.iter().any(|want| ext.eq_ignore_ascii_case(want)));
            if matched {
                out.push(path);
            }
        }
    }
    Ok(())
}

fn push_file(
    root: &Path,
    src: &Path,
    dest_rel: Option<String>,
    out: &mut Vec<PlannedFile>,
) -> Result<(), String> {
    if !src.is_file() {
        return Err(format!("素材文件不存在：{}", src.display()));
    }
    let rel = match dest_rel {
        Some(rel) => {
            validate_rel(&rel)?;
            rel
        }
        None => rel_of(root, src)?,
    };
    out.push(PlannedFile {
        src: src.to_path_buf(),
        rel,
    });
    Ok(())
}

fn validate_rel(rel: &str) -> Result<(), String> {
    if rel.is_empty() {
        return Err("素材相对路径为空".into());
    }
    for part in rel.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err(format!("素材相对路径不合法：{rel}"));
        }
    }
    Ok(())
}

fn rel_of(root: &Path, path: &Path) -> Result<String, String> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| format!("路径不在素材目录内：{}", path.display()))?;
    let text = rel.to_string_lossy().replace('\\', "/");
    validate_rel(&text)?;
    Ok(text)
}

fn resolve_ref(root: &Path, base_dir: &Path, reference: &str) -> Result<PathBuf, String> {
    let trimmed = reference.trim();
    if trimmed.is_empty() {
        return Err("素材中有空的文件引用".into());
    }
    let raw = Path::new(trimmed);
    if raw.is_absolute() {
        if path_within(root, raw) {
            return Ok(raw.to_path_buf());
        }
        return Err(format!("素材引用了所选目录之外的绝对路径：{trimmed}"));
    }
    let joined = normalize_path(&base_dir.join(raw));
    if !path_within(root, &joined) {
        return Err(format!("素材引用的路径超出所选目录：{trimmed}"));
    }
    Ok(joined)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn path_key(path: &Path) -> String {
    normalize_path(path)
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn path_within(root: &Path, path: &Path) -> bool {
    let r = path_key(root);
    let p = path_key(path);
    p == r || p.starts_with(&format!("{r}/"))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push(hi * 16 + lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        atlas_pages, looks_like_spine4_atlas, percent_decode, required_files, sanitize_dir_name,
    };
    use crate::skins::{scan_skin, SkinType};
    use std::fs;
    use std::path::{Path, PathBuf};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "desktoppet-import-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn rels(files: &[super::PlannedFile]) -> Vec<String> {
        files.iter().map(|f| f.rel.clone()).collect()
    }

    #[test]
    fn spine_plan_only_takes_skeleton_atlas_and_pages() {
        let temp = TempDir::new("spine");
        let dir = temp.path();
        fs::create_dir_all(dir.join("sub")).unwrap();
        // 假骨架只需要通过版本探测：头部带 3.8.99 版本串即可
        fs::write(dir.join("sub/hero.skel"), b"x3.8.99x").unwrap();
        fs::write(
            dir.join("sub/hero.atlas"),
            "hero.png\nsize: 64, 64\nformat: RGBA8888\nfilter: Linear, Linear\nrepeat: none\nregion\n  rotate: false\n  xy: 0, 0\n  size: 8, 8\n  orig: 8, 8\n  offset: 0, 0\n",
        )
        .unwrap();
        fs::write(dir.join("sub/hero.png"), b"png").unwrap();
        // 同目录其它角色的素材与无关大文件都不应被复制
        fs::write(dir.join("sub/other.skel"), b"x").unwrap();
        fs::write(dir.join("extra.bin"), b"unused").unwrap();

        let scan = scan_skin(dir).unwrap();
        assert_eq!(scan.skin_type, SkinType::Spine);
        assert_eq!(scan.entry, "sub/hero.skel");
        let files = required_files(dir, &scan).unwrap();
        let mut got = rels(&files);
        got.sort();
        assert_eq!(got, vec!["sub/hero.atlas", "sub/hero.png", "sub/hero.skel"]);
    }

    #[test]
    fn spine_atlas_with_different_stem_is_copied_to_entry_name() {
        let temp = TempDir::new("spine-rename");
        let dir = temp.path();
        fs::write(
            dir.join("body.json"),
            r#"{"skeleton":{"spine":"3.8.99"},"bones":[],"animations":{}}"#,
        )
        .unwrap();
        fs::write(
            dir.join("body_atlas.atlas"),
            "body.png\nsize: 32, 32\nformat: RGBA8888\nfilter: Linear, Linear\nrepeat: none\n",
        )
        .unwrap();
        fs::write(dir.join("body.png"), b"png").unwrap();
        let scan = scan_skin(dir).unwrap();
        let files = required_files(dir, &scan).unwrap();
        let mut got = rels(&files);
        got.sort();
        assert_eq!(got, vec!["body.atlas", "body.json", "body.png"]);
        let atlas = files.iter().find(|f| f.rel == "body.atlas").unwrap();
        assert_eq!(atlas.src, dir.join("body_atlas.atlas"));
    }

    #[test]
    fn live2d_plan_follows_file_references() {
        let temp = TempDir::new("live2d");
        let dir = temp.path();
        fs::create_dir_all(dir.join("tex")).unwrap();
        fs::create_dir_all(dir.join("motions")).unwrap();
        fs::write(
            dir.join("model.model3.json"),
            r#"{
              "FileReferences": {
                "Moc": "model.moc3",
                "Textures": ["tex/texture_00.png"],
                "Physics": "model.physics3.json",
                "Expressions": [{"Name": "angry", "File": "expressions/angry.exp3.json"}],
                "Motions": {"Idle": [{"File": "motions/idle.motion3.json"}]}
              }
            }"#,
        )
        .unwrap();
        fs::create_dir_all(dir.join("expressions")).unwrap();
        for rel in [
            "model.moc3",
            "tex/texture_00.png",
            "model.physics3.json",
            "expressions/angry.exp3.json",
            "motions/idle.motion3.json",
        ] {
            fs::write(dir.join(rel), b"x").unwrap();
        }
        fs::write(dir.join("unused.psd"), b"x").unwrap();

        let scan = scan_skin(dir).unwrap();
        assert_eq!(scan.skin_type, SkinType::Live2d);
        let files = required_files(dir, &scan).unwrap();
        let mut got = rels(&files);
        got.sort();
        assert_eq!(
            got,
            vec![
                "expressions/angry.exp3.json",
                "model.moc3",
                "model.model3.json",
                "model.physics3.json",
                "motions/idle.motion3.json",
                "tex/texture_00.png",
            ]
        );
    }

    #[test]
    fn frames_plan_copies_images_and_sidecar_only() {
        let temp = TempDir::new("frames");
        let dir = temp.path();
        fs::create_dir_all(dir.join("idle")).unwrap();
        fs::write(dir.join("frames.json"), r#"{"fps":12}"#).unwrap();
        fs::write(dir.join("idle/01.png"), b"1").unwrap();
        fs::write(dir.join("idle/02.png"), b"2").unwrap();
        fs::write(dir.join("readme.txt"), b"x").unwrap();
        let scan = scan_skin(dir).unwrap();
        assert_eq!(scan.skin_type, SkinType::Frames);
        let files = required_files(dir, &scan).unwrap();
        let mut got = rels(&files);
        got.sort();
        assert_eq!(got, vec!["frames.json", "idle/01.png", "idle/02.png"]);
    }

    #[test]
    fn atlas_page_and_version_detection() {
        let v4 = "hero.png\nsize:2048,2048\nfilter:Linear,Linear\npma:true\nscale:1.3\nhand\nbounds:0,0,10,10\n";
        let v3 = "hero.png\nsize: 512, 512\nformat: RGBA8888\nfilter: Linear, Linear\nrepeat: none\nhand\n  rotate: false\n  xy: 0, 0\n  size: 10, 10\n";
        assert_eq!(atlas_pages(v4), vec!["hero.png"]);
        assert_eq!(atlas_pages(v3), vec!["hero.png"]);
        assert!(looks_like_spine4_atlas(v4));
        assert!(!looks_like_spine4_atlas(v3));
    }

    #[test]
    fn dir_name_sanitizing() {
        assert_eq!(sanitize_dir_name("大肥鱼"), "大肥鱼");
        assert_eq!(sanitize_dir_name("a:b*c?"), "a_b_c_");
        assert_eq!(sanitize_dir_name(" name. "), "name");
        assert_eq!(sanitize_dir_name("CON"), "skin-CON");
        assert_eq!(sanitize_dir_name("  "), "未命名皮肤");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(
            percent_decode("tex/%E8%B4%B4%E5%9B%BE%201.png"),
            "tex/贴图 1.png"
        );
        assert_eq!(percent_decode("plain.png"), "plain.png");
    }
}
