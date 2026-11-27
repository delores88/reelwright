// Post text per destination (0.2): which parts to draft for each selected
// destination, the drafts from the film's own writer session (rw film
// post-text), edited by the user, and what each platform's post allows. The
// drafts feed the Publish dock's review cards and exports; nothing is posted
// until the user's Publish click on a card.
import { createRoot, createEffect, on } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { asError, type BridgeError } from "../bridge";
import { film02, type PostDraft, type PostField, type PostLimit } from "../engine/film02";
import type { Platform } from "../engine/slice4";
import { film } from "./film";

export interface Draft {
  title: string;
  /** The post body: description, chapter times, hashtags and the music credits, as the engine assembled it, then as edited. */
  text: string;
  /** SEO tags, comma separated (YouTube and Vimeo keep these apart from the post). */
  tags: string;
  /** The verified subtitle file for this destination (VTT for Vimeo, SRT elsewhere). */
  captions: { path: string; sha256: string } | null;
  credits: string[];
  /** The text as written, so the engine's overflow note is shown only until it is edited. */
  written: string;
}
interface PostState {
  /** The film the drafts are for; another film drops them. */
  film: string | null;
  fields: Partial<Record<Platform, PostField[]>>;
  drafts: Partial<Record<Platform, Draft>>;
  warnings: Partial<Record<Platform, string[]>>;
  /** Each destination's limit as the engine reported it with the drafts (0.2.1). */
  limits: Partial<Record<Platform, Limit>>;
  busy: boolean;
  error: BridgeError | null;
}

/** What each platform's post usually needs: the starting toggles. */
export const DEFAULT_FIELDS: Record<Platform, PostField[]> = {
  youtube: ["title", "description", "tags", "chapters"],
  linkedin: ["description", "hashtags"],
  tiktok: ["description", "hashtags"],
  instagram: ["description", "hashtags"],
  x: ["description", "hashtags"],
  facebook: ["title", "description"],
  vimeo: ["title", "description", "tags"],
};
export const FIELD_NAMES: [PostField, string][] = [
  ["title", "Title"],
  ["description", "Post text"],
  ["hashtags", "Hashtags"],
  ["tags", "SEO tags"],
  ["chapters", "Chapters"],
  ["captions", "Captions file"],
];

export const [post, setPost] = createStore<PostState>({ film: null, fields: {}, drafts: {}, warnings: {}, limits: {}, busy: false, error: null });

// Another film opened: its drafts were for the one before.
createRoot(() => createEffect(on(() => film.path, (now) => void (now !== post.film && setPost({ film: now ?? null, drafts: {}, warnings: {}, limits: {}, error: null, busy: false })))));

export const fieldsOf = (p: Platform): PostField[] => post.fields[p] ?? DEFAULT_FIELDS[p];
export function toggleField(p: Platform, f: PostField) {
  const now = fieldsOf(p);
  setPost("fields", p, now.includes(f) ? now.filter((x) => x !== f) : [...now, f]);
}
/** The open film's draft for a destination, when there is one. */
export const draftFor = (p: Platform): Draft | undefined => (post.film === film.path ? post.drafts[p] : undefined);

type Unit = "bytes" | "chars" | "utf16" | "x";
/** A destination's post limit: `max` null is no fixed limit. `from` says whether the engine reported it with the drafts. */
export interface Limit {
  max: number | null;
  unit: Unit;
  words: string;
  estimated: boolean;
  from: "engine" | "fallback";
  /** The engine's own count of the draft as written (it stands until the text is edited). */
  used?: number;
}
/** Where the engine's reply carries a destination's post limit (Codex's 0.2.1 shape). This is the one line to change if the shape moves. */
const replyLimit = (d: PostDraft | undefined): PostLimit | null | undefined => d?.limits?.post_text;

/** The engine's limit, in the units the live count uses; undefined when the reply has none. */
export function fromReply(raw: PostLimit | null | undefined): Limit | undefined {
  if (!raw || typeof raw !== "object" || typeof raw.unit !== "string") return undefined;
  const u = raw.unit.toLowerCase();
  const unit: Unit = u.includes("byte") ? "bytes" : u.includes("16") ? "utf16" : u.includes("weight") || u === "x" ? "x" : "chars";
  const words = { bytes: "UTF-8 bytes", utf16: "UTF-16 units", x: "weighted characters", chars: "characters" }[unit];
  const max = typeof raw.max === "number" && raw.max > 0 ? raw.max : null;
  return { max, unit, words: raw.estimated ? `estimated ${words}` : words, estimated: !!raw.estimated, from: "engine", used: typeof raw.used === "number" ? raw.used : undefined };
}

/**
 * The fallback, used only when the reply carries no limit (an engine older
 * than 0.2.1): each platform's post limit as rw-core checks it (crates/rw-core/src/post.rs BodyLimit).
 */
export const LIMITS: Partial<Record<Platform, { max: number; unit: Unit; words: string }>> = {
  youtube: { max: 5000, unit: "bytes", words: "UTF-8 bytes" },
  linkedin: { max: 3000, unit: "chars", words: "characters" },
  instagram: { max: 2200, unit: "chars", words: "characters" },
  tiktok: { max: 2200, unit: "utf16", words: "UTF-16 units" },
  x: { max: 280, unit: "x", words: "estimated weighted characters" },
  vimeo: { max: 5000, unit: "chars", words: "characters" },
};
export const TITLE_MAX = 100;

/** The limit the count shows: the engine's, else the fallback; undefined when neither knows one. */
export function limitOf(p: Platform): Limit | undefined {
  const engine = post.film === film.path ? post.limits[p] : undefined;
  if (engine) return engine;
  const f = LIMITS[p];
  return f ? { ...f, estimated: f.unit === "x", from: "fallback" } : undefined;
}

/** X's weighting as rw-core estimates it: links count 23, most scripts 1, wide characters 2. */
function xWeight(text: string): number {
  let n = 0;
  for (const piece of text.match(/[^\s]*\s|[^\s]+$/g) ?? []) {
    const word = piece.trimEnd();
    const space = Array.from(piece).length - Array.from(word).length;
    const weight = /^https?:\/\//.test(word)
      ? 23
      : Array.from(word).reduce((a, c) => {
          const cp = c.codePointAt(0)!;
          return a + (cp <= 0x10ff || (cp >= 0x2000 && cp <= 0x200d) || (cp >= 0x2010 && cp <= 0x201f) || (cp >= 0x2032 && cp <= 0x2037) ? 1 : 2);
        }, 0);
    n += weight + space;
  }
  return n;
}
export function used(p: Platform, text: string): number {
  const unit = limitOf(p)?.unit ?? "chars";
  if (unit === "bytes") return new TextEncoder().encode(text).length;
  if (unit === "utf16") return text.length;
  if (unit === "x") return xWeight(text);
  return Array.from(text).length;
}

/** Draft the chosen parts for every selected destination (one writer turn; captions only need the subtitle files). */
export async function writePostText(selected: Platform[]) {
  const path = film.path;
  if (!path || post.busy) return;
  const destinations: Partial<Record<Platform, PostField[]>> = {};
  for (const p of selected) if (fieldsOf(p).length) destinations[p] = [...fieldsOf(p)];
  if (!Object.keys(destinations).length) return setPost("error", { kind: "refused", title: "Nothing to write", detail: "Every part is turned off for the selected destinations.", fix: "Turn on at least one part, then write the post text." });
  setPost({ busy: true, error: null, film: path });
  try {
    const reply = await film02.postText(path, destinations);
    if (film.path !== path) return;
    setPost(
      produce((s) => {
        for (const [p, d] of Object.entries(reply.destinations) as [Platform, NonNullable<(typeof reply.destinations)[Platform]>][]) {
          s.drafts[p] = { title: d.title ?? "", text: d.post_text ?? "", tags: (d.tags ?? []).join(", "), captions: d.captions ?? null, credits: [...(d.credits ?? [])], written: d.post_text ?? "" };
          const limit = fromReply(replyLimit(d));
          if (limit) s.limits[p] = limit;
          else delete s.limits[p];
        }
        s.warnings = { ...reply.warnings };
      }),
    );
  } catch (reason) {
    if (film.path === path) setPost("error", asError(reason));
  } finally {
    setPost("busy", false);
  }
}
export const editDraft = (p: Platform, change: Partial<Pick<Draft, "title" | "text" | "tags">>) => setPost("drafts", p, (d) => (d ? { ...d, ...change } : d));
export const clearDrafts = () => setPost({ drafts: {}, warnings: {}, error: null });
