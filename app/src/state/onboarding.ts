// The Claude Code step (0.1.1): Claude is the default writer, so the first run
// checks that the Claude Code program is here, shows its version and whether
// it is signed in, and links to Anthropic's install page when it is missing.
// Codex is shown as the alternative. The same check is in Settings > Claude
// Code, and "Check again" runs it again (the programs and the sign-in).
//
// Programs: onboarding.rs ai_programs (found, version). Sign-in: the
// composer's own providers_list (rw-agents asks each program), so the step
// and the composer always agree.
import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import { studio, type AiProgram, type Provider } from "../engine";
import { loadProviders, providers } from "./chat";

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
  if (row?.signed_in) return { state: "signed_in", program, row };
  const source = row?.source ?? "";
  if (/expired/i.test(source)) return { state: "expired", program, row };
  if (/subscription/i.test(source)) return { state: "subscription_required", program, row };
  if (/sign-in required/i.test(source)) return { state: "not_signed_in", program, row };
  // The program is here but its catalog could not be read (or the check has not run).
  return { state: program?.found ? "unknown" : aiCheck.checked ? "missing" : "checking", program, row };
}
