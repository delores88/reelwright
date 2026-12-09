# Settings reference (0.8.0)

Every value a Reelwright control sets, by the name it has in the film's files: what it does, its unit and range, its default, and the control that sets it. The film's chat reads this to set each clip's look, sound and fixes itself; the user then adjusts what they like in the docks. Reelwright writes this file and `TIMELINE.md` for its own version into every film it opens a chat for, at `.reelwright/reference/`.

## How a value is set

- **A clip in the edit:** in `edit/timeline.json` (format: `TIMELINE.md`), in the clip's `effects`. A dotted path is nested keys: `audio.cleanup` is `"effects": { "audio": { "cleanup": 0.6 } }`. A path starting `item.` is the item's own key: `item.speed` is the clip's `"speed"`.
- **Picture and sound are two clips.** Footage dropped on the edit is a clip on a video track linked (`link`) to a clip on an audio track. The Look and Fix values go on the video clip, the Mixer values on the audio clip.
- **Values out of range** are clamped when the edit renders. A key that's left out has its default.
- **Finish** (one clip, saved as a new file) uses the same names for the same controls. Its settings live in the Finish dock until Save; they aren't kept in a file the chat can change.

## Set by hand

An item's `effects` may hold `"set_by_hand": ["audio.cleanup", "exposure", "item.speed"]`: the paths of the values the user set by hand, sorted; the app leaves it out when it's empty (`TIMELINE.md` section 2). Those values are the user's:

- Keep `set_by_hand` as you read it, and the values it lists, when you write the effects again. Leaving the list out, or writing something that isn't a list, changes nothing in it: Reelwright puts it back, with the user's values.
- Leave a listed value as it is, unless the user asks for that change in the chat. Then change it and write the list without its path (`"set_by_hand": []` when it was the only one).
- When the chat writes the edit and changes or leaves out a listed value without taking its path off, Reelwright puts the user's value back and tells them.
- Everything not listed is the chat's to set.

## Look (the picture: the clip on a video track)

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `exposure` | Brighter or darker, in stops | -1..1 (one stop each way) | 0 | Look: Exposure |
| `contrast` | More or less contrast | -1..1 | 0 | Look: Contrast |
| `saturation` | More or less color | -1..1 (-1 is black and white) | 0 | Look: Saturation |
| `warmth` | Warmer (orange) or cooler (blue), quick | -1..1 | 0 | Look: Warmth |
| `log` | Converts log footage to normal color first | `null`, `"slog3_cine"` (Sony S-Log3 / S-Gamut3.Cine) or `"slog3"` (S-Log3 / S-Gamut3) | `null` | Look: Log footage |
| `color.lift` | Shadows wheel: pushes the shadows towards a color, and their level | `{ "r", "g", "b", "y" }`, each -1..1; `r`, `g`, `b` balance around 0, `y` is the level | all 0 | Look: Shadows wheel |
| `color.gamma` | Midtones wheel | as `color.lift` | all 0 | Look: Midtones wheel |
| `color.gain` | Highlights wheel | as `color.lift` | all 0 | Look: Highlights wheel |
| `color.curves.master` | Curve on all three channels (after theirs) | points `[[x, y], ...]`, each 0..1, left to right; none is a straight line | `[]` | Look: All curve |
| `color.curves.r` | Red curve | as `color.curves.master` | `[]` | Look: Red curve |
| `color.curves.g` | Green curve | as `color.curves.master` | `[]` | Look: Green curve |
| `color.curves.b` | Blue curve | as `color.curves.master` | `[]` | Look: Blue curve |
| `color.shadows` | Darker or brighter shadows | -1..1 | 0 | Look: Shadows |
| `color.highlights` | Darker (recovered) or brighter highlights | -1..1 | 0 | Look: Highlights |
| `color.temperature` | White balance: cooler or warmer | -1..1 (100 mireds at full) | 0 | Look: Temperature |
| `color.tint` | White balance: greener or more magenta | -1..1 (15% of green at full) | 0 | Look: Tint |
| `color.sharpen` | Sharpening | 0..1 | 0 | Look: Sharpen |
| `color.denoise` | Picture noise reduction | 0..1 | 0 | Look: Noise |
| `color.denoise_hq` | Slower, cleaner noise reduction | `true` / `false` | `false` | Look: Cleaner and slower |
| `color.lut` | A `.cube` LUT in the film, applied after the grade | its path in the film folder (`"assets/Film.cube"`), or `null` | `null` | Look: LUT |

## Fix (the picture: the clip on a video track)

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `motion.stabilize` | Steadies a shaky clip (in 8-bit) | 0 (off)..1 (as steady as a tripod allows) | 0 | Fix: Stabilize |
| `motion.blur` | Blurred boxes over the picture (faces, plates, screens) | a list of `{ "x", "y", "w", "h", "start", "end", "strength" }`: `x`, `y`, `w`, `h` are fractions of the frame (0..1 from the top left); `start`, `end` are seconds of the source (in Finish, of the clip), the whole clip when `end` isn't after `start`; `strength` 0..1 (1 leaves nothing readable) | `[]` | Fix: Blur boxes |

## Mixer (the sound: the clip on an audio track)

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `gain_db` | Level, before the leveller (adds to the clip's own `item.volume_db`) | dB, -60..24 (the fader runs -30..12) | 0 | Mixer: Volume |
| `fade_in` | Fade in | seconds, 0 for none (the Mixer goes to 10) | 0 | Mixer: Fade in |
| `fade_out` | Fade out | seconds, 0 for none (the Mixer goes to 10) | 0 | Mixer: Fade out |
| `loudness` | Levels the clip to a loudness | LUFS, -30..-5 (the Mixer offers -14 for most streaming, -16 for speech as the Voice preset, and -23 for broadcast), or `null` to keep its level | `null` | Mixer: Loudness |
| `audio.cleanup` | Noise reduction for voices | 0..1 | 0 | Mixer: Clean up |
| `audio.highpass` | Cuts rumble below a frequency | Hz, 20..400, or 0 for none (the Mixer offers 60, 80, 100, 120 and 150) | 0 | Mixer: Low cut |
| `audio.low_db` | Low shelf at 120 Hz | dB, -12..12 | 0 | Mixer: Low |
| `audio.mid_db` | Mid bell at 1.5 kHz | dB, -12..12 | 0 | Mixer: Mid |
| `audio.high_db` | High shelf at 6 kHz | dB, -12..12 | 0 | Mixer: High |
| `audio.compress` | Evens out the level, with make-up gain | 0..1 (threshold -10 to -30 dB, ratio 1.5:1 to 6:1) | 0 | Mixer: Compress |
| `audio.deess` | Softens harsh "s" sounds | 0..1 | 0 | Mixer: De-ess |

The Mixer's **Voice** button sets `audio` to `{ "cleanup": 0.35, "highpass": 80, "low_db": -2, "mid_db": 2, "high_db": 3, "compress": 0.5, "deess": 0.3 }` and `loudness` to -16.

## The item's own fields (Edit inspector)

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `item.speed` | A clip's speed (its sound keeps its pitch); set it on the clip and its linked sound alike | 0.05..20, 1 is the original (the Edit dock offers 0.25..4) | 1 | Edit: Speed |
| `item.volume_db` | A sound clip's own level, on top of the Mixer's `gain_db` | dB, -60..24 (the inspector goes -60..12) | 0 | Edit: Volume |
| `item.muted` | A sound clip is silent; a video clip is left out | `true` / `false` | `false` | Edit: Mute / Unmute; Mixer: Mute (on the sound clip) |
| `item.out` | Where a clip ends in its source; its length on the edit is `(out - in) / speed` | seconds of the source, after `in` | | Edit: dragging a clip's end, or a Speed that would run into the next clip (listed with `item.speed`) |
| `item.duration` | A title's or a picture's length | seconds, more than 0 | | Edit: Length |
| `item.text` | A title's text | text | | Edit: Text |
| `item.sub` | A title's second line | text | `""` | Edit: Second line |
| `item.style` | A title's style | `"lower"` (a name title), `"title"` or `"text"` | `"title"` | Edit: Style |
| `item.pos` | Where a title sits | `"tl"`..`"br"`: `t`, `m` or `b`, then `l`, `c` or `r` | `"bc"` | Edit: Place |
| `item.anim` | How a title comes in and goes | `"none"`, `"fade"` or `"slide"` | `"fade"` | Edit: Animation |
| `item.opacity` | A picture's opacity | 0..1 (the inspector goes in steps of 5%) | 1 | Edit: Opacity |
| `item.x` | Where a picture's or a video clip's box starts from the left; a video clip with no box fills the frame | the edit's pixels, 0..width | 0 | Edit: Place |
| `item.y` | Where the box starts from the top | the edit's pixels, 0..height | 0 | Edit: Place |
| `item.w` | The box's width; the picture fits inside it in its own shape, centred | the edit's pixels, more than 0 (a box past the frame is kept inside it) | | Edit: Size, Place |
| `item.h` | The box's height | the edit's pixels, more than 0 | | Edit: Size, Place |
| `item.source` | The file a clip or picture plays | its path from the film folder (`"assets/interview.mov"`) | | Edit: Use the original (on a file the chat made) |

## Finish only (one clip, in the Finish dock)

Finish's Look, Fix and Mixer are the tables above, with these too:

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `start` | Where the new version starts in the clip | seconds, or `null` for the clip's start | `null` | Finish: Trim In |
| `end` | Where it ends | seconds, or `null` for the clip's end | `null` | Finish: Trim Out |
| `mute` | The new version has no sound | `true` / `false` (its set_by_hand path is `item.muted`) | `false` | Mixer: Mute |
| `motion.speed` | Speed of the new version (a clip in the edit has `item.speed`) | 0.25..4, 0 or 1 is the original | 1 | Fix: Speed (Finish only) |
| `motion.smooth` | Smooth slow motion: in-between frames are made when slower than 1x | `true` / `false` | `false` | Fix: Smooth slow motion |
| `layers` | Titles, text and logos over the picture | a list, drawn by the Finish dock (in the edit, use title and image items) | `[]` | Finish: Layers |
| `format` | What the new version is saved as | `"h264"`, `"hevc10"`, `"prores_hq"`, `"prores_4444"` or `"dnxhr_hqx"` | `"h264"` | Finish: Save as |
| `gpu` | Encode H.264 and HEVC on the graphics card when it can | `true` / `false` | the app's choice | Use the graphics card |

## The edit as a whole (the top of `edit/timeline.json`)

| Path | What it does | Unit and range | Default |
|---|---|---|---|
| `fps` | The edit's frame rate | 1..240; 23.976, 29.97 and 59.94 are the NTSC rates | 30 |
| `width` | Picture width | pixels, 16..8192 | 1920 |
| `height` | Picture height | pixels, 16..8192 | 1080 |
| `sample_rate` | Sound sample rate | Hz, 8000..192000 | 48000 |

## Recorder (the film's `edit/recorder.json`)

The Recorder dock's camera and screen recorder (0.9.0) keeps its settings in `edit/recorder.json`, one JSON object. Set a value there and the open Recorder takes it; ask for a take with `record`. A take is kept in `assets/recordings/` as a constant-rate H.264/AAC MP4 (`camera-<time>.mp4`, `screen-<time>.mp4`) and placed on the edit at the playhead, on a new video track and audio track. With `screen_camera` the camera's clip has a box (`item.x`..`item.h`) in a corner over the screen: move or resize it there. The file's `set_by_hand` lists the settings the user picked in the dock, as an item's does: leave those as they are unless the user asks in the chat, then take the name off. The keys below the line the app writes for you to read; a change to them is put back. Opening a film writes nothing: the file is there once the Recorder's camera and screen tab has been used in this film, or once you write it (a missing file means every default).

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `source` | What a take records | `"camera"` (camera and microphone), `"screen"` (the screen and the microphone) or `"screen_camera"` (two files that start together) | `"camera"` | Recorder: Camera / Screen / Screen + camera |
| `camera` | Which camera | a name from `cameras`, or `null` for the first camera | `null` | Recorder: Camera |
| `microphone` | Which microphone | a name from `microphones`, `null` for Windows' default, or `"none"` for no microphone | `null` | Recorder: Microphone |
| `system_sound` | Record the computer's own sound with the screen | `true` / `false` | `false` | Recorder: The computer's sound too |
| `screen` | What Windows' picker opens on; the user still chooses in it | `"screen"` (the whole screen) or `"window"` | `"screen"` | Recorder: Share |
| `corner` | Where the camera sits over the screen | `"tl"`, `"tr"`, `"bl"` or `"br"` | `"br"` | Recorder: Camera corner |
| `record` | Start, stop or cancel a take; the app sets it back to `null` once done. A screen take waits for the user to choose in Windows' picker | `"start"`, `"stop"`, `"cancel"` or `null` | `null` | Recorder: Record, Stop, Cancel |
| `set_by_hand` | The settings the user picked in the dock | a list of the names above | `[]` | |
| `state` | What the Recorder is doing (written by the app) | `"idle"`, `"previewing"`, `"recording"` or `"saving"` | `"idle"` | |
| `cameras` | The cameras Windows lists (written by the app once the camera has been opened) | names | `[]` | |
| `microphones` | The microphones Windows lists (written by the app) | names | `[]` | |
| `last` | The last take's files (written by the app) | paths from the film folder | `[]` | |
| `said` | What happened last, in words (written by the app) | text | `""` | |

Windows' privacy settings (Settings > Privacy & security > Camera, Microphone) can keep the camera or the microphone from every desktop app. Reelwright says so and offers to open that page; it never changes the setting, and neither should the chat.

## The film's view (`edit/view.json`)

What the Scopes dock beside Look shows. Write it when the user asks to see the scopes or a particular scope ("show me the vectorscope", "put the parade beside the waveform"), and Reelwright shows it within a second. When the film opens, the scopes show what this file holds, and when the user changes them while the film is open, Reelwright writes what is on screen here, so read it to see what they're looking at. With no file, the scopes are as the user last left them in any film. The scopes show the frame at the playhead with its look, read each time the player stops; they change no picture or sound, and aren't listed in `set_by_hand`.

```json
{ "scopes": { "open": true, "count": 2, "panes": [
  { "kind": "waveform", "brightness": 1, "zoom": false },
  { "kind": "vectorscope", "brightness": 1, "zoom": false },
  { "kind": "parade", "brightness": 1, "zoom": false } ] } }
```

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `scopes.open` | Opens the Scopes dock (`true`) or closes it (`false`) | `true` / `false` | open in Manual, closed in Auto | Docks > Scopes |
| `scopes.count` | How many scopes show side by side, from the left | 1, 2 or 3 | 2 | Scopes: 1 2 3 |
| `scopes.panes[i].kind` | The scope in pane `i` (0 is the left) | `"waveform"`, `"parade"` (RGB parade), `"vectorscope"`, `"histogram"` (luma filled, red, green and blue as lines) | waveform, vectorscope, parade | the pane's picker |
| `scopes.panes[i].brightness` | How bright the pane's trace is drawn | 0.5..4, 1 as read | 1 | the pane's brightness slider |
| `scopes.panes[i].zoom` | The vectorscope at twice the scale: the middle half of the circle, where most footage sits | `true` / `false` | `false` | 2× |

Give only what you change: a value left out, or a pane left out, stays as it is; an unknown scope or a count outside 1..3 is passed over, and a brightness outside 0.5..4 is brought into it. Three panes are always kept, so a count of 2 keeps the third pane's choice for later.

## Never baked into a file

When a value above does what's asked, set it. Don't process footage with ffmpeg into a new file for a grade, noise reduction, loudness, a speed change or stabilizing: the user can't see or undo that in the docks. Never overwrite, replace or delete an original in `assets/`. The originals there are read-only on purpose: don't clear that or force past it. When there's no setting for what's asked, write the result as a new file next to the original and record what was done in `<new file>.made.json`:

```json
{ "from": "assets/interview.mov", "what": "Removed the hum at 50 Hz with ffmpeg's bandreject" }
```

Keep the new file's timing the same as the original's, so the clip's `in` and `out` fit both. The Edit inspector then shows the clip as made by the chat from its original, with "Use the original": it puts the clip (and its linked sound or picture on the same file) back on the original and lists `item.source` as set by hand.
