// Manual tweaks to what a film's chat made (0.5.3): trim, look and sound on the clip in the player,
// previewed live and saved as a new version beside the original (rw_studio::finish). The look's
// numbers mean the same here as in ffmpeg: exposure is a brightness multiplier of 2^x, contrast
// 1 + x/2, saturation 1 + x, warmth scales red up and blue down by 12% at full.
import { createEffect, createRoot, on } from "solid-js";
import { createStore } from "solid-js/store";
import { inTauri, isPreview, studio } from "../engine";
import { film } from "./film";
import { loadMade } from "./assets";
import { sessionClip } from "../studio/player-state";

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
}
const LOOK = { exposure: 0, contrast: 0, saturation: 0, warmth: 0 };
const SOUND = { gain_db: 0, mute: false, fade_in: 0, fade_out: 0, loudness: null as number | null };
const NONE: Edits = { start: null, end: null, ...LOOK, ...SOUND };

export const [fin, setFin] = createStore<{ edits: Edits; levels: number[]; busy: boolean; pct: number; note: string | null; clip: string | null }>({
  edits: { ...NONE },
  levels: [],
  busy: false,
  pct: 0,
  note: null,
  clip: null,
});

export const lookChanged = () => fin.edits.exposure !== 0 || fin.edits.contrast !== 0 || fin.edits.saturation !== 0 || fin.edits.warmth !== 0;
export const soundChanged = () => fin.edits.gain_db !== 0 || fin.edits.mute || fin.edits.fade_in > 0 || fin.edits.fade_out > 0 || fin.edits.loudness !== null;
export const trimmed = () => fin.edits.start !== null || fin.edits.end !== null;
export const anyChange = () => lookChanged() || soundChanged() || trimmed();

export const resetLook = () => setFin("edits", { ...LOOK });
export const resetSound = () => setFin("edits", { ...SOUND });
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
  const k = Math.pow(2, e.exposure);
  const parts = [`brightness(${k.toFixed(3)})`, `contrast(${(1 + e.contrast / 2).toFixed(3)})`, `saturate(${(1 + e.saturation).toFixed(3)})`];
  if (e.warmth !== 0) parts.push("url(#rw-warm)");
  return parts.join(" ");
}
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
    const rel = await studio.finishClip(film.path, c.path, { ...fin.edits });
    await loadMade(film.path);
    const m = await import("../studio/SessionClips");
    await m.playClip({ path: rel, title: rel.split("/").pop() ?? rel, kind: "video", bytes: 0, modified_ms: Date.now(), pinned: false, final_artifact: false, changed: true, order: null });
    setFin("note", `Saved as ${rel}. The original is untouched.`);
    return rel;
  } catch (e) {
    setFin("note", (e as { detail?: string; title?: string }).detail ?? (e as { title?: string }).title ?? "The new version could not be saved.");
    return null;
  } finally {
    setFin("busy", false);
  }
}

// A new clip in the player starts from its original settings, with its sound measured for the meter.
createRoot(() => {
  createEffect(
    on(sessionClip, (c) => {
      const key = c ? `${c.film}|${c.path}` : null;
      if (key === fin.clip) return;
      setFin({ clip: key, edits: { ...NONE }, levels: [], note: null, pct: 0 });
      if (!c || (!inTauri() && !isPreview())) return;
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
        void import("../studio/player-state").then((m) => {
          m.setSessionClip({ film: film.path ?? "", path: "out/reelwright-launch-16x9.mp4", title: "reelwright-launch-16x9.mp4", url: "/preview-clip.mp4" });
          m.refreshSource();
        });
      });
    }, 2500);
});
