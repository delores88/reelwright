// The player's sound past its media's level (0.9.0). A <video>'s volume stops at full, so a clip
// turned up (the Mixer's boost in Finish, or a clip in the edit turned up past the preview) is
// played through WebAudio: the video's own sound, then a gain. The page may only take the sound of
// media it asked for with CORS and that named it back (rwmedia names the app's own page;
// player-state.ts); WebAudio would play any other silent, so there a boost is heard once it's saved
// or rendered, as before. The video goes through WebAudio from its first boost on (it can't be
// taken back out); its own volume still applies, and the gain is 1 unless it plays a boost.
import { createSignal } from "solid-js";

/** The most a boost goes to: +24 dB, the Mixer's +12 dB on a clip's +12 dB. */
const MOST = 16;

let ctx: AudioContext | null = null;
let src: MediaElementAudioSourceNode | null = null;
let gain: GainNode | null = null;
let routed: HTMLMediaElement | null = null;
const [open, setOpen] = createSignal(false);

/** Whether the player can play its sound past its media's level now. */
export const canBoost = open;

/** Follows the player's video: whether the media it has now may be played through WebAudio. */
export function watchSound(el: HTMLMediaElement) {
  const check = () => setOpen(typeof AudioContext !== "undefined" && el.getAttribute("crossorigin") !== null && el.readyState >= 1 && !el.error);
  el.addEventListener("loadedmetadata", check);
  el.addEventListener("error", check);
  // A context made before the user pressed anything waits for a gesture: Play is one.
  el.addEventListener("play", () => void ctx?.resume());
  check();
}

/** The player's level: 1 its media's own, 0 silent; past 1 only where canBoost(). */
export function setLevel(el: HTMLMediaElement, k: number) {
  const up = k > 1 + 1e-6 && open();
  if (up && routed !== el) route(el);
  el.volume = Math.max(0, Math.min(1, k));
  if (gain && ctx && routed === el) gain.gain.setTargetAtTime(up ? Math.min(MOST, k) : 1, ctx.currentTime, 0.01);
}

function route(el: HTMLMediaElement) {
  try {
    ctx ??= new AudioContext();
    if (!gain) {
      gain = ctx.createGain();
      gain.connect(ctx.destination);
    }
    src?.disconnect();
    src = ctx.createMediaElementSource(el);
    src.connect(gain);
    routed = el;
    void ctx.resume();
  } catch {
    // WebAudio refused this video: a boost is heard once it's saved or rendered.
    setOpen(false);
  }
}
