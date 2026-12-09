// A name too long for its place, shortened in the middle (0.9.0): "Spring floor…7-132401", not
// "Spring floor walkthrough f…", so names that start alike still tell apart by their ends (a date,
// a number, "take 2"). The whole name is in the tooltip. It refits when its place gets wider or narrower.
import { createEffect, createSignal, on, onCleanup, onMount } from "solid-js";

let canvas: HTMLCanvasElement | null = null;
function widthOf(text: string, font: string): number {
  canvas ??= document.createElement("canvas");
  const g = canvas.getContext("2d");
  if (!g) return text.length * 7;
  g.font = font;
  return g.measureText(text).width;
}
/** The longest middle-shortened form of `text` that fits `room` pixels in `font` (the whole text when it fits). */
export function fitMiddle(text: string, room: number, font: string): string {
  if (room <= 0 || widthOf(text, font) <= room) return text;
  // Keep about three fifths from the start and two from the end.
  let lo = 2;
  let hi = text.length - 1;
  let best = `${text.slice(0, 1)}…${text.slice(-1)}`;
  while (lo <= hi) {
    const n = (lo + hi) >> 1;
    const tail = Math.max(1, Math.floor(n * 0.4));
    const cut = `${text.slice(0, n - tail).trimEnd()}…${text.slice(text.length - tail).trimStart()}`;
    if (widthOf(cut, font) <= room) {
      best = cut;
      lo = n + 1;
    } else hi = n - 1;
  }
  return best;
}

/** A name over `max` characters, cut in the middle by characters (for places that size to their text, like the title bar). */
export function midCut(text: string, max = 44): string {
  if (text.length <= max) return text;
  const tail = Math.floor((max - 1) * 0.4);
  return `${text.slice(0, max - 1 - tail).trimEnd()}…${text.slice(text.length - tail).trimStart()}`;
}

export function MidName(props: { text: string; class?: string }) {
  let el: HTMLSpanElement | undefined;
  const [shown, setShown] = createSignal(props.text);
  const fit = () => {
    if (!el) return;
    // The room is what the whole name gets: a place that sizes to its text (the title bar) would
    // otherwise shrink with each cut and cut again.
    setShown(props.text);
    const room = el.clientWidth;
    // Whole when the page draws it whole. The canvas measure below knows nothing of letter-spacing or
    // kerning, so a name sized to its own width (the title bar) measured a hair too wide and was cut:
    // "Front De…Tour" with room to spare.
    if (el.scrollWidth <= room + 1) return;
    const cs = getComputedStyle(el);
    const font = `${cs.fontStyle} ${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
    // The canvas's widths, scaled to the page's.
    const k = el.scrollWidth / Math.max(1, widthOf(props.text, font));
    setShown(fitMiddle(props.text, room / k, font));
  };
  onMount(() => {
    const ro = new ResizeObserver(() => fit());
    ro.observe(el!);
    onCleanup(() => ro.disconnect());
    fit();
  });
  createEffect(on(() => props.text, () => fit(), { defer: true }));
  return (
    <span ref={el} class={`midn ${props.class ?? ""}`} title={shown() === props.text ? undefined : props.text} data-name={props.text}>
      {shown()}
    </span>
  );
}
