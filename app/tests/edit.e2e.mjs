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
//   RW_THEME       light or dark for the checks that don't pick one (default light)
import { createRequire } from "node:module";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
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

/** A fresh page on the preview's film at `query`; `prep` runs before it loads (a clock, say). */
async function open(query = "", theme = process.env.RW_THEME || "light", prep = null) {
  const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  if (prep) await prep(page);
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview's engine mock shows every shot as /preview-clip.mp4, which app/public doesn't carry
  // (it is git-ignored): the test serves its own synthetic copy, so a fresh checkout runs as is.
  // A check that swaps this route for its own (one playhead) can catch a request this one is still
  // serving; Playwright then hands it to the new route and this fulfill fails with "Route is already
  // handled!", an uncaught error that ends the run. That request was served, so the failure is dropped.
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }).catch(() => {}));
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
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, before, { timeout: 5000 });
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
/** Null when a click at the element's centre reaches it; else what is there instead (drawn over it, clipped, or off the window). */
const covered = (page, sel) =>
  page
    .locator(sel)
    .first()
    .evaluate((el) => {
      const b = el.getBoundingClientRect();
      const [x, y] = [b.x + b.width / 2, b.y + b.height / 2];
      const hit = document.elementFromPoint(x, y);
      if (hit && (hit === el || el.contains(hit))) return null;
      const what = hit ? `${hit.tagName.toLowerCase()}${hit.className && typeof hit.className === "string" ? "." + hit.className.trim().split(/\s+/).join(".") : ""}` : "nothing (outside the window)";
      return `${what} at (${Math.round(x)}, ${Math.round(y)})`;
    });

/* ------------------------------------------------------------ the checks */

const { page, errors } = await open();
await page.waitForSelector('[data-item="clip-1"]');
const start = await disk(page);

await check("the Panels menu names both timelines", async () => {
  await page.locator('button[data-menu="Panels"]').click();
  const text = await page.locator(".pop.menu-dd").first().innerText();
  await page.keyboard.press("Escape");
  assert(text.includes("Animation timeline"), "no 'Animation timeline' in the Panels menu");
  assert(text.includes("Edit timeline"), "no 'Edit timeline' in the Panels menu");
  return "Panels menu has Edit timeline and Animation timeline";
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

await check("Alt-click picks a clip without its sound and opens no menu; Alt pressed alone still opens File", async () => {
  const b = await box(page, '[data-item="clip-2"]');
  await page.keyboard.down("Alt");
  await page.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
  await page.keyboard.up("Alt");
  await page.waitForTimeout(300);
  const sel = await page.locator(".edit.on").evaluateAll((els) => els.map((e) => e.getAttribute("data-item")));
  const opened = await page.locator(".pop.menu-dd").count();
  if (opened) await page.keyboard.press("Escape");
  assert(JSON.stringify(sel) === '["clip-2"]', `Alt-click selected ${sel.join(", ") || "nothing"} (expected clip-2 without its sound)`);
  assert(opened === 0, "Alt-click on a clip opened the File menu");
  // Alt on its own, the Windows way, still opens the first menu.
  await page.keyboard.press("Alt");
  await page.locator(".pop.menu-dd").waitFor({ timeout: 2000 });
  const items = await page.locator(".pop.menu-dd").innerText();
  await page.keyboard.press("Escape");
  await page.locator(".pop.menu-dd").waitFor({ state: "detached", timeout: 2000 });
  assert(/New film/.test(items), `Alt alone opened: ${items.slice(0, 60)}`);
  return "clip-2 alone selected, no menu; Alt alone opened File";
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
  const canUndo = await page.evaluate(() => window.__rwPreview.timelineCanUndo());
  await page.evaluate((d) => window.dispatchEvent(new CustomEvent("rw-timeline-saved", { detail: d })), { path, timeline: cut, revision, canUndo });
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

/**
 * One playhead (0.9.0; the newcomer test of 0.8.1): the player shows the edit's preview, and the film is left and opened
 * again (0.8.1 forgot the preview then, so the two playheads came apart: the player at 6 s, the Edit dock at 0, Split
 * greyed). Whichever is moved, the other follows, the picture too; Split works at the player's time; the player says its
 * preview is older once the edit changes; and the Edit dock's playhead can be put past the end of a shorter preview, the
 * player holding its last frame (0.8.1 pulled it back to the preview's end).
 */
await check("one playhead: after the film is left and opened again, the player's Edit preview and the Edit dock move together, and Split works at the player's time", async () => {
  const { page: p, errors: pe } = await open();
  await p.waitForSelector('[data-item="clip-1"]');
  // The preview served with byte ranges, as the app serves media, so the player can seek in it (the plain route above
  // can't: its video's seekable range is 0..0) and the picture's own time can be checked.
  const bytes = readFileSync(CLIP);
  await p.unroute("**/preview-clip.mp4");
  await p.route("**/preview-clip.mp4", (route) => {
    const m = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
    // The browser drops a range request it no longer wants (a seek moved on); serving it then fails, and isn't this check's fault.
    if (!m) return route.fulfill({ status: 200, body: bytes, contentType: "video/mp4", headers: { "accept-ranges": "bytes" } }).catch(() => {});
    const [from, to] = [Number(m[1]), m[2] ? Number(m[2]) : bytes.length - 1];
    return route.fulfill({ status: 206, body: bytes.subarray(from, to + 1), contentType: "video/mp4", headers: { "accept-ranges": "bytes", "content-range": `bytes ${from}-${to}/${bytes.length}` } }).catch(() => {});
  });
  const sec = (s) => {
    const [h, m, x, f] = s.split(":").map(Number);
    return h * 3600 + m * 60 + x + f / 30;
  };
  const transport = async () => (await p.locator(".pbar .tc").innerText()).split("/").map((s) => s.trim());
  const both = async (what) => {
    await p.waitForTimeout(200);
    const [a, [b, of]] = [await corner(p), await transport()];
    assert(a === b, `${what}: the Edit dock's playhead is at ${a}, the player's at ${b} (of ${of})`);
    return sec(a);
  };
  const previewVideo = () => [...document.querySelectorAll("video")].find((v) => v.src.includes("preview-clip.mp4") && v.readyState >= 1);
  await p.locator(".edhb button", { hasText: "Preview" }).click();
  await p.waitForFunction(previewVideo, null, { timeout: 10000 });
  await p.waitForTimeout(700);
  await focusLanes(p);
  await p.keyboard.press("k");
  // Away to another film and back: the player shows this edit's preview again.
  await p.locator(".nv2-f", { hasText: "Budget Walkthrough" }).first().click();
  await p.waitForFunction(() => !document.querySelector('[data-item="clip-1"]') || !document.querySelector(".edcorner"), null, { timeout: 8000 }).catch(() => {});
  await p.waitForTimeout(800);
  await p.locator(".nv2-f", { hasText: "Shelf Reset Basics" }).first().click();
  await p.waitForSelector('[data-item="clip-1"]', { timeout: 10000 });
  await p.waitForFunction(previewVideo, null, { timeout: 10000 });
  const seen = [];
  // The player plays the preview (12 s), not the film (10 min): its transport counts the preview's length.
  const length = await p.evaluate(() => [...document.querySelectorAll("video")].find((v) => v.src.includes("preview-clip.mp4"))?.duration ?? 0);
  await p.waitForTimeout(300);
  const [now, of] = await transport();
  near(sec(of), length, FRAME, "the transport's length after coming back");
  assert(sec(now) <= sec(of) + 1e-6, `the player's playhead ${now} is past its own end ${of}`);
  seen.push(`back: both at ${(await both("back in the film")).toFixed(2)} s`);
  // The player leads: a click on its time strip, 40% in (inside clip-1).
  const trk = await box(p, ".scrub .trk");
  await p.mouse.click(trk.x + trk.width * 0.4, trk.y + trk.height / 2);
  const t1 = await both("the player's time strip clicked");
  assert(t1 > 1 && t1 < 6.4, `the strip click put the playhead at ${t1} s, not inside clip-1`);
  seen.push(`strip → ${t1.toFixed(2)} s`);
  // Split is offered at the player's time, and splits there.
  await p.locator('[data-item="clip-1"]').click({ button: "right" });
  const split = p.locator(".pop button, .pop [role=menuitem]", { hasText: "Split at the playhead" }).first();
  await split.waitFor({ timeout: 3000 });
  assert(!(await split.isDisabled()), `Split at the playhead is greyed with the player at ${t1.toFixed(2)} s`);
  await p.keyboard.press("Escape");
  const before = await rev(p);
  await focusLanes(p);
  await p.keyboard.press("s");
  await saved(p, before);
  const v1 = (await disk(p)).tracks.find((t) => t.id === "V1").items;
  const cut = v1.find((i) => Math.abs(i.at - t1) <= FRAME + 1e-6);
  assert(cut, `no V1 item starts at the player's ${t1.toFixed(3)} s after S: ${v1.map((i) => `${i.id}@${i.at}`).join(" ")}`);
  seen.push(`S split V1 at ${cut.at.toFixed(3)} s`);
  // The edit changed since the preview: the player says so.
  await p.locator("[data-old-preview]").waitFor({ timeout: 3000 });
  // The Edit dock leads: a click on its ruler moves the player, picture too.
  const ruler = await box(p, ".edruler");
  await p.mouse.click(ruler.x + ruler.width * 0.05, ruler.y + 14);
  const t2 = await both("the Edit dock's ruler clicked");
  const vt = await p.evaluate(() => [...document.querySelectorAll("video")].find((v) => v.src.includes("preview-clip.mp4"))?.currentTime ?? -1);
  near(vt, t2, FRAME, "the preview video's time after the ruler click");
  seen.push(`ruler → ${t2.toFixed(2)} s, video at ${vt.toFixed(2)} s`);
  // The player plays: the Edit dock's playhead follows it.
  await p.locator(".pbar .playb").click();
  await p.waitForTimeout(1200);
  await p.locator(".pbar .playb").click();
  const t3 = await both("played in the player and paused");
  assert(t3 > t2 + 0.5, `after a second of play the playheads are at ${t3} s, from ${t2} s`);
  seen.push(`played → ${t3.toFixed(2)} s`);
  // Past the end of the (12 s) preview: the Edit dock's playhead stays where it was put, the player at its last frame.
  await p.mouse.click(ruler.x + ruler.width * 0.6, ruler.y + 14);
  await p.waitForTimeout(400);
  const t4 = sec(await corner(p));
  const [pt, pof] = await transport();
  assert(t4 > sec(pof) + 1, `a ruler click past the preview's end put the Edit dock's playhead at ${t4} s (the preview is ${pof} long)`);
  assert(Math.abs(sec(pt) - sec(pof)) <= FRAME + 1e-6, `the player is at ${pt}, not its end ${pof}`);
  seen.push(`ruler past the preview's ${pof} → ${t4.toFixed(2)} s, player held at its end`);
  await p.screenshot({ path: join(SHOTS, `one-playhead-${process.env.RW_THEME || "light"}.png`) });
  await p.close();
  assert(pe.length === 0, pe.join(" | "));
  return seen.join("; ");
});

// 0.9.0: the header's Render menu became Export video, a sheet: the format, where it's saved, Start.
const exportSheet = async (pg = page) => {
  await pg.locator(".edhb button", { hasText: "Export video" }).click();
  await pg.locator(".dlg [data-export-form]").waitFor({ timeout: 3000 });
};
const exportAs = async (pg, format) => {
  await exportSheet(pg);
  await pg.locator(`.dlg [data-format="${format}"]`).click();
  await pg.locator(".dlg [data-export-start]").click();
};
const cardBox = (pg = page) => pg.locator(".dlg [data-export-card] input[type=checkbox]");

await check("Export video uses Finish's format list (ProRes 422 HQ)", async () => {
  await exportSheet();
  const labels = await page.locator(".dlg").first().innerText();
  for (const f of ["H.264 (MP4)", "HEVC 10-bit (MP4)", "ProRes 422 HQ master (MOV)", "ProRes 4444 master (MOV)", "DNxHR HQX master (MOV)"]) assert(labels.includes(f), `no ${f} in Export video`);
  await page.locator('.dlg [data-format="prores_hq"]').click();
  await page.locator(".dlg [data-export-start]").click();
  await page.waitForFunction(() => /Exported to out\//.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
  const call = (await calls(page)).filter((c) => c.cmd === "timeline_render").at(-1);
  assert(call.args.quality === "final" && call.args.format === "prores_hq", JSON.stringify(call.args));
  return (await page.locator(".ednote").innerText()).trim();
});

await check("Export video: Use the graphics card is ticked there and sent as gpu with the final", async () => {
  const renders = async () => (await calls(page)).filter((c) => c.cmd === "timeline_render");
  const renderH264 = async () => {
    const n = (await renders()).length;
    await exportAs(page, "h264");
    await page.waitForFunction((n) => window.__rwPreview.timelineCalls().filter((c) => c.cmd === "timeline_render").length > n, n, { timeout: 5000 });
    await page.waitForFunction(() => !document.querySelector(".edhb button[disabled]") && /Exported to out\//.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
    return (await renders()).at(-1).args;
  };
  const kept = () => page.evaluate(() => localStorage.getItem("rw.useCard"));
  // A fresh profile: not ticked, and a final goes without the card.
  await exportSheet();
  await cardBox().waitFor({ timeout: 3000 });
  assert(!(await cardBox().isChecked()), "ticked on a fresh profile");
  await page.keyboard.press("Escape");
  const off = await renderH264();
  assert(off.gpu === false, `unticked final: ${JSON.stringify(off)}`);
  // Ticked in the sheet: kept between runs, shown ticked, and the next final asks for the card.
  await exportSheet();
  await cardBox().check();
  assert((await kept()) === "1", `rw.useCard is ${await kept()}`);
  await page.keyboard.press("Escape");
  await exportSheet();
  assert(await cardBox().isChecked(), "not shown ticked after ticking");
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
  await exportSheet();
  await cardBox().uncheck();
  assert((await kept()) === "0", `rw.useCard is ${await kept()} after unticking`);
  await page.keyboard.press("Escape");
  const again = await renderH264();
  assert(again.gpu === false, `unticked again: ${JSON.stringify(again)}`);
  return `gpu ${off.gpu} -> ${on.gpu} -> ${again.gpu}; preview ${pre.gpu}; ${join(SHOTS, "edit-render-card.png")}`;
});

await check("Export video: no card option where the card doesn't work (?gpu=0)", async () => {
  const { page: g, errors: e5 } = await open("?gpu=0");
  await g.waitForSelector('[data-item="clip-1"]');
  await exportSheet(g);
  await g.locator('.dlg [data-format="h264"]').waitFor();
  await g.waitForTimeout(600);
  const n = await g.locator(".dlg [data-export-card]").count();
  await g.close();
  assert(e5.length === 0, e5.join(" | "));
  assert(n === 0, "the option is shown without a working card");
});

await check("Finish's Use the graphics card and Export video's are one choice", async () => {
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
  // 0.9.2: the film has an edit, so the Mixer waits on the edit's clip; Finish is "Change only <file>".
  await f.locator("[data-session-mixer] [data-file-only]").click({ timeout: 15000 });
  const box = f.locator("[data-session-mixer] label.pp-check input[type=checkbox]");
  await box.waitFor({ timeout: 15000 });
  assert(await box.isChecked(), "Finish's box isn't ticked with the choice on");
  await box.uncheck();
  assert((await f.evaluate(() => localStorage.getItem("rw.useCard"))) === "0", "unticking in Finish wasn't kept");
  await exportSheet(f);
  const row = cardBox(f);
  await row.waitFor({ timeout: 3000 });
  assert(!(await row.isChecked()), "Export video still shows it ticked after Finish unticked it");
  await row.check();
  await f.keyboard.press("Escape");
  assert(await box.isChecked(), "ticking in Export video didn't tick Finish's box");
  await f.close();
  assert(e6.length === 0, e6.join(" | "));
  return "Finish unticked -> Export video unticked; Export video ticked -> Finish ticked";
});

await check("Send to another editor: OTIO, FCPXML, Premiere XML and EDL; Open from another editor: the OTIO back", async () => {
  for (const label of ["OpenTimelineIO", "FCPXML for Final Cut Pro", "XML for Premiere Pro", "EDL (CMX 3600"]) {
    await page.locator(".edhb button", { hasText: "Send to another editor" }).click();
    await page.locator(".pop >> text=" + label).first().click();
    await page.waitForFunction(() => /Exported to out\//.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
  }
  const exp = (await calls(page)).filter((c) => c.cmd === "timeline_export").map((c) => c.args.to);
  assert(["otio", "fcpxml", "xml", "edl"].every((x) => exp.includes(x)), `exports ${exp}`);
  const before = await disk(page);
  await page.locator(".edhb button", { hasText: "Open from another editor" }).click();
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

/* ------------------------------------------------------------ what Undo and Redo say, and when the work was saved (0.9.0) */

// The newcomer test of 0.8.1: Undo took a change back without a word; the status bar's "Saved 5:53 AM" was the time
// the app started, all session; and a "Nothing to undo" from an earlier Ctrl+Z still sat in the Edit dock when the
// newcomer began. Each page here is fresh, in RW_THEME.
const NOTICE = "footer.sb .notice";
const textOf = (p, sel) => p.evaluate((s) => document.querySelector(s)?.textContent?.trim() ?? "", sel);
const dockNote = (p) => textOf(p, '[data-dock="edit"] .ednote');
const fileName = (src) => src.split(/[\\/]/).pop();
/** Waits for the status bar's notice to read `want`; fails with what it reads instead. */
async function notice(p, want, what) {
  try {
    await p.waitForFunction(([s, w]) => document.querySelector(s)?.textContent?.trim() === w, [NOTICE, want], { timeout: 3000 });
  } catch {
    throw new Error(`${what}: the status bar says ${JSON.stringify(await textOf(p, NOTICE))}, not ${JSON.stringify(want)}`);
  }
}
/** Ctrl+Z, then Ctrl+Y, after a change: each says in the status bar what it took back or put back, and the dock shows no note. */
async function undoRedoSay(p, words, change) {
  const r0 = await rev(p);
  await change();
  const made = await saved(p, r0);
  const r1 = await rev(p);
  await focusLanes(p);
  await p.keyboard.press("Control+z");
  await saved(p, r1);
  await notice(p, `Undid: ${words}.`, `Ctrl+Z after "${words}"`);
  assert(!(await dockNote(p)), `after Undo of "${words}" the dock shows the note ${JSON.stringify(await dockNote(p))}`);
  const r2 = await rev(p);
  await p.keyboard.press("Control+y");
  const again = await saved(p, r2);
  await notice(p, `Redid: ${words}.`, `Ctrl+Y after "${words}"`);
  assert(JSON.stringify(again) === JSON.stringify(made), `Redo of "${words}" saved a different edit`);
}

await check("Undo and Redo say in the status bar what they took back and put back: a split, a ripple delete, a title moved, a trim, a marker (0.9.0; they said nothing)", async () => {
  const { page: p, errors: errs } = await open();
  try {
    await p.waitForSelector('[data-item="clip-8"]', { timeout: 10000 });
    const tl0 = await disk(p);
    const [c6, c7, c8, t2] = ["clip-6", "clip-7", "clip-8", "title-2"].map((id) => find(tl0, id));
    assert(t2.text.length <= 24, `title-2's words are longer than the status bar names in full: ${t2.text}`);
    const said = [];
    const step = async (words, change) => {
      await undoRedoSay(p, words, change);
      said.push(words);
    };
    // clip-8 picked (its sound with it), so S splits only them, not the music under the playhead too.
    await step(`Split ${fileName(c8.source)}`, async () => {
      await tool(p, "Select");
      const ruler = await box(p, ".edruler");
      const lane = await box(p, '.edlane[data-track="V1"]');
      await p.mouse.click(lane.x + (c8.at + 3) * (await pps(p, "clip-8")), ruler.y + ruler.height / 2);
      const b = await box(p, '[data-item="clip-8"]');
      await p.mouse.click(b.x + 12, b.y + b.height - 8);
      await p.keyboard.press("s");
    });
    await p.screenshot({ path: join(SHOTS, `undo-says-${process.env.RW_THEME || "light"}.png`) });
    await step(`Ripple delete ${fileName(c6.source)}`, async () => {
      const b = await box(p, '[data-item="clip-6"]');
      await p.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
      await p.keyboard.press("Shift+Delete");
    });
    await step(`Move the title "${t2.text}"`, async () => {
      const px = await pps(p, "title-2");
      const b = await box(p, '[data-item="title-2"]');
      await drag(p, b.x + b.width / 2, b.y + b.height / 2, b.x + b.width / 2 + 3 * px, b.y + b.height / 2);
    });
    await step(`Trim ${fileName(c7.source)}`, async () => {
      const px = await pps(p, "clip-7");
      const b = await box(p, '[data-item="clip-7"]');
      await drag(p, b.x + b.width - 2, b.y + b.height / 2, b.x + b.width - 2 - px, b.y + b.height / 2);
    });
    await step("Add a marker", async () => {
      await focusLanes(p);
      await p.keyboard.press("m");
    });
    assert(errs.length === 0, errs.join(" | "));
    return said.map((w) => `"${w}"`).join(", ");
  } finally {
    await p.close();
  }
});

await check("Ctrl+Z with nothing to undo says so in the status bar for a few seconds and leaves no note in the dock (0.8.1's newcomer found an old one there)", async () => {
  const { page: p, errors: errs } = await open();
  try {
    await p.waitForSelector('[data-item="clip-1"]', { timeout: 10000 });
    const before = JSON.stringify(await disk(p));
    const r0 = await rev(p);
    await focusLanes(p);
    await p.keyboard.press("Control+z");
    const words = "Nothing to undo. The edit has no earlier version. Make a change first.";
    await notice(p, words, "Ctrl+Z with nothing to undo");
    await p.waitForTimeout(300);
    assert(!(await dockNote(p)), `the dock shows the note ${JSON.stringify(await dockNote(p))}`);
    assert(JSON.stringify(await disk(p)) === before && (await rev(p)) === r0, "Ctrl+Z with nothing to undo changed the edit");
    const t0 = Date.now();
    await p.waitForFunction((s) => !document.querySelector(s), NOTICE, { timeout: 12000 }).catch(() => {});
    assert(!(await textOf(p, NOTICE)), `12 s on, the status bar still says ${JSON.stringify(await textOf(p, NOTICE))}`);
    assert(!(await dockNote(p)), `once the status bar was clear, the dock showed ${JSON.stringify(await dockNote(p))}`);
    assert(errs.length === 0, errs.join(" | "));
    return `said "${words}" in the status bar, gone ${((Date.now() - t0) / 1000).toFixed(1)} s later; no note in the dock`;
  } finally {
    await p.close();
  }
});

await check("the status bar's Saved shows when the work was last saved: no time before a save, then each save's time, Undo's too; Nothing to undo saves nothing (0.9.0; it showed the time the app started)", async () => {
  const { page: p, errors: errs } = await open("", undefined, (pg) => pg.clock.install({ time: new Date(2026, 11, 9, 9, 0, 0) }));
  try {
    await p.waitForSelector('[data-item="clip-1"]', { timeout: 10000 });
    // The status bar's words that start with Saved, as a person reads them.
    const label = () => p.evaluate(() => [...document.querySelectorAll("footer.sb span")].map((s) => s.textContent.trim()).find((x) => /^Saved\b/.test(x)) ?? "");
    const is = async (want, what) => {
      await p.waitForFunction((w) => [...document.querySelectorAll("footer.sb span")].some((s) => s.textContent.trim() === w), want, { timeout: 3000 }).catch(() => {});
      const got = await label();
      assert(got === want, `${what}: the status bar says ${JSON.stringify(got)}, not ${JSON.stringify(want)}`);
    };
    await is("Saved", "opened at 9:00 AM, nothing saved yet");
    await p.clock.fastForward("02:17:00");
    const c1 = find(await disk(p), "clip-1");
    let r = await rev(p);
    await tool(p, "Select");
    const ruler = await box(p, ".edruler");
    const lane = await box(p, '.edlane[data-track="V1"]');
    await p.mouse.click(lane.x + (c1.at + 2) * (await pps(p, "clip-1")), ruler.y + ruler.height / 2);
    await p.keyboard.press("s");
    await saved(p, r);
    await is("Saved 11:17 AM", "a split saved at 11:17 AM");
    const shot = async (name) => {
      const f = await box(p, "footer.sb");
      await p.screenshot({ path: join(SHOTS, `${name}-${process.env.RW_THEME || "light"}.png`), clip: { x: f.x + f.width - 700, y: f.y - 4, width: 700, height: f.height + 4 } });
    };
    await shot("saved-after-split");
    await p.clock.fastForward("00:25:00");
    r = await rev(p);
    await focusLanes(p);
    await p.keyboard.press("Control+z");
    await saved(p, r);
    await is("Saved 11:42 AM", "Undo saved at 11:42 AM");
    await p.clock.fastForward("00:23:00");
    r = await rev(p);
    await p.keyboard.press("Control+z");
    await notice(p, "Nothing to undo. The edit has no earlier version. Make a change first.", "Ctrl+Z at 12:05 PM");
    assert((await rev(p)) === r, "Nothing to undo changed the edit");
    await is("Saved 11:42 AM", "Nothing to undo at 12:05 PM");
    assert(errs.length === 0, errs.join(" | "));
    return "Saved, then Saved 11:17 AM after a split, Saved 11:42 AM after its Undo, still 11:42 AM after Nothing to undo at 12:05 PM";
  } finally {
    await p.close();
  }
});

/* ------------------------------------------------------------ the smallest window, the shortest band */

// 960 px is the app's least window width: beside the Director (440 px) the Edit band is about 280 px
// wide. 190 px is the shortest band 0.7.0 kept (a saved editHeight); the band now keeps more than that.
const THEME = process.env.RW_THEME || "light";
const SMALL = { width: 960, height: 1064 };
/** As open(), in a window of `size`, with the Edit band's saved height (editHeight) when it has one. */
async function openSized(query, size) {
  const opened = await open(query, THEME);
  await opened.page.setViewportSize({ width: size.width, height: size.height });
  if (size.editHeight) {
    // After open()'s own init script, on every load: the saved window state gets the band's height.
    await opened.page.addInitScript((h) => {
      const stored = "reelwright.window.v1";
      localStorage.setItem(stored, JSON.stringify({ ...JSON.parse(localStorage.getItem(stored) ?? "{}"), editHeight: h }));
    }, size.editHeight);
  }
  await opened.page.reload();
  await opened.page.waitForSelector(".edtl, .edempty", { timeout: 30000 });
  return opened;
}

await check("at 960 px every Edit header control is clickable, and Preview, Export video, Send to and Open from another editor, and New each open with a real click", async () => {
  const { page: p, errors: e5 } = await openSized("", SMALL);
  await p.waitForSelector('[data-item="clip-1"]');
  const head = '[data-dock="edit"] .dh';
  const shown = await p.locator(`${head} button`).evaluateAll((bs) => bs.filter((b) => b.checkVisibility()).map((b) => (b.textContent.trim() || b.getAttribute("aria-label") || "").slice(0, 40)));
  const bad = [];
  for (let i = 0; i < shown.length; i++) {
    const why = await covered(p, `${head} button:visible >> nth=${i}`);
    if (why) bad.push(`${shown[i]}: under ${why}`);
  }
  assert(!bad.length, `header controls a click can't reach: ${bad.join("; ")}`);
  await p.screenshot({ path: join(SHOTS, `edit-960-${THEME}.png`) });
  // Each action: its own header button when it fits, else the More menu's row; then the menu it opens.
  const ACTIONS = [
    { name: "Export video", row: "Export video…", menu: "The edit on the Edit timeline", sheet: true },
    { name: "Send to another editor", row: "Send to another editor…", menu: "Send to another editor" },
    { name: "Open from another editor", row: "Open from another editor…", menu: /Open a timeline from another editor|No \.otio/ },
    { name: "New", row: "New edit…", menu: "From the film's clips" },
  ];
  const more = p.locator(".edhb button", { hasText: /^More/ });
  const via = [];
  const reach = async (name, row) => {
    const own = p.locator(".edhb button", { hasText: new RegExp(`^${name}`) });
    if (await own.isVisible()) {
      await own.click({ timeout: 3000 });
      return "its button";
    }
    assert(await more.isVisible(), `${name} has no button on screen and there is no More menu`);
    await more.click({ timeout: 3000 });
    await p.locator(".pop .pr", { hasText: row }).first().click({ timeout: 3000 });
    return "More";
  };
  for (const a of ACTIONS) {
    via.push(`${a.name} via ${await reach(a.name, a.row)}`);
    const pop = p.locator(a.sheet ? ".dlg" : ".pop").first();
    await pop.waitFor({ timeout: 3000 });
    const text = await pop.innerText();
    assert(typeof a.menu === "string" ? text.includes(a.menu) : a.menu.test(text), `${a.name} opened ${JSON.stringify(text.slice(0, 80))}`);
    await p.keyboard.press("Escape");
    await p.waitForFunction(() => !document.querySelector(".pop, .dlg"), null, { timeout: 2000 });
  }
  // Two actions all the way through: an OTIO export, and a preview render.
  await reach("Send to another editor", "Send to another editor…");
  await p.locator(".pop .pr", { hasText: "OpenTimelineIO" }).first().click({ timeout: 3000 });
  await p.waitForFunction(() => window.__rwPreview.timelineCalls().some((c) => c.cmd === "timeline_export" && c.args.to === "otio"), null, { timeout: 5000 });
  via.push(`Preview via ${await reach("Preview", "Preview")}`);
  await p.waitForFunction(() => window.__rwPreview.timelineCalls().some((c) => c.cmd === "timeline_render" && c.args.quality === "preview"), null, { timeout: 5000 });
  const band = await box(p, ".editwrap");
  await p.close();
  assert(e5.length === 0, e5.join(" | "));
  return `the band ${Math.round(band.width)} px wide; ${shown.join(", ")} all clickable; ${via.join(", ")}`;
});

for (const size of [{ width: 1707, height: 1066 }, SMALL]) {
  await check(`the shortest Edit band at ${size.width}x${size.height} shows a whole track under the ruler: a V1 clip's centre takes a real click`, async () => {
    const { page: p, errors: e6 } = await openSized("", { ...size, editHeight: 190 });
    await p.waitForSelector('[data-item="clip-1"]');
    const band = await box(p, ".editwrap");
    const room = await p.locator(".edscroll").evaluate((s) => s.clientHeight - document.querySelector(".edrrow").offsetHeight);
    // As the real-app tests do: bring the clip into view, then click its centre.
    const clip = p.locator('[data-item="clip-1"]');
    await clip.scrollIntoViewIfNeeded();
    const why = await covered(p, '[data-item="clip-1"]');
    assert(!why, `clip-1's centre is under ${why} (the band ${Math.round(band.height)} px, ${room} px under the ruler)`);
    await clip.click({ timeout: 3000 });
    await p.waitForSelector('.edit.on[data-item="clip-1"]', { timeout: 2000 });
    // Selected, the inspector fills with the clip's fields (several lines at 960 px): the track stays in view.
    await clip.scrollIntoViewIfNeeded();
    const after = await covered(p, '[data-item="clip-1"]');
    assert(!after, `with clip-1 selected its centre is under ${after}`);
    const roomAfter = await p.locator(".edscroll").evaluate((s) => s.clientHeight - document.querySelector(".edrrow").offsetHeight);
    assert(roomAfter >= 56, `with a clip selected only ${roomAfter} px of track shows under the ruler`);
    await p.screenshot({ path: join(SHOTS, `edit-short-${size.width}-${THEME}.png`) });
    await p.close();
    assert(e6.length === 0, e6.join(" | "));
    return `the band ${Math.round(band.height)} px tall; ${room} px of track under the ruler (${roomAfter} with the clip selected); clip-1 picked by a click`;
  });
}

await check("no edit yet, the shortest band at 960 px: every button of the empty Edit dock takes a real click", async () => {
  const { page: p, errors: e7 } = await openSized("?edit=none", { ...SMALL, editHeight: 190 });
  await p.waitForSelector(".edempty button");
  const names = await p.locator(".edempty button").allInnerTexts();
  const bad = [];
  for (let i = 0; i < names.length; i++) {
    const b = p.locator(".edempty button").nth(i);
    await b.scrollIntoViewIfNeeded();
    const why = await covered(p, `.edempty button >> nth=${i}`);
    if (why) bad.push(`${names[i].trim()}: under ${why}`);
  }
  assert(!bad.length, `buttons a click can't reach: ${bad.join("; ")}`);
  await p.locator(".edempty button", { hasText: "Open from another editor" }).click({ timeout: 3000 });
  const text = await p.locator(".pop").first().innerText({ timeout: 3000 });
  assert(/Open a timeline from another editor|No \.otio/.test(text), `Open from another editor opened ${JSON.stringify(text.slice(0, 80))}`);
  await p.keyboard.press("Escape");
  await p.screenshot({ path: join(SHOTS, `edit-empty-short-${THEME}.png`) });
  await p.locator(".edempty button", { hasText: "From its assets" }).click({ timeout: 3000 });
  await p.waitForFunction(() => window.__rwPreview.timelineCalls().some((c) => c.cmd === "timeline_new" && c.args.from === "assets"), null, { timeout: 5000 });
  await p.close();
  assert(e7.length === 0, e7.join(" | "));
  return `${names.map((n) => n.trim()).join(", ")}: all reachable; Open from another editor opens its menu; From its assets makes the edit`;
});

/* ------------------------------------------------------------ the player bar beside the Director */

// Beside the Director the player column is 280 px wide at 960 px (about 490 at 1200). 0.7.0's bar
// kept one row of controls: below about 1200 px, Add note and the loop, volume and full-screen
// buttons drew past the column, over the Director's question card, and the scene button sat under
// the transport.
await check("from 960 to 1707 px every player bar button stays in the player column and takes a click; Add note opens the note field", async () => {
  const { page: p, errors: e8 } = await openSized("", SMALL);
  await p.waitForSelector(".pbar .trow");
  const bad = [];
  const counts = [];
  for (const width of [960, 1024, 1100, 1200, 1366, 1707]) {
    await p.setViewportSize({ width, height: SMALL.height });
    await p.waitForFunction((w) => window.innerWidth === w, width);
    await p.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
    // One read of the page per width (the readout re-renders as the job runs): each button's box
    // against the bar's and the Director's, and what a click at its centre reaches.
    const seen = await p.evaluate(() => {
      const bar = document.querySelector(".pbar").getBoundingClientRect();
      const dir = document.querySelector(".dock.director").getBoundingClientRect();
      const out = { bar: [Math.round(bar.width), Math.round(bar.height)], shown: 0, bad: [] };
      for (const el of document.querySelectorAll(".pbar button")) {
        const r = el.getBoundingClientRect();
        // The readout's own chips (its job, its machine) scroll inside the readout: not checked here.
        if (!el.checkVisibility() || !r.width || el.closest(".ro")) continue;
        out.shown++;
        const name = (el.getAttribute("aria-label") || el.textContent || "").trim().slice(0, 32);
        const inside = r.left >= bar.left - 0.5 && r.right <= bar.right + 0.5 && r.top >= bar.top - 0.5 && r.bottom <= bar.bottom + 0.5;
        const overDirector = r.left < dir.right && r.right > dir.left && r.top < dir.bottom && r.bottom > dir.top;
        const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
        const what = hit ? `${hit.tagName.toLowerCase()}${typeof hit.className === "string" && hit.className.trim() ? "." + hit.className.trim().split(/\s+/).join(".") : ""}` : "nothing";
        if (!inside) out.bad.push(`${name}: past the player column${overDirector ? ", over the Director" : ""}`);
        else if (!hit || (hit !== el && !el.contains(hit))) out.bad.push(`${name}: under ${what}`);
      }
      return out;
    });
    bad.push(...seen.bad.map((b) => `${width} px, ${b}`));
    counts.push(`${width}: ${seen.shown} in a ${seen.bar.join("x")} bar`);
  }
  assert(!bad.length, bad.join("; "));
  await p.setViewportSize({ width: SMALL.width, height: SMALL.height });
  await p.waitForFunction((w) => window.innerWidth === w, SMALL.width);
  await p.screenshot({ path: join(SHOTS, `player-bar-960-${THEME}.png`) });
  // Add note at 960 px shows its icon only, and keeps its name: a real click by that name, and the
  // note field takes the keys.
  await p.getByRole("button", { name: "Add note", exact: true }).click({ timeout: 3000 });
  await p.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "New note at the playhead", null, { timeout: 3000 });
  await p.close();
  assert(e8.length === 0, e8.join(" | "));
  return `${counts.join("; ")}; Add note's click opens the note field`;
});

/* ------------------------------------------------------------ the picture keeps its room */

// The app opens at 1200x660. With the Assets dock open under the Edit band, 0.7.0's player column
// gave the band and the dock row their whole heights and the stage none: the preview played with
// no picture on screen (0 px at 1200x660, 1280x720 and 1366x768), and the row's foot drew past the
// window's bottom edge.
const STAGE_MIN = 160;
await check(`at 1200x660, 1280x720 and 1366x768 with Edit and Assets open the stage keeps ${STAGE_MIN} px of picture, and the docks under it take a click`, async () => {
  const seen = [];
  for (const size of [{ width: 1200, height: 660 }, { width: 1280, height: 720 }, { width: 1366, height: 768 }]) {
    const { page: p, errors: e9 } = await open("", THEME);
    await p.addInitScript(() => {
      const stored = "reelwright.window.v1";
      const docks = ["director", "edit", "assets"];
      localStorage.setItem(stored, JSON.stringify({ ...JSON.parse(localStorage.getItem(stored) ?? "{}"), open: { auto: docks, manual: docks } }));
    });
    await p.setViewportSize(size);
    await p.reload();
    await p.waitForSelector('[data-dock="assets"]', { timeout: 30000 });
    await p.waitForSelector('[data-item="clip-1"]');
    const at = `${size.width}x${size.height}`;
    // On first run the row starts folded to its docks' headers when it doesn't fit beside the Edit band
    // under the picture (tests/layout.e2e.mjs): a click on the Assets dock's name opens it.
    assert(await p.$(".dockrow.folded"), `at ${at} the row did not start folded`);
    await p.locator('.dockrow [data-dock="assets"] .dh > span').first().click();
    await p.waitForSelector(".dockrow:not(.folded)", { timeout: 2000 });
    // The picture: the stage's height, and what a click at its centre reaches.
    const picture = () =>
      p.evaluate(() => {
        const st = document.querySelector(".stage").getBoundingClientRect();
        const hit = document.elementFromPoint(st.x + st.width / 2, st.y + st.height / 2);
        const what = hit ? `${hit.tagName.toLowerCase()}${typeof hit.className === "string" && hit.className.trim() ? "." + hit.className.trim().split(/\s+/).join(".") : ""}` : "nothing";
        return { h: Math.round(st.height), top: Math.round(st.top), onPicture: !!hit?.closest(".stage .frame"), what };
      });
    const before = await picture();
    assert(before.h >= STAGE_MIN, `at ${at} the stage is ${before.h} px tall (its centre is ${before.what})`);
    assert(before.onPicture, `at ${at} the stage's centre is ${before.what}, not the picture`);
    // The Edit band keeps its least height, with a whole track under the ruler: a V1 clip takes a click.
    const band = await box(p, ".editwrap");
    assert(band.height >= 224 - 0.5, `at ${at} the Edit band is ${Math.round(band.height)} px, under its 224 px least height`);
    const clip = p.locator('[data-item="clip-1"]');
    await clip.scrollIntoViewIfNeeded();
    const clipWhy = await covered(p, '[data-item="clip-1"]');
    assert(!clipWhy, `at ${at} clip-1's centre is under ${clipWhy}`);
    await clip.click({ timeout: 3000 });
    await p.waitForSelector('.edit.on[data-item="clip-1"]', { timeout: 2000 });
    // The Assets dock: brought into view (the docks under the player scroll when they can't all fit),
    // all of it inside the window, and its buttons take a real click. The picture doesn't move.
    const assets = p.locator('[data-dock="assets"]');
    await assets.scrollIntoViewIfNeeded();
    const dock = await box(p, '[data-dock="assets"]');
    assert(dock.y + dock.height <= size.height + 0.5, `at ${at} the Assets dock's foot is ${Math.round(dock.y + dock.height - size.height)} px past the window's bottom edge`);
    const refresh = assets.getByRole("button", { name: "Look at the assets folder again" });
    const refreshWhy = await covered(p, '[data-dock="assets"] button[aria-label="Look at the assets folder again"]');
    assert(!refreshWhy, `at ${at} the Assets dock's refresh button is under ${refreshWhy}`);
    await refresh.click({ timeout: 3000 });
    const after = await picture();
    assert(after.h >= STAGE_MIN && after.onPicture && after.top === before.top, `at ${at}, with the Assets dock scrolled into view, the stage is ${after.h} px at y ${after.top} (was ${before.h} at ${before.top}), its centre ${after.what}`);
    await p.screenshot({ path: join(SHOTS, `stage-${at}-${THEME}.png`) });
    await p.close();
    assert(e9.length === 0, e9.join(" | "));
    seen.push(`${at}: stage ${before.h} px, band ${Math.round(band.height)}, Assets ${Math.round(dock.height)}`);
  }
  return `${seen.join("; ")}; clip-1 and the Assets refresh button took real clicks`;
});

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
