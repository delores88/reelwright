// The Socials view's commands (app/src-tauri/src/socials.rs over
// crates/rw-studio/src/socials.rs). Types mirror the Rust structs by hand.
// Accounts, Connect and Disconnect are the publishing commands (engine/slice4.ts).
import { invoke } from "@tauri-apps/api/core";
import { asError, finished } from "../bridge";
import type { HarnessState, HarnessTurn } from "./index";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

/** The platforms the Socials view sets up, in its order. */
export const SOCIALS = ["youtube", "linkedin", "instagram", "tiktok"] as const;
export type Social = (typeof SOCIALS)[number];

export type Who = "agent" | "you" | "app";
export interface Step {
  id: string;
  text: string;
  who: Who | null;
}
export interface Check {
  state: "todo" | "doing" | "done" | "skipped" | "blocked";
  note: string;
  at_ms: number;
}
/** One platform's guides, read from kb/socials at run time (rw_studio::socials::Guide). */
export interface Guide {
  platform: Social;
  kb: string | null;
  playbook: string | null;
  manual: string | null;
  explainer: string | null;
  steps: Step[];
  checks: Record<string, Check>;
  verified_at: string | null;
  stale: boolean;
}

export const socials = {
  guide: (platform: Social) => call<Guide>("socials_guide", { platform }),
  check: (platform: Social, step: string, state: Check["state"]) => call<string>("socials_check", { platform, step, state }),
};

/* ---------------------------------------------------------------- setup chats (rw_studio::socials::SetupChat) */

/** A setup chat: its own store and workspace (%LOCALAPPDATA%\Reelwright\Setup\<id>), listed only in Socials. */
export interface SetupChat {
  id: string;
  platform: Social | null;
  title: string;
  provider: "claude" | "codex";
  created_ms: number;
  archived: boolean;
  turns: number;
  last_ms: number;
}
/** Setup chats never run in Bypass (docs/SOCIAL-SETUP.md §7). */
export type SetupMode = "auto" | "manual";

export const setupChats = {
  list: () => call<SetupChat[]>("socials_chats"),
  create: (platform: Social | null, provider: "claude" | "codex") => call<SetupChat>("socials_chat_new", { platform, provider }),
  rename: (chat: string, name: string) => call<void>("socials_chat_rename", { chat, name }),
  archive: (chat: string, archived: boolean) => call<void>("socials_chat_archive", { chat, archived }),
  state: (chat: string) => call<HarnessState>("socials_chat_state", { chat }),
  send: (chat: string, requestId: string, provider: "claude" | "codex", text: string, mode: SetupMode, model: string | null, effort: string | null, attachments: string[]) =>
    call<HarnessTurn>("socials_chat_send", { chat, requestId, provider, text, mode, model, effort, attachments }),
  stop: (chat: string, requestId: string) => call<void>("socials_chat_stop", { chat, requestId }),
  answer: (chat: string, requestId: string, approvalId: string, allow: boolean) => call<void>("socials_chat_answer", { chat, requestId, approvalId, allow }),
};

/* ---------------------------------------------------------------- setup tools: cards, the masked dialog, stored items */

/** A "Your turn" card a setup chat raised (rw_studio::setup_tools::Handoff). */
export interface Handoff {
  id: string;
  chat: string;
  platform: Social | null;
  step: string | null;
  instructions: string;
  /** The chat waits for Done or Cancel. */
  wait: boolean;
  /** A confirmation Reelwright itself asks for (Connect, replacing a stored item): its button's word, in Done's place. */
  confirm: string | null;
}
/** A setup chat asked for a secret in the app's own masked dialog (rw_studio::setup_tools::SecretAsk). */
export interface SecretAsk {
  id: string;
  chat: string;
  platform: Social;
  kind: string;
  purpose: string;
}
/** An item stored in Windows Credential Manager during setup: its name and date, never its value. */
export interface Stored {
  platform: Social;
  kind: string;
  target: string;
  public_id: string | null;
  stored_ms: number;
  how: "clipboard" | "dialog";
}

export const setupTools = {
  answer: (id: string, done: boolean) => call<boolean>("socials_handoff_answer", { id, done }),
  /** The dialog's value goes straight to the waiting tool, which stores it; nothing comes back. */
  submitSecret: (id: string, value: string) => call<boolean>("socials_secret_submit", { id, value }),
  cancelSecret: (id: string) => call<boolean>("socials_secret_cancel", { id }),
  stored: () => call<Stored[]>("socials_stored"),
  deleteStored: (target: string) => call<void>("socials_stored_delete", { target }),
};
