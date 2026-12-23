#!/usr/bin/env python3
"""build_pet.py — 把 pet-mod.json + assets/ 构建为可导入桌宠的成品。

用法：
  python build_pet.py <Mod目录> [--petpack]

产物：
  <dir>/skin/            可直接导入 / 复制到 pet_skin 的皮肤目录
                         frames: <动作目录>/0001.png… + frames.json
                         video : <动作名>.webm/mp4/mov
                         static: <entry>.png
  <dir>/persona.yaml     规范人格文件（按 personality 生成）
  <dir>/dist/<名>.petpack 仅 --petpack：皮肤 + 人格的分享包（可在「设置 → 扩展」安装）
"""

from __future__ import annotations

import argparse
import json
import shutil
import sys
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pet_common import (  # noqa: E402
    VIDEO_EXTS,
    PetError,
    list_images,
    persona_doc_from_mod,
    persona_to_yaml,
    slugify,
    write_json,
)
from validate_pet import SAFE_SEGMENT_RE, validate_mod, _resolve_video_source  # noqa: E402


def _ensure_inside(base: Path, path: Path) -> None:
    base_res = base.resolve()
    target = path.resolve()
    if target != base_res and base_res not in target.parents:
        raise PetError(f"路径越界：{path}")


def _clean_dir(directory: Path, mod_dir: Path) -> None:
    _ensure_inside(mod_dir, directory)
    if directory.exists():
        shutil.rmtree(directory)


def build_frames(mod_dir: Path, mod: dict, skin_dir: Path, assets_dir: Path) -> tuple[str, list[dict]]:
    groups: list[dict] = []
    actions = mod.get("actions") or []
    used_dirs: set[str] = set()
    entry = ""
    summary: list[dict] = []
    for index, action in enumerate(actions):
        label = str(action.get("label") or f"动作{index + 1}").strip()
        rel = str(action.get("dir") or "").strip() or slugify(action.get("id") or label)
        if not SAFE_SEGMENT_RE.match(rel):
            raise PetError(f"动作「{label}」的 dir 不合法：{rel!r}")
        if rel.lower() in used_dirs:
            raise PetError(f"动作目录重复：{rel}")
        used_dirs.add(rel.lower())
        src_dir = assets_dir / rel
        images = list_images(src_dir)
        if len(images) < 2:
            raise PetError(
                f"动作「{label}」在 assets/{rel}/ 里只有 {len(images)} 张图，至少需要 2 张帧图"
            )
        fps = action.get("fps", 8)
        try:
            fps = float(fps)
        except (TypeError, ValueError) as exc:
            raise PetError(f"动作「{label}」的 fps 不是数字：{action.get('fps')!r}") from exc
        if not (0.5 <= fps <= 60):
            raise PetError(f"动作「{label}」的 fps 超出 0.5–60：{fps}")

        out_dir = skin_dir / rel
        out_dir.mkdir(parents=True, exist_ok=True)
        for seq, img in enumerate(images, start=1):
            ext = img.suffix.lower()
            if ext not in (".png", ".jpg", ".jpeg"):
                raise PetError(f"不支持的帧图格式：{img.name}")
            shutil.copy2(img, out_dir / f"{seq:04d}{ext}")
        if not entry:
            first_ext = images[0].suffix.lower()
            entry = f"{rel}/0001{first_ext}"
        groups.append({"name": label, "dir": rel, "fps": fps})
        summary.append({"id": action.get("id"), "label": label, "dir": rel, "fps": fps, "frames": len(images)})

    write_json(skin_dir / "frames.json", {"groups": groups})
    return entry, summary


def build_video(mod_dir: Path, mod: dict, skin_dir: Path) -> tuple[str, list[dict]]:
    actions = mod.get("actions") or []
    used: set[str] = set()
    entry = ""
    summary: list[dict] = []
    for index, action in enumerate(actions):
        label = str(action.get("label") or f"动作{index + 1}").strip()
        src = _resolve_video_source(mod_dir, action)
        if not src:
            raise PetError(
                f"找不到动作「{label}」的视频：请在 assets/ 放 {label}.webm，或给 actions[{index}] 写 file / source"
            )
        ext = src.suffix.lower()
        if ext not in VIDEO_EXTS:
            raise PetError(f"动作「{label}」视频格式不支持：{src.name}")
        out_name = str(action.get("outFile") or f"{label}{ext}")
        if Path(out_name).name != out_name:
            raise PetError(f"动作「{label}」的 outFile 只能是文件名：{out_name}")
        if out_name.lower() in used:
            raise PetError(f"输出视频重名：{out_name}（给动作换不同 label/outFile）")
        used.add(out_name.lower())
        shutil.copy2(src, skin_dir / out_name)
        if not entry:
            entry = out_name
        summary.append({"id": action.get("id"), "label": label, "file": out_name, "source": src.name})
    return entry, summary


def build_static(mod_dir: Path, mod: dict, skin_dir: Path, assets_dir: Path) -> tuple[str, list[dict]]:
    appearance = mod.get("appearance") or {}
    entry_name = str(appearance.get("entry") or "pet.png")
    if Path(entry_name).name != entry_name:
        raise PetError("appearance.entry 只能是文件名（如 pet.png）")
    src = assets_dir / entry_name
    if not src.is_file():
        raise PetError(f"static 模式缺少素材：assets/{entry_name}")
    shutil.copy2(src, skin_dir / src.name)
    return src.name, [{"id": "static", "label": mod.get("name") or "宠物", "file": src.name}]


def _pack_readme(mod: dict, actions_summary: list[dict], renderer: str) -> str:
    lines = [f"# {mod.get('name')}", "", str(mod.get("description") or "").strip(), ""]
    appearance = mod.get("appearance") or {}
    if appearance.get("summary"):
        lines += ["## 外形", "", str(appearance["summary"]), ""]
    if actions_summary:
        lines += ["## 动作", ""]
        for item in actions_summary:
            if renderer == "frames":
                lines.append(f"- {item.get('label')}：{item.get('frames')} 帧 @ {item.get('fps')} fps")
            elif renderer == "video":
                lines.append(f"- {item.get('label')}：{item.get('file')}")
            else:
                lines.append(f"- 静态形象：{item.get('file')}")
        lines.append("")
    personality = mod.get("personality") or {}
    lines += [
        "## 人格",
        "",
        f"- 名称：{personality.get('name') or mod.get('name')}",
        f"- 简介：{personality.get('description') or ''}",
        f"- 性格：{'、'.join(personality.get('traits') or [])}",
        "",
        "## 安装",
        "",
        "解压后把皮肤素材目录（含 frames.json / 视频 / 单图的本目录）导入桌宠，",
        "或使用 pet-maker 技能安装：`python scripts/install_pet.py <Mod目录>`。",
        "人格：设置 → AI → 人格与聊天 → 选择对应人格。",
        "",
    ]
    return "\n".join(lines)


def make_petpack(mod_dir: Path, mod: dict, skin_dir: Path, entry: str, actions_summary: list[dict]) -> Path:
    renderer = mod["appearance"]["renderer"]
    dist = mod_dir / "dist"
    stage = dist / ".petpack-stage"
    _clean_dir(stage, mod_dir)
    stage.mkdir(parents=True, exist_ok=True)
    try:
        for item in skin_dir.iterdir():
            target = stage / item.name
            if item.is_dir():
                shutil.copytree(item, target)
            else:
                shutil.copy2(item, target)

        ext = {
            "schemaVersion": 1,
            "id": mod["id"],
            "name": mod["name"],
            "version": mod["version"],
            "author": {"name": (mod.get("author") or {}).get("name") or "unknown"},
            "license": {"spdx": mod.get("license") or "CC-BY-NC-SA-4.0"},
            "description": mod.get("description") or "",
            "tags": mod.get("tags") or [],
            "type": "skin",
            "requires": {
                "desktoppet": (mod.get("import") or {}).get("desktoppetRange") or ">=0.1.0 <2.0.0",
                "api": 1,
            },
            "contributes": {
                "skin": {"renderer": renderer, "entry": entry},
                "ai": {"persona": "persona.yaml"},
            },
        }
        write_json(stage / "ext.json", ext)
        shutil.copy2(mod_dir / "persona.yaml", stage / "persona.yaml")
        if (mod_dir / "LICENSE").is_file():
            shutil.copy2(mod_dir / "LICENSE", stage / "LICENSE")
        (stage / "README.md").write_text(_pack_readme(mod, actions_summary, renderer), encoding="utf-8")

        skin_name = str((mod.get("import") or {}).get("skinName") or mod.get("name") or "pet")
        pack_path = dist / f"{skin_name}.petpack"
        if pack_path.exists():
            pack_path.unlink()
        with zipfile.ZipFile(pack_path, "w", zipfile.ZIP_DEFLATED) as zf:
            for file in sorted(stage.rglob("*")):
                if file.is_file():
                    zf.write(file, file.relative_to(stage).as_posix())
        return pack_path
    finally:
        _clean_dir(stage, mod_dir)


def main() -> int:
    parser = argparse.ArgumentParser(description="构建宠物 Mod（生成 skin/ 与 persona.yaml）")
    parser.add_argument("mod_dir")
    parser.add_argument("--petpack", action="store_true", help="额外生成 .petpack 分享包")
    args = parser.parse_args()

    mod_dir = Path(args.mod_dir).expanduser().resolve()
    if not (mod_dir / "pet-mod.json").is_file():
        raise PetError(f"找不到 pet-mod.json：{mod_dir}")

    errors, warnings = validate_mod(mod_dir, check_built=False)
    for w in warnings:
        print(f"[WARN] {w}")
    if errors:
        for e in errors:
            print(f"[ERROR] {e}")
        raise PetError(f"校验未通过（{len(errors)} 个错误），请先修复再构建")

    mod = json.loads((mod_dir / "pet-mod.json").read_text(encoding="utf-8"))
    renderer = mod["appearance"]["renderer"]
    assets_dir = mod_dir / "assets"
    skin_dir = mod_dir / "skin"
    _clean_dir(skin_dir, mod_dir)
    skin_dir.mkdir(parents=True, exist_ok=True)

    if renderer == "frames":
        entry, summary = build_frames(mod_dir, mod, skin_dir, assets_dir)
    elif renderer == "video":
        entry, summary = build_video(mod_dir, mod, skin_dir)
    else:
        entry, summary = build_static(mod_dir, mod, skin_dir, assets_dir)

    persona_doc = persona_doc_from_mod(mod)
    persona_yaml = persona_to_yaml(persona_doc)
    persona_file = mod_dir / "persona.yaml"
    tmp = persona_file.with_suffix(".yaml.tmp")
    tmp.write_text(persona_yaml, encoding="utf-8")
    tmp.replace(persona_file)

    pack_path = None
    if args.petpack:
        pack_path = make_petpack(mod_dir, mod, skin_dir, entry, summary)

    print(f"[build] 完成：{mod_dir}")
    print(f"  宠物：{mod.get('name')}  ({mod.get('id')})")
    print(f"  形态：{renderer}  入口：{entry}")
    for item in summary:
        if renderer == "frames":
            print(f"    - {item['label']}：{item['frames']} 帧 / {item['fps']} fps → skin/{item['dir']}/")
        elif renderer == "video":
            print(f"    - {item['label']}：skin/{item['file']}")
        else:
            print(f"    - 静态图：skin/{item['file']}")
    print(f"  皮肤目录：{skin_dir}")
    persona_id = str((mod.get("import") or {}).get("personaId") or (mod.get("personality") or {}).get("id") or "")
    print(
        f"  人格文件：{persona_file}（id={persona_id} / 显示名：{persona_doc.get('name')}）"
    )
    if pack_path:
        print(f"  分享包：{pack_path}")
    print("  下一步：validate_pet.py 校验 → install_pet.py 安装到桌面宠物")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PetError as err:
        print(f"[build] 错误：{err}", file=sys.stderr)
        sys.exit(1)
