// The checks realtest090-aiset.mjs runs on a clip's Finish file (edit/finish/<clip>.json, docs/SETTINGS.md,
// "Finish only") and on film.json, as the installed app leaves them. Kept apart so checks090.test.mjs
// can try each one on files written the right way and the wrong way, so a pass on the app means
// something. Every check takes the parsed file.

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}
const same = (a, b) => (typeof a === "number" && typeof b === "number" ? Math.abs(a - b) < 1e-9 : JSON.stringify(a) === JSON.stringify(b));
const shown = (v) => (typeof v === "number" ? String(Number(v.toFixed(4))) : JSON.stringify(v));

/** The paths the file lists as set by hand (none when it has no list). */
export const handOf = (f) => (Array.isArray(f?.set_by_hand) ? f.set_by_hand : []);
/** A value by its dotted path ("exposure", "audio.cleanup"). */
export const valueAt = (f, p) => p.split(".").reduce((o, k) => (o == null ? undefined : o[k]), f);

/** The chat's values are in the file as it wrote them, and none of them is listed as set by hand. */
export function checkChatSet(f, values) {
  const off = [];
  for (const [p, v] of Object.entries(values)) {
    if (!same(valueAt(f, p), v)) off.push(`${p} is ${shown(valueAt(f, p))}, not the chat's ${shown(v)}`);
    if (handOf(f).includes(p)) off.push(`${p} is listed as set by hand though only the chat set it`);
  }
  assert(!off.length, off.join("; "));
}

/** The user's change: `p` is listed as set by hand, with a value none of `chat`'s. Returns the value. */
export function checkByHand(f, p, chat = []) {
  assert(handOf(f).includes(p), `${p} isn't listed as set by hand: the list is ${JSON.stringify(handOf(f))}`);
  const v = valueAt(f, p);
  assert(typeof v === "number", `${p} is ${shown(v)}, not a number`);
  for (const c of chat) assert(Math.abs(v - c) > 0.05, `${p} set by hand is ${shown(v)}, too near the chat's ${shown(c)} to tell apart`);
  return v;
}

/**
 * After the chat wrote over a value set by hand: "kept" when the file has the user's value back and
 * the dock's line says it kept it; "none" when the chat's value stayed and nothing was said; anything
 * between (put back but not said, said but not put back, or neither value) throws with what it saw.
 */
export function keeperOutcome(f, p, { hand, chat, label }, line = "") {
  const v = valueAt(f, p);
  const said = new RegExp(`Kept your .*\\b${label}\\b`).test(line);
  if (same(v, hand) && said) return "kept";
  if (same(v, chat) && !said) return "none";
  if (same(v, hand)) throw new Error(`${p} is back to ${shown(hand)} in the file, but the dock ${line ? `says "${line}", not that it kept your ${label}` : "says nothing about keeping it"}`);
  if (same(v, chat)) throw new Error(`the dock says "${line}" but ${p} is still the chat's ${shown(chat)} in the file`);
  throw new Error(`${p} is ${shown(v)}: neither the value set by hand (${shown(hand)}) nor the chat's (${shown(chat)})`);
}

/** After the keeper: each `kept` value is the user's and still listed; each `taken` is the chat's and not listed. */
export function checkKept(f, { kept = {}, taken = {} }) {
  const off = [];
  for (const [p, v] of Object.entries(taken)) {
    if (!same(valueAt(f, p), v)) off.push(`${p} is ${shown(valueAt(f, p))}, not the chat's ${shown(v)}`);
    if (handOf(f).includes(p)) off.push(`${p} is listed as set by hand though the chat set it`);
  }
  for (const [p, v] of Object.entries(kept)) {
    if (!same(valueAt(f, p), v)) off.push(`${p} is ${shown(valueAt(f, p))}: the chat's write over the value set by hand was not put back to ${shown(v)}`);
    if (!handOf(f).includes(p)) off.push(`${p} is no longer listed as set by hand`);
  }
  assert(!off.length, off.join("; "));
}

/** "Let the AI set this": `p` is off the list and its value is `value`, the one it had. */
export function checkReleased(f, p, value) {
  assert(!handOf(f).includes(p), `${p} is still listed as set by hand: ${JSON.stringify(handOf(f))}`);
  assert(same(valueAt(f, p), value), `${p} is ${shown(valueAt(f, p))}, not ${shown(value)}: letting the AI set it changed the value`);
}

/** film.json after the user turned "AI sets the look and sound of new clips" off: off, and listed as the user's. */
export function checkSwitchOff(film) {
  assert(film && typeof film === "object", "film.json can't be read");
  assert(film.ai_sets_new_clips === false, `film.json's ai_sets_new_clips is ${shown(film.ai_sets_new_clips)}, not false`);
  assert(handOf(film).includes("ai_sets_new_clips"), `film.json doesn't list ai_sets_new_clips as set by hand: ${JSON.stringify(handOf(film))}`);
}
