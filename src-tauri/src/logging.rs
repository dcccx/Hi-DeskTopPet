//! 日志落盘：按本地日期切割 + 保留 7 天
//!
//! 为什么现在才做：M7 要求「tracing，按天切割，保留 7 天」，而 AI 对接后流式请求、
//! 工具调用、密钥错误都会走这里 —— 没有日志文件，用户报「AI 不回话」时无从查起。
//!
//! 约定：
//!   - 目录：`<数据目录>/logs/`，文件名 `desktoppet-YYYY-MM-DD.log`（**本地日期**）
//!   - 级别：默认 `info`，可用环境变量 `DESKTOPPET_LOG` 覆盖（与 tracing EnvFilter 一致）
//!   - 开发版同时打到终端（stderr），正式版只写文件（零遥测、不占终端）
//!   - 写文件失败（磁盘满 / 权限）绝不 panic：退回只写终端，应用照常跑
//!   - 启动时清理 7 天前的日志；跨天时先切换文件再顺手清一次
//!
//! 不引 `tracing-appender`：它不在本机离线依赖缓存里，而按天切文件本身就是
//! 「记住今天的日期 + append 打开」这么点事，自己写反而能精确控制保留天数与本地时区。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

/// 日志保留天数（含今天共 7 个自然日）
pub const KEEP_DAYS: i64 = 7;
/// 文件名前缀
const PREFIX: &str = "desktoppet-";
const SUFFIX: &str = ".log";

type LocalDay = (i32, u32, u32);

struct Inner {
    dir: PathBuf,
    /// 当前打开的文件与它对应的本地日期（`None` = 还没打开或上次打开失败）
    /// 存 (年, 月, 日) 元组而不是格式化好的字符串：每条日志省一次 String 分配
    state: Mutex<Option<(LocalDay, File)>>,
}

/// 可克隆的日志写入器（tracing-subscriber 的 `MakeWriter` 要按事件取 writer）
#[derive(Clone)]
struct LogSink {
    inner: Arc<Inner>,
    /// 是否同时写终端（开发版为 true）
    echo: bool,
}

impl LogSink {
    fn write_bytes(&self, buf: &[u8]) {
        if self.echo {
            let _ = io::stderr().write_all(buf);
        }
        let today = local_ymd();
        let mut guard = self
            .inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let need_open = match guard.as_ref() {
            Some((day, _)) => *day != today,
            None => true,
        };
        if need_open {
            let date = format!("{:04}-{:02}-{:02}", today.0, today.1, today.2);
            match open_log_file(&self.inner.dir, &date) {
                Ok(file) => *guard = Some((today, file)),
                Err(_) => {
                    // 打不开文件：清掉状态，下次写入再试；本次不阻塞调用方
                    *guard = None;
                    return;
                }
            }
            // 跨天（或首次成功打开）时顺手清理过期日志
            let _ = cleanup_old(
                &self.inner.dir,
                KEEP_DAYS,
                days_from_civil(today.0, today.1, today.2),
            );
        }

        if let Some((_, file)) = guard.as_mut() {
            let _ = file.write_all(buf);
        }
    }
}

impl Write for LogSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_bytes(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.echo {
            let _ = io::stderr().flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogSink {
    type Writer = LogSink;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn open_log_file(dir: &Path, date: &str) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(format!("{PREFIX}{date}{SUFFIX}")))
}

/// 初始化全局日志
///
/// 返回落盘目录（供启动日志/测试）；文件不可用时仍初始化终端日志，返回 `None`。
pub fn init(data_dir: &Path) -> Option<PathBuf> {
    let dir = data_dir.join("logs");
    let echo = cfg!(debug_assertions);

    // 清理放在最前：即使后面初始化订阅器失败，过期日志也能被清掉
    let created = fs::create_dir_all(&dir);
    if created.is_ok() {
        let _ = cleanup_old(&dir, KEEP_DAYS, local_today_days());
    }

    let filter =
        EnvFilter::try_from_env("DESKTOPPET_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let sink = LogSink {
        inner: Arc::new(Inner {
            dir: dir.clone(),
            state: Mutex::new(None),
        }),
        echo,
    };

    let result = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_target(false)
        .with_writer(sink)
        .try_init();

    match (result, created) {
        (Ok(()), Ok(())) => Some(dir),
        (Ok(()), Err(_)) => {
            log::warn!("日志目录创建失败，日志只输出到终端");
            None
        }
        (Err(err), _) => {
            eprintln!("日志订阅器初始化失败（可能已初始化）：{err}");
            None
        }
    }
}

/* -------------------------------------------------------------------------- */
/* 日期与清理                                                                  */
/* -------------------------------------------------------------------------- */

fn local_today_days() -> i64 {
    let (y, m, d) = local_ymd();
    days_from_civil(y, m, d)
}

#[cfg(target_os = "windows")]
fn local_ymd() -> (i32, u32, u32) {
    // SAFETY: GetLocalTime 无参数、无失败路径，只填一个 SYSTEMTIME 结构体
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (st.wYear as i32, st.wMonth as u32, st.wDay as u32)
}

#[cfg(not(target_os = "windows"))]
fn local_ymd() -> (i32, u32, u32) {
    // 非 Windows 平台没有 windows API：退回 UTC 日期（仅开发/测试用，目标平台是 Windows）
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    civil_from_days(days)
}

/// 公历日期 → 自 1970-01-01 起的天数（Howard Hinnant 的 days_from_civil）
pub(crate) fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 天数 → 公历日期（civil_from_days；生产代码只在测试与非 Windows 回退里用）
#[cfg(any(test, not(target_os = "windows")))]
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    ((y + if m <= 2 { 1 } else { 0 }) as i32, m, d)
}

fn parse_date(date: &str) -> Option<(i32, u32, u32)> {
    let mut parts = date.split('-');
    let y = parts.next()?.parse::<i32>().ok()?;
    let m = parts.next()?.parse::<u32>().ok()?;
    let d = parts.next()?.parse::<u32>().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some((y, m, d))
}

/// 从 `desktoppet-YYYY-MM-DD.log` 里抽出日期部分
fn log_file_date(name: &str) -> Option<&str> {
    name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)
}

/// 删除超过保留天数的日志文件
///
/// 只碰本应用命名规则的文件；解析不出日期的文件不动。`today_days` 显式传入便于测试。
pub(crate) fn cleanup_old(dir: &Path, keep_days: i64, today_days: i64) -> io::Result<usize> {
    let mut removed = 0;
    for entry in fs::read_dir(dir)? {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(name) => name,
            None => continue,
        };
        let Some(date) = log_file_date(name) else {
            continue;
        };
        let Some((y, m, d)) = parse_date(date) else {
            continue;
        };
        let age = today_days - days_from_civil(y, m, d);
        if age >= keep_days && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::{cleanup_old, days_from_civil, log_file_date, parse_date, KEEP_DAYS};
    use std::fs;
    use std::path::{Path, PathBuf};

    /// 临时目录（测试结束自动清理）
    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "desktoppet-logtest-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn civil_date_roundtrip() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(
            days_from_civil(2026, 12, 15) - days_from_civil(2026, 12, 14),
            1
        );
        assert_eq!(
            days_from_civil(2024, 3, 1) - days_from_civil(2024, 2, 28),
            2,
            "2024 是闰年"
        );
        for (y, m, d) in [(2026, 1, 1), (2026, 12, 31), (2024, 2, 29), (2000, 3, 1)] {
            let days = days_from_civil(y, m, d);
            let (yy, mm, dd) = super::civil_from_days(days);
            assert_eq!((yy, mm, dd), (y, m, d));
        }
    }

    #[test]
    fn parses_only_our_filename_pattern() {
        assert_eq!(
            log_file_date("desktoppet-2026-12-15.log"),
            Some("2026-12-15")
        );
        assert_eq!(log_file_date("other.log"), None);
        assert_eq!(log_file_date("desktoppet-bad.log"), Some("bad"));
        assert_eq!(parse_date("2026-13-40"), None);
        assert_eq!(parse_date("2026-12-15-extra"), None);
    }

    #[test]
    fn cleanup_keeps_recent_and_deletes_old() {
        let tmp = TempDir::new("cleanup");
        let today = days_from_civil(2026, 12, 15);
        // 今天、6 天前（保留）、7 天前（删）、30 天前（删）、非日志文件（保留）
        let names = [
            "desktoppet-2026-12-15.log",
            "desktoppet-2026-12-09.log",
            "desktoppet-2026-12-08.log",
            "desktoppet-2026-11-15.log",
            "notes.txt",
            "desktoppet-garbage.log",
        ];
        for name in names {
            fs::write(tmp.path().join(name), b"x").unwrap();
        }
        let removed = cleanup_old(tmp.path(), KEEP_DAYS, today).unwrap();
        assert_eq!(removed, 2);
        for keep in [
            "desktoppet-2026-12-15.log",
            "desktoppet-2026-12-09.log",
            "notes.txt",
            "desktoppet-garbage.log",
        ] {
            assert!(tmp.path().join(keep).exists(), "{keep} 应保留");
        }
        for gone in ["desktoppet-2026-12-08.log", "desktoppet-2026-11-15.log"] {
            assert!(!tmp.path().join(gone).exists(), "{gone} 应删除");
        }
    }
}
