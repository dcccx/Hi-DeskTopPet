//! Agent 模式命令层（A3）
//!
//! 纯逻辑在 `crate::agent`；这里只做参数转发与阻塞线程调度。
//! 审批、危险操作拦截与审计都在后端完成，前端只提交工具名与参数。

use serde_json::Value;
use tauri::AppHandle;

use crate::agent::{self, AgentWorkspaceInfo};

/// 执行一次 Agent 工具调用（白名单校验 → 权限裁决 / 审批 → 执行 → 审计）
#[tauri::command]
pub async fn agent_call(
    app: AppHandle,
    session_id: String,
    name: String,
    args: Option<Value>,
    profile_id: Option<String>,
) -> Result<String, String> {
    agent::call_agent_tool(
        app,
        session_id,
        name,
        args.unwrap_or(Value::Null),
        profile_id,
    )
    .await
}

/// 当前生效的 Agent 工作目录（未配置时返回默认目录，并按需创建）
#[tauri::command]
pub fn agent_workspace_info(app: AppHandle) -> Result<AgentWorkspaceInfo, String> {
    agent::workspace_info(&app)
}

/// 在资源管理器里打开 Agent 工作目录
#[tauri::command]
pub fn agent_open_workspace(app: AppHandle) -> Result<(), String> {
    agent::open_workspace(&app)
}

/// 取消正在等待确认的 Agent 审批（用户点了「停止」或关闭聊天窗时调用）
#[tauri::command]
pub fn agent_cancel() {
    agent::cancel_pending_approval();
}

/// 已启用扩展贡献的 AI 工具（A4，声明式 HTTP 工具；给前端拼 Agent 工具列表）
#[tauri::command]
pub fn agent_extension_tools() -> Result<Vec<crate::ai_tools::AiToolInfo>, String> {
    Ok(crate::ai_tools::list_ai_tools())
}

/// 当前可用的技能目录（A4，渐进式披露：只给名称与描述）
#[tauri::command]
pub fn agent_skills(app: AppHandle) -> Result<Vec<crate::skills::SkillSummary>, String> {
    crate::skills::list_skills(&app)
}

/// 读取指定技能全文（`load_skill` 工具调用）
#[tauri::command]
pub fn agent_skill_get(app: AppHandle, name: String) -> Result<crate::skills::SkillDetail, String> {
    crate::skills::get_skill(&app, &name)
}

/// 已启用 MCP 服务器贡献的工具（A4；启动发现，失败的服务跳过）
#[tauri::command]
pub fn agent_mcp_tools() -> Result<Vec<crate::mcp::McpToolInfo>, String> {
    Ok(crate::mcp::enabled_tools())
}

/// 测试一个已配置的 MCP 服务器并返回它能提供的工具（设置页用）
#[tauri::command]
pub fn mcp_server_tools(id: String) -> Result<Vec<crate::mcp::McpToolInfo>, String> {
    crate::mcp::test_server(&id)
}

/// 前端回复 `ai:quick-chat`（扩展 `ai.chat` 能力的宿主 RPC）
#[tauri::command]
pub fn ai_quick_chat_reply(
    request_id: String,
    ok: bool,
    text: Option<String>,
    error: Option<String>,
) -> Result<(), String> {
    if request_id.len() > 80 {
        return Err("requestId 不合法".to_string());
    }
    crate::quick_chat::respond(&request_id, ok, text, error);
    Ok(())
}
