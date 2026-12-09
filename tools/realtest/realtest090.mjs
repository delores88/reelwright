// Real-app check for Reelwright 0.9.0's camera recorder. It drives the INSTALLED app through
// WebView2's DevTools port with Playwright, clicking the way a person does, and checks the file the
// app saves with ffmpeg. It stops at the first failure and prints that step.
//
// Start the app with its DevTools port open, and (if wanted) WebView2's fake camera and microphone
// (PowerShell):
//   $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9333 --use-fake-device-for-media-stream"
//   Start-Process "$env:LOCALAPPDATA\Reelwright\reelwright.exe"
// then, from the repository:
//   node tools/realtest/realtest090.mjs <screenshots folder> --ffmpeg <ffmpeg.exe>
//
// The camera: WebView2's fake camera when the app lists one (fake_device_0), else a synthetic one
// made in the page: a picture that flashes white for 100 ms on each whole second of an
// AudioContext's clock, and a microphone that beeps (1 kHz, 50 ms) on the same seconds, so the
// saved file's sound and picture can be lined up. --camera real records the computer's own camera
// (it must be allowed in Windows' privacy settings; the script never changes them).
//
// The steps: New film > Just make the folder ("realtest-090-<time>"); an edit with a 20 s title,
// written to edit/timeline.json as the film's chat writes it; the playhead moved to about 5 s on
// the Edit dock's ruler; Tools > Record the camera or screen; the camera's live preview shows; Record
// for 10 s, then Stop. Then:
//   - the take is an MP4 in the film's assets/recordings;
//   - edit/timeline.json has it on a new Camera track at the playhead, its sound on a new Camera
//     voice track, linked;
//   - it plays: ffmpeg decodes every frame and the sound without an error, and the Assets dock
//     lists it;
//   - it is constant frame rate: every frame 1/fps after the one before, about 10 s long;
//   - with the synthetic camera, the beeps are within 60 ms of the flashes (the file's A/V sync).
// A screenshot of every step goes to the folder, with realtest090.json. The film stays in the
// Library to look at; delete it there afterwards. A screen take is not driven here: Windows'
// picker that it opens is not part of the page, so a person chooses in it.
//
// Options (each also as an environment variable):
//   --ffmpeg <path>   RW_FFMPEG     ffmpeg for the checks (default: ffmpeg on PATH)
//   --cdp <url>       RW_CDP        the app's DevTools address (default http://127.0.0.1:9333)
//   --camera <fake|synthetic|real>  which camera (default: fake when the app lists it, else synthetic)
//   --seconds <n>                   how long to record (default 10)
//   --preview <url>                 dry run against the browser preview (the vite dev server) in
//                                   headless Edge with Chromium's fake camera. The preview has no
//                                   engine: it keeps no file, so the file checks say CTRL (controls
//                                   only) and the edit is the preview's pretend one
//   --theme <dark|light>            the theme for --preview (default: the app's first-run dark)
//   RW_PLAYWRIGHT                   a node_modules folder that holds playwright
//   RW_BROWSER                      the browser channel for --preview (default msedge)
// Exit code: 0 every step passed (or checked the controls only); 1 a step failed; 2 a wrong argument.
import { createRequire } from "node:module";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

/* ------------------------------------------------------------ arguments */

function usage(problem) {
  console.error(`realtest090: ${problem}\nUsage: node tools/realtest/realtest090.mjs <screenshots folder> [--ffmpeg <path>] [--cdp <url>] [--camera fake|synthetic|real] [--seconds <n>] [--preview <url> [--theme dark|light]]`);
  process.exit(2);
}
const flags = {};
const rest = [];
for (let i = 2; i < process.argv.length; i++) {
  const a = process.argv[i];
  if (["--ffmpeg", "--cdp", "--camera", "--seconds", "--preview", "--theme"].includes(a)) {
    const v = process.argv[++i];
    if (v === undefined) usage(`${a} needs a value`);
    flags[a.slice(2)] = v;
  } else if (a.startsWith("--")) usage(`unknown option ${a}`);
  else rest.push(a);
}
if (rest.length !== 1) usage("give one folder for the screenshots");
if (flags.camera && !["fake", "synthetic", "real"].includes(flags.camera)) usage(`--camera is fake, synthetic or real, not ${flags.camera}`);
if (flags.theme && !flags.preview) usage("--theme is for --preview; the installed app keeps its own theme");
const SHOTS = path.resolve(rest[0]);
const FFMPEG = flags.ffmpeg ?? process.env.RW_FFMPEG ?? "ffmpeg";
const CDP = flags.cdp ?? process.env.RW_CDP ?? "http://127.0.0.1:9333";
const PREVIEW = flags.preview ?? null;
const REAL = !PREVIEW;
const SECONDS = Number(flags.seconds ?? 10);
if (!(SECONDS >= 2 && SECONDS <= 600)) usage("--seconds is 2..600");
fs.mkdirSync(SHOTS, { recursive: true });
const pw = process.env.RW_PLAYWRIGHT ? createRequire(path.join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");

/* ------------------------------------------------------------ steps */

const stamp = new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
const FILM = `realtest-090-${stamp}`;
const results = [];
const pageErrors = [];
let browser = null;
let page = null;
let filmPath = null;
let camera = null;
let n = 0;
class ControlsOnly {
  constructor(note) {
    this.note = note;
  }
}
const controlsOnly = (note) => new ControlsOnly(note);
function summary(outcome) {
  fs.writeFileSync(path.join(SHOTS, "realtest090.json"), JSON.stringify({ outcome, mode: REAL ? `installed app over ${CDP}` : `preview at ${PREVIEW}`, film: FILM, filmPath, camera, steps: results, pageErrors }, null, 2));
}
async function finish(code) {
  if (PREVIEW && browser) await browser.close().catch(() => {});
  process.exit(code);
}
async function step(name, fn) {
  n++;
  const id = String(n).padStart(2, "0");
  const slug = name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 50);
  const t0 = Date.now();
  try {
    const note = (await fn()) ?? "";
    if (page) await page.screenshot({ path: path.join(SHOTS, `${id}-${slug}.png`) }).catch(() => {});
    if (note instanceof ControlsOnly) {
      results.push({ step: n, name, result: "controls only", ms: Date.now() - t0, note: note.note });
      console.log(`CTRL ${id} ${name}: ${note.note} [controls only: the preview keeps no file]`);
      return;
    }
    results.push({ step: n, name, result: "pass", ms: Date.now() - t0, note });
    console.log(`PASS ${id} ${name}${note ? `: ${note}` : ""}`);
  } catch (e) {
    const shot = path.join(SHOTS, `${id}-${slug}-FAILED.png`);
    if (page) await page.screenshot({ path: shot }).catch(() => {});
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

/* ------------------------------------------------------------ helpers */

/** The engine's own commands. Used to read, never to act. */
const invoke = (cmd, args = {}) => page.evaluate(([c, a]) => window.__TAURI_INTERNALS__.invoke(c, a), [cmd, args]);
async function menu(name, item) {
  await page.locator(`button[data-menu="${name}"]`).click();
  const entry = page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: item }).first();
  if (!(await entry.count())) {
    await page.keyboard.press("Escape");
    throw new Error(`the ${name} menu has no "${item}"`);
  }
  await entry.click();
}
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
/** The edit as the app's engine has it: edit/timeline.json on disk, or the preview's pretend edit. */
const edit = async () => (REAL ? JSON.parse(fs.readFileSync(path.join(filmPath, "edit", "timeline.json"), "utf8")) : page.evaluate(() => window.__rwPreview.timeline()));
const ff = (args, opts = {}) => spawnSync(FFMPEG, args, { maxBuffer: 1 << 28, ...opts });
/** Each frame's time and mean brightness (16x9 grey), from ffmpeg's showinfo. */
function frames(file) {
  const r = ff(["-v", "info", "-i", file, "-map", "0:v:0", "-vf", "scale=16:9,format=gray,showinfo", "-f", "rawvideo", "-"]);
  const pts = [...String(r.stderr).matchAll(/pts_time:([\d.]+)/g)].map((m) => Number(m[1]));
  const means = [];
  for (let k = 0; k + 144 <= r.stdout.length; k += 144) means.push(r.stdout.subarray(k, k + 144).reduce((a, b) => a + b, 0) / 144);
  return pts.slice(0, means.length).map((t, i) => ({ t, y: means[i] }));
}
function beeps(file) {
  const r = ff(["-v", "error", "-i", file, "-vn", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"]);
  const s = new Int16Array(r.stdout.buffer, r.stdout.byteOffset, Math.floor(r.stdout.length / 2));
  const out = [];
  let last = -1;
  for (let i = 0; i < s.length; i++) if (Math.abs(s[i]) > 3000 && (last < 0 || i - last > 24000)) out.push(i / 48000), (last = i);
  return out;
}
const median = (xs) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)];

/** The synthetic camera and microphone, put in the page in place of the real ones. */
const SYNTHETIC = () => {
  const ac = new AudioContext();
  const c = Object.assign(document.createElement("canvas"), { width: 1280, height: 720 });
  setInterval(() => {
    const t = ac.currentTime;
    const g = c.getContext("2d");
    g.fillStyle = t - Math.floor(t) < 0.1 ? "#fff" : "#000";
    g.fillRect(0, 0, c.width, c.height);
  }, 4);
  const video = c.captureStream(30).getVideoTracks()[0];
  const dest = ac.createMediaStreamDestination();
  const start = Math.ceil(ac.currentTime);
  for (let s = start; s < start + 1800; s++) {
    const o = ac.createOscillator();
    o.frequency.value = 1000;
    o.connect(dest);
    o.start(s);
    o.stop(s + 0.05);
  }
  const mic = dest.stream.getAudioTracks()[0];
  const md = navigator.mediaDevices;
  md.getUserMedia = async (want) => (void ac.resume(), new MediaStream([...(want?.video ? [video.clone()] : []), ...(want?.audio ? [mic.clone()] : [])]));
  md.enumerateDevices = async () => [
    { kind: "videoinput", label: "Synthetic camera", deviceId: "synthetic-camera", groupId: "synthetic" },
    { kind: "audioinput", label: "Synthetic microphone", deviceId: "synthetic-microphone", groupId: "synthetic" },
  ];
  return true;
};

/* ------------------------------------------------------------ the run */

let take = null;
let playhead = 0;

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
    browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true, args: ["--use-fake-device-for-media-stream", "--use-fake-ui-for-media-stream", "--autoplay-policy=no-user-gesture-required"] });
    const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 }, permissions: ["camera", "microphone"] });
    await ctx.addInitScript((theme) => localStorage.setItem("reelwright.window.v1", JSON.stringify({ onboarded: true, view: "studio", mode: "manual", ...(theme ? { theme } : {}), open: { auto: ["edit"], manual: ["edit"] } })), flags.theme ?? null);
    page = await ctx.newPage();
    await page.goto(PREVIEW);
  }
  page.on("pageerror", (e) => pageErrors.push(String(e?.message ?? e)));
  await page.waitForSelector("[data-menu], [data-screen=setup]", { timeout: 30000 });
  assert(!(await page.locator("[data-screen=setup]").count()), "the app is showing its setup screen; finish setup in the app first");
  for (let i = 0; i < 3 && (await page.locator(".dlg").count()); i++) await page.keyboard.press("Escape");
  const theme = (await page.evaluate(() => document.documentElement.classList.contains("dark"))) ? "dark" : "light";
  return `${page.url()}; the ${theme} theme`;
});

await step("New film > Just make the folder", async () => {
  if (!REAL) {
    filmPath = await page.evaluate(() => window.__rwPreview.timelinePath?.() ?? null);
    return controlsOnly("the dry run stays on the preview's sample film");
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
  return filmPath;
});

await step("an edit with a 20 s title, written as the chat writes it; the playhead at about 5 s", async () => {
  await toStudio();
  if (REAL) {
    const tl = {
      version: 1, fps: 30, width: 1920, height: 1080, sample_rate: 48000, markers: [],
      tracks: [
        { id: "V1", kind: "video", name: "V1", items: [{ id: "t1", kind: "title", text: "Realtest 0.9.0", sub: "", style: "title", pos: "mc", at: 0, duration: 20, anim: "none" }] },
        { id: "A1", kind: "audio", name: "A1", items: [] },
      ],
    };
    fs.mkdirSync(path.join(filmPath, "edit"), { recursive: true });
    fs.writeFileSync(path.join(filmPath, "edit", "timeline.json"), JSON.stringify(tl, null, 2));
  }
  await dock("Edit timeline", ".edtl, .edempty");
  await page.waitForSelector(".edruler", { timeout: 20000 });
  // Seconds to pixels from an item whose place the edit gives: its box's left is its start, its width its length.
  const first = await edit();
  const it = first.tracks.flatMap((t) => t.items).find((i) => i.kind === "title" || i.kind === "clip");
  assert(it, "the edit has no item to measure the ruler by");
  const box = await page.locator(`[data-item="${it.id}"]`).boundingBox();
  assert(box, `item ${it.id} isn't drawn on the timeline`);
  const len = it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration;
  const pps = box.width / len;
  const zero = box.x - it.at * pps;
  const r = await page.locator(".edruler").first().boundingBox();
  await page.mouse.click(zero + 5 * pps, r.y + r.height / 2);
  const line = await page.locator(".edph").first().boundingBox();
  playhead = (line.x + line.width / 2 - zero) / pps;
  assert(Math.abs(playhead - 5) < 0.5, `the playhead is at ${playhead.toFixed(2)} s after a click at 5 s`);
  return `playhead about ${playhead.toFixed(2)} s (${pps.toFixed(1)} px a second)`;
});

await step("Tools > Record the camera or screen: the camera's live preview shows", async () => {
  if (flags.camera !== "real") {
    // Device names show only once the page has had a camera (the app's page gets it without a prompt).
    const listed = await page.evaluate(async () => {
      try {
        (await navigator.mediaDevices.getUserMedia({ video: true })).getTracks().forEach((t) => t.stop());
      } catch {
        // no camera, or Windows keeps it: the synthetic one stands in
      }
      return (await navigator.mediaDevices.enumerateDevices()).filter((d) => d.kind === "videoinput").map((d) => d.label);
    });
    camera = flags.camera ?? (listed.some((l) => /fake/i.test(l)) ? "fake" : "synthetic");
    if (camera === "synthetic") await page.evaluate(SYNTHETIC);
  } else camera = "real";
  await menu("Tools", "Record the camera or screen");
  await page.waitForSelector(".capture", { timeout: 10000 });
  // Tools > Record shows the Recorder open, even where 0.9.0's first run folded the row of docks (or the
  // Recorder) to their names on a short window.
  const folded = (await page.locator(".dockrow.folded").count()) + (await page.locator(".dockrow button.dock.folded", { hasText: "Recorder" }).count());
  assert(!folded, "Tools > Record left the Recorder folded to its name");
  const cam = page.locator(".capsrc button", { hasText: /^Camera$/ });
  if ((await cam.getAttribute("aria-checked")) !== "true") await cam.click();
  await page.waitForFunction(() => {
    const v = document.querySelector(".capview video.cam");
    return v && v.readyState >= 2 && v.videoWidth > 0;
  }, null, { timeout: 15000 }).catch(async () => {
    const said = await page.locator(".capprob").innerText().catch(() => "");
    throw new Error(`no camera picture${said ? `: ${said.replace(/\s+/g, " ")}` : ""}`);
  });
  const size = await page.evaluate(() => {
    const v = document.querySelector(".capview video.cam");
    return `${v.videoWidth}x${v.videoHeight}`;
  });
  return `${camera} camera, ${size}`;
});

await step(`Record for ${SECONDS} s, then Stop`, async () => {
  await page.locator(".capture .recgo").click();
  await page.waitForSelector('.capture[data-phase="recording"]', { timeout: 15000 });
  await page.waitForTimeout(SECONDS * 1000);
  await page.locator(".capture .stopb").click();
  await page.waitForSelector('.capture:is([data-phase="previewing"], [data-phase="idle"])', { timeout: 120000 });
  const prob = await page.locator(".capprob").innerText().catch(() => "");
  assert(!prob, `the Recorder says: ${prob.replace(/\s+/g, " ")}`);
  const card = page.locator(".captake").first();
  await card.waitFor({ timeout: 5000 });
  take = await card.getAttribute("data-take");
  assert(/^assets\/recordings\/camera-.+\.mp4$/.test(take ?? ""), `the take card names ${take}`);
  return take;
});

await step("the take is an MP4 in assets/recordings", async () => {
  if (!REAL) return controlsOnly(`the card names ${take}`);
  const file = path.join(filmPath, take);
  assert(fs.existsSync(file), `${file} is not on disk`);
  const head = fs.readFileSync(file).subarray(4, 8).toString("latin1");
  assert(head === "ftyp", `${file} doesn't start as an MP4 (${head})`);
  return `${(fs.statSync(file).size / 1e6).toFixed(1)} MB`;
});

await step("it is on the edit at the playhead: a new Camera track, its sound on a new Camera voice track, linked", async () => {
  const tl = await edit();
  const v = tl.tracks.find((t) => t.kind === "video" && t.items.some((i) => i.source === take));
  const clip = v?.items.find((i) => i.source === take);
  assert(clip, `no clip plays ${take} in the edit`);
  assert(v.name === "Camera" && v.id !== "V1", `the clip is on ${v.id} "${v.name}"`);
  const a = tl.tracks.find((t) => t.kind === "audio" && t.items.some((i) => i.id === clip.link));
  assert(a && a.name === "Camera voice" && a.items.find((i) => i.id === clip.link).link === clip.id, `its sound: ${JSON.stringify(a)}`);
  assert(Math.abs(clip.at - playhead) <= 0.25, `the clip starts at ${clip.at} s, the playhead was at about ${playhead.toFixed(2)} s`);
  // On screen too: the new clip's left edge is on the playhead's line.
  const b = await page.locator(`[data-item="${clip.id}"]`).boundingBox();
  const line = await page.locator(".edph").first().boundingBox();
  assert(b && Math.abs(b.x - (line.x + line.width / 2)) <= 3, `the clip is drawn at x ${b?.x}, the playhead at ${line.x}`);
  assert(Math.abs(clip.at * tl.fps - Math.round(clip.at * tl.fps)) < 1e-6, `the clip starts between frames (${clip.at} s at ${tl.fps} fps)`);
  return `${clip.id} on ${v.id} at ${clip.at.toFixed(3)} s, ${(clip.out - clip.in).toFixed(2)} s long; ${clip.link} on ${a.id}`;
});

await step("it plays: every frame and the sound decode without an error, and the Assets dock lists it", async () => {
  if (!REAL) return controlsOnly("the preview's pretend Assets dock doesn't list takes, and it keeps no file to decode");
  await dock("Assets", "[data-asset-bin]");
  const name = take.split("/").pop();
  await page.waitForFunction((n) => document.querySelector("[data-asset-bin]")?.textContent?.includes(n), name, { timeout: 15000 }).catch(() => {
    throw new Error(`the Assets dock doesn't list ${name}`);
  });
  const r = ff(["-v", "error", "-i", path.join(filmPath, take), "-f", "null", "-"], { encoding: "utf8" });
  assert(r.status === 0 && !String(r.stderr).trim(), `ffmpeg: ${String(r.stderr).trim().split("\n")[0]}`);
  return `decoded clean; listed as ${name}`;
});

await step("it is constant frame rate and as long as the take", async () => {
  if (!REAL) return controlsOnly("no file in the preview");
  const fr = frames(path.join(filmPath, take));
  assert(fr.length > 10, `${fr.length} frames`);
  const steps = fr.slice(1).map((f, i) => f.t - fr[i].t);
  const step0 = median(steps);
  const off = steps.filter((d) => Math.abs(d - step0) > 0.002).length;
  assert(off === 0, `${off} of ${steps.length} frame steps differ from ${step0.toFixed(4)} s`);
  const seconds = fr.at(-1).t + step0;
  assert(Math.abs(seconds - SECONDS) < 1.5, `${seconds.toFixed(2)} s for a ${SECONDS} s take`);
  return `${fr.length} frames at ${(1 / step0).toFixed(3)} fps, ${seconds.toFixed(2)} s`;
});

await step("the synthetic camera's beeps are within 60 ms of its flashes", async () => {
  if (camera !== "synthetic") return `not measured with the ${camera} camera`;
  if (!REAL) return controlsOnly("no file in the preview");
  const file = path.join(filmPath, take);
  const fr = frames(file);
  const fl = fr.filter((f, i) => f.y > 128 && (i === 0 || fr[i - 1].y <= 128)).map((f) => f.t);
  const bs = beeps(file);
  assert(fl.length >= SECONDS - 2 && bs.length >= SECONDS - 2, `${fl.length} flashes, ${bs.length} beeps`);
  const av = fl.map((t) => bs.reduce((a, b) => (Math.abs(b - t) < Math.abs(a - t) ? b : a)) - t).map((d) => d * 1000).filter((d) => Math.abs(d) < 400);
  const m = median(av);
  assert(Math.abs(m) <= 60, `the sound is ${m.toFixed(0)} ms from the picture`);
  return `sound ${m >= 0 ? "after" : "before"} the picture by ${Math.abs(m).toFixed(0)} ms (median of ${av.length}, ${Math.min(...av).toFixed(0)}..${Math.max(...av).toFixed(0)})`;
});

const real = pageErrors.filter((e) => !/ResizeObserver/.test(e));
await step("no page errors", async () => assert(!real.length, real.join("\n")));
summary("passed");
console.log(`\nall ${n} steps passed (${results.filter((r) => r.result === "controls only").length} checked the controls only)`);
await finish(0);
