//! 流式 HTTPS 客户端（SSE / chunked）
//!
//! 为什么放在 Rust 侧：AI 层的 `pi-ai` 是纯 TypeScript，跑在 WebView2 里。直接从前端
//! 请求厂商 API 会同时撞上两个问题：
//!
//!   1. **CORS**：厂商接口默认不放行 `tauri://localhost` 源；
//!   2. **Key 暴露**：API Key 必须由 Rust 从 DPAPI 存储读出，不能下发到前端内存。
//!
//! 所以统一走这里：前端只发「URL + 方法 + 头 + 请求体」，Rust 用 rustls 建连，
//! 把响应体边收边以 `net:stream` 事件推回前端，由 pi-ai 的自定义 fetch 拼成 `Response`。
//!
//! 与 `netget.rs`（一次性 GET 拉 JSON）的区别：
//!   - 支持 POST / 请求体 / 自定义请求头（Authorization 等；头与体**绝不写日志**）
//!   - **增量读取** chunked 响应：不等整个响应结束，收到一块推一块
//!   - 支持取消（`net_stream_cancel`）：读取循环每 500ms 检查一次取消标志
//!   - 只允许 `https://`，以及**本机回环**的 `http://`（本地 Ollama 类模型）
//!
//! 安全边界：
//!   - 不跟随 3xx 重定向（防止被引到别的主机 / 把 Authorization 带给第三方）
//!   - 拒绝 `Accept-Encoding` 压缩（我们不请求压缩；服务端若仍压缩直接报错）
//!   - 请求头禁设 `Host` / `Content-Length` / `Transfer-Encoding` / `Connection`
//!   - 响应总大小、响应头大小、单次空闲时间都有硬上限

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Runtime};

/// 连接超时
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 单次写超时
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
/// 单次 socket 读超时（只为让取消检查有机会跑；真正的空闲上限见 `IDLE_TIMEOUT`）
const READ_POLL: Duration = Duration::from_millis(500);
/// 响应空闲上限：这么久没有任何新字节就报超时
const IDLE_TIMEOUT: Duration = Duration::from_secs(180);
/// 响应头大小上限
const MAX_HEADER: usize = 64 * 1024;
/// 整个响应体上限（流式响应也应该远小于它）
const MAX_TOTAL: usize = 16 * 1024 * 1024;
/// 非 2xx 时读取错误体的上限（用于错误提示摘录）
const MAX_ERROR_BODY: usize = 8 * 1024;

/// 推给前端的事件（`type` 字段在外层 payload 里叫 `kind`，避免和 JS 保留感冲突）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StreamEvent {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl StreamEvent {
    fn open(status: u16, headers: BTreeMap<String, String>) -> Self {
        Self {
            kind: "open",
            status: Some(status),
            headers: Some(headers),
            data: None,
            error: None,
        }
    }
    fn data(data: String) -> Self {
        Self {
            kind: "data",
            status: None,
            headers: None,
            data: Some(data),
            error: None,
        }
    }
    fn end() -> Self {
        Self {
            kind: "end",
            status: None,
            headers: None,
            data: None,
            error: None,
        }
    }
    fn error(message: impl Into<String>) -> Self {
        Self {
            kind: "error",
            status: None,
            headers: None,
            data: None,
            error: Some(message.into()),
        }
    }
}

/* -------------------------------------------------------------------------- */
/* URL 与请求校验                                                              */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// 原始 authority（含端口，用于 Host 头）
    pub host_header: String,
    /// 以 `/` 开头的路径 + 查询串（不含片段）
    pub path: String,
}

/// 解析并校验请求 URL
pub fn parse_url(input: &str) -> Result<StreamUrl, String> {
    let url = input.trim();
    if url.is_empty() {
        return Err("URL 不能为空".to_string());
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL 不能包含空白或控制字符".to_string());
    }
    let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err("只支持 https://（本机模型可用 http://127.0.0.1 或 localhost）".to_string());
    };

    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("URL 缺少主机名".to_string());
    }
    if authority.contains('@') {
        return Err("URL 不允许包含用户名 / 密码".to_string());
    }

    let default_port = if tls { 443 } else { 80 };
    let (host, port) = if let Some(after) = authority.strip_prefix('[') {
        let end = after
            .find(']')
            .ok_or_else(|| "IPv6 地址缺少右括号".to_string())?;
        let host = &after[..end];
        let tail = &after[end + 1..];
        let port = if tail.is_empty() {
            default_port
        } else if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>().map_err(|_| "端口不合法".to_string())?
        } else {
            return Err("IPv6 地址后的内容不合法".to_string());
        };
        (host.to_string(), port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p.parse::<u16>().map_err(|_| "端口不合法".to_string())?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), default_port)
    };
    if host.is_empty()
        || host
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || c == '\\' || c == '@')
    {
        return Err("主机名不合法".to_string());
    }
    if port == 0 {
        return Err("端口不合法".to_string());
    }
    if !tls {
        let loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1");
        if !loopback {
            return Err("明文 http 只允许本机回环地址（127.0.0.1 / localhost / ::1）".to_string());
        }
    }

    let path = path.split('#').next().unwrap_or("/");
    let path = if path.is_empty() { "/" } else { path };
    if !path.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("URL 路径只能包含可见 ASCII 字符（空格等请先做百分号编码）".to_string());
    }

    Ok(StreamUrl {
        tls,
        host,
        port,
        host_header: authority.to_string(),
        path: path.to_string(),
    })
}

/// 构造请求报文（头 + 体）
///
/// 请求头逐项校验：名字必须是 token 字符、值不能含 CR/LF（防请求拆分），
/// 且禁止覆盖由本模块负责的传输头。
pub fn build_request(
    url: &StreamUrl,
    method: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let method = method.trim().to_ascii_uppercase();
    if !matches!(method.as_str(), "GET" | "POST") {
        return Err("只支持 GET / POST".to_string());
    }
    if headers.len() > 32 {
        return Err("请求头过多（最多 32 个）".to_string());
    }

    let forbidden = [
        "host",
        "content-length",
        "transfer-encoding",
        "connection",
        "accept-encoding",
        "proxy-connection",
        "upgrade",
        "te",
        "trailer",
    ];
    let mut extra = String::new();
    let mut has_accept = false;
    for (name, value) in headers {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return Err(format!("请求头名称不合法：{name}"));
        }
        if value.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return Err(format!("请求头「{name}」的值包含换行或 NUL"));
        }
        if !value
            .bytes()
            .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b))
        {
            return Err(format!("请求头「{name}」的值包含非 ASCII 或控制字符"));
        }
        let lower = name.to_ascii_lowercase();
        if forbidden.contains(&lower.as_str()) {
            return Err(format!("请求头「{name}」由客户端接管，不允许手动设置"));
        }
        if lower == "accept" {
            has_accept = true;
        }
        extra.push_str(&format!("{name}: {value}\r\n"));
    }
    if extra.len() > 16 * 1024 {
        return Err("请求头总长度过大".to_string());
    }

    let mut head = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Hi-DesktopPet/0.1\r\nAccept-Encoding: identity\r\nConnection: close\r\n",
        url.path, url.host_header
    );
    if !has_accept {
        head.push_str("Accept: */*\r\n");
    }
    head.push_str(&extra);
    if body.is_some() || method == "POST" {
        let len = body.map(|b| b.len()).unwrap_or(0);
        head.push_str(&format!("Content-Length: {len}\r\n"));
    }
    head.push_str("\r\n");

    let mut out = head.into_bytes();
    if let Some(body) = body {
        out.extend_from_slice(body);
    }
    Ok(out)
}

/* -------------------------------------------------------------------------- */
/* 响应体解码器                                                                */
/* -------------------------------------------------------------------------- */

/// 增量 UTF-8 解码：多字节字符被拆在两个网络块里也能正确拼回来
#[derive(Default)]
pub struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(text) => {
                    out.push_str(text);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid = err.valid_up_to();
                    if valid > 0 {
                        if let Ok(text) = std::str::from_utf8(&self.pending[..valid]) {
                            out.push_str(text);
                        }
                    }
                    match err.error_len() {
                        Some(bad) => {
                            // 非法字节：按 Unicode 替换字符处理，跳过继续
                            out.push('\u{FFFD}');
                            self.pending.drain(..valid + bad);
                        }
                        None => {
                            // 结尾是不完整的多字节序列：留到下一块再拼
                            self.pending.drain(..valid);
                            break;
                        }
                    }
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkState {
    Size,
    Data,
    DataCrlf,
    Done,
}

/// 增量 HTTP/1.1 `Transfer-Encoding: chunked` 解码器
pub struct ChunkedDecoder {
    buf: VecDeque<u8>,
    state: ChunkState,
    remaining: usize,
}

impl ChunkedDecoder {
    pub fn new() -> Self {
        Self {
            buf: VecDeque::new(),
            state: ChunkState::Size,
            remaining: 0,
        }
    }

    pub fn is_done(&self) -> bool {
        self.state == ChunkState::Done
    }

    /// 喂入原始字节，返回本次能解出的响应体字节
    pub fn feed(&mut self, input: &[u8]) -> Result<Vec<u8>, String> {
        self.buf.extend(input);
        let mut out = Vec::new();
        loop {
            match self.state {
                ChunkState::Size => {
                    let Some(pos) = find_crlf(&self.buf) else {
                        if self.buf.len() > 1024 {
                            return Err("分块长度行过长".to_string());
                        }
                        break;
                    };
                    let line: Vec<u8> = self.buf.drain(..pos).collect();
                    self.buf.drain(..2);
                    let line = std::str::from_utf8(&line)
                        .map_err(|_| "分块长度行不是合法 ASCII".to_string())?;
                    let hex = line.split(';').next().unwrap_or("").trim();
                    if hex.is_empty() {
                        return Err("分块长度为空".to_string());
                    }
                    let size = usize::from_str_radix(hex, 16)
                        .map_err(|_| format!("分块长度不合法：{hex}"))?;
                    if size == 0 {
                        // 后面的 trailer 不需要（SSE / JSON 都不用），直接结束
                        self.state = ChunkState::Done;
                        self.buf.clear();
                        break;
                    }
                    self.remaining = size;
                    self.state = ChunkState::Data;
                }
                ChunkState::Data => {
                    if self.buf.is_empty() {
                        break;
                    }
                    let take = self.remaining.min(self.buf.len());
                    out.extend(self.buf.drain(..take));
                    self.remaining -= take;
                    if self.remaining == 0 {
                        self.state = ChunkState::DataCrlf;
                    }
                }
                ChunkState::DataCrlf => {
                    if self.buf.len() < 2 {
                        break;
                    }
                    let a = self.buf.pop_front().unwrap_or(0);
                    let b = self.buf.pop_front().unwrap_or(0);
                    if a != b'\r' || b != b'\n' {
                        return Err("分块数据后缺少 CRLF".to_string());
                    }
                    self.state = ChunkState::Size;
                }
                ChunkState::Done => {
                    self.buf.clear();
                    break;
                }
            }
        }
        Ok(out)
    }
}

impl Default for ChunkedDecoder {
    fn default() -> Self {
        Self::new()
    }
}

enum BodyMode {
    Chunked(ChunkedDecoder),
    Length(usize),
    Close,
}

struct BodyReader {
    mode: BodyMode,
}

impl BodyReader {
    fn new(chunked: bool, content_length: Option<usize>) -> Self {
        let mode = if chunked {
            BodyMode::Chunked(ChunkedDecoder::new())
        } else if let Some(len) = content_length {
            BodyMode::Length(len)
        } else {
            BodyMode::Close
        };
        Self { mode }
    }

    fn is_done(&self) -> bool {
        match &self.mode {
            BodyMode::Chunked(decoder) => decoder.is_done(),
            BodyMode::Length(left) => *left == 0,
            BodyMode::Close => false,
        }
    }

    fn feed(&mut self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        match &mut self.mode {
            BodyMode::Chunked(decoder) => decoder.feed(bytes),
            BodyMode::Length(left) => {
                let take = (*left).min(bytes.len());
                *left -= take;
                Ok(bytes[..take].to_vec())
            }
            BodyMode::Close => Ok(bytes.to_vec()),
        }
    }
}

fn find_crlf(buf: &VecDeque<u8>) -> Option<usize> {
    let len = buf.len();
    if len < 2 {
        return None;
    }
    (0..len - 1).find(|&i| buf[i] == b'\r' && buf[i + 1] == b'\n')
}

fn find_header_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_response_head(head: &[u8]) -> Result<(u16, BTreeMap<String, String>), String> {
    let text = std::str::from_utf8(head).map_err(|_| "响应头不是合法 UTF-8".to_string())?;
    let mut lines = text.split("\r\n");
    let status_line = lines.next().ok_or_else(|| "缺少状态行".to_string())?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") {
        return Err(format!("不认识的响应协议：{status_line}"));
    }
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("状态行不合法：{status_line}"))?;
    let mut headers = BTreeMap::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    Ok((status, headers))
}

/* -------------------------------------------------------------------------- */
/* 连接与流式读取                                                              */
/* -------------------------------------------------------------------------- */

trait IoStream: Read + Write {}
impl<T: Read + Write> IoStream for T {}

fn connect(url: &StreamUrl) -> Result<Box<dyn IoStream>, String> {
    let addrs = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| format!("解析 {} 失败：{e}", url.host))?;
    let mut last_err = String::new();
    let mut sock: Option<TcpStream> = None;
    for addr in addrs.take(3) {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => {
                sock = Some(stream);
                break;
            }
            Err(err) => last_err = format!("连接 {addr} 失败：{err}"),
        }
    }
    let sock = sock.ok_or_else(|| {
        if last_err.is_empty() {
            format!("连不上 {}", url.host)
        } else {
            last_err
        }
    })?;
    let _ = sock.set_read_timeout(Some(READ_POLL));
    let _ = sock.set_write_timeout(Some(WRITE_TIMEOUT));

    if url.tls {
        let config = crate::netget::tls_config()?;
        let server_name = rustls::pki_types::ServerName::try_from(url.host.clone())
            .map_err(|_| format!("域名「{}」不合法", url.host))?;
        let conn = rustls::ClientConnection::new(Arc::new(config), server_name)
            .map_err(|e| format!("TLS 初始化失败：{e}"))?;
        Ok(Box::new(rustls::StreamOwned::new(conn, sock)))
    } else {
        Ok(Box::new(sock))
    }
}

/// 流式请求的终态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamOutcome {
    /// 响应正常读完
    Done,
    /// 被取消标志中止
    Cancelled,
}

/// 发起一次流式请求；事件通过 `sink` 回调同步送出
///
/// `sink` 收到的事件顺序：`open`（仅 2xx）→ `data`（0..n 次）→ 调用方按返回值补 `end`。
/// 出错直接返回 `Err`（调用方补 `error` 事件）。
pub fn run_stream<F>(
    url: &StreamUrl,
    method: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    idle_timeout: Duration,
    cancel: &AtomicBool,
    mut sink: F,
) -> Result<StreamOutcome, String>
where
    F: FnMut(StreamEvent),
{
    let request = build_request(url, method, headers, body)?;
    let mut stream = connect(url)?;
    stream
        .write_all(&request)
        .and_then(|_| stream.flush())
        .map_err(|e| format!("发送请求失败：{e}"))?;

    let mut buf = [0u8; 8192];
    let mut raw_head: Vec<u8> = Vec::new();
    let mut head_done = false;
    let mut status = 0u16;
    let mut body_reader: Option<BodyReader> = None;
    let mut utf8 = Utf8Decoder::default();
    let mut error_body: Vec<u8> = Vec::new();
    let mut total = 0usize;
    let mut last_activity = Instant::now();

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(StreamOutcome::Cancelled);
        }
        let n = match stream.read(&mut buf) {
            Ok(0) => {
                if !head_done {
                    return Err("服务器没有返回完整响应头".to_string());
                }
                break;
            }
            Ok(n) => {
                last_activity = Instant::now();
                n
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                if last_activity.elapsed() > idle_timeout {
                    return Err("等待响应超时（服务端长时间没有新数据）".to_string());
                }
                continue;
            }
            // 对端直接关连接（`Connection: close` 很常见）不算错误：已经收到头就按正常结束处理
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof && head_done => break,
            Err(err) => {
                if head_done {
                    break;
                }
                return Err(format!("读取响应失败：{err}"));
            }
        };
        let chunk = &buf[..n];
        total += n;
        if total > MAX_TOTAL {
            return Err(format!(
                "响应超过上限（{} MB），已中断",
                MAX_TOTAL / 1024 / 1024
            ));
        }

        if !head_done {
            raw_head.extend_from_slice(chunk);
            let Some(split) = find_header_end(&raw_head) else {
                if raw_head.len() > MAX_HEADER {
                    return Err("响应头过大".to_string());
                }
                continue;
            };
            let (parsed_status, response_headers) = parse_response_head(&raw_head[..split])
                .map_err(|e| format!("{e}（头过长或格式不对）"))?;
            status = parsed_status;
            head_done = true;

            if !(200..300).contains(&status) {
                // 3xx 直接报错（不跟随重定向）：把 Location 一并给出便于排查
                if (300..400).contains(&status) {
                    let tail = response_headers
                        .get("location")
                        .map(|l| format!("（重定向到 {l}，本客户端不跟随重定向）"))
                        .unwrap_or_default();
                    return Err(format!("HTTP {status}{tail}"));
                }
                // 其它非 2xx：继续读错误体（有上限），循环末尾统一报错
            } else {
                if let Some(encoding) = response_headers.get("content-encoding") {
                    if !encoding.eq_ignore_ascii_case("identity") {
                        return Err(format!("服务端返回了压缩内容（{encoding}），当前不支持"));
                    }
                }
                let chunked = response_headers
                    .get("transfer-encoding")
                    .map(|v| v.to_ascii_lowercase().contains("chunked"))
                    .unwrap_or(false);
                let content_length = response_headers
                    .get("content-length")
                    .and_then(|v| v.trim().parse::<usize>().ok());
                sink(StreamEvent::open(status, response_headers));
                body_reader = Some(BodyReader::new(chunked, content_length));
            }

            let rest = raw_head[split + 4..].to_vec();
            raw_head.clear();
            if rest.is_empty() {
                continue;
            }
            if let Some(reader) = body_reader.as_mut() {
                let piece = reader.feed(&rest)?;
                if !piece.is_empty() {
                    if status >= 400 {
                        push_error_body(&mut error_body, &piece);
                    } else {
                        let text = utf8.push(&piece);
                        if !text.is_empty() {
                            sink(StreamEvent::data(text));
                        }
                    }
                }
                if reader.is_done() {
                    break;
                }
            } else {
                push_error_body(&mut error_body, &rest);
            }
            continue;
        }

        match body_reader.as_mut() {
            Some(reader) => {
                let piece = reader.feed(chunk)?;
                if !piece.is_empty() {
                    let text = utf8.push(&piece);
                    if !text.is_empty() {
                        sink(StreamEvent::data(text));
                    }
                }
                if reader.is_done() {
                    break;
                }
            }
            None => push_error_body(&mut error_body, chunk),
        }
    }

    if status == 0 {
        return Err("服务器没有返回响应".to_string());
    }
    if !(200..300).contains(&status) {
        let excerpt = String::from_utf8_lossy(&error_body);
        // 折叠成一行并限长：错误提示要能直接放吐司 / 聊天框
        let excerpt: String = excerpt
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(500)
            .collect();
        return Err(if excerpt.is_empty() {
            format!("HTTP {status}")
        } else {
            format!("HTTP {status}: {excerpt}")
        });
    }

    // 还剩半截多字节字符就丢了（响应已结束）
    Ok(StreamOutcome::Done)
}

fn push_error_body(buf: &mut Vec<u8>, piece: &[u8]) {
    if buf.len() >= MAX_ERROR_BODY {
        return;
    }
    let room = MAX_ERROR_BODY - buf.len();
    buf.extend_from_slice(&piece[..piece.len().min(room)]);
}

/* -------------------------------------------------------------------------- */
/* Tauri 命令                                                                  */
/* -------------------------------------------------------------------------- */

/// 正在进行的流请求：id → 取消标志
fn active() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static ACTIVE: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn valid_stream_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Clone, Serialize)]
struct StreamPayload {
    id: String,
    #[serde(flatten)]
    event: StreamEvent,
}

/// 空闲超时参数：省略用默认 180s；显式传入夹在 5–900s（长连接 SSE 可调大）
fn idle_timeout_from_sec(sec: Option<u64>) -> Duration {
    let secs = sec.unwrap_or(IDLE_TIMEOUT.as_secs()).clamp(5, 900);
    Duration::from_secs(secs)
}

/// 鉴权头注入方式：`bearer`（默认，`Authorization: Bearer`）/ `x-api-key`（Anthropic 系）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStyle {
    Bearer,
    XApiKey,
}

impl AuthStyle {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim) {
            None | Some("") | Some("bearer") => Ok(AuthStyle::Bearer),
            Some("x-api-key") => Ok(AuthStyle::XApiKey),
            Some(other) => Err(format!(
                "不支持的鉴权头方式：{other}（只支持 bearer / x-api-key）"
            )),
        }
    }

    /// (头名称, 头值)
    pub fn header(self, token: &str) -> (String, String) {
        match self {
            AuthStyle::Bearer => ("Authorization".to_string(), format!("Bearer {token}")),
            AuthStyle::XApiKey => ("x-api-key".to_string(), token.to_string()),
        }
    }
}

/// `net_stream_start` 的请求参数（JS → Rust，camelCase）
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NetStreamRequest {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub headers: Option<Vec<(String, String)>>,
    #[serde(default)]
    pub body: Option<String>,
    /// 已保存的密钥名（`secret_set` 写入）；由 Rust 解密后注入鉴权头（默认 Bearer），
    /// **Key 不经过前端**。不能与手动同名鉴权头同时给。
    #[serde(default)]
    pub auth_secret: Option<String>,
    /// 鉴权头方式：省略 / `bearer` 用 `Authorization: Bearer`；`x-api-key` 给 Anthropic 系
    #[serde(default)]
    pub auth_style: Option<String>,
    /// 空闲超时秒数（省略用默认 180，夹 5–900）
    #[serde(default)]
    pub idle_timeout_sec: Option<u64>,
}

/// 发起流式请求；立即返回，结果通过窗口事件 `net:stream` 推送
///
/// 事件 payload：`{ id, kind: "open"|"data"|"end"|"error", status?, headers?, data?, error? }`
#[tauri::command]
pub fn net_stream_start<R: Runtime>(
    app: AppHandle<R>,
    req: NetStreamRequest,
) -> Result<(), String> {
    let NetStreamRequest {
        id,
        url,
        method,
        headers,
        body,
        auth_secret,
        auth_style,
        idle_timeout_sec,
    } = req;
    if !valid_stream_id(&id) {
        return Err("流 id 不合法（只允许字母、数字、- 和 _，最长 64 位）".to_string());
    }
    let parsed = parse_url(&url)?;
    let method = method.unwrap_or_else(|| "GET".to_string());
    let mut headers = headers.unwrap_or_default();
    let style = AuthStyle::parse(auth_style.as_deref())?;
    if let Some(name) = auth_secret {
        crate::secret::validate_name(&name)?;
        let (header_name, _) = style.header("probe");
        if headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(&header_name))
        {
            return Err(format!("authSecret 与手动 {header_name} 头不能同时设置"));
        }
        let token = crate::secret::load_for_app(&app, &name)?
            .ok_or_else(|| format!("密钥未保存：{name}（请先在设置里保存 API Key）"))?;
        let (header_name, header_value) = style.header(&token);
        headers.push((header_name, header_value));
    } else if auth_style.is_some() {
        // 只有方式没有密钥名说明调用方参数写错了，直接拒绝而不是静默不注入
        return Err("设置了 authStyle 但缺少 authSecret".to_string());
    }
    let idle_timeout = idle_timeout_from_sec(idle_timeout_sec);
    let body_bytes = body.map(|b| b.into_bytes());
    // 先校验一遍请求，参数错误同步报给调用方而不是异步事件里
    build_request(&parsed, &method, &headers, body_bytes.as_deref())?;

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut map = active().lock().unwrap_or_else(|p| p.into_inner());
        if map.contains_key(&id) {
            return Err(format!("流 id 已在使用：{id}"));
        }
        map.insert(id.clone(), cancel.clone());
    }

    let emit_id = id.clone();
    let handle = app.clone();
    std::thread::spawn(move || {
        let emit = |event: StreamEvent| {
            let _ = handle.emit(
                "net:stream",
                StreamPayload {
                    id: emit_id.clone(),
                    event,
                },
            );
        };
        log::info!("net_stream 开始：{} {}（id={id}）", method, parsed.host);
        let result = run_stream(
            &parsed,
            &method,
            &headers,
            body_bytes.as_deref(),
            idle_timeout,
            &cancel,
            &emit,
        );
        match result {
            Ok(StreamOutcome::Done) => {
                log::info!("net_stream 结束（id={id}）");
                emit(StreamEvent::end());
            }
            Ok(StreamOutcome::Cancelled) => {
                log::info!("net_stream 已取消（id={id}）");
                emit(StreamEvent::end());
            }
            Err(err) => {
                // 只记错误摘要，不记请求头 / 请求体（可能含 Key 与聊天内容）
                log::warn!("net_stream 失败（id={id}）：{err}");
                emit(StreamEvent::error(err));
            }
        }
        let mut map = active().lock().unwrap_or_else(|p| p.into_inner());
        map.remove(&id);
    });

    Ok(())
}

/// 取消进行中的流式请求（返回是否找到该请求）
#[tauri::command]
pub fn net_stream_cancel(id: String) -> Result<bool, String> {
    if !valid_stream_id(&id) {
        return Err("流 id 不合法".to_string());
    }
    let map = active().lock().unwrap_or_else(|p| p.into_inner());
    match map.get(&id) {
        Some(flag) => {
            flag.store(true, Ordering::Relaxed);
            Ok(true)
        }
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn auth_style_parses_and_builds_headers() {
        assert_eq!(AuthStyle::parse(None).unwrap(), AuthStyle::Bearer);
        assert_eq!(AuthStyle::parse(Some("")).unwrap(), AuthStyle::Bearer);
        assert_eq!(AuthStyle::parse(Some("bearer")).unwrap(), AuthStyle::Bearer);
        assert_eq!(
            AuthStyle::parse(Some("x-api-key")).unwrap(),
            AuthStyle::XApiKey
        );
        assert!(AuthStyle::parse(Some("basic")).is_err());

        assert_eq!(
            AuthStyle::Bearer.header("sk-1"),
            ("Authorization".to_string(), "Bearer sk-1".to_string())
        );
        assert_eq!(
            AuthStyle::XApiKey.header("sk-1"),
            ("x-api-key".to_string(), "sk-1".to_string())
        );
    }

    fn collect(
        url: &str,
        method: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> (Result<StreamOutcome, String>, Vec<StreamEvent>) {
        let parsed = parse_url(url).unwrap();
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let result = run_stream(
            &parsed,
            method,
            headers,
            body,
            IDLE_TIMEOUT,
            &cancel,
            |event| events.push(event),
        );
        (result, events)
    }

    fn spawn_server(response: &'static [u8]) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_secs(3)));
            let mut req = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = sock.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&req[..pos]).to_string();
                    let need = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    if req.len() >= pos + 4 + need {
                        break;
                    }
                }
            }
            let _ = sock.write_all(response);
            let _ = sock.flush();
            req
        });
        (port, handle)
    }

    #[test]
    fn parses_and_validates_urls() {
        let u = parse_url("https://api.example.com/v1/chat?x=1").unwrap();
        assert!(u.tls);
        assert_eq!(u.host, "api.example.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.path, "/v1/chat?x=1");
        assert_eq!(u.host_header, "api.example.com");

        let local = parse_url("http://127.0.0.1:11434/v1/chat/completions").unwrap();
        assert!(!local.tls);
        assert_eq!(local.port, 11434);

        assert!(
            parse_url("http://example.com/x").is_err(),
            "公网明文 http 必须拒绝"
        );
        assert!(parse_url("https://user:pass@example.com/").is_err());
        assert!(parse_url("https://example.com/a b").is_err());
        assert!(parse_url("https://example.com/a\r\nX: 1").is_err());
        assert!(parse_url("ftp://example.com/").is_err());
        assert_eq!(parse_url("https://example.com").unwrap().path, "/");
        assert_eq!(
            parse_url("https://example.com/v1#frag").unwrap().path,
            "/v1"
        );
    }

    #[test]
    fn builds_request_and_blocks_dangerous_headers() {
        let url = parse_url("https://api.example.com/v1/chat").unwrap();
        let req = build_request(
            &url,
            "post",
            &[("Authorization".into(), "Bearer sk-1".into())],
            Some(b"{}"),
        )
        .unwrap();
        let text = String::from_utf8(req).unwrap();
        assert!(text.starts_with("POST /v1/chat HTTP/1.1\r\n"));
        assert!(text.contains("Host: api.example.com\r\n"));
        assert!(text.contains("Authorization: Bearer sk-1\r\n"));
        assert!(text.contains("Content-Length: 2\r\n"));
        assert!(text.ends_with("\r\n\r\n{}"));

        let bad = [
            ("Host".to_string(), "evil.com".to_string()),
            ("Content-Length".to_string(), "99".to_string()),
            ("Transfer-Encoding".to_string(), "chunked".to_string()),
            ("Connection".to_string(), "keep-alive".to_string()),
            ("Accept-Encoding".to_string(), "gzip".to_string()),
            ("X-Test".to_string(), "a\r\nInjected: 1".to_string()),
        ];
        for (name, value) in bad {
            assert!(
                build_request(&url, "GET", &[(name.clone(), value)], None).is_err(),
                "{name} 应被拒绝"
            );
        }
        assert!(build_request(&url, "DELETE", &[], None).is_err());
    }

    #[test]
    fn decodes_chunked_incrementally_under_any_split() {
        let body = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\n\r\n";
        // 对端按 1..=3 字节的碎片送：解码结果必须与一次性送完完全一致
        for split in [1usize, 2, 3, 5] {
            let body_start = find_header_end(body).unwrap() + 4;
            let mut decoder = ChunkedDecoder::new();
            let mut out = Vec::new();
            let mut raw: &[u8] = &body[body_start..];
            while !raw.is_empty() {
                let take = split.min(raw.len());
                out.extend(decoder.feed(&raw[..take]).unwrap());
                raw = &raw[take..];
            }
            assert_eq!(out, b"hello world", "split={split}");
            assert!(decoder.is_done());
        }
    }

    #[test]
    fn rejects_malformed_chunked_stream() {
        let mut decoder = ChunkedDecoder::new();
        assert!(decoder.feed(b"zz\r\n").is_err());
        let mut decoder = ChunkedDecoder::new();
        assert!(decoder.feed(b"2\r\nabXX").is_err());
    }

    #[test]
    fn utf8_decoder_handles_split_multibyte() {
        let mut decoder = Utf8Decoder::default();
        let bytes = "你好，世界".as_bytes();
        let mut out = String::new();
        for chunk in [&bytes[..1], &bytes[1..4], &bytes[4..5], &bytes[5..]] {
            out.push_str(&decoder.push(chunk));
        }
        assert_eq!(out, "你好，世界");
        // 非法字节替换成 U+FFFD，不丢后续文本
        let mut decoder = Utf8Decoder::default();
        let text = decoder.push(&[0xff, b'o', b'k']);
        assert_eq!(text, "\u{FFFD}ok");
    }

    #[test]
    fn streams_chunked_response_end_to_end_over_loopback() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n8\r\ndata: a\n\r\n8\r\ndata: b\n\r\n0\r\n\r\n";
        let (port, server) = spawn_server(response);
        let url = format!("http://127.0.0.1:{port}/v1/stream");
        let (result, events) = collect(
            &url,
            "POST",
            &[("Authorization".into(), "Bearer sk-test".into())],
            Some(b"{\"x\":1}"),
        );
        assert_eq!(result.unwrap(), StreamOutcome::Done);
        assert_eq!(events[0].kind, "open");
        assert_eq!(events[0].status, Some(200));
        assert_eq!(
            events[0]
                .headers
                .as_ref()
                .unwrap()
                .get("content-type")
                .unwrap(),
            "text/event-stream"
        );
        let data: String = events
            .iter()
            .filter(|e| e.kind == "data")
            .filter_map(|e| e.data.clone())
            .collect();
        assert_eq!(data, "data: a\ndata: b\n");
        let request = String::from_utf8_lossy(&server.join().unwrap()).to_string();
        assert!(request.starts_with("POST /v1/stream HTTP/1.1\r\n"));
        assert!(request.contains("Authorization: Bearer sk-test\r\n"));
        assert!(request.contains("Content-Length: 7\r\n"));
        assert!(request.ends_with("{\"x\":1}"));
    }

    #[test]
    fn reports_http_error_with_body_excerpt() {
        let response =
            b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 27\r\n\r\n{\"error\":\"bad api key\"}";
        let (port, _server) = spawn_server(&response[..]);
        let url = format!("http://127.0.0.1:{port}/v1/chat");
        let (result, events) = collect(&url, "POST", &[], Some(b"{}"));
        let err = result.unwrap_err();
        assert!(err.contains("HTTP 401"), "err={err}");
        assert!(err.contains("bad api key"), "err={err}");
        assert!(events.is_empty(), "非 2xx 不应发 open / data");
    }

    #[test]
    fn refuses_redirects() {
        let response =
            b"HTTP/1.1 302 Found\r\nLocation: https://evil.example/\r\nContent-Length: 0\r\n\r\n";
        let (port, _server) = spawn_server(response);
        let url = format!("http://127.0.0.1:{port}/");
        let (result, _events) = collect(&url, "GET", &[], None);
        let err = result.unwrap_err();
        assert!(
            err.contains("302") && err.contains("不跟随重定向"),
            "err={err}"
        );
    }

    #[test]
    fn idle_timeout_argument_is_clamped() {
        assert_eq!(idle_timeout_from_sec(None), IDLE_TIMEOUT);
        assert_eq!(idle_timeout_from_sec(Some(1)), Duration::from_secs(5));
        assert_eq!(idle_timeout_from_sec(Some(600)), Duration::from_secs(600));
        assert_eq!(idle_timeout_from_sec(Some(9999)), Duration::from_secs(900));
    }

    #[test]
    fn cancel_stops_stream_promptly() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let _server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf);
            let head = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nfirst\r\n";
            let _ = sock.write_all(head);
            let _ = sock.flush();
            // 之后故意不结束，模拟模型长时间思考；等客户端取消后连接关闭
            std::thread::sleep(Duration::from_secs(3));
        });

        let parsed = parse_url(&format!("http://127.0.0.1:{port}/sse")).unwrap();
        let cancel = AtomicBool::new(false);
        let started = Instant::now();
        let outcome = run_stream(&parsed, "GET", &[], None, IDLE_TIMEOUT, &cancel, |event| {
            if event.kind == "data" {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap();
        assert_eq!(outcome, StreamOutcome::Cancelled);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "取消应在读轮询周期内生效，实际 {:?}",
            started.elapsed()
        );
    }
}
