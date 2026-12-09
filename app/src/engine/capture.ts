// Recording from a camera and the screen (0.9.0): app/src-tauri/src/capture.rs over
// rw_studio::capture. The window records with MediaRecorder and sends each piece as raw bytes;
// the engine makes the MP4 as the pieces arrive. Types mirror the Rust structs by hand.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { asError } from "../bridge";
import { inTauri } from ".";
import type { TimelineDoc } from "./timeline";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (reason) {
    throw asError(reason);
  }
}

export type Source = "camera" | "screen";
export type Sound = "mic" | "system" | "both" | "none";
export type Corner = "tl" | "tr" | "bl" | "br";
export interface Begin {
  source: Source;
  /** MediaRecorder's type, as it reports it. */
  mime: string;
  width: number;
  height: number;
  fps: number;
  /** When the take started, for its file name: 2026-12-09-140512. */
  stamp: string;
  sound: Sound;
}
export interface Saved {
  source: Source;
  /** From the film folder: assets/recordings/camera-2026-12-09-140512.mp4. */
  file: string;
  seconds: number;
  width: number;
  height: number;
  fps: number;
  audio: boolean;
  bytes: number;
  sound: Sound;
  /** The live conversion couldn't finish, so the file was made again from the recorded pieces at Stop. */
  remade: boolean;
}
/** A take the app never finished: it closed or crashed while the take recorded (rw_studio::capture::CutOff). */
export interface CutOff {
  id: string;
  source: Source;
  /** When it started: 2026-12-09-140512. */
  stamp: string;
  /** How much was recorded. */
  bytes: number;
}
export interface Placed {
  clips: string[];
  tracks: string[];
  opened: TimelineDoc;
}
export interface Look {
  file: string;
  exists: boolean;
  bytes: number;
  seconds: number;
}
export type Access = "allowed" | "off_for_device" | "off_for_apps" | "off_for_desktop_apps";
export interface Switch {
  access: Access;
  said: string | null;
  fix: string | null;
}
export interface Privacy {
  camera: Switch;
  microphone: Switch;
}
/** edit/recorder.json (docs/SETTINGS.md, Recorder). */
export interface Settings {
  source: "camera" | "screen" | "screen_camera";
  camera: string | null;
  microphone: string | null;
  system_sound: boolean;
  screen: "screen" | "window";
  corner: Corner;
  record: "start" | "stop" | "cancel" | null;
  set_by_hand?: string[];
  state: string;
  cameras: string[];
  microphones: string[];
  last: string[];
  said: string;
}
export interface Change {
  key: string;
  value: unknown;
  why: string;
}
/** recorder-changed: the film's chat wrote edit/recorder.json; the user's values are already back in it. */
export interface SettingsChanged {
  path: string;
  settings: Settings;
  kept: Change[];
  released: Change[];
  record: "start" | "stop" | "cancel" | null;
}
/** recordings-changed: files changed in the film's recordings/ (mic clips' sidecars, by id) or assets/recordings (takes, by name). */
export interface RecordingsChanged {
  path: string;
  clips: string[];
  takes: string[];
}

export const capture = {
  begin: (path: string, begin: Begin) => call<string>("capture_begin", { path, begin }),
  /** One piece, in order, as raw bytes (the preview's mock gets them in its arguments). */
  piece: async (take: string, bytes: Uint8Array): Promise<void> => {
    if (!inTauri()) return call<void>("capture_piece", { take, bytes });
    try {
      await invoke<void>("capture_piece", bytes, { headers: { "x-rw-take": take } });
    } catch (reason) {
      throw asError(reason);
    }
  },
  end: (take: string) => call<Saved>("capture_end", { take }),
  cancel: (take: string) => call<void>("capture_cancel", { take }),
  place: (path: string, at: number, takes: Saved[], corner: Corner) => call<Placed>("capture_place", { path, at, takes, corner }),
  /** The takes in the film the app never finished, for the offer to recover them when it opens. */
  cutOff: (path: string) => call<CutOff[]>("capture_cut_off", { path }),
  /** Make a cut-off take into its video in assets/recordings, as Stop would have. */
  recover: (path: string, take: string) => call<Saved>("capture_recover", { path, take }),
  look: (path: string, file: string) => call<Look | null>("capture_look", { path, file }),
  privacy: () => call<Privacy>("capture_privacy"),
  openPrivacy: (device: "camera" | "microphone") => call<void>("capture_open_privacy", { device }),
  /** Read the film's settings, or write the app's values (`settings`) over them. */
  settings: (path: string, settings: Partial<Settings> | null = null) => call<Settings>("capture_settings", { path, settings }),
  watch: (path: string | null) => call<void>("capture_watch", { path }),
  onSettings: (handler: (e: SettingsChanged) => void): Promise<UnlistenFn> => listen<SettingsChanged>("recorder-changed", (m) => handler(m.payload)),
  onRecordings: (handler: (e: RecordingsChanged) => void): Promise<UnlistenFn> => listen<RecordingsChanged>("recordings-changed", (m) => handler(m.payload)),
};
