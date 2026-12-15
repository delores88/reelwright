// Headless check for the Recorder's camera and screen side (0.9.0), with Chromium's fake camera,
// microphone and screen (--use-fake-device-for-media-stream, --use-fake-ui-for-media-stream):
// opening a film opens no camera and writes nothing in it, the live preview (open to look at: Record
// and the picture take a click without scrolling), Tools > Record showing a Recorder folded to its
// name, the device lists, a pick that is pinned and remembered, Record / Stop at the playhead (a new
// Camera and Camera voice track pair), a screen take with the camera (two files, the camera boxed in
// its corner), plain words when the camera won't open (Windows' privacy
// switch, another app, none connected), the chat starting and stopping a take through
// edit/recorder.json, the cards reading their files again when they change (a mic clip's
// recordings/<id>.json, a take removed), and a take the app never finished (it closed or crashed
// while recording) offered back when its film opens: Recover makes it into a video in Assets >
// recordings, Not now leaves it, and one that can't be made says where it is kept.
//
// With RW_FFMPEG set, the takes' raw pieces (?keeptakes=1) are made into MP4 with the engine's
// arguments (rw_studio::capture::conform_args) and checked: constant 30 fps, and, for a screen
// take with the camera recorded from two synthetic sources that flash on one clock, how far apart
// the two files' flashes are (the files' start sync) and the camera file's flash-to-beep offset.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1481
// then:                                node tests/capture.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as tests/edit.e2e.mjs;
// RW_THEME=light|dark (default: none saved, so dark); RW_FFMPEG (optional, an ffmpeg.exe).
// RW_ONLY=<words> runs only the checks whose name has them.
import { createRequire } from "node:module";
import { mkdirSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1481/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const THEME = process.env.RW_THEME ?? null;
const FF = process.env.RW_FFMPEG ?? null;
const tag = THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });

let failed = 0;
/** RW_ONLY=<words>: only the checks whose name has them (a quick run of one check; the full suite is the proof). */
const ONLY = process.env.RW_ONLY ?? null;
async function check(name, fn) {
  if (ONLY && !name.includes(ONLY) && !/no page errors/.test(name)) return;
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
const context = await browser.newContext({ viewport: { width: 1600, height: 1000 }, permissions: ["camera", "microphone"] });

/**
 * ?camfail=<name>: getUserMedia fails as Windows would make it (NotReadableError, NotFoundError).
 * ?synthetic=1: the camera, microphone and screen are drawn here on one clock: both pictures flash
 * white for 100 ms on each whole second of an AudioContext, and the microphone beeps (1 kHz, 50 ms)
 * on the same seconds, so the files' flashes and beeps can be lined up afterwards.
 */
await context.addInitScript((theme) => {
  const docks = ["edit", "recorder"];
  if (!localStorage.getItem("reelwright.window.v1"))
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "manual", onboarded: true, open: { auto: docks, manual: docks } }));
  const q = new URLSearchParams(location.search);
  const fail = q.get("camfail");
  const md = navigator.mediaDevices;
  if (fail) {
    md.getUserMedia = async (c) => {
      if (c && c.video) throw new DOMException("Could not start video source", fail);
      return new MediaStream();
    };
  }
  if (q.get("synthetic") === "1") {
    const ac = new AudioContext();
    const canvas = (w, h) => Object.assign(document.createElement("canvas"), { width: w, height: h });
    const cam = canvas(1280, 720);
    const scr = canvas(1920, 1080);
    const draw = () => {
      const t = ac.currentTime;
      const on = t - Math.floor(t) < 0.1;
      for (const c of [cam, scr]) {
        const g = c.getContext("2d");
        g.fillStyle = on ? "#fff" : "#000";
        g.fillRect(0, 0, c.width, c.height);
      }
    };
    setInterval(draw, 4);
    const camVideo = cam.captureStream(30).getVideoTracks()[0];
    const scrVideo = scr.captureStream(30).getVideoTracks()[0];
    const dest = ac.createMediaStreamDestination();
    // Beeps on each whole second for 20 minutes, scheduled on the clock the flashes use.
    const beep = () => {
      const start = Math.ceil(ac.currentTime);
      for (let s = start; s < start + 1200; s++) {
        const o = ac.createOscillator();
        o.frequency.value = 1000;
        o.connect(dest);
        o.start(s);
        o.stop(s + 0.05);
      }
    };
    beep();
    const mic = dest.stream.getAudioTracks()[0];
    md.getUserMedia = async (c) => {
      void ac.resume();
      return new MediaStream([...(c && c.video ? [camVideo.clone()] : []), ...(c && c.audio ? [mic.clone()] : [])]);
    };
    md.getDisplayMedia = async () => (void ac.resume(), new MediaStream([scrVideo.clone()]));
    md.enumerateDevices = async () => [
      { kind: "videoinput", label: "Synthetic camera", deviceId: "syncam", groupId: "s" },
      { kind: "audioinput", label: "Synthetic microphone", deviceId: "synmic", groupId: "s" },
    ];
  }
  // Counted, to show nothing opens the camera or microphone before the Recorder's tab asks.
  const gum = md.getUserMedia.bind(md);
  window.__rwMediaAsks = 0;
  md.getUserMedia = (c) => (window.__rwMediaAsks++, gum(c));
}, THEME);

const page = await context.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));

const hooks = (fn, ...a) => page.evaluate(([fn, a]) => window.__rwPreview[fn](...a), [fn, a]);
const filmPath = () => hooks("timelinePath");
const disk = () => hooks("timeline");
const settingsFile = async () => hooks("captureSettings", await filmPath());
const tab = (name) => page.locator(".recmode button", { hasText: name });
const source = (name) => page.locator(".capsrc button", { hasText: name });

async function open(query = "") {
  await page.goto(URL0 + "?keeptakes=1" + query);
  await page.waitForSelector(".recpanel", { timeout: 30000 });
  await page.waitForSelector(".edlane", { timeout: 30000 });
  // As a user opens it: Tools > Record the camera or screen (its dock on the camera and screen side, the
  // row of docks opened if a short window started it folded to their names).
  await toolsRecord();
  await page.waitForSelector(".capture", { timeout: 5000 });
}
async function toolsRecord() {
  await page.locator('button[data-menu="Tools"]').click();
  await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Record the camera or screen" }).first().click();
}
/** The camera's preview has a picture. */
const cameraLive = () => page.waitForFunction(() => {
  const v = document.querySelector(".capview video.cam");
  return v && v.srcObject && v.readyState >= 2 && v.videoWidth > 0;
}, null, { timeout: 10000 });
/** Click the edit's ruler `px` pixels in, so the playhead is somewhere other than 0. */
async function movePlayhead(px) {
  const r = await page.locator(".edruler").first().boundingBox();
  await page.mouse.click(r.x + px, r.y + r.height / 2);
}
const phLeft = () => page.locator(".edph").first().evaluate((e) => parseFloat(e.style.left));
async function record(seconds) {
  await page.locator(".capture .recgo").click();
  await page.waitForSelector('.capture[data-phase="recording"]', { timeout: 10000 });
  await page.waitForTimeout(seconds * 1000);
  await page.locator(".capture .stopb").click();
  await page.waitForSelector('.capture[data-phase="previewing"], .capture[data-phase="idle"]', { timeout: 20000 });
}
/** Save take `i`'s raw pieces and make them into MP4 with the engine's arguments. */
async function conformed(i, name) {
  const b64 = await hooks("captureBytes", i);
  assert(b64, `no pieces kept for take ${i}`);
  const raw = join(SHOTS, `${name}.raw`);
  writeFileSync(raw, Buffer.from(b64, "base64"));
  const out = join(SHOTS, `${name}.mp4`);
  const vf = "fps=30/1:start_time=0,scale=1280:720:force_original_aspect_ratio=decrease:out_range=tv:out_color_matrix=bt709,pad=1280:720:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=yuv420p";
  const args = ["-hide_banner", "-nostats", "-loglevel", "error", "-y", "-f", "mp4", "-i", raw, "-map", "0:v:0", "-map", "0:a:0?", "-vf", vf, "-fps_mode", "cfr", "-r", "30/1",
    "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-profile:v", "high", "-pix_fmt", "yuv420p", "-g", "60",
    "-af", "aresample=async=1:first_pts=0", "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-movflags", "+faststart", "-f", "mp4", out];
  const r = spawnSync(FF, args, { encoding: "utf8" });
  assert(r.status === 0, `ffmpeg: ${r.stderr}`);
  return out;
}
/** Each frame's timestamp (s) and mean brightness, and the sound as mono 48 kHz samples. */
function frames(file) {
  const r = spawnSync(FF, ["-v", "info", "-i", file, "-vf", "scale=16:9,format=gray,showinfo", "-f", "rawvideo", "-"], { encoding: "buffer", maxBuffer: 1 << 28 });
  const pts = [...r.stderr.toString().matchAll(/pts_time:([\d.]+)/g)].map((m) => Number(m[1]));
  const px = r.stdout;
  const means = [];
  for (let k = 0; k + 144 <= px.length; k += 144) means.push(px.subarray(k, k + 144).reduce((a, b) => a + b, 0) / 144);
  return pts.slice(0, means.length).map((t, i) => ({ t, y: means[i] }));
}
const flashes = (fr) => fr.filter((f, i) => f.y > 128 && (i === 0 || fr[i - 1].y <= 128)).map((f) => f.t);
function beeps(file) {
  const r = spawnSync(FF, ["-v", "error", "-i", file, "-vn", "-ac", "1", "-ar", "48000", "-f", "s16le", "-"], { encoding: "buffer", maxBuffer: 1 << 28 });
  const s = new Int16Array(r.stdout.buffer, r.stdout.byteOffset, Math.floor(r.stdout.length / 2));
  const out = [];
  let last = -1;
  for (let i = 0; i < s.length; i++) if (Math.abs(s[i]) > 3000 && (last < 0 || i - last > 24000)) out.push(i / 48000), (last = i);
  return out;
}
const median = (xs) => [...xs].sort((a, b) => a - b)[Math.floor(xs.length / 2)];

/* ------------------------------------------------------------ the camera */

await check(`${tag}: opening a film opens no camera or microphone and writes no recorder.json in it`, async () => {
  await page.goto(URL0 + "?keeptakes=1");
  await page.waitForSelector(".recpanel", { timeout: 30000 });
  await page.waitForSelector(".edlane", { timeout: 30000 });
  await page.waitForTimeout(1500);
  const asks = await page.evaluate(() => window.__rwMediaAsks);
  assert(asks === 0, `getUserMedia was called ${asks} times`);
  const s = await settingsFile();
  assert(s === null, `the film got recorder.json: ${JSON.stringify(s)}`);
});

await open();

await check(`${tag}: the camera's live preview, and the cameras and microphones Windows lists`, async () => {
  await cameraLive();
  await page.waitForFunction(() => document.querySelectorAll(".capset select")[0]?.options.length > 1, null, { timeout: 5000 });
  const cams = await page.locator(".capset select").first().locator("option").allInnerTexts();
  const mics = await page.locator(".capset select").nth(1).locator("option").allInnerTexts();
  assert(cams.length >= 2 && mics.some((m) => m === "No microphone"), `cameras ${cams}, microphones ${mics}`);
  const s = await settingsFile();
  assert(s.state === "previewing" && s.cameras.length >= 1, `recorder.json: ${JSON.stringify(s)}`);
  // The Recorder is open to look at, not folded to its name: the dock has room, and the preview and the
  // Record button are where a click lands without scrolling the row (a folded row hides them).
  const seen = await page.evaluate(() => {
    const dock = document.querySelector('[data-dock="recorder"]')?.getBoundingClientRect();
    const lands = (el) => {
      const r = el?.getBoundingClientRect();
      if (!r || !r.width || !r.height) return false;
      const y = Math.min(r.top + 12, r.bottom - 1);
      return el.contains(document.elementFromPoint(r.left + r.width / 2, y));
    };
    return { dock: Math.round(dock?.height ?? 0), preview: lands(document.querySelector(".capview")), record: lands(document.querySelector(".capture .recgo")) };
  });
  assert(seen.dock >= 150 && seen.preview && seen.record, `the Recorder isn't open to look at: ${JSON.stringify(seen)}`);
  await page.locator(".recpanel").screenshot({ path: join(SHOTS, `capture-preview-${tag}.png`) });
  return `cameras ${JSON.stringify(s.cameras)}, microphones ${JSON.stringify(s.microphones)}`;
});

await check(`${tag}: a camera picked by hand is pinned in recorder.json and remembered`, async () => {
  const sel = page.locator(".capset select").first();
  const name = (await sel.locator("option").allInnerTexts())[1];
  await sel.selectOption({ label: name });
  await page.waitForFunction((n) => window.__rwPreview.captureSettings(window.__rwPreview.timelinePath())?.camera === n, name, { timeout: 5000 });
  const s = await settingsFile();
  assert(JSON.stringify(s.set_by_hand) === '["camera"]', `set_by_hand ${JSON.stringify(s.set_by_hand)}`);
  const kept = await page.evaluate(() => JSON.parse(localStorage.getItem("rw.capture.devices") ?? "{}"));
  assert(kept.camera === name, `remembered ${JSON.stringify(kept)}`);
  await cameraLive();
});

await check(`${tag}: Tools > Record the camera or screen shows the Recorder when its dock was folded to its name`, async () => {
  await page.locator('[data-dock="recorder"] .dh').first().dblclick();
  const folded = page.locator(".dockrow button.dock.folded", { hasText: "Recorder" });
  await folded.waitFor({ timeout: 5000 });
  try {
    await toolsRecord();
    await page.waitForTimeout(300);
    assert(!(await folded.count()), "the Recorder is still folded to its name");
    await page.waitForSelector('[data-dock="recorder"] .capture', { timeout: 5000 });
  } finally {
    // The next checks need the Recorder open.
    if (await folded.count()) await folded.click();
    await page.waitForSelector('[data-dock="recorder"] .capture', { timeout: 5000 }).catch(() => {});
  }
  await cameraLive();
});

let firstTake = null;
await check(`${tag}: Record, Stop: the MP4 is in assets/recordings, on a new Camera track pair at the playhead`, async () => {
  await movePlayhead(260);
  const ph = await phLeft();
  await record(3.2);
  const takes = await hooks("captureTakes");
  firstTake = takes.at(-1);
  assert(firstTake.begin.source === "camera" && firstTake.begin.mime.startsWith("video/mp4"), `take ${JSON.stringify(firstTake)}`);
  // A piece a second is asked for; the MP4 recorder sends one per keyframe group, so fewer.
  assert(firstTake.pieces >= 2, `only ${firstTake.pieces} pieces in 3 s`);
  const placed = (await hooks("capturePlaced")).at(-1);
  assert(placed.at > 0, `placed at ${placed.at}, the playhead was moved`);
  const tl = await disk();
  const v = tl.tracks.find((t) => t.name === "Camera");
  const a = tl.tracks.find((t) => t.name === "Camera voice");
  assert(v && a, `tracks ${tl.tracks.map((t) => t.name)}`);
  const clip = v.items[0];
  assert(clip.source.startsWith("assets/recordings/camera-") && clip.source.endsWith(".mp4") && clip.link === a.items[0].id, `clip ${JSON.stringify(clip)}`);
  assert(Math.abs(clip.at - Math.round(placed.at * tl.fps) / tl.fps) < 1e-9, `clip at ${clip.at}, playhead ${placed.at}`);
  assert(clip.w === undefined, "a camera take on its own got a box");
  // The new clip starts where the playhead line is.
  const b = await page.locator(`[data-item="${clip.id}"]`).boundingBox();
  const lanes = await page.locator(".edlane").first().boundingBox();
  const head = await page.locator(".edph").first().boundingBox();
  assert(Math.abs(b.x - head.x) <= 3, `clip at x ${b.x}, playhead at ${head.x} (style ${ph}, lanes ${lanes.x})`);
  const card = await page.locator(".captake").first().innerText();
  assert(/camera-.*\.mp4/.test(card), card);
  const s = await settingsFile();
  assert(s.last.length === 1 && s.last[0] === clip.source && /Saved camera-/.test(s.said), `recorder.json ${JSON.stringify(s)}`);
  await page.screenshot({ path: join(SHOTS, `capture-camera-take-${tag}.png`) });
  return `${firstTake.pieces} pieces, ${firstTake.bytes} bytes, ${firstTake.begin.width}x${firstTake.begin.height}@${firstTake.begin.fps}, placed at ${placed.at.toFixed(2)} s`;
});

if (FF) {
  await check(`${tag}: the camera take made into MP4 is a constant 30 fps`, async () => {
    const takes = await hooks("captureTakes");
    const out = await conformed(takes.length - 1, `capture-camera-${tag}`);
    const fr = frames(out);
    const steps = fr.slice(1).map((f, i) => f.t - fr[i].t);
    assert(fr.length > 80 && steps.every((d) => Math.abs(d - 1 / 30) < 0.002), `${fr.length} frames, steps ${Math.min(...steps)}..${Math.max(...steps)}`);
    return `${fr.length} frames, every step 1/30 s`;
  });
}

/* ------------------------------------------------------------ the take card and the mic clip card read their files again */

await check(`${tag}: a take's card says so when its file is removed`, async () => {
  const path = await filmPath();
  const file = (await settingsFile()).last[0];
  await hooks("removeTake", path, file);
  await hooks("recordingsChanged", path, [], [file.split("/").pop().replace(/\.mp4$/, "")]);
  await page.waitForSelector(".captake[data-gone]", { timeout: 5000 });
});

await check(`${tag}: the mic clip's card shows a change the chat made to recordings/<id>.json`, async () => {
  await tab("Mic snippet").click();
  await page.locator(".recidle .ringw").click();
  await page.waitForSelector(".recpanel .stopb", { timeout: 5000 });
  await page.waitForTimeout(1200);
  await page.locator(".recpanel .stopb").click();
  const card = page.locator(".recpanel .clipc");
  await card.waitFor({ timeout: 10000 });
  const id = await card.getAttribute("data-clip");
  assert(await hooks("chatChangesClip", id, { label: "note", description: "A knock at the door, from the chat", position_ms: 4000 }), "no such clip in the preview");
  await hooks("recordingsChanged", await filmPath(), [id]);
  await page.waitForFunction(() => document.querySelector(".recpanel .clipc input.cwords")?.value === "A knock at the door, from the chat", null, { timeout: 5000 });
  assert((await card.getAttribute("data-label")) === "note", "the label did not follow");
  // A change to another clip's file leaves this card alone.
  await hooks("chatChangesClip", id, { description: "not shown" });
  await hooks("recordingsChanged", await filmPath(), ["rec-someone-else"]);
  await page.waitForTimeout(400);
  assert((await card.locator("input.cwords").inputValue()) === "A knock at the door, from the chat", "a change to another clip reloaded this card");
  await page.locator(".recpanel").screenshot({ path: join(SHOTS, `capture-clip-reloaded-${tag}.png`) });
  await tab("Camera and screen").click();
});

/* ------------------------------------------------------------ the chat */

await check(`${tag}: the chat sets the corner, can't move the pinned camera, and starts and stops a take`, async () => {
  const path = await filmPath();
  const before = await settingsFile();
  await hooks("chatWritesRecorder", path, { corner: "tl", camera: "Some other camera" });
  await page.waitForFunction(() => window.__rwPreview.captureSettings(window.__rwPreview.timelinePath())?.corner === "tl", null, { timeout: 5000 });
  assert((await settingsFile()).camera === before.camera, "the chat moved the camera the user pinned");
  const n = (await hooks("captureTakes")).length;
  await hooks("chatWritesRecorder", path, { record: "start" });
  await page.waitForSelector('.capture[data-phase="recording"]', { timeout: 10000 });
  assert(/Recording the camera/.test(await page.locator(".sb").innerText()), "the status bar doesn't say it is recording");
  await page.waitForFunction(() => window.__rwPreview.captureSettings(window.__rwPreview.timelinePath())?.state === "recording", null, { timeout: 5000 });
  await page.waitForTimeout(1500);
  await hooks("chatWritesRecorder", path, { record: "stop" });
  await page.waitForSelector('.capture[data-phase="previewing"]', { timeout: 15000 });
  assert((await hooks("captureTakes")).length === n + 1, "no take from the chat's start and stop");
  const s = await settingsFile();
  assert(s.record === null && s.state === "previewing", `recorder.json after: ${JSON.stringify(s)}`);
});

/* ------------------------------------------------------------ the screen with the camera */

await check(`${tag}: Screen + camera: two files that start together, the camera boxed in its corner over the screen`, async () => {
  await source("Screen + camera").click();
  await page.locator(".capset select").last().selectOption("br");
  await cameraLive();
  const n = (await hooks("captureTakes")).length;
  await page.locator(".capture .recgo").click();
  await page.waitForSelector('.capture[data-phase="recording"]', { timeout: 10000 });
  await page.waitForFunction(() => document.querySelector(".capview[data-screen] video.scr")?.readyState >= 2, null, { timeout: 10000 });
  await page.locator(".recpanel").screenshot({ path: join(SHOTS, `capture-screen-camera-recording-${tag}.png`) });
  await page.waitForTimeout(2500);
  await page.locator(".capture .stopb").click();
  await page.waitForSelector('.capture[data-phase="previewing"]', { timeout: 20000 });
  const takes = (await hooks("captureTakes")).slice(n);
  assert(takes.length === 2 && takes[0].begin.stamp === takes[1].begin.stamp, `takes ${JSON.stringify(takes)}`);
  const tl = await disk();
  const screen = tl.tracks.find((t) => t.name === "Screen");
  const cams = tl.tracks.filter((t) => t.name === "Camera");
  const cam = cams.at(-1).items.at(-1);
  const scr = screen.items.at(-1);
  assert(tl.tracks.indexOf(cams.at(-1)) > tl.tracks.indexOf(screen), "the camera's track is not above the screen's");
  assert(cam.at === scr.at && cam.w > 0 && cam.x + cam.w <= tl.width && cam.y + cam.h <= tl.height && cam.x > tl.width / 2 && cam.y > tl.height / 2, `camera box ${JSON.stringify(cam)} on ${tl.width}x${tl.height}`);
  assert(scr.w === undefined, "the screen got a box");
  await page.screenshot({ path: join(SHOTS, `capture-screen-camera-${tag}.png`) });
  return `camera box ${cam.x},${cam.y} ${cam.w}x${cam.h} on ${tl.width}x${tl.height}`;
});

await check(`${tag}: the camera's box can be moved and resized in the Edit inspector, and is pinned`, async () => {
  const tl = await disk();
  const cam = tl.tracks.filter((t) => t.name === "Camera").at(-1).items.at(-1);
  // Alt-click: the picture without its sound, so the inspector shows the one clip.
  await page.locator(`[data-item="${cam.id}"]`).click({ modifiers: ["Alt"] });
  const place = page.locator(".edins label.edf", { hasText: "Place" }).locator("select");
  await place.waitFor({ timeout: 5000 }).catch(async (e) => {
    await page.screenshot({ path: join(SHOTS, `capture-box-inspector-missing-${tag}.png`) });
    throw new Error(`${e.message}
inspector: ${await page.locator(".edins").innerText().catch(() => "none")}`);
  });
  assert((await place.inputValue()) === "br", `Place shows ${await place.inputValue()}`);
  await place.selectOption("tl");
  await page.waitForFunction((id) => {
    const t = window.__rwPreview.timeline();
    const c = t.tracks.flatMap((x) => x.items).find((i) => i.id === id);
    return c && c.x < 100 && c.y < 100;
  }, cam.id, { timeout: 5000 });
  await page.locator(".edins label.edf", { hasText: "Size" }).locator("select").selectOption("0.5");
  await page.waitForFunction((id) => {
    const t = window.__rwPreview.timeline();
    const c = t.tracks.flatMap((x) => x.items).find((i) => i.id === id);
    return c && Math.abs(c.w - t.width / 2) <= 1;
  }, cam.id, { timeout: 5000 });
  const after = (await disk()).tracks.flatMap((x) => x.items).find((i) => i.id === cam.id);
  const hand = after.effects?.set_by_hand ?? [];
  assert(["item.x", "item.y", "item.w", "item.h"].every((p) => hand.includes(p)), `set_by_hand ${JSON.stringify(hand)}`);
  await page.locator(".edins").screenshot({ path: join(SHOTS, `capture-box-inspector-${tag}.png`) });
  return `box now ${after.x},${after.y} ${after.w}x${after.h}`;
});

/** True when an element's text, background or border is red (more red than green and blue by far). */
const reddish = (loc) =>
  loc.evaluate((root) =>
    [root, ...root.querySelectorAll("*")].some((e) => {
      const cs = getComputedStyle(e);
      return [cs.color, cs.backgroundColor, cs.borderTopColor].some((c) => {
        const m = /rgba?\((\d+), (\d+), (\d+)(?:, ([\d.]+))?/.exec(c);
        return m && (m[4] === undefined || Number(m[4]) > 0.1) && Number(m[1]) > 150 && Number(m[1]) - Math.max(Number(m[2]), Number(m[3])) > 80;
      });
    }),
  );
/** The camera clip of the newest take, and what of it is set by hand in the saved edit. */
const lastCam = async () => (await disk()).tracks.filter((t) => t.name === "Camera").at(-1).items.at(-1);
const handOn = async (id) => (await disk()).tracks.flatMap((x) => x.items).find((i) => i.id === id).effects?.set_by_hand ?? [];
const BOX = ["item.x", "item.y", "item.w", "item.h"];
const pin = (path) => page.locator(`.edins [data-byhand="${path}"]`);
async function letAIOnPin(path) {
  await pin(path).click({ timeout: 5000 });
  await page.locator('[role="menuitem"]', { hasText: "Let the AI set this" }).click();
}

await check(`${tag}: the box's pins show beside Place and Size once it's moved and resized`, async () => {
  for (const p of ["item.x", "item.w"]) {
    await pin(p).waitFor({ timeout: 3000 }).catch(() => {});
    assert(await pin(p).isVisible(), `no pin beside ${p === "item.x" ? "Place" : "Size"}, though the edit has ${JSON.stringify(await handOn((await lastCam()).id))} set by hand`);
  }
  assert(!(await reddish(page.locator(".edins"))), "red in the inspector");
  await page.locator(".edins").screenshot({ path: join(SHOTS, `capture-box-pins-${tag}.png`) });
  return "Place and Size pinned";
});

await check(`${tag}: Let the AI set this on Place frees the whole box`, async () => {
  const id = (await lastCam()).id;
  await letAIOnPin("item.x");
  await page.waitForFunction(([id]) => !(window.__rwPreview.timeline().tracks.flatMap((x) => x.items).find((i) => i.id === id).effects?.set_by_hand ?? []).includes("item.x"), [id], { timeout: 5000 }).catch(() => {});
  await page.waitForTimeout(300);
  const now = await handOn(id);
  const left = BOX.filter((p) => now.includes(p));
  assert(left.length === 0, `still set by hand: ${left.join(", ")}`);
  assert(!(await pin("item.x").count()) && !(await pin("item.w").count()), "a pin still shows beside Place or Size");
  return "x, y, w and h let go";
});

await check(`${tag}: a box with only its height set by hand still shows Place's and Size's pins, and Size's lets go of it`, async () => {
  const id = (await lastCam()).id;
  // As an edit from the 0.9.0 trial may have it: Place's pin let go of item.x alone.
  const r = await hooks("timelineRevision");
  await hooks("chatWrites", id, "set_by_hand", ["item.h"]);
  await page.waitForFunction((r) => window.__rwPreview.timelineRevision() !== r, r, { timeout: 5000 });
  for (const p of ["item.x", "item.w"]) {
    await pin(p).waitFor({ timeout: 3000 }).catch(() => {});
    assert(await pin(p).isVisible(), `no pin beside ${p === "item.x" ? "Place" : "Size"} with item.h set by hand`);
  }
  await letAIOnPin("item.w");
  await page.waitForTimeout(800);
  const now = await handOn(id);
  const left = BOX.filter((p) => now.includes(p));
  assert(left.length === 0, `still set by hand: ${left.join(", ")}`);
  assert(!(await pin("item.x").count()) && !(await pin("item.w").count()), "a pin still shows beside Place or Size");
  return "shown, then let go";
});

/* ------------------------------------------------------------ plain words */

for (const [query, want, settings] of [
  ["&privacy=camera-off&camfail=NotReadableError", /Let desktop apps access your camera/, true],
  ["&camfail=NotReadableError", /Another app is using the camera/, false],
  ["&camfail=NotFoundError", /No camera was found/, false],
]) {
  await check(`${tag}: words when the camera won't open (${query.slice(1)})`, async () => {
    await open(query);
    const prob = page.locator(".capprob");
    await prob.waitFor({ timeout: 10000 });
    const text = await prob.innerText();
    assert(want.test(text), text);
    assert(!/red/i.test(await prob.evaluate((e) => getComputedStyle(e).backgroundColor + getComputedStyle(e).color)), "a red alert");
    const button = prob.locator("button", { hasText: "Open Windows' camera settings" });
    assert((await button.count()) === (settings ? 1 : 0), `the Settings button ${settings ? "is missing" : "shows"}`);
    if (settings) {
      await button.click();
      assert(JSON.stringify(await hooks("captureOpened")) === '["camera"]', "the camera's privacy page was not opened");
      await page.locator(".recpanel").screenshot({ path: join(SHOTS, `capture-privacy-${tag}.png`) });
    }
    return text.replace(/\s+/g, " ").slice(0, 140);
  });
}

/* ------------------------------------------------------------ a take cut off by a crash */

const offer = () => page.locator('.dlg[role="dialog"]', { has: page.locator(".capcut") });
async function opened(query) {
  await page.goto(URL0 + "?keeptakes=1" + query);
  await page.waitForSelector(".edlane", { timeout: 30000 });
}

await check(`${tag}: a camera take the app never finished is offered back when its film opens, and Recover makes it into a video`, async () => {
  await opened("&cutoff=camera");
  const d = offer();
  await d.waitFor({ timeout: 10000 });
  const text = (await d.innerText()).replace(/\s+/g, " ");
  assert(/A recording was cut off\. Recover it\?/.test(text), text);
  assert(/Reelwright closed while it was recording the camera, before Stop/.test(text) && /Started Dec 9 at 2:05 PM · 46 MB recorded/.test(text), text);
  assert(!(await reddish(d)), "red in the offer");
  await page.screenshot({ path: join(SHOTS, `capture-cutoff-offer-${tag}.png`) });
  await d.locator("button[data-recover]").click();
  await d.waitFor({ state: "detached", timeout: 10000 });
  const path = await filmPath();
  assert(JSON.stringify(await hooks("captureRecoveries")) === '["take-2026-12-09-140512-camera-1"]', `recovered ${JSON.stringify(await hooks("captureRecoveries"))}`);
  assert(await hooks("captureHasFile", path, "assets/recordings/camera-2026-12-09-140512.mp4"), "no take in assets/recordings");
  const notice = (await page.locator("footer.sb .notice").innerText()).replace(/\s+/g, " ");
  assert(/Recovered camera-2026-12-09-140512\.mp4 into Assets > recordings\. It isn't on the edit: drag it onto the timeline\./.test(notice), `status bar: ${notice}`);
  // The Recorder shows its card, and the chat reads what happened in recorder.json.
  await toolsRecord();
  const card = page.locator('.captake[data-take="assets/recordings/camera-2026-12-09-140512.mp4"]');
  await card.waitFor({ timeout: 5000 });
  assert(/made again from the recording/.test(await card.innerText()), await card.innerText());
  const s = await settingsFile();
  assert(s && s.last[0] === "assets/recordings/camera-2026-12-09-140512.mp4" && /^Recovered /.test(s.said), `recorder.json ${JSON.stringify(s)}`);
  await page.screenshot({ path: join(SHOTS, `capture-cutoff-recovered-${tag}.png`) });
  return notice;
});

await check(`${tag}: Not now leaves the cut-off take as it is`, async () => {
  await opened("&cutoff=camera");
  const d = offer();
  await d.waitFor({ timeout: 10000 });
  assert(/Not now asks again the next time this film opens/.test(await d.innerText()), await d.innerText());
  await d.locator("button[data-recover-later]").click();
  await d.waitFor({ state: "detached", timeout: 5000 });
  assert((await hooks("captureRecoveries")).length === 0, "Not now recovered it");
  assert(!(await hooks("captureHasFile", await filmPath(), "assets/recordings/camera-2026-12-09-140512.mp4")), "a file was made");
});

await check(`${tag}: a screen take with the camera, both cut off, are offered and recovered together`, async () => {
  await opened("&cutoff=both");
  const d = offer();
  await d.waitFor({ timeout: 10000 });
  const text = (await d.innerText()).replace(/\s+/g, " ");
  assert(/2 recordings were cut off\. Recover them\?/.test(text) && /The screen Started Dec 9 at 2:05 PM · 125 MB recorded/.test(text) && /The camera Started Dec 9 at 2:05 PM · 46 MB recorded/.test(text), text);
  await d.locator("button[data-recover]", { hasText: "Recover them" }).click();
  await d.waitFor({ state: "detached", timeout: 10000 });
  const path = await filmPath();
  for (const f of ["assets/recordings/screen-2026-12-09-140512.mp4", "assets/recordings/camera-2026-12-09-140512.mp4"]) assert(await hooks("captureHasFile", path, f), `no ${f}`);
  const notice = (await page.locator("footer.sb .notice").innerText()).replace(/\s+/g, " ");
  assert(/Recovered screen-2026-12-09-140512\.mp4 and camera-2026-12-09-140512\.mp4 into Assets > recordings\. They aren't on the edit/.test(notice), notice);
  return notice;
});

await check(`${tag}: a cut-off take that can't be made into a video says where it is kept`, async () => {
  await opened("&cutoff=bad");
  const d = offer();
  await d.waitFor({ timeout: 10000 });
  await d.locator("button[data-recover]").click();
  const problem = d.locator("[data-recover-problem]");
  await problem.waitFor({ timeout: 10000 });
  const title = await d.locator(".dt").innerText();
  assert(/The recording could not be recovered/.test(title), title);
  const text = (await problem.innerText()).replace(/\s+/g, " ");
  assert(/kept as recordings\\\.takes\\take-2026-12-09-140512-camera-1\.part in the film folder/.test(text) && /won't ask about it again/.test(text), text);
  assert(!(await reddish(d)), "red in the dialog");
  await page.screenshot({ path: join(SHOTS, `capture-cutoff-kept-${tag}.png`) });
  await d.locator("button[data-recover-close]").click();
  await d.waitFor({ state: "detached", timeout: 5000 });
  return text;
});

/** Show details on a recording problem's card: off at first, with a tooltip; it shows the program's own words, whole and inside `box`, and hides them again. */
async function showDetails(card, box, shot) {
  const before = (await card.innerText()).replace(/\s+/g, " ");
  assert(!/moov atom/.test(before), `the technical message shows before it is asked for: ${before}`);
  const more = card.locator("button[data-show-details]");
  assert((await more.count()) === 1, "no Show details on the card");
  assert((await more.innerText()).trim() === "Show details" && (await more.getAttribute("aria-expanded")) === "false", `the button reads ${await more.innerText()}`);
  const tip = (await more.getAttribute("data-tip")) ?? (await more.getAttribute("title")) ?? "";
  assert(/technical message/.test(tip), `Show details' tooltip: ${JSON.stringify(tip)}`);
  await more.click();
  const details = card.locator("[data-details]");
  await details.waitFor({ timeout: 3000 });
  const said = (await details.innerText()).trim();
  assert(said === "[mov,mp4,m4a,3gp,3g2,mj2 @ 000001c5e6f0a940] moov atom not found", `the details read ${JSON.stringify(said)}`);
  assert((await more.innerText()).trim() === "Hide details" && (await more.getAttribute("aria-expanded")) === "true", "the button didn't turn to Hide details");
  const fits = await details.evaluate((e, sel) => {
    const o = e.closest(sel).getBoundingClientRect();
    const r = e.getBoundingClientRect();
    return r.width > 40 && r.height > 8 && r.left >= o.left - 1 && r.right <= o.right + 1 && r.bottom <= o.bottom + 1 && e.scrollWidth <= e.clientWidth + 1;
  }, box);
  assert(fits, "the details are cut short or run out of their card");
  const seen = await details.evaluate((e) => {
    const lum = (c) => {
      const m = /rgba?\((\d+), (\d+), (\d+)/.exec(c);
      const f = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
      return 0.2126 * f(+m[1]) + 0.7152 * f(+m[2]) + 0.0722 * f(+m[3]);
    };
    const cs = getComputedStyle(e);
    const [a, b] = [lum(cs.color), lum(cs.backgroundColor)].sort((x, y) => y - x);
    return (a + 0.05) / (b + 0.05);
  });
  assert(seen >= 4.5, `the details' text is hard to read: contrast ${seen.toFixed(2)}`);
  assert(!(await reddish(card)), "red in the card");
  await shot();
  await more.click();
  assert((await details.count()) === 0 && (await more.innerText()).trim() === "Show details", "Hide details left them showing");
  return seen;
}

await check(`${tag}: the cut-off dialog says what went wrong in plain words; the technical message is behind Show details`, async () => {
  await opened("&cutoff=bad");
  const d = offer();
  await d.waitFor({ timeout: 10000 });
  await d.locator("button[data-recover]").click();
  const problem = d.locator("[data-recover-problem]");
  await problem.waitFor({ timeout: 10000 });
  const text = (await d.innerText()).replace(/\s+/g, " ");
  assert(!/ffmpeg/i.test(text), `the dialog names ffmpeg: ${text}`);
  assert(/It couldn't be read as a video\. The recording is kept as recordings\\\.takes\\take-2026-12-09-140512-camera-1\.part in the film folder\./.test(text), text);
  const seen = await showDetails(problem, ".dlg", () => page.screenshot({ path: join(SHOTS, `capture-cutoff-details-${tag}.png`) }));
  await d.locator("button[data-recover-close]").click();
  await d.waitFor({ state: "detached", timeout: 5000 });
  return `plain words; details contrast ${seen.toFixed(1)}`;
});

await check(`${tag}: a take Stop can't make into a video: the Recorder's card says so in plain words, with Show details`, async () => {
  await open("&capture=fail");
  await cameraLive();
  await record(1.2);
  const card = page.locator(".capprob");
  await card.waitFor({ timeout: 5000 });
  const text = (await card.innerText()).replace(/\s+/g, " ");
  assert(!/ffmpeg/i.test(text), `the card names ffmpeg: ${text}`);
  assert(/The take could not be made into a video\. What was recorded couldn't be read as a video\. Record again\./.test(text), text);
  const seen = await showDetails(card, ".capprob", () => card.screenshot({ path: join(SHOTS, `capture-stop-details-${tag}.png`) }));
  return `plain words; details contrast ${seen.toFixed(1)}`;
});

/* ------------------------------------------------------------ an edit before a take that can't be kept */

/** The engine's words (rw_studio::timeline not_kept_words) when the edit a change replaced couldn't be kept as a version. */
const NOT_KEPT =
  "Your edit from before this change couldn't be kept in edit\\.versions: Windows did not allow it. Undo still goes back to it until you close Reelwright.";
await check(`${tag}: a take whose edit before it can't be kept as a version: the Edit dock says so, as other changes do`, async () => {
  await open();
  await hooks("versionsRefused", true, await filmPath());
  await record(1.2);
  const placed = (await hooks("capturePlaced")).at(-1);
  assert(placed, "the take wasn't placed on the edit");
  const note = page.locator('[data-dock="edit"] .ednote');
  await page.waitForFunction(() => !!document.querySelector('[data-dock="edit"] .ednote .grow'), null, { timeout: 3000 }).catch(() => {});
  const said = (await note.count()) ? (await note.innerText()).trim() : "";
  assert(said === NOT_KEPT, `the Edit dock says ${JSON.stringify(said)}`);
  const cut = await page.evaluate(() => {
    const g = document.querySelector('[data-dock="edit"] .ednote .grow');
    return !g || g.scrollWidth > g.clientWidth + 1 || g.scrollHeight > g.clientHeight + 1;
  });
  assert(!cut, "the dock's note is cut short");
  assert(!(await reddish(note)), "red in the dock's note");
  assert(await page.locator('[data-dock="edit"] button[aria-label^="Undo (Ctrl+Z)"]').first().isEnabled(), "Undo is off after the take");
  const dock = await page.locator('[data-dock="edit"]').boundingBox();
  await page.screenshot({ path: join(SHOTS, `capture-not-kept-${tag}.png`), clip: { x: dock.x, y: dock.y, width: dock.width, height: Math.min(220, dock.height) } });
  await hooks("versionsRefused", false, await filmPath());
  return "said whole";
});

await check(`${tag}: another film opened while Stop finishes a take: what couldn't be kept is still said, with the take's film named`, async () => {
  await open("&capture=slow");
  await cameraLive();
  const path = await filmPath();
  const name = path.split(/[\\/]/).pop();
  await hooks("versionsRefused", true, path);
  const n = (await hooks("capturePlaced")).length;
  await page.locator(".capture .recgo").click();
  await page.waitForSelector('.capture[data-phase="recording"]', { timeout: 10000 });
  await page.waitForTimeout(1200);
  await page.locator(".capture .stopb").click();
  await page.waitForSelector('.capture[data-phase="saving"]', { timeout: 5000 });
  // While Stop makes the take's file, the user opens another film.
  await page.locator(".nv2-name", { hasText: "Budget Walkthrough" }).first().click();
  await page.waitForFunction((p) => window.__rwPreview.filmOpened() !== p, path, { timeout: 10000 });
  await page.waitForFunction((k) => window.__rwPreview.capturePlaced().length > k, n, { timeout: 15000 });
  const placed = (await hooks("capturePlaced")).at(-1);
  assert(placed.path === path, `the take was placed in ${placed.path}`);
  await page.waitForSelector('.capture[data-phase="previewing"], .capture[data-phase="idle"]', { timeout: 20000 }).catch(() => {});
  const notice = page.locator("footer.sb .notice");
  await page.waitForFunction(() => /couldn't be kept/.test(document.querySelector("footer.sb .notice")?.textContent ?? ""), null, { timeout: 4000 }).catch(() => {});
  const said = ((await notice.count()) ? await notice.innerText() : "").replace(/\s+/g, " ").trim();
  assert(said === `In ${name}: ${NOT_KEPT}`, `the status bar says ${JSON.stringify(said)}`);
  // Cut short on one line, all of it is in the notice's tooltip; and it stays until it is clicked.
  const whole = await notice.evaluate((e) => e.scrollWidth <= e.clientWidth + 1 || e.getAttribute("data-tip"));
  assert(whole === true || whole === `In ${name}: ${NOT_KEPT}`, `the cut notice's tooltip: ${JSON.stringify(whole)}`);
  assert(!(await reddish(notice)), "red in the notice");
  // The other film's Edit dock doesn't say it: it isn't about that film's edit.
  const note = page.locator('[data-dock="edit"] .ednote');
  assert(!(await note.count()) || !/couldn't be kept/.test(await note.innerText()), "the other film's Edit dock says the take's film's edit wasn't kept");
  await page.screenshot({ path: join(SHOTS, `capture-not-kept-other-film-${tag}.png`) });
  await page.waitForTimeout(Math.max(6000, (said.length / 15) * 1000) + 1500);
  assert(((await notice.count()) ? await notice.innerText() : "").includes("couldn't be kept"), "the notice went away by itself");
  await hooks("versionsRefused", false, path);
  return said;
});

/* ------------------------------------------------------------ sync, measured (RW_FFMPEG) */

if (FF) {
  await check(`${tag}: a 10 s screen + camera take from one clock: the files' flashes line up`, async () => {
    await page.evaluate(() => localStorage.removeItem("rw.capture.devices"));
    await open("&synthetic=1");
    await source("Screen + camera").click();
    await cameraLive();
    const n = (await hooks("captureTakes")).length;
    await record(10.5);
    const takes = (await hooks("captureTakes")).slice(n);
    assert(takes.length === 2, `takes ${JSON.stringify(takes)}`);
    const iScreen = n + takes.findIndex((t) => t.begin.source === "screen");
    const iCam = n + takes.findIndex((t) => t.begin.source === "camera");
    const scr = frames(await conformed(iScreen, `capture-sync-screen-${tag}`));
    const camFile = await conformed(iCam, `capture-sync-camera-${tag}`);
    const cam = frames(camFile);
    const fs = flashes(scr);
    const fc = flashes(cam);
    assert(fs.length >= 8 && fc.length >= 8, `flashes: screen ${fs.length}, camera ${fc.length}`);
    // Pair each camera flash with the nearest screen flash (a flash one file lost in a stall of the
    // headless browser has no partner within 400 ms and is left out).
    const offs = fc.map((t) => t - fs.reduce((a, b) => (Math.abs(b - t) < Math.abs(a - t) ? b : a))).map((d) => d * 1000).filter((d) => Math.abs(d) < 400);
    const sync = median(offs);
    const bs = beeps(camFile);
    const av = fc.map((t) => bs.reduce((a, b) => (Math.abs(b - t) < Math.abs(a - t) ? b : a)) - t).map((d) => d * 1000);
    writeFileSync(join(SHOTS, `capture-sync-${tag}.json`), JSON.stringify({ screenFlashes: fs, cameraFlashes: fc, beeps: bs, offsetsMs: offs, avMs: av }, null, 1));
    assert(Math.abs(sync) <= 50, `the camera's flashes are ${sync.toFixed(0)} ms from the screen's`);
    return `camera vs screen ${sync.toFixed(0)} ms (median of ${offs.length}, range ${Math.min(...offs).toFixed(0)}..${Math.max(...offs).toFixed(0)}); camera file beep after flash ${median(av).toFixed(0)} ms; frames ${scr.length}/${cam.length}`;
  });
}

const real = errors.filter((e) => !/ResizeObserver/.test(e));
await check(`${tag}: no page errors`, async () => assert(!real.length, real.join("\n")));
await browser.close();
console.log(failed ? `${failed} FAILED` : "all passed");
process.exit(failed ? 1 : 0);
