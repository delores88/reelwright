// A clip's Finish settings in a file the film's chat can read and change (0.9.0,
// rw_studio::finish_file; docs/SETTINGS.md, "Finish"): edit/finish/<the clip's path>.json. The
// Finish dock reads it when the clip plays and writes each change; `finish-changed` says the chat
// wrote it, with the values set by hand the app put back.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { asError } from "../bridge";
import type { KeptByHand } from "./timeline";

/** The settings file of a clip, as docs/SETTINGS.md names it. */
export const finishFileOf = (clip: string) => `edit/finish/${clip}.json`;

export interface FinishFileState {
  /** Every key filled in; null while the clip has no file (or it can't be read). */
  settings: Record<string, unknown> | null;
  /** The file's revision ("" with no file). */
  revision: string;
  /** The file is there but isn't settings: why. */
  unreadable: string | null;
  by_hand: Omit<KeptByHand, "path">;
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (reason) {
    throw asError(reason);
  }
}

export const finishFile = {
  get: (path: string, clip: string) => call<FinishFileState>("finish_settings_get", { path, clip }),
  /** `changes` by dotted path (`exposure`, `color.lift`, `mute`, `layers`); `add` and `drop` change the list set by hand. */
  set: (path: string, clip: string, changes: Record<string, unknown>, add: string[], drop: string[]) => call<FinishFileState>("finish_settings_set", { path, clip, changes, add, drop }),
  close: () => call<null>("finish_settings_close"),
  onChanged: (handler: (e: { path: string; clip: string; state: FinishFileState }) => void): Promise<UnlistenFn> =>
    listen<{ path: string; clip: string; state: FinishFileState }>("finish-changed", (m) => handler(m.payload)),
};
