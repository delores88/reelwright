// Headless checks that a film chat's model menu is each provider's own list, read live, driven through
// the browser preview in the light and the dark theme (?chats=1&modelsttl=0: the lists are read again
// each time the menu opens).
//   - Codex and Claude each start listing a model no Reelwright has heard of (GPT-7-Nova, Zephyr 6):
//     the menu shows it when it next opens, with the effort levels the provider gives it, and a message
//     sent with it goes with that model and that effort;
//   - Auto, in a Codex chat, is the newest model the account lists, named in the menu and sent as it;
//     in a Claude chat it is Claude Code's own default (no model sent);
//   - a model the provider refuses (at capacity, or not for this account) is said plainly in the chat,
//     stays selectable, is marked "Unavailable right now" in the menu, is still sent when the user
//     chooses it, and Auto passes it over.
// 0.9.1 read the lists once, when Reelwright started, and Auto sent no model (Codex then used the one
// in its own settings, which the account refused): a new model needed a restart, a refused one gave
// "Codex ended this reply before finishing it".
// Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/models.e2e.mjs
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

const LEVELS = ["low", "medium", "high", "xhigh"];
const model = (id, label, efforts = LEVELS, def = "medium") => ({ id, label, description: null, efforts: efforts.map((e) => ({ id: e, description: null })), default_effort: def });
// Newest first, as Codex lists them.
const CODEX = [model("gpt-7-nova", "GPT-7-Nova"), model("gpt-6.2-sol", "GPT-6.2-Sol", ["low", "medium", "high"]), model("gpt-6-astra", "GPT-6-Astra")];
const CLAUDE = [model("claude-zephyr-6", "Zephyr 6", ["low", "high", "max"], "high"), model("opus", "Opus 5.5"), model("sonnet", "Sonnet 5.5")];
const WAIT = { timeout: 15000 };

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function open(theme) {
  const ctx = await browser.newContext({ viewport: { width: 1400, height: 900 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director"], manual: ["director"] }, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + "?chats=1&modelsttl=0");
  await page.waitForSelector('.comp textarea[aria-label="Ask the Director"]', { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}

/** Open the sample film's chat called `title` (the Director's chat list), one locked to `provider`. */
async function chatNamed(page, title, provider) {
  // Front Desk Tour: no writer's question waits in it (the first sample film's does).
  await page.getByText("Front Desk Tour", { exact: true }).first().click();
  await page.waitForFunction(() => document.body.innerText.includes("Front Desk Tour · "), null, WAIT);
  await page.getByText(title, { exact: true }).last().click();
  await page.waitForFunction((p) => document.querySelector(".comp .mdl")?.getAttribute("data-provider") === p, provider, WAIT);
}

/** The open menu's rows: label and detail. */
const rows = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll(".pop .pr")].map((r) => {
      const small = r.querySelector(".ml-l small")?.textContent?.trim() ?? "";
      const all = r.querySelector(".ml-l")?.textContent?.trim() ?? "";
      return { label: all.slice(0, all.length - small.length).trim(), detail: small };
    }),
  );

/** Open the model menu and wait for `label` in it (the lists are read again as it opens). */
async function modelMenu(page, label) {
  await page.keyboard.press("Escape");
  await page.click('.comp [data-picker="model"]');
  await page.waitForSelector(".pop.mpop", WAIT);
  try {
    await page.waitForFunction((l) => [...document.querySelectorAll(".pop.mpop .pr .ml-l")].some((r) => r.textContent.trim().startsWith(l)), label, { timeout: 5000 });
  } catch {
    throw new Error(`"${label}" is not in the model menu: ${JSON.stringify(await rows(page))}`);
  }
  return rows(page);
}
/** Click the open menu's row whose label is `label` (not one that only mentions it). */
async function pick(page, label) {
  const at = await page.evaluate((l) => {
    const all = [...document.querySelectorAll(".pop .pr")];
    return all.findIndex((r) => {
      const small = r.querySelector(".ml-l small")?.textContent?.trim() ?? "";
      const text = r.querySelector(".ml-l")?.textContent?.trim() ?? "";
      const own = text.slice(0, text.length - small.length).trim();
      return own === l || (l === "Auto" && own.startsWith("Auto ·"));
    });
  }, label);
  if (at < 0) throw new Error(`no "${label}" row: ${JSON.stringify(await rows(page))}`);
  await page.locator(".pop .pr").nth(at).click();
}

/** Open the effort menu and give its rows' labels: the composer's own button, or, in a Director too narrow
 *  for it (an undragged Director on a window under about 1540 px), the model menu's "Set the effort". */
async function effortMenu(page) {
  const own = page.locator('.comp [data-picker="effort"]');
  if (await own.isVisible()) {
    await own.click();
    await page.waitForSelector(".pop .pr", WAIT);
    return (await rows(page)).map((r) => r.label);
  }
  await modelMenu(page, "Set the effort");
  await page.locator(".pop.mpop .pr", { hasText: "Set the effort" }).first().hover();
  await page.waitForSelector(".pop.sub .pr", WAIT);
  return page.evaluate(() => [...document.querySelectorAll(".pop.sub .pr .ml-l")].map((r) => r.textContent.trim().slice(0, r.textContent.trim().length - (r.querySelector("small")?.textContent?.trim() ?? "").length).trim()));
}

const sends = (page) => page.evaluate(() => window.__rwPreview.harnessSends());
/** Send a message and wait for its turn to end; the turn as the preview's harness_send got it. */
async function send(page, text) {
  const before = (await sends(page)).length;
  await page.fill('.comp textarea[aria-label="Ask the Director"]', text);
  await page.keyboard.press("Enter");
  await page.waitForFunction((n) => window.__rwPreview.harnessSends().length > n, before, WAIT);
  await page.waitForFunction(() => document.querySelector(".comp .send")?.getAttribute("aria-label") === "Send", null, WAIT);
  return (await sends(page)).at(-1);
}

for (const theme of ["light", "dark"]) {
  const { page, ctx, errors } = await open(theme);
  await page.evaluate(([codex, claude]) => {
    window.__rwPreview.providerModels("codex", codex);
    window.__rwPreview.providerModels("claude", claude);
  }, [CODEX, CLAUDE]);

  await check(`${theme}: a Codex model no Reelwright knows shows in the menu with its own effort levels, and is sent as chosen`, async () => {
    await chatNamed(page, "Color grade the morning shots", "codex");
    const menu = await modelMenu(page, "GPT-7-Nova");
    await page.screenshot({ path: join(SHOTS, `models-codex-menu-${theme}.png`) });
    assert(menu.some((r) => r.label === "GPT-6.2-Sol"), `the menu: ${JSON.stringify(menu)}`);
    await pick(page, "GPT-7-Nova");
    await page.waitForFunction(() => document.querySelector(".comp .mdl b")?.textContent === "GPT-7-Nova", null, WAIT);
    const efforts = await effortMenu(page);
    assert(JSON.stringify(efforts) === JSON.stringify(LEVELS), `the effort menu: ${JSON.stringify(efforts)}`);
    await pick(page, "xhigh");
    const sent = await send(page, "make the opening shorter");
    assert(sent.provider === "codex" && sent.model === "gpt-7-nova" && sent.effort === "xhigh", `sent: ${JSON.stringify(sent)}`);
    return `menu ${menu.map((r) => r.label).join(" | ")}; efforts ${efforts.join(" · ")}`;
  });

  await check(`${theme}: Auto in a Codex chat sends the newest model the account lists, and says which`, async () => {
    const menu = await modelMenu(page, "GPT-7-Nova");
    const auto = menu.find((r) => r.label.startsWith("Auto"));
    assert(auto?.detail.includes("Auto uses GPT-7-Nova"), `the Auto row: ${JSON.stringify(auto)}`);
    await pick(page, "Auto");
    const sent = await send(page, "tidy the captions");
    assert(sent.model === "gpt-7-nova" && sent.effort === null, `sent: ${JSON.stringify(sent)}`);
    return auto.detail;
  });

  await check(`${theme}: a Codex model at capacity is said plainly, marked unavailable, still sent when chosen, and Auto passes it over`, async () => {
    const words = "Codex says GPT-7-Nova is at capacity right now, so this reply stopped. Choose GPT-6.2-Sol or another model in the model menu, and send your message again; files it already finished are kept.";
    await page.evaluate((w) => window.__rwPreview.refuseModel("gpt-7-nova", { code: "model_at_capacity", message: w }), words);
    await send(page, "add a title card");
    const said = await page.evaluate(() => document.querySelector(".dock, body").innerText);
    assert(said.includes("Codex stopped") && said.includes("GPT-7-Nova is at capacity right now"), "the chat did not say why the reply stopped");
    let menu = await modelMenu(page, "GPT-7-Nova");
    const nova = menu.find((r) => r.label === "GPT-7-Nova");
    assert(nova?.detail.startsWith("Unavailable right now"), `the GPT-7-Nova row: ${JSON.stringify(nova)}`);
    const auto = menu.find((r) => r.label.startsWith("Auto"));
    assert(auto?.detail.includes("Auto uses GPT-6.2-Sol"), `the Auto row: ${JSON.stringify(auto)}`);
    await page.screenshot({ path: join(SHOTS, `models-refused-${theme}.png`) });
    const viaAuto = await send(page, "add a title card");
    assert(viaAuto.model === "gpt-6.2-sol", `Auto sent ${viaAuto.model}`);
    menu = await modelMenu(page, "GPT-7-Nova");
    await pick(page, "GPT-7-Nova");
    const chosen = await send(page, "add a title card");
    assert(chosen.model === "gpt-7-nova", `the chosen model was swapped: ${JSON.stringify(chosen)}`);
    return `${nova.detail}; Auto then sent ${viaAuto.model}`;
  });

  await check(`${theme}: a Claude model no Reelwright knows shows in the menu, is sent as chosen, and a refusal is marked`, async () => {
    await chatNamed(page, "Music edit on the beat", "claude");
    const menu = await modelMenu(page, "Zephyr 6");
    await page.screenshot({ path: join(SHOTS, `models-claude-menu-${theme}.png`) });
    await pick(page, "Zephyr 6");
    await page.waitForFunction(() => document.querySelector(".comp .mdl b")?.textContent === "Zephyr 6", null, WAIT);
    const efforts = await effortMenu(page);
    assert(JSON.stringify(efforts) === JSON.stringify(["low", "high", "max"]), `the effort menu: ${JSON.stringify(efforts)}`);
    await pick(page, "max");
    const sent = await send(page, "make the recap shorter");
    assert(sent.provider === "claude" && sent.model === "claude-zephyr-6" && sent.effort === "max", `sent: ${JSON.stringify(sent)}`);
    const words = "Claude Code can't use claude-zephyr-6 on your account right now, so this reply stopped. Choose another model in the model menu, or Auto (Claude Code's own default), and send your message again.";
    await page.evaluate((w) => window.__rwPreview.refuseModel("claude-zephyr-6", { code: "model_unavailable", message: w }), words);
    await send(page, "make the recap shorter");
    const said = await page.evaluate(() => document.body.innerText);
    assert(said.includes("Claude stopped") && said.includes("can't use claude-zephyr-6"), "the chat did not say why the reply stopped");
    const again = await modelMenu(page, "Zephyr 6");
    const zephyr = again.find((r) => r.label === "Zephyr 6");
    assert(zephyr?.detail.startsWith("Unavailable right now"), `the Zephyr 6 row: ${JSON.stringify(zephyr)}`);
    await pick(page, "Auto");
    const auto = await send(page, "make the recap shorter");
    assert(auto.provider === "claude" && auto.model === null, `Claude's Auto sent ${JSON.stringify(auto)}`);
    return `menu ${menu.map((r) => r.label).join(" | ")}; Auto sends Claude Code's own default`;
  });

  await check(`${theme}: no page errors`, async () => {
    assert(!errors.length, errors.join("\n"));
  });
  await ctx.close();
}

await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
