# Settings reference (0.9.0)

Every value a Reelwright control sets, by the name it has in the film's files: what it does, its unit and range, its default, and the control that sets it. The film's chat reads this to set each clip's look, sound and fixes itself; the user then adjusts what they like in the docks. Reelwright writes this file and `TIMELINE.md` for its own version into every film it opens a chat for, at `.reelwright/reference/`.

## How a value is set

- **A clip in the edit:** in `edit/timeline.json` (format: `TIMELINE.md`), in the clip's `effects`. A dotted path is nested keys: `audio.cleanup` is `"effects": { "audio": { "cleanup": 0.6 } }`. A path starting `item.` is the item's own key: `item.speed` is the clip's `"speed"`.
- **Picture and sound are two clips.** Footage dropped on the edit is a clip on a video track linked (`link`) to a clip on an audio track. The Look and Fix values go on the video clip, the Mixer values on the audio clip.
- **Values out of range** are clamped when the edit renders. A key that's left out has its default.
- **A clip in Finish** (a clip played in the player, not the edit, and saved as a new file): in `edit/finish/<the clip's path in the film>.json`, so `out/intro.mp4` has `edit/finish/out/intro.mp4.json`. A clip name longer than 200 characters has a shortened file name: its first 100 characters, `~`, and the first 16 hex digits of the SHA-256 of the clip's path in the film (written with `/`), then `.json`. It holds the Look, Fix and Mixer values by the same names as a clip's `effects` (Mute is `mute`), with Finish's own below ("Finish only"). Write the keys you set and `set_by_hand` as you read it; a value that's left out has its default unless it's listed there, and Reelwright writes every key back when the user changes one. Never leave the file broken or remove it to reset a clip: write the defaults instead. If the file can't be read when the user changes a value, Reelwright writes the last good values it read, with the change, and says so. If the file is removed while its clip isn't playing, Reelwright keeps the values it last read (in `.reelwright/finish-kept/`, which is the app's own: leave it alone) and asks the user the next time the clip plays whether to put them back. The docks read the file when the clip plays and show your change at once. The settings stay in the file after Save, so the user can change one and save again.

## Set by hand

An item's `effects`, and a Finish file, may hold `"set_by_hand": ["audio.cleanup", "exposure", "item.speed"]`: the paths of the values the user set by hand, sorted; the app leaves it out when it's empty (`TIMELINE.md` section 2). Those values are the user's:

- Keep `set_by_hand` as you read it, and the values it lists, when you write the effects (or the Finish file) again. Leaving the list out, or writing something that isn't a list, changes nothing in it: Reelwright puts it back, with the user's values.
- Leave a listed value as it is, unless the user asks for that change in the chat. Then change it and write the list without its path (`"set_by_hand": []` when it was the only one).
- When the chat writes the edit or a Finish file and changes or leaves out a listed value without taking its path off, Reelwright puts the user's value back and tells them.
- Everything not listed is the chat's to set. The docks mark each value you set with a small "AI"; the user can change it, or pick "Back to the original", and then it's theirs.
- Moving, trimming, rolling, slipping, dissolves, markers and tracks in the Edit timeline aren't listed, so you can re-cut the edit; Edit > Undo takes back a re-cut the user didn't want.

## Look (the picture: the clip on a video track)

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `exposure` | Brighter or darker, in stops | -1..1 (one stop each way) | 0 | Look: Exposure |
| `contrast` | More or less contrast | -1..1 | 0 | Look: Contrast |
| `saturation` | More or less color | -1..1 (-1 is black and white) | 0 | Look: Saturation |
| `warmth` | Warmer (orange) or cooler (blue), quick | -1..1 | 0 | Look: Warmth |
| `log` | Converts log footage to normal color first | `null`, `"slog3_cine"` (Sony S-Log3 / S-Gamut3.Cine) or `"slog3"` (S-Log3 / S-Gamut3) | `null` | Look: Flat (log) footage |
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
| `item.crop` | The part of the source picture a video clip shows (0.9.2) | `{ "x", "y", "w", "h" }`, fractions of the source picture, 0..1 from its top left; left out, the whole picture | none | Library: Make a Short from this (one window for a whole Short) |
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

Finish's Look, Fix and Mixer are the tables above, with these too, all in the clip's Finish file:

| Path | What it does | Unit and range | Default | Control |
|---|---|---|---|---|
| `start` | Where the new version starts in the clip | seconds, or `null` for the clip's start | `null` | Finish: Trim In |
| `end` | Where it ends | seconds, or `null` for the clip's end | `null` | Finish: Trim Out |
| `mute` | The new version has no sound | `true` / `false` (its set_by_hand path is `item.muted`) | `false` | Mixer: Mute |
| `motion.speed` | Speed of the new version (a clip in the edit has `item.speed`) | 0.25..4, 0 or 1 is the original | 1 | Fix: Speed (Finish only) |
| `motion.smooth` | Smooth slow motion: in-between frames are made when slower than 1x | `true` / `false` | `false` | Fix: Smooth slow motion |
| `layers` | Titles, text and logos over the picture | a list, drawn by the Finish dock (in the edit, use title and image items); each layer: `id`, `kind` (`"lower"`, `"title"`, `"text"` or `"logo"`), `text`, `sub`, `file` (a logo's picture), `pos` (`"tl"`, `"tc"`, `"tr"`, `"ml"`, `"mc"`, `"mr"`, `"bl"`, `"bc"` or `"br"`), `size` (1 is normal), `start` and `end` (seconds; an `end` of 0 is the clip's end), `anim` (`"none"`, `"fade"` or `"slide"`), `opacity` (0..1), `hidden` | `[]` | Finish: Layers |
| `format` | What the new version is saved as | `"h264"`, `"hevc10"`, `"prores_hq"`, `"prores_4444"` or `"dnxhr_hqx"` | `"h264"` | Finish: Save as |
| `gpu` | Encode H.264 and HEVC on the graphics card when it can | `true` / `false` | the app's choice | Use the graphics card (not in the file: the computer's, see "Not set by the chat") |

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

## The film (`film.json`, in the film folder)

| Key | What it does | Values | Default | Control |
|---|---|---|---|---|
| `aspect_ratio` | The film's shape | `"16:9"`, `"9:16"`, `"1:1"` or `"4:5"`. Change it with `rw film format <film> --aspect-ratio 9:16`, which sizes the film to it; don't write it by hand | `"16:9"` | Export: Size |
| `captions` | Captions the next make adds | `"off"`, `"export"` (SRT and VTT files), `"burn-in"` or `"both"` | `"off"` | Look: Captions |
| `ai_sets_new_clips` | Reelwright asks the film's chat to set the look and sound of each clip the user adds (to the edit, or played in Finish with nothing set) | `true` / `false` | `true` | Edit and Finish: AI sets the look and sound of new clips |
| `approval` | The film's review: approved, or needs changes | `"approved"` or `"changes"`; leave it out for not reviewed | not reviewed | Review: Approve, Needs changes |
| `approval_note` | What needs changing, with `"changes"`: the user's own words, which were also sent to the film's chat | text | none | Review: the note under Needs changes |
| `approval_log` | Every review the film had, oldest first: `{"approval", "note", "at_ms", "by"}` (`by` is `"you"` for the user's, `"chat"` for yours) | a list | `[]` | Review: Approve, Needs changes |
| `set_by_hand` | The keys above that the user set by hand | a sorted list of them | `[]` | the pin on each control |

A review is the user's call. The user's Approve or Needs changes is listed in `set_by_hand`, so leave it; when the user asks you to approve a film or mark it, write `approval` (and `approval_note` with `"changes"`) and add a line to `approval_log` with `"by": "chat"`. Don't approve your own changes unasked: after you make the changes a note asks for, say so and let the user review the new preview. A review is of the preview that was there when it was made (`at_ms` in its `approval_log` line): once you render a newer one, the Review screen says the film was approved earlier and takes it off Ready to post until the user reviews it again. A review doesn't change the film's "last edited" time.

`film.json`'s `set_by_hand` works as an item's does: keep it, and the values it lists, when you write `film.json`; leaving it out (or writing something that isn't a list) changes nothing in it. After your turn Reelwright reads `film.json` again and puts back a listed value you changed, and tells the user. Keep the rest of `film.json` as you read it. A film from before 0.9.0 has no list: there a shape or captions other than the default is the user's.

## Not set by the chat

These are the app's or the computer's, not the film's, or they're the user's own choices about the chat itself. The chat can't read or set them, and shouldn't ask to. `CONTROLS.md` lists every control the chat does set.

| Setting | Where | Why it isn't the chat's |
|---|---|---|
| Light or dark theme | The title bar | The app's look on this computer |
| Auto or Manual | The player | How the app shows its docks |
| Review stops and second opinion | The Make dialog, the composer | When the user checks the chat's own work |
| The chat's model, effort, behaviour and time to write | The composer | The user's choice of who the chat is |
| Standing preferences ("Always...") | The tray | The user's own words to every chat; the chat reads them with each message |
| Use the graphics card | Finish, Edit's export | This computer's, not the film's (a film moves between computers) |
| Updates and the Library's place | Settings | The app's |
| Helpers and their machines | Helpers | The app's |
| Social accounts and their sign-ins | Socials | The user's accounts and secrets |
| Publishing and the post's text | Publish | The user sends what's posted; the chat drafts the text with `rw film post-text` |
| Chat names and the archive | The Navigator | The user's own list |
| Workspaces, docks, sizes and the Library's view | The window | The window's layout on this computer |
| A new film's name, project and brief | New film | Made before the film's chat exists; the chat then reads the brief |
| Look, Cuts and Type; Frames, Format, Color, Loudness and Also | The Look and Export docks | Not saved anywhere yet in 0.9.0: they show Auto's choice |

## Never baked into a file

When a value above does what's asked, set it. Don't process footage with ffmpeg into a new file for a grade, noise reduction, loudness, a speed change or stabilizing: the user can't see or undo that in the docks. Never overwrite, replace or delete an original in `assets/`. The originals there are read-only on purpose: don't clear that or force past it. When there's no setting for what's asked, write the result as a new file next to the original and record what was done in `<new file>.made.json`:

```json
{ "from": "assets/interview.mov", "what": "Removed the hum at 50 Hz with ffmpeg's bandreject" }
```

Keep the new file's timing the same as the original's, so the clip's `in` and `out` fit both. The Edit inspector then shows the clip as made by the chat from its original, with "Use the original": it puts the clip (and its linked sound or picture on the same file) back on the original and lists `item.source` as set by hand.

## Not set by the chat

These are the user's, in Reelwright itself. The chat can't set them, and doesn't ask the user for them.

| What | Whose | Where the user sets it |
|---|---|---|
| Signing in to Claude Code or Codex | The user's: the chat can't sign in or out, and never asks for a password or a code | Settings > Claude Code, Sign in to Claude in the composer, or Sign in on the chat's sign-in card |
