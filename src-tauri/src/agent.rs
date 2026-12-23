//! Agent 模式工具内核（A3，docs/05 §4）
//!
//! 设计口径：
//!   - 工具执行与权限裁决都在 Rust（可信侧）：前端 `core/ai` 只把模型请求的
//!     `{ name, args }` 原样交给 `agent_call`，裁决、审批窗、执行、审计全部在这里完成；
//!   - 审批复用扩展体系的 `permissions::ask_permission` + 同一个 `approval` 弹窗
//!     （`ApprovalRequest.kind = "agent"`），与扩展共用 PermissionBroker 与审批 UI；
//!   - 权限模式（`ai.agent.permissionMode`）：
//!       * `ask`：除表现类工具（说话 / 表演 / 播放动作 / 看时间）外，每次调用都确认（含只读）；
//!       * `auto-low`：只读自动放行，写 / 命令 / 联网确认；
//!       * `full-auto`：全部自动放行，但**危险操作**（递归删除、格式化、系统目录、
//!         破坏性 git、脚本解释器等）仍强制弹高风险确认，且不支持「本次会话允许」；
//!   - 文件工具可访问当前宠物文件夹（`pets/<petId>/`）内的相对路径：默认根为 `workspace/`，
//!     可用 `../skills/<技能名>/SKILL.md` 直接读写宠物自己的专属技能；拒绝绝对路径与越出宠物文件夹的路径 / 符号链接；
//!   - `run_command` 不经过 shell、工作目录锁定在工作目录内、15 秒超时；
//!   - `http_fetch` 只允许 HTTPS GET、强制 `ai.agent.allowedHosts` 白名单、不跟随重定向；
//!   - `render_page` 用本机 Edge / Chrome 无头浏览器渲染页面后抽取正文（适合异步加载的 SPA），
//!     同样走 HTTPS 与主机白名单 / 黑名单校验、算联网类工具（离线 / 无人值守禁用），
//!     找不到浏览器或渲染失败时回退 `netget` 静态抓取；
//!   - 每次调用写 `audit_log`（`source = 'agent'`）与 `[agent-tool]` 日志，扩展审计列表会过滤掉。

use std::collections::HashSet;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{Map, Value};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt as _;

use crate::commands::config::{self, AgentConfig};
use crate::library;
use crate::netget;
use crate::permissions::{self, ApprovalRequest, APPROVAL_TIMEOUT_SECS};
use crate::petwidget;
use crate::webread;

/* -------------------------------------------------------------------------- */
/* 常量                                                                        */
/* -------------------------------------------------------------------------- */

/// 回给模型的工具文本上限（字符）
const MAX_TOOL_TEXT_CHARS: usize = 12_000;
/// 参数 JSON 序列化后的上限（写入文件内容可能到 512 KB，留出转义余量）
const MAX_ARGS_BYTES: usize = 1024 * 1024;
/// 单个字符串参数上限（字节）
const MAX_ARG_STRING_BYTES: usize = 600 * 1024;
/// 读取文件上限
const MAX_READ_BYTES: u64 = 256 * 1024;
/// 单次读取默认 / 最大行数
const DEFAULT_READ_LIMIT: usize = 200;
const MAX_READ_LIMIT: usize = 400;
/// 写入 / 编辑后的文件上限
const MAX_WRITE_BYTES: usize = 512 * 1024;
/// 编辑时 oldText 上限（字符）
const MAX_OLD_TEXT_CHARS: usize = 20_000;
/// 目录列表最多显示条目
const MAX_LIST_ENTRIES: usize = 200;
/// 搜索：结果上限 / 扫描文件上限 / 单文件上限 / 总读取字节 / 深度
const MAX_SEARCH_RESULTS: usize = 50;
const MAX_SEARCH_FILES: usize = 2_000;
const MAX_SEARCH_FILE_BYTES: u64 = 256 * 1024;
const MAX_SEARCH_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_SEARCH_DEPTH: usize = 8;
/// 搜索跳过的目录名（小写）
const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
];
/// `http_fetch` 响应体硬上限
const MAX_HTTP_BODY: usize = 256 * 1024;
/// 记忆相关限制
const MEMORY_MAX_CHARS: usize = 2_000;
const MEMORY_DEFAULT_RESULTS: usize = 5;
const MEMORY_MAX_RESULTS: usize = 10;
/// 最近文件条目数
const RECENT_FILES_LIMIT: usize = 15;
/// 允许 `set_pet_cue` 的语义 cue（与前端 `L1_PET_CUES` 一致）
const PET_CUES: &[&str] = &[
    "think",
    "success",
    "error",
    "idle",
    "click",
    "doubleClick",
    "drop",
];
/// 「回到待机」保留动作 id
const ACTION_IDLE: &str = "__idle__";

/* -------------------------------------------------------------------------- */
/* 工具表                                                                      */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolTier {
    /// 表现类：说话 / 表演 / 播放动作 / 查看时间，所有模式自动放行
    Present,
    /// 只读：查时间之外的读操作（文件 / 目录 / 系统状态 / 列表 / 记忆搜索）
    Read,
    /// 写入 / 有副作用的本地操作（写文件、编辑、命令、切皮肤、打开条目、写记忆）
    Write,
    /// 联网请求（`http_fetch` / `render_page`）
    External,
}

pub struct ToolSpec {
    pub name: &'static str,
    pub tier: ToolTier,
    pub permission: &'static str,
    pub title: &'static str,
    pub description: &'static str,
}

/// Agent 模式完整内置工具集（docs/05 §4.2）；前端 `core/ai/agentTools.ts` 一一对应。
/// 白名单外的工具名在这里直接拒绝并记审计（前端还会先拦一次）。
pub const TOOLS: &[ToolSpec] = &[
    ToolSpec {
        name: "get_time",
        tier: ToolTier::Present,
        permission: "time:read",
        title: "查看时间",
        description: "读取本机当前本地时间",
    },
    ToolSpec {
        name: "get_system_status",
        tier: ToolTier::Read,
        permission: "system:read",
        title: "查看系统状态",
        description: "读取 CPU / 内存 / 磁盘 / 电池占用",
    },
    ToolSpec {
        name: "say_to_user",
        tier: ToolTier::Present,
        permission: "pet:act",
        title: "让宠物说话",
        description: "让桌宠用气泡对用户说一句话（最多 100 字）",
    },
    ToolSpec {
        name: "set_pet_cue",
        tier: ToolTier::Present,
        permission: "pet:act",
        title: "宠物表演",
        description: "让桌宠做一个语义表情 / 动作",
    },
    ToolSpec {
        name: "list_pet_actions",
        tier: ToolTier::Present,
        permission: "pet:read",
        title: "查看可播动作",
        description: "列出当前皮肤可播放的动作 id",
    },
    ToolSpec {
        name: "play_pet_action",
        tier: ToolTier::Present,
        permission: "pet:act",
        title: "播放宠物动作",
        description: "播放当前皮肤的一个预设动作",
    },
    ToolSpec {
        name: "list_skins",
        tier: ToolTier::Read,
        permission: "pet:read",
        title: "查看皮肤列表",
        description: "列出已导入的皮肤及当前皮肤",
    },
    ToolSpec {
        name: "set_skin",
        tier: ToolTier::Write,
        permission: "pet:act",
        title: "切换皮肤",
        description: "切换桌面宠物当前使用的皮肤",
    },
    ToolSpec {
        name: "list_dock_items",
        tier: ToolTier::Read,
        permission: "app:read",
        title: "查看快捷通道",
        description: "列出快捷通道坞里的条目（id、名称、类型、分组）",
    },
    ToolSpec {
        name: "launch_app",
        tier: ToolTier::Write,
        permission: "app:launch",
        title: "打开快捷通道条目",
        description: "打开快捷通道坞里的条目（应用 / 文件 / 目录 / 网址）",
    },
    ToolSpec {
        name: "list_recent_files",
        tier: ToolTier::Read,
        permission: "fs:read:recent",
        title: "查看最近文件",
        description: "查看系统最近使用过的文件",
    },
    ToolSpec {
        name: "read_file",
        tier: ToolTier::Read,
        permission: "fs:read",
        title: "读取文件",
        description: "读取工作目录内的文件内容",
    },
    ToolSpec {
        name: "write_file",
        tier: ToolTier::Write,
        permission: "fs:write",
        title: "写入文件",
        description: "在工作目录内创建或覆盖文件（会改动磁盘内容）",
    },
    ToolSpec {
        name: "edit_file",
        tier: ToolTier::Write,
        permission: "fs:write",
        title: "编辑文件",
        description: "在工作目录内替换文件中的文本（会改动磁盘内容）",
    },
    ToolSpec {
        name: "list_dir",
        tier: ToolTier::Read,
        permission: "fs:read",
        title: "查看目录",
        description: "列出工作目录内某个目录的内容",
    },
    ToolSpec {
        name: "search_files",
        tier: ToolTier::Read,
        permission: "fs:read",
        title: "搜索文件",
        description: "按文件名或文本内容搜索工作目录",
    },
    ToolSpec {
        name: "run_command",
        tier: ToolTier::Write,
        permission: "shell:exec",
        title: "执行命令",
        description: "在工作目录中运行本机程序（不经过 shell，15 秒超时）",
    },
    ToolSpec {
        name: "http_fetch",
        tier: ToolTier::External,
        permission: "net:fetch",
        title: "访问网络",
        description: "向白名单里的主机发起 HTTPS GET 请求（不跟随重定向）",
    },
    ToolSpec {
        name: "render_page",
        tier: ToolTier::External,
        permission: "net:fetch",
        title: "渲染网页",
        description: "用本机无头浏览器渲染 HTTPS 网页并抽取正文文本（适合异步加载的单页应用）",
    },
    ToolSpec {
        name: "memory_search",
        tier: ToolTier::Read,
        permission: "memory:read",
        title: "搜索记忆",
        description: "按关键词搜索本地记忆库",
    },
    ToolSpec {
        name: "memory_write",
        tier: ToolTier::Write,
        permission: "memory:write",
        title: "写入记忆",
        description: "把一条内容保存到本地记忆库",
    },
    ToolSpec {
        name: "list_extensions",
        tier: ToolTier::Read,
        permission: "extension:read",
        title: "查看扩展列表",
        description: "列出已安装的扩展与启用状态",
    },
    ToolSpec {
        name: "list_widgets",
        tier: ToolTier::Read,
        permission: "widget:read",
        title: "查看小工具",
        description: "列出已向 AI 开放能力的小工具实例与可用动作（能力目录）",
    },
    ToolSpec {
        name: "widget_describe",
        tier: ToolTier::Read,
        permission: "widget:read",
        title: "查看小工具能力",
        description: "查看某个小工具的完整能力契约（动作与参数 JSON Schema）",
    },
    ToolSpec {
        name: "widget_read",
        tier: ToolTier::Read,
        permission: "widget:read",
        title: "读取小工具状态",
        description: "读取小工具实例的当前状态（如待办列表、番茄钟剩余时间；天气读取需要联网）",
    },
    ToolSpec {
        name: "widget_call",
        tier: ToolTier::Write,
        permission: "widget:write",
        title: "操作小工具",
        description: "执行小工具声明的动作（如待办增删、开始番茄钟、切换天气城市）；实际权限按动作声明的 tier 决定",
    },
];

/// 按名字查工具规格；白名单外返回 None
pub fn tool_spec(name: &str) -> Option<&'static ToolSpec> {
    TOOLS.iter().find(|spec| spec.name == name)
}

/// 权限裁决矩阵（纯函数，便于单测）
pub fn needs_approval(tier: ToolTier, mode: &str, dangerous: bool, granted: bool) -> bool {
    if dangerous {
        return true;
    }
    if tier == ToolTier::Present {
        return false;
    }
    if granted {
        return false;
    }
    match tier {
        ToolTier::Present => false,
        ToolTier::Read => mode == "ask",
        ToolTier::Write | ToolTier::External => mode == "ask" || mode == "auto-low",
    }
}

/* -------------------------------------------------------------------------- */
/* 会话授权（「本次会话允许」只存在内存里，进程退出即清）                         */
/* -------------------------------------------------------------------------- */

fn session_grants() -> &'static Mutex<HashSet<String>> {
    static GRANTS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    GRANTS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn grant_key(session_id: &str, tool: &str) -> String {
    format!("{session_id}\u{1f}{tool}")
}

fn has_session_grant(session_id: &str, tool: &str) -> bool {
    session_grants()
        .lock()
        .map(|set| set.contains(&grant_key(session_id, tool)))
        .unwrap_or(false)
}

fn add_session_grant(session_id: &str, tool: &str) {
    if let Ok(mut set) = session_grants().lock() {
        if set.len() >= 512 {
            set.clear();
        }
        set.insert(grant_key(session_id, tool));
    }
}

/* -------------------------------------------------------------------------- */
/* 审批取消                                                                    */
/* -------------------------------------------------------------------------- */

fn active_approval() -> &'static Mutex<Option<String>> {
    static ACTIVE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(None))
}

/// 用户中止本轮对话时调用：把正在等待的 Agent 审批按拒绝收尾，避免阻塞到 60 秒超时
pub fn cancel_pending_approval() {
    let id = active_approval()
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    if let Some(id) = id {
        let _ = permissions::respond_approval(&id, "deny");
    }
}

/* -------------------------------------------------------------------------- */
/* 参数解析与校验                                                              */
/* -------------------------------------------------------------------------- */

fn validate_args(value: &Value) -> Result<(), String> {
    fn walk(v: &Value, depth: usize, budget: &mut usize) -> Result<(), String> {
        if depth > 8 {
            return Err("参数嵌套过深（最多 8 层）".to_string());
        }
        if *budget == 0 {
            return Err("参数项过多".to_string());
        }
        *budget -= 1;
        match v {
            Value::Null | Value::Bool(_) => Ok(()),
            Value::Number(n) => {
                if let Some(f) = n.as_f64() {
                    if !f.is_finite() {
                        return Err("数字必须是有限值".to_string());
                    }
                }
                Ok(())
            }
            Value::String(s) => {
                if s.len() > MAX_ARG_STRING_BYTES {
                    return Err(format!(
                        "单个字符串参数超过 {} KB",
                        MAX_ARG_STRING_BYTES / 1024
                    ));
                }
                Ok(())
            }
            Value::Array(items) => {
                if items.len() > 256 {
                    return Err("数组元素过多（最多 256 个）".to_string());
                }
                for item in items {
                    walk(item, depth + 1, budget)?;
                }
                Ok(())
            }
            Value::Object(map) => {
                if map.len() > 128 {
                    return Err("对象字段过多（最多 128 个）".to_string());
                }
                for (key, item) in map {
                    if key.len() > 64 || key.chars().any(|c| c.is_control()) {
                        return Err("字段名过长或含控制字符".to_string());
                    }
                    walk(item, depth + 1, budget)?;
                }
                Ok(())
            }
        }
    }
    let mut budget = 4096usize;
    walk(value, 0, &mut budget)?;
    let len = serde_json::to_string(value)
        .map_err(|e| format!("参数无法序列化：{e}"))?
        .len();
    if len > MAX_ARGS_BYTES {
        return Err(format!(
            "参数过大（{} KB，上限 {} KB）",
            len / 1024,
            MAX_ARGS_BYTES / 1024
        ));
    }
    Ok(())
}

fn as_obj(args: &Value) -> Result<&Map<String, Value>, String> {
    args.as_object()
        .ok_or_else(|| "工具参数必须是 JSON 对象".to_string())
}

fn str_field<'a>(obj: &'a Map<String, Value>, key: &str, what: &str) -> Result<&'a str, String> {
    match obj.get(key) {
        Some(Value::String(s)) => Ok(s),
        Some(_) => Err(format!("参数 {key}（{what}）必须是字符串")),
        None => Err(format!("缺少必填参数 {key}（{what}）")),
    }
}

fn opt_str_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("参数 {key} 必须是字符串")),
    }
}

fn opt_bool_field(obj: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        Some(_) => Err(format!("参数 {key} 必须是布尔值")),
    }
}

fn opt_u64_field(
    obj: &Map<String, Value>,
    key: &str,
    min: u64,
    max: u64,
    default: u64,
) -> Result<u64, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let Some(n) = v.as_u64() else {
                return Err(format!("参数 {key} 必须是整数"));
            };
            if n < min || n > max {
                return Err(format!("参数 {key} 必须在 {min}–{max} 之间"));
            }
            Ok(n)
        }
    }
}

fn clean_rel(raw: &str, max: usize, what: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(format!("{what}不能为空"));
    }
    if value.len() > max || value.chars().any(|c| c.is_control()) {
        return Err(format!("{what}不合法（过长或含控制字符）"));
    }
    Ok(value.to_string())
}

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let mut out: String = text.chars().take(max).collect();
        out.push('…');
        out
    } else {
        text.to_string()
    }
}

fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    clip_chars(&flat, max)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((y + if m <= 2 { 1 } else { 0 }) as i32, m as u32, d as u32)
}

fn format_utc_ms(ms: i64) -> String {
    let secs = ms / 1000;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{y:04}-{mo:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

/* -------------------------------------------------------------------------- */
/* 工作目录与路径安全                                                          */
/* -------------------------------------------------------------------------- */

fn display_path(path: &Path) -> String {
    let raw = path.display().to_string();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

/// 生效的工作目录：当前宠物的 `workspace`（`<宠物数据根>/pets/<petId>/workspace`，按需创建）
///
/// 宠物数据根 = 用户配置的 `working_dir`（绝对路径）或 `<文档>/DesktopPetWorkspace`。
pub fn effective_workspace(app: &AppHandle, cfg: &AgentConfig) -> Result<PathBuf, String> {
    crate::pet::workspace_for_agent(app, cfg)
}

fn rel_display(base: &Path, path: &Path) -> String {
    if let Ok(rel) = path.strip_prefix(base) {
        let text = rel.to_string_lossy().replace('\\', "/");
        return if text.is_empty() || text == "." {
            ".".to_string()
        } else {
            text
        };
    }
    // 工作目录之外的宠物文件夹内容（如 skills/…、persona.yaml）用 `../` 相对工作目录展示
    if let Some(pet_root) = base.parent() {
        if let Ok(rel) = path.strip_prefix(pet_root) {
            let text = rel.to_string_lossy().replace('\\', "/");
            if !text.is_empty() && text != "." {
                return format!("../{text}");
            }
        }
    }
    let text = path.to_string_lossy().replace('\\', "/");
    if text.is_empty() || text == "." {
        ".".to_string()
    } else {
        text
    }
}

/// 把工具给的相对路径解析到当前宠物文件夹（`pets/<petId>/`）内
///
/// - 默认基准是 Agent 工作目录 `workspace/`（`notes/todo.md` 仍在工作目录里）
/// - 允许用 `..` 回到宠物文件夹根并访问同级目录（如 `../skills/<技能名>/SKILL.md`、`../persona.yaml`）
/// - 拒绝绝对路径、越出宠物文件夹的 `..`、以及指向文件夹外部的符号链接
fn resolve_in_pet(workspace: &Path, raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(workspace.to_path_buf());
    }
    if raw.len() > 512 || raw.contains('\0') {
        return Err("路径不合法（过长或含 NUL）".to_string());
    }
    let rel = Path::new(raw);
    if rel.is_absolute() {
        return Err("只能使用当前宠物文件夹内的相对路径（不支持绝对路径）".to_string());
    }
    for component in rel.components() {
        match component {
            Component::Normal(_) | Component::CurDir | Component::ParentDir => {}
            Component::RootDir | Component::Prefix(_) => {
                return Err("只能使用当前宠物文件夹内的相对路径".to_string());
            }
        }
    }
    let pet_root = workspace
        .parent()
        .ok_or_else(|| "当前工作目录不在宠物文件夹内，无法解析路径".to_string())?;
    let real_root = pet_root
        .canonicalize()
        .map_err(|e| format!("解析宠物文件夹失败：{e}"))?;
    let candidate = workspace.join(rel);
    // 找到最近的已存在祖先（含候选自身），canonicalize 后必须仍在宠物文件夹内：
    // 既能防 `..` 越出宠物文件夹，也能防符号链接指向文件夹之外。
    let mut probe: &Path = &candidate;
    loop {
        if std::fs::symlink_metadata(probe).is_ok() {
            let real = probe
                .canonicalize()
                .map_err(|e| format!("解析路径失败：{e}"))?;
            if !real.starts_with(&real_root) {
                return Err(
                    "路径超出了当前宠物文件夹（不能用 .. 或符号链接访问外部目录）".to_string(),
                );
            }
            break;
        }
        match probe.parent() {
            Some(parent) => probe = parent,
            None => return Err("路径超出了当前宠物文件夹".to_string()),
        }
    }
    Ok(candidate)
}

/* -------------------------------------------------------------------------- */
/* 危险命令识别                                                                */
/* -------------------------------------------------------------------------- */

fn basename_lower(command: &str) -> String {
    let base = command
        .trim()
        .trim_matches('"')
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(command);
    let lower = base.to_ascii_lowercase();
    lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .unwrap_or(&lower)
        .to_string()
}

fn mentions_system_dir(lower_arg: &str) -> bool {
    [
        "\\windows",
        "/windows",
        "system32",
        "\\program files",
        "/program files",
        "%windir%",
        "%systemroot%",
    ]
    .iter()
    .any(|needle| lower_arg.contains(needle))
}

fn short_flag_has(arg: &str, letter: char) -> bool {
    arg.starts_with('-')
        && !arg.starts_with("--")
        && arg.len() > 1
        && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
        && arg[1..].contains(letter)
}

/// 识别危险命令：即使 `full-auto` 也强制弹高风险确认。返回原因说明（安全命令返回 None）
pub fn dangerous_command_reason(command: &str, args: &[String]) -> Option<String> {
    let base = basename_lower(command);
    let lower: Vec<String> = args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let has = |flag: &str| lower.iter().any(|a| a == flag);
    let has_any = |flags: &[&str]| flags.iter().any(|f| has(f));

    if matches!(
        base.as_str(),
        "cmd"
            | "powershell"
            | "pwsh"
            | "bash"
            | "sh"
            | "zsh"
            | "dash"
            | "wsl"
            | "cscript"
            | "wscript"
            | "mshta"
    ) {
        return Some(format!("调用脚本解释器 {base}"));
    }

    if base == "rm" || base == "remove-item" || base == "ri" {
        let recursive = has("--recursive") || lower.iter().any(|a| short_flag_has(a, 'r'));
        if recursive || has("--no-preserve-root") {
            return Some("递归删除文件".to_string());
        }
    }
    if matches!(base.as_str(), "rmdir" | "rd" | "del" | "erase") && has("/s") {
        return Some("递归删除文件".to_string());
    }
    if matches!(base.as_str(), "shred" | "srm" | "wipe") {
        return Some("安全擦除 / 销毁文件".to_string());
    }
    if matches!(
        base.as_str(),
        "format" | "diskpart" | "mkfs" | "fdisk" | "parted" | "wipefs" | "bootrec" | "bcdedit"
    ) {
        return Some("格式化 / 磁盘分区操作".to_string());
    }
    if base == "dd" {
        return Some("dd 直接写磁盘".to_string());
    }
    if base == "robocopy" && has_any(&["/mir", "/purge"]) {
        return Some("robocopy 镜像 / 清理会删除目标端多余文件".to_string());
    }
    if matches!(
        base.as_str(),
        "shutdown" | "restart-computer" | "stop-computer" | "halt" | "poweroff"
    ) {
        return Some("关机 / 重启系统".to_string());
    }
    if matches!(
        base.as_str(),
        "taskkill" | "kill" | "pkill" | "killall" | "stop-process"
    ) {
        return Some("结束进程".to_string());
    }
    if matches!(base.as_str(), "takeown" | "icacls" | "cacls") {
        return Some("修改文件权限 / 所有者".to_string());
    }
    if base == "reg" && has_any(&["delete", "add", "import", "restore", "load", "unload"]) {
        return Some("修改注册表".to_string());
    }
    if base == "sc" && has_any(&["delete", "stop", "config", "create"]) {
        return Some("修改系统服务".to_string());
    }
    if base == "net" && has_any(&["user", "localgroup", "share"]) {
        return Some("修改系统账户 / 共享".to_string());
    }
    if base == "schtasks" && has_any(&["/delete", "/create", "/change", "/run"]) {
        return Some("修改计划任务".to_string());
    }
    if base == "git" {
        // 跳过 -C <path> / -c <k=v> / --git-dir=<...> 等全局选项，找子命令
        let mut i = 0usize;
        let mut sub = None;
        while i < lower.len() {
            let a = &lower[i];
            if a == "-c" || a == "-C" || a == "--git-dir" || a == "--work-tree" {
                i += 2;
                continue;
            }
            if a.starts_with('-') {
                i += 1;
                continue;
            }
            sub = Some((a.as_str(), &lower[i + 1..]));
            break;
        }
        if let Some((sub, rest)) = sub {
            let rest_has = |flag: &str| rest.iter().any(|a| a == flag);
            match sub {
                "reset" if rest_has("--hard") => {
                    return Some("git reset --hard 会丢弃未提交的修改".to_string());
                }
                "clean"
                    if rest_has("--force")
                        || rest
                            .iter()
                            .any(|a| short_flag_has(a, 'f') && !a.contains('n')) =>
                {
                    return Some("git clean 会删除未跟踪文件".to_string());
                }
                "push"
                    if rest.iter().any(|a| {
                        a == "--force"
                            || a == "-f"
                            || a.starts_with("--force-with-lease")
                            || a.starts_with('+')
                    }) =>
                {
                    return Some("git push --force 会覆盖远端历史".to_string());
                }
                "checkout"
                    if rest_has("--") || rest_has("--force") || rest.iter().any(|a| a == "-f") =>
                {
                    return Some("git checkout 会丢弃工作区修改".to_string());
                }
                "restore" => {
                    return Some("git restore 会丢弃工作区修改".to_string());
                }
                "branch" if rest_has("--delete") || rest.iter().any(|a| short_flag_has(a, 'd')) => {
                    return Some("git branch -D 会删除分支".to_string());
                }
                "stash" if rest_has("drop") || rest_has("clear") => {
                    return Some("git stash drop/clear 会丢弃储藏".to_string());
                }
                "filter-branch" | "update-ref" => {
                    return Some(format!("git {sub} 会重写仓库历史"));
                }
                _ => {}
            }
        }
    }
    if lower.iter().any(|a| mentions_system_dir(a)) {
        return Some("命令参数涉及系统目录（Windows / Program Files）".to_string());
    }
    None
}

/* -------------------------------------------------------------------------- */
/* 预检与执行                                                                  */
/* -------------------------------------------------------------------------- */

#[derive(Default)]
struct Prepared {
    summary: String,
    dangerous: Option<String>,
    /// 动态 tier（小工具动作按契约声明覆盖 ToolSpec 的静态档位）
    tier: Option<ToolTier>,
    /// 会话授权作用域（默认工具名；widget_call 细化为 `widget_call:<widget>:<action>`）
    grant_scope: Option<String>,
    workspace: Option<PathBuf>,
    target_path: Option<PathBuf>,
    resolved: Option<String>,
    shell: Option<(String, Vec<String>, PathBuf)>,
    url: Option<petwidget::HttpsUrl>,
    /// `render_page` 等待异步加载的毫秒数
    wait_ms: Option<u64>,
}

fn parse_cue(args: &Value) -> Result<(String, Option<f64>), String> {
    let obj = as_obj(args)?;
    let cue = str_field(obj, "cue", "语义表演类型")?.trim().to_string();
    if !PET_CUES.contains(&cue.as_str()) {
        return Err(format!(
            "不支持的 cue：{}；可用：{}",
            if cue.is_empty() { "(空)" } else { &cue },
            PET_CUES.join(" / ")
        ));
    }
    let hold = match obj.get("holdSec") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let Some(n) = v.as_f64() else {
                return Err("holdSec 必须是 1–60 之间的秒数".to_string());
            };
            if !n.is_finite() || !(1.0..=60.0).contains(&n) {
                return Err("holdSec 必须是 1–60 之间的秒数".to_string());
            }
            Some(n.round())
        }
    };
    Ok((cue, hold))
}

fn parse_say_text(args: &Value) -> Result<String, String> {
    let obj = as_obj(args)?;
    let raw = str_field(obj, "text", "要说的话")?;
    let text: String = one_line(raw, 100);
    if text.is_empty() {
        return Err("text 不能为空".to_string());
    }
    Ok(text)
}

fn parse_read_args(args: &Value) -> Result<(String, usize, usize), String> {
    let obj = as_obj(args)?;
    let path = clean_rel(str_field(obj, "path", "文件路径")?, 512, "文件路径")?;
    let offset = opt_u64_field(obj, "offset", 1, 1_000_000, 1)? as usize;
    let limit = opt_u64_field(
        obj,
        "limit",
        1,
        MAX_READ_LIMIT as u64,
        DEFAULT_READ_LIMIT as u64,
    )? as usize;
    Ok((path, offset, limit))
}

fn parse_write_args(args: &Value) -> Result<(String, String, bool), String> {
    let obj = as_obj(args)?;
    let path = clean_rel(str_field(obj, "path", "文件路径")?, 512, "文件路径")?;
    let content = str_field(obj, "content", "文件内容")?;
    if content.len() > MAX_WRITE_BYTES {
        return Err(format!("文件内容超过上限（{} KB）", MAX_WRITE_BYTES / 1024));
    }
    let append = opt_bool_field(obj, "append")?;
    Ok((path, content.to_string(), append))
}

fn parse_edit_args(args: &Value) -> Result<(String, String, String, bool), String> {
    let obj = as_obj(args)?;
    let path = clean_rel(str_field(obj, "path", "文件路径")?, 512, "文件路径")?;
    let old_text = str_field(obj, "oldText", "要替换的文本")?;
    if old_text.is_empty() {
        return Err("oldText 不能为空".to_string());
    }
    if old_text.chars().count() > MAX_OLD_TEXT_CHARS {
        return Err(format!("oldText 过长（上限 {MAX_OLD_TEXT_CHARS} 字符）"));
    }
    let new_text = str_field(obj, "newText", "替换后的文本")?;
    if new_text.len() > MAX_WRITE_BYTES {
        return Err(format!("newText 超过上限（{} KB）", MAX_WRITE_BYTES / 1024));
    }
    let replace_all = opt_bool_field(obj, "replaceAll")?;
    Ok((
        path,
        old_text.to_string(),
        new_text.to_string(),
        replace_all,
    ))
}

fn parse_scope(raw: &str) -> Result<String, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "global" | "" => Ok("global".to_string()),
        "workspace" => Ok("workspace".to_string()),
        "session" => Ok("session".to_string()),
        other => Err(format!(
            "不支持的记忆作用域「{other}」（可用：global / workspace / session）"
        )),
    }
}

fn parse_memory_write(args: &Value) -> Result<(String, String), String> {
    let obj = as_obj(args)?;
    let content = str_field(obj, "content", "记忆内容")?;
    let content = content.trim();
    if content.is_empty() {
        return Err("content 不能为空".to_string());
    }
    if content.chars().count() > MEMORY_MAX_CHARS {
        return Err(format!("记忆内容过长（上限 {MEMORY_MAX_CHARS} 字）"));
    }
    let scope = match opt_str_field(obj, "scope")? {
        Some(raw) => parse_scope(raw)?,
        None => "global".to_string(),
    };
    Ok((content.to_string(), scope))
}

fn parse_memory_search(args: &Value) -> Result<(String, Option<String>, usize), String> {
    let obj = as_obj(args)?;
    let query = str_field(obj, "query", "搜索关键词")?.trim();
    if query.is_empty() {
        return Err("query 不能为空".to_string());
    }
    if query.chars().count() > 100 {
        return Err("query 过长（上限 100 字）".to_string());
    }
    let scope = match opt_str_field(obj, "scope")? {
        Some(raw) if !raw.trim().is_empty() => Some(parse_scope(raw)?),
        _ => None,
    };
    let limit = opt_u64_field(
        obj,
        "limit",
        1,
        MEMORY_MAX_RESULTS as u64,
        MEMORY_DEFAULT_RESULTS as u64,
    )? as usize;
    Ok((query.to_string(), scope, limit))
}

fn parse_command_args(args: &Value) -> Result<(String, Vec<String>), String> {
    let obj = as_obj(args)?;
    let command = str_field(obj, "command", "程序名")?.trim().to_string();
    if command.is_empty() {
        return Err("command 不能为空".to_string());
    }
    if command.contains(['/', '\\', ':']) {
        return Err(
            "command 只能填写程序名（例如 git、python、node），不能带路径；不经过 shell 执行"
                .to_string(),
        );
    }
    let cmd_args: Vec<String> = match obj.get("args") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "args 里只能放字符串".to_string())
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("args 必须是字符串数组".to_string()),
    };
    permissions::validate_shell_args(&command, &cmd_args)?;
    Ok((command, cmd_args))
}

/// 联网类工具共用的 URL 校验：HTTPS、端口 443、主机白名单 / 黑名单（`http_fetch` / `render_page`）
fn prepare_fetch_url(
    cfg: &AgentConfig,
    obj: &Map<String, Value>,
) -> Result<petwidget::HttpsUrl, String> {
    let raw = str_field(obj, "url", "请求地址")?.trim();
    let url = petwidget::parse_https(raw)?;
    match permissions::host_permitted(
        &url.host,
        cfg.allow_all_hosts,
        &cfg.allowed_hosts,
        &cfg.blocked_hosts,
    ) {
        Ok(()) => Ok(url),
        Err(permissions::HostDenied::Blocked) => Err(format!(
            "主机 {} 在禁止访问的黑名单里（到「设置 → AI → Agent 模式 → 禁止访问的主机」移除）",
            url.host
        )),
        Err(permissions::HostDenied::NotInAllowlist) => Err(format!(
            "主机 {} 不在网络白名单里（到「设置 → AI → Agent 模式 → 允许访问的主机」添加，或开启全局联网访问）",
            url.host
        )),
    }
}

fn prepare(
    app: &AppHandle,
    cfg: &AgentConfig,
    spec: &ToolSpec,
    args: &Value,
) -> Result<Prepared, String> {
    let obj = as_obj(args)?;
    match spec.name {
        "get_time" => Ok(Prepared {
            summary: "查看本机当前时间".to_string(),
            ..Default::default()
        }),
        "get_system_status" => Ok(Prepared {
            summary: "查看系统状态（CPU / 内存 / 磁盘 / 电池）".to_string(),
            ..Default::default()
        }),
        "say_to_user" => {
            let text = parse_say_text(args)?;
            Ok(Prepared {
                summary: format!("让宠物说「{}」", clip_chars(&text, 40)),
                ..Default::default()
            })
        }
        "set_pet_cue" => {
            let (cue, hold) = parse_cue(args)?;
            Ok(Prepared {
                summary: format!(
                    "宠物表演 {cue}{}",
                    hold.map(|h| format!("（保持 {} 秒）", h as i64))
                        .unwrap_or_default()
                ),
                ..Default::default()
            })
        }
        "list_pet_actions" => Ok(Prepared {
            summary: "查看当前皮肤可播动作".to_string(),
            ..Default::default()
        }),
        "play_pet_action" => {
            let action_id = clean_rel(str_field(obj, "actionId", "动作 id")?, 80, "动作 id")?;
            Ok(Prepared {
                summary: if action_id == ACTION_IDLE {
                    "回到待机".to_string()
                } else {
                    format!("播放动作 {action_id}")
                },
                resolved: Some(action_id),
                ..Default::default()
            })
        }
        "list_skins" => Ok(Prepared {
            summary: "查看已导入的皮肤".to_string(),
            ..Default::default()
        }),
        "set_skin" => {
            let wanted = clean_rel(str_field(obj, "id", "皮肤 id")?, 120, "皮肤 id")?;
            let list = library::list()?;
            let record = list
                .iter()
                .find(|item| item.id == wanted || item.name.eq_ignore_ascii_case(wanted.trim()))
                .ok_or_else(|| {
                    format!("找不到皮肤「{wanted}」；可先调用 list_skins 查看已导入皮肤的 id。")
                })?;
            Ok(Prepared {
                summary: format!("切换皮肤「{}」", clip_chars(&record.name, 40)),
                resolved: Some(record.id.clone()),
                ..Default::default()
            })
        }
        "list_dock_items" => Ok(Prepared {
            summary: "查看快捷通道条目".to_string(),
            ..Default::default()
        }),
        "launch_app" => {
            let id = clean_rel(
                str_field(obj, "id", "快捷通道条目 id")?,
                80,
                "快捷通道条目 id",
            )?;
            let item = crate::dock::get(&id)?;
            let label = if item.label.trim().is_empty() {
                item.target.clone()
            } else {
                item.label.clone()
            };
            Ok(Prepared {
                summary: format!("打开快捷通道条目「{}」", clip_chars(&label, 50)),
                resolved: Some(item.id.clone()),
                ..Default::default()
            })
        }
        "list_recent_files" => Ok(Prepared {
            summary: "查看最近使用的文件".to_string(),
            ..Default::default()
        }),
        "read_file" => {
            let ws = effective_workspace(app, cfg)?;
            let (rel, offset, _limit) = parse_read_args(args)?;
            let path = resolve_in_pet(&ws, &rel)?;
            let meta =
                std::fs::metadata(&path).map_err(|_| format!("文件不存在或无法访问：{rel}"))?;
            if !meta.is_file() {
                return Err(format!("{rel} 不是普通文件"));
            }
            if meta.len() > MAX_READ_BYTES {
                return Err(format!(
                    "文件过大（{} KB，上限 {} KB）；可以在终端里用 run_command 处理",
                    meta.len() / 1024,
                    MAX_READ_BYTES / 1024
                ));
            }
            let summary = if offset > 1 {
                format!("读取文件 {rel}（从第 {offset} 行起）")
            } else {
                format!("读取文件 {rel}")
            };
            Ok(Prepared {
                summary,
                workspace: Some(ws),
                target_path: Some(path),
                ..Default::default()
            })
        }
        "list_dir" => {
            let ws = effective_workspace(app, cfg)?;
            let raw = opt_str_field(obj, "path")?.unwrap_or("");
            let path = resolve_in_pet(&ws, raw)?;
            if !path.is_dir() {
                return Err(format!(
                    "目录不存在：{}",
                    if raw.trim().is_empty() {
                        "."
                    } else {
                        raw.trim()
                    }
                ));
            }
            Ok(Prepared {
                summary: format!("查看目录 {}", rel_display(&ws, &path)),
                workspace: Some(ws),
                target_path: Some(path),
                ..Default::default()
            })
        }
        "search_files" => {
            let ws = effective_workspace(app, cfg)?;
            let query = str_field(obj, "query", "搜索关键词")?.trim();
            if query.is_empty() {
                return Err("query 不能为空".to_string());
            }
            if query.chars().count() > 100 {
                return Err("query 过长（上限 100 字）".to_string());
            }
            let raw = opt_str_field(obj, "path")?.unwrap_or("");
            let root = resolve_in_pet(&ws, raw)?;
            if !root.is_dir() {
                return Err(format!(
                    "搜索目录不存在：{}",
                    if raw.trim().is_empty() {
                        "."
                    } else {
                        raw.trim()
                    }
                ));
            }
            Ok(Prepared {
                summary: format!("在工作目录搜索「{}」", clip_chars(query, 40)),
                workspace: Some(ws),
                target_path: Some(root),
                ..Default::default()
            })
        }
        "write_file" => {
            let ws = effective_workspace(app, cfg)?;
            let (rel, content, append) = parse_write_args(args)?;
            let path = resolve_in_pet(&ws, &rel)?;
            if let Ok(meta) = std::fs::metadata(&path) {
                if meta.is_dir() {
                    return Err(format!("{rel} 是一个目录，不能写入"));
                }
            }
            Ok(Prepared {
                summary: format!(
                    "{} {rel}（{} 字节）",
                    if append {
                        "追加到文件"
                    } else {
                        "写入文件"
                    },
                    content.len()
                ),
                workspace: Some(ws),
                target_path: Some(path),
                ..Default::default()
            })
        }
        "edit_file" => {
            let ws = effective_workspace(app, cfg)?;
            let (rel, old_text, _new_text, _replace_all) = parse_edit_args(args)?;
            let path = resolve_in_pet(&ws, &rel)?;
            let meta = std::fs::metadata(&path).map_err(|_| format!("文件不存在：{rel}"))?;
            if !meta.is_file() {
                return Err(format!("{rel} 不是普通文件"));
            }
            if meta.len() > MAX_WRITE_BYTES as u64 {
                return Err(format!(
                    "文件过大（{} KB，上限 {} KB）",
                    meta.len() / 1024,
                    MAX_WRITE_BYTES / 1024
                ));
            }
            let bytes = std::fs::read(&path).map_err(|e| format!("读取文件失败：{e}"))?;
            let text = String::from_utf8(bytes)
                .map_err(|_| "文件不是 UTF-8 文本，无法编辑".to_string())?;
            if !text.contains(&old_text) {
                return Err(format!("在 {rel} 里找不到 oldText 指定的文本"));
            }
            Ok(Prepared {
                summary: format!("编辑文件 {rel}"),
                workspace: Some(ws),
                target_path: Some(path),
                ..Default::default()
            })
        }
        "run_command" => {
            let ws = effective_workspace(app, cfg)?;
            let (command, cmd_args) = parse_command_args(args)?;
            let cwd = match opt_str_field(obj, "cwd")? {
                Some(raw) if !raw.trim().is_empty() => {
                    let path = resolve_in_pet(&ws, raw)?;
                    if !path.is_dir() {
                        return Err(format!("工作目录（cwd）不存在：{raw}"));
                    }
                    path
                }
                _ => ws.clone(),
            };
            let dangerous = dangerous_command_reason(&command, &cmd_args);
            let argv = if cmd_args.is_empty() {
                command.clone()
            } else {
                format!("{command} {}", cmd_args.join(" "))
            };
            Ok(Prepared {
                summary: clip_chars(&format!("执行命令 {argv}"), 160),
                dangerous,
                shell: Some((command, cmd_args, cwd)),
                ..Default::default()
            })
        }
        "http_fetch" => {
            let url = prepare_fetch_url(cfg, obj)?;
            let summary = clip_chars(&format!("GET https://{}{}", url.host, url.path), 180);
            Ok(Prepared {
                summary,
                url: Some(url),
                ..Default::default()
            })
        }
        "render_page" => {
            let url = prepare_fetch_url(cfg, obj)?;
            let wait_ms = opt_u64_field(
                obj,
                "waitMs",
                0,
                webread::MAX_WAIT_MS,
                webread::DEFAULT_WAIT_MS,
            )?;
            let summary = clip_chars(
                &format!(
                    "渲染 https://{}{}（等待异步加载 {} ms）",
                    url.host, url.path, wait_ms
                ),
                180,
            );
            Ok(Prepared {
                summary,
                url: Some(url),
                wait_ms: Some(wait_ms),
                ..Default::default()
            })
        }
        "memory_search" => {
            if !cfg.memory_enabled {
                return Err("记忆功能已关闭（可在「设置 → AI → Agent 模式」打开）".to_string());
            }
            let (query, _scope, _limit) = parse_memory_search(args)?;
            Ok(Prepared {
                summary: format!("搜索记忆「{}」", clip_chars(&query, 40)),
                ..Default::default()
            })
        }
        "memory_write" => {
            if !cfg.memory_enabled {
                return Err("记忆功能已关闭（可在「设置 → AI → Agent 模式」打开）".to_string());
            }
            let (content, scope) = parse_memory_write(args)?;
            let scope_label = match scope.as_str() {
                "workspace" => "工作区",
                "session" => "当前会话",
                _ => "全局",
            };
            Ok(Prepared {
                summary: format!(
                    "写入记忆（{scope_label}，{} 字）：{}",
                    content.chars().count(),
                    clip_chars(&one_line(&content, 40), 40)
                ),
                ..Default::default()
            })
        }
        "list_extensions" => Ok(Prepared {
            summary: "查看已安装扩展列表".to_string(),
            ..Default::default()
        }),
        "list_widgets" => Ok(Prepared {
            summary: "查看小工具能力目录".to_string(),
            ..Default::default()
        }),
        "widget_describe" => {
            let widget = str_field(obj, "widget", "小工具类型")?
                .trim()
                .to_ascii_lowercase();
            let contract = crate::widget_ai::describe_contract(&widget)?;
            Ok(Prepared {
                summary: format!("查看小工具「{}」的能力说明", contract.title),
                ..Default::default()
            })
        }
        "widget_read" => {
            let widget = str_field(obj, "widget", "小工具类型")?
                .trim()
                .to_ascii_lowercase();
            let instance = opt_str_field(obj, "instanceId")?;
            let meta = crate::widget_ai::describe_read(&widget, instance)?;
            Ok(Prepared {
                summary: meta.summary(),
                tier: Some(if meta.state_external {
                    ToolTier::External
                } else {
                    ToolTier::Read
                }),
                ..Default::default()
            })
        }
        "widget_call" => {
            let widget = str_field(obj, "widget", "小工具类型")?
                .trim()
                .to_ascii_lowercase();
            let action = str_field(obj, "action", "动作名")?
                .trim()
                .to_ascii_lowercase();
            let instance = opt_str_field(obj, "instanceId")?;
            match obj.get("args") {
                None | Some(Value::Null) | Some(Value::Object(_)) => {}
                Some(_) => return Err("args 必须是对象（动作参数）".to_string()),
            }
            let meta = crate::widget_ai::describe_call(&widget, instance, &action)?;
            let tier = match meta.tier.as_str() {
                "read" => ToolTier::Read,
                "external" => ToolTier::External,
                _ => ToolTier::Write,
            };
            let dangerous = if meta.dangerous {
                Some(format!(
                    "小工具「{}」的动作「{}」标记为危险操作",
                    meta.widget_title, meta.action
                ))
            } else {
                None
            };
            Ok(Prepared {
                summary: meta.summary(),
                dangerous,
                tier: Some(tier),
                grant_scope: Some(format!("widget_call:{}:{}", meta.widget, meta.action)),
                ..Default::default()
            })
        }
        other => Err(format!("未知工具：{other}")),
    }
}

/* -------------------------------------------------------------------------- */
/* 文件工具实现（纯函数，可直接单测）                                            */
/* -------------------------------------------------------------------------- */

fn fs_read_file(ws: &Path, path: &Path, offset: usize, limit: usize) -> Result<String, String> {
    let rel = rel_display(ws, path);
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败：{e}"))?;
    if bytes.len() as u64 > MAX_READ_BYTES {
        return Err(format!("文件过大（上限 {} KB）", MAX_READ_BYTES / 1024));
    }
    if bytes.contains(&0) {
        return Err(format!("{rel} 看起来是二进制文件，无法按文本读取"));
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total == 0 {
        return Ok(format!("{rel} 是空文件（0 行）。"));
    }
    if offset > total {
        return Err(format!("起始行 {offset} 超出范围：{rel} 共 {total} 行"));
    }
    let start = offset - 1;
    let end = (start + limit).min(total);
    let mut out = String::new();
    for (idx, line) in lines[start..end].iter().enumerate() {
        let line = clip_chars(line, 2000);
        out.push_str(&format!("{:>4}| {}\n", start + idx + 1, line));
    }
    if end < total {
        out.push_str(&format!(
            "…（仅显示第 {}-{} 行，共 {total} 行；可用 offset 继续读取）",
            offset, end
        ));
    } else {
        out.push_str(&format!("（第 {}-{} 行，共 {total} 行）", offset, end));
    }
    Ok(out)
}

fn fs_list_dir(ws: &Path, dir: &Path) -> Result<String, String> {
    let rel = rel_display(ws, dir);
    let read = std::fs::read_dir(dir).map_err(|e| format!("读取目录失败：{e}"))?;
    let mut entries: Vec<(bool, String, u64)> = Vec::new();
    for entry in read.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = file_type.is_dir();
        let size = if file_type.is_file() {
            entry.metadata().map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        entries.push((is_dir, name, size));
    }
    let total = entries.len();
    entries.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    if total == 0 {
        return Ok(format!("目录 {rel} 是空的。"));
    }
    let shown = entries.len().min(MAX_LIST_ENTRIES);
    let mut out = format!("目录 {rel}（共 {total} 项）:\n");
    for (is_dir, name, size) in entries.iter().take(shown) {
        if *is_dir {
            out.push_str(&format!("[目录] {name}/\n"));
        } else {
            out.push_str(&format!("[文件] {name}（{size} 字节）\n"));
        }
    }
    if total > shown {
        out.push_str(&format!("…另有 {} 项未列出", total - shown));
    }
    Ok(out.trim_end().to_string())
}

fn fs_search_files(ws: &Path, root: &Path, query: &str) -> Result<String, String> {
    let q_lower = query.to_lowercase();
    let mut results: Vec<String> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut files_scanned = 0usize;
    let mut bytes_scanned = 0usize;
    let mut truncated = false;

    'outer: while let Some((dir, depth)) = stack.pop() {
        if files_scanned >= MAX_SEARCH_FILES {
            truncated = true;
            break;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            if results.len() >= MAX_SEARCH_RESULTS {
                truncated = true;
                break 'outer;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if file_type.is_dir() {
                if depth >= MAX_SEARCH_DEPTH {
                    continue;
                }
                let lower_name = name.to_ascii_lowercase();
                if IGNORED_DIRS.contains(&lower_name.as_str()) {
                    continue;
                }
                stack.push((path, depth + 1));
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            files_scanned += 1;
            if files_scanned > MAX_SEARCH_FILES {
                truncated = true;
                break 'outer;
            }
            let rel = rel_display(ws, &path);
            if name.to_lowercase().contains(&q_lower) {
                results.push(format!("[文件名] {rel}"));
                if results.len() >= MAX_SEARCH_RESULTS {
                    truncated = true;
                    break 'outer;
                }
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.len() == 0 || meta.len() > MAX_SEARCH_FILE_BYTES {
                continue;
            }
            if bytes_scanned + meta.len() as usize > MAX_SEARCH_TOTAL_BYTES {
                truncated = true;
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            bytes_scanned += bytes.len();
            if bytes.iter().take(4096).any(|b| *b == 0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            for (idx, line) in text.lines().enumerate() {
                if line.to_lowercase().contains(&q_lower) {
                    let snippet: String = line.trim().chars().take(120).collect();
                    results.push(format!("{rel}:{}: {snippet}", idx + 1));
                    if results.len() >= MAX_SEARCH_RESULTS {
                        truncated = true;
                        break 'outer;
                    }
                }
            }
        }
    }

    if results.is_empty() {
        return Ok(format!(
            "没有找到包含「{query}」的文件名或文本内容（已检查 {files_scanned} 个文件）。"
        ));
    }
    let mut out = format!(
        "找到 {} 处匹配「{query}」{}:\n{}",
        results.len(),
        if truncated {
            "（已截断，仅显示前 50 条）"
        } else {
            ""
        },
        results.join("\n")
    );
    if out.chars().count() > MAX_TOOL_TEXT_CHARS {
        out = clip_chars(&out, MAX_TOOL_TEXT_CHARS);
    }
    Ok(out)
}

fn fs_write_file(ws: &Path, path: &Path, content: &str, append: bool) -> Result<String, String> {
    let rel = rel_display(ws, path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    if append {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| format!("打开文件失败：{e}"))?;
        file.write_all(content.as_bytes())
            .map_err(|e| format!("写入文件失败：{e}"))?;
        Ok(format!("已追加到 {rel}（{} 字节）", content.len()))
    } else {
        std::fs::write(path, content.as_bytes()).map_err(|e| format!("写入文件失败：{e}"))?;
        Ok(format!("已写入 {rel}（{} 字节）", content.len()))
    }
}

fn fs_edit_file(
    ws: &Path,
    path: &Path,
    old_text: &str,
    new_text: &str,
    replace_all: bool,
) -> Result<String, String> {
    let rel = rel_display(ws, path);
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件失败：{e}"))?;
    if bytes.len() as u64 > MAX_WRITE_BYTES as u64 {
        return Err(format!("文件过大（上限 {} KB）", MAX_WRITE_BYTES / 1024));
    }
    let text = String::from_utf8(bytes).map_err(|_| "文件不是 UTF-8 文本，无法编辑".to_string())?;
    let count = text.matches(old_text).count();
    if count == 0 {
        return Err(format!("在 {rel} 里找不到要替换的文本"));
    }
    if count > 1 && !replace_all {
        return Err(format!(
            "要替换的文本在 {rel} 里出现了 {count} 次；请提供更多上下文，或设置 replaceAll: true"
        ));
    }
    let next = if replace_all {
        text.replace(old_text, new_text)
    } else {
        text.replacen(old_text, new_text, 1)
    };
    if next.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "编辑后的文件超过上限（{} KB）",
            MAX_WRITE_BYTES / 1024
        ));
    }
    std::fs::write(path, next.as_bytes()).map_err(|e| format!("写入文件失败：{e}"))?;
    let replaced = if replace_all { count } else { 1 };
    Ok(format!("已编辑 {rel}：替换 {replaced} 处"))
}

/* -------------------------------------------------------------------------- */
/* 记忆（SQLite memories 表）                                                  */
/* -------------------------------------------------------------------------- */

fn like_escape(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn memory_write_in(
    conn: &Connection,
    session_id: &str,
    scope: &str,
    content: &str,
) -> Result<(i64, bool), String> {
    let sid = if scope == "session" { session_id } else { "" };
    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM memories WHERE scope = ?1 AND COALESCE(session_id, '') = ?2 AND content = ?3 LIMIT 1",
            params![scope, sid, content],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("查询记忆失败：{e}"))?;
    if let Some(id) = existing {
        return Ok((id, false));
    }
    let stored_session = if scope == "session" {
        Some(session_id)
    } else {
        None
    };
    conn.execute(
        "INSERT INTO memories (scope, session_id, content, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![scope, stored_session, content, now_ms()],
    )
    .map_err(|e| format!("写入记忆失败：{e}"))?;
    Ok((conn.last_insert_rowid(), true))
}

fn memory_search_in(
    conn: &Connection,
    session_id: &str,
    query: &str,
    scope: Option<&str>,
    limit: usize,
) -> Result<Vec<(i64, String, String)>, String> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .take(5)
        .map(|token| format!("%{}%", like_escape(&token.to_lowercase())))
        .collect();
    let mut sql = String::from(
        "SELECT id, scope, content FROM memories WHERE (scope != 'session' OR session_id = ?)",
    );
    let mut values: Vec<rusqlite::types::Value> = vec![session_id.to_string().into()];
    if let Some(scope) = scope {
        sql.push_str(" AND scope = ?");
        values.push(scope.to_string().into());
        if scope == "session" {
            sql.push_str(" AND session_id = ?");
            values.push(session_id.to_string().into());
        }
    }
    for token in &tokens {
        sql.push_str(" AND LOWER(content) LIKE ? ESCAPE '\\'");
        values.push(token.clone().into());
    }
    sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ?");
    values.push((limit as i64).into());
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("查询记忆失败：{e}"))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values.iter()), |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| format!("查询记忆失败：{e}"))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| format!("读取记忆失败：{e}"))?);
    }
    Ok(out)
}

/* -------------------------------------------------------------------------- */
/* 宿主能力文本输出                                                            */
/* -------------------------------------------------------------------------- */

#[cfg(target_os = "windows")]
fn local_time_text() -> String {
    // SAFETY: GetLocalTime 无参数、无失败路径，只填一个 SYSTEMTIME 结构体
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let weekdays = [
        "星期日",
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
    ];
    let weekday = weekdays.get(st.wDayOfWeek as usize).copied().unwrap_or("");
    format!(
        "本机本地时间：{:04}-{:02}-{:02} {:02}:{:02}:{:02} {weekday}（本地时区）",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

#[cfg(not(target_os = "windows"))]
fn local_time_text() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let weekday = [
        "星期四",
        "星期五",
        "星期六",
        "星期日",
        "星期一",
        "星期二",
        "星期三",
    ][(days.rem_euclid(7)) as usize];
    format!(
        "本机时间（UTC，非 Windows 回退）：{y:04}-{mo:02}-{d:02} {:02}:{:02}:{:02} {weekday}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn to_gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
}

fn percent(used: u64, total: u64) -> String {
    if total > 0 {
        format!("{}%", ((used as f64 / total as f64) * 100.0).round() as u64)
    } else {
        "未知".to_string()
    }
}

fn format_sys_stats(app: &AppHandle) -> String {
    let root = crate::paths::app_data_dir(app)
        .ok()
        .and_then(|dir| {
            dir.components().next().map(|prefix| {
                let mut path = PathBuf::from(prefix.as_os_str());
                path.push("\\");
                path
            })
        })
        .unwrap_or_else(|| PathBuf::from("C:\\"));
    let s = crate::sysinfo::sample(&root);
    let mut lines = Vec::new();
    lines.push(format!(
        "CPU 占用：{}，功耗：{}",
        match s.cpu {
            Some(v) => format!("{}%", v.round() as i64),
            None => "暂时未知（首次采样）".to_string(),
        },
        match s.cpu_power {
            Some(w) => format!("{w:.1} W"),
            None => "不可用（未接入硬件传感器）".to_string(),
        }
    ));
    lines.push(format!(
        "内存：已用 {} GB / 共 {} GB（{}）",
        to_gb(s.memory_used),
        to_gb(s.memory_total),
        percent(s.memory_used, s.memory_total)
    ));
    lines.push(format!(
        "GPU：占用 {}，功耗 {}",
        match s.gpu {
            Some(v) => format!("{}%", v.round() as i64),
            None => "未检测到或暂时未知".to_string(),
        },
        match s.gpu_power {
            Some(w) => format!("{w:.1} W"),
            None => "不可用（仅支持 NVIDIA NVML）".to_string(),
        }
    ));
    if s.disks.is_empty() {
        lines.push(format!(
            "磁盘（应用所在盘）：已用 {} GB / 共 {} GB（{}）",
            to_gb(s.disk_used),
            to_gb(s.disk_total),
            percent(s.disk_used, s.disk_total)
        ));
    } else {
        let kind_label = |kind: &str| match kind {
            "fixed" => "固定盘",
            "removable" => "可移动盘",
            "network" => "网络盘",
            "cdrom" => "光驱",
            "ram" => "内存盘",
            _ => "磁盘",
        };
        lines.push(format!("磁盘（共 {} 个）：", s.disks.len()));
        for d in &s.disks {
            let label = if d.label.trim().is_empty() {
                String::new()
            } else {
                format!(" {}", d.label.trim())
            };
            let head = format!("- {}（{}{}）", d.name, kind_label(&d.kind), label);
            lines.push(format!(
                "{head}：已用 {} GB / 共 {} GB，剩余 {} GB（{}）",
                to_gb(d.used),
                to_gb(d.total),
                to_gb(d.free),
                percent(d.used, d.total)
            ));
        }
    }
    match s.battery_percent {
        Some(pct) => {
            let charging = if s.on_ac { "，已接电源" } else { "" };
            let remain = if let Some(secs) = s.battery_seconds {
                if secs > 0 && !s.on_ac {
                    format!("，预计剩余 {} 小时 {} 分", secs / 3600, (secs % 3600) / 60)
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            lines.push(format!("电池：{pct}%{charging}{remain}"));
        }
        None => lines.push("电池：未检测到电池（台式机或读不到）".to_string()),
    }
    lines.join("\n")
}

fn current_skin_record() -> Result<library::SkinRecord, String> {
    let cfg = config::get_config().unwrap_or_default();
    let Some(skin_id) = cfg.current_skin else {
        return Err("当前没有加载皮肤".to_string());
    };
    library::get(&skin_id)?.ok_or_else(|| format!("当前皮肤（{skin_id}）不在皮肤库里"))
}

fn list_pet_actions_text() -> Result<String, String> {
    let record = current_skin_record()?;
    let actions = &record.actions;
    if actions.is_empty() {
        return Ok(format!("当前皮肤（{}）没有可播放的预设动作。", record.id));
    }
    let max = 40;
    let rows: Vec<String> = actions
        .iter()
        .take(max)
        .map(|action| format!("- {}：{}", action.id, action.label))
        .collect();
    let more = if actions.len() > max {
        format!("\n…另有 {} 个未列出", actions.len() - max)
    } else {
        String::new()
    };
    Ok(format!(
        "当前皮肤 {} 的可播放动作（共 {} 个）：\n{}{}\n另有保留值 {ACTION_IDLE} 表示回到待机。",
        record.id,
        actions.len(),
        rows.join("\n"),
        more
    ))
}

fn play_pet_action(app: &AppHandle, action_id: &str) -> Result<String, String> {
    if action_id == ACTION_IDLE {
        crate::commands::menu::emit_action(app, ACTION_IDLE);
        return Ok("已回到待机。".to_string());
    }
    let record = current_skin_record()?;
    let found = record.actions.iter().find(|action| {
        action.id == action_id
            || action.label.eq_ignore_ascii_case(action_id)
            || action
                .name
                .as_deref()
                .map(|name| name.eq_ignore_ascii_case(action_id))
                .unwrap_or(false)
    });
    let Some(action) = found else {
        return Err(format!(
            "动作「{action_id}」不在当前皮肤的动作列表里；请先调用 list_pet_actions 查看可用的 id。"
        ));
    };
    crate::commands::menu::emit_action(app, &action.id);
    Ok(format!("已播放动作：{}", action.id))
}

fn list_skins_text() -> Result<String, String> {
    let cfg = config::get_config().unwrap_or_default();
    let current = cfg.current_skin.unwrap_or_default();
    let list = library::list()?;
    if list.is_empty() {
        return Ok("还没有导入任何皮肤。".to_string());
    }
    let rows: Vec<String> = list
        .iter()
        .map(|skin| {
            let mark = if skin.id == current {
                " ← 当前"
            } else {
                ""
            };
            format!(
                "- {}：{}（{}）{}",
                skin.id,
                skin.name,
                skin.skin_type.as_str(),
                mark
            )
        })
        .collect();
    Ok(format!(
        "已导入的皮肤（共 {} 个；切换用 set_skin 传 id）：\n{}",
        list.len(),
        rows.join("\n")
    ))
}

fn kind_label(kind: &str) -> &str {
    match kind {
        "app" => "程序",
        "file" => "文件",
        "folder" | "dir" => "目录",
        "url" => "网址",
        other => {
            if other.is_empty() {
                "未知"
            } else {
                other
            }
        }
    }
}

fn list_dock_items_text() -> Result<String, String> {
    let items = crate::dock::list()?;
    let visible: Vec<_> = items.into_iter().filter(|item| !item.hidden).collect();
    if visible.is_empty() {
        return Ok("快捷通道坞里还没有条目（或都处于隐藏状态）。".to_string());
    }
    let max = 60;
    let rows: Vec<String> = visible
        .iter()
        .take(max)
        .map(|item| {
            let label = if item.label.trim().is_empty() {
                "（未命名）"
            } else {
                item.label.as_str()
            };
            let group = if item.group_name.trim().is_empty() {
                "默认"
            } else {
                item.group_name.as_str()
            };
            format!(
                "- {}：{}（{}，分组：{}）",
                item.id,
                label,
                kind_label(&item.kind),
                group
            )
        })
        .collect();
    let more = if visible.len() > max {
        format!("\n…另有 {} 个未列出", visible.len() - max)
    } else {
        String::new()
    };
    Ok(format!(
        "快捷通道坞条目（共 {} 个；打开时用 launch_app 并传 id）：\n{}{}",
        visible.len(),
        rows.join("\n"),
        more
    ))
}

fn list_recent_files_text() -> String {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return "无法读取最近文件列表（仅在 Windows 上可用）。".to_string();
    };
    let dir = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Recent");
    let Ok(read) = std::fs::read_dir(&dir) else {
        return "读不到系统最近文件目录。".to_string();
    };
    let mut entries: Vec<(i64, String)> = Vec::new();
    for entry in read.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        if lower == "desktop.ini" {
            continue;
        }
        let display = name
            .strip_suffix(".lnk")
            .or_else(|| name.strip_suffix(".LNK"))
            .unwrap_or(&name)
            .to_string();
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        entries.push((modified, display));
    }
    if entries.is_empty() {
        return "最近文件列表是空的。".to_string();
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.0));
    let rows: Vec<String> = entries
        .iter()
        .take(RECENT_FILES_LIMIT)
        .map(|(ts, name)| format!("- {}（{}）", clip_chars(name, 80), format_utc_ms(*ts)))
        .collect();
    format!(
        "最近使用的文件（按时间倒序，共显示 {} 条）：\n{}",
        rows.len(),
        rows.join("\n")
    )
}

fn list_extensions_text() -> Result<String, String> {
    let conn = crate::store::lock()?;
    let mut stmt = conn
        .prepare("SELECT id, name, version, type, enabled FROM extensions ORDER BY installed_at DESC LIMIT 50")
        .map_err(|e| format!("读取扩展列表失败：{e}"))?;
    let rows: Vec<(String, String, String, String, bool)> = stmt
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get::<_, i64>(4)? != 0,
            ))
        })
        .map_err(|e| format!("读取扩展列表失败：{e}"))?
        .filter_map(Result::ok)
        .collect();
    if rows.is_empty() {
        return Ok("还没有安装任何扩展。".to_string());
    }
    let lines: Vec<String> = rows
        .iter()
        .map(|(id, name, version, kind, enabled)| {
            format!(
                "- {id}：{name} v{version}（{kind}，{}）",
                if *enabled { "已启用" } else { "已禁用" }
            )
        })
        .collect();
    Ok(format!(
        "已安装的扩展（共 {} 个）：\n{}",
        rows.len(),
        lines.join("\n")
    ))
}

fn format_shell_result(result: permissions::ShellResult) -> String {
    let mut out = String::new();
    if result.timed_out {
        out.push_str("命令超过 15 秒未结束，已终止。\n");
    }
    match result.code {
        Some(code) => out.push_str(&format!("退出码：{code}\n")),
        None => out.push_str("退出码：（无）\n"),
    }
    let stdout = result.stdout.trim_end();
    let stderr = result.stderr.trim_end();
    if stdout.is_empty() {
        out.push_str("stdout：（空）\n");
    } else {
        out.push_str("stdout:\n");
        out.push_str(&clip_chars(stdout, 8000));
        out.push('\n');
    }
    if !stderr.is_empty() {
        out.push_str("stderr:\n");
        out.push_str(&clip_chars(stderr, 4000));
        out.push('\n');
    }
    out.trim_end().to_string()
}

fn format_http_result(url: &petwidget::HttpsUrl) -> Result<String, String> {
    let response = netget::get(url, MAX_HTTP_BODY)?;
    let body = String::from_utf8_lossy(&response.body);
    let trimmed = body.trim();
    let truncated = trimmed.chars().count() > MAX_TOOL_TEXT_CHARS;
    let shown = clip_chars(trimmed, MAX_TOOL_TEXT_CHARS);
    let mut out = format!("HTTP {}", response.status);
    if truncated {
        out.push_str("（响应较长，已截断）");
    }
    out.push('\n');
    if shown.is_empty() {
        out.push_str("（空响应体）");
    } else {
        out.push_str(&shown);
    }
    Ok(out)
}

fn format_rendered_page(url: &petwidget::HttpsUrl, page: &webread::PageText) -> String {
    let mut out = String::new();
    if let Some(reason) = &page.fallback_reason {
        out.push_str(&format!("[注意] {reason}\n"));
    }
    out.push_str(&format!("网页：https://{}{}\n", url.host, url.path));
    if !page.title.is_empty() {
        out.push_str(&format!("标题：{}\n", page.title));
    }
    let text = page.text.trim();
    if text.is_empty() {
        out.push_str(
            "页面没有提取到可见正文（可能需要登录、被网站拦截，或内容仍未加载；可以调大 waitMs 再试，或改用 http_fetch 查看源码）。",
        );
        return out;
    }
    let truncated = text.chars().count() > MAX_TOOL_TEXT_CHARS;
    out.push_str("正文：");
    if truncated {
        out.push_str("（较长，已截断）");
    }
    out.push('\n');
    out.push_str(&clip_chars(text, MAX_TOOL_TEXT_CHARS));
    out
}

fn execute(
    app: &AppHandle,
    spec: &ToolSpec,
    args: &Value,
    prepared: Prepared,
    session_id: &str,
    offline: bool,
) -> Result<String, String> {
    match spec.name {
        "get_time" => Ok(local_time_text()),
        "get_system_status" => Ok(format_sys_stats(app)),
        "say_to_user" => {
            let text = parse_say_text(args)?;
            let result = crate::commands::bubble::say_bubble(app.clone(), text.clone(), None)?;
            if result.starts_with("ok") {
                Ok(format!("已用气泡对用户显示：「{text}」"))
            } else {
                Ok("气泡当前没有显示（宠物窗口可能已隐藏或不可用），这句话用户没看到；请直接在回复正文里告诉他。".to_string())
            }
        }
        "set_pet_cue" => {
            let (cue, hold) = parse_cue(args)?;
            crate::commands::menu::emit_cue(app, &cue, hold);
            Ok(format!(
                "已触发宠物表演：{cue}{}",
                hold.map(|h| format!("（保持 {} 秒）", h as i64))
                    .unwrap_or_default()
            ))
        }
        "list_pet_actions" => list_pet_actions_text(),
        "play_pet_action" => {
            let action_id = prepared
                .resolved
                .as_deref()
                .ok_or_else(|| "内部错误：动作 id 缺失".to_string())?;
            play_pet_action(app, action_id)
        }
        "list_skins" => list_skins_text(),
        "set_skin" => {
            let id = prepared
                .resolved
                .as_deref()
                .ok_or_else(|| "内部错误：皮肤 id 缺失".to_string())?;
            let record = library::get(id)?.ok_or_else(|| format!("皮肤不存在：{id}"))?;
            crate::commands::skins::skins_activate(app.clone(), record.id.clone())?;
            Ok(format!("已切换皮肤「{}」", record.name))
        }
        "list_dock_items" => list_dock_items_text(),
        "launch_app" => {
            let id = prepared
                .resolved
                .as_deref()
                .ok_or_else(|| "内部错误：条目 id 缺失".to_string())?;
            let item = crate::dock::get(id)?;
            crate::dock::launch(app, id)?;
            let label = if item.label.trim().is_empty() {
                item.target
            } else {
                item.label
            };
            Ok(format!("已打开快捷通道条目「{label}」"))
        }
        "list_recent_files" => Ok(list_recent_files_text()),
        "read_file" => {
            let ws = prepared
                .workspace
                .as_deref()
                .ok_or_else(|| "内部错误：工作目录缺失".to_string())?;
            let path = prepared
                .target_path
                .as_deref()
                .ok_or_else(|| "内部错误：文件路径缺失".to_string())?;
            let (_rel, offset, limit) = parse_read_args(args)?;
            fs_read_file(ws, path, offset, limit)
        }
        "list_dir" => {
            let ws = prepared
                .workspace
                .as_deref()
                .ok_or_else(|| "内部错误：工作目录缺失".to_string())?;
            let path = prepared
                .target_path
                .as_deref()
                .ok_or_else(|| "内部错误：目录路径缺失".to_string())?;
            fs_list_dir(ws, path)
        }
        "search_files" => {
            let ws = prepared
                .workspace
                .as_deref()
                .ok_or_else(|| "内部错误：工作目录缺失".to_string())?;
            let root = prepared
                .target_path
                .as_deref()
                .ok_or_else(|| "内部错误：搜索目录缺失".to_string())?;
            let obj = as_obj(args)?;
            let query = str_field(obj, "query", "搜索关键词")?.trim();
            fs_search_files(ws, root, query)
        }
        "write_file" => {
            let ws = prepared
                .workspace
                .as_deref()
                .ok_or_else(|| "内部错误：工作目录缺失".to_string())?;
            let path = prepared
                .target_path
                .as_deref()
                .ok_or_else(|| "内部错误：文件路径缺失".to_string())?;
            let (_rel, content, append) = parse_write_args(args)?;
            fs_write_file(ws, path, &content, append)
        }
        "edit_file" => {
            let ws = prepared
                .workspace
                .as_deref()
                .ok_or_else(|| "内部错误：工作目录缺失".to_string())?;
            let path = prepared
                .target_path
                .as_deref()
                .ok_or_else(|| "内部错误：文件路径缺失".to_string())?;
            let (_rel, old_text, new_text, replace_all) = parse_edit_args(args)?;
            fs_edit_file(ws, path, &old_text, &new_text, replace_all)
        }
        "run_command" => {
            let (command, cmd_args, cwd) = prepared
                .shell
                .ok_or_else(|| "内部错误：命令参数缺失".to_string())?;
            let result = permissions::run_shell(&command, &cmd_args, &cwd)?;
            Ok(format_shell_result(result))
        }
        "http_fetch" => {
            let url = prepared
                .url
                .ok_or_else(|| "内部错误：URL 缺失".to_string())?;
            format_http_result(&url)
        }
        "render_page" => {
            let url = prepared
                .url
                .ok_or_else(|| "内部错误：URL 缺失".to_string())?;
            let wait_ms = prepared.wait_ms.unwrap_or(webread::DEFAULT_WAIT_MS);
            let page = webread::render(&url, wait_ms)?;
            Ok(format_rendered_page(&url, &page))
        }
        "memory_search" => {
            let (query, scope, limit) = parse_memory_search(args)?;
            crate::pet::with_current_db(app, |conn| {
                let rows = memory_search_in(conn, session_id, &query, scope.as_deref(), limit)?;
                if rows.is_empty() {
                    return Ok(format!("没有找到与「{query}」相关的记忆。"));
                }
                let lines: Vec<String> = rows
                    .iter()
                    .map(|(id, scope, content)| {
                        let label = match scope.as_str() {
                            "workspace" => "工作区",
                            "session" => "当前会话",
                            _ => "全局",
                        };
                        format!("- [#{id} {label}] {}", clip_chars(content, 400))
                    })
                    .collect();
                Ok(format!(
                    "找到 {} 条相关记忆：\n{}",
                    rows.len(),
                    lines.join("\n")
                ))
            })
        }
        "memory_write" => {
            let (content, scope) = parse_memory_write(args)?;
            crate::pet::with_current_db(app, |conn| {
                let (id, created) = memory_write_in(conn, session_id, &scope, &content)?;
                let label = match scope.as_str() {
                    "workspace" => "工作区",
                    "session" => "当前会话",
                    _ => "全局",
                };
                Ok(format!(
                    "{}（#{id}，{label}）：{}",
                    if created {
                        "已记住"
                    } else {
                        "记忆里已有相同内容"
                    },
                    clip_chars(&one_line(&content, 60), 60)
                ))
            })
        }
        "list_extensions" => list_extensions_text(),
        "list_widgets" => {
            let list = crate::widget_ai::list_ai_instances()?;
            serde_json::to_string(&list).map_err(|e| format!("序列化小工具目录失败：{e}"))
        }
        "widget_describe" => {
            let obj = as_obj(args)?;
            let widget = str_field(obj, "widget", "小工具类型")?
                .trim()
                .to_ascii_lowercase();
            let contract = crate::widget_ai::describe_contract(&widget)?;
            serde_json::to_string(&contract).map_err(|e| format!("序列化小工具契约失败：{e}"))
        }
        "widget_read" => {
            let obj = as_obj(args)?;
            let widget = str_field(obj, "widget", "小工具类型")?
                .trim()
                .to_ascii_lowercase();
            let instance = opt_str_field(obj, "instanceId")?;
            crate::widget_ai::read_state(app, &widget, instance, offline)
        }
        "widget_call" => {
            let obj = as_obj(args)?;
            let widget = str_field(obj, "widget", "小工具类型")?
                .trim()
                .to_ascii_lowercase();
            let action = str_field(obj, "action", "动作名")?
                .trim()
                .to_ascii_lowercase();
            let instance = opt_str_field(obj, "instanceId")?;
            let call_args = obj.get("args").cloned().unwrap_or(Value::Null);
            crate::widget_ai::call_action(app, &widget, instance, &action, &call_args, offline)
        }
        other => Err(format!("未知工具：{other}")),
    }
}

/* -------------------------------------------------------------------------- */
/* 主入口                                                                      */
/* -------------------------------------------------------------------------- */

fn clean_session_id(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(64)
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

fn persona_display_name(app: &AppHandle, ai: &config::AiConfig) -> String {
    // 当前宠物的人格以宠物文件夹里的 persona.yaml 为准（可在「编辑…」里单独修改）；
    // 读不到再回落全局人格库的 ai.persona
    crate::pet::current_pet_persona(app)
        .map(|persona| persona.name)
        .or_else(|| {
            crate::persona::persona_get(app.clone(), ai.persona.clone())
                .ok()
                .map(|detail| detail.persona.name)
        })
        .map(|name| one_line(&name, 40))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "桌宠".to_string())
}

fn audit_blocked(tool: &str, detail: impl Into<String>) -> Result<String, String> {
    let detail = detail.into();
    permissions::record_agent_audit(tool, "blocked", &detail);
    Err(detail)
}

/// 定时任务会话（A5）：前端任务运行器用 `task-<任务id>-<runId>` 作为会话 id，
/// Rust 侧按「无人值守」处理——不弹审批窗，只放行只读 / 取时间类工具
fn is_unattended_session(raw: &str) -> bool {
    raw.trim().starts_with("task-")
}

fn handle_tool_call_blocking(
    app: &AppHandle,
    session_id: &str,
    name: &str,
    args: &Value,
    profile_id: Option<&str>,
) -> Result<String, String> {
    let started = Instant::now();
    let tool_token: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(40)
        .collect();
    if tool_token != name || name.is_empty() {
        return audit_blocked("unknown", format!("工具名不合法：{name}"));
    }
    let Some(spec) = tool_spec(name) else {
        // 不在内置工具表里：MCP 工具（mcp_ 前缀）或扩展贡献的声明式 AI 工具（A4），否则按白名单拒绝
        if crate::mcp::is_mcp_tool_name(name) {
            return handle_mcp_tool_call_blocking(app, session_id, name, args, profile_id);
        }
        return handle_extension_tool_call_blocking(app, session_id, name, args, profile_id);
    };
    if let Err(err) = validate_args(args) {
        return audit_blocked(name, err);
    }

    let cfg = config::get_config().unwrap_or_default();
    let Some(ai) = cfg.ai.clone() else {
        return audit_blocked(name, "AI 尚未配置，Agent 模式未开启");
    };
    if !ai.enabled {
        return audit_blocked(name, "AI 总开关已关闭，Agent 工具调用被拒绝");
    }
    // A5：定时任务无人值守（会话 id 以 `task-` 开头）不要求开启 Agent 模式，也不弹审批窗
    let unattended = is_unattended_session(session_id);
    if !unattended && !ai.agent.enabled {
        return audit_blocked(
            name,
            "Agent 模式当前未开启；请在聊天窗顶部切换到「Agent」后再试。",
        );
    }
    let agent_cfg = ai.agent.clone().normalized();
    let mode = agent_cfg.permission_mode.clone();
    let session = clean_session_id(session_id);
    // A6：离线判定跟随本次请求实际生效的连接（会话 / 宠物 / 任务级覆盖）
    let offline = ai.is_fully_offline_for(profile_id);

    let prepared = match prepare(app, &agent_cfg, spec, args) {
        Ok(value) => value,
        Err(err) => return audit_blocked(name, err),
    };
    let summary = prepared.summary.clone();
    let dangerous = prepared.dangerous.clone();
    // 小工具动作按契约声明动态覆盖静态 tier（其余工具沿用 spec.tier）
    let effective_tier = prepared.tier.unwrap_or(spec.tier);
    // A5 完全离线模式（本地模型）：禁止联网类内置工具 / 联网类小工具状态读取
    if offline && effective_tier == ToolTier::External {
        return audit_blocked(name, "当前为完全离线模式（本地模型），联网工具已禁用");
    }
    if unattended {
        let allowed = matches!(effective_tier, ToolTier::Read)
            || matches!(name, "get_time" | "list_pet_actions");
        if !allowed {
            let reason = if let Some(reason) = &dangerous {
                format!("定时任务无人值守：检测到危险操作（{reason}），已拒绝执行。")
            } else if matches!(effective_tier, ToolTier::External) {
                "定时任务无人值守：联网类工具请在聊天中手动执行，已拒绝。".to_string()
            } else if matches!(effective_tier, ToolTier::Write) {
                "定时任务无人值守：写操作（写文件 / 命令 / 切换皮肤 / 写记忆 / 改小工具等）需在聊天中手动执行，已拒绝。".to_string()
            } else {
                "定时任务静默执行：不能调用控制宠物表现类工具（说话 / 表演 / 动作），请直接在最终回复里汇报。".to_string()
            };
            return audit_blocked(name, reason);
        }
    }
    // 会话授权作用域：widget_call 按「小工具 + 动作」分别授权，其余按工具名
    let grant_key = prepared
        .grant_scope
        .clone()
        .unwrap_or_else(|| name.to_string());
    let granted = dangerous.is_none()
        && effective_tier != ToolTier::Present
        && has_session_grant(&session, &grant_key);
    let mut decision = if granted { "granted" } else { "auto" }.to_string();

    if !unattended && needs_approval(effective_tier, &mode, dangerous.is_some(), granted) {
        let request_id = permissions::next_approval_id("agent-req");
        if let Ok(mut slot) = active_approval().lock() {
            *slot = Some(request_id.clone());
        }
        let description = match &dangerous {
            Some(reason) => format!(
                "{}。检测到危险操作：{reason}，每次都必须单独确认",
                spec.description
            ),
            None => spec.description.to_string(),
        };
        let request = ApprovalRequest {
            request_id: request_id.clone(),
            kind: "agent".to_string(),
            extension_id: "agent".to_string(),
            extension_name: persona_display_name(app, &ai),
            permission: spec.permission.to_string(),
            title: spec.title.to_string(),
            description,
            risk: if dangerous.is_some() {
                "high"
            } else {
                "medium"
            }
            .to_string(),
            method: name.to_string(),
            summary: summary.clone(),
            allow_always: dangerous.is_none(),
            timeout_sec: APPROVAL_TIMEOUT_SECS,
        };
        let outcome = permissions::ask_permission(app, request);
        if let Ok(mut slot) = active_approval().lock() {
            if slot.as_deref() == Some(request_id.as_str()) {
                *slot = None;
            }
        }
        let outcome = match outcome {
            Ok(value) => value,
            Err(err) => {
                permissions::record_agent_audit(name, "error", &format!("{summary} → 失败：{err}"));
                return Err(err);
            }
        };
        match outcome.as_str() {
            "allow_once" => decision = "approved".to_string(),
            "allow_always" => {
                decision = "approved".to_string();
                if dangerous.is_none() {
                    add_session_grant(&session, &grant_key);
                }
            }
            "timeout" => {
                let detail = format!("{summary}（{} 秒内未确认）", APPROVAL_TIMEOUT_SECS);
                permissions::record_agent_audit(name, "timeout", &detail);
                return Err(format!(
                    "等待用户确认超时（{APPROVAL_TIMEOUT_SECS} 秒），操作未执行。"
                ));
            }
            _ => {
                let detail = format!("{summary} → 用户拒绝了这个操作");
                permissions::record_agent_audit(name, "denied", &detail);
                return Err("用户拒绝了这个操作，未执行。".to_string());
            }
        }
    }

    let duration_ms = started.elapsed().as_millis() as u64;
    match execute(app, spec, args, prepared, &session, offline) {
        Ok(text) => {
            permissions::record_agent_audit(name, &decision, &summary);
            log::debug!("[agent-tool] {name} ok in {duration_ms}ms");
            Ok(text)
        }
        Err(err) => {
            permissions::record_agent_audit(name, "error", &format!("{summary} → 失败：{err}"));
            Err(err)
        }
    }
}

/// MCP 工具（A4）：按 agent 的权限模式审批后调用 stdio MCP 服务器（默认视为写操作）
fn handle_mcp_tool_call_blocking(
    app: &AppHandle,
    session_id: &str,
    name: &str,
    args: &Value,
    profile_id: Option<&str>,
) -> Result<String, String> {
    let started = Instant::now();
    let cfg = config::get_config().unwrap_or_default();
    let Some(ai) = cfg.ai.clone() else {
        return audit_blocked(name, "AI 尚未配置，Agent 模式未开启");
    };
    if !ai.enabled {
        return audit_blocked(name, "AI 总开关已关闭，Agent 工具调用被拒绝");
    }
    if is_unattended_session(session_id) {
        return audit_blocked(
            name,
            "定时任务无人值守：MCP 工具需在聊天中手动执行，已拒绝。",
        );
    }
    if ai.is_fully_offline_for(profile_id) {
        return audit_blocked(name, "当前为完全离线模式（本地模型），MCP 工具已禁用");
    }
    if !ai.agent.enabled {
        return audit_blocked(
            name,
            "Agent 模式当前未开启；请在聊天窗顶部切换到「Agent」后再试。",
        );
    }
    let agent_cfg = ai.agent.clone().normalized();
    let mode = agent_cfg.permission_mode.clone();
    let session = clean_session_id(session_id);
    let (server, tool) = match crate::mcp::resolve_tool(name) {
        Ok(found) => found,
        Err(err) => {
            return audit_blocked(
                name,
                format!("{err}；工具不在 Agent 工具允许列表里，已拒绝执行。"),
            )
        }
    };
    let summary = crate::mcp::summarize_call(&server, &tool);
    let granted = has_session_grant(&session, name);
    let mut decision = if granted { "granted" } else { "auto" }.to_string();
    if needs_approval(ToolTier::Write, &mode, false, granted) {
        let request_id = permissions::next_approval_id("agent-req");
        if let Ok(mut slot) = active_approval().lock() {
            *slot = Some(request_id.clone());
        }
        let request = ApprovalRequest {
            request_id: request_id.clone(),
            kind: "agent".to_string(),
            extension_id: format!("mcp:{}", server.id),
            extension_name: server.name.clone(),
            permission: "mcp:call".to_string(),
            title: tool.original_name.clone(),
            description: format!("MCP 服务「{}」的工具：{}", server.name, tool.description),
            risk: "medium".to_string(),
            method: name.to_string(),
            summary: summary.clone(),
            allow_always: true,
            timeout_sec: APPROVAL_TIMEOUT_SECS,
        };
        let outcome = permissions::ask_permission(app, request);
        if let Ok(mut slot) = active_approval().lock() {
            if slot.as_deref() == Some(request_id.as_str()) {
                *slot = None;
            }
        }
        let outcome = match outcome {
            Ok(value) => value,
            Err(err) => {
                permissions::record_agent_audit(name, "error", &format!("{summary} → 失败：{err}"));
                return Err(err);
            }
        };
        match outcome.as_str() {
            "allow_once" => decision = "approved".to_string(),
            "allow_always" => {
                decision = "approved".to_string();
                add_session_grant(&session, name);
            }
            "timeout" => {
                let detail = format!("{summary}（{} 秒内未确认）", APPROVAL_TIMEOUT_SECS);
                permissions::record_agent_audit(name, "timeout", &detail);
                return Err(format!(
                    "等待用户确认超时（{APPROVAL_TIMEOUT_SECS} 秒），操作未执行。"
                ));
            }
            _ => {
                let detail = format!("{summary} → 用户拒绝了这个操作");
                permissions::record_agent_audit(name, "denied", &detail);
                return Err("用户拒绝了这个操作，未执行。".to_string());
            }
        }
    }
    let duration_ms = started.elapsed().as_millis();
    match crate::mcp::call_tool(name, args) {
        Ok(text) => {
            permissions::record_agent_audit(name, &decision, &summary);
            log::debug!("[agent-mcp-tool] {name} ok in {duration_ms}ms");
            Ok(text)
        }
        Err(err) => {
            permissions::record_agent_audit(name, "error", &format!("{summary} → 失败：{err}"));
            Err(err)
        }
    }
}

/// 扩展贡献的 AI 工具（A4）：按同一套审批 / 审计流程执行 HTTPS GET
fn handle_extension_tool_call_blocking(
    app: &AppHandle,
    session_id: &str,
    name: &str,
    args: &Value,
    profile_id: Option<&str>,
) -> Result<String, String> {
    let started = Instant::now();
    let cfg = config::get_config().unwrap_or_default();
    let Some(ai) = cfg.ai.clone() else {
        return audit_blocked(name, "AI 尚未配置，Agent 模式未开启");
    };
    if !ai.enabled {
        return audit_blocked(name, "AI 总开关已关闭，Agent 工具调用被拒绝");
    }
    if is_unattended_session(session_id) {
        return audit_blocked(
            name,
            "定时任务无人值守：扩展联网工具需在聊天中手动执行，已拒绝。",
        );
    }
    if ai.is_fully_offline_for(profile_id) {
        return audit_blocked(name, "当前为完全离线模式（本地模型），扩展联网工具已禁用");
    }
    if !ai.agent.enabled {
        return audit_blocked(
            name,
            "Agent 模式当前未开启；请在聊天窗顶部切换到「Agent」后再试。",
        );
    }
    let agent_cfg = ai.agent.clone().normalized();
    let mode = agent_cfg.permission_mode.clone();
    let session = clean_session_id(session_id);
    let tool = match crate::ai_tools::find_ai_tool(name) {
        Ok(tool) => tool,
        Err(err) => {
            return audit_blocked(
                name,
                format!("{err}；工具不在 Agent 工具白名单里，已拒绝执行。"),
            )
        }
    };
    let (url, summary) = match crate::ai_tools::build_tool_url(&tool, args) {
        Ok(value) => value,
        Err(err) => return audit_blocked(name, err),
    };
    let tier = if tool.info.tier == "read" {
        ToolTier::Read
    } else {
        ToolTier::Write
    };
    let granted = has_session_grant(&session, name);
    let mut decision = if granted { "granted" } else { "auto" }.to_string();
    if needs_approval(tier, &mode, false, granted) {
        let request_id = permissions::next_approval_id("agent-req");
        if let Ok(mut slot) = active_approval().lock() {
            *slot = Some(request_id.clone());
        }
        let request = ApprovalRequest {
            request_id: request_id.clone(),
            kind: "agent".to_string(),
            extension_id: tool.info.extension_id.clone(),
            extension_name: tool.info.extension_name.clone(),
            permission: "http:fetch".to_string(),
            title: tool.info.label.clone(),
            description: format!(
                "来自扩展「{}」的 AI 工具：{}",
                tool.info.extension_name, tool.info.description
            ),
            risk: "medium".to_string(),
            method: name.to_string(),
            summary: summary.clone(),
            allow_always: true,
            timeout_sec: APPROVAL_TIMEOUT_SECS,
        };
        let outcome = permissions::ask_permission(app, request);
        if let Ok(mut slot) = active_approval().lock() {
            if slot.as_deref() == Some(request_id.as_str()) {
                *slot = None;
            }
        }
        let outcome = match outcome {
            Ok(value) => value,
            Err(err) => {
                permissions::record_agent_audit(name, "error", &format!("{summary} → 失败：{err}"));
                return Err(err);
            }
        };
        match outcome.as_str() {
            "allow_once" => decision = "approved".to_string(),
            "allow_always" => {
                decision = "approved".to_string();
                add_session_grant(&session, name);
            }
            "timeout" => {
                let detail = format!("{summary}（{} 秒内未确认）", APPROVAL_TIMEOUT_SECS);
                permissions::record_agent_audit(name, "timeout", &detail);
                return Err(format!(
                    "等待用户确认超时（{APPROVAL_TIMEOUT_SECS} 秒），操作未执行。"
                ));
            }
            _ => {
                let detail = format!("{summary} → 用户拒绝了这个操作");
                permissions::record_agent_audit(name, "denied", &detail);
                return Err("用户拒绝了这个操作，未执行。".to_string());
            }
        }
    }
    let duration_ms = started.elapsed().as_millis();
    match format_http_result(&url) {
        Ok(text) => {
            permissions::record_agent_audit(name, &decision, &summary);
            log::debug!("[agent-ext-tool] {name} ok in {duration_ms}ms");
            Ok(text)
        }
        Err(err) => {
            permissions::record_agent_audit(name, "error", &format!("{summary} → 失败：{err}"));
            Err(err)
        }
    }
}

/// 前端 `agent_call` 命令的内核：放到阻塞线程，审批等待不会卡住 IPC
pub async fn call_agent_tool(
    app: AppHandle,
    session_id: String,
    name: String,
    args: Value,
    profile_id: Option<String>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        handle_tool_call_blocking(&app, &session_id, &name, &args, profile_id.as_deref())
    })
    .await
    .map_err(|e| format!("Agent 工具线程异常：{e}"))?
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentWorkspaceInfo {
    /// 当前宠物生效的工作目录（已创建）
    pub path: String,
    /// 宠物数据根目录（设置里「宠物数据目录 / 工作目录」对应的路径）
    pub root: String,
    /// 当前宠物 id（目前等于当前皮肤 id）
    pub pet_id: String,
    /// 是否为默认根目录（没有在设置里指定 workingDir）
    pub is_default: bool,
}

/// 设置页 / 聊天窗展示用的工作目录信息
pub fn workspace_info(app: &AppHandle) -> Result<AgentWorkspaceInfo, String> {
    let cfg = config::get_config().unwrap_or_default();
    let paths = crate::pet::ensure_for_config(app, &cfg)?;
    Ok(AgentWorkspaceInfo {
        path: display_path(&paths.workspace),
        root: display_path(&paths.root),
        pet_id: paths.pet_id,
        is_default: paths.is_default_root,
    })
}

/// 在资源管理器里打开 Agent 工作目录
pub fn open_workspace(app: &AppHandle) -> Result<(), String> {
    let info = workspace_info(app)?;
    app.opener()
        .open_path(info.path, None::<&str>)
        .map_err(|e| format!("打开工作目录失败：{e}"))
}

/* -------------------------------------------------------------------------- */
/* 单测                                                                        */
/* -------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_ws(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "desktoppet-agent-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let ws = base.join("pets").join("p1").join("workspace");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&ws).unwrap();
        ws.canonicalize().unwrap()
    }

    fn temp_base(ws: &Path) -> PathBuf {
        ws.parent()
            .and_then(|p| p.parent())
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| ws.to_path_buf())
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn every_tool_in_whitelist_has_unique_names() {
        let mut names: Vec<&str> = TOOLS.iter().map(|t| t.name).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "工具名不能重复");
        assert!(
            total >= 20,
            "Agent 工具集应覆盖文件/命令/应用/宠物/系统/扩展/联网/记忆"
        );
        assert!(
            tool_spec("open_dock_item").is_none(),
            "聊天模式的 L1 工具名不算 Agent 工具"
        );
        assert!(tool_spec("run_command").is_some());
        assert!(
            matches!(
                tool_spec("render_page").map(|s| s.tier),
                Some(ToolTier::External)
            ),
            "render_page 应登记为联网类工具"
        );
    }

    #[test]
    fn approval_matrix_follows_permission_mode() {
        // 表现类：所有模式自动放行
        for mode in ["ask", "auto-low", "full-auto"] {
            assert!(!needs_approval(ToolTier::Present, mode, false, false));
        }
        // 只读：ask 询问，其余自动
        assert!(needs_approval(ToolTier::Read, "ask", false, false));
        assert!(!needs_approval(ToolTier::Read, "auto-low", false, false));
        assert!(!needs_approval(ToolTier::Read, "full-auto", false, false));
        // 写入 / 联网：full-auto 才自动
        assert!(needs_approval(ToolTier::Write, "ask", false, false));
        assert!(needs_approval(ToolTier::Write, "auto-low", false, false));
        assert!(!needs_approval(ToolTier::Write, "full-auto", false, false));
        assert!(needs_approval(ToolTier::External, "auto-low", false, false));
        // 会话已授权：跳过（危险操作除外）
        assert!(!needs_approval(ToolTier::Write, "ask", false, true));
        assert!(needs_approval(ToolTier::Write, "full-auto", true, true));
        // 危险操作：任何模式、即使已授权也强制确认
        for mode in ["ask", "auto-low", "full-auto"] {
            assert!(needs_approval(ToolTier::Write, mode, true, false));
            assert!(needs_approval(ToolTier::Read, mode, true, true));
        }
    }

    #[test]
    fn dangerous_commands_are_detected() {
        let cases: &[(&str, &[&str])] = &[
            ("rm", &["-rf", "build"]),
            ("rm", &["--recursive", "x"]),
            ("Remove-Item", &["-Recurse", "src"]),
            ("del", &["/s", "/q", "temp"]),
            ("rmdir", &["/S", "/Q", "x"]),
            ("format", &["D:"]),
            ("diskpart", &[]),
            ("dd", &["if=a", "of=/dev/sda"]),
            ("robocopy", &["a", "b", "/MIR"]),
            ("shutdown", &["/s"]),
            ("taskkill", &["/F", "/PID", "1"]),
            ("reg", &["delete", "HKCU\\Software\\X"]),
            ("sc", &["delete", "svc"]),
            ("schtasks", &["/create", "/tn", "x"]),
            ("takeown", &["/f", "a"]),
            ("git", &["reset", "--hard"]),
            ("git", &["-C", "repo", "clean", "-fdx"]),
            ("git", &["push", "--force", "origin", "main"]),
            ("git", &["checkout", "--", "a.txt"]),
            ("git", &["restore", "a.txt"]),
            ("git", &["branch", "-D", "old"]),
            ("git", &["stash", "clear"]),
            ("cmd", &["/c", "dir"]),
            ("powershell", &["-Command", "Get-ChildItem"]),
            ("notepad", &["C:\\Windows\\System32\\drivers\\etc\\hosts"]),
            ("copy", &["a", "C:\\Program Files\\app\\b"]),
        ];
        for (cmd, argv) in cases {
            assert!(
                dangerous_command_reason(cmd, &args(argv)).is_some(),
                "应识别为危险命令：{cmd} {argv:?}"
            );
        }
        let safe: &[(&str, &[&str])] = &[
            ("git", &["status"]),
            ("git", &["-C", "repo", "log", "--oneline", "-5"]),
            ("git", &["clean", "-n"]),
            ("git", &["push", "origin", "main"]),
            ("rm", &["notes.md"]),
            ("python", &["-V"]),
            ("node", &["--version"]),
            ("copy", &["a", "b"]),
        ];
        for (cmd, argv) in safe {
            assert!(
                dangerous_command_reason(cmd, &args(argv)).is_none(),
                "不应误判：{cmd} {argv:?}"
            );
        }
    }

    #[test]
    fn pet_folder_paths_allow_own_skills_but_cannot_escape() {
        let ws = temp_ws("paths");
        let pet_root = ws.parent().unwrap().to_path_buf();
        assert!(resolve_in_pet(&ws, "notes/todo.md").is_ok());
        assert!(resolve_in_pet(&ws, ".").is_ok());
        // 宠物文件夹内允许回退到根：自己的技能目录 / 人格文件可读写
        assert!(resolve_in_pet(&ws, "../skills/weekly-report/SKILL.md").is_ok());
        assert!(resolve_in_pet(&ws, "../persona.yaml").is_ok());
        // 越出宠物文件夹（到 pets/、数据根或系统目录）一律拒绝
        assert!(resolve_in_pet(&ws, "../../outside.txt").is_err());
        assert!(resolve_in_pet(&ws, "a/../../../outside.txt").is_err());
        assert!(resolve_in_pet(&ws, "C:////Windows////win.ini").is_err());
        assert!(resolve_in_pet(&ws, "/etc/passwd").is_err());

        // 通过 ../skills/... 写入的技能文件落在宠物专属技能目录里
        let skill_path = resolve_in_pet(&ws, "../skills/weekly-report/SKILL.md").unwrap();
        let msg = fs_write_file(
            &ws,
            &skill_path,
            "---\nname: \"weekly-report\"\ntitle: \"周报助手\"\ndescription: \"整理周报\"\n---\n\n# 步骤\n1. 汇总\n",
            false,
        )
        .unwrap();
        assert!(msg.contains("../skills/weekly-report/SKILL.md"), "{msg}");
        assert!(pet_root
            .join("skills")
            .join("weekly-report")
            .join("SKILL.md")
            .is_file());
        let listing = fs_list_dir(&ws, &resolve_in_pet(&ws, "../skills").unwrap()).unwrap();
        assert!(listing.contains("weekly-report"), "{listing}");
        let _ = std::fs::remove_dir_all(temp_base(&ws));
    }

    #[test]
    fn fs_tools_read_write_edit_and_search_roundtrip() {
        let ws = temp_ws("fs");
        let path = resolve_in_pet(&ws, "notes/todo.md").unwrap();

        // 写入（自动建子目录）
        let msg = fs_write_file(&ws, &path, "第一行\n第二行 TODO\n第三行\n", false).unwrap();
        assert!(msg.contains("已写入 notes/todo.md"), "写入提示：{msg}");
        assert!(path.exists());

        // 追加
        fs_write_file(&ws, &path, "第四行\n", true).unwrap();
        let read = fs_read_file(&ws, &path, 1, 200).unwrap();
        assert!(read.contains("1| 第一行") && read.contains("4| 第四行"));
        assert!(read.contains("共 4 行"));

        // 分页读取
        let page = fs_read_file(&ws, &path, 2, 2).unwrap();
        assert!(
            page.contains("2| 第二行")
                && page.contains("3| 第三行")
                && page.contains("仅显示第 2-3 行")
        );
        assert!(fs_read_file(&ws, &path, 9, 2).is_err());

        // 编辑：找不到 / 多处匹配 / 全部替换
        assert!(fs_edit_file(&ws, &path, "不存在", "x", false).is_err());
        assert!(fs_edit_file(&ws, &path, "行", "LINE", false).is_err());
        let edited = fs_edit_file(&ws, &path, "行", "LINE", true).unwrap();
        assert!(edited.contains("替换 4 处"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("第一LINE") && !text.contains('行'));

        // 列目录
        let listing = fs_list_dir(&ws, &ws).unwrap();
        assert!(
            listing.contains("[目录] notes/") && listing.contains("共 1 项"),
            "{listing}"
        );

        // 搜索文件名与内容（跳过忽略目录）
        std::fs::create_dir_all(ws.join("node_modules")).unwrap();
        std::fs::write(ws.join("node_modules").join("skip.md"), "TODO ignored").unwrap();
        let found = fs_search_files(&ws, &ws, "todo").unwrap();
        assert!(found.contains("[文件名] notes/todo.md"), "{found}");
        assert!(
            !found.contains("node_modules"),
            "应跳过 node_modules：{found}"
        );
        let by_content = fs_search_files(&ws, &ws, "firstline").unwrap();
        assert!(by_content.contains("没有找到") || !by_content.contains("notes/todo.md"));
        let by_line = fs_search_files(&ws, &ws, "第二LINE").unwrap();
        assert!(by_line.contains("notes/todo.md:2:"), "{by_line}");

        // 空文件 / 二进制
        let empty = ws.join("empty.txt");
        std::fs::write(&empty, "").unwrap();
        assert!(fs_read_file(&ws, &empty, 1, 10).unwrap().contains("空文件"));
        let bin = ws.join("bin.dat");
        std::fs::write(&bin, [0u8, 1, 2, 3]).unwrap();
        assert!(fs_read_file(&ws, &bin, 1, 10)
            .unwrap_err()
            .contains("二进制"));

        let _ = std::fs::remove_dir_all(temp_base(&ws));
    }

    #[test]
    fn fs_write_rejects_oversize_content() {
        let value = json!({ "path": "a.txt", "content": "x".repeat(MAX_WRITE_BYTES + 1) });
        let err = parse_write_args(&value).unwrap_err();
        assert!(err.contains("超过上限"), "{err}");
    }

    #[test]
    fn unattended_sessions_are_recognized_by_prefix() {
        assert!(is_unattended_session("task-abc-123"));
        assert!(is_unattended_session("  task-1 "));
        assert!(!is_unattended_session("task"));
        assert!(!is_unattended_session("chat-1"));
        assert!(!is_unattended_session("mytask-1"));
    }

    #[test]
    fn memory_write_and_search_roundtrip() {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::migrate(&conn).unwrap();

        let (id1, created) =
            memory_write_in(&conn, "s1", "global", "用户喜欢在周五整理这周的待办").unwrap();
        assert!(created);
        let (id2, created_again) =
            memory_write_in(&conn, "s1", "global", "用户喜欢在周五整理这周的待办").unwrap();
        assert!(!created_again, "相同内容不重复写入");
        assert_eq!(id1, id2);

        memory_write_in(&conn, "s1", "session", "s1 的临时偏好").unwrap();
        memory_write_in(&conn, "s2", "session", "s2 的临时偏好").unwrap();
        memory_write_in(&conn, "s1", "workspace", "工作区约定：用中文写文档").unwrap();

        let hits = memory_search_in(&conn, "s1", "待办", None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].0, id1);

        let session_hits = memory_search_in(&conn, "s1", "临时偏好", None, 10).unwrap();
        assert_eq!(session_hits.len(), 1, "会话记忆不跨会话可见");
        assert_eq!(session_hits[0].2, "s1 的临时偏好");

        let scoped = memory_search_in(&conn, "s1", "中文", Some("workspace"), 5).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].1, "workspace");

        let multi = memory_search_in(&conn, "s1", "工作区 中文", None, 5).unwrap();
        assert_eq!(multi.len(), 1, "多个关键词按 AND 过滤");
        assert!(memory_search_in(&conn, "s1", "不存在%_词", None, 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn arg_validation_and_scope_parsing() {
        assert!(parse_scope("Global").is_ok());
        assert!(parse_scope("workspace").is_ok());
        assert!(parse_scope("session").is_ok());
        assert!(parse_scope("everything").is_err());

        let value = json!({ "content": "x", "scope": "session" });
        assert_eq!(
            parse_memory_write(&value).unwrap(),
            ("x".to_string(), "session".to_string())
        );

        assert!(validate_args(&json!({ "a": [1, 2, 3] })).is_ok());
        assert!(validate_args(&json!({ "a": "x".repeat(MAX_ARG_STRING_BYTES + 1) })).is_err());
        let deep = json!({ "a": { "b": { "c": { "d": { "e": { "f": { "g": { "h": { "i": 1 } } } } } } } } });
        assert!(validate_args(&deep).is_err());

        assert!(parse_command_args(&json!({ "command": "C:\\Windows\\cmd.exe" })).is_err());
        let (cmd, argv) =
            parse_command_args(&json!({ "command": "git", "args": ["status"] })).unwrap();
        assert_eq!(cmd, "git");
        assert_eq!(argv, vec!["status".to_string()]);
    }
}
