// The edit timeline (0.7.0): a film's multi-track edit in edit/timeline.json, edited by the film's
// chat (plain JSON) and by the Studio through these commands. The types follow docs/TIMELINE.md
// section 2 by hand; the commands are section 3's. Times are seconds; sources are film-relative.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { asError, finished } from "../bridge";
import type { Format } from "../state/finish";
import type { MediaRef } from "./index";

export interface TlTransition {
  type: "dissolve";
  duration: number;
}
export interface TlClip {
  id: string;
  kind: "clip";
  source: string;
  in: number;
  out: number;
  at: number;
  speed: number;
  volume_db: number;
  muted: boolean;
  /** The id of its audio or video partner, or null. */
  link: string | null;
  transition_in: TlTransition | null;
  /** Finish's names (exposure, contrast, ...) plus whatever 0.8.0 adds; unknown keys are kept. */
  effects: Record<string, unknown>;
  /** A video clip's box in the edit's pixels, as a picture's (0.9.0: a camera over the screen); none fills the frame. */
  x?: number;
  y?: number;
  w?: number;
  h?: number;
}
export interface TlTitle {
  id: string;
  kind: "title";
  text: string;
  sub: string;
  style: "lower" | "title" | "text";
  pos: string;
  at: number;
  duration: number;
  anim: "none" | "fade" | "slide";
}
export interface TlImage {
  id: string;
  kind: "image";
  source: string;
  at: number;
  duration: number;
  x: number;
  y: number;
  w: number;
  h: number;
  opacity: number;
}
export type TlItem = TlClip | TlTitle | TlImage;
export interface TlTrack {
  id: string;
  kind: "video" | "audio";
  name: string;
  muted: boolean;
  locked: boolean;
  items: TlItem[];
}
export interface TlMarker {
  at: number;
  name: string;
  color: string;
}
export interface Timeline {
  version: 1;
  fps: number;
  width: number;
  height: number;
  sample_rate: number;
  tracks: TlTrack[];
  markers: TlMarker[];
}
/** The file's revision as the engine reports it; opaque, compared as is. */
export type Revision = string | number;
export interface TimelineDoc {
  timeline: Timeline | null;
  revision: Revision;
  /** Undo has an earlier edit to put back now, as the engine says (a kept version it can read). */
  can_undo: boolean;
  /**
   * The dock's words when the edit before this change (the chat's, or the save that made this one) should have been kept
   * as an earlier version and couldn't be: the engine holds it, so Undo still goes back to it (0.8.2).
   */
  not_kept?: string | null;
}
/** Undo's answer: the edit it put back, and the edit it took back, which Redo saves again (0.8.2). */
export interface UndoneDoc extends TimelineDoc {
  /** The edit as the file held it just before this Undo; null when that wasn't an edit (a torn write). */
  took_back: Timeline | null;
  /** That file's revision. One the dock never had is a change (the chat's) Undo took back before the dock showed it. */
  took_back_revision: Revision;
}
/** An audio clip in the preview's stems, as the preview was made (rw_studio::timeline::render::StemClip). */
export interface StemClip {
  id: string;
  track: string;
  /** Its stem, an index into PreviewSound.stems. */
  lane: number;
  /** Where it starts and how long it plays (seconds), and the dissolves' fades at its ends. */
  at: number;
  len: number;
  xfade_in: number;
  xfade_out: number;
  /** The timeline volume already in its stem (dB). */
  volume_db: number;
  in_mix: boolean;
  /** Its stem is its sound as rendered, after its level, fades and loudness target (a clip in the mix with a loudness target); else before them. Absent in a preview without such clips made by an earlier build. */
  leveled?: boolean;
  effects: Record<string, unknown>;
  /** Its stem's integrated loudness (LUFS), or null for silence. */
  lufs: number | null;
}
/** The edit preview's stems: each audio clip's sound before its level, by track (0.9.2). */
export interface PreviewSound {
  sample_rate: number;
  stems: { track: string; media: MediaRef }[];
  clips: StemClip[];
}

/** The watcher's report that someone else (the chat) changed the edit. */
export interface Changed {
  path: string;
  revision: Revision;
  not_kept?: string | null;
}
export type NewFrom = "clips" | "assets" | "empty";
export type Interchange = "otio" | "fcpxml" | "xml" | "edl";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    const out = await invoke<T>(command, args);
    finished(command);
    return out;
  } catch (reason) {
    throw asError(reason);
  }
}

export const timeline = {
  /**
   * The Edit view's own read: it saves the whole edit from this copy, so `shown` tells the engine its docks now show
   * every pin on disk (one taken off after this is the user's own release). Other readers (the Transcript dock) leave it out.
   */
  get: (path: string) => call<TimelineDoc>("timeline_get", { path, shown: true }),
  /** Refused with "The edit changed since you opened it" when `base` is no longer the file's revision. */
  save: (path: string, timeline: Timeline, base: Revision) => call<{ revision: Revision; can_undo: boolean; not_kept?: string | null }>("timeline_save", { path, timeline, base }),
  create: (path: string, from: NewFrom) => call<TimelineDoc>("timeline_new", { path, from }),
  /** The output path, film-relative; progress arrives as `timeline-progress`. */
  /** `gpu`: save a final on the graphics card where it keeps the picture (Use the graphics card). Previews use the card on their own. */
  render: (path: string, quality: "preview" | "final", format: Format, gpu = false) => call<string>("timeline_render", { path, quality, format, gpu }),
  /** The written file, film-relative, in out/. */
  export: (path: string, to: Interchange) => call<string>("timeline_export", { path, to }),
  /** `file` is a .otio, .fcpxml, .xml or .edl inside the film. */
  import: (path: string, file: string) => call<TimelineDoc>("timeline_import", { path, file }),
  undo: (path: string) => call<UndoneDoc>("timeline_undo", { path }),
  /** What the film's chat recorded about a file it made from an original (`<file>.made.json`), or null. */
  made: (path: string, source: string) => call<Made | null>("timeline_made", { path, source }),
  /** The preview's stems (0.9.2), for the player to play each clip's level live; null for a preview made before them. */
  previewSound: (path: string, preview: string) => call<PreviewSound | null>("timeline_preview_sound", { path, preview }),
  /** `not_kept`: as TimelineDoc's, for the edit before this change (0.8.2). */
  onChanged: (handler: (e: Changed) => void): Promise<UnlistenFn> => listen<Changed>("timeline-changed", (m) => handler(m.payload)),
  onProgress: (handler: (pct: number) => void): Promise<UnlistenFn> => listen<{ pct: number }>("timeline-progress", (m) => handler(m.payload.pct)),
  /** The app kept values the user set by hand when the film's chat changed them unasked (te-ai-settings). */
  onKept: (handler: (e: KeptByHand) => void): Promise<UnlistenFn> => listen<KeptByHand>("rw-kept-by-hand", (m) => handler(m.payload)),
};

/** `rw-kept-by-hand`: each value the chat wrote over a path set by hand, which the app kept; those
 * it couldn't put back without breaking the edit (with the engine's reason); the paths the write
 * took off an item's list (released, with the user's earlier value); and the items with values set
 * by hand that the chat's write took away (a clip with its sound is one). */
export interface KeptByHand {
  path: string;
  kept: { item: string; field: string; value: unknown }[];
  not_kept?: { item: string; field: string; value: unknown; why: string }[];
  released?: { item: string; field: string; value: unknown; changed: boolean }[];
  replaced?: { item: string; kind: string; fields: string[] }[];
}

/** A file the film's chat made from an original in the film (docs/SETTINGS.md): which, and what it did. */
export interface Made {
  from: string;
  what: string;
}

/** True when a refusal is the stale-revision one (the file changed since it was read). */
export function isStale(e: unknown): boolean {
  const err = e as { kind?: string; title?: string; detail?: string } | null;
  if (!err) return false;
  if (err.kind === "stale" || err.kind === "timeline_stale" || err.kind === "stale_revision") return true;
  return /changed since you opened it/i.test(`${err.title ?? ""} ${err.detail ?? ""}`);
}
