// Headless check that live scopes (0.9.1) stand aside while a camera take records. A live read is
// about 40 ms of the page's own thread four times a second, and the take's picture passes through
// that thread on its way to the recorder (capture-state.ts, its gate): in the installed 0.9.1 a
// camera take came out 107 to 217 ms out of sync with the Scopes dock open and the player playing.
// So, with the clip playing in the player and the Scopes dock open:
//   - the camera's preview alone (the Recorder open on its camera side, nothing recording) leaves
//     the scopes live: it writes no file;
//   - from Record until Stop, the page reads nothing of the player's picture (no createImageBitmap
//     of it, the live picture not drawn again), the last picture stays, dimmed, and the dock's head
//     says "Paused while recording", while the player plays on;
//   - after Stop, the live reads start again by themselves, with no click.
// Every step is a real click on the preview (?clip=1&chats=1: a clip made by the chat in the
// player), with Chromium's fake camera and microphone (--use-fake-device-for-media-stream).
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/scopes-recording.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, as tests/edit.e2e.mjs; RW_THEME
// (default dark) as tests/dark.e2e.mjs.
import { createRequire } from "node:module";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with this test`);
const CLIP_BYTES = readFileSync(CLIP);
/** The preview shows every shot as /preview-clip.mp4: served from the fixture with byte ranges, as scopes.e2e.mjs does. */
function serveClip(route) {
  const n = CLIP_BYTES.length;
  const m = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
  const head = { "content-type": "video/mp4", "accept-ranges": "bytes" };
  if (!m) return route.fulfill({ status: 200, body: CLIP_BYTES, headers: head });
  const a = Number(m[1]);
  const b = m[2] ? Math.min(Number(m[2]), n - 1) : n - 1;
  return route.fulfill({ status: 206, body: CLIP_BYTES.subarray(a, b + 1), headers: { ...head, "content-range": `bytes ${a}-${b}/${n}` } });
}

let failed = 0;
async function check(name, fn) {
  try {
    const note = await fn();
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name} — ${e?.stack ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({
  channel: process.env.RW_BROWSER ?? "msedge",
  headless: true,
  args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required"],
});
const context = await browser.newContext({ viewport: { width: 1707, height: 1066 }, deviceScaleFactor: 1.5, permissions: ["camera", "microphone"] });
await context.addInitScript((theme) => {
  // The Scopes dock and the Recorder side by side under the player, on the first load only.
  if (!sessionStorage.getItem("rw-test-loaded")) {
    sessionStorage.setItem("rw-test-loaded", "1");
    const docks = ["scopes", "recorder"];
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, rowHeight: 246, open: { auto: docks, manual: docks } }));
    for (const k of ["rw.scopes", "rw.scope"]) localStorage.removeItem(k);
  }
  // Each read of a video's picture (live-scopes.ts starts every read with one), with the Recorder's
  // phase at that moment.
  window.__rwVideoReads = [];
  const grab = window.createImageBitmap.bind(window);
  window.createImageBitmap = (src, ...rest) => {
    if (src instanceof HTMLVideoElement) window.__rwVideoReads.push({ t: performance.now(), phase: document.querySelector(".capture")?.dataset.phase ?? null });
    return grab(src, ...rest);
  };
}, THEME);

const page = await context.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.route("**/preview-clip.mp4", serveClip);

const reads = () => page.evaluate(() => structuredClone(window.__rwVideoReads));
const head = () => page.evaluate(() => document.querySelector('[data-dock="scopes"] .dh .sub')?.textContent ?? "");
/** The live waveform's pixels, summed with a weight per column, so a new trace reads as a new number. */
const traceSum = () =>
  page.evaluate(() => {
    const c = document.querySelector('[data-dock="scopes"] canvas[data-live][data-scope-picture="waveform"]');
    if (!c) return null;
    const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
    let s = 0;
    for (let i = 0; i < d.length; i += 4) s += d[i] * ((i >> 2) % 97);
    return s;
  });
const dimmed = () => page.evaluate(() => getComputedStyle(document.querySelector('[data-dock="scopes"] .sc-plot')).opacity);
const player = () => page.evaluate(() => ({ label: document.querySelector("button.playb")?.getAttribute("aria-label"), t: document.querySelector("video")?.currentTime ?? -1 }));
const phase = () => page.locator(".capture").getAttribute("data-phase");

await check(`${THEME}: the clip plays in the player with the Scopes dock open, and the Recorder shows the camera's preview`, async () => {
  await page.goto(URL0 + "?clip=1&chats=1");
  await page.waitForSelector('[data-dock="scopes"] [data-pane]', { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (THEME === "dark"), `the page is in the ${dark ? "dark" : "light"} theme, ${THEME} wanted`);
  await page.waitForFunction(() => document.querySelector("video")?.readyState >= 2, null, { timeout: 15000 });
  await page.waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] img[data-scope-picture]').length === 2, null, { timeout: 15000 });
  // As a user opens it: Tools > Record the camera or screen.
  await page.locator('button[data-menu="Tools"]').click();
  await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Record the camera or screen" }).first().click();
  await page.waitForFunction(() => {
    const v = document.querySelector(".capview video.cam");
    return v && v.readyState >= 2 && v.videoWidth > 0;
  }, null, { timeout: 10000 });
  await page.locator('button.playb[aria-label="Play"]').click();
  await page.waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] canvas[data-live]').length === 2, null, { timeout: 5000 });
  return `${THEME} theme; the Recorder ${await phase()}`;
});

await check(`${THEME}: the camera's preview alone (nothing recording) leaves the scopes live`, async () => {
  const p = await phase();
  const n0 = (await reads()).length;
  const s0 = await traceSum();
  await page.waitForTimeout(2000);
  const n = (await reads()).length - n0;
  const s1 = await traceSum();
  const said = await head();
  assert(p === "previewing", `the Recorder is ${p}, not previewing`);
  assert(n >= 5, `${n} read(s) of the player's picture in 2 s with the camera's preview open (about 8 wanted)`);
  assert(s1 !== s0, "the live waveform wasn't drawn again");
  assert(said === "Live: the picture in the player", `the dock says "${said}"`);
  return `${n} reads in 2 s, "${said}"`;
});

let recordingSince = 0;
await check(`${THEME}: from Record until Stop the player's picture isn't read, the last picture stays dimmed, and the dock says why while the player plays on`, async () => {
  await page.locator(".capture .recgo").click();
  await page.waitForSelector('.capture[data-phase="recording"]', { timeout: 10000 });
  recordingSince = await page.evaluate(() => performance.now());
  // A read already out when Record was pressed has had its moment.
  await page.waitForTimeout(300);
  const s0 = await traceSum();
  const p0 = await player();
  await page.waitForTimeout(2500);
  const s1 = await traceSum();
  const p1 = await player();
  const said = await head();
  const dim = await dimmed();
  await dock().screenshot({ path: join(SHOTS, `scopes-recording-${THEME}-paused.png`) });
  const during = (await reads()).filter((r) => r.phase === "starting" || r.phase === "recording");
  assert(p1.label === "Pause" && p1.t > p0.t + 1.5, `the player didn't play on: ${JSON.stringify([p0, p1])}`);
  assert(during.length === 0, `${during.length} read(s) of the player's picture while the take was starting or recording`);
  assert(s0 !== null && s1 === s0, `the live picture ${s0 === null ? "is gone" : "was drawn again"} while recording`);
  assert(said === "Paused while recording", `the dock says "${said}"`);
  assert(dim === "0.55", `the paused picture isn't dimmed (opacity ${dim})`);
  const secs = ((await page.evaluate(() => performance.now())) - recordingSince) / 1000;
  return `0 reads over ${secs.toFixed(1)} s of recording; the player went ${p0.t.toFixed(1)} s to ${p1.t.toFixed(1)} s; "${said}", dimmed to ${dim}`;
});

await check(`${THEME}: after Stop the live reads start again by themselves`, async () => {
  await page.locator(".capture .stopb").click();
  await page.waitForSelector('.capture[data-phase="previewing"], .capture[data-phase="idle"]', { timeout: 20000 });
  const n0 = (await reads()).length;
  const s0 = await traceSum();
  await page.waitForTimeout(2000);
  const n = (await reads()).length - n0;
  const s1 = await traceSum();
  const said = await head();
  const dim = await dimmed();
  const p = await player();
  await dock().screenshot({ path: join(SHOTS, `scopes-recording-${THEME}-after.png`) });
  const take = await page.locator(".captake").first().getAttribute("data-take").catch(() => null);
  assert(p.label === "Pause", `the player stopped (${JSON.stringify(p)}), so this can't show the scopes going live again`);
  assert(n >= 5, `${n} read(s) of the player's picture in 2 s after Stop (about 8 wanted)`);
  assert(s1 !== s0, "the live waveform wasn't drawn again after Stop");
  assert(said === "Live: the picture in the player", `the dock says "${said}"`);
  assert(dim === "1", `the live picture is still dimmed (opacity ${dim})`);
  return `${n} reads in 2 s, "${said}"; the take ${take}`;
});

await check(`${THEME}: no page errors`, async () => assert(!errors.length, errors.join("\n")));

function dock() {
  return page.locator('[data-dock="scopes"]');
}

await browser.close();
console.log(failed ? `${failed} check(s) failed` : "all checks passed");
process.exit(failed ? 1 : 0);
