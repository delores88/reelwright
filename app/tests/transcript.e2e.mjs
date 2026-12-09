// Headless interaction checks for the Transcript dock (0.7.0), driven through the browser preview
// with its sample talking-head edit (?edit=talk): real clicks, drags and keys on the dock, then
// assertions on the calls the preview's mock of the engine received (preview/transcript.ts, the
// edit itself in preview/timeline.ts's store, both read through window.__rwPreview). Screenshots in
// light and dark are written for a person to look at.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/transcript.e2e.mjs
// Environment:
//   RW_PLAYWRIGHT  a node_modules folder that holds playwright (else `import("playwright")`)
//   RW_PREVIEW_URL the preview's address (default http://localhost:1479/)
//   RW_SHOTS       where screenshots go (default tests/out/transcript next to this file)
//   RW_BROWSER     a Playwright channel (default msedge)
//   RW_THEME       light or dark for the checks that don't pick one (default light)
import { createRequire } from "node:module";
import fs from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const { chromium } = pw;
const out = process.env.RW_SHOTS ?? join(here, "out", "transcript");
fs.mkdirSync(out, { recursive: true });
const BASE = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const TALK = "?edit=talk";
const results = [];
const check = (name, ok, detail = "") => {
  results.push({ name, ok, detail });
  console.log(`${ok ? "PASS" : "FAIL"} ${name}${detail ? ` - ${detail}` : ""}`);
};
const close = (a, b, eps = 1e-6) => Math.abs(a - b) < eps;

const browser = await chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
async function open(theme = process.env.RW_THEME || "light", width = 1600, height = 1000, query = TALK) {
  const page = await browser.newPage({ viewport: { width, height } });
  const errors = [];
  // The sample film's own missing media (404s) is the preview's, not this dock's.
  page.on("console", (m) => m.type() === "error" && !/Failed to load resource/.test(m.text()) && errors.push(m.text()));
  page.on("pageerror", (e) => errors.push(e.message));
  await page.addInitScript((theme) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, mode: "manual", open: { auto: ["director"], manual: ["director", "transcript"] }, rowHeight: 300, onboarded: true }));
  }, theme);
  await page.goto(BASE + query);
  await page.waitForSelector("[data-transcript]", { timeout: 20000 });
  // The sample film opens at 1:48, past the sample edit: go to the start, where the take is.
  await page.waitForTimeout(800);
  await page.keyboard.press("Home");
  await page.waitForSelector("[data-transcript] .tw", { timeout: 20000 });
  return { page, errors };
}
const dbg = (page) => page.evaluate(() => window.__rwPreview.transcript());
const shown = (page) => page.$$eval("[data-transcript] .tw", (els) => els.map((e) => e.textContent));
const lastCall = async (page, cmd) => (await dbg(page)).calls.filter((c) => c.cmd === cmd).at(-1);
// The edit's store (preview/timeline.ts): timeline_get and timeline_undo are answered there.
const storeRev = (page) => page.evaluate(() => window.__rwPreview.timelineRevision());
const storeTl = (page) => page.evaluate(() => window.__rwPreview.timeline());
const storeCalls = (page) => page.evaluate(() => window.__rwPreview.timelineCalls());

/** Layout: nothing in the dock spills out or overlaps. */
async function layout(page, label) {
  const r = await page.evaluate(() => {
    const dock = document.querySelector('[data-dock="transcript"]').getBoundingClientRect();
    const spill = [...document.querySelectorAll('[data-dock="transcript"] .txbar > *, [data-dock="transcript"] .txfoot > *, [data-dock="transcript"] .txmsg')]
      .map((e) => ({ c: e.className || e.tagName, r: e.getBoundingClientRect() }))
      .filter(({ r }) => r.width && (r.left < dock.left - 0.5 || r.right > dock.right + 0.5 || r.bottom > dock.bottom + 0.5))
      .map(({ c, r }) => `${c} ${Math.round(r.left)}-${Math.round(r.right)} bottom ${Math.round(r.bottom)}`);
    const txt = document.querySelector('[data-dock="transcript"] .txt');
    const foot = [...document.querySelectorAll('[data-dock="transcript"] .txfoot > *')].filter((e) => e.getBoundingClientRect().width).map((e) => e.getBoundingClientRect());
    let overlap = 0;
    for (let i = 0; i < foot.length; i++) for (let j = i + 1; j < foot.length; j++) {
      const a = foot[i], b = foot[j];
      if (a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5) overlap++;
    }
    const footH = Math.round(document.querySelector('[data-dock="transcript"] .txfoot').getBoundingClientRect().height);
    return { spill, hscroll: txt ? txt.scrollWidth > txt.clientWidth + 1 : false, overlap, footH, dock: { w: Math.round(dock.width), h: Math.round(dock.height) }, textHeight: txt ? Math.round(txt.getBoundingClientRect().height) : 0 };
  });
  check(`layout ${label}: the buttons stay on one line`, r.footH <= 44, `footer ${r.footH}px`);
  check(`layout ${label}: nothing outside the dock`, !r.spill.length, r.spill.join("; "));
  check(`layout ${label}: no sideways scroll, no overlapping buttons`, !r.hscroll && !r.overlap, JSON.stringify(r));
  check(`layout ${label}: the words get room`, r.textHeight >= 90, `text area ${r.textHeight}px in a ${r.dock.w}x${r.dock.h} dock`);
}

const { page, errors } = await open();
let d = await dbg(page);
const wcall = d.calls.find((c) => c.cmd === "transcript_words");
const path = wcall.args.path;
const words0 = await shown(page);
check("words of the clip under the playhead are shown", wcall.args.source === "assets/shop/walkthrough.mov" && words0.length === wcall.result.length, `${words0.length} words`);
check("dock header names the clip", (await page.textContent('[data-dock="transcript"] .dh .sub')).includes("walkthrough.mov"));
await page.screenshot({ path: `${out}/01-words.png` });
await page.locator('[data-dock="transcript"]').screenshot({ path: `${out}/01-dock.png` });
await layout(page, "words");

// Click a word: the playhead goes there and the word is marked.
const idx = words0.indexOf("aisle");
await page.click(`[data-transcript] .tw[data-i="${idx}"]`);
await page.waitForTimeout(150);
const now = await page.$$eval("[data-transcript] .tw.now", (els) => els.map((e) => e.textContent));
check("click a word: it becomes the playing word", now.length === 1 && now[0] === "aisle", JSON.stringify(now));

// Drag across "Uh, we start at the top shelf" and press Delete.
const a = words0.indexOf("Uh,");
const b = words0.indexOf("shelf", a);
const wa = wcall.result[a];
const wb = wcall.result[b];
const before = d.timeline ?? (await dbg(page)).timeline;
const pa = await page.locator(`[data-transcript] .tw[data-i="${a}"]`).boundingBox();
const pb = await page.locator(`[data-transcript] .tw[data-i="${b}"]`).boundingBox();
await page.mouse.move(pa.x + 3, pa.y + pa.height / 2);
await page.mouse.down();
await page.mouse.move(pa.x + 30, pa.y + pa.height / 2, { steps: 3 });
await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2, { steps: 6 });
await page.mouse.up();
const selText = await page.textContent("[data-selection]");
const selCount = await page.$$eval("[data-transcript] .tw.sel", (els) => els.length);
check("drag selects the span", selCount === b - a + 1 && selText.startsWith(`${b - a + 1} words`), `${selCount} selected, "${selText}"`);
await page.screenshot({ path: `${out}/02-selected.png` });
const revBefore = await storeRev(page);
await page.keyboard.press("Delete");
await page.waitForSelector("[data-cut-notice]");
d = await dbg(page);
const cut1 = d.calls.filter((c) => c.cmd === "transcript_cut").at(-1);
check("Delete sends the clip and the selected words' source range", cut1.args.item === "c1" && cut1.args.remove.length === 1 && close(cut1.args.remove[0][0], wa.s) && close(cut1.args.remove[0][1], wb.e), JSON.stringify(cut1.args.remove));
check("the cut carries the revision the dock showed", cut1.args.base === revBefore);
const tl = cut1.result.timeline;
const V1 = tl.tracks.find((t) => t.id === "V1").items;
const A1 = tl.tracks.find((t) => t.id === "A1").items;
const r = (x) => Math.round(x * 30) / 30;
const takeV = V1.filter((i) => i.source === "assets/shop/walkthrough.mov");
const takeA = A1.filter((i) => i.source === "assets/shop/walkthrough.mov");
check("the take became two pieces on picture and sound", takeV.length === 2 && takeA.length === 2, V1.map((i) => i.id).join(","));
check("picture and sound pieces match (in, out, at) and are linked", takeV.every((v, k) => v.in === takeA[k].in && v.out === takeA[k].out && v.at === takeA[k].at && v.link === takeA[k].id && takeA[k].link === v.id));
check("cut points are on frames of the source (30 fps)", close(takeV[0].out, r(wa.s)) && close(takeV[1].in, r(wb.e)), `${takeV[0].out} / ${takeV[1].in}`);
check("the pieces close the gap", close(takeV[1].at, takeV[0].at + (takeV[0].out - takeV[0].in)));
const removed = cut1.result.removed;
const c2Before = before.tracks.find((t) => t.id === "V1").items.find((i) => i.id === "c2").at;
check("the next shot moves up by what was cut", close(V1.find((i) => i.id === "c2").at, c2Before - removed, 1e-5), `${c2Before} -> ${V1.find((i) => i.id === "c2").at}, removed ${removed}`);
check("10 ms fades at the sound join only", takeA[0].effects.fade_out === 0.01 && takeA[1].effects.fade_in === 0.01 && takeV[0].effects.fade_out === undefined);
check("the marker after the cut moved up", close(tl.markers[0].at, 20 - removed, 1e-5), `${tl.markers[0].at}`);
check("the music bed spanning the cut stays put", tl.tracks.find((t) => t.id === "A2").items[0].at === 0);
const words1 = await shown(page);
const expectWords = [...words0.slice(0, a), ...words0.slice(b + 1)];
check("the cut words are gone from the text", JSON.stringify(words1) === JSON.stringify(expectWords), `${words0.length} -> ${words1.length}`);
check("an earlier-cut mark shows where the pieces join", (await page.$$("[data-transcript] .txcut")).length === 1);
check("the notice says how much shorter", (await page.textContent("[data-cut-notice]")).includes("s shorter"), await page.textContent("[data-cut-notice]"));
await page.screenshot({ path: `${out}/03-after-cut.png` });
await layout(page, "after a cut");

// Remove filler words: review, untick one, apply.
await page.click("[data-remove-filler]");
await page.waitForSelector("[data-review] [data-suggestion]");
const sug = (await lastCall(page, "transcript_suggest")).result;
const rows = await page.$$eval("[data-review] [data-suggestion] .txgo", (els) => els.map((e) => e.textContent));
check("filler review lists only what is still in the clip", rows.length === sug.filter((g) => !(g.s >= wa.s - 1e-6 && g.e <= wb.e + 1e-6)).length && rows.length === sug.length - 1, rows.join(" | "));
check("the review shows each filler with its words around it", (await page.textContent("[data-review] [data-suggestion='0']")).includes("…"));
await page.locator('[data-dock="transcript"]').screenshot({ path: `${out}/04-filler-review.png` });
await layout(page, "filler review");
await page.click("[data-review] [data-suggestion='1'] input");
const kept = rows[1];
await page.click("[data-apply-review]");
await page.waitForSelector("[data-cut-notice]");
const cut2 = await lastCall(page, "transcript_cut");
check("only the ticked fillers are cut, in one change", cut2.args.remove.length === rows.length - 1 && cut2.result.pieces >= 3, `${cut2.args.remove.length} ranges, ${cut2.result.pieces} pieces`);
const words2 = await shown(page);
check("the unticked filler stays", words2.includes(kept.split(" ")[0]), kept);
check("ticked fillers are gone", !words2.includes("um") && !words2.includes("Um,"), words2.slice(0, 12).join(" "));

// Remove pauses longer than 1.5 s.
await page.selectOption('[data-dock="transcript"] .txpause select', "1.5");
await page.click("[data-remove-pauses]");
await page.waitForSelector("[data-review='silence']");
const psug = (await lastCall(page, "transcript_suggest")).args;
const prow = await page.$$eval("[data-review] [data-suggestion] .txgo", (els) => els.map((e) => e.textContent));
check("pause review asks with the chosen length", psug.kind === "silence" && psug.threshold === 1.5 && prow.length === 3, prow.join(" | "));
await page.locator('[data-dock="transcript"]').screenshot({ path: `${out}/05-pause-review.png` });
await page.click("[data-apply-review]");
await page.waitForSelector("[data-cut-notice]");
const cut3 = await lastCall(page, "transcript_cut");
check("each pause is shortened to 0.3 s", cut3.args.remove.every(([s, e], k) => close(e - s, Number(prow[k].split(" ")[0]) - 0.3, 0.06)), JSON.stringify(cut3.args.remove));

// Find.
await page.fill('[data-dock="transcript"] .txfind input', "tag");
await page.waitForTimeout(100);
const count = await page.textContent("[data-find-count]");
await page.press('[data-dock="transcript"] .txfind input', "Enter");
await page.waitForTimeout(100);
const cur = await page.$$eval("[data-transcript] .tw.cur", (els) => els.map((e) => e.textContent));
check("find counts and selects a match", count === "1 of 2" && cur.length === 1 && cur[0].startsWith("tag"), `${count} ${JSON.stringify(cur)}`);
await page.fill('[data-dock="transcript"] .txfind input', "the top shelf");
await page.waitForTimeout(100);
check("a cut phrase is not found", (await page.textContent("[data-find-count]")) === "Not found");
await page.fill('[data-dock="transcript"] .txfind input', "face the products");
await page.press('[data-dock="transcript"] .txfind input', "Enter");
await page.waitForTimeout(100);
check("a phrase across words is found and selected", (await page.$$eval("[data-transcript] .tw.sel", (els) => els.map((e) => e.textContent).join(" "))) === "face the products");
await page.locator('[data-dock="transcript"]').screenshot({ path: `${out}/06-find.png` });
await page.fill('[data-dock="transcript"] .txfind input', "");

// Undo goes back one change.
const cutsBeforeUndo = (await page.$$("[data-transcript] .txcut")).length;
await page.click("[data-cut-notice] button");
await page.waitForFunction(() => document.querySelector("[data-cut-notice]")?.textContent?.includes("Undone"));
const undo = (await storeCalls(page)).filter((c) => c.cmd === "timeline_undo").at(-1);
const cutsAfterUndo = (await page.$$("[data-transcript] .txcut")).length;
// The preview's store counts revisions (Undo makes a new number); the engine's revision is a hash of the
// file, so there the same bytes have the same revision. Compare the edit itself.
const afterUndo = await storeTl(page);
check("Undo restores the edit before the last cut", !!undo && JSON.stringify(afterUndo) === JSON.stringify(cut2.result.timeline) && cutsAfterUndo < cutsBeforeUndo, `joins ${cutsBeforeUndo} -> ${cutsAfterUndo}`);

// The chat saved the edit meanwhile: the cut is refused, the dock reloads, the next cut works.
await page.evaluate((p) => window.__rwPreview.chatEdit(p), path);
const i0 = (await shown(page)).indexOf("Then");
await page.click(`[data-transcript] .tw[data-i="${i0}"]`);
await page.keyboard.press("Delete");
await page.waitForSelector("[data-cut-error]");
const err = await page.textContent("[data-cut-error]");
check("a stale edit is refused in plain words", err.includes("The edit changed since you opened it"), err);
await page.screenshot({ path: `${out}/07-stale.png` });
await layout(page, "a refusal with a word selected");
await page.waitForTimeout(300);
const i1 = (await shown(page)).indexOf("Then");
await page.click(`[data-transcript] .tw[data-i="${i1}"]`);
await page.keyboard.press("Delete");
await page.waitForSelector("[data-cut-notice]");
const cut5 = await lastCall(page, "transcript_cut");
check("after the reload the cut goes through on the chat's edit", !!cut5.result && cut5.result.timeline.markers.some((m) => m.name === "From the chat"));

check("no console errors (light)", errors.length === 0, errors.join(" | "));
await page.close();

// pp-082-kept-before-chat (0.8.2): a cut whose edit before it can't be kept as an earlier version (Windows refuses
// new files in edit\.versions) says so in the panel's notice, whole (the notice wraps; it was one line with an
// ellipsis), and the panel's Undo is offered.
const NOT_KEPT_CUT = "Your edit from before this change couldn't be kept in edit\\.versions: Windows did not allow it. Undo still goes back to it until you close Reelwright.";
for (const theme of ["light", "dark"]) {
  const { page, errors } = await open(theme);
  const path = (await storeCalls(page)).filter((c) => c.cmd === "timeline_get").at(-1)?.args.path;
  await page.evaluate((path) => window.__rwPreview.versionsRefused(true, path), path);
  const ws = await shown(page);
  const k = ws.indexOf("aisle");
  const pa = await page.locator(`[data-transcript] .tw[data-i="${k}"]`).boundingBox();
  const pb = await page.locator(`[data-transcript] .tw[data-i="${k + 1}"]`).boundingBox();
  await page.mouse.move(pa.x + 3, pa.y + pa.height / 2);
  await page.mouse.down();
  await page.mouse.move(pa.x + 30, pa.y + pa.height / 2, { steps: 3 });
  await page.mouse.move(pb.x + pb.width / 2, pb.y + pb.height / 2, { steps: 6 });
  await page.mouse.up();
  await page.keyboard.press("Delete");
  await page.waitForSelector("[data-cut-notice]", { timeout: 5000 }).catch(() => {});
  const notice = ((await page.textContent("[data-cut-notice]").catch(() => "")) ?? "").replace(/\s*Undo\s*$/, "").trim();
  check(`${theme}: a cut whose earlier edit can't be kept says so in the panel's notice, all the engine's words`, /^Cut 2 words: [\d.]+ s shorter\. /.test(notice) && notice.endsWith(NOT_KEPT_CUT), JSON.stringify(notice));
  const fit = await page.evaluate(() => {
    const n = document.querySelector("[data-cut-notice]");
    const span = n?.querySelector("span");
    if (!n || !span) return null;
    const a = span.getBoundingClientRect();
    const b = n.getBoundingClientRect();
    return { clipped: span.scrollWidth > span.clientWidth + 1 || span.scrollHeight > span.clientHeight + 1, inside: a.left >= b.left - 1 && a.right <= b.right + 1 && a.bottom <= b.bottom + 1 };
  });
  check(`${theme}: the panel's notice shows those words whole, not cut off`, !!fit && !fit.clipped && fit.inside, JSON.stringify(fit));
  check(`${theme}: the panel offers Undo after that cut`, (await page.locator("[data-cut-notice] button").count()) === 1);
  await page.locator('[data-dock="transcript"]').screenshot({ path: `${out}/10-not-kept-${theme}.png` });
  await layout(page, `not kept ${theme}`);
  check(`no console errors (not kept, ${theme})`, errors.length === 0, errors.join(" | "));
  await page.close();
}

// Dark theme, a narrow window, and the empty states.
{
  const { page, errors } = await open("dark", 1280, 800);
  await page.screenshot({ path: `${out}/08-dark-1280.png` });
  await page.locator('[data-dock="transcript"]').screenshot({ path: `${out}/08-dark-dock.png` });
  await layout(page, "dark 1280");
  check("no console errors (dark)", errors.length === 0, errors.join(" | "));
  await page.close();
}
{
  const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  await page.addInitScript(() => localStorage.setItem("reelwright.window.v1", JSON.stringify({ mode: "manual", open: { auto: ["director"], manual: ["director", "transcript"] }, rowHeight: 300, onboarded: true })));
  await page.goto(BASE + "?edit=none");
  await page.waitForFunction(() => document.querySelector("[data-transcript]")?.textContent?.includes("no edit yet"), null, { timeout: 20000 });
  check("a film with no edit says so", true);
  await page.goto(BASE + TALK + "&words=error");
  await page.waitForTimeout(800);
  await page.keyboard.press("Home");
  await page.waitForSelector("[data-transcript-problem]", { timeout: 20000 });
  check("a clip without a transcript says what to do", (await page.textContent("[data-transcript-problem]")).includes("speech"));
  await page.locator('[data-dock="transcript"]').screenshot({ path: `${out}/09-no-transcript.png` });
  await page.close();
}
await browser.close();
const failed = results.filter((x) => !x.ok);
console.log(`\n${results.length - failed.length} passed, ${failed.length} failed`);
fs.writeFileSync(join(out, "results.json"), JSON.stringify(results, null, 2));
process.exit(failed.length ? 1 : 0);
