// Headless checks of the audio waveform (0.9.1), driven through the browser preview: the Edit dock's audio lanes
// (?edit=talk, ?edit=big) and the player's time strip for one clip (?clip=1) draw a clip's sound as thin vertical
// lines, from levels the test hands the preview (window.__rwLevels, as the engine's harness_levels gives them: 0-100
// every 0.05 s, 0 = -60 dBFS). Light and dark, at 100% and 150% display scaling:
//   - lines: one path of "M x y V y" segments, a unit across one device pixel, a line every two device pixels at
//     x = 2k + 0.5, its stroke one device pixel; on screen, a row through the middle alternates line and gap pixel by
//     pixel (not a solid block, not 3 px bars); also after Zoom in, and on a long clip zoomed in, which draws the part
//     on screen;
//   - heights on the dB scale (level / 100 of full scale, the clip's volume added as level = dB * 100 / 60): in a lane
//     the centre line two thirds down the clip and full scale 31% of the clip above and below it; in the strip the
//     middle and 45%. Full scale, -12 dBFS and -40 dBFS land there, and -40 dBFS is visibly above zero on screen;
//   - silence draws nothing, and between words the lines stop;
//   - the strip's part played so far is lit in the accent colour, cut between two lines.
// 0.8.2 drew one outline with linear height (normal sound near flat); 0.8.1 drew 3 px bars. Both fail here.
// Screenshots go to RW_SHOTS, with speech-like levels (peaks near -11 dBFS) at 150%.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/waveform.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import fs from "node:fs";
import zlib from "node:zlib";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "waveform");
fs.mkdirSync(SHOTS, { recursive: true });
const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

let passed = 0;
let failed = 0;
async function check(name, fn) {
  try {
    const said = await fn();
    passed++;
    console.log(`PASS ${name}${said ? ` — ${said}` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name} — ${e?.message ?? e}`);
  }
}
function assert(ok, msg) {
  if (!ok) throw new Error(msg);
}
const near = (a, b, eps) => Math.abs(a - b) <= eps;

/* ------------------------------------------------------------ levels and the scale */

/** `len` levels (0.05 s each): `v` throughout. */
const flat = (v, len = 2000) => Array.from({ length: len }, () => v);
/** 1 s of `v`, then 1 s of silence, and so on. */
const words = (v, len = 2000) => Array.from({ length: len }, (_, i) => (Math.floor(i / 20) % 2 ? 0 : v));
/**
 * Speech-like levels: words of 0.2-0.5 s peaking near -11 dBFS (level 82), short quiet gaps between them, and every
 * four to eight words a pause of 0.3-0.8 s, all near silence (-60 to -52 dBFS).
 */
function speech(len = 2000) {
  let seed = 7;
  const rnd = () => ((seed = (seed * 1103515245 + 12345) >>> 0) / 2 ** 32);
  const out = [];
  let next = 4;
  while (out.length < len) {
    const n = 4 + Math.floor(rnd() * 7);
    const peak = 76 + rnd() * 12;
    for (let i = 0; i < n; i++) out.push(Math.round(peak * (0.62 + 0.38 * Math.sin((Math.PI * (i + 0.5)) / n)) + (rnd() - 0.5) * 6));
    const gap = --next ? 1 + Math.floor(rnd() * 3) : 6 + Math.floor(rnd() * 11);
    if (!next) next = 4 + Math.floor(rnd() * 5);
    for (let i = 0; i < gap; i++) out.push(Math.round(rnd() * 14));
  }
  return out.slice(0, len);
}
/** The loudest level each of `cols` columns covers, from `from` to `to` seconds, as the waveform takes it. */
function columnPeaks(lv, from, to, cols) {
  const span = (to - from) / cols;
  return Array.from({ length: cols }, (_, k) => {
    const t0 = from + k * span;
    const s = Math.max(0, Math.floor(t0 / 0.05 + 1e-6));
    const e = Math.max(s + 1, Math.ceil((t0 + span) / 0.05 - 1e-6));
    let v = 0;
    for (let i = s; i < e; i++) v = Math.max(v, lv[i] ?? 0);
    return v;
  });
}
/** A level raised or lowered by a clip's volume, as a share of full scale on the dB scale (0..1). */
const share = (v, db) => (v > 0 ? Math.max(0, Math.min(1, (v + (db * 100) / 60) / 100)) : 0);
const LANE = { mid: 66.7, half: 31 };
const STRIP = { mid: 50, half: 45 };

/* ------------------------------------------------------------ pages */

async function open(theme, dpr, query, docks, levels) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 }, deviceScaleFactor: dpr });
  await ctx.addInitScript(([t, docks, lv]) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: docks, manual: docks }, onboarded: true }));
    window.__rwLevels = { "*": lv };
  }, [theme, docks, levels]);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  return { page, ctx, errors };
}

/** An svg waveform as drawn: its box, a unit across in device pixels, its paths, and each path's segments. */
function readWave(svg, host) {
  const r = svg.getBoundingClientRect();
  const hb = host.getBoundingClientRect();
  const paths = [...svg.querySelectorAll("path")];
  const p = paths[0];
  const d = p?.getAttribute("d") ?? "";
  const parts = d.match(/M[^M]*/g) ?? [];
  const segs = [];
  let odd = 0;
  for (const s of parts) {
    const m = /^M(-?\d+(?:\.\d+)?) (-?\d+(?:\.\d+)?)V(-?\d+(?:\.\d+)?)$/.exec(s);
    if (m) segs.push({ x: +m[1], y0: +m[2], y1: +m[3] });
    else odd++;
  }
  const cs = p ? getComputedStyle(p) : null;
  return {
    left: r.left - hb.left,
    top: r.top - hb.top,
    w: r.width,
    h: r.height,
    vbW: svg.viewBox.baseVal.width,
    vbH: svg.viewBox.baseVal.height,
    paths: paths.length,
    other: svg.querySelectorAll(":scope > rect, :scope > polygon, :scope > polyline").length,
    rest: d.replace(/M[^M]*/g, "").trim().length,
    odd,
    segs,
    stroke: cs?.strokeWidth ?? null,
    fill: cs?.fill ?? null,
    nonScaling: p?.getAttribute("vector-effect") === "non-scaling-stroke",
  };
}

/** Each audio clip in the Edit dock: its box, volume, source span and its waveform as drawn. */
const lanes = (page) =>
  page.evaluate((readWaveSrc) => {
    const readWave = new Function(`return (${readWaveSrc})`)();
    const tl = window.__rwPreview.timeline();
    const items = new Map(tl.tracks.filter((t) => t.kind === "audio").flatMap((t) => t.items.map((i) => [i.id, i])));
    return [...document.querySelectorAll('[data-dock="edit"] .edit.k-aud')].map((el) => {
      const r = el.getBoundingClientRect();
      const id = el.getAttribute("data-item");
      const it = items.get(id);
      const svg = el.querySelector("svg.edwave");
      return {
        id,
        volume: it?.muted ? -60 : (it?.volume_db ?? 0),
        inn: it?.in ?? 0,
        out: it?.out ?? 0,
        x: r.x,
        y: r.y,
        w: r.width,
        h: r.height,
        svgs: el.querySelectorAll("svg.edwave").length,
        wave: svg ? readWave(svg, el) : null,
      };
    });
  }, readWave.toString());

async function lanesDrawn(page) {
  await page.waitForSelector('[data-dock="edit"] .edit.k-aud svg.edwave path', { timeout: 20000, state: "attached" });
  await page.waitForTimeout(400);
  return lanes(page);
}

/**
 * The line checks for a waveform: one path of "M x y V y" segments and nothing else; a unit across is a device pixel;
 * each line at 2k + 0.5; its stroke one device pixel; `cols` columns when given, and every column drawn when `full`.
 */
function linesShape(name, wv, dpr, { cols, full }) {
  assert(wv, `${name}: no waveform drawn`);
  assert(wv.paths >= 1 && wv.other === 0 && wv.rest === 0 && wv.odd === 0, `${name}: ${wv.paths} paths, ${wv.other} other shapes, ${wv.odd} segments that are not "M x y V y" (thin vertical lines wanted)`);
  assert(wv.vbH === 100, `${name}: the box is ${wv.vbH} high`);
  assert(near(wv.vbW, wv.w * dpr, 0.05), `${name}: the box is ${wv.vbW} units across ${wv.w.toFixed(2)} px at ${dpr}x (a unit a device pixel wanted)`);
  assert(wv.nonScaling && wv.stroke && near(parseFloat(wv.stroke), 1 / dpr, 0.01), `${name}: stroke ${wv.stroke}${wv.nonScaling ? "" : " (scaled)"}, not one device pixel (${(1 / dpr).toFixed(3)}px)`);
  assert(wv.fill === "none", `${name}: the lines are filled (${wv.fill})`);
  for (let i = 0; i < wv.segs.length; i++) {
    const s = wv.segs[i];
    assert(near((s.x - 0.5) / 2, Math.round((s.x - 0.5) / 2), 1e-6), `${name}: a line at x = ${s.x} (lines at 2k + 0.5 wanted: one device pixel, then a gap of one)`);
    if (i) assert(s.x > wv.segs[i - 1].x, `${name}: lines out of order at ${s.x}`);
    if (i && full) assert(s.x - wv.segs[i - 1].x === 2, `${name}: lines at ${wv.segs[i - 1].x} and ${s.x} (one every two device pixels wanted)`);
  }
  if (cols !== undefined) assert(near(wv.vbW, cols * 2, 0.05), `${name}: ${wv.vbW / 2} columns, wanted ${cols}`);
  if (full) assert(wv.segs.length === Math.round(wv.vbW / 2), `${name}: ${wv.segs.length} lines for ${wv.vbW / 2} columns`);
}

/** Every line of a waveform `half` above and below `mid` (0..100 of the box). */
function heights(name, wv, mid, half) {
  if (half <= 0) {
    assert(wv.segs.length === 0, `${name}: ${wv.segs.length} lines drawn for silence`);
    return;
  }
  assert(wv.segs.length > 0 && wv.odd === 0, `${name}: ${wv.segs.length} lines and ${wv.odd} other segments drawn (lines wanted)`);
  for (const s of wv.segs) assert(near(s.y0, mid - half, 0.11) && near(s.y1, mid + half, 0.11), `${name}: a line runs ${s.y0}..${s.y1} of 100, wanted ${(mid - half).toFixed(2)}..${(mid + half).toFixed(2)}`);
}

/* ------------------------------------------------------------ pixels */

/** A PNG (8-bit RGB or RGBA, as the browser writes them) as pixels. */
function png(buf) {
  let p = 8;
  let w = 0;
  let h = 0;
  let ct = 0;
  let bd = 0;
  let il = 0;
  const idat = [];
  while (p < buf.length) {
    const len = buf.readUInt32BE(p);
    const type = buf.toString("ascii", p + 4, p + 8);
    const data = buf.subarray(p + 8, p + 8 + len);
    if (type === "IHDR") [w, h, bd, ct, il] = [data.readUInt32BE(0), data.readUInt32BE(4), data[8], data[9], data[12]];
    else if (type === "IDAT") idat.push(data);
    else if (type === "IEND") break;
    p += 12 + len;
  }
  if (bd !== 8 || (ct !== 2 && ct !== 6) || il) throw new Error(`a PNG of ${bd} bits, colour type ${ct}, interlace ${il}`);
  const bpp = ct === 6 ? 4 : 3;
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = w * bpp;
  const out = Buffer.alloc(h * stride);
  for (let y = 0; y < h; y++) {
    const f = raw[y * (stride + 1)];
    const src = y * (stride + 1) + 1;
    for (let x = 0; x < stride; x++) {
      const a = x >= bpp ? out[y * stride + x - bpp] : 0;
      const b = y ? out[(y - 1) * stride + x] : 0;
      const c = x >= bpp && y ? out[(y - 1) * stride + x - bpp] : 0;
      let v = raw[src + x];
      if (f === 1) v += a;
      else if (f === 2) v += b;
      else if (f === 3) v += (a + b) >> 1;
      else if (f === 4) {
        const q = a + b - c;
        const [pa, pb, pc] = [Math.abs(q - a), Math.abs(q - b), Math.abs(q - c)];
        v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      out[y * stride + x] = v & 255;
    }
  }
  const rgb = (x, y) => {
    const i = y * stride + x * bpp;
    return [out[i], out[i + 1], out[i + 2]];
  };
  const lum = (x, y) => {
    const [r, g, b] = rgb(x, y);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  return { w, h, rgb, lum };
}

/** A screenshot of a box (CSS px) at device scale, as pixels; also saved when `file` is given. */
async function grab(page, box, file) {
  const buf = await page.screenshot({ clip: box, ...(file ? { path: file } : {}) });
  return png(buf);
}

/**
 * A row of pixels from x0 to x1 (device px): how far the lightest and darkest differ, and the runs of pixels on either
 * side of halfway. Thin lines with gaps show as runs of one pixel each, line and gap in turn.
 */
function row(img, y, x0, x1) {
  const L = [];
  for (let x = x0; x < x1; x++) L.push(img.lum(x, y));
  const lo = Math.min(...L);
  const hi = Math.max(...L);
  const cut = (lo + hi) / 2;
  const cls = L.map((v) => v > cut);
  const runs = [];
  let n = 1;
  for (let i = 1; i <= cls.length; i++) {
    if (i < cls.length && cls[i] === cls[i - 1]) n++;
    else {
      runs.push(n);
      n = 1;
    }
  }
  const inner = runs.slice(1, -1);
  const ones = inner.filter((r) => r === 1).length;
  return { contrast: hi - lo, runs: inner.length, ones, longest: Math.max(0, ...inner), cls, cut };
}

/** A row that alternates line and gap, one device pixel each, with clear contrast. */
function alternates(name, r, span) {
  assert(r.contrast >= 25, `${name}: the row through the middle is one tone (contrast ${r.contrast.toFixed(0)} of 255): no separate lines`);
  assert(r.runs >= span * 0.9, `${name}: ${r.runs} runs of line and gap across ${span} device px (one a pixel wanted)`);
  assert(r.ones >= r.runs * 0.97, `${name}: only ${r.ones} of ${r.runs} runs are one device pixel; the longest is ${r.longest} px`);
  return `${r.runs} one-pixel runs of ${span} px, contrast ${r.contrast.toFixed(0)}`;
}

/** How many device pixels tall the line at column x is, around row y: pixels that differ from the gap beside them. */
function lineHeight(img, x, y, contrast) {
  const lit = (yy) => yy >= 0 && yy < img.h && Math.abs(img.lum(x, yy) - img.lum(x + 1, yy)) > contrast / 2;
  if (!lit(y)) return 0;
  let a = y;
  let b = y;
  while (lit(a - 1)) a--;
  while (lit(b + 1)) b++;
  return b - a + 1;
}

/** Columns of a row that are lines, not gaps: the side of halfway the gap's tone (the clip's own) is not on. */
function lineCols(r, bgLum, x0) {
  const lineSide = !(bgLum > r.cut);
  const out = [];
  r.cls.forEach((c, i) => c === lineSide && out.push(x0 + i));
  return out;
}

/* ------------------------------------------------------------ the checks */

for (const theme of ["light", "dark"]) {
  for (const dpr of [1, 1.5]) {
    const tag = `${theme}, ${dpr * 100}%`;
    const lanePixels = async (page, l, file) => {
      const img = await grab(page, { x: l.x, y: l.y, width: l.w, height: l.h }, file);
      const y = Math.round((LANE.mid / 100) * img.h);
      const x0 = Math.round(6 * dpr);
      const x1 = Math.min(img.w - Math.round(6 * dpr), x0 + Math.round(900 * dpr));
      // The clip's own tone: under the name, right of it, above the lines.
      const bg = img.lum(Math.round(img.w * 0.85), Math.round(img.h * 0.28));
      return { img, y, x0, x1, bg, r: row(img, y, x0, x1) };
    };

    await check(`${tag}: an audio lane draws thin vertical lines, one device pixel wide with a device pixel between, full scale 31% of the clip above and below a centre line two thirds down; also after Zoom in`, async () => {
      const { page, ctx, errors } = await open(theme, dpr, "?edit=talk", ["director", "edit"], flat(100));
      try {
        const ls = await lanesDrawn(page);
        assert(ls.length >= 2, `${ls.length} audio clips drawn`);
        const said = [];
        for (const l of ls) {
          linesShape(l.id, l.wave, dpr, { cols: Math.floor((l.w * dpr) / 2), full: share(100, l.volume) > 0 });
          assert(near(l.wave.left, 0, 0.01) && near(l.wave.top, 0, 0.5) && near(l.wave.h, l.h, 0.5), `${l.id}: the lines' box sits at ${l.wave.left},${l.wave.top} and is ${l.wave.h} px high in a ${l.h} px clip`);
          heights(l.id, l.wave, LANE.mid, share(100, l.volume) * LANE.half);
          said.push(`${l.id} ${l.volume} dB: ${l.wave.segs.length} lines`);
        }
        const c = ls.find((l) => l.volume === 0);
        const px = await lanePixels(page, c, join(SHOTS, `lane-full-${theme}-${dpr * 100}.png`));
        said.push(alternates(`${c.id} on screen`, px.r, px.x1 - px.x0));
        const before = c.w;
        await page.locator('[data-dock="edit"] button[title^="Zoom in"], [data-dock="edit"] button[aria-label^="Zoom in"]').first().click({ timeout: 3000 });
        await page.waitForFunction(([id, w]) => (document.querySelector(`[data-dock="edit"] [data-item="${id}"]`)?.getBoundingClientRect().width ?? 0) > w * 1.2, [c.id, before], { timeout: 3000 });
        await page.waitForTimeout(300);
        const z = (await lanes(page)).find((l) => l.id === c.id);
        linesShape(`${z.id} zoomed in`, z.wave, dpr, { cols: Math.floor((z.w * dpr) / 2), full: true });
        heights(`${z.id} zoomed in`, z.wave, LANE.mid, LANE.half);
        const zp = await lanePixels(page, z);
        said.push(`zoomed in ${before.toFixed(0)} -> ${z.w.toFixed(0)} px: ${z.wave.segs.length} lines, ${alternates(`${z.id} zoomed in, on screen`, zp.r, zp.x1 - zp.x0)}`);
        assert(errors.length === 0, errors.join(" | "));
        return said.join("; ");
      } finally {
        await ctx.close();
      }
    });

    await check(`${tag}: heights are on the dB scale: full scale, -12 dBFS (four fifths) and -40 dBFS (a third, visibly above zero) land where they should, the clip's volume added`, async () => {
      const said = [];
      for (const [v, dbfs] of [
        [100, 0],
        [80, -12],
        [33, -40],
      ]) {
        const { page, ctx, errors } = await open(theme, dpr, "?edit=talk", ["director", "edit"], flat(v));
        try {
          const ls = await lanesDrawn(page);
          for (const l of ls) heights(`${l.id} at ${dbfs} dBFS, ${l.volume} dB`, l.wave, LANE.mid, share(v, l.volume) * LANE.half);
          // On screen: the narration's lines are as tall as that.
          const c = ls.find((l) => l.volume === 0);
          const px = await lanePixels(page, c);
          const cols = lineCols(px.r, px.bg, px.x0).filter((x) => x > px.x0 + 20 && x < px.x1 - 20);
          assert(cols.length > 20, `${c.id} at ${dbfs} dBFS: ${cols.length} line pixels across the row through the middle`);
          const tall = cols.slice(0, 40).map((x) => lineHeight(px.img, x, px.y, px.r.contrast));
          tall.sort((a, b) => a - b);
          const got = tall[tall.length >> 1];
          const want = ((2 * share(v, 0) * LANE.half) / 100) * px.img.h;
          assert(near(got, want, 2.5), `${c.id} at ${dbfs} dBFS: lines ${got} device px tall on screen, wanted about ${want.toFixed(1)}`);
          if (dbfs === -40) assert(got >= 4 * dpr, `${c.id} at -40 dBFS: lines only ${got} device px tall`);
          said.push(`${dbfs} dBFS: ${(share(v, 0) * 100).toFixed(0)}% of full scale, ${got} device px tall (wanted ${want.toFixed(1)})`);
          assert(errors.length === 0, errors.join(" | "));
        } finally {
          await ctx.close();
        }
      }
      return said.join("; ");
    });

    await check(`${tag}: silence draws nothing: between words the lines stop, and a silent clip has no lines`, async () => {
      const said = [];
      {
        const { page, ctx, errors } = await open(theme, dpr, "?edit=talk", ["director", "edit"], words(80));
        try {
          const ls = await lanesDrawn(page);
          for (const l of ls) {
            linesShape(l.id, l.wave, dpr, { cols: Math.floor((l.w * dpr) / 2), full: false });
            heights(l.id, l.wave, LANE.mid, share(80, l.volume) * LANE.half);
            // Each column holds the loudest level of its time: drawn where that is a word, not where it is silent.
            const cols = Math.floor((l.w * dpr) / 2);
            const drawn = new Set(l.wave.segs.map((s) => (s.x - 0.5) / 2));
            let wrong = 0;
            let quiet = 0;
            columnPeaks(words(80), l.inn, l.out, cols).forEach((v, k) => {
              const want = share(v, l.volume) > 0;
              if (!want) quiet++;
              if (want !== drawn.has(k)) wrong++;
            });
            assert(quiet > cols * 0.3, `${l.id}: only ${quiet} of ${cols} columns are silent`);
            assert(wrong === 0, `${l.id}: ${wrong} of ${cols} columns drawn where silent or missing where there are words`);
            said.push(`${l.id}: ${l.wave.segs.length} lines, ${quiet} silent columns empty`);
          }
          assert(errors.length === 0, errors.join(" | "));
        } finally {
          await ctx.close();
        }
      }
      {
        const { page, ctx, errors } = await open(theme, dpr, "?edit=talk", ["director", "edit"], flat(0));
        try {
          const ls = await lanesDrawn(page);
          for (const l of ls) assert(l.wave && l.wave.segs.length === 0 && l.wave.odd === 0 && l.wave.rest === 0, `${l.id}: silence draws ${l.wave?.segs.length} lines and ${l.wave?.odd} other segments`);
          const c = ls.find((l) => l.volume === 0);
          const px = await lanePixels(page, c);
          assert(px.r.contrast < 12, `${c.id}: silence shows on screen (contrast ${px.r.contrast.toFixed(0)} across the middle row)`);
          said.push("a silent clip: no lines");
          assert(errors.length === 0, errors.join(" | "));
        } finally {
          await ctx.close();
        }
      }
      return said.join("; ");
    });

    await check(`${tag}: the player's time strip draws the same thin lines, centred, full scale 45% above and below, lit in the accent colour up to the playhead`, async () => {
      const said = [];
      for (const v of [100, 80]) {
        const { page, ctx, errors } = await open(theme, dpr, "?chats=1&clip=1", ["director", "look"], flat(v));
        try {
          await page.waitForSelector(".fwave path", { timeout: 20000, state: "attached" });
          await page.waitForTimeout(600);
          const s = await page.evaluate((readWaveSrc) => {
            const readWave = new Function(`return (${readWaveSrc})`)();
            const svg = document.querySelector(".fwave");
            const host = svg.parentElement;
            const r = host.getBoundingClientRect();
            const [base, on] = [...svg.querySelectorAll("path")];
            const rect = svg.querySelector("clipPath rect");
            const lit = on ? document.getElementById(on.getAttribute("clip-path").slice(5, -1)) : null;
            const ph = host.querySelector(".phd")?.getBoundingClientRect();
            return {
              wave: readWave(svg, svg),
              box: { x: r.x, y: r.y, width: r.width, height: r.height },
              same: base && on && base.getAttribute("d") === on.getAttribute("d"),
              litW: rect ? Number(rect.getAttribute("width")) : null,
              litIsRect: lit?.querySelector("rect") === rect,
              onStroke: on ? getComputedStyle(on).stroke : null,
              accent: (() => {
                const t = document.createElement("i");
                t.style.color = "var(--accent)";
                document.body.append(t);
                const c = getComputedStyle(t).color;
                t.remove();
                return c;
              })(),
              ph: ph ? { x: ph.x - r.x, w: ph.width } : null,
            };
          }, readWave.toString());
          const wv = s.wave;
          wv.left = 0;
          const cols = Math.floor((wv.w * dpr) / 2);
          assert(wv.paths === 2 && s.same, `${wv.paths} paths (the lines and their lit part wanted)`);
          linesShape(`strip at ${v}`, wv, dpr, { cols, full: true });
          heights(`strip at ${v}`, wv, STRIP.mid, share(v, 0) * STRIP.half);
          assert(s.litIsRect && s.litW > 0 && s.litW < wv.vbW, `the lit part is ${s.litW} of ${wv.vbW} units`);
          assert(s.litW % 2 === 0, `the lit part ends at ${s.litW}, inside a line (it should end between two)`);
          assert(s.onStroke === s.accent, `the lit lines are ${s.onStroke}, not the accent colour ${s.accent}`);
          if (v === 100) {
            // On screen: a row through the middle, past the playhead, alternates line and gap; before it the lines are lit.
            const file = join(SHOTS, `strip-full-${theme}-${dpr * 100}.png`);
            const img = await grab(page, s.box, file);
            const y = Math.round(img.h / 2);
            const litPx = Math.round((s.litW / wv.vbW) * img.w);
            const x0 = litPx + Math.round(12 * dpr);
            const x1 = img.w - Math.round(6 * dpr);
            const r = row(img, y, x0, x1);
            said.push(`not played: ${alternates("the strip past the playhead", r, x1 - x0)}`);
            if (litPx > 40 * dpr) {
              const rl = row(img, y, Math.round(6 * dpr), litPx - Math.round(12 * dpr));
              const gapL = img.lum(Math.round(litPx / 2), Math.round(img.h * 0.02));
              const gapR = img.lum(Math.round((x0 + x1) / 2), Math.round(img.h * 0.02));
              const colsL = lineCols(rl, gapL, Math.round(6 * dpr));
              const colsR = lineCols(r, gapR, x0);
              const avg = (cs) => [0, 1, 2].map((ch) => cs.reduce((a, x) => a + img.rgb(x, y)[ch], 0) / Math.max(1, cs.length));
              const [a, b] = [avg(colsL), avg(colsR)];
              const dist = Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
              assert(dist > 40, `the played lines look like the rest on screen (colour distance ${dist.toFixed(0)})`);
              said.push(`played lines rgb(${a.map((c) => c.toFixed(0))}) against rgb(${b.map((c) => c.toFixed(0))})`);
            }
          }
          said.push(`at ${v}: ${wv.segs.length} lines, ${(STRIP.mid - share(v, 0) * STRIP.half).toFixed(1)}..${(STRIP.mid + share(v, 0) * STRIP.half).toFixed(1)} of 100, lit ${s.litW / 2} columns`);
          assert(errors.length === 0, errors.join(" | "));
        } finally {
          await ctx.close();
        }
      }
      return said.join("; ");
    });

    await check(`${tag}: a long clip zoomed right in draws its lines across what is on screen, also after scrolling, a few thousand at most`, async () => {
      const { page, ctx, errors } = await open(theme, dpr, "?edit=big", ["director", "edit"], flat(80, 10000));
      try {
        await page.waitForSelector('[data-item="music-1"] svg.edwave path', { timeout: 20000, state: "attached" });
        await page.locator(".edtl").focus();
        for (let i = 0; i < 14; i++) await page.keyboard.press("=");
        await page.waitForTimeout(400);
        const said = [];
        for (const where of [0.5, 0.9]) {
          await page.evaluate((f) => {
            const s = document.querySelector(".edscroll");
            s.scrollLeft = (s.scrollWidth - s.clientWidth) * f;
          }, where);
          await page.waitForTimeout(400);
          const m = await page.evaluate((readWaveSrc) => {
            const readWave = new Function(`return (${readWaveSrc})`)();
            const el = document.querySelector('[data-item="music-1"]');
            const s = document.querySelector(".edscroll").getBoundingClientRect();
            const lane = document.querySelector(".edlane")?.getBoundingClientRect();
            const r = el.getBoundingClientRect();
            const svg = el.querySelector("svg.edwave");
            const b = svg.getBoundingClientRect();
            const it = window.__rwPreview.timeline().tracks.flatMap((t) => t.items).find((i) => i.id === "music-1");
            return { w: r.width, from: Math.max(r.left, lane ? lane.left : s.left, s.left + 128), to: Math.min(r.right, s.right), a: b.left, b: b.right, volume: it.volume_db, wave: readWave(svg, el) };
          }, readWave.toString());
          assert(m.w * dpr > 2 * 6000, `music-1 is only ${m.w.toFixed(0)} px wide zoomed in`);
          linesShape(`music-1 at ${where * 100}%`, m.wave, dpr, { full: true });
          heights(`music-1 at ${where * 100}%`, m.wave, LANE.mid, share(80, m.volume) * LANE.half);
          assert(m.a <= m.from + 0.5 && m.b >= m.to - 0.5, `music-1's lines run ${m.a.toFixed(0)}..${m.b.toFixed(0)} px but the clip shows ${m.from.toFixed(0)}..${m.to.toFixed(0)}`);
          assert(m.wave.segs.length <= 9000, `music-1 draws ${m.wave.segs.length} lines at once`);
          // Layout keeps positions in 1/64 px, so the grid holds to about a hundredth of a column.
          const grid = ((m.wave.left * dpr) / 2) % 1;
          assert(grid < 0.02 || grid > 0.98, `music-1's lines start ${m.wave.left} px into the clip, off its two-pixel grid`);
          said.push(`at ${where * 100}%: ${m.wave.segs.length} lines over ${m.a.toFixed(0)}..${m.b.toFixed(0)} px for ${m.from.toFixed(0)}..${m.to.toFixed(0)} on screen, clip ${m.w.toFixed(0)} px`);
        }
        assert(errors.length === 0, errors.join(" | "));
        return said.join("; ");
      } finally {
        await ctx.close();
      }
    });

    if (dpr === 1.5) {
      await check(`${tag}: speech-like levels (peaks near -11 dBFS) draw words and pauses, the words at about four fifths of full scale (screenshots)`, async () => {
        const said = [];
        {
          const { page, ctx, errors } = await open(theme, dpr, "?edit=talk", ["director", "edit"], speech());
          try {
            const ls = await lanesDrawn(page);
            const c = ls.find((l) => l.volume === 0);
            const hs = c.wave.segs.map((s) => (s.y1 - s.y0) / 2 / LANE.half).sort((a, b) => a - b);
            const top = hs[Math.floor(hs.length * 0.9)];
            assert(near(top, 0.82, 0.08), `${c.id}: the loud words reach ${(top * 100).toFixed(0)}% of full scale (about 82% wanted)`);
            // The pauses are near silence (-60 to -52 dBFS): short lines or none, wherever a column holds only pause.
            const cols = Math.floor(c.wave.vbW / 2);
            const pauses = cols - hs.filter((h) => h >= 0.2).length;
            const want = columnPeaks(speech(), c.inn, c.out, cols).filter((v) => v < 20).length;
            assert(want >= cols * 0.05 && pauses === want, `${c.id}: ${pauses} of ${cols} columns drawn as a pause (under a fifth of full scale), wanted ${want}`);
            await page.screenshot({ path: join(SHOTS, `lanes-speech-${theme}-150.png`), clip: await page.locator('[data-dock="edit"]').boundingBox() });
            said.push(`lane: loud words at ${(top * 100).toFixed(0)}% of full scale, ${pauses} of ${cols} columns a pause`);
            assert(errors.length === 0, errors.join(" | "));
          } finally {
            await ctx.close();
          }
        }
        {
          const { page, ctx, errors } = await open(theme, dpr, "?chats=1&clip=1", ["director", "look"], speech());
          try {
            await page.waitForSelector(".fwave path", { timeout: 20000, state: "attached" });
            await page.waitForTimeout(600);
            const box = await page.evaluate(() => {
              const r = document.querySelector(".fwave").parentElement.getBoundingClientRect();
              return { x: Math.max(0, r.x - 10), y: Math.max(0, r.y - 40), width: r.width + 20, height: r.height + 70 };
            });
            await page.screenshot({ path: join(SHOTS, `strip-speech-${theme}-150.png`), clip: box });
            said.push("strip shot");
            assert(errors.length === 0, errors.join(" | "));
          } finally {
            await ctx.close();
          }
        }
        return said.join("; ");
      });
    }
  }
}

await browser.close();
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
