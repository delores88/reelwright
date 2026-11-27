// title: an eyebrow line and a title that build in.
// params: { title, eyebrow?, accent?, subtitle? }   (title.schema.json)
// Beats: 1 the title builds as the first sentence starts; 2 the rule and subtitle arrive with the second.
const B = beats(2);
const T0 = Math.max(0.2, B[0] - 0.15), T1 = Math.max(B[1], T0 + 0.9);
const block = textBlock(PARAMS.title, { size: 112, min: 60, weight: 600, tracking: -1.5, maxW: compact ? W - 2 * margin : 1500, maxLines: compact ? 4 : 2, align: 'center', lineH: 1.1 });
const accent = phraseRange(block.words, PARAMS.accent);
const isAccent = i => accent !== null && i >= accent[0] && i < accent[1];
const subBlock = compact && PARAMS.subtitle ? textBlock(PARAMS.subtitle, { size: 40, min: 24, weight: 400, maxW: W - 2 * margin, maxLines: 3, align: 'center' }) : null;
const baseline = layoutH / 2 - block.height / 2 + block.size * 0.8 - (subBlock ? subBlock.height / 2 + 24 : PARAMS.subtitle ? 34 : 0);
const lastBase = block.lastBaseline(baseline);
const subFont = PARAMS.subtitle && !compact ? fitLine(PARAMS.subtitle, { size: 38, min: 26, weight: 400, maxW: 1400 }) : null;

// glowing units drifting behind the words, kept out of the band the title sits in
const DRIFT = [];
for (let i = 0; i < 34; i++) {
  const top = i % 2 === 0, h1 = hash(i * 3.1 + 1), h2 = hash(i * 5.3 + 2), h3 = hash(i * 7.7 + 3);
  DRIFT.push({
    x: 90 + h1 * (W - 180), y: top ? H * (90 + h2 * 210) / 1080 : H * (800 + h2 * 200) / 1080, size: 9 + h3 * 13,
    color: SERIES[i % 6], speed: 5 + h2 * 10, phase: h3 * 6.283, born: 0.05 + h1 * 1.1,
  });
}

scene.render = t => {
  backdrop({ glowX: W / 2, glowY: H * 520 / 1080, glowR: 1250 });
  const env = sceneEnv(t), z = lerp(1, 1.045, ease.inOutCubic(clamp(t / DUR)));
  g.save();
  g.translate(W / 2, H / 2); g.scale(z); g.translate(-W / 2, -H / 2);
  for (const d of DRIFT) {
    const a = prog(t, d.born, 0.9, ease.outCubic) * env * (0.34 + 0.22 * Math.sin(t * 1.3 + d.phase));
    unitTile(d.x + Math.sin(t * 0.5 + d.phase) * 10, d.y - t * d.speed, d.size, d.color, 12, a);
  }
  g.restore();
  vignette(0.5);
  g.save();
  g.alpha(env);
  if (PARAMS.eyebrow) eyebrow(PARAMS.eyebrow, W / 2, baseline - block.size * 0.98 - 30, prog(t, T0 - 0.3, 0.6, ease.outCubic), 'center');
  block.draw(W / 2, baseline, prog(t, T0, 1.1, ease.linear), {
    color: i => (isAccent(i) ? P.pooled : P.ink),
    glow: i => (isAccent(i) ? 14 : 0),
  });
  const r = prog(t, T1, 0.8, ease.outCubic);
  if (r > 0) g.path(line(W / 2 - 130 * r, lastBase + 46, W / 2 + 130 * r, lastBase + 46), { color: P.hub, stroke: 3.5, cap: 'round', glow: 12, alpha: r });
  if (subBlock) subBlock.draw(W / 2, lastBase + 108, prog(t, T1 + 0.15, 0.7, ease.outCubic), { color: () => P.ink2 });
  if (subFont) {
    const a = prog(t, T1 + 0.15, 0.7, ease.outCubic);
    g.text(PARAMS.subtitle, 960, lastBase + 108 + (1 - a) * 14, { color: P.ink2, alpha: a }, { ...subFont, align: 'center' });
  }
  g.restore();
};
