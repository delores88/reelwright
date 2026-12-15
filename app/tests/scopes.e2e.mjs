// Headless check for the Scopes dock (0.9.0): one, two or three scopes side by side beside Look,
// as tall as the dock row, each pane picking its scope (Waveform, RGB parade, Vectorscope,
// Histogram), its trace brightness and the vectorscope's zoom; every picture read at the size its
// pane shows it in device pixels, all in one read; the app's own scale over each, grey, never
// green, the vectorscope's names outside its circle; the choices kept between runs; a window laid
// out by 0.8.x gets the dock beside Look; the film's chat opens it and picks its views in edit/view.json, and
// the user's changes are written there for it; another film opened with no clip of its own in the player
// gets "Play a clip…" and no read of the last film's clip. While the player plays (0.9.1) the
// scopes are live, drawn from the player's own frame with its look about four times a second, in
// Finish and on the Edit's preview, and nothing is left of them once the dock closes. Every step is a real click, key press or choice on the
// preview (?clip=1&chats=1: a clip made by the chat in the player); the preview's harness_scopes
// draws stand-in pictures in the browser at the size asked and counts its frame's levels (the
// app's come from ffmpeg, checked by rw-studio's effects::scopes and effects::real). Screenshots
// of each layout go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/scopes.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, as tests/edit.e2e.mjs; RW_THEME
// (default dark) as tests/dark.e2e.mjs.
import { createRequire } from "node:module";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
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
const CLIP_BYTES = readFileSync(CLIP);
/** The preview shows every shot as /preview-clip.mp4: served from the fixture with byte ranges, as the app's own media links are, so the player can seek in it. */
function serveClip(route, _request, extra = {}) {
  const n = CLIP_BYTES.length;
  const m = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
  const head = { "content-type": "video/mp4", "accept-ranges": "bytes", ...extra };
  if (!m) return route.fulfill({ status: 200, body: CLIP_BYTES, headers: head });
  const a = Number(m[1]);
  const b = m[2] ? Math.min(Number(m[2]), n - 1) : n - 1;
  return route.fulfill({ status: 206, body: CLIP_BYTES.subarray(a, b + 1), headers: { ...head, "content-range": `bytes ${a}-${b}/${n}` } });
}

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

const NAMES = { waveform: "Waveform", parade: "RGB parade", vectorscope: "Vectorscope", histogram: "Histogram" };
const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const errors = [];

/** The window as 0.9.0 lays it out: Manual, Look and Scopes open. `layout` replaces it (a 0.8.x window). */
const LAYOUT = (theme) => ({ theme, view: "studio", mode: "manual", onboarded: true, rowHeight: 246, open: { auto: ["director", "look", "scopes"], manual: ["director", "look", "scopes"] } });

/** A page on the preview at `dpr` device pixels per CSS pixel; the scopes' choices cleared on its first load. */
async function open({ dpr = 1.5, width = 1707, height = 1066, layout = LAYOUT(THEME), fresh = true, query = "?clip=1&chats=1", ready = '[data-dock="look"] [data-pro-look]', clipHeaders = {} } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: dpr });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (r) => serveClip(r, null, clipHeaders));
  await page.addInitScript(
    ([layout, fresh]) => {
      if (sessionStorage.getItem("rw-test-loaded")) return;
      sessionStorage.setItem("rw-test-loaded", "1");
      localStorage.setItem("reelwright.window.v1", JSON.stringify(layout));
      if (fresh) for (const k of ["rw.scopes", "rw.scope"]) localStorage.removeItem(k);
    },
    [layout, fresh],
  );
  await page.goto(URL0 + query);
  await page.waitForSelector(ready, { timeout: 30000 });
  if (!layout.open.manual.includes("edit") && /chats=1/.test(query)) await fileOnly(page);
  return page;
}
/**
 * 0.9.2: the sample film has an edit, which is what its export is made from, so with one of its files
 * in the player Look waits on the edit's clip until the user picks. The clip in the player with its
 * own look, which these checks are about, is the second choice: "Change only this file".
 */
async function fileOnly(page) {
  await page.locator("[data-file-only]").click({ timeout: 30000 });
  await page.waitForSelector('[data-edit-away="file"]', { timeout: 10000 });
}

const dock = (page) => page.locator('[data-dock="scopes"]');
const pane = (page, i) => dock(page).locator(`[data-pane="${i}"]`);
/** How many harness_scopes calls the preview has answered (preview/install.ts keeps their arguments). */
const asked = (page) => page.evaluate(() => structuredClone(window.__rwScopesAsked ?? []));

/** Wait until every pane shows its scope (a loaded picture, or the histogram drawn), then measure them all. */
async function shown(page, kinds) {
  await page.waitForFunction(
    (kinds) =>
      document.querySelectorAll('[data-dock="scopes"] [data-pane]').length === kinds.length &&
      kinds.every((k, i) => {
        const el = document.querySelector(`[data-dock="scopes"] [data-pane="${i}"][data-scope="${k}"] [data-scope-picture="${k}"]`);
        if (!el) return false;
        return el.tagName === "IMG" ? el.complete && el.naturalWidth > 0 : el.querySelectorAll("path[data-levels]").length === 4;
      }),
    kinds,
    { timeout: 20000 },
  );
  await page.waitForTimeout(450);
  return dock(page).evaluate((d) => {
    const dpr = window.devicePixelRatio || 1;
    const dr = d.getBoundingClientRect();
    return {
      dock: [Math.round(dr.width), Math.round(dr.height)],
      panes: [...d.querySelectorAll("[data-pane]")].map((p) => {
        const plot = p.querySelector(".sc-plot");
        const pr = plot.getBoundingClientRect();
        const el = plot.querySelector("[data-scope-picture]");
        const r = el.getBoundingClientRect();
        const img = el.tagName === "IMG";
        const clip = el.closest(".sc-vsq")?.getBoundingClientRect() ?? null;
        const svg = plot.querySelector("svg.sc-grat");
        const circles = [...svg.querySelectorAll("circle")].map((c) => ({ cx: +c.getAttribute("cx"), cy: +c.getAttribute("cy"), r: +c.getAttribute("r") }));
        return {
          kind: p.dataset.scope,
          tag: el.tagName.toLowerCase(),
          alt: img ? el.alt : el.getAttribute("aria-label"),
          src: img ? el.src : el.innerHTML,
          natural: img ? [el.naturalWidth, el.naturalHeight] : null,
          device: [Math.round(r.width * dpr), Math.round(r.height * dpr)],
          css: [r.width, r.height],
          plot: [pr.width, pr.height],
          clip: clip && [Math.round(clip.width * dpr), Math.round(clip.height * dpr)],
          filter: img ? el.style.filter : "",
          labels: [...svg.querySelectorAll("text.sc-gt:not(.sc-tt)")].map((t) => t.textContent),
          lines: svg.querySelectorAll("line").length,
          circles,
          // Each target: its name's place from the circle's middle, and whether its box is drawn.
          marks: [...svg.querySelectorAll("[data-target]")].map((g) => {
            const t = g.querySelector("text").getBoundingClientRect();
            const c = circles[0];
            const sr = svg.getBoundingClientRect();
            const [x, y] = [t.left + t.width / 2 - sr.left, t.top + t.height / 2 - sr.top];
            return { name: g.dataset.target, out: Math.hypot(x - c.cx, y - c.cy) - c.r, inside: t.left >= pr.left && t.right <= pr.right && t.top >= pr.top && t.bottom <= pr.bottom, box: !!g.querySelector("rect") };
          }),
          levels: img ? [] : [...el.querySelectorAll("path[data-levels]")].map((q) => ({ name: q.dataset.levels, points: q.getAttribute("d").split("L").length, fill: getComputedStyle(q).fill === "none" ? 0 : Number(getComputedStyle(q).fillOpacity) })),
        };
      }),
    };
  });
}
/** Every text in the dock: its colour, as R, G, B. */
const texts = (page) =>
  dock(page).evaluate((d) =>
    [...d.querySelectorAll("text, span, option, button, label")]
      .filter((e) => (e.textContent ?? "").trim() && !e.children.length)
      .map((e) => {
        const cs = getComputedStyle(e);
        const c = e.tagName.toLowerCase() === "text" ? cs.fill : cs.color;
        return { text: e.textContent.trim(), rgb: (c.match(/[\d.]+/g) ?? []).slice(0, 3).map(Number) };
      }),
  );
const pick = async (page, i, k) => {
  await pane(page, i).locator("select").selectOption(k);
};
const count = (page, n) => dock(page).locator(`[role="radio"][data-count="${n}"]`).click();
const fits = (s) => Math.abs(s.natural[0] - s.device[0]) <= 1 && Math.abs(s.natural[1] - s.device[1]) <= 1;

/* ------------------------------------------------------------ the checks */

const page = await open();

await check("the Scopes dock opens beside Look with a waveform and a vectorscope, as tall as the row, each read at the size its pane shows it", async () => {
  const s = await shown(page, ["waveform", "vectorscope"]);
  const order = await page.evaluate(() => [...document.querySelectorAll(".dockrow > [data-dock]")].map((d) => d.dataset.dock));
  assert(order.indexOf("scopes") === order.indexOf("look") + 1, `the row is ${order.join(", ")}: Scopes isn't beside Look`);
  const [w, v] = s.panes;
  assert(fits(w), `the waveform is ${w.natural.join("x")}, shown in ${w.device.join("x")} device pixels`);
  assert(v.natural[0] === v.natural[1] && fits(v), `the vectorscope is ${v.natural.join("x")}, shown in ${v.device.join("x")}`);
  // The row is 246 px: the plots take what's left under the dock's head and the panes' heads.
  assert(w.plot[1] >= 160 && v.plot[1] >= 160, `the plots are ${w.plot[1]} and ${v.plot[1]} px tall in a ${s.dock[1]} px dock`);
  assert(w.css[1] >= w.plot[1] - 20 && v.css[1] >= v.plot[1] - 40, `the traces don't fill their plots: ${w.css.map(Math.round).join("x")} in ${w.plot.map(Math.round).join("x")}, ${v.css.map(Math.round).join("x")} in ${v.plot.map(Math.round).join("x")}`);
  assert(w.alt.startsWith("Waveform") && v.alt.startsWith("Vectorscope"), `alts: ${w.alt} / ${v.alt}`);
  const sub = await dock(page).locator(".dh .sub").innerText();
  assert(sub === "The clip in the player, with its look", `the dock's head says "${sub}"`);
  await dock(page).screenshot({ path: join(SHOTS, `scopes-${THEME}-two.png`) });
  await page.screenshot({ path: join(SHOTS, `scopes-${THEME}-window.png`) });
  return `dock ${s.dock.join("x")}; waveform ${w.natural.join("x")}, vectorscope ${v.natural.join("x")}; "${sub}"`;
});

await check("the scales: a line every 10 on the waveform, labelled every 20 at this height and every 10 in a tall row; the vectorscope's six names outside its circle and inside the pane", async () => {
  const s = await shown(page, ["waveform", "vectorscope"]);
  const [w, v] = s.panes;
  assert(w.labels.join(",") === "0,20,40,60,80,100" && w.lines === 11, `the waveform's scale: labels ${w.labels.join(",")}, ${w.lines} lines`);
  assert(v.marks.map((m) => m.name).join(",") === "R,Yl,G,Cy,B,Mg", `the vectorscope's names: ${v.marks.map((m) => m.name).join(",")}`);
  for (const m of v.marks) {
    assert(m.out >= 4, `${m.name} sits ${m.out.toFixed(1)} px from the circle: on the trace`);
    assert(m.inside, `${m.name} is cut off by the pane`);
    assert(m.box, `${m.name}'s 75% box isn't drawn`);
  }
  const tall = await open({ layout: { ...LAYOUT(THEME), rowHeight: 420 } });
  const t = await shown(tall, ["waveform", "vectorscope"]);
  await tall.context().close();
  assert(t.panes[0].labels.join(",") === "0,10,20,30,40,50,60,70,80,90,100", `in a 420 px row the waveform is labelled ${t.panes[0].labels.join(",")}`);
  assert(t.panes[0].plot[1] > w.plot[1] + 140 && t.panes[1].natural[0] > v.natural[0] * 1.7, `a taller row doesn't grow the scopes: ${t.panes[0].plot[1]} vs ${w.plot[1]} px, vectorscope ${t.panes[1].natural[0]} vs ${v.natural[0]}`);
  return `names ${v.marks.map((m) => `${m.name} +${m.out.toFixed(0)}px`).join(" ")}; 420 px row: waveform ${t.panes[0].plot.map(Math.round).join("x")}, vectorscope ${t.panes[1].natural[0]} px`;
});

await check("no green text, and no text in a colour of its own: every label in the dock is grey or the theme's", async () => {
  const all = await texts(page);
  const green = all.filter(({ rgb: [r, g, b] }) => g > r + 25 && g > b + 25);
  assert(green.length === 0, `green text: ${green.map((t) => `"${t.text}" rgb(${t.rgb.join(",")})`).join("; ")}`);
  const loud = all.filter(({ rgb }) => Math.max(...rgb) - Math.min(...rgb) > 60);
  assert(loud.length === 0, `coloured text: ${loud.map((t) => `"${t.text}" rgb(${t.rgb.join(",")})`).join("; ")}`);
  return `${all.length} texts, all grey or the theme's`;
});

await check("each pane picks its scope: the parade and the histogram (luma filled, red, green and blue as lines) come from the same read as the waveform", async () => {
  const before = (await asked(page)).length;
  let last = (await shown(page, ["waveform", "vectorscope"])).panes[0].src;
  for (const k of ["parade", "histogram", "waveform"]) {
    await pick(page, 0, k);
    const s = (await shown(page, [k, "vectorscope"])).panes[0];
    assert(s.kind === k && s.alt.startsWith(NAMES[k]), `pane 1 shows ${s.kind} (${s.alt}) for ${k}`);
    assert(s.src !== last, `the ${k} is the same picture as the scope before it`);
    if (k === "parade") assert(s.labels.join(",") === "0,20,40,60,80,100,R,G,B" && s.lines === 13, `the parade's scale: ${s.labels.join(",")}, ${s.lines} lines`);
    if (k === "histogram") {
      assert(s.levels.map((l) => l.name).join(",") === "luma,red,green,blue", `the histogram draws ${s.levels.map((l) => l.name).join(", ")}`);
      const [luma, ...rgb] = s.levels;
      assert(luma.fill > 0.1 && luma.fill < 0.5 && rgb.every((l) => l.fill === 0), `fills: luma ${luma.fill}, ${rgb.map((l) => `${l.name} ${l.fill}`).join(", ")}`);
      assert(s.levels.every((l) => l.points >= 256), `points: ${s.levels.map((l) => l.points).join(", ")}`);
    }
    await pane(page, 0).screenshot({ path: join(SHOTS, `scopes-${THEME}-${k}.png`) });
    last = s.src;
  }
  const reads = (await asked(page)).length - before;
  assert(reads === 0, `changing the first pane's scope read the frame ${reads} more time(s)`);
  return "waveform > parade > histogram > waveform, no new read";
});

await check("one, two or three: the dock narrows and widens with its panes; the arrow keys move the choice and the focus", async () => {
  const two = (await shown(page, ["waveform", "vectorscope"])).dock[0];
  await count(page, 1);
  const one = await shown(page, ["waveform"]);
  await dock(page).screenshot({ path: join(SHOTS, `scopes-${THEME}-one.png`) });
  await count(page, 3);
  const three = await shown(page, ["waveform", "vectorscope", "parade"]);
  await dock(page).screenshot({ path: join(SHOTS, `scopes-${THEME}-three.png`) });
  assert(one.dock[0] < two && two < three.dock[0], `dock widths: one ${one.dock[0]}, two ${two}, three ${three.dock[0]} px`);
  for (const p of three.panes) if (p.natural) assert(fits(p) || p.kind === "vectorscope", `the ${p.kind} is ${p.natural.join("x")}, shown in ${p.device.join("x")}`);
  const radio = (n) => dock(page).locator(`[role="radio"][data-count="${n}"]`);
  await radio(3).focus();
  await page.keyboard.press("ArrowRight");
  assert((await radio(1).getAttribute("aria-checked")) === "true" && (await radio(1).evaluate((e) => e === document.activeElement)), "ArrowRight from 3 didn't go round to 1 with the focus");
  await page.keyboard.press("ArrowRight");
  assert((await radio(2).getAttribute("aria-checked")) === "true", "ArrowRight from 1 didn't pick 2");
  const tabs = await dock(page).locator('[role="radio"]').evaluateAll((rs) => rs.map((r) => r.tabIndex));
  assert(tabs.filter((t) => t === 0).length === 1, `${tabs.filter((t) => t === 0).length} radios in the tab order, not one`);
  await shown(page, ["waveform", "vectorscope"]);
  return `docks ${one.dock[0]} / ${two} / ${three.dock[0]} px`;
});

await check("2×: the vectorscope is read at twice its square and shows the middle half of the circle, its names still outside; the trace brightness is the picture's", async () => {
  const before = await shown(page, ["waveform", "vectorscope"]);
  await pane(page, 1).locator("button.sc-tb").click();
  await page.waitForFunction(() => document.querySelector('[data-dock="scopes"] [data-pane="1"] img')?.naturalWidth > 0 && (window.__rwScopesAsked ?? []).at(-1)?.size?.vector > 0, null, { timeout: 10000 });
  await page.waitForFunction((w) => document.querySelector('[data-dock="scopes"] [data-pane="1"] img')?.naturalWidth >= w * 1.9, before.panes[1].natural[0], { timeout: 10000 });
  const z = (await shown(page, ["waveform", "vectorscope"])).panes[1];
  assert((await pane(page, 1).locator("button.sc-tb").getAttribute("aria-pressed")) === "true", "2× isn't pressed");
  assert(Math.abs(z.natural[0] - 2 * before.panes[1].natural[0]) <= 2, `zoomed, the vectorscope is ${z.natural[0]} px for a ${before.panes[1].natural[0]} px square`);
  assert(Math.abs(z.device[0] - z.natural[0]) <= 2 && Math.abs(z.clip[0] - before.panes[1].natural[0]) <= 2, `shown at ${z.device[0]} device px in a ${z.clip[0]} px square`);
  for (const m of z.marks) assert(m.out >= 4 && m.inside, `zoomed, ${m.name} is ${m.out.toFixed(1)} px from the circle, inside the pane: ${m.inside}`);
  await pane(page, 1).screenshot({ path: join(SHOTS, `scopes-${THEME}-vectorscope-2x.png`) });
  // Brighter: the trace's own filter, no new read.
  const n = (await asked(page)).length;
  const slider = pane(page, 0).locator('input[type="range"]');
  await slider.focus();
  for (let i = 0; i < 4; i++) await page.keyboard.press("ArrowRight");
  const b = await shown(page, ["waveform", "vectorscope"]);
  assert(b.panes[0].filter === "brightness(2)", `four steps up, the waveform's filter is "${b.panes[0].filter}"`);
  assert((await asked(page)).length === n, "brightness read the frame again");
  return `2×: ${z.natural[0]} px picture in a ${z.clip[0]} px square; brightness 2 on the waveform`;
});

await check("the choices are kept: after loading again the dock shows two panes, the vectorscope at 2× and the waveform at brightness 2", async () => {
  await page.reload();
  await page.waitForSelector('[data-dock="scopes"] [data-pane="1"]', { timeout: 30000 });
  await fileOnly(page);
  const s = await shown(page, ["waveform", "vectorscope"]);
  assert((await pane(page, 1).locator("button.sc-tb").getAttribute("aria-pressed")) === "true", "2× wasn't kept");
  assert(s.panes[0].filter === "brightness(2)", `the brightness wasn't kept: "${s.panes[0].filter}"`);
  // Back to the defaults for the next checks.
  await pane(page, 1).locator("button.sc-tb").click();
  await pane(page, 0).locator('input[type="range"]').dblclick();
  return await page.evaluate(() => localStorage.getItem("rw.scopes"));
});

await check("on a 1x screen the pictures are read at the CSS size, at 2x at twice it", async () => {
  const out = [];
  for (const dpr of [1, 2]) {
    const p = await open({ dpr });
    const s = await shown(p, ["waveform", "vectorscope"]);
    const [w, v] = s.panes;
    assert(fits(w) && fits(v), `at ${dpr}x: waveform ${w.natural.join("x")} in ${w.device.join("x")}, vectorscope ${v.natural.join("x")} in ${v.device.join("x")}`);
    assert(Math.abs(w.natural[0] - dpr * w.css[0]) <= 1, `at ${dpr}x a ${Math.round(w.css[0])} CSS px waveform got ${w.natural[0]} px`);
    out.push(`${dpr}x: ${w.natural.join("x")}`);
    await p.context().close();
  }
  return out.join("; ");
});

await check("a window laid out by 0.8.x (Look open, no Scopes dock) gets the Scopes dock beside Look, and the 0.8.x scope goes first", async () => {
  const old = { theme: THEME, view: "studio", mode: "manual", onboarded: true, rowOrder: ["scenes", "contents", "effects", "mixer", "look", "export", "assets", "transcript", "jobs", "recorder", "accounts"], open: { auto: ["director"], manual: ["director", "mixer", "look", "export"] } };
  const context = await browser.newContext({ viewport: { width: 1707, height: 1066 } });
  const p = await context.newPage();
  p.on("pageerror", (e) => errors.push(String(e)));
  await p.route("**/preview-clip.mp4", serveClip);
  await p.addInitScript((old) => {
    if (sessionStorage.getItem("rw-test-loaded")) return;
    sessionStorage.setItem("rw-test-loaded", "1");
    localStorage.setItem("reelwright.window.v1", JSON.stringify(old));
    localStorage.removeItem("rw.scopes");
    localStorage.setItem("rw.scope", "parade");
  }, old);
  await p.goto(URL0 + "?clip=1&chats=1");
  await p.waitForSelector('[data-dock="scopes"]', { timeout: 30000 });
  await fileOnly(p);
  const order = await p.evaluate(() => [...document.querySelectorAll(".dockrow > [data-dock]")].map((d) => d.dataset.dock));
  assert(order.join(",") === "mixer,look,scopes,export", `the row is ${order.join(", ")}`);
  const s = await shown(p, ["parade", "waveform"]);
  // Closed, it stays closed: the next load doesn't open it again.
  await dock(p).locator(".dh button[aria-label^='Close Scopes']").click();
  await p.reload();
  await p.waitForSelector('[data-dock="look"]', { timeout: 30000 });
  const again = await p.locator('[data-dock="scopes"]').count();
  await context.close();
  assert(again === 0, "closed, the Scopes dock opened again on the next load");
  return `${order.join(" | ")}; panes ${s.panes.map((x) => x.kind).join(", ")}`;
});

await check("Look has no scopes of its own: its Show scopes opens the Scopes dock", async () => {
  assert((await page.locator('[data-dock="look"] [data-group="scopes"]').count()) === 0, "Look still has a Scopes group");
  await dock(page).locator(".dh button[aria-label^='Close Scopes']").click();
  const button = page.locator('[data-dock="look"] .pp-scopes-link button');
  await button.scrollIntoViewIfNeeded();
  assert((await button.innerText()).trim() === "Show scopes", `Look offers "${await button.innerText()}"`);
  await button.click();
  await shown(page, ["waveform", "vectorscope"]);
  assert((await page.locator('[data-dock="look"] .pp-scopes-link').count()) === 0, "Show scopes stays with the dock open");
  return "Show scopes > the dock, beside Look";
});

await check("the dock's width settles: no change over two seconds once read", async () => {
  await shown(page, ["waveform", "vectorscope"]);
  const widths = [];
  for (let i = 0; i < 8; i++) {
    widths.push(await dock(page).evaluate((d) => d.getBoundingClientRect().width));
    await page.waitForTimeout(250);
  }
  assert(new Set(widths).size === 1, `the dock's width moved: ${widths.join(", ")}`);
  return `${widths[0]} px`;
});

await check("the film's chat opens the Scopes dock and picks its views in edit/view.json (a scope it doesn't know passed over, a brightness clamped); the user's own changes are written there for it to read; opening a film writes nothing", async () => {
  const file = () => page.evaluate(() => window.__rwPreview.viewFile());
  const fresh = await open();
  await shown(fresh, ["waveform", "vectorscope"]);
  await fresh.waitForTimeout(1200);
  const untouched = await fresh.evaluate(() => window.__rwPreview.viewFile());
  await fresh.context().close();
  assert(untouched === null, `opening the film wrote ${JSON.stringify(untouched)}`);
  // Closed by hand: written for the chat.
  await dock(page).locator(".dh button[aria-label^='Close Scopes']").click();
  await page.waitForFunction(() => window.__rwPreview.viewFile()?.scopes?.open === false, null, { timeout: 5000 });
  // The chat asks for three: the histogram, the vectorscope at 2x (brightness 9: brought to 4), and a scope it made up.
  await page.evaluate(() => window.__rwPreview.chatWritesView({ scopes: { open: true, count: 3, panes: [{ kind: "histogram" }, { kind: "vectorscope", zoom: true, brightness: 9 }, { kind: "rainbow", brightness: 2 }] } }));
  await shown(page, ["histogram", "vectorscope", "parade"]);
  await page.waitForFunction(() => document.querySelector('[data-dock="scopes"] [data-pane="1"] button.sc-tb')?.getAttribute("aria-pressed") === "true", null, { timeout: 5000 });
  const filters = await dock(page).locator("[data-pane] img[data-scope-picture]").evaluateAll((imgs) => imgs.map((i) => `${i.dataset.scopePicture} ${i.style.filter}`));
  assert(filters.join("; ") === "vectorscope brightness(4); parade brightness(2)", `the pictures' brightness: ${filters.join("; ")}`);
  await dock(page).screenshot({ path: join(SHOTS, `scopes-${THEME}-chat-view.png`) });
  // What the dock shows is written back, whole.
  await page.waitForFunction(() => window.__rwPreview.viewFile()?.scopes?.panes?.[1]?.brightness === 4, null, { timeout: 5000 });
  const back = await file();
  const want = { scopes: { open: true, count: 3, panes: [{ kind: "histogram", brightness: 1, zoom: false }, { kind: "vectorscope", brightness: 4, zoom: true }, { kind: "parade", brightness: 2, zoom: false }] } };
  assert(JSON.stringify(back) === JSON.stringify(want), `the file holds ${JSON.stringify(back)}`);
  // The user picks the waveform in the first pane: written for the chat to read.
  await pick(page, 0, "waveform");
  await page.waitForFunction(() => window.__rwPreview.viewFile()?.scopes?.panes?.[0]?.kind === "waveform", null, { timeout: 5000 });
  // The chat closes the dock.
  await page.evaluate(() => window.__rwPreview.chatWritesView({ scopes: { open: false } }));
  await page.waitForFunction(() => !document.querySelector('[data-dock="scopes"]'), null, { timeout: 5000 });
  // Written back whole once it settles: the closed dock, with the user's scopes kept.
  await page.waitForFunction(() => window.__rwPreview.viewFile()?.scopes?.count !== undefined, null, { timeout: 5000 });
  const kept = await file();
  assert(kept.scopes.count === 3 && kept.scopes.panes[0].kind === "waveform" && kept.scopes.open === false, `after the chat closed it, the file holds ${JSON.stringify(kept)}`);
  return `chat: histogram | vectorscope 2x, brightness 4 | parade, brightness 2; written back; user's waveform written; chat closed it`;
});

await check("each film shows its own view file when it opens: the scopes its chat set come back with it, another film keeps its own, and opening a film writes nothing", async () => {
  // Which scopes the dock is set to: its panes' where the film has its own clip in the player. A film with
  // none shows no panes ("Play a clip…"), so there the choice the dock keeps (rw.scopes, saved as it changes).
  const kinds = (n) =>
    page.waitForFunction(
      (n) => {
        const panes = [...document.querySelectorAll('[data-dock="scopes"] [data-pane]')].map((e) => e.dataset.scope);
        if (panes.length || !document.querySelector('[data-dock="scopes"] .sc-empty')) return panes.join(" ") === n;
        const kept = JSON.parse(localStorage.getItem("rw.scopes") ?? "null");
        return !!kept && kept.panes.slice(0, kept.count).map((p) => p.kind).join(" ") === n;
      },
      n,
      { timeout: 8000 },
    );
  const here = (await page.locator(".wt-film b").textContent()).trim();
  const other = here === "Front Desk Tour" ? "Shelf Reset Basics" : "Front Desk Tour";
  const toFilm = async (name) => {
    await page.locator(".nv2-f", { has: page.locator(".nv2-name", { hasText: name }) }).locator(".nv2-name").click();
    await page.waitForFunction((n) => document.querySelector(".wt-film b")?.textContent === n, name, { timeout: 5000 });
  };
  // This film's chat asks for three scopes, the histogram first; it's shown and written back whole.
  await page.evaluate(() => window.__rwPreview.chatWritesView({ scopes: { open: true, count: 3, panes: [{ kind: "histogram" }, { kind: "vectorscope" }, { kind: "parade" }] } }));
  await kinds("histogram vectorscope parade");
  await page.waitForFunction(() => window.__rwPreview.viewFile()?.scopes?.panes?.[0]?.brightness !== undefined && window.__rwPreview.viewFile()?.scopes?.count === 3, null, { timeout: 5000 });
  const mine = JSON.stringify(await page.evaluate(() => window.__rwPreview.viewFile()));
  // Another film, with no view file of its own: the scopes stay as they are; the user picks one there.
  await toFilm(other);
  await kinds("histogram vectorscope parade");
  await page.waitForTimeout(800);
  const opened = await page.evaluate(() => window.__rwPreview.viewFile());
  await count(page, 1);
  await kinds("histogram");
  await page.waitForFunction(() => window.__rwPreview.viewFile()?.scopes?.count === 1, null, { timeout: 5000 });
  // Back: this film's own three scopes, its file untouched by the opening.
  await toFilm(here);
  await kinds("histogram vectorscope parade");
  await page.waitForTimeout(1200);
  const back = JSON.stringify(await page.evaluate(() => window.__rwPreview.viewFile()));
  await dock(page).screenshot({ path: join(SHOTS, `scopes-${THEME}-film-view.png`) });
  // And the other film's one.
  await toFilm(other);
  await kinds("histogram");
  assert(opened === null, `opening ${other} wrote its view file: ${JSON.stringify(opened)}`);
  assert(back === mine, `${here}'s file changed on opening it: ${back} (was ${mine})`);
  return `${here}: three, as its chat set them; ${other}: one, as its user left it; no file written on opening`;
});

await check("another film opened: with no clip of its own in the player, the dock says so and reads nothing of the last film's", async () => {
  // From the film whose clip is in the player (the checks before leave another film open).
  const first = "Shelf Reset Basics";
  if ((await page.locator(".wt-film b").textContent()).trim() !== first) {
    await page.locator(".nv2-name", { hasText: first }).first().click();
    await page.waitForFunction((f) => document.querySelector(".wt-film b")?.textContent === f, first, { timeout: 5000 });
  }
  await page.waitForSelector('[data-dock="scopes"] [data-pane] [data-scope-picture]', { timeout: 20000 });
  const n = (await asked(page)).length;
  const other = "Front Desk Tour";
  await page.locator(".nv2-name", { hasText: other }).first().click();
  await page.waitForFunction((f) => document.querySelector(".wt-film b")?.textContent === f, other, { timeout: 5000 });
  await page.waitForTimeout(3000);
  const wrong = (await asked(page)).slice(n).filter((x) => !String(x.film).endsWith(other));
  assert(wrong.length === 0, `in ${other} the dock read the last film's clip ${wrong.length} time(s): ${wrong.map((x) => `${x.file} @${x.at}`).join("; ")}`);
  const d = await dock(page).evaluate((d) => ({ empty: d.querySelector(".sc-empty")?.textContent ?? null, panes: d.querySelectorAll("[data-pane]").length, sub: d.querySelector(".dh .sub")?.textContent }));
  assert(d.empty && d.panes === 0, `in ${other} the dock shows ${d.panes} blank pane(s) and says "${d.sub}"`);
  await page.screenshot({ path: join(SHOTS, `scopes-${THEME}-other-film.png`) });
  return `"${d.empty}"`;
});

/* ------------------------------------------------------------ live while playing */

/** What the dock's pictures are now: element, live or not, and scope. */
const livePictures = (p) => p.evaluate(() => [...document.querySelectorAll('[data-dock="scopes"] [data-scope-picture]')].map((e) => `${e.tagName.toLowerCase()}${e.hasAttribute("data-live") ? " live" : ""} ${e.dataset.scopePicture}`));
/** The live waveform's trace: how bright it is in all, and how high its weight sits (0 top, 1 bottom). */
const liveTrace = (p, kind = "waveform") =>
  p.evaluate((kind) => {
    const c = document.querySelector(`[data-dock="scopes"] canvas[data-live][data-scope-picture="${kind}"]`);
    if (!c) return null;
    const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
    let sum = 0;
    let rows = 0;
    for (let i = 0; i < d.length; i += 4) {
      const v = d[i] + d[i + 1] + d[i + 2];
      sum += v;
      rows += v * Math.floor(i / 4 / c.width);
    }
    return { sum, at: sum ? rows / sum / c.height : 0 };
  }, kind);
/** The live vectorscope's trace: where its weight sits, across (Cb, 0 left) and down (Cr, 0 top). */
const liveHue = (p) =>
  p.evaluate(() => {
    const c = document.querySelector('[data-dock="scopes"] canvas[data-live][data-scope-picture="vectorscope"]');
    if (!c) return null;
    const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
    let [sum, x, y] = [0, 0, 0];
    for (let i = 0; i < d.length; i += 4) {
      const v = d[i] + d[i + 1] + d[i + 2];
      sum += v;
      x += v * ((i / 4) % c.width);
      y += v * Math.floor(i / 4 / c.width);
    }
    return sum ? { x: x / sum / c.width, y: y / sum / c.height } : null;
  });
/** How often the live waveform is drawn anew, watched on each of the page's frames for `ms` (by the
 *  page's own clock, so a busy machine slows the reads, not the count). */
const liveRate = (p, ms = 3000) =>
  p.evaluate(
    (ms) =>
      new Promise((done) => {
        const sum = () => {
          const c = document.querySelector('[data-dock="scopes"] canvas[data-live][data-scope-picture="waveform"]');
          if (!c) return -1;
          const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
          let s = 0;
          for (let i = 0; i < d.length; i += 4) s += d[i] * ((i >> 2) % 97);
          return s;
        };
        let last = sum();
        let n = 0;
        const t0 = performance.now();
        const step = () => {
          const s = sum();
          if (s !== last) [n, last] = [n + 1, s];
          if (performance.now() - t0 < ms) requestAnimationFrame(step);
          else done({ n, secs: (performance.now() - t0) / 1000 });
        };
        requestAnimationFrame(step);
      }),
    ms,
  );
const headOf = (p) => p.evaluate(() => document.querySelector('[data-dock="scopes"] .dh')?.textContent ?? "");
const playOn = (p) => p.locator('button.playb[aria-label="Play"]').click();
const playOff = (p) => p.locator('button.playb[aria-label="Pause"]').click();

await check("while the clip plays the scopes are live: drawn from the player's own frame about four times a second, with its live look, not dimmed and with no ffmpeg read; when it stops ffmpeg's exact read takes over", async () => {
  const p = await open();
  await shown(p, ["waveform", "vectorscope"]);
  const before = (await asked(p)).length;
  await playOn(p);
  await p.waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] canvas[data-live]').length === 2, null, { timeout: 5000 });
  const live = await livePictures(p);
  const said = await headOf(p);
  // How often the trace is drawn anew: the clip moves every frame, so each read is a new trace.
  const rate = await liveRate(p);
  const dim = await p.evaluate(() => getComputedStyle(document.querySelector('[data-dock="scopes"] .sc-plot')).opacity);
  const slide = (name, v) =>
    p.locator('[data-dock="look"] label.fsl', { has: p.locator(".fsl-l", { hasText: new RegExp(`^${name}$`) }) }).locator("input").evaluate((el, v) => {
      el.value = String(v);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }, v);
  // The look as the player shows it: Exposure up (a CSS filter) lifts the trace.
  const low = await liveTrace(p);
  await slide("Exposure", 0.8);
  await p.waitForTimeout(800);
  const high = await liveTrace(p);
  // Warmth is the player's SVG filter (url(#rw-warm)): from cool to warm, red up and blue down
  // moves the vectorscope's weight towards red, left (less Cb) and up (more Cr).
  await slide("Warmth", -1);
  await p.waitForTimeout(800);
  const cool = await liveHue(p);
  await slide("Warmth", 1);
  await p.waitForTimeout(800);
  const warm = await liveHue(p);
  await dock(p).screenshot({ path: join(SHOTS, `scopes-${THEME}-live.png`) });
  const during = (await asked(p)).length;
  await playOff(p);
  await p.waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] img[data-scope-picture]').length === 2 && !document.querySelector('[data-dock="scopes"] canvas[data-live]'), null, { timeout: 8000 });
  const after = (await asked(p)).length;
  const exact = await headOf(p);
  await p.context().close();
  assert(live.join(", ") === "canvas live waveform, canvas live vectorscope", `while playing the panes show ${live.join(", ")}`);
  assert(said.includes("Live: the picture in the player"), `the dock says "${said}"`);
  assert(dim === "1", `the live pictures are dimmed (${dim})`);
  const perSec = rate.n / rate.secs;
  assert(perSec >= 2.5 && perSec <= 4.7, `the trace was drawn anew ${rate.n} times in ${rate.secs.toFixed(1)} s (about four a second wanted)`);
  assert(high.at < low.at - 0.02, `Exposure +0.8 didn't lift the trace: its weight sat at ${low.at.toFixed(3)}, then ${high.at.toFixed(3)}`);
  assert(cool && warm && warm.x < cool.x - 0.03 && cool.x - warm.x + cool.y - warm.y > 0.04, `Warmth -1 to +1 didn't move the vectorscope towards red: ${JSON.stringify(cool)} then ${JSON.stringify(warm)}`);
  assert(during === before, `ffmpeg was asked ${during - before} time(s) while playing`);
  assert(after === during + 1 && exact.includes("The clip in the player, with its look"), `stopped: ${after - during} read(s), "${exact}"`);
  return `${live.join(", ")}; ${rate.n} reads in ${rate.secs.toFixed(1)} s; Exposure +0.8 lifted the trace's weight ${low.at.toFixed(3)} > ${high.at.toFixed(3)}; Warmth -1 to +1 moved the vectorscope's weight (${cool.x.toFixed(3)}, ${cool.y.toFixed(3)}) > (${warm.x.toFixed(3)}, ${warm.y.toFixed(3)}); no ffmpeg read while playing, one when stopped`;
});

await check("closed while the clip plays and opened again once it stops: no live picture is left over from before; the frame at the playhead is read", async () => {
  const p = await open();
  await shown(p, ["waveform", "vectorscope"]);
  await playOn(p);
  await p.waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] canvas[data-live]').length === 2, null, { timeout: 5000 });
  await dock(p).locator(".dh button[aria-label^='Close Scopes']").click();
  await p.waitForTimeout(600);
  await playOff(p);
  const n = (await asked(p)).length;
  await p.locator('[data-dock="look"] .pp-scopes-link button').click();
  // As soon as its panes are laid out, before the read at the playhead is in.
  const at = await p.evaluate(
    () =>
      new Promise((done) => {
        const look = () => {
          const d = document.querySelector('[data-dock="scopes"]');
          if (!d?.querySelector("[data-pane] .sc-plot svg")) return requestAnimationFrame(look);
          done({ live: d.querySelectorAll("canvas[data-live]").length, waiting: d.querySelector(".sc-wait")?.textContent ?? null, sub: d.querySelector(".dh .sub")?.textContent ?? "" });
        };
        look();
      }),
  );
  await p.waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] img[data-scope-picture]').length === 2, null, { timeout: 8000 });
  const reads = (await asked(p)).length - n;
  await p.context().close();
  assert(at.live === 0, `opened again, the dock showed ${at.live} live picture(s) from before it closed (it says "${at.sub}")`);
  assert(reads === 1, `${reads} read(s) of the frame at the playhead`);
  return `opened again: "${at.waiting}", then the read at the playhead`;
});

await check("the player's media from another origin, as the app's own media links are: named back, the scopes are live; naming another page, the player still plays (it asks again without) and the scopes say they update when it stops", async () => {
  const q = "?clip=1&chats=1&mediaorigin=http://media.test";
  const run = async (allow) => {
    const p = await open({ query: q, clipHeaders: { "access-control-allow-origin": allow } });
    await p.waitForFunction(() => document.querySelector("video")?.readyState >= 2, null, { timeout: 10000 });
    await playOn(p);
    await p.waitForTimeout(1500);
    const got = await p.evaluate(() => {
      const v = document.querySelector("video");
      return { src: v.currentSrc, cors: v.getAttribute("crossorigin"), t: v.currentTime, paused: v.paused, live: document.querySelectorAll('[data-dock="scopes"] canvas[data-live]').length };
    });
    got.sub = await headOf(p);
    await p.waitForTimeout(500);
    got.later = await p.evaluate(() => document.querySelector("video").currentTime);
    if (allow !== URL0.replace(/\/$/, "")) await dock(p).screenshot({ path: join(SHOTS, `scopes-${THEME}-refused.png`) });
    await p.context().close();
    return got;
  };
  const named = await run(URL0.replace(/\/$/, ""));
  const other = await run("http://elsewhere.example");
  assert(named.src.startsWith("http://media.test/") && named.cors === "anonymous" && named.live === 2 && named.sub.includes("Live"), `named back: ${JSON.stringify(named)}`);
  assert(other.src.startsWith("http://media.test/") && other.cors === null && !other.paused && other.later > other.t, `naming another page, the player: ${JSON.stringify(other)}`);
  assert(other.live === 0 && other.sub.includes("Updates when the player stops"), `naming another page, the scopes: ${JSON.stringify(other)}`);
  return `named: live, ${named.live} panes; another page: played on without CORS (${other.t.toFixed(2)} s, then ${other.later.toFixed(2)} s), "Updates when the player stops"`;
});

await check("after a clip that wouldn't load with CORS, the next clip is asked for with it again and the scopes are live on it: one refusal doesn't end live scopes for the session", async () => {
  const origin = URL0.replace(/\/$/, "");
  const p = await open({ query: "?clip=1&chats=1&mediaorigin=http://media.test", clipHeaders: { "access-control-allow-origin": "http://elsewhere.example" } });
  // The next clip is another link to media that names this page.
  await p.route("**/preview-clip.mp4?v=2", (r) => serveClip(r, null, { "access-control-allow-origin": origin }));
  await p.waitForFunction(() => document.querySelector("video")?.readyState >= 2, null, { timeout: 10000 });
  await playOn(p);
  await p.waitForFunction(() => /Updates when the player stops/.test(document.querySelector('[data-dock="scopes"] .dh')?.textContent ?? ""), null, { timeout: 5000 });
  await playOff(p);
  const first = await p.evaluate(() => document.querySelector("video").getAttribute("crossorigin"));
  await p.evaluate(async () => {
    // The page's own copy of the module (after an edit the dev server names it with a ?t=).
    const url = performance.getEntriesByType("resource").map((e) => e.name).find((n) => n.includes("/src/studio/player-state.ts")) ?? "/src/studio/player-state.ts";
    const m = await import(url);
    m.setSessionClip({ ...m.sessionClip(), url: "http://media.test/preview-clip.mp4?v=2" });
    m.refreshSource();
  });
  await p.waitForFunction(() => { const v = document.querySelector("video"); return v?.src.endsWith("?v=2") && v.readyState >= 2; }, null, { timeout: 10000 });
  const next = await p.evaluate(() => document.querySelector("video").getAttribute("crossorigin"));
  await playOn(p);
  const live = await p
    .waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] canvas[data-live]').length === 2, null, { timeout: 5000 })
    .then(() => true)
    .catch(() => false);
  const said = await headOf(p);
  await p.context().close();
  assert(first === null, `the first clip was still asked for with CORS (${first})`);
  assert(next === "anonymous", `the next clip was asked for with crossorigin ${next}`);
  assert(live && said.includes("Live: the picture in the player"), `on the next clip the dock says "${said}" (live pictures: ${live})`);
  return `first: without CORS, "Updates when the player stops"; next: crossorigin ${next}, live`;
});

/* ------------------------------------------------------------ on the Edit's preview */

const EDIT_LAYOUT = { theme: THEME, view: "studio", mode: "manual", onboarded: true, rowHeight: 246, panes: { studio: { edit: 380, row: 246 } }, open: { auto: ["director", "edit"], manual: ["edit", "look", "scopes", "mixer"] } };
// ?stems=0: a preview made before 0.9.2, so the live volume below is 0.9.0's (with stems, the
// player plays every clip's level live: tests/livesound.e2e.mjs).
const ed = await open({ layout: EDIT_LAYOUT, query: "?stems=0", ready: '[data-item="clip-1"]' });
const tlOf = () => ed.evaluate(() => window.__rwPreview.timeline());
const item = (tl, id) => tl.tracks.flatMap((t) => t.items).find((i) => i.id === id);
const player = ed.locator("video").first();
const now = () => player.evaluate((v) => v.currentTime);
async function boxOf(sel) {
  const b = await ed.locator(sel).first().boundingBox();
  assert(b, `${sel} is not on screen`);
  return b;
}
async function selectClip(id) {
  const b = await boxOf(`[data-item="${id}"]`);
  await ed.mouse.click(b.x + b.width / 2, b.y + b.height - 8);
}
/** The preview starts playing once made: Pause, as a hand would, and wait for the player to stop. */
async function pause() {
  await ed.waitForFunction(() => { const v = document.querySelector("video"); return v && v.readyState >= 2; }, null, { timeout: 8000 });
  await ed.waitForTimeout(300);
  const b = ed.locator('button.playb[aria-label="Pause"]');
  if (await b.count()) await b.click();
  await ed.waitForFunction(() => document.querySelector("video")?.paused, null, { timeout: 3000 });
}
async function seekClip(id, at = 0.5) {
  await pause();
  const c = await boxOf(`[data-item="${id}"]`);
  const ruler = await boxOf(".edruler");
  await ed.mouse.click(c.x + c.width * at, ruler.y + ruler.height / 2);
  await ed.waitForTimeout(250);
}
/** The next scope read for `file`, once the dock has asked for it. */
async function readOf(file) {
  await ed.waitForFunction((f) => (window.__rwScopesAsked ?? []).at(-1)?.file === f, file, { timeout: 10000 }).catch(async () => {
    const seen = await ed.evaluate(() => ({ asked: (window.__rwScopesAsked ?? []).map((a) => `${a.file} @${a.at.toFixed(2)}`), t: document.querySelector("video")?.currentTime, sub: document.querySelector('[data-dock="scopes"] .dh .sub')?.textContent }));
    throw new Error(`no read of ${file}: ${JSON.stringify(seen)}`);
  });
  return (await ed.evaluate(() => structuredClone(window.__rwScopesAsked))).at(-1);
}
const sub = () => ed.locator('[data-dock="scopes"] .dh .sub').innerText();
const volume = ed.locator('[data-session-mixer] input[aria-label="Volume"]');
async function stepVolume(key, n) {
  await volume.focus();
  for (let i = 0; i < n; i++) await ed.keyboard.press(key);
  await ed.waitForTimeout(150);
}
const soundWhy = async () => ((await ed.locator("[data-session-mixer] [data-sound-why]").count()) ? ed.locator("[data-session-mixer] [data-sound-why]").getAttribute("data-sound-why") : "none");

let previewFile = "";
await check("on the Edit's preview, with the playhead in the Look's clip the scopes read that clip's own file at its time in the file; elsewhere the preview as made, with no look laid on it", async () => {
  await ed.locator(".edhb button", { hasText: "Preview" }).click();
  await ed.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4")), null, { timeout: 8000 });
  const tl = await tlOf();
  const c2 = item(tl, "clip-2");
  await selectClip("clip-2");
  await seekClip("clip-2");
  const a = await readOf(c2.source);
  const t = await now();
  const want = c2.in + (t - c2.at) * (c2.speed || 1);
  assert(Math.abs(a.at - want) < 0.05, `read ${c2.source} at ${a.at.toFixed(3)} s; the playhead at ${t.toFixed(3)} s is ${want.toFixed(3)} s into the file`);
  assert(a.edits && "warmth" in a.edits, `the read of clip-2 carries no look: ${JSON.stringify(a.edits)}`);
  const s2 = await sub();
  assert(s2.endsWith(", with its look") && !s2.startsWith("The edit"), `the dock says "${s2}" in clip-2`);
  await seekClip("clip-1");
  const p = await ed.evaluate(() => (window.__rwScopesAsked ?? []).at(-1));
  await ed.waitForFunction((f) => (window.__rwScopesAsked ?? []).at(-1)?.file !== f, c2.source, { timeout: 10000 });
  const b = (await ed.evaluate(() => structuredClone(window.__rwScopesAsked))).at(-1);
  previewFile = b.file;
  const t1 = await now();
  assert(Math.abs(b.at - t1) < 0.05 && JSON.stringify(b.edits) === "{}", `outside clip-2: read ${b.file} at ${b.at} with ${JSON.stringify(b.edits)}; the playhead is at ${t1}`);
  const s1 = await sub();
  assert(s1 === "The edit's preview", `the dock says "${s1}" outside clip-2`);
  await ed.locator('[data-dock="scopes"]').screenshot({ path: join(SHOTS, `scopes-${THEME}-edit.png`) });
  return `clip-2: ${c2.source} at ${a.at.toFixed(2)} s ("${s2}"); clip-1: the preview at ${b.at.toFixed(2)} s, no look (was ${p?.file === c2.source ? "clip-2" : "?"})`;
});

await check("a Look change to a clip the playhead isn't in moves the paused player into that clip, so the change shows; the scopes follow", async () => {
  const c2 = item(await tlOf(), "clip-2");
  assert((await now()) < c2.at, "the playhead isn't before clip-2");
  const warmth = ed.locator('[data-session-look] label.fsl:has(.fsl-l:text-is("Warmth")) input[type="range"]');
  await warmth.scrollIntoViewIfNeeded();
  await warmth.focus();
  for (let i = 0; i < 5; i++) await ed.keyboard.press("ArrowRight");
  await ed.waitForFunction((at) => { const v = document.querySelector("video"); return v && v.currentTime >= at && v.currentTime < at + 0.3; }, c2.at, { timeout: 5000 });
  const t = await now();
  const a = await readOf(c2.source);
  assert(Math.abs(a.edits.warmth - 0.05) < 1e-6, `the scopes read clip-2 with warmth ${a.edits.warmth}`);
  const filter = await player.evaluate((v) => v.style.filter);
  assert(filter !== "", "the player shows no look on clip-2 after the jump");
  assert(await player.evaluate((v) => v.paused), "the player started playing");
  return `the playhead went to ${t.toFixed(3)} s (clip-2 starts at ${c2.at} s); read warmth ${a.edits.warmth}`;
});

await check("the Look dock opens at its top on another clip: scrolled down to its last group, selecting clip-3 shows Exposure again", async () => {
  const look = ed.locator("[data-session-look]");
  const b = await look.boundingBox();
  await ed.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
  await ed.mouse.wheel(0, 3000);
  await ed.waitForTimeout(250);
  const down = await look.evaluate((el) => el.scrollTop);
  assert(down > 40, `the Look dock didn't scroll (${down} px): too short to test`);
  await selectClip("clip-3");
  await ed.waitForFunction(() => document.querySelector("[data-session-look]")?.scrollTop === 0, null, { timeout: 3000 });
  const top = await ed.locator('[data-session-look] .fsl-l:text-is("Exposure")').evaluate((el) => {
    const r = el.getBoundingClientRect();
    const box = el.closest("[data-session-look]").getBoundingClientRect();
    return r.top >= box.top && r.bottom <= box.bottom;
  });
  assert(top, "Exposure is out of view after selecting clip-3");
  return `scrolled ${down} px, back to 0 on clip-3`;
});

await check("live volume on a preview made before 0.9.2 (no stems): under the music the Mixer says the change is heard once rendered; with the clip alone, turning it down is heard in the player at once, turning it up past the preview is explained", async () => {
  await selectClip("clip-2");
  await seekClip("clip-2");
  await stepVolume("ArrowLeft", 12);
  const mixed = await soundWhy();
  const v0 = await player.evaluate((v) => v.volume);
  assert(mixed === "mixed" && v0 === 1, `under the music: note "${mixed}", player volume ${v0}`);
  // The chat mutes the music track; the preview is made again (with clip-2 at -6 dB).
  const tl = await tlOf();
  tl.tracks.find((t) => t.id === "A2").muted = true;
  await ed.evaluate((tl) => window.__rwPreview.chatWritesTimeline(tl), tl);
  await ed.locator(".edhb button", { hasText: "Preview again" }).click();
  await ed.waitForFunction(() => [...document.querySelectorAll(".edhb button")].some((b) => b.innerText.trim() === "Preview"), null, { timeout: 10000 });
  await ed.waitForTimeout(400);
  await seekClip("clip-2");
  const same = await player.evaluate((v) => v.volume);
  assert(same === 1 && (await soundWhy()) === "none", `as rendered: volume ${same}, note "${await soundWhy()}"`);
  await stepVolume("ArrowLeft", 12);
  const down = await player.evaluate((v) => v.volume);
  assert(Math.abs(down - Math.pow(10, -6 / 20)) < 1e-3, `6 dB down from the preview, the player's volume is ${down}`);
  assert((await soundWhy()) === "none", `turned down alone, the Mixer still notes "${await soundWhy()}"`);
  await seekClip("clip-1");
  const away = await player.evaluate((v) => v.volume);
  assert(away === 1 && (await soundWhy()) === "away", `on clip-1: volume ${away}, note "${await soundWhy()}"`);
  await seekClip("clip-2");
  await stepVolume("ArrowRight", 16);
  const up = await player.evaluate((v) => v.volume);
  const why = await soundWhy();
  const text = await ed.locator("[data-session-mixer] [data-sound-why]").innerText();
  assert(up === 1 && why === "louder", `2 dB past the preview: volume ${up}, note "${why}"`);
  await ed.locator("[data-session-mixer]").screenshot({ path: join(SHOTS, `scopes-${THEME}-mixer-louder.png`) });
  return `mixed: 1; alone -6 dB: ${down.toFixed(3)}; away: 1; +2 dB: 1, "${text}"`;
});

await check("on the Edit's preview, while it plays the scopes are live, drawn from the preview in the player with no ffmpeg read; when it stops the exact read takes over", async () => {
  await seekClip("clip-1", 0.2);
  // The read at the new playhead first: it comes once the playhead has stayed put for a moment.
  let before = -1;
  for (let n = (await asked(ed)).length; n !== before; n = (await asked(ed)).length) {
    before = n;
    await ed.waitForTimeout(700);
  }
  await playOn(ed);
  await ed.waitForFunction(() => document.querySelectorAll('[data-dock="scopes"] canvas[data-live]').length > 0, null, { timeout: 5000 });
  const said = await sub();
  const rate = await liveRate(ed, 2000);
  const during = (await asked(ed)).length;
  await playOff(ed);
  await ed.waitForFunction(() => !document.querySelector('[data-dock="scopes"] canvas[data-live]') && document.querySelector('[data-dock="scopes"] img[data-scope-picture]'), null, { timeout: 8000 });
  const stopped = await sub();
  assert(said === "Live: the picture in the player", `while the preview plays the dock says "${said}"`);
  assert(rate.n / rate.secs >= 2.5, `the trace was drawn anew ${rate.n} times in ${rate.secs.toFixed(1)} s`);
  assert(during === before, `ffmpeg was asked ${during - before} time(s) while the preview played`);
  assert(stopped !== said, `stopped, the dock still says "${stopped}"`);
  return `${rate.n} reads in ${rate.secs.toFixed(1)} s, "${said}"; stopped: "${stopped}"`;
});
await ed.context().close();

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
