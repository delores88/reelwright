// Headless checks of the app's own tooltip (shell/native.ts) against scrolling, at 1280 x 800 in the studio with
// the film's video (?publish=1), with real pointer moves and clicks:
// - A tooltip in the status bar stays up while the chat scrolls on its own, up a little and back to its last line.
// - After Stop on the stage's job chip, the chat adds a line and scrolls to it; the chip saying what plays, which
//   took the job chip's place under the pointer, still shows its tooltip, and keeps it while the chat scrolls.
// - A scroll that moves the tooltip's own element (a reply's Copy in the chat, by a few px, still under the pointer)
//   still closes it.
// Before 0.8.1 any scroll anywhere closed the tooltip, and cancelled one waiting for its 500 ms.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/tooltip.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "tooltip");
const THEME = process.env.RW_THEME ?? "dark";
const CLIP = join(here, "fixtures", "preview-clip.mp4");
mkdirSync(SHOTS, { recursive: true });

let failed = 0;
let passed = 0;
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}
async function check(name, fn) {
  try {
    const note = await fn();
    passed++;
    console.log(`PASS ${THEME}: ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${THEME}: ${name} — ${e?.stack ?? e}`);
  }
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const ctx = await browser.newContext({ viewport: { width: 1280, height: 800 } });
await ctx.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
}, THEME);
const page = await ctx.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
// The preview plays every render as /preview-clip.mp4 and the film from its out\film.mp4; app/public carries neither.
await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
await page.route("**/film.mp4*", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
await page.goto(`${URL0}?publish=1`);
await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
assert(dark === (THEME === "dark"), `the ${THEME} theme did not apply`);

/** The tooltip showing now: its words and whether it is whole inside the window, or null when none shows. */
const tipNow = () =>
  page.evaluate(() => {
    const t = document.querySelector('.tip[role="tooltip"]');
    if (!t || t.hidden) return null;
    const r = t.getBoundingClientRect();
    return { text: t.textContent, inside: r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight };
  });
/** Scrolls the chat by `by` px (to its last line when `by` is null), as it does by itself; returns how far it moved. */
const scrollChat = (by) =>
  page.evaluate((by) => {
    const c = document.querySelector(".chat");
    const was = c.scrollTop;
    c.scrollTop = by === null ? c.scrollHeight : was + by;
    return c.scrollTop - was;
  }, by);
/** Counts the chat's own scrolls from now on (window.__chatScrolls). */
const countChatScrolls = () =>
  page.evaluate(() => {
    window.__chatScrolls = 0;
    document.querySelector(".chat").addEventListener("scroll", () => window.__chatScrolls++);
  });

await check("a tooltip in the status bar stays up while the chat scrolls on its own", async () => {
  const el = page.locator("footer.sb [data-tip]").first();
  const want = await el.getAttribute("data-tip");
  await page.mouse.move(1, 1);
  await el.hover();
  await page.waitForTimeout(800);
  const a = await tipNow();
  assert(a?.text === want, `resting on the status bar's ${JSON.stringify(want)} shows ${JSON.stringify(a?.text ?? null)}`);
  const up = await scrollChat(-60);
  assert(up < 0, "the chat did not scroll up");
  await page.waitForTimeout(300);
  const b = await tipNow();
  const down = await scrollChat(null);
  assert(down > 0, "the chat did not scroll back to its last line");
  await page.waitForTimeout(300);
  const c = await tipNow();
  assert(b?.text === want && c?.text === want, `the chat scrolled ${-up} px up and ${down} px back, and the tooltip went (${JSON.stringify(b?.text ?? null)}, then ${JSON.stringify(c?.text ?? null)})`);
  await page.mouse.move(1, 1);
  return `"${want.slice(0, 40)}…" stayed while the chat scrolled ${-up} px up and back`;
});

await check("after Stop, the chip saying what plays shows its tooltip though the chat scrolls to its new line", async () => {
  await page.waitForSelector(".stage .jchip", { timeout: 10000 });
  await countChatScrolls();
  // A real click on Stop; the chip saying what plays takes the job chip's place, and the pointer moves onto it.
  await page.locator(".jchip .jstop").click({ timeout: 3000 });
  await page.waitForSelector(".stage .srcov", { timeout: 5000 });
  const chip = page.locator(".stage .srcov");
  const want = await chip.getAttribute("data-tip");
  assert(want, "the chip saying what plays has no tooltip");
  await chip.hover();
  await page.waitForTimeout(800);
  const a = await tipNow();
  const scrolls = await page.evaluate(() => window.__chatScrolls);
  assert(scrolls > 0, "the chat did not scroll after Stop, so this shows nothing");
  await page.screenshot({ path: join(SHOTS, `tooltip-after-stop-${THEME}.png`), clip: { x: 0, y: 0, width: 1280, height: 300 } });
  assert(a?.text === want, `after Stop (the chat scrolled ${scrolls} times), resting on the chip shows ${JSON.stringify(a?.text ?? null)}, not ${JSON.stringify(want)}`);
  assert(a.inside, "the chip's tooltip is not whole inside the window");
  const up = await scrollChat(-60);
  await page.waitForTimeout(300);
  const b = await tipNow();
  assert(up < 0 && b?.text === want, `the chat scrolled ${-up} px and the chip's tooltip went`);
  await scrollChat(null);
  await page.mouse.move(1, 1);
  return `"${want}" showed after Stop though the chat scrolled ${scrolls} times, and stayed while it scrolled again`;
});

await check("a scroll that moves the tooltip's own element still closes it", async () => {
  await scrollChat(null);
  // A control with a tooltip inside the chat, whole in view.
  const pick = await page.evaluate(() => {
    const c = document.querySelector(".chat");
    const cr = c.getBoundingClientRect();
    const all = [...c.querySelectorAll("[data-tip]")].filter((e) => {
      const r = e.getBoundingClientRect();
      return r.width > 0 && r.top >= cr.top && r.bottom <= cr.bottom && !e.disabled;
    });
    const el = all[all.length - 1];
    if (!el) return null;
    el.setAttribute("data-tooltip-check", "");
    return el.getAttribute("data-tip");
  });
  assert(pick, "the chat shows no control with a tooltip");
  const el = page.locator("[data-tooltip-check]");
  await page.mouse.move(1, 1);
  await el.hover();
  await page.waitForTimeout(800);
  const a = await tipNow();
  assert(a?.text === pick, `resting on the chat's ${JSON.stringify(pick)} shows ${JSON.stringify(a?.text ?? null)}`);
  // A few px only, so the control stays under the pointer: the scroll closes the tooltip, not the pointer leaving.
  const up = await scrollChat(-6);
  assert(up < 0, "the chat did not scroll");
  await page.waitForTimeout(300);
  const under = await page.evaluate(() => {
    const el = document.querySelector("[data-tooltip-check]");
    const r = el.getBoundingClientRect();
    return el.matches(":hover") && r.height > 12;
  });
  assert(under, "the control is no longer under the pointer, so this shows nothing");
  const b = await tipNow();
  assert(b === null, `the chat scrolled ${-up} px, moving ${JSON.stringify(pick)} under the pointer, and its tooltip stayed: ${JSON.stringify(b?.text)}`);
  await page.mouse.move(1, 1);
  return `"${pick}" closed when the chat scrolled it ${-up} px, still under the pointer`;
});

assert(errors.length === 0, errors.join(" | "));
await browser.close();
console.log(`${passed}/${passed + failed} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
