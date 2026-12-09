// What changed between two versions of the edit, in a few words (0.9.0): Undo says what it took back
// ("Undid: Split walkthrough.mov") and Redo what it put back, so a change is never taken back
// without a word. The words come from comparing the two timelines, so they name a change made here,
// by the chat or by the Transcript panel alike.
import type { Timeline, TlItem, TlTrack } from "../engine/timeline";
import { dur, endOf, EPS } from "./editops";

const base = (p: string) => p.split(/[\\/]/).pop() ?? p;
/** An item as the user knows it: a clip's or picture's file name, a title's words. */
function nameOf(it: TlItem): string {
  if (it.kind === "title") {
    const t = it.text.trim();
    return t ? `the title "${t.length > 24 ? `${t.slice(0, 23)}…` : t}"` : "a title";
  }
  return base(it.source);
}
const items = (tl: Timeline) => new Map(tl.tracks.flatMap((tr) => tr.items.map((it) => [it.id, { it, tr }] as const)));
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
const near = (a: number, b: number) => Math.abs(a - b) < EPS * 10;

/**
 * Of these items, one for each thing the user sees: a clip and its linked sound are one. The
 * picture is named before its sound.
 */
function things(list: { it: TlItem; tr: TlTrack }[]): TlItem[] {
  const ids = new Set(list.map((x) => x.it.id));
  const out: TlItem[] = [];
  const seen = new Set<string>();
  for (const { it } of [...list].sort((a, b) => Number(b.tr.kind === "video") - Number(a.tr.kind === "video"))) {
    if (seen.has(it.id)) continue;
    seen.add(it.id);
    if (it.kind === "clip" && it.link && ids.has(it.link)) seen.add(it.link);
    out.push(it);
  }
  return out;
}
/** "walkthrough.mov", "walkthrough.mov and music.mp3", or "3 clips" when there are more. */
function named(list: TlItem[]): string {
  if (list.length === 1) return nameOf(list[0]);
  if (list.length === 2) return `${nameOf(list[0])} and ${nameOf(list[1])}`;
  const kinds = new Set(list.map((it) => it.kind));
  const word = kinds.size === 1 ? ({ clip: "clips", title: "titles", image: "pictures" } as const)[list[0].kind] : "items";
  return `${list.length} ${word}`;
}

/** What changed from `a` to `b`, as a short phrase starting with a verb ("Split walkthrough.mov"). */
export function describeChange(a: Timeline | null, b: Timeline | null): string {
  if (!a || !b) return a ? "Remove the edit" : "Start the edit";
  // Tracks: added, removed, renamed, muted, locked.
  const ta = new Map(a.tracks.map((t) => [t.id, t]));
  const tb = new Map(b.tracks.map((t) => [t.id, t]));
  const addedT = b.tracks.filter((t) => !ta.has(t.id));
  const removedT = a.tracks.filter((t) => !tb.has(t.id));
  if (addedT.length === 1 && !removedT.length) return `Add ${addedT[0].kind === "video" ? "a video" : "an audio"} track`;
  if (removedT.length === 1 && !addedT.length) return `Remove track ${removedT[0].name}`;
  for (const t of b.tracks) {
    const o = ta.get(t.id);
    if (!o) continue;
    if (o.name !== t.name) return `Rename ${o.name} to ${t.name}`;
    if (o.muted !== t.muted) return `${t.muted ? "Mute" : "Unmute"} ${t.name}`;
    if (o.locked !== t.locked) return `${t.locked ? "Lock" : "Unlock"} ${t.name}`;
  }
  // Markers.
  if (b.markers.length === a.markers.length + 1) return "Add a marker";
  if (b.markers.length === a.markers.length - 1) return "Remove a marker";
  if (!same(a.markers, b.markers)) {
    const moved = a.markers.some((m, i) => !near(m.at, b.markers[i]?.at ?? m.at));
    return moved ? "Move a marker" : "Change a marker";
  }
  // Items.
  const ia = items(a);
  const ib = items(b);
  const added = [...ib.values()].filter((x) => !ia.has(x.it.id));
  const removed = [...ia.values()].filter((x) => !ib.has(x.it.id));
  // Changed: the item itself, or the track it is on.
  const changed = [...ib.values()].filter((x) => ia.has(x.it.id) && (!same(ia.get(x.it.id)!.it, x.it) || ia.get(x.it.id)!.tr.id !== x.tr.id));
  if (!added.length && !removed.length && !changed.length) return "No change";
  // Split: each new item continues one that now ends where it starts, from the same file.
  if (
    added.length &&
    !removed.length &&
    added.every(({ it }) =>
      changed.some(({ it: l }) => l.kind === it.kind && (l.kind === "title" || (it.kind !== "title" && l.source === it.source)) && near(endOf(l), it.at)),
    )
  ) {
    const halves = changed.filter(({ it: l }) => added.some(({ it }) => near(endOf(l), it.at)));
    return `Split ${named(things(halves))}`;
  }
  if (removed.length && !added.length) {
    // The rest moved up: a ripple delete.
    const rippled = changed.length > 0 && changed.every(({ it }) => !near(ia.get(it.id)!.it.at, it.at));
    return `${rippled ? "Ripple delete" : "Delete"} ${named(things(removed))}`;
  }
  if (added.length && !removed.length && !changed.length) {
    const what = things(added);
    if (what.length === 1 && what[0].kind === "title") return "Add a title";
    if (what.length === 1 && what[0].kind === "image") return `Add the picture ${nameOf(what[0])}`;
    return `Add ${named(what)}`;
  }
  if (added.length || removed.length) return `Change ${named(things([...added, ...removed, ...changed]))}`;
  // Only changes to items that were there before.
  const pairs = changed.map(({ it, tr }) => ({ was: ia.get(it.id)!, it, tr }));
  const keys = new Set(pairs.flatMap(({ was, it }) => Object.keys(it).filter((k) => !same((was.it as unknown as Record<string, unknown>)[k], (it as unknown as Record<string, unknown>)[k]))));
  const list = things(changed);
  const one = named(list);
  const only = (...ks: string[]) => [...keys].every((k) => ks.includes(k));
  if (only("at")) return `Move ${one}`;
  if (only("transition_in")) {
    const on = pairs.some(({ it }) => it.kind === "clip" && it.transition_in);
    return on ? `Add a dissolve to ${one}` : `Remove the dissolve from ${one}`;
  }
  if (only("in", "out") && pairs.every(({ was, it }) => it.kind === "clip" && was.it.kind === "clip" && near(it.in - was.it.in, it.out - was.it.out))) return `Slip ${one}`;
  if (only("in", "out", "at", "duration")) {
    // Two neighbours: the first keeps its start, the second its end, and the cut where they meet moved.
    if (list.length === 2) {
      const [x, y] = [...list].sort((p, q) => p.at - q.at);
      const [wx, wy] = [ia.get(x.id)!.it, ia.get(y.id)!.it];
      if (near(wx.at, x.at) && near(endOf(wy), endOf(y)) && near(endOf(x), y.at) && !near(endOf(wx), endOf(x))) return "Roll the cut";
    }
    const moved = pairs.filter(({ was, it }) => !near(was.it.at, it.at) && near(dur(was.it), dur(it)));
    return moved.length && moved.length < pairs.length ? `Ripple trim ${named(things(pairs.filter((p) => !moved.includes(p))))}` : `Trim ${one}`;
  }
  if (only("volume_db")) return `Change ${one}'s volume`;
  if (only("muted")) return `${pairs.every(({ it }) => it.kind === "clip" && it.muted) ? "Mute" : "Unmute"} ${one}`;
  if (only("speed")) return `Change ${one}'s speed`;
  if (only("effects")) return `Change ${one}'s look`;
  if (only("text", "sub")) return `Change ${one}'s words`;
  return `Change ${one}`;
}
