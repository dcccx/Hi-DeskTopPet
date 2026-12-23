//! A5 命令层：定时任务、记忆审查、用量与预算（docs/05 §20）
//!
//! 纯逻辑在 `crate::tasks` / `crate::memory` / `crate::usage`；这里只做参数转发、
//! 汇报投递（宠物气泡 / 托盘提示）与事件广播。

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime};

use crate::commands::config;
use crate::localtime;
use crate::memory::{self, MemoryRecord};
use crate::tasks::{self, ScheduledTask, TaskInput, TaskRun};
use crate::usage::{self, BudgetStatus, UsageSummary};

/* -------------------------------------------------------------------------- */
/* 定时任务                                                                    */
/* -------------------------------------------------------------------------- */

#[tauri::command]
pub fn task_list<R: Runtime>(app: AppHandle<R>) -> Result<Vec<ScheduledTask>, String> {
    tasks::list_tasks(&app)
}

#[tauri::command]
pub fn task_create<R: Runtime>(
    app: AppHandle<R>,
    input: TaskInput,
) -> Result<ScheduledTask, String> {
    tasks::create_task(&app, input)
}

#[tauri::command]
pub fn task_update<R: Runtime>(
    app: AppHandle<R>,
    id: String,
    input: TaskInput,
) -> Result<ScheduledTask, String> {
    tasks::update_task(&app, &id, input)
}

#[tauri::command]
pub fn task_delete<R: Runtime>(app: AppHandle<R>, id: String) -> Result<bool, String> {
    tasks::delete_task(&app, &id)
}

#[tauri::command]
pub fn task_set_enabled<R: Runtime>(
    app: AppHandle<R>,
    id: String,
    enabled: bool,
) -> Result<ScheduledTask, String> {
    tasks::set_task_enabled(&app, &id, enabled)
}

/// 立即运行一次（未启用的任务也可以手动运行）
#[tauri::command]
pub fn task_run_now<R: Runtime>(app: AppHandle<R>, id: String) -> Result<ScheduledTask, String> {
    tasks::run_task_now(&app, &id)
}

#[tauri::command]
pub fn task_runs<R: Runtime>(
    app: AppHandle<R>,
    task_id: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<TaskRun>, String> {
    tasks::list_runs(&app, task_id, limit)
}

/// 触发一次自定义事件（给触发源为 event 的任务用）
#[tauri::command]
pub fn task_emit_event<R: Runtime>(app: AppHandle<R>, name: String) -> Result<(), String> {
    tasks::emit_event(&app, &name)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReportResult {
    pub run: TaskRun,
    /// bubble（宠物气泡）/ tray（托盘提示：静默任务或宠物被隐藏时）
    pub mode: String,
    /// 实际用于汇报的文本（截断成一行）
    pub text: String,
}

fn set_tray_tip<R: Runtime>(app: &AppHandle<R>, tip: &str) {
    if let Some(tray) = app.tray_by_id("main") {
        if let Err(err) = tray.set_tooltip(Some(tip)) {
            log::warn!("更新托盘提示失败：{err}");
        }
    }
}

/// 任务执行完成回执：写运行记录 → 更新任务状态 → 汇报（宠物气泡或托盘提示）
#[tauri::command]
pub fn task_report<R: Runtime>(
    app: AppHandle<R>,
    task_id: String,
    status: String,
    summary: String,
) -> Result<TaskReportResult, String> {
    let now = localtime::now_ms();
    let (run, silent, name) = tasks::finish_run(&app, &task_id, &status, &summary, now)?;
    // 养成：定时任务成功执行计一次互动（每日上限见 growth::ACTIONS；失败不影响回执）
    if run.status == "ok" {
        let _ = crate::pet::with_current_db(&app, |conn| {
            crate::growth::record_action_with(conn, "task", now).map(|_| ())
        });
    }
    let display_name = if name.is_empty() {
        run.task_name.clone()
    } else {
        name
    };
    let status_label = match run.status.as_str() {
        "ok" => "完成",
        "skipped" => "已跳过",
        _ => "失败",
    };
    let short = tasks::report_text(&run.summary);
    let text = if short.is_empty() {
        format!("任务「{display_name}」{status_label}")
    } else {
        format!("任务「{display_name}」{status_label}：{short}")
    };

    let mut mode = "tray".to_string();
    if !silent {
        // 非静默：宠物气泡用人格口吻汇报（summary 本身就是模型按人格生成的回复）
        let bubble_text = if short.is_empty() {
            format!("任务「{display_name}」{status_label}")
        } else {
            short.clone()
        };
        match crate::commands::bubble::say_bubble(app.clone(), bubble_text, Some(10_000)) {
            Ok(result) if result.starts_with("ok") => mode = "bubble".to_string(),
            Ok(result) => log::info!("定时任务气泡未弹出（{result}），改用托盘提示"),
            Err(err) => log::warn!("定时任务气泡汇报失败：{err}"),
        }
    }
    if mode == "tray" {
        let tip: String = format!("Hi-DesktopPet — {text}")
            .chars()
            .take(120)
            .collect();
        set_tray_tip(&app, &tip);
        // A5 补：静默任务 / 宠物隐藏时同时发系统通知（失败只记日志，不影响回执）
        #[cfg(desktop)]
        {
            use tauri_plugin_notification::NotificationExt;
            if let Err(err) = app
                .notification()
                .builder()
                .title(format!(
                    "Hi-DesktopPet — 任务「{display_name}」{status_label}"
                ))
                .body(&short)
                .show()
            {
                log::warn!("定时任务系统通知失败：{err}");
            }
        }
    }

    let _ = app.emit(
        "task:reported",
        serde_json::json!({
            "taskId": task_id,
            "status": run.status,
            "mode": mode,
            "summary": run.summary,
        }),
    );
    Ok(TaskReportResult { run, mode, text })
}

/* -------------------------------------------------------------------------- */
/* 记忆审查与检索                                                              */
/* -------------------------------------------------------------------------- */

#[tauri::command]
pub fn memory_list<R: Runtime>(
    app: AppHandle<R>,
    scope: Option<String>,
    query: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<MemoryRecord>, String> {
    crate::pet::with_current_db(&app, |conn| {
        memory::list_memories_with(
            conn,
            scope.as_deref(),
            query.as_deref(),
            limit.unwrap_or(200) as usize,
        )
    })
}

#[tauri::command]
pub fn memory_add<R: Runtime>(
    app: AppHandle<R>,
    content: String,
    scope: String,
) -> Result<MemoryRecord, String> {
    let now = localtime::now_ms();
    crate::pet::with_current_db(&app, |conn| {
        memory::add_memory_with(conn, &scope, None, &content, now)
    })
}

#[tauri::command]
pub fn memory_update<R: Runtime>(
    app: AppHandle<R>,
    id: i64,
    content: String,
) -> Result<MemoryRecord, String> {
    let now = localtime::now_ms();
    crate::pet::with_current_db(&app, |conn| {
        memory::update_memory_with(conn, id, &content, now)
    })
}

#[tauri::command]
pub fn memory_delete<R: Runtime>(app: AppHandle<R>, id: i64) -> Result<bool, String> {
    crate::pet::with_current_db(&app, |conn| memory::delete_memory_with(conn, id))
}

#[tauri::command]
pub fn memory_clear<R: Runtime>(app: AppHandle<R>, scope: Option<String>) -> Result<u32, String> {
    crate::pet::with_current_db(&app, |conn| {
        Ok(memory::clear_memories_with(conn, scope.as_deref())? as u32)
    })
}

/// 给当前一轮对话检索要注入 system prompt 的记忆段落（空串 = 没有记忆）
#[tauri::command]
pub fn memory_prompt<R: Runtime>(
    app: AppHandle<R>,
    query: String,
    session_id: String,
    limit: Option<u32>,
) -> Result<String, String> {
    crate::pet::with_current_db(&app, |conn| {
        let rows = memory::recall_memories_with(
            conn,
            &query,
            &session_id,
            limit.unwrap_or(memory::RECALL_DEFAULT_LIMIT as u32) as usize,
        )?;
        Ok(memory::build_memory_prompt(&rows))
    })
}

/* -------------------------------------------------------------------------- */
/* 用量统计与每日预算                                                          */
/* -------------------------------------------------------------------------- */

#[tauri::command]
pub fn ai_record_usage(
    model: String,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cost_micros: Option<u64>,
) -> Result<(), String> {
    let conn = crate::store::lock()?;
    usage::record_usage_with(
        &conn,
        &model,
        input_tokens.unwrap_or(0).min(10_000_000),
        output_tokens.unwrap_or(0).min(10_000_000),
        cost_micros.unwrap_or(0).min(1_000_000_000),
        localtime::now_ms(),
    )
}

fn current_ai_budget() -> (u32, String) {
    let ai = config::get_config()
        .unwrap_or_default()
        .ai
        .unwrap_or_default()
        .normalized();
    (ai.daily_token_budget, ai.budget_action)
}

/// 最近按次用量明细（新 → 旧；默认 30 条，上限 200）
#[tauri::command]
pub fn ai_usage_recent(limit: Option<u32>) -> Result<Vec<usage::UsageLogRow>, String> {
    let conn = crate::store::lock()?;
    usage::recent_usage_with(&conn, limit.unwrap_or(30) as usize)
}

#[tauri::command]
pub fn ai_usage_summary(days: Option<u32>) -> Result<UsageSummary, String> {
    let (daily_tokens, action) = current_ai_budget();
    let conn = crate::store::lock()?;
    usage::summary_with(
        &conn,
        localtime::now_ms(),
        days.unwrap_or(7) as usize,
        daily_tokens,
        &action,
    )
}

#[tauri::command]
pub fn ai_budget_check() -> Result<BudgetStatus, String> {
    let (daily_tokens, action) = current_ai_budget();
    let conn = crate::store::lock()?;
    usage::budget_status_with(&conn, localtime::now_ms(), daily_tokens, &action)
}
