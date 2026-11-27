// The real film the headless end-to-end run made (crates/rw-studio/examples/
// film_e2e.rs; receipt in spikes/ui-slice2/e2e.json), answered in the
// browser preview so the screenshots show the interface on real output: its
// script.json and timeline.json, its script review as script_review read it
// when the film stopped for review, and its film and scene renders, read
// through the Vite dev server (development only, like the rest of preview/).
//
// Used with ?e2e=1. The dev server must be allowed to read the film's folder:
// set RW_PREVIEW_ALLOW to it when starting Vite (design/src/shoot-app.mjs does).
import receiptUrl from "./receipts/slice2-e2e.json?url";
import type { ChatPart, FilmMedia, FilmView, JobView, LibFilm, ScriptReview, SceneView } from "../engine";

interface Receipt {
  film: { path: string };
  review_before_voice: ScriptReview;
  media: { film_media: FilmMedia; notes: { n: number; t: number; text: string; state: "open" }[] };
}

let receipt: Receipt | null = null;
export async function loadReceipt(): Promise<Receipt | null> {
  if (receipt) return receipt;
  try {
    receipt = (await (await fetch(receiptUrl)).json()) as Receipt;
  } catch {
    receipt = null;
  }
  return receipt;
}
export const e2ePath = () => receipt?.film.path ?? "";
export const isE2E = (path: string) => !!receipt && path === receipt.film.path;

const fsUrl = (p: string) => `/@fs/${p.replace(/\\/g, "/")}`;
async function json(p: string): Promise<Record<string, unknown> | null> {
  try {
    const r = await fetch(fsUrl(p));
    return r.ok ? ((await r.json()) as Record<string, unknown>) : null;
  } catch {
    return null;
  }
}

export function e2eFilm(): LibFilm | null {
  if (!receipt) return null;
  const path = receipt.film.path;
  return { id: "UI slice 2/The Morning Count", selection_id: "e2e0000000000002-00000000000000000000000000000002", name: "The Morning Count", project: "UI slice 2", path, status: "made", seconds: 9.69, scenes: 3, edited_ms: Date.now() - 20 * 60_000, rendered_on: "This laptop" };
}

/** film_open, as rw_studio::film::open reads the real folder. */
export async function e2eOpen(): Promise<FilmView | null> {
  if (!receipt) return null;
  const dir = receipt.film.path;
  const [script, timeline] = await Promise.all([json(`${dir}/script.json`), json(`${dir}/voice/timeline.json`)]);
  const tl = ((timeline?.scenes as { id: string; start: number; end: number }[]) ?? []).reduce<Record<string, { start: number; end: number }>>((m, s) => ((m[s.id] = s), m), {});
  const scenes: SceneView[] = ((script?.scenes as { id: string; template: string; params: Record<string, string>; narration: string[] }[]) ?? []).map((s) => ({
    id: s.id,
    template: s.template,
    name: s.params.title ?? s.params.heading ?? s.params.text ?? s.params.eyebrow ?? s.id,
    narration: s.narration,
    on_screen: Object.values(s.params).filter((v) => typeof v === "string"),
    start: tl[s.id]?.start ?? null,
    end: tl[s.id]?.end ?? null,
  }));
  return { path: dir, name: "The Morning Count", title: (script?.title as string) ?? null, scenes, seconds: (timeline?.duration as number) ?? null };
}

export const e2eMedia = (): FilmMedia | null => receipt?.media.film_media ?? null;
export const e2eReview = (): ScriptReview | null => receipt?.review_before_voice ?? null;
export const e2eNotes = () => receipt?.media.notes ?? [];

/** The film's conversation as the app writes it while making the film (state/jobs.ts), up to the edit. */
export function e2eChat(making: boolean): ChatPart[] {
  if (!receipt) return [];
  const parts: ChatPart[] = [
    { kind: "acts", acts: [{ text: "**Making the film** · script by Codex, stopping for your review" }, { text: "**Wrote the script** with Codex · 3 scenes · 7,476 tokens" }] },
    { kind: "ready", who: "Script ready for your review", text: "3 scenes. It stopped there because your review settings say so; nothing was voiced until you approved it.", actions: [] },
    { kind: "acts", acts: [{ text: "**Approved the script** · voicing and rendering next" }, { text: "**Voiced 3 lines** · 29 s" }, { text: "**Rendered s01, s02, s03** · RTX 4090 Laptop GPU · 6.2 s" }] },
    { kind: "reply", text: "The film is made: **0:10** in 37 s.", actions: [{ label: "Play it", icon: "clip", send: "__play" }] },
  ];
  if (making) {
    parts.push(
      { kind: "user", text: "change scene 2 to say what sold out yesterday" },
      { kind: "acts", acts: [{ text: "**Changed line s02-n001** · only scene s02 is voiced and rendered again" }, { text: "**Making the film** · script by Codex, stopping for your review" }, { text: "**Rendering s02** · frame 120 of 218", run: true, open: true }], progress: { pct: 82, text: "about 5 s left" } },
    );
  }
  return parts;
}

/** A make of this film part way through rendering, for the "making" screenshot. */
export function e2eJob(): JobView | null {
  if (!receipt) return null;
  const now = Date.now();
  return {
    id: "make-e2e", film: receipt.film.path, film_name: "The Morning Count", kind: "make", provider: "codex", review: "stop",
    state: "running", stage: "render", text: "Rendering scene 2 of 3 · frame 120 of 218", fraction: 0.82, started_ms: now - 11_000, updated_ms: now, finish_ms: now + 3_000, finished_ms: null, seconds: 11,
    scenes: [
      { id: "s01", voice: "reused", render: "skipped", frames_done: 0, frames: 0 },
      { id: "s02", voice: "voiced", render: "rendering", frames_done: 120, frames: 218 },
      { id: "s03", voice: "reused", render: "skipped", frames_done: 0, frames: 0 },
    ],
    lines_total: 3, lines_done: 3, takes_voiced: 1, takes_reused: 2, rendered: [], skipped: ["s01", "s03"], device: "D3D12: NVIDIA GeForce RTX 4090 Laptop GPU",
    tokens: null, output: null, duration: null, stage_seconds: {}, error: null, question: null, sign_in: null, log: null,
  };
}
