"""Reelwright's bridge into a film's Blender shot (0.5.4, docs/EDITABLE-SHOTS.md).

Run inside Blender:  blender -b shots/x.blend --python shots.py -- <command> <shot.blend> <in.json> <out.json>
or with the bpy module:  python shots.py <command> <shot.blend> <in.json> <out.json>

Commands:
  inspect  the shot's frames, size and objects: name, type, visibility, text, color, and Position,
           Rotation (degrees), Scale and Opacity with their keyframes (frame, value, easing)
  apply    a list of edits, then save the scene (the caller keeps the previous version)
  frames   render PNG frames to a folder: {"dir", "scale" (0-1), "quick" (EEVEE, few samples)}
"""
import json
import math
import os
import sys

import bpy

EASE = {"linear": ("LINEAR", "AUTO"), "hold": ("CONSTANT", "AUTO"), "smooth": ("BEZIER", "AUTO"), "ease_in": ("SINE", "EASE_IN"), "ease_out": ("SINE", "EASE_OUT"), "ease_in_out": ("SINE", "EASE_IN_OUT")}
PROPS = {"position": "location", "rotation": "rotation_euler", "scale": "scale"}
# Effect settings the Studio can change, by object type ("scene" for the shot itself).
ATTRS = {
    "FONT": ["data.size", "data.extrude", "data.bevel_depth", "data.space_character"],
    "CAMERA": ["data.lens", "data.dof.use_dof", "data.dof.aperture_fstop", "data.dof.focus_distance"],
    "scene": ["render.use_motion_blur", "render.motion_blur_shutter"],
}


def get_path(root, path):
    obj = root
    for part in path.split(".")[:-1]:
        obj = getattr(obj, part)
    return obj, path.split(".")[-1]


def attrs_of(root, kind):
    out = {}
    for path in ATTRS.get(kind, []):
        try:
            obj, name = get_path(root, path)
            v = getattr(obj, name)
            out[path] = v if isinstance(v, (bool, int, float)) else float(v)
        except Exception:
            continue
    return out


def glow_input(m):
    """The emission strength that makes a material glow."""
    if not m:
        return None
    for n in m.node_tree.nodes:
        if n.type == "EMISSION":
            return n.inputs["Strength"]
        if n.type == "BSDF_PRINCIPLED" and n.inputs.get("Emission Strength") is not None:
            return n.inputs["Emission Strength"]
    return None


def argv():
    a = sys.argv
    return a[a.index("--") + 1:] if "--" in a else a[1:]


def fcurves(owner):
    """The F-curves animating an ID (an object or a material's node tree), across Blender versions."""
    ad = getattr(owner, "animation_data", None)
    act = ad.action if ad else None
    if not act:
        return []
    try:
        if len(act.fcurves) or not hasattr(act, "layers"):
            return list(act.fcurves)
    except Exception:
        pass
    out = []
    for layer in getattr(act, "layers", []):
        for strip in layer.strips:
            for bag in getattr(strip, "channelbags", []):
                out.extend(bag.fcurves)
    return out


def ease_name(kp):
    if kp.interpolation == "LINEAR":
        return "linear"
    if kp.interpolation == "CONSTANT":
        return "hold"
    if kp.interpolation == "BEZIER":
        return "smooth"
    return {"EASE_IN": "ease_in", "EASE_OUT": "ease_out"}.get(kp.easing, "ease_in_out")


def material(o):
    m = o.active_material
    return m if m and m.use_nodes else None


def color_input(m):
    """The socket that sets the object's visible color: Emission for glowing text, else Base Color."""
    if not m:
        return None, None
    for n in m.node_tree.nodes:
        if n.type == "EMISSION":
            return n, n.inputs["Color"]
    for n in m.node_tree.nodes:
        if n.type == "BSDF_PRINCIPLED":
            s = n.inputs.get("Emission Color")
            if s is not None and n.inputs.get("Emission Strength") is not None and n.inputs["Emission Strength"].default_value > 0:
                return n, s
            return n, n.inputs["Base Color"]
    return None, None


def alpha_input(m):
    if not m:
        return None, None
    for n in m.node_tree.nodes:
        if n.type == "BSDF_PRINCIPLED":
            return n, n.inputs["Alpha"]
    return None, None


def to_hex(rgba):
    def lin2srgb(c):
        c = max(0.0, min(1.0, c))
        return 12.92 * c if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055
    return "#" + "".join(f"{round(lin2srgb(c) * 255):02x}" for c in rgba[:3])


def from_hex(h):
    h = h.lstrip("#")
    def srgb2lin(c):
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4
    return [srgb2lin(int(h[i:i + 2], 16) / 255) for i in (0, 2, 4)] + [1.0]


def prop_keys(curves, data_path, size, to_ui):
    by_frame = {}
    ease = {}
    found = [c for c in curves if c.data_path == data_path]
    for c in found:
        for kp in c.keyframe_points:
            f = int(round(kp.co[0]))
            by_frame.setdefault(f, {})[c.array_index] = kp.co[1]
            ease.setdefault(f, ease_name(kp))
    keys = []
    for f in sorted(by_frame):
        vals = [by_frame[f].get(i) for i in range(size)]
        for i in range(size):
            if vals[i] is None:
                c = next((c for c in found if c.array_index == i), None)
                vals[i] = c.evaluate(f) if c else None
        keys.append({"frame": f, "value": [to_ui(v) if v is not None else None for v in vals], "easing": ease[f]})
    return keys


def inspect():
    scn = bpy.context.scene
    r = scn.render
    out = {
        "fps": r.fps / (r.fps_base or 1),
        "start": scn.frame_start,
        "end": scn.frame_end,
        "width": int(r.resolution_x * r.resolution_percentage / 100),
        "height": int(r.resolution_y * r.resolution_percentage / 100),
        "engine": r.engine,
        "attrs": attrs_of(scn, "scene"),
        "objects": [],
    }
    deg = math.degrees
    for o in scn.objects:
        if o.type in ("LIGHT", "LIGHT_PROBE"):
            continue
        curves = fcurves(o)
        ob = {
            "name": o.name,
            "type": o.type.lower(),
            "hidden": bool(o.hide_render),
            "text": o.data.body if o.type == "FONT" else None,
            "props": {"position": list(o.location), "rotation": [deg(v) for v in o.rotation_euler], "scale": list(o.scale)},
            "keys": {
                "position": prop_keys(curves, "location", 3, lambda v: v),
                "rotation": prop_keys(curves, "rotation_euler", 3, deg),
                "scale": prop_keys(curves, "scale", 3, lambda v: v),
            },
            "color": None,
            "opacity": None,
            "attrs": attrs_of(o, o.type),
        }
        m = material(o)
        g = glow_input(m)
        if g is not None:
            ob["attrs"]["glow"] = g.default_value
        _, cs = color_input(m)
        if cs is not None:
            ob["color"] = to_hex(cs.default_value)
        an, a = alpha_input(m)
        if a is not None:
            ob["opacity"] = a.default_value
            mcurves = fcurves(m.node_tree)
            path = f'nodes["{an.name}"].inputs[{list(an.inputs).index(a)}].default_value'
            ob["keys"]["opacity"] = [{"frame": k["frame"], "value": k["value"][0], "easing": k["easing"]} for k in prop_keys(mcurves, path, 1, lambda v: v)]
        out["objects"].append(ob)
    return out


def apply(edits, save=True):
    rad = math.radians
    done = 0
    for e in edits:
        op, prop, frame = e["op"], e.get("prop"), e.get("frame")
        if op == "attr" and e.get("object") == "__scene__":
            if e["path"] not in ATTRS["scene"]:
                raise SystemExit(f"{e['path']} can't be changed here.")
            obj, name = get_path(bpy.context.scene, e["path"])
            setattr(obj, name, e["value"])
            done += 1
            continue
        o = bpy.data.objects.get(e["object"])
        if o is None:
            raise SystemExit(f"No object named {e['object']!r} in this shot.")
        if op == "attr":
            if e["path"] == "glow":
                g = glow_input(material(o))
                if g is None:
                    raise SystemExit(f"{o.name} has no glow to set.")
                g.default_value = float(e["value"])
            elif e["path"] in ATTRS.get(o.type, []):
                obj, name = get_path(o, e["path"])
                setattr(obj, name, e["value"])
            else:
                raise SystemExit(f"{e['path']} can't be changed on {o.name}.")
        elif op == "text":
            o.data.body = e["value"]
        elif op == "hide":
            o.hide_render = bool(e["value"])
            o.hide_viewport = bool(e["value"])
        elif op == "color":
            m = material(o)
            _, cs = color_input(m)
            if cs is None:
                raise SystemExit(f"{o.name} has no color to set.")
            cs.default_value = from_hex(e["value"])
        elif prop == "opacity":
            m = material(o)
            an, a = alpha_input(m)
            if a is None:
                raise SystemExit(f"{o.name} has no opacity to set.")
            if hasattr(m, "surface_render_method"):
                m.surface_render_method = "BLENDED"
            elif hasattr(m, "blend_method"):
                m.blend_method = "BLEND"
            tree = m.node_tree
            path = f'nodes["{an.name}"].inputs[{list(an.inputs).index(a)}].default_value'
            curves = [c for c in fcurves(tree) if c.data_path == path]
            if op in ("set", "key"):
                a.default_value = float(e["value"])
                if op == "key" or curves:
                    a.keyframe_insert("default_value", frame=frame)
            elif op == "unkey":
                a.keyframe_delete("default_value", frame=frame)
            elif op == "still":
                for c in curves:
                    fcurve_owner_remove(tree, c)
            elif op == "easing":
                ease(curves, frame, e["value"])
        else:
            path = PROPS[prop]
            curves = [c for c in fcurves(o) if c.data_path == path]
            if op in ("set", "key"):
                v = e["value"]
                v = [rad(x) for x in v] if prop == "rotation" else v
                setattr(o, path, v)
                if op == "key" or curves:
                    o.keyframe_insert(path, frame=frame)
            elif op == "unkey":
                o.keyframe_delete(path, frame=frame)
            elif op == "still":
                value = list(getattr(o, path))
                for c in curves:
                    fcurve_owner_remove(o, c)
                setattr(o, path, value)
            elif op == "easing":
                ease(curves, frame, e["value"])
        done += 1
    if save:
        bpy.ops.wm.save_mainfile()
    return {"applied": done}


def ease(curves, frame, name):
    interp, easing = EASE[name]
    for c in curves:
        for kp in c.keyframe_points:
            if int(round(kp.co[0])) == int(frame):
                kp.interpolation = interp
                kp.easing = easing
        c.update()


def fcurve_owner_remove(owner, curve):
    act = owner.animation_data.action
    try:
        act.fcurves.remove(curve)
        return
    except Exception:
        pass
    for layer in act.layers:
        for strip in layer.strips:
            for bag in strip.channelbags:
                if curve in list(bag.fcurves):
                    bag.fcurves.remove(curve)
                    return


def frames(opts):
    scn = bpy.context.scene
    r = scn.render
    os.makedirs(opts["dir"], exist_ok=True)
    r.resolution_percentage = max(5, min(100, int(round(r.resolution_percentage * float(opts.get("scale", 1))))))
    if opts.get("quick"):
        for engine in ("BLENDER_EEVEE_NEXT", "BLENDER_EEVEE"):
            try:
                r.engine = engine
                break
            except Exception:
                continue
        try:
            scn.eevee.taa_render_samples = 8
        except Exception:
            pass
    if opts.get("last"):
        scn.frame_end = min(scn.frame_end, int(opts["last"]))
    r.image_settings.file_format = "PNG"
    r.image_settings.color_mode = "RGBA" if r.film_transparent else "RGB"
    r.filepath = os.path.join(opts["dir"], "f_")
    bpy.ops.render.render(animation=True)
    return {"dir": opts["dir"], "first": scn.frame_start, "last": scn.frame_end, "fps": r.fps / (r.fps_base or 1)}


def main():
    cmd, blend, src, dst = argv()[:4]
    if os.path.normcase(os.path.abspath(bpy.data.filepath or "")) != os.path.normcase(os.path.abspath(blend)):
        bpy.ops.wm.open_mainfile(filepath=blend)
    data = json.load(open(src, encoding="utf-8")) if src and os.path.exists(src) else {}
    if cmd == "inspect":
        out = inspect()
    elif cmd == "apply":
        out = apply(data.get("edits", []))
    elif cmd == "frames":
        out = frames(data)
    else:
        raise SystemExit(f"Unknown command {cmd!r}.")
    json.dump(out, open(dst, "w", encoding="utf-8"), indent=1)


if __name__ == "__main__":
    main()
