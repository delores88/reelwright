// Headless checks that the Edit dock and the Transcript panel stay in step (0.7.0): both open on
// the preview's talking-head sample (?edit=talk), one edit store behind them (preview/timeline.ts).
// - Words cut in the Transcript panel show in the Edit dock at once, without reading the file again.
// - A trim in the Edit dock reaches the Transcript panel, and its next cut goes through first time
//   (it carries the trim's revision, so it is not refused as stale).
// - The Director's Issues tab counts the film's open questions: 0 with none, n with n.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/docks.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: none saved, so dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "docks");
mkdirSync(SHOTS, { recursive: true });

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
// The Edit band 380 px tall, as a user set it, over the row's 300: V1's takes on screen under V2 for the
// trim. First run gives the picture 45% of the window (tests/layout.e2e.mjs), and a set height gives way
// before the picture goes under 30%; at 1200 px the band keeps about 330 px of its 380.
const page = await browser.newPage({ viewport: { width: 1600, height: 1200 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
// No theme saved: a first run, which opens dark. RW_THEME=light|dark picks one.
await page.addInitScript((theme) => {
  localStorage.setItem(
    "reelwright.window.v1",
    JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "manual", open: { auto: ["director", "edit"], manual: ["director", "edit", "transcript"] }, rowHeight: 300, panes: { studio: { edit: 380 } }, onboarded: true }),
  );
}, process.env.RW_THEME ?? null);
await page.goto(URL0 + "?edit=talk");
await page.waitForSelector('[data-item="c1"]', { timeout: 30000 });
await page.waitForSelector("[data-transcript]", { timeout: 30000 });
// The sample film opens past its edit: go to the start, where the take is.
await page.locator(".edtl").focus();
await page.keyboard.press("Home");
await page.waitForSelector("[data-transcript] .tw", { timeout: 20000 });
await page.screenshot({ path: join(SHOTS, "01-both-docks.png") });

/* ------------------------------------------------------------ helpers */

const disk = () => page.evaluate(() => window.__rwPreview.timeline());
const rev = () => page.evaluate(() => window.__rwPreview.timelineRevision());
const storeCalls = () => page.evaluate(() => window.__rwPreview.timelineCalls());
const txCalls = async () => (await page.evaluate(() => window.__rwPreview.transcript())).calls;
const shown = () => page.$$eval("[data-transcript] .tw", (els) => els.map((e) => e.textContent));
const onScreen = () => page.$$eval("[data-item]", (els) => els.map((e) => e.getAttribute("data-item")));
const ids = (tl) => tl.tracks.flatMap((t) => t.items.map((i) => i.id));
const find = (tl, id) => tl.tracks.flatMap((t) => t.items).find((i) => i.id === id);
const gets = async () => (await storeCalls()).filter((c) => c.cmd === "timeline_get").length;

/** Select words i..j in the Transcript panel (click, then shift-click) and press Delete. */
async function cutWords(i, j) {
  await page.click(`[data-transcript] .tw[data-i="${i}"]`);
  await page.click(`[data-transcript] .tw[data-i="${j}"]`, { modifiers: ["Shift"] });
  await page.keyboard.press("Delete");
}

/* ------------------------------------------------------------ Transcript -> Edit */

await check("words cut in the Transcript panel show in the Edit dock without a reload", async () => {
  const words = await shown();
  const a = words.indexOf("aisle");
  assert(a > 0, `"aisle" not in ${words.slice(0, 20).join(" ")}`);
  const getsBefore = await gets();
  const c2Before = (await page.locator('[data-item="c2"]').boundingBox()).x;
  const cutsBefore = (await txCalls()).filter((c) => c.cmd === "transcript_cut").length;
  await cutWords(a, a + 3);
  await page.waitForSelector("[data-cut-notice]", { timeout: 5000 });
  const cut = (await txCalls()).filter((c) => c.cmd === "transcript_cut");
  assert(cut.length === cutsBefore + 1, `${cut.length - cutsBefore} cut calls`);
  const tl = cut.at(-1).result.timeline;
  // The Edit dock draws the cut's pieces, and only them.
  await page.waitForFunction((want) => want.every((id) => document.querySelector(`[data-item="${id}"]`)), ids(tl), { timeout: 3000 });
  const drawn = new Set(await onScreen());
  const extra = [...drawn].filter((id) => !ids(tl).includes(id));
  assert(!extra.length, `the Edit dock still draws ${extra.join(", ")}`);
  assert(ids(tl).includes("c1-2"), `no second piece of the take: ${ids(tl).join(", ")}`);
  const c2After = (await page.locator('[data-item="c2"]').boundingBox()).x;
  assert(c2After < c2Before - 1, `the next shot did not move up on screen (${c2Before} -> ${c2After})`);
  // Nothing read the file again: the Edit dock took the Transcript panel's saved timeline.
  assert((await gets()) === getsBefore, `timeline_get was called ${(await gets()) - getsBefore} more time(s)`);
  assert(JSON.stringify(await disk()) === JSON.stringify(tl), "the store does not hold the cut timeline");
  await page.screenshot({ path: join(SHOTS, "02-after-transcript-cut.png") });
  return `${ids(tl).filter((id) => id.startsWith("c1")).join(", ")} drawn; c2 moved ${Math.round(c2Before - c2After)} px left; no reload`;
});

/* ------------------------------------------------------------ Edit -> Transcript */

await check("a trim in the Edit dock reaches the Transcript panel, and the next cut goes through first time", async () => {
  // Snapping off, so the trim is exactly the dragged distance.
  const snap = page.locator('.edbar button[aria-label^="Snapping is on"]');
  if (await snap.count()) await snap.click();
  const before = await disk();
  const last = find(before, "c1-2");
  const b = await page.locator('[data-item="c1-2"]').boundingBox();
  const pps = b.width / ((last.out - last.in) / (last.speed || 1));
  const r0 = await rev();
  const wordsBefore = await shown();
  // Trim the take's end 2 s shorter: its last words go.
  const y = b.y + b.height / 2;
  const x0 = b.x + b.width - 2;
  await page.mouse.move(x0, y);
  await page.mouse.down();
  for (let i = 1; i <= 12; i++) await page.mouse.move(x0 - (2 * pps * i) / 12, y);
  await page.mouse.up();
  await page.waitForFunction((r) => window.__rwPreview.timelineRevision() !== r, r0, { timeout: 5000 });
  await page.waitForTimeout(150);
  const trimmed = await disk();
  const r1 = await rev();
  assert(Math.abs(find(trimmed, "c1-2").out - (last.out - 2)) < 0.1, `c1-2 out ${last.out} -> ${find(trimmed, "c1-2").out}, expected about ${last.out - 2}`);
  // The Transcript panel took the trimmed edit: the take's last words are gone from its text.
  await page.waitForFunction((n) => document.querySelectorAll("[data-transcript] .tw").length < n, wordsBefore.length, { timeout: 3000 });
  const wordsAfter = await shown();

  // Cut two words in the Transcript panel: one call, accepted, on the trim's revision.
  const cutsBefore = (await txCalls()).filter((c) => c.cmd === "transcript_cut").length;
  const i = wordsAfter.indexOf("Then");
  assert(i > 0, `"Then" not in the text`);
  await cutWords(i, i + 1);
  await page.waitForSelector("[data-cut-notice]", { timeout: 5000 });
  const refusal = await page.$("[data-cut-error]");
  assert(!refusal, `refused: ${refusal && (await refusal.textContent())}`);
  const cuts = (await txCalls()).filter((c) => c.cmd === "transcript_cut").slice(cutsBefore);
  assert(cuts.length === 1, `${cuts.length} cut calls (a refusal and a retry?)`);
  assert(cuts[0].args.base === r1, `the cut carried revision ${cuts[0].args.base}, the trim saved ${r1}`);
  assert(cuts[0].result && !cuts[0].error, "the cut has no result");
  // The cut kept the trim, and the Edit dock shows the cut.
  const now = await disk();
  const lastPiece = now.tracks.find((t) => t.id === "V1").items.filter((it) => it.source === last.source).at(-1);
  assert(Math.abs(lastPiece.out - find(trimmed, "c1-2").out) < 1e-6, `the trim was lost: out ${lastPiece.out}`);
  await page.waitForFunction((want) => want.every((id) => document.querySelector(`[data-item="${id}"]`)), ids(now), { timeout: 3000 });
  // Delete went to the Transcript panel only: nothing the Edit dock had selected was removed.
  for (const id of ids(trimmed)) assert(ids(now).includes(id) || id.startsWith("c1"), `${id} disappeared from the edit`);
  await page.screenshot({ path: join(SHOTS, "03-after-trim-and-cut.png") });
  return `trim saved revision ${r1}; ${wordsBefore.length} -> ${wordsAfter.length} words; the cut went through on ${r1} in one call`;
});

/* ------------------------------------------------------------ the Director's Issues tab */

/** A film opened with Issues stacked on the Director: the count on the tab and the panel's rows, once
 *  the film's chat (where its questions are) has loaded. */
async function issuesOf(name, chatText) {
  const p = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  p.on("pageerror", (e) => errors.push(String(e)));
  await p.addInitScript((theme) => {
    localStorage.setItem(
      "reelwright.window.v1",
      JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "manual", open: { auto: ["director"], manual: ["director", "issues"] }, rowHeight: 300, onboarded: true }),
    );
  }, process.env.RW_THEME ?? null);
  await p.goto(`${URL0}?film=${encodeURIComponent(name)}`);
  await p.waitForSelector("[data-issues-count]", { timeout: 30000 });
  // The chat is the Director's tab: its text shows that the film's chat has loaded.
  await p.waitForFunction((t) => document.querySelector(".director")?.textContent?.includes(t), chatText, { timeout: 20000 });
  await p.locator(".director .dh .t", { hasText: "Issues" }).click();
  await p.waitForSelector("[data-issues]", { timeout: 5000 });
  const count = Number((await p.locator("[data-issues-count]").innerText()).trim());
  const rows = await p.locator("[data-issues] [data-issue]").count();
  const empty = await p.locator("[data-issues] .dempty").count();
  await p.screenshot({ path: join(SHOTS, `issues-${name.replace(/\W+/g, "-").toLowerCase()}.png`) });
  await p.close();
  return { count, rows, empty };
}

await check("the Issues tab counts the film's open questions: 0 with none, n with n", async () => {
  // Parts counter intro: its one question has no choices to make (a yes/no typed in the chat).
  const none = await issuesOf("Parts counter intro", "Make a 60-second intro");
  assert(none.count === 0 && none.rows === 0 && none.empty === 1, `no questions: tab ${none.count}, ${none.rows} rows, empty line ${none.empty}`);
  // Shelf Reset Basics: the writer asks which cost figure to use.
  const one = await issuesOf("Shelf Reset Basics", "Which one is the cost total?");
  assert(one.rows === 1 && one.count === one.rows, `one question: tab ${one.count}, ${one.rows} rows`);
  return `Parts counter intro: tab 0, "No issues"; Shelf Reset Basics: tab ${one.count}, ${one.rows} row`;
});

await check("no page errors", async () => {
  assert(!errors.length, errors.join(" | "));
});

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
