// The Edit dock (0.7.0): the film's multi-track timeline, a full-width band under the player.
// Video tracks above (V1 lowest), audio below; clips with poster frames and waveform columns,
// titles and images as their own items; a ruler with timecode and markers, the playhead, zoom and
// snapping. Tools: select and move (across tracks too), ripple, roll, slip, blade and title.
// Every change goes through state/editops.ts (pure) and state/edit.ts (saved with its revision);
// a drag shows the operation's result live and commits it on release. Only the part of the edit
// on screen is drawn, so long edits stay quick.
import { batch, createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show, type JSX } from "solid-js";
import { mediaUrl, studio } from "../engine";
import { timeline as tlApi, type Made, type NewFrom, type Timeline, type TlClip, type TlItem, type TlTrack } from "../engine/timeline";
import { film } from "../state/film";
import { bins, loadAssets, loadMade, made } from "../state/assets";
import { isCollapsed, isOpen } from "../state/ui";
import { markHand } from "../state/pins";
import {
  bindPlayer,
  canRedo,
  commit,
  committed,
  createEdit,
  ctx,
  ed,
  editPlace,
  edVersion,
  EXPORTS,
  exportEdit,
  heldPastPreview,
  importEdit,
  knowLength,
  madeNow,
  ph,
  playerOnEdit,
  previewAway,
  previewBack,
  previewStale,
  redo,
  renderEdit,
  say,
  seekEdit,
  sel,
  setPh,
  setSel,
  show,
  undo,
  view,
} from "../state/edit";
import { addMedia, addMediaTip } from "../state/media";
import { addMusic, ASSET_DRAG, placedOf } from "../state/addmusic";
import { snd } from "../state/sound";
import { openExport } from "./ExportSheet";
import * as ops from "../state/editops";
import { dur, endOf, EPS, tc } from "../state/editops";
import { closeOverlay, contextMenu, menuAt, openOverlay, type MenuItem } from "../shell/overlay";
import { chord } from "../shell/commands";
import { revealFile, revealFilm, setConfirm, tell, wholePath } from "../shell/actions";
import { playFileOf } from "./Preview";
import { I } from "../ui/icons";
import { DockFrame } from "./Docks";
import { ItemPin, KeptNote } from "./Pin";
import { pickStart } from "./player-state";
import { FirstPass } from "./FirstPass";
import { playing, sessionClip, setSessionClip, showAt, shuttle, stop, toggle } from "./player-state";
import { dpr, frameAt, levelsOf, lookAgain, paint, quant, waveLines } from "./edit/media";

/* ------------------------------------------------------------ layout and local state */

const HEAD = 128;
const VH = 56;
const AH = 44;
/**
 * A short band (0.9.2): at its least height the band had room for one video track and a bit, so an edit's audio
 * tracks were out of sight (a newcomer: "audio tracks are hidden"). When the band is under SHORT_BAND and, at
 * their full heights, its video tracks, the first audio track and the top of the next one (SOUND_TOP) don't
 * fit, the timeline gets compact instead of taking room from the picture: a lower toolbar (three tools fold
 * into More tools), ruler, tracks and selection line (edit.css .ed.compact). A band with room for them, and
 * any band SHORT_BAND tall or more (the band's default height, 380, less its header), is drawn as before.
 */
const SHORT_BAND = 340;
const SOUND_TOP = 12;
/** How much of the track under the first audio track a newly opened short band scrolls to show: its top, no more. */
const SOUND_PEEK = 10;
/** What a full-size band has around its tracks: the toolbar (36), the ruler (36), the scrollbar (12), the selection's line (40) and the foot (4). */
const FULL_AROUND = 128;
const [compact, setCompact] = createSignal(false);
/** `h`: the height of the timeline's own area (.ed, the band under its header); 0 when there is none. */
function sizeFor(h: number) {
  const list = tracks();
  const a = list.findIndex((t) => t.kind === "audio");
  // Through the first audio track and the top of what is under it; every track when there is no audio.
  const shown = a < 0 ? list : list.slice(0, a + 1);
  const need = shown.reduce((sum, t) => sum + (t.kind === "video" ? VH : AH), 0) + (shown.length < list.length ? SOUND_TOP : 0);
  setCompact(h > 0 && h < SHORT_BAND && need > h - FULL_AROUND);
}
const RULER = () => (compact() ? 22 : 36);
/** The "add a track" line under the tracks. */
const ADD = () => (compact() ? 30 : 36);
/** Compact, an audio track is 28 px: its clip is then 23 px or more, the least at which quiet sound (-40 dBFS) still draws lines 4 px tall. */
const hOf = (t: TlTrack) => (t.kind === "video" ? (compact() ? 32 : VH) : compact() ? 28 : AH);

type Tool = "select" | "ripple" | "roll" | "slip" | "blade" | "title";
const TOOLS: { id: Tool; key: string; icon: string; name: string; tip: string }[] = [
  { id: "select", key: "V", icon: "pointer", name: "Select", tip: "Select and move (V). Drag a clip's edge to trim it." },
  { id: "ripple", key: "B", icon: "ripple", name: "Ripple", tip: "Ripple trim (B): trimming an edge moves everything after it." },
  { id: "roll", key: "R", icon: "roll", name: "Roll", tip: "Roll (R): drag a cut to move it; the clips on both sides change, nothing else moves." },
  { id: "slip", key: "Y", icon: "slip", name: "Slip", tip: "Slip (Y): drag a clip to show an earlier or later part of its footage; it stays in place." },
  { id: "blade", key: "C", icon: "cut", name: "Blade", tip: "Blade (C): click a clip to cut it there." },
  { id: "title", key: "T", icon: "title", name: "Title", tip: "Title (T): click a video track to add a title there." },
];
export const [tool, setTool] = createSignal<Tool>("select");
const [snapOn, setSnapOn] = createSignal(true);
const [pps, setPps] = createSignal(40);
const [scrollX, setScrollX] = createSignal(0);
const [viewW, setViewW] = createSignal(900);
const [snapLine, setSnapLine] = createSignal<number | null>(null);
const [marquee, setMarquee] = createSignal<{ x0: number; y0: number; x1: number; y1: number } | null>(null);
const [ownSpeed, setOwnSpeed] = createSignal(0);
/** The track an Assets file is being dragged over (0.9.2). */
const [dropOn, setDropOn] = createSignal<string | null>(null);
const [focusTitle, setFocusTitle] = createSignal(0);

const tracks = () => (view.tl ? ops.shownTracks(view.tl) : []);
const totalT = () => (view.tl ? ops.total(view.tl) : 0);
const fpsOf = () => ops.fpsExact(view.tl?.fps ?? 30);
/** How far the view runs: the edit's end, or its last marker when one sits further on (a marker the
    chat left past a shortened edit can still be reached and dragged back). */
const spanT = () => (view.tl ? view.tl.markers.reduce((a, m) => Math.max(a, m.at), totalT()) : 0);
/** Room past the end to drop and drag into: 10 s or a quarter of the edit, but never more than half
    the view, so scrolling to the end of a long edit still shows its last shots. */
const contentW = () => Math.max(viewW() - HEAD, spanT() * pps() + Math.min((viewW() - HEAD) / 2, Math.max(10, spanT() * 0.25) * pps()));
const tracksH = () => tracks().reduce((a, t) => a + hOf(t), 0);
const contentH = () => RULER() + tracksH() + ADD();
/** The time range on screen, with a little margin. */
const range = () => [Math.max(0, scrollX() / pps() - 0.5), (scrollX() + viewW() - HEAD) / pps() + 0.5] as const;
const baseName = (p: string) => p.split(/[\\/]/).pop() ?? p;
/** A clip's file as the timeline names it: a track from the film's music by its title (its file is named by its hash), else the file's name. */
const sourceName = (p: string) => ((m) => (m ? `${m.title} · ${m.artist}` : baseName(p)))(snd.path === film.path ? snd.assets.find((a) => a.path === p) : undefined);
const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? "" : "s"}`;
const secs = (t: number) => (t < 10 ? `${t.toFixed(2)} s` : `${t.toFixed(1)} s`);

/* ------------------------------------------------------------ the player */

bindPlayer(
  () => sessionClip(),
  async (path, rel, at, play) => {
    // A start still pending from a clip picked a moment ago is forgotten: the preview is what the player shows now.
    const start = pickStart();
    const url = mediaUrl(await studio.harnessMedia(path, rel));
    // Another film opened meanwhile: the player is that film's now.
    if (film.path !== path) return;
    // Brought back by a move of the Edit dock's playhead: paused there, not playing on what played before.
    if (!play && playing()) stop();
    // The clip and its time at once: the edit's playhead follows the player's while it shows the preview, so it
    // isn't moved to the time of what played before.
    batch(() => {
      setSessionClip({ film: path, path: rel, title: "Edit preview", url, edit: true, fps: view.tl?.fps ?? 30 });
      showAt(at ?? ph());
    });
    // It plays once the player has it, unless the user played, paused, stepped or sought meanwhile.
    if (play) start.after(350);
  },
);

/* ------------------------------------------------------------ playing without a preview */

let raf = 0;
function ownPlay(speed: number) {
  cancelAnimationFrame(raf);
  setOwnSpeed(speed);
  if (!speed) return;
  const t0 = performance.now();
  const from = ph();
  const step = () => {
    const t = from + ((performance.now() - t0) / 1000) * speed;
    const end = totalT();
    if (t <= 0 || t >= end) {
      seekEdit(Math.max(0, Math.min(end, t)), true);
      setOwnSpeed(0);
      return;
    }
    seekEdit(t, true);
    raf = requestAnimationFrame(step);
  };
  raf = requestAnimationFrame(step);
}
const isPlaying = () => (playerOnEdit() ? playing() : ownSpeed() !== 0);
function togglePlay() {
  if (playerOnEdit()) return toggle();
  // The player shows another clip: the edit's preview comes back at the playhead and plays there.
  if (previewAway()) return void previewBack().then((ok) => ok && !playing() && toggle());
  ownPlay(ownSpeed() ? 0 : 1);
}
function shuttleKey(k: "J" | "K" | "L") {
  if (playerOnEdit()) return shuttle(k);
  if (k !== "K" && previewAway()) return void previewBack().then((ok) => ok && shuttle(k));
  if (k === "K") return ownPlay(0);
  const dir = k === "L" ? 1 : -1;
  const cur = ownSpeed();
  ownPlay(Math.sign(cur) === dir ? Math.min(8, Math.abs(cur) * 2) * dir : dir);
}

/* ------------------------------------------------------------ edits from keys and buttons */

const tl = () => committed();
/** Stop playing, the dock's own playback or the player's preview of this edit, so a frame stepped to holds. */
function halt() {
  ownPlay(0);
  if (playerOnEdit() && playing()) stop();
}
/** N of the edit's frames on (back when negative), stopped there: frame k is k / rate, so the time is exact. */
function stepFrames(n: number) {
  halt();
  const r = fpsOf();
  seekEdit((Math.round(ph() * r) + n) / r);
}
function jumpEdit(dir: 1 | -1) {
  const t = tl();
  if (!t) return;
  const pts = ops.editPoints(t);
  const now = ph();
  const to = dir > 0 ? pts.find((p) => p > now + EPS) : [...pts].reverse().find((p) => p < now - EPS);
  if (to !== undefined) seekEdit(to);
}
export function splitHere() {
  const t = tl();
  if (!t) return;
  const at = ph();
  const fr = ops.frame(t);
  const spans = (id: string) => {
    const it = ops.find(t, id)?.item;
    return !!it && it.at + fr - EPS <= at && endOf(it) - fr + EPS >= at;
  };
  const picked = sel().filter(spans);
  const r = ops.split(t, picked.length ? picked : null, at);
  if (!r.made.length) return say("Nothing to split at the playhead: put it inside a clip.");
  commit(r.tl);
}
export function deleteSel(ripple: boolean) {
  const t = tl();
  if (!t) return;
  if (!sel().length) return say("Select a clip first (click it), then delete.");
  commit(ops.remove(t, sel(), ripple));
  setSel([]);
}
export function markerHere() {
  const t = tl();
  if (t) commit(ops.addMarker(t, ph()));
}
const DEFAULT_DISSOLVE = 1;
/** Ctrl+D: a dissolve at the cut nearest the playhead (on the selection's tracks when something is selected). */
export function dissolveHere() {
  const t = tl();
  if (!t) return;
  const chosen = new Set(sel());
  let best: { b: string; dist: number } | null = null;
  for (const tr of t.tracks) {
    if (tr.locked) continue;
    for (let i = 1; i < tr.items.length; i++) {
      const a = tr.items[i - 1];
      const b = tr.items[i];
      if (a.kind !== "clip" || b.kind !== "clip" || b.at > endOf(a) + EPS) continue;
      if (chosen.size && !chosen.has(a.id) && !chosen.has(b.id)) continue;
      const dist = Math.abs(b.at - ph());
      if (!best || dist < best.dist) best = { b: b.id, dist };
    }
  }
  if (!best || (!chosen.size && best.dist > 5)) return say("Put the playhead near a cut between two clips (or select one of them), then add the dissolve.");
  addDissolve(best.b, DEFAULT_DISSOLVE);
}
function addDissolve(bId: string, d: number) {
  const t = tl();
  if (!t) return;
  if (ops.maxDissolve(t, bId, ctx) < ops.frame(t)) return say("No spare footage at this cut for a dissolve. Trim the end of the first clip or the start of the second to leave some.");
  commit(ops.dissolve(t, bId, d, ctx));
}
function zoomBy(k: number, anchorT = ph()) {
  zoomTo(pps() * k, anchorT);
}
const minPps = () => Math.max(0.5, (viewW() - HEAD - 40) / Math.max(10, totalT() * 2));
const maxPps = () => fpsOf() * 16;
let scroller: HTMLDivElement | undefined;
/** What is drawn follows the tracks area as it is: its scroll position and width. A scroll event is
    not enough: setting scrollLeft to the value it already has fires none, so tracks made anew (the
    dock opened again, an edit made) kept the last view's position and drew nothing at the start. */
function syncView() {
  if (!scroller) return;
  setScrollX(scroller.scrollLeft);
  if (scroller.clientWidth) setViewW(scroller.clientWidth);
}
function zoomTo(next: number, anchorT: number, anchorX?: number) {
  const p = Math.max(minPps(), Math.min(maxPps(), next));
  const x = anchorX ?? Math.max(0, Math.min(viewW() - HEAD, anchorT * pps() - scrollX()));
  setPps(p);
  queueMicrotask(() => {
    if (!scroller) return;
    scroller.scrollLeft = Math.max(0, anchorT * p - x);
    syncView();
  });
}
// Leaving a film and coming back (0.9.0): state/places.ts keeps this view with the film it shows.
editPlace.view = () => ({ pps: pps(), scrollX: scrollX() });
/** Put back the view a film had when the window left it: zoom, scroll, the edit's playhead and selection. */
function putBack(p: { pps: number; scrollX: number; ph: number; sel: string[] }) {
  setPps(Math.max(minPps(), Math.min(maxPps(), p.pps)));
  const ids = committed() ? ops.allIds(committed()!) : new Set<string>();
  setSel(p.sel.filter((id) => ids.has(id)));
  setPh(Math.min(p.ph, totalT()));
  queueMicrotask(() => {
    if (scroller) scroller.scrollLeft = p.scrollX;
    syncView();
  });
}
export function fit() {
  batch(() => {
    if (scroller) scroller.scrollLeft = 0;
    syncView();
    setPps(Math.max(0.5, Math.min(maxPps(), (viewW() - HEAD - 24) / Math.max(1, totalT()))));
  });
}

/** Undo and Redo, saying in the status bar what they took back or put back ("Undid: Split walkthrough.mov."). */
const undoSaying = () => void undo().then((words) => words && tell(words));
const redoSaying = () => void redo().then((words) => words && tell(words));

function onKey(e: KeyboardEvent) {
  const target = e.target as HTMLElement;
  if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || target instanceof HTMLSelectElement || target.isContentEditable) return;
  // A focused button keeps Space and Enter for itself.
  if (target instanceof HTMLButtonElement && (e.key === " " || e.key === "Enter")) return;
  if (!tl()) return;
  if (e.key === "Escape" && drag) {
    cancelDrag();
    e.preventDefault();
    return;
  }
  const c = chord(e);
  const toolKey = TOOLS.find((x) => x.key === c);
  const map: Record<string, () => void> = {
    Space: togglePlay,
    J: () => shuttleKey("J"),
    K: () => shuttleKey("K"),
    L: () => shuttleKey("L"),
    Left: () => stepFrames(-1),
    Right: () => stepFrames(1),
    "Shift+Left": () => stepFrames(-Math.round(fpsOf())),
    "Shift+Right": () => stepFrames(Math.round(fpsOf())),
    Up: () => jumpEdit(-1),
    Down: () => jumpEdit(1),
    Home: () => {
      halt();
      seekEdit(0);
    },
    End: () => seekEdit(totalT()),
    S: splitHere,
    Delete: () => deleteSel(false),
    Backspace: () => deleteSel(false),
    "Shift+Delete": () => deleteSel(true),
    "Shift+Backspace": () => deleteSel(true),
    M: markerHere,
    "Ctrl+D": dissolveHere,
    "Ctrl+Z": undoSaying,
    "Ctrl+Y": redoSaying,
    "Ctrl+Shift+Z": redoSaying,
    "Ctrl+A": () => setSel(tl()!.tracks.filter((t) => !t.locked).flatMap((t) => t.items.map((i) => i.id))),
    Escape: () => setSel([]),
  };
  let fn = map[c];
  if (!fn && toolKey) fn = () => setTool(toolKey.id);
  if (!fn && !e.ctrlKey && !e.altKey && (e.key === "=" || e.key === "+")) fn = () => zoomBy(1.5);
  if (!fn && !e.ctrlKey && !e.altKey && e.key === "-") fn = () => zoomBy(1 / 1.5);
  if (!fn && !e.ctrlKey && !e.altKey && e.key === "\\") fn = fit;
  if (!fn) return;
  e.preventDefault();
  fn();
}

/* ------------------------------------------------------------ pointer: hit tests and drags */

type Drag =
  | { kind: "move"; ids: string[]; primary: string; cx0: number; startRow: number; base: Timeline; moved: boolean; plain: boolean }
  | { kind: "trim"; id: string; edge: ops.Edge; ripple: boolean; cx0: number; t0: number; base: Timeline; moved: boolean }
  | { kind: "roll"; a: string; b: string; cx0: number; t0: number; base: Timeline; moved: boolean }
  | { kind: "slip"; id: string; cx0: number; base: Timeline; speed: number; moved: boolean }
  | { kind: "dissolve"; b: string; cx0: number; d0: number; fromCut: boolean; base: Timeline; moved: boolean }
  | { kind: "marker"; index: number; cx0: number; at0: number; base: Timeline; moved: boolean }
  | { kind: "scrub" }
  | { kind: "marquee"; x0: number; y0: number; keep: string[] };
let drag: Drag | null = null;
let dragNext: Timeline | null = null;

/** The pointer in the content's coordinates (scrolled), and the lane time under it. */
function at(e: { clientX: number; clientY: number }) {
  const r = scroller!.getBoundingClientRect();
  const cx = e.clientX - r.left + scroller!.scrollLeft;
  const cy = e.clientY - r.top + scroller!.scrollTop;
  return { cx, cy, t: Math.max(0, (cx - HEAD) / pps()) };
}
/** The drawn row under a content y (an index into tracks()), clamped. */
function rowAt(cy: number): number {
  let y = RULER();
  const list = tracks();
  for (let i = 0; i < list.length; i++) {
    y += hOf(list[i]);
    if (cy < y) return i;
  }
  return list.length - 1;
}
function rowTop(i: number): number {
  return RULER() + tracks().slice(0, i).reduce((a, t) => a + hOf(t), 0);
}
const tol = () => 8 / pps();
function snapTime(t: number, exclude: Set<string> = new Set()): number {
  const base = tl();
  if (!snapOn() || !base) {
    setSnapLine(null);
    return t;
  }
  const hit = ops.snapOffset(ops.snapPoints(base, exclude, ph()), [t], tol());
  setSnapLine(hit ? hit.at : null);
  return hit ? hit.at : t;
}

function selectFor(id: string, e: PointerEvent | MouseEvent): boolean {
  const t = tl()!;
  const group = e.altKey ? [id] : ops.withPartners(t, [id]);
  const was = sel().includes(id);
  if (e.ctrlKey) setSel(was ? sel().filter((x) => !group.includes(x)) : [...new Set([...sel(), ...group])]);
  else if (e.shiftKey) setSel([...new Set([...sel(), ...group])]);
  else if (!was) setSel(group);
  return was;
}

function onDown(e: PointerEvent) {
  if (e.button !== 0 || !scroller) return;
  const base = tl();
  if (!base) return;
  const el = e.target as HTMLElement;
  if (el.closest(".edhead, .edadd, .edcorner, button, input, select")) return;
  (scroller.parentElement as HTMLElement).focus({ preventScroll: true });
  const p = at(e);
  const marker = el.closest<HTMLElement>("[data-marker]");
  const trans = el.closest<HTMLElement>("[data-trans]");
  const cut = el.closest<HTMLElement>("[data-cut]");
  const edge = el.closest<HTMLElement>("[data-edge]");
  const itemEl = el.closest<HTMLElement>("[data-item]");
  const ruler = el.closest(".edruler");
  const capture = () => scroller!.setPointerCapture(e.pointerId);
  ownPlay(0);
  if (marker) {
    const index = Number(marker.dataset.marker);
    drag = { kind: "marker", index, cx0: p.cx, at0: base.markers[index]?.at ?? 0, base, moved: false };
    capture();
    return;
  }
  if (ruler) {
    drag = { kind: "scrub" };
    seekEdit(snapTime(p.t));
    capture();
    return;
  }
  if (trans || cut) {
    const b = (trans ?? cut)!.dataset.trans ?? cut!.dataset.cut!;
    const f = ops.find(base, b);
    if (!f || f.track.locked) return;
    if (ops.maxDissolve(base, b, ctx) < ops.frame(base) && !trans) {
      say("No spare footage at this cut for a dissolve. Trim the end of the first clip or the start of the second to leave some.");
      return;
    }
    drag = { kind: "dissolve", b, cx0: p.cx, d0: (f.item as TlClip).transition_in?.duration ?? 0, fromCut: !trans, base, moved: false };
    capture();
    return;
  }
  if (itemEl) {
    const id = itemEl.dataset.item!;
    const f = ops.find(base, id);
    if (!f) return;
    if (f.track.locked) {
      say(`${f.track.name} is locked. Unlock it (the lock by its name) to change what is on it.`);
      return;
    }
    if (tool() === "blade") {
      const t = snapTime(p.t, new Set());
      const r = ops.split(base, e.altKey ? [id] : ops.withPartners(base, [id]), t);
      setSnapLine(null);
      if (r.made.length) commit(r.tl);
      return;
    }
    if (tool() === "title" && f.track.kind === "video") return placeTitle(p.t, f.track.id);
    const was = selectFor(id, e);
    if (edge) {
      const which = edge.dataset.edge as ops.Edge;
      if (tool() === "roll") {
        const nb = f.track.items[f.index + (which === "end" ? 1 : -1)];
        const pair = which === "end" ? [f.item, nb] : [nb, f.item];
        if (nb && pair[1].at <= endOf(pair[0]) + EPS) {
          drag = { kind: "roll", a: pair[0].id, b: pair[1].id, cx0: p.cx, t0: pair[1].at, base, moved: false };
          capture();
          return;
        }
      }
      drag = { kind: "trim", id, edge: which, ripple: tool() === "ripple", cx0: p.cx, t0: which === "start" ? f.item.at : endOf(f.item), base, moved: false };
      capture();
      return;
    }
    if (tool() === "slip" && f.item.kind === "clip") {
      drag = { kind: "slip", id, cx0: p.cx, base, speed: f.item.speed || 1, moved: false };
      capture();
      return;
    }
    if (e.ctrlKey && was) return;
    const ids = ops.withPartners(base, sel().includes(id) ? sel() : [id]);
    drag = { kind: "move", ids, primary: id, cx0: p.cx, startRow: rowAt(p.cy), base, moved: false, plain: !e.ctrlKey && !e.shiftKey && was };
    capture();
    return;
  }
  // Empty track space.
  const row = tracks()[rowAt(p.cy)];
  if (tool() === "title" && row?.kind === "video") return placeTitle(p.t, row.id);
  if (!e.ctrlKey && !e.shiftKey) setSel([]);
  drag = { kind: "marquee", x0: p.cx, y0: p.cy, keep: sel() };
  capture();
}

function placeTitle(t: number, trackId: string) {
  const base = tl();
  if (!base) return;
  const r = ops.addTitle(base, snapTime(t), trackId);
  setSnapLine(null);
  commit(r.tl);
  setSel([r.id]);
  setTool("select");
  setFocusTitle((n) => n + 1);
}

function onMove(e: PointerEvent) {
  if (!drag || !scroller) return;
  // Near an edge, the view scrolls along.
  const r = scroller.getBoundingClientRect();
  if (e.clientX > r.right - 28) scroller.scrollLeft += 14;
  else if (e.clientX < r.left + HEAD + 20 && scroller.scrollLeft > 0) scroller.scrollLeft -= 14;
  const p = at(e);
  const d = drag;
  switch (d.kind) {
    case "scrub":
      seekEdit(snapTime(p.t));
      return;
    case "marquee": {
      setMarquee({ x0: d.x0, y0: d.y0, x1: p.cx, y1: p.cy });
      const [x0, x1] = [Math.min(d.x0, p.cx), Math.max(d.x0, p.cx)];
      const [y0, y1] = [Math.min(d.y0, p.cy), Math.max(d.y0, p.cy)];
      const t0 = (x0 - HEAD) / pps();
      const t1 = (x1 - HEAD) / pps();
      const hits: string[] = [];
      tracks().forEach((tr, i) => {
        const top = rowTop(i);
        if (tr.locked || top + hOf(tr) < y0 || top > y1) return;
        for (const it of tr.items) if (endOf(it) > t0 && it.at < t1) hits.push(it.id);
      });
      setSel([...new Set([...d.keep, ...ops.withPartners(tl()!, hits)])]);
      return;
    }
  }
  const dx = p.cx - d.cx0;
  if (!d.moved && Math.abs(dx) < 3 && !(d.kind === "move" && rowAt(p.cy) !== d.startRow)) return;
  d.moved = true;
  let next: Timeline = d.base;
  switch (d.kind) {
    case "move": {
      const moving = new Set(d.ids);
      const items = d.ids.map((id) => ops.find(d.base, id)?.item).filter((x): x is TlItem => !!x);
      let dt = dx / pps();
      const lo = Math.min(...items.map((i) => i.at));
      const hi = Math.max(...items.map(endOf));
      if (snapOn()) {
        const hit = ops.snapOffset(ops.snapPoints(d.base, moving, ph()), [lo + dt, hi + dt], tol());
        if (hit) dt += hit.delta;
        setSnapLine(hit ? hit.at : null);
      }
      const prim = ops.find(d.base, d.primary)!;
      const list = tracks().map((t) => t.id);
      const order = ops.shownTracks(d.base).filter((t) => t.kind === prim.track.kind).map((t) => t.id);
      const overId = list[rowAt(p.cy)];
      const overKind = ops.shownTracks(d.base).find((t) => t.id === overId)?.kind;
      let target = order.indexOf(overId);
      if (overKind !== prim.track.kind) target = prim.track.kind === "video" ? order.length - 1 : 0;
      next = ops.moveItems(d.base, d.ids, dt, target - order.indexOf(prim.track.id), d.primary).tl;
      break;
    }
    case "trim": {
      const ex = new Set(ops.withPartners(d.base, [d.id]));
      next = ops.trim(d.base, d.id, d.edge, snapTime(d.t0 + dx / pps(), ex), ctx, d.ripple);
      break;
    }
    case "roll":
      next = ops.roll(d.base, d.a, d.b, snapTime(d.t0 + dx / pps(), new Set([d.a, d.b])), ctx);
      break;
    case "slip":
      next = ops.slip(d.base, d.id, (-dx / pps()) * d.speed, ctx);
      break;
    case "dissolve": {
      const len = d.fromCut ? Math.abs(dx) / pps() : d.d0 - dx / pps();
      next = ops.dissolve(d.base, d.b, Math.max(0, len), ctx);
      break;
    }
    case "marker":
      next = ops.setMarker(d.base, d.index, { at: snapTime(d.at0 + dx / pps()) });
      break;
  }
  dragNext = next;
  show(next);
}

function onUp(e: PointerEvent) {
  const d = drag;
  drag = null;
  setSnapLine(null);
  setMarquee(null);
  if (scroller?.hasPointerCapture(e.pointerId)) scroller.releasePointerCapture(e.pointerId);
  if (!d) return;
  if (d.kind === "scrub" || d.kind === "marquee") return;
  const next = dragNext;
  dragNext = null;
  if (!d.moved) {
    if (d.kind === "move" && d.plain) setSel(e.altKey ? [d.primary] : ops.withPartners(d.base, [d.primary]));
    if (d.kind === "marker") seekEdit(d.base.markers[d.index]?.at ?? ph());
    return;
  }
  if (next && next !== d.base) commit(next);
  else show(committed());
}
function cancelDrag() {
  drag = null;
  dragNext = null;
  setSnapLine(null);
  setMarquee(null);
  show(committed());
}

/* ------------------------------------------------------------ menus */

function itemMenu(e: MouseEvent, id: string) {
  const base = tl();
  if (!base) return;
  if (!sel().includes(id)) setSel(ops.withPartners(base, [id]));
  const f = ops.find(base, id);
  if (!f) return;
  const it = f.item;
  const inside = it.at + EPS < ph() && endOf(it) - EPS > ph();
  const prev = it.kind === "clip" ? ops.before(base, id) : null;
  const mate = ops.partner(base, it);
  const two = sel().map((x) => ops.find(base, x)?.item).filter((x): x is TlClip => x?.kind === "clip");
  const canLink = two.length === 2 && two.every((c) => !c.link) && ops.trackOf(base, two[0].id)!.kind !== ops.trackOf(base, two[1].id)!.kind;
  contextMenu(e, () => [
    { label: "Split at the playhead", accel: "S", icon: "split", run: splitHere, disabled: !inside },
    { label: "Delete", accel: "Delete", icon: "trash", run: () => deleteSel(false) },
    { label: "Ripple delete (close the gap)", accel: "Shift+Delete", run: () => deleteSel(true) },
    { sep: true },
    ...(it.kind === "clip" && prev
      ? it.transition_in
        ? [{ label: `Remove the dissolve (${secs(it.transition_in.duration)})`, run: () => commit(ops.dissolve(base, id, 0, ctx)) }]
        : [{ label: "Add a dissolve at its start", accel: "Ctrl+D", run: () => addDissolve(id, DEFAULT_DISSOLVE) }]
      : []),
    ...(it.kind === "clip" && f.track.kind === "audio" ? [{ label: it.muted ? "Unmute this clip" : "Mute this clip", icon: it.muted ? "vol" : "mute", run: () => commit(markHand(ops.setItem(base, id, { muted: !it.muted }), id, ["item.muted"])) }] : []),
    ...(mate ? [{ label: "Unlink picture and sound", run: () => commit(ops.setItem(ops.setItem(base, id, { link: null }), mate.id, { link: null })) }] : []),
    ...(canLink ? [{ label: "Link picture and sound", run: () => commit(ops.setItem(ops.setItem(base, two[0].id, { link: two[1].id }), two[1].id, { link: two[0].id })) }] : []),
  ]);
}
function transMenu(e: MouseEvent, bId: string) {
  const base = tl();
  if (!base) return;
  const most = ops.maxDissolve(base, bId, ctx);
  contextMenu(e, () => [
    { head: "Dissolve length" },
    ...[0.5, 1, 2].map((d) => ({ label: secs(d), disabled: d > most + EPS, run: () => commit(ops.dissolve(base, bId, d, ctx)) })),
    { sep: true },
    { label: "Remove the dissolve", run: () => commit(ops.dissolve(base, bId, 0, ctx)) },
  ]);
}
const MARKER_NAMES: Record<string, string> = { blue: "Blue", cyan: "Cyan", green: "Green", purple: "Purple", orange: "Orange", yellow: "Yellow" };
function markerMenu(e: MouseEvent, index: number) {
  const base = tl();
  const m = base?.markers[index];
  if (!base || !m) return;
  contextMenu(e, () => [
    { label: "Rename...", run: () => renameMarker(index, e.clientX, e.clientY) },
    { label: "Color", sub: () => ops.MARKER_COLORS.map((c) => ({ label: MARKER_NAMES[c], swatch: markerVar(c), checked: m.color === c, run: () => commit(ops.setMarker(base, index, { color: c })) })) },
    { sep: true },
    { label: "Delete marker", icon: "trash", run: () => commit(ops.removeMarker(base, index)) },
  ]);
}
function renameMarker(index: number, x: number, y: number) {
  const base = tl();
  const m = base?.markers[index];
  if (!base || !m) return;
  openOverlay({
    x,
    y,
    width: 260,
    render: () => (
      <div class="edname">
        <label>Marker name</label>
        <input
          value={m.name}
          ref={(el) => queueMicrotask(() => el.select())}
          onKeyDown={(ev) => {
            if (ev.key === "Enter") {
              const name = ev.currentTarget.value.trim();
              closeOverlay();
              if (name && name !== m.name) commit(ops.setMarker(committed()!, index, { name }));
            }
            if (ev.key === "Escape") closeOverlay();
          }}
        />
      </div>
    ),
  });
}
function renameTrack(id: string, x: number, y: number) {
  const tr = tl()?.tracks.find((t) => t.id === id);
  if (!tr) return;
  openOverlay({
    x,
    y,
    width: 260,
    render: () => (
      <div class="edname">
        <label>Track name</label>
        <input
          value={tr.name}
          maxLength={60}
          aria-label={`New name for ${tr.name}`}
          ref={(el) => queueMicrotask(() => el.select())}
          onKeyDown={(ev) => {
            if (ev.key === "Enter") {
              const name = ev.currentTarget.value.trim();
              closeOverlay();
              const base = committed();
              const now = base?.tracks.find((t) => t.id === id);
              if (base && now && name && name !== now.name) commit(ops.setTrack(base, id, { name }));
            }
            if (ev.key === "Escape") closeOverlay();
          }}
        />
        <Show when={tr.kind === "audio"}>
          <small>Stems are made by name: Dialogue, Music and Effects tracks each export as that stem.</small>
        </Show>
      </div>
    ),
  });
}
function headMenu(e: MouseEvent, tr: TlTrack) {
  const base = tl();
  if (!base) return;
  e.preventDefault();
  const last = base.tracks.filter((t) => t.kind === tr.kind).length < 2;
  contextMenu(e, () => [
    { label: `Rename ${tr.name}...`, run: () => renameTrack(tr.id, e.clientX, e.clientY) },
    { sep: true },
    { label: "Add a video track", icon: "plus", run: () => commit(ops.addTrack(base, "video")) },
    { label: "Add an audio track", icon: "plus", run: () => commit(ops.addTrack(base, "audio")) },
    { sep: true },
    { label: last ? `${tr.name} is the only ${tr.kind} track` : `Remove ${tr.name} and what is on it`, icon: "trash", disabled: last || tr.locked, run: () => commit(ops.removeTrack(base, tr.id)) },
  ]);
}

const IMPORTABLE = /\.(otio|fcpxml|xml|edl)$/i;
function importMenu(el: HTMLElement) {
  const path = ed.path ?? film.path;
  if (!path) return;
  void loadMade(path);
  const files = () =>
    [...new Set([...ed.exports, ...(made[path] ?? []).map((a) => a.path), ...(bins[path]?.index?.assets ?? []).map((a) => a.file)])].filter((f) => IMPORTABLE.test(f));
  menuAt(el, (): MenuItem[] =>
    files().length
      ? [{ head: "Open a timeline from another editor" }, ...files().map((f) => ({ label: f, icon: "file", run: () => void importEdit(f) })), { sep: true }, { label: "Show the film's folder", icon: "folder", run: () => void revealFilm() }]
      : [
          { still: true, label: "No .otio, .fcpxml, .xml or .edl file in this film yet. Put one in the film's folder (or export one), then import it here." },
          { label: "Show the film's folder", icon: "folder", run: () => void revealFilm() },
        ],
    { width: 380 },
  );
}
/** What a new edit is made from, in the words of the question asked before it replaces one. */
const NEW_FROM: Record<NewFrom, string> = { clips: "the film's clips", assets: "the film's videos, pictures and sound", empty: "nothing: one empty video track and one empty audio track" };
/** Start a new edit. With an edit already there it asks first (0.9.2): "New" used to replace it without a word. */
function startNew(from: NewFrom) {
  if (!committed()) return void createEdit(from);
  setConfirm({
    title: "Replace this edit?",
    text: `The edit you have now goes, and a new one starts from ${NEW_FROM[from]}.`,
    // The Edit panel's own Undo: the menu bar's Edit > Undo and a plain Ctrl+Z go to the film's script history.
    detail: "The Undo arrow in the Edit panel's toolbar brings the old edit back.",
    ok: "Replace the edit",
    working: "Starting the new edit…",
    run: () => createEdit(from),
  });
}
function newMenu(el: HTMLElement) {
  const has = !!committed();
  menuAt(
    el,
    () => [
      ...(has ? [{ head: "Replaces this edit, after asking" }] : []),
      { label: "From the film's clips", icon: "video", detail: "What the chat made, in order, with its sound", run: () => startNew("clips") },
      { label: "From the film's assets", icon: "folder", detail: "Every video, picture and sound you added to the film", run: () => startNew("assets") },
      { label: "Empty edit", icon: "plus", detail: "One video and one audio track", run: () => startNew("empty") },
    ],
    { width: 320 },
  );
}
function exportMenu(el: HTMLElement) {
  menuAt(el, () => [{ head: "Send to another editor (saved in the film's out folder)" }, ...EXPORTS.map((x) => ({ label: x.label, detail: x.note, run: () => void exportEdit(x.to) }))], { width: 360 });
}
/** A narrow dock's header keeps one More button: each row opens what its own button opens (Preview runs). */
function moreMenu(el: HTMLElement, withPreview: boolean) {
  const has = !!view.tl;
  menuAt(
    el,
    (): MenuItem[] => [
      ...(withPreview
        ? [{ label: previewStale() ? "Preview again" : "Preview", detail: "A quick 960 px render, played in the player", disabled: !has || !!ed.rendering, run: () => void renderEdit("preview") }]
        : []),
      { label: "Export video…", detail: "The finished edit as a video file, into the film's out folder", accel: "Ctrl+E", disabled: !has || !!ed.rendering, run: openExport },
      { label: "Send to another editor…", detail: "For DaVinci Resolve, Final Cut Pro or Premiere Pro", disabled: !has, run: () => exportMenu(el) },
      { label: "Open from another editor…", detail: ".otio, .fcpxml, .xml or .edl from the film's folder", disabled: !film.path, run: () => importMenu(el) },
      { label: "New edit…", detail: "From the film's clips or assets, or empty", disabled: !film.path, run: () => newMenu(el) },
    ],
    { width: 320 },
  );
}

/* ------------------------------------------------------------ drawing */

const EICONS: Record<string, string> = {
  pointer: '<path d="M6.5 3.8v15l4-3.8 2.6 5.8 2.4-1-2.6-5.8 5.4-.3z"/>',
  ripple: '<path d="M5 5h3v14H5"/><path d="M12 12h8M17 9l3 3-3 3"/>',
  roll: '<path d="M12 4v16"/><path d="M8 9l-3 3 3 3M16 9l3 3-3 3"/>',
  slip: '<rect x="7.5" y="6" width="9" height="12" rx="1"/><path d="M2.5 12h3M18.5 12h3M4 10.5 2.5 12 4 13.5M20 10.5l1.5 1.5-1.5 1.5"/>',
  split: '<path d="M12 3.5v17"/><rect x="3.5" y="7" width="5.5" height="10" rx="1"/><rect x="15" y="7" width="5.5" height="10" rx="1"/>',
  rdel: '<path d="M4 7h9M7 7V5h3v2M5.5 7l.7 11h5.2l.7-11"/><path d="M21 12h-5M18 9.5 15.5 12l2.5 2.5"/>',
  dissolve: '<path d="M4 6v12M20 6v12M4 6l16 12M4 18 20 6"/>',
  marker: '<path d="M7 4h10v10l-5 5-5-5z"/>',
  magnet: '<path d="M6 4h3.5v8a2.5 2.5 0 0 0 5 0V4H18v8a6 6 0 0 1-12 0z"/><path d="M6 8h3.5M14.5 8H18"/>',
  redo: '<path d="M16 5l4 4-4 4"/><path d="M20 9H10a5.5 5.5 0 0 0 0 11h5"/>',
  zin: '<circle cx="10.5" cy="10.5" r="6"/><path d="m15 15 5 5M8 10.5h5M10.5 8v5"/>',
  zout: '<circle cx="10.5" cy="10.5" r="6"/><path d="m15 15 5 5M8 10.5h5"/>',
  fit: '<path d="M3 12h18M7 8l-4 4 4 4M17 8l4 4-4 4"/>',
};
function EI(props: { n: string; s?: "s" | "xs" }) {
  return EICONS[props.n] ? <svg class={`i ${props.s ?? ""}`} viewBox="0 0 24 24" aria-hidden="true" innerHTML={EICONS[props.n]} /> : <I n={props.n} s={props.s} />;
}
function TB(props: { n: string; title: string; onClick: (e: MouseEvent) => void; disabled?: boolean; pressed?: boolean; label?: string }) {
  return (
    <button type="button" class="edtb" classList={{ on: !!props.pressed, lbl: !!props.label }} title={props.title} aria-label={props.title} aria-pressed={props.pressed} disabled={props.disabled} onClick={(e) => props.onClick(e)}>
      <EI n={props.n} s="s" />
      <Show when={props.label}>
        <span>{props.label}</span>
      </Show>
    </button>
  );
}

const markerVar = (c: string) => ({ blue: "--c4", cyan: "--c3", green: "--c2", purple: "--c5", orange: "--c1", yellow: "--rw-warning" })[c] ?? "--c1";

/** A ruler step that keeps labels about 90 px apart. */
function rulerStep(): { major: number; minor: number } {
  const f = 1 / fpsOf();
  const steps = [f, 2 * f, 5 * f, 10 * f, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1200];
  const major = steps.find((s) => s * pps() >= 90) ?? 1200;
  const minor = steps.slice().reverse().find((s) => s < major && s * pps() >= 9 && Math.abs(major / s - Math.round(major / s)) < 1e-6) ?? major;
  return { major, minor };
}
function rulerLabel(t: number, major: number): string {
  if (major < 1) return tc(view.tl, t).slice(3);
  const s = Math.round(t);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function Ruler() {
  const ticks = createMemo(() => {
    const { major, minor } = rulerStep();
    const [a, b] = range();
    const out: { t: number; major: boolean }[] = [];
    const n0 = Math.floor(a / minor);
    const n1 = Math.ceil(b / minor);
    for (let n = Math.max(0, n0); n <= n1 && out.length < 800; n++) {
      const t = n * minor;
      out.push({ t, major: Math.abs(t / major - Math.round(t / major)) < 1e-6 });
    }
    return { out, major };
  });
  return (
    <div class="edruler" style={{ width: `${contentW()}px` }}>
      <For each={ticks().out}>
        {(k) => (
          <span class="edtick" classList={{ mj: k.major }} style={{ left: `${k.t * pps()}px` }}>
            <Show when={k.major}>
              <b>{rulerLabel(k.t, ticks().major)}</b>
            </Show>
          </span>
        )}
      </For>
      <For each={view.tl?.markers ?? []}>
        {(m, i) => (
          <span
            class="edmk"
            data-marker={i()}
            style={{ left: `${m.at * pps()}px`, "--mk": `var(${markerVar(m.color)})` }}
            title={`${m.name} · ${tc(view.tl, m.at)}. Drag to move; double-click to rename; right-click for more.`}
            onDblClick={(e) => renameMarker(i(), e.clientX, e.clientY)}
            onContextMenu={(e) => markerMenu(e, i())}
          >
            <i />
            <Show when={pps() * 4 > 60}>
              <em>{m.name}</em>
            </Show>
          </span>
        )}
      </For>
      <u class="edphh" style={{ left: `${ph() * pps()}px` }} />
    </div>
  );
}

function Thumb(props: { source: string; t: number; left: number; width: number }) {
  let c: HTMLCanvasElement | undefined;
  let drawn: ImageBitmap | null | undefined;
  createEffect(() => {
    const bmp = film.path ? frameAt(ed.path ?? film.path, props.source, props.t) : null;
    if (c && bmp !== drawn) {
      paint(c, bmp);
      drawn = bmp;
    }
  });
  return <canvas ref={c} class="edth" style={{ left: `${props.left}px`, width: `${props.width}px` }} />;
}

function Filmstrip(props: { it: TlClip; x: number; w: number }) {
  const tw = (VH - 20) * (16 / 9);
  const idx = createMemo(() => {
    const [a, b] = [scrollX(), scrollX() + viewW() - HEAD];
    const k0 = Math.max(0, Math.floor((a - props.x) / tw));
    const k1 = Math.min(Math.ceil(props.w / tw) - 1, Math.floor((b - props.x) / tw));
    const out: number[] = [];
    for (let k = k0; k <= k1 && out.length < 40; k++) out.push(k);
    return out;
  });
  return (
    <div class="edstrip">
      <For each={idx()}>{(k) => <Thumb source={props.it.source} t={quant(props.it.in + ((k * tw) / pps()) * (props.it.speed || 1))} left={k * tw} width={Math.min(tw, props.w - k * tw)} />}</For>
    </div>
  );
}

/** The most waveform lines a clip draws whole; a wider clip draws the part on screen, in steps of WAVE_STEP lines. */
const WAVE_LINES = 6000;
const WAVE_STEP = 512;

/**
 * A clip's sound as thin vertical lines, one device pixel wide with a device pixel between them,
 * mirrored about a centre line two thirds down the lane, under the clip's name. Heights are on the
 * dB scale: full scale reaches 31% of the clip above and below the line (narration at about
 * -11 dBFS about four fifths of that), and the clip's volume raises or lowers it. 0.8.2 drew an
 * outline with linear height, so normal sound looked flat; 0.8.1 drew 3 px bars.
 * A clip wider than WAVE_LINES lines (zoomed in on a long one) draws the part on screen and half a
 * screen either side, so its path stays small; scrolling redraws it only every WAVE_STEP lines.
 */
function Wave(props: { it: TlClip; x: number; w: number }) {
  const cols = () => Math.max(1, Math.floor((props.w * dpr()) / 2));
  const part = createMemo<readonly [number, number]>(
    () => {
      const n = cols();
      if (n <= WAVE_LINES) return [0, n];
      const per = dpr() / 2;
      const a = (scrollX() - props.x) * per;
      const b = (scrollX() + viewW() - HEAD - props.x) * per;
      const m = (b - a) / 2;
      return [Math.max(0, Math.floor((a - m) / WAVE_STEP) * WAVE_STEP), Math.min(n, Math.ceil((b + m) / WAVE_STEP) * WAVE_STEP)];
    },
    [0, 0],
    { equals: (p, q) => p[0] === q[0] && p[1] === q[1] },
  );
  const shape = createMemo(() => {
    const lv = levelsOf(ed.path ?? film.path ?? "", props.it.source);
    const [a, b] = part();
    if (!lv || b <= a) return null;
    const k = dpr();
    return { d: waveLines(lv, props.it.in, props.it.out, cols(), a, b, props.it.muted ? -60 : props.it.volume_db, 66.7, 31), left: (a * 2) / k, w: (b - a) * 2, k };
  });
  return (
    <Show when={shape()}>
      {(s) => (
        <svg class="edwave" style={{ left: `${s().left}px`, width: `${s().w / s().k}px` }} viewBox={`0 0 ${s().w} 100`} preserveAspectRatio="none" aria-hidden="true">
          <path d={s().d} vector-effect="non-scaling-stroke" style={{ "stroke-width": `${1 / s().k}px` }} />
        </svg>
      )}
    </Show>
  );
}

function ItemView(props: { it: TlItem; track: TlTrack }) {
  const x = () => props.it.at * pps();
  const w = () => Math.max(3, dur(props.it) * pps());
  const on = () => sel().includes(props.it.id);
  const label = () => {
    const it = props.it;
    if (it.kind === "title") return it.text || "Title";
    return sourceName(it.source);
  };
  const meta = () => {
    const it = props.it;
    const bits: string[] = [];
    if (it.kind === "clip" && Math.abs((it.speed || 1) - 1) > EPS) bits.push(`${Math.round((it.speed || 1) * 100)}%`);
    if (it.kind === "clip" && it.volume_db && props.track.kind === "audio") bits.push(`${it.volume_db > 0 ? "+" : ""}${it.volume_db} dB`);
    if (it.kind === "clip" && it.muted) bits.push("muted");
    return bits.join(" · ");
  };
  const tip = () => {
    const it = props.it;
    const where = `${tc(view.tl, it.at)} to ${tc(view.tl, endOf(it))} (${secs(dur(it))})`;
    if (it.kind === "clip") return `${it.source}, ${secs(it.in)} to ${secs(it.out)} of the file. On the edit ${where}.`;
    if (it.kind === "title") return `Title "${it.text}". ${where}.`;
    return `Picture ${it.source}. ${where}.`;
  };
  const kindClass = () => (props.it.kind === "title" ? "k-ttl" : props.it.kind === "image" ? "k-img" : props.track.kind === "audio" ? "k-aud" : "k-vid");
  // A long item that starts left of the view keeps its name at the view's left edge.
  const labelPad = () => 6 + Math.max(0, Math.min(scrollX() - x(), w() - 120));
  return (
    <div
      class={`edit ${kindClass()}`}
      classList={{ on: on(), off: props.it.kind === "clip" && props.it.muted, narrow: w() < 24 }}
      data-item={props.it.id}
      role="button"
      aria-label={`${label()}, ${secs(dur(props.it))}`}
      aria-pressed={on()}
      title={tip()}
      style={{ left: `${x()}px`, width: `${w()}px` }}
      onContextMenu={(e) => itemMenu(e, props.it.id)}
      onDblClick={() => seekEdit(props.it.at)}
    >
      <Show when={props.it.kind === "clip" && props.track.kind === "video"}>
        <Filmstrip it={props.it as TlClip} x={x()} w={w()} />
      </Show>
      <Show when={props.it.kind === "clip" && props.track.kind === "audio"}>
        <Wave it={props.it as TlClip} x={x()} w={w()} />
      </Show>
      <span class="edlbl" style={{ "padding-left": `${labelPad()}px` }}>
        <Show when={props.it.kind !== "clip"}>
          <I n={props.it.kind === "title" ? "title" : "image"} s="xs" />
        </Show>
        <span class="ell">{label()}</span>
        <Show when={meta() && w() > 140}>
          <em>{meta()}</em>
        </Show>
      </span>
      <i class="ede s" data-edge="start" />
      <i class="ede e" data-edge="end" />
    </div>
  );
}

function Lane(props: { track: TlTrack }) {
  const shown = createMemo(() => {
    const [a, b] = range();
    return props.track.items.filter((i) => endOf(i) >= a && i.at <= b);
  });
  const cuts = createMemo(() => {
    const list = shown();
    const out: { a: TlItem; b: TlClip }[] = [];
    for (let i = 1; i < list.length; i++) {
      const a = list[i - 1];
      const b = list[i];
      if (a.kind === "clip" && b.kind === "clip" && b.at <= endOf(a) + EPS) out.push({ a, b });
    }
    return out;
  });
  return (
    <div
      class="edlane"
      classList={{ locked: props.track.locked, muted: props.track.muted, drop: dropOn() === props.track.id }}
      data-track={props.track.id}
      style={{ width: `${contentW()}px` }}
      onDragOver={(e) => {
        if (!e.dataTransfer?.types.includes(ASSET_DRAG) || props.track.locked) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = "copy";
        setDropOn(props.track.id);
      }}
      onDragLeave={() => dropOn() === props.track.id && setDropOn(null)}
      onDrop={(e) => {
        setDropOn(null);
        const raw = e.dataTransfer?.getData(ASSET_DRAG);
        const p = raw ? placedOf(raw) : null;
        const base = committed();
        if (!raw) return;
        e.preventDefault();
        if (!p || !base) return void tell("That file can't go on the timeline: only clips, pictures and sound can.");
        // On this track when it takes the file's kind (a video's sound goes on an audio track); else the first that fits.
        const kind = p.kind === "audio" ? "audio" : "video";
        const { tl, ids } = ops.placeSource(base, p, at(e).t, props.track.kind === kind ? props.track.id : undefined);
        commit(tl);
        setSel(ids);
      }}
    >
      <For each={shown()}>{(it) => <ItemView it={it} track={props.track} />}</For>
      <Show when={props.track.kind === "audio" && !props.track.items.length && !props.track.locked}>
        <button
          type="button"
          class="tbn sm edaddmusic"
          data-action="add-music-track"
          style={{ left: `${Math.max(0, scrollX()) + 8}px` }}
          title="Search free music (CC0 and CC BY, with its credit) or pick a file of your own; it goes on this track. Or drag a sound from Assets here."
          onPointerDown={(e) => e.stopPropagation()}
          onClick={() => addMusic(props.track.id)}
        >
          <I n="plus" s="xs" />
          Add music…
        </button>
      </Show>
      <For each={cuts()}>
        {(c) => (
          <Show
            when={c.b.transition_in}
            fallback={<span class="edcut" data-cut={c.b.id} style={{ left: `${c.b.at * pps()}px` }} title="Drag left or right to add a dissolve at this cut" />}
          >
            <span
              class="edtrans"
              data-trans={c.b.id}
              style={{ left: `${c.b.at * pps()}px`, width: `${Math.max(4, (endOf(c.a) - c.b.at) * pps())}px` }}
              title={`Dissolve, ${secs(c.b.transition_in!.duration)}. Drag to make it longer or shorter; right-click to remove it.`}
              onContextMenu={(e) => transMenu(e, c.b.id)}
            />
          </Show>
        )}
      </For>
    </div>
  );
}

function TrackHead(props: { track: TlTrack }) {
  const t = () => props.track;
  const video = () => t().kind === "video";
  const muteTip = () => (video() ? (t().muted ? `Show ${t().name} in the render` : `Hide ${t().name} in the render`) : t().muted ? `Unmute ${t().name}` : `Mute ${t().name}`);
  const lockTip = () => (t().locked ? `Unlock ${t().name}` : `Lock ${t().name}: nothing on it can change`);
  const toggle = (patch: Partial<Pick<TlTrack, "muted" | "locked">>) => {
    const base = committed();
    if (base) commit(ops.setTrack(base, t().id, patch));
  };
  return (
    <div class="edhead" onContextMenu={(e) => headMenu(e, t())} title={`${t().name}: double-click the name to rename it, right-click to add or remove tracks`}>
      <b onDblClick={(e) => renameTrack(t().id, e.clientX, e.clientY)}>{t().name}</b>
      <span class="grow" />
      <button
        type="button"
        class="edtg"
        classList={{ off: t().muted }}
        title={muteTip()}
        aria-label={muteTip()}
        aria-pressed={t().muted}
        onClick={() => toggle({ muted: !t().muted })}
      >
        <I n={video() ? (t().muted ? "eyeoff" : "eye") : t().muted ? "mute" : "vol"} s="s" />
      </button>
      <button type="button" class="edtg" classList={{ on: t().locked }} title={lockTip()} aria-label={lockTip()} aria-pressed={t().locked} onClick={() => toggle({ locked: !t().locked })}>
        <I n={t().locked ? "lock" : "unlock"} s="s" />
      </button>
    </div>
  );
}

/* ------------------------------------------------------------ inspector */

const POS: [string, string][] = [
  ["tl", "Top left"],
  ["tc", "Top center"],
  ["tr", "Top right"],
  ["ml", "Middle left"],
  ["mc", "Center"],
  ["mr", "Middle right"],
  ["bl", "Bottom left"],
  ["bc", "Bottom center"],
  ["br", "Bottom right"],
];
const SPEEDS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 4];
/** A video clip's box (x, y, w, h in the edit's pixels, as a picture's): full frame, or a corner like the Recorder puts a camera in. */
const BOX_CORNERS: [string, string][] = [
  ["full", "Full frame"],
  ["tl", "Top left"],
  ["tr", "Top right"],
  ["bl", "Bottom left"],
  ["br", "Bottom right"],
];
const BOX_SIZES = [0.15, 0.2, 0.25, 0.33, 0.5, 0.75];
/** The corner a box sits in (the Recorder's margin: 4% of the height), "full" with none, "custom" elsewhere. */
function boxPlace(c: TlClip): string {
  const tl = view.tl;
  if (!tl || c.w == null || c.h == null) return "full";
  return BOX_CORNERS.slice(1).find(([k]) => {
    const at = cornerAt(k, c.w!, c.h!);
    return Math.abs(at.x - (c.x ?? 0)) <= 1 && Math.abs(at.y - (c.y ?? 0)) <= 1;
  })?.[0] ?? "custom";
}
function cornerAt(corner: string, w: number, h: number) {
  const tl = view.tl!;
  const m = Math.round(tl.height * 0.04);
  return { x: Math.max(0, corner.endsWith("l") ? m : tl.width - w - m), y: Math.max(0, corner.startsWith("t") ? m : tl.height - h - m) };
}
function placeBox(c: TlClip, corner: string) {
  const tl = view.tl;
  if (!tl) return;
  if (corner === "full") return patch(c.id, { x: undefined, y: undefined, w: undefined, h: undefined });
  const w = c.w ?? Math.round(tl.width * 0.25);
  const h = c.h ?? Math.round(w * (9 / 16));
  patch(c.id, { ...cornerAt(corner, w, h), w, h });
}
function sizeBox(c: TlClip, part: number) {
  const tl = view.tl;
  if (!tl || c.w == null || c.h == null) return;
  const w = Math.round(tl.width * part);
  const h = Math.min(tl.height, Math.round(w * (c.h / c.w)));
  const corner = boxPlace(c);
  // A box in a corner stays in it; one put elsewhere keeps its middle.
  const at = corner !== "custom" ? cornerAt(corner, w, h) : { x: Math.round((c.x ?? 0) + c.w / 2 - w / 2), y: Math.round((c.y ?? 0) + c.h / 2 - h / 2) };
  patch(c.id, { x: Math.max(0, Math.min(tl.width - w, at.x)), y: Math.max(0, Math.min(tl.height - h, at.y)), w, h });
}

/** An inspector change: the fields it changed are listed as set by hand on the item (state/byhand.ts). */
function patch(id: string, p: Record<string, unknown>) {
  const base = committed();
  const was = base && (ops.find(base, id)?.item as unknown as Record<string, unknown> | undefined);
  if (!base || !was) return;
  const paths = Object.keys(p).filter((k) => JSON.stringify(was[k]) !== JSON.stringify(p[k])).map((k) => `item.${k}`);
  const next = ops.setItem(base, id, p);
  commit(next === base ? next : markHand(next, id, paths));
}
function setSpeed(id: string, s: number) {
  const base = committed();
  const f = base && ops.find(base, id);
  if (!base || !f || f.item.kind !== "clip") return;
  let next = base;
  for (const c of [f.item, ops.partner(base, f.item)].filter((x): x is TlClip => !!x && Math.abs(x.at - f.item.at) < EPS)) {
    const tr = ops.trackOf(next, c.id)!;
    const i = tr.items.findIndex((x) => x.id === c.id);
    const after = tr.items[i + 1];
    let out = c.out;
    if (after && c.at + (out - c.in) / s > after.at + EPS) out = c.in + (after.at - c.at) * s;
    const was = c.speed || 1;
    next = ops.setItem(next, c.id, { speed: s, out });
    // A speed that would run into the next clip trims the end: both are the user's one change, so
    // the chat's write can't take one back without the other.
    const paths = [...(was !== s ? ["item.speed"] : []), ...(Math.abs(out - c.out) > EPS ? ["item.out"] : [])];
    if (paths.length) next = markHand(next, c.id, paths);
  }
  commit(next);
}
/**
 * "Use the original": the clip, and its linked sound or picture when it plays the same file, play
 * the file the chat made this one from again. Set by hand, so the chat doesn't swap it back unasked.
 */
function useOriginal(id: string, m: Made) {
  const base = committed();
  const f = base && ops.find(base, id);
  if (!base || !f || f.item.kind !== "clip") return;
  const was = f.item.source;
  let next = base;
  for (const c of [f.item, ops.partner(base, f.item)].filter((x): x is TlClip => !!x && x.source === was)) {
    next = markHand(ops.setItem(next, c.id, { source: m.from }), c.id, ["item.source"]);
  }
  commit(next);
}
/** An inspector field; with `pin`, a pin shows while the item's value is set by hand. */
function Field(props: { label: string; children: JSX.Element; wide?: boolean; pin?: [TlItem, string] }) {
  return (
    <label class="edf" classList={{ wide: props.wide }}>
      <span>{props.label}</span>
      {props.children}
      <Show when={props.pin}>{(p) => <ItemPin item={p()[0]} path={p()[1]} />}</Show>
    </label>
  );
}
function Inspector() {
  const item = createMemo(() => {
    const ids = sel();
    if (ids.length !== 1 || !view.tl) return null;
    return ops.find(view.tl, ids[0])?.item ?? null;
  });
  const many = () => sel().length > 1;
  // The selected clip's file, when the film's chat made it from an original (timeline_made).
  const [chatMade, setChatMade] = createSignal<{ source: string; m: Made } | null>(null);
  let asked = 0;
  createEffect(
    on(
      () => [ed.path, item()?.kind === "clip" ? (item() as TlClip).source : null, edVersion()] as const,
      ([path, source]) => {
        const n = ++asked;
        if (!path || !source) return setChatMade(null);
        tlApi.made(path, source).then(
          (m) => n === asked && setChatMade(m ? { source, m } : null),
          () => n === asked && setChatMade(null),
        );
      },
    ),
  );
  const madeOf = (c: TlClip) => {
    const x = chatMade();
    return x && x.source === c.source ? x.m : null;
  };
  let titleField: HTMLInputElement | undefined;
  createEffect(on(focusTitle, (n) => n && queueMicrotask(() => titleField?.select())));
  // What the app kept of the user's: the items' fields here, and the clips' look and sound while their docks are closed.
  const keptHere = () => ["item" as const, ...(isOpen("look") ? [] : ["pic" as const]), ...(isOpen("mixer") ? [] : ["snd" as const])];
  return (
    <div class="edins">
      <Show when={item()} fallback={<span class="faint">{many() ? `${sel().length} items selected. Drag to move them together; Delete removes them.` : "Select a clip, title or picture to change it here."}</span>}>
        {(it) => (
          <>
            <Show when={it().kind === "clip" ? (it() as TlClip) : null}>
              {(c) => (
                <>
                  <span class="edsrc ell" title={c().source}>
                    <I n={ops.trackOf(view.tl!, c().id)?.kind === "audio" ? "sound" : "video"} s="s" />
                    {sourceName(c().source)}
                  </span>
                  <ItemPin item={c()} path="item.source" />
                  <Show when={madeOf(c())}>
                    {(m) => (
                      <span class="edmade" title={`${m().from}: ${m().what}`}>
                        <span class="ell">
                          Made by the chat from {baseName(m().from)}: {m().what}
                        </span>
                        <button type="button" class="tbn ol sm" onClick={() => useOriginal(c().id, m())}>
                          Use the original
                        </button>
                      </span>
                    )}
                  </Show>
                  <span class="edro num" title="The part of the file used">
                    {secs(c().in)} to {secs(c().out)}
                  </span>
                  <span class="edro num">{secs(dur(c()))}</span>
                  <Field label="Speed" pin={[c(), "item.speed"]}>
                    <select value={String(c().speed || 1)} onChange={(e) => setSpeed(c().id, Number(e.currentTarget.value))}>
                      <For each={SPEEDS}>{(s) => <option value={String(s)}>{Math.round(s * 100)}%</option>}</For>
                    </select>
                  </Field>
                  <Show when={ops.trackOf(view.tl!, c().id)?.kind === "video"}>
                    <Field label="Place" pin={[c(), "item.x"]}>
                      <select value={boxPlace(c())} onChange={(e) => placeBox(c(), e.currentTarget.value)}>
                        <For each={BOX_CORNERS}>{([k, name]) => <option value={k}>{name}</option>}</For>
                        <Show when={boxPlace(c()) === "custom"}>
                          <option value="custom">Where it was put</option>
                        </Show>
                      </select>
                    </Field>
                    <Show when={c().w != null}>
                      <Field label="Size" pin={[c(), "item.w"]}>
                        <select value={String(BOX_SIZES.reduce((a, b) => (Math.abs(b - c().w! / view.tl!.width) < Math.abs(a - c().w! / view.tl!.width) ? b : a)))} onChange={(e) => sizeBox(c(), Number(e.currentTarget.value))}>
                          <For each={BOX_SIZES}>{(p) => <option value={String(p)}>{Math.round(p * 100)}% wide</option>}</For>
                        </select>
                      </Field>
                    </Show>
                  </Show>
                  <Show when={ops.trackOf(view.tl!, c().id)?.kind === "audio"}>
                    <Field label="Volume" pin={[c(), "item.volume_db"]}>
                      <input class="num" type="number" step="1" min="-60" max="12" value={c().volume_db} onChange={(e) => patch(c().id, { volume_db: Math.max(-60, Math.min(12, Number(e.currentTarget.value) || 0)) })} />
                      <i>dB</i>
                    </Field>
                    <button type="button" class="tbn ol sm" onClick={() => patch(c().id, { muted: !c().muted })}>
                      {c().muted ? "Unmute" : "Mute"}
                    </button>
                    <ItemPin item={c()} path="item.muted" />
                  </Show>
                  <Show when={c().transition_in}>
                    {(tr) => (
                      <span class="edro">
                        Dissolve in {secs(tr().duration)}
                        <button type="button" class="tbn sm" onClick={() => commit(ops.dissolve(committed()!, c().id, 0, ctx))}>
                          Remove
                        </button>
                      </span>
                    )}
                  </Show>
                </>
              )}
            </Show>
            <Show when={it().kind === "title" ? (it() as Extract<TlItem, { kind: "title" }>) : null}>
              {(t) => (
                <>
                  <Field label="Text" wide pin={[t(), "item.text"]}>
                    <input ref={titleField} value={t().text} onChange={(e) => patch(t().id, { text: e.currentTarget.value })} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
                  </Field>
                  <Field label="Second line" wide pin={[t(), "item.sub"]}>
                    <input value={t().sub} placeholder="Optional" onChange={(e) => patch(t().id, { sub: e.currentTarget.value })} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
                  </Field>
                  <Field label="Style" pin={[t(), "item.style"]}>
                    <select value={t().style} onChange={(e) => patch(t().id, { style: e.currentTarget.value })}>
                      <option value="title">Title</option>
                      <option value="lower">Lower third</option>
                      <option value="text">Text</option>
                    </select>
                  </Field>
                  <Field label="Place" pin={[t(), "item.pos"]}>
                    <select value={t().pos} onChange={(e) => patch(t().id, { pos: e.currentTarget.value })}>
                      <For each={POS}>{([v, l]) => <option value={v}>{l}</option>}</For>
                    </select>
                  </Field>
                  <Field label="Animation" pin={[t(), "item.anim"]}>
                    <select value={t().anim} onChange={(e) => patch(t().id, { anim: e.currentTarget.value })}>
                      <option value="none">None</option>
                      <option value="fade">Fade</option>
                      <option value="slide">Slide</option>
                    </select>
                  </Field>
                </>
              )}
            </Show>
            <Show when={it().kind === "image" ? (it() as Extract<TlItem, { kind: "image" }>) : null}>
              {(m) => (
                <>
                  <span class="edsrc ell" title={m().source}>
                    <I n="image" s="s" />
                    {baseName(m().source)}
                  </span>
                  <Field label="Opacity" pin={[m(), "item.opacity"]}>
                    <input class="num" type="number" min="0" max="100" step="5" value={Math.round(m().opacity * 100)} onChange={(e) => patch(m().id, { opacity: Math.max(0, Math.min(100, Number(e.currentTarget.value) || 0)) / 100 })} />
                    <i>%</i>
                  </Field>
                </>
              )}
            </Show>
            <Show when={it().kind !== "clip"}>
              <Field label="Length" pin={[it(), "item.duration"]}>
                <input
                  class="num"
                  type="number"
                  min="0.1"
                  step="0.5"
                  value={Number(dur(it()).toFixed(2))}
                  onChange={(e) => {
                    const base = committed()!;
                    const v = Math.max(0.1, Number(e.currentTarget.value) || dur(it()));
                    const next = ops.trim(base, it().id, "end", it().at + v, ctx);
                    commit(next === base ? next : markHand(next, it().id, ["item.duration"]));
                  }}
                />
                <i>s</i>
              </Field>
            </Show>
          </>
        )}
      </Show>
      <KeptNote part={keptHere()} />
    </div>
  );
}

/**
 * The header's buttons fold into More a step at a time while the panel's bar has no room for them
 * (data-fold 1: Send to and Open from another editor and New; 2: Export video too; 3: Preview too).
 * edit.css folds them at set widths for the usual header; this also fits a longer one (the AI switch
 * beside them, a render's percent), measured when the panel's width or the header's words change.
 */
function foldToFit(row: HTMLElement) {
  const bar = row.closest<HTMLElement>(".dh");
  if (!bar) return;
  // scrollWidth is rounded: a control that spills past the bar by under a pixel counts too (0.9.1: the
  // Maximize button left the close button half a pixel past the edge at some widths).
  const fits = () => {
    if (bar.scrollWidth > bar.clientWidth + 1) return false;
    const edge = Math.min(bar.getBoundingClientRect().right, bar.closest(".dock")?.getBoundingClientRect().right ?? Infinity) + 0.25;
    for (const b of bar.querySelectorAll("button")) {
      const r = b.getBoundingClientRect();
      if (r.width && r.right > edge) return false;
    }
    return true;
  };
  const fit = () => {
    for (let n = 0; n <= 3; n++) {
      row.dataset.fold = String(n);
      if (fits()) break;
    }
  };
  fit();
  const size = new ResizeObserver(fit);
  size.observe(bar);
  const words = new MutationObserver(fit);
  words.observe(bar, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ["aria-pressed", "class"] });
  onCleanup(() => (size.disconnect(), words.disconnect()));
}

/* ------------------------------------------------------------ the dock */

function Empty() {
  return (
    <div class="edempty">
      <Show
        when={film.path}
        fallback={<p>Open a film to edit it.</p>}
      >
        <Show when={!ed.loading} fallback={<p>Reading the film's edit…</p>}>
          <p>
            <b>This film has no edit yet.</b> Add your footage, or start one from what is already in the film; the chat can edit it too.
          </p>
          <div class="edemptyb">
            <button type="button" class="pbn" title={addMediaTip()} onClick={() => void addMedia({ startEdit: true })}>
              <I n="plus" s="s" />
              Add media…
            </button>
            <button type="button" class="tbn ol" onClick={() => void createEdit("clips")}>
              <I n="video" s="s" />
              New edit from the film's clips
            </button>
            <button type="button" class="tbn ol" onClick={() => void createEdit("assets")}>
              From its assets
            </button>
            <button type="button" class="tbn ol" onClick={() => void createEdit("empty")}>
              Empty edit
            </button>
            <button type="button" class="tbn ol" onClick={(e) => importMenu(e.currentTarget)}>
              Open from another editor…
            </button>
          </div>
        </Show>
      </Show>
    </div>
  );
}

function Toolbar() {
  const has = () => !!view.tl;
  return (
    <div class="edbar" role="toolbar" aria-label="Edit tools">
      <div class="edseg" role="group" aria-label="Tools">
        <For each={TOOLS}>{(t) => <TB n={t.icon} title={t.tip} pressed={tool() === t.id} disabled={!has()} onClick={() => setTool(t.id)} />}</For>
      </div>
      <span class="edsep" />
      <TB n="split" title="Split at the playhead (S): the selected clips, or everything under the playhead" disabled={!has()} onClick={splitHere} />
      <TB n="trash" title="Delete the selection (Delete)" disabled={!has() || !sel().length} onClick={() => deleteSel(false)} />
      <Show
        when={!compact()}
        fallback={
          <button
            type="button"
            class="edtb edtmore"
            title="More tools: ripple delete, add a dissolve, add a marker"
            aria-label="More tools: ripple delete, add a dissolve, add a marker"
            aria-haspopup="menu"
            disabled={!has()}
            onClick={(e) =>
              menuAt(e.currentTarget, (): MenuItem[] => [
                { label: "Ripple delete: delete and close the gap", accel: "Shift+Delete", disabled: !sel().length, run: () => deleteSel(true) },
                { label: "Add a dissolve at the nearest cut", accel: "Ctrl+D", run: dissolveHere },
                { label: "Add a marker at the playhead", accel: "M", run: markerHere },
              ], { width: 400 })
            }
          >
            <I n="more" s="s" />
          </button>
        }
      >
        <TB n="rdel" title="Ripple delete (Shift+Delete): delete and close the gap" disabled={!has() || !sel().length} onClick={() => deleteSel(true)} />
        <TB n="dissolve" title="Add a dissolve at the cut nearest the playhead (Ctrl+D)" disabled={!has()} onClick={dissolveHere} />
        <TB n="marker" title="Add a marker at the playhead (M)" disabled={!has()} onClick={markerHere} />
      </Show>
      <span class="edsep" />
      <TB n="undo" title="Undo (Ctrl+Z): the newest change to the edit, yours or the chat's" disabled={!has() || !ed.canUndo} onClick={undoSaying} />
      <TB n="redo" title="Redo (Ctrl+Y)" disabled={!has() || !canRedo()} onClick={redoSaying} />
      <TB n="magnet" title={snapOn() ? "Snapping is on: edges stick to the playhead, other edges and markers. Click to turn it off." : "Snapping is off. Click to turn it on."} pressed={snapOn()} disabled={!has()} onClick={() => setSnapOn((s) => !s)} />
      <span class="grow" />
      <TB n="zout" title="Zoom out (-)" disabled={!has()} onClick={() => zoomBy(1 / 1.5)} />
      <TB n="zin" title="Zoom in (=)" disabled={!has()} onClick={() => zoomBy(1.5)} />
      <TB n="fit" title="Fit the whole edit (\)" disabled={!has()} onClick={fit} />
    </div>
  );
}


/**
 * The dock header's buttons: preview, export video, send to and open from another editor, and a new edit.
 * In a narrow dock (edit.css's container queries) all but Preview fold into More, then Preview too.
 */
function HeadButtons() {
  const has = () => !!view.tl;
  let preview: HTMLButtonElement | undefined;
  let row: HTMLDivElement | undefined;
  onMount(() => foldToFit(row!));
  return (
    <div class="edhb" ref={row} onDblClick={(e) => e.stopPropagation()}>
      <button
        type="button"
        ref={preview}
        class="tbn ol edrb edprev"
        disabled={!has() || !!ed.rendering}
        title="Render a quick 960 px preview of the edit and play it in the player"
        onClick={() => void renderEdit("preview")}
      >
        <I n="play" s="xs" />
        <span>{ed.rendering === "preview" ? `Rendering ${Math.round(ed.pct)}%` : previewStale() ? "Preview again" : "Preview"}</span>
      </button>
      <button type="button" class="tbn ol edrb edfold" disabled={!has() || !!ed.rendering} title="Export the finished edit as a video file: format, where it's saved, Start (Ctrl+E)" onClick={openExport}>
        <span>{ed.rendering === "final" ? `Rendering ${Math.round(ed.pct)}%` : "Export video"}</span>
      </button>
      <button type="button" class="tbn ol edrb edfold2" disabled={!has()} title="Send the edit to DaVinci Resolve, Final Cut Pro or Premiere Pro (OTIO, FCPXML, XML or EDL)" onClick={(e) => exportMenu(e.currentTarget)}>
        <span>Send to another editor</span>
        <I n="cd" s="xs" />
      </button>
      <button type="button" class="tbn ol edrb edfold2" disabled={!film.path} title="Open a timeline from another editor (.otio, .fcpxml, .xml or .edl in the film's folder)" onClick={(e) => importMenu(e.currentTarget)}>
        <span>Open from another editor</span>
        <I n="cd" s="xs" />
      </button>
      <button type="button" class="tbn ol edrb edfold2" disabled={!film.path} title="Start a new edit from the film's clips or assets, or an empty one. If the film has an edit already, Reelwright asks before replacing it." data-new-edit onClick={(e) => newMenu(e.currentTarget)}>
        <span>New edit</span>
        <I n="cd" s="xs" />
      </button>
      <button
        type="button"
        class="tbn ol edrb edmore"
        disabled={!film.path}
        title="Export video, send to or open from another editor, or start a new edit"
        onClick={(e) => moreMenu(e.currentTarget, !preview?.checkVisibility())}
      >
        <span>More</span>
        <I n="cd" s="xs" />
      </button>
      <FirstPass />
    </div>
  );
}

function Body() {
  let root: HTMLDivElement | undefined;
  let fitted: string | null = null;
  // A newly loaded edit in a short band opens with the line between its video and its audio tracks in view
  // (0.9.2): when the tracks don't all fit, the first audio track is whole and the top of the next one shows,
  // rather than video tracks alone. Once for each edit, when its tracks have their heights; the user's own
  // scrolling after that is left alone, and a band with room for every track doesn't scroll at all.
  let opened = true;
  let openFrame = 0;
  let waited = false;
  const openAtSound = () => {
    cancelAnimationFrame(openFrame);
    openFrame = requestAnimationFrame(() => {
      if (!opened && !waited) {
        // One more frame: the band has its height (Studio.tsx measures it after the edit arrives) and the tracks theirs.
        waited = true;
        return openAtSound();
      }
      waited = false;
      if (opened || !scroller || !scroller.clientHeight) return;
      opened = true;
      const list = tracks();
      const a = list.findIndex((t) => t.kind === "audio");
      if (a < 1 || !compact() || scroller.scrollHeight <= scroller.clientHeight + 1) return;
      // The first audio track whole, and the top of what is under it (SOUND_PEEK: a glimpse is enough, so no more
      // than that is scrolled and the video tracks above stay whole when they fit); the first video track stays when it all fits.
      const want = rowTop(a) + hOf(list[a]) + (a + 1 < list.length ? SOUND_PEEK : 0);
      scroller.scrollTop = Math.max(0, Math.min(rowTop(a) - RULER(), want - scroller.clientHeight));
    });
  };
  onCleanup(() => cancelAnimationFrame(openFrame));
  // New tracks start scrolled to the start, whatever the last ones showed.
  setScrollX(0);
  onMount(() => {
    syncView();
    const ro = new ResizeObserver(() => scroller && setViewW(scroller.clientWidth));
    if (scroller) ro.observe(scroller);
    onCleanup(() => ro.disconnect());
  });
  // A narrower edit or a zoom out can pull the scroll position in without a scroll event: read it back.
  // An edit made shorter (the chat wrote it, Undo, a change by hand) while the view was all past its
  // new end would show nothing: its end comes into view instead. A view still on the edit stays.
  let lastT = totalT();
  createEffect(
    on(
      contentW,
      () => {
        const t = totalT();
        const shorter = t < lastT;
        lastT = t;
        if (scroller && shorter && scrollX() >= t * pps()) scroller.scrollLeft = Math.max(0, t * pps() - (viewW() - HEAD) * 0.9);
        syncView();
      },
      { defer: true },
    ),
  );
  // A newly loaded edit fits the view once.
  createEffect(
    on(
      () => [ed.path, !!view.tl] as const,
      ([path, has]) => {
        if (has && path && fitted !== path) {
          fitted = path;
          const back = editPlace.waiting.get(path);
          editPlace.waiting.delete(path);
          queueMicrotask(back ? () => putBack(back) : fit);
          opened = false;
          openAtSound();
        }
      },
    ),
  );
  // While playing, the view follows the playhead, up to the edit's end: a longer version's preview
  // still playing after the chat shortened the edit doesn't take the view past the clips.
  createEffect(() => {
    const x = Math.min(ph(), totalT()) * pps();
    if (!scroller || !isPlaying()) return;
    const w = viewW() - HEAD;
    if (x < scrollX() || x > scrollX() + w - 20) scroller.scrollLeft = Math.max(0, x - w * 0.1);
  });
  // The player shows this edit's preview: one playhead, so the edit's follows the player's, up to the
  // edit's end. A preview of a longer version still playing (the chat shortened the edit) doesn't take
  // it past the end; one of a shorter version, held at its last frame because the playhead was put
  // past it here, doesn't pull it back.
  createEffect(() => {
    if (playerOnEdit()) {
      const t = Math.min(film.playhead, totalT());
      const held = heldPastPreview() && film.playhead >= film.total - 1e-3;
      if (Math.abs(t - ph()) > 1e-3 && !held) seekEditQuiet(t);
    }
  });
  // The source lengths the asset index knows.
  createEffect(() => {
    const p = ed.path;
    if (!p) return;
    if (!bins[p]?.index) void loadAssets(p);
    for (const a of bins[p]?.index?.assets ?? []) knowLength(p, a.file, a.duration_ms ? a.duration_ms / 1000 : null);
  });
  // Another film's edit, a change to this one (by the chat or by hand) or a fresh look at the assets
  // folder can come with a file replaced under the same name: the sounds drawn are checked again.
  createEffect(on(() => [ed.path, ed.revision, bins[ed.path ?? ""]?.index], () => lookAgain(), { defer: true }));
  let scrollRaf = 0;
  const onScroll = () => {
    cancelAnimationFrame(scrollRaf);
    scrollRaf = requestAnimationFrame(() => scroller && setScrollX(scroller.scrollLeft));
  };
  const onWheel = (e: WheelEvent) => {
    if (!e.ctrlKey || !scroller) return;
    e.preventDefault();
    const r = scroller.getBoundingClientRect();
    const ax = e.clientX - r.left - HEAD;
    zoomTo(pps() * (e.deltaY < 0 ? 1.25 : 0.8), (scrollX() + ax) / pps(), ax);
  };
  return (
    <div class="edtl" classList={{ [`tool-${tool()}`]: true }} tabIndex={0} ref={root} aria-label="The edit's tracks">
      <div class="edscroll" ref={scroller} onScroll={onScroll} onWheel={onWheel} onPointerDown={onDown} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={cancelDrag}>
        <div class="edcontent" style={{ width: `${HEAD + contentW()}px`, height: `${contentH()}px` }}>
          <div class="edrrow">
            <div class="edcorner" title={isPlaying() ? "Playing" : playerOnEdit() ? "The playhead. The player shows this edit's preview." : "The playhead. Preview renders the edit and plays it in the player."}>
              <span class="num">{tc(view.tl, ph())}</span>
            </div>
            <Ruler />
          </div>
          <For each={tracks()}>
            {(t) => (
              <div class="edrow" classList={{ first: t === tracks().find((x) => x.kind === "audio") }} style={{ height: `${hOf(t)}px` }}>
                <TrackHead track={t} />
                <Lane track={t} />
              </div>
            )}
          </For>
          <div class="edadd">
            <button type="button" class="tbn sm" title="Add an empty video track above the others: for a picture, a title or a second camera over the main one" onClick={() => commit(ops.addTrack(committed()!, "video"))}>
              <I n="plus" s="xs" />
              Video track
            </button>
            <button type="button" class="tbn sm" title="Add an empty audio track below the others: for music, a voice or a sound effect" onClick={() => commit(ops.addTrack(committed()!, "audio"))}>
              <I n="plus" s="xs" />
              Audio track
            </button>
          </div>
          <u class="edph" style={{ left: `${HEAD + ph() * pps()}px`, height: `${tracksH()}px` }} />
          <Show when={snapLine() !== null}>
            <u class="edsnap" style={{ left: `${HEAD + snapLine()! * pps()}px`, height: `${tracksH()}px` }} />
          </Show>
          <Show when={marquee()}>
            {(m) => (
              <u
                class="edmarq"
                style={{ left: `${Math.min(m().x0, m().x1)}px`, top: `${Math.min(m().y0, m().y1)}px`, width: `${Math.abs(m().x1 - m().x0)}px`, height: `${Math.abs(m().y1 - m().y0)}px` }}
              />
            )}
          </Show>
        </div>
      </div>
    </div>
  );
}
/** Follow the player without seeking it back (the player leads here). */
function seekEditQuiet(t: number) {
  batch(() => {
    ownPlay(0);
    setPh(t);
  });
}

export function EditDock() {
  // The timeline's own height decides whether it is drawn compact (sizeFor); read again when its tracks change.
  let edEl: HTMLDivElement | undefined;
  const size = new ResizeObserver(() => sizeFor(edEl?.clientHeight ?? 0));
  const watchSize = (el: HTMLDivElement) => {
    edEl = el;
    size.observe(el);
  };
  createEffect(() => {
    tracks();
    sizeFor(edEl?.clientHeight ?? 0);
  });
  onCleanup(() => size.disconnect());
  const clips = () => (view.tl ? view.tl.tracks.reduce((a, t) => a + t.items.length, 0) : 0);
  const sub = () => {
    if (!view.tl) return film.path ? film.name : "";
    const bits = [`${plural(clips(), "item")}`, tc(view.tl, totalT())];
    if (ed.saving) bits.push("saving");
    return bits.join(" · ");
  };
  return (
    <div class="editband" classList={{ folded: isCollapsed("edit") }}>
      <DockFrame id="edit" sub={sub()} head={<HeadButtons />}>
        <div class="ed" classList={{ compact: compact() }} ref={watchSize} onKeyDown={onKey}>
          <Toolbar />
          <Show when={ed.note || ed.rendering}>
            <div class="ednote" role="status">
              <Show when={ed.rendering}>
                <span class="edprog">
                  <i style={{ width: `${Math.round(ed.pct)}%` }} />
                </span>
                <span>{ed.rendering === "preview" ? "Rendering a preview of the edit" : "Rendering the edit"} · {Math.round(ed.pct)}%</span>
              </Show>
              <Show when={!ed.rendering && ed.note}>
                <span class="grow" title={madeNow() ? wholePath(madeNow()!.film, madeNow()!.rel) : undefined}>{ed.note}</span>
                <Show when={madeNow()} keyed>
                  {(m) => (
                    <>
                      <Show when={m.video}>
                        <button type="button" class="edact" data-made="play" title={`Play ${wholePath(m.film, m.rel)}`} onClick={() => void playFileOf(m.film, m.rel)}>
                          <I n="play" s="xs" />
                          Play
                        </button>
                      </Show>
                      <button type="button" class="edact" data-made="show" title={`Show ${wholePath(m.film, m.rel)} in its folder`} onClick={() => void revealFile(m.film, m.rel)}>
                        <I n="folder" s="xs" />
                        Show in folder
                      </button>
                    </>
                  )}
                </Show>
                <button type="button" class="edx" title="Dismiss" onClick={() => say(null)}>
                  <I n="x" s="xs" />
                </button>
              </Show>
            </div>
          </Show>
          <Show when={view.tl} fallback={<Empty />}>
            <Body />
            <Inspector />
          </Show>
        </div>
      </DockFrame>
    </div>
  );
}
