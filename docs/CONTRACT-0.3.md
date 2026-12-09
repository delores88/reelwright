# Reelwright 0.3 engine contract

Contract for the writer, Director, host and render helpers, based on engine revision `1db2753`. The examples below specify the target interfaces. The implementation sequence at the end identifies the first delivery boundary. Narration uses Charlotte in English.

## Project and library files

```text
PROJECT/
  assets/                              original user files, subfolders allowed
  asset-index.json                     last completed scan
  asset-cache/<sha256>/poster.jpg      oriented visual preview
  script.json                          v1 or v2 film
  film.json                            existing Library metadata and aspect_ratio
  design/style.json                    resolved film style snapshot
  design/brand.json                    resolved film brand snapshot
  design/files/<sha256>.<ext>          pinned logo, user fonts and LUTs
  voice/timeline.json                  existing narration timing, when needed
  render/timeline-v2.json              full composition schedule at production integration
  render/<scene-id>.mp4                picture-only output
  render/<scene-id>.json               input and output receipt
  out/                                 existing final media and caption exports
LIBRARY_STATE/                         studio-library state for the selected library identity
  looks/<look-id>.json
  brands/<brand-id>.json
  design-files/<sha256>.<ext>
```

Film paths in JSON are UTF-8 with forward slashes relative to PROJECT. Library ids and film-relative paths occupy separate namespaces. The host supplies the admitted library identity, including for films stored outside the library root. Applying a look or brand copies its definition and referenced files into the film before publishing the selection. Later library edits affect a film when the user asks to apply them. Keep existing music catalog entries, rights records, mix settings and generated outputs in their current locations.

A v2 scene whose id equals `timeline-v2` case-insensitively uses `render/<scene-id>.scene.json` for its receipt. A successful full picture render publishes the film schedule after committing all selected pictures and receipts. A single-scene render updates that scene's picture and receipt. The previous full schedule stays available until the next successful full render.

## Asset commands

```text
rw assets index PROJECT [--ffmpeg EXE] [--steps]
rw assets add PROJECT SOURCE [--ffmpeg EXE] [--steps]
rw assets remove PROJECT --file assets/relative/name.ext --expected-id SHA256 [--ffmpeg EXE] [--steps]
rw assets restore PROJECT --file assets/name.ext [--ffmpeg EXE] [--steps]
rw assets forget PROJECT --file assets/name.ext [--ffmpeg EXE] [--steps]
```

`index` creates the asset directory on first use and recursively scans regular files. `add` copies one host-selected local file to `assets/<basename>` then scans. An identical existing destination is a successful retry. A different file at that name gives an error and preserves both inputs. `remove` selects exactly one indexed pathname and verifies its current bytes against the reviewed hash. Other copies with the same hash stay available. Refuse removal of the last copy used by the current composition. A retry after removal returns the current index. If a filesystem change succeeds and index publication fails, report the failure and rescan on retry. Recheck the requested pathname even when an older index reports it missing. An external rename, edit or deletion is reconciled by the next scan. A missing referenced asset is a scene validation error.

Every command returns one JSON object on stdout. With `--steps` (0.8.1), lines `{"event":"asset_step","step":STEP,"file"?:"assets/…","limit_ms"?:N}` come first, one before each file (`file`, or `copy` before `add` copies it in) and each step of reading it (`speech_setup`, `probe`, `poster`, `sound`, `speech`), and the reply is the last line. Each of those steps is stopped at `limit_ms` and becomes a warning on that file; the limit grows with the clip's length. A file with a stopped step is not read again for an hour unless it or the tools change. Success is `{"ok":true,"index":Index,"originals":[Kept]}`. Persist only the inner Index. Usage errors exit 2. Operational errors exit 1 with `{"ok":false,"code":"film_error","message":"..."}`. A successful scan can include item-level diagnostics. The following complete record illustrates a spoken clip.

```json
{
  "version": 1,
  "assets": [{
    "id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "kind": "video",
    "file": "assets/shop/arrival.mp4",
    "size": 1820000,
    "duration_ms": 4200,
    "width": 1920,
    "height": 1080,
    "fps": 29.97003,
    "has_audio": true,
    "rotation": 90,
    "poster": "asset-cache/0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef/poster.jpg",
    "transcript": {
      "status": "ready",
      "language": "en-US",
      "words": [{"text": "Ready", "start_ms": 310, "end_ms": 610}]
    },
    "warnings": []
  }]
}
```

### Kept originals (0.8.0)

A film chat has the user's own tools, so the guide's "never overwrite, replace or delete an original" can be ignored. Each file `add` copies in is therefore kept two ways, without taking any tool away from the chat:

* **Read-only.** The copy in `assets/` gets the read-only attribute. On Windows that refuses an in-place write and an ordinary delete: `ffmpeg -y` over it, PowerShell `Set-Content` and `Remove-Item`, `cmd del`, Python and Node writes, Git Bash `>` and `cp`. Measured, not assumed. It does not stop a tool that clears the flag first: Git Bash `rm`/`rm -f`/`cp -f`/`mv -f`, Node `unlinkSync`/`rmSync`, Rust `remove_file`, `del /f`, `rmdir /s /q` and the `-Force` forms of PowerShell's cmdlets all delete or replace it.
* **A second name.** The same file is also hard-linked at `.reelwright/originals/<name>`. A delete or replace through `assets/` removes only that name, so the bytes stay. `index` lists each kept original whose name in `assets/` no longer holds it as `Kept = {"file":"assets/<name>","state":"deleted"|"changed","size":BYTES}`. `restore` links it back. When something outside the film still holds it, as the Recycle Bin does after Explorer's Delete, `restore` copies it in, checks the copy's hash, and pairs the copy instead, because a third name would fail the disk check. Another file at that name is first renamed to `<stem> (changed)<ext>`, so both stay. The original is then made read-only again. `forget` drops the second name, and is refused while the original is still in `assets/`. `remove` clears the flag, deletes the file, and deletes its second name when that is still the same file.

The user can still delete one from Explorer. The shell's move to the Recycle Bin takes a read-only file: measured in a desktop session, though Explorer's own confirmation wording was not checked by eye. The Assets dock then lists it as deleted, with **Put back** and **Let it go**. Files added before 0.8.0, and files a chat writes in `assets/` itself, are neither read-only nor kept.

What it costs on disk: nothing while an original is intact. Both names are one file and the store adds a directory entry. When an original is deleted or replaced outside the app, its bytes stay held until the user puts it back or lets it go. A Put back while the Recycle Bin holds it costs one copy until the bin is emptied. Adding the same bytes under the same name again drops the old second name rather than keeping both. A Library Duplicate or Short, and Add folder of a film's folder, skip `.reelwright/originals/` and link the copies' own second names, so a copy doesn't hold every original twice. An original the source no longer has in `assets/` stays with the source.

Limits: no second name in a film under a OneDrive folder (OneDrive treats hard links badly), and none on a volume without hard links (FAT, exFAT). There the flag alone applies. A tool that clears the flag and then writes into the same file in place changes both names; nothing here can bring that back. Only top-level `assets/<name>` files are kept, which are the files `add` makes. The disk-safety layer still refuses every hard-linked project file except this one pair: a file in `assets/` and its twin in `.reelwright/originals/` of the same film, checked to be the same file, with `assets`, `.reelwright` and `.reelwright/originals` real folders (a junction there could lead a name outside the film).

* `id` is lowercase SHA-256 of the original bytes. Return one row per file, sorted by film-relative path. References by id resolve to the first surviving matching row of the required kind. Size is bytes. Width and height are coded pixels before orientation, fps is average frames per second, rotation is display degrees clockwise normalized to [0,360). Unknown or inapplicable measurements, audio presence and poster are JSON null. A probed silent clip has `has_audio:false`. Documents can have all media fields null.
* Kinds are `video|photo|audio|music|logo|document|font|lut|other`. Classify the media streams and ordinary local file formats. Audio under `assets/music/` is music. An SVG anywhere, or a raster image under `assets/logos/`, is a logo. Fonts accept TTF/OTF and LUTs accept CUBE. Preserve originals of unknown types. Photos and decodable video receive an aspect-preserving JPEG poster, at most 640 px on the long side. Preview generation for SVG uses the restricted SVG renderer described below. Provide a human-readable warning when a decoder cannot produce a poster.
* Transcript status is `ready|no_speech|not_applicable|unavailable`; `words` is always an array. Use `language:null` when inapplicable. For audio-bearing sources decode the selected audio to mono 16 kHz PCM and use installed en-US Windows desktop speech **dictation**. Source-relative integer milliseconds include leading silence. Only emitted recognition results have word times, with nonempty text and ordered intervals `0 <= start_ms < end_ms <= duration_ms` when duration is known. An empty successful recognition pass yields `no_speech`. A missing recognizer, failed decode or interrupted pass yields `unavailable` with a warning. Narration captions continue using their existing known-text alignment.
* Hold the normal film lock. Pin directory chains and source handles during hashing and extraction. Admit regular local media inputs, disallow directory escapes and external demuxer resources. Use the admitted ffmpeg component. The current distribution declares ffmpeg alone. Publish a complete index by atomic replacement after publishing derivatives. Cache expensive extraction by byte hash and extractor revision. Track the local tool/model identity in the cache key and re-evaluate filename-based roles on each scan. Verify the bytes on a rescan, including same-size replacements, and reuse available results across renames and duplicate files. Retry failed extraction or missing derivatives. Missing folders, unreadable inputs and write failures must never turn a partial traversal into an apparently complete index. Clean temporary outputs on failure. Never delete external source files.

## Scene document and validation

```text
rw film scenes validate PROJECT [--input FILE]
```

Without `--input`, inspect `PROJECT/script.json`. A supplied document is a standalone script candidate for the saved film design. The CLI accepts up to 2 MiB (2,097,152 bytes) of UTF-8 script input before parsing. The legacy script validator also applies its existing size check. Resolve assets and design references against PROJECT in both cases. Validation leaves the script, history and approvals untouched. Return `{"ok":true,"version":2,"scene_count":1}` on success (version 1 for a legacy script). Invalid input exits 1 with e.g. `{"ok":false,"code":"invalid_scene","message":"Opening: clip ends after its source.","errors":[{"path":"/scenes/0/layers/0/out_ms","message":"Clip ends at 6200 ms. The source lasts 4200 ms."}]}`. Use JSON Pointer paths, deterministic order and human-readable field errors. Mark malformed JSON at the root with line and column. IO and CLI errors use the asset command convention.

A complete v2 script with no asset dependencies:

```json
{
  "version": 2, "title": "Opening hours",
  "scenes": [{
    "id": "opening",
    "timing": {"kind":"silent","duration_ms":2400},
    "layers": [
      {"id":"back","kind":"shape","shape":"rect","fill":"#132538"},
      {"id":"headline","kind":"text","text":"Doors open at nine","style":"title",
       "transform":{"x":0.1,"y":0.35,"width":0.8,"height":0.3},
       "text_animation":[{"unit":"word","direction":"in","stagger_ms":90,"duration_ms":150,"from":{"opacity":0},"to":{"opacity":1},"ease":"ease_out"}]}
    ]
  }]
}
```

The canonical v2 JSON Schema goes in `crates/rw-agents/src/scene-v2.schema.json` (Draft 2020-12). Root fields are exactly `version:2`, nonblank `title` and nonempty `scenes`. Each scene requires an `id`, a `timing` object and a nonempty `layers` array in back-to-front order. Optional scene fields are `narration`, `sentence_ids`, `transition` and `layout`. Scene ids are unique across the film, layer ids within a scene. Use the existing 1–64 ASCII alphanumeric, hyphen or underscore id rule, Windows device-name exclusions and case-insensitive collision checks. Reject extra fields. Preserve stable IDs across edits and moves.

| Timing object | Other scene fields and duration |
| --- | --- |
| `{"kind":"narration"}` | Require nonempty parallel `narration:["The doors open."]` and `sentence_ids:["opening-n001"]`. Keep the existing one-spoken-sentence rule. Start at the first line's recorded scene boundary and end at the scene end in the assembled narration timeline. |
| `{"kind":"silent","duration_ms":2400}` | Integer duration > 0. Omit both narration arrays. Clip audio is disabled throughout. The music and ambience buses may continue. |
| `{"kind":"live_audio","duration_ms":2400,"layer_id":"camera"}` | Same duration rule and omitted narration fields. The named video layer must supply enabled, audible audio covering the span. Trim and speed determine coverage. |
| `{"kind":"live_audio","duration_ms":2400,"asset":"<audio hash>","in_ms":600,"out_ms":3000,"speed":1,"gain":1}` | A live recording can play under stills, text or charts. Choose exactly one source form. Accept an indexed audio, music or audio-bearing video. The source trim and positive speed must cover the span. Speed and linear gain default to 1. |

Each layer requires `id` and `kind` plus the fields below. Every layer can also carry `transform`, `opacity`, `start_ms`, `end_ms`, `keyframes`, `motion_path`, `mask` and `effects`. Time is integer milliseconds from the scene start. Default visibility is the entire scene, with an exclusive end. For a duration resolved after narration, validate known constraints immediately and recheck temporal bounds against the recorded scene before render. At the last available frame a trimmed video holds its picture to the layer end and its audio ends. Endpoints are sampled on the film frame grid.

| Kind | Content fields |
| --- | --- |
| `video` | Required `asset` (64-hex id), `in_ms`, `out_ms` (source-relative, exclusive). Optional `speed` (positive, default 1), `audio:{"enabled":true,"gain":1}` (default off and unity, linear gain 0–4), `crop`. Check asset kind, source duration, audio availability and `0 <= in_ms < out_ms`. |
| `photo` | Required `asset` (photo). Optional `crop`. Animate crop or transform for pan and zoom. |
| `text` | Required nonblank `text` and `style` (resolved type token). Optional `color`, `align` (left/center/right, default center), `text_animation` and `runs` (ordered spans of Unicode scalar offsets, e.g. `[{"start":0,"end":5,"color":"$accent"}]`). Runs stay within text and do not overlap. |
| `shape` | Required `shape` (rect/ellipse/path), `fill` (color). Path shapes also require `points:[[x,y],...]` with at least three layer-local normalized points, closed on fill. |
| `chart` | Required `chart` (bar_chart/units_stack) and `data` (the full corresponding object from `rw-motion/templates/<chart>.schema.json`). Apply existing semantic rules, including valid callout bar, positive maximum, and the 300-unit total. |
| `logo` | Required `source:"brand"` resolves the film's pinned logo, or `source:"asset"` with required `asset` resolves an indexed logo. Fit with preserved aspect ratio. |

* `transform:{"x":0,"y":0,"width":1,"height":1,"rotation":0,"anchor_x":0.5,"anchor_y":0.5}` shows defaults, each field optional. Position is the top-left of the pre-rotation box in canvas fractions. Width and height are positive canvas fractions. Rotation is clockwise degrees about the fractional anchor. A media or shape box must stay on the canvas unless its rotated box covers all four canvas corners for full bleed. Visible text must fit its box and remain in the inner 90% of each canvas dimension. Keep text layers separate from each other and from foreground media. Full-bleed background media may carry a title. The writer's validate_scenes tool returns the scene, layer, time and repair; the compositor rechecks the actual output frames with its shaped font. Opacity defaults to 1 and stays in [0,1]. `crop:{"x":0,"y":0,"width":1,"height":1}` selects a positive rectangle within the oriented source in fractions before scaling. Source media fills the box by center-cover after crop, except logos, which use contain. Text and charts lay out within the box.
* Layout is an optional expansion before layer overrides. `{"kind":"pip","base":"wide","inset":"detail"}` sets the base to full canvas and inset to `[0.64,0.06,0.30,0.30]` (x,y,width,height). `{"kind":"split","axis":"x","first":"before","second":"after","fraction":0.5}` divides left/right on x or top/bottom on y at a fraction strictly between 0 and 1. Referenced layers must be distinct and present.
* An incoming `transition:{"kind":"dissolve","duration_ms":250,"ease":"linear"}` blends over the beginning of the incoming scene using the outgoing last frame. `cut` has zero duration, `dissolve|wipe_left|whip` have positive duration within the incoming scene. The built-in default is cut. The first scene uses cut. Transitions preserve timeline length and audio sync.

### Animation and effects

`keyframes` is an array of tracks, e.g. `[{"property":"/transform/x","keys":[{"at_ms":0,"value":0.1},{"at_ms":900,"value":0.4,"ease":"ease_out"}]}]`. A track addresses an existing layer value or a declared default by JSON Pointer. Author any visual or playback property on its layer, including crop, text, chart values, asset selection, audio and effect settings. Identity, kind, time bounds and the animation instructions themselves are structural. Values must pass the destination property's type, range and reference checks at every key. Key times strictly increase within layer duration, relative to layer start. The first value holds before the first key and the last holds after the last. Reject duplicate or overlapping target pointers. Numbers, points and RGBA channels interpolate component-wise. Discrete values change at their key with step easing. Playback speed integrates over time. Asset, in-point and out-point changes use step easing and restart playback at the selected source in-point. Validate coverage across those segments.

* Arrival easing is `linear|step|ease_in|ease_out|ease_in_out` or `{"cubic_bezier":[x1,y1,x2,y2]}` with finite controls and x in [0,1]. The named curves use CSS ease-in, ease-out and ease-in-out. Clamp bounded animated values to their legal interval during curve overshoot.
* `text_animation:[{"unit":"character","direction":"out","stagger_ms":20,"duration_ms":200,"from":{"opacity":1,"y":0},"to":{"opacity":0,"y":0.1},"ease":"ease_in"}]` animates a Unicode grapheme or whitespace-delimited word. `unit` is `word|character`, direction is `in|out`, stagger is nonnegative, duration positive. Endpoints accept opacity, x, y and positive scale. Missing channels take their identity values. In starts at the layer start, out aligns its last unit's end to the layer end. Specify up to one entry for each direction in the same array. If their intervals overlap, multiply opacity and scale and add offsets.
* `motion_path:{"points":[[0.1,0.5],[0.3,0.2],[0.7,0.8],[0.9,0.5]],"ease":"linear"}` moves the top-left along a cubic Bézier over layer duration in canvas coordinates. It owns transform x/y. `mask:{"kind":"ellipse","x":0,"y":0,"width":1,"height":1,"invert":false}` clips in local coordinates. Rect and ellipse use this shape. Polygon uses `{"kind":"polygon","points":[[0,0],[1,0],[0.5,1]],"invert":false}`. Geometry and effect parameters may be keyframed.
* Ordered effects use `{"kind":"grain","amount":0.15}`. Grain, glow, blur, vignette, chromatic_aberration, scanlines and vhs accept intensity `amount` in [0,1]. A LUT additionally requires `asset`, an admitted CUBE id. Zero is the identity. Style-wide effects apply to the composed scene, layer effects apply after source masking and before blending. Grain is deterministic from scene, layer and frame. A color is `#RRGGBB`, `#RRGGBBAA` or `$token` from the resolved palette.

For each animated layer the validator estimates the work of checking its sampled states. The estimate is `distinct_times * (static_layer_bytes + sum(128 + largest_key_value_bytes_per_track))`. Count time zero among the distinct key times. Measure the static layer after filling defaults. All byte lengths use compact UTF-8 JSON. A result above 64 MiB (67,108,864) returns a field error at the layer's `/keyframes`. The writer can reduce distinct key times or split the layer.

### Presets and migration

Unversioned scripts keep the existing v1 writer validator, template parameter semantics, IDs, editor history, review and render route. Reject unsupported explicit versions. A new validator or index scan never upgrades a script implicitly. A later explicit `rw film scenes upgrade PROJECT --reviewed-revision REV` expands a validated v1 script in one undoable revision, retaining sentence and element identity. A failure leaves the original usable. A v2 candidate can be validated before the compositor is available. Gate production/authoring on installed v2 capability so an existing engine cannot silently render a draft as four-template content.

`rw film scenes preset PROJECT NAME --params JSON [--scene-id ID]` returns `{"ok":true,"layers":[...]}` for insertion into a scene. `title` expands to a stage backdrop, eyebrow, title with accent runs, rule and subtitle. `statement` expands to backdrop, statement with a highlighted run and caption. `units_stack` and `bar_chart` expand to backdrop and an editable chart layer containing the original data and labels. Preserve the original phrase and numeric validations on input. Expansion uses the current format and, when available for the supplied scene, recorded line beats. Without beats it produces evenly spaced entrance keys starting at 0 ms, 200 ms apart. If the target scene is shorter, entrances finish within its duration. Very short scenes show the complete layers immediately. The result contains ordinary v2 layers. The existing v1 JS path continues to render old projects with their original look.

The upgrade receipt and history entry retain `entry.legacy_ids[scene_id]`. Its `sentences` object maps each old sentence id to its v2 id. Its `elements` object maps each old element id to `{"parameter":"accent","layer_id":"heading","property":"/runs/0"}` or the equivalent layer property. This includes chart parameters such as `/data/unit`. Migration retains directly representable ids and records a stable replacement for an id that conflicts with the v2 naming rules. An old id without a remaining parameter has null layer and property fields. Undo restores the original script, including any such ids.

## Prompt-authored styles and library brands

The writer can invent a style in the first draft. A Director turn can edit it, save it by name, and apply it to another film. The two shipped looks are **Explainer** and **Midnight Stage**. Midnight Stage adapts the earlier proposal film's navy stage, glowing geometric units and charts that draw on. Its 2D definition and generated shapes travel with the engine. A bundled mesh, film frame, logo or track requires its own recorded provenance.

```json
{
  "version":1, "id":"midnight-stage", "name":"Midnight Stage",
  "palette":{"stage":"#101B32","ink":"#F1F6FF","accent":"#59E6CF"},
  "type":{
    "title":{"font":{"bundled":"Inter SemiBold"},"size":0.083,"color":"$ink"},
    "body":{"font":{"bundled":"Source Serif 4 Regular"},"size":0.047,"color":"$ink"}
  },
  "motion":{"ease":"ease_out","pace":1.15},
  "transition":{"kind":"dissolve","duration_ms":240,"ease":"linear"},
  "grade":{"exposure_ev":0,"contrast":1.05,"saturation":0.95},
  "effects":[{"kind":"glow","amount":0.12},{"kind":"vignette","amount":0.16}],
  "music_mood":"measured electronic pulse",
  "captions":{"style":"body","background":"$stage"}
}
```

Named palette entries and type tokens are extensible. Palette entries are literal colors. A type entry specifies its font, positive size as a fraction of canvas height and color. A font is exactly one of `{"bundled":"Inter Regular"}`, `{"bundled":"Inter SemiBold"}`, `{"bundled":"Source Serif 4 Regular"}` or `{"asset":"<font hash>"}`. Pace is a positive multiplier on default animation speed. Exposure is in stops, contrast and saturation are nonnegative multipliers. Explicit layer properties override defaults. Resolve explicit layer values, then film style, then applied brand, then Explainer defaults. Style grade and ordered effects run before captions. A scene with no explicit transition inherits its resolved style transition, except the opening scene, which starts with a cut. The validator uses the same default type and palette when a film has no explicit snapshot.

```json
{
  "version":1, "id":"workshop", "name":"Workshop",
  "palette":{"stage":"#172433","ink":"#FFFFFF","accent":"#E5B052"},
  "type":{"heading":{"bundled":"Inter SemiBold"},"body":{"bundled":"Source Serif 4 Regular"}},
  "logo":{"svg":"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 64 64'><path fill='#E5B052' d='M8 48 L32 8 L56 48 Z'/></svg>"},
  "intro":{"id":"brand-in","timing":{"kind":"silent","duration_ms":700},"layers":[{"id":"mark","kind":"logo","source":"brand"}]},
  "outro":{"id":"brand-out","timing":{"kind":"silent","duration_ms":1000},"layers":[{"id":"mark","kind":"logo","source":"brand"}]}
}
```

Brand heading/body provide the default font for the corresponding title/body tokens. Either sting may be null. Each sting is a v2 scene, inserted with fresh film-unique IDs and rewritten internal references. A reusable sting captures all non-bundled dependencies by hash. Saving a brand validates and raster-tests the model-authored SVG, persists its immutable source under its content hash and retains the editable SVG in the definition. Use resvg offline with a finite viewBox, bounded raster dimensions and no external resources, scripts, DTDs or foreignObject. Pin user font bytes and render with the same typeface locally and on helpers. 3D stings are a later Blender component.

| Bundled dependency | License and shipping record |
| --- | --- |
| Inter Regular and SemiBold | SIL OFL 1.1, © 2016 The Inter Project Authors. Existing fonts and full license at `crates/rw-motion/assets/fonts/Inter-{Regular,SemiBold}.ttf` and `Inter-OFL.txt`. [Upstream license](https://raw.githubusercontent.com/rsms/inter/master/LICENSE.txt) |
| Source Serif 4 Regular | SIL OFL 1.1, © 2014–2023 Adobe, reserved font name Source. At the brand step, vendor the unmodified upstream font, its release digest and `SourceSerif4-OFL.txt` beside Inter. [Upstream license](https://raw.githubusercontent.com/adobe-fonts/source-serif/release/LICENSE.md) |
| resvg | Dual MIT / Apache-2.0. At integration pin the crate and lockfile, record both license files, and inventory the included transitive dependencies in the release notices. [Upstream repository](https://github.com/linebender/resvg) |

## Writer and Director interfaces

The host binds PROJECT, LIBRARY and picked attachments. Chat supplies data and asset ids. Keep native file selection in the host and pin imported bytes before exposing them to either provider. A path printed in a JSON reply is insufficient for visual inspection. `asset_poster` returns actual MCP image content (a bounded, admitted JPEG), and transcripts are pageable by word. The writer can choose a clip from its content even when its name has no descriptive value. Existing host prompt preferences, recorded answers and `ask_user` work with both providers. No new engine preference store is required for the tray.

The native Studio host calls `rw_studio::director::director_send_with_library(&project, send, mode, Some(&library_root), emit)` with its selected library. This re-exports `rw_agents::director::send_with_library`. The CLI equivalent is `rw-agents director send --project PROJECT --library LIBRARY`, reading the normal send object on stdin. The library directory identity is bound to the request and its provider session. A send through `director_send_with_mode` has no library grant. For a new composed film, `rw film make PROJECT --library LIBRARY` binds the same catalogue for writer reads.

The following signatures specify native tool argument keys. A trailing `?` indicates an optional field. `R` expands to `reviewed_revision`, `L` expands to `library_revision`. Both values are opaque SHA-256 strings from a current read. `JSON` is an object supplied directly as a tool argument. CLI `--input FILE` reads one JSON document. Host wrappers call the same native operations. Future commands in this section are delivered with their corresponding implementation steps.

| Task | Native tools and arguments | CLI or stored result |
| --- | --- | --- |
| Inspect, import and forget assets | `asset_list(offset?,limit?)`, `asset_poster(id)`, `asset_words(id,offset?,limit?)`, `asset_index(R)`, `asset_add(R,attachment_id)`, `asset_remove(R,file,expected_id)` | Asset commands above. Reads return `{revision,items,next_offset}` or a single image. Asset add takes a current session attachment id. |
| Draft, validate and review the entire film | `film_state(offset?,limit?,scene_id?)`, `validate_scenes(draft)`, `replace_composition(R,script)`, `upgrade_scenes(R)` | At writer integration, `rw film draft validate PROJECT --input FILE` checks the proposed script, design and aspect together. For a standalone composition edit use `rw film scenes validate PROJECT [--input FILE]`, then `rw edit replace_composition --project PROJECT --args JSON`. Explicit upgrades use scenes upgrade. |
| Scenes, presets and timing | Existing `add_scene(R,scene,before_scene_id?)`, `move_scene(R,scene_id,before_scene_id?)`, `remove_scene(R,scene_id)`, plus `replace_scene(R,scene_id,scene)`, `expand_preset(name,params,scene_id?)` | `rw edit COMMAND --project PROJECT --args JSON` and scenes preset. A full replacement edits scene timing, layout or transition. |
| Layers, animation and grading | `put_layer(R,scene_id,layer,before_layer_id?)`, `move_layer(R,scene_id,layer_id,before_layer_id?)`, `remove_layer(R,scene_id,layer_id)` | Same edit CLI. Put inserts a new layer at the requested position or replaces an existing id in place. Move appends when the target is omitted. Full layer data includes all tracks, mask and effects. |
| Create and revise a film style | `get_style()`, `set_style(R,style)` | `rw film style get PROJECT`, `rw film style set PROJECT --input FILE --reviewed-revision REV`. Returns `{ok,revision,style}`. |
| Save or retrieve a look by name | `list_looks()`, `get_look(id)`, `save_look(L,style)`, `apply_look(R,L,id)` | `rw looks list LIBRARY`, `rw looks get LIBRARY ID`, `rw looks save LIBRARY --input FILE --library-revision REV`, `rw looks apply LIBRARY ID --project PROJECT --reviewed-revision REV --library-revision LREV`. |
| Build, inspect, revise and use a brand | `list_brands()`, `get_brand(id)`, `save_brand(L,brand)`, `apply_brand(R,L,id)`, `insert_sting(R,which,before_scene_id?)` | Same list/get/save/apply forms under `rw brands`. `rw edit insert_sting --project PROJECT --args JSON`, which = intro/outro. Save replaces a definition atomically and resolves referenced files from the identified film catalog if supplied. For user font/LUT/sting imports, pass `--project PROJECT` to save. |
| Output and hearing the result | `set_format(R,aspect_ratio)`, `set_mix(R,settings)`, `mix_preview(R)`, `render_film(R,captions)` | Existing `rw film format PROJECT --aspect-ratio RATIO`, `rw film mix PROJECT --settings JSON`, `rw film mix-preview PROJECT`, `rw film make PROJECT --captions off\|export\|burn-in\|both`. Existing review stops apply. |

List/get library results include `library_revision` plus `items` or the definition. Save returns `{ok:true,id,library_revision}`. A save to the library is independent of applying a definition to a film. An explicit request for both carries distinct, replayable save and apply receipts. Apply returns `{ok:true,id,revision,library_revision}`. Film writes report the new revision and existing edit/history fields. Every Director mutation uses the host-bound identity and call id, revalidates the reviewed revision under lock, and returns the original receipt on identical replay. Changing a library record also checks L under its own lock. Apply and save-with-project take the library lock before the film lock. Bind film revision to script, asset manifest and pinned design content as well as existing settings and history. Paging uses the current 1–64 item limit and bounds individual tool responses. Poster bytes travel in an image response independent of the control frame ceiling. The 256 KiB MCP control-frame ceiling applies to validate and approve calls, including requests that carry a draft. An oversized tool call receives a size error before any state change. File-input validation and MCP admission enforce their respective limits.

### First draft and approval

The script writer has a 900-second provider budget. Set it per run with `rw film make PROJECT --script-timeout-seconds 1200` or through the Studio writer setting `writer.script_timeout_seconds` (a positive integer in seconds). A resumed request retains its original budget. During an active turn, the coordinator streams `{"event":"writer_progress","stage":"script","status":"writing","message":"Still writing","request_id":"REQUEST","elapsed_s":10,"budget_seconds":900}` about every ten seconds. Studio exposes that progress in its job view. Stop targets the active job or writer request.

In 0.3.1, `rw film make` returns this terminal record when the selected writer reaches its plan's usage limit. The script stage in `state.json` retains the same status and report.

```json
{"ok":true,"stage":"script","status":"provider_limit","event":"provider_limit","code":"usage_limit_exceeded","provider":"codex","request_id":"1764100000123456789","resets_at":"2026-12-02T23:33:00Z"}
```

`provider` is `codex` or `claude`. `resets_at` is an absolute UTC time or null. A provider that reports only a local clock or date can supply an optional `reset_hint` for display. With neither value, display the limit and omit the reset time. The user can retry or switch providers explicitly.

If the writer reached its limit after accepting an answer, resending that answer to `rw-agents answer` returns the same `provider_limit` receipt, including the request ID and any reset information. A different answer to the same question is refused. An explicit Make retry resumes the bound writer.

After `rw-agents switch-provider --project PROJECT --request-id REQUEST --provider PROVIDER` returns `draft_ready` for a first draft, Studio can call `rw film make PROJECT` with the same library. Make verifies the replacement writer's saved draft against the current film and applies the normal review policy. With `--review-script stop`, the response is `awaiting_review` and its `writer` field contains the completed request's receipt. Replaying the receipt preserves that writer's settings and attachment permissions even if Studio resends earlier composer choices.

Make uses that receipt when the local writer grant records a switch from the paused request ID and provider. A switch back retains the intermediate requests. Independent writer requests and older grants without a saved switch record use the ordinary settings and attachment checks.

At chat-authoring integration the provider returns a closed envelope with four required fields, `{"script":V2,"aspect_ratio":"9:16","style":StyleOrNull,"brand":BrandOrNull}`. The aspect enum is `16:9|9:16|1:1|4:5`. For an unspecified shape use the selected film format (16:9 on a new film) or the user's standing preference. The provider envelope schema in `rw-agents/src/script.schema.json` references the separate `scene-v2.schema.json` for its `script` field. The existing title/lines stage keeps its original schema as `fixed-stage.schema.json`. `film/format.rs::writer_schema`, the film prompt in `film.rs`, both provider adapters and the SDK MCP server use this envelope for capable runtimes. Inline local references for providers that require a standalone schema.

The future `validate_scenes(draft)` tool and `rw film draft validate PROJECT --input FILE` read the complete envelope. Validate the proposed style and brand, including restricted SVG rasterization and admitted font, LUT and sting dependencies. A non-null definition replaces the corresponding saved snapshot in a private validation context. A null field inherits the film snapshot, with built-in style defaults for a new film. Resolve scene layers, stings and type tokens in that context at the proposed aspect. Thus a first-draft logo layer can refer to the brand created in the same prompt. Return `{"ok":true,"draft_revision":REV,"aspect_ratio":"9:16","scene_count":1}` or an `invalid_draft` error with JSON Pointers starting at the envelope root, for example `/brand/logo/svg` or `/script/scenes/0/layers/0/asset`. Validation writes no film or library design.

Review presents the pending script, aspect, style and brand. The draft revision binds the entire normalized envelope, resolved inherited design, source hashes, checked dependency bytes and base project revision. On approval the coordinator holds the film lock, rechecks those identities, then publishes `script.json`, `film.json.aspect_ratio` and the design snapshots and files as one recoverable film edit. Preserve unrelated film metadata. Stale inputs require a fresh review. An identical approval retry returns its original receipt. A library save requires its own reviewed library revision and receipt.

### Request changes to a pending draft (0.3.1)

Studio gets the displayed proposal and its `draft_revision` from `rw film review PROJECT --stage script`. For **Ask for changes**, call `rw_studio::director::director_send_for_draft(project, request, mode, library, &displayed_draft_revision, emit)`. The request carries the user's words and the usual stable Director request ID. The CLI equivalent accepts the same send request on stdin.

If Make cannot read the reviewed handoff or brief, it returns an error and keeps the Director amendment and its revision. Once access is restored, `rw film make PROJECT --review-script stop` returns that same proposal. A verified change to the brief or film inputs requires a fresh draft.

```text
rw-agents director send --project PROJECT --draft-revision REV
{"request_id":"revision-01","provider":"codex","text":"Retitle the opening A Closer Look."}
```

The Director reads `film_state({"view":"pending"})`. Its result has a top-level `draft_revision`, the published film's `revision`, and the proposal's paged scenes in `data`. To inspect layers, pass `scene_id`, `offset` and `limit`. To inspect a proposed design, pass `section:"style"` or `section:"brand"`. A small design is in `data.value`. For a large design, concatenate the JSON text from `data.fragment` across pages using `data.next_offset`. The default published view signals a waiting proposal with `data.pending_draft:true`.

For a new title, the Director calls the following MCP tool using the revision from the user's review.

```text
revise_pending_draft({"reviewed_draft_revision":"<draft_revision>","edits":[{"op":"replace","path":"/script/title","value":"A Closer Look"}]})
```

The tool accepts 1–64 ordered JSON Pointer edits to the proposal's `script`, `style`, `brand` or `aspect_ratio`. Use `add` or `replace` with a `value` (including JSON null), or `remove` with just a `path`. The engine validates the resulting composition and saves the whole change together with its request receipt. A successful reply includes `status:"awaiting_review"`, `changed` and the new `draft_revision`. Refresh the review from the engine and use that revision for approval. A `stale_draft_revision` response requires another review. The original writer handoff remains available for attribution.

For the prompt "Make a vertical promo, open on the lift, bring each word in, and design a brand," the writer uses the indexed clips and posters to choose the opening source by id. It submits `aspect_ratio:"9:16"`, the proposed brand and a script with the brand logo and a staggered text layer. Approval carries all three decisions into production. Later Director turns can change the opening trim, mark or shape using the same revision-checked edit tools.

## Compositor, sound and helper jobs

1. Compile the validated script and resolved design into a scene plan for the existing shapes and frame rate. `16:9` is 1920×1080, `9:16` is 1080×1920, `1:1` is 1080×1080 and `4:5` is 1080×1350. Compute scene boundaries once in integer samples/frames. When production integration lands, write the full ordered scene plan to `render/timeline-v2.json`. Voice production keeps its existing behavior through the asset index and standalone validation milestones. The production coordinator requests existing English narration only for scenes whose timing kind is narration. Each resulting scene WAV and its local line offsets are projected onto the film clock. Silent and live-audio spans contribute their declared duration. A schedule record has `{"id":"opening","kind":"live_audio","start_sample":0,"end_sample":115200,"narration":null}` under `{"version":2,"sample_rate":48000,"scenes":[...],"duration_samples":115200}`. Narrated records carry `"narration":{"wav":"voice/scenes/opening.wav","sha256":Hash,"lines":[{"id":"opening-n001","start_sample":0,"end_sample":96000}]}`. Line offsets are relative to the scene. Scene intervals are contiguous, ordered and end-exclusive.
2. `rw-motion check --project PROJECT` and `rw-motion film --project PROJECT --ffmpeg EXE` consume the same plan, aspect and resolved dependency set. For each required video, stream frames from the admitted FFmpeg decoder through a bounded queue, use presentation timestamps for variable-rate media, and rotate the source once. Decode stills once. Render photo/video image layers, shaped text, paths and charts through the existing Skia backend and CPU fallback. Apply crop, local masks/effects, transform and alpha, then scene grade, transition and captions. Existing H.264 per-scene outputs can still be joined. Include outgoing picture identity where a transition depends on its last frame.
3. Include ordered layers, referenced source hashes, selected font and SVG bytes, LUTs, style, brand, actual local line timings, adjacent transition input, output dimensions, decoder/compositor revisions, encoder settings and selected caption cues in the relevant stage hashes. Stop/notify reviews bind the presented storyboard, soundtrack and final cut revisions. Recheck pins at use. On a failure retain the last complete output and its receipt.

   With zero narrated scenes, voice review yields `{"ok":true,"stage":"voice","status":"not_applicable","reason":"no_narration"}` and production proceeds under every voice-review policy. Skip voice synthesis, its completion prerequisite and the WAV lookup. If a later edit introduces narration, admit a fresh voice review. For a mixed film, bind the voice review to exactly the narrated scene ids, line ids, timing, generation inputs and WAV hashes. Music review, preview and join consume the full ordered composition schedule, including every silent/live interval and clip input. They place the reviewed narration at its scheduled offsets. Cut review also binds the full schedule and prepared mix to the verified picture and final media hashes.

   A Director `mix_preview(R)` call is a presentation of a reviewable artifact. Check R under the film lock before producing a new preview. Keep the mix inputs pinned through encoding, output verification and recording the presented music revision. Reply with the existing `{ok,path,sha256,duration,revision,credits}`, where `revision` is the music review revision accepted at that gate. On identical call-id and argument replay return the saved receipt without re-encoding or re-presenting the mix. A reused id with different arguments or a new call with a stale R fails before recording a presentation. Preserve a prior approval when presenting the same music revision.
4. Compute audible clip stems from the same source interval, speed mapping and layer timeline. Trim, change tempo, resample to the mixer rate, delay and apply envelopes. Stable mixer key is `scene-id/layer-id` for video and `scene-id/@span` for a direct live-audio source. A timing reference to a video layer uses its existing stem. Proposed `kind:"clip"` extends the current mixer with `{"kind":"clip","clip_id":"opening/camera","gain":1,"mute":false,"solo":false,"pan":0,"keyframes":[]}`. Automatically materialize each enabled source once. The existing limit of 16 manually configured non-narration tracks applies to user tracks. Generated clip stems and their keyed control overrides occupy zero manual slots. Seventeen sequential clips must all play, including in a film with 16 existing manual tracks. For long or overlapping timelines, render bounded batches of at most 16 clip stems to lossless floating-point intermediates at the project sample rate. Sum batches on the same absolute timeline without intermediate normalization or clipping. Evaluate solo across all audible buses before batching, apply clip controls once per stem and apply the final ducking/mastering policy once to the combined mix. Preview and final export use the same deterministic ordering and batch plan. User gain multiplies the layer gain. Treat mute/solo, ducking and mastering like the other non-narration tracks. Distinguish existing credited music from anonymous source audio. Use one prepared mix identity and graph for preview, review and final join, including entirely live or silent films.
5. Bridge protocol 3 already carries owner-bound requests, input names, sizes and SHA-256. Use flat input names, e.g. `plan.json` and `<hash>.mp4`. The proposed `rw-motion render-plan --input FILE --output DIR --ffmpeg EXE` reads a manifest `{"version":2,"scene":Scene,"width":1080,"height":1920,"fps":60,"duration_ms":2400,"sentences":[],"style":Style,"brand":BrandOrNull,"inputs":[{"asset":Hash,"name":PlainName,"size":Bytes,"sha256":Hash}]}`. Sentences are scene-relative `{id,start_ms,end_ms}`. Include pinned adjacent frame, caption cues and fonts when used, as named manifest inputs. Admit a matching compositor, decoder and v2 render-plan capability, check input inventory before execution and validate returned MP4 and receipt before publication. Arguments are a fixed binary plus argv under the helper's job folders. Existing bridge frame, inventory and owner limits apply. A helper without the required runtime reports ineligible and the coordinator can schedule locally. The final sound mix stays on the project machine.

## 0.3.1 and 0.3.2 interfaces

These are contract-only milestones.

| Version | CLI and native chat tool | Request and result |
| --- | --- | --- |
| 0.3.1 cutdowns | `rw film cutdown PROJECT --input FILE`; `create_cutdown(R,request)` | `{"id":"teaser","aspect_ratio":"9:16","segments":[{"scene_id":"opening","in_ms":200,"out_ms":2000,"focus":[0.58,0.45]}]}`. Writer selects hooks and their playback order. Times refer to the reviewed source scene. Reframe around normalized focus, retime clips, captions and audio together. Allow 9:16, 1:1 or 4:5. Return `{"ok":true,"project":"cutdowns/teaser","source_revision":REV,"duration_ms":1800}`. Produce a derived editable project. |
| 0.3.1 thumbnail/cover | `rw film cover PROJECT --input FILE`; `create_cover(R,request)` | `{"id":"launch","platform":"youtube","width":1280,"height":720,"source":{"scene_id":"opening","at_ms":500}}` or `"source":{"layers":[Layer,...]}` evaluated at t=0. The writer selects destination dimensions, e.g. 1280×720 for a landscape thumbnail and 1080×1920 for a vertical cover. Return `{"ok":true,"path":"out/covers/launch.png","width":1280,"height":720,"sha256":Hash}`. |
| 0.3.2 translated captions | `rw film captions-translate PROJECT --language es --mode export\|burn-in\|both`; `translate_captions(R,language,mode)` | Translate reviewed caption cue text using stable cue ids and original cue intervals. Persist `captions/<language>.json` with `{"language":"es","source_revision":REV,"cues":[{"id":"c1","start_ms":120,"end_ms":1060,"text":"Abrimos hoy."}]}`. BCP 47 language tags are normalized and validated before use in filenames. Burn complete translated cues when target word timings are absent. `{"ok":true,"language":"es","srt":"out/captions.es.srt","vtt":"out/captions.es.vtt","film":"out/film.es.mp4","source_revision":REV}` shows both mode. Unrequested outputs are null. |

## Independently mergeable implementation steps

Each step exposes only the capability it implements. File names below are relative to the repository root. New module names also identify the ownership boundary.

1. **Contract.** `docs/CONTRACT-0.3.md`. Commit before engine work and send the revision to the independent reviewer and lead.
2. **Asset index.** `crates/rw-core/src/{assets.rs,assets/media.rs,assets/transcribe.ps1,main.rs,lib.rs}`, the SVG poster decoder in `crates/rw-core/src/assets/svg.rs`, `crates/rw-core/{Cargo.toml,Cargo.lock}`, the root `Cargo.lock`, and `crates/rw-core/tests/assets_cli.rs`. Reuse project locking, safe directory handles, atomic publication and the existing child/sidecar admission. Exercise a real fixture with audio, rotation, poster and Windows dictation, then rename, replace, deduplicate and remove using normal entry points. Check idempotence, last-good index on error and timestamps against the source. Before the scene validator lands, check hash references conservatively when removing an asset from a project containing a v2 draft.
3. **V2 schema and validation.** `crates/rw-agents/src/{scene-v2.schema.json,scene_schema.rs,scene_v2.rs,scene_v2/animation.rs,lib.rs}`, `crates/rw-core/src/{scenes.rs,assets.rs,main.rs,lib.rs}`, and `crates/rw-core/tests/{scenes_cli.rs,assets_cli.rs}`. Unicode grapheme counting adds a dependency to `crates/rw-agents/Cargo.toml` and its lockfiles in the root, rw-core, rw-agents and mcp-sdk. Reuse the v1 validator and canonical chart schemas, add asset-aware CLI validation and path-specific diagnostics. Exercise all six kinds, timing modes, transitions, animation and layout, legacy validation, and malformed and stale references. Validate a candidate without replacing a film. **This is the stopping point for the current engine assignment.**
4. **Design catalog.** `crates/studio-library/src/{lib.rs,design.rs}`, `crates/rw-core/src/{design.rs,main.rs,lib.rs}`, `crates/rw-motion/{src/fonts.rs,assets/fonts,looks}`, affected Cargo manifests/locks and `tools/release/license-notices.mjs`. Implement snapshots, look/brand commands, scoped SVG rasterization, user font admission, bundled looks and notices.
5. **Local v2 picture and timeline.** `crates/rw-motion/src/{film.rs,templates.rs,composition.rs,dl.rs,gpu.rs,bin/rw-motion.rs}`, `crates/rw-core/src/{film.rs,project.rs,review.rs,narration_plan.rs}`. Add preset expansion, explicit upgrade, timing projection, clip decode, layers, animation and hashes. Gate v2 output until sound assembly is ready. Test all four shapes and legacy render receipts.
6. **Clip sound and production gates.** `crates/rw-core/src/{film.rs,mix.rs,join.rs,review.rs,captions.rs}` and `crates/caption-track.rs`. Assemble the combined timeline, mix/preview, localized invalidation and matching review receipts. Enable local capability after picture, audio and v1 checks.
7. **Chat authoring and editing.** `crates/rw-agents/src/{film.rs,film/format.rs,film/binding.rs,script.schema.json,fixed-stage.schema.json,attachments.rs,director.rs,session/interactive.rs,session/director_tools.rs}`, `crates/rw-agents/mcp-sdk/src/{main.rs,director_tools.rs}` and `crates/rw-core/src/{director.rs,history.rs,scene_edits.rs}`. Bind both provider adapters, attach images and words, admit draft bundles, save library definitions by chat and journal revision-checked edits. Keep generic-stage compatibility. Claude owns Studio/host integration.
8. **Helper rendering.** `crates/rw-bridge/src/{protocol.rs,job.rs,transfer.rs}`, `crates/rw-worker/src/jobs.rs`, `crates/rw-motion/src/{film.rs,bin/rw-motion.rs}`, `crates/rw-core/src/film.rs`. Admit manifest jobs and certify result equivalence with the local plan.
9. **Derivative media, then translated captions.** Future 0.3.1 uses `crates/rw-core/src/{cutdown.rs,cover.rs,main.rs}` and `crates/rw-motion/src/film.rs`. Future 0.3.2 uses `crates/rw-core/src/{captions.rs,main.rs}` and `crates/rw-agents/src/film/captions.rs`. Each adds the corresponding native tools in the same Director/MCP files as step 7.
