// The browser preview's test Library for the Review screen (0.9.2), with ?reviewlib=1 (never in the
// app): three films in one project, as the Library folder would hold them:
// - "Long cut", 16:9, made with a Reelwright script: it plays its finished film (out\film.mp4);
// - "Extended cut", 16:9, a chat film: it plays the newest video its chat finished;
// - "Short one", 4:5, a chat film made from Long cut with "Make a Short from this".
// Their previews are at /rv/<film>.mp4, which the headless check answers with tiny videos it makes
// with ffmpeg. A film chat's turns on these films are kept in the page's storage, as the engine keeps
// them in the film's folder, so they come back after a reload (a restart).
import type { HarnessArtifact, HarnessState, LibFilm, Library } from "../engine";
import { ROOT, sampleSelectionId } from "./sample";

// With ?reviewlib=2 two more films come after them (0.9.2 review): "No render yet", a chat film with
// nothing to watch, and "After the gap", a chat film that plays, so a film with no preview sits
// between two that have one.
const which = () => new URLSearchParams(location.search).get("reviewlib");
export const on = () => which() === "1" || which() === "2";
const PROJECT = "Interview";
const at = (name: string) => `${ROOT}\\${PROJECT}\\${name}`;
const row = (name: string, slug: string, scenes: number, aspect: string, edited: number, short_of: string | null = null): LibFilm & { slug: string } => ({
  id: `${PROJECT}/${name}`,
  selection_id: sampleSelectionId(`${PROJECT}/${name}`),
  name,
  project: PROJECT,
  path: at(name),
  status: "made",
  seconds: null,
  scenes,
  edited_ms: edited,
  aspect_ratio: aspect,
  short_of,
  slug,
});
const now = Date.now();
const LONG = row("Long cut", "long", 3, "16:9", now - 3_600_000);
const MORE = [row("No render yet", "none", 0, "16:9", now - 14_400_000), row("After the gap", "after", 0, "16:9", now - 18_000_000)];
const FILMS = [LONG, row("Extended cut", "extended", 0, "16:9", now - 7_200_000), row("Short one", "short", 0, "4:5", now - 10_800_000, LONG.selection_id), ...(which() === "2" ? MORE : [])];
const slugOf = (path: string) => FILMS.find((f) => f.path === path)?.slug;

export function library(): Library {
  return {
    root: ROOT,
    created: false,
    projects: [{ id: PROJECT, selection_id: sampleSelectionId(`project ${PROJECT}`), name: PROJECT, color: "c2", archived: false, path: `${ROOT}\\${PROJECT}` }],
    films: FILMS.map(({ slug: _, ...f }) => ({ ...f })),
    restore_conflicts: [],
  };
}

/** A film's chat rendered a new preview (the headless check says so): the file it plays now, and when it was made. */
const rendered: Record<string, { file: string; at: number }> = {};
export const hooks = {
  /** The film's chat finishes a new render: `clip` is the test video it plays (/rv/<clip>.mp4). */
  chatRenders: (path: string, clip: string) => void (rendered[path] = { file: `out/${clip}.mp4`, at: Date.now() }),
};

const art = (path: string, final_artifact: boolean, modified_ms: number): HarnessArtifact => ({ path, title: path.split("/").pop() ?? path, kind: "video", bytes: 40_000, modified_ms, pinned: false, final_artifact, changed: false, order: null });
const TURNS = "rw.preview.reviewlib.turns";
const turns = (): (HarnessState["turns"][number] & { path: string })[] => {
  try {
    return JSON.parse(localStorage.getItem(TURNS) ?? "[]");
  } catch {
    return [];
  }
};

/** The preview's answers for the test Library's films; undefined for anything else. */
export function answer(cmd: string, args: Record<string, unknown>): unknown {
  if (!on()) return undefined;
  const path = String(args.path ?? "");
  const slug = slugOf(path);
  if (!slug) return undefined;
  switch (cmd) {
    case "film_media":
      return slug === "long" ? { film: { path: "/rv/long.mp4", bytes: 40_000, modified_ms: 1 }, scenes: [], poster: null } : { film: null, scenes: [], poster: null };
    case "harness_artifacts":
      if (rendered[path]) return [art(rendered[path].file, true, rendered[path].at)];
      if (slug === "after") return [art("out/after-the-gap.mp4", true, now - 19_000_000)];
      // The extended cut's chat made a test render along the way, then the finished file.
      if (slug === "extended") return [art("work/test-render.mp4", false, now - 9_000_000), art("out/extended-cut.mp4", true, now - 8_000_000)];
      if (slug === "short") return [art("out/short-4x5.mp4", false, now - 11_000_000)];
      return [];
    case "harness_media": {
      const file = String(args.file ?? "");
      const made = rendered[path]?.file === file ? rendered[path] : null;
      const name = made ? file.replace(/^out\/|\.mp4$/g, "") : { "out/extended-cut.mp4": "extended", "out/short-4x5.mp4": "short", "work/test-render.mp4": "extended-test", "out/after-the-gap.mp4": "extended-test" }[file];
      if (!name) throw { title: "Not in the preview" };
      return { path: `/rv/${name}.mp4`, bytes: 40_000, modified_ms: made ? made.at : 1 };
    }
    case "director_history":
      // The browser preview reads a film's chat history here (the app reads the film session's turns too).
      return turns()
        .filter((t) => t.path === path)
        .map((t) => ({
          request_id: t.request_id, provider: t.provider, status: "done", started_ms: t.started_ms, text: t.text, reply: t.reply,
          attachments: [], options: { model: null, effort: null, behavior: "ask" }, model: null, effort: null, tokens: null, error: null, sign_in_reason: null, questions: [], edits: [],
        }));
  }
  return undefined;
}

/** A film chat's turn on one of the test Library's films is kept (the engine keeps it in the film's folder). */
export function keepTurn(path: string, turn: HarnessState["turns"][number]) {
  if (!on() || !slugOf(path)) return;
  try {
    localStorage.setItem(TURNS, JSON.stringify([...turns(), { ...turn, path }]));
  } catch {
    // kept for this page
  }
}
