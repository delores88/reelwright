// Music by hand (0.9.2, newcomer test): a film with an edit plays what is on the Edit timeline, so music
// added by hand goes on an audio track there. "Add music…" (on an empty audio track, in the Audio mixer,
// and where the film's settings say "No music") opens the app's sound picker: the music search (CC0 and
// CC BY only, with its credit line) or a file the user picks with its credit. The track it brings is put on
// the timeline at the playhead (or on the audio track the button was on); its credit stays in the film's
// credits as before. A file in Assets can also be dragged onto a track (studio/Edit.tsx).
import { createSignal } from "solid-js";
import { isPreview, mediaUrl, studio } from "../engine";
import type { Asset } from "../engine/assets";
import type { MusicAsset } from "../engine/sound";
import { commit, committed, ed, knowLength, ph, setSel } from "./edit";
import * as ops from "./editops";
import { film } from "./film";
import { setPickerOpen } from "./sound";

/** Where music added by hand goes: the film it was asked for, an audio track (or the first free one) and a time. */
export interface MusicPlace {
  path: string;
  trackId?: string;
  at: number;
}
const [place, setPlace] = createSignal<MusicPlace | null>(null);
export const musicPlace = place;

/** The open film has an edit: what it plays is the Edit timeline. */
export const editFilm = () => !!film.path && ed.path === film.path && !!committed();

/** Open the sound picker; what it adds goes on the edit (at the playhead, or on `trackId`) when the film has one. */
export function addMusic(trackId?: string, tab: "search" | "import" = "search") {
  const path = film.path;
  if (!path) return;
  setPlace(editFilm() ? { path, trackId, at: trackId ? 0 : ph() } : null);
  setPickerOpen(tab);
}
/** The picker closed: nothing more goes on the edit. */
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

/**
 * A track the picker brought into the film goes on the edit, when the picker was opened for it. `seconds` is
 * its length when the picker knows it (the search does); otherwise the file is measured. Music starts 12 dB
 * under the footage's sound, as a bed. Returns the words for the status line, or null when it wasn't placed.
 */
export async function placeMusic(a: MusicAsset, seconds: number | null): Promise<string | null> {
  const p = place();
  if (!p || p.path !== film.path || !editFilm()) return null;
  const len = seconds && seconds > 0 ? seconds : ((await lengthOf(p.path, a.path)) ?? (isPreview() ? 30 : null));
  const base = committed();
  if (!len || !base || film.path !== p.path) return len ? null : `“${a.title}” is in the film's sound, but its length couldn't be read, so it isn't on the timeline. Drag it from Assets once it shows there.`;
  knowLength(p.path, a.path, len);
  const at = p.trackId ? Math.max(0, p.at) : p.at;
  const { tl, ids } = ops.placeSource(base, { source: a.path, kind: "audio", seconds: len, volumeDb: -12 }, at, p.trackId);
  commit(tl);
  setSel(ids);
  setPlace(null);
  const track = ops.trackOf(tl, ids[0]);
  return `Put “${a.title}” on ${track?.name ?? "an audio track"} at ${ops.tc(tl, at)}, 12 dB under the footage's sound. Its credit is in the film's credits.`;
}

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
