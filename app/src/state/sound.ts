// The open film's sound and mix, as the film engine keeps them: its tracks
// (`rw music list`), the mix (`music_mix` via `rw film mix`) and the last
// mix preview (`rw film mix-preview`). Every change is saved to the engine
// at once; nothing here invents a level, a credit or a revision.
//
// The mixer is generic over track kinds (0.2.1): the narration bus and
// music, effects, ambience and recording tracks, each with level, mute, solo
// and pan, and placement and level changes in Manual. CAPS says what the
// engine's mix carries; a 0.2.0 music-only mix loads with every new field at
// its default.
import { createEffect, createRoot, createSignal } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { sound, type MixBus, type MixKeyframe, type MixPreview, type MixSettings, type MixTrack, type MusicAsset, type MusicRights, type PixabayAsk, type SoundKind } from "../engine/sound";
import { film } from "./film";
import { jobFor } from "./jobs";
import { setSettings } from "./settings";

export type TrackKind = "narration" | SoundKind;
export const KIND_WORDS: Record<TrackKind, string> = { narration: "Narration", music: "Music", effects: "Effects", ambience: "Ambience", recording: "Recording" };

/** What the engine's mix supports (0.2.1 contract): every kind, and level, mute, solo and pan on the narration and each track. */
export const CAPS = {
  kinds: ["narration", "music", "effects", "ambience", "recording"] as TrackKind[],
  narrationGain: true,
  mute: true,
  solo: true,
  pan: true,
};
/** The Pixabay session's search box: on since the engine confirmed `rw music pixabay --query`. */
export const PIXABAY_QUERY = true;

interface SoundState {
  path: string | null;
  loaded: boolean;
  assets: MusicAsset[];
  settings: MixSettings;
  credits: string[];
  busy: boolean;
  /** The engine's words when a read or save was refused. */
  error: string | null;
  preview: MixPreview | null;
  previewing: boolean;
}
const BUS: MixBus = { gain: 1, mute: false, solo: false, pan: 0, keyframes: [] };
const EMPTY: SoundState = { path: null, loaded: false, assets: [], settings: { mode: "auto", narration: { ...BUS }, tracks: [] }, credits: [], busy: false, error: null, preview: null, previewing: false };
export const [snd, setSnd] = createStore<SoundState>(structuredClone(EMPTY));
/** The Add sound picker: closed, or open on a tab. */
export type PickerTab = "search" | "pixabay" | "import" | "recorder";
export const [pickerOpen, setPickerOpen] = createSignal<null | PickerTab>(null);

const why = (e: unknown, fallback: string) => {
  const err = e as { title?: string; detail?: string };
  return err?.title ? `${err.title}. ${err.detail ?? ""}`.trim() : fallback;
};

/** Read the film's tracks and mix (again). */
export async function loadSound(path: string | null = film.path) {
  if (!path) return setSnd(structuredClone(EMPTY));
  if (snd.path !== path) setSnd({ ...structuredClone(EMPTY), path });
  try {
    const [list, mix] = await Promise.all([sound.list(path), sound.mix(path)]);
    if (snd.path !== path) return;
    setSnd({ assets: list.assets, settings: normal(mix.settings), credits: mix.credits, loaded: true, error: null });
  } catch (e) {
    if (snd.path === path) setSnd({ loaded: true, error: why(e, "The film's music could not be read.") });
  }
}

const KINDS: SoundKind[] = ["music", "effects", "ambience", "recording"];
const frames = (k: MixKeyframe[] | undefined) => (k ?? []).map((f) => ({ seconds: f.seconds, gain: f.gain }));
/**
 * The engine's settings with every field present. A 0.2.0 film's music-only
 * mix has no narration bus and no kind, mute, solo or pan: they take the
 * contract's defaults (narration at 1, a missing kind is music).
 */
export function normal(s: Partial<MixSettings> | null | undefined): MixSettings {
  const n: Partial<MixBus> = s?.narration ?? {};
  return {
    mode: s?.mode === "manual" ? "manual" : "auto",
    narration: { gain: n.gain ?? 1, mute: !!n.mute, solo: !!n.solo, pan: n.pan ?? 0, keyframes: frames(n.keyframes) },
    tracks: (s?.tracks ?? []).map((t: Partial<MixTrack>) => ({
      asset_id: String(t.asset_id),
      kind: KINDS.includes(t.kind as SoundKind) ? (t.kind as SoundKind) : "music",
      gain: t.gain ?? 0.25,
      mute: !!t.mute,
      solo: !!t.solo,
      pan: t.pan ?? 0,
      start_seconds: t.start_seconds ?? 0,
      trim_seconds: t.trim_seconds ?? 0,
      duration_seconds: t.duration_seconds ?? null,
      keyframes: frames(t.keyframes),
    })),
  };
}

export const assetOf = (id: string) => snd.assets.find((a) => a.id === id);
export const busyFilm = () => !!jobFor(film.path);

/** Save a whole mix: the engine checks it and keeps it in the film. Returns whether it was kept. */
export async function saveMix(next: MixSettings): Promise<boolean> {
  const path = film.path;
  if (!path) return false;
  if (busyFilm()) {
    setSnd("error", "The film is being made right now. Change the mix once it stops or finishes.");
    return false;
  }
  setSnd({ busy: true });
  try {
    const r = await sound.mix(path, next);
    setSnd({ settings: normal(r.settings), credits: r.credits, error: null, preview: null });
    return true;
  } catch (e) {
    setSnd("error", why(e, "The mix could not be saved."));
    return false;
  } finally {
    setSnd("busy", false);
  }
}

const copy = (): MixSettings => normal(JSON.parse(JSON.stringify(snd.settings)));

/**
 * One change to the mix, on the mix as the film has it now (0.9.0): it's read again first, so what
 * the film's chat changed since the mixer read it stays, and only this change is the user's. A mix
 * that can't be read takes the change on the mixer's copy, as before.
 */
async function changeMix(edit: (m: MixSettings) => void): Promise<boolean> {
  const path = film.path;
  if (!path) return false;
  if (busyFilm()) return saveMix(copy());
  let now: MixSettings;
  try {
    now = normal((await sound.mix(path)).settings);
  } catch {
    now = copy();
  }
  if (film.path !== path) return false;
  edit(now);
  return saveMix(now);
}

export const setMode = (mode: "auto" | "manual") => (snd.settings.mode === mode ? Promise.resolve(true) : changeMix((m) => void (m.mode = mode)));
/** Change the narration bus: level, mute, solo, pan or its level changes. */
export function setNarration(change: Partial<MixBus>) {
  return changeMix((m) => {
    Object.assign(m.narration, change);
    m.narration.keyframes = [...m.narration.keyframes].sort((a, b) => a.seconds - b.seconds);
  });
}
/** Change the track the mixer shows at `i`, found again by its sound (the chat may have added or removed tracks). */
export function setTrack(i: number, change: Partial<MixTrack>) {
  const id = snd.settings.tracks[i]?.asset_id;
  return changeMix((m) => {
    const t = m.tracks.find((x) => x.asset_id === id);
    if (t) Object.assign(t, change);
  });
}
export function setKeyframes(i: number, keyframes: MixKeyframe[]) {
  return setTrack(i, { keyframes: [...keyframes].sort((a, b) => a.seconds - b.seconds) });
}
/** The level a new track starts at: beds sit under the narration, effects and recordings nearer it. */
const START_GAIN: Record<SoundKind, number> = { music: 0.25, ambience: 0.2, effects: 0.5, recording: 0.7 };
/** Put a film audio asset in the mix as `kind`, from the start. */
export function addToMix(asset: MusicAsset, kind: SoundKind = "music") {
  if (snd.settings.tracks.some((t) => t.asset_id === asset.id)) return Promise.resolve(true);
  return changeMix((m) => {
    if (!m.tracks.some((t) => t.asset_id === asset.id)) m.tracks.push({ asset_id: asset.id, kind, gain: START_GAIN[kind], mute: false, solo: false, pan: 0, start_seconds: 0, trim_seconds: 0, duration_seconds: null, keyframes: [] });
  });
}

/**
 * A film with an edit plays its timeline, so a sound placed there is kept in the mix muted, only for its credit
 * (the engine credits the mix's tracks, and the sound would play twice if it also sounded in the mix). `add`
 * brings such entries in; `drop` takes out the ones whose last clip left the edit, and their credits with them.
 * An entry that sounds in the mix (not muted) is never dropped here.
 */
export function creditOnly(add: { asset: MusicAsset; kind: SoundKind }[], drop: string[]) {
  return changeMix((m) => {
    m.tracks = m.tracks.filter((t) => !(t.mute && drop.includes(t.asset_id)));
    for (const { asset, kind } of add)
      if (!m.tracks.some((t) => t.asset_id === asset.id)) m.tracks.push({ asset_id: asset.id, kind, gain: START_GAIN[kind], mute: true, solo: false, pan: 0, start_seconds: 0, trim_seconds: 0, duration_seconds: null, keyframes: [] });
  });
}

function kept(asset: MusicAsset) {
  setSnd(
    produce((s) => {
      const at = s.assets.findIndex((a) => a.id === asset.id);
      if (at >= 0) s.assets[at] = asset;
      else s.assets.push(asset);
    }),
  );
}

/**
 * Get an Openverse result into the film (its license is checked at the source) and into the mix. `mix` false
 * leaves it out of the mix: in a film with an edit the caller puts it on the timeline (state/addmusic.ts).
 */
export async function getTrack(id: string, mix = true): Promise<MusicAsset | null> {
  const path = film.path;
  if (!path) return null;
  setSnd("busy", true);
  try {
    const r = await sound.get(path, id);
    kept(r.asset);
    setSnd("busy", false);
    if (mix) await addToMix(r.asset);
    return r.asset;
  } catch (e) {
    setSnd("error", why(e, "The track could not be added."));
    return null;
  } finally {
    setSnd("busy", false);
  }
}

/** Import a file the user picks with its credit, then put it in the mix as `kind`. Null when the picker was cancelled. */
export async function importTrack(rights: MusicRights, kind: SoundKind = "music", mix = true): Promise<MusicAsset | null> {
  const path = film.path;
  if (!path) return null;
  setSnd("busy", true);
  try {
    const r = await sound.importFile(path, rights);
    if (!r) return null;
    kept(r.asset);
    setSnd("busy", false);
    if (mix) await addToMix(r.asset, kind);
    return r.asset;
  } catch (e) {
    setSnd("error", why(e, "The music could not be imported."));
    throw e;
  } finally {
    setSnd("busy", false);
  }
}

/** One of the film's Recorder clips into its sound (your own audio, with its credit), then into the mix as `kind`. */
export async function importClip(clipId: string, rights: MusicRights, kind: SoundKind, mix = true): Promise<MusicAsset | null> {
  const path = film.path;
  if (!path) return null;
  setSnd("busy", true);
  try {
    const r = await sound.importClip(path, clipId, rights);
    kept(r.asset);
    setSnd("busy", false);
    if (mix) await addToMix(r.asset, kind);
    return r.asset;
  } finally {
    setSnd("busy", false);
  }
}

/**
 * Take a track out of the film (`rw music remove`): out of the mix and the
 * film's list, its file deleted unless another film uses it. The film's music
 * and mix are read again afterwards. Null when it was refused.
 */
export async function removeFromFilm(assetId: string): Promise<{ removed: boolean; shared_file: boolean } | null> {
  const path = film.path;
  if (!path) return null;
  if (busyFilm()) {
    setSnd("error", "The film is being made right now. Remove the track once it stops or finishes.");
    return null;
  }
  setSnd("busy", true);
  try {
    const r = await sound.remove(path, assetId);
    setSnd({ assets: snd.assets.filter((a) => a.id !== assetId), preview: null, error: null });
    await loadSound(path);
    return { removed: r.removed, shared_file: !!r.shared_file };
  } catch (e) {
    setSnd("error", why(e, "The track could not be removed."));
    return null;
  } finally {
    setSnd("busy", false);
  }
}

/** The Pixabay session in flight: which provider, for the picker's working state. */
export const [pixabayRunning, setPixabayRunning] = createSignal<null | PixabayAsk["session"]>(null);
/**
 * Fetch a Pixabay track with the user's own Claude or Codex session. It waits
 * for them in the session's window; the track comes back with its credit and
 * Content ID note and goes in the mix as music. "cancelled" imports nothing.
 */
export async function pixabayTrack(ask: PixabayAsk, mix: () => boolean = () => true): Promise<MusicAsset | "cancelled" | null> {
  const path = film.path;
  if (!path || pixabayRunning()) return null;
  setPixabayRunning(ask.session);
  try {
    const r = await sound.pixabay(path, ask);
    if (r.cancelled || !r.asset) return "cancelled";
    if (film.path !== path) return null;
    kept(r.asset);
    // Asked when the track arrives: the session can take minutes, and the film's edit may have been made meanwhile.
    if (mix()) await addToMix(r.asset, "music");
    return r.asset;
  } catch (e) {
    if ((e as { kind?: string })?.kind === "cancelled") return "cancelled";
    throw e;
  } finally {
    setPixabayRunning(null);
  }
}

/** Make the mix's audio-only preview; its revision is the music review's. */
export async function makePreview(): Promise<MixPreview | null> {
  const path = film.path;
  if (!path) return null;
  setSnd("previewing", true);
  try {
    const p = await sound.preview(path);
    setSnd({ preview: p, error: null, credits: p.credits });
    return p;
  } catch (e) {
    setSnd("error", why(e, "The mix could not be played."));
    return null;
  } finally {
    setSnd("previewing", false);
  }
}

/* ------------------------------------------------------------ levels */

/** A linear gain in decibels, as the mixer shows it. */
export const toDb = (g: number) => (g <= 0 ? -Infinity : 20 * Math.log10(g));
export const fromDb = (db: number) => (db <= -60 ? 0 : Math.round(10 ** (db / 20) * 10000) / 10000);
export const dbText = (g: number) => (g <= 0 ? "off" : `${toDb(g) >= 0 ? "+" : ""}${toDb(g).toFixed(1)} dB`);
/** A pan as the mixer says it: L 30, centre, R 30. */
export const panText = (p: number) => (Math.abs(p) < 0.005 ? "centre" : `${p < 0 ? "L" : "R"} ${Math.round(Math.abs(p) * 100)}`);

/** One mix's settings as text, for comparing the mix on screen with the one the gate presented. */
export function mixKey(s: unknown): string {
  if (s === "narration_only") return "[]";
  const m = s as Partial<MixSettings> | null;
  if (!m || !Array.isArray(m.tracks) || !m.tracks.length) return "[]";
  const n = normal(m);
  const kf = (k: MixKeyframe[]) => k.map((f) => [f.seconds, f.gain]);
  const b = n.narration;
  return JSON.stringify([n.mode, [b.gain, b.mute, b.solo, b.pan, kf(b.keyframes)], n.tracks.map((t) => [t.asset_id, t.kind, t.gain, t.mute, t.solo, t.pan, t.start_seconds, t.trim_seconds, t.duration_seconds, kf(t.keyframes)])]);
}

/* ------------------------------------------------------------ loudness */

// The Export dock's Loudness is the mix's own: Auto levels the film to -14 LUFS
// with the other sounds ducked under the narration; Manual is the user's levels.
createRoot(() =>
  createEffect(() => {
    const auto = snd.settings.mode === "auto";
    const value = auto ? "-14 LUFS, ducked under narration" : "Your levels (Manual mix)";
    setSettings("loudness", {
      value,
      options: [value],
      why: auto
        ? "The film engine levels the whole soundtrack to -14 LUFS, keeps peaks under -1 dBTP, and lowers music, effects and ambience while the narration speaks. Switch the Audio mixer to Manual to set every level yourself."
        : "Manual: the film plays at the levels, pans and level changes set in the Audio mixer, with nothing ducked or levelled. Switch the mixer to Auto for -14 LUFS with the other sounds ducked under the narration.",
    });
    // Auto's readout names the mix's tracks, not the 0.1 placeholder.
    const n = snd.settings.tracks.length;
    const music = n ? `${n} track${n === 1 ? "" : "s"}` : "No music";
    setSettings("music", { value: music, options: [music], why: n ? "The tracks in the Audio mixer, under the narration." : "Add music with Add music… in the Audio mixer, or drag a sound from Assets onto an audio track of the Edit timeline." });
  }),
);
