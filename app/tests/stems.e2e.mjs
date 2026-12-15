// Headless check for the Mixer's Stems row (0.8.0): it follows the film's edit, not only the edit
// there was when the film opened. The film opens with no edit (?edit=none) as a chat's film with
// a clip in the player (?chats=1&clip=1, so the Mixer shows its tools); then New, New (empty),
// Import and Undo each change the edit, and the row comes and goes with what film_stems_plan says
// about that edit. The preview's film_stems_plan reads the pretend edit (preview/timeline.ts) the way the engine
// reads edit/timeline.json: each audio track with sound is a stem. Screenshots go to RW_SHOTS.
//
// Run the preview first (from app/):   node node_modules/vite/bin/vite.js . --port 1479
// then:                                node tests/stems.e2e.mjs
// Environment: RW_PLAYWRIGHT, RW_PREVIEW_URL, RW_SHOTS, RW_BROWSER, as tests/edit.e2e.mjs.
import { createRequire } from "node:module";
import { existsSync, mkdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pw = process.env.RW_PLAYWRIGHT ? createRequire(join(process.env.RW_PLAYWRIGHT, "x.js"))("playwright") : await import("playwright");
const URL0 = process.env.RW_PREVIEW_URL ?? "http://localhost:1479/";
const SHOTS = process.env.RW_SHOTS ?? join(here, "out");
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

const browser = await pw.chromium.launch({ channel: process.env.RW_BROWSER ?? "msedge", headless: true });
const page = await browser.newPage({ viewport: { width: 1700, height: 1100 } });
const errors = [];
page.on("pageerror", (e) => errors.push(String(e)));
await page.route("**/preview-clip.mp4", (route) => route.fulfill({ path: CLIP, contentType: "video/mp4" }));
await page.addInitScript(() => {
  localStorage.setItem("reelwright.window.v1", JSON.stringify({ theme: "light", view: "studio", mode: "manual", onboarded: true, open: { auto: ["director", "edit"], manual: ["edit", "mixer"] } }));
});
await page.goto(URL0 + "?edit=none&chats=1&clip=1");
await page.waitForSelector(".edempty button", { timeout: 30000 });
// The Mixer shows its tools once the preview's clip is in the player (2.5 s after loading).
await page.waitForSelector("[data-pro-sound]", { timeout: 15000 });

/* ------------------------------------------------------------ helpers */

const disk = () => page.evaluate(() => window.__rwPreview.timeline());
const rev = () => page.evaluate(() => window.__rwPreview.timelineRevision());
const stems = () => page.locator("[data-stems]");
/** The audio tracks of the edit on the pretend disk that have a clip in them. */
const soundTracks = async () => ((await disk())?.tracks ?? []).filter((t) => t.kind === "audio" && t.items.some((i) => i.kind === "clip")).map((t) => t.name);
async function changed(before) {
  await page.waitForFunction((b) => window.__rwPreview.timelineRevision() !== b, before, { timeout: 5000 });
}
async function shown() {
  await stems().waitFor({ state: "visible", timeout: 5000 });
  return (await stems().locator(".ell").innerText()).trim();
}
async function gone() {
  await stems().waitFor({ state: "detached", timeout: 5000 });
}
async function menu(button, item) {
  await page.locator(".edhb button", { hasText: button }).click();
  await page.locator(".pop >> text=" + item).first().click();
  if (button !== "New") return;
  // 0.9.2: with an edit already there, Reelwright asks before it replaces it.
  const replaceOk = page.locator(".dlg button", { hasText: "Replace the edit" });
  if (await replaceOk.waitFor({ timeout: 700 }).then(() => true, () => false)) await replaceOk.click();
}

/* ------------------------------------------------------------ checks */

await check("no edit when the film opens: no Stems row", async () => {
  // Let the Mixer's question about the stems come back before looking.
  await page.waitForTimeout(800);
  assert((await disk()) === null, "the film already has an edit");
  assert((await stems().count()) === 0, "a Stems row without an edit");
  await page.screenshot({ path: join(SHOTS, "stems-none.png") });
});

await check("New edit from the film's clips: the Stems row appears", async () => {
  const r0 = await rev();
  await page.locator(".edempty button", { hasText: "New edit from the film's clips" }).click();
  await changed(r0);
  const text = await shown();
  const tracks = await soundTracks();
  assert(tracks.length > 0, "the new edit has no sound");
  assert(text === `${tracks.join(", ")} from the edit`, `the row says "${text}"; the edit's sound tracks are ${tracks.join(", ")}`);
  await stems().scrollIntoViewIfNeeded();
  await page.locator("[data-session-mixer]").screenshot({ path: join(SHOTS, "stems-new.png") });
  return `"${text}"; ${join(SHOTS, "stems-new.png")}`;
});

await check("New, Empty edit (no sound): the Stems row goes", async () => {
  await menu("Send to another editor", "OpenTimelineIO");
  await page.waitForFunction(() => /Exported to out\//.test(document.querySelector(".ednote")?.textContent ?? ""), null, { timeout: 5000 });
  const r0 = await rev();
  await menu("New", "Empty edit");
  await changed(r0);
  await gone();
  assert((await soundTracks()).length === 0, "the empty edit has sound");
  return "row gone with the empty edit";
});

await check("Import the exported OTIO: the Stems row comes back", async () => {
  const r0 = await rev();
  await menu("Open from another editor", ".otio");
  await changed(r0);
  const text = await shown();
  const tracks = await soundTracks();
  assert(text === `${tracks.join(", ")} from the edit`, `the row says "${text}"; the edit's sound tracks are ${tracks.join(", ")}`);
  return `"${text}"`;
});

await check("Undo goes back to the empty edit: the Stems row goes again", async () => {
  const r0 = await rev();
  await page.locator('button[aria-label^="Undo"]').click();
  await changed(r0);
  await gone();
  return "row gone after Undo";
});

await check("no page errors", async () => {
  assert(errors.length === 0, errors.join(" | "));
});

await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
