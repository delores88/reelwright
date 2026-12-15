// 0.2's film choices (app/src-tauri/src/film02.rs over rw_studio::film02):
// the film's shape (rw film format), its captions (kept in film.json, passed to
// rw film make --captions) and post drafts per destination (rw film
// post-text). Types mirror the Rust and the engine's JSON by hand.
import { invoke } from "@tauri-apps/api/core";
import { asError, finished } from "../bridge";
import type { Platform } from "./slice4";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

export type AspectRatio = "16:9" | "9:16" | "1:1" | "4:5";
export type CaptionsChoice = "off" | "export" | "burn-in" | "both";
export interface FilmLook {
  aspect_ratio: AspectRatio;
  width: number;
  height: number;
  captions: CaptionsChoice;
  /** The subtitle files the last captioned make wrote (out\captions.srt, out\captions.vtt). */
  subtitles: { kind: "srt" | "vtt"; path: string; bytes: number }[];
  /** The film's values the user set by hand, by their names in film.json (0.9.0). */
  set_by_hand: FilmKey[];
  /** film.json has its own set_by_hand list; a chat write without one changes nothing in it. */
  hand_listed: boolean;
  /** The film's chat sets the look and sound of each clip the user adds (film.json `ai_sets_new_clips`). */
  ai_sets_new_clips: boolean;
  /** The film's review (0.9.2, film.json `approval`): approved, needs changes, or "" (not reviewed yet). */
  approval: Approval | "";
  /** What needs changing (film.json `approval_note`), with "changes"; "" otherwise. */
  approval_note: string;
  /** When that review was made (the time of its line in film.json's `approval_log`); 0 when the log doesn't say. */
  approval_ms: number;
}
/** A film's review: approved, or needs changes (with a note). */
export type Approval = "approved" | "changes";
/** film.json's own values the app shows and keeps (rw_studio::film02::FILM_KEYS). */
export type FilmKey = "aspect_ratio" | "ai_sets_new_clips" | "captions" | "approval";
export const FILM_KEYS: FilmKey[] = ["aspect_ratio", "ai_sets_new_clips", "captions", "approval"];

/** The four film shapes rw-core makes (crates/film-format.rs), named plainly. */
export const FORMATS: { ratio: AspectRatio; width: number; height: number; name: string }[] = [
  { ratio: "16:9", width: 1920, height: 1080, name: "Landscape 16:9 (YouTube)" },
  { ratio: "9:16", width: 1080, height: 1920, name: "Vertical 9:16 (Shorts, TikTok, Reels)" },
  { ratio: "1:1", width: 1080, height: 1080, name: "Square 1:1" },
  { ratio: "4:5", width: 1080, height: 1350, name: "Portrait 4:5 (Instagram, LinkedIn feed)" },
];
export const CAPTIONS: { id: CaptionsChoice; name: string }[] = [
  { id: "off", name: "Off" },
  { id: "export", name: "Subtitle files (SRT and VTT)" },
  { id: "burn-in", name: "Burned in" },
  { id: "both", name: "Both" },
];

/** The parts of a post `rw film post-text` drafts (rw_agents::film::post::Field). */
export type PostField = "title" | "description" | "hashtags" | "tags" | "chapters" | "captions";
/**
 * A destination's post limit as the engine checked the draft (0.2.1):
 * `destinations[platform].limits.post_text`. Facebook has no fixed limit:
 * max, remaining and over_by are null there.
 */
export interface PostLimit {
  max: number | null;
  /** How the platform counts: UTF-8 bytes, characters, UTF-16 units or X's weighted characters. */
  unit: string;
  used: number;
  remaining: number | null;
  over_by: number | null;
  /** True where the count is the engine's estimate (X's weighting). */
  estimated: boolean;
}
/** One destination's draft as the engine returns it: only the selected fields, plus post_text, credits and (0.2.1) its limits. */
export interface PostDraft {
  title?: string;
  description?: string;
  hashtags?: string[];
  tags?: string[];
  chapters?: { seconds: number; label: string }[];
  /** A verified film-relative subtitle file: VTT for Vimeo, SRT elsewhere. */
  captions?: { path: string; sha256: string };
  /** Description, chapter times, hashtags and music credits, assembled as the platform's post body. */
  post_text: string;
  credits: string[];
  limits?: { post_text?: PostLimit | null } | null;
}
export interface PostText {
  ok: true;
  destinations: Partial<Record<Platform, PostDraft>>;
  provider?: string;
  writer_request_id?: string;
  script_sha256: string;
  cut_revision: string | null;
  /** Per destination: overflows and chapter notes, in the engine's words. */
  warnings: Partial<Record<Platform, string[]>>;
}

export const film02 = {
  look: (path: string) => call<FilmLook>("film_look", { path }),
  setFormat: (path: string, aspectRatio: AspectRatio) => call<FilmLook>("film_format_set", { path, aspectRatio }),
  setCaptions: (path: string, captions: CaptionsChoice) => call<FilmLook>("film_captions_set", { path, captions }),
  /** Change film.json's own values (`captions`, `ai_sets_new_clips`) and its list of values set by hand. */
  setFilm: (path: string, changes: { captions?: CaptionsChoice; ai_sets_new_clips?: boolean; approval?: Approval | ""; approval_note?: string }, add: FilmKey[], drop: FilmKey[]) => call<FilmLook>("film_settings_set", { path, changes, add, drop }),
  /** The user's review (0.9.2): kept in film.json, listed as set by hand, added to its approval_log. */
  setApproval: (path: string, approval: Approval, note: string) => call<FilmLook>("film_approval_set", { path, approval, note }),
  postText: (path: string, destinations: Partial<Record<Platform, PostField[]>>) => call<PostText>("film_post_text", { path, destinations }),
};
