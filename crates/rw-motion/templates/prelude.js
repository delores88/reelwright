// Prelude for every rw-motion template (QuickJS). The host puts one line in front of this file:
//   const SCENE = { id, params, duration, fps, sentences: [{start, end}, ...] };
// with every time in seconds from the start of the scene. A template then defines scene.render(t).
//
// Drawing goes through the native `g` object (Skia), in logical canvas units with a 1080-unit short edge:
//   g.save() g.restore() g.alpha(a) g.layer({alpha, blur, glow, glowColor})
//   g.translate(x,y) g.scale(sx[,sy]) g.rotate(rad) g.clipRect(x,y,w,h) g.clipRRect(x,y,w,h,r) g.clipPath(ops)
//   g.rect(x,y,w,h,p) g.rrect(x,y,w,h,r,p) g.circle(x,y,r,p) g.path(ops,p) g.poly([x,y,...],p,closed)
//   g.text(str,x,y,p,font) -> width   g.measure(str,font) -> width   g.clear(color)
// paint p: {color, alpha, stroke, cap, join, grad:{type,x0,y0,x1,y1|cx,cy,r,colors,stops}, glow, glowColor, blur, dash:[on,off], trim:[a,b]|b, blend}
// font: {size, weight (400|600), align, base:'middle', tracking}
// Every frame must be a pure function of t: Math.random and Date are removed by the host.
const W = SCENE.width || 1920, H = SCENE.height || 1080;
const compact = W <= H; // square and vertical compositions
const margin = compact ? 72 : 110;
// Template footers end within 95% of the layout height. A subtitle lane, measured
// by Skia, reduces this height while the decorative backdrop still fills the frame.
const layoutH = SCENE.contentBottom == null ? H : Math.min(H, SCENE.contentBottom / 0.95);
function fitLandscapePlot() {
  if (compact || layoutH === H) return;
  const scale = layoutH / H;
  g.translate(W * (1 - scale) / 2, 0);
  g.scale(scale);
}
const clamp = (x, a = 0, b = 1) => Math.max(a, Math.min(b, x));
const lerp = (a, b, t) => a + (b - a) * t;
const ease = {
  linear: x => x,
  outQuad: x => 1 - (1 - x) * (1 - x),
  inCubic: x => x * x * x,
  outCubic: x => 1 - Math.pow(1 - x, 3),
  inOutCubic: x => (x < 0.5 ? 4 * x * x * x : 1 - Math.pow(-2 * x + 2, 3) / 2),
  outQuart: x => 1 - Math.pow(1 - x, 4),
  outQuint: x => 1 - Math.pow(1 - x, 5),
  outExpo: x => (x === 1 ? 1 : 1 - Math.pow(2, -10 * x)),
  outBack: x => { const c1 = 1.70158, c3 = c1 + 1; return 1 + c3 * Math.pow(x - 1, 3) + c1 * Math.pow(x - 1, 2); },
  outBackSoft: x => { const c1 = 0.9, c3 = c1 + 1; return 1 + c3 * Math.pow(x - 1, 3) + c1 * Math.pow(x - 1, 2); },
  spring: x => { if (x <= 0) return 0; if (x >= 1) return 1; const z = 0.42, w = 13; const wd = w * Math.sqrt(1 - z * z); return 1 - Math.exp(-z * w * x) * (Math.cos(wd * x) + (z * w / wd) * Math.sin(wd * x)); },
};
// eased progress of t through [t0, t0 + dur]
const prog = (t, t0, dur, e = ease.inOutCubic) => e(clamp((t - t0) / Math.max(1e-6, dur)));
const hash = n => { const s = Math.sin(n * 127.1 + 311.7) * 43758.5453123; return s - Math.floor(s); };

// ---------- colour (memoised: QuickJS interprets, and string colour maths per shape per frame is slow) ----------
const HEX2 = []; for (let i = 0; i < 256; i++) HEX2.push(i.toString(16).padStart(2, '0'));
const hex2 = v => HEX2[Math.round(clamp(v, 0, 255))];
const _rgbCache = new Map();
const hexToRgb = h => {
  let c = _rgbCache.get(h);
  if (c === undefined) {
    const s = h.replace('#', '');
    const n = parseInt(s.length === 3 ? s.split('').map(ch => ch + ch).join('') : s.slice(0, 6), 16);
    c = [(n >> 16) & 255, (n >> 8) & 255, n & 255];
    _rgbCache.set(h, c);
  }
  return c;
};
// '#RRGGBB' + alpha -> '#RRGGBBAA'
const _rgbaCache = new Map();
const rgba = (h, a = 1) => {
  const q = Math.round(clamp(a, 0, 1) * 255);
  let m = _rgbaCache.get(h);
  if (m === undefined) { m = new Array(256); _rgbaCache.set(h, m); }
  return m[q] || (m[q] = '#' + h.replace('#', '').slice(0, 6) + HEX2[q]);
};
const _mixCache = new Map();
const mixHex = (a, b, t) => {
  const q = Math.round(clamp(t, 0, 1) * 255);
  let ma = _mixCache.get(a);
  if (ma === undefined) { ma = new Map(); _mixCache.set(a, ma); }
  let m = ma.get(b);
  if (m === undefined) { m = new Array(256); ma.set(b, m); }
  let r = m[q];
  if (r === undefined) {
    const A = hexToRgb(a), B = hexToRgb(b), k = q / 255;
    r = m[q] = '#' + hex2(lerp(A[0], B[0], k)) + hex2(lerp(A[1], B[1], k)) + hex2(lerp(A[2], B[2], k));
  }
  return r;
};

// The house palette (from the films' stage engine).
const P = {
  bg0: '#070B17', bg1: '#0E1630', bg2: '#16224A', grid: '#3A4A7A',
  ink: '#EEF2FF', ink2: '#AAB4D4', ink3: '#6B779C', ink4: '#3C4668',
  hub: '#FFC857', pooled: '#7CF3FF', good: '#3DDC97', bad: '#FF5D73', warn: '#FFB454',
  stores: ['#2EC4B6', '#FF7A6B', '#9D8CFF', '#4CC9F0', '#F4A261', '#A7E07A', '#F78FB3', '#C9B6FF'],
};
// series colours in the order stacks and bars use them
const SERIES = [P.stores[0], P.stores[3], P.pooled, P.stores[2], P.stores[5], P.stores[4], P.stores[6], P.stores[7]];

// ---------- the scene being rendered, and its narration timing ----------
const PARAMS = SCENE.params, DUR = SCENE.duration, NS = SCENE.sentences.length;
const _si = i => Math.min(Math.max(i, 0), NS - 1);
const S = i => SCENE.sentences[_si(i)].start;   // when sentence i starts (clamped to the sentences that exist)
const E = i => SCENE.sentences[_si(i)].end;     // when it ends
// A template with n things to reveal asks for n beat times. Each beat lands on the start of a sentence
// while sentences last; if the scene has fewer sentences than beats, the remaining beats are spread
// through the last sentence. So one-sentence and five-sentence scenes both stay in step with the voice.
function beats(n) {
  const out = [];
  if (n <= NS) { for (let i = 0; i < n; i++) out.push(S(i)); return out; }
  for (let i = 0; i < NS - 1; i++) out.push(S(i));
  const k = n - (NS - 1), a = S(NS - 1), span = Math.max(0, Math.min(E(NS - 1), DUR - 0.5) - a);
  const step = Math.max(0.45, span / k);
  for (let j = 0; j < k; j++) out.push(Math.min(a + j * step, Math.max(a, DUR - 0.9)));
  return out;
}
// content fades in at the start of a scene and out at its end, over a backdrop that never changes,
// so scene videos cut together cleanly
const sceneEnv = t => Math.min(prog(t, 0, 0.3, ease.outCubic), 1 - prog(t, DUR - 0.28, 0.28, ease.inCubic));

// ---------- paths ----------
// path ops for g.path: 0 M | 1 L | 2 Q | 3 C | 4 Z
const PathOps = () => {
  const ops = [];
  const b = {
    ops,
    M(x, y) { ops.push(0, x, y); return b; },
    L(x, y) { ops.push(1, x, y); return b; },
    Q(cx, cy, x, y) { ops.push(2, cx, cy, x, y); return b; },
    C(a, c, d, e, x, y) { ops.push(3, a, c, d, e, x, y); return b; },
    Z() { ops.push(4); return b; },
  };
  return b;
};
const line = (x0, y0, x1, y1) => PathOps().M(x0, y0).L(x1, y1).ops;
const quadPoint = (a, c, b, t) => { const u = 1 - t; return [u * u * a[0] + 2 * u * t * c[0] + t * t * b[0], u * u * a[1] + 2 * u * t * c[1] + t * t * b[1]]; };

// ---------- numbers ----------
const withCommas = s => s.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
// 1234.5 -> "$1,234.5%" with the template's prefix, unit and decimals
const fmtNum = (v, decimals = 0, prefix = '', unit = '') => {
  const parts = Math.abs(v).toFixed(decimals).split('.');
  return (v < 0 ? '-' : '') + prefix + withCommas(parts[0]) + (parts.length > 1 ? '.' + parts[1] : '') + unit;
};
// a round number at or above v, for chart scales: 1, 2, 2.5, 5 or 10 times a power of ten
const niceCeil = v => {
  if (v <= 0) return 1;
  const p = Math.pow(10, Math.floor(Math.log10(v))), m = v / p;
  return (m <= 1 ? 1 : m <= 2 ? 2 : m <= 2.5 ? 2.5 : m <= 5 ? 5 : 10) * p;
};

// ---------- backdrop: the navy stage. It does not depend on t, so it is identical in every scene ----------
function backdrop(o = {}) {
  const { glowX = W * 0.5, glowY = H * 0.46, glowR = 1150 } = o;
  g.clear(P.bg0);
  g.rect(0, 0, W, H, { grad: { type: 'radial', cx: glowX, cy: glowY, r: glowR, colors: [rgba(P.bg2, 0.95), rgba(P.bg1, 0.55), rgba(P.bg0, 0)], stops: [0, 0.55, 1] } });
  const blobs = [[0.27, 0.3, '#1A2452'], [0.72, 0.62, '#1B2C66'], [0.5, 0.82, '#1A2452']];
  for (const [bx, by, c] of blobs) {
    g.rect(0, 0, W, H, { grad: { type: 'radial', cx: W * bx, cy: H * by, r: 700, colors: [rgba(c, 0.22), '#00000000'] } });
  }
}
function vignette(amount = 0.5) {
  g.rect(0, 0, W, H, { grad: { type: 'radial', cx: W / 2, cy: H / 2, r: H, colors: ['#00000000', rgba('#000000', amount)], stops: [0.35, 1] } });
}

// ---------- shapes of the house look ----------
// a glowing rounded unit
function unitTile(x, y, size, color, glow, alpha) {
  if (alpha <= 0.004 || size <= 0.2) return;
  const r = size * 0.24;
  g.rrect(x, y, size, size, r, {
    grad: { type: 'linear', x0: x, y0: y, x1: x, y1: y + size, colors: [mixHex(color, '#FFFFFF', 0.45), color] },
    alpha, glow, glowColor: rgba(color, 0.9),
  });
  if (size > 7) g.rrect(x + 0.6, y + 0.6, size - 1.2, size - 1.2, r, { color: mixHex(color, '#FFFFFF', 0.6), alpha: alpha * 0.55, stroke: 1.1 });
}
function glowDot(x, y, r, color, alpha = 1, glow = 1) {
  if (alpha <= 0.001 || r <= 0) return;
  const R = r * 4 * glow;
  g.circle(x, y, R, { alpha, grad: { type: 'radial', cx: x, cy: y, r: R, colors: [rgba(color, 0.45), rgba(color, 0.12), rgba(color, 0)], stops: [0, 0.35, 1] } });
  g.circle(x, y, r, { color, alpha });
}

// ---------- text ----------
// Greedy word wrap. Returns lines as arrays of word indices.
function wrapWords(words, font, maxW) {
  const space = g.measure(' ', font), lines = [];
  let cur = [], w = 0;
  words.forEach((wd, i) => {
    const ww = g.measure(wd, font);
    if (cur.length && w + space + ww > maxW) { lines.push(cur); cur = []; w = 0; }
    w += (cur.length ? space : 0) + ww;
    cur.push(i);
  });
  if (cur.length) lines.push(cur);
  return lines;
}
// One-line text at the largest size (from o.size down to o.min) that fits o.maxW.
function fitLine(str, o) {
  let size = o.size;
  const f = () => ({ size, weight: o.weight || 600, tracking: o.tracking || 0 });
  while (size > o.min && g.measure(str, f()) > o.maxW) size -= 2;
  const font = f();
  if (compact) {
    const scale = Math.min(1, o.maxW / Math.max(1, g.measure(str, font)));
    font.size *= scale; font.tracking *= scale;
  }
  return font;
}
// The word range [from, to) of `phrase` inside `words`, ignoring case and punctuation; null if absent.
function phraseRange(words, phrase) {
  if (!phrase) return null;
  const norm = s => s.toLowerCase().replace(/[^a-z0-9%$]+/g, '');
  const a = words.map(norm), b = phrase.trim().split(/\s+/).map(norm).filter(s => s.length);
  if (!b.length) return null;
  for (let i = 0; i + b.length <= a.length; i++) {
    let ok = true;
    for (let j = 0; j < b.length; j++) if (a[i + j] !== b[j]) { ok = false; break; }
    if (ok) return [i, i + b.length];
  }
  return null;
}
// A block of large text laid out once (wrapped, shrunk to fit) and drawn with words rising in.
//   o: { size, min, weight, tracking, maxW, maxLines, align: 'left' | 'center', lineH }
//   draw(x, y, p, d): x is the left edge or the centre, y the first baseline, p the build 0..1,
//   d.color(i) and d.glow(i) style word i, d.underline(i) in 0..1 draws a marker line under word i.
function textBlock(str, o) {
  const words = str.trim().split(/\s+/);
  let size = o.size, font, lines;
  for (;;) {
    font = { size, weight: o.weight || 600, tracking: o.tracking || 0 };
    lines = wrapWords(words, font, o.maxW);
    const widest = Math.max(...words.map(w => g.measure(w, font)));
    if ((lines.length <= o.maxLines && widest <= o.maxW) || size <= (compact ? 5 : o.min)) break;
    size -= 4;
  }
  const space = g.measure(' ', font), lh = size * (o.lineH || 1.14);
  const pos = [];   // per word: line, x offset inside its line, width
  const lineW = lines.map(idx => {
    let x = 0;
    idx.forEach((i, k) => { const w = g.measure(words[i], font); pos[i] = { line: 0, x, w }; x += w + (k < idx.length - 1 ? space : 0); });
    return x;
  });
  lines.forEach((idx, li) => idx.forEach(i => { pos[i].line = li; }));
  const width = Math.max(...lineW), height = (lines.length - 1) * lh + size;
  return {
    words, lines, size, font, width, height, lineHeight: lh,
    lastBaseline: y => y + (lines.length - 1) * lh,
    draw(x, y, p, d = {}) {
      if (p <= 0) return;
      const n = words.length, stagger = Math.min(0.16, 1.4 / n);
      words.forEach((wd, i) => {
        const k = ease.outQuint(clamp(p * (1 + stagger * n) - i * stagger));
        if (k <= 0.001) return;
        const q = pos[i], x0 = (o.align === 'center' ? x - lineW[q.line] / 2 : x) + q.x, y0 = y + q.line * lh;
        const gl = d.glow ? d.glow(i) : 0, col = d.color ? d.color(i) : P.ink;
        g.save();
        g.clipRect(x0 - 24, y0 - size * 1.08, q.w + 48, size * 1.42);
        g.text(wd, x0, y0 + (1 - k) * size * 0.55, { color: col, alpha: k, glow: gl, glowColor: rgba(col, 0.6) }, font);
        g.restore();
        const u = d.underline ? d.underline(i) : 0;
        if (u > 0) {
          const pad = i + 1 < n && pos[i + 1].line === q.line && d.underline(i + 1) > 0 ? space : 0;
          g.path(line(x0, y0 + size * 0.2, x0 + q.w + pad, y0 + size * 0.2), { color: col, stroke: Math.max(4, size * 0.06), cap: 'round', trim: u, glow: 12, alpha: 0.9 });
        }
      });
    },
  };
}
// small tracked label with a lead-in rule, as the films' section kicker. align: 'left' | 'center'
function eyebrow(str, x, y, a, align = 'left') {
  if (a <= 0) return;
  const font = fitLine(str.toUpperCase(), { size: 24, min: 24, weight: 600, tracking: 1.5, maxW: W - 2 * margin - 56 });
  const tw = g.measure(str.toUpperCase(), font), x0 = align === 'center' ? x - (56 + tw) / 2 : x;
  g.path(line(x0, y - 8, x0 + 40, y - 8), { color: P.pooled, stroke: 3, trim: a });
  g.text(str.toUpperCase(), x0 + 56, y, { color: P.pooled, alpha: a }, font);
}
// eyebrow + one-line headline in the top-left corner (charts and stacks use it)
function header(t, t0) {
  if (PARAMS.eyebrow) eyebrow(PARAMS.eyebrow, margin, compact ? layoutH * 0.072 : 112, prog(t, t0, 0.6, ease.outCubic));
  if (PARAMS.title) {
    if (!header.block) header.block = textBlock(PARAMS.title, { size: compact ? 52 : 64, min: 40, weight: 600, tracking: -0.5, maxW: compact ? W - margin * 2 : 1500, maxLines: compact ? 2 : 1, align: 'left' });
    header.block.draw(margin, compact ? layoutH * 0.072 + 64 : 196, prog(t, t0 + 0.12, 1.0, ease.linear));
  }
}
// the caption at the foot of the frame
function caption(str, t, t0) {
  const p = prog(t, t0, 0.7, ease.outCubic);
  if (p <= 0 || !str) return;
  if (compact) {
    if (!caption.block) caption.block = textBlock(str, {size: 38, min: 24, maxW: W - 2 * margin - 56, maxLines: 2, align: 'center'});
    const b = caption.block, y = layoutH * 0.92 - b.height;
    const w = b.width + 56;
    g.rrect((W - w) / 2, y - 14, w, b.height + 36, 28, { color: '#0A1024', alpha: 0.6 * p });
    b.draw(W / 2, y + b.size * 0.85, p);
    return;
  }
  if (!caption.font) caption.font = fitLine(str, { size: 40, min: 26, weight: 600, maxW: 1560 });
  const w = g.measure(str, caption.font) + 80;
  g.rrect(960 - w / 2, 976 - 46, w, 70, 35, { color: '#0A1024', alpha: 0.6 * p });
  g.text(str, 960, 976 + (1 - p) * 16, { color: P.ink, alpha: p }, { ...caption.font, align: 'center' });
}
// a pill label with a leader line from (ax, ay), as the films' callout
function callout(text, ax, ay, side, p) {
  if (p <= 0) return;
  const font = { size: 26, weight: 600, base: 'middle' };
  const w = g.measure(text, font) + 40, h = 50;
  const tx = ax + side * 130, ty = ay - 84, cx = tx + side * (w / 2 - 20);
  g.path(line(ax, ay, tx, ty + 20), { color: P.ink2, stroke: 1.6, cap: 'round', trim: ease.outCubic(clamp(p * 1.6)) });
  const k = ease.outBackSoft(clamp(p * 1.3 - 0.2));
  if (k <= 0) return;
  g.save();
  g.translate(cx, ty);
  g.scale(k);
  g.alpha(clamp(p * 2));
  g.rrect(-w / 2, -h / 2, w, h, h / 2, { color: '#121B3A', alpha: 0.92 });
  g.rrect(-w / 2, -h / 2, w, h, h / 2, { color: P.hub, stroke: 1.8, glow: 10 });
  g.text(text, 0, 1, { color: P.ink }, { ...font, align: 'center' });
  g.restore();
}
globalThis.scene = { width: W, height: H, render() {} };
