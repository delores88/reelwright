# Shorts cut by hand (0.9.2)

**Make a Short from this** (the Library's right-click menu on a film) makes a Short without the chat. The Short is its own film, a copy in the source film's project; the source film is not changed.

The dialog asks for:

- **Shape**: 9:16 (1080 x 1920), 4:5 (1080 x 1350) or 1:1 (1080 x 1080).
- **The frame**: ONE crop window for the whole Short, never a different one per shot. It is the largest window of the shape inside the picture. Drag it over the still, nudge it with the arrow keys, or pick Left, Centre or Right (Top and Bottom when the picture is taller than the shape).
- **Part of the film**: start and end in seconds on the source film's edit. When the film is the one open, they start from the clips selected in the timeline; an empty end is the end of the film.

## What it writes

The copy's `edit/timeline.json` becomes the Short (`rw_studio::timeline::short`):

- `width` and `height` are the shape's.
- Only the chosen part is kept, moved to start at 0: clips are trimmed at both ends (a clip whose head is cut loses its transition), titles and pictures are trimmed, markers move with it, sound is cut to the same part.
- Every full-frame video clip gets the same `crop`: `{ "x", "y", "w", "h" }`, fractions of the source picture from its top left (`TIMELINE.md`, `SETTINGS.md` `item.crop`). The renderer cuts the window out before the scale and grows it to cover the frame, in the preview and in the export alike. Nothing is baked: the Short is still an edit of the same sources, and Undo in the Short brings back the whole copy.
- A clip in a box (a camera over a screen recording) and a picture keep their place in the window: their `x`, `y`, `w`, `h` move and scale with it, and one that falls wholly outside is left out.
- The edit's `short` key records the cut: `{ "aspect", "across", "down", "from", "to", "crop" }`. `across` and `down` say where the window sits: 0 is the left (or top) edge, 0.5 the centre, 1 the right (or bottom) edge.

The copy's `film.json` gets `aspect_ratio` and `short` (`aspect_ratio`, `target_duration_seconds`, `from_seconds`, `to_seconds`, `crop`), and its brief says the shape, the part and that one crop window is kept for the whole Short.

A film with no edit (one the chat writes scene by scene) has nothing to cut: the copy's brief asks for a 60-second Short in the chosen shape instead.

## The film's chat

The chat reads and sets the same values in the Short's `edit/timeline.json`: the frame's shape is `width` and `height`, the window is each video clip's `crop` (keep it the same on every clip), and the part is the clips' `in`, `out` and `at`. The app's command is `library_duplicate` with `short: true` and `cut: { "aspect", "across", "down", "from", "to" }`.
