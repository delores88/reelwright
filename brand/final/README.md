# Reelwright brand: Reel Bloom, final package

Polished from the tile the owner chose on 2026-11-24 (`brand/concepts/r2-b1`, see `brand/CHOSEN.md`). Same design: a film reel seen front-on, a cyan-to-blue neon rim, six openings lit like a painter's wheel, a warm cream play triangle as the hub, one glint, on deep navy. **Start with `board.png`.**

## Files

| File | What |
|---|---|
| `board.png` | One sheet with everything below, for approval |
| `tile-1024.png`, `tile-512.png`, `tile-256.png` | The app tile (rounded square, transparent corners) |
| `mark-1024.png` | The mark alone, transparent, with its glow and glint |
| `mark-on-light-1024.png` | The mark on `#f5f6fa`: no glow, a thin navy keyline outside the rim, a slightly deeper rim, a soft shadow |
| `small/tile-48.png`, `-40`, `-32`, `-24`, `-20`, `-16` | Small icons, each drawn for its size (not reductions of the tile) |
| `icon.ico` | 16, 20, 24, 32, 40, 48 (the small icons, pixel for pixel), 64, 128, 256 (the tile) |
| `marketplace-icon-512.png` | The tile at 512, for the Marketplace listing |
| `marketplace-thumbnail-1600x900.png` | Mark, name, and the line "Narrated 4K films, made with AI" |
| `lockup-dark.png`, `lockup-light.png` | Mark beside "Reelwright", from the render. These are the master lockups |
| `lockup-dark.svg`, `lockup-light.svg` | Vector lockups: same geometry and colours as gradients, wordmark as outlines, no fonts or images referenced. Flatter than the render; use where vector is required |
| `tokens.css` | Interface palette taken from the mark |
| `sting/reelwright-sting-1080p60.mp4` | 2.8 s logo build, 1920x1080, 60 fps, H.264 at CRF 10, silent. Encoded from 16-bit frames so the dark backdrop is dithered, not banded |
| `sting/frames/0000.png` ... `0167.png` | The sting's frames; `sting/strip.png` is six of them |
| `src/` | The scripts that made all of this. `_work/` holds their intermediate renders |

## Palette

| Role | Hex |
|---|---|
| Background (tile edge to centre) | `#050a1b`, `#0a1330`, `#10214f`, `#12265c`, border `#1e3572` |
| Accent: the rim | `#39ecff` to `#2b8bff` to `#3a55ff` |
| Highlight: the play triangle | `#ffffff` core, `#fff4d2` cream, `#ffcf5e` edge |
| Chart: the six openings | amber `#ffb02e`, mint `#3df0a2`, cyan `#22e2ff`, blue `#2a7dff`, violet `#7a57ff`, orchid `#c25cff` |
| Text | `#f3f6ff`, muted `#a3b3dc`, faint `#6f80ad` |
| Status (separate tokens) | success `#34d17f`, warning `#ffd84a`, error `#ff7a2f` |

No red anywhere. That includes the error colour, which is a hot orange; if the app needs a conventional red for errors, that is the owner's call to make.

## What changed from the chosen tile

- **Gaps evened.** The chosen tile had spokes 0.121 wide, a 0.068 moat round the triangle and a 0.092 band under the rim (in reel units). They are now 0.111, 0.098 and 0.092. Nothing else in the geometry moved.
- **Cleaner edges.** Rendered at 2048 px and 256 samples, then reduced (was 1024 px, 64 samples).
- **Glow controlled.** The widest wash of bloom is roughly halved, so the navy stays deep and the rim reads as a tube.
- **One crisp glint.** Same place on the rim; a small hot core with two thin tapered needles, where the old one was a soft cross.

## Small icons

48, 40 and 32 px keep six openings with a thicker rim and a larger triangle. 24, 20 and 16 px merge the six openings into three, each carrying the two hues of the pair it replaces; the left one leans teal so it does not read as a thicker rim. Edges on the centre row and column are placed on whole pixels.

## Wordmark

Inter SemiBold (SIL Open Font License), tracking -12/1000 em, with these pairs set by hand: Re -10, el +2, lw +6, wr -8, ri +2, ig +2, gh +2, ht -2. No tagline.

## Sting timeline

0.00 the dark glass reel fades up, turning clockwise as it settles. 0.15 the rim lights, one head of light running round the tube. 0.80 the openings bloom one by one from the hub outward (mint, amber, orchid, violet, blue, cyan). 1.60 the reel locks and the play triangle ignites. 2.00 the glint lands. 2.32 to 2.80 hold. The last frame is the approved mark exactly.

## Rebuild

```
python-with-bpy   src/build_hero.py lit 2048 256
python-with-bpy   src/build_hero.py unlit 2048 256
python-with-bpy   src/glyphs.py
python src/compose.py
python src/small_icons.py
python src/sting.py
python src/svg_lockups.py
python src/package.py
```

## Known weaknesses

- At 16 px the reel reading is gone: it is a blue ring, a cream play triangle and three flecks of colour. It is recognisable as this app, but not as a film reel.
- The sting is built in 2D from two renders (lit and unlit). The reel's turn is a rotation of the picture, so its highlights turn with it; it is a 50 degree move in the dim first second, but it is not a true 3D spin.
- The sting was checked as stills and by measuring the change between consecutive frames (no jumps; the last 30 frames are a still hold). Nobody has watched it in motion yet, and it has no sound.
- The SVG lockups are a gradient rendition, visibly flatter than the rendered PNGs.
