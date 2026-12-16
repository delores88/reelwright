// Headless checks for getting around (0.7.0), driven through the browser preview: from every
// workspace, review area, the animation editor and the dialogs, one click or Escape lands back on
// the edit view; the window remembers the view, the open film and the docks across a restart.
// Leaving a film and coming back (0.9.0): a film opened again is as it was left (playhead, the
// edit's zoom, scroll, playhead and selection, docks, chat scroll), each film keeps its own unsent
// message, another film's running message, job or render goes on there and marks it busy, the
// films list keeps its order, choosing a project opens one of its films, and the Scopes panel's pictures go.
// Getting anywhere (0.9.0): the film switcher (the title bar's film name, Ctrl+O) finds every film and
// project; Ctrl+Tab moves between the films used last; Back (Alt+Left, the mouse's back button)
// returns where the window was; Ctrl+K finds every command in shell/commands.ts by its name, every
// panel and the settings, and runs or opens what it finds; Ctrl+/ lists the shortcuts by menu, with search.
// Starting (0.9.0): New film offers Edit my footage and Let AI write it; an empty film's stage says what
// to do first; Add media is in the File menu (Ctrl+I), on the stage, the empty edit and the Assets panel,
// each with its word, and a new film's footage goes on the Edit timeline. Export video (Ctrl+E, the Edit
// timeline's button, the Export panel) is one set of choices: format, where it's saved, Start.
// Plain words and room (0.9.0): Panels, not Docks; a long film name cut in the middle, its end showing;
// Manual's panels fit a 1280 px window; the Director, Auto and Manual and the chat's AI say what they
// are; Help > Getting started; Dark or Light in Settings; the Export panel's values whole; and every
// button has a word or a tooltip.
// First steps, Back and the Edit header (0.9.0): an empty film's first steps read on the stage in both
// looks and fit a short player; the empty edit's Add media starts no edit of all of a film's media; Back
// passes over a film that was deleted or moved; Auto's readout names only what a panel sets; the Edit
// header fits from 1024 px up (with the AI switch beside its buttons, once that is in).
// Screenshots of the title bar's switcher in light and dark are written for a person to look at.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/nav.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync, readFileSync } from "node:fs";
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
  if (process.env.RW_ONLY && !name.includes(process.env.RW_ONLY)) return;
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
/**
 * The test clip by byte range, as the app's rwmedia protocol answers (src-tauri main.rs): the player can
 * seek in it before it has all of it. A whole-file answer can't be seeked into until it is all read, which
 * is not how the app behaves.
 */
let clipBytes = null;
function serveClip(route) {
  clipBytes ??= readFileSync(join(here, "fixtures", "preview-clip.mp4"));
  const size = clipBytes.length;
  const r = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
  if (!r) return route.fulfill({ status: 200, body: clipBytes, contentType: "video/mp4", headers: { "Accept-Ranges": "bytes" } });
  const start = Number(r[1]);
  const end = r[2] ? Math.min(Number(r[2]), size - 1) : size - 1;
  return route.fulfill({ status: 206, body: clipBytes.subarray(start, end + 1), contentType: "video/mp4", headers: { "Accept-Ranges": "bytes", "Content-Range": `bytes ${start}-${end}/${size}` } });
}

async function open({ theme = process.env.RW_THEME || "light", view = "studio", lastFilm = null, width = 1600, query = "", docks = ["director", "edit"], clip = false } = {}) {
  const ctx = await browser.newContext({ viewport: { width, height: 1000 } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme, view, mode: "auto", open: { auto: docks, manual: docks }, onboarded: true, lastFilm }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview plays every clip as /preview-clip.mp4, which app/public doesn't carry: the test clip.
  if (clip) await page.route("**/preview-clip.mp4", serveClip);
  await page.goto(URL0 + query);
  await page.waitForSelector(".vsw");
  // The first page after a source change can be reloaded by vite once its dependencies are read
  // again; let that happen before a check clicks anything.
  if (!warmed) {
    warmed = true;
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    await page.waitForSelector(".vsw");
  }
  return { page, ctx, errors };
}
let warmed = false;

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
  // 0.9.0: each tooltip also says what the workspace is for ("Machines" alone said nothing to a newcomer).
  const want = [
    ["Edit", "Ctrl+1"],
    ["Library", "Ctrl+2"],
    ["Machines", "Ctrl+3"],
    ["Socials", "Ctrl+4"],
  ];
  assert(names.length === 4 && want.every(([n, k], i) => new RegExp(`^${n} ${n}: .{12,} \\(${k.replace("+", "\\+")}\\)$`).test(names[i])), names.join(" | "));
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
  // 0.9.0: the shortcuts are in the finder (by menu, with search); 0.7.0's list was .keys.
  const panel = '.pop .keys, .pop .fnd[data-finder="keys"]';
  await page.keyboard.press("Control+/");
  await page.waitForSelector(panel);
  assert(await page.locator('.pop .keys .ph button[aria-label^="Close"], .pop .fnd[data-finder="keys"] button[aria-label^="Close"]').count(), "no close button");
  await page.keyboard.press("Escape");
  await page.waitForFunction((s) => !document.querySelector(s), panel);
  await onEdit(page);
  return "closed";
});

await check("Download voice and video tools (till 0.9.1 Get the film engine): Escape is Not now, back on the edit view", async () => {
  await menu(page, "Tools", "Download voice and video tools");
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
  await menu(page, "Panels", "Director");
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
  await menu(page, "Panels", "Director");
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

/* ------------------------------------------------------------ leaving a film and coming back (0.9.0) */

const THEME = process.env.RW_THEME || "light";
const row = (p, name) => p.locator(".nv2-f", { has: p.locator(".nv2-name", { hasText: name }) });
/** Open a film from the films list, and wait until the window shows it (its edit too, when that dock is open). */
async function toFilm(p, name) {
  await row(p, name).locator(".nv2-name").click();
  await p.waitForFunction((n) => document.querySelector(".wt-film b")?.textContent === n, name, { timeout: 5000 });
  await p.waitForFunction(() => !document.querySelector(".edcontent") || document.querySelectorAll(".edit[data-item]").length > 0, null, { timeout: 5000 });
  await p.waitForTimeout(500);
}
/** Where the window is: the player's clock, the Edit dock's view, the docks, the composer and the chat. */
const place = (p, key = STATE_ITEM) =>
  p.evaluate((key) => {
    const sc = document.querySelector(".edscroll");
    const content = document.querySelector(".edcontent");
    const box = document.querySelector(".director .chat");
    return {
      film: document.querySelector(".wt-film b")?.textContent ?? null,
      clock: document.querySelector(".pbar .tc")?.textContent?.trim() ?? null,
      editPlayhead: document.querySelector(".edcorner .num")?.textContent ?? null,
      zoom: content ? Math.round(parseFloat(content.style.width)) : null,
      scroll: sc ? Math.round(sc.scrollLeft) : null,
      selected: [...document.querySelectorAll('.edit[aria-pressed="true"]')].map((e) => e.dataset.item).sort(),
      docks: [...JSON.parse(localStorage.getItem(key)).open.auto].sort(),
      draft: document.querySelector(".comp textarea")?.value ?? null,
      chatScroll: box ? Math.round(box.scrollTop) : null,
    };
  }, key);

await check(`a film left and opened again comes back as it was: playhead, edit zoom, scroll, playhead and selection, docks, chat scroll (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1" });
  await p.waitForSelector('[data-item="clip-1"]');
  await p.waitForTimeout(500);
  // Move everything off where the film opens: the player to 30%, the edit's playhead, a clip
  // selected, zoomed in twice and scrolled, the Mixer opened, the chat scrolled up.
  const trk = await p.locator(".pbar .scrub .trk").boundingBox();
  await p.mouse.click(trk.x + trk.width * 0.3, trk.y + trk.height / 2);
  const ruler = await p.locator(".edruler").boundingBox();
  await p.mouse.click(ruler.x + 260, ruler.y + ruler.height / 2);
  await p.locator('[data-item="clip-3"]').click();
  await p.keyboard.press("=");
  await p.keyboard.press("=");
  await p.waitForTimeout(200);
  await p.evaluate(() => {
    const sc = document.querySelector(".edscroll");
    sc.scrollLeft = 333;
    sc.dispatchEvent(new Event("scroll"));
    const b = document.querySelector(".director .chat");
    b.scrollTop = 60;
    b.dispatchEvent(new Event("scroll"));
  });
  await p.keyboard.press("Control+Alt+a");
  await p.waitForTimeout(400);
  const left = await place(p);
  assert(left.clock !== "00:01:48:06 / 00:10:11:55" && left.editPlayhead !== "00:00:00:00" && left.selected.length && left.scroll === 333 && left.docks.includes("mixer") && left.chatScroll === 60, `the film was not moved first: ${JSON.stringify(left)}`);
  await p.screenshot({ path: join(SHOTS, `nav-place-left-${THEME}.png`) });
  // Another film, where the Mixer is closed again.
  await toFilm(p, "Front Desk Tour");
  await p.keyboard.press("Control+Alt+a");
  await p.waitForTimeout(300);
  await p.screenshot({ path: join(SHOTS, `nav-place-other-${THEME}.png`) });
  await toFilm(p, "Shelf Reset Basics");
  await p.waitForTimeout(500);
  const back = await place(p);
  await p.screenshot({ path: join(SHOTS, `nav-place-back-${THEME}.png`) });
  const lost = Object.keys(left).filter((k) => JSON.stringify(left[k]) !== JSON.stringify(back[k]));
  await c.close();
  assert(!lost.length, `lost on the way back: ${lost.map((k) => `${k} ${JSON.stringify(left[k])} -> ${JSON.stringify(back[k])}`).join("; ")}`);
  assert(e.length === 0, e.join(" | "));
  return `kept ${Object.keys(left).join(", ")}`;
});

await check(`a message typed for one film stays with that film: another film's composer is empty (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1" });
  await p.waitForSelector('[data-item="clip-1"]');
  const box = p.locator(".comp textarea");
  await box.fill("Only for Shelf Reset Basics");
  await toFilm(p, "Front Desk Tour");
  const there = await box.inputValue();
  await p.screenshot({ path: join(SHOTS, `nav-draft-other-${THEME}.png`) });
  await box.fill("Only for Front Desk Tour");
  await toFilm(p, "Shelf Reset Basics");
  const back = await box.inputValue();
  await toFilm(p, "Front Desk Tour");
  const again = await box.inputValue();
  await c.close();
  assert(there === "", `Front Desk Tour's composer showed "${there}", typed for Shelf Reset Basics (Enter would send it to Front Desk Tour's chat)`);
  assert(back === "Only for Shelf Reset Basics", `back in Shelf Reset Basics the composer has "${back}"`);
  assert(again === "Only for Front Desk Tour", `back in Front Desk Tour the composer has "${again}"`);
  assert(e.length === 0, e.join(" | "));
  return "each film's composer keeps its own words";
});

await check(`another film's running message: no Stop here, its film is marked busy in the films list and the switcher, Stop there ends it (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour" });
  await p.waitForSelector('[data-item="clip-1"]');
  // A Director message that waits for an answer: it runs until answered or stopped.
  await p.locator(".comp textarea").fill("Which length should it be?");
  await p.keyboard.press("Enter");
  await p.waitForFunction(() => document.querySelector(".comp .send")?.getAttribute("aria-label") === "Stop", null, { timeout: 5000 });
  await toFilm(p, "Shelf Reset Basics");
  const send = await p.locator(".comp .send").getAttribute("aria-label");
  const marks = await p.evaluate(() => Object.fromEntries([...document.querySelectorAll(".nv2-f")].map((r) => [r.querySelector(".nv2-name")?.textContent, r.querySelector(".nv2-run")?.getAttribute("aria-label") ?? null])));
  await p.locator(".wt-film").click();
  // The switcher (0.9.0: the title bar's film name opens it; 931bac9 had a menu of the first 8 films).
  await p.waitForSelector('.fnd [data-row^="film:"], .pop [role=menuitem]');
  const switcher = await p.evaluate(() =>
    Object.fromEntries(
      document.querySelector(".fnd")
        ? [...document.querySelectorAll('.fnd [data-row^="film:"]')].map((r) => [r.querySelector(".fnd-n")?.textContent ?? "", r.querySelector("small.busy")?.textContent ?? null])
        : [...document.querySelectorAll(".pop [role=menuitem]")].map((r) => [r.querySelector(".ml-l")?.childNodes[0]?.textContent ?? "", r.querySelector("small")?.textContent ?? null]),
    ),
  );
  await p.screenshot({ path: join(SHOTS, `nav-busy-switcher-${THEME}.png`) });
  await p.keyboard.press("Escape");
  await toFilm(p, "Front Desk Tour");
  const stopHere = await p.locator(".comp .send").getAttribute("aria-label");
  await p.locator(".comp .send").click();
  await p.waitForFunction(() => document.querySelector(".comp .send")?.getAttribute("aria-label") === "Send", null, { timeout: 5000 });
  const after = await row(p, "Front Desk Tour").locator(".nv2-run").count();
  await c.close();
  assert(send === "Send", `Shelf Reset Basics' composer offers "${send}": it would stop Front Desk Tour's message`);
  assert(marks["Front Desk Tour"], `the films list doesn't mark Front Desk Tour: ${JSON.stringify(marks)}`);
  assert(marks["Shelf Reset Basics"], `the films list doesn't mark Shelf Reset Basics, whose render job is running: ${JSON.stringify(marks)}`);
  assert(switcher["Front Desk Tour"] && switcher["Shelf Reset Basics"], `the switcher marks: ${JSON.stringify(switcher)}`);
  assert(stopHere === "Stop" && after === 0, `in Front Desk Tour: ${stopHere}, still marked ${after}`);
  assert(e.length === 0, e.join(" | "));
  return `films list ${JSON.stringify(marks)}; switcher "${switcher["Front Desk Tour"]}"`;
});

await check(`an edit render goes on when its film is left: not shown in the other film's Edit dock, its preview plays on return (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ clip: true, query: "?film=Front%20Desk%20Tour" });
  await p.waitForSelector('[data-item="clip-1"]');
  // The Edit dock's playhead off 0 (the ruler, about 5 s in, inside the mock's 12 s preview): the preview finished away plays from there.
  const ruler = await p.locator(".edruler").boundingBox();
  await p.mouse.click(ruler.x + 70, ruler.y + ruler.height / 2);
  await p.waitForTimeout(200);
  const leftAt = await p.evaluate(() => document.querySelector(".edcorner .num")?.textContent ?? null);
  // Hold the render until the test lets it finish.
  await p.evaluate(() => {
    const t = window.__TAURI_INTERNALS__;
    const inner = t.invoke;
    t.invoke = function (cmd, args, opts) {
      if (cmd === "timeline_render") return new Promise((go) => (window.__finishRender = () => go(inner.call(this, cmd, args, opts))));
      return inner.call(this, cmd, args, opts);
    };
  });
  await p.locator(".edhb button", { hasText: "Preview" }).click();
  await p.waitForFunction(() => /Rendering/.test(document.querySelector(".edhb")?.textContent ?? ""));
  await toFilm(p, "Shelf Reset Basics");
  const other = await p.evaluate(() => ({ head: document.querySelector(".edhb")?.textContent ?? "", note: document.querySelector(".editband")?.innerText.includes("Rendering a preview") ?? false }));
  const mark = await row(p, "Front Desk Tour").locator(".nv2-run").getAttribute("aria-label", { timeout: 2000 }).catch(() => null);
  await p.screenshot({ path: join(SHOTS, `nav-render-other-${THEME}.png`) });
  await p.evaluate(() => window.__finishRender());
  await p.waitForTimeout(800);
  // A preview file slower to open than playIn's 350 ms wait before play (a big file, a busy disk):
  // its first answer comes after 900 ms.
  let slow = true;
  await p.route("**/preview-clip.mp4", async (route) => {
    if (slow) {
      slow = false;
      await new Promise((go) => setTimeout(go, 900));
    }
    return serveClip(route);
  });
  await toFilm(p, "Front Desk Tour");
  await p.waitForFunction(() => /Edit preview/.test(document.querySelector(".srcov")?.textContent ?? ""), null, { timeout: 4000 }).catch(() => {});
  // Once the preview really plays, where it plays from.
  await p.waitForFunction(() => {
    const v = document.querySelector(".stage video");
    return !!v && v.readyState >= 2 && !v.paused;
  }, null, { timeout: 8000 }).catch(() => {});
  await p.waitForTimeout(500);
  const shown = await p.evaluate(() => document.querySelector(".srcov")?.textContent ?? null);
  const backAt = await p.evaluate(() => ({ edit: document.querySelector(".edcorner .num")?.textContent ?? null, clock: document.querySelector(".pbar .tc")?.textContent?.trim() ?? null }));
  await p.screenshot({ path: join(SHOTS, `nav-render-back-${THEME}.png`) });
  await c.close();
  // hh:mm:ss:ff, as frames at 30 a second is enough to order two of them.
  const tcAt = (tc) => {
    const m = /(\d+):(\d+):(\d+):(\d+)/.exec(tc ?? "");
    return m ? ((+m[1] * 60 + +m[2]) * 60 + +m[3]) * 100 + +m[4] : -1;
  };
  assert(tcAt(leftAt) >= 300, `the Edit dock's playhead was not moved off the start first: ${leftAt}`);
  assert(tcAt(backAt.edit) >= tcAt(leftAt) && tcAt(backAt.clock) >= tcAt(leftAt), `left at ${leftAt}, the preview played from the start on return: the Edit dock shows ${backAt.edit}, the clock ${backAt.clock}`);
  assert(!/Rendering/.test(other.head) && !other.note, `Shelf Reset Basics' Edit dock shows Front Desk Tour's render: ${JSON.stringify(other)}`);
  assert(mark && /Rendering a preview/.test(mark), `the films list marks Front Desk Tour: ${mark}`);
  assert(shown && /Edit preview/.test(shown), `back in Front Desk Tour the player shows "${shown}", not the preview`);
  assert(e.length === 0, e.join(" | "));
  return `marked "${mark}"; left at ${leftAt}, on return the player shows "${shown}" at ${backAt.clock}, the Edit dock at ${backAt.edit}`;
});

await check(`the films list keeps its order when a film is clicked (${THEME})`, async () => {
  const { page: p, ctx: c } = await open();
  await p.waitForSelector('[data-item="clip-1"]');
  const order = () => p.locator(".nv2-f .nv2-name").allTextContents();
  const before = await order();
  await toFilm(p, before.at(-1) === "Budget Walkthrough" ? before.at(-2) : before.at(-1));
  const after = await order();
  await c.close();
  assert(JSON.stringify(before) === JSON.stringify(after), `${before.join(", ")} -> ${after.join(", ")}`);
  return after.join(", ");
});

await check(`choosing a project shows its films and leaves the film on screen open (${THEME})`, async () => {
  // 0.9.2 newcomer test: choosing a project used to open its last film at once, and a film was opened by mistake.
  const { page: p, ctx: c, errors: e } = await open();
  await p.waitForSelector('[data-item="clip-1"]');
  const before = await place(p);
  await p.locator(".nv2-proj").click();
  await p.locator(".pop [role=menuitem]", { hasText: "Planning" }).click();
  await p.waitForTimeout(800);
  const w = await place(p);
  const head = (await p.locator(".nv2-proj").textContent())?.trim();
  const listed = await p.locator(".nv2-f .nv2-name").allTextContents();
  await p.screenshot({ path: join(SHOTS, `nav-project-${THEME}.png`) });
  await c.close();
  assert(w.film === before.film, `choosing Planning opened ${w.film} (was ${before.film})`);
  assert(/Planning/.test(head ?? "") && listed.length > 0 && !listed.includes(before.film), `the panel: "${head}" lists ${listed.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return `Planning listed (${listed.join(", ")}); ${w.film} stays open`;
});

await check(`the Scopes dock's pictures go when another film opens (${THEME})`, async () => {
  // The newcomer's case: a film made by its chat, its clip's scopes showing, then a new film with no clip yet.
  const { page: p, ctx: c, errors: e } = await open({ query: "?clip=1&chats=1", docks: ["director", "look", "scopes"], clip: true });
  await p.waitForSelector('[data-dock="look"] [data-pro-look]', { timeout: 30000 });
  await p.waitForSelector('[data-dock="scopes"] [data-scope-picture]', { timeout: 20000 });
  await p.keyboard.press("Control+n");
  await p.locator('.dlg input[aria-label="Film name"]').fill("Scopes check");
  await p.locator(".dlg button", { hasText: /Make an empty film|Just make the folder/ }).click();
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Scopes check", null, { timeout: 5000 });
  await p.waitForSelector('[data-dock="look"] [data-pro-look]', { timeout: 5000 });
  await p.waitForTimeout(1500);
  const left = await p.evaluate(() => ({ picture: !!document.querySelector('[data-dock="scopes"] [data-scope-picture]'), says: document.querySelector('[data-dock="scopes"] .sc-empty, [data-dock="scopes"] .sc-note')?.textContent ?? null }));
  await p.screenshot({ path: join(SHOTS, `nav-scopes-new-film-${THEME}.png`) });
  await c.close();
  assert(!left.picture, `the new film's Scopes dock shows the last film's scope: ${JSON.stringify(left)}`);
  assert(e.length === 0, e.join(" | "));
  return `no scope until the new film has a clip: "${left.says}"`;
});

/* ------------------------------------------------------------ getting anywhere: switcher, Ctrl+Tab, Back, Ctrl+K (0.9.0) */

/** Every command shell/commands.ts defines, by id. */
const COMMAND_IDS = (() => {
  const src = readFileSync(join(here, "..", "src", "shell", "commands.ts"), "utf8");
  const body = src.slice(src.indexOf("export const COMMANDS"), src.indexOf("export const MENUS"));
  return [...body.matchAll(/^ {2}"([a-z0-9]+\.[a-z0-9.]+)": \{/gm)].map((m) => m[1]);
})();
/** Every panel state/ui.ts names. */
const DOCK_IDS = (() => {
  const src = readFileSync(join(here, "..", "src", "state", "ui.ts"), "utf8");
  const body = src.slice(src.indexOf("export const DOCK_NAMES"), src.indexOf("};", src.indexOf("export const DOCK_NAMES")));
  return [...body.matchAll(/^ {2}([a-z]+): "/gm)].map((m) => m[1]);
})();
const rowsOf = (p) =>
  p.$$eval(".fnd-r", (rs) => rs.map((r) => ({ key: r.getAttribute("data-row"), cmds: (r.getAttribute("data-cmds") ?? "").split(" ").filter(Boolean), name: r.querySelector(".fnd-n")?.textContent ?? "", sub: r.querySelector("small")?.textContent ?? "", tag: r.querySelector(".fnd-tag")?.textContent ?? "", key2: r.querySelector(".kbd")?.textContent ?? "" })));
const filmNow = (p) => p.evaluate(() => document.querySelector(".wt-film b")?.textContent ?? null);
async function finderOpen(p, mode) {
  await p.waitForSelector(`.fnd[data-finder="${mode}"] input`, { timeout: 3000 });
}

await check(`Ctrl+K finds every command in commands.ts by its name, every panel, and settings, and runs what it finds (${THEME})`, async () => {
  assert(COMMAND_IDS.length > 60 && DOCK_IDS.length > 10, `read ${COMMAND_IDS.length} commands, ${DOCK_IDS.length} panels`);
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME });
  await p.waitForSelector('[data-item="clip-1"]');
  await p.keyboard.press("Control+K");
  await finderOpen(p, "palette");
  await p.screenshot({ path: join(SHOTS, `nav-palette-${THEME}.png`) });
  // Each command's own name, as the menus show it, finds it among the first rows.
  const labels = await p.evaluate(async (ids) => {
    const { COMMANDS } = await import("/src/shell/commands.ts");
    return Object.fromEntries(ids.map((id) => [id, COMMANDS[id]?.label ?? null]));
  }, COMMAND_IDS);
  const missing = [];
  for (const id of COMMAND_IDS) {
    if (id === "edit.palette") continue;
    await p.fill(".fnd input", labels[id].replace(/(…|\.\.\.)$/, ""));
    const rows = (await rowsOf(p)).slice(0, 6);
    if (!rows.some((r) => r.cmds.includes(id))) missing.push(`${id} ("${labels[id]}")`);
  }
  const panels = [];
  for (const d of DOCK_IDS) {
    await p.fill(".fnd input", "");
    const all = await rowsOf(p);
    if (!all.some((r) => r.cmds.includes(`dock.${d}`) && r.tag === "Panel")) panels.push(d);
  }
  // Settings, by a word a newcomer would use.
  const found = {};
  for (const q of ["warmth", "theme", "which ai", "loudness", "library location"]) {
    await p.fill(".fnd input", q);
    found[q] = (await rowsOf(p)).slice(0, 3).map((r) => `${r.name} [${r.tag}] ${r.sub}`);
  }
  await p.fill(".fnd input", "expo");
  await p.screenshot({ path: join(SHOTS, `nav-palette-search-${THEME}.png`) });
  // Enter runs the first: a panel opens.
  await p.fill(".fnd input", "audio mixer");
  await p.keyboard.press("Enter");
  const mixer = await p.waitForSelector('[data-dock="mixer"]', { timeout: 3000 }).then(() => true, () => false);
  // A setting in the chat's box opens its picker.
  await p.keyboard.press("Control+K");
  await finderOpen(p, "palette");
  await p.fill(".fnd input", "which ai");
  await p.keyboard.press("Enter");
  const models = await p.waitForSelector(".pop.mpop", { timeout: 3000 }).then(() => true, () => false);
  await c.close();
  assert(!missing.length, `not found by name: ${missing.join(", ")}`);
  assert(!panels.length, `panels missing: ${panels.join(", ")}`);
  assert(/Warmth \[Setting\] Look panel/.test(found.warmth[0] ?? ""), `warmth: ${JSON.stringify(found.warmth)}`);
  assert(found.theme.some((r) => /light and dark/i.test(r)), `theme: ${JSON.stringify(found.theme)}`);
  assert(/Which AI answers/.test(found["which ai"][0] ?? ""), `which ai: ${JSON.stringify(found["which ai"])}`);
  assert(found.loudness.some((r) => /Loudness \[Setting\] Audio mixer/.test(r)), `loudness: ${JSON.stringify(found.loudness)}`);
  assert(/Library location/.test(found["library location"][0] ?? ""), `library location: ${JSON.stringify(found["library location"])}`);
  assert(mixer, "Enter on Audio mixer did not open it");
  assert(models, "Which AI answers in the chat did not open the model picker");
  assert(e.length === 0, e.join(" | "));
  return `${COMMAND_IDS.length - 1} commands and ${DOCK_IDS.length} panels found by name; warmth: ${found.warmth[0]}`;
});

await check(`the film switcher (title bar film name, Ctrl+O from anywhere) finds every film and project; a film opens, a project shows its films (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME });
  await p.waitForSelector('[data-item="clip-1"]');
  await p.locator(".wt-film").click();
  await finderOpen(p, "films");
  const all = await rowsOf(p);
  const films = await p.evaluate(async () => (await import("/src/state/library.ts")).lib.data?.films.filter((f) => !f.archived).map((f) => f.path) ?? []);
  const projects = await p.evaluate(async () => (await import("/src/state/library.ts")).lib.data?.projects.filter((x) => !x.archived).map((x) => x.id) ?? []);
  const noFilm = films.filter((f) => !all.some((r) => r.key === `film:${f}`));
  const noProject = projects.filter((id) => !all.some((r) => r.key === `project:${id}`));
  await p.keyboard.type("missing loaf");
  await p.screenshot({ path: join(SHOTS, `nav-switcher-search-${THEME}.png`) });
  await p.keyboard.press("Enter");
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "The Missing Loaf", null, { timeout: 5000 });
  // From another workspace, one click beside "Back to"; a project shows its films in the project panel and opens
  // none (0.9.2: it used to open one at once, and a newcomer opened a film by mistake).
  await p.keyboard.press("Control+3");
  await p.locator(".wt-sw").click();
  await finderOpen(p, "films");
  await p.keyboard.type("planning");
  const pilots = (await rowsOf(p))[0];
  await p.keyboard.press("Enter");
  await p.waitForFunction((n) => document.querySelector(".nv2-proj")?.textContent?.includes(n), pilots?.name ?? "Planning", { timeout: 5000 }).catch(() => {});
  const opened = await filmNow(p);
  const shown = (await p.locator(".nv2-proj").textContent().catch(() => ""))?.trim();
  await p.keyboard.press("Control+O");
  await finderOpen(p, "films");
  await p.screenshot({ path: join(SHOTS, `nav-switcher-${THEME}.png`) });
  await c.close();
  assert(films.length > 5 && !noFilm.length, `films not in the switcher: ${noFilm.join(", ")}`);
  assert(!noProject.length, `projects not in the switcher: ${noProject.join(", ")}`);
  assert(pilots?.tag === "Project", `"planning" first row: ${JSON.stringify(pilots)}`);
  assert(opened === "The Missing Loaf" && shown === pilots.name, `choosing the project ${pilots.name}: the panel shows "${shown}", the film open is ${opened}`);
  assert(e.length === 0, e.join(" | "));
  return `${films.length} films, ${projects.length} projects; the project panel shows ${shown}, ${opened} stays open`;
});

await check(`Ctrl+Tab moves between the films used last; Back (Alt+Left, the mouse's back button) returns where the window was (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME });
  await p.waitForSelector('[data-item="clip-1"]');
  await toFilm(p, "Budget Walkthrough");
  await p.keyboard.down("Control");
  await p.keyboard.press("Tab");
  await p.waitForSelector(".fnd-cycle .fnd-r.on", { timeout: 3000 });
  const marked = await p.$eval(".fnd-cycle .fnd-r.on .fnd-n", (n) => n.textContent);
  await p.screenshot({ path: join(SHOTS, `nav-cycle-${THEME}.png`) });
  await p.keyboard.up("Control");
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Front Desk Tour", null, { timeout: 5000 });
  await p.keyboard.press("Control+Tab");
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Budget Walkthrough", null, { timeout: 5000 });
  // Back: Machines, then Alt+Left to the film, again to the one before; Alt+Right forward; the mouse's back button.
  await p.keyboard.press("Control+3");
  await p.waitForSelector('.vsw button[data-view="machines"][aria-selected="true"]');
  await p.keyboard.press("Alt+ArrowLeft");
  await p.waitForSelector('.vsw button[data-view="studio"][aria-selected="true"]', { timeout: 3000 });
  const back1 = await filmNow(p);
  await p.keyboard.press("Alt+ArrowLeft");
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Front Desk Tour", null, { timeout: 5000 }).catch(() => {});
  const back2 = await filmNow(p);
  await p.keyboard.press("Alt+ArrowRight");
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Budget Walkthrough", null, { timeout: 5000 }).catch(() => {});
  const fwd = await filmNow(p);
  await p.evaluate(() => window.dispatchEvent(new MouseEvent("mouseup", { button: 3, bubbles: true })));
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Front Desk Tour", null, { timeout: 5000 }).catch(() => {});
  const mouse = await filmNow(p);
  // The switcher offers Back too.
  await p.keyboard.press("Alt+ArrowRight");
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Budget Walkthrough", null, { timeout: 5000 }).catch(() => {});
  await p.locator(".wt-film").click();
  await finderOpen(p, "films");
  const first = (await rowsOf(p))[0];
  await c.close();
  assert(marked === "Front Desk Tour", `Ctrl+Tab marked ${marked}`);
  assert(back1 === "Budget Walkthrough" && back2 === "Front Desk Tour" && fwd === "Budget Walkthrough", `Alt+Left ${back1}, then ${back2}; Alt+Right ${fwd}`);
  assert(mouse === "Front Desk Tour", `the mouse's back button: ${mouse}`);
  assert(first?.key === "go:back" && /Back to Front Desk Tour/.test(first.name), `the switcher's first row: ${JSON.stringify(first)}`);
  assert(e.length === 0, e.join(" | "));
  return `Ctrl+Tab ${marked}; Back ${back1} then ${back2}; switcher "${first.name}"`;
});

await check(`Help > Keyboard shortcuts (Ctrl+/) lists them by menu, with search (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME });
  await p.waitForSelector('[data-item="clip-1"]');
  await p.keyboard.press("Control+/");
  await finderOpen(p, "keys");
  const groups = await p.$$eval(".fnd-h", (h) => h.map((x) => x.textContent));
  await p.screenshot({ path: join(SHOTS, `nav-keys-${THEME}.png`) });
  await p.keyboard.type("split");
  const split = (await rowsOf(p))[0];
  await p.fill(".fnd input", "open a film");
  const sw = (await rowsOf(p)).map((r) => `${r.name} ${r.key2}`);
  await c.close();
  for (const g of ["File", "Edit", "View", "Edit timeline"]) assert(groups.includes(g), `no ${g} group: ${groups.join(", ")}`);
  assert(new Set(groups).size === groups.length, `a group shows twice: ${groups.join(", ")}`);
  assert(split?.name === "Split the clip at the playhead" && split.key2 === "S", `split: ${JSON.stringify(split)}`);
  assert(e.length === 0, e.join(" | "));
  return `groups ${groups.join(", ")}; ${sw.join("; ")}`;
});

/* ------------------------------------------------------------ starting a film, adding media (0.9.0) */

/** New film (Ctrl+N), named, made empty: 931bac9 called that button "Just make the folder". */
async function emptyFilm(p, name) {
  await p.keyboard.press("Control+n");
  await p.locator('.dlg input[aria-label="Film name"]').fill(name);
  await p.locator(".dlg button", { hasText: /Make an empty film|Just make the folder/ }).click();
  await p.waitForFunction((n) => document.querySelector(".wt-film b")?.textContent === n, name, { timeout: 5000 });
  await p.waitForTimeout(600);
}

await check(`New film offers Edit my footage and Let AI write it; footage goes on the Edit timeline; an empty film says what to do first (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1&edit=none", theme: THEME });
  await p.waitForSelector(".vsw");
  await p.keyboard.press("Control+n");
  await p.waitForSelector(".dlg");
  const ways = await p.$$eval('.dlg [role="radiogroup"] [role="radio"]', (r) => r.map((x) => x.querySelector("b")?.textContent));
  await p.screenshot({ path: join(SHOTS, `nav-new-film-${THEME}.png`) });
  // Let AI write it: with no brief yet, the dialog says what to do, and Make the film waits for it.
  await p.locator('.dlg [data-way="ai"]').click().catch(() => {});
  const aiHint = await p.locator(".dlg .nfh").first().textContent().catch(() => "");
  const makeOff = await p.locator(".dlg button", { hasText: "Make the film" }).isDisabled().catch(() => null);
  // Edit my footage: made, the picker opens, the footage is the edit.
  await p.locator('.dlg [data-way="footage"]').click().catch(() => {});
  await p.locator('.dlg input[aria-label="Film name"]').fill("Footage film");
  const go = p.locator(".dlg button", { hasText: "Make it and add media" });
  const hasGo = (await go.count()) > 0;
  if (hasGo) await go.click();
  else await p.keyboard.press("Escape");
  let items = 0;
  let assets = [];
  if (hasGo) {
    await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Footage film", null, { timeout: 5000 });
    await p.waitForFunction(() => document.querySelectorAll(".edit[data-item]").length > 0, null, { timeout: 8000 }).catch(() => {});
    items = await p.locator(".edit[data-item]").count();
    assets = await p.$$eval('[data-dock="assets"] .arow b', (r) => r.map((x) => x.textContent));
    await p.screenshot({ path: join(SHOTS, `nav-footage-film-${THEME}.png`) });
  }
  // An empty film: the stage says what to do first, with buttons.
  await emptyFilm(p, "Empty film");
  const first = await p.evaluate(() => ({ text: document.querySelector(".frame.empty .ph-in")?.textContent ?? "", buttons: [...document.querySelectorAll(".frame.empty .ph-in button")].map((b) => b.textContent.trim()) }));
  await p.screenshot({ path: join(SHOTS, `nav-empty-film-${THEME}.png`) });
  await c.close();
  assert(ways.join("|") === "Edit my footage|Let AI write it", `New film's ways: ${JSON.stringify(ways)}`);
  assert(makeOff === true && /Say what the film is for/.test(aiHint ?? ""), `with no brief: Make the film off ${makeOff}, hint "${aiHint}"`);
  assert(hasGo && items > 0 && assets.includes("picked-photo.jpg"), `Edit my footage: ${hasGo ? `${items} items on the edit, assets ${JSON.stringify(assets)}` : "no Make it and add media button"}`);
  assert(first.buttons.includes("Add media…") && first.buttons.includes("Ask the Director"), `an empty film's stage: ${JSON.stringify(first)}`);
  assert(e.length === 0, e.join(" | "));
  return `ways ${ways.join(", ")}; footage film: ${items} items, ${assets.join(", ")}; empty film: ${first.buttons.join(", ")}`;
});

await check(`Add media: File menu with Ctrl+I, the Assets panel's labelled button and the empty edit's button (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1&edit=none", theme: THEME, docks: ["director", "edit", "assets"] });
  await p.waitForSelector(".vsw");
  await emptyFilm(p, "Media film");
  await p.locator('.mb .menu button[data-menu="File"]').dispatchEvent("mousedown");
  await p.waitForSelector(".pop [role=menuitem]");
  const fileRow = await p.evaluate(() => [...document.querySelectorAll(".pop [role=menuitem]")].map((r) => r.textContent.trim()).find((t) => /^Add media/.test(t)) ?? null);
  await p.screenshot({ path: join(SHOTS, `nav-file-add-media-${THEME}.png`) });
  await p.keyboard.press("Escape");
  const assetsBtn = await p.locator('[data-dock="assets"] button', { hasText: "Add media" }).count();
  const emptyBtn = await p.locator(".edempty button", { hasText: "Add media" }).count();
  await p.keyboard.press("Control+i");
  await p.waitForFunction(() => [...document.querySelectorAll('[data-dock="assets"] .arow b')].some((b) => b.textContent === "picked-photo.jpg"), null, { timeout: 5000 }).catch(() => {});
  const added = await p.$$eval('[data-dock="assets"] .arow b', (r) => r.map((x) => x.textContent));
  await p.waitForFunction(() => document.querySelectorAll(".edit[data-item]").length > 0, null, { timeout: 8000 }).catch(() => {});
  const items = await p.locator(".edit[data-item]").count();
  await p.screenshot({ path: join(SHOTS, `nav-added-media-${THEME}.png`) });
  await c.close();
  assert(/Add media.*Ctrl\+I/.test(fileRow ?? ""), `File menu: ${fileRow}`);
  assert(assetsBtn === 1 && emptyBtn === 1, `labelled Add media buttons: Assets ${assetsBtn}, empty edit ${emptyBtn}`);
  assert(added.includes("picked-photo.jpg") && items > 0, `Ctrl+I: assets ${JSON.stringify(added)}, ${items} items on the edit`);
  assert(e.length === 0, e.join(" | "));
  return `File menu "${fileRow}"; Ctrl+I added ${added.join(", ")} and started the edit (${items} items)`;
});

await check(`Export video: Ctrl+E and the Edit timeline's button open one sheet (what, format, where it's saved, Start); the panels keep no fields that save nowhere (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME, docks: ["director", "edit", "export", "look"] });
  await p.waitForSelector('[data-item="clip-1"]');
  const header = await p.$$eval(".edhb button", (bs) => bs.map((x) => x.textContent.trim()).filter(Boolean));
  await p.keyboard.press("Control+e");
  const sheet = await p.waitForSelector(".dlg [data-export-form]", { timeout: 3000 }).then(() => true, () => false);
  let what = "", where = "", formats = [], call = null;
  if (sheet) {
    what = await p.textContent(".dlg [data-export-what]");
    where = await p.textContent(".dlg [data-export-where]");
    formats = await p.$$eval(".dlg [data-format]", (r) => r.map((x) => x.getAttribute("data-format")));
    await p.screenshot({ path: join(SHOTS, `nav-export-sheet-${THEME}.png`) });
    await p.click('.dlg [data-format="hevc10"]');
    await p.click(".dlg [data-export-start]");
    await p.waitForFunction(() => window.__rwPreview.timelineCalls().some((x) => x.cmd === "timeline_render" && x.args.quality === "final"), null, { timeout: 5000 }).catch(() => {});
    call = await p.evaluate(() => window.__rwPreview.timelineCalls().filter((x) => x.cmd === "timeline_render").at(-1)?.args ?? null);
  }
  // The Edit timeline's own button opens the same sheet.
  await p.waitForFunction(() => !document.querySelector(".edhb button[disabled]"), null, { timeout: 5000 }).catch(() => {});
  const own = p.locator(".edhb button", { hasText: "Export video" });
  const ownOpens = (await own.count()) ? await own.click().then(() => p.waitForSelector(".dlg [data-export-form]", { timeout: 3000 }).then(() => true, () => false)) : false;
  await p.keyboard.press("Escape");
  // Fields that were shown but kept nowhere (Frames, Format, Color, Loudness, Also; Look, Cuts, Type, Colors).
  const stubs = await p.evaluate(() => [...document.querySelectorAll('[data-dock="export"] .fr label, [data-dock="look"] .fr label')].map((l) => l.textContent.trim()).filter((t) => t !== "Captions"));
  const panel = await p.locator('[data-dock="export"] [data-export-form]').count();
  await p.screenshot({ path: join(SHOTS, `nav-export-panel-${THEME}.png`) });
  await c.close();
  assert(header.includes("Export video") && header.includes("Send to another editor") && header.includes("Open from another editor"), `the Edit timeline's header: ${header.join(", ")}`);
  assert(sheet, "Ctrl+E opened no Export video sheet");
  assert(/The edit on the Edit timeline/.test(what) && /Front Desk Tour\\out/.test(where) && formats.length === 5, `the sheet: ${what} | ${where} | ${formats.join(",")}`);
  assert(call?.format === "hevc10" && call.quality === "final", `Start rendered ${JSON.stringify(call)}`);
  assert(ownOpens, "the Edit timeline's Export video did not open the sheet");
  assert(panel === 1 && !stubs.length, `the Export panel shows the sheet's choices: ${panel}; fields that save nowhere: ${stubs.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${what}; ${where.replace("Saved in", "saved in ").replace("Show the folder", "")}; Start sent ${call.format}`;
});

/* ------------------------------------------------------------ plain words and room (0.9.0) */

const tipOf = (el) => el?.getAttribute("data-tip") ?? el?.getAttribute("title") ?? "";

await check(`a long film name is cut in the middle, so its end shows, with the whole name in its tooltip: the films list and the title bar (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?edit=none", theme: THEME, width: 1280 });
  const name = "Spring floor walkthrough for the north store team, second take 20261207-132401";
  await p.keyboard.press("Control+n");
  await p.locator('.dlg input[aria-label="Film name"]').fill(name);
  await p.locator(".dlg button", { hasText: /Make an empty film|Just make the folder/ }).click();
  await p.waitForFunction(() => !document.querySelector(".dlg"), null, { timeout: 5000 });
  await p.waitForTimeout(800);
  const got = await p.evaluate((name) => {
    const tipOf = (el) => el?.getAttribute("data-tip") ?? el?.getAttribute("title") ?? "";
    const btn = [...document.querySelectorAll(".nv2-f .nv2-name")].find((b) => tipOf(b).includes(name) || b.textContent.startsWith("Spring floor"));
    const text = btn?.querySelector("span:last-of-type");
    const bar = document.querySelector(".mb .wt-film");
    return {
      list: text?.textContent ?? null,
      listCut: text ? text.scrollWidth > text.clientWidth + 1 : null,
      listTip: [tipOf(btn), tipOf(text)].join(" | "),
      bar: bar?.querySelector("b")?.textContent ?? null,
      barCut: bar ? bar.scrollWidth > bar.clientWidth + 1 : null,
      barTip: tipOf(bar),
    };
  }, name);
  await p.screenshot({ path: join(SHOTS, `nav-long-name-${THEME}.png`) });
  await c.close();
  assert(got.list && /…/.test(got.list) && /132401$/.test(got.list) && !got.listCut, `the films list shows "${got.list}" (cut at its end by the box: ${got.listCut})`);
  assert(got.listTip.includes(name), `the films list's tooltip: ${got.listTip}`);
  assert(got.bar && /132401$/.test(got.bar) && !got.barCut && got.barTip.includes(name), `the title bar shows "${got.bar}" (cut at its end: ${got.barCut}), tooltip ${JSON.stringify(got.barTip)}`);
  assert(e.length === 0, e.join(" | "));
  return `films list "${got.list}"; title bar "${got.bar}"`;
});

await check(`a short film name shows whole, with its space before " · Final": the title bar and the films list (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME, width: 1280, docks: ["director"] });
  await p.waitForSelector(".vsw");
  await p.waitForTimeout(800);
  const got = await p.evaluate(() => {
    const bar = document.querySelector(".mb .wt-film");
    const b = bar?.querySelector("b");
    // The gap the page draws between the name and the "·" after it.
    let gap = null;
    if (bar && b) {
      const walk = document.createTreeWalker(bar, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        const t = walk.currentNode;
        if (b.contains(t) || !t.data.includes("·")) continue;
        const r = document.createRange();
        r.setStart(t, t.data.indexOf("·"));
        r.setEnd(t, t.data.indexOf("·") + 1);
        gap = Math.round((r.getBoundingClientRect().left - b.getBoundingClientRect().right) * 10) / 10;
        break;
      }
    }
    const row = [...document.querySelectorAll(".nv2-f .nv2-name")].find((x) => /Front De/.test(x.textContent));
    return { bar: b?.textContent ?? null, gap, list: row?.querySelector("span:last-of-type")?.textContent ?? null };
  });
  await p.screenshot({ path: join(SHOTS, `nav-short-name-${THEME}.png`), clip: { x: 0, y: 0, width: 1280, height: 200 } });
  await c.close();
  assert(got.bar === "Front Desk Tour", `the title bar shows "${got.bar}" with room to spare`);
  assert(got.gap !== null && got.gap >= 2, `the title bar draws ${got.gap} px between the name and " · Final"`);
  assert(got.list === "Front Desk Tour", `the films list shows "${got.list}"`);
  assert(e.length === 0, e.join(" | "));
  return `title bar "${got.bar}", ${got.gap} px before the "·"; films list "${got.list}"`;
});

await check(`the menu says Panels, not Docks: Lock panels, Reset panels, and a panel's close says the Panels menu reopens it (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME, docks: ["director", "edit", "look"] });
  await p.waitForSelector('[data-item="clip-1"]');
  const menus = await p.locator(".mb button[data-menu]").evaluateAll((bs) => bs.map((b) => b.getAttribute("data-menu")));
  let items = "";
  if (menus.includes("Panels")) {
    await p.locator('button[data-menu="Panels"]').click();
    items = await p.locator(".pop.menu-dd").first().innerText();
    await p.keyboard.press("Escape");
  }
  const close = await p.evaluate(() => {
    const b = [...document.querySelectorAll('[data-dock="look"] .dh button')].find((x) => /^Close/.test(x.getAttribute("data-tip") ?? x.getAttribute("title") ?? ""));
    return b?.getAttribute("data-tip") ?? b?.getAttribute("title") ?? null;
  });
  await c.close();
  assert(menus.includes("Panels") && !menus.includes("Docks"), `the menus: ${menus.join(", ")}`);
  assert(/Lock panels/.test(items) && /Reset panels/.test(items) && !/docks/i.test(items), `the Panels menu: ${items.replace(/\s+/g, " ")}`);
  assert(close && /Panels menu/.test(close), `the Look panel's close: ${close}`);
  assert(e.length === 0, e.join(" | "));
  return `menus ${menus.join(", ")}; close "${close}"`;
});

await check(`Manual opens two panels under the player, which fit a 1280 px window without scrolling sideways; the others are in the Panels menu (${THEME})`, async () => {
  const ctx2 = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  await ctx2.addInitScript(([key, theme]) => {
    if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify({ theme, view: "studio", mode: "auto", onboarded: true }));
  }, [STATE_ITEM, THEME]);
  const p = await ctx2.newPage();
  const e = [];
  p.on("pageerror", (x) => e.push(String(x)));
  await p.goto(URL0 + "?film=Front%20Desk%20Tour");
  await p.waitForSelector(".vsw");
  await p.waitForTimeout(800);
  // Manual, as a person picks it: the switch by the player.
  await p.locator('.mode [role="radio"]', { hasText: "MANUAL" }).click();
  await p.waitForTimeout(800);
  const row = await p.evaluate(() => {
    const r = document.querySelector(".dockrow");
    return r ? { docks: [...r.children].map((d) => d.getAttribute("data-dock")).filter(Boolean), client: r.clientWidth, scroll: r.scrollWidth } : null;
  });
  await p.screenshot({ path: join(SHOTS, `nav-manual-row-${THEME}.png`) });
  let menu = "";
  if (await p.locator('button[data-menu="Panels"]').count()) {
    await p.locator('button[data-menu="Panels"]').click();
    menu = await p.locator(".pop.menu-dd").first().innerText();
    await p.keyboard.press("Escape");
  }
  await ctx2.close();
  assert(row && row.docks.length >= 1 && row.docks.length <= 3, `Manual's row: ${JSON.stringify(row)}`);
  assert(row.scroll <= row.client + 1, `Manual's row scrolls sideways at 1280 px: ${row.scroll} px of panels in ${row.client} px (${row.docks.join(", ")})`);
  assert(["Scenes", "Assets", "Export"].every((n) => menu.includes(n)), `the Panels menu: ${menu.replace(/\s+/g, " ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${row.docks.join(", ")}: ${row.scroll} px in ${row.client} px`;
});

await check(`names say what they are: the Director, Auto and Manual, the chat's AI and its permissions (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour&chats=1", theme: THEME });
  await p.waitForSelector('[data-item="clip-1"]');
  await p.waitForTimeout(500);
  const tips = await p.evaluate(() => {
    const tipOf = (el) => el?.getAttribute("data-tip") ?? el?.getAttribute("title") ?? "";
    const dh = document.querySelector(".director .dh");
    const dir = [...(dh?.querySelectorAll("span, button") ?? [])].find((x) => x.textContent.trim() === "Director");
    const modes = [...document.querySelectorAll('.mode [role="radio"]')].map((b) => `${b.textContent.trim()}: ${tipOf(b)}`);
    return {
      director: tipOf(dir),
      modes,
      model: tipOf(document.querySelector('.comp [data-picker="model"]')),
      model_text: document.querySelector('.comp [data-picker="model"]')?.textContent.trim() ?? "",
    };
  });
  await c.close();
  assert(/AI chat/.test(tips.director), `the Director's header has no plain words: ${JSON.stringify(tips.director)}`);
  assert(tips.modes.length === 2 && /AI chooses/.test(tips.modes[0]) && /set things yourself/.test(tips.modes[1]), `Auto and Manual: ${tips.modes.join(" | ")}`);
  assert(/Which AI answers/.test(tips.model) && (!/^Auto/.test(tips.model_text) || /Auto picks/.test(tips.model)), `the AI picker "${tips.model_text}": ${tips.model}`);
  assert(e.length === 0, e.join(" | "));
  return `Director "${tips.director}"; ${tips.modes.join(" | ")}; "${tips.model_text}": ${tips.model}`;
});

await check(`Help > Getting started: five steps, each with the button that does it; Add media adds to the film (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour&edit=none", theme: THEME, docks: ["director", "assets"] });
  await p.waitForSelector(".vsw");
  await p.waitForTimeout(800);
  const helpItems = await (async () => {
    await p.locator('button[data-menu="Help"]').click();
    const t = await p.locator(".pop.menu-dd").first().innerText();
    return t;
  })();
  const has = /Getting started/.test(helpItems);
  if (has) {
    await p.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Getting started" }).first().click();
    // The sheet is loaded on first use (a dynamic import): wait for it, as the user does, before reading it.
    await p.locator('.dlg[aria-label="Getting started"] [data-step]').first().waitFor({ timeout: 10000 }).catch(() => {});
  } else await p.keyboard.press("Escape");
  const steps = has ? await p.locator('.dlg[aria-label="Getting started"] [data-step]').evaluateAll((ls) => ls.map((l) => `${l.querySelector("b")?.textContent} [${l.querySelector("button")?.textContent.trim()}]`)) : [];
  if (has) await p.screenshot({ path: join(SHOTS, `nav-getting-started-${THEME}.png`) });
  let added = false;
  if (steps.length) {
    await p.locator('.dlg [data-step="film.media"] button').click();
    await p.waitForFunction(() => document.querySelector('[data-dock="assets"]')?.textContent.includes("picked-photo.jpg"), null, { timeout: 5000 }).catch(() => {});
    added = await p.evaluate(() => !!document.querySelector('[data-dock="assets"]')?.textContent.includes("picked-photo.jpg") && !document.querySelector('.dlg[aria-label="Getting started"]'));
  }
  await c.close();
  assert(has, `the Help menu: ${helpItems.replace(/\s+/g, " ")}`);
  assert(steps.length === 5, `the steps: ${steps.join(" | ")}`);
  assert(added, "its Add media button did not close the sheet and add picked-photo.jpg");
  assert(e.length === 0, e.join(" | "));
  return steps.join(" | ");
});

await check(`Settings has the app's look, Dark or Light, and it switches at once (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ theme: THEME });
  await p.waitForSelector(".vsw");
  await menu(p, "Tools", "Settings");
  await p.waitForSelector(".dlg");
  const group = p.locator('.dlg [role="radiogroup"]', { hasText: "Light" });
  const found = (await group.count()) > 0;
  const seen = [];
  if (found) {
    for (const want of ["Light", "Dark", THEME === "dark" ? "Dark" : "Light"]) {
      await group.locator('[role="radio"]', { hasText: want }).click();
      await p.waitForTimeout(150);
      seen.push(`${want}: ${await p.evaluate(() => (document.documentElement.classList.contains("dark") ? "dark" : "light"))}`);
    }
    await p.screenshot({ path: join(SHOTS, `nav-settings-look-${THEME}.png`) });
  }
  await c.close();
  assert(found, "Settings has no Dark or Light choice");
  assert(seen[0] === "Light: light" && seen[1] === "Dark: dark", seen.join(", "));
  assert(e.length === 0, e.join(" | "));
  return seen.join(", ");
});

await check(`the Export panel at its narrowest shows each value whole, not "Landscape…", for a film and for an edit (${THEME})`, async () => {
  const notes = [];
  for (const [what, query] of [["film", "?film=Front%20Desk%20Tour&edit=none"], ["edit", "?film=Front%20Desk%20Tour"]]) {
    // Beside three other panels, so the row is too narrow and each is at its least width.
    const { page: p, ctx: c, errors: e } = await open({ query, theme: THEME, width: 1280, docks: ["director", "scenes", "mixer", "look", "export"] });
    await p.waitForSelector('[data-dock="export"]');
    await p.waitForTimeout(900);
    const got = await p.evaluate(() => {
      const dock = document.querySelector('[data-dock="export"]');
      const g = document.createElement("canvas").getContext("2d");
      const selects = [...dock.querySelectorAll("select")].map((s) => {
        const cs = getComputedStyle(s);
        g.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
        const text = s.selectedOptions[0]?.text ?? "";
        // A styled select keeps its arrow in its right padding; a native one draws it inside, about 20 px.
        const room = s.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight) - (cs.appearance === "none" ? 0 : 20);
        return { text, need: Math.ceil(g.measureText(text).width), room: Math.floor(room) };
      });
      // No value cut by its box (0.8.x showed "Landscape…", "-14 LUFS, …" and "Nothing el…" here).
      const clipped = [...dock.querySelectorAll("*")]
        .filter((el) => !el.closest(".dh") && el.children.length === 0 && el.textContent.trim() && el.checkVisibility())
        .filter((el) => el.scrollWidth > el.clientWidth + 1 && getComputedStyle(el).overflowX !== "visible")
        .map((el) => el.textContent.trim());
      return { width: Math.round(dock.getBoundingClientRect().width), selects, clipped, words: dock.innerText.length };
    });
    await p.locator('[data-dock="export"]').screenshot({ path: join(SHOTS, `nav-export-panel-${what}-${THEME}.png`) });
    await c.close();
    const cut = got.selects.filter((f) => f.need > f.room);
    assert(got.width <= 260, `${what}: the Export panel is ${got.width} px wide, not at its least`);
    assert(got.words > 40 && (what === "edit" || got.selects.length >= 2), `${what}: the Export panel shows ${JSON.stringify(got)}`);
    assert(!got.clipped.length, `${what}: values cut by their box: ${got.clipped.join(" | ")}`);
    assert(!cut.length, `${what}: values cut off: ${cut.map((f) => `"${f.text}" needs ${f.need} px, has ${f.room}`).join("; ")}`);
    assert(e.length === 0, e.join(" | "));
    notes.push(`${what} at ${got.width} px: ${got.selects.map((f) => `"${f.text}" ${f.need}/${f.room} px`).join(", ") || "no lists"}`);
  }
  return notes.join("; ");
});

await check(`Export video with the Edit timeline closed exports the film's edit, not the film from its script (${THEME})`, async () => {
  // Auto's first layout: the Director, no Edit timeline. The edit is read when Export video opens.
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME, docks: ["director"] });
  await p.waitForSelector(".vsw");
  await p.waitForTimeout(800);
  await p.keyboard.press("Control+e");
  await p.waitForSelector(".dlg [data-export-what]", { timeout: 5000 }).catch(() => {});
  await p.waitForFunction(() => document.querySelector(".dlg [data-export-what]")?.getAttribute("data-export-what") !== "reading", null, { timeout: 5000 }).catch(() => {});
  const what = await p.evaluate(() => ({ kind: document.querySelector(".dlg [data-export-what]")?.getAttribute("data-export-what") ?? null, text: document.querySelector(".dlg [data-export-what]")?.textContent.trim() ?? null }));
  await p.screenshot({ path: join(SHOTS, `nav-export-edit-closed-${THEME}.png`) });
  let call = null;
  if (what.kind === "edit") {
    await p.click(".dlg [data-export-start]");
    await p.waitForFunction(() => window.__rwPreview.timelineCalls().some((x) => x.cmd === "timeline_render" && x.args.quality === "final"), null, { timeout: 5000 }).catch(() => {});
    call = await p.evaluate(() => window.__rwPreview.timelineCalls().filter((x) => x.cmd === "timeline_render").at(-1)?.args ?? null);
  }
  await c.close();
  assert(what.kind === "edit" && /The edit on the Edit timeline/.test(what.text ?? ""), `with the Edit timeline closed, Export video offers: ${JSON.stringify(what)}`);
  assert(call?.quality === "final", `Start rendered ${JSON.stringify(call)}`);
  assert(e.length === 0, e.join(" | "));
  return `${what.text}; Start rendered the edit (${call.format})`;
});

await check(`Film > Publish... opens the Publish panel and shows it, and leaves it open when it already is (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME, width: 1280, docks: ["director", "edit", "scenes", "mixer", "look"] });
  await p.waitForSelector('[data-item="clip-1"]');
  const seen = async () =>
    p.evaluate(() => {
      const d = document.querySelector('[data-dock="accounts"]');
      if (!d) return "closed";
      const r = d.getBoundingClientRect();
      const row = d.closest(".dockrow")?.getBoundingClientRect() ?? { left: 0, right: innerWidth, top: 0, bottom: innerHeight };
      // In sight: some of it inside both the window and the row it scrolls in.
      const x = Math.min(r.right, row.right, innerWidth) - Math.max(r.left, row.left, 0);
      const y = Math.min(r.bottom, row.bottom, innerHeight) - Math.max(r.top, row.top, 0);
      return x > 120 && y > 60 ? "shown" : `out of sight (${Math.round(x)}x${Math.round(y)} px in view)`;
    });
  const states = [];
  for (let i = 0; i < 2; i++) {
    await menu(p, "Film", "Publish");
    await p.waitForTimeout(600);
    states.push(await seen());
  }
  await p.screenshot({ path: join(SHOTS, `nav-publish-${THEME}.png`) });
  await c.close();
  assert(states.join(",") === "shown,shown", `Publish... once, then again: ${states.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return states.join(", ");
});

await check(`every button says what it does: a word, or a tooltip (icon-only ones); the title bar's Find and the Assets panel's Add media have words (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME, docks: ["director", "edit", "scenes", "mixer", "look", "assets", "export"] });
  await p.waitForSelector('[data-item="clip-1"]');
  const unnamed = [];
  const words = {};
  for (const view of ["studio", "library", "machines", "socials"]) {
    await p.locator(`.vsw button[data-view="${view}"]`).click();
    await p.waitForTimeout(700);
    const bad = await p.evaluate(() =>
      [...document.querySelectorAll("button")]
        .filter((b) => b.checkVisibility() && b.getBoundingClientRect().width > 0)
        .filter((b) => !(b.textContent ?? "").trim() && !(b.getAttribute("aria-label") || b.getAttribute("data-tip") || b.getAttribute("title") || "").trim())
        .map((b) => `${b.className || b.tagName} in ${b.closest("[data-dock]")?.getAttribute("data-dock") ?? b.closest("header, nav, .stage, .lib, section, aside")?.className ?? "?"}`),
    );
    unnamed.push(...bad.map((b) => `${view}: ${b}`));
    if (view === "studio")
      Object.assign(
        words,
        await p.evaluate(() => ({
          find: document.querySelector(".mb .r .find")?.textContent.trim() ?? "",
          assets: [...document.querySelectorAll('[data-dock="assets"] .tb2 button')].map((b) => b.textContent.trim()).filter(Boolean).join(", "),
        })),
      );
  }
  await c.close();
  assert(!unnamed.length, `buttons with neither a word nor a tooltip: ${unnamed.join("; ")}`);
  assert(/Find/.test(words.find), `the title bar's search button has no word: "${words.find}"`);
  assert(/Add media/.test(words.assets), `the Assets panel's add button has no word: "${words.assets}"`);
  assert(e.length === 0, e.join(" | "));
  return `no unnamed buttons in four workspaces; title bar "${words.find}"; Assets "${words.assets}"`;
});

/* ------------------------------------------------------------ first steps, Back and the Edit header (0.9.0) */

/** Each visible element's text against what is under it (WCAG ratio): a see-through face is laid over the colours below, a gradient counted at each of its colours. */
const inkOf = (p, sel) =>
  p.evaluate((sel) => {
    const rgba = (s) => {
      const m = s.match(/[\d.]+/g)?.map(Number) ?? [0, 0, 0, 0];
      return [m[0], m[1], m[2], m[3] ?? 1];
    };
    const over = (top, under) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
    const lum = (c) => {
      const f = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
      return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
    };
    const ratio = (a, b) => {
      const [x, y] = [lum(a), lum(b)].sort((m, n) => n - m);
      return (x + 0.05) / (y + 0.05);
    };
    const under = (el) => {
      const layers = [];
      for (let n = el; n; n = n.parentElement) {
        const cs = getComputedStyle(n);
        const stops = cs.backgroundImage !== "none" ? (cs.backgroundImage.match(/rgba?\([^)]*\)/g) ?? []) : [];
        if (stops.length) return { layers, base: stops.map(rgba) };
        const bg = rgba(cs.backgroundColor);
        if (bg[3] >= 1) return { layers, base: [bg] };
        if (bg[3] > 0) layers.push(bg);
      }
      return { layers, base: [[255, 255, 255, 1]] };
    };
    return [...document.querySelectorAll(sel)]
      .filter((el) => el.checkVisibility() && el.textContent.trim())
      .map((el) => {
        const { layers, base } = under(el);
        const ink = rgba(getComputedStyle(el).color);
        const worst = Math.min(
          ...base.map((b) => {
            const face = layers.reduceRight((f, l) => over(l, f), b);
            return ratio(ink[3] < 1 ? over(ink, face) : ink, face);
          }),
        );
        return { text: el.textContent.trim().slice(0, 40), ratio: Math.round(worst * 100) / 100 };
      });
  }, sel);

await check(`an empty film's first steps read on the stage in both looks: every line and button at 4.5:1 or more (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1&edit=none", theme: THEME });
  await emptyFilm(p, "Empty film");
  await p.waitForSelector(".frame.empty [data-first-steps] button");
  const ink = await inkOf(p, ".frame.empty .ph-in b, .frame.empty .ph-in > span:not(.ph-acts), .frame.empty .ph-in button");
  await p.locator(".frame.empty").screenshot({ path: join(SHOTS, `nav-first-steps-ink-${THEME}.png`) });
  await c.close();
  const low = ink.filter((x) => x.ratio < 4.5);
  assert(ink.some((x) => x.text === "Ask the Director") && ink.some((x) => /Add media/.test(x.text)), `the first steps' buttons: ${JSON.stringify(ink)}`);
  assert(!low.length, `too faint: ${low.map((x) => `"${x.text}" ${x.ratio}:1`).join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return ink.map((x) => `${x.text} ${x.ratio}:1`).join("; ");
});

await check(`a short player shows an empty film's whole first steps: the heading and both buttons inside the stage; a taller one keeps the line under the heading (${THEME})`, async () => {
  const look = (p) =>
    p.evaluate(() => {
      const st = document.querySelector(".stage").getBoundingClientRect();
      const inside = (el) => {
        const r = el.getBoundingClientRect();
        return el.checkVisibility() && r.width > 0 && r.top >= st.top - 0.5 && r.bottom <= st.bottom + 0.5 && r.left >= st.left - 0.5 && r.right <= st.right + 0.5;
      };
      const parts = [...document.querySelectorAll(".frame.empty .ph-in b, .frame.empty .ph-in button")];
      const line = document.querySelector(".frame.empty .ph-in > span:not(.ph-acts)");
      return { stage: Math.round(st.height), out: parts.filter((el) => !inside(el)).map((el) => el.textContent.trim()), parts: parts.length, line: !!line?.checkVisibility() && inside(line) };
    });
  // The least window the app allows (960 x 600, tauri.conf.json), the picture's bar dragged up as far as
  // it goes (160 px since 0.9.1; 30% of the window's height, 180 px, before).
  const short = await open({ query: "?chats=1&edit=none", theme: THEME, docks: ["director", "edit", "assets"] });
  await short.page.setViewportSize({ width: 960, height: 600 });
  await emptyFilm(short.page, "Short player film");
  const bar = await short.page.locator('[data-bar="picture"]').boundingBox();
  if (bar) {
    await short.page.mouse.move(bar.x + bar.width / 2, bar.y + bar.height / 2);
    await short.page.mouse.down();
    await short.page.mouse.move(bar.x + bar.width / 2, bar.y - 400, { steps: 8 });
    await short.page.mouse.up();
    await short.page.waitForTimeout(400);
  }
  const a = await look(short.page);
  await short.page.locator(".stage").screenshot({ path: join(SHOTS, `nav-first-steps-short-${THEME}.png`) });
  await short.ctx.close();
  const tall = await open({ query: "?chats=1&edit=none", theme: THEME, docks: ["director"] });
  await emptyFilm(tall.page, "Tall player film");
  const b = await look(tall.page);
  await tall.ctx.close();
  assert(bar && a.stage < 260, `the short player is ${a.stage} px high, not short (the picture's bar ${bar ? "dragged" : "not found"})`);
  assert(a.parts === 3 && !a.out.length, `a ${a.stage} px player cuts off ${JSON.stringify(a.out)} (of ${a.parts})`);
  assert(b.parts === 3 && !b.out.length && b.line, `a ${b.stage} px player: cut ${JSON.stringify(b.out)}, the line under the heading ${b.line ? "shows" : "is gone"}`);
  assert(short.errors.length + tall.errors.length === 0, [...short.errors, ...tall.errors].join(" | "));
  return `${a.stage} px player: heading and buttons inside; ${b.stage} px: the line too`;
});

await check(`the empty edit's Add media puts only the picked files on the timeline: a film with media already gets no edit of all of it, and is told where they went (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1&edit=none", theme: THEME, docks: ["director", "edit", "assets"] });
  await p.waitForSelector(".edempty button");
  await p.waitForSelector('[data-dock="assets"] .arow b', { timeout: 5000 }).catch(() => {});
  const had = await p.$$eval('[data-dock="assets"] .arow b', (r) => r.map((x) => x.textContent));
  await p.evaluate(() => {
    window.__notes = [];
    new MutationObserver(() => {
      const t = document.querySelector("footer.sb .notice")?.textContent?.trim();
      if (t && window.__notes.at(-1) !== t) window.__notes.push(t);
    }).observe(document.body, { subtree: true, childList: true, characterData: true });
  });
  await p.locator(".edempty button", { hasText: "Add media" }).click();
  await p.waitForFunction(() => [...document.querySelectorAll('[data-dock="assets"] .arow b')].some((b) => b.textContent === "picked-photo.jpg"), null, { timeout: 5000 }).catch(() => {});
  await p.waitForTimeout(1500);
  const made = await p.evaluate(() => window.__rwPreview.timelineCalls().filter((x) => x.cmd === "timeline_new").map((x) => x.args.from));
  const items = await p.locator(".edit[data-item]").count();
  const added = await p.$$eval('[data-dock="assets"] .arow b', (r) => r.map((x) => x.textContent));
  const notes = await p.evaluate(() => window.__notes);
  await p.screenshot({ path: join(SHOTS, `nav-add-media-had-media-${THEME}.png`) });
  await c.close();
  assert(had.length > 0 && !had.includes("picked-photo.jpg"), `the film's media before: ${JSON.stringify(had)}`);
  assert(added.includes("picked-photo.jpg"), `the picked file is not in the film's assets: ${JSON.stringify(added)}`);
  assert(!made.includes("assets") && items === 0, `an edit of every asset was made (${JSON.stringify(made)}, ${items} items) for one picked file`);
  assert(notes.some((t) => /assets/i.test(t)), `what the window said: ${JSON.stringify(notes)}`);
  assert(e.length === 0, e.join(" | "));
  return `${had.length} files before; picked-photo.jpg added to the assets, no edit made; "${notes.at(-1)}"`;
});

await check(`Back skips a film that was deleted or moved: the View menu's Back and Alt+Left go to the step before it (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour", theme: THEME });
  await p.waitForSelector('[data-item="clip-1"]');
  // Front Desk Tour, Machines, Front Desk Tour again, then Budget Walkthrough: Back would go to Front Desk Tour, then Machines.
  await p.keyboard.press("Control+3");
  await p.waitForSelector('.vsw button[data-view="machines"][aria-selected="true"]');
  await p.keyboard.press("Control+1");
  await p.waitForSelector('.vsw button[data-view="studio"][aria-selected="true"]');
  await toFilm(p, "Budget Walkthrough");
  // Front Desk Tour goes from the Library, as a delete or a move in Explorer leaves it after a scan.
  await p.evaluate(async () => {
    const m = await import("/src/state/library.ts");
    m.setLib("data", "films", (fs) => fs.filter((f) => f.name !== "Front Desk Tour"));
  });
  await p.waitForTimeout(300);
  await p.locator('.mb .menu button[data-menu="View"]').dispatchEvent("mousedown");
  await p.waitForSelector(".pop [role=menuitem]");
  const row = await p.evaluate(() => [...document.querySelectorAll(".pop [role=menuitem]")].map((r) => r.textContent.trim()).find((t) => /^Back/.test(t)) ?? null);
  await p.keyboard.press("Escape");
  await p.keyboard.press("Alt+ArrowLeft");
  await p.waitForSelector('.vsw button[data-view="machines"][aria-selected="true"]', { timeout: 3000 }).catch(() => {});
  const view = await p.evaluate(() => document.querySelector('.vsw button[aria-selected="true"]')?.getAttribute("data-view"));
  await c.close();
  assert(row && !/Front Desk Tour/.test(row) && /Machines/.test(row) && view === "machines", `the View menu's Back row "${row}"; Alt+Left went to ${view}`);
  assert(e.length === 0, e.join(" | "));
  return `View menu "${row}"; Alt+Left went to ${view}`;
});

await check(`Auto's readout names only what a panel sets: no Format, Loudness or Look; Switch to Manual only where a panel has the control, the shape's Export panel Shape (${THEME})`, async () => {
  const seen = [];
  const wrong = [];
  // A film with an edit (its Export panel has the format, not the shape), and one made from its script.
  for (const query of ["", "?edit=none"]) {
    const { page: p, ctx: c, errors: e } = await open({ theme: THEME, query });
    await p.waitForSelector(".ro button");
    if (query) await p.waitForTimeout(800);
    const n = await p.locator(".ro button").count();
    let manual = null;
    for (let i = 0; i < n; i++) {
      const b = p.locator(".ro button").nth(i);
      const text = (await b.textContent()).trim();
      await b.click();
      await p.waitForSelector(".ml .pr", { timeout: 2000 });
      const sw = p.locator(".ml .pr", { hasText: "Switch to Manual" });
      const has = (await sw.count()) > 0;
      seen.push(`${query ? "script film" : "edit"}: ${text}${has ? " (Switch to Manual)" : ""}`);
      if (/H\.264|4:2:0|Loudness|look$/i.test(text)) wrong.push(`"${text}" is in the readout`);
      if (has && !/×/.test(text)) wrong.push(`"${text}" offers Switch to Manual`);
      if (has && !manual) manual = i;
      await p.keyboard.press("Escape");
      await p.waitForFunction(() => !document.querySelector(".ml"), null, { timeout: 2000 }).catch(() => {});
    }
    // Where it is offered, it opens the panel with the control.
    if (manual !== null) {
      await p.locator(".ro button").nth(manual).click();
      await p.locator(".ml .pr", { hasText: "Switch to Manual" }).click();
      await p.waitForSelector('[data-dock="export"] select[aria-label="Shape"]', { timeout: 3000 }).catch(() => {});
      if (!(await p.locator('[data-dock="export"] select[aria-label="Shape"]').count())) wrong.push(`${query ? "script film" : "edit"}: Switch to Manual opened no Shape control`);
    }
    await c.close();
    assert(e.length === 0, e.join(" | "));
  }
  assert(!wrong.length, `${wrong.join("; ")} (readout: ${seen.join(", ")})`);
  return seen.join("; ");
});

await check(`the Edit header fits from 1024 px up, beside the Director and alone: no control past its edge, no label cut, the row doesn't scroll (${THEME})`, async () => {
  const bad = [];
  const seen = [];
  for (const [layout, docks] of [["beside the Director", ["director", "edit"]], ["alone", ["edit"]]]) {
    for (const state of ["plain", "ai off, clips waiting", "ai on, clips waiting", "rendering"]) {
      const { page: p, ctx: c, errors: e } = await open({ theme: THEME, docks, query: state.startsWith("ai off") ? "?chats=1&aiclips=off" : "?chats=1" });
      await p.waitForSelector('[data-dock="edit"] .dh .edhb');
      await p.waitForFunction(() => document.querySelectorAll(".edit[data-item]").length > 0, null, { timeout: 8000 }).catch(() => {});
      // The AI switch (ai-settings) is in the header once that branch is in; its states only then.
      const ai = (await p.locator("[data-firstpass]").count()) > 0;
      if (state.startsWith("ai") && !ai) {
        await c.close();
        continue;
      }
      await p.evaluate(async (state) => {
        if (state.startsWith("ai")) {
          const fpm = await import("/src/state/firstpass.ts");
          fpm.setFp("waiting", ["a", "b", "c"].map((x) => ({ key: `edit:assets/${x}.mov`, where: "edit", file: `assets/${x}.mov` })));
        }
        if (state === "rendering") (await import("/src/state/edit.ts")).setEd({ rendering: "final", pct: 100 });
      }, state);
      seen.push(`${layout}, ${state}`);
      for (let w = 1024; w <= 1904; w += 40) {
        await p.setViewportSize({ width: w, height: 1000 });
        await p.waitForTimeout(120);
        // The header folds in the frame at the new width, before it is painted: measure once that frame
        // is done (two animation frames), not before it, which a busy machine can reach after 120 ms.
        await p.evaluate(() => new Promise((go) => requestAnimationFrame(() => requestAnimationFrame(go))));
        const m = await p.evaluate(() => {
          const dock = document.querySelector('[data-dock="edit"]');
          const head = dock.querySelector(".dh");
          const hr = head.getBoundingClientRect();
          const right = Math.min(hr.right, dock.getBoundingClientRect().right) + 0.5;
          const name = (el) => (el.getAttribute("aria-label") || el.textContent || el.title).trim().replace(/\s+/g, " ").slice(0, 28);
          const probs = [];
          for (const el of head.querySelectorAll("button, .fpass-st")) {
            if (!el.checkVisibility() || el.parentElement.closest("button")) continue;
            const r = el.getBoundingClientRect();
            if (!r.width) continue;
            if (r.right > right || r.left < hr.left - 0.5) probs.push(`"${name(el)}" past the edge (${Math.round(r.right)} > ${Math.round(right)})`);
            if (el.tagName === "BUTTON" && el.scrollWidth > el.clientWidth + 1) probs.push(`"${name(el)}" cut`);
          }
          if (head.scrollWidth > head.clientWidth + 1) probs.push(`the row scrolls (${head.scrollWidth} > ${head.clientWidth})`);
          return { probs, dock: Math.round(dock.getBoundingClientRect().width) };
        });
        if (m.probs.length) {
          if (!bad.some((b) => b.layout === layout && b.state === state)) await p.locator('[data-dock="edit"] .dh').screenshot({ path: join(SHOTS, `nav-edit-header-${THEME}-${w}.png`) });
          bad.push({ layout, state, w, ...m });
        }
      }
      assert(e.length === 0, e.join(" | "));
      await c.close();
    }
  }
  assert(!bad.length, `${bad.length} widths: ${bad.slice(0, 4).map((b) => `${b.w} px ${b.layout}, ${b.state} (dock ${b.dock}): ${b.probs.join("; ")}`).join(" | ")}`);
  return `fits at 23 widths in each of: ${seen.join("; ")}`;
});

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await ctx.close();
await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
