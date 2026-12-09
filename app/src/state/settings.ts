// Auto and Manual, like a camera (BRIEF item 3, UX section 8). Every setting
// has a value, the reason Auto chose it, and whether the user pinned it. In
// Auto the readout shows the values; in Manual the docks set them, and a
// value set by hand is pinned until the user releases it.
//
// TODO(engine): values come from rw-core's film model (ARCHITECTURE D17);
// every change goes through `pending.setSetting`. These are the defaults
// Auto picks for a YouTube film, the same as the approved mockups.
import { createStore } from "solid-js/store";
import { pending } from "../engine";
import { FORMATS } from "../engine/film02";
import { film } from "./film";
import { chooseLook, formatByName, releaseLook } from "./film02";
import type { DockId } from "./ui";

export interface Setting {
  id: string;
  label: string;
  value: string;
  options: string[];
  /** Why Auto chose this value, in plain words. */
  why: string;
  pinned: boolean;
  dock: DockId;
}

const S = (id: string, label: string, value: string, options: string[], why: string, dock: DockId): Setting => ({ id, label, value, options, why, pinned: false, dock });

export const [settings, setSettings] = createStore<Record<string, Setting>>({
  // What the film engine makes in this release (rw-motion and rw-core: 1920 x 1080 at 60, H.264 yuv420p, AAC,
  // scenes joined with straight cuts, no loudness pass, no music, no other formats). Choices arrive with the engine.
  // The film's shape (rw film format): 16:9 unless the film says otherwise.
  size: S("size", "Size", FORMATS[0].name, FORMATS.map((f) => f.name), "The film's shape. Landscape suits YouTube; vertical suits Shorts, TikTok and Reels; square and portrait suit feeds.", "export"),
  frames: S("frames", "Frames", "60 a second", ["60 a second"], "Motion graphics read smoothest at 60.", "export"),
  format: S("format", "Format", "H.264, MP4", ["H.264, MP4"], "Every platform takes H.264.", "export"),
  color: S("color", "Color", "4:2:0 8-bit", ["4:2:0 8-bit"], "The standard for H.264 players and every site.", "export"),
  loudness: S("loudness", "Loudness", "As voiced", ["As voiced"], "Reelwright does not adjust loudness yet; the narration plays at the level it was voiced.", "export"),
  also: S("also", "Also", "Nothing else", ["Nothing else"], "One film per make, in the shape chosen under Size.", "export"),
  look: S("look", "Look", "Navy stage", ["Navy stage"], "The house look for explainers.", "look"),
  cuts: S("cuts", "Cuts", "Cut", ["Cut"], "Scenes join with a straight cut in this release.", "look"),
  // Optional captions (rw film make --captions): off unless chosen, kept in the film's film.json.
  captions: S("captions", "Captions", "Off", ["Off", "Subtitle files (SRT and VTT)", "Burned in", "Both"], "Optional, and off unless you turn them on. They are lined up with the narration by the English speech recognizer built into Windows.", "look"),
  type: S("type", "Type", "Inter", ["Inter", "Segoe UI Variable", "IBM Plex Sans"], "Clear at small sizes.", "look"),
  music: S("music", "Music", "No music", ["No music"], "Music comes in a later release.", "mixer"),
  voiceLevel: S("voiceLevel", "Voice level", "82", [], "Narration sits on top.", "mixer"),
  musicLevel: S("musicLevel", "Music level", "46", [], "13 dB under the voice.", "mixer"),
  effectsLevel: S("effectsLevel", "Effects level", "58", [], "Effects stay under the music.", "mixer"),
});

/** Set a value by hand: it is pinned, and the studio leaves it alone. */
export function setByHand(id: string, value: string) {
  setSettings(id, { value, pinned: true });
  // The film's shape and captions are saved in the film itself.
  if (id === "size" || id === "captions") return void chooseLook(id, value);
  if (film.path) void pending.setSetting(film.path, id, value, true);
}
/** Release a pin: Auto chooses this value again. */
export function release(id: string) {
  setSettings(id, "pinned", false);
  // The film's shape and captions: off film.json's list of values set by hand, kept as they are (0.9.0).
  if (id === "size" || id === "captions") return void releaseLook(id);
  if (film.path) void pending.setSetting(film.path, id, settings[id].value, false);
}
export const pinnedIds = () => Object.values(settings).filter((s) => s.pinned).map((s) => s.id);

/** Auto's one-line readout: [text, the setting a click explains]. */
export function readout(): [string, string][] {
  const fps = settings.frames.value.split(" ")[0];
  const shape = formatByName(settings.size.value) ?? FORMATS[0];
  return [
    [`${shape.width}×${shape.height} · ${fps}`, "size"],
    [`${settings.format.value.split(",")[0]} ${settings.color.value}`, "format"],
    [settings.loudness.value.startsWith("-") ? `Loudness ${settings.loudness.value}` : "Loudness by hand", "loudness"],
    [`${settings.look.value.replace(" stage", "")} look`, "look"],
    [settings.music.value === "No music" ? "No music" : `Music: ${settings.music.value}`, "music"],
  ];
}

/** Manual's readout: what the user set, in words. */
export function pinnedWords(): string[] {
  return pinnedIds().map((id) => {
    const s = settings[id];
    if (id === "frames") return `${s.value.split(" ")[0]} frames a second`;
    if (id === "size") return ((f) => (f ? `${f.width}×${f.height}` : s.value))(formatByName(s.value));
    if (id === "captions") return `Captions: ${s.value.split(" (")[0].toLowerCase()}`;
    if (id.endsWith("Level")) return s.label;
    return s.value;
  });
}
