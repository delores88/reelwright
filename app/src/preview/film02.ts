// The browser preview's answers for 0.2's film choices (app/src-tauri/src/film02.rs):
// the film's shape and captions, the subtitle files a captioned make writes, and
// post drafts shaped like `rw film post-text`'s reply (crates/rw-core/src/post.rs).
//
// URL switches: ?captions=export (the sample film was made with subtitle files),
// ?captions=stale (its narration changed after they were made),
// ?captions=align-fail (a captioned make cannot line the captions up),
// ?post=nowriter (the film has no writer session to draft in).
import type { FilmDetails, JobView } from "../engine";
import type { Approval, AspectRatio, CaptionsChoice, FilmLook, PostDraft, PostField } from "../engine/film02";
import type { Platform } from "../engine/slice4";

const SIZES: Record<AspectRatio, [number, number]> = { "16:9": [1920, 1080], "9:16": [1080, 1920], "1:1": [1080, 1080], "4:5": [1080, 1350] };
const q = () => new URLSearchParams(location.search);
interface Film {
  ratio: AspectRatio;
  captions: CaptionsChoice;
  /** Subtitle files written by the last captioned make. */
  files: boolean;
  /** film.json's set_by_hand (0.9.0); null for a film from before the list. */
  hand: string[] | null;
  /** film.json's ai_sets_new_clips. */
  ai: boolean;
}
const FILM_KEYS = ["aspect_ratio", "ai_sets_new_clips", "captions", "approval"];
/**
 * Each film's review (0.9.2): film.json's approval, approval_note and approval_log. Kept in the page's
 * storage, as film.json is on disk, so a reload (a restart) reads it back.
 */
interface Review {
  approval: Approval | "";
  note: string;
  log: { approval: Approval; note: string; at_ms: number; by: "you" | "chat" }[];
}
const REVIEWS = "rw.preview.film-reviews";
const reviews: Record<string, Review> = (() => {
  try {
    return JSON.parse(localStorage.getItem(REVIEWS) ?? "{}");
  } catch {
    return {};
  }
})();
const reviewOf = (path: string): Review => (reviews[path] ??= { approval: "", note: "", log: [] });
const saveReviews = () => {
  try {
    localStorage.setItem(REVIEWS, JSON.stringify(reviews));
  } catch {
    // kept for this page
  }
};
/** What the Library's scan reads from a film's film.json about its review. */
export const approvalOf = (path: string) => {
  const r = reviews[path];
  return r?.approval ? { approval: r.approval, approval_note: r.approval === "changes" ? r.note : null, approval_ms: whenOf(r) || null } : { approval: null, approval_note: null, approval_ms: null };
};
/** rw_studio::film02::approval_of: when the review was made, as the log's last line says it (0 when that line is of another review). */
const whenOf = (r: Review) => {
  const last = r.log[r.log.length - 1];
  return r.approval && last && last.approval === r.approval ? last.at_ms : 0;
};
/** rw_studio::film02::hand_of: the list, or (no list) the choices that aren't the default. */
const handOf = (f: Film) => [...new Set(f.hand ?? [...(f.ratio !== "16:9" ? ["aspect_ratio"] : []), ...(f.captions !== "off" ? ["captions"] : [])])].sort();
const films = new Map<string, Film>();
function of(path: string): Film {
  let f = films.get(path);
  if (!f) {
    const sample = path.endsWith("Shelf Reset Basics");
    const made = sample && (q().get("captions") === "export" || q().get("captions") === "stale");
    f = { ratio: "16:9", captions: made ? "export" : "off", files: made, hand: null, ai: q().get("aiclips") !== "off" };
    films.set(path, f);
  }
  return f;
}
function look(path: string): FilmLook {
  const f = of(path);
  const [width, height] = SIZES[f.ratio];
  const out = `${path}\\out\\captions`;
  const r = reviewOf(path);
  return { aspect_ratio: f.ratio, width, height, captions: f.captions, subtitles: f.files ? [{ kind: "srt", path: `${out}.srt`, bytes: 4182 }, { kind: "vtt", path: `${out}.vtt`, bytes: 4207 }] : [], set_by_hand: handOf(f) as FilmLook["set_by_hand"], hand_listed: f.hand !== null, ai_sets_new_clips: f.ai, approval: r.approval, approval_note: r.approval === "changes" ? r.note : "", approval_ms: whenOf(r) };
}

/** For the headless checks (via window.__rwPreview): film.json as the chat would change it, and as it is. */
export const hooks = {
  /** The film's chat writes film.json: `values` by their names there (`set_by_hand` too, if given). */
  chatWritesFilm: (path: string, values: { aspect_ratio?: AspectRatio; captions?: CaptionsChoice; ai_sets_new_clips?: boolean; approval?: Approval | ""; approval_note?: string; set_by_hand?: string[] | null }) => {
    const f = of(path);
    if (values.approval !== undefined) {
      const r = reviewOf(path);
      r.approval = values.approval;
      r.note = values.approval_note ?? "";
      saveReviews();
    }
    if (values.aspect_ratio) f.ratio = values.aspect_ratio;
    if (values.captions) f.captions = values.captions;
    if (typeof values.ai_sets_new_clips === "boolean") f.ai = values.ai_sets_new_clips;
    // null: the chat's write left the list out.
    if (values.set_by_hand !== undefined) f.hand = values.set_by_hand && [...values.set_by_hand];
    return look(path);
  },
  filmJson: (path: string) => look(path),
  /** film.json's approval_log: every review the film had. */
  approvalLog: (path: string) => structuredClone(reviewOf(path).log),
};
const refuse = (title: string, detail: string, fix: string) => ({ kind: "refused", title, detail, fix });

/** What the checks read back: every make's captions choice, as the app sent it. */
const w = window as unknown as { __rwMakes?: { path: string; captions: unknown }[]; __rwPostText?: unknown[] };

/** The Library's Exports for a film: its exports plus the subtitle files a captioned make wrote. */
export function withSubtitles(path: string, d: FilmDetails): FilmDetails {
  const l = look(path);
  return { ...d, exports: [...d.exports, ...l.subtitles.map((s) => ({ name: s.kind === "vtt" ? "Subtitles (VTT)" : "Subtitles (SRT)", path: s.path, bytes: s.bytes, modified_ms: Date.now() - 3_600_000 }))] };
}

const CREDIT = "Music: “Morning Shift” (CC BY 4.0) https://openverse.org/audio/5d1e2c";
/** The engine's own limits (post.rs BodyLimit), to say overflows as the engine does. */
const BODY: Partial<Record<Platform, [number, string]>> = { youtube: [5000, "UTF-8 bytes"], linkedin: [3000, "characters"], instagram: [2200, "characters"], tiktok: [2200, "UTF-16 units"], x: [280, "estimated weighted characters"], vimeo: [5000, "characters"] };
const DESCRIBE: Record<Platform, string> = {
  youtube: "Why the busiest shop runs out first, and the two-minute count that stops it: what to count, when to order, and how to tell a slow week from an empty shelf.",
  linkedin: "Stock-outs start in the busiest stores. A short walk-through of the count-first routine that keeps the shelf full without over-ordering.",
  tiktok: "The busiest shop runs out first. Here is the two-minute fix.",
  instagram: "Busy shelf, empty shelf. The count that keeps them full.",
  x: "The busiest shop runs out first because it sells through its safety stock before anyone counts. Count first, then order: a two-minute routine that tells a slow week from an empty shelf, every day, before the rush starts.",
  facebook: "Ever wonder why the busiest shop is always out of the thing you came for? This short film shows the count that fixes it.",
  vimeo: "A short explainer on stock-outs in busy stores and the count-first routine that prevents them.",
};
function draft(path: string, p: Platform, fields: PostField[]): PostDraft {
  const name = path.split("\\").pop() ?? "The film";
  const d: PostDraft = { post_text: "", credits: path.endsWith("Shelf Reset Basics") ? [CREDIT] : [] };
  if (fields.includes("title")) d.title = `${name}: the count that keeps the shelf full`;
  if (fields.includes("description")) d.description = DESCRIBE[p];
  if (fields.includes("hashtags")) d.hashtags = ["#Retail", "#Inventory", "#StoreOps"];
  if (fields.includes("tags")) d.tags = ["inventory", "stock-outs", "store operations", "replenishment"];
  if (fields.includes("chapters")) d.chapters = [{ seconds: 0, label: "The busiest shop" }, { seconds: 14, label: "Count first" }, { seconds: 38, label: "Then order" }];
  if (fields.includes("captions")) d.captions = { path: `out/captions.${p === "vimeo" ? "vtt" : "srt"}`, sha256: "9b1f0c2e7a4d5be18c37f2a90d6e4b15c8a3f7e2d1b0c9a8f7e6d5c4b3a29180" };
  const body = [d.description, d.chapters?.map((c) => `${Math.floor(c.seconds / 60)}:${String(c.seconds % 60).padStart(2, "0")} ${c.label}`).join("\n"), d.hashtags?.join(" "), d.credits.join("\n")].filter((x) => x);
  d.post_text = body.join("\n\n");
  return d;
}

export async function answer(cmd: string, args: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case "film_look":
      return look(String(args.path));
    case "film_format_set": {
      const ratio = String(args.aspectRatio) as AspectRatio;
      if (!SIZES[ratio]) throw refuse("That choice is not offered", `"${ratio}" is not one of the film shapes (16:9, 9:16, 1:1 or 4:5).`, "Choose one of the options shown, then try again.");
      of(String(args.path)).ratio = ratio;
      return look(String(args.path));
    }
    case "film_approval_set": {
      // rw_studio::film02::set_approval.
      const path = String(args.path);
      const approval = String(args.approval) as Approval;
      const note = approval === "changes" ? String(args.note ?? "").trim() : "";
      if (approval !== "approved" && approval !== "changes") throw refuse("That choice is not offered", `"${approval}" isn't a review: approved or changes.`, "Choose one of the options shown, then try again.");
      if (approval === "changes" && !note) throw refuse("Say what needs changing", "A film marked Needs changes takes a note of what to change.", "Write the note, then mark it again.");
      const r = reviewOf(path);
      Object.assign(r, { approval, note });
      r.log.push({ approval, note, at_ms: Date.now(), by: "you" });
      saveReviews();
      const f = of(path);
      f.hand = [...new Set([...handOf(f), "approval"])].sort();
      return look(path);
    }
    case "film_settings_set": {
      const f = of(String(args.path));
      const changes = (args.changes ?? {}) as Record<string, unknown>;
      for (const [k, v] of Object.entries(changes)) {
        if (k === "captions" && ["off", "export", "burn-in", "both"].includes(String(v))) continue;
        if (k === "ai_sets_new_clips" && typeof v === "boolean") continue;
        if (k === "approval" && ["", "approved", "changes"].includes(String(v))) continue;
        if (k === "approval_note" && typeof v === "string") continue;
        throw refuse("That choice is not offered", `"${k}" isn't one of the film's settings.`, "Choose one of the options shown, then try again.");
      }
      const add = (args.add as string[]) ?? [];
      const drop = (args.drop as string[]) ?? [];
      if ([...add, ...drop].some((k) => !FILM_KEYS.includes(k))) throw refuse("That choice is not offered", "That isn't one of the film's settings.", "Choose one of the options shown, then try again.");
      if (typeof changes.captions === "string") f.captions = changes.captions as CaptionsChoice;
      if (typeof changes.ai_sets_new_clips === "boolean") f.ai = changes.ai_sets_new_clips;
      if (typeof changes.approval === "string") {
        Object.assign(reviewOf(String(args.path)), { approval: changes.approval, note: String(changes.approval_note ?? "") });
        saveReviews();
      }
      f.hand = [...new Set([...handOf(f), ...add])].filter((k) => !drop.includes(k)).sort();
      return look(String(args.path));
    }
    case "film_captions_set": {
      const c = String(args.captions) as CaptionsChoice;
      if (!["off", "export", "burn-in", "both"].includes(c)) throw refuse("That choice is not offered", `"${c}" is not a captions choice.`, "Choose one of the options shown, then try again.");
      of(String(args.path)).captions = c;
      return look(String(args.path));
    }
    case "film_make": {
      // Recorded for the checks; install.ts simulates the make itself.
      const path = String(args.path);
      (w.__rwMakes ??= []).push({ path, captions: args.captions ?? null });
      const f = of(path);
      if (typeof args.captions === "string") f.captions = args.captions as CaptionsChoice;
      if (f.captions !== "off" && q().get("captions") === "align-fail") {
        const now = Date.now();
        return {
          id: `make-preview-${now}`, film: path, film_name: path.split("\\").pop() ?? "", kind: "make", provider: "claude", review: "skip", state: "failed", stage: "finished", text: "The captions could not be lined up with the narration",
          fraction: 1, started_ms: now, updated_ms: now, finish_ms: null, finished_ms: now, seconds: 41, scenes: [], lines_total: 0, lines_done: 0, takes_voiced: 0, takes_reused: 0,
          rendered: [], skipped: [], device: null, tokens: null, output: null, duration: null, stage_seconds: {}, question: null, sign_in: null, log: null, model: null, effort: null, attachments: [],
          error: { kind: "captions", title: "The captions could not be lined up with the narration", detail: "Reelwright lines captions up with the English speech recognizer built into Windows, and it could not match this narration.", fix: "Make the film again, or set Captions to Off to make it without them." },
        } as unknown as JobView;
      }
      if (f.captions === "export" || f.captions === "both") f.files = true;
      return undefined;
    }
    case "film_post_text": {
      const path = String(args.path);
      const asked = (args.destinations ?? {}) as Partial<Record<Platform, PostField[]>>;
      (w.__rwPostText ??= []).push(structuredClone(asked));
      await new Promise((r) => setTimeout(r, 250));
      const wantsText = Object.values(asked).some((fs) => fs?.some((f) => f !== "captions"));
      if (wantsText && q().get("post") === "nowriter")
        throw { kind: "post", title: "There is no writer to ask for this film", detail: "Post text comes from the session that wrote this film's script, and this film has none Reelwright can go back to.", fix: "Write the post text yourself in the boxes, or turn on only Captions." };
      if (Object.values(asked).some((fs) => fs?.includes("captions"))) {
        if (q().get("captions") === "stale")
          throw { kind: "captions", title: "The captions are out of date", detail: "The narration changed after the captions were lined up with it.", fix: "Make the film again with captions on; it lines them up with the new narration." };
        if (!of(path).files)
          throw { kind: "captions", title: "There are no subtitle files yet", detail: "This film has not been made with subtitle files.", fix: "Choose Subtitle files or Both for Captions in the Look dock, then make the film again." };
      }
      const destinations: Partial<Record<Platform, PostDraft>> = {};
      const warnings: Partial<Record<Platform, string[]>> = {};
      for (const [p, fs] of Object.entries(asked) as [Platform, PostField[]][]) {
        const d = draft(path, p, fs);
        destinations[p] = d;
        const limit = BODY[p];
        // X counts links as 23 and most characters as 1 (post.rs); the sample's text has one link.
        const n = p === "x" ? Array.from(d.post_text.replace(/https?:\/\/\S+/g, "x".repeat(23))).length : p === "youtube" ? new TextEncoder().encode(d.post_text).length : p === "tiktok" ? d.post_text.length : Array.from(d.post_text).length;
        // 0.2.1: destinations[platform].limits.post_text (Facebook: no fixed limit). ?limits=none is an engine without it.
        if (q().get("limits") !== "none" && (limit || p === "facebook")) {
          const max = limit?.[0] ?? null;
          const unit = { youtube: "UTF-8 bytes", tiktok: "UTF-16 units", x: "estimated weighted characters" }[p as string] ?? "characters";
          d.limits = { post_text: { max, unit, used: n, remaining: max == null ? null : Math.max(0, max - n), over_by: max == null ? null : Math.max(0, n - max), estimated: p === "x" } };
        }
        if (limit && n > limit[0])
          warnings[p] = [`The assembled post uses ${n} ${limit[1]} against a limit of ${limit[0]}. Shorten the copy, hashtags or chapters while retaining track credits.${p === "x" ? " Confirm the count in the X composer." : ""}`];
      }
      return { ok: true, destinations, provider: "claude", writer_request_id: "1764100000123456789", script_sha256: "5e0c1d", cut_revision: wantsText ? "cut-preview-1" : null, warnings };
    }
  }
  return undefined;
}
