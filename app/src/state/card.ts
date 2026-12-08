// Use the graphics card (0.8.0): one choice, kept between runs, for Finish's saves and the
// edit's Render final (shown in both places). Previews of the edit use the card on their own
// whenever it works.
import { createSignal } from "solid-js";
import { studio } from "../engine";

const KEY = "rw.useCard";
const stored = () => {
  try {
    return localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
};

const [useCard, setCard] = createSignal(stored());
export { useCard };

export function setUseCard(on: boolean) {
  try {
    localStorage.setItem(KEY, on ? "1" : "0");
  } catch {
    // Not kept: it still holds for this run.
  }
  setCard(on);
}

// Whether the card encodes with the film's ffmpeg on this PC, asked once per film.
const [works, setWorks] = createSignal<Record<string, boolean>>({});
/** True once the film's ffmpeg has encoded on the card here; false until then. */
export const cardWorks = (film: string | null | undefined) => !!film && works()[film] === true;
export function checkCard(film: string | null | undefined) {
  if (!film || film in works()) return;
  setWorks((w) => ({ ...w, [film]: false }));
  void studio
    .harnessGpu(film)
    .then((ok) => setWorks((w) => ({ ...w, [film]: ok })))
    .catch(() => {});
}
