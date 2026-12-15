// Make a Short from this (0.9.2): the Short's name, its shape (9:16, 4:5 or 1:1), the ONE crop
// window every shot is seen through (dragged over a still of the film, or Left / Centre / Right),
// and the part of the edit it holds (the clips selected in the timeline when this film is the one
// open, otherwise typed). The engine cuts the copy's edit to it (rw_studio::timeline::short); the
// window's maths here is the same as there, only to draw the frame.
// The picture's shape and the film's length are the EDIT's (the open edit, or what the host reads
// from the film's edit file), never the Library's narration length. A film with no edit has
// nothing to cut by hand: the dialog says so and offers only the shape for the chat's brief.
import { createMemo, createSignal, For, onMount, Show } from "solid-js";
import { studio, type ShortCut, type ShortSource } from "../engine";
import { ed, sel, view } from "../state/edit";
import { endOf } from "../state/editops";
import { lib } from "../state/library";
import { I } from "../ui/icons";
import { setShortFor, shortFor } from "./actions";
import { Modal } from "./dialogs";
import "../styles/short.css";

export const SHAPES: { id: ShortCut["aspect"]; w: number; h: number; tip: string }[] = [
  { id: "9:16", w: 9, h: 16, tip: "Tall, full screen on a phone: YouTube Shorts, Reels, TikTok" },
  { id: "4:5", w: 4, h: 5, tip: "A little taller than square: LinkedIn and Instagram feeds" },
  { id: "1:1", w: 1, h: 1, tip: "Square: fits any feed" },
];

/** The largest window of a shape inside a picture, as fractions of the picture (as the engine's `short::window`). */
export function shortWindow(shape: { w: number; h: number }, picture: number, across: number, down: number) {
  const want = shape.w / shape.h;
  const [w, h] = want <= picture ? [want / picture, 1] : [1, picture / want];
  const place = (v: number) => (Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : 0.5);
  return { x: place(across) * (1 - w), y: place(down) * (1 - h), w, h };
}

const same = (a: string | null, b: string) => !!a && a.replace(/[\\/]+/g, "/").toLowerCase() === b.replace(/[\\/]+/g, "/").toLowerCase();
const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.round(s % 60)).padStart(2, "0")}`;

export function ShortDialog() {
  const p = shortFor()!;
  const f = p.film;
  // The film open in the Edit view is this one: its picture's shape and its timeline selection are known.
  const open = same(ed.path, f.path) ? view.tl : null;
  const all = open ? open.tracks.flatMap((t) => t.items) : [];
  const picked = all.filter((it) => sel().includes(it.id));
  // Any other film (or the open one with no edit): the host reads its edit file. Until it answers, and if it can't,
  // nothing is assumed about the length: the engine's own check answers when the Short is made.
  const [source, setSource] = createSignal<ShortSource | null>(open ? { edit: true, width: open.width, height: open.height, seconds: all.length ? Math.max(...all.map(endOf)) : 0 } : null);
  if (!open)
    void studio
      .shortSource(f.path)
      .then(setSource)
      .catch(() => {});
  /** The film has no edit: there is nothing to cut by hand, and the copy's brief asks its chat for the Short. */
  const noEdit = () => source()?.edit === false;
  const picture = () => {
    const s = source();
    return s?.edit && s.width > 0 && s.height > 0 ? s.width / s.height : 16 / 9;
  };
  const length = () => (source()?.edit ? source()!.seconds : 0);
  const start = picked.length ? Math.min(...picked.map((it) => it.at)) : 0;
  const end = picked.length ? Math.max(...picked.map(endOf)) : open ? length() : 0;
  const round = (v: number) => Math.round(v * 100) / 100;

  const [name, setName] = createSignal(`${f.name} Short`);
  const [shape, setShape] = createSignal(SHAPES[1]);
  const [across, setAcross] = createSignal(0.5);
  const [down, setDown] = createSignal(0.5);
  const [from, setFrom] = createSignal(String(round(start)));
  const [to, setTo] = createSignal(end > 0 ? String(round(end)) : "");
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const win = createMemo(() => shortWindow(shape(), picture(), across(), down()));
  const range = createMemo(() => {
    const a = Number(from() || 0);
    const b = to().trim() === "" ? null : Number(to());
    if (!Number.isFinite(a) || a < 0 || (b !== null && !Number.isFinite(b))) return { why: "Type the start and the end in seconds." };
    if (b !== null && b - a < 0.1) return { why: "The end comes after the start." };
    if (length() > 0 && a >= length()) return { why: `The edit is ${clock(length())} long. Start before that.` };
    return { from: a, to: b };
  });
  const seconds = () => {
    const r = range();
    if ("why" in r) return null;
    const stop = r.to ?? length();
    return stop > r.from ? Math.min(stop, length() || stop) - r.from : null;
  };

  let still: HTMLDivElement | undefined;
  let box: HTMLInputElement | undefined;
  onMount(() => queueMicrotask(() => (box?.focus(), box?.select())));
  // Dragging puts the window's centre under the pointer, kept inside the picture.
  const dragTo = (e: PointerEvent) => {
    const r = still!.getBoundingClientRect();
    const w = win();
    if (w.w < 1) setAcross(Math.min(1, Math.max(0, ((e.clientX - r.left) / r.width - w.w / 2) / (1 - w.w))));
    if (w.h < 1) setDown(Math.min(1, Math.max(0, ((e.clientY - r.top) / r.height - w.h / 2) / (1 - w.h))));
  };
  const drag = (e: PointerEvent) => {
    if (e.button !== 0) return;
    e.preventDefault();
    still!.setPointerCapture(e.pointerId);
    dragTo(e);
    const move = (m: PointerEvent) => dragTo(m);
    const up = () => {
      still!.removeEventListener("pointermove", move);
      still!.removeEventListener("pointerup", up);
      still!.removeEventListener("pointercancel", up);
    };
    still!.addEventListener("pointermove", move);
    still!.addEventListener("pointerup", up);
    still!.addEventListener("pointercancel", up);
  };
  const nudge = (e: KeyboardEvent) => {
    const step = e.shiftKey ? 0.1 : 0.02;
    const by = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[e.key];
    if (!by) return;
    e.preventDefault();
    setAcross((v) => Math.min(1, Math.max(0, v + by[0])));
    setDown((v) => Math.min(1, Math.max(0, v + by[1])));
  };
  const preset = (v: number) => (win().w < 1 ? setAcross(v) : setDown(v));
  const at = () => (win().w < 1 ? across() : down());
  const tall = () => win().w >= 1 && win().h < 1;

  const go = async () => {
    // With no edit there is no part and no frame to check or send: only the shape goes into the copy's brief.
    const byHand = !noEdit();
    const r = byHand ? range() : { from: 0, to: null };
    if (!name().trim() || busy()) return;
    if ("why" in r) return setError(r.why ?? null);
    setBusy(true);
    setError(null);
    const cut: ShortCut = byHand ? { aspect: shape().id, across: Math.round(across() * 1000) / 1000, down: Math.round(down() * 1000) / 1000, from: r.from, to: r.to } : { aspect: shape().id, across: 0.5, down: 0.5, from: 0, to: null };
    try {
      const made = await studio.duplicate(f.path, p.project, name().trim(), true, cut);
      // Its clips came with it: "AI sets each clip" doesn't ask about them again (state/firstpass.ts), as for a copy.
      if (made) void import("../state/firstpass").then((m) => m.markCopy(made));
      setShortFor(null);
      await p.done(name().trim(), cut, byHand);
    } catch (e) {
      const err = e as { detail?: string; title?: string } | null;
      setError(err?.detail ?? err?.title ?? "The Short could not be made.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      title="Make a Short from this"
      sub={f.name}
      width={560}
      onClose={() => setShortFor(null)}
      foot={
        <>
          <span class="muted shsum" data-short-summary>
            {shape().id}
            <Show when={!noEdit() && seconds() !== null}> · {clock(seconds()!)} long</Show>
          </span>
          <span class="grow" />
          <button type="button" class="tbn big pl" onClick={() => setShortFor(null)}>
            Cancel
          </button>
          <button
            type="button"
            class="pbn big"
            data-short-make
            disabled={busy() || !name().trim()}
            title={noEdit() ? "Makes a copy of this film in the same project, with the shape in its brief for its chat. This film stays as it is." : "Makes the Short as its own film in the same project. This film stays as it is."}
            onClick={() => void go()}
          >
            {noEdit() ? "Make the copy" : "Make the Short"}
          </button>
        </>
      }
    >
      <div class="shd">
        <label class="nfl">
          <span>Name</span>
          <input ref={box} class="nfi" value={name()} aria-label="Name" spellcheck={false} onInput={(e) => setName(e.currentTarget.value)} onKeyDown={(e) => e.key === "Enter" && (e.preventDefault(), void go())} />
        </label>
        <div class="shrow">
          <span class="shl">Shape</span>
          <div class="seg" role="radiogroup" aria-label="Shape">
            <For each={SHAPES}>
              {(s) => (
                <button type="button" role="radio" aria-checked={shape() === s} classList={{ on: shape() === s }} data-short-shape={s.id} title={s.tip} onClick={() => setShape(s)}>
                  {s.id}
                </button>
              )}
            </For>
          </div>
          <span class="grow" />
          <div class="seg" role="group" aria-label="Where the frame sits" style={{ display: noEdit() ? "none" : undefined }}>
            <button type="button" classList={{ on: at() === 0 }} data-short-place="left" title={tall() ? "Keep the top of the picture" : "Keep the left of the picture"} onClick={() => preset(0)}>
              {tall() ? "Top" : "Left"}
            </button>
            <button type="button" classList={{ on: at() === 0.5 }} data-short-place="centre" title="Keep the middle of the picture" onClick={() => preset(0.5)}>
              Centre
            </button>
            <button type="button" classList={{ on: at() === 1 }} data-short-place="right" title={tall() ? "Keep the bottom of the picture" : "Keep the right of the picture"} onClick={() => preset(1)}>
              {tall() ? "Bottom" : "Right"}
            </button>
          </div>
        </div>
        <Show when={noEdit()}>
          <div class="shnote" data-short-noedit>
            This film has no edit yet, so there is nothing to cut by hand. You get a copy of the film with a note in its brief asking for a 60-second {shape().id} Short. Open the copy and ask its chat to make it.
          </div>
        </Show>
        <Show when={!noEdit()}>
        <div class="shstill" ref={still} style={{ "aspect-ratio": String(picture()), "max-width": `${Math.round(300 * picture())}px` }} data-short-still onPointerDown={drag}>
          <Show when={lib.posters[f.path]} fallback={<div class="shblank" />}>
            <img src={lib.posters[f.path]} alt="" draggable={false} />
          </Show>
          <div
            class="shwin"
            tabindex="0"
            role="slider"
            aria-label="The part of the picture the Short keeps"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(at() * 100)}
            data-short-window
            title="Drag to choose the part of the picture the Short keeps. The same frame is used for every shot. Arrow keys move it a little."
            style={{ left: `${win().x * 100}%`, top: `${win().y * 100}%`, width: `${win().w * 100}%`, height: `${win().h * 100}%` }}
            onKeyDown={nudge}
          >
            <span class="shtag">{shape().id}</span>
          </div>
        </div>
        <div class="shhint">One frame for the whole Short. Every shot keeps this part of the picture.</div>
        <div class="shrow">
          <span class="shl">Part of the film</span>
          <label class="shsec" title="Where the Short starts in this film's edit, in seconds">
            <span>From</span>
            <input class="nfi" inputmode="decimal" value={from()} aria-label="Start, in seconds" data-short-from onInput={(e) => setFrom(e.currentTarget.value)} />
          </label>
          <label class="shsec" title="Where the Short ends in this film's edit, in seconds. Leave it empty for the end of the film.">
            <span>to</span>
            <input class="nfi" inputmode="decimal" value={to()} placeholder="end" aria-label="End, in seconds" data-short-to onInput={(e) => setTo(e.currentTarget.value)} />
          </label>
          <span class="muted">seconds</span>
        </div>
        <div class="shhint" data-short-source>
          {picked.length ? "From what is selected in the timeline. Change the seconds to move it." : open ? "The whole edit. Select clips in the timeline first to start from them." : "The whole film. Open the film and select clips in the timeline to start from them."}
        </div>
        </Show>
        <Show when={error()}>
          <div class="nferr" data-short-error>
            <I n="quest" s="s" />
            {error()}
          </div>
        </Show>
      </div>
    </Modal>
  );
}
