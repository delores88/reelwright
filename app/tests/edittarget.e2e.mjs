// What the user sees is what they export (0.9.2). In a film made by its chats that has an edit, the
// Look, Audio mixer and Layers panels change a clip in the edit: the selected timeline clip, else the
// one under the playhead. In 0.9.1's newcomer test the player showed one of the film's files, the
// panels changed that file, the player showed the change, and the export didn't have it.
//
// Driven through the browser preview (?clip=1&chats=1: a chat-made film plays one of its files, as the newcomer's
// did, and the Edit dock has the sample edit). Then the edit the docks saved is exported by the
// app's own render (rw_studio::timeline::render, as Export video calls it, through
// crates/rw-studio/examples/timeline_export.rs) from small test media made here by ffmpeg, and the
// exported file is measured: a frame's mean luma, the sound's level (volumedetect), and the title's
// pixels, each on clip-2 (changed) against clip-1 (not changed) in the same export.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:  RW_FFMPEG=<ffmpeg.exe> RW_EXPORTER=<timeline_export.exe> node tests/edittarget.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME (light|dark, default dark),
// RW_SCRATCH (a folder for the test film; default the OS temp folder).
import { createRequire } from "node:module";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const FFMPEG = process.env.RW_FFMPEG ?? "ffmpeg";
const EXPORTER = process.env.RW_EXPORTER;
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });

let failed = 0;
async function check(name, fn) {
  try {
    const note = await fn();
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name} — ${e?.message ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const page = await browser.newPage({ viewport: { width: 1900, height: 1300 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, rowOpened: true, panes: { studio: { edit: 380, row: 300 } }, open: { auto: ["director", "edit"], manual: ["edit", "look", "mixer", "contents"] } }));
}, THEME);
// ?chats=1: a film made by its chats, as the newcomer's was; aiclips=off: the AI doesn't set the clips meanwhile.
await page.goto(URL0 + "?clip=1&chats=1&aiclips=off");
await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
// ?clip=1 puts one of the film's files in the player after 2.5 s.
await page.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4")), null, { timeout: 10000 });
await page.waitForTimeout(400);

const disk = () => page.evaluate(() => window.__rwPreview.timeline());
const find = (tl, id) => tl.tracks.flatMap((t) => t.items).find((i) => i.id === id) ?? null;
const look = page.locator("[data-session-look]");
const mixer = page.locator("[data-session-mixer]");
const layers = page.locator("[data-session-layers]");
const video = page.locator("video").first();
async function select(id) {
  const b = await page.locator(`[data-item="${id}"]`).first().boundingBox();
  assert(b, `${id} is not on screen`);
  await page.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
}
async function setRange(loc, v) {
  await loc.evaluate((el, v) => {
    el.value = String(v);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }, v);
}
const start = await disk();
const c2 = find(start, "clip-2");

await check("with one of the film's files in the player, the panels name clip-2 in the edit, say the player shows a file, and wait", async () => {
  await select("clip-2");
  await page.waitForSelector("[data-session-look] [data-edit-away]", { timeout: 4000 });
  const note = await look.locator("[data-edit-away]").innerText();
  assert(/not the edit/.test(note) && /export/.test(note), `the Look panel says "${note}"`);
  const head = await look.locator("[data-edit-target]").innerText();
  assert(head.includes("02-counter-wide.mp4"), `the Look panel names "${head}"`);
  const sub = await page.locator('[data-dock="mixer"] .dh').innerText();
  assert(sub.includes("02-counter-wide.mp4"), `the Mixer's header says "${sub}"`);
  assert(await look.locator("fieldset.pp-fs").first().evaluate((f) => f.disabled), "the Look tools change something while the player shows a file");
  assert(await mixer.locator("fieldset.pp-fs").first().evaluate((f) => f.disabled), "the Mixer tools change something while the player shows a file");
  assert(await layers.locator("[data-edit-away]").count(), "the Layers panel doesn't say the player shows a file");
  await page.screenshot({ path: join(SHOTS, `edittarget-away-${THEME}.png`) });
  return `"${note.replace(/\s+/g, " ").trim()}"`;
});

await check("Apply to the edit's clip puts the edit in the player and the tools on clip-2", async () => {
  await look.locator("[data-apply-edit]").click({ timeout: 3000 });
  await page.waitForFunction(() => !document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled, null, { timeout: 8000 });
  await page.waitForFunction(() => !document.querySelector("[data-edit-away]"), null, { timeout: 8000 });
  const head = await look.locator("[data-edit-target]").innerText();
  assert(head.includes("02-counter-wide.mp4"), `the Look panel names "${head}" after Apply`);
  return head.replace(/\s+/g, " ").trim();
});

let edited;
await check("exposure, gain and a title from Look, Mixer and Layers land on clip-2, sound-2 and the Edit timeline, set by hand", async () => {
  await select("clip-2");
  await page.waitForTimeout(300);
  const exp = look.locator(".fsl", { hasText: "Exposure" }).locator("input[type=range]");
  await setRange(exp, 1);
  await page.waitForTimeout(700);
  await setRange(mixer.locator(".ffader"), -20);
  await page.waitForTimeout(700);
  await layers.locator("[data-edit-layer-add], button:has-text('Add')").first().click({ timeout: 3000 }).catch(() => {});
  await page.locator("text=A big line across the picture").click({ timeout: 3000 }).catch(() => {});
  // Exported below whatever happens here, so a run where the docks change something else shows what the export has.
  edited = await disk();
  await page.waitForFunction(() => {
    const tl = window.__rwPreview.timeline();
    const items = tl.tracks.flatMap((t) => t.items);
    const v = items.find((i) => i.id === "clip-2");
    const s = items.find((i) => i.id === "sound-2");
    return v?.effects?.exposure === 1 && s?.effects?.gain_db === -20 && items.filter((i) => i.kind === "title").length === 3;
  }, null, { timeout: 6000 });
  edited = await disk();
  const t = edited.tracks.flatMap((x) => x.items).find((i) => i.kind === "title" && !["title-1", "title-2"].includes(i.id));
  assert(t.at >= c2.at - 0.05 && t.at < c2.at + (c2.out - c2.in), `the title starts at ${t.at}, not on clip-2 (${c2.at})`);
  const hand = (id) => JSON.stringify(find(edited, id).effects);
  assert(/exposure/.test(hand("clip-2")) && /set_by_hand/.test(hand("clip-2")), `clip-2's exposure is not kept as set by hand: ${hand("clip-2")}`);
  assert(/gain_db/.test(hand("sound-2")) && /set_by_hand/.test(hand("sound-2")), `sound-2's gain is not kept as set by hand: ${hand("sound-2")}`);
  for (const id of ["clip-1", "sound-1", "clip-3"]) assert(JSON.stringify(find(edited, id)) === JSON.stringify(find(start, id)), `${id} changed`);
  assert(await page.locator(`[data-item="${t.id}"]`).count(), "the title is not drawn on the Edit timeline");
  return `clip-2 ${hand("clip-2")}; sound-2 gain ${find(edited, "sound-2").effects.gain_db} dB; ${t.id} "${t.text}" at ${t.at.toFixed(2)} s for ${t.duration.toFixed(2)} s`;
});

await check("the player shows the change at once: the look on clip-2 and the new title over it", async () => {
  await page.waitForFunction(() => document.querySelector("video")?.style.filter.includes("brightness") || document.querySelector("video")?.style.filter.includes("rw-"), null, { timeout: 4000 });
  const filter = await video.evaluate((v) => v.style.filter);
  assert(await page.locator("[data-edit-titles-live] img").count(), "the new title is not drawn over the player");
  await page.screenshot({ path: join(SHOTS, `edittarget-applied-${THEME}.png`) });
  return `filter "${filter}"`;
});

/* ------------------------------------------------------------ the export */

const ff = (args) => execFileSync(FFMPEG, ["-hide_banner", "-loglevel", "error", "-y", ...args], { stdio: ["ignore", "pipe", "pipe"], maxBuffer: 64 << 20 });
const ffInfo = (args) => String(spawnSync(FFMPEG, ["-hide_banner", ...args], { encoding: "utf8", maxBuffer: 16 << 20 }).stderr ?? "");
const filmDir = (tl) => {
  const dir = mkdtempSync(join(process.env.RW_SCRATCH ?? tmpdir(), "rw-edittarget-"));
  mkdirSync(join(dir, "edit"), { recursive: true });
  mkdirSync(join(dir, "out", "clips"), { recursive: true });
  mkdirSync(join(dir, "assets", "music"), { recursive: true });
  const sources = new Set(tl.tracks.flatMap((t) => t.items).filter((i) => i.source).map((i) => i.source));
  for (const s of sources) {
    const to = join(dir, s);
    mkdirSync(dirname(to), { recursive: true });
    if (/\.mp4$/.test(s)) ff(["-f", "lavfi", "-i", "color=c=0x606060:s=640x360:r=30:d=12", "-f", "lavfi", "-i", "sine=f=440:r=48000:d=12", "-af", "volume=0.25,aformat=channel_layouts=stereo", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", to]);
    else if (/\.wav$/.test(s)) ff(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "160", to]);
    else if (/\.png$/.test(s)) ff(["-f", "lavfi", "-i", "color=c=white:s=64x32", "-frames:v", "1", to]);
  }
  // Small media, so the export is quick; the render scales to the edit's size.
  writeFileSync(join(dir, "edit", "timeline.json"), JSON.stringify({ ...tl, width: 640, height: 360 }, null, 2));
  return dir;
};
const gray = (file, t) => ff(["-ss", String(t), "-i", file, "-frames:v", "1", "-vf", "scale=640:360,format=gray", "-f", "rawvideo", "-"]);
const meanOf = (buf, x0, y0, x1, y1) => {
  let s = 0;
  let n = 0;
  for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) (s += buf[y * 640 + x]), n++;
  return s / n;
};
/** Pixels in the frame's middle band far (> 40 levels) from the band's own median: text drawn there. */
const inkOf = (buf) => {
  const px = [];
  for (let y = 120; y < 240; y++) for (let x = 64; x < 576; x++) px.push(buf[y * 640 + x]);
  const med = [...px].sort((a, b) => a - b)[px.length >> 1];
  return px.filter((v) => Math.abs(v - med) > 40).length / px.length;
};
const levelOf = (file, from, to) => {
  const out = ffInfo(["-ss", String(from), "-t", String(to - from), "-i", file, "-af", "volumedetect", "-vn", "-f", "null", "-"]);
  const m = /mean_volume:\s*(-?[\d.]+|-inf) dB/.exec(out);
  return m ? Number(m[1]) : NaN;
};

await check("the exported file has them: clip-2 brighter, its sound 20 dB down, and the title over it; clip-1 as it was", async () => {
  assert(EXPORTER, "RW_EXPORTER (timeline_export.exe) is not set");
  assert(edited, "no edited timeline to export");
  const dir = filmDir(edited);
  const rel = execFileSync(EXPORTER, [FFMPEG, dir], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 16 << 20 }).trim().split(/\r?\n/).pop();
  const file = join(dir, rel);
  const c1 = find(edited, "clip-1");
  const v2 = find(edited, "clip-2");
  const end1 = c1.at + (c1.out - c1.in);
  const end2 = v2.at + (v2.out - v2.in);
  // clip-1 after the sample's opening title (0.5 to 4 s), and the middle of clip-2.
  const t1 = (4.3 + end1) / 2;
  const t2 = (v2.at + end2) / 2;
  const f1 = gray(file, t1);
  const f2 = gray(file, t2);
  const luma1 = meanOf(f1, 0, 0, 160, 90);
  const luma2 = meanOf(f2, 0, 0, 160, 90);
  const ink1 = inkOf(f1);
  const ink2 = inkOf(f2);
  const db1 = levelOf(file, c1.at + 0.3, end1 - 0.6);
  const db2 = levelOf(file, v2.at + 0.6, end2 - 0.3);
  const said = `luma ${luma1.toFixed(1)} -> ${luma2.toFixed(1)}; level ${db1} -> ${db2} dB; title ink ${(ink1 * 100).toFixed(2)}% -> ${(ink2 * 100).toFixed(2)}%; ${file}`;
  assert(luma2 > luma1 + 25, `clip-2 is not brighter in the export: ${said}`);
  assert(db1 - db2 > 15 && db1 - db2 < 25, `clip-2's sound is not 20 dB down in the export: ${said}`);
  assert(ink2 > 0.004 && ink1 < 0.001, `no title over clip-2 in the export: ${said}`);
  return said;
});

if (errors.length) {
  failed++;
  console.log(`FAIL page errors — ${errors.join(" | ")}`);
}
await browser.close();
console.log(failed ? `${failed} FAILED (${THEME})` : `ALL PASSED (${THEME})`);
process.exit(failed ? 1 : 0);
