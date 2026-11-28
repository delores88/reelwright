"""Reelwright's live Blender viewer (0.5.4): Blender stays open on a shot and answers requests, one JSON
line in and one JSON line out, so the Studio's viewer can scrub, select and drag layers interactively.

Run:  blender -b shots/x.blend --python live.py   (or: python live.py <shot.blend> with the bpy module)

Requests (one JSON object per line on stdin):
  {"cmd": "frame", "frame": 24, "width": 960, "out": "C:/.../f.jpg"}   render one frame (EEVEE, quick)
  {"cmd": "boxes", "frame": 24}       each visible layer's outline in the frame (0..1, y down)
  {"cmd": "path", "object": "Title"}  the layer's position across the shot, in the frame
  {"cmd": "move", "object": "Title", "frame": 24, "to": [x, y]}   put the layer's center at a frame point
  {"cmd": "edits", "edits": [...]}    the same edits as shots.py apply, in memory
  {"cmd": "save"}                     save the scene;  {"cmd": "quit"}
Each answer is one JSON line starting with "@@" (Blender's own messages are ignored by the Studio).
"""
import json
import math
import os
import sys

import bpy
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Vector

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)


def say(obj):
    sys.stdout.write("@@" + json.dumps(obj) + "\n")
    sys.stdout.flush()


def quick(scn):
    for engine in ("BLENDER_EEVEE_NEXT", "BLENDER_EEVEE"):
        try:
            scn.render.engine = engine
            break
        except Exception:
            continue
    try:
        scn.eevee.taa_render_samples = 4
    except Exception:
        pass


def frame(req):
    scn = bpy.context.scene
    r = scn.render
    keep = (r.resolution_percentage, r.filepath, r.image_settings.file_format, r.engine)
    scn.frame_set(int(req["frame"]))
    full_w = r.resolution_x
    r.resolution_percentage = max(5, min(100, int(round(100 * float(req.get("width", 960)) / max(1, full_w)))))
    quick(scn)
    r.image_settings.file_format = "JPEG"
    r.image_settings.quality = 82
    r.filepath = req["out"]
    bpy.ops.render.render(write_still=True)
    r.resolution_percentage, r.filepath, r.image_settings.file_format = keep[0], keep[1], keep[2]
    try:
        r.engine = keep[3]
    except Exception:
        pass
    return {"out": req["out"]}


def screen(scn, cam, co):
    v = world_to_camera_view(scn, cam, co)
    return [v.x, 1 - v.y, v.z]


def boxes(req):
    scn = bpy.context.scene
    scn.frame_set(int(req["frame"]))
    cam = scn.camera
    out = []
    if cam is None:
        return {"boxes": out}
    deps = bpy.context.evaluated_depsgraph_get()
    for o in scn.objects:
        if o.type in ("CAMERA", "LIGHT", "LIGHT_PROBE") or o.hide_render:
            continue
        ev = o.evaluated_get(deps)
        pts = [screen(scn, cam, ev.matrix_world @ Vector(c)) for c in ev.bound_box]
        pts = [p for p in pts if p[2] > 0]
        if not pts:
            continue
        xs, ys = [p[0] for p in pts], [p[1] for p in pts]
        c = screen(scn, cam, ev.matrix_world.translation)
        out.append({"name": o.name, "x0": min(xs), "y0": min(ys), "x1": max(xs), "y1": max(ys), "cx": c[0], "cy": c[1]})
    return {"boxes": out}


def path(req):
    scn = bpy.context.scene
    o = bpy.data.objects.get(req["object"])
    cam = scn.camera
    if o is None or cam is None:
        return {"points": []}
    now = scn.frame_current
    pts = []
    step = max(1, (scn.frame_end - scn.frame_start) // 60)
    for f in range(scn.frame_start, scn.frame_end + 1, step):
        scn.frame_set(f)
        p = screen(scn, cam, o.matrix_world.translation)
        pts.append([f, p[0], p[1]])
    scn.frame_set(now)
    return {"points": pts}


def move(req):
    """Put the layer's center at a point of the frame, at its current depth from the camera."""
    scn = bpy.context.scene
    scn.frame_set(int(req["frame"]))
    o = bpy.data.objects[req["object"]]
    cam = scn.camera
    x, y = req["to"]
    # Depth of the object along the camera's view, then the world point at that depth under (x, y).
    cam_inv = cam.matrix_world.inverted()
    local = cam_inv @ o.matrix_world.translation
    depth = -local.z
    frame_pts = [Vector(p) for p in cam.data.view_frame(scene=scn)]  # at distance 1 (perspective) in camera space
    # view_frame order: top-right, bottom-right, bottom-left, top-left
    tr, br, bl, tl = frame_pts
    if cam.data.type == "ORTHO":
        px = bl.x + (tr.x - bl.x) * x
        py = tl.y + (bl.y - tl.y) * y
        target = cam.matrix_world @ Vector((px, py, local.z))
    else:
        dist = -tr.z
        px = (bl.x + (tr.x - bl.x) * x) / dist * depth
        py = (tl.y + (bl.y - tl.y) * y) / dist * depth
        target = cam.matrix_world @ Vector((px, py, -depth))
    if o.parent:
        target = o.parent.matrix_world.inverted() @ target
    o.location = target
    if any(c.data_path == "location" for c in fcurves(o)):
        o.keyframe_insert("location", frame=int(req["frame"]))
    return {"location": list(o.location)}


def main():
    a = sys.argv
    args = a[a.index("--") + 1:] if "--" in a else a[1:]
    if args and args[0].endswith(".blend") and os.path.normcase(os.path.abspath(bpy.data.filepath or "")) != os.path.normcase(os.path.abspath(args[0])):
        bpy.ops.wm.open_mainfile(filepath=args[0])
    global fcurves
    import shots  # the bridge's edits and helpers (shots.py beside this file)
    fcurves = shots.fcurves
    say({"ready": True, "file": bpy.data.filepath})
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
            cmd = req.get("cmd")
            if cmd == "frame":
                res = frame(req)
            elif cmd == "boxes":
                res = boxes(req)
            elif cmd == "path":
                res = path(req)
            elif cmd == "move":
                res = move(req)
            elif cmd == "inspect":
                res = shots.inspect()
            elif cmd == "edits":
                res = shots.apply(req.get("edits", []), save=False)
            elif cmd == "save":
                bpy.ops.wm.save_mainfile()
                res = {"saved": True}
            elif cmd == "quit":
                say({"bye": True})
                return
            else:
                res = {"error": f"unknown {cmd}"}
            say(res)
        except SystemExit as e:
            say({"error": str(e)})
        except Exception as e:  # keep serving after a bad request
            say({"error": f"{type(e).__name__}: {e}"})


fcurves = None
main()
