// Finish's settings in the clip's file (0.9.0; docs/SETTINGS.md, "Finish"): what the Look, Mixer,
// Fix and Layers docks set on a clip the film's chat made is kept in
// edit/finish/<the clip's path>.json, where the chat reads and sets it too. The file is read when
// the clip plays, and each change the user makes is written to it (only what they changed, over the
// file as it is then, so a chat write that landed meanwhile stays). When the chat writes it, the
// docks show its values at once; a value the user set by hand that it changed unasked is put back
// by the app (rw_studio::finish_file, as for the edit), and the docks say so.
//
// The values the AI set (any not at the original and not set by hand) carry an "AI" mark on their
// control; "Back to the original" there puts the original back, as the user's own value.
import { createEffect, createRoot, createSignal, on } from "solid-js";
import { produce, unwrap } from "solid-js/store";
import { inTauri, isPreview } from "../engine";
import { finishFile, type FinishFileState } from "../engine/finishfile";
import { appSet, cameraLogNow, fin, FORMATS, noEdits, setFin, useCameraLog, type Edits, type UiLayer } from "./finish";
import { keptWords, merged, notKeptWords, releasedWords, spot, SPOTS } from "./byhand";
import { onEdit } from "./clipfx";
import { sessionClip } from "../studio/player-state";

type Rec = Record<string, unknown>;

/** The file's key for a path set by hand: Mute is the clip's own `item.muted` there, `mute` in the file. */
export const fileKey = (path: string) => (path === "item.muted" ? "mute" : path);
/** Every path the Finish file holds that a dock sets: each Look, Mixer and Fix value, the trim, Save as and the layers. */
export const FILE_PATHS: string[] = [...SPOTS.map((s) => s.path), "format", "layers"];

/** The docks' values as the file says them (its keys). */
function snapOf(e: Edits, format: string, layers: UiLayer[]): Rec {
  const x = structuredClone({ ...unwrap(e), layers: unwrap(layers), format }) as Rec;
  delete x.gpu;
  delete x.set_by_hand;
  return x;
}
const snapNow = () => snapOf(fin.edits, fin.format, fin.layers);
const ORIGINAL = snapOf(noEdits(), "h264", []);
const at = (o: Rec, key: string): unknown => key.split(".").reduce<unknown>((v, k) => (v as Rec | undefined)?.[k], o);
const canon = (v: unknown) =>
  JSON.stringify(v ?? null, (_k, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, (x as Rec)[k]])) : x));
const differs = (a: Rec, b: Rec, path: string) => canon(at(a, fileKey(path))) !== canon(at(b, fileKey(path)));

/** The value at a path was set (by the AI): not the clip's original, nor what the app set itself (log footage its camera file names). */
export const isSet = (path: string) => {
  if (path === "log") return (fin.edits.log ?? null) !== cameraLogNow();
  // Read through the store (not `unwrap`, as snapNow does) so a control that asks re-runs when this value changes.
  const key = fileKey(path);
  const now = key === "format" ? fin.format : key === "layers" ? fin.layers : at(fin.edits as unknown as Rec, key);
  return canon(now) !== canon(at(ORIGINAL, key));
};

/** "Back to the original" on a value the AI set: the original, as the user's own value. */
export function backToOriginal(path: string) {
  if (path === "format") return void setFin("format", "h264");
  if (path === "layers") return void setFin({ layers: [], sel: null });
  // Log footage's original is what its camera file names (none: not log).
  if (path === "log") return void setFin("edits", "log", cameraLogNow());
  const s = spot(path);
  if (s) setFin("edits", produce((e) => s.set(e, structuredClone(s.get(noEdits())))));
}

/* ------------------------------------------------------------ the file and the docks */

/** The file as last read or written, for the open clip: what a change is measured from. */
let synced: { key: string; snap: Rec; hand: string[] } | null = null;
let applying = false;
let timer: ReturnType<typeof setTimeout> | undefined;
/** A save tried again because another program had the file open. */
let heldAgain: ReturnType<typeof setTimeout> | undefined;
let saving = false;
let again = false;
let down = false;
/** Which dock a value is in: the picture's (Look, with Fix, the trim and Save as), the sound's (Mixer), or Layers. */
export type FinishPart = "pic" | "snd" | "layers";
const partOf = (field: string): FinishPart => (field === "layers" ? "layers" : spot(field)?.part ?? "pic");
const [kept, setKept] = createSignal<{ part: FinishPart; text: string }[]>([]);
/** The clip's file can't be read, or was removed, while its values show in the docks: they keep them. */
export type FileTrouble = { kind: "unreadable" | "gone"; why: string };
const [trouble, setTrouble] = createSignal<FileTrouble | null>(null);
/** What the app kept of the user's values when the chat wrote the clip's settings: a quiet line each. */
export const finishKept = kept;
/**
 * The clip opened with no settings file, but the app kept the last good settings it saw in one (the
 * chat removed it, maybe while the clip wasn't open): the docks offer them back (0.9.2; 0.9.1
 * opened on the clip as made and said nothing). The question stays until the user answers it: a
 * value the app or the user sets meanwhile doesn't take it away (the engine keeps what was removed).
 */
const [removed, setRemoved] = createSignal<{ key: string } | null>(null);
export const finishRemoved = removed;
/** The chat's settings file for the clip can't be read, or was removed: which, and why. */
export const finishTrouble = trouble;

const clipKey = () => fin.clip;

/** A layer from the file, with what the dock needs filled in. */
function layerOf(v: unknown, i: number): UiLayer {
  const o = (v && typeof v === "object" ? v : {}) as Partial<UiLayer>;
  return {
    id: o.id || `file${i}`,
    kind: o.kind ?? "text",
    text: o.text ?? "",
    sub: o.sub ?? "",
    file: o.file ?? null,
    pos: o.pos ?? "tc",
    size: typeof o.size === "number" ? o.size : 1,
    start: typeof o.start === "number" ? o.start : 0,
    end: typeof o.end === "number" ? o.end : 0,
    anim: o.anim ?? "fade",
    opacity: typeof o.opacity === "number" ? o.opacity : 1,
    hidden: !!o.hidden,
  };
}

/**
 * Show the file's settings in the docks: every value but those in `except` (the user's changes not
 * yet written), and its list of values set by hand with the user's newer pins and releases on top.
 * The app's own change: not one the user set by hand.
 */
function apply(settings: Rec, except = new Set<string>(), hand: { add: string[]; drop: string[] } = { add: [], drop: [] }) {
  const now = snapNow();
  const next = structuredClone(now);
  for (const p of FILE_PATHS) {
    if (except.has(p)) continue;
    const key = fileKey(p);
    const keys = key.split(".");
    const parent = keys.slice(0, -1).reduce<Rec>((o, k) => ((o[k] ??= {}) as Rec), next);
    parent[keys[keys.length - 1]] = structuredClone(at(settings, key) ?? at(ORIGINAL, key));
  }
  const list = merged(Array.isArray(settings.set_by_hand) ? (settings.set_by_hand as string[]) : [], hand.add, hand.drop);
  const { layers, format, ...edits } = next as Rec & { layers: unknown[]; format: string };
  applying = true;
  try {
    appSet(() =>
      setFin({
        edits: { ...(edits as unknown as Edits), gpu: fin.edits.gpu, set_by_hand: list },
        format: (FORMATS.some((f) => f.id === format) ? format : "h264") as typeof fin.format,
        layers: (Array.isArray(layers) ? layers : []).map(layerOf),
      }),
    );
  } finally {
    applying = false;
  }
}

function said(b: FinishFileState["by_hand"] | undefined) {
  if (!b) return;
  const out: { part: FinishPart; text: string }[] = [];
  for (const part of ["pic", "snd", "layers"] as FinishPart[]) {
    const mine = <T extends { field: string }>(l: T[] | undefined) => (l ?? []).filter((k) => partOf(k.field) === part);
    // Finish has no Undo: the words end where the edit's say what Undo does.
    for (const text of [keptWords(mine(b.kept)), notKeptWords(mine(b.not_kept)), releasedWords(mine(b.released))])
      if (text) out.push({ part, text: text.replace(/ Edit > Undo takes back (the chat's|its) change\.$/, "") });
  }
  if (out.length) setKept(out);
}

/** Write what the user changed since the file was last read or written. */
async function save() {
  clearTimeout(timer);
  timer = undefined;
  const c = sessionClip();
  const base = synced;
  if (!c || !base || base.key !== clipKey() || onEdit()) return;
  if (saving) return void (again = true);
  const now = snapNow();
  const hand = [...fin.edits.set_by_hand];
  // A file the chat broke or removed is written whole from the docks (they still have its last good values).
  const broken = trouble() !== null;
  const changes: Rec = {};
  for (const p of FILE_PATHS) if (broken || differs(now, base.snap, p)) changes[fileKey(p)] = structuredClone(at(now, fileKey(p)));
  const add = broken ? hand : hand.filter((p) => !base.hand.includes(p));
  const drop = broken ? [] : base.hand.filter((p) => !hand.includes(p));
  if (!Object.keys(changes).length && !add.length && !drop.length) return;
  saving = true;
  setKept([]);
  try {
    const st = await finishFile.set(c.film, c.path, changes, add, drop, broken);
    if (clipKey() !== base.key || !st.settings) return;
    setFin("file", "loaded");
    // What the user changed while it was written stays as they have it, and is written next.
    const later = snapNow();
    const since = new Set(FILE_PATHS.filter((p) => differs(later, now, p)));
    const handNow = [...fin.edits.set_by_hand];
    synced = { key: base.key, snap: structuredClone(st.settings), hand: [...((st.settings.set_by_hand as string[] | undefined) ?? [])] };
    apply(st.settings, since, { add: handNow.filter((p) => !hand.includes(p)), drop: hand.filter((p) => !handNow.includes(p)) });
    setTrouble(null);
    said(st.by_hand);
    if (st.mended)
      setKept((k) => [...k, { part: "pic", text: `The chat's settings file for this clip ${st.mended === "the file was removed" ? "was removed" : "couldn't be read"}, so your change went on the values from before, and the file has them again.` }]);
  } catch (e) {
    const err = e as { kind?: string; title?: string; detail?: string; fix?: string };
    // A file that can't be read and no earlier copy: the docks' values are written whole, at once.
    if (err.kind === "unreadable" && !broken) {
      setTrouble({ kind: "unreadable", why: err.detail ?? "" });
      again = true;
      return;
    }
    setFin("note", `${err.title ?? "The clip's settings could not be saved"}. ${err.detail ?? ""} ${err.fix ?? ""}`.trim());
    // Another program has the file open: the change is still to save, so it's tried again soon.
    if (err.kind === "held") heldAgain = setTimeout(() => void save(), 2000);
  } finally {
    saving = false;
    if (again) {
      again = false;
      arm(0);
    }
  }
}
const arm = (ms: number) => {
  clearTimeout(heldAgain);
  clearTimeout(timer);
  timer = setTimeout(() => void save(), ms);
};

/** The chat (or anyone but the docks) wrote the open clip's file. */
function changedOutside(st: FinishFileState) {
  if (st.unreadable) return void setTrouble({ kind: "unreadable", why: st.unreadable });
  // Removed while the docks show it: they keep its values, and the next change writes them back.
  if (!st.settings) return void (fin.file === "loaded" && setTrouble({ kind: "gone", why: "" }));
  setTrouble(null);
  if (!synced) return;
  // The user's changes not yet written stay theirs, and go next.
  const now = snapNow();
  const pending = new Set(FILE_PATHS.filter((p) => differs(now, synced!.snap, p)));
  const hand = [...fin.edits.set_by_hand];
  const add = hand.filter((p) => !synced!.hand.includes(p));
  const drop = synced.hand.filter((p) => !hand.includes(p));
  synced = { key: synced.key, snap: structuredClone(st.settings), hand: [...((st.settings.set_by_hand as string[] | undefined) ?? [])] };
  apply(st.settings, pending, { add, drop });
  said(st.by_hand);
  if (pending.size || add.length || drop.length) arm(0);
}

/** The clip in the player now, or null while the player shows the edit (its clips keep theirs in the edit). */
const finishing = () => {
  const c = sessionClip();
  return c && !onEdit() && fin.clip ? c : null;
};

createRoot(() => {
  if (!inTauri() && !isPreview()) return;
  // A clip plays: read its file. None yet is the clip as it was made (the app may still set its log footage).
  createEffect(
    on(
      () => finishing() && fin.clip,
      (key) => {
        clearTimeout(timer);
        synced = null;
        setKept([]);
        setTrouble(null);
        setRemoved(null);
        setFin("file", key ? "loading" : "none");
        if (!key) return void finishFile.close().catch(() => {});
        const c = sessionClip()!;
        void finishFile
          .get(c.film, c.path)
          .then((st) => {
            if (clipKey() !== key || onEdit()) return;
            const settings = st.settings;
            // What the user set while it was read stays theirs (the list starts empty for each clip).
            const mine = [...fin.edits.set_by_hand];
            if (settings) apply(settings, new Set(mine), { add: mine, drop: [] });
            // No file yet: the clip as it was made. The Look and Mixer values the docks hold are another
            // clip's when they were on a clip in the edit until now, with this file already in the player
            // (0.9.2: left there, the edit clip's exposure and volume were written to this file as its own).
            else apply({}, new Set([...mine, "format", "layers"]), { add: mine, drop: [] });
            if (st.unreadable) setTrouble({ kind: "unreadable", why: st.unreadable });
            if (st.removed) setRemoved({ key });
            synced = { key, snap: structuredClone(settings ?? ORIGINAL), hand: [...((settings?.set_by_hand as string[] | undefined) ?? [])] };
            setFin("file", settings ? "loaded" : "absent");
            said(st.by_hand);
            // The log footage its camera file names, unless the file says what it is; then what the
            // app and the user set meanwhile is written.
            useCameraLog();
            arm(0);
          })
          .catch((e) => {
            if (clipKey() !== key) return;
            setFin("file", "absent");
            useCameraLog();
            const err = e as { title?: string; detail?: string };
            setFin("note", `${err.title ?? "The clip's settings could not be read"}. ${err.detail ?? ""}`.trim());
          });
      },
    ),
  );
  // A change in the docks: written once the gesture ends. Save as and the layers are the user's by hand
  // too (the Look, Mixer and Fix paths are listed by state/pins.ts).
  let lastOwn: { key: string | null; format: string; layers: string } = { key: null, format: "", layers: "" };
  createEffect(
    on(
      // Every value read through the store, so any change in it runs this.
      () => (finishing() ? JSON.stringify([fin.edits, fin.format, fin.layers]) : null),
      (k) => {
        const own = { key: clipKey(), format: fin.format, layers: canon(fin.layers) };
        const same = own.key === lastOwn.key && synced?.key === own.key;
        if (same && !applying) {
          const add = [...(own.format !== lastOwn.format ? ["format"] : []), ...(own.layers !== lastOwn.layers ? ["layers"] : [])];
          if (add.length) setFin("edits", "set_by_hand", (l) => merged(l, add));
        }
        lastOwn = own;
        if (k === null || !synced || applying) return;
        arm(down ? 1500 : 350);
      },
    ),
  );
  window.addEventListener("pointerdown", () => (down = true), true);
  const up = () => {
    down = false;
    if (timer) arm(0);
  };
  window.addEventListener("pointerup", up, true);
  window.addEventListener("pointercancel", up, true);
  void finishFile.onChanged((e) => {
    const c = finishing();
    if (!c || e.path !== c.film || e.clip !== c.path) return;
    changedOutside(e.state);
  });
});

/**
 * "Put back": the settings the chat removed, written back as the clip's file and shown in the docks,
 * with what the clip was given since (by the user, the app or the chat) on top of them.
 */
export async function putBackFinish() {
  const c = sessionClip();
  const key = clipKey();
  if (!c || !key || removed()?.key !== key) return;
  try {
    // What the user changed and isn't written yet goes first, so it counts as given since.
    await save();
    if (clipKey() !== key) return;
    const st = await finishFile.putBack(c.film, c.path);
    if (clipKey() !== key || !st.settings) return;
    setRemoved(null);
    // Shown as a write from outside is: a change the user made meanwhile stays theirs, and goes next.
    changedOutside(st);
    setFin("file", "loaded");
  } catch (e) {
    const err = e as { kind?: string; title?: string; detail?: string; fix?: string };
    // Another program has the file open: the question stays, to be answered again.
    if (err.kind !== "held") setRemoved(null);
    setFin("note", `${err.title ?? "The clip's settings could not be put back"}. ${err.detail ?? ""} ${err.fix ?? ""}`.trim());
  }
}

/** "Leave removed": the clip stays as it is now, and its removed settings aren't offered again. */
export function leaveFinishRemoved() {
  const c = sessionClip();
  const key = clipKey();
  if (!c || !key || removed()?.key !== key) return;
  setRemoved(null);
  void finishFile.letGo(c.film, c.path).catch(() => {});
}

/** For the preview's checks: write now what is waiting. */
export const flushFinish = () => save();
