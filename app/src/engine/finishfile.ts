// A clip's Finish settings in a file the film's chat can read and change (0.9.0,
// rw_studio::finish_file; docs/SETTINGS.md, "Finish"): edit/finish/<the clip's path>.json. The
// Finish dock reads it when the clip plays and writes each change; `finish-changed` says the chat
// wrote it, with the values set by hand the app put back.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { asError } from "../bridge";
import type { KeptByHand } from "./timeline";

/**
 * The settings file of a clip, as docs/SETTINGS.md names it. A name longer than 200 characters has
 * a shortened file name (rw_studio::finish_file::path_of, with a hash): its folder and start are shown.
 */
export const finishFileOf = (clip: string) => {
  const at = clip.lastIndexOf("/") + 1;
  const name = clip.slice(at);
  return name.length > 200 ? `edit/finish/${clip.slice(0, at)}${[...name].slice(0, 100).join("")}~….json` : `edit/finish/${clip}.json`;
};

export interface FinishFileState {
  /** Every key filled in; null while the clip has no file (or it can't be read). */
  settings: Record<string, unknown> | null;
  /** The file's revision ("" with no file). */
  revision: string;
  /** The file is there but isn't settings: why. */
  unreadable: string | null;
  by_hand: Omit<KeptByHand, "path">;
  /** The file couldn't be read (or was removed) when the change was saved, so it went on the last good values: why. */
  mended?: string | null;
  /** No file, but the app kept the last good settings it saw in one (the chat removed it): those, for "put it back?". */
  removed?: Record<string, unknown> | null;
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
  /**
   * `changes` by dotted path (`exposure`, `color.lift`, `mute`, `layers`); `add` and `drop` change the
   * list set by hand. `whole`: the changes are every value the docks have (for a file that can't be read).
   */
  set: (path: string, clip: string, changes: Record<string, unknown>, add: string[], drop: string[], whole = false) =>
    call<FinishFileState>("finish_settings_set", { path, clip, changes, add, drop, whole }),
  close: () => call<null>("finish_settings_close"),
  /** The chat removed the clip's file: the last good settings the app saw, written back as it. */
  putBack: (path: string, clip: string) => call<FinishFileState>("finish_settings_put_back", { path, clip }),
  /** The user leaves the clip's settings removed: not offered again. */
  letGo: (path: string, clip: string) => call<null>("finish_settings_let_go", { path, clip }),
  onChanged: (handler: (e: { path: string; clip: string; state: FinishFileState }) => void): Promise<UnlistenFn> =>
    listen<{ path: string; clip: string; state: FinishFileState }>("finish-changed", (m) => handler(m.payload)),
};
