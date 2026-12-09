# The first film, end to end: the contract between the pieces

**Goal:** on the owner's laptop, one command turns a short brief into a narrated, animated film file, with no Python and no Node at run time. Then one line of the script is changed, and only the affected parts are redone.

This is the "first target" in `ROADMAP.md`. Every piece below already exists on its own; this document fixes how they fit together, so three builders can work at once without guessing.

## The project folder

```
MyFilm/
  brief.md                  what the film is for, who watches it, the source text
  script.json               written by a Claude or Codex session (stage "script")
  voice/
    takes/                  one WAV per sentence per take, named by a hash of its text and settings
    scenes/<scene_id>.wav   the chosen takes, joined with the gap rules in VOICE.md
    timeline.json           when every sentence and scene starts and ends, in seconds
  render/<scene_id>.mp4     one video per scene, no sound
  out/film.mp4              the finished film: all scenes, with narration
  state.json                each stage's status and the hashes of its inputs
  handoffs/                 one note per finished session
```

## script.json (the hand-off from the writer session to everything else)

```json
{
  "title": "Stock follows demand",
  "scenes": [
    {
      "id": "s01",
      "template": "title",
      "params": { "eyebrow": "INVENTORY FLOW", "title": "Stock follows demand" },
      "narration": ["Every store sells differently.", "So stock should follow demand, not habit."]
    }
  ]
}
```

Rules:
- `narration` is a list of whole sentences. Numbers are written the way they should be read aloud; the narrator must never drop or change a figure (see the review fixes in `crates/rw-voice`).
- `template` names one of the motion templates below, and `params` must match that template's schema. The script stage validates both before it finishes.
- A scene lasts exactly as long as its narration, plus a short tail. Animation inside a template is timed to the scene's sentences: each template receives the start and end time of every sentence in its scene.

## Motion templates for the slice (`crates/rw-motion`)

Four templates, in the house look, each with a JSON schema for its `params`:

| Template | What it shows |
|---|---|
| `title` | An eyebrow line and a title that build in |
| `statement` | One large line with one highlighted phrase, and a caption |
| `units_stack` | Glowing units flowing into labeled stacks with counts (the S2 demo scene) |
| `bar_chart` | Labeled bars that draw on, with one callout |

## Commands each piece provides

| Piece | Command | Reads | Writes |
|---|---|---|---|
| Sessions (`rw-agents`) | `rw-agents stage script --project DIR --provider claude\|codex` | `brief.md`, the template schemas | `script.json`, a hand-off note |
| Narrator (`rw-voice`) | `rw-voice film --project DIR --weights W --anchor A [--takes 3]` | `script.json` | `voice/takes/`, `voice/scenes/`, `voice/timeline.json` |
| Motion (`rw-motion`) | `rw-motion film --project DIR --size 1920x1080 --fps 60 [--device auto\|cpu] [--only s03]` | `script.json`, `voice/timeline.json` | `render/<scene_id>.mp4` |
| Orchestrator (`rw-core`, command `rw`) | `rw film make DIR [--provider claude\|codex]` | everything | `out/film.mp4`, `state.json` |

Shared rules for every command:
- Exit code 0 only on success. On failure, print one JSON line with `ok: false`, a short `code` and a plain `message`. Never print a partial success.
- Print progress as JSON lines on stdout (`{"stage": "...", "done": 3, "total": 12}`), so the app can show a finish time.
- Never open a window and never take keyboard focus.
- Skip work whose inputs have not changed: a sentence whose text and settings match an existing take is not voiced again; a scene whose params and timing are unchanged is not rendered again.
- Write outputs to a temporary name and rename when complete, so a killed run never leaves a half-written file that looks finished.

## What the orchestrator does
1. **Script:** run the script stage unless `script.json` exists and `brief.md` is unchanged. Validate it.
2. **Voice:** run the narrator. Fail the film, naming the sentence, if any sentence has no acceptable take.
3. **Render:** run motion for scenes whose inputs changed.
4. **Join:** concatenate the scene videos and add the narration with ffmpeg (a separate program; path given by the caller or found beside the app). Check that picture and sound lengths match within one frame.
5. **Report:** print the path of `out/film.mp4`, its length, and for each stage how long it took and whether it was skipped. Record session tokens where the provider reports them.

## The exit test for the slice
1. A three-scene brief becomes `out/film.mp4`, 1080p60, with narration, in one command.
2. One sentence in `script.json` is edited by hand and the command is run again: only that sentence is voiced again and only its scene is rendered again, and the report shows the other work as skipped.
3. The run is killed during rendering and started again: it finishes without redoing completed scenes.
4. The owner watches the film. That is the real test.

## Not in the slice
Music and sound effects, word-level timing (sentence-level is enough here), 3D shots, the storyboard screen, takes checked for delivery, pronunciation entries, and 4K. Each is added after the slice works.
