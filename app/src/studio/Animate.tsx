// The animation and effects editor (0.5.4): a full workspace for a film's Blender shot, laid out like
// After Effects. Layers on the left, the shot in a large viewer, Effect Controls on the right
// (Transform, Text, Color and Glow, Camera, and the shot's own Motion Blur), and the timeline across
// the bottom. Every change goes into the Blender scene and a quick preview renders into the viewer.
import { createEffect, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import { inTauri, mediaUrl, studio, type ShotObject } from "../engine";
import { film, seek, setFilm } from "../state/film";
import { edit, frameNow, live, liveFrame, liveRead, openShot, saveLive, selObject, setShots, shots, shotVideo, startLive } from "../state/shots";
import { sessionClip } from "./player-state";
import { Num, PropRow, PROPS, TimelineDock, tc } from "./Timeline";
import { I, IB } from "../ui/icons";

export const [animOpen, setAnimOpen] = createSignal(false);

/** Open the editor on a shot (the first one when none is chosen). */
export function openAnimator() {
  if (!shots.shot && shots.list[0]) void openShot(shots.list[0].path);
  setAnimOpen(true);
}
/** Save the shot and close the editor, back to whatever was under it. */
export async function closeAnimator() {
  if (!animOpen()) return;
  await saveLive(true);
  setAnimOpen(false);
}

const ICON: Record<string, string> = { font: "text", camera: "video", mesh: "cube", curve: "edit", empty: "grid" };

function Field(props: { label: string; children: unknown }) {
  return (
    <div class="axf">
      <span class="axl">{props.label}</span>
      <span class="axv">{props.children as never}</span>
    </div>
  );
}

/** A setting of the layer (or of the shot, as "__scene__"). */
function AttrNum(props: { o: string; path: string; value: number | boolean | undefined; step: number; unit?: string; scale?: number }) {
  const k = props.scale ?? 1;
  return <Num value={Number(props.value ?? 0) * k} step={props.step} unit={props.unit} onCommit={(v) => edit({ object: props.o, op: "attr", path: props.path, value: v / k })} />;
}
function AttrCheck(props: { o: string; path: string; value: number | boolean | undefined }) {
  return <input type="checkbox" checked={!!props.value} onChange={(e) => edit({ object: props.o, op: "attr", path: props.path, value: e.currentTarget.checked })} />;
}

/** Effect Controls for the selected layer. */
function Controls(props: { o: ShotObject }) {
  const o = () => props.o;
  const a = () => o().attrs ?? {};
  return (
    <>
      <div class="axh">
        <I n={ICON[o().type] ?? "cube"} s="s" />
        <b class="ell">{o().name}</b>
      </div>
      <div class="axsec">Transform</div>
      <For each={PROPS.filter((p) => p.id !== "opacity" || o().opacity !== null)}>{(p) => <PropRow o={o()} p={p} />}</For>
      <Show when={o().text !== null}>
        <div class="axsec">Text</div>
        <Field label="Source Text">
          <input class="tltext" value={o().text ?? ""} onChange={(e) => edit({ object: o().name, op: "text", value: e.currentTarget.value })} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
        </Field>
        <Field label="Size">
          <AttrNum o={o().name} path="data.size" value={a()["data.size"]} step={0.01} />
        </Field>
        <Field label="Tracking">
          <AttrNum o={o().name} path="data.space_character" value={a()["data.space_character"]} step={0.01} unit="×" />
        </Field>
        <Field label="Extrude">
          <AttrNum o={o().name} path="data.extrude" value={a()["data.extrude"]} step={0.002} />
        </Field>
        <Field label="Bevel">
          <AttrNum o={o().name} path="data.bevel_depth" value={a()["data.bevel_depth"]} step={0.001} />
        </Field>
      </Show>
      <Show when={o().color || a().glow !== undefined}>
        <div class="axsec">Color and glow</div>
        <Show when={o().color}>
          <Field label="Color">
            <input type="color" class="tlcolor" value={o().color!} onChange={(e) => edit({ object: o().name, op: "color", value: e.currentTarget.value })} />
            <span class="faint">{o().color}</span>
          </Field>
        </Show>
        <Show when={a().glow !== undefined}>
          <Field label="Glow">
            <AttrNum o={o().name} path="glow" value={a().glow} step={0.05} />
          </Field>
        </Show>
      </Show>
      <Show when={o().type === "camera"}>
        <div class="axsec">Camera</div>
        <Field label="Focal length">
          <AttrNum o={o().name} path="data.lens" value={a()["data.lens"]} step={0.5} unit="mm" />
        </Field>
        <Field label="Depth of field">
          <AttrCheck o={o().name} path="data.dof.use_dof" value={a()["data.dof.use_dof"]} />
        </Field>
        <Show when={a()["data.dof.use_dof"]}>
          <Field label="Aperture">
            <AttrNum o={o().name} path="data.dof.aperture_fstop" value={a()["data.dof.aperture_fstop"]} step={0.05} unit="f/" />
          </Field>
          <Field label="Focus distance">
            <AttrNum o={o().name} path="data.dof.focus_distance" value={a()["data.dof.focus_distance"]} step={0.05} unit="m" />
          </Field>
        </Show>
      </Show>
    </>
  );
}

/** The shot in a large viewer, kept in step with the timeline's current time. */
function Viewer() {
  const [url, setUrl] = createSignal<string | null>(null);
  const [playing, setPlaying] = createSignal(false);
  let v: HTMLVideoElement | undefined;
  createEffect(
    on(
      () => [shots.shot, shots.list.find((s) => s.path === shots.shot)?.preview, shots.list.find((s) => s.path === shots.shot)?.render] as const,
      () => {
        const rel = shotVideo(shots.list.find((s) => s.path === shots.shot));
        if (!rel || !film.path) return setUrl(sessionClip()?.url ?? null);
        studio
          .harnessMedia(film.path, rel)
          .then((m) => setUrl(`${mediaUrl(m)}#${Date.now()}`))
          .catch(() => setUrl(sessionClip()?.url ?? null));
      },
    ),
  );
  createEffect(() => {
    const t = film.playhead;
    if (v && !playing() && Math.abs(v.currentTime - t) > 0.04) v.currentTime = t;
  });
  return (
    <div class="axview">
      <div class="axstage">
        <Show when={url()} fallback={<div class="faint">The shot's preview shows here.</div>}>
          <video
            ref={v}
            src={url()!}
            playsinline
            preload="auto"
            onTimeUpdate={(e) => playing() && setFilm("playhead", e.currentTarget.currentTime)}
            onEnded={() => setPlaying(false)}
          />
        </Show>
        <Show when={shots.busy}>
          <div class="axbusy">
            <I n="spin" s="s" /> {shots.busy} {shots.busy?.startsWith("Render") ? `${shots.pct}%` : ""}
          </div>
        </Show>
      </div>
      <div class="axtrans">
        <IB n="first" title="To the start" onClick={() => seek(0)} />
        <IB
          n={playing() ? "pause" : "play"}
          title={playing() ? "Pause" : "Play"}
          onClick={() => {
            if (!v) return;
            if (playing()) {
              v.pause();
              setPlaying(false);
            } else {
              void v.play();
              setPlaying(true);
            }
          }}
        />
        <span class="tltc">{tc(frameNow())}</span>
        <span class="faint">
          {shots.info ? `${shots.info.width}×${shots.info.height} · ${Math.round(shots.info.fps)} fps · frames ${shots.info.start}–${shots.info.end}` : ""}
        </span>
      </div>
    </div>
  );
}


/** The live viewer: Blender's own frame of the shot, with each layer's outline to click, drag, scale
 *  and rotate, and the selected layer's motion path. */
function LiveViewer() {
  const [url, setUrl] = createSignal<string | null>(null);
  let frameBox: HTMLDivElement | undefined;
  createEffect(
    on(
      () => shots.frame,
      (f) => {
        if (f && film.path) void studio.harnessMedia(film.path, f).then((m) => setUrl(mediaUrl(m)));
      },
    ),
  );
  let t: number | undefined;
  createEffect(
    on(
      frameNow,
      () => {
        window.clearTimeout(t);
        t = window.setTimeout(() => void liveFrame(), 90);
      },
      { defer: true },
    ),
  );
  const norm = (e: MouseEvent) => {
    const r = frameBox!.getBoundingClientRect();
    return [(e.clientX - r.left) / r.width, (e.clientY - r.top) / r.height];
  };
  const obj = (name: string) => shots.info?.objects.find((o) => o.name === name);
  /** Follow the pointer, sending the latest step to Blender as the previous one finishes. */
  function drag(e: MouseEvent, step: (x: number, y: number) => Promise<unknown>) {
    e.preventDefault();
    e.stopPropagation();
    let pending: number[] | null = null;
    let sending = false;
    const send = async () => {
      if (sending || !pending) return;
      sending = true;
      const p = pending;
      pending = null;
      try {
        await step(p[0], p[1]);
        setShots("dirty", true);
        await liveFrame(480);
      } finally {
        sending = false;
        if (pending) void send();
      }
    };
    const move = (m: MouseEvent) => {
      pending = norm(m);
      void send();
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      window.setTimeout(() => void liveRead().then(() => liveFrame()), 150);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }
  const moveLayer = (b: (typeof shots.boxes)[number], e: MouseEvent) => {
    setShots("sel", b.name);
    const [sx, sy] = norm(e);
    drag(e, (x, y) => live({ cmd: "move", object: b.name, frame: frameNow(), to: [b.cx + x - sx, b.cy + y - sy] }));
  };
  const scaleLayer = (b: (typeof shots.boxes)[number], e: MouseEvent) => {
    const o = obj(b.name);
    if (!o) return;
    const [sx, sy] = norm(e);
    const d0 = Math.hypot(sx - b.cx, sy - b.cy) || 0.01;
    const s0 = [...o.props.scale];
    drag(e, (x, y) => {
      const f = Math.max(0.05, Math.hypot(x - b.cx, y - b.cy) / d0);
      return live({ cmd: "edits", edits: [{ object: b.name, op: "set", prop: "scale", frame: frameNow(), value: s0.map((v) => v * f) }] });
    });
  };
  const rotateLayer = (b: (typeof shots.boxes)[number], e: MouseEvent) => {
    const o = obj(b.name);
    if (!o) return;
    const [sx, sy] = norm(e);
    const a0 = Math.atan2(sy - b.cy, sx - b.cx);
    const r0 = [...o.props.rotation];
    drag(e, (x, y) => {
      const da = ((Math.atan2(y - b.cy, x - b.cx) - a0) * 180) / Math.PI;
      return live({ cmd: "edits", edits: [{ object: b.name, op: "set", prop: "rotation", frame: frameNow(), value: [r0[0], r0[1], r0[2] - da] }] });
    });
  };
  const pathPts = () => shots.path.map((p) => `${(p[1] * 1000).toFixed(1)},${(p[2] * 1000).toFixed(1)}`).join(" ");
  const keyDots = () => {
    const o = selObject();
    if (!o || !shots.path.length) return [];
    return o.keys.position.map((k) => shots.path.reduce((best, p) => (Math.abs(p[0] - k.frame) < Math.abs(best[0] - k.frame) ? p : best), shots.path[0]));
  };
  const clamp = (v: number) => Math.max(-0.02, Math.min(1.02, v));
  return (
    <div class="axview">
      <div class="axstage">
        <div class="axframe" ref={frameBox} style={{ "aspect-ratio": `${shots.info?.width ?? 16} / ${shots.info?.height ?? 9}` }} onMouseDown={() => setShots("sel", null)}>
          <Show when={url()}>
            <img src={url()!} alt="" draggable={false} />
          </Show>
          <svg class="axover" viewBox="0 0 1000 1000" preserveAspectRatio="none" aria-hidden="true">
            <Show when={shots.path.length > 1}>
              <polyline points={pathPts()} />
              <For each={keyDots()}>{(p) => <circle cx={p[1] * 1000} cy={p[2] * 1000} r="6" />}</For>
            </Show>
          </svg>
          <For each={shots.boxes}>
            {(b) => (
              <div
                class="axbox"
                classList={{ sel: shots.sel === b.name }}
                title={`${b.name}: drag to move`}
                style={{
                  left: `${clamp(b.x0) * 100}%`,
                  top: `${clamp(b.y0) * 100}%`,
                  width: `max(14px, ${(clamp(b.x1) - clamp(b.x0)) * 100}%)`,
                  height: `max(14px, ${(clamp(b.y1) - clamp(b.y0)) * 100}%)`,
                }}
                onMouseDown={(e) => moveLayer(b, e)}
              >
                <span class="axname">{b.name}</span>
                <Show when={shots.sel === b.name}>
                  <i class="axh-s tl" onMouseDown={(e) => scaleLayer(b, e)} />
                  <i class="axh-s tr" onMouseDown={(e) => scaleLayer(b, e)} />
                  <i class="axh-s bl" onMouseDown={(e) => scaleLayer(b, e)} />
                  <i class="axh-s br" onMouseDown={(e) => scaleLayer(b, e)} />
                  <i class="axh-r" title="Drag to rotate" onMouseDown={(e) => rotateLayer(b, e)} />
                </Show>
              </div>
            )}
          </For>
        </div>
        <Show when={shots.busy}>
          <div class="axbusy">
            <I n="spin" s="s" /> {shots.busy}
          </div>
        </Show>
      </div>
      <div class="axtrans">
        <IB n="first" title="To the start" onClick={() => seek(0)} />
        <span class="tltc">{tc(frameNow())}</span>
        <span class="faint">Live in Blender · click a layer to select it, drag to move, corners to scale, the top handle to rotate</span>
        <span class="grow" />
        <Show when={shots.dirty}>
          <span class="axdirty">Unsaved changes</span>
        </Show>
        <button type="button" class="pbn sm" disabled={!shots.dirty || !!shots.busy} onClick={() => void saveLive()}>
          Save
        </button>
      </div>
    </div>
  );
}

export function AnimationEditor() {
  // In the app, the editor works live in Blender; the preview build shows the shot's video.
  createEffect(
    on(
      () => [animOpen(), shots.shot] as const,
      ([open, shot]) => {
        const preview = new URLSearchParams(location.search).get("live") === "1";
        if (open && shot && (inTauri() || preview) && !shots.live) void startLive();
      },
    ),
  );
  // Escape leaves the editor (a field being typed in, an open menu or a dialog takes it first).
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !animOpen() || e.defaultPrevented) return;
    if (document.querySelector(".dlg, .pop.ov")) return;
    const t = e.target as HTMLElement;
    e.preventDefault();
    e.stopPropagation();
    if (t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement) return t.blur();
    void closeAnimator();
  };
  onMount(() => window.addEventListener("keydown", onKey, true));
  onCleanup(() => window.removeEventListener("keydown", onKey, true));
  return (
    <Show when={animOpen()}>
      <div class="anim" role="dialog" aria-label="Animation and effects editor">
        <div class="axbar">
          <button type="button" class="tbn pl" title="Back to the film; the shot is saved (Esc)" onClick={() => void closeAnimator()}>
            <I n="cl" s="s" />
            Back to {film.name || "the film"}
          </button>
          <span class="axsep" />
          <I n="cube" s="s" />
          <b>Animation and effects</b>
          <span class="faint">{shots.list.find((s) => s.path === shots.shot)?.name ?? "No shot open"} · Blender scene, edited live</span>
          <span class="grow" />
          <IB n="x" title="Close (Esc)" onClick={() => void closeAnimator()} />
        </div>
        <div class="axlayers">
          <div class="axsec">Layers</div>
          <For each={shots.info?.objects ?? []} fallback={<div class="faint fempty">Open a shot below.</div>}>
            {(o) => (
              <button type="button" class="axlay" classList={{ on: shots.sel === o.name, off: o.hidden }} onClick={() => (setShots("sel", o.name), shots.live && void liveRead())}>
                <I n={ICON[o.type] ?? "cube"} s="xs" />
                <span class="ell">{o.name}</span>
                <span class="faint">{PROPS.reduce((n, p) => n + ((o.keys as Record<string, unknown[] | undefined>)[p.id]?.length ?? 0), 0) || ""}</span>
              </button>
            )}
          </For>
          <Show when={shots.info}>
            <div class="axsec">Shot</div>
            <button type="button" class="axlay" classList={{ on: shots.sel === null }} onClick={() => setShots("sel", null)}>
              <I n="settings" s="xs" />
              <span class="ell">Shot settings</span>
            </button>
          </Show>
        </div>
        <Show when={shots.live} fallback={<Viewer />}>
          <LiveViewer />
        </Show>
        <div class="axfx">
          <div class="axsec top">Effect Controls</div>
          <Show
            when={selObject()}
            fallback={
              <Show when={shots.info}>
                <div class="axh">
                  <I n="settings" s="s" />
                  <b>Shot settings</b>
                </div>
                <Field label="Motion blur">
                  <AttrCheck o="__scene__" path="render.use_motion_blur" value={shots.info!.attrs?.["render.use_motion_blur"]} />
                </Field>
                <Show when={shots.info!.attrs?.["render.use_motion_blur"]}>
                  <Field label="Shutter">
                    <AttrNum o="__scene__" path="render.motion_blur_shutter" value={shots.info!.attrs?.["render.motion_blur_shutter"]} step={0.01} />
                  </Field>
                </Show>
              </Show>
            }
          >
            {(o) => <Controls o={o()} />}
          </Show>
        </div>
        <div class="axtl">
          <TimelineDock />
        </div>
      </div>
    </Show>
  );
}
