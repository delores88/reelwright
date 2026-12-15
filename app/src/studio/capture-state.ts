// Recording from a camera and the screen (0.9.0), like a small OBS: pick a camera and a
// microphone (remembered), see the camera live before and while recording, Record, Stop or
// Cancel with the time running. The window records with MediaRecorder and sends each second's
// piece to the engine, which makes a constant-rate H.264/AAC MP4 as the pieces arrive
// (rw_studio::capture). On Stop the take is kept in the film's assets/recordings and placed on
// the edit at the playhead, on a new video and audio track pair. A screen take with the camera
// gives two files that start together; the camera sits in a corner over the screen in its own
// box (x, y, w, h), which the user or the chat can move later.
//
// Every setting is in the film's edit/recorder.json for the chat (docs/SETTINGS.md, Recorder):
// a value the user picks here is pinned (set_by_hand), and the chat can ask for a take with
// "record": "start" / "stop" / "cancel". Windows' privacy switches are only ever read.
import { createEffect, createRoot, on } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { asError, type BridgeError } from "../bridge";
import { inTauri, isPreview } from "../engine";
import { capture as api, type Begin, type Corner, type Look, type Privacy, type Saved, type Settings, type Sound } from "../engine/capture";
import { film } from "../state/film";
import { ed, load as loadEdit, ph, say } from "../state/edit";
import { loadAssets } from "../state/assets";
import { tell } from "../shell/actions";
import { isOpen, setDock } from "../state/ui";
import { reloadClip } from "./recorder-state";

/** The Recorder's controls, each a key of edit/recorder.json (checked by rw-studio's capture::control tests). */
export const CONTROLS = ["source", "camera", "microphone", "system_sound", "screen", "corner"] as const;
export type Control = (typeof CONTROLS)[number];

export type VideoSource = Settings["source"];
export const SOURCES: { id: VideoSource; name: string; detail: string }[] = [
  { id: "camera", name: "Camera", detail: "The camera and the microphone" },
  { id: "screen", name: "Screen", detail: "The whole screen or one window, with the microphone" },
  { id: "screen_camera", name: "Screen + camera", detail: "Two files that start together; the camera sits in a corner" },
];
export const CORNERS: { id: Corner; name: string }[] = [
  { id: "tl", name: "Top left" },
  { id: "tr", name: "Top right" },
  { id: "bl", name: "Bottom left" },
  { id: "br", name: "Bottom right" },
];

export interface Problem {
  title: string;
  detail: string;
  fix: string;
  /** What the program behind it said, in its own words: only behind the card's "Show details". */
  more?: string;
  /** Windows' privacy switch for this device is off: the card offers to open its Settings page. */
  settings?: "camera" | "microphone";
}
export interface Take extends Saved {
  /** The film it is in. */
  film: string;
  /** Gone from the film's folder (the chat or the user removed it). */
  gone: boolean;
}
type Phase = "idle" | "opening" | "previewing" | "starting" | "recording" | "saving";
interface CaptureState {
  /** The dock shows the microphone snippet or the video recorder. */
  mode: "snippet" | "video";
  phase: Phase;
  settings: Pick<Settings, Control> & { set_by_hand: string[] };
  cameras: string[];
  microphones: string[];
  /** Seconds since Record. */
  elapsed: number;
  /** The microphone's level, 0..1, for the meter. */
  level: number;
  problem: Problem | null;
  /** The last Stop's takes. */
  last: Take[];
  /** What happened last, in words (also written to recorder.json's "said"). */
  said: string;
  /** Which file the preview shows: the camera (and over the screen while one records). */
  live: { camera: boolean; screen: boolean };
}
const DEFAULTS: CaptureState["settings"] = { source: "camera", camera: null, microphone: null, system_sound: false, screen: "screen", corner: "br", set_by_hand: [] };
export const [cap, setCap] = createStore<CaptureState>({
  mode: "snippet",
  phase: "idle",
  settings: { ...DEFAULTS },
  cameras: [],
  microphones: [],
  elapsed: 0,
  level: 0,
  problem: null,
  last: [],
  said: "",
  live: { camera: false, screen: false },
});

/* ------------------------------------------------------------ remembered picks */

const REMEMBER = "rw.capture.devices";
function remembered(): { camera?: string | null; microphone?: string | null } {
  try {
    return JSON.parse(localStorage.getItem(REMEMBER) ?? "{}") as { camera?: string | null; microphone?: string | null };
  } catch {
    return {};
  }
}
function remember(key: "camera" | "microphone", value: string | null) {
  try {
    localStorage.setItem(REMEMBER, JSON.stringify({ ...remembered(), [key]: value }));
  } catch {
    // A full or blocked storage only loses the memory of the pick.
  }
}

/* ------------------------------------------------------------ streams */

let camStream: MediaStream | null = null;
let screenStream: MediaStream | null = null;
let meter: { ctx: AudioContext; timer: number } | null = null;
/** The preview's video elements register here (Recorder.tsx). */
const views = new Set<(cam: MediaStream | null, screen: MediaStream | null) => void>();
export function onStreams(show: (cam: MediaStream | null, screen: MediaStream | null) => void): () => void {
  views.add(show);
  show(camStream, screenStream);
  return () => views.delete(show);
}
function shown() {
  setCap("live", { camera: !!camStream, screen: !!screenStream });
  for (const v of views) v(camStream, screenStream);
}
const stopTracks = (s: MediaStream | null) => s?.getTracks().forEach((t) => t.stop());

const wantsCamera = () => cap.settings.source !== "screen";
const wantsMic = () => cap.settings.microphone !== "none";

async function deviceId(kind: MediaDeviceKind, name: string | null): Promise<string | undefined> {
  if (!name) return undefined;
  const list = await navigator.mediaDevices.enumerateDevices();
  return list.find((d) => d.kind === kind && d.label === name)?.deviceId;
}

/** The names of the cameras and microphones (Windows' own default and communications entries left out). */
async function listDevices() {
  const list = await navigator.mediaDevices.enumerateDevices().catch(() => [] as MediaDeviceInfo[]);
  const names = (kind: MediaDeviceKind) => [...new Set(list.filter((d) => d.kind === kind && d.label && d.deviceId !== "default" && d.deviceId !== "communications").map((d) => d.label))];
  setCap({ cameras: names("videoinput"), microphones: names("audioinput") });
}

/** Plain words for a device that wouldn't open: Windows' privacy switch first, then what the browser said. */
async function problemFor(reason: unknown, device: "camera" | "microphone" | "screen"): Promise<Problem> {
  const name = (reason as { name?: string })?.name ?? "";
  if (device !== "screen") {
    const p: Privacy | null = await api.privacy().catch(() => null);
    const sw = p?.[device];
    if (sw && sw.access !== "allowed" && sw.said && sw.fix) return { title: `Windows is keeping the ${device} from Reelwright`, detail: sw.said, fix: sw.fix, settings: device };
    // Both are checked: a camera take opens the microphone too.
    const other = device === "camera" ? p?.microphone : null;
    if (other && wantsMic() && other.access !== "allowed" && other.said && other.fix)
      return { title: "Windows is keeping the microphone from Reelwright", detail: other.said, fix: other.fix, settings: "microphone" };
  }
  const what = device === "screen" ? "screen" : device;
  switch (name) {
    case "NotFoundError":
    case "DevicesNotFoundError":
      return device === "camera"
        ? { title: "No camera was found", detail: "Windows doesn't list a camera on this computer.", fix: "Connect a camera, or choose Screen to record the screen, then try again." }
        : { title: "No microphone was found", detail: "Windows doesn't list a microphone on this computer.", fix: "Connect one, or choose No microphone, then try again." };
    case "OverconstrainedError":
      return {
        title: `The chosen ${what} isn't connected`,
        detail: `"${cap.settings[device === "camera" ? "camera" : "microphone"] ?? ""}" isn't in Windows' list now.`,
        fix: `Pick another ${what} above, or connect it again.`,
      };
    case "NotReadableError":
    case "TrackStartError":
    case "AbortError":
      return {
        title: `Another app is using the ${what}`,
        detail: `Windows wouldn't start the ${what}: another app (a video call, for example) has it.`,
        fix: `Close that app or end its call, then try again.`,
      };
    case "NotAllowedError":
    case "PermissionDeniedError":
      return device === "screen"
        ? { title: "Nothing was shared", detail: "The screen picker was closed without choosing a screen or window, so nothing was recorded.", fix: "Press Record again and choose what to share." }
        : {
            title: `Reelwright can't use the ${what}`,
            detail: `Windows or WebView2 refused the ${what}.`,
            fix: `Check Windows Settings > Privacy & security > ${device === "camera" ? "Camera" : "Microphone"}, then try again. Reelwright doesn't change that setting itself.`,
          };
    default: {
      const e = asError(reason);
      return { title: `The ${what} wouldn't open`, detail: e.detail || String((reason as Error)?.message ?? reason), fix: "Try again, or pick another device." };
    }
  }
}

/** Open the camera (and microphone) for the preview. */
export async function openPreview(): Promise<boolean> {
  if (camStream || !wantsCamera()) return true;
  if (!navigator.mediaDevices?.getUserMedia) {
    setCap("problem", { title: "This window can't record video", detail: "Its web view has no camera support.", fix: "Update Microsoft Edge WebView2, then restart Reelwright." });
    return false;
  }
  setCap({ phase: cap.phase === "idle" ? "opening" : cap.phase, problem: null });
  try {
    const cam = await deviceId("videoinput", cap.settings.camera);
    const mic = await deviceId("audioinput", cap.settings.microphone === "none" ? null : cap.settings.microphone);
    camStream = await navigator.mediaDevices.getUserMedia({
      video: { ...(cam ? { deviceId: { exact: cam } } : {}), width: { ideal: 1920 }, height: { ideal: 1080 }, frameRate: { ideal: 30 } },
      audio: wantsMic() ? { ...(mic ? { deviceId: { exact: mic } } : {}), echoCancellation: false, noiseSuppression: false, autoGainControl: false } : false,
    });
    await listDevices();
    startMeter(camStream);
    shown();
    if (cap.phase === "opening") setCap("phase", "previewing");
    void report();
    return true;
  } catch (reason) {
    const problem = await problemFor(reason, "camera");
    setCap({ problem, phase: cap.phase === "opening" ? "idle" : cap.phase });
    void report(problem.title);
    return false;
  }
}

/** Close the camera and microphone (the dock closed, or the source changed). Not while a take records. */
export function closePreview() {
  if (busy()) return;
  stopTracks(camStream);
  camStream = null;
  stopMeter();
  shown();
  if (cap.phase === "previewing" || cap.phase === "opening") setCap("phase", "idle");
}

function startMeter(s: MediaStream) {
  stopMeter();
  if (!s.getAudioTracks().length) return;
  try {
    const ctx = new AudioContext();
    const an = ctx.createAnalyser();
    an.fftSize = 1024;
    ctx.createMediaStreamSource(new MediaStream(s.getAudioTracks())).connect(an);
    const buf = new Float32Array(an.fftSize);
    const timer = window.setInterval(() => {
      an.getFloatTimeDomainData(buf);
      let sum = 0;
      for (const v of buf) sum += v * v;
      setCap("level", Math.min(1, Math.sqrt(sum / buf.length) * 4));
    }, 100);
    meter = { ctx, timer };
  } catch {
    meter = null;
  }
}
function stopMeter() {
  if (!meter) return;
  window.clearInterval(meter.timer);
  void meter.ctx.close().catch(() => {});
  meter = null;
  setCap("level", 0);
}

/* ------------------------------------------------------------ recording */

interface Running {
  source: "camera" | "screen";
  rec: MediaRecorder;
  id: string;
  /** Pieces go to the engine one after another. */
  chain: Promise<void>;
  failed: BridgeError | null;
  stopped: Promise<void>;
}
let running: Running[] = [];
let mixer: AudioContext | null = null;
let ticker = 0;
let startedAt = 0;
let placeAt = 0;
let takeFilm: string | null = null;

export const busy = () => cap.phase === "starting" || cap.phase === "recording" || cap.phase === "saving";

function stamp(d = new Date()) {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}-${p(d.getHours())}${p(d.getMinutes())}${p(d.getSeconds())}`;
}

/** The recorder's type: fragmented MP4 (H.264, AAC) where WebView2 has it, else Matroska, else WebM. */
export function mimeFor(audio: boolean): string {
  const tries = audio
    ? ["video/mp4;codecs=avc1.640028,mp4a.40.2", "video/x-matroska;codecs=avc1,opus", "video/webm;codecs=vp9,opus", "video/webm;codecs=vp8,opus", "video/webm"]
    : ["video/mp4;codecs=avc1.640028", "video/x-matroska;codecs=avc1", "video/webm;codecs=vp9", "video/webm;codecs=vp8", "video/webm"];
  return tries.find((t) => typeof MediaRecorder !== "undefined" && MediaRecorder.isTypeSupported(t)) ?? "";
}

function sizeOf(s: MediaStream) {
  const st = s.getVideoTracks()[0]?.getSettings() ?? {};
  return { width: Math.round(st.width ?? 1280), height: Math.round(st.height ?? 720), fps: st.frameRate && st.frameRate > 0 ? st.frameRate : 30 };
}

/** A track of silence: a file with no sound still has a sound track from the start, so it starts when the take does. */
function silence(ctx: AudioContext): MediaStreamTrack {
  const dest = ctx.createMediaStreamDestination();
  const g = ctx.createGain();
  g.gain.value = 0;
  const o = ctx.createOscillator();
  o.connect(g).connect(dest);
  o.start();
  return dest.stream.getAudioTracks()[0];
}

/** Several sound tracks as one (the microphone and the computer's sound, for a screen take). */
function mix(ctx: AudioContext, tracks: MediaStreamTrack[]): MediaStreamTrack {
  const dest = ctx.createMediaStreamDestination();
  for (const t of tracks) ctx.createMediaStreamSource(new MediaStream([t])).connect(dest);
  return dest.stream.getAudioTracks()[0];
}

/**
 * A picture's gate: the recorder gets no frame until it starts, then the picture as it is at that
 * moment, stamped now, then each new frame as it comes. Without it a recorder starts its file with
 * the last frame the source sent, however old (a screen that hasn't changed, a share just opened):
 * measured, a screen file then began 433 ms before the camera's. Where the web view lacks
 * MediaStreamTrackProcessor and MediaStreamTrackGenerator, the track is recorded as it is.
 */
interface Gate {
  track: MediaStreamTrack;
  open: () => void;
  close: () => void;
}
let gates: Gate[] = [];
type FrameReader = ReadableStreamDefaultReader<VideoFrame>;
function gate(track: MediaStreamTrack): Gate {
  const W = window as unknown as {
    MediaStreamTrackProcessor?: new (o: { track: MediaStreamTrack }) => { readable: ReadableStream<VideoFrame> };
    MediaStreamTrackGenerator?: new (o: { kind: "video" }) => MediaStreamTrack & { writable: WritableStream<VideoFrame> };
  };
  if (!W.MediaStreamTrackProcessor || !W.MediaStreamTrackGenerator || typeof VideoFrame === "undefined") return { track, open: () => {}, close: () => {} };
  const gen = new W.MediaStreamTrackGenerator({ kind: "video" });
  const writer = gen.writable.getWriter();
  const reader: FrameReader = new W.MediaStreamTrackProcessor({ track }).readable.getReader();
  let latest: VideoFrame | null = null;
  let on = false;
  let shut = false;
  const now = () => Math.round(performance.now() * 1000);
  void (async () => {
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done || shut) {
          value?.close();
          break;
        }
        if (!on) {
          latest?.close();
          latest = value;
          continue;
        }
        const restamped = new VideoFrame(value, { timestamp: now() });
        value.close();
        await writer.write(restamped);
      }
    } catch {
      // The source ended or the gate closed.
    }
  })();
  return {
    track: gen,
    open: () => {
      on = true;
      if (!latest) return;
      void writer.write(new VideoFrame(latest, { timestamp: now() })).catch(() => {});
      latest.close();
      latest = null;
    },
    close: () => {
      shut = true;
      latest?.close();
      latest = null;
      void reader.cancel().catch(() => {});
      void writer.close().catch(() => {});
      gen.stop();
    },
  };
}

/** Wait until a stream's picture has a frame (a screen share can take a moment). */
async function firstFrame(s: MediaStream) {
  const v = document.createElement("video");
  v.muted = true;
  v.srcObject = s;
  await Promise.race([new Promise<void>((r) => v.addEventListener("loadeddata", () => r(), { once: true })), new Promise((r) => setTimeout(r, 3000))]);
  await v.play().catch(() => {});
  v.srcObject = null;
}

/** Record with the settings as they are. `from`: the user's button or the chat's request. */
export async function startTake(from: "user" | "chat" = "user") {
  if (busy()) return;
  const path = film.path;
  if (!path) {
    tell("Open a film first: a take is kept in the film's assets/recordings folder and placed on its edit.");
    return;
  }
  if (typeof MediaRecorder === "undefined") {
    setCap("problem", { title: "This window can't record video", detail: "Its web view has no recorder.", fix: "Update Microsoft Edge WebView2, then restart Reelwright." });
    return;
  }
  setCap({ phase: "starting", problem: null, elapsed: 0 });
  void report();
  const source = cap.settings.source;
  try {
    if (wantsCamera() && !(await openPreview())) throw null;
    let micTrack: MediaStreamTrack | null = null;
    if (source === "screen" && wantsMic()) {
      // A screen take on its own: the microphone only.
      const mic = await deviceId("audioinput", cap.settings.microphone);
      const s = await navigator.mediaDevices
        .getUserMedia({ audio: { ...(mic ? { deviceId: { exact: mic } } : {}), echoCancellation: false, noiseSuppression: false, autoGainControl: false } })
        .catch(async (reason) => {
          setCap("problem", await problemFor(reason, "microphone"));
          throw null;
        });
      micTrack = s.getAudioTracks()[0] ?? null;
      startMeter(s);
      await listDevices();
    }
    if (source !== "camera") {
      try {
        screenStream = await navigator.mediaDevices.getDisplayMedia({
          video: { frameRate: { ideal: 30 }, displaySurface: cap.settings.screen === "window" ? "window" : "monitor" } as MediaTrackConstraints,
          audio: cap.settings.system_sound,
          // Chromium's: offer the computer's sound with a whole screen.
          ...({ systemAudio: cap.settings.system_sound ? "include" : "exclude", selfBrowserSurface: "exclude" } as object),
        } as DisplayMediaStreamOptions);
      } catch (reason) {
        micTrack?.stop();
        setCap("problem", await problemFor(reason, "screen"));
        throw null;
      }
      // Sharing stopped from Windows' own bar ends the take as Stop would.
      screenStream.getVideoTracks()[0]?.addEventListener("ended", () => void stopTake());
      shown();
      await firstFrame(screenStream);
    }
    if (camStream) await firstFrame(camStream);
    mixer = new AudioContext();
    // What goes in each file.
    const plans: { source: "camera" | "screen"; stream: MediaStream; sound: Sound }[] = [];
    if (source !== "camera" && screenStream) {
      const system = screenStream.getAudioTracks()[0] ?? null;
      const sound: Sound = source === "screen" ? (micTrack && system ? "both" : micTrack ? "mic" : system ? "system" : "none") : system ? "system" : "none";
      const audio = source === "screen" && micTrack && system ? mix(mixer, [micTrack, system]) : source === "screen" && micTrack ? micTrack : (system ?? silence(mixer));
      plans.push({ source: "screen", stream: new MediaStream([...screenStream.getVideoTracks(), audio]), sound });
    }
    if (source !== "screen" && camStream) {
      const mic = camStream.getAudioTracks()[0] ?? null;
      plans.push({ source: "camera", stream: new MediaStream([...camStream.getVideoTracks(), mic ?? silence(mixer)]), sound: mic ? "mic" : "none" });
    }
    // Each picture through its gate from now, so the gate has the newest frame when the recorders start.
    gates = plans.map((p) => gate(p.stream.getVideoTracks()[0]));
    const when = stamp();
    const begun: { plan: (typeof plans)[number]; id: string; mime: string }[] = [];
    for (const plan of plans) {
      const mime = mimeFor(true);
      const { width, height, fps } = sizeOf(plan.stream);
      const begin: Begin = { source: plan.source, mime, width, height, fps, stamp: when, sound: plan.sound };
      try {
        begun.push({ plan, id: await api.begin(path, begin), mime });
      } catch (reason) {
        for (const b of begun) void api.cancel(b.id).catch(() => {});
        throw reason;
      }
    }
    // Every recorder starts in the same moment, so the files start together.
    placeAt = ed.path === path ? ph() : 0;
    takeFilm = path;
    running = begun.map(({ plan, id, mime }, i) => {
      const { width, height, fps } = sizeOf(plan.stream);
      const bits = Math.round(Math.min(20e6, Math.max(4e6, width * height * fps * 0.12)));
      const stream = new MediaStream([gates[i].track, ...plan.stream.getAudioTracks()]);
      const rec = new MediaRecorder(stream, { mimeType: mime, videoBitsPerSecond: bits, audioBitsPerSecond: 192000 });
      const r: Running = { source: plan.source, rec, id, chain: Promise.resolve(), failed: null, stopped: new Promise((done) => rec.addEventListener("stop", () => done(), { once: true })) };
      rec.addEventListener("dataavailable", (e) => {
        if (!e.data.size) return;
        r.chain = r.chain.then(async () => {
          if (r.failed) return;
          try {
            await api.piece(id, new Uint8Array(await e.data.arrayBuffer()));
          } catch (reason) {
            r.failed = asError(reason);
            void stopTake();
          }
        });
      });
      return r;
    });
    for (const r of running) r.rec.start(1000);
    for (const g of gates) g.open();
    startedAt = performance.now();
    window.clearInterval(ticker);
    ticker = window.setInterval(() => setCap("elapsed", (performance.now() - startedAt) / 1000), 250);
    setCap({ phase: "recording", said: from === "chat" ? "Recording, as the chat asked." : "" });
    void report();
  } catch (reason) {
    if (reason) setCap("problem", reason instanceof Error ? { title: "The take could not start", detail: reason.message, fix: "Try again." } : { ...asError(reason) });
    endStreams();
    setCap("phase", camStream ? "previewing" : "idle");
    void report(cap.problem?.title ?? "");
  }
}

function endStreams() {
  for (const g of gates) g.close();
  gates = [];
  stopTracks(screenStream);
  screenStream = null;
  void mixer?.close().catch(() => {});
  mixer = null;
  window.clearInterval(ticker);
  running = [];
  shown();
}

/** Stop: keep the takes in assets/recordings and put them on the edit at the playhead. */
export async function stopTake() {
  if (cap.phase !== "recording") return;
  setCap("phase", "saving");
  void report();
  const takes = running;
  for (const r of takes) if (r.rec.state !== "inactive") r.rec.stop();
  await Promise.all(takes.map((r) => r.stopped));
  await Promise.all(takes.map((r) => r.chain));
  const path = takeFilm!;
  endStreams();
  const saved: Take[] = [];
  let problem: Problem | null = takes.find((r) => r.failed)?.failed ?? null;
  for (const r of takes) {
    try {
      const s = await api.end(r.id);
      saved.push({ ...s, film: path, gone: false });
    } catch (reason) {
      problem ??= asError(reason);
    }
  }
  setCap({ last: saved, problem, elapsed: (performance.now() - startedAt) / 1000 });
  if (saved.length) {
    // An edit being saved finishes first, so the take lands on the newest edit.
    for (let i = 0; i < 100 && ed.saving > 0; i++) await new Promise((r) => setTimeout(r, 50));
    try {
      const placed = await api.place(path, placeAt, saved, cap.settings.corner);
      if (ed.path === path) await loadEdit(path, true);
      // The edit before the take couldn't be kept as a version: the Edit dock says so, as it does
      // for every other change to the edit (0.8.2's not_kept). When another film was opened while
      // Stop waited, the dock shows that film's edit, so the words go to the status bar with the
      // take's film named, and stay until clicked (0.9.1 dropped them).
      const notKept = placed.opened.not_kept;
      if (notKept) {
        if (ed.path === path) say(notKept);
        else tell(`In ${filmName(path)}: ${notKept}`, "info", "click");
      }
      const words = saved.map((s) => s.file.split("/").pop()).join(" and ");
      setCap("said", `Saved ${words} and placed ${saved.length > 1 ? "them" : "it"} on the edit at ${clock(placeAt)}.`);
    } catch (reason) {
      const e = asError(reason);
      setCap({
        said: `Saved, but not placed on the edit: ${e.title}. ${e.detail}`,
        problem: { title: "The take is saved but not on the edit", detail: e.detail, fix: "Drag it from Assets > recordings onto the timeline." },
      });
    }
    void loadAssets(path);
  }
  setCap("phase", camStream ? "previewing" : "idle");
  if (!camStream) stopMeter();
  void report();
}

/** Takes a cut-off recording was made into (CaptureRecover.tsx): their cards, and the words, as Stop leaves them. */
export function recovered(path: string, saved: Saved[], said: string) {
  if (film.path !== path || busy()) return;
  setCap({ last: saved.map((s) => ({ ...s, film: path, gone: false })), problem: null, said });
  void report();
}

/** Cancel: stop and keep nothing of the take. */
export async function cancelTake() {
  if (cap.phase !== "recording" && cap.phase !== "starting") return;
  const takes = running;
  for (const r of takes) {
    r.failed = { kind: "cancelled", title: "Cancelled", detail: "", fix: "" };
    if (r.rec.state !== "inactive") r.rec.stop();
  }
  endStreams();
  await Promise.all(takes.map((r) => api.cancel(r.id).catch(() => {})));
  setCap({ phase: camStream ? "previewing" : "idle", elapsed: 0, said: "Cancelled; nothing was kept." });
  void report();
}

/** Tools > Record the camera or screen: the Recorder dock on its video side, opened (and unfolded) if it wasn't; while a take records, Stop. */
export function recordVideo() {
  if (cap.phase === "recording") return void stopTake();
  setCap("mode", "video");
  setDock("recorder", true);
}

/** A film's folder name, to name a film that is no longer the open one. */
const filmName = (path: string) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;

export const clock = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

/* ------------------------------------------------------------ settings (edit/recorder.json) */

let loadedFor: string | null = null;

/** The user's pick: the value is pinned (set_by_hand) and kept in the film's file; devices are remembered for every film. */
export function choose<K extends Control>(key: K, value: CaptureState["settings"][K]) {
  if (busy()) return;
  const before = cap.settings[key];
  setCap(
    produce((c) => {
      (c.settings as Record<string, unknown>)[key] = value;
      if (!c.settings.set_by_hand.includes(key)) c.settings.set_by_hand.push(key);
    }),
  );
  if (key === "camera" || key === "microphone") remember(key, value as string | null);
  if (before !== value && (key === "camera" || key === "microphone" || key === "source")) {
    closePreview();
    if (wantsCamera() && isOpen("recorder") && cap.mode === "video") void openPreview();
  }
  // Only the picked value and the list go to the file, so a change the chat made meanwhile stays.
  const path = film.path;
  if (path && loadedFor === path) void api.settings(path, { [key]: value, set_by_hand: [...cap.settings.set_by_hand] }).catch(() => {});
}

/** Write what the Recorder knows to the film's file for the chat. */
async function report(said?: string) {
  const path = film.path;
  if (!path || loadedFor !== path) return;
  if (said !== undefined) setCap("said", said);
  const state = cap.phase === "opening" ? "idle" : cap.phase === "starting" ? "recording" : cap.phase;
  // The app's own keys only: the settings are the user's picks (choose) and the chat's. Once, a
  // camera or microphone filled in from memory goes too, unpinned, so the chat sees it.
  // (Not one the chat or the user has changed since.)
  const filled = Object.fromEntries(Object.entries(unwritten).filter(([k, v]) => cap.settings[k as "camera" | "microphone"] === v));
  unwritten = {};
  await api.settings(path, { state, cameras: [...cap.cameras], microphones: [...cap.microphones], last: cap.last.map((t) => t.file), said: cap.said, record: null, ...filled }).catch(() => {});
}
/** The devices filled in from memory when the film opened, for the Recorder's first report. */
let unwritten: Partial<Settings> = {};

/** The film's settings, read when a film opens (the remembered devices fill a camera or microphone it leaves unset). */
export async function loadSettings(path: string | null) {
  loadedFor = null;
  unwritten = {};
  void api.watch(path).catch(() => {});
  if (!path) return;
  try {
    const s = await api.settings(path);
    if (film.path !== path) return;
    const mem = remembered();
    setCap("settings", {
      source: s.source ?? "camera",
      camera: s.camera ?? mem.camera ?? null,
      microphone: s.microphone ?? mem.microphone ?? null,
      system_sound: !!s.system_sound,
      screen: s.screen ?? "screen",
      corner: s.corner ?? "br",
      set_by_hand: [...(s.set_by_hand ?? [])],
    });
    loadedFor = path;
    // Opening a film writes nothing in it: the file is written once the Recorder is used (or the
    // chat writes it), with a camera or microphone filled in from memory.
    if (!s.camera && cap.settings.camera) unwritten.camera = cap.settings.camera;
    if (!s.microphone && cap.settings.microphone) unwritten.microphone = cap.settings.microphone;
  } catch {
    loadedFor = path;
  }
}

/** The chat wrote the file: take its values (the user's are already back in it), then do what it asked. */
function fromChat(s: Settings, record: Settings["record"]) {
  const before = { ...cap.settings };
  setCap("settings", { source: s.source, camera: s.camera, microphone: s.microphone, system_sound: !!s.system_sound, screen: s.screen, corner: s.corner, set_by_hand: [...(s.set_by_hand ?? [])] });
  if (!busy() && (before.camera !== s.camera || before.microphone !== s.microphone || before.source !== s.source) && camStream) {
    closePreview();
    if (wantsCamera()) void openPreview();
  }
  if (record === "start") {
    setCap("mode", "video");
    setDock("recorder", true);
    void startTake("chat");
  } else if (record === "stop") void stopTake();
  else if (record === "cancel") void cancelTake();
  else void report();
}

/* ------------------------------------------------------------ take cards */

/** Look at the last takes again (their files changed in the film's folder). */
export async function lookAgain(names: string[]) {
  for (const [i, t] of cap.last.entries()) {
    const name = t.file
      .split("/")
      .pop()!
      .replace(/\.mp4$/i, "");
    if (!names.includes(name)) continue;
    const l: Look | null = await api.look(t.film, t.file).catch(() => null);
    if (l) setCap("last", i, { gone: !l.exists, bytes: l.bytes, seconds: l.exists ? l.seconds || t.seconds : t.seconds });
  }
}

export async function openPrivacy(device: "camera" | "microphone") {
  await api.openPrivacy(device).catch((r) => tell(asError(r).title));
}

// The open film's settings, the chat's writes and the recordings' changes, from the start (the
// chat can ask for a take while the dock is closed).
createRoot(() => {
  if (!(inTauri() || isPreview())) return;
  createEffect(
    on(
      () => film.path,
      (p) => void loadSettings(p),
    ),
  );
  void api.onSettings((e) => {
    if (e.path === film.path) fromChat(e.settings, e.record);
  });
  void api.onRecordings((e) => {
    if (e.clips.length) void reloadClip(e.path, e.clips);
    if (e.takes.length) void lookAgain(e.takes);
  });
});
