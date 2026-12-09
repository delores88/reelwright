// Headless checks that the three places counting a film's waiting questions agree, driven through
// the browser preview in the light and the dark theme: the Director's Issues tab (its number), the
// Issues list (its rows) and the status bar ("Needs you: n"). All three count chat.ts waitsForAnswer.
//   - issues=1: Shelf Reset Basics' writer asks which cost figure to use (options, a real question
//     id); an earlier writer question was answered and a Director question ended unanswered. All
//     three read 1, the list holds the open question only. Its "Answer in the chat" takes you to
//     the card with its typed field focused (an Enter there with nothing typed answers nothing);
//     answering "$12K" sends the answer to the waiting writer (the preview's question_answer) and
//     all three drop to 0, and stay there.
//   - issues=typed: the writer's question wants typed words, no options (rw-agents allows one with
//     allow_text), and the chat went on below it, so its card is out of view. It counts 1 in all
//     three; "Answer in the chat" brings the card into view with its answer field focused, the
//     answer typed there clears all three.
//   - issues=choice: the Director's question answered by its options only. It counts 1 in all
//     three; "Answer in the chat" focuses the card itself, so Enter chooses nothing and Tab reaches
//     the first option. The composer points to the options ("Pick one of the Director's options
//     above"), where a question that takes typed words says "Type your answer to the writer".
//     Words sent from the composer then are not taken as the answer (rw-agents would refuse them):
//     they stay in the box, the status bar says why, and the question still waits.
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
const TYPED_A = "Open every day, 7 to 10";
const CHOICE_Q = "Should the restock scene keep its music?";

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
 *  their text), and the status bar's "Needs you" (0 when it is not shown). Ends on the Director tab. */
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

/** Where the question's card is in the chat's scrolled area: "in" (all of it shows), "out" (none of
 *  it shows) or "partly"; and whether the focus is in that card (its answer field, or the card). */
async function cardState(page, text) {
  return page.evaluate((t) => {
    const card = [...document.querySelectorAll(".director [data-qid]")].find((c) => c.textContent?.includes(t));
    if (!card) return { where: "missing", focus: "" };
    let box = card.parentElement;
    while (box && !/(auto|scroll)/.test(getComputedStyle(box).overflowY)) box = box.parentElement;
    const r = card.getBoundingClientRect();
    const v = (box ?? document.documentElement).getBoundingClientRect();
    const where = r.top >= v.top - 1 && r.bottom <= v.bottom + 1 ? "in" : r.bottom <= v.top || r.top >= v.bottom ? "out" : "partly";
    const a = document.activeElement;
    const focus = !a || !card.contains(a) ? "" : a === card ? "card" : a.getAttribute("aria-label") ?? a.tagName.toLowerCase();
    return { where, focus };
  }, text);
}
/** The element's text colour, whether it is red, and its contrast against what is behind it
 *  (the backgrounds from the page down to it, composited), as tests/setup.e2e.mjs measures. */
const measure = (page, selector) =>
  page.evaluate((sel) => {
    const el = document.querySelector(sel);
    const rgba = (s) => {
      const m = s.match(/rgba?\(([^)]+)\)/);
      if (!m) return [0, 0, 0, 0];
      const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number);
      return [p[0], p[1], p[2], p.length > 3 ? p[3] : 1];
    };
    const over = (top, bottom) => {
      const a = top[3] + bottom[3] * (1 - top[3]);
      if (!a) return [0, 0, 0, 0];
      return [0, 1, 2].map((i) => (top[i] * top[3] + bottom[i] * bottom[3] * (1 - top[3])) / a).concat(a);
    };
    const chain = [];
    for (let e = el; e; e = e.parentElement) chain.unshift(e);
    let bg = [255, 255, 255, 1];
    let opacity = 1;
    for (const e of chain) {
      const cs = getComputedStyle(e);
      bg = over(rgba(cs.backgroundColor), bg);
      opacity *= Number(cs.opacity);
    }
    const c = rgba(getComputedStyle(el).color);
    const fg = over([c[0], c[1], c[2], c[3] * opacity], bg);
    const lum = (v) => {
      const [r, g, b] = v.slice(0, 3).map((x) => {
        x /= 255;
        return x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const [l1, l2] = [lum(fg), lum(bg)].sort((a, b) => b - a);
    const [r, g, b] = fg;
    const max = Math.max(r, g, b);
    const min = Math.min(r, g, b);
    const sat = max ? (max - min) / max : 0;
    let hue = 0;
    if (max !== min) hue = max === r ? (60 * (g - b)) / (max - min) : max === g ? 120 + (60 * (b - r)) / (max - min) : 240 + (60 * (r - g)) / (max - min);
    hue = (hue + 360) % 360;
    return { color: fg.slice(0, 3).map(Math.round), contrast: (l1 + 0.05) / (l2 + 0.05), red: sat > 0.4 && (hue < 25 || hue > 335) };
  }, selector);
/** The composer's placeholder: what it says your typing will do. */
const placeholder = (page) => page.locator('.comp textarea[aria-label="Ask the Director"]').getAttribute("placeholder");
const TYPE_WRITER = "Type your answer to the writer";
const PICK_DIRECTOR = "Pick one of the Director's options above";
const directorOn = (page) => tab(page, "Director").evaluate((b) => b.classList.contains("on"));
/** From the Issues list: the row's "Answer in the chat". */
async function answerInChat(page, text) {
  await tab(page, "Issues").click();
  await page.locator("[data-issues] [data-issue]", { hasText: text }).getByRole("button", { name: "Answer in the chat" }).click();
}

for (const theme of ["light", "dark"]) {
  await check(`${theme}: one open writer question — the tab, the list and the status bar all read 1; an answered and an ended question never count`, async () => {
    const { page, ctx, errors, set } = await open(theme, "1", OPEN_Q);
    try {
      const chat = (await page.locator(".director").innerText()).replace(/\s+/g, " ");
      assert(chat.includes(ANSWERED_Q) && chat.includes(ENDED_Q), "the answered and the ended question are in the film's chat");
      const c = await counts(page);
      assert(c.tab === 1 && c.rows.length === 1 && c.needs === 1, `all three should read 1: ${show(c)}`);
      assert(c.rows[0].includes(OPEN_Q) && c.rows[0].includes("Answer in the chat"), `the list's row is the open question, with its action: ${c.rows[0]}`);
      assert(!c.rows.join(" ").includes(ANSWERED_Q) && !c.rows.join(" ").includes(ENDED_Q), `no answered or ended question in the list: ${c.rows.join(" | ")}`);
      // The open question has options and an answer field: typed words answer it too.
      const ph = await placeholder(page);
      assert(ph === TYPE_WRITER, `the composer says "${ph}"`);
      await tab(page, "Issues").click();
      // The row shows the whole question (it wraps, nothing cut off), and its new lines read plainly.
      const cut = await page.evaluate(() => {
        const q = document.querySelector("[data-issues] [data-issue] .issueq");
        return q ? q.scrollWidth > q.clientWidth + 1 || q.scrollHeight > q.clientHeight + 1 : true;
      });
      assert(!cut, "the question in the Issues row is cut off");
      const act = await measure(page, "[data-issues] [data-answer-in-chat]");
      const where = await measure(page, "[data-issues] .issuewhere");
      assert(!act.red && act.contrast >= 4.5, `Answer in the chat: rgb(${act.color}), ${act.contrast.toFixed(2)}:1`);
      assert(!where.red && where.contrast >= 4.5, `the question's place: rgb(${where.color}), ${where.contrast.toFixed(2)}:1`);
      await page.screenshot({ path: join(SHOTS, `issues-open-${theme}.png`) });
      await tab(page, "Director").click();
      assert(!errors.length, errors.join(" | "));
      return `${show(c)}; composer "${ph}"; whole question shown; action ${act.contrast.toFixed(2)}:1, place ${where.contrast.toFixed(2)}:1; --win ${set}`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: Answer in the chat goes to the question; answering it with an option clears the tab, the list and the status bar`, async () => {
    const { page, ctx, errors } = await open(theme, "1", OPEN_Q);
    try {
      await answerInChat(page, OPEN_Q);
      await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Your answer", null, { timeout: 3000 }).catch(() => {});
      const at = await cardState(page, OPEN_Q);
      assert(await directorOn(page), "the Director's chat shows");
      assert(at.where === "in" && at.focus === "Your answer", `the card is in view with its typed field ("or type the answer") focused: ${JSON.stringify(at)}`);
      const card = page.locator(".qcard", { hasText: OPEN_Q });
      // Enter with nothing typed answers nothing.
      await page.keyboard.press("Enter");
      await page.waitForTimeout(300);
      assert((await card.locator(".qdone").count()) === 0, "an Enter with nothing typed answered the question");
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
      return `card ${at.where} view, focus on the ${at.focus}; ${show(c)}; the card reads "${done}"`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the writer's typed-answer question (no options) counts 1 in all three; Answer in the chat brings it into view ready to type, and the typed answer clears all three`, async () => {
    const { page, ctx, errors } = await open(theme, "typed", TYPED_Q);
    try {
      const c = await counts(page);
      assert(c.tab === 1 && c.rows.length === 1 && c.needs === 1, `all three should read 1: ${show(c)}`);
      assert(c.rows[0].includes(TYPED_Q), `the list's row is the typed question: ${c.rows[0]}`);
      const ph = await placeholder(page);
      assert(ph === TYPE_WRITER, `the composer says "${ph}"`);
      // The chat went on below the question: on the Director tab its card is out of view.
      const before = await cardState(page, TYPED_Q);
      assert(before.where === "out", `the card starts out of view, so going to it is a real step: ${JSON.stringify(before)}`);
      await tab(page, "Issues").click();
      await page.screenshot({ path: join(SHOTS, `issues-typed-${theme}.png`) });
      await answerInChat(page, TYPED_Q);
      await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Your answer", null, { timeout: 3000 }).catch(() => {});
      const at = await cardState(page, TYPED_Q);
      assert(await directorOn(page), "the Director's chat shows");
      assert(at.where === "in" && at.focus === "Your answer", `the card is in view with its answer field focused: ${JSON.stringify(at)}`);
      await page.screenshot({ path: join(SHOTS, `issues-typed-in-chat-${theme}.png`) });
      // Typed at the keyboard: it goes where the focus is.
      await page.keyboard.type(TYPED_A);
      await page.keyboard.press("Enter");
      const card = page.locator(".qcard", { hasText: TYPED_Q });
      await card.locator(".qdone").waitFor({ timeout: 5000 });
      const done = (await card.locator(".qdone").innerText()).replace(/\s+/g, " ").trim();
      assert(done.includes(`Answered: ${TYPED_A}`), `the card says it was answered: ${done}`);
      const after = await settleAt(page, 0);
      assert(after.tab === 0 && after.rows.length === 0 && after.empty.length === 1 && after.needs === 0, `all three should read 0 after the answer: ${show(after)}`);
      await page.waitForTimeout(1500);
      const later = await counts(page);
      assert(later.tab === 0 && later.needs === 0, `still 0 a moment later: ${show(later)}`);
      const phAfter = await placeholder(page);
      assert(!/^Type your answer|^Pick one|^Choose Allow/.test(phAfter ?? ""), `with nothing waiting the composer still asks for an answer: "${phAfter}"`);
      assert(!errors.length, errors.join(" | "));
      return `${show(c)}; composer "${ph}"; card out of view, then in view with "Your answer" focused; answered: ${show(after)}; composer then "${phAfter}"`;
    } finally {
      await ctx.close();
    }
  });
}

for (const theme of ["light", "dark"]) {
  await check(`${theme}: the Director's question with options only counts 1 in all three; the composer points to its options; Answer in the chat focuses its card, Enter chooses nothing and Tab reaches the first option`, async () => {
    const { page, ctx, errors } = await open(theme, "choice", CHOICE_Q);
    try {
      const c = await counts(page);
      assert(c.tab === 1 && c.rows.length === 1 && c.needs === 1, `all three should read 1: ${show(c)}`);
      // The question takes only its options: the composer points to them, not to typing an answer.
      const ph = await placeholder(page);
      assert(ph === PICK_DIRECTOR, `the composer says "${ph}"`);
      await answerInChat(page, CHOICE_Q);
      await page.waitForFunction(() => document.activeElement?.matches?.(".director [data-qid]"), null, { timeout: 3000 }).catch(() => {});
      const at = await cardState(page, CHOICE_Q);
      assert(await directorOn(page), "the Director's chat shows");
      assert(at.where === "in" && at.focus === "card", `the card is in view and has the focus itself: ${JSON.stringify(at)}`);
      const card = page.locator(".qcard", { hasText: CHOICE_Q });
      await page.keyboard.press("Enter");
      await page.waitForTimeout(300);
      assert((await card.locator(".qdone").count()) === 0, "an Enter on the card chose an option");
      await page.keyboard.press("Tab");
      const next = await page.evaluate(() => document.activeElement?.textContent?.replace(/\s+/g, " ").trim() ?? "");
      assert(next.includes("Keep it"), `Tab reaches the first option: focus on "${next}"`);
      await page.screenshot({ path: join(SHOTS, `issues-choice-in-chat-${theme}.png`) });
      const still = await counts(page);
      assert(still.tab === 1 && still.needs === 1, `still waiting: ${show(still)}`);
      assert(!errors.length, errors.join(" | "));
      return `${show(c)}; composer "${ph}"; card in view and focused; Tab -> "${next}"`;
    } finally {
      await ctx.close();
    }
  });
}

for (const theme of ["light", "dark"]) {
  await check(`${theme}: words sent from the composer while the Director waits for an option stay in the box, are not taken as the answer, and the status bar says why`, async () => {
    const { page, ctx, errors } = await open(theme, "choice", CHOICE_Q);
    try {
      const words = "Keep the music, but quieter";
      const box = page.locator('.comp textarea[aria-label="Ask the Director"]');
      await box.click();
      await page.keyboard.type(words);
      await page.keyboard.press("Enter");
      await page.waitForSelector(".notice", { timeout: 3000 }).catch(() => {});
      const notice = ((await page.locator(".notice").allInnerTexts()).join(" ")).replace(/\s+/g, " ").trim();
      const left = await box.inputValue();
      // A message you send shows as your bubble (.um) in the chat.
      const sent = await page.locator(".director .um").filter({ hasText: words }).count();
      const card = page.locator(".qcard", { hasText: CHOICE_Q });
      assert(left === words, `the words are still in the box: "${left}"`);
      assert(notice.includes(PICK_DIRECTOR) && notice.includes("your words stay in the box"), `the status bar says why: "${notice}"`);
      assert(sent === 0, "the words were posted in the chat as your message");
      assert((await card.locator(".qdone").count()) === 0, "the question was taken as answered");
      await page.screenshot({ path: join(SHOTS, `issues-choice-typed-${theme}.png`) });
      const c = await counts(page);
      assert(c.tab === 1 && c.rows.length === 1 && c.needs === 1, `the question still waits in all three: ${show(c)}`);
      assert(!errors.length, errors.join(" | "));
      return `box keeps "${left}"; status bar: "${notice}"; ${show(c)}`;
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
