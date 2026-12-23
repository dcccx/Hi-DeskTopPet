//! 气泡台词窗口
//!
//! 为什么单独开一个窗口而不是塞进宠物窗口：
//!   气泡必须盖在宠物头顶，而宠物窗口已经收紧到角色包围盒。把气泡留在同一窗口里，
//!   就得把窗口临时撑高，那块多出来的透明区域会**挡住桌面点击**（穿透是窗口级的，
//!   没法只让一部分透明）。单独窗口可以整体 `ignore_cursor_events`，显示多久都不挡路。
//!
//! **窗口按需创建、用完即销毁**（内存优化）：
//!   常驻 3 个隐藏窗口等于常驻 3 个 WebView 渲染进程（实测约 190 MB）。
//!   现在首次说话时在后台线程建窗（`WebviewWindowBuilder::build()` 会向主线程派发并等待，
//!   不能阻塞主线程），页面 `Finished` 后由 `flush_pending_bubble` 投递积压台词；
//!   前端退场动画结束调用 `hide_bubble` 时隐藏并销毁窗口，下次再建。
//!   载荷在页面未挂好时先放进 `window.__bubblePending`，页面挂载后自己排空（同吐司）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};

use crate::windows;

/// 默认停留时长（毫秒）
const DEFAULT_DURATION_MS: u64 = 4200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BubblePayload {
    /// 递增序号：`hide_bubble` 用它挡住「旧气泡的隐藏晚到、把新气泡连窗销毁」的竞态
    pub seq: u64,
    pub text: String,
    pub duration_ms: u64,
    /// `above`（气泡在宠物上方，尾巴朝下）/ `below`（反之）
    pub placement: String,
    /// 尾巴尖相对气泡窗口左边缘的水平位置（逻辑像素）
    pub tail_x: f64,
}

#[derive(Default)]
struct BubbleState {
    /// 窗口已建好且页面加载完成，可直接投递
    ready: bool,
    /// 已有后台线程在建窗
    creating: bool,
    /// 建窗/加载期间积压的最新一条台词（新台词覆盖旧的，与前端「新台词打断旧的」一致）
    pending: Option<BubblePayload>,
}

fn state() -> &'static Mutex<BubbleState> {
    static STATE: OnceLock<Mutex<BubbleState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(BubbleState::default()))
}

/// 最近一次发出的气泡序号
static LAST_SEQ: AtomicU64 = AtomicU64::new(0);
static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);

/// 把台词注入气泡页面
///
/// 用 `eval` 而不是 `emit`：这个窗口收不到事件（IPC 本身正常，`get_config` 能调用，
/// 但 `listen('bubble:say')` 注册后事件始终不触发）。单目标窗口本来也不需要广播，
/// 直接调页面挂好的入口更直接；页面还没挂好时先放进 `__bubblePending`。
fn push_to_bubble<R: Runtime>(win: &WebviewWindow<R>, payload: &BubblePayload) {
    let Ok(json) = serde_json::to_string(payload) else {
        return;
    };
    let script = format!(
        "(function(){{var p={json};if(window.__bubbleSay){{window.__bubbleSay(p);}}else{{(window.__bubblePending=window.__bubblePending||[]).push(p);}}}})();"
    );
    if let Err(err) = win.eval(&script) {
        log::warn!("气泡注入失败: {err}");
    }
}

/// 后台建窗线程：建好后由 `on_page_load` 回调 `flush_pending_bubble`
fn spawn_create<R: Runtime>(app: AppHandle<R>) {
    std::thread::spawn(move || {
        if let Err(err) = windows::create_bubble_window(&app) {
            log::warn!("气泡窗口创建失败: {err}");
            let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
            st.creating = false;
            st.ready = false;
            st.pending = None;
        }
    });
}

/// 页面加载完成：把状态置为就绪并投递积压台词（由 `windows::create_bubble_window` 绑定）
///
/// **并发约定**：此回调由 WebView2 的 `NavigationCompleted` 在**主线程**触发。
/// `say_bubble`/`hide_bubble` 运行在命令线程，它们持有 `state()` 锁期间会调用
/// `place_bubble`/`eval` 这类阻塞等待主线程的窗口 API。若这里在持锁状态下做窗口操作，
/// 就会与命令线程形成「主线程等锁 ↔ 命令线程等主线程处理 getter」的互等死锁，
/// 表现为主线程彻底冻结（IPC/热键/菜单全失效，但 renderer 线程仍动画）。
/// 因此：`state()` 只用于状态判断/更新，窗口 I/O 一律放到锁外。
pub(crate) fn flush_pending_bubble<R: Runtime>(win: &WebviewWindow<R>) {
    enum Action {
        Destroy,
        Nothing,
        Deliver(BubblePayload),
    }
    let action = {
        let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
        if !st.creating && !st.ready && st.pending.is_none() {
            // 建窗期间已被 hide_bubble 取消：销毁，别留下常驻隐藏窗口
            Action::Destroy
        } else {
            st.creating = false;
            st.ready = true;
            match st.pending.take() {
                Some(payload) => Action::Deliver(payload),
                None => Action::Nothing,
            }
        }
    }; // 锁已释放

    match action {
        Action::Destroy => {
            let _ = win.destroy();
        }
        Action::Nothing => {}
        Action::Deliver(payload) => {
            let app = win.app_handle().clone();
            if let Err(err) = windows::place_bubble(&app) {
                log::warn!("气泡定位失败: {err}");
            }
            if let Err(err) = windows::show_without_focus(win) {
                log::warn!("气泡显示失败: {err}");
            }
            push_to_bubble(win, &payload);
        }
    }
}

/// 让宠物说一句话
///
/// 只做「定位 + 显示 + 注入」三件事，都是命令线程上安全的窗口操作。
/// 窗口不存在时在后台线程创建，本次调用立即返回 `ok:{placement}`（定位不依赖窗口实例）。
#[tauri::command]
pub fn say_bubble<R: Runtime>(
    app: AppHandle<R>,
    text: String,
    duration_ms: Option<u64>,
) -> Result<String, String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Ok("skip:empty".into());
    }

    // 宠物被隐藏时不弹气泡 —— 否则会出现「看不见人却在说话」
    let pet_visible = app
        .get_webview_window("pet")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    if !pet_visible {
        return Ok("skip:hidden".into());
    }

    let spot = windows::compute_bubble_spot(&app).map_err(|e| format!("place: {e}"))?;
    let placement = spot.placement;
    let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
    LAST_SEQ.store(seq, Ordering::SeqCst);
    let payload = BubblePayload {
        seq,
        text,
        duration_ms: duration_ms
            .unwrap_or(DEFAULT_DURATION_MS)
            .clamp(800, 30_000),
        placement: placement.to_string(),
        tail_x: spot.tail_x,
    };

    // 锁内只改状态、拿到「是否就绪」的快照；窗口 I/O（place/show/eval 都会
    // 阻塞等待主线程）放到锁外，避免与主线程 flush_pending_bubble 交叉死锁。
    // 用 Option 承载 payload：未就绪时移入 pending，就绪时留给快路径，满足借用检查。
    let mut payload = Some(payload);
    let ready = {
        let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
        if st.ready {
            true
        } else {
            // 未就绪：记下最新台词；没有建窗任务就起一个后台线程
            st.pending = payload.take();
            if !st.creating {
                st.creating = true;
                spawn_create(app.clone());
            }
            false
        }
    };

    if ready {
        // 窗口已就绪：走原来的「定位 → 显示 → 注入」快路径（全部在锁外）
        if let Some(bubble) = app.get_webview_window("bubble") {
            if let Err(err) = windows::place_bubble(&app) {
                log::warn!("气泡定位失败: {err}");
            }
            windows::show_without_focus(&bubble).map_err(|e| format!("show: {e}"))?;
            // ready 为真说明 payload 未被 take，unwrap 安全
            push_to_bubble(&bubble, payload.as_ref().unwrap());
        }
    }
    Ok(format!("ok:{placement}"))
}

/// 收起气泡（前端动画结束后调用）：隐藏并销毁窗口，释放 webview 内存
#[tauri::command]
pub fn hide_bubble<R: Runtime>(app: AppHandle<R>, seq: Option<u64>) -> Result<(), String> {
    let should_hide = {
        let mut st = state().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(seq) = seq {
            // 已有更新的气泡发出：这次 hide 是旧气泡晚到的请求，不能动新窗口
            if LAST_SEQ.load(Ordering::SeqCst) > seq {
                false
            } else {
                st.ready = false;
                st.creating = false;
                st.pending = None;
                true
            }
        } else {
            st.ready = false;
            st.creating = false;
            st.pending = None;
            true
        }
    }; // 锁已释放，窗口 I/O 放到锁外

    if should_hide {
        if let Some(win) = app.get_webview_window("bubble") {
            win.hide().map_err(|e| e.to_string())?;
            let _ = win.destroy();
        }
    }
    Ok(())
}
