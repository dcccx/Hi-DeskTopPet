//! 最小 HTTPS GET 客户端
//!
//! **为什么自己写**：小工具取数只需要「一个 GET + 读 JSON」，而引入 `reqwest`
//! 会拖进来一整套 tokio/hyper/tower 依赖（体积与编译时间都翻倍），`ureq` 又不在
//! 本机依赖缓存里。`rustls` 已经在依赖里可用，于是这里只做三件事：TLS 握手、
//! 发一个 HTTP/1.1 请求、把响应体收完。
//!
//! 刻意不做的事（都是安全边界，不是偷懒）：
//!
//! - **不跟随重定向**：3xx 直接报错。跟着跳转就等于允许数据源把请求引到
//!   `hosts` 白名单之外的主机，白名单当场失效。
//! - **不发 `Accept-Encoding`**：不给压缩，就不用处理 gzip 解压带来的额外攻击面。
//! - **不允许 http / 端口 / userinfo**：由 `petwidget::parse_https` 在更上游拦掉，
//!   这里只接受 `HttpsUrl`，拿不到「随便一个字符串」。
//! - **响应体有硬上限**：超过就中断，并把连接丢掉。

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use crate::petwidget::HttpsUrl;

/// 连接超时
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// 读超时（单次 read，不是总时长）
pub const READ_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// 发起一次 https GET（不跟随重定向）
pub fn get(url: &HttpsUrl, max_body: usize) -> Result<Response, String> {
    let (status, _location, body) = fetch_raw(url, max_body, "application/json", false)?;
    Ok(Response { status, body })
}

/// 跟随重定向的 HTTPS GET（宿主下载 `.petpack` 用）
///
/// 每一跳（含起始地址）都要通过 `allow_host`，只接受 https；跳数超过 `max_hops` 中断。
pub fn get_following(
    url: &HttpsUrl,
    max_body: usize,
    max_hops: usize,
    allow_host: &dyn Fn(&str) -> bool,
) -> Result<Vec<u8>, String> {
    let mut current = url.clone();
    let mut hops = 0usize;
    loop {
        if !allow_host(&current.host) {
            return Err(format!("不允许从主机 {} 下载", current.host));
        }
        let (status, location, body) = fetch_raw(&current, max_body, "*/*", true)?;
        if (300..400).contains(&status) {
            let loc = location.ok_or_else(|| format!("服务器返回 {status} 跳转但没有 Location"))?;
            hops += 1;
            if hops > max_hops {
                return Err(format!("重定向超过 {max_hops} 次，已中断"));
            }
            current = resolve_redirect(&current, &loc)?;
            continue;
        }
        return Ok(body);
    }
}

/// 把重定向响应的 `Location` 解析成新的 HTTPS 地址
///
/// 只接受 https 绝对地址或站内相对路径（`/x`、`x`、`?q`）；拒绝 http 降级、
/// 协议相对地址（`//host`）与带 userinfo / 端口的地址。
pub fn resolve_redirect(base: &HttpsUrl, location: &str) -> Result<HttpsUrl, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("重定向地址为空".to_string());
    }
    if loc.starts_with("https://") {
        return crate::petwidget::parse_https(loc);
    }
    if loc.starts_with("//") || loc.contains("://") {
        return Err("重定向被指向非 HTTPS 地址，已拒绝".to_string());
    }
    let tail = if loc.starts_with('/') {
        loc.to_string()
    } else if loc.starts_with('?') {
        let base_path = base.path.split('?').next().unwrap_or("/");
        format!("{base_path}{loc}")
    } else {
        // 相对当前文件：`/dir/file` + `x` → `/dir/x`
        let base_path = base.path.split('?').next().unwrap_or("/");
        let dir = match base_path.rfind('/') {
            Some(idx) => &base_path[..=idx],
            None => "/",
        };
        format!("{dir}{loc}")
    };
    crate::petwidget::parse_https(&format!("https://{}{}", base.host, tail))
}

/// 单次 HTTPS GET：返回 (状态码, Location, body)
fn fetch_raw(
    url: &HttpsUrl,
    max_body: usize,
    accept: &str,
    allow_redirect: bool,
) -> Result<(u16, Option<String>, Vec<u8>), String> {
    let config = tls_config()?;
    let server_name = rustls::pki_types::ServerName::try_from(url.host.clone())
        .map_err(|_| format!("域名「{}」不合法", url.host))?;

    let mut last_err = String::new();
    // 一个域名可能有多个 A 记录，逐个试（最多 3 个），别因为第一条走不通就放弃
    let addrs = (url.host.as_str(), 443u16)
        .to_socket_addrs()
        .map_err(|e| format!("解析 {} 失败：{e}", url.host))?;
    for addr in addrs.take(3) {
        let sock = match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(s) => s,
            Err(e) => {
                last_err = format!("连接 {} 失败：{e}", addr);
                continue;
            }
        };
        let _ = sock.set_read_timeout(Some(READ_TIMEOUT));
        let _ = sock.set_write_timeout(Some(READ_TIMEOUT));

        let conn = rustls::ClientConnection::new(Arc::new(config.clone()), server_name.clone())
            .map_err(|e| format!("TLS 初始化失败：{e}"))?;
        let mut tls = rustls::StreamOwned::new(conn, sock);

        let request = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Hi-DesktopPet/0.1\r\nAccept: {}\r\nConnection: close\r\n\r\n",
            url.path, url.host, accept
        );
        if let Err(e) = tls.write_all(request.as_bytes()).and_then(|_| tls.flush()) {
            last_err = format!("发送请求失败：{e}");
            continue;
        }

        let mut raw = Vec::with_capacity(4096);
        let mut chunk = [0u8; 8192];
        let mut complete_at: Option<usize> = None;
        loop {
            match tls.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    raw.extend_from_slice(&chunk[..n]);
                    if raw.len() > max_body + 64 * 1024 {
                        return Err(format!("响应太大（超过 {} KB），已中断", max_body / 1024));
                    }
                    // 已经拿到完整报文就别等了：有的服务端不回 FIN，
                    // 硬读到 EOF 会白等一个读超时（8 秒）
                    if complete_at.is_none() {
                        complete_at = complete_response_len(&raw);
                    }
                    if let Some(total) = complete_at {
                        if raw.len() >= total {
                            break;
                        }
                    }
                }
                // `Connection: close` 之后对端直接关 TCP 很常见，rustls 会把它报成
                // `UnexpectedEof`。已经收到数据就当读完了；一个字节都没收到才是真失败。
                Err(e) => {
                    if raw.is_empty() {
                        last_err = format!("读取响应失败：{e}");
                    }
                    break;
                }
            }
        }

        if raw.is_empty() {
            if last_err.is_empty() {
                last_err = "服务器没有返回任何内容".to_string();
            }
            continue;
        }
        return parse_response_inner(&raw, max_body, allow_redirect);
    }

    Err(if last_err.is_empty() {
        format!("连不上 {}", url.host)
    } else {
        last_err
    })
}

/// TLS 配置只建一次：解析 150+ 条根证书、建信任库是毫秒级开销，
/// 而取数每 30 秒就可能来一次 —— 没必要每次都重算。
pub(crate) fn tls_config() -> Result<rustls::ClientConfig, String> {
    static CONFIG: std::sync::OnceLock<Result<rustls::ClientConfig, String>> =
        std::sync::OnceLock::new();
    CONFIG.get_or_init(build_tls_config).clone()
}

fn build_tls_config() -> Result<rustls::ClientConfig, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if roots.is_empty() {
        return Err("内置根证书为空".to_string());
    }
    // ring 是唯一可离线编译的 provider。`default_provider` 被标了 deprecated 是因为
    // 它不含后量子密钥交换算法，不是「不能用」—— 对「拉一个 JSON」这个场景够用。
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS 参数不合法：{e}"))?
        .with_root_certificates(roots)
        .with_no_client_auth())
}

/// 若报文已含完整响应，返回它的总长度（头 + 体）
///
/// 只认 `Content-Length`：chunked 没有提前可知的总长，只能读到对端关闭。
fn complete_response_len(raw: &[u8]) -> Option<usize> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    for line in head.split("\r\n") {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("content-length") {
            let len: usize = value.trim().parse().ok()?;
            return Some(split + 4 + len);
        }
        if key.trim().eq_ignore_ascii_case("transfer-encoding")
            && value.trim().eq_ignore_ascii_case("chunked")
        {
            return None;
        }
    }
    None
}

/// 解析 HTTP/1.1 响应（纯函数，好测）；3xx 直接报错（不跟随重定向）
#[cfg(test)]
pub fn parse_response(raw: &[u8], max_body: usize) -> Result<Response, String> {
    let (status, _location, body) = parse_response_inner(raw, max_body, false)?;
    Ok(Response { status, body })
}

/// 响应解析内部实现：`allow_redirect = true` 时 3xx 返回 `(状态码, Location, 空 body)`
fn parse_response_inner(
    raw: &[u8],
    max_body: usize,
    allow_redirect: bool,
) -> Result<(u16, Option<String>, Vec<u8>), String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("响应头不完整")?;
    let head = std::str::from_utf8(&raw[..split]).map_err(|_| "响应头不是 ASCII")?;
    let body_raw = &raw[split + 4..];

    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or("缺少状态行")?;
    let mut parts = status_line.split_whitespace();
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/1.") {
        return Err(format!("不认识的状态行：{status_line}"));
    }
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("状态码解析失败：{status_line}"))?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut encoding: Option<String> = None;
    let mut location: Option<String> = None;
    for line in lines {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "content-length" => content_length = value.parse().ok(),
            "transfer-encoding" => chunked = value.eq_ignore_ascii_case("chunked"),
            "content-encoding" => encoding = Some(value.to_ascii_lowercase()),
            "location" => location = Some(value.to_string()),
            _ => {}
        }
    }

    if (300..400).contains(&status) {
        if allow_redirect {
            return Ok((status, location, Vec::new()));
        }
        return Err(match location {
            Some(loc) => format!("数据源要求跳转到 {loc}，本版不跟随跳转（请直接填最终地址）"),
            None => format!("数据源返回 {status} 跳转，本版不跟随"),
        });
    }

    if let Some(enc) = encoding {
        if enc != "identity" {
            return Err(format!(
                "响应被 {enc} 压缩，本版不支持（数据源不应在未协商时压缩）"
            ));
        }
    }

    let body = if chunked {
        decode_chunked(body_raw)?
    } else {
        body_raw.to_vec()
    };

    if let Some(len) = content_length {
        if body.len() < len {
            return Err(format!(
                "响应不完整（声明 {len} 字节，实收 {}）",
                body.len()
            ));
        }
        if body.len() > len {
            return Ok((status, location, body[..len].to_vec()));
        }
    }

    if body.len() > max_body {
        return Err(format!(
            "响应体 {} KB 超过上限 {} KB",
            body.len() / 1024,
            max_body / 1024
        ));
    }

    if !(200..300).contains(&status) {
        let excerpt = String::from_utf8_lossy(&body[..body.len().min(160)]).replace('\n', " ");
        return Err(if excerpt.trim().is_empty() {
            format!("数据源返回 HTTP {status}")
        } else {
            format!("数据源返回 HTTP {status}：{excerpt}")
        });
    }

    Ok((status, location, body))
}

/// `Transfer-Encoding: chunked` 解码
fn decode_chunked(raw: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut pos = 0usize;
    loop {
        let line_end = raw[pos..]
            .windows(2)
            .position(|w| w == b"\r\n")
            .map(|p| pos + p)
            .ok_or("chunked 响应被截断（缺少长度行）")?;
        let size_line =
            std::str::from_utf8(&raw[pos..line_end]).map_err(|_| "chunked 长度行不是 ASCII")?;
        // 允许 `1a;ext=...` 这种扩展
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("chunked 长度「{size_hex}」解析失败"))?;
        pos = line_end + 2;
        if size == 0 {
            return Ok(out);
        }
        let end = pos.checked_add(size).ok_or("chunked 长度溢出")?;
        if end > raw.len() {
            return Err("chunked 响应被截断（数据不足）".to_string());
        }
        out.extend_from_slice(&raw[pos..end]);
        pos = end;
        // 每块后面跟一个 CRLF
        if raw.get(pos..pos + 2) != Some(b"\r\n") {
            return Err("chunked 响应块尾缺少 CRLF".to_string());
        }
        pos += 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_content_length_response() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\r\n{\"a\":1}";
        let res = parse_response(raw, 1024).unwrap();
        assert_eq!(res.status, 200);
        assert_eq!(res.body, b"{\"a\":1}");
    }

    #[test]
    fn parses_chunked_response() {
        // `{"a":` 是 5 字节，`1}` 是 2 字节
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{\"a\":\r\n2\r\n1}\r\n0\r\n\r\n";
        let res = parse_response(raw, 1024).unwrap();
        assert_eq!(res.body, b"{\"a\":1}");
    }

    #[test]
    fn reports_http_error_with_excerpt() {
        let raw = b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nnot found";
        let err = parse_response(raw, 1024).unwrap_err();
        assert!(err.contains("404"), "{err}");
        assert!(err.contains("not found"), "{err}");
    }

    #[test]
    fn refuses_redirect() {
        let raw =
            b"HTTP/1.1 302 Found\r\nLocation: https://evil.com/x\r\nContent-Length: 0\r\n\r\n";
        let err = parse_response(raw, 1024).unwrap_err();
        assert!(err.contains("跳转"), "{err}");
        assert!(err.contains("evil.com"), "{err}");
    }

    #[test]
    fn refuses_oversized_body() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n0123456789x";
        assert!(parse_response(raw, 4).is_err());
    }

    #[test]
    fn detects_truncated_body() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort";
        assert!(parse_response(raw, 1024).is_err());
    }

    #[test]
    fn refuses_unrequested_compression() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 2\r\n\r\nab";
        assert!(parse_response(raw, 1024).is_err());
    }

    #[test]
    fn handles_missing_header_terminator() {
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Len", 1024).is_err());
    }

    /// 真实联网自检 —— 平时跳过，改过 TLS 相关代码后手动跑一次：
    /// `cargo test --lib live_https -- --ignored --nocapture`
    #[test]
    #[ignore = "需要联网"]
    fn live_https_get() {
        let url = crate::petwidget::parse_https("https://api.github.com/zen").unwrap();
        let res = get(&url, 4096).expect("真实的 https 请求应该成功");
        assert_eq!(res.status, 200);
        assert!(!res.body.is_empty());
        println!("响应：{}", String::from_utf8_lossy(&res.body));
    }

    #[test]
    fn stops_reading_once_content_length_is_met() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n{\"a\":1}EXTRA";
        let total = complete_response_len(raw).expect("有 Content-Length 就该能算出总长");
        assert_eq!(
            &raw[..total],
            b"HTTP/1.1 200 OK\r\nContent-Length: 7\r\n\r\n{\"a\":1}"
        );
        // 头还没收完时不该给出长度
        assert_eq!(
            complete_response_len(b"HTTP/1.1 200 OK\r\nContent-Le"),
            None
        );
        // chunked 没有提前可知的总长
        assert_eq!(
            complete_response_len(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
            ),
            None
        );
    }

    #[test]
    fn resolve_redirect_handles_relative_and_rejects_downgrade() {
        let base =
            crate::petwidget::parse_https("https://github.com/a/b/releases/download/v1/x.petpack")
                .unwrap();
        let abs = super::resolve_redirect(&base, "https://objects.githubusercontent.com/x?sig=1")
            .unwrap();
        assert_eq!(abs.host, "objects.githubusercontent.com");
        assert_eq!(abs.path, "/x?sig=1");
        let root_rel = super::resolve_redirect(&base, "/user-attachments/assets/abc").unwrap();
        assert_eq!(root_rel.host, "github.com");
        assert_eq!(root_rel.path, "/user-attachments/assets/abc");
        let rel = super::resolve_redirect(&base, "y.petpack").unwrap();
        assert_eq!(rel.path, "/a/b/releases/download/v1/y.petpack");
        let query_rel = super::resolve_redirect(&base, "?download=1").unwrap();
        assert_eq!(
            query_rel.path,
            "/a/b/releases/download/v1/x.petpack?download=1"
        );
        assert!(super::resolve_redirect(&base, "http://github.com/x").is_err());
        assert!(super::resolve_redirect(&base, "//evil.example/x").is_err());
    }
}
