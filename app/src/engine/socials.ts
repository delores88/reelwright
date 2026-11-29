// The Socials view's commands (app/src-tauri/src/socials.rs over
// crates/rw-studio/src/socials.rs). Types mirror the Rust structs by hand.
// Accounts, Connect and Disconnect are the publishing commands (engine/slice4.ts).
import { invoke } from "@tauri-apps/api/core";
import { asError } from "../bridge";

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
