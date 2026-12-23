//! 宠物养成（v1.2 另一半）：等级 / 经验 / 每日互动上限 / 连续签到 / 成就 / 皮肤图鉴
//!
//! 设计口径（docs/15-PET-GROWTH.md）：
//!   - **每只宠物独立**：数据存在当前宠物 `data.db` 的 growth_* 表，切皮肤 = 切宠物 = 切养成档案
//!   - **纯本地、无惩罚**：不扣好感、不会掉级；互动有每日上限，防止刷、也不逼肝
//!   - **事件驱动**：互动来自点击 / 菜单投喂陪玩 / 聊天成功 / 定时任务成功；页面「养成」可查看与互动
//!   - 所有时间按本地日期（`localtime::local_day_string`）；跨日首次互动自动签到并累计连续天数

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// 每日签到经验（当天第一次有效互动时额外奖励）
pub const CHECKIN_EXP: u32 = 5;
/// 等级上限
pub const MAX_LEVEL: u32 = 10;

/// 等级门槛与称号：`(达到该等级所需累计经验, 称号)`
const LEVELS: [(u32, &str); 10] = [
    (0, "初次见面"),
    (20, "有点印象"),
    (60, "逐渐熟悉"),
    (140, "亲近"),
    (260, "好朋友"),
    (420, "亲密"),
    (650, "默契"),
    (950, "挚友"),
    (1350, "灵魂搭档"),
    (1850, "命中注定"),
];

/// 互动动作定义
pub struct ActionDef {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub exp: u32,
    pub daily_cap: u32,
    /// 是否可在养成页 / 右键菜单里手动触发（聊天、定时任务由事件触发）
    pub manual: bool,
}

const ACTIONS: [ActionDef; 5] = [
    ActionDef {
        id: "pet",
        label: "摸摸头",
        description: "点一点或摸摸宠物；单击宠物也会自动计数",
        exp: 2,
        daily_cap: 20,
        manual: true,
    },
    ActionDef {
        id: "feed",
        label: "投喂零食",
        description: "给宠物投喂一份小零食",
        exp: 5,
        daily_cap: 3,
        manual: true,
    },
    ActionDef {
        id: "play",
        label: "陪玩一下",
        description: "陪宠物玩一会儿；双击宠物也会计一次",
        exp: 4,
        daily_cap: 3,
        manual: true,
    },
    ActionDef {
        id: "chat",
        label: "聊天互动",
        description: "在聊天窗里完成一轮对话",
        exp: 3,
        daily_cap: 10,
        manual: false,
    },
    ActionDef {
        id: "task",
        label: "完成任务",
        description: "定时任务成功执行一次",
        exp: 6,
        daily_cap: 5,
        manual: false,
    },
];

pub fn action_def(id: &str) -> Option<&'static ActionDef> {
    ACTIONS.iter().find(|item| item.id == id.trim())
}

/// 成就定义（皮肤收集类在快照时按已拥有皮肤数解锁）
pub struct AchievementDef {
    pub id: &'static str,
    pub title: &'static str,
    pub description: &'static str,
}

const ACHIEVEMENTS: [AchievementDef; 14] = [
    AchievementDef {
        id: "interact_first",
        title: "初次互动",
        description: "和宠物完成第一次互动",
    },
    AchievementDef {
        id: "feed_first",
        title: "第一次投喂",
        description: "给宠物投喂一次零食",
    },
    AchievementDef {
        id: "chat_first",
        title: "初次对话",
        description: "完成一轮聊天",
    },
    AchievementDef {
        id: "task_first",
        title: "任务帮手",
        description: "定时任务成功执行一次",
    },
    AchievementDef {
        id: "level_3",
        title: "逐渐熟悉",
        description: "达到 Lv.3",
    },
    AchievementDef {
        id: "level_5",
        title: "好朋友",
        description: "达到 Lv.5",
    },
    AchievementDef {
        id: "level_7",
        title: "默契搭档",
        description: "达到 Lv.7",
    },
    AchievementDef {
        id: "level_10",
        title: "命中注定",
        description: "达到满级 Lv.10",
    },
    AchievementDef {
        id: "actions_50",
        title: "形影不离",
        description: "累计有效互动 50 次",
    },
    AchievementDef {
        id: "actions_200",
        title: "朝夕相处",
        description: "累计有效互动 200 次",
    },
    AchievementDef {
        id: "streak_3",
        title: "连续三天",
        description: "连续签到 3 天",
    },
    AchievementDef {
        id: "streak_7",
        title: "一周坚持",
        description: "连续签到 7 天",
    },
    AchievementDef {
        id: "collector_3",
        title: "小有收藏",
        description: "已拥有 3 款皮肤",
    },
    AchievementDef {
        id: "collector_5",
        title: "图鉴达人",
        description: "已拥有 5 款皮肤",
    },
];

fn achievement_def(id: &str) -> Option<&'static AchievementDef> {
    ACHIEVEMENTS.iter().find(|item| item.id == id)
}

/* -------------------------------------------------------------------------- */
/* 等级曲线                                                                    */
/* -------------------------------------------------------------------------- */

/// 等级信息（按累计经验换算）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthLevelInfo {
    pub level: u32,
    pub title: String,
    pub exp: u32,
    /// 当前等级起始经验
    pub level_exp: u32,
    /// 下一级所需经验（满级为 None）
    pub next_exp: Option<u32>,
    pub max_level: bool,
    /// 当前等级进度 0–1（满级为 1）
    pub progress: f64,
}

pub fn level_for_exp(exp: u32) -> GrowthLevelInfo {
    let mut level = 1u32;
    for (index, (threshold, _)) in LEVELS.iter().enumerate() {
        if exp >= *threshold {
            level = index as u32 + 1;
        } else {
            break;
        }
    }
    let index = (level - 1) as usize;
    let (level_exp, title) = LEVELS[index];
    let max_level = level >= MAX_LEVEL;
    let next_exp = if max_level {
        None
    } else {
        Some(LEVELS[index + 1].0)
    };
    let progress = match next_exp {
        Some(next) if next > level_exp => {
            ((exp - level_exp) as f64 / (next - level_exp) as f64).clamp(0.0, 1.0)
        }
        _ => 1.0,
    };
    GrowthLevelInfo {
        level,
        title: title.to_string(),
        exp,
        level_exp,
        next_exp,
        max_level,
        progress,
    }
}

/* -------------------------------------------------------------------------- */
/* 数据结构                                                                    */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthProfileView {
    pub exp: u32,
    pub level: u32,
    pub title: String,
    pub level_exp: u32,
    pub next_exp: Option<u32>,
    pub max_level: bool,
    pub progress: f64,
    pub total_actions: u32,
    pub pet_count: u32,
    pub feed_count: u32,
    pub play_count: u32,
    pub chat_count: u32,
    pub task_count: u32,
    pub streak: u32,
    pub best_streak: u32,
    pub last_active_day: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthDailyItem {
    pub action: String,
    pub label: String,
    pub description: String,
    pub exp: u32,
    pub cap: u32,
    pub count: u32,
    pub manual: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthTodayView {
    pub day: String,
    pub items: Vec<GrowthDailyItem>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthAchievementView {
    pub id: String,
    pub title: String,
    pub description: String,
    pub unlocked: bool,
    pub unlocked_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthSkinItem {
    pub id: String,
    pub name: String,
    pub current: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthSnapshot {
    pub profile: GrowthProfileView,
    pub today: GrowthTodayView,
    pub achievements: Vec<GrowthAchievementView>,
    pub skins: Vec<GrowthSkinItem>,
    pub skins_total: u32,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GrowthActionResult {
    pub action: String,
    pub label: String,
    pub gained_exp: u32,
    pub checkin_bonus: u32,
    pub capped: bool,
    pub level_before: u32,
    pub level_after: u32,
    pub level_up: bool,
    pub streak: u32,
    pub newly_unlocked: Vec<GrowthAchievementView>,
}

/* -------------------------------------------------------------------------- */
/* 建表与读写                                                                  */
/* -------------------------------------------------------------------------- */

/// 建表（幂等；`pet::ensure_pet_schema` 会调用）
pub fn ensure_growth_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS growth_profile (
            id              INTEGER PRIMARY KEY CHECK (id = 1),
            exp             INTEGER NOT NULL DEFAULT 0,
            total_actions   INTEGER NOT NULL DEFAULT 0,
            pet_count       INTEGER NOT NULL DEFAULT 0,
            feed_count      INTEGER NOT NULL DEFAULT 0,
            play_count      INTEGER NOT NULL DEFAULT 0,
            chat_count      INTEGER NOT NULL DEFAULT 0,
            task_count      INTEGER NOT NULL DEFAULT 0,
            streak          INTEGER NOT NULL DEFAULT 0,
            best_streak     INTEGER NOT NULL DEFAULT 0,
            last_active_day TEXT,
            created_at      INTEGER NOT NULL DEFAULT 0,
            updated_at      INTEGER NOT NULL DEFAULT 0
        );
        INSERT OR IGNORE INTO growth_profile (id, created_at, updated_at) VALUES (1, 0, 0);

        CREATE TABLE IF NOT EXISTS growth_daily (
            day    TEXT NOT NULL,
            action TEXT NOT NULL,
            count  INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (day, action)
        );

        CREATE TABLE IF NOT EXISTS growth_achievements (
            id          TEXT PRIMARY KEY,
            unlocked_at INTEGER NOT NULL
        );
        "#,
    )
}

#[derive(Debug, Clone)]
struct ProfileRow {
    exp: u32,
    total_actions: u32,
    pet_count: u32,
    feed_count: u32,
    play_count: u32,
    chat_count: u32,
    task_count: u32,
    streak: u32,
    best_streak: u32,
    last_active_day: Option<String>,
}

fn load_profile(conn: &Connection) -> Result<ProfileRow, String> {
    conn.execute(
        "INSERT OR IGNORE INTO growth_profile (id, created_at, updated_at) VALUES (1, 0, 0)",
        [],
    )
    .map_err(|e| format!("初始化养成档案失败：{e}"))?;
    conn.query_row(
        "SELECT exp, total_actions, pet_count, feed_count, play_count, chat_count, task_count,
                streak, best_streak, last_active_day
         FROM growth_profile WHERE id = 1",
        [],
        |row| {
            Ok(ProfileRow {
                exp: row.get::<_, i64>(0)?.max(0) as u32,
                total_actions: row.get::<_, i64>(1)?.max(0) as u32,
                pet_count: row.get::<_, i64>(2)?.max(0) as u32,
                feed_count: row.get::<_, i64>(3)?.max(0) as u32,
                play_count: row.get::<_, i64>(4)?.max(0) as u32,
                chat_count: row.get::<_, i64>(5)?.max(0) as u32,
                task_count: row.get::<_, i64>(6)?.max(0) as u32,
                streak: row.get::<_, i64>(7)?.max(0) as u32,
                best_streak: row.get::<_, i64>(8)?.max(0) as u32,
                last_active_day: row.get(9)?,
            })
        },
    )
    .map_err(|e| format!("读取养成档案失败：{e}"))
}

fn day_count(conn: &Connection, day: &str, action: &str) -> Result<u32, String> {
    conn.query_row(
        "SELECT count FROM growth_daily WHERE day = ?1 AND action = ?2",
        params![day, action],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map_err(|e| format!("读取今日互动失败：{e}"))
    .map(|value| value.unwrap_or(0).max(0) as u32)
}

/// 两天之间相差的天数（`YYYY-MM-DD`；解析失败返回 None）
fn day_gap(from: &str, to: &str) -> Option<i64> {
    fn parse(day: &str) -> Option<i64> {
        let mut parts = day.split('-');
        let y: i32 = parts.next()?.parse().ok()?;
        let m: u32 = parts.next()?.parse().ok()?;
        let d: u32 = parts.next()?.parse().ok()?;
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        Some(crate::localtime::days_from_civil(y, m, d))
    }
    Some(parse(to)? - parse(from)?)
}

fn unlocked_set(conn: &Connection) -> Result<Vec<(String, i64)>, String> {
    let mut stmt = conn
        .prepare("SELECT id, unlocked_at FROM growth_achievements")
        .map_err(|e| format!("读取成就失败：{e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(|e| format!("读取成就失败：{e}"))?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// 条件满足的成就 id（不含皮肤收集类：那两个在快照时按皮肤数判断）
fn earned_achievements(profile: &ProfileRow) -> Vec<&'static str> {
    let level = level_for_exp(profile.exp).level;
    let mut out = Vec::new();
    let mut check = |cond: bool, id: &'static str| {
        if cond {
            out.push(id);
        }
    };
    check(profile.total_actions >= 1, "interact_first");
    check(profile.feed_count >= 1, "feed_first");
    check(profile.chat_count >= 1, "chat_first");
    check(profile.task_count >= 1, "task_first");
    check(level >= 3, "level_3");
    check(level >= 5, "level_5");
    check(level >= 7, "level_7");
    check(level >= MAX_LEVEL, "level_10");
    check(profile.total_actions >= 50, "actions_50");
    check(profile.total_actions >= 200, "actions_200");
    check(profile.streak >= 3 || profile.best_streak >= 3, "streak_3");
    check(profile.streak >= 7 || profile.best_streak >= 7, "streak_7");
    out
}

/// 解锁所有当前满足条件的成就，返回本次新解锁的成就视图
fn unlock_earned(
    conn: &Connection,
    profile: &ProfileRow,
    now_ms: i64,
) -> Result<Vec<GrowthAchievementView>, String> {
    let earned = earned_achievements(profile);
    let existing = unlocked_set(conn)?;
    let mut unlocked = Vec::new();
    for id in earned {
        if existing.iter().any(|(item, _)| item == id) {
            continue;
        }
        conn.execute(
            "INSERT OR IGNORE INTO growth_achievements (id, unlocked_at) VALUES (?1, ?2)",
            params![id, now_ms],
        )
        .map_err(|e| format!("保存成就失败：{e}"))?;
        if let Some(def) = achievement_def(id) {
            unlocked.push(GrowthAchievementView {
                id: def.id.to_string(),
                title: def.title.to_string(),
                description: def.description.to_string(),
                unlocked: true,
                unlocked_at: Some(now_ms),
            });
        }
    }
    Ok(unlocked)
}

fn unlock_skin_achievements(
    conn: &Connection,
    skins_total: u32,
    now_ms: i64,
) -> Result<(), String> {
    let mut wanted: Vec<&'static str> = Vec::new();
    if skins_total >= 3 {
        wanted.push("collector_3");
    }
    if skins_total >= 5 {
        wanted.push("collector_5");
    }
    for id in wanted {
        conn.execute(
            "INSERT OR IGNORE INTO growth_achievements (id, unlocked_at) VALUES (?1, ?2)",
            params![id, now_ms],
        )
        .map_err(|e| format!("保存成就失败：{e}"))?;
    }
    Ok(())
}

/// 记录一次互动（按给定本地日期；测试用）
pub fn apply_action_on_day(
    conn: &Connection,
    action: &str,
    day: &str,
    now_ms: i64,
) -> Result<GrowthActionResult, String> {
    let def = action_def(action).ok_or_else(|| format!("未知的养成互动：{action}"))?;
    let mut profile = load_profile(conn)?;
    let level_before = level_for_exp(profile.exp).level;

    let used = day_count(conn, day, def.id)?;
    if used >= def.daily_cap {
        return Ok(GrowthActionResult {
            action: def.id.to_string(),
            label: def.label.to_string(),
            gained_exp: 0,
            checkin_bonus: 0,
            capped: true,
            level_before,
            level_after: level_before,
            level_up: false,
            streak: profile.streak,
            newly_unlocked: Vec::new(),
        });
    }

    // 连续签到：当天第一次有效互动时更新（昨天来过则 +1，否则从 1 重新开始）
    let mut checkin_bonus = 0u32;
    if profile.last_active_day.as_deref() != Some(day) {
        let next_streak = match profile
            .last_active_day
            .as_deref()
            .and_then(|last| day_gap(last, day))
        {
            Some(1) => profile.streak.saturating_add(1).max(1),
            _ => 1,
        };
        profile.streak = next_streak;
        profile.best_streak = profile.best_streak.max(next_streak);
        profile.last_active_day = Some(day.to_string());
        checkin_bonus = CHECKIN_EXP;
    }

    let gained = def.exp + checkin_bonus;
    profile.exp = profile.exp.saturating_add(gained);
    profile.total_actions = profile.total_actions.saturating_add(1);
    match def.id {
        "pet" => profile.pet_count = profile.pet_count.saturating_add(1),
        "feed" => profile.feed_count = profile.feed_count.saturating_add(1),
        "play" => profile.play_count = profile.play_count.saturating_add(1),
        "chat" => profile.chat_count = profile.chat_count.saturating_add(1),
        "task" => profile.task_count = profile.task_count.saturating_add(1),
        _ => {}
    }

    conn.execute(
        "INSERT INTO growth_daily (day, action, count) VALUES (?1, ?2, 1)
         ON CONFLICT(day, action) DO UPDATE SET count = count + 1",
        params![day, def.id],
    )
    .map_err(|e| format!("保存今日互动失败：{e}"))?;
    conn.execute(
        "UPDATE growth_profile SET exp = ?1, total_actions = ?2, pet_count = ?3, feed_count = ?4,
                play_count = ?5, chat_count = ?6, task_count = ?7, streak = ?8, best_streak = ?9,
                last_active_day = ?10, updated_at = ?11
         WHERE id = 1",
        params![
            profile.exp as i64,
            profile.total_actions as i64,
            profile.pet_count as i64,
            profile.feed_count as i64,
            profile.play_count as i64,
            profile.chat_count as i64,
            profile.task_count as i64,
            profile.streak as i64,
            profile.best_streak as i64,
            profile.last_active_day,
            now_ms
        ],
    )
    .map_err(|e| format!("保存养成档案失败：{e}"))?;

    let newly_unlocked = unlock_earned(conn, &profile, now_ms)?;
    let level_after = level_for_exp(profile.exp).level;
    Ok(GrowthActionResult {
        action: def.id.to_string(),
        label: def.label.to_string(),
        gained_exp: gained,
        checkin_bonus,
        capped: false,
        level_before,
        level_after,
        level_up: level_after > level_before,
        streak: profile.streak,
        newly_unlocked,
    })
}

/// 记录一次互动（按当前本地日期）
pub fn record_action_with(
    conn: &Connection,
    action: &str,
    now_ms: i64,
) -> Result<GrowthActionResult, String> {
    let day = crate::localtime::local_day_string(now_ms);
    apply_action_on_day(conn, action, &day, now_ms)
}

fn profile_view(profile: &ProfileRow) -> GrowthProfileView {
    let level = level_for_exp(profile.exp);
    GrowthProfileView {
        exp: profile.exp,
        level: level.level,
        title: level.title,
        level_exp: level.level_exp,
        next_exp: level.next_exp,
        max_level: level.max_level,
        progress: level.progress,
        total_actions: profile.total_actions,
        pet_count: profile.pet_count,
        feed_count: profile.feed_count,
        play_count: profile.play_count,
        chat_count: profile.chat_count,
        task_count: profile.task_count,
        streak: profile.streak,
        best_streak: profile.best_streak,
        last_active_day: profile.last_active_day.clone(),
    }
}

/// 只读养成档案摘要（右键菜单显示用）
pub fn profile_with(conn: &Connection, now_ms: i64) -> Result<GrowthProfileView, String> {
    let profile = load_profile(conn)?;
    let _ = now_ms;
    Ok(profile_view(&profile))
}

/// 完整快照（养成页）：档案 + 今日互动 + 成就 + 皮肤图鉴
pub fn snapshot_with(
    conn: &Connection,
    skins: &[GrowthSkinItem],
    now_ms: i64,
) -> Result<GrowthSnapshot, String> {
    let profile = load_profile(conn)?;
    let day = crate::localtime::local_day_string(now_ms);
    let mut items = Vec::with_capacity(ACTIONS.len());
    for def in ACTIONS.iter() {
        items.push(GrowthDailyItem {
            action: def.id.to_string(),
            label: def.label.to_string(),
            description: def.description.to_string(),
            exp: def.exp,
            cap: def.daily_cap,
            count: day_count(conn, &day, def.id)?.min(def.daily_cap),
            manual: def.manual,
        });
    }
    let skins_total = skins.len() as u32;
    unlock_skin_achievements(conn, skins_total, now_ms)?;
    let unlocked = unlocked_set(conn)?;
    let achievements = ACHIEVEMENTS
        .iter()
        .map(|def| {
            let hit = unlocked.iter().find(|(id, _)| id == def.id);
            GrowthAchievementView {
                id: def.id.to_string(),
                title: def.title.to_string(),
                description: def.description.to_string(),
                unlocked: hit.is_some(),
                unlocked_at: hit.map(|(_, at)| *at),
            }
        })
        .collect();
    Ok(GrowthSnapshot {
        profile: profile_view(&profile),
        today: GrowthTodayView { day, items },
        achievements,
        skins: skins.to_vec(),
        skins_total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_growth_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn level_curve_boundaries_and_titles() {
        let l1 = level_for_exp(0);
        assert_eq!(
            (l1.level, l1.title.as_str(), l1.next_exp),
            (1, "初次见面", Some(20))
        );
        assert_eq!(l1.progress, 0.0);
        let l2 = level_for_exp(20);
        assert_eq!((l2.level, l2.title.as_str()), (2, "有点印象"));
        let mid = level_for_exp(40);
        assert_eq!(mid.level, 2);
        assert!((mid.progress - 0.5).abs() < 1e-9);
        let max = level_for_exp(5000);
        assert_eq!(max.level, MAX_LEVEL);
        assert!(max.max_level && max.next_exp.is_none());
        assert_eq!(max.progress, 1.0);
    }

    #[test]
    fn action_gains_exp_and_respects_daily_cap() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        let first = apply_action_on_day(&conn, "feed", "2026-12-16", now).unwrap();
        assert_eq!(first.gained_exp, 5 + CHECKIN_EXP, "首次互动含签到奖励");
        assert_eq!(first.checkin_bonus, CHECKIN_EXP);
        assert_eq!(first.streak, 1);
        assert!(first.newly_unlocked.iter().any(|a| a.id == "feed_first"));
        assert!(first
            .newly_unlocked
            .iter()
            .any(|a| a.id == "interact_first"));

        let second = apply_action_on_day(&conn, "feed", "2026-12-16", now).unwrap();
        assert_eq!(second.gained_exp, 5);
        assert_eq!(second.checkin_bonus, 0, "同一天不再给签到奖励");

        // 第 3 次达到每日上限（feed cap = 3）；之后不再加经验
        let third = apply_action_on_day(&conn, "feed", "2026-12-16", now).unwrap();
        assert!(!third.capped);
        assert_eq!(third.gained_exp, 5);
        for _ in 0..3 {
            let capped = apply_action_on_day(&conn, "feed", "2026-12-16", now).unwrap();
            assert!(capped.capped, "达到每日上限后不再加经验");
            assert_eq!(capped.gained_exp, 0);
        }
        let view = profile_with(&conn, now).unwrap();
        assert_eq!(view.exp, 5 + CHECKIN_EXP + 5 + 5);
        assert_eq!(view.feed_count, 3);
        assert!(apply_action_on_day(&conn, "unknown", "2026-12-16", now).is_err());
    }

    #[test]
    fn streak_increments_on_consecutive_days_and_resets_after_gap() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        apply_action_on_day(&conn, "pet", "2026-12-16", now).unwrap();
        let d2 = apply_action_on_day(&conn, "pet", "2026-12-17", now).unwrap();
        assert_eq!(d2.streak, 2);
        assert_eq!(d2.checkin_bonus, CHECKIN_EXP);
        let d3 = apply_action_on_day(&conn, "pet", "2026-12-18", now).unwrap();
        assert_eq!(d3.streak, 3);
        assert!(d3.newly_unlocked.iter().any(|a| a.id == "streak_3"));

        let gap = apply_action_on_day(&conn, "pet", "2026-12-21", now).unwrap();
        assert_eq!(gap.streak, 1, "断签后从 1 重新开始");
        let view = profile_with(&conn, now).unwrap();
        assert_eq!(view.streak, 1);
        assert_eq!(view.best_streak, 3, "最长连续记录保留");
    }

    #[test]
    fn snapshot_reports_today_counts_achievements_and_skins() {
        let conn = db();
        let now = 1_800_000_000_000_i64;
        // 取本地日期再按该日期写入，避免测试机时区影响
        let day = crate::localtime::local_day_string(now);
        apply_action_on_day(&conn, "pet", &day, now).unwrap();
        apply_action_on_day(&conn, "chat", &day, now).unwrap();
        let skins = vec![
            GrowthSkinItem {
                id: "a".into(),
                name: "皮肤 A".into(),
                current: true,
            },
            GrowthSkinItem {
                id: "b".into(),
                name: "皮肤 B".into(),
                current: false,
            },
        ];
        let snap = snapshot_with(&conn, &skins, now).unwrap();
        assert_eq!(snap.today.day, day);
        let pet_item = snap.today.items.iter().find(|i| i.action == "pet").unwrap();
        assert_eq!(
            (pet_item.count, pet_item.cap, pet_item.manual),
            (1, 20, true)
        );
        let chat_item = snap
            .today
            .items
            .iter()
            .find(|i| i.action == "chat")
            .unwrap();
        assert_eq!(chat_item.count, 1);
        assert!(!chat_item.manual);
        let first = snap
            .achievements
            .iter()
            .find(|a| a.id == "interact_first")
            .unwrap();
        assert!(first.unlocked && first.unlocked_at.is_some());
        let collector = snap
            .achievements
            .iter()
            .find(|a| a.id == "collector_3")
            .unwrap();
        assert!(!collector.unlocked, "只有 2 款皮肤时不解锁 3 款成就");
        assert_eq!(snap.skins_total, 2);

        let three = vec![
            GrowthSkinItem {
                id: "a".into(),
                name: "A".into(),
                current: true,
            },
            GrowthSkinItem {
                id: "b".into(),
                name: "B".into(),
                current: false,
            },
            GrowthSkinItem {
                id: "c".into(),
                name: "C".into(),
                current: false,
            },
        ];
        let snap3 = snapshot_with(&conn, &three, now).unwrap();
        assert!(snap3
            .achievements
            .iter()
            .find(|a| a.id == "collector_3")
            .map(|a| a.unlocked)
            .unwrap_or(false));
    }
}
