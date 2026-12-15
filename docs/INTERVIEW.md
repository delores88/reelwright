# Editing an interview (0.9.2)

How the film's chat edits a talking-head interview in Reelwright. The rules come from a real 27-minute interview edit whose first, formula-driven cut was rejected. Follow them unless the user asks otherwise in the chat.

Everything here goes into the film's edit (`edit/timeline.json`, format in `TIMELINE.md`), so the user sees it in the Timeline, can change it, and Undo takes it back. Every command you run and every change you make to the edit shows in the film's chat history.

## The rules

- **Cut only at sentence boundaries.** Keep whole passages, in the speaker's own order. Filler words ("um", "you know") are fine; don't remove them unless asked. Don't splice half sentences together.
- **Prefer long takes.** Keep a few long passages of several sentences each, not many short ones: a cut every few seconds reads as a jump cut. `rw timeline cut` warns about a passage under 3 s, a keep out of the speaker's order and keeps that overlap (words that would play twice); change the keeps unless the user asked for exactly that.
- **Snap every cut to the waveform.** Transcript times (Whisper's, or Windows') are 100-300 ms off. A cut on the transcript's time lands inside a word or leaves a gap. `rw timeline cut` snaps each end to the speaker's own pause.
- **No dead air over 0.35 s at a join, and no half words.** Read `problems` and `warnings` in the cut's answer, check the edit with `rw timeline joins` before you report, and fix what they find.
- **Join the sound with a 2-4 frame room-tone crossfade.** `rw timeline cut` does this (3 frames by default). The picture cuts straight.
- **No crop-ins** (punch-ins, digital zooms) unless the user asks for them.
- **Graphics:** a title card at the start, a lower third with the speaker's name and role when they first speak, scene graphics where they help, and an end card with a QR code to the link the user gives. Make them as Blender scenes or titles in the edit (see the GUIDE), never burnt into the footage.
- **Music** from Reelwright's music engine (`rw music search`, then `rw music get` or `import`), under the speech, ducked well below it.
- **Look:** set a LUT and a grade on each clip (`rw timeline look`), never baked into a file. Each clip keeps its own: a camera clip its camera's LUT, a finished graphic none. Log footage gets its log conversion (`log`) first.
- **Sound:** clean up and level the speech (for example `audio.cleanup` and `loudness` -16 on the sound clips), as settings.
- **Shorts** are 4:5 unless asked otherwise, with one crop window for the whole short, so the framing never jumps. A Short is its own film: the user makes it with **Make a Short from this** in the Library (the shape, one crop window, the part of the film). In a Short's edit the shape is the edit's `width` and `height` and the window is each video clip's `crop` (`TIMELINE.md`): keep it the same on every clip.

## The tools

`rw` is Reelwright's film engine (`RW_EXE`). Run each command from the film folder (`.` is the film). Each prints JSON with a one-line `summary`; say it in your reply.

| Command | What it does |
|---|---|
| `rw timeline sentences . --source assets/raw/A001.mp4 [--words transcript.json]` | The source's words as numbered sentences with their times. Words come from the asset index's transcript (`rw assets index .`), or from `--words` (Whisper's JSON is read as it is). |
| `rw timeline cut . --source <file> --keep s3-7 --keep s12 --keep "text:So the first thing ... in the end." [--replace] [--dry-run]` | Keeps those passages, in that order, as clips on V1 with their sound on A1 (linked), each end snapped to the speaker's pause, the sound crossfaded 3 frames (`--crossfade-frames`). A keep is sentence numbers (`s3`, `s3-7`), text (`text:first words ... last words`, or a whole sentence), or seconds (`12.5-40.2`). Text that starts more than one passage is refused with each place it comes: give more words or use sentence numbers. `--replace` starts the two tracks over and names what it took off; without it the passages go after what is there. A locked track is never changed: the cut stops and says so. `--dry-run` reports without writing. The answer lists each passage (where it was asked, where it went and why), the joins, `problems` (a clip that starts or ends inside a word, dead air; `clean` is true when there are none) and `warnings` (a tight cut with no real pause, a word the kept range may have left out or taken in, a passage under 3 s, keeps out of order or overlapping). |
| `rw timeline joins .` | Every join in the edit's sound: dead air over 0.35 s, a clip ending inside a word, a clip starting inside a word, and gaps of nothing. Also the start and end of each footage clip that no other clip meets (the first, the last, one beside a gap), listed in `ends` when it is inside a word. `clean` is true when there are none. |
| `rw timeline look . --items all --log slog3_cine --lut assets/Look.cube --set exposure=0.1` | Sets look values on the video clips: `all`, clip ids (`cut1-v,cut2-v`), or `source:<file>`. Each clip keeps its own LUT and grade. `--lut none` takes a clip's LUT off; any setting from `SETTINGS.md` goes by its path (`--set color.temperature=-0.1`). With nothing to set it lists each clip's look as it is now. A value the user set by hand is left as it is and named. `--dry-run` reports without writing. |

There is no `rw` command that makes a Short: it is made in the Library (above), and its one crop window is the `crop` on its clips.

## The order of work

1. Index the assets (`rw assets index .`) or get a transcript, then `rw timeline sentences`.
2. Choose the passages: whole sentences, in the speaker's order. Say which and why.
3. `rw timeline cut ... --replace` with those passages; read the answer, its `problems` and its `warnings`.
4. `rw timeline joins .`; fix anything it or the cut names (a longer or shorter keep, or a different sentence) and run both again until `clean` is true and no warning is left that the user didn't ask for.
5. Set the look (`rw timeline look`) and the sound (the sound settings on the A1 clips).
6. Add the title card, lower third, graphics, end card and music in the edit.
7. For a Short, say which part of the film suits one (start and end on the edit) so the user can make it with Make a Short from this; when the film you are in is a Short, keep its one crop window.
8. Report what you did, what the join check says, and what you set and why.
