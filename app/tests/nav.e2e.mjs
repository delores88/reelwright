// Headless checks for getting around (0.7.0), driven through the browser preview: from every
// workspace, review area, the animation editor and the dialogs, one click or Escape lands back on
// the edit view; the window remembers the view, the open film and the docks across a restart.
// Screenshots of the title bar's switcher in light and dark are written for a person to look at.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/nav.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
mkdirSync(SHOTS, { recursive: true });
const STATE_ITEM = "reelwright.window.v1";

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

/**
 * A window as a returning user left it. The saved state is written once per context, so a reload is
 * a restart that reads what the app itself remembered.
 */
async function open({ theme = process.env.RW_THEME || "light", view = "studio", lastFilm = null, width = 1600 } = {}) {
  const ctx = await browser.newContext({ viewport: { width, height: 1000 } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme, view, mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true, lastFilm }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0);
  await page.waitForSelector(".vsw");
  return { page, ctx, errors };
}

/** What is showing, read from the page itself. */
const where = (page) =>
  page.evaluate(() => {
    const tab = document.querySelector('.vsw button[aria-selected="true"]');
    return {
      view: tab?.getAttribute("data-view") ?? null,
      film: document.querySelector(".wt-film b")?.textContent ?? null,
      back: !!document.querySelector(".wt-back"),
      anim: !!document.querySelector(".anim"),
      dialog: !!document.querySelector(".dlg"),
      review: !!document.querySelector(".rvh"),
      setup: !!document.querySelector('[data-screen="setup"]'),
      keys: !!document.querySelector(".pop .keys"),
      edit: !!document.querySelector(".editband"),
      library: !!document.querySelector(".lib, [data-screen=library], .library"),
    };
  });
/** On the edit view: its tab marked, nothing in front of it, the film's edit on screen. */
async function onEdit(page, film = "Shelf Reset Basics") {
  await page.waitForFunction(() => !document.querySelector(".anim, .dlg, .rvh, [data-screen=setup]") && document.querySelector('.vsw button[aria-selected="true"]')?.getAttribute("data-view") === "studio", null, { timeout: 5000 });
  const w = await where(page);
  assert(w.view === "studio", `the marked tab is ${w.view}`);
  assert(!w.back, "the title bar still offers Back");
  assert(w.edit, "the Edit timeline is not on screen");
  assert(w.film === film, `the title bar names ${w.film}`);
  return w;
}
const tab = (page, id) => page.locator(`.vsw button[data-view="${id}"]`);
async function menu(page, name, item) {
  await page.locator(`button[data-menu="${name}"]`).click();
  await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: item }).first().click();
}

/* ------------------------------------------------------------ the checks */

const { page, ctx, errors } = await open();
await page.waitForSelector('[data-item="clip-1"]');

await check("the switcher shows the four workspaces with their shortcuts, Edit marked", async () => {
  const names = await page.locator(".vsw button").evaluateAll((bs) => bs.map((b) => `${b.getAttribute("aria-label")} ${b.getAttribute("data-tip") ?? b.title}`));
  assert(names.join(" | ") === "Edit Edit (Ctrl+1) | Library Library (Ctrl+2) | Machines Machines (Ctrl+3) | Socials Socials (Ctrl+4)", names.join(" | "));
  await onEdit(page);
  return names.join(" | ");
});

for (const [id, label] of [
  ["library", "Library"],
  ["machines", "Machines"],
  ["socials", "Socials"],
]) {
  await check(`${label}: the switcher marks it, the title says Back to the film, one click returns`, async () => {
    await tab(page, id).click();
    let w = await where(page);
    assert(w.view === id, `marked ${w.view}`);
    assert(w.back && w.film === "Shelf Reset Basics", `title bar: back ${w.back}, film ${w.film}`);
    await page.locator(".wt-back").click();
    await onEdit(page);
    // And the switcher's own Edit tab does the same.
    await tab(page, id).click();
    await tab(page, "studio").click();
    await onEdit(page);
    return "Back to Shelf Reset Basics, and the Edit tab";
  });
}

await check("keyboard: Ctrl+2, Ctrl+3, Ctrl+4 and Ctrl+1 back", async () => {
  await page.locator(".editband").click({ position: { x: 5, y: 5 } });
  const seen = [];
  for (const [k, id] of [
    ["Control+2", "library"],
    ["Control+3", "machines"],
    ["Control+4", "socials"],
  ]) {
    await page.keyboard.press(k);
    await page.waitForFunction((v) => document.querySelector('.vsw button[aria-selected="true"]')?.getAttribute("data-view") === v, id, { timeout: 3000 });
    seen.push(id);
  }
  await page.keyboard.press("Control+1");
  await onEdit(page);
  return `${seen.join(", ")}, then the edit view`;
});

await check("Settings: a visible close, Escape returns to the edit view", async () => {
  await menu(page, "Tools", "Settings");
  await page.waitForSelector(".dlg");
  assert(await page.locator('.dlg .dt button[aria-label^="Close"]').count(), "Settings has no close button");
  await page.keyboard.press("Escape");
  await onEdit(page);
  return "Esc closed Settings";
});

await check("a dialog (New film): the close button returns to the edit view", async () => {
  await page.keyboard.press("Control+n");
  await page.waitForSelector(".dlg");
  await page.locator('.dlg .dt button[aria-label^="Close"]').click();
  await onEdit(page);
  return "the dialog's close button";
});

await check("the animation editor: Escape closes it, back on the edit view", async () => {
  await menu(page, "View", "Animation and effects editor");
  await page.waitForSelector(".anim");
  const w = await where(page);
  assert(w.back, "no Back to the film in the title bar while the editor is open");
  assert(await page.locator(".axbar button", { hasText: "Back to Shelf Reset Basics" }).count(), "the editor has no labelled back button");
  await page.keyboard.press("Escape");
  await onEdit(page);
  return "Esc; the editor also shows 'Back to Shelf Reset Basics' and the title bar 'Back to'";
});

await check("the animation editor: its Back button, and the title bar's Back, each return in one click", async () => {
  await menu(page, "View", "Animation and effects editor");
  await page.waitForSelector(".anim");
  await page.locator(".axbar button", { hasText: "Back to Shelf Reset Basics" }).click();
  await onEdit(page);
  await menu(page, "View", "Animation and effects editor");
  await page.waitForSelector(".anim");
  await page.locator(".wt-back").click();
  await onEdit(page);
  return "both";
});

await check("the animation editor: a switcher tab closes it and shows that workspace", async () => {
  await menu(page, "View", "Animation and effects editor");
  await page.waitForSelector(".anim");
  await tab(page, "library").click();
  await page.waitForFunction(() => !document.querySelector(".anim"));
  const w = await where(page);
  assert(w.view === "library" && !w.anim, `view ${w.view}, editor open ${w.anim}`);
  await tab(page, "studio").click();
  await onEdit(page);
  return "Library tab from the editor shows the Library";
});

await check("a review area (Script review): Escape and the title bar's Back both return", async () => {
  await page.keyboard.press("Control+Shift+Digit1");
  await page.waitForSelector(".rvh");
  assert((await where(page)).back, "no Back to the film in the title bar during the review");
  await page.keyboard.press("Escape");
  await onEdit(page);
  await page.keyboard.press("Control+Shift+Digit1");
  await page.waitForSelector(".rvh");
  await page.locator(".wt-back").click();
  await onEdit(page);
  return "Esc, then the title bar's Back";
});

await check("the keyboard shortcuts panel: a visible close, Escape closes it", async () => {
  await page.keyboard.press("Control+/");
  await page.waitForSelector(".pop .keys");
  assert(await page.locator('.pop .keys .ph button[aria-label^="Close"]').count(), "no close button");
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector(".pop .keys"));
  await onEdit(page);
  return "closed";
});

await check("Get the film engine: Escape is Not now, back on the edit view", async () => {
  await menu(page, "Tools", "Get the film engine");
  await page.waitForSelector('[data-screen="setup"]');
  await page.keyboard.press("Escape");
  await onEdit(page);
  return "back where it was opened";
});

await check("screenshots: the switcher on the edit view and in the Library, light and dark", async () => {
  const files = [];
  for (const theme of ["light", "dark"]) {
    await page.locator(".theme button").nth(theme === "light" ? 0 : 1).click();
    await onEdit(page);
    const bar = await page.locator("header.mb").boundingBox();
    let f = join(SHOTS, `nav-switcher-edit-${theme}.png`);
    await page.screenshot({ path: f, clip: { x: 0, y: 0, width: 1600, height: bar.height } });
    files.push(f);
    await tab(page, "library").click();
    await page.waitForSelector(".wt-back");
    f = join(SHOTS, `nav-switcher-library-${theme}.png`);
    await page.screenshot({ path: f, clip: { x: 0, y: 0, width: 1600, height: bar.height } });
    files.push(f);
    f = join(SHOTS, `nav-library-${theme}.png`);
    await page.screenshot({ path: f });
    files.push(f);
    await page.locator(".wt-back").click();
    await onEdit(page);
  }
  await menu(page, "View", "Animation and effects editor");
  await page.waitForSelector(".anim");
  const f = join(SHOTS, "nav-animation-editor-dark.png");
  await page.screenshot({ path: f });
  files.push(f);
  await page.keyboard.press("Escape");
  await onEdit(page);
  return files.join(", ");
});

await check("a restart keeps the view, the open film and the docks", async () => {
  // Change the layout (close the Director dock), then leave the window in the Library.
  await menu(page, "Docks", "Director");
  await page.waitForFunction((key) => !JSON.parse(localStorage.getItem(key)).open.auto.includes("director"), STATE_ITEM, { timeout: 3000 });
  await tab(page, "library").click();
  const before = await page.evaluate((key) => JSON.parse(localStorage.getItem(key)), STATE_ITEM);
  assert(before.view === "library" && before.lastFilm?.name === "Shelf Reset Basics", `saved ${before.view}, ${JSON.stringify(before.lastFilm)}`);
  await page.reload();
  await page.waitForSelector(".wt-back");
  const w = await where(page);
  assert(w.view === "library", `restarted on ${w.view}`);
  assert(w.film === "Shelf Reset Basics", `the remembered film is ${w.film}`);
  const after = await page.evaluate((key) => JSON.parse(localStorage.getItem(key)), STATE_ITEM);
  assert(JSON.stringify(after.open) === JSON.stringify(before.open), `docks ${JSON.stringify(before.open)} -> ${JSON.stringify(after.open)}`);
  assert(after.editHeight === before.editHeight && after.rowHeight === before.rowHeight, "panel sizes changed");
  assert(!after.open.auto.includes("director") && after.open.auto.includes("edit"), `after the restart the docks are ${JSON.stringify(after.open.auto)}`);
  await page.locator(".wt-back").click();
  await onEdit(page);
  await menu(page, "Docks", "Director");
  return `Library, ${w.film}, docks ${JSON.stringify(after.open.auto)}`;
});

await check("a cold start saved in Socials with a remembered film: one click back", async () => {
  // A real Library film's path, as the first window remembered it.
  const path = await page.evaluate((key) => JSON.parse(localStorage.getItem(key)).lastFilm?.path, STATE_ITEM);
  assert(path, "the first window did not remember its film");
  const { page: p2, ctx: c2, errors: e2 } = await open({ view: "socials", lastFilm: { path, name: "Shelf Reset Basics" } });
  await p2.waitForSelector(".wt-back");
  assert((await where(p2)).view === "socials", "not in Socials after the restart");
  await p2.locator(".wt-back").click();
  await onEdit(p2);
  await c2.close();
  assert(e2.length === 0, e2.join(" | "));
  return "Socials -> Back to Shelf Reset Basics -> edit view";
});

await check("a narrow window keeps the switcher as icons, nothing overlaps", async () => {
  const { page: p3, ctx: c3 } = await open({ width: 1180 });
  await p3.waitForSelector('[data-item="clip-1"]');
  const boxes = await p3.evaluate(() => {
    const r = (s) => document.querySelector(s)?.getBoundingClientRect();
    return { menu: r(".mb .menu"), vsw: r(".vsw"), wt: r(".mb .wt-film"), right: r(".mb .r") };
  });
  assert(boxes.menu.right <= boxes.vsw.left && boxes.vsw.right <= boxes.wt.left + 1 && boxes.wt.right <= boxes.right.left + 1, JSON.stringify(boxes));
  const f = join(SHOTS, "nav-switcher-narrow.png");
  await p3.screenshot({ path: f, clip: { x: 0, y: 0, width: 1180, height: 40 } });
  await c3.close();
  return f;
});

await check("a first run opens in dark; a theme picked before stays", async () => {
  const fresh = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  const p1 = await fresh.newPage();
  await p1.goto(URL0);
  await p1.waitForSelector(".vsw");
  const first = await p1.evaluate(() => ({
    dark: document.documentElement.classList.contains("dark"),
    scheme: document.documentElement.style.colorScheme,
    win: getComputedStyle(document.documentElement).getPropertyValue("--win").trim(),
    // The title bar's theme pair, sun then moon (their tooltips move out of the title attribute).
    picked: ["Light", "Dark"][[...document.querySelectorAll(".theme button")].findIndex((b) => b.getAttribute("aria-checked") === "true")] ?? null,
  }));
  assert(first.dark && first.scheme === "dark" && first.win === "#16171a", `a first run is not dark: ${JSON.stringify(first)}`);
  assert(first.picked === "Dark", `the title bar marks ${first.picked}, not Dark`);
  const f = join(SHOTS, "nav-first-run.png");
  await p1.screenshot({ path: f });
  await fresh.close();
  const { page: p2, ctx: c2 } = await open({ theme: "light" });
  const kept = await p2.evaluate(() => document.documentElement.classList.contains("dark"));
  await c2.close();
  assert(!kept, "a saved light theme turned dark");
  return `first run dark (--win ${first.win}, title bar marks '${first.picked}'); saved light stays light; ${f}`;
});

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await ctx.close();
await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
