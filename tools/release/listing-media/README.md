# Listing media for deloresai.com/media/reelwright/

The manifest points at https://deloresai.com/media/reelwright/icon.png and thumbnail.png, the route the Marketplace chat proposed on 2026-11-24 for private-source apps (MyCast, TuningSpork and PhaseForge use it). These files are copies of brand/final/marketplace-icon-512.png and marketplace-thumbnail-1600x900.png.

They are not uploaded. Deploying them to the Marketplace site needs the owner's word in the codex-marketplace chat at ship time, together with at least one real screenshot of the finished interface (screenshot-1.png).

Release identity (lead's call, the owner can change it): 0.0.1-beta.1 on the beta channel, as early access. Set it in app/src-tauri/tauri.conf.json after the interface branch merges.

## Screenshot

`screenshot-1.png` (1600x1000) is the headless-pipeline shot `film-playing` (`app/design/src/shoot-app.mjs`, copied unchanged from `app/design/build-shots/film-playing.png`): the real built interface playing the real film "The Morning Count" that the slice 2 end-to-end run made. It is the interface in its browser preview serving that film's files, not a capture of the installed Tauri window; the interface source has not changed since the shot was taken (no commits to `app/src` or `app/design` after 867781c). Regenerating it needs the end-to-end film folder again (`cargo run -p rw-studio --example film_e2e`, a live Codex session), which was not rerun overnight.

The manifest's `screenshots[0]` points at https://deloresai.com/media/reelwright/screenshot-1.png. It is not uploaded: it ships with the icon and thumbnail at ship time, on the owner's word to codex-marketplace.

**2026-11-25:** stale. The interface has had 21 commits since this shot (slices 3-6). Retake it before ship with the same pipeline on a current film.

**2026-11-25, retaken:** `screenshot-1.png` (1600x1000) is now the headless shot `review-script` of the current interface (after the native-feel pass), from the browser preview's sample film. The `film-playing` shot needed the slice 2 film folder, which is gone, and the Studio sample shows features that 0.1.0 does not have (a render on a helper PC, 4K 4:2:2 export), so script review was chosen because everything on it ships. The sample's Director lines now name real features (a writer's question and the second opinion) instead of a number check that does not exist. The alt text in release-input.json and manifest.template.json matches.

## Screenshots for 0.1.1 (2026-11-26)

The owner: "We also need better screenshots for my market". `screenshot-1.png` to `screenshot-5.png` (1600x1000, light, device scale 1) replace the earlier single shot. They are the headless shots `listing-1` to `listing-5` in `app/design/src/shoot-app.mjs` (Vite on 1477, `RW_OUT` a scratch folder, `RW_DSF=1`), of the current interface in its browser preview, using the preview's listing sample (`?listing=1`, `app/src/preview/sample.ts`). That sample shows only what 0.1.1 does: no client or person names, no film scenes rendered on a helper PC, no review cuts or final render (those buttons are hidden in the app until they are built, and so is "Read it to me"), the Auto readout's real output (1080p 60, H.264 4:2:0 8-bit, loudness as voiced, no music), scene templates in words rather than engine ids, and Claude as the writer and the Director. The player's frame is the preview's drawn sample art, not a frame the engine rendered.

| File | Shows |
|---|---|
| screenshot-1.png | Studio: the film frame, Auto with the real settings, the Director chat (Claude changed a line; a question card) |
| screenshot-2.png | Script review: Claude's script stopped before voicing, one changed line, Approve script |
| screenshot-3.png | Library: films by project, the Details panel (the Draft cut, exports, recordings, size on disk) |
| screenshot-4.png | A Director edit with Claude: a scene move made, Edit > Undo naming it, a removal that asks first |
| screenshot-5.png | Publish: title and post text, YouTube's three questions, the guided-export card (Open YouTube's upload page) |

Each is listed in the manifest's `screenshots` (https://deloresai.com/media/reelwright/0-1-1/screenshot-N.png, live since the 0.2.0 listing revision on Nov 26; the 0.1.0 screenshot-1.png stays at its old URL) with alt text saying it is a browser-preview sample, word for word the same in `manifest.template.json` and `release-input.json`; the Marketplace schema and artwork checks pass. Nothing is uploaded: codex-marketplace deploys the media before the release is published.
