// The film open in the Studio: its scenes and their times (from film_open),
// its playable media (film_media), the time strip's chapters, its notes, the
// playhead and the scene selection.
import { createSignal } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { isPreview, studio, type FilmMedia, type Note, type SceneView } from "../engine";
import { loadLook } from "./film02";

export interface Scene {
  id: string;
  name: string;
  start: number;
  seconds: number;
  /** Index into the film's chapters. */
  chapter: number;
  narration: string[];
  onScreen: string[];
  template: string;
}
export interface Chapter {
  name: string;
  color: string;
  start: number;
  seconds: number;
}
interface FilmState {
  /** The film folder, or null when no film is open. */
  path: string | null;
  name: string;
  /** What the window title shows after the name: the cut being worked on. */
  cut: string;
  scenes: Scene[];
  chapters: Chapter[];
  total: number;
  playhead: number;
  notes: Note[];
  /** True when the film has no timeline yet, so times are estimates. */
  estimated: boolean;
  /** The finished film and the scene renders, for the player. */
  media: FilmMedia | null;
}

const CHAPTER_COLORS = ["--c3", "--c4", "--c1", "--c2", "--c5", "--c6"];
/** Without a timeline, a sentence is counted as about 3 seconds. */
const SECONDS_PER_SENTENCE = 3;

const EMPTY: FilmState = { path: null, name: "", cut: "", scenes: [], chapters: [], total: 0, playhead: 0, notes: [], estimated: false, media: null };
export const [film, setFilm] = createStore<FilmState>({ ...EMPTY });
export const [selected, setSelected] = createSignal<string[]>([]);
/**
 * A film is opening: from the moment openFilm starts until the new film and its own settings
 * (film.json) are read. Per-film controls are off meanwhile, so none acts on the film being left
 * or shows the defaults for the one arriving (0.9.0 real-app run: "AI sets each clip" pressed right
 * after New film went to the film open before).
 */
export const [loading, setLoading] = createSignal(false);
let opening = 0;

/** Build the Studio's film from film_open's answer. */
export function fromView(path: string, name: string, scenes: (SceneView & { chapter?: string })[], cut = "", keepPlayhead = false): void {
  let t = 0;
  const chapterNames: string[] = [];
  const estimated = scenes.some((s) => s.start == null || s.end == null);
  const list: Scene[] = scenes.map((s) => {
    const seconds = !estimated && s.end != null && s.start != null ? s.end - s.start : Math.max(1, s.narration.length) * SECONDS_PER_SENTENCE;
    const start = !estimated && s.start != null ? s.start : t;
    t = start + seconds;
    // A real film's script has no chapters yet (rw-core's film model will
    // add them), so its time strip shows one segment per scene.
    const ch = s.chapter ?? s.name;
    if (chapterNames[chapterNames.length - 1] !== ch) chapterNames.push(ch);
    return { id: s.id, name: s.name, start, seconds, chapter: chapterNames.length - 1, narration: s.narration, onScreen: s.on_screen, template: s.template };
  });
  const chapters: Chapter[] = chapterNames.map((n, i) => {
    const inIt = list.filter((s) => s.chapter === i);
    return { name: n, color: CHAPTER_COLORS[i % CHAPTER_COLORS.length], start: inIt[0].start, seconds: inIt.reduce((a, s) => a + s.seconds, 0) };
  });
  const playhead = keepPlayhead ? Math.min(film.playhead, t) : 0;
  setFilm({ path, name, cut, scenes: list, chapters, total: t, playhead, notes: film.path === path ? film.notes : [], estimated, media: film.path === path ? film.media : null });
}

/**
 * Leaving a film and coming back (0.9.0): state/places.ts keeps where each film was (its playhead,
 * selection, zoom, docks) when the window opens another one, and puts it back when that film opens
 * again. These run just before the film on screen gives way, and once a film has opened.
 */
const leaveHooks: ((path: string) => void)[] = [];
const arriveHooks: ((path: string) => void)[] = [];
export const onLeaveFilm = (fn: (path: string) => void) => void leaveHooks.push(fn);
export const onArriveFilm = (fn: (path: string) => void) => void arriveHooks.push(fn);
function leaving(next: string | null) {
  if (film.path && film.path !== next) for (const h of leaveHooks) h(film.path);
}

export async function openFilm(path: string, name: string, cut = ""): Promise<void> {
  leaving(path);
  setLoading(++opening > 0);
  try {
    const view = await studio.filmOpen(path);
    fromView(view.path, view.name || name, view.scenes, cut);
    const [notes, media] = await Promise.all([studio.notes(view.path).catch(() => [] as Note[]), studio.filmMedia(view.path).catch(() => null)]);
    setFilm(
      produce((f) => {
        f.notes = notes;
        f.media = media;
        f.playhead = sampleStart(view.scenes.length);
      }),
    );
    setSelected(film.scenes[sceneAt(film.playhead)] ? [film.scenes[sceneAt(film.playhead)].id] : []);
    const looked = loadLook(view.path);
    for (const h of arriveHooks) h(view.path);
    // Open once its own settings are read (loadLook never throws).
    await looked;
  } finally {
    setLoading(--opening > 0);
  }
}

/** Read the open film again (after a job or an edit), keeping the playhead. */
export async function reloadFilm(): Promise<void> {
  const path = film.path;
  if (!path) return;
  const [view, media, notes] = await Promise.all([studio.filmOpen(path), studio.filmMedia(path).catch(() => null), studio.notes(path).catch(() => film.notes)]);
  if (film.path !== path) return;
  fromView(view.path, view.name || film.name, view.scenes, film.cut, true);
  setFilm(
    produce((f) => {
      f.media = media;
      f.notes = notes;
    }),
  );
  // A make may have written subtitle files.
  void loadLook(path);
}

// The preview's sample film opens at 1:48 like the mockups; a real film at 0.
function sampleStart(count: number) {
  if (!isPreview()) return 0;
  return count === 25 ? 108.1 : count === 6 ? 14.03 : 0;
}

export function closeFilm() {
  leaving(null);
  setFilm({ ...EMPTY });
  setSelected([]);
}

/** The index of the scene playing at time t. */
export function sceneAt(t: number): number {
  const i = film.scenes.findIndex((s) => t >= s.start && t < s.start + s.seconds);
  return i < 0 ? Math.max(0, film.scenes.length - 1) : i;
}

let seekHook: (t: number) => void = () => {};
/** The player follows every seek (studio/player-state.ts registers itself). */
export function onSeek(fn: (t: number) => void) {
  seekHook = fn;
}
export function seek(t: number) {
  const to = Math.max(0, Math.min(film.total, t));
  setFilm("playhead", to);
  seekHook(to);
}

/**
 * hh:mm:ss:ff at 60 frames a second, as the time strip shows it: the nearest frame, as the edit's
 * timecode counts (editops tcAt), so a time a hair under a frame (1.15 is 1.1499999...) reads that
 * frame, not the one before.
 */
export function timecode(t: number): string {
  const n = Math.round(Math.max(0, t) * 60);
  const f = n % 60;
  const s = Math.floor(n / 60);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(Math.floor(s / 3600))}:${p(Math.floor(s / 60) % 60)}:${p(s % 60)}:${p(f)}`;
}
export function mmss(t: number): string {
  return `${Math.floor(t / 60)}:${String(Math.floor(t % 60)).padStart(2, "0")}`;
}
