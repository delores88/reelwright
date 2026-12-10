// Getting around (0.7.0): the four workspaces in the title bar's switcher, and the one way back to
// the edit view (the open film with its player, chat and docks) from anywhere: a review area, the
// animation editor, the Library, Socials or Machines. The window remembers the view and the film
// between runs (state/ui.ts), so a restart comes back to the same place.
import { createEffect, createRoot, createSignal, on } from "solid-js";
import { film } from "../state/film";
import { lib } from "../state/library";
import { onMoved } from "../state/moved";
import { lastLeft } from "../state/places";
import { closeReview, review } from "../state/review";
import { openSocials } from "../state/socialsNav";
import { setUi, ui, VIEW_NAMES, type View } from "../state/ui";
import { animOpen, closeAnimator } from "../studio/Animate";
import { openLibFilm, show } from "./actions";

/** The switcher's order follows the shortcuts (Ctrl+1 to Ctrl+4). */
export const VIEWS: { id: View; icon: string; command: string }[] = [
  { id: "studio", icon: "studio", command: "view.studio" },
  { id: "library", icon: "library", command: "view.library2" },
  { id: "machines", icon: "machines", command: "view.machines" },
  { id: "socials", icon: "globe", command: "view.socials" },
];

/** On the edit view itself: no other workspace, review area or animation editor in front of it. */
export const atEdit = () => ui.view === "studio" && !animOpen() && !review.open;

/** Back to the edit view, closing whatever is in front of it (the animation editor saves its shot). */
export function goEdit() {
  closeReview();
  void closeAnimator();
  setUi("view", "studio");
}

/** A workspace from the switcher or its shortcut. The animation editor covers every workspace, so it closes first. */
export function goView(v: View) {
  if (v === "studio") return goEdit();
  void closeAnimator();
  if (v === "socials") openSocials();
  else show(v);
}

// The open film is remembered for the next start; closing it (File > Close film) forgets it.
createRoot(() => {
  createEffect(() => {
    if (film.path) setUi("lastFilm", { path: film.path, name: film.name });
  });
});

/* ------------------------------------------------------------ the films used last, and Back (0.9.0) */

const RECENT_KEY = "reelwright.recent.v1";
function loadRecent(): { path: string; name: string }[] {
  try {
    const v = JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x) => x && typeof x.path === "string" && typeof x.name === "string").slice(0, 20) : [];
  } catch {
    return [];
  }
}
/** The films opened, the one on screen first (Ctrl+Tab, the switcher's Recent films), kept between runs. */
const [recent, setRecent] = createSignal(loadRecent());
// A film moved into a project keeps its place among the films used last (state/moved.ts).
onMoved((moves) => {
  const next = recent().map((r) => ({ ...r, path: moves.find((m) => m.from === r.path)?.to ?? r.path }));
  setRecent(next);
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    // not kept this time
  }
});
/** Whether Ctrl is held now (Ctrl+Tab opens the film it stopped on when Ctrl is let go). */
let ctrlDown = false;
export const ctrlHeld = () => ctrlDown;
export const recentFilms = recent;

/** A place to go back to: a workspace, and the film open there. */
export interface Place {
  view: View;
  film: { path: string; name: string } | null;
}
const [backStack, setBackStack] = createSignal<Place[]>([]);
const [fwdStack, setFwdStack] = createSignal<Place[]>([]);
/**
 * An edit view whose film is gone from the Library (deleted, or moved in Explorer) can't be gone back to:
 * Back passes over it. Another workspace still can, whatever film was open beside it.
 */
const there = (p: Place) => p.view !== "studio" || !p.film || !lib.data || lib.data.films.some((f) => f.path === p.film!.path);
const lastThere = (s: Place[]) => {
  for (let i = s.length - 1; i >= 0; i--) if (there(s[i])) return i;
  return -1;
};
/** Where Back goes (Alt+Left, the mouse's back button, the title bar's Back), or null. */
export const back = () => backStack()[lastThere(backStack())] ?? null;
export const forward = () => fwdStack()[lastThere(fwdStack())] ?? null;
/** A place in words: the film, or the workspace off the edit view ("Library"). */
export const placeName = (p: Place) => (p.view === "studio" ? (p.film?.name ?? "the edit view") : VIEW_NAMES[p.view]);
let moving = false;
const same = (a: Place, b: Place) => a.view === b.view && a.film?.path === b.film?.path;

async function goTo(p: Place) {
  moving = true;
  try {
    const f = p.film ? lib.data?.films.find((x) => x.path === p.film!.path) : null;
    if (f && f.path !== film.path) await openLibFilm(f);
    if (p.view === "studio") goEdit();
    else goView(p.view);
  } finally {
    moving = false;
  }
}
/** Back to where the window was before (a film, or a workspace). */
export async function goBack() {
  const i = lastThere(backStack());
  if (i < 0) return;
  const to = backStack()[i];
  setBackStack((s) => s.slice(0, i));
  setFwdStack((s) => [...s, here()]);
  await goTo(to);
}
export async function goForward() {
  const i = lastThere(fwdStack());
  if (i < 0) return;
  const to = fwdStack()[i];
  setFwdStack((s) => s.slice(0, i));
  setBackStack((s) => [...s, here()]);
  await goTo(to);
}
const here = (): Place => ({ view: ui.view, film: film.path ? { path: film.path, name: film.name } : null });

/**
 * Choosing a project goes to it: its film used last this run, else its newest. False when it has no films
 * (the film on screen stays).
 */
export function goProject(id: string | null): boolean {
  const inIt = (lib.data?.films ?? []).filter((f) => (f.project ?? null) === id && !f.archived);
  if (!inIt.length) return false;
  if (inIt.some((f) => f.path === film.path)) return true;
  const last = lastLeft(inIt.map((f) => f.path));
  const order = recent().map((r) => r.path);
  const used = inIt.filter((f) => order.includes(f.path)).sort((a, b) => order.indexOf(a.path) - order.indexOf(b.path))[0];
  const next = inIt.find((f) => f.path === last) ?? used ?? [...inIt].sort((a, b) => (b.edited_ms ?? 0) - (a.edited_ms ?? 0))[0];
  void openLibFilm(next);
  return true;
}

createRoot(() => {
  window.addEventListener("keydown", (e) => (ctrlDown = e.ctrlKey), true);
  window.addEventListener("keyup", (e) => (ctrlDown = e.key === "Control" ? false : e.ctrlKey), true);
  window.addEventListener("blur", () => (ctrlDown = false));
  // The mouse's back and forward buttons go back and forward, as in a browser.
  window.addEventListener("mouseup", (e) => {
    if (e.button !== 3 && e.button !== 4) return;
    e.preventDefault();
    void (e.button === 3 ? goBack() : goForward());
  });
  // Every film opened goes to the front of the films used last.
  createEffect(
    on([() => film.path, () => film.name], ([path, name]) => {
      if (!path) return;
      const next = [{ path, name }, ...recent().filter((r) => r.path !== path)].slice(0, 20);
      setRecent(next);
      try {
        localStorage.setItem(RECENT_KEY, JSON.stringify(next));
      } catch {
        // not kept this time
      }
    }),
  );
  // Each move to another film or workspace leaves a step for Back; Back's own moves don't.
  let last = here();
  createEffect(
    on([() => ui.view, () => film.path], () => {
      const now = here();
      if (same(now, last)) return;
      if (!moving && !(last.view === "studio" && !last.film)) {
        setBackStack((s) => [...s.filter((p) => !same(p, last)), last].slice(-30));
        setFwdStack([]);
      }
      last = now;
    }),
  );
});
