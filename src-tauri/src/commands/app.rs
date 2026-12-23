//! 应用级信息与系统集成命令
//!
//! 「关于」页需要版本与数据目录，「通用」页需要开机自启。这些都不是业务状态，
//! 单独开一个模块，避免塞进 `config.rs` 或 `window.rs` 里越搅越乱。

use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::config;

/// 待设置窗口认领的「定位到某个小工具实例」目标
///
/// 用「先存后取」而不是只在事件里传 id：设置窗口可能是**刚创建**的，
/// 那一刻前端还没挂监听，直接 emit 会丢；窗口挂载后主动来取一次就能拿到。
/// 已有窗口时事件先到，处理函数同样来取一次并清空，两边不会重复触发。
static SETTINGS_FOCUS: OnceLock<Mutex<Option<String>>> = OnceLock::new();

/// 待设置窗口认领的「打开到哪一页」目标（与 focus id 同样的先存后取模式）
static SETTINGS_PAGE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn settings_focus() -> &'static Mutex<Option<String>> {
    SETTINGS_FOCUS.get_or_init(|| Mutex::new(None))
}

/// 关于页展示的应用信息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    /// 配置库所在目录（`data.db` 就在里面）
    pub data_dir: String,
    pub os: String,
    pub arch: String,
    /// 当前是否为 debug 构建 —— 关于页据此说明「日志只在终端可见」
    pub debug: bool,
}

#[tauri::command]
pub fn app_info<R: Runtime>(app: AppHandle<R>) -> Result<AppInfo, String> {
    let pkg = app.package_info();
    let data_dir = crate::paths::app_data_dir(&app)?;

    Ok(AppInfo {
        name: pkg.name.clone(),
        version: pkg.version.to_string(),
        data_dir: data_dir.display().to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        debug: cfg!(debug_assertions),
    })
}

/// 在资源管理器里打开数据目录
///
/// 用户要备份 / 挪走 `data.db` 时不必自己猜 `%APPDATA%` 下的哪一层。
#[tauri::command]
pub fn open_data_dir<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    let dir = crate::paths::app_data_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建数据目录失败: {e}"))?;
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(|e| format!("打开目录失败: {e}"))
}

/* -------------------------------------------------------------------------- */
/* 打开其它窗口                                                                */
/* -------------------------------------------------------------------------- */

/// 打开（或聚焦）库 / 聊天 / 设置窗口
///
/// 设置页需要「打开小工具库」按钮，但在此之前只有托盘的 `menu_event` 能开库窗口，
/// 前端没有任何通道。这里只放行三个非宠物窗口 —— 宠物窗口的显隐归托盘与热键管，
/// 从设置页去开它没有使用场景，放进来只会多一个能把它藏起来的地方。
///
/// **必须是 `async fn`**：同步命令会在命令线程里直接调 `WebviewWindowBuilder::build()`，
/// 而建窗要等主线程处理、主线程又在等命令返回 —— 死锁。实测症状是窗口建了一半就停住：
/// `IsWindowVisible == 0`、位置停在默认坐标，日志里没有错误，整个应用像卡死
/// （同 `widget_add` / `dock_form_open`，双击宠物唤起聊天窗踩过）。
#[tauri::command]
pub async fn open_app_window(app: AppHandle, role: String) -> Result<(), String> {
    open_app_window_impl(&app, &role)
}

/// `open_app_window` 的泛型内核（供非命令调用方复用）
pub fn open_app_window_impl<R: Runtime>(app: &AppHandle<R>, role: &str) -> Result<(), String> {
    let role = match role {
        "library" => crate::windows::WindowRole::Library,
        "chat" => crate::windows::WindowRole::Chat,
        "settings" => crate::windows::WindowRole::Settings,
        other => return Err(format!("不支持从设置页打开「{other}」")),
    };
    crate::windows::show_window(app, role).map_err(|e| format!("打开窗口失败: {e}"))
}

/// 打开设置窗口的「小工具」页并定位到指定实例（扩展右键菜单「参数…」）
pub fn open_widget_params<R: Runtime>(app: &AppHandle<R>, widget_id: &str) -> Result<(), String> {
    if crate::widgets::get(widget_id)
        .map_err(|e| format!("读取小工具失败: {e}"))?
        .is_none()
    {
        return Err("小工具实例不存在".to_string());
    }
    *settings_focus().lock().unwrap_or_else(|p| p.into_inner()) = Some(widget_id.to_string());
    crate::windows::show_window(app, crate::windows::WindowRole::Settings)
        .map_err(|e| format!("打开设置窗口失败: {e}"))?;
    // 已有窗口时立刻触发；刚创建时事件会丢，由前端挂载后的 `settings_take_focus` 兜底
    let _ = app.emit_to("settings", "settings:focus-widget", widget_id);
    Ok(())
}

/// 前端认领「打开到哪个小工具」的目标（取走即清空，避免下次打开设置还停在这一行）
#[tauri::command]
pub fn settings_take_focus() -> Option<String> {
    settings_focus()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
}

/// 设置页的合法页面 id（与前端 `SettingsWindow` 的 PAGES 表保持一致）
const SETTINGS_PAGES: [&str; 11] = [
    "pet",
    "growth",
    "ai",
    "tools",
    "dock",
    "skins",
    "extensions",
    "appearance",
    "general",
    "shortcuts",
    "about",
];

fn settings_page() -> &'static Mutex<Option<String>> {
    SETTINGS_PAGE.get_or_init(|| Mutex::new(None))
}

/// 打开设置窗口并跳到指定页（聊天窗「打开 AI 设置」用）
///
/// 与「小工具参数…」一样先存目标再 emit：设置窗口可能刚创建，前端还没挂监听，
/// 挂载后会主动 `settings_take_page` 认领。
///
/// **必须是 `async fn`**：设置窗口首次创建时同样是建窗，同步命令会与主线程互等死锁
/// （见 `open_app_window` 注释）。
#[tauri::command]
pub async fn open_settings_page(app: AppHandle, page: String) -> Result<(), String> {
    open_settings_page_impl(&app, &page)
}

/// `open_settings_page` 的泛型内核
pub(crate) fn open_settings_page_impl<R: Runtime>(
    app: &AppHandle<R>,
    page: &str,
) -> Result<(), String> {
    let page = page.trim().to_string();
    if !SETTINGS_PAGES.contains(&page.as_str()) {
        return Err(format!("不认识的设置页：{page}"));
    }
    *settings_page().lock().unwrap_or_else(|p| p.into_inner()) = Some(page.clone());
    crate::windows::show_window(app, crate::windows::WindowRole::Settings)
        .map_err(|e| format!("打开设置窗口失败: {e}"))?;
    let _ = app.emit_to("settings", "settings:open-page", &page);
    Ok(())
}

/// 前端认领「打开到哪一页」（取走即清空）
#[tauri::command]
pub fn settings_take_page() -> Option<String> {
    settings_page()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take()
}

/* -------------------------------------------------------------------------- */
/* 开机自启                                                                    */
/* -------------------------------------------------------------------------- */

/// 读操作系统的自启注册状态
///
/// **不读配置**：用户可能在任务管理器里直接禁用了自启项，那时配置说「开」而系统说「关」。
/// 以系统为准，界面才不会骗人。
#[tauri::command]
pub fn autostart_status<R: Runtime>(app: AppHandle<R>) -> Result<bool, String> {
    app.autolaunch()
        .is_enabled()
        .map_err(|e| format!("读取开机自启状态失败: {e}"))
}

#[tauri::command]
pub fn set_autostart<R: Runtime>(app: AppHandle<R>, enabled: bool) -> Result<bool, String> {
    let manager = app.autolaunch();
    if enabled {
        manager
            .enable()
            .map_err(|e| format!("开启开机自启失败: {e}"))?;
    } else {
        manager
            .disable()
            .map_err(|e| format!("关闭开机自启失败: {e}"))?;
    }
    manager
        .is_enabled()
        .map_err(|e| format!("确认开机自启状态失败: {e}"))
}

/* -------------------------------------------------------------------------- */
/* 恢复默认                                                                    */
/* -------------------------------------------------------------------------- */

/// 把配置整份清空，返回清空后的配置
///
/// 只清 `config` 这一条 kv：皮肤列表、坞条目、widget 实例都在各自的表里，
/// 「恢复全部默认」不该顺手删掉用户攒了半天的坞图标。
#[tauri::command]
pub fn reset_config<R: Runtime>(app: AppHandle<R>) -> Result<config::AppConfig, String> {
    config::reset(&app)
}
