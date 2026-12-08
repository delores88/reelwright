// Use the graphics card (0.8.0): one choice, kept between runs, for Finish's saves and the
// edit's Render final. Previews of the edit use the card on their own whenever it works.
import { createSignal } from "solid-js";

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
