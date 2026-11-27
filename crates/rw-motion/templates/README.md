# rw-motion templates

Four scene templates for the first film (`docs/SLICE.md`). Each is a QuickJS script in the house look
(`<name>.js`) with a JSON schema for its `params` (`<name>.schema.json`). A scene in `script.json` names a
template and gives its params; `rw-motion film` checks the params against the schema before it draws anything.

| Template | What it shows | Params schema | Steps, in the order the narration triggers them |
|---|---|---|---|
| `title` | An eyebrow line and a title that build in | `title.schema.json` | title builds; rule and subtitle |
| `statement` | One large line with one highlighted phrase, and a caption | `statement.schema.json` | line builds; phrase lights up; caption |
| `units_stack` | Glowing units flowing into labeled stacks with counts | `units_stack.schema.json` | units flow; stacks framed and counts settle; caption |
| `bar_chart` | Labeled bars that draw on, with one callout | `bar_chart.schema.json` | bars grow; callout; caption |

Read the schema for the exact fields, lengths and limits; every field has a description. Two rules a schema
cannot express are checked as well: a `title.accent` or `statement.highlight` must be words that appear
together in the line it marks, and `bar_chart.callout.bar` must be an existing bar (the first bar is 0).
`units_stack` draws one unit per count, at most 300 in all; use `bar_chart` for larger numbers.

## How a template is timed to the voice

A scene lasts exactly as long as its entry in `voice/timeline.json`. A template has two or three steps (the
last column above). **Each step starts with a sentence:** step 1 with the first sentence of the scene, step 2
with the second, step 3 with the third. If the scene has fewer sentences than the template has steps, the
remaining steps are spread through the last sentence, so a one-sentence scene still plays every step. Extra
sentences hold the finished picture. So write the narration in the order the picture builds: for `bar_chart`,
sentence 1 introduces the chart, sentence 2 is about the bar the callout marks, sentence 3 makes the point of
the caption.

## The shape of `voice/timeline.json`

This is what `rw-motion` reads, and what the narrator must write:

```json
{
  "scenes": [
    {
      "id": "s01",
      "start": 0.0,
      "end": 6.2,
      "sentences": [
        {
          "start": 0.4,
          "end": 2.3
        },
        {
          "start": 2.75,
          "end": 5.55
        }
      ]
    },
    {
      "id": "s02",
      "start": 6.2,
      "end": 17.0,
      "sentences": [
        {
          "start": 6.6,
          "end": 9.1
        },
        {
          "start": 9.55,
          "end": 14.3
        },
        {
          "start": 14.75,
          "end": 16.45
        }
      ]
    }
  ]
}
```

- One entry per scene of `script.json`, matched by `id`. Entries for other ids are ignored.
- `start` and `end` of a scene, and `start` and `end` of each sentence, are **seconds from the start of the
  film**. Fractions are fine; milliseconds are enough.
- `sentences` has one entry per sentence of that scene in `script.json` (`narration`), in the same order. A
  different count is an error (`timeline_mismatch`), because it means the script changed after it was voiced.
- A sentence lies inside its scene and does not start before the previous one ends. The gap before the first
  sentence and the tail after the last are part of the scene.
- The video of a scene has `round((end - start) * fps)` frames, so it is within half a frame of the timeline.
  For an exact match, make the length of each scene a whole number of frames (a multiple of 1/60 s at 60 fps).
- Only the length of a scene and its sentence times *relative to its own start* decide whether it is rendered
  again. A scene that moves later in the film, because an earlier scene changed length, is not rendered again.
- Other fields (the sentence text, take names, a total duration) may be added freely; they are not read.

## One example of each

These are the `examples` in the schemas, and the four scenes of `examples/template-gallery/`.

`title`
```json
{
  "id": "s01",
  "template": "title",
  "params": {
    "eyebrow": "Inventory flow",
    "title": "Stock follows demand",
    "accent": "demand",
    "subtitle": "How 200 units find the right shelves"
  },
  "narration": [
    "Every store sells differently.",
    "So stock should follow demand."
  ]
}
```

`statement`
```json
{
  "id": "s01",
  "template": "statement",
  "params": {
    "text": "One sale is not a signal.",
    "highlight": "not a signal",
    "caption": "A single store sells this part once a year"
  },
  "narration": [
    "One sale is not a signal.",
    "A single store sells this part about once a year."
  ]
}
```

`units_stack`
```json
{
  "id": "s01",
  "template": "units_stack",
  "params": {
    "eyebrow": "Inventory flow",
    "title": "Stock follows demand",
    "source_label": "Inbound",
    "stacks": [
      {
        "label": "Store 01",
        "count": 52
      },
      {
        "label": "Store 02",
        "count": 31
      },
      {
        "label": "Store 03",
        "count": 64
      },
      {
        "label": "Store 04",
        "count": 19
      },
      {
        "label": "Store 05",
        "count": 34
      }
    ],
    "caption": "200 units land where they sell"
  },
  "narration": [
    "Two hundred units arrive.",
    "They land where they sell."
  ]
}
```

`bar_chart`
```json
{
  "id": "s01",
  "template": "bar_chart",
  "params": {
    "eyebrow": "Weekly demand",
    "title": "Where the units sell",
    "bars": [
      {
        "label": "Store 01",
        "value": 52
      },
      {
        "label": "Store 02",
        "value": 31
      },
      {
        "label": "Store 03",
        "value": 64
      },
      {
        "label": "Store 04",
        "value": 19
      },
      {
        "label": "Store 05",
        "value": 34
      }
    ],
    "callout": {
      "bar": 2,
      "text": "Highest demand"
    },
    "caption": "Store 03 sells twice what Store 02 does"
  },
  "narration": [
    "Here is a week of demand.",
    "Store three sells the most.",
    "It sells twice what store two does."
  ]
}
```

## Running it

```
rw-motion check --project DIR                      # validates script.json and the timeline, prints the length of each scene
rw-motion film  --project DIR --size 1920x1080 --fps 60 --ffmpeg PATH [--device auto|cpu] [--only SCENE_ID]
```

`film` writes `DIR/render/<scene_id>.mp4` (H.264, picture only) and `DIR/render/<scene_id>.json`, the record
of what the video was made from. Output is JSON lines: progress lines with `done` and `total` in frames, then
one last line with `"ok": true`, or `"ok": false` with a `code` and a `message` and exit code 1.

Select a project's format with `rw film format DIR --aspect-ratio 9:16`. Omit the option to inspect
the current ratio and export dimensions. The next `rw film make DIR` uses the selection for each scene
and the final MP4. Direct motion renders and checks select their ratio through `--size`. The native
sizes are 1920x1080, 1080x1920, 1080x1080 and 1080x1350. Even preview sizes in the same ratios work too.

## Writing a new template

A template file sees `SCENE` (`params`, `duration`, `fps`, `sentences` with times from the start of the
scene) and everything in `prelude.js`: the palette `P`, easing, `beats(n)` for step times, `textBlock` for
large text that wraps and shrinks to fit, `header`, `caption`, `callout`, `unitTile`, and the drawing object
`g`. It sets `scene.render = t => { ... }` and must draw the same picture for the same `t` every time
(`Math.random` and `Date` are removed). The logical frame has a 1080-unit short edge. Read `W` and `H` to lay out at 16:9, 9:16, 1:1 and 4:5. Add the script,
its schema and one line in `src/templates.rs`.
