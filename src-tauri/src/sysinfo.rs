//! 系统状态采样：CPU / 内存 / GPU / 电池 / 磁盘
//!
//! 为什么不引 `sysinfo`：这里只要几个数，而且都在系统 API 里直给。
//! CPU 占用必须靠「两次采样的差值」算，所以要把上一次的累计时间存在进程里 ——
//! 这和「每次调用都现算一个百分比」是两件事，前者才准。
//!
//! 采样全部是只读调用，任何一项拿不到就给 `None`，前端按项隐藏，不整块报错。
//! GPU 占用优先走 NVML（NVIDIA），否则退回 Windows PDH 的 `GPU Engine` 计数器；
//! GPU 功耗目前只有 NVML 能读；CPU 功耗需要硬件传感器（未接入），保持 `None`。

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SysStats {
    /// CPU 总占用（0–100）。第一次调用没有历史值，返回 `None`
    pub cpu: Option<f32>,
    /// CPU 功耗（瓦）；当前未接入硬件传感器，恒为 `None`
    pub cpu_power: Option<f32>,
    pub memory_used: u64,
    pub memory_total: u64,
    /// 应用所在盘（通常是系统盘）；保留旧字段兼容，完整列表见 `disks`
    pub disk_used: u64,
    pub disk_total: u64,
    /// 本机所有已知磁盘 / 分区
    pub disks: Vec<DiskInfo>,
    /// GPU 占用（0–100）
    pub gpu: Option<f32>,
    /// GPU 功耗（瓦）；仅 NVIDIA NVML 支持
    pub gpu_power: Option<f32>,
    /// 电池电量；台式机 / 读不到时为 `None`
    pub battery_percent: Option<u8>,
    pub on_ac: bool,
    /// 预计剩余秒数；未知（充电中 / 读不到）为 `None`
    pub battery_seconds: Option<u32>,
}

/// 一个磁盘 / 分区的空间信息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    /// 盘符或挂载点，如 `C:`
    pub name: String,
    /// 卷标（可能为空）
    pub label: String,
    /// `fixed` / `removable` / `network` / `cdrom` / `ram` / `other`
    pub kind: String,
    pub total: u64,
    pub free: u64,
    pub used: u64,
}

#[cfg(target_os = "windows")]
mod platform {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use windows::core::{PCSTR, PCWSTR};
    use windows::Win32::Foundation::{FILETIME, HMODULE};
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
    };
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY,
        PDH_MORE_DATA,
    };
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::GetSystemTimes;

    use super::{DiskInfo, SysStats};

    /// 上一次的 (idle, kernel, user) 累计时间，用来算 CPU 差值
    static LAST_TIMES: Mutex<Option<(u64, u64, u64)>> = Mutex::new(None);

    fn to_u64(time: FILETIME) -> u64 {
        ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64
    }

    pub fn sample(disk_root: &Path) -> SysStats {
        let (memory_used, memory_total) = memory();
        let disks = disks();
        let (disk_used, disk_total) = disk(disk_root);
        let (battery_percent, on_ac, battery_seconds) = battery();
        let (gpu, gpu_power) = gpu();
        SysStats {
            cpu: cpu(),
            cpu_power: None,
            memory_used,
            memory_total,
            disk_used,
            disk_total,
            disks,
            gpu,
            gpu_power,
            battery_percent,
            on_ac,
            battery_seconds,
        }
    }

    /// CPU 占用：`(kernel + user - idle) / (kernel + user)`
    ///
    /// 注意 `kernel` 时间里**包含** idle，所以总量是 kernel + user，不能三个相加。
    fn cpu() -> Option<f32> {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
        let now = (to_u64(idle), to_u64(kernel), to_u64(user));

        let mut slot = LAST_TIMES.lock().ok()?;
        let previous = *slot;
        *slot = Some(now);

        let (idle0, kernel0, user0) = previous?;
        let idle_delta = now.0.saturating_sub(idle0) as f64;
        let total_delta = (now.1.saturating_sub(kernel0) + now.2.saturating_sub(user0)) as f64;
        if total_delta <= 0.0 {
            return None;
        }
        let busy = (total_delta - idle_delta).max(0.0);
        Some(((busy / total_delta) * 100.0).clamp(0.0, 100.0) as f32)
    }

    fn memory() -> (u64, u64) {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
            return (0, 0);
        }
        let total = status.ullTotalPhys;
        (total.saturating_sub(status.ullAvailPhys), total)
    }

    fn disk(root: &Path) -> (u64, u64) {
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        let mut free_for_user = 0u64;
        let mut total = 0u64;
        let mut total_free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_for_user),
                Some(&mut total),
                Some(&mut total_free),
            )
        };
        if ok.is_err() || total == 0 {
            return (0, 0);
        }
        (total.saturating_sub(total_free), total)
    }

    /// 盘的静态信息（盘符 / 类型 / 卷标）：几乎不变，按盘符列表缓存后无需每次重查
    struct DriveStatic {
        /// 带 NUL 结尾的盘根宽字符（如 `C:\`）
        root_wide: Vec<u16>,
        name: String,
        label: String,
        kind: &'static str,
    }

    struct DiskCache {
        roots: Vec<String>,
        built: Instant,
        drives: Vec<DriveStatic>,
    }

    static DISK_CACHE: Mutex<Option<DiskCache>> = Mutex::new(None);
    /// 盘符列表不变时，盘类型 / 卷标缓存 30s；插拔新盘导致列表变化会立刻重建
    const DISK_STATIC_TTL: Duration = Duration::from_secs(30);

    /// 当前所有逻辑盘根（`C:\`、`D:\` …），每次都要重新枚举以便发现热插拔
    fn list_roots() -> Vec<String> {
        let mut buf = [0u16; 512];
        let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
        let end = len.min(buf.len());
        let mut roots = Vec::new();
        let mut start = 0usize;
        for i in 0..end {
            if buf[i] == 0 {
                if i > start {
                    roots.push(String::from_utf16_lossy(&buf[start..i]));
                }
                start = i + 1;
            }
        }
        roots
    }

    fn probe_drive_static(root: &str) -> Option<DriveStatic> {
        let root_wide: Vec<u16> = root.encode_utf16().chain([0]).collect();
        let drive_type = unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) };
        let kind = match drive_type {
            2 => "removable",
            3 => "fixed",
            4 => "network",
            5 => "cdrom",
            6 => "ram",
            _ => return None,
        };
        let mut label_buf = [0u16; 128];
        let _ = unsafe {
            GetVolumeInformationW(
                PCWSTR(root_wide.as_ptr()),
                Some(&mut label_buf),
                None,
                None,
                None,
                None,
            )
        };
        let label_end = label_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(label_buf.len());
        let label = String::from_utf16_lossy(&label_buf[..label_end]);
        let name = root.trim_end_matches('\\').to_string();
        Some(DriveStatic {
            root_wide,
            name: if name.is_empty() {
                root.to_string()
            } else {
                name
            },
            label,
            kind,
        })
    }

    /// 枚举本机所有逻辑盘 / 分区（固定盘、可移动盘、网络盘、光驱；读不到容量的跳过）
    ///
    /// 以前每次采样都重新 `GetDriveTypeW` + `GetVolumeInformationW`（约 0.17ms/次）；
    /// 现在盘符列表不变时复用静态信息，每次只查各盘剩余空间（约 0.02ms）。
    fn disks() -> Vec<DiskInfo> {
        let roots = list_roots();
        if roots.is_empty() {
            return Vec::new();
        }
        let mut guard = DISK_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        let stale = match guard.as_ref() {
            Some(cache) => cache.roots != roots || cache.built.elapsed() >= DISK_STATIC_TTL,
            None => true,
        };
        if stale {
            let mut drives: Vec<DriveStatic> = roots
                .iter()
                .filter_map(|root| probe_drive_static(root))
                .collect();
            // 固定盘排前面，然后按盘符
            drives.sort_by(|a, b| {
                let rank = |kind: &str| match kind {
                    "fixed" => 0,
                    "removable" => 1,
                    "network" => 2,
                    _ => 3,
                };
                rank(a.kind)
                    .cmp(&rank(b.kind))
                    .then_with(|| a.name.cmp(&b.name))
            });
            *guard = Some(DiskCache {
                roots,
                built: Instant::now(),
                drives,
            });
        }
        let Some(cache) = guard.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(cache.drives.len());
        for drive in &cache.drives {
            let mut free_for_user = 0u64;
            let mut total = 0u64;
            let mut total_free = 0u64;
            let ok = unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(drive.root_wide.as_ptr()),
                    Some(&mut free_for_user),
                    Some(&mut total),
                    Some(&mut total_free),
                )
            };
            // 未插入介质的光驱 / 断开的网络盘 total 为 0：当作未知磁盘，不列
            if ok.is_ok() && total > 0 {
                out.push(DiskInfo {
                    name: drive.name.clone(),
                    label: drive.label.clone(),
                    kind: drive.kind.to_string(),
                    total,
                    free: total_free,
                    used: total.saturating_sub(total_free),
                });
            }
        }
        out
    }

    fn battery() -> (Option<u8>, bool, Option<u32>) {
        let mut status = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
            return (None, true, None);
        }
        // 255 = 未知（台式机没有电池）
        let percent = if status.BatteryLifePercent == 255 {
            None
        } else {
            Some(status.BatteryLifePercent)
        };
        // ACLineStatus: 0 断电、1 充电中、255 未知
        let on_ac = status.ACLineStatus != 0;
        let seconds = if status.BatteryLifeTime == u32::MAX || status.BatteryLifeTime == 0 {
            None
        } else {
            Some(status.BatteryLifeTime)
        };
        (percent, on_ac, seconds)
    }

    /* ------------------------------- GPU ---------------------------------- */

    fn gpu() -> (Option<f32>, Option<f32>) {
        if let Some((util, power)) = nvml_gpu() {
            return (util, power);
        }
        (pdh_gpu_util(), None)
    }

    /* ------------------------------- NVML --------------------------------- */

    #[repr(C)]
    struct NvmlUtilization {
        gpu: u32,
        memory: u32,
    }

    type NvmlInit = unsafe extern "system" fn() -> i32;
    type NvmlGetCount = unsafe extern "system" fn(*mut u32) -> i32;
    type NvmlGetHandle = unsafe extern "system" fn(u32, *mut *mut core::ffi::c_void) -> i32;
    type NvmlGetUtil =
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut NvmlUtilization) -> i32;
    type NvmlGetPower = unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> i32;

    struct Nvml {
        count: NvmlGetCount,
        handle: NvmlGetHandle,
        util: NvmlGetUtil,
        power: NvmlGetPower,
    }

    // 函数指针本身无状态，句柄由 NVML 内部按调用线程处理；只读查询
    unsafe impl Send for Nvml {}

    static NVML: std::sync::OnceLock<Option<Nvml>> = std::sync::OnceLock::new();

    unsafe fn symbol(module: HMODULE, name: &'static [u8]) -> Option<*const ()> {
        let proc = GetProcAddress(module, PCSTR(name.as_ptr()))?;
        Some(proc as *const ())
    }

    fn load_nvml() -> Option<Nvml> {
        let wide: Vec<u16> = "nvml.dll".encode_utf16().chain([0]).collect();
        let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.ok()?;
        unsafe {
            let init: NvmlInit = std::mem::transmute(symbol(module, b"nvmlInit_v2\0")?);
            let count: NvmlGetCount =
                std::mem::transmute(symbol(module, b"nvmlDeviceGetCount_v2\0")?);
            let handle: NvmlGetHandle =
                std::mem::transmute(symbol(module, b"nvmlDeviceGetHandleByIndex_v2\0")?);
            let util: NvmlGetUtil =
                std::mem::transmute(symbol(module, b"nvmlDeviceGetUtilizationRates\0")?);
            let power: NvmlGetPower =
                std::mem::transmute(symbol(module, b"nvmlDeviceGetPowerUsage\0")?);
            if init() != 0 {
                return None;
            }
            // 读一次成功后就常驻；进程退出由系统回收
            Some(Nvml {
                count,
                handle,
                util,
                power,
            })
        }
    }

    fn nvml_gpu() -> Option<(Option<f32>, Option<f32>)> {
        let api = NVML.get_or_init(load_nvml).as_ref()?;
        let mut count = 0u32;
        if unsafe { (api.count)(&mut count) } != 0 || count == 0 {
            return None;
        }
        let mut max_util: Option<f32> = None;
        let mut total_power_mw: u64 = 0;
        let mut has_power = false;
        for index in 0..count.min(8) {
            let mut handle: *mut core::ffi::c_void = std::ptr::null_mut();
            if unsafe { (api.handle)(index, &mut handle) } != 0 {
                continue;
            }
            let mut utilization = NvmlUtilization { gpu: 0, memory: 0 };
            if unsafe { (api.util)(handle, &mut utilization) } == 0 {
                let value = (utilization.gpu as f32).clamp(0.0, 100.0);
                max_util = Some(max_util.map_or(value, |m| m.max(value)));
            }
            let mut milliwatts = 0u32;
            if unsafe { (api.power)(handle, &mut milliwatts) } == 0 && milliwatts > 0 {
                total_power_mw += milliwatts as u64;
                has_power = true;
            }
        }
        if max_util.is_none() && !has_power {
            return None;
        }
        Some((
            max_util,
            has_power.then(|| (total_power_mw as f32) / 1000.0),
        ))
    }

    /* --------------------------- PDH GPU Engine ---------------------------- */

    /// 持久化的 PDH 查询（句柄不适合直接跨线程，存成 usize 由 Mutex 保护）
    static GPU_QUERY: Mutex<Option<(usize, usize)>> = Mutex::new(None);

    fn pdh_gpu_util() -> Option<f32> {
        let mut guard = GPU_QUERY.lock().ok()?;
        if guard.is_none() {
            let mut query = PDH_HQUERY::default();
            if unsafe { PdhOpenQueryW(None, 0, &mut query) } != 0 {
                return None;
            }
            let path = windows::core::w!("\\GPU Engine(*)\\Utilization Percentage");
            let mut counter = PDH_HCOUNTER::default();
            let status = unsafe { PdhAddEnglishCounterW(query, path, 0, &mut counter) };
            if status != 0 {
                unsafe { PdhCloseQuery(query) };
                return None;
            }
            *guard = Some((query.0 as usize, counter.0 as usize));
        }
        let (query_raw, counter_raw) = (*guard)?;
        let query = PDH_HQUERY(query_raw as *mut core::ffi::c_void);
        let counter = PDH_HCOUNTER(counter_raw as *mut core::ffi::c_void);

        // 每次采样前 collect；速率型计数器首次 collect 后取不到有效值，返回 None 等下一轮
        if unsafe { PdhCollectQueryData(query) } != 0 {
            return None;
        }
        let mut size = 0u32;
        let mut count = 0u32;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None)
        };
        if status != PDH_MORE_DATA || size == 0 || count == 0 {
            return None;
        }
        // u64 数组保证 8 字节对齐；字节数向上取整到 8 的倍数
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let mut count2 = count;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count2,
                Some(buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
            )
        };
        if status != 0 {
            return None;
        }
        let items = unsafe {
            std::slice::from_raw_parts(
                buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
                count2 as usize,
            )
        };
        // 按引擎类型分组求和（同一引擎多个进程的实例），再取最忙的引擎类型
        let mut groups: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
        for item in items {
            if item.FmtValue.CStatus != 0 {
                continue;
            }
            let value = unsafe { item.FmtValue.Anonymous.doubleValue };
            if !value.is_finite() || value <= 0.0 {
                continue;
            }
            let name = if item.szName.is_null() {
                String::new()
            } else {
                unsafe { item.szName.to_string() }.unwrap_or_default()
            };
            let engine = name
                .rsplit_once("engtype_")
                .map(|(_, rest)| rest.to_string())
                .unwrap_or_else(|| "GPU".to_string());
            *groups.entry(engine).or_insert(0.0) += value;
        }
        if groups.is_empty() {
            return None;
        }
        let busiest = groups.values().cloned().fold(0.0f64, f64::max);
        Some((busiest as f32).clamp(0.0, 100.0))
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use std::path::Path;

    use super::SysStats;

    pub fn sample(_disk_root: &Path) -> SysStats {
        SysStats {
            cpu: None,
            cpu_power: None,
            memory_used: 0,
            memory_total: 0,
            disk_used: 0,
            disk_total: 0,
            disks: Vec::new(),
            gpu: None,
            gpu_power: None,
            battery_percent: None,
            on_ac: true,
            battery_seconds: None,
        }
    }
}

/// 采一次系统状态。`disk_root` 传应用数据所在的盘根（如 `C:\`）
pub fn sample(disk_root: &std::path::Path) -> SysStats {
    platform::sample(disk_root)
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    /// 真采样一次：内存、磁盘列表必须有值，CPU 有历史值后必须落在 0–100
    #[test]
    fn samples_real_machine() {
        let root = std::path::Path::new("C://");
        let first = super::sample(root);
        assert!(first.memory_total > 0, "读不到物理内存总量");
        assert!(first.disk_total > 0, "读不到磁盘总量");
        assert!(first.memory_used <= first.memory_total);
        assert!(first.disk_used <= first.disk_total);
        assert!(!first.disks.is_empty(), "应至少枚举出一个磁盘");
        for disk in &first.disks {
            assert!(!disk.name.is_empty(), "磁盘名不应为空");
            assert!(disk.total > 0, "磁盘 {} 总量为 0", disk.name);
            assert!(disk.used <= disk.total, "磁盘 {} 已用超过总量", disk.name);
            assert!(disk.free <= disk.total);
        }

        let second = super::sample(root);
        if let Some(cpu) = second.cpu {
            assert!((0.0..=100.0).contains(&cpu), "CPU 越界：{cpu}");
        }
        if let Some(gpu) = second.gpu {
            assert!((0.0..=100.0).contains(&gpu), "GPU 越界：{gpu}");
        }
    }
}
