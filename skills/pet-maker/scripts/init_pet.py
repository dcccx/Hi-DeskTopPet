#!/usr/bin/env python3
"""init_pet.py — 用 pet-template 初始化一只宠物 Mod 的工作目录。

用法：
  python init_pet.py <工作目录> [--name 名字] [--id com.petforge.xxx] [--renderer frames|video|static]
  python init_pet.py <工作目录> --profile pet-profile.json   # 合并问答结果（支持部分字段）

生成结构：
  <dir>/pet-mod.json   <dir>/README.md   <dir>/LICENSE
  <dir>/persona.yaml   <dir>/assets/...（按动作建子目录）
"""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pet_common import (  # noqa: E402
    TEMPLATE_DIR,
    PetError,
    load_mod,
    persona_doc_from_mod,
    persona_to_yaml,
    sanitize_filename,
    slugify,
    write_json,
)


def deep_merge(base, extra):
    """递归合并 dict；list 与标量整体替换。"""
    if isinstance(base, dict) and isinstance(extra, dict):
        out = dict(base)
        for key, value in extra.items():
            if key in out and isinstance(out[key], dict) and isinstance(value, dict):
                out[key] = deep_merge(out[key], value)
            else:
                out[key] = value
        return out
    return extra


def _safe_rel_under(base: Path, rel: str) -> Path:
    target = (base / rel).resolve()
    base_res = base.resolve()
    if target != base_res and base_res not in target.parents:
        raise PetError(f"路径越界（不允许绝对路径或 ..）：{rel}")
    return target


def main() -> int:
    parser = argparse.ArgumentParser(description="初始化宠物 Mod 模板目录")
    parser.add_argument("out_dir", help="宠物 Mod 工作目录，例如 PetMods/my-pet")
    parser.add_argument("--profile", help="问答结果 JSON（部分字段即可，会合并到模板）")
    parser.add_argument("--name", help="宠物名（覆盖模板 name 与 skinName/persona name）")
    parser.add_argument("--id", dest="mod_id", help="扩展 id，如 com.petforge.bubble-cat")
    parser.add_argument(
        "--renderer",
        choices=("frames", "video", "static"),
        help="皮肤形态：frames / video / static",
    )
    parser.add_argument("--force", action="store_true", help="目标目录非空时仍写入模板文件（不删除已有 assets）")
    args = parser.parse_args()

    out_dir = Path(args.out_dir).expanduser().resolve()
    if out_dir.exists() and any(out_dir.iterdir()) and not args.force:
        raise PetError(f"目标目录已存在且非空：{out_dir}（换一个目录，或加 --force 仅覆盖模板文件）")

    if not TEMPLATE_DIR.is_dir():
        raise PetError(f"找不到模板目录：{TEMPLATE_DIR}")

    out_dir.mkdir(parents=True, exist_ok=True)
    # 复制模板（跳过 assets 下除说明外的内容）
    shutil.copy2(TEMPLATE_DIR / "README.md", out_dir / "README.md")
    if (TEMPLATE_DIR / "LICENSE").is_file() and not (out_dir / "LICENSE").exists():
        shutil.copy2(TEMPLATE_DIR / "LICENSE", out_dir / "LICENSE")
    assets_dir = out_dir / "assets"
    assets_dir.mkdir(exist_ok=True)
    if (TEMPLATE_DIR / "assets" / "README.md").is_file() and not (assets_dir / "README.md").exists():
        shutil.copy2(TEMPLATE_DIR / "assets" / "README.md", assets_dir / "README.md")

    mod_path = out_dir / "pet-mod.json"
    if mod_path.is_file() and args.force:
        # 已有 pet-mod.json 时以它为基础，避免覆盖用户已填内容
        mod = load_mod(out_dir)
    else:
        mod = load_mod(TEMPLATE_DIR)
        mod["id"] = "com.petforge." + slugify(out_dir.name)
        mod["name"] = out_dir.name

    if args.name:
        mod["name"] = args.name
    if args.mod_id:
        mod["id"] = args.mod_id
    if args.renderer:
        mod["appearance"]["renderer"] = args.renderer

    if args.profile:
        profile = json.loads(Path(args.profile).read_text(encoding="utf-8"))
        if not isinstance(profile, dict):
            raise PetError("--profile 文件顶层必须是 JSON 对象")
        mod = deep_merge(mod, profile)

    # 名字/ID 归一
    mod.setdefault("import", {})
    name = str(args.name or mod.get("name") or out_dir.name)
    mod["name"] = name
    persona = mod.setdefault("personality", {})
    # 模板占位名（我的宠物 / 目录名）跟随 --name 同步，避免 skinName/人格名还停在占位值
    if mod["import"].get("skinName") in (None, "", "我的宠物"):
        mod["import"]["skinName"] = sanitize_filename(name)
    if persona.get("name") in (None, "", "我的宠物"):
        persona["name"] = name
    if persona.get("id") in (None, "", "我的宠物"):
        persona["id"] = sanitize_filename(name)
    if mod["import"].get("personaId") in (None, "", "我的宠物"):
        mod["import"]["personaId"] = str(persona.get("id") or name)
    mod["import"].setdefault("desktoppetRange", ">=0.1.0 <2.0.0")
    mod.setdefault("appearance", {})
    mod["appearance"]["renderer"] = mod["appearance"].get("renderer", "frames")

    renderer = mod["appearance"]["renderer"]
    actions = mod.get("actions") or []
    if renderer == "frames":
        for action in actions:
            if action.get("type", "frames") == "frames":
                rel = action.get("dir") or slugify(action.get("id") or action.get("label") or "action")
                action["dir"] = rel
                target = _safe_rel_under(assets_dir, rel)
                target.mkdir(parents=True, exist_ok=True)
                keep = target / ".gitkeep"
                if not any(target.iterdir()):
                    keep.write_text("", encoding="utf-8")
    elif renderer == "static":
        # 静态形态没有可播放动作：清空模板自带的 actions，避免无意义警告
        mod["actions"] = []
        mod["appearance"].setdefault("entry", "pet.png")

    write_json(mod_path, mod)
    (out_dir / "persona.yaml").write_text(persona_to_yaml(persona_doc_from_mod(mod)), encoding="utf-8")

    print(f"[init_pet] 已初始化：{out_dir}")
    print(f"  渲染形态：{renderer}")
    if renderer == "frames":
        dirs = [a.get("dir") for a in actions if a.get("type", "frames") == "frames"]
        print(f"  素材目录：assets/{{{', '.join(str(d) for d in dirs)}}}（每动作 2–24 张等尺寸 PNG）")
    elif renderer == "video":
        print("  素材目录：assets/（每动作一个 .webm/.mp4/.mov 视频）")
    else:
        print("  素材目录：assets/pet.png（单张透明 PNG）")
    print("  下一步：把素材放好后运行 build_pet.py，再 validate_pet.py / install_pet.py")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PetError as err:
        print(f"[init_pet] 错误：{err}", file=sys.stderr)
        sys.exit(1)
