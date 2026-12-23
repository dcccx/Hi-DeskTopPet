//! 配置读写命令
//!
//! 配置以 JSON 存在 SQLite 的 `kv` 表，键名 `config`。
//! 对外用 camelCase（前端惯例），新增字段一律 `Option` + `#[serde(default)]` 保证旧配置可读。

use std::sync::{OnceLock, RwLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Runtime};

use crate::store;

const CONFIG_KEY: &str = "config";

/// 进程内配置缓存：读路径直接给克隆，不再每次查 SQLite + 反序列化整份 JSON
///
/// 所有写路径（`save` / `reset` / `set_config` / `patch`）都经过本模块，
/// 写库成功后同步刷新缓存，缓存与库始终一致。
static CONFIG_CACHE: OnceLock<RwLock<Option<AppConfig>>> = OnceLock::new();

fn cache_slot() -> &'static RwLock<Option<AppConfig>> {
    CONFIG_CACHE.get_or_init(|| RwLock::new(None))
}

fn cached_config() -> Option<AppConfig> {
    cache_slot()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn update_cache(config: &AppConfig) {
    *cache_slot()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(config.clone());
}

/// 宠物表演 / 随机节奏配置
///
/// 决定「不操作时宠物怎么自己动」，与皮肤素材本身解耦：
/// 随机池和动作由前端 `PetDirector` 按当前皮肤的动作清单现算，这里只存节奏与策略。
/// 全部字段带默认值，旧配置缺这个对象时按 `Default` 走标准档。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PetBehavior {
    /// 是否自动随机播放动作 / 表情
    pub random_enabled: bool,
    /// 随机间隔下限（秒）
    pub min_interval_sec: f64,
    /// 随机间隔上限（秒）
    pub max_interval_sec: f64,
    /// 有独立表情时，随机轮到表情（而不是动作）的概率 0–1
    pub expression_chance: f64,
    /// 手动选的动作 / 表情保持多少秒后让回随机；0 表示一直保持到被替换或回到待机
    pub manual_hold_sec: f64,
}

impl Default for PetBehavior {
    fn default() -> Self {
        Self {
            random_enabled: true,
            min_interval_sec: 9.0,
            max_interval_sec: 26.0,
            expression_chance: 0.5,
            manual_hold_sec: 0.0,
        }
    }
}

impl PetBehavior {
    /// 夹到可用范围，保证前端拿到的一定是合理节奏
    pub fn normalized(mut self) -> Self {
        self.min_interval_sec = if self.min_interval_sec.is_finite() {
            self.min_interval_sec.clamp(4.0, 120.0)
        } else {
            9.0
        };
        self.max_interval_sec = if self.max_interval_sec.is_finite() {
            self.max_interval_sec.clamp(self.min_interval_sec, 300.0)
        } else {
            self.min_interval_sec.max(26.0)
        };
        self.expression_chance = if self.expression_chance.is_finite() {
            self.expression_chance.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.manual_hold_sec = if !self.manual_hold_sec.is_finite() || self.manual_hold_sec <= 0.0 {
            0.0
        } else {
            self.manual_hold_sec.clamp(5.0, 600.0)
        };
        self
    }
}

/// Agent 模式配置（docs/05 §2.1 / §4.3，A3）
///
/// `enabled` 默认 false = 只有聊天模式；用户在聊天窗顶部「聊天 | Agent」显式开启
/// （或直接改配置）后，后端 `agent_call` 才会执行完整工具集。
/// `working_dir` 为空时使用默认目录（`<文档>/DesktopPetWorkspace`，由后端按需创建）。
/// 权限裁决读 `permission_mode`：ask / auto-low / full-auto；危险操作在任何模式下都强制确认。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentConfig {
    /// 是否开启 Agent 模式（默认关闭）
    pub enabled: bool,
    /// 工作目录（绝对路径）；为空 / 空白表示使用默认目录
    pub working_dir: Option<String>,
    /// 单轮最大工具调用步数（防跑飞）
    pub max_steps: u32,
    /// ask（每次操作都确认）/ auto-low（只读自动）/ full-auto（全部自动 + 危险强制确认）
    pub permission_mode: String,
    /// `http_fetch` / `render_page` 允许访问的主机：精确域名或 `*.example.com` 通配（白名单，全局访问关闭时生效）
    pub allowed_hosts: Vec<String>,
    /// 是否允许访问任意主机（全局联网）；开启后改用黑名单 `blocked_hosts`
    pub allow_all_hosts: bool,
    /// `http_fetch` / `render_page` 禁止访问的主机：精确域名或 `*.example.com` 通配（黑名单，仅全局访问开启时生效）
    pub blocked_hosts: Vec<String>,
    /// 是否启用本地记忆工具（`memory_search` / `memory_write`）
    pub memory_enabled: bool,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            working_dir: None,
            max_steps: 24,
            permission_mode: "ask".to_string(),
            allowed_hosts: Vec::new(),
            allow_all_hosts: false,
            blocked_hosts: Vec::new(),
            memory_enabled: true,
        }
    }
}

impl AgentConfig {
    /// 归一化：权限模式只认三个值；步数夹在 4–64；白名单只留合法域名模式
    pub fn normalized(mut self) -> Self {
        self.permission_mode = match self.permission_mode.trim().to_ascii_lowercase().as_str() {
            "auto-low" => "auto-low",
            "full-auto" => "full-auto",
            _ => "ask",
        }
        .to_string();
        self.max_steps = self.max_steps.clamp(4, 64);
        self.working_dir = self
            .working_dir
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(1024).collect());
        self.allowed_hosts = normalize_host_list(&self.allowed_hosts);
        self.blocked_hosts = normalize_host_list(&self.blocked_hosts);
        self
    }
}

/// 归一化主机模式列表：小写去尾点、字符集校验、通配只允许前面的 `*.`、去重、最多 32 条
fn normalize_host_list(raw_hosts: &[String]) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for raw in raw_hosts.iter().take(64) {
        let host = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() || host.len() > 255 {
            continue;
        }
        let valid = host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '*'));
        if !valid || host.contains("..") || hosts.iter().any(|h| h == &host) {
            continue;
        }
        // 通配只允许最前面的 `*.`
        if host.contains('*') && !(host.starts_with("*.") && host[2..].contains('.')) {
            continue;
        }
        hosts.push(host);
        if hosts.len() >= 32 {
            break;
        }
    }
    hosts
}

fn default_true() -> bool {
    true
}

/// MCP 服务器配置（A4：本机 stdio JSON-RPC，按需启动的短连接）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    /// 标识：小写字母 / 数字 / `-`，1–24 字符（也用作暴露工具名前缀）
    pub id: String,
    /// 显示名
    #[serde(default)]
    pub name: String,
    /// 启动命令（可执行文件名或绝对路径；不经 shell）
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            command: String::new(),
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            enabled: true,
        }
    }
}

fn normalize_mcp_servers(raw: Vec<McpServerConfig>) -> Vec<McpServerConfig> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for server in raw.into_iter().take(12) {
        let id = server.id.trim().to_ascii_lowercase();
        let valid_id = (1..=24).contains(&id.chars().count())
            && !id.starts_with('-')
            && !id.ends_with('-')
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !valid_id || !seen.insert(id.clone()) {
            continue;
        }
        let command: String = server.command.trim().chars().take(260).collect();
        if command.is_empty() {
            continue;
        }
        let name = {
            let n = server.name.trim();
            if n.is_empty() {
                id.clone()
            } else {
                n.chars().take(40).collect()
            }
        };
        let args: Vec<String> = server
            .args
            .into_iter()
            .filter(|a| !a.trim().is_empty())
            .take(16)
            .map(|a| a.trim().chars().take(260).collect())
            .collect();
        let env = server
            .env
            .into_iter()
            .filter(|(k, v)| {
                let mut chars = k.chars();
                matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
                    && k.len() <= 48
                    && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && v.len() <= 400
            })
            .take(12)
            .collect();
        out.push(McpServerConfig {
            id,
            name,
            command,
            args,
            env,
            enabled: server.enabled,
        });
    }
    out
}

/// 一条独立的 AI 接入连接（A6）：厂商 / 模型 / 端点 / 是否本地 Ollama
///
/// 密钥不进配置，另存 Windows DPAPI（`ai_key_conn_<id>`；旧版 `ai_key_<provider>` 仍可回退读取）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct AiProfile {
    /// 标识：小写字母 / 数字 / `-`，1–24 字符，首尾不能是 `-`
    pub id: String,
    /// 显示名（≤ 40 字符）
    pub name: String,
    /// pi-ai 的 provider id（deepseek / openai / anthropic / … / custom）
    pub provider: String,
    /// provider 下的 model id；Ollama / 自定义端点时是用户填的模型名
    pub model: String,
    /// 自定义端点（覆盖 provider 默认 baseUrl）
    pub base_url: Option<String>,
    /// 使用本机 Ollama（不需要 API Key）
    pub local_ollama: bool,
}

impl Default for AiProfile {
    fn default() -> Self {
        Self {
            id: "default".to_string(),
            name: "默认连接".to_string(),
            provider: "deepseek".to_string(),
            model: "deepseek-v4-flash".to_string(),
            base_url: None,
            local_ollama: false,
        }
    }
}

/// 连接 id 合法：小写字母 / 数字 / `-`，1–24 字符，首尾不能是 `-`
pub fn valid_profile_id(raw: &str) -> bool {
    let id = raw.trim();
    (1..=24).contains(&id.chars().count())
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// 最多保存的连接数
pub const AI_PROFILES_MAX: usize = 12;
/// 旧配置迁移时生成的默认连接 id
pub const DEFAULT_PROFILE_ID: &str = "default";

fn normalize_profiles(raw: Vec<AiProfile>) -> Vec<AiProfile> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for profile in raw.into_iter().take(AI_PROFILES_MAX) {
        let id = profile.id.trim().to_ascii_lowercase();
        if !valid_profile_id(&id) || !seen.insert(id.clone()) {
            continue;
        }
        let name = {
            let n = profile.name.trim();
            if n.is_empty() {
                format!("连接 {}", out.len() + 1)
            } else {
                n.chars().take(40).collect()
            }
        };
        let provider_raw = profile.provider.trim();
        let provider = if provider_raw.is_empty() {
            AiConfig::default().provider
        } else {
            provider_raw.chars().take(48).collect()
        };
        let model = profile.model.trim().chars().take(160).collect();
        let base_url = profile
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(512).collect());
        out.push(AiProfile {
            id,
            name,
            provider,
            model,
            base_url,
            local_ollama: profile.local_ollama,
        });
    }
    out
}

/// 本地轻量伴侣 AI 配置（docs/05 §12）
///
/// 决定「设置 → AI」里选了什么；API Key 不在配置里，另存 Windows DPAPI
/// （`secret_set`，密钥名 `ai_key_conn_<profileId>`，旧版 `ai_key_<provider>` 作为回退）。
/// 默认关闭：不配置也不影响桌宠任何功能。
///
/// 多连接（A6）：`profiles` 保存所有连接，`active_profile_id` 是全局默认连接；
/// 顶层 `provider / model / base_url / local_ollama` 始终是全局默认连接的镜像（`normalized()` 同步），
/// 兼容所有只读顶层字段的旧代码。旧配置没有 `profiles` 时由顶层字段迁移生成一条 `default`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct AiConfig {
    /// 总开关；关闭时聊天窗不发任何请求
    pub enabled: bool,
    /// pi-ai 的 provider id（deepseek / openai / anthropic / openrouter / …，或 `custom`）
    pub provider: String,
    /// provider 下的 model id；Ollama / 自定义端点时是用户填的模型名
    pub model: String,
    /// 自定义端点（覆盖 provider 默认 baseUrl）；本地 Ollama 省略时用 127.0.0.1:11434/v1
    pub base_url: Option<String>,
    /// 使用本机 Ollama（OpenAI 兼容端点，不需要 API Key）
    pub local_ollama: bool,
    /// 当前人格 id（`personas/<id>.yaml` 或内置 `default` / `whale`）
    pub persona: String,
    /// 聊天窗形态：`panel`（侧边面板 400×600）/ `bubble`（宠物头顶气泡 340 宽）
    pub chat_form: String,
    /// 上下文预算（token）：0 = 自动取所选模型的上下文窗口（`contextWindow`）
    pub context_budget_tokens: u32,
    /// 上下文压缩时保留的最近轮数（1–50，默认 6）
    pub context_keep_turns: u32,
    /// Agent 模式配置（默认关闭；旧配置缺这个对象时按最保守的默认值）
    pub agent: AgentConfig,
    /// MCP 服务器（A4：stdio JSON-RPC；默认空）
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    /// 轻量任务模型（A5 模型分级：定时任务与预算降级使用；空 = 沿用 `model`）
    #[serde(default)]
    pub fast_model: Option<String>,
    /// 每日 token 预算（A5；0 = 不限制）
    #[serde(default)]
    pub daily_token_budget: u32,
    /// 超出每日预算后的动作（A5）：warn（仅提示）/ downgrade（降级小模型）/ stop（停止自动任务）
    #[serde(default)]
    pub budget_action: String,
    /// 全部 AI 接入连接（A6；旧配置首次归一化时由顶层字段迁移生成一条 `default`）
    #[serde(default)]
    pub profiles: Vec<AiProfile>,
    /// 全局默认连接 id（归一后一定指向 `profiles` 里的一条）
    #[serde(default)]
    pub active_profile_id: Option<String>,
    /// 轻量任务模型使用的连接 id（空 = 跟随全局默认连接）
    #[serde(default)]
    pub fast_profile_id: Option<String>,
    /// 对话自动摘要抽取记忆（A5 补遗；默认关闭，会额外消耗 token）
    #[serde(default)]
    pub auto_memory_summary: bool,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "deepseek".to_string(),
            model: "deepseek-v4-flash".to_string(),
            base_url: None,
            local_ollama: false,
            persona: crate::persona::DEFAULT_PERSONA_ID.to_string(),
            chat_form: "panel".to_string(),
            context_budget_tokens: 0,
            context_keep_turns: 6,
            agent: AgentConfig::default(),
            mcp_servers: Vec::new(),
            fast_model: None,
            daily_token_budget: 0,
            budget_action: "warn".to_string(),
            profiles: Vec::new(),
            active_profile_id: None,
            fast_profile_id: None,
            auto_memory_summary: false,
        }
    }
}

/// 端点是否指向本机回环（`127.0.0.1` / `localhost` / `::1`）
pub fn is_loopback_endpoint(url: &str) -> bool {
    let trimmed = url.trim();
    let rest = match trimmed.split_once("://") {
        Some((scheme, rest))
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") =>
        {
            rest
        }
        _ => return false,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(after_bracket) = authority.strip_prefix('[') {
        match after_bracket.split_once(']') {
            Some((host, _)) => host,
            None => return false,
        }
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

impl AiConfig {
    /// 去掉两端空白、截断超长字段；空的 baseUrl 归一成 `None`
    pub fn normalized(mut self) -> Self {
        fn clean(value: &str, max: usize) -> String {
            value.trim().chars().take(max).collect()
        }
        self.provider = clean(&self.provider, 48);
        if self.provider.is_empty() {
            self.provider = AiConfig::default().provider;
        }
        self.model = clean(&self.model, 160);
        self.base_url = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(512).collect());
        // 人格 id 只允许小写字母 / 数字 / - / _；非法值回落默认人格（不因手改配置报错）
        let persona = self.persona.trim().to_ascii_lowercase();
        self.persona = if crate::persona::is_valid_id(&persona) {
            persona
        } else {
            crate::persona::DEFAULT_PERSONA_ID.to_string()
        };
        self.chat_form = if self.chat_form.trim().eq_ignore_ascii_case("bubble") {
            "bubble".to_string()
        } else {
            "panel".to_string()
        };
        if self.context_budget_tokens > 1_000_000 {
            self.context_budget_tokens = 1_000_000;
        }
        if self.context_keep_turns == 0 || self.context_keep_turns > 50 {
            self.context_keep_turns = self.context_keep_turns.clamp(1, 50);
        }
        self.agent = self.agent.normalized();
        let servers = std::mem::take(&mut self.mcp_servers);
        self.mcp_servers = normalize_mcp_servers(servers);
        self.fast_model = self
            .fast_model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.chars().take(160).collect());
        if self.daily_token_budget > crate::usage::MAX_DAILY_BUDGET_TOKENS {
            self.daily_token_budget = crate::usage::MAX_DAILY_BUDGET_TOKENS;
        }
        self.budget_action = crate::usage::normalize_budget_action(&self.budget_action);
        self.normalize_ai_profiles();
        self
    }

    /// 归一化连接列表并保持顶层字段与全局默认连接一致
    fn normalize_ai_profiles(&mut self) {
        let mut profiles = normalize_profiles(std::mem::take(&mut self.profiles));
        if profiles.is_empty() {
            // 旧配置迁移：把顶层字段变成第一条连接
            profiles.push(AiProfile {
                id: DEFAULT_PROFILE_ID.to_string(),
                name: "默认连接".to_string(),
                provider: self.provider.clone(),
                model: self.model.clone(),
                base_url: self.base_url.clone(),
                local_ollama: self.local_ollama,
            });
        }
        let active = self
            .active_profile_id
            .as_deref()
            .map(str::trim)
            .filter(|id| profiles.iter().any(|p| p.id == *id))
            .map(str::to_string)
            .unwrap_or_else(|| profiles[0].id.clone());
        if let Some(profile) = profiles.iter().find(|p| p.id == active) {
            // 顶层字段始终是全局默认连接的镜像
            self.provider = profile.provider.clone();
            self.model = profile.model.clone();
            self.base_url = profile.base_url.clone();
            self.local_ollama = profile.local_ollama;
        }
        self.profiles = profiles;
        self.active_profile_id = Some(active);
        self.fast_profile_id = self
            .fast_profile_id
            .as_deref()
            .map(str::trim)
            .filter(|id| self.profiles.iter().any(|p| p.id == *id))
            .map(str::to_string);
    }

    pub fn profile_by_id(&self, id: &str) -> Option<&AiProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// 取某个连接视角的配置（顶层 provider / model / baseUrl / localOllama 换成该连接）
    ///
    /// 未知或缺失的连接 id 回落到全局默认连接（`self` 顶层字段）。
    pub fn config_for_profile(&self, profile_id: Option<&str>) -> AiConfig {
        let wanted = profile_id.map(str::trim).filter(|id| !id.is_empty());
        if let Some(profile) = wanted.and_then(|id| self.profile_by_id(id)) {
            let mut out = self.clone();
            out.provider = profile.provider.clone();
            out.model = profile.model.clone();
            out.base_url = profile.base_url.clone();
            out.local_ollama = profile.local_ollama;
            out.active_profile_id = Some(profile.id.clone());
            return out;
        }
        self.clone()
    }

    /// 某个连接是否「完全离线」（未知 id 按全局默认连接判定）
    pub fn is_fully_offline_for(&self, profile_id: Option<&str>) -> bool {
        self.config_for_profile(profile_id).is_fully_offline()
    }

    /// 是否「完全离线」模式：本地 Ollama，或自定义端点指向本机回环
    ///
    /// 离线模式下模型请求只发往本机；Agent 的联网工具（http_fetch / render_page / 天气 / 扩展 HTTP 工具 /
    /// MCP 工具）在前端与 Rust 两侧都会被禁用（docs/05 §20）。
    pub fn is_fully_offline(&self) -> bool {
        match self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(url) => is_loopback_endpoint(url),
            None => self.local_ollama,
        }
    }
}

/// 应用配置
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppConfig {
    /// 宠物窗口位置（物理像素）
    pub pet_position: Option<(f64, f64)>,
    /// 宠物缩放
    pub pet_scale: Option<f64>,
    /// 点击穿透
    pub click_through: Option<bool>,
    /// 主题包 id：system / midnight / graphite / paper / sakura
    pub theme: Option<String>,
    /// 当前皮肤 id
    pub current_skin: Option<String>,
    /// **旧字段**：早期把宠物不透明度叫「面板透明度」。
    ///
    /// 保留只为读老配置（升级用户的库里有这个键），新写入一律走 `pet_opacity`。
    /// 读取优先级见 [`AppConfig::pet_opacity`]。
    pub panel_opacity: Option<f64>,
    /// 宠物不透明度 0.3–1.0（M6 第 5 步从 `panel_opacity` 拆出）
    pub pet_opacity: Option<f64>,
    /// 小工具默认不透明度 0.3–1.0（新建实例继承；实例自己的 config 可覆盖）
    pub widget_opacity: Option<f64>,
    /// 是否显示气泡台词
    pub show_bubbles: Option<bool>,
    /// 面板时钟：24 小时制（false 用 12 小时制 + AM/PM）
    pub clock24h: Option<bool>,
    /// 面板时钟：显示秒
    pub clock_seconds: Option<bool>,
    /// 界面语言：`zh-CN` / `en-US`。当前只有中文文案，字段先落地
    pub language: Option<String>,
    /// 启动时只留托盘，不显示宠物
    pub start_minimized: Option<bool>,
    /// 字体大小缩放：设置窗口（1.0 = 标准，0.85–1.5）
    ///
    /// 设置窗口 / 聊天框 / 小组件分开保存：三者窗口形态不同，同一比例在
    /// 400×600 的聊天窗和 220×96 的时钟上可读性完全不一样。
    pub font_scale_settings: Option<f64>,
    /// 字体大小缩放：聊天框（含头顶气泡形态）
    pub font_scale_chat: Option<f64>,
    /// 字体大小缩放：小组件（时钟、系统状态等内置小工具与快捷通道坞）
    pub font_scale_widget: Option<f64>,
    /// 全局快捷键绑定：`{ 动作 id: { keys, enabled } }`
    ///
    /// 用 `Value` 而不是强类型 map：动作表在 `hotkey.rs` 里，加一个动作不该连带改这里；
    /// 而且用户手改配置时多出来的键也不会让整份配置解析失败。
    pub shortcuts: Option<Value>,
    /// 宠物表演节奏：随机动作 / 表情开关、间隔、表情概率、手动保持策略
    ///
    /// `Option` 兼容老配置（缺字段 = 标准档）。前端 patch 时整对象写入；
    /// 对象内部缺的字段由 `PetBehavior` 的 `#[serde(default)]` 补默认。
    pub pet_behavior: Option<PetBehavior>,
    /// 本地 AI 配置（缺字段 / 老配置 = 未设置，前端按默认值展示）
    pub ai: Option<AiConfig>,
}

impl AppConfig {
    /// 按 patch 合并，`null` 表示清除该字段
    fn merge(&mut self, patch: &Value) {
        let Some(obj) = patch.as_object() else { return };
        if let Ok(merged) = serde_json::to_value(&*self) {
            let mut base = merged;
            if let Some(base_obj) = base.as_object_mut() {
                for (k, v) in obj {
                    base_obj.insert(k.clone(), v.clone());
                }
            }
            if let Ok(next) = serde_json::from_value::<AppConfig>(base) {
                *self = next;
            }
        }
    }
}

fn load() -> Result<AppConfig, String> {
    if let Some(hit) = cached_config() {
        return Ok(hit);
    }
    let config = match store::kv_get(CONFIG_KEY) {
        Ok(Some(raw)) => serde_json::from_str(&raw).map_err(|e| format!("配置解析失败: {e}"))?,
        Ok(None) => AppConfig::default(),
        Err(e) => return Err(format!("读取配置失败: {e}")),
    };
    update_cache(&config);
    Ok(config)
}

fn save(config: &AppConfig) -> Result<(), String> {
    let json = serde_json::to_string(config).map_err(|e| format!("配置序列化失败: {e}"))?;
    store::kv_set(CONFIG_KEY, &json).map_err(|e| format!("写入配置失败: {e}"))?;
    update_cache(config);
    Ok(())
}

#[tauri::command]
pub fn get_config() -> Result<AppConfig, String> {
    load()
}

/// 供其它后端模块读取当前配置（窗口布局按 `ai.chatForm` 摆放聊天窗等）
pub(crate) fn load_config() -> Result<AppConfig, String> {
    load()
}

#[tauri::command]
pub fn set_config(config: AppConfig) -> Result<(), String> {
    save(&config)
}

/// 局部更新配置
///
/// 设置页一次只改一两项，用整份覆盖容易把其它窗口刚写的值抹掉
/// （典型竞态：宠物窗口存位置的同时设置页存主题）。放在后端合并可以避免。
#[tauri::command]
pub fn patch_config<R: Runtime>(app: AppHandle<R>, delta: Value) -> Result<AppConfig, String> {
    patch_and_emit(&app, delta)
}

/// 字体大小缩放的最小 / 最大值（1.0 = 标准）
const FONT_SCALE_MIN: f64 = 0.85;
const FONT_SCALE_MAX: f64 = 1.5;
/// 小组件窗口小而固定（时钟 220×96、系统状态 268×132），上限低一档保排版完整
const FONT_SCALE_WIDGET_MAX: f64 = 1.3;

/// 夹到可用范围并按百分位取整；非有限值回落到标准档
fn normalize_font_scale(value: f64, max: f64) -> f64 {
    if !value.is_finite() {
        return 1.0;
    }
    (value.clamp(FONT_SCALE_MIN, max) * 100.0).round() / 100.0
}

/// 内部调用的局部更新（命令层与其它模块共用）
pub fn patch(delta: Value) -> Result<AppConfig, String> {
    let mut config = load()?;
    config.merge(&delta);
    config.pet_behavior = config.pet_behavior.map(PetBehavior::normalized);
    config.ai = config.ai.map(AiConfig::normalized);
    config.font_scale_settings = config
        .font_scale_settings
        .map(|v| normalize_font_scale(v, FONT_SCALE_MAX));
    config.font_scale_chat = config
        .font_scale_chat
        .map(|v| normalize_font_scale(v, FONT_SCALE_MAX));
    config.font_scale_widget = config
        .font_scale_widget
        .map(|v| normalize_font_scale(v, FONT_SCALE_WIDGET_MAX));
    save(&config)?;
    Ok(config)
}

/// 局部更新 + 广播 `config:changed`
///
/// 「谁改了配置」不只一个来源：设置页、右键菜单、宠物窗口存位置。
/// 统一由后端广播，各窗口自己决定要不要响应，避免互相猜测。
pub fn patch_and_emit<R: Runtime>(app: &AppHandle<R>, delta: Value) -> Result<AppConfig, String> {
    let config = patch(delta)?;
    let _ = app.emit("config:changed", &config);
    Ok(config)
}

/// 整份清空配置并广播
///
/// 与 `patch` 的区别是「写默认值」而不是「合并」—— 用于设置页的「恢复全部默认」。
/// 注意只动 `config` 这条 kv，皮肤 / 坞条目 / widget 实例在别的表，不受影响。
pub fn reset<R: Runtime>(app: &AppHandle<R>) -> Result<AppConfig, String> {
    let config = AppConfig::default();
    save(&config)?;
    let _ = app.emit("config:changed", &config);
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::{AgentConfig, AiConfig, AppConfig, PetBehavior};
    use serde_json::json;

    #[test]
    fn merge_only_touches_given_fields() {
        let mut cfg = AppConfig {
            theme: Some("midnight".into()),
            current_skin: Some("a".into()),
            ..Default::default()
        };
        cfg.merge(&json!({ "theme": "sakura" }));
        assert_eq!(cfg.theme.as_deref(), Some("sakura"));
        assert_eq!(
            cfg.current_skin.as_deref(),
            Some("a"),
            "未提及的字段不应被清空"
        );
    }

    #[test]
    fn null_clears_field() {
        let mut cfg = AppConfig {
            theme: Some("midnight".into()),
            ..Default::default()
        };
        cfg.merge(&json!({ "theme": null }));
        assert!(cfg.theme.is_none());
    }

    /// 回归：内部写配置必须用 camelCase 键。
    ///
    /// 曾经在 `skins_activate` 里写成 `current_skin`，`merge` 把它当未知字段丢掉，
    /// 界面显示「当前」而库里没变，重启后回退 —— 排查成本很高，所以钉一条测试。
    #[test]
    fn merge_accepts_camel_case_and_ignores_snake_case() {
        let mut ok = AppConfig::default();
        ok.merge(&json!({ "currentSkin": "abc" }));
        assert_eq!(ok.current_skin.as_deref(), Some("abc"));

        let mut wrong = AppConfig::default();
        wrong.merge(&json!({ "current_skin": "abc" }));
        assert!(
            wrong.current_skin.is_none(),
            "蛇形键会被忽略：出现这种情况说明调用方写错了键名"
        );
    }

    /// 一次 patch 只改一个字段，其它字段要原样保留（多窗口并发写的正确性基础）
    #[test]
    fn merge_keeps_other_fields() {
        let mut cfg = AppConfig {
            pet_scale: Some(1.4),
            current_skin: Some("old".into()),
            ..AppConfig::default()
        };
        cfg.merge(&json!({ "currentSkin": "new" }));
        assert_eq!(cfg.current_skin.as_deref(), Some("new"));
        assert_eq!(cfg.pet_scale, Some(1.4));
    }

    /// 字体缩放三路互不影响，越界值夹回范围，非有限值回落 100%
    #[test]
    fn font_scales_are_clamped_per_window() {
        use super::{normalize_font_scale, FONT_SCALE_MAX, FONT_SCALE_WIDGET_MAX};

        let mut cfg = AppConfig::default();
        cfg.merge(&json!({
            "fontScaleSettings": 1.25,
            "fontScaleChat": 1.1,
            "fontScaleWidget": 1.3
        }));
        assert_eq!(cfg.font_scale_settings, Some(1.25));
        assert_eq!(cfg.font_scale_chat, Some(1.1));
        assert_eq!(cfg.font_scale_widget, Some(1.3));

        cfg.merge(&json!({ "fontScaleChat": 1.05 }));
        assert_eq!(cfg.font_scale_chat, Some(1.05));
        assert_eq!(
            cfg.font_scale_settings,
            Some(1.25),
            "改聊天框字号不能顺手改掉设置窗口的"
        );

        assert_eq!(normalize_font_scale(5.0, FONT_SCALE_MAX), 1.5);
        assert_eq!(normalize_font_scale(5.0, FONT_SCALE_WIDGET_MAX), 1.3);
        assert_eq!(normalize_font_scale(0.1, FONT_SCALE_MAX), 0.85);
        assert_eq!(normalize_font_scale(f64::NAN, FONT_SCALE_MAX), 1.0);
        assert_eq!(normalize_font_scale(1.2, FONT_SCALE_MAX), 1.2);
    }

    #[test]
    fn pet_behavior_defaults_to_standard_and_ignores_missing() {
        let cfg: AppConfig = serde_json::from_value(json!({})).unwrap();
        assert!(cfg.pet_behavior.is_none(), "老配置没有该字段时视为未设置");

        let behavior = PetBehavior::default();
        assert!(behavior.random_enabled);
        assert_eq!(behavior.min_interval_sec, 9.0);
        assert_eq!(behavior.max_interval_sec, 26.0);
        assert_eq!(behavior.expression_chance, 0.5);
        assert_eq!(behavior.manual_hold_sec, 0.0);
    }

    #[test]
    fn pet_behavior_partial_object_fills_defaults() {
        let b: PetBehavior =
            serde_json::from_value(json!({ "randomEnabled": false, "minIntervalSec": 4 })).unwrap();
        assert!(!b.random_enabled);
        assert_eq!(b.min_interval_sec, 4.0);
        assert_eq!(b.max_interval_sec, 26.0, "缺失字段回落默认");
        assert_eq!(b.expression_chance, 0.5);
    }

    #[test]
    fn pet_behavior_normalizes_out_of_range() {
        let b = PetBehavior {
            random_enabled: true,
            min_interval_sec: 200.0,
            max_interval_sec: 1.0,
            expression_chance: 9.0,
            manual_hold_sec: 1.0,
        }
        .normalized();
        assert_eq!(b.min_interval_sec, 120.0);
        assert_eq!(b.max_interval_sec, 120.0, "上限不能低于下限");
        assert_eq!(b.expression_chance, 1.0);
        assert_eq!(b.manual_hold_sec, 5.0, "手动保持要么 0 要么至少 5 秒");

        let zero = PetBehavior {
            manual_hold_sec: -3.0,
            ..PetBehavior::default()
        }
        .normalized();
        assert_eq!(zero.manual_hold_sec, 0.0);
    }

    #[test]
    fn ai_defaults_off_and_keeps_base_url_optional() {
        let cfg: AppConfig = serde_json::from_value(json!({})).unwrap();
        assert!(cfg.ai.is_none(), "老配置没有 ai 字段时视为未设置");

        let ai = AiConfig::default();
        assert!(!ai.enabled, "AI 默认关闭，不配置也不影响其它功能");
        assert_eq!(ai.provider, "deepseek");
        assert_eq!(ai.model, "deepseek-v4-flash");
        assert!(ai.base_url.is_none());
        assert!(!ai.local_ollama);
    }

    #[test]
    fn ai_partial_object_fills_defaults_and_normalizes() {
        let ai = serde_json::from_value::<AiConfig>(json!({
            "enabled": true,
            "provider": "  openai ",
            "model": " gpt-4o ",
            "baseUrl": "   "
        }))
        .unwrap()
        .normalized();
        assert!(ai.enabled);
        assert_eq!(ai.provider, "openai");
        assert_eq!(ai.model, "gpt-4o");
        assert!(ai.base_url.is_none(), "空白 baseUrl 视为未设置");
        assert!(!ai.local_ollama);

        let empty = AiConfig {
            provider: "   ".into(),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(
            empty.provider, "deepseek",
            "空厂商回落默认，避免前端拿到空值"
        );
    }

    #[test]
    fn merge_keeps_ai_object_and_accepts_camel_case() {
        let mut cfg = AppConfig::default();
        cfg.merge(&json!({
            "ai": {
                "enabled": true,
                "provider": "anthropic",
                "model": "claude-sonnet-4-20250514",
                "baseUrl": "https://proxy.example.com",
                "localOllama": false
            }
        }));
        let ai = cfg.ai.as_ref().expect("ai 对象应写入");
        assert!(ai.enabled);
        assert_eq!(ai.provider, "anthropic");
        assert_eq!(ai.base_url.as_deref(), Some("https://proxy.example.com"));

        // 清空整对象（恢复默认走 reset 或前端写默认值）
        cfg.merge(&json!({ "ai": null }));
        assert!(cfg.ai.is_none());
    }

    #[test]
    fn ai_persona_and_chat_form_default_and_normalize() {
        let ai = AiConfig::default();
        assert_eq!(ai.persona, "default");
        assert_eq!(ai.chat_form, "panel");

        // 老配置缺字段：回落默认
        let old: AiConfig = serde_json::from_value(json!({ "enabled": true })).unwrap();
        assert_eq!(old.persona, "default");
        assert_eq!(old.chat_form, "panel");

        let normalized = AiConfig {
            persona: "  Whale ".into(),
            chat_form: " Bubble ".into(),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(normalized.persona, "whale", "人格 id 归一成小写");
        assert_eq!(normalized.chat_form, "bubble");

        let chinese = AiConfig {
            persona: "  大肥鱼 ".into(),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(chinese.persona, "大肥鱼", "中文人格 id 原样保留");

        let fallback = AiConfig {
            persona: "../evil".into(),
            chat_form: "floating".into(),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(fallback.persona, "default", "非法人格 id 回落默认");
        assert_eq!(fallback.chat_form, "panel", "未知聊天形态回落面板");
    }

    #[test]
    fn agent_defaults_off_and_most_restrictive() {
        let cfg: AppConfig = serde_json::from_value(json!({})).unwrap();
        assert!(cfg.ai.is_none());

        let old: AiConfig = serde_json::from_value(json!({ "enabled": true })).unwrap();
        assert!(!old.agent.enabled, "老配置没有 agent 字段时 Agent 模式关闭");
        assert_eq!(old.agent.permission_mode, "ask");
        assert_eq!(old.agent.max_steps, 24);
        assert!(old.agent.working_dir.is_none());
        assert!(old.agent.allowed_hosts.is_empty());
        assert!(!old.agent.allow_all_hosts, "全局联网默认关闭");
        assert!(old.agent.blocked_hosts.is_empty());
        assert!(old.agent.memory_enabled);
    }

    #[test]
    fn agent_config_normalizes_mode_steps_and_hosts() {
        let raw = AgentConfig {
            enabled: true,
            working_dir: Some("  D:\\Notes  ".into()),
            max_steps: 999,
            permission_mode: " FULL-AUTO ".into(),
            allowed_hosts: vec![
                "Api.Example.com.".into(),
                "*.Open-Meteo.com".into(),
                "bad host".into(),
                "foo*".into(),
                "*.".into(),
                "api.example.com".into(),
                "a..b".into(),
                "localhost".into(),
            ],
            allow_all_hosts: true,
            blocked_hosts: vec![
                "Tracker.Example.com.".into(),
                "*.Evil.com".into(),
                "bad host".into(),
                "tracker.example.com".into(),
            ],
            memory_enabled: false,
        }
        .normalized();
        assert_eq!(raw.permission_mode, "full-auto");
        assert_eq!(raw.max_steps, 64);
        assert_eq!(raw.working_dir.as_deref(), Some("D:\\Notes"));
        assert!(raw.allow_all_hosts);
        assert_eq!(
            raw.allowed_hosts,
            vec![
                "api.example.com".to_string(),
                "*.open-meteo.com".to_string(),
                "localhost".to_string()
            ]
        );
        assert_eq!(
            raw.blocked_hosts,
            vec!["tracker.example.com".to_string(), "*.evil.com".to_string()]
        );

        let low = AgentConfig {
            max_steps: 1,
            permission_mode: "whatever".into(),
            working_dir: Some("   ".into()),
            ..AgentConfig::default()
        }
        .normalized();
        assert_eq!(low.permission_mode, "ask", "未知模式回落最保守的 ask");
        assert_eq!(low.max_steps, 4);
        assert!(low.working_dir.is_none(), "空白目录视为未设置");
    }

    #[test]
    fn a5_offline_and_budget_fields_normalize() {
        assert!(super::is_loopback_endpoint("http://127.0.0.1:11434/v1"));
        assert!(super::is_loopback_endpoint("http://localhost:11434/v1"));
        assert!(super::is_loopback_endpoint("http://[::1]:8080/v1"));
        assert!(!super::is_loopback_endpoint("https://api.deepseek.com/v1"));
        assert!(!super::is_loopback_endpoint("http://127.0.0.1.evil.com/v1"));
        assert!(!super::is_loopback_endpoint("not a url"));

        let local = AiConfig {
            local_ollama: true,
            ..AiConfig::default()
        };
        assert!(local.is_fully_offline());
        let custom_local = AiConfig {
            base_url: Some("http://127.0.0.1:11434/v1".into()),
            ..AiConfig::default()
        };
        assert!(custom_local.is_fully_offline());
        let remote = AiConfig {
            base_url: Some("https://api.deepseek.com/v1".into()),
            ..AiConfig::default()
        };
        assert!(!remote.is_fully_offline());

        let normalized = AiConfig {
            fast_model: Some("  qwen2.5:7b  ".into()),
            daily_token_budget: 999_999_999,
            budget_action: "STOP".into(),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(normalized.fast_model.as_deref(), Some("qwen2.5:7b"));
        assert_eq!(
            normalized.daily_token_budget,
            crate::usage::MAX_DAILY_BUDGET_TOKENS
        );
        assert_eq!(normalized.budget_action, "stop");
        let blanks = AiConfig {
            fast_model: Some("   ".into()),
            budget_action: "bogus".into(),
            ..AiConfig::default()
        }
        .normalized();
        assert!(blanks.fast_model.is_none());
        assert_eq!(blanks.budget_action, "warn");
        // 容器级 #[serde(default)] 给缺失字段填类型默认（String 为 ""），归一后应回落 warn
        let parsed = serde_json::from_value::<AiConfig>(serde_json::json!({ "enabled": true }))
            .unwrap()
            .normalized();
        assert!(
            parsed.fast_model.is_none()
                && parsed.daily_token_budget == 0
                && parsed.budget_action == "warn",
            "旧配置缺 A5 字段时归一后回落默认"
        );
    }

    #[test]
    fn a6_profiles_migrate_and_normalize() {
        use super::AiProfile;
        // 旧配置：profiles 为空 → 迁移生成 default，顶层字段不变
        let legacy = AiConfig {
            provider: "openai".into(),
            model: "gpt-4o-mini".into(),
            base_url: Some(" https://api.example.com/v1 ".into()),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(legacy.profiles.len(), 1);
        assert_eq!(legacy.profiles[0].id, "default");
        assert_eq!(legacy.active_profile_id.as_deref(), Some("default"));
        assert_eq!(legacy.provider, "openai");
        assert_eq!(legacy.model, "gpt-4o-mini");
        assert_eq!(
            legacy.base_url.as_deref(),
            Some("https://api.example.com/v1")
        );

        // 自定义连接：非法 id 丢弃，活跃连接同步到顶层，离线判定按连接
        let custom = AiConfig {
            profiles: vec![
                AiProfile {
                    id: "work".into(),
                    name: " 工作 ".into(),
                    provider: "openai".into(),
                    model: "gpt-4o".into(),
                    base_url: None,
                    local_ollama: false,
                },
                AiProfile {
                    id: "local-ollama".into(),
                    name: "".into(),
                    provider: "deepseek".into(),
                    model: "qwen2.5:7b".into(),
                    base_url: None,
                    local_ollama: true,
                },
                AiProfile {
                    id: "Bad ID".into(),
                    name: "坏".into(),
                    provider: "x".into(),
                    model: "m".into(),
                    base_url: None,
                    local_ollama: false,
                },
            ],
            active_profile_id: Some("local-ollama".into()),
            fast_profile_id: Some("work".into()),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(custom.profiles.len(), 2);
        assert_eq!(custom.active_profile_id.as_deref(), Some("local-ollama"));
        assert_eq!(custom.provider, "deepseek");
        assert_eq!(custom.model, "qwen2.5:7b");
        assert!(custom.local_ollama);
        assert_eq!(
            custom
                .profiles
                .iter()
                .find(|p| p.id == "work")
                .unwrap()
                .name,
            "工作"
        );
        assert!(custom.is_fully_offline());
        assert!(!custom.is_fully_offline_for(Some("work")));
        assert!(custom.is_fully_offline_for(Some("local-ollama")));
        assert!(
            custom.is_fully_offline_for(Some("missing")),
            "未知连接回落全局默认"
        );
        assert_eq!(custom.config_for_profile(Some("work")).model, "gpt-4o");
        assert_eq!(custom.fast_profile_id.as_deref(), Some("work"));

        // 活跃连接丢失 → 回落第一条；fast 指向不存在的连接 → 清空
        let fallback = AiConfig {
            profiles: vec![AiProfile {
                id: "p1".into(),
                name: "连接一".into(),
                provider: "openai".into(),
                model: "m1".into(),
                base_url: None,
                local_ollama: false,
            }],
            active_profile_id: Some("gone".into()),
            fast_profile_id: Some("gone".into()),
            ..AiConfig::default()
        }
        .normalized();
        assert_eq!(fallback.active_profile_id.as_deref(), Some("p1"));
        assert_eq!(fallback.model, "m1");
        assert!(fallback.fast_profile_id.is_none());
    }
}
