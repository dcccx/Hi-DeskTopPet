//! 快捷通道项的图标：从系统取（exe / 文件 / 目录都走 Shell），落盘成 PNG 供前端用
//!
//! 几条取舍：
//!   - **走 `SHGetFileInfoW` 而不是 `ExtractIconExW`**：前者对 `.exe`、`.lnk`、文件类型
//!     关联图标、目录图标都能拿到，后者只认 PE 资源
//!   - **读 `hbmColor` 的原始 32bpp 像素，不用 `DrawIconEx` 合成**：合成会把带 alpha 的图标
//!     画到透明底色上，抗锯齿边缘被压暗，缩小后一圈黑边。直接取原始 BGRA 最干净
//!   - **老图标没有 alpha 通道**（全 0），此时用 1bpp 掩码位图补 alpha：掩码为 1 表示透明
//!   - **磁盘缓存按「路径 + 修改时间」哈希**：exe 升级换图标后缓存自动失效，
//!     不需要额外的缓存清理逻辑
//!   - 失败一律返回 `None`，前端回落到首字母块，不阻塞列表加载

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Runtime};

/// 图标缓存目录：`<app_data>/icons`
fn cache_dir<R: Runtime>(app: &AppHandle<R>) -> Option<PathBuf> {
    let dir = crate::paths::app_data_dir(app).ok()?.join("icons");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// 缓存键：路径 + 修改时间（拿不到修改时间就只用路径）
///
/// **要带上提取逻辑的版本号**：缓存只按「路径 + mtime」失效，目标文件不动、
/// 提取代码改进之后，磁盘上那张错图标会一直被返回（实测：`.lnk` 从「取 Shell 类型图标」
/// 改成「解析目标取程序图标」后，旧缓存让坞里继续显示字母块）。
/// 改动提取逻辑就 +1，旧缓存自然作废。
const CACHE_VERSION: u32 = 2;

fn cache_key(path: &Path) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    CACHE_VERSION.hash(&mut hasher);
    path.to_string_lossy().to_lowercase().hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(path) {
        if let Ok(modified) = meta.modified() {
            if let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH) {
                since.as_millis().hash(&mut hasher);
            }
        }
        meta.len().hash(&mut hasher);
    }
    hasher.finish()
}

/// 取图标 PNG 的绝对路径；命中缓存就直接返回，否则现提一次并落盘
pub fn icon_path<R: Runtime>(app: &AppHandle<R>, target: &str) -> Option<PathBuf> {
    let path = Path::new(target);
    if !path.exists() {
        return None;
    }
    let dir = cache_dir(app)?;
    let file = dir.join(format!("{:016x}.png", cache_key(path)));
    if file.is_file() {
        return Some(file);
    }

    let (width, height, rgba) = platform::icon_rgba(path)?;
    write_png(&file, width, height, &rgba).ok()?;
    Some(file)
}

fn write_png(file: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    // 先写临时文件再改名：多个入口同时要图标时，不会有人读到写了一半的 PNG
    let tmp = file.with_extension("png.tmp");
    {
        let out = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let writer = std::io::BufWriter::new(out);
        let mut encoder = png::Encoder::new(writer, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
    };
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows::Win32::UI::Shell::{
        ExtractIconExW, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, GetIconInfo, PrivateExtractIconsW, ICONINFO,
    };

    /// 从图标资源里取的像素边长：坞按 28 CSS px 显示，留一倍余量给 2 倍屏
    const ICON_PX: i32 = 64;

    fn ext_of(path: &Path) -> String {
        path.extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    }

    /// 解析 `.lnk` 的目标路径
    ///
    /// 为什么非解析不可：直接对 `.lnk` 问 Shell（`SHGetFileInfoW`）在这个进程里
    /// **稳定返回 0**（实测 ok=0、hIcon 为空），退化成首字母块；即便取到了，
    /// 得到的也是「快捷方式」的类型图标 —— 带一层小白箭头，不是用户想要的程序图标。
    /// 解析出 `Steam.exe` 再走 `ExtractIconExW`，拿到的是 64px 的真图标。
    ///
    /// COM 初始化是幂等的：已初始化返回 `S_FALSE`，MTA 线程返回
    /// `RPC_E_CHANGED_MODE` —— 两种情况都还能 `CoCreateInstance`，忽略返回值即可。
    fn shortcut_target(path: &Path) -> Option<PathBuf> {
        use std::os::windows::ffi::OsStrExt;

        use windows::core::Interface;
        use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED, STGM_READ,
        };
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let file: IPersistFile = link.cast().ok()?;
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            file.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;

            let mut buffer = [0u16; 1024];
            link.GetPath(&mut buffer, std::ptr::null_mut::<WIN32_FIND_DATAW>(), 0)
                .ok()?;
            let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            if len == 0 {
                return None;
            }
            Some(PathBuf::from(String::from_utf16_lossy(&buffer[..len])))
        }
    }

    /// 32×32 RGBA（顶部在下标 0 起算）
    ///
    /// 三条通路，按顺序试：
    ///   1. `.lnk` 先解析目标，再按目标类型往下走 —— 快捷方式要的是程序的图标，
    ///      不是 lnk 的类型图标（详见 `shortcut_target`）
    ///   2. `.exe / .dll / .ico` 直接读 PE 资源（`ExtractIconExW`）——
    ///      不依赖 Shell，在服务账号 / 受限令牌 / 无 explorer 的会话里也能取到
    ///   3. 其余类型（文档、目录）只能问 Shell 要关联图标
    pub fn icon_rgba(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
        if ext_of(path) == "lnk" {
            if let Some(target) = shortcut_target(path) {
                if let Some(icon) = icon_from_resources(&target) {
                    let out = unsafe { rgba_from_icon(icon) };
                    unsafe {
                        let _ = DestroyIcon(icon);
                    }
                    if out.is_some() {
                        return out;
                    }
                }
                if let Some(out) = icon_from_shell(&target) {
                    return Some(out);
                }
            }
        }

        if let Some(icon) = icon_from_resources(path) {
            let out = unsafe { rgba_from_icon(icon) };
            unsafe {
                let _ = DestroyIcon(icon);
            }
            if out.is_some() {
                return out;
            }
        }
        icon_from_shell(path)
    }

    /// 从 exe/dll/ico 的图标资源里取第一个图标
    ///
    /// 先试 64×64：图标在坞里按 28 CSS px 显示，2 倍屏就是 56 设备像素，
    /// 拿系统默认的 32px 会明显发虚。`PrivateExtractIconsW` 能让系统从图标组里
    /// 选最接近的尺寸（没这么大就按最近的降采样），比事后放大干净。
    fn icon_from_resources(path: &Path) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(ext.as_str(), "exe" | "dll" | "ico" | "cpl" | "scr") {
            return None;
        }

        let mut name = [0u16; 260];
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.len() >= name.len() {
            return None;
        }
        name[..wide.len()].copy_from_slice(&wide);

        let mut icons = [windows::Win32::UI::WindowsAndMessaging::HICON::default(); 1];
        let count =
            unsafe { PrivateExtractIconsW(&name, 0, ICON_PX, ICON_PX, Some(&mut icons), None, 0) };
        if count > 0 && !icons[0].is_invalid() {
            return Some(icons[0]);
        }

        // 退化到系统大图标（32px）
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut large = windows::Win32::UI::WindowsAndMessaging::HICON::default();
        let count = unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large), None, 1) };
        if count == 0 || large.is_invalid() {
            return None;
        }
        Some(large)
    }

    /// 问 Shell 要文件类型关联图标
    fn icon_from_shell(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut info = SHFILEINFOW::default();
        let ok = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut info),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        if ok == 0 || info.hIcon.is_invalid() {
            // Shell 在某些会话里不可用（受限令牌 / 无 explorer），这里静默回落
            return None;
        }
        let result = unsafe { rgba_from_icon(info.hIcon) };
        unsafe {
            let _ = DestroyIcon(info.hIcon);
        }
        result
    }

    pub(super) unsafe fn rgba_from_icon(
        icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let mut icon_info = ICONINFO::default();
        if GetIconInfo(icon, &mut icon_info).is_err() {
            return None;
        }
        // 位图是 GDI 对象，无论成功失败都要删，否则一个图标泄漏一块 GDI 内存
        let color = icon_info.hbmColor;
        let mask = icon_info.hbmMask;
        let out = if color.is_invalid() {
            None
        } else {
            rgba_from_bitmaps(color, mask)
        };
        if !color.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(color.0));
        }
        if !mask.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(mask.0));
        }
        out
    }

    unsafe fn rgba_from_bitmaps(
        color: windows::Win32::Graphics::Gdi::HBITMAP,
        mask: windows::Win32::Graphics::Gdi::HBITMAP,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let mut bmp = BITMAP::default();
        let got = GetObjectW(
            HGDIOBJ(color.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut _ as *mut c_void),
        );
        if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
            return None;
        }
        let width = bmp.bmWidth as u32;
        let height = bmp.bmHeight as u32;
        let mut pixels = read_bits(color, width, height, 32)?;

        // 统一的读取结果都是 BGRA：翻成 RGBA
        for chunk in pixels.chunks_exact_mut(4) {
            chunk.swap(0, 2);
        }

        let has_alpha = pixels.chunks_exact(4).any(|px| px[3] != 0);
        if !has_alpha && !mask.is_invalid() {
            // 老式图标：颜色位图没有 alpha，靠 1bpp 掩码还原透明度（掩码位 1 = 透明）
            if let Some(bits) = read_bits(mask, width, height, 1) {
                let stride = bits.len() / height as usize;
                for y in 0..height as usize {
                    for x in 0..width as usize {
                        let byte = bits[y * stride + x / 8];
                        let transparent = (byte >> (7 - (x % 8))) & 1 == 1;
                        let index = (y * width as usize + x) * 4 + 3;
                        pixels[index] = if transparent { 0 } else { 255 };
                    }
                }
            }
        } else if !has_alpha {
            for chunk in pixels.chunks_exact_mut(4) {
                chunk[3] = 255;
            }
        }

        Some((width, height, pixels))
    }

    /// 用 `GetDIBits` 把位图读成自顶向下的像素数组；`bpp` 只支持 32（BGRA）与 1（掩码）
    unsafe fn read_bits(
        bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
        width: u32,
        height: u32,
        bpp: u16,
    ) -> Option<Vec<u8>> {
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width as i32;
        // 负数 = 自顶向下，省一次行翻转
        info.bmiHeader.biHeight = -(height as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = bpp;
        info.bmiHeader.biCompression = BI_RGB.0;

        let stride = if bpp == 32 {
            width as usize * 4
        } else {
            (width as usize).div_ceil(32) * 4
        };
        let mut buffer = vec![0u8; stride * height as usize];

        let dc = GetDC(None);
        if dc.is_invalid() {
            return None;
        }
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height,
            Some(buffer.as_mut_ptr() as *mut c_void),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        if lines == 0 {
            return None;
        }
        Some(buffer)
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use std::path::Path;

    /// 非 Windows 平台先不给图标：前端会回落到首字母块
    pub fn icon_rgba(_path: &Path) -> Option<(u32, u32, Vec<u8>)> {
        None
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::platform;

    #[test]
    fn notepad_icon_has_alpha() {
        let path = std::path::Path::new("C:\\Windows\\System32\\notepad.exe");
        let (width, height, rgba) = platform::icon_rgba(path).expect("应能取到记事本图标");
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        assert!(width >= 32 && height >= 32, "尺寸异常：{width}x{height}");
        // 图标一定有透明区域，否则说明 alpha 全被写成了 255（老图标走掩码补 alpha 的分支没生效）
        let transparent = rgba.chunks_exact(4).filter(|px| px[3] == 0).count();
        // 64px 图标几乎全被抗锯齿覆盖，不能用「alpha == 255」判不透明，
        // 改用「明显不透明」（> 一半不透明度）作为有实心内容的判据
        let opaque = rgba.chunks_exact(4).filter(|px| px[3] > 128).count();
        let total = (width * height) as usize;
        assert!(
            transparent * 10 > total,
            "透明像素过少：{transparent}/{total}（{width}x{height}）"
        );
        assert!(opaque * 2 > total, "不透明像素过少：{opaque}/{total}");
    }
}
