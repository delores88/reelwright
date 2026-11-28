// Editable shots (0.5.4, docs/EDITABLE-SHOTS.md): the Timeline dock's state. A film's animated shots
// are live Blender scenes (shots/*.blend). Edits go to Blender in small batches, the shot is read
// again, and a quick preview renders so the player shows the change. Every edit keeps the scene
// before it, so Undo works.
import { createRoot, createEffect, on } from "solid-js";
import { createStore } from "solid-js/store";
import { inTauri, isPreview, studio, type ShotEdit, type ShotFile, type ShotInfo, type ShotObject } from "../engine";
import { film, seek } from "./film";

export const [shots, setShots] = createStore<{
  film: string | null;
  list: ShotFile[];
  shot: string | null;
  info: ShotInfo | null;
  sel: string | null;
  open: Record<string, boolean>;
  busy: string | null;
  pct: number;
  error: string | null;
  /** The editor's live Blender viewer is on: edits stay in memory until Save. */
  live: boolean;
  dirty: boolean;
  /** The latest live frame (a film file) and the layers' outlines in it (0..1, y down). */
  frame: string | null;
  boxes: { name: string; x0: number; y0: number; x1: number; y1: number; cx: number; cy: number }[];
  path: number[][];
}>({ film: null, list: [], shot: null, info: null, sel: null, open: {}, busy: null, pct: 0, error: null, live: false, dirty: false, frame: null, boxes: [], path: [] });

/** Ask the shot's live viewer something. */
export async function live(req: Record<string, unknown>): Promise<Record<string, unknown>> {
  if (!film.path || !shots.shot) throw new Error("No shot open.");
  return studio.shotLive(film.path, shots.shot, req);
}
let busyLive = false;
let wanted: { width: number } | null = null;
/** Render the frame at the playhead in the live viewer (the latest request wins). */
export async function liveFrame(width = 960) {
  if (!shots.live) return;
  wanted = { width };
  if (busyLive) return;
  busyLive = true;
  try {
    while (wanted) {
      const w = wanted;
      wanted = null;
      const f = frameNow();
      if (!shots.frame) setShots("busy", "Opening the shot in Blender (the first frame takes a little longer)…");
      const r = (await live({ cmd: "frame", frame: f, width: w.width })) as { file: string };
      const b = (await live({ cmd: "boxes", frame: f })) as { boxes: typeof shots.boxes };
      setShots({ frame: r.file, boxes: b.boxes, busy: null, error: null });
    }
  } catch (e) {
    setShots({ busy: null, error: err(e, "The live viewer stopped.") });
  } finally {
    busyLive = false;
  }
}
/** Read the shot's layers again from the live viewer, and the selected layer's motion path. */
export async function liveRead() {
  const info = (await live({ cmd: "inspect" })) as unknown as ShotInfo;
  setShots({ info });
  if (shots.sel) {
    const p = (await live({ cmd: "path", object: shots.sel })) as { points: number[][] };
    setShots("path", p.points);
  } else setShots("path", []);
}
/** Turn the live viewer on for the open shot. */
export async function startLive() {
  if (!shots.shot) return;
  setShots({ live: true, frame: null, boxes: [], path: [], dirty: false });
  composedSeek();
  try {
    await liveFrame();
    await liveRead();
  } catch (e) {
    setShots({ live: false, error: err(e, "The live viewer could not start.") });
  }
}
/** At its first frame a shot is usually still coming in (a title half off screen), so the editor
 * opens 40% of the way in, where the shot is composed, unless the playhead is already somewhere.
 * A seek is held to the loaded video's length, so until the shot's video is in the player (its
 * length arrives after it loads) the seek waits for it. */
let wantComposed = false;
function composedSeek() {
  const i = shots.info;
  if (!shots.live || !i || film.playhead >= 0.05) {
    wantComposed = false;
    return;
  }
  const t = (0.4 * (i.end - i.start)) / i.fps;
  const length = (i.end - i.start + 1) / i.fps;
  // The player has another video, or none yet: wait for the shot's own.
  wantComposed = Math.abs(film.total - length) > 0.25;
  if (!wantComposed) seek(t);
}
/** Save the live scene (the previous version is kept) and turn the viewer off when asked. */
export async function saveLive(stop = false) {
  if (!shots.live) return;
  if (shots.dirty) {
    setShots("busy", "Saving the shot…");
    try {
      await live({ cmd: "save" });
      setShots({ dirty: false, busy: null });
      await loadShots();
    } catch (e) {
      setShots({ busy: null, error: err(e, "The shot could not be saved.") });
      return;
    }
  }
  if (stop && film.path && shots.shot) {
    await studio.shotLiveClose(film.path, shots.shot).catch(() => {});
    setShots({ live: false, frame: null, boxes: [], path: [] });
  }
}

const err = (e: unknown, fallback: string) => {
  const x = e as { title?: string; detail?: string; fix?: string };
  return [x.title, x.detail, x.fix].filter(Boolean).join(" ") || fallback;
};

/** Read the open film's shots again. */
export async function loadShots() {
  const path = film.path;
  if (!path || (!inTauri() && !isPreview())) return;
  try {
    const list = await studio.shotsList(path);
    if (film.path !== path) return;
    setShots({ film: path, list });
    if (shots.shot && !list.some((s) => s.path === shots.shot)) setShots({ shot: null, info: null, sel: null });
  } catch {
    setShots({ list: [] });
  }
}

/** The video to show for a shot: its newest render or preview. */
export function shotVideo(s: ShotFile | undefined): string | null {
  // The preview follows every edit, so it shows the shot as it is now; else the last render.
  return s ? (s.preview ?? s.render) : null;
}

async function play(rel: string | null, at = 0) {
  if (!rel) return;
  const m = await import("../studio/SessionClips");
  await m.playClip({ path: rel, title: rel.split("/").pop() ?? rel, kind: "video", bytes: 0, modified_ms: Date.now(), pinned: false, final_artifact: false, changed: true, order: null });
  if (at > 0) seek(at);
}

/** Open a shot in the Timeline: read its layers and keyframes, and play its latest video. */
export async function openShot(path: string) {
  const f = film.path;
  if (!f) return;
  setShots({ shot: path, info: null, sel: null, error: null, busy: "Reading the shot…" });
  try {
    const info = await studio.shotInspect(f, path);
    if (film.path !== f || shots.shot !== path) return;
    setShots({ info, sel: info.objects.find((o) => o.type === "font")?.name ?? info.objects[0]?.name ?? null, busy: null });
    if (shots.sel) setShots("open", shots.sel, true);
    await play(shotVideo(shots.list.find((s) => s.path === path)));
    if (shots.live && shots.shot === path) composedSeek();
  } catch (e) {
    setShots({ busy: null, error: err(e, "The shot could not be read.") });
  }
}

/** The frame at the player's playhead (the shot's video starts at its first frame). */
export const frameNow = () => (shots.info ? Math.round(shots.info.start + film.playhead * shots.info.fps) : 1);
export const secondsAt = (frame: number) => (shots.info ? (frame - shots.info.start) / shots.info.fps : 0);
export const selObject = (): ShotObject | null => shots.info?.objects.find((o) => o.name === shots.sel) ?? null;

let queue: ShotEdit[] = [];
let timer: number | undefined;
let preview: number | undefined;

/** Queue edits to the shot; they go to Blender together after a short pause. */
export function edit(...e: ShotEdit[]) {
  queue.push(...e);
  window.clearTimeout(timer);
  timer = window.setTimeout(() => void flush(), shots.live ? 120 : 450);
}

async function flush() {
  const f = film.path;
  const shot = shots.shot;
  if (!f || !shot || !queue.length) return;
  const batch = queue;
  queue = [];
  if (shots.live) {
    // In the editor, edits change the open scene at once; Save writes it.
    try {
      await live({ cmd: "edits", edits: batch });
      setShots("dirty", true);
      await liveRead();
      await liveFrame();
    } catch (e) {
      setShots({ error: err(e, "The change could not be made.") });
    }
    return;
  }
  setShots({ busy: "Changing the shot…", error: null });
  try {
    await studio.shotApply(f, shot, batch);
    const info = await studio.shotInspect(f, shot);
    if (shots.shot === shot) setShots({ info, busy: null });
    await loadShots();
    window.clearTimeout(preview);
    preview = window.setTimeout(() => void render(true), 900);
  } catch (e) {
    setShots({ busy: null, error: err(e, "The change could not be made.") });
  }
}

/** Render the shot: a quick preview (plays in the player at the same moment), or the final version. */
export async function render(quick: boolean) {
  if (shots.live && shots.dirty) await saveLive();
  const f = film.path;
  const shot = shots.shot;
  if (!f || !shot || (shots.busy && shots.busy.startsWith("Render"))) return;
  const at = film.playhead;
  setShots({ busy: quick ? "Rendering a preview" : "Rendering the shot", pct: 0, error: null });
  try {
    const rel = await studio.shotRender(f, shot, quick);
    setShots({ busy: null });
    await loadShots();
    await play(rel, at);
  } catch (e) {
    setShots({ busy: null, error: err(e, "The shot could not be rendered.") });
  }
}

/** Put the shot back as it was before its last change. */
export async function undoShot() {
  const f = film.path;
  const shot = shots.shot;
  if (!f || !shot) return;
  // Edits not yet sent are dropped: Undo puts back the saved scene before the last change.
  queue = [];
  window.clearTimeout(timer);
  const wasLive = shots.live;
  try {
    // The live viewer holds the scene in Blender's memory: close it, so it reopens from the
    // scene Undo put back instead of showing (and later saving) the undone change.
    if (wasLive) {
      await studio.shotLiveClose(f, shot).catch(() => {});
      setShots({ live: false, dirty: false, frame: null, boxes: [], path: [] });
    }
    await studio.shotUndo(f, shot);
    const info = await studio.shotInspect(f, shot);
    setShots({ info });
    await loadShots();
    if (wasLive) await startLive();
    void render(true);
  } catch (e) {
    setShots({ error: err(e, "There's nothing to undo.") });
  }
}

createRoot(() => {
  createEffect(on(() => film.path, () => void loadShots()));
  createEffect(on(() => film.total, () => wantComposed && composedSeek(), { defer: true }));
  if (inTauri()) void studio.onShotProgress((p) => shots.busy?.startsWith("Render") && setShots("pct", p));
});
