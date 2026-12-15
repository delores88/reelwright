// The interface's side of the app's commands. These types mirror the Rust
// types in crates/rw-bridge by hand for now (tauri-specta, which
// docs/ARCHITECTURE.md names for generated bindings, is not wired in yet).
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { createSignal } from "solid-js";

export interface BridgeError {
  kind: string;
  title: string;
  detail: string;
  fix: string;
  exit_code?: number;
  /** What the program behind the error said, in its own words (ffmpeg's line, say): shown only behind a card's "Show details". */
  more?: string;
}

export interface GpuInfo {
  index: number;
  vendor: string;
  name: string;
  vram_total_mb: number;
  vram_used_mb: number;
  driver: string;
  utilization_pct: number | null;
  temperature_c: number | null;
}

export interface LocalGpu {
  name: string;
  vendor: string;
  vram_total_mb: number | null;
  vram_used_mb: number | null;
  driver: string | null;
}

export interface LocalMachine {
  hostname: string;
  gpus: LocalGpu[];
  disk_free_bytes: number | null;
  disk_total_bytes: number | null;
  disk_label: string;
}

export interface HelperProfile {
  id: string;
  name: string;
  target: string;
  lan_address: string;
  user: string;
  port: number;
  identity_file: string | null;
  host_key: { key_type: string; fingerprint: string; pinned_at: number };
  signed_in_at: number | null;
  os: { family: string; label: string; hostname: string; shell: string } | null;
  gpus: GpuInfo[];
  /** Saved only for an install its last check confirmed. `rollback_left`: a rollback copy of an earlier worker a program had
   *  open stays on the helper until the next Repair worker deletes it. */
  worker: { version: string; sha256: string; installed_at: number; rollback_left?: boolean } | null;
  blender_python: string | null;
  vram_reserve_mb: number;
  max_slots_per_gpu: number;
  added_at: number;
  /** This enrollment's own identity: removal is bound to the one the card shows. */
  enrollment?: string;
  /** Set while a removal is unfinished: the only action left is Remove again. */
  removing_since?: number | null;
  /** An install put its program in place and wasn't confirmed: a worker may be on the helper though none is recorded.
   *  Removing the helper with its worker still takes it off; a confirmed install clears it. */
  worker_unconfirmed?: number | null;
}

/** What removing a helper did (rw_bridge::RemovalReport). */
export interface RemovalReport {
  /** How the worker removal ended, when one ran. */
  worker: WorkerRemoval | null;
  retired_jobs: number;
}

/** How a worker removal that went through ended (rw_bridge::worker::Removed). Both can be set at once. */
export interface WorkerRemoval {
  /** A file that was in use stayed in Reelwright's folder on the helper. */
  leftover: boolean;
  /** Each folder on the helper (%LOCALAPPDATA%\Reelwright\kept-…, in the helper account's own local app data) holding
   *  files someone had left where the worker belongs, kept whole: this removal's and any an earlier one kept. */
  kept: string[];
  /** Entries in that folder whose names start worker.removing that the removal couldn't prove Reelwright put there (someone's
   *  backup, a link, a folder without the removal's mark): left exactly as they are. Absent when there are none. */
  left_alone?: string[];
}
/** What Remove worker did (the host's WorkerRemoved): the helper as saved now, and how the removal ended. */
export interface WorkerRemoved {
  helper: HelperProfile;
  worker: WorkerRemoval;
}

/** A results folder that recovery could not settle (rw_bridge::download::Unresolved). */
export interface Unresolved {
  pending: "unreadable_journal" | "restore_blocked" | "conflict" | "cleanup_pending" | "unreadable_index" | "inaccessible" | "earlier_kept" | "recovery_unavailable";
  folder: string | null;
  earlier: string | null;
}
/** What Keep earlier results did (the host's KeptReport). Nothing in it was deleted. */
export interface KeptReport {
  /** Where each earlier set is now. */
  now_at: string[];
  /** Sets that could not be moved yet because a file in them is open: kept, moved into view by the next recovery. */
  still_hidden: string[];
  /** Where the unreadable unfinished-copy note was set aside. */
  note_set_aside: string | null;
  /** The note stays: it could not be set aside, or it is how recovery finds a set still hidden there. Keep earlier results again once that set is in view. */
  note_stays: string | null;
  /** Hidden sets nothing will list again by itself: kept, never deleted. */
  unlisted: string[];
}
/** An earlier set the owner chose to keep that recovery moved into view (rw_bridge::download::Shown). */
export interface Shown {
  folder: string;
  /** The hidden folder it was in. */
  earlier: string;
  /** Where it is now. */
  now_at: string;
}
export interface Recovery {
  settled: number;
  unresolved: Unresolved[];
  /** Kept sets this recovery moved into view. */
  shown?: Shown[];
}

export interface HelperDraft {
  name: string;
  target: string;
  user?: string | null;
  port?: number | null;
  identity_file?: string | null;
  lan_address?: string | null;
  /** The owner asked for the entry in their SSH config to be read. */
  import_alias?: boolean;
  /** The owner explicitly allows a public address for this helper. */
  allow_public?: boolean;
}

export interface Preview {
  resolved: {
    name: string;
    target: string;
    lan_address: string;
    user: string;
    port: number;
    identity_file: string | null;
    identity_candidates: string[];
    from_alias: boolean;
    allow_public: boolean;
  };
  key_type: string;
  fingerprint: string;
}

export interface WorkerStatus {
  worker: string;
  hostname: string;
  disk_free_bytes: number;
  disk_total_bytes: number;
  gpus: GpuInfo[];
  gpu_query_ok: boolean;
  jobs: { job: string; started_at: number }[];
}

export interface LiveStatus {
  helper_id: string;
  reachable: boolean;
  gpus: GpuInfo[];
  worker: WorkerStatus | null;
  error: BridgeError | null;
  checked_at: number;
}

export interface Receipt {
  request_id: string;
  digest: string;
  state: "running" | "finished" | "interrupted";
  started_at: number;
  exit_code: number | null;
  cancelled: boolean;
  timed_out: boolean;
  elapsed_s: number;
  outputs: { name: string; size: number; sha256: string }[];
  gpu_index: number | null;
  gpu_process_seen: boolean | null;
}

export type JobEvent =
  | { event: "started"; request_id: string; pid: number; worker: string }
  | { event: "progress"; frame?: number; total?: number; fraction?: number; message?: string; elapsed_s: number }
  | { event: "log"; stream: string; line: string }
  | { event: "heartbeat"; elapsed_s: number }
  | { event: "finished"; receipt: Receipt; replayed: boolean }
  | { event: "error"; code: string };

export type CancelState = "not_requested" | "requested" | "confirmed" | "unknown";

/** A running job as the native side records it. */
export interface ActiveJob {
  helper_id: string;
  request_id: string;
  started_at: number;
  phase: "starting" | "running" | "fetching";
  frame: number;
  total: number;
  message: string;
  frame_seconds: number[];
  cancel: CancelState;
}

export interface RenderProgress {
  job: ActiveJob;
  log: string | null;
}

export interface RenderDone {
  helper_id: string;
  request_id: string;
  passed: {
    report: { request_id: string; gpu_index: number | null; receipt: Receipt; replayed: boolean };
    evidence: {
      device: string;
      device_names: string[];
      gpu_index: number | null;
      driver_confirmed: boolean | null;
      frames: number;
    };
    cleaned: boolean;
  } | null;
  /** Frames that passed every check. Show this, not `frames.length`. */
  frames_verified: number;
  frames: { name: string; data_url: string }[];
  thumbnails_skipped: number;
  folder: string | null;
  cancel: CancelState;
  error: BridgeError | null;
  /** The helper's own record of how the job ended, kept once Check result asked. */
  reconciled?: Receipt | null;
}

export interface RenderSnapshot {
  active: (ActiveJob & { revision?: number })[];
  finished: { helper_id: string; request_id: string; finished_at: number; result: RenderDone; revision?: number }[];
  revision?: number;
}

export interface Tested {
  helper: HelperProfile;
  sign_in: { os: NonNullable<HelperProfile["os"]>; latency_ms: number };
}

/** Whatever a command rejects with, as a card the screen can show. */
export function asError(reason: unknown): BridgeError {
  if (reason && typeof reason === "object" && "title" in reason && "fix" in reason) {
    return reason as BridgeError;
  }
  return {
    kind: "local",
    title: "Something went wrong in Reelwright",
    detail: "The app couldn't finish that.",
    fix: "Try again. If it keeps happening, restart Reelwright.",
  };
}

/**
 * The commands that save the user's work in a film: its edit, script, notes, scenes, settings, recordings, assets and
 * music. When one succeeds, the status bar's "Saved" shows the time (0.9.0; it showed when the app started, all session).
 */
const SAVES = new Set([
  "timeline_save", "timeline_undo", "timeline_new", "timeline_import", "transcript_cut",
  "script_set_line", "script_approve", "script_approve_draft", "script_unapprove", "script_second_opinion_apply",
  "note_add", "note_set", "scene_add", "scene_move", "scene_remove", "take_pick", "shot_apply", "shot_undo", "film_undo",
  "film_brief_set", "film_captions_set", "film_format_set", "stage_approve", "pronounce_pick",
  "record_trim", "record_label", "assets_add_pick", "assets_add_staged", "assets_remove",
  "music_import", "music_import_clip", "music_remove",
]);
const [savedAt, setSavedAt] = createSignal<number | null>(null);
/** When the app last saved the user's work this session; null before its first save. */
export { savedAt };
/** A command succeeded: when it saved the user's work, that is the time "Saved" shows. */
export function finished(command: string) {
  if (SAVES.has(command)) setSavedAt(Date.now());
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

export const bridge = {
  thisComputer: () => call<LocalMachine>("this_computer"),
  listHelpers: () => call<HelperProfile[]>("list_helpers"),
  preview: (draft: HelperDraft) => call<Preview>("helper_preview", { draft }),
  trust: (draft: HelperDraft, confirmedFingerprint: string) =>
    call<HelperProfile>("helper_trust", { draft, confirmedFingerprint }),
  test: (id: string) => call<Tested>("helper_test", { id }),
  detectGpu: (id: string) => call<HelperProfile>("helper_detect_gpu", { id }),
  /** Install or repair the worker, for the enrollment the card shows: if the id names another computer by now, nothing is installed. */
  installWorker: (id: string, enrollment: string) => call<HelperProfile>("helper_install_worker", { id, enrollment }),
  /** Remove only the worker, for the enrollment the card shows; files someone left where it belongs are kept on the helper and named. */
  removeWorker: (id: string, enrollment: string) => call<WorkerRemoved>("helper_remove_worker", { id, enrollment }),
  /** One call: remove the enrollment the card shows (and its worker when asked). */
  forget: (id: string, enrollment: string, removeWorker: boolean) => call<RemovalReport>("helper_forget", { id, enrollment, removeWorker }),
  /** What recovering results folders could not settle when the app started. */
  resultsRecovery: () => call<Recovery | null>("results_recovery"),
  /** Check again: settle what can be settled now. */
  resultsRecover: () => call<Recovery>("results_recover"),
  /** Open an unsettled results folder in Explorer (only inside the bridge's own data folder). */
  openResults: (folder: string) => call<void>("results_open", { folder }),
  /** Keep earlier results at a folder recovery reported, bound to that item's own earlier folder (rw_bridge keep_earlier_results): nothing is deleted. */
  keepEarlier: (folder: string, earlier: string | null) => call<KeptReport>("results_keep_earlier", { folder, earlier }),
  live: (id: string) => call<LiveStatus>("helper_live", { id }),
  /** The worker program this copy of Reelwright installs on helpers (rw_bridge::protocol): its version and protocol. */
  workerVersion: () => call<{ version: string; protocol: number }>("worker_version"),
  setBlender: (id: string, enrollment: string, path: string | null) => call<HelperProfile>("helper_set_blender", { id, enrollment, path }),
  reconcile: (id: string, requestId: string) => call<Receipt>("job_reconcile", { id, requestId }),
  testRenderStart: (id: string, enrollment: string) => call<string>("test_render_start", { id, enrollment }),
  testRenderCancel: (requestId: string) => call<void>("test_render_cancel", { requestId }),
  renderState: () => call<RenderSnapshot>("render_state"),
  renderDismiss: (helperId: string, requestId: string) => call<void>("render_dismiss", { helperId, requestId }),
  onRenderProgress: (handler: (payload: RenderProgress) => void): Promise<UnlistenFn> =>
    listen<RenderProgress>("render-progress", (message) => handler(message.payload)),
  onRenderDone: (handler: (payload: RenderDone) => void): Promise<UnlistenFn> =>
    listen<RenderDone>("render-done", (message) => handler(message.payload)),
  /** Find Blender on a helper, or install it there for its user (rw_bridge::blender_install). Returns the job's id at once. */
  installBlender: (id: string, enrollment: string) => call<string>("helper_install_blender", { id, enrollment }),
  installBlenderCancel: (requestId: string) => call<void>("blender_install_cancel", { requestId }),
  onBlenderProgress: (handler: (payload: BlenderProgress) => void): Promise<UnlistenFn> =>
    listen<BlenderProgress>("blender-progress", (message) => handler(message.payload)),
  onBlenderDone: (handler: (payload: BlenderDone) => void): Promise<UnlistenFn> =>
    listen<BlenderDone>("blender-done", (message) => handler(message.payload)),
};

/** The Blender version Reelwright installs on a helper that has none (rw_bridge::blender_install::VERSION). */
export const BLENDER_VERSION = "4.5.10";
export interface BlenderProgress {
  helper_id: string;
  request_id: string;
  step: number | null;
  total: number | null;
  message: string | null;
}
export interface BlenderDone {
  helper_id: string;
  request_id: string;
  /** "existing": a Blender that was already there; "installed": installed now. */
  found: "existing" | "installed" | null;
  blender: string | null;
  version: string | null;
  helper: HelperProfile | null;
  error: BridgeError | null;
}

export function gigabytes(megabytes: number): string {
  const value = megabytes / 1024;
  return `${value >= 10 ? Math.round(value) : value.toFixed(1)} GB`;
}

export function diskGigabytes(bytes: number): string {
  return `${Math.round(bytes / 1024 ** 3)} GB`;
}

const VENDORS: Record<string, string> = {
  nvidia: "NVIDIA",
  amd: "AMD",
  intel: "Intel",
  qualcomm: "Qualcomm",
  other: "Graphics",
};
export function vendorLabel(vendor: string): string {
  return VENDORS[vendor] ?? "Graphics";
}
