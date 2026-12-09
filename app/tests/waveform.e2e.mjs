// Headless checks of the audio waveform (0.8.2), driven through the browser preview: the Edit dock's audio lanes
// (?edit=talk) and the player's time strip for one clip (?clip=1) draw a clip's sound as one thin outline, one column a
// device pixel, from levels the test hands the preview (window.__rwLevels, as the engine's harness_levels gives them:
// 0-100 every 0.05 s, 0 = -60 dBFS). Light and dark, at 100% and 150% display scaling:
//   - a lane: one closed outline whose columns are the clip's width in device pixels, also after Zoom in; its stroke one
//     device pixel; its centre line two thirds down the clip; full scale reaches 31% of the clip above and below it, and
//     the clip's volume scales it (linear: the music bed at -18 dB is an eighth of the narration's height); silence is
//     the centre line;
//   - the time strip: the same outline, columns the strip's width in device pixels, centred, full scale 33% of the strip
//     above and below; the part played so far lit (clipped at the playhead).
// Before, a lane drew bars every 3 px and the strip 160 bars, both near full height, in dB.
// Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/waveform.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import fs from "node:fs";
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

/** 30 s of levels: `v` throughout. */
const flat = (v) => Array.from({ length: 600 }, () => v);
const amp = (v, db) => (v > 0 ? Math.min(1, 10 ** (((v - 100) * 60) / 100 / 20 + db / 20)) : 0);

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

/** Each audio clip's waveform as drawn: its box, the svg's columns, the outline's extent in the 0..100 box, and the clip. */
const lanes = (page) =>
  page.evaluate(() => {
    const tl = window.__rwPreview.timeline();
    const items = new Map(tl.tracks.filter((t) => t.kind === "audio").flatMap((t) => t.items.map((i) => [i.id, i])));
    return [...document.querySelectorAll('[data-dock="edit"] .edit.k-aud')].map((el) => {
      const svg = el.querySelector("svg.edwave");
      const paths = svg ? [...svg.querySelectorAll("path")] : [];
      const rects = svg ? svg.querySelectorAll("rect").length : 0;
      const b = paths[0]?.getBBox();
      const r = el.getBoundingClientRect();
      const id = el.getAttribute("data-item");
      const it = items.get(id);
      return {
        id,
        volume: it?.muted ? -60 : (it?.volume_db ?? 0),
        w: r.width,
        cols: svg?.viewBox.baseVal.width ?? 0,
        rows: svg?.viewBox.baseVal.height ?? 0,
        paths: paths.length,
        rects,
        moves: paths[0] ? (paths[0].getAttribute("d").match(/M/g) ?? []).length : 0,
        top: b ? b.y : null,
        bottom: b ? b.y + b.height : null,
        stroke: paths[0] ? getComputedStyle(paths[0]).strokeWidth : null,
        svgTop: svg ? svg.getBoundingClientRect().top - r.top : null,
        svgH: svg ? svg.getBoundingClientRect().height : null,
        h: r.height,
      };
    });
  });

async function lanesDrawn(page) {
  await page.waitForSelector('[data-dock="edit"] .edit.k-aud svg.edwave path', { timeout: 20000 });
  await page.waitForTimeout(400);
  return lanes(page);
}

/** The lane checks for levels `v` throughout. */
function laneShape(ls, dpr, v) {
  assert(ls.length >= 2, `${ls.length} audio clips drawn`);
  for (const l of ls) {
    assert(l.paths === 1 && l.rects === 0 && l.moves === 1, `${l.id}: ${l.paths} paths, ${l.rects} rects, ${l.moves} subpaths (one outline wanted)`);
    assert(l.cols === Math.min(6000, Math.max(8, Math.round(l.w * dpr))), `${l.id}: ${l.cols} columns for ${l.w} px at ${dpr}x (one a device pixel wanted)`);
    assert(l.rows === 100 && near(l.svgTop, 0, 0.5) && near(l.svgH, l.h, 0.5), `${l.id}: the waveform covers ${l.svgTop}..${l.svgH} of a ${l.h} px clip`);
    assert(l.stroke && near(parseFloat(l.stroke), 1 / dpr, 0.01), `${l.id}: stroke ${l.stroke}, not one device pixel (${(1 / dpr).toFixed(3)}px)`);
    const half = Math.max(0.35, amp(v, l.volume) * 31);
    assert(near(l.top, 66.7 - half, 0.6) && near(l.bottom, 66.7 + half, 0.6), `${l.id} at ${l.volume} dB: drawn ${l.top?.toFixed(1)}..${l.bottom?.toFixed(1)} of 100, wanted ${(66.7 - half).toFixed(1)}..${(66.7 + half).toFixed(1)}`);
  }
  return ls.map((l) => `${l.id} ${l.volume} dB: ${l.cols} cols, ${l.top.toFixed(1)}..${l.bottom.toFixed(1)}`).join("; ");
}

for (const theme of ["light", "dark"]) {
  for (const dpr of [1, 1.5]) {
    const tag = `${theme}, ${dpr * 100}%`;

    await check(`${tag}: an audio lane draws its sound as one thin outline, a column a device pixel, centred two thirds down the clip; full scale reaches 31% above and below, the clip's volume scales it, also after Zoom in`, async () => {
      const { page, ctx, errors } = await open(theme, dpr, "?edit=talk", ["director", "edit"], flat(100));
      try {
        let said = laneShape(await lanesDrawn(page), dpr, 100);
        await page.screenshot({ path: join(SHOTS, `lanes-full-${theme}-${dpr * 100}.png`), clip: await page.locator('[data-dock="edit"]').boundingBox() });
        const before = (await lanes(page))[0];
        await page.locator('[data-dock="edit"] button[title^="Zoom in"], [data-dock="edit"] button[aria-label^="Zoom in"]').first().click({ timeout: 3000 });
        await page.waitForFunction((w) => (document.querySelector('[data-dock="edit"] .edit.k-aud')?.getBoundingClientRect().width ?? 0) > w * 1.2, before.w, { timeout: 3000 });
        await page.waitForTimeout(300);
        const zoomed = await lanes(page);
        assert(zoomed[0].w > before.w * 1.2, `Zoom in left the clip ${zoomed[0].w} px wide (was ${before.w})`);
        said += ` | zoomed: ${laneShape(zoomed, dpr, 100)}`;
        assert(errors.length === 0, errors.join(" | "));
        return said;
      } finally {
        await ctx.close();
      }
    });

    await check(`${tag}: speech at -12 dBFS draws at a quarter of full scale (linear, not dB), and silence as the centre line`, async () => {
      for (const v of [80, 0]) {
        const { page, ctx, errors } = await open(theme, dpr, "?edit=talk", ["director", "edit"], flat(v));
        try {
          laneShape(await lanesDrawn(page), dpr, v);
          assert(errors.length === 0, errors.join(" | "));
        } finally {
          await ctx.close();
        }
      }
      return `-12 dBFS: ${(amp(80, 0) * 31).toFixed(1)} above and below the centre line; silence: the line`;
    });

    await check(`${tag}: the player's time strip draws the same outline, softer, a column a device pixel, centred, lit up to the playhead`, async () => {
      const { page, ctx, errors } = await open(theme, dpr, "?chats=1&clip=1", ["director", "look"], flat(100));
      try {
        await page.waitForSelector(".fwave path", { timeout: 20000, state: "attached" });
        await page.waitForTimeout(600);
        const s = await page.evaluate(() => {
          const svg = document.querySelector(".fwave");
          const [base, on] = [...svg.querySelectorAll("path")];
          const b = base.getBBox();
          const rect = svg.querySelector("clipPath rect");
          const lit = on ? document.getElementById(on.getAttribute("clip-path").slice(5, -1)) : null;
          return {
            w: svg.getBoundingClientRect().width,
            cols: svg.viewBox.baseVal.width,
            paths: svg.querySelectorAll("path").length,
            rects: svg.querySelectorAll(":scope > rect").length,
            top: b.y,
            bottom: b.y + b.height,
            stroke: getComputedStyle(base).strokeWidth,
            litW: rect ? Number(rect.getAttribute("width")) : null,
            litIsRect: lit?.querySelector("rect") === rect,
            baseOpacity: Number(getComputedStyle(base).strokeOpacity),
          };
        });
        assert(s.paths === 2 && s.rects === 0, `${s.paths} paths and ${s.rects} bars (an outline and its lit part wanted)`);
        assert(s.cols === Math.min(6000, Math.max(8, Math.round(s.w * dpr))), `${s.cols} columns for ${s.w} px at ${dpr}x`);
        assert(near(s.top, 50 - 33, 0.6) && near(s.bottom, 50 + 33, 0.6), `drawn ${s.top.toFixed(1)}..${s.bottom.toFixed(1)} of 100, wanted 17..83`);
        assert(near(parseFloat(s.stroke), 1 / dpr, 0.01), `stroke ${s.stroke}`);
        assert(s.litIsRect && s.litW > 0 && s.litW < s.cols, `the lit part is ${s.litW} of ${s.cols} columns`);
        assert(s.baseOpacity < 0.85, `the strip's outline is as strong as a lane's (stroke opacity ${s.baseOpacity})`);
        const box = await page.evaluate(() => {
          const r = document.querySelector(".fwave").parentElement.getBoundingClientRect();
          return { x: Math.max(0, r.x - 10), y: Math.max(0, r.y - 40), width: r.width + 20, height: r.height + 70 };
        });
        await page.screenshot({ path: join(SHOTS, `strip-full-${theme}-${dpr * 100}.png`), clip: box });
        assert(errors.length === 0, errors.join(" | "));
        return `${s.cols} columns, 17..83 of 100, lit ${s.litW} columns`;
      } finally {
        await ctx.close();
      }
    });
  }
}

await browser.close();
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
