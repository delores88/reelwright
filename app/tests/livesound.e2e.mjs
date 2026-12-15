// Headless check for the player's live sound (0.9.2): what the Mixer sets is heard in the player at
// once, without a render. On the Edit's preview the player plays the preview's stems (each audio
// clip's sound before its level, by track; rw_studio::timeline::render::sound_with_stems) through
// WebAudio, each at its clip's level now; in Finish, the clip's own sound at its level. Every check
// reads what the player's sound graph does: the gain each stem plays at, and what comes out of it
// over what goes in, measured while the player plays (a steady tone in each stem), not the Mixer's
// numbers. Covered: a cut and a boost on a clip with music under it, the music turned down under
// the clip, fades, a loudness target, a muted track, the voice tools (the one change that waits for
// a render, and the Mixer says so in one line), the stems kept on the picture's time, a preview
// made before 0.9.2 (0.9.0's behaviour and notes), and Finish's boost, fade and loudness target.
// Every change is a real click, key press or choice.
//
// What this suite proves and doesn't (0.9.2 review):
// - On a build without the live sound (0.9.1) each check fails on what that build does (the
//   Mixer's own note, the video's volume) or says "the player has no live sound"; the two checks
//   about what did not change (a preview made before 0.9.2, no page errors) pass there.
// - One sound at a time is asserted wherever the player's state is read (`single`): the video's
//   own sound and a stem are never both up. The browser preview's video is muted, the app's is
//   not, so its volume is what counts: two sounds at once in the app would be heard twice.
// - The preview made again (its stems read again), a switch to another film and from a chat's
//   clip to the edit's preview are covered here; the mock names each preview for its edit, as
//   the engine does.
// - A loudness target: these checks prove the player's arithmetic and the Mixer's note against
//   the loudness the preview's sound file gives (the mock's -20 LUFS). That a clip rendered with
//   a target plays exactly as rendered, and how close one level is to ffmpeg's leveller, is
//   measured with real renders in rw-studio's
//   real_a_clip_rendered_with_a_loudness_target_plays_as_rendered.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/livesound.e2e.mjs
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
const fixture = (name) => {
  const p = join(here, "fixtures", name);
  if (!existsSync(p)) throw new Error(`${p} is missing; it is committed with this test`);
  return readFileSync(p);
};
/** The preview's pictures (preview-clip.mp4) with a steady tone (Finish plays its sound); and a steady tone for every stem. */
const CLIP = fixture("preview-clip-sound.mp4");
const STEM = fixture("preview-stem.m4a");
/** Served with byte ranges, as the app's own media links are, so the player can seek in it. */
function serve(route, bytes, type) {
  const n = bytes.length;
  const m = /bytes=(\d+)-(\d*)/.exec(route.request().headers()["range"] ?? "");
  const head = { "content-type": type, "accept-ranges": "bytes" };
  if (!m) return route.fulfill({ status: 200, body: bytes, headers: head });
  const a = Number(m[1]);
  const b = m[2] ? Math.min(Number(m[2]), n - 1) : n - 1;
  return route.fulfill({ status: 206, body: bytes.subarray(a, b + 1), headers: { ...head, "content-range": `bytes ${a}-${b}/${n}` } });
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
const near = (a, b, tol) => typeof a === "number" && Math.abs(a - b) <= tol;
const db = (x) => Math.pow(10, x / 20);

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const errors = [];

async function open({ layout, query, ready }) {
  const context = await browser.newContext({ viewport: { width: 1707, height: 1066 }, deviceScaleFactor: 1.5 });
  const page = await context.newPage();
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.route("**/preview-clip.mp4", (r) => serve(r, CLIP, "video/mp4"));
  await page.route(/\/preview-stem-\d+\.m4a/, (r) => serve(r, STEM, "audio/mp4"));
  await page.addInitScript((layout) => {
    if (sessionStorage.getItem("rw-test-loaded")) return;
    sessionStorage.setItem("rw-test-loaded", "1");
    localStorage.setItem("reelwright.window.v1", JSON.stringify(layout));
  }, layout);
  await page.goto(URL0 + query);
  await page.waitForSelector(ready, { timeout: 30000 });
  return page;
}

const NO_LIVE = "the player has no live sound: it plays the preview's one mix, as 0.9.1 did";
/** What the player's sound graph is doing (studio/player-sound.ts); null on a build without it. */
const peek = (p) => p.evaluate(() => window.__rwLiveSound?.state() ?? null);
/** One sound at a time: the video's own sound and a stem are never both up; live, the video is silent; not live, every stem is. */
function single(s) {
  const gains = s.lanes.map((l) => Number(l.gain.toFixed(3)));
  assert(!s.twice, `two sounds at once: the video's own at volume ${s.video?.volume} and stems at ${JSON.stringify(gains)}`);
  if (s.live) assert(s.video && s.video.volume === 0, `live, yet the video's own sound is at volume ${s.video?.volume}`);
  else assert(gains.every((g) => g <= 0.01), `not live, yet stems play at ${JSON.stringify(gains)}`);
  return s;
}
/** The player's sound graph, which must be there and play one sound. */
async function state(p) {
  const s = await peek(p);
  assert(s, NO_LIVE);
  return single(s);
}
/** Each stem's level, measured while the player plays: out over in. */
async function measure(p, ms = 350) {
  const m = await p.evaluate((ms) => window.__rwLiveSound?.measure(ms) ?? null, ms);
  assert(m, NO_LIVE);
  return m;
}
const playb = (p, label) => p.locator(`button.playb[aria-label="${label}"]`);

/* ------------------------------------------------------------ on the Edit's preview */

const EDIT_LAYOUT = { theme: THEME, view: "studio", mode: "manual", onboarded: true, rowHeight: 246, panes: { studio: { edit: 380, row: 246 } }, open: { auto: ["director", "edit"], manual: ["edit", "look", "mixer"] } };

async function editPage(query = "") {
  const p = await open({ layout: EDIT_LAYOUT, query, ready: '[data-item="clip-1"]' });
  await p.locator(".edhb button", { hasText: "Preview" }).click();
  await p.waitForFunction(() => [...document.querySelectorAll("video")].some((v) => v.src.includes("preview-clip.mp4") && v.readyState >= 2), null, { timeout: 10000 });
  return p;
}
const tlOf = (p) => p.evaluate(() => window.__rwPreview.timeline());
const item = (tl, id) => tl.tracks.flatMap((t) => t.items).find((i) => i.id === id);
/** The id of a clip's sound: its linked audio clip's, or its own. */
const soundOf = (tl, id) => item(tl, id).link ?? id;
async function boxOf(p, sel) {
  const b = await p.locator(sel).first().boundingBox();
  assert(b, `${sel} is not on screen`);
  return b;
}
/** Select a clip on the Edit timeline; the Mixer then shows its sound (`name`, its file's). */
async function selectClip(p, id, name) {
  await p.locator(`[data-item="${id}"]`).first().scrollIntoViewIfNeeded();
  const b = await boxOf(p, `[data-item="${id}"]`);
  await p.mouse.click(b.x + Math.min(b.width / 2, 40), b.y + b.height / 2);
  if (name) await p.waitForFunction((n) => document.querySelector('[data-session-mixer] [data-edit-target="snd"]')?.textContent.includes(n), name, { timeout: 3000 });
  await p.waitForTimeout(150);
}
async function pause(p) {
  await p.waitForTimeout(300);
  if (await playb(p, "Pause").count()) await playb(p, "Pause").click();
  await p.waitForFunction(() => document.querySelector("video")?.paused, null, { timeout: 3000 });
}
/** The playhead to `frac` of the way into a clip, on the Edit's ruler. */
async function seekClip(p, id, frac = 0.5) {
  await pause(p);
  const c = await boxOf(p, `[data-item="${id}"]`);
  const ruler = await boxOf(p, ".edruler");
  await p.mouse.click(c.x + c.width * frac, ruler.y + ruler.height / 2);
  await p.waitForTimeout(250);
}
const volume = (p) => p.locator('[data-session-mixer] input[aria-label="Volume"]');
async function stepVolume(p, key, n) {
  await volume(p).focus();
  for (let i = 0; i < n; i++) await p.keyboard.press(key);
}
const soundWhy = async (p) => ((await p.locator("[data-session-mixer] [data-sound-why]").count()) ? p.locator("[data-session-mixer] [data-sound-why]").getAttribute("data-sound-why") : "none");
/** The level each stem plays at, once a change has had `ms` to be heard (gains settle in ~40 ms). */
async function gainsAfter(p, ms = 300) {
  await p.waitForTimeout(ms);
  return (await state(p)).lanes.map((l) => l.gain);
}
/** Play from where the playhead is, measure each stem's level, and pause. */
async function heard(p) {
  assert(await peek(p), NO_LIVE);
  await playb(p, "Play").click();
  await p.waitForFunction(() => window.__rwLiveSound?.state().running, null, { timeout: 5000 });
  await p.waitForTimeout(400);
  const m = await measure(p);
  const s = await state(p);
  await pause(p);
  return { m, s };
}

const ed = await editPage();
const A1 = 0;
const MUSIC = 2;

await check("on the Edit's preview the player has the preview's stems (A1, A1 under the dissolve, A2's music), and plays its own sound while nothing differs from the preview", async () => {
  assert(await peek(ed), NO_LIVE);
  await p_wait(ed, () => window.__rwLiveSound.state().lanes.length === 3 && window.__rwLiveSound.state().lanes.every((l) => l.state === "ok"));
  const s = await state(ed);
  assert(JSON.stringify(s.stems) === JSON.stringify(["A1", "A1", "A2"]), `stems ${JSON.stringify(s.stems)}`);
  await seekClip(ed, "clip-2");
  const { s: playing } = await heard(ed);
  assert(!playing.changed && !playing.live && playing.video.volume === 1, `nothing changed, yet ${JSON.stringify(playing)}`);
  return `stems ${s.stems.join(", ")}; unchanged: the video's own sound at ${playing.video.volume}`;
});

await check("a cut on a clip with music under it is heard at once (0.9.1: 'heard once rendered'): -6 dB on clip-2's sound measured at half the level, the music as it was, the video silent, no note", async () => {
  await selectClip(ed, "clip-2");
  await seekClip(ed, "clip-2", 0.4);
  await stepVolume(ed, "ArrowLeft", 11);
  await ed.waitForTimeout(300);
  assert((await soundWhy(ed)) === "none", `the Mixer says "${await soundWhy(ed)}": the cut waits for a render`);
  assert(await peek(ed), NO_LIVE);
  // The last half dB: how long until the player's gain has it.
  const t0 = Date.now();
  await ed.keyboard.press("ArrowLeft");
  await ed.waitForFunction((w) => Math.abs(window.__rwLiveSound.state().lanes[0].gain - w) < 0.005, db(-6), { timeout: 2000, polling: 10 });
  const took = Date.now() - t0;
  const g = await gainsAfter(ed, 100);
  const { m, s } = await heard(ed);
  const why = await soundWhy(ed);
  assert(s.live && s.video.volume === 0, `not live: ${JSON.stringify(s)}`);
  assert(near(g[A1], db(-6), 0.01), `clip-2's stem gain ${g[A1]} (${db(-6).toFixed(3)} wanted)`);
  assert(took < 300, `the last half dB took ${took} ms to reach the player's gain`);
  assert(near(m[A1].ratio, db(-6), 0.03), `clip-2's stem measured at ${m[A1].ratio} of its level (${db(-6).toFixed(3)} wanted)`);
  assert(near(m[MUSIC].ratio, 1, 0.03) && m[MUSIC].rmsIn > 0, `the music under it measured at ${m[MUSIC].ratio}`);
  assert(why === "none", `the Mixer says "${why}"`);
  await ed.locator("[data-session-mixer]").screenshot({ path: join(SHOTS, `livesound-${THEME}-cut.png`) });
  return `gain ${g[A1].toFixed(3)}, the last step there ${took} ms after its key; measured clip ${m[A1].ratio.toFixed(3)}, music ${m[MUSIC].ratio.toFixed(3)}`;
});

await check("a boost past 0 dB is heard at once: +6 dB on clip-2's sound measured at twice the level", async () => {
  await stepVolume(ed, "ArrowRight", 24);
  await ed.waitForTimeout(200);
  assert((await soundWhy(ed)) === "none", `the Mixer says "${await soundWhy(ed)}": the boost waits for a render`);
  const g = await gainsAfter(ed);
  const { m } = await heard(ed);
  assert(near(g[A1], db(6), 0.02), `gain ${g[A1]} (${db(6).toFixed(3)} wanted)`);
  assert(near(m[A1].ratio, db(6), 0.06), `measured ${m[A1].ratio} (${db(6).toFixed(3)} wanted)`);
  return `gain ${g[A1].toFixed(3)}, measured ${m[A1].ratio.toFixed(3)}`;
});

await check("the music under the clip turned down is heard at once: music-1 at -12 dB measured at a quarter of its level, clip-2 as set", async () => {
  await selectClip(ed, "music-1", "morning-bed");
  await seekClip(ed, "clip-2", 0.4);
  await stepVolume(ed, "ArrowLeft", 24);
  await ed.waitForTimeout(200);
  assert((await soundWhy(ed)) === "none", `the Mixer says "${await soundWhy(ed)}": the music's level waits for a render`);
  const g = await gainsAfter(ed);
  const { m } = await heard(ed);
  assert(near(g[MUSIC], db(-12), 0.01), `music gain ${g[MUSIC]}`);
  assert(near(m[MUSIC].ratio, db(-12), 0.02), `music measured ${m[MUSIC].ratio} (${db(-12).toFixed(3)} wanted)`);
  assert(near(m[A1].ratio, db(6), 0.06), `clip-2 measured ${m[A1].ratio}`);
  return `music ${m[MUSIC].ratio.toFixed(3)}, clip-2 ${m[A1].ratio.toFixed(3)}`;
});

await check("a muted track is heard at once: muting A2 silences the music, unmuting brings it back", async () => {
  const a2 = (await tlOf(ed)).tracks.find((t) => t.id === "A2");
  const mute = ed.locator(`button[aria-label="Mute ${a2.name}"]`);
  assert(await mute.count(), `no Mute button for ${a2.name}`);
  await mute.click();
  const off = (await gainsAfter(ed))[MUSIC];
  const { m } = await heard(ed);
  await ed.locator(`button[aria-label="Unmute ${a2.name}"]`).click();
  const on = (await gainsAfter(ed))[MUSIC];
  assert(off === 0 || off < 1e-3, `muted: gain ${off}`);
  assert(m[MUSIC].rmsIn > 0 && m[MUSIC].rmsOut < m[MUSIC].rmsIn * 1e-3, `muted, measured ${JSON.stringify(m[MUSIC])}`);
  assert(near(on, db(-12), 0.01), `unmuted: gain ${on}`);
  return `muted ${off.toFixed(4)} (measured ${m[MUSIC].ratio.toFixed(4)}), unmuted ${on.toFixed(3)}`;
});

await check("a fade is heard at once: a 2 s fade-in on clip-2 plays it at a quarter of its level 0.5 s in, half at 1 s", async () => {
  await selectClip(ed, "clip-2");
  const tl = await tlOf(ed);
  const c2 = item(tl, "clip-2");
  const fadeIn = ed.locator('[data-session-mixer] label:has-text("Fade in") input');
  await fadeIn.fill("2");
  await ed.waitForTimeout(200);
  assert((await soundWhy(ed)) === "none", `the Mixer says "${await soundWhy(ed)}": the fade waits for a render`);
  const at = async (u) => {
    await seekTo(ed, c2.at + u);
    return (await gainsAfter(ed))[A1];
  };
  const g05 = await at(0.5);
  const g1 = await at(1);
  const g3 = await at(3);
  assert(near(g05, db(6) * 0.25, 0.03) && near(g1, db(6) * 0.5, 0.03) && near(g3, db(6), 0.03), `fade gains ${g05}, ${g1}, ${g3}`);
  await seekTo(ed, c2.at + 0.2);
  const { m } = await heard(ed);
  assert(m[A1].ratio < db(6) * 0.5, `measured ${m[A1].ratio} from 0.2 s into the fade`);
  return `0.5 s: ${g05.toFixed(3)}, 1 s: ${g1.toFixed(3)}, 3 s: ${g3.toFixed(3)}; measured from 0.2 s: ${m[A1].ratio.toFixed(3)}`;
});

const loudness = (p) => p.locator('[data-session-mixer] label:has-text("Loudness") select');
const whyText = async (p) => ((await p.locator("[data-session-mixer] [data-sound-why]").count()) ? p.locator("[data-session-mixer] [data-sound-why]").innerText() : "");

await check("a loudness target set since the render is heard at once at one level, the target minus the clip's loudness in the preview's sound file, whatever its gain, and the Mixer says in one line that it is close, not exact", async () => {
  await ed.locator('[data-session-mixer] label:has-text("Fade in") input').fill("0");
  await loudness(ed).selectOption("-14");
  await ed.waitForTimeout(300);
  const why = await soundWhy(ed);
  const text = await whyText(ed);
  assert(why === "target", `the Mixer says "${why}"`);
  assert(/close, not exact/.test(text) && text.split("\n").length === 1, `the note: "${text}"`);
  const tl = await tlOf(ed);
  await seekTo(ed, item(tl, "clip-2").at + 1);
  const s = await state(ed);
  const c2 = s.clips.find((c) => c.id === soundOf(tl, "clip-2"));
  assert(c2 && typeof c2.lufs === "number" && !c2.leveled && c2.lane === A1, `clip-2's sound in the preview's sound file: ${JSON.stringify(c2)} of ${JSON.stringify(s.clips)}`);
  const want = db(-14 - c2.lufs);
  const g = await gainsAfter(ed);
  const { m } = await heard(ed);
  assert(near(g[A1], want, 0.02) && near(m[A1].ratio, want, 0.06), `gain ${g[A1]}, measured ${m[A1].ratio} (${want.toFixed(3)} wanted: -14 LUFS on ${c2.lufs} LUFS)`);
  await ed.locator("[data-session-mixer]").screenshot({ path: join(SHOTS, `livesound-${THEME}-target.png`) });
  return `"${text}"; gain ${g[A1].toFixed(3)}, measured ${m[A1].ratio.toFixed(3)} (${want.toFixed(3)} wanted)`;
});

await check("the preview made again: its stems are read again (other files), the player plays its own sound, and clip-2, rendered with its loudness target, then plays exactly as rendered (its stem as it is, not at one level) while another clip's change is heard", async () => {
  const before = await state(ed);
  assert(before.live && before.changed, `before the render: ${JSON.stringify(before)}`);
  await ed.locator(".edhb button", { hasText: "Preview" }).click();
  await ed.waitForFunction((was) => window.__rwLiveSound.state().preview && window.__rwLiveSound.state().preview !== was, before.preview, { timeout: 15000 });
  await ed.waitForFunction(() => window.__rwLiveSound.state().lanes.length === 3 && window.__rwLiveSound.state().lanes.every((l) => l.state === "ok"), null, { timeout: 10000 });
  await ed.waitForTimeout(400);
  const made = await state(ed);
  assert(made.lanes.every((l, i) => l.url !== before.lanes[i].url), `the stems are still the last preview's: ${JSON.stringify(made.lanes.map((l) => l.url))}`);
  assert(!made.changed && !made.live && made.video.volume === 1, `made again, nothing differs, yet ${JSON.stringify(made)}`);
  const sound2 = soundOf(await tlOf(ed), "clip-2");
  const c2 = made.clips.find((c) => c.id === sound2);
  assert(c2?.leveled, `clip-2 was rendered with a loudness target: ${JSON.stringify(c2)} of ${JSON.stringify(made.clips)}`);
  // The music a little up: the stems play, clip-2's as rendered.
  await selectClip(ed, "music-1", "morning-bed");
  await stepVolume(ed, "ArrowRight", 2);
  const tl = await tlOf(ed);
  await seekTo(ed, item(tl, "clip-2").at + 1);
  const g = await gainsAfter(ed);
  const { m, s } = await heard(ed);
  assert(s.live, `the music's change isn't live: ${JSON.stringify(s)}`);
  assert(near(g[MUSIC], db(-11), 0.01), `the music's gain ${g[MUSIC]} (${db(-11).toFixed(3)} wanted)`);
  assert(near(g[A1], 1, 0.005) && near(m[A1].ratio, 1, 0.03), `clip-2 as rendered: gain ${g[A1]}, measured ${m[A1].ratio} (1 wanted, not ${db(-14 - c2.lufs).toFixed(3)})`);
  // Its own target and nothing else: no note. A new target moves it by the difference, and the
  // Mixer says it is close; its target taken off waits for a render, and the Mixer says so.
  await selectClip(ed, "clip-2");
  const same = await soundWhy(ed);
  await loudness(ed).selectOption("-16");
  const moved = (await gainsAfter(ed))[A1];
  const movedWhy = await soundWhy(ed);
  await loudness(ed).selectOption("");
  const off = (await gainsAfter(ed))[A1];
  const offWhy = await soundWhy(ed);
  const offText = await whyText(ed);
  await loudness(ed).selectOption("-14");
  const back = (await gainsAfter(ed))[A1];
  assert(same === "none", `as rendered, the Mixer says "${same}"`);
  assert(near(moved, db(-2), 0.01) && movedWhy === "target", `-16 on a clip rendered at -14: gain ${moved}, note "${movedWhy}"`);
  assert(near(off, 1, 0.005) && offWhy === "leveled" && offText.split("\n").length === 1, `the target taken off: gain ${off}, note "${offWhy}": "${offText}"`);
  assert(near(back, 1, 0.005) && (await soundWhy(ed)) === "none", `-14 again: gain ${back}, note "${await soundWhy(ed)}"`);
  return `${before.preview} then ${made.preview}; clip-2 as rendered ${g[A1].toFixed(3)} (measured ${m[A1].ratio.toFixed(3)}), -16: ${moved.toFixed(3)} "${movedWhy}", off: ${off.toFixed(3)} "${offText}"`;
});

await check("the voice tools are the one change that waits for a render, and the Mixer says so in one line", async () => {
  const before = (await gainsAfter(ed, 100))[A1];
  const voice = ed.locator('[data-pro-sound] button:has-text("Voice")').first();
  assert(await voice.count(), "no Voice button in the sound tools");
  await voice.click();
  await ed.waitForTimeout(300);
  const why = await soundWhy(ed);
  const text = (await ed.locator("[data-session-mixer] [data-sound-why]").count()) ? await ed.locator("[data-session-mixer] [data-sound-why]").innerText() : "";
  assert(why === "voice" && text.split("\n").length === 1, `the Mixer says "${why}": "${text}"`);
  await ed.locator("[data-session-mixer]").screenshot({ path: join(SHOTS, `livesound-${THEME}-voice.png`) });
  return `"${text}" (level before: ${before.toFixed(3)})`;
});

await check("the stems stay on the picture's time while it plays and after a seek", async () => {
  const tl = await tlOf(ed);
  await seekTo(ed, item(tl, "clip-1").at + 1);
  await playb(ed, "Play").click();
  await ed.waitForTimeout(1200);
  const a = await state(ed);
  await seekTo(ed, item(tl, "clip-2").at + 0.5, false);
  await ed.waitForTimeout(800);
  const b = await state(ed);
  await pause(ed);
  const off = (s) => Math.max(...s.lanes.map((l) => Math.abs(l.t - s.video.t)));
  // 60 ms: where player-sound.ts follow() puts a playing stem back on the picture's time.
  assert(!a.video.paused && a.lanes.every((l) => !l.paused) && off(a) <= 0.06, `playing: ${JSON.stringify(a)}`);
  assert(off(b) <= 0.06, `after a seek while playing: ${JSON.stringify(b)}`);
  return `${(off(a) * 1000).toFixed(0)} ms apart playing, ${(off(b) * 1000).toFixed(0)} ms after the seek`;
});

await check("another film opened: the last film's stems are gone (not played over the open film's picture), and back in the first film they are read again", async () => {
  const before = await state(ed);
  assert(before.lanes.length === 3 && before.changed, `before the switch: ${JSON.stringify(before)}`);
  const other = ed.locator(".nv2-name", { hasText: "Front Desk Tour" }).first();
  assert(await other.count(), "no other film in the films list");
  await other.click();
  await ed.waitForTimeout(1200);
  const away = await state(ed);
  assert(away.lanes.length === 0 && !away.live && away.stems === null, `in the other film: ${JSON.stringify(away)}`);
  await ed.locator(".nv2-name", { hasText: "Shelf Reset Basics" }).first().click();
  await ed.waitForFunction(() => window.__rwLiveSound.state().lanes.length === 3 && window.__rwLiveSound.state().lanes.every((l) => l.state === "ok"), null, { timeout: 10000 });
  const again = await state(ed);
  return `away: ${away.lanes.length} stems; back: ${again.lanes.length}`;
});
await ed.context().close();

await check("a preview made before 0.9.2 (no stems): 0.9.0's live volume and its notes, as before", async () => {
  const p = await editPage("?stems=0");
  await selectClip(p, "clip-2");
  await seekClip(p, "clip-2", 0.4);
  await stepVolume(p, "ArrowLeft", 12);
  await p.waitForTimeout(300);
  // 0.9.1 has no sound graph to ask: there too, the video's own sound at full and the note.
  const s = await peek(p);
  if (s) single(s);
  const vol = await p.evaluate(() => document.querySelector("video")?.volume);
  const why = await soundWhy(p);
  await p.context().close();
  assert((!s || (s.lanes.length === 0 && !s.live)) && vol === 1 && why === "mixed", `${JSON.stringify(s)}, the video at ${vol}, note "${why}"`);
  return `no stems; the video's own sound at ${vol}; note "${why}"`;
});

/* ------------------------------------------------------------ in Finish */

const FINISH_LAYOUT = { theme: THEME, view: "studio", mode: "manual", onboarded: true, rowHeight: 246, open: { auto: ["director", "mixer"], manual: ["director", "mixer"] } };

await check("in Finish, a boost, a fade and a loudness target on the chat's clip are heard at once; 0.9.1 said a boost was heard once saved", async () => {
  const p = await open({ layout: FINISH_LAYOUT, query: "?clip=1&chats=1", ready: "[data-session-mixer] [data-pro-sound]" });
  await p.waitForFunction(() => document.querySelector("video")?.readyState >= 2, null, { timeout: 10000 });
  await fileOnly(p);
  const vol = p.locator('[data-session-mixer] input[aria-label="Volume"]');
  await vol.focus();
  for (let i = 0; i < 12; i++) await p.keyboard.press("ArrowRight");
  await p.waitForTimeout(300);
  const note = await p.locator("[data-session-mixer] [data-sound-why]").count();
  if (note) await p.context().close();
  assert(note === 0, `the Mixer still says a boost is heard once saved`);
  assert(await peek(p), NO_LIVE);
  await playb(p, "Play").click();
  await p.waitForFunction(() => window.__rwLiveSound.state().live, null, { timeout: 5000 });
  await p.waitForTimeout(400);
  const up = await measure(p);
  const s = await state(p);
  await p.locator("[data-session-mixer]").screenshot({ path: join(SHOTS, `livesound-${THEME}-finish-boost.png`) });
  if (await playb(p, "Pause").count()) await playb(p, "Pause").click();
  // A 4 s fade-in: 1 s in, a quarter.
  await p.locator('[data-session-mixer] label:has-text("Fade in") input').fill("4");
  await p.evaluate(() => (document.querySelector("video").currentTime = 1));
  await p.waitForTimeout(300);
  const fade = (await state(p)).lanes[0]?.gain;
  await p.locator('[data-session-mixer] label:has-text("Fade in") input').fill("0");
  // -14 LUFS on a clip measured at -20: 6 dB up, whatever the fader says.
  await p.locator('[data-session-mixer] label:has-text("Loudness") select').selectOption("-14");
  await p.waitForTimeout(300);
  const loud = (await state(p)).lanes[0]?.gain;
  const why = await soundWhy(p);
  const text = await whyText(p);
  await p.locator("[data-session-mixer]").screenshot({ path: join(SHOTS, `livesound-${THEME}-finish-target.png`) });
  await p.context().close();
  assert(s.live && s.video.volume === 0 && s.lanes.length === 1, `not live: ${JSON.stringify(s)}`);
  assert(near(up[0].ratio, db(6), 0.06), `+6 dB measured at ${up[0].ratio}`);
  assert(near(fade, db(6) * 0.25, 0.03), `1 s into a 4 s fade-in: ${fade}`);
  assert(near(loud, db(6), 0.02), `-14 LUFS on a -20 LUFS clip: ${loud}`);
  assert(why === "target" && /close, not exact/.test(text) && text.split("\n").length === 1, `with a loudness target the Mixer says "${why}": "${text}"`);
  return `+6 dB measured ${up[0].ratio.toFixed(3)}; fade ${fade.toFixed(3)}; loudness ${loud.toFixed(3)}, "${text}"`;
});

await check("from a chat's clip to the edit's preview: the clip's own live sound gives way to the preview's stems, one sound at a time", async () => {
  const layout = { ...EDIT_LAYOUT, open: { auto: ["director", "edit"], manual: ["edit", "mixer"] } };
  const p = await open({ layout, query: "?clip=1&chats=1", ready: '[data-item="clip-1"]' });
  await p.waitForFunction(() => document.querySelector("video")?.readyState >= 2, null, { timeout: 10000 });
  await fileOnly(p);
  assert(await peek(p), NO_LIVE);
  const vol = p.locator('[data-session-mixer] input[aria-label="Volume"]');
  await vol.focus();
  for (let i = 0; i < 12; i++) await p.keyboard.press("ArrowRight");
  await playb(p, "Play").click();
  await p.waitForFunction(() => window.__rwLiveSound.state().live, null, { timeout: 5000 });
  await p.waitForTimeout(300);
  const clip = await state(p);
  await pause(p);
  await p.locator(".edhb button", { hasText: "Preview" }).click();
  await p.waitForFunction(() => window.__rwLiveSound.state().lanes.length === 3 && window.__rwLiveSound.state().lanes.every((l) => l.state === "ok"), null, { timeout: 15000 });
  await p.waitForTimeout(400);
  const edit = await state(p);
  await p.context().close();
  assert(clip.lanes.length === 1 && clip.live && /preview-clip\.mp4/.test(clip.lanes[0].url), `the chat's clip: ${JSON.stringify(clip)}`);
  assert(edit.lanes.every((l) => /preview-stem-\d/.test(l.url)) && !edit.live && edit.video.volume === 1, `the edit's preview: ${JSON.stringify(edit)}`);
  return `the clip: 1 lane, live; the edit's preview: ${edit.lanes.length} stems, its own sound`;
});

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);

/* ------------------------------------------------------------ helpers used above */

/**
 * 0.9.2 (fix/092-edit-target): the sample film has an edit, which is what its export is made from, so with
 * one of its files in the player the Audio mixer waits on the edit's clip until the user picks. Finish's own
 * clip, which these checks are about, is the second choice: "Change only this file".
 */
async function fileOnly(p) {
  await p.locator("[data-file-only]").first().click({ timeout: 30000 });
  await p.waitForSelector('[data-edit-away="file"]', { timeout: 10000 });
}

function p_wait(p, fn) {
  return p.waitForFunction(fn, null, { timeout: 10000 });
}
/** The playhead to film time `t` through the Edit's ruler (paused first unless `stop` is false). */
async function seekTo(p, t, stop = true) {
  if (stop) await pause(p);
  const tl = await tlOf(p);
  const c1 = item(tl, "clip-1");
  const b1 = await boxOf(p, '[data-item="clip-1"]');
  const pps = b1.width / ((c1.out - c1.in) / (c1.speed || 1));
  const ruler = await boxOf(p, ".edruler");
  await p.mouse.click(b1.x + (t - c1.at) * pps, ruler.y + ruler.height / 2);
  await p.waitForTimeout(250);
}
