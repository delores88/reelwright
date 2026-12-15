// Headless checks for "Get the film engine" and the FFmpeg version floor (0.8.0), driven through the
// browser preview in the light and the dark theme:
//   - FFmpeg 7.1 on the PATH is passed over: the screen opens on start, FFmpeg is to download, and
//     its row says which copy was found and that Reelwright needs 9.0 or later; Download installs
//     9.1 and the row then reads "On this computer", the note gone;
//   - FFmpeg 9.0.2 on the PATH is used: its row says it was found on PATH, with its version, and
//     the download is the narrator model alone.
// The new line is measured in the page: not red, and its text at 4.5:1 or more against what is
// really behind it. Screenshots of each state go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/setup.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
mkdirSync(SHOTS, { recursive: true });
const STATE_ITEM = "reelwright.window.v1";
const TOO_OLD = "Found FFmpeg 7.1 on PATH. Reelwright needs FFmpeg 9.0 or later. Download installs 9.1.";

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

/** A fresh start of the app with `query` (the preview's stand-in for this computer) in `theme`. */
async function start(theme, query) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme, view: "studio", mode: "auto", onboarded: true }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(new URL(query, URL0).href);
  await page.waitForSelector(".vsw");
  return { page, ctx, errors };
}

/** The FFmpeg row as a person reads it. */
const ffmpegRow = (page) =>
  page.evaluate(() => {
    const row = document.querySelector('[data-need="ffmpeg"]');
    return {
      here: row?.classList.contains("here") ?? null,
      status: row?.querySelector(".nt .num")?.textContent?.trim() ?? null,
      tooOld: row?.querySelector("[data-too-old]")?.textContent?.replace(/\s+/g, " ").trim() ?? null,
      found: row?.querySelector("[data-found]")?.textContent?.replace(/\s+/g, " ").trim() ?? null,
    };
  });

/** The element's text colour, whether it is red, and its contrast against what is behind it. */
const measure = (page, selector) =>
  page.evaluate((sel) => {
    const el = document.querySelector(sel);
    const rgba = (s) => {
      const m = s.match(/rgba?\(([^)]+)\)/);
      if (!m) return [0, 0, 0, 0];
      const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number);
      return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
    };
    const over = (top, bottom) => {
      const a = top[3] + bottom[3] * (1 - top[3]);
      if (!a) return [0, 0, 0, 0];
      return [0, 1, 2].map((i) => (top[i] * top[3] + bottom[i] * bottom[3] * (1 - top[3])) / a).concat(a);
    };
    // What is behind: the backgrounds from the page down to the element, composited.
    const chain = [];
    for (let e = el; e; e = e.parentElement) chain.unshift(e);
    let bg = [255, 255, 255, 1];
    let opacity = 1;
    for (const e of chain) {
      const cs = getComputedStyle(e);
      bg = over(rgba(cs.backgroundColor), bg);
      opacity *= Number(cs.opacity);
    }
    const c = rgba(getComputedStyle(el).color);
    const fg = over([c[0], c[1], c[2], c[3] * opacity], bg);
    const lum = (v) => {
      const [r, g, b] = v.slice(0, 3).map((x) => {
        x /= 255;
        return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const [l1, l2] = [lum(fg), lum(bg)].sort((a, b) => b - a);
    const [r, g, b] = fg;
    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const sat = max ? (max - min) / max : 0;
    let hue = 0;
    if (max !== min) hue = max === r ? (60 * (g - b)) / (max - min) : max === g ? 120 + (60 * (b - r)) / (max - min) : 240 + (60 * (r - g)) / (max - min);
    hue = (hue + 360) % 360;
    return { color: fg.slice(0, 3).map(Math.round), contrast: (l1 + 0.05) / (l2 + 0.05), red: sat > 0.4 && (hue < 25 || hue > 335) };
  }, selector);

for (const theme of ["light", "dark"]) {
  await check(`${theme}: FFmpeg 7.1 on the PATH is passed over; the screen opens on start and says why`, async () => {
    const { page, ctx, errors } = await start(theme, "?ffmpeg=old");
    await page.waitForSelector('[data-screen="setup"] [data-need="ffmpeg"]');
    const row = await ffmpegRow(page);
    assert(row.here === false, `FFmpeg reads as here: ${JSON.stringify(row)}`);
    assert(row.status === "119 MB", `FFmpeg's size: ${row.status}`);
    assert(row.tooOld === TOO_OLD, `the note: ${row.tooOld}`);
    assert(row.found === null, `a found line: ${row.found}`);
    const button = (await page.locator('[data-action="download"]').textContent()).trim();
    assert(button === "Download 119 MB", `the button: ${button}`);
    const m = await measure(page, '[data-need="ffmpeg"] [data-too-old]');
    assert(!m.red, `the note is red: rgb(${m.color})`);
    assert(m.contrast >= 4.5, `the note's contrast is ${m.contrast.toFixed(2)}:1 (rgb(${m.color}))`);
    await page.screenshot({ path: join(SHOTS, `setup-ffmpeg-too-old-${theme}.png`) });

    // Download installs 9.1: the row reads "On this computer", and the note is gone.
    await page.locator('[data-action="download"]').click();
    await page.waitForFunction(() => document.querySelector('[data-need="ffmpeg"]')?.classList.contains("here"), null, { timeout: 30000 });
    const after = await ffmpegRow(page);
    assert(after.status === "On this computer" && after.tooOld === null, `after the download: ${JSON.stringify(after)}`);
    assert(after.found === "found as component store", `after the download: ${after.found}`);
    await page.screenshot({ path: join(SHOTS, `setup-ffmpeg-installed-${theme}.png`) });
    assert(!errors.length, errors.join("\n"));
    await ctx.close();
    return `contrast ${m.contrast.toFixed(2)}:1, rgb(${m.color}); then installed from the store`;
  });

  await check(`${theme}: FFmpeg 9.0.2 on the PATH is used, and its row says so with the version`, async () => {
    const { page, ctx, errors } = await start(theme, "?ffmpeg=path&setup=missing");
    await page.waitForSelector('[data-screen="setup"] [data-need="ffmpeg"]');
    const row = await ffmpegRow(page);
    assert(row.here === true && row.status === "On this computer", `FFmpeg: ${JSON.stringify(row)}`);
    assert(row.found === "found already installed on this computer, version 9.0.2", `the found line: ${row.found}`);
    assert(row.tooOld === null, `a note: ${row.tooOld}`);
    const button = (await page.locator('[data-action="download"]').textContent()).trim();
    assert(button === "Download 3.00 GB", `the button: ${button}`);
    const m = await measure(page, '[data-need="ffmpeg"] [data-found]');
    assert(!m.red && m.contrast >= 4.5, `the found line: rgb(${m.color}), ${m.contrast.toFixed(2)}:1`);
    await page.screenshot({ path: join(SHOTS, `setup-ffmpeg-on-path-${theme}.png`) });
    assert(!errors.length, errors.join("\n"));
    await ctx.close();
    return `the narrator model alone is to download; contrast ${m.contrast.toFixed(2)}:1`;
  });
}

await browser.close();
console.log(`\n${results.length - failed} of ${results.length} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
