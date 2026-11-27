// The real film slice 3's end-to-end run made and kept (crates/rw-studio/
// examples/slice3_e2e.rs; receipt in spikes/ui-slice3/e2e.json): its
// storyboard and voice review as film_board and audio_review read them, with
// its poster frames and takes read through the Vite dev server (development
// only). Used with ?e3=1; the dev server must be allowed to read the film's
// folder (RW_PREVIEW_ALLOW).
import receiptUrl from "./receipts/slice3-e2e.json?url";
import type { AudioReview, Board, FilmView, LibFilm } from "../engine";

interface Receipt {
  made_film?: { path: string; board: Board | null; audio: AudioReview | null };
}

let receipt: Receipt | null = null;
export async function loadE3(): Promise<Receipt | null> {
  if (receipt) return receipt;
  try {
    receipt = (await (await fetch(receiptUrl)).json()) as Receipt;
  } catch {
    receipt = null;
  }
  return receipt;
}
export const isE3 = (path: string) => !!receipt?.made_film && path === receipt.made_film.path;
export const e3Board = (): Board | null => receipt?.made_film?.board ?? null;
export const e3Audio = (): AudioReview | null => receipt?.made_film?.audio ?? null;

export function e3Film(): LibFilm | null {
  const m = receipt?.made_film;
  if (!m?.board) return null;
  return { id: "UI slice 3/The Weekly Figure (renamed)", selection_id: "e3e0000000000003-00000000000000000000000000000003", name: "The Weekly Figure (renamed)", project: null, path: m.path, status: "made", seconds: m.board.seconds, scenes: m.board.scenes.length, edited_ms: Date.now() - 5 * 60_000, rendered_on: "This laptop" };
}
export function e3Open(): FilmView | null {
  const b = receipt?.made_film?.board;
  if (!b) return null;
  return { path: b.path, name: "The Weekly Figure (renamed)", title: b.title, seconds: b.seconds, scenes: b.scenes.map((s) => ({ id: s.id, template: s.template, name: s.name, narration: s.narration, on_screen: s.on_screen, start: s.start, end: s.start != null ? s.start + s.seconds : null })) };
}
