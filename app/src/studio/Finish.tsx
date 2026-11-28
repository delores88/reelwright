// Manual tools for what a film's chat made (0.5.3): the Look and Mixer docks' controls for the clip
// in the player, the trim bar, the player's live preview, and the time strip's ruler and waveform.
// Manual means tweaking what the AI did: everything here previews at once and saves as a new version.
import { createEffect, For, Show } from "solid-js";
import { film } from "../state/film";
import { anyChange, clearTrim, fin, levelAt, lookChanged, lookFilter, previewVolume, resetLook, resetSound, saveVersion, setFin, setIn, setOut, soundChanged, trimmed, warmScale } from "../state/finish";
import { sessionClip } from "./player-state";
import { I } from "../ui/icons";

const mmss = (t: number) => `${Math.floor(t / 60)}:${(t % 60).toFixed(1).padStart(4, "0")}`;

/** Live preview on the player's video: the look as a filter, the sound settings as its volume. */
export function bindPreview(el: HTMLVideoElement) {
  createEffect(() => {
    const on = !!sessionClip();
    el.style.filter = on ? lookFilter() : "";
    el.volume = on ? previewVolume() : 1;
  });
}

/** The warmth matrix the look's filter points at (red up, blue down). */
export function WarmFilter() {
  return (
    <svg width="0" height="0" style={{ position: "absolute" }} aria-hidden="true">
      <filter id="rw-warm" color-interpolation-filters="sRGB">
        <feColorMatrix type="matrix" values={`${warmScale().r.toFixed(3)} 0 0 0 0  0 1 0 0 0  0 0 ${warmScale().b.toFixed(3)} 0 0  0 0 0 1 0`} />
      </filter>
    </svg>
  );
}

function Slider(props: { label: string; value: number; min: number; max: number; step: number; show: (v: number) => string; onInput: (v: number) => void }) {
  return (
    <label class="fsl">
      <span class="fsl-l">{props.label}</span>
      <input type="range" min={props.min} max={props.max} step={props.step} value={props.value} onInput={(e) => props.onInput(Number(e.currentTarget.value))} onDblClick={() => props.onInput(0)} />
      <span class="fsl-v">{props.show(props.value)}</span>
    </label>
  );
}
const signed = (v: number) => `${v > 0 ? "+" : ""}${Math.round(v * 100)}`;

/** Trim (In and Out at the playhead), then Save as a new version. Shared by Look and Mixer. */
export function FinishBar() {
  return (
    <div class="fbar">
      <div class="ftrim">
        <span class="faint">Trim</span>
        <span>
          In <b>{fin.edits.start !== null ? mmss(fin.edits.start) : "start"}</b> · Out <b>{fin.edits.end !== null ? mmss(fin.edits.end) : "end"}</b>
        </span>
        <span class="grow" />
        <button type="button" class="tbn sm" title="Set In at the playhead (I)" onClick={() => setIn(film.playhead)}>
          In
        </button>
        <button type="button" class="tbn sm" title="Set Out at the playhead (O)" onClick={() => setOut(film.playhead)}>
          Out
        </button>
        <Show when={trimmed()}>
          <button type="button" class="tbn sm pl" title="Keep the whole clip" onClick={clearTrim}>
            Clear
          </button>
        </Show>
      </div>
      <button type="button" class="pbn fsave" disabled={!anyChange() || fin.busy} onClick={() => void saveVersion()}>
        <I n={fin.busy ? "spin" : "check"} s="s" />
        {fin.busy ? `Saving… ${fin.pct}%` : "Save as a new version"}
      </button>
      <Show when={fin.note}>
        <div class="fnote2">{fin.note}</div>
      </Show>
      <div class="faint fask">For anything else, ask the chat.</div>
    </div>
  );
}

/** The Look dock for a film made by its chat. */
export function SessionLook() {
  return (
    <div class="fdock" data-session-look>
      <Show when={sessionClip()} fallback={<div class="faint fempty">Play one of the film's clips to adjust its look.</div>}>
        <Slider label="Exposure" value={fin.edits.exposure} min={-1} max={1} step={0.01} show={(v) => `${v > 0 ? "+" : ""}${v.toFixed(2)} EV`} onInput={(v) => setFin("edits", "exposure", v)} />
        <Slider label="Contrast" value={fin.edits.contrast} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setFin("edits", "contrast", v)} />
        <Slider label="Saturation" value={fin.edits.saturation} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setFin("edits", "saturation", v)} />
        <Slider label="Warmth" value={fin.edits.warmth} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setFin("edits", "warmth", v)} />
        <div class="frow">
          <span class="faint">{lookChanged() ? "Previewing in the player" : "The original look"}</span>
          <span class="grow" />
          <button type="button" class="tbn sm" disabled={!lookChanged()} onClick={resetLook}>
            Reset look
          </button>
        </div>
        <FinishBar />
      </Show>
    </div>
  );
}

/** The Mixer dock for a film made by its chat: one channel strip, like OBS's, for the clip's sound. */
export function SessionMixer() {
  const level = () => levelAt(film.playhead);
  return (
    <div class="fdock" data-session-mixer>
      <Show when={sessionClip()} fallback={<div class="faint fempty">Play one of the film's clips to adjust its sound.</div>}>
        <div class="fch">
          <div class="fch-h">
            <b class="ell">Film audio</b>
            <span class="faint">{fin.edits.mute ? "Muted" : `${fin.edits.gain_db > 0 ? "+" : ""}${fin.edits.gain_db.toFixed(1)} dB`}</span>
            <span class="grow" />
            <button type="button" class="tgb" classList={{ off: fin.edits.mute }} title={fin.edits.mute ? "Unmute" : "Mute"} onClick={() => setFin("edits", "mute", !fin.edits.mute)}>
              <I n={fin.edits.mute ? "mute" : "vol"} s="s" />
            </button>
          </div>
          <div class="fmeter" title="Level at the playhead (dBFS)">
            <i style={{ width: `${level()}%` }} />
            <For each={[-48, -36, -24, -12, -6, 0]}>{(db) => <u style={{ left: `${((db + 60) / 60) * 100}%` }} title={`${db} dB`} />}</For>
          </div>
          <input class="ffader" type="range" min={-30} max={12} step={0.5} value={fin.edits.gain_db} onInput={(e) => setFin("edits", "gain_db", Number(e.currentTarget.value))} onDblClick={() => setFin("edits", "gain_db", 0)} aria-label="Volume" />
          <Show when={fin.edits.gain_db > 0}>
            <div class="faint fask">A boost above 0 dB is heard once it's saved.</div>
          </Show>
        </div>
        <div class="fgrid">
          <label>
            Fade in
            <input type="number" min={0} max={10} step={0.25} value={fin.edits.fade_in} onInput={(e) => setFin("edits", "fade_in", Math.max(0, Number(e.currentTarget.value) || 0))} />s
          </label>
          <label>
            Fade out
            <input type="number" min={0} max={10} step={0.25} value={fin.edits.fade_out} onInput={(e) => setFin("edits", "fade_out", Math.max(0, Number(e.currentTarget.value) || 0))} />s
          </label>
          <label class="wide">
            Loudness
            <select value={fin.edits.loudness === null ? "" : String(fin.edits.loudness)} onChange={(e) => setFin("edits", "loudness", e.currentTarget.value ? Number(e.currentTarget.value) : null)}>
              <option value="">Keep as made</option>
              <option value="-14">-14 LUFS (YouTube, Shorts)</option>
              <option value="-16">-16 LUFS (LinkedIn, podcasts)</option>
              <option value="-23">-23 LUFS (broadcast)</option>
            </select>
          </label>
        </div>
        <div class="frow">
          <span class="grow" />
          <button type="button" class="tbn sm" disabled={!soundChanged()} onClick={resetSound}>
            Reset sound
          </button>
        </div>
        <FinishBar />
      </Show>
    </div>
  );
}

/** The time strip's waveform, In/Out shading and ruler for a clip (no scenes to draw). */
export function ClipStrip(props: { pct: (t: number) => string }) {
  const path = () => {
    const l = fin.levels;
    if (!l.length || !film.total) return "";
    const n = Math.min(400, l.length);
    const step = l.length / n;
    let d = "M0,20";
    for (let i = 0; i < n; i++) {
      let peak = 0;
      for (let j = Math.floor(i * step); j < Math.floor((i + 1) * step); j++) peak = Math.max(peak, l[j] ?? 0);
      const h = (peak / 100) * 18;
      d += ` L${((i / n) * 1000).toFixed(1)},${(20 - h).toFixed(1)}`;
    }
    return d + " L1000,20 Z";
  };
  return (
    <>
      <svg class="fwave" viewBox="0 0 1000 20" preserveAspectRatio="none" aria-hidden="true">
        <path d={path()} />
      </svg>
      <Show when={fin.edits.start !== null}>
        <span class="fcut" style={{ left: 0, width: props.pct(fin.edits.start!) }} />
      </Show>
      <Show when={fin.edits.end !== null}>
        <span class="fcut" style={{ left: props.pct(fin.edits.end!), right: 0 }} />
      </Show>
    </>
  );
}

/** Tick marks under a clip's time strip. */
export function Ruler(props: { pct: (t: number) => string }) {
  const ticks = () => {
    const total = film.total;
    if (!total) return [];
    const step = [1, 2, 5, 10, 15, 30, 60, 120, 300].find((s) => total / s <= 12) ?? 600;
    const out: number[] = [];
    for (let t = 0; t <= total + 1e-6; t += step) out.push(t);
    return out;
  };
  return (
    <div class="fruler">
      <For each={ticks()}>
        {(t) => (
          <span style={{ left: props.pct(t) }}>
            {Math.floor(t / 60)}:{String(Math.round(t % 60)).padStart(2, "0")}
          </span>
        )}
      </For>
    </div>
  );
}
