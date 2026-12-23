#!/usr/bin/env python3
"""test_petmaker.py — pet-maker 技能的可复用回归测试（仅标准库 + Pillow/numpy）。

用法：
    python -m unittest discover -s skills/pet-maker/tests -v
    python skills/pet-maker/tests/test_petmaker.py

覆盖：配置与宿主探测、模板与脚本无本机硬编码、三种渲染形态端到端构建/校验、
统一入口参数透传与 doctor/selftest。所有测试都在临时目录进行，不改动真实宿主。
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

SKILL_DIR = Path(__file__).resolve().parent.parent
SCRIPTS_DIR = SKILL_DIR / "scripts"
CLI = SKILL_DIR / "petmaker.py"
sys.path.insert(0, str(SCRIPTS_DIR))

from pet_common import DEFAULT_CONFIG, TEMPLATE_DIR, load_config, portable_roots  # noqa: E402
from validate_pet import validate_mod  # noqa: E402


def _make_png(path: Path, size=(640, 360), color=(120, 200, 255, 255)) -> None:
    from PIL import Image, ImageDraw

    path.parent.mkdir(parents=True, exist_ok=True)
    img = Image.new("RGBA", size, (0, 0, 0, 0))
    ImageDraw.Draw(img).ellipse((260, 120, 380, 260), fill=color)
    img.save(path, "PNG")


class ConfigAndPortability(unittest.TestCase):
    def test_default_config_matches_baseline(self):
        self.assertEqual(load_config(), DEFAULT_CONFIG)

    def test_config_override_via_env(self):
        with tempfile.TemporaryDirectory() as td:
            cfg = Path(td) / "custom.json"
            cfg.write_text(
                json.dumps({"host": {"portableRoots": ["~/MyPetHost"]}}, ensure_ascii=False),
                encoding="utf-8",
            )
            old = os.environ.get("PETMAKER_CONFIG")
            os.environ["PETMAKER_CONFIG"] = str(cfg)
            try:
                roots = portable_roots()
                self.assertTrue(any("MyPetHost" in str(r) for r in roots))
            finally:
                if old is None:
                    os.environ.pop("PETMAKER_CONFIG", None)
                else:
                    os.environ["PETMAKER_CONFIG"] = old

    def test_no_local_hardcoded_paths(self):
        """打包后的 skill 不得残留本机绝对路径或个人署名。"""
        forbidden = ("D:/AI/", "D:\\AI\\", "My_mod", "Administrator", "游小侠")
        for path in SKILL_DIR.rglob("*"):
            if not path.is_file() or path.suffix.lower() not in (".py", ".md", ".json", ".txt", ".yaml"):
                continue
            if "tests" in path.relative_to(SKILL_DIR).parts:
                continue  # 测试代码含检测规则字面量，跳过自身
            text = path.read_text(encoding="utf-8", errors="replace")
            for token in forbidden:
                self.assertNotIn(token, text, f"{path.relative_to(SKILL_DIR)} 含本机内容：{token}")

    def test_template_files_present(self):
        for name in ("pet-mod.json", "persona.yaml", "LICENSE", "README.md", "assets/README.md"):
            self.assertTrue((TEMPLATE_DIR / name).is_file(), name)


class PipelineEndToEnd(unittest.TestCase):
    def _cli(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, str(CLI), *args],
            capture_output=True, text=True, encoding="utf-8", cwd=str(SKILL_DIR),
        )

    def test_frames_with_petpack(self):
        with tempfile.TemporaryDirectory() as td:
            mod = Path(td) / "pet"
            r = self._cli("init", str(mod), "--name", "测试猫", "--renderer", "frames")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            data = json.loads((mod / "pet-mod.json").read_text(encoding="utf-8"))
            data["actions"] = [a for a in data["actions"] if a["label"] in ("待机", "点击回应")]
            (mod / "pet-mod.json").write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
            for act in ("idle", "click"):
                for i in (1, 2):
                    _make_png(mod / "assets" / act / f"{i:04d}.png")

            r = self._cli("build", str(mod), "--petpack")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            r = self._cli("validate", str(mod))
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            frames = json.loads((mod / "skin" / "frames.json").read_text(encoding="utf-8"))
            self.assertEqual(len(frames["groups"]), 2)
            self.assertTrue((mod / "persona.yaml").is_file())
            packs = list((mod / "dist").glob("*.petpack"))
            self.assertEqual(len(packs), 1)
            with zipfile.ZipFile(packs[0]) as z:
                self.assertIn("ext.json", z.namelist())
                self.assertIn("frames.json", z.namelist())
                self.assertIn("persona.yaml", z.namelist())

    def test_static(self):
        with tempfile.TemporaryDirectory() as td:
            mod = Path(td) / "static-pet"
            r = self._cli("init", str(mod), "--name", "静态星", "--renderer", "static")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            _make_png(mod / "assets" / "pet.png")
            r = self._cli("build", str(mod))
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            errors, _ = validate_mod(mod)
            self.assertEqual(errors, [])

    def test_video_with_alpha_probe(self):
        with tempfile.TemporaryDirectory() as td:
            mod = Path(td) / "video-pet"
            r = self._cli("init", str(mod), "--name", "视频鱼", "--renderer", "video")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            data = json.loads((mod / "pet-mod.json").read_text(encoding="utf-8"))
            data["actions"] = [{"id": "idle", "label": "待机", "type": "video", "file": "待机.webm", "looping": True, "cue": "idle"}]
            (mod / "pet-mod.json").write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
            # 造一个可解码的最小 WebM（不要求 alpha，仅验证 video 分支与 alpha 探测不崩）
            ffmpeg = __import__("shutil").which("ffmpeg")
            if not ffmpeg:
                self.skipTest("未安装 ffmpeg，跳过 video 分支")
            r = subprocess.run(
                [ffmpeg, "-y", "-v", "error", "-f", "lavfi", "-i", "color=c=blue:s=160x90:d=0.2",
                 "-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p", "-auto-alt-ref", "0",
                 str(mod / "assets" / "待机.webm")],
                capture_output=True, text=True,
            )
            self.assertEqual(r.returncode, 0, r.stderr)
            r = self._cli("build", str(mod))
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            r = self._cli("validate", str(mod))
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertTrue((mod / "skin" / "待机.webm").is_file())

    def test_install_dry_run(self):
        with tempfile.TemporaryDirectory() as td:
            mod, host = Path(td) / "pet", Path(td) / "host"
            (host / "data" / "appdata").mkdir(parents=True)
            self.assertEqual(self._cli("init", str(mod), "--name", "干跑宠").returncode, 0)
            _make_png(mod / "assets" / "idle" / "0001.png")
            _make_png(mod / "assets" / "idle" / "0002.png")
            data = json.loads((mod / "pet-mod.json").read_text(encoding="utf-8"))
            data["actions"] = [a for a in data["actions"] if a["label"] == "待机"]
            (mod / "pet-mod.json").write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")
            self.assertEqual(self._cli("build", str(mod)).returncode, 0)
            r = self._cli("install", str(mod), "--root", str(host), "--dry-run")
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertFalse((host / "pet_skin").exists(), "--dry-run 不应写入宿主")

    def test_doctor_and_selftest(self):
        self.assertEqual(self._cli("doctor").returncode, 0)
        self.assertEqual(self._cli("selftest").returncode, 0)


if __name__ == "__main__":
    unittest.main()
