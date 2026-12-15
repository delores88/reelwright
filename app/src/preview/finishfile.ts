// The browser preview's answers to the Finish settings file's commands (rw_studio::finish_file,
// 0.9.0), so the docks can be driven headless: each clip's file on a pretend disk, written whole by
// finish_settings_set, and written by "the chat" through the checks' hooks, with the app's keeper
// (a value set by hand that the chat changed while it's still listed goes back, a path it took off
// the list is the chat's from then) and the watcher's finish-changed event. Never in the app.
import { emit } from "@tauri-apps/api/event";

type Rec = Record<string, unknown>;
const wheel = () => ({ r: 0, g: 0, b: 0, y: 0 });
/** rw_studio::finish_file::Settings::default, every key. */
export const DEFAULTS = (): Rec => ({
  start: null,
  end: null,
  exposure: 0,
  contrast: 0,
  saturation: 0,
  warmth: 0,
  log: null,
  color: { lift: wheel(), gamma: wheel(), gain: wheel(), curves: { master: [], r: [], g: [], b: [] }, shadows: 0, highlights: 0, temperature: 0, tint: 0, sharpen: 0, denoise: 0, denoise_hq: false, lut: null },
  motion: { stabilize: 0, speed: 1, smooth: false, blur: [] },
  gain_db: 0,
  mute: false,
  fade_in: 0,
  fade_out: 0,
  loudness: null,
  audio: { cleanup: 0, highpass: 0, low_db: 0, mid_db: 0, high_db: 0, compress: 0, deess: 0 },
  layers: [],
  format: "h264",
});
const clone = <T>(v: T): T => structuredClone(v);
const isObj = (v: unknown): v is Rec => !!v && typeof v === "object" && !Array.isArray(v);
/** `over` on `base`, object by object (a list or a value replaces). */
function merge(base: Rec, over: Rec): Rec {
  const out = clone(base);
  for (const [k, v] of Object.entries(over)) out[k] = isObj(v) && isObj(out[k]) ? merge(out[k] as Rec, v) : clone(v);
  return out;
}
/** The file as the engine reads it: every key, speed 0 as 1, the list sorted once each. */
function normal(v: Rec): Rec {
  const s = merge(DEFAULTS(), v);
  if ((s.motion as Rec).speed === 0) (s.motion as Rec).speed = 1;
  const list = [...new Set(Array.isArray(v.set_by_hand) ? (v.set_by_hand as string[]) : [])].sort();
  if (list.length) s.set_by_hand = list;
  else delete s.set_by_hand;
  return s;
}
const canon = (x: unknown) => JSON.stringify(x ?? null, (_k, v: unknown) => (isObj(v) ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, v[k]])) : v));
const key = (path: string) => (path === "item.muted" ? "mute" : path);
const get = (o: Rec, path: string) => key(path).split(".").reduce<unknown>((v, k) => (v as Rec | undefined)?.[k], o);
function put(o: Rec, path: string, value: unknown) {
  const ks = key(path).split(".");
  const parent = ks.slice(0, -1).reduce<Rec>((v, k) => (isObj(v[k]) ? (v[k] as Rec) : ((v[k] = {}) as Rec)), o);
  parent[ks[ks.length - 1]] = clone(value);
}

interface FileOn {
  text: string | null;
  rev: number;
}
// Kept for the tab's life, so a reload plays the clip again from its file.
const KEY = "rw.preview.finishFiles";
const disk = new Map<string, FileOn>(JSON.parse(sessionStorage.getItem(KEY) ?? "[]") as [string, FileOn][]);
const store = () => sessionStorage.setItem(KEY, JSON.stringify([...disk]));
let revs = Math.max(0, ...[...disk.values()].map((f) => f.rev));
const id = (path: string, clip: string) => `${path}|${clip}`;
let open: { path: string; clip: string } | null = null;
const calls: { cmd: string; args: Rec }[] = [];

function state(f: FileOn | undefined, by_hand: Rec = {}) {
  if (!f?.text) return { settings: null, revision: "", unreadable: null, by_hand: { kept: [], not_kept: [], released: [], replaced: [], ...by_hand } };
  try {
    return { settings: normal(JSON.parse(f.text) as Rec), revision: String(f.rev), unreadable: null, by_hand: { kept: [], not_kept: [], released: [], replaced: [], ...by_hand } };
  } catch (e) {
    return { settings: null, revision: String(f.rev), unreadable: String(e), by_hand: { kept: [], not_kept: [], released: [], replaced: [], ...by_hand } };
  }
}
/** Until when the chat holds the open clip's file open so it can't be replaced. */
let heldUntil = 0;
/** The last readable settings the app saw for each file (rw_studio::finish_file's SEEN). */
const lastGood = new Map<string, Rec>();
/** The last good copy the app keeps of each file on the pretend disk (finish_file's KEPT_DIR), for "put it back?". */
const KEPT = "rw.preview.finishKept";
const keptCopy = new Map<string, Rec>(JSON.parse(sessionStorage.getItem(KEPT) ?? "[]") as [string, Rec][]);
const keepCopy = (k: string, s: Rec | null) => {
  if (s) keptCopy.set(k, clone(s));
  else keptCopy.delete(k);
  sessionStorage.setItem(KEPT, JSON.stringify([...keptCopy]));
};
/** A clip's removed settings, set aside until the user answers "put it back?" (finish_file's offer_of). */
const OFFERS = "rw.preview.finishOffers";
const offers = new Map<string, Rec>(JSON.parse(sessionStorage.getItem(OFFERS) ?? "[]") as [string, Rec][]);
const offer = (k: string, s: Rec | null) => {
  if (s) offers.set(k, clone(s));
  else offers.delete(k);
  sessionStorage.setItem(OFFERS, JSON.stringify([...offers]));
};
/** `over`'s values that aren't the clip as made, put on `base` value by value (finish_file's overlay). */
function overlay(base: Rec, over: Rec, made: Rec) {
  for (const [k, v] of Object.entries(over)) {
    if (k === "set_by_hand") continue;
    if (isObj(v) && isObj(base[k]) && isObj(made[k])) overlay(base[k] as Rec, v, made[k] as Rec);
    else if (canon(v) !== canon(made[k])) base[k] = clone(v);
  }
}
/** The removed settings with what the clip was given since on top (finish_file's with_since). */
function withSince(removed: Rec, since: Rec): Rec {
  const out = clone(removed);
  overlay(out, since, DEFAULTS());
  out.set_by_hand = [...((removed.set_by_hand as string[] | undefined) ?? []), ...((since.set_by_hand as string[] | undefined) ?? [])];
  return normal(out);
}
const write = (k: string, v: Rec) => {
  const s = normal(v);
  disk.set(k, { text: JSON.stringify(s, null, 2), rev: ++revs });
  lastGood.set(k, clone(s));
  keepCopy(k, s);
  store();
};

/** The app's keeper (timeline::byhand::keep on the file): the user's values the chat changed unasked go back. */
function keep(before: Rec, after: Rec): { kept: Rec[]; released: Rec[] } {
  const kept: Rec[] = [];
  const released: Rec[] = [];
  // A write that leaves the list out releases nothing: the list goes back as it was (0.9.0).
  if (!("set_by_hand" in after) && Array.isArray(before.set_by_hand)) after.set_by_hand = clone(before.set_by_hand);
  const still = (after.set_by_hand as string[] | undefined) ?? [];
  for (const path of (before.set_by_hand as string[] | undefined) ?? []) {
    const theirs = get(before, path);
    if (!still.includes(path)) released.push({ item: "clip", field: path, value: theirs ?? null, changed: canon(theirs) !== canon(get(after, path)) });
    else if (canon(theirs) !== canon(get(after, path))) {
      put(after, path, theirs);
      kept.push({ item: "clip", field: path, value: theirs ?? null });
    }
  }
  return { kept, released };
}

export function answer(cmd: string, args: Rec): unknown {
  if (!cmd.startsWith("finish_settings_")) return undefined;
  calls.push({ cmd, args: clone(args) });
  const path = String(args.path ?? "");
  const clip = String(args.clip ?? "");
  if (cmd === "finish_settings_close") {
    open = null;
    return null;
  }
  if (/(^|[\\/])\.\.([\\/]|$)/.test(clip) || !clip || /^([a-z]:)?[\\/]/i.test(clip)) throw { kind: "refused", title: "That is not in the Library", detail: `"${clip}" is not a clip in the film.`, fix: "" };
  const k = id(path, clip);
  if (cmd === "finish_settings_get") {
    open = { path, clip };
    const st = state(disk.get(k));
    if (st.settings) {
      lastGood.set(k, clone(st.settings));
      keepCopy(k, st.settings);
    }
    // No file: the docks open on the clip as made, and the last good copy is set aside and offered
    // back until the user answers (whatever is written to the clip meanwhile).
    const last = keptCopy.get(k);
    if (!disk.get(k)?.text && last) {
      offer(k, offers.has(k) ? withSince(offers.get(k)!, last) : last);
      keepCopy(k, null);
    }
    return { ...st, removed: offers.has(k) ? clone(offers.get(k)!) : null };
  }
  if (cmd === "finish_settings_put_back") {
    if (Date.now() < heldUntil)
      throw { kind: "held", title: "Another program has the file open", detail: `Putting the clip's settings back: another program has edit/finish/${clip}.json open, so Reelwright couldn't replace it. It tried again for a second.`, fix: "Choose Put back again in a moment." };
    const last = offers.get(k) ?? (disk.get(k)?.text ? undefined : keptCopy.get(k));
    if (!last) throw { kind: "finish", title: "There are no settings to put back", detail: "Reelwright has no copy of this clip's settings from before they were removed.", fix: "Set the clip again in the docks, or ask the chat." };
    const since = state(disk.get(k)).settings;
    write(k, since ? withSince(last, since) : last);
    offer(k, null);
    return state(disk.get(k));
  }
  if (cmd === "finish_settings_let_go") {
    offer(k, null);
    if (!disk.get(k)?.text) keepCopy(k, null);
    return null;
  }
  if (cmd === "finish_settings_set") {
    if (Date.now() < heldUntil)
      throw { kind: "held", title: "Another program has the file open", detail: `Saving the clip's settings: another program has edit/finish/${clip}.json open, so Reelwright couldn't replace it. It tried again for a second.`, fix: "Reelwright tries again on its own. If this stays, close the program that has the file open." };
    // Never on a file that can't be read, nor on the defaults in its place: the last good values.
    const on = disk.get(k);
    const read = state(on);
    let mended: string | null = null;
    let now: Rec;
    if (read.settings) now = read.settings;
    else if (lastGood.has(k)) {
      now = clone(lastGood.get(k)!);
      mended = on?.text ? String(read.unreadable) : "the file was removed";
    } else if (on?.text && !args.whole)
      throw { kind: "unreadable", title: "The clip's settings file can't be read", detail: "It isn't settings, and the app has no earlier copy of it, so nothing was written.", fix: "Your values are still in the docks; the app writes them all." };
    else now = DEFAULTS();
    for (const [p, v] of Object.entries((args.changes as Rec) ?? {})) put(now, p, v);
    const list = new Set((now.set_by_hand as string[] | undefined) ?? []);
    for (const p of (args.add as string[]) ?? []) list.add(p);
    for (const p of (args.drop as string[]) ?? []) list.delete(p);
    now.set_by_hand = [...list];
    write(k, now);
    return { ...state(disk.get(k)), mended };
  }
  return undefined;
}

/** For the headless checks (via window.__rwPreview). */
export const hooks = {
  /** A clip's settings file as the pretend disk holds it, parsed (null with none, `{ unreadable }` when it isn't JSON). */
  finishFile: (clip?: string, path?: string) => {
    const k = id(path ?? open?.path ?? "", clip ?? open?.clip ?? "");
    const t = disk.get(k)?.text;
    if (!t) return null;
    try {
      return JSON.parse(t) as Rec;
    } catch {
      return { unreadable: t };
    }
  },
  /** Every finish_settings_* call, oldest first. */
  finishCalls: () => clone(calls),
  /** The clip open in Finish now. */
  finishOpen: () => clone(open),
  /**
   * The film's chat writes a clip's settings file: `values` by dotted path over the file as it is
   * (the list set by hand as it was, unless `hand` is given), then the app's keeper and the
   * watcher's finish-changed event. What the keeper kept comes back.
   */
  chatWritesFinish: (values: Rec, hand?: string[], clip?: string, path?: string) => {
    const p = path ?? open?.path ?? "";
    const c = clip ?? open?.clip ?? "";
    const k = id(p, c);
    const before = state(disk.get(k)).settings;
    const after = clone(before ?? DEFAULTS());
    for (const [q, v] of Object.entries(values)) put(after, q, v);
    if (hand) after.set_by_hand = hand;
    const by = before ? keep(before, after) : { kept: [], released: [] };
    write(k, after);
    void emit("finish-changed", { path: p, clip: c, state: state(disk.get(k), by) });
    return by;
  },
  /** The chat writes exactly `file` (a short file: only what it set, and no list unless given), then the keeper. */
  chatWritesFinishRaw: (file: Rec, clip?: string, path?: string) => {
    const p = path ?? open?.path ?? "";
    const c = clip ?? open?.clip ?? "";
    const k = id(p, c);
    const before = state(disk.get(k)).settings;
    const after = merge(DEFAULTS(), file);
    if (!("set_by_hand" in file)) delete after.set_by_hand;
    const by = before ? keep(before, after) : { kept: [], released: [] };
    write(k, after);
    void emit("finish-changed", { path: p, clip: c, state: state(disk.get(k), by) });
    return by;
  },
  /** The chat holds the clip's file open (so it can't be replaced) for `ms`. */
  chatHoldsFinish: (ms: number) => {
    heldUntil = Date.now() + ms;
  },
  /** The chat removes the clip's settings file. */
  chatRemovesFinish: (clip?: string, path?: string) => {
    const p = path ?? open?.path ?? "";
    const c = clip ?? open?.clip ?? "";
    disk.delete(id(p, c));
    store();
    void emit("finish-changed", { path: p, clip: c, state: state(undefined) });
  },
  /** The chat writes something that isn't settings. */
  chatBreaksFinish: (clip?: string, path?: string) => {
    const p = path ?? open?.path ?? "";
    const c = clip ?? open?.clip ?? "";
    disk.set(id(p, c), { text: "{ not settings", rev: ++revs });
    store();
    void emit("finish-changed", { path: p, clip: c, state: state(disk.get(id(p, c))) });
  },
};
