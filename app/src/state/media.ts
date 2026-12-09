// Adding media (0.9.0): File > Add media (Ctrl+I), the Assets panel's Add media and the empty
// edit's Add media all pick files the same way. The files go into the film's assets (the Assets
// panel opens to show them). A film with nothing in it yet (no script, no edit, no assets) starts
// its edit from what was added, so the footage is on the Edit timeline at once; the empty edit's
// button does that too when the film had no media before. An edit from assets takes every file in
// them, so a film that had media already keeps the picked files in Assets and is told so.
import { addPicked, bins, loadAssets } from "./assets";
import { committed, createEdit, ed, load } from "./edit";
import { film } from "./film";
import { setDock } from "./ui";

/** The shell's status line (set by shell/actions.ts). */
export const mediaHooks = { tell: (_text: string) => {} };

const assetCount = (path: string) => bins[path]?.index?.assets.length ?? 0;
/** What the empty edit's Add media does with the picked files, for its tooltip. */
export const addMediaTip = () =>
  film.path && assetCount(film.path) > 0 ? "Pick videos, pictures and sound to add to the film's assets (Ctrl+I)" : "Pick videos, pictures and sound: they go on the Edit timeline (Ctrl+I)";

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
  if (before > 0) return mediaHooks.tell("Added to the film's assets. The film has other media too, so no edit was started; the empty edit's From its assets puts all of it on the timeline.");
  // The edit is read before it is made, so an edit made elsewhere meanwhile is not replaced.
  if (ed.path !== path || !ed.loaded) await load(path);
  if (film.path !== path || committed()) return;
  setDock("edit", true);
  await createEdit("assets");
}
