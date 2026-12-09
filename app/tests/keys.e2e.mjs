// Headless checks of frame stepping with the keys, driven through the browser preview (its clip, and
// its sample chats so the Look dock has the clip tools) in the light and the dark theme:
//   - off the edit (the preview's clip in the player), N presses of Right (or Shift+Right for a
//     second) put the playhead N frames on, and the clock reads N frames: 126 presses read
//     00:00:02:06. Each press used to add 1/60 s, which drifts under the frame (126 of them make
//     2.0999999999999974 s), and the clock rounded that down to 00:00:02:05;
//   - and the picture goes there too: after the same steps the stage's video is at the frame's own
//     time (69/60 s, 126/60 s, 5 s), not only the clocks. Before tests/serve-video.mjs the test clip
//     was served whole, with no byte ranges, so the video could only seek to 0 and this failed;
//   - Blur box > From here and To here (Start / End at the playhead) after those steps take the
//     frames' own times: Save sends exactly 69/60 and 126/60, not a time a hair off;
//   - on the edit, its preview playing in the player: Right, Left, Shift+Right and Home in the Edit
//     dock stop it, and the frame stepped to holds (the clock and the picture don't move on);
//   - the player's own "Forward one frame" button, and Right outside the Edit dock, stop a playing
//     preview too.
// Screenshots of each state go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/keys.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER as in tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { serveVideo } from "./serve-video.mjs";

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

/** The preview's clip in the player, the studio in `theme`; what Save sends the engine is heard. */
async function open(theme) {
  const ctx = await browser.newContext({ viewport: { width: 1600, height: 1000 } });
  await ctx.addInitScript((t) => {
    localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: t, view: "studio", mode: "manual", open: { auto: [], manual: [] }, rowHeight: 300, onboarded: true }));
  }, theme);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  // The preview's engine plays every clip and edit render as /preview-clip.mp4, which app/public
  // doesn't carry (it's git-ignored): serve the 12 s test clip in its place, with byte ranges so it seeks.
  await page.route("**/preview-clip.mp4", serveVideo(CLIP));
  await page.goto(`${URL0}?clip=1&chats=1`);
  await page.waitForFunction(() => {
    const v = document.querySelector(".stage video");
    return !!v && v.readyState >= 2;
  }, null, { timeout: 30000 });
  const heard = await page.evaluate(() => {
    const t = window.__TAURI_INTERNALS__;
    window.__sent = [];
    const inner = t.invoke;
    t.invoke = function (cmd, args, opts) {
      if (cmd === "harness_finish") window.__sent.push(JSON.parse(JSON.stringify(args ?? null)));
      return inner.call(this, cmd, args, opts);
    };
    return t.invoke !== inner;
  });
  assert(heard, "can't hear what Save sends");
  const dark = await page.evaluate(() => document.documentElement.classList.contains("dark"));
  assert(dark === (theme === "dark"), `the ${theme} theme did not apply`);
  return { page, ctx, errors };
}
async function menu(page, name, item) {
  await page.locator(`button[data-menu="${name}"]`).click();
  await page.locator(".pop.menu-dd button, .pop.menu-dd [role=menuitem]", { hasText: item }).first().click();
}
async function dock(page, label, shown) {
  if (await page.locator(shown).count()) return;
  await menu(page, "Docks", label);
  await page.waitForSelector(shown, { timeout: 10000 });
}
/** The player's clock (what it reads before " / "). */
const clock = async (page) => (await page.locator("span.tc").first().innerText()).split("/")[0].trim();
/** The Edit dock's clock. */
const edClock = async (page) => (await page.locator(".edcorner .num").first().innerText()).trim();
/** The player's picture: where its video is and whether it plays. */
const picture = (page) => page.evaluate(() => {
  const v = document.querySelector(".stage video");
  return { t: v?.currentTime ?? -1, playing: !!v && !v.paused };
});
/**
 * The stage's video is at `want` seconds, done seeking (within a millisecond), in 3 s at most; else it
 * says where the picture is and how far the video can seek.
 */
async function pictureAt(page, want, what) {
  const ok = await page
    .waitForFunction((w) => {
      const v = document.querySelector(".stage video");
      return !!v && !v.seeking && v.readyState >= 2 && Math.abs(v.currentTime - w) < 0.001;
    }, want, { timeout: 3000 })
    .then(() => true, () => false);
  const at = await page.evaluate(() => {
    const v = document.querySelector(".stage video");
    const r = v ? [...Array(v.seekable.length).keys()].map((i) => `${v.seekable.start(i).toFixed(2)}-${v.seekable.end(i).toFixed(2)}`) : [];
    return { t: v?.currentTime ?? -1, seekable: r.join(", ") || "nothing" };
  });
  assert(ok, `${what}: the clock is at ${want.toFixed(3)} s, the picture at ${at.t.toFixed(3)} s (the video can seek to ${at.seekable} s)`);
  return at.t;
}
/** Nothing focused that keeps the arrows (the page takes the keys). */
const keysToPage = (page) => page.evaluate(() => document.activeElement instanceof HTMLElement && document.activeElement.blur());
async function press(page, key, times = 1) {
  for (let i = 0; i < times; i++) await page.keyboard.press(key);
}
/** The playing state the Edit dock shows: its clock's tooltip says "Playing" while the edit plays. */
const edPlaying = (page) => page.evaluate(() => {
  const c = document.querySelector(".edcorner");
  return (c?.getAttribute("data-tip") ?? c?.getAttribute("title") ?? "") === "Playing";
});
/** Waits until the edit's preview plays in the player. */
async function untilPlaying(page) {
  await page.waitForFunction(() => {
    const v = document.querySelector(".stage video");
    return !!v && !v.paused && v.currentTime > 0.3;
  }, null, { timeout: 10000 });
}
/** The frame holds: stopped, and neither clock nor picture moves on over 700 ms. */
async function holds(page, what, want) {
  const a = { clock: await clock(page), ed: await edClock(page), pic: await picture(page), playing: await edPlaying(page) };
  await page.waitForTimeout(700);
  const b = { clock: await clock(page), ed: await edClock(page), pic: await picture(page), playing: await edPlaying(page) };
  assert(!a.pic.playing && !b.pic.playing && !a.playing && !b.playing, `${what}: the preview still plays (picture at ${a.pic.t.toFixed(3)} then ${b.pic.t.toFixed(3)} s, the Edit dock ${b.playing ? "says Playing" : "says stopped"})`);
  assert(a.ed === b.ed && a.clock === b.clock && Math.abs(a.pic.t - b.pic.t) < 0.001, `${what}: the frame doesn't hold (Edit dock ${a.ed} then ${b.ed}, player ${a.clock} then ${b.clock})`);
  if (want) assert(b.ed === want, `${what}: the Edit dock reads ${b.ed}, not ${want}`);
  return b.ed;
}
/** The edit's frame for a time, as its clock counts it (30 fps). */
const edFrame = (t) => {
  const n = Math.round(t * 30);
  const p = (x) => String(x).padStart(2, "0");
  return `00:${p(Math.floor(n / 1800) % 60)}:${p(Math.floor(n / 30) % 60)}:${p(n % 30)}`;
};

for (const theme of ["light", "dark"]) {
  await check(`${theme}: off the edit, N steps read N frames (Right, Shift+Right, Left)`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await keysToPage(page);
      const seen = [];
      for (const [keys, want] of [
        [[["Right", 69]], "00:00:01:09"],
        [[["Right", 126]], "00:00:02:06"],
        [[["Shift+ArrowRight", 2], ["Right", 6]], "00:00:02:06"],
        [[["Shift+ArrowRight", 2], ["Right", 6], ["Left", 1]], "00:00:02:05"],
        [[["Right", 300]], "00:00:05:00"],
      ]) {
        await press(page, "Home");
        for (const [k, n] of keys) await press(page, k === "Right" ? "ArrowRight" : k === "Left" ? "ArrowLeft" : k, n);
        const c = await clock(page);
        const said = keys.map(([k, n]) => `${k} x${n}`).join(", ");
        assert(c === want, `Home, ${said}: the clock reads ${c}, not ${want}`);
        seen.push(`${said} ${c}`);
      }
      await page.screenshot({ path: join(SHOTS, `keys-steps-${theme}.png`) });
      assert(!errors.length, errors.join(" | "));
      return seen.join("; ");
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: off the edit, the picture goes where the steps go (the video's own time, not only the clocks)`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await keysToPage(page);
      const seen = [];
      for (const [keys, want] of [
        [[["Right", 69]], 69 / 60],
        [[["Right", 126]], 126 / 60],
        [[["Shift+ArrowRight", 5]], 5],
        [[["Shift+ArrowRight", 5], ["Left", 1]], 5 - 1 / 60],
        [[], 0],
      ]) {
        await press(page, "Home");
        for (const [k, n] of keys) await press(page, k === "Right" ? "ArrowRight" : k === "Left" ? "ArrowLeft" : k, n);
        const said = ["Home", ...keys.map(([k, n]) => `${k} x${n}`)].join(", ");
        const t = await pictureAt(page, want, said);
        seen.push(`${said}: picture at ${t.toFixed(3)} s, the clock ${await clock(page)}`);
      }
      assert(!errors.length, errors.join(" | "));
      return seen.join("; ");
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: From here and To here after key steps take the frames' own times (69/60 and 126/60)`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await dock(page, "Look", '[data-dock="look"] [data-pro-look]');
      const fix = page.locator('[data-dock="look"] [data-group="fix"]').first();
      if (!(await fix.evaluate((el) => el.open))) await fix.locator("> summary").click();
      await keysToPage(page);
      await press(page, "Home");
      await fix.locator("button", { hasText: "Blur box" }).click();
      await keysToPage(page);
      await press(page, "ArrowRight", 69);
      await fix.locator('button:is([data-tip="Start at the playhead"], [title="Start at the playhead"])').click();
      await press(page, "ArrowRight", 57);
      await fix.locator('button:is([data-tip="End at the playhead"], [title="End at the playhead"])').click();
      const row = (await fix.locator(".lyl-row .lyl-t").last().innerText()).trim();
      await page.locator('[data-dock="look"] .fsave').click();
      await page.waitForFunction(() => window.__sent.length > 0, null, { timeout: 10000 });
      const box = await page.evaluate(() => window.__sent.at(-1)?.edits?.motion?.blur?.[0] ?? null);
      assert(box, "Save sent no blur box");
      assert(box.start === 69 / 60 && box.end === 126 / 60, `Save sent ${box.start}-${box.end} s, not ${69 / 60}-${126 / 60} (frames 69 and 126)`);
      await page.screenshot({ path: join(SHOTS, `keys-blur-times-${theme}.png`) });
      assert(!errors.length, errors.join(" | "));
      return `the row says ${row}; Save sent ${box.start}-${box.end} s`;
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: on the edit, Right, Left, Shift+Right and Home in the Edit dock stop the playing preview and the frame holds`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await dock(page, "Edit timeline", ".edtl");
      await page.locator(".edhb button", { hasText: /^\s*Preview/ }).first().click();
      const said = [];
      for (const [key, label] of [["ArrowRight", "Right"], ["ArrowLeft", "Left"], ["Shift+ArrowRight", "Shift+Right"], ["Home", "Home"]]) {
        if (label !== "Right") {
          // Play again, as a person does: Space in the Edit dock.
          await page.locator(".edtl").focus();
          await press(page, "Space");
        }
        await untilPlaying(page);
        const before = await picture(page);
        await page.locator(".edtl").focus();
        await press(page, key);
        const step = { Right: 1, Left: -1, "Shift+Right": 30 }[label];
        // Where the step lands: the frame the preview was on when the key went in, give or take one it moved on meanwhile.
        const got = await holds(page, `${label} in the Edit dock`, label === "Home" ? "00:00:00:00" : null);
        if (step) {
          const from = Math.round(before.t * 30) + step;
          const n = Number(got.split(":")[3]) + 30 * Number(got.split(":")[2]);
          assert(n >= from && n <= from + 3, `${label}: the Edit dock reads ${got}, not about ${edFrame(from / 30)} (the preview was at ${before.t.toFixed(3)} s)`);
        }
        said.push(`${label} from ${before.t.toFixed(2)} s: held at ${got}`);
      }
      await page.screenshot({ path: join(SHOTS, `keys-edit-held-${theme}.png`) });
      assert(!errors.length, errors.join(" | "));
      return said.join("; ");
    } finally {
      await ctx.close();
    }
  });

  await check(`${theme}: the player's Forward one frame button, and Right outside the Edit dock, stop the playing preview too`, async () => {
    const { page, ctx, errors } = await open(theme);
    try {
      await dock(page, "Edit timeline", ".edtl");
      await page.locator(".edhb button", { hasText: /^\s*Preview/ }).first().click();
      await untilPlaying(page);
      await page.locator('button:is([data-tip^="Forward one frame"], [title^="Forward one frame"])').first().click();
      const a = await holds(page, "the player's Forward one frame button");
      await page.locator(".edtl").focus();
      await press(page, "Space");
      await untilPlaying(page);
      await keysToPage(page);
      await press(page, "ArrowRight");
      const b = await holds(page, "Right outside the Edit dock");
      assert(!errors.length, errors.join(" | "));
      return `button: held at ${a}; Right: held at ${b}`;
    } finally {
      await ctx.close();
    }
  });
}

await browser.close();
console.log(`\n${results.filter((r) => r.ok).length}/${results.length} passed. Screenshots in ${SHOTS}`);
process.exit(failed ? 1 : 0);
