// "AI sets the look and sound of new clips" (state/firstpass.ts, 0.9.0): the switch, what the AI
// was asked to set, and when it's off, the one click that asks it.
import { createEffect, on, Show } from "solid-js";
import { askNow, aiSetsNewClips, fp, retry } from "../state/firstpass";
import { lookNote, setAiSetsNewClips } from "../state/film02";
import { film, loading } from "../state/film";
import { ed, say } from "../state/edit";
import { I } from "../ui/icons";
import "../styles/firstpass.css";

const n = (k: number) => `${k} new clip${k === 1 ? "" : "s"}`;
const TIP = "When you put a clip on the edit, or play a clip the chat made with nothing set yet, the film's chat sets its look, sound and fixes. Change any of them and it's yours.";

/** In the Edit dock's bar: the switch, and what's waiting or was asked. */
export function FirstPass() {
  const waiting = () => fp.waiting.filter((c) => c.where === "edit").length;
  // What became of the switch (kept as the user's, or not saved) goes on the Edit dock's own note
  // line, which has room at any width; the bar doesn't.
  createEffect(on(lookNote, (note) => note?.id === "ai" && say(note.text), { defer: true }));
  return (
    <span class="fpass" classList={{ rendering: !!ed.rendering }} data-firstpass>
      <button
        type="button"
        class="tbn ol edrb fpass-sw"
        aria-label="AI sets each clip"
        aria-pressed={aiSetsNewClips()}
        disabled={!film.path || loading()}
        title={TIP}
        onClick={() => void setAiSetsNewClips(!aiSetsNewClips())}
      >
        <I n={aiSetsNewClips() ? "check" : "x"} s="xs" />
        <span class="fpass-long">AI sets each clip</span>
        <span class="fpass-short">AI</span>
      </button>
      <Show when={fp.failed}>
        {(f) => (
          <button type="button" class="tbn ol edrb fpass-ask" data-firstpass-retry title={`Colour and sound weren't set: ${f().why}`} aria-label="Retry setting colour and sound" onClick={() => void retry()}>
            <I n="finish" s="xs" />
            <span class="fpass-long">Not set · Retry</span>
            <span class="fpass-short">Retry</span>
          </button>
        )}
      </Show>
      <Show when={waiting() && !fp.failed}>
        <Show when={!aiSetsNewClips()} fallback={<span class="faint fpass-st" data-firstpass-next title={`The film's chat is busy or waiting for your answer. When it's free, it sets the look and sound of ${waiting() === 1 ? "this clip" : "these clips"}.`}>AI sets {n(waiting())} next</span>}>
          <button type="button" class="tbn ol edrb fpass-ask" data-firstpass-ask aria-label={`Let the AI set ${n(waiting())}`} onClick={() => void askNow()}>
            <I n="finish" s="xs" />
            <span class="fpass-long">Let the AI set {n(waiting())}</span>
            <span class="fpass-short">{waiting()}</span>
          </button>
        </Show>
      </Show>
    </span>
  );
}

/** In Finish's bar: the same switch, and the one click for the clip in the player when it's off, or
 *  when the film was just made as a copy (nothing goes on its own for a copy's clip). */
export function FirstPassFinish() {
  const waiting = () => fp.waiting.some((c) => c.where === "finish");
  const held = () => fp.waiting.some((c) => c.where === "finish" && c.held);
  return (
    <>
      <label class="fpass-check" title={TIP}>
        <input type="checkbox" checked={aiSetsNewClips()} disabled={!film.path || loading()} onChange={(e) => void setAiSetsNewClips(e.currentTarget.checked)} />
        AI sets the look and sound of new clips
      </label>
      <Show when={waiting() && (!aiSetsNewClips() || held())}>
        <button type="button" class="tbn sm" data-firstpass-ask title={held() ? "This film was made as a copy, so nothing was sent on its own for this clip." : undefined} onClick={() => void askNow()}>
          Let the AI set this clip
        </button>
      </Show>
    </>
  );
}
