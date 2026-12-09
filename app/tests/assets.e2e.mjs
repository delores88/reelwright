// Headless checks that files dropped on the Assets dock reach the other docks at once (0.8.0), driven
// through the browser preview on a film made by its chats (?chats=1&clip=1):
// - a clip dropped on the bin shows in the Scenes dock's work files and plays from there, and a .cube
//   LUT shows in the Look dock's LUT list, without the bin's refresh button;
// - the bin sends rw-assets-changed once per drop, and the film's files are read again on it;
// - a dropped file is listed once in the Assets dock (in the bin, not again under "Made in this film");
// - removing the LUT from the bin takes it out of the LUT list;
// - an original a chat deleted or replaced outside the app is listed under the bin, Put back returns it
//   (the replacement stays, renamed), and Let it go asks first, then stops listing it (rw_core::originals).
// The drop is a drop event on the bin carrying the files, as the browser sends it; the preview's mock
// of the film engine (preview/tray.ts) adds them and lists them as harness_artifacts does.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/assets.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: none saved, so dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "assets");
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
const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
// No theme saved: a first run, which opens dark. RW_THEME=light|dark picks one.
await page.addInitScript((theme) => {
  const docks = ["scenes", "assets", "look"];
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "manual", onboarded: true, open: { auto: docks, manual: docks } }));
  window.__heard = [];
  window.addEventListener("rw-assets-changed", (e) => window.__heard.push(e.detail?.path));
}, process.env.RW_THEME ?? null);
await page.goto(URL0 + "?chats=1&clip=1");

// The LUT group may be folded, so the options are read by their text, not as drawn.
const luts = () => page.locator('select[aria-label="LUT"] option').evaluateAll((els) => els.map((e) => e.textContent));
const binNames = () => page.locator("[data-asset-bin] .arow[data-asset] b").allInnerTexts();
const made = () => page.locator("[data-made] [data-made-file]").evaluateAll((els) => els.map((e) => e.getAttribute("data-made-file")));
const heard = () => page.evaluate(() => window.__heard.slice());
const reads = async (path) => (await page.evaluate(() => window.__rwPreview.tray().calls)).filter((c) => c.cmd === "harness_artifacts" && c.args.path === path).length;
/** Drop files on the bin: a drop event carrying them, as the browser sends one. */
const drop = (files) =>
  page.evaluate((files) => {
    const dt = new DataTransfer();
    for (const f of files) dt.items.add(new File([new Uint8Array(f.bytes)], f.name, { type: f.type }));
    const bin = document.querySelector("[data-asset-bin]");
    for (const type of ["dragenter", "dragover", "drop"]) bin.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
  }, files);

await check("the film opens with the Scenes, Assets and Look docks; the LUT list has only the film's own LUT", async () => {
  await page.waitForSelector("[data-asset-bin]", { timeout: 30000 });
  // The preview's film plays a clip its chat made, and has a LUT, after 2.5 s (state/finish.ts).
  await page.waitForFunction(() => [...document.querySelectorAll('select[aria-label="LUT"] option')].some((o) => o.textContent === "teal-and-orange.cube"), null, { timeout: 15000 });
  const l = await luts();
  assert(JSON.stringify(l) === JSON.stringify(["None", "teal-and-orange.cube"]), `LUT list: ${l}`);
  assert(!(await binNames()).some((n) => /look\.mp4|swap\.cube/.test(n)), "the dropped files are there before the drop");
  assert((await page.locator(".sclips .sclip.work").count()) === 0, "work files before the drop");
  return `LUT list ${l.join(", ")}; no work files`;
});

let film = "";
await check("drop a clip and a .cube on the bin: the Scenes dock and the LUT list have them, without the refresh button", async () => {
  await drop([
    { name: "look.mp4", type: "video/mp4", bytes: 4096 },
    { name: "swap.cube", type: "", bytes: 120 },
  ]);
  await page.waitForFunction(() => window.__heard.length > 0, null, { timeout: 5000 });
  const h = await heard();
  assert(h.length === 1 && h[0], `rw-assets-changed: ${JSON.stringify(h)} (one per drop, with the film's path)`);
  film = h[0];
  // The LUT list gains the dropped LUT.
  await page.waitForFunction(() => [...document.querySelectorAll('select[aria-label="LUT"] option')].some((o) => o.textContent === "swap.cube"), null, { timeout: 5000 });
  // The Scenes dock gains the clip as a work file; the .cube is not a clip.
  const work = page.locator(".sclips .sclip.work");
  await work.waitFor({ timeout: 5000 });
  const label = await work.innerText();
  assert(/Work files \(1\)/.test(label), `Scenes toggle: ${label}`);
  await work.click();
  const row = page.locator(".sclips .sclip", { hasText: "look.mp4" });
  await row.waitFor();
  assert((await page.locator(".sclips .sclip", { hasText: "swap.cube" }).count()) === 0, "the LUT is listed as a clip");
  // Clicking it plays it in the player (the preview plays its sample clip for it).
  await row.click();
  await page.waitForFunction(() => document.querySelector(".sclips .sclip.on")?.textContent?.includes("look.mp4"), null, { timeout: 5000 });
  const src = await page.evaluate(() => document.querySelector("video")?.currentSrc ?? "");
  assert(/preview-clip\.mp4/.test(src), `the player's video is ${src}`);
  assert((await reads(film)) >= 2, "the film's files were not read again after the drop");
  return `heard once for ${film.split(/[\\/]/).pop()}; LUT list ${(await luts()).join(", ")}; Scenes: ${label.split("\n")[0]}, look.mp4 plays`;
});

await check("a film clip in the player keeps the film's 60 frames a second (only an edit's preview counts at the edit's rate)", async () => {
  const video = () => page.evaluate(() => {
    const v = [...document.querySelectorAll("video")].find((x) => x.src.includes("preview-clip.mp4"));
    return v ? { paused: v.paused, t: v.currentTime } : null;
  });
  if (!(await video())?.paused) await page.locator(".pbar button.playb").click();
  await page.waitForFunction(() => [...document.querySelectorAll("video")].find((x) => x.src.includes("preview-clip.mp4"))?.paused, null, { timeout: 5000 });
  await page.locator('.pbar button[aria-label^="Go to start"]').click();
  const fwd = page.locator('.pbar button[aria-label^="Forward one frame"]');
  for (let i = 0; i < 3; i++) await fwd.click();
  await page.waitForTimeout(200);
  const tc = (await page.locator(".pbar .tc").innerText()).split("/")[0].trim();
  const v = await video();
  assert(tc === "00:00:00:03", `three frames on, the transport says ${tc}`);
  // The video reports the time of the frame it shows (the sample clip is 30 fps): 3/60 s is
  // within one of its frames, and three edit-rate steps (0.1 s) are not.
  assert(Math.abs(v.t - 3 / 60) < 0.03, `the picture is at ${v.t} s, not 3/60 s`);
  return `three frames on: ${tc}, the picture at ${v.t.toFixed(3)} s`;
});

await check("the Assets dock lists each dropped file once, in the bin", async () => {
  const names = await binNames();
  assert(names.includes("look.mp4") && names.includes("swap.cube"), `bin: ${names}`);
  const m = await made();
  assert(!m.includes("assets/look.mp4") && !m.includes("assets/swap.cube"), `listed again under Made in this film: ${m}`);
  return `bin: ${names.join(", ")}; Made in this film: ${m.join(", ") || "nothing else"}`;
});

await check("remove the LUT from the bin: it leaves the LUT list", async () => {
  const n0 = (await heard()).length;
  assert((await luts()).includes("swap.cube"), "swap.cube is not in the LUT list before the removal");
  await page.locator(`[data-asset-bin] .arow[data-asset="assets/swap.cube"] button[aria-label="Remove from the film's assets"]`).click();
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  await page.waitForFunction(() => ![...document.querySelectorAll('select[aria-label="LUT"] option')].some((o) => o.textContent === "swap.cube"), null, { timeout: 5000 });
  assert((await heard()).length === n0 + 1, "no rw-assets-changed for the removal");
  const l = await luts();
  assert(JSON.stringify(l) === JSON.stringify(["None", "teal-and-orange.cube"]), `LUT list: ${l}`);
  return `LUT list back to ${l.join(", ")}`;
});

await check("a chat deletes one original and replaces another: the bin lists both, and Put back returns them", async () => {
  await drop([{ name: "take.wav", type: "audio/wav", bytes: 2048 }]);
  await page.locator('[data-asset-bin] .arow[data-asset="assets/take.wav"]').waitFor({ timeout: 5000 });
  const tip = await page.locator('[data-asset-bin] .arow[data-asset="assets/take.wav"]').getAttribute("data-tip");
  assert(/Read-only, so a chat can't write over it/.test(tip ?? ""), `row tooltip: ${tip}`);
  await page.evaluate((film) => {
    window.__rwPreview.outsideChange(film, "assets/look.mp4", "deleted");
    window.__rwPreview.outsideChange(film, "assets/take.wav", "changed");
  }, film);
  // What the user does after a chat ran: look at the folder again.
  await page.locator(`button[aria-label="Look at the assets folder again"]`).click();
  const rows = page.locator("[data-kept] [data-kept-file]");
  await page.waitForFunction(() => document.querySelectorAll("[data-kept] [data-kept-file]").length === 2, null, { timeout: 5000 });
  const listed = await rows.evaluateAll((els) => els.map((e) => `${e.getAttribute("data-kept-file")}=${e.getAttribute("data-state")}: ${e.querySelector("small").textContent}`));
  assert(/look\.mp4=deleted: Deleted/.test(listed.join("|")) && /take\.wav=changed: Replaced by another file/.test(listed.join("|")), `listed: ${listed}`);
  assert(!(await binNames()).includes("look.mp4"), "the deleted clip is still in the bin");
  // No red: the block's text and buttons use the app's ordinary colours.
  const reds = await page.evaluate(() => [...document.querySelectorAll("[data-kept], [data-kept] *")].flatMap((e) => {
    const cs = getComputedStyle(e);
    return [cs.color, cs.backgroundColor, cs.borderTopColor].filter((c) => {
      const m = c.match(/\d+(\.\d+)?/g)?.map(Number) ?? [];
      return m.length >= 3 && (m[3] ?? 1) > 0.1 && m[0] > 140 && m[0] > 2 * m[1] && m[0] > 2 * m[2];
    });
  }));
  assert(reds.length === 0, `red in the block: ${reds}`);
  // Above the bin's list, where it is seen without scrolling.
  const above = await page.evaluate(() => document.querySelector("[data-kept]").getBoundingClientRect().top < document.querySelector("[data-asset-bin] .alist").getBoundingClientRect().top);
  assert(above, "the block is below the bin's list");
  await page.locator("[data-kept]").scrollIntoViewIfNeeded();
  await page.locator("[data-asset-bin]").screenshot({ path: join(SHOTS, "assets-originals.png") });

  const n0 = (await heard()).length;
  await page.locator('[data-kept-file="assets/look.mp4"] [data-put-back]').click();
  await page.waitForFunction(() => !document.querySelector('[data-kept-file="assets/look.mp4"]'), null, { timeout: 5000 });
  assert((await binNames()).includes("look.mp4"), `bin after Put back: ${await binNames()}`);
  assert((await heard()).length === n0 + 1, "no rw-assets-changed for Put back");
  await page.locator('[data-kept-file="assets/take.wav"] [data-put-back]').click();
  await page.waitForFunction(() => !document.querySelector("[data-kept]"), null, { timeout: 5000 });
  const names = await binNames();
  assert(names.includes("take.wav") && names.includes("take (changed).wav"), `bin after Put back: ${names}`);
  const sent = (await page.evaluate(() => window.__rwPreview.tray().calls)).filter((c) => c.cmd === "assets_original").map((c) => `${c.args.action} ${c.args.file}`);
  assert(JSON.stringify(sent) === JSON.stringify(["restore assets/look.mp4", "restore assets/take.wav"]), `sent: ${sent}`);
  return `listed ${listed.length}; bin now ${names.join(", ")}`;
});

await check("Let it go asks first; Keep it keeps the original listed, Let it go stops listing it", async () => {
  await page.evaluate((film) => window.__rwPreview.outsideChange(film, "assets/take (changed).wav", "deleted"), film);
  await page.locator(`button[aria-label="Look at the assets folder again"]`).click();
  const row = page.locator('[data-kept-file="assets/take (changed).wav"]');
  await row.waitFor({ timeout: 5000 });
  await row.locator("[data-let-go]").click();
  const dialog = page.getByText('Let "take (changed).wav" go?');
  await dialog.waitFor({ timeout: 5000 });
  const body = await page.getByText("It can't be put back after this.").innerText();
  await page.getByRole("button", { name: "Keep it", exact: true }).click();
  await page.waitForTimeout(200);
  assert((await row.count()) === 1, "Keep it let it go");
  assert(!(await page.evaluate(() => window.__rwPreview.tray().calls)).some((c) => c.cmd === "assets_original" && c.args.action === "forget"), "forget sent before the confirmation");
  await row.locator("[data-let-go]").click();
  await page.getByRole("button", { name: "Let it go", exact: true }).last().click();
  await page.waitForFunction(() => !document.querySelector("[data-kept]"), null, { timeout: 5000 });
  assert(!(await binNames()).includes("take (changed).wav"), "the let-go file is in the bin");
  return body.trim();
});

await check("in a short Assets dock (the app's first window, 1200x660, with Edit, Look and Mixer open) an original to put back comes first and its Put back can be clicked, with the work files below it", async () => {
  const p2 = await browser.newPage({ viewport: { width: 1200, height: 660 } });
  p2.on("pageerror", (e) => errors.push(String(e)));
  await p2.addInitScript((theme) => {
    const docks = ["director", "edit", "look", "mixer", "assets"];
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "auto", onboarded: true, open: { auto: docks, manual: docks } }));
    window.__heard = [];
    window.addEventListener("rw-assets-changed", (e) => window.__heard.push(e.detail?.path));
  }, process.env.RW_THEME ?? null);
  await p2.goto(URL0 + "?chats=1&clip=1");
  // On first run the row starts folded to its docks' headers when it doesn't fit beside the Edit band
  // under the picture (tests/layout.e2e.mjs): a click on the Assets dock's name opens it.
  await p2.locator('.dockrow [data-dock="assets"] .dh > span').first().click({ timeout: 30000 });
  await p2.waitForSelector(".dockrow:not(.folded)", { timeout: 2000 });
  await p2.waitForSelector("[data-asset-bin]");
  await p2.evaluate(() => {
    const dt = new DataTransfer();
    dt.items.add(new File([new Uint8Array(4096)], "keep.mp4", { type: "video/mp4" }));
    const bin = document.querySelector("[data-asset-bin]");
    for (const type of ["dragenter", "dragover", "drop"]) bin.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: dt }));
  });
  await p2.waitForFunction(() => window.__heard.length > 0, null, { timeout: 5000 });
  const path = await p2.evaluate(() => window.__heard[0]);
  await p2.evaluate((f) => window.__rwPreview.outsideChange(f, "assets/keep.mp4", "deleted"), path);
  await p2.locator(`button[aria-label="Look at the assets folder again"]`).click();
  const btn = p2.locator('[data-kept-file="assets/keep.mp4"] [data-put-back]');
  await btn.waitFor({ timeout: 5000 });
  const bin = await p2.locator("[data-asset-bin]").evaluate((el) => ({ h: Math.round(el.getBoundingClientRect().height), made: !!el.querySelector("[data-made-file]") }));
  assert(await p2.locator("[data-made-file]").count(), "the sample film lists no work files, so the check doesn't cover them");
  await btn.scrollIntoViewIfNeeded();
  const hit = await btn.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const x = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return x === el || el.contains(x) ? "" : `${x?.tagName.toLowerCase()}.${String(x?.className ?? "").trim().split(/\s+/).join(".")}`;
  });
  assert(!hit, `in a ${bin.h} px bin, Put back is under ${hit}`);
  assert(bin.made, "the work files are listed outside the bin's scrolling list, where they take the short dock's room");
  const order = await p2.evaluate(() => {
    const k = document.querySelector("[data-kept]").getBoundingClientRect().top;
    const rest = [...document.querySelectorAll("[data-asset-bin] .alist .arow")].map((r) => r.getBoundingClientRect().top);
    return rest.every((t) => t > k);
  });
  assert(order, "the original to put back isn't first in the bin");
  await p2.locator("[data-asset-bin]").evaluate((el) => (el.scrollTop = 0));
  await p2.locator(".dock:has([data-asset-bin])").first().screenshot({ path: join(SHOTS, `assets-short-${process.env.RW_THEME ?? "dark"}.png`) }).catch(() => p2.screenshot({ path: join(SHOTS, "assets-short.png") }));
  await btn.click();
  await p2.locator('[data-kept-file="assets/keep.mp4"]').waitFor({ state: "detached", timeout: 5000 });
  await p2.close();
  return `a ${bin.h} px bin: Put back clickable, the kept block first, the work files below`;
});

// 0.8.0: the bin's calls on a film take turns. Each `rw assets` call holds the film's lock and a call that finds it held
// is refused at once, so the bin's own read of the folder (the dock opening, a chat turn ending) used to keep out a
// file dropped at that moment: it was tried for about 3 s, then named in a 6 s notice only. The preview's engine holds
// the film the same way (window.__rwPreview.assetLock).
const THEME = process.env.RW_THEME ?? "dark";
const lockOf = () => page.evaluate(() => window.__rwPreview.tray());
const binShot = (name) => page.locator(".dock:has([data-asset-bin])").first().screenshot({ path: join(SHOTS, `${name}-${THEME}.png`) });
const listed = (name, timeout) =>
  page.waitForFunction((nm) => [...document.querySelectorAll("[data-asset-bin] .arow[data-asset] b")].some((b) => b.textContent === nm), name, { timeout });
const notices = () => page.evaluate(() => (window.__notices ?? []).slice());
await page.evaluate(() => {
  window.__notices = [];
  new MutationObserver(() => {
    const t = document.querySelector("footer.sb .notice")?.textContent?.trim();
    if (t && window.__notices.at(-1) !== t) window.__notices.push(t);
  }).observe(document.querySelector("footer.sb"), { childList: true, subtree: true, characterData: true });
});

await check("a file dropped while the bin reads the film's assets waits for that read, then lands", async () => {
  const hold = 4500;
  const before = await lockOf();
  const reads0 = before.calls.filter((c) => c.cmd === "assets_index").length;
  await page.evaluate((ms) => window.__rwPreview.assetLock({ holdReadMs: ms }), hold);
  try {
    await page.locator('button:is([data-tip="Look at the assets folder again"], [title="Look at the assets folder again"])').first().click();
    await page.waitForFunction((n) => window.__rwPreview.tray().calls.filter((c) => c.cmd === "assets_index").length > n, reads0, { timeout: 3000 });
    const t0 = Date.now();
    await drop([{ name: "held.png", type: "image/png", bytes: 300 }]);
    // While the read holds the film, the bin names the file it is adding.
    const adding = await page.locator("[data-asset-adding]").first().textContent({ timeout: 1500 }).catch(() => null);
    if (adding) await binShot("assets-adding");
    await listed("held.png", hold + 8000).catch(async () => {
      throw new Error(`held.png is not in the bin ${((Date.now() - t0) / 1000).toFixed(1)} s after the drop; the latest notice: ${(await notices()).at(-1) ?? "none"}`);
    });
    const took = (Date.now() - t0) / 1000;
    const after = await lockOf();
    assert(adding && /Adding held.png/.test(adding), `while the read held the film, the bin said ${JSON.stringify(adding)}`);
    assert(after.refusedBusy === before.refusedBusy, `${after.refusedBusy - before.refusedBusy} call(s) found the film held`);
    const order = after.calls.slice(before.calls.length).filter((c) => c.cmd.startsWith("assets_")).map((c) => c.cmd);
    assert(order[0] === "assets_index" && order.includes("assets_add_staged"), `the calls: ${order.join(", ")}`);
    await page.locator("[data-asset-adding]").waitFor({ state: "detached", timeout: 2000 });
    assert(!(await page.locator("[data-asset-not-added]").count()), "the bin says a file wasn't added");
    return `listed ${took.toFixed(1)} s after the drop (the read held the film ${hold / 1000} s); calls ${order.join(" > ")}; none refused`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 0 }));
  }
});

await check("reads asked for while a drop is being added wait for it: one read, after the add, which lists the file", async () => {
  const before = await lockOf();
  const adds0 = before.calls.filter((c) => c.cmd === "assets_add_staged").length;
  await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 3000 }));
  try {
    await drop([{ name: "order.png", type: "image/png", bytes: 320 }]);
    await page.waitForFunction((n) => window.__rwPreview.tray().calls.filter((c) => c.cmd === "assets_add_staged").length > n, adds0, { timeout: 3000 });
    // Two reloads while the add holds the film (the refresh button; the dock opening or a chat turn ending ask the same).
    const refresh = page.locator('button:is([data-tip="Look at the assets folder again"], [title="Look at the assets folder again"])').first();
    await refresh.click();
    await refresh.click();
    await listed("order.png", 8000);
    await page.waitForFunction((n) => window.__rwPreview.tray().calls.slice(n).some((c) => c.cmd === "assets_index"), before.calls.length, { timeout: 5000 });
    await page.waitForTimeout(400);
    const after = await lockOf();
    const order = after.calls.slice(before.calls.length).filter((c) => c.cmd.startsWith("assets_")).map((c) => c.cmd);
    assert(order.join(" > ") === "assets_add_staged > assets_index", `the calls: ${order.join(" > ")} (one read, after the add)`);
    assert(after.refusedBusy === before.refusedBusy, `${after.refusedBusy - before.refusedBusy} call(s) found the film held`);
    const err = await page.locator("[data-asset-error]").first().textContent({ timeout: 500 }).catch(() => null);
    assert(!err, `the bin says: ${err}`);
    assert((await binNames()).includes("order.png"), "the read after the add doesn't list order.png");
    return `calls ${order.join(" > ")}; none refused; order.png listed`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 0 }));
  }
});

await check("a drop something else on the film keeps out is named in the bin until that file is added", async () => {
  await page.evaluate(() => window.__rwPreview.assetLock({ refuseAdds: 5 }));
  await drop([{ name: "kept.png", type: "image/png", bytes: 310 }]);
  const note = page.locator("[data-asset-not-added]");
  await note.waitFor({ timeout: 10000 });
  const text = (await note.innerText()).trim();
  assert(/^Not added yet: kept\.png\. /.test(text), `the bin says: ${text}`);
  assert(!(await binNames()).includes("kept.png"), "kept.png is listed though every add was refused");
  // The status bar's notice goes on its timer (6 s, or 1 s for each 15 characters of a longer one); the bin keeps saying so.
  const foot = (await page.locator("footer.sb .notice").first().textContent({ timeout: 2000 }).catch(() => "")) ?? "";
  const shownFor = Math.max(6000, (foot.trim().length / 15) * 1000);
  await page.waitForFunction(() => !/Not added yet/.test(document.querySelector("footer.sb .notice")?.textContent ?? ""), null, { timeout: shownFor + 3000 });
  assert(await note.count(), "the bin's note went with the status bar's notice");
  await binShot("assets-not-added");
  const look = await note.evaluate((el) => {
    const c = getComputedStyle(el);
    return { bg: c.backgroundColor, fg: c.color };
  });
  // Another file landing doesn't take the note away: kept.png still isn't in.
  await drop([{ name: "other.png", type: "image/png", bytes: 330 }]);
  await listed("other.png", 8000);
  await page.waitForTimeout(300);
  const still = (await note.innerText({ timeout: 1000 }).catch(() => "")).trim();
  assert(/^Not added yet: kept\.png\./.test(still) && !/other\.png/.test(still), `after other.png landed, the bin says: ${JSON.stringify(still)}`);
  // kept.png landing takes it away.
  await drop([{ name: "kept.png", type: "image/png", bytes: 310 }]);
  await listed("kept.png", 8000);
  await note.waitFor({ state: "detached", timeout: 3000 });
  // Its words hold for as long as the bin keeps it: the film was busy when the file was dropped, not necessarily now.
  assert(/Something else was working on this film when you dropped it/.test(text), `the bin's note says the film is busy now: ${text}`);
  return `"${text.slice(0, 48)}…" stayed after the notice went (${look.fg} on ${look.bg}) and after other.png landed; kept.png landing took it away`;
});

await check("Remove behind a long read says Removing… until it's done, and Keep it can't close the dialog then", async () => {
  const before = await lockOf();
  const reads0 = before.calls.filter((c) => c.cmd === "assets_index").length;
  await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 4000 }));
  try {
    await page.locator('button:is([data-tip="Look at the assets folder again"], [title="Look at the assets folder again"])').first().click();
    await page.waitForFunction((n) => window.__rwPreview.tray().calls.filter((c) => c.cmd === "assets_index").length > n, reads0, { timeout: 3000 });
    const row = page.locator('[data-asset-bin] .arow[data-asset$="/held.png"]');
    await row.locator(`button:is([data-tip="Remove from the film's assets"], [title="Remove from the film's assets"])`).click();
    const keep = page.getByRole("button", { name: "Keep it", exact: true });
    await keep.waitFor({ timeout: 3000 });
    const close = page.locator('[role="dialog"] .dt button.ib');
    assert(!(await close.isDisabled()), "the dialog's × can't be pressed before Remove is");
    assert((await close.getAttribute("aria-label")) === "Close (Esc)", `before Remove the × is called ${JSON.stringify(await close.getAttribute("aria-label"))}`);
    await page.getByRole("button", { name: "Remove", exact: true }).click();
    const removing = page.getByRole("button", { name: "Removing…", exact: true });
    await removing.waitFor({ timeout: 1000 });
    assert(await keep.isDisabled(), "Keep it can still be pressed while the remove waits its turn");
    assert(await close.isDisabled(), "the dialog's × still looks like it can be pressed while the remove waits its turn");
    const dim = Number(await close.evaluate((el) => getComputedStyle(el).opacity));
    assert(dim < 0.6, `the dialog's × is drawn at opacity ${dim} while it can't be pressed`);
    // Its tip no longer offers Close (Esc): pointed at, it says the dialog closes by itself.
    await close.hover({ force: true });
    const tip = page.locator(".tip:not([hidden])");
    await tip.waitFor({ timeout: 2000 });
    const said = (await tip.textContent()).trim();
    assert(said === "Closes by itself when this is done", `pointed at while it can't be pressed, the × says ${JSON.stringify(said)}`);
    await page.screenshot({ path: join(SHOTS, `assets-removing-${THEME}.png`) });
    // Neither Keep it nor Esc closes the dialog while the remove is going ahead.
    await keep.click({ force: true, timeout: 1000 }).catch(() => {});
    await close.click({ force: true, timeout: 1000 }).catch(() => {});
    await page.keyboard.press("Escape");
    assert(await removing.count(), "the dialog closed while the remove still waited its turn");
    assert((await binNames()).includes("held.png"), "held.png left the bin before its remove ran");
    await removing.waitFor({ state: "detached", timeout: 8000 });
    await page.waitForFunction(() => ![...document.querySelectorAll("[data-asset-bin] .arow[data-asset] b")].some((b) => b.textContent === "held.png"), null, { timeout: 3000 });
    const after = await lockOf();
    const order = after.calls.slice(before.calls.length).filter((c) => c.cmd.startsWith("assets_")).map((c) => c.cmd);
    assert(order.join(" > ") === "assets_index > assets_remove", `the calls: ${order.join(" > ")}`);
    assert(after.refusedBusy === before.refusedBusy, `${after.refusedBusy - before.refusedBusy} call(s) found the film held`);
    return `"Removing…" with Keep it and the × off (× at opacity ${dim}, its tip "${said}") while the read held the film; then the dialog closed and held.png left the bin; calls ${order.join(" > ")}`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 0 }));
  }
});

await check("Add stopped while a picked file is copied in says it wasn't added and to copy it onto this computer's own drive", async () => {
  await page.evaluate(() =>
    window.__rwPreview.assetLock({ holdAddMs: 1500, stopAdds: 1, steps: [{ doing: "copying picked-photo.jpg into the film", limit_ms: null }] }),
  );
  try {
    await page.locator(`button:is([data-tip^="Add videos, pictures and sound to the film"], [title^="Add videos, pictures and sound to the film"])`).first().click();
    // A pick's card goes to the notice in the dock's foot.
    const said = await page
      .waitForFunction(() => {
        const t = document.querySelector("footer.sb .notice")?.textContent?.trim() ?? "";
        return t.includes("picked-photo.jpg") ? t : null;
      }, null, { timeout: 6000 })
      .then((h) => h.jsonValue());
    assert(
      said ===
        "The film engine stopped answering. It was copying picked-photo.jpg into the film and said nothing more for 10 min, so Reelwright stopped it. picked-photo.jpg was not added. Try again. If it stops again, copy the file onto this computer's own drive, then add it from there.",
      `the notice said ${JSON.stringify(said)}`,
    );
    return `"${said.slice(0, 40)}…${said.slice(-70)}"`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 0, stopAdds: 0, steps: [] }));
  }
});

await check("Add says Working… in the dock's foot while the picked files are copied in", async () => {
  const foot = () => page.evaluate(() => document.querySelector(".dock:has([data-asset-bin]) .tb2 .inf")?.textContent ?? null);
  await page
    .waitForFunction(() => document.querySelector(".dock:has([data-asset-bin]) .tb2 .inf")?.textContent === "Drop files here", null, { timeout: 10000 })
    .catch(async () => {
      throw new Error(`before Add, the foot still says ${await foot()}`);
    });
  await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 2500 }));
  try {
    await page.locator(`button:is([data-tip^="Add videos, pictures and sound to the film"], [title^="Add videos, pictures and sound to the film"])`).first().click();
    await page.waitForFunction(() => document.querySelector(".dock:has([data-asset-bin]) .tb2 .inf")?.textContent === "Working…", null, { timeout: 1500 });
    await listed("picked-photo.jpg", 6000);
    await page.waitForFunction(() => document.querySelector(".dock:has([data-asset-bin]) .tb2 .inf")?.textContent === "Drop files here", null, { timeout: 3000 });
    return `"Working…" while the pick was copied in, then "Drop files here" with picked-photo.jpg listed`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 0 }));
  }
});

// 0.8.1: the film engine reports each file and step it reads, and the host stops an engine that goes quiet for longer
// than the step's limit (rw_studio::assets). The preview's engine reports and stops the same way (assetLock steps/stop*).
const refresh = async () => {
  const reads0 = (await lockOf()).calls.filter((c) => c.cmd === "assets_index").length;
  await page.locator('button:is([data-tip="Look at the assets folder again"], [title="Look at the assets folder again"])').first().click();
  await page.waitForFunction((n) => window.__rwPreview.tray().calls.filter((c) => c.cmd === "assets_index").length > n, reads0, { timeout: 3000 });
};
const footSays = (text, timeout) =>
  page.waitForFunction((t) => document.querySelector(".dock:has([data-asset-bin]) .tb2 .inf")?.textContent === t, text, { timeout });
const errorText = () => page.locator("[data-asset-error]").first().textContent({ timeout: 500 }).catch(() => null);

await check("a read that runs a while says what the engine is on, its clock, and when that step would be stopped", async () => {
  await footSays("Drop files here", 10000);
  await page.evaluate(() =>
    window.__rwPreview.assetLock({
      holdReadMs: 6500,
      steps: [
        { doing: "reading long-take.mp4", limit_ms: null },
        { doing: "listening for speech in long-take.mp4", limit_ms: 143400 },
      ],
    }),
  );
  try {
    await refresh();
    const t0 = Date.now();
    const note = page.locator("[data-asset-reading]");
    await note.waitFor({ timeout: 5000 });
    const first = (await note.textContent())?.trim() ?? "";
    const shownAt = (Date.now() - t0) / 1000;
    await page.waitForTimeout(1600);
    const later = (await note.textContent({ timeout: 500 }).catch(() => null))?.trim() ?? "";
    await binShot("assets-still-reading");
    const words = /^Still listening for speech in long-take\.mp4 \(0:0(\d)\)\. If that takes more than 2 min 23 s, it's stopped and the rest is read\.$/;
    const [a, b] = [first.match(words), later.match(words)];
    assert(a && Number(a[1]) >= 3, `the note first said ${JSON.stringify(first)}`);
    assert(b && Number(b[1]) > Number(a[1]), `1.6 s on, the note said ${JSON.stringify(later)}`);
    await note.waitFor({ state: "detached", timeout: 6000 });
    await footSays("Drop files here", 2000);
    assert(!(await errorText()), `the read ended with ${await errorText()}`);
    return `shown ${shownAt.toFixed(1)} s into the read: "${first}", then "${later.slice(0, 50)}…"; gone when the read ended`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 0, steps: [] }));
  }
});

await check("a step that keeps saying how far it has got keeps its clock, counted from when the step began", async () => {
  await footSays("Drop files here", 10000);
  await page.evaluate(() => {
    window.__rwSteps = [];
    window.__rwHeard = (e) => window.__rwSteps.push(e.detail);
    window.addEventListener("rw-assets-step", window.__rwHeard);
    window.__rwPreview.assetLock({ holdReadMs: 7000, steps: [{ doing: "reading long-take.mov", limit_ms: null }] });
  });
  try {
    await refresh();
    const t0 = Date.now();
    // 2.5 s in, the engine says how far its hash of long-take.mov has got: the same step, still going.
    await page.waitForTimeout(2500);
    const again = await page.evaluate(() => {
      const s = window.__rwSteps.at(-1);
      if (s) window.dispatchEvent(new CustomEvent("rw-assets-step", { detail: { ...s } }));
      return s ?? null;
    });
    await page.waitForTimeout(Math.max(0, 5000 - (Date.now() - t0)));
    const note = (await page.locator("[data-asset-reading]").textContent({ timeout: 300 }).catch(() => null))?.trim() ?? "";
    const at = (Date.now() - t0) / 1000;
    const m = note.match(/\((\d+):(\d\d)\)/);
    const clock = m ? Number(m[1]) * 60 + Number(m[2]) : null;
    assert(again, "the engine's step was never heard");
    assert(
      /^Still reading long-take\.mov /.test(note) && clock != null && clock >= 4,
      `${at.toFixed(1)} s into the step, 2.5 s after it said how far it had got, the note said ${JSON.stringify(note)}`,
    );
    return `${at.toFixed(1)} s in: "${note.slice(0, 40)}…"`;
  } finally {
    await page.evaluate(() => {
      window.removeEventListener("rw-assets-step", window.__rwHeard);
      window.__rwPreview.assetLock({ holdReadMs: 0, steps: [] });
    });
    await footSays("Drop files here", 8000).catch(() => {});
  }
});

await check("a read the engine goes quiet on is stopped: the bin says where, and a file dropped behind it then lands", async () => {
  const before = await lockOf();
  await page.evaluate(() =>
    window.__rwPreview.assetLock({ holdReadMs: 3500, holdAddMs: 1500, stopReads: 1, steps: [{ doing: "listening for speech in stuck.mp4", limit_ms: 1000 }] }),
  );
  try {
    await refresh();
    await drop([{ name: "behind.png", type: "image/png", bytes: 320 }]);
    const adding = await page.locator("[data-asset-adding]").first().textContent({ timeout: 1500 }).catch(() => null);
    // The read is stopped; while the drop behind it is copied in, the bin says why the read ended.
    const err = page.locator("[data-asset-error]").first();
    await err.waitFor({ timeout: 6000 });
    const said = (await err.textContent())?.trim() ?? "";
    const stillAdding = await page.locator("[data-asset-adding]").count();
    await binShot("assets-engine-stopped");
    await listed("behind.png", 6000);
    const after = await lockOf();
    const order = after.calls.slice(before.calls.length).filter((c) => c.cmd.startsWith("assets_")).map((c) => c.cmd);
    assert(adding && /Adding behind\.png/.test(adding), `behind the read, the bin said ${JSON.stringify(adding)}`);
    assert(
      said ===
        "The film engine stopped answering. It was listening for speech in stuck.mp4 and said nothing more for 1 min 1 s, so Reelwright stopped it. Try again. If it stops at the same file again, move that file out of the film's assets folder.",
      `the bin said ${JSON.stringify(said)}`,
    );
    assert(stillAdding, "the bin stopped naming behind.png before it was added");
    assert(order.join(" > ") === "assets_index > assets_add_staged", `the calls: ${order.join(" > ")}`);
    assert(after.refusedBusy === before.refusedBusy, `${after.refusedBusy - before.refusedBusy} call(s) found the film held`);
    // The add read the whole folder again, so the stopped read no longer stands.
    await err.waitFor({ state: "detached", timeout: 2000 });
    return `"${said}"; then behind.png was added; calls ${order.join(" > ")}`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 0, holdAddMs: 0, stopReads: 0, steps: [] }));
  }
});

await check("an add the engine goes quiet on is stopped, and the bin keeps saying why that file wasn't added until it is", async () => {
  await footSays("Drop files here", 10000);
  await page.evaluate(() =>
    window.__rwPreview.assetLock({ holdAddMs: 1500, stopAdds: 1, steps: [{ doing: "copying quiet.wav into the film", limit_ms: null }] }),
  );
  try {
    await drop([{ name: "quiet.wav", type: "audio/wav", bytes: 400 }]);
    const err = page.locator("[data-asset-error]").first();
    await err.waitFor({ timeout: 5000 });
    const said = (await err.textContent())?.trim() ?? "";
    // The notice in the foot goes on its timer (6 s, or 1 s for each 15 characters of a longer one); the bin keeps saying it.
    const t0 = Date.now();
    const foot = (await page.locator("footer.sb .notice").first().textContent({ timeout: 2000 }).catch(() => "")) ?? "";
    const footFor = Math.max(6000, (foot.trim().length / 15) * 1000);
    await page.waitForFunction(() => !(document.querySelector("footer.sb .notice")?.textContent ?? "").includes("quiet.wav"), null, { timeout: footFor + 3000 });
    const noticeGone = (Date.now() - t0) / 1000;
    const kept = (await errorText())?.trim() ?? "";
    const names = await binNames();
    assert(
      said ===
        "quiet.wav was not added. The film engine stopped answering. It was copying quiet.wav into the film and said nothing more for 10 min, so Reelwright stopped it. Try again. If the film is on an external or network drive, check it's connected.",
      `the bin said ${JSON.stringify(said)}`,
    );
    assert(kept === said, `${noticeGone.toFixed(1)} s later, when the notice had gone, the bin said ${JSON.stringify(kept)}`);
    assert(!names.includes("quiet.wav"), "quiet.wav is listed");
    // Dropped again, it goes in, and the bin stops saying it wasn't.
    await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 0, steps: [] }));
    await drop([{ name: "quiet.wav", type: "audio/wav", bytes: 400 }]);
    await listed("quiet.wav", 5000);
    await err.waitFor({ state: "detached", timeout: 2000 });
    return `"${said}", still there after the notice went; dropped again, quiet.wav was added and the line went`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 0, stopAdds: 0, steps: [] }));
  }
});

await check("an add stopped after its copy reached the film says the file is in, not that it wasn't added, and the next read lists it", async () => {
  await footSays("Drop files here", 10000);
  await page.evaluate(() =>
    window.__rwPreview.assetLock({ holdAddMs: 1500, stopAdds: 1, stopLanded: true, steps: [{ doing: "listening for speech in landed.wav", limit_ms: 1000 }] }),
  );
  try {
    await drop([{ name: "landed.wav", type: "audio/wav", bytes: 420 }]);
    const err = page.locator("[data-asset-error]").first();
    await err.waitFor({ timeout: 5000 });
    const said = (await err.textContent())?.trim() ?? "";
    assert(
      said ===
        "The film engine stopped answering. It was listening for speech in landed.wav and said nothing more for 1 min 1 s, so Reelwright stopped it. landed.wav is in the film's assets folder. Look at the assets folder again to list it. If reading stops at landed.wav again, move it out of the film's assets folder.",
      `the bin said ${JSON.stringify(said)}`,
    );
    assert(!/not added/i.test(said), "the bin says the file wasn't added");
    assert(!(await page.locator("[data-asset-not-added]").count()), "the bin lists landed.wav as not added yet");
    await binShot("assets-stopped-landed");
    await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 0, stopAdds: 0, stopLanded: false, steps: [] }));
    await refresh();
    await listed("landed.wav", 5000);
    await err.waitFor({ state: "detached", timeout: 2000 });
    return `"${said.slice(0, 60)}…"; read again, landed.wav is listed and the line went`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdAddMs: 0, stopAdds: 0, stopLanded: false, steps: [] }));
  }
});

await check("a call waiting its turn doesn't show the step and clock of the call before it", async () => {
  await footSays("Drop files here", 10000);
  await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 4500, steps: [{ doing: "listening for speech in first.wav", limit_ms: 120000 }] }));
  try {
    await refresh();
    const note = page.locator("[data-asset-reading]");
    await note.waitFor({ timeout: 6000 });
    const before = (await note.innerText()).trim();
    // A drop now waits for the read; its own call says nothing for its first 2.5 s.
    await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 0, holdAddMs: 2500, steps: [] }));
    await drop([{ name: "second.png", type: "image/png", bytes: 300 }]);
    // Once the read is done and the add has its turn, the read's step and clock are gone, while the add still runs.
    await page.waitForFunction(() => !document.querySelector("[data-asset-reading]"), null, { timeout: 6000 });
    assert(await page.locator("[data-asset-adding]").count(), "the read's step stayed until the add had ended");
    await listed("second.png", 6000);
    return `"${before.slice(0, 50)}…" went when the add's turn began`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ holdReadMs: 0, holdAddMs: 0, steps: [] }));
  }
});

await check("a drop kept out while a different file of that name is in the film stays named when the bin is read again", async () => {
  await footSays("Drop files here", 10000);
  // Picked earlier (254,000 bytes); a dropped picked-photo.jpg is another file of the same name.
  assert((await binNames()).includes("picked-photo.jpg"), `the bin has no picked-photo.jpg to clash with: ${(await binNames()).join(", ")}`);
  await page.evaluate(() => window.__rwPreview.assetLock({ refuseAdds: 5 }));
  try {
    await drop([{ name: "picked-photo.jpg", type: "image/jpeg", bytes: 777 }]);
    const note = page.locator("[data-asset-not-added]");
    await note.waitFor({ timeout: 10000 });
    assert(/^Not added yet: picked-photo.jpg./.test((await note.innerText()).trim()), `the bin says ${await note.innerText()}`);
    await page.evaluate(() => window.__rwPreview.assetLock({ refuseAdds: 0 }));
    // The bin reads the folder again: it lists the film's own picked-photo.jpg, which is not the file that was dropped.
    await refresh();
    await footSays("Drop files here", 5000);
    await page.waitForTimeout(300);
    const still = (await note.innerText({ timeout: 1000 }).catch(() => "")).trim();
    assert(/^Not added yet: picked-photo.jpg./.test(still), `after the bin was read again, it says ${JSON.stringify(still)}`);
    // Dropped again, the film refuses it (a different file has the name): the bin gives that reason instead.
    await drop([{ name: "picked-photo.jpg", type: "image/jpeg", bytes: 777 }]);
    await note.waitFor({ state: "detached", timeout: 5000 });
    const why = (await errorText())?.trim() ?? "";
    // The host's card for the engine's "Another asset already uses the filename" (rw_studio::assets::asset_error).
    assert(
      why ===
        "picked-photo.jpg was not added. A different file already has that name. The film keeps one file per name, and both are kept as they were. Rename your file, then add it again.",
      `the bin says ${JSON.stringify(why)}`,
    );
    await binShot("assets-not-added-clash");
    await refresh();
    await footSays("Drop files here", 5000);
    return `"Not added yet: picked-photo.jpg" stayed when the bin was read again; dropped again: "${why.slice(0, 70)}…"`;
  } finally {
    await page.evaluate(() => window.__rwPreview.assetLock({ refuseAdds: 0 }));
  }
});

await check("screenshot", async () => {
  await page.screenshot({ path: join(SHOTS, "assets-drop.png") });
  return join(SHOTS, "assets-drop.png");
});

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
