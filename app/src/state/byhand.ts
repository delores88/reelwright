// What the user set by hand (ARCHITECTURE D17): the film's chat sets every setting, and a value the
// user changes stays theirs until they let the AI set it again. Each timeline item's effects lists
// the paths the user set as `set_by_hand` (Finish keeps the same list in its edits). The paths are
// dotted and mirror the effects JSON (`color.gain`, `audio.cleanup`); an item's own fields start
// with `item.` (`item.speed`, `item.muted`). The list is sorted, and left out when it's empty.
//
// This module is the table of paths and plain helpers; state/pins.ts keeps the docks' view of it.
import { FORMATS, LOGS, type Edits } from "./finish";

export const BY_HAND = "set_by_hand";

/** Which of the selected clip's two halves a Look, Mixer or Fix path lives on. */
export type Part = "pic" | "snd";

export interface Spot {
  path: string;
  /** The control's name, as the dock shows it. */
  label: string;
  part: Part;
  /** The value, as the dock shows it ("" when a word would say nothing more than the name). */
  show: (v: unknown) => string;
  get: (e: Edits) => unknown;
  set: (e: Edits, v: unknown) => void;
  /** Finish only: a timeline clip keeps this elsewhere (its speed is the Edit inspector's). */
  finishOnly?: boolean;
}

const n = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);
const signed = (v: unknown) => `${n(v) > 0 ? "+" : ""}${Math.round(n(v) * 100)}`;
const pct = (v: unknown) => (n(v) > 0 ? `${Math.round(n(v) * 100)}%` : "Off");
const db = (v: unknown) => `${n(v) > 0 ? "+" : ""}${n(v).toFixed(1)} dB`;
const secs = (v: unknown) => `${Number(n(v).toFixed(2))} s`;
const none = () => "";

type Rec = Record<string, unknown>;
/** A spot at `path` on the edits object, reached by its keys. */
function at(path: string, label: string, part: Part, show: (v: unknown) => string, keys = path.split("."), extra: Partial<Spot> = {}): Spot {
  return {
    path,
    label,
    part,
    show,
    get: (e) => keys.reduce<unknown>((o, k) => (o as Rec | undefined)?.[k], e),
    set: (e, v) => {
      const o = keys.slice(0, -1).reduce<Rec>((o, k) => o[k] as Rec, e as unknown as Rec);
      o[keys[keys.length - 1]] = v;
    },
    ...extra,
  };
}

/** Every Look, Mixer and Fix control, by path. */
export const SPOTS: Spot[] = [
  at("exposure", "Exposure", "pic", (v) => `${n(v) > 0 ? "+" : ""}${n(v).toFixed(2)} EV`),
  at("contrast", "Contrast", "pic", signed),
  at("saturation", "Saturation", "pic", signed),
  at("warmth", "Warmth", "pic", signed),
  at("log", "Flat (log) footage", "pic", (v) => LOGS.find((l) => l.id === (v ?? null))?.label ?? String(v)),
  at("color.lift", "Shadows wheel", "pic", none),
  at("color.gamma", "Midtones wheel", "pic", none),
  at("color.gain", "Highlights wheel", "pic", none),
  at("color.curves.master", "All curve", "pic", none),
  at("color.curves.r", "Red curve", "pic", none),
  at("color.curves.g", "Green curve", "pic", none),
  at("color.curves.b", "Blue curve", "pic", none),
  at("color.shadows", "Shadows", "pic", signed),
  at("color.highlights", "Highlights", "pic", signed),
  at("color.temperature", "Temperature", "pic", signed),
  at("color.tint", "Tint", "pic", signed),
  at("color.sharpen", "Sharpen", "pic", pct),
  at("color.denoise", "Noise", "pic", pct),
  at("color.denoise_hq", "Cleaner and slower", "pic", (v) => (v ? "on" : "off")),
  at("color.lut", "LUT", "pic", (v) => (typeof v === "string" && v ? (v.split("/").pop() ?? v) : "None")),
  at("motion.stabilize", "Stabilize", "pic", pct),
  at("motion.blur", "Blur boxes", "pic", none),
  at("motion.speed", "Speed", "pic", (v) => `${n(v) || 1}x`, undefined, { finishOnly: true }),
  at("motion.smooth", "Smooth slow motion", "pic", (v) => (v ? "on" : "off"), undefined, { finishOnly: true }),
  // Finish's trim (0.9.0: in the clip's settings file, like the rest).
  at("start", "Trim In", "pic", (v) => (typeof v === "number" ? secs(v) : "the start"), undefined, { finishOnly: true }),
  at("end", "Trim Out", "pic", (v) => (typeof v === "number" ? secs(v) : "the end"), undefined, { finishOnly: true }),
  at("gain_db", "Volume", "snd", db),
  at("fade_in", "Fade in", "snd", secs),
  at("fade_out", "Fade out", "snd", secs),
  at("loudness", "Loudness", "snd", (v) => (typeof v === "number" ? `${v} LUFS` : "Keep as made")),
  at("audio.cleanup", "Clean up", "snd", pct),
  at("audio.highpass", "Low cut", "snd", (v) => (n(v) ? `Below ${n(v)} Hz` : "Off")),
  at("audio.low_db", "Low", "snd", db),
  at("audio.mid_db", "Mid", "snd", db),
  at("audio.high_db", "High", "snd", db),
  at("audio.compress", "Compress", "snd", pct),
  at("audio.deess", "De-ess", "snd", pct),
  // The Mixer's mute is the sound clip's own field.
  at("item.muted", "Mute", "snd", (v) => (v ? "on" : "off"), ["mute"]),
];

/** The Edit inspector's fields: an item's own keys. */
const ITEM_LABELS: Record<string, [string, (v: unknown) => string]> = {
  "item.speed": ["Speed", (v) => `${Math.round(n(v) * 100)}%`],
  "item.volume_db": ["Volume", (v) => `${n(v)} dB`],
  "item.muted": ["Mute", (v) => (v ? "on" : "off")],
  "item.text": ["Text", (v) => `“${String(v ?? "")}”`],
  "item.sub": ["Second line", (v) => (v ? `“${String(v)}”` : "empty")],
  "item.style": ["Style", (v) => ({ title: "Title", lower: "Lower third", text: "Text" })[String(v)] ?? String(v)],
  "item.pos": ["Place", (v) => String(v ?? "")],
  "item.anim": ["Animation", (v) => ({ none: "None", fade: "Fade", slide: "Slide" })[String(v)] ?? String(v)],
  "item.opacity": ["Opacity", (v) => `${Math.round(n(v) * 100)}%`],
  "item.x": ["Place (from the left)", (v) => (v == null ? "full frame" : `${Math.round(n(v))} px`)],
  "item.y": ["Place (from the top)", (v) => (v == null ? "full frame" : `${Math.round(n(v))} px`)],
  "item.w": ["Size (width)", (v) => (v == null ? "full frame" : `${Math.round(n(v))} px`)],
  "item.h": ["Size (height)", (v) => (v == null ? "full frame" : `${Math.round(n(v))} px`)],
  "item.duration": ["Length", secs],
  "item.out": ["End in the source", secs],
  "item.source": ["File", (v) => String(v ?? "").split(/[/\u005c]/).pop() ?? ""],
};

/** Finish's own values outside its edits (state/finish.ts keeps them beside): what it saves as, and its layers. */
export const FINISH_OWN: Record<string, [string, (v: unknown) => string]> = {
  format: ["Save as", (v) => FORMATS.find((f) => f.id === v)?.label ?? String(v ?? "")],
  layers: ["Layers", (v) => `${Array.isArray(v) ? v.length : 0} over the clip`],
};

const BY_PATH = new Map(SPOTS.map((s) => [s.path, s]));
export const spot = (path: string): Spot | undefined => BY_PATH.get(path);

/** A path's name and value in the dock's words, for the pin's menu and the kept note. */
export function describe(path: string, value?: unknown): { label: string; shown: string } {
  const s = BY_PATH.get(path);
  if (s) return { label: s.label, shown: value === undefined ? "" : s.show(value) };
  const it = ITEM_LABELS[path] ?? FINISH_OWN[path];
  if (it) return { label: it[0], shown: value === undefined ? "" : it[1](value) };
  const last = path.split(".").pop() ?? path;
  return { label: last.charAt(0).toUpperCase() + last.slice(1).replace(/_/g, " "), shown: value === undefined ? "" : String(value) };
}

/** JSON with sorted keys, so two values compare by content. */
const key = (v: unknown) =>
  JSON.stringify(v ?? null, (_k, x) => (x && typeof x === "object" && !Array.isArray(x) ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, (x as Rec)[k]])) : x));

/**
 * The Look, Mixer and Fix paths whose values differ between two sets of edits. `edit`: only what a
 * timeline clip keeps (not Finish's speed).
 */
export function changedPaths(a: Edits, b: Edits, scope: "edit" | "finish" = "finish"): string[] {
  return SPOTS.filter((s) => (scope === "finish" || !s.finishOnly) && key(s.get(a)) !== key(s.get(b))).map((s) => s.path);
}

/** The paths an item (or Finish's edits) lists as set by hand. */
export function handOf(fx: unknown): string[] {
  const l = fx && typeof fx === "object" ? (fx as Rec)[BY_HAND] : null;
  return Array.isArray(l) ? l.filter((p): p is string => typeof p === "string") : [];
}

/** The list with `add` put in and `drop` taken out: sorted, unique. */
export function merged(list: string[], add: string[], drop: string[] = []): string[] {
  const out = new Set(list);
  for (const p of add) out.add(p);
  for (const p of drop) out.delete(p);
  return [...out].sort();
}

/** An effects object with its hand-set list changed (the key left out when the list is empty). */
export function withHand(fx: Rec, add: string[], drop: string[] = []): Rec {
  const list = merged(handOf(fx), add, drop);
  const out = { ...fx };
  if (list.length) out[BY_HAND] = list;
  else delete out[BY_HAND];
  return out;
}

/** "Kept your Clean up at 100% and Exposure at +0.40 EV": one quiet line for the values the app kept. */
export function keptWords(kept: { field: string; value: unknown }[]): string {
  const parts = kept.map((k) => {
    const d = describe(k.field, k.value);
    return d.shown ? `${d.label} at ${d.shown}` : d.label;
  });
  const uniq = [...new Set(parts)];
  if (!uniq.length) return "";
  const list = uniq.length === 1 ? uniq[0] : `${uniq.slice(0, -1).join(", ")} and ${uniq[uniq.length - 1]}`;
  return `Kept your ${list}`;
}

/**
 * "Speed at 50% and Clean up at 100%": the values named, each with how it shows in the docks. With
 * "was", a value the write changed says what it was ("Clean up (was 100%)"); one it left as it was
 * is named alone.
 */
function listed(ks: { field: string; value: unknown; changed?: boolean }[], with_: "at" | "was"): string {
  const parts = [
    ...new Set(
      ks.map((k) => {
        const d = describe(k.field, k.value);
        if (!d.shown || (with_ === "was" && k.changed === false)) return d.label;
        return with_ === "at" ? `${d.label} at ${d.shown}` : `${d.label} (was ${d.shown})`;
      }),
    ),
  ];
  return parts.length <= 1 ? (parts[0] ?? "") : `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`;
}

/**
 * Values set by hand that the chat changed and the app couldn't put back, because the edit wouldn't
 * work with them (the engine's reason, naming clips as the docks do), one sentence per reason:
 * "Couldn't put back your Speed at 50%: On track V1, B.mov at 00:00:03:00 overlaps A.mov at
 * 00:00:00:00 by 1.00 s; … Edit > Undo takes back the chat's change."
 */
export function notKeptWords(ks: { field: string; value: unknown; why: string }[]): string {
  if (!ks.length) return "";
  const byWhy = new Map<string, typeof ks>();
  for (const k of ks) byWhy.set(k.why.trim(), [...(byWhy.get(k.why.trim()) ?? []), k]);
  const said = [...byWhy].map(([why, l]) => `Couldn't put back your ${listed(l, "at")}: ${why}${/[.!?]$/.test(why) ? "" : "."}`);
  return `${said.join(" ")} Edit > Undo takes back the chat's change.`;
}

/**
 * Paths set by hand that the chat's write took off the list: from now on the chat sets them. The
 * user may have asked for that; or the chat rewrote the edit without the list, or wrote from what it
 * read before the user's change, which look the same. "The chat took over your Clean up (was 100%)", or
 * "your Clean up" when the write left the value as it was.
 */
export function releasedWords(rs: { field: string; value: unknown; changed?: boolean }[]): string {
  if (!rs.length) return "";
  return `The chat took over your ${listed(rs, "was")}. Edit > Undo takes back its change.`;
}

/**
 * Items with values set by hand that a chat write took away: "The chat removed or replaced 2 clips
 * and a title you'd adjusted by hand. Edit > Undo takes back its change." The watcher can't tell a
 * deletion from a replacement or a renamed item (an id it knew is gone), so it says both; it doesn't
 * match items by source and time, which could carry the user's values onto a clip the chat meant to
 * replace. Undo takes back the chat's whole write.
 */
export function removedWords(gone: { kind: string }[]): string {
  if (!gone.length) return "";
  const count = new Map<string, number>();
  for (const g of gone) count.set(g.kind, (count.get(g.kind) ?? 0) + 1);
  const parts = [...count].map(([kind, n]) => {
    const word = kind === "image" ? "picture" : kind;
    return n === 1 ? `a ${word}` : `${n} ${word}s`;
  });
  const list = parts.length === 1 ? parts[0] : `${parts.slice(0, -1).join(", ")} and ${parts[parts.length - 1]}`;
  return `The chat removed or replaced ${list} you'd adjusted by hand. Edit > Undo takes back its change.`;
}
