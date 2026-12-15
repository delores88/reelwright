// Headless checks of music and media added by hand to a film's edit (0.9.2, newcomer test fix 3): a film
// with an edit plays its Edit timeline, so what is added by hand must land there.
// - An empty audio track says "Add music…": it opens the sound picker's music search (CC0 and CC BY, each
//   with its credit line), and the track added goes on that audio track, 12 dB under the footage.
// - The Audio mixer has Add music… too, in either of its faces: the track goes on a free audio track at
//   the playhead.
// - A file in Assets drags onto a track of the timeline: a video with its sound linked on an audio
//   track, a picture as a still.
// - The film's settings no longer say music "comes in a later release".
// - Every way the picker brings a sound into a film with an edit lands on the timeline (0.9.2 review): a second
//   and third track in one picker session, Get from Pixabay, From the Recorder, Import a file, and a track the
//   film already has ("Put on the timeline"). Nothing ends "added to the mix" with no clip.
// - The credit follows the timeline: the film's mix keeps a placed sound muted, for its credit only; deleting
//   its last clip (or undoing the add) takes the credit out, and Undo or Put on the timeline brings it back.
// - Removing a track from the film says its clip comes off the timeline, and takes it off.
// - An Assets row drags onto a track with a real pointer where the row can be reached.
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

async function open({ query = "?jobs=none", docks = ["director", "edit", "assets", "mixer"], size = { width: W, height: H } } = {}) {
  const page = await browser.newPage({ viewport: size });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }).catch(() => {}));
  await page.addInitScript(([theme, open]) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "auto", open: { auto: open, manual: open }, onboarded: true }));
  }, [THEME, docks]);
  // No make running on the sample film: the picker's Add waits while one does.
  await page.goto(URL0 + query);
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

const musicOf = (tl) => allItems(tl).filter((i) => i.source?.startsWith("music/"));
/** A music file's id in the film: the first 16 of its hash, as the engine names it. */
const assetId = (source) => source.split("/").pop().slice(0, 16);
/** The film's mix as the engine keeps it: the tracks it credits. */
const mixOf = (page) =>
  page.evaluate(() => {
    const path = window.__rwPreview.soundCalls().findLast((c) => c.args.path)?.args.path;
    return path ? window.__rwPreview.mixNow(path).tracks.map((t) => ({ id: t.asset_id, mute: !!t.mute, kind: t.kind ?? "music" })) : [];
  });
/** Wait until the mix does (or doesn't) credit the sound, and say what it holds. */
async function mixHas(page, id, want, what) {
  const until = Date.now() + 8000;
  let now = [];
  while (Date.now() < until) {
    now = await mixOf(page);
    if (now.some((t) => t.id === id) === want) return now;
    await page.waitForTimeout(100);
  }
  throw new Error(`${what}: the mix holds ${JSON.stringify(now)}`);
}
const picker = (page) => page.locator(".modal, [role=dialog]").filter({ hasText: "Add sound" }).first();
/** What the status line said last about a sound going somewhere: never "to the mix" in a film with an edit. */
async function saidPut(page, title) {
  await page.getByText(`Put “${title}” on `).first().waitFor({ timeout: 10000 });
  const mix = await page.getByText(`“${title}”`).filter({ hasText: /to the mix/ }).count();
  assert(!mix, `the app says “${title}” was added to the mix`);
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

/* Every way in lands on the timeline; the credit follows the timeline (0.9.2 review). */
{
  // ?clips=one: the film has one Recorder clip (a door knock).
  const { page, errors } = await open({ query: "?jobs=none&clips=one" });
  let lane = null;
  const titles = [];

  await check("a second track added in the same picker lands on the timeline too, after the first", async () => {
    await page.getByRole("button", { name: "Audio track" }).click();
    await page.waitForFunction(() => window.__rwPreview.timeline().tracks.filter((t) => t.kind === "audio").length === 3, null, { timeout: 5000 });
    lane = (await disk(page)).tracks.find((t) => t.kind === "audio" && !t.items.length).id;
    await page.locator(`.edlane[data-track="${lane}"] [data-action="add-music-track"]`).click();
    const dlg = picker(page);
    await dlg.waitFor({ timeout: 5000 });
    await dlg.locator('input[aria-label="Search music"]').fill("music");
    await dlg.locator('[data-action="search-music"]').click();
    await dlg.locator(".sresr").first().waitFor({ timeout: 5000 });
    for (let n = 1; n <= 2; n++) {
      const row = dlg.locator(".sres[data-results] .sresr").filter({ has: page.locator('[data-action="get-music"]:not([disabled])') }).first();
      const title = (await row.locator(".srest b").first().innerText()).trim();
      titles.push(title);
      const before = await rev(page);
      await row.locator('[data-action="get-music"]').click();
      const tl = await saved(page, before);
      await saidPut(page, title);
      assert(musicOf(tl).length === n, `after adding track ${n} (“${title}”) the timeline holds ${musicOf(tl).length} music clip(s)`);
    }
    await shot(page, "picker-two-adds");
    const m = musicOf(await disk(page)).sort((a, b) => a.at - b.at);
    assert(m.every((c) => c.track === lane), `the tracks are on ${m.map((c) => c.track)}, not both on ${lane}`);
    assert(Math.abs(m[1].at - (m[0].at + (m[0].out - m[0].in))) < 0.05, `the second starts at ${m[1].at}, the first ends at ${m[0].at + m[0].out - m[0].in}`);
    // The picker says where each track is: on the timeline, not "in the mix".
    const rows = await dlg.locator("[data-film-tracks] .sresr").allInnerTexts();
    assert(rows.length === 2 && rows.every((r) => /On the Edit timeline/.test(r) && !/In the mix/.test(r)), `the picker's own list reads ${JSON.stringify(rows)}`);
    // The mix credits both, muted: they play from the timeline, once.
    for (const c of m) {
      const mix = await mixHas(page, assetId(c.source), true, `no credit for ${c.source}`);
      assert(mix.find((t) => t.id === assetId(c.source)).mute, `${c.source} also sounds in the mix: ${JSON.stringify(mix)}`);
    }
    return `${titles.join(" then ")} on ${lane} at ${m.map((c) => c.at.toFixed(1)).join(" and ")} s`;
  });

  await check("Get from Pixabay puts its track on the timeline, and says so", async () => {
    const dlg = picker(page);
    const n0 = musicOf(await disk(page)).length;
    await dlg.locator('[data-tab="pixabay"]').click();
    await dlg.locator('[data-field="pixabay-query"]').fill("calm piano");
    const before = await rev(page);
    await dlg.locator('[data-action="start-pixabay"]').click();
    const tl = await saved(page, before);
    const said = (await dlg.locator('[data-result="added"]').innerText({ timeout: 8000 })).trim();
    await shot(page, "picker-pixabay");
    assert(/Put “Calm Horizons” on .* of the Edit timeline/.test(said) && !/to the mix/.test(said), `the Pixabay tab says: ${said}`);
    await saidPut(page, "Calm Horizons");
    const m = musicOf(tl);
    assert(m.length === n0 + 1, `music clips on the edit: ${n0} before Pixabay, ${m.length} after`);
    const mine = m.find((c) => c.source.endsWith(".mp3"));
    await mixHas(page, assetId(mine.source), true, "no credit for the Pixabay track");
    return `${mine.id} on ${mine.track} at ${mine.at.toFixed(1)} s`;
  });

  await check("a Recorder clip goes on the timeline, at its own length and an effect's level", async () => {
    const dlg = picker(page);
    const n0 = musicOf(await disk(page)).length;
    await dlg.locator('[data-tab="recorder"]').click();
    await dlg.locator("[data-clip]").first().click();
    await dlg.locator('[data-field="clip-artist"]').fill("The film's maker");
    const btn = dlg.locator('[data-action="add-clip"]');
    assert(/Add the clip to the timeline/.test(await btn.innerText()), `the Recorder tab's button says: ${await btn.innerText()}`);
    const title = await dlg.locator('[data-field="clip-title"]').inputValue();
    const before = await rev(page);
    await btn.click();
    const tl = await saved(page, before);
    await saidPut(page, title);
    const m = musicOf(tl);
    const mine = m.find((c) => c.source.endsWith(".wav"));
    assert(m.length === n0 + 1 && mine, `music clips on the edit: ${n0} before the Recorder clip, ${m.length} after`);
    assert(Math.abs(mine.out - mine.in - 2.4) < 0.05 && mine.volume_db === -6, `the clip is ${mine.out - mine.in} s at ${mine.volume_db} dB`);
    return `“${title}” ${(mine.out - mine.in).toFixed(1)} s at ${mine.volume_db} dB on ${mine.track}`;
  });

  await check("a file imported with its credit goes on the timeline", async () => {
    const dlg = picker(page);
    const n0 = musicOf(await disk(page)).length;
    await dlg.locator('[data-tab="import"]').click();
    await dlg.locator('[data-field="title"]').fill("House Theme");
    await dlg.locator('[data-field="artist"]').fill("The film's maker");
    const before = await rev(page);
    await dlg.locator('[data-action="import-music"]').click();
    const tl = await saved(page, before);
    await saidPut(page, "House Theme");
    assert(musicOf(tl).length === n0 + 1, `music clips on the edit: ${n0} before the import, ${musicOf(tl).length} after`);
    await dlg.getByRole("button", { name: "Done" }).click();
    await page.locator(".dscrim").waitFor({ state: "detached", timeout: 5000 });
    return `${musicOf(tl).length} sounds on the edit`;
  });

  let gone = null;
  await check("deleting a track's clip takes its credit out of the film, and Undo brings both back", async () => {
    const tl0 = await disk(page);
    gone = musicOf(tl0).sort((a, b) => a.at - b.at)[0];
    const id = assetId(gone.source);
    await mixHas(page, id, true, "the track had no credit to begin with");
    const del = async () => {
      const it = page.locator(`[data-item="${gone.id}"]`);
      await it.scrollIntoViewIfNeeded();
      await it.click({ position: { x: 20, y: 8 } });
      const before = await rev(page);
      await page.keyboard.press("Delete");
      const tl = await saved(page, before);
      assert(!musicOf(tl).some((c) => c.source === gone.source), "Delete left the clip on the timeline");
    };
    await del();
    const after = await mixHas(page, id, false, "the clip is deleted but its credit is still in the film");
    const undo = page.locator('button[aria-label^="Undo (Ctrl+Z)"]').first();
    let before = await rev(page);
    await undo.click();
    assert(musicOf(await saved(page, before)).some((c) => c.source === gone.source), "Undo didn't bring the clip back");
    const back = await mixHas(page, id, true, "Undo brought the clip back without its credit");
    assert(back.find((t) => t.id === id).mute, "the credit came back sounding in the mix");
    // Undoing the add itself (the newest change of this track) is the same as deleting its clip.
    await del();
    await mixHas(page, id, false, "deleted again, the credit stayed");
    return `mix tracks ${after.length} without it, ${back.length} with it`;
  });

  await check("a track with no clip left can be put back on the timeline from the picker", async () => {
    await page.locator('[data-dock="mixer"] [data-action="add-music"]').first().click();
    const dlg = picker(page);
    await dlg.waitFor({ timeout: 5000 });
    const id = assetId(gone.source);
    const row = dlg.locator(`[data-film-tracks] .sresr[data-asset="${id}"]`);
    const text = await row.innerText();
    assert(!/In the mix|On the Edit timeline/.test(text), `the row of a track that is not on the timeline reads: ${text}`);
    // The search offers the same for a result the film already has.
    await dlg.locator('input[aria-label="Search music"]').fill("music");
    await dlg.locator('[data-action="search-music"]').click();
    await dlg.locator(".sres[data-results] .sresr").first().waitFor({ timeout: 5000 });
    assert(await dlg.locator('.sres[data-results] [data-action="put-on-timeline"]').count(), "the search has no Put on the timeline for a track the film has");
    await shot(page, "picker-put-back");
    const before = await rev(page);
    await row.locator('[data-action="put-on-timeline"]').click();
    const tl = await saved(page, before);
    await saidPut(page, titles[0]);
    assert(musicOf(tl).some((c) => c.source === gone.source), "Put on the timeline put no clip there");
    await mixHas(page, id, true, "back on the timeline without its credit");
    assert(/On the Edit timeline/.test(await row.innerText()), `the row now reads: ${await row.innerText()}`);
    return (await row.innerText()).replace(/\s+/g, " ").slice(0, 80);
  });

  await check("removing a track from the film says its clip comes off the timeline, and takes it off", async () => {
    const dlg = picker(page);
    const id = assetId(gone.source);
    await dlg.locator(`[data-film-tracks] .sresr[data-asset="${id}"] [data-action="remove-track"]`).click();
    const ask = page.locator(".dlg").filter({ hasText: "Remove this track from the film?" }).first();
    await ask.waitFor({ timeout: 5000 });
    const words = await ask.innerText();
    await shot(page, "remove-asks");
    assert(/its clip comes off the Edit timeline/.test(words) && !/out of the mix/.test(words), `the question reads: ${words}`);
    const before = await rev(page);
    await ask.getByRole("button", { name: "Remove", exact: true }).click();
    const tl = await saved(page, before);
    assert(!musicOf(tl).some((c) => c.source === gone.source), "the track's file is gone but its clip is still on the timeline (the next export would be refused)");
    await page.getByText("off the Edit timeline").first().waitFor({ timeout: 5000 });
    await mixHas(page, id, false, "the removed track is still credited");
    await dlg.getByRole("button", { name: "Done" }).click();
    return `${musicOf(tl).length} sounds left on the edit`;
  });

  await check("no page errors in the picker's ways in", async () => {
    assert(!errors.length, errors.join("\n"));
  });
  await page.close();
}

/* A real pointer, where the Assets rows can be reached (at 1600x1000 with four panels open they sit under the window's edge). */
{
  const { page, errors } = await open({ docks: ["edit", "assets"], size: { width: 1700, height: 1500 } });
  await check("a video dragged from Assets with the mouse lands on the track it is dropped on", async () => {
    const tl0 = await disk(page);
    const row = page.locator('.arow[data-asset="assets/shop/arrival.mp4"]');
    await row.scrollIntoViewIfNeeded();
    const rb = await row.boundingBox();
    const V = tl0.tracks.find((t) => t.kind === "video").id;
    const lb = await page.locator(`.edlane[data-track="${V}"]`).boundingBox();
    const from = { x: rb.x + 40, y: rb.y + rb.height / 2 };
    const hit = await page.evaluate(([x, y]) => !!document.elementFromPoint(x, y)?.closest(".arow"), [from.x, from.y]);
    assert(hit, `the Assets row is not under the pointer at ${Math.round(from.x)},${Math.round(from.y)}`);
    const before = await rev(page);
    await page.mouse.move(from.x, from.y);
    await page.mouse.down();
    await page.mouse.move(from.x + 20, from.y + 10, { steps: 4 });
    await page.mouse.move(lb.x + 500, lb.y + lb.height / 2, { steps: 12 });
    await page.mouse.move(lb.x + 506, lb.y + lb.height / 2, { steps: 3 });
    await page.locator(".edlane.drop").first().waitFor({ timeout: 2000 }).catch(() => {});
    const lit = await page.locator(".edlane.drop").evaluateAll((els) => els.map((e) => e.dataset.track));
    await page.mouse.up();
    const tl = await saved(page, before);
    const added = allItems(tl).filter((i) => !allItems(tl0).some((o) => o.id === i.id));
    assert(lit.includes(V), `the track under the pointer was not marked as the drop target: ${JSON.stringify(lit)}`);
    assert(added.some((i) => i.source === "assets/shop/arrival.mp4" && i.trackKind === "video") && added.some((i) => i.trackKind === "audio"), `the drop added ${JSON.stringify(added)}`);
    assert(!errors.length, errors.join("\n"));
    return added.map((i) => `${i.id} on ${i.track}`).join(", ");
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
