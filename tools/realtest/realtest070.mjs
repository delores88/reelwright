// Real-app check for Reelwright 0.7.0. It drives the INSTALLED app through WebView2's DevTools
// port with Playwright, clicking, dragging and pressing keys the way a person does, and checks the
// results through the app's own engine commands and the film's files. It stops at the first
// failure and prints that step's name.
//
// Start the app with its DevTools port open (PowerShell):
//   $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333"
//   Start-Process "$env:LOCALAPPDATA\Reelwright\reelwright.exe"
// then, from the repository:
//   node tools/realtest/realtest070.mjs <screenshots folder> --ffmpeg <ffmpeg.exe>
//
// The steps: make two synthetic clips with ffmpeg (testsrc2 pictures, sine tones); New film >
// Just make the folder ("realtest-070-<time>"), with "AI sets each clip" off so nothing goes to
// the film's real chat; drop the clips on the Assets dock; a new edit from
// the film's assets; move a clip, trim a clip, close the gap and add a dissolve at the cut; trim the
// first clip's head to frame 62 (an odd frame); Preview, check the player plays the render on screen
// (with the Assets and Edit docks open the stage keeps its 160 px of picture, not under a dock), and that
// the render's frame 62 shows the clip while frame 61 is still black; export OTIO, FCPXML, Premiere
// XML and EDL, check the files in out/ and that their media links name files that exist, with no
// \\?\ prefix (checks.mjs, tried on good and broken files by checks.test.mjs); open the Transcript
// dock (the clip's words, or the empty state that matches the film's asset index: "No speech was
// heard in this clip." for these tone-only clips); from Library, Socials and Machines get back to the
// edit in one click, and from the animation editor with Esc. A screenshot of every step goes to the
// folder, with realtest070.json. The film stays in the Library to look at; delete it there afterwards.
//
// Two steps check the render regressions found in review (before "no script errors"):
// - a portrait phone clip, stored landscape with a 90-degree display rotation (red above blue when
//   upright), dropped on the bin, put in a new edit from the assets and previewed: the preview's
//   frame in the middle of the clip must be upright and pillarboxed;
// - a 120-clip edit (6 frames each, with linked sound, cut from the two clips) written to
//   edit/timeline.json from outside, as the chat writes it; the watcher reloads it, then Export
//   video > H.264 at 1920x1080 (the Preview is capped at 960 wide). Every ffmpeg the app starts is
//   watched for its peak working set: it must stay under 3 GB, and the render must have the edit's
//   frames.
//   The time and the peak are reported either way.
// The script stops at its first failure, so to see the second one fail too, run again with
// --skip phone.
//
// Options (each also as an environment variable):
//   --ffmpeg <path>   RW_FFMPEG     ffmpeg for the clips and the frame check (default: ffmpeg on PATH)
//   --cdp <url>       RW_CDP        the app's DevTools address (default http://127.0.0.1:9333)
//   --app-pid <id>                  the app's process, whose ffmpeg the long-edit step watches
//                                   (default: the one reelwright process)
//   --preview <url>                 dry run against the browser preview (the vite dev server) in
//                                   headless Edge instead; the engine is the preview's mock, so
//                                   the checks on the film's files are skipped
//   --size <WxH>                    the window for --preview (default 1600x1000); the installed
//                                   app opens at 1200x660, its least size is 960x600
//   --theme <dark|light>            the theme for --preview (default: the app's first-run dark); the
//                                   installed app keeps the one it has
//   --skip <step>                   skip a step by its number (that step only) or a word of its
//                                   name (every step with it); repeatable
//   RW_PLAYWRIGHT                   a node_modules folder that holds playwright
//   RW_BROWSER                      the browser channel for --preview (default msedge)
import { createRequire } from "node:module";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { checkClipStartsAt, checkExportLinks, checkFrameCount, checkPeakMemory, checkUprightPortrait, gb, makePhoneClip, videoFps, watchMemory } from "./checks.mjs";
import { aiSetsEachClipOff, EXPORT_ENDED, exportedVideo, readFilmJson, skips } from "./steps.mjs";

/* ------------------------------------------------------------ arguments */

function usage(problem) {
  console.error(`realtest070: ${problem}\nUsage: node tools/realtest/realtest070.mjs <screenshots folder> [--ffmpeg <path>] [--cdp <url>] [--app-pid <id>] [--preview <url> [--size <WxH>] [--theme <dark|light>]] [--skip <step>]...`);
  process.exit(2);
}
const flags = { skip: [] };
const rest = [];
for (let i = 2; i < process.argv.length; i++) {
  const a = process.argv[i];
  if (["--ffmpeg", "--cdp", "--app-pid", "--preview", "--skip", "--size", "--theme"].includes(a)) {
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
const FILM = `realtest-070-${stamp}`;
const CLIPS = [
  { name: "realtest-a.mp4", seconds: 6, tone: 440 },
  { name: "realtest-b.mp4", seconds: 5, tone: 660 },
];
const results = [];
const pageErrors = [];
let browser = null;
let page = null;
let n = 0;

function summary(outcome) {
  const doc = { outcome, mode: REAL ? `installed app over ${CDP}` : `preview at ${PREVIEW}`, film: FILM, filmPath, steps: results, pageErrors };
  fs.writeFileSync(path.join(SHOTS, "realtest070.json"), JSON.stringify(doc, null, 2));
}
async function finish(code) {
  // A browser launched for --preview is closed; the installed app is only disconnected from.
  if (PREVIEW && browser) await browser.close().catch(() => {});
  process.exit(code);
}
/** A step's answer when it can only run on the installed app (the preview's engine writes no files). */
class Skipped {
  constructor(why) {
    this.why = why;
  }
}
const realOnly = () => new Skipped("checks the film's files, so it runs only on the installed app");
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
    const shot = path.join(SHOTS, `${id}-${slug}.png`);
    if (page) await page.screenshot({ path: shot }).catch(() => {});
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
const near = (a, b, tol, what) => assert(Math.abs(a - b) <= tol, `${what}: expected ${b.toFixed(3)}, got ${a.toFixed(3)}`);

/* ------------------------------------------------------------ helpers over the app */

let filmPath = null;
/** The engine's own commands (the preview's mock answers the same ones). Used to read, never to act. */
const invoke = (cmd, args = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
const readEdit = async () => {
  const doc = await invoke("timeline_get", { path: filmPath });
  assert(doc?.timeline, "the film has no edit");
  return doc;
};
const dur = (it) => (it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration);
const endOf = (it) => it.at + dur(it);
const itemById = (tl, id) => tl.tracks.flatMap((t) => t.items.map((i) => ({ ...i, track: t.id }))).find((i) => i.id === id) ?? null;
/** The first two picture clips of the first video track that has clips, in time order. */
function firstTwo(tl) {
  const track = tl.tracks.find((t) => t.kind === "video" && t.items.filter((i) => i.kind === "clip").length >= 2);
  assert(track, "no video track with two clips");
  const [a, b] = track.items.filter((i) => i.kind === "clip").sort((x, y) => x.at - y.at);
  return { a, b, track: track.id };
}
const box = async (sel) => {
  const b = await page.locator(sel).first().boundingBox();
  assert(b, `${sel} is not on screen`);
  return b;
};
async function drag(x0, y0, x1, y1, steps = 14) {
  await page.mouse.move(x0, y0);
  await page.mouse.down();
  for (let i = 1; i <= steps; i++) await page.mouse.move(x0 + ((x1 - x0) * i) / steps, y0 + ((y1 - y0) * i) / steps);
  await page.mouse.up();
}
/** Waits until the engine holds a newer edit than `before`, then returns it. */
async function savedAfter(before, what) {
  const t0 = Date.now();
  while (Date.now() - t0 < 15000) {
    const doc = await invoke("timeline_get", { path: filmPath });
    if (doc?.revision !== before && doc?.timeline) {
      await page.waitForTimeout(150);
      return (await readEdit()).timeline;
    }
    await page.waitForTimeout(150);
  }
  throw new Error(`${what}: the edit was not saved within 15 s`);
}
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
  await menu("Panels", label);
  await page.waitForSelector(shown, { timeout: 10000 });
}
const view = () => page.evaluate(() => document.querySelector('.vsw button[aria-selected="true"]')?.getAttribute("data-view") ?? null);
/** On the edit view: Edit selected in the switcher, no animation editor, review area or dialog over it, the Edit dock showing. */
async function onEdit(what) {
  await page
    .waitForFunction(
      () => document.querySelector('.vsw button[aria-selected="true"]')?.getAttribute("data-view") === "studio" && !document.querySelector(".anim, .dlg, .rvh") && !!document.querySelector(".edtl, .edempty"),
      null,
      { timeout: 5000 },
    )
    .catch(async () => {
      throw new Error(`${what}: not back on the edit view (switcher shows ${await view()}, animation editor ${(await page.locator(".anim").count()) ? "open" : "closed"})`);
    });
}
const note = () => page.evaluate(() => document.querySelector(".ednote")?.textContent?.trim() ?? "");

/** Drops files ({ name, file }) on the Assets dock's bin, then waits until the bin lists them all. */
async function dropOnBin(list) {
  const files = list.map((c) => ({ name: c.name, b64: fs.readFileSync(c.file).toString("base64") }));
  // A real HTML drop event on the bin, carrying the files' bytes, as a drag from Explorer does.
  const dt = await page.evaluateHandle((list) => {
    const t = new DataTransfer();
    for (const f of list) {
      const bin = atob(f.b64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      t.items.add(new File([bytes], f.name, { type: "video/mp4" }));
    }
    return t;
  }, files);
  const bin = page.locator("[data-asset-bin]");
  await bin.dispatchEvent("dragover", { dataTransfer: dt });
  await bin.dispatchEvent("drop", { dataTransfer: dt });
  // The real app probes each file, makes its poster and listens for speech: allow a while.
  await page
    .waitForFunction(
      (names) => names.every((nm) => [...document.querySelectorAll("[data-asset-bin] [data-asset]")].some((r) => r.getAttribute("data-asset").endsWith(nm))),
      list.map((c) => c.name),
      { timeout: REAL ? 180000 : 10000 },
    )
    .catch(async () => {
      const err = await page.locator("[data-asset-error]").first().textContent().catch(() => null);
      throw new Error(`the bin does not list ${list.map((c) => c.name).join(" and ")}${err ? `: ${err.trim()}` : ""}`);
    });
}

/** Presses Preview in the Edit dock and waits for the render; on the app, returns the newest preview file. */
async function previewRender() {
  await editAction("Preview", "Preview");
  await page.waitForFunction(() => [...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: 10000 }).catch(() => {});
  await page.waitForFunction(() => ![...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: REAL ? 600000 : 15000 });
  const said = await note();
  assert(!/could not/i.test(said), `the dock says: ${said}`);
  if (!REAL) return null;
  const dir = path.join(filmPath, "edit", "previews");
  const made = fs.existsSync(dir) ? fs.readdirSync(dir).filter((f) => /^preview-.*\.mp4$/.test(f)) : [];
  assert(made.length, `no preview render in ${dir}`);
  return made.map((f) => path.join(dir, f)).sort((x, y) => fs.statSync(y).mtimeMs - fs.statSync(x).mtimeMs)[0];
}

/** The installed app's process (its ffmpeg runs under it): --app-pid, else the one reelwright process. */
function appPid() {
  if (flags["app-pid"]) return Number(flags["app-pid"]);
  const said = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "(Get-Process -Name reelwright -ErrorAction SilentlyContinue).Id -join ' '"], { encoding: "utf8" }).stdout ?? "";
  const ids = said.trim().split(/\s+/).filter(Boolean).map(Number);
  assert(ids.length === 1, ids.length ? `${ids.length} reelwright processes (${ids.join(", ")}); pass --app-pid` : "no reelwright process is running");
  return ids[0];
}

/** Frame `k` of a video saved as a PNG next to the screenshots, for a person to look at. */
function saveFrame(file, k, png) {
  try {
    execFileSync(FFMPEG, ["-y", "-v", "error", "-i", file, "-vf", `select=eq(n\\,${k})`, "-frames:v", "1", png]);
    return png;
  } catch {
    return null;
  }
}

/* ------------------------------------------------------------ the run */

console.log(`realtest070: ${REAL ? `the installed app at ${CDP}` : `the preview at ${PREVIEW} (dry run)`}; screenshots in ${SHOTS}`);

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
    // No theme saved, as on a first run (the app opens dark), unless --theme names one. The window is
    // --size's (default 1600x1000).
    const ctx = await browser.newContext({ viewport: { width: Number(SIZE[1]), height: Number(SIZE[2]) } });
    await ctx.addInitScript((theme) => {
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ view: "library", mode: "auto", onboarded: true, ...(theme ? { theme } : {}) }));
    }, flags.theme ?? null);
    // The preview's engine shows every shot as /preview-clip.mp4, which app/public doesn't carry
    // (git-ignored), and the server answers its page instead: no shot would have a length, so the
    // Edit dock would find no spare footage for the dissolve. Serve the committed 12 s copy, as
    // app/tests/edit.e2e.mjs does.
    const clip = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "app", "tests", "fixtures", "preview-clip.mp4");
    assert(fs.existsSync(clip), `the preview's clip is missing: ${clip}`);
    await ctx.route("**/preview-clip.mp4", (r) => r.fulfill({ path: clip, contentType: "video/mp4" }));
    page = await ctx.newPage();
    const url = new URL(PREVIEW);
    url.searchParams.set("edit", "none"); // a new film starts with no edit, as in the app
    await page.goto(url.toString());
  }
  page.on("pageerror", (e) => pageErrors.push(String(e?.message ?? e)));
  await page.waitForSelector(".vsw, [data-screen=setup]", { timeout: 30000 });
  assert(!(await page.locator("[data-screen=setup]").count()), "the app is showing its setup screen; finish setup in the app first");
  // A dialog left open (What's new, a question) would take the clicks.
  for (let i = 0; i < 3 && (await page.locator(".dlg").count()); i++) await page.keyboard.press("Escape");
  // The window's size decides which Edit dock buttons show and which fold into More.
  const win = await page.evaluate(() => `${window.innerWidth}x${window.innerHeight}`);
  const theme = (await page.evaluate(() => document.documentElement.classList.contains("dark"))) ? "dark" : "light";
  return `${page.url()}, window ${win}; the ${theme} theme`;
});

await step("make two synthetic clips with ffmpeg", async () => {
  const dir = path.join(SHOTS, "clips");
  fs.mkdirSync(dir, { recursive: true });
  for (const c of CLIPS) {
    const file = path.join(dir, c.name);
    try {
      execFileSync(
        FFMPEG,
        ["-y", "-hide_banner", "-loglevel", "error",
          "-f", "lavfi", "-i", `testsrc2=size=1280x720:rate=30:duration=${c.seconds}`,
          "-f", "lavfi", "-i", `sine=frequency=${c.tone}:sample_rate=48000:duration=${c.seconds}`,
          "-c:v", "libx264", "-preset", "veryfast", "-crf", "26", "-pix_fmt", "yuv420p",
          "-c:a", "aac", "-b:a", "128k", "-shortest", "-movflags", "+faststart", file],
        { stdio: ["ignore", "ignore", "pipe"] },
      );
    } catch (e) {
      throw new Error(`ffmpeg (${FFMPEG}) could not make ${c.name}: ${String(e?.stderr ?? e?.message ?? e).trim().split("\n")[0]}. Pass --ffmpeg or set RW_FFMPEG.`);
    }
    c.file = file;
    c.bytes = fs.statSync(file).size;
    assert(c.bytes > 10000, `${c.name} is only ${c.bytes} bytes`);
  }
  return CLIPS.map((c) => `${c.name} ${c.seconds} s, ${(c.bytes / 1024).toFixed(0)} KB`).join("; ");
});

await step("New film > Make an empty film", async () => {
  await menu("File", "New film");
  const dlg = page.locator('.dlg[aria-label="New film"]');
  await dlg.waitFor({ timeout: 10000 });
  await dlg.locator('input[aria-label="Film name"]').fill(FILM);
  await dlg.locator("button", { hasText: "Make an empty film" }).click();
  await page.waitForFunction(() => !document.querySelector('.dlg[aria-label="New film"]'), null, { timeout: 15000 });
  const lib = await invoke("library_scan");
  const f = lib.films.find((x) => x.name === FILM);
  assert(f, `the Library has no film named ${FILM}`);
  filmPath = f.path;
  if (REAL) assert(fs.existsSync(filmPath), `the film's folder is not on disk: ${filmPath}`);
  await page.waitForFunction((name) => document.querySelector(".mb")?.textContent?.includes(name), FILM, { timeout: 10000 }).catch(() => {
    throw new Error("the title bar does not show the new film");
  });
  // Before anything goes on the film: nothing this run does may go to the film's real chat.
  const off = await aiSetsEachClipOff(
    page,
    async () => {
      if ((await view()) !== "studio") await page.locator('.vsw button[data-view="studio"]').click();
      await dock("Edit timeline", ".edtl, .edempty");
    },
    () => (REAL ? readFilmJson(path.join(filmPath, "film.json")) : page.evaluate((p) => window.__rwPreview.filmJson(p), filmPath)),
  );
  return `${filmPath}; ${off}`;
});

await step("drop the two clips on the Assets dock", async () => {
  if ((await view()) !== "studio") await page.locator('.vsw button[data-view="studio"]').click();
  await dock("Assets", "[data-asset-bin]");
  await dropOnBin(CLIPS);
  const index = await invoke("assets_index", { path: filmPath });
  const found = CLIPS.map((c) => index.assets.find((a) => a.file.endsWith(c.name)));
  assert(found.every(Boolean), "the film's asset index does not have both clips");
  for (const c of CLIPS) c.asset = index.assets.find((a) => a.file.endsWith(c.name));
  if (REAL) for (const c of CLIPS) assert(fs.existsSync(path.join(filmPath, c.asset.file)), `${c.asset.file} is not in the film's folder`);
  return found.map((a) => `${a.file} (${a.kind})`).join(", ");
});

let edit0 = null;
await step("New edit from the film's assets", async () => {
  await dock("Edit timeline", ".edtl, .edempty");
  const before = (await invoke("timeline_get", { path: filmPath }))?.revision ?? "";
  if (await page.locator(".edempty").count()) {
    await page.locator(".edempty button", { hasText: "From its assets" }).click();
  } else {
    await editAction("New", "New edit…");
    await page.locator(".pop >> text=From the film's assets").first().click();
    {
      // 0.9.2: with an edit already there, Reelwright asks before it replaces it.
      const replaceOk = page.locator(".dlg button", { hasText: "Replace the edit" });
      if (await replaceOk.waitFor({ timeout: 700 }).then(() => true, () => false)) await replaceOk.click();
    }
  }
  const tl = await savedAfter(before, "new edit");
  const { a, b } = firstTwo(tl);
  await page.waitForSelector(`[data-item="${b.id}"]`, { timeout: 10000 });
  if (REAL) {
    const sources = tl.tracks.flatMap((t) => t.items).map((i) => i.source ?? "");
    for (const c of CLIPS) assert(sources.some((s) => s.endsWith(c.name)), `the edit does not use ${c.name}`);
  }
  edit0 = tl;
  return `${a.id} ${a.at.toFixed(2)}-${endOf(a).toFixed(2)} s, ${b.id} ${b.at.toFixed(2)}-${endOf(b).toFixed(2)} s, ${tl.fps} fps ${tl.width}x${tl.height}`;
});

const FRAME = () => 1 / (edit0?.fps || 30);
/** The tracks' lanes on screen: from the track heads to the dock's right edge (its scrollbar left out). */
const lanes = () =>
  page.evaluate(() => {
    const s = document.querySelector(".edscroll");
    const r = s.getBoundingClientRect();
    const head = document.querySelector(".edcorner")?.getBoundingClientRect().width ?? 0;
    return { left: r.left + head, right: r.left + s.clientWidth };
  });
/**
 * The timeline draws only what is on screen, and a narrow dock (the app's first 1200x660 window,
 * beside the Director) shows a few seconds of it: before a clip is measured, grabbed or clicked, the
 * tracks scroll to it. Time `t` (by default the clip's start) goes a fraction `at` of the way across
 * the lanes, then the clip's track into view under the ruler. Returns the clip's box.
 */
async function showTime(item, t = item.at, at = 0.1) {
  const sel = `[data-item="${item.id}"]`;
  // Seconds to pixels from any item that is drawn (each has its own length in the edit).
  const tl = (await readEdit()).timeline;
  const drawn = await page.locator(".edscroll [data-item]").evaluateAll((els) => els.map((e) => ({ id: e.getAttribute("data-item"), w: e.getBoundingClientRect().width })));
  const ref = drawn.map((d) => ({ ...d, it: itemById(tl, d.id) })).find((d) => d.it && dur(d.it) > 0 && d.w > 2);
  assert(ref, "nothing is drawn on the timeline to measure its zoom by");
  const p = ref.w / dur(ref.it);
  await page.evaluate(
    ([x, at]) => {
      const s = document.querySelector(".edscroll");
      const head = document.querySelector(".edcorner")?.getBoundingClientRect().width ?? 0;
      s.scrollLeft = Math.max(0, x - (s.clientWidth - head) * at);
    },
    [t * p, at],
  );
  await page.waitForSelector(sel, { timeout: 5000 }).catch(() => {
    throw new Error(`${item.id} is not drawn with the tracks scrolled to ${t.toFixed(2)} s`);
  });
  // Its track into view (the band may be short); across, the tracks stay where they were put.
  await page.evaluate((sel) => {
    const s = document.querySelector(".edscroll");
    const x = s.scrollLeft;
    document.querySelector(sel).scrollIntoView({ block: "nearest", inline: "nearest" });
    s.scrollLeft = x;
  }, sel);
  await page.waitForTimeout(80);
  return box(sel);
}
/** A point in the part of a clip that shows in the lanes (a clip can be wider than a narrow dock). */
async function grab(bx) {
  const l = await lanes();
  const x0 = Math.max(bx.x, l.left + 4);
  const x1 = Math.min(bx.x + bx.width, l.right - 4);
  assert(x1 - x0 > 8, `the clip shows only ${Math.round(x1 - x0)} px between the track heads and the dock's edge`);
  return { x: (x0 + x1) / 2, y: bx.y + bx.height / 2 };
}
/** A drag by `dx` from a point, dropped clear of the lanes' edges, where the tracks scroll by themselves. */
async function dragBy(pt, dx) {
  const l = await lanes();
  const end = pt.x + dx;
  assert(pt.x > l.left && pt.x < l.right && end > l.left + 20 && end < l.right - 28, `a ${Math.round(dx)} px drag from x ${Math.round(pt.x)} leaves the lanes (${Math.round(l.left)} to ${Math.round(l.right)}) or ends where they scroll by themselves`);
  await drag(pt.x, pt.y, end, pt.y);
}
/** Pixels per second on screen, from a clip's drawn width (the tracks scroll to it when it is not drawn). */
async function pps(item) {
  const sel = `[data-item="${item.id}"]`;
  const bx = (await page.locator(sel).count()) ? await box(sel) : await showTime(item);
  return bx.width / dur(item);
}
/** Zooms in with the toolbar until a second is at least `min` px wide, so a 1 s drag is a clear drag. */
async function zoomFor(item, min = 40) {
  for (let i = 0; i < 12 && (await pps(item)) < min; i++) {
    await page.locator('.edbar button[aria-label^="Zoom in"]').click();
    await page.waitForTimeout(80);
  }
  const p = await pps(item);
  assert(p >= min, `zoomed in as far as the toolbar goes, and 1 s is still ${p.toFixed(1)} px`);
  return p;
}
/**
 * An Edit dock action by its own header button; in a narrow dock (under 568 px, as in the app's
 * first window beside the Director) Render, Export, Import and New fold into More, under 360 px
 * Preview too, and More's row opens the same menu (Preview runs).
 */
async function editAction(name, row) {
  const own = page.locator(".edhb button", { hasText: new RegExp(`^\\s*${name}`) }).first();
  if (await own.isVisible()) return own.click();
  const more = page.locator(".edhb button", { hasText: /^\s*More/ }).first();
  assert(await more.isVisible(), `the Edit dock shows neither ${name} nor More`);
  await more.click();
  await page.locator(".pop .pr", { hasText: row }).first().click();
}

let ids = null;
await step("move a clip 1 s later", async () => {
  const { a, b } = firstTwo(edit0);
  ids = { a: a.id, b: b.id };
  const p = await zoomFor(b);
  const pt = await grab(await showTime(b, b.at, 0.1));
  const rev0 = (await readEdit()).revision;
  await dragBy(pt, p);
  const tl = await savedAfter(rev0, "move");
  const b1 = itemById(tl, b.id);
  near(b1.at, b.at + 1, 2 * FRAME(), `${b.id} start`);
  assert(b1.track === firstTwo(edit0).track, `${b.id} changed track to ${b1.track}`);
  if (b.link) near(itemById(tl, b.link).at, b1.at, 1e-6, `its sound ${b.link}`);
  return `${b.id} ${b.at.toFixed(2)} → ${b1.at.toFixed(2)} s${b.link ? `, ${b.link} with it` : ""}`;
});

await step("trim a clip's end 1 s shorter", async () => {
  const tl0 = (await readEdit()).timeline;
  const a = itemById(tl0, ids.a);
  const p = await pps(a);
  // Its end edge 70% of the way across the lanes, with room to drag it 1 s back.
  const ax = await showTime(a, endOf(a), 0.7);
  const rev0 = (await readEdit()).revision;
  await dragBy({ x: ax.x + ax.width - 2, y: ax.y + ax.height / 2 }, -p);
  const tl = await savedAfter(rev0, "trim");
  const a1 = itemById(tl, a.id);
  near(a1.out, a.out - 1, 2 * FRAME(), `${a.id} out point`);
  near(a1.at, a.at, 1e-6, `${a.id} start (unmoved)`);
  near(itemById(tl, ids.b).at, itemById(tl0, ids.b).at, 1e-6, `${ids.b} (unmoved)`);
  if (a.link) near(itemById(tl, a.link).out, a1.out, 2 * FRAME(), `its sound ${a.link}`);
  return `${a.id} out ${a.out.toFixed(2)} → ${a1.out.toFixed(2)} s`;
});

await step("move the clip back against the cut (snapping)", async () => {
  const tl0 = (await readEdit()).timeline;
  const a = itemById(tl0, ids.a);
  const b = itemById(tl0, ids.b);
  const p = await pps(b);
  // Its start 60% of the way across the lanes: the drag back to the cut stays on screen.
  const pt = await grab(await showTime(b, b.at, 0.6));
  const rev0 = (await readEdit()).revision;
  // Dropped 3 px after the other clip's end: snapping puts it on the cut.
  const dx = (endOf(a) - b.at) * p + 3;
  await dragBy(pt, dx);
  const tl = await savedAfter(rev0, "move back");
  const b1 = itemById(tl, b.id);
  near(b1.at, endOf(itemById(tl, a.id)), 1e-3, `${b.id} start against ${a.id}'s end`);
  return `${b.id} at ${b1.at.toFixed(3)} s, the cut`;
});

await step("add a dissolve at the cut", async () => {
  const tl0 = (await readEdit()).timeline;
  const b = itemById(tl0, ids.b);
  const bx = await showTime(b, b.at, 0.5);
  const ruler = await box(".edruler");
  // The playhead to the cut (a click on the ruler), then the toolbar's dissolve button.
  await page.mouse.click(bx.x + 1, ruler.y + ruler.height - 6);
  const rev0 = (await readEdit()).revision;
  await page.locator('.edbar button[aria-label^="Add a dissolve"]').click();
  const tl = await savedAfter(rev0, "dissolve");
  const a1 = itemById(tl, ids.a);
  const b1 = itemById(tl, ids.b);
  assert(b1.transition_in?.type === "dissolve", `${b1.id} has no dissolve (${JSON.stringify(b1.transition_in)})`);
  const d = b1.transition_in.duration;
  assert(d > 0, "the dissolve has no length");
  near(endOf(a1) - b1.at, d, 1e-3, "the overlap of the two clips (the dissolve's length)");
  await page.waitForSelector(`[data-trans="${b1.id}"]`, { timeout: 5000 }).catch(() => {
    throw new Error("the dissolve is saved but not drawn on the timeline");
  });
  // The cut in the middle of the tracks, for the screenshot.
  await page.evaluate((id) => {
    const el = document.querySelector(".edscroll");
    const it = document.querySelector(`[data-item="${id}"]`);
    if (!el || !it) return;
    const r = el.getBoundingClientRect();
    el.scrollLeft += it.getBoundingClientRect().left - (r.left + r.width / 2);
  }, b1.id);
  await page.waitForTimeout(150);
  return `${d.toFixed(3)} s dissolve into ${b1.id}`;
});

// An odd frame: a clip that starts on one must show its picture from that frame on (the first-frame bug).
const ODD = 62;
await step(`trim the first clip's head to frame ${ODD}`, async () => {
  const tl0 = (await readEdit()).timeline;
  const fps = tl0.fps || 30;
  const a = itemById(tl0, ids.a);
  assert(a.at < ODD / fps && endOf(a) > ODD / fps, `${a.id} (${a.at.toFixed(2)}-${endOf(a).toFixed(2)} s) does not cover frame ${ODD}`);
  // The playhead to the frame with the keys (Home, Shift+Right a second, Right a frame) ...
  await page.evaluate(() => {
    const el = document.querySelector(".edscroll");
    if (el) el.scrollLeft = 0;
  });
  await page.locator(".edtl").focus();
  await page.keyboard.press("Home");
  const big = Math.round(fps);
  for (let i = 0; i < Math.floor(ODD / big); i++) await page.keyboard.press("Shift+ArrowRight");
  for (let i = 0; i < ODD % big; i++) await page.keyboard.press("ArrowRight");
  const tc = (await page.locator(".edcorner span").innerText()).trim();
  const want = `00:00:${String(Math.floor(ODD / big)).padStart(2, "0")}:${String(ODD % big).padStart(2, "0")}`;
  assert(tc === want, `the playhead is at ${tc}, not ${want}`);
  // ... then the clip's start edge dragged to just past it: snapping lands it on the playhead.
  const p = await pps(a);
  const ax = await box(`[data-item="${a.id}"]`);
  const rev0 = (await readEdit()).revision;
  await drag(ax.x + 2, ax.y + ax.height / 2, ax.x + (ODD / fps - a.at) * p + 3, ax.y + ax.height / 2);
  const tl = await savedAfter(rev0, "head trim");
  const a1 = itemById(tl, a.id);
  near(a1.at, ODD / fps, 1e-3, `${a.id} start (frame ${ODD})`);
  near(a1.in - a.in, (ODD / fps - a.at) * (a.speed || 1), 1e-3, `${a.id} in point (moved with its start)`);
  near(endOf(a1), endOf(a), 1e-3, `${a.id} end (unmoved)`);
  if (a.link) near(itemById(tl, a.link).at, a1.at, 1e-3, `its sound ${a.link}`);
  return `${a.id} starts at ${a1.at.toFixed(4)} s, frame ${Math.round(a1.at * fps)} (playhead ${tc})`;
});

let previewFile = null;
// The stage's least height (app/src/styles/shell.css .col > .stage): with the Assets and Edit docks
// open at the app's first window (1200x660), 0.7.0's trial gave the stage 0 px, so the render played
// with no picture on screen while every check of the video itself passed.
const STAGE_MIN = 160;
await step("Preview: render the edit and play it in the player", async () => {
  const tl = (await readEdit()).timeline;
  const length = Math.max(...tl.tracks.flatMap((t) => t.items.map(endOf)));
  await editAction("Preview", "Preview");
  await page.waitForFunction(() => [...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: 10000 }).catch(() => {});
  await page.waitForFunction(() => ![...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: REAL ? 300000 : 15000 });
  const said = await note();
  assert(!/could not/i.test(said), `the dock says: ${said}`);
  // The dock plays the render as soon as it is ready: the player's video (the one in its stage) playing
  // and moving on. Only that one: another video may be playing on purpose, such as the Recorder's muted
  // camera preview that realtest090 leaves open, and the first playing video in the page was that
  // camera until the player started, then the player: its time "went back" by the camera's age.
  const playing = () => page.evaluate(() => {
    const v = document.querySelector(".stage video");
    if (!v || v.paused || v.readyState < 2) return null;
    // Where it is on screen: the stage's height, the video's box, and what sits at its centre.
    const st = v.closest(".stage")?.getBoundingClientRect();
    const r = v.getBoundingClientRect();
    const hit = r.height ? document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2) : null;
    const what = hit ? `${hit.tagName.toLowerCase()}${typeof hit.className === "string" && hit.className.trim() ? "." + hit.className.trim().split(/\s+/).join(".") : ""}` : "nothing";
    return { t: v.currentTime, d: v.duration, w: v.videoWidth, src: v.currentSrc, stage: st ? Math.round(st.height) : null, box: [Math.round(r.width), Math.round(r.height)], seen: !!hit?.closest(".stage .frame"), what };
  });
  let p0 = null;
  for (let i = 0; i < 40 && !p0; i++) {
    p0 = await playing();
    if (!p0) await page.waitForTimeout(250);
  }
  assert(p0, "no video is playing in the player after the render");
  // A file that was just written loads and seeks to the playhead first; give that up to 3 s,
  // then the picture must keep real-time speed (a stutter fails here, a slow start does not).
  const t0 = Date.now();
  let q = p0;
  while (Date.now() - t0 < 3000) {
    await page.waitForTimeout(100);
    q = await playing();
    if (!q || q.t > p0.t + 0.05) break;
  }
  assert(q && q.t > p0.t + 0.05, `the player did not start moving within 3 s (${p0.t.toFixed(2)} s, then ${q ? q.t.toFixed(2) : "stopped"})`);
  const startMs = Date.now() - t0;
  const w0 = Date.now();
  await page.waitForTimeout(1000);
  const p1 = await playing();
  const wall = (Date.now() - w0) / 1000;
  assert(p1 && p1.t - q.t > 0.8 * wall, `the player is not keeping up (${p1 ? (p1.t - q.t).toFixed(2) : "stopped"} s of video in ${wall.toFixed(2)} s)`);
  assert(p1.w > 0, "the player has no picture");
  // ... and on screen: in the player's stage, the stage at least its least height, the picture not under a dock.
  const win = await page.evaluate(() => `${innerWidth}x${innerHeight}`);
  assert(p1.stage !== null, "the playing video is not in the player's stage");
  assert(p1.stage >= STAGE_MIN - 0.5, `the player's stage is ${p1.stage} px tall in a ${win} window (under its ${STAGE_MIN} px): the render plays with ${p1.stage ? "a strip of" : "no"} picture on screen`);
  assert(p1.seen, `the playing video (${p1.box.join("x")} on screen) is under ${p1.what} at its centre`);
  if (REAL) {
    near(p1.d, length, 0.5, "the playing video's length (the edit's)");
    const dir = path.join(filmPath, "edit", "previews");
    const made = fs.existsSync(dir) ? fs.readdirSync(dir).filter((f) => /^preview-.*\.mp4$/.test(f)) : [];
    assert(made.length, `no preview render in ${dir}`);
    previewFile = made.map((f) => path.join(dir, f)).sort((x, y) => fs.statSync(y).mtimeMs - fs.statSync(x).mtimeMs)[0];
  }
  return `started moving in ${startMs} ms, then ${(p1.t - q.t).toFixed(2)} s of video in ${wall.toFixed(2)} s; at ${p1.t.toFixed(2)} of ${p1.d.toFixed(2)} s (the edit is ${length.toFixed(2)} s), ${p1.w} px wide; on screen ${p1.box.join("x")} in a ${p1.stage} px stage (${win} window)`;
});

await step(`frame ${ODD} of the preview render is not black`, async () => {
  if (!REAL) return realOnly();
  const fps = (await readEdit()).timeline.fps || 30;
  // The edit's frame ODD, counted at the render's own frame rate.
  const rfps = videoFps(FFMPEG, previewFile) ?? fps;
  const k = Math.round((ODD / fps) * rfps);
  const { lit, before } = checkClipStartsAt(FFMPEG, previewFile, k);
  return `${path.basename(previewFile)} at ${rfps} fps: frame ${k} mean level ${lit.toFixed(1)}, frame ${k - 1} (before the clip) ${before.toFixed(1)}`;
});

const exported = {};
await step("export OTIO, FCPXML, Premiere XML and EDL to out/", async () => {
  const written = [];
  for (const [label, ext, looks] of [
    ["OpenTimelineIO", "otio", (s) => s.includes('"OTIO_SCHEMA"')],
    ["FCPXML for Final Cut Pro", "fcpxml", (s) => /<fcpxml\b/.test(s)],
    ["XML for Premiere Pro", "xml", (s) => /<xmeml\b/.test(s)],
    ["EDL (CMX 3600", "edl", (s) => /^TITLE:/m.test(s)],
  ]) {
    // 0.9.0: Export became Send to another editor (Export video is the video file's sheet).
    await editAction("Send to another editor", "Send to another editor…");
    await page.locator(".pop >> text=" + label).first().click();
    await page.waitForFunction((x) => new RegExp(`Exported to .+\\.${x}\\b`).test(document.querySelector(".ednote")?.textContent ?? ""), ext, { timeout: 30000 }).catch(async () => {
      throw new Error(`no "Exported to …${ext}" note; the dock says: ${await note()}`);
    });
    const rel = (await note()).match(new RegExp(`Exported to (.+?\\.${ext})\\.`))?.[1];
    assert(rel && /^out[\\/]/.test(rel), `the ${ext} file is not in out/: ${rel}`);
    if (REAL) {
      const file = path.join(filmPath, rel);
      assert(fs.existsSync(file), `${file} does not exist`);
      const text = fs.readFileSync(file, "utf8");
      assert(looks(text), `${file} is not a ${ext} file`);
      exported[ext] = file;
      written.push(`${rel} (${text.length} bytes)`);
    } else written.push(rel);
  }
  return written.join(", ");
});

await step("the exported files link to the film's own media", async () => {
  if (!REAL) return realOnly();
  return checkExportLinks(exported, CLIPS.map((c) => c.name));
});

await step("open the Transcript dock on a clip", async () => {
  await dock("Transcript", "[data-transcript]");
  // Select the first clip: the dock shows the selected clip's words.
  const ax = await showTime(itemById((await readEdit()).timeline, ids.a));
  await page.mouse.click(ax.x + Math.min(40, ax.width / 3), ax.y + ax.height / 2);
  const tl = (await readEdit()).timeline;
  const source = itemById(tl, ids.a).source;
  // What the dock must show follows from the film's asset index (rw_studio::transcript::words_from_row).
  const index = await invoke("assets_index", { path: filmPath });
  const asset = index.assets.find((x) => x.file === source);
  const status = asset?.transcript?.status ?? null;
  const words = asset?.transcript?.words?.length ?? 0;
  const shows = async (re, why) => {
    await page.waitForFunction((src) => new RegExp(src).test(document.querySelector("[data-transcript]")?.textContent ?? ""), re.source, { timeout: 30000 }).catch(async () => {
      const shown = ((await page.locator("[data-transcript]").textContent()) ?? "").replace(/\s+/g, " ").trim().slice(0, 200);
      throw new Error(`${why}, so the dock should say "${re.source.replace(/\\/g, "")}". It shows: ${shown}`);
    });
  };
  const header = () => page.evaluate(() => document.querySelector('[data-dock="transcript"] .dh .sub')?.textContent?.trim() ?? "");
  if (!asset) {
    // Only in the preview: its mock's new edit uses the chat's shots, which have no words. Selecting
    // one doesn't focus the dock (only assets do), so it follows the playhead instead.
    await shows(/This clip has no words to edit/, `${source} is not one of the film's assets`);
    return `${source} is not an asset, so the dock follows the playhead (${await header()}) and says "This clip has no words to edit"`;
  }
  // An asset clip that is selected is the one the dock shows.
  const name = source.split("/").pop();
  await page.waitForFunction((nm) => (document.querySelector('[data-dock="transcript"] .dh .sub')?.textContent ?? "").includes(nm), name, { timeout: 10000 }).catch(async () => {
    throw new Error(`${ids.a} (${name}) is selected, but the Transcript dock shows "${await header()}"`);
  });
  if (!["ready", "no_speech", "not_applicable"].includes(status)) {
    await shows(/This clip has no transcript yet/, `the index says speech recognition did not finish on ${source} (status ${status})`);
    return `speech recognition did not finish on ${source} (status ${status}): the dock says "This clip has no transcript yet"`;
  }
  if (words) {
    await page.waitForSelector("[data-transcript] .tw", { timeout: 30000 }).catch(() => {
      throw new Error(`the index has ${words} words for ${source}, but the dock shows none`);
    });
    return `${await page.locator("[data-transcript] .tw").count()} words shown for ${source}`;
  }
  await shows(/No speech was heard in this clip\./, `the index has no words for ${source} (status ${status})`);
  return `no words in the index for ${source} (status ${status}): the dock says "No speech was heard in this clip."`;
});

for (const [v, label] of [["library", "Library"], ["socials", "Socials"], ["machines", "Machines"]]) {
  await step(`from ${label}, back to the edit in one click`, async () => {
    await page.locator(`.vsw button[data-view="${v}"]`).click();
    await page.waitForFunction((x) => document.querySelector('.vsw button[aria-selected="true"]')?.getAttribute("data-view") === x, v, { timeout: 5000 });
    await page.screenshot({ path: path.join(SHOTS, `${String(n).padStart(2, "0")}-${v}-before-back.png`) }).catch(() => {});
    const back = page.locator(".wt-back");
    assert(await back.count(), `${label} has no "Back to" the film in the title bar`);
    const text = ((await back.textContent()) ?? "").trim();
    assert(text.includes(FILM), `the title bar says "${text}", not the film's name`);
    await back.click();
    await onEdit(`after one click on "${text}"`);
    return `"${text}"`;
  });
}

await step("from the animation editor, back to the edit with Esc", async () => {
  await menu("View", "Animation and effects editor");
  await page.waitForSelector(".anim", { timeout: 15000 }).catch(() => {
    throw new Error("View > Animation and effects editor did not open it");
  });
  await page.screenshot({ path: path.join(SHOTS, `${String(n).padStart(2, "0")}-animation-editor-open.png`) }).catch(() => {});
  await page.keyboard.press("Escape");
  await onEdit("after Esc");
  return "Esc closed it; Edit is selected and the edit dock shows";
});

/* ------------------------------------------------------------ the render regressions */

const PHONE = { name: "realtest-phone.mp4", seconds: 3 };
await step("a portrait phone clip (stored landscape, display rotation 90) previews upright", async () => {
  PHONE.file = path.join(SHOTS, "clips", PHONE.name);
  const made = makePhoneClip(FFMPEG, PHONE.file, { seconds: PHONE.seconds });
  if ((await view()) !== "studio") await page.locator('.vsw button[data-view="studio"]').click();
  await dock("Assets", "[data-asset-bin]");
  await dropOnBin([PHONE]);
  // A new edit from the film's assets: the two clips and the phone clip, in a landscape edit.
  await dock("Edit timeline", ".edtl, .edempty");
  const before = (await readEdit()).revision;
  await editAction("New", "New edit…");
  await page.locator(".pop >> text=From the film's assets").first().click();
  {
    // 0.9.2: with an edit already there, Reelwright asks before it replaces it.
    const replaceOk = page.locator(".dlg button", { hasText: "Replace the edit" });
    if (await replaceOk.waitFor({ timeout: 700 }).then(() => true, () => false)) await replaceOk.click();
  }
  const tl = await savedAfter(before, "new edit with the phone clip");
  // The preview's mock makes its new edit from its own shots, so only the app's edit has the clip.
  if (!REAL) return (await previewRender(), realOnly());
  const clip = tl.tracks.filter((t) => t.kind === "video").flatMap((t) => t.items).find((i) => i.kind === "clip" && (i.source ?? "").endsWith(PHONE.name));
  assert(clip, `the new edit has no clip of ${PHONE.name}`);
  assert(tl.width > tl.height, `the edit is ${tl.width}x${tl.height}; an upright portrait clip is only pillarboxed in a landscape edit`);
  const file = await previewRender();
  // The preview's frame in the middle of the phone clip, counted at the render's own rate.
  const rfps = videoFps(FFMPEG, file) ?? tl.fps;
  const k = Math.round((clip.at + dur(clip) / 2) * rfps);
  const png = saveFrame(file, k, path.join(SHOTS, `${String(n).padStart(2, "0")}-phone-preview-frame-${k}.png`));
  const where = `${PHONE.name} (stored ${made.stored}, display rotation ${made.rotation}) at ${clip.at.toFixed(2)}-${endOf(clip).toFixed(2)} s of a ${tl.width}x${tl.height} edit; ${path.basename(file)} frame ${k}${png ? ` (saved as ${path.basename(png)})` : ""}`;
  let r;
  try {
    r = checkUprightPortrait(FFMPEG, file, k);
  } catch (e) {
    throw new Error(`${e.message}. ${where}`);
  }
  return `${where}: black bars [${r.left}] and [${r.right}], red [${r.top}] above blue [${r.bottom}]`;
});

const LONG = { clips: 120, frames: 6, fps: 30, width: 1920, height: 1080, ceiling: 3 * 2 ** 30 };
/** The edit the chat would write: LONG.clips clips of LONG.frames frames, each with its linked sound, cut in turn from the two clips. */
function longEdit(base) {
  const { fps, frames: f } = LONG;
  const vs = [];
  const as = [];
  for (let k = 0; k < LONG.clips; k++) {
    const c = CLIPS[k % CLIPS.length];
    const room = c.seconds * fps - f - 2; // the frames a cut can start on
    const first = (k * 7 * f) % room;
    const cut = { kind: "clip", source: c.asset.file, in: first / fps, out: (first + f) / fps, at: (k * f) / fps, speed: 1 };
    vs.push({ id: `long-v${k}`, ...cut, link: `long-a${k}` });
    as.push({ id: `long-a${k}`, ...cut, link: `long-v${k}` });
  }
  const v = base.tracks.find((t) => t.kind === "video");
  const a = base.tracks.find((t) => t.kind === "audio");
  return { ...base, fps, width: LONG.width, height: LONG.height, markers: [], tracks: [{ ...v, muted: false, locked: false, items: vs }, { ...a, muted: false, locked: false, items: as }] };
}
await step(`a ${LONG.clips}-clip edit written by the chat renders at 1080p with ffmpeg under ${gb(LONG.ceiling)}, every frame there`, async () => {
  if (!REAL) return new Skipped("writes the film's edit file and watches the app's ffmpeg, so it runs only on the installed app");
  const root = appPid();
  const doc = await readEdit();
  const tl = longEdit(doc.timeline);
  const frames = Math.round(Math.max(...tl.tracks.flatMap((t) => t.items.map(endOf))) * LONG.fps);
  // Written from outside, as the film's chat writes it (a whole new file in place).
  const file = path.join(filmPath, "edit", "timeline.json");
  fs.writeFileSync(`${file}.realtest`, JSON.stringify(tl, null, 2));
  fs.renameSync(`${file}.realtest`, file);
  // The app's watcher looks twice a second; the dock reloads with the new edit.
  const t0 = Date.now();
  let loaded = null;
  while (Date.now() - t0 < 15000 && !loaded) {
    const d = await invoke("timeline_get", { path: filmPath });
    if (d?.revision !== doc.revision && d?.timeline?.tracks?.some((t) => t.items.some((i) => i.id === `long-v${LONG.clips - 1}`))) loaded = d.timeline;
    else await page.waitForTimeout(250);
  }
  assert(loaded, "the engine does not have the written edit after 15 s");
  // Its first shots, at the start of the tracks (only what is on screen is drawn).
  await page.evaluate(() => {
    const s = document.querySelector(".edscroll");
    if (s) s.scrollLeft = 0;
  });
  await page.waitForSelector('[data-item^="long-"]', { timeout: 15000 }).catch(() => {
    throw new Error("the Edit dock did not reload the edit the chat wrote");
  });
  // Export video > H.264 at the edit's 1920x1080, with every ffmpeg under the app watched. (0.9.0: the
  // Render menu became Export video, a sheet: the format, then Start.)
  const watch = watchMemory({ root, name: "ffmpeg", everyMs: 250 });
  let mem = null;
  let seconds = 0;
  let said = "";
  try {
    await watch.ready;
    const r0 = Date.now();
    await editAction("Export video", "Export video…");
    await page.locator(".dlg [data-export-form]").waitFor({ timeout: 10000 });
    await page.locator('.dlg [data-format="h264"]').click();
    await page.locator(".dlg [data-export-start]").click();
    await page.waitForFunction((ended) => new RegExp(ended, "i").test(document.querySelector(".ednote")?.textContent ?? ""), EXPORT_ENDED, { timeout: 1800000, polling: 500 });
    seconds = (Date.now() - r0) / 1000;
    said = await note();
  } finally {
    mem = await watch.stop();
  }
  const rel = exportedVideo(said);
  assert(rel, `the render did not finish: ${said}`);
  const out = path.join(filmPath, rel);
  const top = Object.entries(mem.by).sort((x, y) => y[1] - x[1]).slice(0, 3).map(([pid, b]) => `${pid} ${gb(b)}`).join(", ");
  const problems = [];
  let memNote = "";
  try {
    memNote = checkPeakMemory(mem, LONG.ceiling);
  } catch (e) {
    problems.push(e.message);
  }
  let got = null;
  try {
    got = checkFrameCount(FFMPEG, out, frames);
  } catch (e) {
    problems.push(e.message);
  }
  const report = `${LONG.clips} clips of ${LONG.frames} frames with their sound, ${LONG.width}x${LONG.height} at ${LONG.fps} fps (${frames} frames): rendered to ${rel} in ${seconds.toFixed(1)} s; ffmpeg peak ${gb(mem.peak)} (by process: ${top || "none"}); ${got ?? "see above"} frames`;
  assert(!problems.length, `${problems.join("; ")}. ${report}`);
  return `${memNote}; ${report}`;
});

await step("no script errors in the app during the run", async () => {
  assert(!pageErrors.length, `${pageErrors.length} error(s): ${pageErrors.slice(0, 3).join(" | ")}`);
  return "";
});

summary("passed");
const ran = results.filter((r) => r.result === "pass").length;
const skipped = results.filter((r) => r.result === "skipped").length;
console.log(`\nALL ${ran} STEPS PASSED${skipped ? ` (${skipped} skipped)` : ""}. The film ${FILM} is in the Library${filmPath ? ` (${filmPath})` : ""}; screenshots and realtest070.json in ${SHOTS}`);
await finish(0);
