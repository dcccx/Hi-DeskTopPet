//! 拖拽落地的 ghost 窗口（docs/11 §6）
//!
//! 「像手机添加组件」的手感：卡片按住 120ms 起拖 → 一个半透明小胶囊跟着光标走 →
//! 松手处就是新实例的位置。
//!
//! **为什么 ghost 是独立窗口，不是库窗口里画一个绝对定位的 div**：
//! 光标要能拖出库窗口的范围，而 webview 内画的元素出不了窗口边界。
//!
//! **为什么用 Win32 轮询而不是前端 `pointermove`**：鼠标一旦离开库窗口，前端就收不到
//! move 事件了（webview 没法捕获指针）。16ms 一次的 `GetCursorPos` 是这类
//! 「拖到任意位置放」唯一可靠的做法。
//!
//! 松手判定用 `GetAsyncKeyState(VK_LBUTTON)`：ghost 设了点击穿透，左键事件本来就
//! 落到桌面上，前端拿不到；只有轮询按键状态能知道用户什么时候松手。

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{
    webview::WebviewWindowBuilder, AppHandle, Emitter, Manager, PhysicalPosition, Runtime,
};
use tauri_utils::config::WebviewUrl;

use crate::commands::widgets;
use crate::widgets as widget_model;

/// ghost 窗口的 label（刻意不在 `widget-` 前缀下，免得被位置回写逻辑当成实例）
pub const GHOST_LABEL: &str = "widget-ghost";
/// ghost 窗口尺寸（逻辑像素）
pub const GHOST_SIZE: (f64, f64) = (132.0, 40.0);
/// 采样周期：与显示器刷新同量级，肉眼看不出延迟
const SAMPLE_MS: u64 = 16;
/// 最长拖拽时间：超过就当用户忘了松手，自动取消
const MAX_DRAG: Duration = Duration::from_secs(45);

/// 有没有正在进行的拖拽
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// 拖拽结束事件（发给 library 窗口）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DragEnd {
    ok: bool,
    message: String,
}

/// 开始拖拽：建 ghost 窗口 + 起采样线程
pub fn begin<R: Runtime>(app: &AppHandle<R>, kind: String, title: String) -> Result<(), String> {
    if widget_model::capability(&kind).is_none() {
        return Err(format!("不认识的小工具类型：{kind}"));
    }

    // 上一次没收干净（连续快速拖两次）时先销毁旧的，避免两个 ghost 抢着跟随光标
    destroy(app);
    ACTIVE.store(true, Ordering::SeqCst);

    let url = format!(
        "index.html?win=ghost&kind={kind}&title={}",
        percent_encode(&title)
    );
    let ghost = WebviewWindowBuilder::new(app, GHOST_LABEL, WebviewUrl::App(url.into()))
        .title("Hi-DesktopPet — 拖动中")
        .inner_size(GHOST_SIZE.0, GHOST_SIZE.1)
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .visible(false)
        // 不抢焦点：用户还按着鼠标在库窗口里，焦点一跑键盘事件全乱
        .focused(false)
        .zoom_hotkeys_enabled(false)
        .additional_browser_args(&crate::windows::browser_args())
        .build()
        .map_err(|e| {
            ACTIVE.store(false, Ordering::SeqCst);
            format!("创建拖拽预览失败：{e}")
        })?;

    // 必须穿透：不穿透的话点击落在 ghost 上，桌面上什么都点不到，
    // 而且松手事件会被 ghost 自己吃掉
    let _ = ghost.set_ignore_cursor_events(true);

    let handle = app.clone();
    thread::spawn(move || run_loop(handle, kind));
    Ok(())
}

/// 取消拖拽（前端按 Esc 时调）
pub fn cancel<R: Runtime>(app: &AppHandle<R>) {
    if ACTIVE.swap(false, Ordering::SeqCst) {
        finish(app, None, None);
    }
}

/// 采样线程主体
fn run_loop<R: Runtime>(app: AppHandle<R>, kind: String) {
    let started = Instant::now();
    loop {
        thread::sleep(Duration::from_millis(SAMPLE_MS));

        if !ACTIVE.load(Ordering::SeqCst) {
            return;
        }
        if started.elapsed() > MAX_DRAG {
            log::info!("ghost: 拖拽超时，取消");
            ACTIVE.store(false, Ordering::SeqCst);
            finish(&app, Some(&kind), None);
            return;
        }

        let Some((cx, cy)) = cursor_pos() else {
            ACTIVE.store(false, Ordering::SeqCst);
            finish(&app, Some(&kind), None);
            return;
        };

        if key_down(VK_ESCAPE) {
            log::info!("ghost: Esc 取消拖拽");
            ACTIVE.store(false, Ordering::SeqCst);
            finish(&app, Some(&kind), None);
            return;
        }

        if !key_down(VK_LBUTTON) {
            ACTIVE.store(false, Ordering::SeqCst);
            finish(&app, Some(&kind), Some((cx, cy)));
            return;
        }

        // 跟随光标：窗口中心贴着指针，视觉上胶囊「挂在」鼠标上
        if let Some(ghost) = app.get_webview_window(GHOST_LABEL) {
            let scale = ghost.scale_factor().unwrap_or(1.0);
            let x = cx as f64 - GHOST_SIZE.0 * scale / 2.0;
            let y = cy as f64 - GHOST_SIZE.1 * scale / 2.0;
            let _ = ghost.set_position(PhysicalPosition::new(x.round(), y.round()));
            if !ghost.is_visible().unwrap_or(false) {
                let _ = ghost.show();
            }
        }
    }
}

/// 结束：销毁 ghost，能落地就建实例，最后通知库窗口
fn finish<R: Runtime>(app: &AppHandle<R>, kind: Option<&str>, drop_point: Option<(i32, i32)>) {
    destroy(app);

    let mut payload = DragEnd {
        ok: false,
        message: "已取消".to_string(),
    };

    if let (Some(kind), Some((cx, cy))) = (kind, drop_point) {
        if point_in_window(app, "library", cx, cy) {
            // 松手点还在库窗口上 = 用户改主意了，不建实例
            // （也避免把窗口塞到库窗口自己底下，用户会以为没加上）
            log::info!("ghost: 松手落在库窗口内，取消");
        } else if let Some((monitor, lx, ly)) = spot_of(app, kind, cx, cy) {
            let result = tauri::async_runtime::block_on(widgets::add_impl(
                app,
                kind.to_string(),
                None,
                Some((lx, ly)),
                Some(monitor),
            ));
            match result {
                Ok(inst) => {
                    payload.ok = true;
                    payload.message = format!("已把「{}」放到桌面", inst.title);
                    log::info!("ghost: 落地 {}", inst.id);
                }
                Err(err) => {
                    log::warn!("ghost: 落地失败：{err}");
                    payload.message = err;
                }
            }
        } else {
            payload.message = "这个位置在屏幕外".to_string();
        }
    }

    let _ = app.emit_to("library", "widget:drag-end", payload);
}

/// 光标点 → (显示器名, 相对该显示器工作区的逻辑左上角)
///
/// 左上角取「光标 - 半个窗口」：让窗口中心落在光标上，用户才觉得「放哪就在哪」。
fn spot_of<R: Runtime>(
    app: &AppHandle<R>,
    kind: &str,
    cx: i32,
    cy: i32,
) -> Option<(String, f64, f64)> {
    let monitors = app.available_monitors().ok()?;
    let monitor = monitors
        .iter()
        .find(|m| {
            let pos = m.position();
            let size = m.size();
            cx >= pos.x
                && cx < pos.x + size.width as i32
                && cy >= pos.y
                && cy < pos.y + size.height as i32
        })
        .or_else(|| monitors.first())?;

    let scale = monitor.scale_factor();
    let area = *monitor.work_area();
    let (lx, ly) = widget_model::physical_to_logical(
        (area.position.x, area.position.y),
        scale,
        cx as f64,
        cy as f64,
    );

    let cap = widget_model::capability(kind)?;
    Some((
        monitor.name()?.clone(),
        lx - cap.sizing.w / 2.0,
        ly - cap.sizing.h / 2.0,
    ))
}

fn point_in_window<R: Runtime>(app: &AppHandle<R>, label: &str, x: i32, y: i32) -> bool {
    let Some(win) = app.get_webview_window(label) else {
        return false;
    };
    let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size()) else {
        return false;
    };
    x >= pos.x && x < pos.x + size.width as i32 && y >= pos.y && y < pos.y + size.height as i32
}

fn destroy<R: Runtime>(app: &AppHandle<R>) {
    if let Some(ghost) = app.get_webview_window(GHOST_LABEL) {
        let _ = ghost.destroy();
    }
}

/// 标题要放进 URL，先把 `&`、`#`、空格这几个会截断查询串的字符转义
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/* -------------------------------------------------------------------------- */
/* Win32                                                                       */
/* -------------------------------------------------------------------------- */

#[cfg(target_os = "windows")]
const VK_LBUTTON: i32 = 0x01;
#[cfg(target_os = "windows")]
const VK_ESCAPE: i32 = 0x1B;
#[cfg(not(target_os = "windows"))]
const VK_LBUTTON: i32 = 0;
#[cfg(not(target_os = "windows"))]
const VK_ESCAPE: i32 = 0;

#[cfg(target_os = "windows")]
fn cursor_pos() -> Option<(i32, i32)> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut point = POINT::default();
    // SAFETY: GetCursorPos 只写入我们提供的栈上 POINT
    unsafe { GetCursorPos(&mut point).ok()? };
    Some((point.x, point.y))
}

#[cfg(not(target_os = "windows"))]
fn cursor_pos() -> Option<(i32, i32)> {
    None
}

#[cfg(target_os = "windows")]
fn key_down(vk: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    // 返回 i16，最高位为 1 表示当前按下 —— 负数即最高位被置位
    // SAFETY: GetAsyncKeyState 只读全局键状态，不做指针访问
    unsafe { GetAsyncKeyState(vk) < 0 }
}

#[cfg(not(target_os = "windows"))]
fn key_down(_vk: i32) -> bool {
    false
}
