// The docks' view of what the user set by hand (state/byhand.ts has the paths). On a timeline
// clip the list is in the clip's effects, saved with the edit (state/clipfx.ts adds to it; Undo
// takes it back off with the rest of the change). In Finish it's in Finish's edits: a change the
// user makes there is noticed here.
import { createEffect, createMemo, createRoot, createSignal, on } from "solid-js";
import { unwrap } from "solid-js/store";
import { inTauri, isPreview } from "../engine";
import { timeline as api, type KeptByHand, type Timeline, type TlItem } from "../engine/timeline";
import { commit, committed, ed, view } from "./edit";
import * as ops from "./editops";
import { flush, onEdit, target, waitingPaths } from "./clipfx";
import { appSetting, fin, setFin, type Edits } from "./finish";
import { changedPaths, handOf, keptWords, merged, notKeptWords, releasedWords, removedWords, spot, type Part, withHand } from "./byhand";

const fxOf = (it: TlItem | null | undefined): Record<string, unknown> => {
  const fx = (it as { effects?: unknown } | null | undefined)?.effects;
  return fx && typeof fx === "object" && !Array.isArray(fx) ? (fx as Record<string, unknown>) : {};
};

/** The timeline with an item's effects replaced: a title or an image keeps no empty effects (it had none before). */
function putFx(tl: Timeline, it: TlItem, fx: Record<string, unknown>): Timeline {
  const next = ops.setItem(tl, it.id, { effects: fx });
  if (next === tl || it.kind === "clip" || Object.keys(fx).length) return next;
  const f = ops.find(next, it.id);
  if (f) delete (f.item as { effects?: unknown }).effects;
  return next;
}

/** The Look, Mixer and Fix paths set by hand on what those docks show now. */
export const handNow = createRoot(() =>
  createMemo<Set<string>>(() => {
    if (!onEdit()) return new Set(fin.edits.set_by_hand);
    const t = target();
    const of = (c: TlItem | null, part: Part) => (c ? handOf(fxOf(c)).filter((p) => spot(p)?.part === part) : []);
    // A change the user made that waits to be saved is theirs already (state/clipfx.ts waitingPaths).
    const mine = [...waitingPaths()].filter((p) => (spot(p)?.part === "snd" ? !t.sndWhy && t.snd : !t.picWhy && t.pic));
    return new Set([...of(t.picWhy ? null : t.pic, "pic"), ...of(t.sndWhy ? null : t.snd, "snd"), ...mine]);
  }),
);

/** Let the AI set this again: the path comes off the list, and the value stays as it is. */
export function letAI(path: string) {
  if (!onEdit()) return void setFin("edits", "set_by_hand", (l) => l.filter((p) => p !== path));
  flush();
  const t = target();
  const c = spot(path)?.part === "snd" ? t.snd : t.pic;
  if (c) letAIOn(c.id, path);
}

/** An item's path set by hand (the Edit inspector's fields). */
export const itemHand = (it: TlItem | null | undefined): Set<string> => new Set(handOf(fxOf(it)));

/** A clip's box: Place and Size each set all four, so they are set by hand, and let go, together. */
const BOX = ["item.x", "item.y", "item.w", "item.h"];
/** The paths an inspector field's pin stands for: the whole box for Place and Size, else its own. */
const pinPaths = (path: string) => (BOX.includes(path) ? BOX : [path]);

/** An inspector field's pin shows: its path is set by hand (for Place and Size, any of the box's four). */
export const itemPinned = (it: TlItem | null | undefined, path: string): boolean => {
  const hand = itemHand(it);
  return pinPaths(path).some((p) => hand.has(p));
};

/** Let the AI set an item's field again, in one change Undo takes back. A clip's speed is its two
 *  halves'; Place and Size let go of the whole box. */
export function letAIOn(id: string, path: string) {
  const base = committed();
  const f = base && ops.find(base, id);
  if (!base || !f) return;
  let next = base;
  const paths = pinPaths(path);
  const other = path === "item.speed" ? ops.partner(base, f.item) : null;
  for (const it of [f.item, other]) if (it && handOf(fxOf(it)).some((p) => paths.includes(p))) next = putFx(next, it, withHand(fxOf(it), [], paths));
  if (next !== base) commit(next);
}

/** The timeline with these paths listed as set by hand on an item (the Edit inspector's fields). */
export function markHand(tl: Timeline, id: string, paths: string[]): Timeline {
  const f = paths.length ? ops.find(tl, id) : null;
  return f ? ops.setItem(tl, id, { effects: withHand(fxOf(f.item), paths) }) : tl;
}

/** How many values are set by hand: on every item of the edit, and in Finish. */
export function handCount(): number {
  let n = onEdit() ? 0 : fin.edits.set_by_hand.length;
  for (const tr of view.tl?.tracks ?? []) for (const it of tr.items) n += handOf(fxOf(it)).length;
  return n;
}

/** Manual's readout: the values set by hand, in words ("4 values in the edit"). */
export function handWords(): string[] {
  let edit = 0;
  for (const tr of view.tl?.tracks ?? []) for (const it of tr.items) edit += handOf(fxOf(it)).length;
  const here = onEdit() ? 0 : fin.edits.set_by_hand.length;
  const n = (k: number, what: string) => `${k} value${k === 1 ? "" : "s"} ${what}`;
  return [...(edit ? [n(edit, "in the edit")] : []), ...(here ? [n(here, "on this clip")] : [])];
}

/** Back in Auto, "Let Auto choose": every path comes off, in one change; the values stay. */
export function releaseAllHand() {
  setFin("edits", "set_by_hand", []);
  flush();
  const base = committed();
  if (!base) return;
  let next = base;
  for (const tr of base.tracks)
    for (const it of tr.items) {
      const l = handOf(fxOf(it));
      if (l.length) next = putFx(next, it, withHand(fxOf(it), [], l));
    }
  if (next !== base) commit(next);
}

/* ------------------------------------------------------------ the kept note */

export interface Kept {
  text: string;
  /** Which dock it's about: the picture's (Look, Fix), the sound's (Mixer), or an item's fields (Edit). */
  part: Part | "item";
  items: string[];
}
const [kept, setKept] = createSignal<Kept[]>([]);
/** The quiet notes for the values the app kept, newest event's only. */
export const keptNotes = kept;

/** Show what the app kept (the `rw-kept-by-hand` event), one quiet line each in the dock the value
 * belongs to: what it kept; what it couldn't put back, and why; what the chat took over (released);
 * and, in the Edit dock, items set by hand that the chat's write took away. */
export function showKept(e: KeptByHand) {
  const gone = e.replaced ?? [];
  const notKept = e.not_kept ?? [];
  const released = e.released ?? [];
  if (!ed.path || e.path !== ed.path || (!e.kept.length && !notKept.length && !released.length && !gone.length)) return;
  const byPart = <T extends { item: string; field: string }>(list: T[], words: (l: T[]) => string): Kept[] => {
    const by = new Map<Kept["part"], T[]>();
    for (const k of list) {
      const part = spot(k.field)?.part ?? "item";
      by.set(part, [...(by.get(part) ?? []), k]);
    }
    return [...by].map(([part, ks]) => ({ part, text: words(ks), items: [...new Set(ks.map((k) => k.item))] }));
  };
  const notes: Kept[] = [...byPart(e.kept, keptWords), ...byPart(notKept, notKeptWords), ...byPart(released, releasedWords)];
  if (gone.length) notes.push({ part: "item", text: removedWords(gone), items: gone.map((g) => g.item) });
  setKept(notes);
}

createRoot(() => {
  if (inTauri() || isPreview()) void api.onKept(showKept);
  // Another film: its notes go. So do they once the user saves a change of their own.
  createEffect(on(() => ed.path, () => setKept([]), { defer: true }));
  createEffect(on(() => ed.saving, (n, was) => n > (was ?? 0) && kept().length && setKept([]), { defer: true }));

  // Finish (a clip, not the edit): a change the user makes adds its paths to Finish's list. A new
  // clip in the player, and what the app sets itself (log footage it recognised), are not theirs.
  let last: Edits | null = null;
  let lastClip: string | null = null;
  createEffect(
    on(
      () => (onEdit() ? null : ([fin.clip, JSON.stringify(fin.edits, (k, v) => (k === "set_by_hand" ? undefined : v))] as const)),
      (now) => {
        if (!now) {
          last = null;
          lastClip = null;
          return;
        }
        const edits = structuredClone(unwrap(fin.edits));
        const prev = last;
        const same = lastClip === now[0];
        last = edits;
        lastClip = now[0];
        if (!prev || !same || appSetting()) return;
        const paths = changedPaths(prev, edits);
        if (paths.length) setFin("edits", "set_by_hand", (l) => merged(l, paths));
      },
    ),
  );
});
