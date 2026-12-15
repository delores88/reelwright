// The Library view's data and selection: read from the Library folder by
// library_scan, filtered by the Projects dock, sorted by any column. Search
// asks the Library index (library_search) and Recent lists the films opened
// most recently in the Studio (library_recents).
import { batch, createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { inTauri, mediaUrl, studio, type FilmDetails, type LibFilm, type Library } from "../engine";

// Every film is in a project (0.9.2): there is no "no project" scope.
export type Scope = { kind: "all" } | { kind: "recent" } | { kind: "needs" } | { kind: "archived" } | { kind: "project"; id: string };
export type SortKey = "name" | "project" | "length" | "status" | "edited";

interface LibState {
  data: Library | null;
  error: string | null;
  scope: Scope;
  search: string;
  sort: SortKey;
  desc: boolean;
  /** Selected film ids, in the order picked. */
  selected: string[];
  /** The last plain-clicked film, for shift-click ranges. */
  anchor: string | null;
  details: FilmDetails | null;
  /** Real poster frames by film path (made from each film's first render, cached in its folder). */
  posters: Record<string, string>;
  /** Films the index found for the search, by path, best first; null with no search. */
  found: string[] | null;
  /** Films opened most recently in the Studio, newest first (library_recents). */
  recent: string[] | null;
}
export const [lib, setLib] = createStore<LibState>({ data: null, error: null, scope: { kind: "all" }, search: "", sort: "edited", desc: true, selected: [], anchor: null, details: null, posters: {}, found: null, recent: null });

/** Poster frames for films that have renders; the browser preview keeps its drawings. */
async function loadPosters(films: LibFilm[]) {
  if (!inTauri()) return;
  const want = films.filter((f) => f.status === "rendered" || f.status === "made").map((f) => f.path);
  if (!want.length) return;
  try {
    for (const [path, poster] of await studio.posters(want)) if (poster) setLib("posters", path, mediaUrl(poster));
  } catch {
    // No posters this time; the drawings stand in.
  }
}
export const [scanning, setScanning] = createSignal(false);
/** A scan is running, the user's or the window's. */
let inflight = false;
/** When the last scan started, and when it finished. */
let lastStart = 0;
let lastScan = 0;

export async function scan() {
  return read(false);
}

/** Read the Library folder (library_scan, which also brings back films put back from the Recycle Bin) and show it.
 *  A quiet read, for the window coming back, shows nothing while it runs: films that didn't change keep their cards,
 *  and a failure leaves the Library as shown (Refresh says what went wrong). */
async function read(quiet: boolean) {
  if (!quiet) setScanning(true);
  inflight = true;
  lastStart = Date.now();
  try {
    const data = await studio.libraryScan();
    batch(() => {
      setLib("data", quiet ? reconcile(data, { key: "id" }) : data);
      setLib("error", null);
    });
    void loadPosters(data.films);
    void loadRecents();
    if (lib.search.trim()) void runSearch(lib.search);
    setLib("selected", (s) => s.filter((id) => data.films.some((f) => f.id === id)));
    if (!lib.selected.length && data.films.length) select(data.films[0].id, "plain");
    else void loadDetails();
  } catch (e) {
    if (!quiet) setLib("error", (e as { detail?: string }).detail ?? "The Library could not be read.");
  } finally {
    if (!quiet) setScanning(false);
    inflight = false;
    lastScan = Date.now();
  }
}

/** At most one scan for the window coming back in this many ms. */
export const FOCUS_GAP_MS = 3000;
/** Signs of one return (the page's focus, the window's own focus event, the page shown again) this close to a scan's
 *  start are that scan's. */
const SAME_RETURN_MS = 1000;

/** While the Library is showing: when the app window comes back, scan the Library folder quietly, so a film put back
 *  from the Recycle Bin in Explorer, or a change made there, shows without a click. At most one scan every
 *  FOCUS_GAP_MS and none while another runs: a return then waits for it, one waiting at a time. Returns the cleanup. */
export function refreshOnFocus(): () => void {
  let timer = 0;
  const attempt = () => {
    timer = 0;
    const wait = inflight ? 500 : lastScan + FOCUS_GAP_MS - Date.now();
    if (wait > 0) timer = window.setTimeout(attempt, wait);
    else void read(true);
  };
  const back = () => {
    if (document.visibilityState === "hidden" || timer || Date.now() - lastStart < SAME_RETURN_MS) return;
    attempt();
  };
  window.addEventListener("focus", back);
  document.addEventListener("visibilitychange", back);
  // The window's own focus event too, in case the page isn't given focus when the window is.
  let gone = false;
  let unlisten: (() => void) | undefined;
  if (inTauri())
    getCurrentWindow()
      .onFocusChanged(({ payload }) => payload && back())
      .then((u) => (gone ? u() : (unlisten = u)))
      .catch(() => {});
  return () => {
    gone = true;
    unlisten?.();
    window.removeEventListener("focus", back);
    document.removeEventListener("visibilitychange", back);
    clearTimeout(timer);
  };
}

const RECENT_MS = 14 * 24 * 3600 * 1000;

async function loadRecents() {
  try {
    setLib("recent", await studio.recents());
  } catch {
    setLib("recent", null);
  }
}
let searchTimer = 0;
async function runSearch(q: string) {
  try {
    const found = await studio.search(q.trim(), null);
    if (lib.search === q) setLib("found", found);
  } catch {
    // The index could not answer: filter by name here instead.
    setLib("found", null);
  }
}
/** The search field: the index answers (name and project), shortly after typing stops. */
export function search(q: string) {
  setLib("search", q);
  window.clearTimeout(searchTimer);
  if (!q.trim()) return setLib("found", null);
  searchTimer = window.setTimeout(() => void runSearch(q), 150);
}
export const STATUS_WORD: Record<LibFilm["status"], string> = { writing: "Writing", script: "Script ready", voiced: "Voiced", rendered: "Scenes rendered", made: "Draft" };
/**
 * A film cut on the Edit timeline: it has an edit and no script. The scan's status for it is "writing"
 * (no script yet), which is not what is happening in it, so its card says Edit (0.9.2).
 */
export const isEditFilm = (f: LibFilm) => f.status === "writing" && !f.scenes && f.edit_clips != null;
export const statusOf = (f: LibFilm) =>
  f.linkedin_posts?.length || f.instagram_posts?.length ? "Published" : (f.review ?? (isEditFilm(f) ? "Edit" : STATUS_WORD[f.status]));
/** Why the card says what it says, for its tooltip. */
export const statusTip = (f: LibFilm): string | undefined =>
  isEditFilm(f) ? `You cut this film on the Edit timeline. ${progressOf(f)[0].toUpperCase()}${progressOf(f).slice(1)}.` : undefined;
/**
 * How far the film has got, after the date on its card: an edit film's clips and whether a video was
 * exported from it; otherwise where it was rendered, or its scenes.
 */
export function progressOf(f: LibFilm): string {
  if (isEditFilm(f)) {
    const n = f.edit_clips ?? 0;
    const made = f.exports ?? 0;
    return `${n} clip${n === 1 ? "" : "s"} · ${made ? "exported" : "not exported"}`;
  }
  if (f.rendered_on) return f.rendered_on === "Not yet" ? "not rendered" : `rendered on ${f.rendered_on}`;
  return `${f.scenes} scene${f.scenes === 1 ? "" : "s"}`;
}
export const projectOf = (f: LibFilm) => lib.data?.projects.find((p) => p.id === f.project) ?? null;
export const colorOf = (f: LibFilm) => projectOf(f)?.color ?? null;
/**
 * Where a film is: its project's name. Every film is in a project (0.9.2); one outside every project (one the start
 * couldn't move yet, or one kept elsewhere on the computer) is named by the folder it is in ("In Videos\Reelwright").
 */
export const placeOf = (f: LibFilm) => {
  const p = projectOf(f);
  if (p) return p.name;
  if (f.project) return f.project;
  const parts = f.path.split("\\").slice(0, -1).filter(Boolean);
  return `In ${parts.length > 2 ? parts.slice(-2).join("\\") : parts.join("\\")}`;
};

export function visible(scope: Scope = lib.scope): LibFilm[] {
  const d = lib.data;
  if (!d) return [];
  const archived = new Set(d.projects.filter((p) => p.archived).map((p) => p.id));
  const q = lib.search.trim().toLowerCase();
  const now = Date.now();
  const s = scope;
  const recent = lib.recent;
  const found = q && lib.found ? new Set(lib.found) : null;
  const list = d.films.filter((f) => {
    const inArchive = !!f.archived || (f.project != null && archived.has(f.project));
    if (s.kind === "archived") return inArchive;
    if (inArchive) return false;
    // Recent: the films opened most recently (the index), or edited in the last two weeks before any was opened.
    if (s.kind === "recent" && (recent?.length ? !recent.includes(f.path) : now - f.edited_ms > RECENT_MS)) return false;
    if (s.kind === "needs" && !f.needs_you) return false;
    if (s.kind === "project" && f.project !== s.id) return false;
    if (found) return found.has(f.path);
    return !q || f.name.toLowerCase().includes(q) || (projectOf(f)?.name.toLowerCase().includes(q) ?? false);
  });
  if (s.kind === "recent" && recent?.length && lib.sort === "edited") return [...list].sort((a, b) => recent.indexOf(a.path) - recent.indexOf(b.path));
  const key: Record<SortKey, (f: LibFilm) => string | number> = {
    name: (f) => f.name.toLowerCase(),
    project: (f) => projectOf(f)?.name.toLowerCase() ?? "~",
    length: (f) => f.seconds ?? -1,
    status: (f) => statusOf(f),
    edited: (f) => f.edited_ms,
  };
  const k = key[lib.sort];
  return [...list].sort((a, b) => {
    const x = k(a),
      y = k(b);
    const c = x < y ? -1 : x > y ? 1 : 0;
    return lib.desc ? -c : c;
  });
}

/** Desktop list selection: click, ctrl-click to add or remove, shift-click for a range. */
export function select(id: string, how: "plain" | "ctrl" | "shift" | "keep") {
  if (how === "keep" && lib.selected.includes(id)) return;
  if (how === "ctrl") {
    setLib("selected", (s) => (s.includes(id) ? s.filter((x) => x !== id) : [...s, id]));
  } else if (how === "shift" && lib.anchor) {
    const ids = visible().map((f) => f.id);
    const [a, b] = [ids.indexOf(lib.anchor), ids.indexOf(id)].sort((m, n) => m - n);
    setLib("selected", a < 0 ? [id] : ids.slice(a, b + 1));
  } else {
    setLib({ selected: [id], anchor: id });
  }
  void loadDetails();
}

/** Films outside archived projects, and the projects that are not archived. */
export const activeFilms = () => visible({ kind: "all" }).length;
export const activeProjects = () => (lib.data?.projects ?? []).filter((p) => !p.archived).length;

export const selectedFilms = () => (lib.data?.films ?? []).filter((f) => lib.selected.includes(f.id));

/** The selection keeps only films the Library shows now (0.9.2): after choosing another project, Details, Delete and
 *  the right-click menu never act on a film of the project left behind (an empty project showed another's film). */
export function keepSelectionInView() {
  const shown = new Set(visible().map((f) => f.id));
  const kept = lib.selected.filter((id) => shown.has(id));
  if (kept.length === lib.selected.length) return;
  setLib({ selected: kept, anchor: lib.anchor && shown.has(lib.anchor) ? lib.anchor : null });
  void loadDetails();
}

async function loadDetails() {
  const sel = selectedFilms();
  if (sel.length !== 1) {
    setLib("details", null);
    return;
  }
  try {
    setLib("details", await studio.filmDetails(sel[0].path));
  } catch {
    setLib("details", null);
  }
}

export function ago(ms: number): string {
  if (!ms) return "";
  const d = new Date(ms);
  const now = new Date();
  const time = d.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
  if (d.toDateString() === now.toDateString()) return `Today ${time}`;
  return d.toLocaleDateString("en-US", { month: "short", day: "numeric" });
}
export function gb(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${Math.round(bytes / 1024 ** 2)} MB`;
  if (bytes > 0) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return "0 KB";
}
