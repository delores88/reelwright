// "AI sets each clip" without noise (0.9.2). The newcomer test (Dec 15) saw it send long requests to the
// paid model on its own for the edit's own export playing and for a Short's copied clips, each shown as
// its raw text, and each failure added another "Claude stopped" card. On the browser preview:
//   1. the edit's own export (out/timeline-1.mp4) playing with nothing set asks nothing;
//   2. a copied film's clip (Duplicate, Make a Short) playing with nothing set asks nothing on its
//      own: it waits behind "Let the AI set this clip", is not remembered as asked, and one click sends it;
//   3. two edits made one after the other go as ONE request, shown in the chat as one plain line
//      ("Setting colour and sound for N new clips…"), not the request's text;
//   4. a request that fails leaves one plain line and nothing more goes on its own; the bar offers
//      Retry, and a second failure replaces the first line instead of stacking.
//   5. a file the user adds to a copied film is not lost: nothing is remembered as asked while it
//      waits, and once the copy's chat has been used it is sent on its own like any new clip;
//   6. footage in a folder of the user's named like the app's (export/) is still sent.
// The rule stays: a clip the chat made still gets its request on its own (firstpass.e2e check 7).
// Run in both themes (from app/, the preview running):
//   RW_PREVIEW_URL=http://127.0.0.1:1577/ RW_THEME=dark node tests/firstpass-quiet.e2e.mjs
//   RW_PREVIEW_URL=http://127.0.0.1:1577/ RW_THEME=light node tests/firstpass-quiet.e2e.mjs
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
await context.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
await context.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, open: { auto: ["director", "edit", "look", "mixer"], manual: ["director", "edit", "look", "mixer"] } }));
}, THEME);

async function open(query, { answer = true } = {}) {
  const page = await context.newPage();
  await page.goto(URL0 + query);
  await page.waitForSelector("[data-firstpass] .fpass-sw", { timeout: 60000 });
  await page.waitForFunction(() => window.__rwPreview.timeline() !== null, null, { timeout: 10000 });
  if (answer) await answerTheWriter(page);
  return page;
}
async function answerTheWriter(page) {
  const card = page.locator(".qcard", { hasText: "cost total" }).first();
  await card.waitFor({ timeout: 10000 });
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
async function newEdit(page, label) {
  const own = page.locator(".edhb button", { hasText: /^New/ });
  if (await own.isVisible()) await own.click();
  else {
    await page.locator(".edhb button", { hasText: /^More/ }).click();
    await page.locator(".pop .pr", { hasText: "New edit…" }).first().click();
  }
  await page.locator(".pop .pr", { hasText: label }).first().click();
  // 0.9.2: with an edit already there, Reelwright asks before it replaces it (as tests/firstpass.e2e.mjs answers it).
  const replaceOk = page.locator(".dlg button", { hasText: "Replace the edit" });
  if (await replaceOk.waitFor({ timeout: 700 }).then(() => true, () => false)) await replaceOk.click();
}
const thread = (page) => page.evaluate(() => document.querySelector(".director, .dir, [data-dock='director']")?.innerText ?? document.body.innerText);

/** The file plays in the player (also on a build whose preview has no ?clipfile=, so the check fails there for its own reason). */
async function plays(page, file) {
  await page.evaluate(async (f) => {
    const m = await import("/src/studio/player-state.ts");
    const now = m.sessionClip();
    if (now && now.path !== f) {
      m.setSessionClip({ ...now, path: f, title: f.split("/").pop() });
      m.refreshSource();
    }
  }, file);
}
/** The preview's film has an edit, so the panels act on the edit's clip and the file in the player isn't
 *  asked about (fix/092-edit-target; firstpass.e2e check 7) until the user picks "Change only <file>". */
const fileOnly = (page) => page.locator("[data-file-only]").click({ timeout: 5000 });
/** What a check stored for the film goes with it, also when the check fails: the checks share one browser profile. */
const forget = (page, path) => page.evaluate((p) => { localStorage.removeItem(`rw.firstpass.copy.${p}`); localStorage.removeItem(`rw.firstpass.${p}`); }, path).catch(() => {});
const remembered = (page, path) => page.evaluate((p) => JSON.parse(localStorage.getItem(`rw.firstpass.${p}`) ?? "[]"), path);

await check(`${THEME}: 1. the edit's own export playing with nothing set asks nothing`, async () => {
  const EXPORT = "out/timeline-1.mp4";
  const page = await open(`?clip=1&chats=1&clipfile=${EXPORT}`);
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await plays(page, EXPORT);
  await page.waitForTimeout(6000);
  const s = (await sends(page)).filter((x) => x.text.includes(EXPORT));
  assert(s.length === 0, `the export was sent: ${s.map((x) => x.text.slice(0, 120)).join(" | ")}`);
  await page.close();
});

await check(`${THEME}: 2. a copied film's clip playing with nothing set asks nothing`, async () => {
  const page = await open("?clip=1&chats=1");
  // As Make a Short does for the film it makes (shell/actions.ts duplicateFilms → markCopy).
  const path = await page.evaluate(() => window.__rwPreview.filmOpened());
  await page.evaluate((p) => localStorage.setItem(`rw.firstpass.copy.${p}`, "1"), path);
  await page.evaluate((p) => localStorage.removeItem(`rw.firstpass.${p}`), path);
  try {
  await page.reload();
  await page.waitForSelector("[data-firstpass] .fpass-sw", { timeout: 60000 });
  await answerTheWriter(page);
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await page.waitForTimeout(4500);
  assert((await sends(page)).length === 0, "the copied clip was sent");
  // It waits for a click instead, and nothing says it was asked.
  const ask = page.locator("button[data-firstpass-ask]", { hasText: "Let the AI set this clip" }).first();
  await ask.waitFor({ timeout: 4000 });
  const before = await remembered(page, path);
  assert(before.length === 0, `remembered as asked without being sent: ${JSON.stringify(before)}`);
  await ask.click();
  const s = await sendsWhen(page, 1, 8000, "the click sent nothing");
  await page.waitForTimeout(2500);
  assert((await sends(page)).length === 1, `${(await sends(page)).length} requests for one click`);
  assert(s[0].text.includes("out/reelwright-launch-16x9.mp4"), s[0].text.slice(0, 200));
  const after = await remembered(page, path);
  assert(after.length === 1, `after it was sent: ${JSON.stringify(after)}`);
  } finally {
    await forget(page, path);
    await page.close();
  }
});

await check(`${THEME}: 3. two edits one after the other go as one request, shown as one plain line`, async () => {
  const page = await open("?chats=1");
  const t0 = Date.now();
  await newEdit(page, "From the film's clips");
  await newEdit(page, "From the film's assets");
  const gap = Date.now() - t0;
  await sendsWhen(page, 1, 8000, "nothing was sent");
  await page.waitForTimeout(3500);
  const s = await sends(page);
  assert(s.length === 1, `${s.length} requests for edits made ${gap} ms apart`);
  assert(s[0].text.includes("assets/"), s[0].text.slice(0, 200));
  await page.waitForFunction(() => /Setting colour and sound for \d+ new clips?…/.test(document.body.innerText), null, { timeout: 8000 });
  const body = await page.locator("body").innerText();
  assert(!body.includes("Set the look, sound and fixes"), "the request's text shows in the chat");
  await page.screenshot({ path: join(SHOTS, `firstpass-quiet-line-${THEME}.png`) });
  await page.close();
  return `edits ${gap} ms apart, 1 request`;
});

await check(`${THEME}: 4. a failed request leaves one plain line, nothing more goes on its own, Retry replaces the line`, async () => {
  const page = await open("?chats=1&turnfail=1");
  await newEdit(page, "From the film's clips");
  await sendsWhen(page, 1, 8000, "nothing was sent");
  await page.waitForFunction(() => document.body.innerText.includes("Colour and sound weren't set"), null, { timeout: 8000 });
  // The chat's lines (the Retry button's tooltip says it too).
  const count = () => page.locator(".act", { hasText: "Colour and sound weren't set" }).count();
  assert((await count()) === 1, `${await count()} failure lines`);
  assert(!(await page.getByText("Claude stopped").count()), "a Claude stopped card shows");
  // More clips: nothing goes on its own while the last one failed.
  await newEdit(page, "From the film's assets");
  await page.waitForTimeout(4500);
  assert((await sends(page)).length === 1, "sent again on its own after a failure");
  const retry = page.locator("[data-firstpass-retry]");
  await retry.waitFor({ timeout: 4000 });
  await page.locator("[data-firstpass]").screenshot({ path: join(SHOTS, `firstpass-quiet-retry-${THEME}.png`) });
  await retry.click();
  await sendsWhen(page, 2, 8000, "Retry sent nothing");
  await page.waitForTimeout(1500);
  assert((await count()) === 1, `${await count()} failure lines after Retry failed again`);
  await page.close();
});

await check(`${THEME}: 5. a file the user adds to a copied film is not lost: sent once the copy's chat has been used`, async () => {
  const USER = "assets/new-interview.mp4";
  const page = await open(`?clip=1&chats=1&clipfile=${USER}`);
  const path = await page.evaluate(() => window.__rwPreview.filmOpened());
  await page.evaluate((p) => { localStorage.setItem(`rw.firstpass.copy.${p}`, "1"); localStorage.removeItem(`rw.firstpass.${p}`); }, path);
  try {
  await page.reload();
  await page.waitForSelector("[data-firstpass] .fpass-sw", { timeout: 60000 });
  await answerTheWriter(page);
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  await page.waitForTimeout(4500);
  const during = (await sends(page)).length;
  assert(during === 0, `${during} sent on its own in a fresh copy`);
  const kept = await remembered(page, path);
  assert(kept.length === 0, `the user's file is remembered as asked though nothing was sent: ${JSON.stringify(kept)}`);
  // The copy's first chat message ended: the copy mark goes (firstpass.ts). The file plays again.
  await page.evaluate((p) => localStorage.removeItem(`rw.firstpass.copy.${p}`), path);
  await page.reload();
  await page.waitForSelector("[data-firstpass] .fpass-sw", { timeout: 60000 });
  await answerTheWriter(page);
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  const s = await sendsWhen(page, 1, 8000, "the user's own new file was never sent");
  assert(s[0].text.includes(USER), s[0].text.slice(0, 200));
  return `0 while a fresh copy, ${s.length} after`;
  } finally {
    await forget(page, path);
    await page.close();
  }
});

await check(`${THEME}: 6. footage in the user's own export/ folder is still sent`, async () => {
  const USER = "export/interview.mp4";
  const page = await open(`?clip=1&chats=1&clipfile=${USER}`);
  await page.waitForSelector("[data-session-look] label.fsl", { timeout: 30000 });
  await fileOnly(page);
  const s = await sendsWhen(page, 1, 8000, "not sent");
  assert(s[0].text.includes(USER), s[0].text.slice(0, 200));
  const path = await page.evaluate(() => window.__rwPreview.filmOpened());
  await page.evaluate((p) => localStorage.removeItem(`rw.firstpass.${p}`), path);
  await page.close();
});

await browser.close();
console.log(failed ? `${failed} FAILED` : "ALL PASSED");
process.exit(failed ? 1 : 0);
