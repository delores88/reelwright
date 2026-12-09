// Headless checks for the Look dock's scopes (0.8.0): one scope at a time, picked with a switch
// (Waveform, Parade, Vectorscope, Histogram); the pick is kept across a reload; each picture comes
// at the size it is shown at in device pixels; the app draws the scale (lines, labels, the
// vectorscope's targets). Driven through the browser preview (?clip=1), whose engine draws
// stand-in scopes from the player's frame at the size the app asks for (preview/scopes.ts).
// Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/scopes.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, as tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
// ?clip=1 puts a made clip in the player (with a chat, ?chats=1, that made it), so the Look dock has a frame to read.
const URL0 = new URL("?clip=1&chats=1", process.env.RW_PREVIEW_URL ?? "http://localhost:1479/").href;
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
mkdirSync(SHOTS, { recursive: true });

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

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
// A 150% screen, as on a laptop: the pictures must come at 1.5 times their CSS size.
const context = await browser.newContext({ viewport: { width: 1707, height: 1066 }, deviceScaleFactor: 1.5 });
const page = await context.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.addInitScript(() => {
  // A first visit: no window state and no scope picked yet (later loads in this run keep theirs).
  if (!sessionStorage.getItem("rw.e2e.seeded")) {
    sessionStorage.setItem("rw.e2e.seeded", "1");
    localStorage.removeItem("rw.scope");
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: "dark", mode: "manual", onboarded: true, open: { auto: ["director"], manual: ["director", "projects", "mixer", "look"] } }));
  }
});

const SCOPES = ["waveform", "parade", "vectorscope", "histogram"];
const group = page.locator('[data-dock="look"] [data-group="scopes"]');
const frame = group.locator(".pp-scope");
const radio = (k) => group.locator(`[role="radio"][data-scope="${k}"]`);
async function openScopes() {
  await page.waitForSelector("[data-pro-look]", { timeout: 30000 });
  await page.waitForFunction(() => (document.querySelector("video")?.readyState ?? 0) >= 2, null, { timeout: 30000 });
  if (!(await group.evaluate((el) => el.open))) await group.locator("> summary").click();
  await group.evaluate((el) => el.scrollIntoView({ block: "start" }));
}
/** The picture showing, once it has loaded: its scope, natural size and shown size. */
async function shown() {
  await page.waitForFunction(() => {
    const i = document.querySelector('[data-dock="look"] .pp-scope img');
    return !!i && i.complete && i.naturalWidth > 0;
  }, null, { timeout: 15000 });
  return frame.evaluate((f) => {
    const imgs = [...f.querySelectorAll("img")];
    const i = imgs[0];
    const r = i.getBoundingClientRect();
    return { count: imgs.length, scope: i.dataset.scopePicture, frame: f.dataset.scope, natural: [i.naturalWidth, i.naturalHeight], css: [r.width, r.height], alt: i.alt, dpr: devicePixelRatio, fw: f.clientWidth, fh: f.clientHeight };
  });
}
/** Whether the picture has a trace on it: some pixels well above black. */
const traced = () =>
  frame.locator("img").evaluate((i) => {
    const c = document.createElement("canvas");
    [c.width, c.height] = [i.naturalWidth, i.naturalHeight];
    const x = c.getContext("2d");
    x.drawImage(i, 0, 0);
    const d = x.getImageData(0, 0, c.width, c.height).data;
    let lit = 0;
    for (let k = 0; k < d.length; k += 4) if (Math.max(d[k], d[k + 1], d[k + 2]) > 40) lit++;
    return lit;
  });

await page.goto(URL0);

await check("the Scopes group opens on the Waveform, one picture in a frame 170 px high", async () => {
  await openScopes();
  const s = await shown();
  assert(s.count === 1, `${s.count} pictures in the frame`);
  assert(s.scope === "waveform" && s.frame === "waveform", `showing ${s.scope} in a ${s.frame} frame`);
  assert((await radio("waveform").getAttribute("aria-checked")) === "true", "the switch doesn't mark Waveform");
  assert(Math.abs(s.fh - 170) <= 1, `the frame is ${s.fh} px high`);
  assert((await group.locator("figcaption").count()) === 0, "there are still captions under the pictures");
  const head = (await group.locator("> summary").innerText()).replace(/\s+/g, " ");
  assert(/At \d+:\d\d\.\d/.test(head) && head.includes("Read again"), `the header row says "${head}"`);
  return `${s.natural.join("x")} picture in a ${s.fw}x${s.fh} frame; header "${head}"`;
});

await check("the switch shows each scope, at its shown size times the pixel ratio, with the app's own scale", async () => {
  const seen = [];
  for (const k of SCOPES) {
    await radio(k).click();
    const s = await shown();
    assert(s.count === 1 && s.scope === k && s.frame === k, `picked ${k}, showing ${s.scope} (${s.count} pictures)`);
    for (const other of SCOPES) assert((await radio(other).getAttribute("aria-checked")) === String(other === k), `${other}'s aria-checked is wrong with ${k} picked`);
    // Crisp on a 150% screen: the picture's own pixels are its CSS size times 1.5 (to a pixel or two).
    assert(Math.abs(s.natural[0] - s.css[0] * s.dpr) <= 2 && Math.abs(s.natural[1] - s.css[1] * s.dpr) <= 2, `${k}: ${s.natural.join("x")} pixels shown at ${s.css.map((v) => v.toFixed(0)).join("x")} CSS at ${s.dpr}x`);
    assert(s.css[0] > 100 && s.css[1] > 100, `${k} is shown at ${s.css.join("x")}`);
    if (k === "vectorscope") assert(s.natural[0] === s.natural[1] && Math.abs(s.css[0] - s.css[1]) < 1, `the vectorscope isn't square: ${s.natural.join("x")}`);
    const lit = await traced();
    assert(lit > 50, `${k} has no trace (${lit} lit pixels)`);
    // The scale is the app's: SVG lines and labels in its type, not ffmpeg's.
    const labels = await frame.locator("svg text").evaluateAll((ts) => ts.map((t) => t.textContent.trim()));
    const lines = await frame.locator("svg line, svg circle").count();
    if (k === "waveform" || k === "parade") assert(labels.join(",") === "0,25,50,75,100" && lines >= 5, `${k}'s scale: labels ${labels.join(",")}, ${lines} lines`);
    if (k === "vectorscope") assert((await frame.locator("svg [data-target]").count()) === 6 && (await frame.locator("svg .pp-skin").count()) === 1, `the vectorscope has ${await frame.locator("svg [data-target]").count()} targets`);
    if (k === "histogram") assert(lines >= 5, `the histogram has ${lines} lines`);
    await page.locator('[data-dock="look"]').screenshot({ path: join(SHOTS, `scopes-${k}.png`) });
    seen.push(`${k} ${s.natural.join("x")}`);
  }
  return seen.join(", ");
});

await check("the frame stays dark in the light theme; only its hairline follows the theme", async () => {
  const bg = () => frame.evaluate((f) => getComputedStyle(f).backgroundColor);
  // The title bar's theme switch (its tooltips start "Light" and "Dark").
  const theme = (name) => page.locator(`.theme :is([data-tip^="${name}"], [title^="${name}"])`).first().click();
  const dark = await bg();
  await theme("Light");
  await page.waitForFunction(() => !document.documentElement.classList.contains("dark"), null, { timeout: 5000 });
  await page.waitForTimeout(150);
  const light = await bg();
  const lum = (c) => {
    const [r, g, b] = c.match(/\d+/g).map(Number);
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  assert(dark === light && lum(light) < 30, `the frame is ${dark} in dark and ${light} in light`);
  await page.locator('[data-dock="look"]').screenshot({ path: join(SHOTS, "scopes-light.png") });
  await theme("Dark");
  await page.waitForFunction(() => document.documentElement.classList.contains("dark"), null, { timeout: 5000 });
  return `${light} in both`;
});

await check("the arrow keys move along the switch", async () => {
  await radio("histogram").click();
  await radio("histogram").focus();
  await page.keyboard.press("ArrowRight");
  assert((await radio("waveform").getAttribute("aria-checked")) === "true", "ArrowRight from Histogram didn't wrap to Waveform");
  await page.keyboard.press("ArrowLeft");
  assert((await radio("histogram").getAttribute("aria-checked")) === "true", "ArrowLeft didn't go back to Histogram");
  return "Histogram → Waveform → Histogram";
});

await check("the pick is kept: after a reload the Vectorscope is still showing", async () => {
  await radio("vectorscope").click();
  await shown();
  await page.reload();
  await openScopes();
  const s = await shown();
  assert(s.scope === "vectorscope" && (await radio("vectorscope").getAttribute("aria-checked")) === "true", `after the reload it shows ${s.scope}`);
  const kept = await page.evaluate(() => localStorage.getItem("rw.scope"));
  assert(kept === "vectorscope", `rw.scope is ${kept}`);
  return `rw.scope = ${kept}`;
});

await check("a wider dock reads the scopes again at the new size", async () => {
  await radio("waveform").click();
  const before = await shown();
  // Widen the Look dock (its width set directly: the frame only sees its new size, however it came).
  await frame.evaluate((f) => {
    const dock = f.closest('[data-dock="look"]');
    dock.style.width = `${dock.getBoundingClientRect().width + 160}px`;
    dock.style.flex = "none";
  });
  await page.waitForFunction((w) => {
    const i = document.querySelector('[data-dock="look"] .pp-scope img');
    return !!i && i.complete && i.naturalWidth > w + 100;
  }, before.natural[0], { timeout: 10000 });
  const after = await shown();
  assert(Math.abs(after.natural[0] - after.css[0] * after.dpr) <= 2, `after widening: ${after.natural.join("x")} for ${after.css.join("x")}`);
  return `${before.natural.join("x")} → ${after.natural.join("x")}`;
});

await check("no script errors on the page", async () => {
  assert(!errors.length, errors.join("\n"));
  return "none";
});

await browser.close();
console.log(failed ? `${failed} FAILED` : "all passed");
process.exit(failed ? 1 : 0);
