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
//   - a read of the lists that fails for a provider (its program slow to start) keeps that provider's last
//     good list and the chosen model: the message still goes with the model the user chose, the menu says
//     the list is from the last read; a chosen model the list drops keeps its name and is sent as chosen;
//     a sign-out is shown as it is, and the choice is still sent as chosen;
//   - the lists are cached for two minutes (no ?modelsttl=): menu openings inside them read nothing, the
//     first one after them reads again; an at-capacity mark lasts 30 minutes, a can't-use mark stays
//     (the page's clock is moved forward for these: window.__rwSkew, milliseconds added to Date.now());
//   - a setup chat (Socials, ?setupchats=1) follows the same rules: its menu reads the lists again, Auto
//     sends the newest usable model, refusals are marked and passed over, a choice is sent as chosen.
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

async function open(theme, query = "?chats=1&modelsttl=0", view = "studio", width = 1400) {
  const ctx = await browser.newContext({ viewport: { width, height: 900 } });
  await ctx.addInitScript(([t, v]) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: v, mode: "auto", open: { auto: ["director"], manual: ["director"] }, onboarded: true }));
    // The page's clock can be moved forward (the two-minute cache, the 30-minute mark): Date.now() + __rwSkew.
    const real = Date.now.bind(Date);
    window.__rwSkew = 0;
    Date.now = () => real() + window.__rwSkew;
  }, [theme, view]);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  await page.waitForSelector(view === "socials" ? ".setchat .selb.mdl" : '.comp textarea[aria-label="Ask the Director"]', { timeout: 30000 });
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
const reads = (page) => page.evaluate(() => window.__rwPreview.modelReads());
const skew = (page, ms) => page.evaluate((by) => void (window.__rwSkew += by), ms);
const button = (page, root = ".comp") => page.evaluate((r) => document.querySelector(`${r} .selb.mdl b`)?.textContent ?? null, root);
/**
 * Open the model menu (of the film chat, or of the setup chat with root ".setchat") and give its rows once
 * the read it started, if it started one, has come back; `read` says whether it read the lists.
 */
async function openMenu(page, root = ".comp") {
  await page.keyboard.press("Escape");
  const before = await reads(page);
  await page.click(`${root} .selb.mdl`);
  await page.waitForSelector(".pop.mpop", WAIT);
  await page.waitForTimeout(700);
  return { menu: await rows(page), read: (await reads(page)) - before };
}
const has = (menu, label) => menu.some((r) => r.label === label);
const KEPT = "Codex's list couldn't be read";

const sends = (page) => page.evaluate(() => window.__rwPreview.harnessSends());
/** Send a message in the open setup chat and wait for its turn to end; the turn as the preview got it. */
async function sendSetup(page, text) {
  const before = (await sends(page)).length;
  await page.fill(".setchat textarea.txt", text);
  await page.keyboard.press("Enter");
  await page.waitForFunction((n) => window.__rwPreview.harnessSends().length > n, before, WAIT);
  await page.waitForFunction(() => document.querySelector(".setchat .send")?.getAttribute("aria-label") === "Send" && !document.querySelector(".setchat textarea.txt").value, null, WAIT);
  return (await sends(page)).at(-1);
}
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

  // A page of its own for each group below, so nothing an earlier check refused or chose carries over.
  {
    const { page, ctx, errors } = await open(theme);
    await page.evaluate((codex) => window.__rwPreview.providerModels("codex", codex), CODEX);
    await chatNamed(page, "Color grade the morning shots", "codex");
    const choose = async (label, effort) => {
      // Each check starts from Codex's full list, read and working (whatever the check before left).
      await page.evaluate((codex) => (window.__rwPreview.providerRead("codex", null), window.__rwPreview.providerModels("codex", codex)), CODEX);
      await modelMenu(page, label);
      await pick(page, label);
      await page.waitForFunction((l) => document.querySelector(".comp .mdl b")?.textContent === l, label, WAIT);
      if (!effort) return;
      // The composer's effort button, or the model menu's Set the effort where the Director is too narrow for it.
      await effortMenu(page);
      await pick(page, effort);
    };

    await check(`${theme}: a read of the lists that fails keeps the chosen model and the list: sent as chosen, and Auto still picks`, async () => {
      await choose("GPT-6.2-Sol", "high");
      await page.evaluate(() => window.__rwPreview.providerRead("codex", "unreadable"));
      const { menu, read } = await openMenu(page);
      assert(read === 1, `the menu opening read the lists ${read} times`);
      await page.screenshot({ path: join(SHOTS, `models-failed-read-${theme}.png`) });
      assert(has(menu, "GPT-7-Nova") && has(menu, "GPT-6.2-Sol"), `Codex's last good list is gone from the menu: ${JSON.stringify(menu)}`);
      assert(has(menu, KEPT), `the menu does not say its list is from the last read: ${JSON.stringify(menu)}`);
      await page.keyboard.press("Escape");
      const shown = await button(page);
      assert(shown === "GPT-6.2-Sol", `the composer's model button changed to "${shown}"`);
      const sent = await send(page, "tidy the captions");
      assert(sent.provider === "codex" && sent.model === "gpt-6.2-sol" && sent.effort === "high", `the chosen model was not sent as chosen: ${JSON.stringify(sent)}`);
      // Auto, with the read still failing: the newest model of the last good list.
      await openMenu(page);
      await pick(page, "Auto");
      const auto = await send(page, "tidy the captions");
      assert(auto.model === "gpt-7-nova", `Auto sent ${JSON.stringify(auto)}`);
      // The read works again: the note goes.
      await page.evaluate(() => window.__rwPreview.providerRead("codex", null));
      const again = await openMenu(page);
      assert(again.read === 1 && !has(again.menu, KEPT) && has(again.menu, "GPT-7-Nova"), `after a read that works: ${JSON.stringify(again)}`);
      return `button ${shown}; sent ${sent.model}, ${sent.effort}; Auto sent ${auto.model}`;
    });

    await check(`${theme}: a chosen model the provider's list drops keeps its name and is sent as chosen`, async () => {
      await choose("GPT-6.2-Sol", "high");
      await page.evaluate((codex) => window.__rwPreview.providerModels("codex", codex.filter((m) => m.id !== "gpt-6.2-sol")), CODEX);
      const { menu } = await openMenu(page);
      assert(!has(menu, "GPT-6.2-Sol") && has(menu, "GPT-7-Nova"), `the menu: ${JSON.stringify(menu)}`);
      await page.keyboard.press("Escape");
      const shown = await button(page);
      assert(shown === "GPT-6.2-Sol", `the composer's model button reads "${shown}"`);
      const sent = await send(page, "make it shorter");
      assert(sent.model === "gpt-6.2-sol" && sent.effort === "high", `sent: ${JSON.stringify(sent)}`);
      await page.evaluate((codex) => window.__rwPreview.providerModels("codex", codex), CODEX);
      return `button ${shown}; sent ${sent.model}, ${sent.effort}`;
    });

    await check(`${theme}: a sign-out is shown as it is (no models kept), and the chosen model is still sent as chosen`, async () => {
      await choose("GPT-6.2-Sol", "high");
      await page.evaluate(() => window.__rwPreview.providerRead("codex", "signed-out"));
      const { menu } = await openMenu(page);
      assert(!has(menu, "GPT-7-Nova") && !has(menu, KEPT), `a signed-out Codex still lists models: ${JSON.stringify(menu)}`);
      assert(menu.some((r) => r.label.startsWith("Add a sign-in") && r.label.includes("Codex")), `no sign-in row: ${JSON.stringify(menu)}`);
      await page.keyboard.press("Escape");
      const shown = await button(page);
      const sent = await send(page, "make it shorter");
      assert(shown === "GPT-6.2-Sol" && sent.provider === "codex" && sent.model === "gpt-6.2-sol", `button "${shown}", sent ${JSON.stringify(sent)}`);
      await page.evaluate(() => window.__rwPreview.providerRead("codex", null));
      return `button ${shown}; sent ${sent.model}`;
    });

    await check(`${theme}: no page errors (failed reads)`, async () => {
      assert(!errors.length, errors.join("\n"));
    });
    await ctx.close();
  }

  {
    // The real cache: no ?modelsttl=, so a read stays fresh for Reelwright's own two minutes.
    const { page, ctx, errors } = await open(theme, "?chats=1");
    await chatNamed(page, "Color grade the morning shots", "codex");
    await page.waitForTimeout(800);

    await check(`${theme}: the lists are cached for two minutes: openings inside them read nothing, the first after them reads again`, async () => {
      // Codex starts listing a new model after Reelwright's start-up read.
      await page.evaluate((codex) => window.__rwPreview.providerModels("codex", codex), CODEX);
      const inside = [];
      for (let i = 0; i < 3; i++) inside.push(await openMenu(page));
      assert(inside.every((o) => o.read === 0), `openings inside two minutes read the lists: ${inside.map((o) => o.read)}`);
      assert(!has(inside[2].menu, "GPT-7-Nova"), "the new model showed without a read");
      await skew(page, 100_000);
      const early = await openMenu(page);
      assert(early.read === 0, `an opening 100 seconds on read the lists ${early.read} times`);
      await skew(page, 25_000);
      const after = await openMenu(page);
      assert(after.read === 1, `the first opening after two minutes read the lists ${after.read} times`);
      assert(has(after.menu, "GPT-7-Nova"), `the new model is not in the menu after the read: ${JSON.stringify(after.menu)}`);
      const next = await openMenu(page);
      assert(next.read === 0, `the opening right after that read them again (${next.read})`);
      return `reads: 0, 0, 0 inside two minutes; 0 at 100 s; 1 at 125 s; 0 right after`;
    });

    await check(`${theme}: an at-capacity mark lasts 30 minutes; a model the account can't use stays marked`, async () => {
      const unavailable = (menu, label) => !!menu.find((r) => r.label === label)?.detail.startsWith("Unavailable right now");
      await page.evaluate(() => {
        window.__rwPreview.refuseModel("gpt-7-nova", { code: "model_at_capacity", message: "Codex says GPT-7-Nova is at capacity right now, so this reply stopped." });
        window.__rwPreview.refuseModel("gpt-6-astra", { code: "model_unavailable", message: "Codex can't use GPT-6-Astra on your ChatGPT account right now, so this reply stopped." });
      });
      for (const label of ["GPT-7-Nova", "GPT-6-Astra"]) {
        await openMenu(page);
        await pick(page, label);
        await send(page, "add a title card");
      }
      // Both would answer again from here on; only the marks say otherwise.
      await page.evaluate(() => {
        window.__rwPreview.refuseModel("gpt-7-nova", null);
        window.__rwPreview.refuseModel("gpt-6-astra", null);
      });
      let { menu } = await openMenu(page);
      assert(unavailable(menu, "GPT-7-Nova") && unavailable(menu, "GPT-6-Astra"), `the marks: ${JSON.stringify(menu)}`);
      await skew(page, 29 * 60_000);
      ({ menu } = await openMenu(page));
      assert(unavailable(menu, "GPT-7-Nova"), "the at-capacity mark was gone after 29 minutes");
      assert(menu.find((r) => r.label.startsWith("Auto"))?.detail.includes("Auto uses GPT-6.2-Sol"), `Auto at 29 minutes: ${JSON.stringify(menu[0])}`);
      await skew(page, 2 * 60_000);
      ({ menu } = await openMenu(page));
      assert(!unavailable(menu, "GPT-7-Nova"), "the at-capacity mark was still there after 31 minutes");
      assert(unavailable(menu, "GPT-6-Astra"), "the can't-use mark was gone after 31 minutes");
      const auto = menu.find((r) => r.label.startsWith("Auto"));
      assert(auto?.detail.includes("Auto uses GPT-7-Nova"), `Auto at 31 minutes: ${JSON.stringify(auto)}`);
      await pick(page, "Auto");
      const sent = await send(page, "add a title card");
      assert(sent.model === "gpt-7-nova", `Auto sent ${sent.model}`);
      return `marked at 29 minutes, not at 31; the can't-use mark stays; Auto then sent ${sent.model}`;
    });

    await check(`${theme}: no page errors (cache)`, async () => {
      assert(!errors.length, errors.join("\n"));
    });
    await ctx.close();
  }

  {
    // A setup chat (Socials): the same rules as a film chat. The page is 2200 wide because the Guided
    // setup tab lays the setup chat out wider than a 1400 window, with its composer's buttons past the edge.
    const { page, ctx, errors } = await open(theme, "?setupchats=1&modelsttl=0", "socials", 2200);
    await page.waitForFunction(() => document.querySelector(".setchat")?.getAttribute("data-chat") === "setup-codex" && document.querySelector(".setchat .selb.mdl")?.getAttribute("data-provider") === "codex", null, WAIT);
    await page.evaluate((codex) => window.__rwPreview.providerModels("codex", codex), CODEX);
    const S = ".setchat";

    await check(`${theme}: a setup chat's model menu reads the lists again as it opens, and Auto sends the newest model the account lists`, async () => {
      const { menu, read } = await openMenu(page, S);
      await page.screenshot({ path: join(SHOTS, `models-setup-menu-${theme}.png`) });
      assert(read === 1, `the setup chat's menu opening read the lists ${read} times`);
      assert(has(menu, "GPT-7-Nova"), `the new model is not in the setup chat's menu: ${JSON.stringify(menu)}`);
      const auto = menu.find((r) => r.label.startsWith("Auto"));
      assert(auto?.detail.includes("Auto uses GPT-7-Nova"), `the Auto row: ${JSON.stringify(auto)}`);
      await page.keyboard.press("Escape");
      const sent = await sendSetup(page, "which accounts are set up?");
      assert(sent.path === "setup:setup-codex" && sent.provider === "codex" && sent.model === "gpt-7-nova" && sent.effort === null, `sent: ${JSON.stringify(sent)}`);
      return auto.detail;
    });

    await check(`${theme}: a refusal in a setup chat is marked, Auto passes the model over, and it is still sent when chosen`, async () => {
      await page.evaluate(() => window.__rwPreview.refuseModel("gpt-7-nova", { code: "model_at_capacity", message: "Codex says GPT-7-Nova is at capacity right now, so this reply stopped. Choose GPT-6.2-Sol or another model in the model menu, and send your message again." }));
      await sendSetup(page, "which accounts are set up?");
      const said = await page.evaluate(() => document.querySelector(".setchat").innerText);
      assert(said.includes("Codex stopped") && said.includes("GPT-7-Nova is at capacity right now"), "the setup chat did not say why the reply stopped");
      const { menu } = await openMenu(page, S);
      const nova = menu.find((r) => r.label === "GPT-7-Nova");
      assert(nova?.detail.startsWith("Unavailable right now"), `the GPT-7-Nova row: ${JSON.stringify(nova)}`);
      assert(menu.find((r) => r.label.startsWith("Auto"))?.detail.includes("Auto uses GPT-6.2-Sol"), `the Auto row: ${JSON.stringify(menu[0])}`);
      await page.screenshot({ path: join(SHOTS, `models-setup-refused-${theme}.png`) });
      await page.keyboard.press("Escape");
      const viaAuto = await sendSetup(page, "which accounts are set up?");
      assert(viaAuto.model === "gpt-6.2-sol", `Auto sent ${viaAuto.model}`);
      await openMenu(page, S);
      await pick(page, "GPT-7-Nova");
      const chosen = await sendSetup(page, "which accounts are set up?");
      assert(chosen.model === "gpt-7-nova", `the chosen model was swapped: ${JSON.stringify(chosen)}`);
      return `${nova.detail}; Auto then sent ${viaAuto.model}; chosen, sent ${chosen.model}`;
    });

    await check(`${theme}: a setup chat's chosen model is sent as chosen when the list drops it, and when a read fails`, async () => {
      await openMenu(page, S);
      await pick(page, "GPT-6.2-Sol");
      await page.waitForFunction(() => document.querySelector(".setchat .selb.mdl b")?.textContent === "GPT-6.2-Sol", null, WAIT);
      await page.evaluate((codex) => window.__rwPreview.providerModels("codex", codex.filter((m) => m.id !== "gpt-6.2-sol")), CODEX);
      const dropped = await openMenu(page, S);
      assert(!has(dropped.menu, "GPT-6.2-Sol"), `the menu: ${JSON.stringify(dropped.menu)}`);
      await page.keyboard.press("Escape");
      const first = await sendSetup(page, "which accounts are set up?");
      assert(first.model === "gpt-6.2-sol" && (await button(page, S)) === "GPT-6.2-Sol", `the list dropped it: button "${await button(page, S)}", sent ${JSON.stringify(first)}`);
      await page.evaluate(() => window.__rwPreview.providerRead("codex", "unreadable"));
      const failed = await openMenu(page, S);
      assert(has(failed.menu, "GPT-7-Nova") && has(failed.menu, KEPT), `a failed read: ${JSON.stringify(failed.menu)}`);
      await page.keyboard.press("Escape");
      const second = await sendSetup(page, "which accounts are set up?");
      assert(second.model === "gpt-6.2-sol" && (await button(page, S)) === "GPT-6.2-Sol", `a failed read: button "${await button(page, S)}", sent ${JSON.stringify(second)}`);
      return `sent ${first.model} with the list without it, and ${second.model} after a failed read`;
    });

    await check(`${theme}: no page errors (setup chat)`, async () => {
      assert(!errors.length, errors.join("\n"));
    });
    await ctx.close();
  }
}

await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
