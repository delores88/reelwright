// What a film is busy with while it may not be on screen (0.9.0): its chat answering, a make or render
// job, or its edit rendering. These keep going when the window opens another film; the films list
// and the film switcher mark the film with these words.
import { chat } from "./chat";
import { rendering } from "./edit";
import { jobFor } from "./jobs";

export function busyIn(path: string): string | null {
  if (chat.request?.film === path) return "Its chat is answering";
  const job = jobFor(path);
  if (job) return job.text || "Making the film";
  const r = rendering();
  if (r?.path === path) return `${r.quality === "preview" ? "Rendering a preview of the edit" : "Rendering the edit"} · ${Math.round(r.pct)}%`;
  return null;
}
