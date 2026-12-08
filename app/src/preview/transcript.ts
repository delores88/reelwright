// Edit by transcript in the browser preview (development only, never in the
// app), answered as the host answers it (docs/TIMELINE.md sections 3 and 6,
// rw_studio::transcript):
// - timeline_get / timeline_undo: the sample film's edit, a talking-head take
//   and its sound, a second shot, a lower third and a music bed; every save
//   keeps the previous edit, so Undo goes back one;
// - transcript_words: the take's words with the recognizer's kind of timing
//   (fillers, a few long pauses), and the arrival shot's few words;
// - transcript_suggest: filler words and pauses, by the same rules as Rust;
// - transcript_cut: the same cut as rw_studio::transcript::cut_timeline
//   (the take's run, frame snapping, 0.1 s blips merged, linked sound in
//   sync, ripple that never overlaps, 10 ms fades at sound joins).
// Every call is recorded with its arguments (window.__rwPreview.transcript()).
// ?edit=none: the film has no edit yet. ?words=error: the take has no transcript.
import type { CutSuggestion, Timeline, TlItem, TranscriptWord } from "../engine/transcript";
import { hex64 } from "./slice5";

const TAKE = "assets/shop/walkthrough.mov";
const ARRIVAL = "assets/shop/arrival.mp4";
const FPS = 30;

/** The take as said: words, with [pause] marks for the long breaths. */
const SAID =
  "Okay, so um this is the shelf reset for aisle four. Uh, we start at the top shelf and we work down. You know, the heavy stuff goes low. [2.1] " +
  "I mean, it sounds obvious, but people forget. So first we pull everything off, we wipe the shelf, and we check every tag. Um, each tag has to match the planogram. " +
  "If it doesn't, we print a new one at the counter. [1.6] Then we face the products forward, labels out, two fingers from the edge. " +
  "Do you know the fastest way to check it? Stand at the end of the aisle and look down the row. [1.2] That's it. Uh, it takes about twenty minutes a bay.";

/** Word timings as Windows speech gives them: start and end in ms, small gaps, longer after a sentence. */
function takeWords(): TranscriptWord[] {
  const out: TranscriptWord[] = [];
  let t = 2.42;
  let seed = 7;
  const rand = () => ((seed = (seed * 16807) % 2147483647) / 2147483647);
  for (const tok of SAID.split(" ")) {
    const pause = /^\[(\d+(?:\.\d+)?)\]$/.exec(tok);
    if (pause) {
      t += Number(pause[1]);
      continue;
    }
    const letters = tok.replace(/[^A-Za-z']/g, "").length;
    const len = 0.11 + letters * 0.048 + rand() * 0.05;
    const s = Math.round(t * 1000) / 1000;
    const e = Math.round((t + len) * 1000) / 1000;
    out.push({ w: tok, s, e });
    t = e + (/[.?!]$/.test(tok) ? 0.34 : /,$/.test(tok) ? 0.2 : 0.04 + rand() * 0.07);
  }
  return out;
}
const WORDS: Record<string, TranscriptWord[]> = {
  [TAKE]: takeWords(),
  [ARRIVAL]: "Ready when you are the counter opens at nine".split(" ").map((w, i) => ({ w, s: 0.31 + i * 0.3, e: 0.59 + i * 0.3 })),
};

const clip = (id: string, source: string, inn: number, out: number, at: number, link: string | null): TlItem => ({
  id, kind: "clip", source, in: inn, out, at, speed: 1, volume_db: 0, muted: false, link, transition_in: null, effects: {},
});

function sampleTimeline(): Timeline {
  const take = WORDS[TAKE];
  const out = Math.round((take[take.length - 1].e + 0.6) * FPS) / FPS;
  const inn = 2.0;
  const end = out - inn;
  return {
    version: 1, fps: FPS, width: 1920, height: 1080, sample_rate: 48000,
    tracks: [
      { id: "V1", kind: "video", name: "V1", muted: false, locked: false, items: [clip("c1", TAKE, inn, out, 0, "c1a"), clip("c2", ARRIVAL, 0, 4.2, end, "c2a")] },
      { id: "V2", kind: "video", name: "V2", muted: false, locked: false, items: [{ id: "t1", kind: "title", text: "Aisle four", sub: "Shelf reset", style: "lower", pos: "bc", at: 1, duration: 4, anim: "fade" }] },
      { id: "A1", kind: "audio", name: "A1", muted: false, locked: false, items: [clip("c1a", TAKE, inn, out, 0, "c1"), clip("c2a", ARRIVAL, 0, 4.2, end, "c2")] },
      { id: "A2", kind: "audio", name: "Music", muted: false, locked: false, items: [{ ...clip("m1", "assets/music/bed.mp3", 0, 90, 0, null), volume_db: -18 }] },
    ],
    markers: [{ at: 20, name: "Tags", color: "blue" }],
  };
}

const edits: Record<string, { tl: Timeline; versions: Timeline[] }> = {};
const calls: { cmd: string; args: Record<string, unknown>; result?: unknown }[] = [];
const q = () => new URLSearchParams(location.search);
const has = (path: string) => path.endsWith("Shelf Reset Basics") && q().get("edit") !== "none";
const rev = (tl: Timeline) => hex64(JSON.stringify(tl));

function editOf(path: string) {
  if (!edits[path]) edits[path] = { tl: sampleTimeline(), versions: [] };
  return edits[path];
}

const refuse = (kind: string, title: string, detail: string, fix: string) => {
  throw { kind, title, detail, fix };
};

/* ------------------------------------------------------------ suggestions (as Rust) */

const plain = (w: string) => w.toLowerCase().replace(/^[^\p{L}\p{N}']+|[^\p{L}\p{N}']+$/gu, "");
const breaksAfter = (ws: TranscriptWord[], i: number) => /[,.?!;:]$/.test(ws[i].w) || !ws[i + 1] || ws[i + 1].s - ws[i].e >= 0.15;

function fillers(ws: TranscriptWord[]): CutSuggestion[] {
  const single = ["um", "umm", "uh", "uhh", "uhm", "er", "erm", "ah", "ahh"];
  const out: CutSuggestion[] = [];
  for (let i = 0; i < ws.length; i++) {
    const w = plain(ws[i].w);
    if (single.includes(w)) {
      out.push({ s: ws[i].s, e: ws[i].e, text: ws[i].w });
      continue;
    }
    const n = ws[i + 1];
    const pair = n && ((w === "you" && plain(n.w) === "know") || (w === "i" && plain(n.w) === "mean"));
    if (pair && (i === 0 || breaksAfter(ws, i - 1)) && breaksAfter(ws, i + 1) && !/[,.?!]$/.test(ws[i].w)) {
      out.push({ s: ws[i].s, e: n.e, text: `${ws[i].w} ${n.w}` });
      i++;
    }
  }
  return out;
}

function pauses(ws: TranscriptWord[], threshold: number): CutSuggestion[] {
  const t = Math.max(threshold, 0.3);
  const r = (x: number) => Math.round(x * 1e6) / 1e6;
  const out: CutSuggestion[] = [];
  for (let i = 1; i < ws.length; i++) {
    const gap = ws[i].s - ws[i - 1].e;
    if (gap > t && gap - 0.3 > 0.05) out.push({ s: r(ws[i - 1].e + 0.15), e: r(ws[i].s - 0.15), text: `${gap.toFixed(1)} s pause` });
  }
  return out;
}

/* ------------------------------------------------------------ the cut (as Rust's cut_timeline) */

type Target = { track: number; id: string; item: TlItem; audio: boolean; at: number; inn: number; out: number; speed: number; end: number };
const n = (x: unknown, d = 0) => (typeof x === "number" && Number.isFinite(x) ? x : d);
const round = (x: number) => Math.round(x * 1e6) / 1e6 || 0;
const endOf = (i: TlItem) => (i.kind === "clip" ? n(i.at) + (n(i.out) - n(i.in)) / (n(i.speed, 1) || 1) : n(i.at) + n(i.duration));
const shift = (x: number, cuts: [number, number][]) => cuts.reduce((t, [a, b]) => t + Math.min(Math.max(x - a, 0), b - a), 0);

function find(tl: Timeline, id: string): [number, number] | null {
  for (const [t, track] of tl.tracks.entries()) {
    const i = track.items.findIndex((x) => x.id === id);
    if (i >= 0) return [t, i];
  }
  return null;
}

function target(tl: Timeline, [t, i]: [number, number]): Target {
  const item = tl.tracks[t].items[i];
  if (item.kind !== "clip") refuse("transcript", "Only clips have words", "Titles and pictures have no sound to cut.", "Select a clip on the timeline.");
  if (tl.tracks[t].locked) refuse("transcript", "This clip's track is locked", "A locked track is not changed by a cut.", "Unlock the track in the Edit dock, then try again.");
  const speed = n(item.speed, 1) || 1;
  return { track: t, id: item.id, item, audio: tl.tracks[t].kind === "audio", at: n(item.at), inn: n(item.in), out: n(item.out), speed, end: endOf(item) };
}

function runOf(tl: Timeline, [t, i]: [number, number]): [number, number][] {
  const items = tl.tracks[t].items;
  const me = items[i];
  const order = items.map((_, k) => k).filter((k) => items[k].kind === "clip" && items[k].source === me.source && n(items[k].speed, 1) === n(me.speed, 1)).sort((a, b) => n(items[a].at) - n(items[b].at));
  const joined = (a: number, b: number) => Math.abs(endOf(items[a]) - n(items[b].at)) < 1e-3 && n(items[b].in) >= n(items[a].out) - 1e-6;
  let lo = order.indexOf(i);
  let hi = lo;
  while (lo > 0 && joined(order[lo - 1], order[lo])) lo--;
  while (hi + 1 < order.length && joined(order[hi], order[hi + 1])) hi++;
  return order.slice(lo, hi + 1).map((k) => [t, k]);
}

function targetCuts(t: Target, remove: [number, number][]): [number, number][] {
  const frame = 1 / FPS;
  const minKeep = Math.max(0.1, frame) - 1e-6;
  const snap = (x: number) => Math.min(Math.max(Math.round(x * FPS) / FPS, t.inn), t.out);
  const ranges = remove.map(([a, b]) => [snap(Math.min(a, b)), snap(Math.max(a, b))] as [number, number]).filter(([a, b]) => b - a >= frame / 2).sort((x, y) => x[0] - y[0]);
  const merged: [number, number][] = [];
  for (const [a, b] of ranges) {
    const last = merged.at(-1);
    if (last && a - last[1] < minKeep) last[1] = Math.max(last[1], b);
    else merged.push([a, b]);
  }
  if (merged.length && merged[0][0] - t.inn < minKeep) merged[0][0] = t.inn;
  if (merged.length && t.out - merged[merged.length - 1][1] < minKeep) merged[merged.length - 1][1] = t.out;
  return merged.map(([a, b]) => [t.at + (a - t.inn) / t.speed, t.at + (b - t.inn) / t.speed]);
}

function keeps(t: Target, cuts: [number, number][]): [number, number][] {
  const out: [number, number][] = [];
  let from = t.at;
  for (const [a, b] of cuts) {
    if (b <= from || a >= t.end) continue;
    if (a > from) out.push([from, a]);
    from = Math.max(from, b);
  }
  if (from < t.end) out.push([from, t.end]);
  return out.filter(([a, b]) => b - a >= 1e-3);
}

export function cutTimeline(tl: Timeline, item: string, remove: [number, number][]): { removed: number; pieces: number } {
  const pos = find(tl, item);
  if (!pos) refuse("transcript", "That clip is not on the timeline any more", "The edit changed since the words were shown.", "Select the clip again.");
  const targets: Target[] = [];
  const pairs: [number, number | null][] = [];
  let cuts: [number, number][] = [];
  for (const p of runOf(tl, pos!)) {
    const t = target(tl, p);
    cuts.push(...targetCuts(t, remove));
    const link = typeof t.item.link === "string" ? find(tl, t.item.link) : null;
    targets.push(t);
    const i = targets.length - 1;
    if (link && link[0] !== t.track) {
      targets.push(target(tl, link));
      pairs.push([i, i + 1]);
    } else pairs.push([i, null]);
  }
  if (!cuts.length) refuse("transcript", "Nothing to cut there", "The selected words are not inside this clip, or are shorter than a frame.", "Select words in this clip's transcript.");
  cuts = cuts.sort((a, b) => a[0] - b[0]);
  const taken = new Set(tl.tracks.flatMap((t) => t.items.map((i) => i.id)));
  const fresh = (id: string) => {
    const m = /^(.+)-(\d+)$/.exec(id);
    const base = m ? m[1] : id;
    for (let k = 2; ; k++) if (!taken.has(`${base}-${k}`)) return taken.add(`${base}-${k}`), `${base}-${k}`;
  };
  const built = targets.map((t) =>
    keeps(t, cuts).map(([x0, x1], k) => {
      const p: TlItem = structuredClone(t.item);
      p.id = k === 0 ? t.id : fresh(t.id);
      p.in = round(t.inn + (x0 - t.at) * t.speed);
      p.out = round(t.inn + (x1 - t.at) * t.speed);
      p.at = round(x0 - shift(x0, cuts));
      if (k > 0) p.transition_in = null;
      const effects = (p.effects && typeof p.effects === "object" ? p.effects : (p.effects = {})) as Record<string, number>;
      const [joinIn, joinOut] = [x0 > t.at + 1e-9, x1 < t.end - 1e-9];
      if (t.audio) {
        if (joinIn) effects.fade_in = 0.01;
        if (joinOut) effects.fade_out = 0.01;
      } else {
        if (joinIn && "fade_in" in effects) effects.fade_in = 0;
        if (joinOut && "fade_out" in effects) effects.fade_out = 0;
      }
      return p;
    }),
  );
  for (const [i, j] of pairs) {
    if (j === null) continue;
    for (const p of [...built[i], ...built[j]]) p.link = null;
    const used = new Set<number>();
    for (const a of built[i]) {
      let best = -1;
      let most = 1e-6;
      built[j].forEach((b, k) => {
        const o = Math.min(endOf(a), endOf(b)) - Math.max(n(a.at), n(b.at));
        if (!used.has(k) && o > most) [best, most] = [k, o];
      });
      if (best >= 0) {
        used.add(best);
        a.link = built[j][best].id;
        built[j][best].link = a.id;
      }
    }
  }
  const replaced = targets.map((t) => [t.track, t.id, t.at, t.end] as const);
  const fresh_ = new Set(built.flat().map((p) => p.id));
  for (const [ti, track] of tl.tracks.entries()) {
    if (track.locked) continue;
    const next: TlItem[] = [];
    for (const it of track.items) {
      const k = replaced.findIndex(([t, id]) => t === ti && id === it.id);
      if (k >= 0) {
        next.push(...built[k]);
        continue;
      }
      const at = n(it.at);
      const x = replaced.filter(([t, , a, e]) => t === ti && at > a && at < e).reduce((m, [, , , e]) => Math.max(m, e), at);
      const moved = shift(x, cuts);
      next.push(moved > 0 ? { ...it, at: round(at - moved) } : it);
    }
    let prevEnd: number | null = null;
    for (const it of [...next].sort((a, b) => n(a.at) - n(b.at))) {
      if (prevEnd !== null && !fresh_.has(it.id)) {
        const allow = n((it.transition_in as { duration?: number } | null)?.duration);
        if (n(it.at) < prevEnd - allow - 1e-6) it.at = round(prevEnd - allow);
      }
      prevEnd = prevEnd === null ? endOf(it) : Math.max(prevEnd, endOf(it));
    }
    track.items = next;
  }
  for (const m of tl.markers ?? []) m.at = round(m.at - shift(m.at, cuts));
  return { removed: round(cuts.reduce((t, [a, b]) => t + b - a, 0)), pieces: pairs.reduce((t, [i]) => t + built[i].length, 0) };
}

/* ------------------------------------------------------------ answers */

const later = <T>(value: () => T, ms = 120) => new Promise<T>((go, fail) => setTimeout(() => { try { go(value()); } catch (e) { fail(e); } }, ms));

/** The preview's answers; undefined for any other command. */
export function answer(cmd: string, args: Record<string, unknown>): unknown {
  if (!["timeline_get", "timeline_undo", "transcript_words", "transcript_suggest", "transcript_cut"].includes(cmd)) return undefined;
  const path = String(args.path ?? "");
  const call: (typeof calls)[number] = { cmd, args: structuredClone(args) };
  calls.push(call);
  const done = <T>(value: () => T, ms?: number) =>
    later(value, ms).then((r) => {
      call.result = structuredClone(r);
      return r;
    });
  switch (cmd) {
    case "timeline_get":
      return done(() => (has(path) ? { timeline: structuredClone(editOf(path).tl), revision: rev(editOf(path).tl) } : { timeline: null, revision: null }), 60);
    case "timeline_undo":
      return done(() => {
        const e = editOf(path);
        const back = e.versions.pop();
        if (!back) refuse("refused", "Nothing to undo", "The edit has no earlier version.", "Make a change first.");
        e.tl = back!;
        return { timeline: structuredClone(e.tl), revision: rev(e.tl) };
      });
    case "transcript_words":
      return done(() => {
        const source = String(args.source);
        if (source === TAKE && q().get("words") === "error")
          refuse("transcript", "This clip has no transcript yet", "Windows speech recognition did not finish on this clip.", "Add English (United States) speech in Windows Settings > Time & language > Speech, then refresh the Assets dock.");
        const words = WORDS[source];
        if (!words) refuse("transcript", "This clip has no words to edit", "Words come from footage dropped into the film's assets, and this clip is not one of them.", "Drop the footage into the Assets dock, then use it on the timeline.");
        return structuredClone(words);
      });
    case "transcript_suggest":
      return done(() => {
        const words = WORDS[String(args.source)] ?? [];
        if (args.kind === "filler") return fillers(words);
        if (args.kind === "silence") return pauses(words, typeof args.threshold === "number" ? args.threshold : 1);
        return refuse("refused", "That is not in the Library", "Reelwright can suggest filler words or pauses.", "Pick a film from the Library and try again.");
      });
    case "transcript_cut":
      return done(() => {
        const e = editOf(path);
        if (args.base && args.base !== rev(e.tl))
          refuse("refused", "The edit changed since you opened it", "The chat or another window saved the timeline first.", "The edit reloads; make the cut again.");
        const next = structuredClone(e.tl);
        const r = cutTimeline(next, String(args.item), (args.remove as [number, number][]) ?? []);
        e.versions.push(e.tl);
        e.tl = next;
        return { timeline: structuredClone(next), revision: rev(next), ...r };
      }, 180);
  }
  return undefined;
}

/** Every transcript and timeline call with its arguments and answer, and the edit as it is now. */
export function previewTranscript(path?: string) {
  const p = path ?? Object.keys(edits)[0];
  return { calls: structuredClone(calls), timeline: p && edits[p] ? structuredClone(edits[p].tl) : null, versions: p && edits[p] ? edits[p].versions.length : 0 };
}

/** The chat writes the edit behind the window's back (for the stale-revision path). */
export function previewChatEdit(path: string) {
  const e = editOf(path);
  e.versions.push(structuredClone(e.tl));
  e.tl.markers = [...(e.tl.markers ?? []), { at: 3, name: "From the chat", color: "blue" }];
}
