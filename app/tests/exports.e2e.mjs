// Headless checks that an export is easy to find (0.9.2, the newcomer test's fix 7), on the preview's sample films.
// - Export video's note ("Exported to out/…") has a Play and a Show in folder button, and the note and both buttons
//   say the file's whole path when the pointer rests on them. Play plays that file in the preview window; Show in
//   folder asks Explorer to select that file. A timeline sent to another editor has Show in folder only.
//   The buttons go with the note.
// - The Library's details have one list of finished files, Exports: every video in the film's out and exports
//   folders by its real file name, with no separate "Cuts" list and no "No exports yet" beside a film that has one.
//   A row's play button plays that file (not the film), and its folder button shows that file.
// - Nothing in the note or the list is red, in either theme.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/exports.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs; RW_THEME light or dark (default light).
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
// How the real-app runs (tools/realtest/realtest070 and 080) wait for Export video and read its file.
import { EXPORT_ENDED, exportedVideo } from "../../tools/realtest/steps.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "exports");
const THEME = process.env.RW_THEME || "light";
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with tests/edit.e2e.mjs`);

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
async function open(view) {
  const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }).catch(() => {}));
  await page.addInitScript(
    ([theme, view]) => {
      localStorage.setItem("reelwright.window.v1", JSON.stringify(view === "library" ? { theme, view, mode: "manual", onboarded: true } : { theme, view, mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
    },
    [THEME, view],
  );
  await page.goto(URL0);
  await page.waitForSelector(view === "library" ? ".pgrid div.pc .nm" : ".edtl, .edempty", { timeout: 30000 });
  return { page, errors };
}
// The app turns `title` into its own tooltip (data-tip) and keeps the words in aria-label.
const tipOf = (loc) => loc.evaluate((el) => el.getAttribute("data-tip") ?? el.getAttribute("title") ?? el.getAttribute("aria-label") ?? "");
const revealed = (page) => page.evaluate(() => window.__rwPreview.revealed());
const mediaAsked = (page) => page.evaluate(() => window.__rwPreview.mediaAsked());
/** Red, as an alert would be: much more red than green and blue. */
const isRed = (rgb) => {
  const m = /(\d+)[, ]+(\d+)[, ]+(\d+)/.exec(rgb);
  if (!m) return false;
  const [r, g, b] = m.slice(1).map(Number);
  return r > 150 && r > g * 1.8 && r > b * 1.8;
};
const colours = (loc) => loc.evaluate((el) => [getComputedStyle(el).color, getComputedStyle(el).backgroundColor, getComputedStyle(el).boxShadow]);
/** The preview window's video: which file it says it plays, and whether it has a picture to play. */
async function playing(page) {
  const v = page.locator('[role="dialog"] video[data-preview-video]');
  await v.waitFor({ timeout: 5000 });
  // The whole path is under the picture, on one line (cut with … when long, whole in its tooltip).
  const path = page.locator('[role="dialog"] [data-preview-path]');
  const shown = await path.evaluate((el) => ({ text: el.textContent, tip: el.getAttribute("data-tip") ?? el.getAttribute("title") ?? el.getAttribute("aria-label") ?? "", lines: Math.round(el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight)) }));
  const file = await v.getAttribute("data-preview-video");
  assert(shown.text === file && shown.tip.includes(file) && shown.lines <= 1, `the window's path line: ${JSON.stringify(shown)} for ${file}`);
  return { file, src: await v.getAttribute("src"), title: (await page.locator('[role="dialog"] .dt').innerText()).trim() };
}

/* ------------------------------------------------------------ the Edit panel's note */

{
  const { page, errors } = await open("studio");
  const note = page.locator('[data-dock="edit"] .ednote');
  const film = await page.evaluate(() => window.__rwPreview.timelinePath());
  let rel = "";
  let whole = "";

  await check(`Export video's note has Play and Show in folder, with the whole path on each (${THEME})`, async () => {
    await page.locator(".edhb button", { hasText: "Export video" }).click();
    await page.locator(".dlg [data-export-form]").waitFor({ timeout: 3000 });
    await page.locator('.dlg [data-format="h264"]').click();
    await page.locator(".dlg [data-export-start]").click();
    // 0.9.1 said "Rendered to out/…": read either, so on it the checks below say what is missing.
    await page.waitForFunction(() => /(Exported|Rendered) to out\//.test(document.querySelector(".ednote .grow")?.textContent ?? ""), null, { timeout: 8000 });
    const text = (await note.locator(".grow").innerText()).trim();
    rel = /(?:Exported|Rendered) to (out\/\S+\.mp4)\./.exec(text)?.[1] ?? "";
    assert(rel, `the note doesn't name the file: "${text}"`);
    assert(/^[A-Za-z]:\\/.test(film), `the film's folder isn't a whole path: ${film}`);
    whole = `${film}\\${rel.replace(/\//g, "\\")}`;
    const play = note.locator('button[data-made="play"]');
    const show = note.locator('button[data-made="show"]');
    assert((await play.count()) === 1, "no Play button in the note");
    assert((await show.count()) === 1, "no Show in folder button in the note");
    assert((await play.innerText()).trim() === "Play" && (await show.innerText()).trim() === "Show in folder", `the buttons say "${await play.innerText()}" and "${await show.innerText()}"`);
    assert(/^Exported to /.test(text), `the note doesn't say Exported, the word Export video and the Library use: "${text}"`);
    for (const [what, loc] of [["the note", note.locator(".grow")], ["Play", play], ["Show in folder", show]]) {
      const tip = await tipOf(loc);
      assert(tip.includes(whole), `${what}'s tooltip doesn't hold the whole path ${whole}: "${tip}"`);
    }
    for (const [what, loc] of [["the note", note], ["Play", play], ["Show in folder", show]]) {
      const c = await colours(loc);
      assert(!c.some(isRed), `${what} is red: ${c.join(" | ")}`);
    }
    // Both buttons are whole inside the note and reachable.
    const nb = await note.boundingBox();
    for (const loc of [play, show]) {
      const b = await loc.boundingBox();
      assert(b && b.width > 20 && b.x >= nb.x && b.x + b.width <= nb.x + nb.width + 0.5 && b.y >= nb.y - 0.5 && b.y + b.height <= nb.y + nb.height + 0.5, `a button isn't inside the note: ${JSON.stringify(b)} in ${JSON.stringify(nb)}`);
    }
    await page.screenshot({ path: join(SHOTS, `note-${THEME}.png`) });
    return `${text} · ${whole}`;
  });

  // The real-app runs wait up to half an hour for this note and stop when it never matches: its
  // wording changed once (0.9.1 "Rendered to", 0.9.2 "Exported to") and they kept the old word.
  await check(`the real-app runs' wait reads this note, with its buttons, and names the same file (${THEME})`, async () => {
    // As they read it: the whole note's text, the buttons' words included.
    const said = await page.evaluate(() => document.querySelector(".ednote")?.textContent?.trim() ?? "");
    assert(new RegExp(EXPORT_ENDED, "i").test(said), `tools/realtest's wait (/${EXPORT_ENDED}/i) never matches the note "${said}": realtest070 and 080 would wait out their time and fail`);
    assert(exportedVideo(said) === rel, `tools/realtest reads "${exportedVideo(said)}" from the note "${said}", not ${rel}`);
    return `"${said}" gives ${exportedVideo(said)}`;
  });

  await check(`Show in folder asks Explorer to select the exported file (${THEME})`, async () => {
    const before = (await revealed(page)).length;
    await note.locator('button[data-made="show"]').click();
    await page.waitForFunction((n) => window.__rwPreview.revealed().length > n, before, { timeout: 3000 });
    const last = (await revealed(page)).at(-1);
    assert(last.path === film && last.relative === rel, `Explorer was asked for ${JSON.stringify(last)}, not ${film} + ${rel}`);
    return JSON.stringify(last);
  });

  await check(`Play plays the exported file in the preview window (${THEME})`, async () => {
    await note.locator('button[data-made="play"]').click();
    const p = await playing(page);
    assert(p.file === whole, `the window plays ${p.file}, not ${whole}`);
    assert(p.src && /preview-clip\.mp4/.test(p.src), `the video has no picture: ${p.src}`);
    assert(p.title.includes(rel.split("/").pop()), `the window's title doesn't name the file: "${p.title}"`);
    const asked = (await mediaAsked(page)).at(-1);
    assert(asked.path === film && asked.file === rel, `the player link was asked for ${JSON.stringify(asked)}`);
    await page.waitForFunction(() => (document.querySelector('[role="dialog"] video[data-preview-video]')?.readyState ?? 0) >= 1, null, { timeout: 5000 });
    await page.screenshot({ path: join(SHOTS, `play-${THEME}.png`) });
    await page.keyboard.press("Escape");
    await page.locator('[role="dialog"] video').waitFor({ state: "detached", timeout: 3000 });
    assert((await note.locator('button[data-made="play"]').count()) === 1, "the note's buttons went when the window closed");
    return p.title;
  });

  await check(`A timeline sent to another editor has Show in folder only, and the buttons go with the note (${THEME})`, async () => {
    await page.locator(".edhb button", { hasText: "Send to another editor" }).click();
    await page.locator(".pop >> text=OpenTimelineIO").first().click();
    await page.waitForFunction(() => /Exported to out\/\S+\.otio/.test(document.querySelector(".ednote .grow")?.textContent ?? ""), null, { timeout: 5000 });
    assert((await note.locator('button[data-made="play"]').count()) === 0, "a timeline file has a Play button");
    const show = note.locator('button[data-made="show"]');
    assert((await show.count()) === 1, "no Show in folder for the timeline file");
    const otio = /Exported to (out\/\S+\.otio)/.exec(await note.locator(".grow").innerText())[1];
    await show.click();
    await page.waitForFunction((r) => window.__rwPreview.revealed().at(-1)?.relative === r, otio, { timeout: 3000 });
    await note.locator("button.edx").click();
    await page.waitForFunction(() => !document.querySelector(".ednote"), null, { timeout: 3000 });
    assert((await page.locator('button[data-made]').count()) === 0, "buttons stayed after the note went");
    return otio;
  });

  await check(`no page errors in the Edit panel (${THEME})`, async () => assert(!errors.length, errors.join("\n")));
  await page.close();
}

/* ------------------------------------------------------------ the Library's Exports */

{
  const { page, errors } = await open("library");
  const dp = page.locator(".dp");
  const pick = async (name) => {
    await page.locator(".pgrid div.pc", { has: page.locator(".nm", { hasText: name }) }).first().click();
    await page.waitForFunction((n) => document.querySelector(".dp")?.textContent?.includes(n) && !!document.querySelector(".dp .sec"), name, { timeout: 5000 });
    // The film's details load after the selection.
    await page.waitForFunction(() => /Size on disk\s*\d/.test(document.querySelector(".dp")?.textContent ?? ""), null, { timeout: 5000 });
  };
  const heads = () => dp.locator(".sec").evaluateAll((els) => els.map((e) => (e.childNodes[0]?.textContent ?? "").trim()));
  const rows = () => dp.locator(".dr[data-export]");

  await check(`the Library lists a film's finished files under one word, Exports (${THEME})`, async () => {
    await pick("Shelf Reset Basics");
    const h = await heads();
    assert(h.includes("Exports"), `no Exports list: ${h}`);
    assert(!h.includes("Cuts"), `a separate Cuts list is still there: ${h}`);
    const names = await rows().locator(".ell").allInnerTexts();
    const want = ["Review cut v3.mp4", "Review cut v2.mp4", "Draft.mp4", "16:9 · 1080p.mp4"];
    for (const w of want) assert(names.includes(w), `${w} isn't in Exports: ${names}`);
    assert(!/No exports yet/.test(await dp.innerText()), "it says No exports yet beside the film's files");
    assert(names[0] === "Review cut v3.mp4", `the newest isn't first: ${names}`);
    for (const r of await rows().all()) {
      const c = await colours(r);
      assert(!c.some(isRed), `a row is red: ${c.join(" | ")}`);
    }
    await page.screenshot({ path: join(SHOTS, `library-${THEME}.png`) });
    return names.join(", ");
  });

  await check(`a film whose only finished file is in out has it under Exports, not "No exports yet" (${THEME})`, async () => {
    const all = await page.locator(".pgrid div.pc .nm").allInnerTexts();
    const other = all.find((n) => n.trim() && !/Shelf Reset Basics/.test(n));
    assert(other, "no second film in the sample Library");
    await pick(other.trim());
    const names = await rows().locator(".ell").allInnerTexts();
    assert(names.includes("Draft.mp4"), `${other}: Draft.mp4 isn't in Exports: ${names}`);
    assert(!/No exports yet/.test(await dp.innerText()), `${other}: it says No exports yet beside the film's file`);
    assert(!(await heads()).includes("Cuts"), "a separate Cuts list is still there");
    return `${other.trim()}: ${names.join(", ")}`;
  });

  await check(`a row's play button plays that file, not the film, and its tooltip is the whole path (${THEME})`, async () => {
    await pick("Shelf Reset Basics");
    const row = rows().filter({ hasText: "Review cut v2.mp4" });
    const whole = await row.locator(".ell").evaluate((el) => el.getAttribute("data-tip") ?? el.getAttribute("title") ?? "");
    assert(/^[A-Za-z]:\\.*\\Shelf Reset Basics\\out\\Review cut v2\.mp4$/.test(whole), `the row's tooltip isn't the whole path: "${whole}"`);
    const play = row.locator("button[data-export-play]");
    assert((await tipOf(play)).includes(whole), `the play button's tooltip doesn't hold the path: "${await tipOf(play)}"`);
    await play.click();
    const p = await playing(page);
    assert(p.file === whole, `the window plays ${p.file}, not ${whole}`);
    assert(p.src && /preview-clip\.mp4/.test(p.src), `the video has no picture: ${p.src}`);
    const asked = (await mediaAsked(page)).at(-1);
    assert(asked.file === "out/Review cut v2.mp4" && whole.startsWith(asked.path), `the player link was asked for ${JSON.stringify(asked)}`);
    // Still in the Library: the film was not opened in its place.
    assert((await page.locator(".pgrid div.pc").count()) > 0, "the Library went away");
    await page.screenshot({ path: join(SHOTS, `library-play-${THEME}.png`) });
    await page.keyboard.press("Escape");
    await page.locator('[role="dialog"] video').waitFor({ state: "detached", timeout: 3000 });
    return whole;
  });

  await check(`a row's folder button shows that file in its folder (${THEME})`, async () => {
    const row = rows().filter({ hasText: "16:9 · 1080p.mp4" });
    const show = row.locator("button[data-export-show]");
    assert(/Show .*\\exports\\16:9 · 1080p\.mp4 in its folder/.test(await tipOf(show)), `the folder button's tooltip: "${await tipOf(show)}"`);
    const before = (await revealed(page)).length;
    await show.click();
    await page.waitForFunction((n) => window.__rwPreview.revealed().length > n, before, { timeout: 3000 });
    const last = (await revealed(page)).at(-1);
    assert(last.relative === "exports/16:9 · 1080p.mp4" && /Shelf Reset Basics$/.test(last.path), `Explorer was asked for ${JSON.stringify(last)}`);
    return JSON.stringify(last);
  });

  await check(`no page errors in the Library (${THEME})`, async () => assert(!errors.length, errors.join("\n")));
  await page.close();
}

await browser.close();
console.log(`\n${failed ? `${failed} FAILED` : "all passed"} (${THEME})`);
process.exit(failed ? 1 : 0);
