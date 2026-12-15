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
// After a review of the first build: the same with the Edit timeline panel closed (the film's edit is
// read whenever Look, the Audio mixer or Layers is open, and the target follows the player's
// playhead); the two choices as buttons that don't overlap, shown once; "Change only this file"
// starting from the file as it is, with nothing of the edit clip's written to it; and the new title
// seen over the player (not at opacity 0, on its first frame).
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:  RW_FFMPEG=<ffmpeg.exe> RW_EXPORTER=<timeline_export.exe> node tests/edittarget.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME (light|dark, default dark),
// RW_SCRATCH (a folder for the test film; default the OS temp folder).
import { createRequire } from "node:module";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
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

const CLIP = readFileSync(join(here, "fixtures", "preview-clip.mp4"));
const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const errors = [];
/** The chat-made sample film in a new tab (its own pretend disk), with these panels open in Manual. */
async function openFilm(panels) {
  const p = await browser.newPage({ viewport: { width: 1900, height: 1300 } });
  p.on("pageerror", (e) => errors.push(String(e)));
  await p.addInitScript(
    ([theme, manual]) => {
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, rowOpened: true, panes: { studio: { edit: 380, row: 300 } }, open: { auto: ["director", "edit"], manual } }));
    },
    [THEME, panels],
  );
  // The preview plays every file as /preview-clip.mp4, which app/public doesn't carry (it's git-ignored):
  // served from the fixtures, so the player has a real 12 s video and its time strip is the edit's length.
  // With byte ranges, as the app serves media, so the player can seek in it (tests/edit.e2e.mjs).
  await p.route("**/preview-clip.mp4", (route) => {
    const m = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
    if (!m) return route.fulfill({ status: 200, body: CLIP, contentType: "video/mp4", headers: { "accept-ranges": "bytes" } }).catch(() => {});
    const [from, to] = [Number(m[1]), m[2] ? Number(m[2]) : CLIP.length - 1];
    return route.fulfill({ status: 206, body: CLIP.subarray(from, to + 1), contentType: "video/mp4", headers: { "accept-ranges": "bytes", "content-range": `bytes ${from}-${to}/${CLIP.length}` } }).catch(() => {});
  });
  // ?chats=1: a film made by its chats, as the newcomer's was; aiclips=off: the AI doesn't set the clips meanwhile.
  await p.goto(URL0 + "?clip=1&chats=1&aiclips=off");
  if (panels.includes("edit")) await p.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  // ?clip=1 puts one of the film's files in the player after 2.5 s.
  await p.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4")), null, { timeout: 30000 });
  await p.waitForTimeout(400);
  return p;
}
const page = await openFilm(["edit", "look", "mixer", "contents"]);
/**
 * The edit's preview is made and in the player, and paused. (It plays when it is made; the preview
 * serves the file and the edit's preview as one video, so a play from the file's last frame starts
 * over at 0:00, away from the clip. Paused, the playhead stays where the panels and the checks put it.)
 */
async function paused(p) {
  await p.waitForFunction(() => window.__rwPreview.timelineCalls().some((c) => c.cmd === "timeline_render"), null, { timeout: 8000 });
  await p.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4") && v.readyState >= 1 && v.duration > 11), null, { timeout: 10000 });
  await p.waitForTimeout(900);
  if ((await p.locator(".playb").getAttribute("aria-label")) === "Pause") await p.locator(".playb").click();
  await p.waitForTimeout(200);
}
/** Two boxes share no pixel. */
const apart = (a, b) => a.x + a.width <= b.x + 0.5 || b.x + b.width <= a.x + 0.5 || a.y + a.height <= b.y + 0.5 || b.y + b.height <= a.y + 0.5;
/**
 * The waiting notice's two choices, as a newcomer meets them: two buttons that don't run into each
 * other, the one that changes the film filled and saying it is what exports, the other quieter and
 * saying it is not exported; and the pair shown once, not in every panel.
 */
async function choices(p) {
  const apply = p.locator("[data-apply-edit]");
  const only = p.locator("[data-file-only]");
  assert((await apply.count()) === 1 && (await only.count()) === 1, `the two choices show ${await apply.count()} and ${await only.count()} times at once, not once`);
  const a = await apply.boundingBox();
  const b = await only.boundingBox();
  assert(a && b, "a choice is not on screen");
  assert(apart(a, b), `the two choices overlap: ${JSON.stringify(a)} and ${JSON.stringify(b)}`);
  const words = [await apply.innerText(), await only.innerText()].map((w) => w.replace(/\s+/g, " ").trim());
  assert(/what exports/.test(words[0]), `the choice that changes the film says "${words[0]}"`);
  assert(/not exported/.test(words[1]), `the choice that changes only the file says "${words[1]}"`);
  const paint = (l) => l.evaluate((el) => { const c = getComputedStyle(el); return { bg: c.backgroundColor, shadow: c.boxShadow, h: el.scrollHeight - el.clientHeight, w: el.scrollWidth - el.clientWidth }; });
  const pa = await paint(apply);
  const pb = await paint(only);
  const clear = (c) => c === "rgba(0, 0, 0, 0)" || c === "transparent";
  assert(!clear(pa.bg), `the choice that changes the film is not a filled button (background ${pa.bg})`);
  assert(!clear(pb.bg) || pb.shadow !== "none", "the choice that changes only the file doesn't look like a button (no fill, no outline)");
  assert(pa.bg !== pb.bg, "the two choices look alike: the one that exports is not the prominent one");
  for (const [n, q] of [["film", pa], ["file", pb]]) assert(q.h <= 1 && q.w <= 1, `the ${n} choice's words don't fit its button (${q.w} px wide, ${q.h} px tall over)`);
  return words;
}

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
  assert(await mixer.locator("[data-edit-away]").count(), "the Audio mixer doesn't say the player shows a file");
  await page.screenshot({ path: join(SHOTS, `edittarget-away-${THEME}.png`) });
  const words = await choices(page);
  assert(words[0].includes("02-counter-wide.mp4"), `the choice that changes the film doesn't name the clip: "${words[0]}"`);
  return `"${note.replace(/\s+/g, " ").trim()}"`;
});

await check("Change <clip> in the film puts the edit in the player and the tools on clip-2", async () => {
  await page.locator("[data-apply-edit]").first().click({ timeout: 3000 });
  await page.waitForFunction(() => !document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled, null, { timeout: 8000 });
  await page.waitForFunction(() => !document.querySelector("[data-edit-away]"), null, { timeout: 8000 });
  const head = await look.locator("[data-edit-target]").innerText();
  assert(head.includes("02-counter-wide.mp4"), `the Look panel names "${head}" after Apply`);
  await paused(page);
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
  // Drawn, and seen: a title that fades in is at nothing on its first frame, where it was put.
  await page.waitForTimeout(400);
  const seen = await page.locator("[data-edit-titles-live] img").evaluateAll((imgs) => imgs.map((i) => Number(getComputedStyle(i).opacity)));
  assert(Math.max(...seen) > 0.5, `the new title is drawn over the player at opacity ${seen.join(", ")}: nothing to see`);
  await page.screenshot({ path: join(SHOTS, `edittarget-applied-${THEME}.png`) });
  return `filter "${filter}"; title opacity ${seen.join(", ")}`;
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

/* ------------------------------------------------------------ the Edit timeline panel closed */

// 0.9.2 review: the film's edit was read only while the Edit timeline panel was open, so with Look,
// the Audio mixer and Layers alone (as Manual opens) the panels still changed the file in the
// player, with no word about the export.
const finishSets = (p) => p.evaluate(() => window.__rwPreview.finishCalls().filter((c) => c.cmd === "finish_settings_set"));
const headOf = async (p, dock) => (await p.locator(`[data-session-${dock}] [data-edit-target]`).innerText()).replace(/\s+/g, " ").trim();
const exposureOf = (p) => p.locator("[data-session-look] .fsl", { hasText: "Exposure" }).locator("input[type=range]");
{
  const p = await openFilm(["look", "mixer", "contents"]);
  await check("with the Edit timeline panel closed, the panels still wait on the edit's clip, and nothing goes to the file in the player", async () => {
    assert(!(await p.locator('[data-dock="edit"]').count()), "the Edit timeline panel is open");
    await p.waitForSelector("[data-session-look] [data-edit-away]", { timeout: 6000 });
    assert(await p.locator("[data-session-look] fieldset.pp-fs").first().evaluate((f) => f.disabled), "the Look tools change the file in the player");
    assert(await p.locator("[data-session-mixer] fieldset.pp-fs").first().evaluate((f) => f.disabled), "the Mixer tools change the file in the player");
    assert(await p.locator("[data-session-layers] [data-edit-away]").count(), "the Layers panel doesn't say the player shows a file");
    const words = await choices(p);
    await p.screenshot({ path: join(SHOTS, `edittarget-closed-away-${THEME}.png`) });
    assert((await finishSets(p)).length === 0, "something was written to the file's own settings");
    return `"${words.join('" / "')}"`;
  });
  await check("with the Edit timeline panel closed, the first choice puts the edit in the player, and Look changes the clip under the player's playhead", async () => {
    await p.locator("[data-apply-edit]").first().click({ timeout: 3000 });
    await p.waitForFunction(() => !document.querySelector("[data-edit-away]") && document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled === false, null, { timeout: 8000 });
    // The edit's preview is made, and in the player.
    await paused(p);
    const strip = await p.locator(".scrub .trk").boundingBox();
    assert(strip, "the player has no time strip");
    // The player's time strip, 20% in: clip-1.
    await p.mouse.click(strip.x + strip.width * 0.2, strip.y + strip.height / 2);
    await p.waitForFunction(() => /01-doors-open\.mp4/.test(document.querySelector("[data-session-look] [data-edit-target]")?.textContent ?? ""), null, { timeout: 4000 });
    const head1 = await headOf(p, "look");
    // And 75% in: clip-2. No Edit timeline is on screen to move its playhead, so the player's leads.
    await p.mouse.click(strip.x + strip.width * 0.75, strip.y + strip.height / 2);
    await p.waitForFunction(() => /02-counter-wide\.mp4/.test(document.querySelector("[data-session-look] [data-edit-target]")?.textContent ?? ""), null, { timeout: 4000 }).catch(() => {});
    const head2 = await headOf(p, "look");
    assert(head2.includes("02-counter-wide.mp4"), `with the player 75% in (on clip-2) the Look panel names "${head2}"`);
    await setRange(exposureOf(p), 0.7);
    await p.waitForFunction(() => window.__rwPreview.timeline().tracks.flatMap((t) => t.items).find((i) => i.id === "clip-2")?.effects?.exposure === 0.7, null, { timeout: 5000 });
    const tl = await p.evaluate(() => window.__rwPreview.timeline());
    assert(find(tl, "clip-1").effects?.exposure === undefined, "clip-1 changed too");
    assert((await finishSets(p)).length === 0, `the file's own settings were written: ${JSON.stringify(await finishSets(p)).slice(0, 300)}`);
    return `"${head1}" then "${head2}"; clip-2 ${JSON.stringify(find(tl, "clip-2").effects)}; 0 writes to the file`;
  });
  await p.close();
}

/* ------------------------------------------------------------ Change only this file */

// 0.9.2 review: while the panels wait they show the edit clip's look and sound; "Change only this
// file" handed those to the file's own tools, which wrote them to the file 350 ms later.
{
  const p = await openFilm(["edit", "look", "mixer", "contents"]);
  const FILE = "out/reelwright-launch-16x9.mp4";
  await check("Change only this file starts from the file as it is: the edit clip's look and sound are not copied onto it", async () => {
    const b = await p.locator('[data-item="clip-2"]').first().boundingBox();
    await p.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
    await p.waitForSelector("[data-session-look] [data-edit-away]", { timeout: 4000 });
    // The chat gives clip-2 a look and sound-2 a level.
    await p.evaluate(() => {
      const tl = window.__rwPreview.timeline();
      const all = tl.tracks.flatMap((t) => t.items);
      all.find((i) => i.id === "clip-2").effects = { exposure: 0.8, contrast: 0.5 };
      all.find((i) => i.id === "sound-2").effects = { gain_db: -12 };
      return window.__rwPreview.chatWritesTimeline(tl);
    });
    await p.waitForFunction(() => [...document.querySelectorAll("[data-session-look] .fsl")].find((e) => /Exposure/.test(e.innerText))?.querySelector("input[type=range]")?.value === "0.8", null, { timeout: 5000 });
    await p.locator("[data-file-only]").first().click({ timeout: 3000 });
    await p.waitForSelector('[data-edit-away="file"]', { timeout: 4000 });
    await p.waitForTimeout(2500);
    const sets = await finishSets(p);
    const onDisk = await p.evaluate((f) => window.__rwPreview.finishFile(f, undefined) ?? window.__rwPreview.finishFile(), FILE);
    const filter = await p.locator("video").first().evaluate((v) => v.style.filter);
    const exp = await exposureOf(p).inputValue();
    const fader = await p.locator("[data-session-mixer] .ffader").inputValue();
    await p.screenshot({ path: join(SHOTS, `edittarget-fileonly-${THEME}.png`) });
    assert(sets.length === 0, `with nothing touched, the file's settings were written: ${JSON.stringify(sets.map((c) => c.args.changes))}`);
    assert(onDisk === null, `the file has settings: ${JSON.stringify(onDisk).slice(0, 200)}`);
    assert(!/brightness|contrast\((?!1\))/.test(filter), `the player shows the file with the edit clip's look: "${filter}"`);
    assert(Number(exp) === 0 && Number(fader) === 0, `the file's tools start at exposure ${exp}, level ${fader} dB`);
    const note = (await p.locator('[data-session-look] [data-edit-away], [data-edit-away="file"]').first().innerText()).replace(/\s+/g, " ").trim();
    assert(/not/.test(note) && /export/.test(note), `the notice says "${note}"`);
    return `0 writes, no settings file, filter "${filter}", exposure ${exp}, level ${fader} dB; "${note}"`;
  });
  await check("a change then made on the file goes to the file alone, and the edit's clip keeps its own", async () => {
    await setRange(exposureOf(p), -0.6);
    await p.waitForFunction(() => window.__rwPreview.finishCalls().some((c) => c.cmd === "finish_settings_set"), null, { timeout: 5000 });
    await p.waitForTimeout(600);
    const sets = await finishSets(p);
    const changes = Object.assign({}, ...sets.map((c) => c.args.changes));
    assert(JSON.stringify(Object.keys(changes)) === '["exposure"]' && changes.exposure === -0.6, `the file was given ${JSON.stringify(changes)}`);
    const tl = await p.evaluate(() => window.__rwPreview.timeline());
    const fx = find(tl, "clip-2").effects;
    assert(fx.exposure === 0.8 && fx.contrast === 0.5 && find(tl, "sound-2").effects.gain_db === -12, `the edit's clip changed: ${JSON.stringify(fx)}`);
    return `file ${JSON.stringify(changes)}; clip-2 ${JSON.stringify(fx)}`;
  });
  await p.close();
}

if (errors.length) {
  failed++;
  console.log(`FAIL page errors — ${errors.join(" | ")}`);
}
await browser.close();
console.log(failed ? `${failed} FAILED (${THEME})` : `ALL PASSED (${THEME})`);
process.exit(failed ? 1 : 0);
