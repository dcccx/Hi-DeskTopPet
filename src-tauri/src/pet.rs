//! 宠物数据隔离（A3 后续：每只宠物一个独立文件夹）
//!
//! 目录结构（`<宠物数据根>` = 设置里的 `ai.agent.workingDir`，缺省 `<文档>/DesktopPetWorkspace`）：
//!
//! ```text
//! <宠物数据根>/
//! ├─ skills/                 # 全局技能池（宠物可继承，A4 预留）
//! └─ pets/<petId>/
//!    ├─ pet.json             # 档案：名字、绑定 skinId、创建时间
//!    ├─ persona.yaml         # 该宠物的人格
//!    ├─ skills/              # 单独设置的技能（A4 预留）
//!    ├─ workspace/           # 工作目录（Agent 文件 / 命令工具受限在此）
//!    └─ data.db              # 会话、记忆、上下文压缩记录
//! ```
//!
//! `petId` 目前 = 当前皮肤 id（`config.currentSkin`），缺省 `default`。
//! 切换皮肤 = 切换当前宠物：聊天命令、记忆工具都读写当前宠物的 `data.db` 与 `workspace`。
//! 首次启用时会把旧版全局数据（主库的 chats / chat_messages / memories 与默认工作目录里的文件）
//! 迁移到当前宠物，并在主库写 `pets_legacy_migrated` 标记，只迁一次。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::commands::config::{load_config, AgentConfig, AppConfig};
use crate::persona::{self, PersonaDetail};
use crate::store;

/// 默认宠物数据根目录名（文档目录下）
pub const DEFAULT_ROOT_NAME: &str = "DesktopPetWorkspace";
/// 未选皮肤时的宠物 id
pub const DEFAULT_PET_ID: &str = "default";
/// 旧版全局数据迁移标记（存在主库 kv）
const LEGACY_MIGRATED_KEY: &str = "pets_legacy_migrated";
/// 自定义头像允许的扩展名
const AVATAR_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];
/// 自定义头像文件大小上限（字节）
const AVATAR_MAX_BYTES: u64 = 5 * 1024 * 1024;

/// 本进程内已初始化过的宠物目录（快路径：避免每次调用都重开库、重跑建表 DDL）
static ENSURED_PET_DIRS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
/// 本进程内复用的宠物数据库连接（按 data.db 路径）：每个库只 open + 建表一次
static PET_DB_POOL: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<Connection>>>>> = OnceLock::new();
/// 旧版全局数据迁移是否已确认完成（进程内缓存，避免每次调 with_current_db 都查主库 kv）
static LEGACY_MIGRATED: AtomicBool = AtomicBool::new(false);
/// 连接池上限：防止长期切换大量宠物时句柄无限累积
const PET_DB_POOL_MAX: usize = 8;

/// 宠物数据路径集合
#[derive(Debug, Clone)]
pub struct PetPaths {
    pub pet_id: String,
    pub root: PathBuf,
    pub pet_dir: PathBuf,
    pub workspace: PathBuf,
    pub persona_file: PathBuf,
    pub data_db: PathBuf,
    pub is_default_root: bool,
}

/// 设置页 / 聊天窗展示的宠物信息
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PetInfo {
    pub pet_id: String,
    /// 宠物数据根目录
    pub root: String,
    /// 当前宠物文件夹
    pub pet_dir: String,
    /// 当前宠物的工作目录
    pub workspace: String,
    /// 当前宠物的人格文件
    pub persona_path: String,
    /// 当前宠物的数据库文件
    pub data_path: String,
    /// 自定义聊天头像路径（未设置时为 None，回落到当前皮肤缩略图）
    pub avatar_path: Option<String>,
    /// 宠物数据根是否为默认目录
    pub is_default_root: bool,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn display_path(path: &Path) -> String {
    let raw = path.display().to_string();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

/// 清洗宠物 id：小写字母 / 数字 / `-` / `_`；空值回落 `default`
pub fn sanitize_pet_id(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        DEFAULT_PET_ID.to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

/// 解析宠物数据根目录：显式配置必须是绝对路径；缺省用 `<文档>/DesktopPetWorkspace`
pub fn resolve_root<R: Runtime>(
    app: &AppHandle<R>,
    working_dir: Option<&str>,
) -> Result<(PathBuf, bool), String> {
    // 便携模式：宠物工作区固定在 `<应用目录>/data/petworkspace`，忽略配置里旧的绝对路径，
    // 这样整个应用目录拷走即可迁移，不会又指回原机器的目录。
    if let Some(portable) = crate::paths::portable_pet_workspace() {
        fs::create_dir_all(&portable)
            .map_err(|e| format!("创建宠物数据目录失败（{}）：{e}", display_path(&portable)))?;
        return Ok((portable, true));
    }
    if let Some(dir) = working_dir.map(str::trim).filter(|value| !value.is_empty()) {
        let path = PathBuf::from(dir);
        if !path.is_absolute() {
            return Err(format!("宠物数据目录（工作目录）必须是绝对路径：{dir}"));
        }
        fs::create_dir_all(&path)
            .map_err(|e| format!("创建宠物数据目录失败（{}）：{e}", display_path(&path)))?;
        return Ok((path, false));
    }
    let docs = app
        .path()
        .document_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(|e| format!("取文档目录失败：{e}"))?;
    let path = docs.join(DEFAULT_ROOT_NAME);
    fs::create_dir_all(&path)
        .map_err(|e| format!("创建宠物数据目录失败（{}）：{e}", display_path(&path)))?;
    Ok((path, true))
}

/// 当前宠物 id = 当前皮肤 id（未选皮肤回落 `default`）
pub fn current_pet_id<R: Runtime>(app: &AppHandle<R>) -> String {
    let cfg = load_config().unwrap_or_default();
    current_pet_id_of(app, &cfg)
}

fn current_pet_id_of<R: Runtime>(_app: &AppHandle<R>, cfg: &AppConfig) -> String {
    sanitize_pet_id(cfg.current_skin.as_deref().unwrap_or(""))
}

/// 纯路径计算（不创建目录）
pub fn paths_of(root: &Path, pet_id: &str, is_default_root: bool) -> PetPaths {
    let pet_dir = root.join("pets").join(pet_id);
    PetPaths {
        pet_id: pet_id.to_string(),
        root: root.to_path_buf(),
        workspace: pet_dir.join("workspace"),
        persona_file: pet_dir.join("persona.yaml"),
        data_db: pet_dir.join("data.db"),
        pet_dir,
        is_default_root,
    }
}

/// 初始化宠物数据库表（会话、消息、记忆、上下文压缩）
pub fn ensure_pet_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        r#"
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

        CREATE TABLE IF NOT EXISTS memories (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            scope      TEXT NOT NULL DEFAULT 'global',
            session_id TEXT,
            content    TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_memories_scope ON memories(scope, created_at DESC);

        CREATE TABLE IF NOT EXISTS chat_compactions (
            chat_id    TEXT PRIMARY KEY,
            summary    TEXT NOT NULL,
            covered    INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        "#,
    )
    .map_err(|e| format!("初始化宠物数据库失败：{e}"))?;

    // A5：记忆审查界面的编辑时间（老库补列）与定时任务表
    crate::memory::ensure_memory_schema(conn).map_err(|e| format!("升级记忆表失败：{e}"))?;
    crate::tasks::ensure_task_schema(conn).map_err(|e| format!("初始化任务表失败：{e}"))?;
    // 养成系统：等级 / 每日互动 / 成就表（每只宠物独立）
    crate::growth::ensure_growth_schema(conn).map_err(|e| format!("初始化养成表失败：{e}"))?;
    Ok(())
}

fn open_pet_db(path: &Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("打开宠物数据库失败：{e}"))?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| format!("设置日志模式失败：{e}"))?;
    // WAL + NORMAL：崩溃不丢已提交数据，只省掉每次提交的 fsync
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(|e| format!("设置同步模式失败：{e}"))?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| format!("启用外键失败：{e}"))?;
    conn.busy_timeout(std::time::Duration::from_secs(3))
        .map_err(|e| format!("设置数据库超时失败：{e}"))?;
    Ok(conn)
}

/// 取本进程复用的宠物数据库连接（首次 open + 建表，之后直接复用）
///
/// 以前 `with_current_db` 每次调用都要 open 两次 + 跑两轮建表 DDL（实测单次 ~14ms）：
/// 调度线程每 10s 一次、每次互动 / 右键菜单 / 聊天命令都会触发。连接缓存后只剩查表。
fn pet_db(path: &Path) -> Result<Arc<Mutex<Connection>>, String> {
    let pool = PET_DB_POOL.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let map = pool.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(hit) = map.get(path) {
            return Ok(Arc::clone(hit));
        }
    }
    // 建表 / 打开放在全局池锁之外，避免磁盘 I/O 阻塞其它宠物
    let conn = open_pet_db(path)?;
    ensure_pet_schema(&conn)?;
    let fresh = Arc::new(Mutex::new(conn));
    let mut map = pool.lock().unwrap_or_else(|p| p.into_inner());
    if map.len() >= PET_DB_POOL_MAX && !map.contains_key(path) {
        // 超过上限整体清掉：仍在执行中的调用持有 Arc，连接会等它们结束后自然关闭
        map.clear();
    }
    let entry = map
        .entry(path.to_path_buf())
        .or_insert_with(|| Arc::clone(&fresh));
    Ok(Arc::clone(entry))
}

/// 丢弃缓存里的某个宠物库连接（库文件被外部删除 / 重建时用）
fn forget_pet_db(path: &Path) {
    if let Some(pool) = PET_DB_POOL.get() {
        let mut map = pool.lock().unwrap_or_else(|p| p.into_inner());
        map.remove(path);
    }
}

/// 当前宠物文件夹下的自定义头像（`avatar.<ext>`）
pub fn find_avatar(pet_dir: &Path) -> Option<PathBuf> {
    AVATAR_EXTS
        .iter()
        .map(|ext| pet_dir.join(format!("avatar.{ext}")))
        .find(|path| path.is_file())
}

/// 写回 `pet.json` 的 `personaId`（当前宠物人格来自全局人格库的哪个 id）
///
/// 只记录来源，方便切换皮肤时同步全局 `ai.persona`；宠物自己的 `persona.yaml` 可被
/// 「编辑…」单独修改，那份副本才是该宠物实际使用的人格。
fn set_pet_persona_id(pet_dir: &Path, persona_id: Option<&str>) -> Result<(), String> {
    let mut meta = read_pet_meta(pet_dir).unwrap_or_else(|| serde_json::json!({}));
    let Some(obj) = meta.as_object_mut() else {
        return Ok(());
    };
    match persona_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => {
            obj.insert(
                "personaId".to_string(),
                serde_json::Value::String(id.to_string()),
            );
        }
        None => {
            obj.remove("personaId");
        }
    }
    write_pet_meta(pet_dir, &meta)
}

/// 读取指定宠物文件夹 `persona.yaml` 的个人人格（不存在 / 损坏返回 None）
fn read_pet_persona_file(paths: &PetPaths) -> Option<persona::PersonaDoc> {
    let yaml = fs::read_to_string(&paths.persona_file).ok()?;
    persona::parse_persona(&yaml).ok()
}

/// 当前宠物 `persona.yaml` 的个人人格（不存在 / 损坏返回 None）
pub fn current_pet_persona<R: Runtime>(app: &AppHandle<R>) -> Option<persona::PersonaDoc> {
    let cfg = load_config().ok()?;
    let ai = cfg.ai.clone().unwrap_or_default();
    let agent = ai.agent.clone().normalized();
    let (root, is_default_root) = resolve_root(app, agent.working_dir.as_deref()).ok()?;
    let pet_id = current_pet_id_of(app, &cfg);
    read_pet_persona_file(&paths_of(&root, &pet_id, is_default_root))
}

/// 指定皮肤（宠物）当前对应的人格来源 id（切换皮肤时用来同步全局 `ai.persona`）
///
/// 1. 优先 `pet.json` 里的 `personaId`（仍在人格库中才认）
/// 2. 否则按 `persona.yaml` 内容推断：先精确匹配库里的 YAML，再匹配归一化文档，最后按 `name`
/// 3. 都没有（宠物自定义且与人格库无关）返回 None
pub fn persona_source_for_skin<R: Runtime>(app: &AppHandle<R>, skin_id: &str) -> Option<String> {
    let cfg = load_config().ok()?;
    let ai = cfg.ai.clone().unwrap_or_default();
    let agent = ai.agent.clone().normalized();
    let (root, is_default_root) = resolve_root(app, agent.working_dir.as_deref()).ok()?;
    let pet_id = sanitize_pet_id(skin_id);
    let paths = paths_of(&root, &pet_id, is_default_root);
    if !paths.persona_file.is_file() {
        return None;
    }
    let dir = persona::persona_dir(app).ok()?;
    let candidates = persona::list_in(&dir);

    if let Some(meta) = read_pet_meta(&paths.pet_dir) {
        if let Some(recorded) = meta.get("personaId").and_then(|v| v.as_str()) {
            if candidates.iter().any(|p| p.id == recorded) {
                return Some(recorded.to_string());
            }
        }
    }

    let yaml = fs::read_to_string(&paths.persona_file).ok()?;
    let inferred = infer_persona_id(&dir, &yaml);
    // 推断出来后写回 pet.json，之后切换皮肤不再依赖名称匹配
    if let Some(id) = &inferred {
        let _ = set_pet_persona_id(&paths.pet_dir, Some(id));
    }
    inferred
}

/// 按内容把宠物 `persona.yaml` 对应回人格库条目：精确 YAML → 归一化文档 → 显示名
fn infer_persona_id(library_dir: &Path, pet_yaml: &str) -> Option<String> {
    let doc = persona::parse_persona(pet_yaml).ok()?;
    let candidates = persona::list_in(library_dir);
    let mut by_doc: Option<String> = None;
    let mut by_name: Option<String> = None;
    for summary in &candidates {
        let Ok(detail) = persona::get_in(library_dir, &summary.id) else {
            continue;
        };
        if detail.yaml.trim() == pet_yaml.trim() {
            return Some(summary.id.clone());
        }
        if by_doc.is_none() && detail.persona == doc {
            by_doc = Some(summary.id.clone());
        }
        if by_name.is_none() && detail.persona.name == doc.name {
            by_name = Some(summary.id.clone());
        }
    }
    by_doc.or(by_name)
}

/// 确保当前宠物文件夹存在并写完初始文件（pet.json / persona.yaml / data.db）
pub fn ensure_for_config<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &AppConfig,
) -> Result<PetPaths, String> {
    let ai = cfg.ai.clone().unwrap_or_default();
    let agent = ai.agent.clone().normalized();
    let (root, is_default_root) = resolve_root(app, agent.working_dir.as_deref())?;
    let pet_id = current_pet_id_of(app, cfg);
    let paths = paths_of(&root, &pet_id, is_default_root);

    // 快路径：本进程已完整初始化过这个宠物目录，且关键文件仍在，直接返回。
    // 原来每次都 create_dir_all + 开库 + 整轮 CREATE TABLE（~14ms/次），
    // 而 with_current_db 有 30+ 处调用（含每 10s 的调度 tick）。
    let ensured = ENSURED_PET_DIRS.get_or_init(|| Mutex::new(HashSet::new()));
    {
        let set = ensured.lock().unwrap_or_else(|p2| p2.into_inner());
        if set.contains(&paths.pet_dir)
            && paths.data_db.is_file()
            && paths.workspace.is_dir()
            && paths.pet_dir.join("pet.json").is_file()
        {
            return Ok(paths);
        }
    }

    fs::create_dir_all(&paths.workspace).map_err(|e| {
        format!(
            "创建工作目录失败（{}）：{e}",
            display_path(&paths.workspace)
        )
    })?;
    fs::create_dir_all(paths.pet_dir.join("skills"))
        .map_err(|e| format!("创建宠物技能目录失败：{e}"))?;
    fs::create_dir_all(root.join("skills")).map_err(|e| format!("创建技能池目录失败：{e}"))?;

    // pet.json 档案
    let meta_file = paths.pet_dir.join("pet.json");
    if !meta_file.exists() {
        let name = cfg
            .current_skin
            .as_deref()
            .and_then(|id| crate::library::get(id).ok().flatten())
            .map(|record| record.name)
            .unwrap_or_else(|| "默认宠物".to_string());
        let meta = serde_json::json!({
            "id": pet_id,
            "name": name,
            "skinId": cfg.current_skin,
            "skills": [],
            "disabledSkills": [],
            "aiProfile": null,
            "createdAt": now_ms(),
        });
        if let Ok(text) = serde_json::to_string_pretty(&meta) {
            let _ = fs::write(&meta_file, text);
        }
    }

    // persona.yaml：创建时从全局人格库（ai.persona）复制一份，并在 pet.json 记下来源 id
    if !paths.persona_file.exists() {
        if let Ok(dir) = persona::persona_dir(app) {
            let chosen = persona::get_in(&dir, &ai.persona)
                .map(|detail| (ai.persona.clone(), detail.yaml))
                .or_else(|_| {
                    persona::get_in(&dir, persona::DEFAULT_PERSONA_ID)
                        .map(|detail| (persona::DEFAULT_PERSONA_ID.to_string(), detail.yaml))
                });
            if let Ok((source_id, yaml)) = chosen {
                if !yaml.is_empty() {
                    let _ = fs::write(&paths.persona_file, yaml.as_bytes());
                    let _ = set_pet_persona_id(&paths.pet_dir, Some(&source_id));
                }
            }
        }
    }

    if !paths.data_db.is_file() {
        // 库文件被外部删掉了：丢掉池里指向旧文件的连接，下面重建
        forget_pet_db(&paths.data_db);
    }
    let _ = pet_db(&paths.data_db)?;

    migrate_legacy_once(&paths)?;

    // 首次迁移后 workspace 可能被移入文件；确保仍存在
    let _ = fs::create_dir_all(&paths.workspace);
    ensured
        .lock()
        .unwrap_or_else(|p2| p2.into_inner())
        .insert(paths.pet_dir.clone());
    Ok(paths)
}

/// 旧版全局数据迁移（只做一次）：
///   - 主库 `chats` / `chat_messages` / `memories` → 当前宠物的 `data.db`
///   - 若宠物数据根是旧版默认工作目录（`DesktopPetWorkspace`），把根目录下原有文件移入 `pets/<id>/workspace/`
fn migrate_legacy_once(paths: &PetPaths) -> Result<(), String> {
    if LEGACY_MIGRATED.load(Ordering::Relaxed)
        || store::kv_get(LEGACY_MIGRATED_KEY).ok().flatten().is_some()
    {
        LEGACY_MIGRATED.store(true, Ordering::Relaxed);
        return Ok(());
    }

    // 1) 主库旧数据 → 宠物库（先读出再写，避免长时间持有主库锁）
    let mut chats: Vec<(String, String, i64, i64)> = Vec::new();
    let mut messages: Vec<(String, String, String, String, i64)> = Vec::new();
    let mut memories: Vec<(i64, String, Option<String>, String, i64)> = Vec::new();
    {
        let main = store::lock()?;
        if let Ok(mut stmt) = main.prepare("SELECT id, title, created_at, updated_at FROM chats") {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            }) {
                chats = rows.filter_map(Result::ok).collect();
            }
        }
        if let Ok(mut stmt) =
            main.prepare("SELECT id, chat_id, role, content, created_at FROM chat_messages")
        {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            }) {
                messages = rows.filter_map(Result::ok).collect();
            }
        }
        if let Ok(mut stmt) =
            main.prepare("SELECT id, scope, session_id, content, created_at FROM memories")
        {
            if let Ok(rows) = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            }) {
                memories = rows.filter_map(Result::ok).collect();
            }
        };
    }

    if !chats.is_empty() || !messages.is_empty() || !memories.is_empty() {
        let db = pet_db(&paths.data_db)?;
        let conn = db.lock().unwrap_or_else(|p| p.into_inner());
        for (id, title, created_at, updated_at) in &chats {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO chats (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, title, created_at, updated_at],
            );
        }
        for (id, chat_id, role, content, created_at) in &messages {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO chat_messages (id, chat_id, role, content, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, chat_id, role, content, created_at],
            );
        }
        for (id, scope, session_id, content, created_at) in &memories {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO memories (id, scope, session_id, content, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![id, scope, session_id, content, created_at],
            );
        }
    }

    // 2) 旧默认工作目录里的文件迁入当前宠物 workspace（只在根目录就是默认 DesktopPetWorkspace 时做）
    let is_default_dir = paths
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.eq_ignore_ascii_case(DEFAULT_ROOT_NAME))
        .unwrap_or(false);
    if is_default_dir {
        if let Ok(entries) = fs::read_dir(&paths.root) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_text = name.to_string_lossy().to_string();
                if name_text.eq_ignore_ascii_case("pets")
                    || name_text.eq_ignore_ascii_case("skills")
                {
                    continue;
                }
                let from = entry.path();
                let to = paths.workspace.join(&name);
                if !to.exists() {
                    let _ = fs::rename(&from, &to);
                }
            }
        }
    }

    let _ = store::kv_set(LEGACY_MIGRATED_KEY, "1");
    LEGACY_MIGRATED.store(true, Ordering::Relaxed);
    Ok(())
}

/// 读取指定宠物目录的 `pet.json`（不存在或不是对象时返回 None）
pub fn read_pet_meta(pet_dir: &Path) -> Option<serde_json::Value> {
    let text = fs::read_to_string(pet_dir.join("pet.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    if value.is_object() {
        Some(value)
    } else {
        None
    }
}

/// 写回指定宠物的 `pet.json`（保留调用方传入的其它字段）
pub fn write_pet_meta(pet_dir: &Path, meta: &serde_json::Value) -> Result<(), String> {
    let text =
        serde_json::to_string_pretty(meta).map_err(|e| format!("序列化宠物档案失败：{e}"))?;
    fs::write(pet_dir.join("pet.json"), text).map_err(|e| format!("写入宠物档案失败：{e}"))
}

/// 按宠物 id 计算路径集合（不主动创建目录，与当前皮肤无关）
pub fn paths_for_pet<R: Runtime>(app: &AppHandle<R>, pet_id: &str) -> Result<PetPaths, String> {
    let cfg = load_config().unwrap_or_default();
    let ai = cfg.ai.clone().unwrap_or_default();
    let agent = ai.agent.clone().normalized();
    let (root, is_default_root) = resolve_root(app, agent.working_dir.as_deref())?;
    let cleaned = sanitize_pet_id(pet_id);
    Ok(paths_of(&root, &cleaned, is_default_root))
}

/// 用当前宠物的 `data.db` 执行操作（聊天命令与记忆工具共用）
///
/// 连接来自进程内缓存（见 [`pet_db`]），不再每次重新 open + 建表。
pub fn with_current_db<R: Runtime, T>(
    app: &AppHandle<R>,
    f: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    let cfg = load_config().unwrap_or_default();
    let paths = ensure_for_config(app, &cfg)?;
    let db = pet_db(&paths.data_db)?;
    // 同一库串行访问：闭包内只做 SQL，不嵌套调 with_current_db，不存在重入死锁
    let conn = db.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&conn)
}

/// Agent 工具的工作目录：当前宠物的 `workspace`（按需创建）
pub fn workspace_for_agent<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &AgentConfig,
) -> Result<PathBuf, String> {
    let (root, _) = resolve_root(app, cfg.working_dir.as_deref())?;
    let pet_id = current_pet_id(app);
    let dir = root.join("pets").join(&pet_id).join("workspace");
    fs::create_dir_all(&dir)
        .map_err(|e| format!("创建工作目录失败（{}）：{e}", display_path(&dir)))?;
    dir.canonicalize()
        .map_err(|e| format!("解析工作目录失败（{}）：{e}", display_path(&dir)))
}

fn info_from_paths(paths: &PetPaths) -> PetInfo {
    PetInfo {
        pet_id: paths.pet_id.clone(),
        root: display_path(&paths.root),
        pet_dir: display_path(&paths.pet_dir),
        workspace: display_path(&paths.workspace),
        persona_path: display_path(&paths.persona_file),
        data_path: display_path(&paths.data_db),
        avatar_path: find_avatar(&paths.pet_dir).map(|path| display_path(&path)),
        is_default_root: paths.is_default_root,
    }
}

/* -------------------------------------------------------------------------- */
/* Tauri 命令                                                                  */
/* -------------------------------------------------------------------------- */

/// 当前宠物信息（文件夹、工作目录、人格 / 数据库 / 头像路径）
#[tauri::command]
pub fn pet_info<R: Runtime>(app: AppHandle<R>) -> Result<PetInfo, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    Ok(info_from_paths(&paths))
}

/// 读取当前宠物的人格（`pets/<petId>/persona.yaml`）
#[tauri::command]
pub fn pet_persona_get<R: Runtime>(app: AppHandle<R>) -> Result<PersonaDetail, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    let yaml =
        fs::read_to_string(&paths.persona_file).map_err(|e| format!("读取宠物人格失败：{e}"))?;
    let persona = persona::parse_persona(&yaml)?;
    Ok(PersonaDetail {
        id: paths.pet_id.clone(),
        builtin: false,
        yaml,
        persona,
    })
}

/// 保存当前宠物的人格（只影响这一只宠物）
#[tauri::command]
pub fn pet_persona_save<R: Runtime>(
    app: AppHandle<R>,
    yaml: String,
) -> Result<PersonaDetail, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    let doc = persona::parse_persona(&yaml)?;
    let canonical = persona::to_yaml(&doc)?;
    let tmp = paths.persona_file.with_extension("yaml.tmp");
    fs::write(&tmp, canonical.as_bytes()).map_err(|e| format!("写人格文件失败：{e}"))?;
    if let Err(err) = fs::rename(&tmp, &paths.persona_file) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存人格文件失败：{err}"));
    }
    // 手动编辑的是当前宠物副本：来源 id 保留（仍视为由该人格派生），只广播刷新
    let _ = app.emit("pet:changed", &paths.pet_id);
    Ok(PersonaDetail {
        id: paths.pet_id.clone(),
        builtin: false,
        yaml: canonical,
        persona: doc,
    })
}

/// 把全局人格库里的人格复制到当前宠物（切换人格 / 新建后应用）
#[tauri::command]
pub fn pet_persona_apply<R: Runtime>(
    app: AppHandle<R>,
    id: String,
) -> Result<PersonaDetail, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    let dir = persona::persona_dir(&app)?;
    let detail = persona::get_in(&dir, id.trim())?;
    let tmp = paths.persona_file.with_extension("yaml.tmp");
    fs::write(&tmp, detail.yaml.as_bytes()).map_err(|e| format!("写人格文件失败：{e}"))?;
    if let Err(err) = fs::rename(&tmp, &paths.persona_file) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("保存人格文件失败：{err}"));
    }
    let _ = set_pet_persona_id(&paths.pet_dir, Some(&detail.id));
    let _ = app.emit("pet:changed", &paths.pet_id);
    Ok(PersonaDetail {
        id: paths.pet_id.clone(),
        builtin: detail.builtin,
        yaml: detail.yaml,
        persona: detail.persona,
    })
}

/// 恢复当前宠物人格为全局默认（`ai.persona` 指定的人格）
#[tauri::command]
pub fn pet_persona_reset<R: Runtime>(app: AppHandle<R>) -> Result<PersonaDetail, String> {
    let cfg = load_config()?;
    let id = cfg.ai.clone().unwrap_or_default().persona;
    pet_persona_apply(app, id)
}

/// 读取某只宠物绑定的 AI 连接 id（`pet.json` 的 `aiProfile`；无效值按未绑定）
pub fn read_pet_ai_profile(pet_dir: &Path) -> Option<String> {
    let meta = read_pet_meta(pet_dir)?;
    let raw = meta.get("aiProfile")?.as_str()?.trim();
    if crate::commands::config::valid_profile_id(raw) {
        Some(raw.to_string())
    } else {
        None
    }
}

/// 当前宠物绑定的 AI 连接 id（未绑定返回 None = 跟随全局默认连接）
#[tauri::command]
pub fn pet_ai_profile_get<R: Runtime>(app: AppHandle<R>) -> Result<Option<String>, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    Ok(read_pet_ai_profile(&paths.pet_dir))
}

/// 绑定 / 解除当前宠物的默认 AI 连接（None 或空串 = 跟随全局默认）
#[tauri::command]
pub fn pet_ai_profile_set<R: Runtime>(
    app: AppHandle<R>,
    profile_id: Option<String>,
) -> Result<Option<String>, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    let cleaned = profile_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    if let Some(id) = cleaned {
        if !crate::commands::config::valid_profile_id(id) {
            return Err("连接 id 不合法（小写字母 / 数字 / -，1–24 字符）".to_string());
        }
    }
    let mut meta = read_pet_meta(&paths.pet_dir).unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = meta.as_object_mut() {
        match cleaned {
            Some(id) => {
                obj.insert("aiProfile".to_string(), serde_json::json!(id));
            }
            None => {
                obj.remove("aiProfile");
            }
        }
    }
    write_pet_meta(&paths.pet_dir, &meta)?;
    let _ = app.emit("pet:changed", ());
    Ok(cleaned.map(str::to_string))
}

/// 设置当前宠物的自定义聊天头像（把所选图片复制到宠物文件夹 `avatar.<ext>`）
#[tauri::command]
pub fn pet_avatar_set<R: Runtime>(app: AppHandle<R>, source: String) -> Result<PetInfo, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    let src = PathBuf::from(source.trim());
    if !src.is_file() {
        return Err("选择的头像文件不存在".to_string());
    }
    let ext = src
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_default();
    if !AVATAR_EXTS.contains(&ext.as_str()) {
        return Err("头像只支持 png / jpg / jpeg / webp / gif / bmp".to_string());
    }
    let meta = fs::metadata(&src).map_err(|e| format!("读取头像文件失败：{e}"))?;
    if meta.len() > AVATAR_MAX_BYTES {
        return Err("头像文件过大（上限 5 MB）".to_string());
    }
    let bytes = fs::read(&src).map_err(|e| format!("读取头像文件失败：{e}"))?;
    for old_ext in AVATAR_EXTS {
        let old = paths.pet_dir.join(format!("avatar.{old_ext}"));
        if old.is_file() {
            let _ = fs::remove_file(old);
        }
    }
    let target = paths.pet_dir.join(format!("avatar.{ext}"));
    fs::write(&target, bytes).map_err(|e| format!("保存头像失败：{e}"))?;
    let _ = app.emit("pet:changed", &paths.pet_id);
    Ok(info_from_paths(&paths))
}

/// 清除自定义聊天头像，恢复使用当前皮肤缩略图
#[tauri::command]
pub fn pet_avatar_clear<R: Runtime>(app: AppHandle<R>) -> Result<PetInfo, String> {
    let cfg = load_config()?;
    let paths = ensure_for_config(&app, &cfg)?;
    for ext in AVATAR_EXTS {
        let old = paths.pet_dir.join(format!("avatar.{ext}"));
        if old.is_file() {
            let _ = fs::remove_file(old);
        }
    }
    let _ = app.emit("pet:changed", &paths.pet_id);
    Ok(info_from_paths(&paths))
}

/* -------------------------------------------------------------------------- */
/* 单测                                                                        */
/* -------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pet_id_sanitize_rejects_paths_and_keeps_simple_ids() {
        assert_eq!(sanitize_pet_id("skin-ab60047e"), "skin-ab60047e");
        assert_eq!(sanitize_pet_id("  Skin-AbC  "), "skin-abc");
        assert_eq!(sanitize_pet_id("..\\evil"), "evil");
        assert_eq!(sanitize_pet_id("../../etc"), "etc");
        assert_eq!(sanitize_pet_id("   "), DEFAULT_PET_ID);
        assert_eq!(sanitize_pet_id("///"), DEFAULT_PET_ID);
    }

    #[test]
    fn paths_of_layout_is_per_pet() {
        let root = PathBuf::from(r"D:\Data\DesktopPetWorkspace");
        let a = paths_of(&root, "skin-a", true);
        let b = paths_of(&root, "skin-b", true);
        assert_eq!(a.pet_dir, root.join("pets").join("skin-a"));
        assert_eq!(
            a.workspace,
            root.join("pets").join("skin-a").join("workspace")
        );
        assert_eq!(a.data_db, root.join("pets").join("skin-a").join("data.db"));
        assert_eq!(
            a.persona_file,
            root.join("pets").join("skin-a").join("persona.yaml")
        );
        assert_ne!(a.workspace, b.workspace, "不同宠物目录必须隔离");
        assert_ne!(a.data_db, b.data_db);
    }

    #[test]
    fn pet_schema_creates_chat_memory_and_compaction_tables() {
        let dir = std::env::temp_dir().join(format!("desktoppet-pet-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let conn = Connection::open(dir.join("data.db")).unwrap();
        ensure_pet_schema(&conn).unwrap();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='table'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        for expected in ["chats", "chat_messages", "memories", "chat_compactions"] {
            assert!(tables.contains(&expected.to_string()), "缺表 {expected}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pet_ai_profile_binding_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("desktoppet-ai-profile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut meta = serde_json::json!({ "id": "p1", "name": "测试宠物", "skills": [] });
        write_pet_meta(&dir, &meta).unwrap();
        assert!(read_pet_ai_profile(&dir).is_none(), "未绑定时返回 None");

        meta["aiProfile"] = serde_json::json!("local-ollama");
        write_pet_meta(&dir, &meta).unwrap();
        assert_eq!(read_pet_ai_profile(&dir).as_deref(), Some("local-ollama"));

        meta["aiProfile"] = serde_json::json!("Bad ID");
        write_pet_meta(&dir, &meta).unwrap();
        assert!(
            read_pet_ai_profile(&dir).is_none(),
            "非法绑定值按未绑定处理"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persona_source_fields_and_inference_roundtrip() {
        let base =
            std::env::temp_dir().join(format!("desktoppet-persona-source-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let pet_dir = base.join("pet");
        let lib_dir = base.join("library");
        fs::create_dir_all(&pet_dir).unwrap();
        fs::create_dir_all(&lib_dir).unwrap();
        write_pet_meta(&pet_dir, &serde_json::json!({ "id": "p1" })).unwrap();

        set_pet_persona_id(&pet_dir, Some("大肥鱼")).unwrap();
        assert_eq!(
            read_pet_meta(&pet_dir).unwrap().get("personaId").unwrap(),
            "大肥鱼"
        );
        set_pet_persona_id(&pet_dir, None).unwrap();
        assert!(read_pet_meta(&pet_dir).unwrap().get("personaId").is_none());

        // 人格库：内置 default/whale + 自定义「傲娇学姐」
        let saved = persona::save_in(
            &lib_dir,
            "傲娇学姐",
            "name: 傲娇学姐\ndescription: 自定义\ntraits: [傲娇]\n",
        )
        .unwrap();
        assert_eq!(saved.id, "傲娇学姐");

        // 1) 内容与库一致（任意顺序的规范 YAML 都按归一化文档匹配）
        let whale = persona::get_in(&lib_dir, "whale").unwrap();
        assert_eq!(
            infer_persona_id(&lib_dir, &whale.yaml).as_deref(),
            Some("whale")
        );
        // 2) 宠物副本被单独改过：文档不同，但 name 仍能对上
        let edited = "name: 傲娇学姐\ndescription: 改过的副本\ntraits: [傲娇, 嘴硬心软]\n";
        assert_eq!(
            infer_persona_id(&lib_dir, edited).as_deref(),
            Some("傲娇学姐")
        );
        // 3) 完全无关的自定义人格返回 None
        assert_eq!(infer_persona_id(&lib_dir, "name: 完全无关\n"), None);

        let _ = fs::remove_dir_all(&base);
    }
}
