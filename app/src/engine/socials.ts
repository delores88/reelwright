// The Socials view's commands (app/src-tauri/src/socials.rs over
// crates/rw-studio/src/socials.rs). Types mirror the Rust structs by hand.
// Accounts, Connect and Disconnect are the publishing commands (engine/slice4.ts).
import { invoke } from "@tauri-apps/api/core";
import { asError } from "../bridge";
import type { HarnessState, HarnessTurn } from "./index";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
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
export type SetupMode = "auto" | "manual" | "bypass";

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
