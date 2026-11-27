"""Zoom sheets for judging the small icons: zoom.py <out.png> <zoom> <size> [<size> ...]"""
import os, sys
from PIL import Image
FINAL = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
out, z = sys.argv[1], int(sys.argv[2])
sizes = [int(s) for s in sys.argv[3:]]
grounds = [(11, 13, 18), (32, 32, 32), (243, 243, 243)]
pad = 16
W = pad + sum(s * z + pad for s in sizes)
rh = max(sizes) * z + max(sizes) + 3 * pad
im = Image.new("RGB", (W, rh * len(grounds)))
for gi, g in enumerate(grounds):
    band = Image.new("RGBA", (W, rh), g + (255,))
    x = pad
    for s in sizes:
        ic = Image.open(os.path.join(FINAL, "small", "tile-%d.png" % s)).convert("RGBA")
        band.alpha_composite(ic.resize((s * z, s * z), Image.NEAREST), (x, pad))
        band.alpha_composite(ic, (x, 2 * pad + max(sizes) * z))
        # a row of three at true size, as in a taskbar
        band.alpha_composite(ic, (x + s + 12, 2 * pad + max(sizes) * z))
        x += s * z + pad
    im.paste(band.convert("RGB"), (0, gi * rh))
im.save(os.path.join(FINAL, "_work", out))
