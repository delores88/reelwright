// The Recorder dock's video side (0.9.0): what to record, the camera and microphone, the live
// preview, Record / Stop / Cancel with the time, the last takes, and plain words when a device
// won't open. capture-state.ts does the work; this file draws it.
import { createEffect, For, on, onCleanup, onMount, Show } from "solid-js";
import { film } from "../state/film";
import { sizeText } from "../state/chat";
import { isOpen } from "../state/ui";
import { I } from "../ui/icons";
import { Details } from "./CaptureDetails";
import { busy, cancelTake, cap, choose, clock, closePreview, CORNERS, onStreams, openPreview, openPrivacy, SOURCES, startTake, stopTake } from "./capture-state";

function Preview() {
  let cam: HTMLVideoElement | undefined;
  let scr: HTMLVideoElement | undefined;
  onMount(() => {
    const off = onStreams((c, s) => {
      // A MediaStream plays through srcObject: the app's content policy allows no blob: media.
      if (cam && cam.srcObject !== c) cam.srcObject = c;
      if (scr && scr.srcObject !== s) scr.srcObject = s;
    });
    onCleanup(off);
  });
  const corner = () => cap.settings.corner;
  return (
    <div class="capview" data-screen={cap.live.screen ? "" : undefined} data-corner={corner()}>
      <video ref={scr} class="scr" muted autoplay playsinline aria-label="The screen being recorded" />
      <video ref={cam} class="cam" muted autoplay playsinline aria-label="The camera" />
      <Show when={!cap.live.camera && !cap.live.screen}>
        <div class="capoff">
          <I n={cap.settings.source === "camera" ? "video" : "monitor"} />
          <span>
            {cap.phase === "opening" ? "Opening the camera…" : cap.settings.source === "screen" ? "Record opens Windows' picker: choose the whole screen or one window." : "The camera is off."}
          </span>
        </div>
      </Show>
      <Show when={cap.phase === "recording" || cap.phase === "saving"}>
        <span class="caprec" role="status">
          <i />
          {cap.phase === "saving" ? "Saving" : clock(cap.elapsed)}
        </span>
      </Show>
    </div>
  );
}

export function CaptureRecorder() {
  // The camera is on while this side of the dock shows a camera source (and while a take records).
  createEffect(
    on(
      () => [isOpen("recorder"), cap.mode, cap.settings.source, film.path] as const,
      ([open, mode, source]) => {
        if (open && mode === "video" && source !== "screen") void openPreview();
        else closePreview();
      },
    ),
  );
  onCleanup(closePreview);
  const locked = () => busy();
  const screenish = () => cap.settings.source !== "camera";
  const cameraish = () => cap.settings.source !== "screen";
  return (
    <div class="capture" data-phase={cap.phase} data-source={cap.settings.source}>
      <div class="seg capsrc" role="radiogroup" aria-label="What to record">
        <For each={SOURCES}>
          {(s) => (
            <button
              type="button"
              role="radio"
              aria-checked={cap.settings.source === s.id}
              class={cap.settings.source === s.id ? "on" : ""}
              title={s.detail}
              disabled={locked()}
              onClick={() => choose("source", s.id)}
            >
              {s.name}
            </button>
          )}
        </For>
      </div>
      {/* Record and Stop come before the preview, so a short dock row still shows them without scrolling. */}
      <div class="caprow">
        <span class="capmeter" title="The microphone's level">
          <i style={{ width: `${Math.round(cap.level * 100)}%` }} />
        </span>
        <span class="num tim">{clock(cap.elapsed)}</span>
        <span class="grow" />
        <Show
          when={cap.phase === "recording" || cap.phase === "saving"}
          fallback={
            <button type="button" class="pbn recgo" disabled={!film.path || cap.phase === "starting" || cap.phase === "opening"} onClick={() => void startTake()}>
              <I n="rec" s="s" />
              {cap.phase === "starting" ? "Starting…" : "Record"}
            </button>
          }
        >
          <button type="button" class="tbn pl" disabled={cap.phase === "saving"} onClick={() => void cancelTake()}>
            Cancel
          </button>
          <button type="button" class="pbn stopb" disabled={cap.phase === "saving"} onClick={() => void stopTake()}>
            <I n="stopi" s="s" />
            {cap.phase === "saving" ? "Saving…" : "Stop"}
          </button>
        </Show>
      </div>
      <Preview />
      <Show when={cap.problem}>
        {(p) => (
          <div class="callout capprob" role="alert">
            <I n="alert" s="s" />
            <span>
              <b>{p().title}.</b> {p().detail} {p().fix}
              <Details more={p().more} />
              <Show when={p().settings}>
                {(d) => (
                  <button type="button" class="lnk" onClick={() => void openPrivacy(d())}>
                    Open Windows' {d() === "camera" ? "camera" : "microphone"} settings
                  </button>
                )}
              </Show>
            </span>
          </div>
        )}
      </Show>
      <div class="capset">
        <Show when={cameraish()}>
          <label>
            <span>Camera</span>
            <select value={cap.settings.camera ?? ""} disabled={locked()} onChange={(e) => choose("camera", e.currentTarget.value || null)}>
              <option value="">{cap.cameras[0] ? `First camera (${cap.cameras[0]})` : "First camera"}</option>
              <For each={cap.cameras}>{(c) => <option value={c}>{c}</option>}</For>
              <Show when={cap.settings.camera && !cap.cameras.includes(cap.settings.camera)}>
                <option value={cap.settings.camera!}>{cap.settings.camera}{cap.cameras.length ? " (not connected)" : ""}</option>
              </Show>
            </select>
          </label>
        </Show>
        <label>
          <span>Microphone</span>
          <select value={cap.settings.microphone ?? ""} disabled={locked()} onChange={(e) => choose("microphone", e.currentTarget.value || null)}>
            <option value="">Windows' default</option>
            <For each={cap.microphones}>{(m) => <option value={m}>{m}</option>}</For>
            <Show when={cap.settings.microphone && cap.settings.microphone !== "none" && !cap.microphones.includes(cap.settings.microphone)}>
              <option value={cap.settings.microphone!}>{cap.settings.microphone}{cap.microphones.length ? " (not connected)" : ""}</option>
            </Show>
            <option value="none">No microphone</option>
          </select>
        </label>
        <Show when={screenish()}>
          <label>
            <span>Share</span>
            <select value={cap.settings.screen} disabled={locked()} onChange={(e) => choose("screen", e.currentTarget.value as "screen" | "window")}>
              <option value="screen">The whole screen</option>
              <option value="window">One window</option>
            </select>
          </label>
          <label class="capchk">
            <input type="checkbox" checked={cap.settings.system_sound} disabled={locked()} onChange={(e) => choose("system_sound", e.currentTarget.checked)} />
            <span>The computer's sound too</span>
          </label>
        </Show>
        <Show when={cap.settings.source === "screen_camera"}>
          <label>
            <span>Camera corner</span>
            <select value={cap.settings.corner} disabled={locked()} onChange={(e) => choose("corner", e.currentTarget.value as (typeof CORNERS)[number]["id"])}>
              <For each={CORNERS}>{(c) => <option value={c.id}>{c.name}</option>}</For>
            </select>
          </label>
        </Show>
      </div>
      <Show when={cap.said && !cap.problem}>
        <div class="faint capsaid" role="status">
          {cap.said}
        </div>
      </Show>
      <For each={cap.last}>
        {(t) => (
          <div class="captake" data-take={t.file} data-gone={t.gone ? "" : undefined}>
            <I n={t.source === "camera" ? "video" : "monitor"} s="s" />
            <span class="ell">
              <b>{t.file.split("/").pop()}</b>
              <small>
                {t.gone
                  ? "This file is gone from the film's folder."
                  : `${clock(t.seconds)} · ${t.width}×${t.height} · ${Math.round(t.fps)} fps · ${sizeText(t.bytes)}${t.remade ? " · made again from the recording" : ""}`}
              </small>
            </span>
          </div>
        )}
      </For>
      <Show when={!film.path}>
        <small class="faint">Open a film first: takes are kept in its assets/recordings folder and placed on its edit.</small>
      </Show>
    </div>
  );
}
