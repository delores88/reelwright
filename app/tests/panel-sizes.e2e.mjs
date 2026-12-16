// Headless checks for the panels under the player (0.9.1; the owner, on a 2560x1600 laptop at 150%: "fix that I
// can't size windows to see the full content in them right now on this machine"), in dark and in light, at
// 1707x1066 (that laptop: device scale 1.5), 1366x768 and 960x600 (the least window, tauri.conf.json), with
// his layout: the Edit timeline and eight panels in the row (Scenes, Audio mixer, Look, Scopes, Assets,
// Transcript, Recorder, Publish) beside the Director, a clip of the edit selected so Look and the Mixer show
// their clip tools, and the Recorder on Camera and screen.
// - the row's bar goes up until the picture is at its least, 160 px (0.9.0 stopped it at 30% of the window),
//   and the height is kept after a reload;
// - with the row up there, the Edit timeline's bar still moves (0.9.0's said 0, 0 and 0 and didn't move);
// - each of the eight panels can show all it holds (no part of it scrolled out of sight): maximized from its
//   header it fills the player column, and Esc or Restore puts the layout back as it was. On 1707x1066 and
//   1366x768 every panel must fit whole; on 960x600 a panel taller than the window's whole player column
//   must at least be given all of it (the check says by how much it is taller);
// - every bar says where it is and how far it goes before it is focused;
// - each panel dragged as narrow as the bars between panels take it keeps all its content in view sideways.
// Panels and bars are found by what 0.9.0 already had (data-dock, data-bar), and a panel with no Maximize
// button is given the most the bars can, so the same checks run against 0.9.0 and show what it got wrong.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/panel-sizes.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs;
//   RW_THEMES  the themes to check, comma-separated (default "dark,light").
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "panel-sizes");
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
const TOL = 1;
const near = (a, b) => Math.abs(a - b) <= TOL;
const r0 = (x) => Math.round(x);

/** The picture's least height (shell.css .col > .stage). */
const PICTURE_MIN = 160;
/** The Edit band's least height (Studio.tsx EDIT_MIN) and the row folded to its panels' headers (ui.ts ROW_FOLDED). */
const BAND_MIN = 224;
const ROW_FOLDED = 40;
const ROW = ["scenes", "mixer", "look", "scopes", "assets", "transcript", "recorder", "accounts"];
const NAMES = { scenes: "Scenes", mixer: "Audio mixer", look: "Look", scopes: "Scopes", assets: "Assets", transcript: "Transcript", recorder: "Recorder", accounts: "Publish" };
const WINDOWS = [
  { width: 1707, height: 1066, scale: 1.5, whole: true },
  { width: 1366, height: 768, scale: 1, whole: true },
  { width: 960, height: 600, scale: 1, whole: false },
];
const LAYOUT = { view: "studio", mode: "manual", rowOpened: true, open: { auto: ["director"], manual: ["director", "edit", ...ROW] } };

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function open(theme, win) {
  const context = await browser.newContext({ viewport: { width: win.width, height: win.height }, deviceScaleFactor: win.scale });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.addInitScript((s) => {
    if (localStorage.getItem("reelwright.window.v1")) return;
    localStorage.setItem("reelwright.window.v1", JSON.stringify(s));
    localStorage.setItem("rw.nav.open", "0");
  }, { theme, onboarded: true, ...LAYOUT });
  await page.goto(URL0);
  await settled(page);
  return { page, context, errors };
}
async function settled(page) {
  await page.waitForSelector(".body > .col.grow > .pbar", { timeout: 30000 });
  await page.waitForSelector(".editwrap .edtl, .editwrap .edempty", { timeout: 30000 });
  await page.waitForSelector(".pbar .chn:not(.none)", { timeout: 10000 }).catch(() => {});
  await page.evaluate(async () => {
    const now = () => [".body > .col.grow > :first-child", ".pbar", ".editwrap", ".dockrow"].map((s) => document.querySelector(s)?.getBoundingClientRect().height ?? -1).join();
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
/** What the panels hold in this film: the edit's preview in the player, a clip of it selected, the Recorder on Camera and screen. */
async function fillPanels(page) {
  const preview = page.locator(".edhb button", { hasText: /^\s*Preview\s*$/ }).first();
  if (await preview.isVisible()) await preview.click();
  else {
    await page.locator(".edhb .edmore").first().click();
    await page.locator(".pop button, .pop [role=menuitem]", { hasText: "Preview" }).first().click();
  }
  await page.waitForTimeout(800);
  await page.locator('[data-item="clip-2"]').first().click();
  const cam = page.locator('[data-dock="recorder"] button[role=tab]', { hasText: "Camera and screen" }).first();
  await cam.scrollIntoViewIfNeeded();
  await cam.click();
  await page.waitForTimeout(800);
  const look = await page.locator('.dockrow > [data-dock="look"] .fdock').count();
  assert(look, "Look doesn't show the selected clip's tools");
}
const H = (page) =>
  page.evaluate(() => {
    const h = (s) => document.querySelector(s)?.getBoundingClientRect().height ?? 0;
    const u = document.querySelector(".under");
    return { picture: h(".body > .col.grow > .stage"), band: h(".editwrap"), row: h(".dockrow"), col: h(".body > .col.grow"), over: u ? u.scrollHeight - u.clientHeight : 0 };
  });

/** A failed check doesn't leave a panel maximized for the next ones. */
async function unmax(page) {
  for (let k = 0; k < 3 && (await page.$(".col.maxed")); k++) {
    await page.keyboard.press("Escape");
    await page.waitForTimeout(150);
  }
}

/** Drags a bar by d px with the pointer (kept inside the window) and returns how far the bar moved. */
async function drag(page, name, d) {
  const bar = page.locator(`[data-bar="${name}"]`).first();
  await bar.evaluate((e) => e.scrollIntoView({ block: "nearest", inline: "nearest" }));
  const b = await bar.boundingBox();
  assert(b, `the ${name} bar is not on screen`);
  const across = b.height > b.width;
  const x0 = b.x + b.width / 2;
  const y0 = b.y + b.height / 2;
  const vp = page.viewportSize();
  const room = across ? (d < 0 ? x0 - 2 : vp.width - 2 - x0) : d < 0 ? y0 - 2 : vp.height - 2 - y0;
  d = Math.sign(d) * Math.min(Math.abs(d), room);
  await page.mouse.move(x0, y0);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(x0 + (across ? (d * i) / 10 : 0), y0 + (across ? 0 : (d * i) / 10));
  await page.mouse.up();
  await page.waitForTimeout(60);
  const a = await bar.boundingBox();
  return across ? a.x - b.x : a.y - b.y;
}

/**
 * How much of a panel is in view: its biggest scrolled-out part (an element inside it that scrolls or clips
 * up and down), and whether the panel itself is inside the window and not scrolled away under the player.
 */
const fit = (page, d) =>
  page.evaluate((d) => {
    const dock = document.querySelector(`.dockrow > .dock[data-dock="${d}"]`);
    const r = dock.getBoundingClientRect();
    let worst = null;
    for (const el of [dock, ...dock.querySelectorAll("*")]) {
      if (!el.checkVisibility() || !el.clientHeight) continue;
      if (!/(auto|scroll|hidden)/.test(getComputedStyle(el).overflowY)) continue;
      const over = el.scrollHeight - el.clientHeight;
      if (over > 1 && (!worst || over > worst.over)) worst = { over, content: el.scrollHeight, room: el.clientHeight, what: String(el.className) };
    }
    const under = document.querySelector(".under");
    const col = document.querySelector(".body > .col.grow").getBoundingClientRect();
    return { h: r.height, w: r.width, inWindow: r.top >= -1 && r.bottom <= innerHeight + 1, underOver: under ? under.scrollHeight - under.clientHeight : 0, col: col.height, colW: col.width, worst };
  }, d);
const whole = (f) => !f.worst && f.inWindow && f.underOver <= 1;
const told = (f) => (f.h <= 41 ? "folded to its header" : f.worst ? `${r0(f.worst.room)} px of its ${r0(f.worst.content)} in view (.${f.worst.what.split(" ")[0]})` : !f.inWindow || f.underOver > 1 ? `partly scrolled out of the window (${r0(f.underOver)} px)` : `all in view in ${r0(f.h)} px`);

/** What of a panel is cut off at the side: content past its edges, or a part that scrolls sideways (text that ends in an ellipsis aside). */
const cutSideways = (page, d) =>
  page.evaluate((d) => {
    const dock = document.querySelector(`.dockrow > .dock[data-dock="${d}"]`);
    const box = dock.getBoundingClientRect();
    const cut = [];
    for (const el of [dock, ...dock.querySelectorAll("*")]) {
      if (!el.checkVisibility()) continue;
      const r = el.getBoundingClientRect();
      if (!r.width || !r.height) continue;
      const cs = getComputedStyle(el);
      if (cs.textOverflow === "ellipsis") continue;
      const name = `${el.tagName.toLowerCase()}${typeof el.className === "string" && el.className.trim() ? "." + el.className.trim().split(/\s+/).join(".") : ""}`;
      if (/(auto|scroll|hidden)/.test(cs.overflowX) && el.scrollWidth > el.clientWidth + 1) cut.push(`${name} holds ${el.scrollWidth} px in ${el.clientWidth}`);
      else if (r.right > box.right + 1) cut.push(`${name} runs ${Math.round(r.right - box.right)} px past the edge`);
    }
    return { w: box.width, cut };
  }, d);

for (const theme of THEMES) {
  for (const win of WINDOWS) {
    const at = `${win.width}x${win.height}`;
    const { page, context, errors } = await open(theme, win);
    await fillPanels(page);

    await check(`${theme} ${at}: every bar says where it is and how far it goes before it is focused`, async () => {
      const bars = await page.$$eval('[role="separator"][data-bar]', (els) => els.map((e) => ({ bar: e.dataset.bar, now: +e.getAttribute("aria-valuenow"), lo: +e.getAttribute("aria-valuemin"), hi: +e.getAttribute("aria-valuemax") })));
      const blank = bars.filter((b) => !b.now && !b.lo && !b.hi).map((b) => b.bar);
      assert(bars.length >= 3 + ROW.length, `only ${bars.length} bars`);
      assert(!blank.length, `${blank.length} of ${bars.length} bars say 0, 0 and 0: ${blank.join(", ")}`);
      return `${bars.length} bars, e.g. ${bars.slice(0, 3).map((b) => `${b.bar} ${b.lo}-${b.now}-${b.hi}`).join(", ")}`;
    });

    await check(`${theme} ${at}: the row's bar takes the panels up until the picture is at its least (160 px), and the height is kept after a reload`, async () => {
      const s0 = await H(page);
      await drag(page, "row", -1200);
      const s1 = await H(page);
      await page.screenshot({ path: join(SHOTS, `${theme}-${at}-row-at-most.png`) });
      const said = `row ${r0(s0.row)} -> ${r0(s1.row)} px, picture ${r0(s0.picture)} -> ${r0(s1.picture)} px`;
      assert(s1.picture <= PICTURE_MIN + TOL, `${said}: the bar stopped with the picture still ${r0(s1.picture)} px`);
      await page.reload();
      await settled(page);
      await fillPanels(page);
      const s2 = await H(page);
      assert(near(s2.row, s1.row) && near(s2.picture, s1.picture), `${said}; after a reload row ${r0(s2.row)}, picture ${r0(s2.picture)}`);
      return said;
    });

    await check(`${theme} ${at}: with the row up as far as it goes, the Edit timeline's bar moves 1:1 wherever there is room`, async () => {
      let s0 = await H(page);
      const notes = [];
      if (s0.over > 1) {
        // Too short for the Edit band and the row at their least beside the picture's least (the docks under
        // the player scroll): the row's bar folds the row to its panels' headers, as a user would.
        await drag(page, "row", 400);
        const s = await H(page);
        notes.push(`the docks under the player overflowed by ${r0(s0.over)} px; the row's bar folded the row ${r0(s0.row)} -> ${r0(s.row)} px`);
        s0 = s;
      }
      if (s0.over > 1) {
        // Still too short: the picture, the player bar and the Edit band at their least already overfill the column.
        const d = await drag(page, "edit", 40);
        const said = `${notes.join("; ")}; picture ${r0(s0.picture)}, Edit band ${r0(s0.band)}, row ${r0(s0.row)}, still ${r0(s0.over)} px over`;
        assert(s0.picture <= PICTURE_MIN + TOL && s0.band <= BAND_MIN + TOL && s0.row <= ROW_FOLDED + TOL, `${said}: a panel could still give room`);
        return `${said}: every panel is at its least, so the bar has nowhere to go (moved ${r0(d)})`;
      }
      // With the picture at its least, down first: the band at its least moves down whole, the picture taking
      // the room from the row; then up, the band growing into the picture. Else up first, then down.
      const first = s0.picture <= PICTURE_MIN + TOL ? 40 : -40;
      const m1 = await drag(page, "edit", first);
      const s1 = await H(page);
      const m2 = await drag(page, "edit", -first);
      const s2 = await H(page);
      const said = `${notes.length ? notes.join("; ") + "; " : ""}${first > 0 ? "down" : "up"} 40: moved ${r0(m1)} (band ${r0(s0.band)} -> ${r0(s1.band)}, row ${r0(s0.row)} -> ${r0(s1.row)}, picture ${r0(s0.picture)} -> ${r0(s1.picture)}); then ${first > 0 ? "up" : "down"} 40: moved ${r0(m2)} (band ${r0(s2.band)}, row ${r0(s2.row)}, picture ${r0(s2.picture)})`;
      assert(near(m1, first) && near(s1.picture - s0.picture, first), said);
      assert(near(m2, -first) && near(s2.picture, s0.picture), said);
      if (first > 0) assert(near(s0.band + s0.row - s1.band - s1.row, 40) && near(s2.band - s1.band, 40), said);
      else assert(near(s1.band - s0.band, 40) && near(s2.band, s0.band), said);
      return said;
    });

    for (const [i, d] of ROW.entries()) {
      await check(`${theme} ${at}: all of ${NAMES[d]} can be on screen`, async () => {
        const before = await H(page);
        const inRow = await fit(page, d);
        inRow.row = before.row;
        const max = page.locator(`.dockrow > .dock[data-dock="${d}"] > .dh .dmax`);
        if (!(await max.count())) {
          // 0.9.0: no Maximize; the row is already as tall as its bar takes it.
          assert(whole(inRow), `in the row (${r0(inRow.row)} px, as high as its bar takes it): ${told(inRow)}, and there is no Maximize`);
          return `in the row: ${told(inRow)}`;
        }
        await max.scrollIntoViewIfNeeded();
        await max.click();
        await page.waitForTimeout(300);
        const f = await fit(page, d);
        try {
          if (d === "mixer" || d === "accounts") await page.screenshot({ path: join(SHOTS, `${theme}-${at}-${d}-maximized.png`) });
          const said = `in the row (${r0(inRow.row)} px) ${told(inRow)}; maximized ${told(f)} (${r0(f.w)}x${r0(f.h)}, the player column ${r0(f.colW)}x${r0(f.col)})`;
          // Maximized it has the whole player column.
          assert(near(f.h, f.col) && near(f.w, f.colW), `${said}: it doesn't fill the column`);
          let note = said;
          if (!whole(f)) {
            assert(!win.whole, said);
            note = `${said}: ${r0(f.worst.over)} px taller than this window's whole player column`;
          }
          // Restore (the button for every other panel, Esc for the rest) puts the layout back as it was.
          if (i % 2) await page.locator(`.dockrow > .dock[data-dock="${d}"] > .dh .dmax`).click();
          else await page.keyboard.press("Escape");
          await page.waitForTimeout(200);
          const after = await H(page);
          const back = !(await page.$(".col.maxed")) && near(after.picture, before.picture) && near(after.row, before.row) && near(after.band, before.band);
          assert(back, `${note}; after ${i % 2 ? "Restore" : "Esc"}: picture ${r0(after.picture)} (was ${r0(before.picture)}), row ${r0(after.row)} (was ${r0(before.row)}), band ${r0(after.band)} (was ${r0(before.band)})`);
          return `${note}; ${i % 2 ? "Restore" : "Esc"} put it back`;
        } finally {
          await unmax(page);
        }
      });
    }

    if (win.width === 1707) {
      await check(`${theme} ${at}: a panel opened from the Panels menu while another is maximized is on screen`, async () => {
        await page.locator('.dockrow > .dock[data-dock="look"] > .dh .dmax').click();
        await page.waitForSelector(".col.maxed", { timeout: 2000 });
        await page.locator('button[data-menu="Panels"]').click();
        await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Jobs" }).first().click();
        await page.waitForTimeout(300);
        const jobs = page.locator('.dockrow > .dock[data-dock="jobs"]');
        const shown = (await jobs.count()) && (await jobs.isVisible());
        const maxed = !!(await page.$(".col.maxed"));
        await unmax(page);
        await page.locator('.dockrow > .dock[data-dock="jobs"] > .dh button[aria-label^="Close"]').click();
        await page.waitForTimeout(200);
        assert(shown && !maxed, `after Panels > Jobs: Jobs ${shown ? "shown" : "not shown"}, Look ${maxed ? "still maximized" : "restored"}`);
        return "Look restored, Jobs shown";
      });
      await check(`${theme} ${at}: the Edit timeline maximized fills the player column with all its tracks, and Esc puts it back`, async () => {
        const before = await H(page);
        await page.locator(".editband > .dock > .dh .dmax").click();
        await page.waitForSelector(".col.maxed", { timeout: 2000 });
        const f = await page.evaluate(() => {
          const dock = document.querySelector(".editband > .dock");
          const col = document.querySelector(".body > .col.grow").getBoundingClientRect();
          const hidden = [...dock.querySelectorAll("*")].filter((el) => el.checkVisibility() && el.clientHeight && /(auto|scroll)/.test(getComputedStyle(el).overflowY) && el.scrollHeight > el.clientHeight + 1);
          return { h: dock.getBoundingClientRect().height, col: col.height, picture: document.querySelector(".body > .col.grow > .stage").checkVisibility(), hidden: hidden.map((el) => `${el.className} ${el.scrollHeight}/${el.clientHeight}`) };
        });
        await page.screenshot({ path: join(SHOTS, `${theme}-${at}-edit-maximized.png`) });
        await page.keyboard.press("Escape");
        await page.waitForTimeout(200);
        const left = !!(await page.$(".col.maxed"));
        await unmax(page);
        const after = await H(page);
        const said = `Edit timeline ${r0(f.h)} px in a ${r0(f.col)} px column, picture ${f.picture ? "shown" : "stepped aside"}${f.hidden.length ? `; scrolled out: ${f.hidden.join(", ")}` : ""}`;
        assert(near(f.h, f.col) && !f.picture && !f.hidden.length, said);
        assert(!left && near(after.band, before.band) && near(after.picture, before.picture), `${said}; after Esc ${left ? "still maximized" : `band ${r0(after.band)} (was ${r0(before.band)})`}`);
        return said;
      });
      // Each panel as narrow as the bars between panels take it: the bar after it dragged far left (for the
      // last, the bar before it dragged far right).
      for (const [i, d] of ROW.entries()) {
        await check(`${theme} ${at}: ${NAMES[d]} dragged as narrow as it goes keeps all its content in view sideways`, async () => {
          const w0 = (await cutSideways(page, d)).w;
          const last = i === ROW.length - 1;
          const bar = last ? `dock:${d}` : `dock:${ROW[i + 1]}`;
          // Dragged again until it stops narrowing (one drag stays inside the window).
          for (let k = 0, w = w0; k < 4; k++) {
            await drag(page, bar, last ? 900 : -900);
            await page.waitForTimeout(150);
            const now = (await cutSideways(page, d)).w;
            if (Math.abs(now - w) < 0.5) break;
            w = now;
          }
          const c = await cutSideways(page, d);
          await page.locator(`.dockrow > .dock[data-dock="${d}"]`).screenshot({ path: join(SHOTS, `${theme}-${d}-narrowest.png`) });
          await page.locator(`[data-bar="${bar}"]`).dblclick();
          // 0.9.2: in a row this full the panels nobody dragged are already at their least widths (shell.css .dock.fit), so there is nothing left for the bar to take.
          const least = await page.evaluate((d) => parseFloat(getComputedStyle(document.querySelector(`.dockrow > .dock[data-dock="${d}"]`)).minWidth) || 0, d);
          assert(c.w < w0 - 0.5 || c.w <= 260 || c.w <= least + 0.5, `${NAMES[d]} is ${r0(c.w)} px wide, was ${r0(w0)}: the bar didn't narrow it`);
          assert(!c.cut.length, `at ${r0(c.w)} px: ${c.cut.slice(0, 4).join("; ")}`);
          return `${r0(w0)} -> ${r0(c.w)} px, nothing cut`;
        });
      }
    }
    if (errors.length) await check(`${theme} ${at}: ran without page errors`, async () => assert(false, errors.join(" | ")));
    await context.close();
  }
}

// A tall window: the row and the Edit band have no greatest height of their own now (0.9.0 stopped them at
// 460 and 720 px), so their bars take them up until the picture is at its least.
for (const theme of THEMES) {
  const { page, context } = await open(theme, { width: 2560, height: 1440, scale: 1 });
  await check(`${theme} 2560x1440: the row's bar and the Edit timeline's bar go until the picture is at its least`, async () => {
    await drag(page, "row", -1600);
    const s1 = await H(page);
    assert(s1.picture <= PICTURE_MIN + TOL, `the row stopped at ${r0(s1.row)} px with the picture ${r0(s1.picture)} px`);
    await page.locator('[data-bar="row"]').dblclick();
    await page.waitForTimeout(200);
    await drag(page, "edit", -1600);
    const s2 = await H(page);
    assert(s2.picture <= PICTURE_MIN + TOL, `the Edit band stopped at ${r0(s2.band)} px with the picture ${r0(s2.picture)} px`);
    return `row up to ${r0(s1.row)} px; Edit band up to ${r0(s2.band)} px`;
  });
  await context.close();
}

await browser.close();
console.log(`\n${results.length - failed} of ${results.length} passed`);
process.exit(failed ? 1 : 0);
