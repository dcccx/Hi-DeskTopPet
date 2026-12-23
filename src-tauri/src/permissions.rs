//! 扩展权限裁决器（E1：`PermissionBroker`）
//!
//! 设计见 docs/04-EXTENSION-SYSTEM.md §3：
//!   - 所有沙箱桥调用都先经过这里：能力表 → 权限声明校验 → 风险分级 → 授权记忆 / 审批 → 审计；
//!   - 低风险（`pet:read` / `widget:read-config` / `fs:read:appdata` / `notify`）静默放行；
//!   - 中风险首次弹审批，可「始终允许」（写 `extension_grants`），之后直接放行；
//!   - 高风险（`shell:exec`）**每次**都弹审批，不支持永久授权；
//!   - 未声明权限、扩展已禁用、全局禁用一律阻止并记审计日志；
//!   - 审计写既有 `audit_log` 表（`source` = 扩展 id，`capability` = 方法名）。
//!
//! 能力执行也在这里：config / storage 只读写扩展自己的数据目录 `extension-data/<id>/`；
//! `http.fetch` 走 `netget` 且强制 manifest `runtime.network.allowedHosts` 白名单；
//! `shell.exec` 不经过 shell、工作目录锁定在扩展数据目录内、15 秒超时。

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};

use crate::commands::{bubble, config, menu, skins, toast};
use crate::extensions::{self, Manifest};
use crate::library;
use crate::netget;
use crate::petwidget;
use crate::store;

/* -------------------------------------------------------------------------- */
/* 常量                                                                        */
/* -------------------------------------------------------------------------- */

/// 单个扩展运行时入口脚本上限（字节）
const MAX_RUNTIME_CODE: u64 = 512 * 1024;
/// 参数 JSON 序列化后的上限（字节）
const MAX_PARAM_BYTES: usize = 64 * 1024;
/// 扩展数据目录里的单个 JSON 文件上限（字节）
const MAX_DATA_FILE: u64 = 512 * 1024;
/// 单个配置 / 存储值的上限（字节）
const MAX_VALUE_BYTES: usize = 16 * 1024;
/// `http.fetch` 响应体上限（与 petwidget 取数一致）
const MAX_RESPONSE: usize = 512 * 1024;
/// `shell.exec` 超时与输出上限
const SHELL_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_SHELL_OUTPUT: usize = 64 * 1024;
const MAX_SHELL_ARGS: usize = 16;
/// 审批等待时长（与前端倒计时一致）
pub(crate) const APPROVAL_TIMEOUT_SECS: u64 = 60;
/// 连续崩溃判定：窗口内次数达到上限自动禁用
const CRASH_WINDOW: Duration = Duration::from_secs(120);
const CRASH_LIMIT: usize = 3;
/// 全局禁用开关（kv）
const ALL_DISABLED_KEY: &str = "extensions_all_disabled";

/* -------------------------------------------------------------------------- */
/* 能力表                                                                      */
/* -------------------------------------------------------------------------- */

pub struct Capability {
    pub method: &'static str,
    pub permission: &'static str,
}

/// 宿主提供给沙箱扩展的全部方法（docs/04 §5.2）；权限是否够用由 manifest 决定
const CAPABILITIES: &[Capability] = &[
    Capability {
        method: "pet.info",
        permission: "pet:read",
    },
    Capability {
        method: "pet.setSkin",
        permission: "pet:act",
    },
    Capability {
        method: "pet.playAction",
        permission: "pet:act",
    },
    Capability {
        method: "pet.setExpression",
        permission: "pet:act",
    },
    Capability {
        method: "pet.say",
        permission: "pet:act",
    },
    Capability {
        method: "pet.speak",
        permission: "pet:act",
    },
    Capability {
        method: "config.get",
        permission: "widget:read-config",
    },
    Capability {
        method: "config.set",
        permission: "widget:write-config",
    },
    Capability {
        method: "storage.get",
        permission: "fs:read:appdata",
    },
    Capability {
        method: "storage.set",
        permission: "fs:write:appdata",
    },
    Capability {
        method: "http.fetch",
        permission: "http:fetch",
    },
    Capability {
        method: "shell.exec",
        permission: "shell:exec",
    },
    Capability {
        method: "notify",
        permission: "notify",
    },
    Capability {
        method: "clipboard.read",
        permission: "clipboard:read",
    },
    Capability {
        method: "clipboard.write",
        permission: "clipboard:write",
    },
    Capability {
        method: "widget.emit",
        permission: "widget:emit",
    },
    Capability {
        method: "widget.call",
        permission: "widget:call",
    },
    Capability {
        method: "ai.chat",
        permission: "ai:chat",
    },
];

pub fn capability_of(method: &str) -> Option<&'static Capability> {
    CAPABILITIES.iter().find(|c| c.method == method)
}

/* -------------------------------------------------------------------------- */
/* 全局开关 / 授权记忆 / 扩展行                                                 */
/* -------------------------------------------------------------------------- */

pub fn all_disabled() -> bool {
    matches!(store::kv_get(ALL_DISABLED_KEY), Ok(Some(v)) if v == "1")
}

pub fn set_all_disabled(disabled: bool) -> Result<bool, String> {
    store::kv_set(ALL_DISABLED_KEY, if disabled { "1" } else { "0" })
        .map_err(|e| format!("保存全局禁用开关失败：{e}"))?;
    log::info!(
        "扩展沙箱：{}",
        if disabled {
            "已一键禁用所有第三方扩展"
        } else {
            "已恢复第三方扩展"
        }
    );
    Ok(disabled)
}

#[derive(Debug, Clone)]
struct Installed {
    id: String,
    name: String,
    manifest: Manifest,
    enabled: bool,
}

fn load_installed(id: &str) -> Result<Option<Installed>, String> {
    extensions::validate_id(id).map_err(|e| format!("扩展 id 不合法：{e}"))?;
    let conn = store::lock()?;
    let row: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT manifest, name, enabled FROM extensions
             WHERE id = ?1 AND source IN ('local', 'workshop', 'builtin', 'dev')",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|e| format!("查扩展失败：{e}"))?;
    let Some((manifest_json, name, enabled)) = row else {
        return Ok(None);
    };
    let manifest: Manifest =
        serde_json::from_str(&manifest_json).map_err(|e| format!("扩展 {id} 的清单损坏：{e}"))?;
    Ok(Some(Installed {
        id: id.to_string(),
        name,
        manifest,
        enabled: enabled != 0,
    }))
}

fn permission_declared(manifest: &Manifest, permission: &str) -> bool {
    manifest
        .runtime
        .as_ref()
        .map(|rt| rt.permissions.iter().any(|p| p == permission))
        .unwrap_or(false)
}

fn has_grant(conn: &Connection, extension_id: &str, permission: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM extension_grants WHERE extension_id = ?1 AND permission = ?2",
        rusqlite::params![extension_id, permission],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

fn add_grant(conn: &Connection, extension_id: &str, permission: &str) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO extension_grants (extension_id, permission, granted_at)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![extension_id, permission, now_ms()],
    )
    .map_err(|e| format!("保存授权失败：{e}"))?;
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* 运行时状态（前端 Worker 管理器据此启动扩展）                                  */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub entry: String,
    pub code: String,
    pub permissions: Vec<String>,
    pub allowed_hosts: Vec<String>,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeState {
    pub all_disabled: bool,
    pub extensions: Vec<RuntimeExtension>,
}

/// 列出需要加载的命令式扩展（已启用、有 `runtime.entry`）并读出入口脚本
pub fn runtime_state() -> Result<RuntimeState, String> {
    let all_disabled = all_disabled();
    let mut state = RuntimeState {
        all_disabled,
        extensions: Vec::new(),
    };
    if all_disabled {
        return Ok(state);
    }

    let rows: Vec<(String, String, String, String, String)> = {
        let conn = store::lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, version, manifest, dir FROM extensions
                 WHERE source IN ('local', 'workshop', 'builtin', 'dev') AND enabled = 1
                 ORDER BY installed_at ASC, id ASC",
            )
            .map_err(|e| format!("查扩展列表失败：{e}"))?;
        let mapped = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(|e| format!("查扩展列表失败：{e}"))?;
        mapped.filter_map(|r| r.ok()).collect()
    };

    for (id, name, version, manifest_json, dir) in rows {
        let Ok(manifest) = serde_json::from_str::<Manifest>(&manifest_json) else {
            log::warn!("扩展 {id} 清单损坏，跳过运行时加载");
            continue;
        };
        let runtime = manifest.runtime.as_ref();
        let mut pieces: Vec<String> = Vec::new();
        let mut entry_label = String::new();
        if let Some(entry) = runtime.and_then(|r| r.entry.as_deref()) {
            match read_runtime_code(Path::new(&dir), entry) {
                Ok(code) => {
                    pieces.push(code);
                    entry_label = entry.to_string();
                }
                Err(err) => log::warn!("扩展 {id} 运行时入口读取失败，已跳过：{err}"),
            }
        }
        // E3：behavior/*.js 与入口脚本合并进同一个沙箱 Worker（同一套权限与生命周期）；
        // 独立文件被包成带错误边界的块，单个行为脚本报错不会拖垮整个扩展。
        for behavior in &manifest.contributes.behaviors {
            match read_runtime_code(Path::new(&dir), &behavior.entry) {
                Ok(code) => {
                    pieces.push(format!(
                        "/* behavior {} ({}) */\ntry {{\n{code}\n}} catch (err) {{ bridge.log('error', '行为 {} 异常: ' + String(err && err.message || err)); }}",
                        behavior.id, behavior.on, behavior.id
                    ));
                    if entry_label.is_empty() {
                        entry_label = format!("behavior/{}", behavior.id);
                    }
                }
                Err(err) => {
                    log::warn!("扩展 {id} 行为 {} 入口读取失败，已跳过：{err}", behavior.id)
                }
            }
        }
        if pieces.is_empty() {
            continue;
        }
        let allowed_hosts = runtime
            .and_then(|r| r.network.as_ref())
            .map(|n| n.allowed_hosts.clone())
            .unwrap_or_default();
        state.extensions.push(RuntimeExtension {
            id,
            name,
            version,
            entry: entry_label,
            code: pieces.join("\n;\n"),
            permissions: runtime.map(|r| r.permissions.clone()).unwrap_or_default(),
            allowed_hosts,
            commands: runtime.map(|r| r.commands.clone()).unwrap_or_default(),
        });
    }
    Ok(state)
}

/// 脚本型小工具的运行时信息（查找该扩展启用的 `kind = "script"` 贡献并读取入口脚本）
pub fn script_widget_state(
    extension_id: &str,
    widget_id: &str,
) -> Result<RuntimeExtension, String> {
    crate::extensions::validate_id(extension_id).map_err(|e| format!("扩展 id 不合法：{e}"))?;
    let row: Option<(String, String, String, String, String, i64)> = {
        let conn = crate::store::lock()?;
        conn.query_row(
            "SELECT id, name, version, manifest, dir, enabled FROM extensions
             WHERE id = ?1 AND source IN ('local', 'workshop', 'builtin', 'dev')",
            [extension_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| format!("查扩展失败：{e}"))?
    };
    let Some((id, name, version, manifest_json, dir, enabled)) = row else {
        return Err(format!("扩展不存在：{extension_id}"));
    };
    if enabled == 0 {
        return Err(format!("扩展「{name}」已被禁用"));
    }
    let manifest: crate::extensions::Manifest =
        serde_json::from_str(&manifest_json).map_err(|e| format!("扩展清单损坏：{e}"))?;
    let contrib = manifest
        .contributes
        .widgets
        .iter()
        .find(|w| w.id == widget_id && w.kind == "script")
        .ok_or_else(|| format!("扩展没有找到脚本型小工具：{widget_id}"))?;
    let entry = contrib
        .entry
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .ok_or_else(|| "脚本型小工具缺少 entry".to_string())?;
    let code = read_runtime_code(Path::new(&dir), entry)?;
    let runtime = manifest.runtime.as_ref();
    Ok(RuntimeExtension {
        id,
        name,
        version,
        entry: entry.to_string(),
        code,
        permissions: runtime.map(|r| r.permissions.clone()).unwrap_or_default(),
        allowed_hosts: runtime
            .and_then(|r| r.network.as_ref())
            .map(|n| n.allowed_hosts.clone())
            .unwrap_or_default(),
        commands: runtime.map(|r| r.commands.clone()).unwrap_or_default(),
    })
}

/// 读取扩展入口脚本：必须是扩展目录内的普通文件（拒绝符号链接、路径穿越、超大文件）/// 读取扩展入口脚本：必须是扩展目录内的普通文件（拒绝符号链接、路径穿越、超大文件）
fn read_runtime_code(dir: &Path, entry: &str) -> Result<String, String> {
    if entry.is_empty()
        || entry.len() > 200
        || entry.starts_with('/')
        || entry.contains('\\')
        || entry.contains(':')
        || entry.contains("..")
    {
        return Err("入口路径不合法".to_string());
    }
    let mut path = dir.to_path_buf();
    for seg in entry.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("入口路径不合法".to_string());
        }
        path.push(seg);
    }
    let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("读不到 {entry}：{e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("入口不是普通文件".to_string());
    }
    if meta.len() > MAX_RUNTIME_CODE {
        return Err(format!(
            "入口脚本 {} KB，超过上限 {} KB",
            meta.len() / 1024,
            MAX_RUNTIME_CODE / 1024
        ));
    }
    std::fs::read_to_string(&path).map_err(|e| format!("读取入口脚本失败：{e}"))
}

/* -------------------------------------------------------------------------- */
/* 审计日志（audit_log 表）                                                     */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub id: i64,
    /// Unix 毫秒
    pub ts: i64,
    pub extension_id: String,
    pub capability: String,
    pub decision: String,
    pub detail: String,
}

fn sanitize_token(raw: &str, max: usize) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | '_' | '-' | '/'))
        .take(max)
        .collect()
}

fn sanitize_decision(raw: &str) -> &'static str {
    match raw {
        "auto" => "auto",
        "approved" => "approved",
        "granted" => "granted",
        "denied" => "denied",
        "timeout" => "timeout",
        "blocked" => "blocked",
        "error" => "error",
        "crash" => "crash",
        "auto_disabled" => "auto_disabled",
        _ => "unknown",
    }
}

fn sanitize_detail(raw: &str) -> String {
    let flat: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = flat.trim();
    if trimmed.chars().count() > 180 {
        let mut cut: String = trimmed.chars().take(180).collect();
        cut.push('…');
        cut
    } else {
        trimmed.to_string()
    }
}

fn insert_audit(
    conn: &Connection,
    ts: i64,
    extension_id: &str,
    capability: &str,
    decision: &str,
    detail: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO audit_log (ts, source, capability, decision, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            ts,
            sanitize_token(extension_id, 64),
            sanitize_token(capability, 48),
            sanitize_decision(decision),
            sanitize_detail(detail),
        ],
    )?;
    Ok(())
}

fn query_audit(
    conn: &Connection,
    limit: usize,
    newest_first: bool,
) -> rusqlite::Result<Vec<AuditEntry>> {
    let order = if newest_first { "DESC" } else { "ASC" };
    // `source = 'agent'` 是 Agent 模式的工具审计（docs/05 §4.3），与扩展权限审计
    // 共用同一张表，但扩展页的列表 / 导出只展示扩展自己的记录。
    let sql = format!(
        "SELECT id, ts, source, capability, decision, detail FROM audit_log
         WHERE source != '' AND source != 'agent' ORDER BY ts {order}, id {order} LIMIT ?1"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([limit as i64], |row| {
        Ok(AuditEntry {
            id: row.get(0)?,
            ts: row.get(1)?,
            extension_id: row.get(2)?,
            capability: row.get(3)?,
            decision: row.get(4)?,
            detail: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        })
    })?;
    rows.collect()
}

pub fn record_audit(extension_id: &str, capability: &str, decision: &str, detail: &str) {
    let result = (|| -> Result<(), String> {
        let conn = store::lock()?;
        insert_audit(&conn, now_ms(), extension_id, capability, decision, detail)
            .map_err(|e| format!("写审计日志失败：{e}"))
    })();
    if let Err(err) = result {
        log::warn!("扩展审计写入失败：{err}");
    }
    log::info!(
        "[ext-perm] ext={} capability={} decision={} detail={}",
        sanitize_token(extension_id, 64),
        sanitize_token(capability, 48),
        sanitize_decision(decision),
        sanitize_detail(detail)
    );
}

pub fn list_audit(limit: usize) -> Result<Vec<AuditEntry>, String> {
    let limit = limit.clamp(1, 500);
    let conn = store::lock()?;
    query_audit(&conn, limit, true).map_err(|e| format!("读审计日志失败：{e}"))
}

/// Agent 模式工具调用的审计（docs/05 §4.3）
///
/// 与扩展权限审计共用 `audit_log` 表（`source = 'agent'`，`capability` = 工具名），
/// 扩展页的列表 / 导出会过滤掉；同时写一行 `[agent-tool]` 日志便于排查。
pub fn record_agent_audit(tool: &str, decision: &str, detail: &str) {
    let result = (|| -> Result<(), String> {
        let conn = store::lock()?;
        insert_audit(&conn, now_ms(), "agent", tool, decision, detail)
            .map_err(|e| format!("写审计日志失败：{e}"))
    })();
    if let Err(err) = result {
        log::warn!("Agent 审计写入失败：{err}");
    }
    log::info!(
        "[agent-tool] tool={} decision={} detail={}",
        sanitize_token(tool, 40),
        sanitize_decision(decision),
        sanitize_detail(detail)
    );
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn audit_to_csv(entries: &[AuditEntry]) -> String {
    // Excel 打开 UTF-8 CSV 需要 BOM，否则中文乱码
    let mut out = String::from("\u{feff}时间,扩展,能力,决策,详情\r\n");
    for e in entries {
        let stamp = format_ts(e.ts);
        out.push_str(&format!(
            "{},{},{},{},{}\r\n",
            csv_escape(&stamp),
            csv_escape(&e.extension_id),
            csv_escape(&e.capability),
            csv_escape(&e.decision),
            csv_escape(&e.detail)
        ));
    }
    out
}

pub fn export_audit(target: &Path) -> Result<u64, String> {
    let entries = {
        let conn = store::lock()?;
        query_audit(&conn, 5000, false).map_err(|e| format!("读审计日志失败：{e}"))?
    };
    let csv = audit_to_csv(&entries);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err("导出目录不存在".to_string());
        }
    }
    std::fs::write(target, csv.as_bytes()).map_err(|e| format!("写文件失败：{e}"))?;
    log::info!(
        "扩展审计日志已导出：{}（{} 条）",
        target.display(),
        entries.len()
    );
    Ok(csv.len() as u64)
}

/* -------------------------------------------------------------------------- */
/* 参数校验（纯函数，便于单测）                                                  */
/* -------------------------------------------------------------------------- */

pub fn validate_json_value(value: &Value) -> Result<(), String> {
    fn walk(v: &Value, depth: usize, budget: &mut usize) -> Result<(), String> {
        if depth > 8 {
            return Err("数据嵌套过深（最多 8 层）".to_string());
        }
        if *budget == 0 {
            return Err("数据项过多".to_string());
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
                if s.len() > MAX_VALUE_BYTES {
                    return Err(format!("单个字符串超过 {} KB", MAX_VALUE_BYTES / 1024));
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
    let mut budget = 2048usize;
    walk(value, 0, &mut budget)?;
    let len = serde_json::to_string(value)
        .map_err(|e| format!("参数无法序列化：{e}"))?
        .len();
    if len > MAX_PARAM_BYTES {
        return Err(format!(
            "参数序列化后 {} KB，超过上限 {} KB",
            len / 1024,
            MAX_PARAM_BYTES / 1024
        ));
    }
    Ok(())
}

/// 主机白名单匹配：精确 host 或 `*.example.com`（只匹配子域，不匹配裸域）
/// 联网主机裁决失败原因（用于给模型 / 用户区分文案）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostDenied {
    /// 全局访问关闭：命中不了白名单
    NotInAllowlist,
    /// 全局访问开启：命中黑名单
    Blocked,
}

/// 联网主机裁决：全局访问关闭时套白名单，开启时套黑名单
pub fn host_permitted(
    host: &str,
    allow_all: bool,
    allowed: &[String],
    blocked: &[String],
) -> Result<(), HostDenied> {
    if allow_all {
        if host_allowed(host, blocked) {
            Err(HostDenied::Blocked)
        } else {
            Ok(())
        }
    } else if host_allowed(host, allowed) {
        Ok(())
    } else {
        Err(HostDenied::NotInAllowlist)
    }
}

pub fn host_allowed(host: &str, patterns: &[String]) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    patterns.iter().any(|raw| {
        let p = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if let Some(suffix) = p.strip_prefix("*.") {
            if suffix.is_empty() {
                return false;
            }
            host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}"))
        } else {
            !p.is_empty() && host == p
        }
    })
}

fn validate_storage_token(raw: &str, what: &str) -> Result<(), String> {
    if raw.is_empty() || raw.len() > 32 {
        return Err(format!("{what}长度需在 1–32 之间"));
    }
    if !raw
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(format!("{what}只能用字母、数字与 _ - ."));
    }
    Ok(())
}

pub(crate) fn validate_shell_args(cmd: &str, args: &[String]) -> Result<(), String> {
    if cmd.trim().is_empty() {
        return Err("命令不能为空".to_string());
    }
    if cmd.len() > 200 || cmd.chars().any(|c| c.is_control()) {
        return Err("命令不合法（过长或含控制字符）".to_string());
    }
    if args.len() > MAX_SHELL_ARGS {
        return Err(format!("参数最多 {MAX_SHELL_ARGS} 个"));
    }
    for arg in args {
        if arg.len() > 512 || arg.contains('\0') {
            return Err("单个参数过长或含 NUL".to_string());
        }
    }
    Ok(())
}

/// 相对工作目录：只允许数据目录下的普通相对路径（不带盘符 / 反斜杠 / `..`）
fn validate_cwd_rel(raw: &str) -> Result<(), String> {
    if raw.is_empty() || raw.len() > 120 {
        return Err("cwd 不合法".to_string());
    }
    if raw.starts_with('/') || raw.contains('\\') || raw.contains(':') || raw.contains('\0') {
        return Err("cwd 必须是扩展数据目录内的相对路径".to_string());
    }
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.len() > 60 {
            return Err("cwd 不能包含空段、. 或 ..".to_string());
        }
    }
    Ok(())
}

fn param_str<'a>(params: &'a Value, key: &str) -> Result<&'a str, String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("参数 {key} 必须是字符串"))
}

/* -------------------------------------------------------------------------- */
/* 审批流程                                                                    */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    pub request_id: String,
    /// 请求来源：`extension`（沙箱扩展）/ `agent`（Agent 模式工具调用）
    pub kind: String,
    pub extension_id: String,
    pub extension_name: String,
    pub permission: String,
    pub title: String,
    pub description: String,
    pub risk: String,
    pub method: String,
    pub summary: String,
    /// 中风险才给「始终允许」/「本次会话允许」；高风险必须每次确认
    pub allow_always: bool,
    pub timeout_sec: u64,
}

static APPROVAL_SEQ: AtomicU64 = AtomicU64::new(1);

/// 新的审批请求 id（扩展与 Agent 共用一套序号与审批窗）
pub(crate) fn next_approval_id(prefix: &str) -> String {
    format!("{prefix}-{}", APPROVAL_SEQ.fetch_add(1, Ordering::Relaxed))
}

fn approval_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn approval_senders() -> &'static Mutex<HashMap<String, mpsc::Sender<String>>> {
    static MAP: OnceLock<Mutex<HashMap<String, mpsc::Sender<String>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 按需创建的审批窗口在页面加载完成前暂存的载荷（JSON）
fn pending_approval() -> &'static Mutex<Option<String>> {
    static PENDING: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(None))
}

fn approval_inject_script(payload: &str) -> String {
    format!(
        "(function(){{var p={payload};if(window.__approvalShow){{window.__approvalShow(p);}}else{{(window.__approvalPending=window.__approvalPending||[]).push(p);}}}})();"
    )
}

/// 审批窗口页面加载完成后投递待处理请求（由 `windows::create_approval_window` 绑定）
pub(crate) fn flush_pending_approval<R: Runtime>(win: &WebviewWindow<R>) {
    let payload = pending_approval()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .take();
    if let Some(payload) = payload {
        if let Err(err) = win.eval(approval_inject_script(&payload)) {
            log::warn!("审批弹窗注入失败：{err}");
        }
    }
}

fn show_approval_window(app: &AppHandle, request: &ApprovalRequest) -> Result<(), String> {
    let payload = serde_json::to_string(request).map_err(|e| e.to_string())?;
    *pending_approval().lock().unwrap_or_else(|p| p.into_inner()) = Some(payload.clone());

    // 审批窗按需创建（审批结束后销毁）；调用方 ask_permission 在审批线程上阻塞等待结果，
    // 不在主线程，可以直接走 WebviewWindowBuilder::build()。
    if app.get_webview_window("approval").is_none() {
        crate::windows::create_approval_window(app)
            .map_err(|e| format!("创建审批窗口失败：{e}"))?;
    }
    let win = app
        .get_webview_window("approval")
        .ok_or_else(|| "审批窗口不存在".to_string())?;
    let _ = win.center();
    win.show().map_err(|e| format!("显示审批窗口失败：{e}"))?;
    let _ = win.set_focus();
    // 立即投递一次：页面已加载时直接生效；未加载时由 on_page_load 再投递（幂等）
    if let Err(err) = win.eval(approval_inject_script(&payload)) {
        log::warn!("审批弹窗注入失败：{err}");
    }
    Ok(())
}

fn hide_approval_window(app: &AppHandle, request_id: &str) {
    *pending_approval().lock().unwrap_or_else(|p| p.into_inner()) = None;
    let Some(win) = app.get_webview_window("approval") else {
        return;
    };
    let id = serde_json::to_string(request_id).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!("window.__approvalClose && window.__approvalClose({id});");
    let _ = win.eval(&script);
    let _ = win.hide();
    // 审批结束即销毁窗口，释放 webview 内存；下次审批再按需创建
    let _ = win.destroy();
}

/// 弹审批并等待结果；返回 `allow_once` / `allow_always` / `deny` / `timeout`
pub(crate) fn ask_permission(app: &AppHandle, request: ApprovalRequest) -> Result<String, String> {
    let _guard = approval_lock().lock().unwrap_or_else(|p| p.into_inner());
    let (tx, rx) = mpsc::channel::<String>();
    let request_id = request.request_id.clone();
    {
        let mut map = approval_senders().lock().unwrap_or_else(|p| p.into_inner());
        map.insert(request_id.clone(), tx);
    }

    let outcome = (|| -> Result<String, String> {
        show_approval_window(app, &request)?;
        match rx.recv_timeout(Duration::from_secs(APPROVAL_TIMEOUT_SECS)) {
            Ok(decision) => Ok(match decision.as_str() {
                "allow_once" => "allow_once".to_string(),
                "allow_always" => {
                    // 高风险忽略永久授权，最多只放行这一次
                    if request.allow_always {
                        "allow_always".to_string()
                    } else {
                        "allow_once".to_string()
                    }
                }
                _ => "deny".to_string(),
            }),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok("timeout".to_string()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok("deny".to_string()),
        }
    })();

    {
        let mut map = approval_senders().lock().unwrap_or_else(|p| p.into_inner());
        map.remove(&request_id);
    }
    hide_approval_window(app, &request_id);
    outcome
}

pub fn respond_approval(request_id: &str, decision: &str) -> Result<(), String> {
    if request_id.len() > 80 {
        return Err("requestId 不合法".to_string());
    }
    let normalized = match decision {
        "allow_once" => "allow_once",
        "allow_always" => "allow_always",
        "deny" | "timeout" => "deny",
        _ => return Err("未知的审批结果".to_string()),
    };
    let sender = {
        let map = approval_senders().lock().unwrap_or_else(|p| p.into_inner());
        map.get(request_id).cloned()
    };
    match sender {
        Some(tx) => {
            let _ = tx.send(normalized.to_string());
            Ok(())
        }
        // 超时后前端可能再点一次：当作已结束，不报错
        None => Ok(()),
    }
}

/* -------------------------------------------------------------------------- */
/* 崩溃自动禁用                                                                */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashOutcome {
    pub crash_count: u32,
    pub disabled: bool,
}

fn crash_history() -> &'static Mutex<HashMap<String, Vec<Instant>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Vec<Instant>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn recent_crash_count(times: &[Instant], now: Instant) -> usize {
    times
        .iter()
        .filter(|t| now.duration_since(**t) <= CRASH_WINDOW)
        .count()
}

/// 前端 Worker 崩溃时回报：窗口内累计到 3 次自动禁用该扩展并提示用户
pub fn report_crash(app: &AppHandle, id: &str, detail: &str) -> Result<CrashOutcome, String> {
    extensions::validate_id(id).map_err(|e| format!("扩展 id 不合法：{e}"))?;
    let detail = sanitize_detail(detail);
    record_audit(id, "runtime", "crash", &detail);

    let now = Instant::now();
    let count = {
        let mut map = crash_history().lock().unwrap_or_else(|p| p.into_inner());
        let list = map.entry(id.to_string()).or_default();
        list.retain(|t| now.duration_since(*t) <= CRASH_WINDOW);
        list.push(now);
        recent_crash_count(list, now)
    };
    log::warn!("扩展 {id} 运行时崩溃（{count}/{CRASH_LIMIT}）：{detail}");

    if count >= CRASH_LIMIT {
        let name = load_installed(id)
            .ok()
            .flatten()
            .map(|inst| inst.name)
            .unwrap_or_else(|| id.to_string());
        {
            let conn = store::lock()?;
            conn.execute(
                "UPDATE extensions SET enabled = 0 WHERE id = ?1 AND source IN ('local', 'workshop', 'builtin', 'dev')",
                [id],
            )
            .map_err(|e| format!("自动禁用扩展失败：{e}"))?;
            conn.execute("DELETE FROM extension_grants WHERE extension_id = ?1", [id])
                .map_err(|e| format!("清理扩展授权失败：{e}"))?;
        }
        record_audit(id, "runtime", "auto_disabled", &detail);
        crate::commands::toast::notify(app, "error", format!("扩展「{name}」连续崩溃，已自动禁用"));
        if let Ok(mut map) = crash_history().lock() {
            map.remove(id);
        }
        let _ = app.emit("extension:changed", ());
        return Ok(CrashOutcome {
            crash_count: count as u32,
            disabled: true,
        });
    }

    Ok(CrashOutcome {
        crash_count: count as u32,
        disabled: false,
    })
}

/* -------------------------------------------------------------------------- */
/* 扩展日志（bridge.log）                                                       */
/* -------------------------------------------------------------------------- */

fn log_window() -> &'static Mutex<HashMap<String, (Instant, u32)>> {
    static MAP: OnceLock<Mutex<HashMap<String, (Instant, u32)>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionLogEntry {
    pub id: String,
    pub level: String,
    pub message: String,
    pub at: i64,
}

fn log_ring() -> &'static Mutex<Vec<ExtensionLogEntry>> {
    static RING: OnceLock<Mutex<Vec<ExtensionLogEntry>>> = OnceLock::new();
    RING.get_or_init(|| Mutex::new(Vec::new()))
}

/// 最近的扩展调试日志（最新在前）
pub fn recent_logs(id: Option<&str>, limit: usize) -> Vec<ExtensionLogEntry> {
    let guard = log_ring().lock().unwrap_or_else(|p| p.into_inner());
    guard
        .iter()
        .rev()
        .filter(|e| id.map(|want| e.id == want).unwrap_or(true))
        .take(limit.min(200))
        .cloned()
        .collect()
}

pub fn extension_log(id: &str, level: &str, message: &str) {
    if extensions::validate_id(id).is_err() {
        return;
    }
    let level = match level {
        "debug" | "info" | "warn" | "error" => level,
        _ => "info",
    };
    let message: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(400)
        .collect();
    if message.trim().is_empty() {
        return;
    }
    // 每 10 秒最多 60 条，防止扩展刷屏日志
    let now = Instant::now();
    {
        let mut guard = log_window().lock().unwrap_or_else(|p| p.into_inner());
        let entry = guard.entry(id.to_string()).or_insert_with(|| (now, 0));
        if now.duration_since(entry.0) > Duration::from_secs(10) {
            *entry = (now, 0);
        }
        if entry.1 >= 60 {
            return;
        }
        entry.1 += 1;
    }
    {
        let mut ring = log_ring().lock().unwrap_or_else(|p| p.into_inner());
        if ring.len() >= 200 {
            ring.remove(0);
        }
        ring.push(ExtensionLogEntry {
            id: id.to_string(),
            level: level.to_string(),
            message: message.trim().to_string(),
            at: now_ms(),
        });
    }
    log::info!("[ext:{id}] {level}: {}", message.trim());
}

/* -------------------------------------------------------------------------- */
/* 扩展数据目录（storage / config / shell cwd）                                 */
/* -------------------------------------------------------------------------- */

fn data_root(app: &AppHandle) -> Result<PathBuf, String> {
    let base = crate::paths::app_data_dir(app)?;
    let root = base.join("extension-data");
    std::fs::create_dir_all(&root).map_err(|e| format!("创建扩展数据目录失败：{e}"))?;
    Ok(root)
}

fn data_dir(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    extensions::validate_id(id).map_err(|e| format!("扩展 id 不合法：{e}"))?;
    let dir = data_root(app)?.join(id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建扩展数据目录失败：{e}"))?;
    Ok(dir)
}

fn read_json_map(path: &Path) -> Result<Map<String, Value>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err("扩展数据文件不能是符号链接".to_string());
            }
            if !meta.is_file() {
                return Err("扩展数据路径不是普通文件".to_string());
            }
            if meta.len() > MAX_DATA_FILE {
                return Err("扩展数据文件过大".to_string());
            }
            let raw = std::fs::read_to_string(path).map_err(|e| format!("读扩展数据失败：{e}"))?;
            if raw.trim().is_empty() {
                return Ok(Map::new());
            }
            let value: Value =
                serde_json::from_str(&raw).map_err(|e| format!("扩展数据文件损坏：{e}"))?;
            value
                .as_object()
                .cloned()
                .ok_or_else(|| "扩展数据格式不对（应为 JSON 对象）".to_string())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(e) => Err(format!("读扩展数据失败：{e}")),
    }
}

fn write_json_map(path: &Path, map: &Map<String, Value>) -> Result<(), String> {
    let bytes = serde_json::to_vec(map).map_err(|e| format!("序列化扩展数据失败：{e}"))?;
    if bytes.len() as u64 > MAX_DATA_FILE {
        return Err("扩展数据文件超过 512 KB 上限".to_string());
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("写扩展数据失败：{e}"))?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("保存扩展数据失败：{err}"));
    }
    Ok(())
}

fn storage_path(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    Ok(data_dir(app, id)?.join("storage.json"))
}

fn storage_get(app: &AppHandle, id: &str, ns: &str, key: &str) -> Result<Value, String> {
    validate_storage_token(ns, "命名空间")?;
    validate_storage_token(key, "键名")?;
    let map = read_json_map(&storage_path(app, id)?)?;
    Ok(map
        .get(ns)
        .and_then(Value::as_object)
        .and_then(|obj| obj.get(key))
        .cloned()
        .unwrap_or(Value::Null))
}

fn storage_set(
    app: &AppHandle,
    id: &str,
    ns: &str,
    key: &str,
    value: &Value,
) -> Result<(), String> {
    validate_storage_token(ns, "命名空间")?;
    validate_storage_token(key, "键名")?;
    validate_json_value(value)?;
    let path = storage_path(app, id)?;
    let mut map = read_json_map(&path)?;
    let existing = map
        .get(ns)
        .and_then(Value::as_object)
        .map(|o| o.contains_key(key))
        .unwrap_or(false);
    if map.len() > 64 {
        return Err("存储命名空间过多（最多 64 个）".to_string());
    }
    let total_keys: usize = map
        .values()
        .filter_map(Value::as_object)
        .map(|o| o.len())
        .sum();
    if !existing && total_keys >= 256 {
        return Err("存储键过多（最多 256 个）".to_string());
    }
    let entry = map
        .entry(ns.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Some(obj) = entry.as_object_mut() {
        obj.insert(key.to_string(), value.clone());
    }
    write_json_map(&path, &map)
}

fn config_path(app: &AppHandle, id: &str) -> Result<PathBuf, String> {
    Ok(data_dir(app, id)?.join("config.json"))
}

fn config_get(app: &AppHandle, id: &str, key: &str) -> Result<Value, String> {
    validate_storage_token(key, "配置键")?;
    let map = read_json_map(&config_path(app, id)?)?;
    Ok(map.get(key).cloned().unwrap_or(Value::Null))
}

fn config_set(app: &AppHandle, id: &str, key: &str, value: &Value) -> Result<(), String> {
    validate_storage_token(key, "配置键")?;
    validate_json_value(value)?;
    let path = config_path(app, id)?;
    let mut map = read_json_map(&path)?;
    if !map.contains_key(key) && map.len() >= 128 {
        return Err("配置项过多（最多 128 个）".to_string());
    }
    map.insert(key.to_string(), value.clone());
    write_json_map(&path, &map)
}

/* -------------------------------------------------------------------------- */
/* 能力预检与执行                                                              */
/* -------------------------------------------------------------------------- */

enum Prepared {
    None,
    Http {
        url: petwidget::HttpsUrl,
    },
    Shell {
        cmd: String,
        args: Vec<String>,
        cwd: PathBuf,
    },
}

/// 需要先做参数级校验的能力，在弹审批之前就拒绝明显不合法的请求
fn preflight(
    app: &AppHandle,
    inst: &Installed,
    cap: &Capability,
    params: &Value,
) -> Result<(Prepared, String), String> {
    match cap.method {
        "pet.info" => Ok((Prepared::None, "读取宠物状态".to_string())),
        "pet.setSkin" => {
            let id = param_str(params, "id")?;
            Ok((Prepared::None, format!("切换皮肤 id={id}")))
        }
        "pet.playAction" => {
            let name = param_str(params, "name")?;
            Ok((Prepared::None, format!("播放动作 name={name}")))
        }
        "pet.setExpression" => {
            let name = param_str(params, "name")?;
            Ok((Prepared::None, format!("设置表情 name={name}")))
        }
        "pet.say" | "pet.speak" => {
            let text = param_str(params, "text")?;
            let preview: String = text.trim().chars().take(40).collect();
            Ok((Prepared::None, format!("让宠物说话「{preview}」")))
        }
        "config.get" => {
            let key = param_str(params, "key")?;
            validate_storage_token(key, "配置键")?;
            Ok((Prepared::None, format!("读取扩展配置 key={key}")))
        }
        "config.set" => {
            let key = param_str(params, "key")?;
            validate_storage_token(key, "配置键")?;
            let value = params.get("value").cloned().unwrap_or(Value::Null);
            validate_json_value(&value)?;
            Ok((Prepared::None, format!("修改扩展配置 key={key}")))
        }
        "storage.get" => {
            let ns = param_str(params, "ns")?;
            let key = param_str(params, "key")?;
            validate_storage_token(ns, "命名空间")?;
            validate_storage_token(key, "键名")?;
            Ok((Prepared::None, format!("读取扩展存储 {ns}/{key}")))
        }
        "storage.set" => {
            let ns = param_str(params, "ns")?;
            let key = param_str(params, "key")?;
            validate_storage_token(ns, "命名空间")?;
            validate_storage_token(key, "键名")?;
            let value = params.get("value").cloned().unwrap_or(Value::Null);
            validate_json_value(&value)?;
            Ok((Prepared::None, format!("写入扩展存储 {ns}/{key}")))
        }
        "http.fetch" => {
            let raw_url = param_str(params, "url")?;
            let url = petwidget::parse_https(raw_url)?;
            let allowed = inst
                .manifest
                .runtime
                .as_ref()
                .and_then(|rt| rt.network.as_ref())
                .map(|n| n.allowed_hosts.as_slice())
                .unwrap_or(&[]);
            if !host_allowed(&url.host, allowed) {
                return Err(format!(
                    "请求的主机 {} 不在扩展声明的 allowedHosts 白名单里",
                    url.host
                ));
            }
            if let Some(opts) = params.get("opts") {
                if !opts.is_null() {
                    let Some(obj) = opts.as_object() else {
                        return Err("opts 必须是对象".to_string());
                    };
                    for key in obj.keys() {
                        if key != "method" {
                            return Err(format!("http.fetch 不支持选项 {key}"));
                        }
                    }
                    if let Some(m) = obj.get("method").and_then(Value::as_str) {
                        if !m.eq_ignore_ascii_case("GET") {
                            return Err("http.fetch 目前只支持 GET".to_string());
                        }
                    }
                }
            }
            let summary = format!("GET {}{}", url.host, url.path);
            Ok((Prepared::Http { url }, summary))
        }
        "shell.exec" => {
            let cmd = param_str(params, "cmd")?.to_string();
            let args: Vec<String> = match params.get("args") {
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
            validate_shell_args(&cmd, &args)?;
            let base = data_dir(app, &inst.id)?;
            let cwd = match params.get("cwd") {
                None | Some(Value::Null) => base.clone(),
                Some(v) => {
                    let rel = v.as_str().ok_or_else(|| "cwd 必须是字符串".to_string())?;
                    validate_cwd_rel(rel)?;
                    let joined = base.join(rel);
                    let resolved = joined
                        .canonicalize()
                        .map_err(|_| format!("工作目录不存在：{rel}"))?;
                    let base_real = base
                        .canonicalize()
                        .map_err(|e| format!("解析扩展数据目录失败：{e}"))?;
                    if !resolved.starts_with(&base_real) {
                        return Err("cwd 超出了扩展数据目录".to_string());
                    }
                    resolved
                }
            };
            let summary = if args.is_empty() {
                format!("执行命令 {cmd}")
            } else {
                format!("执行命令 {cmd} {}", args.join(" "))
            };
            Ok((
                Prepared::Shell { cmd, args, cwd },
                summary.chars().take(120).collect(),
            ))
        }
        "notify" => {
            let text = param_str(params, "text")?;
            let preview: String = text.trim().chars().take(40).collect();
            Ok((Prepared::None, format!("显示通知「{preview}」")))
        }
        "clipboard.read" => Ok((Prepared::None, "读取剪贴板文本".to_string())),
        "clipboard.write" => {
            let text = param_str(params, "text")?;
            Ok((
                Prepared::None,
                format!("写入剪贴板（{} 字符）", text.chars().count()),
            ))
        }
        "widget.emit" => {
            let widget_id = param_str(params, "widgetId")?.trim();
            if widget_id.is_empty()
                || widget_id.len() > 40
                || !widget_id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                return Err("widgetId 不合法".to_string());
            }
            let event = param_str(params, "event")?.trim();
            let payload = params.get("payload").cloned().unwrap_or(Value::Null);
            validate_json_value(&payload)?;
            let full = crate::widget_ai::widget_event_name(
                &inst.id,
                &inst.manifest,
                widget_id,
                event,
                &payload,
            )?;
            Ok((Prepared::None, format!("发送小工具事件 {full}")))
        }
        "widget.call" => {
            let widget = param_str(params, "widget")?.trim();
            let action = param_str(params, "action")?.trim();
            if widget.is_empty() || widget.len() > 80 || widget.chars().any(|c| c.is_control()) {
                return Err("widget 不合法".to_string());
            }
            if action.is_empty()
                || action.len() > 40
                || !action
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            {
                return Err("action 不合法".to_string());
            }
            match params.get("args") {
                None | Some(Value::Null) | Some(Value::Object(_)) => {}
                Some(_) => return Err("args 必须是对象".to_string()),
            }
            Ok((
                Prepared::None,
                format!("调用小工具「{widget}」的动作 {action}"),
            ))
        }
        "ai.chat" => {
            let (prompt, system) = crate::quick_chat::parse_params(params)?;
            let mut summary = format!("调用 AI 对话（{} 字）", prompt.chars().count());
            if system.is_some() {
                summary.push_str("，带系统提示");
            }
            Ok((Prepared::None, summary))
        }
        _ => Err(format!("不支持的能力 {}", cap.method)),
    }
}

fn find_action(record: &library::SkinRecord, name: &str, expressions_only: bool) -> Option<String> {
    let wanted = name.trim();
    if wanted.is_empty() {
        return None;
    }
    record
        .actions
        .iter()
        .filter(|a| !expressions_only || matches!(a.kind, crate::skins::ActionKind::Expression))
        .find(|a| {
            a.id == wanted
                || a.label.eq_ignore_ascii_case(wanted)
                || a.name
                    .as_deref()
                    .map(|n| n.eq_ignore_ascii_case(wanted))
                    .unwrap_or(false)
        })
        .map(|a| a.id.clone())
}

fn pet_info(app: &AppHandle) -> Result<Value, String> {
    let cfg = config::get_config().unwrap_or_default();
    let Some(skin_id) = cfg.current_skin.clone() else {
        return Ok(
            json!({ "skinId": null, "name": null, "type": null, "bounds": null, "position": null }),
        );
    };
    let record = library::get(&skin_id)?;
    let mut position = Value::Null;
    let mut bounds = Value::Null;
    if let Some(win) = app.get_webview_window("pet") {
        if let Ok(pos) = win.outer_position() {
            position = json!({ "x": pos.x, "y": pos.y });
        }
        if let Ok(size) = win.outer_size() {
            bounds = json!({ "w": size.width, "h": size.height });
        }
    }
    Ok(match record {
        Some(record) => json!({
            "skinId": record.id,
            "name": record.name,
            "type": record.skin_type.as_str(),
            "bounds": bounds,
            "position": position,
        }),
        None => json!({
            "skinId": skin_id,
            "name": null,
            "type": null,
            "bounds": bounds,
            "position": position,
        }),
    })
}

fn pet_require_name(params: &Value) -> Result<String, String> {
    let name = param_str(params, "name")?.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(|c| c.is_control()) {
        return Err("动作名不合法".to_string());
    }
    Ok(name.to_string())
}

fn execute_capability(
    app: &AppHandle,
    inst: &Installed,
    cap: &Capability,
    params: &Value,
    prepared: Prepared,
) -> Result<Value, String> {
    match cap.method {
        "pet.info" => pet_info(app),
        "pet.setSkin" => {
            let id = param_str(params, "id")?;
            skins::skins_activate(app.clone(), id.to_string())?;
            Ok(json!({ "skinId": id }))
        }
        "pet.playAction" => {
            let name = pet_require_name(params)?;
            let cfg = config::get_config().unwrap_or_default();
            let record = cfg
                .current_skin
                .as_deref()
                .and_then(|id| library::get(id).ok().flatten())
                .ok_or_else(|| "当前没有加载皮肤".to_string())?;
            let action_id = find_action(&record, &name, false)
                .ok_or_else(|| format!("当前皮肤没有动作「{name}」"))?;
            menu::emit_action(app, &action_id);
            Ok(json!({ "actionId": action_id }))
        }
        "pet.setExpression" => {
            let name = pet_require_name(params)?;
            let cfg = config::get_config().unwrap_or_default();
            let record = cfg
                .current_skin
                .as_deref()
                .and_then(|id| library::get(id).ok().flatten())
                .ok_or_else(|| "当前没有加载皮肤".to_string())?;
            let action_id = find_action(&record, &name, true)
                .ok_or_else(|| format!("当前皮肤没有表情「{name}」"))?;
            menu::emit_action(app, &action_id);
            Ok(json!({ "actionId": action_id }))
        }
        "pet.say" | "pet.speak" => {
            let text = param_str(params, "text")?;
            let text: String = text.chars().take(200).collect();
            if text.trim().is_empty() {
                return Err("text 不能为空".to_string());
            }
            let ms = params.get("ms").and_then(Value::as_u64);
            let result = bubble::say_bubble(app.clone(), text, ms)?;
            Ok(json!({ "result": result }))
        }
        "config.get" => {
            let key = param_str(params, "key")?;
            Ok(json!({ "value": config_get(app, &inst.id, key)? }))
        }
        "config.set" => {
            let key = param_str(params, "key")?;
            let value = params.get("value").cloned().unwrap_or(Value::Null);
            config_set(app, &inst.id, key, &value)?;
            Ok(json!({ "ok": true }))
        }
        "storage.get" => {
            let ns = param_str(params, "ns")?;
            let key = param_str(params, "key")?;
            Ok(json!({ "value": storage_get(app, &inst.id, ns, key)? }))
        }
        "storage.set" => {
            let ns = param_str(params, "ns")?;
            let key = param_str(params, "key")?;
            let value = params.get("value").cloned().unwrap_or(Value::Null);
            storage_set(app, &inst.id, ns, key, &value)?;
            Ok(json!({ "ok": true }))
        }
        "http.fetch" => {
            let Prepared::Http { url } = prepared else {
                return Err("内部错误：HTTP 预检缺失".to_string());
            };
            let response = netget::get(&url, MAX_RESPONSE)?;
            let body = String::from_utf8_lossy(&response.body).into_owned();
            Ok(json!({ "status": response.status, "body": body }))
        }
        "shell.exec" => {
            let Prepared::Shell { cmd, args, cwd } = prepared else {
                return Err("内部错误：命令预检缺失".to_string());
            };
            let result = run_shell(&cmd, &args, &cwd)?;
            Ok(json!({
                "code": result.code,
                "stdout": result.stdout,
                "stderr": result.stderr,
                "timedOut": result.timed_out,
            }))
        }
        "notify" => {
            let level = params
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("info");
            let text = param_str(params, "text")?;
            let text: String = text.chars().take(100).collect();
            toast::toast_show_impl(app, level, &text, None)?;
            Ok(json!({ "ok": true }))
        }
        "clipboard.read" => {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            let text = app
                .clipboard()
                .read_text()
                .map_err(|e| format!("读取剪贴板失败：{e}"))?;
            Ok(json!({ "text": text }))
        }
        "clipboard.write" => {
            use tauri_plugin_clipboard_manager::ClipboardExt;
            let text = param_str(params, "text")?;
            if text.len() > 100_000 {
                return Err("写入剪贴板的内容过长（上限 100 KB）".to_string());
            }
            app.clipboard()
                .write_text(text)
                .map_err(|e| format!("写入剪贴板失败：{e}"))?;
            Ok(json!({ "ok": true }))
        }
        "widget.emit" => {
            let widget_id = param_str(params, "widgetId")?.trim().to_string();
            let event = param_str(params, "event")?.trim().to_string();
            let payload = params.get("payload").cloned().unwrap_or(Value::Null);
            let full = crate::widget_ai::widget_event_name(
                &inst.id,
                &inst.manifest,
                &widget_id,
                &event,
                &payload,
            )?;
            // 事件总线广播给所有窗口；任务事件触发器按带命名空间的完整事件名匹配
            // （第三方事件默认不会命中任何任务，除非用户在定时任务里显式订阅了这个完整名字）
            let _ = app.emit(
                "widget:event",
                json!({
                    "widgetId": widget_id,
                    "extensionId": inst.id,
                    "event": event,
                    "fullEvent": full,
                    "payload": payload,
                    "ts": now_ms(),
                }),
            );
            crate::tasks::emit_event_tasks(app, &full);
            Ok(json!({ "ok": true, "event": full }))
        }
        "widget.call" => {
            let widget = param_str(params, "widget")?.trim();
            let action = param_str(params, "action")?.trim();
            let instance_id = params
                .get("instanceId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let args = params.get("args").cloned().unwrap_or(Value::Null);
            let offline = config::get_config()
                .unwrap_or_default()
                .ai
                .map(|ai| ai.is_fully_offline())
                .unwrap_or(false);
            if offline {
                // 离线模式仍允许调用本机小工具；external 动作由 Broker 拒绝
            }
            let text = crate::widget_ai::call_action_for_extension(
                app,
                widget,
                instance_id,
                action,
                &args,
                offline,
            )?;
            Ok(serde_json::from_str::<Value>(&text).unwrap_or(json!({ "result": text })))
        }
        "ai.chat" => {
            let cfg = config::get_config().unwrap_or_default();
            let ai_enabled = cfg.ai.as_ref().map(|ai| ai.enabled).unwrap_or(false);
            if !ai_enabled {
                return Err("AI 功能未开启：请在「设置 → AI」打开总开关".to_string());
            }
            let (prompt, system) = crate::quick_chat::parse_params(params)?;
            crate::quick_chat::allow_request(&inst.id)?;
            let text = crate::quick_chat::request(app, &inst.id, &prompt, system.as_deref())?;
            Ok(json!({ "text": text }))
        }
        _ => Err(format!("不支持的能力 {}", cap.method)),
    }
}

pub(crate) struct ShellResult {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

fn read_limited<R: Read>(mut reader: R) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if buf.len() < MAX_SHELL_OUTPUT {
                    let room = MAX_SHELL_OUTPUT - buf.len();
                    buf.extend_from_slice(&chunk[..n.min(room)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// 启动子进程并捕获输出；不使用 shell、不继承控制台窗口、15 秒超时强杀
pub(crate) fn run_shell(cmd: &str, args: &[String], cwd: &Path) -> Result<ShellResult, String> {
    let mut command = Command::new(cmd);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：不弹黑色控制台窗口
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| format!("启动命令失败：{e}"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || stdout_pipe.map(read_limited).unwrap_or_default());
    let err_thread = std::thread::spawn(move || stderr_pipe.map(read_limited).unwrap_or_default());

    let started = Instant::now();
    let mut timed_out = false;
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => {
                if started.elapsed() >= SHELL_TIMEOUT {
                    timed_out = true;
                    let _ = child.kill();
                    let status = child.wait().ok();
                    break status.and_then(|s| s.code());
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = out_thread.join();
                let _ = err_thread.join();
                return Err(format!("等待命令结束失败：{e}"));
            }
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    Ok(ShellResult {
        code,
        stdout,
        stderr,
        timed_out,
    })
}

/* -------------------------------------------------------------------------- */
/* 桥调用主入口                                                                */
/* -------------------------------------------------------------------------- */

fn audit_and_err(
    id: &str,
    method: &str,
    decision: &str,
    detail: impl Into<String>,
) -> Result<Value, String> {
    let detail = detail.into();
    record_audit(id, method, decision, &detail);
    Err(detail)
}

/// 在阻塞线程里跑完整裁决 + 能力执行（审批等待会卡住当前线程）
fn handle_bridge_call_blocking(
    app: &AppHandle,
    id: &str,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    if extensions::validate_id(id).is_err() {
        return Err("扩展 id 不合法".to_string());
    }
    let method_token = sanitize_token(method, 48);
    if method_token != method || method.is_empty() {
        return audit_and_err(id, &method_token, "blocked", "能力名不合法");
    }
    if let Err(err) = validate_json_value(params) {
        return audit_and_err(id, method, "blocked", err);
    }
    let Some(cap) = capability_of(method) else {
        return audit_and_err(id, method, "blocked", format!("未知能力：{method}"));
    };

    let Some(inst) = load_installed(id)? else {
        return audit_and_err(id, method, "blocked", "扩展不存在或已卸载");
    };
    if !inst.enabled {
        return audit_and_err(id, method, "blocked", "扩展已被禁用");
    }
    if all_disabled() {
        return audit_and_err(id, method, "blocked", "已一键禁用所有第三方扩展");
    }
    if !permission_declared(&inst.manifest, cap.permission) {
        return audit_and_err(
            id,
            method,
            "blocked",
            format!(
                "扩展没有在 runtime.permissions 里声明权限「{}」",
                cap.permission
            ),
        );
    }

    let (prepared, summary) = match preflight(app, &inst, cap, params) {
        Ok(v) => v,
        Err(err) => return audit_and_err(id, method, "blocked", err),
    };

    let info = extensions::permission_info(cap.permission)
        .ok_or_else(|| format!("未知权限：{}", cap.permission))?;
    let risk = info.risk.as_str();
    let mut decision = "auto";
    if risk == "medium" || risk == "high" {
        let mut granted = false;
        if risk == "medium" {
            if let Ok(conn) = store::lock() {
                granted = has_grant(&conn, id, cap.permission);
            }
        }
        if granted {
            decision = "granted";
        } else {
            let request_id = next_approval_id("ext-req");
            let request = ApprovalRequest {
                request_id: request_id.clone(),
                kind: "extension".to_string(),
                extension_id: id.to_string(),
                extension_name: inst.name.clone(),
                permission: cap.permission.to_string(),
                title: info.title.clone(),
                description: info.description.clone(),
                risk: risk.to_string(),
                method: method.to_string(),
                summary: summary.clone(),
                allow_always: risk == "medium",
                timeout_sec: APPROVAL_TIMEOUT_SECS,
            };
            let outcome = match ask_permission(app, request) {
                Ok(v) => v,
                Err(err) => return audit_and_err(id, method, "error", err),
            };
            match outcome.as_str() {
                "allow_once" => decision = "approved",
                "allow_always" => {
                    decision = "approved";
                    if risk == "medium" {
                        let conn = store::lock()?;
                        add_grant(&conn, id, cap.permission)?;
                    }
                }
                "timeout" => {
                    return audit_and_err(
                        id,
                        method,
                        "timeout",
                        format!("{summary}（{APPROVAL_TIMEOUT_SECS} 秒内未确认）"),
                    );
                }
                _ => {
                    return audit_and_err(
                        id,
                        method,
                        "denied",
                        format!("{summary} → 用户拒绝了「{}」权限请求", info.title),
                    );
                }
            }
        }
    }

    match execute_capability(app, &inst, cap, params, prepared) {
        Ok(value) => {
            record_audit(id, method, decision, &summary);
            Ok(value)
        }
        Err(err) => audit_and_err(id, method, "error", format!("{summary} → 失败：{err}")),
    }
}

/// 前端桥接命令的异步内核：放到阻塞线程，避免审批等待卡住 IPC / 主线程
pub async fn bridge_call(
    app: AppHandle,
    id: String,
    method: String,
    params: Value,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        handle_bridge_call_blocking(&app, &id, &method, &params)
    })
    .await
    .map_err(|e| format!("扩展桥接线程异常：{e}"))?
}

/* -------------------------------------------------------------------------- */
/* 工具函数                                                                    */
/* -------------------------------------------------------------------------- */

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 把毫秒时间戳格式化成 `YYYY-MM-DD HH:MM:SS`（本地时区近似：按 UTC 偏移手算太繁，导出用 UTC）
fn format_ts(ms: i64) -> String {
    let secs = ms / 1000;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // 从 1970-01-01 起推算日期（civil_from_days 算法）
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    format!("{year:04}-{month:02}-{d:02} {h:02}:{m:02}:{s:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        store::migrate(&conn).unwrap();
        conn
    }

    #[test]
    fn every_capability_has_known_permission() {
        for cap in CAPABILITIES {
            assert!(
                extensions::permission_info(cap.permission).is_some(),
                "能力 {} 的权限 {} 不在白名单",
                cap.method,
                cap.permission
            );
            assert!(capability_of(cap.method).is_some());
        }
        assert!(capability_of("shell.rm").is_none());
        assert!(CAPABILITIES.len() >= 12);
    }

    #[test]
    fn host_whitelist_matches_exact_and_wildcard() {
        let hosts = vec![
            "api.open-meteo.com".to_string(),
            "*.example.com".to_string(),
        ];
        assert!(host_allowed("api.open-meteo.com", &hosts));
        assert!(host_allowed("API.OPEN-METEO.COM", &hosts));
        assert!(host_allowed("sub.example.com", &hosts));
        assert!(host_allowed("a.b.example.com", &hosts));
        assert!(!host_allowed("example.com", &hosts));
        assert!(!host_allowed("evil-example.com", &hosts));
        assert!(!host_allowed("evil.com", &hosts));
        assert!(!host_allowed("sub.example.com.evil.com", &hosts));
        assert!(!host_allowed("", &hosts));
        assert!(!host_allowed("api.open-meteo.com", &[]));
    }

    #[test]
    fn host_permitted_switches_whitelist_and_blocklist_by_global_mode() {
        let allowed = vec!["api.example.com".to_string(), "*.trusted.org".to_string()];
        let blocked = vec!["tracker.example.com".to_string(), "*.ads.test".to_string()];

        // 全局访问关闭：只看白名单，黑名单不生效
        assert_eq!(
            host_permitted("api.example.com", false, &allowed, &blocked),
            Ok(())
        );
        assert_eq!(
            host_permitted("sub.trusted.org", false, &allowed, &blocked),
            Ok(())
        );
        assert_eq!(
            host_permitted("example.com", false, &allowed, &blocked),
            Err(HostDenied::NotInAllowlist)
        );
        assert_eq!(
            host_permitted("tracker.example.com", false, &allowed, &blocked),
            Err(HostDenied::NotInAllowlist),
            "关闭全局访问时黑名单条目不参与放行"
        );

        // 全局访问开启：除黑名单外任意主机放行
        assert_eq!(
            host_permitted("any.site.net", true, &allowed, &blocked),
            Ok(())
        );
        assert_eq!(
            host_permitted("api.example.com", true, &allowed, &blocked),
            Ok(())
        );
        assert_eq!(
            host_permitted("tracker.example.com", true, &allowed, &blocked),
            Err(HostDenied::Blocked)
        );
        assert_eq!(
            host_permitted("x.ads.test", true, &allowed, &blocked),
            Err(HostDenied::Blocked)
        );
        assert_eq!(
            host_permitted("ads.test", true, &allowed, &blocked),
            Ok(()),
            "通配不匹配根域"
        );
    }

    #[test]
    fn json_value_limits_are_enforced() {
        assert!(validate_json_value(&json!({ "a": [1, "x", null, true] })).is_ok());

        let long = "x".repeat(MAX_VALUE_BYTES + 1);
        assert!(validate_json_value(&json!({ "a": long })).is_err());

        let mut deep = json!(1);
        for _ in 0..10 {
            deep = json!([deep]);
        }
        assert!(validate_json_value(&deep).is_err());

        let arr: Vec<u32> = (0..300).collect();
        assert!(validate_json_value(&json!(arr)).is_err());

        let big = "字".repeat(30_000);
        assert!(validate_json_value(&json!(big)).is_err());
    }

    #[test]
    fn storage_tokens_and_cwd_are_restricted() {
        assert!(validate_storage_token("city", "键").is_ok());
        assert!(validate_storage_token("a-b_c.d", "键").is_ok());
        assert!(validate_storage_token("", "键").is_err());
        assert!(validate_storage_token("../x", "键").is_err());
        assert!(validate_storage_token("a/b", "键").is_err());
        assert!(validate_storage_token(&"a".repeat(33), "键").is_err());

        assert!(validate_cwd_rel("work").is_ok());
        assert!(validate_cwd_rel("a/b").is_ok());
        assert!(validate_cwd_rel("..").is_err());
        assert!(validate_cwd_rel("a/../b").is_err());
        assert!(validate_cwd_rel("/tmp").is_err());
        assert!(validate_cwd_rel("C:/Windows").is_err());
        assert!(validate_cwd_rel("a\\b").is_err());
    }

    #[test]
    fn shell_args_are_checked() {
        assert!(validate_shell_args("cmd", &["/C".into(), "echo hi".into()]).is_ok());
        assert!(validate_shell_args("", &[]).is_err());
        assert!(validate_shell_args("cmd\n", &[]).is_err());
        assert!(validate_shell_args("cmd", &vec!["a".into(); MAX_SHELL_ARGS + 1]).is_err());
        assert!(validate_shell_args("cmd", &["a".repeat(600)]).is_err());
    }

    #[test]
    fn audit_rows_roundtrip_and_csv_escape() {
        let conn = memory_db();
        insert_audit(
            &conn,
            1_700_000_000_000,
            "com.example.demo",
            "http.fetch",
            "approved",
            "GET api.example.com/a,b \"quoted\"",
        )
        .unwrap();
        insert_audit(
            &conn,
            1_700_000_001_000,
            "com.example.demo",
            "shell.exec",
            "denied",
            "执行命令 cmd\n换行",
        )
        .unwrap();
        // 未知决策归一成 unknown，控制字符清洗
        insert_audit(
            &conn,
            1_700_000_002_000,
            "com.example.demo",
            "sys\n",
            "hack",
            "a\u{0007}b",
        )
        .unwrap();

        let newest = query_audit(&conn, 10, true).unwrap();
        assert_eq!(newest.len(), 3);
        assert_eq!(newest[0].decision, "unknown");
        assert_eq!(newest[0].capability, "sys");
        assert_eq!(newest[0].detail, "a b");
        assert_eq!(newest[1].decision, "denied");
        assert_eq!(newest[1].detail, "执行命令 cmd 换行");
        assert_eq!(newest[2].extension_id, "com.example.demo");

        let oldest = query_audit(&conn, 10, false).unwrap();
        assert_eq!(oldest[0].id, 1);

        let csv = audit_to_csv(&oldest);
        assert!(csv.starts_with('\u{feff}'));
        assert!(csv.contains("\"GET api.example.com/a,b \"\"quoted\"\"\""));
        assert!(csv.contains("时间,扩展,能力,决策,详情"));
    }

    #[test]
    fn grants_are_stored_and_readable() {
        let conn = memory_db();
        assert!(!has_grant(&conn, "com.example.demo", "widget:write-config"));
        add_grant(&conn, "com.example.demo", "widget:write-config").unwrap();
        assert!(has_grant(&conn, "com.example.demo", "widget:write-config"));
        assert!(!has_grant(&conn, "com.example.demo", "http:fetch"));
        // 重复授权不报错
        add_grant(&conn, "com.example.demo", "widget:write-config").unwrap();
    }

    #[test]
    fn permission_declaration_requires_runtime_entry() {
        let mut manifest: Manifest = serde_json::from_str(
            r#"{
              "schemaVersion": 1, "id": "com.example.demo", "name": "Demo", "version": "1.0.0",
              "type": "widget", "requires": { "desktoppet": ">=0.1.0", "api": 1 },
              "runtime": { "entry": "index.js", "permissions": ["pet:read", "http:fetch"],
                "network": { "allowedHosts": ["api.example.com"] } }
            }"#,
        )
        .unwrap();
        assert!(permission_declared(&manifest, "pet:read"));
        assert!(permission_declared(&manifest, "http:fetch"));
        assert!(!permission_declared(&manifest, "shell:exec"));
        manifest.runtime = None;
        assert!(!permission_declared(&manifest, "pet:read"));
    }

    #[test]
    fn crash_window_counts_recent_only() {
        let now = Instant::now();
        let old = now - Duration::from_secs(200);
        let recent = now - Duration::from_secs(10);
        assert_eq!(recent_crash_count(&[old, recent], now), 1);
        assert_eq!(recent_crash_count(&[recent, now], now), 2);
    }

    #[test]
    fn timestamp_formatting_is_utc() {
        assert_eq!(format_ts(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_ts(1_700_000_000_000), "2023-11-14 22:13:20 UTC");
    }
}
