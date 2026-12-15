// The player's sound, live (0.9.2): what the Mixer sets is heard at once, without a render.
//
// A <video>'s volume only turns its sound down, and on the Edit's preview that sound is one mix, so
// 0.9.0 could only turn a clip down where it played alone. Now the sound plays beside the picture
// from its own elements, through WebAudio, at the level the Mixer's settings give right now:
// - On the Edit's preview: the preview's stems (rw_studio::timeline::render::sound_with_stems), each
//   audio clip's sound before its level, by track. Each stem plays at its clip's level at the
//   playhead: its gain (cut or boost), its fades and the dissolves', muted or not, its track muted
//   or not; music under a clip is its own stem. The voice tools are in the stems as rendered: a
//   change to them is heard once the edit is rendered (the Mixer says so).
//   A loudness target is the one level that isn't a level: ffmpeg's leveller follows the sound as
//   it goes. A clip rendered with one has its sound as rendered in its stem (StemClip.leveled) and
//   plays exactly so while its target and fades stand; a new target moves it by the difference. A
//   target set since the render plays at one level (the target minus the clip's measured
//   loudness), which is close to the leveller's, not the same (measured against real renders:
//   within 1.6 dB, and up to 6 dB quieter inside a 3 s fade, which the leveller turns back up),
//   and the Mixer says so.
// - In Finish (a clip of the chat's): the clip's own sound, at its level, fades and loudness target
//   (at one level, as above, and the Mixer says so).
// The preview's own sound plays as made until something differs from it (so what was rendered is
// heard exactly as made); then the video is silent and the stems play, kept on the picture's time.
// Media must name the app's page back (rwmedia does): a stem that doesn't load leaves the player as
// it was in 0.9.1 (state/clipfx.ts liveSound says what isn't heard).
import { createEffect, createMemo, createRoot, createSignal, on } from "solid-js";
import { isPreview, mediaUrl, studio } from "../engine";
import { timeline as api, type PreviewSound, type StemClip, type TlClip } from "../engine/timeline";
import { fin } from "../state/finish";
import { film } from "../state/film";
import { ed, view } from "../state/edit";
import * as ops from "../state/editops";
import { canon, editsOf, onEdit, showsEdit, target } from "../state/clipfx";
import { sessionClip } from "./player-state";

/** A stem, playing through WebAudio: its element, then what it sounds like in and out of its level. */
interface Lane {
  el: HTMLAudioElement;
  pre: AnalyserNode;
  gain: GainNode;
  post: AnalyserNode;
  src: MediaElementAudioSourceNode;
}

let ctx: AudioContext | null = null;
let out: GainNode | null = null;
let lanes: Lane[] = [];
let video: HTMLVideoElement | null = null;
/** The sound graph plays: its context runs and its clock has started (a context that says it
 *  runs may take a moment to reach the speakers; until then the video plays its own sound). */
const [running, setRunning] = createSignal(false);
const flowCheck = () => setRunning(!!ctx && ctx.state === "running" && ctx.currentTime > 0);
/** Each lane: loaded (its sound may be played), failed, or still loading. */
const [laneState, setLaneState] = createSignal<("ok" | "failed" | "wait")[]>([]);
/** The Edit preview's stems, for the preview in the player. */
const [stems, setStems] = createSignal<{ key: string; doc: PreviewSound } | null>(null);
/** The loudness (LUFS) of Finish's clip, by its file, for a loudness target. */
const [clipLufs, setClipLufs] = createSignal<Record<string, number | null>>({});

function audio(): AudioContext | null {
  if (ctx) return ctx;
  if (typeof AudioContext === "undefined") return null;
  try {
    ctx = new AudioContext();
    out = ctx.createGain();
    // The browser preview plays no sound unless asked (?sound=1); the graph runs all the same.
    out.gain.value = isPreview() && new URLSearchParams(location.search).get("sound") !== "1" ? 0 : 1;
    out.connect(ctx.destination);
    ctx.addEventListener("statechange", flowCheck);
    flowCheck();
  } catch {
    ctx = null;
  }
  return ctx;
}

/** The lanes play these links now (none: the player plays its own sound). */
function useLanes(urls: string[]) {
  const same = urls.length === lanes.length && urls.every((u, i) => lanes[i].el.getAttribute("src") === u);
  if (same) return;
  for (const l of lanes) {
    l.el.pause();
    l.el.removeAttribute("src");
    l.el.load();
    l.src.disconnect();
    l.post.disconnect();
  }
  lanes = [];
  setLaneState([]);
  const c = urls.length ? audio() : null;
  if (!c || !out) return;
  setLaneState(urls.map(() => "wait"));
  urls.forEach((url, i) => {
    const el = new Audio();
    el.crossOrigin = "anonymous";
    el.preload = "auto";
    el.preservesPitch = true;
    const mark = (s: "ok" | "failed") => setLaneState((was) => (was[i] === s ? was : was.map((x, k) => (k === i ? s : x))));
    el.addEventListener("loadeddata", () => {
      mark("ok");
      follow(true);
    });
    el.addEventListener("error", () => mark("failed"));
    el.src = url;
    const src = c.createMediaElementSource(el);
    const pre = c.createAnalyser();
    const gain = c.createGain();
    const post = c.createAnalyser();
    pre.fftSize = post.fftSize = 2048;
    gain.gain.value = 0;
    src.connect(pre);
    pre.connect(gain);
    gain.connect(post);
    post.connect(out!);
    lanes.push({ el, pre, gain, post, src });
  });
}

/* ------------------------------------------------------------ what plays */

/** A clip's sound settings now (the Mixer's for the clip it acts on, clipfx target().snd: the selected clip, else the one under the playhead; else the edit's), or null when it's gone from the edit. */
function nowOf(c: StemClip) {
  const tl = view.tl;
  const hit = tl ? ops.find(tl, c.id) : null;
  if (!hit || hit.item.kind !== "clip") return null;
  const clip = hit.item as TlClip;
  const t = target();
  const e = playsEdit() && t.snd?.id === c.id && !t.sndWhy ? fin.edits : editsOf(null, clip);
  return { mute: e.mute || hit.track.muted, gain_db: e.gain_db, fade_in: e.fade_in, fade_out: e.fade_out, loudness: e.loudness, volume_db: clip.volume_db ?? 0, audio: canon(e.audio) };
}
/** The clip's settings as the preview was made with them. */
function madeOf(c: StemClip) {
  const e = editsOf(null, { ...c, muted: !c.in_mix } as unknown as TlClip);
  return { mute: !c.in_mix, gain_db: e.gain_db, fade_in: e.fade_in, fade_out: e.fade_out, loudness: e.loudness, volume_db: c.volume_db, audio: canon(e.audio) };
}
const differs = (a: number | null, b: number | null) => (a === null || b === null ? a !== b : Math.abs(a - b) > 1e-6);
/** The clip's level differs from the preview's: its gain, fades, loudness target, mute or timeline volume. */
function levelChanged(c: StemClip): boolean {
  const n = nowOf(c);
  const m = madeOf(c);
  if (!n) return m.mute === false;
  return n.mute !== m.mute || differs(n.gain_db, m.gain_db) || differs(n.fade_in, m.fade_in) || differs(n.fade_out, m.fade_out) || differs(n.loudness, m.loudness) || differs(n.volume_db, m.volume_db);
}

const dbOf = (db: number) => Math.pow(10, Math.min(24, Math.max(-60, db)) / 20);
/** A loudness target as the render takes it (rw_studio::finish::level_filter). */
const targetOf = (lufs: number) => Math.min(-5, Math.max(-30, lufs));
/** Linear fades (as ffmpeg's afade) over `d` seconds, `from` seconds into or before the end. */
function faded(k: number, fades: [number, number][]) {
  for (const [d, from] of fades) if (d > 0 && from < d) k *= Math.max(0, from / d);
  return k;
}
/** A clip's level `u` seconds into it, from its settings now. */
function stemLevel(c: StemClip, u: number): number {
  const n = nowOf(c);
  if (!n || n.mute) return 0;
  const cross: [number, number][] = [
    [c.xfade_in, u],
    [c.xfade_out, c.len - u],
  ];
  if (c.leveled) {
    // Its stem is its sound as rendered, its level, fades and loudness target in it: as it is, or
    // moved by a new target's difference. Its other changes wait for a render (stemsWhy).
    const was = madeOf(c).loudness;
    return faded(n.loudness !== null && was !== null ? dbOf(targetOf(n.loudness) - targetOf(was)) : 1, cross);
  }
  const k = n.loudness !== null && c.lufs !== null ? dbOf(targetOf(n.loudness) - c.lufs) : dbOf(n.volume_db - c.volume_db + n.gain_db);
  return faded(k, [[Math.min(n.fade_in, c.len), u], [Math.min(n.fade_out, c.len), c.len - u], ...cross]);
}

/**
 * The clip the player shows: the open film's. After a film switch the last film's clip is still
 * what sessionClip holds, and the player doesn't play it (player-state.ts sourceAt): its stems
 * must not either, over the open film's picture.
 */
const shown = () => {
  const c = sessionClip();
  return c && c.film === film.path ? c : null;
};
/**
 * The player plays the open film's edit preview: state/clipfx.ts showsEdit(), for the open film only.
 * Not clipfx onEdit(): that one is about what the Look and Mixer act on (the edit's clip also while
 * the player shows a file of a chat-made film), which need not be what the player plays.
 */
const playsEdit = () => showsEdit() && !!shown();
/** The Edit preview in the player has stems, and they're loaded. */
const editStems = () => {
  const s = stems();
  return playsEdit() && !!s && s.key === previewKey() && s.doc.stems.length > 0 ? s.doc : null;
};
const previewKey = () => {
  const c = shown();
  return c?.edit ? `${c.film}|${c.path}|${c.url}` : "";
};
/** Finish's clip has a level to play: anything but the voice tools. (Not while the tools act on a clip in the edit:
 *  fin.edits is then that clip's, not the file's in the player.) */
const finishWants = () => {
  const e = fin.edits;
  return !!shown() && !playsEdit() && !onEdit() && (e.mute || Math.abs(e.gain_db) > 1e-6 || e.fade_in > 0 || e.fade_out > 0 || e.loudness !== null);
};
const lanesOk = () => laneState().length > 0 && laneState().every((s) => s === "ok");

const root = createRoot(() => {
  const changed = createMemo(() => {
    const d = editStems();
    return !!d && d.clips.some(levelChanged);
  });
  /** The player plays the live sound now, its video silent. */
  const live = createMemo(() => running() && lanesOk() && (changed() || finishWants()));
  // The lanes follow what's in the player: the Edit preview's stems, or Finish's clip itself.
  createEffect(() => {
    const d = editStems();
    if (d) return useLanes(d.stems.map((s) => mediaUrl(s.media)));
    const c = shown();
    useLanes(c && !c.edit && finishWants() ? [c.url] : []);
  });
  // The Edit preview's stems, read when a preview comes into the player.
  createEffect(
    on(previewKey, (key) => {
      const c = shown();
      if (!key || !c) return setStems(null);
      void api.previewSound(c.film, c.path).then(
        (doc) => previewKey() === key && setStems(doc ? { key, doc } : null),
        () => previewKey() === key && setStems(null),
      );
    }),
  );
  // Finish's loudness target needs the clip's loudness, measured once.
  createEffect(() => {
    const c = shown();
    if (!c || c.edit || fin.edits.loudness === null || c.path in clipLufs()) return;
    const path = c.path;
    setClipLufs((was) => ({ ...was, [path]: null }));
    void studio.harnessLoudness(c.film, path).then(
      (l) => setClipLufs((was) => ({ ...was, [path]: l })),
      () => undefined,
    );
  });
  // A change is heard at once, not at the next tick.
  createEffect(() => {
    void live();
    levels();
  });
  return { changed, live };
});

/** The player plays the Mixer's settings live, through its own sound (its video silent). */
export const liveOn = root.live;

/** Each lane's level at the playhead now. */
function levelsAt(t: number): number[] {
  const d = editStems();
  if (d) {
    const g = d.stems.map(() => 0);
    for (const c of d.clips) if (t >= c.at - 1e-6 && t < c.at + c.len) g[c.lane] = stemLevel(c, t - c.at);
    return g;
  }
  if (!finishWants() || !video) return lanes.map(() => 0);
  const e = fin.edits;
  if (e.mute) return [0];
  const lufs = clipLufs()[shown()?.path ?? ""];
  const k = e.loudness !== null && typeof lufs === "number" ? dbOf(targetOf(e.loudness) - lufs) : dbOf(e.gain_db);
  const from = e.start ?? 0;
  const len = (e.end ?? (Number.isFinite(video.duration) ? video.duration : film.total)) - from;
  const u = t - from;
  return [u >= 0 && u < len ? faded(k, [[Math.min(e.fade_in, len), u], [Math.min(e.fade_out, len), len - u]]) : k];
}
function levels() {
  if (!ctx || !video || !lanes.length) return;
  const g = root.live() ? levelsAt(video.currentTime) : lanes.map(() => 0);
  lanes.forEach((l, i) => {
    const want = g[i] ?? 0;
    if (Math.abs(l.gain.gain.value - want) > 1e-5) l.gain.gain.setTargetAtTime(want, ctx!.currentTime, 0.012);
  });
}

/* ------------------------------------------------------------ on the picture's time */

/** The lanes play, pause, seek and change speed with the player's video; `hard` puts them on its time. */
function follow(hard = false) {
  const v = video;
  if (!v) return;
  const go = !v.paused && !v.seeking && !v.ended;
  for (const l of lanes) {
    const a = l.el;
    if (a.readyState < HTMLMediaElement.HAVE_METADATA) continue;
    if (Math.abs(a.playbackRate - v.playbackRate) > 1e-6) a.playbackRate = v.playbackRate;
    // A seek makes the element wait for its sound again: only when it's off by more than a
    // frame or so (paused) or than lip sync allows (playing).
    const off = a.currentTime - v.currentTime;
    if (Math.abs(off) > (hard ? 0.03 : go ? 0.06 : 0.02)) a.currentTime = v.currentTime;
    if (go && a.paused) void a.play().catch(() => undefined);
    if (!go && !a.paused) a.pause();
  }
}

let timer: ReturnType<typeof setInterval> | undefined;
/** The player's <video> (Finish.tsx bindPreview): the live sound follows it. */
export function bindSound(el: HTMLVideoElement) {
  video = el;
  // A context made before the user pressed anything waits for a gesture: Play is one.
  // The lanes start once the picture does ("playing"), not on "play", when it may still be waiting.
  el.addEventListener("play", () => {
    if (lanes.length) void ctx?.resume();
  });
  for (const ev of ["playing", "seeked"]) el.addEventListener(ev, () => follow(true));
  for (const ev of ["pause", "seeking", "ratechange", "ended", "waiting"]) el.addEventListener(ev, () => follow());
  clearInterval(timer);
  timer = setInterval(() => {
    if (!lanes.length) return;
    if (!running()) flowCheck();
    follow();
    levels();
  }, 40);
}

/* ------------------------------------------------------------ what the Mixer says */

/**
 * Why the selected clip's change isn't heard in the player, or not exactly, while the stems play
 * it; null when it is. Undefined without stems (state/clipfx.ts liveSound says then).
 * - "voice": the voice tools, which are in the stems as rendered.
 * - "unmade": a clip the preview doesn't have.
 * - "leveled": a clip rendered with a loudness target (its stem is its sound as rendered) whose
 *   target was taken off or whose fades changed: heard once the edit is rendered.
 * - "target": a loudness target set or changed since the render: heard at one level, close to
 *   what the render's leveller makes, not the same.
 */
export function stemsWhy(): "voice" | "unmade" | "leveled" | "target" | null | undefined {
  const d = editStems();
  if (!d || laneState().some((s) => s === "failed")) return undefined;
  const t = target();
  const id = t.snd?.id;
  if (!id || t.sndWhy) return null;
  const c = d.clips.find((x) => x.id === id);
  if (!c) return "unmade";
  const m = madeOf(c);
  if (canon(fin.edits.audio) !== m.audio) return "voice";
  const n = nowOf(c);
  if (!n || n.mute) return null;
  if (!c.leveled) return n.loudness !== null ? "target" : null;
  if (n.loudness === null || differs(n.fade_in, m.fade_in) || differs(n.fade_out, m.fade_out)) return "leveled";
  return differs(n.loudness, m.loudness) ? "target" : null;
}
/** Finish's clip plays its level live (else a boost is heard once saved, as before). */
export const finishLive = () => !playsEdit() && !onEdit() && !laneState().some((s) => s === "failed") && typeof AudioContext !== "undefined";
/** Finish's clip plays a loudness target at one level: close to what saving makes of it, not the same. */
export const finishTarget = () => finishLive() && fin.edits.loudness !== null;

// Preview only: what the player plays, for the tests (its lanes' levels and what they sound like).
if (isPreview())
  (window as unknown as { __rwLiveSound: unknown }).__rwLiveSound = {
    state: () => ({
      live: root.live(),
      changed: root.changed(),
      running: running(),
      ctx: ctx ? { state: ctx.state, t: ctx.currentTime } : null,
      lanes: lanes.map((l, i) => ({ url: l.el.getAttribute("src"), state: laneState()[i], gain: l.gain.gain.value, t: l.el.currentTime, paused: l.el.paused })),
      video: video ? { volume: video.volume, t: video.currentTime, paused: video.paused } : null,
      // The video's own sound and a stem both up: the same sound twice. (The browser preview's
      // video is muted, the app's isn't: its volume is what the app would play.)
      twice: !!video && video.volume > 0 && lanes.some((l) => l.gain.gain.value > 0.01),
      stems: editStems()?.stems.map((s) => s.track) ?? null,
      clips: editStems()?.clips.map((c) => ({ id: c.id, lane: c.lane, lufs: c.lufs, leveled: !!c.leveled })) ?? null,
      preview: ed.preview,
    }),
    /** The level each lane plays at, measured: what comes out over what goes in, over about `ms`. */
    measure: async (ms = 300) => {
      const sums = lanes.map(() => ({ i: 0, o: 0 }));
      const buf = new Float32Array(2048);
      const end = performance.now() + ms;
      while (performance.now() < end) {
        lanes.forEach((l, k) => {
          l.pre.getFloatTimeDomainData(buf);
          for (const x of buf) sums[k].i += x * x;
          l.post.getFloatTimeDomainData(buf);
          for (const x of buf) sums[k].o += x * x;
        });
        await new Promise((r) => setTimeout(r, 20));
      }
      return sums.map((s) => ({ rmsIn: Math.sqrt(s.i), rmsOut: Math.sqrt(s.o), ratio: s.i > 0 ? Math.sqrt(s.o / s.i) : null }));
    },
  };
