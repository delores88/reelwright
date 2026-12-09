// The film's asset bin (0.3): what `rw assets index` lists for each film, and
// the adds and removals made from the bin, the tray or a drop on the chat. The
// writer and the Director read the assets themselves; the bin only shows them
// and takes files in.
import { createStore } from "solid-js/store";
import { inTauri, isPreview, studio, type HarnessArtifact } from "../engine";
import { assets as api, type Asset, type AssetIndex, type AssetKind } from "../engine/assets";
import { addParts, addToComposer, hooks, sizeText } from "./chat";

interface Bin {
  index: AssetIndex | null;
  busy: boolean;
  error: string | null;
}
export const [bins, setBins] = createStore<Record<string, Bin>>({});

export const ASSET_WORD: Record<AssetKind, string> = { video: "Video", photo: "Photo", audio: "Audio", music: "Music", logo: "Logo", document: "Document", font: "Font", lut: "Color LUT", other: "File" };
export const ASSET_ICON: Record<AssetKind, string> = { video: "video", photo: "image", audio: "mic2", music: "sound", logo: "image", document: "brief", font: "text", lut: "gear", other: "file" };

const why = (e: unknown, fallback: string) => {
  const err = e as { title?: string; detail?: string };
  return err.title ? `${err.title}. ${err.detail ?? ""}`.trim() : fallback;
};
const EMPTY: Bin = { index: null, busy: false, error: null };
const set = (path: string, b: Partial<Bin>) => setBins(path, (old) => ({ ...EMPTY, ...old, ...b }));

/** What the film session (0.4) made in the film's folder, by film: storyboards, stills, renders, music, notes. */
export const [made, setMade] = createStore<Record<string, HarnessArtifact[]>>({});
export async function loadMade(path: string | null) {
  // The browser preview answers harness_artifacts too (preview/tray.ts).
  if (!path || !(inTauri() || isPreview())) return;
  try {
    setMade(path, await studio.harnessArtifacts(path));
  } catch {
    // The list stays as it was.
  }
}
/** Sent on the window when files are dropped, picked or removed in a film's asset bin, with the
 *  film's path. The film's files are read again on it, so the Scenes dock and the Look dock's LUT
 *  list show what was dropped without the bin's refresh button. */
export const ASSETS_CHANGED = "rw-assets-changed";
const assetsChanged = (path: string) => window.dispatchEvent(new CustomEvent(ASSETS_CHANGED, { detail: { path } }));
if (typeof window !== "undefined") window.addEventListener(ASSETS_CHANGED, (ev) => void loadMade((ev as CustomEvent<{ path?: string }>).detail?.path ?? null));
hooks.harnessDone = (path) => {
  void loadMade(path);
  void loadAssets(path);
};

export async function loadAssets(path: string | null) {
  if (!path) return;
  set(path, { busy: true });
  try {
    set(path, { index: await api.index(path), busy: false, error: null });
  } catch (e) {
    set(path, { busy: false, error: why(e, "The film's assets could not be read.") });
  }
}

/** The Windows picker (the app) or the preview's sample file. */
export async function addPicked(path: string | null) {
  if (!path) return hooks.tell("Open a film to add files to its assets.");
  set(path, { busy: true });
  const before = new Set((bins[path]?.index?.assets ?? []).map((a) => a.file));
  try {
    const index = await api.addPicked(path);
    set(path, { busy: false, error: null, ...(index ? { index } : {}) });
    // The same note a drop leaves in the conversation (0.3.2): the picked files the index gained.
    const added = (index?.assets ?? []).filter((a) => !before.has(a.file)).map(nameOf);
    if (added.length) {
      addedNote(path, added);
      assetsChanged(path);
    }
  } catch (e) {
    set(path, { busy: false });
    hooks.tell(why(e, "Those files could not be added."));
    void loadAssets(path);
  }
}

/** Files dropped on the tray, the chat or the bin: each is staged in the app's inbox, then copied into the film. */
export async function addDropped(path: string | null, list: FileList | File[]) {
  const files = Array.from(list);
  if (!files.length) return;
  if (!path) return hooks.tell("Open a film to add files to its assets.");
  set(path, { busy: true });
  const added: string[] = [];
  const waiting: string[] = [];
  for (const f of files) {
    try {
      const staged = await studio.attachmentStage(f);
      set(path, { index: await addRetrying(path, staged.path), error: null });
      added.push(f.name);
    } catch (e) {
      if (isBusy(e)) waiting.push(f.name);
      else hooks.tell(`${f.name}: ${why(e, "it could not be added")}`);
    }
  }
  set(path, { busy: false });
  if (added.length) {
    addedNote(path, added);
    assetsChanged(path);
  }
  // One plain message for every file a busy film kept out (0.3.2), not one toast per file.
  if (waiting.length)
    hooks.tell(`Not added yet: ${waiting.join(", ")}. Something else is working on this film right now, such as a make or the writer. When it finishes or you stop it in the Jobs dock, drop ${waiting.length === 1 ? "it" : "them"} again.`);
}

const isBusy = (e: unknown) => (e as { kind?: string } | null)?.kind === "busy";
/** A film's lock is often held only for a moment (another add, a quick read): try the add again a few times before saying so. */
async function addRetrying(path: string, staged: string): Promise<AssetIndex> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await api.addStaged(path, staged);
    } catch (e) {
      if (!isBusy(e) || attempt >= 5) throw e;
      await new Promise((r) => setTimeout(r, 300 * attempt));
    }
  }
}

/** "Added to the film's assets" in the film's conversation, for a drop or the picker. */
function addedNote(path: string, added: string[]) {
  addParts(path, { kind: "acts", acts: [{ text: `**Added to the film's assets** · ${added.join(", ")}. The writer and the Director can use ${added.length === 1 ? "it" : "them"}; ask for what you want.` }] });
}

export async function removeAsset(path: string, a: Asset) {
  try {
    set(path, { index: await api.remove(path, a.file, a.id), error: null });
    hooks.tell(`Removed ${nameOf(a)} from the film's assets.`);
    assetsChanged(path);
  } catch (e) {
    hooks.tell(why(e, "It could not be removed."));
    void loadAssets(path);
  }
}

/** Put back an original that was deleted or replaced outside the app (the replacement stays, renamed). */
export async function putBack(path: string, file: string) {
  const name = file.split("/").pop() ?? file;
  try {
    set(path, { index: await api.original(path, file, "restore"), error: null });
    hooks.tell(`Put ${name} back in the film's assets.`);
    assetsChanged(path);
  } catch (e) {
    hooks.tell(why(e, "It could not be put back."));
    void loadAssets(path);
  }
}

/** Let a deleted or replaced original go: Reelwright stops keeping it, and its space is freed. */
export async function letGo(path: string, file: string) {
  try {
    set(path, { index: await api.original(path, file, "forget"), error: null });
  } catch (e) {
    hooks.tell(why(e, "It could not be let go."));
    void loadAssets(path);
  }
}

export const nameOf = (a: Asset) => a.file.split("/").pop() ?? a.file;
export const lengthOf = (ms: number | null) => (ms == null ? "" : `${Math.floor(ms / 60000)}:${String(Math.round((ms % 60000) / 1000)).padStart(2, "0")}`);
/** The first words heard in a clip, when the transcript has any. */
export const heard = (a: Asset, words = 14) => {
  const w = a.transcript?.words ?? [];
  return w.length ? `“${w.slice(0, words).map((x) => x.text).join(" ")}${w.length > words ? "…" : ""}”` : "";
};
export const metaOf = (a: Asset) => [ASSET_WORD[a.kind], lengthOf(a.duration_ms), sizeText(a.size)].filter(Boolean).join(" · ");

/** "Ask the Director about this": a reference to the asset, by its place in the film, in the composer. */
export function askAbout(a: Asset) {
  addToComposer(`About ${a.file} (${ASSET_WORD[a.kind].toLowerCase()}${a.duration_ms != null ? `, ${lengthOf(a.duration_ms)}` : ""}): `);
}
