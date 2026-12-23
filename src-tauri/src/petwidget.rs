//! `.petwidget` 包格式：清单模型、校验、解包落地
//!
//! 规格见 `docs/11-WIDGET-PLATFORM.md` §10。这个模块只做**纯逻辑 + 文件落地**，
//! Tauri 命令在 `commands/petwidget.rs`。
//!
//! 三条设计底线：
//!
//! 1. **包里没有任何可执行代码**。清单是声明式的，`view` 只支持 `fields` / `text`
//!    两种排布，取值只支持点号路径。`template.html` 首版只存不渲染（见 `install` 注释）。
//! 2. **校验宁可错杀**。`schema` 不符、`hosts` 与 `url` 域名不一致、缩略图不是
//!    256×160、包里有第四个文件 —— 全部拒绝并给出具体原因，不做「猜你想干什么」。
//! 3. **不信任包内任何路径**。解包只按白名单里的三个固定文件名取字节，从不按
//!    包内路径写盘，所以 `../` 与符号链接在 `zipread` 拦一道、在这里天然不成立。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Runtime};

use crate::zipread::{self, Archive};

/* -------------------------------------------------------------------------- */
/* 常量                                                                        */
/* -------------------------------------------------------------------------- */

/// 清单格式版本。不认识的版本直接拒绝，不做兼容猜测。
pub const SCHEMA_VERSION: u32 = 1;
/// 包体上限（字节）
pub const MAX_PACKAGE_BYTES: u64 = 2 * 1024 * 1024;
/// 缩略图必须正好这个尺寸（库卡片是 16:10 的格子）
pub const THUMB_W: u32 = 256;
pub const THUMB_H: u32 = 160;
/// 刷新间隔下限 / 上限（秒）
pub const MIN_REFRESH: u32 = 30;
pub const MAX_REFRESH: u32 = 86_400;
/// 默认刷新间隔（秒）
pub const DEFAULT_REFRESH: u32 = 300;

/// 包里允许出现的文件名（严格白名单，多一个都不收）
pub const ALLOWED_FILES: [&str; 3] = ["widget.json", "thumbnail.png", "template.html"];

pub const FILE_MANIFEST: &str = "widget.json";
pub const FILE_THUMB: &str = "thumbnail.png";
pub const FILE_TEMPLATE: &str = "template.html";

/* -------------------------------------------------------------------------- */
/* 清单模型                                                                    */
/* -------------------------------------------------------------------------- */

fn default_refresh() -> u32 {
    DEFAULT_REFRESH
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    pub size: Size,
    /// 内容随窗口拉伸的适配方式（组件制作方声明，见 docs/11 §4）：
    /// `scale`（缺省）= 整张设计稿等比缩放；`responsive` = 字号/间距随窗口重排
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<String>,
    #[serde(default = "default_refresh")]
    pub refresh: u32,
    #[serde(default)]
    pub data: Vec<DataSpec>,
    pub view: View,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataSpec {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub params: BTreeMap<String, Param>,
    #[serde(default)]
    pub pick: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Param {
    /// 目前只记录不校验（全部按字符串处理），留着给将来的数字/枚举
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub default: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub fields: Vec<FieldRow>,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRow {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub align: Option<String>,
}

/* -------------------------------------------------------------------------- */
/* 校验                                                                        */
/* -------------------------------------------------------------------------- */

/// 校验通过、已经解出字节的包
#[derive(Debug)]
pub struct Bundle {
    pub manifest: Manifest,
    pub thumbnail: Vec<u8>,
    pub template: Option<Vec<u8>>,
    /// 清单原文（存进库，避免每次读盘再序列化一遍）
    pub manifest_json: String,
}

fn errs(list: Vec<String>) -> String {
    // 一次把问题列全：作者改包时最烦「修一个报一个」
    list.join("\n")
}

/// 校验 zip 结构并解出三个文件
pub fn inspect(archive: &Archive) -> Result<Bundle, String> {
    if archive.total_uncompressed() > zipread::MAX_TOTAL_BYTES {
        return Err(format!(
            "包解压后 {} KB，超过上限 {} KB",
            archive.total_uncompressed() / 1024,
            zipread::MAX_TOTAL_BYTES / 1024
        ));
    }

    // 允许「整个文件夹打进去」这一种情况：包里只有一层同名前缀，且它下面才是
    // widget.json。作者用资源管理器「发送到 zip」很容易多套一层，为此拒包太苛刻。
    let prefix = detect_prefix(archive);
    let name_of = |base: &str| match &prefix {
        Some(p) => format!("{p}{base}"),
        None => base.to_string(),
    };

    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in archive.entries() {
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            problems.push(format!("包内不允许符号链接：{}", entry.name));
            continue;
        }
        if !zipread::is_safe_relative(&entry.name) {
            problems.push(format!("包内路径不安全：{}", entry.name));
            continue;
        }
        let base = match &prefix {
            Some(p) => match entry.name.strip_prefix(p.as_str()) {
                Some(rest) => rest.to_string(),
                None => {
                    problems.push(format!("包内有多余目录：{}", entry.name));
                    continue;
                }
            },
            None => entry.name.clone(),
        };
        if !ALLOWED_FILES.contains(&base.as_str()) {
            problems.push(format!(
                "包里有多余文件：{base}（首版只允许 {}）",
                ALLOWED_FILES.join(" / ")
            ));
            continue;
        }
        if !seen.insert(base.clone()) {
            problems.push(format!("包里有重复文件：{base}"));
        }
    }

    if !problems.is_empty() {
        return Err(errs(problems));
    }

    // 先看「在不在」再读：直接 read 失败会把「压缩流损坏」也报成「缺少文件」
    let manifest_name = name_of(FILE_MANIFEST);
    if archive.get(&manifest_name).is_none() {
        return Err(format!("包里缺少 {FILE_MANIFEST}（应放在 zip 根目录）"));
    }
    let manifest_raw = archive.read(&manifest_name)?;
    let manifest_text =
        String::from_utf8(manifest_raw).map_err(|_| format!("{FILE_MANIFEST} 不是 UTF-8"))?;
    let manifest: Manifest = serde_json::from_str(&manifest_text)
        .map_err(|e| format!("{FILE_MANIFEST} 解析失败：{e}"))?;

    let mut problems = validate_manifest(&manifest);
    if !problems.is_empty() {
        return Err(errs(problems));
    }

    let thumb_name = name_of(FILE_THUMB);
    if archive.get(&thumb_name).is_none() {
        return Err(format!(
            "包里缺少 {FILE_THUMB}（{THUMB_W}×{THUMB_H} 的 PNG）"
        ));
    }
    let thumbnail = archive.read(&thumb_name)?;
    if let Err(e) = check_thumbnail(&thumbnail) {
        problems.push(e);
    }

    let template = match archive.read(&name_of(FILE_TEMPLATE)) {
        Ok(bytes) => {
            if let Err(e) = check_template(&bytes) {
                problems.push(e);
            }
            Some(bytes)
        }
        Err(_) => None,
    };

    if !problems.is_empty() {
        return Err(errs(problems));
    }

    // 先序列化再移动 manifest：作者看到的清单是「规范化后的」，与库里存的一致
    let manifest_json = serde_json::to_string(&manifest).map_err(|e| e.to_string())?;
    Ok(Bundle {
        manifest,
        thumbnail,
        template,
        manifest_json,
    })
}

/// 探测「整个文件夹被打包」的单层前缀
fn detect_prefix(archive: &Archive) -> Option<String> {
    if archive.get(FILE_MANIFEST).is_some() {
        return None;
    }
    let first = archive
        .entries()
        .iter()
        .map(|e| e.name.as_str())
        .find(|n| n.contains('/'))?;
    let prefix = &first[..first.find('/')? + 1];
    let has_manifest = archive.get(&format!("{prefix}{FILE_MANIFEST}")).is_some();
    if !has_manifest {
        return None;
    }
    // 所有非目录条目都必须在这个前缀下，否则视为混合结构
    let clean = archive
        .entries()
        .iter()
        .filter(|e| !e.is_dir())
        .all(|e| e.name.starts_with(prefix));
    if clean {
        Some(prefix.to_string())
    } else {
        None
    }
}

/// 清单语义校验（不碰字节，纯看字段）
pub fn validate_manifest(m: &Manifest) -> Vec<String> {
    let mut problems = Vec::new();

    if m.schema != SCHEMA_VERSION {
        problems.push(format!(
            "schema 是 {}，本版只认 {SCHEMA_VERSION}（请确认包版本与客户端版本）",
            m.schema
        ));
    }
    if let Err(e) = validate_id(&m.id) {
        problems.push(format!("id「{}」不合法：{e}", m.id));
    }
    if m.name.trim().is_empty() || m.name.chars().count() > 40 {
        problems.push("name 不能为空、且不超过 40 个字符".to_string());
    }
    if !is_version(&m.version) {
        problems.push(format!("version「{}」不是版本号（形如 1.0.0）", m.version));
    }
    if let Some(author) = &m.author {
        if author.chars().count() > 60 {
            problems.push("author 不超过 60 个字符".to_string());
        }
    }
    if let Some(desc) = &m.description {
        if desc.chars().count() > 200 {
            problems.push("description 不超过 200 个字符".to_string());
        }
    }
    if let Some(home) = &m.homepage {
        if !home.starts_with("https://") || home.chars().count() > 200 {
            problems.push("homepage 必须是 https 链接且不超过 200 字符".to_string());
        }
    }

    // 尺寸：卡片是固定尺寸窗口，太小装不下字、太大挡桌面
    if !(m.size.w.is_finite() && m.size.h.is_finite()) {
        problems.push("size.w / size.h 必须是数字".to_string());
    } else if !(120.0..=800.0).contains(&m.size.w) || !(60.0..=600.0).contains(&m.size.h) {
        problems.push(format!(
            "窗口尺寸 {}×{} 超出范围（宽 120–800，高 60–600）",
            m.size.w, m.size.h
        ));
    }

    if let Some(fit) = &m.fit {
        if fit != "scale" && fit != "responsive" {
            problems.push(format!(
                "fit「{fit}」不支持：只能是 scale（整体等比缩放，缺省）或 responsive（响应式重排）"
            ));
        }
    }

    if m.refresh < MIN_REFRESH || m.refresh > MAX_REFRESH {
        problems.push(format!(
            "refresh 是 {} 秒，必须在 {MIN_REFRESH}–{MAX_REFRESH} 之间（太频繁会拖垮数据源，太慢不像实时数据）",
            m.refresh
        ));
    }

    if m.data.len() > 6 {
        problems.push("data 最多 6 个数据源".to_string());
    }
    let mut data_ids = BTreeSet::new();
    let mut all_pick_keys = BTreeSet::new();
    for (i, spec) in m.data.iter().enumerate() {
        let at = format!("data[{i}]（{}）", spec.id);
        if !is_slug(&spec.id, 1, 24) {
            problems.push(format!("{at}：id 只能用 a-z 0-9 _ -"));
        }
        if !data_ids.insert(spec.id.as_str()) {
            problems.push(format!("{at}：id 重复"));
        }

        let url = match parse_https(&spec.url) {
            Ok(u) => Some(u),
            Err(e) => {
                problems.push(format!("{at}：url 不合法 —— {e}"));
                None
            }
        };

        if spec.url.chars().count() > 512 {
            problems.push(format!("{at}：url 不超过 512 字符"));
        }

        // hosts 必须**正好**等于 url 的域名：多余的 host 等于多余的权限，
        // 少了则请求必然被自己的白名单拦掉 —— 两种都当场说清
        if spec.hosts.is_empty() {
            problems.push(format!("{at}：hosts 不能为空（写 url 的域名）"));
        } else if let Some(url) = &url {
            let declared: BTreeSet<String> = spec.hosts.iter().map(|h| h.to_lowercase()).collect();
            if declared.len() != 1 || !declared.contains(&url.host) {
                problems.push(format!(
                    "{at}：hosts 必须与 url 的域名一致 —— url 是 {}，hosts 写的是 [{}]",
                    url.host,
                    spec.hosts.join(", ")
                ));
            }
        }

        if spec.params.len() > 8 {
            problems.push(format!("{at}：params 最多 8 个"));
        }
        for (key, param) in &spec.params {
            if !is_slug(key, 1, 24) {
                problems.push(format!("{at}：参数名「{key}」只能用 a-z 0-9 _ -"));
            }
            if let Some(default) = &param.default {
                if default.chars().count() > 64 {
                    problems.push(format!("{at}：参数「{key}」的默认值不超过 64 字符"));
                }
            }
        }

        // url 里的占位符必须都声明过；且占位符只能出现在路径/查询里（域名段出现
        // 占位符等于允许改域名，直接拒）
        match placeholder_names(&spec.url) {
            Ok(names) => {
                for name in names {
                    if !spec.params.contains_key(&name) {
                        problems.push(format!(
                            "{at}：url 里的 {{{{{name}}}}} 没有在 params 里声明"
                        ));
                    }
                }
            }
            Err(e) => problems.push(format!("{at}：url 占位符语法错误 —— {e}")),
        }

        if spec.pick.is_empty() {
            problems.push(format!("{at}：pick 不能为空（至少取一个字段）"));
        }
        if spec.pick.len() > 12 {
            problems.push(format!("{at}：pick 最多 12 个字段"));
        }
        for (key, path) in &spec.pick {
            if !is_slug(key, 1, 24) {
                problems.push(format!("{at}：pick 的键「{key}」只能用 a-z 0-9 _ -"));
            }
            if path.chars().count() > 128 {
                problems.push(format!("{at}：pick「{key}」的路径不超过 128 字符"));
            }
            if let Err(e) = parse_pick_path(path) {
                problems.push(format!("{at}：pick「{key}」路径不合法 —— {e}"));
            }
            all_pick_keys.insert(key.as_str());
        }
    }

    // view：只认 fields / text
    match m.view.kind.as_str() {
        "fields" => {
            if m.view.fields.is_empty() {
                problems.push("view.type 是 fields，但 fields 是空的".to_string());
            }
            if m.view.fields.len() > 6 {
                problems.push("view.fields 最多 6 行".to_string());
            }
            for (i, row) in m.view.fields.iter().enumerate() {
                if row.label.trim().is_empty() || row.label.chars().count() > 12 {
                    problems.push(format!(
                        "view.fields[{i}]：label 不能为空、且不超过 12 字符"
                    ));
                }
                if row.value.chars().count() > 80 {
                    problems.push(format!("view.fields[{i}]：value 不超过 80 字符"));
                }
                if let Some(align) = &row.align {
                    if align != "left" && align != "right" {
                        problems.push(format!("view.fields[{i}]：align 只能是 left 或 right"));
                    }
                }
            }
            if !m.view.text.is_none() {
                problems.push("view.type 是 fields 时不要写 text".to_string());
            }
        }
        "text" => {
            match &m.view.text {
                Some(text) if !text.trim().is_empty() => {
                    if text.chars().count() > 300 {
                        problems.push("view.text 不超过 300 字符".to_string());
                    }
                }
                _ => problems.push("view.type 是 text，但 text 是空的".to_string()),
            }
            if !m.view.fields.is_empty() {
                problems.push("view.type 是 text 时不要写 fields".to_string());
            }
        }
        other => problems.push(format!("view.type 只能是 fields 或 text，收到「{other}」")),
    }

    if let Some(title) = &m.view.title {
        if title.chars().count() > 60 {
            problems.push("view.title 不超过 60 字符".to_string());
        }
        if let Err(e) = placeholder_names(title) {
            problems.push(format!("view.title 占位符语法错误 —— {e}"));
        }
    }
    for (i, row) in m.view.fields.iter().enumerate() {
        if let Err(e) = placeholder_names(&row.value) {
            problems.push(format!("view.fields[{i}].value 占位符语法错误 —— {e}"));
        }
    }
    if let Some(text) = &m.view.text {
        if let Err(e) = placeholder_names(text) {
            problems.push(format!("view.text 占位符语法错误 —— {e}"));
        }
    }

    // 视图里引用的字段必须真的取得到：`{{name}}` 特指清单的 name，其余必须是 pick 的键
    let mut view_texts: Vec<String> = Vec::new();
    if let Some(title) = &m.view.title {
        view_texts.push(title.clone());
    }
    for row in &m.view.fields {
        view_texts.push(row.value.clone());
    }
    if let Some(text) = &m.view.text {
        view_texts.push(text.clone());
    }
    for text in view_texts {
        if let Ok(names) = placeholder_names(&text) {
            for name in names {
                if name != "name" && !all_pick_keys.contains(name.as_str()) {
                    problems.push(format!(
                        "视图引用了 {{{{{name}}}}}，但没有任何 data.pick 取这个字段"
                    ));
                }
            }
        }
    }

    problems
}

fn is_version(v: &str) -> bool {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return false;
    }
    parts
        .iter()
        .all(|p| !p.is_empty() && p.len() <= 6 && p.chars().all(|c| c.is_ascii_digit()))
}

fn is_slug(s: &str, min: usize, max: usize) -> bool {
    let n = s.chars().count();
    n >= min
        && n <= max
        // 允许大写：JSON 里 `lastPrice` 这种驼峰字段很常见，强制作者改成
        // 小写等于凭空造一条规矩（id 与文件名另有更严的判据）
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !s.starts_with(['_', '-'])
        && !s.ends_with(['_', '-'])
}

/// 秒级时间戳（`installed_at` 用）
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 反域名 id：至少两段，只允许 `a-z 0-9 . _ -`
pub fn validate_id(id: &str) -> Result<(), String> {
    let n = id.chars().count();
    if !(3..=64).contains(&n) {
        return Err("长度需在 3–64 之间".to_string());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return Err("只能用小写字母、数字与 . _ -".to_string());
    }
    if id.contains("..") {
        return Err("不能有连续的点".to_string());
    }
    if id.starts_with(['.', '_', '-']) || id.ends_with(['.', '_', '-']) {
        return Err("首尾不能是 . _ -".to_string());
    }
    let segments: Vec<&str> = id.split('.').collect();
    if segments.len() < 2 {
        return Err("至少两段（反域名写法，如 com.example.crypto）".to_string());
    }
    if segments.iter().any(|s| s.is_empty()) {
        return Err("有点号分隔出空段".to_string());
    }
    Ok(())
}

/// 解析出的 https 地址（只保留请求要用的部分）
#[derive(Debug, Clone, PartialEq)]
pub struct HttpsUrl {
    pub host: String,
    /// 以 `/` 开头的路径 + 查询串
    pub path: String,
}

/// 只认 `https://<host>/<path>`：无端口、无 userinfo、无片段
pub fn parse_https(url: &str) -> Result<HttpsUrl, String> {
    if !url.starts_with("https://") {
        return Err("必须以 https:// 开头（不支持 http 与其它协议）".to_string());
    }
    let rest = &url["https://".len()..];
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..cut];
    if authority.is_empty() {
        return Err("缺少域名".to_string());
    }
    if authority.contains('@') {
        return Err("不能带 user:pass@".to_string());
    }
    if authority.contains(':') {
        return Err("不能带端口（只走 443）".to_string());
    }
    if authority.contains('{') || authority.contains('}') {
        return Err("域名里不能有占位符".to_string());
    }
    let host = authority.to_lowercase();
    if !host.contains('.') {
        return Err(format!("「{host}」不像域名"));
    }
    if host.starts_with('.') || host.ends_with('.') || host.starts_with('-') || host.ends_with('-')
    {
        return Err("域名首尾不能是点或连字符".to_string());
    }
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return Err("域名只能是字母、数字、点与连字符".to_string());
    }

    let tail = &rest[cut..];
    if tail.contains('#') {
        return Err("不能带 #片段".to_string());
    }
    // 路径与查询里只能是可见 ASCII：空格会截断请求行，CR/LF 更是直接能往请求头里
    // 插一行（HTTP 请求拆分）。参数值走百分号编码，这里管的是清单原文。
    if !tail.chars().all(|c| ('!'..='~').contains(&c)) {
        return Err("路径 / 查询里只能有可见 ASCII（空格与中文请用参数占位符）".to_string());
    }
    let path = if tail.is_empty() {
        "/".to_string()
    } else if tail.starts_with('/') {
        tail.to_string()
    } else {
        format!("/{tail}")
    };
    Ok(HttpsUrl { host, path })
}

/// 取出 `{{name}}` 里的 name；语法错误（未闭合、空名）直接报错
pub fn placeholder_names(text: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        let after = &rest[open + 2..];
        let close = after
            .find("}}")
            .ok_or_else(|| "有 {{ 没有配对的 }}".to_string())?;
        let name = &after[..close];
        if name.is_empty() || name.len() > 24 || !is_slug(name, 1, 24) {
            return Err(format!("占位符 {{{{{name}}}}} 的名字只能用 a-z 0-9 _ -"));
        }
        names.push(name.to_string());
        rest = &after[close + 2..];
    }
    // 反过来也得查：有 `}}` 但没有 `{{`
    if rest.contains("}}") {
        return Err("有 }} 没有配对的 {{".to_string());
    }
    Ok(names)
}

/* -------------------------------------------------------------------------- */
/* pick 路径                                                                   */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq)]
pub enum Seg {
    Key(String),
    Index(usize),
}

/// `data.last` / `data[0].price` / `[0]`
pub fn parse_pick_path(path: &str) -> Result<Vec<Seg>, String> {
    if path.trim().is_empty() {
        return Err("路径是空的".to_string());
    }
    let mut segs = Vec::new();
    for part in path.split('.') {
        if part.is_empty() {
            return Err("有连续的点".to_string());
        }
        let (key, mut rest) = match part.find('[') {
            Some(at) => (&part[..at], &part[at..]),
            None => (part, ""),
        };
        if key.is_empty() {
            // `[0]` 这种根数组下标
            if rest.is_empty() {
                return Err("空段".to_string());
            }
        } else {
            if !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(format!("「{key}」不是合法字段名"));
            }
            segs.push(Seg::Key(key.to_string()));
        }
        while !rest.is_empty() {
            let inner = rest
                .strip_prefix('[')
                .ok_or_else(|| format!("「{rest}」应以 [n] 开头"))?;
            let close = inner
                .find(']')
                .ok_or_else(|| "[ 没有配对的 ]".to_string())?;
            let num = &inner[..close];
            let idx: usize = num.parse().map_err(|_| format!("[{num}] 不是数组下标"))?;
            if idx > 10_000 {
                return Err("数组下标过大".to_string());
            }
            segs.push(Seg::Index(idx));
            rest = &inner[close + 1..];
        }
    }
    if segs.is_empty() {
        return Err("路径是空的".to_string());
    }
    Ok(segs)
}

/// 按路径取值
pub fn resolve_path<'a>(root: &'a Value, path: &[Seg]) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path {
        cur = match seg {
            Seg::Key(key) => cur.get(key)?,
            Seg::Index(i) => cur.get(*i)?,
        };
    }
    Some(cur)
}

/// 把取到的值变成可直接显示的字符串（只认标量，对象/数组/空值都当「没有」）
pub fn scalar_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        Value::Number(n) => Some(format_number(n.as_f64()?)),
        _ => None,
    }
}

fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return "-".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    // 最多 6 位小数：币价这类数据多出来的位数纯噪音
    let rounded = (n * 1e6).round() / 1e6;
    let mut s = format!("{rounded:.6}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    s
}

/// 百分号编码：只保留 unreserved 字符
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.as_bytes() {
        let c = *byte as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') {
            out.push(c);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 按参数拼出请求地址（参数值一律百分号编码）
///
/// 放在这里而不是命令层：这是「声明 → 请求」的核心一步，单测必须能直接覆盖
/// （编码错了会打到另一个 URL，或者被服务端当成另一个参数）。
pub fn build_url(spec: &DataSpec, values: &BTreeMap<String, String>) -> Result<HttpsUrl, String> {
    let mut url = spec.url.clone();
    for (key, value) in values {
        url = url.replace(&format!("{{{{{key}}}}}"), &percent_encode(value));
    }
    parse_https(&url)
}

/// 按 `pick` 取值
///
/// 返回（取到的字段, 取不到的字段名）。取不到不算错误：一个接口偶尔少一个字段，
/// 不该让整张卡片变成错误页 —— 前端会把缺的显示成 `—`。
pub fn pick_values(spec: &DataSpec, root: &Value) -> (BTreeMap<String, String>, Vec<String>) {
    let mut values = BTreeMap::new();
    let mut missing = Vec::new();
    for (key, path) in &spec.pick {
        let Ok(path) = parse_pick_path(path) else {
            missing.push(key.clone());
            continue;
        };
        match resolve_path(root, &path).and_then(scalar_to_string) {
            Some(v) => {
                values.insert(key.clone(), v);
            }
            None => missing.push(key.clone()),
        }
    }
    (values, missing)
}

/* -------------------------------------------------------------------------- */
/* 缩略图 / 占位页                                                             */
/* -------------------------------------------------------------------------- */

/// PNG 且正好 256×160
pub fn check_thumbnail(bytes: &[u8]) -> Result<(), String> {
    const SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if bytes.len() < 24 || bytes[..8] != SIG {
        return Err(format!("{FILE_THUMB} 不是 PNG"));
    }
    if &bytes[12..16] != b"IHDR" {
        return Err(format!("{FILE_THUMB} 的 PNG 头损坏"));
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if w != THUMB_W || h != THUMB_H {
        return Err(format!(
            "{FILE_THUMB} 必须是 {THUMB_W}×{THUMB_H}，实际 {w}×{h}"
        ));
    }
    // 只有 IHDR 没有 IDAT 的「图」能在尺寸校验里过关，但显示出来是空白。
    // 不解析像素，只确认有图像数据块。
    if !bytes.windows(4).any(|w| w == b"IDAT") {
        return Err(format!("{FILE_THUMB} 里没有图像数据（IDAT），可能被截断"));
    }
    Ok(())
}

/// 占位页只允许纯静态：出现 `<script` 一律拒（`<Script>` 大小写也算）
pub fn check_template(bytes: &[u8]) -> Result<(), String> {
    let text =
        String::from_utf8(bytes.to_vec()).map_err(|_| format!("{FILE_TEMPLATE} 不是 UTF-8"))?;
    if text.chars().count() > 64 * 1024 {
        return Err(format!("{FILE_TEMPLATE} 超过 64 KB"));
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("<script") {
        return Err(format!(
            "{FILE_TEMPLATE} 里有 <script>：小工具包不允许任何脚本"
        ));
    }
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* 落地：扩展目录 + extensions 表                                              */
/* -------------------------------------------------------------------------- */

/// `<app_data>/extensions`
pub fn extensions_root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let dir = crate::paths::app_data_dir(app)?.join("extensions");
    std::fs::create_dir_all(&dir).map_err(|e| format!("建扩展目录失败：{e}"))?;
    Ok(dir)
}

/// 已导入的一个扩展（库卡片与能力表都用它）
#[derive(Debug, Clone)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub thumbnail: Option<PathBuf>,
    /// 这次安装是否覆盖了同 id 的旧版本（只有 `install` 会置 true）
    pub replaced: bool,
}

/// 从库里读全部已启用的扩展
pub fn installed_all() -> Vec<Installed> {
    let Ok(conn) = crate::store::lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, dir, manifest FROM extensions
             WHERE type = 'widget' AND source = 'petwidget' AND enabled = 1",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for row in rows.flatten() {
        let (id, dir, manifest) = row;
        let Ok(manifest) = serde_json::from_str::<Manifest>(&manifest) else {
            log::warn!("扩展 {id} 的清单在库里读不出来，跳过");
            continue;
        };
        let dir = PathBuf::from(dir);
        let thumb = dir.join(FILE_THUMB);
        out.push(Installed {
            id,
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            dir: dir.clone(),
            manifest,
            thumbnail: thumb.exists().then_some(thumb),
            replaced: false,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// 按包 id 找已导入的扩展
pub fn installed(id: &str) -> Option<Installed> {
    installed_all().into_iter().find(|e| e.id == id)
}

/// 按实例 kind（= 包 id）取清单，供取数与渲染用
pub fn manifest_of(kind: &str) -> Option<Manifest> {
    installed(kind).map(|e| e.manifest)
}

/// 导入一个 `.petwidget` 文件
///
/// 落地顺序：**先把文件写进临时目录，再换名**。中途失败（磁盘满、权限）时
/// 旧版本还原样在，不会出现「半新半旧」的扩展目录。
/// 暂存目录序号（同一进程内的多次导入要各自独立）
static STAGING_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 一次解包的结果
pub struct Unpacked {
    pub installed: Installed,
    /// 规范化后的清单原文（要写进库里）
    pub manifest_json: String,
}

/// 校验 + 解包落地到 `root/<包 id>`
///
/// **不碰数据库、不碰 AppHandle**：这样整条「zip → 校验 → 落盘 → 覆盖旧版本」
/// 的链路可以用临时目录跑单测，不必先起一个 Tauri 应用。
/// 数据库那一步在 `install` 里，只有一句 upsert。
pub fn unpack_into(root: &Path, data: Vec<u8>) -> Result<Unpacked, String> {
    let archive = Archive::open(data)?;
    let bundle = inspect(&archive)?;
    let manifest = bundle.manifest.clone();

    std::fs::create_dir_all(root).map_err(|e| format!("建扩展目录失败：{e}"))?;
    let target = root.join(&manifest.id);
    // 序号 + 进程 id：同进程里连点两次导入也不会用同一个暂存目录
    let seq = STAGING_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging = root.join(format!(".staging-{}-{seq}", std::process::id()));

    // 上一次异常退出可能留下 staging，先清掉
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("建临时目录失败：{e}"))?;

    let write = |name: &str, bytes: &[u8]| -> Result<(), String> {
        std::fs::write(staging.join(name), bytes).map_err(|e| format!("写入 {name} 失败：{e}"))
    };
    let written = (|| -> Result<(), String> {
        write(FILE_MANIFEST, bundle.manifest_json.as_bytes())?;
        write(FILE_THUMB, &bundle.thumbnail)?;
        if let Some(template) = &bundle.template {
            write(FILE_TEMPLATE, template)?;
        }
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    // 旧版本挪开而不是直接删：换名失败时还能放回去
    let backup = root.join(format!(".old-{}-{}-{seq}", manifest.id, std::process::id()));
    let had_old = target.exists();
    if had_old {
        let _ = std::fs::remove_dir_all(&backup);
        std::fs::rename(&target, &backup).map_err(|e| format!("替换旧版本失败：{e}"))?;
    }
    if let Err(e) = std::fs::rename(&staging, &target) {
        if had_old {
            let _ = std::fs::rename(&backup, &target);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("落地扩展目录失败：{e}"));
    }
    if had_old {
        let _ = std::fs::remove_dir_all(&backup);
    }

    Ok(Unpacked {
        installed: Installed {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            thumbnail: Some(target.join(FILE_THUMB)),
            dir: target,
            manifest,
            replaced: had_old,
        },
        manifest_json: bundle.manifest_json,
    })
}

/// 导入一个 `.petwidget` 文件（读盘 + 解包 + 落库）
pub fn install<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<Installed, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到这个文件：{e}"))?;
    if !meta.is_file() {
        return Err("请选择一个 .petwidget 文件".to_string());
    }
    if meta.len() > MAX_PACKAGE_BYTES {
        return Err(format!(
            "包体 {} KB，超过上限 {} KB",
            meta.len() / 1024,
            MAX_PACKAGE_BYTES / 1024
        ));
    }
    if meta.len() < 100 {
        return Err("这个文件太小，不像一个 .petwidget 包".to_string());
    }

    let data = std::fs::read(path).map_err(|e| format!("读文件失败：{e}"))?;
    let root = extensions_root(app)?;
    let unpacked = unpack_into(&root, data)?;
    let installed = unpacked.installed;

    let now_ts = now_secs();
    {
        let conn = crate::store::lock()?;
        // 同一个 id 已被通用扩展包（ext.json）占用时拒绝，避免两套格式互相覆盖目录
        let existing: Option<String> = conn
            .query_row(
                "SELECT source FROM extensions WHERE id = ?1",
                [&installed.id],
                |row| row.get(0),
            )
            .ok();
        if let Some(source) = existing {
            if source != "petwidget" {
                return Err(format!(
                    "扩展 id「{}」已被一个 .petpack 扩展包占用，请换一个 id",
                    installed.id
                ));
            }
        }
        conn.execute(
            "INSERT INTO extensions (id, name, type, dir, version, manifest, enabled, source, workshop_id, installed_at)
             VALUES (?1, ?2, 'widget', ?3, ?4, ?5, 1, 'petwidget', NULL, ?6)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               dir = excluded.dir,
               version = excluded.version,
               manifest = excluded.manifest,
               enabled = 1,
               source = 'petwidget',
               installed_at = excluded.installed_at",
            rusqlite::params![
                installed.id,
                installed.name,
                installed.dir.to_string_lossy(),
                installed.version,
                unpacked.manifest_json,
                now_ts
            ],
        )
        .map_err(|e| format!("写入扩展表失败：{e}"))?;
    }

    log::info!(
        "petwidget: 已导入 {} v{}（{}）",
        installed.id,
        installed.version,
        installed.dir.display()
    );

    Ok(installed)
}

/// 卸载：删库 + 删目录。实例由调用方先清掉（否则桌面上会留下画不出内容的空窗）
pub fn uninstall<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    // `id` 是命令参数，来自前端 —— 拼路径前必须过一遍反域名校验。
    // 否则 `id = "..\\..\\Windows"` 就成了一条删任意目录的命令。
    validate_id(id).map_err(|e| format!("扩展 id 不合法：{e}"))?;

    {
        let conn = crate::store::lock()?;
        // 只允许删小工具包自己的记录：同 id 的通用扩展包不能被误删目录
        let exists: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM extensions
                 WHERE id = ?1 AND type = 'widget' AND source = 'petwidget'",
                [id],
                |row| row.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .map_err(|e| format!("查扩展记录失败：{e}"))?;
        if !exists {
            return Err("要卸载的小工具包不存在".to_string());
        }
        conn.execute(
            "DELETE FROM extensions WHERE id = ?1 AND type = 'widget' AND source = 'petwidget'",
            [id],
        )
        .map_err(|e| format!("删扩展记录失败：{e}"))?;
    }
    let root = extensions_root(app)?;
    let dir = root.join(id);
    // 双保险：只允许删 extensions 的**直接子目录**（id 已保证无分隔符，这里再对一次父目录）
    if dir.parent() != Some(root.as_path()) {
        return Err("扩展目录不在 extensions 下，已拒绝删除".to_string());
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("删扩展目录失败：{e}"))?;
    }
    log::info!("petwidget: 已卸载 {id}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(json: &str) -> Manifest {
        serde_json::from_str(json).expect("测试清单应能解析")
    }

    const OK: &str = r#"{
        "schema": 1,
        "id": "com.example.crypto",
        "name": "币价",
        "version": "1.0.0",
        "size": { "w": 220, "h": 96 },
        "refresh": 60,
        "data": [{
            "id": "price",
            "url": "https://api.example.com/ticker?symbol={{symbol}}",
            "hosts": ["api.example.com"],
            "params": { "symbol": { "type": "string", "label": "交易对", "default": "BTCUSDT" } },
            "pick": { "last": "data.last", "change": "data.changePercent" }
        }],
        "view": {
            "type": "fields",
            "title": "{{name}}",
            "fields": [
                { "label": "价格", "value": "{{last}}", "align": "right" },
                { "label": "涨跌", "value": "{{change}}%", "align": "right" }
            ]
        }
    }"#;

    #[test]
    fn accepts_the_spec_example() {
        let m = manifest(OK);
        assert_eq!(validate_manifest(&m), Vec::<String>::new());
        // 不写 fit 时缺省（None → capability 回落 scale）
        assert_eq!(m.fit, None);
    }

    #[test]
    fn fit_accepts_scale_and_responsive_and_rejects_others() {
        let mut m = manifest(OK);
        m.fit = Some("responsive".to_string());
        assert_eq!(validate_manifest(&m), Vec::<String>::new());
        m.fit = Some("scale".to_string());
        assert_eq!(validate_manifest(&m), Vec::<String>::new());

        m.fit = Some("stretch".to_string());
        let problems = validate_manifest(&m);
        assert!(problems.iter().any(|p| p.contains("fit「stretch」不支持")));
    }

    #[test]
    fn rejects_wrong_schema_and_short_id() {
        let mut m = manifest(OK);
        m.schema = 2;
        m.id = "crypto".to_string();
        let problems = validate_manifest(&m);
        assert!(problems.iter().any(|p| p.contains("schema")));
        assert!(problems.iter().any(|p| p.contains("反域名")));
    }

    #[test]
    fn rejects_hosts_mismatch() {
        let mut m = manifest(OK);
        m.data[0].hosts = vec!["evil.example.com".to_string()];
        let problems = validate_manifest(&m);
        assert!(problems
            .iter()
            .any(|p| p.contains("hosts 必须与 url 的域名一致")));
    }

    #[test]
    fn rejects_http_and_port() {
        assert!(parse_https("http://a.com/x").is_err());
        assert!(parse_https("https://a.com:8443/x").is_err());
        assert!(parse_https("https://user:pw@a.com/x").is_err());
        assert!(parse_https("https://a.com/x#frag").is_err());
        // 空格截断请求行、CRLF 能注入请求头 —— 都必须在校验阶段拒掉
        assert!(parse_https("https://a.com/a b").is_err());
        assert!(parse_https("https://a.com/a\r\nX-Evil: 1").is_err());
        assert_eq!(
            parse_https("https://API.example.com/t?q=1").unwrap(),
            HttpsUrl {
                host: "api.example.com".to_string(),
                path: "/t?q=1".to_string()
            }
        );
        assert_eq!(parse_https("https://a.com").unwrap().path, "/".to_string());
    }

    #[test]
    fn rejects_undeclared_placeholder() {
        let mut m = manifest(OK);
        m.data[0].params.remove("symbol");
        let problems = validate_manifest(&m);
        assert!(problems.iter().any(|p| p.contains("没有在 params 里声明")));
    }

    #[test]
    fn rejects_view_field_without_pick() {
        let mut m = manifest(OK);
        m.view.fields[0].value = "{{lats}}".to_string();
        let problems = validate_manifest(&m);
        assert!(problems
            .iter()
            .any(|p| p.contains("没有任何 data.pick 取这个字段")));
    }

    #[test]
    fn rejects_too_fast_refresh() {
        let mut m = manifest(OK);
        m.refresh = 5;
        let problems = validate_manifest(&m);
        assert!(problems.iter().any(|p| p.contains("refresh")));
    }

    #[test]
    fn pick_paths() {
        assert_eq!(parse_pick_path("a").unwrap(), vec![Seg::Key("a".into())]);
        assert_eq!(
            parse_pick_path("data[0].price").unwrap(),
            vec![
                Seg::Key("data".into()),
                Seg::Index(0),
                Seg::Key("price".into())
            ]
        );
        assert_eq!(parse_pick_path("[2]").unwrap(), vec![Seg::Index(2)]);
        assert!(parse_pick_path("a..b").is_err());
        assert!(parse_pick_path("a[x]").is_err());
        assert!(parse_pick_path("a[0").is_err());
        assert!(parse_pick_path("a b").is_err());
    }

    #[test]
    fn resolves_nested_values() {
        let json: Value =
            serde_json::from_str(r#"{"data":{"last":67543.2,"arr":[{"p":1}]}}"#).unwrap();
        let path = parse_pick_path("data.arr[0].p").unwrap();
        assert_eq!(
            resolve_path(&json, &path).and_then(scalar_to_string),
            Some("1".to_string())
        );
        let path = parse_pick_path("data.last").unwrap();
        assert_eq!(
            resolve_path(&json, &path).and_then(scalar_to_string),
            Some("67543.2".to_string())
        );
        assert_eq!(
            resolve_path(&json, &parse_pick_path("data.none").unwrap()),
            None
        );
    }

    #[test]
    fn formats_numbers_without_noise() {
        assert_eq!(format_number(3.0), "3");
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(67543.21), "67543.21");
        assert_eq!(format_number(-1.5), "-1.5");
    }

    #[test]
    fn placeholder_syntax_errors() {
        assert!(placeholder_names("{{a").is_err());
        assert!(placeholder_names("a}}").is_err());
        assert!(placeholder_names("{{}}").is_err());
        assert_eq!(placeholder_names("{{a}}{{b}}").unwrap(), vec!["a", "b"]);
    }

    #[test]
    fn percent_encoding_is_strict() {
        assert_eq!(percent_encode("BTC USDT&x=1"), "BTC%20USDT%26x%3D1");
        assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn thumbnail_must_be_256x160_png() {
        let png = png_256x160();
        assert!(check_thumbnail(&png).is_ok());

        let mut wrong = png.clone();
        wrong[16..20].copy_from_slice(&128u32.to_be_bytes());
        let err = check_thumbnail(&wrong).unwrap_err();
        assert!(err.contains("256×160"), "{err}");

        assert!(check_thumbnail(b"not a png at all......").is_err());

        // 只有头没有 IDAT：尺寸对但画不出东西（导入后卡片会是空白）
        let header_only = png[..24].to_vec();
        assert!(check_thumbnail(&header_only).is_err());

        // 反域名 id 的校验同时挡住路径穿越
        assert!(validate_id("..").is_err());
        assert!(validate_id("a/b").is_err());
        assert!(validate_id("..\\..\\Windows").is_err());
    }

    #[test]
    fn template_rejects_script() {
        assert!(check_template(b"<div>hi</div>").is_ok());
        let err = check_template(b"<div><SCRIPT>x</SCRIPT></div>").unwrap_err();
        assert!(err.contains("<script>"));
    }

    /* ---------------- 整包链路（zip → 清单 → 缩略图） ---------------- */

    /// 一个结构合法的 256×160 PNG 外壳（IHDR + 一小段 IDAT + IEND）
    ///
    /// 不追求能显示：校验器只看签名、尺寸与「有没有 IDAT」，
    /// 但结构必须与真包一致，否则测出的是假象。
    fn png_chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(body.len() + 12);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(body);
        let mut hasher = crc32fast::Hasher::new();
        hasher.update(tag);
        hasher.update(body);
        out.extend_from_slice(&hasher.finalize().to_be_bytes());
        out
    }

    fn png_256x160() -> Vec<u8> {
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&THUMB_W.to_be_bytes());
        ihdr.extend_from_slice(&THUMB_H.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth / color type / ...

        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        png.extend_from_slice(&png_chunk(b"IDAT", b"\x00\x00\x00\x00"));
        png.extend_from_slice(&png_chunk(b"IEND", b""));
        png
    }

    fn package(prefix: &str, manifest: &str, template: Option<&str>) -> Vec<u8> {
        use crate::zipread::zipbuilder;
        let p = |name: &str| format!("{prefix}{name}");
        let thumb = png_256x160();
        let mut files: Vec<(String, Vec<u8>)> = vec![
            (p(FILE_MANIFEST), manifest.as_bytes().to_vec()),
            (p(FILE_THUMB), thumb),
        ];
        if let Some(t) = template {
            files.push((p(FILE_TEMPLATE), t.as_bytes().to_vec()));
        }
        let refs: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        zipbuilder::stored(&refs)
    }

    fn inspect_zip(bytes: Vec<u8>) -> Result<Bundle, String> {
        inspect(&Archive::open(bytes)?)
    }

    #[test]
    fn inspect_accepts_minimal_package() {
        let bundle = inspect_zip(package("", OK, Some("<div>hi</div>"))).unwrap();
        assert_eq!(bundle.manifest.id, "com.example.crypto");
        assert!(bundle.thumbnail.len() >= 24);
        assert!(bundle.template.is_some());
        assert!(bundle.manifest_json.contains("com.example.crypto"));
    }

    #[test]
    fn inspect_accepts_folder_wrapped_package() {
        let bundle = inspect_zip(package("my-widget/", OK, None)).unwrap();
        assert_eq!(bundle.manifest.name, "币价");
        assert!(bundle.template.is_none());
    }

    #[test]
    fn inspect_rejects_script_template() {
        let err = inspect_zip(package("", OK, Some("<script>alert(1)</script>"))).unwrap_err();
        assert!(err.contains("<script>"), "{err}");
    }

    #[test]
    fn inspect_rejects_extra_file() {
        use crate::zipread::zipbuilder;
        let mut files: Vec<(String, Vec<u8>)> = vec![
            (FILE_MANIFEST.to_string(), OK.as_bytes().to_vec()),
            (FILE_THUMB.to_string(), png_256x160()),
        ];
        files.push(("evil.exe".to_string(), b"MZ".to_vec()));
        let refs: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let err = inspect_zip(zipbuilder::stored(&refs)).unwrap_err();
        assert!(err.contains("多余文件"), "{err}");
    }

    #[test]
    fn inspect_rejects_wrong_thumbnail_size() {
        use crate::zipread::zipbuilder;
        let mut png = png_256x160();
        png[16..20].copy_from_slice(&64u32.to_be_bytes());
        let refs: Vec<(&str, &[u8])> =
            vec![(FILE_MANIFEST, OK.as_bytes()), (FILE_THUMB, png.as_slice())];
        let err = inspect_zip(zipbuilder::stored(&refs)).unwrap_err();
        assert!(err.contains("256×160"), "{err}");
    }

    #[test]
    fn inspect_rejects_missing_thumbnail() {
        use crate::zipread::zipbuilder;
        let refs: Vec<(&str, &[u8])> = vec![(FILE_MANIFEST, OK.as_bytes())];
        let err = inspect_zip(zipbuilder::stored(&refs)).unwrap_err();
        assert!(err.contains("缺少 thumbnail.png"), "{err}");
    }

    #[test]
    fn inspect_rejects_bad_manifest_json() {
        let err = inspect_zip(package("", "{ not json", None)).unwrap_err();
        assert!(err.contains("解析失败"), "{err}");
    }

    #[test]
    fn inspect_reports_all_problems_at_once() {
        // schema 错 + hosts 不一致 + 视图引用不存在的字段 → 一次列全
        let mut broken = manifest(OK);
        broken.schema = 9;
        broken.data[0].hosts = vec!["x.example.com".to_string()];
        broken.view.fields[1].value = "{{nope}}".to_string();
        let json = serde_json::to_string(&broken).unwrap();
        let err = inspect_zip(package("", &json, None)).unwrap_err();
        assert!(err.contains("schema"), "{err}");
        assert!(err.contains("hosts 必须与 url 的域名一致"), "{err}");
        assert!(err.contains("没有任何 data.pick"), "{err}");
    }

    /* ---------------- 落盘（临时目录，不碰数据库） ---------------- */

    fn temp_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "desktoppet-petwidget-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unpack_writes_all_files() {
        let root = temp_root("unpack");
        let unpacked = unpack_into(&root, package("", OK, Some("<div>hi</div>"))).unwrap();
        let dir = &unpacked.installed.dir;
        assert!(dir.join(FILE_MANIFEST).exists());
        assert!(dir.join(FILE_THUMB).exists());
        assert!(dir.join(FILE_TEMPLATE).exists(), "template 也要落盘");
        assert!(!unpacked.installed.replaced, "首次安装不算覆盖");
        // 清单存的是规范化 JSON（库里同一个形状）
        assert!(unpacked.manifest_json.contains("\"schema\":1"));
        // 目录里不应该留下 staging
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "残留临时目录：{leftovers:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unpack_overwrites_previous_version() {
        let root = temp_root("upgrade");
        // 先装一个没有 template 的版本
        let first = unpack_into(&root, package("", OK, None)).unwrap();
        assert!(!first.installed.replaced);
        let thumb_before = std::fs::read(root.join("com.example.crypto").join(FILE_THUMB)).unwrap();

        // 再装一个带 template 的同 id 包：目录内容应该整体换新
        let second = unpack_into(&root, package("", OK, Some("<div>v2</div>"))).unwrap();
        assert!(second.installed.replaced, "同 id 再装必须标记为覆盖");
        let dir = root.join("com.example.crypto");
        assert!(dir.join(FILE_TEMPLATE).exists());
        assert_eq!(std::fs::read(dir.join(FILE_THUMB)).unwrap(), thumb_before);
        // 备份目录不能留下
        assert!(!root
            .join(format!(".old-com.example.crypto-{}", std::process::id()))
            .exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unpack_refuses_invalid_package_and_keeps_previous() {
        let root = temp_root("reject");
        unpack_into(&root, package("", OK, None)).unwrap();
        // 坏包（缩略图尺寸不对）必须整体拒绝，且不能动已经装好的那份
        let mut png = png_256x160();
        png[16..20].copy_from_slice(&8u32.to_be_bytes());
        let bad = crate::zipread::zipbuilder::stored(&[
            (FILE_MANIFEST, OK.as_bytes()),
            (FILE_THUMB, png.as_slice()),
        ]);
        assert!(unpack_into(&root, bad).is_err());
        assert!(root.join("com.example.crypto").join(FILE_MANIFEST).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /* ---------------- 声明 → 请求 → 取值 ---------------- */

    #[test]
    fn builds_url_with_encoded_params() {
        let m = manifest(OK);
        let mut values = BTreeMap::new();
        values.insert("symbol".to_string(), "BTC USDT&x=1".to_string());
        let url = build_url(&m.data[0], &values).unwrap();
        assert_eq!(url.host, "api.example.com");
        // 空格、`&`、`=` 都必须编码，否则请求会变成另一个查询
        assert_eq!(url.path, "/ticker?symbol=BTC%20USDT%26x%3D1");
    }

    #[test]
    fn pick_reports_missing_fields_without_failing() {
        let m = manifest(OK);
        let json: Value = serde_json::from_str(r#"{"data":{"last":67543.2}}"#).unwrap();
        let (values, missing) = pick_values(&m.data[0], &json);
        assert_eq!(values.get("last").map(String::as_str), Some("67543.2"));
        assert_eq!(missing, vec!["change".to_string()]);
    }

    /// 真联网跑一遍示例包声明的链路：清单 → 请求 → 取值
    /// `cargo test --lib live_demo_chain -- --ignored --nocapture`
    #[test]
    #[ignore = "需要联网"]
    fn live_demo_chain() {
        let raw = r#"{
            "schema": 1,
            "id": "com.example.github-user",
            "name": "GitHub 用户",
            "version": "1.0.0",
            "size": { "w": 240, "h": 104 },
            "refresh": 600,
            "data": [{
                "id": "user",
                "url": "https://api.github.com/users/{{user}}",
                "hosts": ["api.github.com"],
                "params": { "user": { "type": "string", "label": "用户名", "default": "tauri-apps" } },
                "pick": { "repos": "public_repos", "followers": "followers", "login": "login" }
            }],
            "view": { "type": "fields", "title": "@{{login}}",
                "fields": [{ "label": "仓库", "value": "{{repos}}", "align": "right" }] }
        }"#;
        let m = manifest(raw);
        assert_eq!(validate_manifest(&m), Vec::<String>::new());

        let mut values = BTreeMap::new();
        values.insert("user".to_string(), "tauri-apps".to_string());
        let url = build_url(&m.data[0], &values).unwrap();
        let res = crate::netget::get(&url, 64 * 1024).expect("真实请求应该成功");

        let json: Value = serde_json::from_slice(&res.body).unwrap();
        let (picked, missing) = pick_values(&m.data[0], &json);
        println!("取到 {picked:?}，缺 {missing:?}");
        assert!(missing.is_empty(), "示例包声明的字段都该取得到");
        assert_eq!(picked.get("login").map(String::as_str), Some("tauri-apps"));
    }
}
