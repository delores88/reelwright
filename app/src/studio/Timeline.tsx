// The Timeline dock (0.5.4): After Effects-style editing of a film's Blender shots. Layers on the
// left with twirl-down properties (Source Text, Color, Position, Scale, Rotation, Opacity), each
// with a stopwatch, scrubbable values and a keyframe navigator; on the right, a time ruler, the
// current-time indicator, layer bars and keyframe diamonds you can drag in time or right-click for
// easing. Changes go to the Blender scene, and a quick preview renders into the player.
import { createSignal, For, Show } from "solid-js";
import type { ShotEase, ShotKey, ShotObject } from "../engine";
import { film, seek } from "../state/film";
import { edit, frameNow, openShot, render, secondsAt, setShots, shots, undoShot } from "../state/shots";
import { menuAt } from "../shell/overlay";
import { I } from "../ui/icons";

type Prop = "position" | "scale" | "rotation" | "opacity";
export const PROPS: { id: Prop; name: string; dims: number; show: (v: number) => number; back: (v: number) => number; unit: string; step: number }[] = [
  { id: "position", name: "Position", dims: 3, show: (v) => v, back: (v) => v, unit: "", step: 0.01 },
  { id: "scale", name: "Scale", dims: 3, show: (v) => v * 100, back: (v) => v / 100, unit: "%", step: 0.5 },
  { id: "rotation", name: "Rotation", dims: 3, show: (v) => v, back: (v) => v, unit: "°", step: 0.5 },
  { id: "opacity", name: "Opacity", dims: 1, show: (v) => v * 100, back: (v) => v / 100, unit: "%", step: 0.5 },
];
const EASE: { id: ShotEase; name: string }[] = [
  { id: "linear", name: "Linear" },
  { id: "ease_in", name: "Ease in" },
  { id: "ease_out", name: "Ease out" },
  { id: "ease_in_out", name: "Easy ease (in and out)" },
  { id: "smooth", name: "Smooth (Bézier)" },
  { id: "hold", name: "Hold" },
];
const ICON: Record<string, string> = { font: "text", camera: "video", mesh: "cube", curve: "edit", empty: "grid", gpencil: "edit" };

const keysOf = (o: ShotObject, p: Prop): ShotKey[] => (o.keys as Record<string, ShotKey[] | undefined>)[p] ?? [];
const valueOf = (o: ShotObject, p: Prop): number[] => (p === "opacity" ? [o.opacity ?? 1] : o.props[p]);
const animated = (o: ShotObject, p: Prop) => keysOf(o, p).length > 0;
export const tc = (frame: number) => {
  const info = shots.info;
  if (!info) return "0:00";
  const f = frame - info.start;
  const fps = Math.round(info.fps);
  return `${Math.floor(f / fps / 60)}:${String(Math.floor(f / fps) % 60).padStart(2, "0")}:${String(f % fps).padStart(2, "0")}`;
};

/** A number you drag sideways or type into, like After Effects' blue values. */
export function Num(props: { value: number; step: number; unit?: string; onCommit: (v: number) => void }) {
  const [live, setLive] = createSignal<number | null>(null);
  const shown = () => (live() ?? props.value).toFixed(props.step < 0.1 ? 2 : 1);
  let start = 0;
  let base = 0;
  let moved = false;
  const down = (e: MouseEvent) => {
    if ((e.target as HTMLElement).tagName === "INPUT" && document.activeElement === e.target) return;
    start = e.clientX;
    base = props.value;
    moved = false;
    const move = (m: MouseEvent) => {
      const dx = m.clientX - start;
      if (Math.abs(dx) > 2) moved = true;
      if (moved) setLive(base + dx * props.step * (m.shiftKey ? 10 : 1));
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      if (moved && live() !== null) props.onCommit(live()!);
      setLive(null);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };
  return (
    <span class="tln" onMouseDown={down}>
      <input
        value={shown()}
        onFocus={(e) => e.currentTarget.select()}
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
        onChange={(e) => {
          const v = Number(e.currentTarget.value);
          if (Number.isFinite(v)) props.onCommit(v);
        }}
      />
      <Show when={props.unit}>
        <i>{props.unit}</i>
      </Show>
    </span>
  );
}

/** One property row: stopwatch, values, keyframe navigator. */
export function PropRow(props: { o: ShotObject; p: (typeof PROPS)[number] }) {
  const o = () => props.o;
  const keys = () => keysOf(o(), props.p.id);
  const isAnim = () => animated(o(), props.p.id);
  const now = () => frameNow();
  const atKey = () => keys().find((k) => k.frame === now());
  const values = () => valueOf(o(), props.p.id);
  const commit = (i: number, v: number) => {
    const next = values().map((x, j) => (j === i ? props.p.back(v) : x));
    edit({ object: o().name, op: "set", prop: props.p.id, frame: now(), value: props.p.id === "opacity" ? next[0] : next });
  };
  const toggleKey = () =>
    atKey()
      ? edit({ object: o().name, op: "unkey", prop: props.p.id, frame: now() })
      : edit({ object: o().name, op: "key", prop: props.p.id, frame: now(), value: props.p.id === "opacity" ? values()[0] : values() });
  const go = (dir: -1 | 1) => {
    const f = now();
    const k = dir < 0 ? [...keys()].reverse().find((x) => x.frame < f) : keys().find((x) => x.frame > f);
    if (k) seek(secondsAt(k.frame));
  };
  return (
    <div class="tlp">
      <button
        type="button"
        class="tlsw"
        classList={{ on: isAnim() }}
        title={isAnim() ? "Stop animating (keeps the current value)" : "Animate: add a keyframe here"}
        onClick={() => (isAnim() ? edit({ object: o().name, op: "still", prop: props.p.id }) : toggleKey())}
      >
        <I n="clock" s="xs" />
      </button>
      <span class="tlpn">{props.p.name}</span>
      <span class="tlvals">
        <For each={values()}>{(v, i) => <Num value={props.p.show(v)} step={props.p.step} unit={i() === values().length - 1 ? props.p.unit : undefined} onCommit={(x) => commit(i(), x)} />}</For>
      </span>
      <span class="tlnav">
        <button type="button" title="Previous keyframe" disabled={!keys().some((k) => k.frame < now())} onClick={() => go(-1)}>
          <I n="cl" s="xs" />
        </button>
        <button type="button" class="kd" classList={{ on: !!atKey() }} title={atKey() ? "Remove the keyframe here" : "Add a keyframe here"} onClick={toggleKey} />
        <button type="button" title="Next keyframe" disabled={!keys().some((k) => k.frame > now())} onClick={() => go(1)}>
          <I n="cr" s="xs" />
        </button>
      </span>
    </div>
  );
}

/** A property's keyframe track: diamonds you can drag in time, or right-click for easing. */
export function KeyTrack(props: { o: ShotObject; p: Prop; pct: (frame: number) => string; frameAt: (x: number) => number }) {
  const [drag, setDrag] = createSignal<{ from: number; to: number } | null>(null);
  return (
    <div class="tlk">
      <For each={keysOf(props.o, props.p)}>
        {(k) => (
          <button
            type="button"
            class="dia"
            data-ease={k.easing}
            classList={{ now: k.frame === frameNow() }}
            style={{ left: props.pct(drag()?.from === k.frame ? drag()!.to : k.frame) }}
            title={`${tc(k.frame)} · ${EASE.find((e) => e.id === k.easing)?.name ?? k.easing} (drag to move, right-click for easing)`}
            onMouseDown={(e) => {
              if (e.button !== 0) return;
              e.preventDefault();
              const move = (m: MouseEvent) => setDrag({ from: k.frame, to: props.frameAt(m.clientX) });
              const up = () => {
                window.removeEventListener("mousemove", move);
                window.removeEventListener("mouseup", up);
                const d = drag();
                setDrag(null);
                if (!d || d.to === d.from) return void seek(secondsAt(k.frame));
                edit(
                  { object: props.o.name, op: "unkey", prop: props.p, frame: d.from },
                  { object: props.o.name, op: "key", prop: props.p, frame: d.to, value: k.value },
                  { object: props.o.name, op: "easing", prop: props.p, frame: d.to, value: k.easing },
                );
              };
              window.addEventListener("mousemove", move);
              window.addEventListener("mouseup", up);
            }}
            onContextMenu={(e) => {
              e.preventDefault();
              menuAt(
                e.currentTarget as Element,
                () => [
                  { head: `Keyframe at ${tc(k.frame)}` },
                  ...EASE.map((x) => ({ label: x.name, checked: k.easing === x.id, run: () => edit({ object: props.o.name, op: "easing", prop: props.p, frame: k.frame, value: x.id }) })),
                  { sep: true },
                  { label: "Delete keyframe", icon: "trash", run: () => edit({ object: props.o.name, op: "unkey", prop: props.p, frame: k.frame }) },
                ],
                { width: 230 },
              );
            }}
          />
        )}
      </For>
    </div>
  );
}

/** The Timeline dock for a film's Blender shots. */
export function TimelineDock() {
  let ruler: HTMLDivElement | undefined;
  const info = () => shots.info;
  const span = () => Math.max(1, (info()?.end ?? 1) - (info()?.start ?? 1));
  const pct = (frame: number) => `${(((frame - (info()?.start ?? 1)) / span()) * 100).toFixed(3)}%`;
  const frameAt = (x: number) => {
    if (!ruler || !info()) return 1;
    const r = ruler.getBoundingClientRect();
    return Math.round(info()!.start + Math.max(0, Math.min(1, (x - r.left) / r.width)) * span());
  };
  const scrub = (e: MouseEvent) => {
    const go = (m: MouseEvent) => seek(secondsAt(frameAt(m.clientX)));
    go(e);
    const up = () => {
      window.removeEventListener("mousemove", go);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", go);
    window.addEventListener("mouseup", up);
  };
  const [rw, setRw] = createSignal(600);
  const ticks = () => {
    const i = info();
    if (!i) return [];
    const fps = Math.round(i.fps);
    const sec = span() / fps;
    // A label every 70 px or more, on a round number of seconds.
    const most = Math.max(2, Math.floor(rw() / 70));
    const step = [0.5, 1, 2, 5, 10, 15, 30, 60].find((s) => sec / s <= most) ?? 120;
    const out: number[] = [];
    for (let s = 0; s * fps <= span() + 0.001; s += step) out.push(i.start + Math.round(s * fps));
    return out;
  };
  return (
    <div class="tl" data-timeline>
      <div class="tlh">
        <select value={shots.shot ?? ""} onChange={(e) => e.currentTarget.value && void openShot(e.currentTarget.value)} aria-label="Shot">
          <option value="">{shots.list.length ? "Choose a shot…" : "No editable shots in this film"}</option>
          <For each={shots.list}>
            {(s) => (
              // selected per option: the list is replaced after every save, and a select keeps no value for new options.
              <option value={s.path} selected={s.path === shots.shot}>
                {s.name}
              </option>
            )}
          </For>
        </select>
        <Show when={shots.shot}>
          <span class="faint tltc">{tc(frameNow())}</span>
          <span class="grow" />
          <button type="button" class="tbn sm" title="Put the shot back as it was before the last change" disabled={!shots.list.find((s) => s.path === shots.shot)?.versions} onClick={() => void undoShot()}>
            <I n="undo" s="xs" />
            Undo
          </button>
          <button type="button" class="tbn sm" title="Render a quick preview into the player" disabled={!!shots.busy} onClick={() => void render(true)}>
            Preview
          </button>
          <button type="button" class="pbn sm" title="Render the shot at full quality as a new version in out/" disabled={!!shots.busy} onClick={() => void render(false)}>
            Render
          </button>
          <button type="button" class="tbn sm" title="Open the animation and effects editor (Ctrl+Shift+E)" onClick={() => void import("./Animate").then((m) => m.openAnimator())}>
            <I n="full" s="xs" />
            Editor
          </button>
        </Show>
      </div>
      <Show when={shots.busy || shots.error}>
        <div class="tlstat" classList={{ err: !!shots.error }}>
          <Show when={shots.busy} fallback={shots.error}>
            <I n="spin" s="xs" /> {shots.busy}
            {shots.busy?.startsWith("Render") ? ` ${shots.pct}%` : ""}
          </Show>
        </div>
      </Show>
      <Show
        when={info()}
        fallback={
          <div class="faint fempty">
            {shots.list.length
              ? "Choose a shot to edit its layers and keyframes."
              : "Ask the chat to build its animation as a Blender shot (it saves to shots/ in the film). Then edit its text, colors, moves and timing here, like in After Effects."}
          </div>
        }
      >
        <div class="tlg">
          <div class="tlcol">
            <div class="tlrh">Layer</div>
            <For each={info()!.objects}>
              {(o) => (
                <>
                  <div class="tll" classList={{ sel: shots.sel === o.name, off: o.hidden }} onClick={() => setShots("sel", o.name)}>
                    <button type="button" class="tltw" onClick={(e) => (e.stopPropagation(), setShots("open", o.name, !shots.open[o.name]))}>
                      <I n={shots.open[o.name] ? "cd" : "cr"} s="xs" />
                    </button>
                    <button type="button" class="tleye" title={o.hidden ? "Show in the render" : "Hide in the render"} onClick={(e) => (e.stopPropagation(), edit({ object: o.name, op: "hide", value: !o.hidden }))}>
                      <I n={o.hidden ? "eyeoff" : "eye"} s="xs" />
                    </button>
                    <I n={ICON[o.type] ?? "cube"} s="xs" />
                    <span class="ell">{o.name}</span>
                  </div>
                  <Show when={shots.open[o.name]}>
                    <Show when={o.text !== null}>
                      <div class="tlp">
                        <span class="tlsw sp" />
                        <span class="tlpn">Source Text</span>
                        <input class="tltext" value={o.text ?? ""} onChange={(e) => edit({ object: o.name, op: "text", value: e.currentTarget.value })} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
                      </div>
                    </Show>
                    <Show when={o.color}>
                      <div class="tlp">
                        <span class="tlsw sp" />
                        <span class="tlpn">Color</span>
                        <input type="color" class="tlcolor" value={o.color!} onChange={(e) => edit({ object: o.name, op: "color", value: e.currentTarget.value })} />
                        <span class="faint">{o.color}</span>
                      </div>
                    </Show>
                    <div class="tlgrp">Transform</div>
                    <For each={PROPS.filter((p) => p.id !== "opacity" || o.opacity !== null)}>{(p) => <PropRow o={o} p={p} />}</For>
                  </Show>
                </>
              )}
            </For>
          </div>
          <div class="tltrk">
            <div
              class="tlruler"
              ref={(el) => {
                ruler = el;
                new ResizeObserver(() => setRw(el.clientWidth)).observe(el);
              }}
              onMouseDown={scrub}
            >
              <For each={ticks()}>{(f) => <span style={{ left: pct(f) }}>{`${+((f - (info()?.start ?? 1)) / (info()?.fps || 24)).toFixed(1)}s`}</span>}</For>
            </div>
            <For each={info()!.objects}>
              {(o) => (
                <>
                  <div class="tlbarrow" classList={{ sel: shots.sel === o.name }}>
                    <i class="tlbar" classList={{ off: o.hidden }} />
                    {/* Every keyframe of the layer, collapsed onto its bar, as in After Effects. */}
                    <For each={[...new Set(PROPS.flatMap((p) => keysOf(o, p.id).map((k) => k.frame)))]}>{(f) => <b class="dim" style={{ left: pct(f) }} />}</For>
                  </div>
                  <Show when={shots.open[o.name]}>
                    <Show when={o.text !== null}>
                      <div class="tlk" />
                    </Show>
                    <Show when={o.color}>
                      <div class="tlk" />
                    </Show>
                    <div class="tlk grp" />
                    <For each={PROPS.filter((p) => p.id !== "opacity" || o.opacity !== null)}>{(p) => <KeyTrack o={o} p={p.id} pct={pct} frameAt={frameAt} />}</For>
                  </Show>
                </>
              )}
            </For>
            <u class="tlcti" style={{ left: pct(frameNow()) }} />
          </div>
        </div>
      </Show>
    </div>
  );
}

/** Keep the film's playhead readable for the timeline (re-export for tests). */
export const _film = film;
