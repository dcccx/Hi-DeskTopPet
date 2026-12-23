//! 通用扩展包（`.petpack`）的安装、索引管理、导出与旧格式兼容扫描命令
//!
//! 纯逻辑在 `crate::extensions`；这里只做参数转发、事件广播与日志。
//! 事件 `extension:changed` 供设置页 / 后续库窗口刷新列表。

use std::path::Path;

use tauri::{AppHandle, Emitter};

use crate::extensions::{self, ExtensionPreview, ExtensionSummary, LegacySkin};

fn broadcast_changed(app: &AppHandle) {
    // 声明式扩展可能贡献了通道包：先把 `contributes.dock` 同步进通道池
    if let Err(err) = crate::dock::sync_all_extension_dock() {
        log::warn!("同步扩展通道失败：{err}");
    }
    // 皮肤贡献按扩展启用状态动态读取，但扩展目录要加入 asset 白名单才能显示缩略图
    crate::library::allow_all_asset_dirs(app);
    let _ = app.emit("extension:changed", ());
    // 声明式扩展可能贡献了小工具：小工具库与已开的小工具窗口也要刷新能力表
    let _ = app.emit("widget:changed", ());
    let _ = app.emit("skins:changed", ());
    let _ = app.emit("dock:changed", ());
}

/// 已安装的扩展列表（含权限清单与图标 data URL）
#[tauri::command]
pub fn extension_list(app: AppHandle) -> Result<Vec<ExtensionSummary>, String> {
    extensions::list_extensions(&app)
}

/// 安装前预览：解析、扫描并返回人类可读的权限清单（不落盘）
#[tauri::command]
pub fn extension_inspect(path: String) -> Result<ExtensionPreview, String> {
    extensions::inspect_extension(Path::new(&path))
}

/// 确认后安装（重新走一遍完整校验，不信任预览阶段的结果）
#[tauri::command]
pub fn extension_install(app: AppHandle, path: String) -> Result<ExtensionSummary, String> {
    let summary = extensions::install_extension(&app, Path::new(&path))?;
    broadcast_changed(&app);
    Ok(summary)
}

/// 启用 / 禁用扩展（只改索引；E0 阶段不加载运行）
#[tauri::command]
pub fn extension_set_enabled(
    app: AppHandle,
    id: String,
    enabled: bool,
) -> Result<ExtensionSummary, String> {
    let summary = extensions::set_extension_enabled(&app, &id, enabled)?;
    broadcast_changed(&app);
    Ok(summary)
}

/// 卸载扩展（删索引与 `extensions/<id>` 目录）
#[tauri::command]
pub fn extension_uninstall(app: AppHandle, id: String) -> Result<(), String> {
    extensions::uninstall_extension(&app, &id)?;
    broadcast_changed(&app);
    Ok(())
}

/// 把已安装的扩展重新打包为 `.petpack` 写到目标路径（返回字节数）
#[tauri::command]
pub fn extension_export(app: AppHandle, id: String, path: String) -> Result<u64, String> {
    extensions::export_extension(&app, &id, Path::new(&path))
}

/// 旧版 `skins/<id>/skin.json` 兼容扫描（只读展示，不迁移）
#[tauri::command]
pub fn extension_legacy_scan(app: AppHandle) -> Vec<LegacySkin> {
    extensions::scan_legacy_skins(&app)
}

/// 开发模式：添加本地扩展目录（不复制文件，监听目录变化热重载）
#[tauri::command]
pub fn extension_dev_add(app: AppHandle, dir: String) -> Result<ExtensionSummary, String> {
    let summary = extensions::dev_add(&app, Path::new(&dir))?;
    broadcast_changed(&app);
    Ok(summary)
}

/// 开发模式：手动重载开发目录扩展
#[tauri::command]
pub fn extension_dev_reload(app: AppHandle, id: String) -> Result<ExtensionSummary, String> {
    let summary = extensions::dev_reload(&app, &id)?;
    broadcast_changed(&app);
    Ok(summary)
}

/// 开发模式：移除开发目录记录（不删磁盘文件）
#[tauri::command]
pub fn extension_dev_remove(app: AppHandle, id: String) -> Result<(), String> {
    extensions::dev_remove(&app, &id)?;
    broadcast_changed(&app);
    Ok(())
}

/// 开发模式：最近的扩展调试日志（最新在前，最多 100 条）
#[tauri::command]
pub fn extension_dev_logs(id: Option<String>) -> Vec<crate::permissions::ExtensionLogEntry> {
    crate::permissions::recent_logs(id.as_deref(), 100)
}

/// 把当前（或指定）皮肤导出为 `.petpack`（返回字节数）
#[tauri::command]
pub fn extension_export_skin(
    app: AppHandle,
    skin_id: Option<String>,
    path: String,
) -> Result<u64, String> {
    extensions::export_skin_pack(&app, skin_id.as_deref(), Path::new(&path))
}

/// 把用户通道池（可按分组）导出为 dockPack `.petpack`（返回字节数）
#[tauri::command]
pub fn extension_export_dock(path: String, group: Option<String>) -> Result<u64, String> {
    extensions::export_dock_pack(Path::new(&path), group.as_deref())
}

/// 从 GitHub Release / Issue 附件直链下载 `.petpack` 到临时目录，返回本地路径（随后仍需 inspect → 确认 → install）
#[tauri::command]
pub fn extension_download_pack(app: AppHandle, url: String) -> Result<String, String> {
    extensions::download_github_pack(&app, &url)
}

/// 删除下载到临时目录的 `.petpack`（预览取消 / 安装完成后调用）
#[tauri::command]
pub fn extension_discard_download(app: AppHandle, path: String) -> Result<(), String> {
    extensions::discard_download(&app, &path)
}
