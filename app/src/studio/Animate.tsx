// The animation and effects editor (0.5.4): a full workspace for a film's Blender shot, laid out like
// After Effects. Layers on the left, the shot in a large viewer, Effect Controls on the right
// (Transform, Text, Color and Glow, Camera, and the shot's own Motion Blur), and the timeline across
// the bottom. Every change goes into the Blender scene and a quick preview renders into the viewer.
import { createEffect, createSignal, For, on, Show } from "solid-js";
import { mediaUrl, studio, type ShotObject } from "../engine";
import { film, seek, setFilm } from "../state/film";
import { edit, frameNow, openShot, selObject, setShots, shots, shotVideo } from "../state/shots";
import { sessionClip } from "./player-state";
import { Num, PropRow, PROPS, TimelineDock, tc } from "./Timeline";
import { I, IB } from "../ui/icons";

export const [animOpen, setAnimOpen] = createSignal(false);

/** Open the editor on a shot (the first one when none is chosen). */
export function openAnimator() {
  if (!shots.shot && shots.list[0]) void openShot(shots.list[0].path);
  setAnimOpen(true);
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

export function AnimationEditor() {
  return (
    <Show when={animOpen()}>
      <div class="anim" role="dialog" aria-label="Animation and effects editor">
        <div class="axbar">
          <I n="cube" s="s" />
          <b>Animation and effects</b>
          <span class="faint">{shots.list.find((s) => s.path === shots.shot)?.name ?? "No shot open"} · Blender scene, edited live</span>
          <span class="grow" />
          <IB n="x" title="Back to the Studio (Esc)" onClick={() => setAnimOpen(false)} />
        </div>
        <div class="axlayers">
          <div class="axsec">Layers</div>
          <For each={shots.info?.objects ?? []} fallback={<div class="faint fempty">Open a shot below.</div>}>
            {(o) => (
              <button type="button" class="axlay" classList={{ on: shots.sel === o.name, off: o.hidden }} onClick={() => setShots("sel", o.name)}>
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
        <Viewer />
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
