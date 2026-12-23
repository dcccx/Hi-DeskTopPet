//! 小工具包（`.petwidget`）的导入、卸载与取数命令
//!
//! 纯逻辑在 `crate::petwidget`（校验 / 解包）与 `crate::netget`（HTTPS），
//! 这里只负责三件事：拿路径、拼参数、把结果按前端的形状吐出去。
//!
//! **取数为什么在后端**：小工具窗口的 capability 里没有 `http:` 之类的网络权限，
//! CSP 的 `connect-src` 也不含外域 —— webview 自己根本发不出请求。所有网络访问
//! 都走这一条命令，于是「主机白名单」只有一处实现，绕不过去。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::AppHandle;

use crate::netget;
use crate::petwidget::{self, Manifest, View};
use crate::widgets;

/// 单个响应体上限（512 KB）：小工具的取数结果都是几百字节，这个上限纯属围栏
const MAX_RESPONSE: usize = 512 * 1024;

/* -------------------------------------------------------------------------- */
/* 导入 / 卸载                                                                 */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// 之前装过同 id 的包（升级覆盖）
    pub upgraded: bool,
}

/// 导入一个 `.petwidget`
///
/// 路径由前端用系统文件对话框选好再传进来：库窗口本身有 `dialog:default` 权限，
/// 把对话框放前端可以顺带做「选完先本地看一眼扩展名」这种小事，后端只认路径。
#[tauri::command]
pub async fn petwidget_import(app: AppHandle, path: String) -> Result<ImportResult, String> {
    if !path.to_ascii_lowercase().ends_with(".petwidget") {
        // 不硬拦：用户可能把包改名成了 .zip。日志留一条，排查时有用
        log::info!("petwidget: 导入的文件名不是 .petwidget 结尾：{path}");
    }
    let installed = petwidget::install(&app, std::path::Path::new(&path))?;
    log::info!(
        "petwidget: {} v{} -> {}",
        installed.id,
        installed.version,
        installed.dir.display()
    );
    // 库窗口按 `widget:changed` 重新拉能力表（新卡片要出现）
    crate::commands::widgets::broadcast_changed(&app);

    Ok(ImportResult {
        id: installed.id,
        name: installed.name,
        version: installed.version,
        thumbnail: installed
            .thumbnail
            .map(|p| p.to_string_lossy().into_owned()),
        upgraded: installed.replaced,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveResult {
    /// 顺带移除的实例数
    pub removed_instances: usize,
}

/// 卸载扩展：先收掉桌面上属于它的实例，再删目录与记录
///
/// 顺序不能反：先删目录的话，已经开着的窗口会拿不到素材，画面卡在最后一帧，
/// 用户看到的像是「删了但没删干净」。
#[tauri::command]
pub fn petwidget_remove(app: AppHandle, id: String) -> Result<RemoveResult, String> {
    let instances: Vec<String> = widgets::list()?
        .into_iter()
        .filter(|inst| inst.kind == id)
        .map(|inst| inst.id)
        .collect();
    let mut removed = 0usize;
    for inst_id in &instances {
        match crate::commands::widgets::remove_impl(&app, inst_id) {
            Ok(()) => removed += 1,
            Err(err) => {
                // 窗口销毁失败也要把库记录删掉：留着一行指向已删除扩展的实例，
                // 下次启动会试着恢复出一个「打不开」的空窗口
                log::warn!("petwidget: 移除实例 {inst_id} 失败（{err}），只删记录");
                let _ = widgets::remove(inst_id);
            }
        }
    }
    petwidget::uninstall(&app, &id)?;
    crate::commands::widgets::broadcast_changed(&app);
    Ok(RemoveResult {
        removed_instances: removed,
    })
}

/* -------------------------------------------------------------------------- */
/* 渲染规格                                                                    */
/* -------------------------------------------------------------------------- */

/// 一个数据源的「可配置项」，供将来的设置面板搭表单
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamInfo {
    pub key: String,
    pub label: String,
    pub default: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataSourceInfo {
    pub id: String,
    pub params: Vec<ParamInfo>,
    pub fields: Vec<String>,
}

/// 扩展小工具的渲染规格
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetViewSpec {
    /// 包 id（= 实例的 kind）
    pub kind: String,
    pub name: String,
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    pub refresh: u32,
    pub view: View,
    pub sources: Vec<DataSourceInfo>,
}

/// 取某个扩展小工具的渲染规格
///
/// 只回**渲染需要的那部分**清单：`data[].url` 与 `params` 的默认值留在后端，
/// 前端拿不到也不需要拿 —— URL 里可能带作者的 API key（虽然我们不鼓励这么写）。
#[tauri::command]
pub fn petwidget_view(kind: String) -> Result<WidgetViewSpec, String> {
    let manifest = petwidget::manifest_of(&kind)
        .ok_or_else(|| format!("没有找到这个扩展小工具的清单：{kind}"))?;
    Ok(spec_of(manifest))
}

fn spec_of(m: Manifest) -> WidgetViewSpec {
    let sources = m
        .data
        .iter()
        .map(|spec| DataSourceInfo {
            id: spec.id.clone(),
            params: spec
                .params
                .iter()
                .map(|(key, p)| ParamInfo {
                    key: key.clone(),
                    label: p.label.clone().unwrap_or_else(|| key.clone()),
                    default: p.default.clone().unwrap_or_default(),
                })
                .collect(),
            fields: spec.pick.keys().cloned().collect(),
        })
        .collect();
    WidgetViewSpec {
        kind: m.id.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        author: m.author.clone(),
        refresh: m.refresh,
        view: m.view,
        sources,
    }
}

/* -------------------------------------------------------------------------- */
/* 取数                                                                        */
/* -------------------------------------------------------------------------- */

/// 进程内缓存的一条结果
struct Cached {
    at: Instant,
    ttl: Duration,
    values: BTreeMap<String, String>,
}

fn cache() -> &'static Mutex<HashMap<String, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Cached>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchResult {
    /// pick 出来的字段（键 → 可直接显示的字符串）
    pub values: BTreeMap<String, String>,
    /// 秒级时间戳：前端用它显示「几秒前」
    pub fetched_at: i64,
    /// 命中缓存（前端据此决定要不要闪 loading）
    pub cached: bool,
}

/// 为一个 widget 实例拉一次数据
///
/// **按实例 + 数据源 + 参数**缓存，TTL 就是清单里的 `refresh`。这样：
/// - 同一个 widget 的多个实例共享同一次请求（同参数时）；
/// - 窗口重建、前端重渲染不会触发新的外网请求；
/// - 两台机器上看同一个 widget 也不会互相影响（缓存是本进程内存）。
#[tauri::command]
pub async fn petwidget_fetch(
    id: String,
    data: String,
    params: Option<HashMap<String, String>>,
) -> Result<FetchResult, String> {
    let inst = widgets::get(&id)?.ok_or_else(|| format!("没有这个小工具实例：{id}"))?;
    let manifest =
        petwidget::manifest_of(&inst.kind).ok_or_else(|| "这个扩展包已经被卸载了".to_string())?;
    let spec = manifest
        .data
        .iter()
        .find(|d| d.id == data)
        .ok_or_else(|| format!("清单里没有数据源「{data}」"))?;

    // 参数：清单默认值 + 实例覆盖，其它键一律丢弃（不把前端传来的任意键拼进 URL）
    let mut merged: BTreeMap<String, String> = BTreeMap::new();
    for (key, p) in &spec.params {
        merged.insert(key.clone(), p.default.clone().unwrap_or_default());
    }
    if let Some(overrides) = params {
        for (key, value) in overrides {
            if let Some(slot) = merged.get_mut(&key) {
                if value.chars().count() > 64 {
                    return Err(format!("参数「{key}」超过 64 字符"));
                }
                // 参数值里出现 `{{` 会被二次解析，直接拒
                if value.contains("{{") || value.contains("}}") {
                    return Err(format!("参数「{key}」不能包含花括号"));
                }
                *slot = value;
            } else {
                log::debug!("petwidget: 忽略未声明的参数 {key}");
            }
        }
    }

    let cache_key = format!(
        "{}|{}|{}",
        inst.kind,
        data,
        merged
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&")
    );
    let ttl = Duration::from_secs(manifest.refresh.max(petwidget::MIN_REFRESH) as u64);
    if let Ok(guard) = cache().lock() {
        if let Some(hit) = guard.get(&cache_key) {
            if hit.at.elapsed() < hit.ttl {
                return Ok(FetchResult {
                    values: hit.values.clone(),
                    fetched_at: now_secs() - hit.at.elapsed().as_secs() as i64,
                    cached: true,
                });
            }
        }
    }

    // 拼 URL：**占位符只做百分号编码后替换**，域名部分在清单校验时已确认不含占位符
    let parsed = petwidget::build_url(spec, &merged)?;
    if !spec
        .hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(&parsed.host))
    {
        // 清单校验已经保证过，这里是第二道：万一有人改了库里的 manifest JSON
        return Err(format!("请求的主机 {} 不在白名单里", parsed.host));
    }

    let request_url = parsed.clone();
    let response =
        tauri::async_runtime::spawn_blocking(move || netget::get(&request_url, MAX_RESPONSE))
            .await
            .map_err(|e| format!("请求线程异常：{e}"))??;

    log::debug!("petwidget: {} 返回 HTTP {}", spec.id, response.status);
    let json: serde_json::Value = serde_json::from_slice(&response.body)
        .map_err(|e| format!("数据源返回的不是 JSON：{e}"))?;

    let (values, missing) = petwidget::pick_values(spec, &json);
    if !missing.is_empty() {
        // 不整体失败：能显示的字段先显示，缺的那几个留空，前端会画成「—」
        log::debug!("petwidget: {} 里取不到字段 {:?}", spec.id, missing);
    }
    if values.is_empty() {
        return Err("数据源里一个字段都没取到（检查 pick 路径与返回结构）".to_string());
    }

    if let Ok(mut guard) = cache().lock() {
        // 顺手清掉过期项，避免长时间运行后 map 无限增长
        guard.retain(|_, v| v.at.elapsed() < v.ttl);
        guard.insert(
            cache_key,
            Cached {
                at: Instant::now(),
                ttl,
                values: values.clone(),
            },
        );
    }

    Ok(FetchResult {
        values,
        fetched_at: now_secs(),
        cached: false,
    })
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
