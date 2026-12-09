// Headless checks that the Edit dock's Undo and Redo buttons offer exactly what Ctrl+Z and Ctrl+Y do, in the light
// and the dark theme, driven through the browser preview. Undo is on when the engine's last answer said Undo can go
// back (can_undo, in every answer about the edit); Redo is on while Redo has a step to save:
//   - a film opened with an earlier edit kept from before (?edit=kept): Undo is on before any change, and its click
//     puts that edit back; then Undo is off, and Ctrl+Z says Nothing to undo and changes nothing; Redo is on, and
//     Ctrl+Y brings the edit back, after which Redo is off;
//   - Nothing to undo is said in the status bar, for a few seconds, and never in the dock (0.9.0; the dock said it
//     until the edit changed, 0.8.2, and before that for good): not after Redo (its button) or a change by hand either;
//     a note Undo didn't make (the chat's) stays through a change;
//   - the chat writes a film's first edit (?edit=none): Undo stays off, and Ctrl+Z says Nothing to undo and
//     changes nothing; a change by hand turns Undo on, and its Undo turns it off again;
//   - Undo is on but the film's kept edits went behind the app's back: Ctrl+Z says Nothing to undo, and Undo
//     turns off (the dock reads the edit again and takes the engine's answer);
//   - Redo is taken away by a new change and by the chat's change, and Ctrl+Y then changes nothing;
//   - the chat writes the edit as it already is (its fields in another order too): no new revision, no Undo step,
//     and no "The chat changed the edit";
//   - the Transcript panel cuts a word from a talk edit with no kept version (?edit=talk): the dock's Undo turns
//     on; the panel's own Undo puts the edit back, and the dock's Undo turns off, and Ctrl+Z says Nothing to undo
//     (the dock takes the engine's answer from the panel's saves, not "another writer saved, so Undo");
//   - another program has the newest kept edit open: Undo changes nothing, and the dock says all the engine said,
//     "close it, then press Undo again" too; once it is closed, Undo goes back.
//   - the edit before a change can't be kept as an earlier version (Windows refuses new files in edit\.versions, 0.8.2):
//     the dock says so, whole, after the chat's change, after your own change, and with a refused change; Undo is on, and
//     after the chat's change Ctrl+Z goes back to your own last change.
// Before this, the Undo button stayed off on opening a film with kept edits (Ctrl+Z went back), stayed on after
// Nothing to undo, and came on after the chat wrote a film's first edit.
// Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/undo.e2e.mjs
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

/** The studio in `theme` with the Director and the Edit timeline open, the preview's film at `query`. */
async function open(theme, query = "", docks = ["director", "edit"]) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript(([t, docks]) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: docks, manual: docks }, onboarded: true }));
  }, [theme, docks]);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(`${URL0}${query}`);
  await page.waitForFunction(() => window.__rwPreview?.timelineCalls().some((c) => c.cmd === "timeline_get"), null, { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}

const UNDO = '[data-dock="edit"] button[aria-label^="Undo (Ctrl+Z)"]';
const REDO = '[data-dock="edit"] button[aria-label^="Redo (Ctrl+Y)"]';
/** Whether the dock's Undo and Redo can be pressed. */
const buttons = (page) =>
  page.evaluate(([u, r]) => ({ undo: !document.querySelector(u)?.disabled, redo: !document.querySelector(r)?.disabled }), [UNDO, REDO]);
/** Waits until Undo and Redo are as `want` says (either left out: not checked). */
async function buttonsAre(page, want, what) {
  try {
    await page.waitForFunction(
      ([u, r, w]) => (w.undo === undefined || !document.querySelector(u)?.disabled === w.undo) && (w.redo === undefined || !document.querySelector(r)?.disabled === w.redo),
      [UNDO, REDO, want],
      { timeout: 2000 },
    );
  } catch {
    const b = await buttons(page);
    throw new Error(`${what}: Undo is ${b.undo ? "on" : "off"} and Redo ${b.redo ? "on" : "off"}; want ${want.undo === undefined ? "" : `Undo ${want.undo ? "on" : "off"}`}${want.undo !== undefined && want.redo !== undefined ? " and " : ""}${want.redo === undefined ? "" : `Redo ${want.redo ? "on" : "off"}`}`);
  }
}
/** The edit as the pretend disk holds it, as text; its revision. */
const disk = (page) => page.evaluate(() => JSON.stringify(window.__rwPreview.timeline()));
const rev = (page) => page.evaluate(() => window.__rwPreview.timelineRevision());
/** What the dock says under its toolbar. */
const said = (page) => page.evaluate(() => document.querySelector('[data-dock="edit"] .ednote')?.textContent?.trim() ?? "");
/** What the status bar says for a few seconds (Undo's answers, 0.9.0). */
const NOTICE = "footer.sb .notice";
const notice = (page) => page.evaluate((s) => document.querySelector(s)?.textContent?.trim() ?? "", NOTICE);
/** A key in the dock's timeline (where Ctrl+Z and Ctrl+Y act). */
async function key(page, combo) {
  await page.locator(".edtl").focus();
  await page.keyboard.press(combo);
}
/** Waits until the revision is no longer `r`, then a moment for the dock to settle. */
async function changed(page, r) {
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, r, { timeout: 5000 });
  await page.waitForTimeout(200);
}
/** Ctrl+Z with nothing to undo: the status bar says so, the dock doesn't, and the edit stays as it was. */
async function nothingToUndo(page, what) {
  const before = await disk(page);
  const r = await rev(page);
  // An earlier Nothing to undo still in the status bar goes first, so the one read below is this Ctrl+Z's.
  await page.waitForFunction((s) => !/^Nothing to undo/.test(document.querySelector(s)?.textContent?.trim() ?? ""), NOTICE, { timeout: 10000 });
  await key(page, "Control+z");
  await page.waitForFunction((s) => /^Nothing to undo/.test(document.querySelector(s)?.textContent?.trim() ?? ""), NOTICE, { timeout: 2000 }).catch(() => {});
  const s = await notice(page);
  assert(/^Nothing to undo/.test(s), `${what}: after Ctrl+Z the status bar says ${JSON.stringify(s)}`);
  assert(!/Nothing to undo/.test(await said(page)), `${what}: the dock says ${JSON.stringify(await said(page))}`);
  assert((await disk(page)) === before && (await rev(page)) === r, `${what}: Ctrl+Z changed the edit`);
}
/** Delete `id` by hand and wait for the save. */
async function deleteItem(page, id) {
  const r = await rev(page);
  await page.locator(`[data-item="${id}"]`).click();
  await page.keyboard.press("Delete");
  await changed(page, r);
}
const titleText = (page) => page.evaluate(() => window.__rwPreview.timeline()?.tracks.flatMap((t) => t.items).find((i) => i.id === "title-1")?.text ?? null);

for (const theme of ["light", "dark"]) {
  await check(`${theme}: a film opened with an earlier edit kept: Undo is on before any change and puts it back; then Undo is off and Ctrl+Z says Nothing to undo; Redo brings the edit back and goes off`, async () => {
    const { page, ctx, errors } = await open(theme, "?edit=kept");
    try {
      await page.waitForSelector('[data-item="clip-1"]', { timeout: 10000 });
      await buttonsAre(page, { undo: true, redo: false }, "opened with an earlier edit kept");
      // Redo is off, and Ctrl+Y does nothing.
      const now = await disk(page);
      await key(page, "Control+y");
      await page.waitForTimeout(400);
      assert((await disk(page)) === now, "Ctrl+Y changed the edit while Redo was off");
      await page.locator(UNDO).click({ timeout: 3000 });
      await page.waitForFunction(() => window.__rwPreview.timeline()?.tracks.flatMap((t) => t.items).find((i) => i.id === "title-1")?.text === "Shelf Reset, first cut", null, { timeout: 3000 });
      await buttonsAre(page, { undo: false, redo: true }, "after Undo back to the kept edit");
      await page.screenshot({ path: join(SHOTS, `undo-kept-${theme}.png`) });
      await nothingToUndo(page, "with the kept edit put back");
      await buttonsAre(page, { undo: false, redo: true }, "after Nothing to undo");
      const r = await rev(page);
      await key(page, "Control+y");
      await changed(page, r);
      assert((await titleText(page)) === "Shelf Reset Basics", `Ctrl+Y left title-1 reading ${JSON.stringify(await titleText(page))}`);
      assert((await disk(page)) === now, "Ctrl+Y did not bring back the edit as it was");
      await buttonsAre(page, { undo: true, redo: false }, "after Redo");
      assert(errors.length === 0, errors.join(" | "));
      return "Undo on at open, its click put back \"Shelf Reset, first cut\"; then Undo off with Nothing to undo; Redo brought the edit back and went off, Undo on again";
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: Nothing to undo is said in the status bar, and the dock doesn't say it after Redo (its button) or a change by hand; a note Undo didn't make stays through a change`, async () => {
    const { page, ctx, errors } = await open(theme, "?edit=kept");
    try {
      await page.waitForSelector('[data-item="clip-1"]', { timeout: 10000 });
      const back = async (what) => {
        await page.locator(UNDO).click({ timeout: 3000 });
        await page.waitForFunction(() => window.__rwPreview.timeline()?.tracks.flatMap((t) => t.items).find((i) => i.id === "title-1")?.text === "Shelf Reset, first cut", null, { timeout: 3000 });
        await nothingToUndo(page, what);
      };
      await back("with the kept edit put back");
      let r = await rev(page);
      await page.locator(REDO).click({ timeout: 3000 });
      await changed(page, r);
      assert((await titleText(page)) === "Shelf Reset Basics", `Redo left title-1 reading ${JSON.stringify(await titleText(page))}`);
      await buttonsAre(page, { undo: true, redo: false }, "after Redo");
      await page.waitForTimeout(300);
      assert(!/Nothing to undo/.test(await said(page)), `after Redo brought the edit back, the dock still says ${JSON.stringify(await said(page))}`);
      await page.screenshot({ path: join(SHOTS, `undo-note-after-redo-${theme}.png`) });
      await back("after Undo again");
      const id = await page.evaluate(() => window.__rwPreview.timeline()?.tracks.flatMap((t) => t.items).find((i) => i.kind === "clip")?.id);
      assert(id, "the kept edit has no clip to delete");
      await deleteItem(page, id);
      await buttonsAre(page, { undo: true }, "after a change by hand");
      await page.waitForTimeout(300);
      assert(!/Nothing to undo/.test(await said(page)), `after a change by hand, the dock still says ${JSON.stringify(await said(page))}`);
      // The chat's note isn't Undo's: a change by hand leaves it.
      const tl = await page.evaluate(() => window.__rwPreview.timeline());
      tl.tracks.flatMap((t) => t.items).find((i) => i.id === "title-1").text = "Shelf Reset, by the chat";
      await page.evaluate((tl) => window.__rwPreview.chatWritesTimeline(tl), tl);
      await page.waitForFunction(() => /^The chat changed the edit/.test(document.querySelector('[data-dock="edit"] .ednote')?.textContent?.trim() ?? ""), null, { timeout: 3000 });
      const chatSaid = await said(page);
      const next = await page.evaluate(() => window.__rwPreview.timeline()?.tracks.flatMap((t) => t.items).find((i) => i.kind === "clip")?.id);
      await deleteItem(page, next);
      await page.waitForTimeout(300);
      assert((await said(page)) === chatSaid, `a change by hand took away the chat's note: the dock says ${JSON.stringify(await said(page))}`);
      assert(errors.length === 0, errors.join(" | "));
      return "Nothing to undo said in the status bar twice, and the dock clear of it after Redo brought the edit back and after a clip was deleted by hand; the chat's note stayed through the next change";
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the chat writes a film's first edit: Undo stays off and Ctrl+Z says Nothing to undo; a change by hand turns it on, and its Undo off again`, async () => {
    const { page, ctx, errors } = await open(theme, "?edit=none");
    try {
      await page.waitForSelector('[data-dock="edit"] .edempty', { timeout: 10000 });
      const first = {
        version: 1, fps: 30, width: 1920, height: 1080, sample_rate: 48000, markers: [],
        tracks: [
          { id: "V1", kind: "video", name: "V1", muted: false, locked: false, items: [0, 1].map((k) => ({ id: `c-${k + 1}`, kind: "clip", source: "out/clips/01-doors-open.mp4", in: 0, out: 4, at: k * 4, speed: 1, volume_db: 0, muted: false, link: null, transition_in: null, effects: {} })) },
          { id: "A1", kind: "audio", name: "A1", muted: false, locked: false, items: [] },
        ],
      };
      await page.evaluate((tl) => window.__rwPreview.chatWritesTimeline(tl), first);
      await page.waitForSelector('[data-item="c-2"]', { timeout: 5000 });
      await page.waitForFunction(() => /The chat changed the edit/.test(document.querySelector('[data-dock="edit"] .ednote')?.textContent ?? ""), null, { timeout: 3000 });
      await buttonsAre(page, { undo: false, redo: false }, "after the chat wrote the film's first edit");
      await page.screenshot({ path: join(SHOTS, `undo-first-by-chat-${theme}.png`) });
      await nothingToUndo(page, "after the chat's first edit");
      await buttonsAre(page, { undo: false }, "after Nothing to undo");
      await deleteItem(page, "c-2");
      await buttonsAre(page, { undo: true, redo: false }, "after a change by hand");
      await key(page, "Control+z");
      await page.waitForSelector('[data-item="c-2"]', { timeout: 3000 });
      await buttonsAre(page, { undo: false, redo: true }, "after Undo back to the chat's first edit");
      assert(errors.length === 0, errors.join(" | "));
      return "Undo off after the chat's first edit and Ctrl+Z said Nothing to undo; on after a delete; off again once that was undone";
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: Undo is on but the kept edits went behind the app's back: pressing it says Nothing to undo and Undo turns off`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await page.waitForSelector('[data-item="clip-2"]', { timeout: 10000 });
      await buttonsAre(page, { undo: false, redo: false }, "opened with no kept edit");
      await deleteItem(page, "clip-2");
      await buttonsAre(page, { undo: true }, "after a delete");
      const before = await disk(page);
      await page.evaluate(() => window.__rwPreview.versionsLost());
      await page.locator(UNDO).click({ timeout: 3000 });
      await page.waitForFunction((s) => /^Nothing to undo/.test(document.querySelector(s)?.textContent?.trim() ?? ""), NOTICE, { timeout: 2000 });
      assert(!/Nothing to undo/.test(await said(page)), `the dock says ${JSON.stringify(await said(page))}`);
      await buttonsAre(page, { undo: false }, "after Nothing to undo");
      assert((await disk(page)) === before, "the refused Undo changed the edit");
      assert(!(await page.locator('[data-item="clip-2"]').count()), "clip-2 came back though Undo was refused");
      assert(errors.length === 0, errors.join(" | "));
      return "Undo said Nothing to undo and turned off; the edit stayed as it was";
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: Redo goes with a new change and with the chat's change, and Ctrl+Y then changes nothing`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await page.waitForSelector('[data-item="clip-2"]', { timeout: 10000 });
      await deleteItem(page, "clip-2");
      let r = await rev(page);
      await key(page, "Control+z");
      await changed(page, r);
      await buttonsAre(page, { undo: false, redo: true }, "after Undo");
      // A new change: Redo goes.
      await deleteItem(page, "clip-3");
      await buttonsAre(page, { undo: true, redo: false }, "after a new change");
      let now = await disk(page);
      await key(page, "Control+y");
      await page.waitForTimeout(400);
      assert((await disk(page)) === now, "Ctrl+Y changed the edit after a new change took Redo away");
      // Undo that change, then the chat changes the edit: Redo goes again.
      r = await rev(page);
      await key(page, "Control+z");
      await changed(page, r);
      await buttonsAre(page, { redo: true }, "after Undo of the new change");
      r = await rev(page);
      await page.evaluate(() => window.__rwPreview.chatEditsTimeline());
      await changed(page, r);
      await page.waitForSelector('[data-item="title-chat"]', { timeout: 3000 });
      await buttonsAre(page, { undo: true, redo: false }, "after the chat's change");
      now = await disk(page);
      await key(page, "Control+y");
      await page.waitForTimeout(400);
      assert((await disk(page)) === now, "Ctrl+Y changed the edit after the chat's change took Redo away");
      assert(errors.length === 0, errors.join(" | "));
      return "Redo off after a new change and after the chat's change; Ctrl+Y changed nothing either time";
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the chat writes the edit as it already is: no new revision, no Undo step, no "The chat changed the edit"`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await page.waitForSelector('[data-item="clip-2"]', { timeout: 10000 });
      await buttonsAre(page, { undo: false }, "opened with no kept edit");
      const r = await rev(page);
      const calls = await page.evaluate(() => window.__rwPreview.timelineCalls().length);
      // The same edit, and the same edit with every object's fields in reverse order (as the engine writes fields
      // in one order whatever order they came in).
      const back = await page.evaluate(() => {
        const p = window.__rwPreview;
        const flip = (x) => (Array.isArray(x) ? x.map(flip) : x && typeof x === "object" ? Object.fromEntries(Object.entries(x).reverse().map(([k, v]) => [k, flip(v)])) : x);
        return [p.chatWritesTimeline(p.timeline()), p.chatWritesTimeline(flip(p.timeline()))];
      });
      assert(back[0] === r && back[1] === r, `the same edit written again got revisions ${back.join(", ")}, not ${r}`);
      await page.waitForTimeout(600);
      assert((await rev(page)) === r, "the edit's revision changed");
      assert(!(await page.evaluate(() => window.__rwPreview.timelineCanUndo())), "the same edit written again made an Undo step");
      assert(!/The chat changed the edit/.test(await said(page)), `the dock says ${JSON.stringify(await said(page))}`);
      assert((await page.evaluate(() => window.__rwPreview.timelineCalls().length)) === calls, "the dock read the edit again");
      await buttonsAre(page, { undo: false }, "after the chat wrote the same edit");
      assert(errors.length === 0, errors.join(" | "));
      return `revision ${r} kept, no Undo step, nothing said, no read`;
    } finally {
      await ctx.close();
    }
  });
}

// Another program has the newest kept edit open (rw_studio::timeline stops Undo there rather than skip it): the
// dock says all the engine said, the fix too, so the user knows to close it and press Undo again.
const HELD_WHY = "The earlier edit (edit\\.versions\\timeline-1.json) is there, but another program has it open.";
const HELD_FIX = "Close the program that has it open, then press Undo again. Undo doesn't skip it, so your edits stay in order.";
for (const theme of ["light", "dark"]) {
  await check(`${theme}: another program has the newest kept edit open: Undo changes nothing, and the dock says why and to close it and press Undo again, all of it showing; once it is closed, Undo goes back`, async () => {
    const { page, ctx, errors } = await open(theme, "?edit=kept");
    try {
      await page.waitForSelector('[data-item="clip-1"]', { timeout: 10000 });
      await buttonsAre(page, { undo: true, redo: false }, "opened with an earlier edit kept");
      const before = await disk(page);
      const r0 = await rev(page);
      await page.evaluate(() => window.__rwPreview.holdVersion(true));
      await page.locator(UNDO).click({ timeout: 3000 });
      await page.waitForFunction(() => /^Undo can't open the earlier edit/.test(document.querySelector('[data-dock="edit"] .ednote')?.textContent?.trim() ?? ""), null, { timeout: 3000 });
      await page.waitForTimeout(300);
      const s = await said(page);
      assert(s === `Undo can't open the earlier edit. ${HELD_WHY} ${HELD_FIX}`, `the dock says ${JSON.stringify(s)}`);
      const cut = await page.evaluate(() => {
        const g = document.querySelector('[data-dock="edit"] .ednote .grow');
        return g.scrollWidth > g.clientWidth + 1 || g.scrollHeight > g.clientHeight + 1;
      });
      assert(!cut, "the dock's note is cut short");
      assert((await disk(page)) === before && (await rev(page)) === r0, "the refused Undo changed the edit");
      await buttonsAre(page, { undo: true, redo: false }, "after Undo stopped at the open edit");
      const dock = await page.locator('[data-dock="edit"]').boundingBox();
      await page.screenshot({ path: join(SHOTS, `undo-held-${theme}.png`), clip: { x: dock.x, y: dock.y, width: dock.width, height: Math.min(200, dock.height) } });
      // Closed: the same Undo goes back.
      await page.evaluate(() => window.__rwPreview.holdVersion(false));
      await page.locator(UNDO).click({ timeout: 3000 });
      await page.waitForFunction(() => window.__rwPreview.timeline()?.tracks.flatMap((t) => t.items).find((i) => i.id === "title-1")?.text === "Shelf Reset, first cut", null, { timeout: 3000 });
      await buttonsAre(page, { undo: false, redo: true }, "after Undo, the other program closed");
      assert(errors.length === 0, errors.join(" | "));
      return "the dock said why and what to do, whole; Undo went back once the edit was closed";
    } finally {
      await ctx.close();
    }
  });
}

// pp-082-kept-before-chat (0.8.2): when the edit before a change should be kept as an earlier version and Windows
// refuses new files in edit\.versions, the engine holds it (Undo still goes back to it) and the dock says so.
const NOT_KEPT_CHAT =
  "Your edit from before the chat's change couldn't be kept in edit\\.versions: Windows did not allow it. Undo still goes back to it until you close Reelwright.";
const NOT_KEPT_SAVE =
  "Your edit from before this change couldn't be kept in edit\\.versions: Windows did not allow it. Undo still goes back to it until you close Reelwright.";
/** The dock's note, once it starts with `start`. */
async function noteStarting(page, start) {
  await page.waitForFunction((s) => (document.querySelector('[data-dock="edit"] .ednote')?.textContent?.trim() ?? "").startsWith(s), start, { timeout: 3000 }).catch(() => {});
  await page.waitForTimeout(300);
  return said(page);
}
/** Whether the dock's note is cut short (it must show whole). */
const noteCut = (page) =>
  page.evaluate(() => {
    const g = document.querySelector('[data-dock="edit"] .ednote .grow');
    return !g || g.scrollWidth > g.clientWidth + 1 || g.scrollHeight > g.clientHeight + 1;
  });
const titles = (page) => page.evaluate(() => window.__rwPreview.timeline()?.tracks.flatMap((t) => t.items).filter((i) => i.kind === "title").map((i) => i.id) ?? []);

for (const theme of ["light", "dark"]) {
  await check(`${theme}: the chat changes the edit and the edit before it can't be kept: the dock says so, whole, and Undo takes the chat's change back to your own last change`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await page.waitForSelector('[data-item="title-2"]', { timeout: 10000 });
      await deleteItem(page, "title-2");
      const mine = await titles(page);
      await page.evaluate(() => window.__rwPreview.versionsRefused(true));
      const r = await rev(page);
      await page.evaluate(() => window.__rwPreview.chatEditsTimeline());
      await changed(page, r);
      const s = await noteStarting(page, "The chat changed the edit");
      assert(s === `The chat changed the edit. It now shows that version; your selection is kept. ${NOT_KEPT_CHAT}`, `the dock says ${JSON.stringify(s)}`);
      assert(!(await noteCut(page)), "the dock's note is cut short");
      await buttonsAre(page, { undo: true, redo: false }, "after the chat's change");
      const dock = await page.locator('[data-dock="edit"]').boundingBox();
      await page.screenshot({ path: join(SHOTS, `undo-not-kept-chat-${theme}.png`), clip: { x: dock.x, y: dock.y, width: dock.width, height: Math.min(200, dock.height) } });
      const r2 = await rev(page);
      await key(page, "Control+z");
      await changed(page, r2);
      const back = await titles(page);
      assert(JSON.stringify(back) === JSON.stringify(mine), `after Ctrl+Z the edit has titles ${back.join(", ")}, not your own last change's ${mine.join(", ")}`);
      assert(errors.length === 0, errors.join(" | "));
      return `said whole; Ctrl+Z went back to ${mine.join(", ")}`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: your change whose earlier edit can't be kept: the dock says so, and Undo is on`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await page.waitForSelector('[data-item="title-2"]', { timeout: 10000 });
      await page.evaluate(() => window.__rwPreview.versionsRefused(true));
      await deleteItem(page, "title-2");
      const s = await noteStarting(page, "Your edit from before");
      assert(s === NOT_KEPT_SAVE, `the dock says ${JSON.stringify(s)}`);
      assert(!(await noteCut(page)), "the dock's note is cut short");
      await buttonsAre(page, { undo: true, redo: false }, "after your change");
      assert(errors.length === 0, errors.join(" | "));
      return "said";
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: your change is refused because the chat changed the edit first, and the edit before the chat's change couldn't be kept: the dock says both`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await page.waitForSelector('[data-item="title-2"]', { timeout: 10000 });
      await page.evaluate(() => window.__rwPreview.versionsRefused(true));
      // The chat writes, and the watcher hasn't looked yet: your next change carries the old revision.
      await page.evaluate(() => window.__rwPreview.chatEditsTimeline(undefined, "Added by the chat", true));
      await page.locator('[data-item="title-2"]').click();
      await page.keyboard.press("Delete");
      const s = await noteStarting(page, "The edit changed since you opened it");
      assert(s === `The edit changed since you opened it, so your last change was not saved. It now shows the newest version. ${NOT_KEPT_CHAT}`, `the dock says ${JSON.stringify(s)}`);
      assert(!(await noteCut(page)), "the dock's note is cut short");
      assert((await titles(page)).includes("title-chat"), "the dock's edit isn't the chat's");
      assert(errors.length === 0, errors.join(" | "));
      return "both said";
    } finally {
      await ctx.close();
    }
  });
}

// The Transcript panel and the Edit dock open on the same edit: the panel's saves reach the dock with the engine's
// can_undo, and the dock's Undo follows it.
for (const theme of ["light", "dark"]) {
  await check(`${theme}: the Transcript panel's cut turns the dock's Undo on; the panel's Undo puts the edit back, the dock's Undo goes off, and Ctrl+Z says Nothing to undo`, async () => {
    const { page, ctx, errors } = await open(theme, "?edit=talk", ["edit", "transcript"]);
    try {
      // On first run the row starts folded to its docks' headers when it doesn't fit beside the Edit band
      // under the picture (tests/layout.e2e.mjs): a click on the Transcript dock's name opens it.
      await page.locator('.dockrow [data-dock="transcript"] .dh > span').first().click({ timeout: 20000 });
      await page.waitForSelector(".dockrow:not(.folded)", { timeout: 2000 });
      await page.waitForSelector("[data-transcript]", { timeout: 20000 });
      // The sample film opens at 1:48, past the talk edit: go to its start, where the take is.
      await page.waitForTimeout(800);
      await page.keyboard.press("Home");
      await page.waitForSelector("[data-transcript] .tw", { timeout: 20000 });
      await buttonsAre(page, { undo: false, redo: false }, "the talk edit opened with no kept version");
      const before = await disk(page);
      const r0 = await rev(page);
      // A word cut in the panel, as a user does: click it, Delete.
      await page.locator("[data-transcript] .tw").nth(3).click();
      await page.keyboard.press("Delete");
      await changed(page, r0);
      await page.waitForSelector("[data-cut-notice] button", { timeout: 3000 });
      await buttonsAre(page, { undo: true, redo: false }, "after the panel's cut");
      // The panel's own Undo.
      await page.click("[data-cut-notice] button");
      await page.waitForFunction(() => document.querySelector("[data-cut-notice]")?.textContent?.includes("Undone"), null, { timeout: 3000 });
      assert((await disk(page)) === before && (await rev(page)) === r0, "the panel's Undo did not put back the edit as it was");
      await buttonsAre(page, { undo: false }, "after the panel's Undo");
      await page.screenshot({ path: join(SHOTS, `undo-transcript-${theme}.png`) });
      await nothingToUndo(page, "after the panel's Undo");
      await buttonsAre(page, { undo: false }, "after Nothing to undo");
      assert(errors.length === 0, errors.join(" | "));
      return "the dock's Undo on after the panel's cut, off after the panel's Undo, and Ctrl+Z said Nothing to undo";
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
