// bar_chart: labeled bars that draw on, with one callout.
// params: { bars: [{label, value}], eyebrow?, title?, prefix?, unit?, decimals?, callout?: {bar, text}, caption? }
//         (bar_chart.schema.json)
// Beats: 1 the bars grow; 2 the callout picks out one bar (if there is one); 3 the caption arrives (if there is one).
const HAS_CALL = !!PARAMS.callout, HAS_CAP = !!PARAMS.caption;
const B = beats(1 + (HAS_CALL ? 1 : 0) + (HAS_CAP ? 1 : 0));
const T0 = Math.max(0.35, B[0]);
const TK = HAS_CALL ? Math.max(B[1], T0 + 1.4) : 1e9;
const TC = HAS_CAP ? Math.max(B[HAS_CALL ? 2 : 1], (HAS_CALL ? TK : T0) + 0.8) : 1e9;

const BARS = PARAMS.bars, NB = BARS.length;
const DEC = PARAMS.decimals || 0, PRE = PARAMS.prefix || '', UNIT = PARAMS.unit || '';
const TOP = Math.max(...BARS.map(b => b.value));               // the tallest bar fills the chart
const STEP = niceCeil(TOP / 3);                                // scale lines at round numbers below it
const LEFT = 330, RIGHT = 1650, BASE_Y = 810, MAXH = 390;
const SLOT = (RIGHT - LEFT) / NB, BW = Math.min(150, SLOT * 0.56);
// decimals the scale needs so that its round steps print exactly (0.5, 2.5, 0.25)
const TICK_DEC = Number.isInteger(STEP) ? DEC : Math.max(DEC, Number.isInteger(STEP * 10) ? 1 : 2);
const barX = i => LEFT + (i + 0.5) * SLOT;
const barH = v => MAXH * (v / TOP);
const CALL = HAS_CALL ? Math.min(Math.max(PARAMS.callout.bar, 0), NB - 1) : -1;
const labelFont = (() => {
  const widest = BARS.reduce((a, b) => (b.label.length > a.length ? b.label : a), '');
  return fitLine(widest, { size: 24, min: 15, weight: 600, tracking: 0.5, maxW: SLOT - 16 });
})();
const valueFont = (() => {
  const widest = BARS.map(b => fmtNum(b.value, DEC, PRE, UNIT)).reduce((a, s) => (s.length > a.length ? s : a), '');
  return fitLine(widest, { size: 36, min: 20, weight: 600, maxW: SLOT - 10 });
})();

function axis(t) {
  const p = prog(t, T0 - 0.25, 0.9, ease.outCubic);
  if (p <= 0) return;
  // faint scale lines behind the bars, softened through a blur layer
  g.save();
  g.layer({ blur: 1.2, alpha: 0.55 * p });
  for (let v = STEP; v <= TOP * 1.001; v += STEP) g.path(line(LEFT - 20, BASE_Y - barH(v), RIGHT + 20, BASE_Y - barH(v)), { color: P.grid, stroke: 1.2, dash: [6, 8] });
  g.restore();
  g.restore();
  for (let v = 0; v <= TOP * 1.001; v += STEP) {
    g.text(fmtNum(v, TICK_DEC, PRE, UNIT), LEFT - 36, BASE_Y - barH(v) + 7, { color: P.ink3, alpha: p * 0.9 }, { size: 20, weight: 400, align: 'right' });
  }
  g.path(line(LEFT - 20, BASE_Y, RIGHT + 20, BASE_Y), { color: P.ink3, alpha: 0.75, stroke: 2, cap: 'round', trim: p });
}

function bars(t) {
  const focus = prog(t, TK, 0.6, ease.outCubic);          // 0..1 once the callout picks its bar
  BARS.forEach((b, i) => {
    const t0 = T0 + i * 0.12, p = prog(t, t0, 0.95, ease.outCubic);
    const a = prog(t, t0 - 0.15, 0.5, ease.outCubic);
    g.text(b.label, barX(i), BASE_Y + 44 + (1 - a) * 12, { color: P.ink2, alpha: a }, { ...labelFont, align: 'center' });
    if (p <= 0) return;
    const isCall = i === CALL, dim = isCall ? 1 : lerp(1, 0.42, focus);
    const col = isCall ? mixHex(SERIES[i % SERIES.length], P.hub, focus) : SERIES[i % SERIES.length];
    const h = Math.max(2, barH(b.value) * p), x = barX(i) - BW / 2, y = BASE_Y - h;
    g.save();
    g.alpha(dim);
    g.clipRect(x - 60, 0, BW + 120, BASE_Y);              // square at the baseline, round at the top
    g.rrect(x, y, BW, h + 24, 12, {
      grad: { type: 'linear', x0: x, y0: y, x1: x, y1: BASE_Y, colors: [mixHex(col, '#FFFFFF', 0.3), rgba(col, 0.92), rgba(col, 0.5)], stops: [0, 0.18, 1] },
      glow: 18 + (isCall ? 14 * focus : 0), glowColor: rgba(col, 0.75),
    });
    g.rrect(x + 1, y + 1, BW - 2, h + 24, 11, { color: mixHex(col, '#FFFFFF', 0.65), alpha: 0.6, stroke: 1.4 });
    g.restore();
    const v = b.value * ease.outCubic(clamp((t - t0) / 1.0));
    const va = prog(t, t0 + 0.1, 0.4);
    g.text(fmtNum(v, DEC, PRE, UNIT), barX(i), y - 18, { color: isCall ? mixHex(P.ink, P.hub, focus) : P.ink, alpha: va * dim }, { ...valueFont, align: 'center' });
  });
  if (HAS_CALL) {
    // the pill goes up and to the side that has room
    const side = barX(CALL) > (LEFT + RIGHT) / 2 ? -1 : 1;
    callout(PARAMS.callout.text, barX(CALL), BASE_Y - barH(BARS[CALL].value) - valueFont.size - 26, side, prog(t, TK, 0.7, ease.outCubic));
  }
}

// A horizontal plot leaves room for full labels and values even with eight categories.
const plotTop = layoutH * 0.27, plotBottom = layoutH * 0.77, plotWidth = W - margin * 2;
const rowH = (plotBottom - plotTop) / NB;
function compactBars(t) {
  const focus = prog(t, TK, 0.6, ease.outCubic);
  BARS.forEach((b, i) => {
    const y = plotTop + rowH * i, start = T0 + i * 0.12;
    const p = prog(t, start, 0.95, ease.outCubic);
    const a = prog(t, start - 0.15, 0.5, ease.outCubic);
    const selected = i === CALL, base = SERIES[i % SERIES.length];
    const col = selected ? mixHex(base, P.hub, focus) : base;
    const size = Math.min(34, rowH * 0.39);
    const value = fmtNum(b.value, DEC, PRE, UNIT);
    const font = fitLine(value, {size, min: 18, maxW: plotWidth * 0.48});
    g.save();
    g.alpha(a * (selected ? 1 : lerp(1, 0.54, focus)));
    g.text(b.label, margin, y, {color: P.ink}, {size, weight: 600});
    g.text(fmtNum(b.value * p, DEC, PRE, UNIT), W - margin, y, {color: col}, {...font, align: 'right'});
    const barY = y + 9, barH = Math.min(28, rowH * 0.25);
    g.rrect(margin, barY, plotWidth, barH, barH / 2, {color: P.grid, alpha: 0.35});
    if (b.value * p > 0) g.rrect(margin, barY, plotWidth * (b.value / TOP) * p, barH, barH / 2, {color: col, glow: 8});
    g.restore();
  });
  if (HAS_CALL && focus > 0) {
    const str = BARS[CALL].label + '  ·  ' + PARAMS.callout.text;
    const font = fitLine(str, {size: 32, min: 20, maxW: plotWidth});
    g.text(str, W / 2, layoutH * 0.8, {color: P.hub, alpha: focus}, {...font, align: 'center'});
  }
}

scene.render = t => {
  backdrop({ glowX: W * 990 / 1920, glowY: H * 560 / 1080, glowR: 1200 });
  const env = sceneEnv(t), z = lerp(1, 1.03, ease.inOutCubic(clamp(t / DUR)));
  g.save();
  g.alpha(env);
  if (compact) {
    compactBars(t);
  } else {
    fitLandscapePlot();
    g.translate(990, 620); g.scale(z); g.translate(-990, -620);
    axis(t);
    bars(t);
  }
  g.restore();
  vignette(0.5);
  g.save();
  g.alpha(env);
  fitLandscapePlot();
  header(t, Math.max(0.15, T0 - 0.3));
  caption(PARAMS.caption, t, TC);
  g.restore();
};
