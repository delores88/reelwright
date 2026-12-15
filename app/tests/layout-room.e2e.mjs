// Headless checks for the room each part of the Edit view gets (0.9.2; a newcomer on the installed 0.9.1:
// at 1280x800 "the Director takes about half the width, the player is a thumbnail"; at 1920x1080 "the bottom
// panel row runs off the right edge, audio tracks are hidden"), in dark and in light, at 1280x800 and
// 1920x1080, measured in real pixels on the preview with the project list open, as a newcomer has it:
// - never dragged, the Director takes about a quarter of the window (at most 28% of its width), so the
//   player and the timeline get the room; it is still dragged 1:1 and the dragged width is kept;
// - a width the user dragged is theirs: exactly as saved on the window it was dragged on and on wider ones;
//   on a narrower window it keeps its share of the window, and it is back to the pixel when the window is
//   wide again (what is saved is never changed); a width saved before 0.9.2 is kept wherever it is at most
//   40% of the window;
// - at 1920x1080 the Edit timeline with Scenes, Look, Assets and Transcript under it: every panel of the row
//   is whole inside the row (none runs off its edge), and there is no "more panels" button;
// - at 1280x800 the same row can't hold them all: a button at the edge says which panels are beyond it, has
//   a tooltip, brings them into view when clicked, and one appears at the other edge to come back;
// - the Edit timeline shows its audio tracks without scrolling: all of them at 1920x1080 beside the row, the
//   first one at 1280x800, while the picture keeps 30% of the window's height;
// - heights and widths the user dragged are shown exactly as saved on the window they were dragged on.
// The player and the timeline showing the same time is fix/092-one-playhead-clip's (tests/oneplayhead.e2e.mjs).
// Panels are found by what 0.9.1 already had (.director, .dockrow, data-dock, data-bar, data-track), so the
// same checks run against 0.9.1 and show what it got wrong.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/layout-room.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs;
//   RW_THEMES  the themes to check, comma-separated (default "dark,light").
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "layout-room");
const THEMES = (process.env.RW_THEMES ?? "dark,light").split(",").map((t) => t.trim()).filter(Boolean);
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with the tests`);

let failed = 0;
let passed = 0;
async function check(name, fn) {
  try {
    const note = await fn();
    passed++;
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name} — ${e?.message ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}
const TOL = 1;
const near = (a, b) => Math.abs(a - b) <= TOL;
const r0 = (x) => Math.round(x);
const pct = (x, of) => `${Math.round((x / of) * 1000) / 10}%`;

const SMALL = { width: 1280, height: 800 };
const BIG = { width: 1920, height: 1080 };
const ROW = ["scenes", "look", "assets", "transcript"];
/** What the newcomer had open: the Edit timeline and four panels under it, beside the Director. */
const NEWCOMER = { view: "studio", mode: "auto", rowOpened: true, open: { auto: ["director", "projects", "details", "edit", ...ROW], manual: ["director"] } };
/** The Edit timeline alone under the player, as "Make it and add media" leaves a new film. */
const TIMELINE = { view: "studio", mode: "auto", open: { auto: ["director", "projects", "details", "edit"], manual: ["director"] } };

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function open(theme, state, viewport) {
  const context = await browser.newContext({ viewport });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.addInitScript(
    ([s]) => {
      if (localStorage.getItem("reelwright.window.v1")) return;
      localStorage.setItem("reelwright.window.v1", JSON.stringify(s));
      localStorage.setItem("rw.nav.open", "1");
    },
    [{ theme, onboarded: true, ...state }],
  );
  await page.goto(URL0);
  await settled(page);
  return { page, context, errors };
}
async function settled(page) {
  await page.waitForSelector(".body > .col.grow > .pbar", { timeout: 30000 });
  if (await page.$(".editwrap")) await page.waitForSelector(".editwrap .edtl, .editwrap .edempty", { timeout: 30000 });
  await page.waitForSelector(".pbar .chn:not(.none)", { timeout: 10000 }).catch(() => {});
  await page.evaluate(async () => {
    const now = () =>
      [".body > .director", ".body > .col.grow", ".body > .col.grow > :first-child", ".pbar", ".editwrap", ".dockrow"]
        .map((s) => {
          const r = document.querySelector(s)?.getBoundingClientRect();
          return r ? `${r.width}x${r.height}` : "-";
        })
        .join();
    let last = now();
    let since = performance.now();
    const t0 = since;
    while (performance.now() - since < 500 && performance.now() - t0 < 8000) {
      await new Promise((r) => setTimeout(r, 50));
      const n = now();
      if (n !== last) [last, since] = [n, performance.now()];
    }
  });
}
/** Where everything is, in px. */
const M = (page) =>
  page.evaluate(() => {
    const box = (s) => {
      const r = document.querySelector(s)?.getBoundingClientRect();
      return r ? { x: r.x, y: r.y, w: r.width, h: r.height, r: r.right, b: r.bottom } : null;
    };
    const row = document.querySelector(".dockrow");
    const scroller = document.querySelector(".editwrap .edscroll");
    const sr = scroller?.getBoundingClientRect();
    return {
      win: { w: innerWidth, h: innerHeight },
      director: box(".body > .director"),
      col: box(".body > .col.grow"),
      picture: box(".body > .col.grow > .stage"),
      band: box(".editwrap"),
      row: box(".dockrow"),
      rowScroll: row ? { at: row.scrollLeft, all: row.scrollWidth, shown: row.clientWidth } : null,
      docks: row
        ? [...row.querySelectorAll(":scope > .dock[data-dock]")].map((d) => {
            const r = d.getBoundingClientRect();
            return { id: d.dataset.dock, x: r.x, r: r.right, w: r.width };
          })
        : [],
      // Each track's lane, and how much of its height is inside the timeline's own view (under the ruler).
      tracks: scroller
        ? [...scroller.querySelectorAll("[data-track]")].map((t) => {
            const r = t.getBoundingClientRect();
            const top = Math.max(r.top, sr.top);
            const bottom = Math.min(r.bottom, sr.top + scroller.clientHeight);
            return { id: t.dataset.track, h: r.height, seen: Math.max(0, bottom - top) };
          })
        : [],
      saved: JSON.parse(localStorage.getItem("reelwright.window.v1") ?? "{}"),
    };
  });
/** The "more panels" buttons at the row's edges: on screen, inside the row, with a tooltip. */
const cues = (page) =>
  page.evaluate(() => {
    const row = document.querySelector(".dockrow");
    if (!row) return [];
    const rr = row.getBoundingClientRect();
    return [...row.querySelectorAll(":scope > .rowcue > button")].map((b) => {
      const r = b.getBoundingClientRect();
      const cs = getComputedStyle(b);
      const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return { side: r.x + r.width / 2 < rr.x + rr.width / 2 ? "left" : "right", title: b.getAttribute("data-tip") ?? b.getAttribute("title") ?? "", label: b.getAttribute("aria-label") ?? "", inside: r.x >= rr.x - 1 && r.right <= rr.right + 1 && r.width >= 20 && r.height >= 20, onTop: !!hit && (hit === b || b.contains(hit)), bg: cs.backgroundColor };
    });
  });
const isRed = (rgb) => {
  const m = /rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(rgb);
  return !!m && +m[1] > 150 && +m[1] > 1.8 * +m[2] && +m[1] > 1.8 * +m[3];
};
async function dragBar(page, name, d) {
  const bar = page.locator(`[data-bar="${name}"]`).first();
  const b = await bar.boundingBox();
  assert(b, `the ${name} bar is not on screen`);
  const x0 = b.x + b.width / 2;
  const y0 = b.y + b.height / 2;
  await page.mouse.move(x0, y0);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(x0 + (d * i) / 10, y0);
  await page.mouse.up();
  await page.waitForTimeout(200);
}

for (const theme of THEMES) {
  /* ------------------------------------------------------------ the Director's width */
  for (const win of [SMALL, BIG]) {
    const at = `${win.width}x${win.height}`;
    const { page, context, errors } = await open(theme, NEWCOMER, win);
    await check(`${theme} ${at}: never dragged, the Director takes at most 28% of the window and the player column is the widest panel`, async () => {
      const m = await M(page);
      const said = `Director ${r0(m.director.w)} px (${pct(m.director.w, m.win.w)}), player column ${r0(m.col.w)} px`;
      assert(m.director.w <= 0.28 * m.win.w + TOL, said);
      assert(m.director.w >= 320 - TOL, `${said}: under its least width, 320`);
      assert(m.col.w >= 1.5 * m.director.w, `${said}: the player column is under one and a half times the Director`);
      assert(!errors.length, `page errors: ${errors.join("; ")}`);
      return said;
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-${at}.png`) });
    await check(`${theme} ${at}: the Director's bar still resizes it 1:1, and the width is kept after a reload`, async () => {
      const a = await M(page);
      await dragBar(page, "director", -70);
      const b = await M(page);
      assert(near(b.director.w, a.director.w + 70), `dragged 70 px wider from ${r0(a.director.w)}: ${r0(b.director.w)}`);
      await page.reload();
      await settled(page);
      const c = await M(page);
      assert(near(c.director.w, b.director.w), `after a reload ${r0(c.director.w)}, not ${r0(b.director.w)}`);
      return `${r0(a.director.w)} -> ${r0(b.director.w)} px, kept`;
    });
    await context.close();
  }
  {
    // Dragged to 605 px on a 1920 px window (0.9.2 keeps the window it was dragged on).
    const { page, context } = await open(theme, { ...NEWCOMER, directorWidth: { studio: 605, library: 366, machines: 440, socials: 440 }, directorAt: { studio: 1920 } }, BIG);
    await check(`${theme}: a Director dragged to 605 px at 1920 is 605 there, keeps its share at 1280, and is 605 again at 1920`, async () => {
      const a = await M(page);
      assert(near(a.director.w, 605), `at 1920 it is ${r0(a.director.w)} px, not the 605 that was saved`);
      await page.setViewportSize(SMALL);
      await settled(page);
      const b = await M(page);
      assert(b.director.w <= 0.33 * b.win.w + TOL, `at 1280 it is ${r0(b.director.w)} px (${pct(b.director.w, b.win.w)}); its share at 1920 was ${pct(605, 1920)}`);
      assert(b.director.w >= 320 - TOL, `at 1280 it is ${r0(b.director.w)} px, under its least`);
      assert(b.saved.directorWidth?.studio === 605, `the saved width became ${b.saved.directorWidth?.studio}`);
      await page.screenshot({ path: join(SHOTS, `${theme}-dragged-605-at-1280.png`) });
      await page.setViewportSize(BIG);
      await settled(page);
      const c = await M(page);
      assert(near(c.director.w, 605), `back at 1920 it is ${r0(c.director.w)} px`);
      return `1920: 605, 1280: ${r0(b.director.w)} (${pct(b.director.w, b.win.w)}), 1920: ${r0(c.director.w)}`;
    });
    await context.close();
  }
  {
    // A width saved by 0.9.1, which kept no window with it.
    const old = { ...NEWCOMER, directorWidth: { studio: 605, library: 366, machines: 440, socials: 440 } };
    const big = await open(theme, old, BIG);
    const small = await open(theme, old, SMALL);
    await check(`${theme}: a Director width saved before 0.9.2 (605 px) is kept at 1920 and takes at most 40% of a 1280 px window`, async () => {
      const a = await M(big.page);
      const b = await M(small.page);
      assert(near(a.director.w, 605), `at 1920 it is ${r0(a.director.w)} px, not 605`);
      assert(b.director.w <= 0.4 * b.win.w + TOL, `at 1280 it is ${r0(b.director.w)} px (${pct(b.director.w, b.win.w)})`);
      assert(b.col.w >= 480, `at 1280 the player column is ${r0(b.col.w)} px`);
      assert(b.saved.directorWidth?.studio === 605, `the saved width became ${b.saved.directorWidth?.studio}`);
      return `1920: ${r0(a.director.w)}; 1280: ${r0(b.director.w)} (${pct(b.director.w, b.win.w)}), player column ${r0(b.col.w)}`;
    });
    await big.context.close();
    await small.context.close();
  }

  /* ------------------------------------------------------------ the row of panels */
  {
    const { page, context } = await open(theme, NEWCOMER, BIG);
    await check(`${theme} 1920x1080: the four panels under the timeline are whole inside the row (none runs off its edge)`, async () => {
      const m = await M(page);
      assert(m.docks.length === ROW.length, `${m.docks.length} panels in the row`);
      const off = m.docks.filter((d) => d.x < m.row.x - TOL || d.r > m.row.r + TOL).map((d) => `${d.id} (${r0(d.x)} to ${r0(d.r)})`);
      assert(!off.length, `past the row's edges (${r0(m.row.x)} to ${r0(m.row.r)}): ${off.join(", ")}`);
      assert(m.rowScroll.all <= m.rowScroll.shown + TOL, `the row scrolls sideways: ${m.rowScroll.all} px in ${m.rowScroll.shown}`);
      assert(!(await cues(page)).length, "a 'more panels' button shows though every panel is in view");
      return m.docks.map((d) => `${d.id} ${r0(d.w)}`).join(", ");
    });
    await check(`${theme} 1920x1080: the Edit timeline shows all its tracks, audio too, and the picture keeps 30% of the window`, async () => {
      const m = await M(page);
      assert(m.tracks.length >= 3, `${m.tracks.length} tracks in the timeline`);
      const cut = m.tracks.filter((t) => t.seen < t.h - TOL).map((t) => `${t.id} (${r0(t.seen)} of ${r0(t.h)} px)`);
      assert(!cut.length, `out of sight: ${cut.join(", ")}; band ${r0(m.band.h)} px`);
      assert(m.picture.h >= 0.3 * m.win.h - TOL, `the picture is ${r0(m.picture.h)} px (${pct(m.picture.h, m.win.h)})`);
      return `${m.tracks.map((t) => t.id).join(", ")} in a ${r0(m.band.h)} px band; picture ${r0(m.picture.h)} px (${pct(m.picture.h, m.win.h)})`;
    });
    await context.close();
  }
  {
    const { page, context } = await open(theme, NEWCOMER, SMALL);
    await check(`${theme} 1280x800: the row can't hold four panels, and a button at its edge says which are beyond it and brings them in`, async () => {
      const m = await M(page);
      assert(m.rowScroll.all > m.rowScroll.shown + TOL, `the row fits (${m.rowScroll.all} in ${m.rowScroll.shown}): nothing to check here`);
      const c0 = await cues(page);
      const right = c0.find((c) => c.side === "right");
      assert(right, "no button at the row's right edge, though panels are beyond it");
      assert(!c0.some((c) => c.side === "left"), "a button at the left edge with nothing beyond it");
      assert(right.inside && right.onTop, `the button is ${right.inside ? "" : "outside the row "}${right.onTop ? "" : "under something else"}`);
      assert(/panel/i.test(right.title) && right.title.length > 20, `its tooltip: "${right.title}"`);
      const hidden = m.docks.filter((d) => d.x > m.row.r - 48).map((d) => d.id);
      assert(hidden.length, "no panel is beyond the edge");
      const names = { scenes: "Scenes", look: "Look", assets: "Assets", transcript: "Transcript" };
      for (const d of hidden) assert(right.title.includes(names[d]), `the tooltip doesn't name ${names[d]}: "${right.title}"`);
      assert(!isRed(right.bg), `the button is red (${right.bg})`);
      await page.screenshot({ path: join(SHOTS, `${theme}-1280x800-row-more.png`) });
      // Click until the last panel is whole in the row.
      for (let i = 0; i < 4; i++) {
        const btn = page.locator(".dockrow > .rowcue.r > button");
        if (!(await btn.count())) break;
        await btn.click();
        await page.waitForTimeout(700);
      }
      const e = await M(page);
      const last = e.docks[e.docks.length - 1];
      assert(last.r <= e.row.r + TOL && last.x >= e.row.x - TOL, `${last.id} is still not whole in the row (${r0(last.x)} to ${r0(last.r)}; row to ${r0(e.row.r)})`);
      const c1 = await cues(page);
      assert(!c1.some((c) => c.side === "right"), "the right button stays at the row's end");
      const left = c1.find((c) => c.side === "left");
      assert(left && left.inside && left.onTop && /panel/i.test(left.title), "no button at the left edge to come back");
      await page.locator(".dockrow > .rowcue.l > button").click();
      await page.waitForTimeout(700);
      const b = await M(page);
      assert(b.rowScroll.at < e.rowScroll.at - 100, `the left button moved the row from ${r0(e.rowScroll.at)} to ${r0(b.rowScroll.at)}`);
      return `beyond the edge: ${hidden.join(", ")}; tooltip "${right.title}"`;
    });
    await context.close();
  }
  {
    const { page, context } = await open(theme, TIMELINE, SMALL);
    await check(`${theme} 1280x800: the Edit timeline under the player shows its first audio track, and the picture keeps 30% of the window`, async () => {
      const m = await M(page);
      const audio = m.tracks.find((t) => /^a/i.test(t.id));
      assert(audio, `no audio track among ${m.tracks.map((t) => t.id).join(", ")}`);
      assert(audio.seen >= audio.h - TOL, `${audio.id} shows ${r0(audio.seen)} of ${r0(audio.h)} px; band ${r0(m.band.h)} px`);
      assert(m.picture.h >= 0.3 * m.win.h - TOL, `the picture is ${r0(m.picture.h)} px (${pct(m.picture.h, m.win.h)})`);
      await page.screenshot({ path: join(SHOTS, `${theme}-1280x800-timeline.png`) });
      return `band ${r0(m.band.h)} px, picture ${r0(m.picture.h)} px (${pct(m.picture.h, m.win.h)})`;
    });
    await context.close();
  }

  /* ------------------------------------------------------------ the user's own sizes */
  for (const win of [SMALL, BIG]) {
    const at = `${win.width}x${win.height}`;
    // Heights that fit the window with the picture at its least or more (a short window has room for less).
    const h = win === SMALL ? { edit: 224, row: 100 } : { edit: 240, row: 170 };
    const mine = { ...NEWCOMER, directorWidth: { studio: 520, library: 366, machines: 440, socials: 440 }, directorAt: { studio: win.width }, panes: { studio: { ...h, draggedAt: win.height, look: 300 } } };
    const { page, context } = await open(theme, mine, win);
    await check(`${theme} ${at}: sizes dragged on this window are shown exactly as saved (Director 520, timeline ${h.edit}, row ${h.row}, Look 300)`, async () => {
      const m = await M(page);
      const look = m.docks.find((d) => d.id === "look");
      const said = `Director ${r0(m.director.w)}, timeline ${r0(m.band.h)}, row ${r0(m.row.h)}, Look ${r0(look.w)}`;
      assert(near(m.director.w, 520) && near(m.band.h, h.edit) && near(m.row.h, h.row) && near(look.w, 300), said);
      return said;
    });
    await context.close();
  }
}

await browser.close();
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
