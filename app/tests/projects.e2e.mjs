// Headless checks for 0.9.2's "every film and its assets in a project", driven through the browser preview:
//   - at start, films an older version left at the top of the Library (?strays=1: "Store notes", "Launch video" and
//     its Short) move into projects (each its own, the Short with its film), the film open last time opens again
//     from its new folder, and what the window keeps by a film's path (the films used last, the chat it had open,
//     the film to reopen) follows it; the notice says what moved;
//   - a film the move can't move (?strays=busy: in use) stays where it was, the notice says so plainly, and the
//     Navigator offers to put it in a project, which works;
//   - New film never makes a film outside a project: from the Library with no project open it offers a new project
//     named after the film (its name follows the film's, and can be typed), from the project panel's + the project
//     on screen; there is no "No project";
//   - "Not in a project" is gone from the Navigator, the film switcher and the Library (no "No project" row, list
//     cell or Move target; Move to project offers a new project named after the film instead).
//   - one name, one project: Rename and New project… refuse a name another project shows (the dialog stays and says
//     why); a renamed project is found by the name it shows, and the name it left makes a new project.
// A screenshot of each check goes to RW_SHOTS for a person to look at.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/projects.e2e.mjs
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
const ROOT = "C:\\Users\\you\\Videos\\Reelwright";
const at = (...parts) => [ROOT, ...parts].join("\\");

let failed = 0;
async function check(name, fn) {
  if (process.env.RW_ONLY && !name.includes(process.env.RW_ONLY)) return;
  try {
    const note = await fn();
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name} — ${e?.stack ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** A window as a returning user left it: the saved window state, and anything else kept by the window (`kept`). */
async function open({ view = "studio", lastFilm = null, query = "", kept = {} } = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  const docks = ["director", "edit", "projects", "details"];
  const state = { theme: THEME, view, mode: "auto", open: { auto: docks, manual: docks }, onboarded: true, lastFilm };
  await ctx.addInitScript((items) => {
    if (sessionStorage.getItem("seeded")) return;
    sessionStorage.setItem("seeded", "1");
    for (const [k, v] of Object.entries(items)) localStorage.setItem(k, v);
  }, { "reelwright.window.v1": JSON.stringify(state), ...kept });
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  await page.waitForSelector(".vsw");
  if (!warmed) {
    warmed = true;
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    await page.waitForSelector(".vsw");
  }
  await page.waitForFunction(async () => !!(await import("/src/state/library.ts")).lib.data, null, { timeout: 10000 });
  return { page, ctx, errors };
}
let warmed = false;

/** The Library as the app has it now: each film's project and path. */
const films = (p) => p.evaluate(async () => (await import("/src/state/library.ts")).lib.data.films.map((f) => ({ name: f.name, project: f.project, path: f.path })));
const filmNow = (p) => p.evaluate(async () => ({ path: (await import("/src/state/film.ts")).film.path, bar: document.querySelector(".wt-film b")?.textContent ?? null }));
const notices = (p) => p.evaluate(async () => (await import("/src/shell/actions.ts")).recentNotices.map((n) => n.text));
/** Every text on the page, menus and popovers included. */
const pageText = (p) => p.evaluate(() => document.body.innerText);
const NOT_IN = /Not in a project|No project\b/;

await check(`at start, films left at the top of the Library move into projects, and the film open last opens from its new folder (${THEME})`, async () => {
  const old = at("Launch video");
  const { page: p, ctx: c, errors: e } = await open({
    query: "?strays=1",
    lastFilm: { path: old, name: "Launch video" },
    kept: {
      "reelwright.recent.v1": JSON.stringify([{ path: old, name: "Launch video" }, { path: at("Store notes"), name: "Store notes" }, { path: at("Retail", "Shelf Reset Basics"), name: "Shelf Reset Basics" }]),
      [`rw.chat.${old}`]: "c2",
      "rw.nav.project": "",
    },
  });
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Launch video", null, { timeout: 8000 }).catch(() => {});
  const all = await films(p);
  const of = (n) => all.find((f) => f.name === n);
  for (const n of ["Store notes", "Launch video", "Launch video Short"]) assert(of(n), `${n} is not in the Library at all`);
  const where = ["Store notes", "Launch video", "Launch video Short"].map((n) => `${n}: ${of(n).project ?? "no project"} (${of(n).path})`).join("; ");
  assert(of("Launch video").project === "Launch video" && of("Launch video").path === at("Launch video", "Launch video"), `the film is not in a project named after it: ${where}`);
  assert(of("Store notes").project === "Store notes" && of("Store notes").path === at("Store notes", "Store notes"), `Store notes: ${where}`);
  assert(of("Launch video Short").project === "Launch video", `the Short did not go with its film: ${where}`);
  const loose = all.filter((f) => !f.project && f.path.startsWith(ROOT + "\\") && f.path.split("\\").length === ROOT.split("\\").length + 1);
  assert(!loose.length, `still at the top of the Library: ${loose.map((f) => f.name).join(", ")}`);
  // The film open last time opens again, from its new folder; what the window keeps by its path followed it.
  const now = await filmNow(p);
  assert(now.bar === "Launch video" && now.path === at("Launch video", "Launch video"), `open: ${JSON.stringify(now)}`);
  const store = await p.evaluate(() => ({ ...localStorage }));
  const recent = JSON.parse(store["reelwright.recent.v1"] ?? "[]").map((r) => r.path);
  const win = JSON.parse(store["reelwright.window.v1"] ?? "{}");
  assert(store[`rw.chat.${at("Launch video", "Launch video")}`] === "c2" && !(`rw.chat.${old}` in store), `the chat it had open did not follow: ${Object.keys(store).filter((k) => k.startsWith("rw.chat.")).join(", ")}`);
  assert(recent.includes(at("Store notes", "Store notes")) && !recent.includes(old) && !recent.includes(at("Store notes")), `the films used last: ${recent.join(", ")}`);
  assert(win.lastFilm?.path === at("Launch video", "Launch video"), `the film to reopen: ${JSON.stringify(win.lastFilm)}`);
  const said = (await notices(p)).find((t) => /Moved .* into projects? /.test(t)) ?? "";
  assert(/Moved 3 films into projects named after them/.test(said), `the notice: ${JSON.stringify(await notices(p))}`);
  // The Navigator shows the film's project, and that project's films.
  const head = (await p.locator(".nv2-proj").textContent())?.trim();
  const listed = await p.locator(".nv2-f .nv2-name").allTextContents();
  assert(head === "Launch video" && listed.includes("Launch video") && listed.includes("Launch video Short"), `the Navigator: "${head}" with ${listed.join(", ")}`);
  await p.screenshot({ path: join(SHOTS, `projects-start-move-${THEME}.png`) });
  await p.locator(".nv2-proj").click();
  await p.waitForSelector(".pop [role=menuitem]");
  const menu = await p.locator(".pop [role=menuitem]").allTextContents();
  await p.screenshot({ path: join(SHOTS, `projects-navigator-menu-${THEME}.png`) });
  await p.keyboard.press("Escape");
  assert(!menu.some((t) => NOT_IN.test(t)), `the project menu: ${menu.join(" | ")}`);
  assert(menu.some((t) => t.includes("Store notes")) && menu.some((t) => t.includes("Launch video")), `the new projects are not in the menu: ${menu.join(" | ")}`);
  await c.close();
  assert(e.length === 0, e.join(" | "));
  return `${where}; notice: "${said}"`;
});

await check(`a film the move can't move stays where it was, is named plainly, and the Navigator puts it in a project (${THEME})`, async () => {
  // A film open in the Edit view, so Ctrl+O is the film switcher (in the Library it opens the film selected).
  const { page: p, ctx: c, errors: e } = await open({ query: "?strays=busy", lastFilm: { path: at("Retail", "Shelf Reset Basics"), name: "Shelf Reset Basics" } });
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Shelf Reset Basics", null, { timeout: 8000 });
  const all = await films(p);
  const busy = all.find((f) => f.name === "Busy film");
  assert(busy && busy.project === null && busy.path === at("Busy film"), `Busy film: ${JSON.stringify(busy)}`);
  assert(all.filter((f) => ["Store notes", "Launch video", "Launch video Short"].includes(f.name)).every((f) => f.project), "the other films did not move");
  const said = (await notices(p)).join(" ");
  assert(/"Busy film" stays where it was: The film is in use\./.test(said) && /Library > Move to project/.test(said), `the notice: ${said}`);
  // The notice is the ordinary one: no warning colour.
  const tone = await p.evaluate(() => {
    const n = document.querySelector(".notice");
    return n ? { cls: n.className, color: getComputedStyle(n).color } : null;
  });
  assert(!tone || !/err|warn|bad/.test(tone.cls), `the notice: ${JSON.stringify(tone)}`);
  // The film switcher names where it is, not "Not in a project".
  await p.keyboard.press("Control+o");
  await p.waitForSelector('.fnd[data-finder="films"] input');
  await p.locator('.fnd[data-finder="films"] input').fill("Busy film");
  const row = (await p.locator(".fnd-r", { hasText: "Busy film" }).first().textContent()) ?? "";
  const rows = await p.locator(".fnd-r small").allTextContents();
  await p.screenshot({ path: join(SHOTS, `projects-finder-busy-${THEME}.png`) });
  assert(row.includes("In Videos\\Reelwright") && !NOT_IN.test(row), `its row in the switcher: ${row}`);
  assert(!rows.some((t) => NOT_IN.test(t)), `the switcher: ${rows.join(" | ")}`);
  await p.locator(".fnd-r", { hasText: "Busy film" }).first().click();
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Busy film", null, { timeout: 5000 });
  await p.waitForSelector(".nv2-proj");
  const head = (await p.locator(".nv2-proj").textContent())?.trim();
  const into = p.locator("[data-into-project]");
  await p.screenshot({ path: join(SHOTS, `projects-navigator-busy-${THEME}.png`) });
  assert(head === "Choose a project" && (await into.count()) === 1, `the Navigator: "${head}", ${await into.count()} buttons to put it in a project`);
  assert(!NOT_IN.test(await p.locator(".nv2").innerText()), "the Navigator says Not in a project");
  // While it is in use, the button can't move it either, and says so; once it is free, the button moves it into its
  // own project, and it stays open.
  await into.click();
  await p.waitForFunction(async () => (await import("/src/shell/actions.ts")).recentNotices.some((n) => n.text.includes("could not be moved") || n.text.includes("in use. Finish")), null, { timeout: 5000 }).catch(() => {});
  const refused = (await notices(p)).at(-1) ?? "";
  const still = (await films(p)).find((f) => f.name === "Busy film");
  assert(still.project === null && still.path === at("Busy film") && /in use/.test(refused), `while in use: ${JSON.stringify(still)}; "${refused}"`);
  await p.evaluate(() => window.__rwPreview.freeFilm("Busy film"));
  await p.locator("[data-into-project]").click();
  await p.waitForFunction(async () => (await import("/src/state/library.ts")).lib.data.films.find((f) => f.name === "Busy film")?.project === "Busy film", null, { timeout: 5000 });
  await p.waitForFunction(() => document.querySelector(".nv2-proj")?.textContent?.trim() === "Busy film", null, { timeout: 5000 });
  const now = await filmNow(p);
  await c.close();
  assert(now.path === at("Busy film", "Busy film") && now.bar === "Busy film", `after: ${JSON.stringify(now)}`);
  assert(e.length === 0, e.join(" | "));
  return `notice "${said.slice(0, 120)}…"; switcher "${row}"; moved to ${now.path}`;
});

/** New film (Ctrl+N), as the dialog offers it: its Project choice and the options. */
async function newFilmDialog(p) {
  await p.keyboard.press("Control+n");
  const dlg = p.locator('.dlg[aria-label="New film"]');
  await dlg.waitFor({ timeout: 5000 });
  const sel = dlg.locator('select[aria-label="Project"]');
  const options = await sel.locator("option").allTextContents();
  const value = await sel.inputValue();
  return { dlg, sel, options, value };
}
async function make(p, dlg, name) {
  await dlg.locator("button", { hasText: "Make an empty film" }).click();
  await p.waitForFunction((n) => document.querySelector(".wt-film b")?.textContent === n, name, { timeout: 5000 });
  await p.waitForTimeout(400);
}

await check(`New film with no project open goes into a new project named after the film; there is no "No project" (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ view: "library" });
  const { dlg, options, value } = await newFilmDialog(p);
  assert(!options.some((t) => NOT_IN.test(t)), `the Project choices: ${options.join(" | ")}`);
  const named = dlg.locator('input[aria-label="New project\'s name"]');
  assert(value === "+new" && (await named.count()) === 1, `the Project choice is "${value}" (${options.join(" | ")})`);
  await dlg.locator('input[aria-label="Film name"]').fill("Pitch film");
  const follows = await named.inputValue();
  await p.screenshot({ path: join(SHOTS, `projects-new-film-own-${THEME}.png`) });
  await make(p, dlg, "Pitch film");
  const f = (await films(p)).find((x) => x.name === "Pitch film");
  const head = (await p.locator(".nv2-proj").textContent())?.trim();
  const listed = await p.locator(".nv2-f .nv2-name").allTextContents();
  await c.close();
  assert(follows === "Pitch film", `the new project's name: "${follows}"`);
  assert(f?.project === "Pitch film" && f.path === at("Pitch film", "Pitch film"), `made: ${JSON.stringify(f)}`);
  assert(head === "Pitch film" && listed.includes("Pitch film"), `the Navigator: "${head}" with ${listed.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${f.path}; choices ${options.join(", ")}`;
});

await check(`New film from the project panel goes into the project on screen; a typed project name makes that project (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ lastFilm: { path: at("Retail", "Shelf Reset Basics"), name: "Shelf Reset Basics" } });
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Shelf Reset Basics", null, { timeout: 8000 });
  await p.locator(".nv2-label .nv2-act").click();
  const dlg = p.locator('.dlg[aria-label="New film"]');
  await dlg.waitFor({ timeout: 5000 });
  const value = await dlg.locator('select[aria-label="Project"]').inputValue();
  await dlg.locator('input[aria-label="Film name"]').fill("Aisle walk");
  await make(p, dlg, "Aisle walk");
  const inRetail = (await films(p)).find((x) => x.name === "Aisle walk");
  const listed = await p.locator(".nv2-f .nv2-name").allTextContents();
  // Another, into a project the user names.
  const again = await newFilmDialog(p);
  await again.sel.selectOption("+new");
  await again.dlg.locator('input[aria-label="Film name"]').fill("Teaser");
  await again.dlg.locator('input[aria-label="New project\'s name"]').fill("Spring campaign");
  await p.screenshot({ path: join(SHOTS, `projects-new-film-named-${THEME}.png`) });
  await make(p, again.dlg, "Teaser");
  const teaser = (await films(p)).find((x) => x.name === "Teaser");
  const projects = await p.evaluate(async () => (await import("/src/state/library.ts")).lib.data.projects.map((x) => x.name));
  await c.close();
  assert(value === "Retail", `the Project choice from Retail's panel: "${value}"`);
  assert(inRetail?.project === "Retail" && inRetail.path === at("Retail", "Aisle walk") && listed.includes("Aisle walk"), `made: ${JSON.stringify(inRetail)}; the panel lists ${listed.join(", ")}`);
  assert(teaser?.project === "Spring campaign" && teaser.path === at("Spring campaign", "Teaser") && projects.includes("Spring campaign"), `made: ${JSON.stringify(teaser)}`);
  assert(e.length === 0, e.join(" | "));
  return `${inRetail.path}; ${teaser.path}`;
});

await check(`the Library has no "No project": no row, no list cell, no Move target; Move to project offers a new project named after the film (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ view: "library", query: "?strays=busy" });
  await p.waitForSelector(".pjs");
  const dock = await p.locator(".pjs").innerText();
  await p.locator('.vt [role="radio"]').nth(1).click();
  await p.waitForSelector(".lrs .lr");
  const cells = await p.locator(".lrs .lr .pj2").allTextContents();
  const busy = p.locator(".lrs .lr", { hasText: "Busy film" }).first();
  await p.evaluate(() => window.__rwPreview.freeFilm("Busy film"));
  await busy.click({ button: "right" });
  await p.locator(".pop [role=menuitem]", { hasText: "Move to project" }).first().hover();
  await p.waitForTimeout(400);
  const sub = await p.locator(".pop [role=menuitem]").allTextContents();
  await p.screenshot({ path: join(SHOTS, `projects-library-move-${THEME}.png`) });
  const own = p.locator(".pop [role=menuitem] .ml-l", { hasText: 'A new project named "Busy film"' });
  const hasOwn = (await own.count()) > 0;
  if (hasOwn) await own.first().click();
  await p.waitForFunction(async () => (await import("/src/state/library.ts")).lib.data.films.find((f) => f.name === "Busy film")?.project === "Busy film", null, { timeout: 5000 }).catch(() => {});
  const moved = (await films(p)).find((f) => f.name === "Busy film");
  const said = (await notices(p)).slice(-2).join(" / ");
  const text = await pageText(p);
  await c.close();
  assert(!NOT_IN.test(dock), `the Projects panel: ${dock.replace(/\n/g, " | ")}`);
  assert(!cells.some((t) => NOT_IN.test(t)), `the list's Project column: ${cells.join(" | ")}`);
  assert(!sub.some((t) => NOT_IN.test(t)) && hasOwn, `Move to project: ${sub.join(" | ")}`);
  assert(moved?.project === "Busy film" && moved.path === at("Busy film", "Busy film"), `after Move: ${JSON.stringify(moved)}; the notices: ${said}`);
  assert(!NOT_IN.test(text), "the Library says No project or Not in a project");
  assert(e.length === 0, e.join(" | "));
  return `the busy film's cell "${cells.find((t) => t.includes("In ")) ?? ""}", then moved to ${moved.path}`;
});

/* ------------------------------------------------------------ naming, renaming, deleting and switching projects (0.9.2 newcomer test) */

/** The project rows of the Library's Projects panel, by name. */
const projectRows = (p) => p.$$eval('[data-pane="projects"] .pj', (rs) => rs.map((r) => r.querySelector(".ell")?.textContent ?? ""));
const scanNow = (p) => p.evaluate(async () => (await import("/src/state/library.ts")).scan());
const projectsNow = (p) => p.evaluate(async () => (await import("/src/state/library.ts")).lib.data.projects.map((x) => ({ id: x.id, name: x.name })));

await check(`the Library's + asks for the new project's name, shows it with "No films yet", and Details lets go of the film from another project (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ view: "library" });
  // A film of another project selected, its Details showing.
  const card = p.locator(".pgrid .pc, .lrs .lr").first();
  await card.waitFor({ timeout: 5000 });
  await card.click();
  await p.waitForSelector('[data-pane="details"] .dp h2, [data-pane="details"] .dp .dn, [data-pane="details"] .dp button', { timeout: 5000 }).catch(() => {});
  const picked = await p.evaluate(async () => (await import("/src/state/library.ts")).selectedFilms().map((f) => f.name));
  await p.locator('[data-pane="projects"] .pjh button').first().click();
  const dlg = p.locator(".dlg", { hasText: "New project" });
  await dlg.waitFor({ timeout: 3000 });
  const box = dlg.locator('input[aria-label="Name"]');
  const asked = await box.inputValue();
  await box.fill("Spring campaign");
  await p.screenshot({ path: join(SHOTS, `projects-new-project-name-${THEME}.png`) });
  await dlg.locator("button", { hasText: "Make the project" }).click();
  await p.waitForFunction(async () => (await import("/src/state/library.ts")).lib.data.projects.some((x) => x.name === "Spring campaign"), null, { timeout: 5000 });
  await p.waitForTimeout(300);
  const rows = await projectRows(p);
  const scope = await p.evaluate(async () => JSON.stringify((await import("/src/state/library.ts")).lib.scope));
  const head = await p.locator("[data-empty-head]").textContent().catch(() => null);
  const details = await p.locator('[data-pane="details"]').innerText();
  const stillSelected = await p.evaluate(async () => (await import("/src/state/library.ts")).selectedFilms().map((f) => f.name));
  await p.screenshot({ path: join(SHOTS, `projects-new-project-empty-${THEME}.png`) });
  await c.close();
  assert(picked.length === 1, `no film was selected first: ${picked.join(", ")}`);
  assert(asked === "", `the name box starts with "${asked}"`);
  assert(rows.includes("Spring campaign") && !rows.some((r) => /^New project /.test(r)), `the projects: ${rows.join(", ")}`);
  assert(scope === JSON.stringify({ kind: "project", id: "Spring campaign" }), `the Library shows ${scope}`);
  assert(head === "No films yet", `the empty project says "${head}"`);
  assert(!stillSelected.length && !details.includes(picked[0]), `Details still shows ${picked[0]} (selected: ${stillSelected.join(", ")}): ${details.slice(0, 120).replace(/\n/g, " | ")}`);
  assert(e.length === 0, e.join(" | "));
  return `made "Spring campaign"; Details: "${details.split("\n").slice(-1)[0]}"`;
});

await check(`File > New project… and the project row's right-click Rename and Delete: a project with films is never deleted, an empty one goes to the Recycle Bin after asking (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ view: "library" });
  await p.locator('.mb [data-menu="File"]').click();
  const file = await p.locator(".pop [role=menuitem]").allTextContents();
  const item = p.locator(".pop [role=menuitem]", { hasText: "New project…" });
  const inFile = (await item.count()) > 0;
  if (inFile) await item.first().click();
  else await p.keyboard.press("Escape");
  const dlg = p.locator(".dlg", { hasText: "New project" });
  if (inFile) {
    await dlg.waitFor({ timeout: 3000 });
    await dlg.locator('input[aria-label="Name"]').fill("Old pitch");
    await dlg.locator("button", { hasText: "Make the project" }).click();
    await p.waitForFunction(async () => (await import("/src/state/library.ts")).lib.data.projects.some((x) => x.name === "Old pitch"), null, { timeout: 5000 });
  }
  // Rename a project with films: its name changes, its films stay where they were.
  const retail = (await projectsNow(p)).find((x) => /Retail/.test(x.name));
  const before = (await films(p)).filter((f) => f.project === retail.id);
  const row = (name) => p.locator('[data-pane="projects"] .pj', { hasText: name }).first();
  await row(retail.name).click({ button: "right" });
  await p.waitForSelector(".pop [role=menuitem]", { timeout: 3000 });
  const menu = await p.locator(".pop [role=menuitem]").allTextContents();
  await p.screenshot({ path: join(SHOTS, `projects-row-menu-${THEME}.png`) });
  const rename = p.locator(".pop [role=menuitem]", { hasText: "Rename" });
  assert((await rename.count()) > 0, `no Rename on a project row: ${menu.join(" | ")}`);
  await rename.first().click();
  const rdlg = p.locator(".dlg", { hasText: "Rename project" });
  await rdlg.waitFor({ timeout: 3000 });
  await rdlg.locator('input[aria-label="Name"]').fill("Stores");
  await rdlg.locator("button", { hasText: "Rename" }).click();
  await p.waitForFunction(async () => (await import("/src/state/library.ts")).lib.data.projects.some((x) => x.name === "Stores"), null, { timeout: 5000 });
  const after = (await films(p)).filter((f) => f.project === retail.id);
  // Delete on a project with films: nothing is asked or deleted; the notice says why.
  await row("Stores").click({ button: "right" });
  await p.locator(".pop [role=menuitem]", { hasText: "Delete" }).first().click();
  await p.waitForTimeout(400);
  const askedFull = (await p.locator(".dlg").count()) > 0;
  const said = (await notices(p)).slice(-1)[0] ?? "";
  const kept = (await projectsNow(p)).some((x) => x.name === "Stores") && (await films(p)).filter((f) => f.project === retail.id).length === before.length;
  // Delete on the empty one: asked, then gone.
  await row("Old pitch").click({ button: "right" });
  await p.locator(".pop [role=menuitem]", { hasText: "Delete" }).first().click();
  const cdlg = p.locator(".dlg", { hasText: 'Delete the project "Old pitch"?' });
  await cdlg.waitFor({ timeout: 3000 });
  const ask = await cdlg.innerText();
  await p.screenshot({ path: join(SHOTS, `projects-delete-empty-${THEME}.png`) });
  await cdlg.locator("button", { hasText: "Move to the Recycle Bin" }).click();
  await p.waitForFunction(async () => !(await import("/src/state/library.ts")).lib.data.projects.some((x) => x.name === "Old pitch"), null, { timeout: 5000 });
  const rows = await projectRows(p);
  await c.close();
  assert(inFile, `File has no New project…: ${file.join(" | ")}`);
  assert(menu.some((t) => t.includes("Delete")), `no Delete on a project row: ${menu.join(" | ")}`);
  assert(after.length === before.length && after.every((f, i) => f.path === before[i].path), `Rename moved its films: ${before.map((f) => f.path).join(", ")} -> ${after.map((f) => f.path).join(", ")}`);
  assert(!askedFull && kept && new RegExp(`holds ${before.length} films?, so it was not deleted`).test(said), `Delete on a project with ${before.length} films: asked ${askedFull}, kept ${kept}, said "${said}"`);
  assert(/Recycle Bin/.test(ask) && /no films/.test(ask), `the confirmation: ${ask.replace(/\n/g, " | ")}`);
  assert(!rows.includes("Old pitch") && rows.includes("Stores"), `the projects: ${rows.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return `renamed ${retail.name} -> Stores (${after.length} films stay); "${said}"`;
});

await check(`choosing a project in the project panel shows its films and opens none; an empty one says "No films yet · New film" (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ lastFilm: { path: at("Retail", "Shelf Reset Basics"), name: "Shelf Reset Basics" } });
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Shelf Reset Basics", null, { timeout: 8000 });
  await p.evaluate(() => window.__rwPreview.emptyProject("Empty pitch"));
  await scanNow(p);
  const planning = (await projectsNow(p)).find((x) => /Planning/.test(x.name));
  const inPlanning = (await films(p)).filter((f) => f.project === planning.id).map((f) => f.name).sort();
  await p.locator(".nv2-proj").click();
  await p.locator(".pop [role=menuitem]", { hasText: planning.name }).first().click();
  await p.waitForTimeout(800);
  const open1 = await filmNow(p);
  // Said at once: a film opened by choosing the project would also hide the rest of this check.
  if (open1.bar !== "Shelf Reset Basics") {
    await c.close();
    throw new Error(`choosing ${planning.name} opened ${open1.bar}`);
  }
  // The rows shorten long names in the middle; each row's full name is its title.
  const listed = (await p.locator(".nv2-f .nv2-name").evaluateAll((els) => els.map((el) => (el.getAttribute("title") ?? el.textContent).split(String.fromCharCode(10))[0]))).sort();
  const head1 = (await p.locator(".nv2-proj").textContent())?.trim();
  await p.screenshot({ path: join(SHOTS, `projects-switch-planning-${THEME}.png`) });
  await p.locator(".nv2-proj").click();
  await p.locator(".pop [role=menuitem]", { hasText: "Empty pitch" }).first().click();
  await p.waitForTimeout(500);
  const open2 = await filmNow(p);
  const head2 = (await p.locator(".nv2-proj").textContent())?.trim();
  const none = await p.locator("[data-no-films]").innerText().catch(() => "");
  await p.screenshot({ path: join(SHOTS, `projects-switch-empty-${THEME}.png`) });
  await p.locator("[data-no-films] button", { hasText: "New film" }).click();
  const dlg = p.locator('.dlg[aria-label="New film"]');
  await dlg.waitFor({ timeout: 3000 });
  const into = await dlg.locator('select[aria-label="Project"]').inputValue();
  await c.close();
  assert(open1.bar === "Shelf Reset Basics", `choosing ${planning.name} opened ${open1.bar}`);
  assert(head1 === planning.name && listed.length === inPlanning.length && listed.every((t) => inPlanning.some((n) => n.startsWith(t.split("…")[0]))), `the panel: "${head1}" listing ${listed.join(", ")} (Planning has ${inPlanning.join(", ")})`);
  assert(open2.bar === "Shelf Reset Basics" && head2 === "Empty pitch", `the empty project: "${head2}", open ${open2.bar}`);
  assert(/No films yet/.test(none) && /New film/.test(none), `the empty project's panel: "${none}"`);
  assert(into === "Empty pitch", `New film from it picks "${into}"`);
  assert(e.length === 0, e.join(" | "));
  return `${planning.name}: ${listed.join(", ")}; empty: "${none.replace(/\n/g, " ")}"`;
});

await check(`the film switcher's project row shows that project's films, even an empty one, and opens none (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ lastFilm: { path: at("Retail", "Shelf Reset Basics"), name: "Shelf Reset Basics" } });
  await p.waitForFunction(() => document.querySelector(".wt-film b")?.textContent === "Shelf Reset Basics", null, { timeout: 8000 });
  await p.evaluate(() => window.__rwPreview.emptyProject("Empty pitch"));
  await scanNow(p);
  // Ctrl+O, once more if the window was still busy opening the film.
  for (let i = 0; i < 3; i++) {
    await p.keyboard.press("Control+O");
    if (await p.waitForSelector('.fnd[data-finder="films"] input', { timeout: 3000 }).then(() => true, () => false)) break;
  }
  await p.fill(".fnd input", "Empty pitch");
  const row = p.locator(".fnd-r", { hasText: "Empty pitch" }).first();
  const sub = await row.innerText();
  await row.click();
  await p.waitForTimeout(600);
  const now = await filmNow(p);
  const head = (await p.locator(".nv2-proj").textContent().catch(() => ""))?.trim();
  const none = await p.locator("[data-no-films]").innerText().catch(() => "");
  await p.screenshot({ path: join(SHOTS, `projects-switcher-empty-${THEME}.png`) });
  await c.close();
  assert(now.bar === "Shelf Reset Basics", `opened ${now.bar}`);
  assert(head === "Empty pitch" && /No films yet/.test(none), `the project panel: "${head}", "${none}" (row: ${sub.replace(/\n/g, " ")})`);
  assert(e.length === 0, e.join(" | "));
  return `row "${sub.replace(/\n/g, " ")}"; panel "${none.replace(/\n/g, " ")}"`;
});

/* ------------------------------------------------------------ one name, one project (0.9.2 review repair) */

/** The name dialog's own note (why the name was refused), with its colour as the page shows it. */
const refusal = (dlg) =>
  dlg.locator(".nferr").evaluate((el) => {
    const [r, g, b] = (getComputedStyle(el).color.match(/[\d.]+/g) ?? []).map(Number);
    return { text: el.textContent.trim(), red: r > 170 && g < 110 && b < 110, cls: el.className };
  });
/** Right-click a project row, Rename, type `to`, press Rename. The dialog is left as it is (open when refused). */
async function renameRow(p, from, to) {
  await p.locator('[data-pane="projects"] .pj', { hasText: from }).first().click({ button: "right" });
  await p.locator(".pop [role=menuitem]", { hasText: "Rename" }).first().click();
  const dlg = p.locator(".dlg", { hasText: "Rename project" });
  await dlg.waitFor({ timeout: 3000 });
  await dlg.locator('input[aria-label="Name"]').fill(to);
  await dlg.locator("button", { hasText: "Rename" }).click();
  return dlg;
}
const oneNameEach = (rows) => new Set(rows.map((r) => r.name.trim().toLowerCase())).size === rows.length;

await check(`Rename to a name another project shows is refused in the dialog, in any letter case, and no two projects show one name (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ view: "library" });
  await p.waitForSelector('[data-pane="projects"] .pj');
  const before = await projectsNow(p);
  const retail = before.find((x) => /Retail/.test(x.name));
  const planning = before.find((x) => /Planning/.test(x.name));
  const taken = retail.name.toUpperCase();
  const dlg = await renameRow(p, planning.name, taken);
  // Said at once: a rename that went through closes the dialog, and the rest would wait for a note that never comes.
  const refused = await dlg.locator(".nferr").waitFor({ timeout: 4000 }).then(() => true, () => false);
  if (!refused) {
    const now = await projectsNow(p);
    await p.screenshot({ path: join(SHOTS, `projects-rename-taken-${THEME}.png`) });
    await c.close();
    throw new Error(`renaming ${planning.name} to "${taken}" was accepted: the projects now show ${now.map((x) => x.name).join(", ")}`);
  }
  const why = await refusal(dlg);
  const stillOpen = (await dlg.count()) === 1;
  const during = await projectsNow(p);
  await p.screenshot({ path: join(SHOTS, `projects-rename-taken-${THEME}.png`) });
  // Another name in the same dialog goes through.
  await dlg.locator('input[aria-label="Name"]').fill("Plans");
  await dlg.locator("button", { hasText: "Rename" }).click();
  await p.waitForFunction(async () => (await import("/src/state/library.ts")).lib.data.projects.some((x) => x.name === "Plans"), null, { timeout: 5000 });
  await dlg.waitFor({ state: "detached", timeout: 3000 }).catch(() => {});
  const after = await projectsNow(p);
  const rows = await projectRows(p);
  await c.close();
  assert(stillOpen && why.text === `Another project is already called "${taken}". Choose another name.`, `the dialog: open ${stillOpen}, "${why.text}"`);
  assert(!why.red && !/\b(err|bad|danger)\b/.test(why.cls), `the note is in a warning colour: ${JSON.stringify(why)}`);
  assert(JSON.stringify(during) === JSON.stringify(before), `a refused rename changed the projects: ${during.map((x) => x.name).join(", ")}`);
  assert(after.find((x) => x.id === planning.id)?.name === "Plans" && oneNameEach(after), `after: ${after.map((x) => `${x.id} shown as ${x.name}`).join(", ")}`);
  assert(rows.filter((r) => r === retail.name).length === 1 && rows.includes("Plans"), `the rows: ${rows.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return `"${why.text}"; then ${planning.name} -> Plans`;
});

await check(`after a rename, New project… refuses the name the project now shows, New film with that name typed goes into it, and the name it left makes a new project (${THEME})`, async () => {
  const { page: p, ctx: c, errors: e } = await open({ view: "library" });
  await p.waitForSelector('[data-pane="projects"] .pj');
  const retail = (await projectsNow(p)).find((x) => /Retail/.test(x.name));
  const rdlg = await renameRow(p, retail.name, "Stores");
  await p.waitForFunction(async () => (await import("/src/state/library.ts")).lib.data.projects.some((x) => x.name === "Stores"), null, { timeout: 5000 });
  await rdlg.waitFor({ state: "detached", timeout: 3000 }).catch(() => {});
  const renamed = await projectsNow(p);
  // New project… with the name the renamed project shows: refused in the dialog, nothing made.
  await p.locator('[data-pane="projects"] .pjh button').first().click();
  const dlg = p.locator(".dlg", { hasText: "New project" });
  await dlg.waitFor({ timeout: 3000 });
  await dlg.locator('input[aria-label="Name"]').fill("stores");
  await dlg.locator("button", { hasText: "Make the project" }).click();
  const refused = await dlg.locator(".nferr").waitFor({ timeout: 4000 }).then(() => true, () => false);
  if (!refused) {
    const now = await projectsNow(p);
    await p.screenshot({ path: join(SHOTS, `projects-new-taken-${THEME}.png`) });
    await c.close();
    throw new Error(`New project… "stores" was accepted beside the project renamed to Stores: ${now.map((x) => `${x.id} shown as ${x.name}`).join(", ")}`);
  }
  const why = await refusal(dlg);
  const during = await projectsNow(p);
  await p.screenshot({ path: join(SHOTS, `projects-new-taken-${THEME}.png`) });
  // The name the renamed project left is free: the new project shows it, in a folder of its own.
  await dlg.locator('input[aria-label="Name"]').fill(retail.name);
  await dlg.locator("button", { hasText: "Make the project" }).click();
  await p.waitForFunction(async (n) => (await import("/src/state/library.ts")).lib.data.projects.some((x) => x.name === n), retail.name, { timeout: 5000 }).catch(() => {});
  const leftNote = (await dlg.count()) ? await dlg.locator(".nferr").textContent().catch(() => "") : "";
  if (await dlg.count()) await dlg.locator("button", { hasText: "Cancel" }).click();
  const made = await projectsNow(p);
  const fresh = made.find((x) => x.name === retail.name);
  const scope = await p.evaluate(async () => JSON.stringify((await import("/src/state/library.ts")).lib.scope));
  const emptyHead = await p.locator("[data-empty-head]").textContent().catch(() => null);
  // New film with the renamed project's name typed as a new project's name: it goes into the renamed project.
  const nf = await newFilmDialog(p);
  await nf.sel.selectOption("+new");
  await nf.dlg.locator('input[aria-label="Film name"]').fill("Aisle walk");
  await nf.dlg.locator('input[aria-label="New project\'s name"]').fill("Stores");
  await make(p, nf.dlg, "Aisle walk");
  const film = (await films(p)).find((x) => x.name === "Aisle walk");
  const last = await projectsNow(p);
  await p.screenshot({ path: join(SHOTS, `projects-renamed-new-film-${THEME}.png`) });
  await c.close();
  const all = (rows) => rows.map((x) => `${x.id} shown as ${x.name}`).join(", ");
  assert(why.text === 'Another project is already called "stores". Choose another name.' && !why.red, `the dialog: ${JSON.stringify(why)}`);
  assert(JSON.stringify(during) === JSON.stringify(renamed), `a refused New project… changed the projects: ${all(during)}`);
  assert(fresh && fresh.id !== retail.id && made.length === renamed.length + 1, `New project… "${retail.name}": ${all(made)}${leftNote ? `; the dialog said "${leftNote}"` : ""}`);
  assert(scope === JSON.stringify({ kind: "project", id: fresh.id }) && emptyHead === "No films yet", `the Library shows ${scope}, "${emptyHead}"`);
  assert(film?.project === retail.id && film.path === at(retail.id, "Aisle walk"), `the film: ${JSON.stringify(film)}`);
  assert(last.length === made.length && last.filter((x) => x.name === "Stores").length === 1 && oneNameEach(last), `after New film: ${all(last)}`);
  assert(e.length === 0, e.join(" | "));
  return `"${why.text}"; ${retail.name} again in folder "${fresh.id}"; Aisle walk in ${film.path}`;
});


await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
