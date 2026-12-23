//! 扩展 `ai.chat` 能力的宿主 RPC 桥（P2）
//!
//! 模型调用在前端（`src/core/ai/quickChat.ts`，复用当前 AI 连接、预算与用量统计）；
//! 这里负责把请求从 Rust 阻塞线程送到宠物窗口的隐藏宿主组件，并等待回复。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// 单次等待上限（毫秒）：覆盖模型流式返回
pub const QUICK_CHAT_TIMEOUT_MS: u64 = 45_000;
/// 每分钟每个扩展最多允许的 `ai.chat` 次数
const RATE_LIMIT_PER_MINUTE: usize = 10;
/// 返回给扩展的最大字符数（超过截断）
const MAX_REPLY_CHARS: usize = 4000;

static SEQ: AtomicU64 = AtomicU64::new(1);

type QuickChatWaiter = mpsc::Sender<Result<String, String>>;

fn waiters() -> &'static Mutex<HashMap<String, QuickChatWaiter>> {
    static MAP: OnceLock<Mutex<HashMap<String, QuickChatWaiter>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn rate_limits() -> &'static Mutex<HashMap<String, Vec<Instant>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Vec<Instant>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 频率限制：每个扩展每分钟最多 `RATE_LIMIT_PER_MINUTE` 次
pub fn allow_request(extension_id: &str) -> Result<(), String> {
    let now = Instant::now();
    let mut map = rate_limits().lock().unwrap_or_else(|p| p.into_inner());
    let list = map.entry(extension_id.to_string()).or_default();
    list.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if list.len() >= RATE_LIMIT_PER_MINUTE {
        let wait = 60u64.saturating_sub(now.duration_since(list[0]).as_secs());
        return Err(format!(
            "调用 AI 过于频繁（每分钟最多 {RATE_LIMIT_PER_MINUTE} 次），请约 {wait} 秒后再试"
        ));
    }
    list.push(now);
    Ok(())
}

/// 前端回复（`ai_quick_chat_reply` 命令）→ 唤醒等待中的宿主线程
pub fn respond(request_id: &str, ok: bool, text: Option<String>, error: Option<String>) {
    let sender = {
        let map = waiters().lock().unwrap_or_else(|p| p.into_inner());
        map.get(request_id).cloned()
    };
    if let Some(tx) = sender {
        let result = if ok {
            let raw = text.unwrap_or_default();
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Err("AI 返回了空回复".to_string())
            } else {
                Ok(trimmed.chars().take(MAX_REPLY_CHARS).collect())
            }
        } else {
            Err(error
                .filter(|e| !e.trim().is_empty())
                .unwrap_or_else(|| "AI 调用失败".to_string()))
        };
        let _ = tx.send(result);
    }
}

/// 向宠物窗口发一次 `ai:quick-chat` 请求并等待结果
pub fn request<R: Runtime>(
    app: &AppHandle<R>,
    extension_id: &str,
    prompt: &str,
    system: Option<&str>,
) -> Result<String, String> {
    let Some(_win) = app.get_webview_window("pet") else {
        return Err("宠物窗口未运行，无法调用 AI".to_string());
    };
    let request_id = format!("aiq-{}", SEQ.fetch_add(1, Ordering::Relaxed));
    let (tx, rx) = mpsc::channel();
    {
        let mut map = waiters().lock().unwrap_or_else(|p| p.into_inner());
        map.insert(request_id.clone(), tx);
    }
    let payload = json!({
        "requestId": request_id,
        "extensionId": extension_id,
        "prompt": prompt,
        "system": system,
    });
    let outcome = (|| -> Result<String, String> {
        app.emit_to("pet", "ai:quick-chat", payload)
            .map_err(|e| format!("发送 AI 请求失败：{e}"))?;
        match rx.recv_timeout(Duration::from_millis(QUICK_CHAT_TIMEOUT_MS)) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                Err("AI 请求超时（45 秒内没有返回）".to_string())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("AI 请求已取消".to_string()),
        }
    })();
    {
        let mut map = waiters().lock().unwrap_or_else(|p| p.into_inner());
        map.remove(&request_id);
    }
    outcome
}

/// 校验 `ai.chat` 参数：`{ prompt, system? }`
pub fn parse_params(params: &Value) -> Result<(String, Option<String>), String> {
    let obj = params
        .as_object()
        .ok_or_else(|| "ai.chat 参数必须是对象".to_string())?;
    let prompt = obj
        .get("prompt")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "prompt 不能为空".to_string())?;
    if prompt.chars().count() > 2000 {
        return Err("prompt 过长（上限 2000 字）".to_string());
    }
    let system = match obj.get("system") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let text = text.trim();
            if text.chars().count() > 500 {
                return Err("system 过长（上限 500 字）".to_string());
            }
            Some(text.to_string())
        }
        Some(_) => return Err("system 必须是字符串".to_string()),
    };
    Ok((prompt.to_string(), system))
}
