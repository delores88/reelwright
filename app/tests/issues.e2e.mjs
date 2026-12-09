// Headless checks that the three places counting a film's waiting questions agree, driven through
// the browser preview in the light and the dark theme: the Director's Issues tab (its number), the
// Issues list (its rows) and the status bar ("Needs you: n").
//   - issues=1: Shelf Reset Basics' writer asks which cost figure to use (options, a real question
//     id); an earlier writer question was answered and a Director question ended unanswered. All
//     three read 1, the list holds the open question only; answering it with "$12K" sends the
//     answer to the waiting writer (the preview's question_answer) and all three drop to 0, and stay
//     there.
//   - issues=typed: the writer's question wants typed words, no options (rw-agents allows one with
//     allow_text). The three must give it the same count; typing the answer clears all three.
// Screenshots of each state go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/issues.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
mkdirSync(SHOTS, { recursive: true });
const FILM = "Shelf Reset Basics";
const OPEN_Q = "Which one is the cost total?";
const ANSWERED_Q = "store sign or the empty shelf";
const ENDED_Q = "keep its music";
const TYPED_Q = "What should the end card say";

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

/** The film open in `theme`, with Issues stacked on the Director, once its chat has loaded. */
async function open(theme, issues, waitFor) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem(
      "reelwright.window.v1",
      JSON.stringify({ theme: t, view: "studio", mode: "manual", open: { auto: ["director"], manual: ["director", "issues"] }, rowHeight: 300, onboarded: true }),
    );
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(`${URL0}?film=${encodeURIComponent(FILM)}&issues=${issues}`);
  await page.waitForSelector("[data-issues-count]", { timeout: 30000 });
  await page.waitForFunction((t) => document.querySelector(".director")?.textContent?.includes(t), waitFor, { timeout: 20000 });
  // The theme really applied: the window colour (--win) differs between the two.
  const set = await page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--win").trim());
  return { page, ctx, errors, set };
}

const tab = (page, name) => page.locator(".director .dh .t", { hasText: name });

/** The three counts as the screen shows them: the Issues tab's number, the Issues list's rows (and
 *  their text), and the status bar's "Needs you" (0 when it is not shown). */
async function counts(page) {
  await tab(page, "Issues").click();
  await page.waitForSelector("[data-issues]", { timeout: 5000 });
  const n = Number((await page.locator("[data-issues-count]").innerText()).trim());
  const rows = await page.locator("[data-issues] [data-issue]").allInnerTexts();
  const empty = await page.locator("[data-issues] .dempty").allInnerTexts();
  const need = await page.locator(".need").allInnerTexts();
  const m = need.join(" ").match(/Needs you:\s*(\d+)/);
  await tab(page, "Director").click();
  return { tab: n, rows, empty, needs: m ? Number(m[1]) : 0, needText: need.join(" ").trim() };
}
const show = (c) => `tab ${c.tab}, list ${c.rows.length} row${c.rows.length === 1 ? "" : "s"}${c.empty.length ? " (No issues)" : ""}, status bar ${c.needText ? `"${c.needText}"` : "no Needs you"}`;
/** Wait for the tab's number to read `n`, then read all three. */
async function settleAt(page, n) {
  await page.waitForFunction((want) => Number(document.querySelector("[data-issues-count]")?.textContent?.trim()) === want, n, { timeout: 5000 }).catch(() => {});
  return counts(page);
}

for (const theme of ["light", "dark"]) {
  await check(`${theme}: one open writer question — the tab, the list and the status bar all read 1; an answered and an ended question never count`, async () => {
    const { page, ctx, errors, set } = await open(theme, "1", OPEN_Q);
    try {
      const chat = (await page.locator(".director").innerText()).replace(/\s+/g, " ");
      assert(chat.includes(ANSWERED_Q) && chat.includes(ENDED_Q), "the answered and the ended question are in the film's chat");
      const c = await counts(page);
      assert(c.tab === 1 && c.rows.length === 1 && c.needs === 1, `all three should read 1: ${show(c)}`);
      assert(c.rows[0].includes(OPEN_Q), `the list's row is the open question: ${c.rows[0]}`);
      assert(!c.rows.join(" ").includes(ANSWERED_Q) && !c.rows.join(" ").includes(ENDED_Q), `no answered or ended question in the list: ${c.rows.join(" | ")}`);
      await tab(page, "Issues").click();
      await page.screenshot({ path: join(SHOTS, `issues-open-${theme}.png`) });
      await tab(page, "Director").click();
      assert(!errors.length, errors.join(" | "));
      return `${show(c)}; --win ${set}`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: answering it with an option clears the tab, the list and the status bar`, async () => {
    const { page, ctx, errors } = await open(theme, "1", OPEN_Q);
    try {
      const card = page.locator(".qcard", { hasText: OPEN_Q });
      await card.locator(".qrow", { hasText: "$12K" }).click();
      await card.locator(".qdone").waitFor({ timeout: 5000 });
      const done = (await card.locator(".qdone").innerText()).replace(/\s+/g, " ").trim();
      assert(/Answered: \$12K/.test(done) && done.includes("the writer carries on"), `the card says it was answered: ${done}`);
      const c = await settleAt(page, 0);
      assert(c.tab === 0 && c.rows.length === 0 && c.empty.length === 1 && c.needs === 0, `all three should read 0: ${show(c)}`);
      // The answer reached the waiting writer: nothing reopens the question or says it went nowhere.
      await page.waitForTimeout(1500);
      const later = await counts(page);
      const chat = (await page.locator(".director").innerText()).replace(/\s+/g, " ");
      assert(later.tab === 0 && later.needs === 0, `still 0 a moment later: ${show(later)}`);
      assert(!/did not reach|no longer waiting/i.test(chat), "the chat says the answer did not reach the writer");
      await tab(page, "Issues").click();
      await page.screenshot({ path: join(SHOTS, `issues-answered-${theme}.png`) });
      assert(!errors.length, errors.join(" | "));
      return `${show(c)}; the card reads "${done}"`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the writer's typed-answer question (no options) gets one count in all three, and typing the answer clears it`, async () => {
    const { page, ctx, errors } = await open(theme, "typed", TYPED_Q);
    try {
      const c = await counts(page);
      await tab(page, "Issues").click();
      await page.screenshot({ path: join(SHOTS, `issues-typed-${theme}.png`) });
      await tab(page, "Director").click();
      assert(c.tab === c.rows.length && c.tab === c.needs, `the three disagree: ${show(c)}`);
      assert(c.tab === 1, `the writer is waiting for this answer, so it counts: ${show(c)}`);
      const card = page.locator(".qcard", { hasText: TYPED_Q });
      await card.getByLabel("Your answer").fill("Open every day, 7 to 10");
      await card.getByLabel("Your answer").press("Enter");
      await card.locator(".qdone").waitFor({ timeout: 5000 });
      const after = await settleAt(page, 0);
      assert(after.tab === 0 && after.rows.length === 0 && after.needs === 0, `all three should read 0 after the answer: ${show(after)}`);
      assert(!errors.length, errors.join(" | "));
      return `${show(c)}; answered: ${show(after)}`;
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
