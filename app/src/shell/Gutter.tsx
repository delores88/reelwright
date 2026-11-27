// The gap between two panels, which resizes them when dragged (BRIEF: "panels
// resize by dragging their edges"). Vertical gutters move left and right,
// horizontal ones up and down. The grip shows only on hover and drag.
import { createSignal } from "solid-js";

export default function Gutter(props: { dir: "v" | "h"; onDrag?: (delta: number) => void; title?: string }) {
  const [hot, setHot] = createSignal(false);
  const down = (e: MouseEvent) => {
    if (!props.onDrag) return;
    e.preventDefault();
    let last = props.dir === "v" ? e.clientX : e.clientY;
    setHot(true);
    const move = (m: MouseEvent) => {
      const now = props.dir === "v" ? m.clientX : m.clientY;
      props.onDrag?.(now - last);
      last = now;
    };
    const up = () => {
      setHot(false);
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };
  return (
    <div
      class={props.dir === "v" ? "gv" : "gh"}
      classList={{ hot: hot(), live: !!props.onDrag }}
      role="separator"
      aria-orientation={props.dir === "v" ? "vertical" : "horizontal"}
      title={props.onDrag ? props.title ?? "Drag to resize" : undefined}
      onMouseDown={down}
    />
  );
}
