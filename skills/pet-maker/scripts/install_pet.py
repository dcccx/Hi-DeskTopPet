#!/usr/bin/env python3
"""install_pet.py — 把构建好的宠物 Mod 安装到 Hi-DesktopPet。

用法：
  python install_pet.py <Mod目录> [--root <便携版应用目录>] [--dry-run] [--detect]

安装内容：
  便携版（<root>/data/appdata 存在，或 <root>/portable.flag）：
    1) skin/        → <root>/pet_skin/<skinName>/         （宿主打开皮肤页/启动时自动登记）
    2) persona.yaml → <root>/data/appdata/personas/<personaId>.yaml
  非便携版（%APPDATA%/com.desktoppet.app）：
    1) persona.yaml → <appdata>/personas/<personaId>.yaml
    2) skin/ 需在应用内「设置 → 皮肤 → 导入皮肤」选择 <Mod目录>/skin（非便携版不自动扫描 pet_skin）

不会修改数据库、不会启停应用进程；同名旧皮肤/人格会移到隐藏备份（.backup-* / *.bak-*）。

宿主目录可用 --root / 环境变量 HIPET_HOME / 可选 config.json 的 host.portableRoots 指定。
"""

from __future__ import annotations

import argparse
import os
import shutil
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pet_common import (  # noqa: E402
    PetError,
    is_valid_persona_id,
    load_config,
    load_mod,
    portable_roots,
    sanitize_filename,
)

NON_PORTABLE_DIR_NAME = (load_config().get("host") or {}).get("appdataDirName") or "com.desktoppet.app"


def _is_portable_root(root: Path) -> bool:
    return (root / "data" / "appdata").is_dir() or (root / "portable.flag").is_file()


def detect_target(explicit_root: str | None) -> dict:
    """返回 {mode, root, appdata, pet_skin, personas, exe}。"""
    if explicit_root or os.environ.get("HIPET_HOME"):
        root = Path(explicit_root or os.environ["HIPET_HOME"]).expanduser().resolve()
        if not root.is_dir():
            raise PetError(f"指定的应用目录不存在：{root}")
        appdata = root / "data" / "appdata"
        return {
            "mode": "portable",
            "root": root,
            "appdata": appdata,
            "pet_skin": root / "pet_skin",
            "personas": appdata / "personas",
            "exe": root / "Hi-DesktopPet.exe",
        }

    for cand in portable_roots():
        try:
            if cand.is_dir() and _is_portable_root(cand):
                return {
                    "mode": "portable",
                    "root": cand,
                    "appdata": cand / "data" / "appdata",
                    "pet_skin": cand / "pet_skin",
                    "personas": cand / "data" / "appdata" / "personas",
                    "exe": cand / "Hi-DesktopPet.exe",
                }
        except OSError:
            continue

    appdata_env = os.environ.get("APPDATA")
    if appdata_env:
        appdata = Path(appdata_env) / NON_PORTABLE_DIR_NAME
        if appdata.is_dir():
            return {
                "mode": "non-portable",
                "root": None,
                "appdata": appdata,
                "pet_skin": appdata / "pet_skin",
                "personas": appdata / "personas",
                "exe": None,
            }

    raise PetError(
        "没有找到 Hi-DesktopPet 的安装目录：请用 --root 指定便携版目录（含 data/appdata），"
        f"或设置环境变量 HIPET_HOME，或确认 %APPDATA%/{NON_PORTABLE_DIR_NAME} 存在。"
    )


def _print_target(info: dict) -> None:
    if info["mode"] == "portable":
        print(f"[install] 检测到便携版：{info['root']}")
    else:
        print(f"[install] 检测到非便携版：{info['appdata']}")
    print(f"          皮肤目录：{info['pet_skin']}")
    print(f"          人格目录：{info['personas']}")


def _backup_skin_dir(target: Path, pet_skin: Path, skin_name: str) -> Path:
    ts = time.strftime("%Y%m%d-%H%M%S")
    backup = pet_skin / f".backup-{skin_name}-{ts}"
    counter = 1
    while backup.exists():
        backup = pet_skin / f".backup-{skin_name}-{ts}-{counter}"
        counter += 1
    shutil.move(str(target), str(backup))
    return backup


def install(mod_dir: Path, info: dict, dry_run: bool = False) -> dict:
    mod = load_mod(mod_dir)
    skin_src = mod_dir / "skin"
    persona_src = mod_dir / "persona.yaml"
    if not skin_src.is_dir():
        raise PetError("找不到 skin/：请先运行 build_pet.py 构建")
    if not persona_src.is_file():
        raise PetError("找不到 persona.yaml：请先运行 build_pet.py 构建")

    import_cfg = mod.get("import") or {}
    personality = mod.get("personality") or {}
    skin_name = sanitize_filename(str(import_cfg.get("skinName") or mod.get("name") or "pet"))
    persona_id = str(import_cfg.get("personaId") or personality.get("id") or "")
    persona_name = str(personality.get("name") or mod.get("name") or persona_id)
    if not is_valid_persona_id(persona_id):
        raise PetError(f"人格 id 不合法：{persona_id!r}（无法作为 personas/<id>.yaml 文件名）")
    mod_name = str(mod.get("name") or skin_name)

    # 构建产物与 pet-mod.json 一致性检查（persona.yaml 可能过期）
    try:
        from pet_common import persona_doc_from_mod, persona_to_yaml

        if persona_src.read_text(encoding="utf-8").strip() != persona_to_yaml(persona_doc_from_mod(mod)).strip():
            raise PetError("persona.yaml 与 pet-mod.json 不一致：请重新运行 build_pet.py")
    except PetError:
        raise
    except Exception:
        pass

    result = {
        "skin_name": skin_name,
        "persona_id": persona_id,
        "persona_name": persona_name,
        "mode": info["mode"],
        "skin_installed": False,
        "persona_installed": False,
        "needs_ui_import": False,
        "backups": [],
    }

    skin_target = info["pet_skin"] / skin_name
    persona_target = info["personas"] / f"{persona_id}.yaml"

    print(f"[install] Mod：{mod_name}（{mod.get('id')}）")
    print(f"[install] 皮肤 → {skin_target}")
    print(f"[install] 人格 → {persona_target}（显示名：{persona_name}）")

    if dry_run:
        print("[install] --dry-run：只展示安装计划，未写入任何文件")
        if info["mode"] != "portable":
            result["needs_ui_import"] = True
            print("[install] 非便携版：皮肤需在应用内「设置 → 皮肤 → 导入皮肤」选择 " + str(skin_src))
        return result

    # 确保父目录存在（便携版可能尚未建过 pet_skin / personas）
    info["pet_skin"].mkdir(parents=True, exist_ok=True)
    info["personas"].mkdir(parents=True, exist_ok=True)

    # ---- 皮肤 ----
    if info["mode"] == "portable":
        if skin_target.exists():
            if not skin_target.is_dir():
                raise PetError(f"目标不是目录，无法安装：{skin_target}")
            backup = _backup_skin_dir(skin_target, info["pet_skin"], skin_name)
            result["backups"].append(str(backup))
            print(f"[install] 旧皮肤已备份 → {backup}")
        shutil.copytree(skin_src, skin_target)
        result["skin_installed"] = True
        print(f"[install] 皮肤已安装：{skin_target}")
    else:
        result["needs_ui_import"] = True
        print("[install] 非便携版：不直接写 pet_skin（该模式不自动扫描），请在应用内导入：" + str(skin_src))

    # ---- 人格（原子写 + 旧文件备份） ----
    if persona_target.exists():
        ts = time.strftime("%Y%m%d-%H%M%S")
        backup = persona_target.with_name(f"{persona_target.name}.bak-{ts}")
        shutil.copy2(persona_target, backup)
        result["backups"].append(str(backup))
        print(f"[install] 旧人格已备份 → {backup}")
    tmp = persona_target.with_name(f".{persona_target.name}.tmp")
    tmp.write_bytes(persona_src.read_bytes())
    tmp.replace(persona_target)
    result["persona_installed"] = True
    print(f"[install] 人格已安装：{persona_target}")

    return result


def print_next_steps(info: dict, result: dict, mod_dir: Path, mod_name: str) -> None:
    print("")
    print("========== 接下来在 Hi-DesktopPet 里完成切换 ==========")
    step = 1
    if result["needs_ui_import"]:
        print(f"{step}. 打开 设置 → 皮肤 → 导入皮肤，选择目录：{mod_dir / 'skin'}")
        step += 1
        print(f"{step}. 在皮肤列表里找到「{result['skin_name']}」→ 设为当前")
    else:
        print(f"{step}. 打开 设置 → 皮肤，刷新后应出现「{result['skin_name']}」→ 设为当前")
    step += 1
    print(f"{step}. 打开 设置 → AI → 「人格与聊天」→ 人格下拉选择「{result['persona_name']}」")
    print("   （如人格列表没立刻出现，关掉设置窗口重新打开即可）")
    print("3. 若应用未启动：先启动 Hi-DesktopPet，再按上面步骤操作。")
    print("")
    print("说明：脚本不改数据库、不重启进程；皮肤与人格在设置页生效。")
    print(f"卸载：设置 → 皮肤 移除「{result['skin_name']}」；人格在 设置 → AI → 人格 中删除（自定义人格）。")
    if result["backups"]:
        print("旧版本备份（隐藏文件，不会被宿主扫描）：")
        for b in result["backups"]:
            print(f"  - {b}")


def main() -> int:
    parser = argparse.ArgumentParser(description="把宠物 Mod 安装到 Hi-DesktopPet")
    parser.add_argument("mod_dir", nargs="?", help="宠物 Mod 工作目录（含 pet-mod.json）")
    parser.add_argument("--root", help="便携版应用目录（含 data/appdata），也可用 HIPET_HOME 指定")
    parser.add_argument("--dry-run", action="store_true", help="只打印安装计划，不写文件")
    parser.add_argument("--detect", action="store_true", help="只检测并打印 Hi-DesktopPet 安装位置")
    args = parser.parse_args()

    info = detect_target(args.root)
    if args.detect:
        _print_target(info)
        return 0
    if not args.mod_dir:
        raise PetError("请提供宠物 Mod 目录（或使用 --detect 仅检测应用位置）")

    mod_dir = Path(args.mod_dir).expanduser().resolve()
    if not (mod_dir / "pet-mod.json").is_file():
        raise PetError(f"找不到 pet-mod.json：{mod_dir}")

    # 先做一次构建态校验（发现错误就别往应用目录里放东西）
    from validate_pet import validate_mod

    errors, warnings = validate_mod(mod_dir, check_built=True)
    for w in warnings:
        print(f"[WARN] {w}")
    if errors:
        for e in errors:
            print(f"[ERROR] {e}")
        raise PetError(f"校验未通过（{len(errors)} 个错误），请先修复并重新构建")

    _print_target(info)
    mod = load_mod(mod_dir)
    result = install(mod_dir, info, dry_run=args.dry_run)
    if not args.dry_run:
        print_next_steps(info, result, mod_dir, str(mod.get("name") or result["skin_name"]))
    else:
        print(f"[install] 计划摘要：skin={result['skin_name']} personaId={result['persona_id']} mode={result['mode']}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PetError as err:
        print(f"[install] 错误：{err}", file=sys.stderr)
        sys.exit(1)
