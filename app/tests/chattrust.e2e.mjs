// A question Claude Code asks on this PC before a film chat carries on (0.9.2). Claude Code 2.1 asks
// "Quick safety check: Is this a project you created or one you trust?" in every new folder; 0.9.1
// showed it as squashed text ("Accessingworkspace:…Isthisaprojectyoucrea") in a "Claude stopped" card
// with no way to answer, so the chat never worked in a new film (newcomer test, Dec 15).
// On the browser preview (?chats=1&liveq=trust|other), the film chat's first message meets the question
// as the engine's film-harness "question" event, and the turn waits for harness_live_answer:
//   1. trust: a card says "Claude Code asks whether to trust this film's folder", names the folder
//      Claude Code's own question names, and has Trust this folder and Not now; Trust this folder
//      sends an explicit yes and no choice number, and the message carries on;
//   2. Not now sends neither a yes nor a choice, and the message ends with one plain line;
//   3. any other question shows as the terminal shows it (lines and runs of spaces kept), with its own
//      choices and Cancel; a choice goes to Claude Code and the message carries on;
//   3b. a choice of Claude Code's own that reads like the card's Cancel (?liveq=alike): each button sends
//      its own answer (the card's Cancel leaves the question unanswered);
//   4. when Claude Code's screen changed before the answer could be typed (?liveq=changed), the
//      question it shows now is asked on a new card that says the earlier answer confirmed nothing.
// This suite proves the chat's side only: the card, and what it sends. The preview stands in for the
// engine here and refuses what the engine refuses (a choice number for the trust question). What the
// engine reads from Claude Code's screen, what it types and when are proven in
// crates/rw-studio/src/live.rs (mod questions, mod answering: a stand-in terminal) and harness.rs
// (a_live_question_waits_for_its_own_answer_or_stop).
// Run in both themes (from app/, the preview running):
//   RW_PREVIEW_URL=http://127.0.0.1:1577/ RW_THEME=dark node tests/chattrust.e2e.mjs
//   RW_PREVIEW_URL=http://127.0.0.1:1577/ RW_THEME=light node tests/chattrust.e2e.mjs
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

const REPLY = "The first clip is a little brighter now.";
const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** The studio with the Director open on a film whose chat has no other question waiting; one message sent. */
async function sent(liveq) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director"], manual: ["director"] }, onboarded: true }));
  }, THEME);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + `?chats=1&liveq=${liveq}`);
  await page.getByText("Front Desk Tour", { exact: true }).waitFor({ timeout: 60000 });
  await page.getByText("Front Desk Tour", { exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".comp textarea")?.getAttribute("placeholder") === "Ask for anything", null, { timeout: 15000 });
  assert((await page.evaluate(() => document.documentElement.classList.contains("dark"))) === (THEME === "dark"), "theme");
  await page.fill('.comp textarea[aria-label="Ask the Director"]', "make the first clip a bit brighter");
  await page.keyboard.press("Enter");
  return { page, ctx, errors };
}
const answers = (page) => page.evaluate(() => window.__rwPreview.liveAnswers());
const replyShown = (page) => page.waitForFunction((r) => document.body.innerText.includes(r), REPLY, { timeout: 10000 });

await check(`${THEME}: 1. the trust question is a plain card; Trust this folder answers it and the chat carries on`, async () => {
  const { page, ctx, errors } = await sent("trust");
  const card = page.locator('.qcard[data-live="trust"]');
  await card.waitFor({ timeout: 10000 });
  const head = (await card.locator(".qh").innerText()).trim();
  assert(head === "Claude Code asks whether to trust this film's folder", head);
  const body = await card.innerText();
  assert(body.includes("D:/Library/New project/Film A"), `the folder isn't named: ${body}`);
  assert(!/Isthisaproject|Accessingworkspace/.test(await page.locator(".director, body").first().innerText()), "squashed text shown");
  const buttons = await card.locator("button").allInnerTexts();
  assert(JSON.stringify(buttons.map((b) => b.trim())) === JSON.stringify(["Trust this folder", "Not now"]), JSON.stringify(buttons));
  assert(!(await page.getByText("Claude stopped").count()), "a Claude stopped card shows while it asks");
  await card.screenshot({ path: join(SHOTS, `chattrust-card-${THEME}.png`) });
  await card.locator('button[data-action="trust"]').click();
  await replyShown(page);
  const a = await answers(page);
  assert(a.length === 1 && a[0].yes === true && a[0].choice === null, `the engine was sent ${JSON.stringify(a)} (Trust this folder is an explicit yes with no choice number; the engine types Claude Code's one yes)`);
  // The card claims only what the engine checked: the folder is the one Claude Code's question names.
  assert(!/Only this folder is trusted/.test(body), `an unproven claim is on the card: ${body}`);
  assert(/the folder its question names/.test(body), body);
  assert(!(await card.locator("[data-live-again]").count()), "a first question is marked as asked again");
  assert((await card.locator(".qdone").innerText()).replace(/\s+/g, " ").trim() === "Answered: Trust this folder", await card.locator(".qdone").innerText());
  assert(!(await page.getByText("Claude stopped").count()), "a Claude stopped card after trusting");
  await page.screenshot({ path: join(SHOTS, `chattrust-after-${THEME}.png`) });
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return head;
});

await check(`${THEME}: 2. Not now leaves it unanswered and the message ends with one plain line`, async () => {
  const { page, ctx } = await sent("trust");
  const card = page.locator('.qcard[data-live="trust"]');
  await card.waitFor({ timeout: 10000 });
  await card.locator('button[data-action="not-now"]').click();
  await page.waitForFunction(() => document.body.innerText.includes("Not trusted yet."), null, { timeout: 10000 });
  const a = await answers(page);
  assert(a.length === 1 && a[0].choice === null && a[0].yes === false, `Not now sent ${JSON.stringify(a)}`);
  const lines = await page.getByText("Not trusted yet.").count();
  assert(lines === 1, `${lines} failure lines`);
  assert(!(await page.getByText(REPLY).count()), "it carried on");
  await ctx.close();
});

await check(`${THEME}: 3. another question shows as the terminal shows it, with its choices and Cancel; a choice carries on`, async () => {
  const { page, ctx } = await sent("other");
  const card = page.locator('.qcard[data-live="other"]');
  await card.waitFor({ timeout: 10000 });
  const screen = await card.locator("pre.livq-screen").innerText();
  assert(screen.includes("A new setting needs your answer:\n"), JSON.stringify(screen));
  assert(screen.includes("Keep going with the     change?"), `spaces lost: ${JSON.stringify(screen)}`);
  assert(screen.includes("\n  2. No, stop\n"), `lines lost: ${JSON.stringify(screen)}`);
  const ws = await card.locator("pre.livq-screen").evaluate((e) => getComputedStyle(e).whiteSpace);
  assert(ws === "pre-wrap", ws);
  const buttons = (await card.locator("button").allInnerTexts()).map((b) => b.trim());
  assert(JSON.stringify(buttons) === JSON.stringify(["Yes, continue", "No, stop", "Cancel"]), JSON.stringify(buttons));
  await card.screenshot({ path: join(SHOTS, `chattrust-other-${THEME}.png`) });
  await card.locator("button", { hasText: "No, stop" }).click();
  await replyShown(page);
  const a = await answers(page);
  assert(a.length === 1 && a[0].choice === 1 && a[0].yes === false, JSON.stringify(a));
  assert(!(await card.locator(".livq-folder").count()), "a folder is named on a question that isn't the folder's trust");
  await ctx.close();
});

await check(`${THEME}: 3b. a choice of Claude Code's that reads like the card's Cancel: each button sends its own answer`, async () => {
  // The card's own Cancel leaves the question unanswered, even when one of Claude Code's choices has the same words.
  let { page, ctx } = await sent("alike");
  let card = page.locator('.qcard[data-live="other"]');
  await card.waitFor({ timeout: 10000 });
  const buttons = (await card.locator("button").allInnerTexts()).map((b) => b.trim());
  assert(JSON.stringify(buttons) === JSON.stringify(["Yes, go ahead", "Cancel", "Cancel"]), JSON.stringify(buttons));
  await card.locator('button[data-action="cancel"]').click();
  await page.waitForFunction(() => document.body.innerText.includes("You didn't answer Claude Code's question"), null, { timeout: 10000 });
  let a = await answers(page);
  assert(a.length === 1 && a[0].choice === null && a[0].yes === false, `the card's Cancel sent ${JSON.stringify(a)} (it must leave the question unanswered)`);
  await ctx.close();
  // Claude Code's own Cancel is its choice 2 (counted from 0: 1).
  ({ page, ctx } = await sent("alike"));
  card = page.locator('.qcard[data-live="other"]');
  await card.waitFor({ timeout: 10000 });
  await card.locator('button[data-action="pick-1"]').click();
  await replyShown(page);
  a = await answers(page);
  assert(a.length === 1 && a[0].choice === 1 && a[0].yes === false, JSON.stringify(a));
  await ctx.close();
});

await check(`${THEME}: 4. the screen changed before the answer was typed: what it asks now is a new card, and it says so`, async () => {
  const { page, ctx } = await sent("changed");
  const first = page.locator('.qcard[data-live="trust"]');
  await first.waitFor({ timeout: 10000 });
  await first.locator('button[data-action="trust"]').click();
  const second = page.locator('.qcard[data-live="other"]');
  await second.waitFor({ timeout: 10000 });
  const note = (await second.locator("[data-live-again]").innerText()).replace(/\s+/g, " ").trim();
  assert(/confirmed nothing/.test(note), note);
  const color = await second.locator("[data-live-again]").evaluate((e) => getComputedStyle(e).color);
  const [r, g, b] = color.match(/\d+/g).map(Number);
  assert(!(r > 150 && g < 110 && b < 110), `the note is red: ${color}`);
  const buttons = (await second.locator("button").allInnerTexts()).map((x) => x.trim());
  assert(JSON.stringify(buttons) === JSON.stringify(["Yes, continue", "No, stop", "Cancel"]), `the new question's own choices: ${JSON.stringify(buttons)}`);
  assert(!(await page.getByText(REPLY).count()), "the message carried on before the new question was answered");
  await second.screenshot({ path: join(SHOTS, `chattrust-again-${THEME}.png`) });
  await second.locator('button[data-action="cancel"]').click();
  await page.waitForFunction(() => document.body.innerText.includes("You didn't answer Claude Code's question"), null, { timeout: 10000 });
  const a = await answers(page);
  assert(JSON.stringify(a.map((x) => [x.yes, x.choice])) === JSON.stringify([[true, null], [false, null]]), JSON.stringify(a));
  assert(!(await page.getByText(REPLY).count()), "it carried on");
  await ctx.close();
  return note;
});

await browser.close();
console.log(failed ? `${failed} FAILED` : "ALL PASSED");
process.exit(failed ? 1 : 0);
