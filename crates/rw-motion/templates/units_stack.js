// units_stack: glowing units flow from a source into labeled stacks, with counts.
// params: { stacks: [{label, count}], eyebrow?, title?, source_label?, caption? }   (units_stack.schema.json)
// Beats: 1 the units start to flow; 2 the stacks are framed and their counts settle; 3 the caption arrives.
const B = beats(PARAMS.caption ? 3 : 2);
const TS = Math.max(0.35, B[0]);                                   // the stream starts with the first sentence
const TB = Math.max(B[1], TS + 2.0);                               // frames and final counts
const TC = PARAMS.caption ? Math.max(B[2], TB + 0.6) : 1e9;
const STREAM = clamp(TB - TS - 1.25, 1.1, 3.2);                    // every unit has landed before TB

const STACKS = PARAMS.stacks, NSTK = STACKS.length;
const TOTAL = STACKS.reduce((a, s) => a + s.count, 0);
const MAXC = Math.max(...STACKS.map(s => s.count));
const COLS = MAXC <= 80 ? 4 : MAXC <= 150 ? 5 : 6;
const ROWS = Math.ceil(MAXC / COLS);
const BASE_Y = compact ? layoutH * 0.74 : 800, LEFT = compact ? margin : 700;
const SPAN = compact ? W - margin * 2 : 1080, SRC = compact ? [W / 2, layoutH * 0.32] : [250, 610];
const PITCH = Math.min(23, (compact ? layoutH * 0.255 : 430) / ROWS, (SPAN / NSTK - 34) / COLS);
const CELL = PITCH * 0.78, GAP = PITCH - CELL;
const stackX = s => LEFT + (s + 0.5) * (SPAN / NSTK);
const slotPos = (s, k) => {
  const col = k % COLS, row = Math.floor(k / COLS);
  return [stackX(s) - (COLS * PITCH - GAP) / 2 + col * PITCH, BASE_Y - 8 - (row + 1) * PITCH + GAP];
};
const labelFont = STACKS.map(s => fitLine(s.label, { size: 22, min: 15, weight: 600, tracking: 0.5, maxW: SPAN / NSTK - 18 }))
  .reduce((a, b) => a.size <= b.size ? a : b);

// the plan for every unit, computed once: which slot, when it leaves, the arc it flies
const UNITS = (() => {
  const list = [];
  STACKS.forEach((st, s) => { for (let k = 0; k < st.count; k++) list.push({ s, k }); });
  // stacks fill bottom-up, interleaved so the stream looks mixed
  list.sort((a, b) => (a.k / STACKS[a.s].count + hash(a.s * 97 + a.k) * 0.08) - (b.k / STACKS[b.s].count + hash(b.s * 97 + b.k) * 0.08));
  return list.map((u, e) => {
    const h1 = hash(e * 13.1 + 1), h2 = hash(e * 7.7 + 2), h3 = hash(e * 3.3 + 3);
    const t0 = TS + (e / TOTAL) * STREAM + h1 * 0.06, dur = 0.85 + h2 * 0.35;
    const a = [SRC[0] + (h3 - 0.5) * 30, SRC[1] + (h1 - 0.5) * 60], b = slotPos(u.s, u.k);
    const c = [lerp(a[0], b[0], 0.45) + (h2 - 0.5) * 120, compact ? lerp(a[1], b[1], 0.25) : Math.min(a[1], b[1]) - 180 - h3 * 160];
    return { ...u, e, t0, dur, a, b, c, spin: (h1 - 0.5) * 3.2 };
  });
})();
// per stack, the landing times in order, so a count can be read off at any t
const LANDS = STACKS.map((_, s) => UNITS.filter(u => u.s === s).map(u => u.t0 + u.dur).sort((x, y) => x - y));
const landed = (s, t) => { const a = LANDS[s]; let n = 0; while (n < a.length && a[n] <= t) n++; return n; };

function hub(t) {
  const p = prog(t, TS - 0.35, 0.7, ease.spring);
  if (p <= 0) return;
  const [x, y] = SRC, s = 64 * p;
  for (let i = 0; i < 2; i++) {
    const ph = (t * 0.45 + i * 0.5) % 1;
    g.circle(x, y, s * (0.75 + ph * 1.1), { color: P.hub, alpha: 0.35 * (1 - ph), stroke: 2.5 });
  }
  g.circle(x, y, s * 1.8, { grad: { type: 'radial', cx: x, cy: y, r: s * 1.8, colors: [rgba(P.hub, 0.32), rgba(P.hub, 0)] } });
  const hex = PathOps();
  for (let i = 0; i < 6; i++) {
    const a = Math.PI / 6 + i * Math.PI / 3, px = x + Math.cos(a) * s * 0.62, py = y + Math.sin(a) * s * 0.62;
    if (i) hex.L(px, py); else hex.M(px, py);
  }
  hex.Z();
  g.path(hex.ops, { grad: { type: 'linear', x0: x, y0: y - s / 2, x1: x, y1: y + s / 2, colors: [mixHex(P.hub, '#0B1022', 0.55), mixHex(P.hub, '#070B17', 0.75)] } });
  g.path(hex.ops, { color: P.hub, stroke: Math.max(2, s * 0.04), join: 'round', glow: 12 });
  g.text(PARAMS.source_label || 'Inbound', x, y + s * 0.62 + 44, { color: P.hub, alpha: clamp(p * 2 - 0.6) }, { size: 22, weight: 600, align: 'center', tracking: 1 });
}

function units(t) {
  for (const u of UNITS) {                       // trails first, so landed units sit on top of them
    const lp = (t - u.t0) / u.dur;
    if (lp <= 0 || lp >= 1) continue;
    const col = SERIES[u.s % SERIES.length];
    for (let j = 1; j <= 3; j++) {
      const q = quadPoint(u.a, u.c, u.b, ease.inOutCubic(clamp(lp - j * 0.035)));
      g.circle(q[0] + CELL / 2, q[1] + CELL / 2, 3.2 - j * 0.6, { color: col, alpha: 0.32 - j * 0.08, blur: 1.2 });
    }
  }
  for (const u of UNITS) {
    const lp = (t - u.t0) / u.dur;
    if (lp <= 0) continue;
    const col = SERIES[u.s % SERIES.length], k = ease.inOutCubic(clamp(lp));
    const [x, y] = quadPoint(u.a, u.c, u.b, k);
    const isDown = lp >= 1, since = t - (u.t0 + u.dur);
    const pop = isDown ? ease.outBack(clamp(since / 0.28)) : 1;
    const size = isDown ? CELL * lerp(1.18, 1, pop) : CELL * lerp(0.55, 1, k);
    const flash = isDown ? Math.exp(-since * 6) : 0;
    const breathe = 0.5 + 0.5 * Math.sin(t * 2.2 + u.e * 0.37);
    const glow = isDown ? 10 + 18 * flash + (t > TB + 1.2 ? 4 * breathe : 0) : 14;
    g.save();
    g.translate(x + CELL / 2, y + CELL / 2);
    if (!isDown) g.rotate(u.spin * (1 - k));
    unitTile(-size / 2, -size / 2, size, isDown ? col : mixHex(P.pooled, col, k), glow, clamp(lp * 4));
    g.restore();
  }
}

function axisAndLabels(t) {
  const p = prog(t, TS - 0.1, 0.9, ease.outCubic);
  if (p <= 0) return;
  g.path(line(LEFT - 10, BASE_Y, LEFT + SPAN + 10, BASE_Y), { color: P.ink3, alpha: 0.7, stroke: 2, cap: 'round', trim: p });
  STACKS.forEach((st, s) => {
    const a = prog(t, TS + 0.05 + s * 0.06, 0.5, ease.outCubic);
    g.text(st.label, stackX(s), BASE_Y + 40 + (1 - a) * 12, { color: P.ink2, alpha: a }, { ...labelFont, align: 'center' });
  });
}

// the glass frame around a finished stack: (progress, x, y, width, height)
const frameOf = (s, t) => {
  const rows = Math.ceil(STACKS[s].count / COLS), w = COLS * PITCH - GAP + 22, h = rows * PITCH + 18;
  return [prog(t, TB + s * 0.08, 0.8, ease.outCubic), stackX(s) - w / 2, BASE_Y - 4 - h, w, h];
};
function frames(t) {
  STACKS.forEach((st, s) => {
    const [p, x, y, w, h] = frameOf(s, t), col = SERIES[s % SERIES.length];
    if (p <= 0) return;
    g.rrect(x, y, w, h, 10, { grad: { type: 'linear', x0: x, y0: y, x1: x, y1: y + h, colors: [rgba(col, 0.16 * p), rgba(col, 0.02)] } });
    const outline = PathOps().M(x, BASE_Y - 4).L(x, y + 10).Q(x, y, x + 10, y).L(x + w - 10, y).Q(x + w, y, x + w, y + 10).L(x + w, BASE_Y - 4).ops;
    g.path(outline, { color: col, alpha: 0.85, stroke: 2, join: 'round', cap: 'round', trim: p, glow: 8 });
  });
}
// While units are landing, the running count sits under the label, clear of the stream. When the
// frame is drawn it fades out there and the final count fades in above the frame.
function counts(t) {
  STACKS.forEach((st, s) => {
    const n = landed(s, t);
    if (n === 0) return;
    const [p, , y] = frameOf(s, t), a = clamp((t - LANDS[s][0]) / 0.3), col = SERIES[s % SERIES.length];
    g.text(fmtNum(n), stackX(s), BASE_Y + 78, { color: col, alpha: a * (1 - p) }, { size: 26, weight: 600, align: 'center' });
    g.text(fmtNum(n), stackX(s), y - 18 + (1 - p) * 10, { color: P.ink, alpha: p }, { size: 34, weight: 600, align: 'center' });
  });
}

scene.render = t => {
  backdrop({ glowX: W * 1120 / 1920, glowY: H * 520 / 1080, glowR: 1200 });
  const env = sceneEnv(t), z = lerp(1, 1.035, ease.inOutCubic(clamp(t / DUR)));
  g.save();
  g.alpha(env);
  fitLandscapePlot();
  const cx = compact ? W / 2 : 1100, cy = compact ? layoutH / 2 : 600;
  g.translate(cx, cy); g.scale(z); g.translate(-cx, -cy);
  hub(t);
  axisAndLabels(t);
  frames(t);
  units(t);
  counts(t);
  g.restore();
  vignette(0.5);
  g.save();
  g.alpha(env);
  fitLandscapePlot();
  header(t, Math.max(0.15, TS - 0.3));
  caption(PARAMS.caption, t, TC);
  g.restore();
};
