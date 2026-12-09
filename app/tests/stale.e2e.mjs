// Headless checks that the player says when the edit preview it plays is of an older edit, driven
// through the browser preview in the light and the dark theme:
//   - the long edit's preview playing, the film's chat writes a 4 s edit: within 1 s the player
//     says the preview is of an older edit, with Preview again, readable over a white picture
//     as over the dark stage and not red; the old preview keeps playing (the change doesn't stop
//     it) and the Edit dock's clock stays at the new end. Paused, it still says so. Preview again
//     renders the edit as it is now and plays it, and the note goes. The note sits in the stage's
//     lower corner, clear of the running job's chip, the scene's name and a pinned note;
//   - a change by hand in the Edit dock (a clip deleted) while a current preview plays: the note shows;
//   - before any preview, or while the preview is current, no note; nor when the chat saves the edit
//     with the same bytes (the watcher's event carries the revision the dock already has);
//   - in the app's smallest window (960 x 1064), the note and its button sit inside the stage, clear
//     of the rest, and the button takes a real click.
// Before this, the player's corner said "Made in this film · Edit preview" whatever the edit had
// become, so the old cut played on with no word that it was old, past the dock's stopped clock.
//   - Undo back to the previewed edit (a change by hand, or the chat's) takes the note away, Redo of the change
//     brings it back; and Redo back to the previewed edit (the preview made after a change, that change undone
//     and redone) takes it away too: the same edit has the same revision, whichever way it comes back.
// The engine's revision is the SHA-256 of the file (rw-studio timeline::revision_of), so the same edit always
// has the same revision; the preview's store keys revisions on the edit's content to match (preview/timeline.ts).
// Screenshots of each state go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/stale.e2e.mjs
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

/** The studio in `theme` at `size` with the Director and the Edit timeline open, the preview's edit loaded. */
async function open(theme, size = { width: 1600, height: 1000 }) {
  const ctx = await browser.newContext({ viewport: size });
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

/** An edit like the preview's own, its first video track holding `n` back-to-back clips over `total` s. */
async function edit(page, n, total) {
  return page.evaluate(([n, total]) => {
    const tl = window.__rwPreview.timeline();
    const clip = tl.tracks.flatMap((t) => t.items).find((i) => i.kind === "clip");
    tl.markers = [];
    for (const t of tl.tracks) t.items = [];
    const v = tl.tracks.find((t) => t.kind === "video");
    for (let k = 0; k < n; k++) v.items.push({ ...structuredClone(clip), id: `c${n}-${k}`, at: (k * total) / n, in: 0, out: total / n, speed: 1 });
    return tl;
  }, [n, total]);
}
/** Waits until the dock's head counts `n` items (it reads "Edit timeline120 items · …"). */
const counts = (page, n) =>
  page.waitForFunction((n) => new RegExp(`(^|\\D)${n} items`).test(document.querySelector('[data-dock="edit"] .dh')?.textContent ?? ""), n, { timeout: 5000 });
/** The chat writes `tl` to the file; resolves once the dock's head counts `n` items. */
async function chatWrites(page, tl, n) {
  await page.evaluate((tl) => window.__rwPreview.chatWritesTimeline(tl), tl);
  await counts(page, n);
}
/** The Edit dock's clock in seconds, read off its HH:MM:SS:FF at the edit's frame rate. */
const clock = (page) =>
  page.evaluate(() => {
    const text = document.querySelector(".edcorner .num")?.textContent?.trim() ?? "";
    const fps = window.__rwPreview.timeline()?.fps ?? 30;
    const [h, m, s, f] = text.split(":").map(Number);
    return { text, t: h * 3600 + m * 60 + s + f / fps };
  });
/** The player's picture: playing or not, and where. */
const video = (page) =>
  page.evaluate(() => {
    const v = document.querySelector(".stage video");
    return { playing: !!v && !v.paused, t: v?.currentTime ?? -1 };
  });
/** Plays the edit's preview from the Edit dock and waits until the player is past `t` s of it. */
async function preview(page, t = 2) {
  // Its own header button when the dock is wide enough, else the More menu's row (as edit.e2e reaches it).
  const own = page.locator(".edhb button", { hasText: /^\s*Preview/ }).first();
  if (await own.isVisible()) await own.click();
  else {
    await page.locator(".edhb button", { hasText: /^More/ }).click({ timeout: 3000 });
    await page.locator(".pop .pr", { hasText: /^\s*Preview/ }).first().click({ timeout: 3000 });
  }
  await page.waitForFunction((t) => {
    const v = document.querySelector(".stage video");
    return !!v && !v.paused && v.currentTime > t;
  }, t, { timeout: 20000 });
}
/** The timeline_render calls made so far. */
const renders = (page) => page.evaluate(() => window.__rwPreview.timelineCalls().filter((c) => c.cmd === "timeline_render").map((c) => c.args));

/**
 * The note in the player's corner that its edit preview is old, or null: its words, its button, where it sits,
 * and its contrast measured over a white picture (the worst case under a see-through chip) and over the stage.
 */
const note = (page) =>
  page.evaluate(() => {
    const el = document.querySelector("[data-old-preview]");
    if (!el) return null;
    const rgba = (s) => {
      const m = s.match(/rgba?\(([^)]+)\)/);
      const [r, g, b, a = 1] = m ? m[1].split(",").map(Number) : [0, 0, 0, 0];
      return { r, g, b, a };
    };
    const over = (top, under) => ({ r: top.r * top.a + under.r * (1 - top.a), g: top.g * top.a + under.g * (1 - top.a), b: top.b * top.a + under.b * (1 - top.a), a: 1 });
    const lum = (c) => {
      const f = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
      return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
    };
    const ratio = (a, b) => {
      const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
      return (x + 0.05) / (y + 0.05);
    };
    const red = (c) => c.r > c.g + 40 && c.r > c.b + 40;
    const s = getComputedStyle(el);
    const btn = el.querySelector("button");
    const bs = btn ? getComputedStyle(btn) : null;
    const white = { r: 255, g: 255, b: 255, a: 1 };
    const stage = { r: 10, g: 10, b: 12, a: 1 };
    const ink = rgba(s.color);
    const chipW = over(rgba(s.backgroundColor), white);
    const chipS = over(rgba(s.backgroundColor), stage);
    const bink = bs ? rgba(bs.color) : ink;
    const btnW = bs ? over(rgba(bs.backgroundColor), chipW) : chipW;
    const st = document.querySelector(".stage").getBoundingClientRect();
    const r = el.getBoundingClientRect();
    // What else the stage shows over the picture: the scene's name, the running job, a pinned note.
    const others = [...document.querySelectorAll(".stage .ov, .stage .jchip, .stage .onpin")].filter((o) => o !== el && !el.contains(o));
    const clash = others.map((o) => [o, o.getBoundingClientRect()]).find(([, o]) => o.width > 0 && !(r.right <= o.left || r.left >= o.right || r.bottom <= o.top || r.top >= o.bottom));
    const br = btn?.getBoundingClientRect();
    const hit = br ? document.elementFromPoint(br.x + br.width / 2, br.y + br.height / 2) : null;
    return {
      text: el.textContent.replace(/\s+/g, " ").trim(),
      button: btn?.textContent.trim() ?? null,
      disabled: !!btn?.disabled,
      inside: r.left >= st.left - 0.5 && r.right <= st.right + 0.5 && r.top >= st.top - 0.5 && r.bottom <= st.bottom + 0.5,
      clearOfOthers: !clash,
      clashes: clash ? `${clash[0].className}: ${clash[0].textContent.replace(/\s+/g, " ").trim().slice(0, 40)}` : null,
      topmost: !!hit && (hit === btn || btn.contains(hit)),
      lines: Math.round(r.height / parseFloat(s.lineHeight || "16")),
      contrast: Math.min(ratio(ink, chipW), ratio(ink, chipS)),
      buttonContrast: Math.min(ratio(bink, btnW), ratio(bink, over(rgba(bs?.backgroundColor ?? "rgba(0,0,0,0)"), chipS))),
      red: red(ink) || red(bink),
      box: `${Math.round(r.width)}x${Math.round(r.height)} at ${Math.round(r.left - st.left)},${Math.round(r.top - st.top)} in a ${Math.round(st.width)}x${Math.round(st.height)} stage`,
    };
  });
/** Waits up to `ms` for the note (present true) or for it to be gone. */
async function noteWithin(page, present, ms, what) {
  try {
    await page.waitForFunction((p) => !!document.querySelector("[data-old-preview]") === p, present, { timeout: ms });
  } catch {
    throw new Error(`${what}: after ${ms} ms the player ${present ? "still says nothing about an older edit" : "still says the preview is of an older edit"}; its corner reads ${JSON.stringify(await page.evaluate(() => document.querySelector(".stage .srcov")?.textContent ?? null))}`);
  }
}

for (const theme of ["light", "dark"]) {
  await check(`${theme}: the chat changes the edit under its playing preview: within 1 s the player says the preview is of an older edit and plays on; Preview again plays the edit as it is now`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await chatWrites(page, await edit(page, 120, 79), 120);
      assert((await note(page)) === null, "the player says the preview is old before there is one");
      await preview(page, 3);
      assert((await note(page)) === null, "the player says its preview is of an older edit while it is the current one");
      const before = (await renders(page)).length;
      await chatWrites(page, await edit(page, 2, 4), 2);
      await noteWithin(page, true, 1000, "the chat's 4 s edit under the playing preview");
      const n = await note(page);
      const v1 = await video(page);
      await page.waitForTimeout(600);
      const v2 = await video(page);
      assert(v2.playing && v2.t > v1.t + 0.3, `the old preview stopped (playing ${v2.playing}, ${v1.t.toFixed(2)} s then ${v2.t.toFixed(2)} s): the note mustn't stop it`);
      const c = await clock(page);
      assert(c.t <= 4 + 1e-6, `the dock's clock reads ${c.text}, past the 4 s edit`);
      assert(/older edit/i.test(n.text), `the player's corner reads ${JSON.stringify(n.text)}`);
      assert(n.button === "Preview again" && !n.disabled, `its button reads ${JSON.stringify(n.button)}${n.disabled ? " and is off" : ""}`);
      assert(n.contrast >= 4.5, `the note's words are ${n.contrast.toFixed(2)}:1 over a white picture or the stage`);
      assert(n.buttonContrast >= 4.5, `Preview again's words are ${n.buttonContrast.toFixed(2)}:1`);
      assert(!n.red, "the note is drawn in red");
      assert(n.inside && n.topmost, `the note isn't inside the stage with its button on top: ${n.box}`);
      assert(n.clearOfOthers, `the note covers ${n.clashes}: ${n.box}`);
      await page.screenshot({ path: join(SHOTS, `stale-${theme}-old.png`) });
      // Paused, the frame is still from the older edit: it still says so.
      // K in the Edit dock stops the preview, as a person stops it.
      await page.locator(".edtl").focus();
      await page.keyboard.press("k");
      await page.waitForFunction(() => document.querySelector(".stage video")?.paused, null, { timeout: 2000 });
      await page.waitForTimeout(300);
      assert((await note(page)) !== null, "paused, the player no longer says its preview is of an older edit");
      // Preview again: a new preview of the edit as it is now plays, and the note goes.
      await page.locator("[data-old-preview] button").click();
      await page.waitForFunction((n) => window.__rwPreview.timelineCalls().filter((c) => c.cmd === "timeline_render").length > n, before, { timeout: 3000 });
      const asked = (await renders(page)).slice(before);
      assert(asked.length === 1 && asked[0].quality === "preview", `Preview again asked for ${JSON.stringify(asked)}`);
      await noteWithin(page, false, 5000, "Preview again");
      await page.waitForFunction(() => {
        const v = document.querySelector(".stage video");
        return !!v && !v.paused;
      }, null, { timeout: 5000 });
      assert(errors.length === 0, errors.join(" | "));
      return `"${n.text}" ${n.box}, words ${n.contrast.toFixed(1)}:1, button ${n.buttonContrast.toFixed(1)}:1; the old preview played on (${v1.t.toFixed(2)} → ${v2.t.toFixed(2)} s), clock ${c.text}; still said paused; Preview again rendered once and the note went`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the chat saves the edit with the same bytes (no new revision) under its playing preview: no note`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await preview(page, 1);
      const rev = await page.evaluate(() => window.__rwPreview.timelineRevision());
      await page.evaluate(() => window.__rwPreview.chatRewritesSame());
      await page.waitForTimeout(1500);
      assert((await note(page)) === null, `the player says its preview is of an older edit after a save that kept revision ${rev}`);
      // The same check would pass if no change ever showed a note: a real change, right after, does.
      await chatWrites(page, await edit(page, 2, 4), 2);
      await noteWithin(page, true, 1000, "the chat's 4 s edit after the same-bytes save");
      assert(errors.length === 0, errors.join(" | "));
      return `no note 1.5 s after a save that kept revision ${rev}; the next real change showed it`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: a clip deleted by hand in the Edit dock while its preview plays: the player says the preview is of an older edit`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await preview(page, 1);
      assert((await note(page)) === null, "the player says its preview is old while it is the current one");
      await page.locator('[data-item="clip-2"]').click();
      await page.keyboard.press("Delete");
      await noteWithin(page, true, 1000, "clip-2 deleted by hand");
      const v = await video(page);
      assert(v.playing, "the preview stopped when the edit changed");
      assert(errors.length === 0, errors.join(" | "));
      return `the note showed while the preview played on at ${v.t.toFixed(2)} s`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: Undo back to the edit the preview was made from: the note goes within 1 s and the preview plays on; Redo brings the note back`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await preview(page, 1);
      const r0 = await page.evaluate(() => window.__rwPreview.timelineRevision());
      assert((await note(page)) === null, "the player says its preview is old while it is the current one");
      await page.locator('[data-item="clip-2"]').click();
      await page.keyboard.press("Delete");
      await noteWithin(page, true, 1000, "clip-2 deleted by hand");
      await page.locator(".edtl").focus();
      await page.keyboard.press("Control+z");
      await noteWithin(page, false, 1000, "Undo back to the edit the preview was made from");
      // As the engine's Undo: the earlier file's bytes again, so its revision (their hash) again.
      const r1 = await page.evaluate(() => window.__rwPreview.timelineRevision());
      assert(r1 === r0, `after Undo the edit is at revision ${r1}, not the previewed ${r0}`);
      assert(await page.locator('[data-item="clip-2"]').isVisible(), "Undo did not bring clip-2 back");
      const v = await video(page);
      assert(v.playing, "the preview stopped on Undo");
      await page.keyboard.press("Control+y");
      await noteWithin(page, true, 1000, "Redo of the delete");
      assert(errors.length === 0, errors.join(" | "));
      return `note gone within 1 s of Undo (revision ${r0} again) while the preview played at ${v.t.toFixed(2)} s; back on Redo`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: Redo back to the edit the preview was made from: the same edit has its revision again, and the note goes within 1 s`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      const r0 = await page.evaluate(() => window.__rwPreview.timelineRevision());
      await page.locator('[data-item="clip-2"]').click();
      await page.keyboard.press("Delete");
      await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, r0, { timeout: 5000 });
      await page.waitForTimeout(150);
      const r1 = await page.evaluate(() => window.__rwPreview.timelineRevision());
      const previewed = await page.evaluate(() => JSON.stringify(window.__rwPreview.timeline()));
      // The preview is made of the edit with clip-2 deleted.
      await preview(page, 1);
      assert((await note(page)) === null, "the player says its preview is old while it is the current one");
      await page.locator(".edtl").focus();
      await page.keyboard.press("Control+z");
      await noteWithin(page, true, 1000, "Undo of the delete the preview was made after");
      const back = await page.evaluate(() => window.__rwPreview.timelineRevision());
      assert(back === r0, `after Undo the edit is at revision ${back}, not ${r0}`);
      // Redo saves the same edit again: as the engine's hash of the same file, the previewed revision.
      await page.keyboard.press("Control+y");
      await noteWithin(page, false, 1000, "Redo back to the edit the preview was made from");
      const r2 = await page.evaluate(() => window.__rwPreview.timelineRevision());
      assert(r2 === r1, `after Redo the edit is at revision ${r2}, not the previewed ${r1}`);
      assert((await page.evaluate(() => JSON.stringify(window.__rwPreview.timeline()))) === previewed, "Redo did not bring back the previewed edit");
      const v = await video(page);
      assert(v.playing, "the preview stopped on Redo");
      assert(errors.length === 0, errors.join(" | "));
      return `preview made at revision ${r1}; Undo to ${r0} showed the note; Redo to ${r1} again took it away within 1 s while the preview played at ${v.t.toFixed(2)} s`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the chat's change undone in the Edit dock: the note goes within 1 s`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await preview(page, 1);
      const r0 = await page.evaluate(() => window.__rwPreview.timelineRevision());
      await chatWrites(page, await edit(page, 2, 4), 2);
      await noteWithin(page, true, 1000, "the chat's 4 s edit");
      // The dock's own Undo button, a real click: the chat's change is Undo's newest step (the engine kept the edit
      // from before it), so the button is there for it, not only Ctrl+Z.
      const undoButton = page.locator('[data-dock="edit"] button[aria-label^="Undo (Ctrl+Z)"]');
      await page.waitForTimeout(300);
      assert(await undoButton.isEnabled(), "the Edit dock's Undo is disabled after the chat's change, though Ctrl+Z takes it back");
      await undoButton.click({ timeout: 3000 });
      await noteWithin(page, false, 1000, "Undo of the chat's change");
      const r1 = await page.evaluate(() => window.__rwPreview.timelineRevision());
      assert(r1 === r0, `after Undo the edit is at revision ${r1}, not the previewed ${r0}`);
      const v = await video(page);
      assert(v.playing, "the preview stopped on Undo");
      assert(errors.length === 0, errors.join(" | "));
      return `the chat's change undone: note gone within 1 s, revision ${r0} again, preview playing at ${v.t.toFixed(2)} s`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: in the smallest window (960 x 1064) the note sits inside the stage, clear of the job, the scene's name and pinned notes, and its button takes a real click`, async () => {
    const { page, ctx, errors } = await open(theme, { width: 960, height: 1064 });
    try {
      await preview(page, 1);
      const before = (await renders(page)).length;
      await chatWrites(page, await edit(page, 2, 4), 2);
      await noteWithin(page, true, 1000, "the chat's 4 s edit, small window");
      const n = await note(page);
      await page.screenshot({ path: join(SHOTS, `stale-${theme}-960.png`) });
      assert(n.inside, `the note runs out of the stage: ${n.box}`);
      assert(n.clearOfOthers, `the note covers ${n.clashes}: ${n.box}`);
      assert(n.topmost, `something covers Preview again: ${n.box}`);
      await page.locator("[data-old-preview] button").click();
      await page.waitForFunction((n) => window.__rwPreview.timelineCalls().filter((c) => c.cmd === "timeline_render").length > n, before, { timeout: 3000 });
      await noteWithin(page, false, 5000, "Preview again, small window");
      assert(errors.length === 0, errors.join(" | "));
      return `"${n.text}" ${n.box}; Preview again rendered and the note went`;
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
