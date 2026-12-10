// Real-app check for Reelwright 0.8.2's delete of the film open here. It drives the INSTALLED app through
// WebView2's DevTools port with Playwright, as realtest080.mjs does, clicking and pressing keys the way a person
// does, and stops at the first failure.
//
// Start the app with its DevTools port open (PowerShell):
//   $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333"
//   Start-Process "$env:LOCALAPPDATA\Reelwright\reelwright.exe"
// then, from the repository:
//   node tools/realtest/realtest082.mjs <screenshots folder> --ffmpeg <ffmpeg.exe>
//
// The steps:
//   - make a 30 s test clip with ffmpeg (a moving test picture with a 440 Hz tone);
//   - File > New film > Make an empty film, twice ("realtest-082-<time>-a" and "-b"); the one the Library lists
//     second is opened from the Library, the clip dropped on its Assets dock, picked in the Scenes dock and played;
//     Play is pressed straight after the pick, inside the app's own 0.3 s start of it, and the clip has to keep
//     playing (0.8.2's start toggled the player, so that Play stopped a few frames in; fixed in 0.8.3);
//   - with the clip playing, Ctrl+L to the Library, both films picked and deleted: the dialog names the other film
//     first and the open one second, so the open one is closed only when its turn comes, right before it moves.
//     The delete takes films in the Library's order, newest edit first, and the clip's drop made the open film the
//     newest; so before each delete the other film's folder is given a time a minute ahead, as a chat still working
//     in that film leaves it. The dialog's own order is read; the delete with Keep the rest needs the open one second.
//     Both folders leave the Library for the Windows Recycle Bin (its own list names them, deleted from the
//     Library's folder), neither is left in a .rw-recycle- stage, the notice says both moved, and no film is open;
//   - two more films the same way ("-c" and "-d"), the second one open with the clip playing, deleted the same way,
//     but the page holds the delete's word to close the open film, as a close still on its way does (every event
//     reaches the page through __TAURI_INTERNALS__.callbacks, whose get the step wraps: nothing else is held), and
//     Keep the rest is pressed while the delete waits for it. The delete stops in under 4 s (it would wait 10 s for
//     the app), the notice says 1 of 2 went, the first film is in the Recycle Bin, and the open one stays in the
//     Library, on disk and open. The held word, handed over after, leaves it open.
// A screenshot of every step goes to the folder, with realtest082.json. The kept film stays in the Library, open;
// delete it there afterwards. The other three are in the Recycle Bin.
//
// Options (each also as an environment variable), as in realtest080.mjs:
//   --ffmpeg <path>   RW_FFMPEG     ffmpeg for the test clip (default: ffmpeg on PATH)
//   --cdp <url>       RW_CDP        the app's DevTools address (default http://127.0.0.1:9333)
//   --preview <url>                 dry run against the browser preview (the vite dev server, with ?clip=1) in
//                                   headless Edge, on its sample Library: no New film; the last two films of the
//                                   grid are deleted, then the two before them, the second of each open. The
//                                   preview plays its own clip, and only in the film it opens with, so it starts
//                                   over for each delete with ?film= naming that one; its mock moves no folders, so
//                                   a step whose check is on the disk or the Recycle Bin says CTRL (controls only)
//                                   instead of PASS. What shows on screen is checked as on the app
//   --size <WxH>                    the window for --preview (default 1600x1000)
//   --theme <dark|light>            the theme for --preview (default: the app's first-run dark)
//   --skip <step>                   skip a step by its number or a word of its name; repeatable
//   RW_PLAYWRIGHT                   a node_modules folder that holds playwright
//   RW_BROWSER                      the browser channel for --preview (default msedge)
// Exit code: 0 every step passed (or checked the controls only, or was skipped); 1 a step failed; 2 a wrong argument.
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { makeLookClip } from "./checks080.mjs";
import { skips } from "./steps.mjs";

/* ------------------------------------------------------------ arguments */

function usage(problem) {
  console.error(`realtest082: ${problem}\nUsage: node tools/realtest/realtest082.mjs <screenshots folder> [--ffmpeg <path>] [--cdp <url>] [--preview <url> [--size <WxH>] [--theme <dark|light>]] [--skip <step>]...`);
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
const CLIP = { name: "rt082-play.mp4", type: "video/mp4", seconds: 30 };
const WAIT_LIMIT_MS = 10000; // how long the delete waits for the app to close the film open here
const results = [];
const pageErrors = [];
let browser = null;
let page = null;
let n = 0;
const started = Date.now();

function summary(outcome) {
  const doc = { outcome, mode: REAL ? `installed app over ${CDP}` : `preview at ${PREVIEW}`, stamp, steps: results, pageErrors };
  fs.writeFileSync(path.join(SHOTS, "realtest082.json"), JSON.stringify(doc, null, 2));
}
async function finish(code) {
  // A browser launched for --preview is closed; the installed app is only disconnected from.
  if (PREVIEW && browser) await browser.close().catch(() => {});
  process.exit(code);
}
/** A step's answer when it can't run here. */
class Skipped {
  constructor(why) {
    this.why = why;
  }
}
/** A dry run's pass on what shows on screen: the preview's mock moves no folders, so the disk check did not run. */
class ControlsOnly {
  constructor(note) {
    this.note = note;
  }
}
const controlsOnly = (note) => new ControlsOnly(note);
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
      console.log(`CTRL ${id} ${name}: ${note.note} [controls only: the preview moves no folders, so this step's disk check did not run]`);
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
const scanned = async () => (await invoke("library_scan")).films;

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
/** A selector on an element's tooltip text (the app moves every `title` into `data-tip`). */
const tipped = (sel, op, text) => `${sel}:is([data-tip${op}${JSON.stringify(text)}], [title${op}${JSON.stringify(text)}])`;
const playerReady = () =>
  page.waitForFunction(() => {
    const v = document.querySelector(".stage video, video");
    return !!v && v.readyState >= 2 && v.videoWidth > 0;
  }, null, { timeout: 30000 });

/** The status bar's notices last 6 s: every one from here on is kept, so a step can read the one a delete left. */
const watchNotices = () =>
  page.evaluate(() => {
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
const lastNotice = () => page.evaluate(() => window.__rwtNotices?.at(-1) ?? "");

/** Drops a file on the Assets dock's bin as a drag from Explorer does, then waits until the bin lists it. */
async function dropOnBin(m) {
  await dock("Assets", "[data-asset-bin]");
  const file = { name: m.name, type: m.type, b64: fs.readFileSync(m.file).toString("base64") };
  const dt = await page.evaluateHandle((f) => {
    const t = new DataTransfer();
    const bin = atob(f.b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    t.items.add(new File([bytes], f.name, { type: f.type }));
    return t;
  }, file);
  const bin = page.locator("[data-asset-bin]");
  await bin.dispatchEvent("dragover", { dataTransfer: dt });
  await bin.dispatchEvent("drop", { dataTransfer: dt });
  // The real app probes the file, makes its poster and listens for speech: allow a while.
  await page
    .waitForFunction((nm) => [...document.querySelectorAll("[data-asset-bin] [data-asset]")].some((r) => r.getAttribute("data-asset").endsWith(nm)), m.name, { timeout: REAL ? 240000 : 10000 })
    .catch(async () => {
      const listed = await page.locator("[data-asset-bin] [data-asset]").evaluateAll((rows) => rows.map((r) => r.getAttribute("data-asset")));
      throw new Error(`the bin lists ${listed.join(", ") || "nothing"}, not ${m.name}; the latest notice: "${await lastNotice()}"`);
    });
}

/** Puts the dropped clip in the player from the Scenes dock (its work files), as a person does. Returns when the pick landed. */
async function pickInScenes(rel) {
  await dock("Scenes", '[data-dock="scenes"]');
  const row = () => page.locator(`[data-dock="scenes"] ${tipped(".sclip", "^=", `${rel} `)}`).first();
  for (const deadline = Date.now() + 15000; !(await row().count()); ) {
    const work = page.locator('[data-dock="scenes"] .sclip.work');
    if ((await work.count()) && /Work files/.test((await work.textContent()) ?? "")) {
      await work.click();
      continue;
    }
    assert(Date.now() < deadline, `${rel} is not in the Scenes dock`);
    await page.waitForTimeout(300);
  }
  await row().click();
  await page.waitForFunction((s) => !!document.querySelector(s), `[data-dock="scenes"] ${tipped(".sclip.on", "^=", `${rel} `)}`, { timeout: 10000 });
  return Date.now();
}

/** The app's own start of a clip picked in the Scenes dock comes this long after the pick (studio/SessionClips.tsx). */
const PICK_START_MS = 300;
/**
 * Presses the player's Play and waits until the clip plays: its time moves on by half a second. Given when a clip
 * was just picked in the Scenes dock (`pickedAt`), Play is pressed straight away, inside the app's own start of the
 * pick, as a person who picks and presses Play does: 0.8.2's start toggled the player, so that Play stopped a few
 * frames in (0.8.3 fixes it). Returns where the clip is, and how long after the pick Play was pressed.
 */
async function playClip(pickedAt = 0) {
  const btn = page.locator("button.playb");
  let pressMs = null;
  if (pickedAt) {
    await btn.waitFor({ timeout: 10000 });
    const label = await btn.getAttribute("aria-label");
    assert(label === "Play", `the clip was already playing ${Date.now() - pickedAt} ms after the pick, before Play could be pressed, so this run can't show that Play straight after a pick keeps playing`);
    await btn.click();
    pressMs = Date.now() - pickedAt;
    assert(pressMs < PICK_START_MS, `Play was pressed ${pressMs} ms after the pick, after the app's own start at ${PICK_START_MS} ms, so this run can't show that Play straight after a pick keeps playing`);
    await playerReady();
  } else {
    await playerReady();
    await btn.waitFor({ timeout: 10000 });
    if ((await btn.getAttribute("aria-label")) === "Play") await btn.click();
  }
  const from = await page.evaluate(() => document.querySelector(".stage video, video")?.currentTime ?? 0);
  await page
    .waitForFunction((t0) => {
      const v = document.querySelector(".stage video, video");
      return !!v && !v.paused && v.currentTime > t0 + 0.5;
    }, from, { timeout: 15000 })
    .catch(async () => {
      const at = await page.evaluate(() => {
        const v = document.querySelector(".stage video, video");
        return v ? `${v.paused ? "paused" : "playing"} at ${v.currentTime.toFixed(2)} s` : "no video";
      });
      throw new Error(`the clip doesn't play after Play${pressMs === null ? "" : ` pressed ${pressMs} ms after the pick`}: the player's video is ${at}`);
    });
  return { at: await page.evaluate(() => document.querySelector(".stage video, video").currentTime), pressMs };
}

/* --- the Library */

const grid = () => page.locator(".pgrid");
const card = (name) => page.locator(".pgrid div.pc").filter({ has: page.locator(".nm", { hasText: new RegExp(`^${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}$`) }) });
/** The film open here, as the title bar's Back to button names it in the Library ("" with no film open). */
const backTo = async () => ((await page.locator("[data-back]").count()) ? (await page.locator("[data-back] b").innerText()).trim() : "");
async function toLibrary() {
  if (!(await grid().count())) await page.keyboard.press("Control+l");
  await page.waitForSelector(".pgrid div.pc .nm", { timeout: 15000 });
}
async function openFromLibrary(name) {
  await toLibrary();
  const c = card(name);
  assert((await c.count()) === 1, `the Library shows ${await c.count()} cards named ${name} (a search, a filter or a folded group can hide one)`);
  await c.dblclick();
  await page.waitForFunction(() => !document.querySelector(".pgrid"), null, { timeout: 15000 });
}
/** The two films in the order the Library lists them, which is the order the delete takes them in. */
async function inDeleteOrder(names) {
  const films = await scanned();
  const found = names.map((nm) => films.findIndex((f) => f.name === nm));
  found.forEach((i, k) => assert(i >= 0, `the Library has no film named ${names[k]}`));
  return found[0] < found[1] ? [...names] : [names[1], names[0]];
}

const dialog = () => page.locator('[role="dialog"]');
const keep = () => dialog().locator("[data-confirm-keep]");
const move = () => dialog().locator(".pbn");

/**
 * The Library lists films by their last edit, newest first (rw_studio::library: the latest time on a film's folder
 * and on what's directly in it), and a delete takes them in the Library's order. The clip dropped on the open film
 * made it the newest, so a delete would take it first. `name`'s folder is given a time a minute ahead, as a chat
 * still working in that film leaves it, so it's the newer one and the open film comes second (a minute, so the open
 * film can't overtake it while the app leaves the Studio).
 */
async function newerThanTheOpenOne(name) {
  const f = (await scanned()).find((x) => x.name === name);
  assert(f, `the Library has no film named ${name}`);
  const t = new Date(Date.now() + 60000);
  fs.utimesSync(f.path, t, t);
}

/**
 * From the Studio, with the clip playing: Ctrl+L to the Library, the two films picked (the open one second) and
 * deleted. The dialog must name exactly these two before Move is pressed: nothing else can go. It names them in the
 * Library's order; with `openSecond`, the open film (`second`) must be the one it names second, else Keep is pressed.
 * Returns how long it took from leaving the player to pressing Move, and the order the dialog named them in.
 */
async function deleteBoth(first, second, before = async () => {}, openSecond = false) {
  if (REAL) await newerThanTheOpenOne(first);
  const left = Date.now();
  await toLibrary();
  // The Library reads the films again as it opens: wait (a while at most, as a sorted column can hold the grid's
  // order) until it lists the newer film first, so the delete isn't asked of the order from before.
  if (REAL)
    await page
      .waitForFunction(
        ([a, b]) => {
          const n = [...document.querySelectorAll(".pgrid div.pc .nm")].map((e) => e.textContent.trim());
          return n.indexOf(a) >= 0 && n.indexOf(a) < n.indexOf(b);
        },
        [first, second],
        { timeout: 10000 },
      )
      .catch(() => {});
  await grid().click({ position: { x: 2, y: 2 } });
  for (const [i, nm] of [first, second].entries()) {
    const c = card(nm);
    assert((await c.count()) === 1, `the Library shows ${await c.count()} cards named ${nm}`);
    await c.click({ modifiers: i ? ["Control"] : [] });
  }
  await page.keyboard.press("Delete");
  await dialog().waitFor({ timeout: 10000 });
  const title = (await dialog().locator(".dt").innerText()).trim();
  const text = (await dialog().innerText()).replace(/\s+/g, " ");
  const names = (a, b) => `"${a}", "${b}": their folders go to the Windows Recycle Bin`;
  const order = [[first, second], [second, first]].find(([a, b]) => text.includes(names(a, b)));
  if (!/^Delete 2 films\?/.test(title) || !order) {
    await keep().click().catch(() => {});
    throw new Error(`the delete's dialog asks ${JSON.stringify(title)} and says ${JSON.stringify(text.slice(0, 240))}, not ${names(first, second)} (in either order); Keep it was pressed`);
  }
  if (openSecond && order[1] !== second) {
    await keep().click().catch(() => {});
    throw new Error(`the delete's dialog names the open film ${second} first (${names(...order)}), so it would wait for it before anything moved; Keep it was pressed`);
  }
  await before();
  await move().click();
  return { ms: Date.now() - left, order };
}

/**
 * Holds the page's copy of the delete's word to close the film open here, as a close still on its way does: every
 * event reaches the page through __TAURI_INTERNALS__.callbacks, in the installed app as in the preview, so its get
 * hands back a stand-in that keeps that one word until letGo(). Nothing else is held.
 */
const holdCloseWord = () =>
  page.evaluate(() => {
    const map = window.__TAURI_INTERNALS__.callbacks;
    window.__rwHeld = [];
    map.get = function (id) {
      const cb = Map.prototype.get.call(this, id);
      return cb && ((data) => (data?.event === "library-recycle-closing" ? window.__rwHeld.push(() => cb(data)) : cb(data)));
    };
    return Object.prototype.hasOwnProperty.call(map, "get");
  });
const heldWords = () => page.evaluate(() => window.__rwHeld?.length ?? 0);
const letGo = () =>
  page.evaluate(() => {
    delete window.__TAURI_INTERNALS__.callbacks.get;
    for (const f of (window.__rwHeld ?? []).splice(0)) f();
  });

/* --- the disk and the Recycle Bin (installed app only) */

/** The Windows Recycle Bin's own list: the items with these names, and the folder each was deleted from. */
function inRecycleBin(names) {
  const ps =
    "$ErrorActionPreference = 'Stop'; $want = $env:RT082_NAMES -split '\\|'; " +
    "$bin = (New-Object -ComObject Shell.Application).NameSpace(10); " +
    "ConvertTo-Json -Compress -InputObject @($bin.Items() | Where-Object { $want -contains $_.Name } | " +
    "ForEach-Object { [pscustomobject]@{ name = $_.Name; from = [string]$_.ExtendedProperty('System.Recycle.DeletedFrom') } })";
  const out = execFileSync("powershell", ["-NoProfile", "-NonInteractive", "-Command", ps], { env: { ...process.env, RT082_NAMES: names.join("|") }, encoding: "utf8" }).trim();
  return out ? [].concat(JSON.parse(out)) : [];
}
const samePath = (a, b) => path.resolve(a).toLowerCase() === path.resolve(b).toLowerCase();
/** That the films' folders left the Library for the Recycle Bin, deleted from the Library's folder, and none was left in a stage. */
function wentToRecycleBin(films, root) {
  for (const f of films) assert(!fs.existsSync(f.path), `${f.path} is still on disk`);
  const bin = inRecycleBin(films.map((f) => f.name));
  for (const f of films) {
    const items = bin.filter((b) => b.name === f.name);
    assert(items.length === 1, `the Recycle Bin lists ${items.length} items named ${f.name}`);
    // The app moves a film into a sealed .rw-recycle-* stage beside it before the Recycle Bin takes it (since 0.4.3),
    // so the Recycle Bin may say it was deleted from that stage. Every film is in a project since 0.9.2: the folder
    // it was deleted from is its project's, inside the Library.
    const from = items[0].from;
    const home = path.dirname(f.path);
    const staged = path.basename(from).startsWith(".rw-recycle-") && samePath(path.dirname(from), home);
    assert(samePath(from, home) || staged, `${f.name} was deleted from ${from}, not its folder ${home} or a stage in it`);
    assert(samePath(home, root) || samePath(path.dirname(home), root), `${f.name} was in ${home}, outside the Library's ${root}`);
  }
  // A film whose stage rename went through but whose move to the Recycle Bin didn't is left in .rw-recycle-*.
  const homes = [...new Set(films.map((f) => path.dirname(f.path)))];
  for (const [home, d] of homes.flatMap((h) => fs.readdirSync(h).filter((x) => x.startsWith(".rw-recycle-")).map((x) => [h, x]))) {
    const stage = path.join(home, d);
    // An older delete's stage (from before this run) is not this run's to judge.
    const made = (() => {
      try {
        return fs.statSync(stage).mtimeMs;
      } catch {
        return 0;
      }
    })();
    if (made < started - 60000) continue;
    let inside;
    try {
      inside = fs.readdirSync(stage);
    } catch (e) {
      throw new Error(`the stage ${stage} made during this run can't be read (${e.code}): a film may be sealed in it`);
    }
    for (const f of films) assert(!inside.includes(f.name), `${f.name} is left in the stage ${stage}`);
  }
  return `${films.map((f) => f.name).join(" and ")} in the Recycle Bin, deleted from ${[...new Set(films.map((f) => path.dirname(f.path)))].join(" and ")}`;
}

/* ------------------------------------------------------------ the run */

console.log(`realtest082: ${REAL ? `the installed app at ${CDP}` : `the preview at ${PREVIEW} (dry run)`}; screenshots in ${SHOTS}`);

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
    // The preview's mock shows every shot as /preview-clip.mp4, which app/public doesn't carry (it is git-ignored):
    // serve the copy committed for app/tests, as realtest080 does.
    const clip = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "app", "tests", "fixtures", "preview-clip.mp4");
    if (fs.existsSync(clip)) await ctx.route("**/preview-clip.mp4", (route) => route.fulfill({ path: clip, contentType: "video/mp4" }));
    page = await ctx.newPage();
    await page.goto(PREVIEW);
  }
  page.on("pageerror", (e) => pageErrors.push(String(e?.message ?? e)));
  await page.waitForSelector("[data-menu], [data-screen=setup]", { timeout: 30000 });
  assert(!(await page.locator("[data-screen=setup]").count()), "the app is showing its setup screen; finish setup in the app first");
  for (let i = 0; i < 3 && (await page.locator(".dlg").count()); i++) await page.keyboard.press("Escape");
  await watchNotices();
  const held = await holdCloseWord();
  await letGo();
  assert(held, "the page's event callbacks can't be held here, so the Keep the rest step can't run");
  const theme = (await page.evaluate(() => document.documentElement.classList.contains("dark"))) ? "dark" : "light";
  const win = await page.evaluate(() => `${window.innerWidth}x${window.innerHeight}`);
  return `${page.url()}, window ${win}; the ${theme} theme`;
});

await step("make the test clip with ffmpeg", async () => {
  const dir = path.join(SHOTS, "media");
  fs.mkdirSync(dir, { recursive: true });
  CLIP.file = path.join(dir, CLIP.name);
  try {
    makeLookClip(FFMPEG, CLIP.file, CLIP.seconds, 440);
  } catch (e) {
    throw new Error(`ffmpeg (${FFMPEG}) could not make ${CLIP.name}: ${String(e?.stderr ?? e?.message ?? e).trim().split("\n")[0]}. Pass --ffmpeg or set RW_FFMPEG.`);
  }
  return `${CLIP.name}, ${CLIP.seconds} s, ${(fs.statSync(CLIP.file).size / 1024).toFixed(0)} KB`;
});

/**
 * Two films for one delete: on the app, made with New film > Make an empty film; in the preview, from the end of
 * its sample Library (the films at its start include one being made, which can't be deleted): the last two for the
 * first delete, the two before them for the second. Returns them in the delete's order, the second to be opened.
 */
let previewPairs = 0;
async function twoFilms(tags) {
  if (!REAL) {
    await toLibrary();
    const all = (await page.locator(".pgrid div.pc .nm").allInnerTexts()).map((s) => s.trim());
    const end = all.length - 2 * previewPairs++;
    assert(end - 2 >= 2, `the preview's Library shows ${all.length} films, too few for this delete`);
    return inDeleteOrder(all.slice(end - 2, end));
  }
  const names = tags.map((t) => `realtest-082-${stamp}-${t}`);
  for (const name of names) {
    await menu("File", "New film");
    const dlg = page.locator('.dlg[aria-label="New film"]');
    await dlg.waitFor({ timeout: 10000 });
    await dlg.locator('input[aria-label="Film name"]').fill(name);
    await dlg.locator("button", { hasText: "Make an empty film" }).click();
    await page.waitForFunction(() => !document.querySelector('.dlg[aria-label="New film"]'), null, { timeout: 15000 });
    const f = (await scanned()).find((x) => x.name === name);
    assert(f && fs.existsSync(f.path), `the Library has no film named ${name} on disk`);
  }
  return inDeleteOrder(names);
}
/** Opens the second film from the Library, drops the clip on its Assets dock, picks it in the Scenes dock and plays it. */
async function openAndPlay(second) {
  if (!REAL) {
    // The preview plays its clip only in the film it opens with: it starts over with that film open.
    const u = new URL(PREVIEW);
    u.searchParams.set("clip", "1");
    u.searchParams.set("film", second);
    await page.goto(u.toString());
    await page.waitForSelector("[data-menu]", { timeout: 30000 });
    await watchNotices();
  } else await openFromLibrary(second);
  await page.waitForFunction((nm) => document.querySelector(".mb")?.textContent?.includes(nm), second, { timeout: 10000 }).catch(() => {
    throw new Error(`the title bar doesn't show ${second} after opening it`);
  });
  await dropOnBin(CLIP);
  if (REAL) {
    const f = (await scanned()).find((x) => x.name === second);
    const asset = (await invoke("assets_index", { path: f.path })).assets.find((a) => a.file.endsWith(CLIP.name));
    assert(asset, `${second}'s asset index has no ${CLIP.name}`);
    assert(fs.existsSync(path.join(f.path, asset.file)), `${asset.file} is not in ${f.path}`);
    const { at, pressMs } = await playClip(await pickInScenes(asset.file));
    return `${asset.file} playing in ${second}, at ${at.toFixed(1)} s (Play pressed ${pressMs} ms after the pick)`;
  }
  const { at } = await playClip();
  return `the bin lists ${CLIP.name} (the preview's mock); the preview's own clip playing in ${second}, at ${at.toFixed(1)} s`;
}

let pair = [];
let pairFilms = [];
let root = "";
await step("two films, the one the Library lists second open with a clip playing in its player", async () => {
  pair = await twoFilms(["a", "b"]);
  const scan = await invoke("library_scan");
  root = scan.root;
  pairFilms = pair.map((nm) => scan.films.find((f) => f.name === nm));
  const playing = await openAndPlay(pair[1]);
  return `${pair[0]}, then ${pair[1]}; ${playing}`;
});

await step("deleted with the clip playing: both go to the Recycle Bin, the open one closed in its turn", async () => {
  const before = REAL ? 0 : (await page.evaluate(() => window.__rwPreview.recycled())).length;
  const { ms, order } = await deleteBoth(pair[0], pair[1]);
  await dialog().waitFor({ state: "detached", timeout: REAL ? 120000 : 15000 });
  await page.waitForTimeout(500);
  const told = await lastNotice();
  assert(told.startsWith("Moved 2 films to the Recycle Bin."), `the notice says ${JSON.stringify(told)}`);
  const left = (await scanned()).map((f) => f.name);
  for (const nm of pair) assert(!left.includes(nm), `${nm} is still in the Library`);
  assert((await backTo()) === "", `the title bar says Back to ${JSON.stringify(await backTo())} after the open film went`);
  const said = `the dialog named ${order[0]}, then ${order[1]}; Move pressed ${ms} ms after leaving the player; "${told}"; no film open`;
  if (!REAL) {
    const went = (await page.evaluate(() => window.__rwPreview.recycled())).length - before;
    assert(went === 2, `${went} films went to the preview's Recycle Bin`);
    return controlsOnly(`${said}; the preview's mock moved both`);
  }
  return `${said}; ${wentToRecycleBin(pairFilms, root)}`;
});

await step("two more films, the second open with a clip playing in its player", async () => {
  pair = await twoFilms(["c", "d"]);
  const scan = await invoke("library_scan");
  pairFilms = pair.map((nm) => scan.films.find((f) => f.name === nm));
  const playing = await openAndPlay(pair[1]);
  return `${pair[0]}, then ${pair[1]}; ${playing}`;
});

await step("Keep the rest pressed while the delete waits for the open film to close: it stops at once, and the open film stays, open, even when the word to close it comes after", async () => {
  const before = REAL ? 0 : (await page.evaluate(() => window.__rwPreview.recycled())).length;
  const [first, open] = pair;
  try {
    const { ms } = await deleteBoth(first, open, holdCloseWord, true);
    await page.waitForFunction(() => (window.__rwHeld?.length ?? 0) > 0, null, { timeout: REAL ? 120000 : 15000 }).catch(async () => {
      throw new Error(`the delete never asked to close ${open}${(await dialog().count()) ? "" : ` (it ended: "${await lastNotice()}")`}`);
    });
    assert((await backTo()) === open, `${open} closed before the word to close it reached the page`);
    assert(/Keep the rest/.test((await keep().innerText()).trim()) && (await keep().isEnabled()), "Keep the rest can't be pressed while the delete waits");
    await page.waitForTimeout(300);
    const pressed = Date.now();
    await keep().click();
    await dialog().waitFor({ state: "detached", timeout: WAIT_LIMIT_MS + 20000 });
    const took = Date.now() - pressed;
    const late = await heldWords();
    await letGo();
    await page.waitForTimeout(1000);
    assert(took < 4000, `the delete went on ${took} ms after Keep the rest (it waits ${WAIT_LIMIT_MS / 1000} s for the app)`);
    assert(late === 1, `${late} words to close ${open} were held`);
    const told = await lastNotice();
    assert(
      told === "Delete stopped. 1 of 2 films went to the Recycle Bin. The other one stays in the Library. You can put them back from the Recycle Bin until it is emptied.",
      `the notice says ${JSON.stringify(told)}`,
    );
    const left = (await scanned()).map((f) => f.name);
    assert(!left.includes(first), `${first} is still in the Library`);
    assert(left.includes(open), `${open} left the Library though Keep the rest was pressed before it moved`);
    assert((await backTo()) === open, `${open} isn't open after the late word to close it (the title bar says Back to ${JSON.stringify(await backTo())})`);
    const said = `Move pressed ${ms} ms after leaving the player; Keep the rest ended the wait ${took} ms later; "${told}"; ${open} still open after the late word`;
    if (!REAL) {
      const went = (await page.evaluate(() => window.__rwPreview.recycled())).length - before;
      assert(went === 1, `${went} films went to the preview's Recycle Bin`);
      return controlsOnly(`${said}; the preview's mock moved ${first}`);
    }
    const kept = pairFilms[1];
    assert(fs.existsSync(kept.path), `${kept.path} is not on disk`);
    assert(inRecycleBin([open]).length === 0, `${open} is in the Recycle Bin`);
    return `${said}; ${wentToRecycleBin([pairFilms[0]], root)}; ${kept.path} on disk`;
  } finally {
    await letGo().catch(() => {});
  }
});

// TODO (0.8.3, row lead-083-bin-restore): once its fix lands, a step that puts one of the deleted films back from the
// Recycle Bin (the Shell's Restore) and finds it in the Library under its own name.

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
].filter(Boolean);
const head = ctrl.length || skipped.length ? `${ran} STEPS PASSED IN FULL` : `ALL ${ran} STEPS PASSED`;
console.log(`\n${head}${parts.length ? `; ${parts.join("; ")}` : ""}. ${REAL ? `${pair[1]} stays in the Library, open; ` : ""}screenshots and realtest082.json in ${SHOTS}`);
if (!REAL && (ctrl.length || skipped.length)) {
  console.log("\nLeft for the installed 0.8.2 (the same run without --preview checks these in full):");
  for (const r of [...ctrl, ...skipped].sort((x, y) => x.step - y.step)) {
    console.log(`  ${String(r.step).padStart(2, "0")} ${r.name}${r.result === "skipped" ? ` (skipped here: ${r.note ?? "--skip"})` : ""}`);
  }
}
await finish(0);
