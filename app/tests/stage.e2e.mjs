// Headless checks that what the player's stage shows over the picture never overlaps or runs off the stage:
// the scene's name, the running job's chip (or, with no job, the chip saying what plays), a note the Director
// is acting on pinned on the picture, and the note that the edit preview is of an older edit. Driven through
// the browser preview with the stage at its fullest (?publish=1: the film has a video; ?stagebusy=1: long
// scene names and a long acted note at 0:03), in the light and the dark theme, in the app's smallest window
// (960 x 1064, the player a 280 px column) and two larger ones:
//   - the film at 1:48 with a job running: the scene's name, the job chip and note 2's pin;
//   - the edit's preview playing, the chat writes a shorter edit, K stops it at 0:01 or so: the scene's
//     name, the job chip, note 5's pin and the older-edit note, all four at once;
//   - Stop on the job chip takes a real click; the chip saying what plays then takes its place.
// For each: every one of them (and everything inside it) is inside the stage, no two overlap, the scene's
// name keeps at least 100 px (or its whole text), and the chip's Stop and the note's Preview again are on top
// where a click lands. Before this, in the 280 px column the job chip lay over the scene's name, its finish
// time and Stop ran off the stage's edge, and a pinned note's text ran off the right of the picture.
// Screenshots of each window go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/stage.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const CLIP = join(here, "fixtures", "preview-clip.mp4");
mkdirSync(SHOTS, { recursive: true });

const results = [];
let failed = 0;
async function check(name, fn) {
  try {
    const note = await fn();
    results.push({ name, ok: true });
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    results.push({ name, ok: false });
    console.log(`FAIL ${name} — ${e?.stack ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** The studio in `theme` at `size`, the Director and the Edit timeline open, the film with a video and the stage at its fullest. */
async function open(theme, size) {
  const ctx = await browser.newContext({ viewport: size });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview plays every render as /preview-clip.mp4 and the film from its out\film.mp4; app/public carries
  // neither, so both get the 12 s test clip.
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.route("**/film.mp4*", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.goto(`${URL0}?publish=1&stagebusy=1`);
  await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}

/** An edit like the preview's own, its first video track holding `n` back-to-back clips over `total` s. */
async function edit(page, n, total) {
  return page.evaluate(([n, total]) => {
    const tl = window.__rwPreview.timeline();
    const clip = tl.tracks.flatMap((t) => t.items).find((i) => i.kind === "clip");
    tl.markers = [];
    for (const t of tl.tracks) t.items = [];
    const v = tl.tracks.find((t) => t.kind === "video");
    for (let k = 0; k < n; k++) v.items.push({ ...structuredClone(clip), id: `c${n}-${k}`, at: (k * total) / n, in: 0, out: total / n, speed: 1 });
    return tl;
  }, [n, total]);
}

/** The stage's overlays: which are there and every way they fail to sit cleanly on the stage. */
const layout = (page) =>
  page.evaluate(() => {
    const stage = document.querySelector(".stage");
    const st = stage.getBoundingClientRect();
    const PARTS = { name: ".stage .ov:not(.srcov)", chip: ".stage .jchip, .stage .srcov", pin: ".stage .onpin", old: "[data-old-preview]" };
    const found = {};
    for (const [k, sel] of Object.entries(PARTS)) {
      const el = document.querySelector(sel);
      if (el && el.getBoundingClientRect().width > 0) found[k] = el;
    }
    const box = (r) => `${Math.round(r.left - st.left)},${Math.round(r.top - st.top)} ${Math.round(r.width)}x${Math.round(r.height)}`;
    const inside = (r, o) => r.left >= o.left - 0.5 && r.right <= o.right + 0.5 && r.top >= o.top - 0.5 && r.bottom <= o.bottom + 0.5;
    const meet = (a, b) => !(a.right <= b.left + 0.5 || a.left >= b.right - 0.5 || a.bottom <= b.top + 0.5 || a.top >= b.bottom - 0.5);
    // Each part's ink: its own box and everything drawn inside it (a label nudged 2 px above the pin's head counts,
    // as does a finish time or a Stop pushed out of the job chip's box).
    const ink = {};
    const bad = [];
    for (const [k, el] of Object.entries(found)) {
      const r = el.getBoundingClientRect();
      let u = { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
      for (const d of el.querySelectorAll("*")) {
        const dr = d.getBoundingClientRect();
        if (dr.width === 0 || dr.height === 0 || getComputedStyle(d).visibility === "hidden") continue;
        if (!inside(dr, st)) bad.push(`${k}'s ${d.tagName.toLowerCase()}${typeof d.className === "string" && d.className ? `.${d.className.split(" ")[0]}` : ""} "${d.textContent.trim().slice(0, 24)}" runs off the stage (${box(dr)})`);
        u = { left: Math.min(u.left, dr.left), top: Math.min(u.top, dr.top), right: Math.max(u.right, dr.right), bottom: Math.max(u.bottom, dr.bottom) };
      }
      u.width = u.right - u.left;
      u.height = u.bottom - u.top;
      ink[k] = u;
      if (!inside(r, st)) bad.push(`${k} runs off the stage (${box(r)} in a ${Math.round(st.width)}x${Math.round(st.height)} stage)`);
    }
    const keys = Object.keys(found);
    for (let i = 0; i < keys.length; i++)
      for (let j = i + 1; j < keys.length; j++) {
        const a = ink[keys[i]];
        const b = ink[keys[j]];
        if (meet(a, b)) bad.push(`${keys[i]} (${box(a)}) overlaps ${keys[j]} (${box(b)})`);
      }
    if (found.name) {
      const n = found.name;
      const w = n.getBoundingClientRect().width;
      if (w < 100 && n.scrollWidth > n.clientWidth + 1) bad.push(`the scene's name is squeezed to ${Math.round(w)} px`);
    }
    // The buttons on them are on top where a click lands.
    for (const [k, sel] of [["chip", ".jchip .jstop"], ["old", "[data-old-preview] button"]]) {
      const b = found[k] && document.querySelector(sel);
      if (!b) continue;
      const br = b.getBoundingClientRect();
      const hit = document.elementFromPoint(br.x + br.width / 2, br.y + br.height / 2);
      if (!hit || !(hit === b || b.contains(hit))) bad.push(`${sel} is under ${hit ? `${hit.tagName.toLowerCase()}.${hit.className}` : "nothing (off the window)"}`);
    }
    return {
      parts: keys,
      bad,
      boxes: keys.map((k) => `${k} ${box(ink[k])}`).join(", "),
      stage: `${Math.round(st.width)}x${Math.round(st.height)}`,
    };
  });
async function clean(page, want, step) {
  const l = await layout(page);
  const missing = want.filter((k) => !l.parts.includes(k));
  assert(!missing.length, `${step}: the stage doesn't show ${missing.join(", ")} (it shows ${l.parts.join(", ") || "nothing"})`);
  assert(!l.bad.length, `${step}, ${l.stage} stage: ${l.bad.join("; ")}`);
  return l;
}

const SIZES = [
  { width: 960, height: 1064 },
  { width: 1280, height: 800 },
  { width: 1600, height: 1000 },
];
for (const theme of ["light", "dark"]) {
  for (const size of SIZES) {
    await check(`${theme} ${size.width}x${size.height}: the scene's name, the job chip, a pinned note and the older-edit note sit on the stage without overlapping; Stop and Preview again take real clicks`, async () => {
      const { page, ctx, errors } = await open(theme, size);
      try {
        // The film at 1:48 with a job running: note 2 is pinned on the picture.
        await page.waitForSelector(".stage .frame.vid", { timeout: 10000 });
        await page.waitForSelector(".stage .onpin", { timeout: 10000 });
        await page.waitForSelector(".stage .jchip", { timeout: 10000 });
        const a = await clean(page, ["name", "chip", "pin"], "the film at 1:48");
        // The edit's preview plays; the chat writes a shorter edit; K stops it before 0:07, so note 5 (0:03) is pinned.
        const own = page.locator(".edhb button", { hasText: /^\s*Preview/ }).first();
        if (await own.isVisible()) await own.click();
        else {
          await page.locator(".edhb button", { hasText: /^More/ }).click({ timeout: 3000 });
          await page.locator(".pop .pr", { hasText: /^\s*Preview/ }).first().click({ timeout: 3000 });
        }
        await page.waitForFunction(() => {
          const v = document.querySelector(".stage video");
          return !!v && !v.paused && v.currentTime > 0.5;
        }, null, { timeout: 20000 });
        await page.evaluate((tl) => window.__rwPreview.chatWritesTimeline(tl), await edit(page, 2, 4));
        await page.waitForSelector("[data-old-preview]", { timeout: 2000 });
        await page.locator(".edtl").focus();
        await page.keyboard.press("k");
        await page.waitForFunction(() => document.querySelector(".stage video")?.paused, null, { timeout: 2000 });
        await page.waitForSelector(".stage .onpin", { timeout: 3000 });
        const b = await clean(page, ["name", "chip", "pin", "old"], "the edit's older preview stopped at 0:0x");
        await page.screenshot({ path: join(SHOTS, `stage-${theme}-${size.width}.png`) });
        // Stop on the job chip: a real click (nothing forced) ends the job, and the chip saying what plays takes its place.
        await page.locator(".jchip .jstop").click({ timeout: 3000 });
        await page.waitForSelector(".stage .jchip", { state: "detached", timeout: 5000 });
        await page.waitForSelector(".stage .srcov", { timeout: 5000 });
        const c = await clean(page, ["name", "chip", "pin", "old"], "after Stop");
        assert(errors.length === 0, errors.join(" | "));
        return `${b.stage} stage; at 1:48 ${a.boxes}; stopped preview ${b.boxes}; after Stop ${c.boxes}`;
      } finally {
        await ctx.close();
      }
    });
  }
}

await browser.close();
console.log(`${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
