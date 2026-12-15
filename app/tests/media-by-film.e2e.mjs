// Headless check that the Edit dock keeps each film's clip pictures and sound apart (0.9.2), driven
// through the browser preview. Two films can each have a clip at the same path (assets/clip.mp4) that
// are different files; 0.9.1 kept the waveform levels, the poster frames and the clip lengths by the
// path alone, so the second film's audio lanes drew the first film's sound. Here:
//   - film A (Front Desk Tour, ?edit=talk) opens with its sound loud: its audio lanes draw tall lines;
//   - the title bar's film switcher opens film B (The Missing Loaf), whose edit has the same clips by
//     the same paths but whose sound is quiet: its audio lanes draw short lines, asked of film B;
//   - back to film A by the switcher: its lanes are tall again.
//   - a file replaced under the same name (0.9.2): the window comes back with nothing changed and the
//     sound is not read again; with the file's size or its time last changed different, it is read
//     again and its lanes draw the new sound;
//   - a file replaced while another film is open: its lanes draw the new sound when its film opens again.
// What a file is (size, time last changed) is what the test hands the preview (window.__rwMedia, as the
// engine's harness_media gives it).
// The levels are what the test hands the preview (window.__rwLevels, as the engine's harness_levels gives
// them: 0-100 every 0.05 s), by which film is open when they are asked for. Light or dark by RW_THEME.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/media-by-film.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME as tests/nav.e2e.mjs.
import { createRequire } from "node:module";
import fs from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "media-by-film");
const THEME = process.env.RW_THEME ?? "dark";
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

/** Film A's sound (-3 dBFS throughout) and film B's (-42 dBFS), as levels 0-100 every 0.05 s. */
const LOUD = 95;
const QUIET = 30;

async function open() {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript(([theme, loud, quiet]) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
    const flat = (v) => Array.from({ length: 2000 }, () => v);
    // Every file's levels, by which film the test has open when the app asks for them.
    window.__rwFilm = "A";
    window.__rwAsked = [];
    window.__rwLevels = new Proxy({}, {
      get: (_, file) => {
        window.__rwAsked.push(`${window.__rwFilm}:${String(file)}`);
        return flat(window.__rwFilm === "A" ? loud : quiet);
      },
    });
  }, [THEME, LOUD, QUIET]);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + "?film=Front%20Desk%20Tour&edit=talk");
  await page.waitForSelector(".vsw");
  await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
  return { page, ctx, errors };
}

/** The tallest line of each audio lane's waveform, as a share of the lane's height (0..1), by clip. */
const laneHeights = (page) =>
  page.evaluate(() =>
    Object.fromEntries(
      [...document.querySelectorAll('[data-dock="edit"] .edit.k-aud')].map((el) => {
        const d = el.querySelector("svg.edwave path")?.getAttribute("d") ?? "";
        let top = 0;
        for (const m of d.matchAll(/M-?[\d.]+ (-?[\d.]+)V(-?[\d.]+)/g)) top = Math.max(top, Math.abs(+m[2] - +m[1]));
        return [el.getAttribute("data-item") ?? "?", top / 100];
      }),
    ),
  );
async function lanesDrawn(page, film) {
  await page.waitForFunction((f) => document.querySelector(".wt-film b")?.textContent === f, film, { timeout: 8000 });
  await page.waitForSelector('[data-dock="edit"] .edit.k-aud svg.edwave path', { timeout: 20000, state: "attached" });
  // The levels arrive after the first draw; let them land.
  await page.waitForTimeout(800);
  return laneHeights(page);
}
async function switchTo(page, typed, film, which) {
  await page.evaluate((w) => (window.__rwFilm = w), which);
  await page.locator(".wt-film").click();
  await page.waitForSelector('.fnd[data-finder="films"] input', { timeout: 3000 });
  await page.keyboard.type(typed);
  await page.keyboard.press("Enter");
  return lanesDrawn(page, film);
}
const summary = (h) => Object.entries(h).map(([k, v]) => `${k} ${(v * 100).toFixed(0)}%`).join(", ");
const all = (h, want) => Object.keys(h).length > 0 && Object.values(h).every((v) => Math.abs(v - want) < 0.03);

await check(`two films with the same clips by the same paths: each film's audio lanes draw its own sound (${THEME})`, async () => {
  const { page, ctx, errors } = await open();
  try {
    const a = await lanesDrawn(page, "Front Desk Tour");
    await page.screenshot({ path: join(SHOTS, `film-a-${THEME}.png`) });
    const b = await switchTo(page, "missing loaf", "The Missing Loaf", "B");
    await page.screenshot({ path: join(SHOTS, `film-b-${THEME}.png`) });
    const back = await switchTo(page, "front desk", "Front Desk Tour", "B");
    const asked = await page.evaluate(() => window.__rwAsked);
    // A clip's lines are its level on the dB scale, its volume added (the music sits lower): each
    // of film B's lanes is far below the same clip's lane in film A, whose sound is loud.
    const lower = Object.keys(a).filter((k) => b[k] !== undefined && b[k] < a[k] - 0.15);
    assert(Object.keys(a).length >= 1, "film A has no audio lane");
    assert(Object.keys(b).length === Object.keys(a).length, `film B's lanes: ${summary(b)}; film A's: ${summary(a)}`);
    assert(Math.max(...Object.values(a)) > 0.5, `film A's loud sound isn't drawn: ${summary(a)}`);
    assert(lower.length === Object.keys(a).length, `film B's lanes draw film A's sound (want each well below film A's): film B ${summary(b)}, film A ${summary(a)}; asked: ${asked.join(", ")}`);
    assert(asked.some((x) => x.startsWith("B:")), `film B's sound was never asked for: ${asked.join(", ")}`);
    // Film A's own levels are still its own when it opens again (kept, not asked again as B's).
    assert(Object.keys(a).every((k) => Math.abs((back[k] ?? -1) - a[k]) < 0.02), `film A after film B: ${summary(back)}, first ${summary(a)}`);
    assert(errors.length === 0, errors.join(" | "));
    return `film A ${summary(a)}; film B ${summary(b)}; film A again ${summary(back)}`;
  } finally {
    await ctx.close();
  }
});

/** One film open, every file as the test says it is: its levels, its size and its time last changed. */
async function openGiven() {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript(([theme, loud]) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
    // Levels by film (the film open when they are asked for), and how many times they were asked for.
    window.__rwFilm = "A";
    window.__rwLevelOf = { A: loud, B: loud };
    window.__rwAsks = 0;
    window.__rwLevels = new Proxy({}, {
      get: () => {
        window.__rwAsks++;
        return Array.from({ length: 2000 }, () => window.__rwLevelOf[window.__rwFilm]);
      },
    });
    // What every file is, by film: its size and when it was last changed.
    window.__rwFileOf = { A: { bytes: 1000, modified_ms: 1000 }, B: { bytes: 1000, modified_ms: 1000 } };
    window.__rwMedia = new Proxy({}, { get: () => window.__rwFileOf[window.__rwFilm] });
  }, [THEME, LOUD]);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + "?film=Front%20Desk%20Tour&edit=talk");
  await page.waitForSelector(".vsw");
  await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
  return { page, ctx, errors };
}
const asks = (page) => page.evaluate(() => window.__rwAsks);
/** The window comes back from another app; the lanes as drawn once any new read has landed. */
async function windowBack(page) {
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.waitForTimeout(1500);
  return laneHeights(page);
}
const same = (a, b) => Object.keys(a).length > 0 && Object.keys(a).every((k) => Math.abs((b[k] ?? -1) - a[k]) < 0.02);
const below = (a, b) => Object.keys(a).length > 0 && Object.keys(a).every((k) => b[k] !== undefined && b[k] < a[k] - 0.15);

await check(`a file replaced under the same name: its sound is read again, and only then (${THEME})`, async () => {
  const { page, ctx, errors } = await openGiven();
  try {
    const first = await lanesDrawn(page, "Front Desk Tour");
    assert(Object.keys(first).length >= 1 && Math.max(...Object.values(first)) > 0.5, `the loud sound isn't drawn: ${summary(first)}`);
    const n0 = await asks(page);
    assert(n0 >= 1, "the sound was never asked for");
    // The window comes back with every file as it was: nothing is read again.
    const still = await windowBack(page);
    const n1 = await asks(page);
    assert(n1 === n0, `nothing changed, but the sound was read again (${n0} reads, then ${n1})`);
    assert(same(first, still), `nothing changed, but the lanes did: ${summary(first)} then ${summary(still)}`);
    // The file is replaced by a quieter one (another size, changed later): read again, drawn lower.
    await page.evaluate((quiet) => {
      window.__rwLevelOf.A = quiet;
      window.__rwFileOf.A = { bytes: 2400, modified_ms: 2000 };
    }, QUIET);
    const replaced = await windowBack(page);
    const n2 = await asks(page);
    await page.screenshot({ path: join(SHOTS, `replaced-${THEME}.png`) });
    assert(n2 > n1, `the file was replaced, but its sound was not read again (${n1} reads before and after)`);
    assert(below(first, replaced), `the lanes still draw the old file's sound: ${summary(replaced)}, the old file's ${summary(first)}`);
    // Replaced again by a file of another size saved at the very same time: its size alone tells.
    await page.evaluate((loud) => {
      window.__rwLevelOf.A = loud;
      window.__rwFileOf.A = { bytes: 2600, modified_ms: 2000 };
    }, LOUD);
    const bySize = await windowBack(page);
    assert(same(first, bySize), `another size at the same time: the lanes still draw the old file's sound: ${summary(bySize)}, want ${summary(first)}`);
    // And by a file of the same size changed later: its time alone tells.
    await page.evaluate((quiet) => {
      window.__rwLevelOf.A = quiet;
      window.__rwFileOf.A = { bytes: 2600, modified_ms: 3000 };
    }, QUIET);
    const byTime = await windowBack(page);
    assert(below(first, byTime), `the same size changed later: the lanes still draw the old file's sound: ${summary(byTime)}, the old file's ${summary(first)}`);
    assert(errors.length === 0, errors.join(" | "));
    return `first ${summary(first)} (${n0} reads); window back, nothing changed: ${n1} reads; replaced ${summary(replaced)} (${n2} reads); by size ${summary(bySize)}; by time ${summary(byTime)}`;
  } finally {
    await ctx.close();
  }
});

await check(`a file replaced while another film is open: its lanes draw the new sound when its film opens again (${THEME})`, async () => {
  const { page, ctx, errors } = await openGiven();
  try {
    const first = await lanesDrawn(page, "Front Desk Tour");
    assert(Object.keys(first).length >= 1 && Math.max(...Object.values(first)) > 0.5, `the loud sound isn't drawn: ${summary(first)}`);
    const other = await switchTo(page, "missing loaf", "The Missing Loaf", "B");
    assert(same(first, other), `film B's own loud sound isn't drawn: ${summary(other)}`);
    // Film A's files are replaced by quieter ones while film B is the one open.
    await page.evaluate((quiet) => {
      window.__rwLevelOf.A = quiet;
      window.__rwFileOf.A = { bytes: 2400, modified_ms: 2000 };
    }, QUIET);
    const back = await switchTo(page, "front desk", "Front Desk Tour", "A");
    await page.waitForTimeout(1200);
    const settled = await laneHeights(page);
    assert(below(first, settled), `film A's lanes still draw its old file's sound: ${summary(settled)} (at once ${summary(back)}), the old file's ${summary(first)}`);
    // Film B's files were not replaced: its lanes are as they were.
    const again = await switchTo(page, "missing loaf", "The Missing Loaf", "B");
    await page.waitForTimeout(1200);
    assert(same(other, await laneHeights(page)), `film B's lanes changed though its files didn't: ${summary(await laneHeights(page))}, were ${summary(other)} (at once ${summary(again)})`);
    assert(errors.length === 0, errors.join(" | "));
    return `film A ${summary(first)}; replaced while film B was open; film A again ${summary(settled)}; film B unchanged`;
  } finally {
    await ctx.close();
  }
});

await browser.close();
console.log(`${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
