// Headless checks that a click in a chat box shows no bold box (0.8.3), driven through the browser
// preview in the dark and the light theme:
//   - the Director's message box and the Socials setup chat's: a click puts the cursor there and draws
//     no ring or outline on the box itself; the chat card keeps its own thin line along the bottom;
//     the box keeps its height, width and padding, and still grows with a long message and scrolls
//     past its tallest;
//   - the Transcript dock, which the box's style was written for, still shows its keyboard focus ring.
// 0.8.2 drew a 2 px blue ring inside the chat on every click: the Transcript's ".txt:focus-visible"
// rule was not scoped to the dock, and the chats' textareas are class "txt" too.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/focus.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME
// runs one theme (both by default).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "focus");
mkdirSync(SHOTS, { recursive: true });
const STATE_ITEM = "reelwright.window.v1";
const THEMES = process.env.RW_THEME ? [process.env.RW_THEME] : ["dark", "light"];

const results = [];
let failed = 0;
async function check(name, fn) {
  try {
    const note = await fn();
    results.push({ name, ok: true });
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    results.push({ name, ok: false });
    console.log(`FAIL ${name} — ${e?.stack ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function start(theme, query = "?film=Front%20Desk%20Tour") {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme, view: "studio", mode: "auto", open: { auto: ["director", "transcript"], manual: ["director", "transcript"] }, rowHeight: 300, onboarded: true }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(new URL(query, URL0).href);
  await page.waitForSelector(".vsw");
  return { page, ctx, errors };
}

/** What the box looks like: a ring or outline on it, its size and padding, and the line on its card. */
const look = (page, sel) =>
  page.evaluate((sel) => {
    const el = document.querySelector(sel);
    if (!el) return null;
    const cs = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    const card = el.closest(".comp");
    return {
      focused: document.activeElement === el,
      ring: cs.boxShadow,
      outline: cs.outlineStyle === "none" || parseFloat(cs.outlineWidth) === 0 ? "none" : `${cs.outlineStyle} ${cs.outlineWidth}`,
      h: Math.round(r.height),
      w: Math.round(r.width),
      pad: cs.padding,
      scrollable: cs.overflowY,
      card: card ? getComputedStyle(card).boxShadow : null,
    };
  }, sel);

/** The chat box, clicked: no ring on it, the card's own bottom line, nothing moved; then it grows and scrolls. */
async function chatBox(page, sel, at, theme, shot) {
  const before = await look(page, sel);
  assert(before, `${at}: no message box`);
  await page.locator(sel).click();
  await page.waitForTimeout(250);
  const after = await look(page, sel);
  await page.locator(sel).evaluate((el) => el.closest(".comp, .setchat, .director")?.scrollIntoView({ block: "nearest" }));
  await page.locator(shot).screenshot({ path: join(SHOTS, `focus-${at.replace(/\W+/g, "-")}-${theme}.png`) });
  assert(after.focused, `${at}: the click did not put the cursor in the box`);
  assert(after.ring === "none" && after.outline === "none", `${at}: a click draws a box on it: box-shadow ${after.ring}, outline ${after.outline}`);
  assert(/inset/.test(after.card ?? ""), `${at}: the card lost its own line along the bottom: ${after.card}`);
  assert(after.h === before.h && after.w === before.w && after.pad === before.pad, `${at}: the box moved on the click: ${JSON.stringify(before)} -> ${JSON.stringify(after)}`);
  // A long message: the box grows, then scrolls inside past its tallest.
  await page.keyboard.insertText(Array.from({ length: 14 }, (_, i) => `line ${i + 1}`).join("\n"));
  await page.waitForTimeout(200);
  const long = await page.locator(sel).evaluate((el) => ({ h: Math.round(el.getBoundingClientRect().height), scrolls: el.scrollHeight > el.clientHeight + 1 }));
  assert(long.h > before.h && long.scrolls && after.scrollable === "auto", `${at}: a long message: ${JSON.stringify(long)}, overflow ${after.scrollable}`);
  return `${before.w}x${before.h}, padding ${before.pad}, no ring; a long message grows it to ${long.h} px and scrolls`;
}

for (const theme of THEMES) {
  await check(`${theme}: a click in the Director's message box draws no box on it; the card keeps its bottom line and nothing moves`, async () => {
    const { page, ctx, errors } = await start(theme);
    await page.waitForSelector(".comp textarea.txt", { timeout: 20000 });
    await page.waitForTimeout(500);
    const note = await chatBox(page, ".comp textarea.txt", "Director", theme, ".director");
    assert(!errors.length, errors.join("\n"));
    await ctx.close();
    return note;
  });

  await check(`${theme}: a click in the Socials setup chat's message box draws no box on it`, async () => {
    const { page, ctx, errors } = await start(theme);
    await page.locator('.vsw button[data-view="socials"]').click();
    await page.waitForSelector(".socr");
    // The first platform with a guided setup has the chat.
    for (const p of await page.locator(".socr").evaluateAll((bs) => bs.map((b) => b.dataset.platform))) {
      await page.locator(`.socr[data-platform="${p}"]`).click();
      const guided = page.locator("button", { hasText: "Guided setup" });
      if (await guided.count()) await guided.first().click();
      if (await page.locator(".setchat textarea.txt").count()) break;
    }
    const note = await chatBox(page, ".setchat textarea.txt", "setup chat", theme, ".setchat");
    assert(!errors.length, errors.join("\n"));
    await ctx.close();
    return note;
  });

  await check(`${theme}: the Transcript dock still shows its keyboard focus ring`, async () => {
    const { page, ctx, errors } = await start(theme);
    await page.waitForSelector("[data-transcript] .txt", { timeout: 20000 });
    await page.evaluate(() => document.querySelector("[data-transcript] .txt").focus({ focusVisible: true }));
    await page.waitForTimeout(200);
    const tx = await look(page, "[data-transcript] .txt");
    await page.locator("[data-transcript]").screenshot({ path: join(SHOTS, `focus-transcript-${theme}.png`) });
    assert(tx.focused && /inset/.test(tx.ring) && /2px/.test(tx.ring), `the Transcript's focus ring: ${tx.ring}`);
    assert(tx.pad !== "0px" && tx.scrollable === "auto", `the Transcript's box lost its own style: ${JSON.stringify(tx)}`);
    assert(!errors.length, errors.join("\n"));
    await ctx.close();
    return `ring ${tx.ring}, padding ${tx.pad}`;
  });
}

await browser.close();
console.log(`\n${results.length - failed} of ${results.length} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
