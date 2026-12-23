//! 全局吐司（跨窗口 / 后台事件的通知宿主）
//!
//! 定位（docs/02 §9，M6 第 7 步路线 B）：
//!   - 窗口内能就地显示的反馈（坞撤销、库 flash、设置字段报错）留在各窗口；
//!   - 只给「没有归属窗口 / 跨窗口 / 菜单与后台动作」的事件用这个窗口。
//!
//! 因此它是**只读**的：没有按钮、整窗点击穿透、不抢焦点（同气泡窗口）。
//! 窗口**按需创建、队列排空即销毁**（同气泡窗口，见 `commands/bubble.rs` 头注释）：
//! 启动时不再常驻一个隐藏的 WebView 渲染进程。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};

use crate::windows;

#[derive(Default)]
struct ToastState {
    /// 窗口已建好且页面加载完成，可直接投递
    ready: bool,
    /// 已有后台线程在建窗
    creating: bool,
    /// 建窗/加载期间积压的吐司（按到达顺序）
    pending: Vec<ToastPayload>,
}

fn state() -> &'static Mutex<ToastState> {
    static STATE: OnceLock<Mutex<ToastState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ToastState::default()))
}

/// 后台建窗线程：建好后由 `on_page_load` 回调 `flush_pending_toast`
fn spawn_create<R: Runtime>(app: AppHandle<R>) {
    std::thread::spawn(move || {
        if let Err(err) = windows::create_toast_window(&app) {
            log::warn!("吐司窗口创建失败: {err}");
            let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
            st.creating = false;
            st.ready = false;
        }
    });
}

/// 页面加载完成：把状态置为就绪并投递积压吐司（由 `windows::create_toast_window` 绑定）
///
/// 同气泡：`state()` 只做状态判断/更新，窗口 I/O 一律放到锁外。
/// 此回调由 `NavigationCompleted` 在主线程触发，而 `toast_show_impl`/`hide_toast`
/// 在命令线程持锁调用阻塞主线程的窗口 API，持锁做 I/O 会造成主线程<->命令线程互等死锁。
pub(crate) fn flush_pending_toast<R: Runtime>(win: &WebviewWindow<R>) {
    enum Action {
        Destroy,
        Nothing,
        Deliver(Vec<ToastPayload>),
    }
    let action = {
        let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
        if !st.creating && !st.ready && st.pending.is_empty() {
            // 建窗期间窗口已被 hide_toast 取消：销毁，别留下常驻隐藏窗口
            Action::Destroy
        } else {
            st.creating = false;
            st.ready = true;
            let items: Vec<ToastPayload> = std::mem::take(&mut st.pending);
            if items.is_empty() {
                Action::Nothing
            } else {
                Action::Deliver(items)
            }
        }
    }; // 锁已释放

    match action {
        Action::Destroy => {
            let _ = win.destroy();
        }
        Action::Nothing => {}
        Action::Deliver(items) => {
            let app = win.app_handle().clone();
            if let Err(err) = windows::place_toast(&app) {
                log::warn!("吐司定位失败: {err}");
            }
            if let Err(err) = windows::show_without_focus(win) {
                log::warn!("吐司显示失败: {err}");
            }
            for payload in &items {
                push_to_toast(win, payload);
            }
        }
    }
}

/// 默认停留时长：普通 3s、错误 4s（docs/02 §9；与前端 `FEEDBACK_MS` 一致）
const DEFAULT_DURATION_MS: u64 = 3000;
const ERROR_DURATION_MS: u64 = 4000;
const MIN_DURATION_MS: u64 = 1200;
const MAX_DURATION_MS: u64 = 10_000;
/// 文案上限（按字符计）：吐司只放一句话，长错误应就地展示或看日志
const MAX_TEXT_CHARS: usize = 100;

static SEQ: AtomicU64 = AtomicU64::new(1);
/// 最近一次发出的吐司 id：`hide_toast` 用它挡「隐藏和新吐司擦肩」的竞态
static LAST_SHOWN: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastPayload {
    pub id: u64,
    pub level: String,
    pub text: String,
    pub duration_ms: u64,
}

fn normalize_level(raw: &str) -> &'static str {
    match raw {
        "success" => "success",
        "warning" => "warning",
        "error" | "danger" | "destructive" => "error",
        _ => "info",
    }
}

/// 清洗文案：折叠换行 / 连续空白成单个空格并去首尾；超长截断加省略号
fn clean_text(raw: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_whitespace() || ch.is_control() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    if out.chars().count() > MAX_TEXT_CHARS {
        let mut clipped: String = out.chars().take(MAX_TEXT_CHARS - 1).collect();
        clipped.push('…');
        clipped
    } else {
        out
    }
}

/// 组装一次吐司载荷；空文案返回 None（调用方当无事发生）
fn build_payload(
    id: u64,
    level: &str,
    text: &str,
    duration_ms: Option<u64>,
) -> Option<ToastPayload> {
    let text = clean_text(text);
    if text.is_empty() {
        return None;
    }
    let level = normalize_level(level);
    let default_ms = if level == "error" {
        ERROR_DURATION_MS
    } else {
        DEFAULT_DURATION_MS
    };
    let duration_ms = duration_ms
        .unwrap_or(default_ms)
        .clamp(MIN_DURATION_MS, MAX_DURATION_MS);
    Some(ToastPayload {
        id,
        level: level.to_string(),
        text,
        duration_ms,
    })
}

/// 把载荷注入吐司页面
///
/// 同气泡：这个窗口收不到 Tauri 事件，用 `eval` 调页面入口更直接。
/// 入口还没挂好（窗口刚建、页面还没执行到 effect）时先放进 `__toastPending`，
/// 页面挂好后自己排空，避免「启动头几条吐司丢了」的时序问题。
fn push_to_toast<R: Runtime>(win: &tauri::WebviewWindow<R>, payload: &ToastPayload) {
    let Ok(json) = serde_json::to_string(payload) else {
        return;
    };
    let script = format!(
        "(function(){{var p={json};if(window.__toastShow){{window.__toastShow(p);}}else{{(window.__toastPending=window.__toastPending||[]).push(p);}}}})();"
    );
    if let Err(err) = win.eval(&script) {
        log::warn!("吐司注入失败: {err}");
    }
}

/// 弹一条全局吐司（命令与其它 Rust 模块共用的泛型内核）
pub fn toast_show_impl<R: Runtime>(
    app: &AppHandle<R>,
    level: &str,
    text: &str,
    duration_ms: Option<u64>,
) -> Result<(), String> {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let Some(payload) = build_payload(id, level, text, duration_ms) else {
        return Ok(());
    };
    // 先记「最新 id」再显示：并发的 hide_toast 若看到更新的 id 会主动让路
    LAST_SHOWN.store(payload.id, Ordering::Relaxed);

    // 锁内只改状态、拿「是否就绪」快照；窗口 I/O 放到锁外，避免与主线程
    // flush_pending_toast 交叉死锁（详见 bubble.rs / flush_pending_toast 注释）。
    // 用 Option 承载 payload：未就绪时移入 pending，就绪时留给快路径，满足借用检查。
    let mut payload = Some(payload);
    let ready = {
        let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
        if st.ready {
            true
        } else {
            // 未就绪：入队并确保有建窗线程在跑；页面加载完成后统一投递
            st.pending.push(payload.take().unwrap());
            if !st.creating {
                st.creating = true;
                spawn_create(app.clone());
            }
            false
        }
    };

    if ready {
        // 窗口已就绪：定位 → 显示 → 注入（全部在锁外）
        if let Some(toast) = app.get_webview_window("toast") {
            windows::place_toast(app).map_err(|e| format!("定位失败：{e}"))?;
            windows::show_without_focus(&toast).map_err(|e| format!("显示失败：{e}"))?;
            // ready 为真说明 payload 未被 take，unwrap 安全
            push_to_toast(&toast, payload.as_ref().unwrap());
        }
    }
    Ok(())
}

/// 后端内部通知（菜单、托盘、后台）：失败只记日志，不反过来影响业务动作
pub fn notify<R: Runtime>(app: &AppHandle<R>, level: &str, text: impl AsRef<str>) {
    if let Err(err) = toast_show_impl(app, level, text.as_ref(), None) {
        log::warn!("全局吐司未弹出: {err}");
    }
}

/// 弹一条全局吐司
#[tauri::command]
pub fn toast_show<R: Runtime>(
    app: AppHandle<R>,
    level: String,
    text: String,
    duration_ms: Option<u64>,
) -> Result<(), String> {
    toast_show_impl(&app, &level, &text, duration_ms)
}

/// 前端队列排空后隐藏并销毁吐司窗口（下次弹出时按需重建，释放 webview 内存）
///
/// `last_id` 是前端刚刚退场最后一条的 id。若后端已经发出更新的吐司
/// （`LAST_SHOWN > last_id`），说明隐藏请求晚到了，直接返回不隐藏，
/// 免得把新吐司连着窗口一起藏掉。
#[tauri::command]
pub fn hide_toast<R: Runtime>(app: AppHandle<R>, last_id: Option<u64>) -> Result<(), String> {
    let should_hide = {
        let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(id) = last_id {
            if LAST_SHOWN.load(Ordering::Relaxed) > id {
                // 后端已发出更新的吐司：这次隐藏晚到了，不能藏掉新吐司
                false
            } else {
                st.ready = false;
                st.creating = false;
                st.pending.clear();
                true
            }
        } else {
            st.ready = false;
            st.creating = false;
            st.pending.clear();
            true
        }
    }; // 锁已释放，窗口 I/O 放到锁外

    if should_hide {
        if let Some(win) = app.get_webview_window("toast") {
            win.hide().map_err(|e| e.to_string())?;
            let _ = win.destroy();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_whitespace_text_is_skipped() {
        assert!(build_payload(1, "info", "", None).is_none());
        assert!(build_payload(1, "info", " \n\t ", None).is_none());
    }

    #[test]
    fn text_collapses_whitespace_and_controls() {
        let p = build_payload(2, "info", "  无法打开「Chrome」\n\t找不到程序  ", None).unwrap();
        assert_eq!(p.text, "无法打开「Chrome」 找不到程序");
    }

    #[test]
    fn text_is_truncated_by_chars_not_bytes() {
        let raw = "错".repeat(MAX_TEXT_CHARS + 10);
        let p = build_payload(3, "error", &raw, None).unwrap();
        assert_eq!(p.text.chars().count(), MAX_TEXT_CHARS);
        assert!(p.text.ends_with('…'));
        assert!(p.text.chars().take(MAX_TEXT_CHARS - 1).all(|c| c == '错'));
    }

    #[test]
    fn levels_are_normalized() {
        assert_eq!(
            build_payload(1, "success", "x", None).unwrap().level,
            "success"
        );
        assert_eq!(
            build_payload(1, "warning", "x", None).unwrap().level,
            "warning"
        );
        assert_eq!(
            build_payload(1, "danger", "x", None).unwrap().level,
            "error"
        );
        assert_eq!(
            build_payload(1, "unknown", "x", None).unwrap().level,
            "info"
        );
    }

    #[test]
    fn durations_default_by_level_and_clamp() {
        assert_eq!(
            build_payload(1, "info", "x", None).unwrap().duration_ms,
            3000
        );
        assert_eq!(
            build_payload(1, "success", "x", None).unwrap().duration_ms,
            3000
        );
        assert_eq!(
            build_payload(1, "error", "x", None).unwrap().duration_ms,
            4000
        );
        assert_eq!(
            build_payload(1, "info", "x", Some(1)).unwrap().duration_ms,
            1200
        );
        assert_eq!(
            build_payload(1, "info", "x", Some(99_999))
                .unwrap()
                .duration_ms,
            10_000
        );
        assert_eq!(
            build_payload(1, "info", "x", Some(5000))
                .unwrap()
                .duration_ms,
            5000
        );
    }
}
