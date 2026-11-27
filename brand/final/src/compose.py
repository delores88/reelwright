"""Reelwright final statics from the hero render: tile, mark, mark on light, Marketplace icon.

Run:  python compose.py
In:   ../_work/mark-lit-2048.png (from build_hero.py)
Out:  ../tile-1024.png, tile-512.png, tile-256.png, mark-1024.png, mark-on-light-1024.png,
      marketplace-icon-512.png
Everything is composited at 2048 px and reduced, so edges are clean at 1024.
"""
import math
import os
import sys

import numpy as np
from PIL import Image, ImageDraw
from scipy.ndimage import gaussian_filter

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import geom as G  # noqa: E402

FINAL = os.path.dirname(HERE)
WORK = os.path.join(FINAL, "_work")
S = 2048
K = S / 1024.0                       # pixel sizes below are quoted at 1024
PPU = S / G.CAM_SCALE                # pixels per geometry unit
TILE_RADIUS = 224                    # at 1024 (112 at 512)
LIGHT_BG = "#f5f6fa"
DARK_BG = "#0b0d12"
GLINT_RGB = np.array([1.0, 0.97, 0.88], dtype=np.float32)


def hx(h):
    return np.array(G.hex_rgb(h), dtype=np.float32)


def grid(s=S):
    yy, xx = np.mgrid[0:s, 0:s].astype(np.float32)
    return xx, yy


def load_mark(name="mark-lit-2048.png"):
    m = np.asarray(Image.open(os.path.join(WORK, name)).convert("RGBA")).astype(np.float32) / 255.0
    return m[..., :3], m[..., 3:4]


def stage(xx, yy, s=S, cx=0.5, cy=0.47, reach=0.72):
    """The films' navy backdrop: a soft radial pool of light."""
    r = np.hypot(xx / (s - 1) - cx, yy / (s - 1) - cy) / reach
    t = np.clip(r, 0, 1) ** 1.25
    return hx(G.TILE_CENTER)[None, None, :] * (1 - t[..., None]) + hx(G.TILE_EDGE)[None, None, :] * t[..., None]


def blur(img, sigma):
    """Gaussian blur; wide ones are done on a reduced copy (the result is smooth anyway)."""
    f = int(sigma // 6)
    if f < 2:
        return gaussian_filter(img, sigma=(sigma, sigma, 0) if img.ndim == 3 else sigma)
    h, w = img.shape[:2]
    hh, ww = (h // f) * f, (w // f) * f
    pad = [(0, (f - h % f) % f), (0, (f - w % f) % f)] + ([(0, 0)] if img.ndim == 3 else [])
    p = np.pad(img, pad, mode="edge")
    ph, pw = p.shape[0] // f, p.shape[1] // f
    small = p.reshape((ph, f, pw, f) + p.shape[2:]).mean(axis=(1, 3))
    small = gaussian_filter(small, sigma=(sigma / f, sigma / f, 0) if img.ndim == 3 else sigma / f)
    chans = [small] if img.ndim == 2 else [small[..., c] for c in range(small.shape[2])]
    out = [np.asarray(Image.fromarray(c.astype(np.float32), "F").resize((pw * f, ph * f), Image.BICUBIC))[:h, :w]
           for c in chans]
    return out[0] if img.ndim == 2 else np.dstack(out)


def bloom(rgb, a, gain=0.78, k=K, weights=((7, 0.55), (22, 0.48), (60, 0.40), (130, 0.20))):
    """Neon bloom from the mark's own light. Tighter than the concept tile: the widest wash is halved."""
    pre = (rgb * a) ** 1.35
    glow = np.zeros_like(pre)
    for rad, w in weights:
        glow += w * blur(pre, rad * k)
    return np.clip(glow * gain, 0, 1)


def glint_mask(xx, yy, gx, gy, size=1.0, k=K, spin=0.0):
    """One crisp four-point glint: a small hot core, a faint halo and two tapered needles."""
    dx, dy = xx - gx, yy - gy
    if spin:
        c, s_ = math.cos(spin), math.sin(spin)
        dx, dy = dx * c + dy * s_, -dx * s_ + dy * c
    core = np.exp(-(dx ** 2 + dy ** 2) / (2 * (5.6 * k * size) ** 2))
    halo = np.exp(-(dx ** 2 + dy ** 2) / (2 * (22.0 * k * size) ** 2)) * 0.24
    out = core + halo
    for along, across, length in ((dx, dy, 118.0), (dy, dx, 132.0)):
        ln = length * k * size
        u = np.clip(1 - np.abs(along) / ln, 0, 1)
        th = (0.55 + 2.0 * u ** 1.6) * k * max(size, 0.35)
        out += 0.95 * np.exp(-across ** 2 / (2 * th ** 2)) * u ** 1.5
    return np.clip(out, 0, 1)


def glint_xy(s=S):
    a = math.radians(G.GLINT_ANGLE)
    ppu = s / G.CAM_SCALE
    return s / 2 + G.R_RIM * math.cos(a) * ppu, s / 2 - G.R_RIM * math.sin(a) * ppu


def rrect_mask(s, radius, inset=0, outline=0):
    big = Image.new("L", (s * 2, s * 2), 0)
    d = ImageDraw.Draw(big)
    box = [inset * 2, inset * 2, s * 2 - 1 - inset * 2, s * 2 - 1 - inset * 2]
    if outline:
        d.rounded_rectangle(box, radius=radius * 2 - inset * 2, outline=255, width=outline * 2)
    else:
        d.rounded_rectangle(box, radius=radius * 2, fill=255)
    return np.asarray(big.resize((s, s), Image.LANCZOS)).astype(np.float32) / 255.0


def resize_rgba(im, size):
    """Reduce an RGBA image. Pillow premultiplies RGBA itself when it resamples, so this must be given
    straight (not premultiplied) colour; premultiplying first would brighten every soft edge."""
    return im.convert("RGBA").resize(size, Image.LANCZOS)


def to_img(rgb, a=None):
    if a is None:
        return Image.fromarray((np.clip(rgb, 0, 1) * 255 + 0.5).astype(np.uint8), "RGB")
    out = np.dstack([np.clip(rgb, 0, 1), np.clip(a, 0, 1)])
    return Image.fromarray((out * 255 + 0.5).astype(np.uint8), "RGBA")


def make_tile():
    xx, yy = grid()
    rgb, a = load_mark()
    bg = stage(xx, yy)
    glow = bloom(rgb, a)
    comp = 1 - (1 - bg) * (1 - glow)
    comp = rgb * a + comp * (1 - a)
    gx, gy = glint_xy()
    g = glint_mask(xx, yy, gx, gy)
    comp = comp + (GLINT_RGB - comp) * g[..., None]
    mask = rrect_mask(S, int(TILE_RADIUS * K))
    edge = rrect_mask(S, int(TILE_RADIUS * K), inset=int(1 * K), outline=int(2.5 * K))
    edge = edge * (1 - yy / (S - 1)) ** 1.6 * 0.22
    comp = comp + (np.array([0.55, 0.75, 1.0], dtype=np.float32) - comp) * edge[..., None]
    return to_img(comp, mask)


def make_mark():
    """Mark alone, transparent. The bloom and glint are carried as partly transparent light."""
    xx, yy = grid()
    rgb, a = load_mark()
    glow = bloom(rgb, a, gain=0.70, weights=((7, 0.55), (22, 0.48), (60, 0.34)))
    ga = glow.max(axis=2, keepdims=True)
    pm = rgb * a + glow * (1 - a)                    # premultiplied
    al = a + (1 - a) * ga
    gx, gy = glint_xy()
    g = glint_mask(xx, yy, gx, gy)[..., None]
    pm = pm * (1 - g) + GLINT_RGB * g
    al = al * (1 - g) + g
    out = np.where(al > 1e-4, pm / np.maximum(al, 1e-4), 0)
    return to_img(out, al[..., 0])


def make_mark_on_light():
    """On a light page the neon has nothing dark to glow against, so: no bloom, a navy keyline just
    outside the rim so the cyan tube keeps its edge, a slightly deeper rim, and a soft blue-navy shadow."""
    xx, yy = grid()
    rgb, a = load_mark()
    bg = np.broadcast_to(hx(LIGHT_BG), (S, S, 3)).copy()
    cx = cy = S / 2
    r = np.hypot(xx - cx, yy - cy)
    key_r = (G.R_RIM + G.RIM_TUBE + 0.026) * PPU
    key = np.clip(key_r - r + 0.5, 0, 1)[..., None]
    # shadow: the keyline disc, blurred and dropped
    sh = np.clip(key_r - np.hypot(xx - cx, yy - cy - 26 * K) + 0.5, 0, 1)
    sh = blur(sh, 30 * K) * 0.30 + blur(sh, 9 * K) * 0.14
    comp = bg * (1 - sh[..., None]) + hx("#16307a") * sh[..., None]
    # keyline disc, shaded like the reel body
    t = np.clip(0.5 + 0.5 * ((xx - cx) + (yy - cy)) / (math.sqrt(2) * key_r), 0, 1)[..., None]
    key_rgb = hx("#1a2f74") * (1 - t) + hx("#0b1740") * t
    comp = comp * (1 - key) + key_rgb * key
    # deepen the rim a little: more saturation, slightly lower value, only in the tube's band
    band = np.clip((r - (G.R_RIM - G.RIM_TUBE - 0.01) * PPU) / (0.01 * PPU), 0, 1)[..., None]
    lum = rgb.mean(axis=2, keepdims=True)
    deep = np.clip((lum + (rgb - lum) * 1.18) * 0.94, 0, 1)
    rgb2 = rgb * (1 - band) + deep * band
    comp = rgb2 * a + comp * (1 - a)
    gx, gy = glint_xy()
    g = glint_mask(xx, yy, gx, gy, size=0.9) * np.clip(key_r + 2 * K - r, 0, 1)   # glint stays on the mark
    comp = comp + (GLINT_RGB - comp) * g[..., None]
    return to_img(comp)


def main():
    tile = make_tile()
    tile.save(os.path.join(WORK, "tile-2048.png"))
    for s in (1024, 512, 256):
        tile.resize((s, s), Image.LANCZOS).save(os.path.join(FINAL, "tile-%d.png" % s))
    tile.resize((512, 512), Image.LANCZOS).save(os.path.join(FINAL, "marketplace-icon-512.png"))
    mark = make_mark()
    mark.save(os.path.join(WORK, "mark-2048.png"))
    resize_rgba(mark, (1024, 1024)).save(os.path.join(FINAL, "mark-1024.png"))
    light = make_mark_on_light()
    light.save(os.path.join(WORK, "mark-on-light-2048.png"))
    light.resize((1024, 1024), Image.LANCZOS).save(os.path.join(FINAL, "mark-on-light-1024.png"))

    # review sheet: chosen tile | polished tile | mark on dark | mark on light
    old = Image.open(os.path.join(FINAL, "..", "concepts", "r2-b1", "tile-1024.png")).convert("RGBA")
    sheet = Image.new("RGB", (4096, 1024), G.hex_rgb(DARK_BG) and (11, 13, 18))
    sheet.paste(old.convert("RGB"), (0, 0), old)
    t = Image.open(os.path.join(FINAL, "tile-1024.png"))
    sheet.paste(t.convert("RGB"), (1024, 0), t)
    m = Image.open(os.path.join(FINAL, "mark-1024.png"))
    sheet.paste(m.convert("RGB"), (2048, 0), m)
    sheet.paste(Image.open(os.path.join(FINAL, "mark-on-light-1024.png")), (3072, 0))
    sheet.save(os.path.join(WORK, "review-hero.png"))
    sheet.crop((0, 0, 2048, 1024)).save(os.path.join(WORK, "review-hero-tiles.png"))
    sheet.crop((2048, 0, 4096, 1024)).save(os.path.join(WORK, "review-hero-marks.png"))
    print("[compose] wrote tiles, mark, mark-on-light, marketplace icon")


if __name__ == "__main__":
    main()
