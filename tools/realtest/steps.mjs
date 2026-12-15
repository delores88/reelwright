// Which steps a real-app test (realtest070, realtest080) leaves out for its --skip arguments, and
// the step every run takes on a new film before anything goes on it.
import fs from "node:fs";

/**
 * The Edit dock's note once Export video has ended, well or not: the source of a pattern (flag i)
 * for a wait inside the page. The app's wording lives here alone, and app/tests/exports.e2e.mjs
 * reads the note the app really shows with it, so a change of wording fails there in seconds and
 * not at the end of a real run's half-hour wait.
 */
export const EXPORT_ENDED = "Exported to .+\\.|could not";

/** The exported video's path in the film's folder ("out/timeline-1.mp4"), from that note's text; null when it names none. */
export function exportedVideo(said) {
  return String(said ?? "").match(/Exported to (.+?\.mp4)\./)?.[1] ?? null;
}

/**
 * Whether the --skip list (each lower-cased) leaves out step `n`, named `name`. A number skips that
 * step only, with or without the leading zero the run prints (6 or 06); anything else skips every
 * step whose name has it ("lufs", "0.5x"). A number used to match names too, so --skip 1 also left
 * out every step with a 1 in its name ("100%", "1080p").
 */
export function skips(list, n, name) {
  const lower = name.toLowerCase();
  return list.some((s) => (/^\d+$/.test(s) ? Number(s) === n : lower.includes(s)));
}

/**
 * A film's film.json as it is on disk: {} while there is none. 0.9.0 writes it only when a value is
 * first set by hand, so a new film has none until then. A file caught mid-write throws; read again.
 */
export async function readFilmJson(file) {
  let text;
  try {
    text = await fs.promises.readFile(file, "utf8");
  } catch (e) {
    if (e?.code === "ENOENT") return {};
    throw e;
  }
  return JSON.parse(text);
}

/**
 * Turns "AI sets each clip" off in a new film's Edit dock and waits until film.json keeps it off.
 * On by default (0.9.0), a new edit's clips would go to the film's real chat as a request with full
 * tools; off, they wait behind one click the runs never make. `openEditDock` shows the Edit dock;
 * `filmJson` reads the film's film.json (readFilmJson; a read that fails is tried again). Returns
 * what film.json says.
 */
export async function aiSetsEachClipOff(page, openEditDock, filmJson) {
  await openEditDock();
  const sw = page.locator("[data-firstpass] .fpass-sw").first();
  await sw.waitFor({ state: "attached", timeout: 10000 });
  if ((await sw.getAttribute("aria-pressed")) !== "false") await sw.click();
  const end = Date.now() + 10000;
  let f = null;
  while (Date.now() < end) {
    // A reader that throws at once (no film.json yet) waits like one whose promise fails.
    f = await Promise.resolve().then(filmJson).catch(() => null);
    if (f?.ai_sets_new_clips === false && (await sw.getAttribute("aria-pressed")) === "false") {
      return `"AI sets each clip" off: film.json ai_sets_new_clips false, set_by_hand ${JSON.stringify(f.set_by_hand ?? [])}`;
    }
    await page.waitForTimeout(200);
  }
  throw new Error(`"AI sets each clip" didn't stay off (film.json ai_sets_new_clips ${JSON.stringify(f?.ai_sets_new_clips)}): the run's clips would go to the film's real chat`);
}
