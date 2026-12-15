// The Scopes dock (0.9.0): one, two or three scopes side by side, beside Look, as tall as the dock
// row, so the trace stays in view while a Look control moves (0.8.x had one scope at a time in a
// fold near the bottom of Look, 170 px tall, that scrolled the controls away). Each pane picks its
// scope (waveform, RGB parade, vectorscope or histogram) and how bright its trace is drawn; the
// vectorscope can zoom in on the middle of the circle. The scopes are read again by themselves once
// the playhead and the look have stayed put for a moment. During playback they are live: drawn from
// the player's own frame four times a second (live-scopes.ts), where the browser lets the page read
// it, until the player stops and the exact read below takes over.
//
// What is read is what the player shows, with the look as it will be saved: in Finish, the clip in
// the player with the dock's look; on the Edit, the clip the Look dock changes, from its own file
// with its look, while the playhead is in it (so the scopes follow a change before the edit's
// preview is made again), and anywhere else the edit's preview as made. ffmpeg draws only the
// traces (rw_studio::effects::scopes), at each pane's size in device pixels; this dock draws the
// scales, the targets and the histogram in the app's own type. The plot is dark in both themes,
// as in every editor.
import { createEffect, createMemo, createSignal, For, on, onCleanup, Show, type JSX } from "solid-js";
import { studio, type ScopeLevels, type Scopes, type ScopeSize } from "../engine";
import { film } from "../state/film";
import { fin } from "../state/finish";
import { inClip, onEdit, target } from "../state/clipfx";
import { BRIGHT_MAX, BRIGHT_MIN, SCOPES, scopesUi, setScopesUi, shownPanes, type Pane, type ScopeKind } from "../state/scopes";
import { playerVideo, playing, sessionClip } from "./player-state";
import { readLive, targets as liveTargets, type LiveFrame } from "./live-scopes";
import { cap } from "./capture-state";
import { DockFrame } from "./Docks";
import { I } from "../ui/icons";
import "../styles/scopes.css";

/* ------------------------------------------------------------ layout, in CSS pixels */

/** A pane's head: its scope, the vectorscope's zoom and the trace's brightness. */
const HEAD = 28;
/** Above and below a waveform, parade or histogram; left of it the scale's labels, right a margin. */
const PAD = 8;
const GUTTER = 28;
const RIGHT = 8;
/** Round the vectorscope's square: room for the hue labels outside the circle. */
const VPAD = 18;
const VRING = 20;
/** Between panes, and the dock's own margin. */
const GAP = 8;
const EDGE = 8;
/**
 * A pane's least width when the dock is dragged narrow: its head (the scope's name cut short, the zoom and
 * the trace's brightness) still whole (0.9.1: measured 152 px; 0.9.0 let the bars take the dock to 160 px
 * in all, which ran the second pane's head off the dock). With one pane the dock's own header needs 208.
 */
const PANE_LEAST = 156;
const DOCK_LEAST = 208;

type Box = { w: number; h: number };
const waveLike = (k: ScopeKind) => k !== "vectorscope";
/** The plot inside a waveform, parade or histogram pane's box. */
const plotIn = (b: Box) => ({ x: GUTTER, y: PAD, w: Math.max(40, b.w - GUTTER - RIGHT), h: Math.max(30, b.h - 2 * PAD) });
/** The vectorscope's square inside its pane's box, in the middle. */
function squareIn(b: Box) {
  const s = Math.max(40, Math.min(b.h - 2 * VPAD, b.w - 2 * VRING));
  return { x: (b.w - s) / 2, y: (b.h - s) / 2, s };
}

/**
 * The panes' widths for a dock this tall: a waveform, parade or histogram about 1.6 times as wide
 * as it is tall, a vectorscope square, and none narrower than its head needs.
 */
function paneWidth(kind: ScopeKind, height: number): number {
  const h = Math.max(60, height - HEAD);
  if (kind === "vectorscope") return Math.max(236, Math.round(h - 2 * VPAD + 2 * VRING));
  return Math.max(236, Math.round(GUTTER + Math.min(720, 1.6 * (h - 2 * PAD)) + RIGHT));
}

/* ------------------------------------------------------------ the dock */

// Shared by the dock's frame and its body (the body exists only while the dock is open).
const [busy, setBusy] = createSignal(false);
/** The body's height, kept while it changes by a few pixels (a scroll bar coming and going under
 *  the row), so the dock's width doesn't chase its own scroll bar. */
const [bodyH, setBodyH] = createSignal(0);
const [what, setWhat] = createSignal("");
/** While playing, the player's own frame, read four times a second; kept once it stops until the
 *  exact read is in. */
const [live, setLive] = createSignal<LiveFrame | null>(null);
/** The browser won't let the page read the player's frames (media from another origin that
 *  doesn't name it): the scopes wait for the player to stop. */
const [refused, setRefused] = createSignal(false);
/**
 * A camera or screen take is starting or recording (capture-state.ts): live reads stop until Stop.
 * The take's picture passes through the page's own thread (its gate), so a live read's 40 ms there
 * held the picture back from the sound: measured in the installed 0.9.1, a camera take 107 to 217 ms
 * out of sync with the scopes open, 17 and 20 ms with them closed. The camera's preview alone
 * doesn't count: it writes no file, and it's open as long as the Recorder shows the camera.
 */
const recording = () => cap.phase === "starting" || cap.phase === "recording";

export function ScopesDock(props: { width: number }) {
  const width = () => {
    const h = bodyH();
    if (!h) return props.width;
    const panes = shownPanes();
    return Math.round(2 * EDGE + panes.reduce((sum, p) => sum + paneWidth(p.kind, h), 0) + GAP * (panes.length - 1));
  };
  const sub = () =>
    playing() && what() ? (recording() ? "Paused while recording" : refused() ? "Updates when the player stops" : "Live: the picture in the player") : what();
  const least = () => {
    const n = shownPanes().length || 1;
    return Math.max(DOCK_LEAST, 2 * EDGE + n * PANE_LEAST + GAP * (n - 1));
  };
  return (
    <DockFrame
      id="scopes"
      width={width()}
      minWidth={least()}
      sub={sub()}
      row
      head={
        <>
          <Show when={busy()}>
            <I n="spin" s="xs" class="sc-spin" />
          </Show>
          <Count />
        </>
      }
    >
      <ScopesBody />
    </DockFrame>
  );
}

const COUNTS = [
  { n: 1, label: "One scope" },
  { n: 2, label: "Two scopes side by side" },
  { n: 3, label: "Three scopes side by side" },
] as const;

/** One, two or three scopes. */
function Count() {
  return (
    <div class="seg3 sm sc-count" role="radiogroup" aria-label="Scopes shown">
      <For each={COUNTS}>
        {(c) => (
          <span
            role="radio"
            tabIndex={scopesUi.count === c.n ? 0 : -1}
            aria-checked={scopesUi.count === c.n}
            aria-label={c.label}
            title={c.label}
            data-count={c.n}
            classList={{ on: scopesUi.count === c.n }}
            onClick={() => setScopesUi("count", c.n)}
            onKeyDown={(e) => {
              const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
              if (!step) return;
              e.preventDefault();
              const next = (((scopesUi.count - 1 + step + 3) % 3) + 1) as 1 | 2 | 3;
              setScopesUi("count", next);
              (e.currentTarget.parentElement?.querySelector(`[data-count="${next}"]`) as HTMLElement | null)?.focus();
            }}
          >
            {c.n}
          </span>
        )}
      </For>
    </div>
  );
}

/** What the scopes read now: a file of the film at a time, with a look. */
interface Want {
  film: string;
  file: string;
  at: number;
  edits: Record<string, unknown>;
  what: string;
}
/** The player's clip, if it is this film's (another film's clip stays in the player state). */
const here = () => { const c = sessionClip(); return c && film.path && c.film === film.path ? c : null; };
function wanted(): Want | null {
  const c = here();
  if (!c) return null;
  const look = () => ({ ...fin.edits, format: fin.format }) as unknown as Record<string, unknown>;
  // The tools are on the edit's clip, the player on a file (0.9.2): the file as it is.
  if (onEdit() && !c.edit) return { film: c.film, file: c.path, at: film.playhead, edits: {}, what: "The clip in the player" };
  if (onEdit()) {
    // The Look dock's clip, from its own file, while the playhead is in it: its time in the file
    // is its In plus the time into the clip at its speed, as the edit is rendered.
    const t = target().pic;
    if (t && inClip(t)) return { film: c.film, file: t.source, at: Math.max(0, t.in + (film.playhead - t.at) * (t.speed || 1)), edits: look(), what: `${target().name}, with its look` };
    return { film: c.film, file: c.path, at: film.playhead, edits: {}, what: "The edit's preview" };
  }
  return { film: c.film, file: c.path, at: film.playhead, edits: look(), what: "The clip in the player, with its look" };
}

function ScopesBody() {
  const [s, setS] = createSignal<Scopes | null>(null);
  const [note, setNote] = createSignal<string | null>(null);
  const [boxes, setBoxes] = createSignal<Box[]>([]);
  const [dpr, setDpr] = createSignal(window.devicePixelRatio || 1);
  let panesEl: HTMLDivElement | undefined;
  const measure = () => {
    if (!panesEl) return;
    const h = panesEl.clientHeight;
    // Kept unless it grew, or shrank by more than a scroll bar.
    setBodyH((was) => (!was || h > was || h < was - 24 ? h : was));
    const plots = [...panesEl.querySelectorAll<HTMLElement>(".sc-plot")];
    setBoxes(plots.map((p) => ({ w: p.clientWidth, h: p.clientHeight })));
  };
  const ro = new ResizeObserver(measure);
  const onResize = () => setDpr(window.devicePixelRatio || 1);
  window.addEventListener("resize", onResize);
  onCleanup(() => {
    ro.disconnect();
    window.removeEventListener("resize", onResize);
    setBusy(false);
    setWhat("");
    // Closed: the live picture goes with it (opened again, perhaps on another film, it's read anew).
    setLive(null);
    setRefused(false);
  });
  // A pane added or its scope changed: measure again once it's laid out.
  createEffect(on(() => shownPanes().map((p) => p.kind).join(","), () => queueMicrotask(measure)));

  /** The pictures' sizes in device pixels: the waveform and parade at the widest such pane's plot,
   *  the vectorscope at its square (twice that when a pane zooms in, shown in part). */
  const size = (): ScopeSize | null => {
    const panes = shownPanes();
    const b = boxes();
    if (b.length !== panes.length || !b.every((x) => x.w > 0 && x.h > 0)) return null;
    const k = dpr();
    const flat = panes.map((p, i) => (waveLike(p.kind) ? plotIn(b[i]) : null)).filter((p) => p !== null);
    const squares = panes.map((p, i) => (p.kind === "vectorscope" ? squareIn(b[i]).s * (p.zoom ? 2 : 1) : 0));
    const h = flat.length ? Math.max(...flat.map((p) => p.h)) : 64 / k;
    return {
      width: Math.round((flat.length ? Math.max(...flat.map((p) => p.w)) : 96 / k) * k),
      height: Math.round(h * k),
      vector: Math.round(Math.max(64 / k, ...squares) * k),
    };
  };

  let again = false;
  const read = async () => {
    const w = wanted();
    const z = size();
    if (!w || !z) return;
    if (busy()) {
      again = true;
      return;
    }
    setBusy(true);
    setNote(null);
    try {
      const got = await studio.clipScopes(w.film, w.file, w.at, w.edits, z);
      // Another film opened while this was read: its answer is for the last film, and goes. Read
      // just before the player started, it waits under the live picture.
      if (film.path === w.film) {
        setS(got);
        if (!playing()) setLive(null);
      }
    } catch (e) {
      setNote((e as { detail?: string; title?: string }).detail ?? (e as { title?: string }).title ?? "The scopes could not be read.");
    } finally {
      setBusy(false);
      if (again) {
        again = false;
        void read();
      }
    }
  };
  // Another film opened: the last film's scopes go, and the new film's are read when it has a clip.
  createEffect(on(() => film.path, () => (setS(null), setNote(null), setLive(null), setRefused(false)), { defer: true }));
  // Live while playing: the player's own frame, four times a second, one read at a time. A read
  // still out when the player stops, or another film opens, goes (it's of the last frame or film).
  // Not while a take records: the last picture stays, dimmed, and the reads start again at Stop.
  createEffect(() => {
    if (!playing() || !here() || recording()) return;
    let reading = false;
    let gone = false;
    // Media the browser won't let the page read isn't asked again until the player shows another.
    let refusedSrc = "";
    onCleanup(() => (gone = true));
    const tick = () => {
      const v = playerVideo();
      if (reading || !v || (refusedSrc && v.currentSrc === refusedSrc)) return;
      reading = true;
      const src = v.currentSrc;
      void readLive(v, () => !gone)
        .then((got) => {
          if (gone) return;
          if (got === "refused") {
            refusedSrc = src;
            setRefused(true);
            setLive(null);
          } else if (got) {
            setRefused(false);
            setLive(got);
          }
        })
        .finally(() => (reading = false));
    };
    // The first at once, so the last picture read isn't dimmed for a moment as playback starts.
    tick();
    const id = window.setInterval(tick, 250);
    onCleanup(() => clearInterval(id));
  });
  createEffect(() => setWhat(wanted()?.what ?? ""));
  // Read again once the playhead, the look and the panes have stayed put for a moment; never
  // during playback, where the last frame read stays.
  // Keyed by what is read and at what size, so a layout pass that changes neither reads nothing.
  const key = createMemo(() => {
    const w = wanted();
    const z = size();
    return w && z && !playing() ? JSON.stringify([w.film, w.file, Math.round(w.at * 1000), w.edits, z]) : "";
  });
  let timer: number | undefined;
  onCleanup(() => clearTimeout(timer));
  createEffect(
    on(key, (k) => {
      clearTimeout(timer);
      if (k) timer = window.setTimeout(() => void read(), 350);
    }),
  );

  return (
    <div class="sc-dock" data-scopes>
      <Show when={here()} fallback={<div class="faint sc-empty">Play a clip, or the edit's preview, to see its scopes.</div>}>
        <div
          class="sc-panes"
          classList={{ playing: playing() && (!live() || recording()) }}
          ref={(el) => {
            panesEl = el;
            ro.observe(el);
            queueMicrotask(measure);
          }}
        >
          <For each={shownPanes()}>
            {(p, i) => (
              <PaneView
                index={i()}
                pane={p}
                width={bodyH() ? paneWidth(p.kind, bodyH()) : undefined}
                box={boxes()[i()]}
                scopes={s()}
                live={live()}
                waiting={busy() ? "Reading the frame…" : "The frame at the playhead, with the look as it will be saved."}
                observe={(el) => ro.observe(el)}
              />
            )}
          </For>
        </div>
        <Show when={note()}>
          <div class="sc-note" role="status">
            <span>{note()}</span>
            <button type="button" class="tbn sm" disabled={busy()} onClick={() => void read()}>
              Read again
            </button>
          </div>
        </Show>
      </Show>
    </div>
  );
}

/* ------------------------------------------------------------ a pane */

function PaneView(props: { index: number; pane: Pane; width?: number; box?: Box; scopes: Scopes | null; live: LiveFrame | null; waiting: string; observe: (el: HTMLElement) => void }) {
  const set = <K extends keyof Pane>(k: K, v: Pane[K]) => setScopesUi("panes", props.index, k, v);
  const meta = () => SCOPES.find((k) => k.id === props.pane.kind)!;
  const pic = () => {
    const x = props.scopes;
    const k = props.pane.kind;
    return x && k !== "histogram" ? x[k] : null;
  };
  const box = () => props.box ?? { w: 0, h: 0 };
  /** Where the picture sits in the pane's box: a plot, or the vectorscope's square (zoomed in,
   *  twice as large around the square's middle, the rest cut off). */
  const place = () => {
    const b = box();
    if (props.pane.kind !== "vectorscope") {
      const p = plotIn(b);
      return { left: `${p.x}px`, top: `${p.y}px`, width: `${p.w}px`, height: `${p.h}px` };
    }
    const q = squareIn(b);
    const z = props.pane.zoom ? 2 : 1;
    return { left: `${((1 - z) * q.s) / 2}px`, top: `${((1 - z) * q.s) / 2}px`, width: `${q.s * z}px`, height: `${q.s * z}px` };
  };
  const sq = () => squareIn(box());
  return (
    <section class="sc-pane" data-pane={props.index} data-scope={props.pane.kind} style={{ "flex-basis": props.width ? `${props.width}px` : undefined }}>
      <div class="sc-ph">
        <select class="sc-kind" value={props.pane.kind} aria-label={`Scope ${props.index + 1}`} onChange={(e) => set("kind", e.currentTarget.value as ScopeKind)}>
          <For each={SCOPES}>{(k) => <option value={k.id}>{k.name}</option>}</For>
        </select>
        <span class="grow" />
        <Show when={props.pane.kind === "vectorscope"}>
          <button
            type="button"
            class="sc-tb"
            classList={{ on: props.pane.zoom }}
            aria-pressed={props.pane.zoom}
            title={props.pane.zoom ? "Zoomed in on the middle of the circle: click for the whole circle" : "Zoom in on the middle of the circle, where most natural colour sits"}
            onClick={() => set("zoom", !props.pane.zoom)}
          >
            2×
          </button>
        </Show>
        <Show when={props.pane.kind !== "histogram"}>
          <label class="sc-br" title="Trace brightness: brighter shows a thin trace on a dark picture. Double-click to reset.">
            <I n="sun" s="xs" />
            <input
              type="range"
              min={BRIGHT_MIN}
              max={BRIGHT_MAX}
              step={0.25}
              value={props.pane.bright}
              aria-label={`Trace brightness, scope ${props.index + 1}`}
              onInput={(e) => set("bright", Number(e.currentTarget.value))}
              onDblClick={() => set("bright", 1)}
            />
          </label>
        </Show>
      </div>
      <div class="sc-plot" ref={(el) => props.observe(el)}>
        <Show when={box().w > 0}>
          <Graticule kind={props.pane.kind} box={box()} zoom={props.pane.zoom} targets={props.scopes?.targets ?? (props.live ? liveTargets() : [])} />
          <Show when={!props.live}>
          <Show when={props.scopes} fallback={<div class="sc-wait">{props.waiting}</div>}>
            {(x) => (
              <Show when={pic()} fallback={<Histogram levels={x().histogram} box={box()} alt={meta().alt} />}>
                {(p) => (
                  <Show
                    when={props.pane.kind === "vectorscope"}
                    fallback={<img src={p().png} alt={meta().alt} data-scope-picture={props.pane.kind} style={{ ...place(), filter: `brightness(${props.pane.bright})` }} draggable={false} />}
                  >
                    <div class="sc-vsq" style={{ left: `${sq().x}px`, top: `${sq().y}px`, width: `${sq().s}px`, height: `${sq().s}px` }}>
                      <img src={p().png} alt={meta().alt} data-scope-picture="vectorscope" style={{ ...place(), filter: `brightness(${props.pane.bright})` }} draggable={false} />
                    </div>
                  </Show>
                )}
              </Show>
            )}
          </Show>
          </Show>
          <Show when={props.live}>
            {(l) => (
              <Show when={props.pane.kind !== "histogram"} fallback={<Histogram levels={l().histogram} box={box()} alt={meta().alt} />}>
                <Show
                  when={props.pane.kind === "vectorscope"}
                  fallback={<LiveCanvas frame={l()} kind={props.pane.kind as "waveform" | "parade"} alt={meta().alt} style={{ ...place(), filter: `brightness(${props.pane.bright})` }} />}
                >
                  <div class="sc-vsq" style={{ left: `${sq().x}px`, top: `${sq().y}px`, width: `${sq().s}px`, height: `${sq().s}px` }}>
                    <LiveCanvas frame={l()} kind="vectorscope" alt={meta().alt} style={{ ...place(), filter: `brightness(${props.pane.bright})` }} />
                  </div>
                </Show>
              </Show>
            )}
          </Show>
        </Show>
      </div>
    </section>
  );
}

/** A live picture (live-scopes.ts): the trace drawn from the player's frame, copied in on each read
 *  and scaled to its place as ffmpeg's pictures are. */
function LiveCanvas(props: { frame: LiveFrame; kind: "waveform" | "parade" | "vectorscope"; alt: string; style: JSX.CSSProperties }) {
  let el!: HTMLCanvasElement;
  createEffect(() => {
    const from = props.frame[props.kind];
    if (el.width !== from.width) el.width = from.width;
    if (el.height !== from.height) el.height = from.height;
    el.getContext("2d")!.drawImage(from, 0, 0);
  });
  return <canvas ref={el} role="img" aria-label={props.alt} data-scope-picture={props.kind} data-live="" style={props.style} />;
}

/* ------------------------------------------------------------ scales */

/** A level from 0 to 255 on a 256-row trace, as a height from the plot's top (0 to 1). */
const rowOf = (level: number) => (255.5 - level) / 256;
/** The targets' hues, muted, for their boxes; their names are in the scale's grey, as every label. */
const TARGET_HUES: Record<string, string> = { R: "#d98080", Yl: "#d6c77a", G: "#8fc495", Cy: "#7cc6cc", B: "#8a9fe0", Mg: "#c98ac4" };
const line = (v: number) => Math.round(v) + 0.5;

/** The app's own scale over a scope: lines and labels in its type, under the trace. */
function Graticule(props: { kind: ScopeKind; box: Box; zoom: boolean; targets: Scopes["targets"] }) {
  const p = () => plotIn(props.box);
  return (
    <svg class="sc-grat" width={props.box.w} height={props.box.h} aria-hidden="true">
      <Show when={props.kind === "waveform" || props.kind === "parade"}>
        {(() => {
          // A line every 10; a label every 10 where there's room for one, else every 20.
          const step = () => (p().h / 10 >= 16 ? 10 : 20);
          // The waveform's 0 to 100 are video levels, 16 to 235; the parade's are 0 to 255.
          const y = (v: number) => line(p().y + rowOf(props.kind === "waveform" ? 16 + 2.19 * v : 2.55 * v) * p().h);
          return (
            <>
              <For each={[0, 10, 20, 30, 40, 50, 60, 70, 80, 90, 100]}>
                {(v) => (
                  <>
                    <line class={v === 0 || v === 100 ? "sc-gl edge" : v === 50 ? "sc-gl mid" : "sc-gl"} x1={p().x} x2={p().x + p().w} y1={y(v)} y2={y(v)} />
                    <Show when={v % step() === 0}>
                      <text class="sc-gt" x={p().x - 6} y={y(v)} text-anchor="end" dominant-baseline="central">
                        {v}
                      </text>
                    </Show>
                  </>
                )}
              </For>
              <Show when={props.kind === "parade"}>
                <For each={[1, 2]}>{(k) => <line class="sc-gl edge" x1={line(p().x + (p().w * k) / 3)} x2={line(p().x + (p().w * k) / 3)} y1={p().y} y2={p().y + p().h} />}</For>
                <For each={["R", "G", "B"]}>
                  {(c, k) => (
                    <text class="sc-gt" x={p().x + (p().w * k()) / 3 + 5} y={p().y + 11}>
                      {c}
                    </text>
                  )}
                </For>
              </Show>
            </>
          );
        })()}
      </Show>
      <Show when={props.kind === "histogram"}>
        <For each={[0, 0.25, 0.5, 0.75, 1]}>
          {(q) => <line class={q === 0 || q === 1 ? "sc-gl edge" : "sc-gl"} x1={line(p().x + q * (p().w - 1))} x2={line(p().x + q * (p().w - 1))} y1={p().y} y2={p().y + p().h} />}
        </For>
        <line class="sc-gl edge" x1={p().x} x2={p().x + p().w} y1={line(p().y + p().h - 1)} y2={line(p().y + p().h - 1)} />
      </Show>
      <Show when={props.kind === "vectorscope"}>
        {(() => {
          // The square in the middle of the pane, Cb across and Cr up; zoomed in, twice the scale
          // round the square's middle.
          const q = () => squareIn(props.box);
          const z = () => (props.zoom ? 2 : 1);
          const at = (u: number, v: number) => [q().x + q().s / 2 + (u - 0.5) * q().s * z(), q().y + q().s / 2 + (v - 0.5) * q().s * z()] as const;
          const c = () => at(128.5 / 256, 127.5 / 256);
          /** Full saturation (Cb and Cr at 16 or 240), and half of it. */
          const r100 = () => (112 / 256) * q().s * z();
          const r50 = () => r100() / 2;
          /** The circle drawn as the edge: full saturation, or zoomed in, half. */
          const rim = () => (props.zoom ? r50() : r100());
          const deg = (a: number) => (a * Math.PI) / 180;
          // Skin tones lie along a line about 123 degrees round from Cb (between red and yellow).
          const skin = () => [c()[0] + Math.cos(deg(123)) * rim(), c()[1] - Math.sin(deg(123)) * rim()] as const;
          const box = () => Math.max(6, Math.round(q().s * 0.045 * z()));
          return (
            <>
              <circle class="sc-gl edge" cx={c()[0]} cy={c()[1]} r={rim()} fill="none" />
              <circle class="sc-gl" cx={c()[0]} cy={c()[1]} r={rim() / 2} fill="none" />
              <line class="sc-gl" x1={c()[0] - rim()} x2={c()[0] + rim()} y1={line(c()[1])} y2={line(c()[1])} />
              <line class="sc-gl" x1={line(c()[0])} x2={line(c()[0])} y1={c()[1] - rim()} y2={c()[1] + rim()} />
              <line class="sc-skin" x1={c()[0]} y1={c()[1]} x2={skin()[0]} y2={skin()[1]} />
              <For each={props.targets}>
                {(t) => {
                  const xy = () => at(t.x, t.y);
                  const angle = () => Math.atan2(xy()[1] - c()[1], xy()[0] - c()[0]);
                  // The 75% bar's box, where it lands inside the circle; its name at its hue past
                  // where the full colour lands (the box's place over 0.75, outside the circle for
                  // every primary), so a saturated trace's corner doesn't run under it; zoomed in,
                  // just outside the circle. Kept inside the pane.
                  const far = () => Math.hypot(xy()[0] - c()[0], xy()[1] - c()[1]);
                  const inside = () => far() <= rim() + 1;
                  const label = () => {
                    const r = (props.zoom ? rim() : Math.max(rim(), far() / 0.75)) + 11;
                    const x = Math.min(props.box.w - 12, Math.max(12, c()[0] + Math.cos(angle()) * r));
                    const y = Math.min(props.box.h - 8, Math.max(8, c()[1] + Math.sin(angle()) * r));
                    return [x, y] as const;
                  };
                  return (
                    <g style={{ color: TARGET_HUES[t.name] }} data-target={t.name}>
                      <Show when={inside()}>
                        <rect class="sc-tg" x={Math.round(xy()[0] - box() / 2) + 0.5} y={Math.round(xy()[1] - box() / 2) + 0.5} width={box()} height={box()} />
                      </Show>
                      <text class="sc-gt sc-tt" x={label()[0]} y={label()[1]} text-anchor="middle" dominant-baseline="central">
                        {t.name}
                      </text>
                    </g>
                  );
                }}
              </For>
            </>
          );
        })()}
      </Show>
    </svg>
  );
}

/* ------------------------------------------------------------ the histogram */

/** Red, green and blue: the parade's trace colors (scopes.rs TINT). */
const LEVEL_HUES = [
  ["red", "#ff6b6b"],
  ["green", "#6be07c"],
  ["blue", "#6b95ff"],
] as const;
/** Each level spread over its neighbours (a Gaussian, 1.5 levels wide). */
const SPREAD = [-4, -3, -2, -1, 0, 1, 2, 3, 4].map((d) => [d, Math.exp(-(d * d) / (2 * 1.5 * 1.5))] as const);
function smoothLevels(l: number[]): number[] {
  return l.map((_, i) => {
    let [sum, wsum] = [0, 0];
    for (const [d, w] of SPREAD) {
      const j = i + d;
      if (j < 0 || j > 255) continue;
      sum += (l[j] ?? 0) * w;
      wsum += w;
    }
    return sum / wsum;
  });
}

/**
 * The histogram, drawn from the frame's levels: luma filled, red, green and blue as thin lines over
 * it (0.8.x filled all three, which added up to a grey mass). 8-bit video turned into RGB leaves
 * every few levels empty, a comb that says nothing about the picture, so each is spread over a few
 * levels first. The tallest between the ends sets the height, so a crushed black or a blown white
 * (piled at 0 or 255) shows as a full bar at the edge without flattening the rest.
 */
function Histogram(props: { levels: ScopeLevels; box: Box; alt: string }) {
  const curves = () => {
    const p = plotIn(props.box);
    const luma = props.levels.luma ? smoothLevels(props.levels.luma) : null;
    const rgb = LEVEL_HUES.map(([c]) => smoothLevels(props.levels[c]));
    const top = Math.max(1e-9, ...[...(luma ? [luma] : []), ...rgb].flatMap((v) => v.slice(6, 250)));
    const base = p.y + p.h;
    const pts = (v: number[]) => v.map((n, i) => `${(p.x + ((i + 0.5) / 256) * p.w).toFixed(1)},${(base - Math.min(1, n / top) * p.h).toFixed(1)}`);
    const shape = (v: number[]) => `M${p.x.toFixed(1)},${base}L${pts(v).join("L")}L${(p.x + p.w).toFixed(1)},${base}Z`;
    return {
      luma: luma ? shape(luma) : null,
      lines: rgb.map((v, k) => ({ name: LEVEL_HUES[k][0], hue: LEVEL_HUES[k][1], line: `M${pts(v).join("L")}` })),
    };
  };
  return (
    <svg class="sc-hist" width={props.box.w} height={props.box.h} role="img" aria-label={props.alt} data-scope-picture="histogram">
      <Show when={curves().luma}>{(d) => <path class="sc-hluma" d={d()} data-levels="luma" />}</Show>
      <For each={curves().lines}>
        {(c) => (
          <path class="sc-hline" style={{ color: c.hue }} d={c.line} data-levels={c.name} />
        )}
      </For>
    </svg>
  );
}
