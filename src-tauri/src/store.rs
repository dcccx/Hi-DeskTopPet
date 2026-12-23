//! SQLite 存储层
//!
//! 设计见 docs/01-ARCHITECTURE.md §7：
//!   - 配置用 JSON 单行存 `kv` 表，避免 schema 频繁变动导致迁移复杂
//!   - 结构化数据用独立表
//!   - API Key 不入库（存 Windows Credential Manager）
//!
//! M0 阶段只建 `kv` 表；其余表在对应阶段落地。

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use rusqlite::Connection;
use tauri::{AppHandle, Runtime};

/// 数据库连接（进程内单例）
///
/// `rusqlite::Connection` 不是 `Sync`（内部用 RefCell），因此必须用 Mutex 包裹。
/// 所有访问都是短事务，锁竞争可忽略。
static DB: OnceLock<Mutex<Connection>> = OnceLock::new();

/// 初始化数据库：建表 + 迁移
pub fn init<R: Runtime>(app: &AppHandle<R>) -> Result<(), Box<dyn std::error::Error>> {
    let dir =
        crate::paths::app_data_dir(app).map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
    std::fs::create_dir_all(&dir)?;

    let path: PathBuf = dir.join("data.db");
    log::info!("打开数据库 {}", path.display());
    let conn = Connection::open(&path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    // WAL + NORMAL：崩溃不会丢已提交数据，只可能丢最后几个事务，桌面应用足够安全，
    // 省掉每次提交的 fsync；其余都是常规读性能设置
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(std::time::Duration::from_secs(3))?;
    conn.pragma_update(None, "cache_size", -8000)?;

    migrate(&conn)?;

    DB.set(Mutex::new(conn)).map_err(|_| "数据库已被初始化")?;
    Ok(())
}

/// 建表（幂等）
pub(crate) fn migrate(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS kv (
            key   TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS extensions (
            id           TEXT PRIMARY KEY,
            name         TEXT NOT NULL,
            type         TEXT NOT NULL,
            dir          TEXT NOT NULL,
            version      TEXT NOT NULL,
            manifest     TEXT NOT NULL,
            enabled      INTEGER NOT NULL DEFAULT 1,
            source       TEXT NOT NULL DEFAULT 'local',
            workshop_id  INTEGER,
            installed_at INTEGER NOT NULL
        );

        -- 已导入的皮肤（素材目录可以是任意位置，这里只记路径与扫描结果）
        CREATE TABLE IF NOT EXISTS skins (
            id             TEXT PRIMARY KEY,
            name           TEXT NOT NULL,
            skin_type      TEXT NOT NULL,
            dir            TEXT NOT NULL,
            entry          TEXT NOT NULL,
            spine_version  TEXT,
            expected_major INTEGER,
            animations     TEXT NOT NULL DEFAULT '[]',
            added_at       INTEGER NOT NULL,
            frames         TEXT,
            actions        TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_skins_added ON skins(added_at DESC);

        CREATE TABLE IF NOT EXISTS audit_log (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            ts         INTEGER NOT NULL,
            source     TEXT NOT NULL,
            capability TEXT NOT NULL,
            decision   TEXT NOT NULL,
            detail     TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_log(ts DESC);

        -- 扩展授权记忆（E1）：中风险权限用户点「始终允许」后写这里；卸载扩展时清理
        CREATE TABLE IF NOT EXISTS extension_grants (
            extension_id TEXT NOT NULL,
            permission   TEXT NOT NULL,
            granted_at   INTEGER NOT NULL,
            PRIMARY KEY (extension_id, permission)
        );

        -- 快捷通道坞的通道项：一行一个图标（见 docs/02-UI-UX.md §4）
        -- 分组用文本名而不是外键表：分组只是「滚轮切一页」的键，没有独立属性，
        -- 单表少一次 join，删除最后一项时也不会留下空分组。
        CREATE TABLE IF NOT EXISTS dock_items (
            id         TEXT PRIMARY KEY,
            label      TEXT NOT NULL,
            kind       TEXT NOT NULL,
            target     TEXT NOT NULL,
            args       TEXT,
            group_name TEXT NOT NULL DEFAULT '默认',
            sort       INTEGER NOT NULL DEFAULT 0,
            icon       TEXT,
            hidden     INTEGER NOT NULL DEFAULT 0,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_dock_sort ON dock_items(group_name, sort);

        -- 桌面小工具实例：一行 = 桌面上一个独立窗口（见 docs/11-WIDGET-PLATFORM.md）
        -- x/y 是**逻辑像素、相对所在显示器工作区左上角**的偏移，不是物理绝对坐标：
        -- 切 DPI 后偏移不变，窗口才不会跑到屏幕外。
        CREATE TABLE IF NOT EXISTS widget_instances (
            id         TEXT PRIMARY KEY,
            kind       TEXT NOT NULL,
            title      TEXT NOT NULL,
            monitor    TEXT,
            x          REAL NOT NULL,
            y          REAL NOT NULL,
            w          REAL NOT NULL,
            h          REAL NOT NULL,
            visible    INTEGER NOT NULL DEFAULT 1,
            z          INTEGER NOT NULL DEFAULT 0,
            config     TEXT NOT NULL DEFAULT '{}',
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_widget_created ON widget_instances(created_at);

        -- AI 聊天会话（A0，docs/05 §12）：一行 = 一个对话；消息在 chat_messages
        -- 只存文本，工具卡片 / 审批记录属于 A2 再扩列；外键级联删除
        CREATE TABLE IF NOT EXISTS chats (
            id         TEXT PRIMARY KEY,
            title      TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_chats_updated ON chats(updated_at DESC);

        CREATE TABLE IF NOT EXISTS chat_messages (
            id         TEXT PRIMARY KEY,
            chat_id    TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
            role       TEXT NOT NULL CHECK(role IN ('user', 'assistant')),
            content    TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_chat_messages_chat ON chat_messages(chat_id, created_at);

        -- Agent 本地记忆（A3，docs/05 §4.5）：scope = global / workspace / session
        -- A5 再加审查界面与自动注入；这里只支撑 memory_search / memory_write 工具
        CREATE TABLE IF NOT EXISTS memories (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            scope      TEXT NOT NULL DEFAULT 'global',
            session_id TEXT,
            content    TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_memories_scope ON memories(scope, created_at DESC);
        "#,
    )?;

    // 数据迁移（E0，2026-12-15）：早期 `.petwidget` 包把记录写成 source='local'，
    // 通用扩展（ext.json）也用同一张表与 source='local'。按 manifest 形状把老记录
    // 归到 source='petwidget'，两套格式此后互不覆盖。
    conn.execute(
        "UPDATE extensions SET source = 'petwidget'
         WHERE type = 'widget' AND source = 'local'
           AND manifest LIKE '%\"schema\"%'
           AND manifest NOT LIKE '%\"schemaVersion\"%'",
        [],
    )?;

    // 增量迁移：已存在的库补列。
    // `CREATE TABLE IF NOT EXISTS` 对老库不会补新列，所以这里单独判断一次。
    add_column_if_missing(
        conn,
        "skins",
        "thumb_path",
        "ALTER TABLE skins ADD COLUMN thumb_path TEXT",
    )?;
    // 序列帧的帧来源（JSON：序列文件清单 或 网格参数）
    add_column_if_missing(
        conn,
        "skins",
        "frames",
        "ALTER TABLE skins ADD COLUMN frames TEXT",
    )?;
    // 可播放的预设动作（JSON 数组，见 skins::ActionSpec）
    add_column_if_missing(
        conn,
        "skins",
        "actions",
        "ALTER TABLE skins ADD COLUMN actions TEXT",
    )?;
    // A5：记忆的更新时间（旧库主表 memories 补列；宠物库由 memory::ensure_memory_schema 补）
    add_column_if_missing(
        conn,
        "memories",
        "updated_at",
        "ALTER TABLE memories ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
    )?;

    // A5：AI 用量统计（按本地日期 + 模型聚合，全局主库）
    crate::usage::ensure_usage_schema(conn)?;

    Ok(())
}

/// 表缺列时补上（幂等）
fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    ddl: &str,
) -> Result<(), rusqlite::Error> {
    let has_column: bool = conn
        .prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(Result::ok)
        .any(|name| name == column);

    if !has_column {
        conn.execute(ddl, [])?;
        log::info!("数据库迁移：{table} 补列 {column}");
    }
    Ok(())
}

/// 获取数据库连接的锁
///
/// 两个坑，都在真机上踩过：
///
/// 1. **窗口比 setup() 早**：tauri.conf.json 里声明的窗口在 `Builder::build` 阶段
///    就创建并开始加载页面，webview 里的 JS 可能在 `setup()`（我们在这里建库）
///    之前就调到命令。此时返回 "Query is not read-only"（InvalidQuery 的 Display
///    文案，极具误导性）。这里短暂等待初始化完成。
/// 2. **锁中毒**：某个命令 panic 过就会让 Mutex 进入 poisoned 状态。数据库连接本身
///    没有内存安全问题，中毒后继续用比永久失效合理。
fn lock_db() -> Result<std::sync::MutexGuard<'static, Connection>, rusqlite::Error> {
    const WAIT_STEP_MS: u64 = 20;
    const WAIT_TRIES: usize = 150; // 最多 3 秒，足够 setup 跑完

    for _ in 0..WAIT_TRIES {
        if let Some(mutex) = DB.get() {
            return Ok(mutex
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()));
        }
        std::thread::sleep(std::time::Duration::from_millis(WAIT_STEP_MS));
    }

    log::error!("数据库在 3 秒内仍未初始化完成，命令被提前调用");
    Err(rusqlite::Error::InvalidQuery)
}

/// 供其它模块直接执行 SQL 的连接句柄
pub fn lock() -> Result<std::sync::MutexGuard<'static, Connection>, String> {
    lock_db().map_err(|e| format!("数据库不可用: {e}"))
}

/// 读取 kv 中的一个值
pub fn kv_get(key: &str) -> Result<Option<String>, rusqlite::Error> {
    let conn = lock_db()?;
    let mut stmt = conn.prepare("SELECT value FROM kv WHERE key = ?1")?;
    let mut rows = stmt.query([key])?;
    if let Some(row) = rows.next()? {
        Ok(Some(row.get(0)?))
    } else {
        Ok(None)
    }
}

/// 写入 kv
pub fn kv_set(key: &str, value: &str) -> Result<(), rusqlite::Error> {
    let conn = lock_db()?;
    conn.execute(
        "INSERT INTO kv (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        rusqlite::params![key, value],
    )?;
    Ok(())
}

/// 删除 kv 中的一个键
#[allow(dead_code)]
pub fn kv_del(key: &str) -> Result<(), rusqlite::Error> {
    let conn = lock_db()?;
    conn.execute("DELETE FROM kv WHERE key = ?1", [key])?;
    Ok(())
}
