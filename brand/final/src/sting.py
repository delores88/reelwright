"""Reelwright logo sting: the mark builds itself. 1920x1080, 60 fps, 2.8 s (168 frames).

  0.00  the dark glass reel fades up on the navy stage, turning as it settles
  0.15  the rim lights: one head of light runs clockwise round the tube
  0.80  the openings bloom one by one, each from the hub outward
  1.60  the reel locks and the play triangle ignites
  2.00  the glint lands on the rim
  2.30  hold

Made from two renders of the same reel (build_hero.py lit and unlit): every part fades from its unlit
pixels to its lit pixels, so the last frame is the approved tile's mark exactly.

Run:  python sting.py [preview]
Out:  ../sting/frames/0000.png ..., ../sting/reelwright-sting-1080p60.mp4, ../sting/strip.png
"""
import math
import os
import subprocess
import sys

import numpy as np
from PIL import Image

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import compose as C  # noqa: E402
import geom as G  # noqa: E402

FINAL = os.path.dirname(HERE)
WORK = os.path.join(FINAL, "_work")
OUT = os.path.join(FINAL, "sting")
FRAMES = os.path.join(OUT, "frames")
FFMPEG = "D:/RestockingExplainer-tts/bin/ffmpeg.exe"

FPS, DUR = 60, 2.8
W, H = 1920, 1080
MARK = 792                      # mark image size on screen at full scale (the reel is about 560 px across)
SS = 2                          # the mark is composed at 2x and reduced
M2 = MARK * SS
PAD = 60                        # transparent border so the mark can sit slightly smaller than full scale
K = MARK / 1024.0

T_FADE = (0.00, 0.35)
T_RIM = (0.15, 0.92)
T_PANE0, PANE_STEP, PANE_LEN = 0.80, 0.115, 0.40
PANE_ORDER = [1, 0, 5, 4, 3, 2]  # clockwise from the top: mint, amber, orchid, violet, blue, cyan
T_TRI = (1.60, 2.04)
T_GLINT = (2.00, 2.32)
T_TURN = (0.05, 1.62)
TURN_DEG = 50.0                 # the reel starts turned back and runs clockwise into place
T_SCALE = (0.0, 2.1)
SCALE0 = 0.955
UNLIT_DIM = 0.62


def clamp01(v):
    return max(0.0, min(1.0, v))


def prog(t, span):
    return clamp01((t - span[0]) / (span[1] - span[0]))


def ease_out(u, p=3):
    return 1 - (1 - u) ** p


def ease_io(u):
    return u * u * (3 - 2 * u)


def flash(u, peak, rise=0.42):
    """0 -> peak -> 1: a light that overshoots as it comes on."""
    if u <= 0:
        return 0.0
    if u < rise:
        return peak * ease_out(u / rise, 2)
    return 1 + (peak - 1) * (1 - ease_io((u - rise) / (1 - rise)))


def rounded(ds, r):
    q = [d + r for d in ds]
    mx = q[0]
    for v in q[1:]:
        mx = np.maximum(mx, v)
    return np.minimum(mx, 0.0) + np.sqrt(sum(np.maximum(v, 0.0) ** 2 for v in q)) - r


def setup():
    lit = np.asarray(C.resize_rgba(Image.open(os.path.join(WORK, "mark-lit-2048.png")), (M2, M2))).astype(np.float32) / 255
    unl = np.asarray(C.resize_rgba(Image.open(os.path.join(WORK, "mark-unlit-2048.png")), (M2, M2))).astype(np.float32) / 255
    # the unlit parts render as neutral black glass; lean them to the stage's navy so the reel is one object
    unl[..., :3] = np.clip(unl[..., :3] * np.array([0.78, 0.90, 1.35], np.float32), 0, 1)
    yy, xx = np.mgrid[0:M2, 0:M2].astype(np.float32)
    ppu = M2 / G.CAM_SCALE
    x = (xx + 0.5 - M2 / 2) / ppu
    y = (M2 / 2 - yy - 0.5) / ppu
    r = np.hypot(x, y)
    ang = np.degrees(np.arctan2(y, x)) % 360.0
    panes = []
    for k in range(6):
        a, b = math.radians(60 * k), math.radians(60 * (k + 1))
        t = math.radians(60 + 120 * (k // 2))
        sdf = rounded([r - G.RO,
                       (G.HIN + G.GAP) - (math.cos(t) * x + math.sin(t) * y),
                       G.SPOKE / 2 - (-math.sin(a) * x + math.cos(a) * y),
                       G.SPOKE / 2 + (-math.sin(b) * x + math.cos(b) * y)], G.RR)
        panes.append(np.clip((0.004 - sdf) / 0.016, 0, 1))
    tri_sdf = rounded([math.cos(math.radians(t)) * x + math.sin(math.radians(t)) * y - G.HIN for t in (60, 180, 300)],
                      G.TRI_RR)
    tri = np.clip((G.TRI_BEVEL + 0.008 - tri_sdf) / 0.012, 0, 1)
    rim_in = G.R_RIM - G.RIM_TUBE
    rim = np.clip((r - (rim_in - 0.008)) / 0.012, 0, 1)
    return dict(lit=lit, unl=unl, r=r, ang=ang, panes=panes, tri=tri, rim=rim, x=x, y=y)


def stage():
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    rr = np.hypot((xx - W / 2) / H, (yy - H * 0.48) / H) / 0.98
    t = np.clip(rr, 0, 1) ** 1.25
    bg = C.hx(G.TILE_CENTER)[None, None, :] * (1 - t[..., None]) + C.hx(G.TILE_EDGE)[None, None, :] * t[..., None]
    return bg, xx, yy


BAYER8 = np.array([[0, 32, 8, 40, 2, 34, 10, 42], [48, 16, 56, 24, 50, 18, 58, 26],
                   [12, 44, 4, 36, 14, 46, 6, 38], [60, 28, 52, 20, 62, 30, 54, 22],
                   [3, 35, 11, 43, 1, 33, 9, 41], [51, 19, 59, 27, 49, 17, 57, 25],
                   [15, 47, 7, 39, 13, 45, 5, 37], [63, 31, 55, 23, 61, 29, 53, 21]], dtype=np.float32)


def quantize(rgb):
    """8-bit with a fixed ordered dither, so the dark navy gradient does not band and does not shimmer."""
    th = (np.tile(BAYER8, (H // 8 + 1, W // 8 + 1))[:H, :W, None] + 0.5) / 64.0
    return np.clip(np.floor(rgb * 255.0 + th), 0, 255).astype(np.uint8)


def frame(t, S, bg, cx, cy):
    lit, unl = S["lit"], S["unl"]
    r, ang = S["r"], S["ang"]

    # ---- how lit is each part ----------------------------------------------------------------
    inner = np.zeros((M2, M2), np.float32)       # openings and triangle, in the reel's own frame
    hot_in = np.zeros((M2, M2), np.float32)
    for n, k in enumerate(PANE_ORDER):
        u = prog(t, (T_PANE0 + n * PANE_STEP, T_PANE0 + n * PANE_STEP + PANE_LEN))
        if u <= 0:
            continue
        inten = flash(u, 1.5)
        reach = 0.30 + 0.66 * ease_out(min(u / 0.62, 1.0))
        m = S["panes"][k] * np.clip((reach - r) / 0.09 + 0.5, 0, 1)
        inner = np.maximum(inner, m * min(inten, 1.0))
        hot_in = np.maximum(hot_in, m * max(inten - 1.0, 0.0))
    u = prog(t, T_TRI)
    if u > 0:
        rise = 0.42                                     # a soft start: about ten frames from dark to full
        inten = 1.7 * ease_io(u / rise) if u < rise else 1 + 0.7 * (1 - ease_io((u - rise) / (1 - rise)))
        reach = 0.10 + 0.56 * ease_io(min(u / 0.40, 1.0))
        m = S["tri"] * np.clip((reach - r) / 0.10 + 0.5, 0, 1)
        inner = np.maximum(inner, m * min(inten, 1.0))
        hot_in = np.maximum(hot_in, m * max(inten - 1.0, 0.0))

    u = prog(t, T_RIM)
    rim_l = np.zeros((M2, M2), np.float32)
    hot_rim = np.zeros((M2, M2), np.float32)
    if u > 0:
        phi = 374.0 * ease_io(u)
        delta = (G.GLINT_ANGLE - ang) % 360.0                 # degrees clockwise from where the light starts
        rim_l = np.clip((phi - delta) / 12.0, 0, 1)
        if u < 1:
            head = np.exp(-((delta - phi) / 9.0) ** 2) + np.exp(-((delta - phi + 360.0) / 9.0) ** 2)
            hot_rim = head * 0.9 * min(1.0, u * 8) * min(1.0, (1 - u) * 6)

    # light spilling from the lit parts onto the reel body next to them
    elems = np.maximum(np.maximum.reduce(S["panes"]), S["tri"])
    spill = C.blur(inner, 0.05 * M2 / G.CAM_SCALE * 1.0)
    inner_l = np.maximum(inner, (1 - elems) * np.clip(spill * 1.5, 0, 1))

    # ---- inner reel: unlit -> lit, then turned ---------------------------------------------------
    fade = ease_io(prog(t, T_FADE))
    dim = UNLIT_DIM
    l3 = inner_l[..., None]
    rgb_in = unl[..., :3] * dim * (1 - l3) + lit[..., :3] * l3
    rgb_in = rgb_in + (1 - rgb_in) * (hot_in[..., None] * 0.55)
    turn = TURN_DEG * (1 - ease_out(prog(t, T_TURN), 3))
    hot_in_r = hot_in
    if abs(turn) > 0.01:
        im = Image.fromarray((np.clip(rgb_in, 0, 1) * 255 + 0.5).astype(np.uint8), "RGB").rotate(turn, Image.BICUBIC)
        rgb_in = np.asarray(im).astype(np.float32) / 255
        if hot_in.max() > 0:
            hot_in_r = np.asarray(Image.fromarray(hot_in, "F").rotate(turn, Image.BILINEAR))

    # ---- rim over it -----------------------------------------------------------------------------
    rl = rim_l[..., None]
    rgb_rim = unl[..., :3] * dim * (1 - rl) + lit[..., :3] * rl
    rgb_rim = rgb_rim + (1 - rgb_rim) * (hot_rim[..., None] * 0.7)
    rm = S["rim"][..., None]
    rgb = rgb_in * (1 - rm) + rgb_rim * rm
    hot = hot_in_r * (1 - S["rim"]) + hot_rim * S["rim"]
    a = lit[..., 3] * fade

    # ---- place on the stage (2x -> 1x, with the slow push-in) ------------------------------------
    scale = SCALE0 + (1 - SCALE0) * ease_out(prog(t, T_SCALE), 3)
    src = Image.new("RGBA", (M2 + 2 * PAD * SS, M2 + 2 * PAD * SS), (0, 0, 0, 0))
    rgba = np.dstack([np.clip(rgb, 0, 1), a])     # straight colour: Pillow premultiplies RGBA when it resamples
    src.paste(Image.fromarray((rgba * 255 + 0.5).astype(np.uint8), "RGBA"), (PAD * SS, PAD * SS))
    hsrc = Image.new("L", src.size, 0)
    hsrc.paste(Image.fromarray((np.clip(hot * a, 0, 1) * 255).astype(np.uint8), "L"), (PAD * SS, PAD * SS))
    c = src.width / 2.0
    half = M2 / 2.0 / scale
    box = (c - half, c - half, c + half, c + half)
    small = np.asarray(src.resize((MARK, MARK), Image.LANCZOS, box=box)).astype(np.float32) / 255
    hsmall = np.asarray(hsrc.resize((MARK, MARK), Image.BILINEAR, box=box)).astype(np.float32) / 255
    x0, y0 = cx - MARK // 2, cy - MARK // 2
    m_rgb = np.zeros((H, W, 3), np.float32)
    m_a = np.zeros((H, W, 1), np.float32)
    m_hot = np.zeros((H, W, 1), np.float32)
    m_rgb[y0:y0 + MARK, x0:x0 + MARK] = small[..., :3] * small[..., 3:4]   # premultiplied from here on
    m_a[y0:y0 + MARK, x0:x0 + MARK] = small[..., 3:4]
    m_hot[y0:y0 + MARK, x0:x0 + MARK, 0] = hsmall

    # ---- bloom, glint ----------------------------------------------------------------------------
    ug = prog(t, T_GLINT)
    pulse = 0.0 if ug <= 0 else 0.16 * (1 - ease_out(ug, 2)) * min(1.0, ug * 10)
    glow = C.bloom(m_rgb * (1 + 1.6 * m_hot), 1.0, gain=0.80 * (1 + pulse), k=K)
    comp = 1 - (1 - bg) * (1 - glow)
    comp = m_rgb + comp * (1 - m_a)
    if ug > 0:
        ga = math.radians(G.GLINT_ANGLE)
        ppu = MARK / G.CAM_SCALE
        gx, gy = cx + G.R_RIM * math.cos(ga) * ppu, cy - G.R_RIM * math.sin(ga) * ppu
        if ug < 0.3:
            size = 1.25 * ease_out(ug / 0.3, 2)                  # lands a little large ...
        else:
            size = 1.0 + 0.25 * (1 - ease_io((ug - 0.3) / 0.7))  # ... and settles
        spin = 0.9 * (1 - ease_out(ug, 3))
        g = C.glint_mask(bg_xx, bg_yy, gx, gy, size=max(size, 0.05), k=K, spin=spin) * min(1.0, ug * 6)
        comp = comp + (C.GLINT_RGB - comp) * g[..., None]
    return comp


WORKERS = 10
_W = {}


def _init():
    global bg_xx, bg_yy
    _W["S"] = setup()
    _W["bg"], bg_xx, bg_yy = stage()


def _render(i):
    comp = frame(i / FPS, _W["S"], _W["bg"], W // 2, H // 2)
    Image.fromarray(quantize(comp), "RGB").save(os.path.join(FRAMES, "%04d.png" % i), compress_level=6)
    # the encoder gets 16-bit colour, so the step down to 8-bit video is dithered once, in YUV, by ffmpeg
    return i, (np.clip(comp, 0, 1) * 65535.0 + 0.5).astype("<u2").tobytes()


def main():
    global bg_xx, bg_yy
    preview = len(sys.argv) > 1 and sys.argv[1] == "preview"
    os.makedirs(FRAMES, exist_ok=True)
    S = setup()
    bg, bg_xx, bg_yy = stage()
    n = int(round(FPS * DUR))
    cx, cy = W // 2, H // 2
    if preview:
        times = [0.10, 0.30, 0.50, 0.70, 0.88, 1.00, 1.15, 1.30, 1.50, 1.68, 1.80, 1.90, 2.06, 2.12, 2.22, 2.75]
        tiles = []
        for t in times:
            im = Image.fromarray(quantize(frame(t, S, bg, cx, cy)), "RGB")
            tiles.append(im.crop((W // 2 - 540, 0, W // 2 + 540, H)).resize((480, 480), Image.LANCZOS))
        sheet = Image.new("RGB", (480 * 4, 480 * 4))
        for i, tl in enumerate(tiles):
            sheet.paste(tl, ((i % 4) * 480, (i // 4) * 480))
        sheet.save(os.path.join(WORK, "sting-preview.png"))
        print("[sting] preview sheet written")
        return
    from concurrent.futures import ProcessPoolExecutor
    mp4 = os.path.join(OUT, "reelwright-sting-1080p60.mp4")
    enc = subprocess.Popen(
        [FFMPEG, "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb48le", "-s", "%dx%d" % (W, H),
         "-framerate", str(FPS), "-i", "-",
         "-vf", "scale=in_range=pc:out_range=tv:out_color_matrix=bt709:sws_dither=bayer:flags=accurate_rnd+full_chroma_int,"
                "format=yuv420p,setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709",
         "-c:v", "libx264", "-preset", "slow", "-crf", "10", "-x264-params", "aq-mode=3",
         "-movflags", "+faststart", mp4], stdin=subprocess.PIPE)
    with ProcessPoolExecutor(max_workers=WORKERS, initializer=_init) as ex:
        for i, raw in ex.map(_render, range(n), chunksize=2):
            enc.stdin.write(raw)
            if i % 24 == 0:
                print("[sting] frame %d/%d" % (i, n), flush=True)
    enc.stdin.close()
    if enc.wait() != 0:
        raise SystemExit("ffmpeg failed")
    picks = [0.30, 0.62, 1.05, 1.45, 1.86, 2.75]
    strip = Image.new("RGB", (len(picks) * 640, 360))
    for j, t in enumerate(picks):
        strip.paste(Image.open(os.path.join(FRAMES, "%04d.png" % int(round(t * FPS)))).resize((640, 360), Image.LANCZOS), (j * 640, 0))
    strip.save(os.path.join(OUT, "strip.png"))
    print("[sting] wrote", mp4)


if __name__ == "__main__":
    main()
