// Headless checks of music and media added by hand to a film's edit (0.9.2, newcomer test fix 3): a film
// with an edit plays its Edit timeline, so what is added by hand must land there.
// - An empty audio track says "Add music…": it opens the sound picker's music search (CC0 and CC BY, each
//   with its credit line), and the track added goes on that audio track, 12 dB under the footage.
// - The Audio mixer has Add music… too, in either of its faces: the track goes on a free audio track at
//   the playhead.
// - A file in Assets drags onto a track of the timeline: a video with its sound linked on an audio
//   track, a picture as a still.
// - The film's settings no longer say music "comes in a later release".
// Each check reads the timeline the preview's engine mock saved (preview/timeline.ts, window.__rwPreview).
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/music.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs;
// RW_THEME light or dark (default light); RW_SIZE a window size such as 1280x800 (default 1600x1000).
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const THEME = process.env.RW_THEME || "light";
const [W, H] = (process.env.RW_SIZE ?? "1600x1000").split("x").map(Number);
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "music");
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with this test`);

let failed = 0;
async function check(name, fn) {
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

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function open() {
  const page = await browser.newPage({ viewport: { width: W, height: H } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }).catch(() => {}));
  await page.addInitScript((theme) => {
    const open = ["director", "edit", "assets", "mixer"];
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "auto", open: { auto: open, manual: open }, onboarded: true }));
  }, THEME);
  // No make running on the sample film: the picker's Add waits while one does.
  await page.goto(URL0 + "?jobs=none");
  await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  return { page, errors };
}
const disk = (page) => page.evaluate(() => window.__rwPreview.timeline());
const rev = (page) => page.evaluate(() => window.__rwPreview.timelineRevision());
async function saved(page, before) {
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, before, { timeout: 8000 });
  await page.waitForTimeout(80);
  return disk(page);
}
/**
 * Drag an Assets row onto a lane, `x` pixels into the lane's visible part. The drag goes as the browser sends one
 * (dragstart on the row, dragover and drop on the lane, one DataTransfer), dispatched on the elements: the row of
 * docks under the player is short at this size, so the row can sit under the status bar (layout is another fix).
 */
async function dragAsset(page, file, trackId, x) {
  const row = page.locator(`.arow[data-asset="${file}"]`);
  await row.waitFor({ state: "attached", timeout: 8000 });
  assert((await row.getAttribute("draggable")) === "true", `the Assets row of ${file} is not draggable`);
  const lane = page.locator(`.edlane[data-track="${trackId}"]`);
  await lane.scrollIntoViewIfNeeded();
  const b = await lane.boundingBox();
  const at = { clientX: Math.max(b.x, 0) + x, clientY: b.y + b.height / 2 };
  const dt = await page.evaluateHandle(() => new DataTransfer());
  await row.dispatchEvent("dragstart", { dataTransfer: dt });
  await lane.dispatchEvent("dragover", { dataTransfer: dt, ...at });
  await lane.dispatchEvent("drop", { dataTransfer: dt, ...at });
}
const itemsOf = (tl, trackId) => tl.tracks.find((t) => t.id === trackId)?.items ?? [];
const allItems = (tl) => tl.tracks.flatMap((t) => t.items.map((i) => ({ ...i, track: t.id, trackKind: t.kind })));
async function shot(page, name) {
  await page.screenshot({ path: join(SHOTS, `${name}-${THEME}-${W}x${H}.png`) });
}
/** Pick the first result of the picker's music search and add it. */
async function addFromSearch(page) {
  const dlg = page.locator(".modal, [role=dialog]").filter({ hasText: "Add sound" }).first();
  await dlg.waitFor({ timeout: 5000 });
  assert(await dlg.locator('[data-tab="search"][aria-selected="true"]').count(), "the picker didn't open on the music search");
  try {
    // "music" lists the whole sample catalogue; the first track not yet in the film is added.
    await dlg.locator('input[aria-label="Search music"]').fill("music");
    await dlg.locator('[data-action="search-music"]').click();
    await dlg.locator(".sresr").first().waitFor({ timeout: 5000 });
    const row = dlg.locator(".sresr").filter({ has: page.locator('[data-action="get-music"]:not([disabled])') }).first();
    const credit = (await row.locator("[data-credit]").innerText()).trim();
    const title = (await row.locator(".srest b").first().innerText()).trim();
    const before = await rev(page);
    await row.locator('[data-action="get-music"]').click();
    return await placed(dlg, before, credit, title);
  } finally {
    if (await page.locator(".dscrim").count()) await page.keyboard.press("Escape");
  }
}
async function placed(dlg, before, credit, title) {
  const page = dlg.page();
  const tl = await saved(page, before);
  // The status line says where it went once the add has finished.
  await page.getByText(`Put “${title}” on `).first().waitFor({ timeout: 8000 });
  await shot(page, "picker-added");
  await dlg.getByRole("button", { name: "Done" }).click();
  await page.locator(".dscrim").waitFor({ state: "detached", timeout: 5000 });
  return { tl, credit };
}

/* ------------------------------------------------------------ the checks */

{
  const { page, errors } = await open();

  await check("an empty audio track offers Add music…, and the track added lands on it", async () => {
    await page.getByRole("button", { name: "Audio track" }).click();
    await page.waitForFunction(() => window.__rwPreview.timeline().tracks.filter((t) => t.kind === "audio").length === 3, null, { timeout: 5000 });
    const tl0 = await disk(page);
    const empty = tl0.tracks.find((t) => t.kind === "audio" && !t.items.length);
    assert(empty, "no empty audio track after + Audio track");
    const btn = page.locator(`.edlane[data-track="${empty.id}"] [data-action="add-music-track"]`);
    await btn.scrollIntoViewIfNeeded();
    assert(await btn.isVisible(), `the empty track ${empty.id} has no visible Add music… button`);
    await shot(page, "empty-track");
    await btn.click();
    const { tl, credit } = await addFromSearch(page);
    const on = itemsOf(tl, empty.id);
    assert(on.length === 1, `expected one clip on ${empty.id}, got ${JSON.stringify(on)}`);
    assert(on[0].source.startsWith("music/"), `the clip's source is ${on[0].source}, not the film's music`);
    assert(on[0].volume_db === -12, `music came in at ${on[0].volume_db} dB, not -12`);
    assert(on[0].out - on[0].in > 1, `the clip is ${on[0].out - on[0].in} s long`);
    assert(credit.length > 5, "the search result showed no credit line");
    assert(!(await page.locator(`.edlane[data-track="${empty.id}"] [data-action="add-music-track"]`).count()), "the filled track still offers Add music…");
    // The timeline names it by its title, not by the hash its file is stored under.
    const shown = await page.locator(`[data-item="${on[0].id}"]`).innerText();
    assert(credit.includes(shown.split(" · ")[0].trim()) && !/[0-9a-f]{40}/.test(shown), `the clip is labelled "${shown}"`);
    return `${on[0].source} on ${empty.id}, ${(on[0].out - on[0].in).toFixed(1)} s; credit "${credit.slice(0, 50)}"`;
  });

  await check("the Audio mixer's Add music… puts the track on the edit at the playhead", async () => {
    const tl0 = await disk(page);
    const n0 = allItems(tl0).filter((i) => i.source?.startsWith("music/")).length;
    const btn = page.locator('[data-dock="mixer"] [data-action="add-music"]').first();
    assert(await btn.count(), "the Audio mixer has no Add music button");
    await btn.scrollIntoViewIfNeeded();
    await btn.click();
    const { tl } = await addFromSearch(page);
    const music = allItems(tl).filter((i) => i.source?.startsWith("music/"));
    assert(music.length === n0 + 1, `music clips on the edit: ${n0} before, ${music.length} after`);
    const added = music.find((m) => !allItems(tl0).some((o) => o.id === m.id));
    assert(added && added.trackKind === "audio", `the new music is not on an audio track: ${JSON.stringify(added)}`);
    return `${added.id} on ${added.track} at ${added.at} s`;
  });

  await check("a video dragged from Assets lands on the timeline with its sound linked", async () => {
    const tl0 = await disk(page);
    const before = await rev(page);
    await dragAsset(page, "assets/shop/arrival.mp4", "V2", 40);
    const tl = await saved(page, before);
    await shot(page, "dragged-video");
    const added = allItems(tl).filter((i) => !allItems(tl0).some((o) => o.id === i.id));
    const v = added.find((i) => i.trackKind === "video");
    const a = added.find((i) => i.trackKind === "audio");
    assert(v && v.source === "assets/shop/arrival.mp4", `no video clip of arrival.mp4: ${JSON.stringify(added)}`);
    assert(a && a.link === v.id && v.link === a.id, `its sound isn't linked: ${JSON.stringify(added)}`);
    return `${v.id} on ${v.track} at ${v.at.toFixed(2)} s, sound ${a.id} on ${a.track}`;
  });

  await check("a picture dragged from Assets lands as a still", async () => {
    const tl0 = await disk(page);
    const before = await rev(page);
    await dragAsset(page, "assets/shop/counter.jpg", "V1", 60);
    const tl = await saved(page, before);
    const added = allItems(tl).filter((i) => !allItems(tl0).some((o) => o.id === i.id));
    assert(added.length === 1 && added[0].kind === "image" && added[0].source === "assets/shop/counter.jpg", `got ${JSON.stringify(added)}`);
    assert(added[0].w === tl.width && added[0].h === tl.height, `the still doesn't fill the frame: ${added[0].w}x${added[0].h}`);
    return `${added[0].id} on ${added[0].track}`;
  });

  await check("no page errors", async () => {
    assert(!errors.length, errors.join("\n"));
  });
  await page.close();
}

await check("the film's settings don't say music comes in a later release", async () => {
  const { page } = await open();
  const text = await page.evaluate(() => document.body.innerText);
  const src = await page.evaluate(async () => (await import("/src/state/settings.ts")).settings.music.why);
  await page.close();
  assert(!/later release/i.test(src), `Music's reason still says: ${src}`);
  assert(!/later release/i.test(text), "the page says music comes in a later release");
  return src;
});

await browser.close();
console.log(failed ? `${failed} FAILED` : "ALL PASS");
process.exit(failed ? 1 : 0);
