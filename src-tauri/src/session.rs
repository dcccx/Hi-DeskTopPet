//! 会话标记与崩溃恢复
//!
//! 启动时在数据目录写一个 `session.lock`（记 pid 与启动时间），**正常退出时删除**。
//! 下次启动如果发现这个文件还在，说明上次不是正常退出（崩溃、断电、任务管理器结束
//! 进程），写一条 WARN 日志并清掉标记 —— 这是「崩溃恢复」在当前的落脚点：
//!
//!   - 宠物与小工具的位置/尺寸都在数据库里，崩溃不会丢数据；
//!   - 坞的临时窗口、拖拽 ghost 这些进程内状态随进程消失，无需清理；
//!   - 真正需要「知道上次出过事」的是排查与后续的提示/报告，所以先落日志，
//!     并把上次的 pid / 启动时间写进去，用户报障时能对上日志文件。
//!
//! 标记文件是纯文本（不用 JSON 库也能读），内容异常/截断也照样当「上次异常退出」处理。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Runtime};

const MARKER: &str = "session.lock";

/// 启动时检查上次是否异常退出，并写入本次会话标记
///
/// 返回标记文件路径（失败时返回 `None`：崩溃恢复标记不该阻塞应用启动）。
pub fn begin<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    let dir = crate::paths::app_data_dir(app).ok()?;
    match claim(&dir) {
        Ok(Some(previous)) => {
            log::warn!(
                "检测到上次会话异常退出（{}）；位置/尺寸等数据已从数据库恢复",
                summarize(&previous)
            );
        }
        Ok(None) => log::info!("上次会话正常退出"),
        Err(err) => log::warn!("检查会话标记失败：{err}"),
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let content = format!("pid={}\nstarted={}\n", std::process::id(), now);
    let path = dir.join(MARKER);
    match fs::create_dir_all(&dir).and_then(|_| fs::write(&path, content)) {
        Ok(()) => Some(path),
        Err(err) => {
            log::warn!("写入会话标记失败：{err}");
            None
        }
    }
}

/// 正常退出时删除会话标记
pub fn end<R: Runtime>(app: &AppHandle<R>) {
    if let Ok(dir) = crate::paths::app_data_dir(app) {
        match fs::remove_file(dir.join(MARKER)) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => log::warn!("删除会话标记失败：{err}"),
        }
    }
}

/// 读旧标记（如果有）→ 清掉 → 返回旧内容
fn claim(dir: &Path) -> io::Result<Option<String>> {
    let path = dir.join(MARKER);
    match fs::read_to_string(&path) {
        Ok(content) => {
            let _ = fs::remove_file(&path);
            Ok(Some(content))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// 把旧标记压成一行摘要（去换行、限长，避免脏文件把日志刷爆）
fn summarize(content: &str) -> String {
    let single = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut out: String = single.chars().take(120).collect();
    if out.is_empty() {
        out = "标记内容为空".to_string();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{claim, summarize};
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "desktoppet-session-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn claim_reports_leftover_marker_once() {
        let tmp = TempDir::new("leftover");
        fs::write(tmp.0.join("session.lock"), "pid=42\nstarted=100\n").unwrap();
        let first = claim(&tmp.0).unwrap();
        assert!(first.unwrap().contains("pid=42"));
        assert!(
            claim(&tmp.0).unwrap().is_none(),
            "清掉后第二次应视为正常退出"
        );
        assert!(!tmp.0.join("session.lock").exists());
    }

    #[test]
    fn summarize_flattens_and_limits_dirty_content() {
        let text = "pid=1\r\n\r\nstarted=2\r\n".to_string() + &"x".repeat(500);
        let out = summarize(&text);
        assert!(!out.contains('\n'));
        assert!(out.chars().count() <= 120);
        assert_eq!(summarize(""), "标记内容为空");
    }
}
