// Music by hand (0.9.2, newcomer test): a film with an edit plays what is on the Edit timeline, so a sound
// added by hand goes on an audio track there. "Add music…" (on an empty audio track, in the Audio mixer,
// and where the film's settings say "No music") opens the app's sound picker, and in a film with an edit
// EVERY way the picker brings a sound in puts it on the timeline: the music search (CC0 and CC BY only, with
// its credit line), a Pixabay session, a file the user picks with its credit, a Recorder clip, and a track the
// film already has ("Put on the timeline"). The first goes at the playhead (or on the audio track the button
// was on); each one after it in the same picker follows the one before on that track.
//
// The credit follows the timeline: the engine credits the tracks of the film's mix, so a sound on the edit is
// kept in the mix muted (it plays from the timeline, not twice), only for its credit; when its last clip leaves
// the edit (deleted, or the add undone) that entry and its credit go, and come back with the clip.
// A file in Assets can also be dragged onto a track (studio/Edit.tsx).
import { createEffect, createRoot, createSignal } from "solid-js";
import { isPreview, mediaUrl, studio } from "../engine";
import type { Asset } from "../engine/assets";
import type { MusicAsset, SoundKind } from "../engine/sound";
import { commit, committed, ed, edVersion, knowLength, ph, setSel } from "./edit";
import * as ops from "./editops";
import { film } from "./film";
import { busyFilm, creditOnly, setPickerOpen, snd } from "./sound";

/** Where the picker's next sound goes on the edit: the film it was opened for, an audio track (or the first free one) and a time. */
export interface MusicPlace {
  path: string;
  trackId?: string;
  at: number;
}
const [place, setPlace] = createSignal<MusicPlace | null>(null);
export const musicPlace = place;

/** The open film has an edit: what it plays is the Edit timeline. */
export const editFilm = () => (edVersion(), !!film.path && ed.path === film.path && !!committed());

/** Open the sound picker; what it adds goes on the edit (from the playhead, or on `trackId` from its start) when the film has one. */
export function addMusic(trackId?: string, tab: "search" | "import" = "search") {
  const path = film.path;
  if (!path) return;
  setPlace(editFilm() ? { path, trackId, at: trackId ? 0 : ph() } : null);
  setPickerOpen(tab);
}
/** The picker closed: a sound that still arrives (a Pixabay session) goes on a free audio track at the playhead. */
export const forgetMusicPlace = () => setPlace(null);

/** A file's length in seconds from its metadata, or null (no file, not readable, or 5 s passed). */
async function lengthOf(path: string, source: string): Promise<number | null> {
  try {
    const m = await studio.harnessMedia(path, source);
    return await new Promise<number | null>((done) => {
      const el = document.createElement("audio");
      const t = setTimeout(() => done(null), 5000);
      el.preload = "metadata";
      el.muted = true;
      el.onloadedmetadata = () => (clearTimeout(t), done(Number.isFinite(el.duration) && el.duration > 0 ? el.duration : null));
      el.onerror = () => (clearTimeout(t), done(null));
      el.src = mediaUrl(m);
    });
  } catch {
    return null;
  }
}

/** The level a sound starts at on the edit, under the footage's own sound: the mix's starting levels, in dB. */
const START_DB: Record<SoundKind, number> = { music: -12, ambience: -14, effects: -6, recording: -3 };

/** The clips on the open film's edit that play this file of the film. */
export function clipsOf(source: string): string[] {
  const tl = editFilm() ? committed() : null;
  return tl ? tl.tracks.flatMap((t) => t.items.filter((i) => i.kind === "clip" && i.source === source).map((i) => i.id)) : [];
}
/** One of the film's sounds is on its edit. */
export const onTimeline = (a: MusicAsset) => clipsOf(a.path).length > 0;

/** The film's sounds seen on its edit while it was open here, and the kind each has in the mix. */
const placedIn = new Map<string, Map<string, SoundKind>>();
const placedOfFilm = (path: string) => placedIn.get(path) ?? placedIn.set(path, new Map()).get(path)!;

/**
 * A sound of the film goes on its edit. In a film with an edit this is where every sound the picker brings in
 * goes, however the picker was opened: on the track and at the time the picker was opened for, else on a free
 * audio track at the playhead; the next one from the same picker follows it on that track. `seconds` is its
 * length when the caller knows it (the search does); otherwise the file is measured. Returns the words for the
 * status line, or null when the film has no edit (the sound then belongs in the mix).
 */
export async function placeSound(a: MusicAsset, seconds: number | null, kind: SoundKind = "music"): Promise<string | null> {
  const path = film.path;
  if (!path || !editFilm()) return null;
  const len = seconds && seconds > 0 ? seconds : ((await lengthOf(path, a.path)) ?? (isPreview() ? 30 : null));
  const base = committed();
  if (film.path !== path || !base || !editFilm()) return null;
  if (!len) return `“${a.title}” is in the film, but its length couldn't be read, so it is not on the Edit timeline. Open Add music… and press Put on the timeline to try again.`;
  knowLength(path, a.path, len);
  const p = place();
  const hint = p && p.path === path ? p : null;
  const at = hint ? Math.max(0, hint.at) : ph();
  const db = START_DB[kind];
  placedOfFilm(path).set(a.id, kind);
  const { tl, ids } = ops.placeSource(base, { source: a.path, kind: "audio", seconds: len, volumeDb: db }, at, hint?.trackId);
  commit(tl);
  setSel(ids);
  const made = ops.find(tl, ids[0]);
  if (hint && made) setPlace({ path, trackId: made.track.id, at: ops.endOf(made.item) });
  return `Put “${a.title}” on ${made?.track.name ?? "an audio track"} of the Edit timeline at ${ops.tc(tl, made?.item.at ?? at)}, ${-db} dB under the footage's sound. Its credit goes in the post text.`;
}

/**
 * Take every clip of one of the film's sounds off its edit, locked tracks too: its file is leaving the film,
 * and a clip without its file stops the next export. Returns how many went.
 */
export function takeOffTimeline(a: MusicAsset): number {
  const base = editFilm() ? committed() : null;
  const ids = new Set(clipsOf(a.path));
  if (!base || !ids.size) return 0;
  const tl = structuredClone(base);
  for (const t of tl.tracks) t.items = t.items.filter((i) => !ids.has(i.id));
  for (const t of tl.tracks) for (const i of t.items) if (i.kind === "clip" && i.link && ids.has(i.link)) i.link = null;
  commit(ops.normalize(tl));
  return ids.size;
}

/** One pass of "the credit follows the timeline", on the film's sound and edit as they are now. */
async function follow(path: string) {
  if (film.path !== path || snd.path !== path || !snd.loaded || !editFilm() || busyFilm()) return;
  const mine = placedOfFilm(path);
  const mix = new Map(snd.settings.tracks.map((t) => [t.asset_id, t]));
  const add: { asset: MusicAsset; kind: SoundKind }[] = [];
  const drop: string[] = [];
  for (const a of snd.assets) {
    const t = mix.get(a.id);
    if (onTimeline(a)) {
      if (!t) add.push({ asset: a, kind: mine.get(a.id) ?? "music" });
      mine.set(a.id, t?.kind ?? mine.get(a.id) ?? "music");
    } else if (t?.mute && mine.has(a.id)) {
      // Only an entry that is there for its credit goes: a track that sounds in the mix is someone's choice.
      mine.set(a.id, t.kind);
      drop.push(a.id);
    }
  }
  if (add.length || drop.length) await creditOnly(add, drop);
}
let following: Promise<void> = Promise.resolve();
createRoot(() =>
  createEffect(() => {
    const path = film.path;
    // A film being made keeps its mix until the make ends (the engine refuses a change then); this runs again after.
    if (!path || snd.path !== path || !snd.loaded || !editFilm() || busyFilm()) return;
    // Run again when the film's sounds or its mix change, as well as its edit (editFilm reads the edit's version).
    void snd.assets.length;
    void snd.settings.tracks.map((t) => `${t.asset_id}${t.mute}`).join();
    following = following.then(() => follow(path)).catch(() => {});
  }),
);
/** The mix entry of one of the film's sounds is there only for its credit: the sound plays from the edit. */
export const forCredit = (assetId: string) => {
  const a = snd.assets.find((x) => x.id === assetId);
  return !!a && onTimeline(a) && !!snd.settings.tracks.find((t) => t.asset_id === assetId)?.mute;
};

/** What an Assets row carries when it is dragged onto the Edit timeline. */
export const ASSET_DRAG = "application/x-rw-asset";
export function assetDrag(a: Asset): string {
  return JSON.stringify({ file: a.file, kind: a.kind, seconds: a.duration_ms ? a.duration_ms / 1000 : null, has_audio: !!a.has_audio });
}
/** The asset as the edit places it, or null for what can't go on a timeline (a document, a font). */
export function placedOf(raw: string): ops.Placed | null {
  try {
    const d = JSON.parse(raw) as { file: string; kind: string; seconds: number | null; has_audio: boolean };
    if (typeof d.file !== "string" || !d.file) return null;
    // Lengths are kept by film (0.9.2): the file is dropped on the open edit's film.
    if (d.seconds && ed.path) knowLength(ed.path, d.file, d.seconds);
    if (d.kind === "video") return { source: d.file, kind: "video", seconds: d.seconds ?? 5, hasAudio: d.has_audio };
    if (d.kind === "audio" || d.kind === "music") return d.seconds ? { source: d.file, kind: "audio", seconds: d.seconds, volumeDb: d.kind === "music" ? -12 : 0 } : null;
    if (d.kind === "photo" || d.kind === "logo") return { source: d.file, kind: "image", seconds: 5 };
    return null;
  } catch {
    return null;
  }
}
