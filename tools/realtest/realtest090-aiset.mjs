// Real-app check for Reelwright 0.9.0's rule that the AI sets every setting and the user can change
// any of them (the brief: "any manual selection is something our AI can lookup and set ... user can
// override or adjust whatever ai did"), on a clip played in Finish, whose values are in its settings
// file (edit/finish/<clip>.json, docs/SETTINGS.md and docs/CONTROLS.md). It drives the INSTALLED app
// through WebView2's DevTools port with Playwright, clicking the way a person does, writes the file
// from outside the way the film's chat writes it, and reads what the app leaves in it
// (checks090.mjs, tried on good and bad files by checks090.test.mjs). It stops at the first failure
// and prints that step.
//
// Start the app with its DevTools port open (PowerShell):
//   $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333"
//   Start-Process "$env:LOCALAPPDATA\Reelwright\reelwright.exe"
// then, from the repository:
//   node tools/realtest/realtest090-aiset.mjs <screenshots folder> --ffmpeg <ffmpeg.exe>
//
// The steps: make a test clip with ffmpeg; New film > Just make the folder ("realtest-090-aiset-<time>");
// turn "AI sets each clip" off in the Edit dock (film.json keeps it off as the user's), so the
// run's own writes stand in for the chat and nothing goes to the film's real chat; drop the clip on
// the Assets dock and play it from the Scenes dock: Finish has no settings file for it yet, and its
// bar offers "Let the AI set this clip" (not clicked); then, on the clip's settings file:
//   - the chat writes Exposure and Contrast: the Look dock shows both at once, each with the AI mark
//     and no pin;
//   - the user moves Exposure (a real click on its slider): the file lists it as set by hand with the
//     user's value, and its pin shows;
//   - the chat writes the file again as it read it, Exposure and Contrast changed: Contrast takes the
//     chat's value; Exposure is put back to the user's in the file and the dock says "Kept your
//     Exposure";
//   - the chat writes a short file with only what it set and no list: the user's Exposure is put back
//     and listed again, and the chat's Warmth shows;
//   - "Let the AI set this" on Exposure's pin: off the list, its value kept; the chat's next Exposure
//     stays.
// Not here: film.json's own values (Size, Captions, the switch) after a chat's turn, since the app
// looks at film.json again when a turn ends and this run starts none (app/tests/aiset.e2e.mjs checks
// that in the preview). A screenshot of every step goes to the folder, with realtest090-aiset.json. The
// film stays in the Library to look at; delete it there afterwards.
//
// Options (each also as an environment variable):
//   --ffmpeg <path>   RW_FFMPEG     ffmpeg for the test clip (default: ffmpeg on PATH)
//   --cdp <url>       RW_CDP        the app's DevTools address (default http://127.0.0.1:9333)
//   --preview <url>                 dry run against the browser preview (the vite dev server) in
//                                   headless Edge, on its sample film and its own clip (?clip=1 is
//                                   added). The preview's settings files are pretend ones in the
//                                   page, with the engine's keeper copied: a step that promises a
//                                   check on the file says CTRL (the controls and the pretend file)
//                                   instead of PASS
//   --size <WxH>                    the window for --preview (default 1600x1000)
//   --theme <dark|light>            the theme for --preview (default: the app's first-run dark)
//   --skip <step>                   skip a step by its number or a word of its name; repeatable
//   RW_PLAYWRIGHT                   a node_modules folder that holds playwright
//   RW_BROWSER                      the browser channel for --preview (default msedge)
// Exit code: 0 every step passed (or checked the controls only, or was skipped); 1 a step failed;
// 2 a wrong argument.
import { createRequire } from "node:module";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import * as chk from "./checks090.mjs";
import { makeLookClip } from "./checks080.mjs";
import { skips } from "./steps.mjs";

/* ------------------------------------------------------------ arguments */

function usage(problem) {
  console.error(`realtest090-aiset: ${problem}\nUsage: node tools/realtest/realtest090-aiset.mjs <screenshots folder> [--ffmpeg <path>] [--cdp <url>] [--preview <url> [--size <WxH>] [--theme <dark|light>]] [--skip <step>]...`);
  process.exit(2);
}
const flags = { skip: [] };
const rest = [];
for (let i = 2; i < process.argv.length; i++) {
  const a = process.argv[i];
  if (["--ffmpeg", "--cdp", "--preview", "--skip", "--size", "--theme"].includes(a)) {
    const v = process.argv[++i];
    if (v === undefined) usage(`${a} needs a value`);
    if (a === "--skip") flags.skip.push(v.toLowerCase());
    else flags[a.slice(2)] = v;
  } else if (a.startsWith("--")) usage(`unknown option ${a}`);
  else rest.push(a);
}
if (rest.length !== 1) usage("give one folder for the screenshots");
const SHOTS = path.resolve(rest[0]);
const FFMPEG = flags.ffmpeg ?? process.env.RW_FFMPEG ?? "ffmpeg";
const CDP = flags.cdp ?? process.env.RW_CDP ?? "http://127.0.0.1:9333";
const PREVIEW = flags.preview ?? null;
const REAL = !PREVIEW;
if (REAL && flags.size) usage("--size is for --preview; the installed app keeps its own window");
const SIZE = /^(\d+)x(\d+)$/.exec(flags.size ?? "1600x1000");
if (!SIZE) usage(`--size wants WxH, such as 1200x660, not ${flags.size}`);
if (REAL && flags.theme) usage("--theme is for --preview; the installed app keeps its own theme");
if (flags.theme && !["dark", "light"].includes(flags.theme)) usage(`--theme is dark or light, not ${flags.theme}`);
fs.mkdirSync(SHOTS, { recursive: true });

const pw = process.env.RW_PLAYWRIGHT ? createRequire(path.join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");

/* ------------------------------------------------------------ steps */

const stamp = new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
const FILM = `realtest-090-aiset-${stamp}`;
const CLIP = { name: "rt090-look.mp4", type: "video/mp4" };
/** The chat's values, far from what the user sets by hand (Exposure's slider at a fifth: about -0.6 EV). */
const CHAT = { first: { exposure: 0.3, contrast: 0.2 }, next: { exposure: 0.6, contrast: 0.4 }, short: { exposure: 0.9, warmth: 0.25 }, again: 0.1 };
const results = [];
const pageErrors = [];
let browser = null;
let page = null;
let n = 0;
let filmPath = null;

function summary(outcome) {
  const doc = { outcome, mode: REAL ? `installed app over ${CDP}` : `preview at ${PREVIEW}`, film: FILM, filmPath, clip: clipRel, steps: results, pageErrors };
  fs.writeFileSync(path.join(SHOTS, "realtest090-aiset.json"), JSON.stringify(doc, null, 2));
}
async function finish(code) {
  // A browser launched for --preview is closed; the installed app is only disconnected from.
  if (PREVIEW && browser) await browser.close().catch(() => {});
  process.exit(code);
}
class Skipped {
  constructor(why) {
    this.why = why;
  }
}
/** A dry run's pass on the controls and the preview's pretend file: no file on disk was checked. */
class ControlsOnly {
  constructor(note) {
    this.note = note;
  }
}
const real = (note) => (REAL ? note : new ControlsOnly(note));
async function step(name, fn) {
  n++;
  const id = String(n).padStart(2, "0");
  const slug = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 50);
  if (skips(flags.skip, n, name)) {
    results.push({ step: n, name, result: "skipped" });
    console.log(`SKIP ${id} ${name}`);
    return;
  }
  const t0 = Date.now();
  try {
    const note = (await fn()) ?? "";
    if (note instanceof Skipped) {
      results.push({ step: n, name, result: "skipped", note: note.why });
      console.log(`SKIP ${id} ${name}: ${note.why}`);
      return;
    }
    if (page) await page.screenshot({ path: path.join(SHOTS, `${id}-${slug}.png`) }).catch(() => {});
    if (note instanceof ControlsOnly) {
      results.push({ step: n, name, result: "controls only", ms: Date.now() - t0, note: note.note });
      console.log(`CTRL ${id} ${name}: ${note.note} [the preview's pretend file, not one on disk]`);
      return;
    }
    results.push({ step: n, name, result: "pass", ms: Date.now() - t0, note });
    console.log(`PASS ${id} ${name}${note ? `: ${note}` : ""}`);
  } catch (e) {
    let shot = path.join(SHOTS, `${id}-${slug}-FAILED.png`);
    if (!page || !(await page.screenshot({ path: shot }).then(() => true, () => false))) shot = "none (no app window)";
    const message = String(e?.message ?? e).split("\n")[0];
    results.push({ step: n, name, result: "FAILED", ms: Date.now() - t0, note: message });
    summary("failed");
    console.error(`\n######## FAILED at step ${id}: "${name}"\n######## ${message}\n######## screenshot: ${shot}`);
    if (e?.stack) console.error(e.stack.split("\n").slice(1, 5).join("\n"));
    await finish(1);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

/* ------------------------------------------------------------ helpers over the app */

/** The engine's own commands (the preview's mock answers the same ones). Used to read, never to act. */
const invoke = (cmd, args = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
/** Keeps a copy of each message the app sends a film's chat (harness_send); every call goes on unchanged. */
const listen = () =>
  page.evaluate(() => {
    const t = window.__TAURI_INTERNALS__;
    if (!t) return false;
    if (window.__rwSent) return true;
    window.__rwSent = [];
    const inner = t.invoke;
    const heard = function (cmd, args, opts) {
      if (cmd === "harness_send") window.__rwSent.push({ cmd, at: Date.now() });
      return inner.call(this, cmd, args, opts);
    };
    try {
      t.invoke = heard;
    } catch {
      // read-only here: the step says it couldn't hear
    }
    return t.invoke === heard;
  });
let listening = false;
const sentCount = () => page.evaluate(() => (window.__rwSent ?? []).length);

/** The in-app menu bar: a menu, then its item. */
async function menu(name, item) {
  await page.locator(`button[data-menu="${name}"]`).click();
  const entry = page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: item }).first();
  if (!(await entry.count())) {
    await page.keyboard.press("Escape");
    throw new Error(`the ${name} menu has no "${item}"`);
  }
  await entry.click();
}
/** Opens a dock from the Docks menu unless it is already showing (the menu item toggles it). */
async function dock(label, shown) {
  if (await page.locator(shown).count()) return;
  await menu("Docks", label);
  await page.waitForSelector(shown, { timeout: 10000 });
}
async function toStudio() {
  const sw = page.locator('.vsw button[data-view="studio"]');
  if (await sw.count()) {
    if ((await sw.getAttribute("aria-selected")) !== "true") await sw.click();
  } else await page.keyboard.press("Control+1");
}
/** As realtest080: the app moves every `title` into `data-tip`, so both are matched. */
const tipped = (sel, op, text) => `${sel}:is([data-tip${op}${JSON.stringify(text)}], [title${op}${JSON.stringify(text)}])`;
const LOOK = '[data-dock="look"] [data-session-look]';
const playerReady = () =>
  page.waitForFunction(() => {
    const v = document.querySelector(".stage video, video");
    return !!v && v.readyState >= 2 && v.videoWidth > 0;
  }, null, { timeout: 30000 });

/** The clip played in Finish, by its path in the film, and its settings file there. */
let clipRel = null;
const finishPath = () => path.join(filmPath, "edit", "finish", ...clipRel.split("/")) + ".json";
const readJson = (file) => {
  try {
    return JSON.parse(fs.readFileSync(file, "utf8"));
  } catch (e) {
    if (e.code === "ENOENT") return null;
    throw e;
  }
};
/** The clip's settings file as it is: on disk, or the preview's pretend one. null with none. */
const finishFile = async () => (REAL ? readJson(finishPath()) : page.evaluate(() => window.__rwPreview.finishFile()));
/** film.json as it is. */
const filmJson = async () => (REAL ? readJson(path.join(filmPath, "film.json")) : page.evaluate(() => window.__rwPreview.filmJson(window.__rwPreview.timelinePath())));
/** Reads a file twice a second until `ok(file)`; a file caught mid-write is read again. */
async function until(read, ok, what, ms = 10000) {
  let last = null;
  for (const t0 = Date.now(); Date.now() - t0 < ms; await page.waitForTimeout(500)) {
    const f = await read().catch(() => undefined);
    if (f !== undefined) last = f;
    if (f && ok(f)) return f;
  }
  throw new Error(`${what}, after ${ms / 1000} s (the file has ${JSON.stringify(last)?.slice(0, 300)})`);
}
function setAt(f, p, v) {
  const keys = p.split(".");
  let o = f;
  for (const k of keys.slice(0, -1)) o = o[k] ??= {};
  o[keys[keys.length - 1]] = v;
}
/**
 * The film's chat writes the clip's settings file: the file as it read it (or a new one), `values`
 * changed, written in place; its list set by hand as it read it. In the preview, its pretend file.
 */
async function chatWrites(values) {
  if (!REAL) return void (await page.evaluate((v) => window.__rwPreview.chatWritesFinish(v), values));
  const f = readJson(finishPath()) ?? {};
  for (const [p, v] of Object.entries(values)) setAt(f, p, v);
  fs.mkdirSync(path.dirname(finishPath()), { recursive: true });
  fs.writeFileSync(finishPath(), JSON.stringify(f, null, 2));
}
/** The chat writes a short file: only `values`, with no list set by hand. */
async function chatWritesShort(values) {
  if (!REAL) return void (await page.evaluate((v) => window.__rwPreview.chatWritesFinishRaw(v), values));
  const f = {};
  for (const [p, v] of Object.entries(values)) setAt(f, p, v);
  fs.writeFileSync(finishPath(), JSON.stringify(f, null, 2));
}
/** A slider in the Look dock by its label, and the value it holds. */
const slider = (label) => page.locator(`${LOOK} label.fsl`).filter({ has: page.locator(".fsl-l", { hasText: new RegExp(`^${label}$`) }) }).first();
const sliderValue = async (label) => Number(await slider(label).locator('input[type="range"]').inputValue());
/** What the slider shows beside it ("+0.30 EV"), without its AI mark or pin. */
const shownValue = (label) =>
  slider(label)
    .locator(".fsl-v")
    .evaluate((v) => [...v.childNodes].filter((c) => !(c instanceof Element && c.matches("button, [data-byai], [data-byhand]"))).map((c) => c.textContent).join("").trim())
    .catch(() => "nothing");
async function sliderShows(label, v, what, ms = 5000) {
  await page
    .waitForFunction(([sel, l, want]) => {
      const row = [...document.querySelectorAll(`${sel} label.fsl`)].find((r) => r.querySelector(".fsl-l")?.textContent.trim() === l);
      return !!row && Math.abs(Number(row.querySelector('input[type="range"]')?.value) - want) < 1e-6;
    }, [LOOK, label, v], { timeout: ms })
    .catch(async () => {
      throw new Error(`${what}: ${ms / 1000} s on, the Look dock's ${label} shows ${await shownValue(label)}, not ${v}`);
    });
}
/** A real click on a slider's track at a fraction of its width, as a person sets it by hand. */
async function slideTo(label, frac) {
  const input = slider(label).locator('input[type="range"]');
  await input.evaluate((e) => e.scrollIntoView({ block: "center" }));
  const b = await input.boundingBox();
  assert(b, `the ${label} slider is not on screen`);
  await page.mouse.click(b.x + 8 + (b.width - 16) * frac, b.y + b.height / 2);
}
/** A mark on a path in the Look dock (`byhand`: the pin; `byai`: the AI mark), there and reachable by a click. */
async function markShows(kind, p) {
  const m = page.locator(`${LOOK} [data-${kind}="${p}"]`).first();
  if (!(await m.count())) return false;
  await m.evaluate((e) => e.scrollIntoView({ block: "center" }));
  return m.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return r.width > 0 && !!hit && (hit === el || el.contains(hit));
  });
}
/** The Look dock's line about values the app kept ("Kept your Exposure at -0.60 EV"), or "". */
const keptLine = () => page.evaluate((s) => [...document.querySelectorAll(`${s} [data-finish-kept="pic"] .kept`)].map((k) => k.textContent.trim()).join(" | "), LOOK);

/* ------------------------------------------------------------ the run */

console.log(`realtest090-aiset: ${REAL ? `the installed app at ${CDP}` : `the preview at ${PREVIEW} (dry run)`}; screenshots in ${SHOTS}`);

await step("connect to the app", async () => {
  if (REAL) {
    try {
      browser = await pw.chromium.connectOverCDP(CDP, { timeout: 15000 });
    } catch (e) {
      throw new Error(`nothing answers at ${CDP}. Start Reelwright with the DevTools port open (see the top of this file). ${String(e?.message ?? e).split("\n")[0]}`);
    }
    const pages = browser.contexts().flatMap((c) => c.pages());
    page = pages.find((p) => /tauri\.localhost/.test(p.url())) ?? pages[0] ?? null;
    assert(page, "connected, but the app has no window");
  } else {
    browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
    const ctx = await browser.newContext({ viewport: { width: Number(SIZE[1]), height: Number(SIZE[2]) } });
    await ctx.addInitScript((theme) => localStorage.setItem("reelwright.window.v1", JSON.stringify({ onboarded: true, ...(theme ? { theme } : {}) })), flags.theme ?? null);
    // The preview's own clip (git-ignored in app/public): the copy committed for app/tests.
    const clip = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "app", "tests", "fixtures", "preview-clip.mp4");
    if (fs.existsSync(clip)) await ctx.route("**/preview-clip.mp4", (route) => route.fulfill({ path: clip, contentType: "video/mp4" }));
    page = await ctx.newPage();
    const url = new URL(PREVIEW);
    url.searchParams.set("clip", "1");
    url.searchParams.set("chats", "1");
    await page.goto(url.href);
  }
  page.on("pageerror", (e) => pageErrors.push(String(e?.message ?? e)));
  await page.waitForSelector("[data-menu], [data-screen=setup]", { timeout: 30000 });
  assert(!(await page.locator("[data-screen=setup]").count()), "the app is showing its setup screen; finish setup in the app first");
  for (let i = 0; i < 3 && (await page.locator(".dlg").count()); i++) await page.keyboard.press("Escape");
  listening = await listen();
  const theme = (await page.evaluate(() => document.documentElement.classList.contains("dark"))) ? "dark" : "light";
  const win = await page.evaluate(() => `${window.innerWidth}x${window.innerHeight}`);
  return `${page.url()}, window ${win}; the ${theme} theme; ${listening ? "hearing each message sent to a film's chat" : "can't hear messages sent to the chat"}`;
});

let clipFile = null;
await step("make the test clip with ffmpeg", async () => {
  if (!REAL) return new Skipped("the preview plays its own clip on its sample film");
  const dir = path.join(SHOTS, "media");
  fs.mkdirSync(dir, { recursive: true });
  clipFile = path.join(dir, CLIP.name);
  try {
    makeLookClip(FFMPEG, clipFile, 4);
  } catch (e) {
    throw new Error(`ffmpeg (${FFMPEG}) could not make ${CLIP.name}: ${String(e?.stderr ?? e?.message ?? e).trim().split("\n")[0]}. Pass --ffmpeg or set RW_FFMPEG.`);
  }
  return `${CLIP.name} ${(fs.statSync(clipFile).size / 1024).toFixed(0)} KB`;
});

await step("New film > Just make the folder", async () => {
  if (!REAL) return new Skipped("the dry run stays on the preview's sample film");
  await menu("File", "New film");
  const dlg = page.locator('.dlg[aria-label="New film"]');
  await dlg.waitFor({ timeout: 10000 });
  await dlg.locator('input[aria-label="Film name"]').fill(FILM);
  await dlg.locator("button", { hasText: "Just make the folder" }).click();
  await page.waitForFunction(() => !document.querySelector('.dlg[aria-label="New film"]'), null, { timeout: 15000 });
  const lib = await invoke("library_scan");
  const f = lib.films.find((x) => x.name === FILM);
  assert(f, `the Library has no film named ${FILM}`);
  filmPath = f.path;
  assert(fs.existsSync(filmPath), `the film's folder is not on disk: ${filmPath}`);
  return filmPath;
});

let sentBefore = 0;
await step('"AI sets each clip" off by hand in the Edit dock: film.json keeps it off as the user\'s, so nothing goes to the film\'s chat', async () => {
  await toStudio();
  await dock("Edit timeline", ".edtl, .edempty");
  const sw = page.locator("[data-firstpass] .fpass-sw");
  await sw.waitFor({ timeout: 10000 });
  assert((await sw.getAttribute("aria-pressed")) === "true", "the switch is already off: a new film starts with the AI setting each clip");
  await sw.click();
  const f = await until(filmJson, (j) => j.ai_sets_new_clips === false, "film.json's ai_sets_new_clips didn't turn false");
  chk.checkSwitchOff(f);
  assert((await sw.getAttribute("aria-pressed")) === "false", "the switch still shows on");
  sentBefore = listening ? await sentCount() : 0;
  return real(`film.json: ai_sets_new_clips ${f.ai_sets_new_clips}, set_by_hand ${JSON.stringify(f.set_by_hand)}`);
});

await step("drop the clip on the Assets dock", async () => {
  if (!REAL) return new Skipped("the preview's sample film has its clip");
  await dock("Assets", "[data-asset-bin]");
  const b64 = fs.readFileSync(clipFile).toString("base64");
  const dt = await page.evaluateHandle(([name, type, b64]) => {
    const t = new DataTransfer();
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    t.items.add(new File([bytes], name, { type }));
    return t;
  }, [CLIP.name, CLIP.type, b64]);
  const bin = page.locator("[data-asset-bin]");
  await bin.dispatchEvent("dragover", { dataTransfer: dt });
  await bin.dispatchEvent("drop", { dataTransfer: dt });
  await page
    .waitForFunction((nm) => [...document.querySelectorAll("[data-asset-bin] [data-asset]")].some((r) => r.getAttribute("data-asset").endsWith(nm)), CLIP.name, { timeout: 240000 })
    .catch(async () => {
      const listed = await page.locator("[data-asset-bin] [data-asset]").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-asset")));
      throw new Error(`the bin lists ${listed.join(", ") || "nothing"}, not ${CLIP.name}`);
    });
  const index = await invoke("assets_index", { path: filmPath });
  const a = index.assets.find((x) => x.file.endsWith(CLIP.name));
  assert(a, `the film's asset index has no ${CLIP.name}`);
  clipRel = a.file;
  return clipRel;
});

await step('play the clip in Finish: no settings file yet, and with the switch off its bar offers "Let the AI set this clip" and sends nothing', async () => {
  if (REAL) {
    await dock("Scenes", '[data-dock="scenes"]');
    const row = () => page.locator(`[data-dock="scenes"] ${tipped(".sclip", "^=", `${clipRel} `)}`).first();
    for (const deadline = Date.now() + 15000; !(await row().count()); await page.waitForTimeout(300)) {
      const work = page.locator('[data-dock="scenes"] .sclip.work');
      if ((await work.count()) && /Work files/.test((await work.textContent()) ?? "")) await work.click();
      assert(Date.now() < deadline, `${clipRel} is not in the Scenes dock`);
    }
    await row().click();
  }
  await playerReady();
  await dock("Look", LOOK);
  await page.locator(`${LOOK} label.fsl`).first().waitFor({ timeout: 10000 });
  if (!REAL) {
    clipRel = await page.waitForFunction(() => window.__rwPreview.finishOpen()?.clip ?? null, null, { timeout: 8000 }).then((h) => h.jsonValue());
  }
  assert((await finishFile()) === null, `${clipRel} has a settings file before anything was set`);
  const ask = page.locator(`[data-dock="look"] [data-firstpass-ask]`);
  await ask.waitFor({ timeout: 8000 }).catch(() => {
    throw new Error('the Look dock\'s bar has no "Let the AI set this clip" for a clip with nothing set, with the switch off');
  });
  const said = (await ask.innerText()).trim();
  // Give the first pass the time it takes to send (1.2 s after the clip shows) and then some.
  await page.waitForTimeout(2500);
  if (listening) assert((await sentCount()) === sentBefore, "a message went to the film's chat with the switch off");
  return real(`${clipRel}: no file; the bar says "${said}"; ${listening ? "nothing sent" : "can't hear the chat's messages"}`);
});

await step("the chat writes Exposure and Contrast in the clip's settings file: the Look dock shows both at once, each with the AI mark and no pin", async () => {
  const t0 = Date.now();
  await chatWrites(CHAT.first);
  await sliderShows("Contrast", CHAT.first.contrast, `the chat wrote ${REAL ? finishPath() : "the pretend file"}`);
  await sliderShows("Exposure", CHAT.first.exposure, "the chat's Exposure");
  const ms = Date.now() - t0;
  for (const p of ["exposure", "contrast"]) {
    assert(await markShows("byai", p), `${p} has no AI mark`);
    assert(!(await page.locator(`${LOOK} [data-byhand="${p}"]`).count()), `${p} shows a pin though only the chat set it`);
  }
  chk.checkChatSet(await finishFile(), CHAT.first);
  return real(`Exposure ${await shownValue("Exposure")} and Contrast ${await shownValue("Contrast")} ${ms} ms after the write, each with the AI mark`);
});

let mine = null;
await step("the user moves Exposure (a real click on its slider): the file lists it as set by hand with the user's value, and its pin shows", async () => {
  await slideTo("Exposure", 0.2);
  const f = await until(finishFile, (x) => chk.handOf(x).includes("exposure"), "Exposure isn't listed as set by hand");
  mine = chk.checkByHand(f, "exposure", [CHAT.first.exposure, CHAT.next.exposure, CHAT.short.exposure, CHAT.again]);
  assert(Math.abs((await sliderValue("Exposure")) - mine) < 1e-6, `the dock shows ${await shownValue("Exposure")}, the file ${mine}`);
  chk.checkChatSet(f, { contrast: CHAT.first.contrast });
  assert(await markShows("byhand", "exposure"), "no pin on Exposure");
  assert(!(await page.locator(`${LOOK} [data-byai="exposure"]`).count()), "Exposure still has the AI mark");
  return real(`Exposure ${await shownValue("Exposure")} (${mine}), set_by_hand ${JSON.stringify(chk.handOf(f))}; the chat's Contrast stays`);
});

await step("the chat writes the file again as it read it: Contrast takes the chat's value; Exposure is put back to the user's and the dock says it kept it", async () => {
  assert(mine !== null, "nothing was set by hand (the step before did not run)");
  await chatWrites(CHAT.next);
  await sliderShows("Contrast", CHAT.next.contrast, "the chat's Contrast");
  const ask = { hand: mine, chat: CHAT.next.exposure, label: "Exposure" };
  let seen = null;
  for (const t0 = Date.now(); Date.now() - t0 < 10000; await page.waitForTimeout(250)) {
    const f = await finishFile().catch(() => null);
    if (!f) continue;
    seen = { f, line: await keptLine() };
    try {
      if (chk.keeperOutcome(f, "exposure", ask, seen.line) === "kept") break;
    } catch {} // between states while the keeper works: look again
  }
  assert(seen, "the clip's settings file could not be read for 10 s after the chat's write");
  if (chk.keeperOutcome(seen.f, "exposure", ask, seen.line) === "none") throw new Error(`the chat's Exposure ${CHAT.next.exposure} stayed in the file and the dock shows ${await shownValue("Exposure")}, with no "Kept your" line: nothing kept the Exposure set by hand`);
  chk.checkKept(seen.f, { kept: { exposure: mine }, taken: { contrast: CHAT.next.contrast } });
  await sliderShows("Exposure", mine, "the user's Exposure, put back");
  assert(await markShows("byhand", "exposure"), "Exposure lost its pin when the app kept it");
  return real(`Exposure back to ${mine} in the file and the dock; Contrast ${await shownValue("Contrast")}; the dock says "${seen.line}"`);
});

await step("the chat writes a short file with only what it set and no list: the user's Exposure is put back and listed, and the chat's Warmth shows", async () => {
  assert(mine !== null, "nothing was set by hand (an earlier step did not run)");
  await chatWritesShort(CHAT.short);
  await sliderShows("Warmth", CHAT.short.warmth, "the chat's Warmth");
  const f = await until(finishFile, (x) => chk.handOf(x).includes("exposure") && Math.abs(chk.valueAt(x, "exposure") - mine) < 1e-9, "the user's Exposure wasn't put back and listed after a write without the list");
  chk.checkKept(f, { kept: { exposure: mine }, taken: { warmth: CHAT.short.warmth } });
  await sliderShows("Exposure", mine, "the user's Exposure, after a write without the list");
  return real(`Exposure ${mine}, set_by_hand ${JSON.stringify(chk.handOf(f))}; Warmth ${await shownValue("Warmth")}`);
});

await step('"Let the AI set this" on Exposure\'s pin: off the list, its value kept; the chat\'s next Exposure stays', async () => {
  assert(mine !== null, "nothing was set by hand (an earlier step did not run)");
  const pin = page.locator(`${LOOK} [data-byhand="exposure"]`).first();
  await pin.evaluate((e) => e.scrollIntoView({ block: "center" }));
  await pin.click();
  const item = page.locator('[role="menuitem"]', { hasText: "Let the AI set this" });
  await item.waitFor({ timeout: 3000 });
  await item.click();
  let f = await until(finishFile, (x) => !chk.handOf(x).includes("exposure"), "Exposure is still listed after Let the AI set this");
  chk.checkReleased(f, "exposure", mine);
  await chatWrites({ exposure: CHAT.again });
  await sliderShows("Exposure", CHAT.again, "the chat's Exposure after the release");
  // The keeper had 10 s in the step before; this write it leaves alone.
  await page.waitForTimeout(REAL ? 3000 : 600);
  f = await finishFile();
  chk.checkChatSet(f, { exposure: CHAT.again });
  const line = await keptLine();
  assert(!/Exposure/.test(line), `the dock says "${line}" about the chat's own Exposure`);
  assert(await markShows("byai", "exposure"), "the chat's Exposure has no AI mark");
  return real(`released at ${mine}; the chat's ${CHAT.again} stayed with the AI mark, set_by_hand ${JSON.stringify(chk.handOf(f))}`);
});

summary(pageErrors.length ? "passed, with page errors" : "passed");
console.log(`\nrealtest090-aiset: ${results.filter((r) => r.result === "pass").length} passed, ${results.filter((r) => r.result === "controls only").length} controls only, ${results.filter((r) => r.result === "skipped").length} skipped${pageErrors.length ? `; page errors: ${pageErrors.join(" | ")}` : ""}`);
await finish(0);
