//! 长期记忆（A5，docs/05 §4.5 / §20）
//!
//! A3 已经有 `memories` 表与 `memory_search` / `memory_write` 两个工具；A5 补：
//!   - 审查界面用的增删改查（按作用域 / 关键词浏览、编辑、删除、清空）
//!   - 每轮对话开始前的**检索注入**：`recall_memories_with` 按当前用户消息打分取 top-K，
//!     由前端拼进 system prompt（「长期记忆（仅供参考）」段落）
//!
//! 作用域口径：`global` 跨会话 / `workspace` 绑定当前宠物数据目录 / `session` 只属于
//! 写入时的那个会话（检索时按 session_id 过滤）。所有数据都在当前宠物的 `data.db` 里。

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

/// 单条记忆上限（字符）
pub const MEMORY_MAX_CHARS: usize = 2_000;
/// 每轮注入的最大条数
pub const RECALL_DEFAULT_LIMIT: usize = 8;
/// 检索注入的总字数上限
pub const RECALL_MAX_CHARS: usize = 1_600;
/// 单条注入内容的最大字数
const RECALL_ITEM_CHARS: usize = 240;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRecord {
    pub id: i64,
    pub scope: String,
    pub content: String,
    pub created_at: i64,
    /// 旧数据没有更新时间时回落为 created_at
    pub updated_at: i64,
}

/// 补列 / 建索引（幂等；旧库的 memories 表缺 updated_at 时补上）
pub fn ensure_memory_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    let has_updated_at = conn
        .prepare("PRAGMA table_info(memories)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(Result::ok)
        .any(|name| name == "updated_at");
    if !has_updated_at {
        conn.execute(
            "ALTER TABLE memories ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    Ok(())
}

/// 作用域校验：只接受 global / workspace / session
pub fn parse_scope(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "global" => Ok("global"),
        "workspace" => Ok("workspace"),
        "session" => Ok("session"),
        other => Err(format!(
            "不支持的记忆作用域「{other}」（可选 global / workspace / session）"
        )),
    }
}

/// 清洗记忆内容：去两端空白、限长；空内容拒绝
pub fn clean_content(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("记忆内容不能为空".to_string());
    }
    if text.chars().count() > MEMORY_MAX_CHARS {
        return Err(format!("记忆内容过长（上限 {MEMORY_MAX_CHARS} 字）"));
    }
    Ok(text.to_string())
}

fn row_to_record(
    id: i64,
    scope: String,
    content: String,
    created_at: i64,
    updated_at: i64,
) -> MemoryRecord {
    MemoryRecord {
        id,
        scope,
        content,
        created_at,
        updated_at: if updated_at > 0 {
            updated_at
        } else {
            created_at
        },
    }
}

fn like_escape(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// 新增一条记忆（同作用域 / 同会话下内容完全相同则去重，返回已有记录）
pub fn add_memory_with(
    conn: &Connection,
    scope: &str,
    session_id: Option<&str>,
    content: &str,
    now: i64,
) -> Result<MemoryRecord, String> {
    let scope = parse_scope(scope)?;
    let content = clean_content(content)?;
    let session_id = match scope {
        "session" => Some(
            session_id
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| "会话作用域的记忆需要指定当前会话".to_string())?,
        ),
        _ => None,
    };
    let existing: Option<(i64, i64, i64)> = conn
        .query_row(
            "SELECT id, created_at, updated_at FROM memories
             WHERE scope = ?1 AND COALESCE(session_id, '') = ?2 AND content = ?3 LIMIT 1",
            params![scope, session_id.unwrap_or(""), content],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| format!("查询记忆失败：{e}"))?;
    if let Some((id, created_at, updated_at)) = existing {
        return Ok(row_to_record(
            id,
            scope.to_string(),
            content,
            created_at,
            updated_at,
        ));
    }
    conn.execute(
        "INSERT INTO memories (scope, session_id, content, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![scope, session_id, content, now],
    )
    .map_err(|e| format!("保存记忆失败：{e}"))?;
    let id = conn.last_insert_rowid();
    Ok(row_to_record(id, scope.to_string(), content, now, now))
}

/// 浏览记忆：可按作用域 / 关键词过滤，按最近更新倒序
pub fn list_memories_with(
    conn: &Connection,
    scope: Option<&str>,
    query: Option<&str>,
    limit: usize,
) -> Result<Vec<MemoryRecord>, String> {
    let scope = match scope.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_scope(raw)?),
        None => None,
    };
    let keyword = query.map(str::trim).unwrap_or("");
    let limit = limit.clamp(1, 500);

    let mut sql =
        String::from("SELECT id, scope, content, created_at, updated_at FROM memories WHERE 1 = 1");
    let mut binds: Vec<String> = Vec::new();
    if let Some(scope) = scope {
        sql.push_str(" AND scope = ?");
        binds.push(scope.to_string());
    }
    if !keyword.is_empty() {
        sql.push_str(" AND content LIKE ? ESCAPE '\\'");
        binds.push(format!("%{}%", like_escape(keyword)));
    }
    sql.push_str(
        " ORDER BY CASE WHEN updated_at > 0 THEN updated_at ELSE created_at END DESC, id DESC LIMIT ?",
    );
    binds.push(limit.to_string());

    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("读取记忆失败：{e}"))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(binds.iter()), |row| {
            Ok(row_to_record(
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .map_err(|e| format!("读取记忆失败：{e}"))?;
    Ok(rows.filter_map(Result::ok).collect())
}

/// 编辑一条记忆的内容
pub fn update_memory_with(
    conn: &Connection,
    id: i64,
    content: &str,
    now: i64,
) -> Result<MemoryRecord, String> {
    let content = clean_content(content)?;
    let existing: Option<(String, i64)> = conn
        .query_row(
            "SELECT scope, created_at FROM memories WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("读取记忆失败：{e}"))?;
    let Some((scope, created_at)) = existing else {
        return Err("记忆不存在（可能已被删除）".to_string());
    };
    conn.execute(
        "UPDATE memories SET content = ?1, updated_at = ?2 WHERE id = ?3",
        params![content, now, id],
    )
    .map_err(|e| format!("保存记忆失败：{e}"))?;
    Ok(row_to_record(id, scope, content, created_at, now))
}

/// 删除一条记忆；返回是否真的删掉了
pub fn delete_memory_with(conn: &Connection, id: i64) -> Result<bool, String> {
    let removed = conn
        .execute("DELETE FROM memories WHERE id = ?1", params![id])
        .map_err(|e| format!("删除记忆失败：{e}"))?;
    Ok(removed > 0)
}

/// 清空记忆（可按作用域）；返回删除条数
pub fn clear_memories_with(conn: &Connection, scope: Option<&str>) -> Result<usize, String> {
    let removed = match scope.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let scope = parse_scope(raw)?;
            conn.execute("DELETE FROM memories WHERE scope = ?1", params![scope])
        }
        None => conn.execute("DELETE FROM memories", []),
    }
    .map_err(|e| format!("清空记忆失败：{e}"))?;
    Ok(removed)
}

/* -------------------------------------------------------------------------- */
/* 检索注入                                                                    */
/* -------------------------------------------------------------------------- */

/// 把查询拆成检索词：英文 / 数字按词（≥2 字符），中文按 2-gram（单字保留单字）
pub fn query_tokens(query: &str) -> Vec<String> {
    let lower = query.to_lowercase();
    let mut tokens: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut word = String::new();
    let mut cjk_run: Vec<char> = Vec::new();

    let flush_word = |word: &mut String, tokens: &mut Vec<String>, seen: &mut HashSet<String>| {
        let trimmed = word.trim().to_string();
        word.clear();
        if trimmed.chars().count() >= 2
            && trimmed.chars().count() <= 24
            && seen.insert(trimmed.clone())
        {
            tokens.push(trimmed);
        }
    };
    let flush_cjk = |run: &mut Vec<char>, tokens: &mut Vec<String>, seen: &mut HashSet<String>| {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            let token: String = run[0].to_string();
            if seen.insert(token.clone()) {
                tokens.push(token);
            }
        } else {
            for pair in run.windows(2) {
                let token: String = pair.iter().collect();
                if seen.insert(token.clone()) {
                    tokens.push(token);
                }
            }
        }
        run.clear();
    };

    for ch in lower.chars() {
        if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
            if !word.is_empty() {
                flush_word(&mut word, &mut tokens, &mut seen);
            }
            cjk_run.push(ch);
        } else if ch.is_alphanumeric() {
            if !cjk_run.is_empty() {
                flush_cjk(&mut cjk_run, &mut tokens, &mut seen);
            }
            word.push(ch);
        } else {
            if !word.is_empty() {
                flush_word(&mut word, &mut tokens, &mut seen);
            }
            if !cjk_run.is_empty() {
                flush_cjk(&mut cjk_run, &mut tokens, &mut seen);
            }
        }
    }
    if !word.is_empty() {
        flush_word(&mut word, &mut tokens, &mut seen);
    }
    if !cjk_run.is_empty() {
        flush_cjk(&mut cjk_run, &mut tokens, &mut seen);
    }
    tokens.truncate(24);
    tokens
}

/// 给一条记忆打分：命中检索词的总词长越高越相关（未命中 0）
fn score_memory(content: &str, tokens: &[String]) -> usize {
    let lower = content.to_lowercase();
    tokens
        .iter()
        .filter(|token| lower.contains(token.as_str()))
        .map(|token| token.chars().count().max(2))
        .sum()
}

/// 检索要注入 system prompt 的记忆：global + workspace + 当前会话的 session 记忆
///
/// 有关键词命中时按得分倒序；没有命中或检索词为空时按最近更新倒序兜底。
pub fn recall_memories_with(
    conn: &Connection,
    query: &str,
    session_id: &str,
    limit: usize,
) -> Result<Vec<MemoryRecord>, String> {
    let limit = limit.clamp(1, 12);
    let mut stmt = conn
        .prepare(
            "SELECT id, scope, content, created_at, updated_at FROM memories
             WHERE scope != 'session' OR session_id = ?1
             ORDER BY CASE WHEN updated_at > 0 THEN updated_at ELSE created_at END DESC, id DESC
             LIMIT 500",
        )
        .map_err(|e| format!("读取记忆失败：{e}"))?;
    let mut candidates: Vec<MemoryRecord> = stmt
        .query_map(params![session_id], |row| {
            Ok(row_to_record(
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .map_err(|e| format!("读取记忆失败：{e}"))?
        .filter_map(Result::ok)
        .collect();

    let tokens = query_tokens(query);
    if tokens.is_empty() {
        candidates.truncate(limit);
        return Ok(candidates);
    }
    let mut scored: Vec<(usize, usize, MemoryRecord)> = candidates
        .drain(..)
        .enumerate()
        .map(|(idx, record)| (score_memory(&record.content, &tokens), idx, record))
        .collect();
    // 有关键词命中时只注入命中的记忆（不掺入无关条目）；全部没命中才按最近更新兜底
    if scored.iter().any(|(score, _, _)| *score > 0) {
        scored.retain(|(score, _, _)| *score > 0);
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out: Vec<MemoryRecord> = scored.into_iter().map(|(_, _, record)| record).collect();
    out.truncate(limit);
    Ok(out)
}

fn scope_label(scope: &str) -> &'static str {
    match scope {
        "workspace" => "工作区",
        "session" => "本会话",
        _ => "全局",
    }
}

/// 把检索到的记忆拼成 system prompt 里的段落；没有记忆返回空串
pub fn build_memory_prompt(memories: &[MemoryRecord]) -> String {
    if memories.is_empty() {
        return String::new();
    }
    let mut lines =
        vec!["## 长期记忆（来自本地记忆库，仅供参考；与当前问题无关时不必强行引用）".to_string()];
    let mut used = 0usize;
    for item in memories {
        let text: String = item
            .content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(RECALL_ITEM_CHARS)
            .collect();
        let line = format!("- [{}] {}", scope_label(&item.scope), text);
        if used + line.chars().count() > RECALL_MAX_CHARS && lines.len() > 1 {
            break;
        }
        used += line.chars().count();
        lines.push(line);
    }
    if lines.len() <= 1 {
        return String::new();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE memories (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                scope TEXT NOT NULL DEFAULT 'global',
                session_id TEXT,
                content TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );",
        )
        .unwrap();
        ensure_memory_schema(&conn).unwrap();
        // 再跑一次应幂等
        ensure_memory_schema(&conn).unwrap();
        conn
    }

    #[test]
    fn crud_roundtrip_with_scope_and_search() {
        let conn = db();
        let a = add_memory_with(&conn, "global", None, "用户喜欢在周五整理待办", 100).unwrap();
        assert_eq!(a.scope, "global");
        assert_eq!(a.updated_at, 100);
        let dup = add_memory_with(&conn, "global", None, "用户喜欢在周五整理待办", 200).unwrap();
        assert_eq!(dup.id, a.id, "相同作用域与内容去重");
        add_memory_with(&conn, "workspace", None, "工作区约定：中文写文档", 150).unwrap();
        assert!(add_memory_with(&conn, "session", None, "x", 160).is_err());
        add_memory_with(&conn, "session", Some("s1"), "s1 的偏好", 170).unwrap();

        let all = list_memories_with(&conn, None, None, 50).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].content, "s1 的偏好", "按最近更新倒序");
        let only_ws = list_memories_with(&conn, Some("workspace"), None, 50).unwrap();
        assert_eq!(only_ws.len(), 1);
        let found = list_memories_with(&conn, None, Some("中文"), 50).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].scope, "workspace");
        assert!(list_memories_with(&conn, Some("bogus"), None, 10).is_err());
        assert!(add_memory_with(&conn, "global", None, "   ", 1).is_err());
        let too_long = "x".repeat(MEMORY_MAX_CHARS + 1);
        assert!(add_memory_with(&conn, "global", None, &too_long, 1).is_err());
        assert!(list_memories_with(&conn, None, Some("%_"), 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn update_and_delete_and_clear() {
        let conn = db();
        let a = add_memory_with(&conn, "global", None, "旧内容", 100).unwrap();
        let b = add_memory_with(&conn, "workspace", None, "工作区内容", 100).unwrap();
        let updated = update_memory_with(&conn, a.id, "新内容", 300).unwrap();
        assert_eq!(updated.content, "新内容");
        assert_eq!(updated.updated_at, 300);
        assert!(update_memory_with(&conn, 9999, "x", 300).is_err());
        assert!(update_memory_with(&conn, a.id, " ", 300).is_err());
        assert!(delete_memory_with(&conn, b.id).unwrap());
        assert!(!delete_memory_with(&conn, b.id).unwrap());
        add_memory_with(&conn, "workspace", None, "再来一条", 400).unwrap();
        assert_eq!(clear_memories_with(&conn, Some("workspace")).unwrap(), 1);
        assert_eq!(list_memories_with(&conn, None, None, 50).unwrap().len(), 1);
        assert_eq!(clear_memories_with(&conn, None).unwrap(), 1);
        assert!(list_memories_with(&conn, None, None, 50)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn tokenizer_splits_cjk_bigrams_and_words() {
        let tokens = query_tokens("周五 todo 整理");
        assert!(tokens.contains(&"周五".to_string()));
        assert!(tokens.contains(&"todo".to_string()));
        assert!(query_tokens("a").is_empty(), "单字母英文词太短被忽略");
        assert_eq!(query_tokens("猫"), vec!["猫".to_string()]);
    }

    #[test]
    fn recall_ranks_by_keyword_and_isolates_session_scope() {
        let conn = db();
        add_memory_with(&conn, "global", None, "用户喜欢在周五整理这周的待办", 100).unwrap();
        add_memory_with(&conn, "global", None, "用户养了一只橘猫", 200).unwrap();
        add_memory_with(&conn, "workspace", None, "工作区约定：文档用中文写", 150).unwrap();
        add_memory_with(&conn, "session", Some("s1"), "s1 里说过喜欢猫", 300).unwrap();
        add_memory_with(&conn, "session", Some("s2"), "s2 的隐私内容", 300).unwrap();

        let hits = recall_memories_with(&conn, "帮我整理待办", "s1", 8).unwrap();
        assert!(!hits.is_empty());
        assert_eq!(hits[0].content, "用户喜欢在周五整理这周的待办");
        assert!(
            hits.iter().all(|m| m.content != "s2 的隐私内容"),
            "别的会话的 session 记忆不可见"
        );

        let cat = recall_memories_with(&conn, "猫", "s1", 8).unwrap();
        assert!(cat.iter().any(|m| m.content == "用户养了一只橘猫"));
        assert!(cat.iter().any(|m| m.content == "s1 里说过喜欢猫"));
        assert_eq!(cat.len(), 2, "有命中时只返回命中的（不掺入无关记忆）");

        let fallback = recall_memories_with(&conn, "zzzz", "s1", 2).unwrap();
        assert_eq!(fallback.len(), 2, "无命中时按最近更新兜底");
        assert_ne!(fallback[0].content, "s2 的隐私内容");
    }

    #[test]
    fn prompt_contains_scope_labels_and_respects_budget() {
        let conn = db();
        assert_eq!(build_memory_prompt(&[]), "");
        add_memory_with(&conn, "global", None, "全局记忆一条", 100).unwrap();
        add_memory_with(&conn, "workspace", None, "工作区记忆一条", 110).unwrap();
        let rows = list_memories_with(&conn, None, None, 10).unwrap();
        let prompt = build_memory_prompt(&rows);
        assert!(prompt.starts_with("## 长期记忆"));
        assert!(prompt.contains("[全局] 全局记忆一条"));
        assert!(prompt.contains("[工作区] 工作区记忆一条"));

        let many: Vec<MemoryRecord> = (0..30)
            .map(|i| MemoryRecord {
                id: i,
                scope: "global".into(),
                content: "长".repeat(200),
                created_at: 1,
                updated_at: 1,
            })
            .collect();
        let prompt = build_memory_prompt(&many);
        assert!(
            prompt.chars().count() <= RECALL_MAX_CHARS + 80,
            "注入段落要有字数上限"
        );
    }
}
