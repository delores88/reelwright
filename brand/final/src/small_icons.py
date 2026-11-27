"""Reelwright small icons: separate, simplified, pixel-fitted artwork for 48, 40, 32, 24, 20 and 16 px.

Each size is drawn from signed-distance shapes at 16x and box-filtered in linear light, so edges that are
placed on whole pixels stay crisp. Same parts and colours as the hero (rim, openings, play triangle, glint);
the rim is thicker, the triangle larger, and at 24 px and below the six openings merge into three, each one
carrying the two hues of the pair it replaces.

Run:  python small_icons.py
Out:  ../small/tile-<n>.png and ../_work/small-sheet.png (true size and 8x nearest-neighbour)
"""
import math
import os
import sys

import numpy as np
from PIL import Image
from scipy.ndimage import gaussian_filter

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import geom as G  # noqa: E402

FINAL = os.path.dirname(HERE)
SS = 16

# Per-size artwork, in pixels of that size. Centre is (n/2, n/2).
#   R     outer radius of the rim          W     rim width
#   band  dark band between rim and openings
#   tri   (x_left, x_tip, half_height) of the play triangle, relative to the centre (x right)
#   gap   dark moat between triangle and openings        spoke  spoke width (six-opening sizes)
#   n     number of openings (6 or 3)      rr/trr corner radii of openings / triangle
#   glint (core sigma, streak length) in px; streak 0 means a plain bright dot
SIZES = {
    # six openings; edges at the centre row and column sit on whole pixels
    48: dict(R=23.5, W=4.5, band=2.0, tri=(-7.0, 14.0, 12.1), gap=2.0, spoke=2.6, n=6, rr=1.4, trr=1.7, glint=(1.15, 6.5), glow=0.30),
    40: dict(R=19.5, W=3.5, band=1.5, tri=(-6.0, 12.0, 10.4), gap=1.5, spoke=2.0, n=6, rr=1.1, trr=1.4, glint=(1.0, 5.2), glow=0.28),
    32: dict(R=15.5, W=3.5, band=1.0, tri=(-5.0, 10.0, 8.6), gap=1.25, spoke=2.0, n=6, rr=0.9, trr=1.1, glint=(0.9, 3.8), glow=0.26),
    # three openings, each carrying the two hues of the pair it replaces
    24: dict(R=11.5, W=2.5, band=1.0, tri=(-4.0, 7.5, 6.6), gap=1.0, spoke=0.0, n=3, rr=0.7, trr=0.8, glint=(0.75, 2.4), glow=0.22),
    20: dict(R=9.5, W=2.5, band=1.0, tri=(-3.0, 6.0, 5.2), gap=1.0, spoke=0.0, n=3, rr=0.6, trr=0.7, glint=(0.7, 0.0), glow=0.20),
    16: dict(R=8.0, W=2.0, band=1.0, tri=(-2.0, 5.0, 4.0), gap=1.0, spoke=0.0, n=3, rr=0.5, trr=0.5, glint=(0.6, 0.0), glow=0.18),
}


def srgb_to_lin(c):
    c = np.asarray(c, dtype=np.float64)
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def lin_to_srgb(c):
    c = np.clip(c, 0, 1)
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * c ** (1 / 2.4) - 0.055)


def col(h):
    return np.array(G.hex_rgb(h), dtype=np.float64)


def ramp(t, stops):
    """Piecewise-linear colour ramp in sRGB; t is an array in 0..1, stops are (pos, hex)."""
    t = np.clip(t, 0, 1)
    out = np.zeros(t.shape + (3,))
    for (p0, h0), (p1, h1) in zip(stops[:-1], stops[1:]):
        m = (t >= p0) & (t <= p1)
        u = ((t - p0) / max(p1 - p0, 1e-9))[..., None]
        seg = col(h0) * (1 - u) + col(h1) * u
        out = np.where(m[..., None], seg, out)
    return out


def MIX(h0, h1, t):
    c = col(h0) * (1 - t) + col(h1) * t
    return "#%02x%02x%02x" % tuple(int(round(v * 255)) for v in c)


def rounded(ds, r):
    q = [d + r for d in ds]
    mx = q[0]
    for v in q[1:]:
        mx = np.maximum(mx, v)
    return np.minimum(mx, 0.0) + np.sqrt(sum(np.maximum(v, 0.0) ** 2 for v in q)) - r


def cover(sdf):
    """Coverage from a signed distance measured in supersampled-pixel units."""
    return np.clip(0.5 - sdf * SS, 0.0, 1.0)


def over(dst, src_rgb, a):
    return dst * (1 - a[..., None]) + src_rgb * a[..., None]


def draw(n, p):
    w = n * SS
    yy, xx = np.mgrid[0:w, 0:w]
    x = (xx + 0.5) / SS - n / 2.0          # right
    y = n / 2.0 - (yy + 0.5) / SS          # up
    r = np.hypot(x, y)
    R, W = p["R"], p["W"]
    r_in = R - W                           # inner edge of the rim
    ro = r_in - p["band"]                  # outer radius of the openings

    # ---- tile: navy stage ----------------------------------------------------------------
    t = np.clip(np.hypot(x / n, (y - 0.03 * n) / n) / 0.72, 0, 1) ** 1.25
    bg = col(G.TILE_CENTER) * (1 - t[..., None]) + col(G.TILE_EDGE) * t[..., None]
    rt = n * 112.0 / 512.0
    qx, qy = np.abs(x) - (n / 2.0 - rt), np.abs(y) - (n / 2.0 - rt)
    tile_sdf = np.minimum(np.maximum(qx, qy), 0) + np.hypot(np.maximum(qx, 0), np.maximum(qy, 0)) - rt
    tile_a = cover(tile_sdf)

    # ---- play triangle -------------------------------------------------------------------
    xl, xt, hh = p["tri"]
    V = [(xt, 0.0), (xl, hh), (xl, -hh)]
    edges = []
    for i in range(3):
        (ax, ay), (bx, by) = V[i], V[(i + 1) % 3]
        dx, dy = bx - ax, by - ay
        ln = math.hypot(dx, dy)
        edges.append(((dy / ln, -dx / ln), (ax, ay)))          # outward normal, point on edge
    tri_d = [nx * (x - ax) + ny * (y - ay) for (nx, ny), (ax, ay) in edges]
    tri_sdf = rounded(tri_d, p["trr"])
    tri_a = cover(tri_sdf)
    gx = (xl + xl + xt) / 3.0                                   # centroid
    tr = np.hypot(x - gx, y) / (0.62 * (xt - xl))
    tri_rgb = ramp(tr, G.HUB)

    # ---- openings ------------------------------------------------------------------------
    pane_rgb = np.zeros((w, w, 3))
    pane_a = np.zeros((w, w))
    pair = [(0, 1), (2, 3), (4, 5)]                              # hues that share a triangle side
    for i in range(3):
        (nx, ny), (ax, ay) = edges[i]
        beyond = p["gap"] - tri_d[i]                             # <0 once past the moat
        ca, cb = G.PETALS[pair[i][0]], G.PETALS[pair[i][1]]
        if p["n"] == 3 and i == 1:
            # the left opening sits against a rim of its own cyan-blue; lean it to the teal side of the
            # same wheel (mint-cyan to cyan-blue) so it reads as an opening, not as a thicker rim
            ca, cb = MIX(G.PETALS[1], G.PETALS[2], 0.45), MIX(G.PETALS[2], G.PETALS[3], 0.35)
        # along-edge coordinate: -1 at the edge's first vertex, +1 at its second
        (bx, by) = V[(i + 1) % 3]
        ex, ey = bx - ax, by - ay
        el = math.hypot(ex, ey)
        s = ((x - ax) * ex + (y - ay) * ey) / (el * el) * 2 - 1
        depth = np.clip((r - (ro - (ro - abs(xl)) * 1.15)) / ((ro - abs(xl)) * 1.15), 0, 1)
        if p["n"] == 6:
            # split by a spoke through the middle of the side, and bounded by the spokes at the tips
            mx_, my_ = (ax + bx) / 2, (ay + by) / 2
            ml = math.hypot(mx_, my_)
            ux, uy = mx_ / ml, my_ / ml                          # spoke direction through side middle
            side = ux * y - uy * x                               # signed distance from that spoke line
            for sign, h, v in ((-1, ca, V[i]), (1, cb, V[(i + 1) % 3])):
                vl = math.hypot(*v)
                vx, vy = v[0] / vl, v[1] / vl
                tipd = (vx * y - vy * x) * (-sign)               # distance from the tip spoke, inward positive
                sdf = rounded([r - ro, beyond, p["spoke"] / 2 - side * sign, p["spoke"] / 2 - tipd], p["rr"])
                a = cover(sdf)
                rgb = ramp(depth, [(0.0, G.lighten(h, 0.38)), (0.5, h), (1.0, G.lighten(h, -0.16))])
                pane_rgb = over(pane_rgb, rgb, a)
                pane_a = np.maximum(pane_a, a)
        else:
            sdf = rounded([r - ro, beyond], p["rr"])
            a = cover(sdf)
            u = np.clip((s + 0.55) / 1.1, 0, 1)
            u = (u * u * (3 - 2 * u))[..., None]
            base = col(ca) * (1 - u) + col(cb) * u
            lite = base + (1 - base) * 0.30
            dk = base * 0.88
            d3 = depth[..., None]
            rgb = np.where(d3 < 0.5, lite + (base - lite) * (d3 / 0.5), base + (dk - base) * ((d3 - 0.5) / 0.5))
            pane_rgb = over(pane_rgb, rgb, a)
            pane_a = np.maximum(pane_a, a)

    # ---- rim: one neon tube, cyan at upper-left running to blue at lower-right ------------
    rim_sdf = np.maximum(r - R, r_in - r)
    rim_a = cover(rim_sdf)
    rt_ = (x - y) / (math.sqrt(2) * (R - W / 2)) * 0.5 + 0.5
    rim_rgb = ramp(rt_, G.RIM)
    prof = np.exp(-(((r - (R - W * 0.56)) / (W * 0.24)) ** 2))  # lighter along the tube's crown
    lit = np.clip(0.55 + 0.45 * (-(x - y)) / (math.sqrt(2) * R), 0, 1)
    rim_rgb = rim_rgb + (1 - rim_rgb) * (0.34 * prof * lit)[..., None]
    edge = np.clip((r - (R - W * 0.2)) / (W * 0.2), 0, 1)        # tube falls away at its outer edge
    rim_rgb = rim_rgb * (1 - 0.22 * edge)[..., None]

    # ---- body: the reel's dark disc -------------------------------------------------------
    body_a = cover(r - (R - W / 2))
    bsh = np.clip(0.5 + 0.5 * (y - x) / (math.sqrt(2) * R), 0, 1)
    body_rgb = col(G.BODY) * (0.78 + 0.34 * bsh)[..., None]

    # ---- glow from the light-giving parts, on the stage only --------------------------------
    light = np.zeros((w, w, 3))
    light = over(light, pane_rgb, pane_a * 0.8)
    light = over(light, rim_rgb, rim_a)
    light = over(light, tri_rgb, tri_a)
    lin = srgb_to_lin(light)
    glow = np.zeros_like(lin)
    for frac, wt in ((0.020, 0.55), (0.055, 0.50), (0.14, 0.40)):
        glow += wt * gaussian_filter(lin, sigma=(frac * w, frac * w, 0))
    glow = np.clip(lin_to_srgb(glow) * p["glow"], 0, 1)

    comp = 1 - (1 - bg) * (1 - glow)
    comp = over(comp, body_rgb, body_a)
    # soft shadow of the raised triangle onto the reel
    sh = np.clip(0.5 - (tri_sdf - 0.045 * n) / (0.09 * n), 0, 1) * 0.35
    comp = comp * (1 - sh * body_a)[..., None]
    comp = over(comp, pane_rgb, pane_a)
    comp = over(comp, rim_rgb, rim_a)
    comp = over(comp, tri_rgb, tri_a)

    # ---- glint on the rim, upper-left -----------------------------------------------------
    gs, gl = p["glint"]
    ga = math.radians(G.GLINT_ANGLE)
    gcx, gcy = (R - W / 2) * math.cos(ga), (R - W / 2) * math.sin(ga)
    if p.get("glint_at"):
        gcx, gcy = p["glint_at"]
    dxg, dyg = x - gcx, y - gcy
    g = np.exp(-(dxg ** 2 + dyg ** 2) / (2 * gs ** 2))
    if gl > 0:
        th = 0.22 * gs
        g += 0.85 * np.exp(-dyg ** 2 / (2 * th ** 2)) * np.exp(-dxg ** 2 / (2 * (gl * 0.45) ** 2))
        g += 0.85 * np.exp(-dxg ** 2 / (2 * th ** 2)) * np.exp(-dyg ** 2 / (2 * (gl * 0.45) ** 2))
    g = np.clip(g, 0, 1)
    comp = comp + (np.array([1.0, 0.98, 0.92]) - comp) * g[..., None]

    # ---- box filter in linear light, premultiplied by the tile's alpha ---------------------
    lin = srgb_to_lin(np.clip(comp, 0, 1)) * tile_a[..., None]
    lin = lin.reshape(n, SS, n, SS, 3).mean(axis=(1, 3))
    a = tile_a.reshape(n, SS, n, SS).mean(axis=(1, 3))
    rgb = lin_to_srgb(np.where(a[..., None] > 1e-6, lin / np.maximum(a[..., None], 1e-6), 0))
    out = np.dstack([rgb, a])
    return Image.fromarray((np.clip(out, 0, 1) * 255 + 0.5).astype(np.uint8), "RGBA")


def sheet(icons, path, hero=None):
    """True size and 8x nearest-neighbour, on dark, taskbar-dark and light grounds."""
    sizes = sorted(icons, reverse=True)
    grounds = [(11, 13, 18), (32, 32, 32), (243, 243, 243)]
    z = 8
    pad = 24
    wide = pad + sum(s * z + pad for s in sizes)
    row_h = 48 * z + 48 + 3 * pad
    rows = len(grounds) + (1 if hero is not None else 0)
    im = Image.new("RGB", (wide, row_h * rows), (0, 0, 0))
    for gi, gr in enumerate(grounds):
        band = Image.new("RGBA", (wide, row_h), gr + (255,))
        xx = pad
        for s in sizes:
            ic = icons[s]
            band.alpha_composite(ic.resize((s * z, s * z), Image.NEAREST), (xx, pad))
            band.alpha_composite(ic, (xx, pad + 48 * z + pad))
            xx += s * z + pad
        im.paste(band.convert("RGB"), (0, gi * row_h))
    if hero is not None:
        band = Image.new("RGBA", (wide, row_h), grounds[0] + (255,))
        xx = pad
        for s in sizes:
            ic = hero.resize((s, s), Image.LANCZOS)
            band.alpha_composite(ic.resize((s * z, s * z), Image.NEAREST), (xx, pad))
            band.alpha_composite(ic, (xx, pad + 48 * z + pad))
            xx += s * z + pad
        im.paste(band.convert("RGB"), (0, len(grounds) * row_h))
    im.save(path)


def main():
    os.makedirs(os.path.join(FINAL, "small"), exist_ok=True)
    icons = {}
    for n, p in SIZES.items():
        icons[n] = draw(n, p)
        icons[n].save(os.path.join(FINAL, "small", "tile-%d.png" % n))
    hero_path = os.path.join(FINAL, "tile-1024.png")
    if not os.path.exists(hero_path):
        hero_path = os.path.join(FINAL, "..", "concepts", "r2-b1", "tile-1024.png")
    hero = Image.open(hero_path).convert("RGBA")
    sheet(icons, os.path.join(FINAL, "_work", "small-sheet.png"), hero)
    print("[small] wrote", ", ".join("tile-%d.png" % n for n in SIZES))


if __name__ == "__main__":
    main()
