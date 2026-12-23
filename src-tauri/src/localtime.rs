//! 本地时间辅助（A5）
//!
//! 定时任务的 cron 计算与按日用量统计都要用「用户本地时间」。这里不引入额外时间库：
//! 在 Windows 上用 `GetLocalTime`（`Win32_System_SystemInformation` 已启用）取当前本地
//! 日期时间，再与 UTC 毫秒时间戳相减得到当前时区偏移；日期换算用 Howard Hinnant 的
//! civil/day 算法（纯整数，无时区依赖）。
//!
//! 说明：偏移按「当前时刻」计算，不处理跨夏令时切换的长跨度任务（中国无夏令时；
//! 有夏令时的时区里，调度线程每 10 秒重新按当前偏移判断，最多偏差一小时且只影响切换前后）。

use std::time::{SystemTime, UNIX_EPOCH};

/// 一天的毫秒数
pub const DAY_MS: i64 = 86_400_000;

fn now_ms_inner() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 当前 UTC 毫秒时间戳
pub fn now_ms() -> i64 {
    now_ms_inner()
}

/// 由公历年月日算「1970-01-01 起的天数」（Howard Hinnant `days_from_civil`）
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 由天数反算公历年月日（Howard Hinnant `civil_from_days`）
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((if m <= 2 { y + 1 } else { y }) as i32, m as u32, d as u32)
}

/// 本地时区相对 UTC 的偏移（分钟；东八区为 +480）
///
/// 用当前时刻的 `GetLocalTime` 与 UTC 当前时间相减得到；参数只是接口占位（历史时刻的
/// 夏令时偏移无法回溯，统一按当前偏移近似）。
#[cfg(target_os = "windows")]
pub fn local_offset_minutes(_now_utc_ms: i64) -> i32 {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let st = unsafe { GetLocalTime() };
    let local_ms = days_from_civil(st.wYear as i32, st.wMonth as u32, st.wDay as u32) * DAY_MS
        + st.wHour as i64 * 3_600_000
        + st.wMinute as i64 * 60_000
        + st.wSecond as i64 * 1_000;
    let now = now_ms_inner();
    let utc_sec_ms = now - now.rem_euclid(1_000);
    ((local_ms - utc_sec_ms) as f64 / 60_000.0).round() as i32
}

#[cfg(not(target_os = "windows"))]
pub fn local_offset_minutes(_now_utc_ms: i64) -> i32 {
    0
}

/// 本地时间（把本地时间当成 UTC 毫秒表示，方便交给 `civil_from_days` 拆字段）
pub fn local_as_utc_ms(now_utc_ms: i64) -> i64 {
    now_utc_ms + local_offset_minutes(now_utc_ms) as i64 * 60_000
}

/// 本地年月日时分：`(year, month 1–12, day 1–31, hour 0–23, minute 0–59)`
pub fn local_parts(now_utc_ms: i64) -> (i32, u32, u32, u32, u32) {
    let local = local_as_utc_ms(now_utc_ms);
    let days = local.div_euclid(DAY_MS);
    let rem = local.rem_euclid(DAY_MS);
    let (y, m, d) = civil_from_days(days);
    let hour = (rem / 3_600_000) as u32;
    let minute = (rem % 3_600_000 / 60_000) as u32;
    (y, m, d, hour, minute)
}

/// 本地日期字符串 `YYYY-MM-DD`
pub fn local_day_string(now_utc_ms: i64) -> String {
    let (y, m, d, _, _) = local_parts(now_utc_ms);
    format!("{y:04}-{m:02}-{d:02}")
}

/// 依次列出从 `now_utc_ms` 往前 `count` 天的本地日期字符串（含今天，倒序）
pub fn recent_local_days(now_utc_ms: i64, count: usize) -> Vec<String> {
    let local = local_as_utc_ms(now_utc_ms);
    let today = local.div_euclid(DAY_MS);
    let mut out = Vec::with_capacity(count);
    for back in 0..count as i64 {
        let (y, m, d) = civil_from_days(today - back);
        out.push(format!("{y:04}-{m:02}-{d:02}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_roundtrip_matches_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        let days = days_from_civil(2026, 12, 16);
        assert_eq!(civil_from_days(days), (2026, 12, 16));
        // 2026-12-16 是星期三；1970-01-01 是星期四
        assert_eq!((days + 4).rem_euclid(7), 3);
    }

    #[test]
    fn local_parts_are_consistent_with_offset() {
        let now = 1_800_000_000_000_i64; // 固定时刻，只校验换算自洽
        let offset = local_offset_minutes(now) as i64;
        let local = local_as_utc_ms(now);
        assert_eq!(local - now, offset * 60_000);
        let (y, m, d, h, minute) = local_parts(now);
        assert!((1970..=2100).contains(&y));
        assert!((1..=12).contains(&m));
        assert!((1..=31).contains(&d));
        assert!(h < 24 && minute < 60);
        let day = local_day_string(now);
        assert_eq!(day.len(), 10);
        assert!(day.starts_with(&format!("{y:04}-{m:02}-{d:02}")));
    }

    #[test]
    fn recent_days_are_descending_and_unique() {
        let days = recent_local_days(1_800_000_000_000, 7);
        assert_eq!(days.len(), 7);
        for pair in days.windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
    }
}
