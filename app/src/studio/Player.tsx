// The player on its dark stage, the time strip (time and transport on one
// row, chapters or scenes and pinned notes on another, and the running job's
// progress per scene) and the Controls strip: the camera-style Auto | Manual
// switch, Auto's read-only readout, and the cut.
//
// TODO(native-player): the picture is meant to be a native graphics surface
// fed by Rust (ARCHITECTURE D2). This round it is an interim WebView2 <video>
// element, inside the stage only, reading the film through the app's
// rwmedia protocol (studio/player-state.ts owns it). Nothing outside the
// stage touches the element.
import { createEffect, createRoot, createSignal, For, on, Show } from "solid-js";
import { film, mmss, sceneAt, seek } from "../state/film";
import { pinnedWords, readout, settings } from "../state/settings";
import { handCount, handWords } from "../state/pins";
import { ui } from "../state/ui";
import { addNote, makeFilm, manualFor, setMode, stopJob } from "../shell/actions";
import { COMMANDS } from "../shell/commands";
import { closeOverlay, openOverlay } from "../shell/overlay";
import { startInComposer } from "../state/chat";
import { finishText, jobFor, lastJobFor } from "../state/jobs";
import { isPreview, pending } from "../engine";
import { frameArt } from "../ui/art";
import { I, IB } from "../ui/icons";
import { attachVideo, clock, corsFor, playing, refreshSource, sessionClip, shuttle, source, speed, toggle } from "./player-state";
import { autoClip } from "./SessionClips";
import { committed, ed, playerOnEdit, previewStale, renderEdit } from "../state/edit";
import { bins } from "../state/assets";
import "../styles/start.css";
import { addMedia } from "../state/media";
import { editShape, exportWhat, openExport, RATE_FROM } from "./ExportSheet";
import { bindPreview, ClipStrip, Lanes, LayerPreview, Ruler, WarmFilter } from "./Finish";

const pad = (n: number, of: number) => (of >= 10 ? String(n).padStart(2, "0") : String(n));

function Placeholder() {
  const scene = () => film.scenes[sceneAt(film.playhead)];
  /** No script, no edit and no media yet. */
  const nothingYet = () => !(ed.path === film.path && committed()) && !(film.path && bins[film.path]?.index?.assets.length);
  const job = () => jobFor(film.path);
  return (
    <div class="frame empty">
      <div class="ph-in">
        <Show when={film.path} fallback={<span>No film open. Open one from the Library (Ctrl+L) or start a new one (Ctrl+N).</span>}>
          <Show
            when={job()}
            fallback={
              <Show
                when={scene()}
                fallback={
                  // A film with nothing in it yet says what to do first (0.9.0).
                  <Show when={nothingYet()} fallback={<span>Press Preview on the Edit timeline to watch the edit here, or ask the Director to make something.</span>}>
                    <b>Nothing in this film yet</b>
                    <span>Add your footage to edit it, or say in the Director what the film is for and the AI writes it.</span>
                    <span class="ph-acts" data-first-steps>
                      <button type="button" class="pbn" title="Pick videos, pictures and sound: they go on the Edit timeline (Ctrl+I)" onClick={() => void addMedia({ startEdit: true })}>
                        <I n="plus" s="s" />
                        Add media…
                      </button>
                      <button type="button" class="tbn ol" title={`Ask the Director (${COMMANDS["edit.ask"].accel})`} onClick={() => COMMANDS["edit.ask"].run()}>
                        Ask the Director
                      </button>
                    </span>
                  </Show>
                }
              >
                <b>{scene()!.onScreen[0] ?? scene()!.name}</b>
                <Show when={scene()!.onScreen[1]}>
                  <span>{scene()!.onScreen[1]}</span>
                </Show>
                <small>Not rendered yet. Make the film to see it here.</small>
              </Show>
            }
          >
            {(j) => (
              <>
                <b>{j().text}</b>
                <span>{finishText(j())}</span>
              </>
            )}
          </Show>
        </Show>
      </div>
    </div>
  );
}

export function Stage() {
  const scene = () => film.scenes[sceneAt(film.playhead)];
  const nearNote = () => film.notes.find((n) => n.state === "act" && Math.abs(n.t - film.playhead) < 4);
  // The browser preview's listing sample (?listing=1, the Marketplace screenshots) draws the sample frame even when the
  // film has a file, because the preview has no real film to play (development only; compiled out of the app).
  const listingArt = () => isPreview() && film.scenes.length > 0 && new URLSearchParams(location.search).has("listing");
  const sample = () => listingArt() || (isPreview() && film.scenes.length > 0 && !source() && !film.media);
  // A new or changed film (opened, or a job finished) picks its best source again.
  createEffect(on(() => [film.path, film.media], () => refreshSource()));
  // A film session's film shows its newest video when it opens and when a message makes a new one.
  autoClip();
  return (
    <div class="stage">
      <Show
        when={!listingArt() && source()}
        fallback={
          <Show when={sample()} fallback={<Placeholder />}>
            <div class="frame">
              <div class="art" innerHTML={frameArt()} />
            </div>
          </Show>
        }
      >
        {(s) => (
          <div class="frame vid">
            {/* TODO(native-player): interim WebView2 video, inside the player area only. The preview never plays sound. */}
            <WarmFilter />
            <video ref={(el) => { attachVideo(el); if (el) bindPreview(el); }} crossorigin={corsFor(s().url)} src={s().url} preload="auto" playsinline muted={isPreview() || s().kind === "scene"} disablepictureinpicture aria-label="The film" />
            <LayerPreview />
            <Show when={nearNote()}>
              {(n) => (
                <div class="onpin" title={n().text}>
                  <span class="p">{n().n}</span>
                  <span class="c">
                    <span class="t">{n().text}</span>
                    <small>
                      Note {n().n} · {mmss(n().t)}
                    </small>
                  </span>
                </div>
              )}
            </Show>
          </div>
        )}
      </Show>
      {/* The top row: the scene's name, and the running job or what plays. Nothing else on the stage comes under it. */}
      <div class="stagetop">
        <Show when={scene()}>
          {/* The name in its own span, in its own direction: shortened, a right-to-left name keeps its first words. */}
          <div class="ov scn" title={`Scene ${pad(sceneAt(film.playhead) + 1, film.scenes.length)} · ${scene()!.name}`}>
            <span>Scene {pad(sceneAt(film.playhead) + 1, film.scenes.length)} ·</span>
            <span class="nm" dir="auto">
              {scene()!.name}
            </span>
          </div>
        </Show>
        <JobChip />
        <Show when={source() && !jobFor(film.path)}>
          {(_) => (
            <div class="ov srcov" title={sourceTip()}>
              {source()!.kind === "film" ? "Film · 60 fps" : source()!.kind === "session" ? `Made in this film · ${sessionClip()?.title ?? ""}` : `Scene render · no sound`}
              <Show when={playing() && speed() !== 1}>
                <b> · {speed() > 0 ? `${speed()}×` : `◀ ${-speed()}×`}</b>
              </Show>
            </div>
          )}
        </Show>
      </div>
      <OldPreview />
    </div>
  );
}

/** What the chip saying what plays says when the pointer rests on it: where the picture comes from, whole. */
function sourceTip(): string {
  const s = source();
  if (s?.kind === "film") return "The finished film, out\\film.mp4";
  if (s?.kind === "session") {
    const c = sessionClip();
    return c ? `Made in this film: ${c.title}, ${c.path.replace(/\//g, "\\")}` : "Made in this film";
  }
  return "This scene's render; the film is not joined yet, so there is no sound";
}

/** Per-scene work in the running (or last) job, for marks under the time strip. */
function sceneMark(id: string): { cls: string; title: string } | null {
  const j = jobFor(film.path) ?? lastJobFor(film.path);
  const w = j?.scenes.find((s) => s.id === id);
  if (!j || !w) return null;
  if (w.render === "rendering") return { cls: "run", title: `Rendering · frame ${w.frames_done}` };
  if (w.render === "rendered") return { cls: "ok", title: j.state === "running" ? "Rendered in this run" : "Rendered again in the last run" };
  if (w.render === "skipped") return { cls: "kept", title: "Unchanged, kept" };
  if (j.state === "running" && w.voice === "voiced") return { cls: "voiced", title: "Voiced, waiting to render" };
  if (j.state === "running") return { cls: "wait", title: "Waiting" };
  return null;
}

function Scrub() {
  let track: HTMLDivElement | undefined;
  const pct = (t: number) => `${((t / Math.max(1, film.total)) * 100).toFixed(3)}%`;
  const fill = (start: number, seconds: number) => Math.max(0, Math.min(1, (film.playhead - start) / Math.max(0.001, seconds)));
  const seekAt = (e: MouseEvent) => {
    if (!track) return;
    const r = track.getBoundingClientRect();
    seek(((e.clientX - r.left) / r.width) * film.total);
  };
  const actNote = () => film.notes.find((n) => n.state === "act");
  // A real film's chapters are its scenes (one segment each); show their work marks.
  const perScene = () => film.chapters.length === film.scenes.length;
  return (
    <div class="scrub">
      <div
        class="trk"
        ref={track}
        onMouseDown={(e) => {
          seekAt(e);
          const move = (m: MouseEvent) => seekAt(m);
          const up = () => {
            window.removeEventListener("mousemove", move);
            window.removeEventListener("mouseup", up);
          };
          window.addEventListener("mousemove", move);
          window.addEventListener("mouseup", up);
        }}
      >
        <Show when={!film.chapters.length && film.total > 0}>
          <i
            class="whole"
            style={{
              flex: "1 1 0",
              background: `linear-gradient(90deg,var(--accent-soft) ${(fill(0, film.total) * 100).toFixed(1)}%,var(--step2) ${(fill(0, film.total) * 100).toFixed(1)}%)`,
            }}
          />
          <ClipStrip pct={pct} />
        </Show>
        <For each={film.chapters}>
          {(c, i) => {
            const f = () => fill(c.start, c.seconds);
            const mark = () => (perScene() ? sceneMark(film.scenes[i()]?.id ?? "") : null);
            const bg = () =>
              f() >= 1 ? "var(--accent-fill)" : f() <= 0 ? "var(--step2)" : `linear-gradient(90deg,var(--accent-fill) ${(f() * 100).toFixed(1)}%,var(--step2) ${(f() * 100).toFixed(1)}%)`;
            return <i classList={{ work: mark()?.cls === "run" }} style={{ flex: `${c.seconds.toFixed(2)} 1 0`, background: bg() }} />;
          }}
        </For>
        <For each={film.notes}>
          {(n) => (
            <b class="pin" classList={{ fixed: n.state === "fixed", act: n.state === "act" }} style={{ left: pct(n.t) }} title={`Note ${n.n} · ${mmss(n.t)} · ${n.text}`} onMouseDown={(e) => { e.stopPropagation(); seek(n.t); }}>
              <Show when={n.state === "fixed"} fallback={n.n}>
                <I n="check" s="xs" />
              </Show>
            </b>
          )}
        </For>
        <Show when={actNote()}>
          {(n) => (
            <span class="pinl" style={{ left: `calc(${pct(n().t)} + 14px)` }}>
              {mmss(n().t)} <span>{n().text}</span>
            </span>
          )}
        </Show>
        <u class="phd" style={{ left: pct(film.playhead) }} />
      </div>
      <Show when={!film.chapters.length && film.total > 0}>
        <Lanes pct={pct} />
        <Ruler pct={pct} />
      </Show>
      <div class="chn" classList={{ none: !film.chapters.length }}>
        <For each={film.chapters}>
          {(c, i) => {
            const f = () => fill(c.start, c.seconds);
            const mark = () => (perScene() ? sceneMark(film.scenes[i()]?.id ?? "") : null);
            return (
              <span classList={{ on: f() > 0 && f() < 1 }} style={{ flex: `${c.seconds.toFixed(2)} 1 0` }} onClick={() => seek(c.start)} title={mark()?.title ?? c.name}>
                <Show when={mark()} fallback={<em style={{ background: `var(${c.color})` }} />}>
                  {(m) => <em class={`wk ${m().cls}`} />}
                </Show>
                {c.name}
              </span>
            );
          }}
        </For>
      </div>
    </div>
  );
}

/** The running job for this film, as a quiet chip on the stage (the time strip keeps its two rows). */
/**
 * The player plays this edit's preview, but the edit has changed since it was rendered (the chat wrote it, Undo, a change
 * by hand): say so in the stage's lower corner, clear of the job and the scene's name, with Preview again. Nothing here
 * stops the player; the old preview plays on until a new one replaces it.
 */
function OldPreview() {
  return (
    <Show when={playerOnEdit() && previewStale()}>
      <div class="oldpv" data-old-preview role="status" title="The edit has changed since this preview was rendered, so the player still shows it as it was. Preview again renders it as it is now.">
        <span>Preview of an older edit</span>
        <button type="button" disabled={!!ed.rendering} onClick={() => void renderEdit("preview")}>
          {ed.rendering === "preview" ? `Rendering ${Math.round(ed.pct)}%` : "Preview again"}
        </button>
      </div>
    </Show>
  );
}

function JobChip() {
  const job = () => jobFor(film.path);
  return (
    <Show when={job()}>
      {(j) => (
        <div class="jchip">
          <span class="dot run" />
          <b class="ell" title={j().text}>
            {j().text}
          </b>
          <span class="bar">
            <i style={{ width: `${Math.round(j().fraction * 100)}%` }} />
          </span>
          <span>{finishText(j())}</span>
          <button type="button" class="jstop" title="Stop making the film; finished scenes are kept (Ctrl+Shift+X)" aria-label="Stop" onClick={() => void stopJob(j().id)}>
            <I n="stopi" s="xs" />
          </button>
        </div>
      )}
    </Show>
  );
}

const dial = (manual: boolean) =>
  `<circle cx="12" cy="12" r="8.2"/>${[0, 45, 90, 135, 180, 225, 270, 315].map((a) => `<path d="M12 2.2v1.8" transform="rotate(${a} 12 12)" stroke-width="1.2"/>`).join("")}<path d="M12 12V7" transform="rotate(${manual ? 45 : -45} 12 12)" stroke-width="2"/><circle cx="12" cy="12" r="1.3" fill="currentColor"/>`;

export function ModeSwitch() {
  return (
    <div class="mode" role="radiogroup" aria-label="Auto or Manual">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" innerHTML={dial(ui.mode === "manual")} />
      <button type="button" role="radio" aria-checked={ui.mode === "auto"} classList={{ on: ui.mode === "auto", a: ui.mode === "auto" }} title="Auto: the AI chooses every setting; change any of them and yours stays (Ctrl+M)" onClick={() => setMode("auto")}>
        AUTO
      </button>
      <button type="button" role="radio" aria-checked={ui.mode === "manual"} classList={{ on: ui.mode === "manual", m: ui.mode === "manual" }} title="Manual: the panels open and you set things yourself; what you set is locked (Ctrl+M)" onClick={() => setMode("manual")}>
        MANUAL
      </button>
    </div>
  );
}

/**
 * Whether a panel has the control for one of Auto's values: the Export panel's Shape, for a film made from
 * its script (0.9.0: the panels keep no fields that save nowhere). Otherwise the chat changes it.
 */
const inPanel = (id: string) => id === "size" && exportWhat() === "film";

/** `shape`: the readout's entry is the edit's size and frame rate (a film cut on the Edit timeline), not the film's setting. */
function explain(el: HTMLElement, id: string, shape: ReturnType<typeof editShape> = null) {
  const s = settings[id];
  const r = el.getBoundingClientRect();
  const dockName: Record<string, string> = { export: "the Export panel", look: "the Look panel", mixer: "the Audio mixer" };
  openOverlay({
    x: r.left - 30,
    y: r.top - 8,
    up: true,
    width: 300,
    render: () => (
      <div class="ml">
        <div class="pr top">
          <span class="ml-l">
            <Show
              when={shape}
              fallback={
                <>
                  <b>
                    {s.label}: {s.value}
                  </b>
                  <small>{s.why}</small>
                </>
              }
            >
              {(e) => (
                <>
                  <b data-readout-edit-what>
                    The edit: {e().width}×{e().height} at {e().fps} frames a second
                  </b>
                  <small>{RATE_FROM}</small>
                </>
              )}
            </Show>
          </span>
        </div>
        <hr />
        <Show when={shape}>
          <div
            class="pr"
            title="Opens Export video, which makes the video at this size and frame rate (Ctrl+E)"
            onClick={() => {
              closeOverlay();
              openExport();
            }}
          >
            <span class="mi">
              <I n="publish" s="s" />
            </span>
            <span class="ml-l">
              Open Export video<small>The video is made at this size and frame rate</small>
            </span>
          </div>
        </Show>
        <div
          class="pr"
          onClick={() => {
            closeOverlay();
            startInComposer(shape ? "Change the edit's size and frame rate to " : `Change the ${s.label.toLowerCase()} to `);
          }}
        >
          <span class="mi">
            <I n="note" s="s" />
          </span>
          <span class="ml-l">
            Change it in chat<small>Starts a request in the composer</small>
          </span>
        </div>
        <Show when={inPanel(id)}>
          <div
            class="pr"
            onClick={() => {
              closeOverlay();
              manualFor(s.dock);
            }}
          >
            <span class="mi">
              <I n="unlock" s="s" />
            </span>
            <span class="ml-l">
              Switch to Manual<small>Opens {dockName[s.dock] ?? "its dock"} with this control</small>
            </span>
          </div>
        </Show>
      </div>
    ),
  });
}

function Readout(props: { narrow: boolean }) {
  return (
    <Show
      when={ui.mode === "manual"}
      fallback={
        <div class="ro">
          <For each={readout().slice(0, props.narrow ? 4 : 5)}>
            {([text, id], i) => (
              <>
                <Show when={i() > 0}>
                  <i>·</i>
                </Show>
                {/* A film cut on the Edit timeline: the size and frame rate are its edit's, as Export video says them. */}
                <Show
                  when={id === "size" && editShape()}
                  fallback={
                    <button type="button" title={`${settings[id].why} Click to change it.`} onClick={(e) => explain(e.currentTarget, id)}>
                      {text}
                    </button>
                  }
                >
                  {(s) => (
                    <button type="button" data-readout-edit title="The edit's size and frames a second: what Export video makes. Click for more." onClick={(e) => explain(e.currentTarget, id, s())}>
                      {s().width}×{s().height} · {s().fps}
                    </button>
                  )}
                </Show>
              </>
            )}
          </For>
        </div>
      }
    >
      <div class="ro">
        <Show when={pinnedWords().length + handCount()} fallback={<span class="faint">Nothing set by hand yet: change a control in a panel and it is locked</span>}>
          <span class="lk">
            <I n="lock" s="xs" />
            {pinnedWords().length + handCount()} set by you
          </span>
          <For each={[...pinnedWords(), ...handWords()]}>
            {(w) => (
              <>
                <i>·</i>
                <span>{w}</span>
              </>
            )}
          </For>
          <i>·</i>
          <span class="faint">everything else is still automatic</span>
        </Show>
      </div>
    </Show>
  );
}

export const [target, setTarget] = createSignal<"draft" | "review" | "final">("draft");
// A film opens on the cut it is at: a review cut, the final, or a draft.
createRoot(() => createEffect(on(() => film.path, () => setTarget(/^Review cut/.test(film.cut) ? "review" : /^Final/.test(film.cut) ? "final" : "draft"))));

export function PlayerBar(props: { narrow: boolean }) {
  const i = () => sceneAt(film.playhead);
  const cutVersion = () => film.cut.match(/v\d+/)?.[0] ?? "";
  const pick = (t: "draft" | "review" | "final") => {
    setTarget(t);
    if (!film.path) return;
    // The slice's engine makes one cut, 1080p60 with narration: the Draft.
    if (t === "draft") void makeFilm();
    else void pending.render(film.path, t);
  };
  const busy = () => !!jobFor(film.path);
  return (
    <div class="surf pbar">
      <Scrub />
      <div class="trow">
        <span class="tc num">
          {clock(film.playhead)} <small>/ {clock(film.total)}</small>
        </span>
        <span class="snav">
          <IB n="list" title="Scenes (Ctrl+Alt+S)" onClick={() => COMMANDS["dock.scenes"].run()} />
          <Show when={film.scenes.length} fallback={<span class="muted">No scenes yet</span>}>
            <b>Scene {pad(i() + 1, film.scenes.length)}</b>&nbsp;
            <span class="muted">
              of {film.scenes.length}
              {props.narrow ? "" : ` · ${film.scenes[i()]?.name ?? ""}`}
            </span>
          </Show>
        </span>
        <div class="mid">
          <IB n="first" title="Go to start (Home)" onClick={() => COMMANDS["play.first"].run()} />
          <IB n="prevf" title="Back one frame (Left); J plays backward" onClick={() => COMMANDS["play.prev"].run()} />
          <button type="button" class="playb" title="Play or pause (Space, or J K L)" aria-label={playing() ? "Pause" : "Play"} onClick={() => film.path && toggle()}>
            <I n={playing() ? "pause" : "play"} />
          </button>
          <IB n="nextf" title="Forward one frame (Right); L plays forward" onClick={() => COMMANDS["play.next"].run()} />
          <IB n="last" title="Go to end (End)" onClick={() => COMMANDS["play.last"].run()} />
        </div>
        <span class="grow" />
        <button type="button" class="tbn pl" title="Add a note at the playhead (N)" aria-label="Add note" aria-keyshortcuts="N" onClick={addNote}>
          <I n="noteadd" s="s" />
          <span class="tbn-t">Add note</span> <span class="kbd">N</span>
        </button>
        <IB n="loop" title="Loop the scene (with the native player)" onClick={() => void pending.transport("loop")} />
        <IB n="vol" title="Volume (with the native player)" onClick={() => void pending.transport("volume")} />
        <IB n="full" title="Player only (F11)" onClick={() => void pending.transport("fullscreen")} />
      </div>
      <div class="cstrip">
        <ModeSwitch />
        <Readout narrow={props.narrow} />
        <div class="ctlg" role="radiogroup" aria-label="Cut">
          <button type="button" classList={{ lit: target() === "draft" }} disabled={busy()} title="Make the film: script, voice, render and join, in the shape set under Size (Ctrl+Shift+D)" onClick={() => pick("draft")}>
            Draft
          </button>
          {/* Review cuts and a final render come with the engine (rw-core cuts); 0.1.1 makes one film, the Draft. */}
          <Show when={CUTS_BUILT}>
            <button type="button" classList={{ lit: target() === "review" }} title="Make a review cut (Ctrl+R)" onClick={() => pick("review")}>
              Review cut <Show when={cutVersion()}><small>{cutVersion()}</small></Show>
            </button>
            <button type="button" classList={{ lit: target() === "final" }} title="Final render (Ctrl+Alt+R)" onClick={() => pick("final")}>
              Final render
            </button>
          </Show>
        </div>
        <button type="button" class="tbn pl" title="Publish (Ctrl+Shift+P)" onClick={() => COMMANDS["film.publish"].run()}>
          Publish
        </button>
        <IB n="gear" title="Film settings: open Manual (Ctrl+M)" onClick={() => setMode("manual")} />
      </div>
    </div>
  );
}

/** Review cuts and a final render are not built yet (pending.render is a stub): their buttons stay hidden until they are. */
const CUTS_BUILT = false;

export { shuttle };
