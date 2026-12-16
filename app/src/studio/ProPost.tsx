// Pro post (0.8.0): the Look dock's color tools (wheels, curves, tone, white balance, detail, a
// LUT, scopes) and its Fix group (stabilize, speed, blur boxes), the Mixer's voice tools and
// stems, and the player's live preview of what CSS can show (the grade as an SVG filter, the
// speed as the player's rate, blur boxes as a backdrop blur). The rest is applied on save, and
// says so. The numbers mean what rw_studio::effects means by them (state/grade.ts mirrors it).
import { createEffect, createSignal, For, on, Show, type JSX } from "solid-js";
import { studio, type StemsPlan } from "../engine";
import { film } from "../state/film";
import { made } from "../state/assets";
import { addBlur, applyVoice, audioChanged, fin, fixChanged, gradeTables, removeBlur, resetFix, setFin, updateBlur, voiceSet, type BlurBox } from "../state/finish";
import { cleanPoints, CURVES, dotFromPush, pchip, pushFromDot, type Curves, type Pt, type Wheel } from "../state/grade";
import { sessionClip } from "./player-state";
import { applyToEdit, AWAY, away, blurClock, changeFileOnly, editFilm, fileOnly, onEdit, playerOnFile, target } from "../state/clipfx";
import { setUseCard, useCard } from "../state/card";
import { ed, previewStale } from "../state/edit";
import { I } from "../ui/icons";
import { DOCK_NAMES, isCollapsed, isOpen, maxDock, setDock, ui, type DockId } from "../state/ui";
import { DockPin, KeptNote } from "./Pin";
import "../styles/propost.css";

const signed = (v: number) => `${v > 0 ? "+" : ""}${Math.round(v * 100)}`;
const pct = (v: number) => (v > 0 ? `${Math.round(v * 100)}%` : "Off");
const db = (v: number) => `${v > 0 ? "+" : ""}${v.toFixed(1)} dB`;
const t1 = (t: number) => `${Math.floor(t / 60)}:${(t % 60).toFixed(1).padStart(4, "0")}`;

/** A slider; `path` (state/byhand.ts) shows a pin while the user's value is kept. */
function Row(props: { label: string; value: number; min: number; max: number; step: number; show: (v: number) => string; onInput: (v: number) => void; reset?: number; title?: string; path?: string }) {
  return (
    <label class="fsl" title={props.title}>
      <span class="fsl-l">{props.label}</span>
      <input type="range" min={props.min} max={props.max} step={props.step} value={props.value} onInput={(e) => props.onInput(Number(e.currentTarget.value))} onDblClick={() => props.onInput(props.reset ?? 0)} aria-label={props.label} />
      <span class="fsl-v">
        <Show when={props.path}>{(p) => <DockPin path={p()} />}</Show>
        {props.show(props.value)}
      </span>
    </label>
  );
}

/** A collapsible group in a dock, marked when anything in it is set. */
function Group(props: { name: string; set?: boolean; open?: boolean; children: JSX.Element; id?: string }) {
  return (
    <details class="pp-sec" open={props.open} data-group={props.id ?? props.name}>
      <summary>
        <I n="cr" s="xs" class="pp-tw" />
        <span>{props.name}</span>
        <Show when={props.set}>
          <i class="pp-set" title="Changed" />
        </Show>
      </summary>
      <div class="pp-body">{props.children}</div>
    </details>
  );
}

/** A note on what the player can't show. */
const OnSave = (props: { children: JSX.Element }) => <div class="faint pp-note">{props.children}</div>;
/** When what the player can't show is made: on Save, or (a timeline clip) when the edit is rendered. */
const whenMade = () => (onEdit() ? "when the edit is rendered" : "when you save");

/* ------------------------------------------------------------ a timeline clip (0.8.0) */

/** Over the Look or Mixer tools while the player shows the edit: the clip they change, or why none. */
export function EditHead(props: { part: "pic" | "snd" }) {
  const why = () => (props.part === "pic" ? target().picWhy : target().sndWhy);
  return (
    <>
      <div class="pp-edhead" data-edit-target={props.part}>
        <Show when={!why() || why() === AWAY} fallback={<span class="pp-why">{why()}</span>}>
          <b class="ell">{target().name}</b>
          <span class="faint">
            {props.part === "pic" ? "picture" : "sound"}, in the edit{target().how === "playhead" ? ", under the playhead" : ""}
          </span>
        </Show>
      </div>
      <KeptNote part={props.part} />
    </>
  );
}

/** The panels that change a clip in the edit of a film made by its chats: Layers, the Audio mixer and Look. */
type ClipPanel = "contents" | "mixer" | "look";
const CLIP_PANELS: DockId[] = ["contents", "mixer", "look"];
/**
 * The one of them that carries the two choices below: the first shown in the row (the one filling
 * the window, when one does). The others point to it, so the same two buttons don't show three times.
 */
const choicePanel = (): DockId | null => {
  const max = maxDock();
  if (max && CLIP_PANELS.includes(max) && isOpen(max)) return max;
  return ui.rowOrder.find((d) => CLIP_PANELS.includes(d) && isOpen(d) && !isCollapsed(d)) ?? null;
};

/**
 * In an edit film, when the player shows one of the film's files rather than the edit (0.9.2): the
 * panel says so, and the user picks which the tools change. The edit's clip is what the export has,
 * so that choice is the filled button and says so; the file alone is the quiet one, and says it is
 * not exported. They are stacked, each wrapping in a narrow panel.
 */
export function FileInPlayer(props: { panel: ClipPanel }) {
  const file = () => sessionClip()?.title ?? "this file";
  const here = () => {
    const p = choicePanel();
    return !p || p === props.panel;
  };
  return (
    <Show when={editFilm() && playerOnFile() && (away() || fileOnly())}>
      <div class="pp-away" role="status" data-edit-away={fileOnly() ? "file" : "edit"}>
        <span>{fileOnly() ? `Changing ${file()} only. That is not exported with the film.` : `The player shows ${file()}, not the edit. Changes to this file are not in the film's export.`}</span>
        <Show when={here()} fallback={<span class="faint" data-edit-away-see>{fileOnly() ? "To change the film instead, see" : "Choose what to change in"} the {DOCK_NAMES[choicePanel()!]} panel.</span>}>
          <span class="pp-away-b">
            <button type="button" class="pbn" data-apply-edit onClick={applyToEdit}>
              {fileOnly() ? "Change the film's edit instead" : `Change ${target().name || "a clip"} in the film`} (this is what exports)
            </button>
            <Show when={!fileOnly()}>
              <button type="button" class="tbn ol" data-file-only onClick={changeFileOnly}>
                Change only this file (not exported with the film)
              </button>
            </Show>
          </span>
        </Show>
      </div>
    </Show>
  );
}

/** In place of Save while the player shows the edit: changes go into the edit as they are made. */
export function EditNote() {
  return (
    <div class="fbar" data-edit-note>
      {/* One line, not two: with the Audio mixer's Add music… under it, the mixer maximized fits a 1366x768 window (panel-sizes.e2e). */}
      <div class="faint fask">{previewStale() ? "Saved in the edit. Preview it again to see everything." : "Changes are saved in the edit as you make them. Undo on the Edit timeline takes them back."} For anything else, ask the chat.</div>
    </div>
  );
}

/* ------------------------------------------------------------ live preview */

/** The grade's SVG filter for the player: one lookup table per channel (state/grade.ts). */
export function GradeSvg() {
  return (
    <svg width="0" height="0" style={{ position: "absolute" }} aria-hidden="true">
      <filter id="rw-grade" color-interpolation-filters="sRGB">
        <feComponentTransfer>
          <feFuncR type="table" tableValues={gradeTables()[0]} />
          <feFuncG type="table" tableValues={gradeTables()[1]} />
          <feFuncB type="table" tableValues={gradeTables()[2]} />
        </feComponentTransfer>
      </filter>
    </svg>
  );
}

const live = (b: BlurBox) => {
  const k = blurClock();
  // The box's end frame is inside it, as a save blurs it ("End at the playhead" sets the end there).
  return k.on && (b.end <= b.start || (k.now >= b.start && k.now <= b.end));
};

/** Blur boxes over the player, blurred live while their time is on; the selected one drags and sizes. */
export function BlurOverlay() {
  let box!: HTMLDivElement;
  /** Why the boxes can't be changed now (a clip in the edit on a locked track, or none chosen): they don't move. */
  const fixed = () => (onEdit() ? target().picWhy : null);
  const drag = (i: number, mode: "move" | "size") => (e: PointerEvent) => {
    e.preventDefault();
    e.stopPropagation();
    if (fixed()) return;
    setFin("blurSel", i);
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const r = box.getBoundingClientRect();
    const b0 = { ...fin.edits.motion.blur[i] };
    const [x0, y0] = [e.clientX, e.clientY];
    const move = (ev: PointerEvent) => {
      const dx = (ev.clientX - x0) / r.width;
      const dy = (ev.clientY - y0) / r.height;
      if (mode === "move") updateBlur(i, { x: Math.min(1 - b0.w, Math.max(0, b0.x + dx)), y: Math.min(1 - b0.h, Math.max(0, b0.y + dy)) });
      else updateBlur(i, { w: Math.min(1 - b0.x, Math.max(0.03, b0.w + dx)), h: Math.min(1 - b0.y, Math.max(0.03, b0.h + dy)) });
    };
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
  };
  return (
    <Show when={sessionClip() && fin.edits.motion.blur.length}>
      <div class="lyrs pp-blurs">
        <div class="lyrs-box" ref={box} style={{ "aspect-ratio": `${fin.size.w} / ${fin.size.h}`, "--ar": String(fin.size.w / Math.max(1, fin.size.h)) }}>
          <For each={fin.edits.motion.blur}>
            {(b, i) => (
              <Show when={live(b) || fin.blurSel === i()}>
                <div
                  class="pp-blur"
                  classList={{ sel: fin.blurSel === i(), idle: !live(b), fixed: !!fixed() }}
                  style={{ left: `${b.x * 100}%`, top: `${b.y * 100}%`, width: `${b.w * 100}%`, height: `${b.h * 100}%`, "--bs": `${(4 + 14 * b.strength).toFixed(1)}px` }}
                  title={fixed() ? `Blur box. ${fixed()}` : "Blur box: drag to move it, drag its corner to size it"}
                  aria-label={fixed() ? `Blur box. ${fixed()}` : "Blur box: drag to move it, drag its corner to size it"}
                  onPointerDown={drag(i(), "move")}
                  onClick={(e) => e.stopPropagation()}
                >
                  <Show when={fin.blurSel === i() && !fixed()}>
                    <span class="pp-h" onPointerDown={drag(i(), "size")} />
                  </Show>
                </div>
              </Show>
            )}
          </For>
        </div>
      </div>
    </Show>
  );
}

/* ------------------------------------------------------------ Look: wheels */

const HUES: [string, number][] = [
  ["R", 0],
  ["Y", 60],
  ["G", 120],
  ["C", 180],
  ["B", 240],
  ["M", 300],
];

function WheelPad(props: { label: string; value: Wheel; onChange: (w: Wheel) => void; path: string }) {
  const dot = () => {
    const d = dotFromPush(props.value);
    const m = Math.hypot(d.x, d.y);
    return m > 1 ? { x: d.x / m, y: d.y / m } : d;
  };
  const point = (e: PointerEvent, el: HTMLElement) => {
    const r = el.getBoundingClientRect();
    let x = (e.clientX - (r.left + r.width / 2)) / (r.width / 2);
    let y = -(e.clientY - (r.top + r.height / 2)) / (r.height / 2);
    const m = Math.hypot(x, y);
    if (m > 1) [x, y] = [x / m, y / m];
    if (m < 0.06) [x, y] = [0, 0];
    props.onChange({ ...props.value, ...pushFromDot(x, y) });
  };
  const down = (e: PointerEvent) => {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    point(e, el);
    const move = (ev: PointerEvent) => point(ev, el);
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
  };
  return (
    <div class="pp-wheel">
      <div class="pp-pad" onPointerDown={down} onDblClick={() => props.onChange({ ...props.value, r: 0, g: 0, b: 0 })} role="slider" aria-label={`${props.label} color`} aria-valuetext={`${Math.round(Math.hypot(dot().x, dot().y) * 100)}%`} title="Drag towards a color. Double-click to take it out.">
        <For each={HUES}>{([n, a]) => <b class="pp-hue" style={{ left: `${50 + 41 * Math.cos((a * Math.PI) / 180)}%`, top: `${50 - 41 * Math.sin((a * Math.PI) / 180)}%` }}>{n}</b>}</For>
        <i class="pp-cross" />
        <i class="pp-dot" style={{ left: `${50 + dot().x * 34}%`, top: `${50 - dot().y * 34}%` }} />
      </div>
      <input type="range" min={-1} max={1} step={0.01} value={props.value.y} onInput={(e) => props.onChange({ ...props.value, y: Number(e.currentTarget.value) })} onDblClick={() => props.onChange({ ...props.value, y: 0 })} aria-label={`${props.label} level`} />
      <span class="pp-wl">
        {props.label} <b>{signed(props.value.y)}</b>
        <DockPin path={props.path} />
      </span>
    </div>
  );
}

function Wheels() {
  const set = (k: "lift" | "gamma" | "gain") => (w: Wheel) => setFin("edits", "color", k, w);
  return (
    <div class="pp-wheels">
      <WheelPad label="Shadows" value={fin.edits.color.lift} onChange={set("lift")} path="color.lift" />
      <WheelPad label="Midtones" value={fin.edits.color.gamma} onChange={set("gamma")} path="color.gamma" />
      <WheelPad label="Highlights" value={fin.edits.color.gain} onChange={set("gain")} path="color.gain" />
    </div>
  );
}

/* ------------------------------------------------------------ Look: curves */

function CurveEditor() {
  const [ch, setCh] = createSignal<keyof Curves>("master");
  let svg!: SVGSVGElement;
  const pts = (): Pt[] => {
    const p = fin.edits.color.curves[ch()];
    return p.length >= 2 ? [...p].sort((a, b) => a[0] - b[0]) : [[0, 0], [1, 1]];
  };
  const path = () => {
    const c = cleanPoints(pts());
    const f = c ? pchip(c) : (x: number) => x;
    return Array.from({ length: 65 }, (_, i) => {
      const x = i / 64;
      return `${i ? "L" : "M"}${(x * 100).toFixed(2)} ${(100 - f(x) * 100).toFixed(2)}`;
    }).join(" ");
  };
  // The box shows -0.03..1.03, so the end points aren't cut off at its edges.
  const at = (e: PointerEvent): Pt => {
    const r = svg.getBoundingClientRect();
    const u = (v: number) => Math.min(1, Math.max(0, (v * 106 - 3) / 100));
    return [u((e.clientX - r.left) / r.width), u(1 - (e.clientY - r.top) / r.height)];
  };
  const put = (p: Pt[]) => setFin("edits", "color", "curves", ch(), p.map((q) => [Number(q[0].toFixed(4)), Number(q[1].toFixed(4))] as Pt));
  const down = (e: PointerEvent) => {
    e.preventDefault();
    let p = pts();
    const [x, y] = at(e);
    // The nearest point within reach, else a new one here.
    let i = p.findIndex((q) => Math.abs(q[0] - x) < 0.05 && Math.abs(q[1] - y) < 0.08);
    if (i < 0) {
      p = [...p, [x, y] as Pt].sort((a, b) => a[0] - b[0]);
      i = p.findIndex((q) => q[0] === x && q[1] === y);
      put(p);
    }
    svg.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => {
      const q = pts();
      const [mx, my] = at(ev);
      const lo = i === 0 ? 0 : q[i - 1][0] + 0.01;
      const hi = i === q.length - 1 ? 1 : q[i + 1][0] - 0.01;
      const nx = i === 0 || i === q.length - 1 ? q[i][0] : Math.min(hi, Math.max(lo, mx));
      put(q.map((v, j) => (j === i ? [nx, my] : v)));
    };
    const up = () => {
      svg.removeEventListener("pointermove", move);
      svg.removeEventListener("pointerup", up);
    };
    svg.addEventListener("pointermove", move);
    svg.addEventListener("pointerup", up);
  };
  const remove = (i: number) => {
    const p = pts();
    if (i > 0 && i < p.length - 1) put(p.filter((_, j) => j !== i));
  };
  const changed = (c: keyof Curves) => cleanPoints(fin.edits.color.curves[c]) !== null;
  return (
    <div class="pp-curves">
      <div class="pp-tabs" role="tablist">
        <For each={CURVES}>
          {(c) => (
            <button type="button" role="tab" class="pp-tab" classList={{ on: ch() === c.id }} aria-selected={ch() === c.id} onClick={() => setCh(c.id)}>
              {c.label}
              <Show when={changed(c.id)}>
                <i class="pp-set" />
              </Show>
            </button>
          )}
        </For>
        <span class="grow" />
        <DockPin path={`color.curves.${ch()}`} />
        <button type="button" class="tbn sm" disabled={!changed(ch())} onClick={() => setFin("edits", "color", "curves", ch(), [])}>
          Reset
        </button>
      </div>
      <svg ref={svg} class="pp-curve" viewBox="-3 -3 106 106" onPointerDown={down} aria-label={`${CURVES.find((c) => c.id === ch())?.label} curve: click to add a point, drag to move, double-click a point to remove it`}>
        <path class="pp-grid" d="M25 0V100M50 0V100M75 0V100M0 25H100M0 50H100M0 75H100" />
        <path class="pp-diag" d="M0 100L100 0" />
        <path class="pp-line" d={path()} />
        <For each={pts()}>
          {(q, i) => <circle class="pp-pt" cx={q[0] * 100} cy={100 - q[1] * 100} r="2.6" onDblClick={() => remove(i())} />}
        </For>
      </svg>
    </div>
  );
}

/* ------------------------------------------------------------ Look */

const filmLuts = () => (film.path ? (made[film.path] ?? []) : []).filter((a) => /\.cube$/i.test(a.path));
const wheelsSet = () => ["lift", "gamma", "gain"].some((k) => {
  const w = fin.edits.color[k as "lift"];
  return w.r !== 0 || w.g !== 0 || w.b !== 0 || w.y !== 0;
});

/** The Look dock's 0.8.0 groups, under its 0.5.3 sliders. */
export function LookTools() {
  const c = () => fin.edits.color;
  const setC = <K extends keyof typeof fin.edits.color>(k: K, v: (typeof fin.edits.color)[K]) => setFin("edits", "color", k, v);
  return (
    <div class="pp-groups" data-pro-look>
      <Group name="Color wheels" set={wheelsSet()} id="wheels">
        <Wheels />
      </Group>
      <Group name="Curves" set={["master", "r", "g", "b"].some((k) => cleanPoints(c().curves[k as keyof Curves]) !== null)} id="curves">
        <CurveEditor />
      </Group>
      <Group name="Tone and white balance" set={c().shadows !== 0 || c().highlights !== 0 || c().temperature !== 0 || c().tint !== 0} id="tone">
        <Row label="Shadows" path="color.shadows" value={c().shadows} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setC("shadows", v)} />
        <Row label="Highlights" path="color.highlights" value={c().highlights} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setC("highlights", v)} />
        <Row label="Temperature" path="color.temperature" value={c().temperature} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setC("temperature", v)} title="Cooler to the left, warmer to the right (100 mireds either way of daylight at full)" />
        <Row label="Tint" path="color.tint" value={c().tint} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setC("tint", v)} title="Greener to the left, more magenta to the right" />
      </Group>
      <Group name="Detail" set={c().sharpen > 0 || c().denoise > 0} id="detail">
        <Row label="Sharpen" path="color.sharpen" value={c().sharpen} min={0} max={1} step={0.01} show={pct} onInput={(v) => setC("sharpen", v)} />
        <Row label="Noise" path="color.denoise" value={c().denoise} min={0} max={1} step={0.01} show={pct} onInput={(v) => setC("denoise", v)} title="Smooths grain and sensor noise" />
        <label class="pp-check">
          <input type="checkbox" checked={c().denoise_hq} disabled={c().denoise === 0} onChange={(e) => setC("denoise_hq", e.currentTarget.checked)} />
          Cleaner and slower
          <DockPin path="color.denoise_hq" />
        </label>
        <OnSave>Sharpening and noise reduction are applied {whenMade()}.</OnSave>
      </Group>
      <Group name="LUT" set={!!c().lut} id="lut">
        <label class="lyf">
          <span>LUT</span>
          <select value={c().lut ?? ""} onChange={(e) => setC("lut", e.currentTarget.value || null)} aria-label="LUT">
            <option value="">None</option>
            <For each={filmLuts()}>{(l) => <option value={l.path} title={l.path}>{l.path.split("/").pop()}</option>}</For>
          </select>
          <DockPin path="color.lut" />
        </label>
        <OnSave>{filmLuts().length ? `A .cube LUT from the film, applied after Flat (log) footage and the sliders ${whenMade()}.` : `Drop a .cube LUT on the chat to add it to the film, then pick it here. It's applied ${whenMade()}.`}</OnSave>
      </Group>
      <Show when={!isOpen("scopes") || isCollapsed("scopes")}>
        <div class="pp-scopes-link">
          <button type="button" class="tbn sm" onClick={() => setDock("scopes", true)} title="The scopes have their own dock beside Look (Ctrl+Alt+W)">
            Show scopes
          </button>
        </div>
      </Show>
      <FixGroup />
    </div>
  );
}

/* ------------------------------------------------------------ Fix */

const SPEEDS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4];

function FixGroup() {
  const m = () => fin.edits.motion;
  const sel = () => (fin.blurSel !== null ? (m().blur[fin.blurSel] ?? null) : null);
  const add = () => {
    const k = blurClock();
    addBlur(k.now, k.lo, k.hi);
  };
  return (
    <Group name="Fix" set={fixChanged()} id="fix">
      <Row label="Stabilize" path="motion.stabilize" value={m().stabilize} min={0} max={1} step={0.05} show={pct} onInput={(v) => setFin("edits", "motion", "stabilize", v)} title="Smooths a shaky camera. It zooms in a little to hide the moving edges." />
      {/* A timeline clip's speed is the Edit dock's (its inspector), not an effect. */}
      <Show when={!onEdit()}>
        <label class="lyf">
          <span>Speed</span>
          <select value={String(m().speed)} onChange={(e) => setFin("edits", "motion", "speed", Number(e.currentTarget.value))} aria-label="Speed">
            <For each={SPEEDS}>{(s) => <option value={String(s)}>{s === 1 ? "Normal (1x)" : `${s}x${s < 1 ? " slower" : " faster"}`}</option>}</For>
          </select>
          <DockPin path="motion.speed" />
        </label>
        <Show when={m().speed < 1}>
          <label class="pp-check" title="Makes new frames in between, so slow motion doesn't stutter. Saving takes longer.">
            <input type="checkbox" checked={m().smooth} onChange={(e) => setFin("edits", "motion", "smooth", e.currentTarget.checked)} />
            Smooth slow motion
            <DockPin path="motion.smooth" />
          </label>
        </Show>
      </Show>
      <div class="frow">
        <span class="faint">{m().blur.length ? `${m().blur.length} blur box${m().blur.length === 1 ? "" : "es"}` : "Blur a face, a screen or a plate"}</span>
        <span class="grow" />
        <DockPin path="motion.blur" />
        <button type="button" class="tbn sm" onClick={add}>
          <I n="plus" s="xs" />
          Blur box
        </button>
      </div>
      <div class="lyl">
        <For each={m().blur}>
          {(b, i) => (
            <div class="lyl-row" classList={{ sel: fin.blurSel === i() }} onClick={() => setFin("blurSel", i())}>
              <I n="eyeoff" s="xs" />
              <span class="ell grow">Blur {i() + 1}</span>
              <span class="faint lyl-t">{b.end > b.start ? `${t1(blurClock().show(b.start))}–${t1(blurClock().show(b.end))}` : "Whole clip"}</span>
              <button type="button" class="tgb" title="Remove" onClick={(e) => (e.stopPropagation(), removeBlur(i()))}>
                <I n="trash" s="xs" />
              </button>
            </div>
          )}
        </For>
      </div>
      <Show when={sel()}>
        {(b) => (
          <div class="lyed">
            <Row label="Strength" value={b().strength} min={0} max={1} step={0.05} show={(v) => `${Math.round(v * 100)}%`} onInput={(v) => updateBlur(fin.blurSel!, { strength: v })} reset={1} />
            <div class="pp-times">
              <span>Shows</span>
              <button type="button" class="tbn sm" title="Start at the playhead" onClick={() => updateBlur(fin.blurSel!, { start: Math.min(blurClock().now, b().end > b().start ? b().end - 0.2 : blurClock().now) })}>
                From here
              </button>
              <button type="button" class="tbn sm" title="End at the playhead" onClick={() => updateBlur(fin.blurSel!, { end: Math.max(blurClock().now, b().start + 0.2) })}>
                To here
              </button>
              <button type="button" class="tbn sm pl" title="Blur it for the whole clip" onClick={() => updateBlur(fin.blurSel!, { start: 0, end: 0 })}>
                Whole clip
              </button>
            </div>
            <div class="faint pp-note">Drag the box on the picture to place it; drag its corner to size it.</div>
          </div>
        )}
      </Show>
      <div class="frow">
        <span class="faint pp-note">{m().stabilize > 0 ? `Stabilizing is measured and applied ${whenMade()}.` : m().speed !== 1 && !onEdit() ? "The player shows the speed; the sound keeps its pitch." : ""}</span>
        <span class="grow" />
        <button type="button" class="tbn sm" disabled={!fixChanged()} onClick={resetFix}>
          Reset
        </button>
      </div>
    </Group>
  );
}

/* ------------------------------------------------------------ Mixer */

const HIGHPASS = [0, 60, 80, 100, 120, 150];

/** The Mixer's voice tools and stems, under its channel strip. */
export function SoundTools() {
  const a = () => fin.edits.audio;
  const setA = <K extends keyof typeof fin.edits.audio>(k: K, v: number) => setFin("edits", "audio", k, v);
  const [plan, setPlan] = createSignal<StemsPlan | null>(null);
  const [stemNote, setStemNote] = createSignal<string | null>(null);
  const [exporting, setExporting] = createSignal(false);
  // The stems follow the edit store: asked again for another film, and whenever the edit's
  // revision moves (New, Import, Undo, a save, the chat's or the Transcript's change). A reply
  // that comes back after a newer question is dropped.
  let asked = 0;
  createEffect(
    on(
      () => [film.path, ed.revision] as const,
      ([p], prev) => {
        const n = ++asked;
        if (!prev || prev[0] !== p) {
          setPlan(null);
          setStemNote(null);
        }
        if (!p) return;
        studio
          .stemsPlan(p)
          .then((s) => n === asked && setPlan(s))
          .catch(() => n === asked && setPlan(null));
      },
    ),
  );
  const exportStems = async () => {
    if (!film.path || exporting()) return;
    setExporting(true);
    setStemNote(null);
    try {
      const out = await studio.exportStems(film.path);
      setStemNote(`Saved ${out.length} stem${out.length === 1 ? "" : "s"} in ${out[0]?.split("/").slice(0, -1).join("/") ?? "out"}: ${out.map((f) => f.split("/").pop()).join(", ")}.`);
    } catch (e) {
      setStemNote((e as { detail?: string; title?: string }).detail ?? (e as { title?: string }).title ?? "The stems could not be saved.");
    } finally {
      setExporting(false);
    }
  };
  const nice = (n: string) => n.charAt(0).toUpperCase() + n.slice(1);
  return (
    <div class="pp-groups" data-pro-sound>
      <fieldset class="pp-fs" disabled={onEdit() && !!target().sndWhy}>
        <Group name="Voice" set={audioChanged()} id="voice" open>
          <div class="frow">
            <button type="button" class="tbn sm" classList={{ on: voiceSet() }} aria-pressed={voiceSet()} onClick={applyVoice} title="Rumble off, noise down, clearer and steadier speech, levelled to -16 LUFS">
              <I n="voice" s="xs" />
              Voice
            </button>
            <span class="faint">One click for clear speech</span>
          </div>
          <Row label="Clean up" path="audio.cleanup" value={a().cleanup} min={0} max={1} step={0.05} show={pct} onInput={(v) => setA("cleanup", v)} title="Takes out steady background noise (fans, hum, hiss), measured from the clip's quiet moments" />
          <label class="lyf">
            <span>Low cut</span>
            <select value={String(a().highpass)} onChange={(e) => setA("highpass", Number(e.currentTarget.value))} aria-label="Low cut">
              <For each={HIGHPASS}>{(h) => <option value={String(h)}>{h ? `Below ${h} Hz` : "Off"}</option>}</For>
            </select>
            <DockPin path="audio.highpass" />
          </label>
          <Row label="Low" path="audio.low_db" value={a().low_db} min={-12} max={12} step={0.5} show={db} onInput={(v) => setA("low_db", v)} title="Bass, below 120 Hz" />
          <Row label="Mid" path="audio.mid_db" value={a().mid_db} min={-12} max={12} step={0.5} show={db} onInput={(v) => setA("mid_db", v)} title="Presence, around 1.5 kHz" />
          <Row label="High" path="audio.high_db" value={a().high_db} min={-12} max={12} step={0.5} show={db} onInput={(v) => setA("high_db", v)} title="Air, above 6 kHz" />
          <Row label="Compress" path="audio.compress" value={a().compress} min={0} max={1} step={0.05} show={pct} onInput={(v) => setA("compress", v)} title="Evens out loud and quiet parts; a limiter keeps peaks under -1 dBFS" />
          <Row label="De-ess" path="audio.deess" value={a().deess} min={0} max={1} step={0.05} show={pct} onInput={(v) => setA("deess", v)} title="Softens sharp s and sh sounds" />
          <OnSave>{onEdit() ? "The voice tools are heard once the edit is rendered." : "The voice tools are heard once the clip is saved."}</OnSave>
        </Group>
      </fieldset>
      <Show when={plan()}>
        {(p) => (
          <div class="pp-stems" data-stems>
            <div class="frow">
              <b>Stems</b>
              <span class="faint ell">{p().stems.map((s) => nice(s.name)).join(", ")} from the edit</span>
              <span class="grow" />
              <button type="button" class="tbn sm" disabled={exporting()} onClick={() => void exportStems()}>
                <I n={exporting() ? "spin" : "download"} s="xs" />
                {exporting() ? "Saving…" : "Export"}
              </button>
            </div>
            <Show when={stemNote()}>
              <div class="fnote2">{stemNote()}</div>
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}

/** Encode on the graphics card, where this PC can (H.264 and HEVC only). */
export function GpuOption() {
  return (
    <Show when={fin.gpuOk && (fin.format === "h264" || fin.format === "hevc10")}>
      <label class="pp-check" title="Encodes H.264 and HEVC on an NVIDIA graphics card, often faster than the processor (a many-core processor can be as quick). The same choice as in the edit's Render menu. 10-bit 4:2:2 clips stay on the processor, which keeps them as they are.">
        <input type="checkbox" checked={useCard()} disabled={fin.busy} onChange={(e) => {
            setUseCard(e.currentTarget.checked);
            setFin("edits", "gpu", e.currentTarget.checked);
          }}
        />
        Use the graphics card
      </label>
    </Show>
  );
}
