// A film's folder moved (into a project at start, 0.9.2, or by Move to project): what the window keeps by the
// film's path follows it, so the chat it had open, its archived chats, its first-pass marks, the films used last
// and the film reopened at the next start stay with it. The film's own files, its chats' messages (kept by the
// folder's identity) and its recent time in the Library index need nothing: the folder is the same folder.
import { setUi, ui } from "./ui";

/** Keys kept per film, each followed by the film's path (state/chat.ts, state/firstpass.ts). */
const PER_FILM = ["rw.chats.archived.", "rw.chat.", "rw.harness.", "rw.firstpass."];

export interface Moved {
  from: string;
  to: string;
}
const listeners: ((moves: Moved[]) => void)[] = [];
/** Told of every move, for what is kept in memory too (the films used last, shell/nav.ts). */
export function onMoved(fn: (moves: Moved[]) => void) {
  listeners.push(fn);
}

export function followMoves(moves: Moved[]) {
  const pairs = moves.filter((m) => m.from && m.to && m.from !== m.to);
  if (!pairs.length) return;
  try {
    for (const { from, to } of pairs)
      for (const prefix of PER_FILM) {
        const v = localStorage.getItem(prefix + from);
        if (v === null) continue;
        if (localStorage.getItem(prefix + to) === null) localStorage.setItem(prefix + to, v);
        localStorage.removeItem(prefix + from);
      }
  } catch {
    // Not kept this time: the film opens as a film not opened before.
  }
  const last = ui.lastFilm;
  const hit = last ? pairs.find((m) => m.from === last.path) : undefined;
  if (last && hit) setUi("lastFilm", { path: hit.to, name: last.name });
  for (const fn of listeners) fn(pairs);
}
