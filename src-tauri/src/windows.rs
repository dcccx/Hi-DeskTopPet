//! 窗口管理
//!
//! 职责：
//!   - 创建固定窗口（pet / bubble / library / chat / settings）
//!   - 宠物窗口的透明、置顶、穿透属性控制
//!   - 窗口尺寸与位置（脚底锚定、工作区夹取、多显示器）
//!
//! 小工具（含坞）是**动态窗口**，走 `commands::widgets`，不在这张固定表里。

use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{
    webview::{PageLoadEvent, WebviewWindowBuilder},
    AppHandle, Manager, PhysicalPosition, PhysicalRect, PhysicalSize, Runtime,
};
use tauri_utils::config::WebviewUrl;

/// 宠物窗口距工作区右边缘的留白（逻辑像素）
const PET_MARGIN_RIGHT: f64 = 24.0;

/// WebView2 浏览器附加参数（所有窗口共用同一组；环境由第一个 webview 创建）
///
/// 前两项是 wry 默认参数（显式传参时会覆盖默认值，必须补回），`autoplay-policy`
/// 允许无手势自动播放宠物音效。后面三项是常驻内存优化（实测见
/// `docs/` 性能记录；功能与渲染表现不变）：
/// - `--single-process`：把 GPU / 网络 / 存储 / 渲染等子进程合并进主进程，
///   省掉 4~5 个子进程各自的固定开销（单进程下多窗口、iframe、小工具均正常）；
/// - `--disable-gpu`：软件渲染。单进程下**必须**同时加它，否则透明窗口
///   （气泡 / 吐司 / 审批）不绘制（`--in-process-gpu`、`--disable-gpu-compositing`
///   等组合同样会空白）；同时省掉 GPU 进程的共享内存；
/// - `--enable-low-end-device-mode`：收紧合成层 / 瓦片缓存上限，进一步压低
///   工作集（约 550 MB → 320 MB），动画与画质无可见差异。
///
/// 注意：WebView2 只认**首个 webview** 创建时的这组参数，所有窗口必须传同一组。
/// 排障时可用环境变量 `DP_WEBVIEW_ARGS` 追加参数（如 `--remote-debugging-port=9333`），
/// 不影响默认行为。
pub fn browser_args() -> String {
    let mut args = concat!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection ",
        "--autoplay-policy=no-user-gesture-required ",
        "--single-process --disable-gpu --enable-low-end-device-mode"
    )
    .to_string();
    if let Ok(extra) = std::env::var("DP_WEBVIEW_ARGS") {
        let extra = extra.trim();
        if !extra.is_empty() {
            args.push(' ');
            args.push_str(extra);
        }
    }
    args
}
/// 宠物窗口距工作区底边的留白（逻辑像素，接近「脚踩任务栏上沿」的观感）
const PET_MARGIN_BOTTOM: f64 = 8.0;

/// 宠物窗口最小边长（逻辑像素）。
/// 必须与 `min_inner_size` 一致 —— 否则 `set_size` 会被系统夹回 64，
/// 前端按自己的计算定位，就会与真实尺寸不一致。
pub const PET_MIN_SIDE: f64 = 64.0;

/// 气泡窗口的逻辑尺寸。取固定值而不是按文字量算：
/// 气泡是纯展示窗口且点击穿透，多出来的透明区域不影响桌面操作。
pub const BUBBLE_WIDTH: f64 = 300.0;
pub const BUBBLE_HEIGHT: f64 = 152.0;
/// 气泡与宠物头顶的重叠量（逻辑像素），让尾巴尖刚好搭在头上
const BUBBLE_TAIL_OVERLAP: f64 = 18.0;
/// 尾巴尖离气泡卡片最小水平距离（逻辑像素），避免贴到圆角上
const BUBBLE_TAIL_PAD: f64 = 16.0;

/// 气泡落位结果
#[derive(Debug, Clone, Copy)]
pub struct BubbleSpot {
    /// `above`（气泡在宠物上方，尾巴朝下）/ `below`（反之）
    pub placement: &'static str,
    /// 宠物中心相对气泡窗口左边缘的水平距离（逻辑像素）。
    /// 气泡被工作区夹取后可能与宠物不再同心，尾巴必须按这个值偏移才对准头顶。
    pub tail_x: f64,
}

/// 窗口角色
///
/// **坞不在这里**：M6 第 3 步起坞是容器型 widget（`widget-dock-1…9`），
/// 与其他小工具共用实例表与生命周期，见 `commands::widgets`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowRole {
    Pet,
    /// 小工具库：卡片网格，用来往桌面添加 widget（M6 前身是「小工具面板」）
    Library,
    Chat,
    Settings,
}

impl WindowRole {
    pub fn label(self) -> &'static str {
        match self {
            WindowRole::Pet => "宠物",
            WindowRole::Library => "小工具库",
            WindowRole::Chat => "聊天",
            WindowRole::Settings => "设置",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            WindowRole::Pet => "pet",
            WindowRole::Library => "library",
            WindowRole::Chat => "chat",
            WindowRole::Settings => "settings",
        }
    }
}

/// 各窗口的默认尺寸（逻辑像素）
fn default_size(role: WindowRole) -> (f64, f64) {
    match role {
        WindowRole::Pet => (320.0, 320.0),
        // 720×520 是按「左侧分类 168 + 两列 240 卡片」倒推的（docs/11 §5）
        WindowRole::Library => (720.0, 520.0),
        WindowRole::Chat => (400.0, 600.0),
        WindowRole::Settings => (900.0, 620.0),
    }
}

/// 创建宠物窗口：透明 + 置顶 + 不占任务栏 + 无阴影
///
/// R1 风险点：透明窗口在部分 DPI 缩放下会露出 1px 白边。
/// 缓解措施：
///   - `shadow(false)` 去掉 Tauri 给透明窗口加的默认阴影
///   - 前端 body/html 全部 `background: transparent`（见 src/styles/global.css）
///   - 不使用 border-radius + overflow:hidden 裁剪
pub fn create_pet_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if app.get_webview_window("pet").is_some() {
        return Ok(());
    }

    let (w, h) = default_size(WindowRole::Pet);

    WebviewWindowBuilder::new(app, "pet", WebviewUrl::App("index.html?win=pet".into()))
        .title("Hi-DesktopPet")
        .inner_size(w, h)
        .min_inner_size(64.0, 64.0)
        .always_on_top(true)
        .skip_taskbar(true)
        .transparent(true)
        .decorations(false)
        .resizable(false)
        // 先隐藏创建，等定位完成再显示，避免首帧在系统默认位置闪一下
        .visible(false)
        // 关闭阴影：Tauri 默认会给透明窗口加投影，投影边缘会露出灰边
        .shadow(false)
        // 关掉 WebView2 自带的 Ctrl+滚轮缩放：那个会把整个界面（含宠物）放大，
        // 抢掉我们「Ctrl+滚轮调不透明度」的输入。缩放由应用自己做。
        .zoom_hotkeys_enabled(false)
        .additional_browser_args(&browser_args())
        .build()?;

    Ok(())
}

/// 显示宠物窗口（定位完成后调用）
pub fn reveal_pet_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if let Some(win) = app.get_webview_window("pet") {
        win.show()?;
    }
    Ok(())
}

/// 创建普通窗口（library / chat / settings）
pub fn create_window<R: Runtime>(app: &AppHandle<R>, role: WindowRole) -> tauri::Result<()> {
    let label = role.as_str();
    if app.get_webview_window(label).is_some() {
        return Ok(());
    }

    let (w, h) = default_size(role);
    let url = format!("index.html?win={label}");

    // 先隐藏创建、定位后再显示：系统给的默认位置可能沿用它「上一次同尺寸窗口」的坐标，
    // 库窗口从 320 宽长到 720 后就有一半在屏幕外（实测只露出右边缘）。
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(format!("Hi-DesktopPet — {}", role.label()))
        .inner_size(w, h)
        .min_inner_size(280.0, 200.0)
        .visible(false)
        .additional_browser_args(&browser_args());

    builder = match role {
        // 面板类窗口：置顶但不占任务栏，半透明毛玻璃。
        // 必须 transparent：圆角与投影画在 css 里，窗口底色不透明就会在四角露出方块。
        // 库窗口可缩放（卡片网格要随宽度换列数），故单独给最小尺寸：
        // 再窄就只剩一列卡片、分类栏也挤，640 是「两列 + 分类栏」的下限。
        WindowRole::Library => builder
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .decorations(false)
            .transparent(true)
            .resizable(true)
            .min_inner_size(640.0, 440.0),
        WindowRole::Chat => builder
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .decorations(false)
            .transparent(true),
        // 设置窗口：普通窗口
        WindowRole::Settings => builder.resizable(true),
        WindowRole::Pet => unreachable!("pet window uses create_pet_window"),
    };

    let win = builder.build()?;

    // 首次出现的位置：屏幕中央（聊天窗例外：由 `apply_chat_form` 贴到宠物旁边）。
    // 之后用户拖到哪就一直在哪（窗口隐藏不销毁，不会再进来）。
    if matches!(role, WindowRole::Library | WindowRole::Settings) {
        let _ = win.center();
    }

    Ok(())
}

/// 显示窗口（不存在则创建）
pub fn show_window<R: Runtime>(app: &AppHandle<R>, role: WindowRole) -> tauri::Result<()> {
    // 先看窗口是否已存在：聊天窗首次打开要贴到宠物旁边，再次显示则保留用户拖到的位置
    let existed = app.get_webview_window(role.as_str()).is_some();
    create_window(app, role)?;
    if role == WindowRole::Chat {
        // 聊天窗两种形态（docs/02 §6.2）：显示前按配置摆好位置与尺寸。
        // 面板形态只在「首次创建 / 用户没手动拖过」时贴到宠物旁边，拖过就保留位置。
        let place_panel = !existed || !CHAT_PANEL_MANUAL.load(Ordering::SeqCst);
        if let Err(err) = apply_chat_form_with(app, None, place_panel) {
            log::warn!("聊天窗布局失败: {err}");
        }
    }
    if let Some(win) = app.get_webview_window(role.as_str()) {
        win.show()?;
        win.set_focus()?;
    }
    Ok(())
}

/// 在事件循环回调里、主线程上执行原生右键菜单的构建与弹出
///
/// **为什么不能直接在同步命令里 `win.popup_menu`**：
/// 同步命令跑在主线程的 WebView2 IPC 回调里。`popup_menu` 走
/// `run_on_main_thread`，而主线程上会命中「当前就是主线程」的直通捷径，于是
/// `TrackPopupMenu` 的模态循环不在 tao 的事件处理器（`call_event_handler`）内。
/// tao 只在事件处理器内部才缓冲其它线程投递的 `UserEvent`；模态菜单循环里不缓冲，
/// 后台线程的建窗请求（气泡 / 吐司 / 小工具 `build()` 派发到主线程的
/// `TaskWithEventLoop`）会被菜单的消息循环立刻取出来在主线程执行 —— wry 建
/// WebView2 进 `wait_with_pump` 等环境 / 控制器回调，在菜单模态状态下拿不到回调，
/// 卡死在 `GetMessageA`，主线程彻底冻结（IPC / 热键 / 菜单全失效），建窗线程
/// 也一直等主线程。
///
/// 这里先从 async 命令所在线程用 `spawn_blocking` 垫一层，再
/// `run_on_main_thread`：闭包由 tao 的事件处理器派发，`event_handler` 被取走，
/// 菜单打开期间其它线程的消息全部进 tao 的缓冲队列，菜单关闭后再按序执行。
/// 闭包仍把 `Result` 送回，因此与原先「命令挂到菜单关闭才返回」的语义一致。
pub async fn show_native_menu<R, F>(app: AppHandle<R>, f: F) -> Result<(), String>
where
    R: Runtime,
    F: FnOnce(&AppHandle<R>) -> Result<(), String> + Send + 'static,
{
    let task = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let app_main = app.clone();
        app.run_on_main_thread(move || {
            let _ = tx.send(f(&app_main));
        })
        .map_err(|e| format!("调度菜单到主线程失败：{e}"))?;
        rx.recv().map_err(|_| "主线程未返回菜单结果".to_string())?
    });
    match task.await {
        Ok(result) => result,
        Err(err) => Err(format!("菜单任务失败：{err}")),
    }
}

/// 切换窗口显示状态，返回切换后的可见性
pub fn toggle_window<R: Runtime>(app: &AppHandle<R>, role: WindowRole) -> tauri::Result<bool> {
    // 先记「窗口原本是否存在」再创建。
    // `create_window` 现在按 `visible(false)` 建，所以首次创建后 is_visible 是 false，
    // 这条 `existed` 判断依然要保留：它保证「第一次点菜单 = 打开，不是关掉」。
    let existed = app.get_webview_window(role.as_str()).is_some();
    create_window(app, role)?;
    let win = app
        .get_webview_window(role.as_str())
        .ok_or_else(|| window_not_found(role.as_str()))?;

    let visible = existed && win.is_visible().unwrap_or(false);
    if visible {
        win.hide()?;
        Ok(false)
    } else {
        win.show()?;
        Ok(true)
    }
}

/// 设置窗口位置（物理像素）
pub fn set_position<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
    x: f64,
    y: f64,
) -> tauri::Result<()> {
    let win = app
        .get_webview_window(label)
        .ok_or_else(|| window_not_found(label))?;
    win.set_position(PhysicalPosition::new(x, y))?;
    Ok(())
}

/// 获取窗口位置（物理像素）
pub fn get_position<R: Runtime>(app: &AppHandle<R>, label: &str) -> Option<(f64, f64)> {
    let win = app.get_webview_window(label)?;
    let pos = win.outer_position().ok()?;
    Some((pos.x as f64, pos.y as f64))
}

/// 取窗口所在显示器的工作区（物理像素，绝对坐标）
///
/// 为什么不用 `monitor.size()`：显示器尺寸包含任务栏 / 系统 Dock 所占区域，
/// 直接拿它算底边会把窗口压到任务栏下面（表现为「角色被裁掉一截」）。
/// Tauri 2.13 的 `Monitor::work_area()` 已经给出排除任务栏后的可用矩形；
/// 个别平台返回空矩形时，退化为「显示器原点 + 尺寸」。
fn work_area<R: Runtime>(
    app: &AppHandle<R>,
    win: &tauri::WebviewWindow<R>,
) -> Option<PhysicalRect<i32, u32>> {
    let monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())?;

    let area = *monitor.work_area();
    if area.size.width > 0 && area.size.height > 0 {
        return Some(area);
    }

    Some(PhysicalRect {
        position: *monitor.position(),
        size: *monitor.size(),
    })
}

/// 把窗口放到工作区右下角
///
/// 全程使用物理像素计算：`work_area` 与 `outer_size` 都是物理像素，
/// 只有「留白」是逻辑像素，按窗口缩放因子换算一次，避免逻辑/物理混算造成偏移。
pub fn move_to_bottom_right<R: Runtime>(app: &AppHandle<R>, label: &str) -> tauri::Result<()> {
    let win = app
        .get_webview_window(label)
        .ok_or_else(|| window_not_found(label))?;

    let Some(area) = work_area(app, &win) else {
        log::warn!("move_to_bottom_right: 取不到显示器工作区，跳过定位 ({label})");
        return Ok(());
    };

    let win_size = win.outer_size()?;
    let scale = win.scale_factor().unwrap_or(1.0);

    let margin_right = (PET_MARGIN_RIGHT * scale).round();
    let margin_bottom = (PET_MARGIN_BOTTOM * scale).round();

    let x = area.position.x as f64 + area.size.width as f64 - win_size.width as f64 - margin_right;
    let y =
        area.position.y as f64 + area.size.height as f64 - win_size.height as f64 - margin_bottom;

    win.set_position(PhysicalPosition::new(x, y))?;
    log::info!(
        "宠物窗口定位：工作区 {}x{} @({}, {})，窗口 {}x{}，缩放 {scale} → ({x}, {y})",
        area.size.width,
        area.size.height,
        area.position.x,
        area.position.y,
        win_size.width,
        win_size.height
    );
    Ok(())
}

/// 按内容调整宠物窗口尺寸（逻辑像素）
///
/// 两条约束：
///   1. **脚底中心不动** —— 放大时向上长、变宽时向两侧匀开，宠物不会因为换尺寸而
///      「跳」一下。桌宠的高度变化全部发生在角色头顶方向，观感才自然。
///   2. **夹在工作区内** —— 贴着屏幕右缘的宠物放大后中心不动会顶出屏幕，
///      所以最后按工作区矩形夹一次。
pub fn resize_pet_frame<R: Runtime>(
    app: &AppHandle<R>,
    width: f64,
    height: f64,
    keep_position: bool,
) -> tauri::Result<()> {
    let win = app
        .get_webview_window("pet")
        .ok_or_else(|| window_not_found("pet"))?;

    let scale = win.scale_factor().unwrap_or(1.0);
    let new_w = (width.clamp(PET_MIN_SIDE, 4096.0) * scale).round() as u32;
    let new_h = (height.clamp(PET_MIN_SIDE, 4096.0) * scale).round() as u32;

    let old_pos = win.outer_position()?;
    let old_size = win.outer_size()?;

    win.set_size(PhysicalSize::new(new_w, new_h))?;
    // 个别平台 set_size 之后 outer_size 不会立刻反馈，取一次当前值、失败就退回期望值
    let size = win.outer_size().unwrap_or(PhysicalSize::new(new_w, new_h));

    // 锚点策略：
    //   启动后的**第一次**重排沿用配置里的左上角 —— 那个坐标本来就是按上次的最终
    //   尺寸存的，而窗口是按默认 320×320 创建的。若这里按「底部中心」重算，
    //   差值 (320 - 实际宽)/2 会被每启动一次累加，宠物一路向右漂出屏幕（实测踩到）。
    //   之后的缩放才用底部中心锚定，脚底才不会乱跑。
    let (mut x, mut y) = if keep_position {
        (old_pos.x as f64, old_pos.y as f64)
    } else {
        let center_x = old_pos.x as f64 + old_size.width as f64 / 2.0;
        let bottom = old_pos.y as f64 + old_size.height as f64;
        (
            center_x - size.width as f64 / 2.0,
            bottom - size.height as f64,
        )
    };

    if let Some(area) = work_area(app, &win) {
        let min_x = area.position.x as f64;
        let min_y = area.position.y as f64;
        let max_x = min_x + area.size.width as f64 - size.width as f64;
        let max_y = min_y + area.size.height as f64 - size.height as f64;
        x = x.clamp(min_x, max_x.max(min_x));
        y = y.clamp(min_y, max_y.max(min_y));
    }

    win.set_position(PhysicalPosition::new(x.round(), y.round()))?;
    Ok(())
}

/// 创建气泡窗口：透明、置顶、不占任务栏、**点击穿透**
///
/// 气泡是纯展示窗口。必须穿透鼠标，否则它盖住的桌面按钮就点不到了 ——
/// 300×152 的透明矩形挡住一整块桌面，用户会以为是系统卡了。
pub fn create_bubble_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if app.get_webview_window("bubble").is_some() {
        return Ok(());
    }

    let win = WebviewWindowBuilder::new(
        app,
        "bubble",
        WebviewUrl::App("index.html?win=bubble".into()),
    )
    .title("Hi-DesktopPet")
    .inner_size(BUBBLE_WIDTH, BUBBLE_HEIGHT)
    .always_on_top(true)
    .skip_taskbar(true)
    .transparent(true)
    .decorations(false)
    .resizable(false)
    .visible(false)
    .shadow(false)
    // 不要抢焦点：说话不应该把用户正在输入的光标抢走。
    // 同 toast：只写 focused(false) 再次 show() 仍会激活，要 focusable(false)
    .focusable(false)
    .focused(false)
    .additional_browser_args(&browser_args())
    .on_page_load(|win, payload| {
        if payload.event() == PageLoadEvent::Finished {
            crate::commands::bubble::flush_pending_bubble(&win);
        }
    })
    .build()?;

    let _ = win.set_ignore_cursor_events(true);
    Ok(())
}

/// 气泡落位几何：(落位结果, 物理 x, 物理 y)
///
/// 气泡固定为 `BUBBLE_WIDTH × BUBBLE_HEIGHT`（逻辑像素），物理尺寸按宠物窗口缩放因子换算。
/// 不取 `bubble.outer_size()` 是为了让「窗口尚未创建」时也能先算出 `placement/tail_x`，
/// 使 `say_bubble` 可以立即返回 `ok:{placement}`（按需建窗后坐标与之一致）。
fn bubble_geometry<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<(BubbleSpot, f64, f64)> {
    let pet = app
        .get_webview_window("pet")
        .ok_or_else(|| window_not_found("pet"))?;

    let scale = pet.scale_factor().unwrap_or(1.0);
    let pet_pos = pet.outer_position()?;
    let pet_size = pet.outer_size()?;
    let bubble_w = (BUBBLE_WIDTH * scale).round();
    let bubble_h = (BUBBLE_HEIGHT * scale).round();
    let overlap = (BUBBLE_TAIL_OVERLAP * scale).round();

    let center_x = pet_pos.x as f64 + pet_size.width as f64 / 2.0;
    let mut x = center_x - bubble_w / 2.0;

    let above_y = pet_pos.y as f64 - bubble_h + overlap;
    let below_y = pet_pos.y as f64 + pet_size.height as f64 - overlap;

    let area = work_area(app, &pet);
    let top = area.map(|a| a.position.y as f64);
    let bottom = area.map(|a| (a.position.y + a.size.height as i32) as f64);

    let (mut y, placement) = match top {
        // 上方露不出至少一半气泡，就翻到脚下
        Some(top) if above_y < top + bubble_h * 0.35 => (below_y, "below"),
        _ => (above_y, "above"),
    };

    if let (Some(area), Some(bottom)) = (area, bottom) {
        let min_x = area.position.x as f64;
        let max_x = min_x + area.size.width as f64 - bubble_w;
        x = x.clamp(min_x, max_x.max(min_x));
        // 翻到下方时别越过任务栏
        if placement == "below" {
            y = y.min(bottom - bubble_h);
        }
    }

    // 夹取后气泡中心常常偏离宠物中心（宠物贴屏幕边缘时最明显），
    // 尾巴按宠物中心的真实相对位置走，不能简单取卡片中点。
    let width_css = bubble_w / scale;
    let tail_x = ((center_x - x) / scale).clamp(
        BUBBLE_TAIL_PAD,
        (width_css - BUBBLE_TAIL_PAD).max(BUBBLE_TAIL_PAD),
    );
    Ok((BubbleSpot { placement, tail_x }, x.round(), y.round()))
}

/// 计算气泡落位（不依赖气泡窗口实例）
pub fn compute_bubble_spot<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<BubbleSpot> {
    Ok(bubble_geometry(app)?.0)
}

/// 把气泡摆到宠物头顶（上方放不下就翻到脚下），返回尾巴朝向
///
/// 返回 `"above"` 表示气泡在宠物上方、尾巴朝下；`"below"` 反之。
pub fn place_bubble<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<BubbleSpot> {
    let bubble = app
        .get_webview_window("bubble")
        .ok_or_else(|| window_not_found("bubble"))?;
    let (spot, x, y) = bubble_geometry(app)?;
    bubble.set_position(PhysicalPosition::new(x, y))?;
    Ok(spot)
}

/// 全局吐司窗口的逻辑尺寸。
///
/// 窗口是**点击穿透且只读**的，固定大一点没有「挡鼠标」代价：380×420 足够
/// 叠 3 条各 4–5 行的文案（后端把文案压到 100 字符以内），不用按条数动态改尺寸。
pub const TOAST_WIDTH: f64 = 380.0;
pub const TOAST_HEIGHT: f64 = 420.0;
/// 吐司窗口距主屏工作区右下角的留白（逻辑像素）
const TOAST_MARGIN: f64 = 16.0;

/// 创建全局吐司窗口：透明、置顶、不占任务栏、**点击穿透 + 不抢焦点**
///
/// 它只承接跨窗口 / 后台 / 菜单动作这类没有归属窗口的提示（docs/02 §9）。
/// 没有按钮，所以整窗 `ignore_cursor_events(true)` 不会挡住下面的桌面；
/// 窗口同样在 `setup()` 里预创建 —— 运行时建窗口会卡死（见 commands/bubble.rs）。
pub fn create_toast_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if app.get_webview_window("toast").is_some() {
        return Ok(());
    }

    let win =
        WebviewWindowBuilder::new(app, "toast", WebviewUrl::App("index.html?win=toast".into()))
            .title("Hi-DesktopPet")
            .inner_size(TOAST_WIDTH, TOAST_HEIGHT)
            .always_on_top(true)
            .skip_taskbar(true)
            .transparent(true)
            .decorations(false)
            .resizable(false)
            .visible(false)
            .shadow(false)
            // 只读展示：不能把用户正在输入的光标抢走。
            // `focused(false)` 只管首次显示走 SW_SHOWNOACTIVATE，再次 `show()` 仍会激活；
            // 必须 `focusable(false)` 才会带 WS_EX_NOACTIVATE（2026-12-15 实机验出，见 pitfalls）
            .focusable(false)
            .focused(false)
            .zoom_hotkeys_enabled(false)
            .additional_browser_args(&browser_args())
            .on_page_load(|win, payload| {
                if payload.event() == PageLoadEvent::Finished {
                    crate::commands::toast::flush_pending_toast(&win);
                }
            })
            .build()?;

    let _ = win.set_ignore_cursor_events(true);
    Ok(())
}

/// 扩展权限审批窗口尺寸（逻辑像素）
pub const APPROVAL_WIDTH: f64 = 440.0;
pub const APPROVAL_HEIGHT: f64 = 360.0;

/// 创建扩展权限审批窗口：按需创建（首次审批时）、置顶、不占任务栏
///
/// 由 `permissions::show_approval_window` 在审批线程里调用（不能从主线程同步建窗，
/// 否则主线程等自己会死锁）；审批结束后隐藏并销毁，释放 webview 内存。
/// 与吐司不同，它需要用户点击（允许 / 拒绝），所以不能点击穿透、也不能
/// `focusable(false)`；用无边框透明窗 + 自绘卡片，居中显示。
pub fn create_approval_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if app.get_webview_window("approval").is_some() {
        return Ok(());
    }
    WebviewWindowBuilder::new(
        app,
        "approval",
        WebviewUrl::App("index.html?win=approval".into()),
    )
    .title("Hi-DesktopPet — 扩展权限确认")
    .inner_size(APPROVAL_WIDTH, APPROVAL_HEIGHT)
    .always_on_top(true)
    .skip_taskbar(true)
    .transparent(true)
    .decorations(false)
    .resizable(false)
    .visible(false)
    .shadow(false)
    .zoom_hotkeys_enabled(false)
    .additional_browser_args(&browser_args())
    .on_page_load(|win, payload| {
        if payload.event() == PageLoadEvent::Finished {
            crate::permissions::flush_pending_approval(&win);
        }
    })
    .build()?;
    Ok(())
}

/// 显示只读浮窗，但**不抢占前台焦点**
///
/// 为什么不能直接用 Tauri 的 `show()`：`focused(false)` 只在创建时用
/// `SW_SHOWNOACTIVATE` 显示一次，Tao 随后会把 DONT_FOCUS 标记清掉；之后每次
/// `show()` 走 `ShowWindow(SW_SHOW)`，即使窗口带 `WS_EX_NOACTIVATE` 也会把
/// 前台抢走（2026-12-15 实机验出：欢迎气泡与吐司都中招）。这里直接调
/// `SW_SHOWNOACTIVATE`；`focusable(false)` 仍保留，鼠标/激活也进不去。
pub fn show_without_focus<R: Runtime>(win: &tauri::WebviewWindow<R>) -> tauri::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
        let hwnd = win.hwnd()?;
        // ShowWindow 返回「之前是否可见」，失败不报错，这里只负责显示
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        win.show()
    }
}

/// 把吐司窗口摆到**主屏工作区**右下角
///
/// 为什么固定主屏而不是跟着宠物/光标走：这是应用级通知（类似系统通知），
/// 位置要稳定可预期；跟着鼠标跳会和服务于「窗口就地反馈」的气泡重叠。
/// 用物理像素计算，留白按缩放因子换算（同 `move_to_bottom_right`）。
pub fn place_toast<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let toast = app
        .get_webview_window("toast")
        .ok_or_else(|| window_not_found("toast"))?;

    let Some(monitor) = app.primary_monitor().ok().flatten() else {
        log::warn!("place_toast: 取不到主显示器工作区，跳过定位");
        return Ok(());
    };

    let work = *monitor.work_area();
    let area = if work.size.width > 0 && work.size.height > 0 {
        work
    } else {
        PhysicalRect {
            position: *monitor.position(),
            size: *monitor.size(),
        }
    };

    let scale = toast.scale_factor().unwrap_or(1.0);
    let win_size = toast.outer_size()?;
    let margin = (TOAST_MARGIN * scale).round();

    let x = area.position.x as f64 + area.size.width as f64 - win_size.width as f64 - margin;
    let y = area.position.y as f64 + area.size.height as f64 - win_size.height as f64 - margin;
    toast.set_position(PhysicalPosition::new(x.round(), y.round()))?;
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* 聊天窗两种形态（A1）                                                        */
/* -------------------------------------------------------------------------- */

/// 侧边面板形态尺寸（逻辑像素，与 `default_size(Chat)` 一致）
pub const CHAT_PANEL_WIDTH: f64 = 400.0;
pub const CHAT_PANEL_HEIGHT: f64 = 600.0;
/// 宠物头顶气泡形态：宽 340，高自适应（由前端量完内容高后 `chat_fit` 回报）
pub const CHAT_BUBBLE_WIDTH: f64 = 340.0;
pub const CHAT_BUBBLE_MIN_HEIGHT: f64 = 220.0;
pub const CHAT_BUBBLE_MAX_HEIGHT: f64 = 420.0;
/// 气泡未量到高度时的兜底
pub const CHAT_BUBBLE_DEFAULT_HEIGHT: f64 = 340.0;
/// 气泡与宠物头顶的重叠量（逻辑像素），让气泡像「长」在头上
const CHAT_BUBBLE_OVERLAP: f64 = 10.0;
/// 侧边面板形态与宠物之间的留白（逻辑像素）
const CHAT_PANEL_GAP: f64 = 12.0;

/// 用户手动拖过气泡后置 true：之后 `chat_fit` 只改高度、不再把气泡吸回宠物头顶；
/// 重新打开聊天窗或切换形态时由 `apply_chat_form` 复位
static CHAT_BUBBLE_MANUAL: AtomicBool = AtomicBool::new(false);
/// 用户手动拖过侧边面板后置 true：再次打开时保留用户拖到的位置；
/// 从未拖过则每次打开都重新贴到宠物旁边
static CHAT_PANEL_MANUAL: AtomicBool = AtomicBool::new(false);

/// 供前端按住聊天窗头部拖动时调用（按当前形态记录手动位置）
pub fn set_chat_bubble_manual(manual: bool) {
    if chat_form_from_config() == "bubble" {
        CHAT_BUBBLE_MANUAL.store(manual, Ordering::SeqCst);
    } else {
        CHAT_PANEL_MANUAL.store(manual, Ordering::SeqCst);
    }
}

/// 计算聊天气泡的落位（物理像素），返回 `(x, y, placement)`
///
/// 优先放在宠物头顶上方（像从头上冒出的气泡），上方露不出就翻到脚下；
/// 水平方向以宠物中心对齐并夹进工作区，垂直方向同样夹进工作区。
/// 单独抽成纯函数便于单测（真实窗口操作没法在单测里跑）。
pub fn chat_bubble_rect(
    pet_pos: (f64, f64),
    pet_size: (f64, f64),
    bubble_size: (f64, f64),
    area: Option<(f64, f64, f64, f64)>,
    scale: f64,
) -> (f64, f64, &'static str) {
    let (pet_x, pet_y) = pet_pos;
    let (pet_w, pet_h) = pet_size;
    let (win_w, win_h) = bubble_size;
    let overlap = (CHAT_BUBBLE_OVERLAP * scale).round();

    let center_x = pet_x + pet_w / 2.0;
    let mut x = center_x - win_w / 2.0;
    let above_y = pet_y - win_h + overlap;
    let below_y = pet_y + pet_h - overlap;

    let (mut y, placement) = match area {
        Some((_, ay, _, _)) if above_y < ay => (below_y, "below"),
        _ => (above_y, "above"),
    };

    if let Some((ax, ay, aw, ah)) = area {
        let max_x = ax + aw - win_w;
        x = x.max(ax).min(max_x.max(ax));
        if placement == "below" {
            y = y.min(ay + ah - win_h);
        }
        y = y.max(ay).min((ay + ah - win_h).max(ay));
    }
    (x.round(), y.round(), placement)
}

/// 计算侧边面板的落位（物理像素）：优先放宠物右侧，放不下翻到左侧，最后夹进工作区
///
/// 垂直方向以宠物中心对齐并夹进工作区 —— 宠物在屏幕右下角（默认位置）时，
/// 面板会自然出现在它左边、底边不越过任务栏。
pub fn chat_panel_rect(
    pet_pos: (f64, f64),
    pet_size: (f64, f64),
    chat_size: (f64, f64),
    area: Option<(f64, f64, f64, f64)>,
    scale: f64,
) -> (f64, f64) {
    let (pet_x, pet_y) = pet_pos;
    let (pet_w, pet_h) = pet_size;
    let (win_w, win_h) = chat_size;
    let gap = (CHAT_PANEL_GAP * scale).round();

    let mut x = pet_x + pet_w + gap;
    if let Some((ax, _, aw, _)) = area {
        if x + win_w > ax + aw {
            let left = pet_x - gap - win_w;
            x = if left >= ax {
                left
            } else {
                (ax + aw - win_w).max(ax)
            };
        }
    }

    let mut y = pet_y + pet_h / 2.0 - win_h / 2.0;
    if let Some((_, ay, _, ah)) = area {
        y = y.clamp(ay, (ay + ah - win_h).max(ay));
    }
    (x.round(), y.round())
}

fn chat_form_from_config() -> String {
    crate::commands::config::load_config()
        .ok()
        .and_then(|cfg| cfg.ai)
        .map(|ai| ai.chat_form)
        .unwrap_or_else(|| "panel".to_string())
}

/// 按当前配置把聊天窗摆成对应形态
///
/// `bubble_height` 是前端量到的气泡内容高度（逻辑像素）；省略时沿用当前窗口高度
/// （夹进气泡范围），这样窗口隐藏后再显示不会跳回兜底高度。
pub fn apply_chat_form<R: Runtime>(
    app: &AppHandle<R>,
    bubble_height: Option<f64>,
) -> tauri::Result<()> {
    // 切换形态 / 窗口挂载：两种形态都重新贴回宠物旁边，并清掉手动位置标记
    CHAT_PANEL_MANUAL.store(false, Ordering::SeqCst);
    apply_chat_form_with(app, bubble_height, true)
}

/// 气泡形态下只按内容高度重排（保留用户手动拖到的位置，不重置手动状态）
pub fn fit_chat_form<R: Runtime>(app: &AppHandle<R>, bubble_height: f64) -> tauri::Result<()> {
    let Some(chat) = app.get_webview_window("chat") else {
        return Ok(());
    };
    if chat_form_from_config() == "bubble" {
        place_chat_bubble(app, &chat, Some(bubble_height))
    } else {
        Ok(())
    }
}

fn apply_chat_form_with<R: Runtime>(
    app: &AppHandle<R>,
    bubble_height: Option<f64>,
    place_panel: bool,
) -> tauri::Result<()> {
    // 形态重排（首次显示 / 切换形态）会重置「手动拖过气泡」标记，气泡重新贴回宠物头顶
    CHAT_BUBBLE_MANUAL.store(false, Ordering::SeqCst);
    let Some(chat) = app.get_webview_window("chat") else {
        return Ok(());
    };
    if chat_form_from_config() == "bubble" {
        place_chat_bubble(app, &chat, bubble_height)
    } else {
        layout_chat_panel(app, &chat, place_panel)
    }
}

/// 面板形态：确保内尺寸为 400×600；`place` 为真时摆到宠物旁边（首次打开 / 从气泡切回）
fn layout_chat_panel<R: Runtime>(
    app: &AppHandle<R>,
    chat: &tauri::WebviewWindow<R>,
    place: bool,
) -> tauri::Result<()> {
    let scale = chat.scale_factor().unwrap_or(1.0).max(0.1);
    let size = chat.inner_size()?;
    let w = size.width as f64 / scale;
    let h = size.height as f64 / scale;
    let resized = (w - CHAT_PANEL_WIDTH).abs() > 2.0 || (h - CHAT_PANEL_HEIGHT).abs() > 2.0;
    let target_w = (CHAT_PANEL_WIDTH * scale).round();
    let target_h = (CHAT_PANEL_HEIGHT * scale).round();
    if resized {
        chat.set_size(PhysicalSize::new(target_w as u32, target_h as u32))?;
    }
    if !place && !resized {
        return Ok(());
    }

    let Some(pet) = app.get_webview_window("pet") else {
        let _ = chat.center();
        return Ok(());
    };
    let pet_pos = pet.outer_position()?;
    let pet_size = pet.outer_size()?;
    let area = work_area(app, &pet).map(|rect| {
        (
            rect.position.x as f64,
            rect.position.y as f64,
            rect.size.width as f64,
            rect.size.height as f64,
        )
    });
    let (x, y) = chat_panel_rect(
        (pet_pos.x as f64, pet_pos.y as f64),
        (pet_size.width as f64, pet_size.height as f64),
        (target_w, target_h),
        area,
        scale,
    );
    chat.set_position(PhysicalPosition::new(x, y))?;
    Ok(())
}

/// 气泡形态：设成 340 宽、按内容定高，并贴到宠物头顶（放不下翻到脚下）
fn place_chat_bubble<R: Runtime>(
    app: &AppHandle<R>,
    chat: &tauri::WebviewWindow<R>,
    bubble_height: Option<f64>,
) -> tauri::Result<()> {
    let scale = chat.scale_factor().unwrap_or(1.0).max(0.1);
    let current_h = chat.inner_size().ok().map(|s| s.height as f64 / scale);
    let logical_h = bubble_height
        .or(current_h)
        .filter(|h| h.is_finite())
        .unwrap_or(CHAT_BUBBLE_DEFAULT_HEIGHT)
        .clamp(CHAT_BUBBLE_MIN_HEIGHT, CHAT_BUBBLE_MAX_HEIGHT);

    let win_w = (CHAT_BUBBLE_WIDTH * scale).round() as u32;
    let win_h = (logical_h * scale).round() as u32;
    chat.set_size(PhysicalSize::new(win_w, win_h))?;

    // 用户手动拖过气泡：只调高度，保持当前位置
    if CHAT_BUBBLE_MANUAL.load(Ordering::SeqCst) {
        return Ok(());
    }

    let Some(pet) = app.get_webview_window("pet") else {
        // 没有宠物窗口时退回居中，至少不让聊天窗消失
        let _ = chat.center();
        return Ok(());
    };
    let pet_pos = pet.outer_position()?;
    let pet_size = pet.outer_size()?;
    let area = work_area(app, &pet).map(|rect| {
        (
            rect.position.x as f64,
            rect.position.y as f64,
            rect.size.width as f64,
            rect.size.height as f64,
        )
    });
    let (x, y, _placement) = chat_bubble_rect(
        (pet_pos.x as f64, pet_pos.y as f64),
        (pet_size.width as f64, pet_size.height as f64),
        (win_w as f64, win_h as f64),
        area,
        scale,
    );
    chat.set_position(PhysicalPosition::new(x, y))?;
    Ok(())
}

/// 构造「窗口不存在」错误
fn window_not_found(label: &str) -> tauri::Error {
    tauri::Error::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("窗口不存在: {label}"),
    ))
}

#[cfg(test)]
mod tests {
    use super::{chat_bubble_rect, chat_panel_rect};

    const AREA: Option<(f64, f64, f64, f64)> = Some((0.0, 0.0, 1920.0, 1080.0));

    #[test]
    fn chat_bubble_sits_above_pet_head_centered() {
        let (x, y, placement) =
            chat_bubble_rect((1000.0, 800.0), (300.0, 300.0), (340.0, 320.0), AREA, 1.0);
        assert_eq!(placement, "above");
        assert_eq!(x, 980.0, "以宠物中心 1150 对齐 340 宽气泡");
        assert_eq!(y, 800.0 - 320.0 + 10.0, "气泡底边压进头顶 10px");
    }

    #[test]
    fn chat_bubble_clamps_horizontally_to_work_area() {
        let (x, _, placement) =
            chat_bubble_rect((-200.0, 800.0), (300.0, 300.0), (340.0, 320.0), AREA, 1.0);
        assert_eq!(placement, "above");
        assert_eq!(x, 0.0, "宠物贴左缘时气泡夹到工作区内");

        let (x2, _, _) =
            chat_bubble_rect((1900.0, 800.0), (300.0, 300.0), (340.0, 320.0), AREA, 1.0);
        assert_eq!(x2, 1920.0 - 340.0);
    }

    #[test]
    fn chat_bubble_flips_below_when_no_room_above() {
        let (_, y, placement) =
            chat_bubble_rect((500.0, 20.0), (300.0, 300.0), (340.0, 320.0), AREA, 1.0);
        assert_eq!(placement, "below");
        assert_eq!(y, 20.0 + 300.0 - 10.0);
    }

    #[test]
    fn chat_bubble_clamps_vertically_in_small_area() {
        let area = Some((0.0, 0.0, 1000.0, 400.0));
        let (_, y, placement) =
            chat_bubble_rect((300.0, 20.0), (300.0, 360.0), (340.0, 320.0), area, 1.0);
        assert_eq!(placement, "below");
        assert_eq!(y, 80.0, "翻到脚下后不能压到工作区底边以下");
    }

    #[test]
    fn chat_panel_sits_right_of_pet_when_room() {
        let (x, y) = chat_panel_rect((400.0, 400.0), (300.0, 300.0), (400.0, 600.0), AREA, 1.0);
        assert_eq!(x, 712.0, "宠物右侧留 12px");
        assert_eq!(y, 250.0, "垂直以宠物中心对齐");
    }

    #[test]
    fn chat_panel_flips_left_near_right_edge_and_clamps_vertical() {
        let (x, y) = chat_panel_rect((1576.0, 752.0), (320.0, 320.0), (400.0, 600.0), AREA, 1.0);
        assert_eq!(x, 1576.0 - 12.0 - 400.0, "右侧放不下翻到宠物左侧");
        assert_eq!(y, 1080.0 - 600.0, "底边夹进工作区");
    }

    #[test]
    fn chat_panel_respects_dpi_scale() {
        let area = Some((0.0, 0.0, 2880.0, 1620.0));
        let (x, y) = chat_panel_rect((600.0, 600.0), (450.0, 450.0), (600.0, 900.0), area, 1.5);
        assert_eq!(x, 600.0 + 450.0 + 18.0);
        assert_eq!(y, 600.0 + 225.0 - 450.0);
    }

    #[test]
    fn chat_bubble_respects_dpi_scale() {
        // 1.5 倍缩放：全部按物理像素传参，重叠量 10×1.5=15
        let area = Some((0.0, 0.0, 2880.0, 1620.0));
        let (x, y, placement) =
            chat_bubble_rect((1500.0, 1200.0), (450.0, 450.0), (510.0, 480.0), area, 1.5);
        assert_eq!(placement, "above");
        assert_eq!(x, (1725.0 - 255.0_f64).round());
        assert_eq!(y, 1200.0 - 480.0 + 15.0);
    }
}
