"""Reelwright final hero: REEL BLOOM, polished from brand/concepts/r2-b1/build.py.

Same parts, colours, lights and camera as the chosen tile. Changes: gaps evened (see geom.py), finer
curves, 2048 px at 256 samples so the edges are clean when the tile is reduced to 1024.

Run:  python-with-bpy build_hero.py [lit|unlit] [res] [samples]
Out:  ../_work/mark-<variant>-<res>.png  (transparent film, 16-bit)
"unlit" is the same reel with its lights nearly off; the sting fades from it to "lit" part by part.
"""
import math
import os
import sys

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import geom as G  # noqa: E402

WORK = os.path.join(os.path.dirname(HERE), "_work")
os.makedirs(WORK, exist_ok=True)


def hexc(h, a=1.0):
    v = G.hex_rgb(h)
    return tuple(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in v) + (a,)


def flat_curve(name, splines, extrude=0.0, bevel=0.0, z=0.0):
    cu = bpy.data.curves.new(name, "CURVE")
    cu.dimensions = "2D"
    cu.fill_mode = "BOTH"
    cu.extrude, cu.bevel_depth, cu.bevel_resolution = extrude, bevel, 8
    for pts in splines:
        sp = cu.splines.new("POLY")
        sp.points.add(len(pts) - 1)
        for p, (x, y) in zip(sp.points, pts):
            p.co = (x, y, 0.0, 1.0)
        sp.use_cyclic_u = True
    ob = bpy.data.objects.new(name, cu)
    ob.location.z = z
    bpy.context.scene.collection.objects.link(ob)
    return ob


def tube(name, pts, radius, z=0.0):
    cu = bpy.data.curves.new(name, "CURVE")
    cu.dimensions = "3D"
    cu.fill_mode = "FULL"
    cu.bevel_depth, cu.bevel_resolution = radius, 12
    sp = cu.splines.new("POLY")
    sp.points.add(len(pts) - 1)
    for p, (x, y) in zip(sp.points, pts):
        p.co = (x, y, 0.0, 1.0)
    sp.use_cyclic_u = True
    ob = bpy.data.objects.new(name, cu)
    ob.location.z = z
    bpy.context.scene.collection.objects.link(ob)
    return ob


def mat_solid(name, base, rough=0.3, coat=1.0, metallic=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = hexc(base)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Metallic"].default_value = metallic
    b.inputs["Coat Weight"].default_value = coat
    b.inputs["Coat Roughness"].default_value = 0.08
    return m


def mat_ramp(name, stops, mode, lo, hi, direction=(1, 0, 0), strength=1.0, rough=0.25, coat=1.0):
    """Emissive material whose colour runs along a ramp: 'radial' (distance from origin) or 'dir'."""
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    b = nt.nodes["Principled BSDF"]
    tc = nt.nodes.new("ShaderNodeTexCoord")
    vm = nt.nodes.new("ShaderNodeVectorMath")
    vm.operation = "LENGTH" if mode == "radial" else "DOT_PRODUCT"
    nt.links.new(tc.outputs["Object"], vm.inputs[0])
    if mode != "radial":
        vm.inputs[1].default_value = direction
    mr = nt.nodes.new("ShaderNodeMapRange")
    mr.clamp = True
    mr.inputs["From Min"].default_value = lo
    mr.inputs["From Max"].default_value = hi
    nt.links.new(vm.outputs["Value"], mr.inputs["Value"])
    cr = nt.nodes.new("ShaderNodeValToRGB")
    els = cr.color_ramp.elements
    els[0].position, els[0].color = stops[0][0], hexc(stops[0][1])
    els[1].position, els[1].color = stops[-1][0], hexc(stops[-1][1])
    for pos, h in stops[1:-1]:
        e = els.new(pos)
        e.color = hexc(h)
    nt.links.new(mr.outputs["Result"], cr.inputs["Fac"])
    nt.links.new(cr.outputs["Color"], b.inputs["Emission Color"])
    b.inputs["Emission Strength"].default_value = strength
    b.inputs["Base Color"].default_value = (0.01, 0.01, 0.012, 1.0)
    b.inputs["Roughness"].default_value = rough
    b.inputs["Coat Weight"].default_value = coat
    b.inputs["Coat Roughness"].default_value = 0.06
    return m


def reset(samples, res):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    sc = bpy.context.scene
    sc.render.engine = "CYCLES"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    used = None
    for dev_type in ("OPTIX", "CUDA"):
        try:
            prefs.compute_device_type = dev_type
            prefs.get_devices()
            n = 0
            for d in prefs.devices:
                d.use = d.type == dev_type
                n += d.use
            if n:
                used = dev_type
                break
        except Exception:
            continue
    sc.cycles.device = "GPU" if used else "CPU"
    print("[hero] cycles device:", used or "CPU")
    sc.cycles.samples = samples
    sc.cycles.use_adaptive_sampling = False
    sc.cycles.use_denoising = True
    sc.cycles.denoiser = "OPENIMAGEDENOISE"
    sc.cycles.max_bounces = 6
    sc.cycles.pixel_filter_type = "BLACKMAN_HARRIS"
    sc.render.film_transparent = True
    sc.view_settings.view_transform = "Standard"
    sc.view_settings.look = "None"
    sc.render.resolution_x = sc.render.resolution_y = res
    sc.render.resolution_percentage = 100
    sc.render.image_settings.file_format = "PNG"
    sc.render.image_settings.color_mode = "RGBA"
    sc.render.image_settings.color_depth = "16"
    w = bpy.data.worlds.new("w")
    w.use_nodes = True
    w.node_tree.nodes["Background"].inputs[0].default_value = hexc("#1a2f6b")
    w.node_tree.nodes["Background"].inputs[1].default_value = 0.35
    sc.world = w
    return sc


def area(name, loc, power, size, color="#ffffff"):
    from mathutils import Vector
    li = bpy.data.lights.new(name, "AREA")
    li.energy, li.size, li.color = power, size, hexc(color)[:3]
    ob = bpy.data.objects.new(name, li)
    ob.location = loc
    bpy.context.scene.collection.objects.link(ob)
    ob.rotation_euler = (Vector((0, 0, 0)) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
    return ob


def camera(scale):
    cam = bpy.data.cameras.new("cam")
    cam.type = "ORTHO"
    cam.ortho_scale = scale
    ob = bpy.data.objects.new("cam", cam)
    ob.location = (0, 0, 6)
    bpy.context.scene.collection.objects.link(ob)
    bpy.context.scene.camera = ob


def build(variant="lit", res=2048, samples=256):
    sc = reset(samples, res)
    e = 1.0 if variant == "lit" else 0.035   # emission of the light-giving parts

    wins = [G.window_poly(k) for k in range(6)]
    body = flat_curve("body", [G.circle(G.R_RIM, 512)] + wins, extrude=0.05, bevel=G.BODY_BEVEL)
    body.data.materials.append(mat_solid("body", G.BODY, rough=0.32, coat=1.0, metallic=0.2))

    for k in range(6):
        c = G.PETALS[k]
        pane = flat_curve("pane%d" % k, [G.window_poly(k, grow=0.04)], z=-0.01)
        pane.data.materials.append(mat_ramp(
            "pane%d" % k, [(0.0, G.lighten(c, 0.55)), (0.45, c), (1.0, G.lighten(c, -0.22))],
            "radial", 0.34, 0.86, rough=0.2, strength=e))

    rim = tube("rim", G.circle(G.R_RIM, 512), G.RIM_TUBE, z=0.03)
    d = (1 / math.sqrt(2), -1 / math.sqrt(2), 0)
    rim.data.materials.append(mat_ramp("rim", G.RIM, "dir", -1.0, 1.0, direction=d, rough=0.2, strength=e))

    tri = flat_curve("play", [G.triangle_poly()], extrude=0.06, bevel=G.TRI_BEVEL, z=0.07)
    tri.data.materials.append(mat_ramp("play", G.HUB, "radial", 0.0, 0.52, rough=0.18, strength=e))

    area("key", (-1.8, 2.0, 2.8), 420, 2.6, "#eaf4ff")
    area("fill", (2.2, -1.6, 2.2), 160, 3.0, "#7fa8ff")
    camera(G.CAM_SCALE)
    out = os.path.join(WORK, "mark-%s-%d.png" % (variant, res))
    sc.render.filepath = out
    bpy.ops.render.render(write_still=True)
    print("[hero] wrote", out)
    return out


if __name__ == "__main__":
    args = sys.argv[1:]
    build(args[0] if args else "lit", int(args[1]) if len(args) > 1 else 2048, int(args[2]) if len(args) > 2 else 256)
