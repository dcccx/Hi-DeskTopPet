//! 扩展包（`.petpack`）格式：清单模型、静态扫描、安装 / 卸载 / 导出 / 旧格式兼容扫描
//!
//! 规格见 `docs/04-EXTENSION-SYSTEM.md` §2–§4 与 `docs/schema/ext.schema.json`。
//! Tauri 命令在 `commands/extensions.rs`。
//!
//! **E0 的边界**：只做「包格式 + 静态扫描 + 目录 / 索引管理」，**不执行包内任何代码**。
//! 命令式扩展（widget 脚本 / behavior / AI 工具）在 E1 沙箱落地后才启用；manifest 里
//! 声明的权限先原样收下、以人类可读清单展示，等 E1 的 `PermissionBroker` 真正裁决。
//!
//! 三条底线与 `.petwidget` 一致：
//! 1. 校验宁可错杀：字段未知、版本不兼容、权限不认识、路径不存在都直接拒绝并说明原因；
//! 2. 不信任包内任何路径：解包前统一校验相对路径、大小写冲突、Windows 保留名与
//!    「文件 / 目录同名」冲突，`zipread` 另拦符号链接、`..`、压缩炸弹；
//! 3. 写入先落暂存目录再原子换名，失败时旧版本保持原样。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri::{AppHandle, Runtime};

use crate::zipread::{self, Archive, Limits};

/* -------------------------------------------------------------------------- */
/* 常量与权限表                                                                */
/* -------------------------------------------------------------------------- */

/// manifest 格式版本
pub const SCHEMA_VERSION: u32 = 1;
/// 扩展 API 版本
pub const API_VERSION: u32 = 1;
/// 扩展包体上限（与 Steam 创意工坊单物品限制对齐）
pub const MAX_PACKAGE_BYTES: u64 = 100 * 1024 * 1024;
/// 解压后总占用上限
pub const MAX_UNPACKED_BYTES: u64 = 300 * 1024 * 1024;
/// 单文件解压上限（允许包内带较大的模型 / 视频素材）
pub const MAX_ENTRY_BYTES: u64 = 100 * 1024 * 1024;
/// 包内文件数上限（含 ext.json）
pub const MAX_FILES: usize = 1024;
/// ext.json 大小上限
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// 图标大小上限
pub const MAX_ICON_BYTES: usize = 1024 * 1024;

/// 官方内置扩展集：随宿主分发、启动时确保写入索引与目录（`source = 'builtin'`）
///
/// 只放纯声明式贡献（小工具 / 通道包），不含可执行脚本；用户可启停，但不能卸载。
pub const BUILTIN_EXTENSIONS: &[(&str, &str)] = &[
    (
        "official.system",
        r#"{
            "schemaVersion": 1,
            "id": "official.system",
            "name": "官方 · 系统监控",
            "version": "1.0.0",
            "description": "系统状态（CPU / 内存 / GPU 占用与功耗、电池）与磁盘状态（本机所有已知磁盘空间）",
            "license": { "spdx": "MIT" },
            "tags": ["official", "system"],
            "type": "widget",
            "requires": { "desktoppet": ">=0.1.0", "api": 1 },
            "contributes": {
                "widgets": [
                    {
                        "id": "sys",
                        "title": "系统状态",
                        "kind": "builtin.sys",
                        "size": { "w": 268, "h": 132 }
                    },
                    {
                        "id": "disk",
                        "title": "磁盘状态",
                        "kind": "builtin.disk",
                        "size": { "w": 300, "h": 160 }
                    }
                ]
            }
        }"#,
    ),
    (
        "official.dock",
        r#"{
            "schemaVersion": 1,
            "id": "official.dock",
            "name": "官方 · 常用通道",
            "version": "1.0.0",
            "description": "一组常用网址通道：GitHub、必应、哔哩哔哩",
            "license": { "spdx": "MIT" },
            "tags": ["official", "dock"],
            "type": "dockPack",
            "requires": { "desktoppet": ">=0.1.0", "api": 1 },
            "contributes": {
                "dock": {
                    "groups": [
                        {
                            "name": "常用",
                            "items": [
                                { "type": "url", "target": "https://github.com", "label": "GitHub" },
                                { "type": "url", "target": "https://www.bing.com", "label": "必应" },
                                { "type": "url", "target": "https://www.bilibili.com", "label": "哔哩哔哩" }
                            ]
                        }
                    ]
                }
            }
        }"#,
    ),
    (
        "official.weather",
        r#"{
            "schemaVersion": 1,
            "id": "official.weather",
            "name": "官方 · 天气服务",
            "version": "1.0.0",
            "description": "天气小工具与可复用的 weather:get 命令（Open-Meteo，免 Key）",
            "license": { "spdx": "MIT" },
            "tags": ["official", "weather"],
            "type": "widget",
            "requires": { "desktoppet": ">=0.1.0", "api": 1 },
            "contributes": {
                "widgets": [
                    {
                        "id": "weather",
                        "title": "天气",
                        "kind": "builtin.weather",
                        "size": { "w": 260, "h": 148 }
                    }
                ]
            },
            "runtime": {
                "entry": "index.js",
                "permissions": ["http:fetch"],
                "network": {
                    "allowedHosts": ["geocoding-api.open-meteo.com", "api.open-meteo.com"]
                },
                "commands": ["weather:get"]
            }
        }"#,
    ),
    (
        "official.todo",
        r#"{
            "schemaVersion": 1,
            "id": "official.todo",
            "name": "官方 · 待办服务",
            "version": "1.0.0",
            "description": "待办小工具与可复用的待办读写命令（todo:list / todo:add / todo:toggle / todo:remove）",
            "license": { "spdx": "MIT" },
            "tags": ["official", "todo"],
            "type": "widget",
            "requires": { "desktoppet": ">=0.1.0", "api": 1 },
            "contributes": {
                "widgets": [
                    {
                        "id": "todo",
                        "title": "待办",
                        "kind": "builtin.todo",
                        "size": { "w": 264, "h": 184 }
                    }
                ]
            },
            "runtime": {
                "entry": "index.js",
                "permissions": ["fs:read:appdata", "fs:write:appdata"],
                "commands": ["todo:list", "todo:add", "todo:toggle", "todo:remove"]
            }
        }"#,
    ),
    (
        "official.focus",
        r#"{
            "schemaVersion": 1,
            "id": "official.focus",
            "name": "官方 · 专注计时",
            "version": "1.0.0",
            "description": "番茄钟小工具：专注 / 休息倒计时，默认 25 + 5 分钟",
            "license": { "spdx": "MIT" },
            "tags": ["official", "focus"],
            "type": "widget",
            "requires": { "desktoppet": ">=0.1.0", "api": 1 },
            "contributes": {
                "widgets": [
                    {
                        "id": "pomodoro",
                        "title": "番茄钟",
                        "kind": "builtin.pomodoro",
                        "size": { "w": 220, "h": 136 }
                    }
                ]
            }
        }"#,
    ),
];

/// 官方内置扩展附带的脚本文件（相对扩展目录路径 → 内容）
///
/// 声明式扩展没有脚本；`official.weather` / `official.todo` 带 `runtime.entry`，
/// 启动引导时与 `ext.json` 一起写入扩展目录，并在校验用的包索引里登记。
pub const BUILTIN_FILES: &[(&str, &[(&str, &str)])] = &[
    (
        "official.weather",
        &[(
            "index.js",
            r#"function weatherText(code) {
  if (code === 0) return '晴';
  if (code === 1) return '大致晴朗';
  if (code === 2) return '多云';
  if (code === 3) return '阴';
  if (code === 45 || code === 48) return '雾';
  if (code >= 51 && code <= 57) return '毛毛雨';
  if (code >= 61 && code <= 67) return '雨';
  if (code >= 71 && code <= 77) return '雪';
  if (code >= 80 && code <= 82) return '阵雨';
  if (code === 85 || code === 86) return '阵雪';
  if (code === 95) return '雷暴';
  if (code === 96 || code === 99) return '雷暴伴冰雹';
  return '未知';
}
bridge.handle('weather:get', async function (params) {
  var city = params && typeof params.city === 'string' ? params.city.trim() : '';
  if (!city) throw new Error('缺少 city 参数');
  if (city.length > 40) throw new Error('城市名太长（最多 40 字）');
  var q = encodeURIComponent(city);
  var geoRes = await bridge.call('http.fetch', {
    url: 'https://geocoding-api.open-meteo.com/v1/search?name=' + q + '&count=1&language=zh&format=json'
  });
  var geo = JSON.parse(String(geoRes && geoRes.body || '{}'));
  var place = geo.results && geo.results[0];
  if (!place) throw new Error('找不到城市：' + city);
  var fcRes = await bridge.call('http.fetch', {
    url: 'https://api.open-meteo.com/v1/forecast?latitude=' + place.latitude + '&longitude=' + place.longitude + '&current=temperature_2m,relative_humidity_2m,weather_code,wind_speed_10m,is_day&timezone=auto'
  });
  var fc = JSON.parse(String(fcRes && fcRes.body || '{}'));
  var cur = fc.current || {};
  return {
    city: place.name || city,
    region: [place.admin1, place.country].filter(Boolean).join(' · '),
    temperature: cur.temperature_2m,
    humidity: cur.relative_humidity_2m,
    windSpeed: cur.wind_speed_10m,
    weatherCode: cur.weather_code,
    isDay: cur.is_day,
    description: weatherText(cur.weather_code)
  };
});
"#,
        )],
    ),
    (
        "official.todo",
        &[(
            "index.js",
            r#"function readItems() {
  return bridge.call('storage.get', { ns: 'todo', key: 'items' }).then(function (res) {
    var value = res && res.value;
    return Array.isArray(value) ? value : [];
  });
}
function saveItems(items) {
  return bridge.call('storage.set', { ns: 'todo', key: 'items', value: items }).then(function () {
    return items;
  });
}
bridge.handle('todo:list', function () {
  return readItems();
});
bridge.handle('todo:add', async function (params) {
  var text = params && typeof params.text === 'string' ? params.text.trim() : '';
  if (!text) throw new Error('待办内容不能为空');
  var items = await readItems();
  items.push({ id: String(Date.now()) + '-' + items.length, text: text.slice(0, 200), done: false });
  return saveItems(items);
});
bridge.handle('todo:toggle', async function (params) {
  var id = params && typeof params.id === 'string' ? params.id : '';
  var items = await readItems();
  var found = false;
  for (var i = 0; i < items.length; i += 1) {
    if (items[i] && items[i].id === id) {
      items[i].done = !items[i].done;
      found = true;
    }
  }
  if (!found) throw new Error('待办不存在：' + id);
  return saveItems(items);
});
bridge.handle('todo:remove', async function (params) {
  var id = params && typeof params.id === 'string' ? params.id : '';
  var items = await readItems();
  var next = items.filter(function (item) { return !item || item.id !== id; });
  return saveItems(next);
});
"#,
        )],
    ),
];

/// 本格式的 zip 上限
pub const PACKAGE_LIMITS: Limits = Limits {
    max_entry: MAX_ENTRY_BYTES,
    max_total: MAX_UNPACKED_BYTES,
    max_entries: MAX_FILES,
};

/// 通用扩展在 `extensions` 表里的 source 值（`.petwidget` 用 `petwidget`）
pub const SOURCE_LOCAL: &str = "local";

/// 权限的人类可读说明（未知权限在校验阶段即拒绝）
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PermissionInfo {
    pub id: String,
    pub title: String,
    pub description: String,
    /// low / medium / high
    pub risk: String,
}

/// 允许声明的权限白名单：`(id, 标题, 说明, 风险)`
const PERMISSIONS: &[(&str, &str, &str, &str)] = &[
    (
        "pet:read",
        "读取宠物状态",
        "读取当前皮肤、位置、表情与展示状态",
        "low",
    ),
    (
        "pet:act",
        "控制桌面宠物",
        "切换皮肤、播放动作、改变表情或用气泡说话",
        "medium",
    ),
    (
        "widget:read-config",
        "读取小工具配置",
        "读取小工具的声明参数（如城市、番茄钟时长）",
        "low",
    ),
    (
        "widget:write-config",
        "修改小工具配置",
        "修改小工具的声明参数",
        "medium",
    ),
    (
        "http:fetch",
        "访问网络",
        "向 network.allowedHosts 中声明的域名发起 HTTPS 请求",
        "medium",
    ),
    (
        "fs:read:appdata",
        "读取扩展数据",
        "读取扩展自己的数据目录",
        "low",
    ),
    (
        "fs:write:appdata",
        "写入扩展数据",
        "写入扩展自己的数据目录",
        "medium",
    ),
    (
        "shell:exec",
        "执行系统命令",
        "在本机运行命令和程序，每次执行都会单独确认",
        "high",
    ),
    ("notify", "显示通知", "在桌面右下角显示吐司通知", "low"),
    (
        "clipboard:read",
        "读取剪贴板",
        "读取系统剪贴板中的文本",
        "medium",
    ),
    (
        "clipboard:write",
        "写入剪贴板",
        "把文本写入系统剪贴板",
        "medium",
    ),
    (
        "widget:emit",
        "发送小工具事件",
        "按能力契约声明的事件名发送事件（载荷 ≤ 1 KB；默认不会触发定时任务，除非你在任务里显式订阅）",
        "low",
    ),
    (
        "widget:call",
        "调用其它小工具动作",
        "通过 Widget Broker 调用其它小工具契约里声明的动作（按动作 tier 约束）",
        "medium",
    ),
    (
        "ai:chat",
        "调用 AI 对话",
        "让宿主用当前 AI 连接发送一次短对话（计入每日 token 预算，有频率限制）",
        "medium",
    ),
];

pub fn permission_info(id: &str) -> Option<PermissionInfo> {
    PERMISSIONS
        .iter()
        .find(|(pid, _, _, _)| *pid == id)
        .map(|(pid, title, desc, risk)| PermissionInfo {
            id: (*pid).to_string(),
            title: (*title).to_string(),
            description: (*desc).to_string(),
            risk: (*risk).to_string(),
        })
}

/* -------------------------------------------------------------------------- */
/* manifest 模型                                                               */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: Option<Author>,
    #[serde(default)]
    pub license: Option<License>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "type")]
    pub kind: ExtKind,
    pub requires: Requires,
    #[serde(default)]
    pub contributes: Contributes,
    #[serde(default)]
    pub runtime: Option<RuntimeSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Author {
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct License {
    pub spdx: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtKind {
    Skin,
    DockPack,
    Widget,
    Behavior,
    AiPack,
    Bundle,
}

impl ExtKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ExtKind::Skin => "skin",
            ExtKind::DockPack => "dockPack",
            ExtKind::Widget => "widget",
            ExtKind::Behavior => "behavior",
            ExtKind::AiPack => "aiPack",
            ExtKind::Bundle => "bundle",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Requires {
    pub desktoppet: String,
    pub api: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Contributes {
    #[serde(default)]
    pub skin: Option<SkinContribution>,
    #[serde(default)]
    pub dock: Option<DockContribution>,
    #[serde(default)]
    pub widgets: Vec<WidgetContribution>,
    #[serde(default)]
    pub behaviors: Vec<BehaviorContribution>,
    #[serde(default)]
    pub ai: Option<AiContribution>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkinContribution {
    pub renderer: String,
    pub entry: String,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub render: Option<Value>,
    #[serde(default)]
    pub animation: Option<Value>,
    #[serde(default)]
    pub expressions: Option<Value>,
    #[serde(default)]
    pub lines: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DockContribution {
    pub groups: Vec<DockGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockGroup {
    pub name: String,
    #[serde(default)]
    pub items: Vec<DockItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockItem {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WidgetContribution {
    pub id: String,
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub options: Option<Value>,
    #[serde(default)]
    pub size: Option<WidgetSize>,
    /// 脚本型小工具的入口（相对扩展目录，如 widget/index.js）
    #[serde(default)]
    pub entry: Option<String>,
    /// P1：能力契约（内联对象，或包内 `.json` 文件路径；结构见 docs/13 §13）
    #[serde(default)]
    pub contract: Option<Value>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetSize {
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BehaviorContribution {
    pub id: String,
    pub on: String,
    pub entry: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AiContribution {
    #[serde(default)]
    pub persona: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub model: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeSpec {
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub network: Option<NetworkSpec>,
    #[serde(default)]
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkSpec {
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
}

/* -------------------------------------------------------------------------- */
/* 对外数据结构                                                                */
/* -------------------------------------------------------------------------- */

/// 扩展列表 / 安装结果里的一项
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub license: Option<String>,
    pub tags: Vec<String>,
    pub enabled: bool,
    pub source: String,
    pub installed_at: i64,
    pub dir: String,
    pub permissions: Vec<PermissionInfo>,
    pub icon_data_url: Option<String>,
    pub highlights: Vec<String>,
}

/// 安装前预览（确认弹窗用）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionPreview {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub license: Option<String>,
    pub tags: Vec<String>,
    pub permissions: Vec<PermissionInfo>,
    pub requires: Requires,
    pub file_count: usize,
    pub unpacked_bytes: u64,
    pub package_bytes: u64,
    pub icon_data_url: Option<String>,
    pub highlights: Vec<String>,
    pub installed_version: Option<String>,
    pub is_upgrade: bool,
    pub warnings: Vec<String>,
}

/// 旧版 `skins/<id>/skin.json` 的兼容扫描结果（只读展示）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacySkin {
    pub id: String,
    pub name: String,
    pub skin_type: String,
    pub entry: String,
    pub dir: String,
}

/* -------------------------------------------------------------------------- */
/* 路径与小工具函数                                                            */
/* -------------------------------------------------------------------------- */

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn errs(list: Vec<String>) -> String {
    list.join("\n")
}

/// 反域名 id（与 `.petwidget` 同一套判据）
pub fn validate_id(id: &str) -> Result<(), String> {
    let n = id.chars().count();
    if !(3..=64).contains(&n) {
        return Err("长度需在 3–64 之间".to_string());
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return Err("只能用小写字母、数字与 . _ -".to_string());
    }
    if id.contains("..") {
        return Err("不能有连续的点".to_string());
    }
    if id.starts_with(['.', '_', '-']) || id.ends_with(['.', '_', '-']) {
        return Err("首尾不能是 . _ -".to_string());
    }
    let segments: Vec<&str> = id.split('.').collect();
    if segments.len() < 2 {
        return Err("至少两段（反域名写法，如 com.example.whale-girl）".to_string());
    }
    if segments.iter().any(|s| s.is_empty()) {
        return Err("有点号分隔出空段".to_string());
    }
    Ok(())
}

fn is_slug(s: &str, min: usize, max: usize) -> bool {
    let n = s.chars().count();
    n >= min
        && n <= max
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !s.starts_with(['_', '-'])
        && !s.ends_with(['_', '-'])
}

/// Windows 保留设备名（不带扩展名比较时也要拦，如 `CON.txt` 同样非法）
fn is_reserved_windows_name(seg: &str) -> bool {
    let base = seg
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.as_bytes()[3].is_ascii_digit())
}

/// 相对路径安全校验（解包 / manifest 引用共用）
fn validate_rel_path(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("路径为空".to_string());
    }
    if path.len() > 200 {
        return Err("路径超过 200 字节".to_string());
    }
    if path.starts_with('/') || path.contains('\\') || path.contains(':') {
        return Err("只能是相对路径，且不能含盘符 / 反斜杠".to_string());
    }
    if path.chars().any(|c| c.is_control()) {
        return Err("路径含控制字符".to_string());
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("不能有空段、. 或 ..".to_string());
        }
        if seg.len() > 80 {
            return Err(format!("单段文件名过长：{seg}"));
        }
        if seg.ends_with('.') || seg.ends_with(' ') || seg.starts_with(' ') {
            return Err(format!("文件名不能以点或空格结尾 / 空格开头：{seg}"));
        }
        if seg
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(format!("文件名含非法字符：{seg}"));
        }
        if is_reserved_windows_name(seg) {
            return Err(format!("Windows 保留设备名：{seg}"));
        }
    }
    Ok(())
}

/// 入口 / 资源相对路径的规范化（保留末尾 `/` 表示目录）
fn normalize_declared(path: &str) -> Result<String, String> {
    let is_dir = path.ends_with('/');
    let trimmed = path.trim_end_matches('/');
    validate_rel_path(trimmed)?;
    Ok(if is_dir {
        format!("{trimmed}/")
    } else {
        trimmed.to_string()
    })
}

/* -------------------------------------------------------------------------- */
/* 版本与范围                                                                  */
/* -------------------------------------------------------------------------- */

fn parse_semver(s: &str) -> Result<(u64, u64, u64), String> {
    if s.len() > 40 || s.is_empty() {
        return Err("版本号长度需在 1–40 之间".to_string());
    }
    let core = s.split(['-', '+']).next().unwrap_or("");
    // 预发布 / 构建元数据只接受安全字符
    if let Some((_, suffix)) = s.split_once(['-', '+']) {
        if suffix.is_empty()
            || !suffix
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        {
            return Err(format!("版本号「{s}」的后缀不合法"));
        }
    }
    let parts: Vec<&str> = core.split('.').collect();
    if parts.is_empty() || parts.len() > 3 {
        return Err(format!("版本号「{s}」格式应为 主.次.修订"));
    }
    let mut nums = [0u64; 3];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 6 || !p.chars().all(|c| c.is_ascii_digit()) {
            return Err(format!("版本号「{s}」格式应为 主.次.修订"));
        }
        nums[i] = p
            .parse::<u64>()
            .map_err(|_| format!("版本号「{s}」的数字过大"))?;
    }
    Ok((nums[0], nums[1], nums[2]))
}

fn is_semver(s: &str) -> bool {
    let core = s.split(['-', '+']).next().unwrap_or("");
    core.split('.').count() == 3 && parse_semver(s).is_ok()
}

fn cmp_ver(a: (u64, u64, u64), b: (u64, u64, u64)) -> std::cmp::Ordering {
    a.cmp(&b)
}

/// 极简 semver 范围：空格 / 逗号分隔的与条件；支持 `>= > <= < = == ^ ~` 与 `*`
pub fn version_satisfies(version: &str, range: &str) -> Result<bool, String> {
    let ver = parse_semver(version)?;
    let tokens: Vec<&str> = range
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("版本范围为空".to_string());
    }
    for token in tokens {
        if token == "*" {
            continue;
        }
        let (op, rest) = [
            (">=", ">="),
            ("<=", "<="),
            ("==", "="),
            (">", ">"),
            ("<", "<"),
            ("=", "="),
            ("^", "^"),
            ("~", "~"),
        ]
        .iter()
        .find_map(|(prefix, op)| token.strip_prefix(prefix).map(|rest| (*op, rest)))
        .unwrap_or(("=", token));
        if rest.is_empty() {
            return Err(format!("版本范围「{token}」缺少版本号"));
        }
        let parts: Vec<&str> = rest.split('.').collect();
        if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.is_empty()) {
            return Err(format!("版本范围「{token}」格式不合法"));
        }
        let target = parse_semver(rest).map_err(|e| format!("版本范围「{token}」：{e}"))?;
        let ok = match op {
            ">=" => cmp_ver(ver, target) != std::cmp::Ordering::Less,
            "<=" => cmp_ver(ver, target) != std::cmp::Ordering::Greater,
            ">" => cmp_ver(ver, target) == std::cmp::Ordering::Greater,
            "<" => cmp_ver(ver, target) == std::cmp::Ordering::Less,
            "=" => {
                // 部分版本按前缀匹配：=1.2 等价于 >=1.2.0 <1.3.0
                let n = parts.len();
                let (maj, min, pat) = ver;
                match n {
                    1 => maj == target.0,
                    2 => maj == target.0 && min == target.1,
                    _ => (maj, min, pat) == target,
                }
            }
            "^" => {
                let lower_ok = cmp_ver(ver, target) != std::cmp::Ordering::Less;
                let upper = if target.0 > 0 {
                    (target.0 + 1, 0, 0)
                } else if parts.len() >= 2 && target.1 > 0 {
                    (0, target.1 + 1, 0)
                } else if parts.len() >= 3 {
                    (0, 0, target.2 + 1)
                } else {
                    (1, 0, 0)
                };
                lower_ok && cmp_ver(ver, upper) == std::cmp::Ordering::Less
            }
            "~" => {
                let lower_ok = cmp_ver(ver, target) != std::cmp::Ordering::Less;
                let upper = if parts.len() >= 2 {
                    (target.0, target.1 + 1, 0)
                } else {
                    (target.0 + 1, 0, 0)
                };
                lower_ok && cmp_ver(ver, upper) == std::cmp::Ordering::Less
            }
            _ => false,
        };
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

fn validate_host(host: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > 253 {
        return Err("域名长度需在 1–253 之间".to_string());
    }
    if host.ends_with('.') || host.starts_with('.') {
        return Err("域名首尾不能是点".to_string());
    }
    let body = host.strip_prefix("*.").unwrap_or(host);
    if body.is_empty() || body.contains('*') {
        return Err("通配符只允许出现在最前面的 `*.`".to_string());
    }
    if body.contains(['/', ':', ' ', '@', '?', '#']) {
        return Err("只填主机名，不要带协议、端口或路径".to_string());
    }
    for label in body.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("域名段长度不合法：{host}"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(format!("域名段不能以连字符开头或结尾：{host}"));
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("域名含非法字符：{host}"));
        }
    }
    Ok(())
}

fn validate_permission(perm: &str) -> bool {
    PERMISSIONS.iter().any(|(id, _, _, _)| *id == perm)
}

/* -------------------------------------------------------------------------- */
/* 包索引与静态扫描                                                            */
/* -------------------------------------------------------------------------- */

/// 包内文件索引（已去掉最外层单层包装目录）
#[derive(Debug, Default)]
struct PackageIndex {
    files: BTreeMap<String, u64>,
    dirs: BTreeSet<String>,
}

impl PackageIndex {
    fn add_file(&mut self, rel: &str, size: u64) {
        self.files.insert(rel.to_string(), size);
        let mut cur = rel;
        while let Some((parent, _)) = cur.rsplit_once('/') {
            if parent.is_empty() || !self.dirs.insert(parent.to_string()) {
                break;
            }
            cur = parent;
        }
    }

    fn has_file(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    fn has_dir(&self, path: &str) -> bool {
        self.dirs.contains(path)
    }
}

/// 扫描通过的包信息
#[derive(Debug)]
struct ScannedPackage {
    manifest: Manifest,
    manifest_json: String,
    prefix: Option<String>,
    index: PackageIndex,
    /// (相对路径, 包内原始路径, 解压大小)
    entries: Vec<(String, String, u64)>,
}

fn detect_prefix(archive: &Archive) -> Option<String> {
    if archive.get("ext.json").is_some() {
        return None;
    }
    let first = archive
        .entries()
        .iter()
        .filter(|e| !e.is_dir())
        .map(|e| e.name.as_str())
        .find(|n| n.contains('/'))?;
    let prefix = &first[..first.find('/')? + 1];
    archive.get(&format!("{prefix}ext.json"))?;
    let clean = archive
        .entries()
        .iter()
        .filter(|e| !e.is_dir())
        .all(|e| e.name.starts_with(prefix));
    clean.then(|| prefix.to_string())
}

fn raw_path(prefix: &Option<String>, rel: &str) -> String {
    match prefix {
        Some(p) => format!("{p}{rel}"),
        None => rel.to_string(),
    }
}

/// 按魔数判断图标图片类型（PNG / JPEG / WebP）
fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn image_data_url(bytes: &[u8]) -> Option<String> {
    let mime = image_mime(bytes)?;
    Some(format!("data:{mime};base64,{}", base64_encode(bytes)))
}

/// 校验 manifest 语义（路径存在性看 `index`）
fn validate_manifest(m: &Manifest, index: &PackageIndex) -> Vec<String> {
    let mut problems = Vec::new();

    if m.schema_version != SCHEMA_VERSION {
        problems.push(format!(
            "schemaVersion 是 {}，当前宿主只支持 {SCHEMA_VERSION}",
            m.schema_version
        ));
    }
    if let Err(e) = validate_id(&m.id) {
        problems.push(format!("id 不合法：{e}"));
    }
    let name_len = m.name.chars().count();
    if !(1..=60).contains(&name_len) || m.name.chars().any(|c| c.is_control()) {
        problems.push("name 长度需在 1–60 之间且不能含控制字符".to_string());
    }
    if !is_semver(&m.version) {
        problems.push(format!(
            "version「{}」不是合法的 SemVer（形如 1.2.0）",
            m.version
        ));
    }
    if let Some(author) = &m.author {
        let n = author.name.trim();
        if n.is_empty() || n.chars().count() > 60 {
            problems.push("author.name 长度需在 1–60 之间".to_string());
        }
        if let Some(url) = &author.url {
            if url.len() > 300 || !(url.starts_with("https://") || url.starts_with("http://")) {
                problems.push("author.url 需是 http(s) 链接且不超过 300 字符".to_string());
            }
        }
    }
    if let Some(license) = &m.license {
        let s = license.spdx.trim();
        if s.is_empty() || s.chars().count() > 64 {
            problems.push("license.spdx 不能为空且不超过 64 字符".to_string());
        }
    }
    if let Some(desc) = &m.description {
        if desc.chars().count() > 2000 {
            problems.push("description 超过 2000 字符".to_string());
        }
    }
    if m.tags.len() > 12 {
        problems.push("tags 最多 12 个".to_string());
    }
    for tag in &m.tags {
        if tag.trim().is_empty() || tag.chars().count() > 24 || tag.chars().any(|c| c.is_control())
        {
            problems.push(format!("tag「{tag}」长度需在 1–24 之间且不能含控制字符"));
        }
    }

    if m.requires.api != API_VERSION {
        problems.push(format!(
            "需要扩展 API 版本 {}，当前宿主只支持 {API_VERSION}",
            m.requires.api
        ));
    }
    let host_version = env!("CARGO_PKG_VERSION");
    match version_satisfies(host_version, &m.requires.desktoppet) {
        Ok(true) => {}
        Ok(false) => problems.push(format!(
            "需要宿主版本 {}，当前是 {host_version}",
            m.requires.desktoppet
        )),
        Err(e) => problems.push(format!("requires.desktoppet 不合法：{e}")),
    }

    // 图片路径：存在性 + 扩展名之外，读字节时还会检查魔数
    for (field, value) in [("icon", &m.icon), ("preview", &m.preview)] {
        if let Some(p) = value {
            match normalize_declared(p) {
                Ok(norm) => {
                    if norm.ends_with('/') || !index.has_file(&norm) {
                        problems.push(format!("{field} 指向的文件不存在：{p}"));
                    }
                }
                Err(e) => problems.push(format!("{field} 路径不合法：{e}")),
            }
        }
    }

    // contributes 与 type 的对应关系
    let c = &m.contributes;
    let has_any = c.skin.is_some()
        || c.dock.is_some()
        || !c.widgets.is_empty()
        || !c.behaviors.is_empty()
        || c.ai.is_some();
    if !has_any {
        problems.push("contributes 是空的：扩展包至少要声明一项贡献".to_string());
    }
    match m.kind {
        ExtKind::Skin if c.skin.is_none() => {
            problems.push("type=skin 但缺少 contributes.skin".into())
        }
        ExtKind::DockPack if c.dock.is_none() => {
            problems.push("type=dockPack 但缺少 contributes.dock".into())
        }
        ExtKind::Widget if c.widgets.is_empty() => {
            problems.push("type=widget 但缺少 contributes.widgets".into())
        }
        ExtKind::Behavior if c.behaviors.is_empty() => {
            problems.push("type=behavior 但缺少 contributes.behaviors".into())
        }
        ExtKind::AiPack if c.ai.is_none() => {
            problems.push("type=aiPack 但缺少 contributes.ai".into())
        }
        _ => {}
    }

    // 路径引用检查
    let check_file =
        |field: &str, raw: &str, problems: &mut Vec<String>| match normalize_declared(raw) {
            Ok(norm) => {
                if norm.ends_with('/') {
                    problems.push(format!("{field} 需要文件，不能是目录：{raw}"));
                } else if !index.has_file(&norm) {
                    problems.push(format!("{field} 指向的文件不存在：{raw}"));
                }
            }
            Err(e) => problems.push(format!("{field} 路径不合法：{e}")),
        };
    let check_dir =
        |field: &str, raw: &str, problems: &mut Vec<String>| match normalize_declared(raw) {
            Ok(norm) => {
                let dir = norm.trim_end_matches('/');
                if dir.is_empty() || !index.has_dir(dir) {
                    problems.push(format!("{field} 指向的目录不存在：{raw}"));
                }
            }
            Err(e) => problems.push(format!("{field} 路径不合法：{e}")),
        };

    if let Some(skin) = &c.skin {
        if !matches!(
            skin.renderer.as_str(),
            "live2d" | "spine" | "model3d" | "video" | "frames" | "static"
        ) {
            problems.push(format!(
                "contributes.skin.renderer「{}」不受支持（live2d / spine / model3d / video / frames / static）",
                skin.renderer
            ));
        }
        check_file("contributes.skin.entry", &skin.entry, &mut problems);
        if let Some(thumb) = &skin.thumbnail {
            check_file("contributes.skin.thumbnail", thumb, &mut problems);
        }
    }

    if let Some(dock) = &c.dock {
        if dock.groups.is_empty() {
            problems.push("contributes.dock.groups 不能为空".to_string());
        }
        if dock.groups.len() > 20 {
            problems.push("contributes.dock.groups 最多 20 组".to_string());
        }
        for (gi, group) in dock.groups.iter().enumerate() {
            let gn = group.name.trim();
            if gn.is_empty() || group.name.chars().count() > 32 {
                problems.push(format!("dock.groups[{gi}].name 长度需在 1–32 之间"));
            }
            if group.items.len() > 200 {
                problems.push(format!("dock.groups[{gi}].items 最多 200 项"));
            }
            for (ii, item) in group.items.iter().enumerate() {
                let field = format!("dock.groups[{gi}].items[{ii}]");
                match item.kind.as_str() {
                    "app" | "url" | "file" => {
                        if item
                            .target
                            .as_deref()
                            .map(|t| t.trim().is_empty())
                            .unwrap_or(true)
                        {
                            problems.push(format!("{field} 缺少 target"));
                        }
                    }
                    "action" => {
                        if item
                            .action
                            .as_deref()
                            .map(|t| t.trim().is_empty())
                            .unwrap_or(true)
                        {
                            problems.push(format!("{field} 缺少 action"));
                        }
                    }
                    other => problems.push(format!(
                        "{field}.type「{other}」不受支持（app / url / file / action）"
                    )),
                }
                if let Some(label) = &item.label {
                    if label.trim().is_empty() || label.chars().count() > 60 {
                        problems.push(format!("{field}.label 长度需在 1–60 之间"));
                    }
                }
                if let Some(icon) = &item.icon {
                    check_file(&format!("{field}.icon"), icon, &mut problems);
                }
            }
        }
    }

    if c.widgets.len() > 32 {
        problems.push("contributes.widgets 最多 32 个".to_string());
    }
    let mut widget_ids = BTreeSet::new();
    for (i, w) in c.widgets.iter().enumerate() {
        let field = format!("contributes.widgets[{i}]");
        if !is_slug(&w.id, 1, 40) {
            problems.push(format!("{field}.id「{}」不合法", w.id));
        } else if !widget_ids.insert(w.id.as_str()) {
            problems.push(format!("{field}.id「{}」重复", w.id));
        }
        let title_len = w.title.chars().count();
        if !(1..=40).contains(&title_len) {
            problems.push(format!("{field}.title 长度需在 1–40 之间"));
        }
        if w.kind == "script" {
            match w.entry.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
                Some(entry) => {
                    check_file(&format!("{field}.entry"), entry, &mut problems);
                    if !entry.to_ascii_lowercase().ends_with(".js") {
                        problems.push(format!("{field}.entry 需是 .js 文件：{entry}"));
                    }
                }
                None => problems.push(format!(
                    "{field}.kind=script 时必须提供 entry（如 widget/index.js）"
                )),
            }
        } else if w.entry.is_some() {
            problems.push(format!("{field}.entry 只能用于 kind=script 的脚本型小工具"));
        } else if let Some(base) = w.kind.strip_prefix("builtin.") {
            if !is_slug(base, 1, 40) || !crate::widgets::is_contributed_base_kind(base) {
                problems.push(format!(
                    "{field}.kind「{}」当前宿主不支持：声明式小工具只支持 builtin.clock / builtin.sys / builtin.disk / builtin.weather / builtin.todo / builtin.pomodoro",
                    w.kind
                ));
            }
        } else {
            problems.push(format!(
                "{field}.kind「{}」不合法：声明式小工具只接受 builtin.<种类>",
                w.kind
            ));
        }
        if let Some(contract) = &w.contract {
            match contract {
                Value::String(path) => {
                    check_file(&format!("{field}.contract"), path, &mut problems);
                    if let Ok(norm) = normalize_declared(path) {
                        if !norm.to_ascii_lowercase().ends_with(".json") {
                            problems
                                .push(format!("{field}.contract 需指向 .json 契约文件：{path}"));
                        }
                        if let Some(size) = index.files.get(&norm) {
                            if *size as usize > 16 * 1024 {
                                problems.push(format!(
                                    "{field}.contract 文件 {} KB，超过上限 16 KB",
                                    size / 1024
                                ));
                            }
                        }
                    }
                }
                Value::Object(_) => {
                    let kind = format!("contrib:{}:{}", m.id, w.id);
                    if let Err(e) = crate::widget_ai::validate_declared_contract(
                        contract, &w.id, &kind, &w.title,
                    ) {
                        problems.push(format!("{field}.contract 不合法：{e}"));
                    }
                }
                _ => problems.push(format!(
                    "{field}.contract 只能是 JSON 对象或包内 .json 路径"
                )),
            }
        }
        if w.options.is_some() && !w.options.as_ref().map(|v| v.is_object()).unwrap_or(false) {
            problems.push(format!("{field}.options 需是 JSON 对象"));
        }
        if let Some(size) = w.size {
            if !(40.0..=2000.0).contains(&size.w) || !(40.0..=2000.0).contains(&size.h) {
                problems.push(format!("{field}.size 宽高需在 40–2000 之间"));
            }
        }
    }

    if c.behaviors.len() > 32 {
        problems.push("contributes.behaviors 最多 32 个".to_string());
    }
    let mut behavior_ids = BTreeSet::new();
    for (i, b) in c.behaviors.iter().enumerate() {
        let field = format!("contributes.behaviors[{i}]");
        if !is_slug(&b.id, 1, 40) {
            problems.push(format!("{field}.id「{}」不合法", b.id));
        } else if !behavior_ids.insert(b.id.as_str()) {
            problems.push(format!("{field}.id「{}」重复", b.id));
        }
        if !matches!(b.on.as_str(), "click" | "dblclick" | "idle" | "hover") {
            problems.push(format!(
                "{field}.on「{}」不受支持（click / dblclick / idle / hover）",
                b.on
            ));
        }
        check_file(&format!("{field}.entry"), &b.entry, &mut problems);
    }

    if let Some(ai) = &c.ai {
        if let Some(p) = &ai.persona {
            check_file("contributes.ai.persona", p, &mut problems);
        }
        if ai.tools.len() > 32 {
            problems.push("contributes.ai.tools 最多 32 个".to_string());
        }
        for (i, t) in ai.tools.iter().enumerate() {
            check_file(&format!("contributes.ai.tools[{i}]"), t, &mut problems);
        }
        if ai.skills.len() > 32 {
            problems.push("contributes.ai.skills 最多 32 个".to_string());
        }
        for (i, s) in ai.skills.iter().enumerate() {
            check_dir(&format!("contributes.ai.skills[{i}]"), s, &mut problems);
        }
    }

    if let Some(rt) = &m.runtime {
        if let Some(entry) = &rt.entry {
            check_file("runtime.entry", entry, &mut problems);
        }
        let mut seen = BTreeSet::new();
        for perm in &rt.permissions {
            if !seen.insert(perm.as_str()) {
                problems.push(format!("runtime.permissions 里重复声明了「{perm}」"));
            } else if !validate_permission(perm) {
                problems.push(format!(
                    "runtime.permissions 里的「{perm}」不在宿主白名单内（可用：{}）",
                    PERMISSIONS
                        .iter()
                        .map(|(id, _, _, _)| *id)
                        .collect::<Vec<_>>()
                        .join(" / ")
                ));
            }
        }
        let needs_http = seen.contains("http:fetch");
        let hosts = rt
            .network
            .as_ref()
            .map(|n| n.allowed_hosts.as_slice())
            .unwrap_or(&[]);
        if needs_http && hosts.is_empty() {
            problems.push(
                "声明了 http:fetch 但没有 network.allowedHosts（默认不允许访问任何域名）".into(),
            );
        }
        if !needs_http && !hosts.is_empty() {
            problems.push("声明了 network.allowedHosts 但没有 http:fetch 权限".into());
        }
        if hosts.len() > 50 {
            problems.push("network.allowedHosts 最多 50 个".to_string());
        }
        let mut host_seen = BTreeSet::new();
        for host in hosts {
            if let Err(e) = validate_host(host) {
                problems.push(format!("network.allowedHosts「{host}」不合法：{e}"));
            } else if !host_seen.insert(host.to_ascii_lowercase()) {
                problems.push(format!("network.allowedHosts「{host}」重复"));
            }
        }
        let mut cmd_seen = BTreeSet::new();
        for cmd in &rt.commands {
            let ok = {
                let mut parts = cmd.splitn(2, ':');
                match (parts.next(), parts.next()) {
                    (Some(a), Some(b)) => {
                        is_slug(a, 1, 32)
                            && is_slug(b, 1, 40)
                            && a.chars().all(|c| {
                                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'
                            })
                            && b.chars().all(|c| {
                                c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'
                            })
                    }
                    _ => false,
                }
            };
            if !ok {
                problems.push(format!(
                    "runtime.commands「{cmd}」不合法（形如 weather:get，小写字母数字）"
                ));
            } else if !cmd_seen.insert(cmd.as_str()) {
                problems.push(format!("runtime.commands 里重复声明了「{cmd}」"));
            }
        }
    }

    problems
}

/// 扫描并校验整包（不解压全部文件，只读 ext.json 与图标）
fn scan_archive(archive: &Archive) -> Result<ScannedPackage, String> {
    let limits = archive.limits();
    if archive.total_uncompressed() > limits.max_total {
        return Err(format!(
            "包解压后约 {} MB，超过上限 {} MB",
            archive.total_uncompressed() / (1024 * 1024),
            limits.max_total / (1024 * 1024)
        ));
    }

    let mut problems = Vec::new();
    // 第一遍：原始路径合法性（在剥离前缀之前检查，防止 `../evil/ext.json` 靠前缀洗白）
    for entry in archive.entries() {
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            problems.push(format!("包内不允许符号链接：{}", entry.name));
            continue;
        }
        if !zipread::is_safe_relative(&entry.name) {
            problems.push(format!("包内路径不安全：{}", entry.name));
            continue;
        }
        if let Err(e) = validate_rel_path(&entry.name) {
            problems.push(format!("包内路径不安全（{}）：{e}", entry.name));
        }
    }
    if !problems.is_empty() {
        return Err(errs(problems));
    }

    let prefix = detect_prefix(archive);

    let mut index = PackageIndex::default();
    let mut entries = Vec::new();
    let mut seen_lower = BTreeSet::new();
    for entry in archive.entries() {
        if entry.is_dir() {
            continue;
        }
        let rel = match &prefix {
            Some(p) => match entry.name.strip_prefix(p.as_str()) {
                Some(rest) => rest.to_string(),
                None => {
                    problems.push(format!("包里有杂物不在顶层目录下：{}", entry.name));
                    continue;
                }
            },
            None => entry.name.clone(),
        };
        if let Err(e) = validate_rel_path(&rel) {
            problems.push(format!("包内路径不安全（{rel}）：{e}"));
            continue;
        }
        if !seen_lower.insert(rel.to_lowercase()) {
            problems.push(format!("包内有重复路径（Windows 下大小写不敏感）：{rel}"));
            continue;
        }
        if index.files.contains_key(&rel) {
            problems.push(format!("包内有重复文件：{rel}"));
            continue;
        }
        if index.dirs.contains(&rel) {
            problems.push(format!("包内路径冲突：「{rel}」既是文件又是目录"));
            continue;
        }
        // 文件 / 目录同名冲突：`a` 是文件时 `a/b` 无法落地
        let mut cur = rel.as_str();
        while let Some((parent, _)) = cur.rsplit_once('/') {
            if index.files.contains_key(parent) {
                problems.push(format!("包内路径冲突：「{parent}」既是文件又是目录"));
                break;
            }
            cur = parent;
        }
        index.add_file(&rel, entry.uncompressed_size);
        entries.push((rel, entry.name.clone(), entry.uncompressed_size));
    }
    if !problems.is_empty() {
        return Err(errs(problems));
    }

    if !index.has_file("ext.json") {
        return Err(
            "包根目录缺少 ext.json（.petpack 应是 zip，ext.json 放在根目录；也支持整包只有一层同名目录）"
                .to_string(),
        );
    }
    let manifest_raw_name = raw_path(&prefix, "ext.json");
    let manifest_size = archive
        .get(&manifest_raw_name)
        .map(|e| e.uncompressed_size)
        .unwrap_or(0);
    if manifest_size as usize > MAX_MANIFEST_BYTES {
        return Err(format!(
            "ext.json 有 {} KB，超过上限 {} KB",
            manifest_size / 1024,
            MAX_MANIFEST_BYTES / 1024
        ));
    }
    let raw = archive.read(&manifest_raw_name)?;
    let text = String::from_utf8(raw).map_err(|_| "ext.json 不是 UTF-8 文本".to_string())?;
    let manifest: Manifest = serde_json::from_str(&text)
        .map_err(|e| format!("ext.json 解析失败（字段名区分大小写，未知字段会被拒绝）：{e}"))?;

    let mut problems = validate_manifest(&manifest, &index);
    if !problems.is_empty() {
        return Err(errs(problems));
    }

    // 契约文件（`contract: "widget.json"`）安装期就解析校验一遍，避免装上才发现无效
    for (i, widget) in manifest.contributes.widgets.iter().enumerate() {
        let Some(Value::String(rel)) = &widget.contract else {
            continue;
        };
        let Ok(norm) = normalize_declared(rel) else {
            continue;
        };
        let raw_name = raw_path(&prefix, &norm);
        match archive.read(&raw_name) {
            Ok(bytes) if bytes.len() <= 16 * 1024 => {
                match serde_json::from_slice::<Value>(&bytes) {
                    Ok(value) => {
                        let kind = format!("contrib:{}:{}", manifest.id, widget.id);
                        if let Err(e) = crate::widget_ai::validate_declared_contract(
                            &value,
                            &widget.id,
                            &kind,
                            &widget.title,
                        ) {
                            problems
                                .push(format!("contributes.widgets[{i}].contract 文件不合法：{e}"));
                        }
                    }
                    Err(e) => problems.push(format!(
                        "contributes.widgets[{i}].contract 文件不是合法 JSON：{e}"
                    )),
                }
            }
            Ok(_) => problems.push(format!(
                "contributes.widgets[{i}].contract 文件超过 16 KB 上限"
            )),
            Err(_) => {}
        }
    }
    if !problems.is_empty() {
        return Err(errs(problems));
    }

    // 图标魔数检查（声明了就必须是一张可显示的 png / jpeg / webp）
    if let Some(icon) = &manifest.icon {
        let norm = normalize_declared(icon).unwrap_or_default();
        let raw = raw_path(&prefix, &norm);
        if let Ok(bytes) = archive.read(&raw) {
            if bytes.len() > MAX_ICON_BYTES {
                problems.push(format!(
                    "icon 文件 {} KB，超过上限 {} KB",
                    bytes.len() / 1024,
                    MAX_ICON_BYTES / 1024
                ));
            } else if image_mime(&bytes).is_none() {
                problems.push("icon 必须是 PNG / JPEG / WebP 图片".to_string());
            }
        }
    }
    // AI 工具声明（A4）：contributes.ai.tools 文件必须是合法的声明式工具清单
    if let Some(ai) = &manifest.contributes.ai {
        for rel in &ai.tools {
            let norm = normalize_declared(rel).unwrap_or_default();
            let raw_name = raw_path(&prefix, &norm);
            match archive.read(&raw_name) {
                Ok(bytes) => {
                    if bytes.len() as u64 > crate::ai_tools::MAX_AI_TOOL_FILE_BYTES {
                        problems.push(format!(
                            "contributes.ai.tools「{norm}」有 {} KB，超过上限 {} KB",
                            bytes.len() / 1024,
                            crate::ai_tools::MAX_AI_TOOL_FILE_BYTES / 1024
                        ));
                    } else {
                        match String::from_utf8(bytes) {
                            Ok(text) => {
                                if let Err(err) =
                                    crate::ai_tools::validate_ai_tools_text(&manifest, &text)
                                {
                                    problems.push(format!("contributes.ai.tools「{norm}」：{err}"));
                                }
                            }
                            Err(_) => problems
                                .push(format!("contributes.ai.tools「{norm}」不是 UTF-8 文本")),
                        }
                    }
                }
                Err(err) => problems.push(format!("读不到 contributes.ai.tools「{norm}」：{err}")),
            }
        }
    }
    if !problems.is_empty() {
        return Err(errs(problems));
    }

    let manifest_json = serde_json::to_string(&manifest).map_err(|e| e.to_string())?;
    Ok(ScannedPackage {
        manifest,
        manifest_json,
        prefix,
        index,
        entries,
    })
}

/// 把贡献项翻译成一句句中文摘要（预览、列表卡片用）
fn highlights_of(m: &Manifest) -> Vec<String> {
    let mut out = Vec::new();
    let c = &m.contributes;
    if let Some(skin) = &c.skin {
        out.push(format!("皮肤（{}）", skin.renderer));
    }
    if let Some(dock) = &c.dock {
        let items: usize = dock.groups.iter().map(|g| g.items.len()).sum();
        out.push(format!("快捷通道 {} 组 / {} 项", dock.groups.len(), items));
    }
    if !c.widgets.is_empty() {
        out.push(format!("声明式小工具 {} 个", c.widgets.len()));
    }
    if !c.behaviors.is_empty() {
        out.push(format!("交互行为 {} 个", c.behaviors.len()));
    }
    if let Some(ai) = &c.ai {
        let mut parts = Vec::new();
        if ai.persona.is_some() {
            parts.push("人格".to_string());
        }
        if !ai.tools.is_empty() {
            parts.push(format!("工具 {}", ai.tools.len()));
        }
        if !ai.skills.is_empty() {
            parts.push(format!("技能 {}", ai.skills.len()));
        }
        out.push(format!("AI 贡献（{}）", parts.join("、")));
    }
    out
}

fn author_name(m: &Manifest) -> Option<String> {
    m.author.as_ref().map(|a| a.name.clone())
}

fn permissions_of(m: &Manifest) -> Vec<PermissionInfo> {
    m.runtime
        .as_ref()
        .map(|rt| {
            rt.permissions
                .iter()
                .filter_map(|p| permission_info(p))
                .collect()
        })
        .unwrap_or_default()
}

/* -------------------------------------------------------------------------- */
/* 读盘 / 打包 / 解包                                                          */
/* -------------------------------------------------------------------------- */

fn read_extension_icon(dir: &Path, manifest: &Manifest) -> Option<String> {
    let icon = manifest.icon.as_deref()?;
    let norm = normalize_declared(icon).ok()?;
    if norm.ends_with('/') {
        return None;
    }
    let mut path = dir.to_path_buf();
    for seg in norm.split('/') {
        path.push(seg);
    }
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() as usize > MAX_ICON_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    image_data_url(&bytes)
}

/// 构造一个 store 方式（不压缩）的 zip。扩展包上限 100 MB，导出时 store 足够且零依赖。
pub fn build_package_zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, String> {
    if files.is_empty() {
        return Err("包内没有文件".to_string());
    }
    if files.len() > u16::MAX as usize {
        return Err("包内文件太多".to_string());
    }
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, body) in files {
        let name_bytes = name.as_bytes();
        if name_bytes.is_empty() || name_bytes.len() > u16::MAX as usize {
            return Err(format!("文件名长度不合法：{name}"));
        }
        if body.len() > u32::MAX as usize {
            return Err(format!("文件过大：{name}"));
        }
        let crc = crc32fast::hash(body);
        let offset = out.len() as u32;
        let size = body.len() as u32;

        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes()); // local header
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8
        out.extend_from_slice(&0u16.to_le_bytes()); // store
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(body);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes()); // central header
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0x0800u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

/// 一次预览（纯函数，不碰盘 / 数据库）
fn preview_from_bytes(data: &[u8]) -> Result<(ExtensionPreview, ScannedPackage), String> {
    let package_bytes = data.len() as u64;
    let archive = Archive::open_with_limits(data.to_vec(), PACKAGE_LIMITS)?;
    let scanned = scan_archive(&archive)?;
    let m = &scanned.manifest;

    let icon_data_url = match &m.icon {
        Some(icon) => {
            let norm = normalize_declared(icon).map_err(|e| format!("icon 路径不合法：{e}"))?;
            let raw = raw_path(&scanned.prefix, &norm);
            let bytes = archive.read(&raw).unwrap_or_default();
            image_data_url(&bytes)
        }
        None => None,
    };

    let file_count = scanned.index.files.len();
    let unpacked_bytes = archive.total_uncompressed();
    let preview = ExtensionPreview {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        kind: m.kind.as_str().to_string(),
        author: author_name(m),
        description: m.description.clone(),
        license: m.license.as_ref().map(|l| l.spdx.clone()),
        tags: m.tags.clone(),
        permissions: permissions_of(m),
        requires: m.requires.clone(),
        file_count,
        unpacked_bytes,
        package_bytes,
        icon_data_url,
        highlights: highlights_of(m),
        installed_version: None,
        is_upgrade: false,
        warnings: Vec::new(),
    };
    Ok((preview, scanned))
}

/// 解包安装到 `root/<id>`（纯文件操作，不碰数据库）
pub struct UnpackedExtension {
    pub manifest: Manifest,
    pub manifest_json: String,
    pub dir: PathBuf,
    pub replaced: bool,
}

pub fn unpack_into(root: &Path, data: Vec<u8>) -> Result<UnpackedExtension, String> {
    let archive = Archive::open_with_limits(data, PACKAGE_LIMITS)?;
    let scanned = scan_archive(&archive)?;
    let manifest = scanned.manifest.clone();
    validate_id(&manifest.id).map_err(|e| format!("扩展 id 不合法：{e}"))?;

    std::fs::create_dir_all(root).map_err(|e| format!("建扩展目录失败：{e}"))?;
    let target = root.join(&manifest.id);
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let staging = root.join(format!(".staging-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("建临时目录失败：{e}"))?;

    let written = (|| -> Result<(), String> {
        // ext.json 写规范化后的版本（与库里存的一致）
        std::fs::write(staging.join("ext.json"), scanned.manifest_json.as_bytes())
            .map_err(|e| format!("写入 ext.json 失败：{e}"))?;
        for (rel, raw, _) in &scanned.entries {
            if rel == "ext.json" {
                continue;
            }
            // rel 已通过 validate_rel_path：逐段拼接，不做任何路径字符串解析
            let mut dest = staging.clone();
            for seg in rel.split('/') {
                dest.push(seg);
            }
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("建目录失败（{}）：{e}", parent.display()))?;
            }
            let bytes = archive.read(raw)?;
            std::fs::write(&dest, &bytes).map_err(|e| format!("写入 {rel} 失败：{e}"))?;
        }
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }

    let backup = root.join(format!(".old-{}-{}-{seq}", manifest.id, std::process::id()));
    let had_old = target.exists();
    if had_old {
        let _ = std::fs::remove_dir_all(&backup);
        std::fs::rename(&target, &backup).map_err(|e| format!("替换旧版本失败：{e}"))?;
    }
    if let Err(e) = std::fs::rename(&staging, &target) {
        if had_old {
            let _ = std::fs::rename(&backup, &target);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("落地扩展目录失败：{e}"));
    }
    if had_old {
        let _ = std::fs::remove_dir_all(&backup);
    }

    Ok(UnpackedExtension {
        manifest,
        manifest_json: scanned.manifest_json,
        dir: target,
        replaced: had_old,
    })
}

/* -------------------------------------------------------------------------- */
/* 安装 / 列表 / 启停 / 卸载 / 导出                                             */
/* -------------------------------------------------------------------------- */

fn summary_of(
    manifest: &Manifest,
    dir: &Path,
    enabled: bool,
    source: &str,
    installed_at: i64,
) -> ExtensionSummary {
    ExtensionSummary {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        kind: manifest.kind.as_str().to_string(),
        author: author_name(manifest),
        description: manifest.description.clone(),
        license: manifest.license.as_ref().map(|l| l.spdx.clone()),
        tags: manifest.tags.clone(),
        enabled,
        source: source.to_string(),
        installed_at,
        dir: dir.to_string_lossy().into_owned(),
        permissions: permissions_of(manifest),
        icon_data_url: read_extension_icon(dir, manifest),
        highlights: highlights_of(manifest),
    }
}

struct Row {
    manifest: Manifest,
    dir: PathBuf,
    source: String,
    installed_at: i64,
}

fn query_row_by_id(id: &str) -> Result<Option<Row>, String> {
    let conn = crate::store::lock()?;
    let mut stmt = conn
        .prepare(
            "SELECT manifest, dir, source, installed_at FROM extensions
             WHERE id = ?1 AND source IN ('local', 'workshop', 'builtin', 'dev')",
        )
        .map_err(|e| format!("查扩展失败：{e}"))?;
    let mut rows = stmt.query([id]).map_err(|e| format!("查扩展失败：{e}"))?;
    let Some(row) = rows.next().map_err(|e| format!("读扩展失败：{e}"))? else {
        return Ok(None);
    };
    let manifest_json: String = row.get(0).map_err(|e| e.to_string())?;
    let dir: String = row.get(1).map_err(|e| e.to_string())?;
    let source: String = row.get(2).map_err(|e| e.to_string())?;
    let installed_at: i64 = row.get(3).map_err(|e| e.to_string())?;
    let manifest: Manifest =
        serde_json::from_str(&manifest_json).map_err(|e| format!("扩展 {id} 的清单损坏：{e}"))?;
    Ok(Some(Row {
        manifest,
        dir: PathBuf::from(dir),
        source,
        installed_at,
    }))
}

/// 列出全部通用扩展（本地安装 + 将来创意工坊）
pub fn list_extensions<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<ExtensionSummary>, String> {
    let _ = app;
    let rows: Vec<(String, String, String, i64, String, i64)> = {
        let conn = crate::store::lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, manifest, dir, enabled, source, installed_at FROM extensions
                 WHERE source IN ('local', 'workshop', 'builtin', 'dev')
                 ORDER BY name COLLATE NOCASE, id",
            )
            .map_err(|e| format!("查扩展列表失败：{e}"))?;
        let mapped = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })
            .map_err(|e| format!("查扩展列表失败：{e}"))?;
        mapped.filter_map(|r| r.ok()).collect::<Vec<_>>()
    };

    let mut out = Vec::new();
    for (id, manifest_json, dir, enabled, source, installed_at) in rows {
        let Ok(manifest) = serde_json::from_str::<Manifest>(&manifest_json) else {
            log::warn!("扩展 {id} 的清单在库里读不出来，跳过");
            continue;
        };
        out.push(summary_of(
            &manifest,
            Path::new(&dir),
            enabled != 0,
            &source,
            installed_at,
        ));
    }
    Ok(out)
}

/// 已启用的通用扩展（含清单、目录、安装时间）
///
/// 皮肤库 / 通道池等宿主功能用它读取声明式贡献（`contributes.skin` / `contributes.dock`）。
/// `.petwidget` 小工具包走自己的索引，不在这里。
pub fn enabled_general() -> Vec<(Manifest, PathBuf, i64)> {
    let rows: Vec<(String, String, i64)> = {
        let Ok(conn) = crate::store::lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT manifest, dir, installed_at FROM extensions
             WHERE source IN ('local', 'workshop', 'builtin', 'dev') AND enabled = 1
             ORDER BY installed_at, id",
        ) else {
            return Vec::new();
        };
        let Ok(mapped) = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        }) else {
            return Vec::new();
        };
        mapped.filter_map(Result::ok).collect()
    };
    let mut out = Vec::new();
    for (manifest_json, dir, installed_at) in rows {
        match serde_json::from_str::<Manifest>(&manifest_json) {
            Ok(manifest) => out.push((manifest, PathBuf::from(dir), installed_at)),
            Err(err) => log::warn!("扩展清单在库里读不出来，跳过贡献：{err}"),
        }
    }
    out
}

/// 启动时确保官方内置扩展写入目录与索引
///
/// - 只写入/更新 `source = 'builtin'` 的记录；保留用户之前的启停选择（不重置 `enabled`）
/// - 若同 id 已被用户手动安装的扩展占用，则跳过内置版本，不覆盖用户数据
/// - 内置清单走与 `.petpack` 相同的 `validate_manifest` 校验，常量写错在启动日志里直接暴露
pub fn ensure_builtin_extensions<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    let root = crate::petwidget::extensions_root(app)?;
    let now = now_secs();
    for (declared_id, raw) in BUILTIN_EXTENSIONS {
        let manifest: Manifest = match serde_json::from_str(raw) {
            Ok(m) => m,
            Err(err) => {
                log::error!("内置扩展 {declared_id} 清单解析失败：{err}");
                continue;
            }
        };
        let files: &[(&str, &str)] = BUILTIN_FILES
            .iter()
            .find(|(ext_id, _)| ext_id == declared_id)
            .map(|(_, files)| *files)
            .unwrap_or(&[]);
        let mut index = PackageIndex {
            files: BTreeMap::new(),
            dirs: BTreeSet::new(),
        };
        index.add_file("ext.json", raw.len() as u64);
        for (rel, content) in files {
            index.add_file(rel, content.len() as u64);
        }
        let problems = validate_manifest(&manifest, &index);
        if !problems.is_empty() {
            log::error!("内置扩展 {declared_id} 校验失败：{}", errs(problems));
            continue;
        }
        let id = manifest.id.clone();
        let dir = root.join(&id);
        if let Err(err) = std::fs::create_dir_all(&dir) {
            log::warn!("创建内置扩展目录失败（{}）：{err}", dir.display());
            continue;
        }
        if let Err(err) = std::fs::write(dir.join("ext.json"), raw) {
            log::warn!("写入内置扩展清单失败（{id}）：{err}");
            continue;
        }
        for (rel, content) in files {
            let target = dir.join(rel);
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(err) = std::fs::write(&target, content) {
                log::warn!("写入内置扩展文件失败（{id}/{rel}）：{err}");
            }
        }
        let conn = crate::store::lock()?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT source FROM extensions WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .ok();
        match existing.as_deref() {
            Some("builtin") => {
                conn.execute(
                    "UPDATE extensions SET name = ?2, type = ?3, dir = ?4, version = ?5, manifest = ?6
                     WHERE id = ?1 AND source = 'builtin'",
                    rusqlite::params![
                        manifest.id,
                        manifest.name,
                        manifest.kind.as_str(),
                        dir.to_string_lossy(),
                        manifest.version,
                        raw.trim()
                    ],
                )
                .map_err(|e| format!("更新内置扩展索引失败：{e}"))?;
            }
            Some(_) => {
                log::warn!("扩展 id「{id}」已被用户扩展占用，跳过内置版本");
            }
            None => {
                conn.execute(
                    "INSERT INTO extensions (id, name, type, dir, version, manifest, enabled, source, workshop_id, installed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 'builtin', NULL, ?7)",
                    rusqlite::params![
                        manifest.id,
                        manifest.name,
                        manifest.kind.as_str(),
                        dir.to_string_lossy(),
                        manifest.version,
                        raw.trim(),
                        now
                    ],
                )
                .map_err(|e| format!("写入内置扩展索引失败：{e}"))?;
            }
        }
    }
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* E3 开发模式：本地目录加载 + 轮询热重载                                       */
/* -------------------------------------------------------------------------- */

const KV_DEV_DIRS: &str = "ext_dev_dirs";

fn dev_dirs() -> Vec<String> {
    crate::store::kv_get(KV_DEV_DIRS)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .unwrap_or_default()
}

fn save_dev_dirs(dirs: &[String]) -> Result<(), String> {
    let raw = serde_json::to_string(dirs).map_err(|e| format!("保存开发目录失败：{e}"))?;
    crate::store::kv_set(KV_DEV_DIRS, &raw).map_err(|e| format!("保存开发目录失败：{e}"))
}

/// 扫描本地扩展目录：读 ext.json + 建索引 + 走与 .petpack 相同的校验
fn dev_scan(dir: &Path) -> Result<(Manifest, String, PackageIndex), String> {
    let manifest_path = dir.join("ext.json");
    let meta =
        std::fs::metadata(&manifest_path).map_err(|e| format!("目录里没有可读的 ext.json：{e}"))?;
    if meta.len() as usize > MAX_MANIFEST_BYTES {
        return Err("ext.json 过大".to_string());
    }
    let raw =
        std::fs::read_to_string(&manifest_path).map_err(|e| format!("读 ext.json 失败：{e}"))?;
    let manifest: Manifest =
        serde_json::from_str(&raw).map_err(|e| format!("ext.json 解析失败：{e}"))?;

    let mut index = PackageIndex {
        files: BTreeMap::new(),
        dirs: BTreeSet::new(),
    };
    index.add_file("ext.json", raw.len() as u64);
    let mut stack = vec![dir.to_path_buf()];
    let mut count = 1usize;
    while let Some(current) = stack.pop() {
        let entries = std::fs::read_dir(&current)
            .map_err(|e| format!("读目录失败（{}）：{e}", current.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            let rel = path
                .strip_prefix(dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if ft.is_dir() {
                index.dirs.insert(rel);
                stack.push(path);
            } else if ft.is_file() {
                count += 1;
                if count > MAX_FILES {
                    return Err(format!("目录文件数超过上限（{MAX_FILES}）"));
                }
                if rel != "ext.json" {
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    index.add_file(&rel, size);
                }
            }
        }
    }
    let problems = validate_manifest(&manifest, &index);
    if !problems.is_empty() {
        return Err(errs(problems));
    }
    Ok((manifest, raw, index))
}

/// 添加（或刷新）一个开发目录；不复制文件，直接读取该目录
pub fn dev_add<R: Runtime>(app: &AppHandle<R>, dir: &Path) -> Result<ExtensionSummary, String> {
    let raw_canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let canonical = strip_verbatim_path(&raw_canonical);
    if !canonical.is_dir() {
        return Err(format!("开发目录不存在：{}", canonical.display()));
    }
    let (manifest, raw, _) = dev_scan(&canonical)?;
    let id = manifest.id.clone();
    {
        let conn = crate::store::lock()?;
        let existing: Option<String> = conn
            .query_row(
                "SELECT source FROM extensions WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .ok();
        if let Some(source) = existing.as_deref() {
            if source != "dev" {
                return Err(format!(
                    "扩展 id「{id}」已被现有扩展占用（source={source}），请换一个 id"
                ));
            }
        }
        conn.execute(
            "INSERT INTO extensions (id, name, type, dir, version, manifest, enabled, source, workshop_id, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 'dev', NULL, ?7)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name, type = excluded.type, dir = excluded.dir,
               version = excluded.version, manifest = excluded.manifest",
            rusqlite::params![
                manifest.id,
                manifest.name,
                manifest.kind.as_str(),
                canonical.to_string_lossy(),
                manifest.version,
                raw.trim(),
                now_secs()
            ],
        )
        .map_err(|e| format!("写入开发扩展索引失败：{e}"))?;
    }
    let dir_text = strip_verbatim_path(&canonical)
        .to_string_lossy()
        .to_string();
    let mut dirs = dev_dirs();
    if !dirs.iter().any(|d| d == &dir_text) {
        dirs.push(dir_text);
        save_dev_dirs(&dirs)?;
    }
    crate::library::allow_asset_dir(app, &canonical);
    log::info!("开发模式：已加载目录 {}（{id}）", canonical.display());
    Ok(summary_of(&manifest, &canonical, true, "dev", now_secs()))
}

/// 移除开发目录记录（不删磁盘文件）
pub fn dev_remove<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    let dir: Option<String> = {
        let conn = crate::store::lock()?;
        let row: Option<String> = conn
            .query_row(
                "SELECT dir FROM extensions WHERE id = ?1 AND source = 'dev'",
                [id],
                |row| row.get(0),
            )
            .ok();
        if row.is_none() {
            return Err("开发目录扩展不存在".to_string());
        }
        conn.execute(
            "DELETE FROM extensions WHERE id = ?1 AND source = 'dev'",
            [id],
        )
        .map_err(|e| format!("移除开发扩展失败：{e}"))?;
        row
    };
    if let Some(dir) = dir {
        let dirs: Vec<String> = dev_dirs().into_iter().filter(|d| d != &dir).collect();
        save_dev_dirs(&dirs)?;
    }
    let _ = app;
    log::info!("开发模式：已移除 {id}");
    Ok(())
}

/// 重新读取开发目录（清单或脚本改动）：校验通过才更新索引
pub fn dev_reload_inner(id: &str) -> Result<(ExtensionSummary, String), String> {
    let dir: String = {
        let conn = crate::store::lock()?;
        conn.query_row(
            "SELECT dir FROM extensions WHERE id = ?1 AND source = 'dev'",
            [id],
            |row| row.get(0),
        )
        .map_err(|_| format!("开发目录扩展不存在：{id}"))?
    };
    let dir_path = PathBuf::from(&dir);
    let (manifest, raw, _) = dev_scan(&dir_path)?;
    if manifest.id != id {
        return Err(format!(
            "ext.json 的 id 已改成 {}（原 {id}），请重新添加开发目录",
            manifest.id
        ));
    }
    {
        let conn = crate::store::lock()?;
        conn.execute(
            "UPDATE extensions SET name = ?2, type = ?3, dir = ?4, version = ?5, manifest = ?6
             WHERE id = ?1 AND source = 'dev'",
            rusqlite::params![
                manifest.id,
                manifest.name,
                manifest.kind.as_str(),
                dir,
                manifest.version,
                raw.trim()
            ],
        )
        .map_err(|e| format!("更新开发扩展索引失败：{e}"))?;
    }
    Ok((
        summary_of(&manifest, &dir_path, true, "dev", now_secs()),
        manifest.name,
    ))
}

/// 手动 / 轮询触发的热重载（由调用方负责广播事件）
pub fn dev_reload<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<ExtensionSummary, String> {
    let (summary, name) = dev_reload_inner(id)?;
    let _ = app;
    log::info!("开发模式：已热重载「{name}」({id})");
    Ok(summary)
}

/// 轮询检测开发目录变化；返回本次重载的扩展 id 列表
pub fn dev_poll_once() -> Vec<String> {
    let rows: Vec<(String, String)> = {
        let Ok(conn) = crate::store::lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, dir FROM extensions WHERE source = 'dev' AND enabled = 1 ORDER BY id",
        ) else {
            return Vec::new();
        };
        let Ok(mapped) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) else {
            return Vec::new();
        };
        mapped.flatten().collect()
    };
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());

    let mut reloaded = Vec::new();
    for (id_ref, dir_ref) in &rows {
        let id = id_ref.clone();
        let dir = dir_ref.clone();
        let Ok((manifest, raw, index)) = dev_scan(Path::new(&dir)) else {
            continue;
        };
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        id.hash(&mut hasher);
        raw.hash(&mut hasher);
        for (rel, size) in &index.files {
            rel.hash(&mut hasher);
            size.hash(&mut hasher);
            if let Ok(meta) = std::fs::metadata(Path::new(&dir).join(rel)) {
                if let Ok(mtime) = meta.modified() {
                    if let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH) {
                        dur.as_millis().hash(&mut hasher);
                    }
                }
            }
        }
        index.dirs.hash(&mut hasher);
        for d in &index.dirs {
            if let Ok(meta) = std::fs::metadata(Path::new(&dir).join(d)) {
                if let Ok(mtime) = meta.modified() {
                    if let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH) {
                        dur.as_millis().hash(&mut hasher);
                    }
                }
            }
        }
        let _ = manifest;
        let fingerprint = hasher.finish();
        if !seen.contains_key(&id) {
            seen.insert(id.clone(), fingerprint);
            continue;
        }
        if seen.get(&id) == Some(&fingerprint) {
            continue;
        }
        if dev_reload_inner(&id).is_ok() {
            seen.insert(id.clone(), fingerprint);
            reloaded.push(id);
        }
    }
    seen.retain(|id, _| rows_is_dev(id, &rows));
    reloaded
}

fn rows_is_dev(id: &str, rows: &[(String, String)]) -> bool {
    rows.iter().any(|(rid, _)| rid == id)
}

/// 去掉 Windows verbatim 前缀（与 library 同口径，避免路径展示出现 \\?\）
fn strip_verbatim_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// 安装前预览：读盘 + 解包校验，返回人类可读的权限与摘要（不落盘）
pub fn inspect_extension(path: &Path) -> Result<ExtensionPreview, String> {
    check_package_file(path)?;
    let data = std::fs::read(path).map_err(|e| format!("读文件失败：{e}"))?;
    let (mut preview, scanned) = preview_from_bytes(&data)?;
    let id = &scanned.manifest.id;

    // 同 id 已被小工具包（.petwidget）占用时直接说清，别等点了安装才失败
    if let Ok(conn) = crate::store::lock() {
        let existing_source: Option<String> = conn
            .query_row("SELECT source FROM extensions WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .ok();
        if let Some(source) = existing_source {
            if source == "petwidget" {
                return Err(format!(
                    "扩展 id「{id}」已被一个 .petwidget 小工具包占用，请换一个 id"
                ));
            }
            if source == "builtin" {
                return Err(format!("扩展 id「{id}」是官方内置扩展，不能覆盖安装"));
            }
        }
    }
    if let Ok(Some(row)) = query_row_by_id(id) {
        preview.installed_version = Some(row.manifest.version.clone());
        preview.is_upgrade = true;
        if row.manifest.version == scanned.manifest.version {
            preview
                .warnings
                .push("已安装相同版本，继续会覆盖重装".to_string());
        }
    }
    Ok(preview)
}

fn check_package_file(path: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("读不到这个文件：{e}"))?;
    if !meta.is_file() {
        return Err("请选择一个 .petpack 文件".to_string());
    }
    if meta.len() > MAX_PACKAGE_BYTES {
        return Err(format!(
            "包体 {} MB，超过上限 {} MB",
            meta.len() / (1024 * 1024),
            MAX_PACKAGE_BYTES / (1024 * 1024)
        ));
    }
    if meta.len() < 100 {
        return Err("这个文件太小，不像一个 .petpack 包".to_string());
    }
    Ok(())
}

/// 安装（或升级）一个 `.petpack`
pub fn install_extension<R: Runtime>(
    app: &AppHandle<R>,
    path: &Path,
) -> Result<ExtensionSummary, String> {
    check_package_file(path)?;
    let data = std::fs::read(path).map_err(|e| format!("读文件失败：{e}"))?;
    // 先校验一遍拿 id，再确认 id 没被小工具包占用（避免写完目录才发现冲突）
    let (_, scanned) = preview_from_bytes(&data)?;
    let id = scanned.manifest.id.clone();
    if let Ok(conn) = crate::store::lock() {
        let existing_source: Option<String> = conn
            .query_row(
                "SELECT source FROM extensions WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .ok();
        if let Some(source) = existing_source {
            if source == "petwidget" {
                return Err(format!(
                    "扩展 id「{id}」已被一个 .petwidget 小工具包占用，请换一个 id"
                ));
            }
            if source == "builtin" {
                return Err(format!("扩展 id「{id}」是官方内置扩展，不能覆盖安装"));
            }
        }
    }

    let root = crate::petwidget::extensions_root(app)?;
    let unpacked = unpack_into(&root, data)?;
    let manifest = unpacked.manifest;
    let dir = unpacked.dir;
    let now = now_secs();
    {
        let conn = crate::store::lock()?;
        conn.execute(
            "INSERT INTO extensions (id, name, type, dir, version, manifest, enabled, source, workshop_id, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 'local', NULL, ?7)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               type = excluded.type,
               dir = excluded.dir,
               version = excluded.version,
               manifest = excluded.manifest,
               enabled = 1,
               source = 'local',
               installed_at = excluded.installed_at",
            rusqlite::params![
                manifest.id,
                manifest.name,
                manifest.kind.as_str(),
                dir.to_string_lossy(),
                manifest.version,
                unpacked.manifest_json,
                now
            ],
        )
        .map_err(|e| format!("写入扩展索引失败：{e}"))?;
    }
    log::info!(
        "扩展已安装：{} v{}（{}，{}）",
        manifest.id,
        manifest.version,
        manifest.kind.as_str(),
        if unpacked.replaced {
            "覆盖升级"
        } else {
            "新装"
        }
    );
    Ok(summary_of(&manifest, &dir, true, SOURCE_LOCAL, now))
}

/// 启用 / 禁用（只改索引状态；E0 阶段没有加载运行逻辑）
pub fn set_extension_enabled<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    enabled: bool,
) -> Result<ExtensionSummary, String> {
    let _ = app;
    validate_id(id).map_err(|e| format!("扩展 id 不合法：{e}"))?;
    let existing = query_row_by_id(id)?.ok_or_else(|| "扩展不存在".to_string())?;
    {
        let conn = crate::store::lock()?;
        let changed = conn
            .execute(
                "UPDATE extensions SET enabled = ?1 WHERE id = ?2 AND source IN ('local', 'workshop', 'builtin', 'dev')",
                rusqlite::params![if enabled { 1 } else { 0 }, id],
            )
            .map_err(|e| format!("更新扩展状态失败：{e}"))?;
        if changed == 0 {
            return Err("扩展不存在".to_string());
        }
    }
    log::info!("扩展 {id}：{}", if enabled { "启用" } else { "禁用" });
    Ok(summary_of(
        &existing.manifest,
        &existing.dir,
        enabled,
        &existing.source,
        existing.installed_at,
    ))
}

/// 卸载：删索引 + 删 `extensions/<id>` 目录（只允许删自己的直接子目录）
pub fn uninstall_extension<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<(), String> {
    validate_id(id).map_err(|e| format!("扩展 id 不合法：{e}"))?;
    {
        let conn = crate::store::lock()?;
        let source: Option<String> = conn
            .query_row("SELECT source FROM extensions WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .ok();
        if source.as_deref() == Some("builtin") {
            return Err("官方内置扩展不能卸载，只能在扩展页禁用".to_string());
        }
        if source.as_deref() == Some("dev") {
            return Err("开发目录扩展请在扩展页「移除开发目录」".to_string());
        }
        let changed = conn
            .execute(
                "DELETE FROM extensions WHERE id = ?1 AND source IN ('local', 'workshop')",
                [id],
            )
            .map_err(|e| format!("删扩展记录失败：{e}"))?;
        if changed == 0 {
            return Err("扩展不存在（或属于小工具包，请在扩展小工具处卸载）".to_string());
        }
    }
    let root = crate::petwidget::extensions_root(app)?;
    let dir = root.join(id);
    if dir.parent() != Some(root.as_path()) {
        return Err("扩展目录不在 extensions 下，已拒绝删除".to_string());
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("删扩展目录失败：{e}"))?;
    }
    // E1：一并清理授权记忆与扩展自己的数据目录（uninstall 必须卸干净）
    if let Ok(conn) = crate::store::lock() {
        if let Err(err) = conn.execute("DELETE FROM extension_grants WHERE extension_id = ?1", [id])
        {
            log::warn!("清理扩展 {id} 的授权失败：{err}");
        }
    }
    if let Ok(base) = crate::paths::app_data_dir(app) {
        let data_root = base.join("extension-data");
        let data_dir = data_root.join(id);
        if data_dir.parent() == Some(data_root.as_path()) && data_dir.exists() {
            if let Err(err) = std::fs::remove_dir_all(&data_dir) {
                log::warn!("清理扩展 {id} 的数据目录失败：{err}");
            }
        }
    }
    log::info!("扩展已卸载：{id}");
    Ok(())
}

fn collect_files_for_pack(
    dir: &Path,
    rel: &str,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let here = if rel.is_empty() {
        dir.to_path_buf()
    } else {
        let mut p = dir.to_path_buf();
        for seg in rel.split('/') {
            p.push(seg);
        }
        p
    };
    let mut children: Vec<_> = std::fs::read_dir(&here)
        .map_err(|e| format!("读目录失败（{}）：{e}", here.display()))?
        .filter_map(|r| r.ok())
        .collect();
    children.sort_by_key(|e| e.file_name());
    for child in children {
        let name = child.file_name().to_string_lossy().into_owned();
        let child_rel = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let meta = std::fs::symlink_metadata(child.path())
            .map_err(|e| format!("读文件信息失败（{child_rel}）：{e}"))?;
        if meta.file_type().is_symlink() {
            return Err(format!("扩展目录里有符号链接，拒绝导出：{child_rel}"));
        }
        if meta.is_dir() {
            collect_files_for_pack(dir, &child_rel, out)?;
        } else if meta.is_file() {
            validate_rel_path(&child_rel)
                .map_err(|e| format!("扩展目录里文件名不合法（{child_rel}）：{e}"))?;
            out.push((child_rel, child.path()));
            if out.len() > MAX_FILES {
                return Err(format!("扩展文件数超过上限 {MAX_FILES}"));
            }
        }
    }
    Ok(())
}

/// 把已安装的扩展重新打包成 `.petpack` 写到 `target`
pub fn export_extension<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    target: &Path,
) -> Result<u64, String> {
    validate_id(id).map_err(|e| format!("扩展 id 不合法：{e}"))?;
    let row = query_row_by_id(id)?.ok_or_else(|| "扩展不存在".to_string())?;
    let root = crate::petwidget::extensions_root(app)?;
    if row.dir.parent() != Some(root.as_path()) {
        return Err("扩展目录不在 extensions 下，拒绝导出".to_string());
    }
    if !row.dir.is_dir() {
        return Err("扩展目录不存在".to_string());
    }

    let mut found = Vec::new();
    collect_files_for_pack(&row.dir, "", &mut found)?;
    let manifest_json = serde_json::to_string(&row.manifest).map_err(|e| e.to_string())?;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    files.push(("ext.json".to_string(), manifest_json.into_bytes()));
    let mut total = 0u64;
    for (rel, path) in found {
        if rel == "ext.json" {
            continue;
        }
        let meta = std::fs::metadata(&path).map_err(|e| format!("读文件失败（{rel}）：{e}"))?;
        if meta.len() > MAX_ENTRY_BYTES {
            return Err(format!("文件过大：{rel}"));
        }
        total = total.saturating_add(meta.len());
        if total > MAX_UNPACKED_BYTES - files[0].1.len() as u64 {
            return Err("扩展总大小超过打包上限".to_string());
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("读文件失败（{rel}）：{e}"))?;
        files.push((rel, bytes));
    }
    let bytes = build_package_zip(&files)?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(format!(
            "打包结果 {} MB，超过上限 {} MB",
            bytes.len() / (1024 * 1024),
            MAX_PACKAGE_BYTES / (1024 * 1024)
        ));
    }
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("建输出目录失败：{e}"))?;
        }
    }
    std::fs::write(target, &bytes).map_err(|e| format!("写文件失败：{e}"))?;
    log::info!("扩展已导出：{id} -> {}", target.display());
    Ok(bytes.len() as u64)
}

/* -------------------------------------------------------------------------- */
/* E4a：皮肤 / 通道包导出与 GitHub 链接下载                                       */
/* -------------------------------------------------------------------------- */

/// FNV-1a 64 位短哈希（8 位十六进制），用于导出包的稳定 id 后缀
fn short_hash_hex(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")[..8].to_string()
}

/// 皮肤导出后的扩展 id：`com.desktoppet.skin.<皮肤 id slug>`（固定，重复导入按覆盖升级处理）
fn skin_export_id(skin_id: &str) -> String {
    let slug: String = skin_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    let slug: String = if slug.is_empty() {
        "export".to_string()
    } else {
        slug.chars().take(40).collect()
    };
    format!("com.desktoppet.skin.{slug}")
}

/// 写一个已生成的 `.petpack` 到目标路径（自动建上级目录）
fn write_pack_file(target: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("建输出目录失败：{e}"))?;
        }
    }
    std::fs::write(target, bytes).map_err(|e| format!("写文件失败：{e}"))
}

/// 把一名皮肤库记录打包成 `.petpack` 字节（纯函数，便于单测）
///
/// - 读取皮肤素材目录（拒绝符号链接与不合法文件名），跳过目录里已有的 `ext.json`；
/// - 图标取库缩略图（PNG / JPEG / WebP 且 ≤ 1 MB），复制为 `pack-icon.*`，同时作为
///   `contributes.skin.thumbnail`；
/// - 生成后用 `preview_from_bytes` 自检一遍，确保导出的包一定能重新安装。
pub fn build_skin_pack(
    record: &crate::library::SkinRecord,
    icon: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    if record.extension_id.is_some() {
        return Err("该皮肤由扩展提供，请在扩展列表导出对应扩展".to_string());
    }
    let dir = Path::new(&record.dir);
    if !dir.is_dir() {
        return Err(format!("皮肤素材目录不存在：{}", record.dir));
    }
    let mut found = Vec::new();
    collect_files_for_pack(dir, "", &mut found)?;

    let icon_ext = icon.and_then(|bytes| {
        if bytes.len() > MAX_ICON_BYTES || image_mime(bytes).is_none() {
            return None;
        }
        image_mime(bytes).map(|mime| match mime {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            _ => "webp",
        })
    });
    let icon_name = icon_ext.map(|ext| format!("pack-icon.{ext}"));
    let mut root = serde_json::json!({
        "schemaVersion": SCHEMA_VERSION,
        "id": skin_export_id(&record.id),
        "name": record.name,
        "version": "1.0.0",
        "description": format!("由 Hi-DesktopPet 导出的皮肤「{}」", record.name),
        "tags": ["skin"],
        "type": "skin",
        "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": API_VERSION },
        "contributes": {
            "skin": {
                "renderer": record.skin_type.as_str(),
                "entry": record.entry.replace('\\', "/")
            }
        }
    });
    if let Some(name) = &icon_name {
        root["icon"] = Value::String(name.clone());
        root["contributes"]["skin"]["thumbnail"] = Value::String(name.clone());
    }
    let manifest: Manifest =
        serde_json::from_value(root).map_err(|e| format!("皮肤清单构造失败：{e}"))?;
    let manifest_json = serde_json::to_string(&manifest).map_err(|e| e.to_string())?;

    let mut files: Vec<(String, Vec<u8>)> =
        vec![("ext.json".to_string(), manifest_json.into_bytes())];
    if let (Some(name), Some(bytes)) = (&icon_name, icon) {
        files.push((name.clone(), bytes.to_vec()));
    }
    let mut total = files.iter().map(|(_, b)| b.len() as u64).sum::<u64>();
    for (rel, path) in found {
        if rel == "ext.json" || Some(&rel) == icon_name.as_ref() {
            continue;
        }
        let meta = std::fs::metadata(&path).map_err(|e| format!("读文件失败（{rel}）：{e}"))?;
        if meta.len() > MAX_ENTRY_BYTES {
            return Err(format!("文件过大：{rel}"));
        }
        total = total.saturating_add(meta.len());
        if total > MAX_UNPACKED_BYTES {
            return Err(format!(
                "皮肤素材总大小超过打包上限（{} MB）",
                MAX_UNPACKED_BYTES / (1024 * 1024)
            ));
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("读文件失败（{rel}）：{e}"))?;
        files.push((rel, bytes));
    }
    let bytes = build_package_zip(&files)?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(format!(
            "打包结果 {} MB，超过上限 {} MB",
            bytes.len() / (1024 * 1024),
            MAX_PACKAGE_BYTES / (1024 * 1024)
        ));
    }
    preview_from_bytes(&bytes).map_err(|e| format!("导出的皮肤包未通过自检：{e}"))?;
    Ok(bytes)
}

/// 把当前（或指定）皮肤导出为 `.petpack` 写到 `target`，返回字节数
pub fn export_skin_pack<R: Runtime>(
    app: &AppHandle<R>,
    skin_id: Option<&str>,
    target: &Path,
) -> Result<u64, String> {
    let _ = app;
    let id = match skin_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => id.to_string(),
        None => crate::commands::config::get_config()?
            .current_skin
            .ok_or_else(|| "当前没有可用皮肤，请先在皮肤页选择一个皮肤".to_string())?,
    };
    let record = crate::library::get(&id)?.ok_or_else(|| format!("皮肤不存在：{id}"))?;
    if record.extension_id.is_some() {
        return Err("当前皮肤由扩展提供，请在扩展列表中导出对应扩展".to_string());
    }
    let icon: Option<Vec<u8>> = record.thumb_path.as_deref().and_then(|p| {
        let path = Path::new(p);
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_ICON_BYTES as u64 {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        image_mime(&bytes)?;
        Some(bytes)
    });
    let bytes = build_skin_pack(&record, icon.as_deref())?;
    write_pack_file(target, &bytes)?;
    log::info!("皮肤已导出为扩展包：{id} -> {}", target.display());
    Ok(bytes.len() as u64)
}

/// 把用户通道池（可按分组）打包成 dockPack 的 `.petpack` 字节（纯函数，便于单测）
///
/// - 跳过扩展贡献的条目（id 以 `ext:` 开头）；`folder` 统一导出为 `file`（扩展通道包没有 folder 类型）；
/// - `app` 的启动参数 `args` 不在扩展包格式里，导出后丢失（边界见 docs/04 §16）；
/// - 本地存在的图标文件（PNG / JPEG / WebP / ICO，单张 ≤ 512 KB，最多 40 张）复制进 `assets/`。
pub fn build_dock_pack(
    items: &[crate::dock::DockItem],
    group: Option<&str>,
) -> Result<(Vec<u8>, usize), String> {
    let wanted = group.map(str::trim).filter(|g| !g.is_empty());
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut icon_count = 0usize;
    let mut icon_bytes = 0u64;
    let mut total_items = 0usize;
    for item in items {
        if item.id.starts_with("ext:") {
            continue;
        }
        if let Some(g) = wanted {
            if item.group_name.trim() != g {
                continue;
            }
        }
        let kind = match item.kind.as_str() {
            "url" => "url",
            "app" => "app",
            "file" | "folder" => "file",
            other => {
                return Err(format!(
                    "通道条目「{}」的类型 {other} 暂不支持导出",
                    item.label
                ))
            }
        };
        let group_name = if item.group_name.trim().is_empty() {
            "默认".to_string()
        } else {
            item.group_name.trim().to_string()
        };
        let index = match groups.iter().position(|(name, _)| name == &group_name) {
            Some(i) => i,
            None => {
                groups.push((group_name, Vec::new()));
                groups.len() - 1
            }
        };
        let mut obj = Map::new();
        obj.insert("type".to_string(), Value::String(kind.to_string()));
        obj.insert("label".to_string(), Value::String(item.label.clone()));
        obj.insert("target".to_string(), Value::String(item.target.clone()));
        if let Some(icon_path) = item
            .icon
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let path = Path::new(icon_path);
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            let allowed_ext = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "ico");
            if allowed_ext && path.is_absolute() {
                if let Ok(meta) = std::fs::symlink_metadata(path) {
                    if meta.is_file()
                        && meta.len() <= 512 * 1024
                        && icon_count < 40
                        && icon_bytes + meta.len() <= 8 * 1024 * 1024
                    {
                        if let Ok(bytes) = std::fs::read(path) {
                            icon_count += 1;
                            icon_bytes += meta.len();
                            let rel = format!("assets/icon-{icon_count}.{ext}");
                            files.push((rel.clone(), bytes));
                            obj.insert("icon".to_string(), Value::String(rel));
                        }
                    }
                }
            }
        }
        total_items += 1;
        groups[index].1.push(Value::Object(obj));
    }
    if total_items == 0 {
        return Err(match wanted {
            Some(g) => format!("分组「{g}」里没有可导出的通道条目"),
            None => "没有可导出的通道条目（扩展贡献的条目不会导出）".to_string(),
        });
    }
    if groups.len() > 20 {
        return Err(format!(
            "通道分组有 {} 个，超过扩展包上限 20 组",
            groups.len()
        ));
    }
    for (name, list) in &groups {
        if list.len() > 200 {
            return Err(format!(
                "分组「{name}」有 {} 个条目，超过扩展包上限 200 项",
                list.len()
            ));
        }
    }
    let group_values: Vec<Value> = groups
        .into_iter()
        .map(|(name, list)| serde_json::json!({ "name": name, "items": list }))
        .collect();
    let scope = match wanted {
        Some(g) => g.to_string(),
        None => "all".to_string(),
    };
    let hash = short_hash_hex(&scope);
    let id = format!("com.desktoppet.dock.{hash}");
    let name = match wanted {
        Some(g) => format!("通道包 · {g}"),
        None => format!("通道包（{total_items} 项）"),
    };
    let manifest_json = serde_json::json!({
        "schemaVersion": SCHEMA_VERSION,
        "id": id,
        "name": name,
        "version": "1.0.0",
        "description": format!("由 Hi-DesktopPet 通道池导出的通道包（{total_items} 个条目）"),
        "tags": ["dock"],
        "type": "dockPack",
        "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": API_VERSION },
        "contributes": { "dock": { "groups": group_values } }
    });
    let manifest: Manifest =
        serde_json::from_value(manifest_json).map_err(|e| format!("通道包清单构造失败：{e}"))?;
    let manifest_text = serde_json::to_string(&manifest).map_err(|e| e.to_string())?;
    let mut all: Vec<(String, Vec<u8>)> =
        vec![("ext.json".to_string(), manifest_text.into_bytes())];
    all.extend(files);
    let bytes = build_package_zip(&all)?;
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(format!(
            "打包结果 {} MB，超过上限 {} MB",
            bytes.len() / (1024 * 1024),
            MAX_PACKAGE_BYTES / (1024 * 1024)
        ));
    }
    preview_from_bytes(&bytes).map_err(|e| format!("导出的通道包未通过自检：{e}"))?;
    Ok((bytes, total_items))
}

/// 导出通道包为 `.petpack` 写到 `target`，返回字节数
pub fn export_dock_pack(target: &Path, group: Option<&str>) -> Result<u64, String> {
    let items = crate::dock::list()?;
    let (bytes, _count) = build_dock_pack(&items, group)?;
    write_pack_file(target, &bytes)?;
    log::info!("通道包已导出 -> {}", target.display());
    Ok(bytes.len() as u64)
}

/* ---- 从 GitHub Release / Issue 链接下载 .petpack ---- */

/// `.petpack` 下载允许的主机：仅 GitHub 站点及其内容分发域
pub fn github_download_host_allowed(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    matches!(
        host.as_str(),
        "github.com" | "www.github.com" | "codeload.github.com"
    ) || host.ends_with(".githubusercontent.com")
}

fn downloads_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let base = crate::paths::app_data_dir(app)?;
    Ok(base.join("downloads"))
}

/// 只保留最新的 `keep` 个下载包，其余删除（仅处理 downloads 里的 `petpack-*.petpack`）
fn prune_downloads(dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("petpack-") && name.ends_with(".petpack")) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            if !meta.is_file() {
                return None;
            }
            Some((
                meta.modified().unwrap_or(std::time::UNIX_EPOCH),
                entry.path(),
            ))
        })
        .collect();
    entries.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    for (_, path) in entries.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

/// 从 GitHub Release / Issue 附件直链下载 `.petpack`，保存到数据目录 `downloads/`
///
/// 只接受 github.com / *.githubusercontent.com 的 HTTPS 地址并跟随最多 6 次跳转；
/// 下载后不再信任内容，调用方仍需走 `inspect_extension` → 用户确认 → `install_extension`。
pub fn download_github_pack<R: Runtime>(app: &AppHandle<R>, url: &str) -> Result<String, String> {
    let raw = url.trim();
    if raw.is_empty() {
        return Err("请填写 .petpack 下载链接".to_string());
    }
    let parsed = crate::petwidget::parse_https(raw)?;
    if !github_download_host_allowed(&parsed.host) {
        return Err(format!(
            "只支持从 GitHub 下载 .petpack（github.com / *.githubusercontent.com），当前主机：{}",
            parsed.host
        ));
    }
    if !parsed.path.to_ascii_lowercase().contains(".petpack") {
        return Err(
            "链接看起来不是 .petpack 文件：请粘贴 Release 资源或 Issue 附件的直链".to_string(),
        );
    }
    let bytes = crate::netget::get_following(
        &parsed,
        MAX_PACKAGE_BYTES as usize,
        6,
        &github_download_host_allowed,
    )?;
    if bytes.is_empty() {
        return Err("下载结果为空（链接可能指向了空文件）".to_string());
    }
    if bytes.len() as u64 > MAX_PACKAGE_BYTES {
        return Err(format!(
            "下载文件 {} MB，超过上限 {} MB",
            bytes.len() / (1024 * 1024),
            MAX_PACKAGE_BYTES / (1024 * 1024)
        ));
    }
    let dir = downloads_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("建下载目录失败：{e}"))?;
    prune_downloads(&dir, 10);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut file = dir.join(format!("petpack-{now_ms}.petpack"));
    let mut n = 1;
    while file.exists() && n <= 50 {
        file = dir.join(format!("petpack-{now_ms}-{n}.petpack"));
        n += 1;
    }
    std::fs::write(&file, &bytes).map_err(|e| format!("写下载文件失败：{e}"))?;
    log::info!(
        "已下载扩展包：{raw} -> {}（{} 字节）",
        file.display(),
        bytes.len()
    );
    Ok(file.to_string_lossy().into_owned())
}

/// 删除下载到 `downloads/` 的临时 .petpack（预览取消 / 安装完成后调用；只删该目录里的 petpack-*.petpack）
pub fn discard_download<R: Runtime>(app: &AppHandle<R>, path: &str) -> Result<(), String> {
    let Ok(dir) = downloads_dir(app) else {
        return Ok(());
    };
    let target = Path::new(path);
    let Some(name) = target.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    if !(name.starts_with("petpack-") && name.ends_with(".petpack")) {
        return Ok(());
    }
    let Some(parent) = target.parent() else {
        return Ok(());
    };
    let same = match (std::fs::canonicalize(parent), std::fs::canonicalize(&dir)) {
        (Ok(a), Ok(b)) => a == b,
        _ => parent == dir,
    };
    if same {
        let _ = std::fs::remove_file(target);
    }
    Ok(())
}

/* -------------------------------------------------------------------------- */
/* 旧 skins/<id>/skin.json 兼容扫描                                            */
/* -------------------------------------------------------------------------- */

/// 扫描目录下的旧格式皮肤（每个子目录含 skin.json）
pub fn scan_legacy_skins_in(root: &Path) -> Vec<LegacySkin> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let dir = entry.path();
        let manifest_path = dir.join("skin.json");
        let Ok(meta) = std::fs::symlink_metadata(&manifest_path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if !meta.is_file() || meta.len() > 512 * 1024 {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&manifest_path) else {
            log::warn!("旧皮肤 {} 的 skin.json 读不出来，跳过", dir.display());
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            log::warn!("旧皮肤 {} 的 skin.json 不是合法 JSON，跳过", dir.display());
            continue;
        };
        let dir_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let str_of = |key: &str| v.get(key).and_then(|x| x.as_str()).map(str::to_string);
        let id = str_of("id").unwrap_or_else(|| dir_name.clone());
        let name = str_of("name").unwrap_or_else(|| id.clone());
        let skin_type = str_of("type").unwrap_or_else(|| "unknown".to_string());
        let entry = str_of("entry").unwrap_or_default();
        out.push(LegacySkin {
            id,
            name,
            skin_type,
            entry,
            dir: dir.to_string_lossy().into_owned(),
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// 扫描 `<app_data>/skins/<id>/skin.json`
pub fn scan_legacy_skins<R: Runtime>(app: &AppHandle<R>) -> Vec<LegacySkin> {
    let Ok(base) = crate::paths::app_data_dir(app) else {
        return Vec::new();
    };
    scan_legacy_skins_in(&base.join("skins"))
}

/* -------------------------------------------------------------------------- */
/* 单测                                                                        */
/* -------------------------------------------------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zipread::zipbuilder;

    fn base_manifest_extra() -> &'static str {
        r#"
  "schemaVersion": 1,
  "id": "com.example.demo",
  "name": "演示扩展",
  "version": "1.0.0",
  "author": { "name": "游小侠", "url": "https://example.com" },
  "license": { "spdx": "MIT" },
  "icon": "icon.png",
  "description": "测试用扩展",
  "tags": ["demo"],
  "type": "bundle",
  "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
  "contributes": {
    "widgets": [
      { "id": "pomodoro", "title": "番茄钟", "kind": "builtin.clock",
        "options": { "focusMin": 25 }, "size": { "w": 280, "h": 120 } }
    ]
  },
  "runtime": {
    "permissions": ["pet:read", "notify"],
    "commands": ["demo:hello"]
  }
}
"#
    }

    fn base_manifest() -> String {
        let mut out = String::from("{");
        out.push_str(base_manifest_extra());
        out
    }

    fn png_bytes() -> Vec<u8> {
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        b.extend_from_slice(b"fake-png-body");
        b
    }

    fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
        zipbuilder::stored(files)
    }

    #[test]
    fn valid_package_inspects_and_reports_permissions() {
        let manifest = base_manifest();
        let icon = png_bytes();
        let files = [
            ("ext.json", manifest.as_bytes()),
            ("icon.png", icon.as_slice()),
        ];
        let data = pack(&files);
        let (preview, _scanned) = preview_from_bytes(&data).expect("合法包应通过");
        assert_eq!(preview.id, "com.example.demo");
        assert_eq!(preview.kind, "bundle");
        assert_eq!(preview.permissions.len(), 2);
        assert_eq!(preview.permissions[0].title, "读取宠物状态");
        assert!(preview.icon_data_url.is_some());
        assert_eq!(preview.file_count, 2);
    }

    #[test]
    fn traversal_path_is_rejected() {
        let manifest = base_manifest();
        let data = pack(&[("ext.json", manifest.as_bytes()), ("../evil.txt", b"hi")]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("路径不安全"), "err={err}");
    }

    #[test]
    fn windows_reserved_and_duplicate_paths_are_rejected() {
        let manifest = base_manifest();
        let data = pack(&[("ext.json", manifest.as_bytes()), ("assets/CON.txt", b"x")]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("保留设备名"), "err={err}");

        let data = pack(&[
            ("ext.json", manifest.as_bytes()),
            ("assets/A.png", b"x"),
            ("assets/a.png", b"y"),
        ]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("重复路径"), "err={err}");

        let data = pack(&[
            ("ext.json", manifest.as_bytes()),
            ("a", b"x"),
            ("a/b", b"y"),
        ]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("既是文件又是目录"), "err={err}");
    }

    #[test]
    fn unknown_permission_and_missing_http_hosts_are_rejected() {
        let manifest = base_manifest().replace(
            r#""permissions": ["pet:read", "notify"]"#,
            r#""permissions": ["pet:read", "root:everything"]"#,
        );
        let data = pack(&[("ext.json", manifest.as_bytes())]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("不在宿主白名单内"), "err={err}");

        let manifest = base_manifest().replace(
            r#""permissions": ["pet:read", "notify"]"#,
            r#""permissions": ["http:fetch"]"#,
        );
        let data = pack(&[("ext.json", manifest.as_bytes())]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("allowedHosts"), "err={err}");
    }

    #[test]
    fn script_widget_and_incompatible_version_are_rejected() {
        let manifest = base_manifest().replace(
            r#"{ "id": "pomodoro", "title": "番茄钟", "kind": "builtin.clock",
        "options": { "focusMin": 25 }, "size": { "w": 280, "h": 120 } }"#,
            r#"{ "id": "gauge", "title": "延迟", "kind": "script", "entry": "widget/index.js" }"#,
        );
        let data = pack(&[("ext.json", manifest.as_bytes())]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("指向的文件不存在"), "err={err}");
        let data = pack(&[
            ("ext.json", manifest.as_bytes()),
            ("icon.png", png_bytes().as_slice()),
            (
                "widget/index.js",
                b"bridge.render({ type: 'text', text: 'hi' })",
            ),
        ]);
        preview_from_bytes(&data).expect("脚本型小工具清单 + 入口应通过校验");

        let manifest = base_manifest().replace(">=0.1.0 <2.0.0", ">=9.0.0");
        let data = pack(&[("ext.json", manifest.as_bytes())]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("需要宿主版本"), "err={err}");
    }

    #[test]
    fn declared_paths_must_exist_and_manifest_paths_are_checked() {
        let manifest = base_manifest().replace(
            r#""contributes": {
    "widgets": [
      { "id": "pomodoro", "title": "番茄钟", "kind": "builtin.clock",
        "options": { "focusMin": 25 }, "size": { "w": 280, "h": 120 } }
    ]
  }"#,
            r#""contributes": { "behaviors": [{ "id": "b1", "on": "click", "entry": "behavior/click.js" }] }"#,
        );
        let data = pack(&[("ext.json", manifest.as_bytes())]);
        let err = preview_from_bytes(&data).unwrap_err();
        assert!(err.contains("指向的文件不存在"), "err={err}");

        let data = pack(&[
            ("ext.json", manifest.as_bytes()),
            ("icon.png", png_bytes().as_slice()),
            ("behavior/click.js", b"// noop"),
        ]);
        preview_from_bytes(&data).expect("补齐文件后应通过");
    }

    #[test]
    fn wrapper_folder_is_supported_and_paths_resolve() {
        let manifest = base_manifest();
        let data = pack(&[
            ("demo/ext.json", manifest.as_bytes()),
            ("demo/icon.png", png_bytes().as_slice()),
        ]);
        let (preview, scanned) = preview_from_bytes(&data).expect("单层包装目录应支持");
        assert_eq!(preview.id, "com.example.demo");
        assert_eq!(scanned.manifest.kind, ExtKind::Bundle);
        assert!(scanned.index.has_file("icon.png"));
    }

    #[test]
    fn unpack_roundtrip_and_export_produces_valid_package() {
        let dir = std::env::temp_dir().join(format!("dp-ext-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let manifest = base_manifest();
        let data = pack(&[
            ("ext.json", manifest.as_bytes()),
            ("icon.png", png_bytes().as_slice()),
            ("assets/readme.txt", b"hello"),
        ]);
        let unpacked = unpack_into(&dir, data).expect("解包应成功");
        assert_eq!(unpacked.manifest.id, "com.example.demo");
        assert!(unpacked.dir.join("assets/readme.txt").exists());

        // 用同样的文件重新打包再检查一遍
        let files = vec![
            (
                "ext.json".to_string(),
                unpacked.manifest_json.clone().into_bytes(),
            ),
            ("icon.png".to_string(), png_bytes()),
            ("assets/readme.txt".to_string(), b"hello".to_vec()),
        ];
        let packed = build_package_zip(&files).expect("应能打包");
        let (preview, _) = preview_from_bytes(&packed).expect("导出的包应能再次通过校验");
        assert_eq!(preview.id, "com.example.demo");
        assert_eq!(preview.file_count, 3);

        // 冲突路径不应落地覆盖旧目录
        let bad = pack(&[("ext.json", manifest.as_bytes()), ("../oops.txt", b"x")]);
        assert!(unpack_into(&dir, bad).is_err());
        assert!(unpacked.dir.join("assets/readme.txt").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn semver_ranges_work() {
        assert!(version_satisfies("0.1.0", ">=0.1.0 <2.0.0").unwrap());
        assert!(!version_satisfies("2.0.0", ">=0.1.0 <2.0.0").unwrap());
        assert!(version_satisfies("1.2.3", "^1.0.0").unwrap());
        assert!(!version_satisfies("2.0.0", "^1.0.0").unwrap());
        assert!(version_satisfies("1.2.9", "~1.2.0").unwrap());
        assert!(!version_satisfies("1.3.0", "~1.2.0").unwrap());
        assert!(version_satisfies("1.2.0", "=1.2").unwrap());
        assert!(version_satisfies("1.2.0", "*").unwrap());
        assert!(version_satisfies("1.0.0", ">=1.0.0, <2.0.0").unwrap());
        assert!(version_satisfies("0.1.0", ">=banana").is_err());
    }

    #[test]
    fn host_validation_rejects_bad_patterns() {
        assert!(validate_host("api.open-meteo.com").is_ok());
        assert!(validate_host("*.example.com").is_ok());
        assert!(validate_host("*.com").is_ok());
        for bad in [
            "*",
            ".*.com",
            "https://example.com",
            "example.com/path",
            "example.com:443",
            "a..b",
            "-bad.com",
            "bad-.com",
            "exa mple.com",
            "a.*.com",
        ] {
            assert!(validate_host(bad).is_err(), "{bad} 应拒绝");
        }
        // 保留域名规则：a.*.com 含 * 被拦？strip_prefix("*.") 后 body=a.*.com 含 '*' → 拒
    }

    #[test]
    fn builtin_extensions_are_valid_manifests() {
        for (declared_id, raw) in super::BUILTIN_EXTENSIONS {
            let manifest: super::Manifest =
                serde_json::from_str(raw).unwrap_or_else(|e| panic!("{declared_id} 解析失败：{e}"));
            assert_eq!(&manifest.id, declared_id);
            let mut index = super::PackageIndex {
                files: BTreeMap::new(),
                dirs: BTreeSet::new(),
            };
            index.add_file("ext.json", raw.len() as u64);
            if let Some((_, files)) = super::BUILTIN_FILES
                .iter()
                .find(|(ext_id, _)| ext_id == declared_id)
            {
                for (rel, content) in *files {
                    index.add_file(rel, content.len() as u64);
                }
            }
            let problems = super::validate_manifest(&manifest, &index);
            assert!(problems.is_empty(), "{declared_id} 校验失败：{problems:?}");
        }
        // 官方系统监控拆分为系统状态与磁盘状态两个小工具
        let system = super::BUILTIN_EXTENSIONS
            .iter()
            .find(|(id, _)| *id == "official.system")
            .map(|(_, raw)| serde_json::from_str::<super::Manifest>(raw).unwrap())
            .unwrap();
        let kinds: Vec<&str> = system
            .contributes
            .widgets
            .iter()
            .map(|w| w.kind.as_str())
            .collect();
        assert_eq!(kinds, vec!["builtin.sys", "builtin.disk"]);
        assert!(super::BUILTIN_EXTENSIONS
            .iter()
            .any(|(id, _)| *id == "official.dock"));
    }

    /// 脚手架模板（packages/create-pet-extension/templates/*）必须能通过宿主的真实校验，
    /// 否则用户 `create-pet-extension` 生成的扩展一进「开发目录」就报错。
    #[test]
    fn extension_scaffold_templates_are_valid_manifests() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../packages/create-pet-extension/templates");
        let mut checked = 0;
        for entry in std::fs::read_dir(&root).expect("脚手架模板目录缺失") {
            let dir = entry.expect("读模板目录失败").path();
            if !dir.is_dir() {
                continue;
            }
            let manifest_path = dir.join("ext.json");
            if !manifest_path.exists() {
                continue;
            }
            let raw = std::fs::read_to_string(&manifest_path).expect("读模板 ext.json 失败");
            let manifest: super::Manifest = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("模板 {} 解析失败：{e}", dir.display()));
            let mut index = super::PackageIndex::default();
            index.add_file("ext.json", raw.len() as u64);
            let mut stack = vec![dir.clone()];
            while let Some(current) = stack.pop() {
                for item in std::fs::read_dir(&current)
                    .expect("读模板子目录失败")
                    .flatten()
                {
                    let path = item.path();
                    let Ok(ft) = item.file_type() else { continue };
                    if ft.is_dir() {
                        stack.push(path);
                    } else if ft.is_file() && path != manifest_path {
                        let rel = path
                            .strip_prefix(&dir)
                            .map(|p| p.to_string_lossy().replace('\\', "/"))
                            .unwrap_or_default();
                        let size = item.metadata().map(|m| m.len()).unwrap_or(0);
                        index.add_file(&rel, size);
                    }
                }
            }
            let problems = super::validate_manifest(&manifest, &index);
            assert!(
                problems.is_empty(),
                "模板 {} 校验失败：{problems:?}",
                dir.display()
            );
            checked += 1;
        }
        assert!(checked >= 3, "至少应有 3 个模板，实际 {checked}");

        // 脚手架生成的 ext.json 与「开发目录」使用的校验同一套：图标必须是有效 PNG
        let icon =
            std::fs::read(root.join("widget-script").join("icon.png")).expect("模板 icon.png 缺失");
        assert_eq!(
            super::image_mime(&icon),
            Some("image/png"),
            "模板图标必须是 PNG"
        );
    }

    /// docs/schema 与 SDK 包里的 schema 必须保持一致（否则编辑器补全与宿主校验会分叉）
    #[test]
    fn sdk_schema_matches_docs_schema() {
        let docs = include_str!("../../docs/schema/ext.schema.json");
        let pkg = include_str!("../../packages/pet-extension-types/schema/ext.schema.json");
        assert_eq!(
            docs.trim(),
            pkg.trim(),
            "docs/schema/ext.schema.json 与 packages/pet-extension-types/schema/ext.schema.json 不一致"
        );
        let value: serde_json::Value = serde_json::from_str(docs).expect("schema 不是合法 JSON");
        let kind = &value["properties"]["contributes"]["properties"]["widgets"]["items"]
            ["properties"]["kind"];
        assert!(
            kind.to_string().contains("script"),
            "schema 需要允许脚本型小工具 kind=script"
        );
        assert!(
            value["properties"]["contributes"]["properties"]["widgets"]["items"]["properties"]
                .get("entry")
                .is_some(),
            "schema 需要声明脚本型小工具的 entry 字段"
        );
    }

    fn temp_test_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "desktoppet-test-{tag}-{}-{}",
            std::process::id(),
            now_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建临时目录失败");
        dir
    }

    #[test]
    fn exported_skin_pack_passes_install_scan() {
        let dir = temp_test_dir("skin-pack");
        std::fs::write(dir.join("model.json"), b"{}").unwrap();
        std::fs::create_dir_all(dir.join("tex")).unwrap();
        std::fs::write(dir.join("tex").join("body.png"), b"png").unwrap();
        let record = crate::library::SkinRecord {
            id: "skin-abc123".into(),
            name: "测试皮肤".into(),
            skin_type: crate::skins::SkinType::Static,
            dir: dir.to_string_lossy().into_owned(),
            entry: "model.json".into(),
            spine_version: None,
            expected_major: None,
            animations: vec![],
            actions: vec![],
            added_at: 0,
            frames: None,
            thumb_path: None,
            extension_id: None,
        };
        let bytes = super::build_skin_pack(&record, None).expect("皮肤应能导出");
        let (preview, scanned) =
            super::preview_from_bytes(&bytes).expect("导出的皮肤包必须通过安装扫描");
        assert_eq!(preview.kind, "skin");
        assert_eq!(preview.id, "com.desktoppet.skin.skin-abc123");
        let skin = scanned
            .manifest
            .contributes
            .skin
            .expect("缺少 contributes.skin");
        assert_eq!(skin.renderer, "static");
        assert_eq!(skin.entry, "model.json");
        assert!(skin.thumbnail.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exported_dock_pack_skips_extension_items_and_passes_scan() {
        let dir = temp_test_dir("dock-pack");
        let icon = dir.join("app.png");
        std::fs::write(&icon, b"128x128").unwrap();
        let item =
            |id: &str, label: &str, kind: &str, target: &str, group: &str, icon: Option<&str>| {
                crate::dock::DockItem {
                    id: id.into(),
                    label: label.into(),
                    kind: kind.into(),
                    target: target.into(),
                    args: None,
                    group_name: group.into(),
                    sort: 0,
                    icon: icon.map(str::to_string),
                    hidden: false,
                }
            };
        let icon_text = icon.to_string_lossy().into_owned();
        let items = vec![
            item(
                "ext:official.dock:0:0",
                "GitHub",
                "url",
                "https://github.com",
                "常用",
                None,
            ),
            item(
                "u1",
                "浏览器",
                "app",
                r"C:/Apps/browser.exe",
                "常用",
                Some(&icon_text),
            ),
            item(
                "u2",
                "文档目录",
                "folder",
                r"C:/Users/me/Docs",
                "工作",
                None,
            ),
            item("u3", "必应", "url", "https://www.bing.com", "常用", None),
        ];
        let (bytes, count) = super::build_dock_pack(&items, None).expect("通道包应能导出");
        assert_eq!(count, 3, "扩展条目不应计入导出");
        let (preview, scanned) =
            super::preview_from_bytes(&bytes).expect("导出的通道包必须通过安装扫描");
        assert_eq!(preview.kind, "dockPack");
        assert!(preview.id.starts_with("com.desktoppet.dock."));
        let dock = scanned
            .manifest
            .contributes
            .dock
            .expect("缺少 contributes.dock");
        let total: usize = dock.groups.iter().map(|g| g.items.len()).sum();
        assert_eq!(total, 3);
        let first = &dock.groups[0];
        assert_eq!(first.name, "常用");
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.items[0].kind, "app");
        assert_eq!(first.items[0].icon.as_deref(), Some("assets/icon-1.png"));
        assert_eq!(first.items[1].kind, "url");
        let work = dock
            .groups
            .iter()
            .find(|g| g.name == "工作")
            .expect("缺少工作分组");
        assert_eq!(work.items[0].kind, "file", "folder 应转成 file");

        let (bytes_only, count_only) =
            super::build_dock_pack(&items, Some("工作")).expect("按分组导出");
        assert_eq!(count_only, 1);
        let (_, scanned_only) = super::preview_from_bytes(&bytes_only).unwrap();
        let dock_only = scanned_only.manifest.contributes.dock.unwrap();
        assert_eq!(dock_only.groups.len(), 1);
        assert!(super::build_dock_pack(&items, Some("不存在")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn github_download_hosts_are_restricted() {
        assert!(super::github_download_host_allowed("github.com"));
        assert!(super::github_download_host_allowed(
            "objects.githubusercontent.com"
        ));
        assert!(super::github_download_host_allowed(
            "release-assets.githubusercontent.com"
        ));
        assert!(super::github_download_host_allowed(
            "raw.githubusercontent.com"
        ));
        assert!(!super::github_download_host_allowed("example.com"));
        assert!(!super::github_download_host_allowed("evilgithub.com"));
        assert!(!super::github_download_host_allowed("github.com.evil.com"));
        assert_eq!(
            super::skin_export_id("Skin_ABC"),
            "com.desktoppet.skin.skin-abc"
        );
        assert!(super::skin_export_id("").ends_with(".export"));
        assert_eq!(super::short_hash_hex("abc").len(), 8);
    }

    #[test]
    fn legacy_skin_scan_reads_old_layout() {
        let dir = std::env::temp_dir().join(format!("dp-legacy-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let skin = dir.join("whale_girl");
        std::fs::create_dir_all(&skin).unwrap();
        std::fs::write(
            skin.join("skin.json"),
            r#"{"id":"whale_girl","name":"鲸鱼娘","type":"live2d","entry":"c_0120.model3.json"}"#,
        )
        .unwrap();
        let bad = dir.join("broken");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("skin.json"), "not json").unwrap();
        let found = scan_legacy_skins_in(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "whale_girl");
        assert_eq!(found[0].skin_type, "live2d");
        assert_eq!(found[0].entry, "c_0120.model3.json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base64_encode_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn json_schema_file_is_valid_json() {
        let text = include_str!("../../docs/schema/ext.schema.json");
        let v: Value = serde_json::from_str(text).expect("ext.schema.json 应是合法 JSON");
        assert!(v.get("properties").is_some());
        assert_eq!(
            v.get("properties")
                .and_then(|p| p.get("id"))
                .and_then(|p| p.get("type"))
                .and_then(|t| t.as_str()),
            Some("string")
        );
    }
}
