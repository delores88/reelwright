// The Director's composer, like Claude Code and Codex: one rounded input that
// grows with the text; attach (plus, drag and drop, paste); the microphone
// for dictation; Record clip; the behavior, effort and model choices; send,
// or stop while the studio works. The model list and each model's effort
// levels come from providers_list, named exactly as each provider names them.
// Claude is the default: with Auto the model button names the provider Auto
// picks (Claude whenever it is signed in, chat.ts autoProvider).
import { createEffect, For, on, Show } from "solid-js";
import { inTauri, pending, studio, type Model } from "../engine";
import { attach, attachPicked, choiceOnly, pickHint, autoModel, autoProvider, chat, chatMode, chatProvider, chooseModel, isHarness, chosenModel, chosenProvider, focusTick, KIND_ICON, KIND_WORD, listsKept, openQuestion, refreshProviders, refusedNow, WRITE_MINUTES, providers, send, setChat, sizeText, stopDirector, unattach } from "../state/chat";
import { film } from "../state/film";
import { bothSignedIn, nameOf, otherOf } from "../state/opinion";
import { setUi, ui } from "../state/ui";
import { menuAt, type MenuItem } from "../shell/overlay";
import { tell } from "../shell/actions";
import { setOnboardingOpen } from "../state/onboarding";
import { SignInChip } from "../shell/onboarding";
import { levelBars } from "../ui/art";
import { I, IB } from "../ui/icons";
import { cancelRecording, extendLimit, recorder, startRecording, stopRecording } from "./recorder-state";

const m = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

export function modelMenu(): MenuItem[] {
  const list = providers();
  const signed = list.filter((p) => p.signed_in);
  const chosen = chosenModel();
  // A film's chat keeps one AI (0.4.2): its menu offers only that AI's models.
  const lock = chatProvider(film.path ?? "none");
  const auto = nameOf(lock ?? autoProvider());
  // In a film chat Auto sends the newest model the account can use (Codex lists them newest first): named here.
  const picked = isHarness(film.path ?? "none") ? autoModel(lock ?? autoProvider()) : null;
  const pick = picked ? `; Auto uses ${picked.label} now, the newest your account can use` : "";
  const items: MenuItem[] = [
    {
      label: `Auto · ${auto}`,
      detail: lock
        ? `${auto} answers in this chat; Reelwright picks the model${pick}`
        : signed.some((p) => p.id === "claude") ? `Claude writes and answers; Reelwright picks the model${pick}` : `${auto} writes and answers until Claude is signed in${pick}`,
      icon: "finish",
      checked: chat.model === "auto",
      run: () => chooseModel("auto"),
    },
  ];
  const shown = signed.filter((p) => !lock || p.id === lock);
  for (const p of shown) {
    items.push({ head: `${p.name} · signed in` });
    // A model the provider refused this session stays selectable, marked (it may work again later).
    const row = (model: Model): MenuItem => ({ label: model.label, detail: refusedNow(p.id, model.id) ? `Unavailable right now: ${p.name} refused it this session` : undefined, checked: chat.model === `${p.id}:${model.id}`, run: () => chooseModel(`${p.id}:${model.id}`) });
    // The provider's first models (its own order); the rest behind one row, so the list stays short.
    const first = p.models.length > 5 ? p.models.slice(0, 3) : p.models;
    items.push(...first.map(row));
    const rest = p.models.slice(first.length);
    if (rest.length) items.push({ label: `More ${p.name} models`, detail: undefined, hint: `${rest.length}`, sub: () => rest.map(row) });
    // The last read of this provider's lists failed: the earlier list stays, and the menu says so.
    if (listsKept(p.id)) items.push({ label: `${p.name}'s list couldn't be read`, detail: `${p.name} didn't answer just now. These are the models from the last read; your choice is kept`, icon: "clock", disabled: true });
  }
  if (lock) {
    const other = otherOf(lock);
    items.push({ label: `This chat uses ${nameOf(lock)}`, detail: `For ${nameOf(other)}, start a ${nameOf(other)} chat with New chat at the top of the Director`, icon: "lock", disabled: true });
  }
  if (shown.length) {
    items.push({ sep: true }, { head: "Effort · as the provider names it" });
    for (const p of shown) {
      const model = chosen?.provider.id === p.id ? chosen.model : p.models[0];
      if (!model) continue;
      const levels = model.efforts.map((e) => e.id);
      const cur = chosen?.provider.id === p.id || (!chosen && p.id === "claude") ? chat.effort : "";
      items.push({ label: `${p.name}: ${levels.map((l) => (l === cur ? `**${l}**` : l)).join(" · ")}`, still: true });
    }
    // The effort is set here too: a Director under 400 px has no room for the composer's effort button, and an
    // undragged Director follows the window (0.9.2), so it is that narrow on a window under about 1540 px.
    if (chosen) items.push({ label: "Set the effort", hint: chat.effort, sub: effortMenu });
  }
  // A second opinion on each script, from the provider that did not write it: off by default, and only
  // offered while both are signed in, because it spends the other subscription's usage.
  if (bothSignedIn()) {
    const writer = chosenProvider();
    const other = otherOf(writer);
    items.push(
      { sep: true },
      {
        label: `Second opinion from ${nameOf(other)}`,
        detail: `${ui.secondOpinion ? "On" : "Off"} · ${nameOf(other)} reads each script ${nameOf(writer)} writes, using your ${nameOf(other)} subscription's usage`,
        icon: "shield",
        checked: ui.secondOpinion,
        run: () => setUi("secondOpinion", (on) => !on),
      },
    );
  }
  const missing = list.filter((p) => !p.signed_in);
  items.push({ sep: true });
  if (!list.length) items.push({ label: "No providers found", disabled: true });
  // Sign-in happens in Claude Code (or Codex) itself; the setup step checks it and says how.
  items.push({ label: missing.length ? `Add a sign-in (${missing.map((p) => p.name).join(", ")})` : "Claude Code setup", icon: "plus", run: () => setOnboardingOpen(true) });
  return items;
}

function effortMenu(): MenuItem[] {
  const chosen = chosenModel();
  if (!chosen) {
    const items: MenuItem[] = [{ head: `Auto picked ${chat.effort} for the last request` }];
    for (const p of providers().filter((x) => x.signed_in)) {
      const levels = p.models[0]?.efforts.map((e) => e.id) ?? [];
      items.push({ label: `${p.name}: ${levels.join(" · ")}`, still: true });
    }
    items.push({ sep: true }, { label: "Choose a model to set the effort yourself", icon: "finish", disabled: true });
    return items;
  }
  return [
    { head: `${chosen.model.label} · as ${chosen.provider.name} names it` },
    ...chosen.model.efforts.map((e) => ({ label: e.id, detail: e.description ?? undefined, checked: chat.effort === e.id, run: () => setChat("effort", e.id) })),
  ];
}

/** Film chats (0.4.3): permissions are always bypassed, as Claude Code and Codex allow. */
function bypassMenu(): MenuItem[] {
  return [
    { label: "Runs without asking (bypass permissions)", detail: "Claude Code or Codex runs every command in the film's folder without stopping to ask", icon: "bolt", checked: true, still: true },
    { label: "Stop any time with the stop button", disabled: true },
  ];
}

function behaviorMenu(): MenuItem[] {
  return [
    { label: "Ask before big changes", detail: "The studio shows what it understood first", icon: "shield", checked: chat.behavior === "ask", run: () => setChat({ behavior: "ask", behaviorChosen: true }) },
    { label: "Just do it", detail: "Changes are made, then shown with Undo", icon: "bolt", checked: chat.behavior === "do", run: () => setChat({ behavior: "do", behaviorChosen: true }) },
    { sep: true },
    // How long the writer may take for a script (rw film make --script-timeout-seconds).
    { head: "Writing time limit" },
    ...WRITE_MINUTES.map((m) => ({ label: `${m} minutes${m === 15 ? " (default)" : ""}`, icon: "clock", checked: chat.writeMinutes === m, run: () => setChat("writeMinutes", m) })),
    { sep: true },
    { label: "Publishing, deleting and spending are always confirmed by you", disabled: true },
  ];
}

export default function Composer(props: { thread: string; width: number }) {
  let input: HTMLTextAreaElement | undefined;
  let picker: HTMLInputElement | undefined;
  const wide = () => props.width >= 560;
  const narrow = () => props.width < 400;
  const recording = () => recorder.state !== "idle" && recorder.from === "composer";
  const grow = () => {
    if (!input) return;
    input.style.height = "auto";
    input.style.height = `${Math.min(160, input.scrollHeight)}px`;
  };
  createEffect(on(focusTick, (n) => {
    if (n && input) {
      input.focus();
      // A tray starter's first blank is selected, so typing fills it in.
      const blank = input.value.indexOf("___");
      if (blank >= 0) input.setSelectionRange(blank, blank + 3);
      else input.setSelectionRange(input.value.length, input.value.length);
      queueMicrotask(grow);
    }
  }));
  createEffect(on(() => chat.draft, () => queueMicrotask(grow)));
  const modelLabel = () => chosenModel()?.model.label ?? `Auto · ${nameOf(chosenProvider())}`;
  // Only this conversation's own running message: another film's goes on there, and its Stop is there.
  const working = () => chat.working && chat.request?.film === props.thread;
  const submit = () => {
    if (working() && !chat.draft.trim()) {
      void stopDirector();
      return;
    }
    void send(props.thread);
  };
  /** The Windows picker in the app (files go by their own paths); the browser's in the preview. */
  const pick = async () => {
    if (!inTauri()) return picker?.click();
    try {
      attachPicked(await studio.attachmentsPick());
    } catch (e) {
      tell((e as { title?: string }).title ?? "Those files could not be attached.");
    }
  };
  const asking = () => openQuestion(props.thread);
  const placeholder = () => {
    const q = asking();
    if (q) return choiceOnly(q) ? pickHint(q) : q.origin === "director" ? "Type your answer to the Director" : "Type your answer to the writer";
    if (working()) return "Say something while it works, or stop it";
    if (film.path && !film.scenes.length && props.thread === film.path) return `Say what ${film.name} should be`;
    return "Ask for anything";
  };
  return (
    <div
      class="comp"
      classList={{ drop: false }}
      onDragOver={(e) => {
        e.preventDefault();
        e.currentTarget.classList.add("drop");
      }}
      onDragLeave={(e) => e.currentTarget.classList.remove("drop")}
      onDrop={(e) => {
        e.preventDefault();
        e.currentTarget.classList.remove("drop");
        if (e.dataTransfer?.files.length) attach(e.dataTransfer.files);
      }}
    >
      <Show when={chat.ask}>
        {(a) => (
          <div class="fcs">
            {/* Ask for changes on a first draft (0.3.1): this message goes to the version shown when it was clicked. */}
            <span class="fc" data-ask={a().draft} data-review={a().review ? "first" : undefined} title={a().review ? "The draft already has part of this change. Nothing is sent until you look at it and click Ask for changes in Script review." : "If the draft changes before you send, nothing is sent and your message stays here."}>
              <span class="ic">
                <I n="brief" s="s" />
              </span>
              <span>
                <b>{a().review ? "What is left of a draft change" : "The first draft in Script review"}</b>
                <small>{a().review ? "Look at the changed draft, then click Ask for changes there to send it" : "Changes go to the version shown when you clicked Ask for changes"}</small>
              </span>
              <button type="button" class="x" title="Send it as an ordinary message instead" aria-label="Remove the draft from this message" onClick={() => setChat("ask", null)}>
                <I n="x" s="xs" />
              </button>
            </span>
          </div>
        )}
      </Show>
      <Show when={chat.files.length}>
        <div class="fcs">
          <For each={chat.files}>
            {(f) => (
              <span
                class="fc"
                classList={{ bad: !f.supported }}
                data-kind={/\.svg$/i.test(f.name) ? "svg" : f.kind}
                title={f.note ?? (f.supported ? f.path ?? "" : "The session cannot read this kind of file; it stays here when you send.")}
              >
                <span class="ic">
                  <I n={f.staging ? "spin" : f.supported ? KIND_ICON[f.kind] : "quest"} s="s" />
                </span>
                <span>
                  <b>{f.name}</b>
                  <small>
                    {/\.svg$/i.test(f.name) ? "SVG" : KIND_WORD[f.kind]} · {f.length ? `${f.length} · ` : ""}
                    {sizeText(f.bytes)}
                    {f.staging ? " · attaching" : f.supported ? (/\.svg$/i.test(f.name) ? " · sent as code" : "") : f.note ? ` · ${f.note}` : " · cannot be sent"}
                  </small>
                </span>
                <button type="button" class="x" title="Remove" aria-label={`Remove ${f.name}`} onClick={() => unattach(f.id)}>
                  <I n="x" s="xs" />
                </button>
              </span>
            )}
          </For>
        </div>
      </Show>
      <Show
        when={recording()}
        fallback={
          <textarea
            ref={input}
            class="txt"
            rows={1}
            placeholder={placeholder()}
            value={chat.draft}
            aria-label="Ask the Director"
            onInput={(e) => {
              setChat("draft", e.currentTarget.value);
              grow();
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                submit();
              }
            }}
            onPaste={(e) => {
              if (e.clipboardData?.files.length) {
                e.preventDefault();
                attach(e.clipboardData.files);
              }
            }}
          />
        }
      >
        <div class="recb">
          <div class="ringw">
            <span class="core">
              <I n="mic2" />
            </span>
          </div>
          <div class="wvl" innerHTML={levelBars(recorder.levels)} />
          <div class="tim">
            {m(recorder.elapsed)}
            <small> / {m(recorder.limit)}</small>
          </div>
          <div class="lvm">
            <span>Level {recorder.stub ? "(no input)" : `${Math.round(20 * Math.log10(Math.max(0.001, recorder.level)))} dB`}</span>
            <div class="bar">
              <i style={{ width: `${Math.round(recorder.level * 100)}%` }} />
              <b class="pk" style={{ left: `${Math.min(98, Math.round(Math.max(...recorder.levels.slice(-30), 0) * 100))}%` }} />
            </div>
          </div>
        </div>
        <div class="recmeta">
          <I n="mic" s="xs" />
          {recorder.device}
          <I n="cd" s="xs" />
          <span class="grow" />
          <button type="button" class="lnk" title="Thirty seconds more" onClick={extendLimit}>
            Stops at {m(recorder.limit)}
          </button>{" "}
          · Ctrl+Shift+R to finish
        </div>
      </Show>
      <input ref={picker} type="file" multiple hidden onChange={(e) => e.currentTarget.files && attach(e.currentTarget.files)} />
      <SignInChip />
      <div class="brow">
        <IB n="plus" title="Attach files (documents, recordings, clips, images, logos)" onClick={() => void pick()} />
        <IB n="mic" title="Dictate: speak the request (Ctrl+Shift+M)" onClick={() => void pending.dictate()} />
        <Show
          when={recording()}
          fallback={
            <button type="button" class="recbtn" title="Record a clip: a pronunciation, a sound you need, or a note (Ctrl+Shift+R, or hold it)" onClick={() => void startRecording("composer")}>
              <I n="rec" s="s" />
              <Show when={wide()}>Record clip</Show>
            </button>
          }
        >
          <span class="recbtn on">
            <I n="rec" s="s" />
            Recording clip
          </span>
        </Show>
        <Show when={props.width >= 660 && !recording()}>
          <span class="faint hint">Drop or paste files</span>
        </Show>
        <span class="grow" />
        <Show
          when={!recording()}
          fallback={
            <>
              <button type="button" class="tbn pl" onClick={cancelRecording}>
                Cancel
              </button>
              <button type="button" class="pbn stopb" onClick={() => void stopRecording()} disabled={recorder.state === "stopping"}>
                <I n="stopi" s="s" />
                {recorder.state === "stopping" ? "Saving…" : "Stop"}
              </button>
            </>
          }
        >
          {/* The mode's words, tooltip and menu all come from chatMode (state/chat.ts): one answer in the film and in the Library. With no film open there is no mode, and no button. */}
          <Show when={chatMode(props.thread)}>
            {(mode) => (
              <button type="button" class="selb" data-owner="composer" data-picker="behavior" data-chat-mode={mode().kind} title={mode().tip} onClick={(e) => menuAt(e.currentTarget, mode().kind === "runs" ? bypassMenu : behaviorMenu, { up: true, right: true, width: 300, owner: "composer" })}>
                <I n="shield" s="s" />
                {props.width >= 640 ? mode().long : mode().short}
                <I n="cd" s="xs" />
              </button>
            )}
          </Show>
          <Show when={!narrow()}>
            <button type="button" class="selb" data-owner="composer" data-picker="effort" title="How hard the AI thinks: more effort is slower and better for big changes" onClick={(e) => menuAt(e.currentTarget, effortMenu, { up: true, right: true, width: 300, owner: "composer" })}>
              <I n="gauge" s="s" />
              {chat.effort}
              <I n="cd" s="xs" />
            </button>
          </Show>
          <button type="button" class="selb mdl" data-owner="composer" data-picker="model" data-provider={chosenProvider()} title={chosenModel() ? `Which AI answers in this chat: ${modelLabel()}` : `Which AI answers in this chat: Auto picks the model; ${nameOf(chosenProvider())} answers now. Click to choose one.`} onClick={(e) => {
            // The providers' own model lists, read again when older than a few minutes: new models appear as they come.
            void refreshProviders();
            menuAt(e.currentTarget, modelMenu, { up: true, right: true, width: 300, owner: "composer", class: "mpop" });
          }}>
            <I n="finish" s="s" />
            <b>{modelLabel()}</b>
            <I n="cd" s="xs" />
          </button>
          <button type="button" class="send" classList={{ stop: working() && !chat.draft.trim() }} title={working() && !chat.draft.trim() ? "Stop the Director" : "Send (Enter)"} aria-label={working() && !chat.draft.trim() ? "Stop" : "Send"} onClick={submit}>
            <I n={working() && !chat.draft.trim() ? "stopi" : "up"} s="s" />
          </button>
        </Show>
      </div>
      <Show when={!film.path && props.thread !== "library"}>
        <span class="sr-only">No film open</span>
      </Show>
    </div>
  );
}
