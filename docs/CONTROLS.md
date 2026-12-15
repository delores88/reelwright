# Every manual control (0.9.0)

Every control the user can set by hand in a film is one the film's chat can read and set too, in a file the app reads back while the film is open. The chat sets each value from the start: when the user adds clips, Reelwright asks it to ("AI sets the look and sound of new clips", on by default). The user can change anything the chat set, and what the user sets by hand is kept: it's listed in `set_by_hand`, and the chat leaves it as it is until the user releases it ("Let the AI set this") or asks the chat to change it. Nothing is baked in: the values stay values in the film's files, never pixels in a new file (`SETTINGS.md`, "Never baked into a file").

`SETTINGS.md` gives each value's range and default; `TIMELINE.md` gives the edit's format. Settings that aren't the film's (the theme, the chat's model, the graphics card) are in `SETTINGS.md`, "Not set by the chat".

`crates/rw-studio/tests/controls.rs` checks this file against the code: every control with a pin is here, under the label the docks show, every value names a key the app reads, and every kept path is in `SETTINGS.md`.

How to read the tables:

- **Control**: the control as the user sees it.
- **Code**: where it's made, and (in quotes) the words it shows there.
- **The chat reads and sets**: the file, then the key or path in it. `edit/finish/<clip>.json` is a clip's Finish file (`SETTINGS.md`, "How a value is set").
- **Kept as the user's**: the path listed in `set_by_hand` when the user sets it, or how else the user's change is kept.

## A clip's Look, Fix and Mixer (in the edit, or in Finish)

The same controls set a clip in the edit (its `effects` in `edit/timeline.json`) and a clip played in Finish (its Finish file). A pin shows on each value the user set; "Back to the original" and "Let the AI set this" release it.

| Control | Code | The chat reads and sets | Kept as the user's |
|---|---|---|---|
| Exposure | `app/src/state/byhand.ts` "Exposure" | `edit/timeline.json` `exposure`; `edit/finish/<clip>.json` `exposure` | `exposure` |
| Contrast | `app/src/state/byhand.ts` "Contrast" | `edit/timeline.json` `contrast`; `edit/finish/<clip>.json` `contrast` | `contrast` |
| Saturation | `app/src/state/byhand.ts` "Saturation" | `edit/timeline.json` `saturation`; `edit/finish/<clip>.json` `saturation` | `saturation` |
| Warmth | `app/src/state/byhand.ts` "Warmth" | `edit/timeline.json` `warmth`; `edit/finish/<clip>.json` `warmth` | `warmth` |
| Flat (log) footage | `app/src/state/byhand.ts` "Flat (log) footage" | `edit/timeline.json` `log`; `edit/finish/<clip>.json` `log` | `log` |
| Shadows wheel | `app/src/state/byhand.ts` "Shadows wheel" | `edit/timeline.json` `color.lift`; `edit/finish/<clip>.json` `color.lift` | `color.lift` |
| Midtones wheel | `app/src/state/byhand.ts` "Midtones wheel" | `edit/timeline.json` `color.gamma`; `edit/finish/<clip>.json` `color.gamma` | `color.gamma` |
| Highlights wheel | `app/src/state/byhand.ts` "Highlights wheel" | `edit/timeline.json` `color.gain`; `edit/finish/<clip>.json` `color.gain` | `color.gain` |
| All curve | `app/src/state/byhand.ts` "All curve" | `edit/timeline.json` `color.curves.master`; `edit/finish/<clip>.json` `color.curves.master` | `color.curves.master` |
| Red curve | `app/src/state/byhand.ts` "Red curve" | `edit/timeline.json` `color.curves.r`; `edit/finish/<clip>.json` `color.curves.r` | `color.curves.r` |
| Green curve | `app/src/state/byhand.ts` "Green curve" | `edit/timeline.json` `color.curves.g`; `edit/finish/<clip>.json` `color.curves.g` | `color.curves.g` |
| Blue curve | `app/src/state/byhand.ts` "Blue curve" | `edit/timeline.json` `color.curves.b`; `edit/finish/<clip>.json` `color.curves.b` | `color.curves.b` |
| Shadows | `app/src/state/byhand.ts` "Shadows" | `edit/timeline.json` `color.shadows`; `edit/finish/<clip>.json` `color.shadows` | `color.shadows` |
| Highlights | `app/src/state/byhand.ts` "Highlights" | `edit/timeline.json` `color.highlights`; `edit/finish/<clip>.json` `color.highlights` | `color.highlights` |
| Temperature | `app/src/state/byhand.ts` "Temperature" | `edit/timeline.json` `color.temperature`; `edit/finish/<clip>.json` `color.temperature` | `color.temperature` |
| Tint | `app/src/state/byhand.ts` "Tint" | `edit/timeline.json` `color.tint`; `edit/finish/<clip>.json` `color.tint` | `color.tint` |
| Sharpen | `app/src/state/byhand.ts` "Sharpen" | `edit/timeline.json` `color.sharpen`; `edit/finish/<clip>.json` `color.sharpen` | `color.sharpen` |
| Noise | `app/src/state/byhand.ts` "Noise" | `edit/timeline.json` `color.denoise`; `edit/finish/<clip>.json` `color.denoise` | `color.denoise` |
| Cleaner and slower | `app/src/state/byhand.ts` "Cleaner and slower" | `edit/timeline.json` `color.denoise_hq`; `edit/finish/<clip>.json` `color.denoise_hq` | `color.denoise_hq` |
| LUT | `app/src/state/byhand.ts` "LUT" | `edit/timeline.json` `color.lut`; `edit/finish/<clip>.json` `color.lut` | `color.lut` |
| Stabilize | `app/src/state/byhand.ts` "Stabilize" | `edit/timeline.json` `motion.stabilize`; `edit/finish/<clip>.json` `motion.stabilize` | `motion.stabilize` |
| Blur boxes (drawn on the player; on a locked track they show but don't move) | `app/src/state/byhand.ts` "Blur boxes" | `edit/timeline.json` `motion.blur`; `edit/finish/<clip>.json` `motion.blur` | `motion.blur` |
| Volume | `app/src/state/byhand.ts` "Volume" | `edit/timeline.json` `gain_db`; `edit/finish/<clip>.json` `gain_db` | `gain_db` |
| Fade in | `app/src/state/byhand.ts` "Fade in" | `edit/timeline.json` `fade_in`; `edit/finish/<clip>.json` `fade_in` | `fade_in` |
| Fade out | `app/src/state/byhand.ts` "Fade out" | `edit/timeline.json` `fade_out`; `edit/finish/<clip>.json` `fade_out` | `fade_out` |
| Loudness | `app/src/state/byhand.ts` "Loudness" | `edit/timeline.json` `loudness`; `edit/finish/<clip>.json` `loudness` | `loudness` |
| Clean up | `app/src/state/byhand.ts` "Clean up" | `edit/timeline.json` `audio.cleanup`; `edit/finish/<clip>.json` `audio.cleanup` | `audio.cleanup` |
| Low cut | `app/src/state/byhand.ts` "Low cut" | `edit/timeline.json` `audio.highpass`; `edit/finish/<clip>.json` `audio.highpass` | `audio.highpass` |
| Low | `app/src/state/byhand.ts` "Low" | `edit/timeline.json` `audio.low_db`; `edit/finish/<clip>.json` `audio.low_db` | `audio.low_db` |
| Mid | `app/src/state/byhand.ts` "Mid" | `edit/timeline.json` `audio.mid_db`; `edit/finish/<clip>.json` `audio.mid_db` | `audio.mid_db` |
| High | `app/src/state/byhand.ts` "High" | `edit/timeline.json` `audio.high_db`; `edit/finish/<clip>.json` `audio.high_db` | `audio.high_db` |
| Compress | `app/src/state/byhand.ts` "Compress" | `edit/timeline.json` `audio.compress`; `edit/finish/<clip>.json` `audio.compress` | `audio.compress` |
| De-ess | `app/src/state/byhand.ts` "De-ess" | `edit/timeline.json` `audio.deess`; `edit/finish/<clip>.json` `audio.deess` | `audio.deess` |
| Mute (the Mixer's) | `app/src/state/byhand.ts` "Mute" | `edit/timeline.json` `item.muted`; `edit/finish/<clip>.json` `mute` | `item.muted` |

The Mixer's Voice button sets the Mixer's values above at once (`SETTINGS.md`, "Mixer"); each is listed as the user's.

## Finish only (one clip, in the Finish dock)

| Control | Code | The chat reads and sets | Kept as the user's |
|---|---|---|---|
| Trim In | `app/src/state/byhand.ts` "Trim In" | `edit/finish/<clip>.json` `start` | `start` |
| Trim Out | `app/src/state/byhand.ts` "Trim Out" | `edit/finish/<clip>.json` `end` | `end` |
| Speed | `app/src/state/byhand.ts` "Speed" | `edit/finish/<clip>.json` `motion.speed` | `motion.speed` |
| Smooth slow motion | `app/src/state/byhand.ts` "Smooth slow motion" | `edit/finish/<clip>.json` `motion.smooth` | `motion.smooth` |
| Save as | `app/src/studio/Finish.tsx` "Save as" | `edit/finish/<clip>.json` `format` | `format` |
| Layers: titles, text and logos over the clip | `app/src/studio/Finish.tsx` "over the clip" | `edit/finish/<clip>.json` `layers` | `layers` |
| Use the graphics card | `app/src/studio/ProPost.tsx` | not the film's: `SETTINGS.md`, "Not set by the chat" | the computer's own choice |

## The Edit inspector and the item menu (an item in the edit)

| Control | Code | The chat reads and sets | Kept as the user's |
|---|---|---|---|
| Speed | `app/src/studio/Edit.tsx` "Speed" | `edit/timeline.json` `item.speed` | `item.speed` |
| Volume | `app/src/studio/Edit.tsx` "Volume" | `edit/timeline.json` `item.volume_db` | `item.volume_db` |
| Place (a video clip: Full frame, or a box in a corner) | `app/src/studio/Edit.tsx` "Place" | `edit/timeline.json` `item.x`, `item.y`, `item.w`, `item.h` (all four left out: the clip fills the frame) | `item.x` |
| Place, the box's distance from the top (set with Place and Size) | `app/src/state/byhand.ts` "Place (from the top)" | `edit/timeline.json` `item.y` | `item.y` |
| Size (a video clip in a box: its share of the frame's width) | `app/src/studio/Edit.tsx` "Size" | `edit/timeline.json` `item.w`, `item.h`, and `item.x`, `item.y` so the box stays in its corner | `item.w` |
| Size, the box's height (set with Size; the box keeps its shape) | `app/src/state/byhand.ts` "Size (height)" | `edit/timeline.json` `item.h` | `item.h` |
| Mute or Unmute | `app/src/studio/Edit.tsx` "Unmute" | `edit/timeline.json` `item.muted` | `item.muted` |
| Mute this clip (the item menu) | `app/src/studio/Edit.tsx` "Mute this clip" | `edit/timeline.json` `item.muted` | `item.muted` |
| Use the original (a file the chat made from an original) | `app/src/studio/Edit.tsx` "Use the original" | `edit/timeline.json` `item.source` | `item.source` |
| Text | `app/src/studio/Edit.tsx` "Text" | `edit/timeline.json` `item.text` | `item.text` |
| Second line | `app/src/studio/Edit.tsx` "Second line" | `edit/timeline.json` `item.sub` | `item.sub` |
| Style | `app/src/studio/Edit.tsx` "Style" | `edit/timeline.json` `item.style` | `item.style` |
| Place | `app/src/studio/Edit.tsx` "Place" | `edit/timeline.json` `item.pos` | `item.pos` |
| Animation | `app/src/studio/Edit.tsx` "Animation" | `edit/timeline.json` `item.anim` | `item.anim` |
| Opacity | `app/src/studio/Edit.tsx` "Opacity" | `edit/timeline.json` `item.opacity` | `item.opacity` |
| Length | `app/src/studio/Edit.tsx` "Length" | `edit/timeline.json` `item.duration` | `item.duration` |
| A clip's end, when Speed would run it into the next clip | `app/src/state/byhand.ts` "End in the source" | `edit/timeline.json` `item.out` | `item.out` (with `item.speed`) |

## The Edit timeline's own changes (not listed: Edit > Undo takes them back)

The chat re-cuts the edit freely; these aren't listed in `set_by_hand`, and Edit > Undo takes back a re-cut the user didn't want (`SETTINGS.md`, "Set by hand").

| Control | Code | The chat reads and sets | Kept as the user's |
|---|---|---|---|
| Move, trim, roll and slip a clip | `app/src/studio/Edit.tsx` | `edit/timeline.json` an item's `at`, `in`, `out` | Edit > Undo |
| Dissolves | `app/src/studio/Edit.tsx` "Add a dissolve" | `edit/timeline.json` an item's `transition_in` | Edit > Undo |
| Markers | `app/src/studio/Edit.tsx` | `edit/timeline.json` `markers` | Edit > Undo |
| A track's mute, lock and name | `app/src/studio/Edit.tsx` "Lock" | `edit/timeline.json` a track's `muted`, `locked`, `name` | Edit > Undo |
| Link and unlink picture and sound | `app/src/studio/Edit.tsx` "Link picture and sound" | `edit/timeline.json` an item's `link` | Edit > Undo |
| Cut words in the Transcript | `app/src/studio/Transcript.tsx` | `edit/timeline.json` the items | Edit > Undo |
| Make a Short from this: the shape, the one crop frame and the part of the film | `app/src/shell/ShortDialog.tsx` "Make a Short from this" | the Short's `edit/timeline.json` `width`, `height`, `item.crop` (the same on every clip), an item's `at`, `in`, `out`. Making the Short as its own film is the app's; the chat has no command for that yet (`SHORTS.md`) | Edit > Undo in the Short |

## The film

The film's own values are in `film.json`, with their own `set_by_hand` (`SETTINGS.md`, "The film"). After each of the chat's turns the app reads `film.json` again; a value the user set that the chat changed goes back, and the user is told under the field.

| Control | Code | The chat reads and sets | Kept as the user's |
|---|---|---|---|
| Size (the film's shape) | `app/src/state/settings.ts` "Size" | `film.json` `aspect_ratio` (changed with `rw film format`) | `aspect_ratio` |
| Captions | `app/src/state/settings.ts` "Captions" | `film.json` `captions` | `captions` |
| AI sets the look and sound of new clips | `app/src/studio/FirstPass.tsx` "AI sets the look and sound of new clips" | `film.json` `ai_sets_new_clips` | `ai_sets_new_clips` |
| Review: Approve, or Needs changes with a note (the Review screen) | `app/src/library/Review.tsx` "Approve" | `film.json` `approval`, with its note in approval_note (SETTINGS.md) | `approval` |

## The film's other files (read again; not listed)

| Control | Code | The chat reads and sets | Kept as the user's |
|---|---|---|---|
| The film's mix: Auto or Manual, the narration's and each track's level, mute, solo, pan, timing and level changes | `app/src/studio/Sound.tsx` | `state.json` `music_mix` (with `rw film mix`) | The Mixer reads the mix again before each change, so the chat's newer values stay and only the user's change is written |
| Script lines, scene order, takes, pronunciations | `app/src/studio/ReviewScript.tsx` | `script.json`; `state.json` (with `rw` commands) | Read again after a make or a Director turn |
| Notes: open or fixed | `app/src/studio/Docks.tsx` | `notes.json` | Read again after a make or a Director turn |
| A recording's trim, label, words and description | `app/src/studio/Recorder.tsx` | `recordings/<id>.json` | The open card doesn't read it again yet (0.9.x) |
| Animate's shot values (lens, depth of field, motion blur, text) | `app/src/studio/Animate.tsx` | `shots/<shot>.blend` (with Blender's Python) | Read again when the shot opens |
