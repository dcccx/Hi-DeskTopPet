//! 运行时管理命令
//!
//! 前端「设置 → 渲染器」通过这几个命令完成：列出已装包、导入用户自备的运行时、卸载。

use tauri::AppHandle;

use crate::runtimes::{self, ImportResult, RuntimeKind, RuntimePack};

/// 列出已安装的运行时包
#[tauri::command]
pub fn runtimes_list(app: AppHandle, kind: String) -> Result<Vec<RuntimePack>, String> {
    let k = parse_kind(&kind)?;
    Ok(runtimes::list_packs(&app, k))
}

/// 导入用户指定的 Spine 运行时目录
///
/// 目录可以是官方发布包解压目录、npm 包的 `dist/iife` 目录，
/// 或任何含 `spine-core.js` / `spine-canvas.js` 的文件夹。
#[tauri::command]
pub fn runtimes_import_spine(app: AppHandle, dir: String) -> Result<ImportResult, String> {
    runtimes::import_spine(&app, std::path::Path::new(&dir))
}

/// 删除一个运行时包
#[tauri::command]
pub fn runtimes_remove(app: AppHandle, kind: String, version: String) -> Result<(), String> {
    let k = parse_kind(&kind)?;
    runtimes::remove_pack(&app, k, &version)
}

/// 按素材要求的主版本挑选可用包
#[tauri::command]
pub fn runtimes_resolve(
    app: AppHandle,
    kind: String,
    major: u32,
) -> Result<Option<RuntimePack>, String> {
    let k = parse_kind(&kind)?;
    Ok(runtimes::find_by_major(&app, k, major))
}

fn parse_kind(raw: &str) -> Result<RuntimeKind, String> {
    match raw {
        "spine" => Ok(RuntimeKind::Spine),
        "live2d" => Ok(RuntimeKind::Live2d),
        other => Err(format!("未知的运行时类型: {other}")),
    }
}
