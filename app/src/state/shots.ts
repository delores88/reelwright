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
}>({ film: null, list: [], shot: null, info: null, sel: null, open: {}, busy: null, pct: 0, error: null });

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
  timer = window.setTimeout(() => void flush(), 450);
}

async function flush() {
  const f = film.path;
  const shot = shots.shot;
  if (!f || !shot || !queue.length) return;
  const batch = queue;
  queue = [];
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
  try {
    await studio.shotUndo(f, shot);
    const info = await studio.shotInspect(f, shot);
    setShots({ info });
    await loadShots();
    void render(true);
  } catch (e) {
    setShots({ error: err(e, "There's nothing to undo.") });
  }
}

createRoot(() => {
  createEffect(on(() => film.path, () => void loadShots()));
  if (inTauri()) void studio.onShotProgress((p) => shots.busy?.startsWith("Render") && setShots("pct", p));
});
