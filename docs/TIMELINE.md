# The edit timeline (0.7.0 contract)

Reelwright 0.7.0 adds a real multi-track timeline that the film's chat and the user edit together. This file is the contract every part builds against: the file format, the app commands, rendering and interchange. Change it only on main, and tell the other branches.

## 1. One file, two editors

A film's edit lives in `edit/timeline.json` inside the film folder. The chat edits it with its own tools (it is plain JSON; the chat GUIDE points to this document), and the Studio edits it through the commands in section 3. The Studio watches the file and reloads when it changes; a save carries the revision it started from and is refused when the file changed since (the user is told and the edit reloads). Every save first copies the previous file to `edit/.versions/timeline-<n>.json`, so Undo and "what did the chat change" both work.

## 2. Format (version 1)

Times are seconds as JSON numbers; rendering and interchange snap them to frames at the timeline's `fps`. Paths are relative to the film folder (`assets/...`, `out/...`, `shots/...`).

```json
{
  "version": 1,
  "fps": 30,
  "width": 1920,
  "height": 1080,
  "sample_rate": 48000,
  "tracks": [
    { "id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "items": [] },
    { "id": "A1", "kind": "audio", "name": "A1", "muted": false, "locked": false, "items": [] }
  ],
  "markers": [{ "at": 12.5, "name": "Chorus", "color": "blue" }]
}
```

`fps` may be fractional (29.97 is written 29.97 and means 30000/1001; 23.976 means 24000/1001; 59.94 means 60000/1001). Video tracks stack bottom to top in order (V1 lowest); audio tracks mix.

An item is one of:

- **clip**: `{ "id", "kind": "clip", "source": "assets/A001.mov", "in": 2.0, "out": 6.5, "at": 10.0, "speed": 1.0, "volume_db": 0, "muted": false, "link": "<id of its audio or video partner, or null>", "transition_in": { "type": "dissolve", "duration": 0.5 } | null, "effects": {} }`. `in`/`out` are source times; the item occupies `at` to `at + (out - in) / speed` on the timeline. A video clip's sound comes from a linked clip on an audio track (dropping footage creates both, linked).
- **title**: `{ "id", "kind": "title", "text", "sub", "style": "lower|title|text", "pos": "bc", "at", "duration", "anim": "none|fade|slide" }`, drawn the way Finish's Layers draws them.
- **image**: `{ "id", "kind": "image", "source", "at", "duration", "x", "y", "w", "h", "opacity" }` (logos, stills, watermarks).

`effects` uses the same names as Finish's `Edits` (exposure, contrast, saturation, warmth, log, gain_db, fade_in, fade_out, loudness) plus whatever the 0.8.0 effects module adds (it extends this object; unknown keys are kept and ignored).

**Set by hand (ARCHITECTURE D17).** The film's chat sets every value; a value the user sets by hand stays theirs. Any item's `effects` may hold `"set_by_hand": ["gain_db", "exposure", "item.speed"]`: a sorted list of dotted paths, left out when empty. A path mirrors the effects JSON (`exposure`, `loudness`, and from 0.8.0 `color.gain`, `audio.cleanup`, `motion.stabilize`); `item.` and a key names the item's own field (`item.speed`, `item.volume_db`, `item.muted`, `item.text`, `item.duration`, `item.out`). A title or an image gets an `effects` object only to hold this list. Finish keeps the same list in its `Edits.set_by_hand`. The chat leaves a listed value as it is unless the user asks for that change in the chat; then it changes the value and takes the path off the list. 0.7.0 reads and keeps the list; the docks fill it from 0.8.0.

Items on one track don't overlap except inside a transition; gaps are black or silence.

## 3. App commands (Tauri)

All take `path` (the film, as the Library gives it) and return `StudioError` on refusal.

| Command | Arguments | Returns |
|---|---|---|
| `timeline_get` | `path` | `{ timeline, revision }` (`timeline` null when the film has none yet) |
| `timeline_save` | `path, timeline, base` | `{ revision }`; refused with "The edit changed since you opened it" when `base` is stale |
| `timeline_new` | `path, from` (`"clips"` for the film's chat-made clips in order, `"assets"`, or `"empty"`) | `{ timeline, revision }` |
| `timeline_render` | `path, quality` (`"preview"` 960 px veryfast, or `"final"`), `format` (Finish's `Format`) | the output path, film-relative; progress as `timeline-progress { pct }` |
| `timeline_export` | `path, to` (`"otio"`, `"fcpxml"`, `"xml"` for Premiere's FCP7 XML, `"edl"`) | the written file, film-relative, in `out/` |
| `timeline_import` | `path, file` (`.otio`, `.fcpxml`, `.xml`, `.edl` in the film) | `{ timeline, revision }` |
| `timeline_undo` | `path` | `{ timeline, revision }` from the newest version |
| `transcript_words` | `path, source` | `[{ "w": "word", "s": start, "e": end }]` for a clip, from the asset index's transcript |

The Studio watches `edit/timeline.json` and emits `timeline-changed { path, revision }` when someone else (the chat) writes it.

## 4. Rendering

`rw_studio::timeline::render` renders the picture in windows of a few clips each, one ffmpeg per window, so memory follows what is on screen rather than how long the edit is (an ffmpeg frees a clip's decoder only when it ends). In a window each clip is an `-i` input (seeked with `-ss`, turned upright like any ffmpeg input), trimmed (`trim`, `setpts`, speed by `setpts`), its effects applied with the same filter builders Finish uses, and placed at `at` over a black canvas of the timeline size (`overlay` with `enable`, `xfade` for transitions); titles and images are overlays too. No window boundary falls inside a dissolve or a fade in, and a clip or title cut by one keeps its own times, so the joins change no frame. Each window writes raw frames into one encoder, through pipes that hold 16 MB (a 4K 10-bit frame is 25 MB; the usual 64 KB pipe slowed a 4K final), and the next window starts while one plays, so at most two run at once. The sound is one ffmpeg before them: audio tracks trimmed (`atrim`, speed by `atempo`), `adelay`ed and `amix`ed, saved raw. The encoder makes the file like Finish (H.264 for preview and delivery, or the chosen master format). The preview render is what the player shows; a final render goes to `out/`.

## 5. Interchange

Written natively in Rust (no Python): OpenTimelineIO JSON (`.otio`, which DaVinci Resolve imports and exports), Final Cut Pro X FCPXML 1.10, Premiere Pro's FCP7 XML (`xmeml`), and CMX 3600 EDL (one video track). Media references are absolute paths to the film's files, so the other editor relinks nothing. Import reads `.otio` and FCPXML fully, and EDL video events. Tests round-trip each format and check clip times to the frame.

Timecode: source times in OTIO, FCPXML and the EDL are in each file's own timecode when its camera wrote one (ffmpeg's `timecode` tag), as Resolve, Final Cut and Premiere read them; Premiere's XML counts from the file's start. For a file at another rate than the edit, the EDL keeps the timecode's digits (an EDL has one rate), and OTIO and FCPXML keep its start in seconds. EDL import takes the whole hours before the first event off the record side (Resolve and Premiere start sequences at 01:00:00:00), or all the time before it when it is more than ten minutes past the hour (bars and a slate before the programme); and each file's start timecode off the source side, unless the source times count from the file's start or wrap past midnight. A drop-frame header applies to a file's source times only when its camera's timecode is drop-frame too, or unknown. OTIO import takes the media's `available_range` start off. The EDL is always written non-drop-frame, so a drop-frame camera timecode is written frame-exact in NDF digits.

## 6. Transcript editing

A clip's words come from the asset index's transcript. Selecting words and pressing Delete (or "Remove filler words", "Remove silences longer than ...") turns the clip into several clips on the timeline that skip those ranges, with short audio fades at the joins. It edits the same timeline file.
