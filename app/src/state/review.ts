// The review areas (BRIEF item 4): Script, Storyboard, Voice, Music and Cut.
// One is open at a time, in place of the player. Script review reads and
// edits the script (script_review); the storyboard (film_board) and the voice
// review (audio_review) read the film's renders, narration and takes.
//
// The storyboard, voice, music and cut each have a gate: what the film engine
// presented for that step (its stage, revision and content), exactly as it
// reported it: from the make that stopped or told you (the job's
// stage_reviews), or, when no job in this session has it, from `rw film
// review`. Nothing here computes a revision; Approve sends the one shown.
// Approving and making the film are in shell/actions.ts; this file only reads.
import { createStore } from "solid-js/store";
import { studio, type AudioReview, type Board, type ScriptReview, type StageId } from "../engine";
import { film } from "./film";
import { lastJobFor } from "./jobs";

export type Area = "script" | "board" | "audio" | "music" | "cut";
/** The review area that shows each production step. */
export const AREA_OF: Record<StageId, Area> = { storyboard: "board", voice: "audio", music: "music", cut: "cut" };

/** A step's gate as shown: the engine's revision and content, and where they came from. */
export interface StageGate {
  stage: StageId;
  revision: string;
  content: Record<string, unknown>;
  /** `awaiting_review`: the make stopped here; `review_available`: it told you and went on; `presented`: read back with rw film review. */
  status: "awaiting_review" | "review_available" | "presented";
  approved: boolean;
}

interface ReviewState {
  open: boolean;
  area: Area;
  path: string | null;
  data: ScriptReview | null;
  board: Board | null;
  audio: AudioReview | null;
  error: string | null;
  /** The sentence id being edited in place. */
  editing: string | null;
  showChanges: boolean;
  busy: boolean;
  /** Each production step's gate for the open film, or why there is none. */
  gates: Partial<Record<StageId, StageGate | null>>;
  gateWhy: Partial<Record<StageId, string>>;
  /** A take or pronunciation was changed after the voice was presented: the gate waits for a new make. */
  staleVoice: boolean;
}
export const [review, setReview] = createStore<ReviewState>({
  open: false, area: "script", path: null, data: null, board: null, audio: null, error: null, editing: null, showChanges: true, busy: false,
  gates: {}, gateWhy: {}, staleVoice: false,
});

/**
 * The gate for a step: the latest job's own report for this film when it has
 * one, otherwise what `rw film review` reports now. `fresh` skips the job's
 * report (after a refused approval, the review is read again from the engine).
 */
export async function loadGate(stage: StageId, path: string | null = film.path, fresh = false) {
  if (!path) return;
  const job = lastJobFor(path);
  const reported = !fresh ? job?.stage_reviews?.[stage] : undefined;
  if (reported) {
    setReview("gates", stage, { stage, revision: reported.revision, content: reported.content, status: reported.status, approved: false });
    setReview("gateWhy", stage, undefined);
    return;
  }
  try {
    const p = await studio.stageReview(path, stage);
    if (path !== film.path) return;
    setReview("gates", stage, { stage, revision: p.revision, content: p.content, status: "presented", approved: p.approved });
    setReview("gateWhy", stage, undefined);
  } catch (e) {
    const err = e as { title?: string; detail?: string };
    if (path !== film.path) return;
    setReview("gates", stage, null);
    setReview("gateWhy", stage, err.title ? `${err.title}. ${err.detail ?? ""}` : "The film engine did not report this review.");
  }
}
export function forgetGates() {
  setReview({ gates: {}, gateWhy: {}, staleVoice: false });
}

export async function loadReview(path: string | null = film.path) {
  if (!path) return;
  try {
    const data = await studio.scriptReview(path);
    if (path === film.path || path === review.path) setReview({ data, path, error: null });
  } catch (e) {
    setReview({ error: (e as { detail?: string }).detail ?? "The script could not be read.", path });
  }
}

export async function openReview() {
  if (!film.path) return;
  setReview({ open: true, area: "script", editing: null });
  await loadReview(film.path);
}

export async function loadBoard(path: string | null = film.path) {
  if (!path) return;
  try {
    const board = await studio.board(path);
    if (path === film.path) setReview({ board, path, error: null });
  } catch (e) {
    setReview({ error: (e as { detail?: string }).detail ?? "The storyboard could not be read.", board: null });
  }
}
export async function openBoard() {
  if (!film.path) return;
  setReview({ open: true, area: "board", editing: null, error: null });
  await Promise.all([loadBoard(film.path), loadGate("storyboard")]);
}

export async function loadAudio(path: string | null = film.path) {
  if (!path) return;
  try {
    const audio = await studio.audio(path);
    if (path === film.path) setReview({ audio, path, error: null });
  } catch (e) {
    setReview({ error: (e as { detail?: string }).detail ?? "The narration could not be read.", audio: null });
  }
}
export async function openAudio() {
  if (!film.path) return;
  setReview({ open: true, area: "audio", editing: null, error: null });
  await Promise.all([loadAudio(film.path), loadGate("voice")]);
}
/** The music and cut reviews show only what the engine presented for them. */
export async function openStageArea(stage: "music" | "cut") {
  if (!film.path) return;
  setReview({ open: true, area: stage, editing: null, error: null });
  await loadGate(stage);
}
/** Open the area for a step (from a chat card or a menu). */
export function openStage(stage: StageId) {
  if (stage === "storyboard") return openBoard();
  if (stage === "voice") return openAudio();
  return openStageArea(stage);
}

export function closeReview() {
  setReview({ open: false, editing: null });
}

/** Spoken length: "0:42", or "9.7 s" when it is short. */
export function spoken(s: number): string {
  if (s < 60) return `${s.toFixed(1)} s`;
  return `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, "0")}`;
}
