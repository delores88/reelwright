// Headless checks that the Edit timeline's view follows the edit when it changes, driven through the
// browser preview in the light and the dark theme. The film's chat (the preview's mock of it) writes
// a 120-clip, 79 s edit, which the dock shows zoomed in, and then a 2-clip, 4 s one:
//   - the long edit's end on screen and its playhead parked there (End): within 1 s of the chat's
//     short edit, both its clips are on screen and the dock's clock is back at its end (4 s). Undo
//     brings the long edit back, wide again, with the view where it was; scrolled to its end again,
//     Redo gives the short edit and its clips again;
//   - the long edit's preview playing in the player, past 7 s, when the chat writes the short edit:
//     both clips are on screen within 1 s and still are while the old preview plays on past the
//     end (it isn't stopped); the dock's clock stops at 4 s instead of following it;
//   - a marker the chat leaves at 70 s, past the 4 s edit: the view still runs to it, so scrolling
//     reaches it, and the clips are on screen within 1 s;
//   - a view still on the edit stays: scrolled to about 10 s of the long edit, the chat writes a
//     60 s edit and the view doesn't move.
// Before the fix the playhead's line past the end kept the scroll area as wide as the long edit,
// and while a preview played the view followed the playhead out past the clips: the lanes looked
// empty (0.8.0's real test, run 3, step 25).
// Screenshots of each state go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/scroll.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const CLIP = join(here, "fixtures", "preview-clip.mp4");
mkdirSync(SHOTS, { recursive: true });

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

/** The studio in `theme` with the Director and the Edit timeline open, the preview's edit loaded. */
async function open(theme) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview's engine plays every render as /preview-clip.mp4, which app/public doesn't carry
  // (it's git-ignored): serve the 12 s test clip in its place, as tests/edit.e2e.mjs does.
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.goto(URL0);
  await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}

/** An edit like the preview's own, its first video track holding `n` back-to-back clips over `total` s,
    and only the `markers` given. */
async function edit(page, n, total, markers = []) {
  return page.evaluate(([n, total, markers]) => {
    const tl = window.__rwPreview.timeline();
    const clip = tl.tracks.flatMap((t) => t.items).find((i) => i.kind === "clip");
    tl.markers = markers;
    for (const t of tl.tracks) t.items = [];
    const v = tl.tracks.find((t) => t.kind === "video");
    for (let k = 0; k < n; k++) v.items.push({ ...structuredClone(clip), id: `c${n}-${k}`, at: (k * total) / n, in: 0, out: total / n, speed: 1 });
    return tl;
  }, [n, total, markers]);
}
/** The chat writes `tl` to the file; resolves once the dock's head counts `n` items. */
async function chatWrites(page, tl, n) {
  await page.evaluate((tl) => window.__rwPreview.chatWritesTimeline(tl), tl);
  await counts(page, n);
}
/** Waits until the dock's head counts `n` items (it reads "Edit timeline120 items · …"). */
const counts = (page, n) =>
  page.waitForFunction((n) => new RegExp(`(^|\\D)${n} items`).test(document.querySelector('[data-dock="edit"] .dh')?.textContent ?? ""), n, { timeout: 5000 });
/** The Edit dock's clock (its playhead) in seconds, read off its HH:MM:SS:FF at the edit's frame rate. */
const clock = (page) =>
  page.evaluate(() => {
    const text = document.querySelector(".edcorner .num")?.textContent?.trim() ?? "";
    const fps = window.__rwPreview.timeline()?.fps ?? 30;
    const [h, m, s, f] = text.split(":").map(Number);
    return { text, t: h * 3600 + m * 60 + s + f / fps };
  });
/** Waits up to `ms` until the dock's clock is at or before `end` s. */
async function clockWithin(page, end, ms, what) {
  try {
    await page.waitForFunction(
      (end) => {
        const [h, m, s, f] = (document.querySelector(".edcorner .num")?.textContent?.trim() ?? "").split(":").map(Number);
        return h * 3600 + m * 60 + s + f / (window.__rwPreview.timeline()?.fps ?? 30) <= end + 1e-6;
      },
      end,
      { timeout: ms },
    );
  } catch {
    throw new Error(`${what}: after ${ms} ms the Edit dock's clock reads ${(await clock(page)).text}, past the ${end} s edit's end`);
  }
}
/** Where the view is, and which items are drawn and actually on screen (in the lanes, right of the track heads). */
const view = (page) =>
  page.evaluate(() => {
    const s = document.querySelector(".edscroll");
    const r = s.getBoundingClientRect();
    const left = r.left + 128, right = r.left + s.clientWidth;
    const drawn = [...document.querySelectorAll("[data-item]")];
    const seen = drawn.filter((e) => {
      const b = e.getBoundingClientRect();
      return b.width > 0 && b.right > left + 4 && b.left < right - 4;
    });
    return { scrollLeft: Math.round(s.scrollLeft), scrollWidth: s.scrollWidth, clientWidth: s.clientWidth, drawn: drawn.length, seen: seen.map((e) => e.dataset.item).sort() };
  });
/** Waits up to `ms` until every one of `ids` is on screen. */
async function onScreen(page, ids, ms, what) {
  try {
    await page.waitForFunction(
      (ids) => {
        const s = document.querySelector(".edscroll");
        const r = s.getBoundingClientRect();
        const left = r.left + 128, right = r.left + s.clientWidth;
        return ids.every((id) => {
          const b = document.querySelector(`[data-item="${id}"]`)?.getBoundingClientRect();
          return !!b && b.width > 0 && b.right > left + 4 && b.left < right - 4;
        });
      },
      ids,
      { timeout: ms },
    );
  } catch {
    throw new Error(`${what}: after ${ms} ms not all of ${ids.join(", ")} are on screen: ${JSON.stringify(await view(page))}`);
  }
}
/** Zooms in `times` steps with = in the Edit dock, as a person does. */
async function zoomIn(page, times) {
  await page.locator(".edtl").focus();
  for (let i = 0; i < times; i++) await page.keyboard.press("=");
  await page.waitForTimeout(150);
}
/** Scrolls the lanes with the mouse wheel until the view is at the far right. */
async function wheelToEnd(page) {
  const b = await page.locator(".edscroll").boundingBox();
  await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
  for (let i = 0; i < 40; i++) {
    const v = await view(page);
    if (v.scrollLeft >= v.scrollWidth - v.clientWidth - 1) return v;
    await page.mouse.wheel(4000, 0);
    await page.waitForTimeout(60);
  }
  throw new Error(`the wheel didn't reach the end: ${JSON.stringify(await view(page))}`);
}

const SHORT = ["c2-0", "c2-1"];
for (const theme of ["light", "dark"]) {
  await check(`${theme}: the long edit's end on screen, its playhead parked there; the chat's short edit shows both its clips within 1 s; Undo and Redo follow too`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await chatWrites(page, await edit(page, 120, 79), 120);
      await zoomIn(page, 7);
      await page.keyboard.press("End");
      const atEnd = await wheelToEnd(page);
      assert(atEnd.scrollWidth > 15000, `the long edit is only ${atEnd.scrollWidth} px wide zoomed in, so the check proves little`);
      assert(!atEnd.seen.includes("c120-0") && !atEnd.seen.includes("c120-1"), `the long edit's first clips are on screen at its end: ${atEnd.seen.join(", ")}`);
      const parked = await clock(page);
      assert(parked.t > 78, `End put the dock's clock at ${parked.text}, not the long edit's end`);
      await page.screenshot({ path: join(SHOTS, `scroll-${theme}-long-end.png`) });
      await chatWrites(page, await edit(page, 2, 4), 2);
      await onScreen(page, SHORT, 1000, "the chat's short edit");
      await clockWithin(page, 4, 1000, "the chat's short edit, the playhead parked at the long one's end");
      const shortClock = await clock(page);
      const short = await view(page);
      await page.screenshot({ path: join(SHOTS, `scroll-${theme}-short.png`) });
      assert(short.scrollWidth < 3000, `the short edit's view is still ${short.scrollWidth} px wide`);
      // Undo: the long edit again, as wide as before; the view stays where it was (it is on the edit).
      await page.locator(".edtl").focus();
      await page.keyboard.press("Control+z");
      await counts(page, 120);
      await page.waitForTimeout(300);
      const undone = await view(page);
      assert(undone.scrollWidth === atEnd.scrollWidth, `after Undo the view is ${undone.scrollWidth} px wide, not the long edit's ${atEnd.scrollWidth}`);
      assert(Math.abs(undone.scrollLeft - short.scrollLeft) <= 1, `Undo moved the view from ${short.scrollLeft} to ${undone.scrollLeft} px`);
      // To the long edit's end again, then Redo: the short edit, its clips on screen within 1 s.
      await wheelToEnd(page);
      await page.locator(".edtl").focus();
      await page.keyboard.press("Control+y");
      await counts(page, 2);
      await onScreen(page, SHORT, 1000, "Redo's short edit");
      assert(errors.length === 0, errors.join(" | "));
      return `end of the long edit at ${atEnd.scrollLeft} of ${atEnd.scrollWidth} px, clock ${parked.text} → short edit at ${short.scrollLeft} of ${short.scrollWidth} px, on screen: ${short.seen.join(", ")}, clock ${shortClock.text}; Undo ${undone.scrollWidth} px wide, view kept; Redo shows both`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the long edit's preview playing past 7 s when the chat writes the short edit: both clips on screen within 1 s, and still while it plays`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await chatWrites(page, await edit(page, 120, 79), 120);
      await zoomIn(page, 7);
      await page.locator(".edhb button", { hasText: /^\s*Preview/ }).first().click();
      await page.waitForFunction(() => {
        const v = document.querySelector(".stage video");
        return !!v && !v.paused && v.currentTime > 7;
      }, null, { timeout: 20000 });
      const playing = await view(page);
      assert(playing.scrollLeft > 1000, `the view didn't follow the playing preview (at ${playing.scrollLeft} px), so the check proves little`);
      const following = await clock(page);
      assert(following.t > 5, `the dock's clock reads ${following.text} while the preview plays past 7 s, so the check below proves little`);
      await chatWrites(page, await edit(page, 2, 4), 2);
      await onScreen(page, SHORT, 1000, "the short edit while the long one's preview plays");
      await clockWithin(page, 4, 1000, "the short edit while the long one's preview plays");
      await page.waitForTimeout(1500);
      // The old preview plays on (this change doesn't stop the player), past the new end; the dock's
      // playhead and clock stay at the end, and so do the clips on screen.
      const pic = await page.evaluate(() => {
        const v = document.querySelector(".stage video");
        return { playing: !!v && !v.paused, t: v?.currentTime ?? -1 };
      });
      assert(pic.playing && pic.t > 4, `the old preview isn't playing past the new end (playing ${pic.playing}, at ${pic.t.toFixed(2)} s), so the check below proves little`);
      await clockWithin(page, 4, 100, "1.5 s later, the old preview still playing");
      await onScreen(page, SHORT, 100, "1.5 s later, the old preview still playing");
      const c = await clock(page);
      const v = await view(page);
      await page.screenshot({ path: join(SHOTS, `scroll-${theme}-playing.png`) });
      assert(errors.length === 0, errors.join(" | "));
      return `followed the preview to ${playing.scrollLeft} px, clock ${following.text}; short edit at ${v.scrollLeft} of ${v.scrollWidth} px, on screen: ${v.seen.join(", ")}; the old preview at ${pic.t.toFixed(2)} s and playing, the dock's clock ${c.text}`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: a marker at 70 s stays reachable when the chat shortens the edit to 4 s, and both clips are on screen within 1 s`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      const late = [{ at: 70, name: "Late marker", color: "blue" }];
      await chatWrites(page, await edit(page, 120, 79, late), 120);
      await zoomIn(page, 7);
      await page.keyboard.press("End");
      await wheelToEnd(page);
      await chatWrites(page, await edit(page, 2, 4, late), 2);
      await onScreen(page, SHORT, 1000, "the chat's short edit with a marker at 70 s");
      const short = await view(page);
      // Scroll on to the marker, as a person would to drag it back.
      const end = await wheelToEnd(page);
      const mk = await page.evaluate(() => {
        const s = document.querySelector(".edscroll");
        const r = s.getBoundingClientRect();
        // The app's tooltips keep a title as data-tip; the name also shows in the marker when zoomed in.
        const el = [...document.querySelectorAll(".edmk")].find((e) => `${e.getAttribute("title") ?? ""} ${e.getAttribute("data-tip") ?? ""} ${e.textContent}`.includes("Late marker"));
        const b = el?.getBoundingClientRect();
        return b ? { left: Math.round(b.left - r.left), seen: b.width > 0 && b.left >= r.left + 128 && b.right <= r.left + s.clientWidth } : null;
      });
      await page.screenshot({ path: join(SHOTS, `scroll-${theme}-marker.png`) });
      assert(mk?.seen, `scrolled to the end (${end.scrollLeft} of ${end.scrollWidth} px), the marker at 70 s is ${mk ? `at ${mk.left} px in the lanes, not on screen` : "not drawn"}`);
      assert(errors.length === 0, errors.join(" | "));
      return `short edit at ${short.scrollLeft} of ${short.scrollWidth} px, on screen: ${short.seen.join(", ")}; scrolled to ${end.scrollLeft} px, the marker is on screen ${mk.left} px from the lanes' left`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: a view still on the edit stays where it is when the chat writes a shorter edit`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await chatWrites(page, await edit(page, 120, 79), 120);
      await zoomIn(page, 7);
      const b = await page.locator(".edscroll").boundingBox();
      await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
      await page.mouse.wheel(2400, 0);
      await page.waitForFunction(() => document.querySelector(".edscroll").scrollLeft > 2000, null, { timeout: 5000 });
      await page.waitForTimeout(200);
      const before = await view(page);
      await chatWrites(page, await edit(page, 40, 60), 40);
      await page.waitForTimeout(600);
      const after = await view(page);
      assert(Math.abs(after.scrollLeft - before.scrollLeft) <= 1, `the view moved from ${before.scrollLeft} to ${after.scrollLeft} px`);
      assert(after.seen.length > 0, `no clip of the 60 s edit is on screen: ${JSON.stringify(after)}`);
      assert(errors.length === 0, errors.join(" | "));
      return `at ${before.scrollLeft} px before and ${after.scrollLeft} px after; ${after.seen.length} clips on screen`;
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`${results.filter((r) => r.ok).length} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
