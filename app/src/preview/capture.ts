// The browser preview's answers to the camera and screen recorder's commands (0.9.0,
// app/src-tauri/src/capture.rs), so the Recorder dock can be driven headless with Chromium's fake
// camera and screen. Never in the app (install.ts is development-only). The pieces the window's
// MediaRecorder makes arrive here as they would at the engine; with ?keeptakes=1 they are kept
// for the check to save and measure (tests/capture.e2e.mjs). Placing mirrors rw_studio::capture::place:
// each take on a new video and audio track pair at the playhead, the camera in a corner box over a screen.
//
// URL switches: ?privacy=camera-off (Windows' camera switch for desktop apps is off),
// ?capture=fail (Stop fails to make the file), ?capture=slow (Stop takes 1.5 s to make it), ?cutoff=camera|both|bad (the film opens with a take
// the app never finished: a camera take, a screen take with the camera, or one that can't be read).
// The words are the engine's (rw_studio::capture): plain, with ffmpeg's own line apart in `more`.
import { emit } from "@tauri-apps/api/event";
import type { CutOff, Saved, Settings } from "../engine/capture";
import type { Timeline, TlClip, TlTrack } from "../engine/timeline";
import { editStore } from "./timeline";

interface Take {
  id: string;
  path: string;
  begin: { source: "camera" | "screen"; mime: string; width: number; height: number; fps: number; stamp: string; sound: Saved["sound"] };
  bytes: number;
  pieces: Uint8Array[];
  started: number;
}
const takes = new Map<string, Take>();
const ended: Take[] = [];
const files = new Map<string, Saved>();
const settings = new Map<string, Settings>();
const placed: { path: string; at: number; takes: Saved[]; corner: string }[] = [];
/** The cut-off takes in each film's recordings/.takes (?cutoff=), until recovered or found unreadable. */
const cutOffs = new Map<string, (CutOff & { bad?: boolean })[]>();
const recoveries: string[] = [];
function cutOffIn(path: string) {
  if (!cutOffs.has(path)) {
    const kind = q().get("cutoff");
    const camera = { id: "take-2026-12-09-140512-camera-1", source: "camera" as const, stamp: "2026-12-09-140512", bytes: 48_200_000 };
    const screen = { id: "take-2026-12-09-140512-screen-2", source: "screen" as const, stamp: "2026-12-09-140512", bytes: 131_000_000 };
    cutOffs.set(path, kind === "camera" ? [camera] : kind === "both" ? [screen, camera] : kind === "bad" ? [{ ...camera, bad: true }] : []);
  }
  return cutOffs.get(path)!;
}
/** A line as ffmpeg writes one about a file it can't read (the error's `more`). */
const BAD_SAID = "[mov,mp4,m4a,3gp,3g2,mj2 @ 000001c5e6f0a940] moov atom not found";
let n = 0;
const q = () => new URLSearchParams(location.search);

const DEFAULTS: Settings = { source: "camera", camera: null, microphone: null, system_sound: false, screen: "screen", corner: "br", record: null, state: "idle", cameras: [], microphones: [], last: [], said: "" };
const APP_ONLY = ["state", "cameras", "microphones", "last", "said"];

function freeName(path: string, source: string, stamp: string) {
  for (let i = 1; ; i++) {
    const name = `assets/recordings/${source}-${stamp}${i === 1 ? "" : `-${i}`}.mp4`;
    if (!files.has(`${path}|${name}`)) return name;
  }
}

/** rw_studio::capture::place::pip_box. */
function pipBox(w: number, h: number, cam: [number, number], corner: string) {
  const bw = Math.round(w * 0.25);
  const bh = Math.min(h, Math.round(bw * (cam[0] > 0 && cam[1] > 0 ? cam[1] / cam[0] : 9 / 16)));
  const m = Math.round(h * 0.04);
  return { x: Math.max(0, corner.endsWith("l") ? m : w - bw - m), y: Math.max(0, corner.startsWith("t") ? m : h - bh - m), w: bw, h: bh };
}

function place(path: string, at: number, saved: Saved[], corner: string) {
  const had = editStore.get(path);
  const t: Timeline = had?.timeline ?? { version: 1, fps: 30, width: 1920, height: 1080, sample_rate: 48000, tracks: [{ id: "V1", kind: "video", name: "V1", items: [] } as unknown as TlTrack, { id: "A1", kind: "audio", name: "A1", items: [] } as unknown as TlTrack], markers: [] };
  const order = [...saved].filter((s) => s.seconds > 0).sort((a, b) => Number(a.source === "camera") - Number(b.source === "camera"));
  const empty = t.tracks.every((tr) => !tr.items.length);
  if (empty && order[0]) {
    t.width = order[0].width & ~1;
    t.height = order[0].height & ~1;
    t.fps = 30;
  }
  const snap = Math.round(Math.max(0, at) * t.fps) / t.fps;
  const ids = new Set(t.tracks.flatMap((tr) => [tr.id, ...tr.items.map((i) => i.id)]));
  const fresh = (stem: string) => {
    for (let i = 1; ; i++) if (!ids.has(`${stem}${i}`)) return ids.add(`${stem}${i}`), `${stem}${i}`;
  };
  const withScreen = order.some((s) => s.source === "screen");
  let reuseV = empty;
  let reuseA = empty;
  const clips: string[] = [];
  const tracks: string[] = [];
  for (const s of order) {
    const len = Math.floor(s.seconds * t.fps + 1e-6) / t.fps;
    const vid = fresh(s.source === "camera" ? "cam" : "scr");
    const aid = s.audio && s.sound !== "none" ? `${vid}a` : null;
    const clip = { id: vid, kind: "clip", source: s.file, in: 0, out: len, at: snap, speed: 1, volume_db: 0, muted: false, link: aid, transition_in: null, effects: {} } as TlClip;
    if (s.source === "camera" && withScreen) Object.assign(clip, pipBox(t.width, t.height, [s.width, s.height], corner));
    let v = reuseV ? t.tracks.find((tr) => tr.kind === "video") : undefined;
    reuseV = false;
    if (!v) {
      v = { id: fresh("V"), kind: "video", name: s.source === "camera" ? "Camera" : "Screen", items: [] } as unknown as TlTrack;
      const last = t.tracks.map((tr) => tr.kind).lastIndexOf("video");
      t.tracks.splice(last + 1, 0, v);
    }
    v.items.push(clip);
    clips.push(vid);
    tracks.push(v.id);
    if (aid) {
      let a = reuseA ? t.tracks.find((tr) => tr.kind === "audio") : undefined;
      reuseA = false;
      if (!a) {
        a = { id: fresh("A"), kind: "audio", name: s.source === "camera" ? "Camera voice" : s.sound === "system" ? "Screen sound" : "Screen voice", items: [] } as unknown as TlTrack;
        t.tracks.push(a);
      }
      // Its own effects: shared with the picture, the inspector's view would lose the picture's set_by_hand
      // (the engine's answer is JSON, so the app never shares them).
      a.items.push({ ...clip, id: aid, link: vid, x: undefined, y: undefined, w: undefined, h: undefined, effects: {} } as TlClip);
      clips.push(aid);
      tracks.push(a.id);
    }
  }
  // Saved as the engine's place saves it: with the words for an edit before it that couldn't be kept (versionsRefused).
  const { revision, not_kept } = editStore.save(path, t);
  return { clips, tracks, opened: { timeline: t, revision, can_undo: editStore.canUndo(path), not_kept } };
}

export async function answer(cmd: string, args: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case "capture_begin": {
      const id = `take-${String((args.begin as Take["begin"]).stamp)}-${(args.begin as Take["begin"]).source}-${++n}`;
      takes.set(id, { id, path: String(args.path), begin: args.begin as Take["begin"], bytes: 0, pieces: [], started: Date.now() });
      return id;
    }
    case "capture_piece": {
      const t = takes.get(String(args.take));
      if (!t) throw { kind: "capture", title: "That take has ended", detail: "No take with that name is recording now.", fix: "Record again." };
      const b = args.bytes as Uint8Array | number;
      t.bytes += typeof b === "number" ? b : b.byteLength;
      if (q().get("keeptakes") === "1" && typeof b !== "number") t.pieces.push(b);
      return null;
    }
    case "capture_end": {
      const t = takes.get(String(args.take));
      takes.delete(String(args.take));
      if (!t) throw { kind: "capture", title: "That take has ended", detail: "No take with that name is recording now.", fix: "Record again." };
      ended.push(t);
      // As the engine takes a while to finish a long take's file.
      if (q().get("capture") === "slow") await new Promise((r) => setTimeout(r, 1500));
      if (!t.bytes) throw { kind: "capture", title: "Nothing was recorded", detail: "The recorder sent no picture before Stop.", fix: "Record again. Takes you already saved are kept." };
      if (q().get("capture") === "fail") throw { kind: "capture", title: "The take could not be made into a video", detail: "What was recorded couldn't be read as a video.", fix: "Record again.", more: BAD_SAID };
      const file = freeName(t.path, t.begin.source, t.begin.stamp);
      const w = Math.max(16, Math.round(t.begin.width) & ~1);
      const h = Math.max(16, Math.round(t.begin.height) & ~1);
      const s: Saved = { source: t.begin.source, file, seconds: (Date.now() - t.started) / 1000, width: w, height: h, fps: 30, audio: true, bytes: Math.round(t.bytes * 0.66), sound: t.begin.sound, remade: false };
      files.set(`${t.path}|${file}`, s);
      return s;
    }
    case "capture_cut_off":
      return cutOffIn(String(args.path)).map(({ bad: _, ...c }) => c);
    case "capture_recover": {
      const path = String(args.path);
      const list = cutOffIn(path);
      const t = list.find((c) => c.id === args.take);
      if (!t) throw { kind: "capture", title: "That recording is gone", detail: "Its file is no longer in the film's recordings\\.takes folder.", fix: "Nothing to recover." };
      recoveries.push(t.id);
      // As the engine takes a moment to make the file.
      await new Promise((r) => setTimeout(r, 300));
      cutOffs.set(path, list.filter((c) => c !== t));
      if (t.bad)
        throw {
          kind: "capture",
          title: "The cut-off recording could not be made into a video",
          more: BAD_SAID,
          detail: `It couldn't be read as a video. The recording is kept as recordings\\.takes\\${t.id}.part in the film folder.`,
          fix: "Copy it somewhere else if you want to keep it. Reelwright won't ask about it again.",
        };
      const file = freeName(path, t.source, t.stamp);
      const s: Saved = { source: t.source, file, seconds: Math.round(t.bytes / 600_000), width: t.source === "camera" ? 1280 : 1920, height: t.source === "camera" ? 720 : 1080, fps: 30, audio: true, bytes: Math.round(t.bytes * 0.66), sound: t.source === "camera" ? "mic" : "system", remade: true };
      files.set(`${path}|${file}`, s);
      return s;
    }
    case "capture_cancel":
      takes.delete(String(args.take));
      return null;
    case "capture_place":
      placed.push({ path: String(args.path), at: Number(args.at), takes: args.takes as Saved[], corner: String(args.corner) });
      return place(String(args.path), Number(args.at), args.takes as Saved[], String(args.corner ?? "br"));
    case "capture_look": {
      const s = files.get(`${String(args.path)}|${String(args.file)}`);
      return s ? { file: s.file, exists: true, bytes: s.bytes, seconds: s.seconds } : { file: String(args.file), exists: false, bytes: 0, seconds: 0 };
    }
    case "capture_privacy": {
      const off = q().get("privacy") === "camera-off";
      return {
        camera: off
          ? { access: "off_for_desktop_apps", said: 'Windows\' privacy settings are keeping the camera from Reelwright: "Let desktop apps access your camera" is off.', fix: 'Turn on "Let desktop apps access your camera" in Windows Settings > Privacy & security > Camera, then try again. Reelwright doesn\'t change that setting itself.' }
          : { access: "allowed", said: null, fix: null },
        microphone: { access: "allowed", said: null, fix: null },
      };
    }
    case "capture_open_privacy":
      opened.push(String(args.device));
      return null;
    case "capture_settings": {
      const path = String(args.path);
      const now = { ...DEFAULTS, ...(settings.get(path) ?? {}) };
      // A read leaves a film with no file without one, as the engine's does.
      if (!args.settings) return structuredClone(now);
      Object.assign(now, args.settings);
      settings.set(path, now);
      return structuredClone(now);
    }
    case "capture_watch":
      return null;
    default:
      return undefined;
  }
}
const opened: string[] = [];

/** For the headless checks: the takes, the placings, and the chat writing edit/recorder.json or a clip's sidecar. */
export const hooks = {
  captureTakes: () => ended.map((t) => ({ id: t.id, begin: t.begin, bytes: t.bytes, pieces: t.pieces.length })),
  /** A kept take's pieces, joined, as base64 (?keeptakes=1). */
  captureBytes: async (i: number) => {
    const t = ended[i];
    if (!t) return null;
    const blob = new Blob(t.pieces as BlobPart[]);
    const buf = new Uint8Array(await blob.arrayBuffer());
    let s = "";
    for (let k = 0; k < buf.length; k += 0x8000) s += String.fromCharCode(...buf.subarray(k, k + 0x8000));
    return btoa(s);
  },
  capturePlaced: () => structuredClone(placed),
  /** The cut-off takes Recover was asked for, by id. */
  captureRecoveries: () => [...recoveries],
  /** Whether a take's file is in the film (made by Stop or Recover). */
  captureHasFile: (path: string, file: string) => files.has(`${path}|${file}`),
  captureSettings: (path: string) => structuredClone(settings.get(path) ?? null),
  captureOpened: () => [...opened],
  /** The chat writes recorder.json: its values over the file's (the user's set_by_hand values kept, as the engine does). */
  chatWritesRecorder: (path: string, patch: Partial<Settings>) => {
    const now = { ...DEFAULTS, ...(settings.get(path) ?? {}) };
    const hand = now.set_by_hand ?? [];
    const kept: { key: string; value: unknown; why: string }[] = [];
    for (const [k, v] of Object.entries(patch)) {
      if (APP_ONLY.includes(k)) continue;
      if (hand.includes(k) && (patch.set_by_hand ?? hand).includes(k) && k !== "record") {
        kept.push({ key: k, value: (now as unknown as Record<string, unknown>)[k], why: "The user set this by hand." });
        continue;
      }
      (now as unknown as Record<string, unknown>)[k] = v;
    }
    settings.set(path, now);
    void emit("recorder-changed", { path, settings: now, kept, released: [], record: patch.record ?? null });
  },
  /** A file in the film's recordings changed (the chat trimmed a mic clip: recordings/<id>.json). */
  recordingsChanged: (path: string, clips: string[], takes: string[] = []) => emit("recordings-changed", { path, clips, takes }),
  /** A take's file is removed behind the card's back. */
  removeTake: (path: string, file: string) => files.delete(`${path}|${file}`),
};
