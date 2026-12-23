//! 皮肤命令
//!
//! 分两类：
//!   - `scan_skin_dir`  —— 只看目录，不落库（导入前预览用）
//!   - `skins_*`        —— 皮肤库读写（导入后的持久记录）
//!
//! 素材 URL 由前端用 `convertFileSrc` 生成，后端不参与。

use std::path::PathBuf;

use serde_json::json;
use tauri::{AppHandle, Emitter, Runtime};

use crate::commands::config;
use crate::library::{self, SkinRecord};
use crate::skins::{self, ScanResult};

/// 扫描皮肤目录，推断类型、入口与 Spine 版本
#[tauri::command]
pub fn scan_skin_dir(dir: String) -> Result<ScanResult, String> {
    skins::scan_skin(&PathBuf::from(dir))
}

/// 列出已导入的皮肤
#[tauri::command]
pub fn skins_list<R: Runtime>(app: AppHandle<R>) -> Result<Vec<SkinRecord>, String> {
    // 便携模式：刷新设置页时顺手扫一遍 `pet_skin`，新丢进去的目录不用重启就能出现
    if crate::paths::is_portable() {
        if let Err(err) = library::sync_fixed_skins(&app) {
            log::warn!("刷新固定皮肤目录失败：{err}");
        }
    }
    library::list()
}

/// 导入皮肤：把所选目录里的必需素材复制到应用皮肤目录（pet_skin）并登记
///
/// 重复导入同一个皮肤更新原记录。`downgrade` 由确认弹窗询问用户后传入：
/// Spine 版本高于 3.8 时，同意才降级到 3.8.99，不同意（或未传）则原样导入。
#[tauri::command]
pub fn skins_import<R: Runtime>(
    app: AppHandle<R>,
    dir: String,
    downgrade: Option<bool>,
) -> Result<SkinRecord, String> {
    let record = library::import(&app, &PathBuf::from(dir), downgrade.unwrap_or(false))?;
    // asset 协议只放行用户显式导入过的目录
    library::allow_asset_dir(&app, std::path::Path::new(&record.dir));
    let _ = app.emit("skins:changed", ());
    Ok(record)
}

/// 保存皮肤缩略图（PNG 字节）
///
/// 由**宠物窗口**在皮肤真正加载成功后截取画布上传 —— 只有渲染器知道角色实际长什么样，
/// 在后端重新解析素材再画一遍等于把整套渲染逻辑抄第二遍。
///
/// 落盘位置：`<appData>/thumbnails/<id>.png`。放应用数据目录而不是素材目录，
/// 因为素材目录可能是只读的移动硬盘，也不该往用户目录里丢文件。
#[tauri::command]
pub fn skins_set_thumbnail<R: Runtime>(
    app: AppHandle<R>,
    id: String,
    png: Vec<u8>,
) -> Result<SkinRecord, String> {
    if png.is_empty() {
        return Err("缩略图为空".into());
    }
    // 上限 2 MiB：正常 100×140 的 PNG 只有十几 KB，超了基本是传错了数据
    if png.len() > 2 * 1024 * 1024 {
        return Err("缩略图过大（上限 2 MiB）".into());
    }
    if library::get(&id)?.is_none() {
        return Err(format!("皮肤不存在: {id}"));
    }

    let dir = crate::paths::app_data_dir(&app)?.join("thumbnails");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建缩略图目录失败: {e}"))?;

    let path = dir.join(format!("{id}.png"));
    std::fs::write(&path, &png).map_err(|e| format!("写入缩略图失败: {e}"))?;

    library::set_thumb_path(&id, Some(&path))?;
    // 缩略图目录也要进 asset 白名单，前端才能用 convertFileSrc 显示
    library::allow_asset_dir(&app, &dir);

    let _ = app.emit("skins:thumbnail", id.clone());
    library::get(&id)?.ok_or_else(|| format!("皮肤不存在: {id}"))
}

/// 从库中移除（导入到 pet_skin 的副本会一并删除；外部路径素材不动）
#[tauri::command]
pub fn skins_remove<R: Runtime>(app: AppHandle<R>, id: String) -> Result<(), String> {
    library::remove(&app, &id)?;
    // 缩略图是应用自己的副本，跟随记录一起清掉
    if let Ok(dir) = crate::paths::app_data_dir(&app) {
        let _ = std::fs::remove_file(dir.join("thumbnails").join(format!("{id}.png")));
    }
    let _ = app.emit("skins:changed", ());
    Ok(())
}

/// 切换当前皮肤
///
/// 写进配置的 `currentSkin`，同时广播 `config:changed` 与 `skin:changed` 让宠物窗 /
/// 聊天窗 / 设置页热切换，不需要重启。切换皮肤 = 切换当前宠物：顺手把全局 `ai.persona`
/// 同步成该宠物的人格来源 id（人格库条目），设置页下拉与宠物台词 / 表演一起跟上。
#[tauri::command]
pub fn skins_activate<R: Runtime>(app: AppHandle<R>, id: String) -> Result<(), String> {
    let Some(record) = library::get(&id)? else {
        return Err(format!("皮肤不存在: {id}"));
    };
    // 键名必须是 camelCase：`AppConfig` 走 `rename_all = "camelCase"`，
    // 写成 `current_skin` 会被当成未知字段静默丢掉（界面显示已切换，实际没落库）
    let mut ai = config::load_config()
        .ok()
        .and_then(|cfg| cfg.ai)
        .unwrap_or_default();
    if let Some(persona_id) = crate::pet::persona_source_for_skin(&app, &record.id) {
        ai.persona = persona_id;
    }
    // 必须用 patch_and_emit：原来只调 patch() 不广播，聊天窗与设置页收不到 currentSkin 变化，
    // 切换皮肤后还停在旧宠物的人格与会话上。
    config::patch_and_emit(&app, json!({ "currentSkin": record.id, "ai": ai }))?;
    let _ = app.emit("skin:changed", record.id);
    Ok(())
}
