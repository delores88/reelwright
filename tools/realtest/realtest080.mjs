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
// clip of a still scene, a quiet speech-like clip, a 523 Hz music WAV, a .cube LUT that swaps red
// and blue, and two clips with a face-sized checker for the privacy blur); New film > Make an empty film ("realtest-080-<time>"),
// with "AI sets each clip" off so nothing goes to the film's real chat; drop them all on the Assets
// dock; then, each on the clip it needs, picked in the Scenes dock and saved with "Save as a new
// version":
//   - drag the Highlights color wheel towards blue: the saved file's pixels change, bluer;
//   - the Scopes dock (0.9.0) shows the waveform, vectorscope (with its six target marks) and RGB
//     parade side by side, each read at the size its pane shows it in device pixels, then the
//     histogram the dock draws from the frame's levels (luma filled, red, green and blue);
//   - back on that clip, Look still shows the wheel (0.9.0 keeps a clip's settings in its file after
//     Save, docs/SETTINGS.md "A clip in Finish"): pushed as far, pinned, its group marked changed,
//     the note not "The original look", the player previewing it; Reset look takes it all off,
//     then pick the dropped LUT: Save sends the LUT alone and the saved file is the original with
//     red and blue swapped;
//   - Stabilize 100% on the shaky clip: the saved file moves less from frame to frame;
//   - Speed 2x: the saved file is half as long and its tone is still 440 Hz;
//   - the privacy blur, frame by frame: a Blur box set with From here and To here (Start / End at
//     the playhead), the playhead stepped there with the keys, on a phone-style clip (30 fps with
//     every 7th frame dropped) from inside a gap, the frame before it still on screen, to the first
//     frame after a later gap, and on an even 30 fps clip on ordinary frames, each saved at 1x and at
//     0.5x with smooth slow motion: every frame on screen while the box is on is blurred (the checker
//     under it reads sd under 40), with at most one of the clip's own frames blurred either side; the
//     live preview's box is on at the frames From here and To here were pressed on, and off a step
//     either side;
//   - Voice in the Audio mixer sets its values; saved, the sound is at -16 LUFS;
// then import an edit whose tracks are named Dialogue and Music (an OTIO file the script writes in
// the film's folder, picked from the Edit dock's "Open from another editor" menu), and export its
// stems from the Audio mixer: out/stems/dialogue.wav carries the talk clip's 300 Hz, music.wav the
// 523 Hz, each the edit's length. Then three steps on the Edit timeline:
//   - a clip on the edit, picked there, gets the dropped LUT in Look, Stabilize 100% in Look's Fix
//     group and Clean up 100% in the Audio mixer's Voice group; Export video > H.264 (MP4) > Start
//     makes a file with all three (the colors swapped, less motion, the noise floor further under the sound).
//     The clip (rt080-fx.mp4: a still picture seen by a jumping camera, blue turned down, a tone
//     over steady noise) is put on the edit the way the film's chat writes edit/timeline.json; the
//     tools are used with real clicks and keys while the player shows the edit's preview, and the
//     player's stage keeps at least 160 px of picture at the window's size;
// then the rule that the AI sets every setting and what is set by hand stays the user's (D17), on
// that clip and its sound:
//   - Exposure moved by hand in Look and Clean up in the Audio mixer: the saved edit/timeline.json
//     lists both paths in effects.set_by_hand, and both show a pin;
//   - edit/timeline.json written from outside as the chat writes it, Exposure (pinned) and Contrast
//     (not) changed: Contrast shows at once; Exposure is put back in the file and the Look dock says
//     "Kept your ... Exposure". The keeper (the app's watcher on edit/timeline.json) is in 0.8.0, so
//     a chat's Exposure that stays fails the step;
//   - "Let the AI set this" on Exposure's pin: off the list, value kept; the chat's next Exposure
//     stays;
//   - back in Auto, "Let Auto choose": no paths left anywhere, every value as it was;
//   - Speed 0.5x by hand in the Edit inspector on that clip, with another clip right after it: the
//     inspector trims the clip's end so it doesn't run into the next one, and lists item.speed and
//     item.out on the clip and its sound; the chat then writes 1x and a later end on both halves (a
//     gap before the next clip): the app puts the speed and the end back together, the clip ends
//     where the next one starts again, and the inspector says so;
// then two more of 0.8.0's own:
//   - originals: a clip dropped on the Assets dock is read-only in assets/ with the bytes it arrived
//     with (its SHA-256 is its id); ffmpeg -y over it fails and leaves the bytes; deleted from outside
//     (as a chat's rm -f does), the Assets dock lists it with Put back, and Put back brings it back
//     whole (the same SHA-256) and read-only;
//   - the chat makes a new file from the clip's original, records it in <file>.made.json as the
//     settings reference says, and puts the clip and its sound on it: the Edit inspector says "Made
//     by the chat from rt080-fx.mp4: ..." and Use the original puts both halves back on the
//     original, with item.source listed as set by hand;
// and last:
//   - a portrait phone clip (stored landscape, display rotation 90) previews upright: pillarboxed,
//     red above blue (as realtest070 checks 0.7.0);
//   - a 120-clip edit written by the chat renders at 1080p with every ffmpeg the app runs under
//     3 GB (peak working set) and with every frame there (as realtest070);
//   - the privacy blur on the edit: the phone-style clip alone on the edit, its box set the same way
//     on the edit's frames, rendered as H.264 at 1x and checked frame by frame the same way.
// A screenshot of every step goes to the folder, with realtest080.json. The film stays in the
// Library to look at; delete it there afterwards.
//
// Options (each also as an environment variable):
//   --ffmpeg <path>   RW_FFMPEG     ffmpeg for the media and the checks (default: ffmpeg on PATH)
//   --cdp <url>       RW_CDP        the app's DevTools address (default http://127.0.0.1:9333)
//   --app-pid <id>                  the app's process, whose ffmpeg the 120-clip step watches
//                                   (default: the one reelwright process running)
//   --preview <url>                 dry run against the browser preview (the vite dev server, with
//                                   ?clip=1&chats=1) in headless Edge. The preview has no engine:
//                                   it plays its own clip on its sample film and saves nothing, so
//                                   the steps check the controls and what Save sends the engine,
//                                   and a step whose name promises a check on a saved file says
//                                   CTRL (controls only) instead of PASS; the by-hand steps write
//                                   the preview's mock edit, not a file
//   --size <WxH>                    the window for --preview (default 1600x1000); the installed
//                                   app opens at 1200x660, its least size is 960x600
//   --theme <dark|light>            the theme for --preview (default: the app's first-run dark); the
//                                   installed app keeps the one it has
//   --with-ai-settings              accepted and no longer needed: 0.8.0 has the keeper, so a value
//                                   set by hand that the chat wrote over and the app did not put back
//                                   always fails
//   --skip <step>                   skip a step by its number (that step only) or a word of its
//                                   name (every step with it); repeatable
//   RW_PLAYWRIGHT                   a node_modules folder that holds playwright
//   RW_BROWSER                      the browser channel for --preview (default msedge)
// Exit code: 0 every step passed (or checked the controls only, or was skipped); 1 a step failed;
// 2 a wrong argument; 3 nothing failed but a step is WAITING on work not in this build.
import { createRequire } from "node:module";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import * as chk from "./checks080.mjs";
import { aiSetsEachClipOff, EXPORT_ENDED, exportedVideo, readFilmJson, skips } from "./steps.mjs";
import { checkFrameCount, checkPeakMemory, checkUprightPortrait, gb, makePhoneClip, videoFps, watchMemory } from "./checks.mjs";

/* ------------------------------------------------------------ arguments */

function usage(problem) {
  console.error(`realtest080: ${problem}\nUsage: node tools/realtest/realtest080.mjs <screenshots folder> [--ffmpeg <path>] [--cdp <url>] [--app-pid <id>] [--preview <url> [--size <WxH>] [--theme <dark|light>]] [--skip <step>]...`);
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
  } else if (a === "--with-ai-settings") flags["with-ai-settings"] = true;
  else if (a.startsWith("--")) usage(`unknown option ${a}`);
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
const FILM = `realtest-080-${stamp}`;
const LOOK_HZ = 440;
const TALK_HZ = 300;
const MUSIC_HZ = 523;
const EDIT_SECONDS = 6;
const FX_SECONDS = 4;
const BLUR_SECONDS = 4;
const MEDIA = {
  look: { name: "rt080-look.mp4", type: "video/mp4", make: (f) => chk.makeLookClip(FFMPEG, f, 4, LOOK_HZ) },
  shaky: { name: "rt080-shaky.mp4", type: "video/mp4", make: (f) => chk.makeShakyClip(FFMPEG, f, 4) },
  talk: { name: "rt080-talk.mp4", type: "video/mp4", make: (f) => chk.makeTalkClip(FFMPEG, f, EDIT_SECONDS) },
  music: { name: "rt080-music.wav", type: "audio/wav", make: (f) => chk.makeMusicWav(FFMPEG, f, EDIT_SECONDS, MUSIC_HZ) },
  fx: { name: "rt080-fx.mp4", type: "video/mp4", make: (f) => chk.makeFxClip(FFMPEG, f, FX_SECONDS) },
  lut: { name: "rt080-swap-rb.cube", type: "application/octet-stream", make: (f) => chk.writeSwapCube(f) },
  // The privacy blur's clips, each with a face-sized checker where a new Blur box lands; make returns their frames' times.
  blurPhone: { name: "rt080-blur-phone.mp4", type: "video/mp4", make: (f) => chk.makeBlurClip(FFMPEG, f, { seconds: BLUR_SECONDS, drop: 7 }) },
  blurEven: { name: "rt080-blur-even.mp4", type: "video/mp4", make: (f) => chk.makeBlurClip(FFMPEG, f, { seconds: BLUR_SECONDS }) },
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
/**
 * A step that drove and checked all it could, but whose promise rests on work this build doesn't have
 * yet: not a pass. It says what it waits on (on a build that has it, --with-ai-settings makes it fail).
 */
class Waiting {
  constructor(on, note) {
    this.on = on;
    this.note = note;
  }
}
const waitingOn = (on, note) => new Waiting(on, note);
/** Something the app did that a person would notice, though the step still passed. */
function notice(text) {
  notes.push({ step: n, text });
  console.log(`NOTE ${String(n).padStart(2, "0")} ${text}`);
}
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
    if (note instanceof Waiting) {
      results.push({ step: n, name, result: "waiting", on: note.on, ms: Date.now() - t0, note: note.note });
      console.log(`WAIT ${id} ${name}: waiting on ${note.on}: ${note.note}`);
      return;
    }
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
/**
 * Opens a dock from the Panels menu unless it is already showing (the menu item toggles it). A dock in
 * the row under the player when that row is folded to its panels' names (0.9.0's first run, on a window
 * too short for the Edit band and the row, Studio.tsx underHeights) shows nothing but its name: a click
 * on the name opens the row, as the row's tooltip says.
 */
async function dock(label, shown) {
  if (!(await page.locator(shown).count())) {
    await menu("Panels", label);
    await page.waitForSelector(shown, { timeout: 10000 });
  }
  const folded = await page.evaluate((sel) => {
    const d = document.querySelector(sel)?.closest("[data-dock]");
    return d?.parentElement?.matches(".dockrow.folded") ? d.getAttribute("data-dock") : null;
  }, shown);
  if (!folded) return;
  await page.locator(`.dockrow.folded > [data-dock="${folded}"] > .dh > span`).first().click();
  await page.waitForFunction(() => !document.querySelector(".dockrow.folded"), null, { timeout: 5000 }).catch(() => {
    throw new Error(`the row of panels under the player is folded to their names, and a click on ${label}'s name does not open it`);
  });
}
/** The studio view: 0.7.0's switcher if this build has it, else Ctrl+1. */
async function toStudio() {
  const sw = page.locator('.vsw button[data-view="studio"]');
  if (await sw.count()) {
    if ((await sw.getAttribute("aria-selected")) !== "true") await sw.click();
  } else await page.keyboard.press("Control+1");
}
const LOOK = '[data-dock="look"]';
const SCOPES = '[data-dock="scopes"]';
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
  await page.locator(tipped("button", "=", "Look at the assets folder again")).first().click();
}
/**
 * A selector on an element's tooltip text. The app moves every `title` into `data-tip` as it reaches
 * the page (shell/native.ts draws its own tooltips, in the preview too), so `[title=...]` finds
 * nothing; `title` is matched as well for the moment before the move.
 */
const tipped = (sel, op, text) => `${sel}:is([data-tip${op}${JSON.stringify(text)}], [title${op}${JSON.stringify(text)}])`;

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
  const row = () => page.locator(`[data-dock="scenes"] ${tipped(".sclip", "^=", `${rel} `)}`).first();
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
  await page.waitForFunction((s) => !!document.querySelector(s), `[data-dock="scenes"] ${tipped(".sclip.on", "^=", `${rel} `)}`, { timeout: 10000 });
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

/** Drops files ({ name, type, file }) on the Assets dock's bin as a drag from Explorer does, then waits until the bin lists them all. */
async function dropOnBin(list) {
  await dock("Assets", "[data-asset-bin]");
  const files = list.map((m) => ({ name: m.name, type: m.type, b64: fs.readFileSync(m.file).toString("base64") }));
  // A real HTML drop event on the bin, carrying the files' bytes.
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
  // The status bar's notices last 6 s: every one from here on is kept, so a failure can say what the app said.
  await page.evaluate(() => {
    const w = window;
    w.__rwtNotices = [];
    w.__rwtNoticeWatch?.disconnect();
    const look = () => {
      const t = document.querySelector("footer.sb .notice")?.textContent?.trim();
      if (t && w.__rwtNotices.at(-1) !== t) w.__rwtNotices.push(t);
    };
    w.__rwtNoticeWatch = new MutationObserver(look);
    w.__rwtNoticeWatch.observe(document.querySelector("footer.sb") ?? document.body, { childList: true, subtree: true, characterData: true });
  });
  const bin = page.locator("[data-asset-bin]");
  await bin.dispatchEvent("dragover", { dataTransfer: dt });
  await bin.dispatchEvent("drop", { dataTransfer: dt });
  const names = list.map((m) => m.name);
  // The real app probes each file, makes its poster and listens for speech: allow a while.
  await page
    .waitForFunction((list) => list.every((nm) => [...document.querySelectorAll("[data-asset-bin] [data-asset]")].some((r) => r.getAttribute("data-asset").endsWith(nm))), names, { timeout: REAL ? 240000 : 10000 })
    .catch(async () => {
      const listed = await page.locator("[data-asset-bin] [data-asset]").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-asset")));
      const err = await page.locator("[data-asset-error]").first().textContent({ timeout: 1000 }).catch(() => null);
      const kept = await page.locator("[data-asset-not-added]").first().textContent({ timeout: 1000 }).catch(() => null);
      const adding = await page.locator("[data-asset-adding]").first().textContent({ timeout: 1000 }).catch(() => null);
      const said = await page.evaluate(() => window.__rwtNotices ?? []).catch(() => []);
      throw new Error(
        `the bin lists ${listed.join(", ") || "nothing"}, not all of ${names.join(", ")}${err ? `: ${err.trim()}` : ""}` +
          `${kept ? `; the bin says "${kept.trim()}"` : ""}${adding ? `; the bin still says "${adding.trim()}"` : ""}` +
          `; ${said.length ? `the latest notice: "${said.at(-1)}"${said.length > 1 ? ` (${said.length} since the drop)` : ""}` : "no notice showed since the drop"}`,
      );
    });
}

/** The film's dropped LUT in the Look dock's list (or, in the preview, its own .cube), after the Assets dock's refresh if it takes that. */
async function lutToPick() {
  await group("lut");
  const select = page.locator(`${LOOK} select[aria-label="LUT"]`);
  const options = () => select.locator("option").evaluateAll((os) => os.map((o) => o.value).filter(Boolean));
  if (!REAL) {
    const want = (await options()).find((v) => /\.cube$/i.test(v));
    assert(want, "the preview's LUT list has no .cube");
    return { select, want };
  }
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
  return { select, want: rel };
}

/* ------------------------------------------------------------ helpers over the edit */

/** The film's edit as the engine holds it ({ timeline, revision }); in the preview, its mock's. */
const readEdit = () =>
  REAL ? invoke("timeline_get", { path: filmPath }) : page.evaluate(() => ({ timeline: window.__rwPreview.timeline(), revision: window.__rwPreview.timelineRevision() }));
const dur = (it) => (it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration);
const endOf = (it) => it.at + dur(it);
const itemById = (tl, id) => tl?.tracks.flatMap((t) => t.items).find((i) => i.id === id) ?? null;
const edNote = () => page.evaluate(() => document.querySelector(".ednote")?.textContent?.trim() ?? "");
/** Reads the edit twice a second until `ok(timeline, revision)`; returns the timeline. */
async function editWhere(ok, what, ms = 15000) {
  let doc = null;
  for (const t0 = Date.now(); Date.now() - t0 < ms; await page.waitForTimeout(500)) {
    doc = await readEdit();
    if (doc?.timeline && ok(doc.timeline, doc.revision)) return doc.timeline;
  }
  throw new Error(`${what}: not in the edit after ${ms / 1000} s`);
}
/** Writes edit/timeline.json from outside, as the film's chat writes it (a whole new file put in place). */
function writeEdit(tl) {
  const file = path.join(filmPath, "edit", "timeline.json");
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(`${file}.realtest`, JSON.stringify(tl, null, 2));
  fs.renameSync(`${file}.realtest`, file);
}
/**
 * One of the Edit dock's header actions (0.9.0: Preview, Export video, Send to another editor, Open from
 * another editor, New), by its own button or, in a narrow dock (the app's first window, 1200x660, beside
 * the Director), by its row in More (app/src/styles/edit.css, Edit.tsx foldToFit): below 760 px of dock
 * Send to, Open from and New fold into More ("New edit…"), below 540 px Export video too, below 360 px
 * Preview too.
 */
async function editAction(name, row) {
  const own = page.locator(".edhb button", { hasText: new RegExp(`^\\s*${name}`) }).first();
  if (await own.isVisible()) return own.click();
  const more = page.locator(".edhb button", { hasText: /^\s*More/ }).first();
  assert(await more.isVisible(), `the Edit dock shows neither ${name} nor More`);
  await more.click();
  await page.locator(".pop .pr", { hasText: row }).first().click();
}
/**
 * The stage's least height (app/src/styles/shell.css .col > .stage): with the Assets and Edit docks open
 * at the app's first window (1200x660), the 0.7.0 trial gave the stage 0 px, so a render played with no
 * picture on screen while every check of the video itself passed. As realtest070's Preview step.
 */
const STAGE_MIN = 160;
/** What the last preview render looked like on screen (stageShows). */
let lastStage = null;
/** The player shows the edit's preview on screen: its video in the stage, the stage at least STAGE_MIN tall, the picture not under a dock. */
async function stageShows() {
  let s = null;
  for (let i = 0; i < 40; i++) {
    s = await page.evaluate(() => {
      const st = document.querySelector(".stage");
      const v = st?.querySelector("video");
      if (!st || !v || v.readyState < 2) return null;
      const r = v.getBoundingClientRect();
      const hit = r.height ? document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2) : null;
      const what = hit ? `${hit.tagName.toLowerCase()}${typeof hit.className === "string" && hit.className.trim() ? "." + hit.className.trim().split(/\s+/).join(".") : ""}` : "nothing";
      return { stage: Math.round(st.getBoundingClientRect().height), box: [Math.round(r.width), Math.round(r.height)], seen: !!hit?.closest(".stage .frame"), what, win: `${innerWidth}x${innerHeight}` };
    });
    if (s) break;
    await page.waitForTimeout(250);
  }
  assert(s, "10 s after the preview render the player's stage has no video ready");
  assert(s.stage >= STAGE_MIN - 0.5, `the player's stage is ${s.stage} px tall in a ${s.win} window (under its ${STAGE_MIN} px): the preview plays with ${s.stage ? "a strip of" : "no"} picture on screen`);
  assert(s.seen, `the preview's picture (${s.box.join("x")} on screen) is under ${s.what} at its centre`);
  return s;
}
/** Presses Preview in the Edit dock and waits for the render, which the player shows on screen; on the app, returns the newest preview file. */
async function previewRender() {
  await editAction("Preview", "Preview");
  await page.waitForFunction(() => [...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: 10000 }).catch(() => {});
  await page.waitForFunction(() => ![...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: REAL ? 600000 : 15000 });
  const said = await edNote();
  assert(!/could not/i.test(said), `Preview: the dock says ${said}`);
  lastStage = await stageShows();
  if (!REAL) return null;
  const dir = path.join(filmPath, "edit", "previews");
  const made = fs.existsSync(dir) ? fs.readdirSync(dir).filter((f) => /^preview-.*\.mp4$/.test(f)) : [];
  assert(made.length, `no preview render in ${dir}`);
  return made.map((f) => path.join(dir, f)).sort((x, y) => fs.statSync(y).mtimeMs - fs.statSync(x).mtimeMs)[0];
}
/**
 * Export video in the Edit dock's header (0.9.0's sheet, as Ctrl+E opens it): the edit, H.264 (MP4),
 * Start; waits for the dock's note and returns the file, film-relative, and the time it took. The
 * sheet's "Use the graphics card" is the user's, left as it is.
 */
async function renderH264(timeout = 1800000) {
  const t0 = Date.now();
  await editAction("Export video", "Export video…");
  const sheet = page.locator('.dlg[aria-label="Export video"]');
  await sheet.waitFor({ timeout: 10000 });
  // The sheet reads the film's edit as it opens.
  await page
    .waitForFunction(() => document.querySelector('.dlg[aria-label="Export video"] [data-export-what]')?.getAttribute("data-export-what") !== "reading", null, { timeout: 15000 })
    .catch(() => {});
  const what = await sheet.locator("[data-export-what]").getAttribute("data-export-what");
  assert(what === "edit", `the Export video sheet exports ${what === "film" ? "the film from its script" : `"${what}"`}, not the edit on the Edit timeline`);
  await sheet.locator('label[data-format="h264"]').click();
  assert(await sheet.locator('label[data-format="h264"] input').isChecked(), "H.264 (MP4) is not picked in the Export video sheet after a click on it");
  const start = sheet.locator("[data-export-start]");
  if (!(await start.isEnabled())) throw new Error(`Export video's Start is greyed out: ${((await sheet.locator(".xwhy").textContent().catch(() => "")) ?? "").trim() || "it says nothing"}`);
  await start.click();
  await sheet.waitFor({ state: "detached", timeout: 5000 }).catch(() => {
    throw new Error("the Export video sheet stays open after Start");
  });
  await page.waitForFunction((ended) => new RegExp(ended, "i").test(document.querySelector(".ednote")?.textContent ?? ""), EXPORT_ENDED, { timeout: REAL ? timeout : 20000, polling: 500 });
  const said = await edNote();
  const rel = exportedVideo(said);
  assert(rel, `Export video > H.264: the dock says ${said}`);
  return { rel, seconds: (Date.now() - t0) / 1000, said };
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
    execFileSync(FFMPEG, ["-y", "-v", "error", "-i", chk.plain(file), "-vf", `select=eq(n\\,${k})`, "-frames:v", "1", png]);
    return png;
  } catch {
    return null;
  }
}
/** A slider in a dock's group pushed to its end with the keyboard; returns what it shows. */
async function sliderToEnd(sel) {
  const slider = page.locator(sel).first();
  await slider.scrollIntoViewIfNeeded();
  await slider.focus();
  await page.keyboard.press("End");
  return (await slider.locator("xpath=following-sibling::span[1]").textContent())?.trim();
}

/* ------------------------------------------------------------ helpers for values set by hand */
/** The clip (and its sound) the Edit step put on the edit and the next steps set values on. */
let onEditClip = null;
/** edit/timeline.json as it is on disk (the installed app); in the preview, its mock's edit. */
const editFile = async () => (REAL ? JSON.parse(fs.readFileSync(path.join(filmPath, "edit", "timeline.json"), "utf8")) : page.evaluate(() => window.__rwPreview.timeline()));
/** Reads the edit file twice a second until `ok(timeline)`; returns it. A file caught mid-write is read again. */
async function fileWhere(ok, what, ms = 15000) {
  let last = null;
  for (const t0 = Date.now(); Date.now() - t0 < ms; await page.waitForTimeout(500)) {
    const tl = await editFile().catch(() => null);
    if (tl) last = tl;
    if (tl && ok(tl)) return tl;
  }
  throw new Error(`${what}: not in ${REAL ? "edit/timeline.json" : "the edit"} after ${ms / 1000} s${last ? "" : " (the file could not be read)"}`);
}
/** Sets a dotted path on an item: "item.speed" is its own field, "audio.cleanup" is in its effects. */
function setAt(it, p, v) {
  if (p.startsWith("item.")) return void (it[p.slice(5)] = v);
  const keys = p.split(".");
  let o = (it.effects ??= {});
  for (const k of keys.slice(0, -1)) o = o[k] ??= {};
  o[keys[keys.length - 1]] = v;
}
/**
 * The film's chat writes values on an item as it writes edit/timeline.json: the file as it is, those
 * values changed, put in place whole (its set_by_hand lists untouched). In the preview, its mock's write.
 */
async function chatWrites(id, values) {
  if (!REAL) {
    for (const [p, v] of Object.entries(values)) await page.evaluate(([i, f, x]) => window.__rwPreview.chatWrites(i, f, x), [id, p, v]);
    return;
  }
  const tl = await editFile();
  const it = itemById(tl, id);
  assert(it, `the edit file has no ${id} to write on`);
  for (const [p, v] of Object.entries(values)) setAt(it, p, v);
  writeEdit(tl);
}
/**
 * Picks an item on the edit with a real click, brought into view first. A click picks a clip with its
 * linked sound or picture; with `alone`, an Alt-click picks this half by itself, as the Edit
 * inspector needs to show one item (its Speed still sets both halves).
 */
async function pickOnEdit(id, alone = false) {
  await dock("Edit timeline", ".edtl, .edempty");
  const clip = page.locator(`[data-item="${id}"]`).first();
  await clip.scrollIntoViewIfNeeded();
  await clip.click(alone ? { modifiers: ["Alt"] } : undefined);
}
/** The Look dock (part "pic") or the Audio mixer ("snd") works on the edit's clip `id`, not on a clip of its own. */
const editTakes = (sel, part, id) =>
  page
    .waitForFunction(([s, p]) => {
      const h = document.querySelector(`${s} [data-edit-target="${p}"]`);
      return !!h && !h.querySelector(".pp-why") && !!h.querySelector("b");
    }, [sel, part], { timeout: 10000 })
    .catch(async () => {
      const said = await page.locator(`${sel} [data-edit-target="${part}"]`).first().textContent().catch(() => null);
      throw new Error(`with ${id} picked on the edit, the ${part === "pic" ? "Look dock" : "Audio mixer"} says "${said?.trim() ?? "nothing about the edit"}"`);
    });
/** A dock's slider by its label. */
const sliderIn = (sel, label) => page.locator(`${sel} label.fsl`).filter({ has: page.locator(".fsl-l", { hasText: new RegExp(`^${label}$`) }) }).first();
/**
 * What a dock's slider shows beside it ("+0.40 EV", "50%"): its value, without the mark in front of it
 * (0.9.0: a pin, or "AI" on a value the AI set, Pin.tsx DockPin).
 */
const shownValue = async (sel, label) =>
  ((await sliderIn(sel, label)
    .locator(".fsl-v")
    .evaluate((v) => [...v.childNodes].filter((n) => !(n.nodeType === 1 && n.matches("button"))).map((n) => n.textContent).join(""))
    .catch(() => null)) ?? "nothing").trim();
/** In the page: whether a dock's slider labelled `label` shows the value `want` (its mark left out, as shownValue). */
const showsValue = ([sel, label, want]) =>
  [...document.querySelectorAll(`${sel} label.fsl`)].some(
    (l) =>
      l.querySelector(".fsl-l")?.textContent.trim() === label &&
      [...(l.querySelector(".fsl-v")?.childNodes ?? [])].filter((n) => !(n.nodeType === 1 && n.matches("button"))).map((n) => n.textContent).join("").trim() === want,
  );
/** A real click on a slider's track at a fraction of its width, as a person sets it by hand. */
async function slideTo(label, frac) {
  const input = label.locator('input[type="range"]');
  await input.scrollIntoViewIfNeeded();
  const b = await input.boundingBox();
  assert(b, "the slider is not on screen");
  await page.mouse.click(b.x + 8 + (b.width - 16) * frac, b.y + b.height / 2);
}
/** A pin on a path in a dock: there, and what a click at its centre reaches. */
async function pinShows(sel, p) {
  const pin = page.locator(`${sel} [data-byhand="${p}"]`).first();
  if (!(await pin.count())) return false;
  await pin.scrollIntoViewIfNeeded();
  return pin.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return r.width > 0 && !!hit && (hit === el || el.contains(hit));
  });
}
/** The dock's quiet line about values the app kept ("Kept your Exposure at +0.40 EV"), or "". */
const keptLine = (sel) => page.evaluate((s) => [...document.querySelectorAll(`${s} .kept`)].map((k) => k.textContent.trim()).join(" | "), sel);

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
    const ctx = await browser.newContext({ viewport: { width: Number(SIZE[1]), height: Number(SIZE[2]) } });
    // No saved view: the preview opens its sample film, which ?clip=1 gives a clip and a LUT. No
    // saved theme either, as on a first run (the app opens dark), unless --theme names one.
    await ctx.addInitScript((theme) => localStorage.setItem("reelwright.window.v1", JSON.stringify({ onboarded: true, ...(theme ? { theme } : {}) })), flags.theme ?? null);
    // The preview's mock shows every shot as /preview-clip.mp4, which app/public doesn't carry (it
    // is git-ignored): serve the copy committed for app/tests, as edit.e2e does, so any checkout runs.
    const clip = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "app", "tests", "fixtures", "preview-clip.mp4");
    if (fs.existsSync(clip)) await ctx.route("**/preview-clip.mp4", (route) => route.fulfill({ path: clip, contentType: "video/mp4" }));
    page = await ctx.newPage();
    await page.goto(PREVIEW);
  }
  page.on("pageerror", (e) => pageErrors.push(String(e?.message ?? e)));
  await page.waitForSelector("[data-menu], [data-screen=setup]", { timeout: 30000 });
  assert(!(await page.locator("[data-screen=setup]").count()), "the app is showing its setup screen; finish setup in the app first");
  // A dialog left open (What's new, a question) would take the clicks.
  for (let i = 0; i < 3 && (await page.locator(".dlg").count()); i++) await page.keyboard.press("Escape");
  listening = await listen();
  const theme = (await page.evaluate(() => document.documentElement.classList.contains("dark"))) ? "dark" : "light";
  // The window's size decides which dock buttons show, which fold into More, and how far the docks under the player scroll.
  const win = await page.evaluate(() => `${window.innerWidth}x${window.innerHeight}`);
  return `${page.url()}, window ${win}; the ${theme} theme; ${listening ? "hearing what Save sends the engine" : "can't hear what Save sends (the steps check the files only)"}`;
});

await step("make the test media with ffmpeg", async () => {
  const dir = path.join(SHOTS, "media");
  fs.mkdirSync(dir, { recursive: true });
  for (const m of Object.values(MEDIA)) {
    m.file = path.join(dir, m.name);
    try {
      m.made = m.make(m.file);
    } catch (e) {
      throw new Error(`ffmpeg (${FFMPEG}) could not make ${m.name}: ${String(e?.stderr ?? e?.message ?? e).trim().split("\n")[0]}. Pass --ffmpeg or set RW_FFMPEG.`);
    }
    m.bytes = fs.statSync(m.file).size;
  }
  const motion = chk.motion(chk.greyFrames(FFMPEG, MEDIA.shaky.file));
  assert(motion >= 4, `the shaky clip hardly moves (${motion.toFixed(2)})`);
  return Object.values(MEDIA).map((m) => `${m.name} ${(m.bytes / 1024).toFixed(0)} KB`).join("; ") + `; the shaky clip's frame-to-frame motion is ${motion.toFixed(2)}`;
});

await step("New film > Make an empty film", async () => {
  if (!REAL) {
    return new Skipped("the preview's clip and LUT come with the sample film it opens, so the dry run stays on that film");
  }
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
  assert(fs.existsSync(filmPath), `the film's folder is not on disk: ${filmPath}`);
  await page.waitForFunction((name) => document.querySelector(".mb")?.textContent?.includes(name), FILM, { timeout: 10000 }).catch(() => {
    throw new Error("the title bar does not show the new film");
  });
  // Before anything goes on the film: nothing this run does may go to the film's real chat.
  const off = await aiSetsEachClipOff(
    page,
    async () => {
      await toStudio();
      await dock("Edit timeline", ".edtl, .edempty");
    },
    () => (REAL ? readFilmJson(path.join(filmPath, "film.json")) : page.evaluate((p) => window.__rwPreview.filmJson(p), filmPath)),
  );
  return `${filmPath}; ${off}`;
});

await step("drop the clips, the music and the .cube LUT on the Assets dock", async () => {
  await toStudio();
  await dropOnBin(Object.values(MEDIA));
  if (!REAL) return controlsOnly(`the bin lists all ${Object.keys(MEDIA).length} (the preview's mock engine; no asset index or files to check)`);
  const index = await invoke("assets_index", { path: filmPath });
  for (const m of Object.values(MEDIA)) {
    m.asset = index.assets.find((a) => a.file.endsWith(m.name));
    assert(m.asset, `the film's asset index has no ${m.name}`);
    assert(fs.existsSync(path.join(filmPath, m.asset.file)), `${m.asset.file} is not in the film's folder`);
  }
  return Object.values(MEDIA).map((m) => `${m.asset.file} (${m.asset.kind})`).join(", ");
});

/** What the Highlights wheel said after the drag (the next steps on that clip find it still set). */
let pushed = null;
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
  pushed = amount;
  const filter = await page.evaluate(() => document.querySelector(".stage video, video")?.style.filter ?? "");
  assert(/rw-grade/.test(filter), `the player does not preview the grade (its filter is "${filter}")`);
  const saved = await save(LOOK, "the graded clip");
  sentHas(saved, "the Highlights wheel", (e) => e.color?.gain?.b > e.color?.gain?.r);
  const sent = saved.edits ? `; Save sent gain ${JSON.stringify(saved.edits.color.gain)}` : "";
  if (!REAL) return controlsOnly(`the wheel says ${amount}, the player previews it${sent}; ${previewSave(saved)}`);
  const g = chk.checkGraded(FFMPEG, inFilm("look"), saved.file);
  return `the wheel says ${amount}${sent}; ${saved.rel}: frame 60 is ${g.diff.toFixed(1)} of 255 from the original on average, blue minus red up ${g.blue.toFixed(1)}`;
});

await step("the Scopes dock shows the waveform, vectorscope, RGB parade and histogram side by side, each read at the size its pane shows it, and the histogram drawn from the frame's levels", async () => {
  await dock("Look", `${LOOK} [data-pro-look]`);
  await dock("Scopes", `${SCOPES} [data-pane]`);
  // While the player plays the scopes are live (0.9.1): the player's own frame, which the page may
  // read only when rwmedia names the app's page (Access-Control-Allow-Origin).
  const play = page.locator('button.playb[aria-label="Play"]');
  if (await play.count()) await play.first().click();
  const live = await page
    .waitForFunction(
      (sel) => {
        const d = document.querySelector(sel);
        const sub = d?.querySelector(".dh .sub")?.textContent ?? "";
        if (d?.querySelector("canvas[data-live]")) return { live: true, sub };
        return /Updates when the player stops/.test(sub) ? { live: false, sub } : null;
      },
      SCOPES,
      { timeout: 10000 },
    )
    .then((h) => h.jsonValue())
    .catch(() => null);
  // ffmpeg's exact read is checked next: it shows once the player stops.
  const pause = page.locator('button.playb[aria-label="Pause"]');
  if (await pause.count()) await pause.first().click();
  assert(live, "within 10 s of Play the Scopes dock showed no live picture and said nothing");
  assert(live.live, `while playing the Scopes dock says "${live.sub}": the page may not read the player's frames (rwmedia's Access-Control-Allow-Origin)`);
  const d = page.locator(SCOPES);
  // The user's choices are theirs: put them back afterwards.
  const was = { count: await d.locator('[role="radio"][aria-checked="true"]').getAttribute("data-count"), kinds: await d.locator("[data-pane] select").evaluateAll((s) => s.map((x) => x.value)) };
  const ready = (kinds) =>
    page
      .waitForFunction(
        ([sel, kinds]) =>
          kinds.every((k, i) => {
            const el = document.querySelector(`${sel} [data-pane="${i}"] [data-scope-picture="${k}"]`);
            if (!el) return false;
            return el.tagName === "IMG" ? el.complete && el.naturalWidth > 0 : el.querySelectorAll("path[data-levels]").length === 4;
          }),
        [SCOPES, kinds],
        { timeout: 60000 },
      )
      .catch(async () => {
        const said = await d.locator(".dh .sub, .sc-empty, .sc-note").allTextContents();
        throw new Error(`no ${kinds.join(", ")} within 60 s; the dock says: ${said.join(" ").trim() || "nothing"}`);
      });
  const picture = (img) => {
    const r = img.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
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
    const marks = img.closest("[data-pane]").querySelectorAll("svg [data-target]").length;
    return { k: img.dataset.scopePicture, w: img.naturalWidth, h: img.naturalHeight, cw: Math.round(r.width * dpr), ch: Math.round(r.height * dpr), lit, marks, src: [...img.src].reduce((h, ch) => (h * 31 + ch.charCodeAt(0)) >>> 0, 7) };
  };
  const want = ["waveform", "vectorscope", "parade"];
  const pics = [];
  try {
    await d.locator('[role="radio"][data-count="3"]').click();
    for (let i = 0; i < 3; i++) await d.locator(`[data-pane="${i}"] select`).selectOption(want[i]);
    await ready(want);
    for (let i = 0; i < 3; i++) pics.push(await d.locator(`[data-pane="${i}"] img[data-scope-picture]`).evaluate(picture));
    await d.locator('[data-pane="2"] select').selectOption("histogram");
    await ready(["waveform", "vectorscope", "histogram"]);
    // Drawn by the dock from the levels: luma filled, red, green and blue as lines, across the frame, not flat.
    pics.push(
      await d.locator('[data-pane="2"] [data-scope-picture="histogram"]').evaluate((svg) => {
        const ch = [...svg.querySelectorAll("path[data-levels]")].map((p) => {
          const ys = p.getAttribute("d").replace(/^M/, "").replace(/Z$/, "").split("L").map((q) => Number(q.split(",")[1]));
          return { name: p.dataset.levels, points: ys.length, reach: Math.max(...ys) - Math.min(...ys) };
        });
        return { k: "histogram", drawn: ch, src: [...svg.innerHTML].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7) };
      }),
    );
  } finally {
    if (was.count) await d.locator(`[role="radio"][data-count="${was.count}"]`).click();
    for (let i = 0; i < was.kinds.length; i++) await d.locator(`[data-pane="${i}"] select`).selectOption(was.kinds[i]);
  }
  for (const p of pics) {
    if (p.drawn) {
      assert(p.drawn.map((c) => c.name).join(",") === "luma,red,green,blue" && p.drawn.every((c) => c.points >= 256 && c.reach > 10), `the histogram draws ${JSON.stringify(p.drawn)}`);
      continue;
    }
    assert(Math.abs(p.w - p.cw) <= 1 && Math.abs(p.h - p.ch) <= 1, `the ${p.k} is ${p.w}x${p.h} pixels, shown in ${p.cw}x${p.ch} device pixels: not read at the size it is shown`);
    assert(p.lit === null || (p.lit > 0.002 && p.lit < 0.9), `the ${p.k} is ${p.lit < 0.5 ? "blank" : "nearly all lit"} (${(p.lit * 100).toFixed(1)}% of it lit)`);
  }
  const v = pics.find((p) => p.k === "vectorscope");
  assert(v.w === v.h, "the vectorscope is not square");
  assert(v.marks === 6, `the vectorscope shows ${v.marks} target marks, not 6`);
  assert(new Set(pics.map((p) => p.src)).size === 4, "two of the four scopes are the same picture");
  const said = pics.map((p) => (p.drawn ? `histogram drawn (${p.drawn.map((c) => `${c.name} ${c.reach.toFixed(0)} px high`).join(", ")})` : `${p.k} ${p.w}x${p.h}${p.lit === null ? "" : `, ${(p.lit * 100).toFixed(1)}% lit`}`)).join("; ");
  return REAL ? `live while playing ("${live.sub}"), then ${said}; the dock back on ${was.count} (${was.kinds.slice(0, Number(was.count)).join(", ")})` : controlsOnly(`live while playing, then ${said} (the preview draws stand-in scopes in the browser; the app's come from ffmpeg)`);
});

/** What the Look dock shows of the clip's look: the Highlights wheel, the wheels group's mark, the note under the sliders, Reset look, the player's grade. */
const lookShown = () =>
  page.evaluate((L) => {
    const d = document.querySelector(L);
    const reset = [...(d?.querySelectorAll("button") ?? [])].find((b) => b.textContent.trim() === "Reset look");
    return {
      wheel: d?.querySelector('[aria-label="Highlights color"]')?.getAttribute("aria-valuetext") ?? null,
      marked: !!d?.querySelector('[data-group="wheels"] > summary .pp-set'),
      note: d?.querySelector(".frow > .faint")?.textContent?.trim() ?? "",
      reset: reset ? !reset.disabled : null,
      graded: /rw-grade/.test(document.querySelector(".stage video, video")?.style.filter ?? ""),
    };
  }, LOOK);
await step("back on the graded clip, Look shows the wheel it kept; Reset look, pick the dropped .cube LUT and save: red and blue are swapped in the saved file", async () => {
  await play("look");
  await dock("Look", `${LOOK} [data-pro-look]`);
  await group("wheels");
  let kept = "nothing was kept (the wheel step did not run)";
  if (pushed) {
    // 0.9.0 keeps a clip's Look in its settings file after Save (docs/SETTINGS.md, "A clip in Finish"),
    // so the wheel the drag step pushed is still on this clip and goes into its next save: Look has
    // to show it, not apply it unseen. Read once the clip's file is.
    await page
      .waitForFunction(([L, want]) => document.querySelector(`${L} [aria-label="Highlights color"]`)?.getAttribute("aria-valuetext") === want, [LOOK, pushed], { timeout: 10000 })
      .catch(() => {});
    const s = await lookShown();
    assert(s.wheel === pushed, `back on the clip, the Highlights wheel says ${s.wheel}, not the ${pushed} the clip's settings kept`);
    assert(await pinShows(LOOK, "color.gain"), "back on the clip, the Highlights wheel shows no pin, though it was set by hand");
    assert(s.marked, 'back on the clip, the Color wheels group has no "Changed" mark, though its wheel is set');
    assert(s.note && s.note !== "The original look", `back on the clip, Look says "${s.note}" with its wheel set`);
    assert(s.reset === true, "back on the clip, Reset look is greyed out with the wheel set");
    assert(s.graded, "back on the clip, the player does not preview the wheel it kept");
    kept = `back on the clip Look shows the wheel kept at ${s.wheel}, pinned, its group marked, "${s.note}", the player previewing it`;
  }
  // As a person does to start from the original before the LUT: Reset look, and every part of the look goes.
  const reset = page.locator(`${LOOK} button`, { hasText: /^\s*Reset look\s*$/ }).first();
  if (await reset.isEnabled()) await reset.click();
  await page
    .waitForFunction((L) => {
      const d = document.querySelector(L);
      return d?.querySelector('[aria-label="Highlights color"]')?.getAttribute("aria-valuetext") === "0%" && d.querySelector(".frow > .faint")?.textContent?.trim() === "The original look";
    }, LOOK, { timeout: 5000 })
    .catch(async () => {
      const s = await lookShown();
      throw new Error(`after Reset look the Highlights wheel says ${s.wheel} and Look says "${s.note}", not 0% and "The original look"`);
    });
  assert(!(await lookShown()).marked, 'after Reset look the Color wheels group is still marked "Changed"');
  const { select, want } = await lutToPick();
  await select.selectOption(want);
  const saved = await save(LOOK, "the clip with the LUT");
  sentHas(saved, "the LUT alone", (e) => e.color?.lut === want && ["r", "g", "b", "y"].every((k) => (e.color?.gain?.[k] ?? 0) === 0));
  if (!REAL) return controlsOnly(`${kept}; Reset look took it off; picked ${want}${want.endsWith(MEDIA.lut.name) ? " (the dropped one: the preview lists what was dropped)" : " (the preview's own LUT)"}${saved.edits ? `; Save sent color.lut "${saved.edits.color.lut}", gain ${JSON.stringify(saved.edits.color.gain)}` : ""}; ${previewSave(saved)}`);
  const s = chk.checkSwapped(FFMPEG, inFilm("look"), saved.file);
  return `${kept}; Reset look took it off; ${want}; ${saved.rel}: frame 60 is ${s.swapped.toFixed(1)} from the original with red and blue swapped, ${s.same.toFixed(1)} from the original`;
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

/* ------------------------------------------------------------ the privacy blur, frame by frame */
// Four rounds of 0.8.0's blur boxes left the face showing for a frame at a box's edge. A box set
// with "From here" and "To here" (Start / End at the playhead) must blur every frame on screen while
// it's on. The phone-style clip (30 fps with every 7th frame dropped, so the frame before each gap
// stays on screen for two frames' time) gets a box from inside a gap, where the frame before it is
// still showing, to the first frame after a later gap; the even 30 fps clip gets one on ordinary
// frames. Each is saved in Finish at 1x and at 0.5x with smooth slow motion, and the phone-style one
// is rendered on the edit at 1x; chk.checkBlurFrames reads every frame of each. The live preview's
// box is on at the frames From here and To here were pressed on, and off a step either side.

/** The boxes, in the player's steps from the start (Finish's are 1/60 s; the edit preview's are its 30 fps frames). */
const BLURS = [
  { key: "blurPhone", from: 69, to: 126, where: "next to dropped frames: from inside frame 34's gap (frame 33 still on screen) to frame 63, the first after frame 62's gap" },
  { key: "blurEven", from: 61, to: 121, where: "on ordinary frames: from the second half of frame 30 to the second half of frame 60" },
];
const EDIT_BLUR = { from: 34, to: 63, where: "edit frames 34 (dropped: frame 33 on screen) to 63 (the first after frame 62's gap)" };
const near = (a, b) => typeof a === "number" && Math.abs(a - b) < 0.002;
const secs = (t) => t.toFixed(3);

/**
 * The playhead to `n` steps from the start with the keys, as a person steps there: K first if the
 * player is playing (the edit's preview plays as soon as it is rendered, and the Edit dock's arrow
 * keys don't stop it, so the frame stepped to wouldn't hold), then Home, Shift+Right a second, Right
 * a step. On the edit, in the Edit dock.
 */
async function stepTo(n, per, edit) {
  await keysTo(edit);
  if (await playing()) {
    await page.keyboard.press("KeyK");
    await page.waitForFunction(() => document.querySelector(".stage video")?.paused !== false, null, { timeout: 3000 }).catch(() => {});
    assert(!(await playing()), "the player still plays after K");
  }
  await page.keyboard.press("Home");
  for (let i = 0; i < Math.floor(n / per); i++) await page.keyboard.press("Shift+ArrowRight");
  for (let i = 0; i < n % per; i++) await page.keyboard.press("ArrowRight");
}
/** The player's video is playing. */
const playing = () => page.evaluate(() => document.querySelector(".stage video")?.paused === false);
/** Where the keys go: the Edit dock's timeline on the edit, else the page (nothing focused that takes arrows). */
async function keysTo(edit) {
  if (edit) await page.locator(".edtl").focus();
  else await page.evaluate(() => document.activeElement instanceof HTMLElement && document.activeElement.blur());
}
/** The live preview's selected blur box: "on" (blurring), "off" (shown idle) or "not shown". */
const boxState = () =>
  page.evaluate(() => {
    const b = document.querySelector(".pp-blurs .pp-blur.sel");
    return b ? (b.classList.contains("idle") ? "off" : "on") : "not shown";
  });
async function boxIs(want, when) {
  await page.waitForFunction((w) => document.querySelector(".pp-blurs .pp-blur.sel")?.classList.contains("idle") === (w === "off"), want, { timeout: 3000 }).catch(() => {});
  const is = await boxState();
  assert(is === want, `the live preview's blur box is ${is} ${when}, not ${want}`);
}
/**
 * In the Look dock's Fix group: Blur box with the playhead at the start, then From here at step `from`
 * and To here at step `to`, the live box checked at each and a step either side. Returns the row's times.
 */
async function blurBox({ from, to }, per, edit = false) {
  await dock("Look", `${LOOK} [data-pro-look]`);
  const fix = await group("fix");
  const rows = fix.locator(".lyl-row");
  // The preview saves nothing, so its clip keeps the last box: removed first, as a person would (on the app a
  // clip put in the player starts from its original settings, so there is none).
  while (await rows.count()) await rows.first().locator(tipped("button", "=", "Remove")).click();
  const had = 0;
  await stepTo(0, per, edit);
  await fix.locator("button", { hasText: "Blur box" }).click();
  await page.waitForFunction(([s, n]) => document.querySelectorAll(`${s} [data-group="fix"] .lyl-row`).length === n, [LOOK, had + 1], { timeout: 5000 }).catch(() => {});
  assert((await rows.count()) === had + 1, `Blur box added no row to the Fix group (it lists ${await rows.count()})`);
  await stepTo(from, per, edit);
  const tc = edit ? [await edClock()] : [];
  await fix.locator(tipped("button", "=", "Start at the playhead")).click();
  await boxIs("on", "at its start, the frame From here was pressed on");
  await keysTo(edit);
  await page.keyboard.press("ArrowLeft");
  await boxIs("off", "a step before its start");
  await stepTo(to, per, edit);
  if (edit) tc.push(await edClock());
  await fix.locator(tipped("button", "=", "End at the playhead")).click();
  await boxIs("on", "at its end, the frame To here was pressed on");
  await keysTo(edit);
  await page.keyboard.press("ArrowRight");
  await boxIs("off", "a step after its end");
  const times = ((await rows.last().locator(".lyl-t").textContent()) ?? "").trim();
  return edit ? `${times} (From here at ${tc[0]}, To here at ${tc[1]} on the Edit dock's clock)` : times;
}
/** The Edit dock's timecode. */
const edClock = async () => ((await page.locator(".edcorner span").first().textContent().catch(() => null)) ?? "no clock").trim();

// The Finish step comes here, while the preview's player still shows its own clip: after the edit
// steps it shows the edit's preview, and the preview has no other clip to put back. The edit's blur
// step is the last but one.
await step("the privacy blur in Finish: a box set with From here and To here next to dropped frames, and one on ordinary frames, saved at 1x and at 0.5x smooth, blurs every frame on screen while it's on", async () => {
  const gapped = MEDIA.blurPhone.made;
  const has = (t) => gapped.some((x) => near(x, t));
  assert(has(33 / 30) && !has(34 / 30) && has(35 / 30) && !has(62 / 30) && has(63 / 30), `the phone-style clip's frames don't have the gaps the boxes are set by (${gapped.length} frames)`);
  const said = [];
  let last = null;
  for (const b of BLURS) {
    const src = MEDIA[b.key];
    for (const speed of [1, 0.5]) {
      await play(b.key);
      const times = await blurBox(b, 60);
      const fix = await group("fix");
      await fix.locator('select[aria-label="Speed"]').selectOption(String(speed));
      if (speed < 1) {
        const smooth = fix.locator("label.pp-check", { hasText: "Smooth slow motion" }).locator('input[type="checkbox"]');
        await smooth.check();
        assert(await smooth.isChecked(), "Smooth slow motion is not ticked after a click");
      }
      const what = `${src.name} at ${speed}x${speed < 1 ? " smooth" : ""}`;
      const saved = (last = await save(LOOK, `the blurred ${what}`));
      const box = saved.edits?.motion?.blur?.at(-1);
      const [start, end] = [b.from / 60, b.to / 60];
      sentHas(
        saved,
        `the blur box on ${what}`,
        (e) => e.motion?.blur?.length === 1 && near(box.start, start) && near(box.end, end) && (speed === 1 ? (e.motion.speed || 1) === 1 : e.motion.speed === speed && e.motion.smooth === true),
      );
      const sent = box ? `, Save sent ${secs(box.start)}-${secs(box.end)} s${speed < 1 ? ` at ${saved.edits.motion.speed}x, smooth ${saved.edits.motion.smooth}` : ""}` : "";
      if (!REAL) {
        said.push(`${what}: the row says ${times}, the live box on at both ends and off a step outside${sent}`);
        continue;
      }
      const r = chk.checkBlurFrames(FFMPEG, saved.file, { start: box?.start ?? start, end: box?.end ?? end, source: src.made, toBox: (t) => t * speed });
      said.push(`${what} (${b.where})${sent}: ${saved.rel}, ${r.on} of ${r.frames} frames on screen while the box is on, all blurred (sd ${r.sdOn.toFixed(1)} at most, sharp ones ${r.sdOff.toFixed(0)}+), ${r.before} blurred just before and ${r.after} just after`);
    }
  }
  if (!REAL) return controlsOnly(`${said.join("; ")}; ${previewSave(last)}`);
  return said.join("; ");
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
  if (!(await menuHas("Panels", "Edit timeline"))) return new Skipped("this build has no Edit dock (0.7.0's timeline), so it can't make an edit for the stems");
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
  // "Open from another editor" (the empty edit's button, else the header's) lists the film's timeline
  // files; it reads the folder as it opens.
  let item = null;
  for (let tries = 0; tries < 4 && !item; tries++) {
    const open = page.locator(".edempty button", { hasText: "Open from another editor" });
    if (await open.count()) await open.first().click();
    else await editAction("Open from another editor", "Open from another editor…");
    const entry = page.locator(".pop button, .pop [role=menuitem]", { hasText: OTIO }).first();
    if (await entry.count()) item = entry;
    else {
      await page.keyboard.press("Escape");
      await page.waitForTimeout(1000);
    }
  }
  assert(item, `the Edit dock's "Open from another editor" menu does not list ${OTIO}, which is in the film's folder`);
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
    await menu("Panels", "Audio mixer");
    await page.waitForSelector(MIXER, { state: "detached", timeout: 5000 }).catch(() => {});
    await dock("Audio mixer", `${MIXER} [data-pro-sound]`);
    assert(await row.waitFor({ timeout: 10000 }).then(() => true, () => false), "the Audio mixer shows no Stems row for an edit with Dialogue and Music tracks, even after it was opened again");
    notice("the Audio mixer showed the Stems row only after it was closed and opened again (it reads the edit's tracks when it opens, not when an edit is imported)");
  }
  const lists = ((await row.locator(".ell").first().textContent()) ?? "").trim();
  if (REAL) assert(/Dialogue/.test(lists) && /Music/.test(lists), `the Stems row says "${lists}"`);
  else {
    // No import in the dry run: the preview plans stems from its own sample edit, as the engine
    // plans them from edit/timeline.json, so the row must name that plan's stems.
    const want = await page.evaluate(async () => {
      const p = await window.__TAURI_INTERNALS__.invoke("film_stems_plan", { path: window.__rwPreview.timelinePath() });
      return p?.stems.map((s) => s.name.charAt(0).toUpperCase() + s.name.slice(1)).join(", ") ?? null;
    });
    assert(want, "the preview's sample edit plans no stems, so the dry run has nothing to export");
    assert(lists === `${want} from the edit`, `the Stems row says "${lists}", but the preview's edit plans ${want}`);
  }
  await row.locator("button", { hasText: "Export" }).click();
  await page.waitForFunction(() => /^Saved \d+ stems? in /.test(document.querySelector("[data-stems] .fnote2")?.textContent?.trim() ?? "") || /could not|isn't|no sound/i.test(document.querySelector("[data-stems] .fnote2")?.textContent ?? ""), null, { timeout: REAL ? 300000 : 20000 });
  const said = ((await row.locator(".fnote2").textContent()) ?? "").trim();
  const m = said.match(/^Saved \d+ stems? in (.+?): (.+)\.$/);
  assert(m, `the Stems row says "${said}"`);
  const [folder, names] = [m[1], m[2].split(", ")];
  if (!REAL) return controlsOnly(`"${lists}" (the preview's sample edit, as the engine plans it); the dock says "${said}" (the preview's fixed mock answer: no files)`);
  assert(names.includes("dialogue.wav") && names.includes("music.wav"), `the stems are ${names.join(", ")}, not dialogue.wav and music.wav`);
  const length = EDIT_SECONDS;
  const d = chk.checkStem(FFMPEG, path.join(filmPath, folder, "dialogue.wav"), { hz: TALK_HZ, other: MUSIC_HZ, length });
  const mu = chk.checkStem(FFMPEG, path.join(filmPath, folder, "music.wav"), { hz: MUSIC_HZ, other: TALK_HZ, length });
  return `${folder}: dialogue.wav ${d.codec} ${d.rate} Hz ${d.layout} ${d.seconds.toFixed(2)} s (${TALK_HZ} Hz ${d.mine.toFixed(3)}, ${MUSIC_HZ} Hz ${d.theirs.toFixed(4)}); music.wav ${mu.seconds.toFixed(2)} s (${MUSIC_HZ} Hz ${mu.mine.toFixed(3)}, ${TALK_HZ} Hz ${mu.theirs.toFixed(4)})`;
});

/* ------------------------------------------------------------ on the Edit timeline */

await step("on the edit: a clip with the dropped LUT, Stabilize 100% and Clean up 100%, rendered as H.264, has all three", async () => {
  if (!(await menuHas("Panels", "Edit timeline"))) return new Skipped("this build has no Edit dock");
  await toStudio();
  await dock("Edit timeline", ".edtl, .edempty");
  let vid;
  let snd;
  if (REAL) {
    // The fx clip and its sound alone on the edit, put there the way the film's chat writes the edit.
    if (!(await readEdit())?.timeline) {
      await page.locator(".edempty button", { hasText: "Empty edit" }).first().click();
      await editWhere(() => true, "an empty edit");
    }
    const doc = await readEdit();
    const v = doc.timeline.tracks.find((t) => t.kind === "video");
    const a = doc.timeline.tracks.find((t) => t.kind === "audio");
    assert(v && a, `the edit has no ${v ? "audio" : "video"} track to put the clip on`);
    const cut = { kind: "clip", source: MEDIA.fx.asset.file, in: 0, out: FX_SECONDS, at: 0, speed: 1 };
    [vid, snd] = ["fx-v", "fx-a"];
    writeEdit({
      ...doc.timeline,
      fps: 30,
      width: 1280,
      height: 720,
      markers: [],
      tracks: [{ ...v, muted: false, locked: false, items: [{ id: vid, ...cut, link: snd }] }, { ...a, muted: false, locked: false, items: [{ id: snd, ...cut, link: vid }] }],
    });
    await editWhere((tl, rev) => rev !== doc.revision && !!itemById(tl, vid), "the edit the chat wrote");
  } else {
    // The preview's sample edit: its first shot with its sound.
    const c = (await readEdit()).timeline.tracks.find((t) => t.kind === "video").items.find((i) => i.kind === "clip" && i.link);
    assert(c, "the preview's edit has no clip with its sound");
    [vid, snd] = [c.id, c.link];
  }
  await page.waitForSelector(`[data-item="${vid}"]`, { timeout: 15000 }).catch(() => {
    throw new Error(`the Edit dock does not show ${vid}`);
  });
  // The Look and Mixer tools work on the edit's clips while the player shows the edit's preview.
  await previewRender();
  await pickOnEdit(vid);
  onEditClip = { vid, snd };
  const takes = (sel, part) => editTakes(sel, part, part === "pic" ? vid : snd);
  // Look: the dropped LUT, then Stabilize at 100% in its Fix group.
  await dock("Look", `${LOOK} [data-pro-look]`);
  await takes(LOOK, "pic");
  const { select, want } = await lutToPick();
  await select.selectOption(want);
  await group("fix");
  const stab = await sliderToEnd(`${LOOK} [data-group="fix"] input[aria-label="Stabilize"]`);
  assert(stab === "100%", `Stabilize shows ${stab} after End`);
  // The Audio mixer: Clean up at 100% in its Voice group, on the clip's sound.
  await dock("Audio mixer", `${MIXER} [data-pro-sound]`);
  await takes(MIXER, "snd");
  await group("voice");
  const cleanup = await sliderToEnd(`${MIXER} [data-group="voice"] input[aria-label="Clean up"]`);
  assert(cleanup === "100%", `Clean up shows ${cleanup} after End`);
  // Each change goes into the edit (timeline_save), the picture's on the clip, the sound's on its sound.
  const has = (tl) => itemById(tl, vid)?.effects?.color?.lut === want && itemById(tl, vid)?.effects?.motion?.stabilize === 1 && itemById(tl, snd)?.effects?.audio?.cleanup === 1;
  await editWhere(has, "the LUT, Stabilize and Clean up").catch(async (e) => {
    const tl = (await readEdit())?.timeline;
    throw new Error(`${e.message}; ${vid}'s effects are ${JSON.stringify(itemById(tl, vid)?.effects ?? null).slice(0, 200)}, ${snd}'s ${JSON.stringify(itemById(tl, snd)?.effects?.audio ?? null)}`);
  });
  const done = await renderH264();
  const set = `${vid}: LUT ${want}, Stabilize ${stab}; ${snd}: Clean up ${cleanup}; all three in the edit; the preview on screen ${lastStage.box.join("x")} in a ${lastStage.stage} px stage (${lastStage.win} window)`;
  if (!REAL) return controlsOnly(`${set}; Export video > H.264 answered "${done.said}" (the preview's mock renders no file)`);
  const out = path.join(filmPath, done.rel);
  let r;
  try {
    r = chk.checkTimelineFx(FFMPEG, inFilm("fx"), out);
  } catch (e) {
    throw new Error(`${e.message}. ${set}; rendered to ${done.rel} in ${done.seconds.toFixed(1)} s`);
  }
  const m = (c) => `red ${c.r.toFixed(0)} blue ${c.b.toFixed(0)}`;
  return `${set}; ${done.rel} in ${done.seconds.toFixed(1)} s: colors ${m(r.lut.before)} -> ${m(r.lut.after)}; motion ${r.steady.shaky.toFixed(2)} -> ${r.steady.steady.toFixed(2)} (${Math.round((100 * r.steady.steady) / r.steady.shaky)}%); noise floor ${r.clean.before.floor.toFixed(1)} -> ${r.clean.after.floor.toFixed(1)} dBFS, ${r.clean.gain.toFixed(1)} dB further under the sound`;
});

/* ------------------------------------------------------------ what you set by hand stays yours */
// The owner's rule (ARCHITECTURE D17): the AI sets every setting; a value the user sets by hand stays theirs
// until they let the AI set it again. On the clip the last step put on the edit: Exposure in Look and
// Clean up in the Audio mixer set by hand; the film's chat then writes edit/timeline.json over
// Exposure and over Contrast, which nobody set by hand; "Let the AI set this"; "Let Auto choose".

const CHAT = { exposure: -0.5, contrast: 0.3, again: 0.25 };
let byHand = null;

await step("by hand on a timeline clip: Exposure in Look and Clean up in the Audio mixer are listed as set by hand in edit/timeline.json, and their pins show", async () => {
  if (!onEditClip) return new Skipped("no clip on the edit (the step before did not run)");
  const { vid, snd } = onEditClip;
  await pickOnEdit(vid);
  await dock("Look", `${LOOK} [data-pro-look]`);
  await editTakes(LOOK, "pic", vid);
  const exposure = sliderIn(LOOK, "Exposure");
  assert(!(await page.locator(`${LOOK} [data-byhand="exposure"]`).count()), "Exposure shows a pin before it was set by hand");
  await slideTo(exposure, 0.75);
  await dock("Audio mixer", `${MIXER} [data-pro-sound]`);
  await editTakes(MIXER, "snd", snd);
  await group("voice");
  await slideTo(sliderIn(MIXER, "Clean up"), 0.5);
  // The app saves each change into the edit; the file lists both paths on the clips they changed.
  const tl = await fileWhere((t) => chk.handOf(itemById(t, vid)).includes("exposure") && chk.handOf(itemById(t, snd)).includes("audio.cleanup"), "Exposure and Clean up listed as set by hand");
  const lv = chk.checkSetByHand(tl, vid, ["exposure"]);
  const la = chk.checkSetByHand(tl, snd, ["audio.cleanup"]);
  byHand = { exposure: chk.valueAt(itemById(tl, vid), "exposure"), cleanup: chk.valueAt(itemById(tl, snd), "audio.cleanup") };
  assert(Math.abs(byHand.exposure - CHAT.exposure) > 0.2 && Math.abs(byHand.exposure - CHAT.again) > 0.1, `Exposure set by hand is ${byHand.exposure}, too near the chat's values to tell apart`);
  for (const [sel, p] of [[LOOK, "exposure"], [MIXER, "audio.cleanup"]]) assert(await pinShows(sel, p), `no pin on ${p} in the ${sel === LOOK ? "Look dock" : "Audio mixer"}`);
  const said = `Exposure ${await shownValue(LOOK, "Exposure")} (${byHand.exposure}) and Clean up ${await shownValue(MIXER, "Clean up")} (${byHand.cleanup}); ${vid} lists ${JSON.stringify(lv)}, ${snd} ${JSON.stringify(la)}; both pins show`;
  return REAL ? `${said}, in ${path.join("edit", "timeline.json")}` : controlsOnly(`${said} (the preview's mock edit: no file)`);
});

let kept = null;
await step("the chat writes edit/timeline.json: Contrast (not set by hand) shows at once; Exposure (set by hand) is put back and the Look dock says it kept it", async () => {
  if (!byHand) return new Skipped("nothing was set by hand (the step before did not run)");
  const { vid } = onEditClip;
  await dock("Look", `${LOOK} [data-pro-look]`);
  const t0 = Date.now();
  await chatWrites(vid, { exposure: CHAT.exposure, contrast: CHAT.contrast });
  await page
    .waitForFunction(showsValue, [LOOK, "Contrast", "+30"], { timeout: 5000 })
    .catch(async () => {
      throw new Error(`5 s after the chat wrote Contrast 0.3 the Look dock shows Contrast ${await shownValue(LOOK, "Contrast")}`);
    });
  const showMs = Date.now() - t0;
  const contrast = `Contrast ${await shownValue(LOOK, "Contrast")} ${showMs} ms after the write`;
  kept = {};
  if (!REAL) return controlsOnly(`${contrast}; the preview's engine has no keeper to put the chat's Exposure back (te-ai-settings is in the engine), so the dock shows the chat's ${await shownValue(LOOK, "Exposure")}`);
  // The pinned value: the app's watcher puts it back in the file and the dock says so. Give it 10 s.
  const ask = { hand: byHand.exposure, chat: CHAT.exposure, label: "Exposure" };
  let s = null;
  for (const t1 = Date.now(); Date.now() - t1 < 10000; await page.waitForTimeout(250)) {
    const tl = await editFile().catch(() => null);
    if (!tl) continue;
    s = { tl, line: await keptLine(LOOK) };
    try {
      if (chk.keeperOutcome(tl, vid, "exposure", ask, s.line) === "kept") break;
    } catch {} // between states while the keeper works: look again
  }
  assert(s, `the app's ${path.join("edit", "timeline.json")} could not be read for 10 s after the chat's write`);
  // "none": nothing put it back (0.8.0 has the keeper, so that fails); anything between "kept" and
  // "none" throws in keeperOutcome with what it saw.
  if (chk.keeperOutcome(s.tl, vid, "exposure", ask, s.line) === "none") {
    throw new Error(`${contrast}; the chat's Exposure ${CHAT.exposure} stayed in the file and the dock shows ${await shownValue(LOOK, "Exposure")}, with no "Kept your" line: nothing kept the Exposure set by hand`);
  }
  chk.checkKept(s.tl, vid, { kept: { exposure: byHand.exposure }, taken: { contrast: CHAT.contrast } });
  assert(await pinShows(LOOK, "exposure"), "Exposure lost its pin when the app kept it");
  return `${contrast}; Exposure back to ${byHand.exposure} in the file, the dock shows ${await shownValue(LOOK, "Exposure")} and says "${s.line}"`;
});

await step('"Let the AI set this" on Exposure: the file drops it from the list and keeps its value; the chat\'s next Exposure stays', async () => {
  if (!kept) return new Skipped("the chat's write did not run (the step before did not run)");
  const { vid } = onEditClip;
  await dock("Look", `${LOOK} [data-pro-look]`);
  const before = chk.valueAt(itemById(await editFile(), vid), "exposure");
  const pin = page.locator(`${LOOK} [data-byhand="exposure"]`).first();
  await pin.scrollIntoViewIfNeeded();
  await pin.click();
  const item = page.locator('[role="menuitem"]', { hasText: "Let the AI set this" });
  await item.waitFor({ timeout: 3000 });
  await item.click();
  const tl = await fileWhere((t) => !chk.handOf(itemById(t, vid)).includes("exposure"), "Exposure off the list");
  chk.checkReleased(tl, vid, "exposure", before);
  await page.locator(`${LOOK} [data-byhand="exposure"]`).waitFor({ state: "detached", timeout: 3000 }).catch(() => {
    throw new Error("Exposure's pin still shows after Let the AI set this");
  });
  const released = `Exposure off ${vid}'s list at ${before}, its pin gone`;
  // The chat writes Exposure again: now it is the AI's to set, so its value stays.
  await chatWrites(vid, { exposure: CHAT.again });
  await page
    .waitForFunction(showsValue, [LOOK, "Exposure", "+0.25 EV"], { timeout: 5000 })
    .catch(async () => {
      throw new Error(`5 s after the chat wrote Exposure ${CHAT.again} the Look dock shows ${await shownValue(LOOK, "Exposure")}`);
    });
  // Given the time the keeper had in the step before, it leaves this one alone.
  await page.waitForTimeout(REAL ? 3000 : 300);
  const after = await editFile();
  assert(Math.abs(chk.valueAt(itemById(after, vid), "exposure") - CHAT.again) < 1e-9, `the chat's Exposure ${CHAT.again} did not stay: the file has ${chk.valueAt(itemById(after, vid), "exposure")}`);
  assert(!chk.handOf(itemById(after, vid)).includes("exposure"), "Exposure is listed as set by hand again after the chat's write");
  const line = await keptLine(LOOK);
  assert(!/Exposure/.test(line), `the Look dock says "${line}" about the chat's own Exposure`);
  const stayed = `the chat's Exposure ${CHAT.again} stayed (the dock shows ${await shownValue(LOOK, "Exposure")}, no "Kept your" line)`;
  if (!REAL) return controlsOnly(`${released}; ${stayed} (the preview's mock edit: no file)`);
  return `${released}; ${stayed}`;
});

await step('back in Auto, "Let Auto choose": no paths left in edit/timeline.json, every value as it was', async () => {
  if (!onEditClip) return new Skipped("no clip on the edit (an earlier step did not run)");
  const before = await editFile();
  const listed = before.tracks.flatMap((t) => t.items).reduce((k, it) => k + chk.handOf(it).length, 0);
  assert(listed > 0, "nothing is listed as set by hand before Let Auto choose (the earlier steps set Clean up, the LUT and Stabilize)");
  const auto = page.locator('[role="radio"]', { hasText: "AUTO" }).first();
  if ((await auto.getAttribute("aria-checked")) === "true") await page.locator('[role="radio"]', { hasText: "MANUAL" }).first().click();
  await auto.click();
  const q = page.locator(".relq");
  await q.waitFor({ timeout: 5000 }).catch(() => {
    throw new Error(`back in Auto with ${listed} value(s) set by hand, the studio asks nothing`);
  });
  const asked = ((await q.locator("span").first().textContent()) ?? "").replace(/\s+/g, " ").trim();
  await q.locator("button", { hasText: "Let Auto choose" }).click();
  const tl = await fileWhere((t) => t.tracks.flatMap((tr) => tr.items).every((it) => it.effects?.set_by_hand === undefined), "no path left");
  const went = chk.checkAllReleased(before, tl);
  await q.waitFor({ state: "detached", timeout: 3000 }).catch(() => {});
  const pins = await page.locator("[data-byhand]").count();
  assert(!pins, `${pins} pin(s) still show after Let Auto choose`);
  const said = `"${asked.slice(0, 90)}"; Let Auto choose took all ${went} path(s) off, every value as it was, no pin left`;
  return REAL ? said : controlsOnly(`${said} (the preview's mock edit: no file)`);
});

/* ------------------------------------------------------------ 0.8.0's own: a speed and its end, originals, files the chat made */

const INS = ".edins";
/** One write of edit/timeline.json by the chat, with values on several items (in the preview, its mock's writes, one a value). */
async function chatWritesAll(values) {
  if (!REAL) {
    for (const [id, v] of Object.entries(values)) for (const [p, x] of Object.entries(v)) await page.evaluate(([i, f, y]) => window.__rwPreview.chatWrites(i, f, y), [id, p, x]);
    return;
  }
  const tl = await editFile();
  for (const [id, v] of Object.entries(values)) {
    const it = itemById(tl, id);
    assert(it, `the edit file has no ${id} to write on`);
    for (const [p, x] of Object.entries(v)) setAt(it, p, x);
  }
  writeEdit(tl);
}
/** The preview's film (its mock engine's path), which its hooks for outside changes take. */
const previewFilm = () => page.evaluate(() => (window.__rwPreview.tray().calls ?? []).map((c) => c.args?.path).filter(Boolean).pop() ?? "");

await step("a speed set by hand in the Edit inspector and the end it trimmed: the chat writes 1x and a later end on both halves, unasked, and the app puts both back, the clip ending where the next one starts", async () => {
  if (!onEditClip) return new Skipped("no clip on the edit (an earlier step did not run)");
  const { vid, snd } = onEditClip;
  let tl = await editFile();
  const a = itemById(tl, vid);
  const trackOf = (id) => tl.tracks.find((t) => t.items.some((i) => i.id === id));
  let next;
  if (REAL) {
    // Another clip with its sound right after it, put on the edit as the chat writes it: at 0.5x the
    // clip and its sound would run into them, so the inspector trims both ends.
    next = "next-v";
    const cut = { kind: "clip", source: MEDIA.look.asset.file, in: 0, out: 2, at: endOf(a), speed: 1 };
    trackOf(vid).items.push({ id: next, ...cut, link: "next-a" });
    trackOf(snd).items.push({ id: "next-a", ...cut, link: next });
    writeEdit(tl);
    tl = await fileWhere((t) => !!itemById(t, next), "the clip the chat put after it");
    // A person sees the chat's clip before changing the speed. A change made before the app has loaded
    // the chat's write is refused as stale, by design ("your last change was not saved"), so wait for it.
    await page.waitForSelector(`[data-item="${next}"]`, { timeout: 15000 }).catch(() => {
      throw new Error(`the app doesn't show ${next} 15 s after the chat wrote it`);
    });
  } else {
    next = trackOf(vid).items.find((i) => i.id !== vid && Math.abs(i.at - endOf(a)) < 1e-6)?.id;
    assert(next, `the preview's edit has no clip right after ${vid}`);
  }
  const span = itemById(tl, next).at - a.at;
  const user = { speed: 0.5, out: a.in + span * 0.5 };
  const chat = { "item.speed": 1, "item.out": a.in + span * 0.75 };
  assert(a.speed === 1 && (a.out - a.in) / user.speed > span + 1e-6, `${vid} is at ${a.speed}x to ${a.out} s: at ${user.speed}x it would not reach ${next}, so nothing would be trimmed`);
  await pickOnEdit(vid, true);
  const speed = page.locator(`${INS} label.edf`, { hasText: "Speed" }).locator("select").first();
  await speed.waitFor({ timeout: 5000 }).catch(async () => {
    throw new Error(`with ${vid} picked alone the inspector shows no Speed: "${((await page.locator(INS).first().innerText().catch(() => "")) ?? "").replace(/\s+/g, " ").trim().slice(0, 160)}"`);
  });
  await speed.scrollIntoViewIfNeeded();
  await speed.selectOption(String(user.speed));
  tl = await fileWhere((t) => [vid, snd].every((id) => ["item.speed", "item.out"].every((p) => chk.handOf(itemById(t, id)).includes(p))), "the speed and the trimmed end listed as set by hand on both halves");
  chk.checkSpeedAndEnd(tl, [vid, snd], user, next);
  const set = `Speed ${user.speed}x on ${vid}: both halves trimmed to ${user.out} s, item.speed and item.out listed, ending where ${next} starts`;
  // The chat's write: 1x and a later end on both halves, which leaves a gap before the next clip.
  await chatWritesAll({ [vid]: chat, [snd]: chat });
  if (!REAL) {
    const now = await fileWhere((t) => itemById(t, vid).speed === 1, "the chat's 1x");
    return controlsOnly(`${set}; the chat's write shows at once (${vid} at ${itemById(now, vid).speed}x to ${itemById(now, vid).out} s); the preview's engine has no keeper to put the speed and end back (the installed 0.8.0 has)`);
  }
  let last = null;
  for (const t0 = Date.now(); Date.now() - t0 < 10000; await page.waitForTimeout(250)) {
    const now = await editFile().catch(() => null);
    if (!now) continue;
    const line = await keptLine(INS);
    try {
      const gap = chk.checkSpeedAndEnd(now, [vid, snd], user, next);
      assert(/Kept your .*Speed/.test(line), `the speed and end are back in the file, but the inspector ${line ? `says "${line}"` : "says nothing about keeping them"}`);
      return `${set}; the chat wrote 1x to ${chat["item.out"]} s on both halves (a ${(span * 0.25).toFixed(2)} s gap); both back at ${user.speed}x to ${user.out} s, ${Math.abs(gap) < 1e-6 ? "no gap" : `${gap.toFixed(3)} s apart`}; the inspector says "${line}"`;
    } catch (e) {
      last = e;
    }
  }
  throw new Error(`10 s after the chat's write: ${last?.message ?? "the edit file could not be read"}`);
});

const KEEP = { name: "rt080-keep.mp4", type: "video/mp4", seconds: 2 };
await step("originals: a clip dropped on the Assets dock is read-only with the bytes it arrived with; ffmpeg -y over it fails and leaves them; deleted from outside, the dock offers Put back, and it comes back whole and read-only", async () => {
  KEEP.file = path.join(SHOTS, "media", KEEP.name);
  chk.makeLookClip(FFMPEG, KEEP.file, KEEP.seconds, 660);
  await toStudio();
  await dropOnBin([KEEP]);
  const rel = await page.locator("[data-asset-bin] [data-asset]").evaluateAll((rows, nm) => rows.map((r) => r.getAttribute("data-asset")).find((x) => x.endsWith(nm)), KEEP.name);
  const tip = await page.locator(`[data-asset-bin] .arow[data-asset="${rel}"]`).first().getAttribute("data-tip");
  assert(/Read-only/.test(tip ?? ""), `the bin's row for ${rel} doesn't say it's read-only: "${tip}"`);
  let file = null;
  let id = null;
  let over = null;
  if (REAL) {
    const asset = (await invoke("assets_index", { path: filmPath })).assets.find((x) => x.file === rel);
    assert(asset, `the film's asset index has no ${rel}`);
    file = path.join(filmPath, rel);
    id = asset.id;
    assert(id === chk.sha256(KEEP.file), `${rel}'s id in the index is not the dropped file's SHA-256`);
    chk.checkOriginal(file, id);
    // The in-place clean-up a chat that ignores the settings reference would run.
    const r = spawnSync(FFMPEG, ["-hide_banner", "-v", "error", "-y", "-i", chk.plain(KEEP.file), "-af", "highpass=f=200", "-c:v", "copy", chk.plain(file)], { encoding: "utf8" });
    over = `ffmpeg -y over it: exit ${r.status}, "${(r.stderr ?? "").trim().split("\n").pop()}"`;
    assert(r.status !== 0, `ffmpeg -y over ${rel} succeeded`);
    chk.checkOriginal(file, id);
    // Deleted from outside, as a chat's rm -f or Node's unlink does it (both clear read-only first).
    fs.unlinkSync(file);
    assert(!fs.existsSync(file), `${rel} is still there after the delete`);
  } else {
    await page.evaluate(([f, r]) => window.__rwPreview.outsideChange(f, r, "deleted"), [await previewFilm(), rel]);
  }
  await refreshAssets();
  const row = page.locator(`[data-kept-file="${rel}"]`).first();
  await row.waitFor({ timeout: 15000 }).catch(() => {
    throw new Error(`the Assets dock doesn't list ${rel} as an original to put back`);
  });
  const state = await row.getAttribute("data-state");
  const listed = ((await row.innerText()) ?? "").replace(/\s+/g, " ").trim();
  assert(state === "deleted", `the dock lists ${rel} as ${state}, not deleted: "${listed}"`);
  await row.locator("[data-put-back]").click();
  await row.waitFor({ state: "detached", timeout: 15000 }).catch(() => {
    throw new Error(`${rel} is still listed after Put back`);
  });
  await page.waitForFunction((r) => !!document.querySelector(`[data-asset-bin] .arow[data-asset="${r}"]`), rel, { timeout: 15000 }).catch(() => {
    throw new Error(`the bin doesn't list ${rel} after Put back`);
  });
  const shown = `the bin's row says "${tip}"; deleted from outside, the dock listed "${listed}"; Put back took it off the list and the bin lists it again`;
  if (!REAL) return controlsOnly(`${shown} (the preview's mock engine: no file to hash, write over or delete)`);
  chk.checkOriginal(file, id);
  return `${rel} read-only, SHA-256 ${id.slice(0, 12)}... = the dropped file's; ${over}, the bytes as they were; ${shown}; back whole (the same SHA-256) and read-only`;
});

await step('the chat makes a new file from the clip\'s original and puts the clip on it: the Edit inspector says "Made by the chat from" the original, and Use the original puts both halves back on it', async () => {
  if (!onEditClip) return new Skipped("no clip on the edit (an earlier step did not run)");
  const { vid, snd } = onEditClip;
  const from = itemById(await editFile(), vid).source;
  const made = from.replace(/(\.[^./]+)$/, "-warm$1");
  const what = "Warmed the picture with ffmpeg's colorbalance, warmer than Warmth goes";
  if (REAL) {
    // As the settings reference tells the chat: a new file next to the original with the same timing,
    // its record beside it, and the clip and its sound put on it.
    execFileSync(FFMPEG, ["-hide_banner", "-v", "error", "-y", "-i", chk.plain(path.join(filmPath, from)), "-vf", "colorbalance=rs=0.3:gs=0.05:bs=-0.3", "-c:v", "libx264", "-preset", "veryfast", "-c:a", "copy", chk.plain(path.join(filmPath, made))]);
    fs.writeFileSync(path.join(filmPath, `${made}.made.json`), JSON.stringify({ from, what }, null, 2));
    await chatWritesAll({ [vid]: { "item.source": made }, [snd]: { "item.source": made } });
  } else {
    await page.evaluate(([i, f, o, w]) => window.__rwPreview.chatMakes(i, f, o, w), [vid, made, from, what]);
  }
  const before = await fileWhere((t) => itemById(t, vid)?.source === made && itemById(t, snd)?.source === made, "the clip and its sound on the chat's file");
  await pickOnEdit(vid, true);
  const note = page.locator(`${INS} .edmade`).first();
  await note.waitFor({ timeout: 10000 }).catch(async () => {
    const ins = ((await page.locator(INS).first().innerText().catch(() => "")) ?? "").replace(/\s+/g, " ").trim();
    throw new Error(`the inspector doesn't say the chat made ${path.basename(made)}: it shows "${ins.slice(0, 200)}"`);
  });
  const said = ((await note.locator(".ell").first().textContent()) ?? "").replace(/\s+/g, " ").trim();
  assert(said === `Made by the chat from ${path.basename(from)}: ${what}`, `the inspector says "${said}"`);
  await note.locator("button", { hasText: "Use the original" }).click();
  const after = await fileWhere((t) => itemById(t, vid)?.source === from && itemById(t, snd)?.source === from, "both halves back on the original");
  chk.checkOnOriginal(before, after, [vid, snd], from);
  await note.waitFor({ state: "detached", timeout: 5000 }).catch(() => {
    throw new Error("the inspector still says the chat made it after Use the original");
  });
  const done = `"${said}"; Use the original put ${vid} and ${snd} back on ${from}, item.source listed as set by hand, in and out as they were`;
  return REAL ? `${done}, in ${path.join("edit", "timeline.json")}` : controlsOnly(`${done} (the preview's mock edit and record: no file)`);
});

/* ------------------------------------------------------------ 0.7.0's render regressions, on 0.8.0 */

const PHONE = { name: "rt080-phone.mp4", type: "video/mp4", seconds: 3 };
await step("a portrait phone clip (stored landscape, display rotation 90) previews upright", async () => {
  if (!(await menuHas("Panels", "Edit timeline"))) return new Skipped("this build has no Edit dock");
  PHONE.file = path.join(SHOTS, "media", PHONE.name);
  fs.mkdirSync(path.dirname(PHONE.file), { recursive: true });
  const made = makePhoneClip(FFMPEG, PHONE.file, { seconds: PHONE.seconds });
  await toStudio();
  await dropOnBin([PHONE]);
  // A new edit from the film's assets, the phone clip among them, in a landscape edit.
  await dock("Edit timeline", ".edtl, .edempty");
  const before = (await readEdit())?.revision ?? null;
  if (await page.locator(".edempty").count()) await page.locator(".edempty button", { hasText: "From its assets" }).first().click();
  else {
    await editAction("New", "New edit…");
    await page.locator(".pop >> text=From the film's assets").first().click();
    {
      // 0.9.2: with an edit already there, Reelwright asks before it replaces it.
      const replaceOk = page.locator(".dlg button", { hasText: "Replace the edit" });
      if (await replaceOk.waitFor({ timeout: 700 }).then(() => true, () => false)) await replaceOk.click();
    }
  }
  const tl = await editWhere((_, rev) => rev !== before, "a new edit from the film's assets");
  if (!REAL) {
    await previewRender();
    return controlsOnly(`made ${PHONE.name} (stored ${made.stored}, display rotation ${made.rotation}), dropped it, New > From the film's assets, Preview; the preview's mock makes its edit from its own shots and renders no file, so no frame of the phone clip was checked`);
  }
  const clip = tl.tracks.filter((t) => t.kind === "video").flatMap((t) => t.items).find((i) => i.kind === "clip" && (i.source ?? "").endsWith(PHONE.name));
  assert(clip, `the new edit has no clip of ${PHONE.name}`);
  assert(tl.width > tl.height, `the edit is ${tl.width}x${tl.height}; an upright portrait clip is only pillarboxed in a landscape edit`);
  const file = await previewRender();
  // The preview's frame in the middle of the phone clip, counted at the render's own rate.
  const k = Math.round((clip.at + dur(clip) / 2) * (videoFps(FFMPEG, chk.plain(file)) ?? tl.fps));
  const png = saveFrame(file, k, path.join(SHOTS, `${String(n).padStart(2, "0")}-phone-preview-frame-${k}.png`));
  const where = `${PHONE.name} (stored ${made.stored}, display rotation ${made.rotation}) at ${clip.at.toFixed(2)}-${endOf(clip).toFixed(2)} s of a ${tl.width}x${tl.height} edit; ${path.basename(file)} frame ${k}${png ? ` (saved as ${path.basename(png)})` : ""}`;
  let r;
  try {
    r = checkUprightPortrait(FFMPEG, chk.plain(file), k);
  } catch (e) {
    throw new Error(`${e.message}. ${where}`);
  }
  return `${where}: black bars [${r.left}] and [${r.right}], red [${r.top}] above blue [${r.bottom}]`;
});

const LONG = { clips: 120, frames: 6, fps: 30, width: 1920, height: 1080, ceiling: 3 * 2 ** 30 };
/** The edit the chat would write: LONG.clips clips of LONG.frames frames, each with its linked sound, cut in turn from the look and talk clips. */
function longEdit(base) {
  const sources = [
    { file: MEDIA.look.asset.file, seconds: 4 },
    { file: MEDIA.talk.asset.file, seconds: EDIT_SECONDS },
  ];
  const { fps, frames: f } = LONG;
  const vs = [];
  const as = [];
  for (let k = 0; k < LONG.clips; k++) {
    const s = sources[k % sources.length];
    const room = s.seconds * fps - f - 2; // the frames a cut can start on
    const first = (k * 7 * f) % room;
    const cut = { kind: "clip", source: s.file, in: first / fps, out: (first + f) / fps, at: (k * f) / fps, speed: 1 };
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
  assert(doc?.timeline, "the film has no edit to start from");
  const tl = longEdit(doc.timeline);
  const frames = Math.round(Math.max(...tl.tracks.flatMap((t) => t.items.map(endOf))) * LONG.fps);
  writeEdit(tl);
  // The app's watcher looks twice a second; the dock reloads with the new edit.
  await editWhere((t, rev) => rev !== doc.revision && !!itemById(t, `long-v${LONG.clips - 1}`), "the edit the chat wrote");
  await page.waitForSelector('[data-item^="long-"]', { timeout: 15000 }).catch(() => {
    throw new Error("the Edit dock did not reload the edit the chat wrote");
  });
  // Export video > H.264 at the edit's 1920x1080, with every ffmpeg under the app watched.
  const watch = watchMemory({ root, name: "ffmpeg", everyMs: 250 });
  let mem = null;
  let done = null;
  try {
    await watch.ready;
    done = await renderH264();
  } finally {
    mem = await watch.stop();
  }
  const out = path.join(filmPath, done.rel);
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
    got = checkFrameCount(FFMPEG, chk.plain(out), frames);
  } catch (e) {
    problems.push(e.message);
  }
  const report = `${LONG.clips} clips of ${LONG.frames} frames with their sound, ${LONG.width}x${LONG.height} at ${LONG.fps} fps (${frames} frames): rendered to ${done.rel} in ${done.seconds.toFixed(1)} s; ffmpeg peak ${gb(mem.peak)} (by process: ${top || "none"}); ${got ?? "see above"} frames`;
  assert(!problems.length, `${problems.join("; ")}. ${report}`);
  return `${memNote}; ${report}`;
});

await step("the privacy blur on the edit: the phone-style clip with a box from inside a dropped frame's gap to the first frame after a later one, rendered as H.264 at 1x, blurs every frame on screen while it's on", async () => {
  if (!(await menuHas("Panels", "Edit timeline"))) return new Skipped("this build has no Edit dock");
  await toStudio();
  await dock("Edit timeline", ".edtl, .edempty");
  let vid;
  if (REAL) {
    // The phone-style clip and its sound alone on the edit, put there the way the film's chat writes the edit.
    if (!(await readEdit())?.timeline) {
      await page.locator(".edempty button", { hasText: "Empty edit" }).first().click();
      await editWhere(() => true, "an empty edit");
    }
    const doc = await readEdit();
    const v = doc.timeline.tracks.find((t) => t.kind === "video");
    const a = doc.timeline.tracks.find((t) => t.kind === "audio");
    assert(v && a, `the edit has no ${v ? "audio" : "video"} track to put the clip on`);
    const cut = { kind: "clip", source: MEDIA.blurPhone.asset.file, in: 0, out: BLUR_SECONDS, at: 0, speed: 1 };
    vid = "blur-v";
    writeEdit({
      ...doc.timeline,
      fps: 30,
      width: 1280,
      height: 720,
      markers: [],
      tracks: [{ ...v, muted: false, locked: false, items: [{ id: vid, ...cut, link: "blur-a" }] }, { ...a, muted: false, locked: false, items: [{ id: "blur-a", ...cut, link: vid }] }],
    });
    await editWhere((tl, rev) => rev !== doc.revision && !!itemById(tl, vid), "the edit the chat wrote");
  } else {
    // The preview's sample edit: its first shot with its sound, the box at the same frames from its start.
    const c = (await readEdit()).timeline.tracks.find((t) => t.kind === "video").items.find((i) => i.kind === "clip" && i.link);
    assert(c, "the preview's edit has no clip with its sound");
    vid = c.id;
  }
  await page.waitForSelector(`[data-item="${vid}"]`, { timeout: 15000 }).catch(() => {
    throw new Error(`the Edit dock does not show ${vid}`);
  });
  await previewRender();
  await pickOnEdit(vid);
  await dock("Look", `${LOOK} [data-pro-look]`);
  await editTakes(LOOK, "pic", vid);
  const fps = (await readEdit()).timeline.fps || 30;
  const clip0 = itemById((await readEdit()).timeline, vid);
  const lead = Math.round(clip0.at * fps);
  assert(dur(clip0) * fps >= EDIT_BLUR.to + 2, `${vid} is ${dur(clip0).toFixed(2)} s, too short for a box to frame ${EDIT_BLUR.to}`);
  const times = await blurBox({ from: lead + EDIT_BLUR.from, to: lead + EDIT_BLUR.to }, fps, true);
  // The box is in the clip's own time: in + (edit time - at) x speed.
  const sp = clip0.speed || 1;
  const toClip = (n) => clip0.in + ((lead + n) / fps - clip0.at) * sp;
  const want = [toClip(EDIT_BLUR.from), toClip(EDIT_BLUR.to)];
  const boxOf = (t) => itemById(t, vid)?.effects?.motion?.blur ?? [];
  const tl = await editWhere((t) => boxOf(t).length === 1 && near(boxOf(t)[0].start, want[0]) && near(boxOf(t)[0].end, want[1]), "the box From here and To here set").catch(async (e) => {
    const t = (await readEdit()).timeline;
    const it = itemById(t, vid);
    const shown = boxOf(t).map((b) => `${secs(b.start)}-${secs(b.end)}`).join(", ") || "none";
    throw new Error(`${e.message}: the edit has ${shown} on ${vid}, not ${secs(want[0])}-${secs(want[1])} of the clip (${EDIT_BLUR.where}); ${vid} is at ${it?.at} s, ${it?.in}-${it?.out} s of ${it?.source} at ${it?.speed}x; the row says ${times}`);
  });
  const clip = itemById(tl, vid);
  const box = boxOf(tl)[0];
  const done = await renderH264();
  const set = `${vid}: the row says ${times}, the live box on at both ends and off a step outside; the edit has it at ${secs(box.start)}-${secs(box.end)} s of the clip`;
  if (!REAL) return controlsOnly(`${set}; Export video > H.264 answered "${done.said}" (the preview's mock renders no file)`);
  const out = path.join(filmPath, done.rel);
  const r = chk.checkBlurFrames(FFMPEG, out, { start: box.start, end: box.end, source: MEDIA.blurPhone.made, toBox: (t) => clip.in + (t - clip.at) * sp });
  return `${set}; ${done.rel} in ${done.seconds.toFixed(1)} s: ${r.on} of ${r.frames} frames on screen while the box is on, all blurred (sd ${r.sdOn.toFixed(1)} at most, sharp ones ${r.sdOff.toFixed(0)}+), ${r.before} blurred just before and ${r.after} just after`;
});

await step("no script errors in the app during the run", async () => {
  assert(!pageErrors.length, `${pageErrors.length} error(s): ${pageErrors.slice(0, 3).join(" | ")}`);
  return "";
});

summary(results.some((r) => r.result === "waiting") ? "passed, with steps waiting" : "passed");
const ran = results.filter((r) => r.result === "pass").length;
const ctrl = results.filter((r) => r.result === "controls only");
const skipped = results.filter((r) => r.result === "skipped");
const waiting = results.filter((r) => r.result === "waiting");
const parts = [
  waiting.length && `${waiting.length} WAITING on ${[...new Set(waiting.map((r) => r.on))].join(", ")} (steps ${waiting.map((r) => r.step).join(", ")}): not passes`,
  ctrl.length && `${ctrl.length} on the controls only (steps ${ctrl.map((r) => r.step).join(", ")})`,
  skipped.length && `${skipped.length} skipped (steps ${skipped.map((r) => r.step).join(", ")})`,
  notes.length && `${notes.length} note(s) above`,
].filter(Boolean);
const head = ctrl.length || skipped.length || waiting.length ? `${ran} STEPS PASSED IN FULL` : `ALL ${ran} STEPS PASSED`;
console.log(`\n${head}${parts.length ? `; ${parts.join("; ")}` : ""}. ${REAL ? `The film ${FILM} is in the Library (${filmPath}); ` : ""}screenshots and realtest080.json in ${SHOTS}`);
if (!REAL && (ctrl.length || skipped.length)) {
  // A dry run on the preview names what is left for the installed app, step by step.
  console.log("\nLeft for the installed 0.8.0 (the same run without --preview checks these in full):");
  for (const r of [...ctrl, ...skipped].sort((x, y) => x.step - y.step)) {
    console.log(`  ${String(r.step).padStart(2, "0")} ${r.name}${r.result === "skipped" ? ` (skipped here: ${r.note ?? "--skip"})` : ""}`);
  }
}
await finish(waiting.length ? 3 : 0); // 3: nothing failed, but a step waits on work not in this build
