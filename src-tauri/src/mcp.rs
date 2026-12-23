//! MCP 客户端（A4）：stdio JSON-RPC 2.0，按需启动的短连接
//!
//! 设计口径（与扩展 AI 工具一致：宿主可裁决、不静默执行）：
//! - 只支持本机 stdio 服务器：用户在「设置 → AI → Agent 模式 → MCP 服务」显式配置命令与参数；
//!   启动子进程用 `Command::new(command).args(args)`，**不经过 shell**；stderr 丢弃（不混入协议通道）；
//! - 每次 `tools/list` / `tools/call` 都重新启动一次服务器进程（initialize → 请求 → 退出），
//!   无状态、不常驻，整个会话 20 秒超时；不会在后台留子进程；
//! - 暴露给模型的工具名统一为 `mcp_<服务器id>_<工具名清洗>`（只保留字母数字与 `_` `-`，总长 ≤ 64），
//!   避免与内置工具 / 扩展工具冲突；
//! - 调用同样由 `agent.rs` 走审批与审计（默认视为写操作：ask / auto-low 弹窗，full-auto 自动）。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::commands::config::McpServerConfig;

/// 协商的 MCP 协议版本
const PROTOCOL_VERSION: &str = "2025-06-18";
/// 单个服务器一次会话的总超时
const SESSION_TIMEOUT: Duration = Duration::from_secs(20);
/// 单条响应行上限（字节）
const MAX_RESPONSE_LINE: usize = 2 * 1024 * 1024;
/// 单个服务器最多暴露的工具数
const MAX_TOOLS_PER_SERVER: usize = 40;
/// 全部服务器最多暴露的工具数
const MAX_TOOLS_TOTAL: usize = 60;
/// 暴露工具名总长度上限（模型工具名限制）
const MAX_TOOL_NAME_LEN: usize = 64;
/// 返回给模型的文本上限（字符）
const MAX_TOOL_TEXT_CHARS: usize = 12_000;

/// 一个 MCP 工具（已清洗暴露名）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpToolInfo {
    /// 暴露给模型的工具名：`mcp_<服务器id>_<工具名>`
    pub exposed_name: String,
    /// MCP 服务器里的原始工具名（`tools/call` 用）
    pub original_name: String,
    pub description: String,
    /// 服务器返回的 `inputSchema`（JSON Schema；限制 ≤ 16 KB）
    pub input_schema: Value,
    pub server_id: String,
    pub server_name: String,
}

/// 是否像 MCP 暴露工具名（`mcp_` 前缀保留给 MCP）
pub fn is_mcp_tool_name(name: &str) -> bool {
    name.starts_with("mcp_")
}

fn clean_component(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// 生成暴露给模型的工具名（清洗 + 截断到 64 字符）
pub fn exposed_name(server_id: &str, tool_name: &str) -> String {
    let server = clean_component(server_id);
    let tool = clean_component(tool_name);
    let prefix = format!("mcp_{server}_");
    let remaining = MAX_TOOL_NAME_LEN.saturating_sub(prefix.len());
    format!(
        "{prefix}{}",
        tool.chars().take(remaining).collect::<String>()
    )
}

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("\n…（内容过长，已截断）");
    out
}

fn one_line(text: &str, max: usize) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        collapsed
    } else {
        let mut out: String = collapsed.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/* -------------------------------------------------------------------------- */
/* stdio JSON-RPC 会话                                                        */
/* -------------------------------------------------------------------------- */

struct Session {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    next_id: u64,
    deadline: Instant,
}

impl Session {
    fn start(server: &McpServerConfig) -> Result<Self, String> {
        let mut cmd = Command::new(&server.command);
        cmd.args(&server.args)
            .envs(&server.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW：避免 MCP 子进程弹出控制台窗口
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "启动 MCP 服务「{}」失败（命令 {}）：{e}",
                server.name, server.command
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法打开 MCP 服务的 stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法打开 MCP 服务的 stdout".to_string())?;
        let (tx, rx) = mpsc::channel::<Value>();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                let trimmed = line.trim();
                if trimmed.is_empty() || trimmed.len() > MAX_RESPONSE_LINE {
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
                    if tx.send(value).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            rx,
            next_id: 0,
            deadline: Instant::now() + SESSION_TIMEOUT,
        })
    }

    fn write_message(&mut self, message: &Value) -> Result<(), String> {
        let mut line = serde_json::to_string(message).map_err(|e| format!("序列化失败：{e}"))?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("写入 MCP 服务失败：{e}"))
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.write_message(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.write_message(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))?;
        loop {
            let remaining = self
                .deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| format!("MCP 服务响应超时（{} 秒）", SESSION_TIMEOUT.as_secs()))?;
            let message = self
                .rx
                .recv_timeout(remaining)
                .map_err(|_| format!("MCP 服务响应超时（{} 秒）", SESSION_TIMEOUT.as_secs()))?;
            if message.get("id").and_then(Value::as_u64) != Some(id) {
                // 服务器的通知或其它响应：忽略，继续等匹配 id 的响应
                continue;
            }
            if let Some(error) = message.get("error") {
                let text = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("未知错误");
                return Err(format!("MCP 错误：{text}"));
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    fn initialize(&mut self) -> Result<(), String> {
        let result = self.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "Hi-DesktopPet", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        if result.get("protocolVersion").is_none() && result.get("capabilities").is_none() {
            return Err("MCP 服务未返回合法的 initialize 结果".to_string());
        }
        self.notify("notifications/initialized", json!({}))?;
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/* -------------------------------------------------------------------------- */
/* 工具发现与调用                                                             */
/* -------------------------------------------------------------------------- */

fn parse_tools(server: &McpServerConfig, result: &Value) -> Vec<McpToolInfo> {
    let items = result
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut seen: HashMap<String, ()> = HashMap::new();
    for item in items.into_iter().take(MAX_TOOLS_PER_SERVER) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let original = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if original.is_empty() || original.chars().count() > 64 {
            continue;
        }
        let description: String = obj
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .chars()
            .take(200)
            .collect();
        let schema = obj
            .get("inputSchema")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
        let schema_len = serde_json::to_string(&schema)
            .map(|s| s.len())
            .unwrap_or(usize::MAX);
        if schema_len > 16 * 1024 {
            log::warn!("MCP 工具 {original} 的 inputSchema 超过 16 KB，已跳过");
            continue;
        }
        let exposed = exposed_name(&server.id, &original);
        if exposed.len() > MAX_TOOL_NAME_LEN || seen.contains_key(&exposed) {
            log::warn!("MCP 工具 {original} 清洗后的暴露名冲突或过长，已跳过");
            continue;
        }
        seen.insert(exposed.clone(), ());
        out.push(McpToolInfo {
            exposed_name: exposed,
            original_name: original,
            description: if description.is_empty() {
                format!(
                    "MCP 工具 {}",
                    obj.get("name").and_then(Value::as_str).unwrap_or("")
                )
            } else {
                description
            },
            input_schema: schema,
            server_id: server.id.clone(),
            server_name: server.name.clone(),
        });
    }
    out
}

/// 列出一个 MCP 服务器的工具（启动 → initialize → tools/list → 退出）
pub fn list_tools(server: &McpServerConfig) -> Result<Vec<McpToolInfo>, String> {
    let mut session = Session::start(server)?;
    session.initialize()?;
    let result = session.request("tools/list", json!({}))?;
    Ok(parse_tools(server, &result))
}

fn extract_tool_text(result: &Value) -> (String, bool) {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    if let Some(content) = result.get("content").and_then(Value::as_array) {
        for block in content {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        parts.push(text.to_string());
                    }
                }
                Some("image") | Some("audio") => parts.push("[二进制内容已省略]".to_string()),
                Some("resource") => {
                    if let Some(text) = block
                        .get("resource")
                        .and_then(|r| r.get("text"))
                        .and_then(Value::as_str)
                    {
                        parts.push(text.to_string());
                    } else {
                        parts.push("[资源内容已省略]".to_string());
                    }
                }
                Some(other) => parts.push(format!("[{other} 内容已省略]")),
                None => {}
            }
        }
    }
    let mut text = parts.join("\n").trim().to_string();
    if text.is_empty() {
        text = serde_json::to_string(result).unwrap_or_default();
    }
    (clip_chars(&text, MAX_TOOL_TEXT_CHARS), is_error)
}

/// 调用 MCP 服务器的一个工具（启动 → initialize → tools/call → 退出）
pub fn call_tool_raw(
    server: &McpServerConfig,
    original_name: &str,
    args: &Value,
) -> Result<String, String> {
    let arguments = match args {
        Value::Null => json!({}),
        Value::Object(_) => args.clone(),
        _ => return Err("MCP 工具参数必须是 JSON 对象".to_string()),
    };
    let mut session = Session::start(server)?;
    session.initialize()?;
    let result = session.request(
        "tools/call",
        json!({ "name": original_name, "arguments": arguments }),
    )?;
    let (text, is_error) = extract_tool_text(&result);
    if is_error {
        return Err(format!("MCP 工具返回错误：{text}"));
    }
    Ok(text)
}

fn current_servers() -> Vec<McpServerConfig> {
    crate::commands::config::get_config()
        .unwrap_or_default()
        .ai
        .map(|ai| ai.mcp_servers)
        .unwrap_or_default()
}

fn server_prefix(server_id: &str) -> String {
    format!("mcp_{}_", clean_component(server_id))
}

/// 根据暴露名找已启用的 MCP 工具（只查询名字前缀匹配的那个服务器）
pub fn resolve_tool(exposed: &str) -> Result<(McpServerConfig, McpToolInfo), String> {
    if !is_mcp_tool_name(exposed) {
        return Err(format!("不是 MCP 工具名：{exposed}"));
    }
    let servers = current_servers();
    // 更长的 id 优先，避免 a 与 a-b 这类前缀歧义（id 只允许小写字母数字和 -）
    let mut candidates: Vec<&McpServerConfig> = servers
        .iter()
        .filter(|s| s.enabled && exposed.starts_with(&server_prefix(&s.id)))
        .collect();
    candidates.sort_by_key(|s| std::cmp::Reverse(s.id.len()));
    for server in candidates {
        let prefix = server_prefix(&server.id);
        let tool_part = &exposed[prefix.len()..];
        match list_tools(server) {
            Ok(tools) => {
                if let Some(tool) = tools.into_iter().find(|t| t.exposed_name == exposed) {
                    return Ok((server.clone(), tool));
                }
                let _ = tool_part;
            }
            Err(err) => {
                log::warn!("MCP 服务「{}」列工具失败：{err}", server.name);
            }
        }
    }
    Err(format!(
        "MCP 工具「{exposed}」不存在（对应的 MCP 服务未启用、启动失败或工具已变化）"
    ))
}

/// 所有已启用 MCP 服务器贡献的工具（失败的服务记录日志后跳过）
pub fn enabled_tools() -> Vec<McpToolInfo> {
    let mut out: Vec<McpToolInfo> = Vec::new();
    for server in current_servers().into_iter().filter(|s| s.enabled) {
        match list_tools(&server) {
            Ok(tools) => {
                for tool in tools {
                    if out.len() >= MAX_TOOLS_TOTAL {
                        log::warn!("MCP 工具总数达到上限 {MAX_TOOLS_TOTAL}，其余已跳过");
                        return out;
                    }
                    out.push(tool);
                }
            }
            Err(err) => log::warn!("MCP 服务「{}」{}", server.name, err),
        }
    }
    out
}

/// 测试一个已配置的 MCP 服务器（无论是否启用），返回它能提供的工具
pub fn test_server(server_id: &str) -> Result<Vec<McpToolInfo>, String> {
    let servers = current_servers();
    let server = servers
        .iter()
        .find(|s| s.id == server_id.trim())
        .ok_or_else(|| format!("没有配置 id 为「{server_id}」的 MCP 服务"))?;
    list_tools(server)
}

/// 调用一个已暴露的 MCP 工具（暴露名 → 找服务器 → 校验工具仍存在 → tools/call）
pub fn call_tool(exposed: &str, args: &Value) -> Result<String, String> {
    let (server, tool) = resolve_tool(exposed)?;
    call_tool_raw(&server, &tool.original_name, args)
}

/// 供 `agent.rs` 拼审批摘要
pub fn summarize_call(server: &McpServerConfig, tool: &McpToolInfo) -> String {
    one_line(
        &format!(
            "调用 MCP 服务「{}」的工具 {}",
            server.name, tool.original_name
        ),
        180,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_server_config(command: &str, args: Vec<String>) -> McpServerConfig {
        McpServerConfig {
            id: "test".to_string(),
            name: "测试 MCP".to_string(),
            command: command.to_string(),
            args,
            env: std::collections::BTreeMap::new(),
            enabled: true,
        }
    }

    #[test]
    fn exposed_names_are_model_safe_and_prefixed() {
        assert_eq!(
            exposed_name("my-server", "echo.text"),
            "mcp_my-server_echo_text"
        );
        assert!(is_mcp_tool_name(&exposed_name("a", "b")));
        assert!(!is_mcp_tool_name("get_time"));
        let long = exposed_name("server-id-1234567890", &"x".repeat(80));
        assert!(long.len() <= MAX_TOOL_NAME_LEN);
        assert!(long.starts_with("mcp_server-id-1234567890_"));
        let weird = exposed_name("demo", "工具 name/with spaces");
        assert!(
            weird.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "{weird}"
        );
    }

    /// 真实 stdio JSON-RPC 往返：用本机 node 起一个最小 MCP 服务器（无 node 时跳过）
    #[test]
    fn mcp_stdio_roundtrip_with_node_server() {
        if Command::new("node")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_err()
        {
            eprintln!("跳过 MCP 往返测试：本机没有 node");
            return;
        }
        let dir = std::env::temp_dir().join(format!(
            "desktoppet-mcp-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("server.js");
        std::fs::write(
            &script,
            r#"
const readline = require('readline');
const rl = readline.createInterface({ input: process.stdin });
function send(msg) { process.stdout.write(JSON.stringify(msg) + '\n'); }
rl.on('line', (line) => {
  if (!line.trim()) return;
  let msg;
  try { msg = JSON.parse(line); } catch { return; }
  if (msg.id === undefined) return; // notification
  if (msg.method === 'initialize') {
    send({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'test-mcp', version: '1.0.0' } } });
  } else if (msg.method === 'tools/list') {
    send({ jsonrpc: '2.0', id: msg.id, result: { tools: [
      { name: 'echo.text', description: '回显文本', inputSchema: { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] } },
      { name: 'fail.now', description: '总是失败', inputSchema: { type: 'object', properties: {} } }
    ] } });
  } else if (msg.method === 'tools/call') {
    const p = msg.params || {};
    if (p.name === 'echo.text' && p.arguments && typeof p.arguments.text === 'string') {
      send({ jsonrpc: '2.0', id: msg.id, result: { content: [{ type: 'text', text: '回声: ' + p.arguments.text }] } });
    } else if (p.name === 'fail.now') {
      send({ jsonrpc: '2.0', id: msg.id, result: { isError: true, content: [{ type: 'text', text: '故意失败' }] } });
    } else {
      send({ jsonrpc: '2.0', id: msg.id, result: { isError: true, content: [{ type: 'text', text: '缺少参数或未知工具' }] } });
    }
  } else {
    send({ jsonrpc: '2.0', id: msg.id, error: { code: -32601, message: 'Method not found' } });
  }
});
"#,
        )
        .unwrap();
        let server = test_server_config("node", vec![script.to_string_lossy().into_owned()]);
        let tools = list_tools(&server).expect("tools/list 应成功");
        assert_eq!(tools.len(), 2, "{tools:?}");
        let echo = tools
            .iter()
            .find(|t| t.original_name == "echo.text")
            .expect("缺少 echo.text");
        assert_eq!(echo.exposed_name, "mcp_test_echo_text");
        assert_eq!(echo.server_name, "测试 MCP");
        assert_eq!(echo.input_schema["required"], json!(["text"]));

        let out = call_tool_raw(&server, "echo.text", &json!({ "text": "你好" })).unwrap();
        assert_eq!(out, "回声: 你好");
        let err = call_tool_raw(&server, "fail.now", &json!({})).unwrap_err();
        assert!(err.contains("故意失败"), "{err}");
        let err = call_tool_raw(&server, "echo.text", &json!({})).unwrap_err();
        assert!(err.contains("缺少参数"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
