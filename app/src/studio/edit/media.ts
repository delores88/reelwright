// Pictures and sound for the Edit dock's clips: poster frames grabbed from the clip's own file
// (a hidden video seeks and the frame is kept as a small bitmap), and the sound's levels from
// harness_levels (the same measure the Mixer's meter and Finish use: 0-100 every 0.05 s). Only
// what the dock asks for is fetched, and each frame or level list is fetched once.
import { createSignal } from "solid-js";
import { inTauri, isPreview, mediaUrl, studio } from "../../engine";

const ok = () => inTauri() || isPreview();

/* ------------------------------------------------------------ poster frames */

const frames = new Map<string, ImageBitmap | null>();
const [frameTick, setFrameTick] = createSignal(0);
let tickQueued = false;
const bump = () => {
  if (tickQueued) return;
  tickQueued = true;
  requestAnimationFrame(() => {
    tickQueued = false;
    setFrameTick((n) => n + 1);
  });
};
const keyOf = (source: string, t: number) => `${source}@${t.toFixed(1)}`;
/** Frames are taken every half second of source time. */
export const quant = (t: number) => Math.max(0, Math.round(t * 2) / 2);

interface Want {
  film: string;
  source: string;
  t: number;
}
const queue: Want[] = [];
let workers = 0;
const MAX_WORKERS = 2;
const failed = new Set<string>();

/** The frame of `source` at time t, when it has been grabbed (null while it is on its way or when it can't be). */
export function frameAt(film: string, source: string, t: number): ImageBitmap | null {
  frameTick();
  const k = keyOf(source, quant(t));
  if (!frames.has(k)) {
    frames.set(k, null);
    if (ok() && !failed.has(source)) {
      queue.push({ film, source, t: quant(t) });
      pump();
    }
  }
  return frames.get(k) ?? null;
}

const elements = new Map<string, Promise<HTMLVideoElement>>();
function videoFor(film: string, source: string): Promise<HTMLVideoElement> {
  let p = elements.get(source);
  if (!p) {
    p = studio.harnessMedia(film, source).then(
      (m) =>
        new Promise<HTMLVideoElement>((resolve, reject) => {
          const v = document.createElement("video");
          v.muted = true;
          v.preload = "auto";
          v.playsInline = true;
          const late = setTimeout(() => reject(new Error("slow")), 15000);
          v.onloadeddata = () => {
            clearTimeout(late);
            resolve(v);
          };
          v.onerror = () => {
            clearTimeout(late);
            reject(new Error("unreadable"));
          };
          v.src = mediaUrl(m);
        }),
    );
    elements.set(source, p);
    // Keep a few files open at most; the oldest is let go.
    if (elements.size > 6) {
      const [oldest] = elements.keys();
      const old = elements.get(oldest);
      elements.delete(oldest);
      void old?.then((v) => {
        v.removeAttribute("src");
        v.load();
      }).catch(() => {});
    }
  }
  return p;
}

function seekTo(v: HTMLVideoElement, t: number): Promise<void> {
  return new Promise((resolve) => {
    const done = () => {
      v.removeEventListener("seeked", done);
      clearTimeout(timer);
      resolve();
    };
    const timer = setTimeout(done, 2500);
    v.addEventListener("seeked", done);
    v.currentTime = Math.min(Math.max(0, t), Math.max(0, (v.duration || t) - 0.05));
  });
}

/** The sources being read now, each with the frames still wanted from it. */
const active = new Map<string, Want[]>();
function pump() {
  // A source already being read takes the new frames into its own list: one file, many seeks.
  for (let i = queue.length - 1; i >= 0; i--) {
    const list = active.get(queue[i].source);
    if (list) list.push(...queue.splice(i, 1));
  }
  while (workers < MAX_WORKERS && queue.length) {
    const first = queue.shift()!;
    const list = [first, ...queue.filter((w) => w.source === first.source)];
    for (const w of list.slice(1)) queue.splice(queue.indexOf(w), 1);
    active.set(first.source, list);
    workers++;
    void grab(first.film, first.source, list).finally(() => {
      active.delete(first.source);
      workers--;
      pump();
    });
  }
}
async function grab(filmPath: string, source: string, list: Want[]) {
  let v: HTMLVideoElement;
  try {
    v = await videoFor(filmPath, source);
  } catch {
    failed.add(source);
    return;
  }
  while (list.length) {
    list.sort((a, b) => a.t - b.t);
    const w = list.shift()!;
    try {
      await seekTo(v, w.t);
      const h = 72;
      const width = Math.max(1, Math.round((h * (v.videoWidth || 16)) / (v.videoHeight || 9)));
      frames.set(keyOf(w.source, w.t), await createImageBitmap(v, { resizeWidth: width, resizeHeight: h, resizeQuality: "medium" }));
      bump();
    } catch {
      // This frame stays a plain tile.
    }
  }
}

/** Draw a bitmap into a canvas, covering it. */
export function paint(c: HTMLCanvasElement, bmp: ImageBitmap | null) {
  const g = c.getContext("2d");
  if (!g) return;
  const w = (c.width = c.clientWidth || 1);
  const h = (c.height = c.clientHeight || 1);
  g.clearRect(0, 0, w, h);
  if (!bmp) return;
  const s = Math.max(w / bmp.width, h / bmp.height);
  g.drawImage(bmp, (w - bmp.width * s) / 2, (h - bmp.height * s) / 2, bmp.width * s, bmp.height * s);
}

/* ------------------------------------------------------------ sound levels */

const levels = new Map<string, number[] | null>();
const [levelTick, setLevelTick] = createSignal(0);
/** The source's levels (0-100 every 0.05 s), once fetched. */
export function levelsOf(film: string, source: string): number[] | null {
  levelTick();
  if (!levels.has(source)) {
    levels.set(source, null);
    if (ok())
      void studio
        .clipLevels(film, source)
        .then((l) => {
          levels.set(source, l);
          setLevelTick((n) => n + 1);
        })
        .catch(() => {});
  }
  return levels.get(source) ?? null;
}

/** A level (0 = -60 dBFS, 100 = 0 dBFS) raised or lowered by `gainDb`, as a fraction of full scale (linear). */
const amp = (v: number, gainDb: number) => (v > 0 ? Math.min(1, 10 ** (((v - 100) * 60) / 100 / 20 + gainDb / 20)) : 0);

/** A waveform to draw: `n` columns (one a device pixel), and how loud the sound is at points across them. */
export interface Wave {
  n: number;
  /** Where each point is, in columns from the left (0..n), left to right. */
  x: number[];
  /** How loud the sound is there: its peak as a fraction of full scale (linear). */
  a: number[];
}

/**
 * The sound from `from` to `to` seconds of the source across `cols` columns: how loud it gets,
 * linear rather than in dB (0.8.2: the dB levels drew speech near full height), raised or lowered
 * by `gainDb`. The levels come every 0.05 s. A column as wide as that or wider gets one point, the
 * peak of the levels it covers. Zoomed in further, a point at the middle of each level's 0.05 s,
 * with straight lines between: the same outline as a point every column would draw, with far
 * fewer points.
 */
export function waveAmps(lv: number[], from: number, to: number, cols: number, gainDb: number): Wave {
  const n = Math.max(1, Math.round(cols));
  const span = Math.max(1e-6, to - from) / n;
  const x: number[] = [];
  const a: number[] = [];
  if (span >= 0.05) {
    for (let k = 0; k < n; k++) {
      const t0 = from + k * span;
      let v = 0;
      const e = Math.max(Math.floor(t0 / 0.05) + 1, Math.ceil((t0 + span) / 0.05));
      for (let i = Math.max(0, Math.floor(t0 / 0.05)); i < e; i++) v = Math.max(v, lv[i] ?? 0);
      x.push(k + 0.5);
      a.push(amp(v, gainDb));
    }
    return { n, x, a };
  }
  // A level is the peak of its 0.05 s: its point is at the middle of that time.
  const at = (t: number) => {
    const p = Math.max(0, t / 0.05 - 0.5);
    const i = Math.floor(p);
    const f = p - i;
    return amp(lv[i] ?? 0, gainDb) * (1 - f) + amp(lv[i + 1] ?? lv[i] ?? 0, gainDb) * f;
  };
  x.push(0);
  a.push(at(from));
  for (let i = Math.max(0, Math.ceil(from / 0.05 - 0.5)); (i + 0.5) * 0.05 < to; i++) {
    const t = (i + 0.5) * 0.05;
    if (t <= from) continue;
    x.push((t - from) / span);
    a.push(amp(lv[i] ?? 0, gainDb));
  }
  x.push(n);
  a.push(at(to));
  return { n, x, a };
}

/**
 * The waveform's outline as one closed SVG path in a 0..w.n by 0..100 box: the peak above the
 * centre line `mid` and its mirror below (the levels are peaks, so the low side mirrors the high
 * side), `half` at full scale. Silence draws as the centre line.
 */
export function outlinePath(w: Wave, mid: number, half: number): string {
  const m = w.x.length;
  const y = (k: number, s: number) => (mid + s * Math.max(0.35, w.a[k] * half)).toFixed(1);
  const x = (k: number) => +w.x[k].toFixed(2);
  let up = `M0 ${y(0, -1)}`;
  for (let k = 0; k < m; k++) up += `L${x(k)} ${y(k, -1)}`;
  up += `L${w.n} ${y(m - 1, -1)}`;
  let down = `L${w.n} ${y(m - 1, 1)}`;
  for (let k = m - 1; k >= 0; k--) down += `L${x(k)} ${y(k, 1)}`;
  return `${up}${down}L0 ${y(0, 1)}Z`;
}

/** Device pixels per CSS pixel: a waveform draws one column a device pixel. */
export const dpr = () => (typeof window === "undefined" ? 1 : window.devicePixelRatio || 1);
