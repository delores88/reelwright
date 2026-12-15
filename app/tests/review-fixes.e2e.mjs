// Headless checks of what an independent review of the Review screen (0.9.2) found, one group per
// finding, each on its own storage so one failure doesn't hide the next. On the preview's five-film test
// Library (?reviewlib=2, preview/reviewlib.ts): "Long cut" (16:9, a Reelwright-script film), "Extended
// cut" (16:9, a chat film), "Short one" (4:5), "No render yet" (nothing to watch) and "After the gap".
// - A film with no preview shows and plays nothing: never the film before's picture under its name.
// - J K L, Space and Esc still drive the player after a click on the tick box or the seek bar.
// - A note being typed stays with its film: back to back waits for it, and each film keeps its own words.
// - Back to back passes over a film with no preview, and a film picked by hand doesn't start on its own.
// - A film with nothing rendered can't be approved, and isn't listed as Ready to post.
// - A preview made after the review: the film reads "Approved earlier", and isn't Ready to post until
//   it is approved again; the open Review screen plays the new preview when the chat's turn ends.
// - The chat's turn can't change the user's review of the film that is open behind the Library.
// - A note still waiting when the app closes goes to the film's chat the next time it is open.
// - A note on a Reelwright-script film that isn't open goes to that film's Director (no film session).
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/review-fixes.e2e.mjs
// Environment: as tests/review.e2e.mjs (RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME,
// RW_FFMPEG). RW_ONLY: the letters of the groups to run (for example "A,C"); default all.
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const THEME = process.env.RW_THEME ?? "dark";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "review-fixes");
const FFMPEG = process.env.RW_FFMPEG ?? "ffmpeg";
const ONLY = process.env.RW_ONLY ? process.env.RW_ONLY.split(",") : null;
mkdirSync(SHOTS, { recursive: true });

const clips = mkdtempSync(join(tmpdir(), "rw-review-fixes-"));
const make = (name, size, seconds, source) =>
  execFileSync(FFMPEG, ["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", `${source}=size=${size}:rate=15:duration=${seconds}`, "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-movflags", "+faststart", join(clips, `${name}.mp4`)]);
make("long", "320x180", 6, "testsrc2");
make("extended", "320x180", 4, "smptebars");
make("extended-test", "320x180", 3, "rgbtestsrc");
make("short", "216x270", 3, "testsrc");
// A new render the chat makes during a check: another shape, so the player is seen to have changed.
make("new-render", "270x270", 3, "testsrc2");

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
const errors = [];
/** One computer: its own storage. `open()` starts the app on it (again: a restart). */
async function computer(query) {
  const context = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await context.route("**/rv/*.mp4", (route) => {
    const body = readFileSync(join(clips, new URL(route.request().url()).pathname.split("/").pop()));
    const range = /bytes=(\d+)-(\d*)/.exec(route.request().headers().range ?? "");
    if (!range) return route.fulfill({ body, contentType: "video/mp4", headers: { "Accept-Ranges": "bytes" } }).catch(() => {});
    const from = Number(range[1]);
    const to = range[2] ? Math.min(Number(range[2]), body.length - 1) : body.length - 1;
    return route.fulfill({ status: 206, body: body.subarray(from, to + 1), contentType: "video/mp4", headers: { "Accept-Ranges": "bytes", "Content-Range": `bytes ${from}-${to}/${body.length}` } }).catch(() => {});
  });
  await context.addInitScript((theme) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "library", mode: "manual", onboarded: true }));
  }, THEME);
  let page;
  const open = async () => {
    if (page) await page.close();
    page = await context.newPage();
    page.setDefaultTimeout(10000);
    page.on("pageerror", (e) => errors.push(String(e)));
    await page.goto(`${URL0}?reviewlib=2&${query}`);
    await page.waitForSelector(".pgrid div.pc .nm", { timeout: 30000 });
    return tools(page);
  };
  return { open, close: () => context.close() };
}

const ROOT = "C:\\Users\\you\\Videos\\Reelwright\\Interview";
const pathOf = (name) => `${ROOT}\\${name}`;
const FIVE = ["Long cut", "Extended cut", "Short one", "No render yet", "After the gap"];
function tools(page) {
  const video = () => page.locator(".rvs video");
  const state = () => video().evaluate((v) => ({ t: v.currentTime, paused: v.paused, src: v.currentSrc, set: v.getAttribute("src"), w: v.videoWidth, h: v.videoHeight, ready: v.readyState, d: v.duration, shown: getComputedStyle(v).visibility }));
  const name = async () => (await page.locator(".rvd .rvh h2").innerText()).trim();
  const waitFor = async (fn, what, ms = 8000) => {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      const v = await fn();
      if (v) return v;
      await page.waitForTimeout(80);
    }
    throw new Error(`timed out: ${what}`);
  };
  const row = (n) => page.locator(`.rvf[data-film="${n}"]`);
  const card = (n) => page.locator(".pgrid div.pc").filter({ has: page.locator(".nm", { hasText: new RegExp(`^${n}$`) }) });
  const srcIs = (file) => waitFor(async () => (await state()).src.endsWith(`/rv/${file}.mp4`) && (await state()).w > 0, `the player has /rv/${file}.mp4`);
  /** Review all five films, from the project's own button. */
  const reviewAll = async () => {
    await page.locator(".pj", { hasText: "Interview" }).click();
    await page.locator("[data-review-project]").click();
    await page.locator("[data-review]").waitFor({ timeout: 5000 });
    const names = await page.locator(".rvf").evaluateAll((els) => els.map((e) => e.dataset.film));
    assert(JSON.stringify(names) === JSON.stringify(FIVE), `the review has ${names}`);
    await srcIs("long");
  };
  const pick = async (n, file) => {
    await row(n).click();
    await waitFor(async () => (await name()) === n, `${n} is picked`);
    if (file) await srcIs(file);
  };
  const tipOf = (loc) => loc.evaluate((e) => e.getAttribute("title") || e.getAttribute("data-tip") || "");
  const sends = () => page.evaluate(() => window.__rwPreview.harnessSends());
  const filmJson = (n) => page.evaluate((p) => window.__rwPreview.filmJson(p), pathOf(n));
  const summary = async () => (await page.locator("[data-summary]").innerText()).replace(/\s+/g, " ").trim();
  return { page, video, state, name, waitFor, row, card, srcIs, reviewAll, pick, tipOf, sends, filmJson, summary };
}
const want = (id) => !ONLY || ONLY.includes(id);

/* ------------------------------------------------------------ A: no preview, keys, back to back */
if (want("A")) {
  const pc = await computer("chats=1&turnms=1500");
  const t = await pc.open();
  const { page } = t;
  await t.reviewAll();

  await check("A1 a film with no preview shows and plays nothing (not the film before)", async () => {
    await page.locator("[data-play]").click();
    await t.waitFor(async () => (await t.state()).t > 0.5, "Long cut plays");
    await t.pick("No render yet");
    await page.locator(".rvnone").waitFor({ timeout: 3000 });
    const s = await t.waitFor(async () => {
      const x = await t.state();
      return x.paused ? x : null;
    }, "the player stops");
    // Nothing is loaded: no picture size, no data, no file asked for.
    assert(s.w === 0 && s.ready === 0 && s.set === null, `the player still holds the film before: ${JSON.stringify(s)}`);
    assert(s.shown === "hidden", "the empty player is still drawn under the words");
    assert(await page.locator("[data-play]").isDisabled(), "Play works with nothing to play");
    // Space, L and J do nothing here.
    for (const key of ["Space", "l", "j"]) await page.keyboard.press(key);
    await page.waitForTimeout(500);
    const after = await t.state();
    assert(after.paused && after.t === 0 && after.w === 0, `a key played something under "No render yet": ${JSON.stringify(after)}`);
    await page.screenshot({ path: join(SHOTS, `no-preview-${THEME}.png`) });
    // The film before is still where it was left, and plays again when picked.
    await t.pick("Long cut", "long");
    assert((await t.state()).t > 0.4, "Long cut lost its place");
  });

  await check("A2 nothing rendered: Approve is off and says why; Needs changes still works", async () => {
    await t.pick("No render yet");
    const approve = page.locator("[data-approve]");
    assert(await approve.isDisabled(), "a film with nothing to watch can be approved");
    const tip = await t.tipOf(approve);
    assert(/no preview/i.test(tip), `Approve's tooltip says "${tip}"`);
    assert(!(await page.locator("[data-changes]").isDisabled()), "Needs changes is off too");
    assert((await t.row("No render yet").locator(".apv").count()) === 0, "it got a mark");
    assert(!(await t.summary()).includes("No render yet"), `the summary lists it: ${await t.summary()}`);
    // A film with a preview: Approve works as before.
    await t.pick("After the gap", "extended-test");
    assert(!(await page.locator("[data-approve]").isDisabled()), "Approve is off for a film with a preview");
    return tip;
  });

  await check("A3 the keys drive the player after a click on the tick box", async () => {
    await t.pick("Long cut", "long");
    await page.keyboard.press("k");
    const box = page.locator(".rvb2b input");
    await box.check();
    assert(await box.evaluate((e) => document.activeElement === e), "the tick box doesn't have the focus (the check needs it to)");
    await page.keyboard.press("l");
    await t.waitFor(async () => !(await t.state()).paused, "L plays with the tick box focused");
    await page.keyboard.press("Space");
    await t.waitFor(async () => (await t.state()).paused, "Space pauses with the tick box focused");
    await page.waitForTimeout(200);
    assert(await box.isChecked(), "Space unticked Play back to back");
    await page.keyboard.press("Space");
    await t.waitFor(async () => !(await t.state()).paused, "Space plays again");
    await page.keyboard.press("k");
    assert(await box.isChecked(), "the tick box changed");
    await box.uncheck();
  });

  await check("A4 the keys drive the player after a click on the seek bar; Esc leaves", async () => {
    const seek = page.locator(".rvseek");
    await seek.click();
    assert(await seek.evaluate((e) => document.activeElement === e), "the seek bar doesn't have the focus (the check needs it to)");
    const at = (await t.state()).t;
    assert(at > 1, `a click on the seek bar didn't move the film: ${at}`);
    await page.keyboard.press("Space");
    await t.waitFor(async () => !(await t.state()).paused, "Space plays with the seek bar focused");
    await page.keyboard.press("k");
    await t.waitFor(async () => (await t.state()).paused, "K pauses with the seek bar focused");
    await page.keyboard.press("ArrowDown");
    await t.waitFor(async () => (await t.name()) === "Extended cut", "Down goes to the film after with the seek bar focused");
    await seek.click();
    await page.keyboard.press("Escape");
    await page.waitForSelector(".pgrid div.pc .nm", { timeout: 3000 });
    assert((await page.locator("[data-review]").count()) === 0, "Esc didn't leave the Review screen");
  });

  await check("A5 back to back passes over a film with no preview", async () => {
    // (Still on the Review screen if the check before could not leave it.)
    if (!(await page.locator("[data-review]").count())) await t.reviewAll();
    await t.pick("Short one", "short");
    await page.locator(".rvb2b input").check();
    await t.video().evaluate((v) => (v.currentTime = v.duration - 0.4));
    await page.locator("[data-play]").click();
    await t.waitFor(async () => (await t.name()) === "After the gap", "the film after the one with no preview comes up", 6000);
    await t.srcIs("extended-test");
    await t.waitFor(async () => !(await t.state()).paused && (await t.state()).t > 0.2, "and plays");
    await page.keyboard.press("k");
  });

  await check("A6 a film picked by hand doesn't start on its own", async () => {
    // The last film ends with nothing after it: back to back has nothing left to start.
    await t.pick("After the gap", "extended-test");
    await page.locator(".rvb2b input").check();
    await page.keyboard.press("k");
    await t.video().evaluate((v) => (v.currentTime = v.duration - 0.3));
    await page.locator("[data-play]").click();
    await t.waitFor(async () => (await t.video().evaluate((v) => v.ended)), "the last film ends");
    await t.pick("Extended cut", "extended");
    await page.waitForTimeout(700);
    assert((await t.state()).paused, "Extended cut started playing on its own");
    // And straight after a hand-over: Short one ends, After the gap is asked to play, the user picks Long cut instead.
    await t.pick("Short one", "short");
    await t.video().evaluate((v) => (v.currentTime = v.duration - 0.3));
    await page.locator("[data-play]").click();
    await t.waitFor(async () => (await t.name()) === "After the gap", "back to back moves on");
    await t.pick("Long cut", "long");
    await page.waitForTimeout(700);
    assert((await t.state()).paused, "Long cut, picked by hand, started playing on its own");
    await page.locator(".rvb2b input").uncheck();
  });
  await pc.close();
}

/* ------------------------------------------------------------ B: the note stays with its film */
if (want("B")) {
  const pc = await computer("chats=1&turnms=1500");
  const t = await pc.open();
  const { page } = t;
  await t.reviewAll();
  const box = () => page.locator(".rvwrite textarea");
  const WORDS = "Trim the opening and";

  await check("B1 Needs changes: the film waits where the note is about", async () => {
    await page.locator(".rvb2b input").check();
    await t.video().evaluate((v) => (v.currentTime = v.duration - 1.2));
    await page.locator("[data-play]").click();
    await t.waitFor(async () => !(await t.state()).paused, "Long cut plays");
    await page.locator("[data-changes]").click();
    await box().waitFor({ timeout: 3000 });
    await t.waitFor(async () => (await t.state()).paused, "the film pauses when the note box opens");
  });

  await check("B2 back to back waits for the note: the film ends, the note and its box stay", async () => {
    await box().fill(WORDS);
    // The user lets the film run on while the note is open.
    await t.video().click();
    await t.waitFor(async () => t.video().evaluate((v) => v.ended), "Long cut ends", 6000);
    await page.waitForTimeout(600);
    assert((await t.name()) === "Long cut", `the player moved on to ${await t.name()} with a note open`);
    assert((await box().count()) === 1 && (await box().inputValue()) === WORDS, "the note was lost when the film ended");
    await page.screenshot({ path: join(SHOTS, `note-held-${THEME}.png`) });
  });

  await check("B3 the note sent: the next film plays, as back to back was about to", async () => {
    await box().fill(`${WORDS} the first laugh`);
    await page.locator("[data-send]").click();
    await t.waitFor(async () => (await t.name()) === "Extended cut", "the next film comes up once the note is sent", 6000);
    await t.srcIs("extended");
    await t.waitFor(async () => !(await t.state()).paused, "and plays");
    await page.keyboard.press("k");
    const sent = await t.waitFor(async () => (await t.sends()).find((s) => s.path.endsWith("Long cut")), "Long cut's chat got the note");
    assert(sent.text.includes(`${WORDS} the first laugh`), `the chat got ${sent.text}`);
    assert((await box().count()) === 0, "Extended cut opened with a note box");
    await page.locator(".rvb2b input").uncheck();
  });

  await check("B4 each film keeps its own unsent note", async () => {
    await page.locator("[data-changes]").click();
    await box().fill("Louder music under the");
    await t.pick("Short one", "short");
    assert((await box().count()) === 0, "Extended cut's note box followed to Short one");
    await page.locator("[data-changes]").click();
    await box().fill("Start on the laugh");
    await t.pick("Extended cut", "extended");
    assert((await box().inputValue()) === "Louder music under the", `Extended cut's note reads "${await box().inputValue().catch(() => "(no box)")}"`);
    await t.pick("Short one", "short");
    assert((await box().inputValue()) === "Start on the laugh", "Short one's note was lost");
    // Esc puts the box away and keeps the words; a sent note empties them.
    await box().press("Escape");
    assert((await box().count()) === 0 && (await page.locator("[data-review]").count()) === 1, "Esc in the note box left the Review screen or kept the box");
    await page.locator("[data-changes]").click();
    assert((await box().inputValue()) === "Start on the laugh", "the words didn't come back after Esc");
    await page.locator("[data-send]").click();
    await t.waitFor(async () => (await t.row("Short one").locator(".apv").count()) === 1, "Short one is marked");
    await page.locator("[data-changes]").click();
    assert((await box().inputValue()) === "", "a sent note is still in the box");
  });
  await pc.close();
}

/* ------------------------------------------------------------ C: a preview made after the review */
if (want("C")) {
  const pc = await computer("chats=1&turnms=1500");
  let t = await pc.open();
  let { page } = t;
  await t.reviewAll();

  await check("C1 approved, then rendered again: Approved earlier, not Ready to post until approved again", async () => {
    await t.pick("Extended cut", "extended");
    await page.locator("[data-approve]").click();
    await t.waitFor(async () => (await t.summary()).includes("1 of 5 approved"), "Extended cut is approved");
    assert(/Ready to post.*Extended cut/.test(await t.summary()), `the summary says ${await t.summary()}`);
    assert((await page.locator("[data-newer]").count()) === 0, "a film just approved reads as approved earlier");
    // The film's chat renders a new version; the Review screen is opened again later.
    await page.waitForTimeout(30);
    await page.evaluate((p) => window.__rwPreview.chatRenders(p, "new-render"), pathOf("Extended cut"));
    await page.keyboard.press("Escape");
    await page.waitForSelector(".pgrid div.pc .nm", { timeout: 5000 });
    await t.reviewAll();
    await t.pick("Extended cut", "new-render");
    await page.locator("[data-newer]").waitFor({ timeout: 3000 });
    const mark = (await t.row("Extended cut").locator(".apv").innerText()).trim();
    assert(mark === "Approved earlier", `the list marks it "${mark}"`);
    const sum = await t.summary();
    assert(sum.includes("0 of 5 approved") && !/Ready to post.*Extended cut/.test(sum), `the summary says ${sum}`);
    await page.screenshot({ path: join(SHOTS, `approved-earlier-${THEME}.png`) });
    await page.locator("[data-approve]").click();
    await t.waitFor(async () => /1 of 5 approved.*Ready to post.*Extended cut/.test(await t.summary()), "approved again, it is ready to post");
    assert((await page.locator("[data-newer]").count()) === 0 && (await t.row("Extended cut").locator(".apv").innerText()).trim() === "Approved", "it still reads approved earlier");
    return sum;
  });

  await check("C2 the chat finishes a new render: the open Review screen plays it and says so", async () => {
    await t.pick("Short one", "short");
    await page.locator("[data-changes]").click();
    await page.locator(".rvwrite textarea").fill("Start on the laugh");
    await page.locator("[data-send]").click();
    await page.locator('[data-sent="sent"]').waitFor({ timeout: 5000 });
    assert((await page.locator("[data-newer]").count()) === 0, "a note just sent reads as answered already");
    // The chat's turn (1.5 s) makes the new preview.
    await page.waitForTimeout(100);
    await page.evaluate((p) => window.__rwPreview.chatRenders(p, "new-render"), pathOf("Short one"));
    await t.srcIs("new-render");
    await page.locator("[data-newer]").waitFor({ timeout: 3000 });
    const line = (await page.locator("[data-newer]").innerText()).trim();
    assert(/new preview was made after your note/i.test(line), `the line says ${line}`);
    assert((await t.row("Short one").locator(".apv").innerText()).trim() === "Needs changes", "the mark changed");
    return line;
  });

  await check("C3 the chat marks a film with nothing rendered approved: it isn't Ready to post", async () => {
    await page.evaluate((p) => window.__rwPreview.chatWritesFilm(p, { approval: "approved" }), pathOf("No render yet"));
    t = await pc.open();
    page = t.page;
    assert((await t.card("No render yet").locator(".apv").innerText()).trim() === "Approved", "the Library doesn't show the chat's review");
    await t.reviewAll();
    await t.pick("No render yet");
    await page.locator("[data-unrendered]").waitFor({ timeout: 3000 });
    const sum = await t.summary();
    assert(!sum.includes("No render yet"), `the summary lists a film with nothing rendered: ${sum}`);
    return sum;
  });
  await pc.close();
}

/* ------------------------------------------------------------ D: the open film's review is the user's */
if (want("D")) {
  const pc = await computer("chats=1&turnms=1500");
  const t = await pc.open();
  const { page } = t;
  const NOTE = "Cut the first two seconds";

  await check("D1 the chat's turn can't change the review of the film open behind the Library", async () => {
    // Short one is the film the user was working on: open in the Studio, then back to the Library.
    await t.card("Short one").dblclick();
    await page.waitForSelector(".pgrid", { state: "detached", timeout: 10000 });
    await page.waitForTimeout(1200);
    await page.keyboard.press("Control+l");
    await page.waitForSelector(".pgrid div.pc .nm", { timeout: 10000 });
    assert(await page.locator("[data-back]").count(), "no film is open behind the Library (the check needs Short one open)");
    await t.reviewAll();
    await t.pick("Short one", "short");
    await page.locator("[data-changes]").click();
    await page.locator(".rvwrite textarea").fill(NOTE);
    await page.locator("[data-send]").click();
    await page.locator('[data-sent="sent"]').waitFor({ timeout: 5000 });
    // The chat's turn writes its own review over the user's, keeping the list as it read it.
    await page.waitForTimeout(400);
    const hand = (await t.filmJson("Short one")).set_by_hand;
    assert(hand.includes("approval"), `film.json's list is ${hand}`);
    await page.evaluate(([p, hand]) => window.__rwPreview.chatWritesFilm(p, { approval: "approved", approval_note: "", set_by_hand: hand }), [pathOf("Short one"), hand]);
    await page.locator("[data-kept]").waitFor({ timeout: 8000 });
    const after = await t.filmJson("Short one");
    assert(after.approval === "changes" && after.approval_note === NOTE, `the user's review wasn't put back: ${JSON.stringify(after)}`);
    assert((await t.row("Short one").locator(".apv").innerText()).trim() === "Needs changes", "the list shows the chat's review");
  });
  await pc.close();
}

/* ------------------------------------------------------------ E: a waiting note outlives the app */
if (want("E")) {
  // ?hold=1: a chat's turn doesn't end, so the second note waits behind the first.
  const pc = await computer("chats=1&hold=1");
  let t = await pc.open();
  let { page } = t;
  const FIRST = "Tighten the middle section";
  const SECOND = "Hold the last shot longer";

  await check("E1 a note waiting when the app closes goes to the film's chat at the next start", async () => {
    await t.reviewAll();
    await page.locator("[data-changes]").click();
    await page.locator(".rvwrite textarea").fill(FIRST);
    await page.locator("[data-send]").click();
    await page.locator('[data-sent="sent"]').waitFor({ timeout: 5000 });
    await t.pick("Extended cut", "extended");
    await page.locator("[data-changes]").click();
    await page.locator(".rvwrite textarea").fill(SECOND);
    await page.locator("[data-send]").click();
    await page.locator('[data-sent="waiting"]').waitFor({ timeout: 5000 });
    const before = (await t.sends()).map((s) => s.path.split("\\").pop());
    assert(JSON.stringify(before) === JSON.stringify(["Long cut"]), `before the restart the chats got ${before}`);
    // The app closes and opens again.
    t = await pc.open();
    page = t.page;
    assert((await t.card("Extended cut").locator(".apv").innerText()).trim() === "Needs changes", "the Library lost the review");
    const sent = await t.waitFor(async () => (await t.sends()).find((s) => s.path.endsWith("Extended cut")), "Extended cut's chat gets the note after the restart", 10000);
    assert(sent.text.includes(SECOND), `the chat got ${sent.text}`);
    const all = (await t.sends()).map((s) => s.path.split("\\").pop());
    assert(JSON.stringify(all) === JSON.stringify(["Extended cut"]), `after the restart the chats got ${all} (the first note went before it)`);
    return sent.text.split("\n")[0];
  });

  await check("E2 it goes once: the start after that sends nothing", async () => {
    t = await pc.open();
    page = t.page;
    await page.waitForTimeout(3500);
    const again = await t.sends();
    assert(again.length === 0, `the note went again: ${JSON.stringify(again.map((s) => s.path))}`);
  });
  await pc.close();

  await check("E3 a waiting note doesn't go once its film is no longer marked Needs changes", async () => {
    const other = await computer("chats=1&hold=1");
    let o = await other.open();
    await o.reviewAll();
    await o.page.locator("[data-changes]").click();
    await o.page.locator(".rvwrite textarea").fill(FIRST);
    await o.page.locator("[data-send]").click();
    await o.page.locator('[data-sent="sent"]').waitFor({ timeout: 5000 });
    await o.pick("Extended cut", "extended");
    await o.page.locator("[data-changes]").click();
    await o.page.locator(".rvwrite textarea").fill(SECOND);
    await o.page.locator("[data-send]").click();
    await o.page.locator('[data-sent="waiting"]').waitFor({ timeout: 5000 });
    // The film is approved meanwhile (its chat writes it, at the user's word), and the app starts again.
    await o.page.evaluate((p) => window.__rwPreview.chatWritesFilm(p, { approval: "approved" }), pathOf("Extended cut"));
    o = await other.open();
    assert((await o.card("Extended cut").locator(".apv").innerText()).trim() === "Approved", "the Library doesn't show the film approved");
    await o.page.waitForTimeout(3500);
    assert((await o.sends()).length === 0, `the note went to a film that is approved: ${JSON.stringify((await o.sends()).map((s) => s.text))}`);
    o = await other.open();
    await o.page.waitForTimeout(2500);
    assert((await o.sends()).length === 0, "the note went at the start after");
    await other.close();
  });
}

/* ------------------------------------------------------------ F: a script film that isn't open */
if (want("F")) {
  // No ?chats=1: the preview has no film sessions, as a Reelwright-script film in the app has none, so the
  // note takes the Director's way (runTurn -> director_send) for a film that is not the open one.
  const pc = await computer("turnms=0");
  const t = await pc.open();
  const { page } = t;
  const NOTE = "Shorten the second answer";

  await check("F1 a note on a Reelwright-script film that isn't open goes to that film's Director", async () => {
    await t.reviewAll();
    assert((await page.locator("[data-back]").count()) === 0, "a film is open (the check is of a film that isn't)");
    await page.locator("[data-changes]").click();
    await page.locator(".rvwrite textarea").fill(NOTE);
    await page.locator("[data-send]").click();
    await page.locator('[data-sent="sent"]').waitFor({ timeout: 5000 });
    const call = await t.waitFor(async () => (await page.evaluate(() => window.__rwPreview.tray().calls)).find((c) => c.cmd === "director_send"), "the Director gets the note");
    assert(String(call.args.path).endsWith("Long cut"), `it went to ${call.args.path}`);
    assert(String(call.args.text).includes(NOTE) && String(call.args.text).includes("Long cut"), `the Director got ${call.args.text}`);
    assert(!call.args.draftRevision, "it went as a change to a first draft");
    assert((await t.sends()).length === 0, "a film session was asked");
    assert((await t.filmJson("Long cut")).approval === "changes", "film.json doesn't have the review");
    return `mode ${call.args.mode}, ${String(call.args.provider)}`;
  });
  await pc.close();
}

await check("no page errors", async () => assert(!errors.length, errors.join("\n")));

await browser.close();
rmSync(clips, { recursive: true, force: true });
console.log(`\n${results.length - failed}/${results.length} passed (${THEME})`);
process.exit(failed ? 1 : 0);
