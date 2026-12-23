//! 动态网页读取（Agent 工具 `render_page` 内核）
//!
//! `http_fetch` 只能拿到服务器原始响应，遇到靠 JS 异步取数 / 渲染的单页应用时只有空壳。
//! 这里在 Rust 侧调用本机已有的 Edge / Chrome 无头模式
//! （`--headless=new --dump-dom --virtual-time-budget=...`）把页面跑起来，等异步内容落进
//! DOM 后再抓回 HTML，用内置的小型解析器抽成可读正文。
//!
//! 设计口径：
//!   - 不引入新依赖：浏览器进程 + 标准库即可；本机没有 Edge / Chrome 时回退到 `netget`
//!     静态抓取，并明确告知调用方异步内容可能缺失；
//!   - 每次渲染用独立的临时 `--user-data-dir`，结束即删，不碰用户浏览器配置与登录态；
//!   - 无头浏览器会像普通浏览器一样跟随重定向并加载页面引用的子资源（脚本 / 图片 / 字体等）；
//!     主机白名单校验的是传入的 URL 主机（与 `http_fetch` 同口径）；
//!   - 渲染超时、输出上限与进程残留都有兜底（超时杀进程、DOM 最多收 4 MB）。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::petwidget::HttpsUrl;

/// 等待异步加载的默认 / 上下限（毫秒，传给 `--virtual-time-budget`）
pub const DEFAULT_WAIT_MS: u64 = 4_000;
pub const MAX_WAIT_MS: u64 = 15_000;
/// `--dump-dom` 输出上限（字节）
const MAX_DUMP_BYTES: usize = 4 * 1024 * 1024;
/// 无头浏览器的真实等待余量（毫秒）：虚拟时间预算之外留给启动与网络
const RENDER_TIMEOUT_MARGIN_MS: u64 = 15_000;
/// 静态回退时的响应体上限（字节，与 `http_fetch` 一致）
const MAX_STATIC_BODY: usize = 256 * 1024;
/// 标题栏显示上限（字符）
const MAX_TITLE_CHARS: usize = 200;

/// 渲染后抽取出的页面正文
pub struct PageText {
    pub title: String,
    pub text: String,
    /// `Some(reason)` = 没用上无头浏览器，已回退静态抓取；`None` = 浏览器渲染成功
    pub fallback_reason: Option<String>,
}

/// 渲染网页并抽取正文：优先无头浏览器，找不到或失败时回退静态抓取
pub fn render(url: &HttpsUrl, wait_ms: u64) -> Result<PageText, String> {
    let full_url = format!("https://{}{}", url.host, url.path);
    let wait_ms = wait_ms.min(MAX_WAIT_MS);
    if let Some(browser) = find_browser() {
        match dump_dom(&browser, &full_url, wait_ms) {
            Ok(html) => {
                let (title, text) = extract_text(&html);
                return Ok(PageText {
                    title: clip_title(&title),
                    text,
                    fallback_reason: None,
                });
            }
            Err(render_err) => match fetch_static(url) {
                Ok(html) => {
                    let (title, text) = extract_text(&html);
                    return Ok(PageText {
                        title: clip_title(&title),
                        text,
                        fallback_reason: Some(format!(
                            "无头浏览器渲染失败（{render_err}），已改用静态抓取（异步加载内容可能缺失）"
                        )),
                    });
                }
                Err(static_err) => {
                    return Err(format!(
                        "无头浏览器渲染失败：{render_err}；静态抓取也失败：{static_err}。请确认本机装有 Edge 或 Chrome，并检查网络与主机白名单"
                    ));
                }
            },
        }
    }
    match fetch_static(url) {
        Ok(html) => {
            let (title, text) = extract_text(&html);
            Ok(PageText {
                title: clip_title(&title),
                text,
                fallback_reason: Some(
                    "未找到 Edge / Chrome 浏览器，已改用静态抓取（异步加载内容可能缺失）"
                        .to_string(),
                ),
            })
        }
        Err(static_err) => Err(format!(
            "未找到 Edge / Chrome 浏览器，静态抓取也失败：{static_err}"
        )),
    }
}

/// 静态抓取（不渲染 JS）：复用 `netget` 的 HTTPS GET（不跟随重定向、响应体上限）
fn fetch_static(url: &HttpsUrl) -> Result<String, String> {
    let response = crate::netget::get(url, MAX_STATIC_BODY)?;
    Ok(String::from_utf8_lossy(&response.body).into_owned())
}

/* -------------------------------------------------------------------------- */
/* 无头浏览器进程                                                              */
/* -------------------------------------------------------------------------- */

/// 候选浏览器路径：环境变量 `DESKTOPPET_BROWSER` 优先，其后是各平台常见安装位置
fn candidate_browsers() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(explicit) = std::env::var("DESKTOPPET_BROWSER") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            out.push(PathBuf::from(trimmed));
        }
    }
    #[cfg(target_os = "windows")]
    {
        for key in ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"] {
            if let Ok(root) = std::env::var(key) {
                let root = root.trim();
                if root.is_empty() {
                    continue;
                }
                let root = Path::new(root);
                out.push(
                    root.join("Microsoft")
                        .join("Edge")
                        .join("Application")
                        .join("msedge.exe"),
                );
                out.push(
                    root.join("Google")
                        .join("Chrome")
                        .join("Application")
                        .join("chrome.exe"),
                );
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        out.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
        out.push(PathBuf::from(
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for path in [
            "/usr/bin/google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/microsoft-edge",
        ] {
            out.push(PathBuf::from(path));
        }
    }
    out
}

/// 找到本机可用的 Chromium 内核浏览器
pub fn find_browser() -> Option<PathBuf> {
    candidate_browsers().into_iter().find(|path| path.is_file())
}

fn unique_profile_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("desktoppet-webread-{}-{nanos}", std::process::id()))
}

/// 用无头浏览器打开页面并返回渲染后的 HTML（`--dump-dom`）
fn dump_dom(browser: &Path, url: &str, wait_ms: u64) -> Result<String, String> {
    let profile_dir = unique_profile_dir();
    std::fs::create_dir_all(&profile_dir)
        .map_err(|e| format!("创建临时浏览器配置目录失败：{e}"))?;

    let mut cmd = Command::new(browser);
    cmd.arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--disable-background-networking")
        .arg("--disable-component-update")
        .arg("--disable-sync")
        .arg("--disable-default-apps")
        .arg("--mute-audio")
        .arg("--hide-scrollbars")
        .arg("--window-size=1280,1600")
        .arg(format!("--user-data-dir={}", profile_dir.display()));
    if wait_ms > 0 {
        cmd.arg(format!("--virtual-time-budget={wait_ms}"));
    }
    cmd.arg("--dump-dom")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：不要闪出控制台窗口
        cmd.creation_flags(0x0800_0000);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动无头浏览器失败：{e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取无头浏览器输出".to_string())?;
    // 必须并发读 stdout：DOM 可能超过管道缓冲区，先等进程退出会卡死
    let reader = std::thread::spawn(move || -> (Vec<u8>, bool) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        let mut stdout = stdout;
        let mut truncated = false;
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if buf.len() < MAX_DUMP_BYTES {
                        let room = MAX_DUMP_BYTES - buf.len();
                        buf.extend_from_slice(&chunk[..n.min(room)]);
                    }
                    if buf.len() >= MAX_DUMP_BYTES {
                        truncated = true;
                    }
                }
                Err(_) => break,
            }
        }
        (buf, truncated)
    });

    let deadline = Instant::now() + Duration::from_millis(wait_ms + RENDER_TIMEOUT_MARGIN_MS);
    let mut timed_out = false;
    let mut exit_code: Option<i32> = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let (bytes, truncated_html) = reader.join().unwrap_or((Vec::new(), false));
    let _ = std::fs::remove_dir_all(&profile_dir);

    if timed_out {
        let secs = (wait_ms + RENDER_TIMEOUT_MARGIN_MS) / 1000;
        return Err(format!("无头浏览器渲染超时（{secs} 秒），已终止"));
    }
    let mut html = String::from_utf8_lossy(&bytes).into_owned();
    if html.trim().is_empty() {
        return Err(match exit_code {
            Some(code) => format!("无头浏览器没有返回页面内容（退出码 {code}）"),
            None => "无头浏览器没有返回页面内容".to_string(),
        });
    }
    if truncated_html {
        // 截断后的尾部可能切在实体或标签中间，补个闭合以免解析器把尾巴当正文
        html.push_str("\n</body></html>");
    }
    Ok(html)
}

/* -------------------------------------------------------------------------- */
/* HTML → 正文文本                                                             */
/* -------------------------------------------------------------------------- */

/// 整段跳过的非正文标签（内容不是可见文字）
const SKIP_TAGS: &[&str] = &[
    "script", "style", "noscript", "template", "svg", "canvas", "iframe", "object", "audio",
    "video",
];

/// 会另起一段的块级标签
const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "html",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tr",
    "ul",
];

fn is_block_tag(name: &str) -> bool {
    BLOCK_TAGS.contains(&name)
}

fn clip_title(title: &str) -> String {
    let flat: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > MAX_TITLE_CHARS {
        format!(
            "{}…",
            flat.chars().take(MAX_TITLE_CHARS).collect::<String>()
        )
    } else {
        flat
    }
}

/// 抽取 `<title>` 与正文纯文本（纯函数，便于单测）
fn extract_text(html: &str) -> (String, String) {
    let mut out = String::new();
    let mut title = String::new();
    let mut i = 0usize;
    let mut skip_until: Option<String> = None;

    while i < html.len() {
        if let Some(tag) = skip_until.clone() {
            let needle = format!("</{tag}");
            if let Some(rel) = find_ascii_ci(&html[i..], &needle) {
                let abs = i + rel;
                match html[abs..].find('>') {
                    Some(gt) => i = abs + gt + 1,
                    None => i = html.len(),
                }
                skip_until = None;
            } else {
                i = html.len();
            }
            continue;
        }

        let Some(lt_rel) = html[i..].find('<') else {
            out.push_str(&html[i..]);
            break;
        };
        let lt = i + lt_rel;
        if lt > i {
            out.push_str(&html[i..lt]);
        }
        let tail = &html[lt..];
        if let Some(comment) = tail.strip_prefix("<!--") {
            match comment.find("-->") {
                Some(end) => i = lt + 4 + end + 3,
                None => break,
            }
            continue;
        }
        if tail.starts_with("<!") || tail.starts_with("<?") {
            match tail.find('>') {
                Some(end) => i = lt + end + 1,
                None => break,
            }
            continue;
        }
        let Some(gt_rel) = find_tag_end(tail) else {
            break;
        };
        let raw_tag = &tail[1..gt_rel];
        i = lt + gt_rel + 1;

        let trimmed = raw_tag.trim_start();
        let closing = trimmed.starts_with('/');
        let name_part = if closing { &trimmed[1..] } else { trimmed };
        let name: String = name_part
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if name.is_empty() {
            continue;
        }

        if closing {
            if is_block_tag(&name) {
                out.push('\n');
            }
            continue;
        }

        let self_closing = trimmed.trim_end().ends_with('/');
        if SKIP_TAGS.contains(&name.as_str()) {
            if !self_closing {
                skip_until = Some(name);
            }
            continue;
        }
        if name == "title" {
            if !self_closing {
                if let Some(rel) = find_ascii_ci(&html[i..], "</title") {
                    let content = &html[i..i + rel];
                    if title.is_empty() {
                        title = decode_entities(content);
                    }
                    match html[i + rel..].find('>') {
                        Some(gt) => i = i + rel + gt + 1,
                        None => i = html.len(),
                    }
                } else {
                    i = html.len();
                }
            }
            continue;
        }

        match name.as_str() {
            "br" => out.push('\n'),
            "hr" => out.push('\n'),
            "li" => {
                out.push('\n');
                out.push_str("- ");
            }
            "td" | "th" => out.push(' '),
            _ => {
                if is_block_tag(&name) {
                    out.push('\n');
                }
            }
        }
    }

    let decoded = decode_entities(&out);
    let text = normalize_text(&decoded);
    (title, text)
}

/// 找标签结束的 `>`：跳过单双引号里的属性值
fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (idx, ch) in s.char_indices() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '>' => return Some(idx),
                _ => {}
            },
        }
    }
    None
}

/// ASCII 大小写不敏感的子串查找（返回原串里的字节下标）
fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

/// 常见 HTML 实体与数字实体解码；不认识的实体保持原样
fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&idx| idx <= 16) {
            if let Some(decoded) = decode_entity(&after[..semi]) {
                out.push_str(&decoded);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    let named = match entity {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        "nbsp" | "ensp" | "emsp" | "thinsp" => Some(" "),
        "mdash" => Some("—"),
        "ndash" => Some("–"),
        "hellip" => Some("…"),
        "copy" => Some("©"),
        "reg" => Some("®"),
        "trade" => Some("™"),
        "middot" => Some("·"),
        "bull" => Some("•"),
        "laquo" => Some("«"),
        "raquo" => Some("»"),
        "ldquo" => Some("“"),
        "rdquo" => Some("”"),
        "lsquo" => Some("‘"),
        "rsquo" => Some("’"),
        "times" => Some("×"),
        "divide" => Some("÷"),
        "plusmn" => Some("±"),
        "deg" => Some("°"),
        "euro" => Some("€"),
        "pound" => Some("£"),
        "yen" => Some("¥"),
        "sect" => Some("§"),
        "para" => Some("¶"),
        "larr" => Some("←"),
        "rarr" => Some("→"),
        _ => None,
    };
    if let Some(ch) = named {
        return Some(ch.to_string());
    }
    let num = entity.strip_prefix('#')?;
    let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        num.parse::<u32>().ok()?
    };
    let ch = char::from_u32(code)?;
    if ch.is_control() && ch != '\n' && ch != '\t' {
        return None;
    }
    Some(ch.to_string())
}

/// 折叠空白：行内连续空白收成一个空格，空行最多保留一个分隔
fn normalize_text(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        let mut collapsed = String::new();
        let mut pending_space = false;
        for ch in line.chars() {
            if ch.is_whitespace() || ch == '\u{feff}' {
                if !collapsed.is_empty() {
                    pending_space = true;
                }
            } else {
                if pending_space {
                    collapsed.push(' ');
                    pending_space = false;
                }
                collapsed.push(ch);
            }
        }
        if collapsed.is_empty() {
            if !lines.is_empty() && !lines.last().map(|l| l.is_empty()).unwrap_or(true) {
                lines.push(String::new());
            }
        } else {
            lines.push(collapsed);
        }
    }
    while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines.join("\n")
}

/* -------------------------------------------------------------------------- */
/* 单测                                                                        */
/* -------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_readable_text_and_title() {
        let html = r#"<!DOCTYPE html>
<html><head><title>示例 &amp; 标题</title>
<style>.x{color:red}</style>
<script>var secret = "<div>not text</div>";</script>
</head>
<body>
  <nav><a href="/">首页</a></nav>
  <article>
    <h1>主标题</h1>
    <p>第一段&nbsp;内容，<b>加粗</b>文字。</p>
    <ul><li>条目一</li><li>条目二</li></ul>
    <p>第二段 &mdash; 结尾 &hellip; &lt;不是标签&gt;</p>
  </article>
  <footer>版权 © 2026</footer>
</body></html>"#;
        let (title, text) = extract_text(html);
        assert_eq!(title, "示例 & 标题");
        assert!(!text.contains("not text"), "script 内容不应出现在正文里");
        assert!(!text.contains("color:red"), "style 内容不应出现在正文里");
        assert!(text.contains("主标题"));
        assert!(text.contains("第一段 内容，加粗文字。"));
        assert!(text.contains("- 条目一"));
        assert!(text.contains("- 条目二"));
        assert!(text.contains("第二段 — 结尾 … <不是标签>"));
        assert!(text.contains("版权 © 2026"));
        // 不会出现连续多个空行
        assert!(!text.contains("\n\n\n"));
    }

    #[test]
    fn decodes_numeric_entities_and_ignores_unknown() {
        assert_eq!(decode_entities("&#20013;&#x6587;"), "中文");
        assert_eq!(decode_entities("A &unknown; B"), "A &unknown; B");
        assert_eq!(
            decode_entities("1 &lt; 2 &amp;&amp; 3 &gt; 2"),
            "1 < 2 && 3 > 2"
        );
        assert_eq!(decode_entities("&copy;&reg;&trade;"), "©®™");
    }

    #[test]
    fn handles_attributes_with_gt_and_self_closing() {
        let html = r#"<div title="a > b">可见<img src="x.png" alt="图"/>文字<br>下一行</div>"#;
        let (_, text) = extract_text(html);
        assert!(text.contains("可见文字"));
        assert!(text.contains("下一行"));
        assert!(!text.contains("x.png"));
    }

    #[test]
    fn empty_html_yields_empty_text() {
        let (title, text) = extract_text("");
        assert!(title.is_empty());
        assert!(text.is_empty());
        let (title, text) = extract_text("<html><body><script>only()</script></body></html>");
        assert!(title.is_empty());
        assert!(text.is_empty());
    }

    #[test]
    fn browser_paths_include_env_override_first() {
        // 只检查候选顺序逻辑，不依赖本机是否装有浏览器
        let saved = std::env::var_os("DESKTOPPET_BROWSER");
        std::env::set_var("DESKTOPPET_BROWSER", "D:/fake/browser.exe");
        let list = candidate_browsers();
        assert_eq!(
            list.first().map(|p| p.to_string_lossy().to_string()),
            Some("D:/fake/browser.exe".to_string())
        );
        match saved {
            Some(value) => std::env::set_var("DESKTOPPET_BROWSER", value),
            None => std::env::remove_var("DESKTOPPET_BROWSER"),
        }
    }

    #[test]
    #[ignore = "需要本机 Edge / Chrome 与网络，手动验证时运行"]
    fn renders_async_page_with_headless_browser() {
        let url = crate::petwidget::parse_https("https://quotes.toscrape.com/js/").unwrap();
        let page = render(&url, 6_000).unwrap();
        assert!(page.fallback_reason.is_none(), "本机应有可用浏览器");
        assert_eq!(page.title, "Quotes to Scrape");
        assert!(
            page.text.contains("Albert Einstein"),
            "异步加载的引文应出现在正文里：{}",
            &page.text[..page.text.len().min(300)]
        );
    }
}
