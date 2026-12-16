// Headless checks for plain words and no internal files (0.9.2, the newcomer test's fix 10), driven
// through the browser preview in the light and the dark theme (RW_THEME, default dark):
//   - the Assets panel's "Made in this film" lists what the film's chat made (a video, notes) and none of
//     Reelwright's own record files (asset-cache/, edit/previews/, .json, .lock); the Scenes dock doesn't either
//     (?ownfiles=1 lists them as the host does);
//   - a clip with a word or two written on a tone or on music shows no words heard; a clip where
//     someone speaks shows its first words (?tones=1);
//   - the Edit header's button says "New edit", and with an edit already there a choice from it asks
//     "Replace this edit?" first: Keep it keeps the edit, Replace the edit replaces it, and the way back the
//     question names (the Undo arrow in the Edit panel) brings every clip back;
//   - Settings says nothing about an update to a version older than the one running (?receipt=old), says
//     "installed" about an update to the version running (?receipt=same), and still tells of an update
//     that didn't install (?receipt=cancelled);
//   - Tools has "Download voice and video tools", and that screen has no "film engine" on it;
//   - the Look panel's picker is "Flat (log) footage", its first choice "Normal color";
//   - a Socials checklist step draws its guide's bold and code, with no ** or ` left (?socialguide=1).
// New words are measured in the page: not red, and 4.5:1 or more against what is behind them.
// Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/plainwords.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const THEME = process.env.RW_THEME ?? "dark";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "plainwords");
mkdirSync(SHOTS, { recursive: true });
const STATE_ITEM = "reelwright.window.v1";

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
let warmed = false;
async function open(query, { view = "studio", mode = "auto", docks = ["director", "edit"], width = 1600 } = {}) {
  const ctx = await browser.newContext({ viewport: { width, height: 1000 } });
  await ctx.addInitScript(
    ([key, state]) => {
      if (!localStorage.getItem(key)) localStorage.setItem(key, JSON.stringify(state));
    },
    [STATE_ITEM, { theme: THEME, view, mode, open: { auto: docks, manual: docks }, onboarded: true }],
  );
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  await page.waitForSelector(".vsw");
  // The first page after a source change can be reloaded by vite once; let that happen first.
  if (!warmed) {
    warmed = true;
    await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
    await page.waitForSelector(".vsw");
  }
  return { page, ctx, errors };
}
async function menu(page, name, item) {
  await page.locator(`button[data-menu="${name}"]`).click();
  await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: item }).first().click();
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
    return { contrast: (l1 + 0.05) / (l2 + 0.05), red: sat > 0.4 && (hue < 25 || hue > 335) };
  }, selector);
async function readable(page, selector, what) {
  const m = await measure(page, selector);
  assert(!m.red, `${what} is red`);
  assert(m.contrast >= 4.5, `${what} is ${m.contrast.toFixed(2)}:1 against what is behind it`);
  return `${m.contrast.toFixed(1)}:1`;
}

/* ------------------------------------------------------------ the Assets panel */

await check(`Assets (${THEME}): Made in this film lists what the chat made, none of Reelwright's own record files`, async () => {
  const { page, ctx, errors } = await open("?chats=1&clip=1&ownfiles=1&tones=1", { mode: "manual", docks: ["scenes", "assets", "look"] });
  await page.waitForSelector("[data-asset-bin] .arow[data-asset]", { timeout: 30000 });
  await page.waitForSelector('[data-made] [data-made-file="out/timeline-1.mp4"]', { timeout: 10000 });
  const made = await page.locator("[data-made] [data-made-file]").evaluateAll((els) => els.map((e) => e.getAttribute("data-made-file")));
  const own = made.filter((f) => /\.(json|lock)$/i.test(f) || /^asset-cache\//.test(f) || /^edit\/previews\//.test(f));
  assert(!own.length, `Made in this film lists Reelwright's own files: ${own.join(", ")}`);
  assert(made.includes("notes/shot-list.md"), `the chat's notes are not listed: ${made.join(", ")}`);
  // Nowhere on the page: the Scenes dock's work files listed the asset posters too.
  const text = await page.evaluate(() => document.body.innerText);
  for (const word of ["analysis-video.json", "history.lock", "turn.lock", "poster.jpg", "clip3.mp4.json", "preview-3f9a1c2b4d5e6f70"]) assert(!text.includes(word), `"${word}" is on the page`);
  const kinds = await page.locator("[data-made] [data-made-file] small").allInnerTexts();
  assert(kinds.some((k) => /^Video · /.test(k)) && kinds.some((k) => /^Notes · /.test(k)), `the made files' kinds read ${JSON.stringify(kinds)}`);
  assert(!kinds.some((k) => /^(json|file|markdown|video|image)\b/.test(k)), `a made file's kind is the host's word: ${JSON.stringify(kinds)}`);
  const c = await readable(page, '[data-made] [data-made-file="notes/shot-list.md"] small', "a made file's kind line");
  await page.screenshot({ path: join(SHOTS, `assets-${THEME}.png`) });
  assert(!errors.length, errors.join("; "));
  await ctx.close();
  return `${made.length} listed: ${made.join(", ")}; kind line ${c}`;
});

await check(`Assets (${THEME}): words heard show for speech only, not for a word or two written on a tone or on music`, async () => {
  const { page, ctx } = await open("?chats=1&clip=1&tones=1", { mode: "manual", docks: ["scenes", "assets", "look"] });
  await page.waitForSelector('[data-asset-bin] .arow[data-asset="assets/music-bed.mp3"]', { timeout: 30000 });
  const heard = await page.locator("[data-asset-bin] .arow[data-asset]").evaluateAll((rows) => Object.fromEntries(rows.map((r) => [r.getAttribute("data-asset"), r.querySelector("[data-heard]")?.textContent?.trim() ?? null])));
  for (const f of ["assets/tone-1.mp4", "assets/tone-2.mp4", "assets/music-bed.mp3"]) assert(heard[f] === null, `${f} shows words heard: ${heard[f]}`);
  assert(/Ready when you are/.test(heard["assets/shop/arrival.mp4"] ?? ""), `the spoken clip shows ${heard["assets/shop/arrival.mp4"]}`);
  await ctx.close();
  return `speech: ${heard["assets/shop/arrival.mp4"]}; the tones and the music: nothing`;
});

/* ------------------------------------------------------------ New edit */

await check(`Edit (${THEME}): the button says New edit, and replacing an edit asks first`, async () => {
  const { page, ctx, errors } = await open("");
  await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  const clipsBefore = await page.locator("[data-item]").count();
  const names = await page.locator(".edhb > button").evaluateAll((bs) => bs.filter((b) => b.checkVisibility()).map((b) => b.textContent.trim()));
  assert(names.includes("New edit"), `the Edit header's buttons: ${names.join(" | ")}`);
  assert(!names.includes("New"), `a button still says only "New"`);
  const btn = page.locator(".edhb > button", { hasText: /^New edit$/ });
  const tip = (await btn.getAttribute("data-tip")) ?? (await btn.getAttribute("title"));
  assert(/asks before replacing/.test(tip ?? ""), `its tooltip: ${tip}`);
  await btn.click();
  await page.locator(".pop .pr", { hasText: "Empty edit" }).first().click();
  const dlg = page.locator(".dlg", { hasText: "Replace this edit?" });
  await dlg.waitFor({ timeout: 3000 }).catch(() => {});
  assert(await dlg.count(), `no question was asked; the edit ${(await page.locator('[data-item="clip-1"]').count()) ? "is still there" : "was replaced at once"}`);
  assert(await page.locator('[data-item="clip-1"]').count(), "the edit was replaced before the answer");
  const c = await readable(page, ".dlg p", "the question's text");
  // The way back the question names must be one that brings the edit back: the Edit panel's own Undo button does.
  // The menu bar's Edit > Undo and a plain Ctrl+Z go to the film's script history, so the question must not name them.
  const asked = (await dlg.innerText()).replace(/\s+/g, " ");
  assert(/Undo arrow in the Edit panel/.test(asked), `the question doesn't name the Edit panel's Undo: ${asked}`);
  assert(!/Ctrl\+Z|Edit > Undo/.test(asked), `the question sends the reader to a control that doesn't bring the edit back: ${asked}`);
  await page.screenshot({ path: join(SHOTS, `new-edit-${THEME}.png`) });
  await dlg.locator("[data-confirm-keep]").click();
  await page.waitForFunction(() => !document.querySelector(".dlg"), null, { timeout: 3000 });
  assert(await page.locator('[data-item="clip-1"]').count(), "Keep it replaced the edit");
  await btn.click();
  await page.locator(".pop .pr", { hasText: "Empty edit" }).first().click();
  await page.locator(".dlg button", { hasText: "Replace the edit" }).click();
  await page.waitForFunction(() => !document.querySelector('[data-item="clip-1"]') && !document.querySelector(".dlg"), null, { timeout: 8000 });
  // What the question promised: the Edit panel's Undo arrow brings the old edit back, every clip of it.
  const undo = page.locator('button.edtb[aria-label^="Undo"]');
  assert((await undo.count()) === 1 && (await undo.isVisible()) && !(await undo.isDisabled()), "the Edit panel's Undo arrow can't be pressed after the edit was replaced");
  await undo.click();
  await page.waitForSelector('[data-item="clip-1"]', { timeout: 8000 }).catch(() => {});
  const back = await page.locator("[data-item]").count();
  assert(back === clipsBefore, `the Undo arrow brought back ${back} of ${clipsBefore} clips`);
  assert(!errors.length, errors.join("; "));
  await ctx.close();
  return `asked, Keep it kept the edit, Replace the edit replaced it, the Undo arrow brought all ${back} clips back; question ${c}`;
});

/* ------------------------------------------------------------ Settings: the last update */

const lastUpdate = async (query) => {
  const { page, ctx } = await open(query);
  await menu(page, "Tools", "Settings");
  await page.waitForSelector(".dlg", { timeout: 5000 });
  // The Updates block is drawn once the update state is read.
  await page.locator(".dlg", { hasText: "Check for updates automatically" }).waitFor({ timeout: 8000 });
  await page.waitForTimeout(400);
  const lines = await page.locator(".dlg p").evaluateAll((ps) => ps.map((p) => p.textContent.trim()).filter((t) => /^Last update/.test(t)));
  return { page, ctx, lines };
};
await check(`Settings (${THEME}): an update to a version older than this one is not told as the last update`, async () => {
  const { page, ctx, lines } = await lastUpdate("?receipt=old");
  await page.screenshot({ path: join(SHOTS, `settings-old-${THEME}.png`) });
  assert(!lines.length, `Settings on 0.1.0 says: ${lines.join(" | ")}`);
  await ctx.close();
  return "nothing said about 0.0.9 on 0.1.0";
});
await check(`Settings (${THEME}): an update to the version running reads as installed; one that didn't install is still told`, async () => {
  const a = await lastUpdate("?receipt=same");
  assert(a.lines.length === 1 && a.lines[0] === "Last update: 0.0.9 to 0.1.0, installed.", `on 0.1.0 after the update to 0.1.0: ${JSON.stringify(a.lines)}`);
  const c = await readable(a.page, ".dlg [data-last-update]", "the last-update line");
  await a.page.screenshot({ path: join(SHOTS, `settings-same-${THEME}.png`) });
  await a.ctx.close();
  const b = await lastUpdate("?receipt=cancelled");
  assert(b.lines.length === 1 && /^Last update to 0\.1\.1: Windows setup was cancelled or did not finish/.test(b.lines[0]), `after a cancelled update to 0.1.1: ${JSON.stringify(b.lines)}`);
  await b.ctx.close();
  return `"${a.lines[0]}" (${c}); "${b.lines[0]}"`;
});

/* ------------------------------------------------------------ the first-launch downloads */

await check(`Tools (${THEME}): Download voice and video tools, with no "film engine" on its screen`, async () => {
  const { page, ctx } = await open("");
  await page.locator('button[data-menu="Tools"]').click();
  const items = await page.locator(".pop.menu-dd").first().innerText();
  assert(/Download voice and video tools/.test(items), `the Tools menu: ${items.replace(/\s+/g, " ")}`);
  assert(!/film engine/i.test(items), `the Tools menu still says "film engine"`);
  await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: "Download voice and video tools" }).first().click();
  await page.waitForSelector('[data-screen="setup"]');
  const text = await page.locator('[data-screen="setup"]').innerText();
  assert(/^Download voice and video tools/m.test(text), `the screen's heading: ${text.slice(0, 80)}`);
  assert(!/film engine/i.test(text), `the screen says "film engine": ${text.replace(/\s+/g, " ").slice(0, 200)}`);
  const c = await readable(page, '[data-screen="setup"] h2', "the screen's heading");
  await page.screenshot({ path: join(SHOTS, `setup-${THEME}.png`) });
  await ctx.close();
  return `heading ${c}`;
});

/* ------------------------------------------------------------ the Look panel */

await check(`Look (${THEME}): the picker is Flat (log) footage, its first choice Normal color, with a tooltip that says what it is`, async () => {
  const { page, ctx } = await open("?chats=1&clip=1", { mode: "manual", docks: ["scenes", "assets", "look"] });
  const row = page.locator("[data-session-look] .flog");
  await row.waitFor({ timeout: 30000 });
  const label = (await row.locator("span").first().innerText()).trim();
  assert(label === "Flat (log) footage", `the picker's label: ${label}`);
  const first = await row.locator("select option").first().innerText();
  assert(first === "Normal color", `its first choice: ${first}`);
  const tip = (await row.getAttribute("data-tip")) ?? (await row.getAttribute("title"));
  assert(/flat, grey-looking picture/.test(tip ?? ""), `its tooltip doesn't say what log footage is: ${tip}`);
  // The preview's film has an edit and the player shows one of its files: the panel's tools wait, dimmed as
  // disabled, until the user picks what they change (fix/092-edit-target). Read the label as the user works with it.
  const apply = page.locator("[data-session-look] [data-apply-edit]");
  if (await apply.count()) {
    await apply.click();
    await page.waitForFunction(() => !document.querySelector("[data-session-look] .flog")?.closest("fieldset")?.disabled, null, { timeout: 5000 });
  }
  const c = await readable(page, "[data-session-look] .flog span", "the picker's label");
  await page.screenshot({ path: join(SHOTS, `look-${THEME}.png`) });
  await ctx.close();
  return `label ${c}`;
});

/* ------------------------------------------------------------ Socials: the checklist */

await check(`Socials (${THEME}): a checklist step draws its guide's bold and code, no ** or \` left`, async () => {
  const { page, ctx, errors } = await open("?socialguide=1", { view: "socials" });
  await page.locator('[data-tab="guided"]').first().click();
  await page.waitForSelector(".socst li", { timeout: 10000 });
  const steps = await page.locator(".socst li").evaluateAll((ls) => ls.map((l) => ({ text: l.querySelector(".grow")?.textContent?.trim() ?? "", bold: [...l.querySelectorAll(".grow strong")].map((b) => b.textContent), code: [...l.querySelectorAll(".grow code, .grow .fchip")].map((b) => b.textContent) })));
  assert(steps.length === 4, `${steps.length} steps`);
  const raw = steps.filter((s) => /\*\*|`/.test(s.text));
  assert(!raw.length, `raw marks in: ${raw.map((s) => s.text).join(" | ")}`);
  assert(steps[1].bold.join(",") === "Advanced,Go to ... (unsafe)", `step 2's bold words: ${steps[1].bold.join(",")}`);
  assert(steps[3].code.join(",") === "Windows Credential Manager", `step 4's code words: ${steps[3].code.join(",")}`);
  const c = await readable(page, ".socst li .grow strong", "a step's bold word");
  await page.screenshot({ path: join(SHOTS, `socials-${THEME}.png`) });
  assert(!errors.length, errors.join("; "));
  await ctx.close();
  return `4 steps drawn; bold ${c}`;
});

await browser.close();
console.log(failed ? `\n${failed} FAILED` : "\nALL PASS");
process.exit(failed ? 1 : 0);
