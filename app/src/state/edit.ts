// The Edit dock's state (0.7.0): the film's timeline (edit/timeline.json) as the Studio edits it.
// Every change is applied here at once and saved behind it, one save at a time, each carrying the
// revision it started from; a refused save (the chat changed the file) reloads the newest version.
// Undo is the engine's (timeline_undo, from edit/.versions); Redo saves again what Undo took back, as its
// answer says (a change of the chat's it took back before the dock showed it too).
// Undo's button is on when the engine's last answer said Undo can go back (can_undo, in every
// answer), so it offers exactly what Ctrl+Z does; Redo's is on while Redo has a step to save.
// The chat's own edits arrive as `timeline-changed` and reload without losing the selection.
import { batch, createEffect, createRoot, createSignal, on } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { inTauri, isPreview, mediaUrl, studio } from "../engine";
import { timeline as api, isStale, type Interchange, type NewFrom, type Revision, type Timeline, type TimelineDoc } from "../engine/timeline";
import type { Format } from "./finish";
import { useCard } from "./card";
import { film, seek as seekPlayer } from "./film";
import { isOpen } from "./ui";
import * as ops from "./editops";
import { describeChange } from "./describe";
import { setTranscriptFocus } from "./transcript";

interface EdState {
  /** The film whose edit is loaded. */
  path: string | null;
  loading: boolean;
  /** Read once for this film (a null timeline then means the film has no edit yet). */
  loaded: boolean;
  revision: Revision | null;
  /** Saves still on their way. */
  saving: number;
  rendering: null | "preview" | "final";
  pct: number;
  /** The newest preview render (film-relative) and the revision it was made from. */
  preview: string | null;
  previewRev: Revision | null;
  /** Files this session exported, film-relative, newest first (Import offers them). */
  exports: string[];
  /** The file the note is about, when the note says an export was made: what its Play and Show in folder buttons open. */
  made: MadeFile | null;
  /** What the dock says under its toolbar: the last thing that happened that the user should know. */
  note: string | null;
  /** The engine's can_undo from its last answer about this film's edit. */
  canUndo: boolean;
}
export const [ed, setEd] = createStore<EdState>({ path: null, loading: false, loaded: false, revision: null, saving: 0, rendering: null, pct: 0, preview: null, previewRev: null, exports: [], made: null, note: null, canUndo: false });

/** The timeline the dock draws: the committed one, or a drag's preview of the next one. Keyed by id. */
export const [view, setView] = createStore<{ tl: Timeline | null }>({ tl: null });
/** The committed timeline as a plain object: what operations start from. */
let current: Timeline | null = null;
export const committed = () => current;
const [version, setVersion] = createSignal(0);
/** Changes whenever the committed timeline does. */
export const edVersion = version;
/** Counts the times the user replaced the edit whole (a new edit, an import): every clip on it is new then (state/firstpass.ts). */
let replacedCount = 0;
export const edReplaced = () => replacedCount;

export const [sel, setSel] = createSignal<string[]>([]);
/** The edit's playhead, in timeline seconds. */
export const [ph, setPh] = createSignal(0);

/**
 * Leaving a film and coming back (0.9.0). What each film's edit had that the window would otherwise
 * forget when another film opens: its newest preview render and this session's exports. And the one
 * render running, with the film that started it: it keeps going when that film is left, another
 * film's dock does not show it as its own, and what it made waits for its film.
 */
const keptOf = new Map<string, { preview: string | null; previewRev: Revision | null; exports: string[] }>();
export const [rendering, setRendering] = createSignal<{ path: string; name: string; quality: "preview" | "final"; pct: number } | null>(null);
/** Where the dock was looking (Studio/Edit.tsx tells its zoom and scroll), and views waiting to be put back, by film. */
export interface EditPlace {
  pps: number;
  scrollX: number;
  ph: number;
  sel: string[];
}
export const editPlace = {
  view: (): { pps: number; scrollX: number } | null => null,
  waiting: new Map<string, EditPlace>(),
};
/** Films whose preview finished while another film was on screen: it plays when the film's edit is read again. */
const unseen = new Set<string>();
/** The shell's status line, for a render of a film that is no longer on screen (set by shell/actions.ts). */
export const editHooks = { tell: (_text: string) => {} };
function keep() {
  if (ed.path) keptOf.set(ed.path, { preview: ed.preview, previewRev: ed.previewRev, exports: [...ed.exports] });
}

/** Redo's steps (the timelines Undo took back), newest last; `redoCount` lets the Redo button follow them. */
let redoStack: Timeline[] = [];
const [redoCount, setRedoCount] = createSignal(0);
function setRedo(stack: Timeline[]) {
  redoStack = stack;
  setRedoCount(stack.length);
}
let gen = 0;
let chain: Promise<void> = Promise.resolve();
const settled = () => chain;

/** What the engine said, whole: what happened, why, and what to do about it ("close it, then press Undo again"). */
const why = (e: unknown, fallback: string) => {
  const err = e as { title?: string; detail?: string; fix?: string } | null;
  return err?.title ? [`${err.title}.`, err.detail, err.fix].filter(Boolean).join(" ") : fallback;
};
export const say = (note: string | null) => setEd("note", note);
/** A file an export just made: the film's folder, the file from that folder ("out/timeline-1.mp4"), and whether it plays. */
export interface MadeFile {
  film: string;
  rel: string;
  note: string;
  video: boolean;
}
/** Say an export was made, and keep which file it is for the note's buttons. */
const sayMade = (film: string, rel: string, note: string, video: boolean) => setEd({ note, made: { film, rel, note, video } });
/** The exported file the note on screen is about, or null: gone as soon as the note says something else or another film is open. */
export const madeNow = (): MadeFile | null => (ed.made && ed.made.note === ed.note && ed.made.film === ed.path ? ed.made : null);
/** What the last Undo said ("Nothing to undo…", "Undo took back a change the chat had just made…"): words about that
 * step, which the next change makes untrue. */
let undoSaid: string | null = null;
/** The edit changed (by hand, Redo, the Transcript panel): what Undo said is done with, and goes. Other notes stay. */
function changedSinceUndo() {
  if (undoSaid !== null && ed.note === undoSaid) say(null);
  undoSaid = null;
}

/** Draw a timeline (a drag's preview, or the committed one again). */
export function show(tl: Timeline | null) {
  setView("tl", tl ? reconcile(structuredClone(tl), { key: "id" }) : null);
}
function setCurrent(tl: Timeline | null) {
  current = tl;
  show(tl);
  setVersion((v) => v + 1);
  // Items that are gone leave the selection; the rest of it stays.
  if (tl) {
    // An edit made shorter (the chat, Undo, a change by hand) takes the playhead back to its new end.
    const end = ops.total(tl);
    if (ph() > end) setPh(end);
    const ids = ops.allIds(tl);
    setSel((s) => (s.every((id) => ids.has(id)) ? s : s.filter((id) => ids.has(id))));
  } else setSel([]);
}

/**
 * Read the film's edit (on opening the dock or the film, after a refused save, or when the chat changed it).
 * The edit as read when the dock now shows it; null when something newer (an Undo) came first, or the read failed.
 * When the edit before someone else's change couldn't be kept as a version, the dock says so, after any note it keeps.
 */
export async function load(path: string | null, keepNote = false): Promise<TimelineDoc | null> {
  if (!path) {
    gen++;
    keep();
    setEd({ path: null, loaded: false, revision: null, preview: null, previewRev: null, exports: [], note: null, canUndo: false, rendering: null, pct: 0 });
    setRedo([]);
    setCurrent(null);
    return null;
  }
  const g = ++gen;
  const fresh = ed.path !== path;
  if (fresh) keep();
  const kept = keptOf.get(path);
  const run = rendering();
  const mine = run?.path === path ? run : null;
  setEd({
    path,
    loading: true,
    ...(fresh ? { loaded: false, preview: kept?.preview ?? null, previewRev: kept?.previewRev ?? null, exports: kept?.exports ?? [], canUndo: false, rendering: mine?.quality ?? null, pct: mine?.pct ?? 0 } : {}),
    ...(keepNote ? {} : { note: null }),
  });
  if (fresh) {
    setRedo([]);
    setCurrent(null);
    setPh(0);
  }
  try {
    const doc = await api.get(path);
    if (g !== gen || ed.path !== path) return null;
    // The playhead the film was left at, read before setCurrent: that runs the Edit dock's fit-once
    // effect, which takes the kept place (and its playhead) out of editPlace.waiting.
    const backPh = fresh ? editPlace.waiting.get(path)?.ph : undefined;
    setEd({ revision: doc.revision, loaded: true, canUndo: doc.can_undo });
    setCurrent(doc.timeline);
    if (doc.not_kept) say(keepNote && ed.note ? `${ed.note} ${doc.not_kept}` : doc.not_kept);
    // A preview that finished while the film was not on screen plays now, as it would have then,
    // from where the film was left, when the edit is still the one it shows.
    if (fresh && unseen.delete(path) && ed.preview && ed.previewRev === doc.revision) void playIn(path, ed.preview, backPh ?? 0, true);
    return doc;
  } catch (e) {
    if (g !== gen) return null;
    setEd({ loaded: true });
    say(why(e, "The film's edit could not be read."));
    return null;
  } finally {
    if (g === gen) setEd("loading", false);
  }
}

/** Apply a change: drawn now, saved behind it. Any new change clears Redo. */
export function commit(next: Timeline, keepRedo = false) {
  if (!ed.path || !current || next === current) return;
  if (!keepRedo) setRedo([]);
  changedSinceUndo();
  setCurrent(next);
  save(next);
}

/**
 * Tell the rest of the window (the Transcript panel) that the file on disk is now this timeline at
 * this revision, so its next change carries the right base, with the engine's can_undo after the
 * write. Every write from this store sends it; the listener below ignores a revision it already
 * holds, so it does not loop.
 */
function announce(path: string, timeline: Timeline | null, revision: Revision, canUndo: boolean) {
  window.dispatchEvent(new CustomEvent("rw-timeline-saved", { detail: { path, timeline, revision, canUndo } }));
}

function save(tl: Timeline) {
  const path = ed.path!;
  const g = gen;
  setEd("saving", (n) => n + 1);
  chain = chain.then(async () => {
    try {
      if (g !== gen || ed.path !== path || ed.revision === null) return;
      const r = await api.save(path, tl, ed.revision);
      if (g === gen) {
        tookBack = null;
        setEd({ revision: r.revision, canUndo: r.can_undo });
        announce(path, tl, r.revision, r.can_undo);
        // The edit this save replaced couldn't be kept as a version: the engine holds it, and the dock says so.
        if (r.not_kept) say(r.not_kept);
      }
    } catch (e) {
      if (g !== gen) return;
      // Anything queued behind this save was built on the refused state: it is dropped with it.
      gen++;
      setRedo([]);
      say(isStale(e) ? "The edit changed since you opened it, so your last change was not saved. It now shows the newest version." : why(e, "The edit could not be saved. It now shows the version on disk."));
      await load(path, true);
    } finally {
      setEd("saving", (n) => Math.max(0, n - 1));
    }
  });
}

/**
 * The revision of the change the last Undo took back, until the next save: the watcher can report that change
 * after Undo took it back (it looked just before), and the report then changes nothing.
 */
let tookBack: Revision | null = null;

/**
 * Undo the newest saved change (the engine's version history, so the chat's edits undo too). What it says for the
 * status bar comes back: "Undid: Split walkthrough.mov." or "Nothing to undo. …" (0.9.0; it said nothing, and Nothing
 * to undo stayed in the dock until the edit changed, hours later if it didn't).
 */
export async function undo(): Promise<string | null> {
  const path = ed.path;
  if (!path || !current) return null;
  await settled();
  const had = ed.revision;
  try {
    const doc = await api.undo(path);
    if (ed.path !== path) return null;
    gen++;
    // Redo saves what Undo took back, as the file held it: the chat's change too, when Undo took that back
    // before the watcher told the dock (0.8.2; Redo used to save what the dock showed, and the chat's change was lost).
    if (doc.took_back) setRedo([...redoStack, doc.took_back]);
    tookBack = doc.took_back_revision;
    const shown = current;
    setEd({ revision: doc.revision, canUndo: doc.can_undo });
    setCurrent(doc.timeline);
    announce(path, doc.timeline, doc.revision, doc.can_undo);
    // A revision the dock never had: the change Undo took back is one it never showed, and the dock says so.
    const unseen = doc.took_back_revision !== had;
    undoSaid = unseen ? `Undo took back a change the chat had just made, before it showed here.${doc.took_back ? " Redo puts it back." : ""}` : null;
    say(undoSaid);
    return unseen ? null : `Undid: ${describeChange(doc.timeline, shown)}.`;
  } catch (e) {
    if (ed.path !== path) return null;
    // Nothing to undo is an answer, for the status bar. Why Undo couldn't (a kept version another program holds)
    // stays in the dock with what to do; a Redo or a change by hand clears it (0.8.2).
    const words = why(e, "Nothing to undo.");
    const plain = (e as { title?: string } | null)?.title === "Nothing to undo";
    changedSinceUndo();
    if (!plain) {
      undoSaid = words;
      say(words);
    }
    // The engine said no (its kept versions went, or none could be read): read the edit again, so
    // the button takes the engine's answer rather than offering Undo again.
    await load(path, true);
    return plain ? words : null;
  }
}
export const canRedo = () => redoCount() > 0;
/** Redo: save the timeline the last Undo took back. What it says for the status bar comes back ("Redid: …", 0.9.0). */
export async function redo(): Promise<string | null> {
  if (!redoStack.length || !ed.path) return null;
  // Saves on their way go first, and the step is taken after them: a save the chat's change refuses drops Redo's
  // steps, this one's too (0.8.2; it was taken before, so a second Redo saved over the chat's change).
  await settled();
  const next = redoStack.at(-1);
  if (!next || !ed.path) return null;
  setRedo(redoStack.slice(0, -1));
  const what = describeChange(current, next);
  // commit() clears what Undo said ("Redo puts it back", "Nothing to undo"); other notes stay.
  commit(next, true);
  setVersion((v) => v + 1);
  return `Redid: ${what}.`;
}

/** A new edit for the film: its chat-made clips in order, its assets, or nothing. */
export async function createEdit(from: NewFrom) {
  const path = ed.path ?? film.path;
  if (!path) return;
  await settled();
  try {
    const doc = await api.create(path, from);
    if (film.path !== path) return;
    gen++;
    replacedCount++;
    setRedo([]);
    setEd({ path, revision: doc.revision, loaded: true, canUndo: doc.can_undo, note: doc.not_kept ?? null });
    setCurrent(doc.timeline);
    announce(path, doc.timeline, doc.revision, doc.can_undo);
    setSel([]);
    setPh(0);
  } catch (e) {
    say(why(e, "The new edit could not be made."));
  }
}

/** The player is showing the newest preview render of this edit. */
export const playerOnEdit = () => {
  const c = playerClip();
  return !!c && !!ed.preview && c.film === ed.path && c.path === ed.preview;
};
// Set by studio/Edit.tsx (it imports the player), so this module stays free of the player's imports.
let playerClip: () => { film: string; path: string } | null = () => null;
/**
 * Put the film's preview `rel` in the player at `at` (null: where the edit's playhead is once it's in). `start`: it
 * plays a moment later, as a new preview does; else it's paused there, and whatever the player was playing stops.
 */
let playIn: (path: string, rel: string, at: number | null, start: boolean) => Promise<void> = async () => {};
export function bindPlayer(clip: typeof playerClip, play: typeof playIn) {
  playerClip = clip;
  playIn = play;
}
/**
 * Put the edit in the player (0.9.2, the panels' "Change <clip> in the film"), at `at` when given: its
 * newest preview when there is one, else a new preview, which plays when it is made.
 */
export function showEditInPlayer(at: number | null) {
  const path = ed.path;
  if (!path) return;
  if (at !== null) setPh(Math.max(0, at));
  // Paused on the clip the tools are about to change (the player's own start flag came with the one-playhead fix).
  if (ed.preview) void playIn(path, ed.preview, ph(), false);
  else void renderEdit("preview");
}
/** The preview render is older than the edit. */
export const previewStale = () => !!ed.preview && ed.previewRev !== ed.revision;
/** Where the Edit dock last put its playhead past the end of a shorter preview in the player, if it is still there. */
let pastEnd: number | null = null;
export const heldPastPreview = () => pastEnd !== null && Math.abs(ph() - pastEnd) < 1e-6;

/** The open film's edit has a preview, and the player shows something else (a clip from the Scenes dock or the chat). */
export const previewAway = () => !!ed.preview && !!ed.path && ed.path === film.path && !playerOnEdit();
let bringing: Promise<boolean> | null = null;
/**
 * Put the edit's preview back in the player, paused at the edit's playhead, so there is one playhead again:
 * true once it's there. A move of the playhead while it's on its way doesn't send another; it comes in where the
 * playhead is then. Where the preview's file can't be read (gone from the film's out folder), the player stays as it is.
 */
export function previewBack(): Promise<boolean> {
  if (bringing) return bringing;
  const path = ed.path;
  const rel = ed.preview;
  if (!path || !rel || path !== film.path) return Promise.resolve(false);
  // Its length isn't known until it's in: a playhead past its end stays where it was put, the player at its last frame.
  pastEnd = ph();
  bringing = playIn(path, rel, null, false)
    .then(
      () => playerOnEdit(),
      () => false,
    )
    .finally(() => {
      bringing = null;
    });
  return bringing;
}

/**
 * Move the edit's playhead, and the player's: when the player shows this edit's preview it seeks; when it shows
 * something else, the preview comes back into it at the playhead (previewBack). `own`: the Edit dock playing on its
 * own (no preview to play), which leaves the player as it is.
 */
export function seekEdit(t: number, own = false) {
  const end = current ? ops.total(current) : 0;
  const to = Math.max(0, Math.min(Math.max(end, 0), t));
  const onEdit = playerOnEdit();
  const away = !own && previewAway();
  // The player stops at a shorter preview's last frame; the edit's playhead stays where it was put. (A preview
  // coming back may be shorter too: its length isn't known yet.)
  pastEnd = away || (onEdit && film.total > 0 && to > film.total) ? to : null;
  // Both at once, so the player's playhead isn't read half-way (the edit's moved, the player's not yet).
  batch(() => {
    setPh(to);
    if (onEdit) seekPlayer(to);
  });
  if (away) void previewBack();
}

/** Render the edit: a preview plays in the player; a final goes to the film's out folder. */
export async function renderEdit(quality: "preview" | "final", format: Format = "h264") {
  const path = ed.path;
  if (!path || !current || ed.rendering) return;
  // One render at a time: another film's goes on while that film is not on screen.
  const other = rendering();
  if (other) return say(`${other.name}'s edit is still rendering (${Math.round(other.pct)}%). Render this one when it finishes.`);
  await settled();
  const rev = ed.revision;
  const name = film.path === path ? film.name : path.split(/[\\/]/).pop() ?? "";
  setRendering({ path, name, quality, pct: 0 });
  setEd({ rendering: quality, pct: 0 });
  say(null);
  // The film may have been left meanwhile: what it made waits for it, and the status line says so.
  const here = () => ed.path === path;
  try {
    const rel = await api.render(path, quality, format, quality === "final" && useCard());
    if (quality === "preview") {
      if (here()) {
        setEd({ preview: rel, previewRev: rev });
        await playIn(path, rel, ph(), true);
      } else {
        keptOf.set(path, { ...(keptOf.get(path) ?? { exports: [] }), preview: rel, previewRev: rev });
        unseen.add(path);
        editHooks.tell(`${name}'s preview is ready. It plays when you go back to ${name}.`);
      }
    } else if (here()) sayMade(path, rel, `Exported to ${rel}.`, true);
    else editHooks.tell(`${name}'s edit is exported, to ${rel}. It is in the Library, under that film's Exports.`);
  } catch (e) {
    if (here()) say(why(e, "The edit could not be rendered."));
    else editHooks.tell(`${name}: ${why(e, "the edit could not be rendered.")}`);
  } finally {
    setRendering(null);
    if (here()) setEd({ rendering: null, pct: 0 });
  }
}

export const EXPORTS: { to: Interchange; label: string; note: string }[] = [
  { to: "otio", label: "OpenTimelineIO (.otio) for DaVinci Resolve", note: "Resolve: File > Import > Timeline" },
  { to: "fcpxml", label: "FCPXML for Final Cut Pro", note: "Final Cut: File > Import > XML" },
  { to: "xml", label: "XML for Premiere Pro", note: "Premiere: File > Import" },
  { to: "edl", label: "EDL (CMX 3600, picture only)", note: "One video track, for any editor" },
];
export async function exportEdit(to: Interchange) {
  const path = ed.path;
  if (!path || !current) return;
  await settled();
  try {
    const rel = await api.export(path, to);
    setEd("exports", (x) => [rel, ...x.filter((p) => p !== rel)]);
    sayMade(path, rel, `Exported to ${rel}. ${EXPORTS.find((e) => e.to === to)?.note ?? ""}.`, false);
  } catch (e) {
    say(why(e, "The edit could not be exported."));
  }
}
export async function importEdit(file: string) {
  const path = ed.path ?? film.path;
  if (!path) return;
  await settled();
  try {
    const doc = await api.import(path, file);
    gen++;
    replacedCount++;
    setRedo([]);
    setEd({ path, revision: doc.revision, loaded: true, canUndo: doc.can_undo });
    setCurrent(doc.timeline);
    announce(path, doc.timeline, doc.revision, doc.can_undo);
    setSel([]);
    say([doc.can_undo ? `Imported ${file}. Undo puts the previous edit back.` : `Imported ${file}.`, doc.not_kept].filter(Boolean).join(" "));
  } catch (e) {
    say(why(e, "That file could not be imported."));
  }
}

/* ------------------------------------------------------------ source lengths */

/** By film and file: two films can each have a different file at the same path. */
const lengths = new Map<string, number | null>();
const lengthKey = (film: string, source: string) => `${film}|${source}`;
/** A source's length in seconds when known (the asset index, or the file's own metadata), in the open edit's film. */
export const ctx: ops.Ctx = {
  srcDur: (source) => {
    const v = ed.path ? lengths.get(lengthKey(ed.path, source)) : undefined;
    if (v === undefined) probe(source);
    return v ?? undefined;
  },
};
export function knowLength(film: string, source: string, seconds: number | null) {
  if (seconds && seconds > 0) lengths.set(lengthKey(film, source), seconds);
}
const AUDIO = /\.(wav|mp3|m4a|aac|flac|ogg|opus)$/i;
function probe(source: string) {
  const path = ed.path;
  if (!path || lengths.has(lengthKey(path, source)) || (!inTauri() && !isPreview())) return;
  const key = lengthKey(path, source);
  lengths.set(key, null);
  void studio
    .harnessMedia(path, source)
    .then((m) => {
      const el = document.createElement(AUDIO.test(source) ? "audio" : "video");
      el.preload = "metadata";
      el.muted = true;
      el.onloadedmetadata = () => {
        if (Number.isFinite(el.duration) && el.duration > 0) lengths.set(key, el.duration);
        el.removeAttribute("src");
        el.load();
      };
      el.src = mediaUrl(m);
    })
    .catch(() => {});
}

/* ------------------------------------------------------------ wiring */

/** The panels that change a clip in the edit of a film made by its chats (0.9.2). */
const CLIP_PANELS = ["look", "mixer", "contents"] as const;

createRoot(() => {
  // The Transcript panel shows the words of the selected clip (its picture before its sound), or
  // follows the playhead when nothing selected has words: only footage dropped into the film's assets does.
  createEffect(
    on(sel, (ids) => {
      const tl = current;
      const hits = tl ? ids.map((id) => ops.find(tl, id)).filter((h) => !!h && h.item.kind === "clip" && h.item.source.startsWith("assets/")) : [];
      const pick = hits.find((h) => h!.track.kind === "video") ?? hits[0];
      setTranscriptFocus(pick?.item.id ?? null);
    }),
  );
  // Load the edit while the dock is open, for the film that is open. And (0.9.2) while Look, the Audio
  // mixer or Layers is open on a film made by its chats: when that film has an edit, those panels change
  // its clips (state/clipfx.ts), so they need it read whether or not the Edit timeline is on screen.
  // (Read only with the Edit timeline open, they changed the file in the player, which the export doesn't have.)
  createEffect(
    on(
      () => [film.path, isOpen("edit") || (!!film.path && !film.scenes.length && CLIP_PANELS.some(isOpen))] as const,
      ([path, open]) => {
        if (!open) return;
        if (path !== ed.path || !ed.loaded) void load(path);
      },
    ),
  );
  if (inTauri() || isPreview()) {
    void api.onProgress((p) => {
      const run = rendering();
      if (!run) return;
      setRendering({ ...run, pct: p });
      if (ed.path === run.path && ed.rendering) setEd("pct", p);
    });
    // The chat (or anyone else) wrote the file: read it again, keeping the selection and the playhead.
    void api.onChanged(async (e) => {
      if (!ed.path || e.path !== ed.path) return;
      await settled();
      if (e.revision === ed.revision) return;
      // A change Undo has already taken back (the watcher looked just before): Redo has it, and nothing changed since.
      if (e.revision === tookBack) {
        tookBack = null;
        return;
      }
      setRedo([]);
      // The engine kept the edit from before the chat's change as a version (none when the film had no edit),
      // and its answer to this read says so: Undo, the button too, takes the change back only when it can.
      // An Undo that answered while this read was on its way said what happened; the read then shows nothing.
      // When the edit before the chat's change couldn't be kept as a version, the report or the read says so, and so does the dock.
      const doc = await load(ed.path, true);
      if (doc) say(["The chat changed the edit. It now shows that version; your selection is kept.", e.not_kept ?? doc.not_kept].filter(Boolean).join(" "));
    });
  }
  // The Transcript panel cut words (transcript_cut saved the file): take its timeline as it is.
  window.addEventListener("rw-timeline-saved", (ev) => {
    const d = (ev as CustomEvent<{ path: string; timeline: Timeline | null; revision: Revision; canUndo: boolean }>).detail;
    if (!d || !ed.path || d.path !== ed.path || d.revision === ed.revision) return;
    void settled().then(() => {
      if (ed.path !== d.path) return;
      setRedo([]);
      changedSinceUndo();
      setEd({ revision: d.revision, canUndo: d.canUndo });
      setCurrent(d.timeline);
    });
  });
});
