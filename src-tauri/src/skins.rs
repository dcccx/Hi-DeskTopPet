//! 皮肤扫描与版本检测
//!
//! 职责：
//!   - 扫描皮肤目录，推断类型与入口文件
//!   - 检测 Spine 素材版本（3.x / 4.x），以便选择匹配的运行时
//!   - 生成 `skin.json` 草稿

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 皮肤类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkinType {
    Live2d,
    Spine,
    Model3d,
    Video,
    Frames,
    Static,
}

impl SkinType {
    /// 类型标识，供前端与 manifest 对齐
    pub fn as_str(self) -> &'static str {
        match self {
            SkinType::Live2d => "live2d",
            SkinType::Spine => "spine",
            SkinType::Model3d => "model3d",
            SkinType::Video => "video",
            SkinType::Frames => "frames",
            SkinType::Static => "static",
        }
    }

    /// 从数据库里存的字符串还原
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "live2d" => SkinType::Live2d,
            "spine" => SkinType::Spine,
            "model3d" => SkinType::Model3d,
            "video" => SkinType::Video,
            "frames" => SkinType::Frames,
            "static" => SkinType::Static,
            _ => return None,
        })
    }
}

/// Spine 素材版本信息（对外 camelCase）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpineVersion {
    /// 主版本：3 或 4
    pub major: u32,
    /// 完整版本字符串
    pub version: String,
    /// 检测来源
    pub detected_from: String,
}

/// 帧序方向（仅网格图）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GridMajor {
    /// 行优先：先从左到右，再换行（spritesheet 的常见排法）
    Row,
    /// 列优先：先从上到下，再换列
    Col,
}

/// 序列帧的帧来源
///
/// 两种素材形态差别很大，所以做成 tagged enum 而不是散落几个 Option 字段：
/// - `Sequence`：一个目录里若干张等尺寸 PNG（按文件名自然排序）
/// - `Grid`：一张等距网格图，需要列数/行数/帧序
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum FrameSpec {
    Sequence {
        /// 相对素材目录的文件路径，已按自然序排好
        files: Vec<String>,
        fps: f32,
    },
    Grid {
        /// 网格图文件，相对素材目录
        sheet: String,
        cols: u32,
        rows: u32,
        fps: f32,
        major: GridMajor,
    },
}

/// 网格图的可选 sidecar 配置文件名
///
/// 为什么用 sidecar 而不是让用户在导入向导里填：网格参数（列数/行数/帧序）是素材
/// 作者才知道的事实，写进素材目录比每次导入都靠人猜更可靠，也方便素材随包分发。
pub const FRAMES_SIDECAR: &str = "frames.json";

/// 动作来源类型
///
/// 五种皮肤形态的「动作」语义完全不同（时间轴 / motion 组 / 帧序列 / 视频文件 /
/// 骨骼动画），但对上层必须长得一样：右键菜单、交互映射、将来的工具与 AI 都只认
/// `ActionSpec`，不需要知道底下是 Spine 还是 Live2D。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionKind {
    /// Spine 骨骼动画
    Spine,
    /// Live2D 动作组（组内可能有多条 motion，运行时随机挑一条播）
    Motion,
    /// Live2D 表情（只改面部，不打断当前动作）
    Expression,
    /// 序列帧 / 网格图
    Frames,
    /// 视频文件
    Video,
    /// glTF 动画片段
    Clip,
}

/// 一个可播放的「预设动作」
///
/// `id` 是跨渲染器的稳定标识（带类型前缀，避免同名动作撞车），也是右键菜单 id、
/// 事件参数与将来 AI 调用参数的唯一依据 —— 换句话说，它是这只宠物的「动作 API」。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionSpec {
    /// 稳定 id，形如 `spine:idle` / `live2d:motion:TapBody` / `frames:wave`。
    pub id: String,
    /// 菜单显示名。素材给的名字可读时直接用，不再翻译（原名本身就是作者的语言）。
    pub label: String,
    pub kind: ActionKind,
    /// 动画名 / motion 组名 / 表情名 / glTF clip 名。frames 与 video 不用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 视频文件相对路径（仅 video）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src: Option<String>,
    /// 帧来源（仅 frames）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<FrameSpec>,
    /// 是否循环。待机类为 true；点击 / 攻击类为 false（播完自动回待机）
    #[serde(default)]
    pub looping: bool,
}

impl ActionSpec {
    /// Spine 动画。待机类的名字（idle / loop / wait / stand）按循环播
    pub fn spine(name: &str) -> Self {
        Self {
            id: format!("spine:{name}"),
            label: name.to_string(),
            kind: ActionKind::Spine,
            name: Some(name.to_string()),
            src: None,
            frames: None,
            looping: is_looping_name(name),
        }
    }

    /// Live2D 动作组。
    ///
    /// 组内多条 motion 的挑法交给运行时（它是唯一能读到 motion 列表的一方），
    /// 这里只按组名判断是否循环。
    pub fn motion(group: &str) -> Self {
        Self {
            id: format!("live2d:motion:{group}"),
            label: group.to_string(),
            kind: ActionKind::Motion,
            name: Some(group.to_string()),
            src: None,
            frames: None,
            looping: is_looping_name(group),
        }
    }

    /// Live2D 表情。表情是叠加而非替换，播完不改变待机动作
    pub fn expression(name: &str) -> Self {
        Self {
            id: format!("live2d:expr:{name}"),
            label: name.to_string(),
            kind: ActionKind::Expression,
            name: Some(name.to_string()),
            src: None,
            frames: None,
            looping: false,
        }
    }

    /// 一组序列帧 / 网格图
    pub fn frames(slug: &str, label: &str, spec: FrameSpec) -> Self {
        Self {
            id: format!("frames:{slug}"),
            label: label.to_string(),
            kind: ActionKind::Frames,
            name: None,
            src: None,
            frames: Some(spec),
            // 帧组都是循环播的：它们没有「时长」概念，播完停在末帧反而不自然
            looping: true,
        }
    }

    /// 一个视频文件
    ///
    /// **id 必须唯一**。早先用文件名 slug 生成 id，而 slug 会把非 ASCII 字符整段抹成 `-`：
    /// 118 段中文名素材里 113 段都塌成同一个 `video:clip`，菜单项 id 跟着撞车，
    /// 点哪一段都只播第一段（2026-12-14 用户实测反馈）。
    /// 现在直接用**相对路径**做 id —— 它天然唯一，且跨平台只需把反斜杠归一成正斜杠。
    pub fn video(src: &str) -> Self {
        let label = Path::new(src)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(src)
            .to_string();
        // 与前端 `PetDirector` 的氛围池口径一致：待机 / 氛围类片段循环播，
        // 其余（点击回应、彩蛋、表演类）只播一遍，播完由渲染器回报 `ended` 回待机。
        let looping = is_video_looping_name(&label);
        Self {
            id: format!("video:{}", src.replace('\\', "/")),
            label,
            kind: ActionKind::Video,
            name: None,
            src: Some(src.to_string()),
            frames: None,
            looping,
        }
    }

    /// glTF 动画片段
    pub fn clip(name: &str) -> Self {
        Self {
            id: format!("clip:{name}"),
            label: name.to_string(),
            kind: ActionKind::Clip,
            name: Some(name.to_string()),
            src: None,
            frames: None,
            looping: is_looping_name(name),
        }
    }
}

/// 视频文件名是否属于「循环的氛围片段」
///
/// 视频的每段素材都是循环换源，没有时长声明；靠名字区分：
///   - 待机 / 氛围类（含下面关键词且不是点击回应 / 彩蛋等）→ 循环播，作为随机或待机基准
///   - 其余（点击回应、彩蛋、表演类）→ 只播一遍，播完回到待机基准片段
///
/// 关键词与 `src/core/pet/director.ts` 的 `AMBIENT_RE` / `NOT_AMBIENT_RE` 对齐，
/// 两边改一处要同步另一处（有单元测试钉住）。
fn is_video_looping_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    let ambient = [
        "待机",
        "呼吸",
        "悠闲",
        "东张西望",
        "张望",
        "踱步",
        "碎碎念",
        "小憩",
        "发呆",
        "伸懒腰",
        "摇摆",
        "摇晃",
        "哼歌",
        "哼唱",
        "idle",
        "breathe",
        "breath",
        "hum",
        "wander",
        "relax",
        "sway",
        "daydream",
        "doodle",
        "look around",
        "look_around",
    ];
    let excluded = [
        "点击回应",
        "彩蛋",
        "侧边栏",
        "被弹飞",
        "哈气",
        "攻击",
        "受击",
        "死亡",
        "attack",
        "hit",
        "die",
        "dead",
        "skill",
    ];
    if lower.contains("睡觉") && (lower.contains("开始") || lower.contains("起来")) {
        return false;
    }
    ambient.iter().any(|key| lower.contains(key)) && !excluded.iter().any(|key| lower.contains(key))
}

/// 名字看着就像「待机 / 循环」的动作默认循环播
///
/// 素材作者命名五花八门（Idle / idle_01 / stand / wait / loop），与其让用户逐个
/// 配循环标志，不如按命名习惯猜一个默认值 —— 猜错也只是「播完多停一会」，
/// 手动点一下就能重播，不是破坏性错误。
///
/// 刻意不收 `survey`（环视四周）：它是 Fox 这类模型的一次性表演动作，
/// 归成循环会让角色一直左右张望，反而看不出这是「播放中」。
fn is_looping_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    ["idle", "loop", "wait", "stand", "breath", "rest"]
        .iter()
        .any(|key| lower.contains(key))
}

/// 序列帧默认帧率
const DEFAULT_FPS: f32 = 12.0;

/// 扫描结果（对外 camelCase，与前端一致）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub skin_type: SkinType,
    /// 入口文件（相对目录）
    pub entry: String,
    /// 检测到的 Spine 版本（仅 spine 类型）
    pub spine_version: Option<SpineVersion>,
    /// 找到的候选入口（多于一个时供用户选择）
    pub candidates: Vec<String>,
    /// 可用动作名。
    ///
    /// - spine：骨骼里的动画名
    /// - live2d：model3.json 里的动作组名（Idle / Hammer / …），组内动作由前端随机挑
    pub animations: Vec<String>,
    /// Live2D 表情名（仅 live2d 类型）。前端用它在导入预览里报个数，运行时仍以
    /// 模型配置为准 —— 素材可能被用户替换，记录不该成为唯一真相。
    pub expressions: Vec<String>,
    /// 序列帧的帧来源（仅 frames 类型）
    pub frames: Option<FrameSpec>,
    /// 可播放的预设动作（跨渲染类型的统一列表）
    ///
    /// 与 `animations` 的区别：`animations` 是「素材里有哪些名字」的原始信息，
    /// 只对 Spine / Live2D / 3D 有意义；`actions` 才是用户能点的那一份，
    /// 并且给每个动作补了稳定 id 与循环标志。两者都留着：前者用于导入预览报
    /// 「素材概况」，后者用于菜单与将来的人工/AI 调用。
    #[serde(default)]
    pub actions: Vec<ActionSpec>,
}

/// 扫描皮肤目录
pub fn scan_skin(dir: &Path) -> Result<ScanResult, String> {
    if !dir.is_dir() {
        return Err(format!("目录不存在: {}", dir.display()));
    }

    let mut model3d: Vec<PathBuf> = Vec::new();
    let mut spine_json: Vec<PathBuf> = Vec::new();
    let mut spine_skel: Vec<PathBuf> = Vec::new();
    let mut model3d_files: Vec<PathBuf> = Vec::new();
    let mut videos: Vec<PathBuf> = Vec::new();
    let mut images: Vec<PathBuf> = Vec::new();

    collect_files(dir, &mut |path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let lower = name.to_lowercase();

        if lower.ends_with(".model3.json") {
            model3d.push(path.to_path_buf());
        } else if lower.ends_with(".skel") || lower.ends_with(".skel.bytes") {
            spine_skel.push(path.to_path_buf());
        } else if lower.ends_with(".json") {
            spine_json.push(path.to_path_buf());
        } else if lower.ends_with(".glb") || lower.ends_with(".gltf") {
            model3d_files.push(path.to_path_buf());
        } else if lower.ends_with(".mp4") || lower.ends_with(".webm") || lower.ends_with(".mov") {
            videos.push(path.to_path_buf());
        } else if lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            images.push(path.to_path_buf());
        }
    })?;

    // Live2D：入口是 .model3.json
    if !model3d.is_empty() {
        let entry = model3d[0].clone();
        let (animations, expressions) = read_live2d_actions(&entry);
        // 动作组排在前面：菜单里最常点的是动作，表情是配角
        let mut actions: Vec<ActionSpec> =
            animations.iter().map(|g| ActionSpec::motion(g)).collect();
        actions.extend(expressions.iter().map(|e| ActionSpec::expression(e)));
        return Ok(ScanResult {
            skin_type: SkinType::Live2d,
            entry: relative(&entry, dir)?,
            spine_version: None,
            candidates: model3d
                .iter()
                .filter_map(|p| relative(p, dir).ok())
                .collect(),
            animations,
            expressions,
            frames: None,
            actions,
        });
    }

    // Spine：骨骼文件
    //
    // 目录里任何一个 `.json` 都可能是 Spine 骨架，也可能是无关配置（`frames.json`
    // 就是本项目的 grid sidecar）。所以不能「见到 json 就当骨架」，必须真的能读出
    // `skeleton.spine` 才算数 —— 否则一份 sidecar 就能让整个目录扫描失败。
    let valid_spine_json: Vec<PathBuf> = spine_json
        .iter()
        .filter(|p| detect_spine_version(p).is_ok())
        .cloned()
        .collect();

    if !spine_skel.is_empty() || !valid_spine_json.is_empty() {
        // 优先 .skel（更可靠），其次 .json
        let candidates: Vec<PathBuf> = if !spine_skel.is_empty() {
            spine_skel.clone()
        } else {
            valid_spine_json
        };
        let entry = candidates[0].clone();

        let version = detect_spine_version(&entry)?;
        let animations = if entry.extension().and_then(|e| e.to_str()) == Some("json") {
            read_spine_animations(&entry)
        } else {
            Vec::new()
        };
        // 二进制 .skel 读不出动画名（表里只有偏移量，要完整解析二进制才拿得到），
        // 所以这类素材的动作列表为空 —— 运行时仍能播待机，只是右键里没有可选项。
        let actions: Vec<ActionSpec> = animations.iter().map(|n| ActionSpec::spine(n)).collect();

        return Ok(ScanResult {
            skin_type: SkinType::Spine,
            entry: relative(&entry, dir)?,
            spine_version: Some(version),
            candidates: candidates
                .iter()
                .filter_map(|p| relative(p, dir).ok())
                .collect(),
            animations,
            expressions: Vec::new(),
            frames: None,
            actions,
        });
    }

    // 3D
    if !model3d_files.is_empty() {
        let entry = model3d_files[0].clone();
        let clips = read_gltf_animations(&entry);
        let actions: Vec<ActionSpec> = clips.iter().map(|n| ActionSpec::clip(n)).collect();
        return Ok(ScanResult {
            skin_type: SkinType::Model3d,
            entry: relative(&entry, dir)?,
            spine_version: None,
            candidates: model3d_files
                .iter()
                .filter_map(|p| relative(p, dir).ok())
                .collect(),
            animations: clips,
            expressions: Vec::new(),
            frames: None,
            actions,
        });
    }

    // 视频
    if !videos.is_empty() {
        // 同一目录里的多个视频 = 多套动作，切动作就是换播放源。
        // 单文件素材自然得到一条动作，行为与以前一致。
        let rels: Vec<String> = videos
            .iter()
            .filter_map(|p| relative(p, dir).ok())
            .collect();
        let actions: Vec<ActionSpec> = rels.iter().map(|r| ActionSpec::video(r)).collect();
        return Ok(ScanResult {
            skin_type: SkinType::Video,
            entry: relative(&videos[0], dir)?,
            spine_version: None,
            candidates: videos
                .iter()
                .filter_map(|p| relative(p, dir).ok())
                .collect(),
            animations: Vec::new(),
            expressions: Vec::new(),
            frames: None,
            actions,
        });
    }

    // 图片：单张 = 静态，多张 = 序列帧；有 frames.json 时按它决定（支持单张网格图）
    if !images.is_empty() {
        let rel: Vec<String> = images
            .iter()
            .filter_map(|p| relative(p, dir).ok())
            .collect();
        let sorted = natural_sort(rel);

        let mut spec = read_frames_sidecar(dir, &sorted).unwrap_or_else(|| {
            if sorted.len() > 1 {
                FrameSpec::Sequence {
                    files: sorted.clone(),
                    fps: DEFAULT_FPS,
                }
            } else {
                // 单张图又没配网格 → 就是静态图，别硬当成 1 帧动画
                FrameSpec::Sequence {
                    files: Vec::new(),
                    fps: DEFAULT_FPS,
                }
            }
        });

        // 多组帧素材（`motions/idle/`、`motions/wave/`，或 sidecar 的 groups）：
        // 默认这一组取第一组，否则 `frames` 和入口会指向一堆混在一起的图。
        let groups = read_frame_groups(dir, &sorted);
        if let Some((_, first)) = groups.first() {
            spec = first.clone();
        }

        let is_frames = !matches!(&spec, FrameSpec::Sequence { files, .. } if files.is_empty());
        let entry = match &spec {
            FrameSpec::Grid { sheet, .. } => sheet.clone(),
            FrameSpec::Sequence { files, .. } if !files.is_empty() => files[0].clone(),
            _ => sorted.first().cloned().unwrap_or_default(),
        };

        let actions = if is_frames && groups.len() > 1 {
            groups
                .iter()
                .map(|(label, group)| ActionSpec::frames(&action_slug(label), label, group.clone()))
                .collect()
        } else if is_frames {
            vec![ActionSpec::frames("default", "默认序列", spec.clone())]
        } else {
            Vec::new()
        };

        return Ok(ScanResult {
            skin_type: if is_frames {
                SkinType::Frames
            } else {
                SkinType::Static
            },
            entry,
            spine_version: None,
            candidates: sorted,
            animations: Vec::new(),
            expressions: Vec::new(),
            frames: if is_frames { Some(spec) } else { None },
            actions,
        });
    }

    Err("目录中未找到可识别的素材（支持 Live2D / Spine / 3D / 视频 / 图片）".into())
}

/// 检测 Spine 素材版本
///
/// - `.json`：读顶层 `skeleton.spine` 字段（形如 "3.8.99"）
/// - `.skel`：读二进制头部的版本字符串
pub fn detect_spine_version(path: &Path) -> Result<SpineVersion, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    if ext == "json" {
        let text = fs::read_to_string(path).map_err(|e| format!("读取失败: {e}"))?;
        let v = serde_json::from_str::<serde_json::Value>(&text)
            .map_err(|e| format!("JSON 解析失败: {e}"))?;
        let version = v
            .get("skeleton")
            .and_then(|s| s.get("spine"))
            .and_then(|s| s.as_str())
            .ok_or_else(|| "JSON 骨架缺少 skeleton.spine 字段，无法确定版本".to_string())?
            .to_string();
        let major = version
            .split('.')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(3);
        Ok(SpineVersion {
            major,
            version,
            detected_from: "json:skeleton.spine".into(),
        })
    } else {
        // 二进制：头部含 "4.1.20" 之类的版本串
        let bytes = fs::read(path).map_err(|e| format!("读取失败: {e}"))?;
        let head = &bytes[..bytes.len().min(256)];

        // 版本串是 ASCII，格式为 <major>.<minor>.<patch>
        let mut version = String::new();
        let mut chars = head.iter().peekable();
        while let Some(&b) = chars.next() {
            if b.is_ascii_digit() {
                let mut num = String::new();
                num.push(b as char);
                while let Some(&c) = chars.peek() {
                    if c.is_ascii_digit() || *c == b'.' {
                        num.push(*c as char);
                        chars.next();
                    } else {
                        break;
                    }
                }
                // 形如 x.y.z
                if num.matches('.').count() == 2 && num.len() >= 5 {
                    version = num;
                    break;
                }
            }
        }

        if version.is_empty() {
            return Err("无法从二进制骨架中检测 Spine 版本".into());
        }
        let major = version
            .split('.')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(3);
        Ok(SpineVersion {
            major,
            version,
            detected_from: "skel:header".into(),
        })
    }
}

/// 从 JSON 骨架读取动画名列表
pub fn read_spine_animations(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    v.get("animations")
        .and_then(|a| a.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default()
}

/// 读 Live2D 的 `.model3.json`，取出动作组名与表情名
///
/// 只做只读解析，不加载 moc3 —— 判定「能不能用」是渲染器的事，
/// 这里只需要足够的信息让导入预览说得清楚。
///
/// 注意动作是**分组**的：`Motions: { Idle: [...], Hammer: [...] }`，
/// 组内可以有多个 action。前端按组名调度，组内第几个由库随机挑。
fn read_live2d_actions(path: &Path) -> (Vec<String>, Vec<String>) {
    let Ok(text) = fs::read_to_string(path) else {
        return (Vec::new(), Vec::new());
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (Vec::new(), Vec::new());
    };
    let files = v.get("FileReferences");

    let motions = files
        .and_then(|f| f.get("Motions"))
        .and_then(|m| m.as_object())
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    let expressions = files
        .and_then(|f| f.get("Expressions"))
        .and_then(|e| e.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|item| item.get("Name").and_then(|n| n.as_str()))
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();

    (motions, expressions)
}

/// 读 glTF / GLB 里的动画名
///
/// 只解析文件头 + JSON 块，不做完整 glTF 校验 —— 加载成败由 three.js 决定，
/// 这里只需要「有几个动作、叫什么」让导入预览说得清楚。
///
/// GLB 布局：12 字节头（magic `glTF` / version / totalLength），随后是块序列，
/// 每块 8 字节头（chunkLength / chunkType），第一块必是 JSON（`0x4E4F534A`）。
fn read_gltf_animations(path: &Path) -> Vec<String> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };

    let json_bytes: &[u8] = if bytes.starts_with(b"glTF") {
        // 小于 20 字节连头都不完整，直接放弃
        if bytes.len() < 20 {
            return Vec::new();
        }
        let chunk_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        let chunk_type = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        // JSON 块才认，BIN 块（0x004E4942）不是我们要的
        if chunk_type != 0x4E4F_534A {
            return Vec::new();
        }
        let end = (20 + chunk_len).min(bytes.len());
        &bytes[20..end]
    } else {
        // .gltf：本身就是文本
        &bytes[..]
    };

    let Ok(v) = serde_json::from_slice::<serde_json::Value>(json_bytes) else {
        return Vec::new();
    };

    v.get("animations")
        .and_then(|a| a.as_array())
        .map(|list| {
            list.iter()
                .enumerate()
                .map(|(i, item)| {
                    item.get("name")
                        .and_then(|n| n.as_str())
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                        // 没名字的动作在预览里也得有个称呼，否则「3 个动作」说不出是哪三个
                        .unwrap_or_else(|| format!("动画 {}", i + 1))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 递归收集目录下的文件
fn collect_files(dir: &Path, f: &mut impl FnMut(&Path)) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录失败: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, f)?;
        } else {
            f(&path);
        }
    }
    Ok(())
}

/// 计算相对路径（统一用 `/`）
fn relative(path: &Path, base: &Path) -> Result<String, String> {
    let rel = path
        .strip_prefix(base)
        .map_err(|_| "路径不在基准目录内".to_string())?;
    Ok(rel.to_string_lossy().replace('\\', "/"))
}

/// 按「自然序」排序文件名
///
/// 普通字典序会把 `frame_10.png` 排在 `frame_2.png` 前面，导出的序列帧一播就乱跳。
/// 这里把连续数字当成整数比较。非 ASCII 部分按字节序，够用且结果稳定。
fn natural_sort(mut items: Vec<String>) -> Vec<String> {
    items.sort_by(|a, b| natural_cmp(a, b));
    items
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let (ab, bb) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);

    while i < ab.len() && j < bb.len() {
        if ab[i].is_ascii_digit() && bb[j].is_ascii_digit() {
            let (na, ni) = take_number(ab, i);
            let (nb, nj) = take_number(bb, j);
            match na.cmp(&nb) {
                Ordering::Equal => {
                    i = ni;
                    j = nj;
                }
                other => return other,
            }
        } else {
            let (ca, cb) = (ab[i].to_ascii_lowercase(), bb[j].to_ascii_lowercase());
            if ca != cb {
                return ca.cmp(&cb);
            }
            i += 1;
            j += 1;
        }
    }

    (ab.len() - i).cmp(&(bb.len() - j))
}

/// 从 `start` 开始取一整段数字，返回数值与结束位置
fn take_number(bytes: &[u8], start: usize) -> (u128, usize) {
    let mut end = start;
    let mut value: u128 = 0;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        // 超长数字串（理论上不会有）饱和处理，别 panic
        value = value
            .saturating_mul(10)
            .saturating_add((bytes[end] - b'0') as u128);
        end += 1;
    }
    (value, end)
}

/// frames.json 的原始结构（字段全可选，缺省按下文默认值补）
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FramesSidecar {
    mode: Option<String>,
    sheet: Option<String>,
    cols: Option<u32>,
    rows: Option<u32>,
    fps: Option<f32>,
    major: Option<GridMajor>,
    files: Option<Vec<String>>,
    /// 多组动作声明。有它时 `mode` / `cols` 这些单组字段不再参与默认组推断。
    groups: Option<Vec<FramesGroup>>,
}

/// sidecar 里的一组动作（多组形态）
///
/// 两种写法：
/// - 目录序列：`{ "name": "待机", "dir": "idle" }`
/// - 网格图：`{ "name": "挥手", "sheet": "wave.png", "cols": 4, "rows": 3 }`
///
/// 显式给 `files` 也可（顺序即播放顺序），用于文件名不规则、无法自然排序的素材。
#[derive(Debug, Deserialize)]
struct FramesGroup {
    name: Option<String>,
    dir: Option<String>,
    sheet: Option<String>,
    cols: Option<u32>,
    rows: Option<u32>,
    fps: Option<f32>,
    major: Option<GridMajor>,
    files: Option<Vec<String>>,
}

/// 读素材目录里的 `frames.json`，解析成帧来源
///
/// 读不到 / 解析失败 / 字段自相矛盾时一律返回 `None`，由调用方退回「多张图 = 序列帧」
/// 的默认推断 —— sidecar 是可选增强，不该让一份写坏的配置把整个目录变成不可导入。
fn read_frames_sidecar(dir: &Path, sorted: &[String]) -> Option<FrameSpec> {
    let path = dir.join(FRAMES_SIDECAR);
    let text = fs::read_to_string(&path).ok()?;

    let raw: FramesSidecar = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(err) => {
            log::warn!("{} 解析失败，按默认规则推断: {err}", path.display());
            return None;
        }
    };

    let fps = raw.fps.map(|v| v.clamp(0.5, 60.0)).unwrap_or(DEFAULT_FPS);

    // 多组声明不猜默认组：默认组应当取 groups 的第一组，由 build_frames_actions 决定，
    // 这里若按「目录里所有图片」拼一个序列，会把各组混在一起播。
    if raw.groups.as_ref().is_some_and(|g| !g.is_empty()) {
        return None;
    }

    // 判定「这张配置说的是网格」：显式写了 mode，或给了 sheet，或给了列/行数。
    // 只给 cols/rows 是最省事的写法（单张网格图目录里不用重复写文件名）。
    let wants_grid = match raw.mode.as_deref() {
        Some("grid") => true,
        Some("sequence") => false,
        Some(other) => {
            log::warn!("{} 的 mode 不认识: {other}", path.display());
            return None;
        }
        None => raw.sheet.is_some() || (raw.cols.is_some() && raw.rows.is_some()),
    };

    if wants_grid {
        let sheet = raw
            .sheet
            .or_else(|| sorted.first().cloned())
            .unwrap_or_default();
        let (cols, rows) = (raw.cols.unwrap_or(0), raw.rows.unwrap_or(0));
        if sheet.is_empty() || cols == 0 || rows == 0 || cols * rows < 2 {
            log::warn!(
                "{} 的网格参数无效（sheet={sheet:?} {cols}×{rows}），按默认规则推断",
                path.display()
            );
            return None;
        }
        return Some(FrameSpec::Grid {
            sheet,
            cols,
            rows,
            fps,
            major: raw.major.unwrap_or(GridMajor::Row),
        });
    }

    // 序列帧：显式列了文件就用它（顺序即播放顺序），否则用目录里排好序的图片
    let files = match raw.files {
        Some(list) if !list.is_empty() => list,
        _ => sorted.to_vec(),
    };
    if files.is_empty() {
        return None;
    }
    Some(FrameSpec::Sequence { files, fps })
}

/// 把组名变成能进 id 的短标识（空白与冒号会破坏菜单 id，中文可以留着）
fn action_slug(name: &str) -> String {
    let raw: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = raw.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "action".to_string()
    } else {
        trimmed
    }
}

/// 找出素材里的「多组帧动作」
///
/// 两种来源，优先级从高到低：
/// 1. `frames.json` 的 `groups`（作者显式声明，最可靠）
/// 2. 子目录分组 —— 一个目录里的图就是一组动作（`idle/`、`wave/`）
///
/// 返回空表示「没有可分的组」，调用方沿用原单组逻辑。返回 1 组表示图片全在某个
/// 子目录里：此时这一组就是默认组（比把所有目录的图混成一条序列正确）。
fn read_frame_groups(dir: &Path, sorted: &[String]) -> Vec<(String, FrameSpec)> {
    if let Some(groups) = read_sidecar_groups(dir) {
        return groups;
    }

    let mut by_dir: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for rel in sorted {
        let parent = Path::new(rel)
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        by_dir.entry(parent).or_default().push(rel.clone());
    }

    let mut out = Vec::new();
    for (sub, files) in by_dir {
        // 单张图不构成一组动画（单文件网格图走 sidecar 分支）
        if files.len() < 2 {
            continue;
        }
        let label = if sub.is_empty() {
            "默认序列".to_string()
        } else {
            sub.rsplit('/').next().unwrap_or(&sub).to_string()
        };
        out.push((
            label,
            FrameSpec::Sequence {
                files,
                fps: DEFAULT_FPS,
            },
        ));
    }
    out
}

/// 读 sidecar 的 `groups` 声明
fn read_sidecar_groups(dir: &Path) -> Option<Vec<(String, FrameSpec)>> {
    let path = dir.join(FRAMES_SIDECAR);
    let text = fs::read_to_string(&path).ok()?;
    let raw: FramesSidecar = serde_json::from_str(&text).ok()?;
    let groups = raw.groups?;
    if groups.is_empty() {
        return None;
    }

    let mut out = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        let label = group
            .name
            .clone()
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| format!("动作 {}", index + 1));
        let fps = group.fps.map(|v| v.clamp(0.5, 60.0)).unwrap_or(DEFAULT_FPS);

        // 网格图组：sheet + cols + rows
        if let (Some(sheet), Some(cols), Some(rows)) = (group.sheet.clone(), group.cols, group.rows)
        {
            if cols > 0 && rows > 0 && cols * rows >= 2 {
                out.push((
                    label,
                    FrameSpec::Grid {
                        sheet,
                        cols,
                        rows,
                        fps,
                        major: group.major.unwrap_or(GridMajor::Row),
                    },
                ));
            } else {
                log::warn!(
                    "{} 的组「{}」网格参数无效（{cols}×{rows}），已跳过",
                    path.display(),
                    group.name.as_deref().unwrap_or("?")
                );
            }
            continue;
        }

        // 显式文件清单：顺序即播放顺序，不再排序
        if let Some(files) = group.files.clone() {
            if files.len() >= 2 {
                out.push((label, FrameSpec::Sequence { files, fps }));
                continue;
            }
        }

        // 目录组
        if let Some(files) = group
            .dir
            .as_deref()
            .map(|sub| images_in(dir, sub))
            .filter(|files| files.len() >= 2)
        {
            out.push((label, FrameSpec::Sequence { files, fps }));
            continue;
        }

        log::warn!(
            "{} 的组「{}」没找到可播放的帧，已跳过",
            path.display(),
            group.name.as_deref().unwrap_or("?")
        );
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// 取某个子目录（相对素材根）里的图片，按自然序排好
///
/// 只认目录本身，不递归它的子目录：一组动作就是一个目录，递归会把嵌套目录混进来。
fn images_in(dir: &Path, sub: &str) -> Vec<String> {
    let want = sub.trim_matches('/').replace('\\', "/");
    let mut out = Vec::new();
    let _ = collect_files(dir, &mut |path| {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !(name.ends_with(".png") || name.ends_with(".jpg") || name.ends_with(".jpeg")) {
            return;
        }
        let Ok(rel) = relative(path, dir) else {
            return;
        };
        let parent = Path::new(&rel)
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if parent != want {
            return;
        }
        out.push(rel);
    });
    natural_sort(out)
}

#[cfg(test)]
mod tests {
    use super::{
        is_looping_name, read_live2d_actions, scan_skin, ActionKind, ActionSpec, FrameSpec,
        GridMajor, SkinType, FRAMES_SIDECAR,
    };
    use std::fs;
    use std::path::{Path, PathBuf};

    /// 造一个临时目录，跑完自动删
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("desktoppet-scan-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("建临时目录");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// 按 glTF 规范拼一个只含 JSON 块的最小 GLB（测试用）
    ///
    /// 真实 GLB 还有 BIN 块，但对「读动画名」来说不需要 —— 解析器只认第一块，
    /// 第二块缺席不该影响结果。
    fn make_glb(json: &str) -> Vec<u8> {
        let mut json_bytes = json.as_bytes().to_vec();
        // 规范要求每个块按 4 字节对齐，JSON 块用空格补齐
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }

        let mut out = Vec::new();
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        let total = 12 + 8 + json_bytes.len();
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes()); // "JSON"
        out.extend_from_slice(&json_bytes);
        out
    }

    const MODEL3: &str = r#"{
      "Version": 3,
      "FileReferences": {
        "Moc": "model/a.moc3",
        "Textures": ["textures/t0.png"],
        "Motions": {
          "Idle": [{ "File": "motions/idle.motion3.json" }],
          "Selfie": [{ "File": "motions/selfie.motion3.json" }]
        },
        "Expressions": [
          { "Name": "angry", "File": "expressions/angry.exp3.json" },
          { "Name": "heart-pop", "File": "expressions/heart-pop.exp3.json" }
        ]
      }
    }"#;

    /// Live2D 目录要被判成 live2d，且动作组与表情名单能读出来 ——
    /// 导入预览里「几个动作 / 几个表情」全靠它。
    #[test]
    fn live2d_dir_reports_groups_and_expressions() {
        let tmp = TempDir::new("l2d");
        fs::write(tmp.path().join("a.model3.json"), MODEL3).unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Live2d);
        assert_eq!(scan.entry, "a.model3.json");

        let mut groups = scan.animations.clone();
        groups.sort();
        assert_eq!(groups, vec!["Idle".to_string(), "Selfie".to_string()]);

        let mut expressions = scan.expressions.clone();
        expressions.sort();
        assert_eq!(
            expressions,
            vec!["angry".to_string(), "heart-pop".to_string()]
        );
    }

    /// 模型配置坏了不能让整次扫描失败：拿不到动作就当没有，仍允许导入，
    /// 真正的报错留给渲染器（它能看到具体缺哪个文件）。
    #[test]
    fn broken_model3_json_degrades_to_empty_lists() {
        let tmp = TempDir::new("l2d-broken");
        fs::write(tmp.path().join("a.model3.json"), "{ not json").unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Live2d);
        assert!(scan.animations.is_empty());
        assert!(scan.expressions.is_empty());
    }

    /// 只解析不抛：文件不存在时返回空
    #[test]
    fn missing_model3_returns_empty() {
        let tmp = TempDir::new("l2d-missing");
        let (motions, expressions) = read_live2d_actions(&tmp.path().join("nope.model3.json"));
        assert!(motions.is_empty());
        assert!(expressions.is_empty());
    }

    /// 多张图按自然序排：`f_10` 必须排在 `f_2` 后面，否则播起来乱跳
    #[test]
    fn image_sequence_uses_natural_order() {
        let tmp = TempDir::new("frames-seq");
        for name in ["f_10.png", "f_2.png", "f_1.png"] {
            fs::write(tmp.path().join(name), b"x").unwrap();
        }

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Frames);
        assert_eq!(scan.entry, "f_1.png");

        match scan.frames.expect("应有帧配置") {
            FrameSpec::Sequence { files, fps } => {
                assert_eq!(files, vec!["f_1.png", "f_2.png", "f_10.png"]);
                assert!((fps - 12.0).abs() < f32::EPSILON);
            }
            other => panic!("应为序列帧，实际 {other:?}"),
        }
    }

    /// 单张图 + 无 sidecar = 静态图，不能硬判成 1 帧动画
    #[test]
    fn single_image_stays_static() {
        let tmp = TempDir::new("frames-single");
        fs::write(tmp.path().join("only.png"), b"x").unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Static);
        assert!(scan.frames.is_none());
    }

    /// 单张图 + frames.json 网格参数 = 序列帧
    #[test]
    fn grid_sidecar_makes_single_sheet_animated() {
        let tmp = TempDir::new("frames-grid");
        fs::write(tmp.path().join("sheet.png"), b"x").unwrap();
        fs::write(
            tmp.path().join(FRAMES_SIDECAR),
            r#"{ "cols": 4, "rows": 3, "fps": 8, "major": "col" }"#,
        )
        .unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Frames);
        assert_eq!(scan.entry, "sheet.png");

        match scan.frames.expect("应有帧配置") {
            FrameSpec::Grid {
                cols,
                rows,
                fps,
                major,
                ..
            } => {
                assert_eq!((cols, rows), (4, 3));
                assert!((fps - 8.0).abs() < f32::EPSILON);
                assert_eq!(major, GridMajor::Col);
            }
            other => panic!("应为网格，实际 {other:?}"),
        }
    }

    /// 写坏的 sidecar 不能让目录不可导入：退回默认推断（多图 = 序列）
    #[test]
    fn broken_sidecar_falls_back_to_plain_sequence() {
        let tmp = TempDir::new("frames-broken");
        fs::write(tmp.path().join("a.png"), b"x").unwrap();
        fs::write(tmp.path().join("b.png"), b"x").unwrap();
        fs::write(tmp.path().join(FRAMES_SIDECAR), "{ nope").unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Frames);
        match scan.frames.expect("应有帧配置") {
            FrameSpec::Sequence { files, .. } => assert_eq!(files.len(), 2),
            other => panic!("应回退为序列帧，实际 {other:?}"),
        }
    }

    /// 网格参数为 0 也要降级，而不是产生一个 0 帧的皮肤
    #[test]
    fn zero_grid_degrades_to_plain_sequence() {
        let tmp = TempDir::new("frames-zero");
        fs::write(tmp.path().join("a.png"), b"x").unwrap();
        fs::write(tmp.path().join("b.png"), b"x").unwrap();
        fs::write(
            tmp.path().join(FRAMES_SIDECAR),
            r#"{ "cols": 0, "rows": 3 }"#,
        )
        .unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        match scan.frames.expect("应有帧配置") {
            FrameSpec::Sequence { files, .. } => assert_eq!(files.len(), 2),
            other => panic!("应回退为序列帧，实际 {other:?}"),
        }
    }

    /// GLB 的动画名要能读出来 —— 导入预览靠它告诉用户「模型自带几个动作」
    #[test]
    fn glb_animations_are_listed() {
        let tmp = TempDir::new("glb");
        let json =
            r#"{"asset":{"version":"2.0"},"animations":[{"name":"Survey"},{"name":"Walk"}]}"#;
        fs::write(tmp.path().join("fox.glb"), make_glb(json)).unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Model3d);
        assert_eq!(scan.entry, "fox.glb");
        assert_eq!(
            scan.animations,
            vec!["Survey".to_string(), "Walk".to_string()]
        );
    }

    /// 没名字的动作也得有个称呼，否则「3 个动作」说不清是哪三个
    #[test]
    fn unnamed_glb_animations_get_placeholders() {
        let tmp = TempDir::new("glb-noname");
        fs::write(
            tmp.path().join("a.glb"),
            make_glb(r#"{"animations":[{},{"name":""}]}"#),
        )
        .unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(
            scan.animations,
            vec!["动画 1".to_string(), "动画 2".to_string()]
        );
    }

    /// `.gltf` 是纯文本，走另一条分支，别被 GLB 头判定漏掉
    #[test]
    fn plain_gltf_text_is_parsed() {
        let tmp = TempDir::new("gltf");
        fs::write(
            tmp.path().join("m.gltf"),
            r#"{"asset":{"version":"2.0"},"animations":[{"name":"Idle"}]}"#,
        )
        .unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Model3d);
        assert_eq!(scan.animations, vec!["Idle".to_string()]);
    }

    /// 坏文件只影响动画列表，不该让目录不可导入（真正报错留给渲染器）
    #[test]
    fn corrupt_glb_yields_no_animations() {
        let tmp = TempDir::new("glb-bad");
        fs::write(tmp.path().join("bad.glb"), b"not a gltf at all").unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Model3d);
        assert!(scan.animations.is_empty());
    }

    /* ------------------------- 预设动作（ActionSpec） ------------------------- */

    /// Spine：每个动画一条动作，id 带类型前缀，待机类自动标循环
    #[test]
    fn spine_animations_become_actions() {
        let tmp = TempDir::new("act-spine");
        fs::write(
            tmp.path().join("skeleton.json"),
            r#"{"skeleton":{"spine":"3.8.99"},"animations":{"idle":{},"attack":{}}}"#,
        )
        .unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Spine);

        let ids: Vec<&str> = scan.actions.iter().map(|a| a.id.as_str()).collect();
        assert!(
            ids.contains(&"spine:idle"),
            "动作 id 应带 spine: 前缀：{ids:?}"
        );
        assert!(ids.contains(&"spine:attack"));

        let idle = scan.actions.iter().find(|a| a.id == "spine:idle").unwrap();
        let attack = scan
            .actions
            .iter()
            .find(|a| a.id == "spine:attack")
            .unwrap();
        assert!(idle.looping, "idle 这类名字应默认循环");
        assert!(!attack.looping, "attack 应播一次后回待机");
        assert_eq!(idle.kind, ActionKind::Spine);
    }

    /// Live2D：动作组与表情都进动作列表，但类型不同（表情是叠加，不动待机动作）
    #[test]
    fn live2d_motions_and_expressions_become_actions() {
        let tmp = TempDir::new("act-l2d");
        fs::write(tmp.path().join("a.model3.json"), MODEL3).unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        let motion = scan
            .actions
            .iter()
            .find(|a| a.id == "live2d:motion:Idle")
            .expect("应有 Idle 动作组");
        assert_eq!(motion.kind, ActionKind::Motion);
        assert!(motion.looping);

        let expr = scan
            .actions
            .iter()
            .find(|a| a.id == "live2d:expr:angry")
            .expect("应有 angry 表情");
        assert_eq!(expr.kind, ActionKind::Expression);
        assert!(!expr.looping, "表情不该被当成循环动作");
    }

    /// 帧序列：一个子目录 = 一组动作（`idle/`、`wave/`），默认组取第一组
    #[test]
    fn frames_subdirectories_become_actions() {
        let tmp = TempDir::new("act-frames-sub");
        for sub in ["idle", "wave"] {
            let dir = tmp.path().join(sub);
            fs::create_dir_all(&dir).unwrap();
            for i in 1..=3 {
                fs::write(dir.join(format!("f_{i}.png")), b"x").unwrap();
            }
        }

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Frames);
        assert_eq!(scan.actions.len(), 2, "两个子目录应得到两条动作");

        let labels: Vec<&str> = scan.actions.iter().map(|a| a.label.as_str()).collect();
        assert!(labels.contains(&"idle"));
        assert!(labels.contains(&"wave"));

        // 默认帧组必须是第一组，而不是把两个目录的图混成一条序列
        match scan.frames.expect("应有默认帧组") {
            FrameSpec::Sequence { files, .. } => {
                assert_eq!(files.len(), 3, "默认组只应含一个目录里的 3 张图：{files:?}")
            }
            other => panic!("应为序列帧，实际 {other:?}"),
        }
    }

    /// sidecar 显式声明的组优先于目录推断，名字直接用作者写的中文
    #[test]
    fn sidecar_groups_declare_actions() {
        let tmp = TempDir::new("act-groups");
        for sub in ["a", "b"] {
            let dir = tmp.path().join(sub);
            fs::create_dir_all(&dir).unwrap();
            for i in 1..=2 {
                fs::write(dir.join(format!("{i}.png")), b"x").unwrap();
            }
        }
        fs::write(
            tmp.path().join(FRAMES_SIDECAR),
            r#"{"groups":[{"name":"待机","dir":"a"},{"name":"挥手","dir":"b"}]}"#,
        )
        .unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        let labels: Vec<&str> = scan.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(labels, vec!["待机", "挥手"]);
        assert!(scan.actions[0].id.starts_with("frames:"));
    }

    /// 视频：每个文件一条动作（切动作 = 换播放源）
    #[test]
    fn each_video_file_is_an_action() {
        let tmp = TempDir::new("act-video");
        fs::write(tmp.path().join("idle.webm"), b"x").unwrap();
        fs::write(tmp.path().join("wave.webm"), b"x").unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Video);
        assert_eq!(scan.actions.len(), 2);
        assert!(scan.actions.iter().all(|a| a.kind == ActionKind::Video));
        assert!(scan.actions.iter().all(|a| a.src.is_some()));
    }

    /// 静态图没有动作：右键菜单该显示「没有可切换的动作」而不是空列表
    #[test]
    fn static_image_has_no_actions() {
        let tmp = TempDir::new("act-static");
        fs::write(tmp.path().join("only.png"), b"x").unwrap();

        let scan = scan_skin(tmp.path()).expect("扫描应成功");
        assert_eq!(scan.skin_type, SkinType::Static);
        assert!(scan.actions.is_empty());
    }

    /// 循环判定只收「待机类」命名：Survey 这类一次性表演不能被当成待机
    /// （否则 3D 狐狸会一直左右张望，看不出动作已经播完）
    #[test]
    fn looping_names_exclude_one_shot_performances() {
        assert!(is_looping_name("Idle"));
        assert!(is_looping_name("idle_01"));
        assert!(is_looping_name("Stand"));
        assert!(!is_looping_name("Survey"));
        assert!(!is_looping_name("attack"));
        assert!(!is_looping_name("TapBody"));
    }

    /// 回归：视频动作 id 必须唯一。
    ///
    /// 早先 id 由文件名 slug 生成，slug 把非 ASCII 整段抹成 `-`，于是 118 段中文名素材里
    /// 113 段都拿到同一个 `video:clip` —— 右键菜单 id 撞车，点哪一段都只播第一段。
    #[test]
    fn video_action_ids_stay_unique_for_cjk_names() {
        let a = ActionSpec::video("三球抛接.webm");
        let b = ActionSpec::video("下五子棋.webm");
        assert_ne!(a.id, b.id, "不同视频必须拿到不同 id");
        assert_eq!(a.label, "三球抛接", "显示名仍用文件名");
        assert!(
            a.id.contains("三球抛接"),
            "id 里应保留可辨识的文件名，实际是 {}",
            a.id
        );
    }

    /// 同一目录下的整批动作不能有重复 id（这才是菜单真正依赖的性质）
    #[test]
    fn video_action_list_has_no_duplicate_ids() {
        let files = [
            "三球抛接.webm",
            "下五子棋.webm",
            "东张西望.webm",
            "侧边栏-后拉接疲态结束-dshwe.webm",
        ];
        let actions: Vec<ActionSpec> = files.iter().map(|f| ActionSpec::video(f)).collect();
        let unique: std::collections::HashSet<&str> =
            actions.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(unique.len(), actions.len(), "动作 id 必须两两不同");
    }

    /// 反斜杠与斜杠要归一，否则同一文件在两种写法下会得到两个 id
    #[test]
    fn video_action_ids_normalize_separators() {
        assert_eq!(
            ActionSpec::video("sub\\clip.webm").id,
            ActionSpec::video("sub/clip.webm").id
        );
    }

    /// 视频动作的循环标志：待机 / 氛围片段循环，点击回应 / 彩蛋 / 表演只播一遍
    #[test]
    fn video_actions_loop_only_when_ambient() {
        assert!(ActionSpec::video("待机-摇晃.webm").looping);
        assert!(ActionSpec::video("东张西望.webm").looping);
        assert!(ActionSpec::video("idle_breathe.webm").looping);
        assert!(!ActionSpec::video("点击回应-傲娇生气.webm").looping);
        assert!(
            !ActionSpec::video("彩蛋-摇摆.webm").looping,
            "彩蛋即使含氛围词也只播一遍"
        );
        assert!(!ActionSpec::video("睡觉开始.webm").looping);
        assert!(!ActionSpec::video("三球抛接.webm").looping);
    }
}
