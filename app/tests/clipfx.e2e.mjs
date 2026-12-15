// Headless checks for the Look, Mixer and Fix tools on a timeline clip (0.8.0): while the player
// shows the Edit dock's preview, they change the selected clip's effects in edit/timeline.json
// through timeline_save, and Undo takes a change back. Driven through the browser preview with
// real pointer drags, then assertions on the timeline JSON the preview's mock of the engine holds
// (preview/timeline.ts, read through window.__rwPreview). Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/clipfx.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, as tests/edit.e2e.mjs; RW_THEME (default: none saved, so dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
mkdirSync(SHOTS, { recursive: true });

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
// The Edit band 380 px tall and the row 246 px, as a user set them: the heights these checks were written
// for (a whole V1 and A1 under V2, the Look and Mixer controls on screen). First run gives the picture 45%
// of the window and folds the row when both don't fit (tests/layout.e2e.mjs); the window is tall enough
// for these heights to stay over a picture of 30%.
const page = await browser.newPage({ viewport: { width: 1700, height: 1300 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
// No theme saved: a first run, which opens dark. RW_THEME=light|dark picks one.
const THEME = process.env.RW_THEME ?? "dark";
await page.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "manual", onboarded: true, rowOpened: true, panes: { studio: { edit: 380, row: 246 } }, open: { auto: ["director", "edit"], manual: ["edit", "look", "mixer"] } }));
}, process.env.RW_THEME ?? null);
await page.goto(URL0);
await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });

/* ------------------------------------------------------------ helpers */

const disk = () => page.evaluate(() => window.__rwPreview.timeline());
const rev = () => page.evaluate(() => window.__rwPreview.timelineRevision());
const saves = () => page.evaluate(() => window.__rwPreview.timelineSaves().length);
async function saved(before) {
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, before, { timeout: 5000 });
  await page.waitForTimeout(120);
  return disk();
}
const find = (tl, id) => {
  for (const t of tl.tracks) {
    const it = t.items.find((i) => i.id === id);
    if (it) return it;
  }
  return null;
};
const box = async (sel) => {
  const b = await page.locator(sel).first().boundingBox();
  assert(b, `${sel} is not on screen`);
  return b;
};
const look = page.locator("[data-session-look]");
const mixer = page.locator("[data-session-mixer]");
const video = page.locator("video").first();
async function select(id) {
  const b = await box(`[data-item="${id}"]`);
  await page.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
}
async function seekTo(id) {
  const c = await box(`[data-item="${id}"]`);
  const ruler = await box(".edruler");
  await page.mouse.click(c.x + c.width / 2, ruler.y + ruler.height / 2);
  await page.waitForTimeout(250);
}

/* ------------------------------------------------------------ the checks */

const start = await disk();

await check("the edit's preview in the player turns Look and Mixer to the timeline's clips, Save hidden", async () => {
  await page.locator(".edhb button", { hasText: "Preview" }).click();
  await page.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4")), null, { timeout: 8000 });
  await page.waitForSelector("[data-session-look] [data-edit-target]", { timeout: 5000 });
  // 0.9.2: with nothing selected, the tools are on the clip under the playhead (clip-1 at 0:00), and say so.
  const head = await look.locator("[data-edit-target]").innerText();
  assert(head.includes("01-doors-open.mp4") && head.includes("under the playhead"), `the Look dock says "${head}" with nothing selected`);
  const mhead = await mixer.locator("[data-edit-target]").innerText();
  assert(mhead.includes("01-doors-open.mp4") && mhead.includes("under the playhead"), `the Mixer says "${mhead}" with nothing selected`);
  assert((await look.locator(".fsave").count()) === 0 && (await mixer.locator(".fsave").count()) === 0, "Save is still shown");
  assert(await look.locator("[data-edit-note]").count(), "no note in place of Save");
  assert((await look.locator('[aria-label="Speed"]').count()) === 0, "Fix still offers Speed for a timeline clip");
  return `"${head.replace(/\s+/g, " ").trim()}", Save hidden`;
});

let wheelTl;
await check("a wheel drag on the selected clip saves its color into clip-2's effects (one save)", async () => {
  await select("clip-2");
  await page.waitForFunction(() => !document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled, null, { timeout: 3000 });
  const head = await look.locator("[data-edit-target]").innerText();
  assert(head.includes("02-counter-wide.mp4"), `the Look dock names "${head}"`);
  await look.locator('[data-group="wheels"] > summary').click();
  const pad = await box("[data-session-look] .pp-pad >> nth=1");
  const r0 = await rev();
  const n0 = await saves();
  // Midtones towards blue (240 degrees: down and to the left), in small steps like a hand.
  await page.mouse.move(pad.x + pad.width / 2, pad.y + pad.height / 2);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(pad.x + pad.width * (0.5 - 0.017 * i), pad.y + pad.height * (0.5 + 0.028 * i));
  await page.mouse.up();
  wheelTl = await saved(r0);
  await page.waitForTimeout(500);
  const c2 = find(wheelTl, "clip-2");
  const g = c2.effects?.color?.gamma;
  assert(g && g.b > 0.05 && g.r < 0, `clip-2's gamma wheel is ${JSON.stringify(g)}`);
  assert(JSON.stringify(find(wheelTl, "sound-2").effects) === JSON.stringify(find(start, "sound-2").effects), "the picture's change touched sound-2");
  for (const id of ["clip-1", "clip-3"]) assert(JSON.stringify(find(wheelTl, id).effects) === JSON.stringify(find(start, id).effects), `${id}'s effects changed`);
  const n = (await saves()) - n0;
  assert(n === 1, `${n} saves for one drag`);
  const label = await look.locator(".pp-wl").nth(1).innerText();
  return `gamma ${JSON.stringify(g)}, one timeline_save, "${label.replace(/\s+/g, " ")}"`;
});

await check("the player shows the grade live on clip-2 only", async () => {
  await seekTo("clip-2");
  const on2 = await video.evaluate((v) => v.style.filter);
  await seekTo("clip-1");
  const on1 = await video.evaluate((v) => v.style.filter);
  await seekTo("clip-2");
  assert(on2.includes("rw-grade"), `filter on clip-2: "${on2}"`);
  assert(on1 === "", `filter on clip-1: "${on1}"`);
  await page.screenshot({ path: join(SHOTS, `clipfx-graded-${THEME}.png`) });
  return `clip-2: ${on2}; clip-1: none`;
});

await check("Undo (Ctrl+Z) takes the wheel back: clip-2's effects and the wheel are as before", async () => {
  const r0 = await rev();
  await page.locator(".edtl").focus();
  await page.keyboard.press("Control+z");
  const tl = await saved(r0);
  assert(JSON.stringify(find(tl, "clip-2").effects) === JSON.stringify(find(start, "clip-2").effects), `clip-2's effects after Undo: ${JSON.stringify(find(tl, "clip-2").effects)}`);
  assert(JSON.stringify(tl) === JSON.stringify(start), "Undo did not restore the whole timeline");
  await page.waitForFunction(() => document.querySelectorAll("[data-session-look] .pp-wl")[1]?.textContent?.includes("Midtones 0"), null, { timeout: 3000 });
  const dot = await look.locator(".pp-pad").nth(1).getAttribute("aria-valuetext");
  assert(dot === "0%", `the Midtones dot is at ${dot}`);
  const filter = await video.evaluate((v) => v.style.filter);
  assert(filter === "", `the player still shows a grade: "${filter}"`);
  return "timeline back to the first revision, the wheel at 0%, no live grade";
});

await check("the Mixer's voice tools and mute go to the linked sound clip, not the picture", async () => {
  const r0 = await rev();
  const n0 = await saves();
  await mixer.locator('[data-group="voice"] input[type=range]').first().evaluate((el) => {
    el.value = "0.6";
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const tl = await saved(r0);
  const s2 = find(tl, "sound-2");
  assert(s2.effects?.audio?.cleanup === 0.6, `sound-2's audio: ${JSON.stringify(s2.effects?.audio)}`);
  assert(JSON.stringify(find(tl, "clip-2").effects) === JSON.stringify(find(start, "clip-2").effects), "the sound's change touched clip-2");
  const r1 = await rev();
  await mixer.locator(".fch-h button").click();
  const tl2 = await saved(r1);
  assert(find(tl2, "sound-2").muted === true, "sound-2 is not muted");
  assert((await saves()) - n0 === 2, `${(await saves()) - n0} saves for two changes`);
  return `sound-2: cleanup 0.6, then muted`;
});

await check("selecting another clip shows its own effects; a chat change reloads them", async () => {
  await select("clip-3");
  await page.waitForFunction(() => document.querySelector("[data-session-mixer] [data-edit-target]")?.textContent?.includes("03-shelves-reset.mp4"), null, { timeout: 3000 });
  const cleanup = await mixer.locator('[data-group="voice"] input[type=range]').first().inputValue();
  assert(Number(cleanup) === 0, `clip-3's sound shows cleanup ${cleanup}`);
  // The chat writes an exposure on clip-3 behind the dock's back.
  await page.evaluate(() => {
    const p = window.__rwPreview;
    const tl = p.timeline();
    tl.tracks.find((t) => t.id === "V1").items.find((i) => i.id === "clip-3").effects = { exposure: 0.5 };
    p.putTimeline(tl);
    window.dispatchEvent(new CustomEvent("rw-timeline-saved", { detail: { path: p.timelinePath(), timeline: tl, revision: p.timelineRevision(), canUndo: p.timelineCanUndo() } }));
  });
  await page.waitForFunction(() => [...document.querySelectorAll("[data-session-look] .fsl")].some((l) => l.textContent.includes("Exposure") && l.textContent.includes("+0.50")), null, { timeout: 3000 });
  await look.screenshot({ path: join(SHOTS, `clipfx-look-${THEME}.png`) });
  await mixer.screenshot({ path: join(SHOTS, `clipfx-mixer-${THEME}.png`) });
  return "clip-3's cleanup 0; the chat's exposure +0.50 shown";
});

// A save blurs a box's end frame ("To here" puts the end on the frame under the playhead), so
// the player shows the box on that frame too, and not on a later one.
await check("a blur box set to end at the playhead (To here) is on in the player at that frame, as a save blurs it, and off after it", async () => {
  await select("clip-2");
  await page.waitForFunction(() => !document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled, null, { timeout: 3000 });
  const c = await box('[data-item="clip-2"]');
  const ruler = await box(".edruler");
  const at = async (f) => {
    await page.mouse.click(c.x + c.width * f, ruler.y + ruler.height / 2);
    await page.waitForTimeout(250);
  };
  await at(0.3);
  const fix = look.locator('[data-group="fix"]');
  if (!(await fix.evaluate((d) => d.open))) await fix.locator("summary").first().click();
  await fix.locator("button", { hasText: "Blur box" }).click();
  await page.waitForTimeout(300);
  await at(0.6);
  // Moving the playhead leaves no box selected: pick it in the list, as a user would.
  await fix.locator(".lyl-row").last().click();
  const r0 = await rev();
  await fix.locator("button", { hasText: "To here" }).click();
  const tl = await saved(r0);
  const b = find(tl, "clip-2").effects?.motion?.blur?.at(-1);
  assert(b && b.end > b.start, `clip-2's blur boxes: ${JSON.stringify(find(tl, "clip-2").effects?.motion?.blur)}`);
  const sel = page.locator(".pp-blur.sel");
  const onAtEnd = await sel.evaluate((el) => !el.classList.contains("idle"));
  await page.screenshot({ path: join(SHOTS, `clipfx-blur-end-${THEME}.png`) });
  await at(0.8);
  const offAfter = await sel.evaluate((el) => el.classList.contains("idle"));
  assert(onAtEnd, `the box (${b.start.toFixed(3)}-${b.end.toFixed(3)} s of the source) is off in the player on its end frame`);
  assert(offAfter, "the box is still on in the player after its end");
  return `box ${b.start.toFixed(3)}-${b.end.toFixed(3)} s of the source: on at its end frame, off after`;
});

// 0.9.0: on a locked track a blur box showed in the player and moved under a drag, though nothing
// was saved; it now stays where it is, and its tip says why.
await check("on a locked track the blur box shows but stays where it is: a drag moves nothing and saves nothing", async () => {
  const v1 = (await disk()).tracks.find((t) => t.items.some((i) => i.id === "clip-2")).id;
  let r0 = await rev();
  await page.locator(`.edhead button[aria-label^="Lock ${v1}"]`).click();
  await saved(r0);
  const el = page.locator(".pp-blur").last();
  const b0 = await el.boundingBox();
  assert(b0, "no blur box in the player");
  r0 = await rev();
  await page.mouse.move(b0.x + b0.width / 2, b0.y + b0.height / 2);
  await page.mouse.down();
  await page.mouse.move(b0.x + b0.width / 2 + 60, b0.y + b0.height / 2 + 30, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(400);
  const b1 = await el.boundingBox();
  const fixedNow = await el.evaluate((e) => e.classList.contains("fixed"));
  // The app shows a title as its own tip (data-tip); the label says the same.
  const tip = await el.getAttribute("data-tip");
  const label = await el.getAttribute("aria-label");
  await page.screenshot({ path: join(SHOTS, `clipfx-blur-locked-${THEME}.png`) });
  const saves = (await rev()) !== r0;
  r0 = await rev();
  await page.locator(`.edhead button[aria-label="Unlock ${v1}"]`).click();
  await saved(r0);
  assert(Math.abs(b1.x - b0.x) < 1 && Math.abs(b1.y - b0.y) < 1, `the box moved on screen: (${b0.x.toFixed(0)}, ${b0.y.toFixed(0)}) to (${b1.x.toFixed(0)}, ${b1.y.toFixed(0)})`);
  assert(!saves, "a save happened for a drag on a locked track");
  assert(fixedNow && /locked/i.test(tip ?? "") && label === tip, `the box's tip: ${tip}; its label: ${label}`);
  return tip;
});

/* ------------------------------------------------------------ the narrow Look dock */

// Beside the Director the Look dock is 256 px wide. 0.8.0's Log footage row let the browser's own
// picker take 168 of its 236 px, so the label broke onto two lines.
await check("the narrow Look dock (960 px, beside the Director): Log footage on one line, its picker inside the dock with each choice whole; a choice turns Save on", async () => {
  const p2 = await browser.newPage({ viewport: { width: 960, height: 1000 } });
  const e2 = [];
  p2.on("pageerror", (e) => e2.push(String(e)));
  await p2.addInitScript((theme) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "auto", onboarded: true, open: { auto: ["director", "look"], manual: ["director", "look"] } }));
  }, THEME);
  await p2.goto(`${URL0}?chats=1&clip=1`);
  const sel = p2.locator("[data-session-look] .flog select");
  await sel.waitFor({ timeout: 30000 });
  // 0.9.2: the film has an edit, so Look waits on the edit's clip until the user picks; Save is Finish's, on "Change only this file".
  await p2.locator("[data-file-only]").click({ timeout: 30000 });
  await p2.waitForSelector('[data-edit-away="file"]', { timeout: 10000 });
  const m = await p2.evaluate(() => {
    const row = document.querySelector("[data-session-look] .flog");
    const lab = row.querySelector("span");
    const pick = row.querySelector("select");
    const dock = row.closest(".dock");
    const cs = getComputedStyle(pick);
    const ctx = document.createElement("canvas").getContext("2d");
    ctx.font = cs.font;
    // Room for a choice's words: the picker less its padding and its drop-down arrow (about 18 px).
    const room = pick.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight) - 18;
    const widest = Math.max(...[...pick.options].map((o) => ctx.measureText(o.text).width));
    const L = lab.getBoundingClientRect();
    const S = pick.getBoundingClientRect();
    const D = dock.getBoundingClientRect();
    return { dock: Math.round(D.width), labelH: L.height, lineH: parseFloat(getComputedStyle(lab).lineHeight) || 16, picker: Math.round(S.width), inside: S.left >= D.left - 0.5 && S.right <= D.right + 0.5, room: Math.round(room), widest: Math.round(widest) };
  });
  assert(m.labelH < m.lineH * 1.5, `"Flat (log) footage" takes ${Math.round(m.labelH / m.lineH)} lines in the ${m.dock} px dock`);
  assert(m.inside, `the picker reaches past the ${m.dock} px Look dock`);
  assert(m.widest <= m.room, `the picker has ${m.room} px for its widest choice, which needs ${m.widest}`);
  // A choice by the picker itself: the conversion is applied on Save, so Save as a new version comes on.
  const save = p2.locator("button.fsave");
  assert(await save.isDisabled(), "Save as a new version is on before any change");
  await sel.selectOption({ label: "S-Log3 / S-Gamut3.Cine" });
  await p2.waitForFunction(() => document.querySelector("button.fsave")?.disabled === false, null, { timeout: 3000 });
  assert((await sel.inputValue()) === "slog3_cine", `the picker shows ${await sel.inputValue()}`);
  await p2.locator("[data-session-look]").screenshot({ path: join(SHOTS, `look-narrow-${THEME}.png`) });
  await p2.close();
  assert(e2.length === 0, e2.join(" | "));
  return `the dock ${m.dock} px: label on one line, picker ${m.picker} px (${m.room} px of words for a widest choice of ${m.widest}); S-Log3 picked, Save as a new version on`;
});

console.log(errors.length ? `page errors:\n${errors.join("\n")}` : "no page errors");
await browser.close();
if (failed || errors.length) process.exit(1);
