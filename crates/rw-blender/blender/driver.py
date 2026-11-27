"""Runs only in the pinned Blender's embedded Python."""
import json
import math
import sys
import time
import traceback
from pathlib import Path

import bpy

# Both files are staged by the Rust parent in its private working directory.
from importlib.util import module_from_spec, spec_from_file_location

def load_overlap():
    spec = spec_from_file_location("rw_overlap", Path(__file__).with_name("overlap.py"))
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def event(kind, **data):
    events.write(json.dumps({"kind": kind, **data}, allow_nan=False) + "\n")
    events.flush()


BACKENDS = ("OPTIX", "CUDA", "HIP", "ONEAPI")


def inventory():
    prefs = bpy.context.preferences.addons["cycles"].preferences
    devices = [{"backend": "CPU", "name": "CPU", "id": "CPU"}]
    for backend in BACKENDS:
        try:
            prefs.compute_device_type = backend
            for device in prefs.get_devices_for_type(backend):
                if device.type == backend:
                    devices.append({"backend": backend, "name": device.name, "id": device.id})
        except (TypeError, RuntimeError) as exc:
            event("backend_unavailable", backend=backend, reason=str(exc))
    return devices


def select_device(device):
    prefs = bpy.context.preferences.addons["cycles"].preferences
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    if device["backend"] == "CPU":
        scene.cycles.device = "CPU"
        return
    prefs.compute_device_type = device["backend"]
    devices = prefs.get_devices_for_type(device["backend"])
    selected = False
    for entry in devices:
        entry.use = entry.id == device["id"] and entry.type == device["backend"]
        selected |= entry.use
    if not selected:
        raise ValueError("Cycles device disappeared: " + device["id"])
    scene.cycles.device = "GPU"


def make_turntable():
    scene = bpy.context.scene
    bpy.ops.object.select_all(action="SELECT")
    bpy.ops.object.delete(use_global=False)
    bpy.ops.mesh.primitive_cube_add()
    cube = bpy.context.object
    cube.name = "Turntable subject"
    mat = bpy.data.materials.new("Cobalt")
    mat.diffuse_color = (0.08, 0.22, 0.72, 1)
    cube.data.materials.append(mat)
    bpy.ops.object.camera_add(location=(4, -6, 4))
    camera = bpy.context.object
    camera.rotation_euler = (-camera.location).to_track_quat("-Z", "Y").to_euler()
    scene.camera = camera
    scene.world.color = (0.15, 0.15, 0.15)
    bpy.ops.object.light_add(type="AREA", location=(1, -3, 6))
    light = bpy.context.object
    light.rotation_euler = (-light.location).to_track_quat("-Z", "Y").to_euler()
    light.data.energy = 600
    light.data.shape = "DISK"
    light.data.size = 4
    return cube


def render_once():
    result = bpy.ops.render.render(write_still=False)
    if "FINISHED" not in result:
        raise RuntimeError(f"Cycles render returned {result}")


def choose(devices, requested):
    if requested == "auto":
        if len(devices) == 1:
            return devices[0]
        scene = bpy.context.scene
        scene.render.resolution_x, scene.render.resolution_y = 320, 180
        scene.render.resolution_percentage = 100
        scene.cycles.samples = 2
        times = []
        for device in devices:
            try:
                select_device(device)
                render_once()  # Warm up the Cycles kernel before measuring.
                started = time.perf_counter()
                render_once()
                seconds = time.perf_counter() - started
                event("benchmark", device=device, seconds=seconds)
                times.append((seconds, device))
            except (RuntimeError, ValueError) as exc:
                event("benchmark_failed", device=device, reason=str(exc))
        if not times:
            raise RuntimeError("no device completed the scene benchmark")
        return min(times, key=lambda pair: pair[0])[1]
    matches = [d for d in devices if requested == d["backend"] or
               requested == d["backend"] + ":" + d["id"]]
    if len(matches) != 1:
        available = ", ".join(f'{d["backend"]}:{d["id"]} ({d["name"]})' for d in devices)
        raise ValueError(f"device {requested!r} is missing or ambiguous. Available devices: {available}")
    return matches[0]


def run():
    if bpy.app.version[:3] != (4, 5, 16):
        raise RuntimeError(f"unexpected Blender build {bpy.app.version_string}")
    if request["mode"] == "devices":
        event("devices", devices=inventory())
        return
    shot = request["shot"]
    if shot["template"] == "blend":
        bpy.ops.wm.open_mainfile(filepath=str(root / "template.blend"), use_scripts=False)
        # A private copy of one self-contained file binds resume to all inputs.
        bundled = Path(bpy.utils.system_resource("DATAFILES")).resolve()
        external = bpy.utils.blend_paths(absolute=True, packed=False)
        if any(p and not Path(p).resolve().is_relative_to(bundled) for p in external):
            raise ValueError("template has external dependencies; pack them before rendering")
        cube = None
    else:
        cube = make_turntable()
    scene = bpy.context.scene
    if scene.camera is None:
        raise ValueError("template has no render camera")
    scene.render.engine = "CYCLES"
    scene.render.use_sequencer = False
    scene.render.use_compositing = False
    scene.cycles.use_denoising = False
    thread_limit = request.get("threads")
    scene.render.threads_mode = "AUTO" if thread_limit is None else "FIXED"
    if thread_limit is not None:
        scene.render.threads = thread_limit
    event("threads", mode=scene.render.threads_mode, limit=thread_limit)
    def pose(frame):
        scene.frame_set(frame)
        if cube is not None:
            cube.rotation_euler.z = math.radians(frame * 2)
            bpy.context.view_layer.update()

    overlap = load_overlap()
    for frame in range(shot["first"], shot["last"] + 1):
        pose(frame)
        hits = overlap.first_pair()
        if hits:
            event("overlap", frame=frame, **hits)
            raise ValueError("coplanar overlap on frame " + str(frame))
    event("gate_passed", frames=shot["last"] - shot["first"] + 1)
    if not request["frames"]:
        return
    devices = inventory()
    event("devices", devices=devices)
    device = choose(devices, request["device"])
    select_device(device)
    event("selected", device=device)
    scene.render.resolution_x, scene.render.resolution_y = shot["width"], shot["height"]
    scene.render.resolution_percentage = 100
    scene.render.use_border = False
    scene.cycles.samples = shot["samples"]
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGB"
    scene.render.image_settings.color_depth = "8"
    scene.render.image_settings.compression = 15
    for frame in request["frames"]:
        pose(frame)
        started = time.perf_counter()
        scene.render.filepath = str(root / f"frame-{frame}.png")
        if "FINISHED" not in bpy.ops.render.render(write_still=True):
            raise RuntimeError(f"Cycles failed frame {frame}")
        event("frame", frame=frame, seconds=time.perf_counter() - started, device=device)


if __name__ == "__main__":
    root = Path(__file__).resolve().parent
    request = json.loads((root / "request.json").read_text("utf-8"))
    with (root / "events.jsonl").open("a", encoding="utf-8") as events:
        try:
            run()
            event("done")
        except Exception as exc:
            event("error", message=str(exc), detail=traceback.format_exc(limit=5))
            raise
