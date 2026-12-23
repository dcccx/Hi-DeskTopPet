//! 快捷通道坞的命令层
//!
//! 数据逻辑在 `src/dock.rs`；这里只做「参数整理 + 广播」。
//!
//! **坞的窗口不在这里管**（M6 第 3 步起）：坞是容器型 widget（`widget-dock-1…9`），
//! 建窗、贴宠物、高度自适应全部走 `commands::widgets`，与其他小工具同一套生命周期。
//! 这里只剩「条目池」的增删改查 —— 多个坞共享同一个 `dock_items` 池。

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Runtime, WebviewUrl,
    WebviewWindowBuilder,
};

use crate::dock::{self, DockItem};

/* -------------------------------------------------------------------------- */
/* 表单浮窗                                                                    */
/* -------------------------------------------------------------------------- */

/// 表单浮窗宽度（逻辑像素）
///
/// 坞本体只有 56（4 列 216），任何「输入框 + 按钮」都塞不进去。第 4 步把表单留在坞内部，
/// 结果控件纵向堆叠、下边缘被裁（实测 56×148 的窗口里只剩半截输入框）。
/// 表单本身不窄于 280，才装得下一行「路径 + 浏览」。
const FORM_W: f64 = 296.0;
/// 浮窗与坞之间的缝（逻辑像素）
const FORM_GAP: f64 = 8.0;
/// 浮窗初始高度（逻辑像素）：前端量到真实内容高后会立刻上报 `dock_form_fit`
const FORM_H0: f64 = 210.0;

fn form_label(dock_id: &str) -> String {
    format!("dock-form-{dock_id}")
}

/// 最小 percent-encode：只留 URL 里安全的一批字符，其余按字节编码
///
/// 分组名是用户输入的中文，直接拼进 query 会变成非法 URL（`&`、`#`、空格都会拆参数）。
/// 只为这一个参数引一个 crate 不值得，二十行写完。
fn pct(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 计算浮窗该摆在哪：优先坞的右侧，放不下翻到左侧，最后夹进工作区
///
/// 返回物理像素。高度取「当前窗口高」而不是目标高 —— 目标高由前端报，
/// 位置只要保证「顶边对齐坞顶、别越界」就够了，`dock_form_fit` 会再夹一次。
fn form_spot<R: Runtime>(dock: &tauri::WebviewWindow<R>, w_px: f64, h_px: f64) -> (f64, f64) {
    let (Ok(pos), Ok(size), Ok(scale)) = (
        dock.outer_position(),
        dock.outer_size(),
        dock.scale_factor(),
    ) else {
        return (100.0, 100.0);
    };
    let gap = FORM_GAP * scale;

    let mut x = pos.x as f64 + size.width as f64 + gap;
    let mut y = pos.y as f64;

    if let Ok(Some(monitor)) = dock.current_monitor() {
        let area = monitor.work_area();
        let min_x = area.position.x as f64;
        let max_x = min_x + area.size.width as f64 - w_px;
        if x > max_x {
            // 右侧放不下：翻到坞的左边
            x = pos.x as f64 - w_px - gap;
        }
        let min_y = area.position.y as f64;
        let max_y = min_y + area.size.height as f64 - h_px;
        x = x.clamp(min_x, max_x.max(min_x));
        y = y.clamp(min_y, max_y.max(min_y));
    }

    (x.round(), y.round())
}

/// 打开坞的表单浮窗
///
/// `mode`：`add`（新增条目）/ `edit`（改已有条目，需 `item_id`）/ `group`（分组管理）。
///
/// 为什么是独立窗口而不是坞内浮层：坞的窗口宽度就是内容宽度（56–216），
/// HTML 浮层会被窗口裁掉，这一点和右键菜单必须走原生菜单是同一个约束。
///
/// **必须是 `async fn`**：`WebviewWindowBuilder::build()` 内部向主线程派发并等待，
/// 同步命令（跑在命令线程上）会与主线程互等、永远拿不到返回 —— 表现是窗口建了一半
/// 就停住：`IsWindowVisible == 0`、位置停在默认的 130,130，日志里连错误都没有。
/// 异步命令跑在运行时线程池，主线程能正常处理建窗请求。同一个坑 `bubble.rs` 里记过。
#[tauri::command]
pub async fn dock_form_open(
    app: AppHandle,
    dock_id: String,
    mode: String,
    item_id: Option<String>,
) -> Result<(), String> {
    if !matches!(mode.as_str(), "add" | "edit" | "group") {
        return Err(format!("未知的表单类型：{mode}"));
    }
    let dock = app
        .get_webview_window(&dock_id)
        .ok_or_else(|| "坞窗口不存在".to_string())?;

    let label = form_label(&dock_id);
    // 同一个坞只留一个表单窗：切模式时直接换掉旧的，避免两个表单互相打架
    if let Some(old) = app.get_webview_window(&label) {
        let _ = old.destroy();
    }

    let scale = dock.scale_factor().unwrap_or(1.0);
    let w_px = (FORM_W * scale).round();
    let h_px = (FORM_H0 * scale).round();
    let (x, y) = form_spot(&dock, w_px, h_px);
    log::info!("dock_form_open: dock={dock_id} mode={mode} @{x},{y} {w_px}x{h_px}");

    let mut url = format!("index.html?win=dockform&dock={dock_id}&mode={mode}");
    // 新增条目默认落到「这个坞当前正在看的组」，而不是一律塞进「默认」
    if let Ok(Some(inst)) = crate::widgets::get(&dock_id) {
        let group =
            crate::widgets::config_str(&inst.config, "group").unwrap_or_else(|| "默认".into());
        url.push_str("&group=");
        url.push_str(&pct(&group));
    }
    if let Some(item) = item_id {
        url.push_str("&item=");
        url.push_str(&pct(&item));
    }

    // 隐藏态建窗，再摆位、显示 —— 避免首帧闪在系统默认位置（与 `ensure_window` 同一手法）
    let win = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App(url.into()))
        .title("快捷通道")
        .inner_size(FORM_W, FORM_H0)
        .min_inner_size(FORM_W, 120.0)
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .resizable(false)
        .zoom_hotkeys_enabled(false)
        .visible(false)
        .additional_browser_args(&crate::windows::browser_args())
        .build()
        .map_err(|e| {
            log::error!("dock_form_open: 建窗失败 {e}");
            format!("创建表单窗口失败：{e}")
        })?;

    // 物理值再定一次：`inner_size` 是逻辑值，混合 DPI 下会差一两个像素
    win.set_size(PhysicalSize::new(w_px as u32, h_px as u32))
        .map_err(|e| e.to_string())?;
    win.set_position(PhysicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    win.show().map_err(|e| e.to_string())?;
    // 表单要能直接打字：不给焦点的话点击输入框前还得先点一下窗口
    let _ = win.set_focus();
    log::info!(
        "dock_form_open: 完成 mode={mode} visible={:?} url={:?}",
        win.is_visible(),
        win.url().map(|u| u.to_string())
    );
    Ok(())
}

/// 前端量到内容高后调这个把浮窗调整到正好 —— 高度写死会让表单底部留一大块透明
/// （透明窗口的空白区域照样挡鼠标，和多层留白是同一个毛病）
#[tauri::command]
pub fn dock_form_fit(app: AppHandle, dock_id: String, height: f64) -> Result<(), String> {
    let Some(win) = app.get_webview_window(&form_label(&dock_id)) else {
        return Ok(());
    };
    let scale = win.scale_factor().unwrap_or(1.0);
    let h_px = (height.max(80.0) * scale).round();

    let Ok(pos) = win.outer_position() else {
        return Ok(());
    };
    let w_px = win.outer_size().map(|s| s.width as f64).unwrap_or(0.0);

    win.set_size(PhysicalSize::new(w_px as u32, h_px as u32))
        .map_err(|e| e.to_string())?;

    // 变高之后可能顶出工作区底边：往上挪，而不是让底部按钮跑到屏幕外
    if let Ok(Some(monitor)) = win.current_monitor() {
        let area = monitor.work_area();
        let max_y = area.position.y as f64 + area.size.height as f64 - h_px;
        let y = (pos.y as f64).min(max_y).max(area.position.y as f64);
        if (y - pos.y as f64).abs() > 0.5 {
            let _ = win.set_position(PhysicalPosition::new(pos.x, y.round() as i32));
        }
    }
    Ok(())
}

/// 关掉某个坞的表单窗（提交、取消、Esc 都走这里）
#[tauri::command]
pub fn dock_form_close(app: AppHandle, dock_id: String) -> Result<(), String> {
    if let Some(win) = app.get_webview_window(&form_label(&dock_id)) {
        let _ = win.destroy();
    }
    Ok(())
}

/// 坞被移除时顺手收掉它的表单窗：否则会留下一个孤儿窗口，没有任何入口能关它
pub fn close_form<R: Runtime>(app: &AppHandle<R>, dock_id: &str) {
    if let Some(win) = app.get_webview_window(&form_label(dock_id)) {
        let _ = win.destroy();
    }
}

#[tauri::command]
pub fn dock_list() -> Result<Vec<DockItem>, String> {
    dock::list()
}

/// 内置动作列表（通道表单「内置动作」下拉用）
#[tauri::command]
pub fn dock_actions() -> Vec<dock::DockActionInfo> {
    dock::action_list()
}

#[tauri::command]
pub fn dock_add(app: AppHandle, item: DockItem) -> Result<DockItem, String> {
    let saved = dock::add(item)?;
    broadcast_changed(&app);
    Ok(saved)
}

#[tauri::command]
pub fn dock_update(app: AppHandle, item: DockItem) -> Result<(), String> {
    dock::update(item)?;
    broadcast_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn dock_remove(app: AppHandle, id: String) -> Result<(), String> {
    dock::remove(&id)?;
    broadcast_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn dock_reorder(app: AppHandle, ids: Vec<String>) -> Result<(), String> {
    dock::reorder(&ids)?;
    broadcast_changed(&app);
    Ok(())
}

#[tauri::command]
pub fn dock_launch(app: AppHandle, id: String) -> Result<(), String> {
    dock::launch(&app, &id)
}

/// 从资源管理器拖进来的路径批量新增；返回实际新增条数
#[tauri::command]
pub fn dock_add_paths(app: AppHandle, paths: Vec<String>, group: String) -> Result<usize, String> {
    let added = dock::add_paths(&paths, &group)?;
    if added > 0 {
        broadcast_changed(&app);
    }
    Ok(added)
}

/// 删除后撤销：按原 id / 原 sort 插回去（M6 第 4 步）
#[tauri::command]
pub fn dock_restore(app: AppHandle, item: DockItem) -> Result<(), String> {
    dock::restore(item)?;
    broadcast_changed(&app);
    Ok(())
}

/// 现有分组名（「默认」永远第一）
#[tauri::command]
pub fn dock_groups() -> Result<Vec<String>, String> {
    dock::groups()
}

/// 重命名分组（目标已存在时即合并）
#[tauri::command]
pub fn dock_rename_group(app: AppHandle, from: String, to: String) -> Result<(), String> {
    dock::rename_group(&from, &to)?;
    broadcast_changed(&app);
    Ok(())
}

/// 删除分组：组内条目并入「默认」，返回移动的条数
#[tauri::command]
pub fn dock_remove_group(app: AppHandle, group: String) -> Result<usize, String> {
    let moved = dock::remove_group(&group)?;
    broadcast_changed(&app);
    Ok(moved)
}

/// 在资源管理器里定位条目
#[tauri::command]
pub fn dock_reveal(id: String) -> Result<(), String> {
    dock::reveal(&dock::get(&id)?)
}

/// 复制条目目标到剪贴板
///
/// 由后端做而不是前端：widget 的 capability 刻意不含剪贴板（§4），
/// 为了一个「复制路径」给所有小工具窗口开剪贴板权限不值得。
#[tauri::command]
pub fn dock_copy_target(app: AppHandle, id: String) -> Result<(), String> {
    copy_target_impl(&app, &id)
}

/// `dock_copy_target` 的泛型内核（右键菜单拿到的是 `AppHandle<R>`）
pub fn copy_target_impl<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;

    let item = dock::get(id)?;
    app.clipboard()
        .write_text(item.target)
        .map_err(|e| format!("复制失败：{e}"))
}

/// 以管理员身份运行条目
#[tauri::command]
pub fn dock_run_as_admin(id: String) -> Result<(), String> {
    dock::run_as_admin(&dock::get(&id)?)
}

/// 弹出某个通道项的右键菜单（`widget_id` 是坞实例，菜单挂它上面弹）
///
/// **必须是 `async fn`**：同 `show_pet_menu` / `widget_menu`，同步命令在主线程的
/// WebView2 IPC 回调里直接 `popup_menu`，菜单模态循环会跑在 tao 事件处理器之外，
/// 期间后台线程的建窗请求不会被缓冲而在菜单循环里执行，wry 建 WebView2 卡死在
/// `wait_with_pump`。走 `show_native_menu` 排进 tao 事件处理器弹出。
#[tauri::command]
pub async fn dock_item_menu(
    app: AppHandle,
    widget_id: String,
    item_id: String,
) -> Result<(), String> {
    crate::windows::show_native_menu(app, move |app| {
        crate::commands::menu::show_dock_item_menu(app, &widget_id, &item_id)
    })
    .await
}

/// 取通道项的图标（PNG 绝对路径），供前端用 `asset:` 协议显示
///
/// `None` 表示「这个目标取不到图标」：网址、已失效的路径、非 Windows 平台都走这条路，
/// 前端回落到首字母块，不当成错误。
#[tauri::command]
pub fn dock_icon(app: AppHandle, target: String) -> Option<String> {
    crate::icons::icon_path(&app, &target).map(|path| path.to_string_lossy().into_owned())
}

/// 通知所有窗口「通道项变了」
///
/// 坞自己监听后重新拉一次列表：编辑态拖拽、设置页增删、命令调用都走同一条刷新路径，
/// 免得每个入口各写一遍本地状态更新。
fn broadcast_changed<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.emit("dock:changed", ());
}
