//! 小工具能力契约与 AI 互通命令（Widget Broker，P0；docs/11 §26）
//!
//! - `agent_widget_catalog`：给前端拼系统提示词的小工具能力目录（已导出且未被关闭的实例）；
//! - `widget_ai_overview` / `widget_ai_set_enabled`：设置页「AI 可调用的小工具」总览与开关。
//!
//! AI 实际调用（`list_widgets` / `widget_describe` / `widget_read` / `widget_call`）走
//! `agent_call`（工具白名单、审批、审计都在 `agent.rs` + `widget_ai` 完成）。

use serde_json::Value;
use tauri::{AppHandle, Runtime};

use crate::widget_ai::{self, WidgetAiInstance, WidgetAiSetting};

/// 已向 AI 导出的小工具实例目录（给前端系统提示词用）
///
/// P2：主库 kv `widget_ai_context_summary` 开启时附带每条实例的状态摘要（`context`）。
#[tauri::command]
pub fn agent_widget_catalog<R: Runtime>(
    app: AppHandle<R>,
) -> Result<Vec<WidgetAiInstance>, String> {
    let include = widget_ai::context_summary_enabled();
    widget_ai::list_ai_instances_with_context(&app, include)
}

/// 是否开启「状态摘要注入」（默认关闭）
#[tauri::command]
pub fn widget_ai_context_get() -> bool {
    widget_ai::context_summary_enabled()
}

/// 开关「状态摘要注入」
#[tauri::command]
pub fn widget_ai_context_set(enabled: bool) -> Result<bool, String> {
    widget_ai::set_context_summary(enabled)
}

/// 脚本小工具 Worker 回复 `widget:rpc`（`bridge.widget.state/action`）
#[tauri::command]
pub fn widget_rpc_reply(
    request_id: String,
    ok: bool,
    value: Option<Value>,
    error: Option<String>,
) -> Result<(), String> {
    if request_id.len() > 80 {
        return Err("requestId 不合法".to_string());
    }
    widget_ai::resolve_script_rpc(&request_id, ok, value, error);
    Ok(())
}

/// 设置页「AI 可调用的小工具」总览
#[tauri::command]
pub fn widget_ai_overview() -> Result<Vec<WidgetAiSetting>, String> {
    widget_ai::ai_overview()
}

/// 开关某个小工具类型的 AI 能力，返回最新总览
#[tauri::command]
pub fn widget_ai_set_enabled(
    widget: String,
    enabled: bool,
) -> Result<Vec<WidgetAiSetting>, String> {
    widget_ai::set_ai_enabled(&widget, enabled)
}

/// 让 `widget_ai` 的泛型实例化有人用（避免未使用告警；实际由 agent.rs 调用）
#[allow(dead_code)]
fn _keep_generic_used<R: Runtime>(_app: &tauri::AppHandle<R>) {}
