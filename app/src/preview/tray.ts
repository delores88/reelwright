// The tool tray and the asset bin in the browser preview (development only,
// never in the app), answered as the host and the 0.3 film engine answer them
// (docs/CONTRACT-0.3.md, "Asset commands"; rw_studio::tray):
// - assets_index / assets_add_staged / assets_add_pick / assets_remove: one
//   index per film, rows in the contract's shape, sorted by film-relative path;
// - tray_preferences: kept per Library in local storage, so a reload keeps them
//   (?fresh=1 clears them with everything else);
// - director_send: every text is recorded, and a guided "Ask me 2 to 4 quick
//   questions" request asks two questions on the usual cards before it answers;
// - harness_artifacts: as the app lists the files changed in a film since it first
//   looked, the files added to the film in this page (and with ?clip=1 the LUT its
//   chat made, as state/finish.ts shows it); harness_media plays an added video as
//   the preview's sample clip (with ?madeurls=1 from an address of its own, as the app
//   gives each file one, so the player loads it afresh when it takes the place of
//   another, the edit's preview say).
// - assets_original: put back or let go an original the page's check deleted or replaced as a
//   chat would (window.__rwPreview.outsideChange), as rw_core::originals does.
// ?assets=none starts the sample film with no assets.
import { emit } from "@tauri-apps/api/event";
import type { Asset, AssetIndex, AssetKind, KeptOriginal, TrayPrefs } from "../engine/assets";
import type { DirectorTurn, HarnessArtifact } from "../engine";
import { hex64 } from "./slice5";

const indexes: Record<string, Asset[]> = {};
/** Adds refused so far under ?assetbusy=N. */
const busyLeft = { n: 0 };
/**
 * The film engine's lock (rw_core::project, try_lock), as the checks set it (window.__rwPreview.assetLock): an index read
 * holds the film for `holdReadMs` (a scan that probes clips and listens for speech) and an add for `holdAddMs`, and any
 * asset call that finds the film held is refused as busy at once. `refuseAdds` adds are refused as if a make or the
 * writer held the film.
 * 0.8.1: a held read or add reports `steps` as it starts, as the host passes on the engine's (rw_studio::assets::Step),
 * and the next `stopReads` held reads and `stopAdds` held adds end the way the host ends an engine that went quiet;
 * with `stopLanded`, a stopped add's copy had reached the film first (the file is in the folder, not yet read).
 */
type PreviewStep = { doing: string; limit_ms: number | null };
const lock = { holdMediaMs: 0, holdReadMs: 0, holdAddMs: 0, refuseAdds: 0, held: new Set<string>(), refused: 0, steps: [] as PreviewStep[], stopReads: 0, stopAdds: 0, stopLanded: false };
export function assetLock(o: { holdMediaMs?: number; holdReadMs?: number; holdAddMs?: number; refuseAdds?: number; steps?: PreviewStep[]; stopReads?: number; stopAdds?: number; stopLanded?: boolean }) {
  if (o.stopLanded != null) lock.stopLanded = o.stopLanded;
  if (o.holdReadMs != null) lock.holdReadMs = o.holdReadMs;
  // The app reads a clip's file before it plays (harness_media): a check can make that take as long as it does there.
  if (o.holdMediaMs != null) lock.holdMediaMs = o.holdMediaMs;
  if (o.holdAddMs != null) lock.holdAddMs = o.holdAddMs;
  if (o.refuseAdds != null) lock.refuseAdds = o.refuseAdds;
  if (o.steps != null) lock.steps = o.steps;
  if (o.stopReads != null) lock.stopReads = o.stopReads;
  if (o.stopAdds != null) lock.stopAdds = o.stopAdds;
}
/** Hold the film for `ms` while reporting the steps, then answer, or end as stopped (rw_studio::assets::run_watched and
 *  stopped): `adding` names an add's file, and `land` puts it in the folder when its copy got there before the stop. */
function held<T>(path: string, ms: number, stop: boolean, answer: () => T, adding?: { name: string; staged: boolean; land: () => void }): Promise<T> {
  // As the host: whether the name was taken in the film's assets folder before the add began.
  const taken = !!adding && listOf(path).some((a) => a.file === `assets/${adding.name}`);
  lock.held.add(path);
  for (const st of lock.steps) window.dispatchEvent(new CustomEvent("rw-assets-step", { detail: { path, ...st } }));
  const last = lock.steps.at(-1);
  return new Promise((done, fail) =>
    setTimeout(() => {
      lock.held.delete(path);
      if (!stop) return done(answer());
      // A step with a limit gets it and a minute's grace; anything else the 10 min quiet.
      const quiet = Math.max(1, Math.round((last?.limit_ms != null ? last.limit_ms + 60000 : 600000) / 1000));
      const after = quiet < 60 ? `${quiet} s` : quiet % 60 ? `${Math.floor(quiet / 60)} min ${quiet % 60} s` : `${quiet / 60} min`;
      const said = `It was ${last?.doing ?? "reading the film's assets"} and said nothing more for ${after}, so Reelwright stopped it.`;
      const title = "The film engine stopped answering";
      if (adding && taken)
        return fail({
          kind: "assets",
          title,
          detail: `${said} A file named ${adding.name} was already in the film's assets folder before this add.`,
          fix: "Look at the assets folder again. If that's a different file, rename yours and add it again.",
        });
      if (adding && lock.stopLanded) {
        adding.land();
        return fail({
          kind: "assets_added",
          title,
          detail: `${said} ${adding.name} is in the film's assets folder.`,
          fix: `Look at the assets folder again to list it. If reading stops at ${adding.name} again, move it out of the film's assets folder.`,
        });
      }
      // A drop was copied from the app's inbox on this computer's own drive; a picked file can be on another drive.
      if (adding?.staged)
        return fail({ kind: "assets", title, detail: said, fix: "Try again. If the film is on an external or network drive, check it's connected." });
      if (adding)
        return fail({
          kind: "assets",
          title,
          detail: `${said} ${adding.name} was not added.`,
          fix: "Try again. If it stops again, copy the file onto this computer's own drive, then add it from there.",
        });
      fail({
        kind: "assets",
        title,
        detail: said,
        // As the host: a step that named a file says to move that file out; the others (the folder, speech setup) don't.
        fix:
          last?.doing && last.doing !== "reading the film's assets" && !last.doing.startsWith("starting ")
            ? "Try again. If it stops at the same file again, move that file out of the film's assets folder."
            : "Try again.",
      });
    }, ms),
  );
}
const busyError = () => {
  lock.refused++;
  return { kind: "busy", title: "This film is busy", detail: "Another run is already using this film's folder.", fix: "Wait for it to finish, or stop it in the Jobs dock." };
};
const sends: string[] = [];
const calls: { cmd: string; args: Record<string, unknown> }[] = [];
const waiting = new Map<string, (answer: string) => void>();
const PREFS = "rw.preview.tray";

const refuse = (title: string, detail: string, fix: string) => {
  throw { kind: "assets", title, detail, fix };
};

function kindOf(file: string): AssetKind {
  const ext = file.split(".").pop()?.toLowerCase() ?? "";
  if (ext === "svg" || (file.startsWith("assets/logos/") && /^(png|jpe?g|webp)$/.test(ext))) return "logo";
  if (/^(mp4|mov|mkv|webm|avi)$/.test(ext)) return "video";
  if (/^(png|jpe?g|webp|gif|bmp|heic)$/.test(ext)) return "photo";
  if (/^(wav|mp3|m4a|flac|ogg|aac)$/.test(ext)) return file.startsWith("assets/music/") ? "music" : "audio";
  if (/^(ttf|otf)$/.test(ext)) return "font";
  if (ext === "cube") return "lut";
  if (/^(pdf|docx?|txt|md|pptx?)$/.test(ext)) return "document";
  return "other";
}

function row(file: string, size: number, words: string[] = []): Asset {
  const kind = kindOf(file);
  const id = hex64(`asset|${file}|${size}`);
  const timed = kind === "video" || kind === "audio" || kind === "music";
  const duration_ms = timed ? 4200 + (size % 9) * 1000 : null;
  return {
    id, kind, file, size, duration_ms,
    width: kind === "video" || kind === "photo" ? 1920 : null, height: kind === "video" || kind === "photo" ? 1080 : null,
    fps: kind === "video" ? 29.97003 : null, has_audio: timed ? true : kind === "photo" ? false : null, rotation: kind === "video" || kind === "photo" ? 0 : null,
    poster: null, poster_media: null,
    transcript: words.length
      ? { status: "ready", language: "en-US", words: words.map((text, i) => ({ text, start_ms: 310 + i * 300, end_ms: 590 + i * 300 })) }
      : { status: timed ? "no_speech" : "not_applicable", language: null, words: [] },
    warnings: [],
  };
}

function listOf(path: string): Asset[] {
  if (!indexes[path]) {
    const none = new URLSearchParams(location.search).get("assets") === "none";
    indexes[path] = none || !path.endsWith("Shelf Reset Basics")
      ? []
      : [row("assets/shop/arrival.mp4", 1820000, "Ready when you are the counter opens at nine".split(" ")), row("assets/shop/counter.jpg", 412000)];
    // ?tones=1 (0.9.2): clips with no speech on which the listening step wrote a word or two all the same (a test
    // tone, a music bed), as the installed 0.9.1 showed them: "and", "aah", "women may".
    if (new URLSearchParams(location.search).get("tones") === "1" && indexes[path].length)
      indexes[path].push(row("assets/tone-1.mp4", 16_000_000, ["and"]), row("assets/tone-2.mp4", 16_000_001, ["aah"]), row("assets/music-bed.mp3", 235_000, ["women", "may"]));
  }
  return indexes[path];
}
/** Originals deleted or replaced outside the app, by film: the row as it was, and how. */
const kept: Record<string, Map<string, { row: Asset; state: KeptOriginal["state"] }>> = {};
const index = (path: string): AssetIndex => ({
  version: 1,
  assets: structuredClone(listOf(path)).sort((a, b) => (a.file < b.file ? -1 : 1)),
  originals: [...(kept[path] ?? [])].map(([file, k]) => ({ file, state: k.state, size: k.row.size })).sort((a, b) => (a.file < b.file ? -1 : 1)),
});

/** A chat (or Explorer) deletes an original, or writes another file in its place. */
export function outsideChange(path: string, file: string, how: KeptOriginal["state"]) {
  const list = listOf(path);
  const at = list.findIndex((a) => a.file === file);
  if (at < 0) return;
  const [row] = list.splice(at, 1);
  (kept[path] ??= new Map()).set(file, { row, state: how });
  if (how === "changed") list.push({ ...row, id: hex64(`${file} changed`), size: Math.max(1, Math.round(row.size * 0.8)), poster: null, warnings: [] });
}
function original(path: string, file: string, action: string): AssetIndex {
  const k = kept[path]?.get(file);
  if (!k) refuse("There is no original to put back", "Reelwright no longer keeps that file.", "Look at the bin again.");
  if (action === "restore") {
    const list = listOf(path);
    const now = list.find((a) => a.file === file);
    if (now) {
      const dot = file.lastIndexOf(".");
      now.file = `${file.slice(0, dot)} (changed)${file.slice(dot)}`;
    }
    list.push(k!.row);
  }
  kept[path]!.delete(file);
  return index(path);
}

/** When each file was added to a film in this page: what harness_artifacts lists as changed. */
const addedAt: Record<string, Map<string, number>> = {};
const opened = Date.now();
function artifact(file: string, bytes: number, ms: number): HarnessArtifact {
  const k = kindOf(file);
  const kind = k === "photo" || k === "logo" ? "image" : k === "video" ? "video" : k === "audio" || k === "music" ? "audio" : "file";
  return { path: file, title: file.split("/").pop() ?? file, kind, bytes, modified_ms: ms, pinned: false, final_artifact: false, changed: true, order: null };
}
function artifacts(path: string): HarnessArtifact[] {
  const list = listOf(path);
  const out = [...(addedAt[path] ?? [])].map(([file, ms]) => artifact(file, list.find((a) => a.file === file)?.size ?? 0, ms));
  if (new URLSearchParams(location.search).get("clip") === "1") out.push({ ...artifact("assets/teal-and-orange.cube", 1_062_000, opened), changed: false });
  // ?ownfiles=1 (0.9.2): what the host lists in a film after a first edit, Reelwright's own record files among it
  // (0.9.1 showed them all under "Made in this film"), beside two things the chat did make.
  if (new URLSearchParams(location.search).get("ownfiles") === "1")
    for (const [file, bytes] of [
      ["asset-cache/3f9a/analysis-video.json", 812], ["asset-cache/3f9a/poster.jpg", 19_300], ["asset-cache/77c1/analysis-audio.json", 640],
      ["edit/timeline.json", 3_100], ["edit/finish/assets/clip3.mp4.json", 900], ["history.lock", 0], ["turn.lock", 0],
      // What pressing Preview in the Edit panel leaves in the film's folder: a quick video named by a hash.
      ["edit/previews/preview-3f9a1c2b4d5e6f70.mp4", 900_000],
      ["out/timeline-1.mp4", 67_000_000], ["notes/shot-list.md", 2_400],
    ] as [string, number][])
      out.push({ ...artifact(file, bytes, opened - 1000), kind: /\.json$/.test(file) ? "json" : /\.md$/.test(file) ? "markdown" : artifact(file, bytes, opened).kind });
  return out.sort((a, b) => b.modified_ms - a.modified_ms);
}

function add(path: string, name: string, size: number): AssetIndex {
  const file = `assets/${name}`;
  const list = listOf(path);
  const had = list.find((a) => a.file === file);
  // An identical file is a successful retry; a different one with the name is refused, both kept: the engine says
  // "Another asset already uses the filename …", which the host shows as this card (rw_studio::assets::asset_error).
  if (had && had.size !== size) refuse("A different file already has that name", "The film keeps one file per name, and both are kept as they were.", "Rename your file, then add it again.");
  if (!had) {
    list.push(row(file, size));
    (addedAt[path] ??= new Map()).set(file, Date.now());
  }
  return index(path);
}

const loadPrefs = (): Record<string, TrayPrefs> => {
  try {
    return JSON.parse(localStorage.getItem(PREFS) ?? "{}");
  } catch {
    return {};
  }
};
const LIBRARY = "library";

/** A guided request: two questions on the usual cards, then a reply that uses the answers. */
const QUESTIONS: Record<string, [string, string[]][]> = {
  brand: [["What mood should the brand have?", ["Calm and trustworthy", "Bold and energetic", "Warm and handmade"]], ["Who is it mainly for?", ["Shop owners", "Families", "Engineers"]]],
  style: [["Which look fits best?", ["Navy stage with glowing shapes", "Warm paper", "Clean white studio"]], ["How should things move?", ["Calm and slow", "Brisk and snappy"]]],
  animation: [["How should words arrive?", ["One word at a time", "One line at a time", "All at once"]], ["How fast?", ["Gentle", "Brisk"]]],
  music: [["What mood should the music have?", ["Calm", "Upbeat", "Cinematic"]], ["Vocals?", ["No vocals", "Vocals are fine"]]],
};
function guided(args: Record<string, unknown>, topic: string): Promise<DirectorTurn> {
  const path = String(args.path);
  const turn: DirectorTurn = {
    request_id: String(args.requestId), provider: String(args.provider), status: "running", started_ms: Date.now(), text: String(args.text), reply: null, attachments: [],
    options: { model: null, effort: null, behavior: String(args.behavior) }, model: "opus", effort: "medium", tokens: null, questions: [], sign_in_reason: null, error: null,
  };
  const qs = QUESTIONS[topic] ?? QUESTIONS.brand;
  return new Promise((resolve) => {
    const ask = (i: number) => {
      if (i >= qs.length) {
        Object.assign(turn, { status: "done", tokens: 3800, reply: `Thanks. In the preview the Director stops here; in the app it now proposes the ${topic} from your answers: ${turn.questions.map((q) => q.answer).join(", ")}.` });
        return resolve(turn);
      }
      const [question, options] = qs[i];
      const qid = `${turn.request_id}-q${i + 1}`;
      turn.status = "awaiting_user";
      turn.questions.push({ id: qid, text: question, options, allow_text: true, scene_id: null, source: "ask_user", answer: null });
      void emit("director-event", { film: path, event: { event: "NeedsAnswer", status: "awaiting_user", stage: "director", request_id: turn.request_id, question_id: qid, provider: turn.provider, question, options, allow_text: true, source: "ask_user", scene_id: null } });
      waiting.set(qid, (answer) => {
        turn.questions[i].answer = answer;
        setTimeout(() => ask(i + 1), 200);
      });
    };
    setTimeout(() => ask(0), 250);
  });
}

/** The preview's answers; undefined for any other command (and for a Director message that is not guided, after recording it). */
export function answer(cmd: string, args: Record<string, unknown>): unknown {
  if (cmd === "director_send") {
    const text = String(args.text ?? "");
    sends.push(text);
    // The whole request, so a check can see what the window sends (the host adds the Library itself).
    calls.push({ cmd, args: structuredClone(args) });
    if (!/Ask me 2 to 4 quick questions about/i.test(text)) return undefined;
    const t = /brand/i.test(text) ? "brand" : /style/i.test(text) ? "style" : /move/i.test(text) ? "animation" : "music";
    return guided(args, t);
  }
  if (cmd === "director_answer") {
    const go = waiting.get(String(args.questionId));
    if (!go) return undefined;
    waiting.delete(String(args.questionId));
    go(String(args.answer));
    return null;
  }
  if (cmd === "harness_artifacts") {
    calls.push({ cmd, args: structuredClone(args) });
    return artifacts(String(args.path ?? ""));
  }
  if (cmd === "harness_media") {
    const file = String(args.file ?? "");
    const at = addedAt[String(args.path ?? "")]?.get(file);
    if (at && kindOf(file) === "video") {
      const own = new URLSearchParams(location.search).get("madeurls") === "1";
      const media = { path: own ? `/preview-clip.mp4?made=${encodeURIComponent(file)}` : "/preview-clip.mp4", modified_ms: at };
      return lock.holdMediaMs > 0 ? new Promise((done) => setTimeout(() => done(media), lock.holdMediaMs)) : media;
    }
    return undefined;
  }
  if (!["assets_index", "assets_add_staged", "assets_add_pick", "assets_remove", "assets_original", "tray_preferences"].includes(cmd)) return undefined;
  calls.push({ cmd, args: structuredClone(args) });
  const path = String(args.path ?? "");
  if (cmd !== "tray_preferences" && lock.held.has(path)) throw busyError();
  switch (cmd) {
    case "assets_index":
      if (lock.holdReadMs > 0) return held(path, lock.holdReadMs, lock.stopReads > 0 && lock.stopReads-- > 0, () => index(path));
      return index(path);
    case "assets_add_pick":
      // The Windows picker is the app's; the preview picks this file (held like an add: the copy and the rescan).
      if (lock.holdAddMs > 0)
        return held(path, lock.holdAddMs, lock.stopAdds > 0 && lock.stopAdds-- > 0, () => add(path, "picked-photo.jpg", 254000), {
          name: "picked-photo.jpg",
          staged: false,
          land: () => void add(path, "picked-photo.jpg", 254000),
        });
      return add(path, "picked-photo.jpg", 254000);
    case "assets_add_staged": {
      const staged = String(args.staged ?? "");
      if (!/\\inbox\\/.test(staged)) refuse("That is not in the Library", "Only a file dropped in this window can be added that way. Use Add to pick one.", "Pick a film from the Library and try again.");
      // ?assetbusy=N: the film's lock is held for the next N adds (another run on the film, 0.3.2); ?assetbusy=all: always.
      const busy = new URLSearchParams(location.search).get("assetbusy");
      if (busy && (busy === "all" || busyLeft.n++ < Number(busy))) throw busyError();
      if (lock.refuseAdds > 0 && lock.refuseAdds--) throw busyError();
      const name = staged.split("\\").pop() ?? "file";
      if (lock.holdAddMs > 0)
        return held(path, lock.holdAddMs, lock.stopAdds > 0 && lock.stopAdds-- > 0, () => add(path, name, 1000 + staged.length), {
          name,
          staged: true,
          land: () => void add(path, name, 1000 + staged.length),
        });
      return add(path, staged.split("\\").pop() ?? "file", 1000 + staged.length);
    }
    case "assets_remove": {
      const list = listOf(path);
      const a = list.find((x) => x.file === args.file);
      if (a && a.id !== args.expectedId) refuse("The file changed on disk", "It is not the file the bin showed, so it was left alone.", "Look at the bin again, then remove it if you still want to.");
      // A retry after removal returns the current index.
      if (a) list.splice(list.indexOf(a), 1);
      if (a) addedAt[path]?.delete(a.file);
      return index(path);
    }
    case "assets_original":
      return original(path, String(args.file ?? ""), String(args.action ?? ""));
    case "tray_preferences": {
      const all = loadPrefs();
      const next = args.preferences as TrayPrefs | null;
      if (next) {
        if (next.music && (next.music.length > 60 || /[\n\r]/.test(next.music))) throw { kind: "refused", title: "Say the music mood in a few words", detail: "", fix: "" };
        all[LIBRARY] = next;
        try {
          localStorage.setItem(PREFS, JSON.stringify(all));
        } catch {
          // not kept this time
        }
      }
      return all[LIBRARY] ?? { shape: null, captions: null, brand: null, music: null, pace: null };
    }
  }
  return undefined;
}

/** For the checks: every Director text sent, and every tray and asset call. */
export const previewTray = () => ({ sends: [...sends], calls: structuredClone(calls), refusedBusy: lock.refused });
