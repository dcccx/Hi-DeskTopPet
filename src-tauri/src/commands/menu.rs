//! 宠物右键菜单
//!
//! 用**原生菜单**而不是自绘 HTML：Windows 下原生菜单的 DPI、主题、键盘导航、
//! 屏幕边缘翻转都由系统处理，自绘要复刻这些细节，收益为零。
//!
//! 菜单是每次右键**现构建**的：皮肤列表、勾选状态都依赖当前数据库与配置，
//! 常驻一份菜单就要在每次状态变化时同步勾选，反而更啰嗦。构建成本是一次
//! 菜单项分配，右键频率下完全不值一提。

use serde_json::json;
use tauri::menu::{CheckMenuItemBuilder, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::commands::config;
use crate::library;
use crate::windows::WindowRole;

const ID_SKIN_PREFIX: &str = "pet:skin:";
/// 动作菜单项前缀。后面的部分就是 `ActionSpec.id`（形如 `spine:idle`），
/// 所以动作 id 本身含冒号是允许的 —— 只剥一次前缀。
const ID_ACTION_PREFIX: &str = "pet:act:";
/// 「回到待机」不是素材里的动作，用保留 id 区分
pub const ACTION_IDLE_ID: &str = "__idle__";
const ID_ZOOM_IN: &str = "pet:zoom:in";
const ID_ZOOM_OUT: &str = "pet:zoom:out";
const ID_ZOOM_RESET: &str = "pet:zoom:reset";
const ID_CLICK_THROUGH: &str = "pet:click-through";
const ID_BUBBLES: &str = "pet:bubbles";
const ID_OPACITY_MORE: &str = "pet:opacity:more";
const ID_OPACITY_LESS: &str = "pet:opacity:less";
const ID_OPACITY_RESET: &str = "pet:opacity:reset";
const ID_DOCK: &str = "pet:dock";
/// 养成子菜单项前缀：`pet:growth:<pet|feed|play|open>`
const ID_GROWTH_PREFIX: &str = "pet:growth:";
const ID_LIBRARY: &str = "pet:library";
const ID_SETTINGS: &str = "pet:settings";
const ID_HIDE: &str = "pet:hide";
const ID_QUIT: &str = "pet:quit";

/// 缩放范围与步长
const SCALE_MIN: f64 = 0.4;
const SCALE_MAX: f64 = 2.5;
const SCALE_STEP: f64 = 0.1;

/// 不透明度范围与步长（菜单用 10%，滚轮用更细的 5%，见 PetWindow.tsx）
const OPACITY_MIN: f64 = 0.3;
const OPACITY_MAX: f64 = 1.0;
const OPACITY_STEP: f64 = 0.1;

/// 弹出宠物右键菜单
pub fn show_pet_menu<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let win = app
        .get_webview_window("pet")
        .ok_or_else(|| "宠物窗口不存在".to_string())?;

    // Win32 的 TrackPopupMenu 要求拥有者窗口处于前台，否则菜单会瞬间被丢掉、看起来像「点了没反应」。
    // 用户从别的程序切过来直接右键宠物时，宠物窗口可能还没被激活，这里先补一次前台。
    // 失败不必上报：窗口若已被销毁，后面的 popup 会给出真正的错误。
    let _ = win.set_focus();

    let cfg = config::get_config().unwrap_or_default();
    let current_skin = cfg.current_skin.clone();
    let scale = effective_scale(&cfg);
    let opacity = effective_opacity(&cfg);
    let click_through = cfg.click_through.unwrap_or(false);
    let bubbles = cfg.show_bubbles.unwrap_or(true);

    // ---- 皮肤子菜单 ----
    let mut skin_builder = SubmenuBuilder::new(app, "切换皮肤");
    match library::list() {
        Ok(skins) if !skins.is_empty() => {
            for skin in skins {
                let id = format!("{ID_SKIN_PREFIX}{}", skin.id);
                let checked = current_skin.as_deref() == Some(skin.id.as_str());
                let item = CheckMenuItemBuilder::with_id(id, &skin.name)
                    .checked(checked)
                    .build(app)
                    .map_err(|e| e.to_string())?;
                skin_builder = skin_builder.item(&item);
            }
        }
        Ok(_) => {
            let empty = MenuItemBuilder::with_id("pet:skin:none", "（还没有导入皮肤）")
                .enabled(false)
                .build(app)
                .map_err(|e| e.to_string())?;
            skin_builder = skin_builder.item(&empty);
        }
        Err(err) => {
            let failed = MenuItemBuilder::with_id("pet:skin:error", format!("读取失败：{err}"))
                .enabled(false)
                .build(app)
                .map_err(|e| e.to_string())?;
            skin_builder = skin_builder.item(&failed);
        }
    }
    let skin_menu = skin_builder.build().map_err(|e| e.to_string())?;

    // ---- 动作子菜单 ----
    //
    // 只列**当前皮肤**的动作：动作 id 与素材强绑定（`spine:idle` 换一只皮肤就没意义），
    // 跨皮肤平铺会让菜单变成一长串点不动的项。
    // 菜单是每次右键现构建的，所以这里直接读库，不需要缓存。
    let mut action_builder = SubmenuBuilder::new(app, "动作");
    let current = current_skin
        .as_deref()
        .and_then(|id| library::get(id).ok().flatten());
    match current {
        Some(record) if !record.actions.is_empty() => {
            for action in &record.actions {
                let item = MenuItemBuilder::with_id(
                    format!("{ID_ACTION_PREFIX}{}", action.id),
                    &action.label,
                )
                .build(app)
                .map_err(|e| e.to_string())?;
                action_builder = action_builder.item(&item);
            }
            let idle =
                MenuItemBuilder::with_id(format!("{ID_ACTION_PREFIX}{ACTION_IDLE_ID}"), "回到待机")
                    .build(app)
                    .map_err(|e| e.to_string())?;
            action_builder = action_builder.separator().item(&idle);
        }
        Some(_) => {
            // 二进制 .skel 读不出动画名、静态图没有动作 —— 明确告诉用户为什么这里是空的，
            // 比留一个空子菜单更省一次困惑
            let empty = MenuItemBuilder::with_id("pet:act:none", "（该素材没有可切换的动作）")
                .enabled(false)
                .build(app)
                .map_err(|e| e.to_string())?;
            action_builder = action_builder.item(&empty);
        }
        None => {
            let empty = MenuItemBuilder::with_id("pet:act:none", "（先选一只皮肤）")
                .enabled(false)
                .build(app)
                .map_err(|e| e.to_string())?;
            action_builder = action_builder.item(&empty);
        }
    }
    let action_menu = action_builder.build().map_err(|e| e.to_string())?;

    // ---- 养成子菜单（等级 / 互动 / 档案入口）----
    let growth_view = crate::pet::with_current_db(app, |conn| {
        crate::growth::profile_with(conn, crate::localtime::now_ms())
    })
    .ok();
    let growth_label_text = match &growth_view {
        Some(view) => {
            let next = view
                .next_exp
                .map(|next| format!("/{next}"))
                .unwrap_or_else(|| "（满级）".to_string());
            format!(
                "Lv.{} {} · 经验 {}{}",
                view.level, view.title, view.exp, next
            )
        }
        None => "养成档案读取失败".to_string(),
    };
    let growth_label = MenuItemBuilder::with_id("pet:growth:label", growth_label_text)
        .enabled(false)
        .build(app)
        .map_err(|e| e.to_string())?;
    let growth_pet = MenuItemBuilder::with_id("pet:growth:pet", "摸摸头（+2）")
        .build(app)
        .map_err(|e| e.to_string())?;
    let growth_feed = MenuItemBuilder::with_id("pet:growth:feed", "投喂零食（+5）")
        .build(app)
        .map_err(|e| e.to_string())?;
    let growth_play = MenuItemBuilder::with_id("pet:growth:play", "陪玩一下（+4）")
        .build(app)
        .map_err(|e| e.to_string())?;
    let growth_open = MenuItemBuilder::with_id("pet:growth:open", "查看养成档案…")
        .build(app)
        .map_err(|e| e.to_string())?;
    let growth_menu = SubmenuBuilder::new(app, "养成")
        .item(&growth_label)
        .separator()
        .item(&growth_pet)
        .item(&growth_feed)
        .item(&growth_play)
        .separator()
        .item(&growth_open)
        .build()
        .map_err(|e| e.to_string())?;

    // ---- 缩放下菜单 ----
    let zoom_label = MenuItemBuilder::with_id(
        "pet:zoom:label",
        format!("当前 {}%", (scale * 100.0).round()),
    )
    .enabled(false)
    .build(app)
    .map_err(|e| e.to_string())?;
    let zoom_in = MenuItemBuilder::with_id(ID_ZOOM_IN, "放大（+10%）")
        .enabled(scale < SCALE_MAX - 0.001)
        .build(app)
        .map_err(|e| e.to_string())?;
    let zoom_out = MenuItemBuilder::with_id(ID_ZOOM_OUT, "缩小（-10%）")
        .enabled(scale > SCALE_MIN + 0.001)
        .build(app)
        .map_err(|e| e.to_string())?;
    let zoom_reset = MenuItemBuilder::with_id(ID_ZOOM_RESET, "重置为 100%")
        .enabled((scale - 1.0).abs() > 0.001)
        .build(app)
        .map_err(|e| e.to_string())?;
    let zoom_menu = SubmenuBuilder::new(app, "缩放")
        .item(&zoom_label)
        .separator()
        .item(&zoom_in)
        .item(&zoom_out)
        .separator()
        .item(&zoom_reset)
        .build()
        .map_err(|e| e.to_string())?;

    // ---- 不透明度子菜单 ----
    let opacity_label = MenuItemBuilder::with_id(
        "pet:opacity:label",
        format!("当前 {}%", (opacity * 100.0).round()),
    )
    .enabled(false)
    .build(app)
    .map_err(|e| e.to_string())?;
    let opacity_less = MenuItemBuilder::with_id(ID_OPACITY_LESS, "更透明（-10%）")
        .enabled(opacity > OPACITY_MIN + 0.001)
        .build(app)
        .map_err(|e| e.to_string())?;
    let opacity_more = MenuItemBuilder::with_id(ID_OPACITY_MORE, "更不透明（+10%）")
        .enabled(opacity < OPACITY_MAX - 0.001)
        .build(app)
        .map_err(|e| e.to_string())?;
    let opacity_reset = MenuItemBuilder::with_id(ID_OPACITY_RESET, "重置为 100%")
        .enabled((opacity - 1.0).abs() > 0.001)
        .build(app)
        .map_err(|e| e.to_string())?;
    let opacity_menu = SubmenuBuilder::new(app, "不透明度")
        .item(&opacity_label)
        .separator()
        .item(&opacity_less)
        .item(&opacity_more)
        .separator()
        .item(&opacity_reset)
        .build()
        .map_err(|e| e.to_string())?;

    // ---- 勾选项 ----
    // 标签里带上救命键：开了穿透之后菜单就点不出来了，用户得先知道怎么切回来
    let click_label = match crate::hotkey::active() {
        Some(key) => format!("点击穿透（{} 可切回）", pretty_shortcut(&key)),
        None => "点击穿透（宠物不挡鼠标）".to_string(),
    };
    let click_item = CheckMenuItemBuilder::with_id(ID_CLICK_THROUGH, click_label)
        .checked(click_through)
        .build(app)
        .map_err(|e| e.to_string())?;
    let bubble_item = CheckMenuItemBuilder::with_id(ID_BUBBLES, "显示气泡台词")
        .checked(bubbles)
        .build(app)
        .map_err(|e| e.to_string())?;

    // 坞是 widget 实例（可能有多个），勾选态取第一个：这个菜单项只是「有没有坞在屏幕上」
    let dock_visible = crate::widgets::list()
        .map(|list| list.iter().any(|inst| inst.kind == "dock" && inst.visible))
        .unwrap_or(false);
    let dock_item = CheckMenuItemBuilder::with_id(ID_DOCK, "快捷通道坞")
        .checked(dock_visible)
        .build(app)
        .map_err(|e| e.to_string())?;

    let library_item = CheckMenuItemBuilder::with_id(ID_LIBRARY, "小工具库")
        .checked(
            app.get_webview_window("library")
                .and_then(|w| w.is_visible().ok())
                .unwrap_or(false),
        )
        .build(app)
        .map_err(|e| e.to_string())?;

    let settings = MenuItemBuilder::with_id(ID_SETTINGS, "设置…")
        .build(app)
        .map_err(|e| e.to_string())?;
    let hide = MenuItemBuilder::with_id(ID_HIDE, "隐藏宠物")
        .build(app)
        .map_err(|e| e.to_string())?;
    let quit = MenuItemBuilder::with_id(ID_QUIT, "退出")
        .build(app)
        .map_err(|e| e.to_string())?;

    let menu = MenuBuilder::new(app)
        .item(&skin_menu)
        .item(&action_menu)
        .item(&growth_menu)
        .item(&zoom_menu)
        .item(&opacity_menu)
        .separator()
        .item(&click_item)
        .item(&bubble_item)
        .separator()
        .item(&dock_item)
        .item(&library_item)
        .item(&settings)
        .item(&hide)
        .separator()
        .item(&quit)
        .build()
        .map_err(|e| e.to_string())?;

    win.popup_menu(&menu).map_err(|e| e.to_string())
}

/* -------------------------------------------------------------------------- */
/* 小工具右键菜单                                                              */
/* -------------------------------------------------------------------------- */

const ID_WIDGET_LOCK_PREFIX: &str = "widget:lock:";
const ID_WIDGET_THROUGH_PREFIX: &str = "widget:through:";
const ID_WIDGET_PARAMS_PREFIX: &str = "widget:params:";
const ID_WIDGET_REMOVE_PREFIX: &str = "widget:remove:";
const ID_WIDGET_LIBRARY: &str = "widget:library";
/// 坞专属的三项：显示名称 / 列数 / 贴住宠物
const ID_WIDGET_NAME_PREFIX: &str = "widget:name:";
const ID_WIDGET_COLS_PREFIX: &str = "widget:cols:";
const ID_WIDGET_FOLLOW_PREFIX: &str = "widget:follow:";
const ID_WIDGET_ORIENT_PREFIX: &str = "widget:orient:";

/// 坞条目的菜单 id 前缀
///
/// 分成两类，因为两类动作的执行者不同：
/// - `dock:run|reveal|copy|admin:` —— 后端直接做完（路径、剪贴板、提权）
/// - `dock:ui|move:` —— 转给坞窗口（编辑 / 隐藏 / 删除 / 移组，都是前端状态）
const ID_DOCK_UI_PREFIX: &str = "dock:ui:";
const ID_DOCK_MOVE_PREFIX: &str = "dock:move:";
const ID_DOCK_RUN_PREFIX: &str = "dock:run:";
const ID_DOCK_REVEAL_PREFIX: &str = "dock:reveal:";
const ID_DOCK_COPY_PREFIX: &str = "dock:copy:";
const ID_DOCK_ADMIN_PREFIX: &str = "dock:admin:";

/// 弹出某个小工具的右键菜单
///
/// **必须是原生菜单，不能用 HTML 菜单**：时钟窗口只有 220×96，一张 200×120 的
/// HTML 菜单根本放不下，会被窗口边缘裁掉一半；原生菜单由系统画在窗口之外，
/// 还有 DPI、主题、键盘导航、屏幕边缘翻转，复刻这些自绘收益为零。
///
/// 两个勾选项的语义：
/// - **锁定位置与大小**：前端据此不挂 `data-tauri-drag-region`，后端关 `resizable`（坞隐藏把手）
/// - **鼠标穿透**：鼠标点它等于点它下面的窗口；勾上会强制置顶（理由见
///   `widgets::set_flags_impl`）
pub fn show_widget_menu<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    let inst = crate::widgets::get(id)?.ok_or_else(|| format!("实例不存在：{id}"))?;
    let win = app
        .get_webview_window(id)
        .ok_or_else(|| "这个小工具当前没有窗口".to_string())?;

    // 同宠物：TrackPopupMenu 要求拥有者窗口在前台，否则菜单会被瞬间丢掉，
    // 表现为「右键点了没反应」。失败不必上报，后面的 popup 会给出真正的错误。
    let _ = win.set_focus();

    let locked = crate::widgets::config_bool(&inst.config, "locked");
    let through = crate::widgets::config_bool(&inst.config, "clickThrough");
    let is_dock = inst.kind == "dock";

    let lock_item =
        CheckMenuItemBuilder::with_id(format!("{ID_WIDGET_LOCK_PREFIX}{id}"), "锁定位置与大小")
            .checked(locked)
            .build(app)
            .map_err(|e| e.to_string())?;
    let through_item =
        CheckMenuItemBuilder::with_id(format!("{ID_WIDGET_THROUGH_PREFIX}{id}"), "鼠标穿透")
            .checked(through)
            .build(app)
            .map_err(|e| e.to_string())?;
    let library_item = MenuItemBuilder::with_id(ID_WIDGET_LIBRARY, "小工具库…")
        .build(app)
        .map_err(|e| e.to_string())?;
    let remove_item =
        MenuItemBuilder::with_id(format!("{ID_WIDGET_REMOVE_PREFIX}{id}"), "关闭并移除")
            .build(app)
            .map_err(|e| e.to_string())?;

    // 扩展小工具的参数编辑在「设置 → 小工具」：原生菜单只负责把用户送过去并定位到这一行
    // （时钟窗口放不下参数表单，也不该在桌面小工具上再长一套输入控件）。
    let is_extension = crate::commands::widgets::widget_kinds()
        .iter()
        .any(|cap| cap.id == inst.kind && cap.source == "extension");
    let params_item = if is_extension {
        Some(
            MenuItemBuilder::with_id(format!("{ID_WIDGET_PARAMS_PREFIX}{id}"), "参数…")
                .build(app)
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };

    // 坞专属：列数、名称、吸附。放在同一个原生菜单里而不是坞内的 HTML 菜单 ——
    // 坞只有 56 宽，HTML 菜单会被窗口边缘裁掉（§18.3）。
    let dock_extra = if is_dock {
        let show_name = crate::widgets::config_bool(&inst.config, "showName");
        let follows = crate::widgets::config_anchor(&inst.config) == "follow-pet-right";
        // 列数上限按「工作区宽 × 90%」实时算，不再写死 4 列；菜单只列常用档
        // （1–8 列），拖宽超过 8 列时把当前档补进列表，保证勾选态能对得上。
        let max_cols = crate::commands::widgets::dock_max_cols(app, &inst, show_name).max(1);
        let cols = crate::widgets::config_u32(&inst.config, "cols", 1).clamp(1, max_cols);
        let listed = max_cols.min(8);

        let name_item =
            CheckMenuItemBuilder::with_id(format!("{ID_WIDGET_NAME_PREFIX}{id}"), "显示名称")
                .checked(show_name)
                .enabled(!locked)
                .build(app)
                .map_err(|e| e.to_string())?;

        let mut cols_builder = SubmenuBuilder::new(app, format!("列数（当前 {cols}）"));
        for n in 1..=listed {
            let entry = CheckMenuItemBuilder::with_id(
                format!("{ID_WIDGET_COLS_PREFIX}{id}:{n}"),
                format!("{n} 列"),
            )
            .checked(n == cols)
            .enabled(!locked)
            .build(app)
            .map_err(|e| e.to_string())?;
            cols_builder = cols_builder.item(&entry);
        }
        if cols > listed {
            let entry = CheckMenuItemBuilder::with_id(
                format!("{ID_WIDGET_COLS_PREFIX}{id}:{cols}"),
                format!("{cols} 列"),
            )
            .checked(true)
            .enabled(!locked)
            .build(app)
            .map_err(|e| e.to_string())?;
            cols_builder = cols_builder.item(&entry);
        }
        let cols_menu = cols_builder.build().map_err(|e| e.to_string())?;

        let follow_item =
            CheckMenuItemBuilder::with_id(format!("{ID_WIDGET_FOLLOW_PREFIX}{id}"), "贴住宠物")
                .checked(follows)
                .build(app)
                .map_err(|e| e.to_string())?;
        let horizontal = crate::widgets::config_str(&inst.config, "orientation").as_deref()
            == Some("horizontal");
        let orient_item = CheckMenuItemBuilder::with_id(
            format!("{ID_WIDGET_ORIENT_PREFIX}{id}"),
            "横向模式（图标横排）",
        )
        .checked(horizontal)
        .enabled(!locked)
        .build(app)
        .map_err(|e| e.to_string())?;

        Some(
            SubmenuBuilder::new(app, "快捷通道")
                .item(&name_item)
                .item(&orient_item)
                .item(&cols_menu)
                .separator()
                .item(&follow_item)
                .build()
                .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };

    let mut builder = MenuBuilder::new(app);
    if let Some(extra) = &dock_extra {
        builder = builder.item(extra).separator();
    }
    builder = builder.item(&lock_item).item(&through_item);
    if let Some(params) = &params_item {
        builder = builder.item(params);
    }
    let menu = builder
        .separator()
        .item(&library_item)
        .item(&remove_item)
        .build()
        .map_err(|e| e.to_string())?;

    win.popup_menu(&menu).map_err(|e| e.to_string())
}

/// 弹出某个通道项的右键菜单
///
/// 挂在**坞窗口**上弹，但菜单本身由系统画在窗口之外 —— 坞只有 56 宽，自绘菜单
/// 会被窗口边缘裁成一条（同小工具菜单的理由，§18.3）。
///
/// 分组子菜单只列**其它**组：点当前组等于什么都没做，留着只会让人以为没生效。
/// 「新建分组」不在这里 —— 原生菜单没有输入框，改分组名走「编辑…」表单。
pub fn show_dock_item_menu<R: Runtime>(
    app: &AppHandle<R>,
    widget_id: &str,
    item_id: &str,
) -> Result<(), String> {
    let item = crate::dock::get(item_id)?;
    let win = app
        .get_webview_window(widget_id)
        .ok_or_else(|| "这个坞当前没有窗口".to_string())?;

    // 同宠物与小工具：TrackPopupMenu 要求拥有者窗口在前台
    let _ = win.set_focus();

    let is_url = item.kind == "url";
    let open = MenuItemBuilder::with_id(format!("{ID_DOCK_RUN_PREFIX}{item_id}"), "打开")
        .build(app)
        .map_err(|e| e.to_string())?;
    let reveal =
        MenuItemBuilder::with_id(format!("{ID_DOCK_REVEAL_PREFIX}{item_id}"), "打开所在位置")
            .enabled(!is_url)
            .build(app)
            .map_err(|e| e.to_string())?;
    let copy = MenuItemBuilder::with_id(
        format!("{ID_DOCK_COPY_PREFIX}{item_id}"),
        if is_url {
            "复制链接"
        } else {
            "复制路径"
        },
    )
    .build(app)
    .map_err(|e| e.to_string())?;
    let admin = MenuItemBuilder::with_id(
        format!("{ID_DOCK_ADMIN_PREFIX}{item_id}"),
        "以管理员身份运行",
    )
    .enabled(item.kind == "app")
    .build(app)
    .map_err(|e| e.to_string())?;

    let mut move_builder = SubmenuBuilder::new(app, "移到分组");
    let groups = crate::dock::groups().unwrap_or_else(|_| vec!["默认".to_string()]);
    let others: Vec<&str> = groups
        .iter()
        .map(String::as_str)
        .filter(|name| *name != item.group_name)
        .collect();
    if others.is_empty() {
        let empty = MenuItemBuilder::with_id("dock:move:none", "（还没有其它分组）")
            .enabled(false)
            .build(app)
            .map_err(|e| e.to_string())?;
        move_builder = move_builder.item(&empty);
    } else {
        for group in others {
            let entry = MenuItemBuilder::with_id(
                format!("{ID_DOCK_MOVE_PREFIX}{widget_id}:{item_id}:{group}"),
                group,
            )
            .build(app)
            .map_err(|e| e.to_string())?;
            move_builder = move_builder.item(&entry);
        }
    }
    let move_menu = move_builder.build().map_err(|e| e.to_string())?;

    let edit = MenuItemBuilder::with_id(
        format!("{ID_DOCK_UI_PREFIX}{widget_id}:edit:{item_id}"),
        "编辑…",
    )
    .build(app)
    .map_err(|e| e.to_string())?;
    let (hide_action, hide_label) = if item.hidden {
        ("unhide", "取消隐藏")
    } else {
        ("hide", "隐藏此项")
    };
    let hide = MenuItemBuilder::with_id(
        format!("{ID_DOCK_UI_PREFIX}{widget_id}:{hide_action}:{item_id}"),
        hide_label,
    )
    .build(app)
    .map_err(|e| e.to_string())?;
    let remove = MenuItemBuilder::with_id(
        format!("{ID_DOCK_UI_PREFIX}{widget_id}:delete:{item_id}"),
        "删除",
    )
    .build(app)
    .map_err(|e| e.to_string())?;

    let menu = MenuBuilder::new(app)
        .item(&open)
        .item(&reveal)
        .item(&copy)
        .item(&admin)
        .separator()
        .item(&move_menu)
        .item(&edit)
        .item(&hide)
        .separator()
        .item(&remove)
        .build()
        .map_err(|e| e.to_string())?;

    win.popup_menu(&menu).map_err(|e| e.to_string())
}

/// 改坞的布局参数（列数 / 显示名称 / 锚点）
///
/// 三者在同一条路上：config 落库 → 宽度与贴位由 `set_width_impl` 一并收尾
/// （它内部走 `reattach_dock`，锚点变了也会顺带重贴）→ 广播 `widget:changed`
/// 让坞窗口把新的 `cols` / `showName` 读进渲染。
///
/// 宽度为什么由后端算：`set_size` 只能经 IPC 命令落到主线程，前端自己算完再传进来
/// 会让「配置已改、窗口还没改」之间出现一段可见的中间态。这里一次写完。
fn apply_dock_layout<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    cols: Option<u32>,
    show_name: Option<bool>,
    anchor: Option<&str>,
    orientation: Option<&str>,
) -> Result<(), String> {
    let inst = crate::widgets::get(id)?.ok_or_else(|| format!("实例不存在：{id}"))?;
    if inst.kind != "dock" {
        return Err("只有快捷通道有这些布局参数".to_string());
    }

    let cur_cols = crate::widgets::config_u32(&inst.config, "cols", 1);
    let cur_name = crate::widgets::config_bool(&inst.config, "showName");
    let next_name = show_name.unwrap_or(cur_name);
    // 列数按新显示名称下当前显示器的可容纳列数夹取（名称档多占 16px）
    let max_cols = crate::commands::widgets::dock_max_cols(app, &inst, next_name).max(1);
    let next_cols = cols.unwrap_or(cur_cols).clamp(1, max_cols);

    let mut config = inst.config.clone();
    config = crate::widgets::with_config_u32(&config, "cols", next_cols);
    if let Some(on) = show_name {
        config = crate::widgets::with_config_bool(&config, "showName", on);
    }
    if let Some(a) = anchor {
        config = crate::widgets::with_config_str(&config, "anchor", a);
    }
    if let Some(o) = orientation {
        config = crate::widgets::with_config_str(&config, "orientation", o);
    }
    crate::widgets::set_config(id, &config)?;

    if next_cols != cur_cols || next_name != cur_name || anchor.is_some() || orientation.is_some() {
        let width = crate::widgets::dock_width(next_cols, next_name);
        crate::commands::widgets::set_width_impl(app, id, width)?;
    }

    let _ = app.emit("widget:changed", ());
    Ok(())
}

/// 通道项的显示名（用于全局吐司文案）；条目已被删时回落成通称
fn dock_label(item_id: &str) -> String {
    crate::dock::get(item_id)
        .map(|item| item.label)
        .unwrap_or_else(|_| "通道项".to_string())
}

/// 处理菜单点击。只认 `pet:` 前缀，托盘菜单的 id 一律放过
pub fn handle_event<R: Runtime>(app: &AppHandle<R>, id: &str) {
    // ---- 养成子菜单 ----
    if let Some(rest) = id.strip_prefix(ID_GROWTH_PREFIX) {
        handle_growth_menu(app, rest);
        return;
    }
    // ---- 快捷通道条目（坞里的图标）----
    //
    // 路径类动作（打开 / 定位 / 复制 / 提权）在这里直接做完；
    // UI 类动作（编辑 / 隐藏 / 删除 / 移组）交给坞窗口自己处理 ——
    // 那几件事要改的是前端状态（选中的是哪一项、吐司撤销快照），后端代劳反而绕。
    if let Some(rest) = id.strip_prefix(ID_DOCK_UI_PREFIX) {
        let mut parts = rest.splitn(3, ':');
        if let (Some(widget_id), Some(action), Some(item_id)) =
            (parts.next(), parts.next(), parts.next())
        {
            let _ = app.emit_to(
                widget_id,
                "dock:item-action",
                json!({ "action": action, "itemId": item_id }),
            );
        }
        return;
    }
    if let Some(rest) = id.strip_prefix(ID_DOCK_MOVE_PREFIX) {
        // 组名是用户输入的，可能含冒号 —— 前三段之外全是组名
        let mut parts = rest.splitn(3, ':');
        if let (Some(widget_id), Some(item_id), Some(group)) =
            (parts.next(), parts.next(), parts.next())
        {
            let _ = app.emit_to(
                widget_id,
                "dock:item-action",
                json!({ "action": "move", "itemId": item_id, "group": group }),
            );
        }
        return;
    }
    if let Some(item_id) = id.strip_prefix(ID_DOCK_RUN_PREFIX) {
        if let Err(err) = crate::dock::launch(app, item_id) {
            log::warn!("打开通道项失败: {err}");
            let label = dock_label(item_id);
            crate::commands::toast::notify(app, "error", format!("无法打开「{label}」：{err}"));
        }
        return;
    }
    if let Some(item_id) = id.strip_prefix(ID_DOCK_REVEAL_PREFIX) {
        if let Err(err) = crate::dock::get(item_id).and_then(|item| crate::dock::reveal(&item)) {
            log::warn!("定位通道项失败: {err}");
            let label = dock_label(item_id);
            crate::commands::toast::notify(app, "error", format!("无法定位「{label}」：{err}"));
        }
        return;
    }
    if let Some(item_id) = id.strip_prefix(ID_DOCK_COPY_PREFIX) {
        // 菜单动作没有窗口可放反馈：复制成功与失败都走全局吐司，
        // 否则用户点「复制路径」永远不知道 Clipboard 里有没有东西
        match crate::commands::dock::copy_target_impl(app, item_id) {
            Ok(()) => {
                let text = match crate::dock::get(item_id) {
                    Ok(item) if item.kind == "url" => "已复制链接",
                    _ => "已复制路径",
                };
                crate::commands::toast::notify(app, "success", text);
            }
            Err(err) => {
                log::warn!("复制通道项目标失败: {err}");
                crate::commands::toast::notify(app, "error", format!("复制失败：{err}"));
            }
        }
        return;
    }
    if let Some(item_id) = id.strip_prefix(ID_DOCK_ADMIN_PREFIX) {
        if let Err(err) =
            crate::dock::get(item_id).and_then(|item| crate::dock::run_as_admin(&item))
        {
            log::warn!("以管理员运行通道项失败: {err}");
            let label = dock_label(item_id);
            crate::commands::toast::notify(
                app,
                "error",
                format!("以管理员身份运行「{label}」失败：{err}"),
            );
        }
        return;
    }

    // ---- 小工具右键菜单 ----
    if let Some(widget_id) = id.strip_prefix(ID_WIDGET_NAME_PREFIX) {
        let next = crate::widgets::get(widget_id)
            .ok()
            .flatten()
            .map(|inst| !crate::widgets::config_bool(&inst.config, "showName"))
            .unwrap_or(false);
        if let Err(err) = apply_dock_layout(app, widget_id, None, Some(next), None, None) {
            log::warn!("切换坞名称失败: {err}");
        }
        return;
    }
    if let Some(rest) = id.strip_prefix(ID_WIDGET_COLS_PREFIX) {
        // `widget:cols:<实例 id>:<列数>`；实例 id 里没有冒号，从右边切一刀最稳
        if let Some((widget_id, n)) = rest.rsplit_once(':') {
            let cols = n.parse::<u32>().unwrap_or(1);
            if let Err(err) = apply_dock_layout(app, widget_id, Some(cols), None, None, None) {
                log::warn!("调整坞列数失败: {err}");
            }
        }
        return;
    }
    if let Some(widget_id) = id.strip_prefix(ID_WIDGET_ORIENT_PREFIX) {
        let next = crate::widgets::get(widget_id)
            .ok()
            .flatten()
            .map(|inst| {
                if crate::widgets::config_str(&inst.config, "orientation").as_deref()
                    == Some("horizontal")
                {
                    "vertical"
                } else {
                    "horizontal"
                }
            })
            .unwrap_or("vertical");
        if let Err(err) = apply_dock_layout(app, widget_id, None, None, None, Some(next)) {
            log::warn!("切换坞方向失败: {err}");
        }
        return;
    }
    if let Some(widget_id) = id.strip_prefix(ID_WIDGET_FOLLOW_PREFIX) {
        // 点一下就在「贴住宠物 / 自由摆放」之间切。勾选态是当前状态，所以取反。
        let next = crate::widgets::get(widget_id)
            .ok()
            .flatten()
            .map(|inst| crate::widgets::config_anchor(&inst.config) != "follow-pet-right")
            .unwrap_or(false);
        let anchor = if next { "follow-pet-right" } else { "free" };
        if let Err(err) = apply_dock_layout(app, widget_id, None, None, Some(anchor), None) {
            log::warn!("切换坞吸附失败: {err}");
        }
        return;
    }
    if let Some(widget_id) = id.strip_prefix(ID_WIDGET_LOCK_PREFIX) {
        let next = crate::widgets::get(widget_id)
            .ok()
            .flatten()
            .map(|inst| !crate::widgets::config_bool(&inst.config, "locked"))
            .unwrap_or(false);
        if let Err(err) = crate::commands::widgets::set_flags_impl(app, widget_id, Some(next), None)
        {
            log::warn!("切换小工具锁定失败: {err}");
        }
        return;
    }
    if let Some(widget_id) = id.strip_prefix(ID_WIDGET_THROUGH_PREFIX) {
        let next = crate::widgets::get(widget_id)
            .ok()
            .flatten()
            .map(|inst| !crate::widgets::config_bool(&inst.config, "clickThrough"))
            .unwrap_or(false);
        if let Err(err) = crate::commands::widgets::set_flags_impl(app, widget_id, None, Some(next))
        {
            log::warn!("切换小工具穿透失败: {err}");
        }
        return;
    }
    if let Some(widget_id) = id.strip_prefix(ID_WIDGET_PARAMS_PREFIX) {
        if let Err(err) = crate::commands::app::open_widget_params(app, widget_id) {
            log::warn!("打开小工具参数页失败: {err}");
            crate::commands::toast::notify(app, "error", format!("打开参数设置失败：{err}"));
        }
        return;
    }
    if let Some(widget_id) = id.strip_prefix(ID_WIDGET_REMOVE_PREFIX) {
        // 菜单点偏一格就命中这一项，而它原来没有任何确认也没有撤销（§18.7）。
        // 改成先弹一次原生确认：一次多余的点击，换掉一次「桌面上的东西突然没了」。
        crate::commands::widgets::confirm_remove_widget(app, widget_id);
        return;
    }
    if id == ID_WIDGET_LIBRARY {
        if let Err(err) = crate::windows::toggle_window(app, WindowRole::Library) {
            log::warn!("切换小工具库失败: {err}");
        }
        return;
    }

    if let Some(action_id) = id.strip_prefix(ID_ACTION_PREFIX) {
        // `pet:act:none` 是占位项（已禁用），点不到，但要防手滑
        if action_id == "none" || action_id.is_empty() {
            return;
        }
        emit_action(app, action_id);
        return;
    }

    if let Some(skin_id) = id.strip_prefix(ID_SKIN_PREFIX) {
        if skin_id == "none" || skin_id == "error" {
            return;
        }
        if let Err(err) = crate::commands::skins::skins_activate(app.clone(), skin_id.to_string()) {
            log::warn!("切换皮肤失败: {err}");
            crate::commands::toast::notify(app, "error", format!("切换皮肤失败：{err}"));
        }
        return;
    }

    match id {
        ID_ZOOM_IN => step_scale(app, SCALE_STEP),
        ID_ZOOM_OUT => step_scale(app, -SCALE_STEP),
        ID_ZOOM_RESET => apply_scale(app, 1.0),
        ID_OPACITY_MORE => step_opacity(app, OPACITY_STEP),
        ID_OPACITY_LESS => step_opacity(app, -OPACITY_STEP),
        ID_OPACITY_RESET => apply_opacity(app, 1.0),
        ID_CLICK_THROUGH => {
            let cfg = config::get_config().unwrap_or_default();
            let next = !cfg.click_through.unwrap_or(false);
            let _ = config::patch_and_emit(app, json!({ "clickThrough": next }));
            if let Some(win) = app.get_webview_window("pet") {
                let _ = win.set_ignore_cursor_events(next);
            }
        }
        ID_BUBBLES => {
            let cfg = config::get_config().unwrap_or_default();
            let next = !cfg.show_bubbles.unwrap_or(true);
            let _ = config::patch_and_emit(app, json!({ "showBubbles": next }));
            if !next {
                let _ = crate::commands::bubble::hide_bubble(app.clone(), None);
            }
        }
        ID_DOCK => {
            // 菜单回调是同步的，而 toggle_dock 要建 webview（必须异步），交给 runtime
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = crate::commands::widgets::toggle_dock_impl(&handle).await {
                    log::warn!("切换快捷通道坞失败: {err}");
                    crate::commands::toast::notify(
                        &handle,
                        "error",
                        format!("切换快捷通道坞失败：{err}"),
                    );
                }
            });
        }
        ID_LIBRARY => {
            if let Err(err) = crate::windows::toggle_window(app, WindowRole::Library) {
                log::warn!("切换小工具库失败: {err}");
            }
        }
        ID_SETTINGS => {
            windows_show(app, WindowRole::Settings);
        }
        ID_HIDE => {
            if let Some(win) = app.get_webview_window("pet") {
                let _ = win.hide();
            }
        }
        ID_QUIT => app.exit(0),
        _ => {}
    }
}

fn windows_show<R: Runtime>(app: &AppHandle<R>, role: WindowRole) {
    let _ = crate::windows::show_window(app, role);
}

/// 把「播放动作」请求转给宠物窗口
///
/// 走事件而不是直接调渲染器：渲染器活在 WebView 里，后端只能发消息。
/// 这条事件就是动作播放的**唯一入口** —— 右键菜单、将来的桌面交互事件、
/// 小工具与 AI 调用全部落到这里，不需要各自去理解渲染器。
pub fn emit_action<R: Runtime>(app: &AppHandle<R>, action_id: &str) {
    let Some(win) = app.get_webview_window("pet") else {
        log::warn!("宠物窗口不存在，忽略动作 {action_id}");
        return;
    };
    if let Err(err) = win.emit("pet:action", json!({ "actionId": action_id })) {
        log::warn!("下发动作失败: {err}");
    }
}

/// 处理右键「养成」子菜单：互动（摸摸头 / 投喂 / 陪玩）与打开档案
fn handle_growth_menu<R: Runtime>(app: &AppHandle<R>, action: &str) {
    if action == "open" {
        if let Err(err) = crate::commands::app::open_settings_page_impl(app, "growth") {
            log::warn!("打开养成档案失败: {err}");
        }
        return;
    }
    if action == "label" || action.is_empty() {
        return;
    }
    let now = crate::localtime::now_ms();
    match crate::pet::with_current_db(app, |conn| {
        crate::growth::record_action_with(conn, action, now)
    }) {
        Ok(result) => {
            let text = if result.capped {
                format!("今天{}已经很多次啦，明天再来吧～", result.label)
            } else if result.level_up {
                format!(
                    "{}：经验 +{}，升到 Lv.{} 啦！",
                    result.label, result.gained_exp, result.level_after
                )
            } else if result.checkin_bonus > 0 {
                format!(
                    "{}：经验 +{}（连续签到 +{}，已连续 {} 天）",
                    result.label, result.gained_exp, result.checkin_bonus, result.streak
                )
            } else {
                format!("{}：经验 +{}", result.label, result.gained_exp)
            };
            let _ = crate::commands::bubble::say_bubble(app.clone(), text, Some(4_000));
            let cue = if result.level_up { "success" } else { "click" };
            emit_cue(app, cue, Some(3.0));
        }
        Err(err) => {
            log::warn!("养成互动失败: {err}");
            crate::commands::toast::notify(app, "error", format!("养成互动失败：{err}"));
        }
    }
}

/// 把语义 cue 请求转给宠物窗口
///
/// 调用方只说「为什么动」（思考 / 拖放 / 成功 / 失败 / 回待机），具体播哪个
/// 动作或表情由前端 `PetDirector` 按当前皮肤的动作池解析。将来的 AI、拖放
/// 与工具状态直接走这条通道，不需要知道皮肤素材里叫什么名字。
pub fn emit_cue<R: Runtime>(app: &AppHandle<R>, cue: &str, hold_sec: Option<f64>) {
    let Some(win) = app.get_webview_window("pet") else {
        log::warn!("宠物窗口不存在，忽略 cue {cue}");
        return;
    };
    let payload = match hold_sec {
        Some(sec) if sec.is_finite() => json!({ "cue": cue, "holdSec": sec }),
        _ => json!({ "cue": cue }),
    };
    if let Err(err) = win.emit("pet:cue", payload) {
        log::warn!("下发 cue 失败: {err}");
    }
}

fn effective_scale(cfg: &config::AppConfig) -> f64 {
    cfg.pet_scale.unwrap_or(1.0).clamp(SCALE_MIN, SCALE_MAX)
}

fn step_scale<R: Runtime>(app: &AppHandle<R>, delta: f64) {
    let cfg = config::get_config().unwrap_or_default();
    // 先 round 再 clamp：0.1 的累加会积出 0.7999999，菜单上会显示成 80% 但内部不等
    let next = ((effective_scale(&cfg) + delta) * 100.0).round() / 100.0;
    apply_scale(app, next);
}

fn apply_scale<R: Runtime>(app: &AppHandle<R>, scale: f64) {
    let scale = scale.clamp(SCALE_MIN, SCALE_MAX);
    // 只写配置并广播 `config:changed` —— 窗口该多大由前端算（它才知道包围盒），
    // 后端不再重复下发一次 `pet:scale`，避免同一件事有两条通路。
    if let Err(err) = config::patch_and_emit(app, json!({ "petScale": scale })) {
        log::warn!("写入缩放失败: {err}");
    }
}

fn effective_opacity(cfg: &config::AppConfig) -> f64 {
    cfg.panel_opacity
        .unwrap_or(1.0)
        .clamp(OPACITY_MIN, OPACITY_MAX)
}

fn step_opacity<R: Runtime>(app: &AppHandle<R>, delta: f64) {
    let cfg = config::get_config().unwrap_or_default();
    let next = ((effective_opacity(&cfg) + delta) * 100.0).round() / 100.0;
    apply_opacity(app, next);
}

fn apply_opacity<R: Runtime>(app: &AppHandle<R>, opacity: f64) {
    let opacity = opacity.clamp(OPACITY_MIN, OPACITY_MAX);
    // 与缩放同理：只改配置，透明度由宠物窗口自己套到 canvas 上
    if let Err(err) = config::patch_and_emit(app, json!({ "panelOpacity": opacity })) {
        log::warn!("写入不透明度失败: {err}");
    }
}

/// `CommandOrControl+Alt+C` → `Ctrl+Alt+C`（菜单是面向 Windows 用户的）
fn pretty_shortcut(shortcut: &str) -> String {
    shortcut
        .replace("CommandOrControl", "Ctrl")
        .replace("Command", "Cmd")
        .replace("Control", "Ctrl")
}
