// Headless checks of the status bar's notice (0.8.1), with real clicks and keys on the preview's sample Library,
// at 1280 x 800 and 1600 x 1000:
// - The result of a delete stays until a click: the stopped delete's notice is still there after its timed length,
//   its whole text is reachable (it fits, or hovering shows all of it), and the next click takes it away.
// - A short notice (Archive) still goes after 6 s.
// - A long one stays 1 s for each 15 characters (past 6 s), and waits while the pointer is on it.
// - A new notice that comes while the pointer rests on a cut one: the open tooltip reads the new words, or goes when
//   the new notice fits (shell/native.ts follows its element's data-tip while open).
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/notice.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "notice");
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });

const STOPPED = "Delete stopped. 1 of 4 films went to the Recycle Bin. The other 3 stay in the Library. You can put them back from the Recycle Bin until it is emptied.";
/** Notices that come after it while the pointer rests on it: one as long (cut short too), then one that fits. */
const LATER = 'Renamed "Front Desk Tour" to "Front Desk Tour, the long version for everyone who missed the spring planning meeting at the store".';
const SHORT = "Preview ready. Edits and renders still use the original.";
/** As the app's rule: 6 s, which reads about 90 characters at 15 a second, and 1 s for each 15 past that. */
const timed = (text) => Math.max(6000, (text.length / 15) * 1000);

let failed = 0;
let passed = 0;
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

for (const [w, h] of [
  [1280, 800],
  [1600, 1000],
]) {
  const size = `${w}x${h}`;
  const ctx = await browser.newContext({ viewport: { width: w, height: h } });
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.addInitScript((theme) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "library", mode: "manual", onboarded: true }));
  }, THEME);
  await page.goto(URL0);
  await page.waitForSelector(".pgrid div.pc .nm", { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (THEME === "dark"), `the ${THEME} theme did not apply`);

  const dialog = page.locator('[role="dialog"]');
  const cards = page.locator(".pgrid div.pc");
  const names = () => page.locator(".pgrid div.pc .nm").allInnerTexts();
  const bar = page.locator("footer.sb .notice");
  const text = () => bar.first().innerText({ timeout: 500 }).then((t) => t.trim()).catch(() => "");
  /** The pointer somewhere it changes nothing: over the Library's own heading, clear of the status bar. */
  const away = async () => {
    const b = await page.locator(".pgrid").boundingBox();
    await page.mouse.move(b.x + 4, b.y + 4);
  };
  /** Waits until the notice reads `want` (a string, or a test of its text); returns when that was seen. */
  async function shows(want, timeout = 15000) {
    const t0 = Date.now();
    while (Date.now() - t0 < timeout) {
      const t = await text();
      if (typeof want === "string" ? t === want : want(t)) return Date.now();
      await page.waitForTimeout(40);
    }
    throw new Error(`the notice never read ${typeof want === "string" ? JSON.stringify(want) : "as expected"}; it reads ${JSON.stringify(await text())}`);
  }
  /** Waits until there is no notice; returns when it went. */
  async function goes(timeout) {
    const t0 = Date.now();
    while (Date.now() - t0 < timeout) {
      if (!(await bar.count())) return Date.now();
      await page.waitForTimeout(40);
    }
    throw new Error(`the notice is still there ${timeout} ms on: ${JSON.stringify(await text())}`);
  }
  const until = async (t) => {
    const left = t - Date.now();
    if (left > 0) await page.waitForTimeout(left);
  };
  /** Whether the notice is cut short. */
  const look = () => bar.first().evaluate((el) => ({ cut: el.scrollWidth > el.clientWidth + 1, shown: el.clientWidth, needs: el.scrollWidth }));
  /** The pointer rests on the notice: the app's tooltip (shell/native.ts, after 500 ms), its words and whether it is
   *  whole inside the window, or null when none shows. */
  async function hoverTip() {
    await bar.first().hover();
    await page.waitForTimeout(800);
    return page.evaluate(() => {
      const t = document.querySelector('.tip[role="tooltip"]');
      if (!t || t.hidden) return null;
      const r = t.getBoundingClientRect();
      return { text: t.textContent, inside: r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight, w: Math.round(r.width), h: Math.round(r.height) };
    });
  }
  /** The tooltip open now (its words and whether it is whole inside the window), or null; the pointer stays put. */
  const tipNow = () =>
    page.evaluate(() => {
      const t = document.querySelector('.tip[role="tooltip"]');
      if (!t || t.hidden) return null;
      const r = t.getBoundingClientRect();
      return { text: t.textContent, inside: r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight };
    });
  /** A notice comes on its own, through the app's own tell() (as a preview made ready or a writer's warning does):
   *  the status bar's module as the app loaded it. */
  const comes = (words) =>
    page.evaluate(async (words) => {
      const url = performance.getEntriesByType("resource").map((e) => e.name).find((n) => new URL(n).pathname === "/src/shell/actions.ts");
      if (!url) throw new Error("the app's shell/actions.ts is not among the page's modules");
      (await import(url)).tell(words);
    }, words);
  /** A film's own menu (right-click; the last film's unless named), then one of its rows. */
  async function filmMenu(row, name) {
    const all = await names();
    const at = name ? all.indexOf(name) : all.length - 1;
    assert(at >= 0, `${name} is not in the Library`);
    await cards.nth(at).click({ button: "right" });
    await page.locator('.pop [role="menuitem"]', { hasText: row }).first().click({ timeout: 3000 });
  }
  async function rename(from, to) {
    await filmMenu(/^\s*Rename/, from);
    const box = dialog.locator("input.nfi");
    await box.fill(to);
    await dialog.locator(".pbn").click();
    await dialog.waitFor({ state: "detached", timeout: 5000 });
  }

  async function check(name, fn) {
    try {
      if (await dialog.count()) {
        await page.keyboard.press("Escape");
        await dialog.waitFor({ state: "detached", timeout: 15000 }).catch(() => {});
      }
      await away();
      // A notice left by the check before goes first: each check starts with none.
      if (await bar.count()) {
        await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
        await goes(20000);
      }
      const note = await fn();
      passed++;
      console.log(`PASS ${size} ${THEME}: ${name}${note ? ` — ${note}` : ""}`);
    } catch (e) {
      failed++;
      console.log(`FAIL ${size} ${THEME}: ${name} — ${e?.stack ?? e}`);
    }
  }

  await check("the stopped delete's notice: its whole text is reachable, it is still there after its timed length, and a click takes it away", async () => {
    await page.evaluate(() => window.__rwPreview.recycleHold(900));
    await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
    const all = await names();
    for (let i = 0; i < 4; i++) await cards.nth(all.length - 4 + i).click({ modifiers: i ? ["Control"] : [] });
    await page.keyboard.press("Delete");
    await dialog.waitFor({ timeout: 5000 });
    await dialog.locator(".pbn").click();
    await page.waitForFunction(() => /Keep the rest/.test(document.querySelector("[data-confirm-keep]")?.textContent ?? ""), null, { timeout: 2000 });
    await page.waitForTimeout(300);
    await dialog.locator("[data-confirm-keep]").click();
    await dialog.waitFor({ state: "detached", timeout: 15000 });
    await away();
    const t0 = await shows(STOPPED);
    const before = await look();
    // Resting the pointer on it shows all of it, in the app's tooltip, when it is cut short.
    const tip = await hoverTip();
    await page.screenshot({ path: join(SHOTS, `notice-stopped-${size}-${THEME}.png`), clip: { x: 0, y: h - 260, width: w, height: 260 } });
    assert(!before.cut || tip?.text === STOPPED, `the notice is cut short (${before.shown} of ${before.needs} px) and resting on it shows ${JSON.stringify(tip?.text ?? null)}`);
    assert(!tip || tip.inside, `the tooltip (${tip?.w} x ${tip?.h} px) is not whole inside the window`);
    if (w === 1280) assert(before.cut, `at 1280 wide the notice fits (${before.shown} of ${before.needs} px): this size no longer checks the hover`);
    // Not on a timer: past 6 s and past its own timed length, with the pointer away, it is still there.
    await away();
    await until(t0 + timed(STOPPED) + 1500);
    const later = await text();
    assert(later === STOPPED, `${((Date.now() - t0) / 1000).toFixed(1)} s on the notice reads ${JSON.stringify(later)}`);
    const waited = Date.now() - t0;
    // The next click, anywhere, takes it away.
    await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
    await goes(1000);
    assert(errors.length === 0, errors.join(" | "));
    return `${before.cut ? `cut short (${before.shown} of ${before.needs} px), its tooltip shows all of it (${tip.w} x ${tip.h} px)` : "fits"}; still there ${(waited / 1000).toFixed(1)} s on; gone with the next click`;
  });

  await check("a short notice (Archive) goes after 6 s", async () => {
    await filmMenu(/^\s*Archive/);
    await away();
    const t0 = await shows((t) => /^Archived ".+"\. Find them under Archived\.$/.test(t));
    const said = await text();
    assert(timed(said) === 6000, `"${said}" is ${said.length} characters: not a short notice`);
    await until(t0 + 5300);
    assert((await text()) === said, `the notice went before 6 s: ${((Date.now() - t0) / 1000).toFixed(1)} s on it reads ${JSON.stringify(await text())}`);
    const gone = (await goes(2500)) - t0;
    assert(gone >= 5300 && gone <= 7000, `the notice went ${(gone / 1000).toFixed(1)} s on`);
    return `"${said}" went ${(gone / 1000).toFixed(1)} s on`;
  });

  await check("a long notice stays 1 s for each 15 characters, and waits while the pointer is on it", async () => {
    // Renamed "<a long name>" to "<a longer one>": the user's own words, as long as they make them.
    const long = "the long version for everyone who missed the spring planning meeting at the store";
    const was = (await names()).at(-1);
    await rename(was, `${was}, ${long}`);
    await away();
    const t0 = await shows((t) => t.startsWith(`Renamed "${was}" to "`));
    const said = await text();
    const want = timed(said);
    assert(want >= 8000, `"${said}" is ${said.length} characters: too short to check its time`);
    await until(t0 + want - 1000);
    assert((await text()) === said, `the ${said.length}-character notice went before ${((want - 1000) / 1000).toFixed(1)} s`);
    const gone = (await goes(2500)) - t0;
    assert(Math.abs(gone - want) <= 1000, `the ${said.length}-character notice went ${(gone / 1000).toFixed(1)} s on, not about ${(want / 1000).toFixed(1)} s`);

    // Again, with the pointer on it 1 s in: it waits for as long as the pointer is there.
    const now = (await names()).find((n) => n.endsWith(long));
    assert(now, "the renamed film is not in the Library");
    await rename(now, `${was}, again, ${long}`);
    await away();
    const t1 = await shows((t) => t.startsWith(`Renamed "${now}" to "`));
    const said2 = await text();
    const want2 = timed(said2);
    await until(t1 + 1000);
    const held = await look();
    const tip = await hoverTip();
    assert(!held.cut || tip?.text === said2, `the notice is cut short (${held.shown} of ${held.needs} px) and resting on it shows ${JSON.stringify(tip?.text ?? null)}`);
    assert(!tip || tip.inside, `the tooltip (${tip?.w} x ${tip?.h} px) is not whole inside the window`);
    await until(t1 + want2 + 2000);
    assert((await text()) === said2, `with the pointer on it the notice went: ${((Date.now() - t1) / 1000).toFixed(1)} s on it reads ${JSON.stringify(await text())}`);
    // Off it, the notice gets the time it had left (about want2 - 1 s).
    await away();
    const off = Date.now();
    await page.waitForTimeout(1500);
    assert((await text()) === said2, "the notice went as soon as the pointer left it");
    const gone2 = (await goes(want2 + 2000)) - off;
    assert(Math.abs(gone2 - (want2 - 1000)) <= 1200, `off the notice it stayed ${(gone2 / 1000).toFixed(1)} s more, not about ${((want2 - 1000) / 1000).toFixed(1)} s`);
    assert(errors.length === 0, errors.join(" | "));
    return `${said.length} characters went ${(gone / 1000).toFixed(1)} s on (rule ${(want / 1000).toFixed(1)} s); ${said2.length} characters held ${((want2 + 2000) / 1000).toFixed(1)} s under the pointer${held.cut ? ", its tooltip showing all of it" : ""}, then ${(gone2 / 1000).toFixed(1)} s more`;
  });

  await check("a new notice under the resting pointer: the open tooltip reads its words, or goes when it fits", async () => {
    const steps = [];
    await comes(STOPPED);
    await shows(STOPPED);
    const first = await look();
    const tip = await hoverTip();
    assert(!first.cut || tip?.text === STOPPED, `the notice is cut short (${first.shown} of ${first.needs} px) and resting on it shows ${JSON.stringify(tip?.text ?? null)}`);
    steps.push(first.cut ? "cut, its tooltip open" : "fits");
    // The pointer stays where it is while each new notice comes.
    for (const words of [LATER, SHORT]) {
      await comes(words);
      await shows(words);
      await page.waitForTimeout(300);
      const now = await look();
      const t = await tipNow();
      if (now.cut) {
        assert(t?.text === words, `a new notice, cut short (${now.shown} of ${now.needs} px), came under the pointer and the open tooltip reads ${JSON.stringify(t?.text ?? null)}`);
        assert(t.inside, "the tooltip is not whole inside the window");
      } else assert(t === null, `a new notice that fits came under the pointer and a tooltip still reads ${JSON.stringify(t?.text)}`);
      steps.push(now.cut ? "the next, cut: its tooltip follows" : "the next fits: no tooltip");
    }
    if (w === 1280) assert(first.cut && steps[1].includes("follows"), `at 1280 wide a notice fits (${steps.join("; ")}): this size no longer checks the tooltip following`);
    await away();
    assert(errors.length === 0, errors.join(" | "));
    return steps.join("; ");
  });

  await ctx.close();
}

await browser.close();
console.log(`${passed}/${passed + failed} passed`);
process.exit(failed ? 1 : 0);
