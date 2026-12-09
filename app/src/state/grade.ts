// The 0.8.0 color tools' live preview: the same numbers as rw_studio::effects::color, so what
// the player shows is what Save makes. The wheels (lgg), the curves (monotone, like ffmpeg's
// `curves` with interp=pchip), the shadows/highlights curve and white balance each change one
// channel at a time, so together they are one lookup table per channel, drawn by an SVG
// feComponentTransfer. Noise reduction, sharpening and a LUT are applied when the clip is saved.

export type Pt = [number, number];
export interface Wheel {
  r: number;
  g: number;
  b: number;
  y: number;
}
export interface Curves {
  master: Pt[];
  r: Pt[];
  g: Pt[];
  b: Pt[];
}
export interface ColorFx {
  lift: Wheel;
  gamma: Wheel;
  gain: Wheel;
  curves: Curves;
  shadows: number;
  highlights: number;
  temperature: number;
  tint: number;
  sharpen: number;
  denoise: number;
  denoise_hq: boolean;
  lut: string | null;
}

export const LIFT = 0.25;
export const GAMMA = 0.5;
export const GAIN = 0.5;
export const TONE = 0.12;
export const MIREDS = 100;
export const TINT = 0.15;
/** How far a wheel's color push reaches at its edge (rw wheels keep r+g+b about 0). */
export const PUSH = 0.5;

const W0: Wheel = { r: 0, g: 0, b: 0, y: 0 };
export const neutralColor = (): ColorFx => ({
  lift: { ...W0 },
  gamma: { ...W0 },
  gain: { ...W0 },
  curves: { master: [], r: [], g: [], b: [] },
  shadows: 0,
  highlights: 0,
  temperature: 0,
  tint: 0,
  sharpen: 0,
  denoise: 0,
  denoise_hq: false,
  lut: null,
});

const clamp = (v: number, lo: number, hi: number) => (Number.isFinite(v) ? Math.min(hi, Math.max(lo, v)) : 0);
const off = (v: number) => !Number.isFinite(v) || Math.abs(v) < 1e-3;

/** Lift, gamma and gain on one value, as rw_studio::effects::color::lgg. */
export function lgg(x: number, l: number, g: number, k: number): number {
  const L = LIFT * l;
  const p = Math.pow(2, -GAMMA * g);
  const K = 1 + GAIN * k;
  return Math.pow(clamp((x * (1 - L) + L) * K, 0, 1), p);
}
const chan = (w: Wheel, i: number) => clamp(w.y + [w.r, w.g, w.b][i], -1, 1);

/** A wheel's dot (x right, y up, inside the unit circle) as a balanced color push, and back. */
export function pushFromDot(x: number, y: number): { r: number; g: number; b: number } {
  const rho = Math.min(1, Math.hypot(x, y));
  const th = Math.atan2(y, x);
  const s = PUSH * rho;
  return { r: s * Math.cos(th), g: s * Math.cos(th - (2 * Math.PI) / 3), b: s * Math.cos(th - (4 * Math.PI) / 3) };
}
export function dotFromPush(w: Wheel): { x: number; y: number } {
  return { x: (w.r - (w.g + w.b) / 2) / (1.5 * PUSH), y: (w.g - w.b) / (Math.sqrt(3) * PUSH) };
}
export const wheelNeutral = (w: Wheel) => off(w.r) && off(w.g) && off(w.b) && off(w.y);

/** A curve's points as rw sanitises them: in range, in order, one per input; null when no change. */
export function cleanPoints(p: Pt[]): Pt[] | null {
  const v = p.filter((q) => Number.isFinite(q[0]) && Number.isFinite(q[1])).map((q): Pt => [clamp(q[0], 0, 1), clamp(q[1], 0, 1)]);
  v.sort((a, b) => a[0] - b[0]);
  const out: Pt[] = [];
  for (const q of v) {
    if (out.length && Math.abs(out[out.length - 1][0] - q[0]) < 1e-4) out[out.length - 1] = q;
    else out.push(q);
  }
  if (out.length < 2 || out.every((q) => Math.abs(q[0] - q[1]) < 1e-4)) return null;
  return out;
}

/** A monotone cubic through the points (pchip), flat beyond the first and last, as a function. */
export function pchip(points: Pt[]): (x: number) => number {
  const n = points.length;
  const xs = points.map((p) => p[0]);
  const ys = points.map((p) => p[1]);
  const h = xs.slice(1).map((x, i) => x - xs[i]);
  const d = h.map((hi, i) => (ys[i + 1] - ys[i]) / hi);
  const m = new Array<number>(n).fill(0);
  if (n === 2) m[0] = m[1] = d[0];
  else {
    for (let i = 1; i < n - 1; i++) {
      if (d[i - 1] * d[i] <= 0) m[i] = 0;
      else {
        const w1 = 2 * h[i] + h[i - 1];
        const w2 = h[i] + 2 * h[i - 1];
        m[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i]);
      }
    }
    const edge = (h0: number, h1: number, d0: number, d1: number) => {
      let e = ((2 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
      if (Math.sign(e) !== Math.sign(d0)) e = 0;
      else if (Math.sign(d0) !== Math.sign(d1) && Math.abs(e) > Math.abs(3 * d0)) e = 3 * d0;
      return e;
    };
    m[0] = edge(h[0], h[1], d[0], d[1]);
    m[n - 1] = edge(h[n - 2], h[n - 3] ?? h[n - 2], d[n - 2], d[n - 3] ?? d[n - 2]);
  }
  return (x: number) => {
    if (x <= xs[0]) return ys[0];
    if (x >= xs[n - 1]) return ys[n - 1];
    let i = 0;
    while (i < n - 2 && x > xs[i + 1]) i++;
    const t = (x - xs[i]) / h[i];
    const t2 = t * t;
    const t3 = t2 * t;
    return clamp((2 * t3 - 3 * t2 + 1) * ys[i] + (t3 - 2 * t2 + t) * h[i] * m[i] + (-2 * t3 + 3 * t2) * ys[i + 1] + (t3 - t2) * h[i] * m[i + 1], 0, 1);
  };
}

/** The shadows/highlights curve, as rw_studio::effects::color::tone_points. */
export const tonePoints = (s: number, h: number): Pt[] => [
  [0, 0],
  [0.25, 0.25 + TONE * clamp(s, -1, 1)],
  [0.5, 0.5],
  [0.75, 0.75 + TONE * clamp(h, -1, 1)],
  [1, 1],
];

function kelvinRgb(k: number): [number, number, number] {
  const kelvin = k / 100;
  let r: number;
  let g: number;
  if (kelvin <= 66) {
    r = 1;
    g = 0.3900815787690196 * Math.log(kelvin) - 0.6318414437886274;
  } else {
    const t = Math.max(kelvin - 60, 0);
    r = 1.292936186062745 * Math.pow(t, -0.1332047592);
    g = 1.129890860895294 * Math.pow(t, -0.0755148492);
  }
  const b = kelvin >= 66 ? 1 : kelvin <= 19 ? 0 : 0.543206789110196 * Math.log(kelvin - 10) - 1.19625408914;
  return [clamp(r, 0, 1), clamp(g, 0, 1), clamp(b, 0, 1)];
}
/** White balance gains with brightness kept, as rw_studio::effects::color::white_balance. */
export function whiteBalance(temperature: number, tint: number): [number, number, number] {
  const t = clamp(temperature, -1, 1);
  const n = clamp(tint, -1, 1);
  if (off(t) && off(n)) return [1, 1, 1];
  const k = 1e6 / (1e6 / 6500 + MIREDS * t);
  const a = kelvinRgb(k);
  const d = kelvinRgb(6500);
  const g: [number, number, number] = [a[0] / d[0], (a[1] / d[1]) * (1 - TINT * n), a[2] / d[2]];
  const luma = 0.2126 * g[0] + 0.7152 * g[1] + 0.0722 * g[2];
  return [g[0] / luma, g[1] / luma, g[2] / luma];
}

/** Whether the preview has anything to draw for these settings. */
export function gradeShown(c: ColorFx): boolean {
  return (
    !wheelNeutral(c.lift) ||
    !wheelNeutral(c.gamma) ||
    !wheelNeutral(c.gain) ||
    [c.curves.master, c.curves.r, c.curves.g, c.curves.b].some((p) => cleanPoints(p) !== null) ||
    !off(c.shadows) ||
    !off(c.highlights) ||
    !off(c.temperature) ||
    !off(c.tint)
  );
}

/** Each channel's whole preview transfer, in Save's order: wheels, its curve, the master curve, tone, white balance. */
export function transfer(c: ColorFx): ((x: number) => number)[] {
  const master = cleanPoints(c.curves.master);
  const fm = master ? pchip(master) : (x: number) => x;
  const tone = !off(c.shadows) || !off(c.highlights) ? pchip(tonePoints(c.shadows, c.highlights)) : (x: number) => x;
  const wb = whiteBalance(c.temperature, c.tint);
  return [c.curves.r, c.curves.g, c.curves.b].map((pts, i) => {
    const own = cleanPoints(pts);
    const fc = own ? pchip(own) : (x: number) => x;
    const [l, g, k] = [chan(c.lift, i), chan(c.gamma, i), chan(c.gain, i)];
    return (x: number) => clamp(wb[i] * tone(fm(fc(lgg(x, l, g, k)))), 0, 1);
  });
}

/** The feComponentTransfer tables (256 steps) for each channel. */
export function tables(c: ColorFx, steps = 256): [string, string, string] {
  const fs = transfer(c);
  return fs.map((f) => Array.from({ length: steps }, (_, i) => f(i / (steps - 1)).toFixed(4)).join(" ")) as [string, string, string];
}

/** The order the curve editor shows the curves in, with their plain names. */
export const CURVES: { id: keyof Curves; label: string }[] = [
  { id: "master", label: "All" },
  { id: "r", label: "Red" },
  { id: "g", label: "Green" },
  { id: "b", label: "Blue" },
];
