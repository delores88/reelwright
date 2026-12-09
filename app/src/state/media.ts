// Adding media (0.9.0): File > Add media (Ctrl+I), the Assets panel's Add media and the empty
// edit's Add media all pick files the same way. The files go into the film's assets (the Assets
// panel opens to show them). A film with nothing in it yet (no script, no edit, no assets) starts
// its edit from what was added, so the footage is on the Edit timeline at once; the empty edit's
// button does that whatever the film already has.
import { addPicked, bins, loadAssets } from "./assets";
import { committed, createEdit, ed, load } from "./edit";
import { film } from "./film";
import { setDock } from "./ui";

/** The shell's status line (set by shell/actions.ts). */
export const mediaHooks = { tell: (_text: string) => {} };

const assetCount = (path: string) => bins[path]?.index?.assets.length ?? 0;

export async function addMedia(opts: { startEdit?: boolean } = {}) {
  const path = film.path;
  if (!path) return mediaHooks.tell("Open a film first, or make one with File > New film (Ctrl+N): the media goes into the film.");
  setDock("assets", true);
  if (!bins[path]?.index) await loadAssets(path);
  const before = assetCount(path);
  const empty = !film.scenes.length && before === 0 && !committed();
  await addPicked(path);
  if (film.path !== path || assetCount(path) <= before) return;
  if (!(opts.startEdit ?? empty)) return;
  // The edit is read before it is made, so an edit made elsewhere meanwhile is not replaced.
  if (ed.path !== path || !ed.loaded) await load(path);
  if (film.path !== path || committed()) return;
  setDock("edit", true);
  await createEdit("assets");
}
