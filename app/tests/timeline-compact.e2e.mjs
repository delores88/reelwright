// Headless checks for the Edit timeline in a short band (0.9.2; a newcomer on the installed 0.9.1: "audio
// tracks are hidden"): the band under the player is 224 px until it is dragged, and at full size its toolbar,
// ruler and selection line left room for one video track and a bit, so the audio tracks were under the fold.
// The timeline gets compact there instead of taking room from the picture. In dark and in light, in real
// pixels on the preview (its edit has two video and two audio tracks: V2, V1, A1, A2):
// - never dragged, with the row of panels open under it, at 1920x1080 and at 1280x800: both video tracks and
//   the first audio track are whole in view and the top of the second audio track shows; the picture and the
//   band have the heights they had (the band 224 px, the picture 40% of a 1920x1080 window or more);
// - at 1920x1080 with the row folded to its panels' names, all four tracks are whole in view;
// - compact, the toolbar is one row of 28 px and the ruler 22 px; ripple delete, add a dissolve and add a
//   marker are in a More tools button with a tooltip that names them, reached and used with the keyboard,
//   its menu in plain words with no row cut off; every toolbar button is 24 px or more each way; nothing is red;
//   the marker names on the ruler and its time labels don't lie over each other (compact or not);
// - a tall band is as it was: toolbar and ruler 36 px, video tracks 56 px and audio tracks 44 px, the three
//   tools in the toolbar and no More tools button; a band height the user saved is shown exactly as saved;
// - with more tracks than a short band holds (two video tracks added), a newly opened timeline starts with the
//   line between video and audio in view: the first audio track whole and the top of the next one.
// Dragging, trimming, snapping, the playhead and the waveform at the compact height are the other suites'
// (edit, waveform, oneplayhead, keys at their own windows) and the compact drag check at the end here.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/timeline-compact.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs;
//   RW_THEMES  the themes to check, comma-separated (default "dark,light").
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "timeline-compact");
const THEMES = (process.env.RW_THEMES ?? "dark,light").split(",").map((t) => t.trim()).filter(Boolean);
mkdirSync(SHOTS, { recursive: true });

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
/** The Edit timeline and four panels in the row under it, beside the Director: what a newcomer had open. */
const NEWCOMER = { view: "studio", mode: "auto", rowOpened: true, open: { auto: ["director", "projects", "details", "edit", ...ROW], manual: ["director"] } };
/** The band's least height, which it has until it is dragged while the row is open (Studio.tsx EDIT_MIN). */
const BAND_MIN = 224;
/** How much of the second audio track counts as its top showing. */
const TOP = 8;

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function open(theme, state, viewport) {
  const context = await browser.newContext({ viewport });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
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
/** The timeline is there and nothing has changed size or scrolled for half a second. */
async function settled(page) {
  await page.waitForSelector(".body > .col.grow > .pbar", { timeout: 30000 });
  await page.waitForSelector(".editwrap .edtl [data-track]", { timeout: 30000 });
  await page.evaluate(async () => {
    const now = () =>
      [".body > .col.grow > :first-child", ".editwrap", ".dockrow", ".editwrap .edbar", ".editwrap .edscroll", ".editwrap .edcontent"]
        .map((s) => {
          const e = document.querySelector(s);
          const r = e?.getBoundingClientRect();
          return r ? `${r.width}x${r.height}@${e.scrollTop}` : "-";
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
/** Where everything is, in px. A track's `seen` is how much of its lane is inside the timeline's view, under the ruler. */
const M = (page) =>
  page.evaluate(() => {
    const h = (s) => document.querySelector(s)?.getBoundingClientRect().height ?? 0;
    const scroller = document.querySelector(".editwrap .edscroll");
    const sr = scroller.getBoundingClientRect();
    const ruler = scroller.querySelector(".edrrow").getBoundingClientRect();
    const bar = document.querySelector(".editwrap .edbar");
    const shown = (e) => !!e && e.getClientRects().length > 0;
    return {
      win: innerHeight,
      picture: h(".body > .col.grow > .stage"),
      band: h(".editwrap"),
      row: h(".dockrow"),
      bar: h(".editwrap .edbar"),
      ruler: ruler.height,
      line: h(".editwrap .edins"),
      scrollTop: scroller.scrollTop,
      fits: scroller.scrollHeight <= scroller.clientHeight + 1,
      tracks: [...scroller.querySelectorAll("[data-track]")].map((t) => {
        const r = t.getBoundingClientRect();
        const top = Math.max(r.top, ruler.bottom);
        const bottom = Math.min(r.bottom, sr.top + scroller.clientHeight);
        return { id: t.dataset.track, h: r.height, seen: Math.max(0, bottom - top) };
      }),
      buttons: [...bar.querySelectorAll("button")].filter(shown).map((b) => {
        const r = b.getBoundingClientRect();
        return { label: b.getAttribute("aria-label") ?? "", title: b.getAttribute("data-tip") ?? b.getAttribute("title") ?? "", w: r.width, h: r.height, top: r.top, inBar: r.top >= bar.getBoundingClientRect().top - 0.5 && r.bottom <= bar.getBoundingClientRect().bottom + 0.5 };
      }),
      saved: JSON.parse(localStorage.getItem("reelwright.window.v1") ?? "{}"),
    };
  });
const inView = (m) => m.tracks.map((t) => `${t.id} ${r0(t.seen)}/${r0(t.h)}`).join(", ");
const whole = (t) => t.seen >= t.h - TOL;
const kinds = (m) => ({ video: m.tracks.filter((t) => t.id.startsWith("V")), audio: m.tracks.filter((t) => t.id.startsWith("A")) });
const more = (page) => page.locator('.editwrap .edbar button[aria-label^="More tools"]');
/** Marker names on the ruler that lie over its time labels (each "name over label"): both must be readable. */
const clashes = (page) =>
  page.evaluate(() => {
    const boxes = (s) => [...document.querySelectorAll(s)].filter((e) => e.getClientRects().length).map((e) => ({ t: e.textContent.trim(), r: e.getBoundingClientRect() }));
    const names = boxes(".editwrap .edmk em");
    const labels = boxes(".editwrap .edtick b");
    const over = (a, b) => Math.min(a.right, b.right) - Math.max(a.left, b.left) > 0.5 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 0.5;
    return { names: names.length, labels: labels.length, hits: names.flatMap((n) => labels.filter((l) => over(n.r, l.r)).map((l) => `"${n.t}" over ${l.t}`)) };
  });
/** Menu rows whose words are cut off (shown with an ellipsis): every row must read whole. */
const cutRows = (page) =>
  page.locator(".pop .ml-l").evaluateAll((ls) => ls.filter((l) => l.scrollWidth > l.clientWidth + 0.5).map((l) => `"${l.textContent.trim()}" ${l.scrollWidth}/${l.clientWidth} px`));
const isRed = (rgb) => {
  const m = /rgba?\((\d+),\s*(\d+),\s*(\d+)/.exec(rgb);
  return !!m && +m[1] > 150 && +m[1] > 1.8 * +m[2] && +m[1] > 1.8 * +m[3];
};

for (const theme of THEMES) {
  /* ------------------------------------------------------------ the audio tracks show in a short band */
  for (const win of [BIG, SMALL]) {
    const at = `${win.width}x${win.height}`;
    const { page, context, errors } = await open(theme, NEWCOMER, win);
    await check(`${theme} ${at}: with the row open, both video tracks and the first audio track are whole in view and the top of the second audio track shows`, async () => {
      const m = await M(page);
      const { video, audio } = kinds(m);
      assert(video.length === 2 && audio.length === 2, `the preview's edit has ${video.length} video and ${audio.length} audio tracks, not 2 and 2`);
      const said = `band ${r0(m.band)} px, row ${r0(m.row)}; in view: ${inView(m)}`;
      assert(near(m.band, BAND_MIN), `${said}: the band is not at its least height, so this window doesn't check a short band`);
      assert(video.every(whole), `${said}: a video track is cut off`);
      assert(whole(audio[0]), `${said}: the first audio track is not whole in view`);
      assert(audio[1].seen >= TOP, `${said}: under ${TOP} px of the second audio track shows`);
      assert(!errors.length, `page errors: ${errors.join("; ")}`);
      return said;
    });
    await check(`${theme} ${at}: the picture and the band keep their heights (the timeline gets compact, the picture no smaller)`, async () => {
      const m = await M(page);
      const said = `picture ${r0(m.picture)} px (${pct(m.picture, m.win)}), band ${r0(m.band)}, row ${r0(m.row)}`;
      // What 0.9.1 and fix/092-layout-room give these windows: the band at its least and the row at its least (150).
      assert(near(m.band, BAND_MIN) && near(m.row, 150), `${said}: the band or the row changed height`);
      if (win === BIG) assert(m.picture >= 0.4 * m.win - TOL, `${said}: the picture is under 40% of the window`);
      return said;
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-${at}-row-open.png`) });
    await context.close();
  }
  {
    // The row dragged down to its panels' names (40 px, tokens.css --dock-head) on this window.
    const { page, context, errors } = await open(theme, { ...NEWCOMER, panes: { studio: { row: 40, draggedAt: BIG.height } } }, BIG);
    await check(`${theme} 1920x1080: with the row folded to its panels' names, all four tracks are whole in view`, async () => {
      const m = await M(page);
      const said = `band ${r0(m.band)} px, row ${r0(m.row)}, picture ${r0(m.picture)} (${pct(m.picture, m.win)}); in view: ${inView(m)}`;
      assert(near(m.row, 40), `${said}: the row is not folded`);
      assert(m.tracks.length === 4 && m.tracks.every(whole), `${said}: a track is cut off`);
      assert(m.picture >= 0.44 * m.win, `${said}: the picture is under 45% of the window`);
      assert(!errors.length, `page errors: ${errors.join("; ")}`);
      return said;
    });
    await check(`${theme} 1920x1080 with the row folded: in the compact ruler the marker names and the time labels don't lie over each other`, async () => {
      const c = await clashes(page);
      // The names show when the zoom gives a marker room for them (Edit.tsx, pps * 4 > 60): this window's fit does.
      assert(c.names > 0 && c.labels > 0, `${c.names} marker names and ${c.labels} time labels on the ruler`);
      assert(!c.hits.length, c.hits.join("; "));
      return `${c.names} marker names, ${c.labels} time labels, none over another`;
    });
    await page.screenshot({ path: join(SHOTS, `${theme}-1920x1080-row-folded.png`) });
    await context.close();
  }

  /* ------------------------------------------------------------ the compact toolbar and ruler */
  {
    const { page, context, errors } = await open(theme, NEWCOMER, SMALL);
    await check(`${theme} 1280x800: in a short band the toolbar is one row of 28 px and the ruler 22 px, and every toolbar button is 24 px or more each way`, async () => {
      const m = await M(page);
      const said = `toolbar ${r0(m.bar)} px, ruler ${r0(m.ruler)}, selection line ${r0(m.line)}`;
      assert(m.bar <= 28 + TOL && m.ruler <= 22 + TOL && m.line <= 28 + TOL, said);
      assert(m.buttons.length >= 12, `${m.buttons.length} buttons in the toolbar`);
      const out = m.buttons.filter((b) => !b.inBar).map((b) => b.label);
      assert(!out.length, `outside the toolbar's one row: ${out.join("; ")}`);
      const small = m.buttons.filter((b) => b.w < 24 - 0.5 || b.h < 24 - 0.5).map((b) => `${b.label.slice(0, 30)} ${r0(b.w)}x${r0(b.h)}`);
      assert(!small.length, `under 24 px: ${small.join("; ")}`);
      const bare = m.buttons.filter((b) => !b.label || !b.title).length;
      assert(!bare, `${bare} toolbar buttons have no name or no tooltip`);
      return `${said}; ${m.buttons.length} buttons`;
    });
    await check(`${theme} 1280x800: ripple delete, add a dissolve and add a marker are in More tools, which the keyboard opens and uses`, async () => {
      const btn = more(page);
      assert((await btn.count()) === 1, `${await btn.count()} More tools buttons in the toolbar`);
      const tip = (await btn.getAttribute("data-tip")) ?? (await btn.getAttribute("title")) ?? "";
      for (const w of ["ripple delete", "dissolve", "marker"]) assert(tip.toLowerCase().includes(w), `its tooltip doesn't say "${w}": "${tip}"`);
      for (const gone of ["Ripple delete", "Add a dissolve", "Add a marker"]) assert((await page.locator(`.editwrap .edbar button[aria-label^="${gone}"]`).count()) === 0, `"${gone}" is in the toolbar and in More tools`);
      const look = await btn.evaluate((b) => [getComputedStyle(b).color, getComputedStyle(b).backgroundColor]);
      assert(!look.some(isRed), `the button is red (${look.join(", ")})`);
      // By keyboard alone: focus it, Enter, and the menu's items are there with plain words.
      await btn.focus();
      assert(await btn.evaluate((b) => document.activeElement === b), "the button can't take the keyboard's focus");
      await page.keyboard.press("Enter");
      await page.waitForSelector('[role="menuitem"]', { timeout: 3000 });
      const items = await page.locator('[role="menuitem"]').allInnerTexts();
      const words = items.map((t) => t.replace(/\s+/g, " ").trim());
      for (const w of ["Ripple delete", "Add a dissolve", "Add a marker"]) assert(words.some((t) => t.startsWith(w)), `no "${w}" in the menu: ${words.join(" | ")}`);
      const cut = await cutRows(page);
      assert(!cut.length, `cut off in the menu: ${cut.join("; ")}`);
      await page.screenshot({ path: join(SHOTS, `${theme}-1280x800-more-tools.png`) });
      // Down to "Add a marker" and Enter: the edit gets a marker.
      const before = await page.locator(".editwrap .edmk").count();
      // The arrow keys go over the rows that can be used (Ripple delete can't with nothing selected), from the top.
      const usable = await page.locator('[role="menuitem"]').evaluateAll((rows) => rows.filter((r) => r.getAttribute("aria-disabled") !== "true" && !r.disabled).map((r) => r.textContent.replace(/\s+/g, " ").trim()));
      const down = usable.findIndex((t) => t.startsWith("Add a marker")) + 1;
      assert(down > 0, `"Add a marker" can't be used: ${usable.join(" | ")}`);
      for (let i = 0; i < down; i++) await page.keyboard.press("ArrowDown");
      await page.keyboard.press("Enter");
      await page.waitForFunction((n) => document.querySelectorAll(".editwrap .edmk").length === n + 1, before, { timeout: 3000 }).catch(() => {});
      const after = await page.locator(".editwrap .edmk").count();
      assert(after === before + 1, `"Add a marker" from the menu by keyboard: ${before} markers before, ${after} after`);
      assert(!errors.length, `page errors: ${errors.join("; ")}`);
      return `tooltip "${tip}"; menu: ${words.join(" | ")}; markers ${before} -> ${after}`;
    });
    await context.close();
  }

  /* ------------------------------------------------------------ a tall band, and a saved height */
  {
    const saved = { edit: 420, draggedAt: BIG.height };
    const { page, context, errors } = await open(theme, { ...NEWCOMER, panes: { studio: saved } }, BIG);
    await check(`${theme} 1920x1080: a band the user dragged to 420 px is 420 px and looks as before (36 px toolbar and ruler, 56 and 44 px tracks, no More tools)`, async () => {
      const m = await M(page);
      const { video, audio } = kinds(m);
      const said = `band ${r0(m.band)} px, toolbar ${r0(m.bar)}, ruler ${r0(m.ruler)}, selection line ${r0(m.line)}; tracks ${inView(m)}`;
      assert(near(m.band, 420), `${said}: not the height that was saved`);
      assert(m.saved.panes?.studio?.edit === 420, `the saved height is now ${m.saved.panes?.studio?.edit}`);
      assert(near(m.bar, 36) && near(m.ruler, 36) && near(m.line, 40), said);
      // A lane is its track's row; the first audio row has a 3 px line over it.
      assert(video.every((t) => near(t.h, 56)) && near(audio[0].h, 41) && near(audio[1].h, 44), said);
      assert((await more(page).count()) === 0, "a More tools button in a tall band");
      const c = await clashes(page);
      assert(c.names > 0 && !c.hits.length, `marker names over time labels: ${c.names} names; ${c.hits.join("; ")}`);
      for (const here of ["Ripple delete", "Add a dissolve", "Add a marker"]) assert((await page.locator(`.editwrap .edbar button[aria-label^="${here}"]`).count()) === 1, `"${here}" is not in the toolbar`);
      assert(!errors.length, `page errors: ${errors.join("; ")}`);
      return said;
    });
    await context.close();
  }
  {
    // Dragged short, to 260 px: the user's height is kept to the pixel, and the timeline in it is compact.
    const { page, context } = await open(theme, { ...NEWCOMER, panes: { studio: { edit: 260, draggedAt: BIG.height } } }, BIG);
    await check(`${theme} 1920x1080: a band the user dragged to 260 px stays 260 px, and all four tracks are whole in it`, async () => {
      const m = await M(page);
      const said = `band ${r0(m.band)} px; in view: ${inView(m)}`;
      assert(near(m.band, 260) && m.saved.panes?.studio?.edit === 260, `${said}; saved ${m.saved.panes?.studio?.edit}`);
      assert(m.tracks.every(whole), `${said}: a track is cut off`);
      return said;
    });
    await context.close();
  }

  /* ------------------------------------------------------------ more tracks than the band holds */
  {
    const { page, context, errors } = await open(theme, NEWCOMER, SMALL);
    await check(`${theme} 1280x800: with four video tracks, a newly opened timeline starts with the first audio track whole in view and the top of the second`, async () => {
      for (let i = 0; i < 2; i++) {
        const n = await page.locator(".editwrap [data-track]").count();
        await page.locator(".editwrap .edadd button", { hasText: "Video track" }).click();
        await page.waitForFunction((k) => document.querySelectorAll(".editwrap [data-track]").length === k + 1, n, { timeout: 5000 });
      }
      // Fold the panel and open it again: its timeline is made anew, as when the film is opened.
      await page.locator(".editband .dock > .dh").dblclick({ position: { x: 40, y: 12 } });
      await page.waitForSelector(".editband .dock.folded", { timeout: 3000 });
      await page.locator(".editband .dock.folded").click();
      await settled(page);
      const m = await M(page);
      const { video, audio } = kinds(m);
      const said = `band ${r0(m.band)} px, scrolled ${r0(m.scrollTop)} px; in view: ${inView(m)}`;
      assert(video.length === 4 && audio.length === 2, `${video.length} video and ${audio.length} audio tracks`);
      assert(!m.fits, `${said}: every track fits, so there is nothing to check`);
      assert(whole(audio[0]), `${said}: the first audio track is not whole in view`);
      assert(audio[1].seen >= TOP, `${said}: under ${TOP} px of the second audio track shows`);
      assert(whole(video[video.length - 1]), `${said}: the video track over the audio is cut off, so the line between them has nothing over it`);
      assert(!errors.length, `page errors: ${errors.join("; ")}`);
      await page.screenshot({ path: join(SHOTS, `${theme}-1280x800-four-video.png`) });
      return said;
    });
    await check(`${theme} 1280x800: compact, a clip still drags along its track and the playhead goes where the ruler is clicked`, async () => {
      const sc = await page.locator(".editwrap .edscroll").boundingBox();
      const ruler = await page.locator(".editwrap .edruler").boundingBox();
      const head = await page.locator(".editwrap .edcorner").boundingBox();
      const x = head.x + head.width + 0.4 * (sc.width - head.width);
      await page.mouse.click(x, ruler.y + ruler.height / 2);
      await page.waitForTimeout(200);
      const ph = await page.locator(".editwrap .edph").boundingBox();
      assert(Math.abs(ph.x + ph.width / 2 - x) <= 3, `the ruler clicked at x ${r0(x)}: the playhead is at ${r0(ph.x)}`);
      // The playhead's line starts at the ruler's foot (the tracks' top), not under or over it.
      const line = await page.evaluate(() => {
        const top = (s) => document.querySelector(s).getBoundingClientRect().top;
        return { from: top(".editwrap .edph") - top(".editwrap .edcontent"), ruler: document.querySelector(".editwrap .edrrow").offsetHeight, first: top(".editwrap .edrow") - top(".editwrap .edcontent") };
      });
      assert(near(line.from, line.ruler) && near(line.first, line.ruler), `the playhead's line starts ${r0(line.from)} px down and the first track ${r0(line.first)}; the ruler is ${line.ruler} px`);
      // The last clip on A1 dragged left by 60 px: it moves (snapping may add a few px), and stays on A1.
      const clip = page.locator('.editwrap [data-track="A1"] .edit').last();
      const id = await clip.getAttribute("data-item");
      const a = await clip.boundingBox();
      await page.mouse.move(a.x + a.width / 2, a.y + a.height / 2);
      await page.mouse.down();
      for (let i = 1; i <= 8; i++) await page.mouse.move(a.x + a.width / 2 + 10 * i, a.y + a.height / 2);
      await page.mouse.up();
      await page.waitForTimeout(300);
      const moved = page.locator(`.editwrap [data-track="A1"] .edit[data-item="${id}"]`);
      assert((await moved.count()) === 1, `after the drag ${id} is not on A1`);
      const b = await moved.boundingBox();
      assert(b.x > a.x + 40, `dragged 80 px to the right from ${r0(a.x)}: now at ${r0(b.x)}`);
      assert(!errors.length, `page errors: ${errors.join("; ")}`);
      return `playhead at ${r0(ph.x)} for a click at ${r0(x)}; ${id} moved ${r0(b.x - a.x)} px along A1`;
    });
    await context.close();
  }
}

await browser.close();
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
