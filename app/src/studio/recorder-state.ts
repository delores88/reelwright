// The Recorder (BRIEF item 7) over crates/rw-record (rw_studio::recorder):
// idle, recording (live level, waveform, timer, input device), then a clip
// with trim, label and route. The microphone is on only while the timer runs:
// the app opens it on Record and rw-record closes it at Stop, Cancel or the
// limit. A capture whose input stalls is reported with the length that was
// really recorded. No red anywhere: recording uses the accent.
import { createStore, produce } from "solid-js/store";
import { asError, type BridgeError } from "../bridge";
import { s4, type ClipLabelId, type ClipView, type LabelChoice, type RecordEvent, type RouteTo } from "../engine/slice4";
import { attachClip } from "../state/chat";
import { film, mmss, setFilm } from "../state/film";
import { tell } from "../shell/actions";
import { openAudio } from "../state/review";

export type ClipLabel = ClipLabelId;
export const LABELS: { id: ClipLabel; name: string; icon: string; detail: (word: string, at: string) => string }[] = [
  { id: "pronunciation", name: "Pronunciation", icon: "voice", detail: (w) => (w ? `How ${w} should sound, for the brand kit's dictionary` : "How a word should sound: you type the word") },
  { id: "sound", name: "Sound I need", icon: "sound", detail: () => "Kept with the film; use as is or as a reference" },
  { id: "note", name: "Note for the film", icon: "note", detail: (_w, at) => `Pinned at ${at} on the time strip` },
  { id: "audio", name: "Just audio", icon: "mic", detail: () => "Sent as an attachment, nothing else" },
];

export interface Clip extends ClipView {
  n: number;
  /** The film whose recordings folder holds it. */
  film: string;
  suggested: ClipLabel;
  /** Set when the input stalled: what arrived and the limit it should have reached. */
  stalled: { recorded_ms: number; limit_seconds: number } | null;
  /** What routing did, in words. */
  routed: string | null;
  /** True while Pronunciation waits for its word. */
  askWord: boolean;
  /** Kept for the audio review's check: always false now that capture is real. */
  stub: false;
}
interface RecorderState {
  state: "idle" | "starting" | "recording" | "stopping";
  /** Where recording started: the composer or the Recorder dock. */
  from: "composer" | "dock";
  session: string | null;
  elapsed: number;
  recorded: number;
  limit: number;
  level: number;
  levels: number[];
  device: string;
  /** No device in the browser preview's sense: kept false; the level is real. */
  stub: boolean;
  clip: Clip | null;
  count: number;
  error: BridgeError | null;
}
export const [recorder, setRecorder] = createStore<RecorderState>({ state: "idle", from: "composer", session: null, elapsed: 0, recorded: 0, limit: 60, level: 0, levels: [], device: "System default microphone", stub: false, clip: null, count: 0, error: null });

/** A label chosen before recording (Voice review: Pronunciation for a marked word). */
let preset: { label: ClipLabel; word: string } | null = null;
let listening: Promise<unknown> | null = null;

function choice(label: ClipLabel, word: string, atMs: number): LabelChoice {
  if (label === "pronunciation" && word.trim()) return { label: "pronunciation", word: word.trim() };
  if (label === "note") return { label: "note", position_ms: Math.round(atMs) };
  if (label === "sound") return { label: "sound" };
  return { label: "audio" };
}

function onEvent(e: RecordEvent) {
  if (e.session !== recorder.session) return;
  switch (e.event) {
    case "recording":
      setRecorder(
        produce((r) => {
          r.state = r.state === "stopping" ? "stopping" : "recording";
          r.device = e.device;
          r.elapsed = e.elapsed_ms / 1000;
          r.recorded = e.recorded_ms / 1000;
          r.limit = e.limit_seconds;
          r.level = e.level;
          r.levels.push(e.level);
          if (r.levels.length > 400) r.levels.splice(0, r.levels.length - 400);
        }),
      );
      break;
    case "saved":
      finish(e.clip, null);
      break;
    case "stalled":
      if (e.clip) finish(e.clip, { recorded_ms: e.recorded_ms, limit_seconds: e.limit_seconds });
      else {
        setRecorder({ state: "idle", session: null, levels: [], error: { kind: "recorder", title: "Nothing was recorded", detail: `The microphone sent no sound before the ${mmss(e.limit_seconds)} limit.`, fix: "Check the input device in Windows' sound settings, then record again." } });
      }
      break;
    case "cancelled":
      setRecorder({ state: "idle", session: null, levels: [], elapsed: 0 });
      break;
    case "failed":
      setRecorder({ state: "idle", session: null, levels: [], error: e.error });
      tell(`${e.error.title}: ${e.error.detail}`);
      break;
  }
}

function finish(clip: ClipView, stalled: Clip["stalled"]) {
  const word = preset?.word ?? "";
  const suggested = clip.label;
  preset = null;
  setRecorder(
    produce((r) => {
      r.count += 1;
      r.clip = { ...clip, n: r.count, film: film.path ?? "", suggested, stalled, routed: null, askWord: false, stub: false, word: clip.word ?? (word || null) };
      r.state = "idle";
      r.session = null;
      r.levels = [];
    }),
  );
}

export async function startRecording(from: "composer" | "dock" = "composer", label: { label: ClipLabel; word: string } | null = null) {
  if (recorder.state !== "idle") return;
  if (!film.path) {
    tell("Open a film first: a clip is kept in the film's recordings folder.");
    return;
  }
  preset = label;
  listening ??= s4.onRecord(onEvent);
  await listening;
  const suggested: ClipLabel = label?.label ?? (from === "dock" ? "sound" : "note");
  // The last clip's card stays until this one is saved (like the mockup: one recording running, the last one's card below).
  setRecorder({ state: "starting", from, elapsed: 0, recorded: 0, level: 0, levels: [], limit: 60, error: null });
  try {
    const session = await s4.recordStart(film.path, choice(suggested, label?.word ?? "", film.playhead * 1000), null);
    setRecorder({ session, state: (recorder.state as RecorderState["state"]) === "starting" ? "recording" : recorder.state });
  } catch (reason) {
    const error = asError(reason);
    setRecorder({ state: "idle", error });
    tell(`${error.title}: ${error.detail}`);
  }
}

export async function stopRecording() {
  if (!recorder.session || recorder.state === "stopping") return;
  setRecorder("state", "stopping");
  await s4.recordControl(recorder.session, "stop").catch((r) => setRecorder("error", asError(r)));
}

export function cancelRecording() {
  if (recorder.session) void s4.recordControl(recorder.session, "cancel").catch(() => {});
  setRecorder({ state: "idle", session: null, levels: [], elapsed: 0 });
}
/** Thirty seconds more, as many times as wanted (rw-record caps the length). */
export const extendLimit = () => {
  if (recorder.session) void s4.recordControl(recorder.session, "extend").catch((r) => setRecorder("error", asError(r)));
};
export const discardClip = () => setRecorder("clip", null);

async function update(work: (c: Clip) => Promise<ClipView>) {
  const c = recorder.clip;
  if (!c) return;
  try {
    const fresh = await work(c);
    setRecorder("clip", (old) => (old && old.id === fresh.id ? { ...old, ...fresh, word: fresh.word, askWord: false, routed: null } : old));
  } catch (reason) {
    const e = asError(reason);
    tell(`${e.title}: ${e.detail}`);
  }
}

/**
 * The open clip's files changed in the film's folder (recordings/<id>.json: the film's chat
 * trimmed, labelled or described it): read the clip again so the card shows it.
 */
export async function reloadClip(path: string, ids: string[]) {
  const c = recorder.clip;
  if (!c || c.film !== path || !ids.includes(c.id)) return;
  try {
    const fresh = (await s4.recordClips(path)).find((x) => x.id === c.id);
    if (!fresh) return;
    setRecorder("clip", (old) => (old && old.id === fresh.id ? { ...old, ...fresh, word: fresh.word } : old));
  } catch {
    // The card keeps what it shows; the next change tries again.
  }
}

/** Relabel. Pronunciation asks for its word first when the clip has none. */
export function labelClip(label: ClipLabel, word?: string) {
  const c = recorder.clip;
  if (!c) return;
  const w = (word ?? c.word ?? "").trim();
  if (label === "pronunciation" && !w) {
    setRecorder("clip", "askWord", true);
    return;
  }
  void update((clip) => s4.recordLabel(clip.film, clip.id, choice(label, w, label === "note" ? (clip.position_ms ?? film.playhead * 1000) : 0), clip.description));
}
export const describeClip = (text: string) => void update((clip) => s4.recordLabel(clip.film, clip.id, choice(clip.label, clip.word ?? "", clip.position_ms ?? 0), text));

/** Keep only start..end (ms) of the original; the original stays on disk. */
export const trimClip = (startMs: number, endMs: number) => void update((clip) => s4.recordTrim(clip.film, clip.id, Math.round(startMs), Math.round(endMs)));

/** Hand the clip on by its label. */
export async function routeClip(to: RouteTo) {
  const c = recorder.clip;
  if (!c) return;
  try {
    const r = await s4.recordRoute(c.film, c.id, to);
    let said = "";
    if (to === "chat") {
      const label = LABELS.find((l) => l.id === c.label)!.name;
      attachClip(`Recording ${c.n} · ${label}${c.word && c.label === "pronunciation" ? ` ${c.word}` : ""}.wav`, c.bytes, mmss(c.kept_seconds), r.handoff.path);
      said = "Attached to your next message.";
    } else if (to === "note") {
      if (r.notes && film.path === c.film) setFilm("notes", r.notes as never);
      said = `Pinned as a note at ${mmss((c.position_ms ?? 0) / 1000)}.`;
    } else if (to === "pronunciation") {
      said = `Ready for the pronunciation step: mark "${c.word}" in a line in Voice review, and this clip is used.`;
      void openAudio();
    } else {
      said = "Kept with the film for the sound step.";
    }
    setRecorder("clip", "routed", said);
  } catch (reason) {
    const e = asError(reason);
    setRecorder("clip", "routed", `${e.title}: ${e.detail}`);
  }
}
