"""Preflight port of coplanar_check.py from the author's earlier explainer tooling.

Same thresholds, evaluated geometry, axis-aligned projected bounding boxes and
opposite-facing inclusion. Stop at the first offending pair before rendering.
"""
import bpy


def visible_faces():
    groups = [[], [], []]
    for inst in bpy.context.evaluated_depsgraph_get().object_instances:
        obj = inst.object
        orig = obj.original
        if obj.type not in ("MESH", "CURVE", "FONT", "SURFACE"):
            continue
        if orig.hide_render or not inst.show_self or orig.color[3] < 0.01:
            continue
        world = inst.matrix_world.copy()
        if max(abs(v) for v in world.to_scale()) < 0.002:
            continue
        try:
            mesh = obj.to_mesh()
        except RuntimeError:
            continue
        if mesh is None:
            continue
        try:
            transform = world.to_3x3().inverted_safe().transposed()
            # Persistent IDs distinguish placements of the same object.
            key = (orig.name_full, tuple(inst.persistent_id))
            for face in mesh.polygons:
                normal = transform @ face.normal
                if normal.length == 0:
                    continue
                normal.normalize()
                axis = max(range(3), key=lambda i: abs(normal[i]))
                if abs(normal[axis]) < 0.999:
                    continue
                points = [world @ mesh.vertices[v].co for v in face.vertices]
                u, v = [n for n in range(3) if n != axis]
                lo = (min(p[u] for p in points), min(p[v] for p in points))
                hi = (max(p[u] for p in points), max(p[v] for p in points))
                area = (hi[0] - lo[0]) * (hi[1] - lo[1])
                if area >= 0.000004:
                    center = sum(p[axis] for p in points) / len(points)
                    groups[axis].append((center, lo, hi, area, key))
        finally:
            obj.to_mesh_clear()
    return groups


def first_pair():
    for axis, faces in enumerate(visible_faces()):
        faces.sort(key=lambda face: face[0])
        for i, (center, lo, hi, area, key) in enumerate(faces):
            j = i + 1
            while j < len(faces) and faces[j][0] - center < 0.003:
                other_center, other_lo, other_hi, other_area, other_key = faces[j]
                j += 1
                if key == other_key:
                    continue
                width, height = [
                    min(hi[k], other_hi[k]) - max(lo[k], other_lo[k]) for k in (0, 1)
                ]
                overlap = width * height
                if min(width, height) <= 0.0001 or overlap < max(0.2 * min(area, other_area), 0.00002):
                    continue
                return {"a": key[0], "b": other_key[0], "axis": "XYZ"[axis],
                        "gap_mm": (other_center - center) * 1000,
                        "overlap_cm2": overlap * 10000}
    return None
