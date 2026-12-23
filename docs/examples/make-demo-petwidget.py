#!/usr/bin/env python3
"""生成一个示例 .petwidget 包（用于导入自测）

用法：
    python docs/examples/make-demo-petwidget.py 输出路径.petwidget

包内容严格按 docs/11-WIDGET-PLATFORM.md §10：

    widget.json      清单（声明视图，不含任何脚本）
    thumbnail.png    256×160，库卡片的缩略图

数据源用 GitHub 的公开接口（不需要 key），字段取「仓库数 / 关注者」。
写成脚本而不是直接提交二进制包：包体是 zip，二进制进 git 既看不出改了什么，
也没法在代码评审里检查清单内容。
"""

import json
import struct
import sys
import zipfile
import zlib

W, H = 256, 160

MANIFEST = {
    "schema": 1,
    "id": "com.example.github-user",
    "name": "GitHub 用户",
    "version": "1.0.0",
    "author": "开发小助手",
    "description": "显示某个 GitHub 用户的仓库数与关注者",
    "size": {"w": 240, "h": 104},
    "fit": "scale",
    "refresh": 600,
    "data": [
        {
            "id": "user",
            "url": "https://api.github.com/users/{{user}}",
            "hosts": ["api.github.com"],
            "params": {
                "user": {"type": "string", "label": "用户名", "default": "tauri-apps"}
            },
            "pick": {
                "repos": "public_repos",
                "followers": "followers",
                "login": "login",
            },
        }
    ],
    "view": {
        "type": "fields",
        "title": "@{{login}}",
        "fields": [
            {"label": "仓库", "value": "{{repos}}", "align": "right"},
            {"label": "关注者", "value": "{{followers}}", "align": "right"},
        ],
    },
}


def png_gradient(width: int, height: int) -> bytes:
    """一张 256×160 的深色渐变图（不引第三方库，避免为了示例装 Pillow）"""

    def chunk(tag: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    raw = bytearray()
    for y in range(height):
        raw.append(0)  # 每行的 filter 字节
        for x in range(width):
            # 左上到右下的对角渐变，深浅对比足够看出「这是一张图」
            t = (x / width + y / height) / 2
            raw += bytes(
                (
                    int(20 + 30 * t),
                    int(40 + 60 * t),
                    int(70 + 120 * t),
                )
            )
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(bytes(raw), 9))
        + chunk(b"IEND", b"")
    )


def main() -> int:
    out = sys.argv[1] if len(sys.argv) > 1 else "demo.petwidget"
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("widget.json", json.dumps(MANIFEST, ensure_ascii=False, indent=2))
        zf.writestr("thumbnail.png", png_gradient(W, H))
    print(f"已生成 {out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
