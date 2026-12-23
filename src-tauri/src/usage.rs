//! AI 用量统计与每日预算（A5，docs/05 §20）
//!
//! - 存储：主库 `ai_usage` 表，按「本地日期 + 模型」聚合（请求数 / 输入输出 token / 估算费用）
//! - 费用由前端按 pi-ai 模型目录里的单价换算成「美元微元」（1e-6 USD）传上来存；本地模型为 0
//! - 每日预算按 token 总量计：`used >= daily_tokens` 视为超出；超出后的动作（warn / downgrade / stop）
//!   由配置决定，前端在发请求前查 `ai_budget_check` 自行降级或停止

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::localtime;

/// 每日预算上限（token）
pub const MAX_DAILY_BUDGET_TOKENS: u32 = 100_000_000;
/// 汇总时最多回看的天数
pub const MAX_SUMMARY_DAYS: usize = 90;
/// 按次明细最多保留条数（FIFO 裁剪）
pub const MAX_LOG_ROWS: usize = 500;
/// 按次明细单次查询上限
pub const MAX_LOG_LIMIT: usize = 200;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageDay {
    pub day: String,
    pub requests: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageModelRow {
    pub model: String,
    pub requests: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
}

/// 单次请求的用量明细（最近 N 条）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageLogRow {
    pub id: i64,
    pub ts: i64,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_micros: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BudgetStatus {
    /// 每日 token 预算；0 = 不限制
    pub daily_tokens: u32,
    /// 超出后的动作：warn / downgrade / stop
    pub action: String,
    /// 今日已用 token（输入 + 输出）
    pub used_tokens: u64,
    /// 今日是否已超出预算
    pub exceeded: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub today: UsageDay,
    pub month: UsageDay,
    /// 近 N 天（含今天），倒序
    pub days: Vec<UsageDay>,
    /// 近 N 天按模型汇总（按 token 总量倒序）
    pub models: Vec<UsageModelRow>,
    pub budget: BudgetStatus,
}

/// 建表（幂等；store::migrate 会调用）
pub fn ensure_usage_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS ai_usage (
            day           TEXT NOT NULL,
            model         TEXT NOT NULL,
            requests      INTEGER NOT NULL DEFAULT 0,
            input_tokens  INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cost_micros   INTEGER NOT NULL DEFAULT 0,
            updated_at    INTEGER NOT NULL,
            PRIMARY KEY (day, model)
        );
        CREATE INDEX IF NOT EXISTS idx_ai_usage_day ON ai_usage(day);

        CREATE TABLE IF NOT EXISTS ai_usage_log (
            id            INTEGER PRIMARY KEY AUTOINCREMENT,
            ts            INTEGER NOT NULL,
            day           TEXT NOT NULL,
            model         TEXT NOT NULL,
            input_tokens  INTEGER NOT NULL DEFAULT 0,
            output_tokens INTEGER NOT NULL DEFAULT 0,
            cost_micros   INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_ai_usage_log_ts ON ai_usage_log(ts DESC);
        "#,
    )
}

/// 归一预算动作
pub fn normalize_budget_action(action: &str) -> String {
    match action.trim().to_ascii_lowercase().as_str() {
        "downgrade" => "downgrade".to_string(),
        "stop" => "stop".to_string(),
        _ => "warn".to_string(),
    }
}

fn clean_model(model: &str) -> String {
    let trimmed: String = model.trim().chars().take(80).collect();
    if trimmed.is_empty() {
        "unknown".to_string()
    } else {
        trimmed
    }
}

fn sat_i64(value: u64) -> i64 {
    if value > i64::MAX as u64 / 4 {
        i64::MAX / 4
    } else {
        value as i64
    }
}

/// 记一次模型请求的用量（按本地日期 + 模型累加）
pub fn record_usage_with(
    conn: &Connection,
    model: &str,
    input_tokens: u64,
    output_tokens: u64,
    cost_micros: u64,
    now_ms: i64,
) -> Result<(), String> {
    let day = localtime::local_day_string(now_ms);
    let model = clean_model(model);
    conn.execute(
        "INSERT INTO ai_usage (day, model, requests, input_tokens, output_tokens, cost_micros, updated_at)
         VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6)
         ON CONFLICT(day, model) DO UPDATE SET
            requests = requests + 1,
            input_tokens = input_tokens + excluded.input_tokens,
            output_tokens = output_tokens + excluded.output_tokens,
            cost_micros = cost_micros + excluded.cost_micros,
            updated_at = excluded.updated_at",
        params![
            day,
            model,
            sat_i64(input_tokens),
            sat_i64(output_tokens),
            sat_i64(cost_micros),
            now_ms
        ],
    )
    .map_err(|e| format!("记录用量失败：{e}"))?;
    conn.execute(
        "INSERT INTO ai_usage_log (ts, day, model, input_tokens, output_tokens, cost_micros)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            now_ms,
            day,
            model,
            sat_i64(input_tokens),
            sat_i64(output_tokens),
            sat_i64(cost_micros)
        ],
    )
    .map_err(|e| format!("记录用量明细失败：{e}"))?;
    // 只保留最近 MAX_LOG_ROWS 条，避免明细表无限增长
    conn.execute(
        "DELETE FROM ai_usage_log WHERE id NOT IN
            (SELECT id FROM ai_usage_log ORDER BY id DESC LIMIT ?1)",
        params![MAX_LOG_ROWS as i64],
    )
    .map_err(|e| format!("裁剪用量明细失败：{e}"))?;
    Ok(())
}

/// 最近的按次用量明细（新 → 旧，最多 limit 条）
pub fn recent_usage_with(conn: &Connection, limit: usize) -> Result<Vec<UsageLogRow>, String> {
    let limit = limit.clamp(1, MAX_LOG_LIMIT) as i64;
    let mut stmt = conn
        .prepare(
            "SELECT id, ts, model, input_tokens, output_tokens, cost_micros
             FROM ai_usage_log ORDER BY id DESC LIMIT ?1",
        )
        .map_err(|e| format!("读取用量明细失败：{e}"))?;
    let rows = stmt
        .query_map(params![limit], |row| {
            Ok(UsageLogRow {
                id: row.get(0)?,
                ts: row.get(1)?,
                model: row.get(2)?,
                input_tokens: row.get::<_, i64>(3)?.max(0) as u64,
                output_tokens: row.get::<_, i64>(4)?.max(0) as u64,
                cost_micros: row.get::<_, i64>(5)?.max(0) as u64,
            })
        })
        .map_err(|e| format!("读取用量明细失败：{e}"))?;
    Ok(rows.filter_map(Result::ok).collect())
}

fn sum_where(conn: &Connection, clause: &str, param: &str) -> Result<(u32, u64, u64, u64), String> {
    let sql = format!(
        "SELECT COALESCE(SUM(requests), 0), COALESCE(SUM(input_tokens), 0),
                COALESCE(SUM(output_tokens), 0), COALESCE(SUM(cost_micros), 0)
         FROM ai_usage WHERE {clause}"
    );
    conn.query_row(&sql, params![param], |row| {
        Ok((
            row.get::<_, i64>(0)? as u32,
            row.get::<_, i64>(1)? as u64,
            row.get::<_, i64>(2)? as u64,
            row.get::<_, i64>(3)? as u64,
        ))
    })
    .map_err(|e| format!("读取用量失败：{e}"))
}

fn day_row(conn: &Connection, day: &str) -> Result<UsageDay, String> {
    let (requests, input_tokens, output_tokens, cost_micros) = sum_where(conn, "day = ?1", day)?;
    Ok(UsageDay {
        day: day.to_string(),
        requests,
        input_tokens,
        output_tokens,
        cost_micros,
    })
}

/// 今日预算状态
pub fn budget_status_with(
    conn: &Connection,
    now_ms: i64,
    daily_tokens: u32,
    action: &str,
) -> Result<BudgetStatus, String> {
    let today = day_row(conn, &localtime::local_day_string(now_ms))?;
    let used_tokens = today.input_tokens.saturating_add(today.output_tokens);
    let exceeded = daily_tokens > 0 && used_tokens >= daily_tokens as u64;
    Ok(BudgetStatus {
        daily_tokens,
        action: normalize_budget_action(action),
        used_tokens,
        exceeded,
    })
}

/// 用量汇总：今天 / 本月 / 近 `days` 天 / 按模型 / 预算状态
pub fn summary_with(
    conn: &Connection,
    now_ms: i64,
    days: usize,
    daily_tokens: u32,
    action: &str,
) -> Result<UsageSummary, String> {
    let days = days.clamp(1, MAX_SUMMARY_DAYS);
    let today = day_row(conn, &localtime::local_day_string(now_ms))?;
    let month_prefix = format!("{}-%", today.day.chars().take(7).collect::<String>());
    let (requests, input_tokens, output_tokens, cost_micros) =
        sum_where(conn, "day LIKE ?1", &month_prefix)?;
    let month = UsageDay {
        day: today.day.chars().take(7).collect(),
        requests,
        input_tokens,
        output_tokens,
        cost_micros,
    };

    let day_list = localtime::recent_local_days(now_ms, days);
    let mut day_rows = Vec::with_capacity(day_list.len());
    for day in &day_list {
        day_rows.push(day_row(conn, day)?);
    }
    let oldest = day_list
        .last()
        .cloned()
        .unwrap_or_else(|| today.day.clone());

    let mut stmt = conn
        .prepare(
            "SELECT model, COALESCE(SUM(requests), 0), COALESCE(SUM(input_tokens), 0),
                    COALESCE(SUM(output_tokens), 0), COALESCE(SUM(cost_micros), 0)
             FROM ai_usage WHERE day >= ?1
             GROUP BY model
             ORDER BY COALESCE(SUM(input_tokens), 0) + COALESCE(SUM(output_tokens), 0) DESC, model ASC
             LIMIT 20",
        )
        .map_err(|e| format!("读取用量失败：{e}"))?;
    let models: Vec<UsageModelRow> = stmt
        .query_map(params![oldest], |row| {
            Ok(UsageModelRow {
                model: row.get(0)?,
                requests: row.get::<_, i64>(1)? as u32,
                input_tokens: row.get::<_, i64>(2)? as u64,
                output_tokens: row.get::<_, i64>(3)? as u64,
                cost_micros: row.get::<_, i64>(4)? as u64,
            })
        })
        .map_err(|e| format!("读取用量失败：{e}"))?
        .filter_map(Result::ok)
        .collect();

    let used_today = today.input_tokens.saturating_add(today.output_tokens);
    let budget = BudgetStatus {
        daily_tokens,
        action: normalize_budget_action(action),
        used_tokens: used_today,
        exceeded: daily_tokens > 0 && used_today >= daily_tokens as u64,
    };

    Ok(UsageSummary {
        today,
        month,
        days: day_rows,
        models,
        budget,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localtime;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_usage_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn records_accumulate_per_day_and_model() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        record_usage_with(&conn, "deepseek-v4-flash", 100, 20, 12, now).unwrap();
        record_usage_with(&conn, "deepseek-v4-flash", 50, 10, 8, now + 1000).unwrap();
        record_usage_with(&conn, "other-model", 10, 5, 1, now).unwrap();
        let summary = summary_with(&conn, now, 7, 0, "warn").unwrap();
        assert_eq!(summary.today.requests, 3);
        assert_eq!(summary.today.input_tokens, 160);
        assert_eq!(summary.today.output_tokens, 35);
        assert_eq!(summary.today.cost_micros, 21);
        assert_eq!(summary.days.len(), 7);
        assert_eq!(summary.days[0], summary.today);
        assert_eq!(summary.models.len(), 2);
        assert_eq!(summary.models[0].model, "deepseek-v4-flash");
        assert_eq!(summary.models[0].requests, 2);
        assert!(!summary.budget.exceeded);
    }

    #[test]
    fn budget_exceeds_at_threshold_and_reports_action() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        record_usage_with(&conn, "m", 300, 200, 0, now).unwrap();
        let under = budget_status_with(&conn, now, 1000, "warn").unwrap();
        assert!(!under.exceeded);
        let at = budget_status_with(&conn, now, 500, "downgrade").unwrap();
        assert!(at.exceeded, "用满 500 即视为超出");
        assert_eq!(at.action, "downgrade");
        assert_eq!(at.used_tokens, 500);
        let unlimited = budget_status_with(&conn, now, 0, "stop").unwrap();
        assert!(!unlimited.exceeded, "预算 0 表示不限制");
        assert_eq!(normalize_budget_action("weird"), "warn");
    }

    #[test]
    fn old_days_are_excluded_from_today_and_recent_window() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        let old = now - 40 * localtime::DAY_MS;
        record_usage_with(&conn, "old", 1000, 1000, 5, old).unwrap();
        record_usage_with(&conn, "new", 7, 3, 0, now).unwrap();
        let summary = summary_with(&conn, now, 7, 0, "warn").unwrap();
        assert_eq!(summary.today.input_tokens, 7);
        let all_recent: u64 = summary.days.iter().map(|d| d.input_tokens).sum();
        assert_eq!(all_recent, 7, "40 天前的记录不应落进近 7 天窗口");
        assert!(summary.models.iter().all(|m| m.model != "old"));
        assert_eq!(summary.days.len(), 7);
    }

    #[test]
    fn blank_model_is_normalized() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        record_usage_with(&conn, "   ", 1, 1, 0, now).unwrap();
        let summary = summary_with(&conn, now, 1, 0, "warn").unwrap();
        assert_eq!(summary.models[0].model, "unknown");
    }

    #[test]
    fn usage_log_records_recent_rows_and_caps() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_usage_schema(&conn).unwrap();
        let now = 1_800_000_000_000_i64;
        record_usage_with(&conn, "deepseek-v4-flash", 100, 20, 50, now).unwrap();
        record_usage_with(&conn, "deepseek-v4-pro", 300, 40, 90, now + 1000).unwrap();
        let rows = recent_usage_with(&conn, 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].model, "deepseek-v4-pro", "最新一条在最前");
        assert_eq!(
            (
                rows[0].input_tokens,
                rows[0].output_tokens,
                rows[0].cost_micros
            ),
            (300, 40, 90)
        );
        assert_eq!(rows[1].model, "deepseek-v4-flash");
        let one = recent_usage_with(&conn, 1).unwrap();
        assert_eq!(one.len(), 1);
        // 汇总仍与明细一致
        let summary = summary_with(&conn, now + 1000, 1, 0, "warn").unwrap();
        assert_eq!(summary.today.requests, 2);
        assert_eq!(summary.today.input_tokens, 400);
    }
}
