//! 扩展贡献的 AI 工具（A4：`contributes.ai.tools` 声明式 HTTP 工具）
//!
//! 设计取舍：按「能声明式就不命令式」，扩展工具不在 Agent 主链路里执行第三方 JS，而是由扩展提供一份
//! JSON 工具清单，Rust 侧校验后把工具暴露给模型，并在 `agent_call` 里直接执行 HTTPS GET：
//!
//! ```json
//! {
//!   "schemaVersion": 1,
//!   "tools": [
//!     {
//!       "name": "weather_lookup",
//!       "label": "查天气",
//!       "description": "查询城市当前天气（只读）",
//!       "tier": "read",
//!       "url": "https://api.example.com/v1/weather?city={{city}}",
//!       "parameters": {
//!         "type": "object",
//!         "properties": { "city": { "type": "string", "description": "城市名" } },
//!         "required": ["city"]
//!       }
//!     }
//!   ]
//! }
//! ```
//!
//! 安全边界：
//! - 工具名必须是 `^[a-z][a-z0-9_]{1,40}$`，不能与内置 Agent 工具或 `load_skill` 重名；
//! - 扩展必须在 `runtime.permissions` 声明 `http:fetch`，且 `runtime.network.allowedHosts` 命中工具 URL 主机；
//! - 模板参数只能来自 `parameters` 的 string / number / integer / boolean，替换时百分号编码；
//! - 审批与审计仍走 `agent.rs` 的同一套流程（`tier: read` 视为只读，`write` 视为写操作），
//!   实际请求由 Rust `netget::get` 发出（HTTPS GET、不跟随重定向、响应上限 256 KB）。

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::extensions::Manifest;
use crate::petwidget::{self, HttpsUrl};

/// AI 工具清单文件大小上限（字节）
pub const MAX_AI_TOOL_FILE_BYTES: u64 = 128 * 1024;
const MAX_TOOLS_PER_FILE: usize = 16;
const MAX_TOOLS_TOTAL: usize = 40;
const MAX_PARAMS: usize = 12;
const MAX_URL_CHARS: usize = 1000;
const MAX_ARG_TEXT_CHARS: usize = 500;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AiToolsFile {
    schema_version: u32,
    tools: Vec<RawTool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawTool {
    name: String,
    #[serde(default)]
    label: Option<String>,
    description: String,
    #[serde(default)]
    tier: Option<String>,
    url: String,
    #[serde(default)]
    parameters: Option<Value>,
}

/// 暴露给前端的工具信息（不含 URL 模板与主机白名单）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AiToolInfo {
    pub name: String,
    pub label: String,
    pub description: String,
    /// `read`（只读）或 `write`（可能产生副作用）
    pub tier: String,
    /// 规范化后的参数 JSON Schema（object，仅允许 string / number / integer / boolean 属性）
    pub parameters: Value,
    pub extension_id: String,
    pub extension_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParamKind {
    String,
    Number,
    Integer,
    Boolean,
}

impl ParamKind {
    fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "string" => ParamKind::String,
            "number" => ParamKind::Number,
            "integer" => ParamKind::Integer,
            "boolean" => ParamKind::Boolean,
            _ => return None,
        })
    }
    fn as_str(self) -> &'static str {
        match self {
            ParamKind::String => "string",
            ParamKind::Number => "number",
            ParamKind::Integer => "integer",
            ParamKind::Boolean => "boolean",
        }
    }
}

#[derive(Debug, Clone)]
struct ParamSpec {
    name: String,
    kind: ParamKind,
    required: bool,
}

/// 已校验的扩展 AI 工具（含 URL 模板）
#[derive(Debug, Clone)]
pub struct AiTool {
    pub info: AiToolInfo,
    url_template: String,
    allowed_hosts: Vec<String>,
    params: Vec<ParamSpec>,
}

fn one_line(text: &str, max: usize) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        collapsed
    } else {
        let mut out: String = collapsed.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn validate_tool_name(name: &str) -> Result<(), String> {
    let n = name.chars().count();
    if !(2..=40).contains(&n) {
        return Err("name 长度需在 2–40 之间".to_string());
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap_or(' ');
    if !first.is_ascii_lowercase() {
        return Err("name 必须以小写字母开头".to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err("name 只能包含小写字母、数字与下划线".to_string());
    }
    if name == "load_skill" {
        return Err("name 不能使用保留名 load_skill".to_string());
    }
    if name.starts_with("mcp_") {
        return Err("name 不能以 mcp_ 开头（保留给 MCP 工具）".to_string());
    }
    if crate::agent::tool_spec(name).is_some() {
        return Err(format!("name「{name}」与内置 Agent 工具重名"));
    }
    Ok(())
}

fn validate_param_name(name: &str) -> bool {
    let n = name.chars().count();
    (1..=32).contains(&n)
        && name
            .chars()
            .next()
            .map(|c| c.is_ascii_lowercase())
            .unwrap_or(false)
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn normalize_parameters(raw: Option<&Value>) -> Result<(Value, Vec<ParamSpec>), String> {
    let mut specs: Vec<ParamSpec> = Vec::new();
    let mut props_out = Map::new();
    let mut required_out: Vec<Value> = Vec::new();
    let Some(raw) = raw else {
        return Ok((
            json!({ "type": "object", "properties": {}, "additionalProperties": false }),
            specs,
        ));
    };
    let obj = raw
        .as_object()
        .ok_or_else(|| "parameters 必须是 JSON 对象".to_string())?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "type" | "properties" | "required" | "additionalProperties"
        ) {
            return Err(format!("parameters 不支持字段「{key}」"));
        }
    }
    if let Some(t) = obj.get("type") {
        if t.as_str() != Some("object") {
            return Err("parameters.type 只能是 object".to_string());
        }
    }
    let props = match obj.get("properties") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err("parameters.properties 必须是对象".to_string()),
    };
    if props.len() > MAX_PARAMS {
        return Err(format!("parameters 最多 {MAX_PARAMS} 个参数"));
    }
    let required: Vec<String> = match obj.get("required") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(list)) => {
            let mut out = Vec::new();
            for item in list {
                let name = item
                    .as_str()
                    .ok_or_else(|| "parameters.required 里只能放字符串".to_string())?;
                out.push(name.to_string());
            }
            out
        }
        Some(_) => return Err("parameters.required 必须是字符串数组".to_string()),
    };
    for (pname, schema) in &props {
        if !validate_param_name(pname) {
            return Err(format!(
                "参数名「{pname}」不合法（小写字母开头，a-z 0-9 _，≤32）"
            ));
        }
        let pobj = schema
            .as_object()
            .ok_or_else(|| format!("参数 {pname} 的定义必须是对象"))?;
        for key in pobj.keys() {
            if !matches!(key.as_str(), "type" | "description") {
                return Err(format!("参数 {pname} 不支持字段「{key}」"));
            }
        }
        let kind_raw = pobj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("参数 {pname} 缺少 type"))?;
        let kind = ParamKind::parse(kind_raw).ok_or_else(|| {
            format!(
                "参数 {pname} 的 type「{kind_raw}」不受支持（string / number / integer / boolean）"
            )
        })?;
        let mut prop = Map::new();
        prop.insert("type".to_string(), Value::String(kind.as_str().to_string()));
        if let Some(desc) = pobj.get("description") {
            let desc = desc
                .as_str()
                .ok_or_else(|| format!("参数 {pname} 的 description 必须是字符串"))?;
            if desc.chars().count() > 200 {
                return Err(format!("参数 {pname} 的 description 过长（最多 200 字）"));
            }
            prop.insert("description".to_string(), Value::String(desc.to_string()));
        }
        props_out.insert(pname.clone(), Value::Object(prop));
        specs.push(ParamSpec {
            name: pname.clone(),
            kind,
            required: false,
        });
    }
    for name in &required {
        let Some(spec) = specs.iter_mut().find(|s| &s.name == name) else {
            return Err(format!("required 里的「{name}」没有在 properties 中声明"));
        };
        if spec.required {
            return Err(format!("required 里重复声明了「{name}」"));
        }
        spec.required = true;
        required_out.push(Value::String(name.clone()));
    }
    let mut schema = Map::new();
    schema.insert("type".to_string(), Value::String("object".to_string()));
    schema.insert("properties".to_string(), Value::Object(props_out));
    if !required_out.is_empty() {
        schema.insert("required".to_string(), Value::Array(required_out));
    }
    schema.insert("additionalProperties".to_string(), Value::Bool(false));
    Ok((Value::Object(schema), specs))
}

/// 校验并解析一个扩展的 AI 工具清单文本
fn parse_and_validate(manifest: &Manifest, text: &str) -> Result<Vec<AiTool>, String> {
    let runtime = manifest.runtime.as_ref();
    let has_http = runtime
        .map(|rt| rt.permissions.iter().any(|p| p == "http:fetch"))
        .unwrap_or(false);
    let hosts: Vec<String> = runtime
        .and_then(|rt| rt.network.as_ref())
        .map(|n| n.allowed_hosts.clone())
        .unwrap_or_default();
    if !has_http {
        return Err("声明 AI 工具需要在 runtime.permissions 里包含 http:fetch".to_string());
    }
    if hosts.is_empty() {
        return Err(
            "声明 AI 工具需要在 runtime.network.allowedHosts 里写明可访问的主机".to_string(),
        );
    }
    let file: AiToolsFile = serde_json::from_str(text)
        .map_err(|e| format!("AI 工具清单解析失败（未知字段会被拒绝）：{e}"))?;
    if file.schema_version != 1 {
        return Err(format!(
            "schemaVersion 是 {}，当前只支持 1",
            file.schema_version
        ));
    }
    if file.tools.is_empty() {
        return Err("tools 不能为空".to_string());
    }
    if file.tools.len() > MAX_TOOLS_PER_FILE {
        return Err(format!("一个文件最多 {MAX_TOOLS_PER_FILE} 个工具"));
    }
    let mut out = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    for (i, raw) in file.tools.into_iter().enumerate() {
        let field = format!("tools[{i}]");
        let name = raw.name.trim().to_string();
        validate_tool_name(&name).map_err(|e| format!("{field}：{e}"))?;
        if !seen_names.insert(name.clone()) {
            return Err(format!("{field}：name「{name}」重复"));
        }
        let label = raw
            .label
            .as_deref()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| name.clone());
        if label.chars().count() > 20 {
            return Err(format!("{field}：label 最多 20 个字符"));
        }
        let description = raw.description.trim().to_string();
        if description.is_empty() || description.chars().count() > 240 {
            return Err(format!("{field}：description 长度需在 1–240 之间"));
        }
        let tier = match raw.tier.as_deref().map(str::trim).unwrap_or("write") {
            "read" => "read",
            "write" => "write",
            other => return Err(format!("{field}：tier「{other}」不受支持（read / write）")),
        };
        let url = raw.url.trim().to_string();
        if url.is_empty() || url.chars().count() > MAX_URL_CHARS {
            return Err(format!("{field}：url 长度需在 1–{MAX_URL_CHARS} 之间"));
        }
        if url.contains(char::is_whitespace) {
            return Err(format!("{field}：url 不能包含空白字符"));
        }
        let parsed =
            petwidget::parse_https(&url).map_err(|e| format!("{field}：url 不合法：{e}"))?;
        if !permissions_host_allowed(&parsed.host, &hosts) {
            return Err(format!(
                "{field}：URL 主机 {} 不在扩展的 runtime.network.allowedHosts 白名单里",
                parsed.host
            ));
        }
        let (schema, specs) =
            normalize_parameters(raw.parameters.as_ref()).map_err(|e| format!("{field}：{e}"))?;
        let placeholders =
            petwidget::placeholder_names(&url).map_err(|e| format!("{field}：{e}"))?;
        for placeholder in &placeholders {
            if !specs.iter().any(|p| &p.name == placeholder) {
                return Err(format!(
                    "{field}：url 里的 {{{{{placeholder}}}}} 没有在 parameters.properties 里声明"
                ));
            }
        }
        out.push(AiTool {
            info: AiToolInfo {
                name,
                label,
                description,
                tier: tier.to_string(),
                parameters: schema,
                extension_id: manifest.id.clone(),
                extension_name: manifest.name.clone(),
            },
            url_template: url,
            allowed_hosts: hosts.clone(),
            params: specs,
        });
    }
    Ok(out)
}

fn permissions_host_allowed(host: &str, patterns: &[String]) -> bool {
    crate::permissions::host_allowed(host, patterns)
}

/// 安装包扫描阶段调用：校验 `contributes.ai.tools` 文件内容是否合法
pub fn validate_ai_tools_text(manifest: &Manifest, text: &str) -> Result<(), String> {
    parse_and_validate(manifest, text).map(|_| ())
}

/// 解析扩展目录内的相对路径（拒绝绝对路径、反斜杠、`..`、符号链接逃逸），返回可读文本
pub(crate) fn read_package_text(dir: &Path, rel: &str) -> Result<String, String> {
    let rel = rel.trim();
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains('\\')
        || rel.contains(':')
        || rel.split('/').any(|seg| seg == ".." || seg.is_empty())
    {
        return Err("路径不合法".to_string());
    }
    let base = std::fs::canonicalize(dir).map_err(|e| format!("扩展目录无效：{e}"))?;
    let path = dir.join(rel);
    let meta = std::fs::symlink_metadata(&path).map_err(|e| format!("读不到文件：{e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("不是普通文件".to_string());
    }
    if meta.len() > MAX_AI_TOOL_FILE_BYTES {
        return Err(format!(
            "文件有 {} KB，超过上限 {} KB",
            meta.len() / 1024,
            MAX_AI_TOOL_FILE_BYTES / 1024
        ));
    }
    let canonical = std::fs::canonicalize(&path).map_err(|e| format!("解析路径失败：{e}"))?;
    if !canonical.starts_with(&base) {
        return Err("路径越出扩展目录".to_string());
    }
    std::fs::read_to_string(&canonical).map_err(|e| format!("读取失败：{e}"))
}

/// 收集所有已启用扩展贡献的 AI 工具（按启用顺序；重名 / 与内置冲突的跳过并记日志）
pub fn enabled_ai_tools() -> Vec<AiTool> {
    let mut out: Vec<AiTool> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (manifest, dir, _) in crate::extensions::enabled_general() {
        let Some(ai) = &manifest.contributes.ai else {
            continue;
        };
        for rel in &ai.tools {
            let text = match read_package_text(&dir, rel) {
                Ok(t) => t,
                Err(err) => {
                    log::warn!(
                        "扩展 {} 的 AI 工具文件 {rel} 读取失败，已跳过：{err}",
                        manifest.id
                    );
                    continue;
                }
            };
            let tools = match parse_and_validate(&manifest, &text) {
                Ok(t) => t,
                Err(err) => {
                    log::warn!(
                        "扩展 {} 的 AI 工具文件 {rel} 无效，已跳过：{err}",
                        manifest.id
                    );
                    continue;
                }
            };
            for tool in tools {
                if out.len() >= MAX_TOOLS_TOTAL {
                    log::warn!("扩展 AI 工具数量达到上限 {MAX_TOOLS_TOTAL}，其余已跳过");
                    return out;
                }
                if !seen.insert(tool.info.name.clone()) {
                    log::warn!(
                        "扩展 AI 工具名「{}」与已加载的工具重复（来自扩展 {}），已跳过",
                        tool.info.name,
                        manifest.id
                    );
                    continue;
                }
                out.push(tool);
            }
        }
    }
    out
}

/// 给前端 / 模型的工具列表（不含内部 URL 模板）
pub fn list_ai_tools() -> Vec<AiToolInfo> {
    enabled_ai_tools().into_iter().map(|t| t.info).collect()
}

/// 按名字查找已加载的扩展工具
pub fn find_ai_tool(name: &str) -> Result<AiTool, String> {
    enabled_ai_tools()
        .into_iter()
        .find(|t| t.info.name == name)
        .ok_or_else(|| {
            format!("扩展工具「{name}」不存在（提供它的扩展未启用、被卸载或工具声明无效）")
        })
}

fn percent_encode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        let c = *byte as char;
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
            out.push(c);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 把 `{{name}}` 替换成已编码的参数值
fn render_url_template(template: &str, values: &HashMap<String, String>) -> Result<String, String> {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(open) = rest.find("{{") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let Some(close) = after.find("}}") else {
            return Err("URL 模板里的 {{ 没有闭合".to_string());
        };
        let name = &after[..close];
        let value = values
            .get(name)
            .ok_or_else(|| format!("URL 模板占位符 {{{{{name}}}}} 没有可用参数"))?;
        out.push_str(value);
        rest = &after[close + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// 校验参数并按模板生成最终 URL；返回 (URL, 审计摘要)
pub fn build_tool_url(tool: &AiTool, args: &Value) -> Result<(HttpsUrl, String), String> {
    let obj: Map<String, Value> = match args {
        Value::Null => Map::new(),
        Value::Object(map) => map.clone(),
        _ => return Err("工具参数必须是 JSON 对象".to_string()),
    };
    let mut values: HashMap<String, String> = HashMap::new();
    for param in &tool.params {
        let value = obj.get(&param.name);
        let missing = matches!(value, None | Some(Value::Null));
        if missing {
            if param.required {
                return Err(format!(
                    "缺少必填参数 {}（{}）",
                    param.name,
                    param.kind.as_str()
                ));
            }
            values.insert(param.name.clone(), String::new());
            continue;
        }
        let value = value.unwrap();
        let text = match param.kind {
            ParamKind::String => {
                let s = value
                    .as_str()
                    .ok_or_else(|| format!("参数 {} 需要字符串", param.name))?;
                if s.chars().count() > MAX_ARG_TEXT_CHARS {
                    return Err(format!(
                        "参数 {} 过长（最多 {MAX_ARG_TEXT_CHARS} 字）",
                        param.name
                    ));
                }
                s.to_string()
            }
            ParamKind::Integer => value
                .as_i64()
                .ok_or_else(|| format!("参数 {} 需要整数", param.name))?
                .to_string(),
            ParamKind::Number => {
                let f = value
                    .as_f64()
                    .ok_or_else(|| format!("参数 {} 需要数字", param.name))?;
                if !f.is_finite() {
                    return Err(format!("参数 {} 必须是有限数字", param.name));
                }
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    format!("{}", f as i64)
                } else {
                    f.to_string()
                }
            }
            ParamKind::Boolean => {
                if value.as_bool() == Some(true) {
                    "true".to_string()
                } else if value.as_bool() == Some(false) {
                    "false".to_string()
                } else {
                    return Err(format!("参数 {} 需要布尔值", param.name));
                }
            }
        };
        values.insert(param.name.clone(), percent_encode(&text));
    }
    let rendered = render_url_template(&tool.url_template, &values)?;
    let url = petwidget::parse_https(&rendered).map_err(|e| format!("拼接后的 URL 不合法：{e}"))?;
    if !permissions_host_allowed(&url.host, &tool.allowed_hosts) {
        return Err(format!(
            "主机 {} 不在扩展的 allowedHosts 白名单里",
            url.host
        ));
    }
    let summary = format!(
        "调用扩展工具 {}（{}）：GET https://{}{}",
        tool.info.label, tool.info.extension_name, url.host, url.path
    );
    Ok((url, one_line(&summary, 180)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest_with_ai(http: bool, hosts: &[&str]) -> Manifest {
        let mut runtime = serde_json::Map::new();
        if http {
            runtime.insert("permissions".into(), json!(["http:fetch"]));
            runtime.insert(
                "network".into(),
                json!({ "allowedHosts": hosts.iter().collect::<Vec<_>>() }),
            );
        }
        let value = json!({
            "schemaVersion": 1,
            "id": "com.example.weather-ai",
            "name": "天气 AI 工具",
            "version": "1.0.0",
            "type": "aiPack",
            "requires": { "desktoppet": ">=0.1.0 <2.0.0", "api": 1 },
            "contributes": { "ai": { "tools": ["ai/tools.json"] } },
            "runtime": Value::Object(runtime)
        });
        serde_json::from_value(value).unwrap()
    }

    fn sample_text() -> String {
        json!({
            "schemaVersion": 1,
            "tools": [{
                "name": "weather_lookup",
                "label": "查天气",
                "description": "查询城市当前天气",
                "tier": "read",
                "url": "https://api.example.com/v1/weather?city={{city}}&days={{days}}&metric={{metric}}",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "city": { "type": "string", "description": "城市名" },
                        "days": { "type": "integer", "description": "天数" },
                        "metric": { "type": "boolean" }
                    },
                    "required": ["city"]
                }
            }]
        })
        .to_string()
    }

    #[test]
    fn parses_tools_and_normalizes_schema() {
        let manifest = manifest_with_ai(true, &["api.example.com"]);
        let tools = parse_and_validate(&manifest, &sample_text()).unwrap();
        assert_eq!(tools.len(), 1);
        let tool = &tools[0];
        assert_eq!(tool.info.name, "weather_lookup");
        assert_eq!(tool.info.label, "查天气");
        assert_eq!(tool.info.tier, "read");
        assert_eq!(tool.info.extension_id, "com.example.weather-ai");
        assert_eq!(tool.info.extension_name, "天气 AI 工具");
        assert_eq!(tool.info.parameters["type"], "object");
        assert_eq!(tool.info.parameters["additionalProperties"], false);
        assert_eq!(tool.info.parameters["properties"]["city"]["type"], "string");
        assert_eq!(tool.info.parameters["required"], json!(["city"]));
    }

    #[test]
    fn rejects_bad_tool_declarations() {
        let manifest = manifest_with_ai(true, &["api.example.com"]);
        // 没声明 http:fetch
        let no_http = manifest_with_ai(false, &[]);
        assert!(parse_and_validate(&no_http, &sample_text()).is_err());
        // 主机不在白名单
        let other_host = manifest_with_ai(true, &["other.example.com"]);
        let err = parse_and_validate(&other_host, &sample_text()).unwrap_err();
        assert!(err.contains("allowedHosts"), "{err}");
        // 与内置工具重名
        let conflict = sample_text().replace("weather_lookup", "get_time");
        let err = parse_and_validate(&manifest, &conflict).unwrap_err();
        assert!(err.contains("内置"), "{err}");
        // 保留名
        let reserved = sample_text().replace("weather_lookup", "load_skill");
        assert!(parse_and_validate(&manifest, &reserved).is_err());
        // 未声明占位符
        let bad_placeholder = sample_text().replace("{{city}}", "{{city}}{{nope}}");
        let err = parse_and_validate(&manifest, &bad_placeholder).unwrap_err();
        assert!(err.contains("nope"), "{err}");
        // 不支持的参数类型
        let bad_type = sample_text().replace("\"type\":\"integer\"", "\"type\":\"array\"");
        assert!(parse_and_validate(&manifest, &bad_type).is_err());
        // 未知字段
        let mut bad = serde_json::from_str::<Value>(&sample_text()).unwrap();
        bad["tools"][0]["extra"] = json!(1);
        assert!(parse_and_validate(&manifest, &bad.to_string()).is_err());
        // 同名重复
        let one = sample_text();
        let duplicated = json!({
            "schemaVersion": 1,
            "tools": [
                serde_json::from_str::<Value>(&one).unwrap()["tools"][0].clone(),
                serde_json::from_str::<Value>(&one).unwrap()["tools"][0].clone()
            ]
        })
        .to_string();
        assert!(parse_and_validate(&manifest, &duplicated).is_err());
    }

    #[test]
    fn builds_url_with_encoding_and_arg_checks() {
        let manifest = manifest_with_ai(true, &["api.example.com"]);
        let tool = parse_and_validate(&manifest, &sample_text())
            .unwrap()
            .remove(0);
        let (url, summary) =
            build_tool_url(&tool, &json!({ "city": "上海", "days": 3, "metric": true })).unwrap();
        assert_eq!(url.host, "api.example.com");
        assert_eq!(
            url.path,
            "/v1/weather?city=%E4%B8%8A%E6%B5%B7&days=3&metric=true"
        );
        assert!(summary.contains("GET https://api.example.com"), "{summary}");
        // 缺必填参数
        let err = build_tool_url(&tool, &json!({})).unwrap_err();
        assert!(err.contains("city"), "{err}");
        // 类型错误
        let err = build_tool_url(&tool, &json!({ "city": "x", "days": "three" })).unwrap_err();
        assert!(err.contains("days"), "{err}");
        let err = build_tool_url(&tool, &json!({ "city": "x", "metric": "yes" })).unwrap_err();
        assert!(err.contains("metric"), "{err}");
        // 小数 / 尾零格式化
        assert_eq!(percent_encode("a b/c?d=中"), "a%20b%2Fc%3Fd%3D%E4%B8%AD");
        let float_tool = sample_text().replace("\"integer\"", "\"number\"");
        let float_tool = parse_and_validate(&manifest, &float_tool)
            .unwrap()
            .remove(0);
        let (url, _) = build_tool_url(&float_tool, &json!({ "city": "x", "days": 2.5 })).unwrap();
        assert!(url.path.contains("days=2.5"), "{}", url.path);
    }

    #[test]
    fn read_package_text_rejects_escape_and_oversize() {
        let dir = std::env::temp_dir().join(format!(
            "desktoppet-ai-tools-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(dir.join("ai")).unwrap();
        std::fs::write(dir.join("ai").join("tools.json"), "{}").unwrap();
        assert!(read_package_text(&dir, "ai/tools.json").is_ok());
        assert!(read_package_text(&dir, "../outside.json").is_err());
        assert!(read_package_text(&dir, "/etc/passwd").is_err());
        assert!(read_package_text(&dir, "ai\\tools.json").is_err());
        assert!(read_package_text(&dir, "ai/missing.json").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
