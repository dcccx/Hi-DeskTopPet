#!/usr/bin/env python3
"""validate_pet.py — 校验宠物 Mod（pet-mod.json + assets + 构建产物）。

用法：python validate_pet.py <Mod目录> [--no-built]

校验口径对齐 Hi-DesktopPet 宿主：
- ext id / 名称 / 版本 / 标签格式（docs/schema/ext.schema.json）
- 皮肤形态与素材（skins.rs：frames.json 分组、≥2 帧、同尺寸；video 扩展名；static 单图）
- persona.yaml 约束（persona.rs：id 规则、字段限长、归一化）
- 可选：帧透明通道、WebM 的 VP9 alpha（ffmpeg 解码实测，不信 ffprobe）
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pet_common import (  # noqa: E402
    CUE_KEYS,
    FRAME_EXTS,
    ID_RE,
    LINE_KEYS,
    RENDERERS,
    SEMVER_RE,
    VIDEO_EXTS,
    PetError,
    action_cue_list,
    is_valid_persona_id,
    list_images,
    list_videos,
    load_mod,
    natural_key,
    persona_doc_from_mod,
    require_pillow,
    run_ffmpeg,
    sanitize_filename,
    which,
)

SAFE_SEGMENT_RE = re.compile(r"^[A-Za-z0-9\u4e00-\u9fff][A-Za-z0-9._\-\u4e00-\u9fff]{0,63}$")


def _char_len(value) -> int:
    return len(" ".join(str(value or "").split()))


def _resolve_video_source(mod_dir: Path, action: dict) -> Path | None:
    assets = mod_dir / "assets"
    source = action.get("source")
    if source:
        cand = (mod_dir / str(source)).resolve()
        if cand.is_file():
            return cand
    file_name = action.get("file")
    if file_name:
        for cand in (assets / str(file_name), assets / "videos" / str(file_name)):
            if cand.is_file():
                return cand
    for base in (action.get("label"), action.get("id")):
        if not base:
            continue
        for ext in (".webm", ".mp4", ".mov"):
            cand = assets / f"{base}{ext}"
            if cand.is_file():
                return cand
    # 兜底：按 action id/label 在 assets 里模糊匹配
    for base in (action.get("label"), action.get("id")):
        if not base:
            continue
        for p in list_videos(assets):
            if str(base).lower() in p.stem.lower():
                return p
    return None


def _check_image_alpha(path: Path) -> bool | None:
    """返回 True=有透明像素，False=全不透明，None=读不了。"""
    try:
        Image = require_pillow()
        with Image.open(path) as img:
            if img.mode in ("RGBA", "LA") or (img.mode == "P" and "transparency" in img.info):
                rgba = img.convert("RGBA")
                alpha = rgba.getchannel("A")
                lo, _hi = alpha.getextrema()
                return lo < 250
            return False
    except Exception:
        return None


def _check_video_alpha(path: Path) -> str:
    """返回 ok / no-alpha / unknown。只用 ffmpeg libvpx-vp9 解码实测。"""
    if path.suffix.lower() != ".webm":
        return "no-alpha"
    if not which("ffmpeg"):
        return "unknown"
    ok, out, _err = run_ffmpeg(
        [
            "ffmpeg",
            "-v",
            "error",
            "-c:v",
            "libvpx-vp9",
            "-i",
            str(path),
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-",
        ]
    )
    if not ok or len(out) < 4:
        return "unknown"
    alpha = out[3::4]
    return "ok" if min(alpha) < 250 else "no-alpha"


def _image_size(path: Path):
    try:
        Image = require_pillow()
        with Image.open(path) as img:
            return img.size
    except Exception:
        return None


def validate_mod(mod_dir: Path, check_built: bool = True) -> tuple[list[str], list[str]]:
    errors: list[str] = []
    warnings: list[str] = []
    mod_dir = Path(mod_dir)

    try:
        mod = load_mod(mod_dir)
    except PetError as err:
        return [str(err)], []

    # ---------- 基础字段 ----------
    if mod.get("schemaVersion") != 1:
        errors.append("schemaVersion 必须为 1")
    mod_id = str(mod.get("id") or "")
    if not (3 <= len(mod_id) <= 64 and ID_RE.match(mod_id)):
        errors.append(f"id 不合法：{mod_id!r}（需反域名写法，小写字母/数字/._-，如 com.petforge.my-pet）")
    name = str(mod.get("name") or "").strip()
    if not (1 <= len(name) <= 60):
        errors.append("name 必填且 1–60 字符")
    version = str(mod.get("version") or "")
    if not SEMVER_RE.match(version):
        errors.append(f"version 需为 SemVer（如 1.0.0）：{version!r}")
    desc = str(mod.get("description") or "")
    if len(desc) > 2000:
        errors.append("description 超过 2000 字")
    tags = mod.get("tags") or []
    if not isinstance(tags, list) or len(tags) > 12 or any(not isinstance(t, str) or not (1 <= len(t) <= 24) for t in tags):
        errors.append("tags 需为 ≤12 个、每个 1–24 字符的字符串数组")
    license_id = str(mod.get("license") or "")
    if not license_id.strip():
        warnings.append("license 为空；发布 / 分享前请填写 SPDX（如 CC-BY-NC-SA-4.0）")
    author = mod.get("author") or {}
    if not isinstance(author, dict) or not str(author.get("name") or "").strip():
        warnings.append("author.name 为空；建议填写作者署名")

    # ---------- 外形与形态 ----------
    appearance = mod.get("appearance") or {}
    renderer = str(appearance.get("renderer") or "")
    if renderer not in RENDERERS:
        errors.append(f"appearance.renderer 必须为 {' / '.join(RENDERERS)}：{renderer!r}")
        renderer = "frames"
    actions = mod.get("actions") or []
    if not isinstance(actions, list):
        errors.append("actions 必须是数组")
        actions = []

    labels = [str(a.get("label") or "").strip() for a in actions]
    if len(set(labels)) != len(labels):
        errors.append("actions 的 label 有重复（会导致动作 id 撞车 / cue 匹配歧义）")
    for i, label in enumerate(labels):
        if not label:
            errors.append(f"actions[{i}].label 不能为空")

    assets_dir = mod_dir / "assets"

    if renderer == "static":
        if actions:
            warnings.append("static 模式没有可播放动作，actions 会被忽略；想要动作请切到 frames/video")
        entry = str(appearance.get("entry") or "pet.png")
        if Path(entry).name != entry:
            errors.append("appearance.entry 只能是文件名（如 pet.png），不能带目录")
        src = assets_dir / entry
        if not src.is_file():
            errors.append(f"static 模式缺少素材：assets/{entry}")
        else:
            alpha_ok = _check_image_alpha(src)
            if alpha_ok is False:
                warnings.append(f"assets/{entry} 没有透明通道，桌宠会显示成带底色的矩形")
        if check_built:
            skin_dir = mod_dir / "skin"
            if skin_dir.is_dir():
                imgs = list_images(skin_dir)
                if len(imgs) != 1:
                    errors.append(f"static 模式的 skin/ 里应只有 1 张图，实际 {len(imgs)} 张（多图会被宿主当成序列帧）")
                elif imgs[0].name != Path(entry).stem + imgs[0].suffix:
                    warnings.append("skin/ 图片文件名与 appearance.entry 不一致（宿主以扫描结果为准，不一定出问题）")
    elif renderer == "frames":
        if not actions:
            errors.append("frames 模式至少需要 1 个动作（建议 idle 待机 + click 点击回应）")
        dirs: set[str] = set()
        for i, action in enumerate(actions):
            atype = action.get("type", "frames")
            if atype != "frames":
                errors.append(f"actions[{i}]（{action.get('label')}）type 应为 frames（当前 {atype}），renderer=frames 下不能混用")
                continue
            label = labels[i] or f"动作{i + 1}"
            rel = str(action.get("dir") or "").strip()
            if not rel or "/" in rel or "\\" in rel or rel in (".", "..") or not SAFE_SEGMENT_RE.match(rel):
                errors.append(f"动作「{label}」的 dir 不合法：{rel!r}（建议英文字母/数字/下划线，如 idle、click）")
                continue
            if rel.lower() in dirs:
                errors.append(f"动作目录重复：{rel}")
            dirs.add(rel.lower())
            fps = action.get("fps", 8)
            try:
                fps_f = float(fps)
                if not (0.5 <= fps_f <= 60):
                    errors.append(f"动作「{label}」fps 需在 0.5–60：{fps}")
            except (TypeError, ValueError):
                errors.append(f"动作「{label}」fps 不是数字：{fps!r}")
            src_dir = assets_dir / rel
            images = list_images(src_dir)
            if len(images) < 2:
                errors.append(
                    f"动作「{label}」素材不足：assets/{rel}/ 需要至少 2 张帧图（实际 {len(images)} 张）；"
                    "单张图请改用 static 模式，或用 frames_tool.py 处理多帧"
                )
            elif len(images) > 60:
                warnings.append(f"动作「{label}」帧数较多（{len(images)}），启动加载会变慢，建议 ≤24 帧")
            if len(images) >= 2:
                sizes = {_image_size(p) for p in images}
                if len(sizes) > 1:
                    errors.append(f"动作「{label}」的帧尺寸不一致：{sorted(str(s) for s in sizes)}（用 frames_tool.py normalize 统一）")
                first_alpha = _check_image_alpha(images[0])
                if first_alpha is False:
                    warnings.append(f"动作「{label}」首帧没有透明通道，可能残留纯色背景（先跑 frames_tool.py key）")

        if check_built:
            skin_dir = mod_dir / "skin"
            frames_json = skin_dir / "frames.json"
            if skin_dir.is_dir():
                if not frames_json.is_file():
                    errors.append("已存在 skin/ 但缺少 frames.json（请重新运行 build_pet.py）")
                else:
                    try:
                        data = json.loads(frames_json.read_text(encoding="utf-8"))
                        groups = data.get("groups") or []
                        if len(groups) != len(actions):
                            errors.append(f"skin/frames.json 的 groups 数量（{len(groups)}）与 actions（{len(actions)}）不一致")
                        for g in groups:
                            gdir = skin_dir / str(g.get("dir") or "")
                            gimg = list_images(gdir)
                            if len(gimg) < 2:
                                errors.append(f"skin/frames.json 分组「{g.get('name')}」目录 {g.get('dir')} 少于 2 张帧图")
                    except Exception as err:  # noqa: BLE001
                        errors.append(f"skin/frames.json 解析失败：{err}")
    elif renderer == "video":
        if not actions:
            errors.append("video 模式至少需要 1 个动作视频（建议 待机.webm + 点击回应.webm）")
        seen_names: set[str] = set()
        for i, action in enumerate(actions):
            atype = action.get("type", "video")
            if atype != "video":
                errors.append(f"actions[{i}]（{action.get('label')}）type 应为 video（当前 {atype}）")
                continue
            label = labels[i] or f"动作{i + 1}"
            src = _resolve_video_source(mod_dir, action)
            if not src:
                errors.append(
                    f"找不到动作「{label}」的视频：可设 actions[{i}].file（assets/ 下文件名）或 actions[{i}].source"
                )
                continue
            if src.suffix.lower() not in VIDEO_EXTS:
                errors.append(f"动作「{label}」视频格式不支持：{src.name}（支持 .webm / .mp4 / .mov）")
            if src.name.lower() in seen_names:
                errors.append(f"视频文件重复使用：{src.name}")
            seen_names.add(src.name.lower())
            alpha_state = _check_video_alpha(src)
            if alpha_state == "no-alpha":
                warnings.append(f"视频「{src.name}」未检测到透明通道（WebM 需 VP9 yuva420p；MP4/MOV 通常无 alpha），桌宠可能带底色矩形")
        if actions:
            idle_like = [a for a in actions if a.get("looping")]
            if not idle_like:
                warnings.append("没有 looping=true 的动作；建议加一个「待机」动作并让它排在第一项")
            elif str(actions[0].get("looping")).lower() != "true":
                warnings.append("建议把「待机」动作排在 actions 第一项，确保入口 / 默认动作是待机")
        if check_built:
            skin_dir = mod_dir / "skin"
            if skin_dir.is_dir():
                built_videos = list_videos(skin_dir)
                if not built_videos:
                    errors.append("skin/ 里没有视频文件（请重新运行 build_pet.py）")

    # ---------- 人格 ----------
    personality = mod.get("personality") or {}
    if not isinstance(personality, dict):
        errors.append("personality 必须是对象")
        personality = {}
    persona_id = str((mod.get("import") or {}).get("personaId") or personality.get("id") or "")
    if not is_valid_persona_id(persona_id):
        errors.append(
            f"人格 id 不合法：{persona_id!r}（只允许中文/小写字母/数字/-/_，1–32 字符；不能含大写、空格、点、路径分隔符）"
        )
    pname = personality.get("name") or ""
    if not str(pname).strip():
        errors.append("personality.name 不能为空")
    if _char_len(pname) > 40:
        warnings.append("personality.name 超过 40 字，宿主会截断")
    if _char_len(personality.get("description")) > 200:
        warnings.append("personality.description 超过 200 字，宿主会截断")
    traits = personality.get("traits") or []
    if len(traits) > 8:
        warnings.append(f"personality.traits 最多 8 个（当前 {len(traits)}），超出会被截断")
    if any(_char_len(t) > 16 for t in traits):
        warnings.append("personality.traits 单项超过 16 字，会被截断")
    speech = personality.get("speech") or {}
    if "emoji" in speech and not isinstance(speech.get("emoji"), bool):
        warnings.append("personality.speech.emoji 应为 true/false 布尔值")
    if _char_len(speech.get("style")) > 120:
        warnings.append("speech.style 超过 120 字，会被截断")
    if _char_len(speech.get("formality")) > 40:
        warnings.append("speech.formality 超过 40 字，会被截断")
    catch = speech.get("catchphrases") or []
    if len(catch) > 8 or any(_char_len(c) > 24 for c in catch):
        warnings.append("speech.catchphrases 上限 8 条 × 24 字，超出会被截断")
    behavior = personality.get("behavior") or {}
    for key, limit in (("morningGreeting", 120), ("tiredResponse", 120), ("praiseStyle", 120), ("refuseStyle", 120)):
        if _char_len(behavior.get(key)) > limit:
            warnings.append(f"behavior.{key} 超过 {limit} 字，会被截断")
    chatter = behavior.get("idleChatter") or []
    if len(chatter) > 12 or any(_char_len(c) > 60 for c in chatter):
        warnings.append("behavior.idleChatter 上限 12 条 × 60 字，超出会被截断")
    lines = personality.get("lines") or {}
    for key in LINE_KEYS:
        arr = lines.get(key) or []
        if len(arr) > 12 or any(_char_len(x) > 60 for x in arr):
            warnings.append(f"lines.{key} 上限 12 条 × 60 字，超出会被截断")
    if not any((lines.get(k) or []) for k in LINE_KEYS):
        warnings.append("lines 全部为空；将回落到宿主默认台词池（建议至少写 click / idle 各 2–3 句）")
    cues = dict(personality.get("cues") or {})
    # 自动补全与 build 相同口径，避免漏报
    for action in actions:
        for cue_name in action_cue_list(action):
            if cue_name in CUE_KEYS and not str(cues.get(cue_name) or "").strip():
                cues[cue_name] = action.get("label")
    for key in CUE_KEYS:
        keyword = str(cues.get(key) or "").strip()
        if not keyword:
            continue
        if _char_len(keyword) > 24:
            warnings.append(f"cues.{key} 超过 24 字，会被截断")
        hay = " ".join(
            str(a.get(k) or "") for a in actions for k in ("label", "name", "id", "file")
        ).lower()
        if actions and keyword.lower() not in hay:
            warnings.append(f"cues.{key}=「{keyword}」没有匹配任何动作 label/id，AI 触发该 cue 时可能无动作可播")

    if check_built:
        skin_dir = mod_dir / "skin"
        persona_file = mod_dir / "persona.yaml"
        if skin_dir.is_dir() and not persona_file.is_file():
            errors.append("已存在 skin/ 但缺少 persona.yaml（请重新运行 build_pet.py）")
        if persona_file.is_file():
            try:
                import yaml  # type: ignore

                parsed = yaml.safe_load(persona_file.read_text(encoding="utf-8"))
                if not isinstance(parsed, dict) or not str(parsed.get("name") or "").strip():
                    errors.append("persona.yaml 缺少 name")
                expected = persona_doc_from_mod(mod)
                if parsed.get("name") != expected.get("name"):
                    warnings.append("persona.yaml 与 pet-mod.json 的 personality 不一致（改完 pet-mod.json 记得重新 build）")
            except ImportError:
                pass
            except Exception as err:  # noqa: BLE001
                errors.append(f"persona.yaml 不是合法 YAML：{err}")

    return errors, warnings


def main() -> int:
    parser = argparse.ArgumentParser(description="校验宠物 Mod 目录")
    parser.add_argument("mod_dir")
    parser.add_argument("--no-built", action="store_true", help="只校验源配置与素材，不检查 skin/ persona.yaml")
    args = parser.parse_args()

    mod_dir = Path(args.mod_dir).expanduser().resolve()
    errors, warnings = validate_mod(mod_dir, check_built=not args.no_built)
    for w in warnings:
        print(f"[WARN] {w}")
    for e in errors:
        print(f"[ERROR] {e}")
    if errors:
        print(f"[validate] 未通过：{len(errors)} 个错误，{len(warnings)} 个警告")
        return 1
    print(f"[validate] 通过（{len(warnings)} 个警告）：{mod_dir}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PetError as err:
        print(f"[validate] 错误：{err}", file=sys.stderr)
        sys.exit(1)
