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

/**
 * A waveform as one SVG path of columns in a 0..cols by 0..100 box: the levels from `in` to `out`
 * of the source, `cols` columns, each the loudest level it covers, raised or lowered by volume_db.
 */
export function wavePath(lv: number[], from: number, to: number, cols: number, gainDb: number): { d: string; n: number } {
  const a = Math.max(0, Math.floor(from / 0.05));
  const b = Math.max(a + 1, Math.ceil(to / 0.05));
  const n = Math.max(1, Math.min(cols, b - a));
  const step = (b - a) / n;
  const gain = (gainDb / 60) * 100;
  let d = "";
  for (let k = 0; k < n; k++) {
    let v = 0;
    const s = Math.floor(a + k * step);
    const e = Math.max(s + 1, Math.floor(a + (k + 1) * step));
    for (let i = s; i < e; i++) v = Math.max(v, lv[i] ?? 0);
    if (!v) continue;
    const h = Math.max(2, Math.min(96, v + gain));
    d += `M${k + 0.15} ${(50 - h / 2).toFixed(1)}h0.7v${h.toFixed(1)}h-0.7z`;
  }
  return { d: d || "M0 50h0", n };
}
