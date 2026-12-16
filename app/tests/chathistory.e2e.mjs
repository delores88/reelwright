// Headless checks that a film chat's history shows what its AI did (0.9.2, the owner: "Reelwright itself does the
// interview edit, and I see it happen in the film's chat"), driven through the browser preview in the light and
// the dark theme. With ?chats=1&history=1 the preview's engine keeps one finished message in Front Desk Tour's
// chat as rw_studio::harness keeps it: its steps (three rw timeline commands and the edit file), its one-line
// change to the edit, and then a note that another program changed the edit.
//   - opening the chat from the history (as after a restart) shows the message's steps folded into one line
//     ("Ran 3 commands · edited 1 file") with Show steps, which lists the four in order;
//   - the reply follows, then "Edit · Started the edit: 2 clips, 0:03 long";
//   - after the message, "Timeline changed outside the chat · 1 clip removed, ..." in its own line.
// 0.9.1 kept only the reply: the steps were gone once the message ended, and a change another program made to
// the edit showed nowhere in the chat (Dec 13: an outside agent's whole interview edit left no trace).
// Screenshots of each state go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/chathistory.e2e.mjs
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

const STEPS = [
  "Command rw timeline sentences . --source assets/talk.wav",
  "Command rw timeline cut . --source assets/talk.wav --keep s1 --keep s3",
  "Command rw timeline joins .",
  "Edit edit/timeline.json",
];
const ASKED = "Cut the interview: keep sentences 1 and 3.";
const REPLY = "1 join and each clip's start and end checked, all clean.";
const EDIT = "Edit · Started the edit: 2 clips, 0:03 long";
const OUTSIDE = "Timeline changed outside the chat · 1 clip removed, look or sound set on 1 clip (color.lut); length 0:03 → 0:01";

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** The studio in `theme` with the Director open, on Front Desk Tour's chat as its history has it. */
async function open(theme) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director"], manual: ["director"] }, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + "?chats=1&history=1");
  await page.waitForSelector('.comp textarea[aria-label="Ask the Director"]', { timeout: 30000 });
  await page.getByText("Front Desk Tour", { exact: true }).click();
  // 0.9.1 doesn't load a film's chat history in the preview: the checks below then fail on what's missing.
  await page.waitForFunction((t) => document.body.innerText.includes(t), ASKED, { timeout: 15000 }).catch(() => {});
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}

/** The chat as drawn: the steps line, its steps when open, and the order of the lines that matter. */
const seen = (page) =>
  page.evaluate(
    ({ asked, reply, edit, outside }) => {
      const shown = (el) => !!el && el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden";
      const folds = [...document.querySelectorAll(".tsteps")].filter(shown);
      const fold = folds.at(-1);
      const line = fold?.querySelector(":scope > .tsl");
      const leaf = (text) => [...document.querySelectorAll("body *")].filter((e) => shown(e) && e.textContent.replace(/\s+/g, " ").includes(text)).at(-1);
      const at = [asked, null, reply, edit, outside].map((t) => (t === null ? fold : leaf(t)));
      const ordered = at.every(Boolean) && at.slice(1).every((el, i) => at[i].compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING);
      return {
        folds: folds.length,
        running: !!fold?.classList.contains("run"),
        line: line?.querySelector(".targ")?.textContent?.trim() ?? null,
        button: line?.querySelector(".tshow")?.textContent?.trim() ?? null,
        steps: [...document.querySelectorAll(".tstep")].filter(shown).map((s) => [...s.querySelectorAll(":scope > .tsl > b, :scope > .tsl > .targ")].map((e) => e.textContent.trim()).join(" ")),
        found: at.map(Boolean),
        ordered: !!ordered,
      };
    },
    { asked: ASKED, reply: REPLY, edit: EDIT, outside: OUTSIDE },
  );

for (const theme of ["light", "dark"]) {
  const { page, ctx, errors } = await open(theme);
  await check(`${theme}: a finished message from the history shows its steps folded, with Show steps listing them in order`, async () => {
    await page.waitForFunction(() => document.querySelectorAll(".tsteps").length > 0, null, { timeout: 10000 }).catch(() => {});
    const folded = await seen(page);
    assert(folded.folds === 1 && !folded.running, `steps line from the history: ${JSON.stringify(folded)}`);
    assert(folded.line === "Ran 3 commands · edited 1 file", `the line says "${folded.line}"`);
    assert(folded.button === "Show steps", `its button says "${folded.button}"`);
    await page.screenshot({ path: join(SHOTS, `chathistory-${theme}.png`) });
    await page.locator(".tsteps > .tsl").last().click();
    const listed = await seen(page);
    assert(JSON.stringify(listed.steps) === JSON.stringify(STEPS), `Show steps lists ${JSON.stringify(listed.steps)}`);
    await page.screenshot({ path: join(SHOTS, `chathistory-${theme}-open.png`) });
    await page.locator(".tsteps > .tsl").last().click();
    return `"${folded.line}"; open: ${listed.steps.length} steps`;
  });
  await check(`${theme}: the reply, then the message's change to the edit, then the outside change, in that order`, async () => {
    const s = await seen(page);
    assert(s.found.every(Boolean), `not on screen [asked, steps, reply, edit, outside]: ${JSON.stringify(s.found)}`);
    assert(s.ordered, "the lines are out of order");
    return `"${EDIT}" · "${OUTSIDE.slice(0, 40)}…"`;
  });
  await check(`${theme}: no page errors`, async () => {
    assert(errors.length === 0, errors.join("\n"));
  });
  await ctx.close();
}

await browser.close();
console.log(failed ? `${failed} FAILED` : "ALL PASS");
process.exit(failed ? 1 : 0);
