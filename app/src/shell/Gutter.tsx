// The bar between two panels (BRIEF: "panels resize by dragging their edges"). Drag it, or focus it
// and press the arrow keys (Shift for bigger steps), to resize; double-click it to put its panel back
// to its default size. Vertical bars move left and right, horizontal ones up and down.
//
// A bar belongs to one panel (its owner) and follows the pointer 1:1: the owner takes exactly what the
// pointer moved, and the panels on the bar's other side give it room in order (the picture or the
// Library's films first, as they fill whatever is left). When the owner or the panels giving room reach
// their least or greatest size, the bar stops there and its line dims (.clamp) while the pointer goes
// on. Where nothing can resize, the gap is drawn plain: no grip, no resize cursor, not a separator (0.9.0).
import { createSignal, onMount, Show } from "solid-js";

/** A panel a bar resizes, or one that gives it room. */
export interface Side {
  el: () => Element | null | undefined;
  /** Sets the panel's size in px. Absent for the panel that fills what the others leave (the picture, the Library's films): it follows by itself. */
  set?: (px: number) => void;
  /** Least size in px; the panel's CSS min-width or min-height counts too. */
  min?: number;
  /** Greatest size in px. */
  max?: number;
  /** False: `min` alone is the least, not the panel's CSS min-height too (the row of docks, whose min-height only keeps .under from squeezing it). */
  css?: boolean;
}

/** What one press on a bar can do, measured on screen when it starts. */
export interface Move {
  /** Puts the bar d px from where it was (+ is right or down) and returns how far it really went. */
  to: (d: number) => number;
  /** The owner's size now, and the least and greatest it can be from here. */
  now: number;
  lo: number;
  hi: number;
}

export interface Split {
  begin: () => Move;
  /** Puts the panel back to its default size (double-click). */
  reset: () => void;
}

/**
 * A bar that resizes `owner`. `after` says the owner is right of or under the bar. `givers` are the panels on
 * the bar's other side, in the order they give room when the owner grows; the first one also takes the room
 * when the owner shrinks. `pushed`: panels past the owner, on its far side, that give way in order once the
 * owner is at its least, so the bar still follows the pointer (the owner moves whole while they shrink).
 * `settle` runs before the first change: it puts the panels' sizes on screen into the saved ones, so a window
 * that squeezed them doesn't make the drag jump.
 */
export function resizer(dir: "v" | "h", owner: Side, after: boolean, givers: Side[], settle?: () => void, pushed: Side[] = []): () => Move {
  return () => {
    const size = (s: Side) => {
      const el = s.el();
      if (!el) return 0;
      const r = el.getBoundingClientRect();
      return dir === "v" ? r.width : r.height;
    };
    const least = (s: Side) => {
      if (s.css === false) return s.min ?? 0;
      const el = s.el();
      const css = el ? parseFloat(getComputedStyle(el)[dir === "v" ? "minWidth" : "minHeight"]) : 0;
      return Math.max(s.min ?? 0, Number.isFinite(css) ? css : 0);
    };
    const o = { at: size(owner), min: least(owner), max: owner.max ?? Infinity };
    const gs = givers.filter((g) => g.el()).map((g) => ({ g, at: size(g), min: least(g), max: g.max ?? Infinity }));
    const room = gs.reduce((a, x) => a + Math.max(0, x.at - x.min), 0);
    const grow = Math.max(0, Math.min(o.max - o.at, room));
    const ps = pushed.filter((p) => p.el()).map((p) => ({ p, at: size(p), min: least(p), moved: false }));
    const own = Math.max(0, o.at - o.min);
    const push = ps.reduce((a, x) => a + Math.max(0, x.at - x.min), 0);
    const shrink = gs.length ? Math.max(0, Math.min(own + push, gs[0].max - gs[0].at)) : 0;
    const sign = after ? -1 : 1;
    let settled = false;
    const to = (d: number) => {
      if (!settled) {
        settled = true;
        settle?.();
      }
      // How much the owner grows (less than 0: shrinks), within what the panels allow.
      const g = Math.max(-shrink, Math.min(grow, sign * d));
      let take = Math.max(0, g);
      gs.forEach((x, i) => {
        const t = Math.min(take, Math.max(0, x.at - x.min));
        take -= t;
        x.g.set?.(x.at - t + (i === 0 && g < 0 ? -g : 0));
      });
      // Past the owner's least, the pushed panels give the rest (each set only once it has moved).
      let rest = Math.max(0, -g - own);
      for (const x of ps) {
        const t = Math.min(rest, Math.max(0, x.at - x.min));
        rest -= t;
        if (t > 0 || x.moved) x.p.set?.(x.at - t);
        x.moved ||= t > 0;
      }
      owner.set?.(g < 0 ? Math.max(o.at + g, Math.min(o.at, o.min)) : o.at + g);
      return sign * g;
    };
    return { to, now: o.at, lo: o.at - shrink, hi: o.at + grow };
  };
}

const STEP = 8;
const BIG = 40;

export default function Gutter(props: { dir: "v" | "h"; split?: Split | null; title?: string; name?: string }) {
  const [hot, setHot] = createSignal(false);
  /** The way the bar can't go any further, while a drag or key press holds it there. */
  const [stop, setStop] = createSignal<"" | "start" | "end">("");
  const [aria, setAria] = createSignal({ now: 0, lo: 0, hi: 0 });
  let el: HTMLDivElement | undefined;
  let flash = 0;
  const at = (e: PointerEvent) => (props.dir === "v" ? e.clientX : e.clientY);
  const held = (want: number, got: number) => setStop(got < want - 0.5 ? "end" : got > want + 0.5 ? "start" : "");
  /** What a screen reader hears: the owner's size and its range, measured again after each change. */
  const refresh = () => {
    const m = props.split?.begin();
    if (m) setAria({ now: Math.round(m.now), lo: Math.round(m.lo), hi: Math.round(m.hi) });
  };
  // 0.9.1: measured once laid out and when the pointer comes over it too, not only on focus (0.9.0's bars
  // said 0, 0 and 0 until focused, which read as bars that couldn't move).
  onMount(() => requestAnimationFrame(refresh));

  const down = (e: PointerEvent) => {
    const split = props.split;
    if (!split || e.button !== 0) return;
    e.preventDefault();
    try {
      el?.setPointerCapture(e.pointerId);
    } catch {
      // A pointer that can't be captured still drags: the window hears it.
    }
    const from = at(e);
    let move: Move | null = null;
    setHot(true);
    document.documentElement.classList.add(props.dir === "v" ? "rsz-v" : "rsz-h");
    const onMove = (m: PointerEvent) => {
      const d = at(m) - from;
      if (!move) {
        if (!d) return;
        move = split.begin();
      }
      held(d, move.to(d));
    };
    const onUp = () => {
      setHot(false);
      setStop("");
      if (move) refresh();
      document.documentElement.classList.remove("rsz-v", "rsz-h");
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };

  const key = (e: KeyboardEvent) => {
    const split = props.split;
    if (!split) return;
    const back = props.dir === "v" ? "ArrowLeft" : "ArrowUp";
    const on = props.dir === "v" ? "ArrowRight" : "ArrowDown";
    if (e.key !== back && e.key !== on) return;
    e.preventDefault();
    e.stopPropagation();
    const d = (e.key === on ? 1 : -1) * (e.shiftKey ? BIG : STEP);
    held(d, split.begin().to(d));
    clearTimeout(flash);
    flash = window.setTimeout(() => setStop(""), 600);
    refresh();
  };

  return (
    <Show when={props.split} fallback={<div class={props.dir === "v" ? "gv gap" : "gh gap"} data-bar={props.name} aria-hidden="true" />}>
      <div
        ref={el}
        class={props.dir === "v" ? "gv" : "gh"}
        classList={{ live: true, hot: hot(), clamp: !!stop() }}
        role="separator"
        tabIndex={0}
        aria-orientation={props.dir === "v" ? "vertical" : "horizontal"}
        aria-label={props.title ?? "Resize"}
        aria-valuenow={aria().now}
        aria-valuemin={aria().lo}
        aria-valuemax={aria().hi}
        title={`${props.title ?? "Drag to resize"}. Double-click for the default size.`}
        data-bar={props.name}
        data-clamp={stop() || undefined}
        onPointerDown={down}
        onPointerEnter={() => {
          if (!hot()) refresh();
        }}
        onKeyDown={key}
        onFocus={refresh}
        onDblClick={() => {
          props.split?.reset();
          refresh();
        }}
      />
    </Show>
  );
}
