//! 小工具能力契约与 AI 互通（Widget Broker，P0；docs/11 §26）
//!
//! 设计原则：**小工具与 AI 不直连，全部经宿主 `Widget Broker`（本模块）**。
//! 每个内置小工具在 [`contract_for`] 里声明一份标准能力契约（`widget` / `state` /
//! `actions` / `events` / `ai_exposed`），AI 只通过统一的三个工具访问：
//!   - `list_widgets`：列出已导出给 AI 的小工具实例与动作摘要；
//!   - `widget_describe`：按需查看某个小工具的完整契约（参数 schema）；
//!   - `widget_read`：读实例当前状态（`read_state`）；
//!   - `widget_call`：执行声明过的动作（`call_action`）。
//!
//! 默认口径（用户确认）：
//!   - 内置小工具默认向 AI 导出（可在「设置 → 小工具」按类型关闭，存主库 kv `widget_ai_disabled`）；
//!   - 第三方扩展小工具默认不导出，需要在契约里显式声明（P1 接入扩展侧契约）；
//!   - 待办统一：AI 读写的 `todo` 就是桌面「待办」小工具实例 config 里的 `items`（同一份数据）；
//!   - 所有动作都声明 tier（read / write / external）与 dangerous 标记，由 `agent.rs`
//!     复用现有审批、会话授权与审计（审计仍记在 `agent_call` 名下，摘要带小工具与动作名）；
//!   - 定时任务（无人值守）只允许读状态；完全离线模式禁止联网类状态读取（天气）。
//!
//! 小工具动作直接改实例 config（`widget_instances.config`），写后广播 `widget:changed`，
//! 与小工具窗口自身的 config 写入走同一条路，窗口会自动刷新。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::widgets::{self, WidgetInstance};

/// 契约协议版本
pub const PROTOCOL_VERSION: u32 = 1;
/// 待办上限（与 TodoBody 一致）
const MAX_TODO_ITEMS: usize = 100;
/// 待办单条文本上限（字符）
const MAX_TODO_TEXT_CHARS: usize = 120;
/// 城市名上限（字符）
const MAX_CITY_CHARS: usize = 40;
/// 主库 kv：被用户关闭 AI 能力的小工具类型（JSON 数组）
const AI_DISABLED_KEY: &str = "widget_ai_disabled";
/// 主库 kv：是否向 AI 目录注入小工具状态摘要（P2，默认关闭）
const CONTEXT_SUMMARY_KEY: &str = "widget_ai_context_summary";
/// 扩展契约文件 / 内联 JSON 的体积上限（字节）
const MAX_CONTRACT_BYTES: usize = 16 * 1024;
/// 单个动作参数 schema 上限
const MAX_ACTION_SCHEMA_BYTES: usize = 8 * 1024;
/// 脚本小工具 RPC 超时（毫秒）
const SCRIPT_RPC_TIMEOUT_MS: u64 = 15_000;
/// 状态摘要最大长度（字符）
const MAX_CONTEXT_SUMMARY_CHARS: usize = 120;

static SEQ: AtomicU64 = AtomicU64::new(0);
static RPC_SEQ: AtomicU64 = AtomicU64::new(1);

/// 等待脚本小工具 Worker 回复的挂起表：requestId → 结果通道
type WidgetRpcWaiter = mpsc::Sender<Result<Value, String>>;

fn rpc_waiters() -> &'static Mutex<HashMap<String, WidgetRpcWaiter>> {
    static MAP: OnceLock<Mutex<HashMap<String, WidgetRpcWaiter>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 脚本小工具 Worker 回复（`widget_rpc_reply` 命令）→ 唤醒等待中的宿主线程
pub fn resolve_script_rpc(request_id: &str, ok: bool, value: Option<Value>, error: Option<String>) {
    let sender = {
        let map = rpc_waiters().lock().unwrap_or_else(|p| p.into_inner());
        map.get(request_id).cloned()
    };
    if let Some(tx) = sender {
        let result = if ok {
            Ok(value.unwrap_or(Value::Null))
        } else {
            Err(error
                .filter(|e| !e.trim().is_empty())
                .unwrap_or_else(|| "脚本小工具未返回结果".to_string()))
        };
        let _ = tx.send(result);
    }
}

/// 向脚本小工具的 Worker 发一次 RPC（`bridge.widget.state/action`），等待回复或超时
fn script_widget_rpc<R: Runtime>(
    app: &AppHandle<R>,
    ext_id: &str,
    widget_id: &str,
    instance_id: &str,
    op: &str,
    action: Option<&str>,
    args: &Value,
) -> Result<Value, String> {
    if app.get_webview_window(instance_id).is_none() {
        return Err("脚本小工具当前没有运行；请确认该小工具窗口存在且扩展已启用".to_string());
    }
    let request_id = format!("wrpc-{}", RPC_SEQ.fetch_add(1, Ordering::Relaxed));
    let (tx, rx) = mpsc::channel();
    {
        let mut map = rpc_waiters().lock().unwrap_or_else(|p| p.into_inner());
        map.insert(request_id.clone(), tx);
    }
    let mut payload = Map::new();
    payload.insert("requestId".into(), json!(request_id));
    payload.insert("extensionId".into(), json!(ext_id));
    payload.insert("widgetId".into(), json!(widget_id));
    payload.insert("instanceId".into(), json!(instance_id));
    payload.insert("op".into(), json!(op));
    payload.insert("action".into(), json!(action));
    payload.insert("args".into(), args.clone());
    let outcome = (|| -> Result<Value, String> {
        app.emit_to(instance_id, "widget:rpc", Value::Object(payload))
            .map_err(|e| format!("发送小工具 RPC 失败：{e}"))?;
        match rx.recv_timeout(Duration::from_millis(SCRIPT_RPC_TIMEOUT_MS)) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => Err(format!(
                "脚本小工具超过 {} 秒未响应",
                SCRIPT_RPC_TIMEOUT_MS / 1000
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("脚本小工具已停止".to_string()),
        }
    })();
    {
        let mut map = rpc_waiters().lock().unwrap_or_else(|p| p.into_inner());
        map.remove(&request_id);
    }
    outcome
}

/* -------------------------------------------------------------------------- */
/* 契约数据结构                                                                */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetActionInfo {
    pub name: String,
    pub title: String,
    pub description: String,
    /// `read` / `write` / `external`
    pub tier: String,
    pub dangerous: bool,
    /// 参数 JSON Schema
    pub input: Value,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetEventInfo {
    pub name: String,
    pub description: String,
}

/// 标准小工具能力契约（Widget Contract v1）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetContract {
    /// 小工具种类 id（内置：`todo` / `pomodoro` / `weather` / `sys` / `disk` / `clock`）
    pub widget: String,
    pub title: String,
    pub description: String,
    pub protocol_version: u32,
    /// 读取 state 是否需要联网
    pub state_external: bool,
    /// state 快照的 JSON Schema
    pub state_schema: Value,
    pub actions: Vec<WidgetActionInfo>,
    pub events: Vec<WidgetEventInfo>,
    /// 是否声明对 AI 导出
    pub ai_exposed: bool,
    /// P2：可选的状态摘要提示（≤160 字；用于向系统提示词注入简短上下文）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai_context: Option<String>,
}

/// 动作摘要（系统提示词目录 / 管理页用）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetAiActionBrief {
    pub name: String,
    pub title: String,
    pub tier: String,
    pub dangerous: bool,
}

/// 一个已向 AI 导出的小工具实例（`agent_widget_catalog` → 系统提示词）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetAiInstance {
    pub instance_id: String,
    pub widget: String,
    pub title: String,
    pub visible: bool,
    pub state_external: bool,
    pub actions: Vec<WidgetAiActionBrief>,
    /// P2：开启「状态摘要注入」时给出的简短状态（未开启 / 读取失败为 null）
    pub context: Option<String>,
}

/// 设置页「AI 可调用的小工具」一项
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WidgetAiSetting {
    pub widget: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
    pub instance_count: u32,
    pub state_external: bool,
    pub actions: Vec<WidgetAiActionBrief>,
}

/// `widget_read` 的预检信息（审批摘要与动态 tier）
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetReadMeta {
    pub widget_title: String,
    pub instance_title: String,
    pub instance_id: String,
    pub state_external: bool,
}

impl WidgetReadMeta {
    pub fn summary(&self) -> String {
        format!(
            "读取小工具「{}」状态（{}）",
            self.widget_title, self.instance_title
        )
    }
}

/// `widget_call` 的预检信息（审批摘要与动态 tier / 危险标记）
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetCallMeta {
    pub widget: String,
    pub widget_title: String,
    pub instance_id: String,
    pub instance_title: String,
    pub action: String,
    pub action_title: String,
    pub tier: String,
    pub dangerous: bool,
}

impl WidgetCallMeta {
    pub fn summary(&self) -> String {
        format!(
            "操作小工具「{}」（{}）：{}",
            self.widget_title, self.instance_title, self.action
        )
    }
}

/* -------------------------------------------------------------------------- */
/* 内置契约表                                                                  */
/* -------------------------------------------------------------------------- */

fn action(
    name: &str,
    title: &str,
    description: &str,
    tier: &str,
    dangerous: bool,
    input: Value,
) -> WidgetActionInfo {
    WidgetActionInfo {
        name: name.to_string(),
        title: title.to_string(),
        description: description.to_string(),
        tier: tier.to_string(),
        dangerous,
        input,
    }
}

fn schema_obj(properties: Value, required: &[&str]) -> Value {
    let mut obj = Map::new();
    obj.insert("type".into(), json!("object"));
    obj.insert("properties".into(), properties);
    if !required.is_empty() {
        obj.insert("required".into(), json!(required));
    }
    obj.insert("additionalProperties".into(), json!(false));
    Value::Object(obj)
}

fn contract_clock() -> WidgetContract {
    WidgetContract {
        widget: "clock".into(),
        title: "时钟".into(),
        description: "桌面时钟小工具：读取当前本地日期、时间与星期（只读）。".into(),
        protocol_version: PROTOCOL_VERSION,
        ai_context: None,
        state_external: false,
        state_schema: json!({
            "type": "object",
            "properties": {
                "now": { "type": "number", "description": "当前 UTC 毫秒时间戳" },
                "date": { "type": "string", "description": "本地日期 YYYY-MM-DD" },
                "time": { "type": "string", "description": "本地时间 HH:MM:SS" },
                "weekday": { "type": "string", "description": "中文星期（如 星期三）" },
                "timezoneOffsetMinutes": { "type": "number", "description": "本地时区相对 UTC 的分钟偏移" }
            }
        }),
        actions: vec![],
        events: vec![],
        ai_exposed: true,
    }
}

fn contract_sys() -> WidgetContract {
    WidgetContract {
        widget: "sys".into(),
        title: "系统状态".into(),
        description: "系统状态小工具：CPU / 内存 / GPU / 电池占用的实时快照（只读）。".into(),
        protocol_version: PROTOCOL_VERSION,
        ai_context: None,
        state_external: false,
        state_schema: json!({
            "type": "object",
            "properties": {
                "cpu": { "type": ["number", "null"], "description": "CPU 占用百分比（首次采样可能为空）" },
                "memoryUsed": { "type": "number", "description": "已用内存（字节）" },
                "memoryTotal": { "type": "number", "description": "总内存（字节）" },
                "memoryPercent": { "type": ["number", "null"], "description": "内存占用百分比" },
                "gpu": { "type": ["number", "null"] },
                "gpuPower": { "type": ["number", "null"], "description": "GPU 功耗（瓦，仅 NVIDIA 可读）" },
                "batteryPercent": { "type": ["number", "null"] },
                "onAc": { "type": "boolean" },
                "batterySeconds": { "type": ["number", "null"] }
            }
        }),
        actions: vec![],
        events: vec![],
        ai_exposed: true,
    }
}

fn contract_disk() -> WidgetContract {
    WidgetContract {
        widget: "disk".into(),
        title: "磁盘状态".into(),
        description: "磁盘状态小工具：本机所有磁盘 / 分区的已用、剩余与总量快照（只读）。".into(),
        protocol_version: PROTOCOL_VERSION,
        ai_context: None,
        state_external: false,
        state_schema: json!({
            "type": "object",
            "properties": {
                "disks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "盘符或挂载点，如 C:" },
                            "label": { "type": "string" },
                            "kind": { "type": "string", "description": "fixed / removable / network / cdrom / ram / other" },
                            "total": { "type": "number", "description": "总容量（字节）" },
                            "used": { "type": "number", "description": "已用（字节）" },
                            "free": { "type": "number", "description": "剩余（字节）" }
                        }
                    }
                }
            }
        }),
        actions: vec![],
        events: vec![],
        ai_exposed: true,
    }
}

fn contract_weather() -> WidgetContract {
    WidgetContract {
        widget: "weather".into(),
        title: "天气".into(),
        description:
            "天气小工具：按实例配置的城市查询当前天气（读取状态需要联网，走 Open-Meteo）。".into(),
        protocol_version: PROTOCOL_VERSION,
        ai_context: None,
        state_external: true,
        state_schema: json!({
            "type": "object",
            "properties": {
                "city": { "type": "string", "description": "查询城市" },
                "region": { "type": "string" },
                "temperature": { "type": ["number", "null"], "description": "气温（摄氏度）" },
                "humidity": { "type": ["number", "null"], "description": "相对湿度（%）" },
                "windSpeed": { "type": ["number", "null"], "description": "风速（km/h）" },
                "weatherCode": { "type": ["number", "null"], "description": "WMO 天气代码" },
                "isDay": { "type": ["number", "null"], "description": "1 白天 / 0 夜间" },
                "description": { "type": "string", "description": "中文天气描述" }
            }
        }),
        actions: vec![action(
            "set_city",
            "切换城市",
            "修改该天气小工具实例查询的城市（只保存配置，查询在读取状态时进行）。",
            "write",
            false,
            schema_obj(
                json!({
                    "city": { "type": "string", "description": "城市名，1–40 字（如 上海、Beijing）" }
                }),
                &["city"],
            ),
        )],
        events: vec![],
        ai_exposed: true,
    }
}

fn contract_todo() -> WidgetContract {
    WidgetContract {
        widget: "todo".into(),
        title: "待办".into(),
        description: "待办小工具：读写桌面「待办」小工具实例里的同一份待办清单（增 / 改状态 / 删除 / 清理）。"
            .into(),
        protocol_version: PROTOCOL_VERSION,
        ai_context: None,
        state_external: false,
        state_schema: json!({
            "type": "object",
            "properties": {
                "items": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string", "description": "待办 id（toggle / remove 时使用）" },
                            "text": { "type": "string" },
                            "done": { "type": "boolean" }
                        }
                    }
                },
                "total": { "type": "number", "description": "全部条数" },
                "open": { "type": "number", "description": "未完成条数" },
                "done": { "type": "number", "description": "已完成条数" }
            }
        }),
        actions: vec![
            action(
                "add",
                "添加待办",
                "新增一条未完成待办（文本 1–120 字，最多 100 条）。",
                "write",
                false,
                schema_obj(
                    json!({
                        "text": { "type": "string", "description": "待办内容，1–120 字" }
                    }),
                    &["text"],
                ),
            ),
            action(
                "toggle",
                "切换完成状态",
                "把指定 id 的待办在完成 / 未完成之间切换。",
                "write",
                false,
                schema_obj(
                    json!({
                        "id": { "type": "string", "description": "待办 id，来自 widget_read 返回的 items[].id" }
                    }),
                    &["id"],
                ),
            ),
            action(
                "remove",
                "删除待办",
                "删除指定 id 的待办。",
                "write",
                false,
                schema_obj(
                    json!({
                        "id": { "type": "string", "description": "待办 id，来自 widget_read 返回的 items[].id" }
                    }),
                    &["id"],
                ),
            ),
            action(
                "clear_done",
                "清理已完成",
                "删除所有已完成的待办，保留未完成项。",
                "write",
                false,
                schema_obj(json!({}), &[]),
            ),
            action(
                "clear",
                "清空待办",
                "清空该待办小工具实例里的全部待办（危险：不可恢复，每次都需要单独确认）。",
                "write",
                true,
                schema_obj(json!({}), &[]),
            ),
        ],
        events: vec![],
        ai_exposed: true,
    }
}

fn contract_pomodoro() -> WidgetContract {
    WidgetContract {
        widget: "pomodoro".into(),
        title: "番茄钟".into(),
        description:
            "番茄钟小工具：读取当前阶段与剩余时间，开始 / 停止计时，切换专注 / 休息与调整时长。"
                .into(),
        protocol_version: PROTOCOL_VERSION,
        ai_context: None,
        state_external: false,
        state_schema: json!({
            "type": "object",
            "properties": {
                "mode": { "type": "string", "enum": ["work", "break"], "description": "work 专注 / break 休息" },
                "running": { "type": "boolean", "description": "是否正在计时" },
                "remainingSec": { "type": "number", "description": "当前阶段剩余秒数（未运行时为整段时长）" },
                "totalSec": { "type": "number", "description": "当前阶段总时长（秒）" },
                "workMin": { "type": "number", "description": "专注时长（分钟，1–180）" },
                "breakMin": { "type": "number", "description": "休息时长（分钟，1–180）" },
                "endsAt": { "type": ["number", "null"], "description": "运行中时的结束时间戳（毫秒）" }
            }
        }),
        actions: vec![
            action(
                "start",
                "开始计时",
                "从当前阶段开头开始计时（已在计时则保持不动）。",
                "write",
                false,
                schema_obj(json!({}), &[]),
            ),
            action(
                "stop",
                "停止 / 重置",
                "停止当前计时并重置本阶段（不切换专注 / 休息阶段）。",
                "write",
                false,
                schema_obj(json!({}), &[]),
            ),
            action(
                "set_mode",
                "切换阶段",
                "切换为专注（work）或休息（break）阶段，并停止计时。",
                "write",
                false,
                schema_obj(
                    json!({
                        "mode": { "type": "string", "enum": ["work", "break"], "description": "work 专注 / break 休息" }
                    }),
                    &["mode"],
                ),
            ),
            action(
                "set_durations",
                "调整时长",
                "修改专注 / 休息时长（1–180 分钟），同时停止计时。",
                "write",
                false,
                schema_obj(
                    json!({
                        "workMin": { "type": "number", "description": "专注时长（分钟，1–180）" },
                        "breakMin": { "type": "number", "description": "休息时长（分钟，1–180）" }
                    }),
                    &[],
                ),
            ),
        ],
        events: vec![],
        ai_exposed: true,
    }
}

/// 内置小工具契约（P0 支持 6 种；`dock` 是容器型小工具，暂不导出）
pub fn contract_for(widget: &str) -> Option<WidgetContract> {
    match widget.trim() {
        "clock" => Some(contract_clock()),
        "sys" => Some(contract_sys()),
        "disk" => Some(contract_disk()),
        "weather" => Some(contract_weather()),
        "todo" => Some(contract_todo()),
        "pomodoro" => Some(contract_pomodoro()),
        _ => None,
    }
}

/// 设置页按固定顺序展示的内置契约
pub fn builtin_contracts() -> Vec<WidgetContract> {
    vec![
        contract_todo(),
        contract_pomodoro(),
        contract_weather(),
        contract_sys(),
        contract_disk(),
        contract_clock(),
    ]
}

/// 解析扩展小工具的契约声明（P1）：内联对象或 `contract: "widget.json"` 路径。
///
/// 规则：
/// - `protocolVersion` 必须为 1；`widget` 必须与 `contributes.widgets[].id` 或完整种类 id 一致；
/// - 动作 0–16 个、事件 0–8 个、名称 `^[a-z][a-z0-9_]{1,31}$` 且不重名；
/// - 第三方小工具默认不导出（`aiExposed` 缺省 false），需显式 `true`。
/// - `aiContext` 可选（≤160 字），供 P2「状态摘要」提示使用。
fn parse_extension_contract(
    raw: &Value,
    contribution_id: &str,
    kind: &str,
    fallback_title: &str,
) -> Result<WidgetContract, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawAction {
        name: String,
        title: String,
        #[serde(default)]
        description: String,
        tier: String,
        #[serde(default)]
        dangerous: bool,
        input: Value,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawEvent {
        name: String,
        #[serde(default)]
        description: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawContract {
        protocol_version: u32,
        widget: String,
        title: String,
        description: String,
        #[serde(default)]
        state_external: bool,
        #[serde(default)]
        ai_exposed: bool,
        #[serde(default)]
        ai_context: Option<String>,
        state_schema: Value,
        #[serde(default)]
        actions: Vec<RawAction>,
        #[serde(default)]
        events: Vec<RawEvent>,
    }
    fn valid_action_name(name: &str) -> bool {
        let bytes = name.as_bytes();
        if bytes.len() < 2 || bytes.len() > 32 {
            return false;
        }
        if !bytes[0].is_ascii_lowercase() {
            return false;
        }
        bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_')
    }
    let raw_text = serde_json::to_string(raw).map_err(|e| format!("契约无法序列化：{e}"))?;
    if raw_text.len() > MAX_CONTRACT_BYTES {
        return Err(format!("契约超过 {} KB 上限", MAX_CONTRACT_BYTES / 1024));
    }
    let parsed: RawContract = serde_json::from_value(raw.clone())
        .map_err(|e| format!("契约字段不合法（字段名区分大小写，未知字段会被拒绝）：{e}"))?;
    if parsed.protocol_version != PROTOCOL_VERSION {
        return Err(format!(
            "protocolVersion 是 {}，当前宿主只支持 {PROTOCOL_VERSION}",
            parsed.protocol_version
        ));
    }
    let raw_widget = parsed.widget.trim();
    if raw_widget != contribution_id && raw_widget != kind {
        return Err(format!(
            "契约 widget「{raw_widget}」需与 contributes.widgets[].id「{contribution_id}」一致"
        ));
    }
    let title = parsed.title.trim();
    if title.is_empty() || title.chars().count() > 40 {
        return Err("契约 title 长度需在 1–40 之间".to_string());
    }
    let description = parsed.description.trim();
    if description.is_empty() || description.chars().count() > 160 {
        return Err("契约 description 长度需在 1–160 之间".to_string());
    }
    let ai_context = parsed
        .ai_context
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| v.chars().take(160).collect::<String>());
    if !parsed.state_schema.is_object() {
        return Err("契约 stateSchema 必须是 JSON 对象".to_string());
    }
    let schema_text = serde_json::to_string(&parsed.state_schema).unwrap_or_default();
    if schema_text.len() > MAX_CONTRACT_BYTES {
        return Err(format!(
            "stateSchema 超过 {} KB 上限",
            MAX_CONTRACT_BYTES / 1024
        ));
    }
    if parsed.actions.len() > 16 {
        return Err("契约 actions 最多 16 个".to_string());
    }
    let mut actions = Vec::new();
    let mut action_names = HashSet::new();
    for item in parsed.actions {
        let name = item.name.trim();
        if !valid_action_name(name) {
            return Err(format!(
                "动作名「{name}」不合法（小写字母开头，小写字母 / 数字 / _，2–32 字符）"
            ));
        }
        if !action_names.insert(name.to_string()) {
            return Err(format!("动作名「{name}」重复"));
        }
        if item.title.trim().is_empty() || item.title.chars().count() > 40 {
            return Err(format!("动作「{name}」的 title 长度需在 1–40 之间"));
        }
        if item.description.chars().count() > 160 {
            return Err(format!("动作「{name}」的 description 超过 160 字"));
        }
        if !matches!(item.tier.as_str(), "read" | "write" | "external") {
            return Err(format!(
                "动作「{name}」的 tier「{}」不受支持（read / write / external）",
                item.tier
            ));
        }
        if !item.input.is_object() {
            return Err(format!("动作「{name}」的 input 必须是 JSON Schema 对象"));
        }
        let input_text = serde_json::to_string(&item.input).unwrap_or_default();
        if input_text.len() > MAX_ACTION_SCHEMA_BYTES {
            return Err(format!(
                "动作「{name}」的 input schema 超过 {} KB 上限",
                MAX_ACTION_SCHEMA_BYTES / 1024
            ));
        }
        actions.push(WidgetActionInfo {
            name: name.to_string(),
            title: item.title.trim().to_string(),
            description: item.description.trim().to_string(),
            tier: item.tier,
            dangerous: item.dangerous,
            input: item.input,
        });
    }
    if parsed.events.len() > 8 {
        return Err("契约 events 最多 8 个".to_string());
    }
    let mut events = Vec::new();
    let mut event_names = HashSet::new();
    for item in parsed.events {
        let name = item.name.trim();
        if !valid_action_name(name) {
            return Err(format!(
                "事件名「{name}」不合法（小写字母开头，小写字母 / 数字 / _，2–32 字符）"
            ));
        }
        if !event_names.insert(name.to_string()) {
            return Err(format!("事件名「{name}」重复"));
        }
        if item.description.chars().count() > 160 {
            return Err(format!("事件「{name}」的 description 超过 160 字"));
        }
        events.push(WidgetEventInfo {
            name: name.to_string(),
            description: item.description.trim().to_string(),
        });
    }
    let title = if title.is_empty() {
        fallback_title.to_string()
    } else {
        title.to_string()
    };
    Ok(WidgetContract {
        widget: kind.to_string(),
        title,
        description: description.to_string(),
        protocol_version: PROTOCOL_VERSION,
        state_external: parsed.state_external,
        state_schema: parsed.state_schema,
        actions,
        events,
        ai_exposed: parsed.ai_exposed,
        ai_context,
    })
}

/// 已启用扩展里贡献的小工具（按安装顺序）
fn installed_extension_widgets() -> Vec<(
    String,
    String,
    std::path::PathBuf,
    crate::extensions::WidgetContribution,
)> {
    let Ok(conn) = crate::store::lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn
        .prepare("SELECT id, manifest, dir FROM extensions WHERE enabled = 1 AND source <> 'petwidget' ORDER BY rowid")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (ext_id, manifest_json, dir) in rows.flatten() {
        let Ok(manifest) = serde_json::from_str::<crate::extensions::Manifest>(&manifest_json)
        else {
            continue;
        };
        for widget in manifest.contributes.widgets.clone() {
            out.push((
                ext_id.clone(),
                manifest.name.clone(),
                std::path::PathBuf::from(dir.clone()),
                widget,
            ));
        }
    }
    out
}

/// 读取某个贡献声明的契约原始 JSON（内联对象或包内 `.json` 文件）
fn declared_contract_value(
    widget: &crate::extensions::WidgetContribution,
    dir: &std::path::Path,
) -> Result<Option<Value>, String> {
    match &widget.contract {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(_)) => Ok(Some(widget.contract.clone().unwrap())),
        Some(Value::String(path)) => {
            let text = crate::ai_tools::read_package_text(dir, path.trim())?;
            if text.len() > MAX_CONTRACT_BYTES {
                return Err(format!(
                    "契约文件超过 {} KB 上限",
                    MAX_CONTRACT_BYTES / 1024
                ));
            }
            let value: Value =
                serde_json::from_str(&text).map_err(|e| format!("契约文件解析失败：{e}"))?;
            if !value.is_object() {
                return Err("契约文件必须是 JSON 对象".to_string());
            }
            Ok(Some(value))
        }
        Some(_) => Err("contributes.widgets[].contract 只能是对象或包内 .json 路径".to_string()),
    }
}

/// 契约校验入口（安装期 `validate_manifest` 用）：返回规范化契约或错误列表
pub fn validate_declared_contract(
    value: &Value,
    contribution_id: &str,
    kind: &str,
    contribution_title: &str,
) -> Result<WidgetContract, String> {
    parse_extension_contract(value, contribution_id, kind, contribution_title)
}

#[derive(Debug, Clone)]
enum WidgetDriver {
    /// 内置小工具（状态与动作由本模块实现）
    Builtin(String),
    /// 声明式扩展小工具（`builtin.<base>`，复用内置实现，数据读写实例 config）
    Declarative(String),
    /// 脚本小工具（经 `widget:rpc` 事件转发给脚本 Worker 的 `bridge.widget.*`）
    Script { ext_id: String, widget_id: String },
}

fn split_contributed_kind(kind: &str) -> Option<(&str, &str)> {
    let rest = kind.strip_prefix("contrib:")?;
    let (ext_id, widget_id) = rest.split_once(':')?;
    if ext_id.is_empty() || widget_id.is_empty() || widget_id.contains(':') {
        return None;
    }
    Some((ext_id, widget_id))
}

/// 完整种类 id 是否形如内置或扩展贡献种类（用于开关列表校验，不查库）
fn looks_like_widget_kind(kind: &str) -> bool {
    if contract_for(kind).is_some() {
        return true;
    }
    match split_contributed_kind(kind) {
        Some((ext_id, widget_id)) => {
            crate::extensions::validate_id(ext_id).is_ok()
                && !widget_id.is_empty()
                && widget_id.len() <= 40
                && widget_id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        }
        None => false,
    }
}

/// 查找扩展贡献的小工具及其契约
fn extension_widget(
    kind: &str,
) -> Option<(
    String,
    String,
    std::path::PathBuf,
    crate::extensions::WidgetContribution,
)> {
    let (ext_id, widget_id) = split_contributed_kind(kind)?;
    installed_extension_widgets()
        .into_iter()
        .find(|(eid, _, _, w)| eid == ext_id && w.id == widget_id)
}

/// 解析任意种类的契约与执行驱动（内置 / 声明式扩展 / 脚本扩展）
fn resolve_widget(kind: &str) -> Option<(WidgetContract, WidgetDriver)> {
    let kind = kind.trim();
    if let Some(contract) = contract_for(kind) {
        return Some((contract, WidgetDriver::Builtin(kind.to_string())));
    }
    let (_, _, dir, widget) = extension_widget(kind)?;
    let raw = declared_contract_value(&widget, &dir).ok().flatten();
    if let Some(base) = widget.kind.strip_prefix("builtin.") {
        let base_contract = contract_for(base)?;
        let mut contract = base_contract;
        contract.widget = kind.to_string();
        contract.title = widget.title.clone();
        contract.ai_exposed = false;
        if let Some(value) = raw {
            let parsed = parse_extension_contract(&value, &widget.id, kind, &widget.title).ok()?;
            // 声明式小工具的状态 / 动作沿用宿主内置实现，只允许覆盖展示与导出元数据
            contract.description = parsed.description;
            contract.ai_exposed = parsed.ai_exposed;
            contract.ai_context = parsed.ai_context;
        } else {
            contract.description = format!("来自扩展「{}」的声明式小工具", widget.title);
        }
        return Some((contract, WidgetDriver::Declarative(base.to_string())));
    }
    if widget.kind == "script" {
        let value = raw?;
        let contract = parse_extension_contract(&value, &widget.id, kind, &widget.title).ok()?;
        let (ext_id, widget_id) = split_contributed_kind(kind)?;
        return Some((
            contract,
            WidgetDriver::Script {
                ext_id: ext_id.to_string(),
                widget_id: widget_id.to_string(),
            },
        ));
    }
    None
}

/// 是否向 AI 目录注入小工具状态摘要（P2，默认关闭）
pub fn context_summary_enabled() -> bool {
    matches!(crate::store::kv_get(CONTEXT_SUMMARY_KEY), Ok(Some(v)) if v == "1")
}

pub fn set_context_summary(enabled: bool) -> Result<bool, String> {
    crate::store::kv_set(CONTEXT_SUMMARY_KEY, if enabled { "1" } else { "0" })
        .map_err(|e| format!("保存设置失败：{e}"))?;
    Ok(enabled)
}

fn action_briefs(contract: &WidgetContract) -> Vec<WidgetAiActionBrief> {
    contract
        .actions
        .iter()
        .map(|item| WidgetAiActionBrief {
            name: item.name.clone(),
            title: item.title.clone(),
            tier: item.tier.clone(),
            dangerous: item.dangerous,
        })
        .collect()
}

/* -------------------------------------------------------------------------- */
/* 导出开关（主库 kv）                                                         */
/* -------------------------------------------------------------------------- */

/// 被关闭 AI 能力的小工具类型列表
pub fn ai_disabled_widgets() -> Vec<String> {
    let raw = match crate::store::kv_get(AI_DISABLED_KEY) {
        Ok(Some(value)) => value,
        _ => return Vec::new(),
    };
    let parsed: Option<Vec<String>> = serde_json::from_str(&raw).ok();
    let mut out: Vec<String> = Vec::new();
    for name in parsed.unwrap_or_default() {
        let name = name.trim();
        if looks_like_widget_kind(name) && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    out
}

pub fn is_ai_enabled(widget: &str) -> bool {
    !ai_disabled_widgets().iter().any(|n| n == widget)
}

/* -------------------------------------------------------------------------- */
/* 目录 / 状态 / 动作（Rust 侧实现）                                           */
/* -------------------------------------------------------------------------- */

fn config_map(raw: &str) -> Map<String, Value> {
    serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn write_config_patch<R: Runtime>(
    app: &AppHandle<R>,
    inst: &WidgetInstance,
    patch: &Map<String, Value>,
) -> Result<(), String> {
    let mut map = config_map(&inst.config);
    for (key, value) in patch {
        map.insert(key.clone(), value.clone());
    }
    let text = serde_json::to_string(&Value::Object(map))
        .map_err(|e| format!("保存小工具配置失败：{e}"))?;
    widgets::set_config(&inst.id, &text)?;
    crate::commands::widgets::broadcast_changed(app);
    Ok(())
}

/// 列出已向 AI 导出的小工具实例（只列当前桌面上存在的实例）
pub fn list_ai_instances() -> Result<Vec<WidgetAiInstance>, String> {
    let disabled = ai_disabled_widgets();
    let mut out = Vec::new();
    for inst in widgets::list()? {
        if disabled.iter().any(|n| n == &inst.kind) {
            continue;
        }
        let Some((contract, _)) = resolve_widget(&inst.kind) else {
            continue;
        };
        if !contract.ai_exposed {
            continue;
        }
        out.push(WidgetAiInstance {
            instance_id: inst.id.clone(),
            widget: inst.kind.clone(),
            title: inst.title.clone(),
            visible: inst.visible,
            state_external: contract.state_external,
            actions: action_briefs(&contract),
            context: None,
        });
    }
    Ok(out)
}

fn clip_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// 给单个实例算一条简短状态摘要（P2；联网类跳过，脚本 RPC 失败则跳过）
fn context_summary_for<R: Runtime>(
    app: &AppHandle<R>,
    contract: &WidgetContract,
    driver: &WidgetDriver,
    inst: &WidgetInstance,
) -> Option<String> {
    if contract.state_external {
        return None;
    }
    let text = match driver {
        WidgetDriver::Builtin(base) | WidgetDriver::Declarative(base) => match base.as_str() {
            "todo" => {
                let map = config_map(&inst.config);
                let items = todo_items_from_config(&map);
                let (total, open) = todo_counts(&items);
                format!("待办 {total} 项，{open} 项未完成")
            }
            "pomodoro" => {
                let map = config_map(&inst.config);
                let mut conf = pomodoro_conf(&map);
                normalize_pomodoro(&mut conf, crate::localtime::now_ms());
                let total = pomodoro_total_sec(&conf);
                let remaining = conf
                    .ends_at
                    .map(|end| ((end - crate::localtime::now_ms()).max(0) as u32).div_ceil(1000))
                    .unwrap_or(if conf.mode == "work" {
                        conf.work_min * 60
                    } else {
                        conf.break_min * 60
                    })
                    .min(total);
                let label = if conf.mode == "work" {
                    "专注"
                } else {
                    "休息"
                };
                format!(
                    "{label} {}，剩余 {remaining} 秒",
                    if conf.running {
                        "进行中"
                    } else {
                        "已停止"
                    }
                )
            }
            "clock" => {
                let state = clock_state(inst);
                let time = state.get("time").and_then(Value::as_str).unwrap_or("");
                let weekday = state.get("weekday").and_then(Value::as_str).unwrap_or("");
                format!("本地时间 {time} {weekday}")
            }
            "sys" => match sys_state(app, inst) {
                Ok(state) => {
                    let cpu = state.get("cpu").and_then(Value::as_f64).unwrap_or(0.0);
                    let mem = state
                        .get("memoryPercent")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    format!("CPU {cpu:.0}% / 内存 {mem:.0}%")
                }
                Err(_) => return None,
            },
            "disk" => match disk_state(app, inst) {
                Ok(state) => {
                    let used = state.get("diskUsed").and_then(Value::as_f64).unwrap_or(0.0);
                    let total = state
                        .get("diskTotal")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    format!("磁盘已用 {used:.0} / {total:.0} GB")
                }
                Err(_) => return None,
            },
            _ => return None,
        },
        WidgetDriver::Script { ext_id, widget_id } => {
            let params = json!({ "widgetId": widget_id, "instanceId": inst.id });
            match script_widget_rpc(app, ext_id, widget_id, &inst.id, "state", None, &params) {
                Ok(value) => serde_json::to_string(&value).unwrap_or_default(),
                Err(_) => return None,
            }
        }
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    Some(clip_chars(&text, MAX_CONTEXT_SUMMARY_CHARS))
}

/// 列出已导出实例；`include_context` 为真时附带简短状态摘要（P2 可选注入）
pub fn list_ai_instances_with_context<R: Runtime>(
    app: &AppHandle<R>,
    include_context: bool,
) -> Result<Vec<WidgetAiInstance>, String> {
    let disabled = ai_disabled_widgets();
    let mut out = Vec::new();
    for inst in widgets::list()? {
        if disabled.iter().any(|n| n == &inst.kind) {
            continue;
        }
        let Some((contract, driver)) = resolve_widget(&inst.kind) else {
            continue;
        };
        if !contract.ai_exposed {
            continue;
        }
        let context = if include_context {
            context_summary_for(app, &contract, &driver, &inst)
                .or_else(|| contract.ai_context.clone())
        } else {
            None
        };
        out.push(WidgetAiInstance {
            instance_id: inst.id.clone(),
            widget: inst.kind.clone(),
            title: inst.title.clone(),
            visible: inst.visible,
            state_external: contract.state_external,
            actions: action_briefs(&contract),
            context,
        });
    }
    Ok(out)
}

/// 查看某个小工具的契约（参数说明）；用户关闭 AI 能力时按关闭拒绝
pub fn describe_contract(widget: &str) -> Result<WidgetContract, String> {
    let widget = widget.trim();
    let contract = resolve_contract(widget)?.0;
    Ok(contract)
}

fn resolve_contract(widget: &str) -> Result<(WidgetContract, WidgetDriver), String> {
    let widget = widget.trim();
    let (contract, driver) = resolve_widget(widget)
        .ok_or_else(|| format!("没有名为「{widget}」的可调用小工具（可用 list_widgets 查看）"))?;
    if !contract.ai_exposed {
        return Err(format!("小工具「{}」未向 AI 导出能力", contract.title));
    }
    if !is_ai_enabled(widget) {
        return Err(format!(
            "小工具「{}」的 AI 能力已在「设置 → 小工具」中关闭",
            contract.title
        ));
    }
    Ok((contract, driver))
}

/// 解析目标实例：省略 instanceId 时，唯一实例直接用；多个实例必须显式指定
fn resolve_instance(
    widget: &str,
    instance_id: Option<&str>,
) -> Result<(WidgetContract, WidgetDriver, WidgetInstance), String> {
    let (contract, driver) = resolve_contract(widget)?;
    let mut matches: Vec<WidgetInstance> = widgets::list()?
        .into_iter()
        .filter(|inst| inst.kind == contract.widget)
        .collect();
    if let Some(id) = instance_id.map(str::trim).filter(|value| !value.is_empty()) {
        let Some(found) = matches.iter().position(|inst| inst.id == id) else {
            return Err(format!(
                "找不到小工具实例「{id}」（可用 list_widgets 查看当前桌面上的实例）"
            ));
        };
        return Ok((contract, driver, matches.remove(found)));
    }
    match matches.len() {
        0 => Err(format!(
            "当前桌面上没有「{}」小工具实例，请先在桌面小工具库添加一个",
            contract.title
        )),
        1 => Ok((contract, driver, matches.remove(0))),
        _ => {
            let ids: Vec<String> = matches
                .iter()
                .map(|inst| format!("{}（{}）", inst.id, inst.title))
                .collect();
            Err(format!(
                "桌面上有多个「{}」实例，请用 instanceId 指定其中之一：{}",
                contract.title,
                ids.join("、")
            ))
        }
    }
}

/// 解析目标实例（不要求 AI 导出开关；扩展间 `bridge.widget.call` 用）
fn resolve_instance_for_extension(
    widget: &str,
    instance_id: Option<&str>,
) -> Result<(WidgetContract, WidgetDriver, WidgetInstance), String> {
    let widget = widget.trim();
    let (contract, driver) =
        resolve_widget(widget).ok_or_else(|| format!("没有名为「{widget}」的可调用小工具"))?;
    let mut matches: Vec<WidgetInstance> = widgets::list()?
        .into_iter()
        .filter(|inst| inst.kind == contract.widget)
        .collect();
    if let Some(id) = instance_id.map(str::trim).filter(|value| !value.is_empty()) {
        let Some(found) = matches.iter().position(|inst| inst.id == id) else {
            return Err(format!("找不到小工具实例「{id}」"));
        };
        return Ok((contract, driver, matches.remove(found)));
    }
    match matches.len() {
        0 => Err(format!("当前桌面上没有「{}」小工具实例", contract.title)),
        1 => Ok((contract, driver, matches.remove(0))),
        _ => {
            let ids: Vec<String> = matches
                .iter()
                .map(|inst| format!("{}（{}）", inst.id, inst.title))
                .collect();
            Err(format!(
                "桌面上有多个「{}」实例，请用 instanceId 指定其中之一：{}",
                contract.title,
                ids.join("、")
            ))
        }
    }
}

/// `widget_read` 的预检（不读数据、不联网）
pub fn describe_read(widget: &str, instance_id: Option<&str>) -> Result<WidgetReadMeta, String> {
    let (contract, _driver, inst) = resolve_instance(widget, instance_id)?;
    Ok(WidgetReadMeta {
        widget_title: contract.title,
        instance_title: inst.title,
        instance_id: inst.id,
        state_external: contract.state_external,
    })
}

/// `widget_call` 的预检（校验动作存在、解析实例与 tier）
pub fn describe_call(
    widget: &str,
    instance_id: Option<&str>,
    action: &str,
) -> Result<WidgetCallMeta, String> {
    let (contract, _driver, inst) = resolve_instance(widget, instance_id)?;
    let action = action.trim();
    let Some(spec) = contract.actions.iter().find(|item| item.name == action) else {
        let names: Vec<&str> = contract
            .actions
            .iter()
            .map(|item| item.name.as_str())
            .collect();
        return Err(format!(
            "小工具「{}」没有名为「{action}」的动作（可用：{}）",
            contract.title,
            if names.is_empty() {
                "无".to_string()
            } else {
                names.join(" / ")
            }
        ));
    };
    Ok(WidgetCallMeta {
        widget: contract.widget.clone(),
        widget_title: contract.title.clone(),
        instance_id: inst.id.clone(),
        instance_title: inst.title.clone(),
        action: action.to_string(),
        action_title: spec.title.clone(),
        tier: spec.tier.clone(),
        dangerous: spec.dangerous,
    })
}

/// 读取状态的核心（按驱动分派；内置 / 声明式复用同一套实现，脚本走 RPC）
fn read_state_for<R: Runtime>(
    app: &AppHandle<R>,
    contract: &WidgetContract,
    driver: &WidgetDriver,
    inst: &WidgetInstance,
    offline: bool,
) -> Result<Value, String> {
    if contract.state_external && offline {
        return Err(
            "当前为完全离线模式（本地模型），联网类小工具的状态读取已禁用（如天气）".to_string(),
        );
    }
    match driver {
        WidgetDriver::Builtin(base) | WidgetDriver::Declarative(base) => match base.as_str() {
            "clock" => Ok(clock_state(inst)),
            "sys" => sys_state(app, inst),
            "disk" => disk_state(app, inst),
            "weather" => weather_state(inst, offline),
            "todo" => Ok(todo_state(inst)),
            "pomodoro" => pomodoro_state(app, inst),
            other => Err(format!("小工具「{other}」暂不支持状态读取")),
        },
        WidgetDriver::Script { ext_id, widget_id } => {
            let args = json!({ "widgetId": widget_id, "instanceId": inst.id });
            let value = script_widget_rpc(app, ext_id, widget_id, &inst.id, "state", None, &args)?;
            if !value.is_object() {
                return Err("脚本小工具的 state 处理器必须返回 JSON 对象".to_string());
            }
            Ok(value)
        }
    }
}

/// 读取小工具实例的当前状态（返回紧凑 JSON 文本）
pub fn read_state<R: Runtime>(
    app: &AppHandle<R>,
    widget: &str,
    instance_id: Option<&str>,
    offline: bool,
) -> Result<String, String> {
    let (contract, driver, inst) = resolve_instance(widget, instance_id)?;
    let value = read_state_for(app, &contract, &driver, &inst, offline)?;
    serde_json::to_string(&value).map_err(|e| format!("序列化小工具状态失败：{e}"))
}

/// 执行动作的核心（按驱动分派）
fn call_action_for<R: Runtime>(
    app: &AppHandle<R>,
    driver: &WidgetDriver,
    inst: &WidgetInstance,
    action: &str,
    args: &Value,
    offline: bool,
) -> Result<Value, String> {
    let obj = match args {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => return Err("动作参数 args 必须是 JSON 对象".to_string()),
    };
    match driver {
        WidgetDriver::Builtin(base) | WidgetDriver::Declarative(base) => match base.as_str() {
            "todo" => todo_action(app, inst, action, &obj),
            "pomodoro" => pomodoro_action(app, inst, action, &obj),
            "weather" => match action {
                "set_city" => {
                    let city = args_str(&obj, "city", "城市名")?;
                    let city = city.trim();
                    if city.is_empty() {
                        return Err("city 不能为空".to_string());
                    }
                    if city.chars().count() > MAX_CITY_CHARS {
                        return Err(format!("城市名过长（上限 {MAX_CITY_CHARS} 字）"));
                    }
                    let mut patch = Map::new();
                    patch.insert("city".into(), json!(city));
                    write_config_patch(app, inst, &patch)?;
                    let _ = offline;
                    Ok(json!({
                        "widget": inst.kind,
                        "instanceId": inst.id,
                        "city": city,
                        "saved": true,
                        "note": "城市已保存；下次读取状态时按新城市查询天气"
                    }))
                }
                other => Err(format!("天气小工具不支持动作「{other}」")),
            },
            other => Err(format!("小工具「{other}」暂不支持执行动作")),
        },
        WidgetDriver::Script { ext_id, widget_id } => {
            let rpc_args = json!({
                "widgetId": widget_id,
                "instanceId": inst.id,
                "action": action,
                "args": Value::Object(obj),
            });
            let value = script_widget_rpc(
                app,
                ext_id,
                widget_id,
                &inst.id,
                "action",
                Some(action),
                &rpc_args,
            )?;
            Ok(value)
        }
    }
}

fn find_action_spec<'a>(
    contract: &'a WidgetContract,
    action: &str,
) -> Result<&'a WidgetActionInfo, String> {
    contract
        .actions
        .iter()
        .find(|item| item.name == action)
        .ok_or_else(|| {
            let names: Vec<&str> = contract
                .actions
                .iter()
                .map(|item| item.name.as_str())
                .collect();
            format!(
                "小工具「{}」没有名为「{action}」的动作（可用：{}）",
                contract.title,
                if names.is_empty() {
                    "无".to_string()
                } else {
                    names.join(" / ")
                }
            )
        })
}

/// 执行小工具动作（返回紧凑 JSON 文本；供 AI 工具 `widget_call`）
pub fn call_action<R: Runtime>(
    app: &AppHandle<R>,
    widget: &str,
    instance_id: Option<&str>,
    action: &str,
    args: &Value,
    offline: bool,
) -> Result<String, String> {
    let (contract, driver, inst) = resolve_instance(widget, instance_id)?;
    let action = action.trim();
    find_action_spec(&contract, action)?;
    let value = call_action_for(app, &driver, &inst, action, args, offline)?;
    serde_json::to_string(&value).map_err(|e| format!("序列化动作结果失败：{e}"))
}

/// 扩展间受控调用（`bridge.widget.call`）：不要求 AI 导出开关，但仍按契约校验动作与实例
pub fn call_action_for_extension<R: Runtime>(
    app: &AppHandle<R>,
    widget: &str,
    instance_id: Option<&str>,
    action: &str,
    args: &Value,
    offline: bool,
) -> Result<String, String> {
    let (contract, driver, inst) = resolve_instance_for_extension(widget, instance_id)?;
    let action = action.trim();
    let spec = find_action_spec(&contract, action)?;
    if spec.tier == "external" && offline {
        return Err("当前为完全离线模式，不能调用联网类小工具动作".to_string());
    }
    let value = call_action_for(app, &driver, &inst, action, args, offline)?;
    serde_json::to_string(&value).map_err(|e| format!("序列化动作结果失败：{e}"))
}

/// 校验扩展脚本小工具要发送的事件（必须在契约 `events[]` 中声明、载荷 ≤ 1 KB）；
/// 返回带命名空间的事件名 `widget:<扩展id>:<贡献id>:<事件>`（任务事件触发器按完整名匹配）
pub fn widget_event_name(
    ext_id: &str,
    manifest: &crate::extensions::Manifest,
    widget_id: &str,
    event: &str,
    payload: &Value,
) -> Result<String, String> {
    let widget = manifest
        .contributes
        .widgets
        .iter()
        .find(|w| w.id == widget_id && w.kind == "script")
        .ok_or_else(|| format!("扩展没有声明脚本小工具「{widget_id}」"))?;
    let kind = widgets::contributed_kind(ext_id, &widget.id);
    let (contract, _) =
        resolve_widget(&kind).ok_or_else(|| format!("小工具「{widget_id}」没有可用的能力契约"))?;
    if !contract.events.iter().any(|item| item.name == event) {
        return Err(format!("事件「{event}」未在小工具契约的 events[] 中声明"));
    }
    let text = serde_json::to_string(payload).unwrap_or_default();
    if text.len() > 1024 {
        return Err("事件载荷超过 1 KB 上限".to_string());
    }
    Ok(format!("widget:{ext_id}:{widget_id}:{event}"))
}

/* -------------------------------------------------------------------------- */
/* 各小工具状态与动作                                                          */
/* -------------------------------------------------------------------------- */

fn base_state(widget: &str, inst: &WidgetInstance) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("widget".into(), json!(widget));
    map.insert("instanceId".into(), json!(inst.id));
    map.insert("title".into(), json!(inst.title));
    map
}

fn clock_state(inst: &WidgetInstance) -> Value {
    let now = crate::localtime::now_ms();
    let offset = crate::localtime::local_offset_minutes(now);
    let (year, month, day, hour, minute) = crate::localtime::local_parts(now);
    let local = crate::localtime::local_as_utc_ms(now);
    let second = (local.rem_euclid(60_000) / 1_000) as u32;
    let days = local.div_euclid(crate::localtime::DAY_MS);
    let weekday_num = (days + 4).rem_euclid(7) as usize;
    let weekday = [
        "星期日",
        "星期一",
        "星期二",
        "星期三",
        "星期四",
        "星期五",
        "星期六",
    ][weekday_num];
    let mut map = base_state("clock", inst);
    map.insert("now".into(), json!(now));
    map.insert(
        "date".into(),
        json!(format!("{year:04}-{month:02}-{day:02}")),
    );
    map.insert(
        "time".into(),
        json!(format!("{hour:02}:{minute:02}:{second:02}")),
    );
    map.insert("weekday".into(), json!(weekday));
    map.insert("timezoneOffsetMinutes".into(), json!(offset));
    Value::Object(map)
}

fn sample_stats<R: Runtime>(app: &AppHandle<R>) -> Result<crate::sysinfo::SysStats, String> {
    Ok(crate::commands::sys::sys_stats(app.clone()))
}

fn sys_state<R: Runtime>(app: &AppHandle<R>, inst: &WidgetInstance) -> Result<Value, String> {
    let stats = sample_stats(app)?;
    let percent = if stats.memory_total > 0 {
        Some((stats.memory_used as f64 / stats.memory_total as f64 * 1000.0).round() / 10.0)
    } else {
        None
    };
    let mut map = base_state("sys", inst);
    map.insert("cpu".into(), json!(stats.cpu));
    map.insert("cpuPower".into(), json!(stats.cpu_power));
    map.insert("memoryUsed".into(), json!(stats.memory_used));
    map.insert("memoryTotal".into(), json!(stats.memory_total));
    map.insert("memoryPercent".into(), json!(percent));
    map.insert("gpu".into(), json!(stats.gpu));
    map.insert("gpuPower".into(), json!(stats.gpu_power));
    map.insert("batteryPercent".into(), json!(stats.battery_percent));
    map.insert("onAc".into(), json!(stats.on_ac));
    map.insert("batterySeconds".into(), json!(stats.battery_seconds));
    Ok(Value::Object(map))
}

fn disk_state<R: Runtime>(app: &AppHandle<R>, inst: &WidgetInstance) -> Result<Value, String> {
    let stats = sample_stats(app)?;
    let mut map = base_state("disk", inst);
    map.insert("disks".into(), json!(stats.disks));
    map.insert("diskUsed".into(), json!(stats.disk_used));
    map.insert("diskTotal".into(), json!(stats.disk_total));
    Ok(Value::Object(map))
}

fn weather_city(inst: &WidgetInstance) -> String {
    let map = config_map(&inst.config);
    let city = map
        .get("city")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("北京");
    city.chars().take(MAX_CITY_CHARS).collect()
}

fn weather_state(inst: &WidgetInstance, offline: bool) -> Result<Value, String> {
    if offline {
        return Err(
            "当前为完全离线模式（本地模型），联网类小工具的状态读取已禁用（如天气）".to_string(),
        );
    }
    let city = weather_city(inst);
    let now = crate::commands::weather::fetch_weather(&city)?;
    let mut value = serde_json::to_value(&now).map_err(|e| format!("序列化天气数据失败：{e}"))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("widget".into(), json!("weather"));
        obj.insert("instanceId".into(), json!(inst.id));
        obj.insert("title".into(), json!(inst.title));
    }
    Ok(value)
}

/* ---------------------------------- 待办 ---------------------------------- */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TodoItem {
    pub id: String,
    pub text: String,
    pub done: bool,
}

/// 解析实例 config 里的待办列表（容错：跳过非法项；最多 100 条）
pub fn todo_items_from_config(map: &Map<String, Value>) -> Vec<TodoItem> {
    let mut out: Vec<TodoItem> = Vec::new();
    let Some(items) = map.get("items").and_then(|v| v.as_array()) else {
        return out;
    };
    for item in items {
        if out.len() >= MAX_TODO_ITEMS {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(text) = obj.get("text").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("todo-{}", out.len() + 1));
        if out.iter().any(|existing| existing.id == id) {
            continue;
        }
        let done = obj.get("done").and_then(|v| v.as_bool()).unwrap_or(false);
        out.push(TodoItem {
            id,
            text: text.chars().take(MAX_TODO_TEXT_CHARS).collect(),
            done,
        });
    }
    out
}

fn todo_counts(items: &[TodoItem]) -> (usize, usize) {
    let open = items.iter().filter(|item| !item.done).count();
    (items.len(), open)
}

fn todo_state_with_items(inst: &WidgetInstance, items: &[TodoItem]) -> Value {
    let (total, open) = todo_counts(items);
    let mut map = base_state("todo", inst);
    map.insert("items".into(), json!(items));
    map.insert("total".into(), json!(total));
    map.insert("open".into(), json!(open));
    map.insert("done".into(), json!(total - open));
    Value::Object(map)
}

fn todo_state(inst: &WidgetInstance) -> Value {
    let items = todo_items_from_config(&config_map(&inst.config));
    todo_state_with_items(inst, &items)
}

fn next_todo_id() -> String {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    format!("{:x}-{seq}", crate::localtime::now_ms())
}

fn save_todo<R: Runtime>(
    app: &AppHandle<R>,
    inst: &WidgetInstance,
    items: &[TodoItem],
) -> Result<(), String> {
    let mut patch = Map::new();
    patch.insert("items".into(), json!(items));
    write_config_patch(app, inst, &patch)
}

/// 纯函数：添加待办（供 `call_action` 与单测共用）
pub fn todo_add_item(
    items: &mut Vec<TodoItem>,
    raw_text: &str,
    new_id: &str,
) -> Result<TodoItem, String> {
    let text = raw_text.trim();
    if text.is_empty() {
        return Err("待办内容不能为空".to_string());
    }
    if text.chars().count() > MAX_TODO_TEXT_CHARS {
        return Err(format!("待办内容过长（上限 {MAX_TODO_TEXT_CHARS} 字）"));
    }
    if items.len() >= MAX_TODO_ITEMS {
        return Err(format!("待办数量已达上限（{MAX_TODO_ITEMS} 条），请先清理"));
    }
    let item = TodoItem {
        id: new_id.to_string(),
        text: text.to_string(),
        done: false,
    };
    items.push(item.clone());
    Ok(item)
}

fn todo_action<R: Runtime>(
    app: &AppHandle<R>,
    inst: &WidgetInstance,
    action: &str,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let mut items = todo_items_from_config(&config_map(&inst.config));
    let result = match action {
        "add" => {
            let text = args_str(args, "text", "待办内容")?;
            let item = todo_add_item(&mut items, text, &next_todo_id())?;
            save_todo(app, inst, &items)?;
            let (total, open) = todo_counts(&items);
            json!({ "added": item, "total": total, "open": open })
        }
        "toggle" => {
            let id = args_str(args, "id", "待办 id")?.trim();
            if id.is_empty() {
                return Err("id 不能为空".to_string());
            }
            let Some(target) = items.iter_mut().find(|item| item.id == id) else {
                return Err(format!(
                    "待办里没有 id 为「{id}」的条目（可先读取状态查看 items[].id）"
                ));
            };
            target.done = !target.done;
            let updated = target.clone();
            save_todo(app, inst, &items)?;
            let (total, open) = todo_counts(&items);
            json!({ "item": updated, "total": total, "open": open })
        }
        "remove" => {
            let id = args_str(args, "id", "待办 id")?.trim();
            if id.is_empty() {
                return Err("id 不能为空".to_string());
            }
            let Some(pos) = items.iter().position(|item| item.id == id) else {
                return Err(format!(
                    "待办里没有 id 为「{id}」的条目（可先读取状态查看 items[].id）"
                ));
            };
            let removed = items.remove(pos);
            save_todo(app, inst, &items)?;
            let (total, open) = todo_counts(&items);
            json!({ "removed": removed, "total": total, "open": open })
        }
        "clear_done" => {
            let before = items.len();
            items.retain(|item| !item.done);
            let removed = before - items.len();
            save_todo(app, inst, &items)?;
            let (total, open) = todo_counts(&items);
            json!({ "removed": removed, "total": total, "open": open })
        }
        "clear" => {
            let removed = items.len();
            items.clear();
            save_todo(app, inst, &items)?;
            json!({ "removed": removed, "total": 0, "open": 0 })
        }
        other => return Err(format!("待办小工具不支持动作「{other}」")),
    };
    Ok(result)
}

/* ---------------------------------- 番茄钟 -------------------------------- */

#[derive(Debug, Clone, PartialEq)]
pub struct PomodoroConf {
    pub work_min: u32,
    pub break_min: u32,
    pub mode: String,
    pub running: bool,
    pub ends_at: Option<i64>,
}

fn clamp_minutes(value: Option<&Value>, fallback: u32) -> u32 {
    let raw = value.and_then(|v| {
        v.as_u64().map(|n| n as i64).or_else(|| {
            v.as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.round() as i64)
        })
    });
    match raw {
        Some(n) => n.clamp(1, 180) as u32,
        None => fallback,
    }
}

pub fn pomodoro_conf(map: &Map<String, Value>) -> PomodoroConf {
    let mode = if map.get("mode").and_then(|v| v.as_str()) == Some("break") {
        "break".to_string()
    } else {
        "work".to_string()
    };
    let ends_at = map.get("endsAt").and_then(|v| {
        v.as_i64().or_else(|| {
            v.as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.round() as i64)
        })
    });
    let running = map
        .get("running")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        && ends_at.is_some();
    PomodoroConf {
        work_min: clamp_minutes(map.get("workMin"), 25),
        break_min: clamp_minutes(map.get("breakMin"), 5),
        mode,
        running,
        ends_at,
    }
}

fn pomodoro_total_sec(conf: &PomodoroConf) -> u32 {
    if conf.mode == "break" {
        conf.break_min * 60
    } else {
        conf.work_min * 60
    }
}

fn next_mode(mode: &str) -> &'static str {
    if mode == "break" {
        "work"
    } else {
        "break"
    }
}

/// 归一过期计时：运行中但已到点（或缺少 endsAt）→ 停止并切到下一阶段；返回是否有变化
pub fn normalize_pomodoro(conf: &mut PomodoroConf, now: i64) -> bool {
    if !conf.running {
        return false;
    }
    let expired = match conf.ends_at {
        Some(end) => end <= now,
        None => true,
    };
    if !expired {
        return false;
    }
    conf.mode = next_mode(&conf.mode).to_string();
    conf.running = false;
    conf.ends_at = None;
    true
}

fn pomodoro_state_value(inst: &WidgetInstance, conf: &PomodoroConf, now: i64) -> Value {
    let total_sec = pomodoro_total_sec(conf) as i64;
    let remaining_sec = if conf.running {
        match conf.ends_at {
            Some(end) if end > now => ((end - now + 999) / 1000).clamp(0, total_sec),
            _ => 0,
        }
    } else {
        total_sec
    };
    let mut map = base_state("pomodoro", inst);
    map.insert("mode".into(), json!(conf.mode));
    map.insert("running".into(), json!(conf.running));
    map.insert("remainingSec".into(), json!(remaining_sec));
    map.insert("totalSec".into(), json!(total_sec));
    map.insert("workMin".into(), json!(conf.work_min));
    map.insert("breakMin".into(), json!(conf.break_min));
    map.insert(
        "endsAt".into(),
        if conf.running {
            json!(conf.ends_at)
        } else {
            Value::Null
        },
    );
    Value::Object(map)
}

fn pomodoro_state<R: Runtime>(app: &AppHandle<R>, inst: &WidgetInstance) -> Result<Value, String> {
    let mut conf = pomodoro_conf(&config_map(&inst.config));
    let now = crate::localtime::now_ms();
    if normalize_pomodoro(&mut conf, now) {
        let mut patch = Map::new();
        patch.insert("mode".into(), json!(conf.mode));
        patch.insert("running".into(), json!(false));
        patch.insert("endsAt".into(), Value::Null);
        write_config_patch(app, inst, &patch)?;
    }
    Ok(pomodoro_state_value(inst, &conf, now))
}

fn pomodoro_action<R: Runtime>(
    app: &AppHandle<R>,
    inst: &WidgetInstance,
    action: &str,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let now = crate::localtime::now_ms();
    let mut conf = pomodoro_conf(&config_map(&inst.config));
    normalize_pomodoro(&mut conf, now);
    let mut patch = Map::new();
    match action {
        "start" => {
            if !conf.running {
                let total = pomodoro_total_sec(&conf) as i64;
                conf.running = true;
                conf.ends_at = Some(now + total * 1000);
                patch.insert("running".into(), json!(true));
                patch.insert("endsAt".into(), json!(now + total * 1000));
                patch.insert("mode".into(), json!(conf.mode));
            }
        }
        "stop" => {
            conf.running = false;
            conf.ends_at = None;
            patch.insert("running".into(), json!(false));
            patch.insert("endsAt".into(), Value::Null);
        }
        "set_mode" => {
            let mode = args_str(args, "mode", "阶段")?.trim();
            if mode != "work" && mode != "break" {
                return Err("mode 只能是 work（专注）或 break（休息）".to_string());
            }
            conf.mode = mode.to_string();
            conf.running = false;
            conf.ends_at = None;
            patch.insert("mode".into(), json!(mode));
            patch.insert("running".into(), json!(false));
            patch.insert("endsAt".into(), Value::Null);
        }
        "set_durations" => {
            let work = args_opt_minutes(args, "workMin")?;
            let brk = args_opt_minutes(args, "breakMin")?;
            if work.is_none() && brk.is_none() {
                return Err("请至少提供 workMin 或 breakMin 之一（1–180 分钟）".to_string());
            }
            if let Some(value) = work {
                conf.work_min = value;
                patch.insert("workMin".into(), json!(value));
            }
            if let Some(value) = brk {
                conf.break_min = value;
                patch.insert("breakMin".into(), json!(value));
            }
            conf.running = false;
            conf.ends_at = None;
            patch.insert("running".into(), json!(false));
            patch.insert("endsAt".into(), Value::Null);
        }
        other => return Err(format!("番茄钟小工具不支持动作「{other}」")),
    }
    if !patch.is_empty() {
        write_config_patch(app, inst, &patch)?;
    }
    Ok(pomodoro_state_value(inst, &conf, now))
}

/* -------------------------------------------------------------------------- */
/* 参数解析辅助                                                                */
/* -------------------------------------------------------------------------- */

fn args_str<'a>(obj: &'a Map<String, Value>, key: &str, what: &str) -> Result<&'a str, String> {
    match obj.get(key) {
        Some(Value::String(text)) => Ok(text),
        Some(Value::Null) | None => Err(format!("缺少参数 {key}（{what}）")),
        Some(_) => Err(format!("参数 {key}（{what}）必须是字符串")),
    }
}

fn args_opt_minutes(obj: &Map<String, Value>, key: &str) -> Result<Option<u32>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(num)) => {
            let value = num.as_i64().or_else(|| {
                num.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.round() as i64)
            });
            match value {
                Some(n) if (1..=180).contains(&n) => Ok(Some(n as u32)),
                _ => Err(format!("{key} 需为 1–180 的整数分钟")),
            }
        }
        Some(_) => Err(format!("{key} 需为 1–180 的整数分钟")),
    }
}

/* -------------------------------------------------------------------------- */
/* 设置页总览 / 开关                                                           */
/* -------------------------------------------------------------------------- */

/// 所有向 AI 导出的小工具契约（内置 6 个 + 扩展显式声明 `aiExposed: true` 的贡献）
fn exposed_contracts() -> Vec<WidgetContract> {
    let mut out: Vec<WidgetContract> = builtin_contracts()
        .into_iter()
        .filter(|c| c.ai_exposed)
        .collect();
    let mut seen: HashSet<String> = out.iter().map(|c| c.widget.clone()).collect();
    for (ext_id, _, _, widget) in installed_extension_widgets() {
        let kind = widgets::contributed_kind(&ext_id, &widget.id);
        if seen.contains(&kind) {
            continue;
        }
        if let Some((contract, _)) = resolve_widget(&kind) {
            if contract.ai_exposed {
                seen.insert(kind);
                out.push(contract);
            }
        }
    }
    out
}

/// 设置页「AI 可调用的小工具」总览（内置 6 个 + 扩展导出的贡献）
pub fn ai_overview() -> Result<Vec<WidgetAiSetting>, String> {
    let disabled = ai_disabled_widgets();
    let instances = widgets::list()?;
    let mut out = Vec::new();
    for contract in exposed_contracts() {
        let count = instances
            .iter()
            .filter(|inst| inst.kind == contract.widget)
            .count() as u32;
        out.push(WidgetAiSetting {
            widget: contract.widget.clone(),
            title: contract.title.clone(),
            description: contract.description.clone(),
            enabled: !disabled.iter().any(|n| n == &contract.widget),
            instance_count: count,
            state_external: contract.state_external,
            actions: action_briefs(&contract),
        });
    }
    Ok(out)
}

/// 开关某个小工具类型的 AI 能力；返回最新总览
pub fn set_ai_enabled(widget: &str, enabled: bool) -> Result<Vec<WidgetAiSetting>, String> {
    let widget = widget.trim();
    let Some(contract) = exposed_contracts()
        .into_iter()
        .find(|item| item.widget == widget)
    else {
        return Err(format!("没有名为「{widget}」的可调用小工具"));
    };
    let mut disabled = ai_disabled_widgets();
    disabled.retain(|item| item != widget);
    if !enabled {
        disabled.push(widget.to_string());
    }
    let text = serde_json::to_string(&disabled).map_err(|e| format!("保存设置失败：{e}"))?;
    crate::store::kv_set(AI_DISABLED_KEY, &text).map_err(|e| format!("保存设置失败：{e}"))?;
    let _ = contract;
    ai_overview()
}

/* -------------------------------------------------------------------------- */
/* 单测                                                                        */
/* -------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_contracts_cover_six_widgets_with_valid_actions() {
        let list = builtin_contracts();
        assert_eq!(list.len(), 6);
        let names: Vec<&str> = list.iter().map(|c| c.widget.as_str()).collect();
        assert_eq!(
            names,
            vec!["todo", "pomodoro", "weather", "sys", "disk", "clock"]
        );
        for contract in &list {
            assert_eq!(contract.protocol_version, PROTOCOL_VERSION);
            assert!(contract.ai_exposed);
            assert!(
                contract.state_schema.is_object(),
                "{} 需要 state schema",
                contract.widget
            );
            let mut seen = std::collections::HashSet::new();
            for action in &contract.actions {
                assert!(
                    seen.insert(action.name.as_str()),
                    "{} 动作重名",
                    contract.widget
                );
                assert!(
                    matches!(action.tier.as_str(), "read" | "write" | "external"),
                    "{} 动作 {} tier 非法",
                    contract.widget,
                    action.name
                );
                assert!(
                    action.input.is_object(),
                    "动作 {} 缺 input schema",
                    action.name
                );
            }
        }
        let todo = contract_for("todo").unwrap();
        let names: Vec<&str> = todo.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in ["add", "toggle", "remove", "clear_done", "clear"] {
            assert!(names.contains(&expected), "待办缺少动作 {expected}");
        }
        assert!(
            todo.actions
                .iter()
                .find(|a| a.name == "clear")
                .unwrap()
                .dangerous
        );
        assert!(contract_for("weather").unwrap().state_external);
        assert!(contract_for("dock").is_none(), "坞暂不向 AI 导出");
    }

    #[test]
    fn todo_helpers_validate_and_mutate_items() {
        let mut items: Vec<TodoItem> = Vec::new();
        let added = todo_add_item(&mut items, "  买牛奶  ", "id-1").unwrap();
        assert_eq!(added.text, "买牛奶");
        assert!(!added.done);
        assert!(todo_add_item(&mut items, "   ", "id-2").is_err());
        assert!(todo_add_item(&mut items, &"长".repeat(MAX_TODO_TEXT_CHARS + 1), "id-2").is_err());

        let map = serde_json::from_value::<Map<String, Value>>(json!({
            "items": [
                { "id": "a", "text": "第一件", "done": false },
                { "id": "b", "text": "第二件", "done": true },
                { "id": "c", "text": "" },
                { "id": "d", "text": "重复 id", "done": false },
                { "id": "a", "text": "重复 id", "done": false }
            ]
        }))
        .unwrap();
        let parsed = todo_items_from_config(&map);
        assert_eq!(parsed.len(), 3, "跳过空文本与重复 id");
        assert_eq!(parsed[1].text, "第二件");
        assert!(parsed[1].done);
        assert_eq!(todo_counts(&parsed), (3, 2));

        // 上限 100
        let mut full: Vec<TodoItem> = (0..MAX_TODO_ITEMS)
            .map(|i| TodoItem {
                id: format!("i-{i}"),
                text: "x".into(),
                done: false,
            })
            .collect();
        assert!(todo_add_item(&mut full, "再来一条", "new").is_err());
    }

    #[test]
    fn pomodoro_conf_normalizes_and_computes_state() {
        let map = serde_json::from_value::<Map<String, Value>>(json!({
            "workMin": 999,
            "breakMin": 0,
            "mode": "break",
            "running": true,
            "endsAt": 1_699_999_940_000_i64
        }))
        .unwrap();
        let mut conf = pomodoro_conf(&map);
        assert_eq!(conf.work_min, 180, "夹到 1–180");
        assert_eq!(conf.break_min, 1);
        assert_eq!(conf.mode, "break");
        assert!(conf.running);
        assert!(normalize_pomodoro(&mut conf, 1_700_000_000_000));
        assert_eq!(conf.mode, "work", "休息到点后切到专注");
        assert!(!conf.running);
        assert!(conf.ends_at.is_none());
        assert!(
            !normalize_pomodoro(&mut conf, 1_700_000_000_000),
            "已停止不再变化"
        );

        let defaults = pomodoro_conf(&Map::new());
        assert_eq!((defaults.work_min, defaults.break_min), (25, 5));
        assert_eq!(defaults.mode, "work");
        assert!(!defaults.running);
        assert_eq!(pomodoro_total_sec(&defaults), 1500);

        let running = PomodoroConf {
            work_min: 25,
            break_min: 5,
            mode: "work".into(),
            running: true,
            ends_at: Some(1_000_000),
        };
        let inst = WidgetInstance {
            id: "widget-pomodoro-1".into(),
            kind: "pomodoro".into(),
            title: "番茄钟".into(),
            monitor: None,
            x: 0.0,
            y: 0.0,
            w: 200.0,
            h: 160.0,
            visible: true,
            z: 0,
            config: "{}".into(),
        };
        let state = pomodoro_state_value(&inst, &running, 985_000);
        assert_eq!(state["running"], true);
        assert_eq!(state["remainingSec"], 15, "剩余秒数向上取整");
        assert_eq!(state["totalSec"], 1500);
        assert_eq!(state["mode"], "work");
    }

    #[test]
    fn action_args_validation_is_strict() {
        let obj = serde_json::from_value::<Map<String, Value>>(json!({
            "text": "hi",
            "num": 3,
            "workMin": 30.0,
            "breakMin": 900
        }))
        .unwrap();
        assert_eq!(args_str(&obj, "text", "内容").unwrap(), "hi");
        assert!(args_str(&obj, "num", "数字").is_err());
        assert!(args_str(&obj, "missing", "缺失").is_err());
        assert_eq!(args_opt_minutes(&obj, "workMin").unwrap(), Some(30));
        assert!(args_opt_minutes(&obj, "breakMin").is_err(), "超过 180 拒绝");
        assert!(args_opt_minutes(&Map::new(), "workMin").unwrap().is_none());
    }

    #[test]
    fn ext_contract_validation_accepts_and_rejects() {
        let valid = json!({
            "protocolVersion": 1,
            "widget": "gauge",
            "title": "延迟表",
            "description": "显示本机网络延迟",
            "stateExternal": false,
            "aiExposed": true,
            "aiContext": "最近一次延迟读数",
            "stateSchema": { "type": "object", "properties": { "ms": { "type": "number" } } },
            "actions": [
                {
                    "name": "refresh",
                    "title": "刷新",
                    "description": "重新测一次延迟",
                    "tier": "write",
                    "dangerous": false,
                    "input": { "type": "object", "properties": {} }
                }
            ],
            "events": [{ "name": "threshold_hit", "description": "延迟超过阈值" }]
        });
        let kind = "contrib:com.example.gauge:gauge";
        let parsed =
            validate_declared_contract(&valid, "gauge", kind, "延迟表").expect("有效契约应通过");
        assert_eq!(parsed.widget, kind);
        assert!(parsed.ai_exposed);
        assert_eq!(parsed.actions.len(), 1);
        assert_eq!(parsed.events[0].name, "threshold_hit");
        assert_eq!(parsed.ai_context.as_deref(), Some("最近一次延迟读数"));

        // 默认不导出
        let mut hidden = valid.clone();
        hidden.as_object_mut().unwrap().remove("aiExposed");
        let parsed = validate_declared_contract(&hidden, "gauge", kind, "延迟表").unwrap();
        assert!(!parsed.ai_exposed, "缺省 aiExposed 必须为 false");

        // 协议版本 / widget 名 / 动作 tier / 动作名不合法都要拒绝
        let mut bad = valid.clone();
        bad["protocolVersion"] = json!(2);
        assert!(validate_declared_contract(&bad, "gauge", kind, "延迟表").is_err());

        let mut bad = valid.clone();
        bad["widget"] = json!("other");
        assert!(validate_declared_contract(&bad, "gauge", kind, "延迟表").is_err());

        let mut bad = valid.clone();
        bad["actions"][0]["tier"] = json!("admin");
        assert!(validate_declared_contract(&bad, "gauge", kind, "延迟表").is_err());

        let mut bad = valid.clone();
        bad["actions"][0]["name"] = json!("Bad-Name");
        assert!(validate_declared_contract(&bad, "gauge", kind, "延迟表").is_err());

        let mut bad = valid;
        bad["unknownField"] = json!(true);
        assert!(validate_declared_contract(&bad, "gauge", kind, "延迟表").is_err());
    }
}
