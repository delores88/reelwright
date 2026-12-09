// Edit by transcript (0.7.0): app/src-tauri/src/transcript.rs over
// crates/rw-studio transcript.rs, and the timeline commands it edits
// (docs/TIMELINE.md sections 2, 3 and 6). Types mirror the contract by hand,
// and only the parts of the timeline this panel reads.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { asError, finished } from "../bridge";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

/** One recognised word: its text and its start and end in the source, in seconds. */
export interface TranscriptWord {
  w: string;
  s: number;
  e: number;
}
/** A suggested cut in source seconds, with the words (or the pause) it removes. */
export interface CutSuggestion {
  s: number;
  e: number;
  text: string;
}

/** A timeline item (docs/TIMELINE.md section 2); unknown keys are kept as they are. */
export interface TlItem {
  id: string;
  kind: "clip" | "title" | "image";
  at: number;
  source?: string;
  in?: number;
  out?: number;
  speed?: number;
  duration?: number;
  link?: string | null;
  [key: string]: unknown;
}
export interface TlTrack {
  id: string;
  kind: "video" | "audio";
  name: string;
  muted: boolean;
  locked: boolean;
  items: TlItem[];
}
export interface Timeline {
  version: 1;
  fps: number;
  width: number;
  height: number;
  sample_rate: number;
  tracks: TlTrack[];
  markers?: { at: number; name: string; color: string }[];
}
export interface TimelineAt {
  /** null when the film has no edit yet. */
  timeline: Timeline | null;
  /** SHA-256 of the file's bytes; "" when the film has no edit yet. */
  revision: string;
  /** Undo has an earlier edit to put back now, as the engine says. */
  can_undo: boolean;
}
export interface CutResult {
  timeline: Timeline;
  revision: string;
  /** As TimelineAt's, after the cut. */
  can_undo: boolean;
  /** The words to say when the edit before the cut couldn't be kept as a version (it is held, so Undo still goes back to it). */
  not_kept?: string | null;
  /** Seconds taken out of the timeline. */
  removed: number;
  /** Pieces the clip became. */
  pieces: number;
}

export const transcript = {
  /** `[{ w, s, e }]` for a clip's source (film-relative, assets/...). */
  words: (path: string, source: string) => call<TranscriptWord[]>("transcript_words", { path, source }),
  /** Filler words, or pauses longer than `threshold` seconds. */
  suggest: (path: string, source: string, kind: "filler" | "silence", threshold: number | null = null) =>
    call<CutSuggestion[]>("transcript_suggest", { path, source, kind, threshold }),
  /** Cut source ranges out of a clip (and the rest of its take, and its linked sound) and save the edit. */
  cut: (path: string, item: string, remove: [number, number][], base: string | null) => call<CutResult>("transcript_cut", { path, item, remove, base }),
  timeline: (path: string) => call<TimelineAt>("timeline_get", { path }),
  undo: (path: string) => call<TimelineAt>("timeline_undo", { path }),
};

/** The Studio saw someone else (the chat) write edit/timeline.json. */
export function onTimelineChanged(fn: (e: { path: string; revision: string }) => void): Promise<UnlistenFn> {
  return listen<{ path: string; revision: string }>("timeline-changed", (ev) => fn(ev.payload));
}
