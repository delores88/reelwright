// Headless checks of the Review screen (0.9.2, the owner's ask: review a long film, its extended cut and
// its Shorts together), on the preview's test Library (?reviewlib=1, preview/reviewlib.ts): three films in
// one project, "Long cut" (16:9, a Reelwright-script film that plays out\film.mp4), "Extended cut" (16:9, a
// chat film that plays the newest video its chat finished) and "Short one" (4:5, a Short made from Long
// cut). Their previews are tiny videos this test makes with ffmpeg; nothing of a real Library is used.
// - Select the three films, then Review: the list shows each one's name, length and shape; the player
//   plays the first film's preview, J K L and Space drive it, and Down and Up go to the film after and before.
// - A 4:5 film plays whole in the 16:9 stage, bars at the sides (no crop).
// - Each film remembers where it was left: coming back to it starts there again (and after a restart).
// - Approve: the film is marked Approved in the list and the Library, and listed as Ready to post.
// - Needs changes with a note: the note goes to the film's chat as the user's message, and is kept in
//   film.json's approval_log; the chat's turn can't change the user's review (it is put back, and said).
// - A restart (a new page on the same storage) reads every review back: the Library's marks, the summary.
// - The film's chat can set a review too (film.json `approval`): the next scan shows it.
// - Review all films from a project (its button, and its right-click), and a film with its Shorts.
// - Play back to back: when a film ends, the next one plays.
// - Every control on the Review screen says what it does when the pointer rests on it.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/review.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME
// (light or dark, default dark); RW_FFMPEG (an ffmpeg.exe; default: ffmpeg on PATH).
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
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "review");
const FFMPEG = process.env.RW_FFMPEG ?? "ffmpeg";
mkdirSync(SHOTS, { recursive: true });

/* ------------------------------------------------------------ the test films' previews, made here */

const clips = mkdtempSync(join(tmpdir(), "rw-review-e2e-"));
const make = (name, size, seconds, source) =>
  execFileSync(FFMPEG, ["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", `${source}=size=${size}:rate=15:duration=${seconds}`, "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-movflags", "+faststart", join(clips, `${name}.mp4`)]);
make("long", "320x180", 9, "testsrc2");
make("extended", "320x180", 5, "smptebars");
make("extended-test", "320x180", 2, "rgbtestsrc");
// 4:5, as the owner's Shorts.
make("short", "216x270", 4, "testsrc");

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
// One context is one computer: its storage (the pretend disk's film.json, the window's state) outlives a page.
const context = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
// Served by byte range, as the app's rwmedia protocol serves a film's files (so a film can start part way in).
await context.route("**/rv/*.mp4", (route) => {
  const body = readFileSync(join(clips, new URL(route.request().url()).pathname.split("/").pop()));
  const range = /bytes=(\d+)-(\d*)/.exec(route.request().headers().range ?? "");
  if (!range) return route.fulfill({ body, contentType: "video/mp4", headers: { "Accept-Ranges": "bytes" } }).catch(() => {});
  const from = Number(range[1]);
  const to = range[2] ? Math.min(Number(range[2]), body.length - 1) : body.length - 1;
  return route
    .fulfill({ status: 206, body: body.subarray(from, to + 1), contentType: "video/mp4", headers: { "Accept-Ranges": "bytes", "Content-Range": `bytes ${from}-${to}/${body.length}` } })
    .catch(() => {});
});
await context.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "library", mode: "manual", onboarded: true }));
}, THEME);
const errors = [];
let page;
/** Start the app (again): a new page on the same storage. */
async function start() {
  if (page) await page.close();
  page = await context.newPage();
  page.setDefaultTimeout(10000);
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(`${URL0}?reviewlib=1&chats=1&turnms=1500`);
  await page.waitForSelector(".pgrid div.pc .nm", { timeout: 30000 });
}

/* ------------------------------------------------------------ helpers */

const ROOT = "C:\\Users\\you\\Videos\\Reelwright\\Interview";
const pathOf = (name) => `${ROOT}\\${name}`;
const card = (name) => page.locator(".pgrid div.pc").filter({ has: page.locator(".nm", { hasText: new RegExp(`^${name}$`) }) });
const review = () => page.locator("[data-review]");
const row = (name) => page.locator(`.rvf[data-film="${name}"]`);
const video = () => page.locator(".rvs video");
const playingName = async () => (await page.locator(".rvd .rvh h2").innerText()).trim();
const state = () =>
  video().evaluate((v) => ({ t: v.currentTime, paused: v.paused, src: v.currentSrc, w: v.videoWidth, h: v.videoHeight, rate: v.playbackRate }));
async function waitFor(fn, what, ms = 8000) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    last = await fn();
    if (last) return last;
    await page.waitForTimeout(80);
  }
  throw new Error(`timed out: ${what}`);
}
const srcIs = (file) => waitFor(async () => (await state()).src.endsWith(`/rv/${file}.mp4`) && (await state()).w > 0, `the player has /rv/${file}.mp4`);
async function selectAll(names) {
  await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
  for (const [i, n] of names.entries()) await card(n).click({ modifiers: i ? ["Control"] : [] });
}

await start();

await check("select three films, then Review: the list names each with its length and shape", async () => {
  await selectAll(["Long cut", "Extended cut", "Short one"]);
  assert(await page.getByText("3 films selected").isVisible(), "Details doesn't say 3 films selected");
  const button = page.locator("[data-review-selected]");
  assert((await button.innerText()).includes("Review 3 films"), `the button says ${await button.innerText()}`);
  await button.click();
  await review().waitFor({ timeout: 5000 });
  assert((await page.locator(".rvf").count()) === 3, "the list doesn't have the three films");
  const meta = async (n) => (await waitFor(async () => {
    const t = (await row(n).locator(".rvm .faint").innerText()).trim();
    return /\d:\d\d/.test(t) ? t : null;
  }, `${n}'s length`));
  const [a, b, c] = [await meta("Long cut"), await meta("Extended cut"), await meta("Short one")];
  assert(a === "0:09 · 16:9" && b === "0:05 · 16:9" && c === "0:04 · 4:5", `the list says ${a} | ${b} | ${c}`);
  return `${a} | ${b} | ${c}`;
});

await check("play: the first film's preview plays, Space and J K L drive it", async () => {
  assert((await playingName()) === "Long cut", `the first film is ${await playingName()}`);
  await srcIs("long");
  await page.locator("[data-play]").click();
  await waitFor(async () => (await state()).t > 0.6 && !(await state()).paused, "it plays");
  await page.keyboard.press("k");
  await waitFor(async () => (await state()).paused, "K pauses");
  await page.keyboard.press("Space");
  await waitFor(async () => !(await state()).paused, "Space plays");
  await page.keyboard.press("l");
  await waitFor(async () => (await state()).rate === 2, "L again plays at 2×");
  await page.keyboard.press("k");
  const before = (await state()).t;
  await page.keyboard.press("j");
  await waitFor(async () => (await state()).t < before - 0.2, "J plays it backwards");
  await page.keyboard.press("k");
  await page.keyboard.press("Space");
  await waitFor(async () => !(await state()).paused, "Space plays again");
  await waitFor(async () => (await state()).t > 1.2, "it plays on");
  await page.keyboard.press("k");
  return `at ${(await state()).t.toFixed(2)} s`;
});

let leftAt = 0;
await check("Next: Down and the Next button go to the film after; the film keeps where it was left", async () => {
  leftAt = (await state()).t;
  assert(leftAt > 0.5, `Long cut stopped at ${leftAt}`);
  await page.keyboard.press("ArrowDown");
  await waitFor(async () => (await playingName()) === "Extended cut", "Down goes to Extended cut");
  // A chat film plays the newest video its chat finished, not a test render made along the way.
  await srcIs("extended");
  await page.keyboard.press("ArrowUp");
  await waitFor(async () => (await playingName()) === "Long cut", "Up goes back");
  await srcIs("long");
  await waitFor(async () => Math.abs((await state()).t - leftAt) < 0.3, `Long cut starts where it was left (${leftAt.toFixed(2)})`);
  await page.locator(".rvc button", { hasText: "Next" }).click();
  await waitFor(async () => (await playingName()) === "Extended cut", "the Next button goes to Extended cut");
  await srcIs("extended");
  return `Long cut kept ${leftAt.toFixed(2)} s`;
});

await check("Approve: the film is marked Approved and listed as Ready to post", async () => {
  await page.locator("[data-approve]").click();
  await waitFor(async () => (await row("Extended cut").locator(".apv").count()) === 1, "the list marks it");
  assert((await row("Extended cut").locator(".apv").innerText()).includes("Approved"), "the mark isn't Approved");
  const sum = await page.locator("[data-summary]").innerText();
  assert(sum.includes("1 of 3 approved") && sum.includes("Ready to post") && sum.includes("Extended cut"), `the summary says ${sum}`);
  const disk = await page.evaluate((p) => window.__rwPreview.filmJson(p), pathOf("Extended cut"));
  assert(disk.approval === "approved" && disk.set_by_hand.includes("approval"), `film.json has ${JSON.stringify(disk)}`);
});

const NOTE = "Start on the laugh and cut the first two seconds";
await check("a 4:5 film plays whole: bars at the sides, nothing cropped", async () => {
  await page.keyboard.press("ArrowDown");
  await waitFor(async () => (await playingName()) === "Short one", "Down goes to Short one");
  await srcIs("short");
  const fit = await video().evaluate((v) => {
    const r = v.getBoundingClientRect();
    const s = v.parentElement.getBoundingClientRect();
    const scale = Math.min(r.width / v.videoWidth, r.height / v.videoHeight);
    return { fit: getComputedStyle(v).objectFit, box: [r.width, r.height], stage: [s.width, s.height], shown: [v.videoWidth * scale, v.videoHeight * scale], w: v.videoWidth, h: v.videoHeight };
  });
  assert(fit.fit === "contain", `the picture is fitted with ${fit.fit}`);
  assert(Math.abs(fit.box[0] - fit.stage[0]) < 1 && Math.abs(fit.box[1] - fit.stage[1]) < 1, `the player doesn't fill the stage: ${JSON.stringify(fit)}`);
  // Whole: the picture fits inside the player on both sides and touches it on one (no crop, no gap all round).
  assert(fit.shown[0] <= fit.box[0] + 0.5 && fit.shown[1] <= fit.box[1] + 0.5, `the picture is bigger than the player (cropped): ${JSON.stringify(fit)}`);
  assert(Math.abs(fit.shown[1] - fit.box[1]) < 1, `a 4:5 picture should fill the player's height: ${JSON.stringify(fit)}`);
  assert(fit.box[0] / fit.box[1] > 1 && fit.shown[0] < fit.box[0] - 100, `a 4:5 picture in a wide player should have bars at the sides: ${JSON.stringify(fit)}`);
  await page.screenshot({ path: join(SHOTS, `review-${THEME}.png`) });
  return `${fit.w}x${fit.h} shown ${fit.shown.map(Math.round).join("x")} in ${fit.box.map(Math.round).join("x")}`;
});

await check("Needs changes with a note: it goes to the film's chat and is kept in the film's history", async () => {
  await page.locator("[data-changes]").click();
  const box = page.locator(".rvwrite textarea");
  await box.waitFor({ timeout: 3000 });
  assert(await page.locator("[data-send]").isDisabled(), "Send works with no note");
  await box.fill(NOTE);
  await page.locator("[data-send]").click();
  await waitFor(async () => (await row("Short one").locator(".apv").count()) === 1, "the list marks it");
  assert((await row("Short one").locator(".apv").innerText()).includes("Needs changes"), "the mark isn't Needs changes");
  assert((await page.locator("[data-note]").innerText()).includes(NOTE), "the note isn't shown");
  const sent = await waitFor(async () => (await page.evaluate(() => window.__rwPreview.harnessSends())).find((s) => s.path.endsWith("Short one")), "the film's chat got the note");
  assert(sent.text.includes(NOTE) && sent.text.includes("Short one"), `the chat got ${sent.text}`);
  await page.locator('[data-sent="sent"]').waitFor({ timeout: 3000 });
  const log = await page.evaluate((p) => window.__rwPreview.approvalLog(p), pathOf("Short one"));
  assert(log.length === 1 && log[0].approval === "changes" && log[0].note === NOTE && log[0].by === "you", `approval_log is ${JSON.stringify(log)}`);
  // The chat's turn on the film writes its own review; the user's goes back when the turn ends, and the screen says so.
  await page.waitForTimeout(400);
  const hand = (await page.evaluate((p) => window.__rwPreview.filmJson(p), pathOf("Short one"))).set_by_hand;
  await page.evaluate(([p, hand]) => window.__rwPreview.chatWritesFilm(p, { approval: "approved", approval_note: "", set_by_hand: hand }), [pathOf("Short one"), hand]);
  await page.locator("[data-kept]").waitFor({ timeout: 8000 });
  const after = await page.evaluate((p) => window.__rwPreview.filmJson(p), pathOf("Short one"));
  assert(after.approval === "changes" && after.approval_note === NOTE, `the user's review wasn't put back: ${JSON.stringify(after)}`);
  assert((await row("Short one").locator(".apv").innerText()).includes("Needs changes"), "the list shows the chat's review");
  return sent.text.split("\n")[0];
});

await check("the Library marks each film's review", async () => {
  await page.locator("[data-leave]").click();
  await page.waitForSelector(".pgrid div.pc .nm", { timeout: 5000 });
  const marks = async () => ({
    long: await card("Long cut").locator(".apv").count(),
    ext: (await card("Extended cut").locator(".apv").innerText().catch(() => "")).trim(),
    short: (await card("Short one").locator(".apv").innerText().catch(() => "")).trim(),
  });
  const m = await marks();
  assert(m.long === 0 && m.ext === "Approved" && m.short === "Needs changes", `the Library shows ${JSON.stringify(m)}`);
  await page.screenshot({ path: join(SHOTS, `library-${THEME}.png`) });
});

await check("restart: the reviews, the Library's marks and where each film was left are read back", async () => {
  // The chat sets a review in film.json too (the user hasn't reviewed Long cut).
  await page.evaluate((p) => window.__rwPreview.chatWritesFilm(p, { approval: "approved" }), pathOf("Long cut"));
  await start();
  const ext = (await card("Extended cut").locator(".apv").innerText()).trim();
  const short = (await card("Short one").locator(".apv").innerText()).trim();
  const long = (await card("Long cut").locator(".apv").innerText()).trim();
  assert(ext === "Approved" && short === "Needs changes" && long === "Approved", `after the restart the Library shows ${ext} | ${short} | ${long}`);
  // Review all films from the project's own button.
  await page.locator(".pj", { hasText: "Interview" }).click();
  await page.locator("[data-review-project]").click();
  await review().waitFor({ timeout: 5000 });
  const sum = await page.locator("[data-summary]").innerText();
  assert(sum.includes("2 of 3 approved") && sum.includes("Long cut") && sum.includes("Extended cut") && !/Ready to post[\s\S]*Short one/.test(sum), `the summary says ${sum}`);
  await row("Long cut").click();
  await srcIs("long");
  await waitFor(async () => Math.abs((await state()).t - leftAt) < 0.3, `Long cut starts where it was left before the restart (${leftAt.toFixed(2)})`);
  await row("Short one").click();
  assert((await page.locator("[data-note]").innerText()).includes(NOTE), "Short one's note isn't shown after the restart");
  await page.locator("[data-leave]").click();
  return sum.replace(/\s+/g, " ");
});

await check("the note is in the film's chat history after the restart", async () => {
  await card("Short one").dblclick();
  const user = page.locator(".um", { hasText: NOTE });
  await user.first().waitFor({ timeout: 10000 });
  await page.keyboard.press("Control+l");
  await page.waitForSelector(".pgrid div.pc .nm", { timeout: 10000 });
});

await check("a project's right-click: Review all films", async () => {
  await page.locator(".pj", { hasText: "Interview" }).click({ button: "right" });
  const item = page.getByText("Review all films (3)");
  await item.waitFor({ timeout: 3000 });
  await item.click();
  await review().waitFor({ timeout: 5000 });
  assert((await page.locator(".rvf").count()) === 3, "not the project's three films");
  await page.keyboard.press("Escape");
  await page.waitForSelector(".pgrid div.pc .nm", { timeout: 5000 });
});

await check("a film with its Shorts: Review with its shorts", async () => {
  await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
  await card("Long cut").click();
  const button = page.locator("[data-review-shorts]");
  await button.waitFor({ timeout: 3000 });
  await button.click();
  await review().waitFor({ timeout: 5000 });
  const names = await page.locator(".rvf").evaluateAll((els) => els.map((e) => e.dataset.film));
  assert(JSON.stringify(names) === JSON.stringify(["Long cut", "Short one"]), `the review has ${names}`);
  // A film is open in the Edit view (Short one, from the check before): the keys still drive the Review player.
  assert(await page.locator("[data-back]").count(), "no film is open behind the Library");
  await srcIs("long");
  await page.keyboard.press("Space");
  await waitFor(async () => !(await state()).paused, "Space plays the Review player with a film open");
  await page.keyboard.press("k");
  await waitFor(async () => (await state()).paused, "K pauses it");
});

await check("Play back to back: when a film ends, the next one plays", async () => {
  await page.locator(".rvb2b input").check();
  await srcIs("long");
  await video().evaluate((v) => (v.currentTime = v.duration - 0.4));
  await page.locator("[data-play]").click();
  await waitFor(async () => (await playingName()) === "Short one", "the next film comes up", 6000);
  await srcIs("short");
  await waitFor(async () => !(await state()).paused && (await state()).t > 0.2, "and plays");
  await page.keyboard.press("k");
});

await check("every control on the Review screen says what it does", async () => {
  const bare = await review().evaluate((r) =>
    [...r.querySelectorAll("button, input, textarea, label, video")]
      .filter((e) => e.tagName !== "VIDEO")
      // The app shows a control's title as its own tooltip (data-tip); a box inside a label has the label's.
      .filter((e) => !((e.getAttribute("title") || e.getAttribute("data-tip") || "").trim() || e.closest("label[title], label[data-tip]")))
      .map((e) => e.outerHTML.slice(0, 80)),
  );
  assert(!bare.length, `no tooltip on ${bare.join(" | ")}`);
  await page.screenshot({ path: join(SHOTS, `review-two-${THEME}.png`) });
});

await check("no page errors", async () => assert(!errors.length, errors.join("\n")));

await browser.close();
rmSync(clips, { recursive: true, force: true });
console.log(`\n${results.length - failed}/${results.length} passed (${THEME})`);
process.exit(failed ? 1 : 0);
