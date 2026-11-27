// statement: one large line with one highlighted phrase, and a caption.
// params: { text, highlight, caption? }   (statement.schema.json)
// Beats: 1 the line builds; 2 the phrase lights up; 3 the caption arrives.
const B = beats(PARAMS.caption ? 3 : 2);
const T0 = Math.max(0.2, B[0] - 0.1), TH = Math.max(B[1], T0 + 0.8), TC = PARAMS.caption ? Math.max(B[2], TH + 0.5) : 1e9;
const X = compact ? margin + 28 : 230;
const block = textBlock(PARAMS.text, { size: 96, min: 54, weight: 600, tracking: -1.2, maxW: compact ? W - X - margin : 1460, maxLines: compact ? 5 : 3, align: 'left', lineH: 1.16 });
const hi = phraseRange(block.words, PARAMS.highlight);
const isHi = i => hi !== null && i >= hi[0] && i < hi[1];
const capBlock = compact && PARAMS.caption ? textBlock(PARAMS.caption, {size: 36, min: 24, weight: 400, maxW: W - X - margin - 52, maxLines: 3, align: 'left'}) : null;
const capFont = !compact && PARAMS.caption ? fitLine(PARAMS.caption, { size: 36, min: 24, weight: 400, maxW: 1400 }) : null;
const total = block.height + (capBlock ? capBlock.height + 60 : PARAMS.caption ? 96 : 0);
const baseline = layoutH / 2 - total / 2 + block.size * 0.8;
const top = baseline - block.size * 0.8, bottom = block.lastBaseline(baseline) + block.size * 0.24;

scene.render = t => {
  backdrop({ glowX: W * 760 / 1920, glowY: H * 520 / 1080, glowR: 1250 });
  const env = sceneEnv(t), h = prog(t, TH, 0.7, ease.outCubic);
  // a soft pool of light that comes up behind the line with the highlight
  g.rect(0, 0, W, H, { alpha: 0.5 * env * (0.35 + 0.65 * h), grad: { type: 'radial', cx: X + block.width * 0.5, cy: (top + bottom) / 2, r: 760, colors: [rgba('#1E4E86', 0.5), '#00000000'] } });
  vignette(0.5);
  g.save();
  g.alpha(env);
  const z = lerp(1, 1.025, ease.inOutCubic(clamp(t / DUR)));
  g.translate(X, H / 2); g.scale(z); g.translate(-X, -H / 2);
  // the gold bar the line hangs from
  g.path(line(X - 46, top + 6, X - 46, bottom - 6), { color: P.hub, stroke: 6, cap: 'round', glow: 12, trim: prog(t, T0 - 0.15, 0.8, ease.outCubic) });
  block.draw(X, baseline, prog(t, T0, 1.2, ease.linear), {
    color: i => (isHi(i) ? mixHex(P.ink, P.pooled, h) : mixHex(P.ink, '#B9C3E4', h * 0.75)),
    glow: i => (isHi(i) ? 16 * h : 0),
    underline: i => (isHi(i) ? h : 0),
  });
  if (capBlock || capFont) {
    const a = prog(t, TC, 0.7, ease.outCubic), y = bottom + 78;
    g.path(line(X, y - 11, X + 34 * a, y - 11), { color: P.hub, stroke: 3, cap: 'round', alpha: a });
    if (capBlock) capBlock.draw(X + 52, y, a, { color: () => P.ink2 });
    else g.text(PARAMS.caption, X + 52, y + (1 - a) * 12, { color: P.ink2, alpha: a }, capFont);
  }
  g.restore();
};
