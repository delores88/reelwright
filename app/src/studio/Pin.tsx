// A small pin on a control the user set by hand (state/byhand.ts). The film's chat leaves the value
// alone; the pin's menu lets the AI set it again, keeping the value as it is until it does.
import { For, Show } from "solid-js";
import { menuAt } from "../shell/overlay";
import { describe } from "../state/byhand";
import { handNow, itemPinned, keptNotes, letAI, letAIOn, type Kept } from "../state/pins";
import type { TlItem } from "../engine/timeline";
import { I } from "../ui/icons";
import "../styles/pins.css";

function Pin(props: { on: boolean; path: string; release: () => void }) {
  const label = () => describe(props.path).label;
  const open = (e: MouseEvent) => {
    // Inside a control's label: the click is the pin's alone.
    e.preventDefault();
    e.stopPropagation();
    menuAt(e.currentTarget as HTMLElement, () => [{ head: `${label()} is set by you` }, { label: "Let the AI set this", icon: "unlock", run: props.release }]);
  };
  return (
    <Show when={props.on}>
      <button type="button" class="byhand" data-byhand={props.path} title="Set by you. The AI leaves it as it is." aria-label={`${label()} is set by you`} aria-haspopup="menu" onClick={open}>
        <I n="pin" s="xs" />
      </button>
    </Show>
  );
}

/** On a Look, Mixer or Fix control: shown while the value is set by hand. */
export const DockPin = (props: { path: string }) => <Pin on={handNow().has(props.path)} path={props.path} release={() => letAI(props.path)} />;

/** On an Edit inspector field of an item. */
export const ItemPin = (props: { item: TlItem; path: string }) => <Pin on={itemPinned(props.item, props.path)} path={props.path} release={() => letAIOn(props.item.id, props.path)} />;

/** What the app kept when the chat changed a value set by hand: one quiet line each, no card, in
 *  one block so a dock's lines stay together at its top. */
export function KeptNote(props: { part: Kept["part"] | Kept["part"][] }) {
  const mine = () => keptNotes().filter((k) => ([] as Kept["part"][]).concat(props.part).includes(k.part));
  return (
    <Show when={mine().length}>
      <div class="kepts">
        <For each={mine()}>
          {(k) => (
            <div class="faint kept" data-kept={k.part} role="status">
              <I n="pin" s="xs" />
              <span>{k.text}</span>
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}
