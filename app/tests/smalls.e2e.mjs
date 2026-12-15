// Headless checks of four small things a newcomer tripped on in 0.9.1 (0.9.2, fix/092-ux-smalls), on the preview:
// - Export video and the player's readout say one frame rate for a film cut on the Edit timeline: the edit's own.
//   Before, the readout showed a script film's 60 beside an edit (and an Export sheet) at 30. The sheet also says
//   where the rate comes from (the first clip of the footage).
// - The Library's card for a film cut on the Edit timeline says Edit, its clips and whether it was exported; it
//   said "Writing" and "0 scenes". A film with no edit keeps its words.
// - The chat's mode button reads the same in the Library as in the film it returns to, with the same menu.
// - Help > Getting started says where titles, music, color and volume are; each entry's button has a tooltip and
//   opens the panel it names (and never closes one that is open).
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/smalls.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (light or dark; default light).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "smalls");
const THEME = process.env.RW_THEME || "light";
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
let warmed = false;
async function open({ view = "studio", query = "", docks = ["director", "edit"], mode = "auto" } = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme: THEME, view, mode, open: { auto: docks, manual: docks }, onboarded: true }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  await page.waitForSelector(".vsw", { timeout: 30000 });
  // The first page after a source change can be reloaded by vite once; let that happen before anything is clicked.
  if (!warmed) {
    warmed = true;
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    await page.waitForSelector(".vsw");
  }
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (THEME === "dark"), `the page is not in the ${THEME} theme`);
  return { page, ctx, errors };
}
const tipOf = (el) => el.evaluate((e) => e.getAttribute("data-tip") ?? e.getAttribute("title") ?? "");
const squash = (s) => (s ?? "").replace(/\s+/g, " ").trim();

/* ------------------------------------------------------------ (a) Export video's frame rate */

await check(`Export video and the player's readout say the edit's own frame rate, and the sheet says where it comes from (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open();
  await p.waitForSelector('[data-item="clip-1"]');
  const read = async () => {
    const fps = await p.evaluate(() => window.__rwPreview.timeline().fps);
    // The readout follows the edit the dock has read.
    await p.waitForFunction((f) => (document.querySelector(".ro button")?.textContent ?? "").trim().endsWith(`· ${f}`), fps, { timeout: 4000 }).catch(() => {});
    const readout = squash(await p.locator(".ro button").first().textContent());
    const readoutTip = await tipOf(p.locator(".ro button").first());
    // A click on the readout says the same, with a way to Export video (as its other entries explain themselves).
    await p.locator(".ro button").first().click();
    await p.waitForSelector(".ml .pr", { timeout: 2000 });
    const more = squash(await p.locator(".ml").first().textContent());
    await p.keyboard.press("Escape");
    await p.waitForFunction(() => !document.querySelector(".ml"), null, { timeout: 2000 }).catch(() => {});
    await p.keyboard.press("Control+e");
    await p.waitForSelector(".dlg [data-export-form]", { timeout: 3000 });
    const what = squash(await p.textContent(".dlg [data-export-what]"));
    const rate = (await p.locator(".dlg [data-export-rate]").count()) ? squash(await p.textContent(".dlg [data-export-rate]")) : "";
    return { fps, readout, readoutTip, more, what, rate };
  };
  const at30 = await read();
  await p.screenshot({ path: join(SHOTS, `export-rate-${THEME}.png`) });
  await p.keyboard.press("Escape");
  await p.waitForSelector(".dlg", { state: "detached", timeout: 3000 });
  // The same film with 60 fps footage: its edit is at 60 (the chat or another program wrote it), and both follow.
  await p.evaluate(() => {
    const t = window.__rwPreview.timeline();
    window.__rwPreview.watcherReports(window.__rwPreview.putTimeline({ ...t, fps: 60 }));
  });
  await p.waitForFunction(() => window.__rwPreview.timeline().fps === 60);
  await p.waitForTimeout(400);
  const at60 = await read();
  await p.keyboard.press("Escape");
  await c.close();
  for (const [want, got] of [[30, at30], [60, at60]]) {
    assert(got.fps === want, `the preview's edit is at ${got.fps}, not ${want}`);
    assert(new RegExp(`1920×1080 at ${want} frames a second`).test(got.what), `the sheet at ${want}: "${got.what}"`);
    assert(got.readout === `1920×1080 · ${want}`, `the readout beside an edit at ${want}: "${got.readout}" (the sheet: "${got.what}")`);
    assert(/first clip/.test(got.rate) && /footage/.test(got.rate), `the sheet doesn't say where the frame rate comes from: "${got.rate}"`);
    assert(/Export video/.test(got.readoutTip) && got.readoutTip.length > 20, `the readout's tooltip: "${got.readoutTip}"`);
    assert(new RegExp(`The edit: 1920×1080 at ${want} frames a second`).test(got.more) && /Open Export video/.test(got.more), `a click on the readout at ${want}: "${got.more}"`);
  }
  assert(e.length === 0, e.join(" | "));
  return `at 30: readout "${at30.readout}", sheet "${at30.what.slice(0, 90)}…"; at 60: readout "${at60.readout}"`;
});

/* ------------------------------------------------------------ (b) the Library's card for an edit film */

await check(`The Library's card for a film cut on the Edit timeline says Edit, its clips and whether it was exported (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ view: "library", query: "?editfilm=1" });
  await p.waitForSelector(".pgrid div.pc .nm", { timeout: 30000 });
  const card = (name) =>
    p.evaluate((n) => {
      const el = [...document.querySelectorAll(".pgrid div.pc")].find((x) => x.querySelector(".nm")?.textContent === n);
      if (!el) return null;
      const st = el.querySelector(".st");
      const ink = getComputedStyle(st).color.match(/\d+/g).map(Number);
      return { status: st.textContent.trim(), tip: st.getAttribute("data-tip") ?? st.getAttribute("title") ?? "", line: el.querySelector(".ed").textContent.replace(/\s+/g, " ").trim(), lineTip: el.querySelector(".ed").getAttribute("data-tip") ?? el.querySelector(".ed").getAttribute("title") ?? "", ink };
    }, name);
  const done = await card("Counter Walkthrough");
  const open1 = await card("Stockroom Notes");
  const script = await card("Four Stops");
  await p.screenshot({ path: join(SHOTS, `library-edit-film-${THEME}.png`) });
  // The list view's Status column says the same word.
  await p.locator('.lhead button[title*="List"], button[aria-label*="List"], button[title*="list"]').first().click().catch(() => {});
  const listed = await p.evaluate(() => {
    const row = [...document.querySelectorAll(".st")].map((s) => ({ row: s.closest("[draggable]")?.textContent ?? "", st: s.textContent.trim() })).find((r) => r.row.includes("Counter Walkthrough"));
    return row?.st ?? null;
  });
  await c.close();
  assert(done && open1 && script, `cards: ${JSON.stringify({ done, open1, script })}`);
  assert(done.status === "Edit", `an exported edit film's status: "${done.status}"`);
  assert(/· 3 clips · exported$/.test(done.line) && !/scene/.test(done.line), `an exported edit film's line: "${done.line}"`);
  assert(/Edit timeline/.test(done.tip) && /3 clips/.test(done.tip), `its status has no tooltip that says why: "${done.tip}"`);
  // The card is narrow and cuts a long line short: the whole of it is in the line's tooltip.
  assert(/3 clips · exported/.test(done.lineTip), `the line's tooltip: "${done.lineTip}"`);
  assert(open1.status === "Edit" && /· 1 clip · not exported$/.test(open1.line), `an edit film with no export: "${open1.status}", "${open1.line}"`);
  assert(script.status === "Writing" && !/clip/.test(script.line), `a film being written changed: "${script.status}", "${script.line}"`);
  // No red in the status word.
  const [r, g, b] = done.ink;
  assert(!(r > 180 && g < 110 && b < 110), `the status word is red: rgb(${done.ink.join(",")})`);
  assert(listed === "Edit", `the list view's status for the edit film: ${JSON.stringify(listed)}`);
  assert(e.length === 0, e.join(" | "));
  return `"${done.status}" · "${done.line}"; no export: "${open1.line}"; a script film stays "${script.status}" · "${script.line}"`;
});

/* ------------------------------------------------------------ (c) the chat's mode, one answer */

await check(`The chat's mode reads the same in the Library as in the film, with the same menu (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1" });
  await p.waitForSelector('[data-picker="behavior"]', { timeout: 15000 });
  const mode = async () => {
    const b = p.locator('[data-picker="behavior"]').first();
    await b.waitFor({ timeout: 5000 });
    const text = squash(await b.textContent());
    const tip = await tipOf(b);
    await b.click();
    await p.waitForSelector(".pop", { timeout: 3000 });
    const menu = await p.$$eval(".pop button, .pop [role=menuitem], .pop [role=menuitemradio], .pop .pr", (xs) => xs.map((x) => x.textContent.replace(/\s+/g, " ").trim()).filter(Boolean).slice(0, 2));
    await p.keyboard.press("Escape");
    await p.waitForTimeout(150);
    return { text, tip, menu };
  };
  const filmName = await p.evaluate(() => document.querySelector(".wt-film b")?.textContent ?? null);
  const inFilm = await mode();
  await p.keyboard.press("Control+2");
  await p.waitForSelector(".pgrid div.pc .nm", { timeout: 15000 });
  const back = squash(await p.evaluate(() => document.querySelector(".wt-film")?.textContent ?? ""));
  const inLibrary = await mode();
  await p.screenshot({ path: join(SHOTS, `chat-mode-library-${THEME}.png`) });
  await p.keyboard.press("Control+1");
  await p.waitForSelector('[data-item="clip-1"], .edtl, .edempty', { timeout: 15000 });
  const again = await mode();
  await c.close();
  assert(filmName && back.includes(filmName), `the Library is not on the film's chat: film "${filmName}", title bar "${back}"`);
  assert(inFilm.text === "Runs without asking" || inFilm.text === "No asking", `the film's chat mode: "${inFilm.text}"`);
  assert(inLibrary.text === inFilm.text, `the mode reads "${inLibrary.text}" in the Library and "${inFilm.text}" in ${filmName}`);
  assert(JSON.stringify(inLibrary.menu) === JSON.stringify(inFilm.menu) && inFilm.menu.length > 0, `the mode's menu: Library ${JSON.stringify(inLibrary.menu)}, film ${JSON.stringify(inFilm.menu)}`);
  assert(inLibrary.tip === inFilm.tip && inFilm.tip.length > 20, `the mode's tooltip: Library "${inLibrary.tip}", film "${inFilm.tip}"`);
  assert(again.text === inFilm.text, `back in the film it reads "${again.text}"`);
  assert(e.length === 0, e.join(" | "));
  return `"${inFilm.text}" in ${filmName} and in the Library; menu starts "${inFilm.menu[0]}"`;
});

// With no film open the Library's chat can run nothing (it answers "Open a film to talk to the Director"), so it
// states no mode. Before, it read "Ask first" there while the film just closed, and the next one opened, read
// "No asking". The rest of the composer stays, and the mode is back, unchanged, when a film is opened again.
await check(`With no film open the Library's chat states no mode; the film's mode is back when it is opened again (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1" });
  await p.waitForSelector('[data-picker="behavior"]', { timeout: 15000 });
  const read = () => p.$$eval('[data-picker="behavior"]', (xs) => xs.map((x) => x.textContent.replace(/\s+/g, " ").trim()));
  const filmName = await p.evaluate(() => document.querySelector(".wt-film b")?.textContent ?? null);
  const inFilm = await read();
  await p.keyboard.press("Control+w");
  await p.waitForSelector(".pgrid div.pc .nm", { timeout: 15000 });
  await p.waitForSelector('[data-picker="model"]', { timeout: 5000 });
  await p.waitForTimeout(300);
  const noFilm = await read();
  const rest = await p.evaluate(() => ({ model: !!document.querySelector('[data-picker="model"]'), send: !!document.querySelector(".send"), film: document.querySelector(".wt-film b")?.textContent ?? null }));
  await p.screenshot({ path: join(SHOTS, `chat-mode-no-film-${THEME}.png`) });
  // Open the same film again from its card.
  const cardAt = await p.evaluate((n) => [...document.querySelectorAll(".pgrid div.pc")].findIndex((x) => x.querySelector(".nm")?.textContent === n), filmName);
  assert(cardAt >= 0, `no card for ${filmName} in the Library`);
  await p.locator(".pgrid div.pc").nth(cardAt).dblclick();
  await p.waitForSelector('[data-picker="behavior"]', { timeout: 15000 });
  await p.waitForFunction((n) => document.querySelector(".wt-film b")?.textContent === n, filmName, { timeout: 15000 });
  const again = await read();
  await c.close();
  assert(inFilm.length === 1 && (inFilm[0] === "Runs without asking" || inFilm[0] === "No asking"), `the film's chat mode: ${JSON.stringify(inFilm)}`);
  assert(noFilm.length === 0, `with no film open the Library's chat reads "${noFilm[0]}"; ${filmName} read "${inFilm[0]}"`);
  assert(rest.model && rest.send, `the rest of the composer went with it: ${JSON.stringify(rest)}`);
  assert(JSON.stringify(again) === JSON.stringify(inFilm), `opened again, ${filmName} reads ${JSON.stringify(again)}; it read ${JSON.stringify(inFilm)}`);
  assert(e.length === 0, e.join(" | "));
  return `"${inFilm[0]}" in ${filmName}; no mode button with no film open; "${again[0]}" when it is opened again`;
});

/* ------------------------------------------------------------ (d) Help > Getting started */

await check(`Getting started says where titles, music, color and volume are, and each button opens what it names (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ docks: ["director", "edit"] });
  await p.waitForSelector('[data-item="clip-1"]');
  const help = async () => {
    await p.locator('button[data-menu="Help"]').click();
    await p.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Getting started" }).first().click();
    await p.waitForSelector(".dlg ol.gs", { timeout: 3000 });
  };
  await help();
  const entries = await p.$$eval(".dlg [data-more]", (xs) =>
    xs.map((x) => {
      const b = x.querySelector("button");
      return { id: x.getAttribute("data-more"), title: x.querySelector("b")?.textContent ?? "", text: x.querySelector("p")?.textContent ?? "", button: b?.textContent.trim() ?? "", tip: b?.getAttribute("data-tip") ?? b?.getAttribute("title") ?? "", off: !!b?.disabled };
    }),
  );
  const steps = await p.$$eval(".dlg ol.gs > li", (xs) => xs.length);
  const fits = await p.evaluate(() => {
    const d = document.querySelector(".dlg").getBoundingClientRect();
    return d.top >= 0 && d.bottom <= window.innerHeight && [...document.querySelectorAll(".dlg [data-more] button")].every((b) => b.getBoundingClientRect().right <= d.right);
  });
  await p.screenshot({ path: join(SHOTS, `getting-started-${THEME}.png`) });
  const docks = () => p.$$eval("[data-dock]", (xs) => xs.map((x) => x.getAttribute("data-dock")));
  const opened = {};
  const press = async (id) => {
    if (!(await p.locator(".dlg ol.gs").count())) await help();
    const b = p.locator(`.dlg [data-more="${id}"] button`);
    if (!(await b.count())) return null;
    await b.click();
    await p.waitForSelector(".dlg", { state: "detached", timeout: 3000 });
    await p.waitForTimeout(250);
    return docks();
  };
  opened.color = await press("color");
  opened.volume = await press("volume");
  opened.titles = await press("titles");
  // Music's button opens Add music… itself, set to place on the edit.
  // (Getting started closes and the picker opens in its place, so this is not press().)
  if (!(await p.locator(".dlg ol.gs").count())) await help();
  await p.locator('.dlg [data-more="music"] button').click();
  const musicPicker = await p.waitForSelector('.dlg[aria-label="Add sound"]', { timeout: 3000 }).then(() => p.$eval('.dlg[aria-label="Add sound"]', (d) => d.textContent ?? ""), () => null);
  if (musicPicker !== null) await p.keyboard.press("Escape");
  await p.waitForSelector(".dlg", { state: "detached", timeout: 3000 }).catch(() => {});
  await p.waitForTimeout(250);
  opened.music = await docks();
  // A second press never closes the panel it opened.
  opened.colorAgain = await press("color");
  await c.close();
  assert(steps === 5, `the five steps are still there: ${steps}`);
  assert(entries.map((x) => x.id).join(",") === "titles,music,color,volume", `Getting started's entries on titles, music, color and volume: ${JSON.stringify(entries.map((x) => x.id))}`);
  for (const x of entries) {
    assert(x.title && x.text.length > 40, `${x.id}: no words ("${x.text}")`);
    assert(x.button && x.tip.length > 15 && !x.off, `${x.id}: its button "${x.button}" has no tooltip or is off ("${x.tip}", off ${x.off})`);
  }
  const by = Object.fromEntries(entries.map((x) => [x.id, x]));
  assert(/Title tool/.test(by.titles.text) && /Edit timeline/.test(by.titles.button), `titles: ${JSON.stringify(by.titles)}`);
  // This film has an edit: Music names the real control, Add music… on an empty audio track or in the Audio mixer.
  assert(/Add music…/.test(by.music.text) && /empty audio track/.test(by.music.text) && /Audio mixer/.test(by.music.text) && by.music.button.startsWith("Add music…"), `music: ${JSON.stringify(by.music)}`);
  assert(/Look/.test(by.color.text) && by.color.button.startsWith("Look"), `color: ${JSON.stringify(by.color)}`);
  assert(/Audio mixer/.test(by.volume.text) && by.volume.button.startsWith("Audio mixer"), `volume: ${JSON.stringify(by.volume)}`);
  // The words say only what the app does: Look and the Audio mixer change the timeline's clip while the player
  // shows the edit (after Preview), the clip's own Volume is under the timeline, and nothing sends music to a chat.
  assert(/Preview/.test(by.color.text) && /select a clip/i.test(by.color.text), `color doesn't say when Look changes the edit's clip: "${by.color.text}"`);
  assert(/line under the timeline/.test(by.volume.text) && /Preview/.test(by.volume.text), `volume doesn't say when the mixer changes the edit's clip: "${by.volume.text}"`);
  assert(!/Director|chat/i.test(by.music.text) && /Edit timeline/.test(by.music.text), `music points at the chat, or not at the edit: "${by.music.text}"`);
  assert(fits, "the sheet or one of its buttons runs off the window");
  assert(opened.color?.includes("look"), `Color's button didn't open the Look panel: ${JSON.stringify(opened.color)}`);
  assert(opened.volume?.includes("mixer") && opened.volume.includes("look"), `Volume's button didn't open the Audio mixer: ${JSON.stringify(opened.volume)}`);
  assert(musicPicker !== null && /Edit timeline/.test(musicPicker), `Music's button did not open Add music… for the edit: ${musicPicker?.slice(0, 100)}`);
  assert(opened.music?.includes("mixer"), `Music's button did not open the Audio mixer: ${JSON.stringify(opened.music)}`);
  assert(opened.titles?.includes("edit"), `Titles' button closed the Edit timeline: ${JSON.stringify(opened.titles)}`);
  assert(opened.colorAgain?.includes("look"), `a second press closed the Look panel: ${JSON.stringify(opened.colorAgain)}`);
  assert(e.length === 0, e.join(" | "));
  return entries.map((x) => `${x.title}: [${x.button}]`).join("; ");
});

await browser.close();
console.log(`${results.length - failed}/${results.length} passed`);
process.exit(failed ? 1 : 0);
