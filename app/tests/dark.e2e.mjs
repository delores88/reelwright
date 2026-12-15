// The dark (charcoal) theme, the first thing every new user sees, checked on the 0.7.0 and 0.8.0
// surfaces at 1600x1000 and 1280x800 through the browser preview: the Edit dock (tracks, ruler,
// clips, the inspector, the track rename box, its menus), the Transcript dock, Look (wheels,
// curves, LUT, Fix), the Scopes dock (0.9.0), the Audio mixer (Voice, Stems), the panels waiting on the edit's
// clip with their two choices and Layers on a clip in the edit (0.9.2), the view switcher and Back to the
// film. In each, every element on screen is measured in the page:
//   - in dark, no light background (a hard-coded light colour shows as a pale patch);
//   - text at 4.5:1 or more against what is really behind it (its own background and its
//     ancestors', composited, with the element's opacity), disabled controls excepted;
//   - no red (text, fill or border) and no yellow card.
// The picture and the things that show colour itself are left out: the player, the scopes, the
// colour wheels and curves, clip poster frames and waveforms (images, canvases, SVG drawings and
// anything painted with a background image). Screenshots of every scene go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/dark.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL (default http://localhost:1479/), RW_SHOTS (default
// tests/out), RW_BROWSER (default msedge), RW_THEME (default dark; "light" runs the same scenes
// in the light theme, with every check but the light-background one).
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const THEME = process.env.RW_THEME ?? "dark";
const DARK = THEME === "dark";
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with the tests`);

let failed = 0;
const results = [];
async function check(name, fn) {
  try {
    const note = await fn();
    results.push({ name, ok: true });
    console.log(`PASS ${name}${note ? ` — ${note}` : ""}`);
  } catch (e) {
    failed++;
    results.push({ name, ok: false });
    console.log(`FAIL ${name} — ${String(e?.message ?? e)}`);
  }
}
function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

async function open({ width, height, query = "", docks, mode = "manual" }) {
  const page = await browser.newPage({ viewport: { width, height } });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.addInitScript(
    ([theme, docks, mode]) =>
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode, onboarded: true, rowHeight: 300, open: { auto: ["director", ...docks], manual: ["director", ...docks] } })),
    [THEME, docks, mode],
  );
  await page.goto(URL0 + query);
  await page.waitForSelector("[data-menu]", { timeout: 30000 });
  assert((await page.evaluate(() => document.documentElement.classList.contains("dark"))) === DARK, `the page did not open in the ${THEME} theme`);
  return { page, errors };
}

/**
 * Measures every element on screen inside `roots` (selectors) and returns what is off. Runs in
 * the page; `dark` says which rules apply.
 */
function measure([roots, dark]) {
  const SKIP = "video, img, canvas, svg, picture, .stage, .sc-plot, [data-group=wheels] .pp-wheels, [data-group=curves] .pp-curve";
  const parse = (s) => {
    let m = s.match(/rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/);
    if (m) return { r: +m[1], g: +m[2], b: +m[3], a: m[4] === undefined ? 1 : +m[4] };
    m = s.match(/color\(srgb ([\d.]+) ([\d.]+) ([\d.]+)(?: \/ ([\d.]+))?\)/);
    if (m) return { r: m[1] * 255, g: m[2] * 255, b: m[3] * 255, a: m[4] === undefined ? 1 : +m[4] };
    return { r: 0, g: 0, b: 0, a: 0 };
  };
  const over = (top, bottom) => ({ r: top.r * top.a + bottom.r * (1 - top.a), g: top.g * top.a + bottom.g * (1 - top.a), b: top.b * top.a + bottom.b * (1 - top.a), a: 1 });
  const lin = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  const lum = (c) => 0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b);
  const ratio = (a, b) => {
    const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
    return (x + 0.05) / (y + 0.05);
  };
  const hsl = (c) => {
    const [r, g, b] = [c.r / 255, c.g / 255, c.b / 255];
    const [mx, mn] = [Math.max(r, g, b), Math.min(r, g, b)];
    const l = (mx + mn) / 2;
    if (mx === mn) return { h: 0, s: 0, l };
    const d = mx - mn;
    const s = l > 0.5 ? d / (2 - mx - mn) : d / (mx + mn);
    const h = mx === r ? ((g - b) / d + (g < b ? 6 : 0)) * 60 : mx === g ? ((b - r) / d + 2) * 60 : ((r - g) / d + 4) * 60;
    return { h, s, l };
  };
  const isRed = (c) => {
    if (c.a < 0.3) return false;
    const { h, s, l } = hsl(c);
    return (h >= 345 || h <= 12) && s >= 0.45 && l >= 0.25 && l <= 0.75;
  };
  const isYellow = (c) => {
    if (c.a < 0.25) return false;
    const { h, s, l } = hsl(c);
    return h >= 40 && h <= 65 && s >= 0.45 && l >= 0.3;
  };
  const hex = (c) => "#" + [c.r, c.g, c.b].map((v) => Math.round(v).toString(16).padStart(2, "0")).join("") + (c.a < 1 ? `/${c.a.toFixed(2)}` : "");
  const windowBg = parse(getComputedStyle(document.body).backgroundColor).a > 0.99 ? parse(getComputedStyle(document.body).backgroundColor) : dark ? { r: 0x16, g: 0x17, b: 0x1a, a: 1 } : { r: 0xe7, g: 0xea, b: 0xf0, a: 1 };
  /** What is behind an element's content: its background and its ancestors', composited; image says a background image is in the way.
   *  An ancestor that lets things spill out of it counts only where its box covers the middle of the element: a ruler tick is a
   *  1 px line, and its label sits beside it, not on it. One that scrolls or clips always counts: what is scrolled out of view
   *  shows on it once scrolled back, inside its box, so the ancestors above it are asked about the nearest point of that box
   *  (a word scrolled below a short Transcript dock's text shows on the dock once scrolled back, not on the window). */
  const behind = (el, box = el.getBoundingClientRect()) => {
    const layers = [];
    let image = false;
    let [x, y] = [box.left + box.width / 2, box.top + box.height / 2];
    for (let e = el; e; e = e.parentElement) {
      const cs = getComputedStyle(e);
      const b = e.getBoundingClientRect();
      const spills = cs.overflowX === "visible" && cs.overflowY === "visible";
      if (spills && e !== document.body && e !== document.documentElement && (x < b.left || x > b.right || y < b.top || y > b.bottom)) continue;
      if (!spills) [x, y] = [Math.min(Math.max(x, b.left), b.right), Math.min(Math.max(y, b.top), b.bottom)];
      if (cs.backgroundImage !== "none") image = true;
      const bg = parse(cs.backgroundColor);
      if (bg.a > 0) layers.push(bg);
      if (bg.a >= 0.999) break;
    }
    let c = layers.length && layers[layers.length - 1].a >= 0.999 ? layers.pop() : windowBg;
    for (let i = layers.length - 1; i >= 0; i--) c = over(layers[i], c);
    return { c, image };
  };
  const opacityOf = (el) => {
    let o = 1;
    for (let e = el; e; e = e.parentElement) o *= +getComputedStyle(e).opacity;
    return o;
  };
  const name = (el) => {
    const bits = [];
    for (let e = el, i = 0; e && i < 3 && !e.hasAttribute?.("data-dock"); e = e.parentElement, i++) {
      const data = [...e.attributes].find((a) => a.name.startsWith("data-") && a.name !== "data-tip");
      bits.unshift(e.tagName.toLowerCase() + (e.classList[0] ? `.${e.classList[0]}` : "") + (data ? `[${data.name}${data.value && data.value.length < 24 ? `="${data.value}"` : ""}]` : ""));
    }
    return bits.join(" > ");
  };
  const textOf = (el) => {
    if (el instanceof HTMLInputElement) return ["text", "search", "number", ""].includes(el.type) ? el.value : "";
    if (el instanceof HTMLTextAreaElement) return el.value;
    if (el instanceof HTMLSelectElement) return el.selectedOptions[0]?.textContent ?? "";
    return [...el.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent).join("").trim();
  };
  const out = [];
  const seen = new Set();
  for (const sel of roots) {
    for (const root of document.querySelectorAll(sel)) {
      for (const el of [root, ...root.querySelectorAll("*")]) {
        if (seen.has(el) || el.closest(SKIP)) continue;
        seen.add(el);
        const r = el.getBoundingClientRect();
        const cs = getComputedStyle(el);
        if (r.width < 1 || r.height < 1 || cs.visibility === "hidden" || cs.display === "none") continue;
        const o = opacityOf(el);
        if (o < 0.05) continue;
        const own = parse(cs.backgroundColor);
        const where = name(el);
        const text = textOf(el);
        const say = text ? ` "${text.slice(0, 32)}"` : "";
        if (own.a > 0 && cs.backgroundImage === "none") {
          const shown = over({ ...own, a: own.a * o }, behind(el.parentElement ?? el, r).c);
          // A surface, not a line or a pin: the playhead and the marker flags are meant to be light on the dark.
          if (dark && lum(shown) > 0.3 && r.width >= 20 && r.height >= 14) out.push(`light background ${hex(own)} on ${where}${say}`);
          if (isRed(own)) out.push(`red fill ${hex(own)} on ${where}${say}`);
          if (isYellow(own) && r.width >= 40 && r.height >= 16) out.push(`yellow card ${hex(own)} on ${where}${say}`);
        }
        for (const side of ["Top", "Right", "Bottom", "Left"]) {
          if (parseFloat(cs[`border${side}Width`]) > 0 && isRed(parse(cs[`border${side}Color`]))) {
            out.push(`red border ${hex(parse(cs[`border${side}Color`]))} on ${where}${say}`);
            break;
          }
        }
        if (!text) continue;
        const fg = parse(cs.color);
        if (isRed(fg)) out.push(`red text ${hex(fg)} on ${where}${say}`);
        // Inactive controls and their labels are exempt from the contrast rule (WCAG 1.4.3).
        const disabled = el.closest(":disabled, [aria-disabled=true], fieldset:disabled, label:has(:disabled)");
        const { c: bg, image } = behind(el);
        if (disabled || image) continue;
        const seenFg = over({ ...fg, a: fg.a * o }, bg);
        const k = ratio(seenFg, bg);
        if (k < 4.5) out.push(`text at ${k.toFixed(2)}:1 (${hex(seenFg)} on ${hex(bg)}) on ${where}${say}`);
      }
    }
  }
  return out;
}

async function audit(page, what, roots, shot) {
  for (const sel of roots) assert((await page.locator(sel).count()) > 0, `${what}: ${sel} is not on screen`);
  await page.waitForTimeout(150);
  if (shot) await page.screenshot({ path: join(SHOTS, `${THEME}-${shot}.png`) });
  const off = await page.evaluate(measure, [roots, DARK]);
  assert(!off.length, `${what}: ${off.length} thing(s) off:\n    ${[...new Set(off)].slice(0, 40).join("\n    ")}${off.length > 40 ? "\n    …" : ""}`);
  return `${what}: nothing off`;
}
/** Clicks an item on the edit; alone (Alt) picks it without its linked sound. */
async function clickClip(page, id, alone = false) {
  // As a person would: the clip brought into view first. With the stage's 160 px floor the Edit band can be at its
  // least height (one whole track), and the clip may sit below it in the tracks or in the docks under the player.
  const clip = page.locator(`[data-item="${id}"]`).first();
  await clip.scrollIntoViewIfNeeded();
  const b = await clip.boundingBox();
  assert(b, `${id} is not on screen`);
  if (alone) await page.keyboard.down("Alt");
  await page.mouse.click(b.x + b.width / 2, b.y + b.height - 6);
  if (alone) await page.keyboard.up("Alt");
}
async function openGroup(page, id) {
  const d = page.locator(`[data-group="${id}"]`).first();
  await d.waitFor({ timeout: 10000 });
  if (!(await d.evaluate((el) => el.open))) await d.locator("> summary").click();
}

for (const [width, height] of [
  [1600, 1000],
  [1280, 800],
]) {
  const at = `${width}x${height}`;

  await check(`${THEME} ${at}: the Edit dock (tracks, ruler, clips, inspector, rename, menus)`, async () => {
    const { page, errors } = await open({ width, height, docks: ["edit"] });
    await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
    const notes = [];
    const dock = ['[data-dock="edit"]'];
    notes.push(await audit(page, "tracks and clips", dock, `${at}-edit`));
    // The inspector shows the picked item, not "Select a clip…".
    const picked = () => page.waitForFunction(() => document.querySelector('[data-dock="edit"] .edins') && !document.querySelector('[data-dock="edit"] .edins > span.faint'), null, { timeout: 5000 });
    await clickClip(page, "clip-1", true);
    await picked();
    await page.waitForSelector('[data-dock="edit"] .edins .edsrc', { timeout: 5000 });
    notes.push(await audit(page, "a clip's inspector", dock, `${at}-edit-clip`));
    await clickClip(page, "title-1");
    await picked();
    notes.push(await audit(page, "a title's inspector", dock, `${at}-edit-title`));
    // Double-clicking a track's name opens the rename box over the dock.
    await page.locator(".edhead b", { hasText: /^V1$/ }).first().dblclick();
    await page.waitForSelector('.edname input[aria-label="New name for V1"]', { timeout: 5000 });
    notes.push(await audit(page, "the track rename box", [...dock, ".edname"], `${at}-edit-rename`));
    await page.keyboard.press("Escape");
    await page.waitForSelector(".edname", { state: "detached", timeout: 5000 });
    // Every header button and the close button sit inside the dock, not under the panel beside it.
    const spill = await page.evaluate(() => {
      const d = document.querySelector('[data-dock="edit"]').getBoundingClientRect();
      return [...document.querySelectorAll('[data-dock="edit"] .dh button')].filter((b) => b.getBoundingClientRect().right > d.right + 0.5).map((b) => b.textContent.trim() || b.getAttribute("aria-label") || b.title);
    });
    assert(!spill.length, `the Edit dock's header runs past the dock: ${spill.join(", ")} hidden`);
    // 0.9.0: Render became Export video (a sheet), Export became Send to another editor.
    // In a band under about 760 px (1280 px wide), New and Send fold into More: open them from there.
    for (const m of ["New", "Export video", "Send to another editor"]) {
      const sheet = m === "Export video";
      const btn = page.locator(".edhb button", { hasText: m }).first();
      if (await btn.isVisible()) await btn.click();
      else {
        await page.locator(".edhb .edmore").click();
        await page.locator(".pop [role=menuitem]", { hasText: m === "New" ? "New edit" : m }).first().click();
      }
      await page.waitForSelector(sheet ? ".dlg" : ".pop", { timeout: 5000 });
      notes.push(await audit(page, sheet ? "the Export video sheet" : `the ${m} menu`, [sheet ? ".dlg" : ".pop"], sheet ? `${at}-edit-export` : null));
      await page.keyboard.press("Escape");
      await page.waitForTimeout(100);
    }
    await page.close();
    assert(!errors.length, errors.join(" | "));
    return notes.length + " surfaces";
  });

  await check(`${THEME} ${at}: the Transcript dock, words selected`, async () => {
    const { page, errors } = await open({ width, height, query: "?edit=talk", docks: ["edit", "transcript"] });
    await page.waitForSelector('[data-item="c1"]', { timeout: 30000 });
    await page.locator(".edtl").focus();
    await page.keyboard.press("Home");
    await page.waitForSelector("[data-transcript] .tw", { timeout: 20000 });
    const dock = ['[data-dock="transcript"]'];
    await audit(page, "the transcript", dock, `${at}-transcript`);
    const words = page.locator("[data-transcript] .tw");
    await words.nth(1).click();
    await words.nth(4).click({ modifiers: ["Shift"] });
    await audit(page, "the transcript with words selected", dock, `${at}-transcript-selected`);
    await page.close();
    assert(!errors.length, errors.join(" | "));
  });

  await check(`${THEME} ${at}: Look (wheels, curves, LUT, Fix), the Scopes dock and the Audio mixer (Voice, Stems)`, async () => {
    const { page, errors } = await open({ width, height, query: "?clip=1&chats=1", docks: ["edit", "look", "scopes", "mixer"] });
    await page.waitForSelector('[data-dock="look"] [data-pro-look]', { timeout: 30000 });
    // 0.9.2: the film has an edit, so with one of its files in the player the panels wait on the edit's
    // clip. Their notice is audited below (its own scene); here the file's own tools are, as before.
    await page.locator("[data-file-only]").first().click({ timeout: 15000 });
    await page.waitForSelector('[data-edit-away="file"]', { timeout: 10000 });
    for (const g of ["wheels", "curves", "lut", "fix"]) await openGroup(page, g);
    await page.waitForFunction(() => document.querySelector('[data-dock="scopes"] img[data-scope-picture]')?.naturalWidth > 0, null, { timeout: 30000 });
    // "Use the graphics card" sits in Look's save bar (H.264 is the default format).
    await page.locator('[data-dock="look"] label.pp-check', { hasText: "Use the graphics card" }).waitFor({ timeout: 10000 });
    await openGroup(page, "voice");
    await page.waitForSelector('[data-dock="mixer"] [data-stems]', { timeout: 10000 });
    const docks = ['[data-dock="look"]', '[data-dock="scopes"]', '[data-dock="mixer"]'];
    await audit(page, "Look, the scopes and the mixer on a film clip", docks, `${at}-look-mixer`);
    // The docks scroll: a picture of each group, for checking by eye.
    for (const g of ["wheels", "curves", "lut", "fix", "voice"]) await page.locator(`[data-group="${g}"]`).first().screenshot({ path: join(SHOTS, `${THEME}-${at}-group-${g}.png`) });
    await page.locator('[data-dock="scopes"]').screenshot({ path: join(SHOTS, `${THEME}-${at}-scopes.png`) });
    await page.locator('[data-dock="mixer"] [data-stems]').screenshot({ path: join(SHOTS, `${THEME}-${at}-group-stems.png`) });
    await page.locator('[data-dock="look"] .fbar').first().screenshot({ path: join(SHOTS, `${THEME}-${at}-look-save.png`) });
    // A timeline clip: Preview, then pick a clip on the edit (the docks say which clip they change).
    await page.locator(".edhb button", { hasText: "Preview" }).first().click();
    await page.waitForFunction(() => ![...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: 15000 });
    await page.waitForSelector('[data-edit-target="pic"]', { timeout: 10000 });
    await clickClip(page, "clip-1");
    await page.waitForSelector('[data-edit-target="pic"] b', { timeout: 10000 });
    await audit(page, "Look, the scopes and the mixer on a timeline clip", docks, `${at}-look-mixer-edit`);
    await page.close();
    assert(!errors.length, errors.join(" | "));
  });

  // 0.9.2: a film made by its chats that has an edit, with one of its files in the player. Look, the
  // Audio mixer and Layers wait on the edit's clip and ask which to change; then Layers on that clip.
  await check(`${THEME} ${at}: the panels waiting on the edit's clip (the two choices), and Layers on a clip in the edit`, async () => {
    const { page, errors } = await open({ width, height, query: "?clip=1&chats=1&aiclips=off", docks: ["edit", "contents", "mixer", "look"] });
    const docks = ['[data-dock="contents"]', '[data-dock="mixer"]', '[data-dock="look"]'];
    await page.waitForSelector("[data-apply-edit]", { timeout: 30000 });
    for (const d of docks) await page.waitForSelector(`${d} [data-edit-away="edit"]`, { timeout: 10000 });
    await page.waitForSelector("[data-edit-away-see]", { timeout: 10000 });
    // The two choices are buttons, one over the other, and shown once.
    const boxes = await page.evaluate(() => [...document.querySelectorAll("[data-apply-edit], [data-file-only]")].map((b) => b.getBoundingClientRect().toJSON()));
    assert(boxes.length === 2, `${boxes.length} choice buttons on screen, not 2`);
    assert(boxes[0].bottom <= boxes[1].top + 0.5 || boxes[1].bottom <= boxes[0].top + 0.5, `the two choices overlap: ${JSON.stringify(boxes)}`);
    await audit(page, "the panels waiting on the edit's clip", docks, `${at}-edit-away`);
    await page.locator("[data-edit-away]").first().screenshot({ path: join(SHOTS, `${THEME}-${at}-edit-away-notice.png`) });
    // The file alone: the notice says so, with the way back to the film's edit.
    await page.locator("[data-file-only]").click();
    await page.waitForSelector('[data-edit-away="file"] [data-apply-edit]', { timeout: 10000 });
    await audit(page, "the panels changing only the file", docks, `${at}-edit-away-file`);
    // The clip in the film: the edit goes to the player, and Layers lists the titles over the clip.
    await page.locator("[data-apply-edit]").click();
    await page.waitForFunction(() => !document.querySelector("[data-edit-away]") && !!document.querySelector('[data-dock="contents"] [data-edit-layer-add]:not(:disabled)'), null, { timeout: 15000 });
    await page.waitForFunction(() => ![...document.querySelectorAll(".edhb button")].some((b) => /Rendering/.test(b.textContent ?? "")), null, { timeout: 15000 });
    await page.waitForFunction(() => !document.querySelector('[data-dock="contents"] fieldset.pp-fs')?.disabled, null, { timeout: 10000 });
    await page.locator('[data-dock="contents"] [data-edit-layer-add]').click();
    await page.waitForSelector(".pop", { timeout: 5000 });
    await audit(page, "the Layers panel's Add menu on a clip in the edit", [".pop"], `${at}-edit-layers-menu`);
    await page.locator("text=A name and role").first().click();
    await page.waitForSelector('[data-dock="contents"] [data-edit-layer]', { timeout: 10000 });
    await audit(page, "Layers, the mixer and Look on a clip in the edit", docks, `${at}-edit-layers`);
    await page.close();
    assert(!errors.length, errors.join(" | "));
  });

  await check(`${THEME} ${at}: the view switcher and Back to the film`, async () => {
    const { page, errors } = await open({ width, height, docks: ["edit"] });
    await page.waitForSelector(".vsw", { timeout: 30000 });
    await audit(page, "the switcher on Edit", [".vsw"], null);
    await page.locator('.vsw button[data-view]:not([data-view="studio"])').first().click();
    await page.waitForSelector("[data-back]", { timeout: 10000 });
    await audit(page, "the switcher and Back to the film", [".vsw", "[data-back]"], `${at}-switcher-back`);
    await page.close();
    assert(!errors.length, errors.join(" | "));
  });
}

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed`);
process.exit(failed ? 1 : 0);
