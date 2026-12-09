// Headless checks of Delete in the Library (0.8.1, pp-recycle-stop), on the preview's sample Library.
// The films of a delete go to the Recycle Bin one at a time, and the host checks for a stop before each one
// (rw_studio library_recycle_batch_confirmed; preview/slice3.ts answers as it does, each film held for the check):
// - Keep the rest, pressed while several films move, stops before the next film: the one being moved finishes,
//   the films after it stay in the Library, and the notice says how many went.
// - Keep it before Move forgets the delete: nothing moves.
// - A single film's delete keeps Keep it locked while the film moves: there is no next film to stop before.
// - A delete of several films nobody stops moves them all.
// - The film open here is closed only when the delete gets to it (0.8.2): Keep the rest before it leaves it open,
//   and it stays open while the films before it move, then goes in its turn. Keep the rest pressed while the delete
//   waits for it to close ends the wait at once, and the word to close it, if it comes after, leaves it open.
// Esc and the dialog's × never stop a running delete.
// A film put back from the Recycle Bin that the Library couldn't return (0.8.3, lead-083-bin-restore) gets a plain
// notice saying where it is and what to do: one for a taken name, one for a move that failed. Neither is red.
// A film put back in Explorer shows when the app window comes back (focus), without a click: the same scan as Refresh,
// at most one every few seconds, none while another runs, and the other films keep their cards (nothing redrawn).
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/library.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: none saved, so dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "library");
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });

const results = [];
let failed = 0;
async function check(name, fn) {
  try {
    // Each check starts with no dialog open: one that failed part way can leave a delete still moving its films,
    // which would then count against the next check.
    if (await dialog.count()) await settled();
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
const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "library", mode: "manual", onboarded: true }));
}, process.env.RW_THEME ?? null);
await page.goto(URL0);
await page.waitForSelector(".pgrid div.pc .nm", { timeout: 30000 });

/* ------------------------------------------------------------ helpers */

const cards = page.locator(".pgrid div.pc");
const names = () => page.locator(".pgrid div.pc .nm").allInnerTexts();
const dialog = page.locator('[role="dialog"]');
const keep = dialog.locator("[data-confirm-keep]");
const move = dialog.locator(".pbn");
// The dialog's ×, by its place: while the action goes ahead its label says it closes by itself (0.8.1), so a
// locator by "Close (Esc)" would find nothing then.
const close = dialog.locator(".dt button.ib");
const note = dialog.locator("[data-confirm-stop]");
const notice = () => page.locator("footer.sb .notice").first().innerText({ timeout: 1000 }).catch(() => "");
const recycled = () => page.evaluate(() => window.__rwPreview.recycled());
const hold = (ms) => page.evaluate((ms) => window.__rwPreview.recycleHold(ms), ms);

/** Selects the last `n` films in the grid (the first ones include a film being made, which can't be deleted) and
 *  presses Delete; returns their names, in the Library's order. */
async function deleteLast(n) {
  await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
  const all = await names();
  const from = all.length - n;
  const picked = all.slice(from);
  assert(from >= 0, `the Library shows ${all.length} films, not ${n}`);
  for (let i = 0; i < n; i++) await cards.nth(from + i).click({ modifiers: i ? ["Control"] : [] });
  await page.keyboard.press("Delete");
  await dialog.waitFor({ timeout: 5000 });
  return picked;
}
/** The film open here, as the title bar's Back to button names it in the Library ("" with no film open). */
const backTo = async () => ((await page.locator("[data-back]").count()) ? (await page.locator("[data-back] b").innerText()).trim() : "");
/** Opens the last film in the grid, or the one `back` from the end (double-click), then comes back to the Library
 *  (Ctrl+L) with it open. */
async function openLast(back = 1) {
  await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
  const all = await names();
  const name = all.at(-back);
  await cards.nth(all.length - back).dblclick();
  await page.waitForFunction(() => !document.querySelector(".pgrid"), null, { timeout: 10000 });
  await page.keyboard.press("Control+l");
  await page.waitForSelector(".pgrid div.pc .nm", { timeout: 10000 });
  await page.locator("[data-back]").waitFor({ timeout: 5000 });
  assert((await backTo()) === name, `the title bar says Back to ${JSON.stringify(await backTo())}, not ${name}`);
  return name;
}
/**
 * Holds the page's copy of the delete's word to close the film open here, as a close still on its way does: every
 * event reaches the page through __TAURI_INTERNALS__.callbacks (the installed app's and the preview's alike), so its
 * get hands back a stand-in that keeps the word until letGo(). Nothing else is held.
 */
const holdCloseWord = () =>
  page.evaluate(() => {
    const map = window.__TAURI_INTERNALS__.callbacks;
    window.__rwHeld = [];
    map.get = function (id) {
      const cb = Map.prototype.get.call(this, id);
      return cb && ((data) => (data?.event === "library-recycle-closing" ? window.__rwHeld.push(() => cb(data)) : cb(data)));
    };
  });
const heldWords = () => page.evaluate(() => window.__rwHeld?.length ?? 0);
/** Hands over the held words and stops holding. */
const letGo = () =>
  page.evaluate(() => {
    delete window.__TAURI_INTERNALS__.callbacks.get;
    for (const f of (window.__rwHeld ?? []).splice(0)) f();
  });
/** Waits until the dialog has gone and the Library has been read again. */
async function settled() {
  await dialog.waitFor({ state: "detached", timeout: 15000 });
  await page.waitForTimeout(400);
}

/* ------------------------------------------------------------ checks */

await check("Keep the rest, pressed while several films move, stops before the next film, and the rest stay in the Library", async () => {
  await hold(900);
  const before = (await recycled()).length;
  const picked = await deleteLast(4);
  const title = (await dialog.locator(".dt").innerText()).trim();
  assert(/Delete 4 films\?/.test(title), `the dialog asks ${JSON.stringify(title)}`);
  assert((await keep.innerText()).trim() === "Keep it" && (await keep.isEnabled()), "Keep it is not offered before Move");
  assert(!(await note.count()), "the stop note shows before anything moves");
  await move.click();
  // Moving: Keep it now says what it stops, and the dialog says how.
  await page.waitForFunction(() => /Keep the rest/.test(document.querySelector("[data-confirm-keep]")?.textContent ?? ""), null, { timeout: 2000 });
  assert(await keep.isEnabled(), "Keep the rest is disabled while the films move");
  const said = (await note.innerText()).trim();
  assert(/stops before the next film/.test(said) && /stay in the Library/.test(said), `the dialog says ${JSON.stringify(said)}`);
  assert(!(await close.isEnabled()), "the × can be pressed while the films move");
  await page.keyboard.press("Escape");
  await page.waitForTimeout(150);
  assert(await dialog.count(), "Esc closed the dialog while the films moved");
  await page.waitForTimeout(250);
  await keep.click();
  await page.waitForFunction(() => /Stopping/.test(document.querySelector("[data-confirm-keep]")?.textContent ?? ""), null, { timeout: 1000 });
  assert(!(await keep.isEnabled()), "Stopping… can be pressed again");
  const stopping = (await note.innerText()).trim();
  assert(/^Stopping before the next film\. The one being moved finishes first\.$/.test(stopping), `while stopping the dialog says ${JSON.stringify(stopping)}`);
  await dialog.screenshot({ path: join(SHOTS, `library-stopping-${THEME}.png`) });
  await settled();
  const told = (await notice()).trim();
  assert(
    told === "Delete stopped. 1 of 4 films went to the Recycle Bin. The other 3 stay in the Library. You can put them back from the Recycle Bin until it is emptied.",
    `the notice says ${JSON.stringify(told)}`,
  );
  const now = await names();
  assert(!now.includes(picked[0]), `${picked[0]}, being moved when Keep the rest was pressed, is still listed`);
  for (const n of picked.slice(1)) assert(now.includes(n), `${n} left the Library though the delete was stopped before it`);
  const went = (await recycled()).slice(before);
  assert(went.length === 1, `${went.length} films went to the Recycle Bin`);
  assert(!(await page.evaluate(() => window.__rwPreview.pendingDeletes())), "a confirmation is still pending");
  await page.screenshot({ path: join(SHOTS, `library-after-stop-${THEME}.png`) });
  return `${picked[0]} went; ${picked.slice(1).join(", ")} stayed; "${told.slice(0, 80)}…"`;
});

await check("Keep it before Move forgets the delete, and nothing moves", async () => {
  await hold(0);
  const before = (await recycled()).length;
  const picked = await deleteLast(2);
  await keep.click();
  await settled();
  const now = await names();
  for (const n of picked) assert(now.includes(n), `${n} left the Library though Keep it was pressed`);
  assert((await recycled()).length === before, "a film went to the Recycle Bin");
  assert(!(await page.evaluate(() => window.__rwPreview.pendingDeletes())), "the kept confirmation is still pending");
  return `${picked.join(", ")} stayed`;
});

await check("a single film's delete keeps Keep it locked while it moves: there is no next film to stop before", async () => {
  await hold(1500);
  const picked = await deleteLast(1);
  await move.click();
  await page.waitForFunction(() => /Working|Recycle Bin/.test(document.querySelector('[role="dialog"] .pbn')?.textContent ?? "") && document.querySelector('[role="dialog"] .pbn')?.disabled, null, { timeout: 1000 });
  assert((await keep.innerText()).trim() === "Keep it", `Keep it says ${JSON.stringify(await keep.innerText())}`);
  assert(!(await keep.isEnabled()), "Keep it can be pressed while the one film moves");
  assert(!(await note.count()), "a stop note shows for a single film");
  assert(!(await close.isEnabled()), "the × can be pressed while the film moves");
  await settled();
  const told = (await notice()).trim();
  assert(told.startsWith(`Moved "${picked[0]}" to the Recycle Bin.`), `the notice says ${JSON.stringify(told)}`);
  assert(!(await names()).includes(picked[0]), `${picked[0]} is still listed`);
  return told;
});

await check("a delete of several films nobody stops moves them all", async () => {
  await hold(300);
  const picked = await deleteLast(2);
  await move.click();
  await settled();
  const told = (await notice()).trim();
  assert(told.startsWith("Moved 2 films to the Recycle Bin."), `the notice says ${JSON.stringify(told)}`);
  const now = await names();
  for (const n of picked) assert(!now.includes(n), `${n} is still listed`);
  return told;
});

await check("the film open here stays open when Keep the rest stops the delete before it gets there", async () => {
  await hold(900);
  const open = await openLast();
  const picked = await deleteLast(2);
  assert(picked[1] === open, `the second film picked is ${picked[1]}, not the open ${open}`);
  await move.click();
  await page.waitForFunction(() => /Keep the rest/.test(document.querySelector("[data-confirm-keep]")?.textContent ?? ""), null, { timeout: 2000 });
  await page.waitForTimeout(250);
  // Stopped while the first film moves: whatever the open film's state, only that first film goes.
  await keep.click();
  await settled();
  const told = (await notice()).trim();
  assert(
    told === "Delete stopped. 1 of 2 films went to the Recycle Bin. The other one stays in the Library. You can put them back from the Recycle Bin until it is emptied.",
    `the notice says ${JSON.stringify(told)}`,
  );
  const now = await names();
  assert(!now.includes(picked[0]) && now.includes(open), `${picked[0]} should have gone and ${open} stayed: the Library shows ${now.join(", ")}`);
  assert((await backTo()) === open, `after the stop the title bar says ${JSON.stringify((await backTo()) || "no film open")}: ${open} was closed`);
  await page.screenshot({ path: join(SHOTS, `library-open-kept-${THEME}.png`) });
  return `${picked[0]} went; ${open} stayed in the Library and open (${now.length} films left)`;
});

// The words for films that went are checked word for word by rw-studio's words test; here the open film is first,
// so nothing goes (the preview's Library has one film fewer to spare for the checks after this one).
await check("when the film open here can't be closed in its turn, the delete stops there and says why and what stays", async () => {
  await hold(300);
  await page.evaluate(() => window.__rwPreview.recycleUnanswered(1500));
  try {
    const open = await openLast(2);
    const picked = await deleteLast(2);
    assert(picked[0] === open, `the first film picked is ${picked[0]}, not the open ${open}`);
    await move.click();
    await settled();
    const told = (await notice()).trim();
    const words =
      `Delete stopped. Reelwright didn't close "${open}" in time to move it. Nothing went to the Recycle Bin: all 2 films stay in the Library. ` +
      `Close "${open}" if it's still open (File > Close film), then delete them again.`;
    assert(told === words, `the notice says ${JSON.stringify(told)}`);
    const now = await names();
    for (const n of picked) assert(now.includes(n), `${n} went though the delete stopped at ${open}, the first: the Library shows ${now.join(", ")}`);
    assert((await backTo()) === open, `the title bar says ${JSON.stringify((await backTo()) || "no film open")}: ${open} was closed`);
    await page.screenshot({ path: join(SHOTS, `library-open-not-closed-${THEME}.png`) });
    return `nothing went; the notice says why it stopped at ${open}, which stayed open`;
  } finally {
    await page.evaluate(() => window.__rwPreview.recycleUnanswered(0));
  }
});

await check("Keep the rest, pressed while the delete waits for the film open here to close, stops at once and keeps it open, even when the word to close it comes after", async () => {
  await hold(300);
  // The word to close the film is held, so the delete waits for it (10 s at most) until Keep the rest.
  await holdCloseWord();
  try {
    const open = await openLast();
    const picked = await deleteLast(2);
    assert(picked[1] === open, `the second film picked is ${picked[1]}, not the open ${open}`);
    await move.click();
    await page.waitForFunction(() => (window.__rwHeld?.length ?? 0) > 0, null, { timeout: 5000 });
    assert((await backTo()) === open, `${open} closed before the word to close it reached the page`);
    await page.waitForTimeout(300);
    const pressed = Date.now();
    await keep.click();
    await dialog.waitFor({ state: "detached", timeout: 15000 });
    const took = Date.now() - pressed;
    // The word comes now, after the delete stopped: the film stays open.
    const late = await heldWords();
    await letGo();
    await page.waitForTimeout(400);
    assert(took < 4000, `the delete went on ${took} ms after Keep the rest`);
    assert(late === 1, `${late} words to close the film were held`);
    assert((await backTo()) === open, `the word to close ${open}, coming after Keep the rest, closed it (the title bar says Back to ${JSON.stringify(await backTo())})`);
    const told = (await notice()).trim();
    assert(
      told === "Delete stopped. 1 of 2 films went to the Recycle Bin. The other one stays in the Library. You can put them back from the Recycle Bin until it is emptied.",
      `the notice says ${JSON.stringify(told)}`,
    );
    const now = await names();
    assert(!now.includes(picked[0]) && now.includes(open), `${picked[0]} should have gone and ${open} stayed: the Library shows ${now.join(", ")}`);
    return `${picked[0]} went; Keep the rest ended the wait ${took} ms later and ${open} stayed, still open after the late word`;
  } finally {
    await letGo();
  }
});

await check("the film open here stays open while the films before it move, and goes in its turn", async () => {
  await hold(900);
  const open = await openLast();
  const picked = await deleteLast(2);
  assert(picked[1] === open, `the second film picked is ${picked[1]}, not the open ${open}`);
  await move.click();
  await page.waitForFunction(() => document.querySelector('[role="dialog"] .pbn')?.disabled, null, { timeout: 2000 });
  await page.waitForTimeout(300);
  const during = await backTo();
  await settled();
  assert(during === open, `${open} was closed before the delete got to it`);
  const told = (await notice()).trim();
  assert(told.startsWith("Moved 2 films to the Recycle Bin."), `the notice says ${JSON.stringify(told)}`);
  const now = await names();
  for (const n of picked) assert(!now.includes(n), `${n} is still listed`);
  assert((await backTo()) === "", `the title bar still says Back to ${await backTo()}`);
  return `${picked[0]} went, then ${open}, closed in its turn`;
});

const preview = (fn, ...args) => page.evaluate(([fn, args]) => window.__rwPreview[fn](...args), [fn, args]);
const focusBack = () => page.evaluate(() => window.dispatchEvent(new Event("focus")));
const GAP = 3000;

await check("a film put back from the Recycle Bin in Explorer shows when the window comes back, without a click or a redraw", async () => {
  await page.waitForTimeout(GAP + 300);
  await cards.first().evaluate((el) => (el.dataset.keptCard = "1"));
  const before = await preview("libraryScans");
  await preview("restoreFilm", "Back From The Bin");
  await page.waitForTimeout(400);
  assert(!(await names()).includes("Back From The Bin"), "the film showed before the window came back");
  await focusBack();
  await page.waitForFunction(() => [...document.querySelectorAll(".pgrid div.pc .nm")].some((n) => n.textContent === "Back From The Bin"), null, { timeout: 5000 });
  const scans = (await preview("libraryScans")) - before;
  assert(scans === 1, `${scans} scans`);
  assert((await page.locator("[data-kept-card]").count()) === 1, "the other films' cards were drawn again");
  return "one scan; the film's card appeared and the others kept theirs";
});

await check("one return (page focus, the window's own focus, shown again) scans once, not once per sign", async () => {
  await page.waitForTimeout(GAP + 300);
  const start = await preview("libraryScans");
  await focusBack();
  await page.waitForTimeout(100);
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await page.waitForTimeout(250);
  await focusBack();
  await page.waitForTimeout(GAP + 1000);
  const scans = (await preview("libraryScans")) - start;
  assert(scans === 1, `${scans} scans for one return`);
  return "focus, shown again and focus within 350 ms: one scan";
});

await check("the window coming back scans at most once every few seconds, and never while a scan runs", async () => {
  // Back again a second after a scan: it waits out the gap, and a second return meanwhile adds nothing.
  await page.waitForTimeout(GAP + 300);
  let start = await preview("libraryScans");
  await focusBack();
  await page.waitForTimeout(1200);
  assert((await preview("libraryScans")) === start + 1, "the window coming back didn't scan");
  await focusBack();
  await focusBack();
  await page.waitForTimeout(800);
  assert((await preview("libraryScans")) === start + 1, "it scanned again within a few seconds");
  await page.waitForTimeout(GAP);
  assert((await preview("libraryScans")) === start + 2, `${(await preview("libraryScans")) - start - 1} scans after the wait, not 1`);
  // A slow folder: the scan for the window holds; the window coming back again starts none until it ends.
  await page.waitForTimeout(GAP + 300);
  await preview("holdScan");
  start = await preview("libraryScans");
  await focusBack();
  await page.waitForTimeout(300);
  assert((await preview("libraryScans")) === start + 1, "no scan started");
  await page.waitForTimeout(1000);
  await focusBack();
  await page.waitForTimeout(GAP + 1000);
  assert((await preview("libraryScans")) === start + 1, "a second scan started while the first ran");
  await preview("finishScan");
  await page.waitForTimeout(GAP + 1000);
  const after = (await preview("libraryScans")) - start;
  assert(after === 2, `${after} scans in all, not 2 (the held one, then one after it for the later return)`);
  return "two returns within the gap: one scan; a return during a held scan: one more only after it ended and the gap passed";
});

await check("films put back from the Recycle Bin but not in their place get a plain notice each, not red", async () => {
  const other = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  other.on("pageerror", (e) => errors.push(String(e)));
  await other.addInitScript((theme) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "library", mode: "manual", onboarded: true }));
  }, process.env.RW_THEME ?? null);
  await other.goto(URL0 + "?conflict=2");
  await other.waitForSelector(".libconf .lcf", { timeout: 30000 });
  const rows = other.locator(".libconf .lcf");
  assert((await rows.count()) === 2, `${await rows.count()} notices`);
  const taken = (await rows.nth(0).innerText()).replace(/\s+/g, " ");
  const held = (await rows.nth(1).innerText()).replace(/\s+/g, " ");
  assert(taken.includes('"Front Desk Tour" is back from the Recycle Bin, but its old place is taken.'), taken);
  assert(taken.includes("Rename or move the other folder, then refresh the Library"), taken);
  assert(held.includes(`"Parts counter intro" is back from the Recycle Bin, but Reelwright couldn't put it back in its place.`), held);
  assert(held.includes("It's kept at .rw-recycle-Rt4mQe\\Parts counter intro. Close anything that has the film open, then refresh the Library to try again."), held);
  for (const n of [0, 1]) {
    assert((await rows.nth(n).locator("button", { hasText: "Show it" }).count()) === 1, "no Show it");
    assert((await rows.nth(n).locator("button", { hasText: "Refresh" }).count()) === 1, "no Refresh");
  }
  // No red: the card, its border, its icon and its heading keep away from red hues.
  const colors = await rows.nth(1).evaluate((row) => {
    const css = (el, prop) => getComputedStyle(el).getPropertyValue(prop);
    return [css(row, "background-color"), css(row, "border-top-color"), css(row.querySelector(".lci"), "color"), css(row.querySelector("b"), "color")];
  });
  for (const c of colors) {
    const [r, g, b] = (c.match(/[\d.]+/g) ?? []).map(Number);
    assert(!(r > 140 && r > g * 1.6 && r > b * 1.6), `a red colour: ${c}`);
  }
  await other.screenshot({ path: join(SHOTS, `restore-notices-${THEME}.png`) });
  await other.close();
  return colors.join(" / ");
});

await check("no page errors", async () => {
  assert(!errors.length, errors.join("\n"));
});

await browser.close();
console.log(`${results.length - failed}/${results.length} passed`);
process.exit(failed ? 1 : 0);
