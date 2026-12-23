//! API Key 安全存储（Windows DPAPI）
//!
//! 设计口径（docs/05-AI-LAYER.md §5）：**API Key 不写配置文件、不进日志、不进导出包**，
//! 只存在当前 Windows 用户下可解密的密文里。
//!
//! 为什么不用 `keyring` crate：它不在本机离线依赖缓存里（`cargo --offline` 装不上），
//! 而底层就是 Win32 的 `CryptProtectData` / `CryptUnprotectData`（DPAPI）——
//! 与 Windows 凭据管理器同一套用户态保护，且不用联网/额外服务。等有网络时若要换成
//! 系统凭据管理器，只需替换本文件的 `seal` / `open` 两个函数，命令层与调用方不变。
//!
//! 落盘位置：`<数据目录>/secrets/<name>.dpapi`，二进制密文；附加固定熵值绑定本应用。
//! 名称只允许 `[a-z0-9_-]{1,32}`：既防路径穿越，也让文件名可预测。
//! 明文**不**通过命令导出给前端：前端只负责「写入 / 是否存在 / 删除」，
//! 将来真正用 key 发起请求的 Rust 侧（`netstream` 代理）调 [`load`] 读取。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, Runtime};

/// 目录名
const DIR: &str = "secrets";
/// 附加熵：把密文绑定到本应用用途，别的程序即使同一用户也不能直接拿去解
const ENTROPY: &[u8] = b"DesktopPet.secrets.v1";

/// 校验存储名
pub fn validate_name(name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err("密钥名不合法（只允许小写字母、数字、下划线和连字符，最长 32 位）".to_string())
    }
}

fn secrets_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let data = crate::paths::app_data_dir(app)?;
    Ok(data.join(DIR))
}

fn secret_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.dpapi"))
}

/// 写入（覆盖）一个密钥。值两端空白会被去掉；空值视为删除而不是存一串空格。
pub fn store(dir: &Path, name: &str, value: &str) -> Result<(), String> {
    validate_name(name)?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("密钥内容不能为空".to_string());
    }
    fs::create_dir_all(dir).map_err(|e| format!("创建密钥目录失败: {e}"))?;
    let sealed = seal(trimmed.as_bytes())?;
    let target = secret_path(dir, name);
    // 先写临时文件再原子替换：写到一半断电也不会留下半截密文
    let tmp = dir.join(format!("{name}.tmp"));
    fs::write(&tmp, &sealed).map_err(|e| format!("写入密钥失败: {e}"))?;
    fs::rename(&tmp, &target).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存密钥失败: {e}")
    })
}

/// 读取并解密密钥（不存在返回 `Ok(None)`）
///
/// 不暴露成命令（明文不下发前端）；由 Rust 侧 `netstream` 注入鉴权头时调用。
pub fn load(dir: &Path, name: &str) -> Result<Option<String>, String> {
    validate_name(name)?;
    let path = secret_path(dir, name);
    let sealed = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("读取密钥失败: {err}")),
    };
    let plain = open(&sealed)?;
    String::from_utf8(plain)
        .map(Some)
        .map_err(|_| "密钥内容损坏（不是合法文本）".to_string())
}

/// 密钥是否存在（不解密，只看密文文件）
pub fn exists(dir: &Path, name: &str) -> Result<bool, String> {
    validate_name(name)?;
    Ok(secret_path(dir, name).is_file())
}

/// 供 Rust 内部（netstream 等）按应用数据目录读取密钥
pub fn load_for_app<R: Runtime>(app: &AppHandle<R>, name: &str) -> Result<Option<String>, String> {
    let dir = secrets_dir(app)?;
    load(&dir, name)
}

/// 删除密钥，返回是否真的删掉了
pub fn remove(dir: &Path, name: &str) -> Result<bool, String> {
    validate_name(name)?;
    match fs::remove_file(secret_path(dir, name)) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(format!("删除密钥失败: {err}")),
    }
}

/// 命令层：写密钥
#[tauri::command]
pub fn secret_set<R: Runtime>(
    app: AppHandle<R>,
    name: String,
    value: String,
) -> Result<(), String> {
    let dir = secrets_dir(&app)?;
    store(&dir, &name, &value)?;
    // 只广播密钥名（不含明文）：聊天窗据此刷新「是否已配置」状态
    let _ = app.emit("secret:changed", &name);
    Ok(())
}

/// 命令层：密钥是否已保存（不返回明文）
#[tauri::command]
pub fn secret_has<R: Runtime>(app: AppHandle<R>, name: String) -> Result<bool, String> {
    let dir = secrets_dir(&app)?;
    exists(&dir, &name)
}

/// 命令层：删除密钥
#[tauri::command]
pub fn secret_delete<R: Runtime>(app: AppHandle<R>, name: String) -> Result<bool, String> {
    let dir = secrets_dir(&app)?;
    let removed = remove(&dir, &name)?;
    let _ = app.emit("secret:changed", &name);
    Ok(removed)
}

/* -------------------------------------------------------------------------- */
/* DPAPI                                                                      */
/* -------------------------------------------------------------------------- */

#[cfg(target_os = "windows")]
fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let input = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: 输入/熵都是本函数内有效的缓冲区；输出由系统分配，用完 LocalFree
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| format!("加密失败: {e}"))?;
    }
    let bytes = unsafe {
        let slice = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        slice
    };
    Ok(bytes)
}

#[cfg(target_os = "windows")]
fn open(sealed: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    if sealed.is_empty() {
        return Err("密文为空".to_string());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: sealed.len() as u32,
        pbData: sealed.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: 同上；密文被改动 / 换了用户机器会走到 Err 分支
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| format!("解密失败（换了 Windows 用户或密文损坏）: {e}"))?;
    }
    let bytes = unsafe {
        let slice = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut core::ffi::c_void)));
        slice
    };
    Ok(bytes)
}

#[cfg(not(target_os = "windows"))]
fn seal(_plain: &[u8]) -> Result<Vec<u8>, String> {
    Err("密钥安全存储目前只支持 Windows（DPAPI）".to_string())
}

#[cfg(not(target_os = "windows"))]
fn open(_sealed: &[u8]) -> Result<Vec<u8>, String> {
    Err("密钥安全存储目前只支持 Windows（DPAPI）".to_string())
}

#[cfg(test)]
mod tests {
    use super::{exists, load, remove, store, validate_name};
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "desktoppet-secret-{tag}-{}-{}",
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
    fn validates_secret_names() {
        assert!(validate_name("ai").is_ok());
        assert!(validate_name("provider-key_1").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("../evil").is_err());
        assert!(validate_name("Upper").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name(&"x".repeat(33)).is_err());
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn roundtrips_secret_through_dpapi() {
        let tmp = TempDir::new("roundtrip");
        store(&tmp.0, "ai", "  sk-test-123456  ").unwrap();
        assert!(exists(&tmp.0, "ai").unwrap());

        // 落盘的是密文，不能直接看到明文
        let raw = fs::read(tmp.0.join("ai.dpapi")).unwrap();
        assert!(
            !raw.windows(6).any(|w| w == b"sk-tes"),
            "密文里不能出现明文片段"
        );

        assert_eq!(
            load(&tmp.0, "ai").unwrap().as_deref(),
            Some("sk-test-123456")
        );
        assert_eq!(load(&tmp.0, "missing").unwrap(), None);
        assert!(remove(&tmp.0, "ai").unwrap());
        assert!(!remove(&tmp.0, "ai").unwrap());
        assert!(!exists(&tmp.0, "ai").unwrap());
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn rejects_tampered_ciphertext() {
        let tmp = TempDir::new("tamper");
        store(&tmp.0, "ai", "sk-test").unwrap();
        let mut raw = fs::read(tmp.0.join("ai.dpapi")).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xff;
        fs::write(tmp.0.join("ai.dpapi"), raw).unwrap();
        assert!(load(&tmp.0, "ai").is_err(), "被改过的密文必须解密失败");
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn rejects_empty_value() {
        let tmp = TempDir::new("empty");
        assert!(store(&tmp.0, "ai", "   ").is_err());
    }
}
