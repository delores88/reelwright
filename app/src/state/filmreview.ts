// Review films together (0.9.2, the owner's ask): pick several films in the Library (or a project's
// films, or a film with its Shorts) and watch each one's latest preview in one player, then Approve
// it or say what Needs changes. A review is the film's own value in its film.json (`approval`, with
// `approval_note`; rw_studio::film02::set_approval), so it survives a restart and shows in the
// Library; the film's chat can read and set it too (docs/CONTROLS.md, "The film"). A note goes to
// the film's chat as the user's own request, one message at a time, as the composer's do.
import { batch, createEffect, createRoot, on } from "solid-js";
import { createStore } from "solid-js/store";
import { mediaUrl, studio, type HarnessArtifact, type LibFilm } from "../engine";
import { film02, type Approval, type FilmLook } from "../engine/film02";
import { chat, sendToFilmChat } from "./chat";
import { handDuringTurn, lookHooks, lookSetOutside } from "./film02";
import { lib, setLib } from "./library";

/** What plays for a film: its latest preview, as the app plays it when the film is open. */
export interface ReviewSource {
  url: string;
  /** The file, relative to the film's folder, as the tooltip says it. */
  file: string;
  /** When the file was last written: a review older than this was of an earlier preview. */
  modified_ms: number;
}
/** A film's picture as its preview file has it (read from the file itself). */
export interface Probe {
  width: number;
  height: number;
  seconds: number;
}
/** The note's way to the film's chat: waiting for the chat to be free, or sent. */
export type NoteState = "waiting" | "sent";

interface ReviewState {
  open: boolean;
  /** The films under review, in the order shown. */
  paths: string[];
  /** Which of them plays. */
  at: number;
  /** Play the films back to back: when one ends, the next one plays. */
  backToBack: boolean;
  /** Each film's preview: a source, null when it has none yet, undefined while it is looked for. */
  sources: Record<string, ReviewSource | null | undefined>;
  probes: Record<string, Probe | undefined>;
  /** Each film's note on its way to the film's chat. */
  notes: Record<string, NoteState | undefined>;
  /** The film's chat changed the user's review during its turn, and it was put back. */
  kept: Record<string, boolean | undefined>;
  /** A review that could not be saved, in plain words, by film. */
  errors: Record<string, string | undefined>;
  /** Each film's note as far as it was typed: kept while another film plays, until it is sent. */
  drafts: Record<string, string | undefined>;
  /** The films whose note box is open. */
  writing: Record<string, boolean | undefined>;
}
export const [rv, setRv] = createStore<ReviewState>({ open: false, paths: [], at: 0, backToBack: false, sources: {}, probes: {}, notes: {}, kept: {}, errors: {}, drafts: {}, writing: {} });

/** The Library's film at a path. */
export const filmAt = (path: string): LibFilm | undefined => lib.data?.films.find((f) => f.path === path);
/** The films under review that are still in the Library. */
export const reviewFilms = (): LibFilm[] => rv.paths.map(filmAt).filter((f): f is LibFilm => !!f);
export const current = (): LibFilm | undefined => filmAt(rv.paths[rv.at] ?? "");
export const approvedFilms = () => reviewFilms().filter((f) => f.approval === "approved");
/** The film's preview was made after its review: the review was of an earlier one. */
export function newerPreview(f: LibFilm): boolean {
  const s = rv.sources[f.path];
  return !!s && !!f.approval && !!f.approval_ms && s.modified_ms > f.approval_ms;
}
/** Approved, with the approved preview there to post: not a film with nothing rendered, nor one rendered again since. */
export const readyFilms = () => approvedFilms().filter((f) => rv.sources[f.path] !== null && !newerPreview(f));

/* ------------------------------------------------------------ where each film stopped */

const POS_STORAGE_NAME = "reelwright.review.positions.v1";
function readPositions(): Record<string, number> {
  try {
    const v = JSON.parse(localStorage.getItem(POS_STORAGE_NAME) ?? "{}");
    return v && typeof v === "object" ? v : {};
  } catch {
    return {};
  }
}
const positions: Record<string, number> = readPositions();
let posTimer = 0;
/** Where a film was left, in seconds (kept between runs). */
export const positionOf = (path: string) => positions[path] ?? 0;
export function keepPosition(path: string, seconds: number) {
  positions[path] = Math.max(0, seconds);
  window.clearTimeout(posTimer);
  posTimer = window.setTimeout(() => {
    try {
      localStorage.setItem(POS_STORAGE_NAME, JSON.stringify(positions));
    } catch {
      // kept for this run
    }
  }, 400);
}

/* ------------------------------------------------------------ starting a review */

/** Which films a review starts with: the ones picked, or a project's, or a film with its Shorts. */
export function startReview(films: LibFilm[]) {
  const paths = [...new Set(films.map((f) => f.path))];
  if (!paths.length) return;
  setRv({ open: true, paths, at: 0, kept: {}, errors: {} });
  for (const p of paths) void findSource(p);
}
export function closeReview() {
  setRv("open", false);
}
/** A film with its Shorts: the film a Short was made from, first, and every Short made from it. */
export function withShorts(f: LibFilm): LibFilm[] {
  const all = lib.data?.films ?? [];
  const same = (a?: string | null, b?: string | null) => !!a && !!b && a.toLowerCase() === b.toLowerCase();
  const source = f.short_of ? (all.find((x) => same(x.selection_id, f.short_of)) ?? f) : f;
  return [source, ...all.filter((x) => x !== source && same(x.short_of, source.selection_id))];
}
/** The Shorts made from a film. */
export const shortsOf = (f: LibFilm) => withShorts(f).length - 1;

export function go(i: number) {
  const n = rv.paths.length;
  if (!n) return;
  setRv("at", Math.max(0, Math.min(n - 1, i)));
}
export const next = () => go(rv.at + 1);
export const previous = () => go(rv.at - 1);

/* ------------------------------------------------------------ each film's preview */

const OWN = new Set(["asset-index.json", "film.json", "state.json", "script.json", "timeline.json", "brief.md"]);
const isVideo = (a: HarnessArtifact) => (a.kind === "video" || /\.(mp4|mov|webm|mkv)$/i.test(a.path)) && !OWN.has(a.path);
const isFinal = (a: HarnessArtifact) => a.final_artifact || /^out[\\/]/i.test(a.path);
const newest = (a: HarnessArtifact, b: HarnessArtifact) => Number(b.final_artifact) - Number(a.final_artifact) || b.modified_ms - a.modified_ms;

/**
 * A film's latest preview, as the app plays it when the film is open: a film with a Reelwright
 * script plays its finished film (out\film.mp4); a chat film plays the newest video its chat
 * finished (marked final, or saved in out), else the newest it made along the way.
 */
async function findSource(path: string, again = false) {
  // Looked for again (the film's chat may have rendered a new one): what plays stays until the answer is in.
  if (!again) setRv("sources", path, undefined);
  const f = filmAt(path);
  const finished = async (): Promise<ReviewSource | null> => {
    try {
      const m = await studio.filmMedia(path);
      return m.film ? { url: mediaUrl(m.film), file: "out\\film.mp4", modified_ms: m.film.modified_ms } : null;
    } catch {
      return null;
    }
  };
  const fromChat = async (finals: boolean): Promise<ReviewSource | null> => {
    try {
      const vids = (await studio.harnessArtifacts(path)).filter(isVideo).filter((a) => isFinal(a) === finals).sort(newest);
      for (const a of vids) {
        try {
          const m = await studio.harnessMedia(path, a.path);
          return { url: mediaUrl(m), file: a.path.replace(/\//g, "\\"), modified_ms: Math.max(m.modified_ms, a.modified_ms) };
        } catch {
          // the next one
        }
      }
    } catch {
      // no chat files
    }
    return null;
  };
  const order = f && f.scenes > 0 ? [finished, () => fromChat(true), () => fromChat(false)] : [() => fromChat(true), finished, () => fromChat(false)];
  let src: ReviewSource | null = null;
  for (const step of order) if ((src = await step())) break;
  const was = rv.sources[path];
  // The same file as before keeps playing where it is.
  if (again && was && src && was.url === src.url && was.modified_ms === src.modified_ms) return;
  setRv("sources", path, src);
  if (src) probe(path, src.url);
}

/** Read a preview's picture size and length from the file, for the list (a chat film's film.json may not say). */
function probe(path: string, url: string) {
  const v = document.createElement("video");
  v.preload = "metadata";
  v.muted = true;
  v.onloadedmetadata = () => {
    if (v.videoWidth && v.videoHeight) setRv("probes", path, { width: v.videoWidth, height: v.videoHeight, seconds: Number.isFinite(v.duration) ? v.duration : 0 });
    v.removeAttribute("src");
    v.load();
  };
  v.src = url;
}

const RATIOS: [string, number][] = [["16:9", 16 / 9], ["9:16", 9 / 16], ["1:1", 1], ["4:5", 4 / 5], ["4:3", 4 / 3], ["21:9", 21 / 9]];
/** A film's shape: the preview's own, as a ratio when it is a common one; else film.json's. */
export function aspectOf(f: LibFilm): string {
  const p = rv.probes[f.path];
  if (p) {
    const r = p.width / p.height;
    const near = RATIOS.find(([, x]) => Math.abs(x - r) < 0.02);
    return near ? near[0] : `${p.width}×${p.height}`;
  }
  return f.aspect_ratio ?? "16:9";
}
/** A film's length: the preview's, else the narration's. */
export const secondsOf = (f: LibFilm): number | null => rv.probes[f.path]?.seconds || f.seconds || null;

/* ------------------------------------------------------------ approving */

/** The Library shows a film's review as film.json has it now. */
function showLook(path: string, l: FilmLook) {
  const i = lib.data?.films.findIndex((f) => f.path === path) ?? -1;
  if (i < 0) return;
  batch(() => {
    setLib("data", "films", i, "approval", l.approval || null);
    setLib("data", "films", i, "approval_note", l.approval_note || null);
    setLib("data", "films", i, "approval_ms", l.approval_ms || null);
  });
}

/** The film's chat sees the note as the user's request. */
const noteText = (f: LibFilm, note: string) =>
  `I reviewed the latest preview of "${f.name}" and it needs changes:\n\n${note}\n\nMake these changes, then render a new preview so I can review it again.`;

/** Approve the film, or mark it Needs changes with a note (sent to the film's chat). */
export async function review(f: LibFilm, approval: Approval, note = "") {
  setRv("errors", f.path, undefined);
  setRv("kept", f.path, undefined);
  try {
    const l = await film02.setApproval(f.path, approval, note);
    // A turn running on the film now treats this review as the user's, not the chat's; and so does the
    // next one on the film that is open behind the Library, whose values the app holds in memory.
    handDuringTurn(f.path, "approval", l, true);
    lookSetOutside(f.path, l);
    showLook(f.path, l);
    if (approval === "changes") {
      // The film's newest note is its review: one still waiting gives way to it.
      dropQueued(f.path);
      queue.push({ path: f.path, text: noteText(f, l.approval_note) });
      keepQueue();
      setRv("notes", f.path, "waiting");
      setRv("drafts", f.path, undefined);
      void pump();
    } else {
      // An approved film's note no longer needs to go.
      dropQueued(f.path);
    }
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    setRv("errors", f.path, `${err.title ?? "The review could not be saved"}. ${err.fix ?? ""}`.trim());
  }
}

/* ------------------------------------------------------------ notes to the films' chats */

/**
 * Notes waiting for the chat to be free (one message runs at a time, the composer's included). Kept
 * between runs: film.json already says Needs changes, so a note the app closed on goes the next
 * time the app is open, and until then the Review screen says it is waiting.
 */
const QUEUE_STORAGE_NAME = "reelwright.review.notes.v1";
interface Waiting {
  path: string;
  text: string;
}
function readQueue(): Waiting[] {
  try {
    const v = JSON.parse(localStorage.getItem(QUEUE_STORAGE_NAME) ?? "[]");
    return Array.isArray(v) ? v.filter((n) => n && typeof n.path === "string" && typeof n.text === "string") : [];
  } catch {
    return [];
  }
}
const queue: Waiting[] = readQueue();
function keepQueue() {
  try {
    if (queue.length) localStorage.setItem(QUEUE_STORAGE_NAME, JSON.stringify(queue));
    else localStorage.removeItem(QUEUE_STORAGE_NAME);
  } catch {
    // kept for this run
  }
}
for (const n of queue) setRv("notes", n.path, "waiting");
function dropQueued(path: string) {
  for (let i = queue.length - 1; i >= 0; i--) if (queue[i].path === path) queue.splice(i, 1);
  keepQueue();
  if (rv.notes[path] === "waiting") setRv("notes", path, undefined);
}
let pumping = false;
async function pump() {
  if (pumping) return;
  pumping = true;
  try {
    // The Library says which films there are (and which have a Reelwright script): nothing goes before it is read.
    while (lib.data && !chat.request) {
      // A film that isn't in the Library now (moved, or another Library folder) keeps its note for when it is.
      const n = queue.find((x) => filmAt(x.path));
      if (!n) break;
      // The note goes with its review: a film that isn't marked Needs changes any more (approved since,
      // here or by its chat at the user's word) has nothing left to ask.
      if (filmAt(n.path)!.approval !== "changes") {
        dropQueued(n.path);
        continue;
      }
      // A chat film (no Reelwright script) is asked as opening it would.
      const sent = await sendToFilmChat(n.path, n.text, filmAt(n.path)!.scenes === 0);
      if (!sent) break;
      const i = queue.indexOf(n);
      if (i >= 0) queue.splice(i, 1);
      keepQueue();
      setRv("notes", n.path, "sent");
    }
  } finally {
    pumping = false;
  }
}
createRoot(() => {
  // A message ended (anyone's): the next note goes.
  createEffect(
    on(
      () => chat.request,
      (r, was) => {
        if (!r && queue.length) window.setTimeout(() => void pump(), 300);
        // The film's chat may have rendered a new preview: the open Review screen plays the newest.
        if (!r && was && rv.open && rv.paths.includes(was.film)) void findSource(was.film, true);
      },
    ),
  );
  // The app opened with notes still waiting from the last run: they go once the Library is read.
  createEffect(
    on(
      () => !!lib.data,
      (read) => {
        if (read && queue.length) window.setTimeout(() => void pump(), 1500);
      },
    ),
  );
  // A film's chat finished a turn: its review as film.json has it now (the user's put back if it changed it).
  lookHooks.after = (path, l, kept) => {
    showLook(path, l);
    if (kept) setRv("kept", path, true);
  };
});
