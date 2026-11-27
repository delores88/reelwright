"""Reelwright vector lockups: lockup-dark.svg and lockup-light.svg.

The PNG lockups (from the Blender render) are the master. These are a vector rendition for print and for
any size: the same geometry (geom.py), the same colours as gradients, and the wordmark as outlines, with the
same letter-spacing as the PNG. No fonts or images are referenced, so the files stand alone.

Run (after glyphs.py):  python svg_lockups.py
"""
import json
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import geom as G  # noqa: E402
import package as P  # noqa: E402

FINAL = os.path.dirname(HERE)
REEL, PX, GAP, PADX, H = 300, 156, 58, 96, 460     # same layout as package.lockup
S = REEL / (2 * (G.R_RIM + G.RIM_TUBE))           # px per geometry unit


def poly_path(pts, cx, cy):
    return "M" + " L".join("%.2f,%.2f" % (cx + x * S, cy - y * S) for x, y in pts) + " Z"


def word_paths(x0, y_base):
    glyphs = json.load(open(os.path.join(FINAL, "_work", "glyphs.json")))
    k = P.CAP / max(p[1] for sp in glyphs["R"] for p in sp)       # Blender units -> em
    xs, width = P.glyph_xs("Reelwright", PX)
    d = []
    for ch, gx in zip("Reelwright", xs):
        for sp in glyphs[ch]:
            def pt(x, y):
                return "%.2f,%.2f" % (x0 + gx + x * k * PX, y_base - y * k * PX)
            seg = ["M" + pt(sp[0][0], sp[0][1])]
            n = len(sp)
            for i in range(n):
                a, b = sp[i], sp[(i + 1) % n]
                seg.append("C%s %s %s" % (pt(a[4], a[5]), pt(b[2], b[3]), pt(b[0], b[1])))
            d.append(" ".join(seg) + " Z")
    return " ".join(d), width


def stops(lst):
    return "".join('<stop offset="%.3f" stop-color="%s"/>' % (o, c) for o, c in lst)


def build(kind):
    dark = kind == "dark"
    word_d, tw = word_paths(PADX + REEL + GAP, H / 2 + P.CAP * PX / 2)
    W = int(PADX + REEL + GAP + tw + PADX)
    cx, cy = PADX + REEL / 2, H / 2
    bg = "#0b0d12" if dark else "#f5f6fa"
    top, bottom = ("#ffffff", "#d6e2ff") if dark else ("#0b1840", "#142a6a")
    rim = G.RIM if dark else [(0.0, "#22d8f5"), (0.55, "#1f7ef5"), (1.0, "#2f48ee")]
    r_rim, tube = G.R_RIM * S, G.RIM_TUBE * S
    o = []
    o.append('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 %d %d" width="%d" height="%d" role="img" aria-label="Reelwright">' % (W, H, W, H))
    o.append("<defs>")
    o.append('<linearGradient id="rim" gradientUnits="userSpaceOnUse" x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f">%s</linearGradient>'
             % (cx - r_rim * 0.707, cy - r_rim * 0.707, cx + r_rim * 0.707, cy + r_rim * 0.707, stops(rim)))
    o.append('<linearGradient id="body" gradientUnits="userSpaceOnUse" x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f">%s</linearGradient>'
             % (cx - r_rim * 0.707, cy - r_rim * 0.707, cx + r_rim * 0.707, cy + r_rim * 0.707,
                stops([(0, "#263c86"), (0.5, "#16296a"), (1, "#0f1d4a")])))
    o.append('<linearGradient id="spec" gradientUnits="userSpaceOnUse" x1="%.1f" y1="%.1f" x2="%.1f" y2="%.1f">'
             '<stop offset="0" stop-color="#ffffff" stop-opacity="0.85"/><stop offset="0.42" stop-color="#ffffff" stop-opacity="0"/>'
             '<stop offset="0.78" stop-color="#ffffff" stop-opacity="0"/><stop offset="1" stop-color="#ffffff" stop-opacity="0.55"/></linearGradient>'
             % (cx - r_rim * 0.707, cy - r_rim * 0.707, cx + r_rim * 0.707, cy + r_rim * 0.707))
    for k_, c in enumerate(G.PETALS):
        o.append('<radialGradient id="p%d" gradientUnits="userSpaceOnUse" cx="%.1f" cy="%.1f" r="%.1f">%s</radialGradient>'
                 % (k_, cx, cy, 0.86 * S, stops([(0.395, G.lighten(c, 0.55)), (0.667, c), (1.0, G.lighten(c, -0.22))])))
    o.append('<radialGradient id="hub" gradientUnits="userSpaceOnUse" cx="%.1f" cy="%.1f" r="%.1f">%s</radialGradient>'
             % (cx, cy, 0.52 * S, stops(G.HUB)))
    o.append('<radialGradient id="core"><stop offset="0" stop-color="#fffbe8"/><stop offset="0.35" stop-color="#fff7e0" stop-opacity="0.75"/>'
             '<stop offset="1" stop-color="#fff7e0" stop-opacity="0"/></radialGradient>')
    o.append('<linearGradient id="word" gradientUnits="userSpaceOnUse" x1="0" y1="%.1f" x2="0" y2="%.1f">%s</linearGradient>'
             % (H / 2 - P.CAP * PX / 2, H / 2 + P.CAP * PX / 2, stops([(0, top), (1, bottom)])))
    o.append('<filter id="glow" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation="9"/></filter>')
    o.append('<filter id="wide" x="-60%" y="-60%" width="220%" height="220%"><feGaussianBlur stdDeviation="26"/></filter>')
    o.append('<filter id="soft" x="-40%" y="-40%" width="180%" height="180%"><feGaussianBlur stdDeviation="4"/></filter>')
    o.append('<filter id="drop" x="-40%" y="-40%" width="180%" height="190%"><feGaussianBlur stdDeviation="11"/></filter>')
    o.append('<clipPath id="disc"><circle cx="%.1f" cy="%.1f" r="%.1f"/></clipPath>' % (cx, cy, r_rim + tube + (0 if dark else 0.026 * S)))
    o.append("</defs>")
    o.append('<rect width="%d" height="%d" fill="%s"/>' % (W, H, bg))

    ring = '<circle cx="%.1f" cy="%.1f" r="%.2f" fill="none" stroke="url(#rim)" stroke-width="%.2f"/>' % (cx, cy, r_rim, 2 * tube)
    if dark:
        o.append('<g filter="url(#wide)" opacity="0.38">%s</g>' % ring)
        o.append('<g filter="url(#glow)" opacity="0.75">%s</g>' % ring)
    else:
        key = r_rim + tube + 0.026 * S
        o.append('<circle cx="%.1f" cy="%.1f" r="%.2f" fill="#16307a" opacity="0.34" filter="url(#drop)"/>' % (cx, cy + 9, key))
        o.append('<circle cx="%.1f" cy="%.1f" r="%.2f" fill="url(#body)"/>' % (cx, cy, key))
    o.append('<circle cx="%.1f" cy="%.1f" r="%.2f" fill="url(#body)"/>' % (cx, cy, r_rim))
    for k_ in range(6):
        o.append('<path d="%s" fill="url(#p%d)"/>' % (poly_path(G.trace(G.window_sdf(k_, -G.BODY_BEVEL), *centre(k_), n=150), cx, cy), k_))
    o.append(ring)
    o.append('<circle cx="%.1f" cy="%.1f" r="%.2f" fill="none" stroke="url(#spec)" stroke-width="%.2f"/>' % (cx, cy, r_rim - tube * 0.2, tube * 0.34))
    o.append('<circle cx="%.1f" cy="%.1f" r="%.2f" fill="none" stroke="#0a1a52" stroke-opacity="0.22" stroke-width="%.2f"/>' % (cx, cy, r_rim + tube * 0.82, tube * 0.36))
    tri = poly_path(G.triangle_poly(grow=G.TRI_BEVEL), cx, cy)
    o.append('<path d="%s" fill="#050b22" opacity="0.5" filter="url(#soft)" transform="translate(3,5)"/>' % tri)
    o.append('<path d="%s" fill="url(#hub)"/>' % tri)
    ga = math.radians(G.GLINT_ANGLE)
    gx, gy = cx + G.R_RIM * math.cos(ga) * S, cy - G.R_RIM * math.sin(ga) * S
    lh, lv, hw = 49.0, 55.0, 1.5        # two thin needles and a small hot core, as in the render
    star = ("M%.1f,%.1f L%.1f,%.1f L%.1f,%.1f L%.1f,%.1f Z M%.1f,%.1f L%.1f,%.1f L%.1f,%.1f L%.1f,%.1f Z"
            % (gx, gy - lv, gx + hw, gy, gx, gy + lv, gx - hw, gy,
               gx - lh, gy, gx, gy - hw, gx + lh, gy, gx, gy + hw))
    glint = ('<circle cx="%.1f" cy="%.1f" r="12" fill="url(#core)"/><path d="%s" fill="#fff9e6"/>'
             '<circle cx="%.1f" cy="%.1f" r="2.6" fill="#fffdf2"/>' % (gx, gy, star, gx, gy))
    o.append(glint if dark else '<g clip-path="url(#disc)">%s</g>' % glint)
    o.append('<path d="%s" fill="url(#word)"/>' % word_d)
    o.append("</svg>")
    path = os.path.join(FINAL, "lockup-%s.svg" % kind)
    open(path, "w", encoding="utf-8").write("\n".join(o))
    print("[svg] wrote %s (%d x %d, %.0f KB)" % (os.path.basename(path), W, H, os.path.getsize(path) / 1024))


def centre(k):
    """A point inside window k, to trace its outline from."""
    sdf = G.window_sdf(k, -G.BODY_BEVEL)
    best = None
    for i in range(40):
        r = 0.3 + (G.RO - 0.3) * i / 39
        for j in range(-12, 13):
            th = math.radians(60 * k + 30 + 2.2 * j)
            d = sdf(r * math.cos(th), r * math.sin(th))
            if best is None or d < best[0]:
                best = (d, r * math.cos(th), r * math.sin(th))
    return best[1], best[2]


if __name__ == "__main__":
    build("dark")
    build("light")
