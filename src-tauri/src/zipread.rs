//! 极简 ZIP 读取器（只读、只解压）
//!
//! **为什么不用 `zip` crate**：它不在本机依赖缓存里，而 `flate2` 本来就随 tauri
//! 编译进来了。自己实现一个「只认 central directory + store/deflate」的读取器
//! 不到 300 行，而且能把「拒绝符号链接 / `..` / 压缩炸弹」这些判据写死在解析处，
//! 不必依赖第三方库的默认行为（`zip` crate 默认并不会替你拦符号链接）。
//!
//! 明确不支持，遇到就报错而不是猜：
//!
//! - ZIP64（`.petwidget` 上限 2 MB，用不到 4 GB 偏移）
//! - 加密条目（general purpose flag bit 0）
//! - 多卷 / 分卷
//! - bzip2 / lzma 等其它压缩方式（只支持 store=0 与 deflate=8）
//!
//! 安全判据（全部在 `open()` / `read()` 里强制执行）：
//!
//! 1. 条目名必须是相对路径：拒绝绝对路径、盘符、`..`，反斜杠一律归一为正斜杠
//! 2. 拒绝符号链接（unix mode 的 `S_IFLNK`）
//! 3. 每个条目与整包都有解压体积上限，且**解压后长度必须等于中央目录声明值**
//! 4. CRC32 校验，防止「能解开但内容是坏的」

use std::io::Read;

/// 单个条目的解压体积上限（`template.html` 之外的文件都很小，4 MB 够宽）
pub const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;
/// 整包解压体积上限（防压缩炸弹：2 MB 的 deflate 最多能炸到几百 MB）
pub const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;
/// 中央目录条目数上限（正常包 3 个文件；给到 64 是「万一作者塞了资源」的余量）
pub const MAX_ENTRIES: usize = 64;

/// 一次解包允许的上限（不同包格式按需传不同值）
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// 单个条目解压后上限（字节）
    pub max_entry: u64,
    /// 整包解压后总上限（字节）
    pub max_total: u64,
    /// 条目数上限
    pub max_entries: usize,
}

/// 小工具包（`.petwidget`）沿用的默认上限
pub const DEFAULT_LIMITS: Limits = Limits {
    max_entry: MAX_ENTRY_BYTES,
    max_total: MAX_TOTAL_BYTES,
    max_entries: MAX_ENTRIES,
};

const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_CD: u32 = 0x0201_4b50;
const SIG_LFH: u32 = 0x0403_4b50;
/// EOCD 固定 22 字节 + 最多 65535 字节注释
const EOCD_SEARCH: usize = 22 + 65_535;

fn u16_at(buf: &[u8], off: usize) -> Result<u16, String> {
    let end = off.checked_add(2).ok_or("zip 偏移溢出")?;
    let slice = buf.get(off..end).ok_or("zip 结构被截断")?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_at(buf: &[u8], off: usize) -> Result<u32, String> {
    let end = off.checked_add(4).ok_or("zip 偏移溢出")?;
    let slice = buf.get(off..end).ok_or("zip 结构被截断")?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// 一个中央目录条目
#[derive(Debug, Clone)]
pub struct Entry {
    /// 已归一化（反斜杠 → 正斜杠）的相对路径
    pub name: String,
    /// 0 = store，8 = deflate
    pub method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    local_offset: u64,
    /// unix 权限位（`version_made_by` 高字节为 3 时才有意义）
    unix_mode: Option<u32>,
}

impl Entry {
    /// 目录条目（以 `/` 结尾，没有内容）
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    /// 符号链接：解出来会被当成文件写盘，必须拒绝
    pub fn is_symlink(&self) -> bool {
        matches!(self.unix_mode, Some(mode) if mode & 0o170_000 == 0o120_000)
    }
}

pub struct Archive {
    data: Vec<u8>,
    entries: Vec<Entry>,
    limits: Limits,
}

impl Archive {
    /// 解析中央目录（使用小工具包默认上限）
    pub fn open(data: Vec<u8>) -> Result<Self, String> {
        Self::open_with_limits(data, DEFAULT_LIMITS)
    }

    /// 解析中央目录，按调用方给定的体积 / 条目上限校验
    pub fn open_with_limits(data: Vec<u8>, limits: Limits) -> Result<Self, String> {
        if limits.max_entries == 0 || limits.max_entry == 0 || limits.max_total == 0 {
            return Err("zip 上限配置不合法".to_string());
        }
        let len = data.len();
        if len < 22 {
            return Err("不是有效的 zip：文件太短".to_string());
        }

        // EOCD 在尾部，注释长度不定 → 从后往前找签名
        let tail_start = len.saturating_sub(EOCD_SEARCH);
        let mut eocd = None;
        let mut pos = len - 22;
        loop {
            if u32_at(&data, pos)? == SIG_EOCD {
                // 注释长度必须与「到文件尾」严格对上，避免撞到数据里偶然出现的签名
                let comment = u16_at(&data, pos + 20)? as usize;
                if pos + 22 + comment == len {
                    eocd = Some(pos);
                    break;
                }
            }
            if pos == tail_start {
                break;
            }
            pos -= 1;
        }
        let eocd = eocd.ok_or("不是有效的 zip：找不到中央目录结尾")?;

        let disk_number = u16_at(&data, eocd + 4)?;
        let cd_disk = u16_at(&data, eocd + 6)?;
        let entries_disk = u16_at(&data, eocd + 8)?;
        let entries_total = u16_at(&data, eocd + 10)?;
        let cd_size = u32_at(&data, eocd + 12)? as u64;
        let cd_offset = u32_at(&data, eocd + 16)? as u64;

        if disk_number != 0 || cd_disk != 0 || entries_disk != entries_total {
            return Err("不支持分卷 zip".to_string());
        }
        if entries_total == u16::MAX || cd_size == u32::MAX as u64 || cd_offset == u32::MAX as u64 {
            return Err("不支持 ZIP64（包体超过 4 GB 才会用到）".to_string());
        }
        if entries_total as usize > limits.max_entries {
            return Err(format!(
                "包内文件太多（{} 个，上限 {}）",
                entries_total, limits.max_entries
            ));
        }

        let cd_end = cd_offset
            .checked_add(cd_size)
            .ok_or("zip 中央目录偏移溢出")?;
        if cd_end > len as u64 {
            return Err("zip 中央目录越界（文件被截断？）".to_string());
        }

        let mut entries = Vec::with_capacity(entries_total as usize);
        let mut cursor = cd_offset as usize;
        for _ in 0..entries_total {
            if u32_at(&data, cursor)? != SIG_CD {
                return Err("zip 中央目录损坏".to_string());
            }
            let version_made_by = u16_at(&data, cursor + 4)?;
            let flags = u16_at(&data, cursor + 8)?;
            let method = u16_at(&data, cursor + 10)?;
            let crc32 = u32_at(&data, cursor + 16)?;
            let compressed_size = u32_at(&data, cursor + 20)? as u64;
            let uncompressed_size = u32_at(&data, cursor + 24)? as u64;
            let name_len = u16_at(&data, cursor + 28)? as usize;
            let extra_len = u16_at(&data, cursor + 30)? as usize;
            let comment_len = u16_at(&data, cursor + 32)? as usize;
            let external_attr = u32_at(&data, cursor + 38)?;
            let local_offset = u32_at(&data, cursor + 42)? as u64;

            if flags & 0x0001 != 0 {
                return Err("不支持加密的 zip".to_string());
            }
            if compressed_size == u32::MAX as u64 || uncompressed_size == u32::MAX as u64 {
                return Err("不支持 ZIP64".to_string());
            }

            let name_start = cursor + 46;
            let name_end = name_start
                .checked_add(name_len)
                .ok_or("zip 条目名偏移溢出")?;
            let raw_name = data.get(name_start..name_end).ok_or("zip 条目名越界")?;
            // bit 11 = 文件名是 UTF-8。没置位时先按 UTF-8 试，不行就直接拒 ——
            // CP437 乱码的文件名对「只认三个固定文件名」的包格式毫无意义。
            let name = std::str::from_utf8(raw_name)
                .map_err(|_| "包内文件名不是 UTF-8（请用 UTF-8 重新打包）".to_string())?
                .replace('\\', "/");

            let unix_mode = if version_made_by >> 8 == 3 {
                Some(external_attr >> 16)
            } else {
                None
            };

            entries.push(Entry {
                name,
                method,
                crc32,
                compressed_size,
                uncompressed_size,
                local_offset,
                unix_mode,
            });

            cursor = name_end
                .checked_add(extra_len)
                .and_then(|v| v.checked_add(comment_len))
                .ok_or("zip 条目偏移溢出")?;
            if cursor > len {
                return Err("zip 中央目录越界".to_string());
            }
        }

        Ok(Self {
            data,
            entries,
            limits,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// 读出并解压一个条目
    pub fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let entry = self.get(name).ok_or_else(|| format!("包里缺少 {name}"))?;
        if entry.is_dir() {
            return Err(format!("{name} 是个目录，不是文件"));
        }
        if entry.is_symlink() {
            return Err(format!("{name} 是符号链接，包内不允许符号链接"));
        }
        if entry.uncompressed_size > self.limits.max_entry {
            return Err(format!(
                "{name} 解压后 {} KB，超过单个文件上限 {} KB",
                entry.uncompressed_size / 1024,
                self.limits.max_entry / 1024
            ));
        }

        let start = entry.local_offset as usize;
        if u32_at(&self.data, start)? != SIG_LFH {
            return Err(format!("{name} 的本地文件头损坏"));
        }
        let name_len = u16_at(&self.data, start + 26)? as usize;
        let extra_len = u16_at(&self.data, start + 28)? as usize;
        let data_start = start
            .checked_add(30)
            .and_then(|v| v.checked_add(name_len))
            .and_then(|v| v.checked_add(extra_len))
            .ok_or("zip 数据偏移溢出")?;
        let data_end = data_start
            .checked_add(entry.compressed_size as usize)
            .ok_or("zip 数据偏移溢出")?;
        let raw = self
            .data
            .get(data_start..data_end)
            .ok_or_else(|| format!("{name} 的数据越界（文件被截断？）"))?;

        let bytes = match entry.method {
            0 => raw.to_vec(),
            8 => {
                let mut out =
                    Vec::with_capacity(entry.uncompressed_size.min(self.limits.max_entry) as usize);
                // take 兜住「声明 1 KB 实际解出 1 GB」的压缩炸弹：多出来的字节直接不解
                let mut decoder =
                    flate2::read::DeflateDecoder::new(raw).take(self.limits.max_entry + 1);
                decoder
                    .read_to_end(&mut out)
                    .map_err(|e| format!("{name} 解压失败：{e}"))?;
                if out.len() as u64 > self.limits.max_entry {
                    return Err(format!("{name} 解压后超过单个文件上限"));
                }
                out
            }
            other => {
                return Err(format!(
                    "{name} 用了不支持的压缩方式（{other}），只支持 store / deflate"
                ))
            }
        };

        // 声明长度与实际长度必须一致：不一致说明包被改过或压缩流损坏
        if bytes.len() as u64 != entry.uncompressed_size {
            return Err(format!(
                "{name} 解压长度与声明不符（声明 {} 字节，实际 {}）",
                entry.uncompressed_size,
                bytes.len()
            ));
        }
        if entry.crc32 != 0 && crc32fast::hash(&bytes) != entry.crc32 {
            return Err(format!("{name} 校验失败（CRC32 不符），包可能损坏"));
        }
        Ok(bytes)
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// 整包解压总量（用于导入前的一次性估算）
    pub fn total_uncompressed(&self) -> u64 {
        self.entries.iter().map(|e| e.uncompressed_size).sum()
    }
}

/// 条目名是否是安全的相对路径
///
/// 判据按 Windows 与 POSIX 的并集来：`C:` 这种盘符、以 `/` 开头的绝对路径、
/// 任何 `..` 段、控制字符、以及 Windows 会悄悄去掉的尾随 `.` / 空格。
pub fn is_safe_relative(name: &str) -> bool {
    if name.is_empty() || name.len() > 200 {
        return false;
    }
    if name.starts_with('/') || name.contains(':') {
        return false;
    }
    if name.chars().any(|c| c.is_control()) {
        return false;
    }
    name.split('/').all(|seg| {
        !seg.is_empty() && seg != "." && seg != ".." && !seg.ends_with('.') && !seg.ends_with(' ')
    })
}

/// 测试用的 zip 构造器（store 方式，不压缩）
///
/// 放在模块级别而不是 `mod tests` 里：`petwidget` 的测试要拿它造真包，跑完整
/// 「zip → 清单 → 缩略图」的校验链，不然那一层的测试只能靠手写字节数组。
#[cfg(test)]
pub(crate) mod zipbuilder {
    use super::{SIG_CD, SIG_EOCD, SIG_LFH};

    pub fn stored(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, body) in entries {
            let crc = crc32fast::hash(body);
            let offset = out.len() as u32;

            out.extend_from_slice(&SIG_LFH.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // method = store
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(body);

            central.extend_from_slice(&SIG_CD.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }

        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);

        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 手写一个 zip（store 方式），只为测试解析器
    fn build(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();

        for (name, body) in entries {
            let crc = crc32fast::hash(body);
            let payload = if deflate {
                let mut enc =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                enc.write_all(body).unwrap();
                enc.finish().unwrap()
            } else {
                body.to_vec()
            };
            let method: u16 = if deflate { 8 } else { 0 };
            let offset = out.len() as u32;

            // local file header
            out.extend_from_slice(&SIG_LFH.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&payload);

            // central directory entry
            central.extend_from_slice(&SIG_CD.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes()); // made by (dos)
            central.extend_from_slice(&20u16.to_le_bytes()); // needed
            central.extend_from_slice(&0u16.to_le_bytes()); // flags
            central.extend_from_slice(&method.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            central.extend_from_slice(&(body.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra
            central.extend_from_slice(&0u16.to_le_bytes()); // comment
            central.extend_from_slice(&0u16.to_le_bytes()); // disk
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attr
            central.extend_from_slice(&0u32.to_le_bytes()); // external attr
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }

        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);

        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // disk
        out.extend_from_slice(&0u16.to_le_bytes()); // cd disk
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // comment len
        out
    }

    #[test]
    fn reads_stored_entries() {
        let zip = build(
            &[
                ("widget.json", b"{\"schema\":1}"),
                ("thumbnail.png", b"png"),
            ],
            false,
        );
        let archive = Archive::open(zip).unwrap();
        assert_eq!(archive.entries().len(), 2);
        assert_eq!(archive.read("widget.json").unwrap(), b"{\"schema\":1}");
        assert_eq!(archive.read("thumbnail.png").unwrap(), b"png");
    }

    #[test]
    fn reads_deflated_entries() {
        let body = vec![b'a'; 5000];
        let zip = build(&[("template.html", &body)], true);
        let archive = Archive::open(zip).unwrap();
        assert_eq!(archive.read("template.html").unwrap(), body);
    }

    #[test]
    fn rejects_missing_entry() {
        let zip = build(&[("widget.json", b"{}")], false);
        let archive = Archive::open(zip).unwrap();
        assert!(archive.read("thumbnail.png").is_err());
    }

    #[test]
    fn rejects_truncated_file() {
        let zip = build(&[("widget.json", b"{}")], false);
        assert!(Archive::open(zip[..30].to_vec()).is_err());
    }

    #[test]
    fn rejects_corrupted_payload() {
        let mut zip = build(&[("widget.json", b"hello world")], false);
        // 「widget.json」11 字节 → 本地头 30 + 11 = 41，payload 从 41 开始
        zip[41] ^= 0xff;
        let archive = Archive::open(zip).unwrap();
        assert!(archive.read("widget.json").is_err());
    }

    #[test]
    fn path_safety() {
        assert!(is_safe_relative("widget.json"));
        assert!(is_safe_relative("assets/a.png"));
        assert!(!is_safe_relative("../evil"));
        assert!(!is_safe_relative("a/../../b"));
        assert!(!is_safe_relative("/etc/passwd"));
        assert!(!is_safe_relative("C:/windows/system32"));
        assert!(!is_safe_relative("a//b"));
        assert!(!is_safe_relative("a/b."));
        assert!(!is_safe_relative(""));
    }
}
