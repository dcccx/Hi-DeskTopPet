//! 皮肤库
//!
//! 「导入过哪些皮肤」是持久数据，放 SQLite `skins` 表。
//! 扫描（判定类型 / 版本 / 动画名）仍由 `skins.rs` 负责，本模块只做记录与查询。
//!
//! 为什么不在每次启动时扫描磁盘：用户可以把皮肤放在任意目录（甚至移动硬盘），
//! 启动扫描既慢又不可靠。导入时确认一次，之后按记录加载。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};

use crate::skins::{self, ActionSpec, SkinType};
use crate::store;

/// 一条皮肤记录
///
/// 对外用 camelCase（与前端一致）。早期 `RuntimeManifest` 还是 snake_case，
/// 那是历史包袱，别模仿。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkinRecord {
    pub id: String,
    pub name: String,
    pub skin_type: SkinType,
    /// 素材目录（绝对路径）
    pub dir: String,
    /// 入口文件，相对 dir
    pub entry: String,
    /// 素材声明的 Spine 版本，如 4.0.47
    pub spine_version: Option<String>,
    /// 需要的主版本（3 / 4），用于挑选运行时包
    pub expected_major: Option<u32>,
    pub animations: Vec<String>,
    /// 可播放的预设动作（跨渲染类型的统一列表，见 `skins::ActionSpec`）
    ///
    /// 与 `animations` 并存：后者是素材原名的原始清单，前者是「用户能点的那一份」，
    /// 带稳定 id 与循环标志。右键「动作」菜单与将来的工具 / AI 调用只读它。
    pub actions: Vec<crate::skins::ActionSpec>,
    /// Unix 毫秒
    pub added_at: i64,
    /// 序列帧的帧来源（序列文件清单 / 网格参数）。仅 frames 类型有值，
    /// 存 JSON 文本，读出即结构化：前端不需要再解析一层。
    pub frames: Option<crate::skins::FrameSpec>,
    /// 缩略图文件绝对路径。
    ///
    /// 不是每张皮肤都有：缩略图由**宠物窗口在真正加载成功后**截取（只有那时才知道
    /// 角色长什么样），所以从未启用过的皮肤没有缩略图。前端据此显示占位图。
    pub thumb_path: Option<String>,
    /// 由哪个扩展贡献（`contributes.skin`）；用户导入的皮肤为空
    pub extension_id: Option<String>,
}

/// 由目录路径生成稳定 id
///
/// 同一目录重复导入得到同一个 id（覆盖更新），不同目录即使同名也不冲突。
fn make_id(dir: &Path) -> String {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("skin")
        .to_lowercase();
    // 非 ASCII 目录名（中文、日文）会被整体替换成 '-'，需要回落到通用前缀，
    // 否则 id 会变成以 '-' 开头、看不出含义的串
    let raw: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = raw.trim_matches('-');
    let slug = if slug.is_empty() { "skin" } else { slug };

    let mut hasher = DefaultHasher::new();
    dir.to_string_lossy().to_lowercase().hash(&mut hasher);
    format!("{}-{:08x}", slug, hasher.finish() as u32)
}

/// 去掉 Windows 的 `\\?\`（verbatim）前缀
///
/// `std::fs::canonicalize` 在 Windows 上返回 verbatim 路径，形如 `\\?\E:\a\b`。
/// 直接拿它做 id 哈希与存储会带来两个问题：
///
/// 1. 同一个目录如果一次带前缀、一次不带，会被算成**两个不同的 id**，
///    重复导入就变成两条记录（实测踩到）；
/// 2. 界面上显示成一串反斜杠，用户看不懂。
///
/// 所以统一存普通路径；真正做文件操作时 Rust 自己会处理长短路径差异。
fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();

    // `\\?\UNC\server\share` → `\\server\share`
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 目录规范化：去掉 Windows `\\?\` 前缀，失败时保留原路径
fn canonical_dir(dir: &Path) -> PathBuf {
    strip_verbatim(&std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()))
}

/// 用一次扫描结果构造新记录（id 由调用方决定，便于迁移时保留旧 id）
fn record_from_scan(
    id: String,
    name: String,
    canonical: &Path,
    scan: skins::ScanResult,
    added_at: i64,
) -> SkinRecord {
    SkinRecord {
        id,
        name,
        skin_type: scan.skin_type,
        dir: canonical.to_string_lossy().to_string(),
        entry: scan.entry,
        spine_version: scan.spine_version.as_ref().map(|v| v.version.clone()),
        expected_major: scan.spine_version.as_ref().map(|v| v.major),
        animations: scan.animations,
        actions: scan.actions,
        frames: scan.frames,
        added_at,
        thumb_path: None,
        extension_id: None,
    }
}

/// 写入皮肤记录（同 id 覆盖元数据，保留 `thumb_path`）
fn write_record(record: &SkinRecord) -> Result<(), String> {
    let conn = store::lock()?;
    let animations = serde_json::to_string(&record.animations).unwrap_or_else(|_| "[]".into());
    let actions = serde_json::to_string(&record.actions).unwrap_or_else(|_| "[]".into());
    let frames = record
        .frames
        .as_ref()
        .and_then(|f| serde_json::to_string(f).ok());
    conn.execute(
        "INSERT INTO skins (id, name, skin_type, dir, entry, spine_version, expected_major, animations, actions, frames, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET
             name = excluded.name,
             skin_type = excluded.skin_type,
             dir = excluded.dir,
             entry = excluded.entry,
             spine_version = excluded.spine_version,
             expected_major = excluded.expected_major,
             animations = excluded.animations,
             actions = excluded.actions,
             frames = excluded.frames",
        params![
            record.id,
            record.name,
            record.skin_type.as_str(),
            record.dir,
            record.entry,
            record.spine_version,
            record.expected_major,
            animations,
            actions,
            frames,
            record.added_at,
        ],
    )
    .map_err(|e| format!("写入皮肤记录失败: {e}"))?;
    Ok(())
}

/// 导入皮肤：把所选目录里这份皮肤必需的素材复制到应用皮肤目录并登记
///
/// 目标目录：便携模式 `<应用目录>/pet_skin/<名称>`，非便携 `<appdata>/pet_skin/<名称>`。
///   - 只复制必需文件（骨架 / 图集 / 贴图 / Live2D 引用文件 / 媒体），保留相对路径
///   - `downgrade` 为真且 Spine 版本高于 3.8 时降级到 3.8.99（骨架 + 4.x 图集与贴图缩放）；
///     为假时原样导入（由用户在确认弹窗里决定）
///   - 同名旧记录（以前指向外部目录的）沿用原 id，宠物数据目录 `pets/<id>/` 不丢
///   - 先在暂存目录完成复制与降级，再替换目标目录；失败时原目录与旧记录不受影响
pub fn import<R: Runtime>(
    app: &AppHandle<R>,
    dir: &Path,
    downgrade: bool,
) -> Result<SkinRecord, String> {
    if !dir.is_dir() {
        return Err(format!("目录不存在: {}", dir.display()));
    }
    let canonical = canonical_dir(dir);
    let root = canonical_dir(&crate::paths::import_skins_root(app)?);

    // 选中 pet_skin 本身或它的上级目录时，复制目标会落在源目录内部，直接拒绝
    if canonical == root || root.starts_with(&canonical) {
        return Err("不能导入应用皮肤目录本身或包含它的上级目录，请直接选择某一份皮肤目录".into());
    }

    let scan = skins::scan_skin(&canonical)?;
    let base_name = crate::skin_import::sanitize_dir_name(
        canonical
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("skin"),
    );

    // 选中的就是 pet_skin 下已有的一级皮肤目录：原地登记 / 降级，不再复制
    if canonical.starts_with(&root) {
        if canonical.parent() != Some(root.as_path()) {
            return Err("pet_skin 下的皮肤只能是一级子目录，请直接选择某一份皮肤目录".into());
        }
        let records = list()?;
        let preserve = records
            .iter()
            .find(|r| canonical_eq(Path::new(&r.dir), &canonical))
            .or_else(|| {
                records
                    .iter()
                    .find(|r| r.name.eq_ignore_ascii_case(&base_name))
            })
            .cloned();
        let scan_after = prepare_spine_dir(app, &canonical, &scan, downgrade)?;
        return finalize_record(preserve.as_ref(), base_name, &canonical, scan_after);
    }

    // 目标目录名：同名目录没被其它记录占用时直接复用，否则加 -2 / -3 后缀
    let records = list()?;
    let (dest, preserve) = pick_dest(&root, &base_name, &records);
    let final_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&base_name)
        .to_string();

    let plan = crate::skin_import::required_files(&canonical, &scan)?;
    let stamp = now_ms();
    let staging = root.join(format!(".import-{}-{stamp}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("创建导入暂存目录失败：{e}"))?;

    let result = (|| -> Result<SkinRecord, String> {
        let bytes = crate::skin_import::copy_files(&plan, &staging)?;
        log::info!(
            "导入皮肤「{final_name}」：复制 {} 个文件（{:.1} KB）到暂存目录",
            plan.len(),
            bytes as f64 / 1024.0
        );

        let scan_after = prepare_spine_dir(app, &staging, &scan, downgrade)?;

        // 落盘：先备份旧目录，替换失败可还原；成功后删备份
        let backup = if dest.exists() {
            let backup = root.join(format!(".backup-{}-{stamp}", std::process::id()));
            let _ = std::fs::remove_dir_all(&backup);
            std::fs::rename(&dest, &backup)
                .map_err(|e| format!("备份旧皮肤目录失败（{}）：{e}", dest.display()))?;
            Some(backup)
        } else {
            None
        };
        if let Err(err) = std::fs::rename(&staging, &dest) {
            if let Some(backup) = &backup {
                let _ = std::fs::rename(backup, &dest);
            }
            return Err(format!("写入皮肤目录失败（{}）：{err}", dest.display()));
        }
        if let Some(backup) = &backup {
            if let Err(err) = std::fs::remove_dir_all(backup) {
                log::warn!("清理旧皮肤备份失败（{}）：{err}", backup.display());
            }
        }

        let dest_canonical = canonical_dir(&dest);
        finalize_record(
            preserve.as_ref(),
            final_name.clone(),
            &dest_canonical,
            scan_after,
        )
    })();

    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

/// 同名目录 / 同名记录的冲突处理
///
/// - 目录不存在：直接用它；若库里有同名旧记录（以前指向外部目录），沿用其 id
/// - 目录存在且就是这条皮肤（重复导入 / 同名旧记录换路径）：复用并覆盖
/// - 目录存在但与当前皮肤无关（遗留目录）或同时撞上另一条记录：换 `-2` 等后缀避开
fn pick_dest(
    root: &Path,
    base_name: &str,
    records: &[SkinRecord],
) -> (PathBuf, Option<SkinRecord>) {
    let mut suffix = 1u32;
    loop {
        let candidate_name = if suffix == 1 {
            base_name.to_string()
        } else {
            format!("{base_name}-{suffix}")
        };
        let candidate = root.join(&candidate_name);
        let candidate_c = canonical_dir(&candidate);
        let at_dest = records
            .iter()
            .find(|r| canonical_eq(Path::new(&r.dir), &candidate_c));
        let by_name = records
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(base_name));
        if !candidate.exists() {
            return (candidate, at_dest.or(by_name).cloned());
        }
        let conflict = match (at_dest, by_name) {
            (Some(a), Some(b)) if a.id != b.id => true,
            (Some(_), _) => false,
            (None, Some(_)) => false,
            (None, None) => true,
        };
        if !conflict {
            return (candidate, at_dest.or(by_name).cloned());
        }
        suffix += 1;
    }
}

/// Spine 素材高于 3.8 且允许降级时就地降级并重新扫描；其它类型 / 3.8 及以下 / 用户不降级时原样返回
fn prepare_spine_dir<R: Runtime>(
    app: &AppHandle<R>,
    dir: &Path,
    scan: &skins::ScanResult,
    downgrade: bool,
) -> Result<skins::ScanResult, String> {
    if !downgrade || scan.skin_type != SkinType::Spine {
        return Ok(scan.clone());
    }
    let Some(version) = scan.spine_version.as_ref() else {
        return Ok(scan.clone());
    };
    if !crate::spine_convert::needs_downgrade(&version.version) {
        return Ok(scan.clone());
    }
    let old = version.version.clone();
    crate::spine_convert::downgrade_if_needed(app, dir, &scan.entry, &old)?;
    let rescan = skins::scan_skin(dir)?;
    log::info!(
        "Spine 素材 {}：{old} 已降级为 {}",
        scan.entry,
        rescan
            .spine_version
            .as_ref()
            .map(|v| v.version.as_str())
            .unwrap_or(crate::spine_convert::TARGET_VERSION)
    );
    Ok(rescan)
}

/// 写入 / 更新皮肤记录（沿用旧记录的 id 与添加时间，保留已有缩略图）
fn finalize_record(
    preserve: Option<&SkinRecord>,
    name: String,
    canonical: &Path,
    scan: skins::ScanResult,
) -> Result<SkinRecord, String> {
    let id = preserve
        .map(|r| r.id.clone())
        .unwrap_or_else(|| make_id(canonical));
    let added_at = preserve.map(|r| r.added_at).unwrap_or_else(now_ms);
    let record = record_from_scan(id, name, canonical, scan, added_at);
    write_record(&record)?;
    // 回读拿到库里的真实缩略图路径（write_record 的 ON CONFLICT 刻意不碰 thumb_path）
    Ok(get(&record.id)?.unwrap_or(record))
}

fn canonical_eq(a: &Path, b: &Path) -> bool {
    canonical_dir(a)
        .to_string_lossy()
        .eq_ignore_ascii_case(&canonical_dir(b).to_string_lossy())
}

/// 便携固定皮肤目录 `<应用目录>/pet_skin` 的自动登记
///
/// 规则：
///   - 启动 / 刷新列表时扫描一级子目录；已在库且路径相同的跳过（不重复解析 Spine 大文件）
///   - 新目录只登记、不改素材：Spine 高于 3.8 也原样入库，是否降级由用户在导入弹窗里决定
///   - 与旧记录**同名但路径不同**的（整目录迁移后旧绝对路径失效，或用户把素材从别处搬进
///     `pet_skin`）沿用旧记录的 id 更新路径与扫描结果 —— 宠物数据目录 `pets/<皮肤 id>/`
///     随之继续可用，切到新位置不丢宠物
///   - 全新目录走普通 `import`，id 仍按路径哈希生成（`pet_skin` 下位置固定则 id 稳定）
pub fn sync_fixed_skins<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<usize, String> {
    let Some(root) = crate::paths::skins_root() else {
        return Ok(0);
    };
    std::fs::create_dir_all(&root)
        .map_err(|e| format!("创建固定皮肤目录失败（{}）：{e}", root.display()))?;
    allow_asset_dir(app, &root);
    rebase_thumb_paths(app)?;

    let mut records = list()?;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&root)
        .map_err(|e| format!("读取固定皮肤目录失败（{}）：{e}", root.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_dir())
        // 跳过导入暂存 / 备份等隐藏目录
        .filter(|path| {
            !path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
        })
        .collect();
    entries.sort();

    let mut changed = 0usize;
    for dir in entries {
        let canonical = canonical_dir(&dir);
        let canonical_text = canonical.to_string_lossy().to_string();
        if records
            .iter()
            .any(|record| record.dir.eq_ignore_ascii_case(&canonical_text))
        {
            continue;
        }
        let name = crate::skin_import::sanitize_dir_name(
            canonical
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("未命名皮肤"),
        );
        let scan = match skins::scan_skin(&canonical) {
            Ok(scan) => scan,
            Err(err) => {
                log::warn!("跳过固定皮肤目录 {}：{err}", canonical.display());
                continue;
            }
        };
        // 直接放进 pet_skin 的 4.x Spine 素材也按原样登记，不静默降级；
        // 想降级到 3.8.99 时在皮肤页对它点「导入皮肤」并同意降级即可（原地处理，不复制）
        let scan_after = scan;
        let existing = records
            .iter()
            .find(|record| record.name.eq_ignore_ascii_case(&name))
            .cloned();
        let record = match finalize_record(existing.as_ref(), name, &canonical, scan_after) {
            Ok(record) => record,
            Err(err) => {
                log::warn!("登记固定皮肤目录 {} 失败：{err}", canonical.display());
                continue;
            }
        };
        if let Some(idx) = records.iter().position(|r| r.id == record.id) {
            records[idx] = record.clone();
        } else {
            records.push(record.clone());
        }
        allow_asset_dir(app, Path::new(&record.dir));
        changed += 1;
    }
    Ok(changed)
}

/// 缩略图路径跟随当前应用数据目录
///
/// 便携目录被整体拷到新位置后，数据库里的旧绝对缩略图路径会失效；只要
/// `<当前 appdata>/thumbnails/<id>.png` 存在就改写成新路径（文件随目录一起拷走）。
fn rebase_thumb_paths<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<(), String> {
    let Ok(base) = crate::paths::app_data_dir(app) else {
        return Ok(());
    };
    let thumbs = base.join("thumbnails");
    let rows: Vec<(String, String)> = {
        let conn = store::lock()?;
        let mut stmt = conn
            .prepare("SELECT id, thumb_path FROM skins WHERE thumb_path IS NOT NULL")
            .map_err(|e| format!("读取缩略图路径失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| format!("读取缩略图路径失败: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("读取缩略图路径失败: {e}"))?
    };
    if rows.is_empty() {
        return Ok(());
    }
    let conn = store::lock()?;
    for (id, old) in rows {
        let candidate = thumbs.join(format!("{id}.png"));
        if !candidate.is_file() {
            continue;
        }
        let new_path = candidate.to_string_lossy().to_string();
        if old != new_path {
            conn.execute(
                "UPDATE skins SET thumb_path = ?2 WHERE id = ?1",
                params![id, new_path],
            )
            .map_err(|e| format!("更新缩略图路径失败: {e}"))?;
        }
    }
    Ok(())
}

/// 写入缩略图路径
pub fn set_thumb_path(id: &str, path: Option<&Path>) -> Result<(), String> {
    let conn = store::lock()?;
    conn.execute(
        "UPDATE skins SET thumb_path = ?2 WHERE id = ?1",
        params![id, path.map(|p| p.to_string_lossy().to_string())],
    )
    .map_err(|e| format!("写入缩略图失败: {e}"))?;
    Ok(())
}

/// 动作列表的补扫与修复
///
/// 两类记录要处理：
///
/// 1. **`actions` 为 NULL**：`actions` 是后加的列，老库升级后没扫过。
///    用 NULL 区分两种「空」——NULL = 从未扫描（要补），`[]` = 扫过确实没动作（不用补）。
/// 2. **动作 id 有重复**：2026-12-14 修掉的生成 bug —— 视频动作的 id 原本由文件名 slug 得来，
///    而 slug 会把中文整段抹成 `-`，118 段中文名素材里 113 段塌成同一个 `video:clip`。
///    菜单项 id 撞车，点哪一段都只播第一段。这类旧记录必须重扫一次才能修好。
///
/// 扫描放在后台线程跑：Spine 骨架 JSON 动辄几百 KB，不能让启动或右键卡在这一步。
/// 素材目录已被删除时也写 `[]`，避免每次启动都白试一次。
pub fn backfill_missing_actions() -> Result<usize, String> {
    let pending: Vec<(String, String, String)> = {
        let conn = store::lock()?;
        let mut stmt = conn
            .prepare("SELECT id, dir, skin_type, actions FROM skins")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|(_, _, _, actions)| needs_action_rescan(actions.as_deref()))
            .map(|(id, dir, stored_type, _)| (id, dir, stored_type))
            .collect()
    };

    let mut done = 0;
    for (id, dir, stored_type) in pending {
        let (actions, animations, frames) = match skins::scan_skin(Path::new(&dir)) {
            Ok(scan) if scan.skin_type.as_str() == stored_type => (
                serde_json::to_string(&scan.actions).unwrap_or_else(|_| "[]".into()),
                serde_json::to_string(&scan.animations).unwrap_or_else(|_| "[]".into()),
                scan.frames
                    .as_ref()
                    .and_then(|f| serde_json::to_string(f).ok()),
            ),
            Ok(scan) => {
                // 素材已被换成另一类内容：记录与磁盘已经对不上，这时候不该悄悄改记录，
                // 该由用户在设置页重新导入。写 `[]` 只是避免每次启动都白扫一遍。
                log::warn!(
                    "皮肤 {id} 的类型已变化（记录 {stored_type}，磁盘 {}），跳过动作补扫",
                    scan.skin_type.as_str()
                );
                ("[]".to_string(), "[]".to_string(), None)
            }
            Err(err) => {
                log::warn!("补扫动作失败（{id}）：{err}");
                ("[]".to_string(), "[]".to_string(), None)
            }
        };

        let conn = store::lock()?;
        let _ = conn.execute(
            "UPDATE skins SET animations = ?2, actions = ?3, frames = COALESCE(?4, frames) WHERE id = ?1",
            params![id, animations, actions, frames],
        );
        done += 1;
    }

    Ok(done)
}

/// 这条记录的动作列表需要重扫吗
///
/// - `None`（列是 NULL）→ 需要，从未扫过
/// - 解析失败 → 需要，存进去的东西已经不是动作列表了
/// - id 有重复 → 需要，是 slug 撞车时代的旧数据
fn needs_action_rescan(actions: Option<&str>) -> bool {
    let Some(raw) = actions else { return true };
    let Ok(list) = serde_json::from_str::<Vec<ActionSpec>>(raw) else {
        return true;
    };
    let mut seen = std::collections::HashSet::with_capacity(list.len());
    list.iter().any(|action| !seen.insert(action.id.as_str()))
}

/// 列出所有已导入皮肤（新导入的在前）
pub fn list() -> Result<Vec<SkinRecord>, String> {
    // 先查表并**释放数据库锁**，再去读扩展贡献：`extension_skins()` 内部会再次 `store::lock()`，
    // 如果连接守卫还活着会自死锁（启动时 allow_all_asset_dirs → list 会卡死整个 setup）。
    let mut out = {
        let conn = store::lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, skin_type, dir, entry, spine_version, expected_major, animations, added_at, thumb_path, frames, actions
                 FROM skins ORDER BY added_at DESC",
            )
            .map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map([], |row| {
                let type_raw: String = row.get(2)?;
                let animations: String = row.get(7)?;
                let frames: Option<String> = row.get(10)?;
                let actions: Option<String> = row.get(11)?;
                Ok(SkinRecord {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    skin_type: SkinType::parse(&type_raw).unwrap_or(SkinType::Static),
                    dir: row.get(3)?,
                    entry: row.get(4)?,
                    spine_version: row.get(5)?,
                    expected_major: row.get(6)?,
                    animations: serde_json::from_str(&animations).unwrap_or_default(),
                    actions: actions
                        .and_then(|a| serde_json::from_str(&a).ok())
                        .unwrap_or_default(),
                    frames: frames.and_then(|f| serde_json::from_str(&f).ok()),
                    added_at: row.get(8)?,
                    thumb_path: row.get(9)?,
                    extension_id: None,
                })
            })
            .map_err(|e| e.to_string())?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };
    out.extend(extension_skins());
    Ok(out)
}

/// 扩展贡献的皮肤（`contributes.skin`）：动态读取，不写入 `skins` 表
///
/// 覆盖 / 禁用 / 卸载扩展后列表立即反映，不需要迁移旧数据。
fn extension_skins() -> Vec<SkinRecord> {
    crate::extensions::enabled_general()
        .into_iter()
        .filter_map(|(manifest, dir, installed_at)| {
            skin_from_extension(&manifest, &dir, installed_at)
        })
        .collect()
}

/// 把一条扩展皮肤贡献转成 `SkinRecord`（纯函数，便于单测）
fn skin_from_extension(
    manifest: &crate::extensions::Manifest,
    dir: &Path,
    installed_at: i64,
) -> Option<SkinRecord> {
    let contrib = manifest.contributes.skin.as_ref()?;
    let skin_type = SkinType::parse(&contrib.renderer).unwrap_or(SkinType::Static);
    // 扫描结果只用作补充（动画 / 动作 / Spine 版本）；入口以 manifest 声明为准
    let scan = skins::scan_skin(dir).ok();
    let thumb = contrib
        .thumbnail
        .as_deref()
        .map(|rel| dir.join(rel))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned());
    Some(SkinRecord {
        id: extension_skin_id(&manifest.id),
        name: manifest.name.clone(),
        skin_type,
        dir: dir.to_string_lossy().into_owned(),
        entry: contrib.entry.clone(),
        spine_version: scan
            .as_ref()
            .and_then(|s| s.spine_version.clone())
            .map(|v| v.version),
        expected_major: scan
            .as_ref()
            .and_then(|s| s.spine_version.as_ref().map(|v| v.major)),
        animations: scan
            .as_ref()
            .map(|s| s.animations.clone())
            .unwrap_or_default(),
        actions: scan
            .as_ref()
            .map(|s| s.actions.clone())
            .filter(|a| !a.is_empty())
            .unwrap_or_default(),
        frames: scan.and_then(|s| s.frames),
        added_at: installed_at * 1000,
        thumb_path: thumb,
        extension_id: Some(manifest.id.clone()),
    })
}

/// 扩展皮肤在皮肤库里的 id
pub fn extension_skin_id(extension_id: &str) -> String {
    format!("ext:{extension_id}")
}

fn is_extension_skin(id: &str) -> bool {
    id.starts_with("ext:")
}

/// 取单条记录
pub fn get(id: &str) -> Result<Option<SkinRecord>, String> {
    Ok(list()?.into_iter().find(|s| s.id == id))
}

/// 把皮肤目录加入 asset 协议白名单
///
/// 素材可以放在任意目录（甚至移动硬盘），但 asset 协议默认只放行 tauri.conf.json
/// 里 `assetProtocol.scope` 列出的路径。每次导入 / 每次启动都要重新授权 ——
/// 这个 scope 只存在于内存，不落盘。
///
/// 只放行「用户明确导入过的目录」，比把 scope 开成 `**` 安全得多。
pub fn allow_asset_dir<R: tauri::Runtime>(app: &tauri::AppHandle<R>, dir: &Path) {
    use tauri::Manager;
    if let Err(err) = app.asset_protocol_scope().allow_directory(dir, true) {
        log::warn!("放行素材目录失败 {}: {err}", dir.display());
    }
}

/// 启动时把所有已导入的皮肤目录重新放行
pub fn allow_all_asset_dirs<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    match list() {
        Ok(records) => {
            for record in records {
                allow_asset_dir(app, Path::new(&record.dir));
            }
        }
        Err(err) => log::warn!("读取皮肤列表失败: {err}"),
    }
}

/// 从库中移除
///
/// 扩展贡献的皮肤不落 `skins` 表，生命周期跟随扩展（禁用 / 卸载时消失）。
/// 导入时复制到 `pet_skin` 的副本（记录目录是皮肤根的一级子目录）随记录一起删除，
/// 否则下次自动同步会立刻把它重新登记回来；外部路径的旧记录仍只删记录、不动文件。
pub fn remove<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    if is_extension_skin(id) {
        return Err("扩展提供的皮肤由扩展管理，请到「设置 → 扩展」禁用或卸载该扩展".to_string());
    }
    let record = get(id)?;
    if let Some(record) = &record {
        if let Ok(root) = crate::paths::import_skins_root(app) {
            let root_c = canonical_dir(&root);
            let dir = PathBuf::from(&record.dir);
            let dir_c = canonical_dir(&dir);
            if dir_c.parent() == Some(root_c.as_path()) && dir_c != root_c && dir_c.exists() {
                std::fs::remove_dir_all(&dir_c)
                    .map_err(|e| format!("删除 pet_skin 副本失败（{}）：{e}", dir_c.display()))?;
            }
        }
    }
    let conn = store::lock()?;
    conn.execute("DELETE FROM skins WHERE id = ?1", [id])
        .map_err(|e| format!("删除皮肤记录失败: {e}"))?;
    Ok(())
}

/// 定位随包内置的默认宠物素材目录
///
/// 兼容两种资源布局：打包后 `$RESOURCE/builtin-pet`，开发期 `src-tauri/resources/builtin-pet`
/// （`tauri.conf.json` 的 `bundle.resources` 用数组形式保留相对路径，打包后也正是后者）。
fn resolve_builtin_pet_dir(resource_dir: &Path) -> Option<PathBuf> {
    [
        resource_dir.join("resources").join("builtin-pet"),
        resource_dir.join("builtin-pet"),
    ]
    .into_iter()
    .find(|p| p.is_dir())
}

/// 首次启动引导：随包内置原创默认宠物「小星团」
///
/// 只在「从未引导过」且「皮肤库为空」时执行一次：
///   - 把内置素材按普通皮肤导入流程复制进应用皮肤目录并登记，设为当前皮肤，
///     使首次启动即可见到一只宠物（`PetWindow` 的 `doLoadSkin` 读取当前皮肤）
///   - 写 `builtin_pet_seeded` 标记：用户之后删光皮肤也不会被反复装回；
///     已有皮肤的老用户只落标记、不改动其选择
///
/// 资源缺失或导入失败只返回错误由启动流程告警，不阻断应用启动。
pub fn ensure_default_pet<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    const SEED_KEY: &str = "builtin_pet_seeded";
    if store::kv_get(SEED_KEY)
        .map_err(|e| format!("读取首次引导标记失败：{e}"))?
        .is_some()
    {
        return Ok(());
    }
    if !list()?.is_empty() {
        store::kv_set(SEED_KEY, "1").map_err(|e| format!("写入首次引导标记失败：{e}"))?;
        return Ok(());
    }

    let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| format!("取应用资源目录失败：{e}"))?;
    let src = resolve_builtin_pet_dir(&resource_dir)
        .ok_or_else(|| format!("内置默认宠物资源不存在：{}", resource_dir.display()))?;

    let mut record = import(app, &src, false)?;
    record.name = "小星团".to_string();
    write_record(&record)?;
    allow_asset_dir(app, Path::new(&record.dir));
    crate::commands::config::patch_and_emit(app, serde_json::json!({ "currentSkin": record.id }))?;
    store::kv_set(SEED_KEY, "1").map_err(|e| format!("写入首次引导标记失败：{e}"))?;
    log::info!(
        "首次启动：已启用内置默认宠物「{}」({})",
        record.name,
        record.id
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{make_id, needs_action_rescan, resolve_builtin_pet_dir, strip_verbatim};

    #[test]
    fn resolve_builtin_pet_dir_accepts_both_layouts() {
        let base = std::env::temp_dir().join(format!(
            "dp-builtin-pet-layout-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let prod = base.join("prod");
        let dev = base.join("dev");
        std::fs::create_dir_all(prod.join("builtin-pet")).unwrap();
        std::fs::create_dir_all(dev.join("resources").join("builtin-pet")).unwrap();
        assert_eq!(
            resolve_builtin_pet_dir(&prod),
            Some(prod.join("builtin-pet"))
        );
        assert_eq!(
            resolve_builtin_pet_dir(&dev),
            Some(dev.join("resources").join("builtin-pet"))
        );
        assert_eq!(resolve_builtin_pet_dir(&base.join("none")), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn verbatim_prefix_does_not_change_path() {
        let plain = std::path::PathBuf::from(r"E:\pets\a");
        assert_eq!(
            strip_verbatim(std::path::Path::new(r"\\?\E:\pets\a")),
            plain
        );
        // 本身不带前缀时原样返回
        assert_eq!(strip_verbatim(&plain), plain);
    }

    #[test]
    fn verbatim_unc_becomes_normal_unc() {
        assert_eq!(
            strip_verbatim(std::path::Path::new(r"\\?\UNC\host\share\a")),
            std::path::PathBuf::from(r"\\host\share\a")
        );
    }

    #[test]
    fn same_dir_gives_same_id() {
        let a = make_id(std::path::Path::new("D:/pets/demo"));
        let b = make_id(std::path::Path::new("D:/pets/demo"));
        assert_eq!(a, b);
    }

    /// 回归：`canonicalize` 带不带 verbatim 前缀，必须落到同一个 id，
    /// 否则同一目录会被导入成两条记录。
    #[test]
    fn verbatim_and_plain_dir_share_id() {
        let plain = std::path::Path::new(r"E:\pets\demo");
        let verbatim = std::path::Path::new(r"\\?\E:\pets\demo");
        assert_eq!(make_id(&strip_verbatim(verbatim)), make_id(plain));
    }

    #[test]
    fn id_is_ascii_and_prefixed_by_folder() {
        let id = make_id(std::path::Path::new("D:/素材/示例"));
        assert!(
            id.starts_with("skin-") || id.starts_with("---"),
            "id = {id}"
        );
        assert!(id.is_ascii(), "id 必须可安全用作字符串键: {id}");
    }

    #[test]
    fn different_dirs_differ() {
        let a = make_id(std::path::Path::new("D:/a/demo"));
        let b = make_id(std::path::Path::new("D:/b/demo"));
        assert_ne!(a, b);
    }

    #[test]
    fn null_actions_need_rescan() {
        assert!(needs_action_rescan(None), "从没扫过的记录要补");
    }

    #[test]
    fn empty_action_list_is_fine() {
        assert!(
            !needs_action_rescan(Some("[]")),
            "扫过但确实没动作，不该反复扫"
        );
    }

    #[test]
    fn duplicate_ids_need_rescan() {
        // 这就是 slug 撞车时代留下的形状：两段中文名视频都叫 video:clip
        let raw = r#"[
            {"id":"video:clip","label":"三球抛接","kind":"video"},
            {"id":"video:clip","label":"下五子棋","kind":"video"}
        ]"#;
        assert!(needs_action_rescan(Some(raw)));
    }

    #[test]
    fn unique_ids_do_not_need_rescan() {
        let raw = r#"[
            {"id":"video:三球抛接.webm","label":"三球抛接","kind":"video"},
            {"id":"video:下五子棋.webm","label":"下五子棋","kind":"video"}
        ]"#;
        assert!(!needs_action_rescan(Some(raw)));
    }

    #[test]
    fn garbage_needs_rescan() {
        assert!(needs_action_rescan(Some("not json")));
    }

    #[test]
    fn extension_skin_uses_manifest_contribution() {
        let manifest: crate::extensions::Manifest = serde_json::from_str(
            r#"{
                "schemaVersion": 1,
                "id": "com.example.skinpack",
                "name": "示例皮肤包",
                "version": "1.0.0",
                "type": "skin",
                "requires": { "desktoppet": ">=0.1.0", "api": 1 },
                "contributes": {
                    "skin": {
                        "renderer": "video",
                        "entry": "assets/demo.webm",
                        "thumbnail": "assets/thumb.png"
                    }
                }
            }"#,
        )
        .expect("manifest 应可解析");
        let dir = std::env::temp_dir().join("dp-test-missing-skin-dir");
        let record = super::skin_from_extension(&manifest, &dir, 1700000000)
            .expect("有 contributes.skin 就应产出记录");
        assert_eq!(record.id, "ext:com.example.skinpack");
        assert_eq!(record.extension_id.as_deref(), Some("com.example.skinpack"));
        assert_eq!(record.name, "示例皮肤包");
        assert_eq!(record.skin_type, crate::skins::SkinType::Video);
        assert_eq!(record.entry, "assets/demo.webm");
        // 目录不存在时缩略图不返回、扫描结果为空但记录仍有效
        assert!(record.thumb_path.is_none());
        assert!(record.animations.is_empty());
        assert_eq!(record.added_at, 1_700_000_000_000);
        assert_eq!(super::extension_skin_id("a.b"), "ext:a.b");

        // 没有 contributes.skin 的扩展不产出皮肤
        let other: crate::extensions::Manifest = serde_json::from_str(
            r#"{
                "schemaVersion": 1,
                "id": "com.example.empty",
                "name": "无贡献",
                "version": "1.0.0",
                "type": "bundle",
                "requires": { "desktoppet": ">=0.1.0", "api": 1 }
            }"#,
        )
        .expect("manifest 应可解析");
        assert!(super::skin_from_extension(&other, &dir, 0).is_none());
    }
}
