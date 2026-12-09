// Headless checks that what the player's stage shows over the picture never overlaps or runs off the stage:
// the scene's name, the running job's chip (or, with no job, the chip saying what plays), a note the Director
// is acting on pinned on the picture, and the note that the edit preview is of an older edit. Driven through
// the browser preview with the stage at its fullest (?publish=1: the film has a video; ?stagebusy=1: long
// scene names and a long acted note at 0:03 starting "Use https://…"), in the light and the dark theme, in the app's
// smallest window (960 x 600, tauri.conf's minimum: a short stage), a 1366 x 768 laptop at 125% (1093 x 614), a
// tall narrow one (960 x 1064, the player a 280 px column) and four larger ones:
//   - the film at 1:48 with a job running: the scene's name, the job chip and note 2's pin;
//   - the edit's preview playing, the chat writes a shorter edit, K stops it at 0:01 or so: the scene's
//     name, the job chip, note 5's pin and the older-edit note, all four at once;
//   - Stop on the job chip takes a real click; the chip saying what plays then takes its place.
// For each: every one of them (and everything inside it) is inside the stage, no two overlap, the scene's
// name keeps at least 100 px (or its whole text), and the chip's Stop and the note's Preview again are on top
// where a click lands; the note's words never run past its edge (a web address breaks, or its one line ends in an
// ellipsis), it shows more than its first word (the address starts on a line that shows), and in a short, narrow
// stage it keeps to one line. The job's words, cut short or not, are whole in its tooltip, which follows them as the
// job gets on; the chip saying what plays gives way to
// the scene's name only past 70% of the row, and its tooltip names what plays. The words on the top row (the job chip, the scene's name, the chip saying what plays) stay
// 4.5:1 (the job's Stop 3:1) over a white frame as over a black one under their backgrounds, none of it red. Before this, in the 280 px column the job chip lay over the scene's name, its finish
// time and Stop ran off the stage's edge, and a pinned note's text ran off the right of the picture.
// A scene named in Hebrew (?stagebusy=rtl), shortened in the 280 px column, keeps its first words, not its last.
// Screenshots of each window go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/stage.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
const CLIP = join(here, "fixtures", "preview-clip.mp4");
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

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });

/** The studio in `theme` at `size`, the Director and the Edit timeline open, the film with a video and the stage at its fullest. */
async function open(theme, size, busy = "1") {
  const ctx = await browser.newContext({ viewport: size });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "auto", open: { auto: ["director", "edit"], manual: ["director", "edit"] }, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview plays every render as /preview-clip.mp4 and the film from its out\film.mp4; app/public carries
  // neither, so both get the 12 s test clip.
  await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.route("**/film.mp4*", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
  await page.goto(`${URL0}?publish=1&stagebusy=${busy}`);
  await page.waitForSelector('[data-item="clip-1"]', { timeout: 30000 });
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}

/** An edit like the preview's own, its first video track holding `n` back-to-back clips over `total` s. */
async function edit(page, n, total) {
  return page.evaluate(([n, total]) => {
    const tl = window.__rwPreview.timeline();
    const clip = tl.tracks.flatMap((t) => t.items).find((i) => i.kind === "clip");
    tl.markers = [];
    for (const t of tl.tracks) t.items = [];
    const v = tl.tracks.find((t) => t.kind === "video");
    for (let k = 0; k < n; k++) v.items.push({ ...structuredClone(clip), id: `c${n}-${k}`, at: (k * total) / n, in: 0, out: total / n, speed: 1 });
    return tl;
  }, [n, total]);
}

/** The stage's overlays: which are there and every way they fail to sit cleanly on the stage. */
const layout = (page) =>
  page.evaluate(() => {
    const stage = document.querySelector(".stage");
    const st = stage.getBoundingClientRect();
    const PARTS = { name: ".stage .ov:not(.srcov)", chip: ".stage .jchip, .stage .srcov", pin: ".stage .onpin", old: "[data-old-preview]" };
    const found = {};
    for (const [k, sel] of Object.entries(PARTS)) {
      const el = document.querySelector(sel);
      if (el && el.getBoundingClientRect().width > 0) found[k] = el;
    }
    const box = (r) => `${Math.round(r.left - st.left)},${Math.round(r.top - st.top)} ${Math.round(r.width)}x${Math.round(r.height)}`;
    const inside = (r, o) => r.left >= o.left - 0.5 && r.right <= o.right + 0.5 && r.top >= o.top - 0.5 && r.bottom <= o.bottom + 0.5;
    const meet = (a, b) => !(a.right <= b.left + 0.5 || a.left >= b.right - 0.5 || a.bottom <= b.top + 0.5 || a.top >= b.bottom - 0.5);
    // Each part's ink: its own box and everything drawn inside it (a label nudged 2 px above the pin's head counts,
    // as does a finish time or a Stop pushed out of the job chip's box).
    const ink = {};
    const bad = [];
    for (const [k, el] of Object.entries(found)) {
      const r = el.getBoundingClientRect();
      let u = { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
      for (const d of el.querySelectorAll("*")) {
        const dr = d.getBoundingClientRect();
        if (dr.width === 0 || dr.height === 0 || getComputedStyle(d).visibility === "hidden") continue;
        if (!inside(dr, st)) bad.push(`${k}'s ${d.tagName.toLowerCase()}${typeof d.className === "string" && d.className ? `.${d.className.split(" ")[0]}` : ""} "${d.textContent.trim().slice(0, 24)}" runs off the stage (${box(dr)})`);
        u = { left: Math.min(u.left, dr.left), top: Math.min(u.top, dr.top), right: Math.max(u.right, dr.right), bottom: Math.max(u.bottom, dr.bottom) };
      }
      u.width = u.right - u.left;
      u.height = u.bottom - u.top;
      ink[k] = u;
      if (!inside(r, st)) bad.push(`${k} runs off the stage (${box(r)} in a ${Math.round(st.width)}x${Math.round(st.height)} stage)`);
    }
    const keys = Object.keys(found);
    for (let i = 0; i < keys.length; i++)
      for (let j = i + 1; j < keys.length; j++) {
        const a = ink[keys[i]];
        const b = ink[keys[j]];
        if (meet(a, b)) bad.push(`${keys[i]} (${box(a)}) overlaps ${keys[j]} (${box(b)})`);
      }
    if (found.name) {
      const n = found.name;
      const w = n.getBoundingClientRect().width;
      const cut = [n, ...n.querySelectorAll("*")].some((e) => e.scrollWidth > e.clientWidth + 1);
      if (w < 100 && cut) bad.push(`the scene's name is squeezed to ${Math.round(w)} px`);
    }
    // A pinned note's words stay inside it: a word too long for a line (a web address) breaks rather than being cut,
    // or the note's one line ends in an ellipsis. And it shows more than its first word: the second starts on a line
    // that shows, rather than the line clamp leaving "Use…".
    const words = found.pin?.querySelector(".t");
    if (words) {
      const cs = getComputedStyle(words);
      const oneLine = cs.whiteSpace === "nowrap" && cs.textOverflow === "ellipsis";
      if (!oneLine && words.scrollWidth > words.clientWidth + 1) bad.push(`the note's words run ${words.scrollWidth - words.clientWidth} px past its edge`);
      const node = [...words.childNodes].find((n) => n.nodeType === 3 && n.textContent.trim());
      const second = node ? node.textContent.search(/\s\S/) + 1 : 0;
      if (node && second > 0) {
        const rg = document.createRange();
        rg.setStart(node, second);
        rg.setEnd(node, second + 1);
        const r = rg.getBoundingClientRect();
        const box = words.getBoundingClientRect();
        if (!(r.top >= box.top - 0.5 && r.bottom <= box.bottom + 0.5 && r.right <= box.right + 0.5))
          bad.push(`the note shows only its first word ("${node.textContent.slice(0, second).trim()}…")`);
      }
    }
    // The buttons on them are on top where a click lands.
    for (const [k, sel] of [["chip", ".jchip .jstop"], ["old", "[data-old-preview] button"]]) {
      const b = found[k] && document.querySelector(sel);
      if (!b) continue;
      const br = b.getBoundingClientRect();
      const hit = document.elementFromPoint(br.x + br.width / 2, br.y + br.height / 2);
      if (!hit || !(hit === b || b.contains(hit))) bad.push(`${sel} is under ${hit ? `${hit.tagName.toLowerCase()}.${hit.className}` : "nothing (off the window)"}`);
    }
    return {
      parts: keys,
      bad,
      boxes: keys.map((k) => `${k} ${box(ink[k])}`).join(", "),
      stage: `${Math.round(st.width)}x${Math.round(st.height)}`,
    };
  });
/**
 * A top-row part's contrast: the words on it (and a Stop on it) against the backgrounds under them, laid over a
 * white frame and over a black one, the worst of each, and whether anything on it is red. `sel` names the part:
 * the job chip, the scene's name or the chip saying what plays.
 */
const partInk = (page, sel) =>
  page.evaluate((sel) => {
    const rgba = (s) => {
      const m = s.match(/rgba?\(([^)]+)\)/);
      const [r, g, b, a = 1] = m ? m[1].split(",").map(Number) : [0, 0, 0, 0];
      return { r, g, b, a };
    };
    const over = (top, under) => ({ r: top.r * top.a + under.r * (1 - top.a), g: top.g * top.a + under.g * (1 - top.a), b: top.b * top.a + under.b * (1 - top.a), a: 1 });
    const lum = (c) => {
      const f = (v) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
      return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b);
    };
    const ratio = (a, b) => {
      const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
      return (x + 0.05) / (y + 0.05);
    };
    const red = (c) => c.a > 0 && c.r > c.g + 40 && c.r > c.b + 40;
    const part = document.querySelector(sel);
    if (!part) return null;
    // What lies under an element inside the part: the part's background and each one down to it, over the frame.
    const under = (el, frame) => {
      const chain = [];
      for (let e = el; e; e = e === part ? null : e.parentElement) chain.unshift(e);
      return chain.reduce((acc, e) => over(rgba(getComputedStyle(e).backgroundColor), acc), frame);
    };
    const worst = (el) =>
      Math.min(...[{ r: 255, g: 255, b: 255, a: 1 }, { r: 0, g: 0, b: 0, a: 1 }].map((frame) => {
        const bg = under(el, frame);
        return ratio(over(rgba(getComputedStyle(el).color), bg), bg);
      }));
    // Every element of the part that holds words of its own (the part itself included).
    const words = [part, ...part.querySelectorAll("*")].filter((e) => [...e.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim()) && e.getBoundingClientRect().width > 0);
    const each = words.map((e) => ({ what: [...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent).join("").trim().slice(0, 24), r: worst(e) }));
    const low = each.reduce((a, b) => (b.r < a.r ? b : a), { what: "", r: Infinity });
    const stop = part.querySelector(".jstop");
    const all = [part, ...part.querySelectorAll("*")];
    return {
      bg: getComputedStyle(part).backgroundColor,
      words: low.r,
      weakest: low.what,
      count: each.length,
      stop: stop ? worst(stop) : null,
      red: all.some((e) => red(rgba(getComputedStyle(e).color)) || red(rgba(getComputedStyle(e).backgroundColor))),
    };
  }, sel);
/** Fails unless the part's words are 4.5:1 (a Stop on it 3:1) over a white and a black frame, and nothing on it is red. */
async function readable(page, sel, what) {
  const k = await partInk(page, sel);
  assert(k && k.count >= 1, `${what} shows no words`);
  assert(k.words >= 4.5, `${what}'s "${k.weakest}" is ${k.words.toFixed(2)}:1 over a white or a black frame (its background ${k.bg})`);
  assert(k.stop === null || k.stop >= 3, `${what}'s Stop is ${k.stop?.toFixed(2)}:1 over a white or a black frame`);
  assert(!k.red, `${what} has red on it`);
  return k;
}

/**
 * The pointer rests on the element `sel` names: the words the app's tooltip shows (shell/native.ts, after 500 ms),
 * or null when none shows, and the element's own words. The pointer comes to it from the window's corner, as a
 * user's would, once the step before has settled, and goes back there.
 */
async function tipOf(page, sel, keep = false) {
  const el = page.locator(sel).first();
  await page.mouse.move(1, 1);
  await page.waitForTimeout(700);
  await el.hover();
  await page.waitForTimeout(800);
  const r = await tipShown(page, sel);
  if (!keep) await page.mouse.move(1, 1);
  return r;
}
/** The tooltip showing now (its words, or null) and the element `sel` names' own words. */
function tipShown(page, sel) {
  return page.evaluate((sel) => {
    const t = document.querySelector('.tip[role="tooltip"]');
    const tr = t && !t.hidden ? t.getBoundingClientRect() : null;
    return {
      tip: tr ? t.textContent : null,
      inside: !!tr && tr.left >= 0 && tr.top >= 0 && tr.right <= innerWidth && tr.bottom <= innerHeight,
      text: document.querySelector(sel)?.textContent.trim() ?? "",
    };
  }, sel);
}

async function clean(page, want, step) {
  const l = await layout(page);
  const missing = want.filter((k) => !l.parts.includes(k));
  assert(!missing.length, `${step}: the stage doesn't show ${missing.join(", ")} (it shows ${l.parts.join(", ") || "nothing"})`);
  assert(!l.bad.length, `${step}, ${l.stage} stage: ${l.bad.join("; ")}`);
  return l;
}

const SIZES = [
  { width: 960, height: 600 }, // the app's smallest window (tauri.conf's minWidth and minHeight)
  { width: 1093, height: 614 }, // a 1366 x 768 laptop at 125%
  { width: 960, height: 1064 },
  { width: 1200, height: 660 },
  { width: 1280, height: 600 },
  { width: 1280, height: 800 },
  { width: 1600, height: 1000 },
];
for (const theme of ["light", "dark"]) {
  for (const size of SIZES) {
    await check(`${theme} ${size.width}x${size.height}: the scene's name, the job chip, a pinned note and the older-edit note sit on the stage without overlapping; Stop and Preview again take real clicks`, async () => {
      const { page, ctx, errors } = await open(theme, size);
      try {
        // The film at 1:48 with a job running: note 2 is pinned on the picture.
        await page.waitForSelector(".stage .frame.vid", { timeout: 10000 });
        await page.waitForSelector(".stage .onpin", { timeout: 10000 });
        await page.waitForSelector(".stage .jchip", { timeout: 10000 });
        const a = await clean(page, ["name", "chip", "pin"], "the film at 1:48");
        // The top row reads over any picture: a white frame or a black one under its backgrounds.
        const k = await readable(page, ".stage .jchip", "the job chip");
        assert(k.count >= 2 && k.stop !== null, `the job chip shows ${k.count} pieces of text${k.stop === null ? " and no Stop" : ""}`);
        const nm = await readable(page, ".stage .ov:not(.srcov)", "the scene's name");
        // The job's words, cut short or not, are whole in its tooltip.
        const jt = await tipOf(page, ".stage .jchip b", true);
        assert(jt.tip === jt.text, `the job chip says "${jt.text}" and resting on it shows ${JSON.stringify(jt.tip)}`);
        assert(jt.inside, "the job chip's tooltip is not whole inside the window");
        // The job gets on while the tooltip is open: it follows the chip's words.
        const next = await page.evaluate(() => window.__rwPreview.jobAdvances());
        await page.waitForFunction((t) => document.querySelector(".stage .jchip b")?.textContent.trim() === t, next, { timeout: 3000 });
        await page.waitForTimeout(200);
        const jt2 = await tipShown(page, ".stage .jchip b");
        assert(jt2.tip === next, `the job got on to "${next}" and its open tooltip still says ${JSON.stringify(jt2.tip)}`);
        await page.mouse.move(1, 1);
        // The edit's preview plays; the chat writes a shorter edit; K stops it before 0:07, so note 5 (0:03) is pinned.
        const own = page.locator(".edhb button", { hasText: /^\s*Preview/ }).first();
        if (await own.isVisible()) await own.click();
        else {
          await page.locator(".edhb button", { hasText: /^More/ }).click({ timeout: 3000 });
          await page.locator(".pop .pr", { hasText: /^\s*Preview/ }).first().click({ timeout: 3000 });
        }
        await page.waitForFunction(() => {
          const v = document.querySelector(".stage video");
          return !!v && !v.paused && v.currentTime > 0.5;
        }, null, { timeout: 20000 });
        await page.evaluate((tl) => window.__rwPreview.chatWritesTimeline(tl), await edit(page, 2, 4));
        await page.waitForSelector("[data-old-preview]", { timeout: 2000 });
        await page.locator(".edtl").focus();
        await page.keyboard.press("k");
        await page.waitForFunction(() => document.querySelector(".stage video")?.paused, null, { timeout: 2000 });
        await page.waitForSelector(".stage .onpin", { timeout: 3000 });
        const b = await clean(page, ["name", "chip", "pin", "old"], "the edit's older preview stopped at 0:0x");
        await page.screenshot({ path: join(SHOTS, `stage-${theme}-${size.width}x${size.height}.png`) });
        // Stop on the job chip: a real click (nothing forced) ends the job, and the chip saying what plays takes its place.
        await page.locator(".jchip .jstop").click({ timeout: 3000 });
        await page.waitForSelector(".stage .jchip", { state: "detached", timeout: 5000 });
        await page.waitForSelector(".stage .srcov", { timeout: 5000 });
        const c = await clean(page, ["name", "chip", "pin", "old"], "after Stop");
        const pl = await readable(page, ".stage .srcov", "the chip saying what plays");
        // The chip saying what plays keeps its words, short as they are (the scene's name gives way first), and its
        // tooltip names the edit's preview, made in this film, not a scene's render.
        const sv = await page.evaluate(() => {
          const e = document.querySelector(".stage .srcov");
          const row = e.parentElement.getBoundingClientRect().width;
          return { text: e.textContent.trim(), cut: e.scrollWidth > e.clientWidth + 1, w: Math.round(e.getBoundingClientRect().width), room: Math.round(row * 0.7) };
        });
        assert(!sv.cut || sv.w >= sv.room - 1, `the chip saying what plays ("${sv.text}") is cut short at ${sv.w} px with ${sv.room} px of the row for it`);
        const st = await tipOf(page, ".stage .srcov");
        assert(/^Made in this film: Edit preview, /.test(st.tip ?? ""), `the chip says "${st.text}" and resting on it shows ${JSON.stringify(st.tip)}`);
        assert(errors.length === 0, errors.join(" | "));
        return `${b.stage} stage; job tooltip "${jt.tip}", then "${jt2.tip}"; "${sv.text}"${sv.cut ? " (cut at 70%)" : " whole"}, its tooltip "${st.tip}"; over white or black: job chip words ${k.words.toFixed(1)}:1, Stop ${k.stop.toFixed(1)}:1, scene's name ${nm.words.toFixed(1)}:1, what plays ${pl.words.toFixed(1)}:1; at 1:48 ${a.boxes}; stopped preview ${b.boxes}; after Stop ${c.boxes}`;
      } finally {
        await ctx.close();
      }
    });
  }
}

// A scene named in Hebrew, which reads right to left: shortened, it loses its last words (on the left), not its first.
const FIRST = "המאפייה";
const LAST = "הקבועים";
for (const theme of ["light", "dark"]) {
  await check(`${theme} 960x1064: a right-to-left scene name, shortened, keeps its first words`, async () => {
    const { page, ctx, errors } = await open(theme, { width: 960, height: 1064 }, "rtl");
    try {
      await page.waitForSelector(".stage .stagetop .scn", { timeout: 10000 });
      const r = await page.evaluate(([first, last]) => {
        const scn = document.querySelector(".stage .stagetop .scn");
        const walk = document.createTreeWalker(scn, NodeFilter.SHOW_TEXT);
        let node = null;
        for (let n = walk.nextNode(); n && !node; n = walk.nextNode()) if (n.textContent.includes(first)) node = n;
        if (!node) return null;
        // The box that cuts the name short: the nearest one, from the name's own up, that hides what runs over.
        let clip = node.parentElement;
        while (clip !== scn && getComputedStyle(clip).overflowX === "visible") clip = clip.parentElement;
        const box = clip.getBoundingClientRect();
        const word = (w) => {
          const i = node.textContent.indexOf(w);
          const rg = document.createRange();
          rg.setStart(node, i);
          rg.setEnd(node, i + w.length);
          const rc = rg.getBoundingClientRect();
          return rc.left >= box.left - 0.5 && rc.right <= box.right + 0.5;
        };
        return { cut: clip.scrollWidth > clip.clientWidth + 1, first: word(first), last: word(last), w: Math.round(box.width) };
      }, [FIRST, LAST]);
      assert(r, "the stage shows no scene named in Hebrew");
      assert(r.cut, `the name fits (${r.w} px), so this shows nothing`);
      await page.locator(".stage .stagetop").screenshot({ path: join(SHOTS, `stage-rtl-${theme}.png`) });
      assert(r.first, `shortened to ${r.w} px, the name lost its first word`);
      assert(!r.last, `shortened to ${r.w} px, the name still shows its last word`);
      assert(errors.length === 0, errors.join(" | "));
      return `shortened to ${r.w} px, it shows its first word and not its last`;
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
