#!/usr/bin/env python3
"""frames_tool.py — 序列帧素材处理工具（抠像 / 切网格图 / 统一画布）。

子命令：
  key      把纯色背景（绿幕/洋红）抠成透明 PNG（从边框连通域泛洪，不伤人像内部同色细节）
  slice    把一张 N×M 网格图切成单帧，可顺带抠像并统一画布
  normalize 把一组帧统一成相同画布尺寸（缺的补透明边，按底部/居中锚定）

示例：
  python frames_tool.py key raw/idle assets/idle --key auto --tol 42
  python frames_tool.py slice sheet.png assets/click --cols 4 --rows 2 --key "#00FF00" --size 640x360
  python frames_tool.py normalize raw/idle --out assets/idle --size 640x360 --anchor bottom --key auto
"""

from __future__ import annotations

import argparse
import sys
from collections import deque
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from pet_common import (  # noqa: E402
    FRAME_EXTS,
    PetError,
    list_images,
    require_pillow,
)


def parse_hex(color: str) -> tuple[int, int, int]:
    text = color.strip().lstrip("#")
    if len(text) == 3:
        text = "".join(ch * 2 for ch in text)
    if len(text) != 6:
        raise PetError(f"颜色格式应为 #RRGGBB 或 #RGB：{color}")
    try:
        return tuple(int(text[i : i + 2], 16) for i in (0, 2, 4))  # type: ignore[return-value]
    except ValueError as exc:
        raise PetError(f"颜色格式应为 #RRGGBB：{color}") from exc


def parse_size(size: str | None) -> tuple[int, int] | None:
    if not size:
        return None
    m = size.lower().replace("*.", "").split("x")
    if len(m) != 2 or not all(p.strip().isdigit() for p in m):
        raise PetError(f"尺寸格式应为 WxH，例如 640x360：{size}")
    w, h = int(m[0]), int(m[1])
    if not (16 <= w <= 4096 and 16 <= h <= 4096):
        raise PetError(f"尺寸超出范围（16–4096）：{size}")
    return w, h


def estimate_key(img_rgb) -> tuple[int, int, int]:
    """取四角小块的 RGB 中位数作为背景色估计。"""
    import numpy as np

    arr = np.asarray(img_rgb).astype(np.int16)
    h, w, _ = arr.shape
    k = max(2, min(8, h, w))
    patches = [arr[:k, :k], arr[:k, -k:], arr[-k:, :k], arr[-k:, -k:]]
    samples = np.concatenate([p.reshape(-1, 3) for p in patches])
    med = np.median(samples, axis=0)
    return int(round(med[0])), int(round(med[1])), int(round(med[2]))


def key_image(img, key_spec: str, tol: float = 42.0, soft: float = 18.0, despill: bool = True):
    """返回 RGBA 图像。key_spec = 'auto' 或 '#RRGGBB'。"""
    import numpy as np

    Image = require_pillow()
    rgb = img.convert("RGB")
    key_rgb = estimate_key(rgb) if key_spec == "auto" else parse_hex(key_spec)
    arr = np.asarray(rgb).astype(np.float32)
    h, w, _ = arr.shape
    key = np.array(key_rgb, dtype=np.float32)
    dist = np.sqrt(((arr - key) ** 2).sum(axis=2))
    high = tol + soft
    cand = dist <= high

    visited = np.zeros((h, w), dtype=bool)
    alpha = np.full((h, w), 255, dtype=np.uint8)
    dq: deque[tuple[int, int]] = deque()

    def push(y: int, x: int) -> None:
        if cand[y, x] and not visited[y, x]:
            visited[y, x] = True
            dq.append((y, x))

    for x in range(w):
        push(0, x)
        push(h - 1, x)
    for y in range(h):
        push(y, 0)
        push(y, w - 1)

    while dq:
        y, x = dq.popleft()
        d = dist[y, x]
        if d <= tol:
            alpha[y, x] = 0
        else:
            alpha[y, x] = max(1, min(254, int(round(255.0 * (d - tol) / max(1.0, soft)))))
        if y > 0:
            push(y - 1, x)
        if y + 1 < h:
            push(y + 1, x)
        if x > 0:
            push(y, x - 1)
        if x + 1 < w:
            push(y, x + 1)

    out = np.dstack([np.asarray(rgb, dtype=np.uint8), alpha])

    if despill:
        # 边缘半透明像素去掉背景色溢出（以 key 的主通道为准，限制到其余两通道的最大值）
        ki = int(np.argmax(key))
        others = [c for c in range(3) if c != ki]
        ch = [out[..., c].astype(np.int16) for c in range(3)]
        limit = np.maximum(ch[others[0]], ch[others[1]])
        edge = (alpha > 0) & (alpha < 255)
        spill = edge & (ch[ki] > limit) & (key[ki] > 60)
        ch[ki] = np.where(spill, limit, ch[ki])
        for c in range(3):
            out[..., c] = np.clip(ch[c], 0, 255).astype(np.uint8)

    return Image.fromarray(out, mode="RGBA")


def fit_canvas(img, size: tuple[int, int], anchor: str = "bottom"):
    """等比缩放并放进 size 画布，透明补边。"""
    Image = require_pillow()
    img = img.convert("RGBA")
    canvas_w, canvas_h = size
    w, h = img.size
    scale = min(canvas_w / w, canvas_h / h)
    new_w = max(1, int(round(w * scale)))
    new_h = max(1, int(round(h * scale)))
    resized = img.resize((new_w, new_h), Image.LANCZOS)
    canvas = Image.new("RGBA", (canvas_w, canvas_h), (0, 0, 0, 0))
    x = (canvas_w - new_w) // 2
    y = canvas_h - new_h if anchor == "bottom" else (canvas_h - new_h) // 2
    canvas.alpha_composite(resized, (x, y))
    return canvas


def _load_rgb(path: Path):
    Image = require_pillow()
    img = Image.open(path)
    img.load()
    return img


def cmd_key(args) -> int:
    Image = require_pillow()
    src = Path(args.input)
    dst = Path(args.output)
    files: list[Path]
    if src.is_dir():
        files = list_images(src)
        if not files:
            raise PetError(f"输入目录没有图片：{src}")
        dst.mkdir(parents=True, exist_ok=True)
        targets = [dst / (p.stem + ".png") for p in files]
    else:
        if not src.is_file():
            raise PetError(f"输入文件不存在：{src}")
        files = [src]
        if dst.suffix.lower() == ".png":
            dst.parent.mkdir(parents=True, exist_ok=True)
            targets = [dst]
        else:
            dst.mkdir(parents=True, exist_ok=True)
            targets = [dst / (src.stem + ".png")]

    tol = float(args.tol)
    soft = float(args.soft)
    if tol <= 0 or soft < 0:
        raise PetError("--tol 必须 > 0，--soft 必须 >= 0")
    size = parse_size(args.size)

    for path, target in zip(files, targets):
        img = _load_rgb(path)
        if args.key.lower() == "auto" and img.mode == "RGBA":
            # 已经带透明通道的图仍按 RGB 估背景；若四角本身就是透明则跳过抠像
            import numpy as np

            a = np.asarray(img)[..., 3]
            corners = [a[0, 0], a[0, -1], a[-1, 0], a[-1, -1]]
            if sum(int(c) for c in corners) < 4 * 16:
                out = img.copy()
            else:
                out = key_image(img, args.key, tol, soft, not args.no_despill)
        else:
            out = key_image(img, args.key, tol, soft, not args.no_despill)
        if size:
            out = fit_canvas(out, size, args.anchor)
        out.save(target, "PNG")
        print(f"[key] {path.name} → {target}")
    print(f"[key] 完成 {len(files)} 张")
    return 0


def cmd_slice(args) -> int:
    Image = require_pillow()
    sheet_path = Path(args.sheet)
    if not sheet_path.is_file():
        raise PetError(f"网格图不存在：{sheet_path}")
    if args.cols < 1 or args.rows < 1:
        raise PetError("--cols 与 --rows 必须 >= 1")
    img = _load_rgb(sheet_path)
    w, h = img.size
    cell_w = w // args.cols
    cell_h = h // args.rows
    if cell_w <= 0 or cell_h <= 0:
        raise PetError(f"网格参数不合法：{w}×{h} 切不出 {args.cols}×{args.rows} 的格子")

    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    size = parse_size(args.size)
    total = args.cols * args.rows
    index = 0
    for r in range(args.rows):
        for c in range(args.cols):
            if args.major == "col":
                # 列优先：索引 = c*rows + r
                r2, c2 = index % args.rows, index // args.rows
            else:
                r2, c2 = r, c
            cell = img.crop((c2 * cell_w, r2 * cell_h, (c2 + 1) * cell_w, (r2 + 1) * cell_h))
            if args.key:
                cell = key_image(cell, args.key, float(args.tol), float(args.soft), True)
            else:
                cell = cell.convert("RGBA")
            if size:
                cell = fit_canvas(cell, size, args.anchor)
            if args.skip_empty:
                import numpy as np

                if np.asarray(cell)[..., 3].max() <= 8:
                    index += 1
                    continue
            target = out_dir / f"{args.prefix}{index:04d}.png"
            cell.save(target, "PNG")
            index += 1
    if index == 0:
        raise PetError("切完没有任何有效帧（检查 --cols/--rows 或 --skip-empty）")
    print(f"[slice] {sheet_path.name} {args.cols}×{args.rows} → {out_dir}（{index} 帧）")
    return 0


def cmd_normalize(args) -> int:
    src = Path(args.input)
    files = list_images(src)
    if not files:
        raise PetError(f"输入目录没有图片：{src}")
    if args.in_place:
        out_dir = src
    elif args.out:
        out_dir = Path(args.out)
        out_dir.mkdir(parents=True, exist_ok=True)
        if out_dir.resolve() == src.resolve():
            raise PetError("--out 不能用同一目录；想原地覆盖请加 --in-place")
    else:
        raise PetError("请指定 --out <输出目录>，或加 --in-place 原地覆盖")
    size = parse_size(args.size)
    if not size:
        raise PetError("normalize 需要 --size WxH（例如 640x360）")

    temp_dir = out_dir / ".normalize-tmp"
    temp_dir.mkdir(parents=True, exist_ok=True)
    outputs: list[tuple[Path, Path]] = []
    try:
        for idx, path in enumerate(files, start=1):
            img = _load_rgb(path)
            if args.key:
                img = key_image(img, args.key, float(args.tol), float(args.soft), True)
            img = fit_canvas(img, size, args.anchor)
            target_name = f"{args.prefix}{idx:04d}.png"
            tmp_path = temp_dir / target_name
            img.save(tmp_path, "PNG")
            outputs.append((tmp_path, out_dir / target_name))
        if args.in_place:
            # 原地覆盖时先清掉旧图（否则旧的第 N+1 帧会残留）
            for path in files:
                if path.suffix.lower() in FRAME_EXTS:
                    path.unlink()
        for tmp_path, final in outputs:
            if final.exists():
                final.unlink()
            tmp_path.replace(final)
    finally:
        try:
            for leftover in temp_dir.iterdir():
                leftover.unlink()
            temp_dir.rmdir()
        except Exception:
            pass
    print(f"[normalize] {len(outputs)} 帧 → {out_dir}（{size[0]}×{size[1]}, anchor={args.anchor}）")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="宠物序列帧处理工具（抠像 / 切网格 / 统一画布）")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_key = sub.add_parser("key", help="纯色背景抠成透明 PNG")
    p_key.add_argument("input", help="图片文件或目录")
    p_key.add_argument("output", help="输出目录（或 .png 文件）")
    p_key.add_argument("--key", default="auto", help="背景色 #RRGGBB，或 auto 从四角估计（默认 auto）")
    p_key.add_argument("--tol", default=42, type=float, help="主容差（默认 42）")
    p_key.add_argument("--soft", default=18, type=float, help="边缘半透明过渡带（默认 18）")
    p_key.add_argument("--size", help="可选：抠完统一画布，如 640x360")
    p_key.add_argument("--anchor", choices=("bottom", "center"), default="bottom")
    p_key.add_argument("--no-despill", action="store_true", help="关闭去溢色")
    p_key.set_defaults(func=cmd_key)

    p_slice = sub.add_parser("slice", help="切网格图为单帧")
    p_slice.add_argument("sheet", help="网格图路径")
    p_slice.add_argument("out", help="输出目录")
    p_slice.add_argument("--cols", type=int, required=True)
    p_slice.add_argument("--rows", type=int, required=True)
    p_slice.add_argument("--prefix", default="frame_")
    p_slice.add_argument("--major", choices=("row", "col"), default="row")
    p_slice.add_argument("--key", default="", help="可选：顺带抠像（#RRGGBB 或 auto）")
    p_slice.add_argument("--tol", default=42, type=float)
    p_slice.add_argument("--soft", default=18, type=float)
    p_slice.add_argument("--size", help="可选：统一画布，如 640x360")
    p_slice.add_argument("--anchor", choices=("bottom", "center"), default="bottom")
    p_slice.add_argument("--skip-empty", action="store_true", help="跳过全透明格子（不影响帧序号计数）")
    p_slice.set_defaults(func=cmd_slice)

    p_norm = sub.add_parser("normalize", help="统一帧尺寸")
    p_norm.add_argument("input", help="图片目录")
    p_norm.add_argument("--out", help="输出目录（与输入不同目录）")
    p_norm.add_argument("--in-place", action="store_true", help="原地覆盖输入目录")
    p_norm.add_argument("--size", required=True, help="画布尺寸 WxH，例如 640x360")
    p_norm.add_argument("--anchor", choices=("bottom", "center"), default="bottom")
    p_norm.add_argument("--key", default="", help="可选：顺带抠像（#RRGGBB 或 auto）")
    p_norm.add_argument("--tol", default=42, type=float)
    p_norm.add_argument("--soft", default=18, type=float)
    p_norm.add_argument("--prefix", default="frame_")
    p_norm.set_defaults(func=cmd_normalize)

    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except PetError as err:
        print(f"[frames_tool] 错误：{err}", file=sys.stderr)
        sys.exit(1)
