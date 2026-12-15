// The interface's side of the engine. Two kinds of call live here:
//
// 1. Commands that exist in the app (app/src-tauri/src/studio.rs over
//    crates/rw-studio, and the bridge in ../bridge.ts). They are invoked.
// 2. Commands that do not exist yet. Each is a typed stub marked
//    TODO(engine) with the command it will call. In the app a stub answers
//    with its fallback and says so on the status bar; in the browser preview
//    (no Tauri) the preview's fixtures answer instead, so the screenshots can
//    show the full interface.
//
// Types mirror the Rust structs in crates/rw-studio by hand, like bridge.ts
// (tauri-specta is not wired in yet).
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { asError, type BridgeError, finished } from "../bridge";

/** True in the browser preview (development only; compiled out of the app). */
export const isPreview = (): boolean => import.meta.env.DEV && !!(window as { __RW_PREVIEW__?: boolean }).__RW_PREVIEW__;
export const inTauri = (): boolean => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window && !isPreview();

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

/* ---------------------------------------------------------------- Library */

export type FilmStatus = "writing" | "script" | "voiced" | "rendered" | "made";
/** A Library row as the user selected it: the native identity the scan returned, and its shown path. */
export interface Selected {
  selection_id: string;
  path: string;
}
export interface LibProject {
  id: string;
  /** The project folder's native identity, for Move's destination. */
  selection_id: string;
  name: string;
  color: string | null;
  archived: boolean;
  path: string;
}
/** A Short cut by hand (rw_studio::timeline::short::Plan): the shape, where the one crop window sits across and
 *  down the picture (0 left or top, 0.5 centre, 1 right or bottom), and the part of the edit in seconds (`to` null: its end). */
export interface ShortCut {
  aspect: "9:16" | "4:5" | "1:1";
  across: number;
  down: number;
  from: number;
  to: number | null;
}
/** What Make a Short knows of a film before it asks (rw_studio::timeline::short::Source): whether the film has an
 *  edit to cut by hand, and that edit's picture size and length in seconds (not the narration's length). */
export interface ShortSource {
  edit: boolean;
  width: number;
  height: number;
  seconds: number;
}
export interface LibFilm {
  id: string;
  /** The folder's native identity when the Library was scanned; Delete is bound to it. */
  selection_id: string;
  name: string;
  project: string | null;
  path: string;
  status: FilmStatus;
  seconds: number | null;
  scenes: number;
  edited_ms: number;
  /** Archived by the Library's Archive (the film's own flag). */
  archived?: boolean;
  /** Preview only: a review state the engine does not report yet (TODO(engine): rw-core state.json). */
  review?: string;
  needs_you?: boolean;
  linkedin_posts?: string[];
  instagram_posts?: string[];
  rendered_on?: string;
  /** Clips and pictures on the video tracks of the film's edit; null when the film has no edit (rw_studio::library::Film). */
  edit_clips?: number | null;
  /** Videos in the film's out folder: what Export video made. */
  exports?: number;
  /** Preview only: which sample poster drawing to use (TODO(engine): a real poster frame from rw-media). */
  poster?: number;
  /** The film's shape, from its film.json (0.9.2). */
  aspect_ratio?: string;
  /** The film's review (0.9.2, film.json `approval`): approved, needs changes, or none. */
  approval?: "approved" | "changes" | null;
  /** What needs changing, with "changes" (film.json `approval_note`). */
  approval_note?: string | null;
  /** When the film was reviewed (film.json `approval_log`): a preview made after it hasn't been reviewed. */
  approval_ms?: number | null;
  /** A Short made from another film: that film's selection_id (film.json `short.source_film_id`). */
  short_of?: string | null;
}
/** What Add existing folder copied (rw_studio::intake::Added): anything left out is named. */
export interface Added {
  path: string;
  files: number;
  bytes: number;
  skipped: { path: string; reason: "link" | "unreadable" | "too_deep" | "other" }[];
  skipped_total: number;
}
/** A film put back from the Recycle Bin that the Library couldn't return to its place yet. Nothing is replaced. */
export interface RestoreConflict {
  selection_id: string;
  name: string;
  original: string;
  restored: string;
  /** original_name_occupied: another folder has its old name. not_moved_back: the name is free, but the move failed. */
  reason: "original_name_occupied" | "not_moved_back";
}
/** What library_gather did at start (rw_studio::library_ops::gather): the films it moved into projects, and the ones
 *  that stayed where they were, with why. */
export interface Gathered {
  moved: { selection_id: string; name: string; from: string; to: string; project: string }[];
  kept: { name: string; path: string; why: string }[];
}
export interface Library {
  root: string;
  created: boolean;
  projects: LibProject[];
  films: LibFilm[];
  restore_conflicts: RestoreConflict[];
}
/** Delete, step one: the films as the Library found them now, and the token the confirmation sends back. */
export interface RecycleAsk {
  token: string;
  films: { name: string; path: string }[];
}
export interface Media {
  name: string;
  path: string;
  bytes: number;
  modified_ms: number;
}
export interface FilmDetails {
  path: string;
  cuts: Media[];
  exports: Media[];
  recordings: Media[];
  size: { renders: number; voice: number; recordings: number; other: number; total: number };
}

/* ---------------------------------------------------------------- Film */

export interface SceneView {
  id: string;
  template: string;
  name: string;
  narration: string[];
  on_screen: string[];
  start: number | null;
  end: number | null;
}
export interface FilmView {
  path: string;
  name: string;
  title: string | null;
  scenes: SceneView[];
  seconds: number | null;
}

/* ---------------------------------------------------------------- Jobs (rw_studio::make) */

/** `request_changed`: a card's Try again found its paused request changed at Make's locked admission; nothing ran (0.3.1). */
export type JobState = "running" | "done" | "awaiting_review" | "awaiting_user" | "needs_sign_in" | "provider_limit" | "request_changed" | "legacy_review" | "failed" | "cancelled";
/** A writer paused at its plan's usage limit (rw_studio::make::UsageLimit, 0.3.1): not an error, not a sign-in. */
export interface UsageLimit {
  provider: string;
  /** UTC RFC 3339, when the provider said when the plan resets. */
  resets_at: string | null;
  /** The provider's own clock or date, only when it gave no absolute time. */
  reset_hint: string | null;
  /** The paused writer request: Try again resumes it, the other provider takes it over. */
  request_id: string | null;
}
export interface SceneWork {
  id: string;
  voice: "waiting" | "voiced" | "reused";
  render: "waiting" | "rendering" | "rendered" | "skipped";
  frames_done: number;
  frames: number;
}
/** The four production steps the film engine can stop at, besides the script (rw_studio::make::ReviewStage). */
export type StageId = "storyboard" | "voice" | "music" | "cut";
export const STAGES: StageId[] = ["storyboard", "voice", "music", "cut"];
/** What the film engine presented for a step, exactly as it reported it (rw_studio::make::StageReview). */
export interface StageReview {
  stage: StageId;
  /** `awaiting_review` (the make stopped here) or `review_available` (it told you and carried on). */
  status: "awaiting_review" | "review_available";
  revision: string;
  content: Record<string, unknown>;
}
/** A step's review as `rw film review` reports it now (rw_studio::edit::Presented). */
export interface Presented {
  stage: StageId;
  revision: string;
  approved: boolean;
  content: Record<string, unknown>;
}
/** The review settings for the four production steps (rw_studio::make::ReviewPolicies). */
export type ReviewPolicies = Record<StageId, Review>;
export interface JobView {
  id: string;
  film: string;
  film_name: string;
  /** A make, or the sign-in card's Switch provider (the writer only). */
  kind: "make" | "switch";
  provider: "claude" | "codex";
  review: Review;
  /** The latest review the engine presented for each production step in this run. */
  stage_reviews?: Partial<Record<StageId, StageReview>>;
  state: JobState;
  /** While it runs, the step; when it stops for a review, the step it stopped at. */
  stage: "starting" | "script" | "preparing" | "voice" | "render" | "join" | "finished" | StageId;
  text: string;
  fraction: number;
  started_ms: number;
  updated_ms: number;
  finish_ms: number | null;
  finished_ms: number | null;
  seconds: number;
  scenes: SceneWork[];
  lines_total: number;
  lines_done: number;
  takes_voiced: number;
  takes_reused: number;
  rendered: string[];
  skipped: string[];
  device: string | null;
  tokens: number | null;
  output: string | null;
  duration: number | null;
  stage_seconds: Record<string, number>;
  error: BridgeError | null;
  caption_save_error?: BridgeError;
  legacy_draft_revision?: string;
  /** The writer's open question (rw-agents NeedsAnswer), while the job waits on it. */
  question: WriterQuestion | null;
  sign_in: string | null;
  /** `not_signed_in`, `expired` or `subscription_required`. */
  sign_in_reason?: string | null;
  /** The stopped writer request (a decimal string): Switch provider and Cancel act on it. */
  sign_in_request?: string | null;
  /** Set when the job paused at the plan's usage limit (state "provider_limit"). */
  limit?: UsageLimit | null;
  /** The writer's model and effort as chosen in the composer (none for Auto), and the files sent to it. */
  model?: string | null;
  effort?: string | null;
  attachments?: string[];
  log: string | null;
  /** The paused writer request this make resumed (a card's Try again), when it was one. */
  resume_request?: string | null;
  /** The completed writer handoff this make consumes. IDs stay strings all the way to the CLI. */
  continue_request?: string | null;
  /** Set by the host when the user retries saving this review. */
  retry_save?: boolean;
  /** The engine accepted the named retry. A job may finish before acceptance. */
  admitted?: boolean;
}
export interface WriterQuestion {
  question?: string;
  question_id?: string;
  options?: string[];
  allow_text?: boolean;
  scene_id?: string | null;
  provider?: string;
  source?: string;
}
/** The composer's choices for the writer (rw_studio::make::Writer). */
export interface Writer {
  model: string | null;
  effort: string | null;
  behavior: "ask" | "do";
  attach: string[];
  /** The composer's Writing time limit in seconds (0.3.1); none for the default 15 minutes or a resume. */
  script_timeout_seconds?: number | null;
}
export type Review = "stop" | "notify" | "skip";

/* ---------------------------------------------------------------- Script review (rw_studio::script) */

export interface Gate {
  /** `draft`: a pending v2 first draft (0.3), approved by its draft revision. */
  state: "none" | "review" | "approved" | "open" | "draft";
  policy: string | null;
  approved_once: boolean;
  brief_changed: boolean;
  script_done: boolean;
  provider: string | null;
  tokens: number | null;
}
export interface ReviewLine {
  id: string | null;
  text: string;
  words: number;
  seconds: number;
  estimated: boolean;
  was: string | null;
}
export interface ReviewScene {
  id: string;
  template: string;
  name: string;
  on_screen: string[];
  seconds: number;
  estimated: boolean;
  rendered: boolean;
  lines: ReviewLine[];
  /** A pending v2 draft's layers in plain words, back to front (rw_studio::draft). */
  layers?: string[];
  /** A pending v2 draft's timing in words: Narrated, Silent or Live sound. */
  timing?: string;
}
/** A pending v2 first draft (rw_studio::draft::Draft): there is no script.json until it is approved. */
export interface DraftInfo {
  /** The engine's draft_revision: approval sends it back as it is. */
  revision: string;
  /** The film's shape in words, e.g. "Landscape 16:9". */
  shape: string;
  style: string | null;
  brand: string | null;
}
export interface ScriptReview {
  /** The revision of the script these rows were built from: approval sends it back as it is. */
  reviewed_script_sha256?: string | null;
  path: string;
  title: string | null;
  gate: Gate;
  words: number;
  seconds: number;
  estimated: boolean;
  changes: number;
  baseline: "approval" | "draft";
  scenes: ReviewScene[];
  draft?: DraftInfo;
}

/* ---------------------------------------------------------------- Second opinion (rw_studio::opinion) */

/** One finding of a second opinion (rw_agents::opinion::Finding): the line it is about, how much it matters, the issue and, optionally, a replacement line. */
export interface OpinionFinding {
  line: { scene_id: string; sentence_id?: string };
  severity: "blocking" | "suggestion";
  issue: string;
  suggested_text?: string;
}
/** A saved second opinion (rw_studio::opinion::Report), for one script revision. */
export interface OpinionReport {
  revision: string;
  writer: string;
  provider: string;
  verdict: "ready" | "revise";
  findings: OpinionFinding[];
}
/** A second-opinion job in this window (the host's OpinionJob). */
export interface OpinionJob {
  id: string;
  provider: string;
  writer: string;
  revision: string;
  state: "running" | "done" | "stopped" | "needs_sign_in" | "failed";
  message: string | null;
  started_ms: number;
  finished_ms: number | null;
}
/** What script_second_opinion_read answers. */
export interface OpinionRead {
  job: OpinionJob | null;
  result: OpinionReport | null;
  /** The script changed since this review was made. */
  stale: boolean;
}

/* ---------------------------------------------------------------- Media (rw_studio::media) */

export interface MediaRef {
  path: string;
  bytes: number;
  modified_ms: number;
  /** Log footage recognised from its camera sidecar (0.6.0): Look converts it by default. */
  log?: LogProfile | null;
}
export type LogProfile = "slog3_cine" | "slog3";
/** A picture ffmpeg drew, as a data: link (0.8.0 scopes). */
export interface ScopePicture {
  png: string;
  width: number;
  height: number;
}
/** Where a 75% color bar lands on the vectorscope, 0 to 1 across and down its square. */
export interface ScopeTarget {
  name: "R" | "Yl" | "G" | "Cy" | "B" | "Mg";
  x: number;
  y: number;
}
/** How many of the frame's pixels sit at each level, 0 to 255, in red, green and blue. */
export interface ScopeLevels {
  red: number[];
  green: number[];
  blue: number[];
  /** BT.709 luma of the same pixels (0.9.0; absent from an older Reelwright's answer). */
  luma?: number[];
}
/**
 * The waveform, RGB parade and vectorscope of one frame with the Look applied
 * (rw_studio::effects::scopes): traces only, on black, at the size asked for in device pixels;
 * and its levels, which the dock draws as the histogram.
 */
export interface Scopes {
  at: number;
  waveform: ScopePicture;
  parade: ScopePicture;
  vectorscope: ScopePicture;
  histogram: ScopeLevels;
  targets: ScopeTarget[];
}
/** A scope's size in device pixels: the waveform and parade are width by height, the vectorscope `vector` square (height when not given). */
export interface ScopeSize {
  width: number;
  height: number;
  vector?: number;
}
/** The stems a film's edit timeline gives (rw_studio::effects::stems). */
export interface StemsPlan {
  stems: { name: string; tracks: string[] }[];
  seconds: number;
  sample_rate: number;
}
export interface FilmMedia {
  film: MediaRef | null;
  scenes: { id: string; video: MediaRef | null }[];
  poster: MediaRef | null;
}

/**
 * A URL the webview can load for a media file inside the Library: the app's
 * `rwmedia` protocol (app/src-tauri/src/main.rs), which serves only files
 * inside the Library folder, by byte range. The browser preview reads the
 * same file through the Vite dev server.
 */
/** One film-session turn as it ended (rw_studio::harness::Turn). */
export interface HarnessTurn {
  request_id: string;
  /** The film's chat it belongs to ("" is the film's first chat). */
  chat?: string;
  provider: string;
  text: string;
  reply: string;
  status: string;
  detail: string;
  started_ms: number;
  version: string | null;
  artifacts: string[];
  /** What the AI did, in order: each tool call, command and file written (0.9.2; older turns have none). */
  steps?: { tool: string; action: string }[];
  /** One plain line for what the message changed in the film's edit, when it did. */
  edit?: string | null;
}
/** Something that happened in the film outside its chats (rw_studio::harness::Note), e.g. "Timeline changed outside the chat: ...". */
export interface FilmNote {
  at_ms: number;
  text: string;
}
/** One of a film's chats, locked to one AI (rw_studio::harness::Chat). */
export interface FilmChat {
  id: string;
  provider: "claude" | "codex";
  title: string;
  turns: number;
  last_ms: number;
}
/** A film's session record: every turn, the one running now, and its chats (rw_studio::harness::State). */
export interface HarnessState {
  turns: HarnessTurn[];
  active: { request_id: string; chat: string; activity: string; reply: string } | null;
  chats: FilmChat[];
  /** What happened in the film outside its chats, oldest first (0.9.2). */
  notes?: FilmNote[];
}
/** A file the film session made (rw_core::creative_artifacts::Artifact). */
export interface HarnessArtifact {
  path: string;
  title: string;
  kind: string;
  bytes: number;
  modified_ms: number;
  pinned: boolean;
  final_artifact: boolean;
  changed: boolean;
  order: number | null;
}

export function mediaUrl(m: MediaRef): string {
  // Browser preview: ?mediaorigin= serves its clip from another origin, as rwmedia is to the app's page.
  if (!inTauri()) return m.path.startsWith("/") ? `${new URLSearchParams(location.search).get("mediaorigin") ?? ""}${m.path}` : `/@fs/${m.path.replace(/\\/g, "/")}?v=${m.modified_ms}`;
  return `${convertFileSrc(m.path, "rwmedia")}?v=${m.modified_ms}`;
}

export interface EnginePart {
  key: string;
  what: string;
  path: string | null;
  from: string | null;
}

/* ---------------------------------------------------------------- Providers */

export interface Effort {
  id: string;
  description: string | null;
}
export interface Model {
  id: string;
  label: string;
  description: string | null;
  efforts: Effort[];
  default_effort: string | null;
}
export interface Provider {
  id: "claude" | "codex";
  name: string;
  signed_in: boolean;
  source: string;
  models: Model[];
}

/** A provider's own program on this computer (onboarding.rs ai_programs): Claude Code, then Codex. */
export interface AiProgram {
  id: "claude" | "codex";
  name: string;
  found: boolean;
  version: string | null;
  install_page: string;
}

/**
 * A sign-in the app runs with the provider's own program (onboarding.rs ai_login_*, rw_agents::login, 0.8.3):
 * the program opens the browser; `url` is the page it printed; Claude Code also takes a code pasted from the page.
 */
export interface LoginView {
  provider: "claude" | "codex";
  phase: "starting" | "waiting" | "checking" | "signed_in" | "stopped" | "timed_out" | "cancelled";
  why: "no_page" | "code_refused" | "ended" | null;
  /** The program showed its sign-in page, so "Open the page again" works (the address stays with the program). */
  page: boolean;
  can_paste: boolean;
  /** Pasted codes the program turned down while it went on waiting, and its own words about the last. */
  refused: number;
  said: string | null;
  limit_seconds: number;
}

/** Help > Send a report (report.rs): the prepared report, exactly as it would be saved. */
export interface PreparedReport {
  token: string;
  content: string;
  bytes: number;
  limit: number;
  filename: string;
  schema: string;
  /** What was replaced before it was shown, in words, with how many. */
  replaced: [string, number][];
  page: string;
}
export interface SavedReport {
  path: string;
  name: string;
  page_opened: boolean;
}
/** What the window adds to a report (report.rs ClientPart). */
export interface ReportClient {
  notices: { at: number; text: string }[];
  providers: { id: string; signed_in: boolean; source: string; models: number }[];
  programs: { id: string; found: boolean; version: string | null }[];
  engine: { ready: boolean | null; missing: string[] } | null;
  view: string;
  mode: string;
  films: string[];
  projects: string[];
}

/* ---------------------------------------------------------------- slice 3 */

/** Where the Library is (rw_studio::location). */
export interface LibLocation {
  root: string;
  default_root: string;
  chosen: boolean;
  onedrive: boolean;
}

/** A file attached in the composer, by its path (rw_studio::attach). */
export interface Staged {
  path: string;
  name: string;
  bytes: number;
  supported: boolean;
  /** What the session gets when it is not simply the file (an SVG), or why it cannot be sent. */
  note?: string | null;
}

/** The storyboard (rw_studio::review::board). */
export interface BoardScene {
  id: string;
  name: string;
  template: string;
  narration: string[];
  on_screen: string[];
  seconds: number;
  estimated: boolean;
  start: number | null;
  render: MediaRef | null;
  poster: MediaRef | null;
  voice: MediaRef | null;
}
export interface Board {
  path: string;
  title: string | null;
  gate: Gate;
  seconds: number;
  estimated: boolean;
  rendered: number;
  voiced: number;
  scenes: BoardScene[];
}

/** The audio review (rw_studio::review::audio). */
export interface Take {
  seed: number;
  path: string;
  bytes: number;
  modified_ms: number;
  seconds: number | null;
  speech_seconds: number | null;
  picked: boolean;
  peaks: number[];
  level_db: number | null;
}
export interface AudioLine {
  id: string | null;
  scene: string;
  n: number;
  text: string;
  /** The written line's revision, sent back unchanged with a take choice. */
  written_sha256: string;
  words: number;
  wpm: number | null;
  start: number | null;
  end: number | null;
  takes: Take[];
}
/** A brand kit dictionary the film could use (rw_studio::review::DictOption). */
export interface DictOption {
  label: string;
  path: string;
  /** False until a pronunciation has been saved there. */
  exists: boolean;
  entries: number;
  in_use: boolean;
}
export interface AudioReview {
  path: string;
  title: string | null;
  voiced: boolean;
  lines: AudioLine[];
  wpm: number | null;
  target_wpm: number;
  dictionary: { written: string; spoken: string }[];
  dictionary_path: string;
  /** The dictionary the film itself uses, or none. Saving a pronunciation writes a brand kit file; a word applies only when the film uses that file. */
  dictionary_in_use: string | null;
  /** The brand kit dictionaries this film may use. */
  dictionary_options: DictOption[];
  film: MediaRef | null;
}
/** rw-pronounce rank's result (rw_studio::pronounce::Ranking). */
export interface Ranking {
  word: string;
  reference: string;
  reference_trimmed: string | null;
  candidates: { candidate: string; score: number; clip: string; duration_ratio: number; segmentation: string }[];
  run_dir: string;
  seconds: number;
}

/** Spellings from the film's own writer session (rw_studio::pronounce::Suggestions). */
export interface Suggestions {
  word: string;
  /** `cancelled`: the owner stopped it; no spellings, nothing changed. */
  status: "done" | "writer_unavailable" | "needs_sign_in" | "cancelled";
  candidates: string[];
  provider: string | null;
  model: string | null;
  effort: string | null;
  reason: string | null;
}

/** What a Director edit would change, as the film engine names it for a confirmation (rw-core confirmation_target). */
export interface EditTarget {
  command: string;
  /** Exact path within the film for an asset removal. */
  file?: string;
  scene_id?: string;
  sentence_id?: string;
  before_scene_id?: string | null;
  text?: string;
  seed?: number | null;
  template?: string;
  params?: Record<string, unknown>;
  /** The scene being added, restored or removed, bounded: its first lines and its on-screen parameters. */
  preview?: { narration: string[]; sentence_count: number; params?: Record<string, unknown>; params_truncated?: boolean };
  /** The take the user pinned for this line; new words mean it is no longer used. */
  pinned_take?: { seed: number | null };
}
/** One film edit a Director turn made, as the editor confirmed it (rw-agents Turn.edits). */
export type DirectorEditResult = { status: "applied" | "unchanged" } | { status: "refused"; message: string };
export interface DirectorEdit {
  call_id: string;
  command: string;
  /** Native asset receipts. An import can refresh the index for a file already present. */
  added?: boolean;
  removed?: boolean;
  index_updated?: boolean;
  receipt_saved?: boolean;
  message?: string;
  entry?: { command: string; actor: string; scene_id?: string; sentence_id?: string; history_action?: string };
  undone?: { command: string; scene_id?: string; sentence_id?: string };
  redone?: { command: string; scene_id?: string; sentence_id?: string };
  /** revise_pending_draft (0.3.1): the proposal's new draft_revision; Approve uses it. */
  draft_revision?: string;
}

/** A Director turn (rw_studio::director::Turn). */
export interface DirectorTurn {
  request_id: string;
  provider: string;
  status: "running" | "awaiting_user" | "stopping" | "done" | "stopped" | "failed" | "needs_sign_in" | "provider_limit" | "interrupted";
  /** Ask for changes on a pending first draft: the revision the review displayed (0.3.1). */
  reviewed_draft_revision?: string;
  /** provider_limit (0.3.1): when the plan resets (UTC), or the provider's own words for it. */
  resets_at?: string | null;
  reset_hint?: string | null;
  started_ms: number;
  text: string;
  reply: string | null;
  attachments: { id: string; name: string; path: string; media_type: string; bytes: number }[];
  options: { model: string | null; effort: string | null; behavior: string };
  model: string | null;
  effort: string | null;
  tokens: number | null;
  /** `source: "film_edit_confirmation"` is the Director asking before it changes the film (S10), with the change's `target`. */
  questions: { id: string; text: string; options: string[]; allow_text: boolean; scene_id: string | null; source: string; answer: string | null; target?: EditTarget | null; result?: DirectorEditResult }[];
  /** The turn ran with the window in Manual mode (its latest mode when the window switched while it ran). */
  manual?: boolean;
  sign_in_reason: string | null;
  error: string | null;
  /** Film edits made during the turn; they stay in the film's history even when the turn failed or was stopped. */
  edits?: DirectorEdit[];
}
export interface DirectorUsage {
  unit: string;
  providers: { provider: string; completed_turns: number; reported_tokens: number; turns_without_usage: number }[];
}

/** A dropped or pasted file: its bytes go to the app's inbox (attachment_stage); the preview answers by name. */
async function stageFile(file: File): Promise<Staged> {
  if (!inTauri()) return call<Staged>("attachment_stage", { name: file.name, bytes: file.size });
  const body = new Uint8Array(await file.arrayBuffer());
  try {
    return await invoke<Staged>("attachment_stage", body, { headers: { "x-rw-name": encodeURIComponent(file.name) } });
  } catch (reason) {
    throw asError(reason);
  }
}

export const studio = {
  libraryScan: () => call<Library>("library_scan"),
  filmDetails: (path: string) => call<FilmDetails>("library_film_details", { path }),
  /** A film is always made in a project (0.9.2): `project` (an existing one's id), else the project called
   *  `newProject` (made when there is none), else one named after the film. */
  newFilm: (project: string | null, name: string, brief: string | null = null, newProject: string | null = null) => call<LibFilm>("library_new_film", { project, newProject, name, brief }),
  /** At start, before the Library is read: films at the top of the Library, outside every project, each moved into one. */
  gather: () => call<Gathered>("library_gather"),
  newProject: (name: string, color: string | null) => call<LibProject>("library_new_project", { name, color }),
  /** The name a project shows (0.9.2); its folder and films stay. `selectionId` is the row's folder identity. */
  renameProject: (id: string, selectionId: string, name: string) => call<string>("library_rename_project", { id, selectionId, name }),
  /** An empty project to the Recycle Bin (0.9.2); one holding films or anything else is refused, saying what it holds. */
  recycleProject: (id: string, selectionId: string) => call<null>("library_recycle_project", { id, selectionId }),
  reveal: (path: string) => call<void>("library_reveal", { path }),
  /** Show one of a film's own files selected in Explorer: `relative` is from the film's folder ("out/timeline-1.mp4"). */
  revealFile: (path: string, relative: string) => call<void>("harness_reveal", { path, relative }),
  /** The Windows folder picker, then the chosen film copied into the Library. Null when cancelled. */
  addFolder: (project: string | null) => call<Added | null>("library_add_folder", { project }),
  posters: (paths: string[]) => call<[string, MediaRef | null][]>("library_posters", { paths }),
  filmOpen: (path: string) => call<FilmView>("film_open", { path }),
  filmMedia: (path: string) => call<FilmMedia>("film_media", { path }),
  brief: (path: string) => call<string>("film_brief", { path }),
  briefSet: (path: string, text: string) => call<void>("film_brief_set", { path, text }),
  /** `rw film make` (the writer first, with the composer's choices, when it cannot pass them on): returns at once; progress arrives as `film-job` events. */
  make: (path: string, provider: "claude" | "codex", review: Review, writer: Writer | null = null, reviews: ReviewPolicies | null = null, captions: "off" | "export" | "burn-in" | "both" | null = null, resume: string | null = null) =>
    call<JobView>("film_make", { path, provider, review, writer, reviews, captions, resume }),
  /** Consume the handoff from this finished writer. The new window preferences are for comparison. */
  continueWriter: (path: string, provider: "claude" | "codex", completed: string, review: Review, reviews: ReviewPolicies, retrySave?: true) =>
    call<JobView>("film_make", { path, provider, completed, review, reviews, retrySave }),
  /** The sign-in card's Switch provider: the stopped request moves to `provider`, as a job. */
  writerSwitch: (path: string, requestId: string, provider: "claude" | "codex") => call<JobView>("writer_switch", { path, requestId, provider }),
  /** The sign-in card's Cancel: close exactly that stopped request. */
  writerCancel: (path: string, requestId: string) => call<Record<string, unknown>>("writer_cancel", { path, requestId }),
  /** What the engine last presented for a step (`rw film review`). */
  stageReview: (path: string, stage: StageId) => call<Presented>("stage_review", { path, stage }),
  /** Approve a step with the revision the engine reported, unchanged. */
  stageApprove: (path: string, stage: StageId, revision: string) => call<"approved" | "already">("stage_approve", { path, stage, revision }),
  /** Scenes: add (one narration line, before a scene or at the end), move and remove, through rw edit. */
  sceneAdd: (path: string, before: string | null, line: string) => call<string>("scene_add", { path, before, line }),
  sceneMove: (path: string, scene: string, before: string | null) => call<void>("scene_move", { path, scene, before }),
  sceneRemove: (path: string, scene: string) => call<void>("scene_remove", { path, scene }),
  /** Use another stored take for a line (rw-core take_pick), with the line's revision as shown. */
  takePick: (path: string, scene: string, sentence: string, written: string, seed: number) => call<void>("take_pick", { path, scene, sentence, written, seed }),
  /** Answer the writer's open question (`rw-agents answer`). */
  answerWriter: (path: string, questionId: string, answer: string) => call<Record<string, unknown>>("question_answer", { path, questionId, answer }),
  /** What a writer resumed by an answer says after asking again: its next question, then its final record (or why it stopped). */
  onWriterAnswer: (handler: (e: { film: string; row?: Record<string, unknown>; error?: { kind?: string; title?: string; detail?: string; fix?: string } }) => void): Promise<UnlistenFn> =>
    listen<{ film: string; row?: Record<string, unknown>; error?: { kind?: string; title?: string; detail?: string; fix?: string } }>("writer-answer", (m) => handler(m.payload)),
  /** Stop a make: "already_finished" when it had ended first (it keeps its own result); a refused kill is an error. */
  stop: (id: string) => call<"stopped" | "already_finished">("film_stop", { id }),
  jobs: () => call<JobView[]>("jobs_list"),
  onJob: (handler: (job: JobView) => void): Promise<UnlistenFn> => listen<JobView>("film-job", (m) => handler(m.payload)),
  scriptReview: (path: string) => call<ScriptReview>("script_review", { path }),
  setLine: (path: string, sceneId: string, sentenceId: string, text: string) => call<ScriptReview>("script_set_line", { path, sceneId, sentenceId, text }),
  /** Approve the script the user saw: `reviewed` is the review's reviewed_script_sha256, kept as it came. */
  approve: (path: string, reviewed: string) => call<"approved" | "refreshed" | "already">("script_approve", { path, reviewed }),
  /** Approve a pending v2 first draft: `revision` is the review's draft.revision, kept as it came. */
  archiveLegacyDraft: (path: string, revision: string) => call<void>("script_archive_legacy", { path, revision }),
  approveDraft: (path: string, revision: string) => call<"approved" | "already">("script_approve_draft", { path, revision }),
  unapprove: (path: string) => call<boolean>("script_unapprove", { path }),
  /** Second opinion (off unless turned on): the other signed-in provider reads the script. Only enabled: true starts one. */
  opinionStart: (path: string, enabled: boolean) => call<OpinionJob>("script_second_opinion_start", { path, enabled }),
  /** The saved second opinion for `revision`, or for the current script (or the latest saved), and this window's job. */
  opinionRead: (path: string, revision: string | null = null) => call<OpinionRead>("script_second_opinion_read", { path, revision }),
  opinionStop: (path: string, id: string) => call<boolean>("script_second_opinion_stop", { path, id }),
  /** Apply a finding's suggested line: the ordinary edit of that line, recorded as suggested by the reviewer and applied by you. */
  opinionApply: (path: string, revision: string, findingIndex: number) => call<ScriptReview>("script_second_opinion_apply", { path, revision, findingIndex }),
  onOpinion: (handler: (e: { film: string; job: OpinionJob }) => void): Promise<UnlistenFn> =>
    listen<{ film: string; job: OpinionJob }>("second-opinion", (m) => handler(m.payload)),
  undo: (path: string, redo: boolean) => call<string | null>("film_undo", { path, redo }),
  undoState: (path: string) => call<{ undo: string | null; redo: string | null }>("film_undo_state", { path }),
  notes: (path: string) => call<Note[]>("film_notes", { path }),
  noteAdd: (path: string, t: number, text: string) => call<Note[]>("note_add", { path, t, text }),
  noteSet: (path: string, n: number, state: Note["state"]) => call<Note[]>("note_set", { path, n, state }),
  engineCheck: () => call<EnginePart[]>("engine_check"),
  providers: () => call<Provider[]>("providers_list"),
  /** Claude Code and Codex on this computer: found or not, and their versions (nothing signs in). */
  aiPrograms: () => call<AiProgram[]>("ai_programs"),
  /** Anthropic's Claude Code install page, or OpenAI's Codex page, in the browser. */
  openInstallPage: (id: "claude" | "codex") => call<void>("open_install_page", { id }),
  /** Sign in with the provider's own program, which opens the browser; one sign-in at a time. */
  loginStart: (id: "claude" | "codex") => call<LoginView>("ai_login_start", { id }),
  loginState: () => call<LoginView | null>("ai_login_state"),
  /** The code the user pasted from the sign-in page, to the program. */
  loginCode: (code: string) => call<LoginView>("ai_login_code", { code }),
  loginCancel: () => call<LoginView | null>("ai_login_cancel"),
  loginOpenPage: () => call<void>("ai_login_open_page"),
  /** Help > Send a report: gather and redact the report and show it; nothing is written or sent. */
  reportPrepare: (client: ReportClient) => call<PreparedReport>("report_prepare", { client }),
  /** Save the report that was shown (by its token) where the person chooses, then open the Marketplace report page. Null when cancelled. */
  reportSave: (token: string) => call<SavedReport | null>("report_save", { token }),
  reportOpenPage: () => call<void>("report_open_page"),
  reportShowFile: () => call<void>("report_show_file"),
  // Library location (Settings) and operations (rw_studio::library_ops)
  location: () => call<LibLocation>("library_location"),
  locationPick: (reset: boolean) => call<LibLocation | null>("library_location_pick", { reset }),
  /** Whether the film has an edit to cut a Short from by hand, and the edit's picture size and length. Only reads. */
  shortSource: (path: string) => call<ShortSource>("library_short_source", { path }),
  /** `cut` (0.9.2): a Short cut by hand, its shape, its one crop window and its part of the edit. */
  duplicate: (path: string, project: string | null, name: string, short: boolean, cut: ShortCut | null = null) => call<string | null>("library_duplicate", { path, project, name, short, cut }),
  /** Each film is the row the user selected: its selection_id from the scan and its shown path. */
  rename: (film: Selected, name: string) => call<string | null>("library_rename", { film, name }),
  /** The destination is the project row shown (selection_id and path), or null: each film into a project named after it. */
  move: (films: Selected[], project: Selected | null) => call<(string | null)[]>("library_move", { films, project }),
  archive: (films: Selected[], restore: boolean) => call<(string | null)[]>("library_archive", { films, restore }),
  /** Delete, step one, when the user asks: each selected row's selection_id and path, checked now. */
  prepareRecycle: (films: { selection_id: string; path: string }[]) => call<RecycleAsk>("library_prepare_recycle", { films }),
  /** Delete, step two, from the confirmation's affirmative button only. `open`: the film open here, by its
   *  selection_id, if it is one of them: the delete asks for it to be closed when it gets to it (onRecycleClosing). */
  recycleConfirmed: (token: string, open: string | null = null) => call<number>("library_recycle_confirmed", { token, open }),
  /** Keep it: forgets an unanswered confirmation, or stops a running delete before its next film (true then). */
  recycleCancel: (token: string) => call<boolean>("library_recycle_cancel", { token }),
  /** The film open here is closed, as the running delete asked: it moves it now (true while that delete runs). */
  recycleClosed: (token: string) => call<boolean>("library_recycle_closed", { token }),
  /** A running delete has got to the film open here and waits for it to be closed (0.8.2). */
  onRecycleClosing: (handler: (e: { token: string; path: string }) => void): Promise<UnlistenFn> =>
    listen<{ token: string; path: string }>("library-recycle-closing", (m) => handler(m.payload)),
  search: (query: string | null, view: string | null = null) => call<string[]>("library_search", { query, view }),
  recents: () => call<string[]>("library_recents"),
  // Review areas and pronunciation
  board: (path: string) => call<Board>("film_board", { path }),
  audio: (path: string) => call<AudioReview>("audio_review", { path }),
  /** Spellings from the film's writer session (one provider turn; only when asked). */
  suggest: (path: string, word: string) => call<Suggestions>("pronounce_suggest", { path, word }),
  /** Stop the film's running suggestion: true when one was running and was told to stop. */
  stopSuggestion: (path: string) => call<boolean>("pronounce_stop", { path }),
  /** Choose the brand kit dictionary the film uses (one of the options), or none. */
  selectDictionary: (path: string, dictionary: string | null) => call<void>("pronounce_select_dictionary", { path, dictionary }),
  clips: (path: string) => call<MediaRef[]>("pronounce_clips", { path }),
  clipPick: (path: string, word: string) => call<MediaRef | null>("pronounce_clip_pick", { path, word }),
  rank: (path: string, word: string, clip: string, candidates: string[]) => call<Ranking>("pronounce_rank", { path, word, clip, candidates }),
  pick: (path: string, written: string, spoken: string, reference: string | null, chosen: string | null) => call<number>("pronounce_pick", { path, written, spoken, reference, chosen }),
  // Composer attachments
  attachmentsPick: () => call<Staged[]>("attachments_pick"),
  attachmentStage: stageFile,
  /** A limited Director message's files, from the copies the engine kept in the film's folder, checked against their content IDs (0.3.1). */
  attachmentsRestage: (path: string, kept: KeptFile[]) => call<Staged[]>("attachments_restage", { path, kept }),
  // The film session (0.4 harness): the user's own Claude Code or Codex at full power in the film's folder.
  harnessSend: (path: string, requestId: string, chat: string, provider: "claude" | "codex", text: string, model: string | null, effort: string | null, behavior: string, attachments: string[], mode: "auto" | "manual" | "bypass") =>
    call<HarnessTurn>("harness_send", { path, requestId, chat, provider, text, mode, model, effort, behavior, attachments }),
  harnessState: (path: string) => call<HarnessState>("harness_state", { path }),
  harnessRename: (path: string, chat: string, name: string) => call<unknown>("harness_rename", { path, chat, name }),
  /** Delete a chat from a film for good (after the user confirms). */
  harnessDeleteChat: (path: string, chat: string) => call<number>("harness_delete_chat", { path, chat }),
  // Phone access (0.5.2): Claude chats run live with Claude Code's Remote Control, so they're in the Claude app.
  /** Returns Remote Control's link to the session when it printed one. */
  phoneStart: (path: string, chat: string, title: string) => call<string | null>("harness_phone_start", { path, chat, title }),
  phoneStop: (path: string, chat: string) => call<number>("harness_phone_stop", { path, chat }),
  phoneList: (path: string) => call<{ chat: string; since_ms: number; link?: string | null }[]>("harness_phone_list", { path }),
  phoneTrust: (path: string) => call<unknown>("harness_phone_trust", { path }),
  harnessStop: (path: string, requestId: string) => call<unknown>("harness_stop", { path, requestId }),
  harnessAnswer: (path: string, requestId: string, approvalId: string, allow: boolean) => call<unknown>("harness_answer", { path, requestId, approvalId, allow }),
  /** The user's answer to a question Claude Code showed in a live chat: a choice (from 0), or null to leave it. */
  harnessLiveAnswer: (path: string, requestId: string, question: string, choice: number | null) => call<unknown>("harness_live_answer", { path, requestId, question, choice }),
  /** Everything the session has made in the film's folder, newest first. */
  harnessArtifacts: (path: string) => call<HarnessArtifact[]>("harness_artifacts", { path }),
  /** A player link for one of the film's own files (an artifact), checked to be inside the film. */
  harnessMedia: (path: string, file: string) => call<MediaRef>("harness_media", { path, file }),
  /** A film file's integrated loudness (LUFS), or null without sound: Finish's loudness target played live (0.9.2). */
  harnessLoudness: (path: string, file: string) => call<number | null>("harness_loudness", { path, file }),
  // Manual tweaks to what a film's chat made (0.5.3): the sound's level over time, and a new version.
  clipLevels: (path: string, file: string) => call<number[]>("harness_levels", { path, file }),
  finishClip: (path: string, file: string, edits: Record<string, unknown>) => call<string>("harness_finish", { path, file, edits }),
  onFinishProgress: (handler: (pct: number) => void): Promise<UnlistenFn> => listen<{ pct: number }>("film-finish", (m) => handler(m.payload.pct)),
  // Pro post (0.8.0): scopes for the frame at the playhead, the graphics card, and stems from the edit.
  clipScopes: (path: string, file: string, at: number, edits: Record<string, unknown>, size?: ScopeSize) => call<Scopes>("harness_scopes", { path, file, at, edits, size }),
  harnessGpu: (path: string) => call<boolean>("harness_gpu", { path }),
  // The film's view file, edit/view.json (0.9.0, docs/SETTINGS.md "The film's view"): what the Scopes dock shows.
  filmViewGet: (path: string) => call<unknown>("film_view_get", { path }),
  filmViewSet: (path: string, view: Record<string, unknown>) => call<void>("film_view_set", { path, view }),
  onViewChanged: (handler: (e: { path: string; view: unknown }) => void): Promise<UnlistenFn> => listen<{ path: string; view: unknown }>("view-changed", (m) => handler(m.payload)),
  stemsPlan: (path: string) => call<StemsPlan | null>("film_stems_plan", { path }),
  exportStems: (path: string) => call<string[]>("film_stems", { path }),
  // Editable shots (0.5.4): the film's Blender scenes, their objects and keyframes, edits and renders.
  shotsList: (path: string) => call<ShotFile[]>("shots_list", { path }),
  shotInspect: (path: string, shot: string) => call<ShotInfo>("shot_inspect", { path, shot }),
  shotApply: (path: string, shot: string, edits: ShotEdit[]) => call<unknown>("shot_apply", { path, shot, edits }),
  shotUndo: (path: string, shot: string) => call<number>("shot_undo", { path, shot }),
  shotRender: (path: string, shot: string, quick: boolean) => call<string>("shot_render", { path, shot, quick }),
  /** A request to the shot's live Blender viewer (frame, boxes, path, move, edits, inspect, save). */
  shotLive: (path: string, shot: string, req: Record<string, unknown>) => call<Record<string, unknown>>("shot_live", { path, shot, req }),
  shotLiveClose: (path: string, shot: string) => call<unknown>("shot_live_close", { path, shot }),
  onShotProgress: (handler: (pct: number) => void): Promise<UnlistenFn> => listen<{ pct: number }>("shot-progress", (m) => handler(m.payload.pct)),
  harnessText: (path: string, file: string) => call<{ text: string; truncated: boolean }>("harness_text", { path, relative: file }),
  // The Director (rw_studio::director)
  directorHistory: (path: string) => call<DirectorTurn[]>("director_history", { path }),
  /** `mode` is the window's Auto or Manual: in Manual the Director asks before every change it makes to the film. */
  /** `draftRevision`: Ask for changes on a pending first draft sends the revision the review displays (0.3.1). */
  directorSend: (path: string, requestId: string, provider: "claude" | "codex", text: string, model: string | null, effort: string | null, behavior: string, attachments: string[], mode: "auto" | "manual" = "auto", draftRevision: string | null = null) =>
    call<DirectorTurn>("director_send", { path, requestId, provider, text, model, effort, behavior, attachments, mode, draftRevision }),
  directorStop: (path: string, requestId: string) => call<DirectorTurn>("director_stop", { path, requestId }),
  /** The window switched Auto or Manual while this turn runs: its next edits follow the new mode. */
  directorMode: (path: string, requestId: string, mode: "auto" | "manual") => call<DirectorTurn>("director_mode", { path, requestId, mode }),
  directorAnswer: (path: string, requestId: string, questionId: string, answer: string) => call<DirectorTurn>("director_answer", { path, requestId, questionId, answer }),
  directorUsage: (path: string) => call<DirectorUsage>("director_usage", { path }),
  onDirector: (handler: (e: { film: string; event: Record<string, unknown> }) => void): Promise<UnlistenFn> =>
    listen<{ film: string; event: Record<string, unknown> }>("director-event", (m) => handler(m.payload)),
};

/* ---------------------------------------------------------------- stubs */

export type StubNotice = { label: string; command: string };
let notify: (notice: StubNotice) => void = () => {};
/** The shell shows stub notices on the status bar. */
export function onStub(handler: (notice: StubNotice) => void) {
  notify = handler;
}

/**
 * A command that is not built yet. In the app: answer `fallback` and put
 * "Not built yet: <label>" on the status bar. In the browser preview: ask the
 * preview's fixtures (they answer the same command name).
 */
async function stub<T>(label: string, command: string, fallback: T, args?: Record<string, unknown>): Promise<T> {
  if (!inTauri()) {
    try {
      const answer = await invoke<T>(command, args);
      // The preview answers null for a command it has no fixture for.
      if (answer !== null && answer !== undefined) return answer;
    } catch {
      // No fixture: fall through to the app's behaviour.
    }
  }
  notify({ label, command });
  return fallback;
}

/**
 * A Director message exactly as it went to the provider (0.3.1). A usage-limit
 * card keeps it, so Try again (or the other provider) sends this message again,
 * never what the composer holds now.
 */
/** A file a Director message carried, as the engine kept it (rw-agents attachment receipt): its content ID, name, kept copy and size. */
export interface KeptFile {
  id: string;
  name: string;
  path: string;
  bytes: number;
}
export interface SentMessage {
  /** The text as sent, with the standing preferences on top. */
  text: string;
  /** A request the app prepared (AI sets each clip): the plain line the chat shows for it instead of its text. */
  shown?: string;
  /** The files as first sent, by path, and their chips. */
  attach: string[];
  /**
   * The engine's receipts for those files (the copies it took under the film's attachments folder).
   * Try again sends exactly these bytes and names, never what is at the picked paths now.
   */
  kept?: KeptFile[];
  files?: { icon: string; name: string; meta: string }[];
  /** Ask for changes on a first draft: the draft revision the message was about. */
  draft: string | null;
  provider: string;
  model: string | null;
  effort: string | null;
  behavior: string;
}
export interface ChatPart {
  kind: "user" | "reply" | "acts" | "question" | "cards" | "strip" | "ready" | "signin" | "limit" | "legacy_review" | "tool" | "tools";
  /** A film-session step (kind "tool"): running now, or done. */
  running?: boolean;
  /** A finished message's steps (kind "tools"): each tool and what it ran. */
  steps?: { tool: string; cmd: string }[];
  text?: string;
  meta?: string;
  files?: { icon: string; name: string; meta: string }[];
  /** Activity lines: done (a check), running (a spinner), or `off` (nothing happened, a dash). */
  acts?: { text: string; run?: boolean; open?: boolean; off?: boolean }[];
  progress?: { pct: number; text: string };
  actions?: { label: string; primary?: boolean; icon?: string; send?: string }[];
  who?: string;
  where?: string;
  options?: string[];
  foot?: string;
  /** Treatment cards to choose from (kind "cards"); `poster` picks the placeholder drawing. */
  cards?: { n: number; title: string; text: string; poster: number; on?: boolean }[];
  /** A storyboard strip (kind "strip"): one poster per scene. */
  posters?: number[];
  /** A question card: who asks (the writer of a film job, or the Director), its ids, and its answer once given. */
  origin?: "writer" | "director";
  qid?: string;
  /** The Director turn a part belongs to (its request id). */
  rid?: string;
  allowText?: boolean;
  answered?: string;
  /** A sign-in card (kind "signin"): which provider and why, and the stopped writer request it acts on. */
  provider?: string;
  reason?: string;
  request?: string;
  /** A usage-limit card (kind "limit"): when the plan resets, and the Director message to send again. */
  resetsAt?: string | null;
  resetHint?: string | null;
  retry?: SentMessage;
  /** A usage-limit card: how many film or draft changes the limited Director message had already made. */
  made?: number;
  legacyRevision?: string;
  /** A card for a production step's review (kind "ready"): which step. */
  stage?: StageId;
  /** A Director question that asks before changing the film: the change, and the tool call it came from ("undo", "remove_scene"). */
  confirm?: { target: EditTarget; call: string; reason: string; result?: DirectorEditResult };
  /** A question Claude Code shows in its terminal on this PC (a live film chat): "trust" for its
   *  folder-trust question, "other" for any other; its words as the terminal shows them; the folder. */
  live?: { kind: "trust" | "other"; screen: string; folder: string };
}
export interface Note {
  n: number;
  t: number;
  text: string;
  state: "fixed" | "open" | "act";
  made_ms?: number;
}

export const pending = {
  /** TODO(engine): rw-core cuts. `rw film make` makes one 1080p60 film (the Draft); a review cut and a 4K final come later. */
  render: (film: string, cut: "review" | "final") => stub<void>(`Render: ${cut === "review" ? "Review cut" : "Final render"}`, "film_render", undefined, { film, cut }),
  /** TODO(engine): rw-core `setting_set` — one setting command with who set it and whether it is pinned (ARCHITECTURE D17). */
  setSetting: (film: string, id: string, value: string, pinned: boolean) => stub<void>("Settings", "setting_set", undefined, { film, id, value, pinned }),
  /** TODO(native-player): loop, volume and player-only on the native player surface (ARCHITECTURE D2). */
  transport: (op: string) => stub<void>("The player", "player_transport", undefined, { op }),
  /** TODO(engine): rw-asr dictation (whisper.cpp) into the composer. */
  dictate: () => stub<string>("Dictation", "asr_dictate", ""),
};

export type { BridgeError };
export { asError };

/** An editable shot: a Blender scene in the film (0.5.4). */
export interface ShotFile {
  path: string;
  name: string;
  modified_ms: number;
  render: string | null;
  preview: string | null;
  versions: number;
}
export type ShotEase = "linear" | "hold" | "smooth" | "ease_in" | "ease_out" | "ease_in_out";
export interface ShotKey {
  frame: number;
  value: number[] | number;
  easing: ShotEase;
}
export interface ShotObject {
  name: string;
  type: string;
  hidden: boolean;
  text: string | null;
  color: string | null;
  opacity: number | null;
  props: { position: number[]; rotation: number[]; scale: number[] };
  keys: { position: ShotKey[]; rotation: ShotKey[]; scale: ShotKey[]; opacity?: ShotKey[] };
  /** Effect settings: a text layer's size, extrude, bevel and spacing; a camera's lens and depth of field; glow. */
  attrs?: Record<string, number | boolean>;
}
export interface ShotInfo {
  fps: number;
  start: number;
  end: number;
  width: number;
  height: number;
  engine: string;
  /** The shot's own settings (motion blur). */
  attrs?: Record<string, number | boolean>;
  objects: ShotObject[];
}
export interface ShotEdit {
  object: string;
  op: "set" | "key" | "unkey" | "still" | "easing" | "text" | "color" | "hide" | "attr";
  path?: string;
  prop?: "position" | "rotation" | "scale" | "opacity";
  frame?: number;
  value?: unknown;
}
