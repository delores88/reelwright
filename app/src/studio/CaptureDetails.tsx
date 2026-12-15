// What the program behind a recording problem said, in its own words (the engine's `more`, 0.9.2):
// it stays out of the card's sentences, which are in plain words, and is shown only when the user
// asks for it with "Show details" (to copy into a report, say). Nothing is drawn when there is none.
import { createSignal, Show } from "solid-js";

export function Details(props: { more?: string }) {
  const [open, setOpen] = createSignal(false);
  return (
    <Show when={props.more?.trim()}>
      {(more) => (
        <>
          <button
            type="button"
            class="lnk capmore-b"
            data-show-details
            aria-expanded={open()}
            title="The technical message behind this, to copy into a report"
            onClick={() => setOpen(!open())}
          >
            {open() ? "Hide details" : "Show details"}
          </button>
          <Show when={open()}>
            <code class="capmore" data-details>
              {more()}
            </code>
          </Show>
        </>
      )}
    </Show>
  );
}
