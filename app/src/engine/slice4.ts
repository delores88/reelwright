// Slice 4's commands (app/src-tauri/src/slice4.rs over rw-studio's
// engine_setup, hardware, recorder and publish modules). Types mirror the Rust
// structs by hand, like the rest of engine/.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { asError, type BridgeError, finished } from "../bridge";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

/* ---------------------------------------------------------------- first launch (rw_studio::engine_setup) */

export interface Need {
  id: string;
  role: string;
  name: string;
  purpose: string;
  version: string;
  files: { name: string; bytes: number }[];
  bytes: number;
  /** What it takes once installed (the catalog's bound: copied files at their size, an archive expanded). */
  unpacked_bytes: number;
  /** Of `bytes`, already kept in the download cache. */
  cached_bytes: number;
  /** An older version of this part is installed (an earlier catalog generation); the download replaces it. */
  installed_version: string | null;
  source: string;
  host: string;
  license: string;
  present: boolean;
  found_at: string | null;
  found_by: string | null;
  /** FFmpeg found in the install folder, beside the app or on the PATH: its version ("9.0.2"). */
  found_version: string | null;
  /** FFmpeg only: a copy on this computer passed over for being older than 9.0 ("FFmpeg 7.1 on PATH"). */
  too_old: string | null;
}
export interface SetupStatus {
  ready: boolean;
  needs: Need[];
  missing_bytes: number;
  /** Free space the download and install need: what is still to download (kept in the cache) plus the installed copies. */
  space_needed: number;
  /** The generation installed now, when it is older than the catalog offered. */
  installed_generation: number | null;
  reinstall: string[];
  store: string | null;
  free_bytes: number | null;
  /** "catalog" when the component manager listed the catalog; "pinned" when it could not (the release inventory's facts are shown). */
  source: string;
  catalog: CatalogTrust;
}
/** Which catalog this copy reads and how it trusts it (rw_studio::engine_setup::Catalog). */
export interface CatalogTrust {
  /** "pinned": the component manager was built with this catalog's SHA-256 and accepts only those bytes (a release).
   *  "production" / "development": an Ed25519 signature verified it. */
  trust: "pinned" | "production" | "development" | "none";
  /** The key that verified the catalog, as the component manager reports it: "sha256:" and 64 hex digits. Null when pinned. */
  key_id: string | null;
  manifest: string | null;
  /** The signature file given to the component manager; null when there is none (a pinned release). */
  signature: string | null;
  manager: string | null;
  accepted: boolean;
  generation: number | null;
  sha256: string | null;
  minimum_app_version: string | null;
  problem: string | null;
}
export interface SetupProgress {
  component: string;
  /** The component manager's words: check_cache, download, verify, unpack, activate. */
  phase: string;
  received: number;
  total: number;
  mirror: number;
  /** The host the bytes come from now (a request's chosen source, or a response's host after redirects); none for the cache. */
  source_host?: string | null;
  source_kind?: "request" | "response" | null;
}

/* ---------------------------------------------------------------- hardware (rw_studio::hardware) */

export interface HardwareVerdict {
  code: string;
  voice_backend: "cpu" | "cuda_candidate";
  headline: string;
  narration: string;
  rendering: string;
  driver_update: string | null;
  graphics: { name: string; role: string; memory: string; driver: string | null }[];
  processor: string;
  memory: string;
  disk: string;
  quality: string;
}

/* ---------------------------------------------------------------- Recorder (rw_studio::recorder) */

export type ClipLabelId = "pronunciation" | "sound" | "note" | "audio";
export type LabelChoice = { label: "audio" } | { label: "sound" } | { label: "note"; position_ms: number } | { label: "pronunciation"; word: string };
export interface ClipView {
  id: string;
  path: string;
  original: string;
  device: string;
  created_ms: number;
  frames: number;
  seconds: number;
  trim_start_ms: number;
  trim_end_ms: number;
  kept_seconds: number;
  waveform: number[];
  label: ClipLabelId;
  word: string | null;
  position_ms: number | null;
  description: string;
  stalled_at_limit_seconds: number | null;
  bytes: number;
}
export type RecordEvent =
  | { event: "recording"; session: string; device: string; elapsed_ms: number; recorded_ms: number; limit_seconds: number; level: number; rms: number; waveform: number[] }
  | { event: "saved"; session: string; clip: ClipView }
  | { event: "cancelled"; session: string }
  | { event: "stalled"; session: string; recorded_ms: number; limit_seconds: number; clip: ClipView | null }
  | { event: "failed"; session: string; error: BridgeError };
export type RouteTo = "chat" | "note" | "pronunciation" | "sound_clip" | "sound_reference";
export interface Routed {
  handoff: { path: string; duration_ms: number; route: Record<string, unknown> };
  notes: { n: number; t: number; text: string; state: string }[] | null;
}

/* ---------------------------------------------------------------- publishing (rw_studio::publish) */

export type Platform = "youtube" | "linkedin" | "tiktok" | "instagram" | "facebook" | "x" | "vimeo";
export type Visibility = "private" | "unlisted" | "public" | "connections" | "followers" | "mutuals";
export interface PlatformRow {
  platform: Platform;
  name: string;
  /** The route this copy of Reelwright can really take (the host's publish_platforms). */
  route: "api" | "manual";
  registered: boolean;
  note: string;
  composer: string;
  /** Direct posting waits for the platform to approve Reelwright (YouTube in a public build): guided export until then. */
  awaiting?: boolean;
}
export interface AccountView {
  platform: Platform;
  id: string;
  display: string;
  kind: string;
  availability: string;
  health: string;
  expires_unix: number;
}
export interface YoutubeChoices {
  made_for_kids: boolean;
  contains_synthetic_media: boolean;
  notify_subscribers: boolean;
}
export interface PublishRequest {
  platform: Platform;
  account: string | null;
  video: string;
  title: string;
  caption: string;
  visibility: Visibility;
  youtube: YoutubeChoices | null;
}
export interface Card {
  review_id: string;
  platform: Platform;
  account: AccountView;
  video: string;
  bytes: number;
  sha256: string;
  title: string;
  caption: string;
  visibility: Visibility;
  youtube: YoutubeChoices | null;
  route: string;
  price_usd_micros: number | null;
}
export interface Outcome {
  intent_id: string;
  status: "published" | "processing" | "unknown" | "not_sent" | "not_posted";
  url: string | null;
  post_id: string | null;
  said: string;
}
/** An upload the publishing records still hold open (rw_studio::publish::Pending): also after a restart. */
export interface Pending {
  intent_id: string;
  platform: Platform;
  account: AccountView;
  /** As an Outcome says it: "unknown" (look and say) or "processing" (Check again). */
  status: Outcome["status"];
  /** rw-publish's own phase ("preparing", "resumable", "linkedin_processing", ...). */
  phase: string;
  approved_at: string | null;
  title: string | null;
  film: string | null;
  film_name: string | null;
  said: string;
}
export interface Exported {
  platform: Platform;
  folder: string;
  video_sha256: string;
  composer: string;
}

export const s4 = {
  setupStatus: () => call<SetupStatus>("engine_setup_status"),
  setupStart: () => call<SetupStatus>("engine_setup_start"),
  setupCancel: () => call<boolean>("engine_setup_cancel"),
  onSetup: (handler: (p: SetupProgress) => void): Promise<UnlistenFn> => listen<SetupProgress>("engine-setup", (m) => handler(m.payload)),

  hardware: () => call<HardwareVerdict>("hardware_check"),

  recordDevices: () => call<{ id: string; name: string; default: boolean }[]>("record_devices"),
  recordStart: (path: string, label: LabelChoice, device: string | null) => call<string>("record_start", { path, label, device }),
  recordControl: (session: string, command: "stop" | "cancel" | "extend") => call<void>("record_control", { session, command }),
  recordClips: (path: string) => call<ClipView[]>("record_clips", { path }),
  recordTrim: (path: string, id: string, startMs: number, endMs: number) => call<ClipView>("record_trim", { path, id, startMs, endMs }),
  recordLabel: (path: string, id: string, label: LabelChoice, description: string) => call<ClipView>("record_label", { path, id, label, description }),
  recordRoute: (path: string, id: string, to: RouteTo) => call<Routed>("record_route", { path, id, to }),
  onRecord: (handler: (e: RecordEvent) => void): Promise<UnlistenFn> => listen<RecordEvent>("record-event", (m) => handler(m.payload)),

  platforms: () => call<PlatformRow[]>("publish_platforms"),
  accounts: () => call<AccountView[]>("publish_accounts"),
  connect: (platform: Platform) => call<AccountView>("publish_connect", { platform }),
  connectCancel: () => call<void>("publish_connect_cancel"),
  disconnect: (platform: Platform, account: string) => call<void>("publish_disconnect", { platform, account }),
  review: (path: string, request: PublishRequest) => call<Card>("publish_review", { path, request }),
  publish: (reviewId: string, platform: Platform, account: string) => call<Outcome>("publish_click", { reviewId, platform, account }),
  recover: (intent: string, platform: Platform, account: string) => call<Outcome>("publish_recover", { intent, platform, account }),
  reconcile: (intent: string, platform: Platform, account: string, present: boolean) => call<Outcome>("publish_reconcile", { intent, platform, account, present }),
  /** Read the publishing records again for one upload whose end is not known. */
  status: (intent: string, platform: Platform, account: string) => call<Outcome>("publish_status", { intent, platform, account }),
  /** Uploads the publishing records still hold open, for every connected account. */
  pending: () => call<Pending[]>("publish_pending"),
  exportFor: (path: string, request: PublishRequest) => call<Exported>("publish_export", { path, request }),
  requirements: (path: string, request: PublishRequest) => call<Record<string, unknown>>("publish_requirements", { path, request }),
  open: (url: string) => call<void>("publish_open", { url }),
};

export const bytesText = (n: number): string =>
  n >= 1e9 ? `${(n / 1e9).toFixed(n >= 1e10 ? 0 : 2)} GB` : n >= 1e6 ? `${(n / 1e6).toFixed(n >= 1e8 ? 0 : 1)} MB` : n >= 1e3 ? `${Math.round(n / 1e3)} KB` : `${n} bytes`;
