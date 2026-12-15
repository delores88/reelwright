// Manual tools for what a film's chat made (0.5.3): the Look and Mixer docks' controls for the clip
// in the player, the trim bar, the player's live preview, and the time strip's ruler and waveform.
// Manual means tweaking what the AI did: everything here previews at once and saves as a new version.
import { createEffect, createMemo, createSignal, createUniqueId, For, on, onCleanup, onMount, Show } from "solid-js";
import { mediaUrl, studio } from "../engine";
import { made } from "../state/assets";
import { menuAt } from "../shell/overlay";
import { animAt, anchor, layerPng } from "./layerDraw";
import { film } from "../state/film";
import type { LogProfile } from "../engine";
import { addLayer, anyChange, clearTrim, fin, FORMATS, levelAt, LOGS, lookChanged, lookFilter, previewRate, previewVolume, removeLayer, resetLook, resetSound, saveVersion, selLayer, setFin, setIn, setOut, soundChanged, trimmed, updateLayer, warmScale, type Format, type UiLayer } from "../state/finish";
import { BlurOverlay, EditHead, EditNote, FileInPlayer, GpuOption, GradeSvg, LookTools, SoundTools } from "./ProPost";
import { DockPin } from "./Pin";
import { inClip, liveLook, liveSound, onEdit, renderedLook, renderedTimeline, showsEdit, target, type SoundWhy } from "../state/clipfx";
import { commit, committed, previewStale, ph, view } from "../state/edit";
import * as ops from "../state/editops";
import { markHand } from "../state/pins";
import type { Timeline, TlTitle } from "../engine/timeline";
import { sessionClip } from "./player-state";
import { bindSound, finishLive, finishTarget, liveOn, stemsWhy } from "./player-sound";
import { finishKept, finishRemoved, finishTrouble, leaveFinishRemoved, putBackFinish, type FinishPart } from "../state/finishfile";
import { FirstPassFinish } from "./FirstPass";
// The playhead goes into a title added from Layers (EditLayers.addTitle).
import { seekEdit } from "../state/edit";
import { playing } from "./player-state";
import { finishFileOf } from "../engine/finishfile";
import { I } from "../ui/icons";
import { dpr, waveLines } from "./edit/media";

const mmss = (t: number) => `${Math.floor(t / 60)}:${(t % 60).toFixed(1).padStart(4, "0")}`;

/** Live preview on the player's video: the look as a filter, the sound settings played live
 *  (0.9.2, player-sound.ts: every clip's level on the Edit's preview, Finish's clip's level, fades
 *  and loudness; the video silent meanwhile), the Fix group's speed as its rate (on top of the
 *  player's own: L twice at 2x is 4x). While the player shows the Edit dock's preview, only the
 *  selected clip's look, and only on that clip. Without the live sound (media that won't play
 *  through WebAudio, or a preview made before 0.9.2), the video's volume, as in 0.9.0
 *  (state/clipfx.ts liveSound). */
export function bindPreview(el: HTMLVideoElement) {
  bindSound(el);
  el.addEventListener("loadedmetadata", () => {
    if (el.videoWidth && el.videoHeight) setFin("size", { w: el.videoWidth, h: el.videoHeight });
  });
  createEffect(() => {
    const on = !!sessionClip();
    el.style.filter = on && liveLook() ? lookFilter() : "";
    el.volume = !on ? 1 : liveOn() ? 0 : onEdit() ? liveSound().volume : previewVolume();
  });
  // The player sets its rate on play; a rate this didn't set is the player's, and the clip's
  // speed goes on top of it. The sound keeps its pitch, as it does when saved.
  el.preservesPitch = true;
  let base = el.playbackRate;
  let set = el.playbackRate;
  const apply = () => {
    const k = sessionClip() && !onEdit() ? previewRate() : 1;
    set = Math.min(16, Math.max(0.0625, base * k));
    if (Math.abs(el.playbackRate - set) > 1e-6) el.playbackRate = set;
  };
  el.addEventListener("ratechange", () => {
    if (Math.abs(el.playbackRate - set) > 1e-6) {
      base = el.playbackRate;
      apply();
    }
  });
  createEffect(apply);
}

/** The warmth matrix the look's filter points at (red up, blue down). */
export function WarmFilter() {
  return (
    <svg width="0" height="0" style={{ position: "absolute" }} aria-hidden="true">
      <filter id="rw-warm" color-interpolation-filters="sRGB">
        <feColorMatrix type="matrix" values={`${warmScale().r.toFixed(3)} 0 0 0 0  0 1 0 0 0  0 0 ${warmScale().b.toFixed(3)} 0 0  0 0 0 1 0`} />
      </filter>
      <GradeSvg />
    </svg>
  );
}

/** A slider; `path` (state/byhand.ts) shows a pin while the user's value is kept. */
function Slider(props: { label: string; value: number; min: number; max: number; step: number; show: (v: number) => string; onInput: (v: number) => void; path?: string }) {
  return (
    <label class="fsl">
      <span class="fsl-l">{props.label}</span>
      <input type="range" min={props.min} max={props.max} step={props.step} value={props.value} onInput={(e) => props.onInput(Number(e.currentTarget.value))} onDblClick={() => props.onInput(0)} />
      <span class="fsl-v">
        <Show when={props.path}>{(p) => <DockPin path={p()} />}</Show>
        {props.show(props.value)}
      </span>
    </label>
  );
}
const signed = (v: number) => `${v > 0 ? "+" : ""}${Math.round(v * 100)}`;

/** What the Look dock says about the player's picture. */
function lookNote(): string {
  if (!lookChanged()) return "The original look";
  if (!onEdit()) return "Previewing in the player";
  if (!showsEdit()) return "Saved in the edit; shown when the edit is in the player";
  const c = target().pic;
  if (c && renderedLook(c)) return previewStale() ? "Preview the edit again to see it" : "As the edit's preview shows it";
  return c && inClip(c) ? "Previewing in the player" : "Shown in the player on this clip";
}

/** Trim (In and Out at the playhead), then Save as a new version. Shared by Look and Mixer. */
export function FinishBar() {
  return (
    <div class="fbar">
      <div class="ftrim">
        <span class="faint">Trim</span>
        <span>
          In <b>{fin.edits.start !== null ? mmss(fin.edits.start) : "start"}</b>
          <DockPin path="start" /> · Out <b>{fin.edits.end !== null ? mmss(fin.edits.end) : "end"}</b>
          <DockPin path="end" />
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
      <label class="ffmt" title={FORMATS.find((f) => f.id === fin.format)?.note}>
        <span class="faint">Save as</span>
        <select value={fin.format} disabled={fin.busy} onChange={(e) => setFin("format", e.currentTarget.value as Format)} aria-label="Format of the new version">
          <For each={FORMATS}>{(f) => <option value={f.id}>{f.label}</option>}</For>
        </select>
        <DockPin path="format" />
      </label>
      <GpuOption />
      <FirstPassFinish />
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

/**
 * At the top of a Finish dock, in sight while it scrolls: what the app kept of the user's values in
 * this dock when the chat wrote the clip's settings file, and a file it can't read.
 */
function FinishFileNotes(props: { part: FinishPart }) {
  const mine = () => finishKept().filter((k) => k.part === props.part);
  return (
    <Show when={!onEdit() && (mine().length || finishTrouble() || finishRemoved())}>
      <div class="kepts" data-finish-kept={props.part}>
        <For each={mine()}>
          {(t) => (
            <div class="faint kept" role="status">
              <I n="pin" s="xs" />
              <span>{t.text}</span>
            </div>
          )}
        </For>
        <Show when={finishRemoved()}>
          <div class="faint kept" role="status" data-finish-removed={props.part}>
            <I n="file" s="xs" />
            <div class="kept-ask">
              <span title={`The chat removed this clip's settings file (${finishFileOf(sessionClip()?.path ?? "")}). Reelwright kept the look, sound, fixes, trim and layers it held.`}>
                The chat removed this clip's finish. Put it back?
              </span>
              <div class="kept-acts">
                <button type="button" class="tbn sm" data-finish-put-back title="Put this clip's look, sound, fixes, trim and layers back as they were before the chat removed them. Anything you changed since then stays." onClick={() => void putBackFinish()}>
                  Put back
                </button>
                <button type="button" class="tbn sm" data-finish-leave title="Keep the clip as it is now. Reelwright forgets the removed settings and won't ask again." onClick={leaveFinishRemoved}>
                  Leave removed
                </button>
              </div>
            </div>
          </div>
        </Show>
        <Show when={finishTrouble()}>
          {(t) => (
            <div class="faint kept" role="status" data-finish-unreadable={t().kind}>
              <I n="file" s="xs" />
              <span title={finishFileOf(sessionClip()?.path ?? "")}>
                {t().kind === "gone" ? "The chat's settings file for this clip was removed" : "The chat's settings file for this clip can't be read"}, so the values from before stay. Your next change saves them.
              </span>
            </div>
          )}
        </Show>
      </div>
    </Show>
  );
}

/** The Look dock for a film made by its chat. */
/** Why the Mixer's change to a clip in the edit isn't heard in the player yet (state/clipfx.ts liveSound). */
const SOUND_WHY: Record<Exclude<SoundWhy, null> | "voice" | "leveled" | "target", string> = {
  away: "Heard in the player while it plays this clip.",
  louder: "Turning it up past the preview's level is heard once the edit is rendered.",
  mixed: "Other sound plays with this clip here, so the change is heard once the edit is rendered.",
  loudness: "With a loudness target, the change is heard once the edit is rendered.",
  other: "Fades and the voice tools are heard once the edit is rendered.",
  unmade: "Heard once the edit is rendered.",
  voice: "The voice tools are heard once the edit is rendered; the level and fades are heard now.",
  leveled: "This clip was rendered with a loudness target, so this change is heard once the edit is rendered.",
  target: "With a loudness target, the level heard now is close, not exact (quieter inside a fade). It is exact once the edit is rendered.",
};
/** Why the Mixer's change to the selected clip in the edit isn't heard yet: with the preview's stems only the voice tools wait (0.9.2), else 0.9.0's reasons. */
const editWhy = () => {
  const w = stemsWhy();
  return w === undefined ? liveSound().why : w;
};

export function SessionLook() {
  // Another clip: back to the top, where its Exposure, Contrast, Saturation and Warmth are (0.9.0:
  // the dock kept the last clip's place, scrolled past them).
  let box: HTMLDivElement | undefined;
  createEffect(on(() => [sessionClip()?.path, target().pic?.id] as const, () => box && (box.scrollTop = 0), { defer: true }));
  return (
    <div class="fdock" data-session-look ref={box}>
      <Show when={sessionClip() || onEdit()} fallback={<div class="faint fempty">Play one of the film's clips to adjust its look.</div>}>
        <FileInPlayer panel="look" />
        <Show when={onEdit()}>
          <EditHead part="pic" />
        </Show>
        <FinishFileNotes part="pic" />
        <fieldset class="pp-fs" disabled={onEdit() && !!target().picWhy}>
          <label class="flog" title="Some cameras record a flat, grey-looking picture (called log) that keeps more detail. It looks right once it's converted to normal color. Reelwright recognises Sony S-Log3 from the camera's own file beside the clip; pick it here if that file wasn't copied. The player already shows recognised clips in normal color; the conversion is applied when you save.">
            <span>Flat (log) footage</span>
            <select value={fin.edits.log ?? ""} onChange={(e) => setFin("edits", "log", (e.currentTarget.value || null) as LogProfile | null)} aria-label="Flat (log) footage">
              <For each={LOGS}>{(l) => <option value={l.id ?? ""}>{l.label}</option>}</For>
            </select>
            <DockPin path="log" />
          </label>
          <Slider label="Exposure" path="exposure" value={fin.edits.exposure} min={-1} max={1} step={0.01} show={(v) => `${v > 0 ? "+" : ""}${v.toFixed(2)} EV`} onInput={(v) => setFin("edits", "exposure", v)} />
          <Slider label="Contrast" path="contrast" value={fin.edits.contrast} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setFin("edits", "contrast", v)} />
          <Slider label="Saturation" path="saturation" value={fin.edits.saturation} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setFin("edits", "saturation", v)} />
          <Slider label="Warmth" path="warmth" value={fin.edits.warmth} min={-1} max={1} step={0.01} show={signed} onInput={(v) => setFin("edits", "warmth", v)} />
          <div class="frow">
            <span class="faint">{lookNote()}</span>
            <span class="grow" />
            <button type="button" class="tbn sm" disabled={!lookChanged()} onClick={resetLook}>
              Reset look
            </button>
          </div>
          <LookTools />
        </fieldset>
        <Show when={!onEdit()} fallback={<EditNote />}>
          <FinishBar />
        </Show>
      </Show>
    </div>
  );
}

/** The Mixer dock for a film made by its chat: one channel strip, like OBS's, for the clip's sound. */
export function SessionMixer() {
  const level = () => levelAt(film.playhead);
  return (
    <div class="fdock" data-session-mixer>
      <Show when={sessionClip() || onEdit()} fallback={<div class="faint fempty">Play one of the film's clips to adjust its sound.</div>}>
        <FileInPlayer panel="mixer" />
        <Show when={onEdit()}>
          <EditHead part="snd" />
        </Show>
        <FinishFileNotes part="snd" />
        <fieldset class="pp-fs" disabled={onEdit() && !!target().sndWhy}>
          <div class="fch">
            <div class="fch-h">
              <b class="ell">{onEdit() ? "Clip sound" : "Film audio"}</b>
              <span class="faint">{fin.edits.mute ? "Muted" : `${fin.edits.gain_db > 0 ? "+" : ""}${fin.edits.gain_db.toFixed(1)} dB`}</span>
              <DockPin path="gain_db" />
              <span class="grow" />
              <DockPin path="item.muted" />
              <button type="button" class="tgb" classList={{ off: fin.edits.mute }} title={fin.edits.mute ? "Unmute" : "Mute"} onClick={() => setFin("edits", "mute", !fin.edits.mute)}>
                <I n={fin.edits.mute ? "mute" : "vol"} s="s" />
              </button>
            </div>
            <div class="fmeter" title="Level at the playhead (dBFS)">
              <For each={Array.from({ length: 30 }, (_, i) => i)}>
                {(i) => <i classList={{ lit: level() > (i / 30) * 100, hot: i >= 24, top: i >= 28 }} />}
              </For>
            </div>
            <div class="fscale">
              <For each={[-60, -48, -36, -24, -12, -6, 0]}>{(db) => <span style={{ left: `${((db + 60) / 60) * 100}%` }}>{db}</span>}</For>
            </div>
            <input class="ffader" type="range" min={-30} max={12} step={0.5} value={fin.edits.gain_db} onInput={(e) => setFin("edits", "gain_db", Number(e.currentTarget.value))} onDblClick={() => setFin("edits", "gain_db", 0)} aria-label="Volume" />
            <Show when={onEdit() ? editWhy() : finishTarget() || (fin.edits.gain_db > 0 && !finishLive())}>
              <div class="faint fask" data-sound-why={onEdit() ? (editWhy() ?? "") : finishTarget() ? "target" : "boost"}>
                {onEdit() ? SOUND_WHY[editWhy() ?? "other"] : finishTarget() ? "With a loudness target, the level heard now is close, not exact (quieter inside a fade). It is exact once it's saved." : "A boost above 0 dB is heard once it's saved."}
              </div>
            </Show>
          </div>
          <div class="fgrid">
            <label>
              Fade in
              <input type="number" min={0} max={10} step={0.25} value={fin.edits.fade_in} onInput={(e) => setFin("edits", "fade_in", Math.max(0, Number(e.currentTarget.value) || 0))} />s
              <DockPin path="fade_in" />
            </label>
            <label>
              Fade out
              <input type="number" min={0} max={10} step={0.25} value={fin.edits.fade_out} onInput={(e) => setFin("edits", "fade_out", Math.max(0, Number(e.currentTarget.value) || 0))} />s
              <DockPin path="fade_out" />
            </label>
            <label class="wide">
              Loudness
              <select value={fin.edits.loudness === null ? "" : String(fin.edits.loudness)} onChange={(e) => setFin("edits", "loudness", e.currentTarget.value ? Number(e.currentTarget.value) : null)}>
                <option value="">Keep as made</option>
                <option value="-14">-14 LUFS (YouTube, Shorts)</option>
                <option value="-16">-16 LUFS (LinkedIn, podcasts)</option>
                <option value="-23">-23 LUFS (broadcast)</option>
              </select>
              <DockPin path="loudness" />
            </label>
          </div>
          <div class="frow">
            <span class="grow" />
            <button type="button" class="tbn sm" disabled={!soundChanged()} onClick={resetSound}>
              Reset sound
            </button>
          </div>
        </fieldset>
        <SoundTools />
        <Show when={!onEdit()} fallback={<EditNote />}>
          <FinishBar />
        </Show>
      </Show>
    </div>
  );
}

/**
 * The time strip's waveform for a clip: thin vertical lines like the Edit dock's, one device pixel
 * wide with a device pixel between them, mirrored about the strip's middle, full scale 45% of the
 * strip above and below, on the dB scale; lit in the accent colour up to the playhead, with In/Out
 * shading. 0.8.2 drew an outline with linear height, so normal sound looked flat; 0.8.1 drew 160
 * thick bars.
 */
export function ClipStrip(props: { pct: (t: number) => string }) {
  let box: SVGSVGElement | undefined;
  const [width, setWidth] = createSignal(0);
  onMount(() => {
    if (!box) return;
    const seen = new ResizeObserver(() => setWidth(box?.getBoundingClientRect().width ?? 0));
    seen.observe(box);
    onCleanup(() => seen.disconnect());
  });
  const shape = createMemo(() => {
    const l = fin.levels;
    if (!l.length || !width()) return null;
    const k = dpr();
    const n = Math.max(1, Math.floor((width() * k) / 2));
    // A unit across is a device pixel: the svg is width() * k units wide.
    return { d: waveLines(l, 0, l.length * 0.05, n, 0, n, 0, 50, 45), n, w: width() * k, k };
  });
  const played = () => (film.total ? Math.max(0, Math.min(1, film.playhead / film.total)) : 0);
  const lit = createUniqueId();
  return (
    <>
      <svg ref={box} class="fwave" viewBox={`0 0 ${shape()?.w ?? 1} 100`} preserveAspectRatio="none" aria-hidden="true">
        <Show when={shape()}>
          {(s) => (
            <>
              <clipPath id={lit}>
                <rect x="0" y="0" width={Math.round(played() * s().n) * 2} height="100" />
              </clipPath>
              <path d={s().d} vector-effect="non-scaling-stroke" style={{ "stroke-width": `${1 / s().k}px` }} />
              <path class="on" d={s().d} clip-path={`url(#${lit})`} vector-effect="non-scaling-stroke" style={{ "stroke-width": `${1 / s().k}px` }} />
            </>
          )}
        </Show>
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

/* ------------------------------------------------------------ Layers (0.5.3) */

const KIND: Record<UiLayer["kind"], { name: string; icon: string }> = {
  lower: { name: "Name title", icon: "text" },
  title: { name: "Title", icon: "text" },
  text: { name: "Text", icon: "text" },
  logo: { name: "Logo or watermark", icon: "image" },
};
const filmImages = () => (film.path ? (made[film.path] ?? []) : []).filter((a) => a.kind === "image" || /\.(png|jpe?g|webp)$/i.test(a.path));
const t1 = (t: number) => `${Math.floor(t / 60)}:${(t % 60).toFixed(1).padStart(4, "0")}`;

/** The live picture of a text layer, cached per its look and the preview size. */
const pngCache = new Map<string, string>();
function previewPng(l: UiLayer): string {
  const key = JSON.stringify([l.kind, l.text, l.sub, l.pos, l.size, fin.size.w, fin.size.h]);
  let url = pngCache.get(key);
  if (!url) {
    const scale = Math.min(1, 1280 / Math.max(1, fin.size.w));
    url = layerPng(l, fin.size.w * scale, fin.size.h * scale);
    if (pngCache.size > 60) pngCache.clear();
    pngCache.set(key, url);
  }
  return url;
}

/** Layers drawn live over the player, exactly as Save renders them. */
export function LayerPreview() {
  const logos = new Map<string, string>();
  const [, bump] = createSignal(0);
  const logoUrl = (file: string) => {
    if (!film.path) return "";
    if (!logos.has(file)) {
      logos.set(file, "");
      void studio.harnessMedia(film.path, file).then((m) => {
        logos.set(file, mediaUrl(m));
        bump((n) => n + 1);
      });
    }
    return logos.get(file) ?? "";
  };
  return (
    <>
    <BlurOverlay />
    <EditTitlesLive />
    <Show when={sessionClip() && !onEdit() && fin.layers.length}>
      <div class="lyrs" aria-hidden="true">
        <div class="lyrs-box" style={{ "aspect-ratio": `${fin.size.w} / ${fin.size.h}`, "--ar": String(fin.size.w / Math.max(1, fin.size.h)) }}>
          <For each={fin.layers}>
            {(l) => {
              const at = () => animAt(l, film.playhead);
              const style = () => ({ opacity: l.hidden ? 0 : at().a * (l.kind === "logo" ? l.opacity : 1), transform: `translateY(${(at().rise * 100).toFixed(2)}%)` });
              return (
                <Show when={l.kind !== "logo"} fallback={<LogoImg l={l} url={l.file ? logoUrl(l.file) : ""} style={style()} />}>
                  <img class="lyr" src={previewPng(l)} style={style()} classList={{ sel: fin.sel === l.id }} alt="" />
                </Show>
              );
            }}
          </For>
        </div>
      </div>
    </Show>
    </>
  );
}

function LogoImg(props: { l: UiLayer; url: string; style: Record<string, string | number> }) {
  const [ratio, setRatio] = createSignal(1);
  const geo = () => {
    const { w: W, h: H } = fin.size;
    const w = W * 0.14 * props.l.size;
    const h = w * ratio();
    const { x, y } = anchor(props.l.pos, W, H, w, h);
    return { left: `${(x / W) * 100}%`, top: `${(y / H) * 100}%`, width: `${(w / W) * 100}%` };
  };
  return (
    <Show when={props.url}>
      <img class="lyr logo" src={props.url} alt="" onLoad={(e) => setRatio(e.currentTarget.naturalHeight / Math.max(1, e.currentTarget.naturalWidth))} style={{ ...geo(), ...props.style }} />
    </Show>
  );
}

/** Each layer's time on the clip, as a bar under the waveform. Click one to edit it. */
export function Lanes(props: { pct: (t: number) => string }) {
  return (
    <Show when={fin.layers.length && film.total}>
      <div class="lanes" style={{ height: `${fin.layers.length * 8 + 4}px` }}>
        <For each={fin.layers}>
          {(l, i) => (
            <button
              type="button"
              class="lane"
              classList={{ sel: fin.sel === l.id, off: l.hidden }}
              data-kind={l.kind}
              style={{ left: props.pct(l.start), width: `calc(${props.pct(l.end)} - ${props.pct(l.start)})`, top: `${i() * 8 + 2}px` }}
              title={`${KIND[l.kind].name}: ${l.kind === "logo" ? (l.file ?? "") : l.text} · ${t1(l.start)}–${t1(l.end)}`}
              onClick={() => setFin("sel", l.id)}
            />
          )}
        </For>
      </div>
    </Show>
  );
}

const POS: UiLayer["pos"][] = ["tl", "tc", "tr", "ml", "mc", "mr", "bl", "bc", "br"];

/* ------------------------------------------------------------ the edit's titles (0.9.2) */

const titleLayer = (t: TlTitle): UiLayer => ({ id: t.id, kind: t.style, text: t.text, sub: t.sub, file: null, pos: t.pos as UiLayer["pos"], size: 1, start: t.at, end: t.at + t.duration, anim: t.anim, opacity: 1, hidden: false });
const titlesOf = (tl: Timeline | null): TlTitle[] => (tl ? tl.tracks.filter((tr) => tr.kind === "video" && !tr.muted).flatMap((tr) => tr.items.filter((i): i is TlTitle => i.kind === "title")) : []);

/**
 * The edit's titles drawn live over its preview in the player, where the preview render doesn't have
 * them as they are now (a title added or changed since): the change shows at once, as the render will.
 */
function EditTitlesLive() {
  const shown = () => {
    if (!showsEdit()) return [];
    const r = renderedTimeline();
    const before = new Map(titlesOf(r).map((t) => [t.id, JSON.stringify(t)]));
    return titlesOf(view.tl).filter((t) => before.get(t.id) !== JSON.stringify(t));
  };
  return (
    <Show when={shown().length}>
      <div class="lyrs" aria-hidden="true" data-edit-titles-live>
        <div class="lyrs-box" style={{ "aspect-ratio": `${fin.size.w} / ${fin.size.h}`, "--ar": String(fin.size.w / Math.max(1, fin.size.h)) }}>
          <For each={shown()}>
            {(t) => {
              const l = () => titleLayer(t);
              const at = () => animAt(l(), film.playhead);
              return <img class="lyr" src={previewPng(l())} style={{ opacity: at().a, transform: `translateY(${(at().rise * 100).toFixed(2)}%)` }} alt="" />;
            }}
          </For>
        </div>
      </div>
    </Show>
  );
}

/** The Layers dock on a clip in the edit (0.9.2): the titles over it, as items on the Edit timeline that the export renders. */
function EditLayers() {
  const clip = () => target().pic;
  const over = () => {
    const c = clip();
    if (!c) return [];
    const end = ops.endOf(c);
    return titlesOf(view.tl).filter((t) => t.at < end - 1e-6 && t.at + t.duration > c.at + 1e-6);
  };
  const addTitle = (style: TlTitle["style"]) => {
    const base = committed();
    const c = clip();
    if (!base || !c || target().picWhy) return;
    const inside = ph() >= c.at && ph() < ops.endOf(c) - 0.2 ? ph() : c.at;
    const r = ops.addTitle(base, inside, undefined, Math.max(0.5, ops.endOf(c) - inside));
    const words = style === "lower" ? { text: "Name", sub: "Role", pos: "bl", anim: "slide" } : style === "text" ? { text: "Your text", pos: "bc" } : {};
    const next = ops.setItem(r.tl, r.id, { style, ...words });
    commit(next);
    // A title fades in from nothing at its first frame, which is where the playhead is: the new title
    // was drawn over the player and couldn't be seen. Unless the film is playing, the playhead goes
    // half a second into it (its middle, when it is shorter than a second), still inside the clip.
    const made = ops.find(next, r.id)?.item;
    if (made && made.kind === "title" && !playing()) seekEdit(Math.min(made.at + Math.min(0.5, made.duration / 2), Math.max(made.at, ops.endOf(c) - 1 / (view.tl?.fps ?? 30))));
  };
  const set = (id: string, patch: Record<string, unknown>) => {
    const base = committed();
    const was = base && (ops.find(base, id)?.item as unknown as Record<string, unknown> | undefined);
    if (!base || !was) return;
    const paths = Object.keys(patch).filter((k) => JSON.stringify(was[k]) !== JSON.stringify(patch[k])).map((k) => `item.${k}`);
    const next = ops.setItem(base, id, patch);
    if (next !== base) commit(markHand(next, id, paths));
  };
  const add = (e: MouseEvent) =>
    menuAt(
      e.currentTarget as Element,
      () => [
        { label: "Name title", detail: "A name and role, like an interview's lower third", icon: "text", run: () => addTitle("lower") },
        { label: "Title", detail: "A big line across the picture", icon: "text", run: () => addTitle("title") },
        { label: "Text", detail: "A caption or note anywhere", icon: "text", run: () => addTitle("text") },
      ],
      { width: 300 },
    );
  return (
    <>
      <EditHead part="pic" />
      <fieldset class="pp-fs" disabled={!!target().picWhy}>
        <div class="frow">
          <span class="faint">{over().length ? `${over().length} title${over().length === 1 ? "" : "s"} over this clip, on the Edit timeline` : "Nothing over this clip yet"}</span>
          <span class="grow" />
          <button type="button" class="tbn sm" onClick={add} data-edit-layer-add>
            <I n="plus" s="xs" />
            Add
          </button>
        </div>
        <div class="lyl">
          <For each={over()}>
            {(t) => (
              <div class="lyl-row" data-edit-layer={t.id}>
                <I n="text" s="xs" />
                <input class="ell" value={t.text} aria-label="Title text" onChange={(e) => set(t.id, { text: e.currentTarget.value })} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />
                <span class="faint lyl-t">
                  {t1(t.at)}–{t1(t.at + t.duration)}
                </span>
                <button type="button" class="tgb" title="Remove" onClick={() => commit(ops.remove(committed()!, [t.id]))}>
                  <I n="trash" s="xs" />
                </button>
              </div>
            )}
          </For>
        </div>
      </fieldset>
      <EditNote />
    </>
  );
}

/** The Layers dock for a film made by its chat: titles, name titles, text and logos over the clip. */
export function SessionLayers() {
  const add = (e: MouseEvent) =>
    menuAt(
      e.currentTarget as Element,
      () => [
        { label: "Name title", detail: "A name and role, like an interview's lower third", icon: "text", run: () => addLayer("lower") },
        { label: "Title", detail: "A big line across the picture", icon: "text", run: () => addLayer("title") },
        { label: "Text", detail: "A caption or note anywhere", icon: "text", run: () => addLayer("text") },
        {
          label: "Logo or watermark",
          detail: filmImages().length ? "An image from this film, in a corner" : "Add an image to the film first (drop it on the chat)",
          icon: "image",
          disabled: !filmImages().length,
          run: () => addLayer("logo", filmImages()[0]?.path ?? null),
        },
      ],
      { width: 300 },
    );
  return (
    <div class="fdock" data-session-layers>
      <FileInPlayer panel="contents" />
      <Show
        when={sessionClip() && !onEdit()}
        fallback={<Show when={onEdit()} fallback={<div class="faint fempty">Play one of the film's clips to add titles, text or a logo over it.</div>}><EditLayers /></Show>}
      >
        <FinishFileNotes part="layers" />
        <div class="frow">
          <span class="faint">{fin.layers.length ? `${fin.layers.length} layer${fin.layers.length === 1 ? "" : "s"} over the clip` : "Nothing over the clip yet"}</span>
          <DockPin path="layers" />
          <span class="grow" />
          <button type="button" class="tbn sm" onClick={add}>
            <I n="plus" s="xs" />
            Add
          </button>
        </div>
        <div class="lyl">
          <For each={[...fin.layers].reverse()}>
            {(l) => (
              <div class="lyl-row" classList={{ sel: fin.sel === l.id, off: l.hidden }} onClick={() => setFin("sel", l.id)}>
                <I n={KIND[l.kind].icon} s="xs" />
                <span class="ell">{l.kind === "logo" ? (l.file?.split("/").pop() ?? "Logo") : l.text || KIND[l.kind].name}</span>
                <span class="faint lyl-t">
                  {t1(l.start)}–{t1(l.end)}
                </span>
                <button type="button" class="tgb" title={l.hidden ? "Show" : "Hide"} onClick={(e) => (e.stopPropagation(), updateLayer(l.id, { hidden: !l.hidden }))}>
                  <I n={l.hidden ? "eyeoff" : "eye"} s="xs" />
                </button>
                <button type="button" class="tgb" title="Remove" onClick={(e) => (e.stopPropagation(), removeLayer(l.id))}>
                  <I n="trash" s="xs" />
                </button>
              </div>
            )}
          </For>
        </div>
        <Show when={selLayer()} keyed>
          {(l) => (
            <div class="lyed">
              <Show when={l.kind === "logo"}>
                <label class="lyf">
                  <span>Image</span>
                  <select value={l.file ?? ""} onChange={(e) => updateLayer(l.id, { file: e.currentTarget.value })}>
                    <For each={filmImages()}>{(a) => <option value={a.path}>{a.path}</option>}</For>
                  </select>
                </label>
              </Show>
              <Show when={l.kind !== "logo"}>
                <label class="lyf">
                  <span>{l.kind === "lower" ? "Name" : l.kind === "title" ? "Title" : "Text"}</span>
                  <input value={l.text} onInput={(e) => updateLayer(l.id, { text: e.currentTarget.value })} />
                </label>
                <Show when={l.kind !== "text"}>
                  <label class="lyf">
                    <span>{l.kind === "lower" ? "Role" : "Under it"}</span>
                    <input value={l.sub} placeholder="Optional" onInput={(e) => updateLayer(l.id, { sub: e.currentTarget.value })} />
                  </label>
                </Show>
              </Show>
              <div class="lyf">
                <span>Place</span>
                <div class="lypos">
                  <For each={POS}>{(p) => <button type="button" classList={{ on: l.pos === p }} title={p} onClick={() => updateLayer(l.id, { pos: p })} />}</For>
                </div>
              </div>
              <Slider label="Size" value={l.size} min={0.5} max={2} step={0.05} show={(v) => `${Math.round(v * 100)}%`} onInput={(v) => updateLayer(l.id, { size: v || 1 })} />
              <Show when={l.kind === "logo"}>
                <Slider label="Opacity" value={l.opacity} min={0.1} max={1} step={0.05} show={(v) => `${Math.round(v * 100)}%`} onInput={(v) => updateLayer(l.id, { opacity: v || 1 })} />
              </Show>
              <label class="lyf">
                <span>Moves</span>
                <select value={l.anim} onChange={(e) => updateLayer(l.id, { anim: e.currentTarget.value as UiLayer["anim"] })}>
                  <option value="slide">Slides up and fades in, then out</option>
                  <option value="fade">Fades in, then out</option>
                  <option value="none">Just appears</option>
                </select>
              </label>
              <div class="lyf lytime">
                <span>Shows</span>
                <b>{t1(l.start)}</b>
                <button type="button" class="tbn sm" title="Start at the playhead" onClick={() => updateLayer(l.id, { start: Math.min(film.playhead, l.end - 0.2) })}>
                  From here
                </button>
                <b>{t1(l.end)}</b>
                <button type="button" class="tbn sm" title="End at the playhead" onClick={() => updateLayer(l.id, { end: Math.max(film.playhead, l.start + 0.2) })}>
                  To here
                </button>
                <button type="button" class="tbn sm pl" title="Show it for the whole clip" onClick={() => updateLayer(l.id, { start: 0, end: film.total })}>
                  Whole clip
                </button>
              </div>
            </div>
          )}
        </Show>
        <FinishBar />
      </Show>
    </div>
  );
}
