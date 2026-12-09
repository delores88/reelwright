# Editable shots (0.5.4): After Effects-style edits on what the chat animates, with Blender

**The owner, Nov 27:** "Yes that's what the next release should have. Editable animations. I get that you can't edit rendered shit. Add controls like those in premier pro to enable the edits."

A rendered MP4 is pixels; its text, moves and 3D can't be edited. So animated shots stay **live Blender scenes** in the film, and Reelwright edits those scenes and renders them again.

## The shot

- The chat builds each animated shot as a Blender scene in the film folder: `shots/<shot>.blend`. It renders the shot to `out/<shot>.mp4`.
- Objects carry plain names the user will recognize ("Title", "Logo", "Lower third", "Camera"). Motion is keyframed.
- The film guide (rw-agents `GUIDE`) asks chats to work this way, so every film made by a chat gets editable shots.
- Before Reelwright changes a shot, the previous scene is kept as `shots/.versions/<shot>-N.blend`, so any edit can be undone.

## The bridge (rw-studio `shots`, Python inside Blender)

Blender runs headless: `blender -b shots/x.blend --python bridge.py -- <command> <in.json> <out.json>`. Reelwright's pinned Blender (rw-blender, 4.5.16) is used, or the user's own Blender (`RW_BLENDER_EXE`).

- **inspect** returns the shot's frame range, fps and size, and each object with:
  - its name, type and visibility;
  - its text (text objects) and color (base or emission color);
  - Position, Rotation (degrees), Scale and Opacity, with the keyframes of each: frame, value and easing.
- **apply** takes a list of edits and saves the scene:
  - set a property at a frame (it becomes a keyframe if the property is animated, otherwise a constant);
  - add or remove a keyframe, or set its easing (Linear, Ease in, Ease out, Ease in and out, Hold);
  - set text, color or visibility.
- **preview** renders a quick low-resolution EEVEE version to `work/previews/<shot>-preview.mp4`.
- **render** renders the shot at full quality to a new `out/<shot>-vN.mp4`. The original render is never overwritten.

## The Studio (Premiere Pro's Effect Controls, for Blender shots)

- **Shots:** a film's editable shots are listed in the Scenes dock and under the film in the project panel. Selecting one plays its latest render or preview in the player, with the time strip in the shot's frames.
- **Effect Controls dock:**
  - The shot's objects, each with an eye toggle.
  - For the selected object, grouped like Premiere:
    - **Motion:** Position, Scale, Rotation.
    - **Opacity.**
    - **Text and Color** (for text objects).
  - Each row has:
    - a stopwatch to animate the property or not;
    - value fields you drag or type into;
    - previous, add or remove, and next keyframe buttons;
    - a small keyframe track with diamonds. Right-clicking a diamond sets its easing.
- **Time strip:** the selected object's keyframes show as diamonds.
- **Update preview** renders the quick version. **Render shot** makes the final version.

## Order of work

1. The bridge (inspect, apply, preview, render) and its tests on a generated scene.
2. Studio state and commands: list shots, inspect, apply, preview, render.
3. The Effect Controls dock, keyframe diamonds, and the shots in the Scenes dock and project panel.
4. Set up Blender when it's missing (pinned component, or the user's own install).
5. The guide change, so chats build editable shots.

## Interactive editing (the owner: "Figured it would be more interactive")

A form that re-renders after every change isn't After Effects. The editor works in the viewer:

- **Live Blender viewer** (`blender/live.py`): Blender stays open on the shot and answers one JSON line per request.
  - `frame`: renders one quick EEVEE frame (JPEG at the viewer's width).
  - `boxes`: each layer's outline, projected through the shot's camera.
  - `path`: a layer's position over the shot, drawn as its motion path.
  - `move`: puts a layer's center at a point of the frame, at its depth from the camera, and keyframes it if it's animated.
  - `edits`: the same edits as `shots.py`, in memory.
  - `save`.
  - Measured on the build PC (bpy 4.5, RTX 4090): 0.7 s to open, 14 s for the first frame (shader compile, once), then 0.6–0.7 s per frame at 960 px. Outlines take 1 ms, a move is exact and instant, a 48-point path takes 3 ms.
- **Studio (next):**
  - The Rust side keeps one live process per shot (like `live.rs`). The viewer shows the latest frame, rendered at a smaller size while dragging.
  - Click a layer's outline to select it. Drag it to move. Corner handles scale it; a handle above it rotates it.
  - The selected layer's motion path shows as a dotted line, with its keyframes as dots.
  - Scrubbing the timeline asks for frames, debounced. Save writes the scene (the previous version is kept) and Render makes the final.
