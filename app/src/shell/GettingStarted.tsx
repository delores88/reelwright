// Help > Getting started (0.9.0): the five steps from footage to a video, each with the button that does
// it, for someone who opened the app and doesn't know what comes first. Under them (0.9.2), where titles,
// music, color and volume are: each entry names the real control and its button opens it.
import { createSignal, For } from "solid-js";
import { addMusic, editFilm } from "../state/addmusic";
import { film } from "../state/film";
import { type DockId, DOCK_NAMES, setDock } from "../state/ui";
import { I } from "../ui/icons";
import { COMMANDS } from "./commands";
import { Modal } from "./dialogs";
import { goEdit } from "./nav";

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

/** Opens a panel of the film (never closes one that is open), on the Edit workspace. */
const showPanel = (d: DockId) => {
  goEdit();
  setDock(d, true);
};
const panelKey = (d: DockId) => COMMANDS[`dock.${d}`]?.accel;

/** Things people look for next. `run` opens the control the text names; `tip` says what the button does.
 *  The shortcut is read when shown: this module and the commands import each other.
 *  Each text says only what this version does (checked against 0.9.1): Look and the Audio mixer change the
 *  timeline's selected clip only while the player shows the edit, so Color and Volume say to press Preview
 *  first. Music in a film that has an edit goes on the Edit timeline with Add music… (on an empty audio track
 *  or in the Audio mixer, from fix/092-ux-cleanup), so in such a film Music names it and its button opens it;
 *  Add media there only keeps the file in Assets. `button` and `tip` may be read when shown. */
type Said = string | (() => string);
const said = (x: Said) => (typeof x === "function" ? x() : x);
const MORE: { id: string; icon: string; title: string; text: Said; button: Said; tip: Said; accel: () => string | undefined; run: () => void }[] = [
  {
    id: "titles",
    icon: "text",
    title: "Titles",
    text: "On the Edit timeline, pick the Title tool (press T), then click a video track where the title should start. Select the title to change its words in the line under the timeline.",
    button: DOCK_NAMES.edit,
    tip: "Opens the Edit timeline. The Title tool is in its row of tools (T).",
    accel: () => panelKey("edit"),
    run: () => showPanel("edit"),
  },
  {
    id: "music",
    icon: "sound",
    title: "Music",
    text: () =>
      editFilm()
        ? "This film has an edit, so music goes on the Edit timeline: press Add music… on an empty audio track or in the Audio mixer, search free music or pick a file of your own, and it goes on an audio track at the playhead. Add media only keeps a file in the Assets panel."
        : "Add the music file with Add media. In a new film it goes on its own sound track under your clips. In a film that has an edit, Add music… on an empty audio track or in the Audio mixer puts it on the Edit timeline.",
    button: () => (editFilm() ? "Add music…" : "Add media…"),
    tip: () => (editFilm() ? "Opens Add music…: search free music (CC0 and CC BY, with its credit) or pick a file; it goes on an audio track at the playhead" : "Pick a music file to add to this film (Ctrl+I)"),
    accel: () => (editFilm() ? undefined : COMMANDS["film.media"].accel),
    run: () => {
      if (!editFilm()) return COMMANDS["film.media"].run();
      showPanel("mixer");
      addMusic();
    },
  },
  {
    id: "color",
    icon: "sun",
    title: "Color",
    text: "On the Edit timeline, press Preview so the player shows your edit, and select a clip. The Look panel then changes that clip: exposure, contrast, color and LUTs.",
    button: DOCK_NAMES.look,
    tip: "Opens the Look panel beside the Edit timeline",
    accel: () => panelKey("look"),
    run: () => showPanel("look"),
  },
  {
    id: "volume",
    icon: "vol",
    title: "Volume",
    text: "Select a sound clip on the Edit timeline: its Volume and Mute are in the line under the timeline. After Preview, while the player shows your edit, the Audio mixer has that clip's level and the meters.",
    button: DOCK_NAMES.mixer,
    tip: "Opens the Audio mixer beside the Edit timeline",
    accel: () => panelKey("mixer"),
    run: () => showPanel("mixer"),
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
      <h3 class="gsh" id="gs-more">Titles, music, color and volume</h3>
      <ul class="gs gsm" aria-labelledby="gs-more" data-start-more>
        <For each={MORE}>
          {(m) => (
            <li data-more={m.id}>
              <span class="gsn">
                <I n={m.icon} s="xs" />
              </span>
              <div class="gst">
                <b>{m.title}</b>
                <p class="muted">{said(m.text)}</p>
              </div>
              <button
                type="button"
                class="tbn ol"
                disabled={!film.path}
                title={film.path ? said(m.tip) : "Open a film first (Ctrl+O), or make one"}
                onClick={() => {
                  close();
                  m.run();
                }}
              >
                {said(m.button)}
                {m.accel() ? <kbd>{m.accel()}</kbd> : null}
              </button>
            </li>
          )}
        </For>
      </ul>
    </Modal>
  );
}
