// Headless checks for the smaller getting-around fixes in 0.9.2, driven through the browser preview:
// - A film with no scenes (made from footage: its player shows a clip) left and opened again: the
//   player is back on the same clip at the same time, whether the other film has a clip of its own
//   or not. Before, the player came back at 0 while the Edit timeline came back where it was.
// - A tooltip shows again on a button that was just clicked, once the pointer moves on it and rests
//   (Undo, clicked and then rested on, showed nothing until the pointer left and came back).
// - The films list's toggle says what it is: the word "Films" beside its icon when the list is
//   hidden, and a tooltip in plain words either way.
// - Every button in a toolbar or a panel's header has a tooltip, with every panel open; the same in
//   the Library (toolbar, posters, list, Projects and Details panels) and in the Machines view.
// - The same in the Socials view (each platform, its account and its three tabs), in Settings and in
//   each dialog the menus open; a tooltip says what pressing does, not the button's own words again.
// - A film with two clips, left on the older one, comes back on it when a clip's file is slow to read.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/navsmalls.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: dark).
import { createRequire } from "node:module";
import { mkdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "navsmalls");
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });
const STATE_ITEM = "reelwright.window.v1";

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

/** The test clip (12 s) by byte range, as the app's rwmedia protocol answers: the player can seek in it before it has all of it. */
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

let warmed = false;
async function open({ query = "", docks = ["director", "edit"], mode = "auto", width = 1600, height = 1000, nav = true } = {}) {
  const ctx = await browser.newContext({ viewport: { width, height } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme: THEME, view: "studio", mode, open: { auto: docks, manual: docks }, onboarded: true, nav }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", serveClip);
  await page.goto(URL0 + query);
  await page.waitForSelector(".vsw", { timeout: 30000 });
  // The first page after a source change can be reloaded by vite once; let that happen before a check clicks anything.
  if (!warmed) {
    warmed = true;
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    await page.waitForSelector(".vsw", { timeout: 30000 });
  }
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (THEME === "dark"), `the ${THEME} theme did not apply`);
  return { page, ctx, errors };
}

/** The tooltip showing now (its words), or null when none shows. */
const tipNow = (p) =>
  p.evaluate(() => {
    const t = document.querySelector('.tip[role="tooltip"]');
    return t && !t.hidden ? t.textContent : null;
  });

/* ------------------------------------------------------------ the player returns to the same time */

/** A new film with no script (as one made from footage), with one video dropped on its Assets panel: it plays in the player. */
async function clipFilm(p, name, file) {
  await p.keyboard.press("Control+n");
  await p.locator('.dlg input[aria-label="Film name"]').fill(name);
  await p.locator(".dlg button", { hasText: /Make an empty film|Just make the folder/ }).click();
  await p.waitForFunction((n) => document.querySelector(".wt-film b")?.textContent === n, name, { timeout: 5000 });
  await p.waitForSelector("[data-asset-bin]", { state: "attached", timeout: 8000 });
  await p.evaluate((file) => {
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(4096)], file, { type: "video/mp4" }));
    const bin = document.querySelector("[data-asset-bin]");
    for (const type of ["dragenter", "dragover", "drop"]) bin.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
  }, file);
  await p.waitForFunction((file) => (document.querySelector(".srcov")?.textContent ?? "").includes(file), file, { timeout: 8000 });
  await p.waitForFunction(() => (document.querySelector(".stage video")?.readyState ?? 0) >= 1, null, { timeout: 8000 });
  await p.waitForTimeout(700);
  // Stopped, so the time it is left at holds still.
  await p.keyboard.press("k");
}
/** Open a film by its name through the film switcher (Ctrl+O), and wait until the window shows it. */
async function toFilm(p, name) {
  await p.keyboard.press("Control+o");
  await p.waitForSelector('.fnd[data-finder="films"] input', { timeout: 3000 });
  await p.keyboard.type(name);
  await p.waitForTimeout(150);
  await p.keyboard.press("Enter");
  await p.waitForFunction((n) => document.querySelector(".wt-film b")?.textContent === n, name, { timeout: 5000 });
  await p.waitForTimeout(1200);
}
/** Put the player at this share of its time strip, by a click on it. */
async function scrubTo(p, share) {
  const trk = await p.locator(".pbar .scrub .trk").boundingBox();
  await p.mouse.click(trk.x + trk.width * share, trk.y + trk.height / 2);
  await p.waitForTimeout(400);
}
/** What the player shows: the film, the clip named on the stage, the clock, and the video's own time. */
const player = (p) =>
  p.evaluate(() => {
    const v = document.querySelector(".stage video");
    return {
      film: document.querySelector(".wt-film b")?.textContent ?? null,
      shows: document.querySelector(".srcov")?.textContent ?? null,
      clock: document.querySelector(".pbar .tc")?.textContent?.trim() ?? null,
      video: v ? Math.round(v.currentTime * 10) / 10 : null,
    };
  });
const DOCKS_A = ["director", "edit", "scenes", "assets"];

await check("a film with no scenes, left for a film with scenes and opened again: the player is back on its clip at the same time", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1&edit=none", docks: DOCKS_A });
  await clipFilm(p, "Clip film A", "take-a.mp4");
  await scrubTo(p, 0.6);
  const left = await player(p);
  await p.screenshot({ path: join(SHOTS, `place-left-${THEME}.png`) });
  assert(/take-a\.mp4/.test(left.shows ?? "") && left.video > 5 && left.video < 9, `the player was not moved into its clip first: ${JSON.stringify(left)}`);
  await toFilm(p, "Shelf Reset Basics");
  const other = await player(p);
  await toFilm(p, "Clip film A");
  await p.waitForFunction(() => (document.querySelector(".stage video")?.readyState ?? 0) >= 1, null, { timeout: 8000 }).catch(() => {});
  await p.waitForTimeout(800);
  const back = await player(p);
  await p.screenshot({ path: join(SHOTS, `place-back-${THEME}.png`) });
  await c.close();
  assert(other.film === "Shelf Reset Basics" && !/take-a/.test(other.shows ?? ""), `the other film shows ${JSON.stringify(other)}`);
  assert(back.shows === left.shows, `left showing "${left.shows}", back showing "${back.shows}"`);
  assert(back.clock === left.clock, `the clock was left at ${left.clock} and came back at ${back.clock}`);
  assert(back.video !== null && Math.abs(back.video - left.video) <= 0.1, `the picture was left at ${left.video} s and came back at ${back.video} s`);
  assert(e.length === 0, e.join(" | "));
  return `left and back at ${back.clock} (picture ${back.video} s), "${back.shows}"`;
});

await check("two films with no scenes, each with its own clip: each comes back on its own clip at its own time", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1&edit=none", docks: DOCKS_A });
  await clipFilm(p, "Clip film A", "take-a.mp4");
  await scrubTo(p, 0.6);
  const leftA = await player(p);
  await clipFilm(p, "Clip film B", "take-b.mp4");
  await scrubTo(p, 0.25);
  const leftB = await player(p);
  assert(/take-b\.mp4/.test(leftB.shows ?? "") && leftB.video > 2 && leftB.video < 4, `film B's player was not moved into its clip: ${JSON.stringify(leftB)}`);
  await toFilm(p, "Clip film A");
  await p.waitForTimeout(600);
  const backA = await player(p);
  await p.screenshot({ path: join(SHOTS, `place-two-a-${THEME}.png`) });
  await toFilm(p, "Clip film B");
  await p.waitForTimeout(600);
  const backB = await player(p);
  await c.close();
  for (const [name, left, back] of [["A", leftA, backA], ["B", leftB, backB]]) {
    assert(back.shows === left.shows, `film ${name} was left showing "${left.shows}" and came back showing "${back.shows}"`);
    assert(back.clock === left.clock, `film ${name}'s clock was left at ${left.clock} and came back at ${back.clock}`);
    assert(back.video !== null && Math.abs(back.video - left.video) <= 0.1, `film ${name}'s picture was left at ${left.video} s and came back at ${back.video} s`);
  }
  assert(e.length === 0, e.join(" | "));
  return `A back at ${backA.clock} on "${backA.shows}"; B back at ${backB.clock} on "${backB.shows}"`;
});

/** Drop one more video on the open film's Assets panel, and wait until the film lists it as a clip. */
async function dropClip(p, file) {
  await p.evaluate((file) => {
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(4096)], file, { type: "video/mp4" }));
    const bin = document.querySelector("[data-asset-bin]");
    for (const type of ["dragenter", "dragover", "drop"]) bin.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
  }, file);
  // Dropped files are listed under the Scenes panel's "Work files": open that list, then look for the file.
  await p.waitForFunction(() => /Work files \(2\)|Hide work files/.test(document.querySelector(".sclips .sclip.work")?.textContent ?? ""), null, { timeout: 8000 });
  if (await p.evaluate(() => /Work files \(/.test(document.querySelector(".sclips .sclip.work")?.textContent ?? ""))) await p.locator(".sclips .sclip.work").click();
  await p.waitForFunction((file) => [...document.querySelectorAll(".sclips .sclip:not(.work)")].some((b) => (b.textContent ?? "").includes(file)), file, { timeout: 8000 });
}

await check("a film with two clips, left on the older one for a film with its own clip: it comes back on that clip at its time, not on the newest from the start, when a clip's file takes as long to read as in the app", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1&edit=none", docks: DOCKS_A });
  await clipFilm(p, "Clip film A", "take-a.mp4");
  // A newer clip in the same film: the film's newest is no longer the one in the player.
  await dropClip(p, "take-a2.mp4");
  await p.waitForTimeout(500);
  await p.locator(".sclips .sclip:not(.work)", { hasText: "take-a.mp4" }).first().click();
  await p.waitForFunction(() => (document.querySelector(".srcov")?.textContent ?? "").includes("take-a.mp4"), null, { timeout: 8000 });
  await p.waitForTimeout(900);
  if (await p.evaluate(() => !document.querySelector(".stage video")?.paused)) await p.keyboard.press("k");
  await scrubTo(p, 0.6);
  const leftA = await player(p);
  const listed = await p.evaluate(() => [...document.querySelectorAll(".sclips .sclip:not(.work) .sc-t > .ell:not(.sc-m)")].map((s) => s.textContent));
  assert(/take-a\.mp4/.test(leftA.shows ?? "") && leftA.video > 5 && leftA.video < 9, `film A's player was not moved into its older clip: ${JSON.stringify(leftA)}`);
  assert(listed[0] === "take-a2.mp4" && listed.includes("take-a.mp4"), `film A's clips, newest first: ${JSON.stringify(listed)}`);
  await clipFilm(p, "Clip film B", "take-b.mp4");
  await scrubTo(p, 0.25);
  const leftB = await player(p);
  assert(/take-b\.mp4/.test(leftB.shows ?? "") && leftB.video > 2 && leftB.video < 4, `film B's player was not moved into its clip: ${JSON.stringify(leftB)}`);
  // From here a clip's file takes 1.5 s to read before it can play, longer than a film takes to open.
  await p.evaluate(() => window.__rwPreview.assetLock({ holdMediaMs: 1500 }));
  await toFilm(p, "Clip film A");
  await p.waitForTimeout(1800);
  const backA = await player(p);
  await p.screenshot({ path: join(SHOTS, `place-slow-a-${THEME}.png`) });
  await toFilm(p, "Clip film B");
  await p.waitForTimeout(1800);
  const backB = await player(p);
  await c.close();
  for (const [name, left, back] of [["A", leftA, backA], ["B", leftB, backB]]) {
    assert(back.shows === left.shows, `film ${name} was left showing "${left.shows}" and came back showing "${back.shows}"`);
    assert(back.clock === left.clock, `film ${name}'s clock was left at ${left.clock} and came back at ${back.clock}`);
    assert(back.video !== null && Math.abs(back.video - left.video) <= 0.1, `film ${name}'s picture was left at ${left.video} s and came back at ${back.video} s`);
  }
  assert(e.length === 0, e.join(" | "));
  return `A (clips ${listed.join(", ")}) back at ${backA.clock} on "${backA.shows}"; B back at ${backB.clock} on "${backB.shows}"`;
});

/* ------------------------------------------------------------ tooltips */

await check("Undo: resting on it shows its tooltip, and again after it is clicked, once the pointer moves on it and rests", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour" });
  await p.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  // A change to take back, so Undo is on: a split at the playhead.
  await p.locator('[data-item="clip-1"]').click();
  const ruler = await p.locator(".edruler").boundingBox();
  await p.mouse.click(ruler.x + 40, ruler.y + ruler.height / 2);
  await p.keyboard.press("s");
  const undo = p.locator('.edbar button[aria-label^="Undo"]');
  await p.waitForFunction(() => !document.querySelector('.edbar button[aria-label^="Undo"]')?.disabled, null, { timeout: 5000 });
  const box = await undo.boundingBox();
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  await p.mouse.move(1, 1);
  await p.mouse.move(x, y);
  await p.waitForTimeout(800);
  const first = await tipNow(p);
  await p.mouse.click(x, y);
  await p.waitForTimeout(300);
  const onPress = await tipNow(p);
  // The pointer never left the button: a small move on it, then a rest.
  await p.mouse.move(x + 2, y + 1);
  await p.waitForTimeout(900);
  const again = await tipNow(p);
  await p.screenshot({ path: join(SHOTS, `undo-tip-${THEME}.png`) });
  // Held down and dragged over it, no tooltip opens.
  await p.mouse.move(1, 1);
  await p.mouse.move(x - 60, y + 200);
  await p.mouse.down();
  await p.mouse.move(x, y, { steps: 4 });
  await p.waitForTimeout(800);
  const held = await tipNow(p);
  await p.mouse.move(x - 60, y + 200);
  await p.mouse.up();
  await c.close();
  assert(/^Undo \(Ctrl\+Z\)/.test(first ?? ""), `resting on Undo shows ${JSON.stringify(first)}`);
  assert(onPress === null, `the tooltip stayed up through the click: ${JSON.stringify(onPress)}`);
  assert(/^Undo \(Ctrl\+Z\)/.test(again ?? ""), `after a click, a move on Undo and a rest shows ${JSON.stringify(again)}`);
  assert(held === null, `a tooltip opened under a held button: ${JSON.stringify(held)}`);
  assert(e.length === 0, e.join(" | "));
  return `"${first}", closed by the click, back after a move and a rest`;
});

await check("the films list's toggle says what it is: the word Films when the list is hidden, a tooltip in plain words either way, Ctrl+B and the View menu the same", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour" });
  await p.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  const hide = p.locator(".nv2-head button.ib");
  await p.mouse.move(600, 400);
  await hide.hover();
  await p.waitForTimeout(800);
  const hideTip = await tipNow(p);
  await hide.click();
  await p.waitForSelector(".nvrail button", { timeout: 3000 });
  const show = p.locator(".nvrail button");
  const word = (await show.textContent())?.trim() ?? "";
  const shown = await show.evaluate((b) => {
    const s = b.querySelector("span");
    // No word in the button at all (before 0.9.2: an icon alone).
    if (!s) return { inside: false, ratio: 0 };
    const r = s.getBoundingClientRect();
    const rail = b.closest(".nvrail").getBoundingClientRect();
    const rgb = (v) => v.match(/[\d.]+/g).map(Number);
    const lum = (c) => {
      const f = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
      return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
    };
    let bg = null;
    for (let n = b; n && !bg; n = n.parentElement) {
      const v = rgb(getComputedStyle(n).backgroundColor);
      if ((v[3] ?? 1) >= 1) bg = v;
    }
    const [hi, lo] = [lum(rgb(getComputedStyle(s).color)), lum(bg ?? [255, 255, 255])].sort((a, z) => z - a);
    return { inside: !!r && r.width > 0 && r.left >= rail.left - 0.5 && r.right <= rail.right + 0.5 && s.scrollWidth <= s.clientWidth + 1, ratio: Math.round(((hi + 0.05) / (lo + 0.05)) * 100) / 100 };
  });
  await p.mouse.move(600, 400);
  await show.hover();
  await p.waitForTimeout(800);
  const showTip = await tipNow(p);
  await p.screenshot({ path: join(SHOTS, `films-toggle-${THEME}.png`) });
  await show.click();
  await p.waitForSelector(".nv2-head", { timeout: 3000 });
  await p.locator('.mb .menu button[data-menu="View"]').dispatchEvent("mousedown");
  await p.waitForSelector(".pop.menu-dd", { timeout: 3000 });
  const inMenu = await p.locator(".pop.menu-dd").innerText();
  await p.keyboard.press("Escape");
  await c.close();
  assert(word === "Films", `the hidden list's button reads "${word}"`);
  assert(shown.inside, "the word Films is cut off or outside its rail");
  assert(shown.ratio >= 4.5, `the word Films is at ${shown.ratio}:1 against what is under it`);
  assert(/films list/i.test(showTip ?? "") && /Ctrl\+B/.test(showTip ?? "") && /^Show/.test(showTip ?? ""), `its tooltip: ${JSON.stringify(showTip)}`);
  assert(/films list/i.test(hideTip ?? "") && /Ctrl\+B/.test(hideTip ?? "") && /^Hide/.test(hideTip ?? ""), `the hide button's tooltip: ${JSON.stringify(hideTip)}`);
  assert(/Films list/.test(inMenu) && !/Projects and chats panel/.test(inMenu), `the View menu names it differently: ${inMenu.replace(/\s+/g, " ").slice(0, 200)}`);
  assert(e.length === 0, e.join(" | "));
  return `"${word}" at ${shown.ratio}:1; "${showTip}"; "${hideTip}"`;
});

/** Visible buttons and pickers with no tooltip, by panel. The menu bar's names (File, Edit…) are menus, read as words. */
const noTip = (p) =>
  p.evaluate(() =>
    [...document.querySelectorAll("button, select, [role=button]")]
      .filter((b) => b.checkVisibility() && b.getBoundingClientRect().width > 0)
      .filter((b) => !b.closest(".mb .menu") && !b.closest(".pop"))
      .filter((b) => !(b.getAttribute("data-tip") ?? "").trim())
      .map((b) => `${(b.textContent ?? "").trim().slice(0, 30) || b.getAttribute("aria-label") || b.className || b.tagName} (${b.closest("[data-dock]")?.getAttribute("data-dock") ?? b.closest("header, nav, footer, aside, section")?.className?.toString().slice(0, 24) ?? "window"})`),
  );
const PANELS = [
  ["director", "edit", "scenes", "mixer", "look", "assets", "export", "transcript"],
  ["director", "edit", "notes", "issues", "contents", "scopes", "jobs", "recorder"],
];
await check("every button in the edit view's toolbars, panel headers and panels has a tooltip, with every panel open", async () => {
  const bad = [];
  let seen = 0;
  for (const [i, docks] of PANELS.entries()) {
    const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour&chats=1", docks, mode: "manual", width: 1707, height: 1066 });
    await p.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
    await p.waitForTimeout(1500);
    const open1 = await p.evaluate(() => [...document.querySelectorAll("[data-dock]")].map((d) => d.getAttribute("data-dock")));
    seen += await p.evaluate(() => document.querySelectorAll("button, select, [role=button]").length);
    bad.push(...(await noTip(p)));
    await p.screenshot({ path: join(SHOTS, `tips-panels-${i + 1}-${THEME}.png`) });
    // The chat column's other tabs (Notes, Issues), each looked at in turn.
    for (const t of await p.locator(".director .t").all()) {
      await t.click();
      await p.waitForTimeout(300);
      seen += await p.locator(".director button").count();
      bad.push(...(await noTip(p)));
    }
    await c.close();
    // The Director is the chat column, not a panel in the rows.
    // Notes and Issues show only where the film has some: asked for, not required.
    const missing = docks.filter((d) => !["director", "notes", "issues"].includes(d) && !open1.includes(d));
    assert(!missing.length, `panels not on screen: ${missing.join(", ")} (on screen: ${open1.join(", ")})`);
    assert(e.length === 0, e.join(" | "));
  }
  assert(seen > 150, `only ${seen} buttons were looked at`);
  assert(!bad.length, `${bad.length} with no tooltip: ${[...new Set(bad)].join("; ")}`);
  return `${seen} buttons and pickers with ${[...new Set(PANELS.flat())].join(", ")} open, each with a tooltip`;
});

await check("every button in the Library has a tooltip: its toolbar, the films as posters and as a list, the Projects and Details panels with one film and with two picked", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1", docks: ["director", "edit", "projects", "details"], width: 1707, height: 1066 });
  await p.keyboard.press("Control+l");
  await p.waitForSelector(".pc.new", { timeout: 8000 });
  await p.waitForTimeout(800);
  const panes = await p.evaluate(() => [...document.querySelectorAll("[data-pane]")].map((d) => d.getAttribute("data-pane")));
  assert(panes.includes("projects") && panes.includes("details"), `the Projects and Details panels are not both on screen: ${panes.join(", ")}`);
  // The chat's own answer buttons (.arow: "Show them", "Undo") are the chat's words, not the app's controls.
  const libNoTip = async () => (await noTip(p)).filter((t) => !/^(Show them|Open the script|Undo) /.test(t));
  const bad = [];
  let seen = 0;
  const look = async (what) => {
    await p.waitForTimeout(400);
    seen += await p.evaluate(() => [...document.querySelectorAll("button, select, [role=button]")].filter((b) => b.checkVisibility()).length);
    bad.push(...(await libNoTip()).map((t) => `${t} [${what}]`));
  };
  const chips = await p.evaluate(() => [...document.querySelectorAll(".chipf")].map((b) => `${b.textContent.trim().split(/\s+/)[0]}: ${b.getAttribute("data-tip") ?? ""}`));
  const tile = await p.evaluate(() => document.querySelector(".pc.new")?.getAttribute("data-tip") ?? "");
  await look("posters");
  await p.screenshot({ path: join(SHOTS, `tips-library-${THEME}.png`) });
  // One film picked: the Details panel's buttons.
  const cards = p.locator(".pc:not(.new)");
  assert((await cards.count()) >= 2, "the preview's Library has fewer than two films");
  await cards.nth(0).click();
  await p.waitForSelector('[data-pane="details"] .foot button', { timeout: 3000 });
  const one = await p.evaluate(() => [...document.querySelectorAll('[data-pane="details"] .foot button')].map((b) => `${b.textContent.trim() || b.getAttribute("aria-label")}: ${b.getAttribute("data-tip") ?? ""}`));
  await look("one film picked");
  await cards.nth(1).click({ modifiers: ["Control"] });
  await p.waitForFunction(() => /Move to project/.test(document.querySelector('[data-pane="details"] .foot')?.textContent ?? ""), null, { timeout: 3000 });
  const two = await p.evaluate(() => [...document.querySelectorAll('[data-pane="details"] .foot button')].map((b) => `${b.textContent.trim()}: ${b.getAttribute("data-tip") ?? ""}`));
  await look("two films picked");
  await p.screenshot({ path: join(SHOTS, `tips-library-two-${THEME}.png`) });
  // As a list: the column headings sort.
  await p.locator('button[role="radio"][data-tip="List"]').click();
  await p.waitForSelector(".lrs", { timeout: 3000 });
  await look("list");
  await c.close();
  assert(seen > 100, `only ${seen} buttons were looked at`);
  assert(!bad.length, `${new Set(bad).size} with no tooltip: ${[...new Set(bad)].join("; ")}`);
  for (const name of ["Status", "Project", "Date", "Sort"]) assert(chips.some((t) => t.startsWith(`${name}: `) && t.length > name.length + 12), `the toolbar's ${name} has no tooltip in words: ${JSON.stringify(chips)}`);
  // By what each says, not by a fixed list: with two films picked the first button may be Open 2 or a review of both.
  assert(one.length >= 2 && two.length >= 2, `the Details panel's buttons: ${JSON.stringify(one)} and, with two picked, ${JSON.stringify(two)}`);
  for (const t of [...one, ...two]) assert(t.split(": ").slice(1).join(": ").trim().length >= 4, `a button at the foot of the Details panel has no tooltip: ${JSON.stringify(t)}`);
  for (const [name, list] of [["Open folder", one], ["Move to project", two]]) assert(list.some((t) => t.startsWith(`${name}: `)), `the Details panel has no ${name} button: ${JSON.stringify(list)}`);
  assert(/new film/i.test(tile) && /drop/i.test(tile), `the New film tile's tooltip: ${JSON.stringify(tile)}`);
  assert(e.length === 0, e.join(" | "));
  return `${seen} buttons and pickers over four looks, each with a tooltip; ${chips.join(" | ")}`;
});

await check("every button of the app's own in the Machines view has a tooltip", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1", width: 1707, height: 1066 });
  await p.locator("button:not([data-menu])", { hasText: /^\s*Machines\s*$/ }).first().click();
  await p.waitForSelector('[data-action="add-helper"]', { timeout: 8000 });
  await p.waitForTimeout(800);
  // The chat's answers carry their own buttons (.arow, and the choices of a question): the chat's words, not the app's controls.
  const { n, bad } = await p.evaluate(() => {
    const all = [...document.querySelectorAll("button, select, [role=button]")].filter((b) => b.checkVisibility() && b.getBoundingClientRect().width > 0).filter((b) => !b.closest(".mb .menu") && !b.closest(".pop") && !b.closest(".director"));
    return { n: all.length, bad: all.filter((b) => !(b.getAttribute("data-tip") ?? "").trim()).map((b) => (b.textContent ?? "").trim().slice(0, 30) || b.getAttribute("aria-label") || b.className) };
  });
  await p.screenshot({ path: join(SHOTS, `tips-machines-${THEME}.png`) });
  await c.close();
  assert(n > 20, `only ${n} buttons were looked at`);
  assert(!bad.length, `${bad.length} with no tooltip: ${bad.join("; ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${n} buttons, each with a tooltip`;
});

/** The app's own visible buttons, pickers, choices and switches under these roots: what each says, its tooltip, and whether it is
 *  inside the window (a button past its edge can't be pointed at). Menus and the chat's answer buttons are not counted. */
const tipsIn = (p, roots) =>
  p.evaluate(
    (roots) =>
      [...new Set([...document.querySelectorAll(roots)].flatMap((r) => [...r.querySelectorAll("button, select, a[href], [role=button], [role=radio], [role=switch], [role=tab], [role=checkbox]")]))]
        .filter((b) => b.checkVisibility() && b.getBoundingClientRect().width > 0)
        .filter((b) => !b.closest(".mb .menu") && !b.closest(".pop:not(.fnd-pop)") && !b.closest(".arow"))
        .map((b) => {
          // The words the button shows (a picker shows its choices, an icon alone shows none).
          const words = b.tagName === "SELECT" ? "" : (b.textContent ?? "").trim().replace(/\s+/g, " ");
          const r = b.getBoundingClientRect();
          const inView = r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
          return { says: words.slice(0, 40) || b.getAttribute("aria-label") || b.className.toString() || b.tagName, words, tip: (b.getAttribute("data-tip") ?? "").trim(), inView };
        }),
    roots,
  );
/** The ones with no tooltip, or with one that only repeats the words the button already shows. */
const poorTips = (list) => list.filter((b) => !b.tip || (b.words && b.tip.toLowerCase() === b.words.toLowerCase())).map((b) => (b.tip ? `${b.says} (its tooltip repeats it)` : b.says));

await check("every button in the Socials view has a tooltip that says what pressing it does: each platform's row, account and three tabs, with the setup chat", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?chats=1", width: 1707, height: 1066 });
  await p.keyboard.press("Control+4");
  await p.waitForSelector(".socials .socr", { timeout: 8000 });
  await p.waitForTimeout(800);
  const bad = [];
  let seen = 0;
  const named = new Map();
  const platforms = await p.evaluate(() => [...document.querySelectorAll(".socr")].map((b) => b.getAttribute("data-platform")));
  assert(platforms.length >= 4, `the Socials view lists ${platforms.join(", ") || "no platforms"}`);
  for (const plat of platforms) {
    await p.locator(`.socr[data-platform="${plat}"]`).click();
    await p.waitForTimeout(250);
    const tabs = await p.evaluate(() => [...document.querySelectorAll(".socright .dh .t")].map((b) => b.getAttribute("data-tab")));
    assert(tabs.length === 3, `${plat} shows the tabs ${tabs.join(", ")}`);
    for (const t of tabs) {
      await p.locator(`.socright .dh .t[data-tab="${t}"]`).click();
      await p.waitForTimeout(300);
      const all = await tipsIn(p, "body");
      seen += all.length;
      bad.push(...poorTips(all).map((s) => `${s} [${plat}, ${t}]`));
      for (const b of all) named.set(b.says, b.inView ? b.tip : "");
    }
  }
  // The buttons the 0.9.2 audit found with nothing: each is inside the window and says something of its own.
  const has = (re) => [...named].some(([says, tip]) => re.test(says) && tip.length >= 12);
  const lacking = [/^YouTube/, /^LinkedIn/, /^Instagram/, /^TikTok/, /^Connect YouTube$/, /^Do it myself$/, /^Why it works this way$/, /^Guided setup$/, /^Here's exactly what Reelwright/, /^Set up YouTube$/, /^Ask about setup$/].filter((re) => !has(re)).map(String);
  // Resting on a platform's row shows its tooltip (the app's own, not the browser's).
  const row = p.locator('.socr[data-platform="linkedin"]');
  await p.mouse.move(900, 700);
  await row.hover();
  await p.waitForTimeout(800);
  const shown = await tipNow(p);
  await p.screenshot({ path: join(SHOTS, `tips-socials-${THEME}.png`) });
  const native = await p.evaluate(() => document.querySelectorAll(".socials [title]").length);
  // In a smaller window too, Guided setup's chat fits beside the platforms: its buttons are inside the window and show their tooltips.
  await p.setViewportSize({ width: 1280, height: 800 });
  await p.locator('.socr[data-platform="youtube"]').click();
  await p.locator('.socright .dh .t[data-tab="guided"]').click();
  await p.waitForTimeout(500);
  const small = await p.evaluate(() => {
    const r = document.querySelector(".socright").getBoundingClientRect();
    return { right: Math.round(r.right), width: innerWidth };
  });
  const smallTips = [];
  for (const re of [/^Set up YouTube$/, /^Ask about setup$/]) {
    const b = p.locator(".socright button", { hasText: re }).first();
    await p.mouse.move(5, 795);
    await p.waitForTimeout(200);
    const ok = await b.hover({ timeout: 3000 }).then(() => true, () => false);
    await p.waitForTimeout(800);
    smallTips.push(`${re.source.slice(1, -1)}: ${ok ? JSON.stringify(await tipNow(p)) : "can't be pointed at"}`);
  }
  await p.screenshot({ path: join(SHOTS, `tips-socials-guided-1280-${THEME}.png`) });
  await c.close();
  assert(seen > 250, `only ${seen} buttons were looked at`);
  assert(!bad.length, `${new Set(bad.map((b) => b.replace(/ \[.*$/, ""))).size} with no tooltip of their own: ${[...new Set(bad)].join("; ")}`);
  assert(!lacking.length, `not on screen with a tooltip in words: ${lacking.join(", ")}`);
  assert(/LinkedIn/.test(shown ?? "") && !/^LinkedIn$/.test(shown ?? ""), `resting on LinkedIn's row shows ${JSON.stringify(shown)}`);
  assert(native === 0, `${native} in the Socials view still carry the browser's own tooltip`);
  assert(small.right <= small.width, `at 1280x800 Guided setup runs to x ${small.right}, past the window's edge`);
  assert(smallTips.every((t) => /: "[^"]{12,}"$/.test(t)), `at 1280x800, resting on the setup chat's buttons: ${smallTips.join("; ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${seen} buttons and pickers over ${platforms.length} platforms and 3 tabs, each with a tooltip; LinkedIn's row: "${shown}"`;
});

// Every menu command that opens a dialog or a finder over the window, by the menu it is in.
const DIALOGS = [
  ["File", "New film", "New film"],
  ["File", "Open a film", null],
  ["File", "Manage chats", "Chats"],
  ["File", "Use chats on your phone", "Your chats on your phone"],
  ["File", "Library location", "Settings"],
  ["File", "Export video", "Export video"],
  ["Edit", "Find a command", null],
  ["Film", "Review settings", "Review settings"],
  ["Machines", "Hardware check", "Hardware check"],
  ["Tools", "Settings", "Settings"],
  ["Help", "Getting started", "Getting started"],
  ["Help", "Keyboard shortcuts", null],
  ["Help", "Claude Code setup", "Set up Claude Code"],
  ["Help", "Check for updates", "Settings"],
  ["Help", "Send a report", "Send a report"],
];
await check("every button in Settings and in each dialog the menus open has a tooltip that says what pressing it does", async () => {
  const { page: p, ctx: c, errors: e } = await open({ query: "?film=Front%20Desk%20Tour&chats=1", width: 1707, height: 1066 });
  await p.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  await p.waitForTimeout(600);
  const bad = [];
  const counts = [];
  let seen = 0;
  let startTip = "";
  const look = async (what) => {
    const all = await tipsIn(p, ".dlg, .fnd");
    seen += all.length;
    counts.push(`${what} ${all.length}`);
    bad.push(...poorTips(all).map((s) => `${s} [${what}]`));
    return all;
  };
  for (const [menu, item, title] of DIALOGS) {
    await p.locator(`.mb .menu button[data-menu="${menu}"]`).dispatchEvent("mousedown");
    await p.waitForSelector(".pop.menu-dd", { timeout: 3000 });
    await p.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: item }).first().click();
    await p.waitForSelector(title ? `.dlg[aria-label="${title}"]` : ".fnd", { timeout: 5000 });
    await p.waitForTimeout(700);
    const all = await look(`${menu} > ${item}`);
    assert(all.length >= 1, `${menu} > ${item} opened with no buttons to look at`);
    if (title === "New film") {
      // Its other way to start shows other buttons at the foot.
      const other = (await p.locator('.dlg [data-way="ai"]').getAttribute("aria-checked")) === "true" ? "footage" : "ai";
      await p.locator(`.dlg [data-way="${other}"]`).click();
      await p.waitForTimeout(300);
      await look(`${menu} > ${item}, the other way`);
    }
    if (title === "Chats") {
      // Rename opens a dialog of its own over it.
      await p.locator(".dlg button", { hasText: /^Rename$/ }).first().click();
      await p.waitForSelector('.dlg[aria-label="Rename chat"]', { timeout: 5000 });
      await p.waitForTimeout(400);
      await look(`${menu} > ${item} > Rename`);
      await p.keyboard.press("Escape");
      await p.waitForTimeout(300);
    }
    if (title === "Export video") {
      // This film exports its Edit timeline: that renders in place, on the Edit timeline's own button, not in Jobs.
      const what = await p.locator("[data-export-what]").getAttribute("data-export-what");
      startTip = `${what}: ${await p.locator("[data-export-start]").getAttribute("data-tip")}`;
    }
    if (title === "Settings" && menu === "Tools") await p.screenshot({ path: join(SHOTS, `tips-settings-${THEME}.png`) });
    await p.keyboard.press("Escape");
    await p.waitForFunction(() => !document.querySelector(".dlg, .fnd"), null, { timeout: 5000 });
  }
  await c.close();
  assert(seen > 80, `only ${seen} buttons were looked at`);
  assert(!bad.length, `${new Set(bad).size} with no tooltip of their own: ${[...new Set(bad)].join("; ")}`);
  assert(/^edit: .*Edit timeline/.test(startTip) && !/Jobs/.test(startTip), `Export video's Start, for a film whose Edit timeline is exported, says ${JSON.stringify(startTip)}`);
  assert(e.length === 0, e.join(" | "));
  return `${seen} buttons and pickers in ${DIALOGS.length} dialogs and finders, each with a tooltip (${counts.join(", ")})`;
});

// The files of the Socials view, Settings and the menus' dialogs. Some of their buttons show only in some states (a sign-in
// under way, an update to install, a saved report, nothing to export, the phone's trust step), so each <button> is read from
// the source as well: every one carries a title, which the app turns into its tooltip.
const TIPPED = ["socials/Socials.tsx", "socials/SetupChat.tsx", "shell/dialogs.tsx", "shell/onboarding.tsx", "shell/report.tsx", "shell/GettingStarted.tsx", "studio/ExportSheet.tsx", "studio/Phone.tsx", "screens/Hardware.tsx"];
/** Each `<button ...>` opening tag in a .tsx file that has no title, by its line. */
function untitledButtons(file) {
  const s = readFileSync(join(here, "..", "src", file), "utf8");
  const out = [];
  for (let i = s.indexOf("<button"); i >= 0; i = s.indexOf("<button", i + 1)) {
    // The tag ends at the first > outside braces and quotes (an arrow's => is inside braces).
    let j = i + 7;
    for (let depth = 0, q = null; j < s.length; j++) {
      const ch = s[j];
      if (q) {
        if (ch === q && s[j - 1] !== "\\") q = null;
      } else if (ch === '"' || ch === "'" || ch === "`") q = ch;
      else if (ch === "{") depth++;
      else if (ch === "}") depth--;
      else if (ch === ">" && depth === 0) break;
    }
    if (!/\stitle=/.test(s.slice(i, j))) out.push(`${file}:${s.slice(0, i).split("\n").length}`);
  }
  return out;
}
await check("every button in the Socials view, Settings and the menus' dialogs has a tooltip, in every state: Settings signed out, with an update waiting, and each button in the source", async () => {
  const missing = TIPPED.flatMap(untitledButtons);
  const total = TIPPED.reduce((n, f) => n + (readFileSync(join(here, "..", "src", f), "utf8").match(/<button\b/g) ?? []).length, 0);
  // Settings with Claude Code signed out and an update waiting for its approval, after an update's setup that may still run.
  const { page: p, ctx: c, errors: e } = await open({ query: "?claude=signedout&update=awaiting_approval&guard=stale", width: 1707, height: 1066 });
  await p.keyboard.press("Control+,");
  await p.waitForSelector('.dlg[aria-label="Settings"]', { timeout: 5000 }).catch(async () => {
    await p.locator('.mb .menu button[data-menu="Tools"]').dispatchEvent("mousedown");
    await p.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Settings" }).first().click();
    await p.waitForSelector('.dlg[aria-label="Settings"]', { timeout: 5000 });
  });
  await p.waitForTimeout(900);
  const all = await tipsIn(p, ".dlg");
  const says = all.map((b) => b.says);
  const bad = poorTips(all);
  await p.screenshot({ path: join(SHOTS, `tips-settings-states-${THEME}.png`) });
  await c.close();
  for (const want of [/^Sign in to Claude$/, /^Open browser$/, /^Continue anyway$/]) assert(says.some((w) => want.test(w)), `Settings in these states shows no ${want.source}: ${says.join(", ")}`);
  assert(!bad.length, `in Settings, signed out with an update waiting: ${bad.join("; ")}`);
  assert(total > 60, `only ${total} buttons in the source`);
  assert(!missing.length, `${missing.length} of ${total} buttons in the source have no title: ${missing.join(", ")}`);
  assert(e.length === 0, e.join(" | "));
  return `${total} buttons in ${TIPPED.length} files, each with a title; Settings signed out with an update waiting: ${all.length}, each with a tooltip`;
});

await browser.close();
console.log(`${passed} passed, ${failed} failed (${THEME})`);
process.exit(failed ? 1 : 0);
