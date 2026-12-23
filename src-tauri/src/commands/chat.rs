//! AI 聊天会话存储（A0）
//!
//! 表结构见 `store::migrate`：`chats`（一行一个对话）+ `chat_messages`（纯文本消息）。
//! 只做持久化，不碰模型调用；前端聊天的流式内容在结束时才落库，
//! 失败的半截回复不写入，重试时按库里的历史 + 上一条用户消息重发。
//!
//! 约定：
//!   - 消息角色只允许 `user` / `assistant`（系统提示词不落库）
//!   - 标题默认「新对话」，第一条用户消息自动把标题改成它的首行摘要
//!   - 删除会话级联删除消息（依赖 `PRAGMA foreign_keys = ON`，`store::init` 已开）

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tauri::{AppHandle, Runtime};

/// 新会话默认标题
const DEFAULT_TITLE: &str = "新对话";
/// 自动标题最多保留的字符数
const TITLE_MAX_CHARS: usize = 24;
/// 手动 / 显式标题的字符上限
const EXPLICIT_TITLE_MAX_CHARS: usize = 60;
/// 单条消息上限（字符）——防止误传超长文本把 SQLite 撑爆
const MESSAGE_MAX_CHARS: usize = 200_000;

/// 进程内自增序号：同一毫秒内连续发消息也不会撞 id
static SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub chat_id: String,
    pub role: String,
    pub content: String,
    pub created_at: i64,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn next_id(prefix: &str) -> String {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    format!("{prefix}-{}-{seq}", now_ms())
}

fn is_valid_role(role: &str) -> bool {
    matches!(role, "user" | "assistant")
}

/// 清洗标题：合并空白、限长；空值回落默认标题
fn clean_title(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return DEFAULT_TITLE.to_string();
    }
    let mut out: String = collapsed.chars().take(max_chars).collect();
    if collapsed.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// 从第一条用户消息生成标题：取第一行非空内容
fn title_from_message(content: &str) -> String {
    let line = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    clean_title(line, TITLE_MAX_CHARS)
}

fn create_chat_with(
    conn: &Connection,
    title: Option<&str>,
    now: i64,
    id: &str,
) -> Result<ChatSummary, String> {
    let title = title
        .map(|t| clean_title(t, EXPLICIT_TITLE_MAX_CHARS))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| DEFAULT_TITLE.to_string());
    conn.execute(
        "INSERT INTO chats (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
        params![id, title, now],
    )
    .map_err(|e| format!("新建对话失败: {e}"))?;
    Ok(ChatSummary {
        id: id.to_string(),
        title,
        created_at: now,
        updated_at: now,
    })
}

fn append_message_with(
    conn: &Connection,
    chat_id: &str,
    role: &str,
    content: &str,
    now: i64,
    id: &str,
) -> Result<ChatMessage, String> {
    if !is_valid_role(role) {
        return Err(format!("不支持的消息角色：{role}"));
    }
    if content.trim().is_empty() {
        return Err("消息内容不能为空".to_string());
    }
    if content.chars().count() > MESSAGE_MAX_CHARS {
        return Err(format!("消息过长（上限 {MESSAGE_MAX_CHARS} 字符）"));
    }

    let existing: Option<String> = conn
        .query_row(
            "SELECT title FROM chats WHERE id = ?1",
            params![chat_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("读取对话失败: {e}"))?;
    let Some(current_title) = existing else {
        return Err("对话不存在".to_string());
    };

    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("写入消息失败: {e}"))?;
    tx.execute(
        "INSERT INTO chat_messages (id, chat_id, role, content, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, chat_id, role, content, now],
    )
    .map_err(|e| format!("写入消息失败: {e}"))?;

    // 第一条用户消息自动起标题：只在仍是默认标题时改，不覆盖用户 / 旧标题
    let next_title = if role == "user" && current_title == DEFAULT_TITLE {
        let title = title_from_message(content);
        if title == DEFAULT_TITLE {
            current_title
        } else {
            tx.execute(
                "UPDATE chats SET title = ?1, updated_at = ?2 WHERE id = ?3",
                params![title, now, chat_id],
            )
            .map_err(|e| format!("更新对话失败: {e}"))?;
            title
        }
    } else {
        tx.execute(
            "UPDATE chats SET updated_at = ?1 WHERE id = ?2",
            params![now, chat_id],
        )
        .map_err(|e| format!("更新对话失败: {e}"))?;
        current_title
    };
    let _ = next_title;
    tx.commit().map_err(|e| format!("提交消息失败: {e}"))?;

    Ok(ChatMessage {
        id: id.to_string(),
        chat_id: chat_id.to_string(),
        role: role.to_string(),
        content: content.to_string(),
        created_at: now,
    })
}

fn list_chats_with(conn: &Connection) -> Result<Vec<ChatSummary>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, title, created_at, updated_at
             FROM chats
             ORDER BY updated_at DESC, rowid DESC",
        )
        .map_err(|e| format!("读取对话列表失败: {e}"))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(ChatSummary {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })
        .map_err(|e| format!("读取对话列表失败: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("读取对话列表失败: {e}"))
}

fn list_messages_with(conn: &Connection, chat_id: &str) -> Result<Vec<ChatMessage>, String> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM chats WHERE id = ?1",
            params![chat_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("读取对话失败: {e}"))?;
    if exists.is_none() {
        return Err("对话不存在".to_string());
    }

    let mut stmt = conn
        .prepare(
            "SELECT id, chat_id, role, content, created_at
             FROM chat_messages
             WHERE chat_id = ?1
             ORDER BY created_at ASC, rowid ASC",
        )
        .map_err(|e| format!("读取消息失败: {e}"))?;
    let rows = stmt
        .query_map(params![chat_id], |row| {
            Ok(ChatMessage {
                id: row.get(0)?,
                chat_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
            })
        })
        .map_err(|e| format!("读取消息失败: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("读取消息失败: {e}"))
}

fn delete_chat_with(conn: &Connection, chat_id: &str) -> Result<bool, String> {
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("删除对话失败: {e}"))?;
    tx.execute(
        "DELETE FROM chat_messages WHERE chat_id = ?1",
        params![chat_id],
    )
    .map_err(|e| format!("删除消息失败: {e}"))?;
    // 上下文压缩记录（A3 后续）随会话一起清理；老库可能没有这张表，忽略错误
    let _ = tx.execute(
        "DELETE FROM chat_compactions WHERE chat_id = ?1",
        params![chat_id],
    );
    let removed = tx
        .execute("DELETE FROM chats WHERE id = ?1", params![chat_id])
        .map_err(|e| format!("删除对话失败: {e}"))?;
    tx.commit().map_err(|e| format!("删除对话失败: {e}"))?;
    Ok(removed > 0)
}

/// 上下文压缩记录（`chat_compactions`）：较早的 `covered` 条消息以 `summary` 形式带给模型
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ChatCompaction {
    pub chat_id: String,
    pub summary: String,
    /// 已被摘要覆盖的历史消息条数
    pub covered: usize,
    pub updated_at: i64,
}

fn compaction_get_with(conn: &Connection, chat_id: &str) -> Result<Option<ChatCompaction>, String> {
    let row = conn
        .query_row(
            "SELECT chat_id, summary, covered, updated_at FROM chat_compactions WHERE chat_id = ?1",
            params![chat_id],
            |row| {
                Ok(ChatCompaction {
                    chat_id: row.get(0)?,
                    summary: row.get(1)?,
                    covered: row.get::<_, i64>(2)?.max(0) as usize,
                    updated_at: row.get(3)?,
                })
            },
        )
        .optional()
        .map_err(|e| format!("读取上下文压缩记录失败: {e}"))?;
    Ok(row)
}

fn compaction_save_with(
    conn: &Connection,
    chat_id: &str,
    summary: &str,
    covered: usize,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO chat_compactions (chat_id, summary, covered, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(chat_id) DO UPDATE SET
             summary = excluded.summary,
             covered = excluded.covered,
             updated_at = excluded.updated_at",
        params![chat_id, summary, covered as i64, now],
    )
    .map_err(|e| format!("保存上下文压缩记录失败: {e}"))?;
    Ok(())
}

fn compaction_clear_with(conn: &Connection, chat_id: &str) -> Result<bool, String> {
    let removed = conn
        .execute(
            "DELETE FROM chat_compactions WHERE chat_id = ?1",
            params![chat_id],
        )
        .map_err(|e| format!("清除上下文压缩记录失败: {e}"))?;
    Ok(removed > 0)
}

/* -------------------------------------------------------------------------- */
/* Tauri 命令（A3 后续：聊天数据按当前宠物隔离，读写 `pets/<petId>/data.db`）    */
/* -------------------------------------------------------------------------- */

#[tauri::command]
pub fn chat_list<R: Runtime>(app: AppHandle<R>) -> Result<Vec<ChatSummary>, String> {
    crate::pet::with_current_db(&app, list_chats_with)
}

#[tauri::command]
pub fn chat_create<R: Runtime>(
    app: AppHandle<R>,
    title: Option<String>,
) -> Result<ChatSummary, String> {
    crate::pet::with_current_db(&app, |conn| {
        create_chat_with(conn, title.as_deref(), now_ms(), &next_id("c"))
    })
}

#[tauri::command]
pub fn chat_messages<R: Runtime>(
    app: AppHandle<R>,
    chat_id: String,
) -> Result<Vec<ChatMessage>, String> {
    crate::pet::with_current_db(&app, |conn| list_messages_with(conn, &chat_id))
}

#[tauri::command]
pub fn chat_append_message<R: Runtime>(
    app: AppHandle<R>,
    chat_id: String,
    role: String,
    content: String,
) -> Result<ChatMessage, String> {
    crate::pet::with_current_db(&app, |conn| {
        append_message_with(conn, &chat_id, &role, &content, now_ms(), &next_id("m"))
    })
}

#[tauri::command]
pub fn chat_delete<R: Runtime>(app: AppHandle<R>, chat_id: String) -> Result<bool, String> {
    crate::pet::with_current_db(&app, |conn| delete_chat_with(conn, &chat_id))
}

/// 读取会话的上下文压缩记录（没有返回 null）
#[tauri::command]
pub fn chat_compaction_get<R: Runtime>(
    app: AppHandle<R>,
    chat_id: String,
) -> Result<Option<ChatCompaction>, String> {
    crate::pet::with_current_db(&app, |conn| compaction_get_with(conn, &chat_id))
}

/// 保存会话的上下文压缩记录
#[tauri::command]
pub fn chat_compaction_save<R: Runtime>(
    app: AppHandle<R>,
    chat_id: String,
    summary: String,
    covered: usize,
) -> Result<(), String> {
    crate::pet::with_current_db(&app, |conn| {
        compaction_save_with(conn, &chat_id, &summary, covered, now_ms())
    })
}

/// 清除会话的上下文压缩记录
#[tauri::command]
pub fn chat_compaction_clear<R: Runtime>(
    app: AppHandle<R>,
    chat_id: String,
) -> Result<bool, String> {
    crate::pet::with_current_db(&app, |conn| compaction_clear_with(conn, &chat_id))
}

/* -------------------------------------------------------------------------- */
/* 聊天窗形态布局（A1：宠物头顶气泡 / 侧边面板）                                */
/* -------------------------------------------------------------------------- */

/// 气泡形态下由前端量完内容高后回报（逻辑像素）；窗口尺寸与贴位随之更新
///
/// 当前配置不是气泡形态时静默忽略（前端切换形态瞬间可能有一次迟到的回调）。
#[tauri::command]
pub fn chat_fit<R: Runtime>(app: AppHandle<R>, height: f64) -> Result<(), String> {
    if !height.is_finite() {
        return Ok(());
    }
    crate::windows::fit_chat_form(&app, height).map_err(|e| format!("调整聊天窗失败: {e}"))
}

/// 配置里的聊天形态变化后重新摆放聊天窗（设置页切换形态 / 窗口挂载时调用）
#[tauri::command]
pub fn chat_apply_form<R: Runtime>(app: AppHandle<R>) -> Result<(), String> {
    crate::windows::apply_chat_form(&app, None).map_err(|e| format!("调整聊天窗失败: {e}"))
}

/// 气泡形态下用户手动拖动后调用：之后只随内容调高，不再自动吸回宠物头顶
#[tauri::command]
pub fn chat_set_manual(manual: bool) {
    crate::windows::set_chat_bubble_manual(manual);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        store::migrate(&conn).unwrap();
        conn
    }

    #[test]
    fn create_append_and_list_messages_in_order() {
        let conn = db();
        let chat = create_chat_with(&conn, None, 1000, "c1").unwrap();
        assert_eq!(chat.title, DEFAULT_TITLE);
        assert_eq!(chat.created_at, 1000);
        assert_eq!(chat.updated_at, 1000);

        let u = append_message_with(&conn, "c1", "user", "  你好\n第二行  ", 1100, "m1").unwrap();
        assert_eq!(u.role, "user");
        assert_eq!(u.content, "  你好\n第二行  ", "内容原样保存，不改写空白");
        let a = append_message_with(&conn, "c1", "assistant", "你好呀", 1200, "m2").unwrap();
        assert_eq!(a.role, "assistant");

        let chats = list_chats_with(&conn).unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].title, "你好", "第一条用户消息自动起标题（取首行）");
        assert_eq!(chats[0].updated_at, 1200, "每次追加消息刷新 updatedAt");

        let list = list_messages_with(&conn, "c1").unwrap();
        assert_eq!(
            list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m1", "m2"]
        );
        assert_eq!(list[1].content, "你好呀");
    }

    #[test]
    fn title_truncates_long_first_message_and_stays_after_followups() {
        let conn = db();
        create_chat_with(&conn, None, 1, "c1").unwrap();
        let long = "这是一条很长很长很长很长很长很长很长很长很长的用户消息";
        append_message_with(&conn, "c1", "user", long, 2, "m1").unwrap();
        let title = &list_chats_with(&conn).unwrap()[0].title;
        assert!(title.ends_with('…'), "超长标题应截断加省略号: {title}");
        assert_eq!(title.chars().count(), TITLE_MAX_CHARS + 1);

        append_message_with(&conn, "c1", "user", "第二条消息不该改标题", 3, "m2").unwrap();
        assert_eq!(&list_chats_with(&conn).unwrap()[0].title, title);
    }

    #[test]
    fn explicit_title_wins_and_is_cleaned() {
        let conn = db();
        let chat = create_chat_with(&conn, Some("  我的   对话  "), 1, "c1").unwrap();
        assert_eq!(chat.title, "我的 对话");
        append_message_with(&conn, "c1", "user", "hello", 2, "m1").unwrap();
        assert_eq!(list_chats_with(&conn).unwrap()[0].title, "我的 对话");
    }

    #[test]
    fn rejects_bad_input_and_missing_chat() {
        let conn = db();
        create_chat_with(&conn, None, 1, "c1").unwrap();
        assert!(append_message_with(&conn, "c1", "system", "x", 2, "m1").is_err());
        assert!(append_message_with(&conn, "c1", "user", "   ", 2, "m1").is_err());
        assert!(append_message_with(&conn, "missing", "user", "x", 2, "m1").is_err());
        assert!(list_messages_with(&conn, "missing").is_err());

        let huge = "x".repeat(MESSAGE_MAX_CHARS + 1);
        assert!(append_message_with(&conn, "c1", "user", &huge, 2, "m1").is_err());
    }

    #[test]
    fn chat_ordering_follows_updated_at_and_delete_cascades() {
        let conn = db();
        create_chat_with(&conn, Some("旧"), 100, "c1").unwrap();
        create_chat_with(&conn, Some("新"), 200, "c2").unwrap();
        assert_eq!(
            list_chats_with(&conn)
                .unwrap()
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["c2", "c1"]
        );

        append_message_with(&conn, "c1", "user", "顶上来", 300, "m1").unwrap();
        assert_eq!(list_chats_with(&conn).unwrap()[0].id, "c1");

        assert!(delete_chat_with(&conn, "c1").unwrap());
        assert!(!delete_chat_with(&conn, "c1").unwrap());
        assert!(list_messages_with(&conn, "c1").is_err());
        let leftover: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM chat_messages WHERE chat_id = 'c1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leftover, 0, "删除会话要连同消息一起删掉");
    }

    #[test]
    fn migrate_is_idempotent_with_chat_tables() {
        let conn = db();
        store::migrate(&conn).unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('chats','chat_messages')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn generated_ids_are_unique_within_same_millisecond() {
        let a = next_id("m");
        let b = next_id("m");
        assert_ne!(a, b);
        assert!(a.starts_with("m-"));
        assert!(a.len() <= 64, "id 会进 Tauri 事件/日志，保持短小");
    }
}
