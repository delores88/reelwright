// Headless checks of Undo and Redo racing the film's chat in the Edit dock, in the light and the dark theme, driven
// through the browser preview (0.8.2, tu-082-undo-races). Before 0.8.2 the ones marked RACE failed.
//   - RACE, Redo behind a refused save: two Undos, then Ctrl+Y; while that Redo's save is on its way, the chat
//     changes the edit, and Ctrl+Y is pressed again. The first Redo's save is refused (the chat's change came
//     first) and the dock says it now shows the newest version. The second Redo is dropped with it (its step was
//     built on the same old state), so the chat's change stays. It used to save over the chat's change.
//   - Redo while the chat's change is read in: the first Redo's save is accepted, the chat changes the edit after
//     it, and Ctrl+Y is pressed again before the dock has read the chat's change. The dock ends on the chat's
//     change, as on disk, says the edit changed, and Redo is off. This one never raced: the second Redo's save
//     carried the old base, so it was refused.
//   - RACE, Undo before the watcher reports: a change by hand, then the chat changes the edit and Ctrl+Z is pressed
//     before the watcher (every 0.5 s in the app) has told the dock. The engine's Undo takes back the chat's change,
//     which the dock never showed: the dock says so, and Redo brings the chat's change back. Redo used to save the
//     dock's own edit, so the chat's change was gone and nothing in the app could bring it back.
//   - RACE, the watcher's report crosses Undo: as above, but the watcher's report of the chat's change arrives
//     while Undo's answer is on its way, and the dock's read of it answers last. The dock still says Undo took back
//     the chat's change, not that the chat changed the edit, and Redo still brings it back.
//   - RACE, the watcher's report comes after Undo's answer: it changes nothing (Undo already took that change
//     back), so the dock's words and Redo stay.
// In each, an Undo of the dock's own change says nothing, and after Ctrl+Y brings the chat's change back the dock no
// longer says Undo took it back (pp-082-redo-pin; before, a dock that blamed the chat on every Undo, or that left
// "Redo puts it back." up after Redo, passed every check).
// The preview's IPC is wrapped to slow saves, Undo and reads, and the watcher's report is held back, so each race
// happens every run; in the app the windows are the time a save takes (milliseconds) and the watcher's half second.
// Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/undo-races.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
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

/** The studio in `theme` with the Director and the Edit timeline open, on the preview's sample edit. */
async function open(theme) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0);
  await page.waitForFunction(() => window.__rwPreview?.timelineCalls().some((c) => c.cmd === "timeline_get"), null, { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  await page.waitForSelector('[data-item="title-2"]', { timeout: 10000 });
  return { page, ctx, errors };
}

const REDO = '[data-dock="edit"] button[aria-label^="Redo (Ctrl+Y)"]';
const redoOn = (page) => page.evaluate((r) => !document.querySelector(r)?.disabled, REDO);
const rev = (page) => page.evaluate(() => window.__rwPreview.timelineRevision());
/** The ids of the titles on V2: on the pretend disk, and as the dock draws them. */
const onDisk = (page) => page.evaluate(() => window.__rwPreview.timeline()?.tracks.find((t) => t.id === "V2")?.items.map((i) => i.id) ?? []);
const drawn = (page) => page.evaluate(() => ["title-1", "title-2", "title-chat"].filter((id) => document.querySelector(`[data-item="${id}"]`)));
const said = (page) => page.evaluate(() => document.querySelector('[data-dock="edit"] .ednote')?.textContent?.trim() ?? "");
async function key(page, combo) {
  await page.locator(".edtl").focus();
  await page.keyboard.press(combo);
}
async function changed(page, r) {
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, r, { timeout: 5000 });
  await page.waitForTimeout(200);
}
async function deleteItem(page, id) {
  const r = await rev(page);
  await page.locator(`[data-item="${id}"]`).click();
  await page.keyboard.press("Delete");
  await changed(page, r);
}
/**
 * Each command in `plan` waits its `ms` on the way: "before" the preview's engine takes it (so the chat can write
 * first), or "after" (done, but the dock hears late). An empty plan takes every wait away.
 */
const slow = (page, plan) =>
  page.evaluate((plan) => {
    const w = window.__TAURI_INTERNALS__;
    w.__rwInner ??= w.invoke;
    const inner = w.__rwInner;
    w.invoke = async (cmd, args, o) => {
      const [ms, when] = plan[cmd] ?? [0, ""];
      if (!ms) return inner(cmd, args, o);
      const wait = () => new Promise((r) => setTimeout(r, ms));
      if (when === "before") await wait();
      // A refusal comes back at once either way.
      const r = await inner(cmd, args, o);
      if (when === "after") await wait();
      return r;
    };
  }, plan);
const slowSaves = (page, ms, when = "before") => slow(page, ms ? { timeline_save: [ms, when] } : {});
/**
 * Waits out every slowed save (two Redos' saves, one after the other, and the reads behind them), then until the
 * dock has stayed the same for a while.
 */
async function quiet(page) {
  await page.waitForTimeout(2000);
  let last = null;
  let same = 0;
  for (let i = 0; i < 40 && same < 3; i++) {
    await page.waitForTimeout(250);
    const now = JSON.stringify([await rev(page), await drawn(page), await said(page), await page.evaluate(() => window.__rwPreview.timelineCalls().length)]);
    same = now === last ? same + 1 : 0;
    last = now;
  }
}
/** Two titles deleted by hand, then both Undos: the edit as it was, with two Redo steps. */
async function twoRedoSteps(page) {
  const start = await onDisk(page);
  await deleteItem(page, "title-2");
  await deleteItem(page, "title-1");
  for (let i = 0; i < 2; i++) {
    const r = await rev(page);
    await key(page, "Control+z");
    await changed(page, r);
    // An Undo of the dock's own change says nothing: no word of the chat (pp-082-redo-pin).
    const s = await said(page);
    assert(s === "", `Undo ${i + 1} of a change by hand says ${JSON.stringify(s)}`);
  }
  assert(JSON.stringify(await onDisk(page)) === JSON.stringify(start), `two Undos left V2 as ${(await onDisk(page)).join(", ")}`);
  assert(await redoOn(page), "Redo is off after two Undos");
}

for (const theme of ["light", "dark"]) {
  await check(`${theme}: RACE: a second Ctrl+Y queued behind a Redo the chat's change refused is dropped with it, not saved over the chat's change`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await twoRedoSteps(page);
      await slowSaves(page, 600, "before");
      await key(page, "Control+y");
      await page.waitForTimeout(100);
      // The chat changes the edit while the first Redo's save is on its way: that save is now on a stale base.
      await page.evaluate(() => window.__rwPreview.chatEditsTimeline());
      await key(page, "Control+y");
      await quiet(page);
      await slowSaves(page, 0);
      await page.screenshot({ path: join(SHOTS, `race-redo-refused-${theme}.png`) });
      const disk = await onDisk(page);
      const dock = await drawn(page);
      const s = await said(page);
      const saves = await page.evaluate(() => window.__rwPreview.timelineSaves().map((v) => v.timeline.tracks.find((t) => t.id === "V2").items.map((i) => i.id).join("+") || "no titles"));
      const undoOn = await page.evaluate(() => window.__rwPreview.timelineCanUndo());
      const what = `on disk V2 holds ${disk.join(", ") || "nothing"}; the dock draws ${dock.join(", ") || "no titles"}; it says ${JSON.stringify(s)}; accepted saves (V2 after each): ${saves.join(" | ")}; Undo can go back: ${undoOn}`;
      assert(disk.includes("title-chat"), `the second Redo saved over the chat's change, after the dock said it shows the newest version: ${what}`);
      assert(JSON.stringify(dock) === JSON.stringify(disk.filter((id) => id.startsWith("title-"))), `the dock and the disk differ: ${what}`);
      assert(!(await redoOn(page)), `Redo is still on: ${what}`);
      assert(errors.length === 0, errors.join(" | "));
      return what;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: a second Ctrl+Y while the dock reads in the chat's change: the dock ends on the chat's change, as on disk, says the edit changed, and Redo is off`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await twoRedoSteps(page);
      await slowSaves(page, 600, "after");
      const r = await rev(page);
      await key(page, "Control+y");
      // The first Redo's save is accepted; the dock hears of it late.
      await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, r, { timeout: 3000 });
      await page.evaluate(() => window.__rwPreview.chatEditsTimeline());
      await key(page, "Control+y");
      await quiet(page);
      await slowSaves(page, 0);
      await page.screenshot({ path: join(SHOTS, `race-redo-reload-${theme}.png`) });
      const disk = await onDisk(page);
      const dock = await drawn(page);
      const s = await said(page);
      const what = `on disk V2 holds ${disk.join(", ") || "nothing"}; the dock draws ${dock.join(", ") || "no titles"}; it says ${JSON.stringify(s)}`;
      assert(disk.includes("title-chat"), `the chat's change is gone: ${what}`);
      assert(JSON.stringify(dock) === JSON.stringify(disk.filter((id) => id.startsWith("title-"))), `the dock and the disk differ: ${what}`);
      // Either is true: the chat changed the edit, and the second Redo (built before it) was not saved.
      assert(/^The chat changed the edit|^The edit changed since you opened it, so your last change was not saved/.test(s), `the dock doesn't say the edit changed: ${what}`);
      assert(!(await redoOn(page)), `Redo is still on: ${what}`);
      assert(errors.length === 0, errors.join(" | "));
      return what;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: RACE: Ctrl+Z before the watcher reports the chat's change takes it back and says so, and Ctrl+Y brings it back`, () => unseenUndo(theme, ""));
  await check(`${theme}: RACE: the watcher's report crosses that Undo: the dock still says Undo took back the chat's change, and Ctrl+Y brings it back`, () => unseenUndo(theme, "crossing"));
  await check(`${theme}: RACE: the watcher's report comes after that Undo's answer: it changes nothing, and Ctrl+Y brings the chat's change back`, () => unseenUndo(theme, "late"));
}

/**
 * A change by hand, then the chat changes the edit and Ctrl+Z comes before the watcher's report. `report`: when the
 * watcher's report of the chat's change (it looked just before Undo) arrives: "crossing", while Undo's answer is on
 * its way, the dock's read of it answering after Undo; "late", after Undo's answer (the app sends the report once
 * the engine's lock is free, so Undo can answer first); "", never.
 */
async function unseenUndo(theme, report) {
  const crossing = report === "crossing";
  const { page, ctx, errors } = await open(theme);
  try {
    await deleteItem(page, "title-2");
    const mine = await onDisk(page);
    // The chat changes the edit; the watcher hasn't told the dock yet (`silent`).
    const theirRev = await page.evaluate(() => window.__rwPreview.chatEditsTimeline(undefined, "Added by the chat", true));
    const theirs = await onDisk(page);
    assert(theirs.includes("title-chat"), "the chat's change didn't reach the disk");
    let r = await rev(page);
    if (crossing) await slow(page, { timeline_undo: [400, "after"], timeline_get: [900, "after"] });
    await key(page, "Control+z");
    await changed(page, r);
    if (!crossing) await page.waitForTimeout(300);
    if (report) {
      await page.evaluate((rv) => window.__rwPreview.watcherReports(rv), theirRev);
      await quiet(page);
      await slow(page, {});
    }
    const afterUndo = { disk: await onDisk(page), dock: await drawn(page), said: await said(page), redo: await redoOn(page) };
    await page.screenshot({ path: join(SHOTS, `race-undo-${report || "unseen"}-${theme}.png`) });
    r = await rev(page);
    await key(page, "Control+y");
    await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, r, { timeout: 2000 }).catch(() => {});
    await quiet(page);
    const disk = await onDisk(page);
    const dock = await drawn(page);
    const afterRedo = await said(page);
    const what = `before Ctrl+Z the dock drew ${mine.join(", ")} and the disk held ${theirs.join(", ")}; after Ctrl+Z the disk holds ${afterUndo.disk.join(", ")}, the dock draws ${afterUndo.dock.join(", ") || "no titles"}, says ${JSON.stringify(afterUndo.said)}, Redo ${afterUndo.redo ? "on" : "off"}; after Ctrl+Y the disk holds ${disk.join(", ")} and the dock draws ${dock.join(", ") || "no titles"}`;
    assert(JSON.stringify(afterUndo.disk) === JSON.stringify(mine), `Ctrl+Z didn't take back the chat's change: ${what}`);
    assert(afterUndo.said === "Undo took back a change the chat had just made, before it showed here. Redo puts it back.", `the dock doesn't say Undo took back the chat's change: ${what}`);
    assert(afterUndo.redo, `Redo is off after Undo took back the chat's change: ${what}`);
    assert(disk.includes("title-chat"), `Ctrl+Y didn't bring back the chat's change, and nothing in the app can: ${what}`);
    assert(dock.includes("title-chat"), `the dock doesn't draw the chat's change after Ctrl+Y: ${what}`);
    // Redo put the change back, so "Undo took back … Redo puts it back." is done with and goes (pp-082-redo-pin).
    assert(afterRedo === "", `after Ctrl+Y the dock still says ${JSON.stringify(afterRedo)}: ${what}`);
    assert(errors.length === 0, errors.join(" | "));
    return what;
  } finally {
    await ctx.close();
  }
}

await browser.close();
console.log(`${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
