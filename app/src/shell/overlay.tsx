// Menus and popovers: one at a time, drawn above the window, closed by a
// click outside or Escape. Menus (the menu bar's, right-click menus and
// selects) share one renderer with keyboard navigation and submenus.
import { createSignal, For, type JSX, onCleanup, onMount, Show } from "solid-js";
import { I } from "../ui/icons";

export interface MenuItem {
  label?: string;
  icon?: string;
  /** A project colour swatch instead of an icon (a reel colour token like "--c3"). */
  swatch?: string;
  accel?: string;
  /** Right-side text when there is no shortcut ("to the Recycle Bin"). */
  hint?: string;
  run?: () => void;
  disabled?: boolean;
  checked?: boolean;
  sep?: boolean;
  /** A heading row. */
  head?: string;
  sub?: () => MenuItem[];
  /** Two-line rows (label + this). */
  detail?: string;
  /** Information, not an action: normal text, no hover. `**word**` in the label is bold. */
  still?: boolean;
  /** A small accent tag after the label ("suggested"). */
  badge?: string;
}

/** `**bold**` inside menu and chat text. */
export function rich(text: string) {
  return text.split(/\*\*(.+?)\*\*/g).map((part, i) => (i % 2 ? <b>{part}</b> : part));
}

interface Overlay {
  x: number;
  y: number;
  /** Open upward from y (for the composer's pickers). */
  up?: boolean;
  /**
   * The opener's other edge: a menu that doesn't fit on its own side of the opener opens from here, the
   * other way, when there is more room there (as Windows' menus do), instead of sliding over the opener.
   */
  flip?: number;
  /** Align the right edge to x. */
  right?: boolean;
  width?: number;
  class?: string;
  owner?: string;
  menu?: () => MenuItem[];
  render?: () => JSX.Element;
  onClose?: () => void;
}

const [overlay, setOverlay] = createSignal<Overlay | null>(null);
export { overlay };

export function openOverlay(o: Overlay) {
  const prev = overlay();
  prev?.onClose?.();
  setOverlay(o);
}
export function closeOverlay() {
  const prev = overlay();
  setOverlay(null);
  prev?.onClose?.();
}
/** Open a menu under (or above) an element. */
export function menuAt(el: Element, menu: () => MenuItem[], opts: Partial<Overlay> = {}) {
  const r = el.getBoundingClientRect();
  openOverlay({ x: opts.right ? r.right : r.left, y: opts.up ? r.top - 4 : r.bottom + 4, flip: opts.up ? r.bottom + 4 : r.top - 4, menu, ...opts });
}
/** Open a right-click menu at the pointer. */
export function contextMenu(e: MouseEvent, menu: () => MenuItem[], width = 292) {
  e.preventDefault();
  openOverlay({ x: e.clientX, y: e.clientY, menu, width, class: "ctx" });
}

function placeStyle(o: Overlay, el: HTMLElement | undefined): JSX.CSSProperties {
  const w = el?.offsetWidth ?? o.width ?? 240;
  const h = el?.offsetHeight ?? 0;
  let x = o.right ? o.x - w : o.x;
  let up = !!o.up;
  let from = o.y;
  const room = (up: boolean, y: number) => (up ? y - 6 : window.innerHeight - 6 - y);
  if (o.flip != null && h > room(up, from) && room(!up, o.flip) > room(up, from)) {
    up = !up;
    from = o.flip;
  }
  let y = up ? from - h : from;
  x = Math.max(6, Math.min(x, window.innerWidth - w - 6));
  y = Math.max(6, Math.min(y, window.innerHeight - h - 6));
  // A menu above its opener hangs from its bottom edge, so rows that arrive after it opens (the Render
  // menu's graphics-card row) grow it upward, never down over the opener and the pointer on it.
  const at = up ? { top: "auto", bottom: `${window.innerHeight - y - h}px` } : { top: `${y}px`, bottom: "auto" };
  return { left: `${x}px`, ...at, ...(o.width ? { width: `${o.width}px` } : {}) };
}

export function OverlayHost() {
  let box: HTMLDivElement | undefined;
  const [pos, setPos] = createSignal<JSX.CSSProperties>({});
  const place = () => {
    const o = overlay();
    if (o) setPos(placeStyle(o, box));
  };
  // A menu whose rows change after it opens (the Render menu's graphics-card row) is placed again.
  const grown = new ResizeObserver(place);
  const onDown = (e: MouseEvent) => {
    const t = e.target as Element;
    if (!overlay() || t.closest(".pop")) return;
    if (overlay()?.owner && t.closest(`[data-owner="${overlay()?.owner}"]`)) return;
    closeOverlay();
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape" && overlay()) {
      e.stopPropagation();
      closeOverlay();
    }
  };
  onMount(() => {
    document.addEventListener("mousedown", onDown, true);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", closeOverlay);
  });
  onCleanup(() => {
    document.removeEventListener("mousedown", onDown, true);
    document.removeEventListener("keydown", onKey, true);
    window.removeEventListener("resize", closeOverlay);
    grown.disconnect();
  });
  return (
    <Show when={overlay()} keyed>
      {(o) => (
        <div
          ref={(el) => {
            box = el;
            grown.disconnect();
            grown.observe(el);
            queueMicrotask(place);
          }}
          class={`pop ov ${o.class ?? ""}`}
          style={{ ...placeStyle(o, undefined), ...pos() }}
          role={o.menu ? "menu" : "dialog"}
        >
          <Show when={o.menu} fallback={o.render?.()}>
            {(menu) => <MenuList items={menu()()} />}
          </Show>
        </div>
      )}
    </Show>
  );
}

/** A submenu that would run past the window's edge opens upward, or to the left, as Windows' menus do. */
function keepInWindow(el: HTMLElement) {
  const r = el.getBoundingClientRect();
  const over = r.bottom - (window.innerHeight - 6);
  if (over > 0) el.style.top = `${el.offsetTop - over}px`;
  if (r.right > window.innerWidth - 6) {
    el.style.left = "auto";
    el.style.right = "calc(100% - 4px)";
  }
}

/** A menu's rows, with arrow keys, Enter, and submenus that open to the side. */
export function MenuList(props: { items: MenuItem[]; onDone?: () => void; nested?: boolean }) {
  const [active, setActive] = createSignal(-1);
  const [subOf, setSubOf] = createSignal(-1);
  let list: HTMLDivElement | undefined;
  const usable = () => props.items.map((it, i) => (!it.sep && !it.head && !it.disabled && !it.still ? i : -1)).filter((i) => i >= 0);
  const fire = (it: MenuItem, i: number) => {
    if (it.disabled || it.still) return;
    if (it.sub) {
      setSubOf(i);
      return;
    }
    closeOverlay();
    props.onDone?.();
    it.run?.();
  };
  const onKey = (e: KeyboardEvent) => {
    const u = usable();
    if (!u.length) return;
    const at = u.indexOf(active());
    if (e.key === "ArrowDown") setActive(u[(at + 1) % u.length]);
    else if (e.key === "ArrowUp") setActive(u[(at - 1 + u.length) % u.length]);
    else if (e.key === "ArrowRight" && props.items[active()]?.sub) setSubOf(active());
    else if (e.key === "ArrowLeft") setSubOf(-1);
    else if (e.key === "Enter" && active() >= 0) fire(props.items[active()], active());
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  onMount(() => {
    if (props.nested) return;
    document.addEventListener("keydown", onKey);
    list?.focus({ preventScroll: true });
  });
  onCleanup(() => document.removeEventListener("keydown", onKey));
  return (
    <div class="ml" ref={list} tabindex="-1">
      <For each={props.items}>
        {(it, i) => (
          <Show when={!it.sep} fallback={<hr />}>
            <Show when={!it.head} fallback={<div class="ph">{it.head}</div>}>
              <div
                class="pr"
                classList={{ on: !it.still && (active() === i() || subOf() === i()), dis: !!it.disabled, two: !!it.detail, still: !!it.still }}
                role="menuitem"
                aria-disabled={it.disabled}
                onMouseEnter={() => {
                  if (it.still) return;
                  setActive(i());
                  setSubOf(it.sub ? i() : -1);
                }}
                onClick={() => fire(it, i())}
              >
                <Show when={it.swatch} fallback={<span class="mi">{it.icon ? <I n={it.icon} s="s" /> : null}</span>}>
                  <span class="mi">
                    <i class="ptag" style={{ background: `var(${it.swatch})` }} />
                  </span>
                </Show>
                <span class="ml-l">
                  {rich(it.label ?? "")}
                  <Show when={it.badge}>
                    <em class="badge">{it.badge}</em>
                  </Show>
                  <Show when={it.detail}>
                    <small>{it.detail}</small>
                  </Show>
                </span>
                <Show when={it.checked}>
                  <span class="ck">
                    <I n="check" s="s" />
                  </span>
                </Show>
                <Show when={it.accel || it.hint}>
                  <span class="d">{it.accel ?? it.hint}</span>
                </Show>
                <Show when={it.sub}>
                  <span class="ck">
                    <I n="cr" s="s" />
                  </span>
                </Show>
                <Show when={it.sub && subOf() === i()}>
                  <div class="pop sub" ref={(el) => queueMicrotask(() => keepInWindow(el))}>
                    <MenuList items={it.sub!()} onDone={props.onDone} nested />
                  </div>
                </Show>
              </div>
            </Show>
          </Show>
        )}
      </For>
    </div>
  );
}
