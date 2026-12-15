// The docks under the player (Scenes, Scene contents, Audio mixer, Look,
// Export, Jobs, Recorder, Accounts), the Notes and Issues panels, and the
// frame every dock shares: a header that closes, collapses (double-click or
// the arrow) and drags to rearrange the row, unless docks are locked.
import { clips, SessionClips } from "./SessionClips";
import { SessionLayers, SessionLook, SessionMixer } from "./Finish";
import { exportBlocked, ExportForm, startExport } from "./ExportSheet";
import { onEdit, target } from "../state/clipfx";
import { TimelineDock } from "./Timeline";
import { createEffect, createRoot, createSignal, For, type JSX, on, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { chat, isHarness, waitsForAnswer } from "../state/chat";
import { film, mmss, sceneAt, seek, selected, setSelected } from "../state/film";
import { release, setByHand, settings } from "../state/settings";
import { captionStatus, lookNote } from "../state/film02";
import { canMax, DOCK_NAMES, isCollapsed, maxDock, moveRowDock, paneSize, ROW_DOCKS, setDock, setMaxDock, toggleCollapsed, ui, type DockId } from "../state/ui";
import { addScene, moveScenesBy, noteFocus, noteState, removeScenes, saveNote, stopJob, tell } from "../shell/actions";
import { finishText, jobFor, jobs, lastJobFor, took } from "../state/jobs";
import { openFilm } from "../state/film";
import { setUi } from "../state/ui";
import { menuAt } from "../shell/overlay";
import { templateName, thumb } from "../ui/art";
import { I, IB } from "../ui/icons";
import { RecorderPanel } from "./Recorder";
import { PublishPanel } from "./Publish";
import { MixerBody, mixerSub } from "./Sound";
import { addMusic, editFilm } from "../state/addmusic";
import { AssetsDock } from "./Assets";
import { TranscriptDock } from "./Transcript";
import { ScopesDock } from "./Scopes";

/* ------------------------------------------------------------ the frame */

let dragging: DockId | null = null;

/** `minWidth`: the least a row dock is dragged to when it isn't one width for all its states (Scopes: by its panes). */
export function DockFrame(props: { id: DockId; sub?: string; width?: number; minWidth?: number; grow?: boolean; children: JSX.Element; row?: boolean; head?: JSX.Element }) {
  const [over, setOver] = createSignal(false);
  // A row dock dragged to a width by the bars between docks (Studio.tsx) keeps it, and no longer fills the row.
  const set = () => (ROW_DOCKS.includes(props.id) ? paneSize("studio", props.id) : undefined);
  const w = () => set() ?? props.width;
  return (
    <Show
      when={!isCollapsed(props.id)}
      fallback={
        <button type="button" class="surf dock folded" title={`${DOCK_NAMES[props.id]}: click to open`} onClick={() => toggleCollapsed(props.id)}>
          <I n="cr" s="xs" />
          <span>{DOCK_NAMES[props.id]}</span>
        </button>
      }
    >
      <div
        class="surf dock"
        // A row dock nobody dragged gives way with the others, down to its least width, before the row scrolls sideways (0.9.2: shell.css .dock.fit).
        classList={{ over: over(), maxed: maxDock() === props.id && canMax(props.id), fit: ROW_DOCKS.includes(props.id) && set() == null && !props.grow }}
        style={{ width: w() ? `${w()}px` : undefined, "min-width": props.minWidth ? `${props.minWidth}px` : undefined, flex: props.grow && set() == null ? "1 1 0" : undefined }}
        data-dock={props.id}
        onDragOver={(e) => {
          if (!props.row || !dragging || dragging === props.id) return;
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={(e) => {
          e.preventDefault();
          setOver(false);
          if (dragging && props.row) moveRowDock(dragging, props.id);
          dragging = null;
        }}
      >
        <div
          class="dh"
          draggable={!!props.row && !ui.locked}
          title={props.row && !ui.locked ? "Drag to move this panel; double-click to fold it" : "Double-click to fold this panel"}
          onDragStart={(e) => {
            dragging = props.id;
            e.dataTransfer?.setData("text/plain", props.id);
          }}
          onDragEnd={() => (dragging = null)}
          // A double-click on the header's buttons (Maximize, Restore, close) is theirs: it doesn't fold the dock.
          onDblClick={(e) => {
            if (!(e.target as Element).closest("button")) toggleCollapsed(props.id);
          }}
        >
          <span>{DOCK_NAMES[props.id]}</span>
          <Show when={props.sub}>
            <span class="sub">{props.sub}</span>
          </Show>
          <span class="grow" />
          {props.head}
          {/* 0.9.1: a panel under the player can have the whole player column, to show all it holds. */}
          <Show when={canMax(props.id) && ui.view === "studio"}>
            <Show
              when={maxDock() === props.id}
              fallback={<IB n="full" class="dmax" title={`Maximize ${DOCK_NAMES[props.id]}: it fills the player area until you restore it (Esc)`} onClick={() => setMaxDock(props.id)} />}
            >
              <button type="button" class="tbn sm pl dmax" title={`Put ${DOCK_NAMES[props.id]} back in its place (Esc)`} onClick={() => setMaxDock(null)}>
                <I n="unfull" s="xs" />
                Restore
              </button>
            </Show>
          </Show>
          <IB n="x" title={`Close ${DOCK_NAMES[props.id]} (the Panels menu reopens it)`} onClick={() => setDock(props.id, false)} disabled={ui.locked} />
        </div>
        {props.children}
      </div>
    </Show>
  );
}

const AM = () => (
  <span class="am" title="Automatic: the studio chooses this">
    A
  </span>
);
function Pin(props: { id: string }) {
  return (
    <Show when={settings[props.id].pinned} fallback={<AM />}>
      <button type="button" class="pn" title="Set by you. Click to let Auto choose it again." onClick={() => release(props.id)}>
        <I n="lock" s="xs" />
      </button>
    </Show>
  );
}

/** A setting's field: shows the value; a click lists the choices; choosing pins it. */
function Field(props: { id: string; swatch?: string }) {
  const s = () => settings[props.id];
  return (
    <div class="fr m">
      <label>{s().label}</label>
      <button
        type="button"
        class="fs"
        classList={{ pinned: s().pinned }}
        title={s().why}
        onClick={(e) =>
          menuAt(e.currentTarget, () => s().options.map((o) => ({ label: o, checked: o === s().value, run: () => setByHand(props.id, o) })), { width: Math.max(160, e.currentTarget.offsetWidth) })
        }
      >
        <Show when={props.swatch}>
          <span class="sw">
            <i class="swl" style={{ background: props.swatch }} />
          </span>
        </Show>
        <span class="ell">{s().value}</span>
        <I n="cd" s="xs" />
      </button>
      <Pin id={props.id} />
    </div>
  );
}

/* ------------------------------------------------------------ Scenes */

function sceneState(i: number): "ok" | "run" | "wait" | "none" {
  const n = String(i + 1).padStart(2, "0");
  const id = film.scenes[i]?.id;
  const work = (jobFor(film.path) ?? lastJobFor(film.path))?.scenes.find((s) => s.id === id);
  if (jobFor(film.path) && work && work.render !== "rendered" && work.render !== "skipped") return "run";
  const thread = chat.threads[film.path ?? ""] ?? [];
  if (thread.some((p) => p.kind === "question" && p.options?.length && p.where?.startsWith(`Scene ${n}`))) return "wait";
  return film.media?.scenes.find((s) => s.id === id)?.video ? "ok" : "none";
}

/** A film made by its chats (a film session with no Reelwright script). */
const sessionFilm = () => !!film.path && !film.scenes.length && isHarness(film.path);
/** The Look and Mixer docks show the clip tools: a session film's clip, or (0.8.0) the selected timeline clip while the player shows the Edit dock's preview. */
const clipTools = () => sessionFilm() || (!!film.path && onEdit());
/** The panel header's words for a clip in the edit (0.9.2): which clip the tools change. */
const editSub = () => (target().name ? `${target().name} in the edit` : "A clip in the edit");

/** Scenes: a session film's clips (0.5), else the script's scenes. */
export function ScenesDock(props: { width: number }) {
  return (
    <Show when={sessionFilm()} fallback={<ClassicScenesDock width={props.width} />}>
      <DockFrame id="scenes" sub={`Made in this film · ${clips().length}`} width={props.width}>
        <SessionClips />
      </DockFrame>
    </Show>
  );
}

function ClassicScenesDock(props: { width: number }) {
  let anchor = 0;
  const click = (e: MouseEvent, i: number) => {
    const id = film.scenes[i].id;
    if (e.ctrlKey) setSelected((s) => (s.includes(id) ? s.filter((x) => x !== id) : [...s, id]));
    else if (e.shiftKey) {
      const [a, b] = [anchor, i].sort((x, y) => x - y);
      setSelected(film.scenes.slice(a, b + 1).map((s) => s.id));
    } else {
      setSelected([id]);
      anchor = i;
    }
  };
  const info = () => {
    const sel = film.scenes.filter((s) => selected().includes(s.id));
    if (sel.length > 1) return `${sel.length} selected · ${mmss(sel.reduce((a, s) => a + s.seconds, 0))}`;
    return `${film.scenes.length} scenes · ${mmss(film.total)}`;
  };
  const noteMark = (i: number) => {
    const s = film.scenes[i];
    return film.notes.find((n) => n.state !== "fixed" && n.t >= s.start && n.t < s.start + s.seconds)?.n;
  };
  return (
    <DockFrame id="scenes" width={props.width} row>
      <div class="ls" role="listbox" aria-multiselectable="true" aria-label="Scenes">
        <For each={film.scenes}>
          {(s, i) => (
            <div
              class="rw"
              role="option"
              aria-selected={selected().includes(s.id)}
              classList={{ on: sceneAt(film.playhead) === i(), sel: selected().includes(s.id) && sceneAt(film.playhead) !== i() }}
              onClick={(e) => click(e, i())}
              onDblClick={() => seek(s.start)}
            >
              <Show when={sceneState(i()) !== "wait"} fallback={<span class="waitm"><I n="pausec" s="s" /></span>}>
                <span class="dot" classList={{ ok: sceneState(i()) === "ok", run: sceneState(i()) === "run" }} />
              </Show>
              <span class="mth" innerHTML={thumb(i(), s.name, s.chapter)} />
              <span class="ell">{s.name}</span>
              <Show when={noteMark(i())}>
                <span class="npm">{noteMark(i())}</span>
              </Show>
              <Show when={sceneState(i()) === "wait"}>
                <span class="npm">?</span>
              </Show>
              <span class="t num">{mmss(s.seconds)}</span>
            </div>
          )}
        </For>
        <Show when={!film.scenes.length}>
          <div class="dempty">No scenes yet. They appear when the script is written.</div>
        </Show>
      </div>
      <div class="tb2">
        <IB n="plus" title="Add a scene after the selection (Edit > Undo removes it)" disabled={!film.scenes.length || !!jobFor(film.path)} onClick={() => addScene()} />
        <IB n="minus" title="Remove the selected scenes (Edit > Undo puts them back)" disabled={!selected().length || !!jobFor(film.path)} onClick={() => void removeScenes()} />
        <IB n="up" title="Move the selected scenes up" disabled={!selected().length || !!jobFor(film.path)} onClick={() => void moveScenesBy(-1)} />
        <IB n="down" title="Move the selected scenes down" disabled={!selected().length || !!jobFor(film.path)} onClick={() => void moveScenesBy(1)} />
        <span class="inf">{info()}</span>
      </div>
    </DockFrame>
  );
}

/* ------------------------------------------------------------ Scene contents */

const [hidden, setHidden] = createStore<Record<string, boolean>>({});
const [locked, setLocked] = createStore<Record<string, boolean>>({});

/** Layers: a session film's titles, text and logos over the clip (0.5.3); a scene's elements otherwise. */
export function ContentsDock(props: { width: number }) {
  return (
    <Show when={clipTools()} fallback={<ClassicContentsDock width={props.width} />}>
      <DockFrame id="contents" sub={onEdit() ? editSub() : "Titles, text and logos over the clip"} width={props.width} row>
        <SessionLayers />
      </DockFrame>
    </Show>
  );
}

function ClassicContentsDock(props: { width: number }) {
  const scene = () => film.scenes[sceneAt(film.playhead)];
  const rows = () => {
    const s = scene();
    if (!s) return [];
    const out: { key: string; icon: string; kind: string; text: string }[] = [];
    s.narration.forEach((t, i) => out.push({ key: `${s.id}.n${i}`, icon: "voice", kind: "Narration", text: t }));
    s.onScreen.forEach((t, i) => out.push({ key: `${s.id}.o${i}`, icon: /^\d/.test(t) ? "hash" : "text", kind: /^\d/.test(t) ? "Number" : "On screen", text: t }));
    if (s.template) out.push({ key: `${s.id}.a`, icon: "cube", kind: "Asset", text: templateName(s.template) });
    return out;
  };
  const words = () => scene()?.narration.join(" ").split(/\s+/).filter(Boolean).length ?? 0;
  return (
    <DockFrame id="contents" sub={scene() ? `Scene ${String(sceneAt(film.playhead) + 1).padStart(2, "0")}` : ""} width={props.width} row>
      <div class="ls">
        <For each={rows()}>
          {(r) => (
            <div class="rw" classList={{ dim: hidden[r.key] }}>
              <span class="ty">
                <I n={r.icon} s="s" />
              </span>
              <span class="q">{r.kind}</span>
              <span class="ell">{r.text}</span>
              <span class="tg">
                <button type="button" class="tgb" classList={{ off: hidden[r.key] }} title={hidden[r.key] ? "Show" : "Hide"} onClick={() => setHidden(r.key, (h) => !h)}>
                  <I n={hidden[r.key] ? "eyeoff" : "eye"} s="s" />
                </button>
                <button type="button" class="tgb" classList={{ off: !locked[r.key] }} title={locked[r.key] ? "Locked: the studio leaves it alone" : "Lock it"} onClick={() => setLocked(r.key, (l) => !l)}>
                  <I n={locked[r.key] ? "lock" : "unlock"} s="s" />
                </button>
              </span>
            </div>
          )}
        </For>
      </div>
      <div class="tb2">
        <IB n="plus" title="Add an element" onClick={() => tell("Not built yet: scene elements (rw-core element_add)", "stub")} />
        <IB n="minus" title="Remove the element" onClick={() => tell("Not built yet: scene elements (rw-core element_remove)", "stub")} />
        <IB n="gear" title="Element settings" onClick={() => tell("Not built yet: element settings", "stub")} />
        <IB n="up" title="Move up" onClick={() => tell("Not built yet: element order (rw-core element_move)", "stub")} />
        <IB n="down" title="Move down" onClick={() => tell("Not built yet: element order (rw-core element_move)", "stub")} />
        <span class="inf">
          {scene() ? mmss(scene()!.seconds) : "0:00"} · {words()} words
        </span>
      </div>
    </DockFrame>
  );
}

/* ------------------------------------------------------------ Audio mixer */

// The film engine's mix (rw film mix): Auto or Manual, the narration and each
// music track with its level and credit (studio/Sound.tsx).
export function MixerDock(props: { width: number }) {
  return (
    <DockFrame id="mixer" sub={onEdit() ? editSub() : sessionFilm() ? "The clip in the player" : mixerSub()} width={props.width} row>
      <Show
        when={!clipTools()}
        fallback={
          <>
            <SessionMixer />
            {/* 0.9.2: a film with an edit plays its timeline, so music goes on an audio track there. */}
            <Show when={editFilm()}>
              <button type="button" class="tbn" data-action="add-music" title="Search free music (CC0 and CC BY, with its credit) or pick a file of your own; it goes on an audio track at the playhead" onClick={() => addMusic()}>
                <I n="plus" s="s" />
                Add music…
              </button>
            </Show>
          </>
        }
      >
        <MixerBody />
      </Show>
    </DockFrame>
  );
}

/* ------------------------------------------------------------ Look and Export */

/** On screen for the user: shown, with a size, and not under another panel or clipped by a folded one. */
function onScreen(el: Element | null) {
  if (!el?.checkVisibility()) return false;
  const r = el.getBoundingClientRect();
  if (r.width < 1 || r.height < 1) return false;
  const hit = document.elementFromPoint(r.left + Math.min(8, r.width / 2), r.top + r.height / 2);
  return !!hit && el.contains(hit);
}
// A look note (a value the chat put back because the user set it by hand, or one that could not be saved)
// is said under its field in the Look panel. When that isn't on screen (the panel closed or folded, or the
// row of panels under the player folded to its headers), or the value has no field in a panel (the shape),
// the status line says it too. The AI switch's goes on the Edit timeline's note line (FirstPass.tsx).
createRoot(() =>
  createEffect(
    on(
      lookNote,
      (note) => {
        if (!note || note.id === "ai") return;
        requestAnimationFrame(() => {
          if (lookNote() !== note || onScreen(document.querySelector("[data-look-note]"))) return;
          tell(note.text.replace(/, or change (it|them) here\.$/, (_m, it) => (note.id === "captions" ? `, or change ${it} in the Look panel.` : ".")));
        });
      },
      { defer: true },
    ),
  ),
);

export function LookDock(props: { width: number }) {
  return (
    <DockFrame id="look" sub={onEdit() ? editSub() : undefined} width={props.width} row>
      <Show when={!clipTools()} fallback={<SessionLook />}>
      <div class="form">
        {/* 0.9.0: Look, Cuts, Type and Colors were shown here but kept nowhere; they are gone until the film engine has them. */}
        <div class="fnote" data-look-clip-hint>
          A clip's look (exposure, color, LUT and the rest) is set here once the clip is selected on the Edit timeline.
        </div>
        <Field id="captions" />
        <div class="fnote" data-captions-status>
          {captionStatus()}
        </div>
        <Show when={lookNote()?.id === "captions"}>
          <div class="fnote" data-look-note>
            {lookNote()!.text}
          </div>
        </Show>
      </div>
      </Show>
    </DockFrame>
  );
}

export function ExportDock(props: { width: number; grow?: boolean }) {
  // The same choices as Export video (0.9.0): what is exported, its format, where it is saved, and Start.
  return (
    <DockFrame id="export" width={props.width} grow={props.grow} row>
      <div class="form">
        <ExportForm />
        <div class="xgo">
          <span class="faint">{exportBlocked() ?? ""}</span>
          <button type="button" class="pbn" data-export-start title="Make the video file with the choices above, in the folder shown" disabled={!!exportBlocked()} onClick={startExport}>
            <I n="playc" s="xs" />
            Export video
          </button>
        </div>
      </div>
    </DockFrame>
  );
}

/* ------------------------------------------------------------ Jobs, Recorder, Accounts */

const JOB_WORD: Record<string, string> = { done: "Made", legacy_review: "Saved draft needs its original inputs", awaiting_review: "Waiting for your review", awaiting_user: "Waiting for your answer", needs_sign_in: "Needs a sign-in", provider_limit: "Paused at the plan's usage limit", request_changed: "Not started: the request changed since it paused", failed: "Stopped with a problem", cancelled: "Stopped" };

/** Every film job this session: running ones with their finish time and Stop, then the finished ones. */
export function JobsDock(props: { width: number }) {
  const sorted = () => [...jobs.list].sort((a, b) => Number(b.state === "running") - Number(a.state === "running") || b.started_ms - a.started_ms);
  return (
    <DockFrame id="jobs" sub={jobs.list.some((j) => j.state === "running") ? `${jobs.list.filter((j) => j.state === "running").length} running` : ""} width={props.width} row>
      <div class="ls">
        <For each={sorted()} fallback={<div class="dempty">Nothing is running. Making a film shows here with its finish time.</div>}>
          {(j) => (
            <div
              class="jobr2"
              classList={{ fin: j.state !== "running" }}
              title={j.error ? `${j.error.title}. ${j.error.detail} ${j.error.fix}` : j.log ?? ""}
              onDblClick={() => {
                setUi("view", "studio");
                if (film.path !== j.film) void openFilm(j.film, j.film_name);
              }}
            >
              <span class="dot" classList={{ run: j.state === "running", ok: j.state === "done", wait: j.state.startsWith("awaiting") || j.state === "needs_sign_in" || j.state === "provider_limit" }} />
              <span class="jt">
                <b class="ell">{j.film_name}</b>
                <Show when={j.caption_save_error}>{(error) => <span class="muted" title={error().detail}>Caption setting could not be saved</span>}</Show>
                <span class="muted ell">{j.state === "running" ? j.text : `${JOB_WORD[j.state] ?? j.state}${j.state === "done" ? ` · ${j.rendered.length ? `rendered ${j.rendered.join(", ")}` : "nothing new"}` : ""}`}</span>
              </span>
              <Show
                when={j.state === "running"}
                fallback={<span class="faint jtt">{took(j.seconds)}</span>}
              >
                <span class="bar">
                  <i style={{ width: `${Math.round(j.fraction * 100)}%` }} />
                </span>
                <span class="faint jtt">{finishText(j)}</span>
                <IB n="stopi" title="Stop; finished scenes are kept" onClick={() => void stopJob(j.id)} />
              </Show>
            </div>
          )}
        </For>
      </div>
    </DockFrame>
  );
}

export function RecorderDock(props: { width: number }) {
  return (
    <DockFrame id="recorder" width={props.width} row>
      <RecorderPanel />
    </DockFrame>
  );
}

/** BRIEF item 8: the Publish dock (destinations, the text, review cards), over rw-publish. */
export function AccountsDock(props: { width: number }) {
  return (
    <DockFrame id="accounts" sub={film.path ? film.name : ""} width={props.width} row>
      <PublishPanel />
    </DockFrame>
  );
}

/* ------------------------------------------------------------ Notes and Issues */

/** The film's notes (its notes.json), and a field that pins a new one at the playhead. */
export function NotesPanel() {
  let field: HTMLInputElement | undefined;
  createEffect(on(noteFocus, (n) => n && queueMicrotask(() => field?.focus())));
  return (
    <div class="notesw">
      <div class="noteadd">
        <span class="t0 num">{mmss(film.playhead)}</span>
        <input
          ref={field}
          placeholder={film.path ? "A note at the playhead, then Enter" : "Open a film to pin notes"}
          disabled={!film.path}
          aria-label="New note at the playhead"
          onKeyDown={(e) => {
            if (e.key === "Enter" && e.currentTarget.value.trim()) {
              void saveNote(e.currentTarget.value);
              e.currentTarget.value = "";
            }
            if (e.key === "Escape") e.currentTarget.blur();
          }}
        />
      </div>
      <div class="ls notes">
        <For each={film.notes} fallback={<div class="dempty">No notes. Press N at any moment, type it, and press Enter.</div>}>
          {(n) => (
            <div class="rw" onClick={() => seek(n.t)}>
              <span class="npm" classList={{ done: n.state === "fixed" }}>
                {n.n}
              </span>
              <span class="t0 num">{mmss(n.t)}</span>
              <span class="ell">{n.text}</span>
              <button
                type="button"
                class="t lnk"
                title="Mark it fixed, or open again"
                onClick={(e) => {
                  e.stopPropagation();
                  void noteState(n.n, n.state === "fixed" ? "open" : "fixed");
                }}
              >
                {n.state === "fixed" ? "fixed" : n.state === "act" ? "being fixed" : "open"}
              </button>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}

/** The film's chat questions still waiting for an answer: the Issues panel's list, and the count on its tab. */
export const openIssues = () => (chat.threads[film.path ?? ""] ?? []).filter(waitsForAnswer);

/**
 * From the Issues list to the question itself: the Director's chat, the question's card in view,
 * and its answer field focused (a typed question); a card answered by its options or buttons takes
 * the focus itself, so Tab reaches them and nothing is chosen by a stray Enter.
 */
export function answerInChat(qid: string) {
  setUi("directorTab", "director");
  requestAnimationFrame(() => {
    const card = document.querySelector<HTMLElement>(`.director [data-qid="${CSS.escape(qid)}"]`);
    if (!card) return;
    card.scrollIntoView({ block: "center" });
    const field = card.querySelector<HTMLInputElement>('input[aria-label="Your answer"]');
    if (field) return field.focus();
    card.tabIndex = -1;
    card.focus();
  });
}

export function IssuesPanel() {
  return (
    <div class="ls notes" data-issues>
      <For each={openIssues()} fallback={<div class="dempty">No issues. Checks run on every render: flicker, overlap, numbers, loudness.</div>}>
        {(q) => (
          <div class="rw issue" data-issue>
            <span class="waitm">
              <I n="quest" s="s" />
            </span>
            <span class="issuebody">
              <span class="issueq">
                <b>{q.who}</b> · {q.text}
              </span>
              <span class="issuemeta">
                <span class="issuewhere">{q.where}</span>
                <Show when={q.qid}>
                  {(qid) => (
                    <button type="button" class="t lnk" data-answer-in-chat title="Show this question in the chat, ready to answer" onClick={() => answerInChat(qid())}>
                      Answer in the chat
                    </button>
                  )}
                </Show>
              </span>
            </span>
          </div>
        )}
      </For>
    </div>
  );
}

export const ROW_PARTS: Record<string, (w: number) => JSX.Element> = {
  scenes: (w) => <ScenesDock width={w} />,
  contents: (w) => <ContentsDock width={w} />,
  effects: (w) => (
    <DockFrame id="effects" sub="Layers and keyframes of the film's Blender shots" width={w} row grow>
      <TimelineDock />
    </DockFrame>
  ),
  mixer: (w) => <MixerDock width={w} />,
  look: (w) => <LookDock width={w} />,
  scopes: (w) => <ScopesDock width={w} />,
  export: (w) => <ExportDock width={w} grow />,
  assets: (w) => <AssetsDock width={w} />,
  transcript: (w) => <TranscriptDock width={w} />,
  jobs: (w) => <JobsDock width={w} />,
  recorder: (w) => <RecorderDock width={w} />,
  accounts: (w) => <AccountsDock width={w} />,
};
export const ROW_WIDTHS: Record<string, number> = { scenes: 222, contents: 248, effects: 680, mixer: 300, look: 216, scopes: 540, export: 190, assets: 270, transcript: 560, jobs: 380, recorder: 340, accounts: 600 };
