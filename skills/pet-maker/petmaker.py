#!/usr/bin/env python3
"""petmaker.py — pet-maker 技能的统一调用入口。

所有子命令都等价于直接运行 scripts/ 下对应脚本，参数原样透传，生成产物逐字节一致：

    python petmaker.py <命令> [参数 ...]

命令映射：
    init                       → scripts/init_pet.py
    key / slice / normalize    → scripts/frames_tool.py <同名子命令>
    build                      → scripts/build_pet.py
    validate                   → scripts/validate_pet.py
    install / detect           → scripts/install_pet.py
    doctor                     → 环境与依赖自检
    selftest                   → 端到端冒烟自测（临时目录，不改动真实宿主）

示例：
    python petmaker.py init PetMods/my-pet --name "泡泡猫" --renderer frames
    python petmaker.py key raw/idle assets/idle --key auto --size 640x360
    python petmaker.py build PetMods/my-pet --petpack
    python petmaker.py validate PetMods/my-pet
    python petmaker.py install PetMods/my-pet --dry-run
    python petmaker.py doctor
"""

from __future__ import annotations

import argparse
import runpy
import shutil
import sys
import tempfile
from pathlib import Path

SKILL_DIR = Path(__file__).resolve().parent
SCRIPTS_DIR = SKILL_DIR / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

from pet_common import PetError, TEMPLATE_DIR, load_config  # noqa: E402

SCRIPT_MAP = {
    "init": "init_pet.py",
    "build": "build_pet.py",
    "validate": "validate_pet.py",
    "install": "install_pet.py",
    "detect": "install_pet.py",
}
FRAME_SUBCOMMANDS = ("key", "slice", "normalize")


def _forward(script_name: str, argv: list[str]) -> int:
    """以 __main__ 方式运行目标脚本，参数完全透传，保证行为与独立调用一致。"""
    script = SCRIPTS_DIR / script_name
    if not script.is_file():
        raise PetError(f"找不到脚本：{script}")
    old_argv = sys.argv
    sys.argv = [str(script), *argv]
    try:
        runpy.run_path(str(script), run_name="__main__")
    except SystemExit as exc:
        return int(exc.code) if isinstance(exc.code, int) else (0 if exc.code is None else 1)
    finally:
        sys.argv = old_argv
    return 0


def cmd_doctor(argv: list[str]) -> int:
    print("[doctor] pet-maker 环境与依赖自检")
    print(f"  Python : {sys.version.split()[0]}")
    ok = True

    for mod in ("PIL", "numpy", "yaml"):
        try:
            m = __import__(mod)
            ver = getattr(m, "__version__", "ok")
            print(f"  {mod:<7}: {ver}")
        except ImportError:
            required = mod in ("PIL", "numpy")
            print(f"  {mod:<7}: 缺失{'' if required else '（可选，仅影响 YAML 语法校验）'}")
            if required:
                ok = False

    ffmpeg = shutil.which("ffmpeg")
    print(f"  ffmpeg : {ffmpeg or '缺失（可选，仅 video 形态需要）'}")

    tpl_ok = (TEMPLATE_DIR / "pet-mod.json").is_file() and (TEMPLATE_DIR / "LICENSE").is_file()
    print(f"  模板   : {'OK' if tpl_ok else '缺失'} → {TEMPLATE_DIR}")
    ok = ok and tpl_ok

    cfg = load_config()
    print(f"  配置   : {cfg.get('host', {}).get('appdataDirName')} / portableRoots={len(cfg.get('host', {}).get('portableRoots') or [])}")
    try:
        from install_pet import detect_target

        info = detect_target(None)
        print(f"  宿主   : [{info['mode']}] {info['root'] or info['appdata']}")
    except PetError as err:
        print(f"  宿主   : 未检测到（安装时用 --root 或 HIPET_HOME 指定）：{err}")

    if ok:
        print("[doctor] 核心依赖齐全，可以制作宠物 Mod。")
    else:
        print("[doctor] 存在必需依赖缺失，请先执行 python -m pip install -r requirements.txt", file=sys.stderr)
    return 0 if ok else 1


def cmd_selftest(argv: list[str]) -> int:
    """端到端冒烟自测：init → 造帧 → build → validate → install --dry-run。"""
    import json
    import subprocess

    from PIL import Image, ImageDraw

    print("[selftest] 开始端到端冒烟自测（临时目录，不改动真实宿主）")
    with tempfile.TemporaryDirectory(prefix="petmaker-selftest-") as td:
        root = Path(td)
        mod_dir = root / "smoke-pet"
        fake_host = root / "fake-portable"
        (fake_host / "data" / "appdata").mkdir(parents=True)

        def call(*args: str) -> None:
            r = subprocess.run(
                [sys.executable, str(Path(__file__).resolve()), *args],
                capture_output=True, text=True, encoding="utf-8",
            )
            if r.returncode != 0:
                raise PetError(f"步骤失败：{' '.join(args)}\n{r.stdout}\n{r.stderr}")

        call("init", str(mod_dir), "--name", "冒烟小宠", "--renderer", "frames")
        mod = json.loads((mod_dir / "pet-mod.json").read_text(encoding="utf-8"))
        mod["actions"] = [a for a in mod["actions"] if a["label"] in ("待机", "点击回应")]
        (mod_dir / "pet-mod.json").write_text(json.dumps(mod, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        for act in ("idle", "click"):
            d = mod_dir / "assets" / act
            d.mkdir(parents=True, exist_ok=True)
            for i in (1, 2):
                img = Image.new("RGBA", (640, 360), (0, 0, 0, 0))
                ImageDraw.Draw(img).ellipse((260 + i * 4, 120, 380 + i * 4, 260), fill=(120, 200, 255, 255))
                img.save(d / f"{i:04d}.png")
        call("build", str(mod_dir), "--petpack")
        call("validate", str(mod_dir))
        call("install", str(mod_dir), "--root", str(fake_host), "--dry-run")
        assert (mod_dir / "skin" / "frames.json").is_file()
        assert (mod_dir / "persona.yaml").is_file()
        assert any((mod_dir / "dist").glob("*.petpack"))
    print("[selftest] 通过：init / build / validate / install --dry-run 全部正常。")
    return 0


HELP = """pet-maker 统一入口：python petmaker.py <命令> [参数 ...]

可用命令：
  init                初始化 Mod 目录（透传 init_pet.py 参数）
  key                 纯色背景抠像（透传 frames_tool.py key）
  slice               切网格图（透传 frames_tool.py slice）
  normalize           统一帧画布（透传 frames_tool.py normalize）
  build               构建 skin/ 与 persona.yaml（透传 build_pet.py，支持 --petpack）
  validate            校验 Mod（透传 validate_pet.py）
  install             安装到 Hi-DesktopPet（透传 install_pet.py）
  detect              仅检测宿主安装位置（透传 install_pet.py --detect）
  doctor              环境与依赖自检
  selftest            端到端冒烟自测

各命令支持 --help 查看详细参数，例如：python petmaker.py build --help
"""


def main() -> int:
    parser = argparse.ArgumentParser(
        prog="petmaker.py",
        description="pet-maker 统一调用入口（详见同目录 README.md）",
        formatter_class=argparse.RawDescriptionHelpFormatter,
        epilog=HELP,
    )
    parser.add_argument("cmd", help="子命令")
    parser.add_argument("rest", nargs=argparse.REMAINDER, help="透传给子脚本的参数")
    args = parser.parse_args()
    cmd, rest = args.cmd, list(args.rest)
    if rest and rest[0] == "--":
        rest = rest[1:]

    if cmd == "doctor":
        return cmd_doctor(rest)
    if cmd == "selftest":
        return cmd_selftest(rest)
    if cmd == "detect":
        return _forward(SCRIPT_MAP["detect"], ["--detect", *rest])
    if cmd in SCRIPT_MAP:
        return _forward(SCRIPT_MAP[cmd], rest)
    if cmd in FRAME_SUBCOMMANDS:
        return _forward("frames_tool.py", [cmd, *rest])
    if cmd in ("-h", "--help", "help"):
        print(HELP)
        return 0
    raise PetError(f"未知命令：{cmd}\n{HELP}")


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PetError as err:
        print(f"[petmaker] 错误：{err}", file=sys.stderr)
        sys.exit(1)
