// Live scopes (0.9.1): while the player plays, the Scopes dock draws from the player's own frame,
// four times a second. When it stops, ffmpeg's exact read takes over, as before
// (rw_studio::effects::scopes: the clip's own file with its look, at the pane's size).
//
// The graphics card shrinks the frame to 480 pixels wide before it is read back; the 4K frame
// itself never is. Measured in the browser preview (Edge, a 4K H.264 clip, five runs each): about
// 0.08 of a core more for the whole browser than 0.9.0 playing the same clip, with no more frames
// dropped, but about 40 ms of the page's own thread per update (0.17 of it at four a second), most
// of it the read back from the graphics card (getImageData), which waits on the page's thread. The
// traces are laid out as ffmpeg's: BT.709 video levels on a 256-row grid (the waveform, the
// parade), Cb across and Cr up on a 256 square (the vectorscope), so the dock's scales fit both. The frame is drawn with the player's own CSS
// filter, the look it shows live, so the scopes show the picture as seen.
//
// The page may read the frame only when the media names it (CORS: rwmedia does for the app's own
// page). Otherwise the browser refuses, and the dock waits for the player to stop.
import type { ScopeLevels, ScopeTarget } from "../engine";

/** BT.709 Y'CbCr at video levels (Y 16-235, Cb and Cr 16-240) from 0-255 RGB. */
export function ycc(r: number, g: number, b: number): [number, number, number] {
  const [R, G, B] = [r / 255, g / 255, b / 255];
  const y = 0.2126 * R + 0.7152 * G + 0.0722 * B;
  return [16 + 219 * y, 128 + (224 * (B - y)) / 1.8556, 128 + (224 * (R - y)) / 1.5748];
}

/** The red, green and blue traces' colors, as the app's (scopes.rs TINT). */
export const TINTS: [number, number, number][] = [
  [1, 0.35, 0.35],
  [0.35, 0.9, 0.43],
  [0.35, 0.55, 1],
];

/** Where the 75% bars land on the vectorscope (scopes.rs `targets`). */
export function targets(): ScopeTarget[] {
  const bars: [ScopeTarget["name"], number, number, number][] = [
    ["R", 191.25, 0, 0],
    ["Yl", 191.25, 191.25, 0],
    ["G", 0, 191.25, 0],
    ["Cy", 0, 191.25, 191.25],
    ["B", 0, 0, 191.25],
    ["Mg", 191.25, 0, 191.25],
  ];
  return bars.map(([name, r, g, b]) => {
    const [, cb, cr] = ycc(r, g, b);
    return { name, x: (cb + 0.5) / 256, y: (255 - cr + 0.5) / 256 };
  });
}

/** The frame is read this wide; one trace column each (the parade, a third each). */
export const LIVE_W = 480;
const ROWS = 256;

/** One live read: the three pictures (drawn into canvases kept here) and the histogram's counts. */
export interface LiveFrame {
  /** Counts up with each read, so a pane knows to draw again. */
  n: number;
  waveform: HTMLCanvasElement;
  parade: HTMLCanvasElement;
  vectorscope: HTMLCanvasElement;
  histogram: ScopeLevels;
  /** The page's own time for this read, in ms (for the tests and the notes). */
  ms: number;
}

const canvas = (w: number, h: number) => Object.assign(document.createElement("canvas"), { width: w, height: h });
let kept: { grab: HTMLCanvasElement; wave: HTMLCanvasElement; parade: HTMLCanvasElement; vec: HTMLCanvasElement; n: number } | null = null;
// The counts, kept between reads. The vectorscope also sums each cell's colors.
const wave = new Uint16Array(LIVE_W * ROWS);
const parade = new Uint16Array(LIVE_W * ROWS * 3);
const vec = new Uint32Array(ROWS * ROWS);
const vecRgb = new Uint32Array(ROWS * ROWS * 3);

/**
 * Read the player's frame as it shows it: "refused" when the browser won't let the page read it
 * (media from another origin that doesn't name this page), null when there's no frame yet, or when
 * `still` says the read is no longer wanted once the frame is in (a take started recording
 * meanwhile: the counting below is the page's 40 ms).
 */
export async function readLive(video: HTMLVideoElement, still: () => boolean = () => true): Promise<LiveFrame | "refused" | null> {
  const vw = video.videoWidth;
  const vh = video.videoHeight;
  if (video.readyState < 2 || !vw || !vh) return null;
  const h = Math.max(2, Math.min(ROWS * 2, Math.round((LIVE_W * vh) / vw)));
  let bmp: ImageBitmap;
  try {
    bmp = await createImageBitmap(video, { resizeWidth: LIVE_W, resizeHeight: h, resizeQuality: "low" });
  } catch {
    return null;
  }
  if (!still()) {
    bmp.close();
    return null;
  }
  const t0 = performance.now();
  kept ??= { grab: canvas(LIVE_W, h), wave: canvas(LIVE_W, ROWS), parade: canvas(LIVE_W, ROWS), vec: canvas(ROWS, ROWS), n: 0 };
  const k = kept;
  if (k.grab.height !== h) k.grab.height = h;
  const ctx = k.grab.getContext("2d", { willReadFrequently: true })!;
  ctx.filter = video.style.filter || "none";
  ctx.drawImage(bmp, 0, 0);
  bmp.close();
  let px: Uint8ClampedArray;
  try {
    px = ctx.getImageData(0, 0, LIVE_W, h).data;
  } catch {
    // The frame drawn in marks the canvas as not the page's for good: the next read starts afresh.
    kept = null;
    return "refused";
  }
  wave.fill(0);
  parade.fill(0);
  vec.fill(0);
  vecRgb.fill(0);
  const levels: ScopeLevels = { red: new Array(256).fill(0), green: new Array(256).fill(0), blue: new Array(256).fill(0), luma: new Array(256).fill(0) };
  const third = LIVE_W / 3;
  for (let i = 0, n = LIVE_W * h; i < n; i++) {
    const r = px[i * 4];
    const g = px[i * 4 + 1];
    const b = px[i * 4 + 2];
    const x = i % LIVE_W;
    const [y, cb, cr] = ycc(r, g, b);
    wave[(255 - Math.round(y)) * LIVE_W + x]++;
    const pc = Math.floor(x / 3);
    parade[(255 - r) * LIVE_W + pc]++;
    parade[(255 - g) * LIVE_W + third + pc]++;
    parade[(255 - b) * LIVE_W + 2 * third + pc]++;
    const cell = (255 - Math.round(cr)) * ROWS + Math.round(cb);
    vec[cell]++;
    vecRgb[cell * 3] += r;
    vecRgb[cell * 3 + 1] += g;
    vecRgb[cell * 3 + 2] += b;
    levels.red[r]++;
    levels.green[g]++;
    levels.blue[b]++;
    levels.luma![Math.min(255, Math.round(0.2126 * r + 0.7152 * g + 0.0722 * b))]++;
  }
  // As bright as ffmpeg's traces: a waveform hit adds 0.12 of full (on 256 rows of the frame), a
  // vectorscope hit 0.03 (on a frame 640 wide), here scaled to the pixels read.
  const waveHit = 0.12 * 255 * (ROWS / h);
  const vecHit = 0.03 * ((640 * 360) / (LIVE_W * h));
  paint(k.wave, (img) => {
    for (let j = 0; j < wave.length; j++) if (wave[j]) dot(img.data, j, Math.min(255, wave[j] * waveHit), [1, 1, 1]);
  });
  paint(k.parade, (img) => {
    for (let j = 0; j < LIVE_W * ROWS; j++) {
      const c = parade[j];
      // Each parade column holds three of the frame's (ffmpeg's: 256 samples a column, as the waveform).
      if (c) dot(img.data, j, Math.min(255, (c * waveHit) / 3), TINTS[Math.min(2, Math.floor((j % LIVE_W) / third))]);
    }
  });
  paint(k.vec, (img) => {
    for (let j = 0; j < vec.length; j++) {
      const c = vec[j];
      if (!c) continue;
      // The cell's own color, as bright as its count: ffmpeg's color3.
      const [r, g, b] = [vecRgb[j * 3] / c, vecRgb[j * 3 + 1] / c, vecRgb[j * 3 + 2] / c];
      const top = Math.max(r, g, b, 1);
      const a = Math.min(1, c * vecHit) * 255;
      dot(img.data, j, a, [0.3 + (0.7 * r) / top, 0.3 + (0.7 * g) / top, 0.3 + (0.7 * b) / top]);
    }
  });
  k.n++;
  return { n: k.n, waveform: k.wave, parade: k.parade, vectorscope: k.vec, histogram: levels, ms: performance.now() - t0 };
}

function paint(c: HTMLCanvasElement, draw: (img: ImageData) => void) {
  const ctx = c.getContext("2d")!;
  const img = ctx.createImageData(c.width, c.height);
  for (let i = 3; i < img.data.length; i += 4) img.data[i] = 255;
  draw(img);
  ctx.putImageData(img, 0, 0);
}

function dot(d: Uint8ClampedArray, j: number, a: number, [r, g, b]: [number, number, number]) {
  d[j * 4] = a * r;
  d[j * 4 + 1] = a * g;
  d[j * 4 + 2] = a * b;
}
