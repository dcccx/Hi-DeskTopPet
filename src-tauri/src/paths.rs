//! 应用目录与便携布局
//!
//! 便携模式（免安装、整个目录可拷走）：`Hi-DesktopPet.exe` 同级存在
//! `data/appdata/` 目录，或存在 `portable.flag` 文件时启用。布局固定在应用目录内：
//!
//! ```text
//! <应用目录>/
//! ├─ Hi-DesktopPet.exe
//! ├─ data/
//! │  ├─ appdata/        # 原 %APPDATA%\com.desktoppet.app（配置 / 皮肤库 / 扩展 / 密钥 / 缩略图 / 日志）
//! │  └─ petworkspace/   # 宠物工作区（人格 / 技能 / 工作文件 / 每宠物 data.db）
//! └─ pet_skin/          # 固定皮肤目录，子目录自动登记进皮肤库
//! ```
//!
//! 非便携模式保持原有系统路径（`%APPDATA%\com.desktoppet.app`、
//! `文档\DesktopPetWorkspace`），发布包解压即用且不会把数据写进安装/解压目录。
//! 这层判断只依赖 exe 位置，不读数据库，日志初始化 / 单实例标记等最早阶段即可用。

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, Runtime};

/// 便携根下的数据目录名
pub const DATA_DIR: &str = "data";
/// 应用数据目录名（原 appdata）
pub const APPDATA_DIR: &str = "appdata";
/// 便携宠物工作区目录名
pub const PET_WORKSPACE_DIR: &str = "petworkspace";
/// 固定皮肤目录名（位于应用目录根，不在 data 下，方便单独拷贝）
pub const SKINS_DIR: &str = "pet_skin";
/// 可选显式便携标记文件
pub const PORTABLE_MARKER: &str = "portable.flag";

/// 判定给定「应用目录」是否为便携模式
fn portable_root_for(exe_dir: &Path) -> Option<PathBuf> {
    let has_data = exe_dir.join(DATA_DIR).join(APPDATA_DIR).is_dir();
    let has_marker = exe_dir.join(PORTABLE_MARKER).is_file();
    if has_data || has_marker {
        Some(exe_dir.to_path_buf())
    } else {
        None
    }
}

/// 当前 exe 所在的应用目录；便携模式返回 `Some(<应用目录>)`
pub fn portable_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    portable_root_for(exe.parent()?)
}

/// 是否处于便携模式
pub fn is_portable() -> bool {
    portable_root().is_some()
}

/// 应用数据目录：便携模式 = `<应用目录>/data/appdata`，否则系统 `%APPDATA%` 对应目录
pub fn app_data_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    if let Some(root) = portable_root() {
        let dir = root.join(DATA_DIR).join(APPDATA_DIR);
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("创建便携数据目录失败（{}）：{e}", dir.display()))?;
        return Ok(dir);
    }
    app.path()
        .app_data_dir()
        .map_err(|e| format!("取数据目录失败: {e}"))
}

/// 便携宠物工作区根目录；非便携返回 `None`
pub fn portable_pet_workspace() -> Option<PathBuf> {
    portable_root().map(|root| root.join(DATA_DIR).join(PET_WORKSPACE_DIR))
}

/// 固定皮肤目录 `<应用目录>/pet_skin`；非便携返回 `None`
pub fn skins_root() -> Option<PathBuf> {
    portable_root().map(|root| root.join(SKINS_DIR))
}

/// 导入皮肤时的复制目标根目录
///
/// 便携模式 = `<应用目录>/pet_skin`；非便携 = `<appdata>/pet_skin`
/// （`<appdata>/skins` 是旧格式皮肤兼容扫描目录，不能混用）。
pub fn import_skins_root<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let dir = match portable_root() {
        Some(root) => root.join(SKINS_DIR),
        None => app_data_dir(app)?.join(SKINS_DIR),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("创建皮肤目录失败（{}）：{e}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::portable_root_for;

    #[test]
    fn portable_requires_data_layout_or_marker() {
        let base = std::env::temp_dir().join(format!(
            "hi-desktop-pet-paths-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        assert!(portable_root_for(&base).is_none());

        // 只有空的 data 目录还不算便携，必须能看到 data/appdata
        std::fs::create_dir_all(base.join("data")).unwrap();
        assert!(portable_root_for(&base).is_none());

        std::fs::create_dir_all(base.join("data").join("appdata")).unwrap();
        assert_eq!(portable_root_for(&base).as_deref(), Some(base.as_path()));

        let flag_dir = base.join("flag");
        std::fs::create_dir_all(&flag_dir).unwrap();
        std::fs::write(flag_dir.join("portable.flag"), "1").unwrap();
        assert_eq!(
            portable_root_for(&flag_dir).as_deref(),
            Some(flag_dir.as_path())
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
