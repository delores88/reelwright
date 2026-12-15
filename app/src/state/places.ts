// Leaving a film and coming back (0.9.0). The window keeps where each film it leaves was, for as
// long as it runs: the player's playhead and the selected scenes, the open docks and review area,
// and the Edit dock's zoom, scroll, playhead and selection. When the film opens again, from the
// films list, the switcher, the Library or a job, it comes back as it was left. A film not opened
// before this run opens as it always has, with the docks as they are. The composer's unsent message
// and the chat's scroll are kept per conversation (state/chat.ts, studio/Director.tsx).
import { batch } from "solid-js";
import { unwrap } from "solid-js/store";
import { film, onArriveFilm, onLeaveFilm, selected, setSelected } from "./film";
import { ed, editPlace, ph, sel } from "./edit";
import { review, type Area } from "./review";
import { setUi, ui, type DockId, type Mode } from "./ui";
import { comeBack, sessionClip, setSessionClip } from "../studio/player-state";

interface Place {
  playhead: number;
  /** The film's own clip in the player (one its chat made, an export, the edit's preview), or null. */
  clip: ReturnType<typeof sessionClip>;
  scenes: string[];
  open: Record<Mode, DockId[]>;
  collapsed: DockId[];
  directorTab: typeof ui.directorTab;
  /** The review area that was open, or null. */
  area: Area | null;
}
const places = new Map<string, Place>();

onLeaveFilm((path) => {
  // Newest last: lastLeft reads the order.
  places.delete(path);
  places.set(path, {
    playhead: film.playhead,
    clip: sessionClip()?.film === path ? sessionClip() : null,
    scenes: [...selected()],
    open: structuredClone(unwrap(ui.open)),
    collapsed: [...ui.collapsed],
    directorTab: ui.directorTab,
    area: review.open && review.path === path ? review.area : null,
  });
  // The Edit dock's view belongs to the film whose edit it shows.
  const v = editPlace.view();
  if (v && ed.path === path && ed.loaded) editPlace.waiting.set(path, { ...v, ph: ph(), sel: [...sel()] });
});

onArriveFilm((path) => {
  const p = places.get(path);
  if (!p) return;
  batch(() => {
    // The clip that was in the player, when another film's has taken its place meanwhile; then the
    // time it was at (a film with no scenes has no length yet: comeBack keeps the time all the same).
    const now = sessionClip();
    if (p.clip && (now?.film !== path || now.path !== p.clip.path)) setSessionClip(p.clip);
    comeBack(p.playhead);
    const ids = new Set(film.scenes.map((s) => s.id));
    setSelected(p.scenes.filter((id) => ids.has(id)));
    setUi("open", structuredClone(p.open));
    setUi("collapsed", [...p.collapsed]);
    setUi("directorTab", p.directorTab);
  });
});

/**
 * The review area a film had open when the window left it (null: none), or undefined when the window
 * has not left that film this run, so the film opens as it always has (on its script review when that waits).
 */
/** The clip a film had in the player when the window left it, which opening it again puts back (null: none). */
export const placeClip = (path: string) => places.get(path)?.clip ?? null;

export const placeArea = (path: string): Area | null | undefined => places.get(path)?.area;

/** Of these films, the one the window left most recently this run, or null. */
export function lastLeft(paths: string[]): string | null {
  return [...places.keys()].reverse().find((p) => paths.includes(p)) ?? null;
}
