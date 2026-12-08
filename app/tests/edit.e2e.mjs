// Headless interaction checks for the Edit dock (0.7.0), driven through the browser preview:
// real pointer drags and key presses on the dock, then assertions on the timeline JSON the preview's
// mock of the engine received (preview/timeline.ts, read through window.__rwPreview). Screenshots
// at 1600x1000 in light and dark are written for a person to look at.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/edit.e2e.mjs
// The shots' picture comes from tests/fixtures/preview-clip.mp4 (served in place of the git-ignored
// app/public copy), so nothing outside the repository is needed.
// Environment:
//   RW_PLAYWRIGHT  a node_modules folder that holds playwright (else `import("playwright")`)
//   RW_PREVIEW_URL the preview's address (default http://localhost:1479/)
//   RW_SHOTS       where screenshots go (default tests/out next to this file)
//   RW_BROWSER     a Playwright channel (default msedge)
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
mkdirSync(SHOTS, { recursive: true });
// 12 s of ffmpeg's testsrc2 at 320x180, 15 fps, no sound (102 KB): the picture for every shot.
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with this test`);

const results = [];
let failed = 0;
async function check(name, fn) {
  const t0 = Date.now();
  try {
    const note = await fn();
    results.push({ name, ok: true, ms: Date.now() - t0, note: note ?? "" });
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    results.push({ name, ok: false, ms: Date.now() - t0, note: String(e?.message ?? e) });
    console.log(`FAIL ${name} — ${e?.stack ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}
const near = (a, b, tol, what) => assert(Math.abs(a - b) <= tol, `${what}: expected ${b}, got ${a}`);
const FRAME = 1 / 30;

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function open(query = "", theme = "light") {
  const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview's engine mock shows every shot as /preview-clip.mp4, which app/public doesn't carry
  // (it is git-ignored): the test serves its own synthetic copy, so a fresh checkout runs as is.
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.addInitScript((theme) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
  }, theme);
  await page.goto(URL0 + query);
  await page.waitForSelector(".edtl, .edempty", { timeout: 30000 });
  return { page, errors };
}

/* ------------------------------------------------------------ helpers over the page */

const disk = (page) => page.evaluate(() => window.__rwPreview.timeline());
const rev = (page) => page.evaluate(() => window.__rwPreview.timelineRevision());
const calls = (page) => page.evaluate(() => window.__rwPreview.timelineCalls());
async function saved(page, before) {
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() > b, before, { timeout: 5000 });
  await page.waitForTimeout(60);
  return disk(page);
}
const find = (tl, id) => {
  for (const t of tl.tracks) {
    const it = t.items.find((i) => i.id === id);
    if (it) return { track: t.id, ...it };
  }
  return null;
};
const dur = (it) => (it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration);
const box = async (page, sel) => {
  const b = await page.locator(sel).first().boundingBox();
  assert(b, `${sel} is not on screen`);
  return b;
};
/** Pixels per second, measured from an item on screen. */
async function pps(page, id) {
  const tl = await disk(page);
  const b = await box(page, `[data-item="${id}"]`);
  return b.width / dur(find(tl, id));
}
async function drag(page, x0, y0, x1, y1, steps = 12) {
  await page.mouse.move(x0, y0);
  await page.mouse.down();
  for (let i = 1; i <= steps; i++) await page.mouse.move(x0 + ((x1 - x0) * i) / steps, y0 + ((y1 - y0) * i) / steps);
  await page.mouse.up();
}
// The app turns `title` into its own tooltip (data-tip) and keeps the name in aria-label.
const tool = (page, name) => page.locator(`.edseg button[aria-label^="${name}"]`).click();
const corner = (page) => page.locator(".edcorner span").innerText();
async function focusLanes(page) {
  // The keys go to the tracks area, as after a click on it (Tab reaches it too).
  await page.locator(".edtl").focus();
}

/* ------------------------------------------------------------ the checks */

const { page, errors } = await open();
await page.waitForSelector('[data-item="clip-1"]');
const start = await disk(page);

await check("the Docks menu names both timelines", async () => {
  await page.locator('button[data-menu="Docks"]').click();
  const text = await page.locator(".pop.menu-dd").first().innerText();
  await page.keyboard.press("Escape");
  assert(text.includes("Animation timeline"), "no 'Animation timeline' in the Docks menu");
  assert(text.includes("Edit timeline"), "no 'Edit timeline' in the Docks menu");
  return "Docks menu has Edit timeline and Animation timeline";
});

await check("the fixture is drawn: tracks, clips with poster frames, waveforms, titles", async () => {
  const heads = await page.locator(".edhead b").allInnerTexts();
  assert(heads.join(",") === "V2,V1,A1,A2", `track order ${heads}`);
  await page.waitForFunction(() => [...document.querySelectorAll("canvas.edth")].some((c) => c.getContext("2d").getImageData((c.width / 2) | 0, (c.height / 2) | 0, 1, 1).data[3] > 0), null, { timeout: 15000 });
  const drawn = await page.evaluate(() => [...document.querySelectorAll("canvas.edth")].filter((c) => c.getContext("2d").getImageData((c.width / 2) | 0, (c.height / 2) | 0, 1, 1).data[3] > 0).length);
  const waves = await page.locator(".edwave path").count();
  const titles = await page.locator(".edit.k-ttl").count();
  assert(drawn > 0 && waves >= 9 && titles === 2, `drawn ${drawn}, waves ${waves}, titles ${titles}`);
  return `${drawn} poster frames painted, ${waves} waveforms, ${titles} titles`;
});

// Snapping off for the measured drags, so the asserted times are exactly the dragged distance.
await page.locator('.edbar button[aria-label^="Snapping is on"]').click();

await check("drag a title 3 s later on its track", async () => {
  const p = await pps(page, "title-2");
  const b = await box(page, '[data-item="title-2"]');
  const r0 = await rev(page);
  await drag(page, b.x + b.width / 2, b.y + b.height / 2, b.x + b.width / 2 + 3 * p, b.y + b.height / 2);
  const tl = await saved(page, r0);
  near(find(tl, "title-2").at, 17, 2 * FRAME, "title-2.at");
  assert(find(tl, "title-2").track === "V2", "title-2 left V2");
  return `title-2 at ${find(tl, "title-2").at.toFixed(3)} s`;
});

await check("drag a clip up a track: picture to V2, its sound stays on A1", async () => {
  const b = await box(page, '[data-item="clip-5"]');
  const v2 = await box(page, '.edlane[data-track="V2"]');
  const r0 = await rev(page);
  await drag(page, b.x + b.width / 2, b.y + b.height / 2, b.x + b.width / 2, v2.y + v2.height / 2);
  const tl = await saved(page, r0);
  const c = find(tl, "clip-5");
  const s = find(tl, "sound-5");
  assert(c.track === "V2", `clip-5 on ${c.track}`);
  near(c.at, 25, 1e-6, "clip-5.at");
  assert(s.track === "A1", `sound-5 on ${s.track}`);
  near(s.at, 25, 1e-6, "sound-5.at");
  assert(!tl.tracks.find((t) => t.id === "V1").items.some((i) => i.id === "clip-5"), "clip-5 still on V1");
  return "clip-5 now on V2 at 25 s, sound-5 still on A1 at 25 s";
});

await check("trim a clip's end 1 s shorter (its sound follows, nothing else moves)", async () => {
  const p = await pps(page, "clip-7");
  const b = await box(page, '[data-item="clip-7"]');
  const r0 = await rev(page);
  const before = await disk(page);
  await drag(page, b.x + b.width - 2, b.y + b.height / 2, b.x + b.width - 2 - p, b.y + b.height / 2);
  const tl = await saved(page, r0);
  near(find(tl, "clip-7").out, 6.5, 2 * FRAME, "clip-7.out");
  near(find(tl, "sound-7").out, 6.5, 2 * FRAME, "sound-7.out");
  near(find(tl, "clip-8").at, find(before, "clip-8").at, 1e-6, "clip-8.at (unmoved)");
  return `clip-7 out ${find(tl, "clip-7").out.toFixed(3)}, clip-8 stays at ${find(tl, "clip-8").at}`;
});

await check("ripple trim (B): shorten clip-2 by 1 s and everything after moves up", async () => {
  await tool(page, "Ripple");
  const before = await disk(page);
  const p = await pps(page, "clip-2");
  const b = await box(page, '[data-item="clip-2"]');
  const r0 = await rev(page);
  await drag(page, b.x + b.width - 2, b.y + b.height / 2, b.x + b.width - 2 - p, b.y + b.height / 2);
  const tl = await saved(page, r0);
  const d = find(before, "clip-2").out - find(tl, "clip-2").out;
  near(d, 1, 2 * FRAME, "clip-2 shortened by");
  for (const id of ["clip-3", "clip-4", "sound-3", "sound-4", "clip-8", "title-2", "image-1"]) near(find(tl, id).at, find(before, id).at - d, 1e-4, `${id}.at`);
  near(find(tl, "music-1").at, find(before, "music-1").at, 1e-6, "music-1.at (spans the cut, stays)");
  assert(find(tl, "clip-4").transition_in?.duration === 0.5, "the dissolve into clip-4 survived");
  return `rippled by ${d.toFixed(3)} s on V1, V2 and A1; the music under it stayed`;
});

await check("roll (R): move the cut between clip-1 and clip-2 0.5 s later", async () => {
  await tool(page, "Roll");
  const before = await disk(page);
  const p = await pps(page, "clip-1");
  const b = await box(page, '[data-item="clip-1"]');
  const r0 = await rev(page);
  await drag(page, b.x + b.width - 2, b.y + b.height / 2, b.x + b.width - 2 + 0.5 * p, b.y + b.height / 2);
  const tl = await saved(page, r0);
  const d = find(tl, "clip-1").out - find(before, "clip-1").out;
  near(d, 0.5, 2 * FRAME, "clip-1 longer by");
  near(find(tl, "clip-2").at, find(before, "clip-2").at + d, 1e-4, "clip-2.at");
  near(find(tl, "clip-2").in, find(before, "clip-2").in + d, 1e-4, "clip-2.in");
  near(find(tl, "clip-2").at + dur(find(tl, "clip-2")), find(before, "clip-2").at + dur(find(before, "clip-2")), 1e-4, "clip-2's end (unmoved)");
  near(find(tl, "sound-2").at, find(tl, "clip-2").at, 1e-6, "sound-2 rolled with it");
  return `cut rolled ${d.toFixed(3)} s; clip-2 keeps its end`;
});

await check("slip (Y): clip-6 shows 1 s later footage, same place and length", async () => {
  await tool(page, "Slip");
  const before = await disk(page);
  const p = await pps(page, "clip-6");
  const b = await box(page, '[data-item="clip-6"]');
  const r0 = await rev(page);
  await drag(page, b.x + b.width / 2, b.y + b.height - 8, b.x + b.width / 2 - p, b.y + b.height - 8);
  const tl = await saved(page, r0);
  const c0 = find(before, "clip-6");
  const c1 = find(tl, "clip-6");
  near(c1.in - c0.in, 1, 2 * FRAME, "clip-6.in moved by");
  near(c1.out - c0.out, c1.in - c0.in, 1e-6, "clip-6.out moved the same");
  near(c1.at, c0.at, 1e-6, "clip-6.at");
  near(find(tl, "sound-6").in, c1.in, 1e-6, "sound-6 slipped with it");
  return `in ${c0.in} → ${c1.in.toFixed(3)}, out ${c0.out} → ${c1.out.toFixed(3)}`;
});

await check("split at the playhead (S): clip-8 and its sound split, the halves linked", async () => {
  await tool(page, "Select");
  const before = await disk(page);
  const c8 = find(before, "clip-8");
  const t = c8.at + 3;
  const ruler = await box(page, ".edruler");
  const lane = await box(page, '.edlane[data-track="V1"]');
  const p = await pps(page, "clip-8");
  const x = lane.x + t * p;
  await page.mouse.click(x, ruler.y + ruler.height / 2);
  const r0 = await rev(page);
  await page.keyboard.press("s");
  const tl = await saved(page, r0);
  const v1 = tl.tracks.find((x) => x.id === "V1").items;
  const left = find(tl, "clip-8");
  const right = v1.find((i) => Math.abs(i.at - (left.at + dur(left))) < 1e-6 && i.source === c8.source && i.id !== "clip-8");
  assert(right, "no right half after clip-8");
  near(right.in, left.out, 1e-6, "right.in = left.out");
  near(left.at + dur(left) + dur(right), c8.at + dur(c8), 1e-6, "the halves cover the original");
  const rs = find(tl, right.link);
  assert(rs && rs.track === "A1" && rs.link === right.id, "the right halves are not linked partners");
  near(left.at + dur(left), t, 2 * FRAME, "split time");
  return `split at ${(left.at + dur(left)).toFixed(3)} s into clip-8 and ${right.id} (sound ${rs.id})`;
});

await check("ripple delete (Shift+Delete) clip-6: the gap closes", async () => {
  const before = await disk(page);
  const c6 = find(before, "clip-6");
  const b = await box(page, '[data-item="clip-6"]');
  await page.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
  const selected = await page.locator(".edit.on").count();
  assert(selected === 2, `clicking clip-6 selected ${selected} items (expected it and its sound)`);
  const r0 = await rev(page);
  await page.keyboard.press("Shift+Delete");
  const tl = await saved(page, r0);
  assert(!find(tl, "clip-6") && !find(tl, "sound-6"), "clip-6 or sound-6 still there");
  for (const id of ["clip-7", "sound-7"]) near(find(tl, id).at, find(before, id).at - dur(c6), 1e-4, `${id}.at`);
  near(find(tl, "music-1").at, find(before, "music-1").at, 1e-6, "music-1.at");
  return `clip-7 moved up ${dur(c6)} s`;
});

let beforeDissolve;
await check("drag at a cut adds a dissolve: clip-2 overlaps clip-1, its sound crossfades", async () => {
  beforeDissolve = await disk(page);
  const handle = await box(page, '[data-cut="clip-2"]');
  const p = await pps(page, "clip-1");
  const r0 = await rev(page);
  await drag(page, handle.x + handle.width / 2, handle.y + handle.height / 2, handle.x + handle.width / 2 - 0.5 * p, handle.y + handle.height / 2);
  const tl = await saved(page, r0);
  const c2 = find(tl, "clip-2");
  assert(c2.transition_in?.type === "dissolve", "no dissolve on clip-2");
  near(c2.transition_in.duration, 0.5, 3 * FRAME, "dissolve length");
  const c1 = find(tl, "clip-1");
  near(c1.at + dur(c1) - c2.at, c2.transition_in.duration, 1e-4, "overlap equals the dissolve");
  near(c2.at + dur(c2), find(beforeDissolve, "clip-2").at + dur(find(beforeDissolve, "clip-2")), 1e-4, "clip-2's end (unmoved)");
  assert(find(tl, "sound-2").transition_in?.duration === c2.transition_in.duration, "sound-2 has no matching crossfade");
  assert(await page.locator('[data-trans="clip-2"]').count(), "the dissolve is not drawn");
  return `dissolve ${c2.transition_in.duration.toFixed(3)} s`;
});

await check("undo (Ctrl+Z) takes the dissolve back through timeline_undo; redo (Ctrl+Y) puts it back", async () => {
  const n0 = (await calls(page)).filter((c) => c.cmd === "timeline_undo").length;
  const r0 = await rev(page);
  await focusLanes(page);
  await page.keyboard.press("Control+z");
  const tl = await saved(page, r0);
  assert((await calls(page)).filter((c) => c.cmd === "timeline_undo").length === n0 + 1, "timeline_undo was not called");
  assert(JSON.stringify(tl) === JSON.stringify(beforeDissolve), "undo did not restore the timeline from before the dissolve");
  await page.waitForFunction(() => !document.querySelector('[data-trans="clip-2"]'));
  const r1 = await rev(page);
  await page.keyboard.press("Control+y");
  const again = await saved(page, r1);
  assert(find(again, "clip-2").transition_in?.type === "dissolve", "redo did not bring the dissolve back");
  return "undo restored the exact previous file; redo saved the dissolve again";
});

await check("J/K/L and arrow keys move the playhead", async () => {
  const ruler = await box(page, ".edruler");
  await page.mouse.click(ruler.x + 300, ruler.y + 14);
  const t0 = await corner(page);
  await page.keyboard.press("ArrowRight");
  const t1 = await corner(page);
  // hh:mm:ss:ff to frames at 30 fps.
  const frames = (s) => {
    const [h, m, sec, f] = s.split(":").map(Number);
    return ((h * 60 + m) * 60 + sec) * 30 + f;
  };
  assert(frames(t1) - frames(t0) === 1, `Right moved ${frames(t1) - frames(t0)} frames`);
  await page.keyboard.press("l");
  await page.waitForTimeout(600);
  await page.keyboard.press("k");
  const t2 = await corner(page);
  assert(frames(t2) - frames(t1) >= 10, `L played only ${frames(t2) - frames(t1)} frames`);
  await page.keyboard.press("j");
  await page.waitForTimeout(400);
  await page.keyboard.press("k");
  const t3 = await corner(page);
  assert(frames(t3) < frames(t2), "J did not go back");
  return `${t0} → Right ${t1} → L/K ${t2} → J/K ${t3}`;
});

await check("M adds a marker at the playhead", async () => {
  const n0 = (await disk(page)).markers.length;
  const r0 = await rev(page);
  await page.keyboard.press("m");
  const tl = await saved(page, r0);
  assert(tl.markers.length === n0 + 1, "no new marker");
  return `${tl.markers.length} markers`;
});

await check("the title tool (T) puts a title where clicked and the inspector edits its text", async () => {
  await page.keyboard.press("t");
  const lane = await box(page, '.edlane[data-track="V2"]');
  const p = await pps(page, "clip-1");
  const r0 = await rev(page);
  await page.mouse.click(lane.x + 8.6 * p, lane.y + lane.height / 2);
  const tl = await saved(page, r0);
  const added = tl.tracks.flatMap((t) => t.items.map((i) => ({ ...i, track: t.id }))).find((i) => i.kind === "title" && !start.tracks.some((t) => t.items.some((x) => x.id === i.id)));
  assert(added, "no new title");
  const field = page.locator('.edins .edf input').first();
  await field.fill("Opening day");
  const r1 = await rev(page);
  await field.press("Enter");
  const tl2 = await saved(page, r1);
  assert(find(tl2, added.id).text === "Opening day", "the title text did not save");
  return `${added.id} on ${added.track} at ${added.at.toFixed(2)} s, text saved`;
});

await check("snapping on: an item dropped 5 px from the playhead lands on it", async () => {
  await focusLanes(page);
  await page.keyboard.press("v");
  await page.locator('.edbar button[aria-label^="Snapping is off"]').click();
  const before = await disk(page);
  // The longest item on V2 (earlier splits leave some slivers), grabbed in its middle.
  const it = before.tracks.find((t) => t.id === "V2").items.slice().sort((x, y) => dur(y) - dur(x))[0];
  const p = await pps(page, it.id);
  assert(5 / p > 2 * FRAME, `5 px is only ${(5 / p).toFixed(3)} s at this zoom; the check would prove nothing`);
  // A playhead time where nothing else (an edge on any track, a marker) is within 12 px of the drop,
  // so the only thing to snap to is the playhead.
  const others = [...before.tracks.flatMap((t) => t.items.filter((i) => i.id !== it.id).flatMap((i) => [i.at, i.at + dur(i)])), ...before.markers.map((m) => m.at)];
  const clear = (t) => others.every((e) => Math.abs(e - (t + 5 / p)) * p > 12 && Math.abs(e - (t + 5 / p + dur(it))) * p > 12);
  const want = [2, 2.5, 3, 3.5, 4, 1.5, 4.5, 5].map((k) => it.at - k).find((t) => t > 0.5 && clear(t));
  assert(want !== undefined, "no clear spot for the playhead");
  const ruler = await box(page, ".edruler");
  const lane = await box(page, '.edlane[data-track="V2"]');
  await page.mouse.click(lane.x + want * p, ruler.y + ruler.height - 6);
  const [h, m, s, f] = (await corner(page)).split(":").map(Number);
  const T = h * 3600 + m * 60 + s + f / 30;
  const b = await box(page, `[data-item="${it.id}"]`);
  const r0 = await rev(page);
  await drag(page, b.x + b.width / 2, b.y + b.height / 2, b.x + b.width / 2 + (T - it.at) * p + 5, b.y + b.height / 2);
  const tl = await saved(page, r0);
  near(find(tl, it.id).at, T, FRAME / 2, `${it.id}.at (snapped to the playhead)`);
  return `${it.id}: playhead ${T.toFixed(3)} s; dropped ${(5 / p).toFixed(2)} s off, landed at ${find(tl, it.id).at.toFixed(3)} s`;
});

await check("mute A2 and lock V2 from their heads; a locked track does not move", async () => {
  let r0 = await rev(page);
  await page.locator('.edhead button[aria-label="Mute A2"]').click();
  let tl = await saved(page, r0);
  assert(tl.tracks.find((t) => t.id === "A2").muted === true, "A2 is not muted in the file");
  r0 = await rev(page);
  await page.locator('.edhead button[aria-label^="Lock V2"]').click();
  tl = await saved(page, r0);
  assert(tl.tracks.find((t) => t.id === "V2").locked === true, "V2 is not locked in the file");
  // A drag on the locked track changes nothing and saves nothing.
  const it = tl.tracks.find((t) => t.id === "V2").items.slice().sort((x, y) => dur(y) - dur(x))[0];
  const b = await box(page, `[data-item="${it.id}"]`);
  const r1 = await rev(page);
  await drag(page, b.x + b.width / 2, b.y + b.height / 2, b.x + b.width / 2 - 120, b.y + b.height / 2);
  await page.waitForTimeout(300);
  assert((await rev(page)) === r1, "a save happened for a drag on a locked track");
  near(find(await disk(page), it.id).at, it.at, 1e-9, `${it.id}.at on the locked track`);
  r0 = await rev(page);
  await page.locator('.edhead button[aria-label="Unlock V2"]').click();
  await saved(page, r0);
  r0 = await rev(page);
  await page.locator('.edhead button[aria-label="Unmute A2"]').click();
  tl = await saved(page, r0);
  assert(!tl.tracks.find((t) => t.id === "V2").locked && !tl.tracks.find((t) => t.id === "A2").muted, "unlock or unmute did not save");
  return "A2 muted, V2 locked (drag refused, no save), both undone";
});

await check("rename A1 to Dialogue by double-clicking its name and A2 to Music from its menu; Esc, an empty name and Undo", async () => {
  const head = (name) => page.locator(".edhead b").filter({ hasText: new RegExp(`^${name}$`) });
  const field = (name) => page.locator(`.edname input[aria-label="New name for ${name}"]`);
  const nameOf = (tl, id) => tl.tracks.find((t) => t.id === id).name;
  // Esc leaves the name alone and saves nothing; so does an emptied name.
  let r0 = await rev(page);
  await head("A1").dblclick();
  await field("A1").waitFor();
  await page.keyboard.type("Nope");
  await page.keyboard.press("Escape");
  await field("A1").waitFor({ state: "detached" });
  await head("A1").dblclick();
  await field("A1").waitFor();
  await page.keyboard.press("Backspace");
  await page.keyboard.press("Enter");
  await field("A1").waitFor({ state: "detached" });
  await page.waitForTimeout(300);
  assert((await rev(page)) === r0, "Esc or an empty name saved the edit");
  assert(nameOf(await disk(page), "A1") === "A1", "A1 was renamed by Esc or an empty name");
  // Double-click the name, type, Enter: timeline_save writes the new name, the id stays.
  await head("A1").dblclick();
  await field("A1").waitFor();
  const hint = await page.locator(".edname small").innerText();
  assert(/Dialogue, Music and Effects/.test(hint), `no stems hint on an audio track: ${hint}`);
  const saves = async () => (await calls(page)).filter((c) => c.cmd === "timeline_save");
  const s0 = (await saves()).length;
  await page.keyboard.type("Dialogue");
  await page.keyboard.press("Enter");
  let tl = await saved(page, r0);
  assert(nameOf(tl, "A1") === "Dialogue", `A1 is named ${nameOf(tl, "A1")} in the file`);
  const sent = await saves();
  assert(sent.length === s0 + 1 && nameOf(sent.at(-1).args.timeline, "A1") === "Dialogue", "the rename was not one timeline_save carrying the new name");
  await head("Dialogue").waitFor();
  // The head's menu renames A2.
  r0 = await rev(page);
  await page.locator(".edhead", { has: page.locator("b", { hasText: /^A2$/ }) }).click({ button: "right" });
  await page.locator(".pop button, .pop [role=menuitem]", { hasText: "Rename A2" }).first().click();
  await field("A2").waitFor();
  await page.keyboard.type("Music");
  await page.keyboard.press("Enter");
  tl = await saved(page, r0);
  assert(nameOf(tl, "A2") === "Music" && nameOf(tl, "A1") === "Dialogue", `names in the file: ${tl.tracks.map((t) => t.name)}`);
  const heads = await page.locator(".edhead b").allInnerTexts();
  assert(heads.includes("Dialogue") && heads.includes("Music"), `heads: ${heads}`);
  // Undo takes each rename back through timeline_undo, newest first.
  const n0 = (await calls(page)).filter((c) => c.cmd === "timeline_undo").length;
  await focusLanes(page);
  r0 = await rev(page);
  await page.keyboard.press("Control+z");
  tl = await saved(page, r0);
  assert(nameOf(tl, "A2") === "A2" && nameOf(tl, "A1") === "Dialogue", `after one undo: ${tl.tracks.map((t) => t.name)}`);
  await head("A2").waitFor();
  r0 = await rev(page);
  await page.keyboard.press("Control+z");
  tl = await saved(page, r0);
  assert(nameOf(tl, "A1") === "A1", `after two undos A1 is ${nameOf(tl, "A1")}`);
  await head("A1").waitFor();
  assert((await calls(page)).filter((c) => c.cmd === "timeline_undo").length === n0 + 2, "timeline_undo was not called twice");
  return `A1 -> Dialogue (double-click), A2 -> Music (menu), saved; Esc and an empty name saved nothing; two undos put A1 and A2 back`;
});

await check("add a video track, then remove it from its head's menu", async () => {
  let r0 = await rev(page);
  await page.locator(".edadd button", { hasText: "Video track" }).click();
  let tl = await saved(page, r0);
  const added = tl.tracks.filter((t) => t.kind === "video").map((t) => t.id).find((id) => !["V1", "V2"].includes(id));
  assert(added, `no new video track: ${tl.tracks.map((t) => t.id)}`);
  const heads = await page.locator(".edhead b").allInnerTexts();
  assert(heads[0] === added, `the new track is not drawn on top: ${heads}`);
  r0 = await rev(page);
  await page.locator(".edhead", { hasText: added }).first().click({ button: "right" });
  await page.locator(".pop button, .pop [role=menuitem]", { hasText: `Remove ${added}` }).first().click();
  tl = await saved(page, r0);
  assert(!tl.tracks.some((t) => t.id === added), `${added} is still in the file`);
  return `${added} added on top, then removed`;
});

await check("the chat edits the file: the dock reloads and keeps the selection", async () => {
  const b = await box(page, '[data-item="clip-1"]');
  await page.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
  assert((await page.getAttribute('[data-item="clip-1"]', "aria-pressed")) === "true", "clip-1 not selected");
  await page.evaluate(() => window.__rwPreview.chatEditsTimeline());
  await page.waitForSelector('[data-item="title-chat"]', { timeout: 5000 });
  assert((await page.getAttribute('[data-item="clip-1"]', "aria-pressed")) === "true", "the selection was lost");
  const note = await page.locator(".ednote").innerText();
  assert(/chat changed the edit/i.test(note), `note: ${note}`);
  return "title-chat appeared; clip-1 still selected";
});

await check("a save on a stale base is refused and the newest version shows", async () => {
  await page.evaluate(() => window.__rwPreview.chatEditsTimeline(undefined, "Silent chat change", true));
  const b = await box(page, '[data-item="title-2"]');
  const p = await pps(page, "title-2");
  const before = await disk(page);
  await drag(page, b.x + b.width / 2, b.y + b.height / 2, b.x + b.width / 2 + 2 * p, b.y + b.height / 2);
  await page.waitForFunction(() => /changed since you opened it/i.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
  const tl = await disk(page);
  near(find(tl, "title-2").at, find(before, "title-2").at, 1e-6, "title-2.at on disk (the refused move)");
  await page.waitForFunction(() => [...document.querySelectorAll(".edit.k-ttl")].some((e) => e.textContent.includes("Silent chat change")), null, { timeout: 5000 });
  const shown = await box(page, '[data-item="title-2"]');
  near(shown.x, b.x, 2, "title-2 on screen after the reload (back where the file has it)");
  return "refused save → note shown, the chat's version is on screen";
});

await check("the Transcript panel hears every save and undo (rw-timeline-saved), and the dock takes the panel's cuts", async () => {
  await page.evaluate(() => {
    window.__heard = [];
    window.addEventListener("rw-timeline-saved", (e) => window.__heard.push(structuredClone(e.detail)));
  });
  const heard = () => page.evaluate(() => window.__heard);
  const path = await page.evaluate(() => window.__rwPreview.timelinePath());
  // A save from the dock (a marker) is announced with the file's new revision and timeline.
  await focusLanes(page);
  let r0 = await rev(page);
  await page.keyboard.press("m");
  let tl = await saved(page, r0);
  await page.waitForFunction(() => window.__heard.length > 0);
  let last = (await heard()).at(-1);
  assert(last.path === path && last.revision === (await rev(page)), `save: event ${JSON.stringify([last.path, last.revision])}, file ${path} rev ${await rev(page)}`);
  assert(JSON.stringify(last.timeline) === JSON.stringify(tl), "save: the event's timeline is not the file's");
  // Undo too.
  r0 = await rev(page);
  await page.keyboard.press("Control+z");
  tl = await saved(page, r0);
  await page.waitForFunction((n) => window.__heard.length > n, (await heard()).length - 1);
  last = (await heard()).at(-1);
  assert(last.revision === (await rev(page)) && JSON.stringify(last.timeline) === JSON.stringify(tl), "undo was not announced with the file's revision");
  // The panel cuts (here: the file is replaced and the event sent, as transcript_cut does). The dock
  // shows it without reading the file again, and its next save is not refused.
  const cut = await disk(page);
  const t1 = cut.tracks.flatMap((t) => t.items).find((i) => i.id === "title-1");
  t1.text = "Cut by the transcript";
  const gets = (await calls(page)).filter((c) => c.cmd === "timeline_get").length;
  const revision = await page.evaluate((tl) => window.__rwPreview.putTimeline(tl), cut);
  await page.evaluate((d) => window.dispatchEvent(new CustomEvent("rw-timeline-saved", { detail: d })), { path, timeline: cut, revision });
  await page.waitForFunction(() => [...document.querySelectorAll(".edit.k-ttl")].some((e) => e.textContent.includes("Cut by the transcript")), null, { timeout: 5000 });
  assert((await calls(page)).filter((c) => c.cmd === "timeline_get").length === gets, "the dock read the file again instead of taking the event's timeline");
  r0 = await rev(page);
  await page.keyboard.press("m");
  tl = await saved(page, r0);
  assert(!/changed since you opened it/i.test((await page.locator(".ednote").textContent().catch(() => "")) ?? ""), "the next save was refused as stale");
  assert(find(tl, "title-1").text === "Cut by the transcript", "the next save dropped the panel's change");
  return `save and undo announced with the file's revision; the panel's cut shown without a reload, next save on revision ${revision} accepted`;
});

await check("Preview renders and plays the edit in the player", async () => {
  await page.locator(".edhb button", { hasText: "Preview" }).click();
  await page.waitForFunction(() => window.__rwPreview.timelineCalls().some((c) => c.cmd === "timeline_render" && c.args.quality === "preview"), null, { timeout: 5000 });
  const call = (await calls(page)).find((c) => c.cmd === "timeline_render");
  assert(call.args.format === "h264", `preview format ${call.args.format}`);
  await page.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4")), null, { timeout: 8000 });
  return "timeline_render(preview, h264) → the player's video is the render";
});

await check("with the edit's preview in the player, the transport counts the edit's frames: the same timecode as the Edit dock", async () => {
  const transport = async () => (await page.locator(".pbar .tc").innerText()).split("/")[0].trim();
  const seen = [];
  const same = async (what) => {
    await page.waitForTimeout(150);
    const [a, b] = [await corner(page), await transport()];
    seen.push(`${what} ${a}`);
    assert(a === b, `${what}: the Edit dock says ${a}, the player ${b}`);
    return a;
  };
  // The preview starts playing in the player; K stops it, so the playhead stays put.
  await page.waitForTimeout(700);
  await focusLanes(page);
  await page.keyboard.press("k");
  await page.waitForFunction(() => [...document.querySelectorAll("video")].find((v) => v.src.includes("preview-clip.mp4"))?.paused, null, { timeout: 5000 });
  // 5 s and 21 frames at the edit's 30 fps: the instant the installed 0.7.0 showed as 05:41 in the player.
  await page.keyboard.press("Home");
  for (let i = 0; i < 5; i++) await page.keyboard.press("Shift+ArrowRight");
  for (let i = 0; i < 21; i++) await page.keyboard.press("ArrowRight");
  const at = await same("Edit dock keys to");
  assert(at === "00:00:05:21", `the Edit dock's playhead is ${at}, not 00:00:05:21`);
  // The transport's own frame buttons step one of the edit's frames, and the two still agree.
  const fwd = page.locator('.pbar button[aria-label^="Forward one frame"]');
  const back = page.locator('.pbar button[aria-label^="Back one frame"]');
  await fwd.click();
  assert((await same("transport +1 frame")) === "00:00:05:22", "Forward one frame did not step one edit frame");
  await fwd.click();
  assert((await same("transport +1 frame")) === "00:00:05:23", "Forward one frame did not step one edit frame");
  await back.click();
  assert((await same("transport -1 frame")) === "00:00:05:22", "Back one frame did not step one edit frame");
  // A click on the Edit dock's ruler, between frames.
  const ruler = await box(page, ".edruler");
  await page.mouse.click(ruler.x + 97, ruler.y + 14);
  await same("ruler click");
  return seen.join("; ");
});

await check("Render final uses Finish's format list (ProRes 422 HQ)", async () => {
  await page.locator(".edhb button", { hasText: "Render" }).click();
  const labels = await page.locator(".pop").first().innerText();
  for (const f of ["H.264 (MP4)", "HEVC 10-bit (MP4)", "ProRes 422 HQ master (MOV)", "ProRes 4444 master (MOV)", "DNxHR HQX master (MOV)"]) assert(labels.includes(f), `no ${f} in the Render menu`);
  await page.locator(".pop >> text=ProRes 422 HQ master (MOV)").click();
  await page.waitForFunction(() => /Rendered to out\//.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
  const call = (await calls(page)).filter((c) => c.cmd === "timeline_render").at(-1);
  assert(call.args.quality === "final" && call.args.format === "prores_hq", JSON.stringify(call.args));
  return (await page.locator(".ednote").innerText()).trim();
});

await check("Render menu: Use the graphics card is ticked there and sent as gpu with the final", async () => {
  const row = () => page.locator('.pop [role="menuitem"]', { hasText: "Use the graphics card" });
  const renders = async () => (await calls(page)).filter((c) => c.cmd === "timeline_render");
  const renderH264 = async () => {
    const n = (await renders()).length;
    await page.locator(".edhb button", { hasText: "Render" }).click();
    await page.locator(".pop >> text=H.264 (MP4)").first().click();
    await page.waitForFunction((n) => window.__rwPreview.timelineCalls().filter((c) => c.cmd === "timeline_render").length > n, n, { timeout: 5000 });
    await page.waitForFunction(() => !document.querySelector(".edhb button[disabled]") && /Rendered to out\//.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
    return (await renders()).at(-1).args;
  };
  const kept = () => page.evaluate(() => localStorage.getItem("rw.useCard"));
  // A fresh profile: not ticked, and a final goes without the card.
  await page.locator(".edhb button", { hasText: "Render" }).click();
  await row().waitFor({ timeout: 3000 });
  assert((await row().locator(".ck").count()) === 0, "ticked on a fresh profile");
  await page.keyboard.press("Escape");
  const off = await renderH264();
  assert(off.gpu === false, `unticked final: ${JSON.stringify(off)}`);
  // Ticked in the menu: kept between runs, shown ticked, and the next final asks for the card.
  await page.locator(".edhb button", { hasText: "Render" }).click();
  await row().click();
  assert((await kept()) === "1", `rw.useCard is ${await kept()}`);
  await page.locator(".edhb button", { hasText: "Render" }).click();
  await row().waitFor();
  assert((await row().locator(".ck").count()) === 1, "not shown ticked after ticking");
  await page.screenshot({ path: join(SHOTS, "edit-render-card.png") });
  await page.keyboard.press("Escape");
  const on = await renderH264();
  assert(on.gpu === true && on.quality === "final" && on.format === "h264", `ticked final: ${JSON.stringify(on)}`);
  // A preview never sends it: the engine puts previews on the card by itself.
  const n = (await renders()).length;
  await page.locator(".edhb button", { hasText: "Preview" }).click();
  await page.waitForFunction((n) => window.__rwPreview.timelineCalls().filter((c) => c.cmd === "timeline_render").length > n, n, { timeout: 5000 });
  const pre = (await renders()).at(-1).args;
  assert(pre.quality === "preview" && pre.gpu === false, `preview: ${JSON.stringify(pre)}`);
  await page.waitForFunction(() => !document.querySelector(".edhb button[disabled]"), null, { timeout: 5000 });
  // Unticked again.
  await page.locator(".edhb button", { hasText: "Render" }).click();
  await row().click();
  assert((await kept()) === "0", `rw.useCard is ${await kept()} after unticking`);
  const again = await renderH264();
  assert(again.gpu === false, `unticked again: ${JSON.stringify(again)}`);
  return `gpu ${off.gpu} -> ${on.gpu} -> ${again.gpu}; preview ${pre.gpu}; ${join(SHOTS, "edit-render-card.png")}`;
});

await check("Render menu: no card option where the card doesn't work (?gpu=0)", async () => {
  const { page: g, errors: e5 } = await open("?gpu=0");
  await g.waitForSelector('[data-item="clip-1"]');
  await g.locator(".edhb button", { hasText: "Render" }).click();
  await g.locator(".pop >> text=H.264 (MP4)").first().waitFor();
  await g.waitForTimeout(600);
  const n = await g.locator('.pop [role="menuitem"]', { hasText: "Use the graphics card" }).count();
  await g.close();
  assert(e5.length === 0, e5.join(" | "));
  assert(n === 0, "the option is shown without a working card");
});

await check("Finish's Use the graphics card and the Render menu are one choice", async () => {
  const f = await browser.newPage({ viewport: { width: 1700, height: 1100 } });
  const e6 = [];
  f.on("pageerror", (e) => e6.push(String(e)));
  await f.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await f.addInitScript(() => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: "light", view: "studio", mode: "manual", onboarded: true, open: { auto: ["director", "edit"], manual: ["edit", "mixer"] } }));
    if (!sessionStorage.getItem("ticked")) {
      sessionStorage.setItem("ticked", "1");
      localStorage.setItem("rw.useCard", "1");
    }
  });
  // A chat's film with a clip in the player (?chats=1&clip=1): the Mixer shows Finish's checkbox.
  await f.goto(URL0 + "?chats=1&clip=1");
  const box = f.locator("[data-session-mixer] label.pp-check input[type=checkbox]");
  await box.waitFor({ timeout: 15000 });
  assert(await box.isChecked(), "Finish's box isn't ticked with the choice on");
  await box.uncheck();
  assert((await f.evaluate(() => localStorage.getItem("rw.useCard"))) === "0", "unticking in Finish wasn't kept");
  await f.locator(".edhb button", { hasText: "Render" }).click();
  const row = f.locator('.pop [role="menuitem"]', { hasText: "Use the graphics card" });
  await row.waitFor({ timeout: 3000 });
  assert((await row.locator(".ck").count()) === 0, "the Render menu still shows it ticked after Finish unticked it");
  await row.click();
  assert(await box.isChecked(), "ticking in the Render menu didn't tick Finish's box");
  await f.close();
  assert(e6.length === 0, e6.join(" | "));
  return "Finish unticked -> menu unticked; menu ticked -> Finish ticked";
});

await check("Export OTIO, FCPXML, Premiere XML and EDL; Import the OTIO back", async () => {
  for (const label of ["OpenTimelineIO", "FCPXML for Final Cut Pro", "XML for Premiere Pro", "EDL (CMX 3600"]) {
    await page.locator(".edhb button", { hasText: "Export" }).click();
    await page.locator(".pop >> text=" + label).first().click();
    await page.waitForFunction(() => /Exported to out\//.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
  }
  const exp = (await calls(page)).filter((c) => c.cmd === "timeline_export").map((c) => c.args.to);
  assert(["otio", "fcpxml", "xml", "edl"].every((x) => exp.includes(x)), `exports ${exp}`);
  const before = await disk(page);
  await page.locator(".edhb button", { hasText: "Import" }).click();
  await page.locator(".pop >> text=.otio").first().click();
  await page.waitForFunction(() => window.__rwPreview.timelineCalls().some((c) => c.cmd === "timeline_import"), null, { timeout: 5000 });
  const imp = (await calls(page)).find((c) => c.cmd === "timeline_import");
  assert(/\.otio$/.test(imp.args.file), `imported ${imp.args.file}`);
  assert(JSON.stringify(await disk(page)) === JSON.stringify(before), "the imported OTIO is not the edit that was exported");
  return `exported ${exp.join(", ")}; imported ${imp.args.file}`;
});

await check("screenshot: light", async () => {
  const b = await box(page, '[data-item="title-1"]');
  await page.mouse.click(b.x + b.width / 2, b.y + b.height / 2);
  await page.waitForTimeout(400);
  const file = join(SHOTS, "edit-light.png");
  await page.screenshot({ path: file });
  return file;
});
assert(errors.length === 0, `page errors: ${errors.join(" | ")}`);
await check("no page errors in the session", async () => {
  assert(errors.length === 0, errors.join(" | "));
});
await page.close();

/* ------------------------------------------------------------ dark, empty, and a long edit */

await check("screenshot: dark, a clip selected and zoomed in", async () => {
  const { page: d, errors: e2 } = await open("", "dark");
  await d.waitForSelector('[data-item="clip-3"]');
  const b = await box(d, '[data-item="clip-3"]');
  await d.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
  await d.keyboard.press("=");
  await d.keyboard.press("=");
  await d.waitForTimeout(2500);
  const file = join(SHOTS, "edit-dark.png");
  await d.screenshot({ path: file });
  await d.close();
  assert(e2.length === 0, e2.join(" | "));
  return file;
});

await check("no edit yet: New edit from the film's clips", async () => {
  const { page: n, errors: e3 } = await open("?edit=none");
  await n.waitForSelector(".edempty button");
  await n.screenshot({ path: join(SHOTS, "edit-empty.png") });
  await n.locator(".edempty button", { hasText: "New edit from the film's clips" }).click();
  await n.waitForSelector('[data-item="clip-1"]');
  const c = (await calls(n)).find((x) => x.cmd === "timeline_new");
  assert(c?.args.from === "clips", `timeline_new ${JSON.stringify(c?.args)}`);
  await n.close();
  assert(e3.length === 0, e3.join(" | "));
  return `timeline_new(clips) → drawn; ${join(SHOTS, "edit-empty.png")}`;
});

await check("zoomed in and scrolled, then the dock folded and opened: the edit shows from 0:00 with its clips drawn", async () => {
  const { page: z, errors: e5 } = await open();
  await z.waitForSelector('[data-item="clip-1"]');
  const seen = () =>
    z.evaluate(() => ({
      scrollLeft: Math.round(document.querySelector(".edscroll").scrollLeft),
      ruler: document.querySelector(".edtick.mj b")?.textContent ?? "",
      drawn: [...document.querySelectorAll("[data-item]")].map((e) => e.dataset.item).sort(),
    }));
  const atFit = await seen();
  // Zoom in and scroll well to the right, the way a person works on a later cut.
  await focusLanes(z);
  for (let i = 0; i < 5; i++) await z.keyboard.press("=");
  const lanes = await box(z, ".edscroll");
  await z.mouse.move(lanes.x + lanes.width / 2, lanes.y + lanes.height / 2);
  await z.mouse.wheel(2000, 0);
  await z.waitForFunction(() => document.querySelector(".edscroll").scrollLeft > 1000, null, { timeout: 5000 });
  const away = await seen();
  assert(!away.drawn.includes("clip-1"), `clip-1 is still drawn after scrolling ${away.scrollLeft} px right, so the check below proves nothing`);
  // Fold the dock (double-click its head) and open it again: the tracks are made anew and fit the edit.
  await z.locator('[data-dock="edit"] .dh > span').first().dblclick();
  await z.locator("button.dock.folded", { hasText: "Edit timeline" }).click();
  await z.waitForSelector(".edscroll");
  await z.waitForTimeout(250);
  const back = await seen();
  await z.screenshot({ path: join(SHOTS, "edit-reopened.png") });
  const missing = atFit.drawn.filter((id) => !back.drawn.includes(id));
  assert(back.scrollLeft === 0, `the view opened at ${back.scrollLeft} px, not at the start`);
  assert(back.ruler === atFit.ruler, `the ruler starts at ${back.ruler || "nothing"}, not ${atFit.ruler}`);
  assert(missing.length === 0, `the view is at the start, but ${missing.length} of the ${atFit.drawn.length} items shown at fit are not drawn: ${missing.slice(0, 6).join(", ")}${missing.length > 6 ? " …" : ""}`);
  // Zooming in from there keeps the start in view (the playhead is at 0).
  await focusLanes(z);
  for (let i = 0; i < 3; i++) await z.keyboard.press("=");
  await z.waitForTimeout(150);
  const zoomed = await seen();
  assert(zoomed.scrollLeft === 0 && zoomed.ruler === atFit.ruler, `after zooming in at 0:00 the view is at ${zoomed.scrollLeft} px and the ruler starts at ${zoomed.ruler || "nothing"}`);
  assert(zoomed.drawn.includes("clip-1"), `after zooming in at 0:00, clip-1 is not drawn (${zoomed.drawn.join(", ")})`);
  await z.close();
  assert(e5.length === 0, e5.join(" | "));
  return `scrolled to ${away.scrollLeft} px; reopened at ${back.scrollLeft} px with the ruler from ${back.ruler} and all ${back.drawn.length} items; zoomed in: ${zoomed.drawn.length} items from ${zoomed.ruler}`;
});

await check("240 shots stay quick: only what is on screen is drawn", async () => {
  const { page: g, errors: e4 } = await open("?edit=big");
  await g.waitForSelector('[data-item="clip-1"]');
  const atFit = await g.locator(".edit").count();
  await focusLanes(g);
  const t0 = Date.now();
  for (let i = 0; i < 6; i++) await g.keyboard.press("=");
  await g.waitForTimeout(100);
  const zoomMs = Date.now() - t0;
  const zoomed = await g.locator(".edit").count();
  // Scroll across the whole edit in steps and time each frame.
  const frames = await g.evaluate(async () => {
    const s = document.querySelector(".edscroll");
    const times = [];
    for (let x = 0; x < s.scrollWidth; x += s.clientWidth / 2) {
      const t = performance.now();
      s.scrollLeft = x;
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      times.push(performance.now() - t);
    }
    return times;
  });
  const worst = Math.max(...frames);
  const items = (await disk(g)).tracks.reduce((a, t) => a + t.items.length, 0);
  // A drag across many items, timed.
  const b = await box(g, ".edit.k-vid");
  const t1 = Date.now();
  await drag(g, b.x + b.width / 2, b.y + b.height / 2, b.x + b.width / 2 + 200, b.y + b.height / 2, 20);
  const dragMs = Date.now() - t1;
  await g.screenshot({ path: join(SHOTS, "edit-big.png") });
  await g.close();
  assert(e4.length === 0, e4.join(" | "));
  assert(zoomed < 120, `${zoomed} items in the DOM when zoomed in`);
  assert(worst < 120, `a scroll step took ${worst.toFixed(0)} ms`);
  return `${items} items in the edit; ${atFit} in the DOM at fit, ${zoomed} zoomed in; 6 zoom steps ${zoomMs} ms; ${frames.length} scroll steps, worst ${worst.toFixed(1)} ms; 20-step drag ${dragMs} ms`;
});

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
