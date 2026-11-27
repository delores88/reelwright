// The tool tray's standing preferences (0.3): shape, captions, "use my brand",
// music mood and pace. Set once by a click in the tray or by saying so in chat
// ("Always make them vertical"), kept per Library by the host
// (rw_studio::tray), and put at the top of every request to the writer and the
// Director as a short preamble. The conversation stays the tool: nothing here
// changes a film by itself.
import { createStore } from "solid-js/store";
import { assets as api, type TrayPrefs } from "../engine/assets";

export const NO_PREFS: TrayPrefs = { shape: null, captions: null, brand: null, music: null, pace: null };
export const [prefs, setPrefs] = createStore<TrayPrefs>({ ...NO_PREFS });

export const SHAPES: [NonNullable<TrayPrefs["shape"]>, string][] = [
  ["landscape", "Landscape 16:9"],
  ["vertical", "Vertical 9:16"],
  ["square", "Square 1:1"],
  ["portrait", "Portrait 4:5"],
];
export const CAPTIONS: [NonNullable<TrayPrefs["captions"]>, string][] = [
  ["off", "No captions"],
  ["files", "Subtitle files"],
  ["burned", "Burned in"],
  ["both", "Burned in and files"],
];
export const PACES: [NonNullable<TrayPrefs["pace"]>, string][] = [
  ["relaxed", "Relaxed"],
  ["steady", "Steady"],
  ["brisk", "Brisk"],
];
export const MOODS = ["Calm", "Upbeat", "Cinematic", "Warm acoustic", "No music"];

const label = <T extends string>(list: [T, string][], v: T | null) => list.find(([k]) => k === v)?.[1] ?? "";

/** Each set preference in plain words, as the tray shows it. */
export function prefChips(p: TrayPrefs = prefs): { key: keyof TrayPrefs; text: string }[] {
  const out: { key: keyof TrayPrefs; text: string }[] = [];
  if (p.shape) out.push({ key: "shape", text: label(SHAPES, p.shape) });
  if (p.captions) out.push({ key: "captions", text: p.captions === "off" ? "No captions" : `Captions: ${label(CAPTIONS, p.captions).toLowerCase()}` });
  if (p.brand != null) out.push({ key: "brand", text: p.brand ? "Use my brand" : "No brand" });
  if (p.music) out.push({ key: "music", text: /^no music$/i.test(p.music) ? "No music" : `Music: ${p.music}` });
  if (p.pace) out.push({ key: "pace", text: `${label(PACES, p.pace)} pace` });
  return out;
}

/** The first words of every preamble; how a stored request is recognized to show it without it. */
export const PREAMBLE_HEAD = "Standing preferences from the tool tray";

/** The short preamble for the top of a request, or "" when nothing is set. */
export function preamble(p: TrayPrefs = prefs): string {
  const parts: string[] = [];
  if (p.shape) parts.push(`shape ${label(SHAPES, p.shape).toLowerCase()}`);
  if (p.captions) parts.push(p.captions === "off" ? "no captions" : `captions ${label(CAPTIONS, p.captions).toLowerCase()}`);
  if (p.brand != null) parts.push(p.brand ? "use the brand saved in this Library" : "no brand");
  if (p.music) parts.push(/^no music$/i.test(p.music) ? "no music" : `music mood: ${p.music}`);
  if (p.pace) parts.push(`${p.pace} pace`);
  return parts.length ? `${PREAMBLE_HEAD} (follow them unless this message says otherwise): ${parts.join("; ")}.` : "";
}
export function withPreamble(body: string): string {
  const head = preamble();
  return head ? `${head}\n\n${body}` : body;
}
/** A request as the user typed it, without the preamble the app put on top. */
export function stripPreamble(text: string): string {
  return text.startsWith(PREAMBLE_HEAD) ? text.replace(/^[^\n]*\n\n/, "") : text;
}

export async function loadPrefs() {
  try {
    setPrefs({ ...NO_PREFS, ...(await api.prefs()) });
  } catch {
    // None set; the tray still works and saves on the next choice.
  }
}
/** Save the whole set; the stored set (as the host checked it) comes back. Throws the host's card. */
export async function savePrefs(next: TrayPrefs) {
  setPrefs({ ...NO_PREFS, ...(await api.prefs({ ...NO_PREFS, ...next })) });
}
export const setPref = <K extends keyof TrayPrefs>(key: K, value: TrayPrefs[K]) => savePrefs({ ...prefs, [key]: value });

/**
 * A chat message that only sets standing preferences ("Always make them vertical, brisk pace",
 * "From now on burn in captions and use my brand", "Forget my standing preferences"): the
 * preferences it sets, "clear", or null when it is anything else (it is then sent as usual).
 */
export function parseStanding(text: string): Partial<TrayPrefs> | "clear" | null {
  const t = text.trim();
  if (/^(forget|clear|reset|drop)\s+(all\s+)?(my\s+)?(standing\s+)?preferences\.?$/i.test(t)) return "clear";
  const m = /^(?:always|from now on|by default)[,:]?\s+(.+?)\.?$/is.exec(t);
  if (!m) return null;
  const out: Partial<TrayPrefs> = {};
  for (let c of m[1].split(/\s*(?:,|;|\band\b)\s*/i).filter(Boolean)) {
    c = c.toLowerCase().replace(/^(?:please\s+)?(?:make|keep|use|give|set)\s+(?:it|them|the films?|films|my films|everything)?\s*/, (s) => (/\buse\b/.test(s) ? "use " : "")).trim();
    if (/caption|subtitle/.test(c)) {
      out.captions = /\b(no|off|without|skip)\b/.test(c) ? "off" : /\bboth\b/.test(c) ? "both" : /\b(files?|srt|vtt)\b/.test(c) && !/burn/.test(c) ? "files" : "burned";
    } else if (/\bbrand\b/.test(c)) {
      out.brand = !/\b(no|without|don't|do not|skip)\b/.test(c);
    } else if (/\bmusic\b/.test(c)) {
      const mood = /^no music$|^without music$/.test(c) ? "No music" : c.replace(/^(?:use\s+)?(?:music[:\s]+)?/, "").replace(/\s*music$/, "").trim();
      if (!mood || mood.length > 60) return null;
      out.music = mood === "No music" ? mood : mood.charAt(0).toUpperCase() + mood.slice(1);
    } else if (/^(vertical|9:16|shorts|reels|tiktok)\b|^(vertical|portrait|square|landscape|widescreen)( films?| videos?)?$/.test(c) || /\b(9:16|16:9|1:1|4:5)\b/.test(c)) {
      out.shape = /vertical|9:16|shorts|reels|tiktok/.test(c) ? "vertical" : /square|1:1/.test(c) ? "square" : /portrait|4:5/.test(c) ? "portrait" : "landscape";
    } else if (/^(relaxed|slow|unhurried|steady|medium|moderate|brisk|fast|quick|snappy|punchy)( pace| pacing| paced)?$|^(pace|pacing)[:\s]/.test(c)) {
      out.pace = /relaxed|slow|unhurried/.test(c) ? "relaxed" : /steady|medium|moderate/.test(c) ? "steady" : "brisk";
    } else {
      return null;
    }
  }
  return Object.keys(out).length ? out : null;
}
