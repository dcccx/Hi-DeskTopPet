//! 全局快捷键
//!
//! 两层结构：
//!   - [`ACTIONS`]：**可绑定**的动作表（id / 标题 / 说明 / 默认组合 / 退让组合）
//!   - `ACTIVE`：运行期实际注册成功的组合 —— 界面显示的是这一份，不是配置
//!
//! 为什么要有「退让」：全局热键是独占资源。`Ctrl+Alt+C` 被别的软件占着时不能静默失效 ——
//! 尤其「切换点击穿透」是救命键：宠物点了穿透之后就不再接收鼠标事件，右键菜单也弹不出来，
//! 这一条是唯一能把它点回来的入口。所以首选组合失败会试下一个候选。
//!
//! 改键流程：设置页 → [`shortcuts_set`] → 写配置 `shortcuts` → [`register_all`] 全量重注册。
//! **全量**而不是单条：`unregister_all()` 之后状态最干净，不会留下「旧组合还在系统里、
//! 按下去触发同一个动作」这种半残绑定。

use std::str::FromStr;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager as _, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

use crate::commands::config;
use crate::windows::WindowRole;

/// 一个可绑定的动作
pub struct HotkeyAction {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    /// 默认组合（tauri 加速器写法，`CommandOrControl` 在 Windows 上就是 Ctrl）
    pub default: &'static str,
    /// 默认组合被占用时退让到哪一组；`None` 表示没有备选
    pub fallback: Option<&'static str>,
}

/// 动作表
///
/// **只列真的能跑的动作**。`docs/02-UI-UX.md` §8 里标「规划」的项等实现完再加进来 ——
/// 设置页出现一个绑了也没反应的键，比没有这一行更糟。
pub const ACTIONS: &[HotkeyAction] = &[
    HotkeyAction {
        id: "toggle-passthrough",
        label: "切换点击穿透",
        description: "穿透开启后宠物收不到鼠标事件，用这个把点击要回来",
        default: "CommandOrControl+Alt+C",
        fallback: Some("CommandOrControl+Alt+Shift+C"),
    },
    HotkeyAction {
        id: "toggle-pet",
        label: "显示 / 隐藏宠物",
        description: "把宠物收起来或叫回来，等同于托盘里的第一项",
        // 原本用 P，但 P 是「暂停/播放」类媒体键的常见搭配，实测在开发机上已被占用
        // （`HotKey already registered`）。改用 H（hide），冲突面小得多。
        default: "CommandOrControl+Alt+H",
        fallback: None,
    },
    HotkeyAction {
        id: "open-settings",
        label: "打开设置",
        description: "任何时候都能进设置页，宠物被藏起来时也有效",
        default: "CommandOrControl+Alt+S",
        fallback: None,
    },
    HotkeyAction {
        id: "toggle-library",
        label: "打开小工具库",
        description: "挑一个桌面小工具放到桌面上",
        default: "CommandOrControl+Alt+L",
        fallback: None,
    },
    HotkeyAction {
        id: "toggle-dock",
        label: "切换快捷通道",
        description: "显示或收起图标坞（没有坞时会新建一个）",
        default: "CommandOrControl+Alt+D",
        fallback: None,
    },
    HotkeyAction {
        id: "quit",
        label: "退出应用",
        description: "直接退出，等同于托盘里的「退出」",
        default: "CommandOrControl+Alt+Q",
        fallback: None,
    },
];

/// 设置页展示的一行
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyState {
    pub id: String,
    pub label: String,
    pub description: String,
    /// 配置里的组合（用户改过就是改后的值）
    pub keys: String,
    pub default_keys: String,
    /// 实际注册成功的组合；停用或注册失败时为 null
    pub active: Option<String>,
    pub registered: bool,
    /// 停用 = 不注册，键位还给系统（不是屏蔽回调）
    pub enabled: bool,
    /// `keys` 与默认值不同
    pub custom: bool,
}

/// [`shortcuts_set`] / [`shortcuts_reset`] 的返回
///
/// 即便失败也把 `states` 带回去：前端一次刷新就能把红字与真实状态对齐，
/// 不用失败后再补一次 `shortcuts_list`。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutsResult {
    pub states: Vec<HotkeyState>,
    /// 本次操作的失败说明（已在后端回滚时也写在这里）
    pub error: Option<String>,
}

/// 实际注册成功的组合：`(动作 id, 组合)`
static ACTIVE: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/* -------------------------------------------------------------------------- */
/* 配置读写                                                                    */
/* -------------------------------------------------------------------------- */

fn bindings() -> Value {
    config::get_config()
        .ok()
        .and_then(|cfg| cfg.shortcuts)
        .unwrap_or(Value::Null)
}

/// 某个动作的最终绑定：配置值优先，缺省回落默认值
fn resolve(action: &HotkeyAction, raw: &Value) -> (String, bool) {
    let entry = raw.get(action.id);
    let keys = entry
        .and_then(|e| e.get("keys"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(action.default)
        .to_string();
    let enabled = entry
        .and_then(|e| e.get("enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    (keys, enabled)
}

fn upsert(raw: &mut Value, id: &str, keys: Option<&str>, enabled: Option<bool>) {
    if !raw.is_object() {
        *raw = json!({});
    }
    let Some(map) = raw.as_object_mut() else {
        return;
    };
    let entry = map.entry(id.to_string()).or_insert_with(|| json!({}));
    if !entry.is_object() {
        *entry = json!({});
    }
    if let Some(obj) = entry.as_object_mut() {
        if let Some(k) = keys {
            obj.insert("keys".to_string(), json!(k));
        }
        if let Some(e) = enabled {
            obj.insert("enabled".to_string(), json!(e));
        }
    }
}

/* -------------------------------------------------------------------------- */
/* 注册                                                                        */
/* -------------------------------------------------------------------------- */

/// 全量重注册，返回每个动作的最终状态
///
/// 启动时调一次，改键后再调一次。返回值就是设置页要显示的那份数据。
pub fn register_all<R: Runtime>(app: &AppHandle<R>) -> Vec<HotkeyState> {
    let hub = app.global_shortcut();
    // 先全部注销：改键后旧组合必须还给系统，否则按旧键还会触发同一个动作
    let _ = hub.unregister_all();
    if let Ok(mut slot) = ACTIVE.lock() {
        slot.clear();
    }

    let raw = bindings();

    for action in ACTIONS {
        let (keys, enabled) = resolve(action, &raw);
        if !enabled {
            continue;
        }
        if let Some(used) = try_register(app, action, &keys) {
            if let Ok(mut slot) = ACTIVE.lock() {
                slot.push((action.id.to_string(), used));
            }
        }
    }

    states(app)
}

fn try_register<R: Runtime>(
    app: &AppHandle<R>,
    action: &'static HotkeyAction,
    keys: &str,
) -> Option<String> {
    let hub = app.global_shortcut();

    let mut candidates = vec![keys.to_string()];
    if let Some(fallback) = action.fallback {
        if fallback != keys {
            candidates.push(fallback.to_string());
        }
    }

    for candidate in candidates {
        if Shortcut::from_str(&candidate).is_err() {
            log::warn!("快捷键组合无法解析：{candidate}（{}）", action.label);
            continue;
        }
        let id = action.id;
        let handler = move |app: &AppHandle<R>, _sc: &Shortcut, event: ShortcutEvent| {
            // 按下与抬起都会回调，只认按下，否则一次按键会触发两遍
            if event.state() != ShortcutState::Pressed {
                return;
            }
            run_action(app, id);
        };
        match hub.on_shortcut(candidate.as_str(), handler) {
            Ok(()) => return Some(candidate),
            Err(err) => {
                log::warn!("快捷键 {candidate}（{}）注册失败：{err}", action.label);
            }
        }
    }
    None
}

/// 组装状态：以 `ACTIVE` 为准，配置只用来算「用户想要的组合」
fn states<R: Runtime>(_app: &AppHandle<R>) -> Vec<HotkeyState> {
    let raw = bindings();
    let active = ACTIVE.lock().map(|v| v.clone()).unwrap_or_default();

    ACTIONS
        .iter()
        .map(|action| {
            let (keys, enabled) = resolve(action, &raw);
            let used = active
                .iter()
                .find(|(id, _)| id == action.id)
                .map(|(_, k)| k.clone());
            HotkeyState {
                id: action.id.to_string(),
                label: action.label.to_string(),
                description: action.description.to_string(),
                custom: keys != action.default,
                default_keys: action.default.to_string(),
                registered: used.is_some(),
                keys,
                active: used,
                enabled,
            }
        })
        .collect()
}

/// 当前「切换点击穿透」实际生效的组合（右键菜单与宠物页要显示它）
pub fn active() -> Option<String> {
    ACTIVE.lock().ok().and_then(|slot| {
        slot.iter()
            .find(|(id, _)| id == "toggle-passthrough")
            .map(|(_, keys)| keys.clone())
    })
}

/* -------------------------------------------------------------------------- */
/* 动作执行                                                                    */
/* -------------------------------------------------------------------------- */

fn run_action<R: Runtime>(app: &AppHandle<R>, id: &str) {
    match id {
        "toggle-passthrough" => toggle_click_through(app),
        "toggle-pet" => toggle_pet(app),
        "open-settings" => open_role(app, WindowRole::Settings),
        "toggle-library" => open_role(app, WindowRole::Library),
        "toggle-dock" => {
            // 坞是 widget 实例，建窗是 async；热键回调是同步上下文，丢给 runtime
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = crate::commands::widgets::toggle_dock_impl(&handle).await {
                    log::warn!("热键切换快捷通道失败：{err}");
                }
            });
        }
        "quit" => app.exit(0),
        other => log::warn!("未知的快捷键动作：{other}"),
    }
}

fn open_role<R: Runtime>(app: &AppHandle<R>, role: WindowRole) {
    if let Err(err) = crate::windows::show_window(app, role) {
        log::warn!("热键打开「{}」失败：{err}", role.label());
    }
}

fn toggle_pet<R: Runtime>(app: &AppHandle<R>) {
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

fn toggle_click_through<R: Runtime>(app: &AppHandle<R>) {
    let cfg = config::get_config().unwrap_or_default();
    let next = !cfg.click_through.unwrap_or(false);

    match crate::commands::window::apply_click_through(app, next) {
        Ok(_) => {
            // 给一句反馈：热键操作发生在宠物身上，没有提示用户不知道到底生效了没
            let text = if next {
                "现在是穿透状态，再按一次就能点回来"
            } else {
                "点击已恢复，右键可以再打开穿透"
            };
            let _ = crate::commands::bubble::say_bubble(app.clone(), text.to_string(), Some(2200));
        }
        Err(err) => log::warn!("热键切换点击穿透失败: {err}"),
    }
}

/* -------------------------------------------------------------------------- */
/* 命令                                                                        */
/* -------------------------------------------------------------------------- */

#[tauri::command]
pub fn shortcuts_list<R: Runtime>(app: AppHandle<R>) -> Vec<HotkeyState> {
    states(&app)
}

/// 改一个动作的绑定
///
/// 顺序：校验语法 → 写配置 → 全量重注册 → 若目标动作仍然没注册上则**回滚**。
/// 回滚是为了满足「被占用时保留上一个可用组合」：用户按下一个被别的软件吃掉的键，
/// 不该把原本能用的组合也一起丢掉。
#[tauri::command]
pub fn shortcuts_set<R: Runtime>(
    app: AppHandle<R>,
    id: String,
    keys: Option<String>,
    enabled: Option<bool>,
) -> ShortcutsResult {
    let Some(action) = ACTIONS.iter().find(|a| a.id == id) else {
        return ShortcutsResult {
            states: states(&app),
            error: Some(format!("没有「{id}」这个快捷键动作")),
        };
    };

    let next_keys = keys.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(candidate) = next_keys {
        if Shortcut::from_str(candidate).is_err() {
            return ShortcutsResult {
                states: states(&app),
                error: Some(format!(
                    "「{candidate}」不是可用的组合（需要至少一个修饰键 + 一个主键）"
                )),
            };
        }
    }

    let previous = bindings();
    let mut next = previous.clone();
    upsert(&mut next, action.id, next_keys, enabled);

    if let Err(err) = config::patch_and_emit(&app, json!({ "shortcuts": next })) {
        return ShortcutsResult {
            states: states(&app),
            error: Some(err),
        };
    }

    let after = register_all(&app);
    let target = after.iter().find(|s| s.id == action.id);
    let failed = target.map(|s| s.enabled && !s.registered).unwrap_or(false);

    if failed {
        // 回滚：把上一次的绑定写回去，再重注册一次
        let _ = config::patch_and_emit(&app, json!({ "shortcuts": previous }));
        register_all(&app);
        return ShortcutsResult {
            states: states(&app),
            error: Some(
                "这个组合没能注册上（多半被其它程序占用），已恢复上一个可用组合".to_string(),
            ),
        };
    }

    ShortcutsResult {
        states: after,
        error: None,
    }
}

/// 全部恢复默认（清掉 `shortcuts` 这一项，重注册）
#[tauri::command]
pub fn shortcuts_reset<R: Runtime>(app: AppHandle<R>) -> ShortcutsResult {
    if let Err(err) = config::patch_and_emit(&app, json!({ "shortcuts": Value::Null })) {
        return ShortcutsResult {
            states: states(&app),
            error: Some(err),
        };
    }
    ShortcutsResult {
        states: register_all(&app),
        error: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_falls_back_to_default() {
        let action = &ACTIONS[0];
        let (keys, enabled) = resolve(action, &Value::Null);
        assert_eq!(keys, action.default);
        assert!(enabled, "未配置过的动作默认启用");
    }

    #[test]
    fn resolve_reads_override_and_disable() {
        let action = &ACTIONS[0];
        let raw = json!({ action.id: { "keys": "CommandOrControl+Alt+J", "enabled": false } });
        let (keys, enabled) = resolve(action, &raw);
        assert_eq!(keys, "CommandOrControl+Alt+J");
        assert!(!enabled);
    }

    #[test]
    fn upsert_keeps_other_actions() {
        let mut raw = json!({ "quit": { "keys": "CommandOrControl+Alt+K" } });
        upsert(
            &mut raw,
            "open-settings",
            Some("CommandOrControl+Alt+M"),
            None,
        );
        assert_eq!(
            raw.pointer("/quit/keys").and_then(Value::as_str),
            Some("CommandOrControl+Alt+K"),
            "改一个动作不该动另一个"
        );
        assert_eq!(
            raw.pointer("/open-settings/keys").and_then(Value::as_str),
            Some("CommandOrControl+Alt+M")
        );
    }

    #[test]
    fn upsert_recovers_from_non_object() {
        let mut raw = json!("垃圾值");
        upsert(
            &mut raw,
            "quit",
            Some("CommandOrControl+Alt+K"),
            Some(false),
        );
        assert_eq!(
            raw.pointer("/quit/enabled").and_then(Value::as_bool),
            Some(false)
        );
    }

    #[test]
    fn every_action_has_unique_id_and_parsable_defaults() {
        let mut seen = std::collections::HashSet::new();
        for action in ACTIONS {
            assert!(seen.insert(action.id), "动作 id 重复：{}", action.id);
            assert!(
                Shortcut::from_str(action.default).is_ok(),
                "默认组合无法解析：{} → {}",
                action.id,
                action.default
            );
            if let Some(fallback) = action.fallback {
                assert!(
                    Shortcut::from_str(fallback).is_ok(),
                    "退让组合无法解析：{} → {}",
                    action.id,
                    fallback
                );
            }
        }
    }
}
