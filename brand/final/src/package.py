"""Reelwright final package: lockups, Marketplace thumbnail, icon.ico and the approval board.

Run (after build_hero.py, compose.py and small_icons.py):
    python package.py [lockups] [thumb] [ico] [board]
With no arguments it makes all four.
"""
import math
import os
import re
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import compose as C  # noqa: E402
import geom as G  # noqa: E402

FINAL = os.path.dirname(HERE)
WORK = os.path.join(FINAL, "_work")
FONTS = os.path.normpath(os.path.join(FINAL, "..", "..", "spikes", "s2-motion", "engine", "assets", "fonts"))
FONT_SB = os.path.join(FONTS, "Inter-SemiBold.ttf")
FONT_R = os.path.join(FONTS, "Inter-Regular.ttf")

# Wordmark spacing, tuned by eye (thousandths of an em). Pillow has no GPOS kerning here, so the pairs
# that need it are set by hand.
TRACK = -12
PAIRS = {("R", "e"): -10, ("e", "l"): 2, ("l", "w"): 6, ("w", "r"): -8, ("r", "i"): 2, ("i", "g"): 2,
         ("g", "h"): 2, ("h", "t"): -2}
CAP = 0.727            # Inter cap height, in em
REEL_FRAC = 2 * (G.R_RIM + G.RIM_TUBE) / G.CAM_SCALE     # reel diameter as a fraction of the mark image


def rgb255(h):
    return tuple(int(round(v * 255)) for v in G.hex_rgb(h))


def glyph_xs(text, px, track=TRACK, pairs=PAIRS, font_path=FONT_SB):
    f = ImageFont.truetype(font_path, 1000)
    xs, x = [], 0.0
    for i, ch in enumerate(text):
        xs.append(x * px / 1000.0)
        k = pairs.get((ch, text[i + 1]), 0) if i + 1 < len(text) else 0
        x += f.getlength(ch) + (track + k if i + 1 < len(text) else 0)
    return xs, x * px / 1000.0


def set_text(text, px, top, bottom, font_path=FONT_SB, track=TRACK, pairs=PAIRS, ss=4):
    """Text as an RGBA image with a soft top-to-bottom gradient. Returns (image, baseline_y, width)."""
    f = ImageFont.truetype(font_path, px * ss)
    asc, desc = f.getmetrics()
    xs, width = glyph_xs(text, px * ss, track, pairs, font_path)
    pad = ss * 4
    mask = Image.new("L", (int(width) + 2 * pad, asc + desc + 2 * pad), 0)
    d = ImageDraw.Draw(mask)
    for ch, x in zip(text, xs):
        d.text((pad + int(round(x)), pad), ch, font=f, fill=255)
    mask = mask.resize((mask.width // ss, mask.height // ss), Image.LANCZOS)
    h = mask.height
    base = (pad + asc) / ss
    t = np.clip((np.arange(h) - (base - CAP * px)) / (CAP * px), 0, 1)[:, None, None]
    col = np.array(rgb255(top))[None, None, :] * (1 - t) + np.array(rgb255(bottom))[None, None, :] * t
    arr = np.dstack([np.broadcast_to(col, (h, mask.width, 3)), np.asarray(mask)[..., None]]).astype(np.uint8)
    return Image.fromarray(arr, "RGBA"), base, width / ss, pad / ss


def mark_image(kind, reel_px):
    """The mark scaled so the reel is reel_px across. kind: 'dark' (RGBA with bloom) or 'light' (RGB on #f5f6fa)."""
    size = int(round(reel_px / REEL_FRAC))
    if kind == "dark":
        return C.resize_rgba(Image.open(os.path.join(WORK, "mark-2048.png")), (size, size))
    else:
        p = os.path.join(WORK, "mark-on-light-2048.png")
        if not os.path.exists(p):
            C.make_mark_on_light().save(p)
        im = Image.open(p).convert("RGB")
    return im.resize((size, size), Image.LANCZOS)


def lockup(kind):
    reel, px, gap, padx, H = 300, 156, 58, 96, 460
    if kind == "dark":
        bg, top, bottom = C.DARK_BG, "#ffffff", "#d6e2ff"
    else:
        bg, top, bottom = C.LIGHT_BG, "#0b1840", "#142a6a"
    word, base, tw, tpad = set_text("Reelwright", px, top, bottom)
    W = int(padx + reel + gap + tw + padx)
    im = Image.new("RGB", (W, H), rgb255(bg))
    m = mark_image(kind, reel)
    cx, cy = padx + reel // 2, H // 2
    box = (cx - m.width // 2, cy - m.height // 2)
    if kind == "dark":
        im.paste(m, box, m)
    else:
        im.paste(m, box)
    y_base = cy + CAP * px / 2
    im.paste(word, (int(round(padx + reel + gap - tpad)), int(round(y_base - base))), word)
    im.save(os.path.join(FINAL, "lockup-%s.png" % kind))
    return im


def dither(rgb, seed=7):
    n = np.random.default_rng(seed).random(rgb.shape[:2] + (1,), dtype=np.float32) - 0.5
    return np.clip(rgb + n / 255.0, 0, 1)


def thumbnail():
    W, H = 1600, 900
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    mx, my, reel = 420.0, 450.0, 468.0
    # stage: the films' navy backdrop, pooled behind the mark
    r = np.hypot(xx - (mx + 120), yy - (my - 20)) / (W * 0.66)
    t = np.clip(r, 0, 1) ** 1.2
    bg = C.hx(G.TILE_CENTER)[None, None, :] * (1 - t[..., None]) + C.hx(G.TILE_EDGE)[None, None, :] * t[..., None]
    size = int(round(reel / REEL_FRAC))
    m = C.resize_rgba(Image.open(os.path.join(WORK, "mark-lit-2048.png")), (size, size))
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    ox, oy = int(round(mx - size / 2)), int(round(my - size / 2))
    layer.paste(m, (ox, oy))
    la = np.asarray(layer).astype(np.float32) / 255.0
    rgb, a = la[..., :3], la[..., 3:4]
    k = size / 1024.0
    glow = C.bloom(rgb, a, gain=0.80, k=k)
    comp = 1 - (1 - bg) * (1 - glow)
    comp = rgb * a + comp * (1 - a)
    ga = math.radians(G.GLINT_ANGLE)
    ppu = size / G.CAM_SCALE
    gx, gy = ox + size / 2 + G.R_RIM * math.cos(ga) * ppu, oy + size / 2 - G.R_RIM * math.sin(ga) * ppu
    g = C.glint_mask(xx, yy, gx, gy, k=k)
    comp = comp + (C.GLINT_RGB - comp) * g[..., None]
    im = C.to_img(dither(comp)).convert("RGBA")

    name_px, line_px = 138, 43
    word, base, tw, tpad = set_text("Reelwright", name_px, "#ffffff", "#d6e2ff")
    line, lbase, lw, lpad = set_text("Narrated 4K films, made with AI", line_px, "#c3d0f2", "#aebde6",
                                     font_path=FONT_R, track=4, pairs={})
    tx = 790
    block = CAP * name_px + 52 + CAP * line_px
    y_base = my - block / 2 + CAP * name_px
    im.alpha_composite(word, (int(round(tx - tpad)), int(round(y_base - base))))
    im.alpha_composite(line, (int(round(tx - lpad + 3)), int(round(y_base + 52 + CAP * line_px - lbase))))
    im.convert("RGB").save(os.path.join(FINAL, "marketplace-thumbnail-1600x900.png"))
    return im


def ico():
    tile = Image.open(os.path.join(WORK, "tile-2048.png")).convert("RGBA")
    imgs = {s: Image.open(os.path.join(FINAL, "small", "tile-%d.png" % s)).convert("RGBA")
            for s in (16, 20, 24, 32, 40, 48)}
    for s in (64, 128, 256):
        im = tile.resize((s, s), Image.LANCZOS)
        if s == 64:
            im = im.filter(ImageFilter.UnsharpMask(radius=0.6, percent=60, threshold=0))
        imgs[s] = im
    order = sorted(imgs)
    path = os.path.join(FINAL, "icon.ico")
    imgs[256].save(path, format="ICO", sizes=[(s, s) for s in order],
                   append_images=[imgs[s] for s in order if s != 256])
    # check: every size is present and the small ones are the hand-made artwork, pixel for pixel
    chk = Image.open(path)
    got = sorted(chk.ico.sizes())
    assert got == [(s, s) for s in order], got
    for s in (16, 20, 24, 32, 40, 48):
        fr = chk.ico.getimage((s, s)).convert("RGBA")
        assert np.array_equal(np.asarray(fr), np.asarray(imgs[s])), "size %d differs from small/tile-%d.png" % (s, s)
    print("[ico] sizes", [s for s, _ in got], "small sizes match small/*.png")


# ---------------------------------------------------------------------------------------------
def tokens():
    txt = open(os.path.join(FINAL, "tokens.css"), encoding="utf-8").read()
    return re.findall(r"--rw-([a-z0-9-]+):\s*(#[0-9a-fA-F]{6});", txt)


def board():
    W = 2400
    M = 60
    ink, panel, line, mute, text = (11, 13, 18), (16, 19, 27), (30, 35, 50), (138, 151, 184), (236, 241, 255)
    f_h = ImageFont.truetype(FONT_SB, 46)
    f_c = ImageFont.truetype(FONT_SB, 24)
    f_s = ImageFont.truetype(FONT_R, 20)
    f_t = ImageFont.truetype(FONT_R, 18)
    H = 3700
    im = Image.new("RGBA", (W, H), ink + (255,))
    d = ImageDraw.Draw(im)

    def cap(x, y, s):
        d.text((x, y), s, font=f_c, fill=mute)

    def box(x0, y0, x1, y1, fill=panel, outline=line, r=28):
        d.rounded_rectangle([x0, y0, x1, y1], radius=r, fill=fill, outline=outline, width=2)

    d.text((M, 54), "Reelwright", font=f_h, fill=text)
    d.text((M + f_h.getlength("Reelwright") + 22, 72), "Reel Bloom, final brand package, for approval", font=f_c, fill=mute)

    # ---- row 1: tile, mark on dark, mark on light ---------------------------------------------
    y = 150
    cap(M, y, "App tile (also the Marketplace icon at 512)")
    cap(1060, y, "Mark on dark  #0b0d12")
    cap(1730, y, "Mark on light  #f5f6fa")
    y += 44
    tile = Image.open(os.path.join(WORK, "tile-2048.png")).convert("RGBA").resize((940, 940), Image.LANCZOS)
    im.alpha_composite(tile, (M, y))
    box(1060, y, 1700, y + 940, fill=rgb255(C.DARK_BG))
    md = mark_image("dark", 500)
    im.alpha_composite(md, (1380 - md.width // 2, y + 470 - md.height // 2))
    box(1730, y, W - M, y + 940, fill=rgb255(C.LIGHT_BG), outline=rgb255(C.LIGHT_BG))
    ml = mark_image("light", 500)
    cut = 600
    ml = ml.crop((ml.width // 2 - cut // 2, ml.height // 2 - cut // 2, ml.width // 2 + cut // 2, ml.height // 2 + cut // 2))
    im.paste(ml, (2035 - cut // 2, y + 470 - cut // 2))
    y += 940 + 56

    # ---- row 2: small icons ---------------------------------------------------------------------
    cap(M, y, "Small icons, each drawn for its size: enlarged 8x (every square is one pixel)")
    cap(1790, y, "True size")
    y += 44
    sizes = (48, 40, 32, 24, 20, 16)
    icons = {s: Image.open(os.path.join(FINAL, "small", "tile-%d.png" % s)).convert("RGBA") for s in sizes}
    box(M, y, 1750, y + 500)
    x = M + 30
    for s in sizes:
        big = icons[s].resize((s * 8, s * 8), Image.NEAREST)
        im.alpha_composite(big, (x, y + 36 + (384 - s * 8)))
        d.text((x, y + 36 + 384 + 16), "%d px" % s, font=f_s, fill=mute)
        x += s * 8 + 36
    # true size on a dark and a light taskbar
    for i, (g, lab, tc) in enumerate((((28, 28, 28), "dark taskbar", mute), ((243, 243, 243), "light taskbar", (90, 98, 120)))):
        y0 = y + i * 258
        box(1790, y0, W - M, y0 + 242, fill=g, outline=g if i else line)
        d.text((1816, y0 + 18), lab, font=f_t, fill=tc)
        xx_ = 1830
        for s in sizes:
            im.alpha_composite(icons[s], (xx_, y0 + 116 - s // 2))
            d.text((xx_ + s / 2 - f_t.getlength(str(s)) / 2, y0 + 170), str(s), font=f_t, fill=tc)
            xx_ += s + 44
    y += 500 + 56

    # ---- row 3: lockups ---------------------------------------------------------------------------
    cap(M, y, "Lockups: Inter SemiBold, spacing set by eye, no tagline")
    y += 44
    lw = (W - 2 * M - 40) // 2
    for i, kind in enumerate(("dark", "light")):
        lk = Image.open(os.path.join(FINAL, "lockup-%s.png" % kind)).convert("RGB")
        hh = 400
        x0 = M + i * (lw + 40)
        bgc = rgb255(C.DARK_BG if kind == "dark" else C.LIGHT_BG)
        box(x0, y, x0 + lw, y + hh, fill=bgc, outline=line if kind == "dark" else bgc)
        s = min((lw - 60) / lk.width, (hh - 20) / lk.height)
        lk = lk.resize((int(lk.width * s), int(lk.height * s)), Image.LANCZOS)
        im.paste(lk, (x0 + (lw - lk.width) // 2, y + (hh - lk.height) // 2))
    y += 400 + 56

    # ---- row 4: marketplace thumbnail and palette ---------------------------------------------------
    cap(M, y, "Marketplace thumbnail, 1600 x 900")
    cap(1330, y, "Interface palette, from tokens.css")
    y += 44
    th = Image.open(os.path.join(FINAL, "marketplace-thumbnail-1600x900.png")).convert("RGB").resize((1232, 693), Image.LANCZOS)
    mask = Image.new("L", th.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, th.width - 1, th.height - 1], radius=24, fill=255)
    im.paste(th, (M, y), mask)
    toks = dict(tokens())
    rows = [
        ("Background", ["bg", "surface", "surface-raised", "stage", "border"]),
        ("Text and highlight", ["text", "text-muted", "text-faint", "highlight", "highlight-strong"]),
        ("Accent (the rim)", ["accent-bright", "accent", "accent-deep", "on-accent"]),
        ("Chart (the six openings)", ["chart-1", "chart-2", "chart-3", "chart-4", "chart-5", "chart-6"]),
        ("Status (separate tokens, no red)", ["success", "warning", "error"]),
    ]
    used = set()
    yy_ = y
    for title, names in rows:
        d.text((1330, yy_), title, font=f_t, fill=mute)
        xx_ = 1330
        for n in names:
            hexv = toks[n]
            used.add(n)
            d.rounded_rectangle([xx_, yy_ + 28, xx_ + 152, yy_ + 28 + 52], radius=12, fill=rgb255(hexv), outline=line, width=2)
            d.text((xx_ + 2, yy_ + 86), n, font=f_t, fill=text)
            d.text((xx_ + 2, yy_ + 107), hexv, font=f_t, fill=mute)
            xx_ += 152 + 18
        yy_ += 140
    missing = set(toks) - used
    assert not missing, "tokens not on the board: %s" % sorted(missing)
    y += 693 + 56

    # ---- row 5: the sting, if it has been rendered -------------------------------------------------
    fdir = os.path.join(FINAL, "sting", "frames")
    picks = [0.30, 0.62, 1.05, 1.45, 1.86, 2.75]
    if all(os.path.exists(os.path.join(fdir, "%04d.png" % int(round(t * 60)))) for t in picks):
        cap(M, y, "Sting: the logo builds itself. 2.8 s, 1080p60 (sting/reelwright-sting-1080p60.mp4)")
        y += 44
        cell = (W - 2 * M - 5 * 12) // 6
        for j, t in enumerate(picks):
            fr = Image.open(os.path.join(fdir, "%04d.png" % int(round(t * 60)))).convert("RGB")
            fr = fr.crop((960 - 450, 540 - 450, 960 + 450, 540 + 450)).resize((cell, cell), Image.LANCZOS)
            mk = Image.new("L", fr.size, 0)
            ImageDraw.Draw(mk).rounded_rectangle([0, 0, cell - 1, cell - 1], radius=20, fill=255)
            x0 = M + j * (cell + 12)
            im.paste(fr, (x0, y), mk)
            d.text((x0 + 14, y + cell - 34), "%.2f s" % t, font=f_t, fill=mute)
        y += cell + 60

    im = im.crop((0, 0, W, y))
    im.convert("RGB").save(os.path.join(FINAL, "board.png"))
    print("[board] %dx%d" % im.size)


def main():
    what = sys.argv[1:] or ["lockups", "thumb", "ico", "board"]
    if "lockups" in what:
        lockup("dark")
        lockup("light")
        print("[lockups] done")
    if "thumb" in what:
        thumbnail()
        print("[thumb] done")
    if "ico" in what:
        ico()
    if "board" in what:
        board()


if __name__ == "__main__":
    main()
