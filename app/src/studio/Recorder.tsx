// The Recorder's finished clip (a card with its waveform, play, trim handles,
// label, the user's few words and where it goes next) and the Tools >
// Recorder dock. Capture, trim, labels and routes are rw-record's
// (rw_studio::recorder); this file only draws them.
import { createSignal, Show } from "solid-js";
import { film, mmss } from "../state/film";
import { sizeText } from "../state/chat";
import { mediaUrl } from "../engine";
import { menuAt } from "../shell/overlay";
import { clipBars, levelBars } from "../ui/art";
import { I, IB } from "../ui/icons";
import { CaptureRecorder } from "./CaptureRecorder";
import { busy, cap, setCap } from "./capture-state";
import { cancelRecording, describeClip, discardClip, extendLimit, labelClip, LABELS, recorder, routeClip, setRecorder, startRecording, stopRecording, trimClip } from "./recorder-state";

/** One player for clips; muted in the browser preview (the checks run Chrome with --mute-audio). */
const player = typeof Audio !== "undefined" ? new Audio() : null;

export function ClipCard(props: { onSend?: () => void }) {
  const clip = () => recorder.clip!;
  const label = () => LABELS.find((l) => l.id === clip().label)!;
  const [drag, setDrag] = createSignal<{ side: "l" | "r"; ms: number } | null>(null);
  const total = () => clip().seconds * 1000;
  const start = () => (drag()?.side === "l" ? drag()!.ms : clip().trim_start_ms);
  const end = () => (drag()?.side === "r" ? drag()!.ms : clip().trim_end_ms);
  const pct = (ms: number) => `${Math.max(0, Math.min(100, (ms / total()) * 100)).toFixed(2)}%`;
  let wave: HTMLDivElement | undefined;
  const grab = (side: "l" | "r") => (e: PointerEvent) => {
    e.preventDefault();
    const box = wave!.getBoundingClientRect();
    const at = (x: number) => Math.round(Math.max(0, Math.min(1, (x - box.left) / box.width)) * total());
    const move = (ev: PointerEvent) => {
      const ms = at(ev.clientX);
      // Keep at least a tenth of a second between the handles.
      setDrag({ side, ms: side === "l" ? Math.min(ms, clip().trim_end_ms - 100) : Math.max(ms, clip().trim_start_ms + 100) });
    };
    const up = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      const d = drag();
      setDrag(null);
      if (d) trimClip(d.side === "l" ? d.ms : clip().trim_start_ms, d.side === "r" ? d.ms : clip().trim_end_ms);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };
  const labelMenu = (el: Element) =>
    menuAt(
      el,
      () => [
        { head: "Label this clip" },
        ...LABELS.map((l) => ({
          label: l.name,
          badge: l.id === clip().suggested ? "suggested" : undefined,
          detail: l.detail(clip().word ?? "", mmss((clip().position_ms ?? film.playhead * 1000) / 1000)),
          icon: l.icon,
          checked: clip().label === l.id,
          run: () => labelClip(l.id),
        })),
      ],
      { width: 306, class: "lpop2" },
    );
  const next = () =>
    ({
      pronunciation: { to: "pronunciation" as const, text: "Find the spelling", icon: "voice" },
      note: { to: "note" as const, text: "Pin as a note", icon: "noteadd" },
      sound: { to: "sound_clip" as const, text: "Keep for the sound step", icon: "sound" },
      audio: null,
    })[clip().label];
  const play = () => {
    if (!player) return;
    player.src = mediaUrl({ path: clip().path, bytes: clip().bytes, modified_ms: clip().created_ms + clip().trim_start_ms + clip().trim_end_ms });
    void player.play().catch(() => {});
  };
  return (
    <div class="clipc" data-clip={clip().id} data-label={clip().label}>
      <div class="top">
        <span class="ic">
          <I n="mic2" s="s" />
        </span>
        <span>
          <b>Recording {clip().n}</b>
          <small>
            {mmss(clip().kept_seconds)}
            {clip().kept_seconds < clip().seconds - 0.05 ? ` of ${mmss(clip().seconds)}` : ""} · 48 kHz mono WAV · {sizeText(clip().bytes)}
          </small>
        </span>
        <span class="grow" />
        <IB n="x" title="Close this card (the clip stays in the film's recordings)" onClick={discardClip} />
      </div>
      <Show when={clip().stalled}>
        {(s) => (
          <div class="callout" data-stalled>
            <I n="alert" s="s" />
            <span>
              The microphone stopped sending sound at {mmss(s().recorded_ms / 1000)}, before the {mmss(s().limit_seconds)} limit. The{" "}
              {(s().recorded_ms / 1000).toFixed(1)} seconds that arrived are kept.
            </span>
          </div>
        )}
      </Show>
      <div class="tr">
        <button type="button" class="pl" title="Play the kept part" aria-label="Play the clip" onClick={play}>
          <I n="play" s="xs" />
        </button>
        <div class="tw" ref={wave}>
          <div class="wv" innerHTML={clipBars(clip().waveform)} />
          <span class="sel" style={{ left: pct(start()), right: `calc(100% - ${pct(end())})` }} />
          <span class="hd l" style={{ left: pct(start()) }} title="Drag to trim the start" onPointerDown={grab("l")} />
          <span class="hd r" style={{ left: `calc(${pct(end())} - 6px)`, right: "auto" }} title="Drag to trim the end" onPointerDown={grab("r")} />
        </div>
        <span class="num muted tsm">{drag() ? `${mmss(start() / 1000)}–${mmss(end() / 1000)}` : mmss(clip().kept_seconds)}</span>
      </div>
      <Show when={clip().askWord}>
        <form
          class="wordq"
          onSubmit={(e) => {
            e.preventDefault();
            const w = (e.currentTarget.elements.namedItem("word") as HTMLInputElement).value;
            if (w.trim()) labelClip("pronunciation", w);
          }}
        >
          <label>
            Which word does this clip say?
            <input name="word" autocomplete="off" spellcheck={false} placeholder="One word or name, like Worcestershire" autofocus />
          </label>
          <button type="submit" class="pbn">
            Use this word
          </button>
          <button type="button" class="tbn pl" onClick={() => setRecorder("clip", "askWord", false)}>
            Cancel
          </button>
        </form>
      </Show>
      <div class="acts2">
        <button type="button" class="lblb" onClick={(e) => labelMenu(e.currentTarget)}>
          <I n={label().icon} s="s" />
          {label().name}
          <Show when={clip().label === "pronunciation" && clip().word}>
            <em>{clip().word}</em>
          </Show>
          <Show when={clip().label === "note" && clip().position_ms != null}>
            <em>{mmss(clip().position_ms! / 1000)}</em>
          </Show>
          <I n="cd" s="xs" />
        </button>
        <span class="grow" />
        <Show when={next()}>
          {(n) => (
            <button type="button" class="tbn" data-route={n().to} onClick={() => void routeClip(n().to)}>
              <I n={n().icon} s="s" />
              {n().text}
            </button>
          )}
        </Show>
        <Show when={props.onSend}>
          <button type="button" class="tbn" data-route="chat" onClick={() => void routeClip("chat")}>
            <I n="plus" s="s" />
            Attach to message
          </button>
        </Show>
        <button
          type="button"
          class="tbn"
          onClick={() => {
            discardClip();
            void startRecording(recorder.from);
          }}
        >
          <I n="mic" s="s" />
          Record again
        </button>
      </div>
      <Show when={clip().routed}>
        <div class="faint routed" role="status">
          {clip().routed}
        </div>
      </Show>
      <input
        class="cwords"
        placeholder="A few words about it (optional), like: a cash register, short and bright"
        value={clip().description}
        onChange={(e) => describeClip(e.currentTarget.value)}
      />
    </div>
  );
}

/** Tools > Recorder: the same recorder, as a small dock, and the camera and screen recorder (0.9.0). */
export function RecorderPanel() {
  const recording = () => recorder.state !== "idle";
  return (
    <div class="recpanel">
      <div class="seg recmode" role="tablist" aria-label="Recorder">
        <button type="button" role="tab" aria-selected={cap.mode === "snippet"} class={cap.mode === "snippet" ? "on" : ""} title="Record a short piece of your voice with the microphone" disabled={busy()} onClick={() => setCap("mode", "snippet")}>
          Mic snippet
        </button>
        <button type="button" role="tab" aria-selected={cap.mode === "video"} class={cap.mode === "video" ? "on" : ""} title="Record your camera, your screen, or both at once" disabled={recording()} onClick={() => setCap("mode", "video")}>
          Camera and screen
        </button>
      </div>
      <Show
        when={cap.mode === "snippet" && recording()}
        fallback={
          <Show
            when={cap.mode === "snippet" && recorder.clip}
            fallback={
              cap.mode === "video" ? <CaptureRecorder /> : <div class="recidle">
                <button type="button" class="ringw big" title="Record (Ctrl+Shift+R)" disabled={!film.path} onClick={() => void startRecording("dock")}>
                  <span class="core">
                    <I n="rec" />
                  </span>
                </button>
                <div>
                  <b>Record a snippet</b>
                  <small>{film.path ? "A pronunciation, a sound you need, or a note. Ctrl+Shift+R, or hold it." : "Open a film first: clips are kept in its recordings folder."}</small>
                  <Show when={recorder.error}>{(e) => <small class="warnt">{e().title}. {e().detail}</small>}</Show>
                  <small class="faint">{recorder.device}</small>
                </div>
              </div>
            }
          >
            <ClipCard />
          </Show>
        }
      >
        <div class="recb">
          <div class="ringw">
            <span class="core">
              <I n="mic2" />
            </span>
          </div>
          <div class="wvl" innerHTML={levelBars(recorder.levels, 40, 240)} />
          <div class="tim">
            {mmss(recorder.elapsed)}
            <small> / {mmss(recorder.limit)}</small>
          </div>
        </div>
        <div class="recdev">
          {recorder.device} ·{" "}
          <button type="button" class="lnk" title="Thirty seconds more" onClick={extendLimit}>
            stops at {mmss(recorder.limit)}
          </button>
        </div>
        <div class="recmeta">
          <span class="grow" />
          <button type="button" class="tbn pl" onClick={cancelRecording}>
            Cancel
          </button>
          <button type="button" class="pbn stopb" onClick={() => void stopRecording()} disabled={recorder.state === "stopping"}>
            <I n="stopi" s="s" />
            {recorder.state === "stopping" ? "Saving…" : "Stop"}
          </button>
        </div>
      </Show>
    </div>
  );
}
