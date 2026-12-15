// Headless checks for the bars between panels (0.9.0; Ben: "Some of the resize bars in the ui also don't
// do anything"), in dark and in light, driven with real pointer drags and key presses on the preview:
// - every bar on screen resizes its panels 1:1 with the pointer, and the panel you'd expect is the one
//   that changes: the others keep their sizes;
// - at a clamp the bar stops (the panel at its least or greatest size) and says so while held;
// - the sizes survive a reload; a double-click on a bar puts its panel's default size back;
// - the arrow keys move a focused bar, and don't reach the app's own shortcuts;
// - a gap that can't resize (nothing under the player, a folded dock) is not drawn or announced as a bar;
// - the picture isn't crowded out: on first run, at 1536x864, 1707x1066, 1920x1080 and 1920x1200, it gets
//   45% of the window's height (the Edit band and the row take less than their defaults to leave it that),
//   or at least 40% beside the band and the row at their least, or (0.9.2) at least 30% beside an Edit band
//   that takes what its tracks need and no more (tests/layout-room.e2e.mjs); the row starts folded to its docks' headers
//   only when it would leave the picture under 40% (and a 0.8.1 user's default heights count as first run);
//   a height the user dragged keeps the picture it left on that window and taller ones, at least 160 px, and
//   on a smaller one gives way to keep the picture the same share, at most 30% (0.9.1: 0.9.0 stopped every
//   drag at 30%, which kept the panels under it from showing what they hold; heights saved before 0.9.1 keep
//   0.9.0's 30%, and a drag takes the picture down to 160 px);
// - a row the user opened, dragged or opened a dock into stays that way after a reload and on another
//   window size, and drags on the other bars don't keep first run's folded row folded;
// - on the smallest window the Library's docks give way to the Director's and the films' least widths.
// Panels and bars are found by where they sit in the window (not by names the fix added), so the same
// checks run against an older build and show what it got wrong.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/layout.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs;
//   RW_THEMES  the themes to check, comma-separated (default "dark,light").
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "layout");
const THEMES = (process.env.RW_THEMES ?? "dark,light").split(",").map((t) => t.trim()).filter(Boolean);
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with the tests`);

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
    console.log(`FAIL ${name} — ${e?.message ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}
/** Sizes and moves are compared to the pixel: a drag of 80 px moves its bar and panels 80 px. */
const TOL = 1;
const near = (a, b) => Math.abs(a - b) <= TOL;
const r1 = (x) => Math.round(x * 10) / 10;

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** A fresh window with this saved state; a reload keeps what the page saved since. */
async function open(theme, state, viewport, { nav = false, query = "" } = {}) {
  const context = await browser.newContext({ viewport });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.addInitScript(
    ([s, navOpen]) => {
      if (localStorage.getItem("reelwright.window.v1")) return;
      localStorage.setItem("reelwright.window.v1", JSON.stringify(s));
      localStorage.setItem("rw.nav.open", navOpen ? "1" : "0");
    },
    [{ theme, onboarded: true, ...state }, nav],
  );
  await page.goto(URL0 + query);
  await settled(page, state.view);
  return { page, context, errors };
}
async function settled(page, view) {
  if (view === "library") await page.waitForSelector(".body > .col.grow .rv", { timeout: 30000 });
  else await page.waitForSelector(".body > .col.grow > .pbar", { timeout: 30000 });
  if (await page.$(".editwrap")) await page.waitForSelector(".editwrap .edtl, .editwrap .edempty", { timeout: 30000 });
  // The player bar takes its full height once the film's chapters are read (their names' row), and the
  // heights under it follow: wait for that, then until the panels have kept their sizes for 400 ms.
  if (view !== "library") await page.waitForSelector(".pbar .chn:not(.none)", { timeout: 10000 }).catch(() => {});
  await page.evaluate(async () => {
    const now = () => [".body > .col.grow", ".body > .col.grow > :first-child", ".pbar", ".editwrap", ".dockrow"].map((s) => document.querySelector(s)?.getBoundingClientRect().height ?? -1).join();
    let last = now();
    let since = performance.now();
    const t0 = since;
    while (performance.now() - since < 400 && performance.now() - t0 < 8000) {
      await new Promise((r) => setTimeout(r, 50));
      const n = now();
      if (n !== last) [last, since] = [n, performance.now()];
    }
  });
}

/**
 * Finds the panels and the bars between them by where they sit, and tags each (panels data-tp, bars data-tb):
 * picture, pbar, band (the Edit band), row (the dock row) and its docks, middle (the player column or
 * the Library's films), projects, details, director; bars picture, edit, row, dock:<the dock after it>,
 * projects, details, director. The size of a panel is its width beside the middle, its height in the column.
 */
async function tag(page) {
  return page.evaluate(() => {
    for (const el of document.querySelectorAll("[data-tp], [data-tb]")) {
      el.removeAttribute("data-tp");
      el.removeAttribute("data-tb");
    }
    const panels = {};
    const bars = {};
    const put = (map, name, el, axis) => {
      if (!el) return;
      el.setAttribute(map === panels ? "data-tp" : "data-tb", name);
      map[name] = axis ?? null;
    };
    const mid = document.querySelector(".body > .col.grow");
    const director = document.querySelector(".body > .director");
    put(panels, "middle", mid, "w");
    put(panels, "director", director, "w");
    if (director) put(bars, "director", director.previousElementSibling);
    const dock = (el) => el && el.classList.contains("dock") && !el.classList.contains("director") ? el : null;
    const projects = dock(mid?.previousElementSibling?.previousElementSibling);
    if (projects) {
      put(panels, "projects", projects, "w");
      put(bars, "projects", mid.previousElementSibling);
    }
    const details = dock(mid?.nextElementSibling?.nextElementSibling);
    if (details) {
      put(panels, "details", details, "w");
      put(bars, "details", mid.nextElementSibling);
    }
    const stage = document.querySelector(".body > .col.grow > .stage");
    if (stage) {
      put(panels, "picture", stage, "h");
      if (stage.nextElementSibling && !stage.nextElementSibling.classList.contains("pbar")) put(bars, "picture", stage.nextElementSibling);
    }
    put(panels, "pbar", document.querySelector(".body > .col.grow > .pbar"), "h");
    const band = document.querySelector(".editwrap");
    if (band) {
      put(panels, "band", band, "h");
      put(bars, "edit", band.previousElementSibling);
    }
    const row = document.querySelector(".dockrow");
    if (row) {
      put(panels, "row", row, "h");
      put(bars, "row", row.previousElementSibling);
      const docks = [...row.querySelectorAll(":scope > .dock[data-dock]")];
      docks.forEach((d, i) => {
        put(panels, d.dataset.dock, d, "w");
        if (i > 0) {
          const between = docks[i - 1].nextElementSibling;
          if (between !== d) put(bars, `dock:${d.dataset.dock}`, between);
          else bars[`dock:${d.dataset.dock}`] = "missing";
        }
      });
    }
    return { panels, bars };
  });
}
async function sizes(page) {
  return page.evaluate(() => {
    const out = {};
    for (const el of document.querySelectorAll("[data-tp]")) {
      const r = el.getBoundingClientRect();
      out[el.dataset.tp] = { w: r.width, h: r.height, x: r.x, y: r.y };
    }
    return out;
  });
}
const sizeOf = (found, all, name) => (found.panels[name] === "w" ? all[name].w : all[name].h);

/** What a bar is: on screen, a separator, a resize cursor, a grip; and what it does when the pointer drags it d px. */
async function barInfo(page, name) {
  return page.evaluate((n) => {
    const el = document.querySelector(`[data-tb="${n}"]`);
    if (!el) return null;
    const cs = getComputedStyle(el);
    return { role: el.getAttribute("role"), cursor: cs.cursor, grip: getComputedStyle(el, "::after").content, cls: el.className, clamp: el.getAttribute("data-clamp") };
  }, name);
}
async function drag(page, name, d, { shot } = {}) {
  const bar = page.locator(`[data-tb="${name}"]`);
  await bar.evaluate((e) => e.scrollIntoView({ block: "nearest", inline: "nearest" }));
  const b = await bar.boundingBox();
  assert(b, `the ${name} bar is not on screen`);
  const across = b.height > b.width; // a vertical bar moves left and right
  const x0 = b.x + b.width / 2;
  const y0 = b.y + b.height / 2;
  await page.mouse.move(x0, y0);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(x0 + (across ? (d * i) / 10 : 0), y0 + (across ? 0 : (d * i) / 10));
  // Held: what the bar says while the pointer is past where it stopped.
  const held = await bar.getAttribute("data-clamp");
  if (shot) await page.screenshot({ path: shot });
  await page.mouse.up();
  const a = await bar.boundingBox();
  return { moved: across ? a.x - b.x : a.y - b.y, held };
}

/**
 * Drags a bar d px and checks it moved d (or `moved` when a clamp is expected), the panels in `want`
 * changed by what it says, and every other panel kept its size. `inside`: panels laid out inside the
 * middle, which follow its width when a side bar moves (they are not compared then).
 */
async function moves(page, found, name, d, want, { moved = d, held, skip = [] } = {}) {
  assert(found.bars[name] !== undefined, `there is no ${name} bar`);
  assert(found.bars[name] !== "missing", `there is no bar before ${name.slice(5)}: the docks sit side by side with a plain gap`);
  const before = await sizes(page);
  const r = await drag(page, name, d);
  const after = await sizes(page);
  const changed = {};
  for (const p of Object.keys(found.panels)) {
    const dv = sizeOf(found, after, p) - sizeOf(found, before, p);
    if (Math.abs(dv) > 0.5) changed[p] = r1(dv);
  }
  const said = `the ${name} bar dragged ${d} px moved ${r1(r.moved)} px; changed ${JSON.stringify(changed)}`;
  assert(near(r.moved, moved), `${said}; expected the bar to move ${moved}`);
  for (const [p, dv] of Object.entries(want)) assert(near(changed[p] ?? 0, dv), `${said}; expected ${p} ${dv > 0 ? "+" : ""}${dv}`);
  for (const p of Object.keys(changed)) if (!(p in want) && !skip.includes(p)) throw new Error(`${said}; ${p} should have kept its size`);
  if (held !== undefined) assert((r.held ?? null) === held, `${said}; while held past the stop the bar said clamp=${r.held}, expected ${held}`);
  return `${r1(r.moved)} px, ${Object.entries(changed).map(([p, v]) => `${p} ${v > 0 ? "+" : ""}${v}`).join(", ")}`;
}

/** Every separator on screen is a working bar: the resize cursor and a grip. */
async function allLive(page, found) {
  const bad = [];
  for (const [name, v] of Object.entries(found.bars)) {
    if (v === "missing") continue;
    const info = await barInfo(page, name);
    if (info.role === "separator" && !/resize/.test(info.cursor)) bad.push(`${name} (a separator with the ${info.cursor} cursor)`);
  }
  const unnamed = await page.$$eval('[role="separator"]:not([data-tb])', (els) => els.length);
  if (unnamed) bad.push(`${unnamed} separator(s) between no panels`);
  return bad;
}

/** The docks Manual opens on first run (state/ui.ts MANUAL_DOCKS), and the least heights of the Edit band and the row. */
const MANUAL = ["director", "projects", "details", "scenes", "contents", "effects", "mixer", "look", "export", "assets", "notes", "issues"];
const BAND_MIN = 224;
const ROW_MIN = 150;
const ROW_FOLDED = 40;
/** The picture's least height (shell.css .col > .stage); 0.9.0's was 30% of the window. */
const PICTURE_MIN = 160;
const FIRST_RUNS = {
  "Auto with the Edit timeline": { mode: "auto", open: { auto: ["director", "projects", "details", "edit"], manual: MANUAL } },
  "Manual": { mode: "manual", open: { auto: ["director", "projects", "details"], manual: MANUAL } },
  "Manual with the Edit timeline": { mode: "manual", open: { auto: ["director", "projects", "details"], manual: [...MANUAL, "edit"] } },
};
const WINDOWS = [
  { width: 1536, height: 864 },
  { width: 1707, height: 1066 },
  { width: 1920, height: 1080 },
  { width: 1920, height: 1200 },
];
async function picture(page) {
  return page.evaluate(() => {
    const h = (s) => document.querySelector(s)?.getBoundingClientRect().height ?? 0;
    // The height at which the Edit band shows all its tracks: what it has around the tracks' scrolling area, and the ruler and tracks in it.
    const scroller = document.querySelector(".editwrap .edscroll");
    const content = scroller?.querySelector(":scope > .edcontent");
    const need = scroller && content ? h(".editwrap") - scroller.clientHeight + content.offsetHeight - (content.querySelector(":scope > .edadd")?.offsetHeight ?? 0) : 0;
    return { picture: h(".body > .col.grow > .stage"), band: h(".editwrap"), row: h(".dockrow"), win: window.innerHeight, need };
  });
}
/** The Edit band's default height (Studio.tsx BAND.def). */
const BAND_DEF = 380;
/**
 * 0.9.2: a never-dragged Edit band takes what its tracks need, so the audio tracks show (a newcomer on
 * 1920x1080: "audio tracks are hidden"): above its least height, no more than its tracks need or its default,
 * and the picture keeps 30% of the window (the floor 0.9.0 gave drags).
 */
const forTracks = (s) => s.band > BAND_MIN + TOL && s.band <= Math.min(s.need, BAND_DEF) + TOL && s.picture >= 0.3 * s.win - TOL;
const pct = (x, win) => `${Math.round((x / win) * 1000) / 10}%`;
/**
 * First run folds the row only when the row and the Edit band at their least heights would leave the picture
 * under 40% of the window: `ifOpen` is the picture that would leave (the column's room less those heights).
 */
function foldRule(s) {
  const ifOpen = s.picture + s.band + s.row - BAND_MIN - ROW_MIN;
  return { folded: near(s.row, ROW_FOLDED), ifOpen, mustFold: ifOpen < 0.4 * s.win };
}
/** A dock's control is on screen where a click lands (the row scrolled sideways to it, as a user would). */
const reach = (page, sel) =>
  page.locator(sel).first().scrollIntoViewIfNeeded().then(() =>
    page.evaluate((sel) => {
      const el = document.querySelector(sel);
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(r.x + r.width / 2, r.y + Math.min(r.height / 2, 14));
      if (hit && (hit === el || el.contains(hit))) return null;
      return hit ? `${hit.tagName.toLowerCase()}${typeof hit.className === "string" && hit.className.trim() ? "." + hit.className.trim().split(/\s+/).join(".") : ""}` : "nothing";
    }, sel),
  );
async function pickDock(page, name) {
  await page.locator('button[data-menu="Panels"]').click();
  await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: name }).first().click();
  await page.waitForTimeout(300);
}

for (const theme of THEMES) {
  /* ------------------------------------------------------------ the picture's share of the window */
  for (const win of WINDOWS) {
    const at = `${win.width}x${win.height}`;
    for (const [name, state] of Object.entries(FIRST_RUNS)) {
      const { page, context } = await open(theme, { view: "studio", ...state }, win, { nav: true });
      await check(`${theme} ${at}: on first run in ${name}, the picture gets 45% of the window (40% beside the band and the row at their least), and the row folds only when it must`, async () => {
        const s = await picture(page);
        const said = `picture ${Math.round(s.picture)} px (${pct(s.picture, s.win)}), Edit band ${Math.round(s.band)}, row ${Math.round(s.row)}${near(s.row, ROW_FOLDED) ? " (folded)" : ""}`;
        // At 1536x864 the Edit band's least height (224) and the folded row's headers (40) under the 158 px
        // player bar leave the picture 350 px (40.5%): that is the most there is, and it must get all of it.
        // At 1920x1080 the band and the row at their least leave it 42%: the row stays open.
        const least = near(s.band, BAND_MIN) && (near(s.row, ROW_FOLDED) || near(s.row, ROW_MIN));
        assert(s.picture >= 0.44 * s.win || (least && s.picture >= 0.4 * s.win - TOL) || forTracks(s), said);
        assert(!s.row || s.row >= ROW_MIN - TOL || near(s.row, ROW_FOLDED), `${said}: a row between its headers and its least height`);
        if (s.band && s.row) {
          const r = foldRule(s);
          assert(r.folded === r.mustFold, `${said}: ${r.folded ? "folded, though" : "open, though"} the row open at its least would leave the picture ${pct(r.ifOpen, s.win)}`);
        }
        return `${said}${s.picture >= 0.44 * s.win ? "" : forTracks(s) ? " (the band shows its tracks)" : " (the band at its least)"}`;
      });
      if (name === "Manual with the Edit timeline") await page.screenshot({ path: join(SHOTS, `${theme}-first-run-${at}.png`) });
      await context.close();
    }
    if (win.height === 864) {
      // First run folds the row here; a click on a dock's name opens it, and it stays open.
      const fr = await open(theme, { view: "studio", ...FIRST_RUNS["Manual with the Edit timeline"] }, win, { nav: true });
      await check(`${theme} ${at}: a folded row opened with a click stays open after a reload and on a smaller window`, async () => {
        const s0 = await picture(fr.page);
        assert(near(s0.row, ROW_FOLDED), `the row starts at ${Math.round(s0.row)} px, not folded`);
        await fr.page.locator('.dockrow .dock[data-dock="scenes"] .dh > span').first().click();
        await fr.page.waitForTimeout(150);
        const s1 = await picture(fr.page);
        assert(s1.row >= ROW_MIN - TOL, `after a click on Scenes the row is ${Math.round(s1.row)} px`);
        assert(!(await fr.page.$('.dockrow .dock.folded[title^="Scenes"], .dockrow button.folded')), "the click also folded the Scenes dock");
        await fr.page.reload();
        await settled(fr.page, "studio");
        const s2 = await picture(fr.page);
        assert(near(s2.row, s1.row), `after a reload the row is ${Math.round(s2.row)} px, was ${Math.round(s1.row)}`);
        await fr.page.setViewportSize({ width: 960, height: 600 });
        await fr.page.waitForTimeout(300);
        const s3 = await picture(fr.page);
        assert(s3.row >= ROW_MIN - TOL, `on 960x600 the row folded again (${Math.round(s3.row)} px)`);
        return `folded ${Math.round(s0.row)} -> open ${Math.round(s1.row)}; after a reload ${Math.round(s2.row)}; at 960x600 ${Math.round(s3.row)} (picture ${pct(s3.picture, s3.win)})`;
      });
      await fr.context.close();
      const fd = await open(theme, { view: "studio", ...FIRST_RUNS["Manual with the Edit timeline"] }, win, { nav: true });
      const found = await tag(fd.page);
      await check(`${theme} ${at}: the folded row's bar opens it 1:1, and the height is kept after a reload`, async () => {
        const note = await moves(fd.page, found, "row", -80, { row: 80, picture: -80 }, { skip: [] });
        const before = await picture(fd.page);
        await fd.page.reload();
        await settled(fd.page, "studio");
        const after = await picture(fd.page);
        assert(near(after.row, before.row) && near(after.picture, before.picture), `after a reload: row ${Math.round(after.row)} (was ${Math.round(before.row)}), picture ${Math.round(after.picture)} (was ${Math.round(before.picture)})`);
        return `${note}; row ${Math.round(after.row)} after a reload`;
      });
      await fd.context.close();

      // drags on the picture's and the Edit band's bars leave first run's folded row alone, so it still
      // opens on a window where it fits (it was kept at its 40 px headers for good).
      const f1 = await open(theme, { view: "studio", ...FIRST_RUNS["Manual with the Edit timeline"] }, win, { nav: true });
      await tag(f1.page);
      await check(`${theme} ${at}: drags on the picture's and the Edit band's bars leave the folded row to open on a bigger window`, async () => {
        const s0 = await picture(f1.page);
        assert(near(s0.row, ROW_FOLDED), `the row starts at ${Math.round(s0.row)} px, not folded`);
        await drag(f1.page, "picture", -40);
        await drag(f1.page, "edit", 40);
        const s1 = await picture(f1.page);
        assert(near(s1.row, ROW_FOLDED), `the drags changed the row to ${Math.round(s1.row)} px`);
        await f1.page.setViewportSize({ width: 2560, height: 1440 });
        await f1.page.waitForTimeout(500);
        const s2 = await picture(f1.page);
        assert(s2.row >= ROW_MIN - TOL, `at 2560x1440 the row is still folded (${Math.round(s2.row)} px)`);
        return `folded ${Math.round(s0.row)} px; after the drags ${Math.round(s1.row)}; at 2560x1440 ${Math.round(s2.row)}`;
      });
      await f1.context.close();

      // a dock opened into the folded row from the Docks menu opens the row; then what the docks hold
      // (a Look and a Mixer control, the Recorder's Record) takes a real click on this small window.
      const f2 = await open(theme, { view: "studio", ...FIRST_RUNS["Manual with the Edit timeline"] }, win, { nav: true });
      await check(`${theme} ${at}: Docks > Recorder opens the folded row, and a Look and a Mixer control and the Recorder's Record take a real click`, async () => {
        const s0 = await picture(f2.page);
        assert(near(s0.row, ROW_FOLDED), `the row starts at ${Math.round(s0.row)} px, not folded`);
        await pickDock(f2.page, "Recorder");
        const s1 = await picture(f2.page);
        assert(s1.row >= ROW_MIN - TOL, `after Docks > Recorder the row is ${Math.round(s1.row)} px`);
        const bad = [];
        for (const sel of ['[data-dock="look"] > :not(.dh) button', '[data-dock="mixer"] > :not(.dh) button', '[data-dock="recorder"] :is(.recgo, .ringw)']) {
          const why = await reach(f2.page, sel);
          if (why) bad.push(`${sel} is under ${why}`);
        }
        await f2.page.screenshot({ path: join(SHOTS, `${theme}-${at}-docks-recorder.png`) });
        assert(!bad.length, bad.join("; "));
        return `row ${Math.round(s0.row)} -> ${Math.round(s1.row)} px, picture ${pct(s1.picture, s1.win)}; Look, Mixer and Record reachable`;
      });
      await f2.context.close();
    }
    if (win.height === 1080) {
      // a 0.8.1 user whose Edit band and row were at their default heights (saved whether dragged or not)
      // opens 0.9.0 as a first run: at 1080 px the row at its least leaves the picture 42%, so it stays open.
      const up = await open(theme, { view: "studio", ...FIRST_RUNS["Manual with the Edit timeline"], editHeight: 380, rowHeight: 246 }, win, { nav: true });
      await check(`${theme} ${at}: a 0.8.1 user with Edit and the row at their default heights keeps the row open`, async () => {
        const s = await picture(up.page);
        const said = `picture ${Math.round(s.picture)} px (${pct(s.picture, s.win)}), Edit band ${Math.round(s.band)}, row ${Math.round(s.row)}`;
        assert(s.row >= ROW_MIN - TOL && (s.picture >= 0.4 * s.win - TOL || forTracks(s)), said);
        return said;
      });
      await up.context.close();
    }
    // A height dragged before 0.9.1 (no window height saved with it): kept where it fits, giving way before the picture goes under 30%, as in 0.9.0.
    const dragged = { view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: MANUAL }, editHeight: 560, panes: { studio: { edit: 560 } } };
    {
      const { page, context } = await open(theme, { ...dragged, panes: { studio: { edit: 560, draggedAt: win.height } } }, win, { nav: true });
      await check(`${theme} ${at}: an Edit band dragged to 560 px on this window is kept until the picture is at its least (160 px)`, async () => {
        const s = await picture(page);
        const said = `picture ${Math.round(s.picture)} px (${pct(s.picture, s.win)}), Edit band ${Math.round(s.band)}`;
        assert(s.picture >= PICTURE_MIN - TOL, said);
        if (s.picture + s.band - 560 >= PICTURE_MIN) assert(near(s.band, 560), `${said}: the band had room for its 560 px`);
        return said;
      });
      await context.close();
    }
    const { page, context } = await open(theme, dragged, win, { nav: true });
    await check(`${theme} ${at}: an Edit band dragged to 560 px before 0.9.1 is kept, or gives way before the picture goes under 30%`, async () => {
      const s = await picture(page);
      const said = `picture ${Math.round(s.picture)} px (${pct(s.picture, s.win)}), Edit band ${Math.round(s.band)}`;
      assert(s.picture >= 0.295 * s.win - TOL, said);
      if (s.picture + s.band - 560 >= 0.3 * s.win) assert(near(s.band, 560), `${said}: the band had room for its 560 px`);
      return said;
    });
    if (win.height === 864)
      await check(`${theme} ${at}: the band that gave way has its 560 px again on a taller window`, async () => {
        await page.setViewportSize({ width: 1920, height: 1300 });
        await page.waitForFunction(() => Math.abs(document.querySelector(".editwrap").getBoundingClientRect().height - 560) <= 1, null, { timeout: 3000 }).catch(() => {});
        const s = await picture(page);
        assert(near(s.band, 560), `the Edit band is ${Math.round(s.band)} px at 1920x1300`);
        return `Edit band ${Math.round(s.band)}, picture ${pct(s.picture, s.win)}`;
      });
    await context.close();
  }

  /* ------------------------------------------------------------ the Edit view's bars, large window */
  {
    const open1 = { auto: ["director"], manual: ["director", "edit", "scenes", "mixer", "look", "export"] };
    // What first run gives this layout, which a double-click on the Edit band's and the row's bars puts back.
    const first = await open(theme, { view: "studio", mode: "manual", open: open1 }, { width: 2560, height: 1440 });
    await tag(first.page);
    const firstRun = await picture(first.page);
    await first.context.close();
    const state = {
      view: "studio",
      mode: "manual",
      open: open1,
      editHeight: 360,
      rowHeight: 280,
      directorWidth: { studio: 440, library: 366, machines: 440, socials: 440 },
      panes: { studio: { edit: 360, row: 280, scenes: 340, mixer: 360, look: 340 } },
    };
    const { page, context, errors } = await open(theme, state, { width: 2560, height: 1440 });
    let found = await tag(page);
    await page.screenshot({ path: join(SHOTS, `${theme}-edit-1-start.png`) });

    await check(`${theme}: the Edit view has a working bar at every edge that resizes`, async () => {
      const want = ["picture", "edit", "row", "dock:mixer", "dock:look", "dock:export", "director"];
      const missing = want.filter((n) => found.bars[n] === undefined || found.bars[n] === "missing");
      assert(!missing.length, `no bar at: ${missing.join(", ")}`);
      const bad = await allLive(page, found);
      assert(!bad.length, `not working: ${bad.join("; ")}`);
      return want.join(", ");
    });
    const inside = ["scenes", "mixer", "look", "export"];
    await check(`${theme}: the bar under the picture resizes the picture and the Edit band`, async () =>
      [await moves(page, found, "picture", 80, { picture: 80, band: -80 }), await moves(page, found, "picture", -80, { picture: -80, band: 80 })].join("; "));
    await check(`${theme}: the Edit band's bar resizes the band; the picture gives the room`, async () =>
      [await moves(page, found, "edit", -80, { band: 80, picture: -80 }), await moves(page, found, "edit", 80, { band: -80, picture: 80 })].join("; "));
    await check(`${theme}: the dock row's bar resizes the row; the picture gives the room, the band keeps its height`, async () =>
      [await moves(page, found, "row", -80, { row: 80, picture: -80 }), await moves(page, found, "row", 80, { row: -80, picture: 80 })].join("; "));
    for (const [bar, left, right] of [
      ["dock:mixer", "scenes", "mixer"],
      ["dock:look", "mixer", "look"],
      ["dock:export", "look", "export"],
    ])
      await check(`${theme}: the bar between ${left} and ${right} trades their widths, the rest of the row stays`, async () =>
        [await moves(page, found, bar, 80, { [left]: 80, [right]: -80 }), await moves(page, found, bar, -80, { [left]: -80, [right]: 80 })].join("; "));
    await check(`${theme}: the Director's bar resizes the Director; the player column gives the room`, async () =>
      [await moves(page, found, "director", -80, { director: 80, middle: -80 }, { skip: inside }), await moves(page, found, "director", 80, { director: -80, middle: 80 }, { skip: inside })].join("; "));

    await check(`${theme}: at the picture's least height (160 px) the Edit band's bar stops, and says so while held`, async () => {
      const s = await sizes(page);
      const least = PICTURE_MIN;
      const room = sizeOf(found, s, "picture") - least;
      assert(room > 40, `the picture has only ${r1(room)} px over its least height to start with`);
      const note = await moves(page, found, "edit", -Math.ceil(room) - 100, { band: room, picture: -room }, { moved: -room, held: "start" });
      const p = sizeOf(found, await sizes(page), "picture");
      assert(near(p, least), `the picture is ${p} px, not ${least}`);
      return note;
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-edit-2-picture-at-least.png`) });
    await check(`${theme}: with the picture at its least height, the row's bar takes the room from the Edit band`, async () =>
      [await moves(page, found, "row", -80, { row: 80, band: -80 }), await moves(page, found, "row", 80, { row: -80, picture: 80 })].join("; "));

    await check(`${theme}: the Edit view's sizes survive a reload`, async () => {
      await moves(page, found, "dock:look", 60, { mixer: 60, look: -60 });
      await moves(page, found, "director", -50, { director: 50, middle: -50 }, { skip: inside });
      const before = await sizes(page);
      await page.reload();
      await settled(page, "studio");
      found = await tag(page);
      const after = await sizes(page);
      const off = Object.keys(found.panels).filter((p) => !near(sizeOf(found, after, p), sizeOf(found, before, p)));
      assert(!off.length, `after a reload: ${off.map((p) => `${p} ${r1(sizeOf(found, before, p))} -> ${r1(sizeOf(found, after, p))}`).join(", ")}`);
      return Object.keys(found.panels).map((p) => `${p} ${Math.round(sizeOf(found, after, p))}`).join(", ");
    });

    await check(`${theme}: the arrow keys move a focused bar, 8 px a press and 40 with Shift`, async () => {
      const tc = () => page.locator(".pbar .tc").first().textContent();
      const t0 = await tc();
      const s0 = await sizes(page);
      await page.locator('[data-tb="edit"]').focus();
      await page.keyboard.press("ArrowUp");
      await page.keyboard.press("ArrowUp");
      await page.keyboard.press("Shift+ArrowDown");
      const s1 = await sizes(page);
      const band = sizeOf(found, s1, "band") - sizeOf(found, s0, "band");
      assert(near(band, 16 - 40), `the Edit band changed ${r1(band)} px for Up, Up, Shift+Down (expected -24)`);
      await page.locator('[data-tb="dock:look"]').focus();
      await page.keyboard.press("ArrowRight");
      const s2 = await sizes(page);
      const mixer = sizeOf(found, s2, "mixer") - sizeOf(found, s1, "mixer");
      const look = sizeOf(found, s2, "look") - sizeOf(found, s1, "look");
      assert(near(mixer, 8) && near(look, -8), `Right on the Look bar: mixer ${r1(mixer)}, look ${r1(look)} (expected +8, -8)`);
      await page.locator('[data-tb="director"]').focus();
      await page.keyboard.press("ArrowLeft");
      const s3 = await sizes(page);
      const dir = sizeOf(found, s3, "director") - sizeOf(found, s2, "director");
      assert(near(dir, 8), `Left on the Director's bar: the Director changed ${r1(dir)} (expected +8)`);
      assert((await tc()) === t0, `the arrow keys also moved the playhead: ${t0} -> ${await tc()}`);
      return `band ${r1(band)}, mixer +${r1(mixer)} / look ${r1(look)}, Director +${r1(dir)}; playhead stayed at ${t0}`;
    });

    await check(`${theme}: a double-click on a bar puts its panel's default size back`, async () => {
      for (const b of ["edit", "row", "dock:look", "director"]) await page.locator(`[data-tb="${b}"]`).dblclick();
      await page.waitForTimeout(100);
      const s = await sizes(page);
      const got = { band: sizeOf(found, s, "band"), row: sizeOf(found, s, "row"), mixer: sizeOf(found, s, "mixer"), look: sizeOf(found, s, "look"), director: sizeOf(found, s, "director") };
      // The defaults: the band and the row as first run has them, Audio mixer 300 and Look its least, 256 (shell.css), the Director 440.
      const want = { band: firstRun.band, row: firstRun.row, mixer: 300, look: 256, director: 440 };
      const off = Object.keys(want).filter((k) => !near(got[k], want[k]));
      assert(!off.length, off.map((k) => `${k} ${r1(got[k])}, expected ${want[k]}`).join("; "));
      return Object.entries(got).map(([k, v]) => `${k} ${r1(v)}`).join(", ");
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-edit-3-after.png`) });
    if (errors.length) await check(`${theme}: the Edit view ran without page errors`, async () => assert(false, errors.join(" | ")));
    await context.close();
  }

  /* ------------------------------------------------------------ the Edit view's bars, small window */
  {
    // The Edit band was dragged to 560 px on a bigger window before 0.9.1: here it gave way, and the picture has
    // 30% (0.9.0's least). 0.9.1: a drag on its bar takes the picture on down to 160 px, and stops there.
    const state = { view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: MANUAL }, editHeight: 560, panes: { studio: { edit: 560 } } };
    const { page, context } = await open(theme, state, { width: 1536, height: 864 }, { nav: true });
    let found = await tag(page);
    await check(`${theme}: on a small window with the picture at its least, the drags stay exact`, async () => {
      const p0 = sizeOf(found, await sizes(page), "picture");
      const notes = [`picture ${r1(p0)}`];
      const room = p0 - PICTURE_MIN;
      assert(room > 40, `the picture has only ${r1(room)} px over its least height to start with`);
      notes.push(await moves(page, found, "edit", -Math.ceil(room) - 40, { band: room, picture: -room }, { moved: -room, held: "start" }));
      notes.push(await moves(page, found, "edit", 40, { band: -40, picture: 40 }));
      notes.push(await moves(page, found, "picture", -20, { band: 20, picture: -20 }));
      const before = await sizes(page);
      await page.reload();
      await settled(page, "studio");
      found = await tag(page);
      const after = await sizes(page);
      assert(near(sizeOf(found, after, "band"), sizeOf(found, before, "band")), `after a reload the band is ${r1(sizeOf(found, after, "band"))}, was ${r1(sizeOf(found, before, "band"))}`);
      return notes.join("; ");
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-edit-small.png`) });
    await context.close();
  }

  /* ------------------------------------------------------------ the Library */
  {
    const state = {
      view: "library",
      mode: "auto",
      open: { auto: ["director", "projects", "details"], manual: ["director", "projects", "details"] },
      directorWidth: { studio: 440, library: 420, machines: 440, socials: 440 },
      panes: { library: { projects: 260, details: 300 } },
    };
    const { page, context, errors } = await open(theme, state, { width: 1920, height: 1200 });
    let found = await tag(page);
    await page.screenshot({ path: join(SHOTS, `${theme}-library-1-start.png`) });
    await check(`${theme}: the Library's bars beside Projects, Details and the Director all work`, async () => {
      const missing = ["projects", "details", "director"].filter((n) => found.bars[n] === undefined);
      assert(!missing.length, `no bar at: ${missing.join(", ")}`);
      const bad = await allLive(page, found);
      assert(!bad.length, `not working: ${bad.join("; ")}`);
    });
    await check(`${theme}: Projects' bar resizes Projects; the films give the room`, async () =>
      [await moves(page, found, "projects", 80, { projects: 80, middle: -80 }), await moves(page, found, "projects", -80, { projects: -80, middle: 80 })].join("; "));
    await check(`${theme}: Details' bar resizes Details; the films give the room`, async () =>
      [await moves(page, found, "details", -80, { details: 80, middle: -80 }), await moves(page, found, "details", 80, { details: -80, middle: 80 })].join("; "));
    await check(`${theme}: the Director's bar resizes the Director; Details keeps its width`, async () =>
      [await moves(page, found, "director", -80, { director: 80, middle: -80 }), await moves(page, found, "director", 80, { director: -80, middle: 80 })].join("; "));
    await check(`${theme}: Details and the Director stop at their greatest widths, Projects at the films' least`, async () => {
      const s = await sizes(page);
      const details = 560 - sizeOf(found, s, "details");
      const director = 760 - sizeOf(found, s, "director");
      const notes = [await moves(page, found, "details", -details - 100, { details, middle: -details }, { moved: -details, held: "start" })];
      notes.push(await moves(page, found, "director", -director - 100, { director, middle: -director }, { moved: -director, held: "start" }));
      const room = sizeOf(found, await sizes(page), "middle") - 280;
      assert(room > 0 && room < 100, `the films have ${r1(room)} px over their least width`);
      notes.push(await moves(page, found, "projects", room + 100, { projects: room, middle: -room }, { moved: room, held: "end" }));
      return notes.join("; ");
    });
    await check(`${theme}: the Library's sizes survive a reload`, async () => {
      for (const b of ["projects", "details", "director"]) await page.locator(`[data-tb="${b}"]`).dblclick();
      await moves(page, found, "projects", 44, { projects: 44, middle: -44 });
      await moves(page, found, "details", -36, { details: 36, middle: -36 });
      const before = await sizes(page);
      await page.reload();
      await settled(page, "library");
      found = await tag(page);
      const after = await sizes(page);
      const off = Object.keys(found.panels).filter((p) => !near(sizeOf(found, after, p), sizeOf(found, before, p)));
      assert(!off.length, `after a reload: ${off.map((p) => `${p} ${r1(sizeOf(found, before, p))} -> ${r1(sizeOf(found, after, p))}`).join(", ")}`);
      return ["projects", "details", "director"].map((p) => `${p} ${Math.round(sizeOf(found, after, p))}`).join(", ");
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-library-2-after.png`) });
    await check(`${theme}: a double-click puts the Library's docks back to their default widths`, async () => {
      for (const b of ["projects", "details", "director"]) await page.locator(`[data-tb="${b}"]`).dblclick();
      await page.waitForTimeout(100);
      const s = await sizes(page);
      const got = { projects: sizeOf(found, s, "projects"), details: sizeOf(found, s, "details"), director: sizeOf(found, s, "director") };
      const want = { projects: 196, details: 256, director: 366 };
      const off = Object.keys(want).filter((k) => !near(got[k], want[k]));
      assert(!off.length, off.map((k) => `${k} ${r1(got[k])}, expected ${want[k]}`).join("; "));
      return Object.entries(got).map(([k, v]) => `${k} ${r1(v)}`).join(", ");
    });
    await check(`${theme}: beside a folded dock the gap is plain, not a bar`, async () => {
      await page.locator('[data-tp="details"] .dh').dblclick();
      await page.waitForSelector(".body > .dock.folded", { timeout: 3000 });
      const gap = await page.evaluate(() => {
        const el = document.querySelector(".body > .dock.folded")?.previousElementSibling;
        return el && { role: el.getAttribute("role"), cursor: getComputedStyle(el).cursor, grip: getComputedStyle(el, "::after").content, focusable: el.tabIndex >= 0 };
      });
      assert(gap, "no gap before the folded Details");
      assert(gap.role !== "separator" && !/resize/.test(gap.cursor) && gap.grip === "none" && !gap.focusable, `the gap beside folded Details still acts as a bar: ${JSON.stringify(gap)}`);
      await page.locator(".body > .dock.folded").click();
    });
    if (errors.length) await check(`${theme}: the Library ran without page errors`, async () => assert(false, errors.join(" | ")));
    await context.close();
  }
  {
    // The smallest window with Projects and Details dragged to their widest and a wide Director: the
    // Library's docks give way (down to their own floors), not the Director (272 px) or the films (280 px).
    const state = {
      view: "library",
      mode: "auto",
      open: { auto: ["director", "projects", "details"], manual: MANUAL },
      directorWidth: { studio: 440, library: 760, machines: 440, socials: 440 },
      panes: { library: { projects: 560, details: 560 } },
    };
    const { page, context } = await open(theme, state, { width: 960, height: 600 });
    await check(`${theme} 960x600: with Projects and Details dragged to their widest, the Director keeps 272 px and the films 280; Projects and Details give way`, async () => {
      const w = await page.evaluate(() => {
        const w = (s) => document.querySelector(s)?.getBoundingClientRect().width ?? 0;
        return { director: w(".body > .director"), films: w(".body > .col.grow"), projects: w('.body > [data-pane="projects"]'), details: w('.body > [data-pane="details"]'), past: document.documentElement.scrollWidth - innerWidth };
      });
      const said = `Director ${Math.round(w.director)}, films ${Math.round(w.films)}, Projects ${Math.round(w.projects)}, Details ${Math.round(w.details)}`;
      await page.screenshot({ path: join(SHOTS, `${theme}-library-960x600.png`) });
      assert(w.director >= 272 - TOL && w.films >= 280 - TOL, `${said}: the Director or the films went under their least widths`);
      assert(w.projects >= 168 - TOL && w.details >= 168 - TOL && w.past <= 0, `${said}, ${w.past} px past the window`);
      return said;
    });
    await context.close();
  }

  /* ------------------------------------------------------------ nothing under the player */
  {
    const state = { view: "studio", mode: "auto", open: { auto: ["director"], manual: ["director"] } };
    const { page, context } = await open(theme, state, { width: 1600, height: 1000 }, { nav: true });
    const found = await tag(page);
    await check(`${theme}: with nothing under the player, the gap under the picture is plain, not a bar`, async () => {
      const gap = await page.evaluate(() => {
        const el = document.querySelector(".body > .col.grow > .stage")?.nextElementSibling;
        return el && !el.classList.contains("pbar") ? { role: el.getAttribute("role"), cursor: getComputedStyle(el).cursor, grip: getComputedStyle(el, "::after").content, focusable: el.tabIndex >= 0 } : null;
      });
      assert(gap, "no gap between the picture and the player bar");
      assert(gap.role !== "separator" && !/resize/.test(gap.cursor) && gap.grip === "none" && !gap.focusable, `it still looks and acts like a bar: ${JSON.stringify(gap)}`);
      const bad = await allLive(page, found);
      assert(!bad.length, `not working: ${bad.join("; ")}`);
      return `role ${gap.role}, cursor ${gap.cursor}, grip ${gap.grip}`;
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-auto.png`) });
    await context.close();
  }

  {
    // The windows the clip-effect, pin and Transcript checks ran at before they moved to taller ones
    // (clipfx, pins: 1700x1100, Edit, Look and Mixer on first run; docks: 1600x1000, Edit and Transcript
    // with 0.8.1's saved row height): what those checks use is on screen and takes a real click.
    const fx = await open(theme, { view: "studio", mode: "manual", open: { auto: ["director", "edit"], manual: ["edit", "look", "mixer"] } }, { width: 1700, height: 1100 });
    await check(`${theme} 1700x1100: on first run with Edit, Look and Mixer, a V1 clip and the Look and Mixer controls take a real click (the row opened if it starts folded)`, async () => {
      const s0 = await picture(fx.page);
      const r0 = foldRule(s0);
      assert(r0.folded === r0.mustFold && (s0.picture >= 0.4 * s0.win - TOL || forTracks(s0)), `first run: picture ${pct(s0.picture, s0.win)}, row ${Math.round(s0.row)}; the row open would leave ${pct(r0.ifOpen, s0.win)}`);
      if (r0.folded) await fx.page.locator('.dockrow .dock[data-dock="look"] .dh > span').first().click();
      await fx.page.waitForSelector(".dockrow:not(.folded)", { timeout: 2000 });
      await fx.page.waitForTimeout(150);
      const s1 = await picture(fx.page);
      const bad = [];
      for (const sel of ['[data-item="clip-2"]', '[data-dock="look"] > :not(.dh) button', '[data-dock="mixer"] > :not(.dh) button']) {
        const why = await reach(fx.page, sel);
        if (why) bad.push(`${sel} is under ${why}`);
      }
      await fx.page.locator('[data-item="clip-2"]').first().click();
      await fx.page.waitForSelector('[data-item="clip-2"].on', { timeout: 2000 }).catch(() => bad.push("clip-2 was not selected by a click"));
      await fx.page.screenshot({ path: join(SHOTS, `${theme}-1700x1100-fx.png`) });
      assert(!bad.length, bad.join("; "));
      return `opened: picture ${Math.round(s1.picture)} px (${pct(s1.picture, s1.win)}), Edit band ${Math.round(s1.band)}, row ${Math.round(s1.row)}; clip-2 selected with a click, Look's and the Mixer's first controls reachable`;
    });
    await fx.context.close();
    const tx = await open(theme, { view: "studio", mode: "manual", rowHeight: 300, open: { auto: ["director", "edit"], manual: ["director", "edit", "transcript"] } }, { width: 1600, height: 1000 }, { query: "?edit=talk" });
    await check(`${theme} 1600x1000: with Edit and Transcript and 0.8.1's saved row height, a V1 take and the Transcript's words take a real click`, async () => {
      const s = await picture(tx.page);
      const said = `picture ${Math.round(s.picture)} px (${pct(s.picture, s.win)}), Edit band ${Math.round(s.band)}, row ${Math.round(s.row)}`;
      assert(s.picture >= 0.3 * s.win - TOL && s.band >= BAND_MIN - TOL && s.row >= ROW_MIN - TOL, said);
      await tx.page.waitForSelector("[data-transcript] .tw", { timeout: 20000 });
      const bad = [];
      for (const sel of ['[data-item="c1"]', "[data-transcript] .tw"]) {
        const why = await reach(tx.page, sel);
        if (why) bad.push(`${sel} is under ${why}`);
      }
      await tx.page.screenshot({ path: join(SHOTS, `${theme}-1600x1000-transcript.png`) });
      assert(!bad.length, `${said}: ${bad.join("; ")}`);
      return `${said}; the take c1 and the words reachable`;
    });
    await tx.context.close();
  }

  {
    // The Edit band low in the window (the picture taller above it): its header's menus don't fit under
    // their buttons. They open above them, not slid up over the button that opened them.
    const state = { view: "studio", mode: "auto", editHeight: BAND_MIN, open: { auto: ["director", "edit"], manual: ["director", "edit"] } };
    const { page, context } = await open(theme, state, { width: 1600, height: 1000 });
    await check(`${theme}: a menu from the Edit band's header that doesn't fit under its button opens above it`, async () => {
      const notes = [];
      for (const m of ["Send to another editor", "Open from another editor"]) {
        const button = page.locator(".edhb button", { hasText: m }).first();
        const b = await button.boundingBox();
        await button.click();
        await page.waitForSelector(".pop", { timeout: 5000 });
        await page.waitForTimeout(100);
        const p = await page.locator(".pop").boundingBox();
        const over = !(p.y + p.height <= b.y || p.y >= b.y + b.height || p.x + p.width <= b.x || p.x >= b.x + b.width);
        await page.screenshot({ path: join(SHOTS, `${theme}-menu-${m.toLowerCase()}.png`) });
        await page.keyboard.press("Escape");
        await page.waitForTimeout(100);
        assert(!over, `the ${m} menu (y ${Math.round(p.y)} to ${Math.round(p.y + p.height)}) covers its button (y ${Math.round(b.y)} to ${Math.round(b.y + b.height)})`);
        assert(p.y >= 0 && p.y + p.height <= 1000, `the ${m} menu runs past the window: y ${Math.round(p.y)} to ${Math.round(p.y + p.height)}`);
        notes.push(`${m}: menu y ${Math.round(p.y)}-${Math.round(p.y + p.height)}, button y ${Math.round(b.y)}`);
      }
      return notes.join("; ");
    });
    await context.close();
  }
}

await browser.close();
console.log(`\n${results.length - failed} of ${results.length} passed`);
process.exit(failed ? 1 : 0);
