//! 定时任务（A5，docs/05 §20）
//!
//! - 存储：当前宠物 `data.db` 的 `tasks` / `task_runs` 表（每只宠物独立）
//! - 触发器：`cron`（5 字段本地时间：分 时 日 月 周）/ `interval`（间隔秒）/ `event` / `manual`
//! - 调度：后台线程每 10 秒检查到期任务 → 转发 `next_run` → 广播 `task:trigger`
//! - 执行：由常驻的宠物窗口监听事件，用 Agent 工具循环（无人值守：仅只读）执行，
//!   完成后调 `task_report` 回执；非静默任务用宠物气泡汇报，静默任务只更新托盘提示
//!
//! 安全口径：定时任务运行时的 `agent_call` 会话 id 以 `task-` 开头，Rust 侧按
//! 「无人值守」处理：不弹审批窗，只放行只读 / 取时间类工具，写操作、命令、联网、
//! 扩展 / MCP 工具一律拒绝（详见 `agent::handle_tool_call_blocking`）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Runtime};

use crate::localtime::{self, DAY_MS};

/// 任务名上限（字符）
pub const TASK_NAME_MAX_CHARS: usize = 60;
/// 任务执行内容上限（字符）
pub const TASK_PROMPT_MAX_CHARS: usize = 2_000;
/// 间隔任务的最小 / 最大秒数（60 秒 – 30 天）
pub const INTERVAL_MIN_SECS: u64 = 60;
pub const INTERVAL_MAX_SECS: u64 = 30 * 24 * 3600;
/// 一次运行摘要落库上限（字符）
pub const RUN_SUMMARY_MAX_CHARS: usize = 4_000;
/// 宠物气泡 / 托盘提示汇报文本上限（字符）
pub const REPORT_MAX_CHARS: usize = 400;
/// 任务运行中状态的最长保留时间：超过视为上次执行异常中断，允许再次触发
const RUNNING_STALE_MS: i64 = 5 * 60 * 1000;
/// 保留的运行记录条数
const RUNS_KEEP: i64 = 200;
/// 调度线程轮询间隔（秒）；启动事件延迟（秒）
const SCHEDULER_TICK_SECS: u64 = 10;
const STARTUP_EVENT_DELAY_SECS: u64 = 8;
/// 一次 tick 最多派发的任务数
const MAX_DUE_PER_TICK: usize = 20;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> i64 {
    localtime::now_ms()
}

fn next_id() -> String {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    format!("t-{}-{seq}", now_ms())
}

/* -------------------------------------------------------------------------- */
/* 数据结构                                                                    */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTask {
    pub id: String,
    pub name: String,
    pub prompt: String,
    /// cron / interval / event / manual
    #[serde(rename = "trigger")]
    pub trigger_type: String,
    /// cron 表达式 / 间隔秒 / 事件名（manual 为空）
    pub schedule: String,
    pub enabled: bool,
    /// 静默模式：完成后只在托盘提示，不弹宠物气泡
    pub silent: bool,
    /// 执行连接 id（A6；空 = 跟随宠物绑定 / 全局默认连接）
    pub profile_id: Option<String>,
    pub next_run_at: Option<i64>,
    pub last_run_at: Option<i64>,
    /// ok / error / skipped / running
    pub last_status: Option<String>,
    pub last_summary: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInput {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub trigger: String,
    #[serde(default)]
    pub schedule: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub silent: Option<bool>,
    /// 执行连接 id（A6；空 = 跟随宠物绑定 / 全局默认连接）
    #[serde(default)]
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskRun {
    pub id: i64,
    pub task_id: String,
    pub task_name: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskTriggerPayload {
    pub task: ScheduledTask,
    pub run_at: i64,
    pub manual: bool,
}

/// 校验并归一后的任务输入
#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedTask {
    pub name: String,
    pub prompt: String,
    pub trigger: String,
    pub schedule: String,
    pub enabled: bool,
    pub silent: bool,
    pub profile_id: Option<String>,
}

/// 任务执行连接 id 归一：合法则保留（小写），否则视为跟随默认
fn normalize_profile_id(raw: Option<&str>) -> Option<String> {
    let id = raw?.trim().to_ascii_lowercase();
    if crate::commands::config::valid_profile_id(&id) {
        Some(id)
    } else {
        None
    }
}

/* -------------------------------------------------------------------------- */
/* 建表                                                                        */
/* -------------------------------------------------------------------------- */

/// 建表（幂等；`pet::ensure_pet_schema` 会调用）
pub fn ensure_task_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS tasks (
            id           TEXT PRIMARY KEY,
            name         TEXT NOT NULL,
            prompt       TEXT NOT NULL,
            trigger_type TEXT NOT NULL DEFAULT 'cron',
            schedule     TEXT NOT NULL DEFAULT '',
            enabled      INTEGER NOT NULL DEFAULT 1,
            silent       INTEGER NOT NULL DEFAULT 0,
            profile_id   TEXT,
            next_run_at  INTEGER,
            last_run_at  INTEGER,
            last_status  TEXT,
            last_summary TEXT,
            created_at   INTEGER NOT NULL,
            updated_at   INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_tasks_next ON tasks(enabled, next_run_at);

        CREATE TABLE IF NOT EXISTS task_runs (
            id          INTEGER PRIMARY KEY AUTOINCREMENT,
            task_id     TEXT NOT NULL,
            task_name   TEXT NOT NULL,
            started_at  INTEGER NOT NULL,
            finished_at INTEGER,
            status      TEXT NOT NULL,
            summary     TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX IF NOT EXISTS idx_task_runs_task ON task_runs(task_id, started_at DESC);
        "#,
    )?;
    // 旧库升级：补 `profile_id` 列（A6 多连接）
    let mut stmt = conn.prepare("PRAGMA table_info(tasks)")?;
    let columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(Result::ok)
        .collect();
    drop(stmt);
    if !columns.iter().any(|name| name == "profile_id") {
        conn.execute("ALTER TABLE tasks ADD COLUMN profile_id TEXT", [])?;
    }
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* cron 解析（5 字段：分 时 日 月 周）                                           */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq)]
pub struct CronSpec {
    minutes: u64,
    hours: u64,
    doms: u64,
    months: u64,
    dows: u64,
    dom_any: bool,
    dow_any: bool,
}

fn parse_cron_num(raw: &str, min: u32, max: u32, what: &str) -> Result<u32, String> {
    let value: u32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("{what}字段里的「{raw}」不是数字"))?;
    if value < min || value > max {
        return Err(format!("{what}字段的取值 {value} 超出范围 {min}–{max}"));
    }
    Ok(value)
}

fn parse_cron_field(field: &str, min: u32, max: u32, what: &str) -> Result<u64, String> {
    let mut bits = 0u64;
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("{what}字段格式不正确（空项）"));
        }
        let (range, step) = match part.split_once('/') {
            Some((range, step_raw)) => {
                let step: u32 = step_raw
                    .trim()
                    .parse()
                    .map_err(|_| format!("{what}字段的步长「{step_raw}」不是数字"))?;
                if step == 0 || step > max - min + 1 {
                    return Err(format!("{what}字段的步长需在 1–{} 之间", max - min + 1));
                }
                (range.trim(), step)
            }
            None => (part, 1),
        };
        let (start, end) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            let a = parse_cron_num(a, min, max, what)?;
            let b = parse_cron_num(b, min, max, what)?;
            if a > b {
                return Err(format!("{what}字段的范围 {a}-{b} 起始大于结束"));
            }
            (a, b)
        } else {
            let value = parse_cron_num(range, min, max, what)?;
            if part.contains('/') {
                (value, max)
            } else {
                (value, value)
            }
        };
        let mut value = start;
        while value <= end {
            bits |= 1u64 << value;
            value += step;
        }
    }
    Ok(bits)
}

/// 解析 5 字段 cron 表达式（仅支持数字、`*`、列表、范围与 `/步长`；不解析月份/星期缩写）
pub fn parse_cron(expr: &str) -> Result<CronSpec, String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(format!(
            "cron 表达式需要 5 个字段（分 时 日 月 周），当前有 {} 个",
            fields.len()
        ));
    }
    let minutes = parse_cron_field(fields[0], 0, 59, "分钟")?;
    let hours = parse_cron_field(fields[1], 0, 23, "小时")?;
    let doms = parse_cron_field(fields[2], 1, 31, "日")?;
    let months = parse_cron_field(fields[3], 1, 12, "月")?;
    let mut dows = parse_cron_field(fields[4], 0, 7, "星期")?;
    // 7 在 cron 里也表示周日
    if dows & (1 << 7) != 0 {
        dows &= !(1 << 7);
        dows |= 1 << 0;
    }
    Ok(CronSpec {
        minutes,
        hours,
        doms,
        months,
        dows,
        dom_any: fields[2] == "*",
        dow_any: fields[4] == "*",
    })
}

fn cron_matches(spec: &CronSpec, local_as_utc_ms: i64) -> bool {
    let days = local_as_utc_ms.div_euclid(DAY_MS);
    let rem = local_as_utc_ms.rem_euclid(DAY_MS);
    let (_y, month, dom) = localtime::civil_from_days(days);
    let hour = (rem / 3_600_000) as u32;
    let minute = (rem % 3_600_000 / 60_000) as u32;
    // 1970-01-01 是周四（4）
    let dow = ((days + 4).rem_euclid(7)) as u32;
    if spec.months & (1 << month) == 0 {
        return false;
    }
    let dom_ok = spec.doms & (1u64 << dom) != 0;
    let dow_ok = spec.dows & (1u64 << dow) != 0;
    let day_ok = if spec.dom_any && spec.dow_any {
        true
    } else if spec.dom_any {
        dow_ok
    } else if spec.dow_any {
        dom_ok
    } else {
        // 日与周都受限时按标准 cron：满足任一即可
        dom_ok || dow_ok
    };
    day_ok && spec.hours & (1u64 << hour) != 0 && spec.minutes & (1u64 << minute) != 0
}

/// 在「本地时间当成 UTC 毫秒」的时间轴上找下一个匹配的分钟（从下一分钟开始，最多看 370 天）
pub fn cron_next_after(spec: &CronSpec, from_local_as_utc_ms: i64) -> Option<i64> {
    let mut t = (from_local_as_utc_ms.div_euclid(60_000) + 1) * 60_000;
    let limit = 370 * 24 * 60i64;
    for _ in 0..limit {
        if cron_matches(spec, t) {
            return Some(t);
        }
        t += 60_000;
    }
    None
}

/// 事件名：小写字母开头，只含小写字母 / 数字 / `_` / `:` / `.` / `-`，≤ 41 字符
fn valid_event_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    name.len() <= 41
        && chars.all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | ':' | '.' | '-')
        })
}

/* -------------------------------------------------------------------------- */
/* 校验与下次触发时间                                                          */
/* -------------------------------------------------------------------------- */

/// 校验任务输入；返回归一后的值或中文错误
pub fn normalize_input(input: &TaskInput) -> Result<NormalizedTask, String> {
    let name: String = input
        .name
        .trim()
        .chars()
        .take(TASK_NAME_MAX_CHARS + 1)
        .collect();
    if name.is_empty() {
        return Err("请填写任务名称".to_string());
    }
    if name.chars().count() > TASK_NAME_MAX_CHARS {
        return Err(format!("任务名称过长（上限 {TASK_NAME_MAX_CHARS} 字）"));
    }
    let prompt = input.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err("请填写任务要执行的内容".to_string());
    }
    if prompt.chars().count() > TASK_PROMPT_MAX_CHARS {
        return Err(format!("任务内容过长（上限 {TASK_PROMPT_MAX_CHARS} 字）"));
    }
    let trigger = input.trigger.trim().to_ascii_lowercase();
    let schedule_raw = input.schedule.trim();
    let schedule = match trigger.as_str() {
        "cron" => {
            parse_cron(schedule_raw)?;
            schedule_raw
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        }
        "interval" => {
            let secs: u64 = schedule_raw
                .parse()
                .map_err(|_| "间隔任务需要填写秒数（例如 3600 表示每小时）".to_string())?;
            if !(INTERVAL_MIN_SECS..=INTERVAL_MAX_SECS).contains(&secs) {
                return Err(format!(
                    "间隔秒数需在 {INTERVAL_MIN_SECS}–{INTERVAL_MAX_SECS} 之间（60 秒到 30 天）"
                ));
            }
            secs.to_string()
        }
        "event" => {
            let event = schedule_raw.to_ascii_lowercase();
            if !valid_event_name(&event) {
                return Err(
                    "事件名需小写字母开头，只含小写字母、数字与 _ : . -（例如 startup / daily）"
                        .to_string(),
                );
            }
            event
        }
        "manual" => String::new(),
        other => {
            return Err(format!(
                "不支持的触发器「{other}」（可选 cron / interval / event / manual）"
            ))
        }
    };
    Ok(NormalizedTask {
        name,
        prompt,
        trigger,
        schedule,
        enabled: input.enabled.unwrap_or(true),
        silent: input.silent.unwrap_or(false),
        profile_id: normalize_profile_id(input.profile_id.as_deref()),
    })
}

/// 计算下次触发时间（UTC 毫秒）；manual / event 不排程返回 None
pub fn next_run_for(trigger: &str, schedule: &str, now_ms: i64) -> Option<i64> {
    match trigger {
        "cron" => {
            let spec = parse_cron(schedule).ok()?;
            let offset = localtime::local_offset_minutes(now_ms) as i64 * 60_000;
            let next_local = cron_next_after(&spec, now_ms + offset)?;
            Some(next_local - offset)
        }
        "interval" => {
            let secs: i64 = schedule.trim().parse().ok()?;
            if secs <= 0 {
                None
            } else {
                Some(now_ms + secs * 1000)
            }
        }
        _ => None,
    }
}

/* -------------------------------------------------------------------------- */
/* 数据库操作（作用于当前宠物 data.db）                                        */
/* -------------------------------------------------------------------------- */

fn row_to_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledTask> {
    Ok(ScheduledTask {
        id: row.get(0)?,
        name: row.get(1)?,
        prompt: row.get(2)?,
        trigger_type: row.get(3)?,
        schedule: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        silent: row.get::<_, i64>(6)? != 0,
        profile_id: row.get(7)?,
        next_run_at: row.get(8)?,
        last_run_at: row.get(9)?,
        last_status: row.get(10)?,
        last_summary: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

const TASK_COLUMNS: &str = "id, name, prompt, trigger_type, schedule, enabled, silent, profile_id, \
                            next_run_at, last_run_at, last_status, last_summary, created_at, updated_at";

fn list_tasks_with(conn: &Connection) -> Result<Vec<ScheduledTask>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM tasks
             ORDER BY COALESCE(next_run_at, 9223372036854775807) ASC, created_at DESC"
        ))
        .map_err(|e| format!("读取任务失败：{e}"))?;
    let rows = stmt
        .query_map([], row_to_task)
        .map_err(|e| format!("读取任务失败：{e}"))?;
    Ok(rows.filter_map(Result::ok).collect())
}

fn get_task_with(conn: &Connection, id: &str) -> Result<Option<ScheduledTask>, String> {
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
        params![id],
        row_to_task,
    )
    .optional()
    .map_err(|e| format!("读取任务失败：{e}"))
}

fn create_task_with(
    conn: &Connection,
    input: &TaskInput,
    now: i64,
) -> Result<ScheduledTask, String> {
    let normalized = normalize_input(input)?;
    let id = next_id();
    let next_run = if normalized.enabled {
        next_run_for(&normalized.trigger, &normalized.schedule, now)
    } else {
        None
    };
    conn.execute(
        "INSERT INTO tasks (id, name, prompt, trigger_type, schedule, enabled, silent, profile_id,
                            next_run_at, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
        params![
            id,
            normalized.name,
            normalized.prompt,
            normalized.trigger,
            normalized.schedule,
            normalized.enabled as i64,
            normalized.silent as i64,
            normalized.profile_id,
            next_run,
            now
        ],
    )
    .map_err(|e| format!("保存任务失败：{e}"))?;
    Ok(ScheduledTask {
        id,
        name: normalized.name,
        prompt: normalized.prompt,
        trigger_type: normalized.trigger,
        schedule: normalized.schedule,
        enabled: normalized.enabled,
        silent: normalized.silent,
        profile_id: normalized.profile_id,
        next_run_at: next_run,
        last_run_at: None,
        last_status: None,
        last_summary: None,
        created_at: now,
        updated_at: now,
    })
}

fn update_task_with(
    conn: &Connection,
    id: &str,
    input: &TaskInput,
    now: i64,
) -> Result<ScheduledTask, String> {
    let normalized = normalize_input(input)?;
    let Some(existing) = get_task_with(conn, id)? else {
        return Err("任务不存在（可能已被删除）".to_string());
    };
    let next_run = if normalized.enabled {
        next_run_for(&normalized.trigger, &normalized.schedule, now)
    } else {
        None
    };
    conn.execute(
        "UPDATE tasks SET name = ?2, prompt = ?3, trigger_type = ?4, schedule = ?5,
                enabled = ?6, silent = ?7, profile_id = ?8, next_run_at = ?9, updated_at = ?10
         WHERE id = ?1",
        params![
            id,
            normalized.name,
            normalized.prompt,
            normalized.trigger,
            normalized.schedule,
            normalized.enabled as i64,
            normalized.silent as i64,
            normalized.profile_id,
            next_run,
            now
        ],
    )
    .map_err(|e| format!("保存任务失败：{e}"))?;
    Ok(ScheduledTask {
        id: existing.id,
        name: normalized.name,
        prompt: normalized.prompt,
        trigger_type: normalized.trigger,
        schedule: normalized.schedule,
        enabled: normalized.enabled,
        silent: normalized.silent,
        profile_id: normalized.profile_id,
        next_run_at: next_run,
        last_run_at: existing.last_run_at,
        last_status: existing.last_status,
        last_summary: existing.last_summary,
        created_at: existing.created_at,
        updated_at: now,
    })
}

fn set_enabled_with(
    conn: &Connection,
    id: &str,
    enabled: bool,
    now: i64,
) -> Result<ScheduledTask, String> {
    let Some(mut task) = get_task_with(conn, id)? else {
        return Err("任务不存在（可能已被删除）".to_string());
    };
    let next_run = if enabled {
        next_run_for(&task.trigger_type, &task.schedule, now)
    } else {
        None
    };
    conn.execute(
        "UPDATE tasks SET enabled = ?2, next_run_at = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, enabled as i64, next_run, now],
    )
    .map_err(|e| format!("保存任务失败：{e}"))?;
    task.enabled = enabled;
    task.next_run_at = next_run;
    task.updated_at = now;
    Ok(task)
}

fn delete_task_with(conn: &Connection, id: &str) -> Result<bool, String> {
    conn.execute("DELETE FROM task_runs WHERE task_id = ?1", params![id])
        .map_err(|e| format!("删除任务失败：{e}"))?;
    let removed = conn
        .execute("DELETE FROM tasks WHERE id = ?1", params![id])
        .map_err(|e| format!("删除任务失败：{e}"))?;
    Ok(removed > 0)
}

/// 手动触发：标记为 running 并返回任务（未启用也允许手动运行）
fn mark_running_with(conn: &Connection, id: &str, now: i64) -> Result<ScheduledTask, String> {
    let Some(mut task) = get_task_with(conn, id)? else {
        return Err("任务不存在（可能已被删除）".to_string());
    };
    conn.execute(
        "UPDATE tasks SET last_run_at = ?2, last_status = 'running' WHERE id = ?1",
        params![id, now],
    )
    .map_err(|e| format!("更新任务状态失败：{e}"))?;
    task.last_run_at = Some(now);
    task.last_status = Some("running".to_string());
    Ok(task)
}

/// 取到期的 cron / interval 任务并推进下次触发时间（置为 running）
fn due_tasks_with(conn: &Connection, now: i64) -> Result<Vec<ScheduledTask>, String> {
    let stale_before = now - RUNNING_STALE_MS;
    let tasks: Vec<ScheduledTask> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks
                 WHERE enabled = 1 AND next_run_at IS NOT NULL AND next_run_at <= ?1
                   AND (last_status IS NULL OR last_status != 'running'
                        OR last_run_at IS NULL OR last_run_at <= ?2)
                 ORDER BY next_run_at ASC LIMIT ?3"
            ))
            .map_err(|e| format!("读取任务失败：{e}"))?;
        let rows = stmt
            .query_map(
                params![now, stale_before, MAX_DUE_PER_TICK as i64],
                row_to_task,
            )
            .map_err(|e| format!("读取任务失败：{e}"))?;
        rows.filter_map(Result::ok).collect()
    };
    let mut fired = Vec::with_capacity(tasks.len());
    for mut task in tasks {
        // 以「原定触发时间」为基准往后算，避免应用关闭一段时间后补跑时漂移
        let base = task.next_run_at.unwrap_or(now).max(now);
        let next = next_run_for(&task.trigger_type, &task.schedule, base);
        conn.execute(
            "UPDATE tasks SET next_run_at = ?2, last_run_at = ?3, last_status = 'running'
             WHERE id = ?1",
            params![task.id, next, now],
        )
        .map_err(|e| format!("更新任务状态失败：{e}"))?;
        task.next_run_at = next;
        task.last_run_at = Some(now);
        task.last_status = Some("running".to_string());
        fired.push(task);
    }
    Ok(fired)
}

/// 取指定事件（startup / daily / 自定义）的启用任务并置为 running
fn event_tasks_with(
    conn: &Connection,
    event: &str,
    now: i64,
) -> Result<Vec<ScheduledTask>, String> {
    let event = event.trim().to_ascii_lowercase();
    if !valid_event_name(&event) {
        return Err("事件名不合法".to_string());
    }
    let tasks: Vec<ScheduledTask> = {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {TASK_COLUMNS} FROM tasks
                 WHERE enabled = 1 AND trigger_type = 'event' AND lower(schedule) = ?1
                 ORDER BY created_at ASC LIMIT ?2"
            ))
            .map_err(|e| format!("读取任务失败：{e}"))?;
        let rows = stmt
            .query_map(params![event, MAX_DUE_PER_TICK as i64], row_to_task)
            .map_err(|e| format!("读取任务失败：{e}"))?;
        rows.filter_map(Result::ok).collect()
    };
    let mut fired = Vec::with_capacity(tasks.len());
    for mut task in tasks {
        conn.execute(
            "UPDATE tasks SET last_run_at = ?2, last_status = 'running' WHERE id = ?1",
            params![task.id, now],
        )
        .map_err(|e| format!("更新任务状态失败：{e}"))?;
        task.last_run_at = Some(now);
        task.last_status = Some("running".to_string());
        fired.push(task);
    }
    Ok(fired)
}

fn clip_chars(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max).collect();
    out.push('…');
    out
}

/// 收尾一次任务运行：写运行记录、更新任务状态、裁剪过旧记录
fn finish_run_with(
    conn: &Connection,
    task_id: &str,
    status: &str,
    summary: &str,
    started_at: Option<i64>,
    now: i64,
) -> Result<TaskRun, String> {
    let status = match status.trim().to_ascii_lowercase().as_str() {
        "ok" => "ok",
        "error" => "error",
        "skipped" => "skipped",
        _ => return Err(format!("不支持的任务状态：{status}")),
    };
    let task = get_task_with(conn, task_id)?;
    let task_name = task
        .as_ref()
        .map(|t| t.name.clone())
        .unwrap_or_else(|| "已删除的任务".to_string());
    let full_summary = clip_chars(summary, RUN_SUMMARY_MAX_CHARS);
    let short_summary = clip_chars(summary, 500);
    let started = started_at.unwrap_or(now);
    conn.execute(
        "INSERT INTO task_runs (task_id, task_name, started_at, finished_at, status, summary)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![task_id, task_name, started, now, status, full_summary],
    )
    .map_err(|e| format!("保存运行记录失败：{e}"))?;
    let run_id = conn.last_insert_rowid();
    if task.is_some() {
        conn.execute(
            "UPDATE tasks SET last_status = ?2, last_summary = ?3,
                    last_run_at = COALESCE(last_run_at, ?4)
             WHERE id = ?1",
            params![task_id, status, short_summary, started],
        )
        .map_err(|e| format!("更新任务状态失败：{e}"))?;
    }
    conn.execute(
        "DELETE FROM task_runs WHERE id NOT IN (SELECT id FROM task_runs ORDER BY id DESC LIMIT ?1)",
        params![RUNS_KEEP * 2],
    )
    .map_err(|e| format!("清理运行记录失败：{e}"))?;
    Ok(TaskRun {
        id: run_id,
        task_id: task_id.to_string(),
        task_name,
        started_at: started,
        finished_at: Some(now),
        status: status.to_string(),
        summary: full_summary,
    })
}

fn runs_with(
    conn: &Connection,
    task_id: Option<&str>,
    limit: usize,
) -> Result<Vec<TaskRun>, String> {
    let limit = limit.clamp(1, 200) as i64;
    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<TaskRun> {
        Ok(TaskRun {
            id: row.get(0)?,
            task_id: row.get(1)?,
            task_name: row.get(2)?,
            started_at: row.get(3)?,
            finished_at: row.get(4)?,
            status: row.get(5)?,
            summary: row.get(6)?,
        })
    };
    let rows: Vec<TaskRun> = match task_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, task_id, task_name, started_at, finished_at, status, summary
                     FROM task_runs WHERE task_id = ?1 ORDER BY id DESC LIMIT ?2",
                )
                .map_err(|e| format!("读取运行记录失败：{e}"))?;
            let mapped = stmt
                .query_map(params![id, limit], map_row)
                .map_err(|e| format!("读取运行记录失败：{e}"))?;
            mapped.filter_map(Result::ok).collect()
        }
        None => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, task_id, task_name, started_at, finished_at, status, summary
                     FROM task_runs ORDER BY id DESC LIMIT ?1",
                )
                .map_err(|e| format!("读取运行记录失败：{e}"))?;
            let mapped = stmt
                .query_map(params![limit], map_row)
                .map_err(|e| format!("读取运行记录失败：{e}"))?;
            mapped.filter_map(Result::ok).collect()
        }
    };
    Ok(rows)
}

/// 缩成一行并截断，用于气泡 / 托盘提示
pub fn report_text(summary: &str) -> String {
    let one_line = summary.split_whitespace().collect::<Vec<_>>().join(" ");
    clip_chars(&one_line, REPORT_MAX_CHARS)
}

/* -------------------------------------------------------------------------- */
/* 调度线程                                                                    */
/* -------------------------------------------------------------------------- */

fn fire_tasks<R: Runtime>(app: &AppHandle<R>, tasks: Vec<ScheduledTask>, now: i64, manual: bool) {
    for task in tasks {
        log::info!(
            "定时任务触发：{}（{}，trigger={}）",
            task.name,
            task.id,
            task.trigger_type
        );
        let _ = app.emit(
            "task:trigger",
            TaskTriggerPayload {
                task,
                run_at: now,
                manual,
            },
        );
    }
}

fn tick<R: Runtime>(app: &AppHandle<R>, now: i64) {
    match crate::pet::with_current_db(app, |conn| due_tasks_with(conn, now)) {
        Ok(due) => fire_tasks(app, due, now, false),
        Err(err) => log::warn!("定时任务调度检查失败：{err}"),
    }
}

/// 触发指定事件（startup / daily / 自定义）
pub fn emit_event_tasks<R: Runtime>(app: &AppHandle<R>, event: &str) {
    let now = now_ms();
    match crate::pet::with_current_db(app, |conn| event_tasks_with(conn, event, now)) {
        Ok(tasks) => fire_tasks(app, tasks, now, false),
        Err(err) => log::warn!("事件任务触发失败（{event}）：{err}"),
    }
}

/// 启动后台调度线程：每 10 秒检查一次到期任务；启动 8 秒后补发一次 `startup` 事件；
/// 跨本地日期时触发 `daily` 事件
pub fn spawn_scheduler<R: Runtime>(app: AppHandle<R>) {
    let started = Instant::now();
    std::thread::spawn(move || {
        let mut startup_sent = false;
        let mut last_day = localtime::local_day_string(now_ms());
        loop {
            std::thread::sleep(Duration::from_secs(SCHEDULER_TICK_SECS));
            let now = now_ms();
            if !startup_sent && started.elapsed() >= Duration::from_secs(STARTUP_EVENT_DELAY_SECS) {
                startup_sent = true;
                emit_event_tasks(&app, "startup");
            }
            let day = localtime::local_day_string(now);
            if day != last_day {
                last_day = day;
                emit_event_tasks(&app, "daily");
            }
            tick(&app, now);
        }
    });
}

/* -------------------------------------------------------------------------- */
/* Tauri 命令（供 `commands::a5` 转发）                                         */
/* -------------------------------------------------------------------------- */

pub fn list_tasks<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<ScheduledTask>, String> {
    crate::pet::with_current_db(app, list_tasks_with)
}

pub fn create_task<R: Runtime>(
    app: &AppHandle<R>,
    input: TaskInput,
) -> Result<ScheduledTask, String> {
    let now = now_ms();
    crate::pet::with_current_db(app, |conn| create_task_with(conn, &input, now))
}

pub fn update_task<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    input: TaskInput,
) -> Result<ScheduledTask, String> {
    let now = now_ms();
    crate::pet::with_current_db(app, |conn| update_task_with(conn, id, &input, now))
}

pub fn delete_task<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<bool, String> {
    crate::pet::with_current_db(app, |conn| delete_task_with(conn, id))
}

pub fn set_task_enabled<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    enabled: bool,
) -> Result<ScheduledTask, String> {
    let now = now_ms();
    crate::pet::with_current_db(app, |conn| set_enabled_with(conn, id, enabled, now))
}

pub fn run_task_now<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<ScheduledTask, String> {
    let now = now_ms();
    let task = crate::pet::with_current_db(app, |conn| mark_running_with(conn, id, now))?;
    fire_tasks(app, vec![task.clone()], now, true);
    Ok(task)
}

pub fn list_runs<R: Runtime>(
    app: &AppHandle<R>,
    task_id: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<TaskRun>, String> {
    crate::pet::with_current_db(app, |conn| {
        runs_with(conn, task_id.as_deref(), limit.unwrap_or(50) as usize)
    })
}

pub fn emit_event<R: Runtime>(app: &AppHandle<R>, event: &str) -> Result<(), String> {
    let event = event.trim().to_ascii_lowercase();
    if !valid_event_name(&event) {
        return Err("事件名不合法（小写字母开头，只含小写字母、数字与 _ : . -）".to_string());
    }
    emit_event_tasks(app, &event);
    Ok(())
}

/// 收尾一次任务运行（供命令层 `task_report` 调用）：返回运行记录、任务是否静默、任务名
pub fn finish_run<R: Runtime>(
    app: &AppHandle<R>,
    task_id: &str,
    status: &str,
    summary: &str,
    now: i64,
) -> Result<(TaskRun, bool, String), String> {
    crate::pet::with_current_db(app, |conn| {
        let task = get_task_with(conn, task_id)?;
        let silent = task.as_ref().map(|t| t.silent).unwrap_or(false);
        let name = task.as_ref().map(|t| t.name.clone()).unwrap_or_default();
        let run = finish_run_with(conn, task_id, status, summary, None, now)?;
        Ok((run, silent, name))
    })
}

/* -------------------------------------------------------------------------- */
/* 单测                                                                        */
/* -------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_task_schema(&conn).unwrap();
        conn
    }

    fn local_ms(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        localtime::days_from_civil(y, m, d) * DAY_MS + h as i64 * 3_600_000 + min as i64 * 60_000
    }

    fn input(trigger: &str, schedule: &str) -> TaskInput {
        TaskInput {
            name: "测试任务".into(),
            prompt: "汇报一下现在的时间".into(),
            trigger: trigger.into(),
            schedule: schedule.into(),
            enabled: Some(true),
            silent: Some(false),
            profile_id: None,
        }
    }

    #[test]
    fn parses_valid_cron_and_catches_bad_fields() {
        for expr in [
            "0 9 * * *",
            "*/15 * * * *",
            "0 9-18 * * 1-5",
            "0 0 1,15 * 0",
            "30 8 * * 7",
        ] {
            let spec = parse_cron(expr).unwrap_or_else(|e| panic!("{expr} 应合法：{e}"));
            assert!(spec.minutes != 0 || spec.hours != 0);
        }
        for bad in [
            "",
            "* * * *",
            "60 * * * *",
            "* 24 * * *",
            "0 0 32 * *",
            "0 0 * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "5-1 * * * *",
            "abc * * * *",
        ] {
            assert!(parse_cron(bad).is_err(), "{bad} 应被拒绝");
        }
        let spec = parse_cron("0 9 * * 7").unwrap();
        assert_eq!(spec.dows & (1 << 0), 1, "星期 7 归一为周日");
    }

    #[test]
    fn cron_next_after_handles_daily_step_and_weekdays() {
        // 2026-12-16 是周三
        let spec = parse_cron("0 9 * * *").unwrap();
        assert_eq!(
            cron_next_after(&spec, local_ms(2026, 12, 16, 8, 30)),
            Some(local_ms(2026, 12, 16, 9, 0))
        );
        assert_eq!(
            cron_next_after(&spec, local_ms(2026, 12, 16, 9, 0)),
            Some(local_ms(2026, 12, 17, 9, 0)),
            "正好在触发分钟内则取下一次"
        );
        let every15 = parse_cron("*/15 * * * *").unwrap();
        assert_eq!(
            cron_next_after(&every15, local_ms(2026, 12, 16, 8, 31)),
            Some(local_ms(2026, 12, 16, 8, 45))
        );
        let weekdays = parse_cron("30 8 * * 1-5").unwrap();
        // 周五 9:00 之后 → 下周一 8:30
        assert_eq!(
            cron_next_after(&weekdays, local_ms(2026, 12, 18, 9, 0)),
            Some(local_ms(2026, 12, 21, 8, 30))
        );
        let monthly = parse_cron("0 0 1 * *").unwrap();
        assert_eq!(
            cron_next_after(&monthly, local_ms(2026, 12, 16, 12, 0)),
            Some(local_ms(2027, 1, 1, 0, 0))
        );
    }

    #[test]
    fn normalizes_input_and_rejects_bad_values() {
        let ok = normalize_input(&input("cron", "0   9 * * *")).unwrap();
        assert_eq!(ok.schedule, "0 9 * * *");
        assert!(ok.enabled);
        let interval = normalize_input(&input("interval", "3600")).unwrap();
        assert_eq!(interval.schedule, "3600");
        let event = normalize_input(&input("event", "Startup")).unwrap();
        assert_eq!(event.schedule, "startup");
        let manual = normalize_input(&input("manual", "ignored")).unwrap();
        assert_eq!(manual.schedule, "");

        assert!(
            normalize_input(&input("interval", "30")).is_err(),
            "小于 60 秒拒绝"
        );
        assert!(normalize_input(&input("interval", "999999999")).is_err());
        assert!(normalize_input(&input("cron", "* * *")).is_err());
        assert!(normalize_input(&input("event", "9bad")).is_err());
        assert!(normalize_input(&input("weird", "x")).is_err());
        let mut blank = input("cron", "0 9 * * *");
        blank.name = "  ".into();
        assert!(normalize_input(&blank).is_err());
        let mut long_prompt = input("cron", "0 9 * * *");
        long_prompt.prompt = "长".repeat(TASK_PROMPT_MAX_CHARS + 1);
        assert!(normalize_input(&long_prompt).is_err());
    }

    #[test]
    fn next_run_for_interval_and_cron_uses_local_time() {
        let now = now_ms();
        let next = next_run_for("interval", "120", now).unwrap();
        assert_eq!(next, now + 120_000);
        assert_eq!(next_run_for("manual", "", now), None);
        assert_eq!(next_run_for("event", "startup", now), None);
        let cron = next_run_for("cron", "* * * * *", now).unwrap();
        assert!(cron > now && cron - now <= 60_000 + 5);
    }

    #[test]
    fn task_crud_and_runs_roundtrip() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        let created = create_task_with(&conn, &input("interval", "600"), now).unwrap();
        assert_eq!(created.next_run_at, Some(now + 600_000));
        assert_eq!(list_tasks_with(&conn).unwrap().len(), 1);

        let updated = update_task_with(
            &conn,
            &created.id,
            &TaskInput {
                name: "改过的名字".into(),
                prompt: "新的内容".into(),
                trigger: "manual".into(),
                schedule: String::new(),
                enabled: Some(true),
                silent: Some(true),
                profile_id: Some("conn-work".into()),
            },
            now + 1000,
        )
        .unwrap();
        assert_eq!(updated.name, "改过的名字");
        assert!(updated.silent);
        assert_eq!(updated.profile_id.as_deref(), Some("conn-work"));
        assert_eq!(updated.next_run_at, None);
        assert!(update_task_with(&conn, "missing", &input("manual", ""), now).is_err());

        let disabled = set_enabled_with(&conn, &created.id, false, now + 2000).unwrap();
        assert!(!disabled.enabled);
        assert_eq!(disabled.next_run_at, None);

        let marked = mark_running_with(&conn, &created.id, now + 3000).unwrap();
        assert_eq!(marked.last_status.as_deref(), Some("running"));
        let run = finish_run_with(
            &conn,
            &created.id,
            "ok",
            "  一切正常\n第二行  ",
            Some(now + 3000),
            now + 3500,
        )
        .unwrap();
        assert_eq!(run.status, "ok");
        assert_eq!(run.summary, "一切正常\n第二行");
        assert_eq!(report_text("  一切正常\n第二行  "), "一切正常 第二行");
        let task = get_task_with(&conn, &created.id).unwrap().unwrap();
        assert_eq!(task.last_status.as_deref(), Some("ok"));
        assert_eq!(task.last_summary.as_deref(), Some("一切正常\n第二行"));

        assert!(finish_run_with(&conn, &created.id, "bogus", "", None, now).is_err());
        let runs = runs_with(&conn, Some(&created.id), 10).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs_with(&conn, None, 10).unwrap().len(), 1);

        assert!(delete_task_with(&conn, &created.id).unwrap());
        assert!(list_tasks_with(&conn).unwrap().is_empty());
        assert!(
            runs_with(&conn, None, 10).unwrap().is_empty(),
            "删除任务同时删除运行记录"
        );
        assert!(!delete_task_with(&conn, &created.id).unwrap());
    }

    #[test]
    fn due_tasks_advance_next_run_and_skip_running_and_disabled() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        let a = create_task_with(&conn, &input("interval", "60"), now).unwrap();
        let mut disabled_input = input("interval", "60");
        disabled_input.enabled = Some(false);
        let b = create_task_with(&conn, &disabled_input, now).unwrap();

        // 未到期
        assert!(due_tasks_with(&conn, now + 30_000).unwrap().is_empty());

        // 到期：只触发启用的那个，并推进 next_run
        let fired = due_tasks_with(&conn, now + 61_000).unwrap();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].id, a.id);
        let after = get_task_with(&conn, &a.id).unwrap().unwrap();
        assert_eq!(after.next_run_at, Some(now + 61_000 + 60_000));
        assert_eq!(after.last_status.as_deref(), Some("running"));
        assert_eq!(
            get_task_with(&conn, &b.id).unwrap().unwrap().next_run_at,
            None
        );

        // 还在 running（未到 5 分钟）不重复触发
        assert!(due_tasks_with(&conn, now + 61_000 + 60_000)
            .unwrap()
            .is_empty());
        // 收尾后下一轮正常触发
        finish_run_with(&conn, &a.id, "ok", "done", None, now + 130_000).unwrap();
        let again = due_tasks_with(&conn, now + 130_000).unwrap();
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].id, a.id);
    }

    #[test]
    fn event_tasks_fire_by_name_and_ignore_disabled() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        let mut startup = input("event", "startup");
        startup.name = "启动问候".into();
        create_task_with(&conn, &startup, now).unwrap();
        let mut daily = input("event", "daily");
        daily.name = "每日简报".into();
        create_task_with(&conn, &daily, now).unwrap();
        let mut off = input("event", "startup");
        off.name = "已关闭".into();
        off.enabled = Some(false);
        create_task_with(&conn, &off, now).unwrap();

        let fired = event_tasks_with(&conn, "STARTUP", now + 10).unwrap();
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].name, "启动问候");
        assert_eq!(fired[0].last_status.as_deref(), Some("running"));
        assert!(event_tasks_with(&conn, "nope", now + 10)
            .unwrap()
            .is_empty());
        assert!(event_tasks_with(&conn, "bad name", now + 10).is_err());
    }

    #[test]
    fn report_summary_is_clipped_and_runs_pruned() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        let task = create_task_with(&conn, &input("manual", ""), now).unwrap();
        let huge = "字".repeat(RUN_SUMMARY_MAX_CHARS + 100);
        let run = finish_run_with(&conn, &task.id, "ok", &huge, None, now).unwrap();
        assert!(run.summary.chars().count() <= RUN_SUMMARY_MAX_CHARS + 1);
        assert!(report_text(&huge).chars().count() <= REPORT_MAX_CHARS + 1);
        for i in 0..5 {
            finish_run_with(
                &conn,
                &task.id,
                "skipped",
                &format!("第 {i} 次"),
                None,
                now + i,
            )
            .unwrap();
        }
        assert_eq!(runs_with(&conn, None, 200).unwrap().len(), 6);
    }

    #[test]
    fn task_profile_id_is_validated_and_persisted() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        let mut with_profile = input("manual", "");
        with_profile.profile_id = Some("  Conn-Work  ".into());
        let created = create_task_with(&conn, &with_profile, now).unwrap();
        assert_eq!(created.profile_id.as_deref(), Some("conn-work"));
        let fetched = get_task_with(&conn, &created.id).unwrap().unwrap();
        assert_eq!(fetched.profile_id.as_deref(), Some("conn-work"));

        // 非法 id 视为跟随默认
        let mut bad = input("manual", "");
        bad.profile_id = Some("bad id!".into());
        let plain = create_task_with(&conn, &bad, now).unwrap();
        assert!(plain.profile_id.is_none());
    }

    #[test]
    fn legacy_tasks_table_gets_profile_id_column() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, prompt TEXT NOT NULL,
                trigger_type TEXT NOT NULL DEFAULT 'cron', schedule TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1, silent INTEGER NOT NULL DEFAULT 0,
                next_run_at INTEGER, last_run_at INTEGER, last_status TEXT, last_summary TEXT,
                created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
            );",
        )
        .unwrap();
        ensure_task_schema(&conn).unwrap();
        let mut stmt = conn.prepare("PRAGMA table_info(tasks)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            cols.iter().any(|c| c == "profile_id"),
            "旧库应补上 profile_id 列"
        );
    }
}
