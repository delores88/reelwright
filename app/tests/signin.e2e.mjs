// Headless checks for signing in to Claude Code (and Codex) inside Reelwright (0.8.3), with real clicks and keys on
// the browser preview, in one theme (RW_THEME, default dark):
//   - the first-run step and Settings > Claude Code offer "Sign in to Claude", and say plainly that the Claude
//     app's own sign-in isn't shared with Claude Code; no terminal;
//   - Sign in starts Claude Code's own sign-in (the preview's stand-in for `claude auth login`, preview/install.ts):
//     the wait says to approve it in the browser, with "Open the page again" and Cancel;
//   - approved in the browser, it says "Claude is signed in" with nothing to click, and Auto picks Claude at once;
//   - Cancel, closing the window it shows in, and the time limit each stop it and say so; however it ends, the
//     sign-ins are read again, so one approved just as it was cancelled still counts at once;
//   - a code pasted from the page, and one Claude Code turns down, in plain words; the code (and the page's
//     address, with its state) is in nothing the window keeps, shows, logs or puts in a report;
//   - the composer says when Auto uses Codex only because Claude needs signing in, with Sign in;
//   - the chat's sign-in card signs in in place; Codex signs in the same way; one sign-in at a time.
// Words a person reads are measured: never red, and 4.5:1 or more against what is behind them. Screenshots go to
// RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/signin.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME (default: dark).
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "signin");
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });

const CLAUDE_APP = "Signed in to the Claude app? Claude Code needs its own one-time sign-in; the app can't share it.";
const CODE = "preview-code#preview-state";
const SHORT = "Claude Code didn't take that code: That doesn't look like the full code. Copy all of it, including the # in the middle.";
const WAIT = { timeout: 8000 };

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

/** A fresh start of the app with `query` (the preview's stand-in for this computer): the first-run step open, or not. */
async function start(query, { firstRun = false } = {}) {
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 860 } });
  await ctx.addInitScript(
    (state) => {
      if (!localStorage.getItem("reelwright.window.v1")) localStorage.setItem("reelwright.window.v1", state);
    },
    JSON.stringify({ theme: THEME, view: "studio", mode: "auto", onboarded: !firstRun, open: { auto: ["director", "edit"], manual: ["director", "edit"] } }),
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(new URL(query + (firstRun ? "&onboarding=1" : ""), URL0).href);
  // The app itself, given time for a cold preview: what is new is waited for with WAIT.
  await page.waitForSelector(".vsw", { timeout: 60000 });
  await page.waitForSelector(firstRun ? '.aip [data-ai="claude"]' : ".comp .mdl", { timeout: 30000 });
  return { page, ctx, errors };
}

const text = (page, sel) => page.evaluate((s) => document.querySelector(s)?.textContent?.replace(/\s+/g, " ").trim() ?? null, sel);
const hooks = (page) => page.evaluate(() => ({ ...window.__signin, approve: undefined, timeout: undefined }));
const approve = (page) => page.evaluate(() => window.__signin.approve());
const model = (page) => text(page, ".comp .mdl b");
/** A dialog's box, for its screenshot. */
async function shoot(page, sel, name) {
  const box = await page.locator(sel).first().evaluate((el) => {
    const r = (el.closest(".modal, [role=dialog]") ?? el).getBoundingClientRect();
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  });
  await page.screenshot({ path: join(SHOTS, `${name}-${THEME}.png`), clip: { x: Math.max(0, box.x - 8), y: Math.max(0, box.y - 8), width: box.width + 16, height: box.height + 16 } });
}

/** The element's text colour, whether it is red, and its contrast against what is behind it (as tests/setup.e2e.mjs). */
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
async function readable(page, selector, what) {
  const m = await measure(page, selector);
  assert(!m.red, `${what} is red: rgb(${m.color})`);
  assert(m.contrast >= 4.5, `${what}'s contrast is ${m.contrast.toFixed(2)}:1 (rgb(${m.color}))`);
  return m;
}

const claudeRow = '.aip [data-ai="claude"]';
const flow = (id = "claude") => `.sif[data-signin="${id}"]`;
const waitPhase = (page, phase, id = "claude", where = "") => page.waitForSelector(`${where}${flow(id)}[data-phase="${phase}"]`, WAIT);

await check(`${THEME}: the first-run step offers Sign in to Claude, and says the Claude app's sign-in isn't shared; no terminal`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  const row = await text(page, claudeRow);
  assert(row.includes(CLAUDE_APP), `the Claude row: ${row}`);
  assert(!/terminal|Check again/i.test(row), `the Claude row still sends the user elsewhere: ${row}`);
  const button = page.locator(`${claudeRow} [data-action="signin-claude"]`);
  assert((await button.count()) === 1 && (await button.isVisible()), "no Sign in to Claude in the Claude row");
  assert((await button.textContent()).trim() === "Sign in to Claude", `the button: ${await button.textContent()}`);
  const m = await readable(page, `${claudeRow} .aitx .muted`, "the Claude row's line");
  // The row's heading is the row's own size, not the chat tabs' 10 px AI badge (a class name both used).
  const size = await page.evaluate((s) => parseFloat(getComputedStyle(document.querySelector(`${s} .aitx b`)).fontSize), claudeRow);
  assert(size >= 12, `the row's heading is ${size}px`);
  await shoot(page, claudeRow, "signin-dialog-offer");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `contrast ${m.contrast.toFixed(2)}:1, heading ${size}px`;
});

await check(`${THEME}: Sign in starts Claude Code's own sign-in; the wait says to approve it in the browser, with the page again and Cancel`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  const words = await text(page, flow());
  assert(words.includes("Approve Reelwright's Claude Code in your browser"), `the wait: ${words}`);
  assert(words.includes("Your browser opened Claude's sign-in page. Approve it there; this updates by itself."), `the wait: ${words}`);
  assert(await page.locator(`${flow()} [data-action="signin-page"]`).isVisible(), "no Open the page again");
  assert(await page.locator(`${flow()} [data-action="signin-cancel"]`).isVisible(), "no Cancel");
  assert((await page.locator(`${claudeRow} [data-action="signin-claude"]`).count()) === 0, "Sign in is still offered while it waits");
  const field = page.locator(`${flow()} input`);
  assert((await field.getAttribute("type")) === "password" && (await field.getAttribute("autocomplete")) === "off", "the code field shows what is pasted, or offers to fill it");
  await page.locator(`${flow()} [data-action="signin-page"]`).click();
  await page.waitForTimeout(200);
  const h = await hooks(page);
  assert(JSON.stringify(h.starts) === '["claude"]', `sign-ins started: ${JSON.stringify(h.starts)}`);
  assert(JSON.stringify(h.pages) === '["https://claude.ai/oauth/authorize?state=preview-page-state"]', `pages opened: ${JSON.stringify(h.pages)}`);
  const m = await readable(page, `${flow()} .muted`, "the wait's line");
  await shoot(page, claudeRow, "signin-dialog-waiting");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `contrast ${m.contrast.toFixed(2)}:1`;
});

await check(`${THEME}: approved in the browser, it says Claude is signed in with nothing to click, and Auto picks Claude`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  assert((await model(page)) === "Auto · Codex", `the composer before: ${await model(page)}`);
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  assert(await approve(page), "the preview's sign-in was not waiting");
  await waitPhase(page, "signed_in");
  const words = await text(page, flow());
  assert(words === "Claude is signed in.", `after approving: ${words}`);
  // The row reads the new sign-in by itself: nobody chose Check again.
  await page.waitForSelector(`${claudeRow}[data-state="signed_in"]`, WAIT);
  await shoot(page, claudeRow, "signin-dialog-signed-in");
  await page.locator('[data-action="onboarding-done"]').click();
  await page.waitForFunction(() => document.querySelector(".comp .mdl b")?.textContent === "Auto · Claude", null, WAIT);
  assert((await page.locator(".comp .sgnr").count()) === 0, "the composer still offers a sign-in");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return "Auto · Codex became Auto · Claude";
});

await check(`${THEME}: Cancel stops the sign-in and says so, and Sign in is offered again`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  await page.locator(`${flow()} [data-action="signin-cancel"]`).click();
  await waitPhase(page, "cancelled");
  const words = await text(page, flow());
  assert(words === "You cancelled the sign-in. Choose Sign in to Claude to try again.", `after Cancel: ${words}`);
  assert((await hooks(page)).cancels === 1, "the program was not stopped");
  assert(await page.locator(`${claudeRow} [data-action="signin-claude"]`).isVisible(), "Sign in is not offered again");
  assert((await model(page)) === "Auto · Codex", `the composer: ${await model(page)}`);
  const m = await readable(page, `${flow()} .sifm`, "the cancelled line");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `contrast ${m.contrast.toFixed(2)}:1`;
});

await check(`${THEME}: closing the window a sign-in shows in stops it, and the status bar says so`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  await page.keyboard.press("Escape");
  await page.waitForSelector(".aip", { state: "detached", ...WAIT });
  await page.waitForFunction(() => window.__signin.cancels === 1, null, WAIT);
  const notice = "The sign-in stopped when its window closed. Choose Sign in to Claude to try again.";
  await page.waitForFunction((t) => document.querySelector("footer.sb .notice")?.textContent?.includes(t), notice, WAIT);
  // The composer offers it again; opened again, the step says how the last one ended.
  await page.waitForSelector('.comp .sgnr[data-signin-row="offer"]', WAIT);
  await page.locator('[data-menu="Help"]').click();
  await page.locator('.pop [role="menuitem"]', { hasText: "Claude Code" }).first().click();
  await page.waitForSelector(flow(), WAIT);
  assert((await text(page, flow())) === notice, `opened again: ${await text(page, flow())}`);
  assert(JSON.stringify((await hooks(page)).starts) === '["claude"]', "a sign-in started by itself");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
});

await check(`${THEME}: however a sign-in ends, the sign-ins are read again: approved just as it was cancelled, Auto picks Claude`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  await page.evaluate(() => window.__signin.elsewhere("claude"));
  await page.locator(`${flow()} [data-action="signin-cancel"]`).click();
  await page.waitForSelector(`${claudeRow}[data-state="signed_in"]`, WAIT);
  await page.waitForFunction(() => document.querySelector(".comp .mdl b")?.textContent === "Auto · Claude", null, WAIT);
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return "no Check again, no restart";
});

await check(`${THEME}: a code pasted from the page goes to Claude Code; one it turns down says why, plainly`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  const field = page.locator(`${flow()} input`);
  const use = page.locator(`${flow()} [data-action="signin-code"]`);
  assert(await use.isDisabled(), "Use code works with nothing pasted");
  await field.fill("preview-code");
  await use.click();
  await page.waitForSelector(`${flow()} [data-refused]`, WAIT);
  const said = await text(page, `${flow()} [data-refused]`);
  assert(said === SHORT, `the answer: ${said}`);
  assert((await field.inputValue()) === "", "the field still holds the code");
  const m = await readable(page, `${flow()} [data-refused]`, "the turned-down line");
  await shoot(page, claudeRow, "signin-dialog-code-refused");
  await field.fill(CODE);
  await field.press("Enter");
  await waitPhase(page, "signed_in");
  assert((await hooks(page)).codes === 2, `codes passed on: ${(await hooks(page)).codes}`);
  await page.waitForSelector(`${claudeRow}[data-state="signed_in"]`, WAIT);
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `contrast ${m.contrast.toFixed(2)}:1`;
});

await check(`${THEME}: a pasted code and the page's address are in nothing the window keeps, shows, logs or reports`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  const said = [];
  page.on("console", (m) => said.push(m.text()));
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  await page.locator(`${flow()} [data-action="signin-page"]`).click();
  const field = page.locator(`${flow()} input`);
  await field.fill("preview-code#wrong-state");
  await field.press("Enter");
  await page.waitForSelector(`${flow()} [data-refused]`, WAIT);
  await field.fill(CODE);
  await field.press("Enter");
  await waitPhase(page, "signed_in");
  assert((await hooks(page)).codes === 2, "the codes were not passed on");
  await page.locator('[data-action="onboarding-done"]').click();
  await page.waitForSelector(".aip", { state: "detached", ...WAIT });
  // Help > Send a report: what the window gives the report, and the report as shown.
  await page.locator('[data-menu="Help"]').click();
  await page.locator('.pop [role="menuitem"]', { hasText: "Send a report" }).first().click();
  await page.waitForFunction(() => (window.__reportClients ?? []).length > 0, null, WAIT);
  await page.waitForTimeout(300);
  const kept = await page.evaluate(() => {
    const storage = (st) => Object.keys(st).map((k) => `${k}=${st.getItem(k)}`).join("\n");
    return [
      document.documentElement.outerHTML,
      [...document.querySelectorAll("input, textarea")].map((i) => i.value).join("\n"),
      storage(localStorage),
      storage(sessionStorage),
      JSON.stringify(window.__reportClients ?? []),
      document.querySelector('[role="dialog"]')?.textContent ?? "",
    ].join("\n");
  });
  const everything = [kept, said.join("\n"), errors.join("\n")].join("\n");
  for (const secret of ["preview-code", "wrong-state", "preview-state", "preview-page-state"]) assert(!everything.includes(secret), `${secret} was kept or shown`);
  assert(/Send a report/.test(await text(page, '[role="dialog"]')), "the report did not open");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `${said.length} console lines, the report, the page, the fields and storage are clean`;
});

await check(`${THEME}: a sign-in nobody approves in time says so plainly, and Sign in is offered again`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout", { firstRun: true });
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  assert(await page.evaluate(() => window.__signin.timeout()), "the preview's sign-in was not waiting");
  await waitPhase(page, "timed_out");
  const words = await text(page, flow());
  assert(words === "The sign-in waited 10 minutes for your browser and stopped. Choose Sign in to Claude to try again.", `the end: ${words}`);
  assert(await page.locator(`${claudeRow} [data-action="signin-claude"]`).isVisible(), "Sign in is not offered again");
  const m = await readable(page, `${flow()} .sifm`, "the time limit's line");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `contrast ${m.contrast.toFixed(2)}:1`;
});

await check(`${THEME}: the composer says Auto uses Codex until Claude is signed in, with Sign in; signed in there, Auto picks Claude`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout");
  await page.waitForSelector(".comp .sgnr", WAIT);
  assert((await model(page)) === "Auto · Codex", `the model: ${await model(page)}`);
  const line = [await text(page, ".comp .sgnr .grow"), await text(page, '.comp [data-action="composer-signin"]')];
  assert(line[0] === "Auto uses Codex until Claude is signed in." && line[1] === "Sign in to Claude", `the line: ${line.join(" | ")}`);
  const m = await readable(page, ".comp .sgnr .grow", "the composer's line");
  await readable(page, '.comp [data-action="composer-signin"]', "the composer's Sign in");
  // The model's name keeps its room.
  const full = await page.evaluate(() => {
    const b = document.querySelector(".comp .mdl b");
    return b.scrollWidth <= b.clientWidth + 1;
  });
  assert(full, "the model's name is cut short");
  const box = await page.locator(".comp").boundingBox();
  await page.screenshot({ path: join(SHOTS, `signin-composer-offer-${THEME}.png`), clip: { x: box.x - 8, y: box.y - 8, width: box.width + 16, height: box.height + 16 } });
  await page.locator('.comp [data-action="composer-signin"]').click();
  await waitPhase(page, "waiting", "claude", ".aip ");
  const waiting = [await text(page, ".comp .sgnr .grow"), await text(page, '.comp [data-action="composer-signin"]')];
  assert(waiting[0] === "Claude's sign-in is open in your browser." && waiting[1] === "Show", `while it waits: ${waiting.join(" | ")}`);
  assert(JSON.stringify((await hooks(page)).starts) === '["claude"]', "the composer did not start Claude Code's sign-in");
  await approve(page);
  await page.waitForFunction(() => document.querySelector(".comp .mdl b")?.textContent === "Auto · Claude", null, WAIT);
  await page.waitForSelector(".comp .sgnr", { state: "detached", ...WAIT });
  await page.keyboard.press("Escape");
  await page.waitForSelector(".aip", { state: "detached", ...WAIT }).catch(() => {});
  const after = await page.locator(".comp").boundingBox();
  await page.screenshot({ path: join(SHOTS, `signin-composer-signed-in-${THEME}.png`), clip: { x: after.x - 8, y: after.y - 8, width: after.width + 16, height: after.height + 16 } });
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `contrast ${m.contrast.toFixed(2)}:1`;
});

await check(`${THEME}: the chat's sign-in card signs in in place; Try again then leads`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout&providers=one&signin=claude-not&jobs=none");
  await page.keyboard.press("Control+Shift+D");
  await page.waitForSelector(".qcard.signin", WAIT);
  const card = await text(page, ".qcard.signin");
  assert(card.includes(CLAUDE_APP) && !/terminal/i.test(card), `the card: ${card}`);
  const signIn = page.locator('.qcard.signin [data-action="signin-claude"]');
  assert((await signIn.getAttribute("class")) === "pbn", "Sign in does not lead");
  assert((await page.locator('.qcard.signin [data-action="signin-retry"]').getAttribute("class")) === "opt", "Try again leads before the sign-in");
  await signIn.click();
  await waitPhase(page, "waiting", "claude", ".qcard.signin ");
  await approve(page);
  await waitPhase(page, "signed_in", "claude", ".qcard.signin ");
  await page.waitForFunction(() => document.querySelector('.qcard.signin [data-action="signin-retry"]')?.className === "pbn", null, WAIT);
  assert((await signIn.count()) === 0, "Sign in is still offered once signed in");
  await page.locator(".qcard.signin").screenshot({ path: join(SHOTS, `signin-card-signed-in-${THEME}.png`) });
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
});

await check(`${THEME}: Codex signs in the same way, with its own page and no code field`, async () => {
  const { page, ctx, errors } = await start("?providers=one", { firstRun: true });
  const row = '.aip [data-ai="codex"]';
  await page.waitForSelector(`${row}[data-state="not_signed_in"]`, WAIT);
  assert((await text(page, row)).includes("choose Sign in to Codex and sign in with ChatGPT in your browser"), `the Codex row: ${await text(page, row)}`);
  await page.locator(`${row} [data-action="signin-codex"]`).click();
  await waitPhase(page, "waiting", "codex");
  const words = await text(page, flow("codex"));
  assert(words.includes("Sign in to Codex in your browser") && words.includes("OpenAI's sign-in page"), `the wait: ${words}`);
  assert((await page.locator(`${flow("codex")} input`).count()) === 0, "Codex has a code field");
  await approve(page);
  await waitPhase(page, "signed_in", "codex");
  assert((await text(page, flow("codex"))) === "Codex is signed in.", `after: ${await text(page, flow("codex"))}`);
  await page.waitForSelector(`${row}[data-state="signed_in"]`, WAIT);
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
});

await check(`${THEME}: one sign-in at a time, said plainly`, async () => {
  const { page, ctx, errors } = await start("?claude=signedout&providers=one", { firstRun: true });
  await page.locator(`${claudeRow} [data-action="signin-claude"]`).click();
  await waitPhase(page, "waiting");
  await page.locator('.aip [data-ai="codex"] [data-action="signin-codex"]').click();
  await waitPhase(page, "error", "codex");
  const words = await text(page, flow("codex"));
  assert(words === "The Claude Code sign-in is still open. Finish or cancel the Claude Code sign-in, then try again.", `the Codex row: ${words}`);
  assert(JSON.stringify((await hooks(page)).starts) === '["claude"]', "a second sign-in started");
  const m = await readable(page, `${flow("codex")} .sifm`, "the one-at-a-time line");
  assert(!errors.length, errors.join("\n"));
  await ctx.close();
  return `contrast ${m.contrast.toFixed(2)}:1`;
});

await browser.close();
console.log(`\n${results.length - failed} of ${results.length} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
