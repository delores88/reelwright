// The Claude Code step: a first-run dialog and the same panel in Settings >
// Claude Code (state/onboarding.ts). Claude Code leads; Codex is the
// alternative. Plain words, the app's own dialog and tokens, no red: a missing
// program or sign-in is a next step, not an error.
import { createMemo, onMount, Show } from "solid-js";
import { studio } from "../engine";
import { aiCheck, aiState, checkAi, onboardingOpen, setOnboardingOpen, type AiState } from "../state/onboarding";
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
        return { icon: "download", head: "Claude Code is not on this computer yet", body: "Install it from Anthropic's page (it needs a Claude Pro, Max, Team or Enterprise plan), sign in, then choose Check again." };
      case "not_signed_in":
        return { icon: "user", head: `Claude Code${v} is installed, but not signed in`, body: "Open a terminal, type claude and sign in with your Claude account when your browser opens, or sign in in the Claude app. Then choose Check again." };
      case "expired":
        return { icon: "user", head: `Your Claude Code${v} sign-in has expired`, body: "Open a terminal, type claude and sign in again (or sign in again in the Claude app). Then choose Check again." };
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
    default:
      return { icon: "user", head: `Codex${v} is installed, but not signed in`, body: "Not needed if you use Claude. To use it instead, open the Codex app and sign in with ChatGPT." };
  }
}

function Row(props: { id: "claude" | "codex"; lead?: boolean }) {
  const s = createMemo(() => aiState(props.id));
  const w = () => words(props.id, s().state, s().program?.version ?? null);
  const install = () => s().state === "missing";
  const open = async () => {
    try {
      await studio.openInstallPage(props.id);
    } catch (e) {
      const err = e as { title?: string; detail?: string };
      tell(`${err.title ?? "The browser could not be opened"}. ${err.detail ?? ""}`);
    }
  };
  return (
    <div class="aiw" classList={{ lead: !!props.lead, ok: s().state === "signed_in" }} data-ai={props.id} data-state={s().state}>
      <span class="aii">
        <I n={w().icon} s="s" />
      </span>
      <div class="aib">
        <b>{w().head}</b>
        <Show when={w().body}>
          <span class="muted">{w().body}</span>
        </Show>
      </div>
      <Show when={install()}>
        <button type="button" class={props.lead ? "pbn" : "tbn ol"} data-action={`install-${props.id}`} onClick={() => void open()}>
          <I n="globe" s="s" />
          {props.id === "claude" ? "Get Claude Code" : "Codex page"}
        </button>
      </Show>
    </div>
  );
}

/** Claude Code first, Codex as the alternative, with Check again. */
export function ClaudeCodePanel() {
  onMount(() => {
    if (!aiCheck.checked && !aiCheck.checking) void checkAi();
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
        <button type="button" class="tbn ol" data-action="ai-check" disabled={aiCheck.checking} onClick={() => void checkAi()}>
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
          <button type="button" class="pbn big" data-action="onboarding-done" onClick={close}>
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
