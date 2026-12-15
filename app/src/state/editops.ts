// The edit's operations, as pure functions: each takes a timeline and returns a new one, so the
// Edit dock can preview a drag by running the operation again on every pointer move and commit
// the last result. No Solid here. Times are seconds, snapped to the timeline's frames.
//
// Rules kept by every operation (docs/TIMELINE.md section 2):
// - items on one track never overlap, except a clip with a dissolve, which overlaps the clip
//   before it by exactly the dissolve's duration (B.at = A.end - d);
// - a clip covers at .. at + (out - in) / speed; in >= 0 and, when the source's length is known,
//   out <= that length;
// - locked tracks are never changed.
import type { Timeline, TlClip, TlImage, TlItem, TlMarker, TlTrack } from "../engine/timeline";

export const EPS = 1e-4;
/** What an operation may need to know about the media: a source's length in seconds, when known. */
export interface Ctx {
  srcDur: (source: string) => number | undefined;
}
export const NO_CTX: Ctx = { srcDur: () => undefined };

/* ------------------------------------------------------------ time */

/** 29.97 means 30000/1001, 23.976 means 24000/1001, 59.94 means 60000/1001. */
export function fpsExact(fps: number): number {
  for (const n of [24, 30, 60, 120]) if (Math.abs(fps - (n * 1000) / 1001) < 0.006) return (n * 1000) / 1001;
  return fps > 0 ? fps : 30;
}
export const frame = (tl: Timeline) => 1 / fpsExact(tl.fps);
const r6 = (x: number) => Math.round(x * 1e6) / 1e6;
/** A time on the timeline's frame grid. */
export function snapT(tl: Timeline, t: number): number {
  const f = fpsExact(tl.fps);
  return r6(Math.round(t * f) / f);
}
export const dur = (it: TlItem) => (it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration);
export const endOf = (it: TlItem) => it.at + dur(it);
export const total = (tl: Timeline) => tl.tracks.reduce((m, tr) => tr.items.reduce((a, it) => Math.max(a, endOf(it)), m), 0);

/** Timecode hh:mm:ss:ff at the timeline's rate (frames counted at the rounded rate, like a non-drop display). */
export function tc(tl: Timeline | null, t: number): string {
  return tcAt(tl?.fps ?? 30, t);
}
/** Timecode hh:mm:ss:ff at a rate (the player counts the edit's preview with it, as the Edit dock does). */
export function tcAt(fps: number, t: number): string {
  const fe = fpsExact(fps);
  const n = Math.round(Math.max(0, t) * fe);
  const r = Math.round(fe);
  const f = n % r;
  const s = Math.floor(n / r);
  const p = (x: number) => String(x).padStart(2, "0");
  return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}:${p(f)}`;
}

/* ------------------------------------------------------------ lookups */

export function find(tl: Timeline, id: string): { track: TlTrack; index: number; item: TlItem } | null {
  for (const track of tl.tracks) {
    const index = track.items.findIndex((i) => i.id === id);
    if (index >= 0) return { track, index, item: track.items[index] };
  }
  return null;
}
export const trackOf = (tl: Timeline, id: string) => find(tl, id)?.track ?? null;
/** Its linked partner (a video clip's sound, or the other way round), when there is one. */
export function partner(tl: Timeline, it: TlItem): TlClip | null {
  if (it.kind !== "clip" || !it.link) return null;
  const p = find(tl, it.link)?.item;
  return p && p.kind === "clip" ? p : null;
}
/** The ids and their linked partners. */
export function withPartners(tl: Timeline, ids: Iterable<string>): string[] {
  const out = new Set<string>();
  for (const id of ids) {
    const f = find(tl, id);
    if (!f) continue;
    out.add(id);
    const p = partner(tl, f.item);
    if (p && !trackOf(tl, p.id)?.locked) out.add(p.id);
  }
  return [...out];
}
/** Two items line up in time (a clip and its sound, as dropped). */
const aligned = (a: TlItem, b: TlItem) => Math.abs(a.at - b.at) < EPS && Math.abs(dur(a) - dur(b)) < EPS;

export function allIds(tl: Timeline): Set<string> {
  return new Set(tl.tracks.flatMap((t) => t.items.map((i) => i.id)));
}
/** A fresh id like clip-12 or title-3. */
export function newId(tl: Timeline, prefix: string, taken: Set<string> = allIds(tl)): string {
  let n = taken.size + 1;
  while (taken.has(`${prefix}-${n}`)) n++;
  taken.add(`${prefix}-${n}`);
  return `${prefix}-${n}`;
}

/** Video tracks top to bottom (highest first), then audio tracks A1 down, as the dock draws them. */
export function shownTracks(tl: Timeline): TlTrack[] {
  return [...tl.tracks.filter((t) => t.kind === "video").reverse(), ...tl.tracks.filter((t) => t.kind === "audio")];
}

const sortItems = (t: TlTrack) => t.items.sort((a, b) => a.at - b.at || a.id.localeCompare(b.id));

/** Sort, round, and keep dissolves and links honest after an operation. */
export function normalize(tl: Timeline): Timeline {
  const ids = allIds(tl);
  for (const t of tl.tracks) {
    for (const it of t.items) {
      it.at = r6(Math.max(0, it.at));
      if (it.kind === "clip") {
        it.in = r6(Math.max(0, it.in));
        it.out = r6(it.out);
        if (it.link && !ids.has(it.link)) it.link = null;
      } else it.duration = r6(it.duration);
    }
    sortItems(t);
    for (let i = 0; i < t.items.length; i++) {
      const b = t.items[i];
      if (b.kind !== "clip" || !b.transition_in) continue;
      const a = t.items[i - 1];
      const overlap = a ? endOf(a) - b.at : 0;
      if (!a || a.kind !== "clip" || overlap < EPS) b.transition_in = null;
      else b.transition_in = { ...b.transition_in, duration: r6(overlap) };
    }
  }
  tl.markers.sort((a, b) => a.at - b.at);
  return tl;
}

/* ------------------------------------------------------------ making room */

/** Overwrite: clear [a, b) on a track, trimming, splitting or removing what is there (except `keep`). */
function clearRange(tl: Timeline, track: TlTrack, a: number, b: number, keep: Set<string>, taken: Set<string>) {
  const out: TlItem[] = [];
  for (const it of track.items) {
    const s = it.at;
    const e = endOf(it);
    if (keep.has(it.id) || e <= a + EPS || s >= b - EPS) {
      out.push(it);
      continue;
    }
    if (s >= a - EPS && e <= b + EPS) continue; // covered: removed
    if (s < a && e > b) {
      const left = cutEnd(it, a);
      const right = cutStart(structuredClone(it), b);
      right.id = newId(tl, it.kind, taken);
      if (right.kind === "clip") right.link = null;
      out.push(left, right);
      continue;
    }
    out.push(s < a ? cutEnd(it, a) : cutStart(it, b));
  }
  track.items = out;
}
/** The item ends at t (t inside it). */
function cutEnd<T extends TlItem>(it: T, t: number): T {
  if (it.kind === "clip") it.out = it.in + (t - it.at) * (it.speed || 1);
  else it.duration = t - it.at;
  return it;
}
/** The item starts at t (t inside it); a cut start has no dissolve. */
function cutStart<T extends TlItem>(it: T, t: number): T {
  if (it.kind === "clip") {
    it.in = it.in + (t - it.at) * (it.speed || 1);
    it.transition_in = null;
  } else it.duration = endOf(it) - t;
  it.at = t;
  return it;
}

/**
 * Shift everything that starts at or after `from` by `delta`, on the given tracks (unlocked ones).
 * A track where the shift would overlap something that stays is left alone, so nothing collides.
 */
function shiftAfter(tracks: TlTrack[], from: number, delta: number, except: Set<string> = new Set()) {
  if (Math.abs(delta) < EPS) return;
  for (const t of tracks) {
    if (t.locked) continue;
    const moving = t.items.filter((i) => !except.has(i.id) && i.at >= from - EPS);
    if (!moving.length) continue;
    if (delta < 0) {
      const lo = from + delta;
      const blocked = t.items.some((i) => !moving.includes(i) && !except.has(i.id) && endOf(i) > lo + EPS && i.at < from - EPS);
      if (blocked) continue;
    }
    for (const i of moving) i.at += delta;
  }
}

/* ------------------------------------------------------------ move */

export interface MoveResult {
  tl: Timeline;
  /** The track each moved item ended on. */
  placed: Record<string, string>;
}
/**
 * Move items by dt seconds and `shift` tracks (positive is up for video, down for audio, in the
 * order the dock draws them), overwriting what they land on. `ids` should already hold partners.
 */
export function moveItems(src: Timeline, ids: string[], dt: number, shift: number, primary: string | null = null): MoveResult {
  if (Math.abs(dt) < EPS && !shift) return { tl: src, placed: {} };
  const tl = structuredClone(src);
  const moving = ids.map((id) => find(tl, id)).filter((f): f is NonNullable<typeof f> => !!f && !f.track.locked);
  if (!moving.length) return { tl: src, placed: {} };
  const minAt = Math.min(...moving.map((m) => m.item.at));
  dt = Math.max(dt, -minAt);
  const prim = moving.find((m) => m.item.id === primary) ?? moving[0];
  const kindOf = prim.track.kind;
  const order = shownTracks(tl).filter((t) => t.kind === kindOf);
  // Clamp the track shift so every moved item of that kind stays on a track of its kind.
  const idx = moving.filter((m) => m.track.kind === kindOf).map((m) => order.indexOf(m.track));
  shift = Math.max(-Math.min(...idx), Math.min(order.length - 1 - Math.max(...idx), shift));
  const keep = new Set(moving.map((m) => m.item.id));
  const taken = allIds(tl);
  const placed: Record<string, string> = {};
  const landing: { item: TlItem; track: TlTrack }[] = [];
  for (const m of moving) {
    m.track.items = m.track.items.filter((i) => i.id !== m.item.id);
    let dest = m.track;
    if (m.track.kind === kindOf && shift) {
      const to = order[order.indexOf(m.track) + shift];
      if (to && !to.locked) dest = to;
    }
    m.item.at = snapT(tl, m.item.at + dt);
    landing.push({ item: m.item, track: dest });
  }
  for (const l of landing) clearRange(tl, l.track, l.item.at, endOf(l.item), keep, taken);
  for (const l of landing) {
    l.track.items.push(l.item);
    placed[l.item.id] = l.track.id;
  }
  // A moved clip keeps its dissolve only if it still lands overlapping the clip before it.
  for (const l of landing) if (l.item.kind === "clip" && l.item.transition_in && Math.abs(dt) > EPS) l.item.transition_in = null;
  return { tl: normalize(tl), placed };
}

/* ------------------------------------------------------------ trim, ripple, roll, slip */

export type Edge = "start" | "end";
/** Where an edge may go: bounded by the source, a frame of length, and (without ripple) the neighbours. */
function edgeBounds(tl: Timeline, track: TlTrack, it: TlItem, edge: Edge, ctx: Ctx, ripple: boolean): [number, number] {
  const f = frame(tl);
  const i = track.items.indexOf(it);
  const prev = track.items[i - 1];
  const next = track.items[i + 1];
  const sp = it.kind === "clip" ? it.speed || 1 : 1;
  if (edge === "start") {
    let lo = 0;
    if (it.kind === "clip") lo = Math.max(lo, it.at - it.in / sp);
    if (!ripple && prev) lo = Math.max(lo, endOf(prev) - (it.kind === "clip" && it.transition_in ? it.transition_in.duration : 0));
    // A ripple trim of the start keeps `at` and moves `in`: the same source bound applies.
    return [lo, endOf(it) - f];
  }
  let hi = Number.POSITIVE_INFINITY;
  if (it.kind === "clip") {
    const len = ctx.srcDur(it.source);
    if (len !== undefined) hi = Math.min(hi, it.at + (len - it.in) / sp);
  }
  if (!ripple && next) hi = Math.min(hi, next.at + (next.kind === "clip" && next.transition_in ? next.transition_in.duration : 0));
  return [it.at + f, hi];
}

/**
 * Trim an item's edge to time t. With `ripple`, the items after it move to close or open the gap
 * (an extended start keeps the item where it is and pushes the rest later). Its linked partner,
 * when it lines up, is trimmed the same way.
 */
export function trim(src: Timeline, id: string, edge: Edge, t: number, ctx: Ctx, ripple = false): Timeline {
  const tl = structuredClone(src);
  const f = find(tl, id);
  if (!f || f.track.locked) return src;
  const it = f.item;
  const mate = partner(tl, it);
  const both = mate && aligned(it, mate) && !trackOf(tl, mate.id)?.locked ? [it, mate] : [it];
  const [lo, hi] = both.map((x) => edgeBounds(tl, trackOf(tl, x.id)!, x, edge, ctx, ripple)).reduce((a, b) => [Math.max(a[0], b[0]), Math.min(a[1], b[1])]);
  t = snapT(tl, Math.max(lo, Math.min(hi, t)));
  const oldEnd = endOf(it);
  if (edge === "start") {
    const delta = t - it.at;
    if (Math.abs(delta) < EPS) return src;
    for (const x of both) {
      if (ripple) {
        // The head is trimmed in the source; the item stays put and everything after follows.
        if (x.kind === "clip") x.in += delta * (x.speed || 1);
        else x.duration -= delta;
      } else cutStartKeep(x, t);
    }
    if (ripple) shiftAfter(tl.tracks, oldEnd - EPS, -delta, new Set(both.map((x) => x.id)));
  } else {
    const delta = t - oldEnd;
    if (Math.abs(delta) < EPS) return src;
    if (ripple) shiftAfter(tl.tracks, oldEnd - EPS, delta, new Set(both.map((x) => x.id)));
    for (const x of both) cutEnd(x, t);
  }
  return normalize(tl);
}
/** Like cutStart, but keeps the dissolve (its overlap is recomputed by normalize). */
function cutStartKeep(it: TlItem, t: number) {
  if (it.kind === "clip") it.in = it.in + (t - it.at) * (it.speed || 1);
  else it.duration = endOf(it) - t;
  it.at = t;
}

/** The cut on a track at about time t: the item ending there and the one starting there. */
export function cutAt(track: TlTrack, t: number, tol: number): { a: TlItem; b: TlItem } | null {
  for (let i = 1; i < track.items.length; i++) {
    const a = track.items[i - 1];
    const b = track.items[i];
    const gap = b.at - endOf(a);
    const mid = b.kind === "clip" && b.transition_in ? b.at + b.transition_in.duration / 2 : b.at;
    if (gap <= EPS && Math.abs(mid - t) <= tol) return { a, b };
  }
  return null;
}

/** Roll the cut between A and B to time t: A's end and B's start move together; nothing else moves. */
export function roll(src: Timeline, aId: string, bId: string, t: number, ctx: Ctx): Timeline {
  const tl = structuredClone(src);
  const fa = find(tl, aId);
  const fb = find(tl, bId);
  if (!fa || !fb || fa.track !== fb.track || fa.track.locked) return src;
  const pairs: [TlItem, TlItem][] = [[fa.item, fb.item]];
  const pa = partner(tl, fa.item);
  const pb = partner(tl, fb.item);
  if (pa && pb && trackOf(tl, pa.id) === trackOf(tl, pb.id) && !trackOf(tl, pa.id)!.locked && aligned(pa, fa.item) && aligned(pb, fb.item)) pairs.push([pa, pb]);
  const fr = frame(tl);
  const cut = fb.item.at;
  // Bounds on how far the cut moves: each side keeps a frame, B's in stays >= 0, A's out stays in its source.
  let lo = Number.NEGATIVE_INFINITY;
  let hi = Number.POSITIVE_INFINITY;
  for (const [a, b] of pairs) {
    lo = Math.max(lo, a.at + fr - endOf(a));
    hi = Math.min(hi, endOf(b) - fr - b.at);
    if (b.kind === "clip") lo = Math.max(lo, -b.in / (b.speed || 1));
    if (a.kind === "clip") {
      const len = ctx.srcDur(a.source);
      if (len !== undefined) hi = Math.min(hi, (len - a.out) / (a.speed || 1));
    }
  }
  if (lo > hi) return src;
  const delta = snapT(tl, cut + Math.max(lo, Math.min(hi, t - cut))) - cut;
  if (Math.abs(delta) < EPS) return src;
  for (const [a, b] of pairs) {
    cutEnd(a, endOf(a) + delta);
    cutStartKeep(b, b.at + delta);
  }
  return normalize(tl);
}

/** Slip: the clip shows a different part of its source; it stays where it is, as long as it is. */
export function slip(src: Timeline, id: string, sourceDelta: number, ctx: Ctx): Timeline {
  const tl = structuredClone(src);
  const f = find(tl, id);
  if (!f || f.track.locked || f.item.kind !== "clip") return src;
  const it = f.item;
  const mate = partner(tl, it);
  const both = mate && aligned(it, mate) && mate.source === it.source && !trackOf(tl, mate.id)?.locked ? [it, mate] : [it];
  let lo = -it.in;
  let hi = Number.POSITIVE_INFINITY;
  const len = ctx.srcDur(it.source);
  if (len !== undefined) hi = len - it.out;
  const d = Math.max(lo, Math.min(hi, sourceDelta));
  if (Math.abs(d) < EPS) return src;
  const fe = fpsExact(tl.fps);
  const q = Math.round(d * fe) / fe;
  for (const x of both) {
    x.in = r6(x.in + q);
    x.out = r6(x.out + q);
  }
  return normalize(tl);
}

/* ------------------------------------------------------------ split, delete */

/**
 * Split at time t. `ids` picks the items (a split item's linked partner is split too); null splits
 * everything under t on unlocked tracks. Returns the timeline and the ids of the new right halves.
 */
export function split(src: Timeline, ids: string[] | null, t: number): { tl: Timeline; made: string[] } {
  const tl = structuredClone(src);
  t = snapT(tl, t);
  const fr = frame(tl);
  const under = (it: TlItem) => it.at + fr - EPS <= t && endOf(it) - fr + EPS >= t;
  let pick = tl.tracks.filter((tr) => !tr.locked).flatMap((tr) => tr.items.filter(under));
  if (ids) {
    const want = new Set(withPartners(tl, ids));
    pick = pick.filter((i) => want.has(i.id));
  }
  if (!pick.length) return { tl: src, made: [] };
  const taken = allIds(tl);
  const rightOf = new Map<string, TlItem>();
  for (const it of pick) {
    const tr = trackOf(tl, it.id)!;
    const right = cutStart(structuredClone(it), t);
    right.id = newId(tl, it.kind, taken);
    cutEnd(it, t);
    tr.items.push(right);
    rightOf.set(it.id, right);
  }
  // The right halves of a clip and its sound are partners; a half whose partner was not split has none.
  for (const [leftId, right] of rightOf) {
    if (right.kind !== "clip") continue;
    const left = find(tl, leftId)!.item as TlClip;
    right.link = left.link && rightOf.get(left.link) ? rightOf.get(left.link)!.id : null;
  }
  return { tl: normalize(tl), made: [...rightOf.values()].map((r) => r.id) };
}

/** Delete items. With `ripple`, the gap each leaves closes on every unlocked track that is clear there. */
export function remove(src: Timeline, ids: string[], ripple = false): Timeline {
  const tl = structuredClone(src);
  const gone = new Set(ids.filter((id) => !trackOf(tl, id)?.locked));
  if (!gone.size) return src;
  const ranges: [number, number][] = [];
  for (const t of tl.tracks) {
    for (const it of t.items) if (gone.has(it.id)) ranges.push([it.at, endOf(it)]);
    t.items = t.items.filter((i) => !gone.has(i.id));
  }
  if (ripple) {
    // Merge the ranges, then close each gap from the latest one back.
    ranges.sort((a, b) => a[0] - b[0]);
    const merged: [number, number][] = [];
    for (const r of ranges) {
      const last = merged[merged.length - 1];
      if (last && r[0] <= last[1] + EPS) last[1] = Math.max(last[1], r[1]);
      else merged.push([...r]);
    }
    for (const [a, b] of merged.reverse()) {
      for (const t of tl.tracks) {
        if (t.locked) continue;
        const busy = t.items.some((i) => endOf(i) > a + EPS && i.at < b - EPS);
        if (busy) continue;
        // Close the gap only where it is a real gap: nothing may sit in [a, b) on that track.
        for (const i of t.items) if (i.at >= b - EPS) i.at -= b - a;
      }
    }
  }
  return normalize(tl);
}

/* ------------------------------------------------------------ dissolves */

/** The clip before B on its track, when it touches or overlaps B (a cut where a dissolve can go). */
export function before(tl: Timeline, bId: string): TlClip | null {
  const f = find(tl, bId);
  if (!f) return null;
  const a = f.track.items[f.index - 1];
  return a && a.kind === "clip" && endOf(a) >= f.item.at - EPS ? a : null;
}

/** The longest dissolve possible at the cut into B: spare footage at B's head and A's tail. */
export function maxDissolve(tl: Timeline, bId: string, ctx: Ctx): number {
  const f = find(tl, bId);
  const a = before(tl, bId);
  if (!f || !a || f.item.kind !== "clip") return 0;
  const b = f.item;
  const cur = b.transition_in?.duration ?? 0;
  const headB = b.in / (b.speed || 1);
  const lenA = ctx.srcDur(a.source);
  const tailA = lenA === undefined ? 0 : Math.max(0, (lenA - a.out) / (a.speed || 1));
  const fr = frame(tl);
  return Math.max(0, Math.min(cur + headB + tailA, dur(a) - fr + cur, dur(b) - fr));
}

/**
 * Set the dissolve into clip B to d seconds (0 removes it). The overlap with the clip before comes
 * from B's head first (its spare footage before `in`), then from A's tail. Its linked sound, when it
 * sits at the same cut on its own track, gets the same crossfade.
 */
export function dissolve(src: Timeline, bId: string, d: number, ctx: Ctx): Timeline {
  let tl = structuredClone(src);
  const f = find(tl, bId);
  if (!f || f.track.locked || f.item.kind !== "clip" || !before(tl, bId)) return src;
  const mate = partner(tl, f.item);
  const mateA = mate ? before(tl, mate.id) : null;
  const a0 = before(tl, bId)!;
  setOverlap(tl, bId, d, ctx);
  const got = (find(tl, bId)!.item as TlClip).transition_in?.duration ?? 0;
  if (mate && mateA && a0.link === mateA.id && !trackOf(tl, mate.id)?.locked) setOverlap(tl, mate.id, got, ctx);
  return normalize(tl);
}
function setOverlap(tl: Timeline, bId: string, d: number, ctx: Ctx): Timeline {
  const b = find(tl, bId)!.item as TlClip;
  const a = before(tl, bId);
  if (!a) return tl;
  const fr = frame(tl);
  const most = maxDissolve(tl, bId, ctx);
  d = Math.max(0, Math.min(most, Math.round(d / fr) * fr));
  const o = Math.max(0, endOf(a) - b.at);
  let delta = d - o;
  if (delta > EPS) {
    const headB = b.in / (b.speed || 1);
    const take = Math.min(delta, headB);
    b.at -= take;
    b.in -= take * (b.speed || 1);
    delta -= take;
    if (delta > EPS) a.out += delta * (a.speed || 1);
  } else if (delta < -EPS) {
    const give = -delta;
    b.at += give;
    b.in += give * (b.speed || 1);
  }
  b.transition_in = d > EPS ? { type: "dissolve", duration: r6(d) } : null;
  return tl;
}

/* ------------------------------------------------------------ markers, titles, tracks */

export const MARKER_COLORS = ["blue", "cyan", "green", "purple", "orange", "yellow"];
export function addMarker(src: Timeline, at: number, name?: string): Timeline {
  const tl = structuredClone(src);
  tl.markers.push({ at: snapT(tl, at), name: name ?? `Marker ${tl.markers.length + 1}`, color: "blue" });
  return normalize(tl);
}
export function setMarker(src: Timeline, index: number, patch: Partial<TlMarker>): Timeline {
  const tl = structuredClone(src);
  const m = tl.markers[index];
  if (!m) return src;
  Object.assign(m, patch);
  if (patch.at !== undefined) m.at = snapT(tl, Math.max(0, patch.at));
  return normalize(tl);
}
export function removeMarker(src: Timeline, index: number): Timeline {
  const tl = structuredClone(src);
  tl.markers.splice(index, 1);
  return tl;
}

/** A title at time t on the highest video track free for its length; a new top track when none is. */
export function addTitle(src: Timeline, t: number, trackId?: string, seconds = 3): { tl: Timeline; id: string } {
  let tl = structuredClone(src);
  t = snapT(tl, Math.max(0, t));
  const free = (tr: TlTrack) => !tr.locked && tr.kind === "video" && !tr.items.some((i) => endOf(i) > t + EPS && i.at < t + seconds - EPS);
  let track = trackId ? tl.tracks.find((x) => x.id === trackId && free(x)) : undefined;
  track ??= shownTracks(tl).find(free);
  if (!track) {
    tl = addTrack(tl, "video");
    track = shownTracks(tl)[0];
  }
  const id = newId(tl, "title");
  track.items.push({ id, kind: "title", text: "Your title", sub: "", style: "title", pos: "mc", at: t, duration: seconds, anim: "fade" });
  return { tl: normalize(tl), id };
}

/** A file to put on the edit (0.9.2): an asset dragged from Assets, or music added on an audio track or in the Mixer. */
export interface Placed {
  /** Film-relative, forward slashes: assets/shop/arrival.mp4, music/<sha>.mp3. */
  source: string;
  kind: "video" | "audio" | "image";
  /** Its length; a picture's time on the edit. */
  seconds: number;
  /** A video's sound comes too, on an audio track, linked to the picture. */
  hasAudio?: boolean;
  volumeDb?: number;
}

/**
 * Put a file on the edit at `t`: on `trackId` when it is of the file's kind, unlocked and free there,
 * else on the first such track that is free, else on a new track. A video with sound gets its sound,
 * linked, on an audio track the same way. Returns the edit and the new items' ids.
 */
export function placeSource(src: Timeline, p: Placed, t: number, trackId?: string): { tl: Timeline; ids: string[] } {
  let tl = structuredClone(src);
  t = snapT(tl, Math.max(0, t));
  const seconds = p.seconds > EPS ? p.seconds : 5;
  const taken = allIds(tl);
  const free = (kind: "video" | "audio") => (tr: TlTrack) => !tr.locked && tr.kind === kind && !tr.items.some((i) => endOf(i) > t + EPS && i.at < t + seconds - EPS);
  // Each track is found (or made) first, by id: a track made here clones the edit, so items go in after.
  const trackFor = (kind: "video" | "audio"): string => {
    const ok = free(kind);
    let track = trackId ? tl.tracks.find((x) => x.id === trackId && ok(x)) : undefined;
    track ??= (kind === "video" ? shownTracks(tl) : tl.tracks).find(ok);
    if (track) return track.id;
    const before = new Set(tl.tracks.map((x) => x.id));
    tl = addTrack(tl, kind);
    return tl.tracks.find((x) => !before.has(x.id))!.id;
  };
  const kinds: ("video" | "audio")[] = p.kind === "audio" ? ["audio"] : p.kind === "image" || !p.hasAudio ? ["video"] : ["video", "audio"];
  const on = kinds.map(trackFor).map((id) => tl.tracks.find((x) => x.id === id)!);
  const ids: string[] = [];
  if (p.kind === "image") {
    const id = newId(tl, "image", taken);
    ids.push(id);
    const img: TlImage = { id, kind: "image", source: p.source, at: t, duration: seconds, x: 0, y: 0, w: tl.width, h: tl.height, opacity: 1 };
    on[0].items.push(img);
  } else {
    for (let i = 0; i < on.length; i++) ids.push(newId(tl, "clip", taken));
    on.forEach((track, i) => {
      const link = on.length === 2 ? ids[1 - i] : null;
      const c: TlClip = { id: ids[i], kind: "clip", source: p.source, in: 0, out: seconds, at: t, speed: 1, volume_db: p.volumeDb ?? 0, muted: false, link, transition_in: null, effects: {} };
      track.items.push(c);
    });
  }
  return { tl: normalize(tl), ids };
}

export function addTrack(src: Timeline, kind: "video" | "audio"): Timeline {
  const tl = structuredClone(src);
  const p = kind === "video" ? "V" : "A";
  const names = new Set(tl.tracks.map((t) => t.id));
  let n = tl.tracks.filter((t) => t.kind === kind).length + 1;
  while (names.has(`${p}${n}`)) n++;
  const last = tl.tracks.map((t) => t.kind).lastIndexOf(kind);
  const track: TlTrack = { id: `${p}${n}`, kind, name: `${p}${n}`, muted: false, locked: false, items: [] };
  tl.tracks.splice(last < 0 ? (kind === "video" ? 0 : tl.tracks.length) : last + 1, 0, track);
  return tl;
}
/** Remove a track and what is on it (not the last of its kind). */
export function removeTrack(src: Timeline, id: string): Timeline {
  const tl = structuredClone(src);
  const t = tl.tracks.find((x) => x.id === id);
  if (!t || t.locked || tl.tracks.filter((x) => x.kind === t.kind).length < 2) return src;
  tl.tracks = tl.tracks.filter((x) => x !== t);
  return normalize(tl);
}
export function setTrack(src: Timeline, id: string, patch: Partial<Pick<TlTrack, "muted" | "locked" | "name">>): Timeline {
  const tl = structuredClone(src);
  const t = tl.tracks.find((x) => x.id === id);
  if (!t) return src;
  Object.assign(t, patch);
  return tl;
}
/** Change fields of an item (the inspector): times are snapped and the track kept honest. */
export function setItem(src: Timeline, id: string, patch: Record<string, unknown>): Timeline {
  const tl = structuredClone(src);
  const f = find(tl, id);
  if (!f || f.track.locked) return src;
  Object.assign(f.item, patch);
  return normalize(tl);
}

/* ------------------------------------------------------------ snapping and edit points */

/** Times worth snapping to: 0, the playhead, every item edge (but the moving ones) and the markers. */
export function snapPoints(tl: Timeline, exclude: Set<string>, playhead: number): number[] {
  const pts = [0, playhead, ...tl.markers.map((m) => m.at)];
  for (const t of tl.tracks) for (const i of t.items) if (!exclude.has(i.id)) pts.push(i.at, endOf(i));
  return [...new Set(pts.map((p) => r6(p)))].sort((a, b) => a - b);
}
/** The nearest snap point to any of `times` within `tol` seconds: how far to move, and where it snapped. */
export function snapOffset(points: number[], times: number[], tol: number): { delta: number; at: number } | null {
  let best: { delta: number; at: number } | null = null;
  for (const t of times)
    for (const p of points) {
      const d = p - t;
      if (Math.abs(d) <= tol && (!best || Math.abs(d) < Math.abs(best.delta))) best = { delta: d, at: p };
    }
  return best;
}
/** Every edit point (item starts and ends), for Up and Down. */
export function editPoints(tl: Timeline): number[] {
  return snapPoints(tl, new Set(), 0).filter((p, i, a) => i === 0 || p - a[i - 1] > EPS);
}
