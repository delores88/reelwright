// The film's shape and captions (0.2): read from the film when it opens, and
// set from the Export and Look docks (or New film). They are the film's own
// settings: the shape is rw-core's (rw film format), the captions choice sits
// beside it in film.json, and the next make uses both.
//
// 0.9.0: film.json also lists the values the user set by hand (`set_by_hand`), which
// the film's chat leaves alone (docs/SETTINGS.md, "The film"). A pin's release takes
// a value off the list and keeps it; after the chat's turn film.json is read again,
// and a listed value it changed goes back, said under the field.
import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import { CAPTIONS, film02, FILM_KEYS, FORMATS, type Approval, type AspectRatio, type CaptionsChoice, type FilmKey, type FilmLook } from "../engine/film02";
import { film } from "./film";
import { jobs } from "./jobs";
import { setSettings } from "./settings";

/** The open film's look as the host last said it (`path` names the film it is for). */
export const [look, setLook] = createStore<FilmLook & { path: string | null }>({ path: null, aspect_ratio: "16:9", width: 1920, height: 1080, captions: "off", subtitles: [], set_by_hand: [], hand_listed: false, ai_sets_new_clips: true, approval: "", approval_note: "", approval_ms: 0 });
/** A change that could not be saved, or a value kept from the chat, in plain words (shown under the field; never red). */
export const [lookNote, setLookNote] = createSignal<{ id: "size" | "captions" | "ai"; text: string } | null>(null);
/** The docks' setting for each of film.json's own values. */
const KEY_OF = { size: "aspect_ratio", captions: "captions" } as const satisfies Record<string, FilmKey>;

export const formatOf = (ratio: AspectRatio) => FORMATS.find((f) => f.ratio === ratio) ?? FORMATS[0];
export const formatByName = (name: string) => FORMATS.find((f) => f.name === name);
export const captionsName = (id: CaptionsChoice) => CAPTIONS.find((c) => c.id === id)?.name ?? "Off";
export const captionsByName = (name: string) => CAPTIONS.find((c) => c.name === name);

/** The film's own values and its list, as the user left them. */
type Was = Pick<FilmLook, FilmKey | "approval_note"> & { hand: FilmKey[] };
const wasOf = (l: FilmLook): Was => ({ aspect_ratio: l.aspect_ratio, captions: l.captions, ai_sets_new_clips: l.ai_sets_new_clips, approval: l.approval, approval_note: l.approval_note, hand: [...l.set_by_hand] as FilmKey[] });
/**
 * Each film's values as they stood when the chat's turn on it began, with what the user set by
 * hand during the turn: what the turn's end compares film.json with, whichever film is open by
 * then (0.9.0 review: a film switched away from, or opened again, during the turn read the
 * chat's value as the user's).
 */
const beforeTurn = new Map<string, Was>();
/** A value set (`listed`) or released by hand while a turn runs on the film: the turn's base follows. */
export function handDuringTurn(path: string, key: FilmKey, l: FilmLook, listed: boolean) {
  const b = beforeTurn.get(path);
  if (!b) return;
  beforeTurn.set(path, { ...b, [key]: l[key], ...(key === "approval" ? { approval_note: l.approval_note } : {}), hand: listed ? [...new Set([...b.hand, key])] : b.hand.filter((k) => k !== key) });
}

/** The chat's turn on the film begins: what the user has set is its base. */
export async function lookBeforeChat(path: string) {
  if (look.path === path) return void beforeTurn.set(path, wasOf(look));
  try {
    beforeTurn.set(path, wasOf(await film02.look(path)));
  } catch {
    // An unreadable film.json has nothing set by hand to keep.
  }
}

/** Show a look in the docks and the readout: a value film.json lists as set by hand reads as set by you. */
function apply(path: string | null, l: FilmLook) {
  setLook({ path, ...l, subtitles: [...l.subtitles], set_by_hand: [...l.set_by_hand] });
  setSettings("size", { value: formatOf(l.aspect_ratio).name, pinned: l.set_by_hand.includes("aspect_ratio") });
  setSettings("captions", { value: captionsName(l.captions), pinned: l.set_by_hand.includes("captions") });
}

/**
 * A film's own value was set away from its docks (its review, on the Review screen): when it is the
 * open film, what the app holds for it follows, so the base of the chat's next turn on it has it
 * (0.9.2 review: the open film's review read as the chat's to change, and wasn't put back).
 */
export function lookSetOutside(path: string, l: FilmLook) {
  if (look.path === path || film.path === path) apply(path, l);
}

/** Read the film's shape and captions when it opens (and after a make). */
export async function loadLook(path: string) {
  try {
    const l = await film02.look(path);
    if (film.path === path) apply(path, l);
  } catch {
    // An unreadable film.json keeps the defaults; changing a choice says why it cannot be saved.
  }
}

/** The Size or Captions field was set by hand: save it in the film, then show what the film now has. */
export async function chooseLook(id: "size" | "captions", value: string) {
  setLookNote(null);
  const path = film.path;
  if (!path) return;
  try {
    if (id === "size") await film02.setFormat(path, (formatByName(value) ?? FORMATS[0]).ratio);
    const l = await film02.setFilm(path, id === "captions" ? { captions: captionsByName(value)?.id ?? "off" } : {}, [KEY_OF[id]], []);
    handDuringTurn(path, KEY_OF[id], l, true);
    if (film.path === path) apply(path, l);
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    setLookNote({ id, text: `${err.title ?? "That could not be saved"}. ${err.fix ?? ""}`.trim() });
    // Show what the film still has.
    void loadLook(path);
  }
}

/** A pin's release on Size or Captions: the value stays, off the list, so the film's chat may change it. */
export async function releaseLook(id: "size" | "captions") {
  setLookNote(null);
  const path = film.path;
  if (!path) return;
  try {
    const l = await film02.setFilm(path, {}, [], [KEY_OF[id]]);
    handDuringTurn(path, KEY_OF[id], l, false);
    if (film.path === path) apply(path, l);
  } catch (e) {
    const err = e as { title?: string; fix?: string };
    setLookNote({ id, text: `${err.title ?? "That could not be saved"}. ${err.fix ?? ""}`.trim() });
    void loadLook(path);
  }
}

/** "AI sets the look and sound of new clips" (film.json `ai_sets_new_clips`), set by hand. */
export async function setAiSetsNewClips(on: boolean) {
  const path = film.path;
  if (!path) return;
  setLook("ai_sets_new_clips", on);
  try {
    const l = await film02.setFilm(path, { ai_sets_new_clips: on }, ["ai_sets_new_clips"], []);
    handDuringTurn(path, "ai_sets_new_clips", l, true);
    if (film.path === path) apply(path, l);
  } catch (e) {
    const err = e as { title?: string; fix?: string };
    setLookNote({ id: "ai", text: `${err.title ?? "That could not be saved"}. ${err.fix ?? ""}`.trim() });
    void loadLook(path);
  }
}

const NAMES: Record<FilmKey, string> = { aspect_ratio: "Size", captions: "Captions", ai_sets_new_clips: "AI sets the look and sound of new clips", approval: "review" };
/** What a review is called on screen (the Review screen, the Library's badge). */
export const APPROVAL_WORD: Record<Approval, string> = { approved: "Approved", changes: "Needs changes" };
/**
 * Told after the chat's turn on a film, once film.json was read again and anything set by hand put
 * back (the Review screen keeps its films' reviews with it). `kept` names the review when the chat
 * changed the user's and it went back.
 */
export const lookHooks = { after: (_path: string, _l: FilmLook, _keptReview: boolean) => {} };
/**
 * After the film's chat had a turn: film.json again. A value set by hand that the chat changed
 * without taking it off the list goes back (as the edit's do), whichever film is open now, and is
 * said under its field when it's this one.
 */
export async function lookAfterChat(path: string) {
  const was = beforeTurn.get(path) ?? (look.path === path ? wasOf(look) : null);
  beforeTurn.delete(path);
  let l: FilmLook;
  try {
    l = await film02.look(path);
  } catch {
    return;
  }
  if (film.path === path) apply(path, l);
  if (!was) return lookHooks.after(path, l, false);
  const chat = l;
  // A write that leaves the list out changes nothing in it (as the edit's, 0.8.3): it and its
  // values go back as they were.
  const relist = !chat.hand_listed && was.hand.length > 0;
  const changed = (k: FilmKey) => was.hand.includes(k) && (relist || chat.set_by_hand.includes(k)) && (was[k] !== chat[k] || (k === "approval" && was.approval_note !== chat.approval_note));
  const kept = FILM_KEYS.filter(changed);
  try {
    if (changed("aspect_ratio")) l = await film02.setFormat(path, was.aspect_ratio);
    const back: { captions?: CaptionsChoice; ai_sets_new_clips?: boolean; approval?: Approval | ""; approval_note?: string } = {};
    if (changed("captions")) back.captions = was.captions;
    if (changed("ai_sets_new_clips")) back.ai_sets_new_clips = was.ai_sets_new_clips;
    // The user's review goes back with its note.
    if (changed("approval")) Object.assign(back, { approval: was.approval, approval_note: was.approval_note });
    const hand = was.hand as FilmKey[];
    if (Object.keys(back).length || relist) l = await film02.setFilm(path, back, relist ? hand : [], relist ? FILM_KEYS.filter((k) => !hand.includes(k)) : []);
  } catch {
    return void (film.path === path && loadLook(path));
  }
  lookHooks.after(path, l, kept.includes("approval"));
  // The review is said on the Review screen (lookHooks), not under a dock's field.
  const docked = kept.filter((x) => x !== "approval");
  if (film.path !== path || (!docked.length && !relist)) return;
  apply(path, l);
  if (!docked.length) return;
  const shown = (k: FilmKey) => (k === "aspect_ratio" ? formatOf(was.aspect_ratio).name : k === "captions" ? captionsName(was.captions) : was.ai_sets_new_clips ? "On" : "Off");
  const k = docked[0];
  const what = docked.map((x) => (x === "ai_sets_new_clips" ? `“${NAMES[x]}” ${shown(x).toLowerCase()}` : `${NAMES[x]} at ${shown(x)}`)).join(" and ");
  const it = docked.length > 1 ? "them" : "it";
  setLookNote({ id: k === "aspect_ratio" ? "size" : k === "captions" ? "captions" : "ai", text: `Kept your ${what}: you set ${it} by hand. Ask the chat to change ${it}, or change ${it} here.` });
}

/** The captions choice that goes with a make of `path`, once the film's own is known. */
export const captionsFor = (path: string): CaptionsChoice | null => (look.path === path ? look.captions : null);

/** The Look dock's line under Captions: what the next make does, the files the last one wrote, or why it could not. */
export function captionStatus(): string {
  const path = film.path;
  if (!path) return "";
  const last = [...jobs.list].filter((j) => j.film === path && j.state !== "running").sort((a, b) => b.started_ms - a.started_ms)[0];
  if (last?.state === "failed" && last.error?.kind === "captions") return `${last.error.title}. ${last.error.fix}`;
  if (look.path !== path) return "";
  const files = look.subtitles.map((s) => `captions.${s.kind}`).join(" and ");
  switch (look.captions) {
    case "off":
      return "Optional. Made with the film when you turn them on.";
    case "export":
      return files ? `Subtitle files: ${files} in the film's out folder.` : "Subtitle files are written the next time the film is made.";
    case "burn-in":
      return "Drawn into the picture the next time the film is made.";
    case "both":
      return files ? `Drawn into the picture, and ${files} in the film's out folder.` : "Drawn in and written as subtitle files the next time the film is made.";
  }
}
