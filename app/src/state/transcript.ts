// Edit by transcript (0.7.0, docs/TIMELINE.md section 6): which clip the
// Transcript dock shows, its words laid on the timeline, and the cuts.
//
// The Edit dock (or anything else) calls focusTranscript(itemId) when the
// user selects a clip; with nothing focused the dock follows the clip under
// the playhead. The dock reads the timeline itself (timeline_get), so it
// needs no other store. A clip and the pieces earlier cuts made of the same
// take beside it are one run: their words read as one text, and a cut
// through any of them is one change (rw_studio::transcript::run).
//
// After a save the dock fires `rw-timeline-saved` on window with
// { path, timeline, revision }; it also listens for that event (another
// dock's save) and for the host's `timeline-changed` (the chat's).
import { createRoot, createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import type { BridgeError } from "../bridge";
import { onTimelineChanged, transcript, type CutSuggestion, type Timeline, type TlItem, type TranscriptWord } from "../engine/transcript";
import { setDock } from "./ui";

/** The clip the user picked for the Transcript dock (an item id), or null to follow the playhead. */
export const [transcriptFocus, setTranscriptFocus] = createSignal<string | null>(null);

/** Show a clip's words: focus it and open the Transcript dock. */
export function focusTranscript(itemId: string | null) {
  setTranscriptFocus(itemId);
  if (itemId) setDock("transcript", true);
}

export interface Piece {
  id: string;
  track: number;
  source: string;
  inn: number;
  out: number;
  at: number;
  speed: number;
}

/** A word as the dock shows it: where it is in the source and on the timeline. */
export interface ShownWord extends TranscriptWord {
  i: number;
  piece: string;
  /** Timeline start and end. */
  t: number;
  te: number;
  /** The first word after an earlier cut. */
  cutBefore: boolean;
  /** The pause before it, in seconds (0 for the first word). */
  gap: number;
}

export interface Review {
  kind: "filler" | "silence";
  threshold: number;
  items: (CutSuggestion & { on: boolean; before: string; after: string })[];
}

interface TxState {
  path: string | null;
  timeline: Timeline | null;
  revision: string | null;
  /** The timeline was asked for at least once for `path`. */
  loaded: boolean;
  error: BridgeError | null;
  words: Record<string, TranscriptWord[]>;
  wordErrors: Record<string, BridgeError>;
  busy: boolean;
  notice: string | null;
  canUndo: boolean;
  cutError: BridgeError | null;
  review: Review | null;
}

const blank = (path: string | null): TxState => ({
  path, timeline: null, revision: null, loaded: false, error: null, words: {}, wordErrors: {}, busy: false, notice: null, canUndo: false, cutError: null, review: null,
});
export const [tx, setTx] = createStore<TxState>(blank(null));

const num = (x: unknown, d = 0) => (typeof x === "number" && Number.isFinite(x) ? x : d);
const speedOf = (i: TlItem) => (num(i.speed, 1) > 0 ? num(i.speed, 1) : 1);
const endOf = (i: TlItem) => (i.kind === "clip" ? num(i.at) + (num(i.out) - num(i.in)) / speedOf(i) : num(i.at) + num(i.duration));

function piece(it: TlItem, track: number): Piece {
  return { id: it.id, track, source: String(it.source ?? ""), inn: num(it.in), out: num(it.out), at: num(it.at), speed: speedOf(it) };
}

/** The item's run: it and the same take's pieces end to end beside it on its track, in timeline order (as Rust's `run`). */
export function runOf(tl: Timeline, id: string): Piece[] {
  for (const [t, track] of tl.tracks.entries()) {
    const me = track.items.find((i) => i.id === id);
    if (!me) continue;
    if (me.kind !== "clip" || typeof me.source !== "string") return [];
    const same = track.items
      .filter((i) => i.kind === "clip" && i.source === me.source && Math.abs(speedOf(i) - speedOf(me)) < 1e-9)
      .sort((a, b) => num(a.at) - num(b.at));
    const joined = (a: TlItem, b: TlItem) => Math.abs(endOf(a) - num(b.at)) < 1e-3 && num(b.in) >= num(a.out) - 1e-6;
    let lo = same.indexOf(me);
    let hi = lo;
    while (lo > 0 && joined(same[lo - 1], same[lo])) lo--;
    while (hi + 1 < same.length && joined(same[hi], same[hi + 1])) hi++;
    return same.slice(lo, hi + 1).map((i) => piece(i, t));
  }
  return [];
}

/** The clip with words under timeline time `at`: the top picture first, then sound. Only dropped footage has words. */
export function clipAt(tl: Timeline, at: number): string | null {
  const order = [...tl.tracks.entries()].sort(([a, x], [b, y]) => (x.kind === y.kind ? (x.kind === "video" ? b - a : a - b) : x.kind === "video" ? -1 : 1));
  for (const [, track] of order) {
    const hit = track.items.find((i) => i.kind === "clip" && String(i.source ?? "").startsWith("assets/") && num(i.at) <= at + 1e-6 && at < endOf(i) - 1e-6);
    if (hit) return hit.id;
  }
  return null;
}

/** The run's words, in timeline order: each piece's words (by their middle), placed where the piece plays them. */
export function shownWords(run: Piece[], words: TranscriptWord[]): ShownWord[] {
  const out: ShownWord[] = [];
  for (const [k, p] of run.entries()) {
    let first = true;
    for (const w of words) {
      const mid = (w.s + w.e) / 2;
      if (mid < p.inn || mid >= p.out) continue;
      const prev = out.at(-1);
      out.push({
        ...w, i: out.length, piece: p.id,
        t: p.at + (Math.max(w.s, p.inn) - p.inn) / p.speed,
        te: p.at + (Math.min(w.e, p.out) - p.inn) / p.speed,
        cutBefore: first && k > 0,
        gap: prev && !(first && k > 0) ? Math.max(0, w.s - prev.e) : 0,
      });
      first = false;
    }
  }
  return out;
}

/** Word indexes of each place the query is said (case and punctuation ignored, phrases across words). */
export function findWords(words: ShownWord[], query: string): [number, number][] {
  const plain = (s: string) => s.toLowerCase().replace(/[^\p{L}\p{N}' ]+/gu, "");
  const q = plain(query).trim().replace(/\s+/g, " ");
  if (!q) return [];
  const starts: number[] = [];
  let text = "";
  for (const w of words) {
    if (text) text += " ";
    starts.push(text.length);
    text += plain(w.w);
  }
  const hits: [number, number][] = [];
  const wordAt = (c: number) => {
    let lo = 0;
    for (let i = 0; i < starts.length && starts[i] <= c; i++) lo = i;
    return lo;
  };
  for (let at = text.indexOf(q); at >= 0; at = text.indexOf(q, at + 1)) hits.push([wordAt(at), wordAt(at + q.length - 1)]);
  return hits;
}

/* ------------------------------------------------------------ loading */

/** As the Edit dock's announce: the file is now this timeline at this revision; `canUndo` is the engine's after the write. */
const announce = (path: string, timeline: Timeline, revision: string, canUndo: boolean) =>
  window.dispatchEvent(new CustomEvent("rw-timeline-saved", { detail: { path, timeline, revision, canUndo } }));

export async function loadTimeline(path: string | null) {
  if (path !== tx.path) setTx(blank(path));
  if (!path) return;
  try {
    const got = await transcript.timeline(path);
    if (tx.path !== path) return;
    setTx({ timeline: got.timeline, revision: got.revision, loaded: true, error: null });
  } catch (e) {
    if (tx.path === path) setTx({ loaded: true, error: e as BridgeError });
  }
}

export async function loadWords(source: string) {
  const path = tx.path;
  if (!path || tx.words[source] || tx.wordErrors[source]) return;
  try {
    const words = await transcript.words(path, source);
    if (tx.path === path) setTx("words", source, words);
  } catch (e) {
    if (tx.path === path) setTx("wordErrors", source, e as BridgeError);
  }
}

createRoot(() => {
  // Another dock saved the edit: take its copy.
  window.addEventListener("rw-timeline-saved", (ev) => {
    const d = (ev as CustomEvent<{ path: string; timeline: Timeline; revision: string }>).detail;
    if (d && d.path === tx.path && d.revision !== tx.revision) setTx({ timeline: d.timeline, revision: d.revision, canUndo: false });
  });
  // The chat (or another window) wrote the file.
  void onTimelineChanged((e) => {
    if (e.path === tx.path && e.revision !== tx.revision) void loadTimeline(tx.path);
  }).catch(() => {});
});

/* ------------------------------------------------------------ cutting */

function plural(n: number, one: string) {
  return `${n} ${one}${n === 1 ? "" : "s"}`;
}
const secs = (s: number) => `${s < 10 ? s.toFixed(1) : Math.round(s)} s`;

/** Cut source ranges out of `item`'s run and save. `what` names it for the notice. */
export async function cutRanges(item: string, ranges: [number, number][], what: string): Promise<boolean> {
  const path = tx.path;
  if (!path || !ranges.length || tx.busy) return false;
  setTx({ busy: true, cutError: null, notice: null });
  try {
    const done = await transcript.cut(path, item, ranges, tx.revision);
    if (tx.path !== path) return false;
    // Undo is offered as the engine answered: the cut kept the edit before it as a version.
    setTx({ timeline: done.timeline, revision: done.revision, busy: false, canUndo: done.can_undo, review: null, notice: [`Cut ${what}: ${secs(done.removed)} shorter.`, done.not_kept].filter(Boolean).join(" ") });
    announce(path, done.timeline, done.revision, done.can_undo);
    return true;
  } catch (e) {
    const err = e as BridgeError;
    setTx({ busy: false, cutError: err });
    // Someone else saved first: show their edit, so the next cut starts from it.
    if (err.title === "The edit changed since you opened it") void loadTimeline(path);
    return false;
  }
}

export async function undoCut() {
  const path = tx.path;
  if (!path || tx.busy) return;
  setTx({ busy: true, cutError: null });
  try {
    const got = await transcript.undo(path);
    if (tx.path !== path) return;
    setTx({ timeline: got.timeline, revision: got.revision, busy: false, canUndo: false, notice: "Undone." });
    if (got.timeline && got.revision) announce(path, got.timeline, got.revision, got.can_undo);
  } catch (e) {
    setTx({ busy: false, cutError: e as BridgeError });
  }
}

/** Ask for filler words or long pauses in the run, and show them for review before anything is cut. */
export async function startReview(kind: "filler" | "silence", run: Piece[], words: ShownWord[], threshold: number) {
  const path = tx.path;
  const source = run[0]?.source;
  if (!path || !source || tx.busy) return;
  setTx({ busy: true, cutError: null, notice: null });
  try {
    const found = await transcript.suggest(path, source, kind, kind === "silence" ? threshold : null);
    if (tx.path !== path) return;
    // Only what is still in this run (earlier cuts took the rest), judged by its middle like the words:
    // a cut snapped to a frame can leave a millisecond of a removed word's edge in the piece beside it.
    const inRun = found.filter((g) => run.some((p) => (g.s + g.e) / 2 >= p.inn && (g.s + g.e) / 2 < p.out));
    const ctx = (g: CutSuggestion, dir: -1 | 1) => {
      const near = dir < 0 ? words.filter((w) => w.e <= g.s + 1e-6).slice(-4) : words.filter((w) => w.s >= g.e - 1e-6).slice(0, 4);
      return near.map((w) => w.w).join(" ");
    };
    setTx({ busy: false, review: { kind, threshold, items: inRun.map((g) => ({ ...g, on: true, before: ctx(g, -1), after: ctx(g, 1) })) } });
  } catch (e) {
    setTx({ busy: false, cutError: e as BridgeError });
  }
}

export async function applyReview(item: string) {
  const r = tx.review;
  if (!r) return;
  const chosen = r.items.filter((g) => g.on);
  if (!chosen.length) return setTx("review", null);
  const what = r.kind === "filler" ? plural(chosen.length, "filler word") : plural(chosen.length, "pause");
  await cutRanges(item, chosen.map((g) => [g.s, g.e] as [number, number]), what);
}

export { plural, secs };
