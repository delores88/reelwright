// Headless check for the Look dock's scopes (0.8.0): one scope at a time, picked with a switch
// (Waveform, Parade, Vectorscope, Histogram), the pictures read at the size the dock shows them in
// device pixels, the histogram drawn by the dock from the frame's levels, the app's own scale over
// each, and the choice kept between runs. Every step is a real click or key press on the preview
// (?clip=1&chats=1, the Look dock open); the preview's harness_scopes draws stand-in pictures in
// the browser at the size asked and counts its frame's levels (the app's come from ffmpeg, checked
// by the real tests in rw-studio's effects::real). Screenshots of each scope go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/scopes.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, as tests/edit.e2e.mjs; RW_THEME
// (default dark) as tests/dark.e2e.mjs.
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const THEME = process.env.RW_THEME ?? "dark";
mkdirSync(SHOTS, { recursive: true });
const CLIP = join(here, "fixtures", "preview-clip.mp4");
if (!existsSync(CLIP)) throw new Error(`${CLIP} is missing; it is committed with this test`);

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

const KINDS = ["waveform", "parade", "vectorscope", "histogram"];
const NAMES = { waveform: "Waveform", parade: "Parade", vectorscope: "Vectorscope", histogram: "Histogram" };
const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const errors = [];

/** A page on the preview with the Look dock open, at `dpr` device pixels per CSS pixel. */
async function open({ dpr = 1, width = 1600, height = 1000, fresh = true } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: dpr });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.addInitScript(
    ([theme, fresh]) => {
      // The window's layout every time; the scope choice only on the first load of the context.
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme, view: "studio", mode: "manual", onboarded: true, open: { auto: ["director", "look"], manual: ["director", "look"] } }));
      if (fresh && !sessionStorage.getItem("rw-test-loaded")) localStorage.removeItem("rw.scope");
      sessionStorage.setItem("rw-test-loaded", "1");
    },
    [THEME, fresh],
  );
  await load(page);
  return page;
}

/** Load (or reload) and note every harness_scopes call the dock makes. */
async function load(page, reload = false) {
  if (reload) await page.reload();
  else await page.goto(URL0 + "?clip=1&chats=1");
  await page.waitForSelector('[data-dock="look"] [data-pro-look]', { timeout: 30000 });
  await page.evaluate(() => {
    window.__scopeCalls = [];
    const t = window.__TAURI_INTERNALS__;
    const invoke = t.invoke.bind(t);
    t.invoke = (cmd, args, opts) => {
      if (cmd === "harness_scopes") window.__scopeCalls.push(structuredClone(args.size ?? null));
      return invoke(cmd, args, opts);
    };
  });
}

const group = (page) => page.locator('[data-dock="look"] [data-group="scopes"]');
async function openGroup(page) {
  const g = group(page);
  await g.scrollIntoViewIfNeeded();
  if (!(await g.evaluate((el) => el.open))) await g.locator("> summary").click();
}
const radio = (page, k) => group(page).locator(`[role="radiogroup"][aria-label="Scope"] [role="radio"][data-scope="${k}"]`);
const picked = (page) => group(page).locator('[role="radio"][aria-checked="true"]').getAttribute("data-scope");

/**
 * The scope on show once it is there (a loaded picture, or the histogram's three drawn channels):
 * what it is, its sizes and its scale.
 */
async function shown(page, k) {
  await page.waitForFunction((k) => {
    const el = document.querySelector(`[data-dock="look"] [data-group="scopes"] [data-scope-picture="${k}"]`);
    if (!el) return false;
    if (el.tagName === "IMG") return el.complete && el.naturalWidth > 0;
    return el.querySelectorAll("[data-levels] path.pp-hline").length === 3;
  }, k, { timeout: 20000 });
  return group(page).locator(".pp-scope").evaluate((f) => {
    const el = f.querySelector("[data-scope-picture]");
    const r = el.getBoundingClientRect();
    const fr = f.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const img = el.tagName === "IMG";
    // The histogram's channels: how many points each line has and how high it reaches, in CSS px.
    const channels = img
      ? []
      : [...el.querySelectorAll("[data-levels]")].map((g) => {
          const pts = g.querySelector("path.pp-hline").getAttribute("d").slice(1).split("L").map((p) => p.split(",").map(Number));
          return { name: g.dataset.levels, points: pts.length, reach: Math.max(...pts.map((p) => p[1])) - Math.min(...pts.map((p) => p[1])), fill: getComputedStyle(g.querySelector("path.pp-hfill")).fillOpacity };
        });
    return {
      kind: el.dataset.scopePicture,
      tag: el.tagName.toLowerCase(),
      alt: img ? el.alt : el.getAttribute("aria-label"),
      src: img ? el.src : el.innerHTML,
      natural: img ? [el.naturalWidth, el.naturalHeight] : null,
      device: [Math.round(r.width * dpr), Math.round(r.height * dpr)],
      frame: [Math.round(fr.width * dpr), Math.round(fr.height * dpr)],
      gaps: [r.left - fr.left, fr.right - r.right],
      channels,
      labels: [...f.querySelectorAll("svg.pp-grat text.pp-gt")].map((t) => t.textContent),
      lines: f.querySelectorAll("svg.pp-grat line").length,
      circles: f.querySelectorAll("svg.pp-grat circle").length,
      marks: [...f.querySelectorAll("svg.pp-grat [data-target]")].map((g) => g.dataset.target),
      calls: window.__scopeCalls.slice(),
    };
  });
}

/* ------------------------------------------------------------ the checks */

const page = await open();

await check("the Scopes group opens on the Waveform, read at the size the dock shows it", async () => {
  await openGroup(page);
  const s = await shown(page, "waveform");
  assert((await picked(page)) === "waveform", `the switch starts on ${await picked(page)}`);
  assert(s.calls.length >= 1, "the dock never asked for the scopes");
  const asked = s.calls[s.calls.length - 1];
  assert(asked && asked.width === s.natural[0] && asked.height === s.natural[1], `asked for ${JSON.stringify(asked)}, got ${s.natural.join("x")}`);
  assert(Math.abs(s.natural[0] - s.device[0]) <= 1 && Math.abs(s.natural[1] - s.device[1]) <= 1, `a ${s.natural.join("x")} picture shown in ${s.device.join("x")} device pixels`);
  assert(s.labels.join(",") === "0,25,50,75,100", `the waveform's scale says ${s.labels.join(", ")}`);
  await group(page).screenshot({ path: join(SHOTS, `scopes-${THEME}-waveform.png`) });
  return `asked ${asked.width}x${asked.height}, shown ${s.device.join("x")}; scale ${s.labels.join(" ")}`;
});

await check("clicking Parade, Vectorscope, Histogram and Waveform shows each with its own scale, without reading the frame again; the histogram is drawn from the levels", async () => {
  const seen = [];
  const before = (await page.evaluate(() => window.__scopeCalls.length));
  let last = (await shown(page, "waveform")).src;
  for (const k of ["parade", "vectorscope", "histogram", "waveform"]) {
    await radio(page, k).click();
    const s = await shown(page, k);
    for (const o of KINDS) assert((await radio(page, o).getAttribute("aria-checked")) === String(o === k), `after a click on ${k}, ${o} is aria-checked=${await radio(page, o).getAttribute("aria-checked")}`);
    assert(s.kind === k && s.alt.startsWith(k === "parade" ? "RGB parade" : NAMES[k]), `a click on ${k} shows "${s.kind}" (${s.alt})`);
    assert(s.src !== last, `the ${k} is the same picture as the scope before it`);
    if (s.natural) assert(Math.abs(s.natural[0] - s.device[0]) <= 1 && Math.abs(s.natural[1] - s.device[1]) <= 1, `the ${k} is ${s.natural.join("x")}, shown in ${s.device.join("x")} device pixels`);
    if (k === "parade") assert(s.labels.join(",") === "0,25,50,75,100" && s.lines >= 7, `the parade's scale: labels ${s.labels.join(",")}, ${s.lines} lines (5 levels and 2 dividers)`);
    if (k === "vectorscope") {
      assert(s.natural[0] === s.natural[1], `the vectorscope is ${s.natural.join("x")}, not square`);
      assert(Math.abs(s.gaps[0] - s.gaps[1]) <= 1, `the vectorscope is off centre: ${s.gaps.map((g) => g.toFixed(1)).join(" px left, ")} px right`);
      assert(s.marks.join(",") === "R,Yl,G,Cy,B,Mg" && s.circles === 1, `the vectorscope's marks: ${s.marks.join(",")}, ${s.circles} circle(s)`);
    }
    if (k === "histogram") {
      assert(s.tag === "svg" && s.device.join("x") === s.frame.join("x"), `the histogram is a ${s.tag} of ${s.device.join("x")} in a ${s.frame.join("x")} frame`);
      assert(s.labels.length === 0 && s.lines >= 6, `the histogram's scale: ${s.lines} lines, labels ${s.labels.join(",")}`);
      assert(s.channels.map((c) => c.name).join(",") === "red,green,blue", `the histogram draws ${s.channels.map((c) => c.name).join(", ")}`);
      for (const c of s.channels) assert(c.points === 256 && c.reach > 20 && Number(c.fill) < 0.5, `the histogram's ${c.name}: ${c.points} points, reaching ${c.reach.toFixed(0)} px, fill opacity ${c.fill}`);
    }
    await group(page).screenshot({ path: join(SHOTS, `scopes-${THEME}-${k}.png`) });
    seen.push(s.natural ? `${k} ${s.natural.join("x")}` : `${k} drawn ${s.channels.map((c) => `${c.name} ${c.reach.toFixed(0)} px`).join(", ")}`);
    last = s.src;
  }
  const after = await page.evaluate(() => window.__scopeCalls.length);
  assert(after === before, `switching read the frame ${after - before} more time(s): all four come in one read`);
  return seen.join("; ");
});

await check("the arrow keys move the choice and the focus, round from Histogram to Waveform", async () => {
  await radio(page, "vectorscope").click();
  await radio(page, "vectorscope").focus();
  await page.keyboard.press("ArrowRight");
  assert((await picked(page)) === "histogram", `ArrowRight from Vectorscope picked ${await picked(page)}`);
  assert(await radio(page, "histogram").evaluate((el) => el === document.activeElement), "the focus did not follow to Histogram");
  await page.keyboard.press("ArrowRight");
  assert((await picked(page)) === "waveform", `ArrowRight from Histogram picked ${await picked(page)}, not Waveform`);
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  assert((await picked(page)) === "vectorscope", `two ArrowLefts from Waveform picked ${await picked(page)}`);
  const tabs = await group(page).locator('[role="radio"]').evaluateAll((rs) => rs.map((r) => r.tabIndex));
  assert(tabs.filter((t) => t === 0).length === 1, `${tabs.filter((t) => t === 0).length} radios in the tab order, not one`);
  await shown(page, "vectorscope");
  return "Vectorscope > Histogram > Waveform > Histogram > Vectorscope, one tab stop";
});

await check("the choice is kept: the group closed and opened, then the app loaded again, still shows the Vectorscope", async () => {
  await group(page).locator("> summary").click();
  assert(!(await group(page).evaluate((el) => el.open)), "the group did not close");
  await openGroup(page);
  assert((await picked(page)) === "vectorscope", `opened again, the switch is on ${await picked(page)}`);
  await shown(page, "vectorscope");
  await load(page, true);
  await openGroup(page);
  assert((await picked(page)) === "vectorscope", `after loading again, the switch is on ${await picked(page)}`);
  const s = await shown(page, "vectorscope");
  return `kept as "${await page.evaluate(() => localStorage.getItem("rw.scope"))}"; shown ${s.natural.join("x")} after the reload`;
});

await check("on a 2x screen the pictures are read at twice the CSS size, so the traces stay sharp", async () => {
  const p2 = await open({ dpr: 2 });
  await openGroup(p2);
  const s = await shown(p2, "waveform");
  const css = await group(p2).locator("img[data-scope-picture]").evaluate((i) => [i.getBoundingClientRect().width, i.getBoundingClientRect().height]);
  assert(Math.abs(s.natural[0] - 2 * css[0]) <= 1 && Math.abs(s.natural[1] - 2 * css[1]) <= 1, `at 2x a ${css.map(Math.round).join("x")} CSS-pixel plot got a ${s.natural.join("x")} picture`);
  await group(p2).screenshot({ path: join(SHOTS, `scopes-${THEME}-waveform-2x.png`) });
  await p2.context().close();
  return `${css.map(Math.round).join("x")} CSS pixels, ${s.natural.join("x")} picture`;
});

await check("in the Look dock at its least width the switch shows short names on one row, inside the dock", async () => {
  const m = await group(page).evaluate((g) => {
    const sw = g.querySelector('[role="radiogroup"]');
    const dock = g.closest('[data-dock="look"]').getBoundingClientRect();
    const r = sw.getBoundingClientRect();
    const tops = [...sw.querySelectorAll('[role="radio"]')].map((x) => Math.round(x.getBoundingClientRect().top));
    const words = [...sw.querySelectorAll('[role="radio"]')].map((x) => x.innerText.trim());
    return { dock: Math.round(dock.width), left: r.left - dock.left, right: dock.right - r.right, rows: new Set(tops).size, words };
  });
  assert(m.rows === 1, `the switch wraps onto ${m.rows} rows at a ${m.dock} px dock`);
  assert(m.left >= 0 && m.right >= 0, `the switch spills out of the ${m.dock} px dock`);
  assert(m.words.join(",") === "Wave,Parade,Vector,Hist", `at ${m.dock} px the switch says ${m.words.join(", ")}`);
  return `${m.dock} px dock: ${m.words.join(" | ")}`;
});

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
