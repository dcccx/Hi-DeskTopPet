//! 面板「系统状态」模块的命令层
//!
//! 采样逻辑在 `src/sysinfo.rs`；这里只负责「这台机器上该看哪个盘」。

use tauri::{AppHandle, Runtime};

use crate::sysinfo::SysStats;

/// 采一次系统状态
///
/// 磁盘看的是**应用数据所在盘**：面板是给用户看「我这台机器还剩多少」的，
/// 这个盘就是他装东西的地方，比固定写 `C:\` 更贴近实际。
#[tauri::command]
pub fn sys_stats<R: Runtime>(app: AppHandle<R>) -> SysStats {
    let root = crate::paths::app_data_dir(&app)
        .ok()
        .and_then(|dir| {
            // `C:\Users\…\AppData\Roaming\com.desktoppet.app` → 取第一个组件 `C:` 再补 `\`
            dir.components().next().map(|prefix| {
                let mut path = std::path::PathBuf::from(prefix.as_os_str());
                path.push("\\");
                path
            })
        })
        .unwrap_or_else(|| std::path::PathBuf::from("C:\\"));
    crate::sysinfo::sample(&root)
}
