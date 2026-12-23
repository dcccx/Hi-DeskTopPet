//! 专有渲染运行时管理
//!
//! Spine Runtime 与 Live2D Cubism SDK 都**不能随安装包分发**：
//!
//! - Spine Runtime 许可要求「每个使用本产品的用户都必须自己取得 Spine Editor 许可」
//! - Cubism Web SDK Core 有再分发限制，商用需在 Live2D 官网注册
//!
//! 因此本模块负责：接收用户指定的运行时目录 → 识别格式与版本 → 复制进应用数据目录
//! → 写 manifest 供前端按序加载。详见 docs/07-LICENSING-STRATEGY.md
//!
//! ## 为什么是「包」而不是「目录」
//!
//! 3.8 与 4.x 的官方产物形态完全不同：
//!
//! | | 3.8.75 | 4.3.13 |
//! |---|---|---|
//! | 文件 | `spine-core.js` + `spine-canvas.js`，必须按序 | `dist/iife/spine-canvas.min.js` 单文件自包含 |
//! | 全局 | UMD → `window.spine` | `var spine = (() => …)()` → `window.spine` |
//! | 渲染器 | `spine.canvas.SkeletonRenderer` | `spine.SkeletonRenderer` |
//!
//! 所以导入时就要把「该加载哪些文件、按什么顺序、渲染器挂在哪」固化成 manifest，
//! 前端只读 manifest，不再猜。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};

/// 运行时类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    Spine,
    Live2d,
}

impl RuntimeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RuntimeKind::Spine => "spine",
            RuntimeKind::Live2d => "live2d",
        }
    }

    /// 面向用户的名称，供错误提示与后续 UI 使用
    #[allow(dead_code)]
    pub fn display_name(self) -> &'static str {
        match self {
            RuntimeKind::Spine => "Spine Runtime",
            RuntimeKind::Live2d => "Live2D Cubism Web SDK Core",
        }
    }
}

/// 渲染器挂载位置
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RendererPath {
    /// `spine.canvas.SkeletonRenderer`（3.8）
    Canvas,
    /// `spine.SkeletonRenderer`（4.x）
    Top,
    /// `spine.webgl.SkeletonRenderer`（3.8 WebGL）
    Webgl,
}

/// 运行时包清单，落盘为 `<pack>/manifest.json`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeManifest {
    pub kind: String,
    /// 完整版本，如 "3.8.75"
    pub version: String,
    /// 主版本，3 或 4
    pub major: u32,
    /// 渲染后端
    pub renderer: String,
    /// 需要按序注入的脚本文件名
    pub files: Vec<String>,
    /// 渲染器命名空间位置
    pub namespace: RendererPath,
    /// 脚本是否自包含（单文件即可，无需先加载 core）
    pub self_contained: bool,
    /// 是否随包带了 LICENSE
    pub license_present: bool,
    /// 导入来源的原始目录（仅用于排查）
    pub origin: String,
}

/// 对外暴露的运行时包信息
#[derive(Debug, Clone, Serialize)]
pub struct RuntimePack {
    #[serde(flatten)]
    pub manifest: RuntimeManifest,
    /// 包目录绝对路径；前端用 convertFileSrc 转 URL
    pub dir: String,
    /// 占用字节数
    pub size_bytes: u64,
}

/// 导入结果
#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub pack: RuntimePack,
    /// 非致命提醒（如缺少 LICENSE、版本靠推断）
    pub warnings: Vec<String>,
}

/// 运行时目录名（放在应用数据目录下）
const RUNTIME_DIR: &str = "runtimes";

fn data_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let dir = crate::paths::app_data_dir(app)?;
    fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    Ok(dir)
}

pub fn runtimes_root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let dir = data_dir(app)?.join(RUNTIME_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("创建运行时目录失败: {e}"))?;
    Ok(dir)
}

// ---------------------------------------------------------------------------
// 读取
// ---------------------------------------------------------------------------

/// 列出某个类型下已安装的所有运行时包
pub fn list_packs<R: Runtime>(app: &AppHandle<R>, kind: RuntimeKind) -> Vec<RuntimePack> {
    let Ok(root) = runtimes_root(app) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };

    let prefix = format!("{}-", kind.as_str());
    let mut packs: Vec<RuntimePack> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix))
        })
        .filter_map(|dir| read_pack(&dir).ok())
        .collect();

    // 版本升序，同主版本内按语义比较
    packs.sort_by(|a, b| compare_version(&a.manifest.version, &b.manifest.version));
    packs
}

/// 读取单个包目录的 manifest
fn read_pack(dir: &Path) -> Result<RuntimePack, String> {
    let manifest_path = dir.join("manifest.json");
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("读取 manifest 失败 {}: {e}", manifest_path.display()))?;
    let manifest: RuntimeManifest =
        serde_json::from_str(&text).map_err(|e| format!("解析 manifest 失败: {e}"))?;

    let size_bytes = manifest
        .files
        .iter()
        .filter_map(|f| fs::metadata(dir.join(f)).ok())
        .map(|m| m.len())
        .sum();

    Ok(RuntimePack {
        manifest,
        dir: dir.to_string_lossy().to_string(),
        size_bytes,
    })
}

/// 找到指定主版本中最新的包
pub fn find_by_major<R: Runtime>(
    app: &AppHandle<R>,
    kind: RuntimeKind,
    major: u32,
) -> Option<RuntimePack> {
    list_packs(app, kind)
        .into_iter()
        .rfind(|p| p.manifest.major == major)
}

// ---------------------------------------------------------------------------
// 导入
// ---------------------------------------------------------------------------

/// 导入目录中识别出的运行时
#[derive(Debug)]
struct Detected {
    core: Option<PathBuf>,
    canvas: Option<PathBuf>,
    webgl: Option<PathBuf>,
    /// Spine Editor「导出 → Web」直接产出的 spine-player.js（WebGL 播放器）
    player: Option<PathBuf>,
    license: Option<PathBuf>,
    package_json: Option<PathBuf>,
}

/// 识别用户指定目录里的 Spine 运行时文件
///
/// 支持三种来源布局：
/// 1. 扁平目录：直接放 `spine-core.js` / `spine-canvas.js`
/// 2. npm 包：`node_modules/@esotericsoftware/spine-canvas/dist/iife/spine-canvas.min.js`
/// 3. 官方 GitHub 3.8 分支：`spine-ts/build/spine-core.js`
///
/// 递归查找时限制深度，避免扫进 node_modules 深坑。
fn detect_files(dir: &Path) -> Detected {
    // 用收集器结构代替一长串 &mut 参数，避免 walk 参数表膨胀
    #[derive(Default)]
    struct Found {
        core: Option<PathBuf>,
        canvas: Option<PathBuf>,
        webgl: Option<PathBuf>,
        player: Option<PathBuf>,
        license: Option<PathBuf>,
        package_json: Option<PathBuf>,
    }

    fn walk(dir: &Path, depth: usize, out: &mut Found) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // 跳过明显的无关目录；iife 正是我们要的，不能跳
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if depth > 0 && matches!(name, "src" | "types" | "esm" | "__tests__") {
                    continue;
                }
                walk(&path, depth + 1, out);
                continue;
            }

            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_lowercase();
            if lower.ends_with(".map") {
                continue;
            }
            if lower == "license" || lower == "license.txt" {
                out.license.get_or_insert(path);
                continue;
            }
            if lower == "package.json" {
                // 取层级最浅的那个
                if out.package_json.is_none() {
                    out.package_json = Some(path);
                }
                continue;
            }
            if !lower.ends_with(".js") && !lower.ends_with(".mjs") {
                continue;
            }

            // .min.js 优先于普通 .js（体积小、无 sourcemap 注释）
            let is_min = lower.contains(".min.");

            let pick = |slot: &mut Option<PathBuf>| {
                let better = match slot {
                    None => true,
                    Some(existing) => {
                        let existing_min = existing
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.to_lowercase().contains(".min."));
                        is_min && !existing_min
                    }
                };
                if better {
                    *slot = Some(path.clone());
                }
            };

            if lower.contains("spine-core") {
                pick(&mut out.core);
            } else if lower.contains("spine-canvas") {
                pick(&mut out.canvas);
            } else if lower.contains("spine-webgl") {
                pick(&mut out.webgl);
            } else if lower.contains("spine-player") {
                pick(&mut out.player);
            }
        }
    }

    let mut found = Found::default();
    walk(dir, 0, &mut found);
    Detected {
        core: found.core,
        canvas: found.canvas,
        webgl: found.webgl,
        player: found.player,
        license: found.license,
        package_json: found.package_json,
    }
}

/// 判断脚本是否自包含（4.x 的 esbuild IIFE bundle，core 已打进去）
fn is_self_contained(path: &Path) -> bool {
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    // 3.x 的 canvas 脚本会写 `spine.canvas = {}`，依赖外部 core
    let binds_canvas_ns = text.contains("spine.canvas");
    // 4.x IIFE 是 `var spine = (() => {…})()`，自成一界
    let var_spine = text
        .lines()
        .take(3)
        .any(|l| l.starts_with("var spine") || l.contains(";var spine="));
    var_spine && !binds_canvas_ns
}

/// 从 JS 文本中提取形如 `3.8.75` 的版本号
fn extract_version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        let mut dots = 0;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
            if bytes[i] == b'.' {
                dots += 1;
            }
            i += 1;
        }
        let candidate = &text[start..i];
        if dots == 2 && candidate.len() <= 10 && candidate.ends_with(|c: char| c.is_ascii_digit()) {
            if let Some(major) = candidate
                .split('.')
                .next()
                .and_then(|m| m.parse::<u32>().ok())
            {
                if major == 3 || major == 4 {
                    return Some(candidate.to_string());
                }
            }
        }
    }
    None
}

/// 从 package.json 读版本号
fn version_from_package_json(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let name = v.get("name").and_then(|n| n.as_str()).unwrap_or("");
    if !name.contains("spine") {
        return None;
    }
    v.get("version").and_then(|s| s.as_str()).map(String::from)
}

/// 目录识别结果
#[derive(Debug)]
struct Analyzed {
    /// files 此时为空，复制完成后再填
    manifest: RuntimeManifest,
    /// 按加载顺序排列的源文件
    sources: Vec<PathBuf>,
    license: Option<PathBuf>,
    warnings: Vec<String>,
}

/// 识别目录中的 Spine 运行时（不落盘，便于单测）
fn analyze_spine_dir(src: &Path) -> Result<Analyzed, String> {
    if !src.is_dir() {
        return Err(format!("目录不存在: {}", src.display()));
    }

    let detected = detect_files(src);
    let mut warnings = Vec::new();

    // 优先 canvas，其次 webgl
    let (renderer_path, renderer_file, renderer_name) = if let Some(p) = detected.canvas.clone() {
        ("canvas", p, "spine-canvas")
    } else if let Some(p) = detected.webgl.clone() {
        ("webgl", p, "spine-webgl")
    } else if detected.player.is_some() {
        // Spine Editor「导出 → Web」给的是 spine-player.js，那是 WebGL 播放器，
        // 与本应用的 Canvas 2D 渲染路径不兼容。这个包最容易让用户误以为可以直接用。
        return Err(
            "这是 Spine Editor「导出 → Web」的播放器包（spine-player.js），\n\
             它内部是 WebGL 渲染器，本应用当前使用 Canvas 2D 渲染，无法直接复用。\n\
             请改用 npm 包 @esotericsoftware/spine-canvas 里的运行时：\n\
             node_modules/@esotericsoftware/spine-canvas/dist/iife/spine-canvas.min.js\n\
             （同一目录下的 package.json 请一并带上，用于识别版本）\n\
             素材本身（.json/.skel/.atlas/.png）不受影响，可以单独导入。"
                .into(),
        );
    } else {
        return Err("目录中未找到 spine-canvas.js 或 spine-webgl.js。\n\
             请指向 Spine 官方发布包解压后的目录，或 npm 包的 dist/iife 目录。"
            .into());
    };

    let self_contained = is_self_contained(&renderer_file);

    // 版本：优先从 core 提取，其次渲染器脚本，最后 package.json
    let mut version = detected
        .core
        .as_ref()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|t| extract_version(&t));

    if version.is_none() {
        version = fs::read_to_string(&renderer_file)
            .ok()
            .and_then(|t| extract_version(&t));
    }
    if version.is_none() {
        let pkg = detected
            .package_json
            .clone()
            .or_else(|| find_upward_package_json(src));
        if let Some(pkg) = pkg {
            version = version_from_package_json(&pkg);
            if version.is_some() {
                warnings.push("版本号取自 package.json（脚本内无版本串）".into());
            }
        }
    }

    let version = version.ok_or_else(|| {
        "无法从脚本或 package.json 确定运行时版本。\
         若为 4.x 压缩版，请把同一 npm 包目录下的 package.json 一起放入。"
            .to_string()
    })?;

    let major: u32 = version
        .split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .ok_or_else(|| format!("版本号格式异常: {version}"))?;

    // 命名空间：3.8 挂 spine.canvas / spine.webgl，4.x 挂 spine 顶层
    let namespace = match (major, renderer_path) {
        (3, "webgl") => RendererPath::Webgl,
        (3, _) => RendererPath::Canvas,
        _ => RendererPath::Top,
    };

    // 组装文件清单（按加载顺序）
    let mut sources: Vec<PathBuf> = Vec::new();
    if !self_contained {
        let core = detected.core.clone().ok_or_else(|| {
            format!(
                "{renderer_name} 不是自包含版本，需要同目录的 spine-core.js。\
                 请把 core 与渲染器放在一起后重试。"
            )
        })?;
        sources.push(core);
    }
    sources.push(renderer_file);

    if detected.license.is_none() {
        warnings.push(
            "目录中未找到 LICENSE 文件。Spine 许可要求在分发时附带该声明，\
             建议从官方发布包中一并复制。"
                .into(),
        );
    }

    Ok(Analyzed {
        manifest: RuntimeManifest {
            kind: RuntimeKind::Spine.as_str().to_string(),
            version,
            major,
            renderer: renderer_path.to_string(),
            files: Vec::new(),
            namespace,
            self_contained,
            license_present: false,
            origin: String::new(),
        },
        sources,
        license: detected.license,
        warnings,
    })
}

/// 导入 Spine 运行时
pub fn import_spine<R: Runtime>(app: &AppHandle<R>, src: &Path) -> Result<ImportResult, String> {
    let analyzed = analyze_spine_dir(src)?;
    let Analyzed {
        mut manifest,
        sources,
        license,
        warnings,
    } = analyzed;

    // 落到 runtimes/spine-<version>/
    let root = runtimes_root(app)?;
    let pack_dir = root.join(format!("spine-{}", manifest.version));
    if pack_dir.exists() {
        fs::remove_dir_all(&pack_dir).map_err(|e| format!("清理旧包失败: {e}"))?;
    }
    fs::create_dir_all(&pack_dir).map_err(|e| format!("创建包目录失败: {e}"))?;

    let mut files = Vec::new();
    for src_file in &sources {
        let name = src_file
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("文件名异常")?
            .to_string();
        fs::copy(src_file, pack_dir.join(&name)).map_err(|e| format!("复制 {name} 失败: {e}"))?;
        files.push(name);
    }

    // LICENSE 必须随包保留（许可要求）
    manifest.license_present = license
        .as_ref()
        .and_then(|lic| fs::copy(lic, pack_dir.join("LICENSE")).ok())
        .is_some();
    manifest.files = files;
    manifest.origin = src.to_string_lossy().to_string();

    let json = serde_json::to_string_pretty(&manifest).map_err(|e| format!("序列化失败: {e}"))?;
    fs::write(pack_dir.join("manifest.json"), json)
        .map_err(|e| format!("写入 manifest 失败: {e}"))?;

    let pack = read_pack(&pack_dir)?;
    Ok(ImportResult { pack, warnings })
}

/// 向上查找 package.json（用户可能只指了 dist/iife）
fn find_upward_package_json(start: &Path) -> Option<PathBuf> {
    let mut cur: Option<&Path> = Some(start);
    for _ in 0..4 {
        let dir = cur?;
        let candidate = dir.join("package.json");
        if candidate.is_file() {
            return Some(candidate);
        }
        cur = dir.parent();
    }
    None
}

/// 删除一个运行时包
pub fn remove_pack<R: Runtime>(
    app: &AppHandle<R>,
    kind: RuntimeKind,
    version: &str,
) -> Result<(), String> {
    // 版本串直接拼路径前先做校验，避免路径穿越
    if version.is_empty()
        || !version
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == '-' || c.is_ascii_alphabetic())
    {
        return Err(format!("非法版本号: {version}"));
    }
    let dir = runtimes_root(app)?.join(format!("{}-{}", kind.as_str(), version));
    if !dir.is_dir() {
        return Err(format!("未找到运行时包: {version}"));
    }
    fs::remove_dir_all(&dir).map_err(|e| format!("删除失败: {e}"))
}

/// 版本比较（按数字段）
fn compare_version(a: &str, b: &str) -> std::cmp::Ordering {
    let pa: Vec<u64> = a.split('.').filter_map(|s| s.parse().ok()).collect();
    let pb: Vec<u64> = b.split('.').filter_map(|s| s.parse().ok()).collect();
    pa.cmp(&pb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing() {
        assert_eq!(extract_version("var x = '3.8.75';"), Some("3.8.75".into()));
        assert_eq!(extract_version("no version here"), None);
        assert_eq!(extract_version("1.0.0 and 4.3.13"), Some("4.3.13".into()));
    }

    /// 造一个临时目录，测试结束前由调用方清理
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dp-rt-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detect_spine38_pair() {
        let dir = temp_dir("s38");
        fs::write(
            dir.join("spine-core.js"),
            "var spine={};spine.version='3.8.75';",
        )
        .unwrap();
        fs::write(
            dir.join("spine-canvas.js"),
            "(function(){})(spine||(spine={}));spine.canvas.SkeletonRenderer=function(){};",
        )
        .unwrap();
        fs::write(dir.join("LICENSE"), "spine license").unwrap();

        let a = analyze_spine_dir(&dir).unwrap();
        assert_eq!(a.manifest.major, 3);
        assert_eq!(a.manifest.version, "3.8.75");
        assert_eq!(a.manifest.namespace, RendererPath::Canvas);
        assert!(
            !a.manifest.self_contained,
            "3.8 的 canvas 依赖 core，不是自包含"
        );
        assert_eq!(a.sources.len(), 2, "必须先 core 后 canvas");
        assert_eq!(
            a.sources[0].file_name().unwrap().to_str().unwrap(),
            "spine-core.js"
        );
        assert!(a.license.is_some());
        assert!(a.warnings.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_spine4_iife_single_file() {
        let dir = temp_dir("s43");
        // 4.3 的 iife 产物：单文件自包含，脚本内没有版本串
        fs::write(
            dir.join("spine-canvas.min.js"),
            "\"use strict\";var spine=(()=>{var a=1;return{SkeletonRenderer:a}})();",
        )
        .unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"name":"@esotericsoftware/spine-canvas","version":"4.3.13"}"#,
        )
        .unwrap();

        let a = analyze_spine_dir(&dir).unwrap();
        assert_eq!(a.manifest.major, 4);
        assert_eq!(a.manifest.version, "4.3.13", "版本应回退到 package.json");
        assert_eq!(a.manifest.namespace, RendererPath::Top, "4.x 渲染器挂顶层");
        assert!(a.manifest.self_contained, "4.x iife 单文件已内联 core");
        assert_eq!(a.sources.len(), 1, "自包含时只加载一个文件");
        // 缺 LICENSE 应给出提醒而不是失败
        assert!(a.warnings.iter().any(|w| w.contains("LICENSE")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_spine40_iife_single_file() {
        let dir = temp_dir("s40");
        // 4.0 的 iife 与 4.3 同形态：单文件自包含、脚本内无版本串。
        // 但它的运行期 API 更接近 3.8（setToSetupPose、无 Physics 枚举），
        // 所以前端按能力探测而非版本号分派。
        fs::write(
            dir.join("spine-canvas.min.js"),
            "\"use strict\";var spine=(()=>{var a=1;return{SkeletonRenderer:a,MeshAttachment:a}})();",
        )
        .unwrap();
        fs::write(
            dir.join("package.json"),
            r#"{"name":"@esotericsoftware/spine-canvas","version":"4.0.31"}"#,
        )
        .unwrap();
        fs::write(dir.join("LICENSE"), "spine license 2019").unwrap();

        let a = analyze_spine_dir(&dir).unwrap();
        assert_eq!(a.manifest.major, 4);
        assert_eq!(a.manifest.version, "4.0.31");
        assert_eq!(a.manifest.namespace, RendererPath::Top);
        assert!(a.manifest.self_contained);
        assert_eq!(a.sources.len(), 1);
        assert!(a.license.is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reject_spine_player_export() {
        let dir = temp_dir("player");
        // Spine Editor「导出 → Web」的产物：spine-player.js 是 WebGL 播放器
        fs::write(
            dir.join("spine-player.js"),
            "var spine=(()=>{return{SpinePlayer:1,SkeletonRenderer:1}})();",
        )
        .unwrap();
        fs::write(dir.join("main.js"), "new spine.SpinePlayer(...)").unwrap();

        let err = analyze_spine_dir(&dir).unwrap_err();
        // 必须明确指向替代方案，而不是笼统说「没找到」
        assert!(err.contains("WebGL"), "应说明是 WebGL 播放器: {err}");
        assert!(err.contains("spine-canvas"), "应给出可用的替代包: {err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reject_dir_without_renderer() {
        let dir = temp_dir("empty");
        fs::write(dir.join("readme.txt"), "nothing here").unwrap();
        let err = analyze_spine_dir(&dir).unwrap_err();
        assert!(err.contains("spine-canvas"), "错误信息应指出缺什么: {err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ordering() {
        assert_eq!(
            compare_version("3.8.75", "4.3.13"),
            std::cmp::Ordering::Less
        );
        assert_eq!(compare_version("4.3.9", "4.3.13"), std::cmp::Ordering::Less);
    }
}
