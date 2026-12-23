//! 扩展沙箱 / 权限相关命令（E1）
//!
//! 纯逻辑在 `crate::permissions`；这里只做参数转发、事件广播与审计导出。

use std::path::Path;

use serde_json::Value;
use tauri::{AppHandle, Emitter};

use crate::permissions::{self, AuditEntry, CrashOutcome, RuntimeState};

/// 当前需要加载的运行时扩展（已启用、有 runtime.entry）及其入口脚本
#[tauri::command]
pub fn extension_runtime_state() -> Result<RuntimeState, String> {
    permissions::runtime_state()
}

/// 沙箱桥调用：权限裁决、审批、能力执行与审计都在 Rust 侧完成
#[tauri::command]
pub async fn extension_bridge_call(
    app: AppHandle,
    id: String,
    method: String,
    params: Option<Value>,
) -> Result<Value, String> {
    permissions::bridge_call(app, id, method, params.unwrap_or(Value::Null)).await
}

/// 审批窗口回传结果（`allow_once` / `allow_always` / `deny`）
#[tauri::command]
pub fn extension_approval_respond(request_id: String, decision: String) -> Result<(), String> {
    permissions::respond_approval(&request_id, &decision)
}

/// 扩展日志（bridge.log），会清洗并限流后写入宿主日志
#[tauri::command]
pub fn extension_log(id: String, level: String, message: String) {
    permissions::extension_log(&id, &level, &message);
}

/// 脚本型小工具的运行时信息（入口脚本 + 权限声明），给 `widget-contrib-*` 窗口起沙箱 Worker
#[tauri::command]
pub fn extension_script_widget(
    id: String,
    widget_id: String,
) -> Result<permissions::RuntimeExtension, String> {
    permissions::script_widget_state(&id, &widget_id)
}

/// 前端 Worker 崩溃回报：连续崩溃达到阈值自动禁用该扩展
#[tauri::command]
pub fn extension_crash_report(
    app: AppHandle,
    id: String,
    detail: String,
) -> Result<CrashOutcome, String> {
    permissions::report_crash(&app, &id, &detail)
}

/// 权限审计日志（最新在前，最多 500 条）
#[tauri::command]
pub fn extension_audit_list(limit: Option<u32>) -> Result<Vec<AuditEntry>, String> {
    permissions::list_audit(limit.unwrap_or(100) as usize)
}

/// 导出审计日志为 CSV（UTF-8 BOM，Excel 可直接打开）
#[tauri::command]
pub fn extension_audit_export(path: String) -> Result<u64, String> {
    permissions::export_audit(Path::new(&path))
}

/// 是否已「一键禁用所有第三方扩展」
#[tauri::command]
pub fn extension_all_disabled() -> bool {
    permissions::all_disabled()
}

/// 切换「一键禁用所有第三方扩展」；切换后广播 extension:changed 让运行时重载
#[tauri::command]
pub fn extension_set_all_disabled(app: AppHandle, disabled: bool) -> Result<bool, String> {
    let value = permissions::set_all_disabled(disabled)?;
    let _ = app.emit("extension:changed", ());
    Ok(value)
}
