// The Claude Code step: a first-run dialog and the same panel in Settings >
// Claude Code (state/onboarding.ts). Claude Code leads; Codex is the
// alternative. Plain words, the app's own dialog and tokens, no red: a missing
// program or sign-in is a next step, not an error.
//
// Sign in (0.8.3): "Sign in to Claude" (here, in the chat's sign-in card and
// on the composer) runs Claude Code's own sign-in, which opens the browser;
// SignInFlow shows the wait, "Open the page again", Cancel, and a field for
// the code the page shows when the browser can't call Claude Code back.
import { createMemo, createSignal, Match, onCleanup, onMount, Show, Switch } from "solid-js";
import { studio, type LoginView } from "../engine";
import { aiCheck, aiState, cancelSignIn, checkAi, claudeNeedsSignIn, closedWithWindow, endedBy, login, loginError, onboardingOpen, openSignInPage, sendCode, setOnboardingOpen, signIn, signingIn, type AiState } from "../state/onboarding";
import { autoProvider, chat, chatProvider } from "../state/chat";
import { film } from "../state/film";
import { setUi } from "../state/ui";
import { I } from "../ui/icons";
import { Modal } from "./dialogs";
import { tell } from "./actions";

const ago = (ms: number | null) => (ms ? new Date(ms).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" }) : "");

/** What to say for each state, for Claude Code and for Codex. */
function words(id: "claude" | "codex", state: AiState, version: string | null): { head: string; body: string; icon: string } {
  const v = version ? ` ${version}` : "";
  if (id === "claude") {
    switch (state) {
      case "signed_in":
        return { icon: "checkc", head: `Claude Code${v} is installed and signed in`, body: "Claude writes your scripts and answers in the Director. It uses your own Claude plan; Reelwright adds no charge." };
      case "missing":
        return { icon: "download", head: "Claude Code is not on this computer yet", body: "Install it from Anthropic's page (it needs a Claude Pro, Max, Team or Enterprise plan), then choose Check again and sign in here." };
      case "not_signed_in":
        return { icon: "user", head: `Claude Code${v} is installed, but not signed in`, body: `Choose Sign in to Claude and approve it in your browser. ${CLAUDE_APP}` };
      case "expired":
        return { icon: "user", head: `Your Claude Code${v} sign-in has expired`, body: "Choose Sign in to Claude and approve it in your browser." };
      case "subscription_required":
        return { icon: "user", head: `Claude Code${v} is signed in, but your plan does not include it`, body: "Claude Code needs a Claude Pro, Max, Team or Enterprise plan. Change your plan, or use Codex below instead." };
      case "checking":
        return { icon: "spin", head: "Looking for Claude Code…", body: "This takes a few seconds." };
      default:
        return { icon: "help", head: `Claude Code${v} is installed; its sign-in could not be checked`, body: "Choose Check again. If it keeps saying this, open Claude Code once in a terminal (type claude) to make sure it starts." };
    }
  }
  switch (state) {
    case "signed_in":
      return { icon: "checkc", head: `Codex${v} is installed and signed in`, body: "You can choose a Codex model in the composer any time." };
    case "missing":
      return { icon: "download", head: "Codex is not on this computer", body: "Not needed if you use Claude. To use it instead, install the Codex app and sign in with ChatGPT." };
    case "checking":
      return { icon: "spin", head: "Looking for Codex…", body: "" };
    case "unknown":
      return { icon: "help", head: `Codex${v} is installed; its sign-in could not be checked`, body: "Choose Check again." };
    case "not_signed_in":
    case "expired":
      return { icon: "user", head: `Codex${v} is installed, but not signed in`, body: "Not needed if you use Claude. To use it instead, choose Sign in to Codex and sign in with ChatGPT in your browser." };
    default:
      return { icon: "user", head: `Codex${v} is installed, but not signed in`, body: "Not needed if you use Claude. To use it instead, open the Codex app and sign in with ChatGPT." };
  }
}

/** The one plain line for people who use the Claude app every day. */
export const CLAUDE_APP = "Signed in to the Claude app? Claude Code needs its own one-time sign-in; the app can't share it.";

const NAME = { claude: "Claude", codex: "Codex" } as const;
const PROGRAM = { claude: "Claude Code", codex: "Codex" } as const;

/** "Sign in to Claude" (or Codex): runs the program's own sign-in, which opens the browser. */
export function SignInButton(props: { id: "claude" | "codex"; class?: string; inChat?: boolean }) {
  return (
    <button type="button" class={props.class ?? "tbn ol"} data-action={`signin-${props.id}`} disabled={signingIn(props.id)} title={`Start ${PROGRAM[props.id]}'s own sign-in; your browser opens to finish it`} onClick={() => void signIn(props.id, props.inChat)}>
      <I n="user" s="s" />
      Sign in to {NAME[props.id]}
    </button>
  );
}

/** How a sign-in that didn't finish ended, in plain words. */
function endWords(v: LoginView): string | null {
  const again = `Choose Sign in to ${NAME[v.provider]} to try again.`;
  switch (v.phase) {
    case "timed_out":
      return `The sign-in waited ${Math.round(v.limit_seconds / 60)} minutes for your browser and stopped. ${again}`;
    case "cancelled":
      return endedBy() === "closed" ? closedWords(v.provider) : `You cancelled the sign-in. ${again}`;
    case "stopped":
      if (v.why === "no_page") return `${PROGRAM[v.provider]} didn't open its sign-in page. ${again}`;
      if (v.why === "code_refused") return `${PROGRAM[v.provider]} couldn't sign in with that code. ${again} Then copy the new code from the page.`;
      return `The sign-in stopped before it finished. ${again}`;
    default:
      return null;
  }
}

let flows = 0;

/** A sign-in stopped because the window showing it closed. */
const closedWords = (id: "claude" | "codex") => `The sign-in stopped when its window closed. Choose Sign in to ${NAME[id]} to try again.`;

/**
 * The sign-in for `id`, while it runs and how it ended: approve in the browser (the page again, or Cancel),
 * the code the page shows when the browser can't call Claude Code back, and "Claude is signed in".
 */
export function SignInFlow(props: { id: "claude" | "codex" }) {
  const v = () => {
    const l = login();
    return l && l.provider === props.id ? l : null;
  };
  const error = () => {
    const e = loginError();
    return e && e.provider === props.id ? e.text : null;
  };
  const [code, setCode] = createSignal("");
  // The same sign-in can show twice at once (the chat's card under the setup dialog): each field has its own id.
  const fieldId = `sifi-${props.id}-${++flows}`;
  let field: HTMLInputElement | undefined;
  const send = () => {
    const c = code().trim();
    if (!c) return;
    // The field keeps nothing once the code is passed on.
    setCode("");
    if (field) field.value = "";
    void sendCode(c);
  };
  const wait = () => v()?.phase === "waiting" || v()?.phase === "checking";
  return (
    <Show when={v() || error()}>
      <div class="sif" data-signin={props.id} data-phase={v()?.phase ?? "error"} role="status" aria-live="polite">
        <Switch>
          <Match when={v()?.phase === "starting"}>
            <div class="sifh">
              <I n="spin" s="s" />
              <b>Starting {PROGRAM[props.id]}'s sign-in…</b>
              <span class="grow" />
              <button type="button" class="tbn pl" data-action="signin-cancel" title="Stop this sign-in; you can start it again" onClick={() => void cancelSignIn()}>
                Cancel
              </button>
            </div>
          </Match>
          <Match when={wait()}>
            <div class="sifh">
              <I n="spin" s="s" />
              <b>{props.id === "claude" ? "Approve Reelwright's Claude Code in your browser" : "Sign in to Codex in your browser"}</b>
            </div>
            <span class="muted">
              {props.id === "claude"
                ? "Your browser opened Claude's sign-in page. Approve it there; this updates by itself."
                : "Your browser opened OpenAI's sign-in page. Sign in with ChatGPT there; this updates by itself."}
            </span>
            <div class="sifa">
              <Show when={v()?.page}>
                <button type="button" class="tbn ol" data-action="signin-page" title="Opens the sign-in page in your browser again" onClick={() => void openSignInPage()}>
                  <I n="globe" s="s" />
                  Open the page again
                </button>
              </Show>
              <button type="button" class="tbn pl" data-action="signin-cancel" title="Stop this sign-in; you can start it again" onClick={() => void cancelSignIn()}>
                Cancel
              </button>
            </div>
            <Show when={v()?.can_paste}>
              <form
                class="sifc"
                onSubmit={(e) => {
                  e.preventDefault();
                  send();
                }}
              >
                <label for={fieldId}>The page shows a code? Paste it here:</label>
                <input
                  ref={field}
                  id={fieldId}
                  class="nfi"
                  type="password"
                  autocomplete="off"
                  spellcheck={false}
                  placeholder="Code from the page"
                  disabled={v()?.phase === "checking"}
                  onInput={(e) => setCode(e.currentTarget.value)}
                />
                <button type="submit" class="tbn ol" data-action="signin-code" title="Send the code you pasted to finish signing in" disabled={!code().trim() || v()?.phase === "checking"}>
                  {v()?.phase === "checking" ? "Checking…" : "Use code"}
                </button>
              </form>
              <Show when={(v()?.refused ?? 0) > 0 && v()?.phase === "waiting"}>
                <span class="sifm" data-refused>
                  Claude Code didn't take that code{v()?.said ? `: ${v()?.said}` : ". Copy the whole code from the page and paste it again."}
                </span>
              </Show>
            </Show>
            <Show when={error()}>
              <span class="sifm">{error()}</span>
            </Show>
          </Match>
          <Match when={v()?.phase === "signed_in"}>
            <div class="sifh ok">
              <I n="checkc" s="s" />
              <b>{NAME[props.id]} is signed in.</b>
            </div>
          </Match>
          <Match when={v() && endWords(v()!)}>
            <span class="sifm">{endWords(v()!)}</span>
          </Match>
          <Match when={error()}>
            <span class="sifm">{error()}</span>
          </Match>
        </Switch>
      </div>
    </Show>
  );
}

/**
 * The composer's sign-in line (0.8.3): when Auto uses Codex only because Claude Code needs a sign-in, it says so,
 * with Sign in to Claude, instead of switching silently. Auto picks Claude again the moment it is signed in. A line
 * of its own above the composer's buttons, so the model's name keeps its room in a narrow Director.
 */
export function SignInChip() {
  const shown = () => chat.model === "auto" && !chatProvider(film.path ?? "none") && (claudeNeedsSignIn() || signingIn("claude"));
  const words = () =>
    signingIn("claude") ? "Claude's sign-in is open in your browser." : autoProvider() === "codex" ? "Auto uses Codex until Claude is signed in." : "Claude Code needs a one-time sign-in.";
  return (
    <Show when={shown()}>
      <div class="sgnr" data-signin-row={signingIn("claude") ? "waiting" : "offer"}>
        <I n={signingIn("claude") ? "spin" : "user"} s="s" />
        <span class="grow">{words()}</span>
        <button
          type="button"
          class="sgnb"
          data-action="composer-signin"
          title={signingIn("claude") ? "Shows the sign-in: the page again, the code, or Cancel" : "Your browser opens to approve Reelwright's Claude Code"}
          onClick={() => {
            if (!signingIn("claude")) void signIn("claude");
            setOnboardingOpen(true);
          }}
        >
          {signingIn("claude") ? "Show" : "Sign in to Claude"}
        </button>
      </div>
    </Show>
  );
}

function Row(props: { id: "claude" | "codex"; lead?: boolean }) {
  const s = createMemo(() => aiState(props.id));
  const w = () => words(props.id, s().state, s().program?.version ?? null);
  const install = () => s().state === "missing";
  const canSignIn = () => s().state === "not_signed_in" || s().state === "expired";
  const open = async () => {
    try {
      await studio.openInstallPage(props.id);
    } catch (e) {
      const err = e as { title?: string; detail?: string };
      tell(`${err.title ?? "The browser could not be opened"}. ${err.detail ?? ""}`);
    }
  };
  return (
    <>
    <div class="aiw" classList={{ lead: !!props.lead, ok: s().state === "signed_in" }} data-ai={props.id} data-state={s().state}>
      <span class="aii">
        <I n={w().icon} s="s" />
      </span>
      <div class="aitx">
        <b>{w().head}</b>
        <Show when={w().body}>
          <span class="muted">{w().body}</span>
        </Show>
      </div>
      <Show when={install()}>
        <button type="button" class={props.lead ? "pbn" : "tbn ol"} data-action={`install-${props.id}`} title={props.id === "claude" ? "Open the page to get Claude Code in your browser" : "Open Codex's page in your browser"} onClick={() => void open()}>
          <I n="globe" s="s" />
          {props.id === "claude" ? "Get Claude Code" : "Codex page"}
        </button>
      </Show>
      <Show when={canSignIn() && !signingIn(props.id)}>
        <SignInButton id={props.id} class={props.lead ? "pbn" : "tbn ol"} />
      </Show>
    </div>
    <SignInFlow id={props.id} />
    </>
  );
}

/** Claude Code first, Codex as the alternative, with Check again. */
export function ClaudeCodePanel() {
  onMount(() => {
    if (!aiCheck.checked && !aiCheck.checking) void checkAi();
  });
  // Closing the window (this step, or Settings) stops a sign-in it shows, and says so on the status bar.
  onCleanup(() => {
    const v = closedWithWindow();
    if (v) tell(closedWords(v.provider));
  });
  return (
    <div class="aip">
      <Row id="claude" lead />
      <div class="aialt faint">The alternative: one subscription is enough, Claude or Codex.</div>
      <Row id="codex" />
      <div class="aift">
        <span class="faint">
          <Show when={aiCheck.error} fallback={<Show when={aiCheck.checked}>Checked at {ago(aiCheck.checked)} · Reelwright never sees your password; each program keeps its own sign-in.</Show>}>
            {aiCheck.error}
          </Show>
        </span>
        <span class="grow" />
        <button type="button" class="tbn ol" data-action="ai-check" disabled={aiCheck.checking} title="Look again for Claude Code and Codex on this computer, and whether each is signed in" onClick={() => void checkAi()}>
          <Show when={aiCheck.checking} fallback={<I n="refresh" s="s" />}>
            <I n="spin" s="s" />
          </Show>
          {aiCheck.checking ? "Checking…" : "Check again"}
        </button>
      </div>
    </div>
  );
}

/** The first-run step: shown once (ui.onboarded), and whenever something asks for it. */
export function OnboardingDialog() {
  const close = () => {
    setUi("onboarded", true);
    setOnboardingOpen(false);
  };
  const ready = () => aiState("claude").state === "signed_in" || aiState("codex").state === "signed_in";
  return (
    <Modal
      title="Set up Claude Code"
      sub="Claude writes your films"
      width={600}
      onClose={close}
      foot={
        <>
          <span class="faint">Settings &gt; Claude Code has this check any time.</span>
          <span class="grow" />
          <button type="button" class="pbn big" data-action="onboarding-done" title={ready() ? "Close this and go to the app" : "Close this for now: Settings has this check any time"} onClick={close}>
            {ready() ? "Start making films" : "Continue without it"}
          </button>
        </>
      }
    >
      <p class="aiintro">
        Reelwright writes each film's script with <b>Claude</b>, through the Claude Code program and your own Claude plan. Narration, pictures and the final video are made on this
        computer.
      </p>
      <ClaudeCodePanel />
    </Modal>
  );
}

/** Mounted with the other dialogs. */
export function OnboardingHost() {
  return (
    <Show when={onboardingOpen()}>
      <OnboardingDialog />
    </Show>
  );
}
