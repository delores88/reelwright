// Phone access (0.5.1): use a film's chats from your phone through each AI's own remote access.
// Claude: "Continue on your phone" runs Claude Code's Remote Control for the chat, so it shows in the
// Claude app (Code) and on claude.ai/code. Codex: Reelwright's Codex chats are Codex threads on this
// PC, so a phone paired with the Codex app here lists them, named "Reelwright · <chat>". Either way,
// what the chat did on the phone joins the chat here (the backend reads the AI's own history).
import { createSignal, For, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { studio } from "../engine";
import { chat, fromPhone, hooks, loadPhone, loadThread, toPhone } from "../state/chat";
import { Modal } from "../shell/dialogs";
import { tell } from "../shell/actions";
import type { MenuItem } from "../shell/overlay";
import { I } from "../ui/icons";

type Shown =
  | { kind: "sent"; title: string; link: string | null }
  | { kind: "trust"; key: string; id: string; title: string }
  | { kind: "how" }
  | { kind: "error"; text: string };
const [shown, setShown] = createSignal<Shown | null>(null);

/** Chats waiting for their running message to end before they go to the phone, by film. */
const after = new Map<string, { id: string; title: string }>();

export const onPhone = (key: string, id: string) => (chat.phone[key] ?? []).includes(id);

/** Continue a Claude chat on the phone. */
export async function sendToPhone(key: string, c: { id: string; title: string }) {
  const title = c.title || "Chat";
  if (chat.request?.film === key) {
    after.set(key, { id: c.id, title });
    tell("This chat goes to your phone when the message running now finishes.");
    return;
  }
  const r = await toPhone(key, c.id, title);
  if (r.ok) setShown({ kind: "sent", title, link: r.link });
  else if (r.why.startsWith("trust:")) setShown({ kind: "trust", key, id: c.id, title });
  else setShown({ kind: "error", text: r.why });
}

/** Take a chat back from the phone. */
export async function takeBack(key: string, id: string) {
  try {
    const n = await fromPhone(key, id);
    tell(n ? `Back on this PC, with ${n} message${n === 1 ? "" : "s"} from your phone.` : "Back on this PC.");
  } catch (e) {
    tell((e as { detail?: string }).detail ?? "The chat could not be taken back.");
  }
}

// A chat asked for the phone while its film was busy goes when the message ends.
const done = hooks.harnessDone;
hooks.harnessDone = (key: string) => {
  done(key);
  const next = after.get(key);
  if (!next) return;
  after.delete(key);
  setTimeout(() => void sendToPhone(key, next), 800);
};

/** The phone items in a chat's menus (the tab menu, the side panel, Manage chats). */
export function phoneItems(key: string, c: { id: string; title: string; provider: string; turns: number }): MenuItem[] {
  if (c.provider === "codex")
    return [{ label: "Use on your phone…", detail: "Codex chats show in the ChatGPT app when it's paired with Codex on this PC", icon: "phone", run: () => setShown({ kind: "how" }) }];
  if (onPhone(key, c.id))
    return [{ label: "Take back on this PC", detail: "The phone's messages are in the chat", icon: "laptop", run: () => void takeBack(key, c.id) }];
  return [
    {
      label: "Continue on your phone",
      detail: c.turns ? "Open it in the Claude app; keep Reelwright open here" : "Send it a message first",
      icon: "phone",
      disabled: !c.turns,
      run: () => void sendToPhone(key, c),
    },
  ];
}

/** While one of the open film's chats is on the phone, its messages from there show up here. */
export function PhoneWatch(props: { film: () => string }) {
  let t: number | undefined;
  onMount(() => {
    t = window.setInterval(() => {
      const key = props.film();
      if (!(chat.phone[key] ?? []).length) return;
      void loadPhone(key);
      if (!chat.request) void loadThread(key, true);
    }, 20000);
  });
  onCleanup(() => window.clearInterval(t));
  return null;
}

function Steps(props: { items: string[] }) {
  return (
    <ol class="psteps">
      <For each={props.items}>{(s) => <li>{s}</li>}</For>
    </ol>
  );
}

export function PhoneHost() {
  const close = () => setShown(null);
  return (
    <Show when={shown()} keyed>
      {(s) => (
        <Modal
          title={s.kind === "how" ? "Your chats on your phone" : s.kind === "trust" ? "One step before the phone" : s.kind === "sent" ? "On your phone" : "Phone"}
          width={520}
          onClose={close}
          foot={
            <>
              <span class="grow" />
              <Show when={s.kind === "trust"}>
                <button
                  type="button"
                  class="btn"
                  onClick={() => {
                    if (s.kind !== "trust") return;
                    void studio.phoneTrust(s.key).catch(() => tell("Claude Code could not be opened."));
                  }}
                >
                  Open Claude Code to answer
                </button>
                <button
                  type="button"
                  class="btn pri"
                  onClick={() => {
                    if (s.kind !== "trust") return;
                    close();
                    void sendToPhone(s.key, { id: s.id, title: s.title });
                  }}
                >
                  Try again
                </button>
              </Show>
              <Show when={s.kind !== "trust"}>
                <button type="button" class="btn pri" onClick={close}>
                  OK
                </button>
              </Show>
            </>
          }
        >
          <div class="phone">
            <I n="phone" />
            <Switch>
              <Match when={s.kind === "sent" && s}>
                {(v) => (
                  <div>
                    <p>
                      <b>{v().title}</b> is on your phone now, as <b>Reelwright · {v().title}</b>.
                    </p>
                    <Steps items={["On your phone, open the Claude app and tap Code.", "Pick the chat (it has a computer icon with a green dot).", "Keep Reelwright open on this PC: the work runs here, with this film's tools."]} />
                    <Show when={v().link}>
                      {(l) => (
                        <p class="pmuted">
                          Or open <a href={l()} target="_blank" rel="noreferrer">{l()}</a> in a browser.
                        </p>
                      )}
                    </Show>
                    <p class="pmuted">What you do there shows in this chat. Take it back from the chat's menu, or just send a message here.</p>
                  </div>
                )}
              </Match>
              <Match when={s.kind === "trust"}>
                <div>
                  <p>Claude Code asks whether to trust a folder before it works there from your phone. Only you can answer it; Reelwright never does.</p>
                  <Steps items={["Choose Open Claude Code to answer. A window opens in your Reelwright Library (one answer covers every film in it).", "If you trust it, say yes to Claude Code's question there, then close the window.", "Choose Try again."]} />
                </div>
              </Match>
              <Match when={s.kind === "how"}>
                <div>
                  <p>
                    <b>Claude chats.</b> Right-click the chat's tab (or use its ⋯ in the side panel) and choose Continue on your phone. It shows in the Claude app under Code.
                  </p>
                  <p>
                    <b>Codex chats.</b> They're Codex conversations on this PC, so Codex's own phone access lists them as "Reelwright · " and the chat's name.
                  </p>
                  <Steps items={["On this PC, open the Codex app and turn on Remote access in its settings. It shows a QR code.", "On your phone, open the ChatGPT app and scan it (one time).", "Open Codex there and pick the chat."]} />
                  <p class="pmuted">Keep this PC on with Reelwright open. What a chat does on the phone shows in it here. Send from one place at a time.</p>
                </div>
              </Match>
              <Match when={s.kind === "error" && s}>{(v) => <p>{v().text}</p>}</Match>
            </Switch>
          </div>
        </Modal>
      )}
    </Show>
  );
}

/** File > Use chats on your phone. */
export const phoneHelp = () => setShown({ kind: "how" });
