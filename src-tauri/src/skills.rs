//! Skills（A4）：渐进式披露的技能包
//!
//! 技能 = 一份 `SKILL.md`（可选 YAML front matter：`name` / `title` / `description`）+ 正文指导。
//! Agent 的系统提示词里只列「技能目录」（名称 + 一句描述），模型判断相关时再调用 `load_skill`
//! 读取完整正文，避免一次性塞满上下文。
//!
//! 收集顺序（后者覆盖同名前者）：
//!   1. 内置技能包（随宿主常量分发）
//!   2. 扩展贡献（`contributes.ai.skills`，已启用扩展）
//!   3. 全局技能池：`<宠物数据根>/skills/`
//!   4. 当前宠物单独设置的技能：`pets/<petId>/skills/`（优先级最高）
//!
//! 技能目录里既支持「子目录 + SKILL.md」（技能名 = 目录名），也支持「`<name>.md` 单文件」。
//! AI 通过文件工具（write_file 等）可直接读写宠物专属目录 `pets/<petId>/skills/`（相对 workspace 为 `../skills/`），
//! 写好的技能默认对本宠物启用；技能管理页可查看 / 关闭 / 删除宠物专属技能。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Runtime};

/// 技能文件名
pub const SKILL_FILE: &str = "SKILL.md";
/// 单个技能文件大小上限
const MAX_SKILL_BYTES: u64 = 64 * 1024;
/// 返回给模型的正文长度上限（字符）
const MAX_SKILL_CONTENT_CHARS: usize = 12_000;
/// 描述长度上限（字符）
const MAX_DESC_CHARS: usize = 160;
/// 技能总数上限
const MAX_SKILLS: usize = 60;

/// 技能摘要（系统提示词目录 / `agent_skills` 命令）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub name: String,
    pub title: String,
    pub description: String,
    /// 来源：`pet` / `global` / `extension` / `builtin`
    pub source: String,
    pub extension_id: Option<String>,
}

/// 技能全文（`agent_skill_get` 命令）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDetail {
    #[serde(flatten)]
    pub summary: SkillSummary,
    pub content: String,
}

/// 宠物技能状态（存于该宠物文件夹的 `pet.json`）
///
/// - `installed`（`pet.json.skills`）：**非内置**技能（全局技能池 / 扩展贡献）里已安装到该宠物的技能名
/// - `disabled`（`pet.json.disabledSkills`）：对这只宠物关闭的技能名（内置、宠物专属或已安装技能均可关闭）
///
/// 默认口径：内置技能（Agent 默认技能）视为已安装且开启；宠物专属目录 `pets/<petId>/skills/`
/// 里的技能同样视为已安装且开启；其余来源（全局技能池 / 扩展贡献 / 导入的技能）默认**未安装**，
/// 需要在技能管理页为这只宠物点「安装」后才进入它的技能目录。
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PetSkillState {
    pub installed: Vec<String>,
    pub disabled: Vec<String>,
}

/// 技能管理页：宠物下拉选项
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PetSkillPet {
    pub pet_id: String,
    pub name: String,
    pub is_current: bool,
    /// 对这只宠物已启用的技能数
    pub enabled_count: u32,
    /// 可获取的技能总数
    pub total_count: u32,
}

/// 技能管理页：某只宠物视角下的一项技能
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PetSkillItem {
    pub name: String,
    pub title: String,
    pub description: String,
    /// pet / global / extension / builtin
    pub source: String,
    pub extension_id: Option<String>,
    /// 是否 Agent 默认技能（内置）
    pub builtin: bool,
    /// 是否已安装到这只宠物（内置与宠物专属恒为 true）
    pub installed: bool,
    /// 是否对这只宠物启用
    pub enabled: bool,
}

struct BuiltinSkill {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    content: &'static str,
}

/// 内置技能包（daily-briefing / system-doctor / note-taking / code-helper）
const BUILTIN_SKILLS: &[BuiltinSkill] = &[
    BuiltinSkill {
        name: "daily-briefing",
        title: "每日简报",
        description:
            "汇总今天的时间、系统状态与近期文件，给用户一份简短晨间简报；只读，不修改文件。",
        content: r#"# 每日简报

当用户说「今天怎么样」「来份简报」「早上好」或明确要求每日摘要时使用。

## 步骤
1. 调用 `get_time` 取当前日期、星期与时间。
2. 调用 `get_system_status` 取 CPU / 内存 / GPU / 磁盘 / 电池摘要。
3. 如果用户想看最近在忙什么，可调用 `list_recent_files`（只读）。
4. 用 3–6 行中文汇报：日期与问候 → 系统状态里值得注意的一点 → 建议用户接下来关注什么。

## 边界
- 默认**不写任何文件**、不执行命令。用户明确要求保存时，写到工作目录的 `daily/<YYYY-MM-DD>.md`，写前照常请求确认。
- 没拿到数据时直说没拿到，不要编造数值。
- 篇幅短，适合桌宠气泡口吻；用户要详细版再展开。
"#,
    },
    BuiltinSkill {
        name: "system-doctor",
        title: "系统体检",
        description: "检查 CPU / 内存 / GPU / 磁盘 / 电池并指出异常与建议；不自动清理或修改系统。",
        content: r#"# 系统体检

当用户问「电脑怎么样」「帮我看看磁盘/内存」「系统有没有问题」时使用。

## 步骤
1. 调用 `get_system_status` 读取 CPU 占用与功耗、内存占用、GPU 占用与功耗、电池状态，以及全部磁盘的已用 / 总量 / 剩余。
2. 对照这些经验阈值给出结论：
   - 磁盘剩余 < 10% 或 < 5 GB：提醒空间紧张；
   - 内存占用 > 85%：提醒可能卡顿；
   - CPU 占用持续 > 85%：提醒有程序在忙；
   - GPU 功耗/占用读不到：直说是当前显卡/驱动不支持，不要猜。
3. 给出 1–3 条可执行且**非破坏性**的建议（如「清理下载目录的大文件」「关闭不用的程序」）。

## 边界
- 不要自动删除文件、清空回收站、执行命令或改系统设置；用户要求清理时也必须先说明具体路径/命令并等待确认。
- 只能报告工具真实返回的数据；读不到的项明确说「读取不到」。
"#,
    },
    BuiltinSkill {
        name: "note-taking",
        title: "笔记与待办",
        description:
            "在工作目录里创建 / 追加 / 整理 Markdown 笔记与 TODO 清单；写文件会先请求确认。",
        content: r#"# 笔记与待办

当用户说「记一下」「帮我建个待办/清单」「把这段整理进笔记」时使用。

## 步骤
1. 先用 `list_dir` / `read_file` 看看工作目录里已有的笔记结构（如 `TODO.md`、`notes/`）。
2. 写入优先用 `write_file`（新文件或整篇重写）或 `edit_file`（已有文件局部修改 / 追加）；
   修改已有文件前先读一遍，避免覆盖丢失内容。
3. 推荐结构：
   - 待办：`TODO.md`，用 `- [ ] 事项` / `- [x] 已完成`；
   - 笔记：`notes/<主题>.md`，开头写标题和日期。
4. 完成后告诉用户写到了哪个相对路径，以及写了多少条。

## 边界
- 所有路径必须是工作目录内的相对路径，不要用绝对路径或 `..`。
- 写操作会触发用户确认，被拒绝时不要重试，礼貌汇报即可。
- 不要把用户的隐私内容写到文件名里。
"#,
    },
    BuiltinSkill {
        name: "code-helper",
        title: "代码助手",
        description:
            "在工作目录内阅读、搜索、修改代码并运行构建/测试；小步修改、先读后写、不越界。",
        content: r#"# 代码助手

当用户要求写代码、改 bug、解释某段代码、运行测试或重构工作目录里的项目时使用。

## 步骤
1. 了解现状：`list_dir` / `search_files` 找相关文件，`read_file` 读关键片段；不清楚需求时先问一句。
2. 修改时优先用 `edit_file` 做小范围、可解释的改动；大文件重写用 `write_file` 前先确认目标内容。
3. 需要运行构建 / 测试时用 `run_command`（在工作目录内执行、不经过 shell、15 秒超时、每次都要用户确认）。
4. 汇报：改了什么文件、为什么、如何验证；失败就把错误摘要贴出来，不假装成功。

## 边界
- 只操作当前宠物 `workspace` 内的文件；不访问工作目录之外，不绕过危险操作确认。
- 不执行破坏性命令（递归删除、格式化、覆盖未知文件）；不读取或输出密钥 / 凭据。
- 一次改动不要牵扯太多文件；剩余工作要明确告诉用户。
"#,
    },
];

/// 技能名：小写字母开头，允许 a-z 0-9 与 `-`，2–40 字符
pub fn validate_skill_name(name: &str) -> bool {
    let n = name.chars().count();
    if !(2..=40).contains(&n) {
        return false;
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap_or(' ');
    if !first.is_ascii_lowercase() {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.ends_with('-')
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

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("\n…（内容过长，已截断）");
    out
}

/// 解析一份技能 Markdown：返回 `(title, description, content)`
///
/// - 可选 YAML front matter（`---` 包起来）：`name` / `title` / `description`
/// - 无 front matter 时取正文第一行 `# 标题` 作 title、第一段普通文本作 description 兜底
pub fn parse_skill_markdown(raw: &str, fallback_name: &str) -> Option<(String, String, String)> {
    let text = raw.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return None;
    }
    let mut fm_title: Option<String> = None;
    let mut fm_desc: Option<String> = None;
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            let front = &rest[..end];
            let after = &rest[end + 4..];
            let after = after.strip_prefix('\n').unwrap_or(after);
            if let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(front) {
                if let Some(map) = value.as_mapping() {
                    let get = |key: &str| {
                        map.get(serde_yaml::Value::String(key.into()))
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    };
                    fm_title = get("title").or_else(|| get("name"));
                    fm_desc = get("description");
                }
            }
            body = after.trim();
        }
    }
    if body.is_empty() {
        return None;
    }
    let mut title = fm_title;
    let mut first_para: Option<String> = None;
    for line in body.lines() {
        let line = line.trim();
        if title.is_none() {
            if let Some(rest) = line.strip_prefix('#') {
                let heading = rest.trim_start_matches('#').trim();
                if !heading.is_empty() {
                    title = Some(heading.chars().take(60).collect());
                }
                continue;
            }
        }
        if line.is_empty() {
            if first_para.is_some() {
                break;
            }
            continue;
        }
        if line.starts_with('#') || line.starts_with("```") {
            if first_para.is_some() {
                break;
            }
            continue;
        }
        let para = first_para.get_or_insert_with(String::new);
        if !para.is_empty() {
            para.push(' ');
        }
        para.push_str(line);
    }
    let description = fm_desc
        .or(first_para)
        .unwrap_or_else(|| format!("技能「{fallback_name}」"));
    let description = one_line(&description, MAX_DESC_CHARS);
    let title = title.unwrap_or_else(|| fallback_name.to_string());
    Some((title, description, body.to_string()))
}

fn read_skill_file(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_SKILL_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(text)
}

/// 加载一个技能文件 / 技能目录
fn load_skill_at(
    path: &Path,
    name: &str,
    source: &str,
    ext_id: Option<&str>,
) -> Option<SkillDetail> {
    if !validate_skill_name(name) {
        return None;
    }
    let file = if path.is_dir() {
        path.join(SKILL_FILE)
    } else {
        path.to_path_buf()
    };
    let raw = read_skill_file(&file)?;
    let (title, description, content) = parse_skill_markdown(&raw, name)?;
    Some(SkillDetail {
        summary: SkillSummary {
            name: name.to_string(),
            title,
            description,
            source: source.to_string(),
            extension_id: ext_id.map(str::to_string),
        },
        content: clip_chars(&content, MAX_SKILL_CONTENT_CHARS),
    })
}

/// 扫描技能容器目录：子目录 + `SKILL.md`（技能名 = 目录名）与 `<name>.md` 单文件
fn load_skills_in_dir(dir: &Path, source: &str, ext_id: Option<&str>) -> Vec<SkillDetail> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if ft.is_dir() {
            if let Some(detail) = load_skill_at(&path, &file_name, source, ext_id) {
                out.push(detail);
            }
        } else if ft.is_file() {
            if let Some(stem) = file_name
                .strip_suffix(".md")
                .or_else(|| file_name.strip_suffix(".MD"))
            {
                if let Some(detail) = load_skill_at(&path, stem, source, ext_id) {
                    out.push(detail);
                }
            }
        }
    }
    out
}

/// 加载扩展贡献的一个技能路径：可以是技能目录本身（含 SKILL.md），也可以是技能容器目录
fn load_extension_skill_path(path: &Path, ext_id: &str) -> Vec<SkillDetail> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return Vec::new(),
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Vec::new();
    }
    if path.join(SKILL_FILE).is_file() {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return load_skill_at(path, &name, "extension", Some(ext_id))
            .into_iter()
            .collect();
    }
    load_skills_in_dir(path, "extension", Some(ext_id))
}

/// 合并多来源技能（后者覆盖同名前者），按来源优先级与名称稳定排序
fn merge_skills(layers: Vec<Vec<SkillDetail>>) -> Vec<SkillDetail> {
    let mut by_name: HashMap<String, SkillDetail> = HashMap::new();
    for layer in layers {
        for skill in layer {
            by_name.insert(skill.summary.name.clone(), skill);
        }
    }
    let mut out: Vec<SkillDetail> = by_name.into_values().collect();
    let rank = |source: &str| match source {
        "pet" => 0,
        "global" => 1,
        "extension" => 2,
        _ => 3,
    };
    out.sort_by(|a, b| {
        rank(&a.summary.source)
            .cmp(&rank(&b.summary.source))
            .then_with(|| a.summary.name.cmp(&b.summary.name))
    });
    out.truncate(MAX_SKILLS);
    out
}

fn builtin_skills() -> Vec<SkillDetail> {
    BUILTIN_SKILLS
        .iter()
        .map(|s| SkillDetail {
            summary: SkillSummary {
                name: s.name.to_string(),
                title: s.title.to_string(),
                description: s.description.to_string(),
                source: "builtin".to_string(),
                extension_id: None,
            },
            content: s.content.trim().to_string(),
        })
        .collect()
}

fn extension_skill_paths() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for (manifest, dir, _) in crate::extensions::enabled_general() {
        let Some(ai) = &manifest.contributes.ai else {
            continue;
        };
        for rel in &ai.skills {
            let rel = rel.trim().trim_end_matches('/');
            if rel.is_empty()
                || rel.starts_with('/')
                || rel.contains('\\')
                || rel.split('/').any(|seg| seg == ".." || seg.is_empty())
            {
                continue;
            }
            out.push((manifest.id.clone(), dir.join(rel)));
        }
    }
    out
}

/* -------------------------------------------------------------------------- */
/* 按宠物启用状态（A5 后续：技能管理页）                                         */
/* -------------------------------------------------------------------------- */

fn clean_skill_list(value: Option<&serde_json::Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(arr) = value.and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(name) = item.as_str() {
                let name = name.trim();
                if validate_skill_name(name) && !out.iter().any(|n| n == name) {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

/// 读取某只宠物的技能状态（`pet.json` 的 `skills` / `disabledSkills`；缺失字段按空处理）
pub fn read_pet_skill_state(pet_dir: &Path) -> PetSkillState {
    let Some(meta) = crate::pet::read_pet_meta(pet_dir) else {
        return PetSkillState::default();
    };
    PetSkillState {
        installed: clean_skill_list(meta.get("skills")),
        disabled: clean_skill_list(meta.get("disabledSkills")),
    }
}

/// 写回某只宠物的技能状态（保留 `pet.json` 里的其它字段）
pub fn write_pet_skill_state(pet_dir: &Path, state: &PetSkillState) -> Result<(), String> {
    std::fs::create_dir_all(pet_dir).map_err(|e| format!("创建宠物文件夹失败：{e}"))?;
    let mut meta = crate::pet::read_pet_meta(pet_dir)
        .unwrap_or_else(|| serde_json::json!({ "id": pet_dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() }));
    meta["skills"] = serde_json::json!(state.installed);
    meta["disabledSkills"] = serde_json::json!(state.disabled);
    crate::pet::write_pet_meta(pet_dir, &meta)
}

/// 判断一项技能对某只宠物是否启用：
/// 被关闭（`disabled`）的一律不可用；内置与宠物专属默认启用；其余来源需要先安装（`installed`）
pub fn is_skill_enabled(state: &PetSkillState, skill: &SkillDetail) -> bool {
    let name = skill.summary.name.as_str();
    if state.disabled.iter().any(|n| n == name) {
        return false;
    }
    match skill.summary.source.as_str() {
        "builtin" | "pet" => true,
        _ => state.installed.iter().any(|n| n == name),
    }
}

/// 纯函数：从合并后的技能表里过滤出对这只宠物启用的技能
pub fn filter_enabled_skills(skills: Vec<SkillDetail>, state: &PetSkillState) -> Vec<SkillDetail> {
    skills
        .into_iter()
        .filter(|skill| is_skill_enabled(state, skill))
        .collect()
}

fn skill_item_for(state: &PetSkillState, skill: &SkillDetail) -> PetSkillItem {
    let name = skill.summary.name.as_str();
    let builtin = skill.summary.source == "builtin";
    let installed =
        builtin || skill.summary.source == "pet" || state.installed.iter().any(|n| n == name);
    PetSkillItem {
        name: skill.summary.name.clone(),
        title: skill.summary.title.clone(),
        description: skill.summary.description.clone(),
        source: skill.summary.source.clone(),
        extension_id: skill.summary.extension_id.clone(),
        builtin,
        installed,
        enabled: is_skill_enabled(state, skill),
    }
}

/// 扫描所有来源的原始技能（未按启用状态过滤）：内置 → 扩展 → 全局 → 目标宠物专属；
/// 同名按后者覆盖前者合并
fn scan_layers(pet_paths: &crate::pet::PetPaths) -> Vec<SkillDetail> {
    let global_dir = pet_paths.root.join("skills");
    let pet_dir = pet_paths.pet_dir.join("skills");
    let mut layer_builtin = builtin_skills();
    layer_builtin.sort_by(|a, b| a.summary.name.cmp(&b.summary.name));

    let mut layer_ext = Vec::new();
    for (ext_id, path) in extension_skill_paths() {
        layer_ext.extend(load_extension_skill_path(&path, &ext_id));
    }
    let layer_global = load_skills_in_dir(&global_dir, "global", None);
    let layer_pet = load_skills_in_dir(&pet_dir, "pet", None);
    merge_skills(vec![layer_builtin, layer_ext, layer_global, layer_pet])
}

/// 指定宠物的原始技能目录与状态（不创建目录）
fn scan_for_pet<R: Runtime>(
    app: &AppHandle<R>,
    pet_id: &str,
) -> Result<(Vec<SkillDetail>, PetSkillState, crate::pet::PetPaths), String> {
    let paths = crate::pet::paths_for_pet(app, pet_id)?;
    let state = read_pet_skill_state(&paths.pet_dir);
    Ok((scan_layers(&paths), state, paths))
}

/// 全部可用技能（含全文）：按当前宠物的启用状态过滤，按优先级合并
pub fn all_skills<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<SkillDetail>, String> {
    let cfg = crate::commands::config::get_config().unwrap_or_default();
    let paths = crate::pet::ensure_for_config(app, &cfg)?;
    let state = read_pet_skill_state(&paths.pet_dir);
    Ok(filter_enabled_skills(scan_layers(&paths), &state))
}

/// 技能摘要列表（`agent_skills` 命令：给前端拼系统提示词目录，只含当前宠物启用的技能）
pub fn list_skills<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<SkillSummary>, String> {
    Ok(all_skills(app)?.into_iter().map(|d| d.summary).collect())
}

/// 读取指定技能的全文（`agent_skill_get` 命令，供 `load_skill` 工具调用；只允许当前宠物启用的技能）
pub fn get_skill<R: Runtime>(app: &AppHandle<R>, name: &str) -> Result<SkillDetail, String> {
    let name = name.trim();
    if !validate_skill_name(name) {
        return Err(format!("技能名不合法：{name}"));
    }
    let skills = all_skills(app)?;
    skills
        .into_iter()
        .find(|s| s.summary.name == name)
        .ok_or_else(|| {
            format!(
                "没有名为「{name}」的可用技能（可能未对当前宠物启用；可用技能见系统提示词的技能目录）"
            )
        })
}

/* -------------------------------------------------------------------------- */
/* 技能管理（按宠物打开 / 关闭 / 安装 / 导入）                                    */
/* -------------------------------------------------------------------------- */

fn pet_display_name(pet_dir: &Path, pet_id: &str) -> String {
    crate::pet::read_pet_meta(pet_dir)
        .and_then(|meta| {
            meta.get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| pet_id.to_string())
}

/// 可管理的宠物列表（`pets/` 下已有文件夹；当前宠物置顶）
pub fn list_pets<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<PetSkillPet>, String> {
    let cfg = crate::commands::config::get_config().unwrap_or_default();
    let current_paths = crate::pet::ensure_for_config(app, &cfg)?;
    let current_id = current_paths.pet_id.clone();
    let mut ids: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(current_paths.root.join("pets")) {
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if !ft.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.is_empty() && !ids.contains(&name) {
                ids.push(name);
            }
        }
    }
    if !ids.contains(&current_id) {
        ids.push(current_id.clone());
    }
    ids.sort();
    if let Some(pos) = ids.iter().position(|id| id == &current_id) {
        let current = ids.remove(pos);
        ids.insert(0, current);
    }
    let mut out = Vec::new();
    for pet_id in ids {
        let paths = crate::pet::paths_for_pet(app, &pet_id)?;
        // 只认与目录名完全一致的宠物（sanitize 会改写带大写 / 空格的目录名，跳过无关目录）
        if paths.pet_id != pet_id {
            continue;
        }
        let skills = scan_layers(&paths);
        let state = read_pet_skill_state(&paths.pet_dir);
        let enabled_count = skills
            .iter()
            .filter(|s| is_skill_enabled(&state, s))
            .count() as u32;
        let total_count = skills.len() as u32;
        out.push(PetSkillPet {
            pet_id: paths.pet_id.clone(),
            name: pet_display_name(&paths.pet_dir, &paths.pet_id),
            is_current: paths.pet_id == current_id,
            enabled_count,
            total_count,
        });
    }
    Ok(out)
}

/// 某只宠物视角的技能列表（含未安装 / 已关闭项）：内置排最前，其余按宠物专属 → 全局 → 扩展、名称排序
pub fn list_skills_for_pet<R: Runtime>(
    app: &AppHandle<R>,
    pet_id: &str,
) -> Result<Vec<PetSkillItem>, String> {
    let (skills, state, _paths) = scan_for_pet(app, pet_id)?;
    let mut items: Vec<PetSkillItem> = skills.iter().map(|s| skill_item_for(&state, s)).collect();
    items.sort_by(|a, b| {
        let rank = |item: &PetSkillItem| -> u8 {
            if item.builtin {
                0
            } else {
                match item.source.as_str() {
                    "pet" => 1,
                    "global" => 2,
                    _ => 3,
                }
            }
        };
        rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
    });
    Ok(items)
}

/// 为某只宠物安装（`installed=true`）或卸载（`installed=false`）非内置技能；安装即启用
pub fn set_skill_installed<R: Runtime>(
    app: &AppHandle<R>,
    pet_id: &str,
    name: &str,
    installed: bool,
) -> Result<Vec<PetSkillItem>, String> {
    let name = name.trim();
    if !validate_skill_name(name) {
        return Err(format!("技能名不合法：{name}"));
    }
    let (skills, mut state, paths) = scan_for_pet(app, pet_id)?;
    let Some(skill) = skills.iter().find(|s| s.summary.name == name) else {
        return Err(format!("没有名为「{name}」的技能"));
    };
    match skill.summary.source.as_str() {
        "builtin" => return Err("Agent 默认技能无需安装，可直接打开或关闭".to_string()),
        "pet" => return Err("宠物专属目录里的技能已属于这只宠物，无需安装".to_string()),
        _ => {}
    }
    if installed {
        if !state.installed.iter().any(|n| n == name) {
            state.installed.push(name.to_string());
        }
        state.disabled.retain(|n| n != name);
    } else {
        state.installed.retain(|n| n != name);
        state.disabled.retain(|n| n != name);
    }
    write_pet_skill_state(&paths.pet_dir, &state)?;
    list_skills_for_pet(app, pet_id)
}

/// 对某只宠物打开 / 关闭技能；未安装的非内置技能不能直接打开
pub fn set_skill_enabled<R: Runtime>(
    app: &AppHandle<R>,
    pet_id: &str,
    name: &str,
    enabled: bool,
) -> Result<Vec<PetSkillItem>, String> {
    let name = name.trim();
    if !validate_skill_name(name) {
        return Err(format!("技能名不合法：{name}"));
    }
    let (skills, mut state, paths) = scan_for_pet(app, pet_id)?;
    let Some(skill) = skills.iter().find(|s| s.summary.name == name) else {
        return Err(format!("没有名为「{name}」的技能"));
    };
    let builtin = skill.summary.source == "builtin";
    let pet_local = skill.summary.source == "pet";
    if enabled {
        if !builtin && !pet_local && !state.installed.iter().any(|n| n == name) {
            return Err(format!("技能「{name}」尚未安装到这只宠物，请先安装"));
        }
        state.disabled.retain(|n| n != name);
    } else if !state.disabled.iter().any(|n| n == name) {
        state.disabled.push(name.to_string());
    }
    write_pet_skill_state(&paths.pet_dir, &state)?;
    list_skills_for_pet(app, pet_id)
}

/// 读取某只宠物可获取技能的全文（技能管理页「查看」弹窗；不受启用 / 安装状态限制）
pub fn skill_detail_for_pet<R: Runtime>(
    app: &AppHandle<R>,
    pet_id: &str,
    name: &str,
) -> Result<SkillDetail, String> {
    let name = name.trim();
    if !validate_skill_name(name) {
        return Err(format!("技能名不合法：{name}"));
    }
    let (skills, _state, _paths) = scan_for_pet(app, pet_id)?;
    skills
        .into_iter()
        .find(|s| s.summary.name == name)
        .ok_or_else(|| format!("没有名为「{name}」的技能"))
}

/* -------------------------------------------------------------------------- */
/* 宠物专属技能删除（技能管理页用；AI 通过文件工具自建的技能也在这里删除）        */
/* -------------------------------------------------------------------------- */

/// 在宠物专属技能目录里定位已有技能：返回 `(目标文件, 是否目录式)`；符号链接直接拒绝
fn locate_pet_skill(skills_dir: &Path, name: &str) -> Result<Option<(PathBuf, bool)>, String> {
    let dir = skills_dir.join(name);
    if let Ok(meta) = std::fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() {
            return Err(format!("技能目录里已有同名符号链接「{name}」，拒绝操作"));
        }
        if meta.is_dir() {
            return Ok(Some((dir.join(SKILL_FILE), true)));
        }
        return Err(format!("技能路径「{name}」不是目录，拒绝操作"));
    }
    for suffix in [".md", ".MD"] {
        let file = skills_dir.join(format!("{name}{suffix}"));
        if let Ok(meta) = std::fs::symlink_metadata(&file) {
            if meta.file_type().is_symlink() {
                return Err(format!("技能目录里已有同名符号链接「{name}」，拒绝操作"));
            }
            if meta.is_file() {
                return Ok(Some((file, false)));
            }
        }
    }
    Ok(None)
}

/// 删除宠物专属目录里的一个技能（目录式或单文件）并清理 pet.json 里的状态；其它来源拒绝删除
pub fn remove_pet_skill_files(paths: &crate::pet::PetPaths, name: &str) -> Result<(), String> {
    let name = name.trim().to_ascii_lowercase();
    if !validate_skill_name(&name) {
        return Err(format!("技能名不合法：{name}"));
    }
    let pet_skills_dir = paths.pet_dir.join("skills");
    if let Ok(meta) = std::fs::symlink_metadata(&pet_skills_dir) {
        if meta.file_type().is_symlink() {
            return Err("宠物技能目录是符号链接，拒绝删除".to_string());
        }
    }
    let Some((target, is_dir)) = locate_pet_skill(&pet_skills_dir, &name)? else {
        let all = scan_layers(paths);
        if all.iter().any(|s| s.summary.name == name) {
            return Err(format!(
                "技能「{name}」不是宠物专属技能（内置 / 全局池 / 扩展技能不能在宠物目录里删除）"
            ));
        }
        return Err(format!("没有名为「{name}」的宠物专属技能"));
    };
    if is_dir {
        let dir = target
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| "技能目录路径异常".to_string())?;
        std::fs::remove_dir_all(&dir).map_err(|e| format!("删除技能目录失败：{e}"))?;
    } else {
        std::fs::remove_file(&target).map_err(|e| format!("删除技能文件失败：{e}"))?;
    }
    let mut state = read_pet_skill_state(&paths.pet_dir);
    let before = (state.installed.len(), state.disabled.len());
    state.installed.retain(|n| n != &name);
    state.disabled.retain(|n| n != &name);
    if (state.installed.len(), state.disabled.len()) != before {
        write_pet_skill_state(&paths.pet_dir, &state)?;
    }
    Ok(())
}

/// 删除某只宠物专属目录里的技能；返回刷新后的技能列表
pub fn delete_pet_skill<R: Runtime>(
    app: &AppHandle<R>,
    pet_id: &str,
    name: &str,
) -> Result<Vec<PetSkillItem>, String> {
    let paths = crate::pet::paths_for_pet(app, pet_id)?;
    remove_pet_skill_files(&paths, name)?;
    list_skills_for_pet(app, pet_id)
}

/// 解析导入来源：文件（`SKILL.md` / `<name>.md`）或含 `SKILL.md` 的目录；返回 `(技能名, 原始内容)`
fn resolve_import_source(source: &str) -> Result<(String, String), String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("请选择要导入的技能文件或目录".to_string());
    }
    let path = Path::new(trimmed);
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("读取导入来源失败：{e}"))?;
    if meta.file_type().is_symlink() {
        return Err("不支持导入符号链接".to_string());
    }
    let (raw_name, file) = if meta.is_dir() {
        let dir_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        (dir_name, path.join(SKILL_FILE))
    } else if meta.is_file() {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if file_name.eq_ignore_ascii_case(SKILL_FILE) {
            let parent_name = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            (parent_name, path.to_path_buf())
        } else {
            let lower = file_name.to_ascii_lowercase();
            let stem = if lower.ends_with(".md") {
                &file_name[..file_name.len() - 3]
            } else if lower.ends_with(".markdown") {
                &file_name[..file_name.len() - 9]
            } else {
                return Err("技能文件需为 .md（或包含 SKILL.md 的目录）".to_string());
            };
            (stem.to_string(), path.to_path_buf())
        }
    } else {
        return Err("导入来源不是技能文件或目录".to_string());
    };
    let name = raw_name.trim().to_ascii_lowercase();
    if !validate_skill_name(&name) {
        return Err(format!(
            "技能名「{name}」不合法：需小写字母开头，只含小写字母、数字与 -，2–40 字符，且不以 - 结尾"
        ));
    }
    let raw = read_skill_file(&file).ok_or_else(|| {
        format!(
            "读取技能文件失败：仅支持 ≤ {} KB 的 UTF-8 Markdown 文件",
            MAX_SKILL_BYTES / 1024
        )
    })?;
    if parse_skill_markdown(&raw, &name).is_none() {
        return Err("技能文件内容为空或无法解析".to_string());
    }
    Ok((name, raw))
}

/// 把技能文件 / 技能目录导入全局技能池（`<宠物数据根>/skills/<name>/SKILL.md`）
///
/// 导入后作为 `global` 来源，对所有宠物默认关闭（需在技能管理页为宠物安装）。
pub fn import_skill<R: Runtime>(app: &AppHandle<R>, source: &str) -> Result<SkillSummary, String> {
    let (name, raw) = resolve_import_source(source)?;
    let cfg = crate::commands::config::get_config().unwrap_or_default();
    let paths = crate::pet::ensure_for_config(app, &cfg)?;
    let target_dir = paths.root.join("skills").join(&name);
    if target_dir.exists() {
        return Err(format!(
            "全局技能池已有同名技能「{name}」，请先删除或改名后再导入"
        ));
    }
    let (title, description, _content) =
        parse_skill_markdown(&raw, &name).ok_or_else(|| "技能文件内容为空".to_string())?;
    std::fs::create_dir_all(&target_dir).map_err(|e| format!("创建技能目录失败：{e}"))?;
    std::fs::write(target_dir.join(SKILL_FILE), raw.as_bytes())
        .map_err(|e| format!("写入技能文件失败：{e}"))?;
    Ok(SkillSummary {
        name,
        title,
        description,
        source: "global".to_string(),
        extension_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "desktoppet-skills-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn skill_names_are_validated() {
        assert!(validate_skill_name("daily-briefing"));
        assert!(validate_skill_name("abc"));
        assert!(!validate_skill_name("a"));
        assert!(!validate_skill_name("Bad"));
        assert!(!validate_skill_name("-abc"));
        assert!(!validate_skill_name("abc-"));
        assert!(!validate_skill_name("a b"));
        assert!(!validate_skill_name("../etc"));
        let mut long = "a".repeat(41);
        assert!(!validate_skill_name(&long));
        long.truncate(40);
        assert!(validate_skill_name(&long));
    }

    #[test]
    fn markdown_parses_front_matter_and_fallback() {
        let raw = "---\ntitle: 我的技能\ndescription: 一句话说明\n---\n# 标题\n正文内容\n";
        let (title, desc, body) = parse_skill_markdown(raw, "x").unwrap();
        assert_eq!(title, "我的技能");
        assert_eq!(desc, "一句话说明");
        assert!(body.starts_with("# 标题"));

        let raw2 = "# 没有 front matter\n\n第一段说明文字。\n更多说明。\n\n第二段不需要。\n";
        let (title, desc, _) = parse_skill_markdown(raw2, "fallback").unwrap();
        assert_eq!(title, "没有 front matter");
        assert_eq!(desc, "第一段说明文字。 更多说明。");

        let raw3 = "只有正文，没有标题。\n";
        let (title, desc, body) = parse_skill_markdown(raw3, "fallback").unwrap();
        assert_eq!(title, "fallback");
        assert_eq!(desc, "只有正文，没有标题。");
        assert_eq!(body, "只有正文，没有标题。");

        assert!(parse_skill_markdown("   \n  ", "x").is_none());
    }

    #[test]
    fn skill_layers_override_by_priority() {
        let root = temp_dir("merge");
        let pet_dir = root.join("pet-skills");
        let global_dir = root.join("global-skills");
        std::fs::create_dir_all(pet_dir.join("note-taking")).unwrap();
        std::fs::create_dir_all(global_dir.join("note-taking")).unwrap();
        std::fs::write(
            pet_dir.join("note-taking").join("SKILL.md"),
            "# 宠物版笔记\n\n宠物单独设置的技能。\n",
        )
        .unwrap();
        std::fs::write(
            global_dir.join("note-taking").join("SKILL.md"),
            "# 全局版笔记\n\n全局技能池。\n",
        )
        .unwrap();
        std::fs::write(
            global_dir.join("my-skill.md"),
            "# 自定义技能\n\n单文件技能。\n",
        )
        .unwrap();

        let global = load_skills_in_dir(&global_dir, "global", None);
        let pet = load_skills_in_dir(&pet_dir, "pet", None);
        let merged = merge_skills(vec![builtin_skills(), global, pet]);
        let note = merged
            .iter()
            .find(|s| s.summary.name == "note-taking")
            .unwrap();
        assert_eq!(note.summary.source, "pet");
        assert_eq!(note.summary.title, "宠物版笔记");
        let custom = merged
            .iter()
            .find(|s| s.summary.name == "my-skill")
            .unwrap();
        assert_eq!(custom.summary.source, "global");
        assert!(merged
            .iter()
            .any(|s| s.summary.name == "system-doctor" && s.summary.source == "builtin"));
        // 内置 4 个技能都在
        for name in [
            "daily-briefing",
            "system-doctor",
            "note-taking",
            "code-helper",
        ] {
            assert!(builtin_skills().iter().any(|s| s.summary.name == name));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    fn mk_skill(name: &str, source: &str) -> SkillDetail {
        SkillDetail {
            summary: SkillSummary {
                name: name.to_string(),
                title: name.to_string(),
                description: String::new(),
                source: source.to_string(),
                extension_id: if source == "extension" {
                    Some("com.example.demo".to_string())
                } else {
                    None
                },
            },
            content: "# body".to_string(),
        }
    }

    #[test]
    fn pet_state_defaults_builtin_on_and_others_off() {
        let skills = vec![
            mk_skill("daily-briefing", "builtin"),
            mk_skill("note-taking", "pet"),
            mk_skill("weekly-review", "global"),
            mk_skill("weather-report", "extension"),
        ];
        // 默认状态：内置与宠物专属启用；全局 / 扩展默认关闭（未安装）
        let names: Vec<String> = filter_enabled_skills(skills.clone(), &PetSkillState::default())
            .into_iter()
            .map(|s| s.summary.name)
            .collect();
        assert_eq!(names, vec!["daily-briefing", "note-taking"]);

        // 安装全局技能后可见，未安装的扩展技能仍不可见
        let installed = PetSkillState {
            installed: vec!["weekly-review".into()],
            disabled: vec![],
        };
        let names: Vec<String> = filter_enabled_skills(skills.clone(), &installed)
            .into_iter()
            .map(|s| s.summary.name)
            .collect();
        assert!(names.contains(&"weekly-review".to_string()));
        assert!(!names.contains(&"weather-report".to_string()));

        // 关闭内置技能后不可见；关闭已安装技能也不可见
        let disabled = PetSkillState {
            installed: vec!["weekly-review".into()],
            disabled: vec!["daily-briefing".into(), "weekly-review".into()],
        };
        let names: Vec<String> = filter_enabled_skills(skills, &disabled)
            .into_iter()
            .map(|s| s.summary.name)
            .collect();
        assert_eq!(names, vec!["note-taking"]);

        // 全局同名技能覆盖内置后，来源是 global：未安装时连内置也不可见（需安装后启用）
        let global_note = vec![mk_skill("note-taking", "global")];
        assert!(filter_enabled_skills(global_note.clone(), &PetSkillState::default()).is_empty());
        let names = filter_enabled_skills(
            global_note,
            &PetSkillState {
                installed: vec!["note-taking".into()],
                disabled: vec![],
            },
        );
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn pet_skill_state_roundtrip_preserves_meta() {
        let dir = temp_dir("state");
        std::fs::write(
            dir.join("pet.json"),
            r#"{"id":"p1","name":"小鲸鱼","skinId":"p1","skills":["weekly-review"],"createdAt":123}"#,
        )
        .unwrap();
        let state = read_pet_skill_state(&dir);
        assert_eq!(state.installed, vec!["weekly-review".to_string()]);
        assert!(
            state.disabled.is_empty(),
            "旧 pet.json 缺 disabledSkills 时按空处理"
        );

        write_pet_skill_state(
            &dir,
            &PetSkillState {
                installed: vec!["weekly-review".into(), "other-one".into()],
                disabled: vec!["daily-briefing".into()],
            },
        )
        .unwrap();
        let meta = crate::pet::read_pet_meta(&dir).unwrap();
        assert_eq!(meta["name"], "小鲸鱼", "保留原有字段");
        assert_eq!(meta["createdAt"], 123);
        assert_eq!(meta["disabledSkills"][0], "daily-briefing");
        let state = read_pet_skill_state(&dir);
        assert_eq!(
            state.installed,
            vec!["weekly-review".to_string(), "other-one".to_string()]
        );
        assert_eq!(state.disabled, vec!["daily-briefing".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn test_paths(root: &Path) -> crate::pet::PetPaths {
        let pet_dir = root.join("pets").join("p1");
        std::fs::create_dir_all(pet_dir.join("skills")).unwrap();
        std::fs::create_dir_all(root.join("skills")).unwrap();
        crate::pet::PetPaths {
            pet_id: "p1".to_string(),
            root: root.to_path_buf(),
            workspace: pet_dir.join("workspace"),
            persona_file: pet_dir.join("persona.yaml"),
            data_db: pet_dir.join("data.db"),
            pet_dir,
            is_default_root: true,
        }
    }

    #[test]
    fn pet_skill_delete_roundtrip_and_source_guard() {
        let root = temp_dir("pet-skill");
        let paths = test_paths(&root);
        std::fs::write(
            paths.pet_dir.join("pet.json"),
            r#"{"id":"p1","name":"小鲸鱼","disabledSkills":["weekly-report"]}"#,
        )
        .unwrap();
        // AI 用 write_file 写到 ../skills/<name>/SKILL.md 的内容（这里直接落盘模拟）
        let skill_dir = paths.pet_dir.join("skills").join("weekly-report");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: \"weekly-report\"\ntitle: \"周报助手\"\ndescription: \"整理周报\"\n---\n\n# 步骤\n1. 汇总\n",
        )
        .unwrap();
        let loaded = load_skills_in_dir(&paths.pet_dir.join("skills"), "pet", None);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].summary.title, "周报助手");

        // 删除宠物专属技能：目录移除、disabledSkills 清理
        remove_pet_skill_files(&paths, "weekly-report").unwrap();
        assert!(!paths.pet_dir.join("skills").join("weekly-report").exists());
        let state = read_pet_skill_state(&paths.pet_dir);
        assert!(!state.disabled.iter().any(|n| n == "weekly-report"));

        // 单文件技能也能删
        let single = paths.pet_dir.join("skills").join("quick-note.md");
        std::fs::write(&single, "# 快记\n\n简短笔记。\n").unwrap();
        remove_pet_skill_files(&paths, "quick-note").unwrap();
        assert!(!single.exists());

        // 全局池 / 内置 / 不存在的技能拒绝删除
        let global_dir = root.join("skills").join("global-one");
        std::fs::create_dir_all(&global_dir).unwrap();
        std::fs::write(global_dir.join("SKILL.md"), "# 全局\n\n全局技能。\n").unwrap();
        assert!(remove_pet_skill_files(&paths, "global-one").is_err());
        assert!(remove_pet_skill_files(&paths, "note-taking").is_err());
        assert!(remove_pet_skill_files(&paths, "no-such-skill").is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_source_resolves_name_and_validates() {
        let dir = temp_dir("import");
        let file = dir.join("Weekly-Review.md");
        std::fs::write(&file, "# 周报\n\n每周整理。\n").unwrap();
        let (name, raw) = resolve_import_source(file.to_str().unwrap()).unwrap();
        assert_eq!(name, "weekly-review");
        assert!(raw.contains("周报"));

        let skill_dir = dir.join("team-notes");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\ntitle: 团队笔记\n---\n正文\n",
        )
        .unwrap();
        let (name, _) = resolve_import_source(skill_dir.to_str().unwrap()).unwrap();
        assert_eq!(name, "team-notes");
        let (name, _) =
            resolve_import_source(skill_dir.join("SKILL.md").to_str().unwrap()).unwrap();
        assert_eq!(name, "team-notes");

        let bad_name = dir.join("Bad Name.md");
        std::fs::write(&bad_name, "# x\n").unwrap();
        assert!(resolve_import_source(bad_name.to_str().unwrap()).is_err());
        let txt = dir.join("skill.txt");
        std::fs::write(&txt, "# x\n").unwrap();
        assert!(resolve_import_source(txt.to_str().unwrap()).is_err());
        let empty = dir.join("empty-one.md");
        std::fs::write(&empty, "   \n").unwrap();
        assert!(resolve_import_source(empty.to_str().unwrap()).is_err());
        assert!(resolve_import_source("").is_err());
        assert!(resolve_import_source(dir.join("missing.md").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
