// The Claude Code step (0.1.1): Claude is the default writer, so the first run
// checks that the Claude Code program is here, shows its version and whether
// it is signed in, and links to Anthropic's install page when it is missing.
// Codex is shown as the alternative. The same check is in Settings > Claude
// Code, and "Check again" runs it again (the programs and the sign-in).
//
// Programs: onboarding.rs ai_programs (found, version). Sign-in: the
// composer's own providers_list (rw-agents asks each program), so the step
// and the composer always agree.
//
// Sign in (0.8.3): "Sign in to Claude" runs Claude Code's own sign-in in the
// app (onboarding.rs ai_login_*), which opens the browser; the window asks how
// it stands every second, and however it ends (signed in, cancelled, closed
// with its window, out of time) reads the providers again, so Auto picks
// Claude the moment it is signed in. Codex signs in the same way. No terminal.
// A pasted code is passed on and not kept: not here, not in the field.
import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import { studio, type AiProgram, type LoginView, type Provider } from "../engine";
import { listsKept, loadProviders, providers } from "./chat";

/** The first-run step (a dialog) is open. */
export const [onboardingOpen, setOnboardingOpen] = createSignal(false);

interface CheckState {
  programs: AiProgram[];
  checking: boolean;
  /** When the last check finished (ms), or null before the first. */
  checked: number | null;
  error: string | null;
}
export const [aiCheck, setAiCheck] = createStore<CheckState>({ programs: [], checking: false, checked: null, error: null });

/** Check both programs and both sign-ins again. */
export async function checkAi() {
  if (aiCheck.checking) return;
  setAiCheck({ checking: true, error: null });
  try {
    const [programs] = await Promise.all([studio.aiPrograms(), loadProviders()]);
    setAiCheck({ programs, checked: Date.now() });
  } catch (e) {
    setAiCheck("error", (e as { title?: string }).title ?? "The check could not run.");
  } finally {
    setAiCheck("checking", false);
  }
}

export type AiState = "checking" | "missing" | "signed_in" | "not_signed_in" | "expired" | "subscription_required" | "unknown";

/** Where one provider stands, from its program and the composer's sign-in row. */
export function aiState(id: "claude" | "codex"): { state: AiState; program: AiProgram | null; row: Provider | null } {
  const program = aiCheck.programs.find((p) => p.id === id) ?? null;
  const row = providers().find((p) => p.id === id) ?? null;
  if (aiCheck.checking && !aiCheck.checked) return { state: "checking", program, row };
  if (program && !program.found) return { state: "missing", program, row };
  // A row kept from an earlier read (the last one could not read this provider) is not a sign-in seen now.
  const kept = listsKept(id);
  if (row?.signed_in && !kept) return { state: "signed_in", program, row };
  const source = kept ? "" : (row?.source ?? "");
  if (/expired/i.test(source)) return { state: "expired", program, row };
  if (/subscription/i.test(source)) return { state: "subscription_required", program, row };
  if (/sign-in required/i.test(source)) return { state: "not_signed_in", program, row };
  // The program is here but its catalog could not be read (or the check has not run).
  return { state: program?.found ? "unknown" : aiCheck.checked ? "missing" : "checking", program, row };
}

/* ---------------------------------------------------------------- Sign in */

/** The sign-in the app runs, as its program last stood, or null. */
export const [login, setLogin] = createSignal<LoginView | null>(null);
/** Who stopped the last sign-in: the user's Cancel, or the window that showed it closing. */
export const [endedBy, setEndedBy] = createSignal<"you" | "closed" | null>(null);
/** The last sign-in was started from the chat's sign-in card (so closing a dialog doesn't stop it). */
let fromChat = false;
/** A sign-in that could not start, or a code that could not be passed on, in plain words. */
export const [loginError, setLoginError] = createSignal<{ provider: "claude" | "codex"; text: string } | null>(null);

/** Still waiting: starting, at the browser page, or checking a pasted code. */
export const waiting = (v: LoginView | null | undefined): boolean => !!v && (v.phase === "starting" || v.phase === "waiting" || v.phase === "checking");
/** The sign-in for `id` is waiting. */
export const signingIn = (id: "claude" | "codex"): boolean => login()?.provider === id && waiting(login());

let ticker: ReturnType<typeof setInterval> | undefined;
let asking = false;

async function settle(v: LoginView | null) {
  setLogin(v);
  if (waiting(v)) return;
  if (ticker) clearInterval(ticker);
  ticker = undefined;
  // Ended, however it ended: the composer and this step read the sign-ins again, so Auto picks Claude at once
  // when it is signed in (even one approved in the browser just as it was cancelled).
  if (v) {
    await loadProviders();
    void checkAi();
  }
}

function follow() {
  if (ticker) return;
  ticker = setInterval(async () => {
    if (asking) return;
    asking = true;
    try {
      await settle(await studio.loginState());
    } catch {
      // asked again on the next tick
    } finally {
      asking = false;
    }
  }, 1000);
}

const plainError = (e: unknown, fallback: string) => {
  const err = e as { title?: string; fix?: string };
  return `${err.title ?? fallback}. ${err.fix ?? ""}`.trim();
};

/** Start Claude Code's (or Codex's) own sign-in: its program opens the browser. */
export async function signIn(id: "claude" | "codex", inChat = false) {
  // One sign-in at a time: a second Sign in shows the one that is open (the app runs only one program, too).
  if (signingIn(id)) return;
  setLoginError(null);
  setEndedBy(null);
  fromChat = inChat;
  try {
    const v = await studio.loginStart(id);
    if (waiting(v)) {
      setLogin(v);
      follow();
    } else await settle(v);
  } catch (e) {
    setLoginError({ provider: id, text: plainError(e, "The sign-in could not start") });
  }
}

/** Stop the sign-in; the browser page stays open. */
export async function cancelSignIn(by: "you" | "closed" = "you") {
  if (!waiting(login())) return;
  setEndedBy(by);
  try {
    await settle(await studio.loginCancel());
  } catch {
    // the next tick shows how it stands
  }
}

/** The window showing the sign-in closed: a sign-in started there stops with it (one from the chat's card goes on). */
export function closedWithWindow(): LoginView | null {
  const v = login();
  if (!waiting(v) || fromChat) return null;
  void cancelSignIn("closed");
  return v;
}

/** The code the user pasted from the page, to the program. */
export async function sendCode(code: string) {
  const id = login()?.provider ?? "claude";
  setLoginError(null);
  try {
    setLogin(await studio.loginCode(code));
    follow();
  } catch (e) {
    setLoginError({ provider: id, text: plainError(e, "The code could not be passed on") });
  }
}

/** The program's sign-in page, in the browser again. */
export async function openSignInPage() {
  const id = login()?.provider ?? "claude";
  try {
    await studio.loginOpenPage();
  } catch (e) {
    setLoginError({ provider: id, text: plainError(e, "The page could not be opened") });
  }
}

/** Claude Code is installed and needs a sign-in (none yet, or it expired), so Auto can't use it. */
export function claudeNeedsSignIn(): boolean {
  const row = providers().find((p) => p.id === "claude");
  return !!row && !row.signed_in && /sign-in (required|expired)/i.test(row.source);
}
