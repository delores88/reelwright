"""Outlines of the wordmark's letters as Bezier points, for the SVG lockups (Blender converts the font;
no font tools are installed in the Pillow environment).

Run:  python-with-bpy glyphs.py
Out:  ../_work/glyphs.json   {char: [[[x, y, hlx, hly, hrx, hry], ...], ...]} in em units, y up
"""
import json
import os

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
FINAL = os.path.dirname(HERE)
FONT = os.path.normpath(os.path.join(FINAL, "..", "..", "spikes", "s2-motion", "engine", "assets", "fonts", "Inter-SemiBold.ttf"))

bpy.ops.wm.read_factory_settings(use_empty=True)
font = bpy.data.fonts.load(FONT)
out = {}
for ch in sorted(set("Reelwright")):
    cu = bpy.data.curves.new("t", "FONT")
    cu.body, cu.font, cu.size = ch, font, 1.0
    ob = bpy.data.objects.new("t", cu)
    bpy.context.scene.collection.objects.link(ob)
    dg = bpy.context.evaluated_depsgraph_get()
    c2 = ob.evaluated_get(dg).to_curve(dg)
    sps = []
    for sp in c2.splines:
        if sp.type == "BEZIER":
            sps.append([[round(v, 5) for v in (p.co.x, p.co.y, p.handle_left.x, p.handle_left.y, p.handle_right.x, p.handle_right.y)]
                        for p in sp.bezier_points])
        else:
            sps.append([[round(v, 5) for v in (p.co.x, p.co.y, p.co.x, p.co.y, p.co.x, p.co.y)] for p in sp.points])
    out[ch] = sps
    xs = [p[0] for s in sps for p in s]
    ys = [p[1] for s in sps for p in s]
    print("[glyphs]", ch, len(sps), "contours  x %.3f..%.3f  y %.3f..%.3f" % (min(xs), max(xs), min(ys), max(ys)))
    ob.evaluated_get(dg).to_curve_clear()
    bpy.data.objects.remove(ob)
json.dump(out, open(os.path.join(FINAL, "_work", "glyphs.json"), "w"))
