// Pictures and sound for the Edit dock's clips: poster frames grabbed from the clip's own file
// (a hidden video seeks and the frame is kept as a small bitmap), and the sound's levels from
// harness_levels (the same measure the Mixer's meter and Finish use: 0-100 every 0.05 s). Only
// what the dock asks for is fetched, and each frame or level list is fetched once; the levels are
// fetched again when the file itself was replaced (its size or time last changed is different).
//
// Everything here is kept by film and file together: two films can each have a clip at the same
// path (assets/clip.mp4) that are different files, and each film's dock shows its own (0.9.1 kept
// them by path alone, so the second film drew the first one's waveform and frames).
import { createSignal } from "solid-js";
import { getCurrentWindow } from "@tauri-apps/api/window";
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
/** One file of one film: the key of everything kept here. */
const fileKey = (film: string, source: string) => `${film}|${source}`;
const keyOf = (film: string, source: string, t: number) => `${fileKey(film, source)}@${t.toFixed(1)}`;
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
  const k = keyOf(film, source, quant(t));
  if (!frames.has(k)) {
    frames.set(k, null);
    if (ok() && !failed.has(fileKey(film, source))) {
      queue.push({ film, source, t: quant(t) });
      pump();
    }
  }
  return frames.get(k) ?? null;
}

const elements = new Map<string, Promise<HTMLVideoElement>>();
function videoFor(film: string, source: string): Promise<HTMLVideoElement> {
  const key = fileKey(film, source);
  let p = elements.get(key);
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
    elements.set(key, p);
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

/** The files being read now (by film and file), each with the frames still wanted from it. */
const active = new Map<string, Want[]>();
const wantKey = (w: Want) => fileKey(w.film, w.source);
function pump() {
  // A file already being read takes the new frames into its own list: one file, many seeks.
  for (let i = queue.length - 1; i >= 0; i--) {
    const list = active.get(wantKey(queue[i]));
    if (list) list.push(...queue.splice(i, 1));
  }
  while (workers < MAX_WORKERS && queue.length) {
    const first = queue.shift()!;
    const key = wantKey(first);
    const list = [first, ...queue.filter((w) => wantKey(w) === key)];
    for (const w of list.slice(1)) queue.splice(queue.indexOf(w), 1);
    active.set(key, list);
    workers++;
    void grab(first.film, first.source, list).finally(() => {
      active.delete(key);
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
    failed.add(fileKey(filmPath, source));
    return;
  }
  while (list.length) {
    list.sort((a, b) => a.t - b.t);
    const w = list.shift()!;
    try {
      await seekTo(v, w.t);
      const h = 72;
      const width = Math.max(1, Math.round((h * (v.videoWidth || 16)) / (v.videoHeight || 9)));
      frames.set(keyOf(w.film, w.source, w.t), await createImageBitmap(v, { resizeWidth: width, resizeHeight: h, resizeQuality: "medium" }));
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

/**
 * A file's sound as kept here: its levels, and what the file was when they were read (where it is,
 * its size and when it was last changed), so a file replaced under the same name is read again.
 */
interface Sound {
  levels: number[] | null;
  /** What the file was at the last look (null: not known, as for a file that can't be opened). */
  seen: Promise<string | null>;
  /** The look this file was last checked in. */
  look: number;
  /** The newest read asked for: an older one that lands late is dropped. */
  ask: number;
}
const sounds = new Map<string, Sound>();
const [levelTick, setLevelTick] = createSignal(0);
/** Counts the times the files may have changed: the window came back, the edit changed. */
let look = 0;
let lookTimer = 0;
/**
 * The films' files may have changed (the window came back from another app, the chat or the user
 * changed the edit, the assets folder was read again): each sound on screen is checked against its
 * file, and read again only when the file's size or time last changed is different. Calls close
 * together make one check.
 */
export function lookAgain() {
  if (lookTimer) return;
  lookTimer = window.setTimeout(() => {
    lookTimer = 0;
    look++;
    setLevelTick((n) => n + 1);
  }, 250);
}
if (typeof window !== "undefined") {
  const back = () => document.visibilityState !== "hidden" && lookAgain();
  window.addEventListener("focus", back);
  document.addEventListener("visibilitychange", back);
  // The window's own focus event too, in case the page isn't given focus when the window is.
  if (inTauri())
    void getCurrentWindow()
      .onFocusChanged(({ payload }) => payload && back())
      .catch(() => {});
}
/** What a file is now: where it is, its size and when it was last changed (null when that can't be told). */
const stampOf = (film: string, source: string): Promise<string | null> =>
  studio.harnessMedia(film, source).then(
    (m) => `${m.path}|${m.bytes}|${m.modified_ms}`,
    () => null,
  );
function readLevels(film: string, source: string, s: Sound) {
  const ask = ++s.ask;
  void studio
    .clipLevels(film, source)
    .then((l) => {
      if (s.ask !== ask) return;
      s.levels = l;
      setLevelTick((n) => n + 1);
    })
    .catch(() => {});
}
/**
 * The source's levels (0-100 every 0.05 s), once fetched: this film's file of that name. The levels
 * drawn stay until a replaced file's own have been read.
 */
export function levelsOf(film: string, source: string): number[] | null {
  levelTick();
  const key = fileKey(film, source);
  let s = sounds.get(key);
  if (!s) {
    s = { levels: null, seen: ok() ? stampOf(film, source) : Promise.resolve(null), look, ask: 0 };
    sounds.set(key, s);
    if (ok()) readLevels(film, source, s);
  } else if (s.look !== look && ok()) {
    s.look = look;
    const kept = s;
    const before = kept.seen;
    const now = stampOf(film, source);
    // A file that can't be told apart now keeps what was known of it.
    kept.seen = Promise.all([before, now]).then(([a, b]) => b ?? a);
    void Promise.all([before, now]).then(([a, b]) => {
      if (b !== null && b !== a) readLevels(film, source, kept);
    });
  }
  return s.levels;
}

/**
 * A level (0 = -60 dBFS, 100 = 0 dBFS) raised or lowered by `gainDb`, as a share of full scale on
 * the dB scale (0..1): narration at about -11 dBFS reaches 82%, -40 dBFS a third.
 */
const share = (v: number, gainDb: number) => (v > 0 ? Math.max(0, Math.min(1, (v + (gainDb * 100) / 60) / 100)) : 0);

/**
 * A waveform as thin vertical lines, mirrored about the centre line `mid`: one SVG path of
 * "M x y V y" segments in a box where a unit across is a device pixel and 100 is the height. The
 * sound from `from` to `to` seconds of the source is split into `cols` columns, each two device
 * pixels: a line one device pixel wide, then a gap one device pixel wide. Columns `first` to
 * `last` (not included) are drawn, the first at x = 0.5. A line is the loudest level its column
 * covers (the levels come every 0.05 s) on the dB scale, raised or lowered by `gainDb`, `half`
 * above and below the centre line at full scale (0.8.2 drew an outline with linear height, so
 * normal sound looked flat). Silence draws nothing.
 */
export function waveLines(lv: number[], from: number, to: number, cols: number, first: number, last: number, gainDb: number, mid: number, half: number): string {
  const span = Math.max(1e-6, to - from) / Math.max(1, cols);
  let d = "";
  for (let k = first; k < last; k++) {
    const t0 = from + k * span;
    const s = Math.max(0, Math.floor(t0 / 0.05 + 1e-6));
    const e = Math.max(s + 1, Math.ceil((t0 + span) / 0.05 - 1e-6));
    let v = 0;
    for (let i = s; i < e; i++) v = Math.max(v, lv[i] ?? 0);
    const h = share(v, gainDb) * half;
    if (h <= 0) continue;
    d += `M${2 * (k - first) + 0.5} ${(mid - h).toFixed(1)}V${(mid + h).toFixed(1)}`;
  }
  return d;
}

/** Device pixels per CSS pixel: a waveform's lines are one device pixel wide, a device pixel apart. */
export const dpr = () => (typeof window === "undefined" ? 1 : window.devicePixelRatio || 1);
