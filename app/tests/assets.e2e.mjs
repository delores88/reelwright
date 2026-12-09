// Headless checks that files dropped on the Assets dock reach the other docks at once (0.8.0), driven
// through the browser preview on a film made by its chats (?chats=1&clip=1):
// - a clip dropped on the bin shows in the Scenes dock's work files and plays from there, and a .cube
//   LUT shows in the Look dock's LUT list, without the bin's refresh button;
// - the bin sends rw-assets-changed once per drop, and the film's files are read again on it;
// - a dropped file is listed once in the Assets dock (in the bin, not again under "Made in this film");
// - removing the LUT from the bin takes it out of the LUT list.
// The drop is a drop event on the bin carrying the files, as the browser sends it; the preview's mock
// of the film engine (preview/tray.ts) adds them and lists them as harness_artifacts does.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/assets.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: none saved, so dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "assets");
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
const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
// No theme saved: a first run, which opens dark. RW_THEME=light|dark picks one.
await page.addInitScript((theme) => {
  const docks = ["scenes", "assets", "look"];
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "manual", onboarded: true, open: { auto: docks, manual: docks } }));
  window.__heard = [];
  window.addEventListener("rw-assets-changed", (e) => window.__heard.push(e.detail?.path));
}, process.env.RW_THEME ?? null);
await page.goto(URL0 + "?chats=1&clip=1");

// The LUT group may be folded, so the options are read by their text, not as drawn.
const luts = () => page.locator('select[aria-label="LUT"] option').evaluateAll((els) => els.map((e) => e.textContent));
const binNames = () => page.locator("[data-asset-bin] .arow b").allInnerTexts();
const made = () => page.locator("[data-made] [data-made-file]").evaluateAll((els) => els.map((e) => e.getAttribute("data-made-file")));
const heard = () => page.evaluate(() => window.__heard.slice());
const reads = async (path) => (await page.evaluate(() => window.__rwPreview.tray().calls)).filter((c) => c.cmd === "harness_artifacts" && c.args.path === path).length;
/** Drop files on the bin: a drop event carrying them, as the browser sends one. */
const drop = (files) =>
  page.evaluate((files) => {
    const dt = new DataTransfer();
    for (const f of files) dt.items.add(new File([new Uint8Array(f.bytes)], f.name, { type: f.type }));
    const bin = document.querySelector("[data-asset-bin]");
    for (const type of ["dragenter", "dragover", "drop"]) bin.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
  }, files);

await check("the film opens with the Scenes, Assets and Look docks; the LUT list has only the film's own LUT", async () => {
  await page.waitForSelector("[data-asset-bin]", { timeout: 30000 });
  // The preview's film plays a clip its chat made, and has a LUT, after 2.5 s (state/finish.ts).
  await page.waitForFunction(() => [...document.querySelectorAll('select[aria-label="LUT"] option')].some((o) => o.textContent === "teal-and-orange.cube"), null, { timeout: 15000 });
  const l = await luts();
  assert(JSON.stringify(l) === JSON.stringify(["None", "teal-and-orange.cube"]), `LUT list: ${l}`);
  assert(!(await binNames()).some((n) => /look\.mp4|swap\.cube/.test(n)), "the dropped files are there before the drop");
  assert((await page.locator(".sclips .sclip.work").count()) === 0, "work files before the drop");
  return `LUT list ${l.join(", ")}; no work files`;
});

let film = "";
await check("drop a clip and a .cube on the bin: the Scenes dock and the LUT list have them, without the refresh button", async () => {
  await drop([
    { name: "look.mp4", type: "video/mp4", bytes: 4096 },
    { name: "swap.cube", type: "", bytes: 120 },
  ]);
  await page.waitForFunction(() => window.__heard.length > 0, null, { timeout: 5000 });
  const h = await heard();
  assert(h.length === 1 && h[0], `rw-assets-changed: ${JSON.stringify(h)} (one per drop, with the film's path)`);
  film = h[0];
  // The LUT list gains the dropped LUT.
  await page.waitForFunction(() => [...document.querySelectorAll('select[aria-label="LUT"] option')].some((o) => o.textContent === "swap.cube"), null, { timeout: 5000 });
  // The Scenes dock gains the clip as a work file; the .cube is not a clip.
  const work = page.locator(".sclips .sclip.work");
  await work.waitFor({ timeout: 5000 });
  const label = await work.innerText();
  assert(/Work files \(1\)/.test(label), `Scenes toggle: ${label}`);
  await work.click();
  const row = page.locator(".sclips .sclip", { hasText: "look.mp4" });
  await row.waitFor();
  assert((await page.locator(".sclips .sclip", { hasText: "swap.cube" }).count()) === 0, "the LUT is listed as a clip");
  // Clicking it plays it in the player (the preview plays its sample clip for it).
  await row.click();
  await page.waitForFunction(() => document.querySelector(".sclips .sclip.on")?.textContent?.includes("look.mp4"), null, { timeout: 5000 });
  const src = await page.evaluate(() => document.querySelector("video")?.currentSrc ?? "");
  assert(/preview-clip\.mp4/.test(src), `the player's video is ${src}`);
  assert((await reads(film)) >= 2, "the film's files were not read again after the drop");
  return `heard once for ${film.split(/[\\/]/).pop()}; LUT list ${(await luts()).join(", ")}; Scenes: ${label.split("\n")[0]}, look.mp4 plays`;
});

await check("a film clip in the player keeps the film's 60 frames a second (only an edit's preview counts at the edit's rate)", async () => {
  const video = () => page.evaluate(() => {
    const v = [...document.querySelectorAll("video")].find((x) => x.src.includes("preview-clip.mp4"));
    return v ? { paused: v.paused, t: v.currentTime } : null;
  });
  if (!(await video())?.paused) await page.locator(".pbar button.playb").click();
  await page.waitForFunction(() => [...document.querySelectorAll("video")].find((x) => x.src.includes("preview-clip.mp4"))?.paused, null, { timeout: 5000 });
  await page.locator('.pbar button[aria-label^="Go to start"]').click();
  const fwd = page.locator('.pbar button[aria-label^="Forward one frame"]');
  for (let i = 0; i < 3; i++) await fwd.click();
  await page.waitForTimeout(200);
  const tc = (await page.locator(".pbar .tc").innerText()).split("/")[0].trim();
  const v = await video();
  assert(tc === "00:00:00:03", `three frames on, the transport says ${tc}`);
  // The video reports the time of the frame it shows (the sample clip is 30 fps): 3/60 s is
  // within one of its frames, and three edit-rate steps (0.1 s) are not.
  assert(Math.abs(v.t - 3 / 60) < 0.03, `the picture is at ${v.t} s, not 3/60 s`);
  return `three frames on: ${tc}, the picture at ${v.t.toFixed(3)} s`;
});

await check("the Assets dock lists each dropped file once, in the bin", async () => {
  const names = await binNames();
  assert(names.includes("look.mp4") && names.includes("swap.cube"), `bin: ${names}`);
  const m = await made();
  assert(!m.includes("assets/look.mp4") && !m.includes("assets/swap.cube"), `listed again under Made in this film: ${m}`);
  return `bin: ${names.join(", ")}; Made in this film: ${m.join(", ") || "nothing else"}`;
});

await check("remove the LUT from the bin: it leaves the LUT list", async () => {
  const n0 = (await heard()).length;
  assert((await luts()).includes("swap.cube"), "swap.cube is not in the LUT list before the removal");
  await page.locator(`[data-asset-bin] .arow[data-asset="assets/swap.cube"] button[aria-label="Remove from the film's assets"]`).click();
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  await page.waitForFunction(() => ![...document.querySelectorAll('select[aria-label="LUT"] option')].some((o) => o.textContent === "swap.cube"), null, { timeout: 5000 });
  assert((await heard()).length === n0 + 1, "no rw-assets-changed for the removal");
  const l = await luts();
  assert(JSON.stringify(l) === JSON.stringify(["None", "teal-and-orange.cube"]), `LUT list: ${l}`);
  return `LUT list back to ${l.join(", ")}`;
});

await check("screenshot", async () => {
  await page.screenshot({ path: join(SHOTS, "assets-drop.png") });
  return join(SHOTS, "assets-drop.png");
});

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
