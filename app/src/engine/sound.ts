// Music and the film's mix: app/src-tauri/src/sound.rs over crates/rw-studio
// sound.rs, which runs the film engine's `rw music search|get|import|list|
// remove|pixabay`, `rw film mix` and `rw film mix-preview`. Types mirror what
// those print (crates/rw-core music.rs, music/openverse.rs, mix.rs, join.rs,
// and the 0.2.1 contract in docs/inbox/codex-rw-021-*.md) by hand.
import { invoke } from "@tauri-apps/api/core";
import { asError, finished } from "../bridge";
import type { MediaRef } from "./index";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

/** One Openverse search result (CC BY or CC0 audio on Wikimedia Commons). */
export interface MusicCandidate {
  id: string;
  title: string;
  artist: string;
  source_url: string;
  preview_url: string;
  license: string;
  license_url: string;
  duration_ms: number | null;
}
export interface MusicSearch {
  ok: true;
  provider: "openverse";
  /** Openverse asks for this notice wherever its results are shown. */
  provider_notice: string;
  results: MusicCandidate[];
}
/** A track kept in the film (music/<sha256>.<ext>) with its credit. */
export interface MusicAsset {
  id: string;
  path: string;
  sha256: string;
  provider: "openverse" | "own" | "licensed" | "pixabay" | string;
  title: string;
  artist: string;
  source_url: string | null;
  license: string;
  license_url: string | null;
  content_id_note: string | null;
  /** The line that goes in the film's credits and its post text. */
  credit: string;
  /** Added by the host: the stored file, to play it. */
  media?: MediaRef | null;
}
/** What the import form says about a file. */
export interface MusicRights {
  provider: "own" | "licensed" | "pixabay";
  title: string;
  artist: string;
  source_url: string | null;
  license: string | null;
  license_url: string | null;
  content_id_note: string | null;
}

/** A gain change in track time (seconds after the trim); gains are linear (1 = as recorded). */
export interface MixKeyframe {
  seconds: number;
  gain: number;
}
/** What a track is in the mix. Every kind is a film audio asset; a missing kind is music. */
export type SoundKind = "music" | "effects" | "ambience" | "recording";
/** The narration bus: the film's voiced scenes. Gain is linear 0 to 4, pan -1 (left) to 1 (right). */
export interface MixBus {
  gain: number;
  mute: boolean;
  /** A muted solo stays silent. */
  solo: boolean;
  pan: number;
  keyframes: MixKeyframe[];
}
export interface MixTrack {
  asset_id: string;
  kind: SoundKind;
  gain: number;
  mute: boolean;
  solo: boolean;
  pan: number;
  start_seconds: number;
  trim_seconds: number;
  duration_seconds: number | null;
  keyframes: MixKeyframe[];
}
/** `music_mix` in the film's settings. Auto ducks everything else under the narration and levels the film to -14 LUFS (peaks under -1 dBTP); Manual uses the levels and envelopes alone. */
export interface MixSettings {
  mode: "auto" | "manual";
  narration: MixBus;
  tracks: MixTrack[];
}
export interface MixState {
  ok: true;
  settings: MixSettings;
  /** The credits of the tracks in the mix, once each. */
  credits: string[];
}
/** The mix as the film will play it, audio only, and the music review's revision for it. */
export interface MixPreview {
  ok: true;
  /** out/music-preview-<sha256>.m4a inside the film. */
  path: string;
  sha256: string;
  duration: number;
  revision: string;
  credits: string[];
  media: MediaRef | null;
}

/** `rw music remove`: `removed` is false (and `shared_file` absent) when the track was already gone; `shared_file` when another film keeps the file. */
export interface MusicRemoved {
  ok: true;
  asset_id: string;
  removed: boolean;
  shared_file?: boolean;
}
/** What the Pixabay session is asked for: a search to pick from, or one track page. */
export interface PixabayAsk {
  session: "claude" | "codex";
  track_url: string | null;
  query: string | null;
}
/** `rw music pixabay`'s one final reply: the imported track, or a cancellation (nothing imported). */
export type PixabayResult = { ok: true; asset: MusicAsset; cancelled?: undefined } | { ok: true; cancelled: true; asset?: undefined };

export const sound = {
  search: (query: string, limit = 10) => call<MusicSearch>("music_search", { query, limit }),
  get: (path: string, id: string) => call<{ ok: true; asset: MusicAsset; provider_notice: string }>("music_get", { path, id }),
  /** Opens the Windows picker for the file; null when it is cancelled. */
  importFile: (path: string, rights: MusicRights) => call<{ ok: true; asset: MusicAsset } | null>("music_import", { path, rights }),
  list: (path: string) => call<{ ok: true; assets: MusicAsset[] }>("music_list", { path }),
  mix: (path: string, settings: MixSettings | null = null) => call<MixState>("film_mix", { path, settings }),
  preview: (path: string) => call<MixPreview>("film_mix_preview", { path }),
  remove: (path: string, assetId: string) => call<MusicRemoved>("music_remove", { path, assetId }),
  /** Lasts as long as the user takes in the session's own window. */
  pixabay: (path: string, ask: PixabayAsk) => call<PixabayResult>("music_pixabay", { path, ask }),
  /** A Recorder clip into the film's sound, as the user's own audio with its credit. */
  importClip: (path: string, clipId: string, rights: MusicRights) => call<{ ok: true; asset: MusicAsset }>("music_import_clip", { path, clipId, rights }),
};
