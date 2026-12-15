// The browser preview's answers to the edit timeline's commands (docs/TIMELINE.md section 3), so
// the Edit dock can be driven headless before the engine side lands. Never in the app (install.ts
// is development-only). A film's edit is kept here with its revision and versions: a save with a
// stale base is refused like the engine refuses it, Undo restores the newest version, and the
// headless checks can make "the chat" change the file (timeline-changed) behind the dock's back.
// Revisions model the engine's (the SHA-256 of the file the app writes): the same edit always has the
// same revision, whoever writes it and however it comes back (Undo, Redo), and other content one no edit
// had. A write of the edit as it already is changes nothing: no new revision, no Undo step, and no
// timeline-changed (the engine's watcher compares revisions). Every answer carries can_undo, as the
// engine's: a kept earlier edit to put back. One difference: the engine hashes bytes, so a chat that
// writes the same edit laid out its own way gets a new revision there; here content is what counts,
// which is what every write the app makes (always laid out the engine's way) gets there too.
//
// URL switches: ?edit=none (the film has no edit yet), ?edit=big (240 shots, for speed checks),
// ?edit=talk (the Transcript panel's sample: a talking-head take with its words, preview/transcript.ts),
// ?edit=kept (the sample edit with one earlier edit kept from before, as a film saved in an earlier
// session: its title-1 reads "Shelf Reset, first cut").
import { emit } from "@tauri-apps/api/event";
import type { Interchange, NewFrom, PreviewSound, StemClip, Timeline, TlClip, TlItem, TlTrack } from "../engine/timeline";
// A circular import (transcript.ts cuts through editStore below); neither module uses the other while loading.
import { talkTimeline } from "./transcript";

interface FilmEdit {
  tl: Timeline | null;
  /** The edit's revision (`revisionOf`); 0 while the film has no edit (the engine's is ""). */
  rev: number;
  /** Earlier edits, newest last (the engine's edit/.versions). */
  versions: Timeline[];
}
/** The revision each edit content has had, keyed on the content with object keys in one order. */
const revisions = new Map<string, number>();
const canon = (x: unknown) =>
  JSON.stringify(x, (_k, v: unknown) =>
    v && typeof v === "object" && !Array.isArray(v) ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, (v as Record<string, unknown>)[k]])) : v,
  );
/** An edit's revision: the one this content has had before, else one no content had. */
function revisionOf(tl: Timeline): number {
  const key = canon(tl);
  let r = revisions.get(key);
  if (r === undefined) revisions.set(key, (r = revisions.size + 1));
  return r;
}
/**
 * Write `tl` as the film's edit, as the engine's save does: the edit as it already is changes nothing;
 * other content keeps the edit before it for Undo (when the film had one) and takes its own revision.
 * True when the edit changed.
 */
function write(f: FilmEdit, tl: Timeline): boolean {
  const rev = revisionOf(tl);
  if (f.tl && rev === f.rev) return false;
  if (f.tl) f.versions.push(clone(f.tl));
  f.tl = clone(tl);
  f.rev = rev;
  return true;
}
/** As the engine's can_undo: a kept earlier edit for Undo to put back. */
const canUndo = (f: FilmEdit) => f.versions.length > 0;
const films: Record<string, FilmEdit> = {};
const calls: { cmd: string; args: Record<string, unknown> }[] = [];
const saves: { base: unknown; revision: number; timeline: Timeline }[] = [];
const exported = new Map<string, Timeline>();
/** Files the film's chat made from an original, as their `.made.json` records say (timeline_made). */
const madeFiles = new Map<string, { from: string; what: string }>();
let lastPath = "";
/** Films whose newest kept edit another program has open (hooks.holdVersion). */
const held = new Set<string>();
/** Films where Windows refuses new files in edit\.versions: the edit before a change can't be kept as a version (0.8.2). */
const noNewVersions = new Set<string>();
/** The engine's words then (rw_studio::timeline not_kept_words): it holds that edit, so Undo still goes back to it. */
const notKept = (whose: string) =>
  `Your edit from before ${whose} couldn't be kept in edit\\.versions: Windows did not allow it. Undo still goes back to it until you close Reelwright.`;
/** What a silent chat write left unsaid while versions were refused: the next read (or a late report) says it, as the engine's. */
const unsaid = new Map<string, string>();
/** The watcher's report of the chat's change, with the engine's words when the edit before it couldn't be kept. */
function reportChange(path: string, revision: number) {
  void emit("timeline-changed", { path, revision, not_kept: noNewVersions.has(path) ? notKept("the chat's change") : null });
}

/** The chat-made shots the sample film's edit is cut from (each plays the preview's 12-second clip). */
const SHOTS = [
  "out/clips/01-doors-open.mp4",
  "out/clips/02-counter-wide.mp4",
  "out/clips/03-shelves-reset.mp4",
  "out/clips/04-price-labels.mp4",
  "out/clips/05-close-up-hands.mp4",
  "out/clips/06-first-customer.mp4",
  "out/clips/07-checkout.mp4",
  "out/clips/08-street-evening.mp4",
];
const MUSIC = "assets/music/morning-bed.wav";
const SHOT_LEN = 12;
const MUSIC_LEN = 150;

const base = (tracks: TlTrack[], markers: Timeline["markers"] = []): Timeline => ({ version: 1, fps: 30, width: 1920, height: 1080, sample_rate: 48000, tracks, markers });
const track = (id: string, kind: "video" | "audio", items: TlItem[] = []): TlTrack => ({ id, kind, name: id, muted: false, locked: false, items });
const clip = (id: string, source: string, inP: number, out: number, at: number, link: string | null, extra: Partial<TlClip> = {}): TlClip => ({
  id, kind: "clip", source, in: inP, out, at, speed: 1, volume_db: 0, muted: false, link, transition_in: null, effects: {}, ...extra,
});

/** The sample film's edit: eight shots with their sound, a dissolve, titles, a logo, a music bed and markers. */
function sampleEdit(): Timeline {
  // [source, in, out]; each shot is cut from its 12-second file with spare footage on both sides.
  const cuts: [number, number, number][] = [[0, 1.0, 7.5], [1, 2.0, 8.0], [2, 1.5, 9.5], [3, 2.0, 6.5], [4, 3.0, 8.0], [5, 1.0, 9.0], [6, 2.5, 7.5], [7, 1.5, 10.0]];
  const v: TlItem[] = [];
  const a: TlItem[] = [];
  let at = 0;
  cuts.forEach(([s, i, o], n) => {
    const id = `clip-${n + 1}`;
    const sid = `sound-${n + 1}`;
    // A half-second dissolve into the fourth shot: it overlaps the third by 0.5 s.
    const dis = n === 3 ? 0.5 : 0;
    const start = at - dis;
    v.push(clip(id, SHOTS[s], i - dis, o, start, sid, dis ? { transition_in: { type: "dissolve", duration: dis } } : {}));
    a.push(clip(sid, SHOTS[s], i - dis, o, start, id, dis ? { transition_in: { type: "dissolve", duration: dis }, volume_db: -3 } : { volume_db: -3 }));
    at = start + (o - (i - dis));
  });
  const total = at;
  return base(
    [
      track("V1", "video", v),
      track("V2", "video", [
        { id: "title-1", kind: "title", text: "Shelf Reset Basics", sub: "Morning routine", style: "title", pos: "mc", at: 0.5, duration: 3.5, anim: "fade" },
        { id: "title-2", kind: "title", text: "Store lead", sub: "Morning shift", style: "lower", pos: "bl", at: 14, duration: 4, anim: "slide" },
        { id: "image-1", kind: "image", source: "assets/logo.png", at: total - 6, duration: 6, x: 0.82, y: 0.06, w: 0.14, h: 0.08, opacity: 0.85 },
      ]),
      track("A1", "audio", a),
      track("A2", "audio", [clip("music-1", MUSIC, 4, 4 + total, 0, null, { volume_db: -14 })]),
    ],
    [
      { at: 0, name: "Open", color: "blue" },
      { at: 20, name: "The reset", color: "green" },
      { at: 38, name: "Close", color: "purple" },
    ],
  );
}

/** A long edit: 240 two-second shots with their sound, and the music under all of it. */
function bigEdit(): Timeline {
  const v: TlItem[] = [];
  const a: TlItem[] = [];
  for (let n = 0; n < 240; n++) {
    const at = n * 2;
    const inP = 1 + (n % 5);
    v.push(clip(`clip-${n + 1}`, SHOTS[n % SHOTS.length], inP, inP + 2, at, `sound-${n + 1}`));
    a.push(clip(`sound-${n + 1}`, SHOTS[n % SHOTS.length], inP, inP + 2, at, `clip-${n + 1}`));
  }
  return base([track("V1", "video", v), track("V2", "video"), track("A1", "audio", a), track("A2", "audio", [clip("music-1", MUSIC, 0, 480, 0, null, { volume_db: -14 })])], [
    { at: 120, name: "Part two", color: "blue" },
    { at: 300, name: "Part three", color: "green" },
  ]);
}

function fresh(from: NewFrom | "big" | "talk"): Timeline {
  if (from === "big") return bigEdit();
  if (from === "talk") return talkTimeline() as unknown as Timeline;
  if (from === "empty") return base([track("V1", "video"), track("A1", "audio")]);
  if (from === "assets") {
    // Every asset in a row, each its whole length (the shots, then the logo as a 5-second still).
    const v: TlItem[] = [];
    const a: TlItem[] = [];
    SHOTS.slice(0, 4).forEach((s, n) => {
      v.push(clip(`clip-${n + 1}`, s, 0, SHOT_LEN, n * SHOT_LEN, `sound-${n + 1}`));
      a.push(clip(`sound-${n + 1}`, s, 0, SHOT_LEN, n * SHOT_LEN, `clip-${n + 1}`));
    });
    v.push({ id: "image-1", kind: "image", source: "assets/logo.png", at: 4 * SHOT_LEN, duration: 5, x: 0, y: 0, w: 1, h: 1, opacity: 1 });
    return base([track("V1", "video", v), track("A1", "audio", a), track("A2", "audio", [clip("music-1", MUSIC, 0, MUSIC_LEN, 0, null)])]);
  }
  return sampleEdit();
}

function filmOf(path: string): FilmEdit {
  lastPath = path;
  if (!films[path]) {
    const q = new URLSearchParams(location.search).get("edit");
    const tl = q === "none" ? null : fresh(q === "big" ? "big" : q === "talk" ? "talk" : "clips");
    const versions: Timeline[] = [];
    if (q === "kept" && tl) {
      const earlier = clone(tl);
      const t1 = earlier.tracks.flatMap((t) => t.items).find((i) => i.id === "title-1");
      if (t1?.kind === "title") t1.text = "Shelf Reset, first cut";
      versions.push(earlier);
    }
    films[path] = { tl, rev: tl ? revisionOf(tl) : 0, versions };
  }
  return films[path];
}
/**
 * This mock's store, for the other preview mocks that change the edit (the Transcript panel's
 * transcript_cut): read a film's edit, and write it the way a save does (`write`: the old one kept
 * for Undo and a new revision, or nothing when it is the same edit). `put` returns the revision
 * after the write; a film with no edit gets this one as its first (no Undo step).
 */
export const editStore = {
  get: (path: string): { timeline: Timeline; revision: number } | null => {
    const f = filmOf(path);
    return f.tl ? { timeline: clone(f.tl), revision: f.rev } : null;
  },
  put: (path: string, timeline: Timeline): number => {
    const f = filmOf(path);
    write(f, timeline);
    return f.rev;
  },
  /** `put` as a save answers it: the revision, and the words for an edit before it that couldn't be kept (versionsRefused). */
  save: (path: string, timeline: Timeline): { revision: number; not_kept: string | null } => {
    const f = filmOf(path);
    const had = !!f.tl;
    const changed = write(f, timeline);
    return { revision: f.rev, not_kept: had && changed && noNewVersions.has(path) ? notKept("this change") : null };
  },
  /** The engine's can_undo for the film now. */
  canUndo: (path: string): boolean => canUndo(filmOf(path)),
};
const refuse = (title: string, detail: string, fix: string, kind = "refused") => {
  throw { kind, title, detail, fix };
};
const clone = <T>(x: T): T => structuredClone(x);
const slug = (path: string) =>
  (path.split(/[\\/]/).pop() ?? "film")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-|-$/g, "");

/** Sound levels for a source: steady speech-like shapes for the shots, a slow swell for the music. */
function levelsFor(source: string): number[] {
  const seed = [...source].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7);
  const len = source === MUSIC ? MUSIC_LEN : SHOT_LEN;
  return Array.from({ length: Math.round(len / 0.05) }, (_, i) => {
    if (source === MUSIC) return Math.round(48 + 18 * Math.sin(i / 37) + 10 * Math.sin(i / 7 + seed));
    const word = Math.abs(Math.sin(i / (4 + (seed % 5)) + seed)) * (0.55 + 0.45 * Math.sin(i / 23 + seed));
    return Math.round(Math.max(0, 22 + 66 * word));
  });
}
const isShot = (file: string) => SHOTS.includes(file) || /^out\/edit\//.test(file) || /^out\/[^/]+-edit\.(mp4|mov)$/.test(file);

/** The stems each preview was made with, by film and preview file (timeline_preview_sound). */
const previewSounds = new Map<string, PreviewSound>();
/**
 * Each film's previews, named for the edit they were made from, as the engine names them
 * (edit/previews/preview-<revision>.mp4: the same edit is the same file, a changed edit another):
 * the first is out/edit/preview.mp4, the next out/edit/preview-2.mp4. One name for every render
 * hid what the player does when a preview is made again (0.9.2: its stems are read again).
 */
const previewNames = new Map<string, Map<string, string>>();
function previewName(path: string, rev: unknown): string {
  const names = previewNames.get(path) ?? new Map<string, string>();
  previewNames.set(path, names);
  const key = JSON.stringify(rev);
  if (!names.has(key)) names.set(key, names.size ? `out/edit/preview-${names.size + 1}.mp4` : "out/edit/preview.mp4");
  return names.get(key)!;
}
/**
 * The stems a preview render leaves (rw_studio::timeline::render::sound_with_stems), from the edit
 * as rendered: each audio clip, muted ones too, on its track's stem, or another where it overlaps
 * the one before (a dissolve), with the dissolves' fades. Every stem plays /preview-stem-<k>.m4a,
 * which tests serve (a steady tone), named for its preview (`of`) as the engine's files are, so a
 * new preview's stems are other files; each clip's loudness is -20 LUFS.
 */
function stemsOf(tl: Timeline, of: string): PreviewSound {
  const clips: StemClip[] = [];
  const lanes: { track: string; end: number }[] = [];
  for (const tr of tl.tracks.filter((t) => t.kind === "audio")) {
    const cs = tr.items.filter((i): i is TlClip => i.kind === "clip").sort((a, b) => a.at - b.at);
    cs.forEach((c, k) => {
      const len = (c.out - c.in) / (c.speed || 1);
      const prev = cs[k - 1];
      const next = cs[k + 1];
      const over = (p: TlClip | undefined, n: TlClip) => (p ? Math.max(0, p.at + (p.out - p.in) / (p.speed || 1) - n.at) : 0);
      const xin = c.transition_in ? over(prev, c) || c.transition_in.duration : 0;
      const xout = next?.transition_in && !next.muted ? over(c, next) : 0;
      let lane = lanes.findIndex((l) => l.track === tr.id && l.end <= c.at + 1e-9);
      if (lane < 0) lane = lanes.push({ track: tr.id, end: 0 }) - 1;
      lanes[lane].end = c.at + len;
      const inMix = !c.muted && !tr.muted;
      clips.push({ id: c.id, track: tr.id, lane, at: c.at, len, xfade_in: Math.min(xin, len), xfade_out: Math.min(xout, len), volume_db: c.volume_db ?? 0, in_mix: inMix, leveled: inMix && typeof c.effects?.loudness === "number", effects: clone(c.effects ?? {}), lufs: -20 });
    });
  }
  return { sample_rate: tl.sample_rate || 48000, stems: lanes.map((l, k) => ({ track: l.track, media: { path: `/preview-stem-${k}.m4a?of=${encodeURIComponent(of)}`, bytes: 0, modified_ms: 1 } })), clips };
}

export async function answer(cmd: string, args: Record<string, unknown>): Promise<unknown> {
  const path = String(args.path ?? "");
  switch (cmd) {
    case "timeline_get": {
      calls.push({ cmd, args: clone(args) });
      const f = filmOf(path);
      const not_kept = unsaid.get(path) ?? null;
      unsaid.delete(path);
      return { timeline: clone(f.tl), revision: f.rev, can_undo: canUndo(f), not_kept };
    }
    case "timeline_save": {
      calls.push({ cmd, args: clone(args) });
      const f = filmOf(path);
      if (args.base !== f.rev) refuse("The edit changed since you opened it", "Someone else (the film's chat) saved the edit after you opened it.", "It reloads with the newest version.", "stale");
      const had = !!f.tl;
      const changed = write(f, args.timeline as Timeline);
      saves.push({ base: args.base, revision: f.rev, timeline: clone(f.tl!) });
      return { revision: f.rev, can_undo: canUndo(f), not_kept: had && changed && noNewVersions.has(path) ? notKept("this change") : null };
    }
    case "timeline_new": {
      calls.push({ cmd, args: clone(args) });
      const f = filmOf(path);
      write(f, fresh(args.from as NewFrom));
      return { timeline: clone(f.tl), revision: f.rev, can_undo: canUndo(f) };
    }
    case "timeline_undo": {
      calls.push({ cmd, args: clone(args) });
      const f = filmOf(path);
      // Another program has the newest kept version open: the engine stops, in its words (rw_studio::timeline).
      if (held.has(path) && f.versions.length)
        refuse(
          "Undo can't open the earlier edit",
          `The earlier edit (edit\\.versions\\timeline-${f.versions.length}.json) is there, but another program has it open.`,
          "Close the program that has it open, then press Undo again. Undo doesn't skip it, so your edits stay in order.",
          "timeline",
        );
      const prev = f.versions.pop();
      if (!prev) refuse("Nothing to undo", "The edit has no earlier version.", "Make a change first.");
      // As the engine's: what Undo took back (the file as it was, a change of the chat's the dock hasn't seen too).
      const took = { took_back: f.tl ? clone(f.tl) : null, took_back_revision: f.rev };
      f.tl = prev!;
      f.rev = revisionOf(prev!);
      return { timeline: clone(f.tl), revision: f.rev, can_undo: canUndo(f), ...took };
    }
    case "timeline_render": {
      calls.push({ cmd, args: clone(args) });
      if (!filmOf(path).tl) refuse("There is no edit to render", "The film has no edit yet.", "Start one first.");
      for (const pct of [8, 30, 55, 80, 100]) {
        await new Promise((r) => setTimeout(r, 90));
        void emit("timeline-progress", { pct });
      }
      const master = args.format !== "h264" && args.format !== "hevc10";
      if (args.quality === "preview") {
        const rel = previewName(path, filmOf(path).rev);
        previewSounds.set(`${path}|${rel}`, stemsOf(filmOf(path).tl!, rel));
        return rel;
      }
      return `out/${slug(path)}-edit.${master ? "mov" : "mp4"}`;
    }
    case "timeline_preview_sound":
      // ?stems=0: a preview made before 0.9.2, with no stems beside it.
      return new URLSearchParams(location.search).get("stems") === "0" ? null : clone(previewSounds.get(`${path}|${String(args.preview)}`) ?? null);
    case "timeline_export": {
      calls.push({ cmd, args: clone(args) });
      const f = filmOf(path);
      if (!f.tl) refuse("There is no edit to export", "The film has no edit yet.", "Start one first.");
      const ext: Record<Interchange, string> = { otio: "otio", fcpxml: "fcpxml", xml: "xml", edl: "edl" };
      const file = `out/${slug(path)}-edit.${ext[args.to as Interchange]}`;
      exported.set(file, clone(f.tl!));
      return file;
    }
    case "timeline_import": {
      calls.push({ cmd, args: clone(args) });
      const f = filmOf(path);
      const file = String(args.file);
      if (!/\.(otio|fcpxml|xml|edl)$/i.test(file)) refuse("That is not a timeline file", `${file} is not .otio, .fcpxml, .xml or .edl.`, "Pick one of those.");
      // A file exported here comes back as it was written (an EDL keeps one video track only).
      const back = exported.get(file);
      const next = back ? clone(back) : sampleEdit();
      if (/\.edl$/i.test(file)) next.tracks = next.tracks.filter((t) => t.id === "V1").map((t) => ({ ...t, items: t.items.map((i) => (i.kind === "clip" ? { ...i, link: null } : i)) }));
      write(f, next);
      return { timeline: clone(f.tl), revision: f.rev, can_undo: canUndo(f) };
    }
    case "timeline_made":
      return madeFiles.get(String(args.source ?? "")) ?? null;
    case "harness_media": {
      const file = String(args.file ?? "");
      // A test says what a file is now (window.__rwMedia): a file replaced under the same name.
      const now = givenMedia(file);
      if (isShot(file) || now) return { path: "/preview-clip.mp4", bytes: now?.bytes ?? 0, modified_ms: now?.modified_ms ?? 1 };
      return undefined;
    }
    case "harness_levels": {
      const file = String(args.file ?? "");
      const given = givenLevels(file);
      if (given) return given;
      if (SHOTS.includes(file) || file === MUSIC) return levelsFor(file);
      return undefined;
    }
  }
  return undefined;
}

/**
 * Levels a test hands the preview (`window.__rwLevels`, set before the page loads: a file's own, or
 * "*" for every file), as the engine's harness_levels gives them (0-100 every 0.05 s): real speech
 * on the Edit dock's lanes and the player's time strip, where the preview would draw made-up ones.
 */
export function givenLevels(file: string): number[] | null {
  const given = (globalThis as { __rwLevels?: Record<string, number[]> }).__rwLevels;
  return given?.[file] ?? given?.["*"] ?? null;
}

/**
 * A file's size and time last changed as a test hands them to the preview (`window.__rwMedia`: a
 * file's own, or "*" for every file; read at each ask, so a test can replace a file while the page
 * is open), as the engine's harness_media gives them.
 */
function givenMedia(file: string): { bytes: number; modified_ms: number } | null {
  const given = (globalThis as { __rwMedia?: Record<string, { bytes: number; modified_ms: number }> }).__rwMedia;
  return given?.[file] ?? given?.["*"] ?? null;
}

/** The stem a track's name puts it in, as effects::stems::role does. */
function stemRole(track: string): string | null {
  const words = track.toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);
  const any = (list: string[]) => words.some((w) => list.includes(w));
  if (any(["dialogue", "dialog", "dia", "dx", "voice", "voices", "vo", "voiceover", "narration", "narrator", "speech", "interview"])) return "dialogue";
  if (any(["music", "mx", "score", "song", "songs"])) return "music";
  if (any(["effects", "effect", "fx", "sfx", "foley", "ambience", "ambient", "atmos", "atmosphere"])) return "effects";
  return null;
}

/**
 * The stems the film's edit gives, as film_stems_plan does (effects::stems::plan): each audio
 * track with sound goes to the stem its name says, or is its own; none without an edit.
 */
export function stemsPlan(path: string): { stems: { name: string; tracks: string[] }[]; seconds: number; sample_rate: number } | null {
  const tl = filmOf(path).tl;
  if (!tl) return null;
  const stems: { name: string; tracks: string[] }[] = ["dialogue", "music", "effects"].map((name) => ({ name, tracks: [] }));
  let seconds = 0;
  for (const t of tl.tracks) {
    const name = t.name || t.id;
    let sound = false;
    for (const i of t.items) {
      const len = i.kind === "clip" ? (i.out - i.in) / (i.speed > 0 ? i.speed : 1) : (i as { duration?: number }).duration ?? 0;
      seconds = Math.max(seconds, i.at + Math.max(0, len));
      if (t.kind === "audio" && !t.muted && i.kind === "clip" && !i.muted && i.out > i.in && !(i.effects as { mute?: boolean })?.mute) sound = true;
    }
    if (!sound) continue;
    const role = stemRole(name);
    if (role) stems.find((s) => s.name === role)!.tracks.push(name);
    else {
      let n = name.replace(/[^A-Za-z0-9_-]/g, "_").slice(0, 40) || "track";
      while (stems.some((s) => s.name.toLowerCase() === n.toLowerCase())) n += "_";
      stems.push({ name: n, tracks: [name] });
    }
  }
  const kept = stems.filter((s) => s.tracks.length);
  return kept.length ? { stems: kept, seconds, sample_rate: tl.sample_rate || 48000 } : null;
}

/** For the headless checks (via window.__rwPreview). */
export const hooks = {
  /** The film's edit as the pretend disk holds it now. */
  timeline: (path = lastPath) => clone(films[path]?.tl ?? null),
  timelineRevision: (path = lastPath) => films[path]?.rev ?? null,
  /** The engine's can_undo for the film now (what its next answer will say). */
  timelineCanUndo: (path = lastPath) => !!films[path] && canUndo(films[path]),
  /**
   * The film's kept earlier edits are gone behind the dock's back (deleted from edit/.versions, or no
   * longer readable): the engine's next Undo finds nothing.
   */
  versionsLost: (path = lastPath) => {
    if (films[path]) films[path].versions = [];
  },
  /** Another program has the film's newest kept edit open (true), or closed it: the engine's Undo stops at it. */
  holdVersion: (on = true, path = lastPath) => void (on ? held.add(path) : held.delete(path)),
  /** Windows refuses new files in the film's edit\.versions (true), or allows them again: the engine says it couldn't keep an edit. */
  versionsRefused: (on = true, path = lastPath) => void (on ? noNewVersions.add(path) : noNewVersions.delete(path)),
  /** The film path the dock last asked about (what rw-timeline-saved events carry). */
  timelinePath: () => lastPath,
  /** Another writer (a transcript cut) writes the edit, as editStore.put; the revision after it. */
  putTimeline: (timeline: Timeline, path = lastPath) => editStore.put(path, timeline),
  /** Every timeline command with its arguments, oldest first. */
  timelineCalls: () => clone(calls),
  /** Every accepted save: the base it carried, the revision it made, and the timeline. */
  timelineSaves: () => clone(saves),
  /**
   * The film's chat edits the file: a new title on V2, a new revision, and the watcher's
   * timeline-changed event (unless `silent`).
   */
  chatEditsTimeline: (path = lastPath, text = "Added by the chat", silent = false) => {
    const f = films[path];
    if (!f?.tl) return null;
    const next = clone(f.tl);
    const v2 = next.tracks.find((t) => t.id === "V2") ?? next.tracks.find((t) => t.kind === "video")!;
    const end = v2.items.reduce((m, i) => Math.max(m, i.at + (i.kind === "clip" ? (i.out - i.in) / i.speed : i.duration)), 0);
    v2.items.push({ id: "title-chat", kind: "title", text, sub: "", style: "text", pos: "tc", at: end + 1, duration: 3, anim: "fade" });
    write(f, next);
    // `silent`: the watcher has not noticed yet, so the dock's next save carries a stale base.
    if (!silent) reportChange(path, f.rev);
    else if (noNewVersions.has(path)) unsaid.set(path, notKept("the chat's change"));
    return f.rev;
  },
  /** The watcher's timeline-changed event for `revision`, now: a report of a `silent` chat write that comes late. */
  watcherReports: (revision: number, path = lastPath) => {
    const not_kept = unsaid.get(path) ?? null;
    unsaid.delete(path);
    void emit("timeline-changed", { path, revision, not_kept });
  },
  /**
   * The film's chat saves the edit with the same bytes: the engine's revision is a hash of the file, so the
   * watcher's timeline-changed event carries the revision the dock already has.
   */
  chatRewritesSame: (path = lastPath) => {
    const f = films[path];
    if (!f?.tl) return null;
    void emit("timeline-changed", { path, revision: f.rev });
    return f.rev;
  },
  /**
   * The film's chat writes a whole edit to the file (a film's first edit too): a new revision and the
   * watcher's event, or neither when it is the edit as it already is.
   */
  chatWritesTimeline: (timeline: Timeline, path = lastPath) => {
    const f = filmOf(path);
    if (!write(f, timeline)) return f.rev;
    reportChange(path, f.rev);
    return f.rev;
  },
  /**
   * The film's chat writes one value on an item: a dotted path in its effects (`audio.cleanup`), or
   * `item.` and one of its own fields. A new revision, and the watcher's timeline-changed event.
   */
  chatWrites: (id: string, field: string, value: unknown, path = lastPath) => {
    const f = films[path];
    const next = f?.tl ? clone(f.tl) : null;
    const it = next?.tracks.flatMap((t) => t.items).find((i) => i.id === id) as unknown as Record<string, unknown> | undefined;
    if (!f || !next || !it) return null;
    if (field.startsWith("item.")) it[field.slice(5)] = value;
    else {
      const keys = field.split(".");
      let o = (it.effects ??= {}) as Record<string, unknown>;
      for (const k of keys.slice(0, -1)) o = (o[k] ??= {}) as Record<string, unknown>;
      o[keys[keys.length - 1]] = value;
    }
    if (write(f, next)) reportChange(path, f.rev);
    return f.rev;
  },
  /**
   * The film's chat made a new file from a clip's original, recorded it (`<file>.made.json`), and
   * put the clip, with its linked sound on the same file, on it. A new revision, and timeline-changed.
   */
  chatMakes: (id: string, file: string, from: string, what: string, path = lastPath) => {
    const f = films[path];
    const next = f?.tl ? clone(f.tl) : null;
    const items = next?.tracks.flatMap((t) => t.items) ?? [];
    const it = items.find((i) => i.id === id);
    if (!f || !next || !it || it.kind !== "clip") return null;
    const was = it.source;
    for (const c of items) if (c.kind === "clip" && (c.id === id || c.id === it.link) && c.source === was) c.source = file;
    madeFiles.set(file, { from, what });
    if (write(f, next)) void emit("timeline-changed", { path, revision: f.rev });
    return f.rev;
  },
  /** The app kept values set by hand that the chat changed unasked (te-ai-settings' rw-kept-by-hand). */
  keptByHand: (kept: { item: string; field: string; value: unknown }[], path = lastPath) => emit("rw-kept-by-hand", { path, kept }),
  /** The chat's write took away items with values set by hand (the same event's `replaced`). */
  goneByHand: (replaced: { item: string; kind: string; fields: string[] }[], path = lastPath) => emit("rw-kept-by-hand", { path, kept: [], replaced }),
  /** The whole event as the app sends it: kept, not_kept (with why), released and replaced. */
  byHand: (e: { kept?: unknown[]; not_kept?: unknown[]; released?: unknown[]; replaced?: unknown[] }, path = lastPath) =>
    emit("rw-kept-by-hand", { path, kept: [], ...e }),
};
