"""Reelwright test render: a turning cube, a few small frames.

Runs inside Blender's own Python (bpy as a module, or `blender -b -P`). It
checks a helper end to end: the GPU renders, progress streams back, frames
come home. Progress lines are `RW_PROGRESS {json}`, which the worker forwards.

It also writes `render.json` beside the frames, saying which device Blender
was rendering on. Reelwright does not accept the render on an exit code: it
reads that file and requires every frame. A render that fell back to the
processor says so there, and is reported as a failed GPU check.

The worker makes the reserved GPU the only one this process can see
(CUDA_VISIBLE_DEVICES), so "every GPU Blender finds" is that one GPU.
"""
import argparse
import json
import math
import os
import sys
import time

import bpy

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else sys.argv[1:]
parser = argparse.ArgumentParser()
parser.add_argument("--out", required=True)
parser.add_argument("--frames", type=int, default=10)
parser.add_argument("--width", type=int, default=640)
parser.add_argument("--height", type=int, default=360)
args = parser.parse_args(argv)


def progress(frame, message):
    print("RW_PROGRESS " + json.dumps({"frame": frame, "total": args.frames, "message": message}), flush=True)


bpy.ops.wm.read_factory_settings(use_empty=False)
scene = bpy.context.scene
cube = bpy.data.objects.get("Cube")
if cube is None:
    bpy.ops.mesh.primitive_cube_add()
    cube = bpy.context.active_object
if scene.camera is None:
    bpy.ops.object.camera_add(location=(7.4, -6.9, 5.0), rotation=(math.radians(63.6), 0.0, math.radians(46.7)))
    scene.camera = bpy.context.active_object

scene.render.engine = "CYCLES"
device = "CPU"
device_names = []
setup_error = ""
try:
    prefs = bpy.context.preferences.addons["cycles"].preferences
    for kind in ("OPTIX", "CUDA"):
        prefs.compute_device_type = kind
        prefs.get_devices()
        found = [d for d in prefs.devices if d.type == kind]
        if found:
            for d in prefs.devices:
                d.use = d.type == kind
            scene.cycles.device = "GPU"
            device = kind
            device_names = [d.name for d in found]
            break
except Exception as error:  # reported below as a CPU fallback, never hidden
    setup_error = type(error).__name__

if device == "CPU":
    scene.cycles.device = "CPU"

scene.cycles.samples = 16
scene.cycles.use_denoising = False
scene.render.resolution_x = args.width
scene.render.resolution_y = args.height
scene.render.resolution_percentage = 100
scene.render.image_settings.file_format = "JPEG"
scene.render.image_settings.quality = 85
os.makedirs(args.out, exist_ok=True)

progress(0, f"Rendering on the GPU ({device})" if device != "CPU" else "Rendering on the CPU")
rendered = 0
for frame in range(1, args.frames + 1):
    cube.rotation_euler = (0.0, 0.0, math.radians(9.0 * (frame - 1)))
    scene.frame_set(frame)
    scene.render.filepath = os.path.join(args.out, f"frame_{frame:04d}.jpg")
    started = time.time()
    bpy.ops.render.render(write_still=True)
    rendered += 1
    progress(frame, f"{time.time() - started:.2f} s")

# What Blender was set to render with when the last frame finished.
report = {
    "device": device,
    "cycles_device": scene.cycles.device,
    "devices": device_names,
    "frames": rendered,
    "width": args.width,
    "height": args.height,
    "visible_gpus": os.environ.get("CUDA_VISIBLE_DEVICES", ""),
    "setup_error": setup_error,
}
with open(os.path.join(args.out, "render.json"), "w", encoding="utf-8") as handle:
    json.dump(report, handle)
