// Headless checks of a clip picked in the Scenes dock (0.8.3), driven through the browser preview on a film
// made by its chats (?chats=1&clip=1), in the light and the dark theme. A clip clicked there starts playing a
// moment (0.3 s) after it's in the player. That start used to toggle the player, so whatever the user did in
// that moment was undone: Play pressed at once played a few frames and stopped, a double-click did the same,
// and Pause (or a seek) was followed by playing anyway (studio/player-state.ts, pickStart). Each theme:
//   - a clip picked and left alone starts playing by itself;
//   - a clip picked, then Play at once (inside the 0.3 s), keeps playing;
//   - a double-click on a clip keeps it playing;
//   - with a clip playing, another picked, then Pause inside the 0.3 s: it stays paused;
//   - a clip picked, then a frame step (Right) inside the 0.3 s: it stays paused on that frame.
// Two clips are dropped on the Assets dock first, so the Scenes dock lists them as work files (the preview plays
// its sample clip for each). A screenshot of each check goes to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/autoplay.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "autoplay");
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

/** The app's own start comes this long after a pick lands (studio/SessionClips.tsx). */
const START_MS = 300;

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** The preview's session film in `theme`, with two clips dropped on its Assets dock and listed in the Scenes dock. */
async function open(theme) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript((t) => {
    const docks = ["scenes", "assets"];
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "manual", onboarded: true, open: { auto: docks, manual: docks } }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview plays every clip as /preview-clip.mp4, which app/public doesn't carry (it's git-ignored): serve the
  // 12 s test clip in its place, as tests/keys.e2e.mjs does.
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.goto(`${URL0}?chats=1&clip=1`);
  await page.waitForSelector("[data-asset-bin]", { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  // The preview's film is ready once its chat's clip is in the player (2.5 s in, state/finish.ts).
  await page.waitForFunction(() => {
    const v = document.querySelector(".stage video");
    return !!v && v.readyState >= 2;
  }, null, { timeout: 30000 });
  // Two clips on the bin, as the browser drops them (tests/assets.e2e.mjs).
  await page.evaluate(() => {
    const dt = new DataTransfer();
    for (const name of ["one.mp4", "two.mp4"]) dt.items.add(new File([new Uint8Array(4096)], name, { type: "video/mp4" }));
    const bin = document.querySelector("[data-asset-bin]");
    for (const type of ["dragenter", "dragover", "drop"]) bin.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
  });
  const work = page.locator(".sclips .sclip.work");
  await page.waitForFunction(() => /Work files \(2\)/.test(document.querySelector(".sclips .sclip.work")?.textContent ?? ""), null, { timeout: 20000 });
  await work.click();
  await row(page, "one.mp4").waitFor({ timeout: 5000 });
  await row(page, "two.mp4").waitFor({ timeout: 5000 });
  return { page, ctx, errors };
}

const row = (page, name) => page.locator(".sclips .sclip:not(.work)", { hasText: name }).first();
/** The player: whether its video plays, where it is, and what its Play button says. */
const player = (page) =>
  page.evaluate(() => {
    const v = document.querySelector(".stage video");
    return { playing: !!v && !v.paused, t: v?.currentTime ?? -1, button: document.querySelector("button.playb")?.getAttribute("aria-label") ?? "" };
  });
/** The player's clock (what it reads before " / "). */
const clock = async (page) => (await page.locator("span.tc").first().innerText()).split("/")[0].trim();
const said = (p) => `${p.playing ? "playing" : "paused"} at ${p.t.toFixed(2)} s, its button says ${p.button}`;
/** Nothing focused that keeps the keys (the page takes them). */
const keysToPage = (page) => page.evaluate(() => document.activeElement instanceof HTMLElement && document.activeElement.blur());
/** The player stopped, and the pick's own start (if one is pending) has gone by. */
async function stopped(page) {
  await page.waitForTimeout(START_MS + 200);
  if ((await player(page)).playing) await page.locator("button.playb").click();
  await page.waitForFunction(() => document.querySelector(".stage video")?.paused, null, { timeout: 5000 });
}
async function playingNow(page) {
  if (!(await player(page)).playing) await page.locator("button.playb").click();
  await page.waitForFunction(() => {
    const v = document.querySelector(".stage video");
    return !!v && !v.paused && v.currentTime > 0.3;
  }, null, { timeout: 10000 });
}
/**
 * Clicks a clip in the Scenes dock and waits in the page until the pick lands (its row is the one on, once the
 * clip is in the player), then clicks `then` (a selector) at once, all inside the page so it's within the 0.3 s.
 * Returns how long after the pick landed `then` was clicked, in ms.
 */
const pickThen = (page, name, then) =>
  page.evaluate(
    async ({ name, then }) => {
      const el = [...document.querySelectorAll(".sclips .sclip:not(.work)")].find((b) => b.textContent.includes(name));
      if (!el) throw new Error(`${name} is not in the Scenes dock`);
      const t0 = performance.now();
      el.click();
      while (!document.querySelector(".sclips .sclip.on")?.textContent?.includes(name)) {
        if (performance.now() - t0 > 5000) throw new Error(`${name} didn't reach the player`);
        await new Promise((r) => setTimeout(r, 5));
      }
      const landed = performance.now();
      window.__landed = landed;
      if (then) document.querySelector(then).click();
      return performance.now() - landed;
    },
    { name, then },
  );
/** How long since the last pick landed, in ms (for a key pressed straight after it). */
const sinceLanded = (page) => page.evaluate(() => performance.now() - window.__landed);
/** Well past the app's own start: the player is `want` and stays so (its time moves on only if playing). */
async function settles(page, what, want) {
  await page.waitForTimeout(START_MS + 900);
  const a = await player(page);
  await page.waitForTimeout(500);
  const b = await player(page);
  if (want === "playing") assert(a.playing && b.playing && b.t > a.t + 0.3, `${what}: the clip doesn't keep playing (${said(a)}, then ${said(b)})`);
  else assert(!a.playing && !b.playing && Math.abs(b.t - a.t) < 0.001, `${what}: the clip doesn't stay paused (${said(a)}, then ${said(b)})`);
  assert(b.button === (want === "playing" ? "Pause" : "Play"), `${what}: the Play button says ${b.button}`);
  return b;
}

for (const theme of ["light", "dark"]) {
  const { page, ctx, errors } = await open(theme);
  const shot = (n) => page.screenshot({ path: join(SHOTS, `autoplay-${n}-${theme}.png`) });
  try {
    await check(`${theme}: a clip picked in the Scenes dock and left alone starts playing by itself`, async () => {
      await stopped(page);
      await row(page, "one.mp4").click();
      const b = await settles(page, "picked, nothing pressed", "playing");
      await shot("1-alone");
      return said(b);
    });

    await check(`${theme}: a clip picked, then Play at once (inside 0.3 s), keeps playing`, async () => {
      await stopped(page);
      const ms = await pickThen(page, "two.mp4", "button.playb");
      assert(ms < START_MS, `Play was pressed ${ms.toFixed(0)} ms after the pick, not inside its ${START_MS} ms`);
      const b = await settles(page, "Play right after the pick", "playing");
      await shot("2-play-at-once");
      return `Play ${ms.toFixed(0)} ms after the pick; ${said(b)}`;
    });

    await check(`${theme}: a double-click on a clip keeps it playing`, async () => {
      await stopped(page);
      await row(page, "one.mp4").dblclick();
      const b = await settles(page, "a double-click", "playing");
      await shot("3-double-click");
      return said(b);
    });

    await check(`${theme}: with a clip playing, another picked, then Pause inside 0.3 s: it stays paused`, async () => {
      await playingNow(page);
      const before = await player(page);
      assert(before.button === "Pause", `the player's button says ${before.button} while it plays`);
      const ms = await pickThen(page, "two.mp4", "button.playb");
      assert(ms < START_MS, `Pause was pressed ${ms.toFixed(0)} ms after the pick, not inside its ${START_MS} ms`);
      const b = await settles(page, "Pause right after the pick", "paused");
      await shot("4-pause-at-once");
      return `Pause ${ms.toFixed(0)} ms after the pick; ${said(b)}`;
    });

    await check(`${theme}: a clip picked, then a frame step (Right) inside 0.3 s: it stays paused on that frame`, async () => {
      await stopped(page);
      await keysToPage(page);
      await pickThen(page, "one.mp4", null);
      await page.keyboard.press("ArrowRight");
      const ms = await sinceLanded(page);
      assert(ms < START_MS, `Right was pressed ${ms.toFixed(0)} ms after the pick, not inside its ${START_MS} ms`);
      const b = await settles(page, "a frame step right after the pick", "paused");
      const at = await clock(page);
      assert(at === "00:00:00:01", `the player's clock reads ${at} after one frame step from the start (picture at ${b.t.toFixed(4)} s)`);
      assert(!errors.length, errors.join(" | "));
      await shot("5-step-at-once");
      return `Right by ${ms.toFixed(0)} ms after the pick; ${said(b)}, the clock at ${at}`;
    });
  } finally {
    await ctx.close();
  }
}

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
