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

- **clip**: `{ "id", "kind": "clip", "source": "assets/A001.mov", "in": 2.0, "out": 6.5, "at": 10.0, "speed": 1.0, "volume_db": 0, "muted": false, "link": "<id of its audio or video partner, or null>", "transition_in": { "type": "dissolve", "duration": 0.5 } | null, "effects": {} }`. `in`/`out` are source times; the item occupies `at` to `at + (out - in) / speed` on the timeline. A video clip's sound comes from a linked clip on an audio track (dropping footage creates both, linked). A video clip may also carry `x`, `y`, `w` and `h`, pixels in the edit's frame as an image's are (0.9.0): it is then drawn fitted into that box, kept inside the frame, over the tracks under it, instead of filling the frame. The Recorder puts a webcam take recorded with the screen there, picture-in-picture in a corner; the Edit inspector's Place and Size move and resize it (`item.x` and `item.w` in `set_by_hand`), and leaving out all four fills the frame again. A video clip may carry `crop`: `{ "x", "y", "w", "h" }`, fractions of the source picture (0..1 from its top left), the part of it the clip shows (0.9.2): it is cut out before the clip is scaled to the frame (or its box), so a portrait short shows one window of a wide source. A window not inside the picture, or with no size, is none; leaving `crop` out shows the whole picture. `rw timeline short` sets one window on every clip of a short.
- **title**: `{ "id", "kind": "title", "text", "sub", "style": "lower|title|text", "pos": "bc", "at", "duration", "anim": "none|fade|slide" }`, drawn the way Finish's Layers draws them.
- **image**: `{ "id", "kind": "image", "source", "at", "duration", "x", "y", "w", "h", "opacity" }` (logos, stills, watermarks).

`effects` uses the same names as Finish's `Edits` (exposure, contrast, saturation, warmth, log, gain_db, fade_in, fade_out, loudness) plus whatever the 0.8.0 effects module adds (it extends this object; unknown keys are kept and ignored). 0.8.0 adds `color` (wheels, curves, tone, white balance, noise, sharpen, `lut`: a `.cube` in the film), `audio` (cleanup, low cut, EQ, compressor, de-esser) and `motion` (`stabilize`, `blur` boxes timed in source seconds). `motion.speed` and `motion.smooth` are Finish's only: a timeline clip's speed is its own `speed`, so the render ignores them. `SETTINGS.md`, next to this file, lists every one of these settings with its unit, range, default and the control that sets it.

**Set by hand (ARCHITECTURE D17).** The film's chat sets every value; a value the user changes in Look, Mixer, Fix or the Edit inspector stays theirs. Any item's `effects` may hold `"set_by_hand": ["audio.cleanup", "color.gain", "item.speed"]`: a sorted list of dotted paths, which the app leaves out when it's empty. A write that leaves it out, or writes something that isn't a list (`null`, a string), changes nothing in it: the app puts the list back, with the user's values (0.8.3). To take the last path off, write `"set_by_hand": []`. A path mirrors the effects JSON (`exposure`, `color.curves.r`, `motion.stabilize`, `audio.deess`); `item.` and a key names the item's own field (`item.speed`, `item.muted`, `item.text`, `item.duration`). A title or an image gets an `effects` object only to hold this list. The app adds a path when the user's change lands, Undo takes it off with the change, and "Let the AI set this" (or Back in Auto's "Let Auto choose") takes it off and keeps the value. The values stay where they always are; the list only says whose they are. When the chat writes the edit and changes a value while its path is still listed, the app puts the user's value back. It puts back a clip's values, with its linked half's, together when the edit stays valid with them, otherwise one at a time. A value the edit can't take back stays the chat's and is said with the reason, which names clips as the docks do (`B.mov at 00:00:03:00`): a speed that would overlap the next clip is one. A speed change in the inspector that trims the clip's end lists `item.out` with `item.speed`, on the clip and its linked half, and those go back together or not at all, so a clip never plays one party's speed to the other's end and its picture and sound keep one speed. A path the chat's write took off a list it wrote is the chat's from then on, and is said too. The app can't tell that from a write based on an older read that has a list without the user's newest path: that path is released too, and said. The comparison is always with the last edit the app could read, so a torn write or a missing file in between doesn't turn protection off. The put-back is written to a temporary file, the edit is read again, and only then is the file replaced, so a newer write from the chat is never overwritten. While another program holds the edit open, the app tries again for about a second, reading it again before each try. Still held, the user is told, and the values go back once it's let go, even when the user saves from the docks in between. The app says all of this with the `rw-kept-by-hand` event, `{ "path": "<film>", "kept": [{ "item", "field", "value" }], "not_kept": [{ "item", "field", "value", "why" }], "released": [{ "item", "field", "value", "changed" }], "replaced": [{ "item", "kind", "fields" }] }`, and as one quiet line each in the dock it concerns. `replaced` is an item with hand-set values whose id is gone, removed or replaced: the app doesn't match items by source and time. Undo takes back the chat's whole write. Finish keeps the same list in its `Edits.set_by_hand`.

Items on one track don't overlap except inside a transition; gaps are black or silence.

## 3. App commands (Tauri)

All take `path` (the film, as the Library gives it) and return `StudioError` on refusal.

| Command | Arguments | Returns |
|---|---|---|
| `timeline_get` | `path` | `{ timeline, revision, can_undo, not_kept }` (`timeline` null when the film has none yet; `not_kept` below) |
| `timeline_save` | `path, timeline, base` | `{ revision, can_undo, not_kept }`; refused with "The edit changed since you opened it" when `base` is stale |
| `timeline_new` | `path, from` (`"clips"` for the film's chat-made clips in order, `"assets"`, or `"empty"`) | `{ timeline, revision, can_undo, not_kept }` |
| `timeline_render` | `path, quality` (`"preview"` 960 px veryfast, or `"final"`), `format` (Finish's `Format`), `gpu` (optional, default false: save a final on the graphics card) | the output path, film-relative; progress as `timeline-progress { pct }` |
| `timeline_export` | `path, to` (`"otio"`, `"fcpxml"`, `"xml"` for Premiere's FCP7 XML, `"edl"`) | the written file, film-relative, in `out/` |
| `timeline_import` | `path, file` (`.otio`, `.fcpxml`, `.xml`, `.edl` in the film) | `{ timeline, revision, can_undo, not_kept }` |
| `timeline_undo` | `path` | `{ timeline, revision, can_undo }` from the newest version, plus `took_back` and `took_back_revision`: the edit the file held just before (null when that wasn't an edit) and its revision, which the Edit dock's Redo saves again; refused with "Nothing to undo" when there is none, and with "Undo can't open the earlier edit" when the newest is there but can't be opened, another program having it open or a folder by its name (Undo doesn't skip it; the answer's `fix` says what to do) |
| `transcript_words` | `path, source` | `[{ "w": "word", "s": start, "e": end }]` for a clip, from the asset index's transcript |

`revision` is the SHA-256 of what the edit says: an edit this Reelwright can read is hashed as its model writes it (every key it knows, maps in key order, a whole number as an integer however it is written: `1`, `1.0` or `1e0`), so the same edit always has the same revision however its file is laid out (0.8.2: it was the file's bytes, so the chat writing the edit as it already was, compact or with its fields in another order, was "The chat changed the edit" with an Undo step that changed nothing). A file it can't read as an edit is hashed as its bytes. `can_undo` (also in `transcript_cut`'s answer) says whether Undo has an earlier edit to put back now: a kept version in `edit/.versions` that this Reelwright can read, or one that is there but can't be opened (another program has it open, or it is a folder), where Undo stops and says so rather than skip it. A version that isn't there (gone since Undo listed them, or a link to nothing) is no step back: Undo passes it by, once, and can_undo leaves it out the same way. One this Reelwright can't read as an edit is set aside as `unreadable-timeline-<n>.json`; when Windows won't let it be moved (another program has it open), Undo passes it by where it is, as can_undo does (0.8.2: Undo stopped there with the move's error while Undo stayed on). A film's first edit, the Studio's or the chat's, has none. The Edit dock offers Undo only when the last answer said so, and reads the edit again when Undo is refused.

Undo takes back the newest change, whoever made it. When that is a change the chat made that the dock hasn't shown yet (Undo came before the watcher's report), no version keeps it, so `took_back` is the only copy: the dock's Redo saves it again, and the dock says Undo took back a change the chat had just made. It is that change as the watcher would have taken it in, with the user's hand-set values it changed put back while their paths are listed, and a `set_by_hand` list it left out put back (section 2), so Redo never saves the chat's value over a pinned one or drops a pin (0.8.2: it saved the chat's write as it was, and the pin stayed on the chat's value; 0.8.3: a write without the list lost the clip's pins); `took_back_revision` stays the file's. A `took_back_revision` other than the one the dock last had is how it tells. The watcher's report of that change, if it comes after Undo, changes nothing.

An edit that should be kept as a version and can't be (a write in `edit\.versions` fails: Windows refuses it, the disk is full) is never dropped (0.8.2). The edit before the chat's change, or before a save, is held by the Studio instead, as Undo's newest step: Undo puts it back first, and the next keep puts held edits into `edit/.versions` before anything newer, so the versions stay in order. Held edits live only while Reelwright is open, so the answer that held one says so in `not_kept` (in `timeline_get`, `timeline_save`, `timeline_new`, `timeline_import`, `transcript_cut` and `timeline-changed`; null otherwise), and the Edit dock and the Transcript panel show those words, for example: "Your edit from before the chat's change couldn't be kept in edit\.versions: Windows did not allow it. Undo still goes back to it until you close Reelwright." Before 0.8.2 a failed keep of the edit before the chat's change was dropped with no word, and the next Undo went past it; a save whose earlier edit couldn't be kept failed after it had written the new edit.

A new edit from clips or assets names its audio tracks by what is on them, so a stems export finds dialogue, music and effects. The ids stay `A1`, `A2`, ...
- `A1` holds the clips' own sound: **Dialogue**.
- Audio files from the assets go on further tracks, one per kind, in the order Dialogue, Music, Effects (a kind with no files gets no track). Each file keeps its place: one after another, in name order. A file is:
  - **Music** if it is in `assets/music/`. This matches the asset index's music role, so a song with words stays music.
  - **Effects** if it is in `assets/effects/` or `assets/sfx/`.
  - Otherwise **Dialogue** if the asset index heard speech in it (a transcript with at least one word), else **Music**. A file the index has not transcribed yet counts as Music.
- An empty edit's tracks keep their ids as names.

The Studio watches `edit/timeline.json` and emits `timeline-changed { path, revision, not_kept }` when someone else (the chat) writes it.

**The graphics card (0.8.0).** Nothing about the card is in `edit/timeline.json`, which is the edit itself.
- A preview is encoded on an NVIDIA card (`h264_nvenc`) whenever the card works on this PC. If that fails, the preview is made again on the processor, without a message.
- A final goes on the card only when `gpu` is true. The app sends `gpu` when the user has ticked Use the graphics card, one choice kept between runs, shown in Finish and in the Edit dock's Render menu.
  - It also needs 4:2:0. H.264 goes to the card from an 8-bit picture (`h264_nvenc`); an edit with 10-bit sources is composed in 10-bit, and 10-bit H.264 stays on the processor. HEVC, always composed in 10-bit 4:2:0, goes to the card as Main 10 (`hevc_nvenc`, `p010le`). The 4:2:2 and 4:4:4 masters (ProRes, DNxHR) stay on the processor.
  - A final that fails on the card is made again on the processor, without a message.

## 4. Rendering

`rw_studio::timeline::render` renders the picture in windows of a few clips each, one ffmpeg per window, so memory follows what is on screen rather than how long the edit is (an ffmpeg frees a clip's decoder only when it ends). In a window each clip is an `-i` input (seeked with `-ss`, turned upright like any ffmpeg input), trimmed (`trim`, `setpts`, speed by `setpts`), its effects applied with the same filter builders Finish uses, and placed at `at` over a black canvas of the timeline size (`overlay` with `enable`, `xfade` for transitions); titles and images are overlays too. No window boundary falls inside a dissolve or a fade in, and a clip or title cut by one keeps its own times, so the joins change no frame. A clip is read from a second before its in point, so the source frame on screen at the in point (which mostly started before it) is there, and the edit's grid keeps the last source frame at or before each edit frame; a piece in a later window is read from a whole number of seconds after that, 0.5 to 1.5 s before its first frame, because ffmpeg rounds a seek to the nearest unit of the source's time base and only a whole-second step puts the piece's frames exactly where they fall in one window. Each window writes raw frames into one encoder, through pipes that hold 16 MB (a 4K 10-bit frame is 25 MB; the usual 64 KB pipe slowed a 4K final), and the next window starts while one plays, so at most two run at once. The sound comes first, in batches of up to 32 audio clips and about 1 GB of raw sound (a longer clip is a batch of its own), one ffmpeg each (an ffmpeg holds each clip's decoder, about 3.4 MB, until it ends): each clip is made whole (`atrim`, speed by `atempo`, its level and loudness) and saved raw in the scratch folder, and the app adds each into the edit's sound at its sample, in the order `amix` would, so the mix is the same to the sample however many clips there are. The encoder makes the file like Finish (H.264 for preview and delivery, or the chosen master format). The preview render is what the player shows; a final render goes to `out/`.

A clip's look that stabilizes, has blur boxes or uses the fast noise reduction (`hqdn3d`) runs on the source's own frames, right after its trim and before its speed, frame rate and scale to the canvas, as a Finish save has them: vid.stab's measurement is one move per source frame in source pixels, blur boxes are timed on the source, and `hqdn3d` carries from frame to frame, so it must see the half second or more a piece reads before its first frame for the frames after a window join to be the ones it gives whole. Any other look runs after the scale, at the edit's size and rate, which is less work (as in 0.7.0). Stabilizing works in 8-bit (vid.stab takes nothing else), so a stabilized 10-bit clip loses its 10 bits, even in a 10-bit master.

A stabilized clip is read from its in point (from the second before it) in every window that shows it, not from half a second or so before the window: vid.stab counts the frames it is given against its measurement and zooms by all of it (`deshake` likewise follows the camera from the first frame), so a piece in a later window must see every frame before it. The joins then change no frame. A later piece decodes the clip from its in point, which costs time (not memory) when a long stabilized clip is cut by many windows.

Before the graphs are built, each clip whose effects need it goes through `finish::prepare_frames`, as a Finish save goes through `finish::prepare`:
- a `color.lut` is found in the film;
- `audio.cleanup` has the clip's noise floor measured, from its quietest moments between `in` and `out`;
- `motion.stabilize` (on a video track) has the camera's motion measured by vid.stab on the clip's own input (the same `-ss`, `-t` and `trim` its first piece uses, to the microsecond), once for the whole clip: every piece reads the clip from its in point, so its frames are the first of those measured and the moves line up with the frames shown, however the windows cut it. Measurements are kept in `work/.stabilize`, keyed on that input; one found again counts as new. Once a render's measurements are all made, the oldest beyond 24 go, never one this render reads.

A preview is named for the edit and for the LUT files its clips use as they are now, so changing a LUT file makes a new preview.

That is the first 30% of the progress when any clip needs it.

## 5. Interchange

Written natively in Rust (no Python): OpenTimelineIO JSON (`.otio`, which DaVinci Resolve imports and exports), Final Cut Pro X FCPXML 1.10, Premiere Pro's FCP7 XML (`xmeml`), and CMX 3600 EDL (one video track). Media references are absolute paths to the film's files, so the other editor relinks nothing. Import reads `.otio` and FCPXML fully, and EDL video events. Tests round-trip each format and check clip times to the frame.

Timecode: source times in OTIO, FCPXML and the EDL are in each file's own timecode when its camera wrote one (ffmpeg's `timecode` tag), as Resolve, Final Cut and Premiere read them; Premiere's XML counts from the file's start. For a file at another rate than the edit, the EDL keeps the timecode's digits (an EDL has one rate), and OTIO and FCPXML keep its start in seconds. EDL import takes the whole hours before the first event off the record side (Resolve and Premiere start sequences at 01:00:00:00), or all the time before it when it is more than ten minutes past the hour (bars and a slate before the programme); and each file's start timecode off the source side, unless the source times count from the file's start or wrap past midnight. A drop-frame header applies to a file's source times only when its camera's timecode is drop-frame too, or unknown. OTIO import takes the media's `available_range` start off. The EDL is always written non-drop-frame, so a drop-frame camera timecode is written frame-exact in NDF digits.

## 6. Transcript editing

A clip's words come from the asset index's transcript. Selecting words and pressing Delete (or "Remove filler words", "Remove silences longer than ...") turns the clip into several clips on the timeline that skip those ranges, with short audio fades at the joins. It edits the same timeline file.

## 7. Interview tools and the chat's history (0.9.2)

The film's chat edits an interview with `rw timeline` (`sentences`, `cut`, `joins`, `look`, `short`), which read and write this file as JSON, keeping keys they don't know. `INTERVIEW.md`, next to this file, has the recipe and each command. `cut` puts each kept passage on a video track as a clip linked to its sound on an audio track; each end is snapped to the speaker's pause on the waveform (the sound read through ffmpeg once, kept in `work/.cut`), and each sound clip after the first starts up to `crossfade_frames` early in that pause with a `dissolve` `transition_in`, so the sound crossfades in room tone while the picture cuts straight. `short` writes a whole edit of its own, in this format, to `edit/shorts/<name>.json`.

The film's chat history (in Reelwright's own storage for the film, not in the film folder) keeps, for each message:
- `steps`: each tool call the AI's session reported, in order (`{ "tool", "action" }`: a command as it ran, the file a Read, Edit or Write touched);
- `edit`: one line for what the message changed in this file, when it did ("Started the edit: 24 clips, 12:49 long", "3 clips removed, look or sound set on 21 clips (color.lut, log); length 14:02 → 12:49").

A change to this file that no message made and the Studio didn't make (another program's) is kept as a note in the history, "Timeline changed outside the chat: ..." with the same kind of line, shown in the film's chats where it happened in time. The Studio notes it when its watcher sees the change and no message is running, when a film's chats are opened, and before the next message starts (so the message isn't credited with it). The Studio's own writes (a save, Undo, a new edit, an import, a transcript cut) are the user's changes in Reelwright and aren't noted. The first look at a film's edit only remembers it.
