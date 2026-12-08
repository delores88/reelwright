// Real-app check for Reelwright 0.8.0's Look, Fix and Mixer tools. It drives the INSTALLED app
// through WebView2's DevTools port with Playwright, clicking, dragging, choosing and pressing keys
// the way a person does, and checks the files the app saves with ffmpeg (checks080.mjs, tried on
// good and bad files by checks080.test.mjs). It stops at the first failure and prints that step.
//
// Start the app with its DevTools port open (PowerShell):
//   $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333"
//   Start-Process "$env:LOCALAPPDATA\Reelwright\reelwright.exe"
// then, from the repository:
//   node tools/realtest/realtest080.mjs <screenshots folder> --ffmpeg <ffmpeg.exe>
//
// The steps: make the test media with ffmpeg (a moving test picture with a 440 Hz tone, a shaky
// clip of a still scene, a quiet speech-like clip, a 523 Hz music WAV and a .cube LUT that swaps red
// and blue); New film > Just make the folder ("realtest-080-<time>"); drop them all on the Assets
// dock; then, each on the clip it needs, picked in the Scenes dock and saved with "Save as a new
// version":
//   - drag the Highlights color wheel towards blue: the saved file's pixels change, bluer;
//   - the Scopes group shows three pictures (waveform, vectorscope, histogram);
//   - pick the dropped LUT: the saved file is the original with red and blue swapped;
//   - Stabilize 100% on the shaky clip: the saved file moves less from frame to frame;
//   - Speed 2x: the saved file is half as long and its tone is still 440 Hz;
//   - Voice in the Audio mixer sets its values; saved, the sound is at -16 LUFS;
// then import an edit whose tracks are named Dialogue and Music (an OTIO file the script writes in
// the film's folder, picked from the Edit dock's Import menu), and export its stems from the Audio
// mixer: out/stems/dialogue.wav carries the talk clip's 300 Hz, music.wav the 523 Hz, each the
// edit's length. A screenshot of every step goes to the folder, with realtest080.json. The film
// stays in the Library to look at; delete it there afterwards.
//
// Options (each also as an environment variable):
//   --ffmpeg <path>   RW_FFMPEG     ffmpeg for the media and the checks (default: ffmpeg on PATH)
//   --cdp <url>       RW_CDP        the app's DevTools address (default http://127.0.0.1:9333)
//   --preview <url>                 dry run against the browser preview (the vite dev server, with
//                                   ?clip=1&chats=1) in headless Edge. The preview has no engine:
//                                   it plays its own clip on its sample film and saves nothing, so
//                                   the steps check the controls and what Save sends the engine,
//                                   and a step whose name promises a check on a saved file says
//                                   CTRL (controls only) instead of PASS
//   --skip <step>                   skip a step by its number or a word of its name; repeatable
//   RW_PLAYWRIGHT                   a node_modules folder that holds playwright
//   RW_BROWSER                      the browser channel for --preview (default msedge)
import { createRequire } from "node:module";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import * as chk from "./checks080.mjs";

/* ------------------------------------------------------------ arguments */

function usage(problem) {
  console.error(`realtest080: ${problem}\nUsage: node tools/realtest/realtest080.mjs <screenshots folder> [--ffmpeg <path>] [--cdp <url>] [--preview <url>] [--skip <step>]...`);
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
const FILM = `realtest-080-${stamp}`;
const LOOK_HZ = 440;
const TALK_HZ = 300;
const MUSIC_HZ = 523;
const EDIT_SECONDS = 6;
const MEDIA = {
  look: { name: "rt080-look.mp4", type: "video/mp4", make: (f) => chk.makeLookClip(FFMPEG, f, 4, LOOK_HZ) },
  shaky: { name: "rt080-shaky.mp4", type: "video/mp4", make: (f) => chk.makeShakyClip(FFMPEG, f, 4) },
  talk: { name: "rt080-talk.mp4", type: "video/mp4", make: (f) => chk.makeTalkClip(FFMPEG, f, EDIT_SECONDS) },
  music: { name: "rt080-music.wav", type: "audio/wav", make: (f) => chk.makeMusicWav(FFMPEG, f, EDIT_SECONDS, MUSIC_HZ) },
  lut: { name: "rt080-swap-rb.cube", type: "application/octet-stream", make: (f) => chk.writeSwapCube(f) },
};
const results = [];
const pageErrors = [];
const notes = [];
let browser = null;
let page = null;
let n = 0;

function summary(outcome) {
  const doc = { outcome, mode: REAL ? `installed app over ${CDP}` : `preview at ${PREVIEW}`, film: FILM, filmPath, steps: results, notes, pageErrors };
  fs.writeFileSync(path.join(SHOTS, "realtest080.json"), JSON.stringify(doc, null, 2));
}
async function finish(code) {
  // A browser launched for --preview is closed; the installed app is only disconnected from.
  if (PREVIEW && browser) await browser.close().catch(() => {});
  process.exit(code);
}
/** A step's answer when it can't run here: the preview has no engine, or this build lacks the feature. */
class Skipped {
  constructor(why) {
    this.why = why;
  }
}
/**
 * A dry run's pass on the controls alone: the step drove them and checked what they show and what
 * Save sent, but the preview saves no file, so the check its name promises did not run.
 */
class ControlsOnly {
  constructor(note) {
    this.note = note;
  }
}
const controlsOnly = (note) => new ControlsOnly(note);
/** Something the app did that a person would notice, though the step still passed. */
function notice(text) {
  notes.push({ step: n, text });
  console.log(`NOTE ${String(n).padStart(2, "0")} ${text}`);
}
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
    if (note instanceof ControlsOnly) {
      results.push({ step: n, name, result: "controls only", ms: Date.now() - t0, note: note.note });
      console.log(`CTRL ${id} ${name}: ${note.note} [controls only: the preview saves no file, so this step's file check did not run]`);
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

let filmPath = null;
/** The engine's own commands (the preview's mock answers the same ones). Used to read, never to act. */
const invoke = (cmd, args = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
/**
 * Keeps a copy of what the app sends the engine to save a version or the stems, so a step can say
 * what Save asked for. It only listens: every call goes on to the engine unchanged.
 */
const listen = () =>
  page.evaluate(() => {
    const t = window.__TAURI_INTERNALS__;
    if (!t) return false;
    if (window.__rwSent) return true;
    window.__rwSent = [];
    const inner = t.invoke;
    const heard = function (cmd, args, opts) {
      if (cmd === "harness_finish" || cmd === "film_stems") window.__rwSent.push({ cmd, args: JSON.parse(JSON.stringify(args ?? null)) });
      return inner.call(this, cmd, args, opts);
    };
    try {
      t.invoke = heard;
    } catch {
      // read-only here: steps go without it
    }
    return t.invoke === heard;
  });
let listening = false;
const lastSent = (cmd) => page.evaluate((c) => (window.__rwSent ?? []).filter((s) => s.cmd === c).pop() ?? null, cmd);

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
async function menuHas(name, item) {
  await page.locator(`button[data-menu="${name}"]`).click();
  const has = (await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: item }).count()) > 0;
  await page.keyboard.press("Escape");
  return has;
}
/** Opens a dock from the Docks menu unless it is already showing (the menu item toggles it). */
async function dock(label, shown) {
  if (await page.locator(shown).count()) return;
  await menu("Docks", label);
  await page.waitForSelector(shown, { timeout: 10000 });
}
/** The studio view: 0.7.0's switcher if this build has it, else Ctrl+1. */
async function toStudio() {
  const sw = page.locator('.vsw button[data-view="studio"]');
  if (await sw.count()) {
    if ((await sw.getAttribute("aria-selected")) !== "true") await sw.click();
  } else await page.keyboard.press("Control+1");
}
const LOOK = '[data-dock="look"]';
const MIXER = '[data-dock="mixer"]';
/** A Look or Fix group, opened (clicking an open group's title would close it). */
async function group(id) {
  const d = page.locator(`[data-group="${id}"]`).first();
  await d.waitFor({ timeout: 10000 });
  if (!(await d.evaluate((el) => el.open))) await d.locator("> summary").click();
  return d;
}
/** The file a dropped medium became in the film (its asset index entry). */
const inFilm = (key) => path.join(filmPath, MEDIA[key].asset.file);
/** The player's video, ready to show. */
const playerReady = () =>
  page.waitForFunction(() => {
    const v = document.querySelector(".stage video, video");
    return !!v && v.readyState >= 2 && v.videoWidth > 0;
  }, null, { timeout: 30000 });
/** Presses the Assets dock's refresh ("Look at the assets folder again"). */
async function refreshAssets() {
  await dock("Assets", "[data-asset-bin]");
  await page.locator('button[title="Look at the assets folder again"]').first().click();
}

/**
 * Puts one of the dropped clips in the player from the Scenes dock (its work files), as a person
 * does. The preview has no engine to play the film's files: there its own clip stays in the player.
 */
async function play(key) {
  if (!REAL) {
    await playerReady();
    return;
  }
  const rel = MEDIA[key].asset.file;
  await dock("Scenes", '[data-dock="scenes"]');
  const row = () => page.locator(`[data-dock="scenes"] .sclip[title^="${rel} "]`).first();
  let refreshed = false;
  for (let deadline = Date.now() + 8000; !(await row().count()); ) {
    const work = page.locator('[data-dock="scenes"] .sclip.work');
    if ((await work.count()) && /Work files/.test((await work.textContent()) ?? "")) {
      await work.click();
      continue;
    }
    if (Date.now() > deadline) {
      assert(!refreshed, `${rel} is not in the Scenes dock, even after the Assets dock's refresh`);
      refreshed = true;
      notice(`${rel} showed in the Scenes dock only after the Assets dock's refresh button`);
      await refreshAssets();
      await dock("Scenes", '[data-dock="scenes"]');
      deadline = Date.now() + 8000;
    }
    await page.waitForTimeout(300);
  }
  await row().click();
  await page.waitForFunction((r) => !!document.querySelector(`[data-dock="scenes"] .sclip.on[title^="${r} "]`), rel, { timeout: 10000 });
  await playerReady();
}

/**
 * "Save as a new version" in a dock; waits for the note under it. On the installed app, returns
 * the saved file; in the preview, what Save sent the engine and what the dock said.
 */
async function save(dockSel, what) {
  const btn = page.locator(`${dockSel} .fsave`);
  await btn.waitFor({ timeout: 10000 });
  assert(await btn.isEnabled(), `${what}: "Save as a new version" is greyed out, so the app sees no change`);
  await btn.click();
  await page.waitForFunction(
    (sel) => {
      const b = document.querySelector(`${sel} .fsave`);
      return !!b && !/Saving/.test(b.textContent ?? "") && !!document.querySelector(`${sel} .fbar .fnote2`);
    },
    dockSel,
    { timeout: REAL ? 600000 : 20000 },
  );
  const said = ((await page.locator(`${dockSel} .fbar .fnote2`).first().textContent()) ?? "").trim();
  const sent = listening ? await lastSent("harness_finish") : null;
  if (!REAL) return { said, edits: sent?.args?.edits ?? null };
  const rel = said.match(/^Saved as (.+?)(?:, an? [^.]+)?\. The original is untouched/)?.[1];
  assert(rel, `${what}: the dock says "${said}"`);
  const file = path.join(filmPath, rel);
  assert(fs.existsSync(file), `${what}: ${file} is not on disk`);
  return { said, rel, file, edits: sent?.args?.edits ?? null };
}
/** What Save sent, checked when the step could hear it. */
function sentHas(saved, what, ok) {
  if (!saved.edits) return listening ? `${what}: Save sent the engine nothing it could hear` : "";
  assert(ok(saved.edits), `${what}: Save sent ${JSON.stringify(saved.edits).slice(0, 300)}`);
  return "";
}
const previewSave = (saved) => `the preview has no engine to save with (its dock says "${saved.said}")`;

/* ------------------------------------------------------------ the run */

console.log(`realtest080: ${REAL ? `the installed app at ${CDP}` : `the preview at ${PREVIEW} (dry run)`}; screenshots in ${SHOTS}`);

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
    // No saved view: the preview opens its sample film, which ?clip=1 gives a clip and a LUT.
    await ctx.addInitScript(() => localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: "light", onboarded: true })));
    page = await ctx.newPage();
    await page.goto(PREVIEW);
  }
  page.on("pageerror", (e) => pageErrors.push(String(e?.message ?? e)));
  await page.waitForSelector("[data-menu], [data-screen=setup]", { timeout: 30000 });
  assert(!(await page.locator("[data-screen=setup]").count()), "the app is showing its setup screen; finish setup in the app first");
  // A dialog left open (What's new, a question) would take the clicks.
  for (let i = 0; i < 3 && (await page.locator(".dlg").count()); i++) await page.keyboard.press("Escape");
  listening = await listen();
  return `${page.url()}; ${listening ? "hearing what Save sends the engine" : "can't hear what Save sends (the steps check the files only)"}`;
});

await step("make the test media with ffmpeg", async () => {
  const dir = path.join(SHOTS, "media");
  fs.mkdirSync(dir, { recursive: true });
  for (const m of Object.values(MEDIA)) {
    m.file = path.join(dir, m.name);
    try {
      m.make(m.file);
    } catch (e) {
      throw new Error(`ffmpeg (${FFMPEG}) could not make ${m.name}: ${String(e?.stderr ?? e?.message ?? e).trim().split("\n")[0]}. Pass --ffmpeg or set RW_FFMPEG.`);
    }
    m.bytes = fs.statSync(m.file).size;
  }
  const motion = chk.motion(chk.greyFrames(FFMPEG, MEDIA.shaky.file));
  assert(motion >= 4, `the shaky clip hardly moves (${motion.toFixed(2)})`);
  return Object.values(MEDIA).map((m) => `${m.name} ${(m.bytes / 1024).toFixed(0)} KB`).join("; ") + `; the shaky clip's frame-to-frame motion is ${motion.toFixed(2)}`;
});

await step("New film > Just make the folder", async () => {
  if (!REAL) {
    return new Skipped("the preview's clip and LUT come with the sample film it opens, so the dry run stays on that film");
  }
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
  await page.waitForFunction((name) => document.querySelector(".mb")?.textContent?.includes(name), FILM, { timeout: 10000 }).catch(() => {
    throw new Error("the title bar does not show the new film");
  });
  return filmPath;
});

await step("drop the clips, the music and the .cube LUT on the Assets dock", async () => {
  await toStudio();
  await dock("Assets", "[data-asset-bin]");
  const files = Object.values(MEDIA).map((m) => ({ name: m.name, type: m.type, b64: fs.readFileSync(m.file).toString("base64") }));
  // A real HTML drop event on the bin, carrying the files' bytes, as a drag from Explorer does.
  const dt = await page.evaluateHandle((list) => {
    const t = new DataTransfer();
    for (const f of list) {
      const bin = atob(f.b64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      t.items.add(new File([bytes], f.name, { type: f.type }));
    }
    return t;
  }, files);
  const bin = page.locator("[data-asset-bin]");
  await bin.dispatchEvent("dragover", { dataTransfer: dt });
  await bin.dispatchEvent("drop", { dataTransfer: dt });
  const names = Object.values(MEDIA).map((m) => m.name);
  // The real app probes each file, makes its poster and listens for speech: allow a while.
  await page
    .waitForFunction((list) => list.every((nm) => [...document.querySelectorAll("[data-asset-bin] [data-asset]")].some((r) => r.getAttribute("data-asset").endsWith(nm))), names, { timeout: REAL ? 240000 : 10000 })
    .catch(async () => {
      const listed = await page.locator("[data-asset-bin] [data-asset]").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-asset")));
      const err = await page.locator("[data-asset-error]").first().textContent().catch(() => null);
      throw new Error(`the bin lists ${listed.join(", ") || "nothing"}, not all of ${names.join(", ")}${err ? `: ${err.trim()}` : ""}`);
    });
  if (!REAL) return controlsOnly("the bin lists all five (the preview's mock engine; no asset index or files to check)");
  const index = await invoke("assets_index", { path: filmPath });
  for (const m of Object.values(MEDIA)) {
    m.asset = index.assets.find((a) => a.file.endsWith(m.name));
    assert(m.asset, `the film's asset index has no ${m.name}`);
    assert(fs.existsSync(path.join(filmPath, m.asset.file)), `${m.asset.file} is not in the film's folder`);
  }
  return Object.values(MEDIA).map((m) => `${m.asset.file} (${m.asset.kind})`).join(", ");
});

await step("drag the Highlights color wheel towards blue and save: the saved file's pixels change", async () => {
  await play("look");
  await dock("Look", `${LOOK} [data-pro-look]`);
  await group("wheels");
  const pad = page.locator(`${LOOK} [aria-label="Highlights color"]`);
  await pad.scrollIntoViewIfNeeded();
  const b = await pad.boundingBox();
  assert(b, "the Highlights wheel is not on screen");
  // From the middle out to the wheel's edge at 240 degrees, where its B is.
  const [cx, cy, r] = [b.x + b.width / 2, b.y + b.height / 2, b.width / 2];
  await page.mouse.move(cx, cy);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(cx + ((-0.5 * r * 0.95) * i) / 12, cy + ((0.866 * r * 0.95) * i) / 12);
  await page.mouse.up();
  const amount = await pad.getAttribute("aria-valuetext");
  assert(amount && parseInt(amount, 10) >= 50, `after the drag the wheel says ${amount}, not pushed`);
  const filter = await page.evaluate(() => document.querySelector(".stage video, video")?.style.filter ?? "");
  assert(/rw-grade/.test(filter), `the player does not preview the grade (its filter is "${filter}")`);
  const saved = await save(LOOK, "the graded clip");
  sentHas(saved, "the Highlights wheel", (e) => e.color?.gain?.b > e.color?.gain?.r);
  const sent = saved.edits ? `; Save sent gain ${JSON.stringify(saved.edits.color.gain)}` : "";
  if (!REAL) return controlsOnly(`the wheel says ${amount}, the player previews it${sent}; ${previewSave(saved)}`);
  const g = chk.checkGraded(FFMPEG, inFilm("look"), saved.file);
  return `the wheel says ${amount}${sent}; ${saved.rel}: frame 60 is ${g.diff.toFixed(1)} of 255 from the original on average, blue minus red up ${g.blue.toFixed(1)}`;
});

await step("the Scopes group shows three pictures", async () => {
  await dock("Look", `${LOOK} [data-pro-look]`);
  const d = page.locator(`${LOOK} [data-group="scopes"]`);
  if (!(await d.evaluate((el) => el.open))) await d.locator("> summary").click();
  // The scopes are read once the playhead has stayed put for a moment.
  await page
    .waitForFunction((sel) => {
      const imgs = [...document.querySelectorAll(`${sel} [data-group="scopes"] .pp-scopes img`)];
      return imgs.length === 3 && imgs.every((i) => i.complete && i.naturalWidth > 0);
    }, LOOK, { timeout: 60000 })
    .catch(async () => {
      const said = await d.locator(".fnote2, .pp-note").allTextContents();
      throw new Error(`no three scope pictures within 60 s; the group says: ${said.join(" ").trim() || "nothing"}`);
    });
  const pics = await d.locator(".pp-scopes figure").evaluateAll((figs) =>
    figs.map((f) => {
      const img = f.querySelector("img");
      const c = document.createElement("canvas");
      [c.width, c.height] = [img.naturalWidth, img.naturalHeight];
      let lit = null;
      try {
        const ctx = c.getContext("2d");
        ctx.drawImage(img, 0, 0);
        const px = ctx.getImageData(0, 0, c.width, c.height).data;
        lit = 0;
        for (let i = 0; i < px.length; i += 4) if (px[i] + px[i + 1] + px[i + 2] > 60) lit++;
        lit /= px.length / 4;
      } catch {
        // a picture the page may not read back: its size is still checked
      }
      return { name: f.querySelector("figcaption")?.textContent?.trim(), w: img.naturalWidth, h: img.naturalHeight, src: [...img.src].reduce((h, ch) => (h * 31 + ch.charCodeAt(0)) >>> 0, 7), lit };
    }),
  );
  assert(pics.map((p) => p.name).join(",") === "Waveform,Vectorscope,Histogram", `the scopes are ${pics.map((p) => p.name).join(", ")}`);
  assert(new Set(pics.map((p) => p.src)).size === 3, "two of the three scopes are the same picture");
  for (const p of pics) assert(p.lit === null || (p.lit > 0.002 && p.lit < 0.98), `the ${p.name} is ${p.lit < 0.5 ? "blank" : "all lit"} (${(p.lit * 100).toFixed(1)}% of it lit)`);
  const said = pics.map((p) => `${p.name} ${p.w}x${p.h}${p.lit === null ? "" : `, ${(p.lit * 100).toFixed(1)}% lit`}`).join("; ");
  return REAL ? said : controlsOnly(`${said} (the preview draws stand-in scopes in the browser; the app's come from ffmpeg)`);
});

await step("pick the dropped .cube LUT and save: red and blue are swapped in the saved file", async () => {
  await play("look");
  await dock("Look", `${LOOK} [data-pro-look]`);
  await group("lut");
  const select = page.locator(`${LOOK} select[aria-label="LUT"]`);
  const options = () => select.locator("option").evaluateAll((os) => os.map((o) => o.value).filter(Boolean));
  let want = null;
  if (REAL) {
    const rel = MEDIA.lut.asset.file;
    for (let tries = 0, deadline = Date.now() + 8000; !(await options()).includes(rel); await page.waitForTimeout(300)) {
      if (Date.now() < deadline) continue;
      assert(tries++ === 0, `the LUT list has ${(await options()).join(", ") || "nothing"}, not ${rel}, even after the Assets dock's refresh`);
      notice(`${rel} showed in the Look dock's LUT list only after the Assets dock's refresh button`);
      await refreshAssets();
      await dock("Look", `${LOOK} [data-pro-look]`);
      await group("lut");
      deadline = Date.now() + 8000;
    }
    want = rel;
  } else {
    want = (await options()).find((v) => /\.cube$/i.test(v));
    assert(want, "the preview's LUT list has no .cube");
  }
  await select.selectOption(want);
  const saved = await save(LOOK, "the clip with the LUT");
  sentHas(saved, "the LUT", (e) => e.color?.lut === want);
  if (!REAL) return controlsOnly(`picked ${want} (the preview's own LUT: it can't list a dropped one)${saved.edits ? `; Save sent color.lut "${saved.edits.color.lut}"` : ""}; ${previewSave(saved)}`);
  const s = chk.checkSwapped(FFMPEG, inFilm("look"), saved.file);
  return `${want}; ${saved.rel}: frame 60 is ${s.swapped.toFixed(1)} from the original with red and blue swapped, ${s.same.toFixed(1)} from the original`;
});

await step("Stabilize the shaky clip at 100% and save: the saved file moves less from frame to frame", async () => {
  await play("shaky");
  await dock("Look", `${LOOK} [data-pro-look]`);
  await group("fix");
  const slider = page.locator(`${LOOK} [data-group="fix"] input[aria-label="Stabilize"]`);
  await slider.scrollIntoViewIfNeeded();
  await slider.focus();
  await page.keyboard.press("End");
  const shown = (await slider.locator("xpath=following-sibling::span[1]").textContent())?.trim();
  assert(shown === "100%", `Stabilize shows ${shown} after End`);
  const saved = await save(LOOK, "the stabilized clip");
  sentHas(saved, "Stabilize", (e) => e.motion?.stabilize === 1);
  if (!REAL) return controlsOnly(`Stabilize ${shown}${saved.edits ? `; Save sent motion.stabilize ${saved.edits.motion.stabilize}` : ""}; ${previewSave(saved)}`);
  const m = chk.checkSteadier(FFMPEG, inFilm("shaky"), saved.file);
  const measured = fs.existsSync(path.join(filmPath, "work", ".stabilize")) && fs.readdirSync(path.join(filmPath, "work", ".stabilize")).some((f) => f.endsWith(".trf"));
  return `${saved.rel}: frame-to-frame motion ${m.shaky.toFixed(2)} -> ${m.steady.toFixed(2)} (${Math.round((100 * m.steady) / m.shaky)}%), ${measured ? "measured by vid.stab (work/.stabilize has its .trf)" : "with no vid.stab measurement in work/.stabilize (the one-pass fallback)"}`;
});

await step("Speed 2x and save: half the duration, the pitch kept", async () => {
  await play("look");
  await dock("Look", `${LOOK} [data-pro-look]`);
  await group("fix");
  const select = page.locator(`${LOOK} [data-group="fix"] select[aria-label="Speed"]`);
  await select.selectOption("2");
  const player = await page.evaluate(() => {
    const v = document.querySelector(".stage video, video");
    return v ? { rate: v.playbackRate, pitch: v.preservesPitch } : null;
  });
  assert(player && player.rate >= 1.99 && player.pitch, `the player's rate is ${player?.rate} with pitch kept ${player?.pitch}, not 2x with the pitch kept`);
  const saved = await save(LOOK, "the 2x clip");
  sentHas(saved, "Speed", (e) => e.motion?.speed === 2);
  if (!REAL) return controlsOnly(`the player plays at ${player.rate}x, pitch kept${saved.edits ? `; Save sent motion.speed ${saved.edits.motion.speed}` : ""}; ${previewSave(saved)}`);
  const s = chk.checkSpeed(FFMPEG, inFilm("look"), saved.file, 2, LOOK_HZ);
  return `${saved.rel}: ${s.d0.toFixed(2)} s -> ${s.d1.toFixed(2)} s, its tone at ${s.hz} Hz (the original's is ${LOOK_HZ} Hz)`;
});

const VOICE = { "Clean up": "35%", Low: "-2.0 dB", Mid: "+2.0 dB", High: "+3.0 dB", Compress: "50%", "De-ess": "30%" };
await step("Voice in the Audio mixer sets its values", async () => {
  await play("talk");
  await dock("Audio mixer", `${MIXER} [data-pro-sound]`);
  const voice = await group("voice");
  const button = voice.locator("button[aria-pressed]", { hasText: "Voice" });
  await button.click();
  assert((await button.getAttribute("aria-pressed")) === "true", "the Voice button is not pressed after a click");
  const rows = Object.fromEntries(await voice.locator(".fsl").evaluateAll((ls) => ls.map((l) => [l.querySelector(".fsl-l")?.textContent?.trim(), l.querySelector(".fsl-v")?.textContent?.trim()])));
  const off = Object.entries(VOICE).filter(([k, v]) => rows[k] !== v);
  assert(!off.length, `after Voice: ${off.map(([k, v]) => `${k} shows ${rows[k]}, not ${v}`).join("; ")}`);
  const lowCut = await voice.locator('select[aria-label="Low cut"]').inputValue();
  assert(lowCut === "80", `Low cut is ${lowCut}, not Below 80 Hz`);
  const level = await page.locator(`${MIXER} .fgrid select`).first().inputValue();
  assert(level === "-16", `Loudness is "${level}", not -16 LUFS`);
  return `${Object.entries(rows).map(([k, v]) => `${k} ${v}`).join(", ")}, Low cut below ${lowCut} Hz, Loudness ${level} LUFS`;
});

await step("Voice, saved: the sound is levelled to -16 LUFS", async () => {
  const saved = await save(MIXER, "the clip with Voice");
  sentHas(saved, "Voice", (e) => e.loudness === -16 && e.audio?.cleanup === 0.35 && e.audio?.highpass === 80 && e.audio?.compress === 0.5);
  if (!REAL) return controlsOnly(`${saved.edits ? `Save sent audio ${JSON.stringify(saved.edits.audio)} and loudness ${saved.edits.loudness}; ` : ""}${previewSave(saved)}`);
  const l = chk.checkLevelled(FFMPEG, inFilm("talk"), saved.file, -16);
  return `${saved.rel}: ${l.before.toFixed(1)} LUFS -> ${l.after.toFixed(1)} LUFS`;
});

const OTIO = "rt080-stems.otio";
await step("import an edit with Dialogue and Music tracks from the Edit dock", async () => {
  if (!(await menuHas("Docks", "Edit timeline"))) return new Skipped("this build has no Edit dock (0.7.0's timeline), so it can't make an edit for the stems");
  if (!REAL) return new Skipped("the preview's engine can't import a file from the film's folder");
  // An OTIO timeline naming its tracks the way an editor does: Dialogue and Music, from the film's media.
  const url = (key) => pathToFileURL(chk.plain(inFilm(key))).href;
  const t = (v) => ({ OTIO_SCHEMA: "RationalTime.1", rate: 30, value: v });
  const clip = (key) => ({
    OTIO_SCHEMA: "Clip.1",
    name: MEDIA[key].name,
    source_range: { OTIO_SCHEMA: "TimeRange.1", start_time: t(0), duration: t(EDIT_SECONDS * 30) },
    media_reference: { OTIO_SCHEMA: "ExternalReference.1", target_url: url(key), available_range: null, metadata: {} },
    effects: [],
    markers: [],
    metadata: {},
  });
  const track = (name, kind, key) => ({ OTIO_SCHEMA: "Track.1", name, kind, children: [clip(key)], effects: [], markers: [], metadata: {} });
  const doc = {
    OTIO_SCHEMA: "Timeline.1",
    name: "stems check",
    global_start_time: null,
    metadata: {},
    tracks: { OTIO_SCHEMA: "Stack.1", name: "tracks", children: [track("V1", "Video", "talk"), track("Dialogue", "Audio", "talk"), track("Music", "Audio", "music")], effects: [], markers: [], metadata: {} },
  };
  fs.writeFileSync(path.join(filmPath, OTIO), JSON.stringify(doc, null, 2));
  await dock("Edit timeline", ".edtl, .edempty");
  // The Import menu lists the film's timeline files; it reads the folder as it opens.
  let item = null;
  for (let tries = 0; tries < 4 && !item; tries++) {
    const open = page.locator(".edempty button", { hasText: "Import a timeline" });
    await ((await open.count()) ? open : page.locator(".edhb button", { hasText: "Import" })).first().click();
    const entry = page.locator(".pop button, .pop [role=menuitem]", { hasText: OTIO }).first();
    if (await entry.count()) item = entry;
    else {
      await page.keyboard.press("Escape");
      await page.waitForTimeout(1000);
    }
  }
  assert(item, `the Edit dock's Import menu does not list ${OTIO}, which is in the film's folder`);
  await item.click();
  await page.waitForFunction((f) => (document.querySelector(".ednote")?.textContent ?? "").includes(`Imported ${f}`), OTIO, { timeout: 30000 }).catch(async () => {
    throw new Error(`no "Imported ${OTIO}" note; the dock says: ${(await page.locator(".ednote").first().textContent().catch(() => "")) ?? ""}`);
  });
  const tl = (await invoke("timeline_get", { path: filmPath }))?.timeline;
  const names = (tl?.tracks ?? []).filter((x) => x.kind === "audio").map((x) => x.name);
  assert(names.includes("Dialogue") && names.includes("Music"), `the imported edit's sound tracks are ${names.join(", ")}`);
  return `the edit's sound tracks: ${names.join(", ")}`;
});

await step("export stems from the Audio mixer: dialogue.wav and music.wav", async () => {
  if (REAL && !results.some((r) => r.name.startsWith("import an edit") && r.result === "pass")) return new Skipped("no edit was imported, so the film has no stems to export");
  await dock("Audio mixer", `${MIXER} [data-pro-sound]`);
  const row = page.locator(`${MIXER} [data-stems]`);
  if (!(await row.waitFor({ timeout: 5000 }).then(() => true, () => false))) {
    // The dock reads the edit's stems when it opens: close it and open it again.
    await menu("Docks", "Audio mixer");
    await page.waitForSelector(MIXER, { state: "detached", timeout: 5000 }).catch(() => {});
    await dock("Audio mixer", `${MIXER} [data-pro-sound]`);
    assert(await row.waitFor({ timeout: 10000 }).then(() => true, () => false), "the Audio mixer shows no Stems row for an edit with Dialogue and Music tracks, even after it was opened again");
    notice("the Audio mixer showed the Stems row only after it was closed and opened again (it reads the edit's tracks when it opens, not when an edit is imported)");
  }
  const lists = ((await row.locator(".ell").first().textContent()) ?? "").trim();
  assert(/Dialogue/.test(lists) && /Music/.test(lists), `the Stems row says "${lists}"`);
  await row.locator("button", { hasText: "Export" }).click();
  await page.waitForFunction(() => /^Saved \d+ stems? in /.test(document.querySelector("[data-stems] .fnote2")?.textContent?.trim() ?? "") || /could not|isn't|no sound/i.test(document.querySelector("[data-stems] .fnote2")?.textContent ?? ""), null, { timeout: REAL ? 300000 : 20000 });
  const said = ((await row.locator(".fnote2").textContent()) ?? "").trim();
  const m = said.match(/^Saved \d+ stems? in (.+?): (.+)\.$/);
  assert(m, `the Stems row says "${said}"`);
  const [folder, names] = [m[1], m[2].split(", ")];
  assert(names.includes("dialogue.wav") && names.includes("music.wav"), `the stems are ${names.join(", ")}, not dialogue.wav and music.wav`);
  if (!REAL) return controlsOnly(`"${lists}"; the dock says "${said}" (the preview's mock answer: no files)`);
  const length = EDIT_SECONDS;
  const d = chk.checkStem(FFMPEG, path.join(filmPath, folder, "dialogue.wav"), { hz: TALK_HZ, other: MUSIC_HZ, length });
  const mu = chk.checkStem(FFMPEG, path.join(filmPath, folder, "music.wav"), { hz: MUSIC_HZ, other: TALK_HZ, length });
  return `${folder}: dialogue.wav ${d.codec} ${d.rate} Hz ${d.layout} ${d.seconds.toFixed(2)} s (${TALK_HZ} Hz ${d.mine.toFixed(3)}, ${MUSIC_HZ} Hz ${d.theirs.toFixed(4)}); music.wav ${mu.seconds.toFixed(2)} s (${MUSIC_HZ} Hz ${mu.mine.toFixed(3)}, ${TALK_HZ} Hz ${mu.theirs.toFixed(4)})`;
});

await step("no script errors in the app during the run", async () => {
  assert(!pageErrors.length, `${pageErrors.length} error(s): ${pageErrors.slice(0, 3).join(" | ")}`);
  return "";
});

summary("passed");
const ran = results.filter((r) => r.result === "pass").length;
const ctrl = results.filter((r) => r.result === "controls only");
const skipped = results.filter((r) => r.result === "skipped");
const parts = [
  ctrl.length && `${ctrl.length} on the controls only (steps ${ctrl.map((r) => r.step).join(", ")})`,
  skipped.length && `${skipped.length} skipped (steps ${skipped.map((r) => r.step).join(", ")})`,
  notes.length && `${notes.length} note(s) above`,
].filter(Boolean);
const head = ctrl.length || skipped.length ? `${ran} STEPS PASSED IN FULL` : `ALL ${ran} STEPS PASSED`;
console.log(`\n${head}${parts.length ? `; ${parts.join("; ")}` : ""}. ${REAL ? `The film ${FILM} is in the Library (${filmPath}); ` : ""}screenshots and realtest080.json in ${SHOTS}`);
await finish(0);
