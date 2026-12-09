# Chosen Reelwright mark: Reel Bloom

**The owner picked `r2-b1` Reel Bloom on 2026-11-24** ("This one"), from the six round-2 tiles in `brand/review/round2-directions-all6.jpg`.

**What it is:** a film reel seen front-on with a glowing cyan-to-blue rim, six openings lit like a painter's color wheel (teal, green, amber, violet, indigo, blue), a warm cream play triangle as the hub, and one glint on the rim, on a deep navy tile.

**Source:** `brand/concepts/r2-b1/` (`build.py`, `tile-1024.png`, `NOTE.md`). Every other concept folder stays as it is; never delete them.

## What "polish" means here
The owner chose this look. **Keep the design.** Polishing is finish and packaging, never a redesign:
- cleaner edges, even gaps between the openings, controlled glow, one crisp glint;
- the same silhouette, colors and proportions they picked.

## Known weak spot to fix in the small sizes only
At 24 and 16 px the tile shrinks to a blue dot with specks. The small icons get their own simplified artwork: a thicker rim, fewer and larger openings, and a larger play triangle, still shaded, so it stays recognizable in the taskbar.

## Final package (`brand/final/`)
| File | What |
|---|---|
| `tile-1024.png`, `tile-512.png`, `tile-256.png` | The app tile |
| `mark-1024.png` | The mark alone on a transparent background |
| `mark-on-light-1024.png` | The mark on `#f5f6fa`, adjusted so it holds on a light page |
| `small/tile-48.png`, `-40`, `-32`, `-24`, `-20`, `-16` | Simplified small icons, each made for its size |
| `icon.ico` | 16, 20, 24, 32, 40, 48, 64, 128, 256, using the small icons at the small sizes |
| `marketplace-icon-512.png` | Square, for the Marketplace listing |
| `marketplace-thumbnail-1600x900.png` | 16:9 listing thumbnail: the mark, the name, and one line saying what the app does |
| `lockup-dark.png`, `lockup-light.png` (and `.svg` if practical) | The mark beside the word "Reelwright" |
| `tokens.css` | The interface palette taken from the mark |
| `board.png` | One sheet showing all of the above, for the owner's approval |
| `sting/` | A 2 to 3 second animation in which the logo builds itself: the rim lights, the openings bloom one by one, the play triangle glows, the glint lands. 1080p60 MP4 plus the frames |

**Wordmark:** set in Inter SemiBold (SIL Open Font License; a copy is in `spikes/s2-motion/engine/assets/fonts/`), with letter-spacing tuned by eye. No tagline.

**Interface tokens:** deep navy background, the rim's cyan-blue as the accent, the play triangle's warm cream as the highlight, and the six opening colors as the chart palette. Error, warning and success colors are separate tokens.
