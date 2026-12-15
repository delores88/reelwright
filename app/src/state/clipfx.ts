// 0.8.0: while the player shows the Edit dock's preview, the Look, Mixer and Fix tools edit the
// selected timeline clip's effects in edit/timeline.json (docs/TIMELINE.md section 2) instead of a
// clip to save: the picture's tools its video clip, the sound's its linked audio clip. Each change
// goes through the Edit dock's commit (timeline_save with the revision it started from), so Undo
// and the chat see it like any other edit.
//
// The controls keep reading and writing fin.edits. This module copies the selected clips' effects
// into fin.edits, and a change back into the clips once per gesture: when the pointer is up and the
// controls have been still for a moment, before Undo, and before the selection moves on.
import { batch, createEffect, createMemo, createRoot, createSignal, on } from "solid-js";
import { unwrap } from "solid-js/store";
import type { Timeline, TlClip, TlTrack } from "../engine/timeline";
import { film } from "./film";
import { commit, committed, ed, edVersion, heldPastPreview, ph, playerOnEdit, seekEdit, sel, showEditInPlayer, view } from "./edit";
import * as ops from "./editops";
import { fin, LOGS, noEdits, setFin, type Edits } from "./finish";
import { neutralColor, type ColorFx, type Pt } from "./grade";
import { changedPaths, spot, withHand } from "./byhand";
import { playing, sessionClip } from "../studio/player-state";

/** The player shows the Edit dock's preview render. */
export const showsEdit = () => !!sessionClip()?.edit;

/**
 * The open film is made by its chats and has an edit with clips on it (0.9.2): the edit is what its
 * export is made from. (A film with a Reelwright script keeps its own Look and Mixer until the player
 * shows the edit's preview.)
 */
export const editFilm = () => !!film.path && !film.scenes.length && ed.path === film.path && !!view.tl && view.tl.tracks.some((t) => t.items.some((i) => i.kind === "clip"));

/** The player's clip as a key: its film and file. */
const playerKey = () => {
  const c = sessionClip();
  return c ? `${c.film}|${c.path}` : "";
};
/** The player shows one of the open film's files (an asset, a clip the chat made), not the edit. */
export const playerOnFile = () => {
  const c = sessionClip();
  return !!c && !c.edit && c.film === film.path;
};
// The file in the player the user chose to change on its own ("Change only this file"), and the one
// they chose to leave for the edit's clip ("Change <clip> in the film"), as player keys.
const [fileOnlyFor, setFileOnlyFor] = createSignal("");
const [editFor, setEditFor] = createSignal("");
/** The user chose to change the file in the player on its own: Finish's tools, saved as a new version of it. */
export const fileOnly = () => playerOnFile() && fileOnlyFor() === playerKey();

/**
 * The Look, Mixer, Fix and Layers tools act on a clip in the edit: the player shows the edit's
 * preview, or (0.9.2) the film has an edit, which is what its export is made from. In the newcomer
 * test of 0.9.1 the player showed one of the film's files, so exposure, volume and a title went to
 * that file's own settings, showed in the player, and were missing from the export.
 */
export const onEdit = () => showsEdit() || (editFilm() && !fileOnly());

/** The tools are on the edit's clip, but the player shows a file the user hasn't chosen to leave: they wait (0.9.2). */
export const away = () => onEdit() && playerOnFile() && editFor() !== playerKey();
export const AWAY = "The player shows a file, not the edit";

/** "Change <clip> in the film": the tools change the edit's clip, and the player goes to the edit to show it. */
export function applyToEdit() {
  setFileOnlyFor("");
  setEditFor(playerKey());
  const c = target().pic ?? target().snd;
  showEditInPlayer(c ? c.at + 0.5 / (view.tl?.fps ?? 30) : null);
}
/**
 * "Change only this file": the tools change the file in the player, saved as a new version of it (not
 * in the export). While they waited they showed the edit clip's look and sound; the file starts from
 * its own (state/finishfile.ts reads its settings), so they go back to the original in the same step
 * as the hand-over. (Left as they were, the edit clip's values were written to the file 350 ms later.)
 */
export function changeFileOnly() {
  flush();
  batch(() => {
    last = null;
    synced = "";
    loadedFor = "";
    setFin("edits", noEdits());
    setFileOnlyFor(playerKey());
    setEditFor("");
  });
}

export const PICK = "Select a clip on the Edit timeline";

export interface Target {
  pic: TlClip | null;
  snd: TlClip | null;
  /** Why the picture's (or the sound's) tools can't be used now, else null. */
  picWhy: string | null;
  sndWhy: string | null;
  /** The clip's file name, for the docks' headers. */
  name: string;
  /** How the clip was found: selected on the timeline, or under the edit's playhead (0.9.2). */
  how?: "selected" | "playhead";
}
const NO_TARGET: Target = { pic: null, snd: null, picWhy: PICK, sndWhy: PICK, name: "" };

type Hit = { track: TlTrack; item: TlClip };

/** The selected clip's picture and sound: one clip, with its linked partner. */
function pick(tl: Timeline | null, ids: string[]): Target {
  if (!tl) return NO_TARGET;
  const pics = new Map<string, Hit>();
  const snds = new Map<string, Hit>();
  const add = (h: { track: TlTrack; item: unknown } | null) => {
    if (!h || (h.item as { kind?: string }).kind !== "clip") return;
    const hit = h as Hit;
    (hit.track.kind === "video" ? pics : snds).set(hit.item.id, hit);
  };
  for (const id of ids) {
    const h = ops.find(tl, id);
    if (!h || h.item.kind !== "clip") continue;
    add(h as Hit);
    if (h.item.link) add(ops.find(tl, h.item.link) as Hit | null);
  }
  if (!pics.size && !snds.size) return NO_TARGET;
  if (pics.size > 1 || snds.size > 1) return { ...NO_TARGET, picWhy: "Select one clip on the Edit timeline", sndWhy: "Select one clip on the Edit timeline" };
  const p = [...pics.values()][0] ?? null;
  const s = [...snds.values()][0] ?? null;
  const why = (h: Hit | null, none: string) => (!h ? none : h.track.locked ? `${h.track.name} is locked` : null);
  return {
    pic: p?.item ?? null,
    snd: s?.item ?? null,
    picWhy: why(p, "The selected clip has no picture"),
    sndWhy: why(s, "The selected clip has no sound on an audio track"),
    name: ((p ?? s)!.item.source.split(/[\\/]/).pop() ?? ""),
  };
}

/** The clip under the edit's playhead: the top shown video track's, else the first audio track's. */
function under(tl: Timeline, t: number): string[] {
  const at = (tr: TlTrack) => tr.items.find((i) => i.kind === "clip" && t >= i.at - 1e-6 && t < ops.endOf(i));
  for (const tr of ops.shownTracks(tl)) {
    if (tr.kind === "video" && tr.muted) continue;
    const hit = at(tr);
    if (hit) return [hit.id];
  }
  return [];
}

/**
 * The edit's playhead. While the player shows the edit's preview it is the player's (up to the edit's
 * end): the Edit timeline moves its own to follow, but only while that panel is open, and these tools
 * work with it closed too (0.9.2). A playhead put past a shorter preview's end stays the edit's own.
 */
const playheadNow = (tl: Timeline) => (playerOnEdit() && !heldPastPreview() ? Math.min(film.playhead, ops.total(tl)) : ph());

const sameTarget = (a: Target, b: Target) => a.pic === b.pic && a.snd === b.snd && a.picWhy === b.picWhy && a.sndWhy === b.sndWhy && a.name === b.name && a.how === b.how;

/** The clip the tools act on: the selected clip on the Edit timeline, else the one under its playhead (0.9.2). */
export const target = createRoot(() =>
  createMemo<Target>(
    () => {
      if (!onEdit()) return NO_TARGET;
      const tl = view.tl;
      const picked = tl ? sel().filter((id) => ops.find(tl, id)?.item.kind === "clip") : [];
      const t = picked.length ? { ...pick(tl, picked), how: "selected" as const } : tl ? { ...pick(tl, under(tl, playheadNow(tl))), how: "playhead" as const } : NO_TARGET;
      if (!t.pic && !t.snd) return { ...t, how: undefined };
      // The player shows a file: nothing changes until the user says which (the docks say why).
      return away() ? { ...t, picWhy: t.picWhy ?? AWAY, sndWhy: t.sndWhy ?? AWAY } : t;
    },
    NO_TARGET,
    { equals: sameTarget },
  ),
);

/** The timeline time is within a clip. */
export const inClip = (c: TlClip | null, t = film.playhead) => !!c && t >= c.at - 1e-6 && t < ops.endOf(c);

/**
 * The clock blur boxes use: the clip's own time. In Finish that is the player's time; on a
 * timeline clip it is the source time under the playhead (what the render's filter sees), shown
 * in the dock as timeline time.
 */
export function blurClock(): { now: number; lo: number; hi: number; show: (s: number) => number; on: boolean } {
  const c = onEdit() ? target().pic : null;
  if (!c) return { now: film.playhead, lo: 0, hi: film.total || 0, show: (s) => s, on: true };
  const sp = c.speed || 1;
  const now = Math.min(c.out, Math.max(c.in, c.in + (film.playhead - c.at) * sp));
  return { now, lo: c.in, hi: c.out, show: (s) => c.at + (s - c.in) / sp, on: inClip(c) };
}

/* ------------------------------------------------------------ effects <-> Finish's edits */

const LOOK_KEYS = ["exposure", "contrast", "saturation", "warmth"] as const;
const AUDIO_KEYS = ["cleanup", "highpass", "low_db", "mid_db", "high_db", "compress", "deess"] as const;
const COLOR_NUMS = ["shadows", "highlights", "temperature", "tint", "sharpen", "denoise"] as const;

const num = (v: unknown, d = 0) => (typeof v === "number" && Number.isFinite(v) ? v : d);
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const off = (v: number) => Math.abs(v) < 1e-6;
/** JSON with sorted keys, so two objects compare by content. */
export function canon(v: unknown): string {
  return JSON.stringify(v, (_k, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, (x as Record<string, unknown>)[k]])) : x));
}
const plain = <T>(v: T): T => structuredClone(unwrap(v));

function colorOf(v: unknown): ColorFx {
  const c = neutralColor();
  const o = obj(v);
  for (const k of ["lift", "gamma", "gain"] as const) {
    const w = obj(o[k]);
    c[k] = { r: num(w.r), g: num(w.g), b: num(w.b), y: num(w.y) };
  }
  const cv = obj(o.curves);
  for (const k of ["master", "r", "g", "b"] as const) {
    const pts = Array.isArray(cv[k]) ? (cv[k] as unknown[]) : [];
    c.curves[k] = pts.filter((p): p is Pt => Array.isArray(p) && p.length === 2 && p.every((x) => typeof x === "number")).map((p) => [p[0], p[1]] as Pt);
  }
  for (const k of COLOR_NUMS) c[k] = num(o[k]);
  c.denoise_hq = o.denoise_hq === true;
  c.lut = typeof o.lut === "string" && o.lut ? o.lut : null;
  return c;
}

/** Finish's edits for a timeline clip's picture and sound (anything the clips don't set is neutral). */
export function editsOf(pic: TlClip | null, snd: TlClip | null): Edits {
  const e = noEdits();
  if (pic) {
    const fx = obj(pic.effects);
    for (const k of LOOK_KEYS) e[k] = num(fx[k]);
    e.log = LOGS.find((l) => l.id && l.id === fx.log)?.id ?? null;
    e.color = colorOf(fx.color);
    const m = obj(fx.motion);
    const blur = Array.isArray(m.blur) ? (m.blur as unknown[]).map(obj) : [];
    e.motion = { ...e.motion, stabilize: num(m.stabilize), blur: blur.map((b) => ({ x: num(b.x), y: num(b.y), w: num(b.w, 0.2), h: num(b.h, 0.2), start: num(b.start), end: num(b.end), strength: num(b.strength, 1) })) };
  }
  if (snd) {
    const fx = obj(snd.effects);
    e.gain_db = num(fx.gain_db);
    e.fade_in = num(fx.fade_in);
    e.fade_out = num(fx.fade_out);
    e.loudness = typeof fx.loudness === "number" ? fx.loudness : null;
    const a = obj(fx.audio);
    for (const k of AUDIO_KEYS) e.audio[k] = num(a[k]);
    e.mute = snd.muted;
  }
  return e;
}

/** What of Finish's edits a timeline clip keeps (not its trim, format, speed or graphics card). */
const keyOf = (e: Edits) =>
  canon([LOOK_KEYS.map((k) => e[k]), e.log, e.color, e.motion.stabilize, e.motion.blur, e.gain_db, e.fade_in, e.fade_out, e.loudness, e.mute, e.audio]);

/** The picture clip's effects with these edits: unchanged keys kept, neutral ones left out. */
function picEffects(e: Edits, fx0: Record<string, unknown>): Record<string, unknown> {
  const fx = { ...fx0 };
  const put = (k: string, v: unknown, neutral: boolean) => (neutral ? delete fx[k] : (fx[k] = v));
  for (const k of LOOK_KEYS) put(k, e[k], off(e[k]));
  put("log", e.log, e.log === null);
  put("color", plain(e.color), canon(e.color) === canon(neutralColor()));
  // Motion keys these tools don't own (a speed the chat wrote) stay as they are.
  const m = { ...obj(fx0.motion) };
  if (e.motion.stabilize > 0) m.stabilize = e.motion.stabilize;
  else delete m.stabilize;
  if (e.motion.blur.length) m.blur = plain(e.motion.blur);
  else delete m.blur;
  put("motion", m, !Object.keys(m).length);
  return fx;
}
function sndEffects(e: Edits, fx0: Record<string, unknown>): Record<string, unknown> {
  const fx = { ...fx0 };
  const put = (k: string, v: unknown, neutral: boolean) => (neutral ? delete fx[k] : (fx[k] = v));
  put("gain_db", e.gain_db, off(e.gain_db));
  put("fade_in", e.fade_in, e.fade_in <= 0);
  put("fade_out", e.fade_out, e.fade_out <= 0);
  put("loudness", e.loudness, e.loudness === null);
  put("audio", plain(e.audio), AUDIO_KEYS.every((k) => off(e.audio[k])));
  return fx;
}
const lookOn = (e: Edits) => LOOK_KEYS.some((k) => !off(e[k])) || canon(e.color) !== canon(neutralColor());

/* ------------------------------------------------------------ the live preview */

// The timeline as the newest preview render was made from it, so the player's live grade is not
// laid on top of a grade the render already has, and a sound change is heard against the level the
// preview has. Kept for each film (0.9.0: with several films open in turn, one film's preview was
// taken as made from the last film rendered).
const starting = new Map<string, Timeline | null>();
const made = new Map<string, Timeline | null>();
const [rendered, setRendered] = createSignal<Timeline | null>(null);
/** The timeline the newest preview render in the player was made from (null: none, or not known). */
export const renderedTimeline = rendered;

/**
 * The player may show the selected clip's look live: the playhead is in the clip, and the preview
 * render has no look on it yet (else the render shows its look, and a change shows on Preview again).
 */
export function liveLook(): boolean {
  if (!onEdit()) return true;
  if (!showsEdit()) return false;
  const c = target().pic;
  return !!c && inClip(c) && !renderedLook(c);
}
/** The newest preview render already has a look on this clip. */
export function renderedLook(c: TlClip): boolean {
  const r = rendered();
  const was = r ? ops.find(r, c.id) : null;
  return !!was && was.item.kind === "clip" && lookOn(editsOf(was.item, null));
}

/* ------------------------------------------------------------ saving */

/** A change waiting to be saved: the clips, the tools' edits, and the paths the user changed. */
let pending: { pic: string | null; snd: string | null; edits: Edits; paths: Set<string> } | null = null;
/**
 * The paths of the change waiting to be saved (0.9.1). They go on the clip's list of values set by hand
 * only when the change is saved, up to 2 s after the gesture; until then state/pins.ts counts them as
 * set by hand, so the AI mark doesn't show on a value the user has just set.
 */
const [waiting, setWaiting] = createSignal<ReadonlySet<string>>(new Set());
export const waitingPaths = waiting;
/** The tools' edits as last seen (filled in from the clips, or changed by the user). */
let last: Edits | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let down = false;
/** The edits last copied in from the clips, and for which clips and version. */
let synced = "";
let loadedFor = "";
const here = () => `${fin.clip}|${target().pic?.id ?? ""}|${target().snd?.id ?? ""}|${edVersion()}`;

/**
 * Write a waiting change into the clips it was made on. Only what the user changed is written, over
 * the clips as they are now (so a chat edit that landed meanwhile stays), and each path whose value
 * changed is listed in its clip's effects as set by hand (state/byhand.ts).
 */
export function flush() {
  clearTimeout(timer);
  timer = undefined;
  const p = pending;
  pending = null;
  if (waiting().size) setWaiting(new Set<string>());
  const base = committed();
  if (!p || !base || !ed.path) return;
  let next = base;
  const hit = (id: string | null) => {
    const f = id ? ops.find(base, id) : null;
    return f && f.item.kind === "clip" ? (f.item as TlClip) : null;
  };
  const v = hit(p.pic);
  const a = hit(p.snd);
  const was = editsOf(v, a);
  const now = editsOf(v, a);
  for (const path of p.paths) {
    const s = spot(path);
    if (s && (s.part === "pic" ? v : a)) s.set(now, plain(s.get(p.edits)));
  }
  const changed = changedPaths(was, now, "edit");
  const mine = (part: "pic" | "snd") => changed.filter((path) => spot(path)?.part === part);
  if (v) {
    const fx = withHand(picEffects(now, obj(v.effects)), mine("pic"));
    if (canon(fx) !== canon(v.effects ?? {})) next = ops.setItem(next, v.id, { effects: fx });
  }
  if (a) {
    const fx = withHand(sndEffects(now, obj(a.effects)), mine("snd"));
    const patch: Record<string, unknown> = {};
    if (canon(fx) !== canon(a.effects ?? {})) patch.effects = fx;
    if (now.mute !== a.muted) patch.muted = now.mute;
    if (Object.keys(patch).length) next = ops.setItem(next, a.id, patch);
  }
  if (next !== base) commit(next);
}
/** Nothing is waiting to be saved. */
export const settled = () => !pending;
const arm = (ms: number) => {
  clearTimeout(timer);
  timer = setTimeout(flush, ms);
};

createRoot(() => {
  // The selected clips, or their timeline, changed: anything waiting goes to the clips it was made
  // on, then the tools show the newly selected clip's effects.
  createEffect(
    on(
      () => [onEdit(), target().pic?.id, target().snd?.id, edVersion(), fin.clip] as const,
      (now, before) => {
        const same = !!before && now[0] === before[0] && now[1] === before[1] && now[2] === before[2] && now[4] === before[4];
        if (!same) flush();
        if (!now[0]) return;
        const t = target();
        const e = editsOf(t.pic, t.snd);
        synced = keyOf(e);
        loadedFor = here();
        // A save of ours landed while the user is still changing the same clip: keep their newer edits.
        if (same && pending) return;
        last = plain(e);
        if (keyOf(fin.edits) !== synced) setFin("edits", e);
      },
    ),
  );
  // A tool changed fin.edits: keep the change for the clips, and save it when the gesture ends.
  createEffect(
    on(
      () => (onEdit() ? keyOf(fin.edits) : null),
      (k) => {
        // Not the user's change: the tools are being refilled for another clip or version.
        if (k === null || loadedFor !== here()) return;
        const now = plain(fin.edits);
        const touched = last ? changedPaths(last, now, "edit") : [];
        last = now;
        // Back where the clips are, with nothing waiting: nothing to save.
        if (k === synced && !pending) return;
        const t = target();
        pending = { pic: t.picWhy ? null : (t.pic?.id ?? null), snd: t.sndWhy ? null : (t.snd?.id ?? null), edits: now, paths: new Set([...(pending?.paths ?? []), ...touched]) };
        setWaiting(new Set(pending.paths));
        arm(down ? 2000 : 350);
        // A look change on a clip the player isn't on (and isn't playing): the player goes to the
        // clip's first frame, so the change shows (0.9.0: in the newcomer test Temperature +81
        // changed nothing on screen, the player being on another clip).
        const c = t.pic;
        if (c && !t.picWhy && !inClip(c) && !playing() && playerOnEdit() && touched.some((p) => spot(p)?.part === "pic")) seekEdit(c.at + 0.5 / (sessionClip()?.fps ?? 30));
      },
    ),
  );
  createEffect(on(() => ed.rendering, (r) => r === "preview" && ed.path && starting.set(ed.path, committed())));
  createEffect(
    on(
      () => [ed.path, ed.previewRev] as const,
      ([path, rev]) => {
        if (!path || rev === null) return setRendered(null);
        // A preview just made for this film: the timeline it was made from. Else (the film opened
        // again) the one its preview was made from before.
        if (starting.has(path)) made.set(path, starting.get(path) ?? null), starting.delete(path);
        setRendered(made.get(path) ?? null);
      },
    ),
  );
  // A new press ends the last gesture: its change is saved before this one (an Undo click) acts.
  window.addEventListener(
    "pointerdown",
    () => {
      if (pending) flush();
      down = true;
    },
    true,
  );
  const up = () => {
    down = false;
    if (pending) arm(0);
  };
  window.addEventListener("pointerup", up, true);
  window.addEventListener("pointercancel", up, true);
  // Undo and Redo take the newest saved change, so a waiting one is saved first.
  window.addEventListener("keydown", (e) => (e.ctrlKey || e.metaKey) && /^[zy]$/i.test(e.key) && flush(), true);
});

/* ------------------------------------------------------------ live sound (0.9.0) */

/** Why a sound change isn't heard in the player yet; null when it is, or nothing changed. */
export type SoundWhy = "away" | "louder" | "mixed" | "loudness" | "other" | "unmade" | null;

/**
 * The player's volume while it shows the edit's preview, and why the selected clip's sound change
 * isn't heard there. The preview is one mix, so the player can only turn all of it up or down: the
 * clip's volume change since the preview was made is heard live where the playhead is in the clip
 * and no other sound plays (turning the mix down is then turning the clip down), and only down (a
 * video's volume stops at full). A change with a loudness target, fades, the voice tools, louder
 * than the preview, or with other sound under it is heard once the edit is rendered.
 */
export function liveSound(): { volume: number; why: SoundWhy } {
  const c = target().snd;
  if (!onEdit() || !c || target().sndWhy) return { volume: 1, why: null };
  // The player shows a file, not the edit (0.9.2): the change is heard once the edit is in the player.
  if (!showsEdit()) return { volume: 1, why: soundOff(fin.edits) ? null : "unmade" };
  const r = rendered();
  const hit = r ? ops.find(r, c.id) : null;
  const was = hit && hit.item.kind === "clip" ? (hit.item as TlClip) : null;
  const e = fin.edits;
  if (!was || !hit) return { volume: 1, why: soundOff(e) ? null : "unmade" };
  const then = editsOf(null, was);
  const silent = (muted: boolean) => muted || hit.track.muted;
  const db = (muted: boolean, gain: number, vol: number) => (silent(muted) ? -Infinity : gain + vol);
  const now = db(e.mute, e.gain_db, c.volume_db);
  const before = db(then.mute, then.gain_db, was.volume_db);
  const rest = e.fade_in !== then.fade_in || e.fade_out !== then.fade_out || canon(e.audio) !== canon(then.audio);
  if (now === before) return { volume: 1, why: e.loudness !== then.loudness || rest ? "other" : null };
  if (e.loudness !== null || then.loudness !== null) return { volume: 1, why: "loudness" };
  if (!inClip(c)) return { volume: 1, why: "away" };
  // Other sound under the clip here: the mix can't be turned down for this clip alone.
  const others = r!.tracks.some((tr) => tr.kind === "audio" && !tr.muted && tr.items.some((i) => i.kind === "clip" && i.id !== c.id && !i.muted && inClip(i as TlClip)));
  if (others) return { volume: 1, why: "mixed" };
  const k = before === -Infinity ? Infinity : now === -Infinity ? 0 : Math.pow(10, (now - before) / 20);
  if (k > 1 + 1e-6) return { volume: 1, why: "louder" };
  return { volume: k, why: rest ? "other" : null };
}
const soundOff = (e: Edits) => off(e.gain_db) && !e.mute && e.fade_in <= 0 && e.fade_out <= 0 && e.loudness === null && AUDIO_KEYS.every((k) => off(e.audio[k]));
