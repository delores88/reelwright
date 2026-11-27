"""Reelwright "Reel Bloom": one geometry and palette source for the hero render, the small icons,
the vector lockups and the sting. Pure Python (math only) so both the Blender module and Pillow can import it.

Units: the reel's rim centre line has radius 0.97. The hero camera is orthographic with scale CAM_SCALE,
so on a P-pixel render one unit is P / CAM_SCALE pixels and the reel centre is the image centre.
"""
import math

# ---- palette (sRGB hex), unchanged from the chosen tile r2-b1 --------------------------------
TILE_CENTER, TILE_EDGE = "#12265c", "#050a1b"
BODY = "#10214f"
RIM = [(0.0, "#39ecff"), (0.55, "#2b8bff"), (1.0, "#3a55ff")]
HUB = [(0.0, "#ffffff"), (0.62, "#fff4d2"), (1.0, "#ffcf5e")]
PETALS = ["#ffb02e", "#3df0a2", "#22e2ff", "#2a7dff", "#7a57ff", "#c25cff"]  # by window, CCW from 0 deg
PETAL_NAMES = ["amber", "mint", "cyan", "blue", "violet", "orchid"]

# ---- geometry ----------------------------------------------------------------------------------
CAM_SCALE = 2.9
R_RIM, RIM_TUBE = 0.97, 0.056
RO = 0.84            # outer radius of the windows
TRI_A = 0.54         # play triangle circumradius (points right)
HIN = TRI_A / 2      # its inradius
RR = 0.05            # window corner radius
TRI_RR = 0.075       # triangle corner radius
BODY_BEVEL = 0.018   # Blender fattens the body by this, so every window shrinks by it
TRI_BEVEL = 0.03     # ... and the triangle grows by this

# Polish: the chosen tile had spokes 0.121 wide, a 0.068 moat round the triangle and a 0.092 band under
# the rim (as seen, bevels included). These two values bring all three dark bands to about 0.10.
GAP = 0.11           # was 0.08: dark band between triangle and windows (seen: GAP - 0.012 = 0.098)
SPOKE = 0.075        # was 0.085: spoke width (seen: SPOKE + 0.036 = 0.111)

GLINT_ANGLE = 128.0  # degrees CCW from +x: where the glint sits on the rim (same place as the chosen tile)


def hex_rgb(h):
    h = h.lstrip("#")
    return tuple(int(h[i:i + 2], 16) / 255.0 for i in (0, 2, 4))


def lighten(h, f):
    h = h.lstrip("#")
    v = [int(h[i:i + 2], 16) for i in (0, 2, 4)]
    v = [round(c + (255 - c) * f) if f >= 0 else round(c * (1 + f)) for c in v]
    return "#%02x%02x%02x" % tuple(v)


def rounded(ds, r):
    q = [d + r for d in ds]
    return min(max(q), 0.0) + math.sqrt(sum(max(v, 0.0) ** 2 for v in q)) - r


def window_sdf(k, grow=0.0, ro=RO, hin=HIN, gap=GAP, spoke=SPOKE, rr=RR):
    a, b = math.radians(60 * k), math.radians(60 * (k + 1))
    t = math.radians(60 + 120 * (k // 2))
    na, nb, nt = (-math.sin(a), math.cos(a)), (-math.sin(b), math.cos(b)), (math.cos(t), math.sin(t))

    def sdf(x, y):
        return rounded([math.hypot(x, y) - ro,
                        (hin + gap) - (nt[0] * x + nt[1] * y),
                        spoke / 2 - (na[0] * x + na[1] * y),
                        spoke / 2 + (nb[0] * x + nb[1] * y)], rr) - grow

    return sdf


def triangle_sdf(hin=HIN, rr=TRI_RR, grow=0.0):
    ns = [(math.cos(math.radians(t)), math.sin(math.radians(t))) for t in (60, 180, 300)]
    return lambda x, y: rounded([n[0] * x + n[1] * y - hin for n in ns], rr) - grow


def trace(sdf, cx, cy, n=360, far=1.6):
    """Outline of a convex region given a signed distance (<0 inside)."""
    pts = []
    for i in range(n):
        th = 2 * math.pi * i / n
        dx, dy = math.cos(th), math.sin(th)
        lo, hi = 0.0, far
        for _ in range(44):
            mid = (lo + hi) / 2
            if sdf(cx + dx * mid, cy + dy * mid) < 0:
                lo = mid
            else:
                hi = mid
        pts.append((cx + dx * lo, cy + dy * lo))
    return pts


def window_poly(k, grow=0.0, **kw):
    sdf = window_sdf(k, grow, **kw)
    a = math.radians(60 * k + 30)
    best = None
    for i in range(40):
        r = 0.3 + (kw.get("ro", RO) - 0.3) * i / 39
        for j in range(-12, 13):
            th = a + math.radians(2.2 * j)
            x, y = r * math.cos(th), r * math.sin(th)
            d = sdf(x, y)
            if best is None or d < best[0]:
                best = (d, x, y)
    return trace(sdf, best[1], best[2])


def triangle_poly(grow=0.0):
    return trace(triangle_sdf(grow=grow), 0.0, 0.0)


def circle(r, n=360):
    return [(r * math.cos(2 * math.pi * i / n), r * math.sin(2 * math.pi * i / n)) for i in range(n)]
