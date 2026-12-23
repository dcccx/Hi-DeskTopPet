//! 桌宠吸附其它窗口（Windows）
//!
//! 行为（docs/02 §3.4）：
//!   - 拖动宠物松手后，如果宠物与某个可见窗口的外框足够接近，就「粘」到该窗口边上
//!   - 目标窗口移动 / 缩放时，宠物跟着走（保持在同一条边上、相对位置不变）
//!   - 单独拖动宠物时立即分离；目标窗口最小化 / 隐藏 / 关闭时也分离
//!
//! 为什么用 Win32 轮询而不是窗口事件：目标窗口属于**别的进程**，Tauri 收不到它的
//! 移动事件；`GetWindowRect` / `DwmGetWindowAttribute` 跨进程读几何是可靠的。
//! 同 `ghost.rs` 的取舍：24ms 一次轮询足够跟手，CPU 开销可以忽略。
//!
//! 几何计算（落位、候选窗口打分）抽成纯函数放在文件上半部分，便于单测。

use tauri::{AppHandle, Runtime};

/// 吸附判定与落位用的矩形（物理像素，左上角 + 宽高）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
}

/// 宠物吸附在目标窗口的哪一侧
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachSide {
    /// 宠物在目标窗口左侧
    Left,
    /// 宠物在目标窗口右侧
    Right,
    /// 宠物在目标窗口上方
    Top,
    /// 宠物在目标窗口下方
    Bottom,
}

/// 一次吸附关系
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attachment {
    pub side: AttachSide,
    /// 沿吸附边方向的偏移：Left/Right 为宠物上边相对窗口上边的偏移；
    /// Top/Bottom 为宠物左边相对窗口左边的偏移。目标窗口移动 / 缩放时保持不变。
    pub offset: i32,
    /// 宠物与窗口外框之间的留白
    pub gap: i32,
}

/// 按吸附关系算出宠物窗口应处的左上角
pub fn attached_position(window: Rect, pet_size: (i32, i32), att: Attachment) -> (i32, i32) {
    let (pet_w, pet_h) = pet_size;
    match att.side {
        AttachSide::Left => (window.x - pet_w - att.gap, window.y + att.offset),
        AttachSide::Right => (window.right() + att.gap, window.y + att.offset),
        AttachSide::Top => (window.x + att.offset, window.y - pet_h - att.gap),
        AttachSide::Bottom => (window.x + att.offset, window.bottom() + att.gap),
    }
}

/// 判断宠物是否贴在某个窗口边上，返回吸附方案与得分（分越小越优先）
///
/// 判定范围（docs/02 §3.5）：以窗口外框为基准，**向外** `snap_dist` 以内算近；
/// **向里**则允许宠物压住窗口边缘（部分重叠），只要宠物还没有完全缩进窗口内部、
/// 或者完全在窗口内侧但离该边不超过 `snap_dist`，同样算贴在边上。
/// 这样不会出现「远了不吸、近了（压上去了）反而不吸」的窄区间。
fn attachment_for(
    pet: Rect,
    window: Rect,
    snap_dist: i32,
    min_overlap: i32,
) -> Option<(i32, Attachment)> {
    let overlap_v = pet.bottom().min(window.bottom()) - pet.y.max(window.y);
    let overlap_h = pet.right().min(window.right()) - pet.x.max(window.x);
    let mut best: Option<(i32, Attachment)> = None;
    let mut consider = |gap: i32, pet_span: i32, side: AttachSide, offset: i32| {
        // gap > 0：宠物在窗口外侧，离边 gap
        // gap < 0：宠物压在窗口边上（penetration = -gap）。允许：
        //   - 压边且还没整个缩进窗口里：penetration <= pet_span
        //   - 已整个在窗口内侧、但贴着边：penetration <= pet_span + snap_dist
        if gap > snap_dist || gap < -(pet_span + snap_dist) {
            return;
        }
        let score = gap.abs();
        let att = Attachment {
            side,
            offset,
            gap: 0,
        };
        if best.map_or(true, |(current, _)| score < current) {
            best = Some((score, att));
        }
    };

    if overlap_v >= min_overlap {
        // 宠物在窗口左边 / 右边
        consider(
            window.x - pet.right(),
            pet.w,
            AttachSide::Left,
            pet.y - window.y,
        );
        consider(
            pet.x - window.right(),
            pet.w,
            AttachSide::Right,
            pet.y - window.y,
        );
    }
    if overlap_h >= min_overlap {
        // 宠物在窗口上边 / 下边
        consider(
            window.y - pet.bottom(),
            pet.h,
            AttachSide::Top,
            pet.x - window.x,
        );
        consider(
            pet.y - window.bottom(),
            pet.h,
            AttachSide::Bottom,
            pet.x - window.x,
        );
    }
    best
}

/// 在一组候选窗口里挑最近的一个吸附目标
pub fn pick_attachment(
    pet: Rect,
    candidates: &[Rect],
    snap_dist: i32,
    min_overlap: i32,
) -> Option<(usize, Attachment)> {
    let mut best: Option<(usize, Attachment, i32)> = None;
    for (index, window) in candidates.iter().enumerate() {
        if let Some((score, att)) = attachment_for(pet, *window, snap_dist, min_overlap) {
            if best.map_or(true, |(_, _, current)| score < current) {
                best = Some((index, att, score));
            }
        }
    }
    best.map(|(index, att, _)| (index, att))
}

/// 对单个窗口求吸附方案（仅测试用；运行期走 `pick_attachment`）
#[cfg(test)]
pub fn find_attachment(
    pet: Rect,
    window: Rect,
    snap_dist: i32,
    min_overlap: i32,
) -> Option<Attachment> {
    attachment_for(pet, window, snap_dist, min_overlap).map(|(_, att)| att)
}

/* -------------------------------------------------------------------------- */
/* Windows 平台实现                                                            */
/* -------------------------------------------------------------------------- */

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, GWL_EXSTYLE,
        WS_EX_TOOLWINDOW,
    };

    use super::Rect;

    /// 桌面 / 任务栏 / 系统外壳窗口：它们天然铺满屏幕，不能被当成吸附目标
    const EXCLUDED_CLASSES: &[&str] = &[
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "Windows.UI.Core.CoreWindow",
        "ApplicationManager_DesktopShellWindow",
        "MultitaskingViewFrame",
    ];

    fn class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..len.min(buf.len())])
    }

    /// 取一个「可被吸附」窗口的可见外框；不满足条件返回 None
    fn candidate_rect(hwnd: HWND) -> Option<Rect> {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return None;
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut cloaked as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return None;
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            if ex_style & WS_EX_TOOLWINDOW.0 as i32 != 0 {
                return None;
            }
            if GetWindowTextLengthW(hwnd) <= 0 {
                return None;
            }
            if EXCLUDED_CLASSES.contains(&class_name(hwnd).as_str()) {
                return None;
            }

            // DWM 外框才是肉眼看到的边界（GetWindowRect 含 Win10/11 的透明缩放边框，
            // 直接用会让宠物和窗口之间露出一条「看不见的缝」）
            let mut bounds = RECT::default();
            let has_bounds = DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut bounds as *mut RECT as *mut c_void,
                size_of::<RECT>() as u32,
            )
            .is_ok()
                && bounds.right > bounds.left
                && bounds.bottom > bounds.top;
            let rect = if has_bounds {
                bounds
            } else {
                let mut raw = RECT::default();
                GetWindowRect(hwnd, &mut raw).ok()?;
                raw
            };
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if w < 80 || h < 80 {
                return None;
            }
            Some(Rect {
                x: rect.left,
                y: rect.top,
                w,
                h,
            })
        }
    }

    struct EnumCtx<'a> {
        /// 本进程里允许作为吸附目标的窗口（聊天 / 设置 / 小工具库）
        allow_self: &'a [isize],
        out: Vec<(isize, Rect)>,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx<'_>);
        let raw = hwnd.0 as isize;
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        // 本进程只放行白名单窗口：宠物自身、气泡 / 吐司、小工具实例都不能当吸附目标
        if pid == std::process::id() && !ctx.allow_self.contains(&raw) {
            return BOOL(1);
        }
        if let Some(rect) = candidate_rect(hwnd) {
            ctx.out.push((raw, rect));
        }
        BOOL(1)
    }

    /// 枚举当前所有可吸附的顶层窗口；`allow_self` 为本进程白名单（按 HWND）
    pub fn list_windows(allow_self: &[isize]) -> Vec<(isize, Rect)> {
        let mut ctx = EnumCtx {
            allow_self,
            out: Vec::new(),
        };
        unsafe {
            let _ = EnumWindows(
                Some(enum_proc),
                LPARAM(&mut ctx as *mut EnumCtx<'_> as isize),
            );
        }
        ctx.out
    }

    /// 读取已吸附目标的最新外框；窗口失效 / 最小化 / 隐藏时返回 None
    pub fn window_bounds(raw: isize) -> Option<Rect> {
        let hwnd = HWND(raw as *mut c_void);
        unsafe {
            if !IsWindow(Some(hwnd)).as_bool() {
                return None;
            }
        }
        candidate_rect(hwnd)
    }

    /// 直接读宠物窗口外框（不走 Tauri 主线程：拖动期间主线程在系统拖拽循环里）
    pub fn raw_rect(raw: isize) -> Option<Rect> {
        let hwnd = HWND(raw as *mut c_void);
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(hwnd, &mut rect).ok()?;
        }
        Some(Rect {
            x: rect.left,
            y: rect.top,
            w: rect.right - rect.left,
            h: rect.bottom - rect.top,
        })
    }

    /// 宠物窗口当前是否可见（同样直接走 Win32）
    pub fn raw_visible(raw: isize) -> bool {
        let hwnd = HWND(raw as *mut c_void);
        unsafe { IsWindowVisible(hwnd).as_bool() }
    }
}

/// 启动吸附轮询线程（应用生命周期内常驻）
pub fn spawn_pet_attach_watcher<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "windows")]
    {
        let handle = app.clone();
        std::thread::spawn(move || run_windows(handle));
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
    }
}

#[cfg(target_os = "windows")]
fn run_windows<R: Runtime>(app: AppHandle<R>) {
    use std::thread;
    use std::time::{Duration, Instant};

    use tauri::{Manager, PhysicalPosition};

    use std::collections::VecDeque;

    /// 轮询周期：跟手又不至于空转
    const TICK: Duration = Duration::from_millis(24);
    /// 空闲轮询周期：没吸附任何窗口时只需要发现「用户是否开始拖宠物」，50ms 足够
    const TICK_IDLE: Duration = Duration::from_millis(50);
    /// 拖动停止多久后尝试吸附（系统拖拽松手后位置可能还会抖一下）
    const SETTLE: Duration = Duration::from_millis(260);
    /// 吸附距离（逻辑像素）：窗口外侧 snap_dist 以内、内侧贴边 snap_dist 以内都算「在边上」
    const SNAP_DIST: f64 = 48.0;
    /// 沿吸附边方向至少重叠多少才认为「贴在这条边上」（逻辑像素）
    const MIN_OVERLAP: f64 = 16.0;
    /// 位置偏差超过多少算「宠物被单独移动了」（逻辑像素）
    const MOVE_TOL: f64 = 6.0;
    /// 宠物位置与期望不符、且宠物自身没动（set_position 尚未生效）时，等多少个 tick 再重发
    const LAG_RETRY_TICKS: u8 = 8;
    /// 记住最近多少个「我们自己要求的位置」：宠物落在其中之一 = 命令延迟生效，不算用户拖动
    const TARGET_MEMORY: usize = 16;
    /// 本应用自己的这些窗口也允许当吸附目标（聊天窗 / 设置 / 小工具库）；
    /// 宠物自身、气泡 / 吐司、小工具实例不在此列
    const SELF_ATTACH_LABELS: &[&str] = &["chat", "settings", "library"];

    struct Attached {
        /// 目标窗口 HWND（跨线程存成 isize）
        hwnd: isize,
        spec: Attachment,
        window: Rect,
        expected: (i32, i32),
        /// 最近下发过的 set_position 坐标
        targets: VecDeque<(i32, i32)>,
        /// 宠物位置与期望不符时连续等待的 tick 数（位置本身没变 = 还在等 set_position 生效）
        lag_ticks: u8,
        /// 重发 set_position 的累计次数（日志节流用）
        retries: u32,
    }

    impl Attached {
        fn remember(&mut self, pos: (i32, i32)) {
            if self.targets.len() >= TARGET_MEMORY {
                self.targets.pop_front();
            }
            self.targets.push_back(pos);
        }
    }

    let mut attached: Option<Attached> = None;
    let mut last_pet: Option<(i32, i32)> = None;
    let mut moved_at: Option<Instant> = None;
    // 启动时宠物可能本来就停在某个窗口旁，不自动吸附，等用户第一次拖动
    let mut tried_snap = true;
    // 宠物窗口句柄与缩放只取一次：之后每帧直接读 Win32 几何，不再打扰主线程
    let mut pet_hwnd: Option<isize> = None;
    let mut scale = 1.0;
    // 跟随日志节流：拖动时每个 tick 都在移动，避免日志刷屏
    let mut last_follow_log: Option<Instant> = None;

    let set_pet_pos = |app: &AppHandle<R>, x: i32, y: i32| -> Result<(), String> {
        match app.get_webview_window("pet") {
            Some(pet) => pet
                .set_position(PhysicalPosition::new(x, y))
                .map_err(|e| e.to_string()),
            None => Err("pet window missing".to_string()),
        }
    };

    loop {
        // 吸附跟随需要跟手（24ms）；空闲时只是等用户拖宠物，降到 50ms 省一半唤醒
        thread::sleep(if attached.is_some() { TICK } else { TICK_IDLE });
        if pet_hwnd.is_none() {
            let Some(pet) = app.get_webview_window("pet") else {
                continue;
            };
            let Ok(hwnd) = pet.hwnd() else {
                continue;
            };
            pet_hwnd = Some(hwnd.0 as isize);
            scale = pet.scale_factor().unwrap_or(1.0).max(0.1);
        }
        let Some(hwnd) = pet_hwnd else {
            continue;
        };
        let Some(pet_rect) = platform::raw_rect(hwnd) else {
            continue;
        };
        let visible = platform::raw_visible(hwnd);
        if !visible {
            // 宠物被隐藏（托盘 / 启动最小化）：断开吸附，避免在后台被目标窗口拖着跑
            attached = None;
            last_pet = Some((pet_rect.x, pet_rect.y));
            moved_at = None;
            continue;
        }
        let now = Instant::now();
        let move_tol = (MOVE_TOL * scale).round() as i32;
        let cur = (pet_rect.x, pet_rect.y);

        if let Some(mut att) = attached.take() {
            if let Some(win) = platform::window_bounds(att.hwnd) {
                if win != att.window {
                    // 目标窗口动了：按吸附边与偏移把宠物挪过去
                    let (nx, ny) = attached_position(win, (pet_rect.w, pet_rect.h), att.spec);
                    let set_res = set_pet_pos(&app, nx, ny);
                    let should_log = last_follow_log.map_or(true, |at| {
                        now.duration_since(at) >= Duration::from_millis(120)
                    });
                    if set_res.is_err() || should_log {
                        last_follow_log = Some(now);
                        log::info!(
                            "吸附跟随 {att_hwnd}: 窗口({}, {} {}x{}) 宠物({}, {}) 设置={set_res:?}",
                            win.x,
                            win.y,
                            win.w,
                            win.h,
                            nx,
                            ny,
                            att_hwnd = att.hwnd
                        );
                    }
                    att.window = win;
                    att.expected = (nx, ny);
                    att.remember((nx, ny));
                    att.lag_ticks = 0;
                    att.retries = 0;
                    last_pet = Some(cur);
                    moved_at = None;
                    attached = Some(att);
                    continue;
                }
                let moved_away = (pet_rect.x - att.expected.0).abs() > move_tol
                    || (pet_rect.y - att.expected.1).abs() > move_tol;
                if !moved_away {
                    att.lag_ticks = 0;
                    att.retries = 0;
                    last_pet = Some(cur);
                    attached = Some(att);
                    continue;
                }
                // 目标窗口没动、宠物位置却和期望不符：
                //   - 位置没变，或正落在我们最近下发过的坐标上 = set_position 延迟生效 → 等待并重发，不分离
                //   - 位置变成了一个我们没要求过的值 = 用户自己在拖宠物 → 分离
                let lagging =
                    last_pet == Some(cur) || att.targets.iter().any(|&target| target == cur);
                if lagging {
                    att.lag_ticks += 1;
                    if att.lag_ticks >= LAG_RETRY_TICKS {
                        att.lag_ticks = 0;
                        att.retries = att.retries.wrapping_add(1);
                        let res = set_pet_pos(&app, att.expected.0, att.expected.1);
                        att.remember(att.expected);
                        if res.is_err() || att.retries % 8 == 1 {
                            log::info!(
                                "吸附跟随重发 {att_hwnd}: 期望({}, {}) 宠物({}, {}) 第 {} 次 结果={res:?}",
                                att.expected.0,
                                att.expected.1,
                                pet_rect.x,
                                pet_rect.y,
                                att.retries,
                                att_hwnd = att.hwnd
                            );
                        }
                    }
                    last_pet = Some(cur);
                    attached = Some(att);
                    continue;
                }
                log::info!(
                    "宠物脱离吸附窗口：宠物被单独拖动（宠物({}, {}) 期望({}, {}) 窗口({}, {} {}x{}) hwnd={}）",
                    pet_rect.x,
                    pet_rect.y,
                    att.expected.0,
                    att.expected.1,
                    att.window.x,
                    att.window.y,
                    att.window.w,
                    att.window.h,
                    att.hwnd
                );
                last_pet = Some(cur);
                moved_at = Some(now);
                tried_snap = false;
            } else {
                log::info!("宠物脱离吸附窗口：目标窗口已关闭 / 最小化 / 隐藏");
                last_pet = Some(cur);
                moved_at = Some(now);
                tried_snap = false;
            }
        }

        // 未吸附：等宠物停下来再找吸附目标
        // 首次观测只作为基准，不算「移动」——否则启动时就会自动吸附（docs/02 §3.5 约定需先拖一次）
        let prev = last_pet.replace(cur);
        if let Some(prev) = prev {
            if prev != cur {
                moved_at = Some(now);
                tried_snap = false;
            }
        } else {
            moved_at = None;
            tried_snap = true;
        }
        if tried_snap {
            continue;
        }
        let Some(settled_at) = moved_at else {
            continue;
        };
        if now.duration_since(settled_at) < SETTLE {
            continue;
        }
        tried_snap = true;

        let mut allow_self = Vec::new();
        for label in SELF_ATTACH_LABELS {
            if let Some(win) = app.get_webview_window(label) {
                if let Ok(handle) = win.hwnd() {
                    allow_self.push(handle.0 as isize);
                }
            }
        }
        let candidates = platform::list_windows(&allow_self);
        let rects: Vec<Rect> = candidates.iter().map(|(_, rect)| *rect).collect();
        let Some((index, spec)) = pick_attachment(
            pet_rect,
            &rects,
            (SNAP_DIST * scale).round() as i32,
            (MIN_OVERLAP * scale).round() as i32,
        ) else {
            continue;
        };
        let (hwnd, win) = candidates[index];
        let (nx, ny) = attached_position(win, (pet_rect.w, pet_rect.h), spec);
        let _ = set_pet_pos(&app, nx, ny);
        log::info!(
            "宠物吸附到窗口 {hwnd}: {:?} 窗口({}, {} {}x{}) 宠物({}, {})",
            spec.side,
            win.x,
            win.y,
            win.w,
            win.h,
            nx,
            ny
        );
        let mut att = Attached {
            hwnd,
            spec,
            window: win,
            expected: (nx, ny),
            targets: VecDeque::new(),
            lag_ticks: 0,
            retries: 0,
        };
        att.remember((nx, ny));
        attached = Some(att);
        // 记实际位置而不是期望位置：下一帧才能分辨「命令还没生效」和「用户拖走了宠物」
        last_pet = Some(cur);
        moved_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn snaps_to_left_side_of_window_and_keeps_vertical_offset() {
        // 宠物在窗口左侧，右边缘离窗口左沿 10px，垂直方向与窗口重叠
        let pet = rect(100, 300, 200, 200);
        let win = rect(310, 200, 600, 500);
        let att = find_attachment(pet, win, 48, 16).expect("应当吸附到窗口左侧");
        assert_eq!(att.side, AttachSide::Left);
        assert_eq!(att.offset, 100);
        assert_eq!(att.gap, 0);
        assert_eq!(attached_position(win, (200, 200), att), (110, 300));

        // 窗口移动后，宠物仍贴在同一条边上、保持垂直偏移
        let moved = rect(500, 260, 600, 500);
        assert_eq!(
            attached_position(moved, (200, 200), att),
            (300, 360),
            "窗口右移 190 下移 60，宠物跟着平移"
        );
    }

    #[test]
    fn snaps_to_right_and_bottom_sides() {
        let pet_right = rect(923, 300, 200, 200);
        let win = rect(300, 200, 600, 500);
        let att = find_attachment(pet_right, win, 48, 16).unwrap();
        assert_eq!(att.side, AttachSide::Right);
        assert_eq!(attached_position(win, (200, 200), att).0, 900);

        // 宠物在窗口正下方：上边离窗口下沿 15px，水平重叠
        let pet_below = rect(450, 715, 200, 200);
        let att = find_attachment(pet_below, win, 48, 16).unwrap();
        assert_eq!(att.side, AttachSide::Bottom);
        assert_eq!(att.offset, 150);
        assert_eq!(attached_position(win, (200, 200), att), (450, 700));
    }

    #[test]
    fn ignores_windows_too_far_or_not_overlapping() {
        let win = rect(300, 200, 600, 500);
        // 离得太远（窗口左沿 300，宠物右沿 250 → gap 50 > 48）
        let far = rect(100, 300, 150, 200);
        assert!(find_attachment(far, win, 48, 16).is_none());
        // 水平方向没有重叠（在窗口左上方远处）
        let corner = rect(50, -300, 200, 200);
        assert!(find_attachment(corner, win, 48, 16).is_none());
        // 完全缩在窗口内部、离四条边都超过 48px
        let inside = rect(400, 300, 200, 200);
        assert!(find_attachment(inside, win, 48, 16).is_none());
    }

    #[test]
    fn snaps_when_touching_or_slightly_inside_edge() {
        let win = rect(300, 200, 600, 500);
        // 压住窗口左沿 40px（旧规则 -16 就拒绝）
        let overlapping = rect(160, 300, 200, 200);
        let att = find_attachment(overlapping, win, 48, 16).expect("压边也应吸附");
        assert_eq!(att.side, AttachSide::Left);
        assert_eq!(attached_position(win, (200, 200), att), (100, 300));

        // 完全在窗口内侧、离左沿 30px（旧规则完全拒绝）
        let inner = rect(330, 300, 200, 200);
        let att = find_attachment(inner, win, 48, 16).expect("贴内侧边也应吸附");
        assert_eq!(att.side, AttachSide::Left);
        assert_eq!(attached_position(win, (200, 200), att), (100, 300));

        // 刚好在 48px 边界上算，再远 1px 不算
        let edge = rect(148, 300, 200, 200); // 宠物右沿 348，gap = -48? 窗口左沿 300 → 右沿 348 是压边 48
        assert!(find_attachment(edge, win, 48, 16).is_some());
        let outside_edge = rect(52, 300, 200, 200); // 右沿 252，gap = 48
        assert_eq!(
            find_attachment(outside_edge, win, 48, 16).unwrap().side,
            AttachSide::Left
        );
        let too_far = rect(51, 300, 200, 200); // gap = 49
        assert!(find_attachment(too_far, win, 48, 16).is_none());
    }

    #[test]
    fn picks_nearest_candidate() {
        let pet = rect(500, 300, 200, 200);
        let candidates = [
            rect(0, 0, 600, 1000),    // 宠物右沿压住窗口右沿 100px
            rect(720, 100, 500, 600), // 右边留 20px
        ];
        let (index, att) = pick_attachment(pet, &candidates, 48, 16).unwrap();
        assert_eq!(index, 1, "应选最近的窗口");
        assert_eq!(att.side, AttachSide::Left);
    }
}
