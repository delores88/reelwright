// Headless checks of Undo and Redo racing the film's chat in the Edit dock, in the light and the dark theme, driven
// through the browser preview. Each check says what should happen; at 0.8.1 (trial/081b d265270) the ones marked
// RACE fail, which is the reproduction (0.8.2 row tu-082-undo-races). The rest show a feared race doesn't happen.
//   - RACE, Redo behind a refused save: two Undos, then Ctrl+Y; while that Redo's save is on its way, the chat
//     changes the edit, and Ctrl+Y is pressed again. The first Redo's save is refused (the chat's change came
//     first) and the dock says it now shows the newest version. The second Redo should be dropped with it (its step
//     was built on the same old state); it isn't: it saves over the chat's change just after the dock said it
//     shows the newest version (Undo can still bring the chat's change back).
//   - Redo while the chat's change is read in: the first Redo's save is accepted, the chat changes the edit after
//     it, and Ctrl+Y is pressed again before the dock has read the chat's change. The dock ends on the chat's
//     change, as on disk, says the edit changed, and Redo is off (the second Redo's save carries the old base, so
//     it is refused).
//   - RACE, Undo before the watcher reports: a change by hand, then the chat changes the edit and Ctrl+Z is pressed
//     before the watcher (every 0.5 s in the app) has told the dock. The engine's Undo takes back the chat's change,
//     which the dock never showed. Redo should bring the chat's change back; it saves the dock's own edit instead,
//     so the chat's change is gone and nothing in the app can bring it back.
// Saves are slowed or held in the preview by wrapping its IPC, so each race happens every run; in the app the
// windows are the time a save takes (milliseconds) and the watcher's half second.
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
 * Every timeline_save waits `ms` on the way: "before" the preview's engine takes it (so the chat can write first), or
 * "after" (accepted, but the dock hears late). `ms` 0 takes the wait away.
 */
const slowSaves = (page, ms, when = "before") =>
  page.evaluate(([ms, when]) => {
    const w = window.__TAURI_INTERNALS__;
    w.__rwInner ??= w.invoke;
    const inner = w.__rwInner;
    const wait = () => new Promise((r) => setTimeout(r, ms));
    w.invoke = !ms ? inner : async (cmd, args, o) => {
      if (cmd !== "timeline_save") return inner(cmd, args, o);
      if (when === "before") await wait();
      const r = await inner(cmd, args, o);
      if (when === "after") await wait();
      return r;
    };
  }, [ms, when]);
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

  await check(`${theme}: RACE: Ctrl+Z before the watcher reports the chat's change takes it back, and Ctrl+Y brings it back`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await deleteItem(page, "title-2");
      const mine = await onDisk(page);
      // The chat changes the edit; the watcher hasn't told the dock yet (`silent`).
      await page.evaluate(() => window.__rwPreview.chatEditsTimeline(undefined, "Added by the chat", true));
      const theirs = await onDisk(page);
      assert(theirs.includes("title-chat"), "the chat's change didn't reach the disk");
      let r = await rev(page);
      await key(page, "Control+z");
      await changed(page, r);
      const afterUndo = { disk: await onDisk(page), dock: await drawn(page), said: await said(page) };
      await page.screenshot({ path: join(SHOTS, `race-undo-unseen-${theme}.png`) });
      r = await rev(page);
      await key(page, "Control+y");
      await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, r, { timeout: 2000 }).catch(() => {});
      await quiet(page);
      const disk = await onDisk(page);
      const what = `before Ctrl+Z the dock drew ${mine.join(", ")} and the disk held ${theirs.join(", ")}; after Ctrl+Z the disk holds ${afterUndo.disk.join(", ")}, the dock draws ${afterUndo.dock.join(", ") || "no titles"} and says ${JSON.stringify(afterUndo.said)}; after Ctrl+Y the disk holds ${disk.join(", ")}`;
      assert(JSON.stringify(afterUndo.disk) === JSON.stringify(mine), `Ctrl+Z didn't take back the chat's change: ${what}`);
      assert(disk.includes("title-chat"), `Ctrl+Y didn't bring back the chat's change, and nothing in the app can: ${what}`);
      assert(errors.length === 0, errors.join(" | "));
      return what;
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
