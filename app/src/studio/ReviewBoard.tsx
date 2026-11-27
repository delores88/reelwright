// Storyboard review (BRIEF item 4): a grid of scene cards (poster frame from
// the scene's render, narration, on-screen text, length), drag to reorder,
// and the board played as an animatic: each scene's render with its
// narration, in the board's order. It ends in Ask for changes or Approve.
//
// When the film engine presented the storyboard (a stop or a notice, or
// `rw film review`), the cards are its content: the scenes, their order and
// narration exactly as presented, with posters and lengths from the film by
// scene id. Approve sends the engine's revision (StageGate.tsx). Dragging a
// card moves that scene in the script (rw-core move_scene; Edit > Undo moves
// it back); after a move the presented storyboard is out of date until the
// film is made again, and the engine refuses the old revision.
import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js";
import { isPreview, mediaUrl, type BoardScene } from "../engine";
import { film } from "../state/film";
import { jobFor } from "../state/jobs";
import { closeReview, review, spoken } from "../state/review";
import { startInComposer } from "../state/chat";
import { setDock, isOpen } from "../state/ui";
import { moveSceneBefore } from "../shell/actions";
import { seedOf, thumb } from "../ui/art";
import { I, IB } from "../ui/icons";
import { ModeSwitch } from "./Player";
import { GateActions, GateNote } from "./StageGate";

const two = (i: number) => String(i + 1).padStart(2, "0");

/** The selected cards (Ask for changes names them). */
const [picked, setPicked] = createSignal<string[]>([]);

type Shown = BoardScene & { changed?: boolean };
/** The words a template shows on screen, from its parameters as the engine presented them. */
function onScreen(params: Record<string, unknown>): string[] {
  return ["eyebrow", "title", "subtitle", "text", "caption", "label", "unit"].map((k) => params[k]).filter((v): v is string => typeof v === "string" && !!v.trim());
}
/**
 * The cards: the engine's presented scenes (order, narration, template and
 * on-screen words) when there is a gate, each with its poster, render, voice
 * and length from the film by id; otherwise the film's storyboard as it is.
 * `changed` marks a card whose scene no longer reads as presented.
 */
function cards(board: BoardScene[], content: Record<string, unknown> | undefined): Shown[] {
  const presented = Array.isArray(content?.scenes) ? (content!.scenes as Record<string, unknown>[]) : null;
  if (!presented) return board;
  return presented.map((p) => {
    const id = String(p.id ?? "");
    const now = board.find((b) => b.id === id);
    const narration = Array.isArray(p.narration) ? (p.narration as unknown[]).map(String) : [];
    const params = (p.params ?? {}) as Record<string, unknown>;
    const words = narration.join(" ").split(" ").filter(Boolean).length;
    return {
      id,
      name: now?.name ?? onScreen(params)[0] ?? id,
      template: String(p.template ?? now?.template ?? ""),
      narration,
      on_screen: onScreen(params),
      seconds: now?.seconds ?? Math.max(1, words / 2.6),
      estimated: now ? now.estimated : true,
      start: now?.start ?? null,
      render: now?.render ?? null,
      poster: now?.poster ?? null,
      voice: now?.voice ?? null,
      // A scene that is gone from the script now, or reads differently. (A film whose script cannot be read shows no marks.)
      changed: board.length > 0 && (!now || now.narration.join(" ") !== narration.join(" ")),
    };
  });
}

function Card(props: { s: Shown; i: number; on: boolean; dragging: boolean; onPick: (e: MouseEvent) => void }) {
  const poster = () => (props.s.poster ? mediaUrl(props.s.poster) : null);
  return (
    <div
      class="sbc"
      classList={{ on: props.on, drag: false, gone: props.dragging }}
      data-scene={props.s.id}
      onClick={props.onPick}
      draggable="true"
      onDragStart={(e) => {
        e.dataTransfer?.setData("application/x-rw-scene", props.s.id);
        if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
      }}
    >
      <div class="th">
        <Show when={poster()} fallback={<div class="phs" innerHTML={thumb(seedOf(props.s.id + props.s.name) % 17, props.s.name)} />}>
          {(url) => <img class="phs real" src={url()} alt="" draggable={false} />}
        </Show>
        <Show when={props.s.changed}>
          <span class="chg" title="The script reads differently now than when the storyboard was presented">changed since it was presented</span>
        </Show>
        <Show when={!props.s.render && !props.s.changed}>
          <span class="sbnr">{props.s.voice ? "Voiced, not rendered" : "Not rendered yet"}</span>
        </Show>
      </div>
      <h4>
        <span class="n num">{two(props.i)}</span>
        <span class="ell">{props.s.name}</span>
        <span class="t num">
          {props.s.estimated ? "≈" : ""}
          {spoken(props.s.seconds)}
        </span>
      </h4>
      <p>{props.s.narration.join(" ")}</p>
      <div class="os">On screen: {props.s.on_screen.join(" · ") || "nothing"}</div>
    </div>
  );
}

/** The animatic: each scene's render (muted picture) with its narration, in the board's order. */
function Animatic(props: { scenes: BoardScene[]; onClose: () => void }) {
  const [i, setI] = createSignal(0);
  const [playing, setPlaying] = createSignal(true);
  const [t, setT] = createSignal(0);
  let audio: HTMLAudioElement | undefined;
  let video: HTMLVideoElement | undefined;
  let clock = 0;
  const cur = () => props.scenes[i()];
  const total = () => props.scenes.reduce((a, s) => a + s.seconds, 0);
  const before = () => props.scenes.slice(0, i()).reduce((a, s) => a + s.seconds, 0);
  const next = () => (i() + 1 < props.scenes.length ? (setI(i() + 1), setT(0)) : (setPlaying(false), setT(cur().seconds)));
  // A scene without narration (not voiced yet) holds for its estimated length.
  createEffect(
    on([i, playing], () => {
      window.clearInterval(clock);
      const s = cur();
      if (!s) return;
      if (video) {
        video.currentTime = 0;
        if (playing()) void video.play().catch(() => {});
        else video.pause();
      }
      if (audio && s.voice) {
        if (playing()) void audio.play().catch(() => {});
        else audio.pause();
        return;
      }
      if (playing()) {
        const started = performance.now() - t() * 1000;
        clock = window.setInterval(() => {
          const el = (performance.now() - started) / 1000;
          setT(Math.min(el, s.seconds));
          if (el >= s.seconds) next();
        }, 100);
      }
    }),
  );
  onCleanup(() => {
    window.clearInterval(clock);
    audio?.pause();
    video?.pause();
  });
  return (
    <div class="anim">
      <div class="anst">
        <Show when={cur()?.render} fallback={<Show when={cur()?.poster} fallback={<div class="phs" innerHTML={thumb(seedOf(cur().id + cur().name) % 17, cur().name)} />}>{(p) => <img class="phs real" src={mediaUrl(p())} alt="" />}</Show>}>
          {(r) => <video ref={video} src={mediaUrl(r())} muted playsinline preload="auto" />}
        </Show>
        <Show when={cur()?.voice}>
          {(v) => (
            <audio
              ref={audio}
              src={mediaUrl(v())}
              preload="auto"
              muted={isPreview()}
              onTimeUpdate={(e) => setT(e.currentTarget.currentTime)}
              onEnded={next}
            />
          )}
        </Show>
        <div class="ancap">
          <span class="num">{two(i())}</span> {cur()?.narration.join(" ")}
        </div>
      </div>
      <div class="anbar">
        <IB n={playing() ? "pause" : "play"} title={playing() ? "Pause (Space)" : "Play (Space)"} onClick={() => setPlaying((p) => !p)} />
        <IB n="prevf" title="Previous scene" onClick={() => (setI(Math.max(0, i() - 1)), setT(0))} />
        <IB n="nextf" title="Next scene" onClick={next} />
        <div class="antr">
          <For each={props.scenes}>
            {(s, k) => (
              <button type="button" class="ans" classList={{ on: k() === i(), done: k() < i() }} style={{ flex: `${Math.max(0.5, s.seconds)} 1 0` }} title={`${two(k())} ${s.name}`} onClick={() => (setI(k()), setT(0))}>
                <i style={{ width: k() === i() ? `${Math.min(100, (t() / Math.max(0.1, s.seconds)) * 100)}%` : k() < i() ? "100%" : "0%" }} />
              </button>
            )}
          </For>
        </div>
        <span class="num muted">
          {spoken(before() + t())} / {spoken(total())}
        </span>
        <span class="faint">{props.scenes.filter((s) => s.render).length} of {props.scenes.length} rendered · picture muted, narration plays</span>
        <IB n="x" title="Close the animatic (Esc)" onClick={props.onClose} />
      </div>
    </div>
  );
}

export default function ReviewBoard() {
  const b = () => review.board;
  const scenes = createMemo(() => cards(b()?.scenes ?? [], review.gates.storyboard?.content));
  const changed = () => scenes().filter((s) => s.changed).length;
  const [dragging, setDragging] = createSignal<string | null>(null);
  const [drop, setDrop] = createSignal<{ x: number; y: number; h: number } | null>(null);
  const [anim, setAnim] = createSignal(false);
  let grid: HTMLDivElement | undefined;
  const pick = (id: string, e: MouseEvent) => setPicked((p) => (e.ctrlKey ? (p.includes(id) ? p.filter((x) => x !== id) : [...p, id]) : [id]));
  /** Where a dragged card lands: before the card under the pointer, or after it on its right half. */
  const target = (e: DragEvent) => {
    const el = (e.target as HTMLElement).closest(".sbc") as HTMLElement | null;
    if (!el || !grid) return null;
    const r = el.getBoundingClientRect();
    const after = e.clientX > r.left + r.width / 2;
    const g = grid.getBoundingClientRect();
    setDrop({ x: (after ? r.right + 2 : r.left - 4) - g.left + grid.scrollLeft, y: r.top - g.top + grid.scrollTop, h: r.height });
    return { id: el.dataset.scene!, after };
  };
  const onDrop = (e: DragEvent) => {
    e.preventDefault();
    const id = e.dataTransfer?.getData("application/x-rw-scene");
    const at = target(e);
    setDrop(null);
    setDragging(null);
    if (!id || !at || at.id === id) return;
    // A real edit in the script's own order (the film's scenes): rw-core move_scene, before a scene or to the end.
    const ids = film.scenes.map((s) => s.id);
    if (!ids.includes(id) || !ids.includes(at.id)) return;
    const rest = ids.filter((x) => x !== id);
    const before = at.after ? (rest[rest.indexOf(at.id) + 1] ?? null) : at.id;
    if ((ids[ids.indexOf(id) + 1] ?? null) === before) return;
    void moveSceneBefore(id, before);
  };
  const askChanges = () => {
    if (!isOpen("director")) setDock("director", true);
    const named = picked().length ? `scene${picked().length > 1 ? "s" : ""} ${picked().map((id) => two(scenes().findIndex((s) => s.id === id))).join(", ")}: ` : "";
    startInComposer(`Change the storyboard: ${named}`);
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape" && anim()) {
      e.stopPropagation();
      setAnim(false);
    }
  };
  window.addEventListener("keydown", onKey, true);
  onCleanup(() => window.removeEventListener("keydown", onKey, true));
  return (
    <div class="surf rv board">
      <div class="rvh">
        <button type="button" class="tbn pl" title="Back to the film (Esc)" onClick={closeReview}>
          <I n="cl" s="s" />
          Back to the film
        </button>
        <h1>Storyboard</h1>
        <Show when={b()}>
          <span class="meta">
            {b()!.scenes.length} scene{b()!.scenes.length === 1 ? "" : "s"} · {b()!.estimated ? "about " : ""}
            {spoken(b()!.seconds)}
          </span>
        </Show>
        <span class="grow" />
        <button type="button" class="tbn" disabled={!b()?.scenes.length} title="Each scene's render with its narration, in this order" onClick={() => setAnim(true)}>
          <I n="playc" s="s" />
          Play as an animatic
        </button>
        <span style={{ width: "8px" }} />
        <ModeSwitch />
      </div>
      <Show
        when={b()?.scenes.length}
        fallback={
          <div class="docin">
            <div class="tsub">{review.error ?? (jobFor(film.path) ? "The writer is working on the script; the storyboard follows it." : "There is no script yet, so there are no scenes to show.")}</div>
          </div>
        }
      >
        <Show when={anim()}>
          <Animatic scenes={scenes()} onClose={() => setAnim(false)} />
        </Show>
        <div
          class="grid sbg"
          ref={grid}
          onDragOver={(e) => {
            if (!e.dataTransfer?.types.includes("application/x-rw-scene")) return;
            e.preventDefault();
            target(e);
          }}
          onDragLeave={(e) => e.currentTarget === e.target && setDrop(null)}
          onDragStart={(e) => setDragging((e.target as HTMLElement).closest(".sbc")?.getAttribute("data-scene") ?? null)}
          onDragEnd={() => (setDragging(null), setDrop(null))}
          onDrop={onDrop}
        >
          <For each={scenes()}>{(s, i) => <Card s={s} i={i()} on={picked().includes(s.id)} dragging={dragging() === s.id} onPick={(e) => pick(s.id, e)} />}</For>
          <Show when={drop()}>{(d) => <i class="dropi" style={{ left: `${d().x}px`, top: `${d().y}px`, height: `${d().h}px` }} />}</Show>
        </div>
      </Show>
      <GateNote stage="storyboard" />
      <div class="rvf">
        <div class="sum">
          <span>{picked().length} selected</span>
          <span>
            {b()?.rendered ?? 0} of {b()?.scenes.length ?? 0} rendered
          </span>
          <Show when={changed()}>
            <span data-changed>
              {changed()} scene{changed() === 1 ? "" : "s"} changed since it was presented
            </span>
          </Show>
        </div>
        <span class="grow" />
        <GateActions stage="storyboard" onAsk={askChanges} disabled={changed() > 0} />
      </div>
    </div>
  );
}
