//! 小工具的命令层：建窗 / 销毁 / 落位 / 位置回写
//!
//! 数据与几何在 `src/widgets.rs`，这里只做「跟窗口打交道」的部分。
//!
//! **窗口生命周期**（docs/11 §9.6）：
//!   - **懒创建**：添加时才建，不是启动时预建
//!   - **移除即销毁**：`destroy()` 而不是 `hide()`。隐藏的 webview 仍占着 renderer
//!     进程（实测每窗 65MB），只有销毁才会真正还给系统
//!   - **闲置销毁**留给第 3 步的宿主逻辑，这里先保证「加/删/显隐/位置」正确
//!
//! **坞是容器型 widget**（M6 第 3 步）：`widget-dock-1…9`，锚点默认贴宠物右侧，
//! 用户拖动过就落成 `free` 并记住坐标。判断「是用户拖的还是程序摆的」靠
//! `suppress_programmatic`（否则每次贴位都会把自己的锚点关掉）。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tauri::{
    webview::WebviewWindowBuilder, AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize,
    Runtime,
};
use tauri_utils::config::WebviewUrl;

use crate::widgets::{self, Rect, WidgetCapability, WidgetInstance};

/// 坞与宠物之间的间隙（逻辑像素）
const DOCK_GAP: f64 = 12.0;
/// 坞顶部留白：图标有 hover 放大，贴边会被窗口裁掉
const DOCK_PADDING: f64 = 6.0;
/// 程序摆放窗口后，多久内的 Moved 事件不算「用户拖动」
const PROGRAMMATIC_WINDOW: Duration = Duration::from_millis(240);

/// 窗口被拖动/缩放时的待写盘记录
struct Pending {
    monitor: Option<String>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// 最近一次移动事件时间：用来等拖动停下后再贴边吸附
    moved_at: Instant,
}

static PENDING: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
/// 程序自己 set_position 过的窗口：紧接着到来的 Moved 不能当用户拖动
static PROGRAMMATIC: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

fn pending() -> &'static Mutex<HashMap<String, Pending>> {
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}

fn programmatic() -> &'static Mutex<HashMap<String, Instant>> {
    PROGRAMMATIC.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 标一次「接下来这个窗口的移动是我自己摆的」
fn suppress_programmatic(label: &str) {
    let mut map = programmatic().lock().unwrap_or_else(|p| p.into_inner());
    map.insert(label.to_string(), Instant::now());
    // 顺手清掉过期项：这个表只用于短暂去抖，不该无限长
    map.retain(|_, at| at.elapsed() < PROGRAMMATIC_WINDOW);
}

fn was_programmatic(label: &str) -> bool {
    let map = programmatic().lock().unwrap_or_else(|p| p.into_inner());
    map.get(label)
        .map(|at| at.elapsed() < PROGRAMMATIC_WINDOW)
        .unwrap_or(false)
}

/* -------------------------------------------------------------------------- */
/* 显示器                                                                      */
/* -------------------------------------------------------------------------- */

/// 取显示器的工作区与缩放因子
///
/// 返回值都换算成**逻辑像素、相对工作区左上角**，与库里的坐标口径一致。
struct Area {
    name: Option<String>,
    origin: (i32, i32),
    scale: f64,
    logical_w: f64,
    logical_h: f64,
}

impl Area {
    fn rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.logical_w, self.logical_h)
    }

    fn to_physical(&self, x: f64, y: f64) -> (f64, f64) {
        widgets::logical_to_physical(self.origin, self.scale, x, y)
    }

    fn to_logical(&self, px: f64, py: f64) -> (f64, f64) {
        widgets::physical_to_logical(self.origin, self.scale, px, py)
    }
}

fn area_of(monitor: &tauri::Monitor) -> Area {
    let area = *monitor.work_area();
    let scale = monitor.scale_factor();
    Area {
        name: monitor.name().cloned(),
        origin: (area.position.x, area.position.y),
        scale,
        logical_w: area.size.width as f64 / scale,
        logical_h: area.size.height as f64 / scale,
    }
}

/// 按名字找显示器；找不到（拔了副屏 / 换了显卡）回落到主屏
fn area_by_name<R: Runtime>(app: &AppHandle<R>, name: Option<&str>) -> Option<Area> {
    let monitors = app.available_monitors().ok().unwrap_or_default();
    if let Some(name) = name {
        if let Some(found) = monitors
            .iter()
            .find(|m| m.name().map(|n| n.as_str()) == Some(name))
        {
            return Some(area_of(found));
        }
        log::info!("widget: 找不到显示器 {name}，回落主屏");
    }
    app.primary_monitor()
        .ok()
        .flatten()
        .or_else(|| monitors.first().cloned())
        .map(|m| area_of(&m))
}

/* -------------------------------------------------------------------------- */
/* 窗口                                                                        */
/* -------------------------------------------------------------------------- */

/// 坞贴宠物右侧的物理坐标
///
/// 沿用旧 `attach_to_pet` 的算法：右侧放不下就翻到左侧，竖直方向跟宠物底对齐
/// （脚底齐平），最后夹进工作区。取宠物所在显示器的工作区 —— 坞在哪块屏上
/// 由宠物决定，用户把宠物拖到副屏，坞要跟过去而不是留在主屏。
fn dock_spot<R: Runtime>(app: &AppHandle<R>, w_px: f64, h_px: f64) -> Option<(f64, f64)> {
    let pet = app.get_webview_window("pet")?;
    let pet_pos = pet.outer_position().ok()?;
    let pet_size = pet.outer_size().ok()?;
    let dpi = pet.scale_factor().unwrap_or(1.0);

    let gap_px = DOCK_GAP * dpi;
    let pad_px = DOCK_PADDING * dpi;

    let mut x = pet_pos.x as f64 + pet_size.width as f64 + gap_px;
    let mut y = pet_pos.y as f64 + pet_size.height as f64 - h_px - pad_px;

    if let Some(monitor) = pet.current_monitor().ok().flatten() {
        let area = monitor.work_area();
        let min_x = area.position.x as f64;
        let max_x = min_x + area.size.width as f64 - w_px;
        if x > max_x {
            x = pet_pos.x as f64 - w_px - gap_px;
        }
        let min_y = area.position.y as f64;
        let max_y = min_y + area.size.height as f64 - h_px;
        x = x.clamp(min_x, max_x.max(min_x));
        y = y.clamp(min_y, max_y.max(min_y));
    }

    Some((x.round(), y.round()))
}

/// 这个实例是不是「贴宠物」模式
fn follows_pet(inst: &WidgetInstance) -> bool {
    inst.kind == "dock" && widgets::config_anchor(&inst.config) == "follow-pet-right"
}

/// 某实例当前所在显示器的工作区（窗口存在以窗口为准，否则按库里记录的显示器名）
fn area_for<R: Runtime>(app: &AppHandle<R>, inst: &WidgetInstance) -> Option<Area> {
    app.get_webview_window(&inst.id)
        .and_then(|win| win.current_monitor().ok().flatten())
        .map(|m| area_of(&m))
        .or_else(|| area_by_name(app, inst.monitor.as_deref()))
}

/// 某实例在当前显示器下的可拖范围（逻辑像素）
fn limits_for<R: Runtime>(
    app: &AppHandle<R>,
    inst: &WidgetInstance,
    cap: &WidgetCapability,
) -> widgets::ResizeLimits {
    match area_for(app, inst) {
        Some(area) => widgets::resize_limits(&cap.sizing, area.logical_w, area.logical_h),
        // 取不到显示器就只按能力表夹（infinity 不收紧任何一档）
        None => widgets::resize_limits(&cap.sizing, f64::INFINITY, f64::INFINITY),
    }
}

/// 该坞在当前显示器下允许的最大列数（菜单/配置写入口径，与拖宽共用同一公式）
pub(crate) fn dock_max_cols<R: Runtime>(
    app: &AppHandle<R>,
    inst: &WidgetInstance,
    show_name: bool,
) -> u32 {
    match area_for(app, inst) {
        Some(area) => widgets::dock_cols_limit(area.logical_w, show_name),
        None => widgets::DOCK_COLS_MAX,
    }
}

/// 确保某个实例的窗口存在，并把位置、尺寸、显隐对齐到库里的值
fn ensure_window<R: Runtime>(app: &AppHandle<R>, inst: &WidgetInstance) -> Result<(), String> {
    let area = area_by_name(app, inst.monitor.as_deref())
        .ok_or_else(|| "取不到任何显示器工作区".to_string())?;

    let cap = widgets::capability(&inst.kind);
    let locked = widgets::config_bool(&inst.config, "locked");
    // 只有 `both` 类（时钟 / 系统状态 / 扩展）走系统原生缩放；坞走自绘右缘把手。
    // 锁定后窗口不可缩放（前端同时不挂拖动区，位置与大小一起锁住）。
    let native_resizable = cap.as_ref().map(|c| c.resizable == "both").unwrap_or(false) && !locked;
    let limits = cap
        .as_ref()
        .map(|c| widgets::resize_limits(&c.sizing, area.logical_w, area.logical_h));

    // 老库里的尺寸可能落在新能力范围外（例如系统状态旧高度 106 < 新下限 116），
    // 或换到更小显示器后超出工作区：先夹回范围再摆窗，顺手把纠正后的尺寸写回库。
    let (w, h) = match &limits {
        Some(lim) => (
            inst.w.clamp(lim.min_w, lim.max_w),
            inst.h.clamp(lim.min_h, lim.max_h),
        ),
        None => (inst.w, inst.h),
    };
    if (w - inst.w).abs() > 0.01 || (h - inst.h).abs() > 0.01 {
        let _ = widgets::save_bounds(&inst.id, inst.monitor.as_deref(), inst.x, inst.y, w, h);
    }
    let pw = (w * area.scale).round() as u32;
    let ph = (h * area.scale).round() as u32;

    // 贴宠物的坞不按库里的 x/y 摆：那对坐标只是「上次落点」，锚点在宠物身上
    let (px, py) = if follows_pet(inst) {
        dock_spot(app, pw as f64, ph as f64).unwrap_or_else(|| area.to_physical(inst.x, inst.y))
    } else {
        area.to_physical(inst.x, inst.y)
    };

    if let Some(win) = app.get_webview_window(&inst.id) {
        // 已存在：只对齐几何与显隐（用户刚拖过、或换屏后重排）
        //
        // `destroy()` 是**异步生效**的：刚隐藏完马上又显示时，`get_webview_window` 仍可能
        // 拿到那个正在销毁的窗口，此时 `set_size` 会失败。失败就当作「没有窗口」往下走
        // 重建，而不是把错误抛给调用方（表现会是「点了显示没反应」）。
        let sized = win
            .set_size(PhysicalSize::new(pw, ph))
            .and_then(|_| {
                suppress_programmatic(&inst.id);
                win.set_position(PhysicalPosition::new(px.round(), py.round()))
            })
            .is_ok();
        if sized {
            // 锁定/解锁状态可能来自库卡片或右键菜单；重贴时顺手对齐一次窗口属性
            let _ = win.set_resizable(native_resizable);
            if inst.visible {
                let _ = win.show();
            } else {
                // 「隐藏即销毁」：语义上这里不该有活窗口，真撞上就按同一语义收掉
                let _ = win.destroy();
            }
            return Ok(());
        }
        let _ = win.destroy();
    }

    // 先以隐藏态创建，再用物理像素精确摆位，最后才显示 —— 避免首帧闪在系统默认位置
    //
    // `maximizable/minimizable(false)`：可缩放的无边框窗口如果保留 WS_MAXIMIZEBOX，
    // 双击拖动区可能被系统当成「最大化」—— 小工具不需要最大化状态。
    let mut builder = WebviewWindowBuilder::new(
        app,
        &inst.id,
        WebviewUrl::App(format!("index.html?win=widget&id={}", inst.id).into()),
    )
    .title(&inst.title)
    .inner_size(w, h)
    .transparent(true)
    .decorations(false)
    .shadow(false)
    .skip_taskbar(true)
    .always_on_top(true)
    .resizable(native_resizable)
    .maximizable(false)
    .minimizable(false)
    .zoom_hotkeys_enabled(false)
    .visible(false)
    .additional_browser_args(&crate::windows::browser_args());

    // 最小/最大尺寸同时喂给 Windows 拖动热区：拖到边界时系统自己停住，不会先拖出去再回弹
    if let Some(lim) = limits {
        builder = builder
            .min_inner_size(lim.min_w, lim.min_h)
            .max_inner_size(lim.max_w, lim.max_h);
    }

    let win = builder
        .build()
        .map_err(|e| format!("创建 widget 窗口失败：{e}"))?;

    // Tauri 的 inner_size 是逻辑值，会按「创建时所在显示器」的缩放换算；
    // 跨屏、混合 DPI 下可能差一两个像素，这里用物理值再定一次
    win.set_size(PhysicalSize::new(pw, ph))
        .map_err(|e| e.to_string())?;
    suppress_programmatic(&inst.id);
    win.set_position(PhysicalPosition::new(px.round(), py.round()))
        .map_err(|e| e.to_string())?;

    // 穿透是**窗口属性**，不随数据库自动还原：每次建窗都要重新应用一次。
    // 放在 `show()` 之前 —— 否则窗口会先以「可点击」状态闪一帧，用户看到的是
    // 「穿透失效了一下」。置顶在 builder 里已经设了，这里不用重复。
    if widgets::config_bool(&inst.config, "clickThrough") {
        win.set_ignore_cursor_events(true)
            .map_err(|e| e.to_string())?;
    }

    if inst.visible {
        win.show().map_err(|e| e.to_string())?;
    }

    log::info!(
        "widget: 已建窗 {}（{}×{} @{:.0},{:.0}，显示器 {:?}，缩放 {:.2}，可拉={}）",
        inst.id,
        pw,
        ph,
        px,
        py,
        area.name,
        area.scale,
        native_resizable
    );
    Ok(())
}

/// 所有「贴宠物」的坞跟着宠物重贴
///
/// 为什么必须跟：坞贴的是「宠物外框右侧 + 12px」，而宠物窗口尺寸是按内容包围盒算的
/// —— 加载完成、换动作、滚轮缩放都会改尺寸。不跟的话坞会被压在宠物底下，
/// 点击直接打到宠物身上（实测：点坞上的图标，结果触发的是宠物单击）。
pub fn follow_pet<R: Runtime>(app: &AppHandle<R>) {
    use std::sync::Mutex as StdMutex;
    static LAST: StdMutex<Option<Instant>> = StdMutex::new(None);

    let Some(pet) = app.get_webview_window("pet") else {
        return;
    };
    let handle = app.clone();
    pet.on_window_event(move |event| {
        if !matches!(
            event,
            tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_)
        ) {
            return;
        }
        // 拖动时 Moved 很密，16ms 内只处理一次：位置本来就追不上鼠标，多算只是浪费
        if let Ok(mut slot) = LAST.lock() {
            if let Some(last) = *slot {
                if last.elapsed() < Duration::from_millis(16) {
                    return;
                }
            }
            *slot = Some(Instant::now());
        }
        let Ok(list) = widgets::list() else {
            return;
        };
        for inst in list.iter().filter(|inst| follows_pet(inst)) {
            if let Some(win) = handle.get_webview_window(&inst.id) {
                let Ok(size) = win.outer_size() else {
                    continue;
                };
                if let Some((x, y)) = dock_spot(&handle, size.width as f64, size.height as f64) {
                    suppress_programmatic(&inst.id);
                    let _ = win.set_position(PhysicalPosition::new(x, y));
                }
            }
        }
    });
}

/// 坞尺寸变化后的收尾：改窗口宽高，再决定要不要重贴宠物
///
/// 两条路必须分开（`docs/11 §6`）：
///   - 还贴着宠物（`follow-pet-right`）：按新尺寸重贴，否则底边会脱开一段
///   - 已被用户拖走（`free`）：**只改尺寸、不动位置**，只把探出工作区的部分夹回来
///
/// 早先这里见到非 `follow-pet-right` 就直接 `return`，结果用户拖走的坞一旦展开「添加」
/// 表单，窗口高度不动、表单被裁掉（实测）。
///
/// `width` / `height` 都是 `Option`：拖宽只传宽度、内容变高只传高度，另一个沿用库里的值。
pub fn reattach_dock<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    width: Option<f64>,
    height: Option<f64>,
) -> Result<(), String> {
    let Some(inst) = widgets::get(id)? else {
        return Ok(());
    };
    let Some(win) = app.get_webview_window(id) else {
        return Ok(());
    };

    let scale = win.scale_factor().map_err(|e| e.to_string())?;
    // 先记下左上角：`set_size` 不会挪窗口，所以「尺寸变了但位置不动」就是默认行为
    let before = win.outer_position().ok();

    let w = width.unwrap_or(inst.w);
    let h = height.unwrap_or(inst.h);
    if width.is_some() || height.is_some() {
        win.set_size(PhysicalSize::new(
            (w * scale).round() as u32,
            (h * scale).round() as u32,
        ))
        .map_err(|e| e.to_string())?;
    }
    let size = win.outer_size().map_err(|e| e.to_string())?;

    let spot = if follows_pet(&inst) {
        dock_spot(app, size.width as f64, size.height as f64)
    } else {
        before.and_then(|p| {
            clamp_spot(
                &win,
                &inst,
                (p.x, p.y),
                size.width as f64,
                size.height as f64,
            )
        })
    };
    let Some((x, y)) = spot else {
        return Ok(());
    };
    suppress_programmatic(id);
    win.set_position(PhysicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;

    // 位置与尺寸都是程序算定的，这里直接落库。
    //
    // 不能指望 400ms 的批量回写：上面 `suppress_programmatic` 会把紧接着到来的
    // Moved / Resized 一起挡掉（它就是为了不让这些事件被当成「用户拖动」而设的），
    // 挡掉的副作用是「这次尺寸变化没人写库」。
    if let Ok(Some(monitor)) = win.current_monitor() {
        let area = area_of(&monitor);
        let (lx, ly) = area.to_logical(x, y);
        if let Err(err) = widgets::save_bounds(id, area.name.as_deref(), lx, ly, w, h) {
            log::warn!("widget: 保存 {id} 尺寸失败：{err}");
        }
    }
    Ok(())
}

/// 自由摆放的坞的落点：保持原位，只夹进工作区
///
/// 坞是**自上而下**长的（内容从顶部累加），所以高度变化时钉住左上角、让它往下长，
/// 与用户看到的一致；只有探出工作区时才平移回来，免得长高的坞一半在屏幕外。
/// 返回值是**物理像素**，与 `outer_position` 同一坐标系。
fn clamp_spot<R: Runtime>(
    win: &tauri::WebviewWindow<R>,
    inst: &WidgetInstance,
    pos: (i32, i32),
    w: f64,
    h: f64,
) -> Option<(f64, f64)> {
    let area = match win.current_monitor() {
        Ok(Some(m)) => area_of(&m),
        _ => area_by_name(win.app_handle(), inst.monitor.as_deref())?,
    };
    let (left, top) = area.to_physical(0.0, 0.0);
    let right = left + area.logical_w * area.scale;
    let bottom = top + area.logical_h * area.scale;

    let x = (pos.0 as f64).clamp(left, (right - w).max(left));
    let y = (pos.1 as f64).clamp(top, (bottom - h).max(top));
    Some((x.round(), y.round()))
}

/// 启动时把库里 visible 的实例全部建出来
pub fn restore_all<R: Runtime>(app: &AppHandle<R>) {
    let list = match widgets::list() {
        Ok(list) => list,
        Err(err) => {
            log::warn!("widget: 读取实例失败，跳过恢复：{err}");
            return;
        }
    };
    if list.is_empty() {
        return;
    }

    for inst in &list {
        if !inst.visible {
            continue;
        }
        if let Err(err) = ensure_window(app, inst) {
            log::warn!("widget: 恢复 {} 失败：{err}", inst.id);
        }
    }
    log::info!("widget: 已恢复 {} 个可见实例", list.len());
}

/// 记录窗口被拖动/缩放后的几何，稍后批量写盘
///
/// 拖动时 `Moved` 每秒能来几十次，逐条写 SQLite 会明显卡手；这里只更新内存，
/// 由后台线程每 400ms 落一次（最后一条也一定会落，不会丢）。
///
/// `moved` 区分事件来源：**只有真的移动过位置，才把坞的锚点落成 `free`**。
/// 早先 Moved / Resized 混在一起，拖宽一个贴着宠物的坞（尺寸变了、位置没动）
/// 也会被判成「用户拖动过」，坞从此不再跟宠物 —— 语义与用户意图都对不上。
pub fn note_bounds<R: Runtime>(win: &tauri::Window<R>, moved: bool) {
    let label = win.label().to_string();
    if !label.starts_with("widget-") {
        return;
    }
    // 程序自己摆的（贴宠物、量完高度重排）不算用户拖动：
    // 否则坞一启动就把自己的 `follow-pet-right` 改成 free，从此不再跟宠物
    if was_programmatic(&label) {
        return;
    }

    // 坞：用户一动手就立刻把锚点落成 free，**不能等回写线程**
    //
    // 回写是 400ms 一批；这中间只要前端报一次内容高度（坞的 ResizeObserver 抖动一下就会），
    // `widget_fit` 就会按 follow-pet-right 把坞重新贴回宠物身边 —— 用户看到的是
    // 「拖过去了又被吸回来」。这里只在第一次从 follow-pet-right 改成 free，之后不再写库。
    if moved && label.starts_with("widget-dock-") {
        if let Ok(Some(inst)) = widgets::get(&label) {
            if widgets::config_anchor(&inst.config) == "follow-pet-right" {
                let next = widgets::with_config_str(&inst.config, "anchor", "free");
                if let Err(err) = widgets::set_config(&label, &next) {
                    log::warn!("widget: 更新 {label} 锚点失败：{err}");
                }
            }
        }
    }

    let Ok(pos) = win.outer_position() else {
        return;
    };
    let Ok(size) = win.outer_size() else {
        return;
    };

    let area = match win.current_monitor() {
        Ok(Some(m)) => area_of(&m),
        _ => match area_by_name(win.app_handle(), None) {
            Some(a) => a,
            None => return,
        },
    };

    let (x, y) = area.to_logical(pos.x as f64, pos.y as f64);
    let scale = if area.scale > 0.0 { area.scale } else { 1.0 };
    let mut map = pending().lock().unwrap_or_else(|p| p.into_inner());
    map.insert(
        label,
        Pending {
            monitor: area.name,
            x,
            y,
            w: size.width as f64 / scale,
            h: size.height as f64 / scale,
            moved_at: Instant::now(),
        },
    );
}

/// 自由摆放的坞松手后贴边吸附：距工作区某条边 ≤ 20 逻辑像素就吸到边上
fn snap_dock_after_drag<R: Runtime>(app: &AppHandle<R>, id: &str, p: &mut Pending) {
    if !id.starts_with("widget-dock-") {
        return;
    }
    let Ok(Some(inst)) = widgets::get(id) else {
        return;
    };
    if widgets::config_anchor(&inst.config) != "free" {
        return;
    }
    let Some(area) = area_by_name(app, p.monitor.as_deref()) else {
        return;
    };
    let threshold = 20.0_f64;
    let max_x = (area.logical_w - p.w).max(0.0);
    let max_y = (area.logical_h - p.h).max(0.0);
    let mut sx = p.x.clamp(0.0, max_x);
    let mut sy = p.y.clamp(0.0, max_y);
    if sx.abs() <= threshold {
        sx = 0.0;
    } else if (max_x - sx).abs() <= threshold {
        sx = max_x;
    }
    if sy.abs() <= threshold {
        sy = 0.0;
    } else if (max_y - sy).abs() <= threshold {
        sy = max_y;
    }
    if (sx - p.x).abs() < 0.5 && (sy - p.y).abs() < 0.5 {
        return;
    }
    if let Some(win) = app.get_webview_window(id) {
        let (px, py) = area.to_physical(sx, sy);
        suppress_programmatic(id);
        let _ = win.set_position(PhysicalPosition::new(px.round() as i32, py.round() as i32));
    }
    p.x = sx;
    p.y = sy;
}

/// 启动后台线程：把待写的几何批量落到库里
///
/// 坞（自由摆放）在拖动停下约 250ms 后做一次贴边吸附，并把吸附后的位置写回。
pub fn spawn_bounds_flusher(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(400));

        let drained: Vec<(String, Pending)> = {
            let mut map = pending().lock().unwrap_or_else(|p| p.into_inner());
            if map.is_empty() {
                continue;
            }
            map.drain().collect()
        };

        let mut deferred: Vec<(String, Pending)> = Vec::new();
        for (id, mut p) in drained {
            if p.moved_at.elapsed() < std::time::Duration::from_millis(250) {
                // 还在拖动中：放回去等下一轮，避免把正在拖的坞往回吸
                deferred.push((id, p));
                continue;
            }
            snap_dock_after_drag(&app, &id, &mut p);
            // 坞的锚点已经在 `note_bounds` 里就改成 free 了（那边必须抢在
            // `widget_fit` 之前生效，不能等这 400ms 一批），这里只管落盘几何。
            if let Err(err) = widgets::save_bounds(&id, p.monitor.as_deref(), p.x, p.y, p.w, p.h) {
                log::warn!("widget: 保存 {id} 位置失败：{err}");
            }
        }
        if !deferred.is_empty() {
            let mut map = pending().lock().unwrap_or_else(|p| p.into_inner());
            for (id, p) in deferred {
                map.entry(id).or_insert(p);
            }
        }
    });
}

pub(crate) fn broadcast_changed<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.emit("widget:changed", ());
}

/* -------------------------------------------------------------------------- */
/* 命令                                                                        */
/* -------------------------------------------------------------------------- */

/// 全部内置种类的能力声明（库窗口用）
#[tauri::command]
pub fn widget_kinds() -> Vec<WidgetCapability> {
    widgets::kinds()
}

#[tauri::command]
pub fn widget_list() -> Result<Vec<WidgetInstance>, String> {
    widgets::list()
}

#[tauri::command]
pub fn widget_get(id: String) -> Result<Option<WidgetInstance>, String> {
    widgets::get(&id)
}

/// 添加一个实例并立刻建窗
///
/// `at` 是**相对当前显示器工作区左上角的逻辑坐标**（拖拽落点用）；不传则由后端按
/// 「右上角往内排 + 避开已有实例」自己找位置。
///
/// **必须是 `async fn`**：命令默认在主线程/IPC 上下文里执行，同步调用
/// `WebviewWindowBuilder::build()` 会去等主线程创建 webview、而主线程正在等这条命令
/// 返回 —— 直接死锁（实测：库卡片一直停在「添加中…」，库里已经有记录但没有窗口）。
/// 标成 async 后 Tauri 把它丢到 runtime 线程，建窗请求才能真正排到主线程执行。
#[tauri::command]
pub async fn widget_add(
    app: AppHandle,
    kind: String,
    config: Option<String>,
    at: Option<(f64, f64)>,
) -> Result<WidgetInstance, String> {
    add_impl(&app, kind, config, at, None).await
}

/// `widget_add` 的泛型内核
///
/// 拆两层的原因：`#[tauri::command]` 只能收具体 `AppHandle`（即 `AppHandle<Wry>`），
/// 而托盘/右键菜单与 ghost 拖拽的调用方拿的是泛型 `&AppHandle<R>`，两者不能直接互换。
///
/// `monitor` 指定落点所在显示器（拖拽落地用）：`at` 是**相对该显示器工作区**的逻辑偏移，
/// 不给出显示器就按主屏算 —— 那样把卡片拖到副屏时窗口会跑到主屏去。
pub async fn add_impl<R: Runtime>(
    app: &AppHandle<R>,
    kind: String,
    config: Option<String>,
    at: Option<(f64, f64)>,
    monitor: Option<String>,
) -> Result<WidgetInstance, String> {
    let cap = widgets::capability(&kind).ok_or_else(|| format!("不认识的小工具类型：{kind}"))?;

    if let Some(max) = cap.max_instances {
        let count = widgets::count_kind(&kind)?;
        if count >= max {
            return Err(format!("{} 最多只能有 {max} 个", cap.title));
        }
    }

    let area =
        area_by_name(app, monitor.as_deref()).ok_or_else(|| "取不到显示器工作区".to_string())?;

    // 已有实例（同一显示器）参与避让；别屏的不参与，否则会为了避让跳到看不见的地方
    let existing: Vec<Rect> = widgets::list()?
        .into_iter()
        .filter(|inst| inst.monitor.as_deref() == area.name.as_deref())
        .map(|inst| Rect::new(inst.x, inst.y, inst.w, inst.h))
        .collect();

    let size = (cap.sizing.w, cap.sizing.h);
    let spot = widgets::place_new(size, area.rect(), &existing, at);

    let id = widgets::next_id(&kind)?;
    let z = widgets::list()?.iter().map(|i| i.z).max().unwrap_or(0) + 1;

    let inst = WidgetInstance {
        id: id.clone(),
        kind: kind.clone(),
        title: cap.title.to_string(),
        monitor: area.name.clone(),
        x: spot.x,
        y: spot.y,
        w: size.0,
        h: size.1,
        visible: true,
        z,
        config: config.unwrap_or_else(|| widgets::default_config(&kind)),
    };

    // 先建窗再入库：建窗失败（显示器拔了、窗口超上限）时不留下「有记录没窗口」的脏行。
    // 反过来的顺序踩过：库里多了一个永远点不到的实例，重启还会试着恢复它。
    ensure_window(app, &inst)?;
    widgets::insert(&inst)?;
    broadcast_changed(app);
    log::info!(
        "widget: 已添加 {}（{} @{:.0},{:.0}）",
        inst.id,
        inst.kind,
        inst.x,
        inst.y
    );
    Ok(inst)
}

/// 移除实例：销毁窗口 + 删库
#[tauri::command]
pub fn widget_remove(app: AppHandle, id: String) -> Result<(), String> {
    remove_impl(&app, &id)
}

/// `widget_remove` 的泛型内核（拆两层的原因同 `add_impl`：菜单回调拿的是泛型 AppHandle）
pub fn remove_impl<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    // 坞的表单浮窗是独立窗口，坞没了就没人能关它 —— 先收掉
    crate::commands::dock::close_form(app, id);
    if let Some(win) = app.get_webview_window(id) {
        // 用 destroy 而不是 close：close 会走 CloseRequested，可能再触发一次删除
        win.destroy().map_err(|e| e.to_string())?;
    }
    widgets::remove(id)?;
    broadcast_changed(app);
    log::info!("widget: 已移除 {id}");
    Ok(())
}

/// 显示 / 隐藏（**隐藏即销毁**，见下方说明）
///
/// 与 `widget_add` 同理是 `async fn`：显示时可能要补建已经被销毁的窗口。
#[tauri::command]
pub async fn widget_set_visible(app: AppHandle, id: String, visible: bool) -> Result<(), String> {
    set_visible_impl(&app, id, visible).await
}

/// `widget_set_visible` 的泛型内核（拆两层的原因同 `add_impl`）
///
/// **隐藏走 `destroy()` 而不是 `hide()`**（2026-12-14 修正）：`hide()` 不释放 renderer ——
/// Chromium 只是降低调度优先级，65MB 照占（§9.6 自己写了这一点）。库里保留实例行
/// （坐标 / 尺寸 / config 都在），再次显示时 `ensure_window` 用同一个 label 重建，
/// capability 按 label 授权，不受影响。
///
/// **不做「无交互 N 分钟销毁」**：时钟 / 系统状态这类只读展示型 widget 的正常用法就是
/// 「一直挂着、从不点」，拿交互当销毁条件必然误杀 —— 用户一抬头发现时间没了。
/// 内存压力只来自「加了但不在桌面上」的实例，这条改完就堵住了。
///
/// 有状态 widget（番茄钟剩余秒数、待办草稿）销毁前要先把内存状态写回 config；
/// 这两个还没做，做到时在 `widgets::capability` 里加 `snapshot` 标记，这里按标记
/// 先向前端要一次导出再 destroy。
pub async fn set_visible_impl<R: Runtime>(
    app: &AppHandle<R>,
    id: String,
    visible: bool,
) -> Result<(), String> {
    let inst = widgets::get(&id)?.ok_or_else(|| format!("实例不存在：{id}"))?;
    widgets::set_visible(&id, visible)?;

    if visible {
        let mut inst = inst;
        inst.visible = true;
        ensure_window(app, &inst)?;
    } else if let Some(win) = app.get_webview_window(&id) {
        // 坞的表单浮窗跟着坞一起收，否则用户隐藏坞之后桌面上还挂着一块表单
        crate::commands::dock::close_form(app, &id);
        // 未落库的几何在 pending 里存的是算好的值（不引用窗口），flusher 照样能写，无需 flush
        win.destroy().map_err(|e| e.to_string())?;
        // `destroy()` 只是**投递**销毁请求，窗口表里的登记是稍后清的（实测 destroy 返回后
        // 立刻 `get_webview_window` 仍拿得到 Some）。这里等它真消失再返回，否则
        // 「隐藏 → 马上显示」会拿到半死的窗口：`set_size` 成功、`show()` 无效，
        // 用户看到的是「点了显示没反应」。实测释放 < 100ms，上限给 300ms。
        for _ in 0..30 {
            if app.get_webview_window(&id).is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    broadcast_changed(app);
    Ok(())
}

/// 保存种类私有参数（JSON 字符串，原样存，不在这里校验语义）
#[tauri::command]
pub fn widget_set_config(app: AppHandle, id: String, config: String) -> Result<(), String> {
    if serde_json::from_str::<serde_json::Value>(&config).is_err() {
        return Err("配置必须是合法 JSON".to_string());
    }
    widgets::set_config(&id, &config)?;
    broadcast_changed(&app);
    Ok(())
}

/// 设置「锁定位置与大小 / 鼠标穿透」两个开关
///
/// 两个都是实例级状态，存在 config 里（`locked` / `clickThrough`），前端读同一份 config
/// 决定要不要挂 `data-tauri-drag-region`。这里负责落库 + 改窗口属性：
///
/// - **锁定不碰窗口属性**：拖动是前端 drag-region 触发的，前端按 `locked` 不挂就拖不动。
///   后端在 `note_bounds` 里也跳过锁定实例，挡住「除 DPI 重排之外的其他途径」改位置。
/// - **穿透必须落到窗口上**（`set_ignore_cursor_events`），并且**强制置顶** ——
///   被普通窗口盖住时，鼠标穿过去点到的还是那个被盖住的窗口，用户根本看不见它，
///   穿透就失去了意义。
///
/// 两个参数都是 `Option`：只改一个时另一个传 `None`，避免「读改写」把并发改的字段覆盖掉。
#[tauri::command]
pub fn widget_set_flags(
    app: AppHandle,
    id: String,
    locked: Option<bool>,
    click_through: Option<bool>,
) -> Result<(), String> {
    set_flags_impl(&app, &id, locked, click_through)
}

/// `widget_set_flags` 的泛型内核（拆两层的原因同 `add_impl`）
pub fn set_flags_impl<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    locked: Option<bool>,
    click_through: Option<bool>,
) -> Result<(), String> {
    let inst = widgets::get(id)?.ok_or_else(|| format!("实例不存在：{id}"))?;
    let mut config = inst.config.clone();
    if let Some(on) = locked {
        config = widgets::with_config_bool(&config, "locked", on);
    }
    if let Some(on) = click_through {
        config = widgets::with_config_bool(&config, "clickThrough", on);
    }
    widgets::set_config(id, &config)?;

    if let Some(win) = app.get_webview_window(id) {
        // 锁定同时锁位置与大小：原生可缩放类把系统缩放关掉（坞本身就走自绘把手，
        // 前端收到 `widget:changed` 后隐藏把手）。解锁时按能力表恢复。
        if let Some(on) = locked {
            let can_resize = widgets::capability(&inst.kind)
                .map(|c| c.resizable == "both")
                .unwrap_or(false);
            win.set_resizable(can_resize && !on)
                .map_err(|e| e.to_string())?;
        }
        if let Some(on) = click_through {
            win.set_ignore_cursor_events(on)
                .map_err(|e| e.to_string())?;
            if on {
                win.set_always_on_top(true).map_err(|e| e.to_string())?;
            }
        }
    }

    log::info!("widget: {id} 锁定={locked:?} 穿透={click_through:?}");
    broadcast_changed(app);
    Ok(())
}

/// 定位并闪烁一个已存在的实例
///
/// 库窗口里「已添加」的卡片点一下就调它：把目标窗口提到眼前并让它闪一下。
/// 只发事件不改窗口状态 —— 闪烁时长、动画曲线归前端管（CSS 里改更省事）。
/// 窗口不存在（比如用户把桌面小工具藏了）时按错误返回，让库里给一句提示，
/// 而不是静默什么都没发生。
///
/// **不调 `set_focus()`**：焦点一跑，用户在库里接着按的 Tab / Esc 就打到 widget 窗口上了
/// （实测把 TAB+Enter 打成了「关闭并移除」，小工具直接没了）。widget 窗口本身
/// `always_on_top`，`show()` 一下加个闪烁环已经足够「告诉我在哪」。
#[tauri::command]
pub async fn widget_ping(app: AppHandle, id: String) -> Result<(), String> {
    let Some(inst) = widgets::get(&id)? else {
        return Err("这个小工具已经不在桌面上了".to_string());
    };

    let win = match app.get_webview_window(&id) {
        Some(win) => win,
        None => {
            // 窗口被销毁但库里有记录：补建一个，比报错更符合「点它就是想看到它」
            ensure_window(&app, &inst)?;
            app.get_webview_window(&id)
                .ok_or_else(|| "这个窗口没能重新打开".to_string())?
        }
    };

    win.show().map_err(|e| e.to_string())?;
    app.emit_to(&id, "widget:ping", ())
        .map_err(|e| e.to_string())?;
    log::info!("widget: 定位 {id}");
    Ok(())
}

/// 弹出小工具的右键菜单
///
/// **必须是 `async fn`**：同 `show_pet_menu`，同步命令在主线程的 WebView2 IPC
/// 回调里直接 `popup_menu`，菜单模态循环会跑在 tao 事件处理器之外，期间后台线程
/// 的建窗请求不会被缓冲而在菜单循环里执行，wry 建 WebView2 卡死在
/// `wait_with_pump`。走 `show_native_menu` 排进 tao 事件处理器弹出。
///
/// 菜单项只有「锁定位置与大小 / 鼠标穿透 / 小工具库 / 关闭并移除」四项（坞多一个布局子菜单） —— 小工具是
/// 一眼要看到的信息块，塞满菜单反而找不到东西。
#[tauri::command]
pub async fn widget_menu(app: AppHandle, id: String) -> Result<(), String> {
    crate::windows::show_native_menu(app, move |app| {
        crate::commands::menu::show_widget_menu(app, &id)
    })
    .await
}

/// 内容高度回报（`content-height` 类 widget 算完高度调它）
///
/// `height` 是**外壳高度**（卡片 + 上下各 8px 投影留白），不是卡片本身的高度：
/// 前端量 `.widget-frame`。口径写错的表现很具体 —— 窗口比卡片矮 16px，
/// 卡片底边连同圆角被窗口边缘切掉，用户看到的是「下面少了几个像素」。
#[tauri::command]
pub fn widget_fit(app: AppHandle, id: String, height: f64) -> Result<(), String> {
    let Some(inst) = widgets::get(&id)? else {
        return Ok(());
    };
    let cap = widgets::capability(&inst.kind);
    // fixed 类不接受高度回报：前端量到的是窗口高度，写回再量会自锁
    if cap.as_ref().map(|c| c.sizing.mode) != Some("content-height") {
        return Ok(());
    }
    let (min_h, max_h) = cap
        .as_ref()
        .map(|c| (c.sizing.min_h, c.sizing.max_h))
        .unwrap_or((96.0, 1200.0));

    let Some(win) = app.get_webview_window(&id) else {
        return Ok(());
    };
    let scale = win.scale_factor().map_err(|e| e.to_string())?;

    // 能力表的 `max_h`（1200）是「任何屏幕都不该超过的绝对上限」，但 1080p 工作区只有
    // 约 1040 —— 坞若按 1200 长的窗口，底边会跑出屏幕，最后几个图标永远点不到。
    // 这里再压一道「工作区 × 80%」（docs/11 §8 的原本口径），超出就内部滚动。
    let area_h = win
        .current_monitor()
        .ok()
        .flatten()
        .map(|m| m.work_area().size.height as f64 / m.scale_factor())
        .unwrap_or(f64::MAX);
    let limit = max_h.min(area_h * 0.8).max(min_h);
    let h = height.clamp(min_h, limit);

    // 坞的高度一变就要收尾一次：贴宠物的按新高度重贴，自由摆放的只夹进工作区
    if inst.kind == "dock" {
        return reattach_dock(&app, &id, None, Some(h));
    }

    win.set_size(PhysicalSize::new(
        (inst.w * scale).round() as u32,
        (h * scale).round() as u32,
    ))
    .map_err(|e| e.to_string())?;

    widgets::save_bounds(&id, inst.monitor.as_deref(), inst.x, inst.y, inst.w, h)
}

/// 当前实例实际可拖动的尺寸范围（能力表 + 所在显示器工作区 90% / 80%）
///
/// 前端坞拖宽拿它把预览列数夹到与后端一致；原生缩放类由系统用同一份 min/max 约束。
#[tauri::command]
pub fn widget_limits(app: AppHandle, id: String) -> Result<widgets::ResizeLimits, String> {
    let inst = widgets::get(&id)?.ok_or_else(|| format!("实例不存在：{id}"))?;
    let cap = widgets::capability(&inst.kind)
        .ok_or_else(|| format!("不认识的小工具类型：{}", inst.kind))?;
    Ok(limits_for(&app, &inst, &cap))
}

/// 改坞的宽度（拖宽松手 / 列数变化时前端调它）
///
/// 宽度不是窗口的「可缩放属性」，而是坞的能力表里的一档尺寸：只有 dock 接受宽度
/// 变化，其余 widget 的窗口尺寸由内容或能力表定死。所以这条命令对非坞直接报错，
/// 而不是默默忽略 —— 前端把不该调它的东西叫错了，应该立刻暴露。
#[tauri::command]
pub fn widget_set_width(app: AppHandle, id: String, width: f64) -> Result<(), String> {
    set_width_impl(&app, &id, width)
}

/// `widget_set_width` 的泛型内核（拆两层的原因同 `add_impl`）
pub fn set_width_impl<R: Runtime>(app: &AppHandle<R>, id: &str, width: f64) -> Result<(), String> {
    let inst = widgets::get(id)?.ok_or_else(|| format!("实例不存在：{id}"))?;
    if inst.kind != "dock" {
        return Err("只有快捷通道可以调整宽度".to_string());
    }
    let cap = widgets::capability(&inst.kind)
        .ok_or_else(|| format!("不认识的小工具类型：{}", inst.kind))?;
    // 工作区宽 × 90% 在这里夹：前端预览可能因为跨屏/取 limits 的时机差一点，
    // 后端永远是最终口径。
    let limits = limits_for(app, &inst, &cap);
    let w = if width.is_finite() {
        width.clamp(limits.min_w, limits.max_w)
    } else {
        widgets::dock_width(1, false)
    };
    reattach_dock(app, id, Some(w), None)
}

/// 撤销「移除小工具」：按移除前的快照重建实例与窗口
///
/// 库窗口的「−」现在会先留一份快照，5 秒内点「撤销」走到这里。用快照而不是
/// 「延迟删除」：延迟删除要在内存里挂一个待删表，进程退出、崩溃、用户又点了一次
/// 都会留下半状态；而快照只活在吐司的生命周期里，过期就真的没了，语义更简单。
///
/// **`async fn` 是必须的**（同 `widget_add`）：这里要建 webview。
#[tauri::command]
pub async fn widget_restore(app: AppHandle, inst: WidgetInstance) -> Result<(), String> {
    restore_impl(&app, inst).await
}

/// `widget_restore` 的泛型内核（拆两层的原因同 `add_impl`）
pub async fn restore_impl<R: Runtime>(
    app: &AppHandle<R>,
    mut inst: WidgetInstance,
) -> Result<(), String> {
    if widgets::get(&inst.id)?.is_some() {
        return Err("这个实例已经回来了".to_string());
    }
    // 原 z 早被别的实例占用，重新排到最上层：撤销的动作发生在「刚刚」，
    // 用户预期它回到眼前，而不是回到原来的层级里被压住
    inst.z = widgets::list()?.iter().map(|it| it.z).max().unwrap_or(0) + 1;
    inst.visible = true;

    // 先建窗再入库：建窗失败时不留下「有记录没窗口」的脏行（同 add_impl）
    ensure_window(app, &inst)?;
    widgets::insert(&inst)?;
    broadcast_changed(app);
    log::info!("widget: 已撤销移除 {}", inst.id);
    Ok(())
}

/// 移除前弹一次原生确认
///
/// 只给**小工具窗口自己的 × 与右键菜单**用。库窗口卡片上的「−」不走这条：
/// 那是用户盯着缩略图做的显式操作，再来一道弹窗只是多一次点击。
/// 这条存在的原因见 docs/11 §18.7 —— 右键菜单点偏一格就删掉实例，没有撤销。
#[tauri::command]
pub fn widget_remove_confirm(app: AppHandle, id: String) -> Result<(), String> {
    confirm_remove_widget(&app, &id);
    Ok(())
}

/// 泛型内核：右键菜单与命令共用
pub fn confirm_remove_widget<R: Runtime>(app: &AppHandle<R>, id: &str) {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

    let title = widgets::get(id)
        .ok()
        .flatten()
        .map(|inst| inst.title)
        .unwrap_or_else(|| "这个小工具".to_string());
    let handle = app.clone();
    let target = id.to_string();

    app.dialog()
        .message(format!(
            "桌面上将不再显示「{title}」。\n以后可以在小工具库里重新添加。"
        ))
        .title("移除小工具？")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "移除".to_string(),
            "取消".to_string(),
        ))
        .show(move |confirmed| {
            if !confirmed {
                return;
            }
            if let Err(err) = remove_impl(&handle, &target) {
                log::warn!("移除小工具失败: {err}");
            }
        });
}

/// 开始一次拖拽落地（docs/11 §6）
///
/// 库卡片按住 120ms 调它：建 ghost 窗口 + 起 16ms 采样线程，之后松手由后端自己收尾。
/// **`async fn` 是必须的**（同 `widget_add`）：同步命令里建 webview 会和主线程互等。
#[tauri::command]
pub async fn widget_drag_begin(app: AppHandle, kind: String, title: String) -> Result<(), String> {
    crate::ghost::begin(&app, kind, title)
}

/// 取消拖拽（前端按 Esc 走这里；后端 45s 超时也会自己收）
#[tauri::command]
pub fn widget_drag_cancel(app: AppHandle) {
    crate::ghost::cancel(&app);
}

/// 托盘 / 右键菜单的「快捷通道」入口
/// 坞现在是 widget 实例，理论上可以有多个（上限 9）。这个入口只做最常见的一件事：
/// **已经有一个就切换它的显隐，一个都没有就按默认锚点新建一个**。
/// 想同时挂多个坞，去小工具库加 —— 那是明确的意图，不该由托盘点一下就代劳。
#[tauri::command]
pub async fn toggle_dock(app: AppHandle) -> Result<bool, String> {
    toggle_dock_impl(&app).await
}

/// 泛型内核：托盘与右键菜单的事件回调拿到的是 `AppHandle<R>`
pub async fn toggle_dock_impl<R: Runtime>(app: &AppHandle<R>) -> Result<bool, String> {
    let docks: Vec<WidgetInstance> = widgets::list()?
        .into_iter()
        .filter(|inst| inst.kind == "dock")
        .collect();
    if docks.is_empty() {
        add_impl(app, "dock".to_string(), None, None, None).await?;
        return Ok(true);
    }
    // 整体显隐：任意一个可见就全部隐藏；全部隐藏时再全部恢复
    let any_visible = docks.iter().any(|inst| inst.visible);
    let next = !any_visible;
    for dock in docks {
        if dock.visible != next {
            set_visible_impl(app, dock.id, next).await?;
        }
    }
    Ok(next)
}
