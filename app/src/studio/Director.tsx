// The Director dock: the film's conversation, drawn like the Claude Code and Codex
// chats. Your messages in a soft block, the studio's replies as plain
// text, work as compact activity lines, questions as cards that take a click
// or a typed answer, and the composer at the bottom.
import { createEffect, createSignal, For, Match, on, onMount, Show, Switch } from "solid-js";
import { studio, type ChatPart, type EditTarget, type JobView, type StageId } from "../engine";
import { aiName, allowAllCommands, answerQuestion, takesTypedAnswer, archiveChat, archivedChats, chat, currentChat, isHarness, visibleChats, loadThread, markAnswered, newChat, openChat, providers, refreshChats, resend, sayWhatRemains, send, setChat } from "../state/chat";
import { film } from "../state/film";
import { setDock, setUi, ui, isOpen } from "../state/ui";
import { cancelWriter, playFilm, resumeWriter, setPrompt, switchWriter, tell } from "../shell/actions";
import { openReview, openStage } from "../state/review";
import { applyJob, jobFor, unsavedReviewFor } from "../state/jobs";
import { setOnboardingOpen } from "../state/onboarding";
import { SignInButton, SignInFlow } from "../shell/onboarding";
import { menuAt, rich, type MenuItem } from "../shell/overlay";
import { I, IB } from "../ui/icons";
import Markdown from "../ui/Markdown";
import "../styles/cards.css";
import { templateName, thumb } from "../ui/art";
import Composer from "./Composer";
import Tray from "./Tray";
import { addDropped } from "../state/assets";
import { ClipCard } from "./Recorder";
import { recorder, routeClip } from "./recorder-state";
import { NotesPanel, IssuesPanel, openIssues } from "./Docks";
import { onPhone, phoneItems, PhoneWatch } from "./Phone";

/** What to do about a sign-in, per provider and reason (rw-agents NeedsSignIn). */
const SIGN_IN: Record<string, Record<string, [string, string]>> = {
  claude: {
    not_signed_in: ["Claude is not signed in on this computer", "Choose Sign in to Claude and approve it in your browser, then try again. Signed in to the Claude app? Claude Code needs its own one-time sign-in; the app can't share it."],
    expired: ["Your Claude sign-in has expired", "Choose Sign in to Claude and approve it in your browser, then try again."],
    subscription_required: ["Claude Code needs a Claude plan that includes it", "Check your Claude plan, or choose a Codex model in the composer."],
  },
  codex: {
    not_signed_in: ["Codex is not signed in on this computer", "Choose Sign in to Codex and sign in with ChatGPT in your browser, then try again."],
    expired: ["Your Codex sign-in has expired", "Choose Sign in to Codex and sign in again in your browser, then try again."],
    subscription_required: ["Codex needs a ChatGPT plan that includes it", "Check your ChatGPT plan, or choose a Claude model in the composer."],
  },
};

/** A Director edit in words, from the engine's own target (rw-core confirmation_target). */
function changeWords(t: EditTarget): string {
  switch (t.command) {
    case "revise_pending_draft":
      return "Revise the first draft";
    case "asset_add":
      return "Import the attachment into the film's assets";
    case "asset_remove":
      return t.file ? `Delete the film's copy of ${t.file}` : "The file to delete was not identified";
    case "remove_scene":
      return `Remove scene ${t.scene_id}`;
    case "add_scene":
      return `Add scene ${t.scene_id}${t.template ? ` (${templateName(t.template)})` : ""} ${t.before_scene_id ? `before scene ${t.before_scene_id}` : "at the end"}`;
    case "move_scene":
      return `Move scene ${t.scene_id} ${t.before_scene_id ? `before scene ${t.before_scene_id}` : "to the end"}`;
    case "set_sentence_text":
      return `Change line ${t.sentence_id} to "${t.text ?? ""}"`;
    case "set_scene_params":
      return `Change what scene ${t.scene_id} shows on screen`;
    case "take_pick":
      return t.seed == null ? `Clear the take chosen for line ${t.sentence_id}` : `Use the take with seed ${t.seed} for line ${t.sentence_id}`;
    default:
      return t.command;
  }
}

/**
 * The Director asks before it changes the film (S10): in Manual mode, for a
 * pinned take, for every scene removal, and with "Ask before big changes" for
 * scene additions and moves. The card shows the change the film engine
 * named (for Undo and Redo, what that step would do), and only the user's
 * click answers it. The engine checks the film again before it applies it.
 */
function ConfirmCard(props: { p: ChatPart; thread: string }) {
  const c = () => props.p.confirm!;
  const done = () => props.p.answered != null;
  const go = (text: string) => void answerQuestion(props.thread, props.p, text);
  const step = () => (c().call === "undo" ? "Undo, which would: " : c().call === "redo" ? "Redo, which would: " : "");
  const outcome = () => {
    const answer = props.p.answered;
    if (answer !== "Apply this edit") return {
      title: answer, detail: answer?.startsWith("Not answered") ? "Nothing was applied." : "The film is unchanged.",
    };
    const result = c().result;
    if (!result) return { title: "You chose Apply", detail: "No editor result is recorded for this approval." };
    switch (result.status) {
      case "refused": return { title: "Edit refused", detail: result.message };
      case "unchanged": return { title: "The editor made no change." };
      case "applied": return { title: c().target.command === "revise_pending_draft" ? "Draft updated and ready for review." : "Edit applied." };
    }
  };
  return (
    <div class="qcard confirm" classList={{ answered: done() }} data-origin="director" data-qid={props.p.qid} data-command={c().target.command} data-call={c().call}>
      <div class="qh">
        <I n="shield" s="s" />
        {props.p.who}
        <Show when={c().target.scene_id}>
          <span>Scene {c().target.scene_id}</span>
        </Show>
      </div>
      <div class="cfx">
        {step()}
        <b>{changeWords(c().target)}</b>
      </div>
      <Show when={c().target.command === "set_scene_params" && c().target.params}>
        <pre class="cfp">{JSON.stringify(c().target.params, null, 1)}</pre>
      </Show>
      {/* The scene being added, restored or removed, as the film engine read it (bounded). */}
      <Show when={c().target.preview}>
        {(pv) => (
          <div class="cfs" data-preview>
            <For each={pv().narration}>{(line) => <div class="cfl">{line}</div>}</For>
            <Show when={pv().sentence_count > pv().narration.length}>
              <div class="faint">and {pv().sentence_count - pv().narration.length} more {pv().sentence_count - pv().narration.length === 1 ? "line" : "lines"}</div>
            </Show>
            <Show when={pv().params}>
              <pre class="cfp">{JSON.stringify(pv().params, null, 1)}</pre>
            </Show>
            <Show when={pv().params_truncated}>
              <div class="faint">Its on-screen settings are too long to show here.</div>
            </Show>
          </div>
        )}
      </Show>
      <Show when={c().target.pinned_take}>
        {(pin) => (
          <div class="cfr" data-pinned-take>
            <I n="lock" s="xs" /> You picked {pin().seed == null ? "the take" : `the take with seed ${pin().seed}`} for this line. New words mean that take is no longer used and the line is voiced again.
          </div>
        )}
      </Show>
      <div class="muted cfr">{c().target.command === "asset_remove" ? "To restore the file after deletion, add it again from another copy." : c().reason}</div>
      <Show
        when={!done()}
        fallback={
          <div class="qdone">
            <Show when={props.p.answered !== "Apply this edit" || c().result?.status === "applied"}><I n="check" s="xs" /></Show>
            <b>{outcome().title}</b>
            <Show when={outcome().detail}>{(detail) => <span>{detail()}</span>}</Show>
          </div>
        }
      >
        <div class="arow p qopts">
          <For each={props.p.options}>
            {(o, i) => (
              <button type="button" classList={{ pbn: i() === 0, opt: i() !== 0 }} data-answer={o} disabled={o === "Apply this edit" && c().target.command === "asset_remove" && !c().target.file} onClick={() => go(o)}>
                {o}
              </button>
            )}
          </For>
        </div>
        <div class="ft">
          <I n="pausec" s="xs" />
          The Director waits for you. The film engine checks the film again before applying it; if it changed meanwhile, nothing is applied.
        </div>
      </Show>
    </div>
  );
}

function SaveReviewCard(props: { job: JobView }) {
  const [starting, setStarting] = createSignal(false);
  const [error, setError] = createSignal("");
  const retry = async () => {
    const { film: path, provider, continue_request: request, id } = props.job;
    if (!request || path !== film.path || starting() || jobFor(path) || unsavedReviewFor(path)?.id !== id) return;
    setStarting(true);
    setError("");
    try {
      // The user asked to open this draft for review, even if the composer currently skips review.
      applyJob(await studio.continueWriter(path, provider, request, "stop", { ...ui.reviews }, true));
    } catch (e) {
      const reason = e as { title?: string; detail?: string };
      setError([reason.title ?? "The review save could not start.", reason.detail].filter(Boolean).join(" "));
    } finally {
      setStarting(false);
    }
  };
  return <div class="qcard">
    <div class="qh"><I n="script" s="s" />{props.job.error?.title}</div>
    <p>{props.job.error?.detail} {props.job.error?.fix}</p>
    <div class="arow"><button type="button" class="pbn" disabled={starting() || !!jobFor(props.job.film)} onClick={() => void retry()}>Retry saving review</button></div>
    <Show when={error()}><p role="status">{error()}</p></Show>
  </div>;
}

function LegacyReviewCard(props: { p: ChatPart; thread: string }) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const archive = async () => {
    const thread = props.thread;
    const { qid, legacyRevision } = props.p;
    if (!qid || !legacyRevision || props.p.answered || busy() || thread !== film.path) return;
    setBusy(true);
    setError("");
    try {
      await studio.archiveLegacyDraft(thread, legacyRevision);
      markAnswered(thread, qid, "The review was archived. Choose Make when you want a new draft.");
    } catch (e) {
      const reason = e as { kind?: string; title?: string; detail?: string };
      if (reason.kind === "stale_review") markAnswered(thread, qid, "The saved review changed. Check the current review.");
      else setError([reason.title ?? "The review could not be archived.", reason.detail].filter(Boolean).join(" "));
    } finally {
      setBusy(false);
    }
  };
  return <div class="qcard legacy-review">
    <div class="qh"><I n="script" s="s" />Saved draft needs its original inputs</div>
    <Show when={!props.p.answered} fallback={<div class="qdone">{props.p.answered}</div>}>
      <p>To keep reviewing this draft, restore the files and asset index it used, then choose Make again.</p>
      <p>If the changes were intentional, archive this review. The film keeps a copy of the review and its edits. You can then make a new draft from the current inputs.</p>
      <div class="arow"><button type="button" class="tbn" disabled={busy() || !!jobFor(props.thread)} onClick={() => void archive()}>Archive this review</button></div>
      <Show when={error()}><p role="status">{error()}</p></Show>
    </Show>
  </div>;
}

/**
 * A command the film session wants to run (0.4, "Ask before big changes"): what runs, where, and the
 * choice, in the chat's own card style. Answered, it folds to one quiet line.
 */
function CommandCard(props: { p: ChatPart; thread: string }) {
  const [all, setAll] = createSignal(false);
  const done = () => props.p.answered != null;
  const allowed = () => props.p.answered === "Allow";
  const lines = () => (props.p.text ?? "").split("\n").length;
  const long = () => lines() > 8 || (props.p.text ?? "").length > 600;
  const go = (text: string) => void answerQuestion(props.thread, props.p, text);
  return (
    <Show
      when={!done()}
      fallback={
        <div class="cmdcard folded" data-cmd-answer={props.p.answered}>
          <I n={allowed() ? "check" : "x"} s="xs" />
          <span class="cmdstate">{allowed() ? "Ran" : "Skipped"}</span>
          <code class="cmdline">{(props.p.text ?? "").replace(/\s+/g, " ")}</code>
        </div>
      }
    >
      <div class="cmdcard" data-cmd data-qid={props.p.qid}>
        <div class="cmdhead">
          <span class="cmdicon">
            <I n="keyboard" s="s" />
          </span>
          <span class="cmdtitle">
            <b>Run this command?</b>
            <small>In the film's folder, on this PC</small>
          </span>
          <span class="cmdtool">{props.p.who}</span>
        </div>
        <pre class="cmdcode" classList={{ clamp: long() && !all() }}>{props.p.text}</pre>
        <Show when={long()}>
          <button type="button" class="tbn cmdmore" onClick={() => setAll(!all())}>
            {all() ? "Show less" : `Show all ${lines()} lines`}
          </button>
        </Show>
        <div class="cmdacts">
          <button type="button" class="pbn" data-action="allow" onClick={() => go("Allow")}>
            Allow
          </button>
          <button type="button" class="opt" data-action="allow-all" onClick={() => allowAllCommands(props.thread, props.p)}>
            Allow all for this message
          </button>
          <span class="grow" />
          <button type="button" class="tbn pl" data-action="deny" onClick={() => go("Deny")}>
            Don't run
          </button>
        </div>
      </div>
    </Show>
  );
}

/**
 * A question Claude Code shows in its terminal on this PC before a film chat carries on. Its folder-trust
 * question is said plainly, with Trust this folder and Not now, and names the folder Claude Code's own
 * question names (the engine shows this card only when that is the film's folder); any other shows as
 * the terminal shows it (lines and spaces kept), with its own choices and Cancel. The answer goes to
 * Claude Code and the message carries on. A card marked `again` says the earlier answer typed nothing.
 */
function LiveQuestionCard(props: { p: ChatPart; thread: string }) {
  const done = () => props.p.answered != null;
  const ended = () => !!props.p.answered?.startsWith("Not answered");
  const trust = () => props.p.live?.kind === "trust";
  const opts = () => props.p.options ?? [];
  // The button's place goes with its words: two of Claude Code's choices may read alike.
  const go = (text: string, at: number) => void answerQuestion(props.thread, props.p, text, false, at);
  return (
    <div class="qcard livq" classList={{ answered: done() }} data-origin="director" data-qid={props.p.qid} data-live={props.p.live?.kind}>
      <div class="qh">
        <span class="qi">
          <I n={trust() ? "shield" : "quest"} s="xs" />
        </span>
        {props.p.who}
      </div>
      <Show when={props.p.live?.again}>
        <p class="livq-again faint" data-live-again>
          What Claude Code asks changed before your last answer could be typed, so that answer confirmed nothing. This is what it asks now.
        </p>
      </Show>
      <Show
        when={trust()}
        fallback={<pre class="livq-screen">{props.p.live?.screen ?? props.p.text}</pre>}
      >
        <div class="qtext">
          <p>Before it works in a folder, Claude Code asks whether you trust it. Trust this folder answers yes for the folder its question names, so this chat can read, change and run files there:</p>
          <p class="livq-folder">{props.p.live?.folder}</p>
          <p class="faint">Not now stops this message; you're asked again with your next one.</p>
        </div>
        <details class="livq-more">
          <summary>What Claude Code shows</summary>
          <pre class="livq-screen">{props.p.live?.screen}</pre>
        </details>
      </Show>
      <Show
        when={!done()}
        fallback={
          <div class="qdone">
            <I n="check" s="xs" />
            <Show when={!ended()} fallback={<span data-ended>{props.p.answered}</span>}>
              Answered: <b>{props.p.answered}</b>
            </Show>
          </div>
        }
      >
        <div class="cmdacts">
          {/* Claude Code's own choices all look alike: the card doesn't favour one of them. */}
          <For each={opts().slice(0, -1)}>
            {(o, i) => (
              <button type="button" class={trust() && i() === 0 ? "pbn" : "opt"} data-action={trust() ? "trust" : `pick-${i()}`} onClick={() => go(o, i())}>
                {o}
              </button>
            )}
          </For>
          <span class="grow" />
          <button type="button" class="tbn pl" data-action={trust() ? "not-now" : "cancel"} onClick={() => go(opts()[opts().length - 1], opts().length - 1)}>
            {opts()[opts().length - 1]}
          </button>
        </div>
      </Show>
    </div>
  );
}

function QuestionCard(props: { p: ChatPart; thread: string }) {
  if (props.p.qid?.startsWith("live:")) return <LiveQuestionCard p={props.p} thread={props.thread} />;
  if (props.p.qid?.startsWith("harness:")) return <CommandCard p={props.p} thread={props.thread} />;
  if (props.p.confirm) return <ConfirmCard p={props.p} thread={props.thread} />;
  const [typed, setTyped] = createSignal("");
  const done = () => props.p.answered != null;
  // Its message ended before an answer came (0.3.1): it says so and takes none.
  const ended = () => !!props.p.answered?.startsWith("Not answered");
  const go = (text: string) => void answerQuestion(props.thread, props.p, text);
  return (
    <div class="qcard" classList={{ answered: done() }} data-origin={props.p.origin ?? "writer"} data-qid={props.p.qid}>
      <div class="qh">
        <span class="qi">
          <I n={props.p.who === "Reelwright asks" ? "shield" : "quest"} s="xs" />
        </span>
        {props.p.who}
        <Show when={props.p.where}>
          <span>{props.p.where}</span>
        </Show>
      </div>
      <div class="qtext">{rich(props.p.text ?? "")}</div>
      <Show when={props.p.meta}>
        <br />
        <span class="muted">{props.p.meta}</span>
      </Show>
      <Show
        when={!done()}
        fallback={
          <div class="qdone">
            <I n="check" s="xs" />
            <Show when={!ended()} fallback={<span data-ended>{props.p.answered}</span>}>
              {props.p.answered === "answered" ? "Answered" : <>Answered: <b>{props.p.answered}</b></>}
              <span class="faint">{props.p.origin === "director" ? " · the Director carries on" : " · the writer carries on"}</span>
            </Show>
          </div>
        }
      >
        <Show when={props.p.options?.length}>
          <div class="qlist">
            <For each={props.p.options}>
              {(o, i) => (
                <button type="button" class="qrow" onClick={() => go(o)}>
                  <span class="qn">{i() + 1}</span>
                  <span class="ql">{o}</span>
                  <I n="cr" s="xs" />
                </button>
              )}
            </For>
          </div>
        </Show>
        <Show when={takesTypedAnswer(props.p)}>
          <div class="qtype">
            <input
              placeholder={props.p.options?.length ? "or type the answer" : "Type the answer"}
              aria-label="Your answer"
              value={typed()}
              onInput={(e) => setTyped(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && typed().trim()) {
                  e.preventDefault();
                  go(typed());
                }
              }}
            />
            <button type="button" class="qsend" aria-label="Answer" title="Answer (Enter)" disabled={!typed().trim()} onClick={() => go(typed())}>
              <I n="up" s="xs" />
            </button>
          </div>
        </Show>
        <Show when={props.p.foot}>
          <div class="ft">
            <I n="pausec" s="xs" />
            {props.p.foot}
          </div>
        </Show>
      </Show>
    </div>
  );
}

/**
 * The writer (or the Director) needs a sign-in. For the writer's stopped
 * request the card offers its own ways out, on exactly that request: Switch
 * to the other provider (a fresh session with the same brief) or Cancel it.
 */
function SignInCard(props: { p: ChatPart; thread: string }) {
  const provider = () => (props.p.provider === "claude" ? "claude" : "codex");
  const other = () => (provider() === "claude" ? "codex" : "claude");
  const otherName = () => (other() === "claude" ? "Claude" : "Codex");
  const words = () => SIGN_IN[provider()][props.p.reason ?? "not_signed_in"] ?? SIGN_IN[provider()].not_signed_in;
  const [busy, setBusy] = createSignal(false);
  // The card's own id, so its outcome is kept with it (switched or cancelled).
  const qid = () => `signin-${props.p.request ?? ""}`;
  const done = () => props.p.answered;
  const writer = () => !props.p.rid && props.thread !== "library";
  /** Signed in now (in the app, 0.8.3): Try again leads; until then, Sign in does. */
  const signedIn = () => !!providers().find((p) => p.id === provider())?.signed_in;
  const plan = () => props.p.reason === "subscription_required";
  /**
   * Try again: exactly the stopped request this card names, with the choices it began with. A card
   * that names no request offers no Try again (it cannot say which request it would resume, and an
   * ordinary make could run another); it says to make the film again once signed in.
   */
  const retry = async () => {
    const request = props.p.request;
    if (!request || busy()) return;
    setBusy(true);
    const r = await resumeWriter(props.thread, request, provider());
    setBusy(false);
    if (r === "moved_on") markAnswered(props.thread, qid(), "Not sent: the writer has moved on");
  };
  const act = async (what: "switch" | "cancel") => {
    const request = props.p.request;
    if (!request || busy()) return;
    setBusy(true);
    const ok = what === "switch" ? await switchWriter(props.thread, request, other()) : await cancelWriter(props.thread, request);
    setBusy(false);
    if (ok) markAnswered(props.thread, qid(), what === "switch" ? `Switched to ${otherName()}` : "Cancelled");
  };
  return (
    <div class="qcard signin" data-request={props.p.request}>
      <div class="qh">
        <I n="user" s="s" />
        Sign in to {provider() === "claude" ? "Claude" : "Codex"}
        <span>{props.p.rid ? "for the Director" : "to write the script"}</span>
      </div>
      <b>{words()[0]}.</b> {words()[1]}
      <Show
        when={!done()}
        fallback={
          <div class="sdone">
            <I n="check" s="xs" />
            {done()}
          </div>
        }
      >
        <div class="arow p">
          <Show when={!signedIn() && !plan()}>
            <SignInButton id={provider()} class="pbn" inChat />
          </Show>
          <Show when={writer() && props.p.request}>
            <button type="button" class={signedIn() || plan() ? "pbn" : "opt"} data-action="signin-retry" disabled={busy() || !!jobFor(props.thread)} onClick={() => void retry()}>
              Try again
            </button>
          </Show>
          <Show when={provider() === "claude" && plan()}>
            <button type="button" class="opt" data-action="check-claude" title="See whether Claude Code is installed and signed in, and how to fix it" onClick={() => setOnboardingOpen(true)}>
              Check Claude Code
            </button>
          </Show>
          <Show when={writer() && props.p.request}>
            <button type="button" class="opt" data-action="switch-provider" disabled={busy() || !!jobFor(props.thread)} title={`The stopped request goes to ${otherName()}, which writes the script in a fresh session from the same brief`} onClick={() => void act("switch")}>
              Switch to {otherName()}
            </button>
            <button type="button" class="opt" data-action="cancel-request" disabled={busy() || !!jobFor(props.thread)} title="Close this stopped request; nothing is sent" onClick={() => void act("cancel")}>
              Cancel
            </button>
          </Show>
        </div>
        <SignInFlow id={provider()} />
        <Show when={writer() && !props.p.request}>
          <div class="ft" data-unnamed>This card does not name its script request, so it cannot resume it. Once you are signed in, make the film again.</div>
        </Show>
        <div class="ft">Reelwright never sees your password; each app keeps its own sign-in.</div>
      </Show>
    </div>
  );
}

/**
 * When a plan's usage limit resets, in words: the local time from the engine's
 * UTC `resets_at` ("Tue Dec 2 at 4:33 PM"), else the provider's own clock or
 * date, else "later".
 */
export function resetWords(at: string | null | undefined, hint: string | null | undefined): string {
  const d = at ? new Date(at) : null;
  if (d && !Number.isNaN(d.getTime())) {
    const time = d.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
    const day = d.toDateString() === new Date().toDateString() ? "today" : `${d.toLocaleDateString("en-US", { weekday: "short" })} ${d.toLocaleDateString("en-US", { month: "short" })} ${d.getDate()}`;
    return `It resets ${day} at ${time}.`;
  }
  if (hint) return `It resets ${/^\d/.test(hint) ? "at " : ""}${hint}.`;
  return "It resets later.";
}

/**
 * The writer or the Director stopped at the plan's usage limit (0.3.1
 * `provider_limit`): a calm card, not an error and not a sign-in. Try again
 * resumes the paused writer request (or sends the Director message again);
 * when the other provider is signed in, it can take the request over.
 */
function LimitCard(props: { p: ChatPart; thread: string }) {
  const name = (p: string) => (p === "claude" ? "Claude" : "Codex");
  const provider = () => (props.p.provider === "codex" ? "codex" : "claude");
  const other = () => (provider() === "claude" ? "codex" : "claude");
  const director = () => !!props.p.rid;
  // A limited Director message that already changed the film or the draft is not sent again whole.
  const made = () => (director() ? (props.p.made ?? 0) : 0);
  const canSwitch = () => providers().some((x) => x.id === other() && x.signed_in) && (director() ? !!props.p.retry : !!props.p.request);
  const [busy, setBusy] = createSignal(false);
  // One Director message runs at a time (its Stop and Auto or Manual follow it); a make holds the writer.
  const held = () => busy() || (director() ? !!chat.request : !!jobFor(props.thread));
  const done = () => props.p.answered;
  const qid = () => props.p.qid ?? "";
  /** The message back in the composer, with its kept files, to say only what is left (once). */
  const remains = async () => {
    const retry = props.p.retry;
    if (!retry || held()) return;
    setBusy(true);
    const thread = props.thread;
    const id = qid();
    const moved = await sayWhatRemains(thread, retry);
    setBusy(false);
    if (moved) markAnswered(thread, id, "Back in the composer to say what is left");
  };
  const go = async (via: "claude" | "codex") => {
    if (busy()) return;
    setBusy(true);
    try {
      const moved = via !== provider();
      if (director()) {
        // The limited message as it was sent (its text, its files' kept bytes and its draft); the composer
        // is left alone. The card says it went once the engine takes it.
        const retry = props.p.retry;
        if (!retry) return;
        const r = await resend(props.thread, retry, via, () => markAnswered(props.thread, qid(), moved ? `Asked ${name(via)} instead` : "Sent again"));
        if (r === "draft") markAnswered(props.thread, qid(), "Not sent: the draft had changed");
        else if (r === "files") markAnswered(props.thread, qid(), "Not sent: a file it carried is gone");
      } else if (moved) {
        if (await switchWriter(props.thread, props.p.request ?? "", via)) markAnswered(props.thread, qid(), `Switched to ${name(via)}`);
      } else {
        // Exactly the paused request this card names, with the options and time limit it began with.
        const request = props.p.request;
        if (!request) return void tell("This card does not name its script request. Make the film again to carry on.");
        const r = await resumeWriter(props.thread, request, via);
        if (r === "moved_on") markAnswered(props.thread, qid(), "Not sent: the writer has moved on");
      }
    } finally {
      setBusy(false);
    }
  };
  return (
    <div class="qcard limit" data-provider={provider()} data-request={props.p.request} data-rid={props.p.rid}>
      <div class="qh">
        <I n="clock" s="s" />
        Usage limit reached
        <span>{director() ? "for the Director" : "while writing the script"}</span>
      </div>
      <b>Your {name(provider())} plan's usage limit is reached.</b> <span data-reset>{resetWords(props.p.resetsAt, props.p.resetHint)}</span>
      <Show
        when={!done()}
        fallback={
          <div class="sdone">
            <I n="check" s="xs" />
            {done()}
          </div>
        }
      >
        <Show
          when={!made()}
          fallback={
            <div class="arow p">
              <button type="button" class="pbn" data-action="limit-remains" disabled={held()} title="The message goes back to the composer with its files; say only what is left" onClick={() => void remains()}>
                Say what remains
              </button>
            </div>
          }
        >
          <div class="arow p">
            <button type="button" class="pbn" data-action="limit-retry" disabled={held()} onClick={() => void go(provider())}>
              Try again
            </button>
            <Show when={canSwitch()}>
              <button type="button" class="opt" data-action="limit-switch" disabled={held()} title={director() ? `${name(other())} answers the same message` : `${name(other())} takes over the paused request and writes the script in a fresh session from the same brief`} onClick={() => void go(other())}>
                {director() ? `Ask ${name(other())} instead` : `Write with ${name(other())} instead`}
              </button>
            </Show>
          </div>
        </Show>
        <div class="ft">
          {!director()
            ? "Nothing is lost: the request waits where it stopped."
            : made()
              ? `Part of this message is already done (${made() === 1 ? "1 change, listed above" : `${made()} changes, listed above`}). Sending all of it again could repeat ${made() === 1 ? "that change" : "those changes"}, so say only what is left.`
              : "Your message is kept. Nothing in the film changed."}
        </div>
      </Show>
    </div>
  );
}

function Part(props: { p: ChatPart; thread: string }) {
  const act = (label: string, sendText?: string) => {
    // The app's own cards act directly: open the review area, play the film.
    if (sendText === "__review") return void openReview();
    if (sendText?.startsWith("__stage:")) return void openStage(sendText.slice(8) as StageId);
    if (sendText === "__play") return playFilm();
    if (sendText) void send(props.thread, sendText);
    else tell(`"${label}" runs once the Director session layer is connected (rw-agents)`, "stub");
  };
  return (
    <Switch>
      <Match when={props.p.kind === "user"}>
        <div class="um">
          {rich(props.p.text ?? "")}
          <Show when={props.p.files?.length}>
            <div class="fcs">
              <For each={props.p.files}>
                {(f) => (
                  <span class="fc">
                    <span class="ic">
                      <I n={f.icon} s="s" />
                    </span>
                    <span>
                      <b>{f.name}</b>
                      <small>{f.meta}</small>
                    </span>
                  </span>
                )}
              </For>
            </div>
          </Show>
        </div>
        <Show when={props.p.meta}>
          <div class="umeta">{props.p.meta}</div>
        </Show>
      </Match>
      <Match when={props.p.kind === "reply"}>
        <div class="rp">
          <Markdown text={props.p.text ?? ""} />
          <Show when={props.p.meta}>
            <div class="rmeta">{props.p.meta}</div>
          </Show>
          <Show when={props.p.actions?.length}>
            <div class="arow" classList={{ p: props.p.actions!.some((a) => a.primary), c: props.p.actions![0].icon === "clip" }}>
              <For each={props.p.actions}>
                {(a) => (
                  <Switch fallback={<button type="button" class="tbn" onClick={() => act(a.label, a.send)}>{a.icon ? <I n={a.icon} s="s" /> : null}{a.label}</button>}>
                    <Match when={a.icon === "clip"}>
                      <button type="button" class="clip" onClick={() => act(a.label, a.send)}>
                        <span class="pl">
                          <I n="play" s="xs" />
                        </span>
                        {a.label}
                      </button>
                    </Match>
                    <Match when={a.primary}>
                      <button type="button" class="pbn" onClick={() => act(a.label, a.send)}>
                        {a.label}
                      </button>
                    </Match>
                  </Switch>
                )}
              </For>
            </div>
          </Show>
        </div>
      </Match>
      <Match when={props.p.kind === "tool"}>
        <ToolStep tool={props.p.who ?? ""} cmd={props.p.text ?? ""} running={!!props.p.running} />
      </Match>
      <Match when={props.p.kind === "tools"}>
        <ToolSteps steps={props.p.steps ?? []} running={!!props.p.running} />
      </Match>
      <Match when={props.p.kind === "acts"}>
        <div class="acts">
          <For each={props.p.acts}>
            {(a) => (
              <div class="act">
                <span class="mk" classList={{ run: a.run, off: a.off }}>
                  <I n={a.run ? "spin" : a.off ? "minus" : "check"} s="s" />
                </span>
                <span class="ell">{rich(a.text)}</span>
                <span class="cv">
                  <I n={a.open ? "cd" : "cr"} s="xs" />
                </span>
              </div>
            )}
          </For>
        </div>
        <Show when={props.p.progress}>
          <div class="actx">
            <span class="bar">
              <i style={{ width: `${props.p.progress!.pct}%` }} />
            </span>
            {props.p.progress!.text}
          </div>
        </Show>
      </Match>
      <Match when={props.p.kind === "cards"}>
        <div class="tcards">
          <For each={props.p.cards}>
            {(c) => (
              <button type="button" class="tcd" classList={{ on: c.on }} onClick={() => void send(props.thread, ["the first one", "the second one", "the third one"][c.n - 1] ?? `number ${c.n}`)}>
                <div class="th">
                  <div class="art" innerHTML={thumb(c.poster)} />
                  <span class="nb">{c.n}</span>
                </div>
                <div class="tx">
                  <b>{c.title}</b>
                  {c.text}
                </div>
              </button>
            )}
          </For>
        </div>
      </Match>
      <Match when={props.p.kind === "strip"}>
        <div class="sstrip">
          <For each={props.p.posters}>{(n) => <div class="th" innerHTML={thumb(n)} />}</For>
        </div>
      </Match>
      <Match when={props.p.kind === "ready"}>
        <div class="qcard ready" data-stage={props.p.stage ?? "script"}>
          <div class="qh">
            <I n={({ storyboard: "board", voice: "voice", music: "sound", cut: "cut" } as Record<string, string>)[props.p.stage ?? ""] ?? "script"} s="s" />
            {props.p.who}
          </div>
          <span class="muted">{rich(props.p.text ?? "")}</span>
          <Show when={props.p.actions?.length}>
            <div class="arow p">
              <For each={props.p.actions}>
                {(a) => (
                  <button type="button" classList={{ pbn: !!a.primary, tbn: !a.primary }} onClick={() => act(a.label, a.send)}>
                    {a.label}
                  </button>
                )}
              </For>
            </div>
          </Show>
        </div>
      </Match>
      <Match when={props.p.kind === "question"}>
        <QuestionCard p={props.p} thread={props.thread} />
      </Match>
      <Match when={props.p.kind === "legacy_review"}>
        <LegacyReviewCard p={props.p} thread={props.thread} />
      </Match>
      <Match when={props.p.kind === "signin"}>
        <SignInCard p={props.p} thread={props.thread} />
      </Match>
      <Match when={props.p.kind === "limit"}>
        <LimitCard p={props.p} thread={props.thread} />
      </Match>
    </Switch>
  );
}

/** Where each conversation was scrolled to when it was left; none is the bottom. */
const chatScroll = new Map<string, number | undefined>();
/** The Director in plain words (0.9.0: newcomers didn't know the name). */
const DIRECTOR_TIP = "Director: the film's AI chat. Ask it to write, change or explain the film (Ctrl+J)";
export function Chat(props: { thread: string }) {
  let box: HTMLDivElement | undefined;
  const unsavedReview = () => unsavedReviewFor(props.thread);
  onMount(() => void loadThread(props.thread));
  createEffect(on(() => props.thread, (t) => void loadThread(t)));
  // New words scroll to the bottom. Back in a conversation that was left (another film, the Library),
  // it is where it was left: at the bottom, or where it was scrolled to (0.9.0).
  let shown = props.thread;
  createEffect(
    on([() => props.thread, () => (chat.threads[props.thread] ?? []).length, () => unsavedReview()?.id], ([t]) => {
      const back = t !== shown ? chatScroll.get(t) : undefined;
      shown = t;
      queueMicrotask(() => box && (box.scrollTop = back ?? box.scrollHeight));
    }),
  );
  const keepScroll = () => box && chatScroll.set(props.thread, box.scrollHeight - box.scrollTop - box.clientHeight < 4 ? undefined : box.scrollTop);
  // A new Recorder clip's card is at the bottom: scroll it into view (the tray sits between the chat and the composer).
  createEffect(on(() => recorder.clip?.id, (id) => id && queueMicrotask(() => box && (box.scrollTop = box.scrollHeight))));
  const sendClip = () => void routeClip("chat");
  const [over, setOver] = createSignal(false);
  return (
    <div
      class="chat"
      ref={box}
      onScroll={keepScroll}
      classList={{ drop: over() }}
      onDragOver={(e) => {
        if (!e.dataTransfer?.types.includes("Files")) return;
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={(e) => e.currentTarget === e.target && setOver(false)}
      onDrop={(e) => {
        // Files dropped on the conversation go into the film's assets (the composer attaches them to a message instead).
        if (!e.dataTransfer?.files.length) return;
        e.preventDefault();
        setOver(false);
        void addDropped(props.thread === "library" || props.thread === "none" ? null : props.thread, e.dataTransfer.files);
      }}
    >
      <Show when={(chat.threads[props.thread] ?? []).length === 0 && !recorder.clip && !unsavedReview()}>
        <div class="empty-chat">
          <b>{!film.path ? "Say what you want to make." : film.scenes.length ? `Ask the Director about ${film.name}.` : `Say what ${film.name} should be.`}</b>
          <span>Ask it to change lines or scenes, move or remove scenes, or explain the film. Drop photos, clips, music or a logo here to add them to the film's assets.</span>
        </div>
      </Show>
      <For each={chat.threads[props.thread] ?? []}>{(p) => <Part p={p} thread={props.thread} />}</For>
      <Show when={unsavedReview()} keyed>{job => <SaveReviewCard job={job} />}</Show>
      <Show when={recorder.clip}>
        <ClipCard onSend={sendClip} />
      </Show>
    </div>
  );
}

/** A session step's tool, in plain words. */
const TOOL: Record<string, string> = { Bash: "Bash", commandExecution: "Command", PowerShell: "PowerShell", Read: "Read", Write: "Write", Edit: "Edit", MultiEdit: "Edit", fileChange: "Edit", Grep: "Search", Glob: "Find", LS: "List", WebFetch: "Fetch", WebSearch: "Search the web", TodoWrite: "Plan", Task: "Agent", mcpToolCall: "Tool" };
const toolName = (t: string) => TOOL[t] ?? (t || "Step");
const isCommand = (t: string) => /^(Bash|commandExecution|PowerShell)$/.test(t);
const isEdit = (t: string) => /^(Write|Edit|MultiEdit|fileChange|NotebookEdit)$/.test(t);
const isRead = (t: string) => /^(Read|Grep|Glob|LS)$/.test(t);
/** One line of a step: its first line, spaces squeezed. */
const firstLine = (s: string) => s.replace(/\s+/g, " ").trim();

/** One step, like Claude Code shows it: a summary line that shimmers while it runs; click for the whole of it. */
export function ToolStep(props: { tool: string; cmd: string; running: boolean }) {
  const [open, setOpen] = createSignal(false);
  return (
    <div class="tstep" classList={{ run: props.running, open: open() }}>
      <button type="button" class="tsl" onClick={() => setOpen((o) => !o)} aria-expanded={open()}>
        <span class="tdot" />
        <b>{toolName(props.tool)}</b>
        <span class="targ">{firstLine(props.cmd)}</span>
        <I n={open() ? "cd" : "cr"} s="xs" />
      </button>
      <Show when={open()}>
        <div class="tbody">
          <Markdown text={`\`\`\`${isCommand(props.tool) ? "command" : "text"}\n${props.cmd}\n\`\`\``} />
        </div>
      </Show>
    </div>
  );
}

/**
 * A message's steps, folded into one line: while it runs, the step it is on; when it ends, what it did
 * ("Ran 4 commands · edited 1 file"). Show steps opens the list.
 */
export function ToolSteps(props: { steps: { tool: string; cmd: string }[]; running?: boolean }) {
  const [open, setOpen] = createSignal(false);
  const summary = () => {
    const n = (f: (t: string) => boolean) => props.steps.filter((s) => f(s.tool)).length;
    const runs = n(isCommand);
    const edits = n(isEdit);
    const reads = n(isRead);
    const other = props.steps.length - runs - edits - reads;
    const parts = [
      runs && `Ran ${runs} command${runs === 1 ? "" : "s"}`,
      edits && `edited ${edits} file${edits === 1 ? "" : "s"}`,
      reads && `read ${reads}`,
      other && `${other} other step${other === 1 ? "" : "s"}`,
    ].filter(Boolean) as string[];
    const s = parts.join(" · ");
    return s.charAt(0).toUpperCase() + s.slice(1);
  };
  const now = () => props.steps[props.steps.length - 1];
  return (
    <div class="tsteps" classList={{ run: props.running }}>
      <button type="button" class="tsl sum" onClick={() => setOpen((o) => !o)} aria-expanded={open()}>
        <Show when={props.running} fallback={<I n="check" s="xs" />}>
          <span class="tdot" />
        </Show>
        <span class="targ">{props.running && now() ? `${toolName(now().tool)} · ${firstLine(now().cmd)}` : summary()}</span>
        <span class="tshow">{open() ? "Hide steps" : "Show steps"}</span>
        <I n={open() ? "cd" : "cr"} s="xs" />
      </button>
      <Show when={open()}>
        <div class="tlist">
          <For each={props.steps}>{(s, i) => <ToolStep tool={s.tool} cmd={s.cmd} running={!!props.running && i() === props.steps.length - 1} />}</For>
        </div>
      </Show>
    </div>
  );
}

/** "3 min ago", "yesterday", or the date: when a chat was last used. */
function ago(ms: number): string {
  const s = Math.max(0, (Date.now() - ms) / 1000);
  if (s < 90) return "just now";
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  if (s < 172800) return "yesterday";
  return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/** New chat: one per AI, signed in or not (a chat that is not signed in says how when it is used). */
function newChatMenu(key: string): MenuItem[] {
  const signed = new Set(providers().filter((p) => p.signed_in).map((p) => p.id));
  return (["claude", "codex"] as const).map((p) => ({
    label: `New ${aiName(p)} chat`,
    detail: `${aiName(p)} answers every message in it${signed.has(p) ? "" : " · not signed in yet"}`,
    icon: "newchat",
    run: () => newChat(key, p),
  }));
}

/** Rename one of the film's chats. */
function renameChat(key: string, c: { id: string; title: string; provider: string }) {
  setPrompt({
    title: "Rename chat",
    label: `This chat uses ${aiName(c.provider)}`,
    value: c.title,
    ok: "Rename",
    run: async (name) => {
      try {
        await studio.harnessRename(key, c.id, name);
        await refreshChats(key);
        return null;
      } catch (e) {
        return (e as { title?: string }).title ?? "The chat could not be renamed.";
      }
    },
  });
}

/** A chat tab's right-click menu. */
function tabMenu(key: string, c: { id: string; title: string; provider: string; turns: number }): MenuItem[] {
  return [
    { label: "Rename", icon: "edit", disabled: !c.turns, run: () => renameChat(key, c) },
    { label: "Archive", detail: "Hidden from the tabs and kept with the film; Unarchive from the chat list", icon: "folder", run: () => void archiveChat(key, c.id, true) },
    { sep: true },
    ...phoneItems(key, c),
  ];
}

/** This film's chats, most recent first: open one, rename the open one, or start another. */
function chatsMenu(key: string): MenuItem[] {
  const list = visibleChats(key);
  const cur = currentChat(key);
  const running = chat.request?.film === key ? chat.request.rid : null;
  const items: MenuItem[] = [{ head: "This film's chats" }];
  if (!list.length) items.push({ label: "No chats yet", detail: "Your first message starts one", disabled: true });
  for (const c of list)
    items.push({
      label: c.title || "Chat",
      detail: `${aiName(c.provider)} · ${c.turns ? `${c.turns} message${c.turns === 1 ? "" : "s"} · ${ago(c.last_ms)}` : "no messages yet"}`,
      checked: c.id === cur,
      run: () => void openChat(key, c.id),
    });
  const open = list.find((c) => c.id === cur && c.turns);
  items.push({ sep: true }, {
    label: "Rename this chat",
    icon: "edit",
    disabled: !open,
    run: () => open && renameChat(key, open),
  });
  items.push(...newChatMenu(key));
  const old = archivedChats(key);
  if (old.length) items.push({ sep: true }, { label: "Archived chats", hint: `${old.length}`, icon: "folder", sub: () => old.map((c) => ({ label: c.title || "Chat", detail: `${aiName(c.provider)} · Unarchive`, run: () => void archiveChat(key, c.id, false) })) });
  if (running) items.push({ label: "A message is still running; new messages wait for it", disabled: true });
  return items;
}

export default function DirectorDock(props: { width: number }) {
  const thread = () => (ui.view === "library" ? "library" : film.path ?? "none");
  const tabbed = () => ui.view === "studio" && (isOpen("notes") || isOpen("issues"));
  // A film session's open chat and its AI follow the film's name (0.4.2: one AI per chat).
  const open = () => (chat.chats[thread()] ?? []).find((c) => c.id === currentChat(thread()));
  const sub = () => (ui.view === "library" ? "Library" : open() ? `${film.name} · ${aiName(open()!.provider)}` : film.name);
  const sessions = () => thread() !== "library" && thread() !== "none" && isHarness(thread());
  return (
    <div class="surf dock director" style={{ width: `${props.width}px` }}>
      <div class="dh">
        <Show when={tabbed()} fallback={<><span title={DIRECTOR_TIP}>Director</span><span class="sub">{sub()}</span></>}>
          <button type="button" class="t" title={DIRECTOR_TIP} classList={{ on: ui.directorTab === "director" }} onClick={() => setUi("directorTab", "director")}>
            Director
          </button>
          <Show when={isOpen("notes")}>
            <button type="button" class="t" classList={{ on: ui.directorTab === "notes" }} onClick={() => setUi("directorTab", "notes")}>
              Notes <em>{film.notes.length}</em>
            </button>
          </Show>
          <Show when={isOpen("issues")}>
            <button type="button" class="t" classList={{ on: ui.directorTab === "issues" }} onClick={() => setUi("directorTab", "issues")}>
              Issues <em data-issues-count>{openIssues().length}</em>
            </button>
          </Show>
        </Show>
        <span class="grow" />
        <IB
          n="history"
          title={sessions() ? "This film's chats" : "Earlier conversations about this film"}
          onClick={(e) => (sessions() ? menuAt(e.currentTarget as Element, () => chatsMenu(thread()), { width: 320, right: true, owner: "director" }) : tell("Not built yet: earlier conversations (rw-agents director_threads)", "stub"))}
        />
        <IB
          n="newchat"
          title={sessions() ? "New chat: Claude or Codex, one AI per chat" : "Start a fresh conversation (the old one is kept)"}
          onClick={(e) => {
            if (sessions()) return menuAt(e.currentTarget as Element, () => newChatMenu(thread()), { width: 300, right: true, owner: "director" });
            // TODO(engine): rw-agents conversation threads; the session layer keeps one per film for now.
            setChat("threads", thread(), []);
            tell("Cleared here. The conversation is kept with the film and comes back when the film opens again.");
          }}
        />
        <IB n="x" title="Close the Director (Ctrl+Alt+D)" onClick={() => setDock("director", false)} disabled={ui.locked} />
      </div>
      <PhoneWatch film={thread} />
      <Show when={sessions() && (!tabbed() || ui.directorTab === "director")}>
        <div class="chtabs">
          <div class="chscroll" role="tablist" aria-label="This film's chats">
          <For each={visibleChats(thread())}>
            {(c) => (
              <button
                type="button"
                role="tab"
                class="chtab"
                classList={{ on: c.id === currentChat(thread()) }}
                aria-selected={c.id === currentChat(thread())}
                title={`${c.title || "Chat"} · ${aiName(c.provider)}${c.turns ? ` · ${ago(c.last_ms)}` : ""} (right-click to rename or archive)`}
                onClick={() => void openChat(thread(), c.id)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  menuAt(e.currentTarget as Element, () => tabMenu(thread(), c), { width: 260, owner: "director" });
                }}
              >
                <span class="ai" data-ai={c.provider}>{aiName(c.provider)}</span>
                <span class="ell">{c.title || "Chat"}</span>
                <Show when={onPhone(thread(), c.id)}>
                  <span class="phb" title="Live on your phone. Right-click for its link.">
                    <I n="phone" s="xs" />
                  </span>
                </Show>
              </button>
            )}
          </For>
          </div>
          <button type="button" class="chtab add" title="New chat: Claude or Codex, one AI per chat" onClick={(e) => menuAt(e.currentTarget as Element, () => newChatMenu(thread()), { width: 300, owner: "director" })}>
            <I n="plus" s="xs" />
          </button>
        </div>
      </Show>
      <Switch fallback={<><Chat thread={thread()} /><Tray thread={thread()} width={props.width} /><Composer thread={thread()} width={props.width} /></>}>
        <Match when={tabbed() && ui.directorTab === "notes"}>
          <NotesPanel />
        </Match>
        <Match when={tabbed() && ui.directorTab === "issues"}>
          <IssuesPanel />
        </Match>
      </Switch>
    </div>
  );
}

