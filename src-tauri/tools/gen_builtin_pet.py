#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
生成 Hi-DesktopPet 内置默认宠物「小星团」的原创序列帧素材。

- 100% 代码绘制，无任何第三方角色 / 商标元素，MIT 随包分发。
- 输出透明 PNG 序列帧：idle/（待机呼吸 + 眨眼，24 帧循环）、click/（点击回应，12 帧）。
- 4x 超采样 + LANCZOS 下采样，保证边缘顺滑。
- 可复现：python src-tauri/tools/gen_builtin_pet.py
"""

from __future__ import annotations

import math
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

# 基准输出尺寸与超采样倍数
SIZE = 256
SS = 4
W = H = SIZE * SS

OUT = Path(__file__).resolve().parent.parent / "resources" / "builtin-pet"

# 配色（原创柔和奶油蓝紫 + 暖星黄）
INK = (74, 88, 132, 255)          # 柔和深蓝紫描边
EYE = (45, 55, 92, 255)           # 眼睛
WHITE = (255, 255, 255, 255)
BODY_TOP = (255, 251, 244, 255)   # 身体顶部奶油白
BODY_BOT = (214, 226, 255, 255)   # 身体底部淡蓝紫
CHEEK = (255, 168, 190, 165)      # 腮红
STAR = (255, 214, 107, 255)       # 星星主体
STAR_SHINE = (255, 244, 194, 255) # 星星高光
STAR_EDGE = (214, 158, 59, 255)   # 星星描边
SHADOW = (150, 172, 224, 110)     # 底部漂浮阴影


def S(v: float) -> int:
    """逻辑像素 → 超采样像素"""
    return int(round(v * SS))


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def vertical_gradient(top: tuple, bottom: tuple, box: tuple[int, int, int, int]) -> Image.Image:
    """在 box 区域生成从 top 到 bottom 的垂直渐变 RGBA 图层（超出 box 全透明）"""
    x0, y0, x1, y1 = box
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    height = max(1, y1 - y0)
    ramp = np.linspace(0.0, 1.0, height, dtype=np.float32)[:, None]
    top_arr = np.array(top[:3], dtype=np.float32)
    bot_arr = np.array(bottom[:3], dtype=np.float32)
    cols = top_arr[None, :] * (1 - ramp) + bot_arr[None, :] * ramp
    alpha = np.full((height, 1), 255, dtype=np.uint8)
    strip = np.concatenate([cols, alpha], axis=1).astype(np.uint8)
    # 生成 (height, width, 4)
    block = np.broadcast_to(strip[:, None, :], (height, x1 - x0, 4)).copy()
    layer.paste(Image.fromarray(block, "RGBA"), (x0, y0))
    return layer


def star_points(cx: float, cy: float, r_out: float, r_in: float, rot: float = -math.pi / 2):
    pts = []
    for i in range(10):
        ang = rot + i * math.pi / 5
        r = r_out if i % 2 == 0 else r_in
        pts.append((S(cx + r * math.cos(ang)), S(cy + r * math.sin(ang))))
    return pts


def draw_character(
    *,
    breathe: float,      # -1..1，呼吸周期
    blink: float,        # 0..1，1 = 完全闭眼
    happy: float,        # 0..1，开心弯眼 + 张嘴
    star_lift: float,    # 星星额外上飘（像素）
    tilt: float,         # 轻微左右摆（度）
    hand_wave: float,    # 小手抬起（0..1）
) -> Image.Image:
    img = Image.new("RGBA", (W, H), (0, 0, 0, 0))

    # 整体呼吸：竖向拉伸 / 横向微收 + 上下浮动
    sy = 1.0 + 0.028 * breathe
    sx = 1.0 - 0.016 * breathe
    bob = -3.0 * breathe

    cx, cy = 128.0, 136.0 + bob

    # 底部漂浮阴影（呼吸时轻微缩放）
    sh_w, sh_h = 54.0 * (1.0 + 0.05 * breathe), 11.0 * (1.0 + 0.08 * breathe)
    shadow = Image.new("RGBA", (W, H), SHADOW[:3] + (0,))
    sd = ImageDraw.Draw(shadow)
    sd.ellipse(
        (S(cx - sh_w), S(210 - sh_h), S(cx + sh_w), S(210 + sh_h)),
        fill=SHADOW,
    )
    shadow = shadow.filter(ImageFilter.GaussianBlur(S(5)))
    img = Image.alpha_composite(img, shadow)

    # ---------- 身体（团子）：用椭圆遮罩 + 垂直渐变 ----------
    body_w, body_h = 74.0 * sx, 68.0 * sy
    body_box = (S(cx - body_w), S(cy - body_h), S(cx + body_w), S(cy + body_h))

    # 先画底部两个小圆脚（身体会盖住上半部分，只露出圆润的下缘）
    feet = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    fd_feet = ImageDraw.Draw(feet)
    lw = S(2.6)
    for fx in (-30.0, 30.0):
        foot_box = (
            S(cx + fx * sx - 17), S(cy + 46 * sy),
            S(cx + fx * sx + 17), S(cy + 76 * sy),
        )
        fd_feet.ellipse(foot_box, fill=BODY_BOT, outline=INK, width=lw)
    img = Image.alpha_composite(img, feet)

    # 身体填充 + 描边（盖住脚的上半，形成自然衔接）
    body = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    body.paste(vertical_gradient(BODY_TOP, BODY_BOT, body_box), (0, 0))
    ImageDraw.Draw(body).ellipse(
        body_box, fill=None, outline=INK, width=lw
    )
    # 用身体椭圆遮罩裁掉溢出到身体外的部分（含描边内侧）
    mask = Image.new("L", (W, H), 0)
    ImageDraw.Draw(mask).ellipse(body_box, fill=255)
    body_clipped = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    body_clipped.paste(body, (0, 0), mask)
    # 边缘再补一遍描边，确保圆润连续
    ImageDraw.Draw(body_clipped).ellipse(
        body_box, outline=INK, width=lw
    )
    img = Image.alpha_composite(img, body_clipped)

    # 顶部白色柔光（低透明度 + 强模糊，避免灰边）
    hl = Image.new("RGBA", (W, H), (255, 255, 255, 0))
    ImageDraw.Draw(hl).ellipse(
        (S(cx - 42 * sx), S(cy - 50 * sy), S(cx - 10 * sx), S(cy - 32 * sy)),
        fill=(255, 255, 255, 150),
    )
    hl = hl.filter(ImageFilter.GaussianBlur(S(6)))
    # 裁进身体范围，绝不溢出轮廓
    hl_clipped = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    hl_clipped.paste(hl, (0, 0), mask)
    img = Image.alpha_composite(img, hl_clipped)

    # ---------- 两只小手 ----------
    hand = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    hd = ImageDraw.Draw(hand)
    for side in (-1, 1):
        hx = cx + side * (78 * sx)
        hy = cy + 12 * sy - hand_wave * (side * 0 + 14)
        r = 13.0
        bb = (S(hx - r), S(hy - r), S(hx + r), S(hy + r))
        hd.ellipse(bb, fill=BODY_BOT, outline=INK, width=S(2.4))
    img = Image.alpha_composite(img, hand)

    # ---------- 头顶星星（随呼吸 + 点击弹跳）----------
    star_cy = cy - 72 * sy - star_lift
    star = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    st = ImageDraw.Draw(star)
    rot = -math.pi / 2 + math.radians(tilt * 0.5)
    pts = star_points(cx, star_cy, 20.0, 9.2, rot)
    st.polygon(pts, fill=STAR, outline=STAR_EDGE, width=S(2.0))
    # 星星小高光
    st.ellipse(
        (S(cx - 7), S(star_cy - 9), S(cx - 1), S(star_cy - 3)),
        fill=STAR_SHINE,
    )
    img = Image.alpha_composite(img, star)

    # ---------- 脸 ----------
    face = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    fd = ImageDraw.Draw(face)
    eye_y = cy - 2 * sy
    eye_dx = 27.0 * sx

    # 腮红（柔化）
    blush = Image.new("RGBA", (W, H), CHEEK[:3] + (0,))
    bd = ImageDraw.Draw(blush)
    for side in (-1, 1):
        ex = cx + side * (eye_dx + 12)
        bd.ellipse((S(ex - 11), S(eye_y + 10), S(ex + 11), S(eye_y + 22)), fill=CHEEK)
    blush = blush.filter(ImageFilter.GaussianBlur(S(3)))
    img = Image.alpha_composite(img, blush)

    # 眼睛：睁眼 / 半眨 / 闭眼笑
    closed = max(blink, happy * 0.85)
    for side in (-1, 1):
        ex = cx + side * eye_dx
        if closed > 0.72:
            # 弯弯的笑眼（^ ^）
            fd.arc(
                (S(ex - 10), S(eye_y - 5), S(ex + 10), S(eye_y + 9)),
                start=200, end=340, fill=EYE, width=S(3.4),
            )
        else:
            eh = lerp(11.5, 2.2, closed)
            ew = 8.0
            fd.ellipse((S(ex - ew), S(eye_y - eh), S(ex + ew), S(eye_y + eh)), fill=EYE)
            if eh > 5:
                # 高光
                fd.ellipse(
                    (S(ex - ew * 0.55), S(eye_y - eh * 0.72), S(ex - ew * 0.05), S(eye_y - eh * 0.18)),
                    fill=WHITE,
                )
                fd.ellipse(
                    (S(ex + ew * 0.25), S(eye_y + eh * 0.2), S(ex + ew * 0.55), S(eye_y + eh * 0.5)),
                    fill=(255, 255, 255, 190),
                )

    # 嘴巴：微笑 / 开心张嘴
    my = eye_y + 17
    if happy > 0.5:
        fd.ellipse((S(cx - 7), S(my - 2), S(cx + 7), S(my + 10)), fill=EYE)
        fd.ellipse((S(cx - 4), S(my + 3), S(cx + 4), S(my + 9)), fill=(255, 158, 178, 255))
    else:
        fd.arc((S(cx - 8), S(my - 6), S(cx + 8), S(my + 6)), start=20, end=160, fill=EYE, width=S(2.6))

    img = Image.alpha_composite(img, face)
    return img.resize((SIZE, SIZE), Image.Resampling.LANCZOS)


def save_frames() -> None:
    # 待机：24 帧 = 2 秒循环（12fps），第 17~18 帧眨眼
    idle_dir = OUT / "idle"
    idle_dir.mkdir(parents=True, exist_ok=True)
    for i in range(24):
        phase = 2 * math.pi * i / 24
        breathe = math.sin(phase)
        blink = 0.0
        if i in (16,):
            blink = 0.6
        elif i in (17,):
            blink = 1.0
        elif i in (18,):
            blink = 0.5
        frame = draw_character(
            breathe=breathe,
            blink=blink,
            happy=0.0,
            star_lift=1.2 * math.sin(phase + 0.6),
            tilt=1.5 * math.sin(phase),
            hand_wave=0.0,
        )
        frame.save(idle_dir / f"{i + 1:02d}.png", optimize=True)

    # 点击回应：12 帧 = 1 秒（12fps），开心眯眼 + 抬手 + 星星弹一下
    click_dir = OUT / "click"
    click_dir.mkdir(parents=True, exist_ok=True)
    for i in range(12):
        t = i / 11
        hop = math.sin(math.pi * t)  # 0 → 1 → 0
        breathe = hop * 0.9
        frame = draw_character(
            breathe=breathe,
            blink=0.0,
            happy=1.0 if 1 <= i <= 9 else 0.4,
            star_lift=10.0 * hop,
            tilt=4.0 * math.sin(2 * math.pi * t),
            hand_wave=hop,
        )
        frame.save(click_dir / f"{i + 1:02d}.png", optimize=True)

    # frames.json：显式声明动作组与帧率（待机为第一组 → 默认循环动作）
    import json
    sidecar = {
        "fps": 12,
        "groups": [
            {"name": "待机", "dir": "idle", "fps": 12},
            {"name": "点击回应", "dir": "click", "fps": 12},
        ],
    }
    (OUT / "frames.json").write_text(
        json.dumps(sidecar, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    print(f"generated builtin pet at {OUT}")


if __name__ == "__main__":
    save_frames()
