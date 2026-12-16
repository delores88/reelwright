// Headless checks of Make a Short from this (0.9.2), on the preview's sample Library.
// A Short is cut by hand, without the chat: the dialog offers 9:16, 4:5 and 1:1, ONE crop frame for the whole Short
// (dragged over a still, or Left / Centre / Right), and the part of the film in seconds. Checked here:
// - the three shapes, the frame's size for each (the largest window of the shape inside the picture) and its place
//   for Left, Centre and Right;
// - a drag puts the frame's centre under the pointer and keeps it inside the picture; the arrow keys nudge it;
// - a part that ends before it starts is explained in plain words, not in red, and nothing is made;
// - every new control has a tooltip, and the dialog reads in this theme (run once with RW_THEME=dark, once light);
// - with the film open and clips selected in the timeline, the part starts from them; another film starts whole;
// - a film that isn't open goes by its EDIT's length and shape (not the Library's narration length, not 16:9): a
//   start past the edit's end is refused with the edit's length, and a Short made from a 4:5 Short draws a 4:5 still;
// - a film with no edit (?edit=none) is offered no frame and no part, and both the dialog and the notice say the
//   copy's chat makes the Short;
// - Make the Short asks the host for the shape, the window and the part (studio.duplicate's `cut`), and the Short
//   shows as its own film in the same project;
// - the cut the dialog sent, run through ffmpeg with the filter the renderer writes for a clip's crop window
//   (crates/rw-studio/src/timeline/render.rs, pinned by timeline::tests::a_crop_window_is_cut_before_the_scale and
//   a_short_is_one_part_of_the_edit_through_one_window), exports a 1080x1350 file showing the chosen window of a
//   test pattern and only the chosen part. The preview has no renderer, so ffmpeg is run here with that filter; the
//   app's own export of a Short is checked on a real render by timeline::tests::real::real_short_exports_its_shape_and_the_chosen_window.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/short.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, RW_THEME as in tests/library.e2e.mjs;
// RW_FFMPEG (an ffmpeg.exe with ffprobe.exe beside it; default: ffmpeg on the PATH).
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out", "short");
const THEME = process.env.RW_THEME ?? "dark";
const FFMPEG = process.env.RW_FFMPEG ?? "ffmpeg";
const FFPROBE = process.env.RW_FFMPEG ? join(dirname(process.env.RW_FFMPEG), "ffprobe.exe") : "ffprobe";
mkdirSync(SHOTS, { recursive: true });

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
const near = (a, b, by = 0.01) => Math.abs(a - b) <= by;

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const page = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.addInitScript((theme) => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "library", mode: "manual", onboarded: true }));
}, process.env.RW_THEME ?? null);
await page.goto(URL0);
await page.waitForSelector(".pgrid div.pc .nm", { timeout: 30000 });

/* ------------------------------------------------------------ helpers */

const cards = page.locator(".pgrid div.pc");
const names = () => page.locator(".pgrid div.pc .nm").allInnerTexts();
const dialog = page.locator('[role="dialog"][aria-label="Make a Short from this"]');
const still = dialog.locator("[data-short-still]");
const frame = dialog.locator("[data-short-window]");
const shape = (id) => dialog.locator(`[data-short-shape="${id}"]`);
const place = (id) => dialog.locator(`[data-short-place="${id}"]`);
const asked = () => page.evaluate(() => window.__rwPreview.shorts());
const notice = () => page.locator("footer.sb .notice").first().innerText({ timeout: 2000 }).catch(() => "");
/** The frame inside the still, as fractions of the still: left, top, width, height. */
async function win() {
  const [s, f] = [await still.boundingBox(), await frame.boundingBox()];
  return { x: (f.x - s.x) / s.width, y: (f.y - s.y) / s.height, w: f.width / s.width, h: f.height / s.height };
}
/** Right-clicks the last film in the grid and picks Make a Short from this; returns the film's name. */
async function openShort() {
  await page.locator(".pgrid").click({ position: { x: 2, y: 2 } });
  const all = await names();
  await cards.nth(all.length - 1).click({ button: "right" });
  await page.getByText("Make a Short from this", { exact: true }).first().click();
  return all.at(-1);
}
const rgb = (c) => (c.match(/[\d.]+/g) ?? []).slice(0, 3).map(Number);
const lum = (c) => {
  const [r, g, b] = rgb(c).map((v) => (v / 255 <= 0.03928 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a, b) => (Math.max(lum(a), lum(b)) + 0.05) / (Math.min(lum(a), lum(b)) + 0.05);
const isRed = (c) => {
  const [r, g, b] = rgb(c);
  return r > 140 && r > g * 1.6 && r > b * 1.6;
};

/* ------------------------------------------------------------ checks */

let source = "";
await check("Make a Short opens its own dialog: 9:16, 4:5 and 1:1, one frame over a still, the part of the film", async () => {
  source = await openShort();
  await dialog.waitFor({ timeout: 5000 });
  for (const id of ["9:16", "4:5", "1:1"]) assert((await shape(id).count()) === 1, `no ${id}`);
  assert((await shape("4:5").getAttribute("aria-checked")) === "true", "4:5 is the shape to start from");
  assert((await frame.count()) === 1 && (await still.count()) === 1, "no frame over a still");
  assert((await dialog.locator('input[aria-label="Name"]').inputValue()) === `${source} Short`, "the name");
  assert((await dialog.locator("[data-short-from]").inputValue()) === "0", "starts at 0");
  const text = await dialog.innerText();
  assert(/One frame for the whole Short/.test(text), text);
  return source;
});

await check("the frame is the largest window of the shape, and Left, Centre and Right place it", async () => {
  // The sample film isn't open, so its picture is 16:9: 4:5 keeps 45% of its width, 9:16 31.64%, 1:1 56.25%.
  const widths = { "4:5": 0.45, "9:16": 0.3164, "1:1": 0.5625 };
  const seen = [];
  for (const [id, w] of Object.entries(widths)) {
    await shape(id).click();
    await place("left").click();
    let at = await win();
    assert(near(at.w, w) && near(at.h, 1) && near(at.x, 0) && near(at.y, 0), `${id} Left: ${JSON.stringify(at)}`);
    await place("centre").click();
    at = await win();
    assert(near(at.x, (1 - w) / 2) && near(at.w, w), `${id} Centre: ${JSON.stringify(at)}`);
    await place("right").click();
    at = await win();
    assert(near(at.x + at.w, 1) && near(at.w, w), `${id} Right: ${JSON.stringify(at)}`);
    assert((await place("right").getAttribute("class"))?.includes("on"), "Right isn't shown as chosen");
    seen.push(`${id} ${Math.round(at.w * 1000) / 10}%`);
  }
  await shape("4:5").click();
  return seen.join(", ");
});

await check("dragging puts the frame's centre under the pointer, kept inside the picture; arrow keys nudge it", async () => {
  const s = await still.boundingBox();
  const y = s.y + s.height / 2;
  await page.mouse.move(s.x + s.width * 0.9, y);
  await page.mouse.down();
  await page.mouse.move(s.x + s.width * 0.4, y, { steps: 6 });
  await page.mouse.up();
  let at = await win();
  assert(near(at.x + at.w / 2, 0.4, 0.015), `centre at 40%: ${JSON.stringify(at)}`);
  for (const p of ["left", "centre", "right"]) assert(!(await place(p).getAttribute("class"))?.includes("on"), `${p} shown as chosen after a drag`);
  // Past the left edge: the frame stops at the picture's edge.
  await page.mouse.move(s.x + s.width * 0.4, y);
  await page.mouse.down();
  await page.mouse.move(s.x - 80, y, { steps: 4 });
  await page.mouse.up();
  at = await win();
  assert(near(at.x, 0) && near(at.w, 0.45), `kept inside: ${JSON.stringify(at)}`);
  assert((await place("left").getAttribute("class"))?.includes("on"), "at the left edge is Left");
  await frame.focus();
  await page.keyboard.press("ArrowRight");
  at = await win();
  assert(at.x > 0.005 && at.x < 0.03, `one nudge right: ${JSON.stringify(at)}`);
  await page.screenshot({ path: join(SHOTS, `short-dialog-${THEME}.png`) });
});

await check("every new control has a tooltip", async () => {
  // The app shows a `title` as its own tooltip: it becomes `data-tip` as the element reaches the page (shell/native.ts).
  const tips = await dialog.evaluate((d) =>
    [...d.querySelectorAll("[data-short-shape], [data-short-place], [data-short-window], [data-short-make], .shsec")].map((el) => [el.getAttribute("data-short-shape") ?? el.getAttribute("data-short-place") ?? el.className, (el.getAttribute("data-tip") ?? el.getAttribute("title") ?? "").trim()]),
  );
  assert(tips.length === 10, `${tips.length} controls`);
  for (const [what, tip] of tips) assert(tip.length > 12, `${what} has no tooltip`);
  assert(new Set(tips.map((t) => t[1])).size === tips.length, "two controls share a tooltip");
});

await check(`the dialog reads in the ${THEME} theme`, async () => {
  const c = await dialog.evaluate((d) => {
    const css = (el, prop) => getComputedStyle(el).getPropertyValue(prop);
    const solid = (el) => {
      for (let e = el; e; e = e.parentElement) {
        const bg = css(e, "background-color");
        if (!/rgba\(.*,\s*0\)$|transparent/.test(bg)) return bg;
      }
      return "rgb(255, 255, 255)";
    };
    const hint = d.querySelector(".shhint");
    const label = d.querySelector(".shl");
    const on = d.querySelector("[data-short-shape].on");
    const off = d.querySelector("[data-short-shape]:not(.on)");
    return { dlg: solid(d), hint: css(hint, "color"), label: css(label, "color"), on: css(on, "color"), onBg: solid(on), off: css(off, "color"), offBg: solid(off), border: css(d.querySelector("[data-short-window]"), "border-top-color"), still: solid(d.querySelector("[data-short-still]")) };
  });
  assert(THEME === "light" ? lum(c.dlg) > 0.5 : lum(c.dlg) < 0.2, `the dialog isn't ${THEME}: ${c.dlg}`);
  assert(contrast(c.hint, c.dlg) >= 3 && contrast(c.label, c.dlg) >= 3, `the hint ${c.hint} or the label ${c.label} is faint on ${c.dlg}`);
  assert(contrast(c.on, c.onBg) >= 3 && contrast(c.off, c.offBg) >= 3, `a shape's name is faint: ${c.on} on ${c.onBg}, ${c.off} on ${c.offBg}`);
  assert(c.on !== c.off, "the chosen shape looks like the others");
  assert(contrast(c.border, c.still) >= 1.5, `the frame ${c.border} is lost on the still ${c.still}`);
  for (const v of Object.values(c)) assert(!isRed(v), `a red colour: ${v}`);
  return `${c.dlg}; frame ${c.border}`;
});

await check("a part that ends before it starts is explained, not in red, and nothing is made", async () => {
  const before = (await asked()).length;
  await dialog.locator("[data-short-from]").fill("12");
  await dialog.locator("[data-short-to]").fill("5");
  await dialog.locator("[data-short-make]").click();
  const err = dialog.locator("[data-short-error]");
  await err.waitFor({ timeout: 3000 });
  const said = (await err.innerText()).trim();
  assert(said === "The end comes after the start.", said);
  const colors = await err.evaluate((el) => [getComputedStyle(el).color, getComputedStyle(el).backgroundColor, getComputedStyle(el).borderTopColor]);
  for (const c of colors) assert(!isRed(c), `a red colour: ${c}`);
  assert((await asked()).length === before && (await dialog.count()) === 1, "something was made");
  return said;
});

let cut = null;
await check("Make the Short asks for the shape, the one window and the part; the Short is a new film in the same project", async () => {
  await shape("9:16").click();
  await shape("4:5").click();
  await place("right").click();
  await dialog.locator("[data-short-from]").fill("0.5");
  await dialog.locator("[data-short-to]").fill("1.5");
  assert(/4:5 · 0:01 long/.test((await dialog.locator("[data-short-summary]").innerText()).replace(/\s+/g, " ")), await dialog.locator("[data-short-summary]").innerText());
  await dialog.locator('input[aria-label="Name"]').fill(`${source} 4x5`);
  const before = await names();
  await dialog.locator("[data-short-make]").click();
  await dialog.waitFor({ state: "detached", timeout: 10000 });
  const all = await asked();
  const last = all.at(-1);
  assert(all.length === 1, `${all.length} Shorts asked for`);
  assert(last.name === `${source} 4x5` && last.path.endsWith(`\\${source}`), JSON.stringify(last));
  assert(JSON.stringify(last.cut) === JSON.stringify({ aspect: "4:5", across: 1, down: 0.5, from: 0.5, to: 1.5 }), JSON.stringify(last.cut));
  cut = last.cut;
  // Its own film, next to the source: in the grid, in the source film's project.
  await page.waitForFunction((n) => [...document.querySelectorAll(".pgrid div.pc .nm")].some((e) => e.textContent.trim() === n), `${source} 4x5`, { timeout: 10000 });
  const after = await names();
  assert(after.length === before.length + 1 && after.includes(source), `${before.length} films, then ${after.length}`);
  const films = await page.evaluate(async () => (await window.__TAURI_INTERNALS__.invoke("library_scan", {}).catch(() => null))?.films ?? null);
  if (films) {
    const [src, made] = [films.find((f) => f.name === source), films.find((f) => f.name === `${source} 4x5`)];
    assert(src && made && made.project === src.project && made.seconds === 1, JSON.stringify([src?.project, made?.project, made?.seconds]));
  }
  const said = (await notice()).replace(/\s+/g, " ");
  assert(said.includes(`Made "${source} 4x5", a 4:5 Short in the same project.`), said);
  await page.screenshot({ path: join(SHOTS, `short-made-${THEME}.png`) });
  return JSON.stringify(last.cut);
});

await check("that cut, through the renderer's filter, exports 1080x1350 showing the chosen window and the chosen part", async () => {
  assert(cut, "no cut was sent");
  const dir = mkdtempSync(join(tmpdir(), "rw-short-"));
  try {
    const run = (exe, args) => execFileSync(exe, args, { stdio: ["ignore", "pipe", "pipe"] });
    // The test pattern: 320x180, four bands of 80 px (red, green, blue, white) for 2 s, then grey.
    const src = join(dir, "bands.mp4");
    const bands = "color=c=red:s=80x180:r=30:d=4[a];color=c=0x00ff00:s=80x180:r=30:d=4[b];color=c=blue:s=80x180:r=30:d=4[c];color=c=white:s=80x180:r=30:d=4[d];[a][b][c][d]hstack=inputs=4,drawbox=enable='gte(t,2)':color=gray:t=fill";
    run(FFMPEG, ["-v", "error", "-y", "-f", "lavfi", "-i", bands, "-c:v", "libx264", "-pix_fmt", "yuv420p", src]);
    // The window, worked out here from the cut alone: the largest 4:5 window of a 16:9 picture, slid `across` it.
    const [aw, ah] = cut.aspect.split(":").map(Number);
    const [W, H] = [1080, Math.round((1080 * ah) / aw)];
    const w = Math.round((aw / ah / (320 / 180)) * 1e6) / 1e6;
    const x = Math.round(cut.across * (1 - w) * 1e6) / 1e6;
    // As render.rs writes a clip's crop window and the scale after it.
    const vf = `crop=w=trunc(iw*${w}/2)*2:h=trunc(ih*1/2)*2:x=trunc(iw*${x}):y=trunc(ih*0),scale=${W}:${H}:force_original_aspect_ratio=increase,crop=${W}:${H},setsar=1`;
    const out = join(dir, "short.mp4");
    run(FFMPEG, ["-v", "error", "-y", "-ss", String(cut.from), "-t", String(cut.to - cut.from), "-i", src, "-vf", vf, "-c:v", "libx264", "-pix_fmt", "yuv420p", out]);
    const probe = JSON.parse(run(FFPROBE, ["-v", "error", "-select_streams", "v:0", "-count_frames", "-show_entries", "stream=width,height,nb_read_frames", "-of", "json", out]).toString()).streams[0];
    assert(probe.width === 1080 && probe.height === 1350 && probe.width * 5 === probe.height * 4, `${probe.width}x${probe.height} isn't 4:5`);
    assert(Number(probe.nb_read_frames) === 30, `${probe.nb_read_frames} frames, not the 1 s asked for`);
    const color = (n, cx, cy) => [...run(FFMPEG, ["-v", "error", "-i", out, "-vf", `select=eq(n\\,${n}),crop=30:30:${cx}:${cy},scale=1:1:flags=area,format=rgb24`, "-frames:v", "1", "-f", "rawvideo", "pipe:1"])];
    const blue = (c) => c[2] > 180 && c[0] < 70 && c[1] < 70;
    const white = (c) => c.every((v) => v > 200);
    // Right: the last 144 px of the pattern, 64 of blue then 80 of white, 7.5 output px each: the join is at 480.
    const seen = [];
    for (const n of [0, 29])
      for (const y of [0, 660, 1320]) {
        const row = [0, 430, 520, 1050].map((cx) => color(n, cx, y));
        assert(blue(row[0]) && blue(row[1]) && white(row[2]) && white(row[3]), `frame ${n}, y ${y}: ${JSON.stringify(row)}`);
        seen.push(row[1].join("/") + " | " + row[2].join("/"));
      }
    return `${probe.width}x${probe.height}, ${probe.nb_read_frames} frames, at the join ${seen[0]}`;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

await check("with the film open, the part starts from what is selected in the timeline", async () => {
  // The preview's edit: clip-2 and clip-3 (with their sound) run from 6.5 s to 20.5 s.
  const p = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  p.on("pageerror", (e) => errors.push(String(e)));
  try {
    await p.route("**/preview-clip.mp4", (route) => route.fulfill({ path: join(here, "fixtures", "preview-clip.mp4"), contentType: "video/mp4" }).catch(() => {}));
    await p.addInitScript((theme) => {
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
    }, process.env.RW_THEME ?? null);
    await p.goto(URL0);
    await p.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
    await p.locator('[data-item="clip-2"]').click({ position: { x: 8, y: 8 } });
    await p.locator('[data-item="clip-3"]').click({ position: { x: 8, y: 8 }, modifiers: ["Control"] });
    await p.keyboard.press("Control+l");
    await p.waitForSelector(".pgrid div.pc .nm", { timeout: 10000 });
    const open = (await p.locator("[data-back] b").innerText()).trim();
    const all = (await p.locator(".pgrid div.pc .nm").allInnerTexts()).map((n) => n.trim());
    const d = p.locator('[role="dialog"][aria-label="Make a Short from this"]');
    const ask = async (name) => {
      await p.locator(".pgrid").click({ position: { x: 2, y: 2 } });
      // The grid as it is now: the Short just made comes first in the Library's order, which moves the rest.
      const now = (await p.locator(".pgrid div.pc .nm").allInnerTexts()).map((n) => n.trim());
      await p.locator(".pgrid div.pc").nth(now.indexOf(name)).click({ button: "right" });
      await p.getByText("Make a Short from this", { exact: true }).first().click();
      await d.waitFor({ timeout: 5000 });
      return { said: (await d.locator("[data-short-source]").innerText()).trim(), from: await d.locator("[data-short-from]").inputValue(), to: await d.locator("[data-short-to]").inputValue(), sum: (await d.locator("[data-short-summary]").innerText()).replace(/\s+/g, " ") };
    };
    assert(all.includes(open), `the open film ${open} isn't in the Library`);
    const mine = await ask(open);
    assert(mine.said.startsWith("From what is selected in the timeline.") && mine.from === "6.5" && mine.to === "20.5" && mine.sum.includes("0:14 long"), JSON.stringify(mine));
    await d.locator("[data-short-make]").click();
    await d.waitFor({ state: "detached", timeout: 10000 });
    const sent = (await p.evaluate(() => window.__rwPreview.shorts())).at(-1);
    assert(sent.cut.from === 6.5 && sent.cut.to === 20.5 && sent.cut.aspect === "4:5" && sent.cut.across === 0.5, JSON.stringify(sent));
    // Another film (not the one open) has no selection to start from: the whole film.
    const other = await ask(all.find((n) => n !== open && n !== `${open} Short`));
    assert(other.said.startsWith("The whole film.") && other.from === "0", JSON.stringify(other));
    return `${mine.from} s to ${mine.to} s`;
  } finally {
    await p.close().catch(() => {});
  }
});

/** Right-clicks the named film on a page's Library grid and picks Make a Short from this. */
async function openShortOf(pg, name) {
  // A dialog left open by a check that failed doesn't take the next check with it.
  if (await pg.locator('[role="dialog"][aria-label="Make a Short from this"]').count()) await pg.keyboard.press("Escape");
  await pg.locator(".pgrid").click({ position: { x: 2, y: 2 } });
  const all = (await pg.locator(".pgrid div.pc .nm").allInnerTexts()).map((n) => n.trim());
  assert(all.includes(name), `${name} isn't in the Library`);
  await pg.locator(".pgrid div.pc").nth(all.indexOf(name)).click({ button: "right" });
  await pg.getByText("Make a Short from this", { exact: true }).first().click();
  const d = pg.locator('[role="dialog"][aria-label="Make a Short from this"]');
  await d.waitFor({ timeout: 5000 });
  return d;
}
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, "0")}`;

await check("a film that isn't open: its length is its edit's, not the Library's narration length", async () => {
  // A film whose Library length (its narration) is well past its edit's: the dialog must go by the edit.
  const films = await page.evaluate(async () => (await window.__TAURI_INTERNALS__.invoke("library_scan", {})).films.map((f) => ({ name: f.name, path: f.path, seconds: f.seconds })));
  const shown = (await names()).map((n) => n.trim());
  let film = null;
  let long = 0;
  for (const f of films.filter((x) => shown.includes(x.name) && typeof x.seconds === "number")) {
    const tl = (await page.evaluate((path) => window.__TAURI_INTERNALS__.invoke("timeline_get", { path }), f.path)).timeline;
    long = Math.max(...tl.tracks.flatMap((t) => t.items).map((it) => it.at + (it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration)));
    if (f.seconds > long + 30) {
      film = f;
      break;
    }
  }
  assert(film, "no sample film has a narration longer than its edit");
  const before = (await asked()).length;
  const d = await openShortOf(page, film.name);
  await page.waitForFunction((want) => document.querySelector("[data-short-summary]")?.textContent.replace(/\s+/g, " ").includes(want), `${clock(long)} long`, { timeout: 5000 }).catch(() => {});
  const sum = (await d.locator("[data-short-summary]").innerText()).replace(/\s+/g, " ");
  assert(sum.includes(`${clock(long)} long`) && !sum.includes(clock(film.seconds)), `the summary says ${sum}; the edit is ${clock(long)} long, the Library says ${clock(film.seconds)}`);
  assert((await d.locator("[data-short-to]").inputValue()) === "", `the end is filled with ${await d.locator("[data-short-to]").inputValue()}`);
  // A start past the edit's end but inside the Library's length: nothing is there to cut, and the dialog says the edit's length.
  await d.locator("[data-short-from]").fill(String(Math.round(long + 10)));
  await d.locator("[data-short-make]").click();
  const err = d.locator("[data-short-error]");
  await err.waitFor({ timeout: 3000 }).catch(() => {});
  const said = (await err.count()) ? (await err.innerText()).trim() : "";
  assert(said === `The edit is ${clock(long)} long. Start before that.`, `said "${said}"`);
  assert((await asked()).length === before, "a Short was made of a part the edit doesn't have");
  await d.getByText("Cancel", { exact: true }).click();
  await d.waitFor({ state: "detached", timeout: 5000 });
  return `${film.name}: edit ${clock(long)}, Library ${clock(film.seconds)}`;
});

await check("a Short made from a Short: the still is the Short's own shape, and the frame is cut inside it", async () => {
  // A film that isn't open whose edit is a 4:5 Short (1080x1350): the dialog draws that picture, not 16:9.
  const name = (await names()).map((n) => n.trim()).at(-1);
  const path = await page.evaluate(async (n) => (await window.__TAURI_INTERNALS__.invoke("library_scan", {})).films.find((f) => f.name === n).path, name);
  await page.evaluate(async (path) => {
    const tl = (await window.__TAURI_INTERNALS__.invoke("timeline_get", { path })).timeline;
    window.__rwPreview.putTimeline({ ...tl, width: 1080, height: 1350 }, path);
  }, path);
  const d = await openShortOf(page, name);
  await shape("9:16").click();
  await place("left").click();
  await page.waitForFunction(() => { const r = document.querySelector("[data-short-still]").getBoundingClientRect(); return Math.abs(r.width / r.height - 0.8) < 0.02; }, null, { timeout: 5000 }).catch(() => {});
  const box = await still.boundingBox();
  assert(near(box.width / box.height, 0.8, 0.02), `the still is ${Math.round(box.width)}x${Math.round(box.height)}, not 4:5`);
  // 9:16 inside 4:5 keeps the full height and 70.3% of the width.
  const at = await win();
  assert(near(at.w, 0.7031) && near(at.h, 1) && near(at.x, 0), JSON.stringify(at));
  const make = await d.locator("[data-short-make]").boundingBox();
  assert(make && make.y + make.height <= 1000, "Make the Short is off the screen");
  await page.screenshot({ path: join(SHOTS, `short-of-short-${THEME}.png`) });
  await d.getByText("Cancel", { exact: true }).click();
  await d.waitFor({ state: "detached", timeout: 5000 });
  return `${Math.round(box.width)}x${Math.round(box.height)}, frame ${Math.round(at.w * 1000) / 10}% wide`;
});

await check("a film with no edit: no frame and no part are offered, and the notice says the chat makes the Short", async () => {
  const p = await browser.newPage({ viewport: { width: 1600, height: 1000 } });
  p.on("pageerror", (e) => errors.push(String(e)));
  try {
    await p.addInitScript((theme) => {
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...(theme ? { theme } : {}), view: "library", mode: "manual", onboarded: true }));
    }, process.env.RW_THEME ?? null);
    const url = new URL(URL0);
    url.searchParams.set("edit", "none");
    await p.goto(url.href);
    await p.waitForSelector(".pgrid div.pc .nm", { timeout: 30000 });
    const name = (await p.locator(".pgrid div.pc .nm").allInnerTexts()).map((n) => n.trim()).at(-1);
    const d = await openShortOf(p, name);
    const note = d.locator("[data-short-noedit]");
    await note.waitFor({ timeout: 5000 });
    assert((await d.locator("[data-short-still]").count()) === 0 && (await d.locator("[data-short-window]").count()) === 0, "a crop frame is offered that would be ignored");
    assert((await d.locator("[data-short-from]").count()) === 0 && (await d.locator("[data-short-to]").count()) === 0, "a part is offered that would be ignored");
    assert(!(await d.locator('[data-short-place="left"]').isVisible()), "Left / Centre / Right are offered");
    await d.locator('[data-short-shape="1:1"]').click();
    const said = (await note.innerText()).replace(/\s+/g, " ").trim();
    assert(/no edit yet/.test(said) && /1:1 Short/.test(said) && /ask its chat/.test(said), said);
    const colors = await note.evaluate((el) => [getComputedStyle(el).color, getComputedStyle(el).backgroundColor]);
    for (const c of colors) assert(!isRed(c), `a red colour: ${c}`);
    const make = d.locator("[data-short-make]");
    assert((await make.innerText()).trim() === "Make the copy", await make.innerText());
    assert(((await make.getAttribute("data-tip")) ?? (await make.getAttribute("title")) ?? "").includes("its chat"), "the button's tooltip doesn't say the chat makes it");
    assert(!/long/.test(await d.locator("[data-short-summary]").innerText()), "a length is shown for a part that isn't cut");
    await p.screenshot({ path: join(SHOTS, `short-noedit-${THEME}.png`) });
    await make.click();
    await d.waitFor({ state: "detached", timeout: 10000 });
    const sent = (await p.evaluate(() => window.__rwPreview.shorts())).at(-1);
    assert(sent && sent.cut.aspect === "1:1" && sent.name === `${name} Short`, JSON.stringify(sent));
    const told = (await p.locator("footer.sb .notice").first().innerText({ timeout: 2000 }).catch(() => "")).replace(/\s+/g, " ");
    assert(told.includes(`Made "${name} Short", a copy in the same project.`) && told.includes("not a Short yet") && told.includes("ask its chat to make the 1:1 Short") && !told.includes("Open it to see it and export it"), told);
    return told;
  } finally {
    await p.close().catch(() => {});
  }
});

await check("no page errors", async () => {
  assert(!errors.length, errors.join("\n"));
});

console.log(`${results.length - failed}/${results.length} passed`);
// The browser can take its time to close on a busy machine; the result above doesn't wait for it.
await Promise.race([browser.close(), new Promise((r) => setTimeout(r, 10000))]);
process.exit(failed ? 1 : 0);
