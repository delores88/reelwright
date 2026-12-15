// Help > Getting started (0.9.0): the five steps from footage to a video, each with the button that does
// it, for someone who opened the app and doesn't know what comes first.
import { createSignal, For } from "solid-js";
import { I } from "../ui/icons";
import { COMMANDS } from "./commands";
import { Modal } from "./dialogs";

export const [startOpen, setStartOpen] = createSignal(false);

const STEPS: { title: string; text: string; command: string; button: string }[] = [
  {
    title: "Make a film",
    text: "Pick Edit my footage to cut your own clips, or Let AI write it to start from a few words about what the film is for.",
    command: "film.new",
    button: "New film…",
  },
  {
    title: "Add your media",
    text: "Videos, pictures and sound go into the film's Assets. The first ones you add start the Edit timeline.",
    command: "film.media",
    button: "Add media…",
  },
  {
    title: "Edit it, or ask the AI",
    text: "Cut and arrange clips on the Edit timeline under the player, or ask the Director (the chat beside the player) to make the change for you.",
    command: "edit.ask",
    button: "Ask the Director",
  },
  {
    title: "Export the video",
    text: "Choose the format, see where it's saved, and press Start. The video goes in the film's out folder.",
    command: "film.export",
    button: "Export video…",
  },
  {
    title: "Find anything",
    text: "Search finds every command, panel and setting. Ctrl+Tab goes back to the film you had open before; Alt+Left goes back a step.",
    command: "edit.palette",
    button: "Search",
  },
];

export function GettingStarted() {
  const close = () => setStartOpen(false);
  return (
    <Modal
      title="Getting started"
      sub="From your footage to a finished video"
      width={560}
      onClose={close}
      foot={
        <>
          <span class="grow" />
          <button type="button" class="pbn big" title="Close Getting started: Help has it any time (Esc)" onClick={close}>
            Done
          </button>
        </>
      }
    >
      <ol class="gs">
        <For each={STEPS}>
          {(s, i) => {
            const c = COMMANDS[s.command];
            const off = () => (c.enabled ? !c.enabled() : false);
            return (
              <li data-step={s.command}>
                <span class="gsn">{i() + 1}</span>
                <div class="gst">
                  <b>{s.title}</b>
                  <p class="muted">{s.text}</p>
                </div>
                <button
                  type="button"
                  class="tbn ol"
                  disabled={off()}
                  title={off() ? "Open a film first (Ctrl+O), or make one" : c.accel ? `${s.button.replace(/…$/, "")} (${c.accel})` : undefined}
                  onClick={() => {
                    close();
                    c.run();
                  }}
                >
                  <I n={c.icon ?? "cr"} s="xs" />
                  {s.button}
                  {c.accel ? <kbd>{c.accel}</kbd> : null}
                </button>
              </li>
            );
          }}
        </For>
      </ol>
    </Modal>
  );
}
