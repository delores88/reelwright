// Slice 5's answers in the browser preview (development only, never in the
// app): the four production review gates a simulated make presents (stage,
// revision and content, kept here as the film engine keeps them), their
// approval by revision, scene add / move / remove with Undo and Redo, take
// picks, the writer's spellings and the stopped writer request.
//
// URL switches: ?writer=none (the film has no writer session of its own),
// ?writer=signin (the writer needs a sign-in), ?stale=storyboard (the
// storyboard changes behind the review's back once, so its approval is refused).
import { soundKey, soundtrackOf } from "./sound";
import type { AudioReview, BoardScene, Review, ReviewPolicies, SceneView, StageId, StageReview } from "../engine";

const q = () => new URLSearchParams(location.search);

/** A stand-in for a SHA-256: 64 hex digits that change with their input. */
export function hex64(s: string): string {
  let out = "";
  for (let k = 0; out.length < 64; k++) {
    let h = 0x811c9dc5 ^ k;
    for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 0x01000193) >>> 0;
    out += h.toString(16).padStart(8, "0");
  }
  return out.slice(0, 64);
}

/* ------------------------------------------------------------ scene edits */

/** A scene edit, and who made it: you, or the Director (S10 records its provider). */
type Op = ({ kind: "add"; id: string; before: string | null; line: string } | { kind: "move"; id: string; before: string | null; from: string | null } | { kind: "remove"; id: string; before: string | null }) & { by?: "codex" | "claude" };
const whoMade = (op: Op) => (op.by ? `by the Director (${op.by === "claude" ? "Claude" : "Codex"})` : "by you");
const opWords = (op: Op) => (op.kind === "add" ? `new scene ${op.id}` : op.kind === "move" ? `move of scene ${op.id}` : `removal of scene ${op.id}`);
const ops: Record<string, Op[]> = {};
const redo: Record<string, Op[]> = {};
/** Edits since the film was opened: they change every review's revision, as they would change the film's files. */
const version: Record<string, number> = {};
const bump = (path: string) => (version[path] = (version[path] ?? 0) + 1);

/** Apply the film's scene edits to any list of scenes keyed by id (film_open, film_board). */
export function applyScenes<T extends { id: string }>(path: string, list: T[], make: (id: string, line: string) => T): T[] {
  let out = [...list];
  const at = (before: string | null) => (before ? Math.max(0, out.findIndex((s) => s.id === before)) : out.length);
  for (const op of ops[path] ?? []) {
    if (op.kind === "add") out.splice(at(op.before), 0, make(op.id, op.line));
    else {
      const i = out.findIndex((s) => s.id === op.id);
      if (i < 0) continue;
      const [row] = out.splice(i, 1);
      if (op.kind === "move") out.splice(at(op.before), 0, row);
    }
  }
  return out;
}
/** Scene times run on after an edit, keeping each scene's own length. */
export function retime<T extends SceneView>(list: T[]): T[] {
  let t = 0;
  return list.map((s) => {
    const len = s.start != null && s.end != null ? s.end - s.start : 3;
    const row = { ...s, start: t, end: t + len };
    t += len;
    return row;
  });
}
export const newSceneView = (id: string, line: string): SceneView & { chapter?: string } => ({ id, template: "statement", name: line.replace(/[.!?]$/, ""), narration: [line], on_screen: [line], start: null, end: null });
export const newBoardScene = (id: string, line: string): BoardScene => ({ id, name: line.replace(/[.!?]$/, ""), template: "statement", narration: [line], on_screen: [line], seconds: 3, estimated: true, start: null, render: null, poster: null, voice: null });

const refuse = (title: string, detail: string, fix: string, kind = "script") => {
  throw { kind, title, detail, fix };
};
function currentIds(path: string, base: string[]): string[] {
  return applyScenes(path, base.map((id) => ({ id })), (id) => ({ id })).map((s) => s.id);
}

/* ------------------------------------------------------------ the review gates */

const presented: Record<string, StageReview> = {};
const approvedRev: Record<string, string> = {};
/** Every stage approval asked for: the checks compare its revision with the one the engine reported. */
const approvals: { path: string; stage: string; revision: string; ok: boolean }[] = [];
let staleOnce = q().get("stale");

/** A scene as the preview's make presents it: its id and its narration as the script has it. */
export type Row = { id: string; narration: string[] };
function content(path: string, stage: StageId, rows: Row[]): Record<string, unknown> {
  const scenes = rows.map((r) => r.id);
  const narration = { scenes: scenes.map((id) => ({ scene_id: id, path: `voice/scenes/${id}.wav`, sha256: hex64(`${path}|${id}|wav|${version[path] ?? 0}`) })), timeline: { scenes: scenes.map((id, i) => ({ id, start: i * 3.29, end: (i + 1) * 3.29 })) } };
  if (stage === "storyboard") return { title: path.split("\\").pop(), scenes: rows.map((r, i) => ({ id: r.id, template: "statement", params: { text: r.narration[0] ?? `Scene ${i + 1}`, highlight: "Scene" }, narration: r.narration })) };
  if (stage === "voice") return { ...narration, voice_inputs: hex64(`${path}|voice-inputs`), narration_settings_sha256: hex64(`${path}|settings|${version[path] ?? 0}`) };
  const soundtrack = { ...soundtrackOf(path), narration };
  if (stage === "music") return soundtrack;
  return { film: { path: "out/film.mp4", sha256: hex64(`${path}|film|${version[path] ?? 0}`), duration: Math.round(scenes.length * 3.29 * 100) / 100 }, render_inputs: hex64(`${path}|render`), scene_renders: Object.fromEntries(scenes.map((id) => [id, hex64(`${path}|${id}|mp4`)])), join_inputs: hex64(`${path}|join`), soundtrack };
}
// The music and cut revisions change with the mix, as rw-core's soundtrack identity does.
const revisionOf = (path: string, stage: StageId) => hex64(`film-review-v1|${path}|${stage}|${version[path] ?? 0}${stage === "music" || stage === "cut" ? `|${soundKey(path)}` : ""}`);
/** The music review's revision as the film is now (what rw film mix-preview reports). */
export const musicRevision = (path: string) => revisionOf(path, "music");
/** 0.2.1: rw film mix-preview records its revision as the presented music, with the soundtrack it played. */
export function presentMusic(path: string): string {
  const revision = revisionOf(path, "music");
  const key = `${path}|music`;
  const had = presented[key];
  if (had && had.revision !== revision) presented[key] = { ...had, revision, content: { ...had.content, ...soundtrackOf(path) } };
  return revision;
}

/**
 * The production steps a simulated make passes, in order, with what each does
 * under the user's settings: a stop not yet approved for this revision stops
 * the make; a notice tells and carries on; an approved stop passes.
 */
export function plan(path: string, reviews: ReviewPolicies | null, scenes: Row[]): { stage: StageId; policy: Review; review: StageReview; stops: boolean }[] {
  const out: { stage: StageId; policy: Review; review: StageReview; stops: boolean }[] = [];
  for (const stage of ["storyboard", "voice", "music", "cut"] as StageId[]) {
    const policy = reviews?.[stage] ?? "skip";
    if (policy === "skip") continue;
    const revision = revisionOf(path, stage);
    const key = `${path}|${stage}`;
    if (approvedRev[key] === revision) continue;
    const review: StageReview = { stage, status: policy === "stop" ? "awaiting_review" : "review_available", revision, content: content(path, stage, scenes) };
    out.push({ stage, policy, review, stops: policy === "stop" });
  }
  return out;
}
/** The make presented this review (rw-core records it in state.json). */
export function present(path: string, r: StageReview) {
  presented[`${path}|${r.stage}`] = r;
}

export const previewApprovals = () => structuredClone(approvals);

/* ------------------------------------------------------------ takes */

const picks: Record<string, number> = {};
/** The suggestion in flight (?suggest=slow) and the dictionary each film was given. */
let suggesting: { word: string; started: boolean; finish: (v: unknown) => void } | null = null;
const dictChoice: Record<string, string | null> = {};
const BRAND = "C:\\Users\\you\\Reelwright\\Retail\\.brand-kit\\pronunciation.json";
const SHARED = "C:\\Users\\you\\Reelwright\\.brand-kit\\pronunciation.json";
function dictOptions(path: string) {
  const using = dictChoice[path] ?? null;
  return [
    { label: "This project's brand kit", path: BRAND, exists: true, entries: 1, in_use: using === BRAND },
    { label: "The shared brand kit", path: SHARED, exists: false, entries: 0, in_use: using === SHARED },
  ];
}
export function audio(path: string, a: AudioReview | null): AudioReview | null {
  if (!a) return a;
  // Saving a pronunciation writes the brand kit; the film uses it only once chosen (select_pronunciation_dictionary).
  a.dictionary_path = BRAND;
  a.dictionary_in_use = dictChoice[path] ?? null;
  a.dictionary_options = dictOptions(path);
  for (const l of a.lines) {
    l.written_sha256 = hex64(`written|${l.text}`);
    const want = picks[`${path}|${l.id}`];
    if (want != null && l.takes.some((t) => t.seed === want)) for (const t of l.takes) t.picked = t.seed === want;
  }
  // One line with three takes, to show Pick another take.
  const third = a.lines.find((l) => l.n === 14);
  if (third && third.takes.length === 2) third.takes.push({ ...third.takes[1], seed: 207, path: third.takes[1].path.replace("-107.wav", "-207.wav"), picked: picks[`${path}|${third.id}`] === 207 });
  return a;
}

/* ------------------------------------------------------------ Machines: results folders recovery could not settle */

const DATA = "C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders";
const kept = new Set<string>();
let unsavedOnce = false;
/** ?keep=hidden: the set Keep couldn't move yet, which the next Check again moves into view (under a suffixed name). */
let hiddenKept: string | null = null;
/** ?recovery=4: sets kept one by one (by their own hidden folders), and the first Keep of each named here fails unsaved. */
const keptSets = new Set<string>();
const failedOnce = new Set<string>();
const NOTE_F = `${DATA}\\test-render-4f4f0001`;
const NOTE_G = `${DATA}\\test-render-4f4f0002`;
/** The sixth bridge pass's kinds: what recovery could not settle, minus folders whose earlier results were kept.
 *  ?recovery=3: one folder only, whose earlier results can be kept (its line is the last).
 *  ?recovery=4: two hidden sets beside one unreadable note (one line each), and a second folder with the note's own line and
 *  a set kept beside it. */
function recoveryLeft() {
  if (q().get("recovery") === "4")
    return [
      { pending: "unreadable_journal", folder: NOTE_F, earlier: `${DATA}\\.test-render-4f4f0001.old-aaaa` },
      { pending: "unreadable_journal", folder: NOTE_F, earlier: `${DATA}\\.test-render-4f4f0001.old-bbbb` },
      { pending: "unreadable_journal", folder: NOTE_G, earlier: null },
      { pending: "earlier_kept", folder: NOTE_G, earlier: `${DATA}\\.test-render-4f4f0002.old-cccc` },
    ].filter((u) => !keptSets.has(u.earlier ?? u.folder));
  if (q().get("recovery") === "3") return [{ pending: "earlier_kept", folder: `${DATA}\\test-render-9d4e2b10`, earlier: `${DATA}\\.test-render-9d4e2b10.old-6c1f` }].filter((u) => !kept.has(u.folder));
  return [
    { pending: "earlier_kept", folder: `${DATA}\\test-render-5c1e0d2a`, earlier: `${DATA}\\.test-render-5c1e0d2a.aside` },
    { pending: "unreadable_journal", folder: `${DATA}\\test-render-0f93b7e4`, earlier: `${DATA}\\.test-render-0f93b7e4.aside` },
    { pending: "inaccessible", folder: `${DATA}\\test-render-77aa01c9`, earlier: null },
    { pending: "recovery_unavailable", folder: `${DATA}\\.publish.lock`, earlier: null },
  ].filter((u) => !kept.has(u.folder));
}

/* ------------------------------------------------------------ the Director's film edits (S10) */

/** The window's mode each Director message was sent with, for the checks. */
const modes: string[] = [];
export const directorModes = () => [...modes];
const waiting = new Map<string, (answer: string) => unknown>();

/**
 * A Director message that edits the film, simulated as rw-core admits it:
 * "remove scene N" always asks first; "move scene N to the end" asks only in
 * Manual. A confirmation is a question with source film_edit_confirmation and
 * the engine's target; Apply makes the edit, attributed to the Director.
 * Anything else goes on to slice 3's Director.
 */
/** Director turns of this mock that are still running, by request id (director_mode and director_stop reach them). */
const running = new Map<string, { turn: Record<string, unknown>; stop: boolean }>();
/** Every mode a running turn was switched to (director_mode), for the checks. */
const switches: string[] = [];
export const directorSwitches = () => [...switches];
const later = (ms: number) => new Promise((r) => setTimeout(r, ms));
const ask = (path: string, turn: Record<string, unknown>, target: Record<string, unknown>, scene: string | null): Promise<string> => {
  const questions = turn.questions as Record<string, unknown>[];
  const qid = `${turn.request_id}-q${questions.length + 1}`;
  const command = String(target.command);
  const question = `This edit needs confirmation under the current film settings.\nApply ${command} to this film?\n${JSON.stringify({ target, requested: target }, null, 2)}`;
  const options = ["Apply this edit", "Keep the film unchanged"];
  const row = { id: qid, text: question, options, allow_text: false, scene_id: scene, source: "film_edit_confirmation", answer: null as string | null, target };
  questions.push(row);
  turn.status = "awaiting_user";
  void import("@tauri-apps/api/event").then(({ emit }) =>
    emit("director-event", { film: path, event: { event: "NeedsAnswer", status: "awaiting_user", stage: "director", request_id: turn.request_id, question_id: qid, provider: turn.provider, scene_id: scene, question, options, allow_text: false, source: "film_edit_confirmation", target } }),
  );
  return new Promise((done) =>
    waiting.set(qid, (answer) => {
      row.answer = answer;
      turn.status = "running";
      done(answer);
      return turn;
    }),
  );
};

/**
 * "Move scene 1 to the end, then scene 2 too" (S10 review): two edits in one
 * turn, 2.5 s apart. Each edit reads the turn's mode when it is made, as the
 * host does: switched to Manual (director_mode) meanwhile, the second asks.
 * Stop between them ends the turn "stopped" with the first edit listed.
 */
async function directorTwice(path: string, ids: string[], turn: Record<string, unknown>, provider: "codex" | "claude"): Promise<unknown> {
  const run = { turn, stop: false };
  running.set(String(turn.request_id), run);
  const edits: Record<string, unknown>[] = [];
  const move = async (id: string, n: number) => {
    const order = currentIds(path, ids);
    if (turn.manual) {
      const answer = await ask(path, turn, { command: "move_scene", scene_id: id, before_scene_id: null }, id);
      if (answer !== "Apply this edit") return false;
    }
    (ops[path] ??= []).push({ kind: "move", id, before: null, from: order[order.indexOf(id) + 1] ?? null, by: provider });
    redo[path] = [];
    bump(path);
    edits.push({ call_id: `call-${n}`, command: "move_scene", entry: { command: "move_scene", actor: "director", provider, scene_id: id } });
    return true;
  };
  try {
    await later(300);
    await move(ids[0], 1);
    await later(2500);
    if (run.stop) return Object.assign(turn, { status: "stopped", edits });
    const second = await move(ids[1], 2);
    return Object.assign(turn, { status: "done", edits, reply: second ? "Moved scenes 1 and 2 to the end." : "Moved scene 1 to the end and left scene 2 where it is.", tokens: 4020 });
  } finally {
    running.delete(String(turn.request_id));
  }
}

function director(args: Record<string, unknown>, baseIds: (path: string) => string[]): unknown {
  const path = String(args.path);
  const text = String(args.text);
  const mode = args.mode === "manual" ? "manual" : "auto";
  modes.push(mode);
  if (/then scene 2 too/i.test(text)) {
    const provider = args.provider === "claude" ? "claude" : "codex";
    const turn = {
      request_id: String(args.requestId), provider, status: "running", started_ms: Date.now(), text, reply: null as string | null, attachments: [], manual: mode === "manual",
      options: { model: (args.model as string) ?? null, effort: (args.effort as string) ?? null, behavior: String(args.behavior) }, model: provider === "claude" ? "claude-opus-5-5" : "gpt-6.2-sol", effort: provider === "claude" ? "high" : "medium", tokens: null as number | null,
      questions: [] as Record<string, unknown>[], sign_in_reason: null, error: null, edits: [] as unknown[],
    };
    void import("@tauri-apps/api/event").then(({ emit }) => emit("director-event", { film: path, event: { event: "director_started", stage: "director", status: "preparing", request_id: turn.request_id, provider } }));
    return directorTwice(path, currentIds(path, baseIds(path)), turn, provider);
  }
  const remove = /remove scene (\d+)/i.exec(text);
  const move = /move scene (\d+) to the end/i.exec(text);
  const asset = /remove (assets\/[^\r\n]+)/i.exec(text);
  if (!remove && !move && !asset) return undefined;
  const ids = currentIds(path, baseIds(path));
  const id = ids[Number((remove ?? move)?.[1]) - 1];
  if (!asset && !id) return undefined;
  const provider = args.provider === "claude" ? "claude" : "codex";
  const turn = {
    request_id: String(args.requestId), provider, status: "running", started_ms: Date.now(), text, reply: null as string | null, attachments: [], manual: mode === "manual",
    options: { model: (args.model as string) ?? null, effort: (args.effort as string) ?? null, behavior: String(args.behavior) }, model: provider === "claude" ? "claude-opus-5-5" : "gpt-6.2-sol", effort: provider === "claude" ? "high" : "medium", tokens: null as number | null,
    questions: [] as Record<string, unknown>[], sign_in_reason: null, error: null,
  };
  if (asset) {
    const target = { command: "asset_remove", file: asset[1], expected_id: "a".repeat(64) };
    return ask(path, turn, target, null).then((answer) => Object.assign(turn,
      answer === "Apply this edit"
        ? { status: "provider_limit", edits: [{ call_id: "call-remove", command: "asset_remove" }], resets_at: null }
        : { status: "done", edits: [], reply: "Kept the file." }));
  }
  const op: Op = remove ? { kind: "remove", id, before: ids[ids.indexOf(id) + 1] ?? null, by: provider } : { kind: "move", id, before: null, from: ids[ids.indexOf(id) + 1] ?? null, by: provider };
  const apply = () => {
    (ops[path] ??= []).push(op);
    redo[path] = [];
    bump(path);
    return Object.assign(turn, { status: "done", reply: remove ? `Removed scene ${remove[1]}. Edit > Undo puts it back.` : `Moved scene ${move![1]} to the end.`, tokens: 3810 });
  };
  const confirm = remove || mode === "manual";
  if (!confirm) return new Promise((r) => setTimeout(() => r(apply()), 300));
  // As rw-core names a removal: the scene's own words and settings, bounded (S10 review).
  const target = remove
    ? { command: "remove_scene", scene_id: id, template: "title", preview: { narration: [`The words scene ${id} speaks, as the film has them now.`], sentence_count: 1, params: { title: `Scene ${id}` } } }
    : { command: "move_scene", scene_id: id, before_scene_id: null };
  const command = target.command;
  const qid = `${turn.request_id}-q1`;
  const question = `This edit needs confirmation under the current film settings.\nApply ${command} to this film?\n${JSON.stringify({ target, requested: target }, null, 2)}`;
  const options = ["Apply this edit", "Keep the film unchanged"];
  turn.status = "awaiting_user";
  turn.questions.push({ id: qid, text: question, options, allow_text: false, scene_id: id, source: "film_edit_confirmation", answer: null, target });
  return new Promise((resolve) => {
    setTimeout(() => {
      void import("@tauri-apps/api/event").then(({ emit }) =>
        emit("director-event", { film: path, event: { event: "NeedsAnswer", status: "awaiting_user", stage: "director", request_id: turn.request_id, question_id: qid, provider, scene_id: id, question, options, allow_text: false, source: "film_edit_confirmation", target } }),
      );
      waiting.set(qid, (answer) => {
        turn.questions[0].answer = answer;
        setTimeout(() => resolve(answer === "Apply this edit" ? apply() : Object.assign(turn, { status: "done", reply: "Left the film as it is.", tokens: 2950 })), 300);
        return turn;
      });
    }, 300);
  });
}

/** Keep earlier results, as rw-bridge answers it for the preview's lists. */
function keepNow(args: Record<string, unknown>): unknown {
  // The item's own folder and its own earlier folder, as recovery reported them; anything else is refused.
  const folder = String(args.folder);
  if (q().get("recovery") === "4") return keepFour(folder, (args.earlier as string | null) ?? null);
  const item = recoveryLeft().find((u) => u.folder === folder);
  (window as unknown as { __keepArgs?: unknown }).__keepArgs = { folder: args.folder, earlier: args.earlier };
  if (!item || (item.earlier ?? null) !== (args.earlier ?? null)) throw { kind: "transfer", title: "Those earlier results aren't beside the folder any more", detail: "Nothing was moved or deleted.", fix: "Choose Check again." };
  // ?keep=unsaved: the first Keep can neither record the choice nor move the set (rw-bridge unrecorded_keep).
  if (q().get("keep") === "unsaved" && !unsavedOnce) {
    unsavedOnce = true;
    throw {
      kind: "transfer",
      title: "Your choice to keep earlier results wasn't saved",
      detail: `Reelwright couldn't save your choice to keep these earlier results, and couldn't move them where you can see them: ${String(args.earlier)}. Windows refused both (a program may have a file in them open, or the folder may not let Reelwright write). They are still where they were, hidden beside the results folder. Only this open copy of Reelwright knows to keep them: nothing on disk records your choice, so after Reelwright is closed, or if another copy of Reelwright uses the same data folder, they may be treated as replaced results and deleted once Windows lets go of them.`,
      fix: "First copy the hidden folder named above somewhere safe. Then, with Reelwright still open, close any program using that folder and choose Keep earlier results again.",
    };
  }
  kept.add(folder);
  // One set moved into view; the other has a file open, so it stays hidden and marked, and its note is set aside.
  if (folder.endsWith("0f93b7e4")) return { now_at: [], still_hidden: [`${DATA}\\.test-render-0f93b7e4.old-3a9c`], note_set_aside: `${DATA}\\.test-render-0f93b7e4.note-77b1`, note_stays: null, unlisted: [] };
  // ?keep=hidden: a file in the set is open, so it stays hidden (recorded as kept) until the next Check again.
  if (q().get("keep") === "hidden") {
    hiddenKept = String(args.earlier);
    return { now_at: [], still_hidden: [hiddenKept], note_set_aside: null, note_stays: null, unlisted: [] };
  }
  // ?keep=unlisted: nothing could record where the set is, so nothing will list it again by itself.
  if (q().get("keep") === "unlisted") return { now_at: [], still_hidden: [String(args.earlier)], note_set_aside: null, note_stays: `${folder}.publish`, unlisted: [String(args.earlier)] };
  return { now_at: [`${folder}-earlier-ab12`], still_hidden: [], note_set_aside: null, note_stays: null, unlisted: [] };
}

/** Keep for ?recovery=4, as rw-bridge answers it: one set by its own hidden folder (the note is set aside once every set
 *  there is indexed, which a set whose choice wasn't saved is not), or the whole folder (every set kept, the note set aside). */
function keepFour(folder: string, earlier: string | null): unknown {
  (window as unknown as { __keepArgs?: unknown }).__keepArgs = { folder, earlier };
  const line = recoveryLeft().find((u) => u.folder === folder && u.earlier === earlier);
  if (!line) throw { kind: "transfer", title: "Those earlier results aren't beside the folder any more", detail: "Nothing was moved or deleted.", fix: "Choose Check again." };
  const key = earlier ?? folder;
  if (q().get("keep") === "unsaved" && (key.endsWith("old-aaaa") || key.endsWith("old-cccc")) && !failedOnce.has(key)) {
    failedOnce.add(key);
    throw {
      kind: "transfer",
      title: "Your choice to keep earlier results wasn't saved",
      detail: `Reelwright couldn't save your choice to keep these earlier results, and couldn't move them where you can see them: ${key}. Only this open copy of Reelwright knows to keep them.`,
      fix: "First copy the hidden folder named above somewhere safe. Then, with Reelwright still open, close any program using that folder and choose Keep earlier results again.",
    };
  }
  const leaf = folder.split("\\").pop();
  if (earlier) {
    keptSets.add(earlier);
    return { now_at: [`${DATA}\\${leaf}-earlier-${earlier.slice(-4)}`], still_hidden: [], note_set_aside: `${DATA}\\.${leaf}.publish-kept-01`, note_stays: null, unlisted: [] };
  }
  // The whole folder: every set there kept, and the note set aside.
  const sets = recoveryLeft().filter((u) => u.folder === folder && u.earlier);
  for (const u of recoveryLeft().filter((u) => u.folder === folder)) keptSets.add(u.earlier ?? u.folder);
  return { now_at: sets.map((u) => `${DATA}\\${leaf}-earlier-${u.earlier!.slice(-4)}`), still_hidden: [], note_set_aside: `${DATA}\\.${leaf}.publish-kept-02`, note_stays: null, unlisted: [] };
}

/* ------------------------------------------------------------ commands */

export function answer(cmd: string, args: Record<string, unknown>, baseIds: (path: string) => string[]): unknown {
  const path = String(args.path ?? "");
  switch (cmd) {
    case "stage_review": {
      const stage = String(args.stage) as StageId;
      const r = presented[`${path}|${stage}`];
      if (!r) refuse(`The ${stage} has not stopped for review`, `The film was not made with the ${stage} set to stop or tell you, so there is nothing to approve.`, "Set it in Film > Review settings, then make the film.", "review");
      if (r!.revision !== revisionOf(path, stage)) refuse(`The ${stage} is out of date`, `The film changed since the ${stage} was made, so this review no longer matches it.`, "Make the film again; it stops here with the new version.", "review");
      return { stage, revision: r!.revision, approved: approvedRev[`${path}|${stage}`] === r!.revision, content: r!.content };
    }
    case "stage_approve": {
      const stage = String(args.stage) as StageId;
      const revision = String(args.revision);
      if (staleOnce === stage) {
        // Someone else changed the step's files after this review was shown.
        staleOnce = null;
        bump(path);
        presented[`${path}|${stage}`] = { ...presented[`${path}|${stage}`], revision: revisionOf(path, stage) };
      }
      const now = revisionOf(path, stage);
      const ok = revision === now && presented[`${path}|${stage}`]?.revision === now;
      approvals.push({ path, stage, revision, ok });
      if (!ok) refuse(`The ${stage} changed after you reviewed it`, `The film's files for the ${stage} are not the ones this review showed, so approving would pass something you have not seen.`, "The review is read again now; look at it once more, then approve.", "review");
      const key = `${path}|${stage}`;
      const already = approvedRev[key] === now;
      approvedRev[key] = now;
      return already ? "already" : "approved";
    }
    case "scene_add": {
      const line = String(args.line ?? "").trim();
      if (!/[.!?]$/.test(line) || /\d/.test(line)) refuse("Write the line as one whole sentence", "A narration line is one sentence that ends with a full stop, question mark or exclamation mark, with numbers written as words.", "Change the line and try again, for example: Count first, then order.");
      const ids = currentIds(path, baseIds(path));
      let n = 1;
      while (ids.includes(`s${String(n).padStart(2, "0")}`)) n++;
      const id = `s${String(n).padStart(2, "0")}`;
      (ops[path] ??= []).push({ kind: "add", id, before: (args.before as string | null) ?? null, line });
      redo[path] = [];
      bump(path);
      return id;
    }
    case "scene_move": {
      const ids = currentIds(path, baseIds(path));
      const id = String(args.scene);
      if (!ids.includes(id)) refuse("That scene is not in the script any more", "The script changed since the Scenes list was read.", "The list is read again now; try once more.");
      const from = ids[ids.indexOf(id) + 1] ?? null;
      (ops[path] ??= []).push({ kind: "move", id, before: (args.before as string | null) ?? null, from });
      redo[path] = [];
      bump(path);
      return null;
    }
    case "scene_remove": {
      const ids = currentIds(path, baseIds(path));
      const id = String(args.scene);
      if (ids.length <= 1) refuse("A film needs at least one scene", "Removing this scene would leave the film empty.", "Add another scene first, or change this one in Script review.");
      (ops[path] ??= []).push({ kind: "remove", id, before: ids[ids.indexOf(id) + 1] ?? null });
      redo[path] = [];
      bump(path);
      return null;
    }
    case "take_pick": {
      picks[`${path}|${args.sentence}`] = Number(args.seed);
      bump(path);
      return null;
    }
    case "film_undo": {
      const from = args.redo ? redo[path] : ops[path];
      const op = from?.pop();
      if (!op) return null;
      (args.redo ? (ops[path] ??= []) : (redo[path] ??= [])).push(op);
      bump(path);
      return `${args.redo ? "Redid" : "Undid"} the ${opWords(op)} · ${whoMade(op)}`;
    }
    case "film_undo_state": {
      const last = (ops[path] ?? []).at(-1);
      const next = (redo[path] ?? []).at(-1);
      return { undo: last ? `Undo ${opWords(last)} · ${whoMade(last)}` : null, redo: next ? `Redo ${opWords(next)} · ${whoMade(next)}` : null };
    }
    case "director_send":
      return director(args, baseIds);
    case "director_mode": {
      const run = running.get(String(args.requestId));
      if (!run) return undefined;
      switches.push(String(args.mode));
      run.turn.manual = args.mode === "manual";
      return { ...run.turn };
    }
    case "director_stop": {
      const run = running.get(String(args.requestId));
      if (!run) return undefined;
      run.stop = true;
      run.turn.status = "stopping";
      return { ...run.turn };
    }
    case "director_answer": {
      const go = waiting.get(String(args.questionId));
      if (!go) return undefined;
      waiting.delete(String(args.questionId));
      return go(String(args.answer));
    }
    case "pronounce_suggest": {
      const word = String(args.word);
      const w = q().get("writer");
      if (w === "none") return { word, status: "writer_unavailable", candidates: [], provider: null, model: null, effort: null, reason: null };
      if (w === "signin") return { word, status: "needs_sign_in", candidates: [], provider: "codex", model: null, effort: null, reason: "expired" };
      if (q().get("suggest") === "slow") {
        // A suggestion that takes a while: it can be stopped once it has started.
        return new Promise((finish) => {
          const run = { word, started: false, finish: finish as (v: unknown) => void };
          suggesting = run;
          setTimeout(() => void (run.started = true), 300);
          setTimeout(() => {
            if (suggesting !== run) return;
            suggesting = null;
            finish({ word, status: "done", candidates: [`${word}-uh`, `${word}ee`, `${word}ah`, `${word} ee`, `${word}-oh`, `${word}ay`], provider: "codex", model: "gpt-6.1-sol", effort: "medium", reason: null });
          }, 8000);
        });
      }
      const candidates = word.toUpperCase() === "GIF" ? ["Jif", "Ghif", "Jee Eye Eff", "G I F", "Jiff", "Giff"] : [`${word}-uh`, `${word}ee`, `${word}ah`, `${word} ee`, `${word}-oh`, `${word}ay`];
      return new Promise((r) => setTimeout(() => r({ word, status: "done", candidates, provider: "codex", model: "gpt-6.1-sol", effort: "medium", reason: null }), 600));
    }
    case "results_recovery":
    case "results_recover": {
      // How many times general recovery was asked for (Check again), for the checks.
      const w = window as unknown as { __recoverCalls?: number };
      if (cmd === "results_recover") w.__recoverCalls = (w.__recoverCalls ?? 0) + 1;
      if (!["2", "3", "4"].includes(q().get("recovery") ?? "")) return undefined;
      // ?keep=hidden: Check again moves the set Keep left hidden into view, and says where (rw-bridge Recovery::shown).
      if (cmd === "results_recover" && hiddenKept) {
        const earlier = hiddenKept;
        hiddenKept = null;
        return { settled: 1, unresolved: recoveryLeft(), shown: [{ folder: `${DATA}\\test-render-9d4e2b10`, earlier, now_at: `${DATA}\\test-render-9d4e2b10-earlier-6c1f0000aaaa` }] };
      }
      return { settled: 0, unresolved: recoveryLeft(), shown: [] };
    }
    case "results_keep_earlier":
      // ?keep=slow: Keep takes a moment, so a check can see Check again and the other lines wait for it.
      if (q().get("keep") === "slow") return new Promise((done) => setTimeout(() => done(keepNow(args)), 1500));
      return keepNow(args);
    case "pronounce_stop": {
      // Nothing to stop until the engine has admitted the suggestion (a moment after the click).
      if (!suggesting || !suggesting.started) return false;
      const run = suggesting;
      suggesting = null;
      run.finish({ word: run.word, status: "cancelled", candidates: [], provider: "codex", model: null, effort: null, reason: null });
      return true;
    }
    case "pronounce_select_dictionary": {
      const choice = args.dictionary == null ? null : String(args.dictionary);
      if (choice != null && !dictOptions(String(args.path)).some((o) => o.path === choice && o.exists)) throw { kind: "refused", title: "That is not one of the brand kit dictionaries", detail: "Only this project's brand kit dictionary or the shared one can be used.", fix: "Save a pronunciation first, then choose the dictionary." };
      dictChoice[String(args.path)] = choice;
      return null;
    }
    case "writer_cancel":
      return { ok: true, stage: "script", event: "RequestCancelled", status: "cancelled", request_id: args.requestId, provider: "codex" };
    default:
      return undefined;
  }
}
