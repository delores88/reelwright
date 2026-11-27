// ?scriptgate=draft: the sample film as a new 0.3 film whose writer's first
// draft is waiting (rw_studio::draft). There is no script.json yet, so the
// review is the engine's pending v2 draft, its layers already in the words
// the host gives them; Approve sends the draft revision.
import type { ScriptReview } from "../engine";

export const DRAFT_REVISION = "5f0c2d6e1a9b47c3880e2f4a6b1d3c5e7f9a0b2c4d6e8f1a3b5c7d9e0f2a4b6c";

export const isDraftGate = () => new URLSearchParams(location.search).get("scriptgate") === "draft";

const line = (id: string, text: string) => ({ id, text, words: text.split(/\s+/).length, seconds: 0.35 + 0.34 * text.split(/\s+/).length, estimated: true, was: null });

export function draftReview(path: string): ScriptReview {
  const scenes = [
    {
      id: "open-1", template: "", name: "Every loaf counts", on_screen: ["Every loaf counts"], seconds: 4.1, estimated: true, rendered: false, timing: "Narrated",
      lines: [line("open-1-n001", "Every order starts at the counter."), line("open-1-n002", "The customer has a list.")],
      layers: ["Video: shop-arrival.mp4 0:02–0:07, slow push in", "Text: “Every loaf counts” animated per word", "Logo bottom right"],
    },
    {
      id: "costs-2", template: "", name: "Three paths", on_screen: ["Three paths"], seconds: 2.4, estimated: false, rendered: false, timing: "Silent",
      lines: [],
      layers: ["Backdrop, with grain", "Chart: bars, animated", "Text: “Three paths” animated per letter"],
    },
    {
      id: "close-3", template: "", name: "Scene 3", on_screen: [], seconds: 3.4, estimated: true, rendered: false, timing: "Narrated",
      lines: [line("close-3-n001", "The shelf holds what the next customer needs.")],
      layers: ["Photo: counter.jpg, slow push in", "Logo"],
    },
  ];
  return {
    path, title: "Every loaf counts", words: scenes.flatMap((s) => s.lines).reduce((n, l) => n + l.words, 0), seconds: 9.9, estimated: true, changes: 0, baseline: "draft",
    gate: { state: "draft", policy: "stop", approved_once: false, brief_changed: false, script_done: true, provider: "codex", tokens: null },
    scenes,
    draft: { revision: DRAFT_REVISION, shape: "Vertical 9:16", style: "Midnight Stage", brand: "Harbor" },
  };
}
