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
  /** Dropped files waiting their turn on the film or being added now (0.8.0), named in the bin. */
  adding: string[];
  /** Dropped files something else on the film kept out (a make, the writer): named in the bin until an add works (0.8.0). */
  notAdded: string[];
  /** What the film engine is doing in the bin's current call on the film, and since when (0.8.1); null when none runs. */
  step: EngineStep | null;
}
/** A step the film engine reported (rw_studio::assets::Step): in words, with the limit it set itself for it, if any. */
export interface EngineStep {
  doing: string;
  limitMs: number | null;
  at: number;
}
export const [bins, setBins] = createStore<Record<string, Bin>>({});

export const ASSET_WORD: Record<AssetKind, string> = { video: "Video", photo: "Photo", audio: "Audio", music: "Music", logo: "Logo", document: "Document", font: "Font", lut: "Color LUT", other: "File" };
export const ASSET_ICON: Record<AssetKind, string> = { video: "video", photo: "image", audio: "mic2", music: "sound", logo: "image", document: "brief", font: "text", lut: "gear", other: "file" };

/** A card in words: what went wrong, what happened, and what to try (the card's fix, timeline-ui's review 1). */
const why = (e: unknown, fallback: string) => {
  const err = e as { title?: string; detail?: string; fix?: string } | null;
  return err?.title ? [`${err.title}.`, err.detail, err.fix].filter((s) => s?.trim()).join(" ") : fallback;
};
const EMPTY: Bin = { index: null, busy: false, error: null, adding: [], notAdded: [], step: null };
const set = (path: string, b: Partial<Bin>) => setBins(path, (old) => ({ ...EMPTY, ...old, ...b }));

/** The bin's calls on a film asked for and not yet done: while there are any, the dock's foot says "Working…". */
const working: Record<string, number> = {};
const begin = (path: string) => set(path, { busy: (working[path] = (working[path] ?? 0) + 1) > 0 });
const end = (path: string) => {
  const busy = (working[path] = Math.max(0, (working[path] ?? 1) - 1)) > 0;
  set(path, busy ? { busy } : { busy, step: null });
};

/**
 * What the film engine is doing on a film (0.8.1): it reports each file and each step of reading it, and the host
 * passes each on as "assets-step" (the browser preview, in development only, sends the same on the window). The bin says so once a step has
 * run a while, so a long read can be told from a stuck one; the host stops an engine that goes quiet past a step's limit.
 */
export const ASSET_STEP = "rw-assets-step";
interface StepNote {
  path: string;
  doing: string;
  limit_ms: number | null;
}
function heardStep(s: StepNote | undefined) {
  if (!s?.path || !s.doing || !(working[s.path] > 0)) return;
  // A long hash or copy says how far it has got as it goes (0.8.1): the same step, still going, keeps its clock.
  const was = bins[s.path]?.step;
  const limitMs = s.limit_ms ?? null;
  set(s.path, { step: { doing: s.doing, limitMs, at: was && was.doing === s.doing && was.limitMs === limitMs ? was.at : Date.now() } });
}
// Only the browser preview sends it on the window: a production build leaves this out.
if (import.meta.env.DEV && typeof window !== "undefined") window.addEventListener(ASSET_STEP, (ev) => heardStep((ev as CustomEvent<StepNote>).detail));
if (inTauri()) void import("@tauri-apps/api/event").then(({ listen }) => void listen<StepNote>("assets-step", (e) => heardStep(e.payload)));

/** A limit in words, as the host says it: "45 s", "2 min", "2 min 23 s". */
export function spokenLimit(ms: number): string {
  const s = Math.max(1, Math.floor(ms / 1000));
  const [m, r] = [Math.floor(s / 60), s % 60];
  return m === 0 ? `${r} s` : r === 0 ? `${m} min` : `${m} min ${r} s`;
}
/** The bin's word on a step that has run a while: what, for how long, and when it's stopped if it doesn't end. */
export function stillText(step: EngineStep, now: number): string {
  const s = Math.max(0, Math.floor((now - step.at) / 1000));
  const clock = `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
  return step.limitMs
    ? `Still ${step.doing} (${clock}). If that takes more than ${spokenLimit(step.limitMs)}, it's stopped and the rest is read.`
    : `Still ${step.doing} (${clock}).`;
}

/**
 * The bin's calls on a film run one at a time, in the order they were asked for (0.8.0). Each `rw assets` call holds
 * the film's lock while it runs, and a call that finds the lock held is refused at once, so the bin's own read of the
 * assets folder (when the dock opens or a chat turn ends) used to keep out a file dropped at that moment. Now the drop
 * waits for that read, then lands. Never await a call of this module inside a turn: it would wait for itself.
 */
const turns: Record<string, Promise<void>> = {};
function inTurn<T>(path: string, work: () => Promise<T>): Promise<T> {
  // Each call starts with nothing said: the step and clock of the call before it are not this one's (0.8.1).
  const run = (turns[path] ?? Promise.resolve()).then(() => {
    set(path, { step: null });
    return work();
  });
  turns[path] = run.then(
    () => undefined,
    () => undefined,
  );
  return run;
}

/**
 * The newest index wins (0.8.0): every call that answers with the film's index is numbered as it starts, and an answer
 * from a call older than the index on show is not shown. An answer with no list of assets (the engine copied a file in
 * but could not read the folder again) never empties the bin: the folder is read again instead.
 */
const started: Record<string, number> = {};
const shownAt: Record<string, number> = {};
const nextNumber = (path: string) => (started[path] = (started[path] ?? 0) + 1);
function show(path: string, n: number, index: AssetIndex | null | undefined): boolean {
  if (n < (shownAt[path] ?? 0)) return true;
  if (!Array.isArray(index?.assets)) return false;
  shownAt[path] = n;
  // A file the film's assets now list is no longer "not added yet", however it got there; unless another file of that
  // name was already in the film when it was kept out: the list naming it then says nothing about the dropped file.
  const listed = new Set(index!.assets.map(nameOf));
  const clash = clashed[path];
  set(path, { index, error: null, notAdded: (bins[path]?.notAdded ?? []).filter((nm) => clash?.has(nm) || !listed.has(nm)) });
  return true;
}
/** Kept-out names another file of that name was already listed under when the drop was kept out (0.8.1): only adding
 *  the dropped file, or an add of it that fails for another reason, takes them off the note. */
const clashed: Record<string, Set<string>> = {};

/** What the film session (0.4) made in the film's folder, by film: storyboards, stills, renders, music, notes. */
export const [made, setMade] = createStore<Record<string, HarnessArtifact[]>>({});
/**
 * Reelwright's own record files in a film's folder (0.9.2): what it read from each asset
 * (asset-cache/, with a poster picture per file), the edit and its settings as it saves them
 * (.json), the quick videos the Edit panel's Preview makes (edit/previews/, named by a hash),
 * and the marks that keep two programs from writing at once (.lock). They are not
 * something the film's chat made for the user, so no panel lists them.
 */
export const ownFile = (file: string) => {
  const f = file.split("\\").join("/");
  return /(^|\/)asset-cache\//i.test(f) || /^(\.\/)?edit\/previews\//i.test(f) || /\.(json|jsonl|lock|tmp|part)$/i.test(f) || /(^|\/)\./.test(f);
};
export async function loadMade(path: string | null) {
  // The browser preview answers harness_artifacts too (preview/tray.ts).
  if (!path || !(inTauri() || isPreview())) return;
  try {
    setMade(path, (await studio.harnessArtifacts(path)).filter((a) => !ownFile(a.path)));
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

/** A read asked for while another still waits its turn is that same read. */
const reading: Record<string, Promise<void> | undefined> = {};
export function loadAssets(path: string | null): Promise<void> {
  if (!path) return Promise.resolve();
  const waiting = reading[path];
  if (waiting) return waiting;
  begin(path);
  const read = inTurn(path, async () => {
    reading[path] = undefined;
    const n = nextNumber(path);
    try {
      if (!show(path, n, await api.index(path))) set(path, { error: "The film's assets could not be read." });
    } catch (e) {
      if (n >= (shownAt[path] ?? 0)) set(path, { error: why(e, "The film's assets could not be read.") });
    }
    end(path);
  });
  reading[path] = read;
  return read;
}

/** The Windows picker (the app) or the preview's sample file. */
export async function addPicked(path: string | null) {
  if (!path) return hooks.tell("Open a film to add files to its assets.");
  // In the film's turn: the picker opens once the bin's earlier calls on the film are done.
  begin(path);
  await inTurn(path, async () => {
    const before = new Set((bins[path]?.index?.assets ?? []).map((a) => a.file));
    const n = nextNumber(path);
    try {
      const index = await api.addPicked(path);
      if (index && !show(path, n, index)) void loadAssets(path);
      // The same note a drop leaves in the conversation (0.3.2): the picked files the index gained.
      const added = (index?.assets ?? []).filter((a) => !before.has(a.file)).map(nameOf);
      if (added.length) {
        addedNote(path, added);
        assetsChanged(path);
      }
    } catch (e) {
      hooks.tell(why(e, "Those files could not be added."));
      void loadAssets(path);
    }
  }).finally(() => end(path));
}

/** Files dropped on the tray, the chat or the bin: each is staged in the app's inbox, then copied into the film. */
export async function addDropped(path: string | null, list: FileList | File[]) {
  const files = Array.from(list);
  if (!files.length) return;
  if (!path) return hooks.tell("Open a film to add files to its assets.");
  const names = files.map((f) => f.name);
  begin(path);
  set(path, { adding: [...(bins[path]?.adding ?? []), ...names] });
  const added: string[] = [];
  const waiting: string[] = [];
  /** What became of each file that was neither added nor kept out by a busy film: the bin keeps saying so (0.8.1). */
  const failed: string[] = [];
  const failedNames: string[] = [];
  try {
    // Each file's bytes go to the app's inbox first, outside the film's turn: copying a large file holds up no one.
    const ready: { name: string; staged: string }[] = [];
    for (const f of files) {
      try {
        ready.push({ name: f.name, staged: (await studio.attachmentStage(f)).path });
      } catch (e) {
        hooks.tell(`${f.name}: ${why(e, "it could not be added")}`);
      }
    }
    if (ready.length)
      await inTurn(path, async () => {
        for (const r of ready) {
          const n = nextNumber(path);
          try {
            if (!show(path, n, await addRetrying(path, r.staged))) void loadAssets(path);
            added.push(r.name);
          } catch (e) {
            if (isBusy(e)) {
              waiting.push(r.name);
              if ((bins[path]?.index?.assets ?? []).some((a) => nameOf(a) === r.name)) (clashed[path] ??= new Set()).add(r.name);
            } else if ((e as { kind?: string } | null)?.kind === "assets_added") {
              // The engine was stopped after the copy reached the film: the file is in, though the bin hasn't read it yet.
              added.push(r.name);
              hooks.tell(why(e, `${r.name} is in the film's assets folder.`));
              failed.push(why(e, `${r.name} is in the film's assets folder.`));
            } else {
              hooks.tell(`${r.name}: ${why(e, "it could not be added")}`);
              failed.push(`${r.name} was not added. ${why(e, "It could not be added.")}`);
              failedNames.push(r.name);
            }
          }
        }
      });
  } finally {
    const adding = [...(bins[path]?.adding ?? [])];
    for (const nm of names) if (adding.includes(nm)) adding.splice(adding.indexOf(nm), 1);
    // The note names every file kept out until that file is added: another file landing doesn't take it away.
    // A file that has since been added, or whose add failed for a reason the bin now gives, is no longer "not added yet".
    const kept = [...new Set([...(bins[path]?.notAdded ?? []).filter((nm) => !added.includes(nm) && !failedNames.includes(nm)), ...waiting])];
    for (const nm of [...(clashed[path] ?? [])]) if (!kept.includes(nm) || added.includes(nm)) clashed[path].delete(nm);
    set(path, failed.length ? { adding, notAdded: kept, error: failed.join(" ") } : { adding, notAdded: kept });
    end(path);
  }
  if (added.length) {
    addedNote(path, added);
    assetsChanged(path);
  }
  // One plain message for every file a busy film kept out (0.3.2), not one toast per file; the bin keeps saying so.
  if (waiting.length) hooks.tell(notAddedText(waiting));
}

/** The files something else on the film kept out, and what to do: true when it's said and for as long as the bin keeps it. */
export const notAddedText = (files: string[]) =>
  `Not added yet: ${files.join(", ")}. Something else was working on this film when you dropped ${files.length === 1 ? "it" : "them"}, such as a make or the writer. Drop ${files.length === 1 ? "it" : "them"} again; if the film is still busy, wait for that to finish or stop it in the Jobs dock.`;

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
  begin(path);
  await inTurn(path, async () => {
    const n = nextNumber(path);
    try {
      if (!show(path, n, await api.remove(path, a.file, a.id))) void loadAssets(path);
      hooks.tell(`Removed ${nameOf(a)} from the film's assets.`);
      assetsChanged(path);
    } catch (e) {
      hooks.tell(why(e, "It could not be removed."));
      void loadAssets(path);
    }
  }).finally(() => end(path));
}

/** Put back an original that was deleted or replaced outside the app (the replacement stays, renamed). */
export async function putBack(path: string, file: string) {
  const name = file.split("/").pop() ?? file;
  begin(path);
  await inTurn(path, async () => {
    const n = nextNumber(path);
    try {
      if (!show(path, n, await api.original(path, file, "restore"))) void loadAssets(path);
      hooks.tell(`Put ${name} back in the film's assets.`);
      assetsChanged(path);
    } catch (e) {
      hooks.tell(why(e, "It could not be put back."));
      void loadAssets(path);
    }
  }).finally(() => end(path));
}

/** Let a deleted or replaced original go: Reelwright stops keeping it, and its space is freed. */
export async function letGo(path: string, file: string) {
  begin(path);
  await inTurn(path, async () => {
    const n = nextNumber(path);
    try {
      if (!show(path, n, await api.original(path, file, "forget"))) void loadAssets(path);
    } catch (e) {
      hooks.tell(why(e, "It could not be let go."));
      void loadAssets(path);
    }
  }).finally(() => end(path));
}

export const nameOf = (a: Asset) => a.file.split("/").pop() ?? a.file;
export const lengthOf = (ms: number | null) => (ms == null ? "" : `${Math.floor(ms / 60000)}:${String(Math.round((ms % 60000) / 1000)).padStart(2, "0")}`);
/**
 * Fewer words than this is not shown as speech (0.9.2): on a tone, music or room noise the listening
 * step now and then writes a word or two that nobody said ("and", "aah"), and a clip where someone
 * speaks has more.
 */
export const SPEECH_WORDS = 3;
/** The first words heard in a clip, when speech was found in it. */
export const heard = (a: Asset, words = 14) => {
  const w = a.transcript?.status === "ready" ? (a.transcript.words ?? []) : [];
  return w.length >= SPEECH_WORDS ? `“${w.slice(0, words).map((x) => x.text).join(" ")}${w.length > words ? "…" : ""}”` : "";
};
export const metaOf = (a: Asset) => [ASSET_WORD[a.kind], lengthOf(a.duration_ms), sizeText(a.size)].filter(Boolean).join(" · ");

/** "Ask the Director about this": a reference to the asset, by its place in the film, in the composer. */
export function askAbout(a: Asset) {
  addToComposer(`About ${a.file} (${ASSET_WORD[a.kind].toLowerCase()}${a.duration_ms != null ? `, ${lengthOf(a.duration_ms)}` : ""}): `);
}
