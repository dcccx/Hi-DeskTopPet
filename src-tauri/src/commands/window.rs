//! 窗口相关命令
//!
//! 重点：`toggle_click_through` 实现「点击穿透」。
//! Windows 的穿透是窗口级的（WS_EX_TRANSPARENT），WebView2 无法做像素级判断，
//! 因此采用「角色包围盒收紧窗口 + 可选整窗穿透 + 全局热键临时恢复」的组合方案
//! （详见 docs/02-UI-UX.md §8 与 docs/01-ARCHITECTURE.md §8）。

use serde::Serialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

/// 「重置后需要重新贴到右下角」的一次性意图
///
/// 重置要先改缩放、再让**宠物窗口自己**按新缩放重排（它才知道内容包围盒），
/// 重排完才能拿到最终尺寸去贴右下角。顺序反了的话，重排会保持中心不动，
/// 窗口横向就漂移了。这里用一个进程内标记传递意图，不写进用户配置。
static ANCHOR_BOTTOM_RIGHT: AtomicBool = AtomicBool::new(false);

#[derive(Serialize, Clone)]
pub struct WindowInfo {
    pub role: String,
    pub label: String,
    pub click_through: bool,
}

/// 返回当前调用窗口的信息
#[tauri::command]
pub fn window_info(window: tauri::Window) -> Result<WindowInfo, String> {
    let label = window.label().to_string();
    Ok(WindowInfo {
        role: label.clone(),
        label,
        click_through: false,
    })
}

/// 设置整窗点击穿透（**始终作用于宠物窗口**）
///
/// 实现：Tauri 2 官方提供 `set_ignore_cursor_events`，
/// 底层在 Windows 上对应 WS_EX_TRANSPARENT，在 macOS/Linux 上也有对应实现。
/// 比手写 FFI 更稳，且跨平台可用。
///
/// 目标窗口写死 `pet`：设置页也会调这个命令，如果作用在「调用方窗口」上，
/// 用户一开穿透就把设置窗口自己点死，再也关不掉。
///
/// 状态以配置为唯一真源（不是内存里的原子量）：右键菜单、设置页、热键都会改它，
/// 各自存一份状态迟早对不上。
#[tauri::command]
pub fn set_click_through(app: AppHandle, enabled: bool) -> Result<bool, String> {
    apply_click_through(&app, enabled)
}

/// 翻转点击穿透，返回翻转后的状态
#[tauri::command]
pub fn toggle_click_through(app: AppHandle) -> Result<bool, String> {
    let cfg = crate::commands::config::get_config().unwrap_or_default();
    apply_click_through(&app, !cfg.click_through.unwrap_or(false))
}

pub(crate) fn apply_click_through<R: tauri::Runtime>(
    app: &AppHandle<R>,
    enabled: bool,
) -> Result<bool, String> {
    crate::commands::config::patch_and_emit(app, json!({ "clickThrough": enabled }))?;

    if let Some(win) = app.get_webview_window("pet") {
        win.set_ignore_cursor_events(enabled)
            .map_err(|e| e.to_string())?;
    }

    let _ = app.emit(
        "window:click-through",
        WindowInfo {
            role: "pet".into(),
            label: "pet".into(),
            click_through: enabled,
        },
    );

    Ok(enabled)
}

/// 重置宠物：缩放回 100%、位置回到工作区右下角
///
/// 这是「把宠物找回来」的兜底：位置被拖到屏幕外、或者放大到看不清时用它。
#[tauri::command]
pub fn reset_pet(app: AppHandle) -> Result<(), String> {
    let cfg = crate::commands::config::get_config().unwrap_or_default();
    let already_default = (cfg.pet_scale.unwrap_or(1.0) - 1.0).abs() < 0.001;

    crate::commands::config::patch_and_emit(&app, json!({ "petScale": 1.0 }))?;

    if already_default {
        // 缩放没变就不会触发重排，直接贴右下角
        return crate::windows::move_to_bottom_right(&app, "pet").map_err(|e| e.to_string());
    }

    // 交给下一次 `set_pet_frame`（宠物窗口重排完成）去贴边，保证用的是最终尺寸
    ANCHOR_BOTTOM_RIGHT.store(true, Ordering::SeqCst);
    Ok(())
}

/// 重排完成后若存在「贴右下角」意图，就地完成并清除
pub fn take_anchor_intent() -> bool {
    ANCHOR_BOTTOM_RIGHT.swap(false, Ordering::SeqCst)
}

/// 按内容调整宠物窗口尺寸（逻辑像素）
#[tauri::command]
pub fn set_pet_frame(
    app: AppHandle,
    width: f64,
    height: f64,
    keep_position: Option<bool>,
) -> Result<(), String> {
    crate::windows::resize_pet_frame(&app, width, height, keep_position.unwrap_or(false))
        .map_err(|e| e.to_string())?;

    // 「重置」触发的重排：此时窗口已是最终尺寸，贴边才准
    if take_anchor_intent() {
        crate::windows::move_to_bottom_right(&app, "pet").map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 弹出宠物右键菜单（原生菜单，位置由系统取光标处）
///
/// **必须是 `async fn`**：同步命令会在主线程的 WebView2 IPC 回调里执行，
/// 直接 `popup_menu` 会让 `TrackPopupMenu` 模态循环跑在 tao 事件处理器之外 ——
/// 菜单打开期间其它线程投递的建窗请求不会被 tao 缓冲，反而会在菜单循环里被
/// 立刻派发到主线程执行，wry 建 WebView2 卡死在 `wait_with_pump`，主线程冻结。
/// 改走 `show_native_menu` 排进 tao 事件处理器弹出，详见该函数注释。
#[tauri::command]
pub async fn show_pet_menu(app: AppHandle) -> Result<(), String> {
    crate::windows::show_native_menu(app, crate::commands::menu::show_pet_menu).await
}

/// 播放当前皮肤的一个预设动作
///
/// 这是「动作」的对外接口：右键菜单走的是同一条通道（`menu::emit_action`），
/// 将来的桌面交互事件、小工具与 AI 只需调这个命令，不必理解渲染器差异。
/// `action_id` 用 `skins::ActionSpec.id`（如 `spine:idle` / `live2d:motion:TapBody`），
/// 也可以用保留值 `__idle__` 回到待机。
#[tauri::command]
pub fn pet_play_action(app: AppHandle, action_id: String) -> Result<(), String> {
    crate::commands::menu::emit_action(&app, &action_id);
    Ok(())
}

/// 列出当前皮肤可播放的动作（供工具 / AI 先问「你能做什么」再决定播哪个）
#[tauri::command]
pub fn pet_actions() -> Result<serde_json::Value, String> {
    let cfg = crate::commands::config::get_config().unwrap_or_default();
    let Some(skin_id) = cfg.current_skin.clone() else {
        return Ok(json!({ "skinId": null, "actions": [] }));
    };
    let record = crate::library::get(&skin_id)?;
    Ok(match record {
        Some(record) => json!({ "skinId": record.id, "actions": record.actions }),
        None => json!({ "skinId": skin_id, "actions": [] }),
    })
}

/// 把外部别名归一成前端 `PetCueKind` 的规范拼写（camelCase）
fn canonical_cue(raw: &str) -> Option<&'static str> {
    Some(match raw.trim() {
        "click" => "click",
        "doubleClick" | "doubleclick" | "double_click" => "doubleClick",
        "dragEnd" | "dragend" | "drag_end" => "dragEnd",
        "think" => "think",
        "drop" => "drop",
        "success" => "success",
        "error" => "error",
        "idle" | "reset" => "idle",
        _ => return None,
    })
}

/// 触发一个语义表演 cue
///
/// 与 `pet_play_action` 并列的「高层入口」：调用方说意图（AI 思考 `think`、
/// 拖图标到宠物 `drop`、处理完成 `success`、失败 `error`），由前端按当前皮肤
/// 的命名池挑动作或表情。`hold_sec` 省略时语义 cue 的循环动作保持到下一次
/// cue / 回待机；传了就定时让回。未知 cue 直接报错，不静默丢。
#[tauri::command]
pub fn pet_cue(app: AppHandle, cue: String, hold_sec: Option<f64>) -> Result<(), String> {
    let Some(canonical) = canonical_cue(&cue) else {
        return Err(format!("不认识的表演 cue: {cue}"));
    };
    crate::commands::menu::emit_cue(&app, canonical, hold_sec);
    Ok(())
}

/// 设置窗口位置（物理像素）
#[tauri::command]
pub fn set_window_position(
    app: AppHandle,
    window: tauri::Window,
    x: f64,
    y: f64,
) -> Result<(), String> {
    let label = window.label().to_string();
    crate::windows::set_position(&app, &label, x, y).map_err(|e| e.to_string())
}

/// 获取窗口位置（物理像素）
#[tauri::command]
pub fn get_window_position(app: AppHandle, window: tauri::Window) -> Result<(f64, f64), String> {
    let label = window.label().to_string();
    crate::windows::get_position(&app, &label).ok_or_else(|| "窗口不存在".to_string())
}

/// 穿透救命键的当前状态
///
/// 为什么要报给前端：注册失败（组合被别的软件占了）时用户会以为「有事按热键」，
/// 实际上按了没反应。设置页把它显示出来，至少不骗人。
#[derive(Serialize, Clone)]
pub struct HotkeyStatus {
    pub shortcut: Option<String>,
    pub registered: bool,
}

#[tauri::command]
pub fn passthrough_hotkey() -> HotkeyStatus {
    let shortcut = crate::hotkey::active();
    HotkeyStatus {
        registered: shortcut.is_some(),
        shortcut,
    }
}

#[cfg(test)]
mod tests {
    use super::canonical_cue;

    #[test]
    fn cue_aliases_normalize_to_frontend_names() {
        assert_eq!(canonical_cue("click"), Some("click"));
        assert_eq!(canonical_cue("doubleclick"), Some("doubleClick"));
        assert_eq!(canonical_cue(" double_click "), Some("doubleClick"));
        assert_eq!(canonical_cue("dragend"), Some("dragEnd"));
        assert_eq!(canonical_cue("reset"), Some("idle"));
        assert_eq!(canonical_cue("think"), Some("think"));
        assert_eq!(canonical_cue("nope"), None);
    }
}
