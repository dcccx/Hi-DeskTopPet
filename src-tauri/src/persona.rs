//! 宠物人格（`persona.yaml`，docs/05 §5）
//!
//! 人格与皮肤解耦：一个皮肤可以配不同人格，换肤不改人格。
//! 这里只负责「存 / 读 / 校验 / 归一」人格文件；把人格拼进 system prompt 在
//! 前端 `src/core/ai/persona.ts` 做（模型调用在前端 pi 适配层里）。
//!
//! 存储约定：
//!   - 内置人格（`default` 贴心小助手 / `whale` 鲸鱼娘）写死在代码里，只读
//!   - 自定义人格存在 `<数据目录>/personas/<id>.yaml`，可新建 / 编辑 / 删除
//!   - 当前选中的人格 id 记在配置 `ai.persona`（缺省 `default`）
//!   - 所有字段在归一化时去空白、限长、过滤空项，避免手写 YAML 把提示词撑爆

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};

/// 默认人格 id（配置缺省 / 人格文件丢失时回落）
pub const DEFAULT_PERSONA_ID: &str = "default";
/// 人格 id 的最大字符数
const ID_MAX_CHARS: usize = 32;
/// 人格 YAML 文本上限（字节）
const YAML_MAX_BYTES: usize = 32 * 1024;
/// 自定义人格数量上限
const CUSTOM_MAX: usize = 50;

/// 内置「贴心小助手」——默认人格，不抢戏、不带口癖
const BUILTIN_DEFAULT_YAML: &str = r#"# 内置人格：贴心小助手（只读）
name: 贴心小助手
description: 温和、可靠、说话简洁的默认桌宠伙伴。
traits:
  - 贴心
  - 简洁
  - 可靠
speech:
  style: 自然口语，短句为主，先给结论再说细节
  emoji: false
  formality: 亲切随和
behavior:
  morningGreeting: 早上好，今天也一起加油吧。
  idleChatter:
    - 需要的时候双击我就好
    - 记得休息一下眼睛
  tiredResponse: 听起来有点累了，先歇一会儿吧。
  praiseStyle: 真诚具体，不夸张
  refuseStyle: 直白说明原因并给出替代建议
"#;

/// 内置「鲸鱼娘」——示例人格，演示台词池与 cue 映射
const BUILTIN_WHALE_YAML: &str = r#"# 内置人格：鲸鱼娘（只读）
name: 鲸鱼娘
description: 活泼、有点迷糊、又很关心人的小鲸鱼桌宠。
traits:
  - 活泼
  - 有点迷糊
  - 关心人
speech:
  style: 短句 + 颜文字，偶尔拖长音
  emoji: true
  formality: 亲昵
  catchphrases:
    - 嘿嘿~
    - 诶嘿
    - 咕噜咕噜
behavior:
  morningGreeting: 早呀，今天也要元气满满哦~
  idleChatter:
    - 在摸鱼中……
    - 工作顺利吗？
    - 要不要歇一会儿呀
  tiredResponse: 看起来你有点累，要不要休息一下？
  praiseStyle: 夸张的彩虹屁，但得很真诚
  refuseStyle: 委婉但坚定
lines:
  click:
    - 唔？戳我干嘛呀
    - 诶嘿，在的在的
    - 别戳啦，会晕的~
  doubleClick:
    - 哇——两下！
    - 开聊开聊！
    - 叫我有什么事呀？
  idle:
    - 在摸鱼中……
    - 该喝水啦
    - 咕噜咕噜~
    - 今天也辛苦啦
  dragEnd:
    - 就住这儿啦？
    - 视野不错嘛
  greet:
    - 我浮上来啦~
    - 今天也一起吧
cues:
  think: 思考
  drop: 惊讶
  success: 庆祝
  error: 生气
  click: 点击回应
  doubleClick: 双击
"#;

/// 新建自定义人格时的模板（`persona_template` 命令返回给设置页预填）
const PERSONA_TEMPLATE_YAML: &str = r#"# 自定义人格（每个文件一个人格，文件名就是人格 id）
name: 我的桌宠
description: 一句话描述这个桌宠的性格。
traits:
  - 友善
speech:
  style: 自然口语短句
  emoji: true
  formality: 随和
  catchphrases: []
behavior:
  morningGreeting: 早上好呀~
  idleChatter:
    - 今天过得怎么样？
  tiredResponse: 累了就休息一下吧。
  praiseStyle: 真诚具体
  refuseStyle: 委婉但坚定
# lines 可覆盖台词池（click / doubleClick / idle / dragEnd / greet）
lines:
  click:
    - 嗯？
# cues 可按当前皮肤的动作/表情名关键词指定语义表演
# （think / drop / success / error / click / doubleClick）
cues:
  think: 思考
"#;

/// 内置人格表（顺序即设置页列表顺序）
const BUILTINS: &[(&str, &str)] = &[
    (DEFAULT_PERSONA_ID, BUILTIN_DEFAULT_YAML),
    ("whale", BUILTIN_WHALE_YAML),
];

/* -------------------------------------------------------------------------- */
/* 数据结构                                                                    */
/* -------------------------------------------------------------------------- */

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaSpeech {
    /// 说话风格（如「短句 + 颜文字」）
    pub style: String,
    /// 是否允许使用表情符号
    pub emoji: bool,
    /// 称呼 / 正式程度（如「亲昵」「随和」）
    pub formality: String,
    /// 口癖列表
    pub catchphrases: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaBehavior {
    /// 早间问候
    pub morning_greeting: String,
    /// 闲着时说的话（也用于台词池 idle 的兜底）
    pub idle_chatter: Vec<String>,
    /// 用户疲惫时的回应方式
    pub tired_response: String,
    /// 夸奖风格
    pub praise_style: String,
    /// 拒绝风格
    pub refuse_style: String,
}

/// 人格覆盖的台词池（与前端 `LineTrigger` 对齐；某项为空则不覆盖，回落皮肤 / 默认池）
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaLines {
    pub click: Vec<String>,
    pub double_click: Vec<String>,
    pub idle: Vec<String>,
    pub drag_end: Vec<String>,
    pub greet: Vec<String>,
}

/// 人格对语义 cue 的动作 / 表情偏好：按当前皮肤动作名关键词匹配
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaCues {
    pub think: String,
    pub drop: String,
    pub success: String,
    pub error: String,
    pub click: String,
    pub double_click: String,
}

/// `persona.yaml` 的文档结构
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PersonaDoc {
    pub name: String,
    pub description: String,
    pub traits: Vec<String>,
    pub speech: PersonaSpeech,
    pub behavior: PersonaBehavior,
    pub lines: PersonaLines,
    pub cues: PersonaCues,
}

/// 设置页人格下拉的一项
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PersonaSummary {
    pub id: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
}

/// 人格详情（含原始 / 规范 YAML，编辑对话框用）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PersonaDetail {
    pub id: String,
    pub builtin: bool,
    pub yaml: String,
    pub persona: PersonaDoc,
}

/* -------------------------------------------------------------------------- */
/* 校验与归一                                                                  */
/* -------------------------------------------------------------------------- */

/// 人格 id 允许中文等 Unicode 字母数字、`-`、`_`，1–32 个字符（同时充当文件名）
///
/// ASCII 大写字母仍不接受（`ai.persona` 归一化会转小写）；不允许空格、点、路径分隔符与
/// 控制字符 —— 既防路径穿越，也保证文件名在各平台可用。Windows 保留设备名（CON / PRN /
/// AUX / NUL / COM1-9 / LPT1-9）单独排除，否则创建文件会失败或打开设备。
pub fn is_valid_id(id: &str) -> bool {
    let count = id.chars().count();
    if count == 0 || count > ID_MAX_CHARS {
        return false;
    }
    let chars_ok = id.chars().all(|c| {
        c == '-'
            || c == '_'
            || c.is_ascii_lowercase()
            || c.is_ascii_digit()
            || (!c.is_ascii() && c.is_alphanumeric())
    });
    chars_ok && !is_reserved_windows_name(id)
}

/// Windows 保留设备名（不区分大小写）不能用作文件名主干
fn is_reserved_windows_name(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|prefix| {
            lower
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.len() == 1 && matches!(rest.as_bytes()[0], b'1'..=b'9'))
        })
}

pub fn is_builtin(id: &str) -> bool {
    BUILTINS.iter().any(|(builtin_id, _)| *builtin_id == id)
}

fn builtin_yaml(id: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .find(|(builtin_id, _)| *builtin_id == id)
        .map(|(_, yaml)| *yaml)
}

/// 合并空白并限长（字符数）
fn clean(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.chars().take(max_chars).collect()
}

fn clean_list(items: Vec<String>, max_items: usize, max_chars: usize) -> Vec<String> {
    items
        .into_iter()
        .map(|item| clean(&item, max_chars))
        .filter(|item| !item.is_empty())
        .take(max_items)
        .collect()
}

impl PersonaDoc {
    /// 归一化：去空白、过滤空项、限长。手写 YAML 再离谱也不会把提示词撑爆
    pub fn normalized(mut self) -> Self {
        self.name = clean(&self.name, 40);
        self.description = clean(&self.description, 200);
        self.traits = clean_list(self.traits, 8, 16);

        self.speech.style = clean(&self.speech.style, 120);
        self.speech.formality = clean(&self.speech.formality, 40);
        self.speech.catchphrases = clean_list(self.speech.catchphrases, 8, 24);

        self.behavior.morning_greeting = clean(&self.behavior.morning_greeting, 120);
        self.behavior.idle_chatter = clean_list(self.behavior.idle_chatter, 12, 60);
        self.behavior.tired_response = clean(&self.behavior.tired_response, 120);
        self.behavior.praise_style = clean(&self.behavior.praise_style, 120);
        self.behavior.refuse_style = clean(&self.behavior.refuse_style, 120);

        let lines = &mut self.lines;
        lines.click = clean_list(std::mem::take(&mut lines.click), 12, 60);
        lines.double_click = clean_list(std::mem::take(&mut lines.double_click), 12, 60);
        lines.idle = clean_list(std::mem::take(&mut lines.idle), 12, 60);
        lines.drag_end = clean_list(std::mem::take(&mut lines.drag_end), 12, 60);
        lines.greet = clean_list(std::mem::take(&mut lines.greet), 12, 60);

        self.cues.think = clean(&self.cues.think, 24);
        self.cues.drop = clean(&self.cues.drop, 24);
        self.cues.success = clean(&self.cues.success, 24);
        self.cues.error = clean(&self.cues.error, 24);
        self.cues.click = clean(&self.cues.click, 24);
        self.cues.double_click = clean(&self.cues.double_click, 24);
        self
    }
}

/// 解析 YAML 并归一；`name` 为空视为无效人格
pub fn parse_persona(yaml: &str) -> Result<PersonaDoc, String> {
    if yaml.len() > YAML_MAX_BYTES {
        return Err(format!("人格文件过大（上限 {} KB）", YAML_MAX_BYTES / 1024));
    }
    let doc: PersonaDoc =
        serde_yaml::from_str(yaml).map_err(|e| format!("人格 YAML 解析失败: {e}"))?;
    let doc = doc.normalized();
    if doc.name.is_empty() {
        return Err("人格缺少 name（显示名称不能为空）".to_string());
    }
    Ok(doc)
}

/// 把归一后的人格写回规范 YAML
pub fn to_yaml(doc: &PersonaDoc) -> Result<String, String> {
    serde_yaml::to_string(doc).map_err(|e| format!("人格序列化失败: {e}"))
}

fn summary_of(id: &str, doc: &PersonaDoc, builtin: bool) -> PersonaSummary {
    PersonaSummary {
        id: id.to_string(),
        name: doc.name.clone(),
        description: doc.description.clone(),
        builtin,
    }
}

fn builtin_detail(id: &str) -> Option<PersonaDetail> {
    let yaml = builtin_yaml(id)?;
    let persona = parse_persona(yaml).ok()?;
    Some(PersonaDetail {
        id: id.to_string(),
        builtin: true,
        yaml: yaml.to_string(),
        persona,
    })
}

/* -------------------------------------------------------------------------- */
/* 文件读写（纯函数，便于单测）                                                 */
/* -------------------------------------------------------------------------- */

/// 用户自定义人格目录
pub fn persona_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    crate::paths::app_data_dir(app).map(|dir| dir.join("personas"))
}

fn custom_file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.yaml"))
}

fn read_custom(dir: &Path, id: &str) -> Result<Option<(String, PersonaDoc)>, String> {
    let path = custom_file(dir, id);
    if !path.is_file() {
        return Ok(None);
    }
    let meta = std::fs::metadata(&path).map_err(|e| format!("读取人格文件失败: {e}"))?;
    if meta.len() as usize > YAML_MAX_BYTES {
        return Err("人格文件过大".to_string());
    }
    let yaml = std::fs::read_to_string(&path).map_err(|e| format!("读取人格文件失败: {e}"))?;
    let doc = parse_persona(&yaml).map_err(|e| format!("人格「{id}」无效：{e}"))?;
    Ok(Some((yaml, doc)))
}

/// 列出内置 + 自定义人格（自定义按文件名排序；解析失败的文件跳过并记日志）
pub fn list_in(dir: &Path) -> Vec<PersonaSummary> {
    let mut out: Vec<PersonaSummary> = BUILTINS
        .iter()
        .filter_map(|(id, _)| {
            let detail = builtin_detail(id)?;
            Some(summary_of(id, &detail.persona, true))
        })
        .collect();

    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut custom: Vec<PersonaSummary> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if !is_valid_id(id) || is_builtin(id) {
            continue;
        }
        match read_custom(dir, id) {
            Ok(Some((_, doc))) => custom.push(summary_of(id, &doc, false)),
            Ok(None) => {}
            Err(err) => log::warn!("跳过无效人格文件 {}: {err}", path.display()),
        }
    }
    custom.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    out.extend(custom);
    out
}

pub fn get_in(dir: &Path, id: &str) -> Result<PersonaDetail, String> {
    if !is_valid_id(id) {
        return Err(format!("不合法的人格 id：{id}"));
    }
    if let Some(detail) = builtin_detail(id) {
        return Ok(detail);
    }
    match read_custom(dir, id)? {
        Some((yaml, persona)) => Ok(PersonaDetail {
            id: id.to_string(),
            builtin: false,
            yaml,
            persona,
        }),
        None => Err(format!("人格不存在：{id}")),
    }
}

/// 保存自定义人格：校验 → 归一 → 规范 YAML 原子落盘
pub fn save_in(dir: &Path, id: &str, yaml: &str) -> Result<PersonaDetail, String> {
    let id = id.trim();
    if !is_valid_id(id) {
        return Err("人格 id 只允许中文、小写字母、数字、- 和 _（1–32 个字符）".to_string());
    }
    if is_builtin(id) {
        return Err("内置人格不可修改，请换一个 id 新建自定义人格".to_string());
    }

    let exists = custom_file(dir, id).is_file();
    if !exists {
        let count = list_in(dir).iter().filter(|p| !p.builtin).count();
        if count >= CUSTOM_MAX {
            return Err(format!("自定义人格最多 {CUSTOM_MAX} 个，请先删除不用的"));
        }
    }

    let doc = parse_persona(yaml)?;
    let canonical = to_yaml(&doc)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("创建人格目录失败: {e}"))?;
    let path = custom_file(dir, id);
    let tmp = dir.join(format!(".{id}.yaml.tmp"));
    std::fs::write(&tmp, canonical.as_bytes()).map_err(|e| format!("写人格文件失败: {e}"))?;
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("保存人格文件失败: {err}"));
    }
    Ok(PersonaDetail {
        id: id.to_string(),
        builtin: false,
        yaml: canonical,
        persona: doc,
    })
}

pub fn delete_in(dir: &Path, id: &str) -> Result<bool, String> {
    if !is_valid_id(id) {
        return Err(format!("不合法的人格 id：{id}"));
    }
    if is_builtin(id) {
        return Err("内置人格不能删除".to_string());
    }
    let path = custom_file(dir, id);
    if !path.is_file() {
        return Ok(false);
    }
    std::fs::remove_file(&path).map_err(|e| format!("删除人格文件失败: {e}"))?;
    Ok(true)
}

/* -------------------------------------------------------------------------- */
/* Tauri 命令                                                                  */
/* -------------------------------------------------------------------------- */

#[tauri::command]
pub fn persona_list<R: Runtime>(app: AppHandle<R>) -> Result<Vec<PersonaSummary>, String> {
    let dir = persona_dir(&app)?;
    Ok(list_in(&dir))
}

#[tauri::command]
pub fn persona_get<R: Runtime>(app: AppHandle<R>, id: String) -> Result<PersonaDetail, String> {
    let dir = persona_dir(&app)?;
    get_in(&dir, id.trim())
}

#[tauri::command]
pub fn persona_save<R: Runtime>(
    app: AppHandle<R>,
    id: String,
    yaml: String,
) -> Result<PersonaDetail, String> {
    let dir = persona_dir(&app)?;
    save_in(&dir, &id, &yaml)
}

#[tauri::command]
pub fn persona_delete<R: Runtime>(app: AppHandle<R>, id: String) -> Result<bool, String> {
    let dir = persona_dir(&app)?;
    delete_in(&dir, id.trim())
}

/// 新建人格对话框的初始模板
#[tauri::command]
pub fn persona_template() -> String {
    PERSONA_TEMPLATE_YAML.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "desktoppet-persona-test-{}-{seq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn builtin_personas_parse_and_list_first() {
        let tmp = TempDir::new();
        let list = list_in(&tmp.0);
        let ids: Vec<_> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["default", "whale"]);
        assert!(list.iter().all(|p| p.builtin));
        assert_eq!(list[0].name, "贴心小助手");
        assert_eq!(list[1].name, "鲸鱼娘");

        let whale = get_in(&tmp.0, "whale").unwrap();
        assert!(whale.builtin);
        assert!(!whale.persona.traits.is_empty());
        assert_eq!(whale.persona.lines.click.len(), 3);
        assert_eq!(whale.persona.cues.think, "思考");
        assert!(whale.yaml.contains("name:"));
    }

    #[test]
    fn template_is_valid_and_savable() {
        let doc = parse_persona(PERSONA_TEMPLATE_YAML).expect("模板必须是合法人格");
        assert_eq!(doc.name, "我的桌宠");
        let tmp = TempDir::new();
        let saved = save_in(&tmp.0, "my-pet_1", PERSONA_TEMPLATE_YAML).unwrap();
        assert!(!saved.builtin);
        assert!(tmp.0.join("my-pet_1.yaml").is_file());
        assert!(saved.yaml.contains("name: 我的桌宠"));
    }

    #[test]
    fn save_get_list_delete_roundtrip() {
        let tmp = TempDir::new();
        let yaml = "name:  测试人格 \ndescription: 一句话\ntraits: [活泼, 细心, \"\"]\n";
        let saved = save_in(&tmp.0, "custom", yaml).unwrap();
        assert_eq!(saved.persona.name, "测试人格");
        assert_eq!(saved.persona.traits, vec!["活泼", "细心"], "空项被过滤");

        let list = list_in(&tmp.0);
        assert_eq!(list.len(), 3);
        assert_eq!(list.last().unwrap().id, "custom");
        assert!(!list.last().unwrap().builtin);

        let got = get_in(&tmp.0, "custom").unwrap();
        assert_eq!(got.persona.description, "一句话");
        assert_eq!(got.yaml, saved.yaml, "读回应是规范 YAML");

        assert!(delete_in(&tmp.0, "custom").unwrap());
        assert!(!delete_in(&tmp.0, "custom").unwrap());
        assert!(get_in(&tmp.0, "custom").is_err());
    }

    #[test]
    fn accepts_chinese_ids_and_still_rejects_unsafe_names() {
        let tmp = TempDir::new();
        for id in ["大肥鱼", "傲娇学姐2", "鲸鱼-娘_1"] {
            assert!(is_valid_id(id), "{id} 应该合法");
            let saved = save_in(&tmp.0, id, "name: 测试中文 id").unwrap();
            assert_eq!(saved.id, id);
            assert!(tmp.0.join(format!("{id}.yaml")).is_file());
            assert_eq!(get_in(&tmp.0, id).unwrap().persona.name, "测试中文 id");
        }
        let ids: Vec<_> = list_in(&tmp.0).into_iter().map(|p| p.id).collect();
        assert!(ids.contains(&"大肥鱼".to_string()));
        assert!(delete_in(&tmp.0, "大肥鱼").unwrap());

        // 路径分隔符 / 点 / 空格 / 大写 / 超长 / Windows 保留名仍拒绝
        for bad in [
            "",
            "a/b",
            "a\\b",
            "..",
            "a.b",
            "带 空格",
            "BadCase",
            "con",
            "NUL",
            "com1",
            &"啊".repeat(33),
        ] {
            assert!(!is_valid_id(bad), "{bad:?} 应该非法");
            assert!(save_in(&tmp.0, bad, "name: x").is_err());
        }
    }

    #[test]
    fn rejects_bad_ids_builtin_overwrite_and_invalid_yaml() {
        let tmp = TempDir::new();
        assert!(save_in(&tmp.0, "../evil", "name: x").is_err());
        assert!(save_in(&tmp.0, "BadCase", "name: x").is_err());
        assert!(save_in(&tmp.0, "", "name: x").is_err());
        assert!(
            save_in(&tmp.0, "default", "name: 篡改").is_err(),
            "内置人格只读"
        );
        assert!(delete_in(&tmp.0, "whale").is_err());
        assert!(save_in(&tmp.0, "no-name", "description: 无名").is_err());
        assert!(save_in(&tmp.0, "broken", "name: [未闭合").is_err());
        assert!(get_in(&tmp.0, "missing").is_err());
        assert!(get_in(&tmp.0, "../x").is_err());
    }

    #[test]
    fn normalization_trims_and_caps_fields() {
        let long = "啊".repeat(300);
        let yaml = format!(
            "name: \"  {long}  \"\ntraits:\n{}speech:\n  catchphrases: [a, b, c, d, e, f, g, h, i]\nlines:\n  click: []\n",
            (0..20).map(|i| format!("  - t{i}\n")).collect::<String>()
        );
        let doc = parse_persona(&yaml).unwrap();
        assert_eq!(doc.name.chars().count(), 40);
        assert_eq!(doc.traits.len(), 8);
        assert_eq!(doc.speech.catchphrases.len(), 8);
        assert!(doc.lines.click.is_empty());
    }

    #[test]
    fn invalid_custom_files_are_skipped_in_list() {
        let tmp = TempDir::new();
        std::fs::write(tmp.0.join("good.yaml"), "name: 好人").unwrap();
        std::fs::write(tmp.0.join("bad.yaml"), "name: [未闭合").unwrap();
        std::fs::write(tmp.0.join("default.yaml"), "name: 同名文件").unwrap();
        std::fs::write(tmp.0.join("note.txt"), "name: 非 yaml").unwrap();
        let list = list_in(&tmp.0);
        let ids: Vec<_> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["default", "whale", "good"]);
    }
}
