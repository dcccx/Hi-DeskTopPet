#!/usr/bin/env python3
"""pet_common.py — pet-maker 技能共享常量与工具函数（纯标准库 + 可选 Pillow）。

只放所有脚本都要用的东西：路径、自然排序、人格校验/归一化/YAML 生成、
皮肤目录名清洗、粗粒度错误类型。
"""

from __future__ import annotations

import json
import os
import re
import sys
import unicodedata
from pathlib import Path

try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

SKILL_DIR = Path(__file__).resolve().parent.parent
TEMPLATE_DIR = SKILL_DIR / "assets" / "pet-template"
CONFIG_FILE_NAME = "config.json"

# 默认配置：与现有脚本行为完全一致；用户可在 <skill>/config.json 或
# 环境变量 PETMAKER_CONFIG 指向的文件里覆盖。
DEFAULT_CONFIG = {
    "host": {
        "portableRoots": [],  # 额外便携版安装目录（绝对路径或含 ~ 的路径）
        "appdataDirName": "com.desktoppet.app",
    },
    "defaults": {
        "canvas": "640x360",
        "fps": 8,
        "license": "CC-BY-NC-SA-4.0",
        "backgroundKey": "#00FF00",
    },
}

RENDERERS = ("frames", "video", "static")
FRAME_EXTS = {".png", ".jpg", ".jpeg"}
VIDEO_EXTS = {".webm", ".mp4", ".mov"}
IMG_EXTS = FRAME_EXTS

ID_RE = re.compile(r"^[a-z0-9][a-z0-9._-]*\.[a-z0-9._-]+$")
SEMVER_RE = re.compile(r"^\d+\.\d+\.\d+(-[0-9A-Za-z.+-]+)?(\+[0-9A-Za-z.+-]+)?$")

# 与 src-tauri/src/persona.rs 的归一化上限保持一致（字符数）
PERSONA_LIMITS = {
    "name": 40,
    "description": 200,
    "traits": (8, 16),
    "speech.style": 120,
    "speech.formality": 40,
    "speech.catchphrases": (8, 24),
    "behavior.morningGreeting": 120,
    "behavior.idleChatter": (12, 60),
    "behavior.tiredResponse": 120,
    "behavior.praiseStyle": 120,
    "behavior.refuseStyle": 120,
    "lines.click": (12, 60),
    "lines.doubleClick": (12, 60),
    "lines.idle": (12, 60),
    "lines.dragEnd": (12, 60),
    "lines.greet": (12, 60),
    "cues.think": 24,
    "cues.drop": 24,
    "cues.success": 24,
    "cues.error": 24,
    "cues.click": 24,
    "cues.doubleClick": 24,
}

LINE_KEYS = ("click", "doubleClick", "idle", "dragEnd", "greet")
CUE_KEYS = ("think", "drop", "success", "error", "click", "doubleClick")

_RESERVED_WIN = {"con", "prn", "aux", "nul"} | {f"com{i}" for i in range(1, 10)} | {
    f"lpt{i}" for i in range(1, 10)
}


class PetError(Exception):
    """用户可读的错误。"""


def natural_key(text: str):
    """自然排序 key：frame_2 排在 frame_10 前面。"""
    return [int(part) if part.isdigit() else part.lower() for part in re.split(r"(\d+)", text)]


def list_images(directory: Path) -> list[Path]:
    if not directory.is_dir():
        return []
    files = [p for p in directory.iterdir() if p.is_file() and p.suffix.lower() in IMG_EXTS]
    return sorted(files, key=lambda p: natural_key(p.name))


def list_videos(directory: Path) -> list[Path]:
    if not directory.is_dir():
        return []
    files = [p for p in directory.iterdir() if p.is_file() and p.suffix.lower() in VIDEO_EXTS]
    return sorted(files, key=lambda p: natural_key(p.name))


def load_json(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        raise PetError(f"文件不存在：{path}")
    except json.JSONDecodeError as err:
        raise PetError(f"JSON 解析失败（{path}）：{err}")


def write_json(path: Path, data) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def load_mod(mod_dir: Path) -> dict:
    mod_dir = Path(mod_dir)
    path = mod_dir / "pet-mod.json"
    mod = load_json(path)
    if not isinstance(mod, dict):
        raise PetError(f"{path} 顶层必须是 JSON 对象")
    return mod


def clean_text(value, max_chars: int) -> str:
    """合并空白并截断（模拟 Rust persona.rs 的 clean）。"""
    if value is None:
        return ""
    text = " ".join(str(value).split())
    return text[:max_chars]


def clean_list(value, max_items: int, max_chars: int) -> list[str]:
    if value is None:
        return []
    if isinstance(value, str):
        value = [value]
    out: list[str] = []
    for item in value:
        cleaned = clean_text(item, max_chars)
        if cleaned:
            out.append(cleaned)
        if len(out) >= max_items:
            break
    return out


def is_valid_persona_id(pid: str) -> bool:
    """与 Rust persona::is_valid_id 同口径：Unicode 字母数字 + - _，1–32 字符，
    不允许 ASCII 大写、空格、点、路径分隔符与 Windows 保留名。"""
    if not isinstance(pid, str):
        return False
    if len(pid) == 0 or len(pid) > 32:
        return False
    for ch in pid:
        if ch in "-_":
            continue
        if "a" <= ch <= "z" or "0" <= ch <= "9":
            continue
        if ord(ch) < 128:
            return False
        if not (ch.isalnum() or unicodedata.category(ch).startswith("L")):
            # 兼容中文等 Unicode 字母；非 ASCII 数字也可
            if not ch.isdigit():
                return False
    return pid.lower() not in _RESERVED_WIN


def sanitize_filename(raw: str, fallback: str = "pet") -> str:
    """Windows 安全的文件/目录名（尽量贴近 Rust skin_import::sanitize_dir_name）。"""
    text = str(raw or "").strip()
    cleaned = "".join("_" if (ord(c) < 32 or c in '<>:"/\\|?*') else c for c in text)
    cleaned = cleaned.strip().rstrip(". ")
    # 开头的点会被 pet_skin 自动登记跳过（隐藏目录），换成下划线
    while cleaned.startswith("."):
        cleaned = "_" + cleaned[1:]
    if not cleaned or cleaned in (".", ".."):
        cleaned = fallback
    if len(cleaned) > 80:
        cleaned = cleaned[:80]
    if cleaned.lower() in _RESERVED_WIN:
        cleaned = f"skin-{cleaned}"
    return cleaned


def slugify(raw: str, fallback: str = "pet") -> str:
    """ASCII 友好的短标识（用于默认目录名/id）。"""
    text = unicodedata.normalize("NFKD", str(raw or "")).encode("ascii", "ignore").decode("ascii")
    text = re.sub(r"[^a-zA-Z0-9]+", "-", text).strip("-").lower()
    return text or fallback


def action_cue_list(action: dict) -> list[str]:
    cues: list[str] = []
    single = action.get("cue")
    if isinstance(single, str) and single:
        cues.append(single)
    many = action.get("cues")
    if isinstance(many, list):
        cues.extend(str(c) for c in many if c)
    return cues


def persona_doc_from_mod(mod: dict) -> dict:
    """由 pet-mod.json 的 personality + actions 生成规范化 PersonaDoc（camelCase，
    字段顺序与 Rust 结构一致）。缺失的 cues 会用动作的 cue 字段自动补全。"""
    personality = mod.get("personality") or {}
    speech = personality.get("speech") or {}
    behavior = personality.get("behavior") or {}
    lines = personality.get("lines") or {}
    cues_in = dict(personality.get("cues") or {})

    # 动作 cue → 人格 cue 关键词自动补全（label 能被 PetDirector 的 hint 匹配到）
    for action in mod.get("actions") or []:
        label = str(action.get("label") or "").strip()
        if not label:
            continue
        for cue_name in action_cue_list(action):
            if cue_name in CUE_KEYS and not str(cues_in.get(cue_name) or "").strip():
                cues_in[cue_name] = label

    doc = {
        "name": clean_text(personality.get("name") or mod.get("name"), 40),
        "description": clean_text(personality.get("description"), 200),
        "traits": clean_list(personality.get("traits"), 8, 16),
        "speech": {
            "style": clean_text(speech.get("style"), 120),
            "emoji": bool(speech.get("emoji", False)),
            "formality": clean_text(speech.get("formality"), 40),
            "catchphrases": clean_list(speech.get("catchphrases"), 8, 24),
        },
        "behavior": {
            "morningGreeting": clean_text(behavior.get("morningGreeting"), 120),
            "idleChatter": clean_list(behavior.get("idleChatter"), 12, 60),
            "tiredResponse": clean_text(behavior.get("tiredResponse"), 120),
            "praiseStyle": clean_text(behavior.get("praiseStyle"), 120),
            "refuseStyle": clean_text(behavior.get("refuseStyle"), 120),
        },
        "lines": {key: clean_list(lines.get(key), 12, 60) for key in LINE_KEYS},
        "cues": {key: clean_text(cues_in.get(key), 24) for key in CUE_KEYS},
    }
    return doc


def _yq(value: str) -> str:
    """双引号 YAML 标量（JSON 转义是合法 YAML）。"""
    return json.dumps(str(value), ensure_ascii=False)


def _emit_list(lines: list[str], key: str, items: list[str], indent: int) -> None:
    pad = " " * indent
    if not items:
        lines.append(f"{pad}{key}: []")
        return
    lines.append(f"{pad}{key}:")
    for item in items:
        lines.append(f"{pad}  - {_yq(item)}")


def persona_to_yaml(doc: dict) -> str:
    """把 PersonaDoc 写成规范 YAML（字段为 camelCase，与 Rust serde 对应）。"""
    out: list[str] = []
    out.append(f"name: {_yq(doc.get('name', ''))}")
    out.append(f"description: {_yq(doc.get('description', ''))}")
    _emit_list(out, "traits", doc.get("traits") or [], 0)

    speech = doc.get("speech") or {}
    out.append("speech:")
    out.append(f"  style: {_yq(speech.get('style', ''))}")
    out.append(f"  emoji: {'true' if speech.get('emoji') else 'false'}")
    out.append(f"  formality: {_yq(speech.get('formality', ''))}")
    _emit_list(out, "catchphrases", speech.get("catchphrases") or [], 2)

    behavior = doc.get("behavior") or {}
    out.append("behavior:")
    for key in ("morningGreeting", "tiredResponse", "praiseStyle", "refuseStyle"):
        out.append(f"  {key}: {_yq(behavior.get(key, ''))}")
    out.append("  idleChatter:")
    chatter = behavior.get("idleChatter") or []
    if not chatter:
        out[-1] = "  idleChatter: []"
    else:
        for item in chatter:
            out.append(f"    - {_yq(item)}")

    out.append("lines:")
    for key in LINE_KEYS:
        _emit_list(out, key, (doc.get("lines") or {}).get(key) or [], 2)

    out.append("cues:")
    for key in CUE_KEYS:
        out.append(f"  {key}: {_yq((doc.get('cues') or {}).get(key, ''))}")

    return "\n".join(out) + "\n"


def read_config_value(path: Path, default=None):
    if path.is_file():
        try:
            return json.loads(path.read_text(encoding="utf-8"))
        except Exception:
            return default
    return default


def run_ffmpeg(args: list[str], timeout: int = 60):
    """执行 ffmpeg/ffprobe，返回 (ok, stdout_bytes, stderr_text)。"""
    import subprocess

    try:
        proc = subprocess.run(args, capture_output=True, timeout=timeout)
        return proc.returncode == 0, proc.stdout, proc.stderr.decode("utf-8", "replace")
    except FileNotFoundError:
        return False, b"", "not found"
    except Exception as err:  # noqa: BLE001
        return False, b"", str(err)


def which(name: str):
    import shutil

    return shutil.which(name)


def require_pillow():
    try:
        from PIL import Image  # type: ignore
    except ImportError as exc:  # pragma: no cover
        raise PetError(
            "需要 Pillow 处理图片：请先执行 `python -m pip install pillow`"
        ) from exc
    return Image


def appdata_note() -> str:
    return os.environ.get("APPDATA", "")


def _deep_merge(base: dict, extra: dict) -> dict:
    out = dict(base)
    for key, value in extra.items():
        if key in out and isinstance(out[key], dict) and isinstance(value, dict):
            out[key] = _deep_merge(out[key], value)
        else:
            out[key] = value
    return out


def load_config() -> dict:
    """读取可选配置：默认 <skill>/config.json，可由 PETMAKER_CONFIG 覆盖。

    读不到 / 解析失败时回落到 DEFAULT_CONFIG，保证与无配置时的既有行为一致。
    """
    cfg_path = os.environ.get("PETMAKER_CONFIG")
    path = Path(cfg_path).expanduser() if cfg_path else (SKILL_DIR / CONFIG_FILE_NAME)
    data = read_config_value(path)
    if isinstance(data, dict):
        return _deep_merge(DEFAULT_CONFIG, data)
    return dict(DEFAULT_CONFIG)


def portable_roots() -> list[Path]:
    """返回便携版安装目录候选（去掉硬编码的本机路径）。

    顺序：HIPET_HOME → 配置 host.portableRoots → ~/Hi-DesktopPet。
    """
    cfg = load_config()
    roots: list[Path] = []
    env_home = os.environ.get("HIPET_HOME")
    if env_home and env_home.strip():
        roots.append(Path(env_home).expanduser())
    for raw in (cfg.get("host") or {}).get("portableRoots") or []:
        roots.append(Path(str(raw)).expanduser())
    roots.append(Path.home() / "Hi-DesktopPet")
    seen: set[str] = set()
    out: list[Path] = []
    for p in roots:
        key = str(p.resolve()).lower()
        if key not in seen:
            seen.add(key)
            out.append(p)
    return out
