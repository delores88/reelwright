// What the player is showing and the transport that drives it.
//
// TODO(native-player): the BRIEF asks for a native graphics surface fed by
// Rust (ARCHITECTURE D2). Until that piece is built, the picture is an
// interim WebView2 <video> element inside the player area only (Player.tsx),
// reading the film through the app's `rwmedia` protocol. Everything else
// (the time strip, scene markers, transport buttons and keys) goes through
// this module, so swapping the surface changes this file and the <video> tag
// and nothing else.
import { createSignal } from "solid-js";
import { mediaUrl } from "../engine";
import { film, onSeek, sceneAt, seek, setFilm, timecode } from "../state/film";
import { fpsExact, tcAt } from "../state/editops";

export interface Source {
  /** The finished film (with sound), one scene's render (picture only), or a video a film session made (0.5). */
  kind: "film" | "scene" | "session";
  url: string;
  /** Film time at the source's 0. */
  offset: number;
  scene?: string;
}

export const [source, setSource] = createSignal<Source | null>(null);
/**
 * A film session's video in the player (0.5): what the chat made, played like the film itself.
 * `edit` marks the Edit dock's preview render (0.7), which plays even in a film with scenes;
 * `fps` is that edit's rate (0.8.0), so the transport counts its frames as the Edit dock does.
 */
export const [sessionClip, setSessionClip] = createSignal<{ film: string; path: string; title: string; url: string; edit?: boolean; fps?: number } | null>(null);
/** The player shows the open film's edit preview. */
const onEditPreview = () => {
  const c = sessionClip();
  return !!c?.edit && c.film === film.path;
};
/** The transport's timecode: the edit's frames while the player shows its preview, else the film's 60 a second. */
export const clock = (t: number) => (onEditPreview() ? tcAt(sessionClip()!.fps ?? 30, t) : timecode(t));
/**
 * Where one frame forward (1) or back (-1) is: one of the edit's frames on its preview, else one of
 * the film's 60 a second. Whole frames from the start (frame k is k / rate), so N steps are N frames
 * and the time is the frame's own, not 1/60 added N times (which drifts under it).
 */
export function frameFrom(t: number, n: 1 | -1): number {
  if (!onEditPreview()) return (Math.round(t * 60) + n) / 60;
  const r = fpsExact(sessionClip()!.fps ?? 30);
  return (Math.round(t * r) + n) / r;
}
export const [playing, setPlaying] = createSignal(false);
/** 1 for normal play, 2 or 4 after L pressed again, negative while J rewinds. */
export const [speed, setSpeed] = createSignal(1);

let video: HTMLVideoElement | null = null;
let raf = 0;
let rewindFrom = 0;
let rewindT0 = 0;
/**
 * The file (its currentSrc) whose time loadedmetadata (below) has put at the playhead. Until a new file's has, 
 * its time is 0, not where it will start, even once its readyState says it has metadata: that changes a moment before
 * the loadedmetadata event, and a frame can run in between.
 */
let placed = "";

const clamp = (t: number) => Math.max(0, Math.min(film.total, t));

/** The best source for time t: the film when it is made, else the scene's render. */
function sourceAt(t: number): Source | null {
  const c = sessionClip();
  if (c && c.film === film.path && (!film.scenes.length || c.edit)) return { kind: "session", url: c.url, offset: 0 };
  const m = film.media;
  if (!m) return null;
  if (m.film) return { kind: "film", url: mediaUrl(m.film), offset: 0 };
  const i = sceneAt(t);
  const scene = film.scenes[i];
  const v = scene && m.scenes.find((s) => s.id === scene.id)?.video;
  return v && scene ? { kind: "scene", url: mediaUrl(v), offset: scene.start, scene: scene.id } : null;
}

function pickSource(t: number) {
  const next = sourceAt(t);
  const cur = source();
  if (next?.url !== cur?.url || next?.offset !== cur?.offset) setSource(next);
}

/** The player's <video>, while the stage shows one (the live scopes read its frames). */
export const playerVideo = () => video;

/** Media that didn't load when asked for with CORS, by its link: asked for without from then on. */
const [noCors, setNoCors] = createSignal<ReadonlySet<string>>(new Set());
/**
 * The player's `crossorigin` for a link: "anonymous", so the live scopes may read its frames
 * (rwmedia names the app's own page), except for media that wouldn't load so. Kept per link, so a
 * file that fails to play doesn't stop the next one being read live.
 */
export const corsFor = (url: string) => (noCors().has(url) ? undefined : "anonymous");

/** The <video> element mounts and unmounts with the stage. */
export function attachVideo(el: HTMLVideoElement | null) {
  video = el;
  placed = "";
  if (el) {
    // Media that won't load with CORS would leave the player black: it is asked for again without,
    // once, and the scopes wait for the player to stop.
    el.addEventListener("error", () => {
      const url = el.getAttribute("src");
      if (!url || el.getAttribute("crossorigin") === null || noCors().has(url)) return;
      setNoCors((was) => new Set(was).add(url));
      el.removeAttribute("crossorigin");
      el.load();
    });
    el.addEventListener("loadedmetadata", () => {
      const s = source();
      // A session video sets the film's length, so the time strip and the transport work on it; a playhead put past
      // its end before it was read (the Edit dock's, bringing back a shorter preview) holds at its last frame, as a
      // seek there does.
      if (s?.kind === "session" && Number.isFinite(el.duration)) {
        setFilm("total", el.duration);
        // A place kept from before the length was known (comeBack) can't lie past the end.
        if (film.playhead > el.duration) setFilm("playhead", el.duration);
      }
      if (s) el.currentTime = Math.max(0, film.playhead - s.offset);
      placed = el.currentSrc;
      if (playing() && speed() > 0) void el.play().catch(() => setPlaying(false));
    });
    el.addEventListener("ended", () => {
      const s = source();
      // A scene render ends: carry on into the next scene, or stop at the end.
      if (s?.kind === "scene" && playing()) {
        const i = sceneAt(film.playhead);
        const next = film.scenes[i + 1];
        if (next) {
          setFilm("playhead", next.start);
          pickSource(next.start);
          return;
        }
      }
      stop();
    });
  }
}

/** The film's media changed (opened, or a job made new renders): show the best source again. */
export function refreshSource() {
  pickSource(film.playhead);
}

/**
 * Show the clip just put in the player (the Edit dock's preview, coming back) at time t. Its length may not be read
 * yet, so t isn't held to the length of what played before: a new file goes to t once it's read (loadedmetadata,
 * which holds a time past its end at its last frame); the same file goes there now.
 */
export function showAt(t: number) {
  const was = source()?.url;
  setFilm("playhead", Math.max(0, t));
  pickSource(film.playhead);
  const s = source();
  if (!video || !s || s.url !== was) return;
  if (s.kind === "session" && Number.isFinite(video.duration)) {
    setFilm("total", video.duration);
    if (film.playhead > video.duration) setFilm("playhead", video.duration);
  }
  try {
    video.currentTime = Math.max(0, film.playhead - s.offset);
  } catch {
    // Not loaded yet: loadedmetadata seeks it.
  }
}

function tick() {
  const v = video;
  const s = source();
  if (speed() < 0) {
    const t = clamp(rewindFrom + speed() * ((performance.now() - rewindT0) / 1000));
    setFilm("playhead", t);
    if (v && s) v.currentTime = Math.max(0, t - s.offset);
    if (t <= 0) return stop();
  } else if (v && s && !v.paused && !!placed && placed === v.currentSrc && v.readyState >= HTMLMediaElement.HAVE_METADATA) {
    // Not before the video has its metadata and loadedmetadata has put it at the playhead: until then its time is 0,
    // not where it will start, and reading it would send the playhead back to 0 (the Edit dock's preview coming back
    // with L or Space started at 0 about one time in three).
    setFilm("playhead", clamp(s.offset + v.currentTime));
  }
  raf = requestAnimationFrame(tick);
}

/*
 * A clip picked in the Scenes dock, and the edit's preview once it's rendered, start a moment after
 * they're in the player (0.8.3). That start is play, never a toggle, so a Play the user pressed
 * meanwhile isn't undone; and the user's own Play, Pause, J/K/L, frame step or seek, or another pick,
 * cancels it, so a Pause or a frame they stopped on meanwhile holds.
 */
let startGen = 0;
let startTimer: ReturnType<typeof setTimeout> | undefined;
let pickSeeking = false;
/** Forget a start still pending from a pick. */
function cancelStart() {
  startGen++;
  clearTimeout(startTimer);
  startTimer = undefined;
}
/** A clip is picked (or the edit's preview arrives): a start pending from an earlier one is forgotten, and this one's own start is armed once it's in the player. */
export function pickStart() {
  cancelStart();
  const mine = startGen;
  return {
    /** The pick's own seek (to the clip's start), which doesn't cancel its start. */
    seek(t: number) {
      pickSeeking = true;
      try {
        seek(t);
      } finally {
        pickSeeking = false;
      }
    },
    /** Play in `ms`, unless the user played, paused, shuttled or sought, or picked again, before then. */
    after(ms: number) {
      if (mine !== startGen) return;
      clearTimeout(startTimer);
      startTimer = setTimeout(() => {
        startTimer = undefined;
        if (mine === startGen) play(1);
      }, ms);
    },
  };
}

export function play(rate = 1) {
  if (!film.path || !film.total) return;
  cancelStart();
  // At the end, play starts over; not while a clip just put in the player is read (the Edit dock's preview, coming
  // back at its playhead): the length then is what played before.
  const reading = source()?.kind === "session" && !!video && video.readyState < HTMLMediaElement.HAVE_METADATA;
  if (!reading && film.playhead >= film.total - 0.02) seek(0);
  pickSource(film.playhead);
  setSpeed(rate);
  setPlaying(true);
  cancelAnimationFrame(raf);
  if (rate < 0) {
    rewindFrom = film.playhead;
    rewindT0 = performance.now();
    video?.pause();
  } else if (video && source()) {
    video.playbackRate = rate;
    void video.play().catch(() => setPlaying(false));
  }
  raf = requestAnimationFrame(tick);
}
export function stop() {
  cancelStart();
  setPlaying(false);
  setSpeed(1);
  cancelAnimationFrame(raf);
  video?.pause();
}
export const toggle = () => (playing() ? stop() : play(1));

/** J, K, L: back, stop, forward; pressing J or L again goes faster (2x, 4x). */
export function shuttle(key: "J" | "K" | "L") {
  if (key === "K") return stop();
  const dir = key === "L" ? 1 : -1;
  const cur = playing() ? speed() : 0;
  const next = Math.sign(cur) === dir ? Math.min(4, Math.abs(cur) * 2) * dir : dir;
  play(next);
}

/**
 * Back in a film the window left (state/places.ts): the player returns to the time it was at. A film
 * with no scenes has no length until its video is read (loadedmetadata sets it, then seeks to the
 * playhead), so its time is kept as it is instead of being cut to a length of 0 (0.9.2: the player
 * came back at the start while the Edit timeline came back where it was).
 */
export function comeBack(t: number) {
  if (film.total > 0) return seek(Math.min(t, film.total));
  cancelStart();
  const to = Math.max(0, t);
  setFilm("playhead", to);
  pickSource(to);
  const s = source();
  if (!video || !s || video.readyState < HTMLMediaElement.HAVE_METADATA) return;
  // The same video is still in the player: it is read already, so no loadedmetadata will come.
  if (s.kind === "session" && Number.isFinite(video.duration)) setFilm("total", video.duration);
  video.currentTime = Math.max(0, Math.min(to, film.total || to) - s.offset);
}

export { seek };
// Every seek (time strip, Scenes dock, notes, keys) moves the picture too.
onSeek((to) => {
  if (!pickSeeking) cancelStart();
  pickSource(to);
  const s = source();
  if (video && s && Number.isFinite(to - s.offset)) {
    try {
      video.currentTime = Math.max(0, to - s.offset);
    } catch {
      // Not loaded yet: loadedmetadata seeks it.
    }
  }
  if (speed() < 0) {
    rewindFrom = to;
    rewindT0 = performance.now();
  }
});
