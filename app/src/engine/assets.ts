// The film's assets and the tool tray's preferences: app/src-tauri/src/assets.rs
// over crates/rw-studio assets.rs (`rw assets index|add|remove`, the 0.3
// contract in docs/CONTRACT-0.3.md, "Asset commands") and tray.rs (standing
// preferences per Library). Types mirror the contract's Index by hand.
import { invoke } from "@tauri-apps/api/core";
import { asError } from "../bridge";
import type { MediaRef } from "./index";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (reason) {
    throw asError(reason);
  }
}

export type AssetKind = "video" | "photo" | "audio" | "music" | "logo" | "document" | "font" | "lut" | "other";
export interface AssetWord {
  text: string;
  start_ms: number;
  end_ms: number;
}
/** One row of the film's asset index; unknown or inapplicable measurements are null. */
export interface Asset {
  /** Lowercase SHA-256 of the original bytes. */
  id: string;
  kind: AssetKind;
  /** Film-relative, forward slashes: assets/shop/arrival.mp4. */
  file: string;
  size: number;
  duration_ms: number | null;
  width: number | null;
  height: number | null;
  fps: number | null;
  has_audio: boolean | null;
  rotation: number | null;
  poster: string | null;
  transcript: { status: "ready" | "no_speech" | "not_applicable" | "unavailable"; language: string | null; words: AssetWord[] };
  warnings: string[];
  /** Added by the host: the poster in the film's cache, to show it. */
  poster_media?: MediaRef | null;
}
export interface AssetIndex {
  version: 1;
  assets: Asset[];
}

/** Standing preferences (rw_studio::tray::Preferences); null is "not set". */
export interface TrayPrefs {
  shape: "landscape" | "vertical" | "square" | "portrait" | null;
  captions: "off" | "files" | "burned" | "both" | null;
  brand: boolean | null;
  music: string | null;
  pace: "relaxed" | "steady" | "brisk" | null;
}

export const assets = {
  index: (path: string) => call<AssetIndex>("assets_index", { path }),
  /** Opens the Windows picker; null when it is cancelled. */
  addPicked: (path: string) => call<AssetIndex | null>("assets_add_pick", { path }),
  /** A dropped file, by its copy in the app's inbox (attachment_stage). */
  addStaged: (path: string, staged: string) => call<AssetIndex>("assets_add_staged", { path, staged }),
  remove: (path: string, file: string, expectedId: string) => call<AssetIndex>("assets_remove", { path, file, expectedId }),
  prefs: (preferences: TrayPrefs | null = null) => call<TrayPrefs>("tray_preferences", { preferences }),
};
