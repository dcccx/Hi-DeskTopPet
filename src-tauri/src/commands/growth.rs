//! 宠物养成命令（docs/15-PET-GROWTH.md）
//!
//! 纯逻辑在 `crate::growth`；这里只做当前宠物库包装、皮肤图鉴拼装与参数转发。

use tauri::{AppHandle, Runtime};

use crate::growth::{self, GrowthActionResult, GrowthSkinItem, GrowthSnapshot};

/// 当前已导入皮肤（图鉴用），标出正在使用的那一款
fn current_skins() -> Vec<GrowthSkinItem> {
    let current = crate::commands::config::get_config()
        .ok()
        .and_then(|cfg| cfg.current_skin);
    crate::library::list()
        .unwrap_or_default()
        .into_iter()
        .map(|record| GrowthSkinItem {
            current: current.as_deref() == Some(record.id.as_str()),
            id: record.id,
            name: record.name,
        })
        .collect()
}

/// 当前宠物的养成档案快照（等级 / 今日互动 / 成就 / 皮肤图鉴）
#[tauri::command]
pub fn growth_get<R: Runtime>(app: AppHandle<R>) -> Result<GrowthSnapshot, String> {
    let now = crate::localtime::now_ms();
    let skins = current_skins();
    crate::pet::with_current_db(&app, |conn| growth::snapshot_with(conn, &skins, now))
}

/// 记录一次养成互动（pet / feed / play；chat / task 由事件自动记录）
#[tauri::command]
pub fn growth_action<R: Runtime>(
    app: AppHandle<R>,
    action: String,
) -> Result<GrowthActionResult, String> {
    let now = crate::localtime::now_ms();
    crate::pet::with_current_db(&app, |conn| growth::record_action_with(conn, &action, now))
}
