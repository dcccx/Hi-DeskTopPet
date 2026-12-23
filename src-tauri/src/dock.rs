//! 快捷通道：数据模型 + 启动
//!
//! 设计见 `docs/02-UI-UX.md` §4。一条记录就是坞上的一个图标。
//!
//! 几条刻意的取舍：
//!   - **分组是文本名，不是独立表**：分组只是「滚轮翻页」的键，没有自己的属性；
//!     单表少一次 join，删掉组里最后一个图标也不会留下空组
//!   - **`kind` 用白名单字符串**：坞是「把用户的东西点开」，多一种 kind 就多一条
//!     外部进程通路，宁可显式列出来也不接受任意值
//!   - **启动只接受绝对路径**：相对路径会相对于当前工作目录解析，双击启动与
//!     开机自启的工作目录不一样，会「有时能开有时不能」

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_opener::OpenerExt;

use crate::store;

/// 通道项
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockItem {
    pub id: String,
    /// 坞上显示的名字（缺省时前端用 target 的文件名）
    pub label: String,
    /// app / file / folder / url / action
    pub kind: String,
    /// exe 路径 / 文件路径 / 目录 / URL；`action` 时是内置动作 id（见 `DOCK_ACTIONS`）
    pub target: String,
    /// 仅 app：启动参数（按空白切分，够用；带空格参数的引用规则留待后续）
    pub args: Option<String>,
    /// 所属分组，默认「默认」
    pub group_name: String,
    /// 组内顺序，升序
    pub sort: i64,
    /// 图标：目前是素材路径或空（空则前端画首字母块）
    pub icon: Option<String>,
    /// 隐藏但仍可被快捷键 / 命令触发
    pub hidden: bool,
}

const KINDS: &[&str] = &["app", "file", "folder", "url", "action"];

/// 内置动作白名单：`(id, 显示名)`（M5 第三阶段；只列宿主自己会做的事，不开放任意命令）
pub const DOCK_ACTIONS: &[(&str, &str)] = &[
    ("open-settings", "打开设置"),
    ("open-library", "打开小工具库"),
    ("next-skin", "切换下一个皮肤"),
    ("toggle-passthrough", "切换点击穿透"),
    ("toggle-bubbles", "切换气泡台词"),
    ("hide-pet", "隐藏宠物"),
];

/// 内置动作描述（给设置 / 表单浮窗下拉用）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DockActionInfo {
    pub id: String,
    pub label: String,
}

pub fn action_list() -> Vec<DockActionInfo> {
    DOCK_ACTIONS
        .iter()
        .map(|(id, label)| DockActionInfo {
            id: (*id).to_string(),
            label: (*label).to_string(),
        })
        .collect()
}

fn action_label(id: &str) -> Option<&'static str> {
    DOCK_ACTIONS
        .iter()
        .find(|(action_id, _)| *action_id == id)
        .map(|(_, label)| *label)
}

fn validate(item: &DockItem) -> Result<(), String> {
    if !KINDS.contains(&item.kind.as_str()) {
        return Err(format!("不支持的通道类型：{}", item.kind));
    }
    if item.target.trim().is_empty() {
        return Err("通道目标不能为空".to_string());
    }
    match item.kind.as_str() {
        "url" => {
            let ok = item.target.starts_with("http://") || item.target.starts_with("https://");
            if !ok {
                return Err("网址必须以 http:// 或 https:// 开头".to_string());
            }
        }
        "action" => {
            if action_label(item.target.trim()).is_none() {
                return Err(format!("不支持的内置动作：{}", item.target));
            }
        }
        _ => {
            let path = std::path::Path::new(&item.target);
            if !path.is_absolute() {
                return Err(
                    "路径必须是绝对路径（相对路径在双击启动与开机自启下解析结果不同）".into(),
                );
            }
        }
    }
    Ok(())
}

/// 列出全部通道项（按分组、组内顺序）
pub fn list() -> Result<Vec<DockItem>, String> {
    let conn = store::lock()?;
    let mut stmt = conn
        .prepare(
            "SELECT id, label, kind, target, args, group_name, sort, icon, hidden
             FROM dock_items
             -- 「默认」组永远排第一：中文分组名按码位排会插到它前面，
             -- 用户第一眼看到的不该是「工作」而不是自己平时用的那组
             ORDER BY (group_name = '默认') DESC, group_name, sort, created_at",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            Ok(DockItem {
                id: row.get(0)?,
                label: row.get(1)?,
                kind: row.get(2)?,
                target: row.get(3)?,
                args: row.get(4)?,
                group_name: row.get(5)?,
                sort: row.get(6)?,
                icon: row.get(7)?,
                hidden: row.get::<_, i64>(8)? != 0,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

/// 新增。`sort` 交给后端算：排到所在分组末尾
pub fn add(item: DockItem) -> Result<DockItem, String> {
    validate(&item)?;
    let group = if item.group_name.trim().is_empty() {
        "默认".to_string()
    } else {
        item.group_name.clone()
    };

    let conn = store::lock()?;
    let next: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(sort), -1) + 1 FROM dock_items WHERE group_name = ?1",
            [&group],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;

    let mut saved = item.clone();
    saved.group_name = group;
    saved.sort = next;

    conn.execute(
        "INSERT INTO dock_items (id, label, kind, target, args, group_name, sort, icon, hidden, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        rusqlite::params![
            saved.id,
            saved.label,
            saved.kind,
            saved.target,
            saved.args,
            saved.group_name,
            saved.sort,
            saved.icon,
            if saved.hidden { 1 } else { 0 },
            now_ms(),
        ],
    )
    .map_err(|e| e.to_string())?;

    Ok(saved)
}

/// 更新（按 id 覆盖可编辑字段；顺序由 `reorder` 负责）
pub fn update(item: DockItem) -> Result<(), String> {
    validate(&item)?;
    let conn = store::lock()?;
    let changed = conn
        .execute(
            "UPDATE dock_items
             SET label = ?2, kind = ?3, target = ?4, args = ?5, group_name = ?6, icon = ?7, hidden = ?8
             WHERE id = ?1",
            rusqlite::params![
                item.id,
                item.label,
                item.kind,
                item.target,
                item.args,
                if item.group_name.trim().is_empty() {
                    "默认".to_string()
                } else {
                    item.group_name
                },
                item.icon,
                if item.hidden { 1 } else { 0 },
            ],
        )
        .map_err(|e| e.to_string())?;

    if changed == 0 {
        return Err("通道项不存在（可能已被删除）".to_string());
    }
    Ok(())
}

/// 删除
pub fn remove(id: &str) -> Result<(), String> {
    let conn = store::lock()?;
    conn.execute("DELETE FROM dock_items WHERE id = ?1", [id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// 按给定 id 顺序重排（只影响传进来的这些，按数组下标写 sort）
///
/// 整组一次性写：拖动一格会牵动同组其它项，逐条 update 会让顺序在中途出现重复。
pub fn reorder(ids: &[String]) -> Result<(), String> {
    let mut conn = store::lock()?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for (index, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE dock_items SET sort = ?2 WHERE id = ?1",
            rusqlite::params![id, index as i64],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// 从拖进来的路径批量新增（资源管理器拖入坞）
///
/// 类型判定必须做在后端：前端拿不到 `stat`，只凭扩展名分不清「没有后缀的文件夹」。
/// 返回实际新增的条数；重复目标（同一个 exe 拖两次）直接跳过，不报错。
pub fn add_paths(paths: &[String], group: &str) -> Result<usize, String> {
    let group = if group.trim().is_empty() {
        "默认".to_string()
    } else {
        group.to_string()
    };
    let existing: Vec<String> = list()?
        .into_iter()
        .map(|item| item.target.to_lowercase())
        .collect();

    let mut seen = existing;
    let mut added = 0usize;
    for raw in paths {
        let path = std::path::Path::new(raw);
        if !path.is_absolute() {
            continue;
        }
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        let key = raw.to_lowercase();
        if seen.contains(&key) {
            continue;
        }

        let kind = classify(path, meta.is_dir());
        let label = path
            .file_stem()
            .or_else(|| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| raw.clone());

        let item = DockItem {
            id: uuid_like(),
            label,
            kind: kind.to_string(),
            target: raw.clone(),
            args: None,
            group_name: group.clone(),
            sort: 0,
            icon: None,
            hidden: false,
        };
        add(item)?;
        seen.push(key);
        added += 1;
    }
    Ok(added)
}

fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{:x}-{:x}", now_ms(), n)
}

/// 按路径判类型：目录 → folder；可执行/快捷方式/脚本 → app；其余 → file
///
/// 只凭扩展名不区分「没有后缀的文件夹」，所以 `is_dir` 必须由调用方传进来
/// （`add_paths` 里已经 stat 过一次，不重复 stat）。
fn classify(path: &std::path::Path, is_dir: bool) -> &'static str {
    if is_dir {
        return "folder";
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    // 快捷方式与脚本交给 Shell 打开，归到「应用」，图标也取得到
    if matches!(ext.as_str(), "exe" | "lnk" | "bat" | "cmd" | "com" | "msc") {
        "app"
    } else {
        "file"
    }
}

/// 启动一个通道项
pub fn launch<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    let item = list()?
        .into_iter()
        .find(|it| it.id == id)
        .ok_or_else(|| "通道项不存在（可能已被删除）".to_string())?;

    match item.kind.as_str() {
        "url" => app
            .opener()
            .open_url(item.target.clone(), None::<&str>)
            .map_err(|e| format!("打开网址失败：{e}")),
        "app" => {
            let path = std::path::Path::new(&item.target);
            if !path.exists() {
                return Err(format!("找不到程序：{}", item.target));
            }
            // 带参数才自己 spawn：opener 走的是「用默认程序打开」，带不了参数
            match item.args.as_deref().map(str::trim) {
                Some(args) if !args.is_empty() => {
                    let mut cmd = Command::new(&item.target);
                    cmd.args(args.split_whitespace());
                    cmd.spawn()
                        .map_err(|e| format!("启动失败：{e}"))
                        .map(|_| ())
                }
                _ => app
                    .opener()
                    .open_path(item.target.clone(), None::<&str>)
                    .map_err(|e| format!("启动失败：{e}")),
            }
        }
        "file" | "folder" => {
            if !std::path::Path::new(&item.target).exists() {
                return Err(format!("路径不存在：{}", item.target));
            }
            app.opener()
                .open_path(item.target.clone(), None::<&str>)
                .map_err(|e| format!("打开失败：{e}"))
        }
        "action" => run_action(app, item.target.trim()),
        other => Err(format!("暂不支持的通道类型：{other}")),
    }
}

/// 执行内置动作（白名单见 `DOCK_ACTIONS`）
fn run_action<R: Runtime>(app: &AppHandle<R>, action: &str) -> Result<(), String> {
    use crate::windows::WindowRole;
    match action {
        "open-settings" => {
            crate::windows::show_window(app, WindowRole::Settings).map_err(|e| e.to_string())
        }
        "open-library" => {
            crate::windows::show_window(app, WindowRole::Library).map_err(|e| e.to_string())
        }
        "next-skin" => {
            let skins = crate::library::list()?;
            if skins.is_empty() {
                return Err("还没有导入皮肤".to_string());
            }
            let current = crate::commands::config::get_config()
                .unwrap_or_default()
                .current_skin;
            let index = skins
                .iter()
                .position(|skin| Some(skin.id.as_str()) == current.as_deref())
                .unwrap_or(skins.len().saturating_sub(1));
            let next = &skins[(index + 1) % skins.len()];
            crate::commands::skins::skins_activate(app.clone(), next.id.clone())
        }
        "toggle-passthrough" => {
            let cfg = crate::commands::config::get_config().unwrap_or_default();
            let next = !cfg.click_through.unwrap_or(false);
            crate::commands::config::patch_and_emit(
                app,
                serde_json::json!({ "clickThrough": next }),
            )?;
            if let Some(win) = app.get_webview_window("pet") {
                let _ = win.set_ignore_cursor_events(next);
            }
            Ok(())
        }
        "toggle-bubbles" => {
            let cfg = crate::commands::config::get_config().unwrap_or_default();
            let next = !cfg.show_bubbles.unwrap_or(true);
            crate::commands::config::patch_and_emit(
                app,
                serde_json::json!({ "showBubbles": next }),
            )?;
            if !next {
                let _ = crate::commands::bubble::hide_bubble(app.clone(), None);
            }
            Ok(())
        }
        "hide-pet" => {
            if let Some(win) = app.get_webview_window("pet") {
                win.hide().map_err(|e| e.to_string())?;
            }
            Ok(())
        }
        other => Err(format!("不支持的内置动作：{other}")),
    }
}

/// 取单个条目
pub fn get(id: &str) -> Result<DockItem, String> {
    list()?
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| "通道项不存在（可能已被删除）".to_string())
}

/// 删除后撤销：把条目按**原来的 sort** 插回原组
///
/// 只把 sort 写回去是不够的：同组其它项没动，插进来的项会和原本紧跟其后的那条
/// 撞在同一个 sort 上（并列时的先后由 SQLite 决定），看起来像「撤销后排到了别处」。
/// 所以先把同组 `sort >= 原值` 的整体后移一格，再插入 —— 位置才能精确还原。
///
/// 这条与 `add` 的区别只有两点：**保留原 id 与原 sort**。id 保留是为了「撤销后
/// 图标缓存、快捷键绑定都还认得出它」，sort 保留是为了位置。
pub fn restore(item: DockItem) -> Result<(), String> {
    validate(&item)?;
    let group = if item.group_name.trim().is_empty() {
        "默认".to_string()
    } else {
        item.group_name.clone()
    };

    let mut conn = store::lock()?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE dock_items SET sort = sort + 1 WHERE group_name = ?1 AND sort >= ?2",
        rusqlite::params![group, item.sort],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO dock_items (id, label, kind, target, args, group_name, sort, icon, hidden, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        rusqlite::params![
            item.id,
            item.label,
            item.kind,
            item.target,
            item.args,
            group,
            item.sort,
            item.icon,
            if item.hidden { 1 } else { 0 },
            now_ms(),
        ],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* 分组                                                                        */
/* -------------------------------------------------------------------------- */

/// 现有分组名（按 `list` 的顺序去重，「默认」永远第一）
///
/// 分组是文本字段而不是独立表（见文件头注释），所以「有哪些组」只能从条目里推。
/// 空池也返回 `["默认"]`：调用方（右键菜单、组条）拿到的永远是可用的一组名字，
/// 不用到处判空。
pub fn groups() -> Result<Vec<String>, String> {
    let mut seen: Vec<String> = Vec::new();
    for item in list()? {
        if !seen.contains(&item.group_name) {
            seen.push(item.group_name);
        }
    }
    if seen.is_empty() {
        seen.push("默认".to_string());
    }
    Ok(seen)
}

/// 把某一组整体重命名为 `to`；目标已存在时等同于「合并两组」
///
/// 合并后两批 sort 会重叠（各自都是 0..n），所以必须对目标组重新编号，
/// 否则坞里的顺序在两个组混在一起后是随机的。
pub fn rename_group(from: &str, to: &str) -> Result<(), String> {
    let to = to.trim();
    if to.is_empty() {
        return Err("分组名不能为空".to_string());
    }
    if from == to {
        return Ok(());
    }

    let mut conn = store::lock()?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE dock_items SET group_name = ?2 WHERE group_name = ?1",
        rusqlite::params![from, to],
    )
    .map_err(|e| e.to_string())?;
    renumber(&tx, to)?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}

/// 删除分组：组里的条目**不删**，整体并入「默认」
///
/// 「删组」和「删图标」是两件事。让删组顺带删掉十几个图标，是用户完全没预期的
/// 破坏性操作 —— 而组本身没有自己的属性，条目挪走就等于组没了。
pub fn remove_group(group: &str) -> Result<usize, String> {
    if group == "默认" {
        return Err("「默认」分组不能删除".to_string());
    }
    let mut conn = store::lock()?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    let moved = tx
        .execute(
            "UPDATE dock_items SET group_name = '默认' WHERE group_name = ?1",
            rusqlite::params![group],
        )
        .map_err(|e| e.to_string())?;
    renumber(&tx, "默认")?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(moved)
}

/// 把一个组内的 sort 重新压成 0..n（按现有 sort 顺序，并列时按创建时间）
fn renumber(tx: &rusqlite::Transaction<'_>, group: &str) -> Result<(), String> {
    let mut stmt = tx
        .prepare("SELECT id FROM dock_items WHERE group_name = ?1 ORDER BY sort, created_at")
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map([group], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for (index, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE dock_items SET sort = ?2 WHERE id = ?1",
            rusqlite::params![id, index as i64],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* 路径动作（右键菜单用）                                                       */
/* -------------------------------------------------------------------------- */

/// 在资源管理器里定位这个条目（文件选中它、目录直接打开）
///
/// 用 `raw_arg` 而不是 `arg`：`/select,"C:\a b\x.exe"` 必须作为一个原始参数递过去，
/// `arg` 会再套一层引号，explorer 反而认不出 `/select` 开关。
#[cfg(target_os = "windows")]
pub fn reveal(item: &DockItem) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    if item.kind == "url" {
        return Err("网址没有「所在位置」".to_string());
    }
    let path = std::path::Path::new(&item.target);
    if !path.exists() {
        return Err(format!("路径不存在：{}", item.target));
    }

    let mut cmd = Command::new("explorer.exe");
    if path.is_dir() {
        cmd.raw_arg(format!("\"{}\"", item.target));
    } else {
        cmd.raw_arg(format!("/select,\"{}\"", item.target));
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("打开所在位置失败：{e}"))
}

#[cfg(not(target_os = "windows"))]
pub fn reveal(item: &DockItem) -> Result<(), String> {
    let _ = item;
    Err("当前平台不支持在文件管理器中定位".to_string())
}

/// 以管理员身份运行（只对 `app` 有意义）
///
/// 走 `ShellExecuteW` 的 `runas` 动词 —— 它会弹 UAC，是该行为的标准通路；
/// 自己 `CreateProcess` 提权要绕一圈，还没有 UAC 提示（用户不知道发生了什么）。
#[cfg(target_os = "windows")]
pub fn run_as_admin(item: &DockItem) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    if item.kind != "app" {
        return Err("只有「应用」可以以管理员身份运行".to_string());
    }
    if !std::path::Path::new(&item.target).exists() {
        return Err(format!("找不到程序：{}", item.target));
    }

    let verb = HSTRING::from("runas");
    let file = HSTRING::from(item.target.as_str());
    let args = HSTRING::from(item.args.as_deref().unwrap_or("").trim());

    // SAFETY: 三个宽字符串都由本函数持有，调用期间生命周期有效；
    // ShellExecuteW 只用它们构造命令行，不会把指针留到调用之后。
    let ret = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute 的返回值 > 32 才算成功（小于等于 32 是历史遗留的错误码）
    let code = ret.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!(
            "提权启动失败（ShellExecute 返回 {code}；用户取消 UAC 时也会走到这里）"
        ))
    }
}

#[cfg(not(target_os = "windows"))]
pub fn run_as_admin(item: &DockItem) -> Result<(), String> {
    let _ = item;
    Err("当前平台不支持以管理员身份运行".to_string())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 把一条 `contributes.dock` 展开成通道池条目（纯函数，便于单测）
///
/// 导入宿主通道支持的 `app` / `url` / `file` / `folder` 与映射后的内置动作 `action`。
/// 图标若是相对扩展目录的路径则拼成绝对路径；其它字段原样带入。
fn extension_dock_items(
    extension_id: &str,
    dock: &crate::extensions::DockContribution,
    dir: &Path,
) -> Vec<DockItem> {
    let mut out = Vec::new();
    for (gi, group) in dock.groups.iter().enumerate() {
        let group_name = group.name.trim();
        let group_name = if group_name.is_empty() {
            "默认"
        } else {
            group_name
        };
        for (ii, item) in group.items.iter().enumerate() {
            if !matches!(
                item.kind.as_str(),
                "app" | "url" | "file" | "folder" | "action"
            ) {
                continue;
            }
            let raw_target = if item.kind == "action" {
                item.action.as_deref()
            } else {
                item.target.as_deref()
            };
            let Some(target_raw) = raw_target.map(str::trim).filter(|t| !t.is_empty()) else {
                continue;
            };
            // 扩展声明的 action 用 `pet.next-skin` / `app.open-settings` 等点号名，映射到宿主内置动作 id
            let mapped_action = match item.kind.as_str() {
                "action" => match target_raw {
                    "pet.next-skin" => Some("next-skin"),
                    "pet.toggle-passthrough" => Some("toggle-passthrough"),
                    "pet.toggle-bubbles" => Some("toggle-bubbles"),
                    "pet.hide" => Some("hide-pet"),
                    "app.open-settings" => Some("open-settings"),
                    "library.open" => Some("open-library"),
                    _ => None,
                },
                _ => None,
            };
            if item.kind == "action" && mapped_action.is_none() {
                continue;
            }
            let target = mapped_action.unwrap_or(target_raw);
            let label = item
                .label
                .as_deref()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| action_label(target).unwrap_or(target))
                .to_string();
            let icon = item
                .icon
                .as_deref()
                .map(str::trim)
                .filter(|i| !i.is_empty())
                .map(|icon| {
                    let path = Path::new(icon);
                    if path.is_absolute() {
                        icon.to_string()
                    } else {
                        dir.join(path).to_string_lossy().into_owned()
                    }
                });
            out.push(DockItem {
                id: format!("ext:{extension_id}:{gi}:{ii}"),
                label,
                kind: if item.kind == "action" {
                    "action".to_string()
                } else {
                    item.kind.clone()
                },
                target: target.to_string(),
                args: None,
                group_name: group_name.to_string(),
                sort: ii as i64,
                icon,
                hidden: false,
            });
        }
    }
    out
}

/// 同步所有已启用扩展的 `contributes.dock` 到通道池
///
/// 扩展拥有的条目 id 以 `ext:<扩展id>:` 开头：每次全量重建这部分，用户自己的条目不动。
/// 安装 / 升级 / 启停 / 卸载扩展与启动时各调用一次。
pub fn sync_all_extension_dock() -> Result<(), String> {
    let mut items = Vec::new();
    for (manifest, dir, _) in crate::extensions::enabled_general() {
        if let Some(dock) = &manifest.contributes.dock {
            items.extend(extension_dock_items(&manifest.id, dock, &dir));
        }
    }
    let conn = store::lock()?;
    conn.execute("DELETE FROM dock_items WHERE id LIKE 'ext:%'", [])
        .map_err(|e| format!("清理扩展通道失败: {e}"))?;
    let now = now_ms();
    for item in items {
        conn.execute(
            "INSERT OR REPLACE INTO dock_items (id, label, kind, target, args, group_name, sort, icon, hidden, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                item.id,
                item.label,
                item.kind,
                item.target,
                item.args,
                item.group_name,
                item.sort,
                item.icon,
                if item.hidden { 1 } else { 0 },
                now,
            ],
        )
        .map_err(|e| format!("写入扩展通道失败: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::classify;
    use std::path::Path;

    #[test]
    fn classify_by_extension_and_dir() {
        assert_eq!(classify(Path::new(r"C:/Windows/notepad.exe"), false), "app");
        assert_eq!(classify(Path::new(r"C:/Users/me/a.lnk"), false), "app");
        assert_eq!(classify(Path::new(r"C:/Users/me/b.BAT"), false), "app");
        assert_eq!(classify(Path::new(r"C:/Users/me/a.txt"), false), "file");
        // 没有后缀、但 stat 说是目录 → 目录，而不是「文件」
        assert_eq!(classify(Path::new(r"C:/Users/me/Desktop"), true), "folder");
    }

    #[test]
    fn extension_dock_items_maps_groups_and_skips_actions() {
        let dock: crate::extensions::DockContribution = serde_json::from_str(
            r#"{
                "groups": [
                    {
                        "name": "常用",
                        "items": [
                            { "type": "url", "target": "https://github.com", "label": "GitHub" },
                            { "type": "action", "action": "pet.next-skin", "label": "换肤" },
                            { "type": "app", "target": "C:/Apps/demo.exe", "icon": "assets/demo.png" }
                        ]
                    },
                    {
                        "name": "  ",
                        "items": [
                            { "type": "file", "target": "C:/Docs/a.txt", "icon": "C:/Icons/a.ico" }
                        ]
                    }
                ]
            }"#,
        )
        .expect("dock 贡献应可解析");
        let dir = Path::new("C:/Ext/demo");
        let items = super::extension_dock_items("com.example.dock", &dock, dir);
        assert_eq!(items.len(), 4, "action 项映射为内置动作：{items:?}");
        assert_eq!(items[0].id, "ext:com.example.dock:0:0");
        assert_eq!(items[0].kind, "url");
        assert_eq!(items[0].group_name, "常用");
        assert_eq!(items[0].label, "GitHub");
        assert!(items[0].icon.is_none());
        // action 映射到宿主内置动作 id，保留扩展给的 label，组内序号仍是原始 ii=1
        assert_eq!(items[1].id, "ext:com.example.dock:0:1");
        assert_eq!(items[1].kind, "action");
        assert_eq!(items[1].target, "next-skin");
        assert_eq!(items[1].label, "换肤");
        assert_eq!(items[2].id, "ext:com.example.dock:0:2");
        assert_eq!(items[2].label, "C:/Apps/demo.exe", "缺省 label 用 target");
        assert_eq!(
            items[2].icon.as_deref().map(|s| s.replace('\\', "/")),
            Some("C:/Ext/demo/assets/demo.png".to_string())
        );
        assert_eq!(items[3].id, "ext:com.example.dock:1:0");
        assert_eq!(items[3].group_name, "默认", "空分组名回落默认");
        assert_eq!(
            items[3].icon.as_deref(),
            Some("C:/Icons/a.ico"),
            "绝对图标原样保留"
        );
    }

    #[test]
    fn builtin_action_items_are_whitelisted() {
        let base = |kind: &str, target: &str| super::DockItem {
            id: "a1".into(),
            label: "动作".into(),
            kind: kind.into(),
            target: target.into(),
            args: None,
            group_name: "默认".into(),
            sort: 0,
            icon: None,
            hidden: false,
        };
        assert!(super::validate(&base("action", "next-skin")).is_ok());
        assert!(super::validate(&base("action", "open-settings")).is_ok());
        assert!(
            super::validate(&base("action", "run-anything")).is_err(),
            "不在白名单的内置动作必须拒绝"
        );
        assert_eq!(super::action_list().len(), 6);
    }
}
