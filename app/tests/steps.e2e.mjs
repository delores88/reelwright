// Headless checks that a film chat's steps are folded away, driven through the browser preview in the
// light and the dark theme. The preview's film chat (?chats=1) answers as Codex does: four steps come
// in as the engine's film-harness events ("Read brief.md", "Listed the files in assets", "Searched
// edit/timeline.json for exposure", then a change to edit/timeline.json), and with ?hold=1 its reply
// waits until the test lets it finish.
//   - while it runs, the message shows one line for its steps, the step it is on ("Edit ·
//     edit/timeline.json"), and Show steps; no step has a line of its own. Show steps lists all four
//     in order, the newest running; Hide steps folds them again;
//   - when it ends, the same line says what it did ("Ran 3 commands · edited 1 file") with Show
//     steps, the reply follows, and Show steps lists the four, none running.
// 0.8.1 gave every step its own line as it ran: a newcomer's one-line request showed 19 lines of raw
// PowerShell before the reply (newcomer test, step 9).
// Screenshots of each state go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/steps.e2e.mjs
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

const STEPS = ["Command Read brief.md", "Command Listed the files in assets", "Command Searched edit/timeline.json for exposure", "Edit edit/timeline.json"];
const REPLY = "The first clip is a little brighter now.";

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** The studio in `theme` with the Director open, its film chat ready for a message. */
async function open(theme) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director"], manual: ["director"] }, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + "?chats=1&hold=1");
  await page.waitForSelector('.comp textarea[aria-label="Ask the Director"]', { timeout: 30000 });
  // The film whose chat has no question waiting (the first sample film's writer asks one).
  await page.getByText("Front Desk Tour", { exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".comp textarea")?.getAttribute("placeholder") === "Ask for anything", null, { timeout: 15000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}

/** The message's steps line, and every step line on screen, as drawn. */
const seen = (page) =>
  page.evaluate(() => {
    const shown = (el) => !!el && el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden";
    const folds = [...document.querySelectorAll(".tsteps")].filter(shown);
    const fold = folds.at(-1);
    const line = fold?.querySelector(":scope > .tsl");
    return {
      folds: folds.length,
      running: !!fold?.classList.contains("run"),
      line: line?.querySelector(".targ")?.textContent?.trim() ?? null,
      button: line?.querySelector(".tshow")?.textContent?.trim() ?? null,
      steps: [...document.querySelectorAll(".tstep")].filter(shown).map((s) => ({
        text: [...s.querySelectorAll(":scope > .tsl > b, :scope > .tsl > .targ")].map((e) => e.textContent.trim()).join(" "),
        running: s.classList.contains("run"),
      })),
    };
  });

for (const theme of ["light", "dark"]) {
  const { page, ctx, errors } = await open(theme);
  await check(`${theme}: a running message shows its steps as one line, the step it is on, with Show steps; Show steps lists them in order, the newest running`, async () => {
    await page.fill('.comp textarea[aria-label="Ask the Director"]', "make the first clip a bit brighter");
    await page.keyboard.press("Enter");
    // All four in: the line is on the last one.
    await page.waitForFunction(() => [...document.querySelectorAll(".tsteps.run .targ")].some((e) => e.textContent.startsWith("Edit ·")), null, { timeout: 15000 });
    const folded = await seen(page);
    assert(folded.folds === 1 && folded.running, `steps line while running: ${JSON.stringify(folded)}`);
    assert(folded.line === "Edit · edit/timeline.json", `the running line says "${folded.line}"`);
    assert(folded.button === "Show steps", `its button says "${folded.button}"`);
    assert(folded.steps.length === 0, `steps have lines of their own while it runs: ${JSON.stringify(folded.steps)}`);
    await page.screenshot({ path: join(SHOTS, `steps-${theme}-running.png`) });
    await page.locator(".tsteps.run > .tsl").click();
    const listed = await seen(page);
    assert(JSON.stringify(listed.steps.map((s) => s.text)) === JSON.stringify(STEPS), `Show steps lists ${JSON.stringify(listed.steps.map((s) => s.text))}`);
    assert(JSON.stringify(listed.steps.map((s) => s.running)) === "[false,false,false,true]", `running steps: ${JSON.stringify(listed.steps)}`);
    assert(listed.button === "Hide steps", `open, its button says "${listed.button}"`);
    await page.screenshot({ path: join(SHOTS, `steps-${theme}-running-open.png`) });
    await page.locator(".tsteps.run > .tsl").click();
    const again = await seen(page);
    assert(again.steps.length === 0 && again.button === "Show steps", `Hide steps left ${JSON.stringify(again)}`);
    return `"${folded.line}" · Show steps; open: ${listed.steps.length} steps`;
  });
  await check(`${theme}: when it ends, the line says what it did with Show steps, the reply follows, and Show steps lists the four, none running`, async () => {
    await page.waitForFunction(() => window.__rwPreview.finishChat(), null, { timeout: 15000 });
    await page.waitForFunction((r) => document.body.innerText.includes(r), REPLY, { timeout: 15000 });
    const done = await seen(page);
    assert(done.folds === 1 && !done.running, `steps line when done: ${JSON.stringify(done)}`);
    assert(done.line === "Ran 3 commands · edited 1 file", `the done line says "${done.line}"`);
    assert(done.button === "Show steps", `its button says "${done.button}"`);
    assert(done.steps.length === 0, `steps have lines of their own when done: ${JSON.stringify(done.steps)}`);
    const order = await page.evaluate((r) => {
      const fold = [...document.querySelectorAll(".tsteps")].at(-1);
      const reply = [...document.querySelectorAll("*")].find((e) => e.children.length === 0 && e.textContent.includes(r));
      return fold && reply ? fold.compareDocumentPosition(reply) & Node.DOCUMENT_POSITION_FOLLOWING : 0;
    }, REPLY);
    assert(order, "the reply isn't after the steps line");
    await page.screenshot({ path: join(SHOTS, `steps-${theme}-done.png`) });
    await page.locator(".tsteps > .tsl").last().click();
    const listed = await seen(page);
    assert(JSON.stringify(listed.steps.map((s) => s.text)) === JSON.stringify(STEPS), `Show steps lists ${JSON.stringify(listed.steps.map((s) => s.text))}`);
    assert(listed.steps.every((s) => !s.running), `a finished step still runs: ${JSON.stringify(listed.steps)}`);
    await page.screenshot({ path: join(SHOTS, `steps-${theme}-done-open.png`) });
    return `"${done.line}" · Show steps; open: ${listed.steps.length} steps`;
  });
  await check(`${theme}: no page errors`, async () => {
    assert(errors.length === 0, errors.join("\n"));
  });
  await ctx.close();
}

await browser.close();
console.log(failed ? `${failed} FAILED` : "ALL PASS");
process.exit(failed ? 1 : 0);
