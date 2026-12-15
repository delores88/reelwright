// Headless checks of one playhead with another clip in the player, driven through the browser preview on a
// film made by its chats (?chats=1&clip=1), in RW_THEME (light by default; run it once more with RW_THEME=dark).
// The edit's preview is rendered into the player, then a clip that isn't the edit is picked in the Scenes dock and
// plays there instead. Moving the Edit dock's playhead (a ruler click, frame steps, a drag on the ruler, Home, Space)
// brings the edit's preview back into the player at that time: the Edit dock says the player shows its preview (its
// playhead's tooltip), the Scenes dock no longer marks the clip, the player's clock and the Edit dock's read the same,
// and the player's picture is at that time. 0.9.0 left the other clip in the player, so the two
// playheads came apart (state/edit.ts seekEdit moved the player only while it already showed the preview).
// Two clips are dropped on the Assets dock first, so the Scenes dock lists them as work files. With ?madeurls=1
// (preview/tray.ts) each plays from an address of its own, as files do in the app, so the player loads the preview
// afresh when it comes back; an app/src without that switch serves them all from one address, and the checks hold.
// A screenshot of each theme goes to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/oneplayhead.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "oneplayhead");
const THEME = process.env.RW_THEME || "light";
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
/** One of the edit's frames (30 fps). */
const FRAME = 1 / 30;
/** A clock's reading (hh:mm:ss:ff at the edit's 30 fps) in seconds. */
const sec = (tc) => {
  const [h, m, s, f] = tc.split(":").map(Number);
  return (h * 60 + m) * 60 + s + f / 30;
};

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
await ctx.addInitScript((t) => {
  const docks = ["scenes", "assets"];
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "manual", onboarded: true, open: { auto: docks, manual: docks } }));
}, THEME);
const page = await ctx.newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
// Every clip is the 12 s test clip (app/public's copy is git-ignored), served with byte ranges as the app serves media,
// so the player can seek in it and its picture's time can be checked. Its address may carry ?made=... (above).
const bytes = readFileSync(CLIP);
await page.route(/\/preview-clip\.mp4(\?.*)?$/, (route) => {
  const m = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
  // The browser drops a range request it no longer wants (a seek moved on); serving it then fails, and isn't a fault.
  if (!m) return route.fulfill({ status: 200, body: bytes, contentType: "video/mp4", headers: { "accept-ranges": "bytes" } }).catch(() => {});
  const [from, to] = [Number(m[1]), m[2] ? Number(m[2]) : bytes.length - 1];
  return route.fulfill({ status: 206, body: bytes.subarray(from, to + 1), contentType: "video/mp4", headers: { "accept-ranges": "bytes", "content-range": `bytes ${from}-${to}/${bytes.length}` } }).catch(() => {});
});
await page.goto(`${URL0}?chats=1&clip=1&madeurls=1`);
await page.waitForSelector("[data-asset-bin]", { timeout: 30000 });
assert((await page.evaluate(() => document.documentElement.classList.contains("dark"))) === (THEME === "dark"), `the ${THEME} theme did not apply`);
// The film is ready once its chat's clip is in the player (2.5 s in, state/finish.ts).
await page.waitForFunction(() => (document.querySelector(".stage video")?.readyState ?? 0) >= 2, null, { timeout: 30000 });
// Two clips on the bin, as the browser drops them (tests/assets.e2e.mjs).
await page.evaluate(() => {
  const dt = new DataTransfer();
  for (const name of ["one.mp4", "two.mp4"]) dt.items.add(new File([new Uint8Array(4096)], name, { type: "video/mp4" }));
  const bin = document.querySelector("[data-asset-bin]");
  for (const type of ["dragenter", "dragover", "drop"]) bin.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
});
await page.waitForFunction(() => /Work files \(2\)/.test(document.querySelector(".sclips .sclip.work")?.textContent ?? ""), null, { timeout: 20000 });
await page.locator(".sclips .sclip.work").click();
const row = (name) => page.locator(".sclips .sclip:not(.work)", { hasText: name }).first();
await row("one.mp4").waitFor({ timeout: 5000 });
// The Edit dock, from the Panels menu.
await page.locator('button[data-menu="Panels"]').click();
await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Edit timeline" }).first().click();
await page.waitForSelector('[data-item="clip-1"]', { timeout: 10000 });

/* ------------------------------------------------------------ what the page shows */

/**
 * What the Edit dock says the player shows (its playhead's tooltip: the player's own label is under the sample film's
 * job while that runs), the player's clock and length, its video, the Edit dock's clock, and the Scenes dock's clip on.
 */
const state = () =>
  page.evaluate(() => {
    const v = document.querySelector(".stage video");
    const [now, of] = (document.querySelector(".pbar .tc")?.textContent ?? "").split("/").map((s) => s.trim());
    const corner = document.querySelector(".edcorner");
    return {
      label: corner?.getAttribute("title") || corner?.getAttribute("data-tip") || "",
      src: v?.getAttribute("src") ?? "",
      player: now ?? "",
      length: of ?? "",
      edit: document.querySelector(".edcorner .num")?.textContent?.trim() ?? "",
      t: v?.currentTime ?? -1,
      paused: v?.paused ?? true,
      ready: v?.readyState ?? 0,
      on: document.querySelector(".sclips .sclip.on")?.textContent ?? "",
    };
  });
const onPreview = () => {
  const c = document.querySelector(".edcorner");
  return /shows this edit's preview/.test(c?.getAttribute("title") || c?.getAttribute("data-tip") || "") && !document.querySelector(".sclips .sclip.on");
};
const keysToEdit = () => page.locator(".edtl").focus();
const ruler = async () => {
  const b = await page.locator(".edruler").first().boundingBox();
  assert(b, "the Edit dock's ruler is not on screen");
  return b;
};
async function drag(x0, y0, x1, y1, steps = 12) {
  await page.mouse.move(x0, y0);
  await page.mouse.down();
  for (let i = 1; i <= steps; i++) await page.mouse.move(x0 + ((x1 - x0) * i) / steps, y0 + ((y1 - y0) * i) / steps);
  await page.mouse.up();
}

/** A clip picked in the Scenes dock: it's in the player instead of the edit's preview, and playing (its own start). */
async function pick(name) {
  await row(name).click();
  await page.waitForFunction(
    (name) => {
      const c = document.querySelector(".edcorner");
      return document.querySelector(".sclips .sclip.on")?.textContent?.includes(name) && !/shows this edit's preview/.test(c?.getAttribute("title") || c?.getAttribute("data-tip") || "");
    },
    name,
    { timeout: 5000 },
  );
  await page.waitForFunction(() => {
    const v = document.querySelector(".stage video");
    return !!v && !v.paused && v.currentTime > 0.2;
  }, null, { timeout: 8000 });
  const s = await state();
  return `${name} playing at ${s.t.toFixed(2)} s (${s.src})`;
}

/**
 * After a move of the Edit dock's playhead: the edit's preview is back in the player, paused, and the player's clock,
 * the Edit dock's and the picture's time agree, and stay so. The time, in seconds.
 */
async function back(what) {
  await page.waitForFunction(onPreview, null, { timeout: 5000 }).catch(async () => {
    const s = await state();
    throw new Error(`${what}: the edit's preview didn't come back into the player; it shows ${s.on || s.src} at ${s.player}, the Edit dock's playhead at ${s.edit} ("${s.label}")`);
  });
  await page.waitForFunction(() => (document.querySelector(".stage video")?.readyState ?? 0) >= 2, null, { timeout: 5000 });
  await page.waitForTimeout(300);
  const a = await state();
  assert(a.player === a.edit, `${what}: the Edit dock's playhead is at ${a.edit}, the player's at ${a.player} (of ${a.length})`);
  assert(!/made=/.test(a.src), `${what}: the player's video is still ${a.src}`);
  assert(a.paused, `${what}: the preview came back playing`);
  assert(Math.abs(a.t - sec(a.edit)) <= FRAME + 1e-6, `${what}: the preview's picture is at ${a.t.toFixed(3)} s, the playheads at ${a.edit}`);
  await page.waitForTimeout(500);
  const b = await state();
  assert(b.player === a.player && b.edit === a.edit && Math.abs(b.t - a.t) < 1e-3, `${what}: it didn't stay put (${a.edit} then ${b.edit}, the player ${a.player} then ${b.player})`);
  return sec(a.edit);
}

/* ------------------------------------------------------------ the checks */

const seen = [];
await check(`${THEME}: the edit's preview plays in the player, then a clip picked in the Scenes dock takes its place`, async () => {
  await page.locator(".edprev").click();
  await page.waitForFunction(onPreview, null, { timeout: 15000 });
  // Its own start, then K in the Edit dock stops it.
  await page.waitForTimeout(700);
  await keysToEdit();
  await page.keyboard.press("k");
  await page.waitForFunction(() => document.querySelector(".stage video")?.paused, null, { timeout: 5000 });
  const p = await state();
  assert(p.player === p.edit, `with the preview in the player, the Edit dock reads ${p.edit} and the player ${p.player}`);
  const note = await pick("one.mp4");
  const s = await state();
  assert(!/shows this edit's preview/.test(s.label), `the Edit dock still says "${s.label}"`);
  return `preview at ${p.edit} (${p.src}); then ${note}, the Edit dock saying "${s.label}"`;
});

await check(`${THEME}: a click on the Edit dock's ruler brings the edit's preview back, paused at that time`, async () => {
  const r = await ruler();
  await page.mouse.click(r.x + r.width * 0.1, r.y + 14);
  const t = await back("a ruler click with another clip in the player");
  assert(t > 2, `a click 10% along the ruler left the playheads at ${t} s`);
  seen.push(`ruler click → ${t.toFixed(2)} s`);
  return `both at ${t.toFixed(3)} s`;
});

await check(`${THEME}: frame steps in the Edit dock (Right, Right) bring it back two frames on`, async () => {
  const from = sec((await state()).edit);
  await pick("two.mp4");
  await keysToEdit();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  const t = await back("two frame steps with another clip in the player");
  assert(Math.abs(t - (from + 2 * FRAME)) < 1e-3, `two frame steps from ${from.toFixed(3)} s put the playheads at ${t.toFixed(3)} s`);
  seen.push(`→→ ${t.toFixed(3)} s`);
  return `${from.toFixed(3)} s → ${t.toFixed(3)} s`;
});

await check(`${THEME}: a drag along the Edit dock's ruler brings it back where the drag ends`, async () => {
  const from = sec((await state()).edit);
  await pick("one.mp4");
  const r = await ruler();
  await drag(r.x + r.width * 0.05, r.y + 14, r.x + r.width * 0.15, r.y + 14, 16);
  const t = await back("a drag on the ruler with another clip in the player");
  assert(t > from + 1, `after a drag to 15% of the ruler the playheads are at ${t.toFixed(2)} s, from ${from.toFixed(2)} s`);
  seen.push(`drag → ${t.toFixed(2)} s`);
  return `${from.toFixed(2)} s → ${t.toFixed(2)} s`;
});

await check(`${THEME}: Home in the Edit dock brings it back at the start`, async () => {
  await pick("two.mp4");
  await keysToEdit();
  await page.keyboard.press("Home");
  const t = await back("Home with another clip in the player");
  assert(t === 0, `Home put the playheads at ${t} s`);
  seen.push("Home → 0");
  return "both at 00:00:00:00";
});

await check(`${THEME}: Space in the Edit dock brings it back at the playhead and plays it there, the two playheads together`, async () => {
  // The Edit dock's playhead 10% along first (the preview is in the player after Home), so the play starts mid-edit.
  const r = await ruler();
  await page.mouse.click(r.x + r.width * 0.1, r.y + 14);
  await page.waitForTimeout(300);
  const from = sec((await state()).edit);
  await pick("one.mp4");
  await keysToEdit();
  await page.keyboard.press("Space");
  // The Edit dock's playhead says "Playing" while it plays: the clip is off the Scenes dock, and the player's video plays.
  const playingPreview = () => {
    const v = document.querySelector(".stage video");
    return !document.querySelector(".sclips .sclip.on") && !!v && !/made=/.test(v.getAttribute("src") ?? "") && !v.paused;
  };
  await page.waitForFunction(playingPreview, null, { timeout: 5000 }).catch(async () => {
    const s = await state();
    throw new Error(`Space: the edit's preview didn't come back into the player; it shows ${s.on || s.src} at ${s.player}, the Edit dock's playhead at ${s.edit}`);
  });
  await page.waitForTimeout(1200);
  const p = await state();
  assert(!p.paused, `Space brought the preview back but it isn't playing (at ${p.player})`);
  await page.keyboard.press("k");
  await page.waitForFunction(() => document.querySelector(".stage video")?.paused, null, { timeout: 5000 });
  await page.waitForFunction(onPreview, null, { timeout: 5000 });
  await page.waitForTimeout(300);
  const s = await state();
  assert(s.player === s.edit, `after playing, the Edit dock's playhead is at ${s.edit}, the player's at ${s.player}`);
  const t = sec(s.edit);
  assert(t > from + 0.5 && t < from + 3, `Space from ${from.toFixed(2)} s played to ${t.toFixed(2)} s (it should play on from where the Edit dock's playhead was)`);
  assert(Math.abs(s.t - t) <= FRAME + 1e-6, `the picture is at ${s.t.toFixed(3)} s, the playheads at ${s.edit}`);
  seen.push(`Space from ${from.toFixed(2)} s played to ${t.toFixed(2)} s`);
  return `played from ${from.toFixed(2)} s to ${t.toFixed(2)} s, both playheads there`;
});

/** J or L in the Edit dock with a clip from the Scenes dock in the player: the edit's preview comes back at the Edit dock's
 * playhead and plays that way; K stops it with the two playheads together. Returns [from, to] in seconds. */
async function shuttleBack(key, clip, slowMeta = false) {
  const from = sec((await state()).edit);
  await pick(clip);
  // slowMeta: the preview's loadedmetadata event reaches the player 150 ms after its readyState says it has metadata.
  // Windows has that gap too, shorter (a frame or so, about one time in four here): a player that reads the video's
  // time in it takes 0 for the playhead, and the preview plays from the start.
  if (slowMeta)
    await page.evaluate(() => {
      const v = document.querySelector(".stage video");
      const hold = (e) => {
        if (!e.isTrusted) return;
        e.stopImmediatePropagation();
        v.removeEventListener("loadedmetadata", hold, true);
        setTimeout(() => v.dispatchEvent(new Event("loadedmetadata")), 150);
      };
      v.addEventListener("loadedmetadata", hold, true);
    });
  await keysToEdit();
  await page.keyboard.press(key);
  // Back in the player (J plays backwards by stepping a paused video, so only where it plays from is checked here).
  await page.waitForFunction(() => {
    const v = document.querySelector(".stage video");
    return !document.querySelector(".sclips .sclip.on") && !!v && !/made=/.test(v.getAttribute("src") ?? "");
  }, null, { timeout: 5000 }).catch(async () => {
    const s = await state();
    throw new Error(`${key.toUpperCase()}: the edit's preview didn't come back into the player; it shows ${s.on || s.src} at ${s.player}, the Edit dock's playhead at ${s.edit}`);
  });
  await page.waitForTimeout(1200);
  await page.keyboard.press("k");
  await page.waitForFunction(onPreview, null, { timeout: 5000 });
  await page.waitForTimeout(400);
  const s = await state();
  assert(s.player === s.edit, `${key.toUpperCase()} then K: the Edit dock's playhead is at ${s.edit}, the player's at ${s.player}`);
  assert(s.paused, `${key.toUpperCase()} then K: the preview is still playing`);
  const t = sec(s.edit);
  assert(Math.abs(s.t - t) <= FRAME + 1e-6, `${key.toUpperCase()} then K: the picture is at ${s.t.toFixed(3)} s, the playheads at ${s.edit}`);
  return [from, t];
}

await check(`${THEME}: L in the Edit dock brings it back and plays it on from the Edit dock's playhead; K stops it, the two playheads together`, async () => {
  const [from, t] = await shuttleBack("l", "two.mp4");
  assert(t > from + 0.5 && t < from + 4, `L from ${from.toFixed(2)} s played to ${t.toFixed(2)} s`);
  seen.push(`L from ${from.toFixed(2)} s to ${t.toFixed(2)} s`);
  return `${from.toFixed(2)} s → ${t.toFixed(2)} s`;
});

await check(`${THEME}: L with the preview's file slow to say it's read still plays on from the Edit dock's playhead, not from 0`, async () => {
  const [from, t] = await shuttleBack("l", "one.mp4", true);
  assert(t > from + 0.5 && t < from + 4, `L from ${from.toFixed(2)} s played to ${t.toFixed(2)} s`);
  seen.push(`L (slow file) from ${from.toFixed(2)} s to ${t.toFixed(2)} s`);
  return `${from.toFixed(2)} s → ${t.toFixed(2)} s`;
});

await check(`${THEME}: J in the Edit dock brings it back and plays it backwards from the Edit dock's playhead; K stops it, the two playheads together`, async () => {
  const [from, t] = await shuttleBack("j", "one.mp4");
  assert(t < from - 0.05 && t > from - 4, `J from ${from.toFixed(2)} s went to ${t.toFixed(2)} s`);
  seen.push(`J from ${from.toFixed(2)} s to ${t.toFixed(2)} s`);
  return `${from.toFixed(2)} s → ${t.toFixed(2)} s`;
});

await check(`${THEME}: past the (12 s) preview's end, the Edit dock's playhead stays where it was put and the player holds the preview's last frame`, async () => {
  await pick("two.mp4");
  const r = await ruler();
  await page.mouse.click(r.x + r.width * 0.5, r.y + 14);
  await page.waitForFunction(onPreview, null, { timeout: 5000 }).catch(async () => {
    const s = await state();
    throw new Error(`a ruler click past the preview's end: the edit's preview didn't come back; the player shows ${s.on || s.src}`);
  });
  await page.waitForFunction(() => (document.querySelector(".stage video")?.readyState ?? 0) >= 1, null, { timeout: 5000 });
  await page.waitForTimeout(600);
  const s = await state();
  assert(sec(s.edit) > sec(s.length) + 1, `a ruler click halfway along put the Edit dock's playhead at ${s.edit} (the preview is ${s.length} long)`);
  assert(Math.abs(sec(s.player) - sec(s.length)) <= FRAME + 1e-6, `the player is at ${s.player}, not its end ${s.length}`);
  assert(s.paused && !/made=/.test(s.src), `the player is ${s.paused ? "paused" : "playing"}, its video ${s.src}`);
  seen.push(`past the end: Edit ${s.edit}, the player held at ${s.player} of ${s.length}`);
  await page.screenshot({ path: join(SHOTS, `one-playhead-other-clip-${THEME}.png`) });
  assert(errors.length === 0, errors.join(" | "));
  return `the Edit dock at ${s.edit}, the player at ${s.player} of ${s.length}`;
});

await ctx.close();

/* ------------------------------------------------------------ a Scenes film */

// A film made from a script (the preview's sample film, its scenes in the player), with the Edit dock. When the player
// shows something that isn't this film's edit preview (here another film's clip, as after a visit to a film made by its
// chats: the player's clip is that film's, so this film's scenes play), a move of the Edit dock's playhead brings the
// edit's preview back as in a film made by its chats.
{
  const sctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await sctx.addInitScript((t) => {
    const docks = ["scenes", "edit"];
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "manual", onboarded: true, open: { auto: docks, manual: docks } }));
  }, THEME);
  const sp = await sctx.newPage();
  sp.on("pageerror", (e) => errors.push(String(e)));
  await sp.route(/\/preview-clip\.mp4(\?.*)?$/, (route) => {
    const m = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
    if (!m) return route.fulfill({ status: 200, body: bytes, contentType: "video/mp4", headers: { "accept-ranges": "bytes" } }).catch(() => {});
    const [from, to] = [Number(m[1]), m[2] ? Number(m[2]) : bytes.length - 1];
    return route.fulfill({ status: 206, body: bytes.subarray(from, to + 1), contentType: "video/mp4", headers: { "accept-ranges": "bytes", "content-range": `bytes ${from}-${to}/${bytes.length}` } }).catch(() => {});
  });
  await sp.goto(URL0);
  await sp.waitForSelector(".edtl", { timeout: 30000 });
  const look = () =>
    sp.evaluate(() => {
      const v = document.querySelector(".stage video");
      const c = document.querySelector(".edcorner");
      return {
        label: c?.getAttribute("title") || c?.getAttribute("data-tip") || "",
        player: (document.querySelector(".pbar .tc")?.textContent ?? "").split("/")[0].trim(),
        edit: document.querySelector(".edcorner .num")?.textContent?.trim() ?? "",
        t: v?.currentTime ?? -1,
        paused: v?.paused ?? true,
        ready: v?.readyState ?? 0,
        scenes: document.querySelectorAll(".scenes, .chapters, .strip .seg").length,
      };
    });
  const sOnPreview = () => {
    const c = document.querySelector(".edcorner");
    return /shows this edit's preview/.test(c?.getAttribute("title") || c?.getAttribute("data-tip") || "");
  };
  /** The player shows another film's clip (so this film's scenes play), as after a visit to a film made by its chats. */
  const away = async () => {
    await sp.evaluate(async () => {
      // The app's own copy of the module (the dev server adds ?t=... to one changed since it started).
      const url = performance.getEntriesByType("resource").map((e) => e.name).find((n) => /\/src\/studio\/player-state\.ts(\?|$)/.test(n));
      const m = await import(url ?? "/src/studio/player-state.ts");
      m.stop();
      m.setSessionClip({ film: "C:\\Other\\Made by its chats", path: "out/other.mp4", title: "other.mp4", url: "/preview-clip.mp4?made=other" });
      m.refreshSource();
    });
    await sp.waitForFunction((re) => !new RegExp(re).test((document.querySelector(".edcorner")?.getAttribute("title") || document.querySelector(".edcorner")?.getAttribute("data-tip") || "")), "shows this edit's preview|Playing", { timeout: 5000 });
  };
  const sRuler = async () => {
    const b = await sp.locator(".edruler").first().boundingBox();
    assert(b, "the Edit dock's ruler is not on screen");
    return b;
  };
  await check(`${THEME}: a Scenes film: with its scenes in the player, a click on the Edit dock's ruler brings the edit's preview back, paused, the playheads together`, async () => {
    await sp.locator(".edprev").click();
    await sp.waitForFunction(() => (document.querySelector(".stage video")?.readyState ?? 0) >= 2, null, { timeout: 15000 });
    await sp.locator(".edtl").focus();
    await sp.keyboard.press("k");
    await away();
    const r = await sRuler();
    await sp.mouse.click(r.x + r.width * 0.12, r.y + 14);
    await sp.waitForFunction(sOnPreview, null, { timeout: 5000 }).catch(async () => {
      const s = await look();
      throw new Error(`the edit's preview didn't come back: the Edit dock says "${s.label}", the player at ${s.player}, the Edit dock at ${s.edit}`);
    });
    await sp.waitForFunction(() => (document.querySelector(".stage video")?.readyState ?? 0) >= 2, null, { timeout: 5000 });
    await sp.waitForTimeout(400);
    const s = await look();
    assert(s.player === s.edit, `the Edit dock's playhead is at ${s.edit}, the player's at ${s.player}`);
    assert(s.paused, "the preview came back playing");
    assert(Math.abs(s.t - sec(s.edit)) <= FRAME + 1e-6, `the picture is at ${s.t.toFixed(3)} s, the playheads at ${s.edit}`);
    assert(sec(s.edit) > 2, `a click 12% along the ruler left the playheads at ${s.edit}`);
    seen.push(`Scenes film ruler click → ${s.edit}`);
    return `both at ${s.edit}`;
  });
  await check(`${THEME}: a Scenes film: J in the Edit dock with its scenes in the player brings the preview back and plays it backwards; K stops it, the playheads together`, async () => {
    const from = sec((await look()).edit);
    await away();
    await sp.locator(".edtl").focus();
    await sp.keyboard.press("j");
    await sp.waitForFunction((re) => new RegExp(re).test((document.querySelector(".edcorner")?.getAttribute("title") || document.querySelector(".edcorner")?.getAttribute("data-tip") || "")), "shows this edit's preview|Playing", { timeout: 5000 });
    await sp.waitForTimeout(1200);
    await sp.keyboard.press("k");
    await sp.waitForFunction(sOnPreview, null, { timeout: 5000 });
    await sp.waitForTimeout(400);
    const s = await look();
    assert(s.player === s.edit, `J then K: the Edit dock's playhead is at ${s.edit}, the player's at ${s.player}`);
    const t = sec(s.edit);
    assert(t < from - 0.05, `J from ${from.toFixed(2)} s went to ${t.toFixed(2)} s`);
    assert(Math.abs(s.t - t) <= FRAME + 1e-6, `the picture is at ${s.t.toFixed(3)} s, the playheads at ${s.edit}`);
    await sp.screenshot({ path: join(SHOTS, `one-playhead-scenes-film-${THEME}.png`) });
    assert(errors.length === 0, errors.join(" | "));
    seen.push(`Scenes film J ${from.toFixed(2)} → ${t.toFixed(2)} s`);
    return `${from.toFixed(2)} s → ${t.toFixed(2)} s`;
  });
  await sctx.close();
}
await browser.close();
console.log(`\n${seen.join("; ")}`);
console.log(`${results.filter((r) => r.ok).length}/${results.length} passed (${THEME}). Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
