// Manual tweaks to what a film's chat made (0.5.3): trim, look and sound on the clip in the player,
// previewed live and saved as a new version beside the original (rw_studio::finish). The look's
// numbers mean the same here as in ffmpeg: exposure is a brightness multiplier of 2^x, contrast
// 1 + x/2, saturation 1 + x, warmth scales red up and blue down by 12% at full.
import { createEffect, createRoot, on } from "solid-js";
import { createStore } from "solid-js/store";
import { inTauri, isPreview, mediaUrl, studio, type LogProfile } from "../engine";
import { film } from "./film";
import { loadMade, setMade } from "./assets";
import { sessionClip } from "../studio/player-state";
import { gradeShown, neutralColor, tables, type ColorFx } from "./grade";
import { useCard } from "./card";

/** The 0.8.0 sound tools (rw_studio::effects::audio): heard once saved. */
export interface AudioFx {
  cleanup: number;
  highpass: number;
  low_db: number;
  mid_db: number;
  high_db: number;
  compress: number;
  deess: number;
}
/** A blurred box: fractions of the frame from the top left, times on the clip (end <= start is the whole clip). */
export interface BlurBox {
  x: number;
  y: number;
  w: number;
  h: number;
  start: number;
  end: number;
  strength: number;
}
/** The 0.8.0 fixes (rw_studio::effects::motion). */
export interface MotionFx {
  stabilize: number;
  speed: number;
  smooth: boolean;
  blur: BlurBox[];
}

export interface Edits {
  start: number | null;
  end: number | null;
  exposure: number;
  contrast: number;
  saturation: number;
  warmth: number;
  gain_db: number;
  mute: boolean;
  fade_in: number;
  fade_out: number;
  loudness: number | null;
  /** Convert log footage to normal Rec.709 color first (rw_studio::logfootage). */
  log: LogProfile | null;
  color: ColorFx;
  audio: AudioFx;
  motion: MotionFx;
  /** Encode on the graphics card when it can. */
  gpu: boolean;
  /** The paths the user set by hand (state/byhand.ts); the rest the film's chat may set. */
  set_by_hand: string[];
}
/** A title, text or logo over the picture (0.5.3). Times are on the clip; size 1 is the default. */
export interface UiLayer {
  id: string;
  kind: "lower" | "title" | "text" | "logo";
  text: string;
  sub: string;
  file: string | null;
  pos: "tl" | "tc" | "tr" | "ml" | "mc" | "mr" | "bl" | "bc" | "br";
  size: number;
  start: number;
  end: number;
  anim: "none" | "fade" | "slide";
  opacity: number;
  hidden: boolean;
}
/** What Save makes (rw_studio::finish::Format): an H.264 file for watching and posting, or a master. */
export type Format = "h264" | "hevc10" | "prores_hq" | "prores_4444" | "dnxhr_hqx";
export const FORMATS: { id: Format; label: string; note: string }[] = [
  { id: "h264", label: "H.264 (MP4)", note: "For watching and posting. Keeps 10-bit 4:2:2 when the clip has it." },
  { id: "hevc10", label: "HEVC 10-bit (MP4)", note: "Smaller files at high quality, 10-bit." },
  { id: "prores_hq", label: "ProRes 422 HQ master (MOV)", note: "10-bit 4:2:2 with uncompressed sound, for grading, archiving or another editor." },
  { id: "prores_4444", label: "ProRes 4444 master (MOV)", note: "10-bit 4:4:4, keeps transparency, uncompressed sound." },
  { id: "dnxhr_hqx", label: "DNxHR HQX master (MOV)", note: "10-bit 4:2:2 for Avid and Resolve workflows, uncompressed sound." },
];
const LOOK = { exposure: 0, contrast: 0, saturation: 0, warmth: 0 };
const SOUND = { gain_db: 0, mute: false, fade_in: 0, fade_out: 0, loudness: null as number | null };
const AUDIO: AudioFx = { cleanup: 0, highpass: 0, low_db: 0, mid_db: 0, high_db: 0, compress: 0, deess: 0 };
/** The Voice preset, the same numbers as rw_studio::effects::audio::Audio::voice, with loudness at -16 LUFS. */
export const VOICE: AudioFx = { cleanup: 0.35, highpass: 80, low_db: -2, mid_db: 2, high_db: 3, compress: 0.5, deess: 0.3 };
const MOTION = (): MotionFx => ({ stabilize: 0, speed: 1, smooth: false, blur: [] });
const none = (): Edits => ({ start: null, end: null, ...LOOK, ...SOUND, log: null, color: neutralColor(), audio: { ...AUDIO }, motion: MOTION(), gpu: useCard(), set_by_hand: [] });
/** Edits that change nothing (a clip as it was made). */
export const noEdits = none;

let byApp = false;
/** A change the app makes itself (log footage found by its camera file): not one the user set by hand. */
export function appSet(change: () => void) {
  byApp = true;
  try {
    change();
  } finally {
    byApp = false;
  }
}
/** The change being made now is the app's own (see appSet). */
export const appSetting = () => byApp;
export const LOGS: { id: LogProfile | null; label: string }[] = [
  { id: null, label: "Not log (normal color)" },
  { id: "slog3_cine", label: "S-Log3 / S-Gamut3.Cine" },
  { id: "slog3", label: "S-Log3 / S-Gamut3" },
];

/** The clip's settings file (state/finishfile.ts): not asked for, being read, read, or none yet. */
export type FileState = "none" | "loading" | "loaded" | "absent";
export const [fin, setFin] = createStore<{ edits: Edits; format: Format; levels: number[]; busy: boolean; pct: number; note: string | null; clip: string | null; layers: UiLayer[]; sel: string | null; size: { w: number; h: number }; blurSel: number | null; gpuOk: boolean; file: FileState }>({
  edits: none(),
  format: "h264",
  levels: [],
  busy: false,
  pct: 0,
  note: null,
  clip: null,
  layers: [],
  sel: null,
  size: { w: 1920, h: 1080 },
  blurSel: null,
  gpuOk: false,
  file: "none",
});

let seq = 0;
/** Add a layer at the playhead, selected, with sensible defaults for its kind. */
export function addLayer(kind: UiLayer["kind"], file: string | null = null) {
  const t = Math.min(film.playhead, Math.max(0, (film.total || 4) - 1));
  const span = kind === "logo" ? film.total || 10 : Math.min(4, Math.max(1, (film.total || 4) - t));
  const l: UiLayer = {
    id: `l${Date.now()}${seq++}`,
    kind,
    text: kind === "lower" ? "Name Surname" : kind === "title" ? "Your title" : "Your text",
    sub: kind === "lower" ? "Role or company" : "",
    file,
    pos: kind === "lower" ? "bl" : kind === "title" ? "mc" : kind === "logo" ? "tr" : "tc",
    size: 1,
    start: kind === "logo" ? 0 : t,
    end: kind === "logo" ? film.total || 10 : t + span,
    anim: kind === "logo" ? "none" : kind === "lower" ? "slide" : "fade",
    opacity: kind === "logo" ? 0.85 : 1,
    hidden: false,
  };
  setFin("layers", (ls) => [...ls, l]);
  setFin("sel", l.id);
}
export const updateLayer = (id: string, patch: Partial<UiLayer>) => setFin("layers", (l) => l.id === id, patch);
export function removeLayer(id: string) {
  setFin("layers", (ls) => ls.filter((l) => l.id !== id));
  if (fin.sel === id) setFin("sel", null);
}
export const selLayer = () => fin.layers.find((l) => l.id === fin.sel) ?? null;
const shown = () => fin.layers.filter((l) => !l.hidden && l.end > l.start && (l.kind !== "logo" || l.file));

/** The 0.5.3 sliders the player previews with CSS. */
const baseLook = () => fin.edits.exposure !== 0 || fin.edits.contrast !== 0 || fin.edits.saturation !== 0 || fin.edits.warmth !== 0;
/** Any 0.8.0 color tool. */
export const colorChanged = () => JSON.stringify(fin.edits.color) !== JSON.stringify(neutralColor());
export const lookChanged = () => baseLook() || colorChanged();
export const audioChanged = () => JSON.stringify(fin.edits.audio) !== JSON.stringify(AUDIO);
export const soundChanged = () => fin.edits.gain_db !== 0 || fin.edits.mute || fin.edits.fade_in > 0 || fin.edits.fade_out > 0 || fin.edits.loudness !== null || audioChanged();
export const fixChanged = () => fin.edits.motion.stabilize > 0 || fin.edits.motion.speed !== 1 || fin.edits.motion.blur.length > 0;
export const trimmed = () => fin.edits.start !== null || fin.edits.end !== null;
// Saving a master of an unchanged clip is a change of its own.
export const anyChange = () => lookChanged() || soundChanged() || fixChanged() || trimmed() || shown().length > 0 || fin.format !== "h264" || fin.edits.log !== null;

export const resetLook = () => setFin("edits", { ...LOOK, color: neutralColor() });
export const resetSound = () => setFin("edits", { ...SOUND, audio: { ...AUDIO } });
export const resetFix = () => setFin("edits", "motion", MOTION());
/** The Voice preset: clean, clear speech at -16 LUFS. */
export const applyVoice = () => setFin("edits", { audio: { ...VOICE }, loudness: -16 });
export const voiceSet = () => JSON.stringify(fin.edits.audio) === JSON.stringify(VOICE);

/**
 * Add a blur box at the playhead, for three seconds (or to the end of the clip). `now`, `lo` and
 * `hi` are on the clip's own clock: the player's time here, the source time on a timeline clip.
 */
export function addBlur(now = film.playhead, lo = 0, hi = film.total || 0) {
  const t = Math.max(lo, hi ? Math.min(now, Math.max(lo, hi - 0.5)) : now);
  const end = hi ? Math.min(hi, t + 3) : t + 3;
  setFin("edits", "motion", "blur", (b) => [...b, { x: 0.38, y: 0.32, w: 0.24, h: 0.3, start: t, end, strength: 1 }]);
  setFin("blurSel", fin.edits.motion.blur.length - 1);
}
export const updateBlur = (i: number, patch: Partial<BlurBox>) => setFin("edits", "motion", "blur", i, patch);
export function removeBlur(i: number) {
  setFin("edits", "motion", "blur", (b) => b.filter((_, j) => j !== i));
  setFin("blurSel", null);
}
const inClip = (t: number) => Math.max(0, Math.min(film.total || t, t));
export const setIn = (t: number) => {
  if (film.total && inClip(t) >= film.total - 0.1) return;
  setFin("edits", "start", fin.edits.end !== null && inClip(t) >= fin.edits.end ? null : inClip(t) || null);
};
export const setOut = (t: number) => setFin("edits", "end", fin.edits.start !== null && inClip(t) <= fin.edits.start ? null : inClip(t) >= film.total ? null : inClip(t));
export const clearTrim = () => setFin("edits", { start: null, end: null });

/** The player's CSS filter for the look (empty when it's the original). */
export function lookFilter(): string {
  const e = fin.edits;
  if (!lookChanged()) return "";
  if (!baseLook()) return gradeShown(e.color) ? "url(#rw-grade)" : "";
  const k = Math.pow(2, e.exposure);
  const parts = [`brightness(${k.toFixed(3)})`, `contrast(${(1 + e.contrast / 2).toFixed(3)})`, `saturate(${(1 + e.saturation).toFixed(3)})`];
  if (e.warmth !== 0) parts.push("url(#rw-warm)");
  // 0.8.0: wheels, curves, tone and white balance, after the sliders (state/grade.ts).
  if (gradeShown(e.color)) parts.push("url(#rw-grade)");
  return parts.join(" ");
}
/** The grade's lookup tables for the player's SVG filter. */
export const gradeTables = () => tables(fin.edits.color);
/** The player's speed for the Fix group's speed (the sound keeps its pitch). */
export const previewRate = () => Math.min(4, Math.max(0.25, fin.edits.motion.speed || 1));
/** The warmth matrix's red and blue scale. */
export const warmScale = () => ({ r: 1 + 0.12 * fin.edits.warmth, b: 1 - 0.12 * fin.edits.warmth });
/** The player's volume for the sound settings (a boost above 0 dB is heard once saved). */
export const previewVolume = () => (fin.edits.mute ? 0 : Math.min(1, Math.pow(10, fin.edits.gain_db / 20)));

/** The level (0-100) at a time, with the gain applied. */
export function levelAt(t: number): number {
  const v = fin.levels[Math.floor(t / 0.05)] ?? 0;
  if (fin.edits.mute || !v) return 0;
  return Math.max(0, Math.min(100, v + (fin.edits.gain_db / 60) * 100));
}

/** Save the trim, look and sound as a new version, and play it. */
export async function saveVersion(): Promise<string | null> {
  const c = sessionClip();
  if (!c || !film.path || fin.busy) return null;
  setFin({ busy: true, pct: 0, note: null });
  try {
    const { w: W, h: H } = fin.size;
    const { layerPng, anchor } = await import("../studio/layerDraw");
    const layers = [];
    for (const l of shown()) {
      if (l.kind === "logo") {
        const img = await loadImage(c.film, l.file!);
        const w = W * 0.14 * l.size;
        const h = (w * img.naturalHeight) / Math.max(1, img.naturalWidth);
        const { x, y } = anchor(l.pos, W, H, w, h);
        layers.push({ file: l.file, x, y, w, h, start: l.start, end: l.end, anim: l.anim, opacity: l.opacity });
      } else layers.push({ png: layerPng(l, W, H), start: l.start, end: l.end, anim: l.anim, opacity: 1 });
    }
    const rel = await studio.finishClip(film.path, c.path, { ...fin.edits, gpu: useCard(), layers, format: fin.format });
    // The new version has the user's look baked in: the AI isn't asked to set it again.
    (await import("./firstpass")).markAsked(film.path, [`finish:${rel}`]);
    await loadMade(film.path);
    const m = await import("../studio/SessionClips");
    await m.playClip({ path: rel, title: rel.split("/").pop() ?? rel, kind: "video", bytes: 0, modified_ms: Date.now(), pinned: false, final_artifact: false, changed: true, order: null });
    const kind = FORMATS.find((f) => f.id === fin.format)?.label ?? "";
    setFin("note", `Saved as ${rel}${fin.format === "h264" ? "" : `, a ${kind}`}. The original is untouched.`);
    return rel;
  } catch (e) {
    setFin("note", (e as { detail?: string; title?: string }).detail ?? (e as { title?: string }).title ?? "The new version could not be saved.");
    return null;
  } finally {
    setFin("busy", false);
  }
}

/** A film image, loaded to know its size. */
const images = new Map<string, HTMLImageElement>();
export async function loadImage(filmPath: string, file: string): Promise<HTMLImageElement> {
  const key = `${filmPath}|${file}`;
  const hit = images.get(key);
  if (hit?.complete && hit.naturalWidth) return hit;
  const url = mediaUrl(await studio.harnessMedia(filmPath, file));
  const img = new Image();
  img.src = url;
  await img.decode();
  images.set(key, img);
  return img;
}

/** The log footage the clip's camera file names, for the clip in the player. */
let cameraLog: { key: string; log: LogProfile } | null = null;
/** What the app itself sets Log footage to for the clip in the player (its camera file's), or null. */
export const cameraLogNow = (): LogProfile | null => (cameraLog && cameraLog.key === fin.clip ? cameraLog.log : null);
/**
 * Convert the clip's log footage as its camera file says, as the app's own change: once its
 * settings file has been read (or there's none), and only while the file leaves Log footage at
 * "Not log" and the user didn't choose that by hand.
 */
export function useCameraLog() {
  if (!cameraLog || cameraLog.key !== fin.clip || fin.file === "loading") return;
  if (fin.edits.log !== null || fin.edits.set_by_hand.includes("log")) return;
  const { log } = cameraLog;
  appSet(() => setFin("edits", "log", log));
}

// A new clip in the player starts from its original settings, with its sound measured for the meter.
createRoot(() => {
  createEffect(
    on(sessionClip, (c) => {
      const key = c ? `${c.film}|${c.path}` : null;
      if (key === fin.clip) return;
      // Save as is the clip's own too (0.9.0: kept in its settings file with the rest).
      setFin({ clip: key, edits: none(), format: "h264", levels: [], note: null, pct: 0, layers: [], sel: null, blurSel: null });
      cameraLog = null;
      if (!c || (!inTauri() && !isPreview())) return;
      // Log footage (from its camera sidecar) is converted to normal color by default (once the
      // clip's settings file is read, state/finishfile.ts: unless it says what the footage is).
      void studio
        .harnessMedia(c.film, c.path)
        .then(({ log }) => {
          if (!key || fin.clip !== key || !log) return;
          cameraLog = { key, log };
          useCameraLog();
        })
        .catch(() => {});
      // Whether Save can encode on the graphics card (asked once per film).
      void studio
        .harnessGpu(c.film)
        .then((ok) => fin.clip === key && setFin("gpuOk", ok))
        .catch(() => {});
      void studio
        .clipLevels(c.film, c.path)
        .then((l) => fin.clip === key && setFin("levels", l))
        .catch(() => {});
    }),
  );
  if (inTauri()) void studio.onFinishProgress((p) => fin.busy && setFin("pct", p));
  // Preview only (?clip=1): the open film plays a clip as if its chat had made it.
  if (isPreview() && new URLSearchParams(location.search).get("clip") === "1")
    setTimeout(() => {
      void import("./film").then(({ setFilm }) => {
        setFilm({ scenes: [], chapters: [] });
        // A LUT the film's chat made, for the Look dock's LUT picker.
        if (film.path) setMade(film.path, [{ path: "assets/teal-and-orange.cube", title: "teal-and-orange.cube", kind: "file", bytes: 1_062_000, modified_ms: Date.now(), pinned: false, final_artifact: false, changed: false, order: null }]);
        void import("../studio/player-state").then((m) => {
          // ?clipfile= plays another file of the film's (out/timeline-1.mp4: the edit's own export).
          const file = new URLSearchParams(location.search).get("clipfile") ?? "out/reelwright-launch-16x9.mp4";
          m.setSessionClip({ film: film.path ?? "", path: file, title: file.split("/").pop() ?? file, url: mediaUrl({ path: "/preview-clip.mp4", bytes: 0, modified_ms: 1 }) });
          m.refreshSource();
        });
      });
    }, 2500);
});
