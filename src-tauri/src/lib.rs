//! Hi-DesktopPet — 桌面宠物应用
//!
//! M0 阶段职责：
//!   - 多窗口骨架（pet / dock / panel / chat / settings）
//!   - 宠物窗口的透明、置顶、穿透能力
//!   - 托盘与单实例
//!   - SQLite 配置存储

mod agent;
mod ai_tools;
mod attach;
mod commands;
mod dock;
mod extensions;
mod ghost;
mod growth;
mod hotkey;
mod icons;
mod ipc_guard;
mod library;
mod localtime;
mod logging;
mod mcp;
mod memory;
mod netget;
mod netstream;
mod paths;
mod permissions;
mod persona;
mod pet;
mod petwidget;
mod quick_chat;
mod runtimes;
mod secret;
mod session;
mod skills;
mod skin_import;
mod skins;
mod spine_convert;
mod store;
mod sysinfo;
mod tasks;
mod usage;
mod webread;
mod widget_ai;
mod widgets;
mod windows;
mod zipread;

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    Emitter, Manager,
};

use crate::commands::a5 as a5_cmd;
use crate::commands::agent as agent_cmd;
use crate::commands::app as app_cmd;
use crate::commands::bubble as bubble_cmd;
use crate::commands::chat as chat_cmd;
use crate::commands::config as config_cmd;
use crate::commands::dock as dock_cmd;
use crate::commands::extensions as extensions_cmd;
use crate::commands::growth as growth_cmd;
use crate::commands::menu as menu_cmd;
use crate::commands::petwidget as petwidget_cmd;
use crate::commands::runtimes as runtimes_cmd;
use crate::commands::sandbox as sandbox_cmd;
use crate::commands::skills as skills_cmd;
use crate::commands::skins as skin_cmd;
use crate::commands::sys as sys_cmd;
use crate::commands::toast as toast_cmd;
use crate::commands::trace as trace_cmd;
use crate::commands::weather as weather_cmd;
use crate::commands::widget_ai as widget_ai_cmd;
use crate::commands::widgets as widgets_cmd;
use crate::commands::window as window_cmd;
use crate::windows::WindowRole;

/// 托盘菜单项 ID
const TRAY_TOGGLE_PET: &str = "toggle-pet";
const TRAY_TOGGLE_LIBRARY: &str = "toggle-library";
const TRAY_TOGGLE_DOCK: &str = "toggle-dock";
const TRAY_TOGGLE_CHAT: &str = "toggle-chat";
const TRAY_SETTINGS: &str = "settings";
const TRAY_QUIT: &str = "quit";

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut builder = tauri::Builder::default();

    #[cfg(desktop)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // 二次启动：唤醒已有实例
            if let Some(win) = app.get_webview_window("pet") {
                let _ = win.show();
                let _ = win.set_focus();
            }
        }));
        builder = builder.plugin(tauri_plugin_global_shortcut::Builder::new().build());
    }

    let builder = builder
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .invoke_handler({
            // 应用命令统一窗口守卫（docs/04 §3.5）：外部导入小工具窗口不能调应用命令
            let handler: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
            window_cmd::window_info,
            window_cmd::toggle_click_through,
            window_cmd::set_click_through,
            window_cmd::passthrough_hotkey,
            window_cmd::set_window_position,
            window_cmd::get_window_position,
            window_cmd::set_pet_frame,
            window_cmd::show_pet_menu,
            window_cmd::reset_pet,
            bubble_cmd::say_bubble,
            bubble_cmd::hide_bubble,
            toast_cmd::toast_show,
            toast_cmd::hide_toast,
            config_cmd::get_config,
            config_cmd::set_config,
            config_cmd::patch_config,
            app_cmd::app_info,
            app_cmd::open_data_dir,
            app_cmd::open_app_window,
            app_cmd::settings_take_focus,
            app_cmd::open_settings_page,
            app_cmd::settings_take_page,
            chat_cmd::chat_list,
            chat_cmd::chat_create,
            chat_cmd::chat_messages,
            chat_cmd::chat_append_message,
            chat_cmd::chat_delete,
            chat_cmd::chat_compaction_get,
            chat_cmd::chat_compaction_save,
            chat_cmd::chat_compaction_clear,
            chat_cmd::chat_fit,
            chat_cmd::chat_apply_form,
            chat_cmd::chat_set_manual,
            persona::persona_list,
            persona::persona_get,
            persona::persona_save,
            persona::persona_delete,
            persona::persona_template,
            pet::pet_info,
            pet::pet_persona_get,
            pet::pet_persona_save,
            pet::pet_persona_apply,
            pet::pet_persona_reset,
            pet::pet_avatar_set,
            pet::pet_avatar_clear,
            pet::pet_ai_profile_get,
            pet::pet_ai_profile_set,
            app_cmd::autostart_status,
            app_cmd::set_autostart,
            app_cmd::reset_config,
            secret::secret_set,
            secret::secret_has,
            secret::secret_delete,
            netstream::net_stream_start,
            netstream::net_stream_cancel,
            petwidget_cmd::petwidget_import,
            petwidget_cmd::petwidget_remove,
            petwidget_cmd::petwidget_view,
            petwidget_cmd::petwidget_fetch,
            hotkey::shortcuts_list,
            hotkey::shortcuts_set,
            hotkey::shortcuts_reset,
            skin_cmd::scan_skin_dir,
            skin_cmd::skins_list,
            skin_cmd::skins_import,
            skin_cmd::skins_remove,
            skin_cmd::skins_activate,
            skin_cmd::skins_set_thumbnail,
            window_cmd::pet_play_action,
            window_cmd::pet_actions,
            window_cmd::pet_cue,
            runtimes_cmd::runtimes_list,
            runtimes_cmd::runtimes_import_spine,
            runtimes_cmd::runtimes_remove,
            runtimes_cmd::runtimes_resolve,
            trace_cmd::dev_trace,
            trace_cmd::ai_audit,
            dock_cmd::dock_list,
            dock_cmd::dock_add,
            dock_cmd::dock_actions,
            dock_cmd::dock_update,
            dock_cmd::dock_remove,
            dock_cmd::dock_reorder,
            dock_cmd::dock_launch,
            dock_cmd::dock_icon,
            dock_cmd::dock_add_paths,
            dock_cmd::dock_restore,
            dock_cmd::dock_groups,
            dock_cmd::dock_rename_group,
            dock_cmd::dock_remove_group,
            dock_cmd::dock_reveal,
            dock_cmd::dock_copy_target,
            dock_cmd::dock_run_as_admin,
            dock_cmd::dock_item_menu,
            dock_cmd::dock_form_open,
            dock_cmd::dock_form_fit,
            dock_cmd::dock_form_close,
            sys_cmd::sys_stats,
            weather_cmd::weather_now,
            widget_ai_cmd::agent_widget_catalog,
            widget_ai_cmd::widget_ai_overview,
            widget_ai_cmd::widget_ai_set_enabled,
            widget_ai_cmd::widget_ai_context_get,
            widget_ai_cmd::widget_ai_context_set,
            widget_ai_cmd::widget_rpc_reply,
            widgets_cmd::widget_kinds,
            widgets_cmd::widget_list,
            widgets_cmd::widget_get,
            widgets_cmd::widget_add,
            widgets_cmd::widget_remove,
            widgets_cmd::widget_set_visible,
            widgets_cmd::widget_set_config,
            widgets_cmd::widget_ping,
            widgets_cmd::widget_fit,
            widgets_cmd::widget_limits,
            widgets_cmd::widget_set_width,
            widgets_cmd::widget_restore,
            widgets_cmd::widget_remove_confirm,
            widgets_cmd::toggle_dock,
            widgets_cmd::widget_drag_begin,
            widgets_cmd::widget_drag_cancel,
            widgets_cmd::widget_set_flags,
            widgets_cmd::widget_menu,
            extensions_cmd::extension_list,
            extensions_cmd::extension_inspect,
            extensions_cmd::extension_install,
            extensions_cmd::extension_set_enabled,
            extensions_cmd::extension_uninstall,
            extensions_cmd::extension_export,
            extensions_cmd::extension_legacy_scan,
            extensions_cmd::extension_dev_add,
            extensions_cmd::extension_dev_reload,
            extensions_cmd::extension_dev_remove,
            extensions_cmd::extension_dev_logs,
            extensions_cmd::extension_export_skin,
            extensions_cmd::extension_export_dock,
            extensions_cmd::extension_download_pack,
            extensions_cmd::extension_discard_download,
            sandbox_cmd::extension_runtime_state,
            sandbox_cmd::extension_script_widget,
            sandbox_cmd::extension_bridge_call,
            sandbox_cmd::extension_approval_respond,
            sandbox_cmd::extension_log,
            sandbox_cmd::extension_crash_report,
            sandbox_cmd::extension_audit_list,
            sandbox_cmd::extension_audit_export,
            sandbox_cmd::extension_all_disabled,
            sandbox_cmd::extension_set_all_disabled,
            agent_cmd::agent_call,
            agent_cmd::ai_quick_chat_reply,
            agent_cmd::agent_workspace_info,
            agent_cmd::agent_open_workspace,
            agent_cmd::agent_cancel,
            agent_cmd::agent_extension_tools,
            agent_cmd::agent_skills,
            agent_cmd::agent_skill_get,
            skills_cmd::skill_pets,
            skills_cmd::skill_list_for_pet,
            skills_cmd::skill_set_installed,
            skills_cmd::skill_set_enabled,
            skills_cmd::skill_detail_for_pet,
            skills_cmd::skill_import,
            skills_cmd::skill_delete_for_pet,
            agent_cmd::agent_mcp_tools,
            agent_cmd::mcp_server_tools,
            growth_cmd::growth_get,
            growth_cmd::growth_action,
            a5_cmd::task_list,
            a5_cmd::task_create,
            a5_cmd::task_update,
            a5_cmd::task_delete,
            a5_cmd::task_set_enabled,
            a5_cmd::task_run_now,
            a5_cmd::task_runs,
            a5_cmd::task_emit_event,
            a5_cmd::task_report,
            a5_cmd::memory_list,
            a5_cmd::memory_add,
            a5_cmd::memory_update,
            a5_cmd::memory_delete,
            a5_cmd::memory_clear,
            a5_cmd::memory_prompt,
            a5_cmd::ai_record_usage,
            a5_cmd::ai_usage_summary,
            a5_cmd::ai_usage_recent,
            a5_cmd::ai_budget_check,
            ];
            move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
                let label = invoke.message.webview_ref().label().to_string();
                let command = invoke.message.command().to_string();
                if let Some(reason) = ipc_guard::reject_reason(&label, &command) {
                    log::warn!("IPC 拒绝：{reason}");
                    invoke.resolver.reject(reason);
                    return true;
                }
                handler(invoke)
            }
        })
        .setup(|app| {
            // 日志落盘要在其它初始化之前：数据目录、建窗、恢复的日志都要能进文件
            match crate::paths::app_data_dir(app.handle()) {
                Ok(dir) => {
                    let log_dir = logging::init(&dir);
                    log::info!(
                        "Hi-DesktopPet {} 启动（{}）",
                        app.package_info().version,
                        if log_dir.is_some() {
                            format!("日志目录 {}", dir.join("logs").display())
                        } else {
                            "日志仅终端".to_string()
                        }
                    );
                    if let Some(root) = crate::paths::portable_root() {
                        log::info!("便携模式：应用目录 {}", root.display());
                    }
                }
                Err(err) => log::warn!("取数据目录失败，日志只输出终端：{err}"),
            }

            // 上次是否异常退出：写 WARN 日志后写入本次会话标记（正常退出时删除）
            session::begin(app.handle());

            // 数据目录与数据库
            store::init(app.handle())?;

            // 便携模式：宠物数据根已固定在 `<应用目录>/data/petworkspace`，
            // 清掉配置里从旧机器带过来的绝对 workingDir，避免界面与提示词指回旧路径
            if crate::paths::is_portable() {
                if let Ok(cfg) = config_cmd::load_config() {
                    let has_working = cfg
                        .ai
                        .as_ref()
                        .map(|ai| &ai.agent)
                        .and_then(|agent| agent.working_dir.as_ref())
                        .is_some();
                    if has_working {
                        let _ = config_cmd::patch(serde_json::json!({
                            "ai": { "agent": { "workingDir": null } }
                        }));
                        log::info!("便携模式：已清除旧的自定义工作目录，改用应用目录下 data/petworkspace");
                    }
                }
            }

            // 官方内置扩展（声明式小工具 / 通道包）：确保目录与索引存在（保留用户启停状态）
            if let Err(err) = extensions::ensure_builtin_extensions(app.handle()) {
                log::warn!("初始化官方内置扩展失败：{err}");
            }

            // 便携模式的数据目录与皮肤目录都在应用目录下，不在默认 asset scope（$APPDATA/$RESOURCE）里，
            // 启动时显式放行整棵目录；固定皮肤目录再自动登记进皮肤库
            if crate::paths::is_portable() {
                if let Ok(dir) = crate::paths::app_data_dir(app.handle()) {
                    library::allow_asset_dir(app.handle(), &dir);
                }
                if let Some(dir) = crate::paths::skins_root() {
                    let _ = std::fs::create_dir_all(&dir);
                    library::allow_asset_dir(app.handle(), &dir);
                    match library::sync_fixed_skins(app.handle()) {
                        Ok(0) => {}
                        Ok(count) => log::info!("固定皮肤目录：登记 / 重绑 {count} 个皮肤"),
                        Err(err) => log::warn!("同步固定皮肤目录失败：{err}"),
                    }
                }
            }

            // 已导入皮肤的素材目录要重新加入 asset 白名单（scope 只在内存里）
            library::allow_all_asset_dirs(app.handle());

            // 首次启动且皮肤库为空时，启用随包内置的原创默认宠物「小星团」
            if let Err(err) = library::ensure_default_pet(app.handle()) {
                log::warn!("启用内置默认宠物失败（不影响启动）：{err}");
            }

            // 扩展贡献的通道包同步进通道池（扩展启停 / 卸载时也会再同步）
            if let Err(err) = dock::sync_all_extension_dock() {
                log::warn!("启动时同步扩展通道失败：{err}");
            }

            // 开发模式：每 1.5 秒轮询本地开发目录，变化时热重载并广播（生产安装的扩展不受影响）
            // 正式版没有 dev 扩展热重载需求：不启动轮询线程，省掉常驻的 SQLite 查询
            if cfg!(debug_assertions) {
                let handle = app.handle().clone();
                std::thread::spawn(move || loop {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    let reloaded = extensions::dev_poll_once();
                    for id in reloaded {
                        log::info!("开发模式：检测到变化并热重载 {id}");
                        let _ = handle.emit("extension:changed", ());
                        let _ = handle.emit("widget:changed", ());
                        let _ = handle.emit("skins:changed", ());
                        let _ = handle.emit("dock:changed", ());
                    }
                });
            }

            // 补扫老皮肤的动作列表：`actions` 是后加的列，升级后老记录为 NULL。
            // 放后台线程：Spine 骨架 JSON 很大，不能让启动卡在这一步。
            std::thread::spawn(|| match library::backfill_missing_actions() {
                Ok(0) => {}
                Ok(count) => log::info!("已为 {count} 个已有皮肤补齐动作列表"),
                Err(err) => log::warn!("补齐动作列表失败: {err}"),
            });

            // 宠物窗口（透明 + 置顶 + 不占任务栏；先隐藏创建）
            windows::create_pet_window(app.handle())?;

            // 气泡 / 吐司 / 审批窗口改为按需创建（隐藏态不再常驻 3 个 WebView 渲染进程）：
            // 首次用到时由命令在后台线程建窗，页面加载完成后投递积压载荷；用完隐藏即销毁。
            // 这样启动时只剩宠物窗口一个 webview，常驻内存大幅下降。

            // 位置恢复：优先用上次记录，否则放到工作区右下角
            let cfg = config_cmd::get_config().unwrap_or_default();
            let restored = cfg
                .pet_position
                .and_then(|(x, y)| windows::set_position(app.handle(), "pet", x, y).ok());
            if restored.is_none() {
                let _ = windows::move_to_bottom_right(app.handle(), "pet");
            }

            // 穿透状态恢复：窗口类的属性不随配置文件自动还原
            if cfg.click_through.unwrap_or(false) {
                if let Some(win) = app.get_webview_window("pet") {
                    let _ = win.set_ignore_cursor_events(true);
                }
            }

            // 定位完成后再显示，避免首帧闪在系统默认位置。
            // 「启动时最小化」开着就保持隐藏 —— 宠物仍在跑，从托盘或热键召回。
            if cfg.start_minimized.unwrap_or(false) {
                log::info!("启动时最小化：宠物窗口保持隐藏");
            } else {
                windows::reveal_pet_window(app.handle())?;
            }

            // 贴宠物的坞要跟着宠物走（宠物尺寸变化会被压在坞上面）
            widgets_cmd::follow_pet(app.handle());

            // 桌宠吸附其它窗口（拖到窗口边粘住、随窗口移动、单独拖宠物分离）
            attach::spawn_pet_attach_watcher(app.handle());

            // 全局菜单事件：托盘菜单与右键菜单共用一条通路，
            // 各自按 id 前缀认领，互不干扰
            app.on_menu_event(|app, event| {
                menu_cmd::handle_event(app, event.id().as_ref());
            });

            // 全局快捷键：必须在插件初始化之后注册（这里是 setup，插件此时已就绪）。
            // 失败不静默：每一项的实际结果由 `shortcuts_list` 报给设置页。
            let hotkeys = hotkey::register_all(app.handle());
            let registered = hotkeys.iter().filter(|h| h.registered).count();
            log::info!("全局快捷键：{registered}/{} 项已注册", hotkeys.len());
            for item in hotkeys.iter().filter(|h| h.enabled && !h.registered) {
                log::warn!("快捷键「{}」注册失败（{}）", item.label, item.keys);
            }

            // 托盘
            setup_tray(app.handle())?;

            // A5：定时任务调度线程（到点广播 task:trigger；启动 / 跨日事件任务）
            tasks::spawn_scheduler(app.handle().clone());

            // 小工具：位置回写线程 + 恢复上次可见的实例。
            // 窗口全在 setup 里按需创建，所以这一步必须放在抽屉建完之后。
            widgets_cmd::spawn_bounds_flusher(app.handle().clone());
            widgets_cmd::restore_all(app.handle());

            // 开发便利：调试某个窗口时不用每次去点托盘菜单。
            // 例：`DESKTOPPET_DEV_WINDOW=library npm run tauri:dev`
            // 只认这几个非宠物窗口；拼错时打日志而不是静默，免得以为功能坏了。
            #[cfg(debug_assertions)]
            if let Ok(name) = std::env::var("DESKTOPPET_DEV_WINDOW") {
                let role = match name.as_str() {
                    "library" => Some(WindowRole::Library),
                    "chat" => Some(WindowRole::Chat),
                    "settings" => Some(WindowRole::Settings),
                    _ => None,
                };
                match role {
                    Some(role) => {
                        if let Err(err) = windows::show_window(app.handle(), role) {
                            log::warn!("DEV_WINDOW: 打开 {name} 失败：{err}");
                        }
                    }
                    // 坞是 widget 实例，没有固定窗口可开；给一句明确提示而不是静默失败
                    None if name == "dock" => log::warn!(
                        "DEV_WINDOW: 坞已并入小工具体系，请从库窗口添加，或直接点托盘的「显示快捷通道」"
                    ),
                    None => log::warn!("DEV_WINDOW: 不认识 {name}（library/chat/settings）"),
                }
            }

            Ok(())
        })
        // 小工具窗口被拖动/缩放后把几何写回库（note_bounds 内部按 label 前缀过滤）
        //
        // 两种事件分开传：只有 `Moved` 才算「用户拖动过」，`Resized` 不能把坞的锚点
        // 从「贴宠物」改成「自由摆放」（拖宽一个贴着宠物的坞不该让它脱离宠物）。
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::Moved(_) => widgets_cmd::note_bounds(window, true),
            tauri::WindowEvent::Resized(_) => widgets_cmd::note_bounds(window, false),
            _ => {}
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building Hi-DesktopPet");
    app.run(|handle, event| {
        if let tauri::RunEvent::Exit = event {
            // 只有正常走到退出事件才删会话标记；崩溃 / 强杀会留下它，下次启动报异常退出
            session::end(handle);
            log::info!("Hi-DesktopPet 正常退出");
        }
    });
}

/// 构建托盘图标与右键菜单
fn setup_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    let toggle_pet =
        MenuItem::with_id(app, TRAY_TOGGLE_PET, "显示 / 隐藏宠物", true, None::<&str>)?;
    let toggle_library =
        MenuItem::with_id(app, TRAY_TOGGLE_LIBRARY, "小工具库…", true, None::<&str>)?;
    let toggle_dock = MenuItem::with_id(app, TRAY_TOGGLE_DOCK, "显示快捷通道", true, None::<&str>)?;
    let toggle_chat = MenuItem::with_id(app, TRAY_TOGGLE_CHAT, "打开聊天", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, TRAY_SETTINGS, "设置…", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, TRAY_QUIT, "退出", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &toggle_pet,
            &toggle_library,
            &toggle_dock,
            &toggle_chat,
            &sep,
            &settings,
            &sep,
            &quit,
        ],
    )?;

    TrayIconBuilder::with_id("main")
        // 托盘图标显式指定头部特写（否则 Windows 托盘会沿用默认窗口图标占位图）
        .icon(tauri::image::Image::from_bytes(include_bytes!(
            "../icons/tray.png"
        ))?)
        .menu(&menu)
        .tooltip(format!("Hi-DesktopPet — {}", WindowRole::Pet.label()))
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            match id {
                TRAY_TOGGLE_PET => {
                    if let Some(win) = app.get_webview_window("pet") {
                        let visible = win.is_visible().unwrap_or(false);
                        if visible {
                            let _ = win.hide();
                        } else {
                            let _ = win.show();
                        }
                    }
                }
                TRAY_TOGGLE_LIBRARY => {
                    let _ = windows::show_window(app, WindowRole::Library);
                }
                TRAY_TOGGLE_DOCK => {
                    // 坞是 widget 实例，建窗与贴位都在 widgets 命令层；
                    // 这里只是「有就切显隐、没有就加一个」，所以直接转调
                    let handle = app.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(err) = widgets_cmd::toggle_dock_impl(&handle).await {
                            log::warn!("切换快捷通道坞失败: {err}");
                            // 托盘入口没有窗口可放内联提示，走全局吐司
                            crate::commands::toast::notify(
                                &handle,
                                "error",
                                format!("切换快捷通道坞失败：{err}"),
                            );
                        }
                    });
                }
                TRAY_TOGGLE_CHAT => {
                    let _ = windows::show_window(app, WindowRole::Chat);
                }
                TRAY_SETTINGS => {
                    let _ = windows::show_window(app, WindowRole::Settings);
                }
                TRAY_QUIT => {
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            // 左键单击托盘图标 → 显示/隐藏宠物
            if let tauri::tray::TrayIconEvent::Click {
                button: tauri::tray::MouseButton::Left,
                button_state: tauri::tray::MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(win) = app.get_webview_window("pet") {
                    let visible = win.is_visible().unwrap_or(false);
                    if visible {
                        let _ = win.hide();
                    } else {
                        let _ = win.show();
                        let _ = win.set_focus();
                    }
                }
            }
        })
        .build(app)?;

    Ok(())
}
