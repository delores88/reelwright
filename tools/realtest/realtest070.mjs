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
// Just make the folder ("realtest-070-<time>"); drop the clips on the Assets dock; a new edit from
// the film's assets; move a clip, trim a clip, close the gap and add a dissolve at the cut; trim the
// first clip's head to frame 62 (an odd frame); Preview, check the player plays the render, and that
// the render's frame 62 shows the clip while frame 61 is still black; export OTIO, FCPXML, Premiere
// XML and EDL, check the files in out/ and that their media links name files that exist, with no
// \\?\ prefix (checks.mjs, tried on good and broken files by checks.test.mjs); open the Transcript
// dock (the clip's words, or the empty state that matches the film's asset index: "No speech was
// heard in this clip." for these tone-only clips); from Library, Socials and Machines get back to the
// edit in one click, and from the animation editor with Esc. A screenshot of every step goes to the
// folder, with realtest070.json. The film stays in the Library to look at; delete it there afterwards.
//
// Options (each also as an environment variable):
//   --ffmpeg <path>   RW_FFMPEG     ffmpeg for the clips and the frame check (default: ffmpeg on PATH)
//   --cdp <url>       RW_CDP        the app's DevTools address (default http://127.0.0.1:9333)
//   --preview <url>                 dry run against the browser preview (the vite dev server) in
//                                   headless Edge instead; the engine is the preview's mock, so
//                                   the checks on the film's files are skipped
//   --skip <step>                   skip a step by its number or a word of its name; repeatable
//   RW_PLAYWRIGHT                   a node_modules folder that holds playwright
//   RW_BROWSER                      the browser channel for --preview (default msedge)
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { checkClipStartsAt, checkExportLinks, videoFps } from "./checks.mjs";

/* ------------------------------------------------------------ arguments */

function usage(problem) {
  console.error(`realtest070: ${problem}\nUsage: node tools/realtest/realtest070.mjs <screenshots folder> [--ffmpeg <path>] [--cdp <url>] [--preview <url>] [--skip <step>]...`);
  process.exit(2);
}
const flags = { skip: [] };
const rest = [];
for (let i = 2; i < process.argv.length; i++) {
  const a = process.argv[i];
  if (["--ffmpeg", "--cdp", "--preview", "--skip"].includes(a)) {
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
  if (flags.skip.some((s) => s === String(n) || name.toLowerCase().includes(s))) {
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
  await menu("Docks", label);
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
    const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
    await ctx.addInitScript(() => {
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: "light", view: "library", mode: "auto", onboarded: true }));
    });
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
  return page.url();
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

await step("New film > Just make the folder", async () => {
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
  if (REAL) assert(fs.existsSync(filmPath), `the film's folder is not on disk: ${filmPath}`);
  await page.waitForFunction((name) => document.querySelector(".mb")?.textContent?.includes(name), FILM, { timeout: 10000 }).catch(() => {
    throw new Error("the title bar does not show the new film");
  });
  return filmPath;
});

await step("drop the two clips on the Assets dock", async () => {
  if ((await view()) !== "studio") await page.locator('.vsw button[data-view="studio"]').click();
  await dock("Assets", "[data-asset-bin]");
  const files = CLIPS.map((c) => ({ name: c.name, b64: fs.readFileSync(c.file).toString("base64") }));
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
      CLIPS.map((c) => c.name),
      { timeout: REAL ? 180000 : 10000 },
    )
    .catch(async () => {
      const err = await page.locator("[data-asset-error]").first().textContent().catch(() => null);
      throw new Error(`the bin does not list both clips${err ? `: ${err.trim()}` : ""}`);
    });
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
    await page.locator(".edhb button", { hasText: "New" }).click();
    await page.locator(".pop >> text=From the film's assets").first().click();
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
/** Pixels per second on screen, from a clip's drawn width. */
async function pps(item) {
  const bx = await box(`[data-item="${item.id}"]`);
  return bx.width / dur(item);
}
/** Zooms in with the toolbar until a second is at least `min` px wide, so a 1 s drag is a clear drag; then shows the clip. */
async function zoomFor(item, min = 40) {
  for (let i = 0; i < 12 && (await pps(item)) < min; i++) {
    await page.locator('.edbar button[aria-label^="Zoom in"]').click();
    await page.waitForTimeout(80);
  }
  const p = await pps(item);
  assert(p >= min, `zoomed in as far as the toolbar goes, and 1 s is still ${p.toFixed(1)} px`);
  await page.locator(`[data-item="${item.id}"]`).scrollIntoViewIfNeeded();
  return p;
}

let ids = null;
await step("move a clip 1 s later", async () => {
  const { a, b } = firstTwo(edit0);
  ids = { a: a.id, b: b.id };
  const p = await zoomFor(b);
  const bx = await box(`[data-item="${b.id}"]`);
  const rev0 = (await readEdit()).revision;
  await drag(bx.x + bx.width / 2, bx.y + bx.height / 2, bx.x + bx.width / 2 + p, bx.y + bx.height / 2);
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
  await page.locator(`[data-item="${a.id}"]`).scrollIntoViewIfNeeded();
  const p = await pps(a);
  const ax = await box(`[data-item="${a.id}"]`);
  const rev0 = (await readEdit()).revision;
  await drag(ax.x + ax.width - 2, ax.y + ax.height / 2, ax.x + ax.width - 2 - p, ax.y + ax.height / 2);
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
  await page.locator(`[data-item="${b.id}"]`).scrollIntoViewIfNeeded();
  const p = await pps(b);
  const bx = await box(`[data-item="${b.id}"]`);
  const rev0 = (await readEdit()).revision;
  // Dropped 3 px after the other clip's end: snapping puts it on the cut.
  const dx = (endOf(a) - b.at) * p + 3;
  await drag(bx.x + bx.width / 2, bx.y + bx.height / 2, bx.x + bx.width / 2 + dx, bx.y + bx.height / 2);
  const tl = await savedAfter(rev0, "move back");
  const b1 = itemById(tl, b.id);
  near(b1.at, endOf(itemById(tl, a.id)), 1e-3, `${b.id} start against ${a.id}'s end`);
  return `${b.id} at ${b1.at.toFixed(3)} s, the cut`;
});

await step("add a dissolve at the cut", async () => {
  const tl0 = (await readEdit()).timeline;
  const b = itemById(tl0, ids.b);
  const bx = await box(`[data-item="${b.id}"]`);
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
await step("Preview: render the edit and play it in the player", async () => {
  const tl = (await readEdit()).timeline;
  const length = Math.max(...tl.tracks.flatMap((t) => t.items.map(endOf)));
  await page.locator(".edhb button", { hasText: "Preview" }).first().click();
  await page.waitForFunction(() => [...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: 10000 }).catch(() => {});
  await page.waitForFunction(() => ![...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: REAL ? 300000 : 15000 });
  const said = await note();
  assert(!/could not/i.test(said), `the dock says: ${said}`);
  // The dock plays the render as soon as it is ready: a video that is playing and moving on.
  const playing = () => page.evaluate(() => {
    const v = [...document.querySelectorAll("video")].find((x) => !x.paused && x.readyState >= 2);
    return v ? { t: v.currentTime, d: v.duration, w: v.videoWidth, src: v.currentSrc } : null;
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
  if (REAL) {
    near(p1.d, length, 0.5, "the playing video's length (the edit's)");
    const dir = path.join(filmPath, "edit", "previews");
    const made = fs.existsSync(dir) ? fs.readdirSync(dir).filter((f) => /^preview-.*\.mp4$/.test(f)) : [];
    assert(made.length, `no preview render in ${dir}`);
    previewFile = made.map((f) => path.join(dir, f)).sort((x, y) => fs.statSync(y).mtimeMs - fs.statSync(x).mtimeMs)[0];
  }
  return `started moving in ${startMs} ms, then ${(p1.t - q.t).toFixed(2)} s of video in ${wall.toFixed(2)} s; at ${p1.t.toFixed(2)} of ${p1.d.toFixed(2)} s (the edit is ${length.toFixed(2)} s), ${p1.w} px wide`;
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
    await page.locator(".edhb button", { hasText: "Export" }).click();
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
  const ax = await box(`[data-item="${ids.a}"]`);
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

await step("no script errors in the app during the run", async () => {
  assert(!pageErrors.length, `${pageErrors.length} error(s): ${pageErrors.slice(0, 3).join(" | ")}`);
  return "";
});

summary("passed");
const ran = results.filter((r) => r.result === "pass").length;
const skipped = results.filter((r) => r.result === "skipped").length;
console.log(`\nALL ${ran} STEPS PASSED${skipped ? ` (${skipped} skipped)` : ""}. The film ${FILM} is in the Library${filmPath ? ` (${filmPath})` : ""}; screenshots and realtest070.json in ${SHOTS}`);
await finish(0);
