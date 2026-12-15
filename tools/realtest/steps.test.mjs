// Checks --skip (steps.mjs) on the real step names of realtest070, realtest080 and realtest090-aiset: a number skips
// that step and no other, words skip every step whose name has them. The rule the runs used before,
// planted here, fails the first check (it matched numbers inside names too).
// And each run turns "AI sets each clip" off in its New film step, before anything goes on the film
// (0.9.0: on by default, the run's clips would go to the film's real chat), waiting for film.json:
// 0.9.0 writes it only at the first value set by hand, so a new film has none at first.
//   node --test tools/realtest/steps.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import os from "node:os";
import { aiSetsEachClipOff, EXPORT_ENDED, exportedVideo, readFilmJson, skips } from "./steps.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
/** A run's step names in order, as its source gives them (a template keeps its ${...} as written). */
const namesOf = (file) =>
  [...fs.readFileSync(path.join(here, file), "utf8").matchAll(/^\s*await step\((["'`])((?:\\.|(?!\1).)*)\1,/gm)].map((m) => m[2]);
// Each run, the fewest steps it has, and where it turns "AI sets each clip" off: in its New film step
// (0), or in the step after it (1: realtest090-aiset, whose own check is that switch, by hand).
const RUNS = [
  ["realtest070.mjs", 15, 0, /aiSetsEachClipOff\(/],
  ["realtest080.mjs", 15, 0, /aiSetsEachClipOff\(/],
  ["realtest090-aiset.mjs", 11, 1, /\.fpass-sw[\s\S]*ai_sets_new_clips === false/],
].map(([file, min, offAt, off]) => ({ file, min, offAt, off, names: namesOf(file) }));
/** The rule before: a skip matched its step's number or any name that has it. */
const before = (list, n, name) => list.some((s) => s === String(n) || name.toLowerCase().includes(s));

/** Every --skip <number> that leaves out more (or other) than its own step, with what it leaves out. */
function strays(rule, names) {
  const out = [];
  for (let k = 1; k <= names.length; k++) {
    const left = names.map((name, i) => (rule([String(k)], i + 1, name) ? i + 1 : 0)).filter(Boolean);
    if (left.length !== 1 || left[0] !== k) out.push(`--skip ${k} leaves out ${left.join(", ") || "nothing"}`);
  }
  return out;
}

test("the step names are read from every run", () => {
  for (const r of RUNS) assert.ok(r.names.length >= r.min, `${r.file}: ${r.names.length} steps read`);
});

test("a number skips that step and no other, in every run", () => {
  for (const r of RUNS) assert.deepEqual(strays(skips, r.names), [], r.file);
});

test("the rule before left out other steps with the number in their names (the check above catches it)", () => {
  const got = strays(before, RUNS.find((r) => r.file === "realtest080.mjs").names);
  assert.ok(got.length > 0, "the planted rule passed");
  assert.ok(got.some((s) => s.startsWith("--skip 1 leaves out 1, ")), got.join("; "));
});

test("the printed step number works too: 06 skips step 6", () => {
  const names = RUNS[1].names;
  assert.equal(skips(["06"], 6, names[5]), true);
  assert.equal(skips(["06"], 7, names[6]), false);
  assert.equal(skips(["006"], 6, names[5]), true);
});

test("words skip every step whose name has them, numbers in words included", () => {
  assert.equal(skips(["lufs"], 11, "Voice, saved: the sound is levelled to -16 LUFS"), true);
  assert.equal(skips(["16"], 11, "Voice, saved: the sound is levelled to -16 LUFS"), false);
  assert.equal(skips(["-16 lufs"], 11, "Voice, saved: the sound is levelled to -16 LUFS"), true);
  assert.equal(skips(["2x"], 9, "Speed 2x and save: half the duration, the pitch kept"), true);
  assert.equal(skips(["0.5x"], 12, "Save at 0.5x with smooth on"), true);
  assert.equal(skips(["voice", "stems"], 3, "export stems from the Audio mixer"), true);
  assert.equal(skips([], 3, "export stems from the Audio mixer"), false);
});

/** The source of a run's step, from its `await step("<name>"` to the next step. */
function stepSource(file, name) {
  const src = fs.readFileSync(path.join(here, file), "utf8");
  const at = Math.max(...[`"`, "'", "`"].map((q) => src.indexOf(`await step(${q}${name}${q}`)));
  assert.ok(at >= 0, `${file} has no step "${name}"`);
  const next = src.indexOf("await step(", at + 1);
  return src.slice(at, next < 0 ? undefined : next);
}

test('each run turns "AI sets each clip" off in its New film step (or, realtest090-aiset, the next), before anything goes on the film', () => {
  for (const { file, names, offAt, off } of RUNS) {
    // 0.9.0 calls the button "Make an empty film" (it was "Just make the folder").
    const i = names.indexOf("New film > Make an empty film");
    assert.ok(i >= 0, `${file} makes no new film`);
    assert.match(stepSource(file, names[i + offAt]), off, `${file}: step ${i + offAt + 1} leaves "AI sets each clip" on`);
  }
});

/** A page with the switch, as aiSetsEachClipOff uses it: the click turns it off. */
function fakePage() {
  let pressed = "true";
  const sw = { waitFor: async () => {}, getAttribute: async () => pressed, click: async () => void (pressed = "false") };
  return { locator: () => ({ first: () => sw }), waitForTimeout: (ms) => new Promise((r) => setTimeout(r, ms)) };
}

test("a new film's film.json that isn't there yet reads as {}; one that is reads as it is", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rw-steps-"));
  try {
    const file = path.join(dir, "film.json");
    assert.deepEqual(await readFilmJson(file), {});
    fs.writeFileSync(file, JSON.stringify({ ai_sets_new_clips: false, set_by_hand: ["ai_sets_new_clips"] }));
    assert.deepEqual(await readFilmJson(file), { ai_sets_new_clips: false, set_by_hand: ["ai_sets_new_clips"] });
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('turning "AI sets each clip" off waits for film.json: a reader that throws at once (no file yet) is read again', async () => {
  let reads = 0;
  const reader = () => {
    // As realtest070 and realtest080 read it before: readFileSync throws ENOENT before any promise.
    if (++reads < 3) throw Object.assign(new Error("ENOENT: no such file or directory, open 'film.json'"), { code: "ENOENT" });
    return Promise.resolve({ ai_sets_new_clips: false, set_by_hand: ["ai_sets_new_clips"] });
  };
  const said = await aiSetsEachClipOff(fakePage(), async () => {}, reader);
  assert.match(said, /ai_sets_new_clips false/);
  assert.equal(reads, 3);
});

// 0.9.2 changed the Edit dock's note from "Rendered to out/x.mp4." to "Exported to out/x.mp4." with
// Play and Show in folder beside it, and realtest070 and realtest080 kept waiting for the old word
// (half an hour, then "the render did not finish"). The wording is in steps.mjs alone now;
// app/tests/exports.e2e.mjs reads the note the app really shows with it.
test("Export video's note is read from steps.mjs alone: with the buttons' words after it, a failure ends the wait, no run keeps a wording of its own", () => {
  const ended = new RegExp(EXPORT_ENDED, "i");
  // As the runs read it: the whole note's text, the buttons' words run on after the sentence.
  const said = "Exported to out/timeline-1.mp4.PlayShow in folder";
  assert.ok(ended.test(said));
  assert.equal(exportedVideo(said), "out/timeline-1.mp4");
  assert.equal(exportedVideo("Exported to out/realtest-080 edit.mp4."), "out/realtest-080 edit.mp4");
  // A render that failed ends the wait too, and names no file.
  assert.ok(ended.test("The edit could not be rendered."));
  assert.equal(exportedVideo("The edit could not be rendered."), null);
  // Still rendering: the wait goes on.
  assert.ok(!ended.test("Rendering the edit · 40%"));
  for (const file of ["realtest070.mjs", "realtest080.mjs"]) {
    const src = fs.readFileSync(path.join(here, file), "utf8");
    assert.ok(!/Rendered to/.test(src), `${file} still waits for "Rendered to", which the app no longer says`);
    assert.ok(/EXPORT_ENDED/.test(src) && /exportedVideo\(/.test(src), `${file} doesn't read Export video's note with steps.mjs`);
    assert.ok(!/to \(\.\+\?\\.mp4\)/.test(src), `${file} has its own pattern for the exported video's path`);
  }
});
