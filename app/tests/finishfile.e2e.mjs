// Finish's settings in the clip's file (0.9.0, docs/SETTINGS.md "A clip in Finish"): on the browser
// preview, a clip the film's chat made plays in the player; its settings file is read, the chat's
// writes show in the docks at once with a small "AI" mark, each change the user makes is written to
// the file with its path set by hand, and the chat's next write keeps the user's value (the app puts
// it back and says so). Trim, Save as, Mute and the layers are in the file the same way; "Back to the
// original" on an AI mark makes the original the user's; the pin's "Let the AI set this" takes the
// path off the list; a file the chat broke is said, the values stay, and the next change writes a
// good one. A chat file with no set_by_hand releases nothing; a removed file and one held open are
// said plainly; log footage the app converted has no AI mark. A file the chat removes while the clip
// isn't open is offered back on the next play, and stays offered until the user answers (0.9.2).
// Run in both themes:
//   RW_PREVIEW_URL=http://127.0.0.1:1517/ RW_THEME=dark node tests/finishfile.e2e.mjs
//   RW_PREVIEW_URL=http://127.0.0.1:1517/ RW_THEME=light node tests/finishfile.e2e.mjs
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const THEME = process.env.RW_THEME ?? "dark";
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
const context = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
const page = await context.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
await page.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, open: { auto: ["director", "look", "mixer", "contents"], manual: ["director", "look", "mixer", "contents"] } }));
}, THEME);
// 0.9.2: the sample film has an edit, which is what its export is made from, so with one of its files
// in the player the panels wait on the edit's clip until the user picks. Finish, which this suite is
// about, is the second choice: "Change only this file".
const fileOnly = async (p) => {
  await p.locator("[data-file-only]").click({ timeout: 30000 });
  await p.waitForSelector('[data-edit-away="file"]', { timeout: 10000 });
};
await page.goto(URL0 + "?clip=1&chats=1");
await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
await fileOnly(page);

const look = page.locator("[data-session-look]");
const mixer = page.locator("[data-session-mixer]");
const layers = page.locator("[data-session-layers]");
const file = () => page.evaluate(() => window.__rwPreview.finishFile());
const chat = (values, hand) => page.evaluate(([v, h]) => window.__rwPreview.chatWritesFinish(v, h ?? undefined), [values, hand ?? null]);
const slider = (dock, label) => dock.locator("label.fsl", { hasText: label }).first().locator("input");
/** A real click on a slider's track, at a fraction of its width. */
async function slide(loc, frac) {
  // In the middle of the dock, clear of the notes kept in sight at its top.
  await loc.evaluate((e) => e.scrollIntoView({ block: "center" }));
  const b = await loc.boundingBox();
  await page.mouse.click(b.x + 8 + (b.width - 16) * frac, b.y + b.height / 2);
}
/** The file once it has what `ok` wants (the docks write a change once the gesture ends). */
async function fileWhen(ok, what) {
  const end = Date.now() + 4000;
  let f = await file();
  while (!ok(f) && Date.now() < end) {
    await page.waitForTimeout(100);
    f = await file();
  }
  assert(ok(f), `${what}; the file has ${JSON.stringify(f && { exposure: f.exposure, contrast: f.contrast, start: f.start, format: f.format, mute: f.mute, layers: f.layers?.length, set_by_hand: f.set_by_hand })}`);
  return f;
}
const hand = (f) => f?.set_by_hand ?? [];
/** The colour has no red cast (no red in chrome; a mark is grey or the accent). */
const notRed = (rgb) => {
  const [r, g, b] = rgb.match(/\d+/g).map(Number);
  return !(r > 150 && r > g * 1.6 && r > b * 1.6);
};

await check("1. playing a clip the chat made reads its settings file, under edit/finish by the clip's path", async () => {
  await page.waitForFunction(() => window.__rwPreview.finishOpen() !== null, null, { timeout: 8000 });
  const open = await page.evaluate(() => window.__rwPreview.finishOpen());
  const calls = await page.evaluate(() => window.__rwPreview.finishCalls().map((c) => c.cmd));
  assert(calls.includes("finish_settings_get"), `calls: ${calls}`);
  assert(open.clip === "out/reelwright-launch-16x9.mp4", `open: ${JSON.stringify(open)}`);
  assert((await file()) === null, "a file was written before anything was set");
  return `read ${open.clip}'s file (none yet)`;
});

await check("2. the chat's write shows in the docks at once, each value it set with an AI mark and no pin", async () => {
  await chat({ exposure: 0.3, contrast: 0.2, "audio.cleanup": 0.5, start: 1.5 });
  await page.waitForSelector('[data-session-look] [data-byai="contrast"]', { timeout: 3000 });
  assert(Math.abs(Number(await slider(look, "Exposure").inputValue()) - 0.3) < 1e-6, `Exposure shows ${await slider(look, "Exposure").inputValue()}`);
  assert(Math.abs(Number(await slider(look, "Contrast").inputValue()) - 0.2) < 1e-6, `Contrast shows ${await slider(look, "Contrast").inputValue()}`);
  const marks = await page.locator("[data-byai]").evaluateAll((l) => [...new Set(l.map((e) => e.dataset.byai))].sort());
  assert(JSON.stringify(marks) === '["audio.cleanup","contrast","exposure","start"]', `AI marks: ${marks}`);
  assert(!(await page.locator("[data-byhand]").count()), "the chat's values got pins");
  const color = await look.locator('[data-byai="exposure"]').evaluate((e) => getComputedStyle(e).color);
  assert(notRed(color), `the AI mark is ${color}`);
  await look.screenshot({ path: join(SHOTS, `finishfile-ai-marks-${THEME}.png`) });
  return `marks on ${marks.join(", ")}; In shows ${await page.locator(".ftrim b").first().innerText()}`;
});

await check("3. the user's change is written to the file with its path set by hand; the chat's other values stay", async () => {
  await slide(slider(look, "Exposure"), 0.2);
  const f = await fileWhen((f) => hand(f).includes("exposure") && f.exposure < 0, "Exposure wasn't written as set by hand");
  assert(f.contrast === 0.2 && f.audio.cleanup === 0.5 && f.start === 1.5, `the chat's values changed: ${JSON.stringify([f.contrast, f.audio.cleanup, f.start])}`);
  assert(JSON.stringify(hand(f)) === '["exposure"]', `set_by_hand ${JSON.stringify(hand(f))}`);
  await look.locator('[data-byhand="exposure"]').waitFor({ timeout: 3000 });
  assert(!(await look.locator('[data-byai="exposure"]').count()), "Exposure still has the AI mark");
  return `Exposure ${f.exposure.toFixed(2)}, set_by_hand ${JSON.stringify(hand(f))}`;
});

let mine = 0;
await check("4. the chat's next write keeps the user's Exposure (put back and said) and changes the rest", async () => {
  mine = (await file()).exposure;
  const by = await chat({ exposure: 0.6, contrast: 0.4 });
  assert(by.kept.length === 1 && by.kept[0].field === "exposure", `kept: ${JSON.stringify(by)}`);
  const f = await file();
  assert(f.exposure === mine && f.contrast === 0.4, `file exposure ${f.exposure}, contrast ${f.contrast}`);
  await page.waitForSelector('[data-finish-kept="pic"] .kept', { timeout: 3000 });
  const note = (await look.locator('[data-finish-kept="pic"]').innerText()).trim();
  assert(/^Kept your Exposure at /.test(note) && !/Undo/.test(note), `the note says "${note}"`);
  assert(Math.abs(Number(await slider(look, "Exposure").inputValue()) - mine) < 1e-6, `Exposure shows ${await slider(look, "Exposure").inputValue()}`);
  assert(Math.abs(Number(await slider(look, "Contrast").inputValue()) - 0.4) < 1e-6, `Contrast shows ${await slider(look, "Contrast").inputValue()}`);
  assert(!(await mixer.locator("[data-finish-kept]").count()), "the Mixer shows the Look's note");
  await look.screenshot({ path: join(SHOTS, `finishfile-kept-${THEME}.png`) });
  return `"${note}"; Contrast took the chat's 0.4`;
});

await check("5. Back to the original on the AI's Contrast puts 0 back as the user's", async () => {
  await look.locator('[data-byai="contrast"]').click();
  await page.locator('[role="menuitem"]', { hasText: "Back to the original" }).click();
  const f = await fileWhen((f) => f.contrast === 0 && hand(f).includes("contrast"), "Contrast wasn't put back as the user's");
  await look.locator('[data-byhand="contrast"]').waitFor({ timeout: 3000 });
  return `contrast ${f.contrast}, set_by_hand ${JSON.stringify(hand(f))}`;
});

await check("6. the pin's Let the AI set this takes Exposure off the list and keeps its value; the chat can then change it", async () => {
  await look.locator('[data-byhand="exposure"]').click();
  await page.locator('[role="menuitem"]', { hasText: "Let the AI set this" }).click();
  let f = await fileWhen((f) => !hand(f).includes("exposure"), "Exposure is still listed");
  assert(f.exposure === mine, `the release changed Exposure to ${f.exposure}`);
  await chat({ exposure: 0.1 });
  f = await file();
  assert(f.exposure === 0.1, `the chat's 0.1 didn't land: ${f.exposure}`);
  await page.waitForFunction(() => Math.abs(Number(document.querySelector('[data-session-look] label.fsl input')?.value) - 0.1) < 1e-6, null, { timeout: 3000 });
  return `released at ${mine.toFixed(2)}, then the chat set 0.1`;
});

await check("7. Clear (Trim), Save as, Mute and a new layer are written, each set by hand", async () => {
  // The chat set In at 1.5 s (the player is there): Clear keeps the whole clip, as the user's.
  await layers.locator('.ftrim button', { hasText: /^Clear$/ }).click();
  await page.locator('select[aria-label="Format of the new version"]').first().selectOption("prores_hq");
  await mixer.locator(".fch-h button.tgb").click();
  await layers.locator("button", { hasText: "Add" }).first().click();
  await page.locator('[role="menuitem"]', { hasText: "A big line across the picture" }).click();
  const f = await fileWhen((f) => ["start", "format", "item.muted", "layers"].every((p) => hand(f).includes(p)) && f.layers.length === 1, "not all four were written as set by hand");
  assert(f.start === null && f.format === "prores_hq" && f.mute === true && f.layers[0].kind === "title", `start ${f.start}, format ${f.format}, mute ${f.mute}, layer ${f.layers[0]?.kind}`);
  for (const p of ["start", "format", "layers"]) await page.locator(`[data-byhand="${p}"]`).first().waitFor({ timeout: 3000 });
  await layers.screenshot({ path: join(SHOTS, `finishfile-layers-${THEME}.png`) });
  return `start ${f.start}, ${f.format}, muted, ${f.layers.length} layer; set_by_hand ${JSON.stringify(hand(f))}`;
});

await check("8. the chat's write over the user's layers and Save as is undone and said in each dock", async () => {
  const by = await chat({ format: "h264", layers: [] });
  const f = await file();
  assert(f.format === "prores_hq" && f.layers.length === 1, `format ${f.format}, layers ${f.layers.length}`);
  assert(by.kept.map((k) => k.field).sort().join() === "format,layers", `kept ${JSON.stringify(by.kept)}`);
  await page.waitForSelector('[data-finish-kept="layers"] .kept', { timeout: 3000 });
  return (await layers.locator('[data-finish-kept="layers"]').innerText()).trim().replace(/\s+/g, " ");
});

await check("9. a file the chat broke is said; the values stay; the next change writes a good file", async () => {
  const before = await slider(look, "Saturation").inputValue();
  await page.evaluate(() => window.__rwPreview.chatBreaksFinish());
  await page.waitForSelector("[data-finish-unreadable]", { timeout: 3000 });
  assert((await slider(look, "Contrast").inputValue()) === "0", "the values changed when the file broke");
  const color = await page.locator("[data-finish-unreadable]").first().evaluate((e) => getComputedStyle(e).color);
  assert(notRed(color), `the note is ${color}`);
  await look.screenshot({ path: join(SHOTS, `finishfile-unreadable-${THEME}.png`) });
  await slide(slider(look, "Saturation"), 0.7);
  const f = await fileWhen((f) => f && hand(f).includes("saturation"), `the next change didn't write a good file (${JSON.stringify((await page.evaluate(() => window.__rwPreview.finishCalls())).slice(-2))})`);
  assert(f.format === "prores_hq" && f.layers.length === 1 && f.contrast === 0, `the good file lost values: ${JSON.stringify([f.format, f.layers.length, f.contrast])}`);
  await page.waitForFunction(() => !document.querySelector("[data-finish-unreadable]"), null, { timeout: 3000 });
  return `Saturation ${before} -> ${f.saturation.toFixed(2)}, every other value kept`;
});

await check("10. playing the clip again reads the file back: the values, pins and marks come from it", async () => {
  const f0 = await file();
  await page.reload();
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await page.waitForFunction(() => window.__rwPreview.finishOpen() !== null, null, { timeout: 8000 });
  await page.waitForSelector('[data-session-look] [data-byhand="saturation"]', { timeout: 3000 });
  assert(Math.abs(Number(await slider(look, "Saturation").inputValue()) - f0.saturation) < 1e-6, "Saturation didn't come back");
  assert((await page.locator('select[aria-label="Format of the new version"]').first().inputValue()) === "prores_hq", "Save as didn't come back");
  await look.screenshot({ path: join(SHOTS, `finishfile-reread-${THEME}.png`) });
  return `${f0.set_by_hand.length} values set by hand shown with pins`;
});

await check("11. the chat's file with only what it set and no set_by_hand: the user's values and pins stay", async () => {
  const f0 = await file();
  const by = await page.evaluate(() => window.__rwPreview.chatWritesFinishRaw({ warmth: 0.3 }));
  const f = await file();
  assert(JSON.stringify(hand(f)) === JSON.stringify(hand(f0)), `the list changed: ${JSON.stringify(hand(f0))} -> ${JSON.stringify(hand(f))}`);
  assert(f.saturation === f0.saturation && f.format === "prores_hq" && f.layers.length === 1 && f.mute === true && f.contrast === f0.contrast && f.warmth === 0.3, `values: ${JSON.stringify([f.saturation, f.format, f.layers.length, f.mute, f.contrast, f.warmth])}`);
  assert(!by.released.length, `released: ${JSON.stringify(by.released)}`);
  await page.locator('[data-session-look] [data-byai="warmth"]').first().waitFor({ timeout: 3000 });
  assert(Math.abs(Number(await slider(look, "Saturation").inputValue()) - f0.saturation) < 1e-6, "the dock lost the user's Saturation");
  await page.locator('[data-session-look] [data-byhand="saturation"]').first().waitFor({ timeout: 3000 });
  return `${hand(f).length} pins kept; Warmth 0.3 is the chat's (AI mark)`;
});

await check("12. the chat removes the file while the clip plays: said in the dock, the values stay, the next change writes them all back", async () => {
  const f0 = await file();
  await page.evaluate(() => window.__rwPreview.chatRemovesFinish());
  await page.waitForSelector('[data-finish-unreadable="gone"]', { timeout: 3000 });
  const note = page.locator('[data-finish-unreadable="gone"]').first();
  const text = (await note.innerText()).trim();
  assert(/was removed/.test(text) && /values from before stay/.test(text), text);
  assert(notRed(await note.evaluate((e) => getComputedStyle(e).color)), "the note is red");
  assert((await file()) === null, "the file is still there");
  assert(Math.abs(Number(await slider(look, "Saturation").inputValue()) - f0.saturation) < 1e-6, "the values changed when the file went");
  await look.screenshot({ path: join(SHOTS, `finishfile-removed-${THEME}.png`) });
  await slide(slider(look, "Saturation"), 0.25);
  const f = await fileWhen((f) => f !== null, "the next change didn't write the file");
  assert(f.saturation !== f0.saturation && f.format === "prores_hq" && f.layers.length === 1 && f.contrast === f0.contrast && f.warmth === 0.3, `values lost: ${JSON.stringify([f.saturation, f.format, f.layers.length, f.contrast, f.warmth])}`);
  assert(hand(f0).every((p) => hand(f).includes(p)), `pins lost: ${JSON.stringify(hand(f0))} -> ${JSON.stringify(hand(f))}`);
  await page.waitForFunction(() => !document.querySelector("[data-finish-unreadable]"), null, { timeout: 3000 });
  return `${text.replace(/\s+/g, " ")} Then Saturation ${f.saturation.toFixed(2)} and every other value written`;
});

await check("13. the chat holds the file open: the dock says so plainly and saves the change once it's let go", async () => {
  const s0 = (await file()).saturation;
  await page.evaluate(() => window.__rwPreview.chatHoldsFinish(1500));
  await slide(slider(look, "Saturation"), 0.75);
  await page.waitForSelector(".fnote2", { timeout: 4000 });
  const said = (await page.locator(".fnote2").first().innerText()).trim();
  assert(/Another program has the file open/.test(said) && !/folder/.test(said), said);
  const f = await fileWhen((f) => f && f.saturation !== s0, "the change wasn't saved once the file was let go");
  await look.screenshot({ path: join(SHOTS, `finishfile-held-${THEME}.png`) });
  return `"${said.replace(/\s+/g, " ").slice(0, 70)}…", then Saturation ${f.saturation.toFixed(2)} saved`;
});

/** The chat removes the clip's file while the clip isn't open (the page on the film without it), then the clip plays again. */
async function removedWhileClosed(open, more = "") {
  await page.goto(URL0 + "?chats=1");
  await page.waitForFunction(() => !!window.__rwPreview, null, { timeout: 30000 });
  await page.evaluate(([c, p]) => window.__rwPreview.chatRemovesFinish(c, p), [open.clip, open.path]);
  assert((await page.evaluate(([c, p]) => window.__rwPreview.finishFile(c, p), [open.clip, open.path])) === null, "the file is still there");
  await page.goto(URL0 + "?clip=1&chats=1" + more);
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await page.waitForFunction(() => window.__rwPreview.finishOpen() !== null, null, { timeout: 8000 });
}

await check("15. the chat removes the file while the clip isn't open: the next play offers it back, Put back writes it, Leave removed isn't asked again", async () => {
  const f0 = await file();
  const open = await page.evaluate(() => window.__rwPreview.finishOpen());
  await removedWhileClosed(open);
  const offer = page.locator('[data-finish-removed="pic"]');
  await offer.waitFor({ timeout: 4000 });
  const text = (await offer.innerText()).replace(/\s+/g, " ").trim();
  assert(/The chat removed this clip's finish\. Put it back\? Put back Leave removed$/.test(text), text);
  // Each answer says what it does (the app's own tooltip, from the button's title).
  const tips = await offer.locator("button").evaluateAll((l) => l.map((b) => b.getAttribute("data-tip") ?? b.getAttribute("title") ?? ""));
  assert(tips.length === 2 && tips.every((t) => t.length > 20), `tooltips: ${JSON.stringify(tips)}`);
  assert(notRed(await offer.evaluate((e) => getComputedStyle(e).color)), "the offer is red");
  // Until then the docks show the clip as made, and nothing is written.
  assert(Math.abs(Number(await slider(look, "Saturation").inputValue())) < 1e-6, "the docks didn't open on the clip as made");
  assert((await file()) === null, "a file was written before Put back");
  await look.screenshot({ path: join(SHOTS, `finishfile-removed-closed-${THEME}.png`) });
  await offer.locator("button", { hasText: "Put back" }).click();
  const f = await fileWhen((f) => f !== null, "Put back didn't write the file");
  assert(f.saturation === f0.saturation && f.contrast === f0.contrast && f.warmth === f0.warmth && f.format === f0.format && f.layers.length === f0.layers.length, `values not put back: ${JSON.stringify([f.saturation, f.contrast, f.warmth, f.format, f.layers.length])}`);
  assert(JSON.stringify(hand(f)) === JSON.stringify(hand(f0)), `pins not put back: ${JSON.stringify(hand(f0))} -> ${JSON.stringify(hand(f))}`);
  await page.waitForFunction(() => !document.querySelector("[data-finish-removed]"), null, { timeout: 3000 });
  assert(Math.abs(Number(await slider(look, "Saturation").inputValue()) - f0.saturation) < 1e-6, "the docks don't show the values put back");
  await page.locator('[data-session-look] [data-byhand="saturation"]').first().waitFor({ timeout: 3000 });
  // Removed again; this time the user leaves it removed: not asked again on the next play.
  await removedWhileClosed(open);
  await offer.waitFor({ timeout: 4000 });
  await offer.locator("button", { hasText: "Leave removed" }).click();
  await page.waitForFunction(() => !document.querySelector("[data-finish-removed]"), null, { timeout: 3000 });
  await page.reload();
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await page.waitForFunction(() => window.__rwPreview.finishOpen() !== null, null, { timeout: 8000 });
  await page.waitForTimeout(800);
  assert((await page.locator("[data-finish-removed]").count()) === 0, "offered again after Leave removed");
  assert((await file()) === null, "Leave removed wrote a file");
  return `"${text}"; Put back wrote Saturation ${f.saturation.toFixed(2)} and ${hand(f).length} pins; Leave removed not asked again`;
});

await check("16. the question waits for the answer: the log footage the app sets as the clip opens and a slider the user tries don't take it away; Put back keeps what was set since", async () => {
  // The chat sets the clip again (the user's Contrast with it), then removes the file while the clip isn't open.
  await chat({ exposure: 0.3, contrast: 0.2, warmth: 0.25, "audio.cleanup": 0.5 }, ["contrast"]);
  const f0 = await fileWhen((f) => f !== null && f.contrast === 0.2, "the chat's write isn't in the file");
  const open = await page.evaluate(() => window.__rwPreview.finishOpen());
  // The clip plays again as log footage: the app sets Log footage by itself, and writes the file.
  await removedWhileClosed(open, "&camlog=1");
  const offer = page.locator('[data-finish-removed="pic"]');
  await offer.waitFor({ timeout: 4000 });
  const f1 = await fileWhen((f) => f !== null && f.log === "slog3_cine", "the app didn't write the clip's log footage");
  assert(f1.exposure === 0 && f1.contrast === 0, `the docks didn't open on the clip as made: ${JSON.stringify([f1.exposure, f1.contrast])}`);
  await page.waitForTimeout(700);
  assert(await offer.isVisible(), "the app's own write took the question away");
  // The user tries a slider before answering.
  await slide(slider(look, "Saturation"), 0.25);
  const f2 = await fileWhen((f) => f !== null && f.saturation !== 0, "the user's change wasn't written");
  await page.waitForTimeout(700);
  assert(await offer.isVisible(), "the user's change took the question away");
  // Still asked when the clip plays again.
  await page.reload();
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await offer.waitFor({ timeout: 8000 });
  assert(Math.abs(Number(await slider(look, "Saturation").inputValue()) - f2.saturation) < 1e-6, "the docks don't show what is in the file");
  await look.screenshot({ path: join(SHOTS, `finishfile-removed-waits-${THEME}.png`) });
  await offer.locator("button", { hasText: "Put back" }).click();
  const f = await fileWhen((f) => f !== null && f.contrast === f0.contrast, "Put back didn't write the removed values");
  assert(f.exposure === f0.exposure && f.warmth === f0.warmth && f.audio.cleanup === f0.audio.cleanup, `removed values lost: ${JSON.stringify([f.exposure, f.warmth, f.audio.cleanup])}`);
  assert(f.saturation === f2.saturation && f.log === "slog3_cine", `what was set since didn't stay: ${JSON.stringify([f.saturation, f.log])}`);
  assert(hand(f).includes("contrast") && hand(f).includes("saturation"), `pins: ${JSON.stringify(hand(f))}`);
  await page.waitForFunction(() => !document.querySelector("[data-finish-removed]"), null, { timeout: 3000 });
  assert(Math.abs(Number(await slider(look, "Contrast").inputValue()) - f0.contrast) < 1e-6 && Math.abs(Number(await slider(look, "Saturation").inputValue()) - f2.saturation) < 1e-6, "the docks don't show the values put back");
  // Answered: not asked again.
  await page.reload();
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await page.waitForFunction(() => window.__rwPreview.finishOpen() !== null, null, { timeout: 8000 });
  await page.waitForTimeout(800);
  assert((await page.locator("[data-finish-removed]").count()) === 0, "asked again after Put back");
  return `still asked after Log footage ${f1.log} and Saturation ${f2.saturation.toFixed(2)} were written; Put back wrote Contrast ${f.contrast} with them, pins ${JSON.stringify(hand(f))}`;
});

await check("14. log footage the app converted from its camera file has no AI mark", async () => {
  const p2 = await context.newPage();
  p2.on("pageerror", (e) => errors.push(String(e)));
  await p2.goto(URL0 + "?clip=1&chats=1&camlog=1");
  await fileOnly(p2);
  await p2.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await p2.waitForFunction(() => document.querySelector('select[aria-label="Flat (log) footage"]')?.value === "slog3_cine", null, { timeout: 8000 });
  await p2.waitForTimeout(500);
  const marks = await p2.locator('[data-byai="log"]').count();
  assert(marks === 0, `Log footage shows ${marks} AI mark(s)`);
  await p2.close();
  return "Log footage slog3_cine from the camera file, no AI mark";
});

console.log(`errors: ${errors.length ? errors.join(" | ") : "none"}`);
await browser.close();
if (failed || errors.length) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
