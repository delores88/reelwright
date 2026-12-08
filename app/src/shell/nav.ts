// Getting around (0.7.0): the four workspaces in the title bar's switcher, and the one way back to
// the edit view (the open film with its player, chat and docks) from anywhere: a review area, the
// animation editor, the Library, Socials or Machines. The window remembers the view and the film
// between runs (state/ui.ts), so a restart comes back to the same place.
import { createEffect, createRoot } from "solid-js";
import { film } from "../state/film";
import { closeReview, review } from "../state/review";
import { openSocials } from "../state/socialsNav";
import { setUi, ui, type View } from "../state/ui";
import { animOpen, closeAnimator } from "../studio/Animate";
import { show } from "./actions";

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
