// Headless checks for values set by hand (ARCHITECTURE D17, state/byhand.ts): the film's chat sets
// every setting, and a value the user changes stays theirs. A change in Look, Mixer, Fix or the
// Edit inspector lists its path in the item's effects.set_by_hand in the saved timeline; Undo takes
// it back off; a pin shows on the control, and its "Let the AI set this" takes the path off and
// keeps the value; a chat write to a field that isn't pinned shows at once; the app's kept-value
// event shows one quiet line; Back in Auto counts and releases the paths. Driven through the
// browser preview with real clicks, then read from the timeline JSON the preview's mock of the
// engine holds (preview/timeline.ts, through window.__rwPreview). Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/pins.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as tests/edit.e2e.mjs, and
// RW_THEME=dark for the dark theme.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const THEME = process.env.RW_THEME === "dark" ? "dark" : "light";
mkdirSync(SHOTS, { recursive: true });

let failed = 0;
let passed = 0;
async function check(name, fn) {
  try {
    const note = await fn();
    passed++;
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
const errors = [];
// The Edit band 380 px tall and the row 246 px, as a user set them: the heights these checks were written
// for (a whole V1 and A1 under V2, the Look and Mixer controls on screen). First run gives the picture 45%
// of the window and folds the row when both don't fit (tests/layout.e2e.mjs); the window is tall enough
// for these heights to stay over a picture of 30%.
async function openPage(query = "") {
  const page = await browser.newPage({ viewport: { width: 1700, height: 1300 } });
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.addInitScript((theme) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, rowOpened: true, panes: { studio: { edit: 380, row: 246 } }, open: { auto: ["director", "edit"], manual: ["edit", "look", "mixer"] } }));
  }, THEME);
  await page.goto(URL0 + query);
  return page;
}
const page = await openPage();
await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });

/* ------------------------------------------------------------ helpers */

const disk = () => page.evaluate(() => window.__rwPreview.timeline());
const rev = () => page.evaluate(() => window.__rwPreview.timelineRevision());
const saves = () => page.evaluate(() => window.__rwPreview.timelineSaves().length);
async function saved(before) {
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, before, { timeout: 5000 });
  await page.waitForTimeout(150);
  return disk();
}
const find = (tl, id) => {
  for (const t of tl.tracks) {
    const it = t.items.find((i) => i.id === id);
    if (it) return it;
  }
  return null;
};
const hand = (tl, id) => find(tl, id)?.effects?.set_by_hand ?? [];
const look = page.locator("[data-session-look]");
const mixer = page.locator("[data-session-mixer]");
const ins = page.locator(".edins");
async function box(loc) {
  const b = await loc.first().boundingBox();
  assert(b, `${loc} is not on screen`);
  return b;
}
async function select(id, alone = false) {
  const b = await box(page.locator(`[data-item="${id}"]`));
  // Alt-click: this half of a linked clip alone (the inspector shows one item).
  if (alone) await page.keyboard.down("Alt");
  await page.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
  if (alone) await page.keyboard.up("Alt");
}
/** A real click on a slider's track, at a fraction of its width. */
async function slide(loc, frac) {
  await loc.scrollIntoViewIfNeeded();
  const b = await box(loc);
  await page.mouse.click(b.x + 8 + (b.width - 16) * frac, b.y + b.height / 2);
}
const slider = (dock, label) => dock.locator("label.fsl", { hasText: label }).first();
/** The element under the centre of a locator's box is the locator's element (or inside it). */
async function topmost(loc) {
  const b = await box(loc);
  return loc.first().evaluate((el, p) => {
    const hit = document.elementFromPoint(p.x, p.y);
    return !!hit && (hit === el || el.contains(hit));
  }, { x: b.x + b.width / 2, y: b.y + b.height / 2 });
}
async function pinShown(dock, path) {
  const pin = dock.locator(`[data-byhand="${path}"]`);
  if (!(await pin.count())) return false;
  await pin.first().scrollIntoViewIfNeeded();
  return (await pin.first().isVisible()) && (await topmost(pin));
}
const undo = async () => {
  await page.locator(".edtl").focus();
  await page.keyboard.press("Control+z");
};

/* ------------------------------------------------------------ the checks */

const start = await disk();
await page.locator(".edhb button", { hasText: "Preview" }).click();
await page.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4")), null, { timeout: 8000 });
await select("clip-2");
await page.waitForFunction(() => !document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled, null, { timeout: 5000 });

await check("1. a change in Look, Fix and Mixer lists its path in the saved timeline, on the clip it changed", async () => {
  assert(!(await look.locator("[data-byhand]").count()), "a pin shows before anything was set by hand");
  let r0 = await rev();
  await slide(slider(look, "Exposure").locator("input"), 0.75);
  let tl = await saved(r0);
  const exp = find(tl, "clip-2").effects.exposure;
  assert(exp > 0.3, `clip-2's exposure is ${exp}`);
  assert(JSON.stringify(hand(tl, "clip-2")) === '["exposure"]', `clip-2 lists ${JSON.stringify(hand(tl, "clip-2"))}`);
  assert(!hand(tl, "sound-2").length, `sound-2 lists ${JSON.stringify(hand(tl, "sound-2"))} after a picture change`);

  await look.locator('[data-group="fix"] > summary').click();
  r0 = await rev();
  await slide(look.locator('[data-group="fix"] label.fsl', { hasText: "Stabilize" }).locator("input"), 0.5);
  tl = await saved(r0);
  assert(JSON.stringify(hand(tl, "clip-2")) === '["exposure","motion.stabilize"]', `after Stabilize clip-2 lists ${JSON.stringify(hand(tl, "clip-2"))}`);

  r0 = await rev();
  await slide(slider(mixer, "Clean up").locator("input"), 1);
  tl = await saved(r0);
  assert(find(tl, "sound-2").effects.audio?.cleanup === 1, `sound-2's cleanup is ${find(tl, "sound-2").effects.audio?.cleanup}`);
  assert(JSON.stringify(hand(tl, "sound-2")) === '["audio.cleanup"]', `sound-2 lists ${JSON.stringify(hand(tl, "sound-2"))}`);

  r0 = await rev();
  await mixer.locator(".fch-h button.tgb").click();
  tl = await saved(r0);
  assert(find(tl, "sound-2").muted === true, "sound-2 is not muted");
  assert(JSON.stringify(hand(tl, "sound-2")) === '["audio.cleanup","item.muted"]', `after Mute sound-2 lists ${JSON.stringify(hand(tl, "sound-2"))}`);
  for (const id of ["clip-1", "clip-3", "sound-1", "sound-3", "title-1"]) assert(!hand(tl, id).length, `${id} lists ${JSON.stringify(hand(tl, id))}`);
  return `clip-2 ${JSON.stringify(hand(tl, "clip-2"))}, sound-2 ${JSON.stringify(hand(tl, "sound-2"))}, nothing else`;
});

await check("2. a pin shows on each control set by hand, and only there", async () => {
  const want = [
    [look, "exposure"],
    [look, "motion.stabilize"],
    [mixer, "audio.cleanup"],
    [mixer, "item.muted"],
  ];
  for (const [dock, path] of want) assert(await pinShown(dock, path), `no pin on ${path} (or something covers it)`);
  const all = await page.locator("[data-byhand]").evaluateAll((els) => els.map((e) => e.getAttribute("data-byhand")));
  assert(all.length === 4, `pins on ${JSON.stringify(all)}`);
  const ro = (await page.locator(".ro").first().innerText()).replace(/\s+/g, " ");
  assert(ro.includes("4 set by you") && ro.includes("4 values in the edit"), `Manual's readout says "${ro}"`);
  const tip = await look.locator('[data-byhand="exposure"]').getAttribute("aria-label");
  assert(tip === "Exposure is set by you", `the pin says "${tip}"`);
  // The pin sits inside the slider's label: the label still belongs to the slider.
  const ctl = await slider(look, "Exposure").evaluate((l) => l.control?.type);
  assert(ctl === "range", `the Exposure label's control is ${ctl}`);
  await look.locator('[data-group="fix"]').scrollIntoViewIfNeeded();
  await page.screenshot({ path: join(SHOTS, `pins-docks-${THEME}.png`) });
  return `${all.join(", ")}; readout "${ro}"`;
});

await check("3. Undo takes the path back off with the change; the pin goes", async () => {
  const r0 = await rev();
  await undo();
  const tl = await saved(r0);
  assert(find(tl, "sound-2").muted === false, "Undo did not unmute sound-2");
  assert(JSON.stringify(hand(tl, "sound-2")) === '["audio.cleanup"]', `after Undo sound-2 lists ${JSON.stringify(hand(tl, "sound-2"))}`);
  await page.waitForFunction(() => !document.querySelector('[data-session-mixer] [data-byhand="item.muted"]'), null, { timeout: 3000 });
  assert(await pinShown(mixer, "audio.cleanup"), "the Clean up pin went too");
  return `sound-2 ${JSON.stringify(hand(tl, "sound-2"))}, the Mute pin gone`;
});

await check("4. a chat write to a field that isn't pinned shows at once", async () => {
  const t0 = Date.now();
  await page.evaluate(() => window.__rwPreview.chatWrites("clip-2", "contrast", 0.3));
  await page.waitForFunction(() => [...document.querySelectorAll("[data-session-look] label.fsl")].some((l) => l.textContent.includes("Contrast") && l.textContent.includes("+30")), null, { timeout: 3000 });
  const ms = Date.now() - t0;
  const tl = await disk();
  assert(find(tl, "clip-2").effects.contrast === 0.3, "the chat's contrast is not in the file");
  assert(!(await look.locator('[data-byhand="contrast"]').count()), "the chat's value got a pin");
  assert(JSON.stringify(hand(tl, "clip-2")) === '["exposure","motion.stabilize"]', `clip-2 lists ${JSON.stringify(hand(tl, "clip-2"))} after the chat's write`);
  // The next change by hand writes over the clip as it is now: the chat's contrast stays.
  const r0 = await rev();
  await slide(slider(look, "Warmth").locator("input"), 0.25);
  const tl2 = await saved(r0);
  assert(find(tl2, "clip-2").effects.contrast === 0.3, `a change by hand undid the chat's contrast: ${find(tl2, "clip-2").effects.contrast}`);
  assert(JSON.stringify(hand(tl2, "clip-2")) === '["exposure","motion.stabilize","warmth"]', `after Warmth clip-2 lists ${JSON.stringify(hand(tl2, "clip-2"))}`);
  return `Contrast +30 shown ${ms} ms after the write, no pin; a later Warmth change kept it`;
});

await check("5. the pin's \"Let the AI set this\" takes the path off and keeps the value; Undo puts it back", async () => {
  const before = await disk();
  const exp = find(before, "clip-2").effects.exposure;
  const pin = look.locator('[data-byhand="exposure"]');
  await pin.scrollIntoViewIfNeeded();
  await pin.click();
  const item = page.locator('[role="menuitem"]', { hasText: "Let the AI set this" });
  await item.waitFor({ timeout: 2000 });
  const head = await page.locator(".ovl, [role=menu]").first().innerText().catch(() => "");
  await page.screenshot({ path: join(SHOTS, `pins-menu-${THEME}.png`) });
  const r0 = await rev();
  const n0 = await saves();
  await item.click();
  const tl = await saved(r0);
  assert((await saves()) - n0 === 1, `${(await saves()) - n0} saves for one release`);
  assert(find(tl, "clip-2").effects.exposure === exp, `the exposure changed from ${exp} to ${find(tl, "clip-2").effects.exposure}`);
  assert(JSON.stringify(hand(tl, "clip-2")) === '["motion.stabilize","warmth"]', `after the release clip-2 lists ${JSON.stringify(hand(tl, "clip-2"))}`);
  await page.waitForFunction(() => !document.querySelector('[data-session-look] [data-byhand="exposure"]'), null, { timeout: 3000 });
  const shown = await slider(look, "Exposure").locator(".fsl-v").innerText();
  const r1 = await rev();
  await undo();
  const tl2 = await saved(r1);
  assert(hand(tl2, "clip-2").includes("exposure"), `Undo did not put the path back: ${JSON.stringify(hand(tl2, "clip-2"))}`);
  await page.waitForSelector('[data-session-look] [data-byhand="exposure"]', { timeout: 3000 });
  return `menu "${head.replace(/\s+/g, " ").trim()}"; exposure kept at ${exp} (shown ${shown.trim()}); Undo put the pin back`;
});

await check("6. the app's kept-value event shows one quiet line in the dock it's about", async () => {
  await page.evaluate(() => window.__rwPreview.keptByHand([{ item: "sound-2", field: "audio.cleanup", value: 1 }]));
  const note = mixer.locator(".kept");
  await note.waitFor({ timeout: 3000 });
  const text = (await note.innerText()).trim();
  assert(text === "Kept your Clean up at 100%", `the Mixer says "${text}"`);
  // The Mixer is scrolled down to its voice tools: the note stays in sight at the dock's top.
  const scrolled = await mixer.evaluate((el) => el.scrollTop);
  assert(scrolled > 0 && (await topmost(note)), `the note is out of sight (the dock is scrolled ${scrolled} px)`);
  const style = await note.evaluate((el) => {
    const s = getComputedStyle(el);
    const faint = getComputedStyle(document.querySelector(".rw") ?? document.body).getPropertyValue("--faint").trim();
    const probe = document.createElement("i");
    probe.style.color = faint;
    document.body.append(probe);
    const want = getComputedStyle(probe).color;
    probe.remove();
    const dock = getComputedStyle(el.closest(".dock")).backgroundColor;
    return { color: s.color, want, bg: s.backgroundColor, dock, border: s.borderTopWidth, shadow: s.boxShadow, card: !!el.closest(".ednote, .card, .relq") };
  });
  assert(style.color === style.want, `the note's colour is ${style.color}, not the faint ${style.want}`);
  // No box: nothing but the dock's own background behind it, no border, no shadow, not in a card.
  assert((style.bg === "rgba(0, 0, 0, 0)" || style.bg === style.dock) && style.border === "0px" && style.shadow === "none" && !style.card, `the note is boxed: ${JSON.stringify(style)}`);
  assert(!(await look.locator(".kept").count()), "the Look dock shows the sound's note too");
  await mixer.screenshot({ path: join(SHOTS, `pins-kept-mixer-${THEME}.png`) });
  // Two kept values, one on a title's own field: the Edit inspector says it, in the same quiet way.
  await page.evaluate(() => window.__rwPreview.keptByHand([{ item: "title-1", field: "item.text", value: "Shelf Reset Basics" }, { item: "clip-2", field: "exposure", value: 0.5 }]));
  await page.waitForFunction(() => document.querySelector(".edins .kept")?.textContent?.includes("Kept your Text"), null, { timeout: 3000 });
  const insText = (await ins.locator(".kept").innerText()).trim();
  const lookText = (await look.locator(".kept").innerText()).trim();
  assert(insText === "Kept your Text at “Shelf Reset Basics”", `the inspector says "${insText}"`);
  assert(lookText === "Kept your Exposure at +0.50 EV", `the Look dock says "${lookText}"`);
  assert(!(await mixer.locator(".kept").count()), "the Mixer still shows the older note");
  return `"${text}" (faint, no box); then "${insText}" and "${lookText}"`;
});

await check("6b. items set by hand that a chat write took away get one quiet line in the Edit dock, and none in Look or Mixer", async () => {
  // A clip and its sound count once (the engine joins them); two clips and a title here.
  await page.evaluate(() =>
    window.__rwPreview.goneByHand([
      { item: "clip-2", kind: "clip", fields: ["exposure", "gain_db"] },
      { item: "clip-3", kind: "clip", fields: ["audio.cleanup"] },
      { item: "title-1", kind: "title", fields: ["item.text"] },
    ]),
  );
  await page.waitForFunction(() => document.querySelector(".edins .kept")?.textContent?.includes("The chat removed or replaced"), null, { timeout: 3000 });
  const text = (await ins.locator(".kept").innerText()).trim();
  assert(text === "The chat removed or replaced 2 clips and a title you'd adjusted by hand. Edit > Undo takes back its change.", `the inspector says "${text}"`);
  assert(!(await look.locator(".kept").count()) && !(await mixer.locator(".kept").count()), "the Look or the Mixer shows it too");
  // One item: "a clip".
  await page.evaluate(() => window.__rwPreview.goneByHand([{ item: "clip-2", kind: "clip", fields: ["exposure"] }]));
  await page.waitForFunction(() => document.querySelector(".edins .kept")?.textContent?.includes("replaced a clip you"), null, { timeout: 3000 });
  const one = (await ins.locator(".kept").innerText()).trim();
  assert(one === "The chat removed or replaced a clip you'd adjusted by hand. Edit > Undo takes back its change.", `one item: "${one}"`);
  await ins.screenshot({ path: join(SHOTS, `pins-replaced-${THEME}.png`) });
  return `"${text}"; then "${one}"`;
});

await check("6c. a value the app couldn't put back says why in its dock; values the chat took over say so in theirs, quietly", async () => {
  // The engine's reasons name clips as the docks do; a speed and the end it trimmed share one.
  const why = "On track V1, B.mov at 00:00:04:00 overlaps A.mov at 00:00:00:00 by 2.00 s; items on a track only overlap inside a transition.";
  const why2 = "On track V1, C.mov at 00:00:09:00 overlaps B.mov at 00:00:04:00 by 1.00 s; items on a track only overlap inside a transition.";
  await page.evaluate(([why, why2]) =>
    window.__rwPreview.byHand({
      kept: [{ item: "clip-2", field: "warmth", value: 0.1 }],
      not_kept: [
        { item: "clip-2", field: "item.speed", value: 0.5, why },
        { item: "clip-2", field: "item.out", value: 2, why },
        { item: "clip-3", field: "item.speed", value: 2, why: why2 },
      ],
      released: [
        { item: "sound-2", field: "audio.cleanup", value: 1, changed: true },
        { item: "sound-2", field: "audio.compress", value: 0.5, changed: false },
        { item: "clip-2", field: "exposure", value: 0.2, changed: true },
      ],
    }), [why, why2]);
  await page.waitForFunction(() => document.querySelector(".edins .kept")?.textContent?.includes("Couldn't put back"), null, { timeout: 3000 });
  const texts = async (dock) => (await dock.locator(".kept").allInnerTexts()).map((t) => t.trim());
  const [insT, mixT, lookT] = [await texts(ins), await texts(mixer), await texts(look)];
  // Every reason, each with its values.
  const insWant = `Couldn't put back your Speed at 50% and End in the source at 2 s: ${why} Couldn't put back your Speed at 200%: ${why2} Edit > Undo takes back the chat's change.`;
  assert(JSON.stringify(insT) === JSON.stringify([insWant]), `the inspector says ${JSON.stringify(insT)}`);
  // "(was …)" only for a value the write changed.
  assert(JSON.stringify(mixT) === JSON.stringify(["The chat took over your Clean up (was 100%) and Compress. Edit > Undo takes back its change."]), `the Mixer says ${JSON.stringify(mixT)}`);
  assert(lookT.length === 2 && lookT[0] === "Kept your Warmth at +10" && lookT[1] === "The chat took over your Exposure (was +0.20 EV). Edit > Undo takes back its change.", `the Look dock says ${JSON.stringify(lookT)}`);
  // Each the same quiet line as a kept value: the faint text colour, no box, no red.
  const styles = await page.locator(".kept").evaluateAll((els) => {
    const probe = document.createElement("i");
    probe.style.color = getComputedStyle(document.querySelector(".rw") ?? document.body).getPropertyValue("--faint").trim();
    document.body.append(probe);
    const want = getComputedStyle(probe).color;
    probe.remove();
    return els.map((el) => {
      const s = getComputedStyle(el);
      return { ok: s.color === want && s.borderTopWidth === "0px" && s.boxShadow === "none", color: s.color, want };
    });
  });
  assert(styles.length === 4 && styles.every((x) => x.ok), `not the quiet line: ${JSON.stringify(styles)}`);
  // Both of the Look dock's lines in sight, neither drawn over the other, with the dock scrolled.
  await look.evaluate((el) => (el.scrollTop = el.scrollHeight));
  await page.waitForTimeout(100);
  const seen = [await topmost(look.locator(".kept").nth(0)), await topmost(look.locator(".kept").nth(1))];
  assert(seen.every(Boolean), `the Look dock's lines in sight: ${seen}`);
  // Read in full in a narrow dock: nothing cut off.
  const cut = await page.locator(".kept span").evaluateAll((els) => els.filter((e) => e.scrollWidth > e.clientWidth + 1 || e.scrollHeight > e.clientHeight + 1).map((e) => e.textContent));
  assert(!cut.length, `cut off: ${JSON.stringify(cut)}`);
  await ins.screenshot({ path: join(SHOTS, `pins-notkept-${THEME}.png`) });
  await look.screenshot({ path: join(SHOTS, `pins-released-look-${THEME}.png`) });
  return `inspector: "${insT[0]}"; Mixer: "${mixT[0]}"; Look: ${JSON.stringify(lookT)}`;
});

await check("7. a change in the Edit inspector lists the item's field; its pin lets the AI set it again", async () => {
  await select("title-1");
  const text = ins.locator("label.edf", { hasText: "Text" }).locator("input");
  await text.waitFor({ timeout: 3000 });
  let r0 = await rev();
  await text.fill("Shelf reset, step by step");
  await text.press("Enter");
  let tl = await saved(r0);
  assert(find(tl, "title-1").text === "Shelf reset, step by step", "the title's text was not saved");
  assert(JSON.stringify(hand(tl, "title-1")) === '["item.text"]', `title-1 lists ${JSON.stringify(hand(tl, "title-1"))}`);
  assert(await pinShown(ins, "item.text"), "no pin on the inspector's Text");
  await ins.screenshot({ path: join(SHOTS, `pins-inspector-${THEME}.png`) });

  await select("clip-2", true);
  const speed = ins.locator("label.edf", { hasText: "Speed" }).locator("select");
  await speed.waitFor({ timeout: 3000 }).catch(async (e) => {
    await page.screenshot({ path: join(SHOTS, `pins-fail7-${THEME}.png`) });
    throw new Error(`${e.message.split("\n")[0]}; the inspector says "${(await ins.innerText()).replace(/\s+/g, " ")}"`);
  });
  r0 = await rev();
  const out0 = find(tl, "clip-2").out;
  await speed.selectOption("0.5");
  tl = await saved(r0);
  assert(find(tl, "clip-2").speed === 0.5 && find(tl, "sound-2").speed === 0.5, "the speed did not reach both halves");
  assert(hand(tl, "clip-2").includes("item.speed") && hand(tl, "sound-2").includes("item.speed"), `speed lists: clip-2 ${JSON.stringify(hand(tl, "clip-2"))}, sound-2 ${JSON.stringify(hand(tl, "sound-2"))}`);
  // At half speed clip-2 would run into clip-3, so its end was trimmed: the end is the user's too,
  // listed with the speed, so a chat write can't take one back without the other.
  const out1 = find(tl, "clip-2").out;
  assert(out1 < out0, `clip-2's end wasn't trimmed (${out0} -> ${out1}); the check needs a clip right after it`);
  assert(hand(tl, "clip-2").includes("item.out") && hand(tl, "sound-2").includes("item.out"), `the trimmed end isn't listed: clip-2 ${JSON.stringify(hand(tl, "clip-2"))}, sound-2 ${JSON.stringify(hand(tl, "sound-2"))}`);
  assert(await pinShown(ins, "item.speed"), "no pin on the inspector's Speed");

  await ins.locator('[data-byhand="item.speed"]').click();
  r0 = await rev();
  await page.locator('[role="menuitem"]', { hasText: "Let the AI set this" }).click();
  tl = await saved(r0);
  assert(find(tl, "clip-2").speed === 0.5, "releasing the speed changed it");
  assert(!hand(tl, "clip-2").includes("item.speed") && !hand(tl, "sound-2").includes("item.speed"), `after the release: clip-2 ${JSON.stringify(hand(tl, "clip-2"))}, sound-2 ${JSON.stringify(hand(tl, "sound-2"))}`);
  // The kept notes went once the edit changed again.
  const notes = await page.locator(".kept").count();
  assert(!notes, `${notes} kept notes still show after the edit changed`);
  return `title-1 ["item.text"]; Speed on both halves, released from both, kept at 50%; the kept notes gone`;
});

await check("8. Back in Auto counts the values set by hand; Let Auto choose takes every path off in one save, values kept", async () => {
  const before = await disk();
  const count = before.tracks.flatMap((t) => t.items).reduce((n, it) => n + (it.effects?.set_by_hand?.length ?? 0), 0);
  await page.locator('[role="radio"]', { hasText: "AUTO" }).click();
  const q = page.locator(".relq");
  await q.waitFor({ timeout: 3000 });
  const words = (await q.innerText()).replace(/\s+/g, " ").trim();
  assert(words.includes(`Keep the ${count} settings you set by hand`), `the dialog says "${words}" for ${count} paths`);
  await page.screenshot({ path: join(SHOTS, `pins-auto-${THEME}.png`) });
  // "Keep them": nothing is saved, every path stays.
  const k0 = await saves();
  await q.locator("button", { hasText: "Keep them" }).click();
  await q.waitFor({ state: "detached", timeout: 3000 });
  await page.waitForTimeout(400);
  assert((await saves()) === k0, "Keep them saved the edit");
  assert(JSON.stringify(await disk()) === JSON.stringify(before), "Keep them changed the edit");
  await page.locator('[role="radio"]', { hasText: "MANUAL" }).click();
  await page.locator('[role="radio"]', { hasText: "AUTO" }).click();
  await q.waitFor({ timeout: 3000 });
  const r0 = await rev();
  const n0 = await saves();
  await q.locator("button", { hasText: "Let Auto choose" }).click();
  const tl = await saved(r0);
  assert((await saves()) - n0 === 1, `${(await saves()) - n0} saves to release everything`);
  const left = tl.tracks.flatMap((t) => t.items).filter((it) => it.effects?.set_by_hand);
  assert(!left.length, `still listed: ${left.map((i) => i.id).join(", ")}`);
  // The values as they were: only the lists went (a title had no effects until its list).
  const strip = (t) =>
    JSON.stringify(t, function (k, v) {
      if (k === "set_by_hand") return undefined;
      if (k === "effects" && this.kind !== "clip" && v && Object.keys(v).every((x) => x === "set_by_hand")) return undefined;
      return v;
    });
  assert(strip(tl) === strip(before), "releasing changed a value");
  assert(!("effects" in find(tl, "title-1")), `title-1 keeps effects ${JSON.stringify(find(tl, "title-1").effects)}`);
  await page.locator('[role="radio"]', { hasText: "MANUAL" }).click();
  await page.waitForTimeout(300);
  assert(!(await page.locator("[data-byhand]").count()), "a pin still shows after Let Auto choose");
  return `"${words.slice(0, 70)}…" (${count}); Keep them left all ${count}; Let Auto choose: one save, no paths left, every value as it was`;
});

/* ------------------------------------------------------------ Finish: a clip, not the edit */

const fp = await openPage("?chats=1&clip=1");
const flook = fp.locator("[data-session-look]");
const fmix = fp.locator("[data-session-mixer]");
// The engine's answers this check needs: the clip's camera file says S-Log3 (the preview's clip has
// none), and Save's request is kept, not run.
await fp.waitForFunction(() => window.__rwPreview && window.__TAURI_INTERNALS__?.invoke, null, { timeout: 30000 });
await fp.evaluate(() => {
  const t = window.__TAURI_INTERNALS__;
  const inv = t.invoke;
  window.__sent = [];
  t.invoke = (cmd, args, o) =>
    cmd === "harness_media" && args?.file === "out/reelwright-launch-16x9.mp4"
      ? Promise.resolve({ path: "/preview-clip.mp4", modified_ms: 1, log: "slog3" })
      : cmd === "harness_finish"
        ? (window.__sent.push(args), Promise.reject({ title: "Not saved in this check" }))
        : inv(cmd, args, o);
});
const logSel = flook.locator('select[aria-label="Flat (log) footage"]');
await check("9. in Finish, log footage the app recognised from the camera file is not set by hand; picking it by hand is", async () => {
  // 0.9.2: the film has an edit, so the panels wait on the edit's clip until the user picks; Finish is "Change only <file>".
  await fp.locator("[data-session-look] [data-file-only]").click({ timeout: 30000 });
  await fp.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fp.waitForFunction(() => document.querySelector('[data-session-look] select[aria-label="Flat (log) footage"]')?.value === "slog3", null, { timeout: 5000 });
  const before = await fp.evaluate(() => [...document.querySelectorAll("[data-byhand]")].map((e) => e.getAttribute("data-byhand")));
  assert(!before.length, `pins on a clip just opened: ${JSON.stringify(before)}`);
  await logSel.selectOption("slog3_cine");
  await fp.waitForSelector('[data-session-look] [data-byhand="log"]', { timeout: 3000 });
  return `the app set S-Log3 with no pin; picking S-Log3.Cine pins Log footage`;
});
await check("10. in Finish, a change pins its control, the release keeps the value, and Save sends the list", async () => {
  const ex = flook.locator("label.fsl", { hasText: "Exposure" }).locator("input");
  const b = await ex.boundingBox();
  await fp.mouse.click(b.x + 8 + (b.width - 16) * 0.8, b.y + b.height / 2);
  await fp.waitForSelector('[data-session-look] [data-byhand="exposure"]', { timeout: 3000 });
  await flook.screenshot({ path: join(SHOTS, `pins-finish-look-${THEME}.png`) });
  const cl = fmix.locator("label.fsl", { hasText: "Clean up" }).locator("input");
  await cl.scrollIntoViewIfNeeded();
  const c = await cl.boundingBox();
  await fp.mouse.click(c.x + 8 + (c.width - 16) * 0.5, c.y + c.height / 2);
  await fp.waitForSelector('[data-session-mixer] [data-byhand="audio.cleanup"]', { timeout: 3000 });
  const value = await ex.inputValue();
  await flook.locator('[data-byhand="exposure"]').click();
  await fp.locator('[role="menuitem"]', { hasText: "Let the AI set this" }).click();
  await fp.waitForFunction(() => !document.querySelector('[data-session-look] [data-byhand="exposure"]'), null, { timeout: 3000 });
  assert((await ex.inputValue()) === value, `the release changed the exposure from ${value} to ${await ex.inputValue()}`);
  // What Save sends to the engine (the file keeps it once rw_studio::finish::Edits has the field).
  await fp.locator("[data-session-look] .fsave").click();
  await fp.waitForFunction(() => window.__sent.length, null, { timeout: 3000 });
  const sent = await fp.evaluate(() => window.__sent[0].edits);
  assert(JSON.stringify(sent.set_by_hand) === '["audio.cleanup","log"]', `Save sends set_by_hand ${JSON.stringify(sent.set_by_hand)}`);
  assert(sent.exposure === Number(value) && sent.log === "slog3_cine", `Save sends exposure ${sent.exposure}, log ${sent.log}`);
  return `Exposure pinned then released at ${value}; Save sends ${JSON.stringify(sent.set_by_hand)}`;
});

await check("11. a clip on a file the chat made names its original; Use the original puts it and its sound back, set by hand; Undo brings the chat's file back", async () => {
  const MADE = "out/03-shelves-reset-edit.mp4";
  const FROM = "out/clips/03-shelves-reset.mp4";
  const WHAT = "Removed the hum at 50 Hz with a notch filter";
  const r0 = await rev();
  await page.evaluate(([m, f, w]) => window.__rwPreview.chatMakes("clip-3", m, f, w), [MADE, FROM, WHAT]);
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, r0, { timeout: 3000 });
  await page.waitForTimeout(300);
  await select("clip-3", true);
  const line = ins.locator(".edmade");
  await line.waitFor({ timeout: 3000 });
  const text = (await line.locator(".ell").innerText()).trim();
  assert(text === `Made by the chat from 03-shelves-reset.mp4: ${WHAT}`, `the inspector says "${text}"`);
  await ins.screenshot({ path: join(SHOTS, `made-by-chat-${THEME}.png`) });
  const r1 = await rev();
  await line.locator("button", { hasText: "Use the original" }).click();
  let tl = await saved(r1);
  const src = (t) => `clip-3 ${find(t, "clip-3").source}, sound-3 ${find(t, "sound-3").source}`;
  assert(find(tl, "clip-3").source === FROM && find(tl, "sound-3").source === FROM, `after Use the original: ${src(tl)}`);
  assert(hand(tl, "clip-3").includes("item.source") && hand(tl, "sound-3").includes("item.source"), `set by hand: clip-3 ${JSON.stringify(hand(tl, "clip-3"))}, sound-3 ${JSON.stringify(hand(tl, "sound-3"))}`);
  await page.waitForFunction(() => !document.querySelector(".edins .edmade"), null, { timeout: 3000 });
  assert(await pinShown(ins, "item.source"), "no pin on the clip's file");
  const r2 = await rev();
  await undo();
  tl = await saved(r2);
  assert(find(tl, "clip-3").source === MADE && find(tl, "sound-3").source === MADE, `after Undo: ${src(tl)}`);
  assert(!hand(tl, "clip-3").includes("item.source"), `after Undo clip-3 lists ${JSON.stringify(hand(tl, "clip-3"))}`);
  await page.waitForFunction(() => !!document.querySelector(".edins .edmade"), null, { timeout: 3000 });
  return `"${text}"; Use the original: both halves on ${FROM}, item.source set by hand; Undo: both on ${MADE} again`;
});

console.log(errors.length ? `page errors:\n${errors.join("\n")}` : "no page errors");
console.log(`${passed} passed, ${failed} failed (${THEME})`);
await browser.close();
if (failed || errors.length) process.exit(1);
