// The AI sets each new clip's look and sound from the start (0.9.0, state/firstpass.ts; the brief:
// "AI is setting each setting from the get go and user can override"). On the browser preview:
// the edit as it opens asks nothing; a new edit sends the film's chat the prepared request on its
// own; clips the chat put there itself ask nothing; a request waits while a message runs, then goes;
// turned off ("AI sets each clip", kept in film.json), the same request waits behind one click and
// leaves out a clip the user set by hand; a clip the chat made plays with nothing set and its
// request names its Finish file, once; the switch pressed as New film's dialog closes is the new
// film's (before, for a moment the window still had the last film open and turned it off there).
// Run in both themes:
//   RW_PREVIEW_URL=http://127.0.0.1:1517/ RW_THEME=dark node tests/firstpass.e2e.mjs
//   RW_PREVIEW_URL=http://127.0.0.1:1517/ RW_THEME=light node tests/firstpass.e2e.mjs
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");

let failed = 0;
async function check(name, fn) {
  try {
    const note = await fn();
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name} — ${e?.stack ?? e}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const context = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
const errors = [];
await context.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
await context.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, open: { auto: ["director", "edit", "look", "mixer"], manual: ["director", "edit", "look", "mixer"] } }));
}, THEME);

async function open(query, { answer = true } = {}) {
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  await page.waitForSelector("[data-firstpass] .fpass-sw", { timeout: 30000 });
  await page.waitForFunction(() => window.__rwPreview.timeline() !== null, null, { timeout: 10000 });
  if (answer) await answerTheWriter(page);
  return page;
}
/** The sample film's chat has the writer's question open: a request waits for its answer. */
async function answerTheWriter(page) {
  const card = page.locator(".qcard", { hasText: "cost total" }).first();
  await card.waitFor({ timeout: 5000 });
  await card.locator(".qrow", { hasText: "$12K" }).click();
  await card.locator(".qdone").waitFor({ timeout: 5000 });
}
const sends = (page) => page.evaluate(() => window.__rwPreview.harnessSends());
async function sendsWhen(page, n, ms, what) {
  const end = Date.now() + ms;
  let s = await sends(page);
  while (s.length < n && Date.now() < end) {
    await page.waitForTimeout(100);
    s = await sends(page);
  }
  assert(s.length >= n, `${what}: ${s.length} sent`);
  return s;
}
/** The Edit dock's New button (or More's New edit… when it doesn't fit), then the kind of new edit. */
async function newEdit(page, label) {
  const own = page.locator(".edhb button", { hasText: /^New/ });
  if (await own.isVisible()) await own.click();
  else {
    await page.locator(".edhb button", { hasText: /^More/ }).click();
    await page.locator(".pop .pr", { hasText: "New edit…" }).first().click();
  }
  await page.locator(".pop .pr", { hasText: label }).first().click();
  // 0.9.2: with an edit already there, Reelwright asks before it replaces it.
  const replaceOk = page.locator(".dlg button", { hasText: "Replace the edit" });
  if (await replaceOk.waitFor({ timeout: 700 }).then(() => true, () => false)) await replaceOk.click();
}
const NOTE = `"AI sets the look and sound of new clips" is on`;

await check("1. the edit as it opens asks nothing; the switch is on", async () => {
  const page = await open("?chats=1");
  await page.waitForTimeout(2500);
  assert((await sends(page)).length === 0, "the clips already on the edit were sent");
  assert((await page.locator(".fpass-sw").getAttribute("aria-pressed")) === "true", "the switch isn't on");
  await page.locator("[data-firstpass]").screenshot({ path: join(SHOTS, `firstpass-on-${THEME}.png`) });
  await page.close();
});

await check("2. a new edit from the film's clips sends the film's chat the prepared request on its own", async () => {
  const page = await open("?chats=1");
  await newEdit(page, "From the film's clips");
  const [s] = await sendsWhen(page, 1, 6000, "nothing was sent");
  const files = [...new Set(window_files(await page.evaluate(() => window.__rwPreview.timeline())))];
  assert(/^Set the look, sound and fixes of the clips just put on the edit/.test(stripped(s.text)), s.text.slice(0, 200));
  for (const f of files) assert(s.text.includes(f), `${f} isn't in the request`);
  assert(s.text.includes("edit/timeline.json") && s.text.includes("SETTINGS.md") && s.text.includes("set_by_hand") && s.text.includes(NOTE), s.text);
  await page.waitForTimeout(2500);
  assert((await sends(page)).length === 1, "sent twice");
  await page.close();
  return `${files.length} files in one request`;
});

await check("3. clips the chat put on the edit itself ask nothing", async () => {
  const page = await open("?chats=1");
  const tl = await page.evaluate(() => window.__rwPreview.timeline());
  const track = tl.tracks.find((t) => t.kind === "video");
  const last = track.items.filter((i) => i.kind === "clip").at(-1);
  const end = Math.max(...track.items.map((i) => i.at + ((i.out ?? 0) - (i.in ?? 0)) / (i.speed || 1)));
  track.items.push({ ...structuredClone(last), id: "chat-new", source: "out/clips/added-by-the-chat.mp4", at: end, link: undefined, effects: {} });
  await page.evaluate((t) => window.__rwPreview.chatWritesTimeline(t), tl);
  await page.waitForFunction(() => document.querySelector('[data-item="chat-new"]') !== null, null, { timeout: 5000 });
  await page.waitForTimeout(2500);
  assert((await sends(page)).length === 0, "the chat's own clip was sent to it");
  await page.close();
});

await check("4. while a message runs the request waits, then goes", async () => {
  const page = await open("?chats=1&turnms=3000");
  await newEdit(page, "From the film's clips");
  await sendsWhen(page, 1, 6000, "the first request wasn't sent");
  await newEdit(page, "From the film's assets");
  await page.waitForSelector(".fpass-st", { timeout: 4000 });
  const st = (await page.locator(".fpass-st").first().innerText()).trim();
  assert(/^AI sets \d+ new clips? next$/.test(st), st);
  assert((await sends(page)).length === 1, "sent while a message was running");
  await page.locator("[data-firstpass]").screenshot({ path: join(SHOTS, `firstpass-waiting-${THEME}.png`) });
  const s = await sendsWhen(page, 2, 8000, "the waiting request didn't go when the message ended");
  assert(s[1].at - s[0].at >= 2900, `sent ${s[1].at - s[0].at} ms after the first, while it ran`);
  assert(s[1].text.includes("assets/"), s[1].text.slice(0, 200));
  await page.close();
  return st;
});

await check("5. off: the request waits behind one click, and leaves out a clip set by hand", async () => {
  const page = await open("?chats=1&aiclips=off");
  assert((await page.locator(".fpass-sw").getAttribute("aria-pressed")) === "false", "the switch isn't off");
  await newEdit(page, "From the film's assets");
  await page.waitForSelector("[data-firstpass-ask]", { timeout: 5000 });
  await page.waitForTimeout(1500);
  assert((await sends(page)).length === 0, "sent while off");
  // The user mutes one sound clip by hand (the item menu marks it set by hand).
  const tl = await page.evaluate(() => window.__rwPreview.timeline());
  const audio = tl.tracks.filter((t) => t.kind === "audio").flatMap((t) => t.items.filter((i) => i.kind === "clip"));
  const mine = audio.find((a) => !a.link) ?? audio[0];
  await page.locator(`[data-item="${mine.id}"]`).first().click({ button: "right" });
  await page.locator(".pop .pr", { hasText: "Mute this clip" }).first().click();
  await page.waitForFunction((id) => JSON.stringify(window.__rwPreview.timeline()).includes(`"item.muted"`), mine.id, { timeout: 5000 });
  const label = (await page.locator("[data-firstpass-ask]").innerText()).trim();
  await page.locator("[data-firstpass]").screenshot({ path: join(SHOTS, `firstpass-off-${THEME}.png`) });
  await page.locator("[data-firstpass-ask]").click();
  const [s] = await sendsWhen(page, 1, 4000, "the click sent nothing");
  assert(!s.text.includes(NOTE), "the click's request says it was sent on its own");
  assert(!s.text.includes(mine.source), `${mine.source}, set by hand, was asked about`);
  await page.close();
  return `"${label}"; ${mine.source} (muted by hand) left out`;
});

await check("6. the switch is the film's (film.json ai_sets_new_clips); turned on, what waits goes", async () => {
  const page = await open("?chats=1&aiclips=off");
  await newEdit(page, "From the film's clips");
  await page.waitForSelector("[data-firstpass-ask]", { timeout: 5000 });
  await page.locator(".fpass-sw").click();
  await page.waitForFunction(() => window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.ai_sets_new_clips === true, null, { timeout: 4000 });
  const [s] = await sendsWhen(page, 1, 5000, "turning it on didn't send what waited");
  await page.locator(".fpass-sw").click();
  await page.waitForFunction(() => window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.ai_sets_new_clips === false, null, { timeout: 4000 });
  await page.close();
  return `on sent ${s.text.length} characters; off written back`;
});

await check("7. a clip the chat made plays with nothing set: in a film with an edit it isn't asked about until the user picks Change only <file>; then its request waits for the writer's answer, names its Finish file, once", async () => {
  const page = await open("?clip=1&chats=1", { answer: false });
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await page.waitForTimeout(2500);
  assert((await sends(page)).length === 0, "sent while the writer's question waited for its answer");
  await answerTheWriter(page);
  // 0.9.2: the film has an edit, which is what its export is made from: the file in the player isn't
  // what the export has, so the AI isn't asked to set it until the user says to change that file.
  await page.waitForTimeout(2500);
  assert((await sends(page)).length === 0, "the file in the player was asked about while the panels wait on the edit's clip");
  await page.locator("[data-session-look] [data-file-only]").click({ timeout: 5000 });
  const [s] = await sendsWhen(page, 1, 6000, "the clip in the player wasn't asked about once Change only <file> was picked");
  assert(s.text.includes("edit/finish/out/reelwright-launch-16x9.mp4.json") && s.text.includes("playing in the player"), s.text.slice(0, 300));
  const box = page.locator("label.fpass-check", { hasText: "AI sets the look and sound of new clips" }).first();
  assert(await box.locator("input").isChecked(), "Finish's switch isn't on");
  await box.screenshot({ path: join(SHOTS, `firstpass-finish-${THEME}.png`) });
  await page.reload();
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await answerTheWriter(page);
  await page.locator("[data-session-look] [data-file-only]").click({ timeout: 5000 });
  await page.waitForTimeout(3000);
  assert((await sends(page)).length === 0, "asked again when it played again");
  await page.close();
});

await check("8. a film made with New film: the switch pressed the moment the dialog closes turns the AI off for that film, the one the title bar names, and leaves the film open before alone", async () => {
  const page = await open("?chats=1", { answer: false });
  const NAME = "Switch right away";
  const before = await page.evaluate(() => window.__rwPreview.filmOpened());
  const was = await page.evaluate((p) => window.__rwPreview.filmJson(p), before);
  // A Library folder that takes a second to read, as a real one can: the scan after the film is made waits.
  await page.evaluate(() => window.__rwPreview.holdScan());
  await page.keyboard.press("Control+n");
  const dlg = page.locator('.dlg[aria-label="New film"]');
  await dlg.locator('input[aria-label="Film name"]').fill(NAME);
  await page.evaluate(() => setTimeout(() => window.__rwPreview.finishScan(), 1200));
  await dlg.locator("button", { hasText: "Make an empty film" }).click();
  await page.waitForFunction(() => !document.querySelector('.dlg[aria-label="New film"]'), null, { timeout: 10000 });
  // As the user does: at once, with no wait for anything else.
  const bar = await page.evaluate(() => document.querySelector(".mb .wt-film b")?.textContent ?? null);
  await page.locator("[data-firstpass] .fpass-sw").click({ timeout: 5000 });
  await page.evaluate(() => window.__rwPreview.finishScan());
  await page.waitForFunction((b) => window.__rwPreview.filmOpened() !== b, before, { timeout: 5000 });
  const made = await page.evaluate(() => window.__rwPreview.filmOpened());
  await page.waitForTimeout(800);
  const [mine, old] = await page.evaluate(([m, b]) => [window.__rwPreview.filmJson(m), window.__rwPreview.filmJson(b)], [made, before]);
  const pressed = await page.locator("[data-firstpass] .fpass-sw").getAttribute("aria-pressed");
  await page.locator("[data-firstpass]").screenshot({ path: join(SHOTS, `firstpass-new-film-${THEME}.png`) });
  await page.close();
  assert(made.endsWith(NAME), `the film open is ${made}`);
  assert(mine.ai_sets_new_clips === false && mine.set_by_hand.includes("ai_sets_new_clips"), `the new film's film.json: ai_sets_new_clips ${mine.ai_sets_new_clips}, set_by_hand ${JSON.stringify(mine.set_by_hand)}; the film open before: ${old.ai_sets_new_clips}, ${JSON.stringify(old.set_by_hand)}`);
  assert(old.ai_sets_new_clips === was.ai_sets_new_clips && JSON.stringify(old.set_by_hand) === JSON.stringify(was.set_by_hand), `the film open before changed: ai_sets_new_clips ${old.ai_sets_new_clips}, set_by_hand ${JSON.stringify(old.set_by_hand)}`);
  assert(pressed === "false", `the switch shows ${pressed === "true" ? "on" : pressed}`);
  assert(bar === NAME, `the dialog closed with the title bar on "${bar}", not the new film`);
  return `title bar "${bar}" as the dialog closed; ${NAME}: off, set by hand; the film before: as it was`;
});

function window_files(tl) {
  return tl.tracks.flatMap((t) => t.items.filter((i) => i.kind === "clip").map((i) => i.source));
}
function stripped(text) {
  // The film chat's preamble (state/chat.ts withPreamble) comes first.
  const i = text.indexOf("Set the look");
  return i < 0 ? text : text.slice(i);
}

console.log(`errors: ${errors.length ? errors.join(" | ") : "none"}`);
await browser.close();
if (failed || errors.length) {
  console.log(`${failed} failed`);
  process.exit(1);
}
console.log("all passed");
