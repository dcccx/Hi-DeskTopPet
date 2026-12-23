//! 小工具（widget）实例：数据模型 + 能力表 + 落位几何
//!
//! 设计见 `docs/11-WIDGET-PLATFORM.md`。本模块只放**与窗口无关**的部分，
//! 建窗/销毁在 `commands/widgets.rs`。这样几何计算可以纯函数单测。
//!
//! 三条关键取舍：
//!
//! 1. **坐标存「逻辑像素 + 相对显示器工作区左上角的偏移」**，不存物理绝对坐标。
//!    125%→150% 切 DPI 后偏移量不变，窗口不会跑到屏幕外；拔掉副屏时按
//!    「找不到该显示器 → 回落主屏 → 再夹进工作区」处理。
//! 2. **窗口 label 就是实例 id**（如 `widget-clock-1`）。Tauri 的 capability 按 label
//!    匹配，`widget-*` 一条就能覆盖所有内置 widget。
//! 3. **能力表在后端**：前端拿 `widget_kinds()` 渲染库卡片，后端建窗时用同一张表，
//!    避免两边各记一套默认尺寸。

use serde::{Deserialize, Serialize};

use crate::store;

/// 落位时距工作区边缘的留白（逻辑像素）
pub const EDGE_MARGIN: f64 = 8.0;
/// 重叠试探的步进（逻辑像素）
pub const SNAP_STEP: f64 = 8.0;
/// 重叠试探的最大次数
pub const OVERLAP_TRIES: u32 = 20;
/// 与已有 widget 重叠面积超过这个比例才避让
///
/// 从 0.5 收紧到 0.25：实测两枚卡片重叠 42% 时（时钟 220×96 与系统状态 260×96 错开 48px）
/// 按 50% 的规则不触发避让，视觉上已经是「一张压着另一张」。四分之一以下是「挨着」，
/// 四分之一以上就该挪 —— 桌面小工具的价值就在于不用整理也看得清。
pub const OVERLAP_LIMIT: f64 = 0.25;

/* -------------------------------------------------------------------------- */
/* 数据模型                                                                    */
/* -------------------------------------------------------------------------- */

/// 一个小工具实例 = 桌面上一个独立窗口（1:1）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetInstance {
    /// 同时是窗口 label，如 `widget-clock-1`
    pub id: String,
    /// 种类 id，见 `BUILTIN`
    pub kind: String,
    /// 窗口标题与库卡片标题
    pub title: String,
    /// 所在显示器名（`Monitor::name()`）；拔线后可能对不上
    pub monitor: Option<String>,
    /// 逻辑像素，相对该显示器工作区左上角
    pub x: f64,
    pub y: f64,
    /// 逻辑像素
    pub w: f64,
    pub h: f64,
    pub visible: bool,
    pub z: i64,
    /// 种类私有参数（JSON 字符串），如时钟的 `{"tz":"Asia/Shanghai","h24":true}`
    pub config: String,
}

/// 尺寸策略
///
/// `w` / `h` 都是**窗口尺寸**，不是卡片尺寸：窗口比卡片四周各大 8px（前端
/// `.widget-frame` 的 padding，留给投影）。`content-height` 类上报的也是外壳高度，
/// 两者同一口径，这里夹值不会把卡片切掉。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSizing {
    /// `fixed`（窗口 w/h 由用户拖动并落库）或 `content-height`（高度由内容决定，前端算完回报；仅坞）
    pub mode: &'static str,
    /// 内容如何适配被拉大/拉小的窗口，由**组件制作方**声明（docs/11 §4）：
    /// - `scale`：整个内容按基准尺寸等比缩放（`WidgetFit` 的 canvas + transform）
    /// - `responsive`：字号/间距/布局随容器尺寸重排（容器查询单位）
    pub fit: &'static str,
    /// 默认 / 基准窗口尺寸（scale 类同时是设计稿尺寸）
    pub w: f64,
    pub h: f64,
    /// 用户可拖到的尺寸范围（逻辑像素）；实际还会被工作区 90% / 80% 再夹一道
    pub min_w: f64,
    pub max_w: f64,
    pub min_h: f64,
    pub max_h: f64,
}

/// 某实例在当前显示器工作区下实际可用的缩放范围（逻辑像素）
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResizeLimits {
    pub min_w: f64,
    pub max_w: f64,
    pub min_h: f64,
    pub max_h: f64,
}

/// 种类能力声明（docs/11 §4）
///
/// 字段是 `String` 而不是 `&'static str`：导入的扩展小工具标题与描述来自清单，
/// 生命周期到不了 `'static`。内置种类照样塞进来，前端拿到的形状不变。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetCapability {
    pub id: String,
    pub title: String,
    pub description: String,
    /// `builtin` / `extension`
    pub source: String,
    pub sizing: WidgetSizing,
    /// `none` / `horizontal` / `both`
    ///
    /// - `both`：非锁定时走系统原生四边/四角缩放（时钟、系统状态、扩展）
    /// - `horizontal`：只拖宽（坞：自绘右缘把手，因为原生 `resizable` 会连高度/顶边拖动条一起接管）
    /// - `none`：不可缩放
    pub resizable: &'static str,
    /// `free` / `follow-pet-right`
    pub anchor: &'static str,
    /// `files` / `text`
    pub accepts: Vec<&'static str>,
    /// 同类实例上限（None 表示不限）
    pub max_instances: Option<u32>,
    /// 缩略图绝对路径（只有扩展有；库卡片直接用它，内置用占位图形）
    pub thumbnail: Option<String>,
    /// 版本号（只有扩展有）
    pub version: Option<String>,
    /// 声明式扩展小工具的宿主渲染种类（`clock` / `sys`）；其它为空
    pub base_kind: Option<String>,
    /// 提供该小工具的通用扩展 id（`contributes.widgets`）；内置与 `.petwidget` 为空
    pub extension_id: Option<String>,
    /// 脚本型小工具的入口文件（相对扩展目录）；声明式 / 内置为空
    pub script_entry: Option<String>,
}

/// 内置种类表
///
/// 只列**已实现**的：天气 / 待办 / 番茄钟还在延后项里，先不放进库，
/// 免得用户点了「添加」出来一个空窗口。
pub const BUILTIN: &[(&str, &str, &str)] = &[
    (
        "clock",
        "时钟",
        "带秒针的数字时钟，可切换 24/12 小时制与时区",
    ),
    (
        "sys",
        "系统状态",
        "CPU / 内存 / GPU 占用与功耗、电池，每 2 秒刷新",
    ),
    (
        "disk",
        "磁盘状态",
        "列出本机所有已知磁盘与分区的空间占用，每 5 秒刷新",
    ),
    (
        "weather",
        "天气",
        "当前天气：温度、状况、湿度与风速（Open-Meteo，免 Key）",
    ),
    ("todo", "待办", "简单的待办清单：添加、勾选完成与删除"),
    ("pomodoro", "番茄钟", "专注 / 休息倒计时，默认 25 + 5 分钟"),
    (
        "dock",
        "快捷通道",
        "图标坞，承接常用应用与文件夹；每个坞可显示不同分组",
    ),
];

/// 取某个种类的能力声明（内置优先，其次声明式扩展贡献，最后 `.petwidget` 扩展包）
pub fn capability(kind: &str) -> Option<WidgetCapability> {
    if let Some(cap) = builtin_capability(kind) {
        return Some(cap);
    }
    if split_contributed_kind(kind).is_some() {
        for (ext_id, name, version, w) in installed_contributing_widgets() {
            if contributed_kind(&ext_id, &w.id) == kind {
                return contributed_capability(&ext_id, &name, &version, &w);
            }
        }
        return None;
    }
    crate::petwidget::installed(kind)
        .as_ref()
        .map(extension_capability)
}

/// 声明式扩展小工具当前支持的宿主内置渲染种类（E2）
///
/// 只列出宿主真有内容组件的：`clock` / `sys` / `disk`。`builtin.dock` 由 `contributes.dock`
/// 负责（通道包），天气 / 待办 / 番茄钟等组件还没实现，安装时明确拒绝而不是放进去变空窗。
pub fn is_contributed_base_kind(name: &str) -> bool {
    matches!(
        name,
        "clock" | "sys" | "disk" | "weather" | "todo" | "pomodoro"
    )
}

/// 扩展贡献小工具的种类 id：`contrib:<扩展 id>:<贡献 id>`
pub fn contributed_kind(ext_id: &str, widget_id: &str) -> String {
    format!("contrib:{ext_id}:{widget_id}")
}

fn split_contributed_kind(kind: &str) -> Option<(&str, &str)> {
    let rest = kind.strip_prefix("contrib:")?;
    let (ext_id, widget_id) = rest.split_once(':')?;
    if ext_id.is_empty() || widget_id.is_empty() || widget_id.contains(':') {
        return None;
    }
    Some((ext_id, widget_id))
}

/// 已启用通用扩展里 `contributes.widgets` 的贡献项（跳过不支持的种类）
fn installed_contributing_widgets() -> Vec<(
    String,
    String,
    String,
    crate::extensions::WidgetContribution,
)> {
    let Ok(conn) = store::lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn
        .prepare("SELECT id, manifest FROM extensions WHERE enabled = 1 AND source <> 'petwidget'")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (id, manifest_json) in rows.flatten() {
        let Ok(manifest) = serde_json::from_str::<crate::extensions::Manifest>(&manifest_json)
        else {
            continue;
        };
        for w in &manifest.contributes.widgets {
            if w.kind == "script" {
                if w.entry.as_deref().map(str::trim).unwrap_or("").is_empty() {
                    continue;
                }
            } else if let Some(base) = w.kind.strip_prefix("builtin.") {
                if !is_contributed_base_kind(base) {
                    continue;
                }
            } else {
                continue;
            }
            out.push((
                id.clone(),
                manifest.name.clone(),
                manifest.version.clone(),
                w.clone(),
            ));
        }
    }
    out
}

/// 声明式扩展贡献的小工具能力声明：基于宿主内置渲染种类，标题 / 选项来自扩展
fn contributed_capability(
    ext_id: &str,
    ext_name: &str,
    ext_version: &str,
    w: &crate::extensions::WidgetContribution,
) -> Option<WidgetCapability> {
    if w.kind == "script" {
        let entry = w.entry.as_deref()?.trim();
        if entry.is_empty() {
            return None;
        }
        let (bw, bh) = w.size.map(|s| (s.w, s.h)).unwrap_or((280.0, 120.0));
        return Some(WidgetCapability {
            id: contributed_kind(ext_id, &w.id),
            title: w.title.clone(),
            description: format!("来自扩展「{ext_name}」的脚本小工具"),
            source: "extension".to_string(),
            sizing: WidgetSizing {
                mode: "fixed",
                fit: "responsive",
                w: bw,
                h: bh,
                min_w: if bw <= 120.0 {
                    bw
                } else {
                    (bw * 0.6).max(120.0)
                },
                max_w: {
                    let raw = (bw * 3.0).max(480.0);
                    if raw > 1600.0 {
                        1600.0
                    } else {
                        raw
                    }
                },
                min_h: if bh <= 60.0 { bh } else { (bh * 0.8).max(60.0) },
                max_h: {
                    let raw = (bh * 3.0).max(300.0);
                    if raw > 1200.0 {
                        1200.0
                    } else {
                        raw
                    }
                },
            },
            resizable: "both",
            anchor: "free",
            accepts: vec![],
            max_instances: None,
            thumbnail: None,
            version: Some(ext_version.to_string()),
            base_kind: None,
            extension_id: Some(ext_id.to_string()),
            script_entry: Some(entry.to_string()),
        });
    }
    let base = w.kind.strip_prefix("builtin.")?;
    if !is_contributed_base_kind(base) {
        return None;
    }
    let base_cap = builtin_capability(base)?;
    let mut sizing = base_cap.sizing;
    if let Some(size) = w.size {
        sizing.min_w = sizing.min_w.min(size.w);
        sizing.max_w = sizing.max_w.max(size.w);
        sizing.min_h = sizing.min_h.min(size.h);
        sizing.max_h = sizing.max_h.max(size.h);
        sizing.w = size.w;
        sizing.h = size.h;
    }
    Some(WidgetCapability {
        id: contributed_kind(ext_id, &w.id),
        title: w.title.clone(),
        description: format!("来自扩展「{ext_name}」的声明式小工具"),
        source: "extension".to_string(),
        sizing,
        resizable: base_cap.resizable,
        anchor: base_cap.anchor,
        accepts: base_cap.accepts,
        max_instances: None,
        thumbnail: None,
        version: Some(ext_version.to_string()),
        base_kind: Some(base.to_string()),
        extension_id: Some(ext_id.to_string()),
        script_entry: None,
    })
}

/// 扩展贡献小工具的初始 config：取贡献项的 `options`（JSON 对象）
fn contributed_default_config(kind: &str) -> Option<String> {
    let (ext_id, widget_id) = split_contributed_kind(kind)?;
    let options = installed_contributing_widgets()
        .into_iter()
        .find(|(id, _, _, w)| id == ext_id && w.id == widget_id)
        .and_then(|(_, _, _, w)| w.options);
    match options {
        Some(serde_json::Value::Object(map)) => Some(serde_json::Value::Object(map).to_string()),
        _ => Some("{}".to_string()),
    }
}

/// 内置种类的能力声明
fn builtin_capability(kind: &str) -> Option<WidgetCapability> {
    // id 必须是 `&'static str`（要序列化给前端并能直接当窗口 label 前缀用），
    // 所以从静态表里认领，而不是借用入参
    let static_id = BUILTIN
        .iter()
        .find(|(id, _, _)| *id == kind)
        .map(|(id, _, _)| *id)?;

    let (sizing, resizable, anchor, accepts, max_instances) = match static_id {
        "clock" => (
            WidgetSizing {
                mode: "fixed",
                // 时钟是纯排版卡片：整体等比缩放最像「把时钟放大」，控件也跟着变大
                fit: "scale",
                w: 220.0,
                h: 96.0,
                min_w: 160.0,
                max_w: 600.0,
                // 下限保证最小字号下「时间 + 开关」两行仍完整
                min_h: 84.0,
                max_h: 320.0,
            },
            "both",
            "free",
            vec![],
            None,
        ),
        "sys" => (
            WidgetSizing {
                mode: "fixed",
                // 系统状态是多行进度条：字号保持可读、间距与进度条随宽高伸缩
                fit: "responsive",
                w: 268.0,
                h: 132.0,
                min_w: 220.0,
                max_w: 560.0,
                // CPU / 内存 / GPU / 电池 + 上下内边距的最小可读高度
                min_h: 116.0,
                max_h: 400.0,
            },
            "both",
            "free",
            vec![],
            None,
        ),
        "weather" => (
            WidgetSizing {
                mode: "fixed",
                fit: "responsive",
                w: 260.0,
                h: 148.0,
                min_w: 200.0,
                max_w: 520.0,
                min_h: 112.0,
                max_h: 360.0,
            },
            "both",
            "free",
            vec![],
            None,
        ),
        "todo" => (
            WidgetSizing {
                mode: "fixed",
                fit: "responsive",
                w: 264.0,
                h: 184.0,
                min_w: 200.0,
                max_w: 480.0,
                min_h: 120.0,
                max_h: 620.0,
            },
            "both",
            "free",
            vec![],
            None,
        ),
        "pomodoro" => (
            WidgetSizing {
                mode: "fixed",
                fit: "responsive",
                w: 220.0,
                h: 136.0,
                min_w: 180.0,
                max_w: 480.0,
                min_h: 110.0,
                max_h: 360.0,
            },
            "both",
            "free",
            vec![],
            None,
        ),
        "disk" => (
            WidgetSizing {
                mode: "fixed",
                // 磁盘列表行数随机器变化：字号保持可读、行距随宽高伸缩
                fit: "responsive",
                w: 300.0,
                h: 160.0,
                min_w: 240.0,
                max_w: 640.0,
                min_h: 104.0,
                max_h: 520.0,
            },
            "both",
            "free",
            vec![],
            None,
        ),
        "dock" => (
            WidgetSizing {
                mode: "content-height",
                // 坞是网格：宽度变 → 列数重排，由 DockBody 的网格自己响应
                fit: "responsive",
                w: 56.0,
                h: 156.0,
                min_w: 48.0,
                // 实际上限是「工作区宽 × 90%」（`resize_limits` 再夹一道），这里只留硬顶
                max_w: 4096.0,
                // 下限要**低于**坞的最小内容高度（空态约 75），否则 `widget_fit` 会把窗口
                // 夹到比内容高，坞下面留一条透明带：看着没事，但那一带仍会挡鼠标，
                // 而且坞贴宠物时是对齐窗口底边的 —— 会整体偏高几个像素。
                // 坞没有 padding（`is-bare`），窗口高度必须等于坞高度，不给自己留余量。
                min_h: 60.0,
                max_h: 1200.0,
            },
            // 坞只拖宽：`resizable(true)` 会让四条边都成缩放热区，顶边压住 8px 拖动把手；
            // 高度又必须随内容，所以宽度走自绘右缘把手（`DockBody.startResize`）。
            "horizontal",
            "follow-pet-right",
            vec!["files"],
            Some(9),
        ),
        _ => return None,
    };

    let (_, title, description) = BUILTIN.iter().find(|(id, _, _)| *id == static_id)?;

    Some(WidgetCapability {
        id: static_id.to_string(),
        title: title.to_string(),
        description: description.to_string(),
        source: "builtin".to_string(),
        sizing,
        resizable,
        anchor,
        accepts,
        max_instances,
        thumbnail: None,
        version: None,
        base_kind: None,
        extension_id: None,
        script_entry: None,
    })
}

/// 扩展小工具的能力声明（来自已导入包）
///
/// 尺寸口径：清单里的 `size` 是**基准窗口尺寸**（也是 `scale` 模式的设计稿尺寸）。
/// 非锁定时允许自由拉伸；`fit` 由包作者在 `widget.json` 里声明（缺省 `scale`）。
/// 拉伸范围按基准尺寸推导：宽 60%–300%、高 90%–300%，并至少能到 120×60 / 480×300，
/// 实际再被工作区 90% / 80% 夹一道。
fn extension_capability(ext: &crate::petwidget::Installed) -> WidgetCapability {
    let w = ext.manifest.size.w.round();
    let h = ext.manifest.size.h.round();
    let fit = match ext.manifest.fit.as_deref() {
        Some("responsive") => "responsive",
        _ => "scale",
    };
    let min_w = (w * 0.6).round().clamp(120.0, w);
    let max_w = (w * 3.0).max(480.0).clamp(w, 1600.0);
    let min_h = (h * 0.9).round().clamp(60.0, h);
    let max_h = (h * 3.0).max(300.0).clamp(h, 1200.0);
    WidgetCapability {
        id: ext.id.clone(),
        title: ext.name.clone(),
        description: ext
            .manifest
            .description
            .clone()
            .unwrap_or_else(|| format!("导入的扩展小工具 · v{}", ext.version)),
        source: "extension".to_string(),
        sizing: WidgetSizing {
            mode: "fixed",
            fit,
            w,
            h,
            min_w,
            max_w,
            min_h,
            max_h,
        },
        resizable: "both",
        anchor: "free",
        accepts: vec![],
        max_instances: None,
        thumbnail: ext
            .thumbnail
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        version: Some(ext.version.clone()),
        base_kind: None,
        extension_id: None,
        script_entry: None,
    }
}

/// 全部能力：内置 + 声明式扩展贡献 + `.petwidget` 导入
pub fn kinds() -> Vec<WidgetCapability> {
    let contribs = installed_contributing_widgets();
    // 官方扩展会贡献与宿主内置同名的种类（sys / disk / weather / todo / pomodoro）：
    // 已有启用扩展覆盖某个 baseKind 时，宿主内置那份不再重复出现在小工具库；
    // 扩展被禁用 / 卸载后内置条目自动回退出现（`capability("sys")` 仍优先内置，旧实例不受影响）。
    let covered: std::collections::HashSet<String> = contribs
        .iter()
        .filter_map(|(_, _, _, w)| w.kind.strip_prefix("builtin.").map(str::to_string))
        .collect();
    let mut out: Vec<WidgetCapability> = BUILTIN
        .iter()
        .filter(|(id, _, _)| !covered.contains(*id))
        .filter_map(|(id, _, _)| builtin_capability(id))
        .collect();
    out.extend(
        contribs
            .into_iter()
            .filter_map(|(ext_id, name, version, w)| {
                contributed_capability(&ext_id, &name, &version, &w)
            }),
    );
    out.extend(
        crate::petwidget::installed_all()
            .iter()
            .map(extension_capability),
    );
    out
}

/* -------------------------------------------------------------------------- */
/* 配置                                                                        */
/* -------------------------------------------------------------------------- */

/// 新实例的初始 config（JSON 字符串）
///
/// 坞默认 `follow-pet-right`：刚加出来就该贴在宠物旁边，用户一眼能看到自己加了什么。
/// 一旦用户拖动过，坐标回写线程会把 `anchor` 改成 `free`（见 `commands/widgets.rs`）。
pub fn default_config(kind: &str) -> String {
    if let Some(config) = contributed_default_config(kind) {
        return config;
    }
    match kind {
        "dock" => {
            r#"{"anchor":"follow-pet-right","group":"默认","orientation":"vertical"}"#.to_string()
        }
        _ => "{}".to_string(),
    }
}

/// 读 config 里的字符串字段；缺失或格式错时返回 `None`
pub fn config_str(config: &str, key: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(config)
        .ok()
        .and_then(|value| value.get(key)?.as_str().map(str::to_string))
}

/// 坞的锚点，缺省视为 `free`
///
/// 缺省用 `free` 而不是 `follow-pet-right`：配置被改坏时宁可按坐标摆（用户看到的就是
/// 上次的位置），也别让它突然跳到宠物旁边。
pub fn config_anchor(config: &str) -> String {
    config_str(config, "anchor").unwrap_or_else(|| "free".to_string())
}

/// 把 config 里的某个键改成字符串值（其他键原样保留）
pub fn with_config_str(config: &str, key: &str, value: &str) -> String {
    let mut parsed: serde_json::Value = serde_json::from_str(config)
        .ok()
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(map) = parsed.as_object_mut() {
        map.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    }
    parsed.to_string()
}

/// 读 config 里的布尔字段；缺失或类型不对时返回 `false`
///
/// 缺省 `false` 是刻意的：`locked` / `clickThrough` 都是「用户主动打开」的能力，
/// 配置被改坏时宁可按默认的可拖动、可点击来，否则用户会面对一个拖不动又点不到的窗口。
pub fn config_bool(config: &str, key: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(config)
        .ok()
        .and_then(|value| value.get(key).and_then(serde_json::Value::as_bool))
        .unwrap_or(false)
}

/// 把 config 里的某个键改成布尔值（其他键原样保留）
pub fn with_config_bool(config: &str, key: &str, value: bool) -> String {
    let mut parsed: serde_json::Value = serde_json::from_str(config)
        .ok()
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(map) = parsed.as_object_mut() {
        map.insert(key.to_string(), serde_json::Value::Bool(value));
    }
    parsed.to_string()
}

/// 读 config 里的整数字段（缺失、类型不对、超出 u32 都回落到默认值）
pub fn config_u32(config: &str, key: &str, default: u32) -> u32 {
    serde_json::from_str::<serde_json::Value>(config)
        .ok()
        .and_then(|value| value.get(key).and_then(serde_json::Value::as_u64))
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(default)
}

/// 把 config 里的某个键改成整数值（其他键原样保留）
pub fn with_config_u32(config: &str, key: &str, value: u32) -> String {
    let mut parsed: serde_json::Value = serde_json::from_str(config)
        .ok()
        .filter(|v: &serde_json::Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(map) = parsed.as_object_mut() {
        map.insert(
            key.to_string(),
            serde_json::Value::Number(serde_json::Number::from(value)),
        );
    }
    parsed.to_string()
}

/* -------------------------------------------------------------------------- */
/* 坞的宽度公式                                                                */
/* -------------------------------------------------------------------------- */

/// 一列的宽度：40px 图标 + 8px 间隙
pub const DOCK_COL_W: f64 = 48.0;
/// 坞的左右内边距总和 + 徽量余量（单列时 48×1 + 8 = 56，与第 3 步的窗口宽一致）
pub const DOCK_PAD_W: f64 = 8.0;
/// 「显示名称」额外加的宽度：让 4–6 个汉字的名字不至于全变成省略号
pub const DOCK_NAME_EXTRA: f64 = 16.0;
pub const DOCK_COLS_MIN: u32 = 1;
/// 列数的**硬顶**（防配置写坏时窗口无限宽）。实际可用列数还受工作区宽 × 90% 限制，
/// 由 `dock_cols_limit` 按显示器算，不再写死 4 列。
pub const DOCK_COLS_MAX: u32 = 64;

/// 坞的窗口宽度 = 列数 × 列宽 + 内边距（+ 名称档的额外宽度）
///
/// **前端 `DockBody` 里有一份同样的公式**（拖动时要本地预览列数，不能每帧问后端）。
/// 改这里必须同步改那边，两边不一致的表现是「松手后窗口宽度回弹一下」。
pub fn dock_width(cols: u32, show_name: bool) -> f64 {
    let cols = cols.clamp(DOCK_COLS_MIN, DOCK_COLS_MAX) as f64;
    DOCK_COL_W * cols + DOCK_PAD_W + if show_name { DOCK_NAME_EXTRA } else { 0.0 }
}

/// 当前工作区宽度下坞最多能有几列（工作区宽 × 90% 内能摆下的整列数）
///
/// 前端拖宽时用 `widget_limits` 返回的 `maxW` 反推列数；后端菜单/配置写入用这里。
pub fn dock_cols_limit(area_w: f64, show_name: bool) -> u32 {
    let extra = if show_name { DOCK_NAME_EXTRA } else { 0.0 };
    let usable = (area_w * 0.9 - DOCK_PAD_W - extra).max(DOCK_COL_W);
    let cols = (usable / DOCK_COL_W).floor();
    if cols.is_finite() {
        (cols as u32).clamp(DOCK_COLS_MIN, DOCK_COLS_MAX)
    } else {
        DOCK_COLS_MIN
    }
}

/// 某能力在当前显示器工作区下的可拖范围（逻辑像素）
///
/// 两道限制取更紧的：
/// - 能力表里的 min/max（组件作者设计的最小可读尺寸与最大合理尺寸）
/// - 工作区边界：宽 ≤ 工作区宽 × 90%，高 ≤ 工作区高 × 80%（docs/11 §8）
///
/// 工作区特别小时保证 `min ≤ max`，不返回非法区间（否则 Win32 的 min/max track 会打架）。
pub fn resize_limits(sizing: &WidgetSizing, area_w: f64, area_h: f64) -> ResizeLimits {
    let max_w = sizing.max_w.min(area_w * 0.9).max(1.0);
    let min_w = sizing.min_w.min(max_w).max(1.0);
    let max_h = sizing.max_h.min(area_h * 0.8).max(1.0);
    let min_h = sizing.min_h.min(max_h).max(1.0);
    ResizeLimits {
        min_w,
        max_w,
        min_h,
        max_h,
    }
}

/* -------------------------------------------------------------------------- */
/* 几何                                                                        */
/* -------------------------------------------------------------------------- */

/// 逻辑像素矩形
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
}

/// 夹进工作区，四周留 `EDGE_MARGIN`；工作区比窗口还小时贴左上角（不返回负坐标）
pub fn clamp_into(rect: Rect, area: Rect) -> Rect {
    let min_x = area.x + EDGE_MARGIN;
    let min_y = area.y + EDGE_MARGIN;
    let max_x = area.right() - rect.w - EDGE_MARGIN;
    let max_y = area.bottom() - rect.h - EDGE_MARGIN;

    Rect {
        x: rect.x.clamp(min_x, max_x.max(min_x)),
        y: rect.y.clamp(min_y, max_y.max(min_y)),
        ..rect
    }
}

/// 两矩形相交面积占 `b` 面积的比例（0.0–1.0）
pub fn overlap_ratio(a: Rect, b: Rect) -> f64 {
    let w = (a.right().min(b.right()) - a.x.max(b.x)).max(0.0);
    let h = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0.0);
    let area_b = b.w * b.h;
    if area_b <= 0.0 {
        return 0.0;
    }
    (w * h / area_b).clamp(0.0, 1.0)
}

/// 给新 widget 找一个落点
///
/// 两条路径，按「用户有没有指定位置」分开：
///
/// - **没指定**（库卡片点「添加」）：从工作区右上角起，**一列一列往下堆**，
///   堆到底再往左开新列。早先是斜着右下步进，实测两枚卡片会互相压住 20–40%
///   （8px 一步、20 步才 160px，横向还被窗口宽度吃掉了）。
/// - **指定了**（拖拽落地）：先夹进工作区，仍与已有实例重叠超过 `OVERLAP_LIMIT`
///   就向右下让几步 —— 用户要的就是那个点，不该被搬太远。
///
/// 试探 20 次仍冲突就接受重叠：挡着了用户会自己拖走，总比「点了没反应」好。
pub fn place_new(
    size: (f64, f64),
    area: Rect,
    existing: &[Rect],
    desired: Option<(f64, f64)>,
) -> Rect {
    let (w, h) = size;
    let conflict = |rect: Rect| {
        existing
            .iter()
            .any(|other| overlap_ratio(rect, *other) > OVERLAP_LIMIT)
    };

    match desired {
        // 指定落点：慢慢让开
        Some((x, y)) => {
            let mut rect = clamp_into(Rect::new(x, y, w, h), area);
            for _ in 0..OVERLAP_TRIES {
                if !conflict(rect) {
                    break;
                }
                rect = clamp_into(
                    Rect::new(rect.x + SNAP_STEP, rect.y + SNAP_STEP, w, h),
                    area,
                );
            }
            rect
        }
        // 默认落点：右上角起，纵向堆叠
        None => {
            let mut rect = clamp_into(
                Rect::new(area.right() - w - 24.0, area.y + 72.0, w, h),
                area,
            );
            for _ in 0..OVERLAP_TRIES {
                if !conflict(rect) {
                    break;
                }
                // 往下挪一格（整高 + 间距），放不下就换左边一列
                let below = rect.y + h + SNAP_STEP;
                if below + h <= area.bottom() - EDGE_MARGIN {
                    rect.y = below;
                } else {
                    rect.x = (rect.x - w - SNAP_STEP).max(area.x + EDGE_MARGIN);
                    rect.y = area.y + 72.0;
                }
            }
            rect
        }
    }
}

/// 逻辑偏移 → 物理绝对坐标
pub fn logical_to_physical(origin: (i32, i32), scale: f64, x: f64, y: f64) -> (f64, f64) {
    (origin.0 as f64 + x * scale, origin.1 as f64 + y * scale)
}

/// 物理绝对坐标 → 逻辑偏移
pub fn physical_to_logical(origin: (i32, i32), scale: f64, px: f64, py: f64) -> (f64, f64) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    (
        (px - origin.0 as f64) / scale,
        (py - origin.1 as f64) / scale,
    )
}

/* -------------------------------------------------------------------------- */
/* 持久化                                                                      */
/* -------------------------------------------------------------------------- */

fn row_to_instance(row: &rusqlite::Row<'_>) -> rusqlite::Result<WidgetInstance> {
    Ok(WidgetInstance {
        id: row.get(0)?,
        kind: row.get(1)?,
        title: row.get(2)?,
        monitor: row.get(3)?,
        x: row.get(4)?,
        y: row.get(5)?,
        w: row.get(6)?,
        h: row.get(7)?,
        visible: row.get::<_, i64>(8)? != 0,
        z: row.get(9)?,
        config: row.get(10)?,
    })
}

const COLS: &str = "id, kind, title, monitor, x, y, w, h, visible, z, config";

/// 列出全部实例（按 z 升序，视觉顺序）
pub fn list() -> Result<Vec<WidgetInstance>, String> {
    let conn = store::lock()?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLS} FROM widget_instances ORDER BY z ASC, created_at ASC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], row_to_instance)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// 取单个实例
pub fn get(id: &str) -> Result<Option<WidgetInstance>, String> {
    let conn = store::lock()?;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLS} FROM widget_instances WHERE id = ?1"
        ))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query_map([id], row_to_instance)
        .map_err(|e| e.to_string())?;
    match rows.next() {
        Some(row) => Ok(Some(row.map_err(|e| e.to_string())?)),
        None => Ok(None),
    }
}

/// 某种类的现有实例数
pub fn count_kind(kind: &str) -> Result<u32, String> {
    let conn = store::lock()?;
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM widget_instances WHERE kind = ?1",
            [kind],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(count as u32)
}

/// 生成下一个实例 id：`widget-<kind 的 label 形式>-<n>`，n 取同类现有最大序号 +1
///
/// 用「最大序号 +1」而不是「数量 +1」：删掉中间那个再添加时，数量会撞号。
pub fn next_id(kind: &str) -> Result<String, String> {
    let conn = store::lock()?;
    let prefix = format!("widget-{}-", kind_slug(kind));
    let mut stmt = conn
        .prepare("SELECT id FROM widget_instances WHERE kind = ?1")
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map([kind], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let max = ids
        .iter()
        .filter_map(|id| id.strip_prefix(&prefix))
        .filter_map(|tail| tail.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    Ok(format!("{prefix}{}", max + 1))
}

/// 把种类 id 变成能进窗口 label 的形式
///
/// Tauri 的 label 只接受字母数字与 `-` `_` `/` `:`，而扩展包的 id 是反域名
/// （`com.example.crypto`）—— 直接拼进 label 会建窗失败。非字母数字一律换成 `-`，
/// 并且**在做过替换时补一个 4 位哈希后缀**：`com.a.b` 与 `com-a.b` 的 slug 撞车，
/// 补哈希后两者不会指向同一个种类。
pub fn kind_slug(kind: &str) -> String {
    let mut slug = String::with_capacity(kind.len() + 5);
    let mut prev_dash = false;
    for c in kind.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed: String = slug.trim_matches('-').chars().take(40).collect();
    let base = if trimmed.is_empty() {
        "ext".to_string()
    } else {
        trimmed.trim_end_matches('-').to_string()
    };
    if base == kind {
        base
    } else {
        format!("{base}-{:04x}", crc32fast::hash(kind.as_bytes()) & 0xffff)
    }
}

/// 插入一个实例
pub fn insert(inst: &WidgetInstance) -> Result<(), String> {
    let conn = store::lock()?;
    conn.execute(
        "INSERT INTO widget_instances
             (id, kind, title, monitor, x, y, w, h, visible, z, config, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        rusqlite::params![
            inst.id,
            inst.kind,
            inst.title,
            inst.monitor,
            inst.x,
            inst.y,
            inst.w,
            inst.h,
            inst.visible as i64,
            inst.z,
            inst.config,
            now_ms(),
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 更新位置 / 尺寸 / 所在显示器
pub fn save_bounds(
    id: &str,
    monitor: Option<&str>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Result<(), String> {
    let conn = store::lock()?;
    conn.execute(
        "UPDATE widget_instances
            SET monitor = ?2, x = ?3, y = ?4, w = ?5, h = ?6
          WHERE id = ?1",
        rusqlite::params![id, monitor, x, y, w, h],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 更新显隐
pub fn set_visible(id: &str, visible: bool) -> Result<(), String> {
    let conn = store::lock()?;
    conn.execute(
        "UPDATE widget_instances SET visible = ?2 WHERE id = ?1",
        rusqlite::params![id, visible as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 更新种类私有参数
pub fn set_config(id: &str, config: &str) -> Result<(), String> {
    let conn = store::lock()?;
    conn.execute(
        "UPDATE widget_instances SET config = ?2 WHERE id = ?1",
        rusqlite::params![id, config],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 删除实例
pub fn remove(id: &str) -> Result<(), String> {
    let conn = store::lock()?;
    conn.execute("DELETE FROM widget_instances WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/* -------------------------------------------------------------------------- */
/* 单测                                                                        */
/* -------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        // 1920×1080 工作区，任务栏占掉底部 40
        Rect::new(0.0, 0.0, 1920.0, 1040.0)
    }

    #[test]
    fn clamp_keeps_inside_with_margin() {
        let out = clamp_into(Rect::new(-500.0, -500.0, 220.0, 96.0), area());
        assert_eq!(out.x, EDGE_MARGIN);
        assert_eq!(out.y, EDGE_MARGIN);

        let out = clamp_into(Rect::new(5000.0, 5000.0, 220.0, 96.0), area());
        assert!(out.right() <= area().right());
        assert!(out.bottom() <= area().bottom());
    }

    #[test]
    fn clamp_on_tiny_area_pins_top_left() {
        // 工作区比窗口还小：max < min，不能返回负坐标也不能 panic
        let tiny = Rect::new(0.0, 0.0, 100.0, 50.0);
        let out = clamp_into(Rect::new(300.0, 300.0, 220.0, 96.0), tiny);
        assert_eq!(out.x, EDGE_MARGIN);
        assert_eq!(out.y, EDGE_MARGIN);
    }

    #[test]
    fn overlap_ratio_is_relative_to_b() {
        let a = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert!((overlap_ratio(a, a) - 1.0).abs() < 1e-9);
        assert_eq!(overlap_ratio(Rect::new(500.0, 0.0, 10.0, 10.0), a), 0.0);
        // 一半重叠
        let half = Rect::new(50.0, 0.0, 100.0, 100.0);
        assert!((overlap_ratio(half, a) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn place_new_avoids_existing_by_stepping() {
        let size = (220.0, 96.0);
        let first = place_new(size, area(), &[], None);
        // 指定落点与已有实例完全重合时应被推开
        let second = place_new(size, area(), &[first], Some((first.x, first.y)));
        assert!(overlap_ratio(second, first) <= OVERLAP_LIMIT);
        assert!(second.x > first.x || second.y > first.y);
    }

    #[test]
    fn place_new_stacks_downward_by_default() {
        // 不给落点时应该「同一列往下堆」：x 不变、y 至少隔一整个高度、完全不重叠。
        // 斜着右下步进的老算法在这里会得到 x 也变化的第二张，且两枚卡片互相压住。
        let size = (220.0, 96.0);
        let first = place_new(size, area(), &[], None);
        let second = place_new(size, area(), &[first], None);
        assert_eq!(second.x, first.x);
        assert!(second.y >= first.bottom());
        assert_eq!(overlap_ratio(second, first), 0.0);
    }

    #[test]
    fn place_new_gives_up_after_tries_without_panic() {
        // 把整个工作区铺满，必然一直冲突；跑满 20 次后接受重叠
        let size = (220.0, 96.0);
        let mut existing = Vec::new();
        let mut x = 0.0;
        while x < 1920.0 {
            let mut y = 0.0;
            while y < 1040.0 {
                existing.push(Rect::new(x, y, 220.0, 96.0));
                y += 96.0;
            }
            x += 220.0;
        }
        let out = place_new(size, area(), &existing, Some((100.0, 100.0)));
        assert!(out.x.is_finite() && out.y.is_finite());
        assert!(out.right() <= area().right());
    }

    #[test]
    fn logical_physical_roundtrip() {
        let origin = (1920, 0);
        let scale = 1.5;
        let (px, py) = logical_to_physical(origin, scale, 100.0, 40.0);
        assert_eq!((px, py), (1920.0 + 150.0, 60.0));
        let (lx, ly) = physical_to_logical(origin, scale, px, py);
        assert!((lx - 100.0).abs() < 1e-9);
        assert!((ly - 40.0).abs() < 1e-9);
    }

    #[test]
    fn dpi_change_keeps_logical_offset() {
        // 同一逻辑偏移在 125% 与 150% 下应落到不同物理点，但换回来偏移不变
        let origin = (0, 0);
        let a = logical_to_physical(origin, 1.25, 300.0, 200.0);
        let b = logical_to_physical(origin, 1.5, 300.0, 200.0);
        assert!(b.0 > a.0 && b.1 > a.1);
        assert!((physical_to_logical(origin, 1.5, b.0, b.1).0 - 300.0).abs() < 1e-9);
    }

    #[test]
    fn capability_covers_builtin_table() {
        for (id, _, _) in BUILTIN {
            let cap = capability(id).expect("内置种类必须有能力声明");
            assert_eq!(cap.id, *id);
            assert!(cap.sizing.w > 0.0 && cap.sizing.h > 0.0);
        }
        assert!(capability("nope").is_none());
        assert_eq!(kinds().len(), BUILTIN.len());
    }

    #[test]
    fn dock_has_instance_limit() {
        assert_eq!(capability("dock").unwrap().max_instances, Some(9));
        assert_eq!(capability("clock").unwrap().max_instances, None);
    }

    #[test]
    fn builtin_capabilities_declare_fit_and_resize() {
        let clock = capability("clock").unwrap();
        assert_eq!(clock.sizing.mode, "fixed");
        assert_eq!(clock.sizing.fit, "scale");
        assert_eq!(clock.resizable, "both");
        let sys = capability("sys").unwrap();
        assert_eq!(sys.sizing.mode, "fixed");
        assert_eq!(sys.sizing.fit, "responsive");
        assert_eq!(sys.resizable, "both");
        let disk = capability("disk").unwrap();
        assert_eq!(disk.sizing.mode, "fixed");
        assert_eq!(disk.sizing.fit, "responsive");
        assert_eq!(disk.resizable, "both");
        let dock = capability("dock").unwrap();
        assert_eq!(dock.sizing.mode, "content-height");
        assert_eq!(dock.sizing.fit, "responsive");
        assert_eq!(dock.resizable, "horizontal");
    }

    #[test]
    fn extension_capability_uses_manifest_fit_and_derives_resize_limits() {
        let make = |fit_json: &str| {
            let raw = format!(
                r#"{{
                    "schema": 1,
                    "id": "com.example.demo",
                    "name": "演示",
                    "version": "1.0.0",
                    "size": {{ "w": 240, "h": 100 }}
                    {fit_json},
                    "view": {{ "type": "text", "text": "hi" }}
                }}"#
            );
            let manifest: crate::petwidget::Manifest =
                serde_json::from_str(&raw).expect("清单应能解析");
            let installed = crate::petwidget::Installed {
                id: "com.example.demo".to_string(),
                name: "演示".to_string(),
                version: "1.0.0".to_string(),
                dir: std::path::PathBuf::from("."),
                manifest,
                thumbnail: None,
                replaced: false,
            };
            extension_capability(&installed)
        };

        // 不写 fit：缺省 scale，仍允许自由拉伸（范围按基准尺寸推导）
        let plain = make("");
        assert_eq!(plain.sizing.fit, "scale");
        assert_eq!(plain.resizable, "both");
        assert_eq!((plain.sizing.w, plain.sizing.h), (240.0, 100.0));
        assert_eq!(plain.sizing.min_w, 144.0);
        assert_eq!(plain.sizing.max_w, 720.0);
        assert_eq!(plain.sizing.min_h, 90.0);
        assert_eq!(plain.sizing.max_h, 300.0);

        let responsive = make(r#","fit": "responsive""#);
        assert_eq!(responsive.sizing.fit, "responsive");
    }

    #[test]
    fn dock_defaults_to_follow_pet() {
        let cfg = default_config("dock");
        assert_eq!(config_anchor(&cfg), "follow-pet-right");
        assert_eq!(config_str(&cfg, "group").as_deref(), Some("默认"));
        // 非坞种类不给默认锚点，前端看到的是空对象
        assert_eq!(default_config("clock"), "{}");
    }

    #[test]
    fn config_anchor_falls_back_to_free() {
        // 空串、坏 JSON、缺键都当 free：宁可留在原地，也别突然跳到宠物旁边
        assert_eq!(config_anchor(""), "free");
        assert_eq!(config_anchor("{oops"), "free");
        assert_eq!(config_anchor(r#"{"group":"工作"}"#), "free");
    }

    #[test]
    fn with_config_str_keeps_other_keys() {
        let out = with_config_str(
            r#"{"anchor":"follow-pet-right","group":"游戏"}"#,
            "anchor",
            "free",
        );
        assert_eq!(config_anchor(&out), "free");
        assert_eq!(config_str(&out, "group").as_deref(), Some("游戏"));
    }

    #[test]
    fn dock_width_matches_column_math() {
        // 单列 + 不显示名称必须还是 56：第 3 步的窗口宽、贴宠物的 12px 间距都是这个数
        assert_eq!(dock_width(1, false), 56.0);
        assert_eq!(dock_width(2, false), 104.0);
        // 「显示名称」多给一行字的宽度，单列正好 72（docs/11 §7）
        assert_eq!(dock_width(1, true), 72.0);
        // 越界列数收进 1..64（4 列不再是封顶：上限按工作区宽算）
        assert_eq!(dock_width(0, false), 56.0);
        assert_eq!(dock_width(9, false), 440.0);
        assert_eq!(dock_width(999, false), 48.0 * 64.0 + 8.0);
    }

    #[test]
    fn dock_cols_limit_follows_work_area_ninety_percent() {
        // 3440 工作区：90% = 3096，扣 8px 内边距 → 64 列硬顶
        assert_eq!(dock_cols_limit(3440.0, false), 64);
        // 1920 工作区：90% = 1728，扣 8 → floor(1720/48)=35 列
        assert_eq!(dock_cols_limit(1920.0, false), 35);
        // 带名称多扣 16px：1920 → floor(1704/48)=35 仍 35；窄屏能看出差别
        assert_eq!(dock_cols_limit(600.0, false), 11);
        assert_eq!(dock_cols_limit(600.0, true), 10);
        // 极端小工作区至少给 1 列，不返回 0
        assert_eq!(dock_cols_limit(10.0, true), 1);
        assert_eq!(dock_cols_limit(f64::NAN, false), 1);
    }

    #[test]
    fn resize_limits_clamp_by_work_area_and_keep_min_le_max() {
        let clock = capability("clock").unwrap().sizing;
        let area = resize_limits(&clock, 3440.0, 1440.0);
        assert_eq!(area.min_w, 160.0);
        assert_eq!(area.max_w, 600.0);
        assert_eq!(area.max_h, 320.0);

        // 小屏：时钟 max_w 不因工作区变（600 < 0.9×工作区），但高度被 80% 压住
        let small = resize_limits(&clock, 800.0, 200.0);
        assert_eq!(small.max_w, 600.0);
        assert_eq!(small.max_h, 160.0);

        // 极窄工作区：max 被压到工作区以下，min 必须跟着收，不能 min > max
        let tiny = resize_limits(&clock, 100.0, 50.0);
        assert!(tiny.min_w <= tiny.max_w && tiny.min_h <= tiny.max_h);
        assert!(tiny.max_w <= 90.0 && tiny.max_h <= 40.0);

        // 坞的宽度上限来自工作区 90%；高度上限来自 80%
        let dock = capability("dock").unwrap().sizing;
        let d = resize_limits(&dock, 3440.0, 1440.0);
        assert!((d.max_w - 3096.0).abs() < 1e-6);
        assert!((d.max_h - 1152.0).abs() < 1e-6);
    }

    #[test]
    fn config_u32_roundtrip_and_fallback() {
        let cfg = with_config_u32(r#"{"group":"工作"}"#, "cols", 3);
        assert_eq!(config_u32(&cfg, "cols", 1), 3);
        // 缺键、坏 JSON、类型不对一律回落默认值
        assert_eq!(config_u32("", "cols", 2), 2);
        assert_eq!(config_u32(r#"{"cols":"two"}"#, "cols", 1), 1);
        // 负数不是 u64，同样回落
        assert_eq!(config_u32(r#"{"cols":-1}"#, "cols", 1), 1);
    }

    #[test]
    fn kind_slug_keeps_builtin_ids_and_sanitizes_extensions() {
        // 内置种类的实例 id 必须原样不变（老库里的 widget-clock-1 不能变成别的）
        assert_eq!(super::kind_slug("clock"), "clock");
        assert_eq!(super::kind_slug("dock"), "dock");

        // 反域名要变成合法 label，且带哈希后缀避免 slug 撞车
        let slug = super::kind_slug("com.example.crypto");
        assert!(slug.starts_with("com-example-crypto-"), "{slug}");
        assert!(slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert!(slug.len() <= 46, "{slug}");

        // 两个 slug 相同的不同包必须得到不同的 label
        assert_ne!(
            super::kind_slug("com.a.b"),
            super::kind_slug("com-a.b"),
            "slug 撞车时必须靠哈希后缀分开"
        );
    }

    #[test]
    fn contributed_widget_capability_uses_builtin_base_and_options() {
        let w = crate::extensions::WidgetContribution {
            id: "my-clock".into(),
            title: "我的时钟".into(),
            kind: "builtin.clock".into(),
            options: Some(serde_json::json!({ "h24": true })),
            size: Some(crate::extensions::WidgetSize { w: 300.0, h: 120.0 }),
            entry: None,
            contract: None,
        };
        let cap = contributed_capability("com.example.demo", "演示扩展", "1.2.0", &w)
            .expect("clock 贡献应可生成能力");
        assert_eq!(cap.id, "contrib:com.example.demo:my-clock");
        assert_eq!(cap.source, "extension");
        assert_eq!(cap.base_kind.as_deref(), Some("clock"));
        assert_eq!(cap.extension_id.as_deref(), Some("com.example.demo"));
        assert_eq!((cap.sizing.w, cap.sizing.h), (300.0, 120.0));
        assert_eq!(cap.sizing.fit, "scale");
        assert_eq!(cap.version.as_deref(), Some("1.2.0"));

        // 不支持的宿主种类 / 非 builtin 前缀都拒绝
        let bad = crate::extensions::WidgetContribution {
            kind: "builtin.notes".into(),
            ..w.clone()
        };
        assert!(contributed_capability("com.example.demo", "演示", "1.0.0", &bad).is_none());
        let script = crate::extensions::WidgetContribution {
            kind: "script".into(),
            ..w
        };
        assert!(contributed_capability("com.example.demo", "演示", "1.0.0", &script).is_none());
    }

    #[test]
    fn contributed_kind_roundtrips_and_slug_is_label_safe() {
        let kind = contributed_kind("com.example.demo", "my-clock");
        assert_eq!(
            split_contributed_kind(&kind),
            Some(("com.example.demo", "my-clock"))
        );
        assert_eq!(split_contributed_kind("contrib:only"), None);
        assert_eq!(split_contributed_kind("clock"), None);
        let slug = kind_slug(&kind);
        assert!(slug.starts_with("contrib-"), "{slug}");
        assert!(slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }
}
