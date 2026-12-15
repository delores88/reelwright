// Every manual control is the user's to override and stays so (0.9.0, the brief: "AI is setting each
// setting from the get go and user can override or adjust whatever ai did", "the settings AI creates
// shouldn't be baked in to a point a user can't undo them"). On the browser preview:
//   1. Captions chosen by hand is listed in film.json's set_by_hand; the pin's release takes it off
//      the list and keeps the value (before, a release did nothing to film.json).
//   2. The film's chat changes that listed value during its turn: after the turn it goes back and is
//      said under the field (before, film.json wasn't read again after a turn).
//   2c. The user opens another film while the chat's turn runs, or opens it and comes back: the
//      Captions they set by hand still comes back when the turn ends (before, the turn's end read
//      the film's look as open then, so the chat's value stayed, still listed as the user's).
//   3. The Edit item menu's "Mute this clip" lists item.muted as set by hand, as the inspector's does
//      (before, the chat's next write could unmute it without a word).
//   4. A change in the film's Mixer is made on the mix as the film has it now: what the chat changed
//      since the Mixer read it stays (before, the Mixer wrote its old copy back over it).
// Run in both themes:
//   RW_PREVIEW_URL=http://127.0.0.1:1517/ RW_THEME=dark node tests/aiset.e2e.mjs
//   RW_PREVIEW_URL=http://127.0.0.1:1517/ RW_THEME=light node tests/aiset.e2e.mjs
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

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const context = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
const errors = [];
await context.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, open: { auto: ["director", "edit", "look", "mixer"], manual: ["director", "edit", "look", "mixer"] } }));
}, THEME);

async function open(query = "?chats=1") {
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(URL0 + query);
  await page.waitForFunction(() => window.__rwPreview?.timeline() != null, null, { timeout: 30000 });
  return page;
}
const filmPath = (page) => page.evaluate(() => window.__rwPreview.timelinePath());
const filmJson = (page) => page.evaluate(() => window.__rwPreview.filmJson(window.__rwPreview.timelinePath()));
async function until(page, fn, arg, what, ms = 5000) {
  await page.waitForFunction(fn, arg, { timeout: ms }).catch(() => {
    throw new Error(what);
  });
}
const captionsRow = (page) => page.locator(".fr", { has: page.locator("label", { hasText: /^Captions$/ }) }).first();
async function chooseCaptions(page, name) {
  await captionsRow(page).locator("button.fs").click();
  await page.locator(".pop .pr", { hasText: name }).first().click();
}

await check("1. Captions set by hand is on film.json's list; the pin's release takes it off and keeps the value", async () => {
  const page = await open("?chats=1");
  await captionsRow(page).waitFor({ timeout: 10000 });
  await chooseCaptions(page, "Burned in");
  await until(page, () => (window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.set_by_hand ?? []).includes("captions"), null, "captions isn't listed as set by hand");
  let f = await filmJson(page);
  assert(f.captions === "burn-in", `film.json captions: ${f.captions}`);
  await captionsRow(page).screenshot({ path: join(SHOTS, `aiset-captions-pinned-${THEME}.png`) });
  await captionsRow(page).locator("button.pn").click();
  await until(page, () => !(window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.set_by_hand ?? ["captions"]).includes("captions"), null, "the release left captions on the list");
  f = await filmJson(page);
  assert(f.captions === "burn-in", `the release changed captions to ${f.captions}`);
  assert((await captionsRow(page).locator(".am").count()) === 1, "the field doesn't show Auto's mark after the release");
  await page.close();
  return `set_by_hand ${JSON.stringify(f.set_by_hand)}, captions still ${f.captions}`;
});

async function newEditTurn(page) {
  const own = page.locator(".edhb button", { hasText: /^New/ });
  if (await own.isVisible()) await own.click();
  else {
    await page.locator(".edhb button", { hasText: /^More/ }).click();
    await page.locator(".pop .pr", { hasText: "New edit…" }).first().click();
  }
  await page.locator(".pop .pr", { hasText: "From the film's clips" }).first().click();
  // 0.9.2: with an edit already there, Reelwright asks before it replaces it.
  const replaceOk = page.locator(".dlg button", { hasText: "Replace the edit" });
  if (await replaceOk.waitFor({ timeout: 700 }).then(() => true, () => false)) await replaceOk.click();
}

await check("2. the chat changes a listed film value during its turn, with the list or leaving it out: it goes back after the turn, said under the field or, when that is off screen, on the status line", async () => {
  const page = await open("?chats=1&turnms=2500");
  // The sample chat's writer question waits for an answer; a turn can't start before it.
  const card = page.locator(".qcard", { hasText: "cost total" }).first();
  await card.waitFor({ timeout: 10000 });
  await card.locator(".qrow", { hasText: "$12K" }).click();
  await card.locator(".qdone").waitFor({ timeout: 5000 });
  await chooseCaptions(page, "Subtitle files");
  await until(page, () => (window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.set_by_hand ?? []).includes("captions"), null, "captions isn't listed");
  const path = await filmPath(page);
  const said = [];
  // The list as the chat read it, then (0.8.3's rule) the list left out.
  for (const [n, list] of [[1, ["captions"]], [2, null]]) {
    // A turn: the AI is asked to set a new edit's clips (the first pass), and runs 2.5 s.
    await newEditTurn(page);
    await until(page, (k) => window.__rwPreview.harnessSends().length >= k, n, `turn ${n} didn't start`, 8000);
    await page.evaluate(([p, l]) => window.__rwPreview.chatWritesFilm(p, { captions: "off", set_by_hand: l }), [path, list]);
    await until(page, () => window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.captions === "export", null, `turn ${n}: the user's captions didn't come back`, 8000);
    const f = await filmJson(page);
    assert(f.hand_listed && JSON.stringify(f.set_by_hand) === '["captions"]', `turn ${n}: film.json's list ${JSON.stringify(f.set_by_hand)} (listed ${f.hand_listed})`);
    const note = page.locator("[data-look-note]");
    await note.waitFor({ timeout: 3000 }).catch(() => {
      throw new Error(`turn ${n}: nothing said under the field`);
    });
    const text = (await note.innerText()).trim();
    assert(/Kept your Captions at Subtitle files \(SRT and VTT\): you set it by hand/.test(text), text);
    assert((await captionsRow(page).locator("button.fs").innerText()).includes("Subtitle files"), `turn ${n}: the field shows the chat's value`);
    // The user sees it: under the field when that is on screen, else on the status line (at this window's
    // height the row of panels under the player starts folded to its headers, the Look panel's field too).
    const seen = await page.evaluate(async (n) => {
      const el = document.querySelector("[data-look-note]");
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(r.left + 8, r.top + r.height / 2);
      const told = async () => (await import("/src/shell/actions.ts")).recentNotices.filter((x) => /^Kept your Captions at Subtitle files/.test(x.text));
      for (let t = 0; t < 20 && (await told()).length < n; t++) await new Promise((go) => setTimeout(go, 100));
      return { under: !!hit && el.contains(hit), told: (await told()).length, last: (await told()).at(-1)?.text ?? null };
    }, n);
    assert(seen.under || seen.told >= n, `turn ${n}: nothing the user can see says it (the note under the field is off screen; the status line said it ${seen.told} times)`);
    if (n === 1) await page.screenshot({ path: join(SHOTS, `aiset-captions-kept-${THEME}.png`) });
    if (n === 1 && !seen.under) said.push(`status line: ${seen.last}`);
    said.push(text);
    await page.waitForTimeout(800);
  }
  await page.close();
  return said.join(" | ");
});

await check("2b. the user turns “AI sets each clip” off; the chat turns it on during its turn: it goes back off, said on the Edit dock's note line in a narrow window", async () => {
  const page = await open("?chats=1&turnms=2500");
  await page.setViewportSize({ width: 1100, height: 1000 });
  const card = page.locator(".qcard", { hasText: "cost total" }).first();
  await card.waitFor({ timeout: 10000 });
  await card.locator(".qrow", { hasText: "$12K" }).click();
  await card.locator(".qdone").waitFor({ timeout: 5000 });
  const sw = page.locator("[data-firstpass] .fpass-sw");
  await sw.click();
  await until(page, () => (window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.set_by_hand ?? []).includes("ai_sets_new_clips"), null, "the switch isn't listed as set by hand");
  const path = await filmPath(page);
  // Off, a new edit's clips wait behind one click; that click is the chat's turn.
  await newEditTurn(page);
  await page.locator("[data-firstpass-ask]").click();
  await until(page, () => window.__rwPreview.harnessSends().length >= 1, null, "the ask didn't send", 8000);
  await page.evaluate((p) => window.__rwPreview.chatWritesFilm(p, { ai_sets_new_clips: true, set_by_hand: null }), path);
  await until(page, () => window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.ai_sets_new_clips === false, null, "the user's Off didn't come back", 8000);
  const line = page.locator(".ednote", { hasText: "Kept your" });
  await line.waitFor({ timeout: 3000 }).catch(() => {
    throw new Error("nothing said on the Edit dock's note line");
  });
  const text = (await line.innerText()).trim();
  assert(/Kept your “AI sets the look and sound of new clips” off: you set it by hand/.test(text), text);
  assert((await sw.getAttribute("aria-pressed")) === "false", "the switch shows the chat's On");
  await page.locator('[data-dock="edit"]').screenshot({ path: join(SHOTS, `aiset-switch-kept-${THEME}.png`) });
  await page.close();
  return text;
});

await check("2c. the user opens another film while the chat's turn runs, or opens it and comes back: their Captions still comes back at the turn's end", async () => {
  const page = await open("?chats=1&turnms=3000");
  const card = page.locator(".qcard", { hasText: "cost total" }).first();
  await card.waitFor({ timeout: 10000 });
  await card.locator(".qrow", { hasText: "$12K" }).click();
  await card.locator(".qdone").waitFor({ timeout: 5000 });
  await chooseCaptions(page, "Subtitle files");
  await until(page, () => (window.__rwPreview.filmJson(window.__rwPreview.timelinePath())?.set_by_hand ?? []).includes("captions"), null, "captions isn't listed");
  const path = await filmPath(page);
  const other = page.locator(".nv2-name", { hasText: "Budget Walkthrough" }).first();
  const back = page.locator(".nv2-name", { hasText: await page.evaluate(() => window.__rwPreview.filmOpened().split("\\").pop()) }).first();
  const said = [];
  // Away until the turn ends; then away and back before it ends.
  for (const [n, comeBack] of [[1, false], [2, true]]) {
    await newEditTurn(page);
    await until(page, (k) => window.__rwPreview.harnessSends().length >= k, n, `turn ${n} didn't start`, 8000);
    await page.evaluate((p) => window.__rwPreview.chatWritesFilm(p, { captions: "off", set_by_hand: ["captions"] }), path);
    await other.click();
    await until(page, (p) => window.__rwPreview.filmOpened() !== p, path, `turn ${n}: the other film didn't open`);
    if (comeBack) {
      await back.click();
      await until(page, (p) => window.__rwPreview.filmOpened() === p, path, `turn ${n}: the film didn't open again`);
    }
    await until(page, (p) => window.__rwPreview.filmJson(p)?.captions === "export", path, `turn ${n}: the user's captions didn't come back`, 8000);
    const f = await page.evaluate((p) => window.__rwPreview.filmJson(p), path);
    assert(JSON.stringify(f.set_by_hand) === '["captions"]', `turn ${n}: film.json's list ${JSON.stringify(f.set_by_hand)}`);
    if (!comeBack) {
      await back.click();
      await until(page, (p) => window.__rwPreview.filmOpened() === p, path, `turn ${n}: the film didn't open again`);
    }
    await captionsRow(page).waitFor({ timeout: 5000 });
    const shown = await captionsRow(page).locator("button.fs").innerText();
    assert(shown.includes("Subtitle files"), `turn ${n}: the field shows ${shown}`);
    said.push(`turn ${n}: ${f.captions}, ${JSON.stringify(f.set_by_hand)}`);
    if (n === 2) await captionsRow(page).screenshot({ path: join(SHOTS, `aiset-captions-kept-away-${THEME}.png`) });
    await page.waitForTimeout(3500);
  }
  await page.close();
  return said.join("; ");
});

await check("3. the Edit item menu's Mute this clip lists item.muted as set by hand", async () => {
  const page = await open("?chats=1");
  const tl = await page.evaluate(() => window.__rwPreview.timeline());
  const audio = tl.tracks.filter((t) => t.kind === "audio").flatMap((t) => t.items.filter((i) => i.kind === "clip" && !i.muted));
  const it = audio[0];
  assert(it, "no sound clip to mute");
  await page.locator(`[data-item="${it.id}"]`).first().click({ button: "right" });
  await page.locator(".pop .pr", { hasText: "Mute this clip" }).first().click();
  await until(
    page,
    (id) => {
      const t = window.__rwPreview.timeline();
      const i = t.tracks.flatMap((x) => x.items).find((x) => x.id === id);
      return i?.muted === true;
    },
    it.id,
    "the clip wasn't muted",
  );
  const now = (await page.evaluate(() => window.__rwPreview.timeline())).tracks.flatMap((x) => x.items).find((x) => x.id === it.id);
  assert((now.effects?.set_by_hand ?? []).includes("item.muted"), `${it.id}'s set_by_hand: ${JSON.stringify(now.effects?.set_by_hand)}`);
  await page.close();
  return `${it.id}: muted, set_by_hand ${JSON.stringify(now.effects.set_by_hand)}`;
});

await check("4. a Mixer change goes on the mix as the film has it now: the chat's narration level stays", async () => {
  const page = await open("?jobs=none");
  const manual = page.locator('.snd [data-mix-mode="manual"]');
  await manual.waitFor({ timeout: 10000 });
  const path = await filmPath(page);
  // The chat sets the narration level (rw film mix) behind the Mixer's back.
  await page.evaluate((p) => window.__rwPreview.chatSetsNarration(p, 0.3), path);
  await manual.click();
  await until(page, (p) => window.__rwPreview.mixNow(p).mode === "manual", path, "Manual wasn't saved");
  const now = await page.evaluate((p) => window.__rwPreview.mixNow(p), path);
  assert(now.narration?.gain === 0.3, `the narration level went back to ${now.narration?.gain} (the chat set 0.3)`);
  await page.locator(".snd").first().screenshot({ path: join(SHOTS, `aiset-mixer-${THEME}.png`) });
  await page.close();
  return "the Mix set to Manual; the chat's narration level 0.3 stays";
});

await check("5. the chat sets Exposure and Contrast on an edit clip while the Look is open: both sliders show the AI mark and offer Back to the original", async () => {
  const page = await open("?chats=1");
  await page.locator(".edhb button", { hasText: "Preview" }).click();
  await page.waitForSelector('[data-item="clip-2"]', { timeout: 10000 });
  await page.locator('[data-item="clip-2"]').first().click({ position: { x: 20, y: 10 } });
  const look = page.locator("[data-session-look]");
  await page.waitForFunction(() => !document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled, null, { timeout: 5000 });
  assert(!(await look.locator("[data-byai]").count()), "an AI mark is on before the chat set anything");
  // Let the preview settle, so nothing else redraws the docks; then the chat sets one value, and the next.
  await page.waitForTimeout(3000);
  for (const k of ["exposure", "contrast"]) {
    await page.evaluate((key) => window.__rwPreview.chatWrites("clip-2", key, 0.3), k);
    await page.waitForFunction((label) => [...document.querySelectorAll("[data-session-look] label.fsl")].some((l) => l.innerText.includes(label) && Number(l.querySelector("input").value) === 0.3), k === "exposure" ? "Exposure" : "Contrast", { timeout: 4000 });
    await page.waitForTimeout(800);
  }
  for (const k of ["exposure", "contrast"]) await look.locator(`[data-byai="${k}"]`).waitFor({ timeout: 3000 }).catch(() => assert(false, `${k} has no AI mark after the chat set it`));
  for (const k of ["exposure", "contrast"]) {
    await look.locator(`[data-byai="${k}"]`).click();
    assert(await page.locator('[role="menuitem"]', { hasText: "Back to the original" }).count(), `${k} doesn't offer Back to the original`);
    await page.keyboard.press("Escape");
  }
  await page.close();
  return "Exposure and Contrast both marked, both offer Back to the original";
});

await check("6. a value set by hand on an edit clip (Stabilize, End key) never shows the AI mark, not even while the change waits to be saved", async () => {
  const page = await open("?chats=1");
  await page.locator(".edhb button", { hasText: "Preview" }).click();
  await page.waitForSelector('[data-item="clip-2"]', { timeout: 10000 });
  await page.locator('[data-item="clip-2"]').first().click({ position: { x: 20, y: 10 } });
  const look = page.locator("[data-session-look]");
  await page.waitForFunction(() => !document.querySelector("[data-session-look] fieldset.pp-fs")?.disabled, null, { timeout: 5000 });
  await page.waitForTimeout(1500);
  if (!(await look.locator('input[aria-label="Stabilize"]').isVisible())) await look.locator("button, summary", { hasText: "Fix" }).first().click();
  const s = look.locator('input[aria-label="Stabilize"]').first();
  await s.scrollIntoViewIfNeeded();
  await s.focus();
  const t0 = Date.now();
  await page.keyboard.press("End");
  // The change is saved up to 2 s after the gesture; watch the readout through that and after.
  const seen = [];
  for (let k = 0; k < 50; k++) {
    const r = await s.evaluate((i) => ((i.closest("label") ?? i.parentElement).querySelector("[data-byai]") ? "AI " : "") + (i.nextElementSibling?.textContent ?? ""));
    if (!seen.length || seen.at(-1).r !== r) seen.push({ ms: Date.now() - t0, r });
    await page.waitForTimeout(50);
  }
  await page.close();
  assert(!seen.some((x) => x.r.startsWith("AI")), `the AI mark showed on a value set by hand: ${JSON.stringify(seen)}`);
  assert(seen.at(-1).r.trim() === "100%", `Stabilize reads ${seen.at(-1).r} after End`);
  return `the readout: ${seen.map((x) => `${x.r.trim()} at ${x.ms} ms`).join(", ")}`;
});

console.log(`errors: ${errors.length ? errors.join(" | ") : "none"}`);
await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
