// A setup chat in the Socials view's Guided setup tab (docs/SOCIAL-SETUP.md
// §3): the same native harness and turn steps as film chats (Claude or Codex,
// model, Auto / Manual, Stop, resume, attachments), in a store and workspace of
// its own. Setup chats are listed, opened, renamed and archived only here, and
// never run in Bypass: they drive the user's signed-in browser and store keys.
import { createEffect, For, Match, on, onMount, Show, Switch } from "solid-js";
import type { Model } from "../engine";
import type { Social } from "../engine/socials";
import { setPrompt } from "../shell/actions";
import { menuAt, type MenuItem } from "../shell/overlay";
import { aiName, autoModel, listsKept, providers, refreshProviders, refusedNow } from "../state/chat";
import { setOnboardingOpen } from "../state/onboarding";
import {
  answer,
  archiveChat,
  archivedChats,
  attach,
  chooseModel,
  chosenModel,
  chosenProvider,
  currentChat,
  loadChats,
  newChat,
  openChat,
  renameChat,
  send,
  setSetup,
  setup,
  stop,
  visibleChats,
  type SetupPart,
} from "../state/setup";
import { SOCIAL_NAMES } from "../state/socials";
import { ToolStep, ToolSteps } from "../studio/Director";
import Markdown from "../ui/Markdown";
import { I, IB } from "../ui/icons";

const MODES = {
  auto: { label: "Auto", detail: "The AI asks before commands and the browser; you allow or deny each on a card. Setup chats have no Bypass" },
  manual: { label: "Manual", detail: "The same in setup chats: Claude asks before every command (Claude only)" },
} as const;
/** Codex cannot be made to ask before every command (docs/SOCIAL-SETUP.md §7). */
const CODEX_LIMIT = "Codex runs read-only commands it trusts (ls, cat and the like) without asking; it asks before everything else.";

function chatsMenu(platform: Social): MenuItem[] {
  const items: MenuItem[] = [{ head: "Setup chats" }];
  const list = visibleChats();
  if (!list.length) items.push({ label: "No setup chats yet", disabled: true });
  for (const c of list)
    items.push({
      label: c.title,
      detail: `${aiName(c.provider)} · ${c.turns ? `${c.turns} message${c.turns === 1 ? "" : "s"}` : "no messages yet"}`,
      checked: c.id === setup.current,
      run: () => void openChat(c.id),
    });
  const open = currentChat();
  items.push(
    { sep: true },
    { label: `Set up ${SOCIAL_NAMES[platform]}`, icon: "newchat", detail: "A chat briefed from this platform's guide", run: () => void startFor(platform) },
    { label: "Ask about setup", icon: "newchat", detail: "A blank setup chat", run: () => void newChat(null) },
  );
  if (open)
    items.push(
      { sep: true },
      { label: "Rename this chat", icon: "edit", run: () => rename(open.id, open.title) },
      { label: "Archive this chat", icon: "folder", detail: "Hidden from this list; Unarchive brings it back", run: () => void archiveChat(open.id, true) },
    );
  const old = archivedChats();
  if (old.length) items.push({ label: "Archived setup chats", hint: `${old.length}`, icon: "folder", sub: () => old.map((c) => ({ label: c.title, detail: `${aiName(c.provider)} · Unarchive`, run: () => void archiveChat(c.id, false) })) });
  return items;
}

function rename(id: string, title: string) {
  setPrompt({ title: "Rename setup chat", label: "Setup chats are listed only in Socials", value: title, ok: "Rename", run: (name) => renameChat(id, name) });
}

/** "Set up <platform>": a chat briefed from that platform's playbook, with a first message ready to send. */
export function startFor(platform: Social) {
  return newChat(platform, undefined, `Set me up on ${SOCIAL_NAMES[platform]}. Start with the checklist and tell me what you need from me.`);
}

function modelMenu(): MenuItem[] {
  const lock = currentChat()?.provider;
  // As in a film chat: Auto sends the newest model the account can use (Codex lists them newest first), named here.
  const picked = autoModel(lock ?? chosenProvider());
  const items: MenuItem[] = [
    { label: `Auto · ${aiName(lock ?? chosenProvider())}`, detail: `Reelwright picks the model${picked ? `; Auto uses ${picked.label} now, the newest your account can use` : ""}`, icon: "finish", checked: setup.model === "auto", run: () => chooseModel("auto") },
  ];
  for (const p of providers().filter((x) => x.signed_in && (!lock || x.id === lock))) {
    items.push({ head: `${p.name} · signed in` });
    // A model the provider refused this session stays selectable, marked (it may work again later).
    const row = (m: Model): MenuItem => ({ label: m.label, detail: refusedNow(p.id, m.id) ? `Unavailable right now: ${p.name} refused it this session` : undefined, checked: setup.model === `${p.id}:${m.id}`, run: () => chooseModel(`${p.id}:${m.id}`) });
    items.push(...p.models.slice(0, 6).map(row));
    // The last read of this provider's lists failed: the earlier list stays, and the menu says so.
    if (listsKept(p.id)) items.push({ label: `${p.name}'s list couldn't be read`, detail: `${p.name} didn't answer just now. These are the models from the last read; your choice is kept`, icon: "clock", disabled: true });
  }
  const chosen = chosenModel();
  if (chosen?.model.efforts.length) items.push({ sep: true }, { head: `Effort · as ${chosen.provider.name} names it` }, ...chosen.model.efforts.map((e) => ({ label: e.id, checked: setup.effort === e.id, run: () => setSetup("effort", e.id) })));
  if (lock) items.push({ sep: true }, { label: `This chat uses ${aiName(lock)}`, detail: "Start another setup chat for the other AI", icon: "lock", disabled: true });
  else items.push({ sep: true }, { label: "New chats use the AI chosen here", disabled: true });
  if (providers().some((p) => !p.signed_in)) items.push({ label: "Add a sign-in", icon: "plus", run: () => setOnboardingOpen(true) });
  return items;
}
function modeMenu(): MenuItem[] {
  const codex = chosenProvider() === "codex";
  return (Object.keys(MODES) as (keyof typeof MODES)[]).map((m) => ({
    label: MODES[m].label,
    detail: MODES[m].detail,
    icon: "shield",
    checked: setup.mode === m,
    disabled: m === "manual" && codex,
    run: () => setSetup("mode", m),
  }));
}

function Approval(props: { chat: string; p: SetupPart }) {
  return (
    <Show
      when={!props.p.answered}
      fallback={
        <div class="cmdcard folded" data-cmd-answer={props.p.answered}>
          <I n={props.p.answered === "Allow" ? "check" : "x"} s="xs" />
          <span class="cmdstate">{props.p.answered === "Allow" ? "Allowed" : "Not allowed"}</span>
          <code class="cmdline">{(props.p.text ?? "").replace(/\s+/g, " ")}</code>
        </div>
      }
    >
      <div class="cmdcard" data-cmd>
        <div class="cmdhead">
          <span class="cmdicon">
            <I n="keyboard" s="s" />
          </span>
          <span class="cmdtitle">
            <b>Allow this step?</b>
            <small>In the setup workspace and your browser, on this PC</small>
          </span>
          <span class="cmdtool">{props.p.who}</span>
        </div>
        <pre class="cmdcode clamp">{props.p.text}</pre>
        <div class="cmdacts">
          <button type="button" class="pbn" data-action="allow" title="Let the AI do this one step" onClick={() => void answer(props.chat, props.p, true)}>
            Allow
          </button>
          <span class="grow" />
          <button type="button" class="tbn pl" data-action="deny" title="Stop the AI from doing this step" onClick={() => void answer(props.chat, props.p, false)}>
            Don't allow
          </button>
        </div>
      </div>
    </Show>
  );
}

function Part(props: { chat: string; p: SetupPart }) {
  return (
    <Switch>
      <Match when={props.p.kind === "user"}>
        <div class="um">
          {props.p.text}
          <Show when={props.p.files?.length}>
            <div class="umeta">Attached: {props.p.files!.join(", ")}</div>
          </Show>
        </div>
      </Match>
      <Match when={props.p.kind === "reply"}>
        <div class="rp">
          <Markdown text={props.p.text ?? ""} />
        </div>
      </Match>
      <Match when={props.p.kind === "tool"}>
        <ToolStep tool={props.p.who ?? ""} cmd={props.p.text ?? ""} running={!!props.p.running} />
      </Match>
      <Match when={props.p.kind === "tools"}>
        <ToolSteps steps={props.p.steps ?? []} />
      </Match>
      <Match when={props.p.kind === "acts"}>
        <div class="acts">
          <div class="act">
            <span class="mk" classList={{ run: props.p.running, off: props.p.off }}>
              <I n={props.p.running ? "spin" : props.p.off ? "minus" : "check"} s="s" />
            </span>
            <span class="ell">
              <Markdown text={props.p.text ?? ""} />
            </span>
          </div>
        </div>
      </Match>
      <Match when={props.p.kind === "approval"}>
        <Approval chat={props.chat} p={props.p} />
      </Match>
    </Switch>
  );
}

export default function SetupChat(props: { platform: Social }) {
  let box: HTMLDivElement | undefined;
  let input: HTMLTextAreaElement | undefined;
  onMount(() => {
    if (!setup.loaded) void loadChats();
  });
  const thread = () => (setup.current ? (setup.threads[setup.current] ?? []) : []);
  createEffect(on(() => thread().length, () => queueMicrotask(() => box && (box.scrollTop = box.scrollHeight))));
  createEffect(on(() => setup.draft, () => queueMicrotask(() => input && ((input.style.height = "auto"), (input.style.height = `${Math.min(160, input.scrollHeight)}px`)))));
  const working = () => !!setup.working;
  const submit = () => (working() && !setup.draft.trim() ? void stop() : void send());
  return (
    <div class="setchat" data-chat={setup.current ?? ""}>
      <div class="setch">
        <button type="button" class="selb" title="Setup chats: open, start, rename or archive" onClick={(e) => menuAt(e.currentTarget, () => chatsMenu(props.platform), { width: 320 })}>
          <I n="list" s="s" />
          <b class="ell">{currentChat()?.title ?? "Setup chats"}</b>
          <I n="cd" s="xs" />
        </button>
        <span class="grow" />
        <button type="button" class="tbn ol sm" data-action="setup" title={`Start a new chat where the AI walks you through setting up ${SOCIAL_NAMES[props.platform]}, step by step`} onClick={() => void startFor(props.platform)}>
          Set up {SOCIAL_NAMES[props.platform]}
        </button>
        <button type="button" class="tbn sm" data-action="ask" title="Start a new chat for a question about setup, on any platform" onClick={() => void newChat(null)}>
          Ask about setup
        </button>
      </div>
      <div class="chat" ref={box}>
        <Show when={!thread().length}>
          <div class="empty-chat">
            <b>{currentChat() ? "Say what you need." : `Set up ${SOCIAL_NAMES[props.platform]} with Claude or Codex.`}</b>
            <span>
              A setup chat works in its own folder with the setup guides, your browser and Reelwright's setup tools. It asks you for anything only you can do (a password, a code, a decision) on a "Your turn" card, and never in the chat.
            </span>
          </div>
        </Show>
        <For each={thread()}>{(p) => <Part chat={setup.current!} p={p} />}</For>
      </div>
      <Show when={setup.error}>
        <div class="callout err setcerr" role="alert">
          <I n="alert" s="s" />
          <span class="grow">{setup.error}</span>
          <IB n="x" title="Dismiss" onClick={() => setSetup("error", null)} />
        </div>
      </Show>
      <div class="comp">
        <Show when={(currentChat()?.provider ?? chosenProvider()) === "codex"}>
          <div class="faint setclimit" role="note">
            <I n="alert" s="xs" /> {CODEX_LIMIT}
          </div>
        </Show>
        <Show when={setup.files.length}>
          <div class="fcs">
            <For each={setup.files}>
              {(f) => (
                <span class="fc" classList={{ bad: !f.supported }} title={f.note ?? f.path}>
                  <span class="ic">
                    <I n="file" s="s" />
                  </span>
                  <span>
                    <b>{f.name}</b>
                  </span>
                  <button type="button" class="x" title={`Take ${f.name} off this message`} aria-label={`Remove ${f.name}`} onClick={() => setSetup("files", (l) => l.filter((x) => x.path !== f.path))}>
                    <I n="x" s="xs" />
                  </button>
                </span>
              )}
            </For>
          </div>
        </Show>
        <textarea
          ref={input}
          class="txt"
          rows={1}
          placeholder={working() ? "Wait for this message, or stop it" : "Ask about setup, or say what to set up"}
          value={setup.draft}
          aria-label="Message the setup chat"
          onInput={(e) => setSetup("draft", e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              submit();
            }
          }}
        />
        <div class="brow">
          <IB n="plus" title="Attach files (a screenshot of an error helps)" onClick={() => void attach()} />
          <span class="grow" />
          <button type="button" class="selb" title="How the AI acts on this message" onClick={(e) => menuAt(e.currentTarget, modeMenu, { up: true, right: true, width: 320 })}>
            <I n="shield" s="s" />
            {MODES[setup.mode].label}
            <I n="cd" s="xs" />
          </button>
          <button type="button" class="selb mdl" data-picker="model" data-provider={chosenProvider()} title="Which AI runs this chat" onClick={(e) => {
            // The providers' own model lists, read again when older than a few minutes, as a film chat's menu does.
            void refreshProviders();
            menuAt(e.currentTarget, modelMenu, { up: true, right: true, width: 300, class: "mpop" });
          }}>
            <I n="finish" s="s" />
            <b>{chosenModel()?.model.label ?? `Auto · ${aiName(chosenProvider())}`}</b>
            <I n="cd" s="xs" />
          </button>
          <button type="button" class="send" classList={{ stop: working() && !setup.draft.trim() }} title={working() ? "Stop" : "Send (Enter)"} aria-label={working() && !setup.draft.trim() ? "Stop" : "Send"} onClick={submit}>
            <I n={working() && !setup.draft.trim() ? "stopi" : "up"} s="s" />
          </button>
        </div>
      </div>
    </div>
  );
}
