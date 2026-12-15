// Headless checks for the Find box's everyday words (0.9.2), driven through the browser preview.
// A newcomer types the word for what they want, not the menu's name: title, text, caption, vertical,
// portrait, short, music, song, delete project, export, render, download, colour, color, grade, volume,
// loud, undo, settings, help. Each finds the command or panel that does it as the first row; the things
// to do come before the films and projects (so "short" and Enter makes a Short instead of opening a film
// with "short" in its name); Enter does what the first row says; and a search that finds nothing says
// which words to try, each a button that types it. The film switcher (Ctrl+O) is not the Find box: there the
// films still come first, so "the" and Enter opens the film named with it. "Add music" opens Add music… (in a film
// with an edit the music goes on the Edit timeline) and "Manage projects and films" opens the Library's Projects
// panel, where a project's right-click menu has Rename and Delete.
// Screenshots of the box in light and dark are written for a person to look at.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/find.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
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
/** A window as a returning user left it, on the edit view with a film that has an edit. */
async function open({ view = "studio", query = "?film=Front%20Desk%20Tour", docks = ["director", "edit"] } = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme: THEME, view, mode: "auto", open: { auto: docks, manual: docks }, onboarded: true, lastFilm: null }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  await page.waitForSelector(".vsw");
  // The first page after a source change can be reloaded by vite once its dependencies are read again.
  if (!warmed) {
    warmed = true;
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    await page.waitForSelector(".vsw");
  }
  if (view === "studio" && query) await page.waitForSelector('[data-item="clip-1"]');
  return { page, ctx, errors };
}
const rowsOf = (p) =>
  p.$$eval(".fnd-r", (rs) =>
    rs.map((r) => ({
      key: r.getAttribute("data-row") ?? "",
      cmds: (r.getAttribute("data-cmds") ?? "").split(" ").filter(Boolean),
      name: r.querySelector(".fnd-n")?.textContent ?? "",
      sub: r.querySelector("small")?.textContent ?? "",
      tag: r.querySelector(".fnd-tag")?.textContent ?? "",
      off: r.getAttribute("aria-disabled") === "true",
      on: r.getAttribute("aria-selected") === "true",
    })),
  );
async function palette(p) {
  await p.keyboard.press("Control+K");
  await p.waitForSelector('.fnd[data-finder="palette"] input', { timeout: 3000 });
}
/** Type in the box and read the rows once they have settled. */
async function find(p, q) {
  await p.fill(".fnd input", q);
  await p.waitForTimeout(40);
  return rowsOf(p);
}
const is = (row, want) => !!row && (row.key === want || row.cmds.includes(want.replace(/^cmd:/, "")));
const filmNow = (p) => p.evaluate(() => document.querySelector(".wt-film b")?.textContent ?? null);
const isFilm = (r) => r.key.startsWith("film:") || r.key.startsWith("project:");

/** The word a newcomer types, and the row that must come first for it. */
const WORDS = [
  ["title", "do:title"],
  ["text", "do:title"],
  ["caption", "do:title"],
  ["vertical", "do:short"],
  ["portrait", "do:short"],
  ["short", "do:short"],
  ["music", "do:music"],
  ["song", "do:music"],
  ["delete project", "cmd:film.projects"],
  ["rename project", "cmd:film.projects"],
  ["export", "cmd:film.export"],
  ["render", "cmd:film.export"],
  ["download", "cmd:film.export"],
  ["colour", "cmd:dock.look"],
  ["color", "cmd:dock.look"],
  ["grade", "cmd:dock.look"],
  ["volume", "cmd:dock.mixer"],
  ["loud", "cmd:dock.mixer"],
  ["undo", "cmd:edit.undo"],
  ["settings", "cmd:tools.settings"],
  ["help", "cmd:help.start"],
];

await check(`an everyday word finds what does it, as the first row, ready for Enter (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open();
  await palette(p);
  const bad = [];
  for (const [q, want] of WORDS) {
    const rows = await find(p, q);
    const first = rows[0];
    if (!is(first, want)) bad.push(`"${q}": ${first ? `first is "${first.name}" (${first.key})` : "nothing found"}, wanted ${want}`);
    else if (first.off) bad.push(`"${q}": "${first.name}" is off with a film open (${first.sub})`);
    else if (!first.on) bad.push(`"${q}": Enter would not run "${first.name}"`);
  }
  // Music also offers the Audio mixer; a half-typed word already finds it.
  const music = (await find(p, "music")).slice(0, 3);
  if (!music.some((r) => is(r, "cmd:dock.mixer"))) bad.push(`"music": the Audio mixer is not in the first three (${music.map((r) => r.name).join(", ")})`);
  const half = (await find(p, "capt"))[0];
  if (!is(half, "do:title")) bad.push(`"capt": first is ${half?.name ?? "nothing"}`);
  await find(p, "music");
  await p.screenshot({ path: join(SHOTS, `find-music-${THEME}.png`) });
  await c.close();
  assert(!bad.length, `${bad.length} of ${WORDS.length + 2}: ${bad.join(" | ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${WORDS.length} words`;
});

await check(`the things to do come before the films: "short" and Enter makes a Short, and opens no film (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open();
  const before = await filmNow(p);
  await palette(p);
  const rows = await find(p, "short");
  await p.screenshot({ path: join(SHOTS, `find-short-${THEME}.png`) });
  const films = rows.filter(isFilm);
  const firstFilm = rows.findIndex(isFilm);
  const lastDo = rows.map(isFilm).lastIndexOf(false);
  await p.keyboard.press("Enter");
  const dialog = await p.waitForSelector('.dlg[aria-label="Make a Short from this"]', { timeout: 3000 }).then(() => true, () => false);
  const value = dialog ? await p.$eval(".dlg input", (i) => i.value) : null;
  const after = await filmNow(p);
  // A film's own name still finds the film.
  if (dialog) await p.keyboard.press("Escape");
  await p.waitForSelector(".dlg", { state: "detached", timeout: 3000 }).catch(() => {});
  await palette(p);
  const byName = await find(p, "Week in Review");
  // A word a film's name starts with ("The Missing Loaf"): the commands named with it still come first.
  const the = await find(p, "the");
  const theFilm = the.findIndex(isFilm);
  const theLate = the.filter((r, i) => !isFilm(r) && /the/i.test(r.name) && i > theFilm).map((r) => r.name);
  await c.close();
  assert(films.length >= 2, `the sample has a film and a project with "short" in the name; found ${films.map((r) => r.name).join(", ") || "none"}`);
  assert(is(rows[0], "do:short"), `first for "short" is "${rows[0]?.name}" (${rows[0]?.key})`);
  assert(firstFilm > lastDo, `a film or project (row ${firstFilm + 1}) comes before a thing to do (row ${lastDo + 1}): ${rows.map((r) => r.name).join(" / ")}`);
  assert(dialog, `Enter did not ask for the Short's name; the film on screen is ${after}`);
  assert(value === `${before} Short`, `the Short would be made from the wrong film: "${value}"`);
  assert(after === before, `Enter opened ${after}`);
  assert(isFilm(byName[0] ?? { key: "" }) && /Week in Review/.test(byName[0].name), `a film's name finds ${byName[0]?.name}`);
  assert(theFilm > 0 && /^The Missing Loaf/.test(the[theFilm].name), `"the": the first film is row ${theFilm + 1} (${the[theFilm]?.name}); first row ${the[0]?.name}`);
  assert(!theLate.length, `"the": after the film "${the[theFilm].name}" come ${theLate.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${rows.length} rows, ${films.length} films and projects after ${lastDo + 1} things to do; "the": ${theFilm} things to do before "${the[theFilm].name}"`;
});

await check(`Enter does it: the Title tool, the Audio mixer with Add sound, the Look panel (kept open), Export video (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ docks: ["director", "edit", "look"] });
  const pressed = () => p.evaluate(() => document.querySelector('.edtb[aria-label^="Title (T)"]')?.getAttribute("aria-pressed") ?? null);
  const notice = () => p.evaluate(() => [...document.querySelectorAll('[role="status"], .notice, .toast')].map((n) => n.textContent ?? "").join(" | "));
  await palette(p);
  await find(p, "title");
  await p.keyboard.press("Enter");
  const tool = await p.waitForFunction(() => document.querySelector('.edtb[aria-label^="Title (T)"]')?.getAttribute("aria-pressed") === "true", null, { timeout: 3000 }).then(() => true, () => false);
  const said = await notice();
  await palette(p);
  await find(p, "song");
  await p.keyboard.press("Enter");
  const mixer = await p.waitForSelector('[data-dock="mixer"]', { timeout: 3000 }).then(() => true, () => false);
  // This film's mixer has Add sound: its list of sounds opens too.
  const sounds = await p.waitForSelector('.dlg[aria-label="Add sound"]', { timeout: 3000 }).then(() => true, () => false);
  if (sounds) await p.keyboard.press("Escape");
  await p.waitForSelector(".dlg", { state: "detached", timeout: 3000 }).catch(() => {});
  // The Look panel was open: "colour" must not close it (the Panels menu's row would).
  await palette(p);
  await find(p, "colour");
  await p.keyboard.press("Enter");
  await p.waitForTimeout(300);
  const look = await p.locator('[data-dock="look"]').count();
  await palette(p);
  await find(p, "download");
  await p.keyboard.press("Enter");
  const sheet = await p.waitForSelector(".dlg", { timeout: 3000 }).then(() => p.$eval(".dlg", (d) => d.getAttribute("aria-label")), () => null);
  await c.close();
  assert(tool, `the Title tool is not on (pressed: ${await pressed().catch(() => "?")})`);
  assert(/Title tool is on/.test(said), `no word on what to do next: "${said}"`);
  assert(mixer, "the Audio mixer did not open");
  assert(sounds, "the mixer's Add sound did not open");
  assert(look === 1, "the Look panel is not open after finding colour");
  assert(/export/i.test(sheet ?? ""), `download did not open Export video (${sheet})`);
  assert(e.length === 0, e.join(" | "));
  return `said: ${said.slice(0, 80)}`;
});

await check(`a search that finds nothing says which words to try, and each is a button that types it (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open();
  await palette(p);
  const rows = await find(p, "zzqq");
  const none = await p.evaluate(() => {
    const n = document.querySelector(".fnd-none");
    if (!n) return null;
    const rgb = (s) => (s.match(/[\d.]+/g) ?? []).slice(0, 3).map(Number);
    const red = (el) => {
      const [r, g, b] = rgb(getComputedStyle(el).color);
      return r > 170 && g < 110 && b < 110;
    };
    return {
      text: n.textContent ?? "",
      tries: [...n.querySelectorAll("button[data-try]")].map((b) => ({ word: b.textContent?.trim() ?? "", tip: b.getAttribute("data-tip") ?? b.getAttribute("title") ?? "", w: Math.round(b.getBoundingClientRect().width) })),
      red: [n, ...n.querySelectorAll("*")].some(red),
      fits: n.scrollWidth <= n.clientWidth + 1,
    };
  });
  await p.screenshot({ path: join(SHOTS, `find-nothing-${THEME}.png`) });
  const offered = [];
  for (const t of none?.tries ?? []) {
    await find(p, "zzqq");
    await p.click(`.fnd-none button[data-try="${t.word}"]`);
    await p.waitForTimeout(40);
    const got = await rowsOf(p);
    const typed = await p.$eval(".fnd input", (i) => i.value);
    const focus = await p.evaluate(() => document.activeElement === document.querySelector(".fnd input"));
    if (typed !== t.word || !got.length || isFilm(got[0]) || !got.some((r) => r.on && !r.off) || !focus) offered.push(`${t.word}: typed "${typed}", ${got.length} rows, first ${got[0]?.name}, focus ${focus}`);
  }
  await c.close();
  assert(rows.length === 0, `"zzqq" found ${rows.length} rows`);
  assert(none, "nothing is said when nothing is found");
  assert(none.tries.length >= 5, `words to try: ${none.tries.map((t) => t.word).join(", ") || "none"} ("${none.text}")`);
  assert(none.tries.every((t) => t.tip && t.w > 20), `a word to try has no tooltip or no room: ${JSON.stringify(none.tries)}`);
  assert(/try/i.test(none.text), `it does not say what to try: "${none.text}"`);
  assert(!none.red, "the note is red");
  assert(none.fits, "the note is cut at the side");
  assert(!offered.length, `a word offered finds nothing to do: ${offered.join(" | ")}`);
  assert(e.length === 0, e.join(" | "));
  return `tries: ${none.tries.map((t) => t.word).join(", ")}`;
});

await check(`what was found before is still found: shortcuts, a setting, a panel by name; and with no film open the new rows say what they need (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open();
  await palette(p);
  const keys = (await find(p, "keyboard shortcuts"))[0];
  const shortcuts = (await find(p, "shortcuts"))[0];
  const loudness = (await find(p, "loudness")).slice(0, 3);
  const mixer = (await find(p, "audio mixer"))[0];
  const warmth = (await find(p, "warmth"))[0];
  const lib = (await find(p, "library"))[0];
  await c.close();
  // The Library, no film open: Add a title waits for a film; a Short is made from the film selected there.
  const { page: p2, ctx: c2, errors: e2 } = await open({ view: "library", query: "" });
  await palette(p2);
  const title = (await find(p2, "title")).find((r) => r.key === "do:title");
  const short = (await find(p2, "short")).find((r) => r.key === "do:short");
  await c2.close();
  assert(is(keys, "cmd:help.keys") && is(shortcuts, "cmd:help.keys"), `keyboard shortcuts: ${keys?.name}; shortcuts: ${shortcuts?.name}`);
  assert(loudness.some((r) => r.name === "Loudness" && r.tag === "Setting"), `loudness: ${loudness.map((r) => r.name).join(", ")}`);
  assert(is(mixer, "cmd:dock.mixer"), `audio mixer: ${mixer?.name}`);
  assert(warmth?.name === "Warmth", `warmth: ${warmth?.name}`);
  assert(lib?.name === "Library", `library: ${lib?.name}`);
  assert(title && short, "Add a title or Make a Short is not listed in the Library");
  assert(title.off && /Open a film first/.test(title.sub), `with no film open Add a title reads "${title.sub}" (off: ${title.off})`);
  assert(/60-second copy of "/.test(short.sub) || (short.off && /film/i.test(short.sub)), `Make a Short does not say which film it copies: "${short.sub}"`);
  assert(e.length === 0 && e2.length === 0, [...e, ...e2].join(" | "));
  return `in the Library: "${title.name}" (${title.sub}); "${short.name}" (${short.sub})`;
});

await check(`the film switcher (Ctrl+O) still puts the films first: "the" and Enter opens the film named with it, not the Library (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open();
  const before = await filmNow(p);
  await p.keyboard.press("Control+O");
  await p.waitForSelector('.fnd[data-finder="films"] input', { timeout: 3000 });
  const the = await find(p, "the");
  const short = await find(p, "short");
  const lib = await find(p, "library");
  // Nothing found here is said the switcher's way, with no words to try (those are the Find box's).
  await find(p, "zzqq");
  const none = await p.$eval(".fnd-none", (n) => ({ text: n.textContent ?? "", tries: n.querySelectorAll("[data-try]").length }));
  await find(p, "the");
  await p.screenshot({ path: join(SHOTS, `find-switcher-${THEME}.png`) });
  await p.keyboard.press("Enter");
  const opened = await p.waitForFunction(() => /^The Missing Loaf/.test(document.querySelector(".wt-film b")?.textContent ?? ""), null, { timeout: 4000 }).then(() => true, () => false);
  const after = await filmNow(p);
  const view = await p.evaluate((k) => JSON.parse(localStorage.getItem(k) ?? "{}").view, STATE_ITEM);
  await c.close();
  const goLib = the.findIndex((r) => r.key === "go:library");
  assert(before && !/^The Missing Loaf/.test(before), `the film open at the start is ${before}`);
  assert(isFilm(the[0] ?? { key: "" }) && /^The Missing Loaf/.test(the[0].name), `"the": first is "${the[0]?.name}" (${the[0]?.key}); rows: ${the.slice(0, 4).map((r) => r.name).join(" / ")}`);
  assert(the[0].on, `"the": Enter would not open "${the[0].name}"`);
  assert(goLib > 0, `"the": Open the Library is row ${goLib + 1}; it is still found, after the film named with it`);
  assert(isFilm(short[0] ?? { key: "" }) && /short/i.test(short[0].name), `"short": first is "${short[0]?.name}" (${short[0]?.key})`);
  assert(short.every((r) => !r.key.startsWith("do:") && !r.key.startsWith("cmd:")), `"short": the switcher lists a command: ${short.map((r) => r.name).join(" / ")}`);
  assert(lib.some((r) => r.key === "go:library"), `"library" does not find Open the Library: ${lib.map((r) => r.name).join(" / ")}`);
  assert(/No film or project/.test(none.text) && none.tries === 0, `nothing found reads "${none.text}" with ${none.tries} words to try`);
  assert(opened, `Enter on "the" left ${after} on screen (view: ${view})`);
  assert(view !== "library", `Enter on "the" went to the Library`);
  assert(e.length === 0, e.join(" | "));
  return `"the": ${the.slice(0, 3).map((r) => r.name).join(" / ")}; Enter opened ${after}`;
});

await check(`"Add music" opens Add music… for the edit, and "Manage projects and films" leads to a project's Rename and Delete (${THEME})`, async () => {
  // A film with an edit, the Projects panel closed (the docks open are the Director and the Edit timeline).
  const { page: p, ctx: c, errors: e } = await open();
  const notice = () => p.evaluate(() => [...document.querySelectorAll('[role="status"], .notice, .toast')].map((n) => n.textContent ?? "").join(" | "));
  await palette(p);
  const music = (await find(p, "add music")).find((r) => r.key === "do:music");
  await p.keyboard.press("Enter");
  const picker = await p.waitForSelector('.dlg[aria-label="Add sound"]', { timeout: 3000 }).then(() => p.$eval('.dlg[aria-label="Add sound"]', (d) => d.textContent ?? ""), () => null);
  const place = await p.evaluate(async () => (await import("/src/state/addmusic.ts")).musicPlace());
  const mixer = await p.locator('[data-dock="mixer"]').count();
  if (picker !== null) await p.keyboard.press("Escape");
  await p.waitForSelector(".dlg", { state: "detached", timeout: 3000 }).catch(() => {});
  await palette(p);
  const proj = (await find(p, "delete project"))[0];
  await p.keyboard.press("Enter");
  const pane = await p.waitForSelector('[data-pane="projects"] .pj', { timeout: 4000 }).then(() => true, () => false);
  const said = await notice();
  const view = await p.evaluate((k) => JSON.parse(localStorage.getItem(k) ?? "{}").view, STATE_ITEM);
  const row = p.locator('[data-pane="projects"] .pj', { hasText: "Retail" }).first();
  let menu = [];
  if (pane && (await row.count())) {
    await row.click({ button: "right" });
    await p.waitForSelector(".pop [role=menuitem]", { timeout: 3000 }).catch(() => {});
    menu = (await p.locator(".pop [role=menuitem]").allTextContents()).map((t) => t.trim());
    await p.screenshot({ path: join(SHOTS, `find-projects-${THEME}.png`) });
    await p.keyboard.press("Escape");
  }
  await c.close();
  assert(music, `"add music" does not find Add music`);
  assert(/Add music…/.test(music.sub) && /Audio mixer/.test(music.sub) && /empty audio track/.test(music.sub), `Add music does not name the control: "${music.sub}"`);
  assert(/Edit timeline/.test(music.sub), `Add music does not say it goes on the edit: "${music.sub}"`);
  assert(picker !== null, "Enter on Add music did not open Add music… (the Add sound picker)");
  assert(/Edit timeline/.test(picker), `the picker is not the one that places on the edit: "${picker.slice(0, 120)}"`);
  assert(place && typeof place.at === "number", `nothing waits to go on the edit: ${JSON.stringify(place)}`);
  assert(mixer === 1, "the Audio mixer is not open beside it");
  assert(is(proj, "cmd:film.projects") && /right-click a project to rename or delete/i.test(proj.sub), `"delete project": "${proj?.name}" (${proj?.sub})`);
  assert(view === "library", `Enter on Manage projects and films left the ${view} view`);
  assert(pane, "the Library's Projects panel is not open");
  assert(/Right-click a project/.test(said), `no word on where Rename and Delete are: "${said}"`);
  assert(menu.some((t) => /^Rename/.test(t)) && menu.some((t) => /^Delete/.test(t)), `a project's right-click menu: ${menu.join(" | ") || "none"}`);
  assert(e.length === 0, e.join(" | "));
  return `Add music: ${music.sub}; projects: ${proj.sub}; menu: ${menu.join(" / ")}`;
});

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
