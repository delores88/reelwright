// What the menus, shortcuts, buttons and docks do. Every action is a named
// command (commands.ts) so the menu bar, the keyboard and, later, the
// Director's engine tools all reach the same thing (UX section 8).
import { createSignal } from "solid-js";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { inTauri, onStub, studio, type AudioLine, type DirectorTurn, type Gathered, type LibFilm, type LibLocation, type StageId, type Take, type Writer } from "../engine";
import type { RecycleAsk, ShortCut } from "../engine";
import { closeFilm, film, openFilm, reloadFilm, sceneAt, seek, selected as selectedScenes, setFilm, setSelected as setSelectedScenes } from "../state/film";
import { lib, scan, selectedFilms, setLib } from "../state/library";
import { loadPrefs, stripPreamble } from "../state/prefs";
import { isOpen, MANUAL_DOCKS, setDock, setUi, toggleCollapsed, ui, type DockId, type View } from "../state/ui";
import { pinnedIds, release } from "../state/settings";
import { handCount, releaseAllHand } from "../state/pins";
import { captionsFor } from "../state/film02";
import { film02, type AspectRatio } from "../engine/film02";
import { addParts, chat, chosenProvider, hooks, onAttachWarning, setChat, startInComposer, setFocusTick, syncMode, writerChoices, type Attachment } from "../state/chat";
import { applyJob, jobFor, jobHooks, lastJobFor, STAGE_WORDS, watchJobs } from "../state/jobs";
import { closeReview, forgetGates, loadAudio, loadBoard, loadGate, loadReview, openAudio, openBoard, openReview, openStageArea, review, setReview, type Area } from "../state/review";
import { recorder, startRecording, stopRecording } from "../studio/recorder-state";
import { frameFrom, play, playing as playerPlays, shuttle, stop as stopPlayer, toggle as togglePlay } from "../studio/player-state";
import { act } from "../state/updates";
import { lineLabel, loadOpinion, nameOf, opinion, otherOf, secondOpinionOn, setOpinion } from "../state/opinion";
import { editHooks } from "../state/edit";
import { addMedia, mediaHooks } from "../state/media";
import { placeArea } from "../state/places";
import { followMoves } from "../state/moved";

/* ------------------------------------------------------------ status line */

/**
 * The status bar's notice. Most go on a timer: 6 s, which reads about 90 characters at 15 a second, and 1 s more
 * for each 15 past that; it waits while the pointer is on the notice. `stays`: "click", the result of a delete or a
 * move the user asked for, stays until the next notice or a click anywhere; "next" (a playable preview being made)
 * stays until the next notice.
 */
export type Notice = { text: string; tone: "info" | "stub"; stays?: "click" | "next" };
export const [notice, setNotice] = createSignal<Notice | null>(null);
let noticeTimer = 0;
/** When the timed notice goes; how long it had left when the pointer came onto it; whether the pointer is on it. */
let noticeEnds = 0;
let noticeLeft = 0;
let noticeHeld = false;
/** How long a timed notice shows. */
export const noticeMs = (text: string) => Math.max(6000, Math.round((text.length / 15) * 1000));
function noticeAfter(ms: number) {
  window.clearTimeout(noticeTimer);
  noticeEnds = Date.now() + ms;
  noticeTimer = window.setTimeout(clearNotice, ms);
}
function clearNotice() {
  window.clearTimeout(noticeTimer);
  // The notice's line goes with it, and with it the pointer's place on it.
  noticeHeld = false;
  setNotice(null);
}
/** The pointer came onto the notice (true) or left it: a timed notice waits while it is there, then gets what it had left (2 s at least). */
export function holdNotice(on: boolean) {
  noticeHeld = on;
  const n = notice();
  if (!n || n.stays) return;
  if (on) {
    window.clearTimeout(noticeTimer);
    noticeLeft = Math.max(0, noticeEnds - Date.now());
  } else noticeAfter(Math.max(2000, noticeLeft));
}
// A result that stays until a click goes with the next one, anywhere in the window.
if (typeof document !== "undefined") document.addEventListener("pointerdown", () => notice()?.stays === "click" && clearNotice(), true);
/** The status bar's recent notices, oldest first (Help > Send a report offers them, redacted). */
export const recentNotices: { at: number; text: string }[] = [];
// Footage and masters the player can't open play from a preview copy (0.6.0, rw_studio::playable).
// Making one can take a while for long 4K footage, so the status bar says so until it's ready.
const CODECS: Record<string, string> = { prores: "ProRes", dnxhd: "DNxHR", cfhd: "CineForm", h264: "H.264", hevc: "HEVC" };
if (inTauri()) {
  void import("@tauri-apps/api/event").then(({ listen }) => {
    void listen<{ file: string; codec: string | null; pix_fmt: string | null }>("preview-making", (e) => {
      const name = e.payload.file.split("/").pop() ?? e.payload.file;
      const what = [CODECS[e.payload.codec ?? ""] ?? e.payload.codec, e.payload.pix_fmt?.includes("10") ? "10-bit" : null].filter(Boolean).join(" ");
      window.clearTimeout(noticeTimer);
      setNotice({ text: `Making a playable preview of ${name}${what ? ` (${what})` : ""}. Edits and renders use the original.`, tone: "info", stays: "next" });
    });
    void listen("preview-ready", () => tell("Preview ready. Edits and renders still use the original."));
  });
}
export function tell(text: string, tone: "info" | "stub" = "info", stays?: "click") {
  recentNotices.push({ at: Date.now(), text });
  if (recentNotices.length > 40) recentNotices.splice(0, recentNotices.length - 40);
  setNotice({ text, tone, stays });
  window.clearTimeout(noticeTimer);
  if (stays) return;
  // Under the pointer it waits, and starts its time when the pointer leaves.
  if (noticeHeld) noticeLeft = noticeMs(text);
  else noticeAfter(noticeMs(text));
}
onStub(({ label, command }) => tell(`Not built yet: ${label} (${command})`, "stub"));
onAttachWarning((text) => tell(text));
const why = (e: unknown, fallback: string) => {
  const err = e as { title?: string; detail?: string };
  return err.title ? `${err.title}. ${err.detail ?? ""}` : fallback;
};

export async function refreshJobs() {
  await watchJobs();
}

/* ------------------------------------------------------------ workspaces */

export function show(view: View) {
  setUi("view", view);
  if (view === "library") void scan();
}
export async function openFromLibrary() {
  const sel = selectedFilms();
  if (!sel.length) return;
  await openLibFilm(sel[0]);
}
/** Open a Library film in the Studio (the navigator, the chats page, the Library). */
export async function openLibFilm(f: LibFilm) {
  try {
    closeReview();
    forgetGates();
    await openFilm(f.path, f.name, f.review ?? "");
    setUi("view", "studio");
    await loadReview(f.path);
    void refreshUndo();
    // A film left earlier this run comes back with the review area it had open (state/places.ts);
    // otherwise a film waiting on its script review opens on it.
    const area = placeArea(f.path);
    if (area !== undefined) {
      if (area) void openArea(area);
    } else if (review.data?.gate.state === "review" || review.data?.gate.state === "draft") setReview({ open: true, area: "script" });
  } catch (e) {
    tell(why(e, "That film could not be opened."));
  }
}
/** Open a review area by its name. */
function openArea(area: Area) {
  if (area === "script") return openReview();
  if (area === "board") return openBoard();
  if (area === "audio") return openAudio();
  return openStageArea(area);
}
export function closeCurrentFilm() {
  letFilmGo();
  show("library");
}
/** Close the open film where you are: its player, review and gates. */
function letFilmGo() {
  stopPlayer();
  closeReview();
  forgetGates();
  closeFilm();
  // Closed on purpose: the next start opens the Library, not this film.
  setUi("lastFilm", null);
}

/* ------------------------------------------------------------ Auto and Manual */

export const [askRelease, setAskRelease] = createSignal(false);
/** What the user set by hand: the film's settings, and the values on the edit's clips and in Finish. */
export const byHandCount = () => pinnedIds().length + handCount();
export function setMode(mode: "auto" | "manual") {
  if (mode === ui.mode) return;
  if (mode === "auto" && byHandCount()) setAskRelease(true);
  setUi("mode", mode);
  // A Director message running now follows the switch from its next edit (S10 review).
  void syncMode();
}
export function releaseAll() {
  for (const id of pinnedIds()) release(id);
  // The values stay; the film's chat may set them again.
  releaseAllHand();
  setAskRelease(false);
}
/** "Switch to Manual" from a readout value: Manual, with that setting's dock open. */
export function manualFor(dock: DockId) {
  setMode("manual");
  setDock(dock, true);
}
/**
 * Open a panel and show it: unfolded, scrolled into view and marked for a moment (0.9.0). Publish...
 * toggled its panel, so on a window where it was already open it closed it, and where it opened out of
 * sight nothing seemed to happen.
 */
export function showPanel(d: DockId) {
  setDock(d, true);
  if (ui.collapsed.includes(d)) toggleCollapsed(d);
  setTimeout(() => {
    const el = document.querySelector<HTMLElement>(`[data-dock="${d}"]`);
    if (!el) return;
    el.scrollIntoView({ block: "nearest", inline: "nearest" });
    el.classList.add("fnd-hit");
    setTimeout(() => el.classList.remove("fnd-hit"), 1600);
  }, 120);
}
export function openManualDocks() {
  for (const d of MANUAL_DOCKS) setDock(d, true);
}

/* ------------------------------------------------------------ window */

export function windowDo(op: "minimize" | "maximize" | "close") {
  if (!inTauri()) return;
  const w = getCurrentWindow();
  void (op === "minimize" ? w.minimize() : op === "maximize" ? w.toggleMaximize() : w.close());
}

/* ------------------------------------------------------------ player */

export { playing } from "../studio/player-state";
export function transport(op: "play" | "first" | "last" | "prev" | "next" | "prevScene" | "nextScene" | "back" | "fwd" | "J" | "K" | "L") {
  if (!film.path) return;
  const i = sceneAt(film.playhead);
  if (op === "play") togglePlay();
  if (op === "J" || op === "K" || op === "L") shuttle(op);
  if (op === "first") seek(0);
  if (op === "last") seek(film.total);
  // A frame step stops the player first, so the frame stepped to holds.
  if ((op === "prev" || op === "next") && playerPlays()) stopPlayer();
  if (op === "prev") seek(frameFrom(film.playhead, -1));
  if (op === "next") seek(frameFrom(film.playhead, 1));
  if (op === "back") seek(film.playhead - 1);
  if (op === "fwd") seek(film.playhead + 1);
  if (op === "prevScene") seek(film.playhead - film.scenes[i].start > 0.5 ? film.scenes[i].start : film.scenes[Math.max(0, i - 1)]?.start ?? 0);
  if (op === "nextScene") seek(film.scenes[Math.min(film.scenes.length - 1, i + 1)]?.start ?? film.total);
}
export function playFilm() {
  if (!film.path) return;
  closeReview();
  setUi("view", "studio");
  seek(0);
  play(1);
}

/* ------------------------------------------------------------ notes */

/** N: a note at the playhead. Opens the Notes tab with its field ready. */
export function addNote() {
  if (!film.path) return;
  stopPlayer();
  setDock("notes", true);
  setUi("directorTab", "notes");
  setNoteFocus((n) => n + 1);
}
export const [noteFocus, setNoteFocus] = createSignal(0);
export async function saveNote(text: string, t = film.playhead) {
  if (!film.path || !text.trim()) return;
  try {
    setFilm("notes", await studio.noteAdd(film.path, t, text));
  } catch (e) {
    tell(why(e, "The note could not be saved."));
  }
}
export async function noteState(n: number, state: "open" | "act" | "fixed") {
  if (!film.path) return;
  try {
    setFilm("notes", await studio.noteSet(film.path, n, state));
  } catch (e) {
    tell(why(e, "The note could not be changed."));
  }
}

/* ------------------------------------------------------------ making the film */

/** The AI that writes the script: the composer's choice, or Auto's pick (Claude whenever it is signed in, else Codex). */
export const scriptProvider = chosenProvider;

/**
 * Make the open film (or `path`) with the review settings and the composer's
 * choices for the writer: its model, effort and behavior, and `files` (the
 * composer's attachments when none are given). The files go when the writer
 * writes a new script; the chat shows them as sent.
 */
export async function makeFilm(path: string | null = film.path, files?: Attachment[], provider: "claude" | "codex" = scriptProvider(), opts: { writer?: Writer } = {}) {
  if (!path) return;
  if (jobFor(path)) return tell("This film is already being made. Its progress is in the Jobs panel.");
  const sending = files ?? [];
  try {
    // `opts.writer`: exactly these choices instead of the composer's (a request carrying on).
    const writer = opts.writer ? structuredClone(opts.writer) : writerChoices(sending);
    // The review settings for every step go with each make (Film > Review settings).
    const job = await studio.make(path, provider, ui.reviewScript, writer, { ...ui.reviews }, captionsFor(path));
    applyJob(job);
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    tell(why(e, "The film could not be started."));
    if (err.title) addParts(path, { kind: "reply", text: `**${err.title}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
  }
}
/**
 * A usage-limit or sign-in card's Try again: exactly the paused request the card names, on the same
 * provider. The host checks that it is still the film's paused request (a stale card starts nothing)
 * and passes no writer choices, so rw-agents keeps the request's own model, effort, behavior, files
 * and time limit. "moved_on" when the film's writer is no longer on that request.
 */
export async function resumeWriter(path: string, request: string, provider: "claude" | "codex"): Promise<"started" | "moved_on" | "failed"> {
  if (jobFor(path)) {
    tell("This film is already being made. Its progress is in the Jobs panel.");
    return "failed";
  }
  try {
    applyJob(await studio.make(path, provider, ui.reviewScript, structuredClone(CARRY_ON), { ...ui.reviews }, captionsFor(path), request));
    return "started";
  } catch (e) {
    const err = e as { kind?: string; title?: string; detail?: string; fix?: string };
    tell(why(e, "The script request could not be resumed."));
    if (err.title) addParts(path, { kind: "reply", text: `**${err.title}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
    return err.kind === "stale_request" ? "moved_on" : "failed";
  }
}
export async function stopJob(id: string) {
  try {
    if ((await studio.stop(id)) === "already_finished") tell("It had already finished, so nothing was stopped.");
  } catch (e) {
    tell(why(e, "The job could not be stopped."));
  }
}

/** What Undo and Redo would take back now, and who made it (the Edit menu shows it). */
export const [undoLabels, setUndoLabels] = createSignal<{ undo: string | null; redo: string | null }>({ undo: null, redo: null });
export async function refreshUndo() {
  if (!film.path) return setUndoLabels({ undo: null, redo: null });
  try {
    setUndoLabels(await studio.undoState(film.path));
  } catch {
    setUndoLabels({ undo: null, redo: null });
  }
}
/**
 * Ask for changes on a first draft ended (0.3.1): the review was read again. A
 * revised draft has a new revision, and Approve now sends that one. A draft
 * that changed before the request reached it is refused by the engine:
 * nothing changed, and the review shows the draft as it is now.
 */
function draftOutcome(path: string, shown: string, turn?: DirectorTurn) {
  const now = pendingDraft(path);
  const revised = (turn?.edits ?? []).filter((e) => e.command === "revise_pending_draft" && e.draft_revision).at(-1)?.draft_revision;
  if (revised && now === revised) {
    addParts(path, { kind: "acts", acts: [{ text: "**Changed the first draft** · review it again; Approve draft approves this version" }] });
    return;
  }
  // The engine confirmed the change, and the draft has moved on since: the change was made all the same.
  if (revised) {
    const words = now
      ? "it has changed again since, so Script review shows the newer version; review that one before you approve"
      : "the draft is no longer waiting for review; Script review shows the film as it is now";
    addParts(path, { kind: "acts", acts: [{ text: `**Changed the first draft** · ${words}` }] });
    tell(`The first draft was changed; ${words}.`);
    return;
  }
  if (turn?.status === "provider_limit" || turn?.status === "stopped" || turn?.status === "needs_sign_in") return;
  if (now !== shown || /stale_draft_revision|differs from the proposal/i.test(turn?.error ?? "")) {
    const words = now
      ? "The draft changed before your request reached it, so nothing was changed. Script review now shows the current draft; ask again if you still want the change."
      : "The draft is no longer waiting for review, so nothing was changed. Script review shows the film as it is now.";
    addParts(path, { kind: "reply", text: `**The draft had changed.** ${words}` });
    tell(words);
  }
}
/** A Director turn ended; it may have edited the film with its tools: read the film, its reviews and Undo again (nothing is made). */
hooks.directorDone = (path, turn, draft) => {
  if (path !== film.path) return;
  void (async () => {
    await reloadFilm().catch(() => {});
    await loadReview();
    if (draft) draftOutcome(path, draft, turn);
    if (review.open && review.area === "board") await loadBoard();
    if (review.open && review.area === "audio") await loadAudio();
    await refreshUndo();
  })();
};

/** After the script changed (a line, Undo, Redo): read it again; with no review stop, make the film again. */
async function afterScriptEdit() {
  await loadReview();
  await reloadFilm().catch(() => {});
  // The open storyboard or voice review reads the film again too (an Undo can move or restore a scene).
  if (review.open && review.area === "board") await loadBoard();
  if (review.open && review.area === "audio") await loadAudio();
  void refreshUndo();
  const g = review.data?.gate;
  if (g && g.script_done && ui.reviewScript !== "stop" && film.media?.film) void makeFilm();
}

export async function saveLine(sceneId: string, sentenceId: string, text: string) {
  if (!film.path) return;
  setReview("busy", true);
  try {
    setReview({ data: await studio.setLine(film.path, sceneId, sentenceId, text), editing: null });
    tell(`Changed line ${sentenceId}. Only scene ${sceneId} is voiced and rendered again.`);
    await afterScriptEdit();
  } catch (e) {
    tell(why(e, "The line could not be changed."));
  } finally {
    setReview("busy", false);
  }
}

/* ------------------------------------------------------------ second opinion */

/**
 * Ask the other provider for a second opinion on the film's script (only
 * while it is turned on and both providers are signed in). It runs in the
 * background; Script review shows it running, with Stop, and then its findings.
 */
export async function startOpinion(path: string | null = film.path) {
  if (!path || !secondOpinionOn()) return;
  try {
    const job = await studio.opinionStart(path, true);
    if (path === film.path) setOpinion({ path, job, error: null });
    addParts(path, { kind: "acts", acts: [{ text: `**Asked ${nameOf(job.provider)} for a second opinion** · it reads the script with your ${nameOf(job.provider)} subscription` }] });
  } catch (e) {
    if (path === film.path) setOpinion({ path, error: why(e, "The second opinion could not start.") });
    tell(why(e, "The second opinion could not start."));
  }
}
export async function stopOpinion() {
  const path = film.path;
  const job = opinion.job;
  if (!path || !job || job.state !== "running") return;
  try {
    if (await studio.opinionStop(path, job.id)) {
      setOpinion("job", { ...job, state: "stopped", message: null });
      tell(`Stopped the second opinion from ${nameOf(job.provider)}. Nothing from it was saved.`);
    } else {
      tell("It had already finished, so nothing was stopped.");
    }
    void loadOpinion(path);
  } catch (e) {
    tell(why(e, "The second opinion could not be stopped."));
  }
}
/** A make stopped at the script for review: with the second opinion on, ask for it now. */
export function opinionAfterScript(path: string) {
  if (secondOpinionOn()) void startOpinion(path);
}
/**
 * Apply one finding's suggested line: the ordinary edit of that line (Edit >
 * Undo takes it back), recorded as suggested by the reviewer and applied by you.
 */
export async function applyFinding(index: number) {
  const path = film.path;
  const report = opinion.result;
  const finding = report?.findings[index];
  if (!path || !report || !finding?.suggested_text || opinion.stale) return;
  if (jobFor(path)) return tell("The film is being made right now. Stop it in the Jobs panel to change a line.");
  const where = lineLabel(review.data, finding.line);
  setOpinion("applying", index);
  setReview("busy", true);
  try {
    setReview({ data: await studio.opinionApply(path, report.revision, index), editing: null });
    setOpinion("applied", (a) => [...a, index]);
    tell(`${where} changed: suggested by ${nameOf(report.provider)}, applied by you. Edit > Undo takes it back.`);
    addParts(path, { kind: "acts", acts: [{ text: `**Applied a suggestion** · ${where} · suggested by ${nameOf(report.provider)}, applied by you` }] });
    await afterScriptEdit();
  } catch (e) {
    tell(why(e, "The suggestion could not be applied."));
  } finally {
    setOpinion("applying", null);
    setReview("busy", false);
    void loadOpinion(path);
  }
}
/** Point Script review at the line a finding is about. */
export function showFindingLine(line: { scene_id: string; sentence_id?: string }) {
  setOpinion("focus", { scene: line.scene_id, sentence: line.sentence_id ?? null });
  const sel = line.sentence_id ? `.docin [data-sid="${CSS.escape(line.sentence_id)}"]` : `.docin [data-scene="${CSS.escape(line.scene_id)}"]`;
  document.querySelector(sel)?.scrollIntoView({ block: "center" });
}
export const opinionWriter = () => review.data?.gate.provider ?? scriptProvider();
export const opinionReviewer = () => otherOf(opinionWriter());

/** Approve: rw-core's approve_stage on the revision the review showed (a stale one is refused), then make the film. */
export async function approveScript() {
  const path = film.path;
  const shown = review.data?.path === path ? review.data : null;
  const reviewed = shown?.reviewed_script_sha256;
  // A pending v2 first draft is approved by the draft revision the review showed.
  const draft = shown?.draft?.revision;
  if (!path) return;
  if (!reviewed && !draft) return tell("Reopen the script review; approval needs the script as it was shown.");
  setReview("busy", true);
  try {
    if (draft) await studio.approveDraft(path, draft);
    else await studio.approve(path, reviewed!);
    addParts(path, { kind: "acts", acts: [{ text: draft ? "**Approved the first draft** · the storyboard next" : "**Approved the script** · voicing and rendering next" }] });
    closeReview();
    await makeFilm(path);
  } catch (e) {
    // Said in the conversation too: a refused approval (the script changed after it was shown) must not pass unnoticed.
    const err = e as { title?: string; detail?: string; fix?: string };
    tell(why(e, "The script could not be approved."));
    if (err.title) addParts(path, { kind: "reply", text: `**${err.title}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
    await loadReview(path);
  } finally {
    setReview("busy", false);
  }
}
/** Reopen an approved script for review (rw-core unapprove_stage, through the edit journal). */
export async function reopenScript() {
  const path = film.path;
  if (!path) return;
  try {
    if (await studio.unapprove(path)) addParts(path, { kind: "acts", acts: [{ text: "**Reopened the script for review** · Edit > Undo puts the approval back" }] });
    await loadReview(path);
  } catch (e) {
    tell(why(e, "The script could not be reopened."));
  }
}
/** The first-draft revision Script review displays for `path`, while the draft waits for review (0.3.1). */
export function pendingDraft(path: string): string | null {
  const d = review.data;
  return d && d.path === path && d.gate.state === "draft" ? d.draft?.revision ?? null : null;
}
export function askForChanges(what = "the script") {
  // The Director makes the change with its edit tools (S10); the request starts in the composer.
  if (!isOpen("director")) setDock("director", true);
  startInComposer(`Change ${what}: `);
}
/**
 * Ask for changes on a first draft waiting for review (0.3.1): the request is about the film and
 * the draft revision Script review shows now, captured here, and Send sends exactly that target
 * (chat.send refuses it when the draft was replaced or approved meanwhile). What is already typed
 * stays; an empty composer gets the starter.
 */
export function askForDraftChanges(path: string, revision: string) {
  if (!isOpen("director")) setDock("director", true);
  if (chat.draft.trim()) setFocusTick((n) => n + 1);
  else startInComposer("Change the draft: ");
  // Replaced whole (a store path set would merge, keeping a "review first" mark from Say what remains).
  setChat({ ask: { film: path, draft: revision } });
}

/**
 * Approve a production step exactly as the engine presented it: the gate's
 * revision goes to rw-core unchanged (a stale one is refused, and the review
 * is read again from the engine). When the make had stopped at this step, the
 * film is made again to carry on.
 */
/** `revision`: the music review passes the played mix preview's (the same review, heard); otherwise the gate's. */
export async function approveStage(stage: StageId, revision?: string) {
  const path = film.path;
  const gate = review.gates[stage];
  const w = STAGE_WORDS[stage];
  if (!path || !gate) return tell(`There is no ${w.name.toLowerCase()} review to approve. Make the film with it set to stop in Review settings.`);
  if (jobFor(path)) return tell("The film is being made right now. Approve once it stops or finishes.");
  setReview("busy", true);
  try {
    await studio.stageApprove(path, stage, revision ?? gate.revision);
    setReview("gates", stage, { ...gate, approved: true });
    void refreshUndo();
    const last = lastJobFor(path);
    const waiting = last?.state === "awaiting_review" && last.stage === stage;
    addParts(path, { kind: "acts", acts: [{ text: `**Approved ${w.the}**${waiting ? ` · ${w.next}` : " · Edit > Undo takes the approval back"}` }] });
    if (waiting) {
      closeReview();
      await makeFilm(path);
    } else tell(`Approved ${w.the}.`);
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    tell(why(e, "That could not be approved."));
    if (err.title) addParts(path, { kind: "reply", text: `**${err.title}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
    // The engine's review as it is now replaces the one on screen.
    await loadGate(stage, path, true);
  } finally {
    setReview("busy", false);
  }
}

/* ------------------------------------------------------------ the writer's stopped request */

/** The sign-in card's Switch provider: the stopped request goes to the other provider, as a job. */
export async function switchWriter(path: string, request: string, provider: "claude" | "codex") {
  if (jobFor(path)) {
    tell("This film is busy. Its progress is in the Jobs panel.");
    return false;
  }
  try {
    applyJob(await studio.writerSwitch(path, request, provider));
    return true;
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    tell(why(e, "The writer could not be switched."));
    if (err.title) addParts(path, { kind: "reply", text: `**${err.title}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
    return false;
  }
}
/** The sign-in card's Cancel: close exactly that stopped request. Nothing is sent. */
export async function cancelWriter(path: string, request: string) {
  try {
    await studio.writerCancel(path, request);
    addParts(path, { kind: "acts", acts: [{ text: "**Cancelled the stopped script request** · nothing was sent; making the film starts a new one", off: true }] });
    return true;
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    tell(why(e, "The request could not be cancelled."));
    if (err.title) addParts(path, { kind: "reply", text: `**${err.title}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
    return false;
  }
}
/**
 * The writer a switched request used: rw-agents' binding gives the other provider the request with
 * the default options (no model, effort or files, Ask before big changes) and its own time limit. The
 * make that carries on passes exactly those, so the engine hands the written draft to review instead
 * of starting a second writer request (rw-agents film.rs: a completed request must match its options).
 */
const SWITCHED_WRITER: Writer = { model: null, effort: null, behavior: "ask", attach: [], script_timeout_seconds: null };
jobHooks.switched = (path, provider) => void makeFilm(path, [], provider, { writer: SWITCHED_WRITER });
/**
 * A request carrying on (a resume, or a make after the writer finished inside an answer): no writer
 * choices at all, so rw-agents keeps the request's own options, files and time limit (film.rs keeps
 * the stored options when none are given) instead of starting a new request.
 */
const CARRY_ON: Writer = SWITCHED_WRITER;

/* ------------------------------------------------------------ scenes and takes */

/** After the scenes changed: read the film, its storyboard and its script review again. */
async function afterSceneEdit(text: string) {
  tell(text.replace(/\*\*/g, ""));
  if (film.path) addParts(film.path, { kind: "acts", acts: [{ text }] });
  await reloadFilm().catch(() => {});
  await loadReview();
  if (review.open && review.area === "board") await loadBoard();
  await refreshUndo();
}
const sceneBusy = () => {
  if (!film.path) return true;
  if (jobFor(film.path)) {
    tell("The film is being made right now. Change its scenes once it stops or finishes.");
    return true;
  }
  return false;
};
const num = (id: string) => String(film.scenes.findIndex((s) => s.id === id) + 1).padStart(2, "0");

/** Scenes dock +: a new scene after the selection (or at the end), with one narration line. */
export function addScene(after: string[] = selectedScenes()) {
  if (sceneBusy()) return;
  const path = film.path!;
  const ids = film.scenes.map((s) => s.id);
  const last = Math.max(-1, ...after.map((id) => ids.indexOf(id)));
  const before = last >= 0 && last + 1 < ids.length ? ids[last + 1] : null;
  const where = last >= 0 ? `After scene ${String(last + 1).padStart(2, "0")}` : "At the end";
  setPrompt({
    title: "Add a scene",
    label: `${where}: what the narrator says, as one sentence. It is shown on screen too.`,
    value: "",
    ok: "Add the scene",
    run: async (line) => {
      try {
        const id = await studio.sceneAdd(path, before, line);
        setSelectedScenes([id]);
        await afterSceneEdit(`**Added scene ${id}** · it is voiced and rendered when the film is made again; Edit > Undo removes it`);
        return null;
      } catch (e) {
        return why(e, "The scene could not be added.");
      }
    },
  });
}
/** Scenes dock −: remove the selected scenes, one engine edit each (Undo puts each back). */
export async function removeScenes(ids: string[] = selectedScenes()) {
  if (!ids.length || sceneBusy()) return;
  const path = film.path!;
  const names = ids.map(num);
  let done = 0;
  for (const id of ids) {
    try {
      await studio.sceneRemove(path, id);
      done++;
    } catch (e) {
      tell(why(e, "The scene could not be removed."));
      break;
    }
  }
  if (!done) return;
  setSelectedScenes([]);
  await afterSceneEdit(`**Removed scene${done === 1 ? "" : "s"} ${names.slice(0, done).join(", ")}** · Edit > Undo puts ${done === 1 ? "it" : "them"} back`);
}
/** Scenes dock arrows: move the selected scenes up or down one place, one engine edit each; they keep their ids. */
export async function moveScenesBy(dir: -1 | 1, ids: string[] = selectedScenes()) {
  if (!ids.length || sceneBusy()) return;
  const order = film.scenes.map((s) => s.id);
  const moves: [string, string | null][] = [];
  const names: string[] = [];
  for (const id of (dir < 0 ? [...order] : [...order].reverse()).filter((x) => ids.includes(x))) {
    const i = order.indexOf(id);
    const j = i + dir;
    if (j < 0 || j >= order.length || ids.includes(order[j])) continue;
    names.push(num(id));
    order.splice(i, 1);
    order.splice(j, 0, id);
    moves.push([id, order[j + 1] ?? null]);
  }
  if (!moves.length) return;
  await sendMoves(moves, `**Moved scene${moves.length === 1 ? "" : "s"} ${names.join(", ")} ${dir < 0 ? "up" : "down"}** · Edit > Undo moves ${moves.length === 1 ? "it" : "them"} back`);
}
/** The storyboard's drag: move a scene before another (null: to the end). */
export async function moveSceneBefore(id: string, before: string | null) {
  if (sceneBusy()) return;
  await sendMoves([[id, before]], `**Moved scene ${num(id)}** ${before ? `before scene ${num(before)}` : "to the end"} · Edit > Undo moves it back`);
}
async function sendMoves(moves: [string, string | null][], text: string) {
  for (const [id, before] of moves) {
    try {
      await studio.sceneMove(film.path!, id, before);
    } catch (e) {
      tell(why(e, "The scene could not be moved."));
      await reloadFilm().catch(() => {});
      return;
    }
  }
  await afterSceneEdit(text);
}

/** Voice review: use another stored take for a line, with the line's revision as shown. */
export async function pickTake(line: AudioLine, take: Take, n: number) {
  const path = film.path;
  if (!path || !line.id) return tell("This line has no id yet; make the film once, then pick a take.");
  if (jobFor(path)) return tell("The film is being made right now. Pick a take once it stops or finishes.");
  try {
    await studio.takePick(path, line.scene, line.id, line.written_sha256, take.seed);
    // The voice on review is no longer what the film will use.
    if (review.gates.voice) setReview("staleVoice", true);
    addParts(path, { kind: "acts", acts: [{ text: `**Picked take ${n} for line ${String(line.n).padStart(2, "0")}** · the film uses it when it is made again; Edit > Undo goes back` }] });
    tell(`Take ${n} picked for line ${line.n}. Make the film again to hear it in the cut.`);
    void refreshUndo();
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    tell(why(e, "That take could not be used."));
    if (err.title) addParts(path, { kind: "reply", text: `**${err.title}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
  }
  await loadAudio(path);
}


/* The chat's routes into the film (state/chat.ts hooks). */
hooks.tell = (text) => tell(text);
editHooks.tell = (text) => tell(text);
mediaHooks.tell = (text) => tell(text);
hooks.draftNow = async (path) => {
  // Read from the engine again; Script review shows the draft as it is now.
  await loadReview(path);
  return pendingDraft(path);
};
hooks.writerAnswered = async (path, provider, request) => {
  addParts(path, { kind: "acts", acts: [{ text: "**The writer took your answer**" }] });
  try {
    applyJob(await studio.continueWriter(path, provider, request, ui.reviewScript, { ...ui.reviews }));
  } catch (e) {
    addParts(path, { kind: "reply", text: why(e, "The finished writer request could not continue. Open Script review to check the film.") });
  }
};
hooks.makeFromMessage = async (path, text, files) => {
  if (jobFor(path)) return false;
  const g = review.data?.path === path ? review.data.gate : null;
  const hasScript = g ? g.state !== "none" : (film.path === path && film.scenes.length > 0);
  if (hasScript || !text) return false;
  // A film with no script yet: the message is what it is for.
  try {
    const old = (await studio.brief(path)).trim();
    const placeholder = !old || /^#\s+[^\n]*$/.test(old);
    await studio.briefSet(path, placeholder ? text : `${old}\n\n${text}`);
  } catch (e) {
    tell(why(e, "The brief could not be saved."));
    return true;
  }
  addParts(path, { kind: "user", text: stripPreamble(text), files: files.length ? files.map((f) => ({ icon: f.kind === "doc" ? "brief" : f.kind === "image" ? "image" : f.kind === "audio" ? "mic2" : f.kind === "video" ? "video" : "file", name: f.name, meta: "for the writer" })) : undefined });
  await makeFilm(path, files);
  return true;
};

/* ------------------------------------------------------------ undo and redo */

/** Edit > Undo / Redo for the film: rw-core's recorded inverse of the newest edit. */
export async function undoFilm(redo: boolean) {
  if (!film.path) return tell(redo ? "Nothing to redo." : "Nothing to undo.");
  if (jobFor(film.path)) return tell("The film is being made right now. Undo works once it finishes or is stopped.");
  try {
    const did = await studio.undo(film.path, redo);
    if (!did) return tell(redo ? "Nothing to redo." : "Nothing to undo.");
    tell(did);
    addParts(film.path, { kind: "acts", acts: [{ text: `**${did}**` }] });
    await afterScriptEdit();
    if (!review.open && review.data?.gate.state === "open" && ui.reviewScript === "stop") void openReview();
  } catch (e) {
    tell(why(e, "That could not be undone."));
  }
}

/* ------------------------------------------------------------ recorder */

export function toggleRecording() {
  if (recorder.state === "recording") void stopRecording();
  else void startRecording();
}

/* ------------------------------------------------------------ library */

/** New film: the dialog asks for the name, project and brief (shell/dialogs.tsx). */
export const [newFilmOpen, setNewFilmOpen] = createSignal(false);
/** The project New film was asked from (the project panel's +), which the dialog offers first. */
export const [newFilmIn, setNewFilmIn] = createSignal<string | null>(null);
export const [reviewSettingsOpen, setReviewSettingsOpen] = createSignal(false);
export function newFilm(project: string | null = null) {
  setNewFilmIn(project);
  setNewFilmOpen(true);
}
/**
 * Make the folder with its brief, open it in the Studio, and start making it. A film is always made in a project
 * (0.9.2): `project` (an existing one), else the project called `newProject`, made when there is none.
 */
export async function createFilm(name: string, project: string | null, brief: string, start: boolean, shape: AspectRatio = "16:9", then?: "media", newProject: string | null = null) {
  try {
    const made = await studio.newFilm(project, name, brief, newProject);
    // The shape chosen in New film is the film's own, before anything is made.
    if (shape !== "16:9") await film02.setFormat(made.path, shape).catch((e) => tell(why(e, "The film's shape could not be saved; it is 16:9.")));
    // The dialog closes once the new film is open, its name in the title bar. Closed before, the
    // window behind it still had the last film open for a moment, and a per-film control used at
    // once ("AI sets each clip") changed that film instead (0.9.0 real-app run).
    try {
      await scan();
      closeReview();
      await openFilm(made.path, made.name);
      setUi("view", "studio");
    } finally {
      setNewFilmOpen(false);
    }
    setFocusTick((n) => n + 1);
    const where = projectNameOf(made.project) ?? shortRoot();
    if (start && brief.trim()) await makeFilm(made.path);
    else if (then === "media") {
      tell(`Made "${made.name}" in ${where}. Pick the footage to edit.`);
      void addMedia({ startEdit: true });
    } else tell(`Made "${made.name}" in ${where}. Add your footage (Ctrl+I), or say in the Director what the film is for.`);
    return null;
  } catch (e) {
    return why(e, "The film could not be made.");
  }
}
const projectNameOf = (id: string | null) => (id ? (lib.data?.projects.find((p) => p.id === id)?.name ?? id) : null);

/**
 * At start, before the Library is read (0.9.2: every film is in a project): films at the top of the Library, outside
 * every project, made by an older version or put there in Explorer, are moved into projects by the engine
 * (library_gather), and what the window keeps by their paths follows them. One that can't be moved stays where it is,
 * and the notice says which and why.
 */
export async function gatherFilms() {
  let done: Gathered;
  try {
    done = await studio.gather();
  } catch {
    return;
  }
  followMoves(done.moved);
  const [moved, kept] = [done.moved, done.kept];
  if (!moved.length && !kept.length) return;
  const said: string[] = [];
  if (moved.length === 1) said.push(`Moved "${moved[0].name}" into the project ${moved[0].project}, so every film is in a project.`);
  else if (moved.length) said.push(`Moved ${moved.length} films into projects named after them (a Short goes with its film), so every film is in a project.`);
  if (kept.length === 1) said.push(`"${kept[0].name}" stays where it was: ${kept[0].why} It moves into a project at the next start, or now with Library > Move to project.`);
  else if (kept.length) said.push(`${kept.length} films stay where they were (${kept.map((k) => `"${k.name}"`).join(", ")}): ${kept[0].why} They move into projects at the next start, or now with Library > Move to project.`);
  tell(said.join(" "), "info", "click");
}

export async function addExistingFolder() {
  if (!inTauri()) return tell("The Windows folder picker opens here in the app.");
  const project = ui.view === "library" && lib.scope.kind === "project" ? lib.scope.id : null;
  try {
    const added = await studio.addFolder(project);
    if (!added) return;
    await scan();
    if (!added.skipped_total) return tell(`Copied it into ${shortRoot()}. The original folder is unchanged.`);
    // A partial copy is said plainly: what was left out, and why.
    const reason = { link: "a link, not followed", unreadable: "could not be read", too_deep: "too deep", other: "not a file or folder" };
    const named = added.skipped.slice(0, 3).map((s) => `${s.path} (${reason[s.reason] ?? s.reason})`).join(", ");
    const more = added.skipped_total > 3 ? ` and ${added.skipped_total - 3} more` : "";
    tell(`Copied it into ${shortRoot()} without ${added.skipped_total === 1 ? "1 item" : `${added.skipped_total} items`}: ${named}${more}. The original folder is unchanged.`);
  } catch (e) {
    tell(why(e, "That folder could not be added."));
  }
}
/** The Library folder the way people say it: "Videos\\Reelwright", or the folder's last two names. */
export function shortRoot(root = lib.data?.root ?? ""): string {
  const parts = root.split("\\").filter(Boolean);
  return parts.length > 2 ? parts.slice(-2).join("\\") : root || "the Library";
}

/* The app's own dialogs for the Library: a name, a confirmation, Settings (shell/dialogs.tsx). */
export interface Prompt {
  title: string;
  label: string;
  value: string;
  ok: string;
  run: (value: string) => Promise<string | null>;
}
export interface Confirm {
  title: string;
  text: string;
  detail?: string;
  ok: string;
  /** What the affirmative button says while `run` is going ("Removing…"); "Working…" when not given. */
  working?: string;
  run: () => Promise<void>;
  /** Called when the confirmation is dismissed without the affirmative button. */
  cancel?: () => void;
  /** What Keep it can still stop once `run` has started (0.8.1: a delete of several films, before its next
   *  film). Without it Keep it can't close the dialog while `run` goes, or it would say "kept" over something
   *  that still happens. `label` is the button's words then, `note` says what it stops, `stopping` what is
   *  said once it was pressed, and `run` asks for the stop; `run` above then ends as the work did. */
  stop?: { label: string; note: string; stopping: string; run: () => void };
}
export const [prompt, setPrompt] = createSignal<Prompt | null>(null);
export const [confirm, setConfirm] = createSignal<Confirm | null>(null);
/** Make a Short from this (0.9.2, ShortDialog): the film, its project's folder, and what to say once it is made. */
export const [shortFor, setShortFor] = createSignal<{ film: LibFilm; project: string | null; done: (name: string, cut: ShortCut, byHand: boolean) => Promise<void> } | null>(null);
export const [settingsOpen, setSettingsOpen] = createSignal(false);
export const [location, setLocation] = createSignal<LibLocation | null>(null);

/** `stays`: the result of a delete or a move the user asked for stays until a click or the next notice. */
async function afterOp(text: string, stays?: "click") {
  await scan();
  tell(text, "info", stays);
}
const fail = (e: unknown, fallback: string) => why(e, fallback);
const projectPath = (id: string | null) => (id ? lib.data?.projects.find((p) => p.id === id)?.path ?? null : null);

/** Duplicate as a new film (or make a Short), asking for the new name. */
export function duplicateFilms(films: LibFilm[], short: boolean) {
  if (!films.length) return;
  if (short && films.length !== 1) return tell("A Short is made from one film at a time.");
  const first = films[0];
  // A Short is cut by hand (0.9.2): its shape, one crop frame and the part of the film, in its own dialog.
  if (short) {
    setShortFor({
      film: first,
      project: projectPath(first.project),
      // A film with no edit has nothing to cut by hand: the copy's brief asks its chat for the Short, and the notice says so.
      done: (name, cut, byHand) =>
        afterOp(
          byHand
            ? `Made "${name}", a ${cut.aspect} Short in the same project. Open it to see it and export it.`
            : `Made "${name}", a copy in the same project. It is not a Short yet: open it and ask its chat to make the ${cut.aspect} Short.`,
        ),
    });
    return;
  }
  const run = async (name: string, f: LibFilm) => {
    try {
      const made = await studio.duplicate(f.path, projectPath(f.project), name, short);
      // Its clips came with it: "AI sets each clip" doesn't ask about them again (state/firstpass.ts).
      if (made) void import("../state/firstpass").then((m) => m.markCopy(made));
      return null;
    } catch (e) {
      return fail(e, "The copy could not be made.");
    }
  };
  if (films.length > 1) {
    void (async () => {
      for (const f of films) {
        const err = await run(`${f.name} copy`, f);
        if (err) return tell(err);
      }
      await afterOp(`Duplicated ${films.length} films.`);
    })();
    return;
  }
  setPrompt({
    title: short ? "Make a Short from this" : "Duplicate as a new film",
    label: short ? `A 60-second Short from "${first.name}", in the same project` : `A copy of "${first.name}", in the same project`,
    value: short ? `${first.name} Short` : `${first.name} copy`,
    ok: short ? "Make the Short" : "Duplicate",
    run: async (name) => {
      const err = await run(name, first);
      if (!err) await afterOp(short ? `Made "${name}". Its brief asks for a 60-second Short.` : `Made "${name}".`);
      return err;
    },
  });
}
export function renameFilm(f: LibFilm | undefined) {
  if (!f) return;
  setPrompt({
    title: "Rename",
    label: "The film's folder is renamed in Explorer too",
    value: f.name,
    ok: "Rename",
    run: async (name) => {
      if (name === f.name) return null;
      try {
        await studio.rename({ selection_id: f.selection_id, path: f.path }, name);
        if (film.path === f.path) closeCurrentFilm();
        await afterOp(`Renamed "${f.name}" to "${name}".`);
        return null;
      } catch (e) {
        return fail(e, "The film could not be renamed.");
      }
    },
  });
}
/** Why a project's name was refused, in the engine's own words (another project shows it, Windows won't take it),
 *  without its heading for a film that is not in the Library. */
const nameWhy = (e: unknown, fallback: string) => {
  const err = e as { kind?: string; detail?: string } | null;
  return err?.kind === "refused" && err.detail ? err.detail : fail(e, fallback);
};
/** New project… (0.9.2): asks for the name, makes it, and shows it in the Library, ready for its first film. */
export function newProject() {
  setPrompt({
    title: "New project",
    label: "A project holds a client's or a series' films",
    value: "",
    ok: "Make the project",
    run: async (name) => {
      try {
        const made = await studio.newProject(name, "c2");
        await scan();
        setLib("scope", { kind: "project", id: made.id });
        setUi("view", "library");
        tell(`Made the project "${made.name}" in ${shortRoot()}.`);
        return null;
      } catch (e) {
        return nameWhy(e, "The project could not be made.");
      }
    },
  });
}
/** Rename a project (0.9.2): the name the app shows. Its folder, films and chats stay as they are. */
export function renameProject(id: string) {
  const p = lib.data?.projects.find((x) => x.id === id);
  if (!p) return;
  setPrompt({
    title: "Rename project",
    label: "Its films stay where they are",
    value: p.name,
    ok: "Rename",
    run: async (name) => {
      if (name === p.name) return null;
      try {
        await studio.renameProject(p.id, p.selection_id, name);
        await afterOp(`Renamed the project "${p.name}" to "${name}".`);
        return null;
      } catch (e) {
        return nameWhy(e, "The project could not be renamed.");
      }
    },
  });
}
/** The films a project holds, archived ones included (Delete never takes them with it). */
export const filmsInProject = (id: string) => (lib.data?.films ?? []).filter((f) => f.project === id);
/** Delete a project (0.9.2): an empty one goes to the Recycle Bin after a confirmation; one holding films is kept,
 *  and the notice says how many and what to do, so a project's films are never deleted with it unseen. */
export function deleteProject(id: string) {
  const p = lib.data?.projects.find((x) => x.id === id);
  if (!p) return;
  const n = filmsInProject(id).length;
  if (n) return tell(`"${p.name}" holds ${n} film${n === 1 ? "" : "s"}, so it was not deleted. Move ${n === 1 ? "it" : "them"} to another project, or delete ${n === 1 ? "it" : "them"}, first.`, "info", "click");
  setConfirm({
    title: `Delete the project "${p.name}"?`,
    text: `It holds no films. Its folder, ${inLibrary(p.path)}, goes to the Windows Recycle Bin.`,
    detail: "You can put it back from the Recycle Bin until it is emptied.",
    ok: "Move to the Recycle Bin",
    working: "Moving to the Recycle Bin…",
    run: async () => {
      try {
        await studio.recycleProject(p.id, p.selection_id);
        if (lib.scope.kind === "project" && lib.scope.id === p.id) setLib("scope", { kind: "all" });
        await afterOp(`The project "${p.name}" is in the Recycle Bin.`);
      } catch (e) {
        await scan();
        tell(fail(e, "The project could not be deleted."), "info", "click");
      }
    },
  });
}
/**
 * Move films into a project, or (null) each into a new project named after it: a film is never moved out of every
 * project (0.9.2). Drag onto a project does the same. What the window keeps by a film's path follows it, and the
 * film on screen opens again from its new folder.
 */
export async function moveFilms(films: LibFilm[], project: string | null) {
  const todo = films.filter((f) => (project === null ? f.project !== f.name : f.project !== project));
  if (!todo.length) return;
  if (todo.some((f) => jobFor(f.path))) return tell("A film being made cannot move. Wait for it, or stop it in the Jobs panel.");
  // The film on screen lets go of its folder first, and opens again from where it went, in the same workspace.
  const open = todo.find((f) => f.path === film.path);
  const view = ui.view;
  const reopen = async (f: LibFilm | null | undefined) => {
    if (!f) return open && show("library");
    await openLibFilm(f);
    if (view !== "studio") show(view);
  };
  try {
    // The destination is the project row shown, with its own native identity.
    const to = project ? lib.data?.projects.find((p) => p.id === project) : null;
    if (project && !to) throw { kind: "refused", title: "That project is not in the Library", detail: "It was not in the last scan.", fix: "Refresh the Library and try again." };
    if (open) letFilmGo();
    const now = await studio.move(todo.map((f) => ({ selection_id: f.selection_id, path: f.path })), to ? { selection_id: to.selection_id, path: to.path } : null);
    followMoves(todo.map((f, i) => ({ from: f.path, to: now[i] ?? f.path })));
    const name = project ? lib.data?.projects.find((p) => p.id === project)?.name : null;
    await afterOp(`Moved ${todo.length === 1 ? `"${todo[0].name}"` : `${todo.length} films`} ${name ? `into ${name}` : todo.length === 1 ? "into a new project named after it" : "each into a new project named after it"}.`, "click");
    if (open) await reopen(lib.data?.films.find((f) => f.path === now[todo.indexOf(open)]));
  } catch (e) {
    tell(fail(e, "The films could not be moved."), "info", "click");
    await scan();
    if (open) await reopen(lib.data?.films.find((f) => f.selection_id === open.selection_id));
  }
}
export async function archiveFilms(films: LibFilm[], restore: boolean) {
  if (!films.length) return;
  try {
    await studio.archive(films.map((f) => ({ selection_id: f.selection_id, path: f.path })), restore);
    await afterOp(`${restore ? "Restored" : "Archived"} ${films.length === 1 ? `"${films[0].name}"` : `${films.length} films`}.${restore ? "" : " Find them under Archived."}`);
  } catch (e) {
    tell(fail(e, "That could not be changed."));
  }
}
/** A path inside the Library the way the Library shows it: "Retail\\Shelf". */
function inLibrary(path: string): string {
  const root = lib.data?.root ?? "";
  return root && path.toLowerCase().startsWith(root.toLowerCase() + "\\") ? path.slice(root.length + 1) : path;
}
/**
 * Delete to the Recycle Bin in two steps. When the user asks, the Library
 * checks each selected film's folder identity (the selection_id its scan
 * returned) and names what it found; the app's confirmation shows those
 * names, and only its affirmative button sends that confirmation back.
 */
export async function recycleFilms(films: LibFilm[]) {
  if (!films.length) return;
  if (films.some((f) => jobFor(f.path))) return tell("A film being made cannot be deleted. Stop it in the Jobs panel first.");
  let ask: RecycleAsk;
  try {
    ask = await studio.prepareRecycle(films.map((f) => ({ selection_id: f.selection_id, path: f.path })));
  } catch (e) {
    tell(fail(e, "That could not be deleted."));
    await scan();
    return;
  }
  const shown = ask.films;
  const one = shown.length === 1;
  /** Keep the rest was pressed: a later word to close the film open here is not acted on. */
  let kept = false;
  const names = shown.slice(0, 4).map((f) => `"${f.name}"`).join(", ") + (shown.length > 4 ? ` and ${shown.length - 4} more` : "");
  setConfirm({
    title: one ? `Delete "${shown[0].name}"?` : `Delete ${shown.length} films?`,
    text: one
      ? `Its folder, ${inLibrary(shown[0].path)}, goes to the Windows Recycle Bin with everything in it: the script, the narration, the renders and the recordings.`
      : `${names}: their folders go to the Windows Recycle Bin with everything in them: scripts, narration, renders and recordings.`,
    detail: "You can put them back from the Recycle Bin until it is emptied.",
    ok: one ? "Move to the Recycle Bin" : `Move ${shown.length} to the Recycle Bin`,
    working: "Moving to the Recycle Bin…",
    cancel: () => void studio.recycleCancel(ask.token).catch(() => {}),
    // The films go one at a time, and the host checks for a stop before each one: Keep it can stop the rest.
    // With one film there is no next film to stop before, so Keep it stays locked while it moves.
    stop: one
      ? undefined
      : {
          label: "Keep the rest",
          note: "They go one at a time. Keep the rest stops before the next film: the one being moved finishes, and the films after it stay in the Library.",
          stopping: "Stopping before the next film. The one being moved finishes first.",
          run: () => {
            kept = true;
            void studio.recycleCancel(ask.token).catch(() => {});
          },
        },
    run: async () => {
      // The film open here goes in its turn: the delete asks for it to be closed when it gets to it, and moves it once
      // it is, so a delete stopped or failed before it leaves it open (0.8.2). You're in the Library already; it is
      // read again when the delete ends.
      const open = films.find((f) => f.path === film.path);
      const off = open
        ? await studio
            .onRecycleClosing((e) => {
              // Asked to close it after Keep the rest was pressed: the delete stops before this film, so it stays open.
              if (e.token !== ask.token || kept) return;
              letFilmGo();
              void studio.recycleClosed(ask.token).catch(() => {});
            })
            .catch(() => null)
        : null;
      // No word can come without the listener: close it first, as before.
      if (open && !off) closeCurrentFilm();
      try {
        const n = await studio.recycleConfirmed(ask.token, open && off ? open.selection_id : null);
        setLib("selected", []);
        await afterOp(`Moved ${n === 1 ? `"${shown[0].name}"` : `${n} films`} to the Recycle Bin.`, "click");
      } catch (e) {
        // A stopped delete also says how to get back the films that went (0.8.1): the card's fix, which fail() leaves out.
        const err = e as { kind?: string; fix?: string } | null;
        const back = err?.kind === "stopped" && err.fix ? ` ${err.fix}` : "";
        tell(fail(e, "That could not be deleted.") + back, "info", "click");
        await scan();
      } finally {
        off?.();
      }
    },
  });
}

/* ------------------------------------------------------------ Settings: Library location */

export async function loadLocation() {
  try {
    setLocation(await studio.location());
  } catch {
    // Settings shows the Library's root from the last scan.
  }
}
export function openSettings() {
  setSettingsOpen(true);
  void loadLocation();
  void act("status", true);
}
/** The Windows folder picker for the Library (or back to Videos\\Reelwright). */
export async function chooseLocation(reset: boolean) {
  if (!inTauri()) return tell("The Windows folder picker opens here in the app.");
  try {
    const l = await studio.locationPick(reset);
    if (!l) return;
    setLocation(l);
    closeCurrentFilm();
    // Every film is in a project (0.9.2): films at the top of the folder chosen move into projects now, as at start,
    // not at the next start (until then the project panel wouldn't list them).
    await gatherFilms();
    await scan();
    // The tray's standing preferences are kept per Library.
    void loadPrefs();
    tell(`The Library is now ${l.root}.${l.onedrive ? " Renders there will sync to OneDrive." : ""}`);
  } catch (e) {
    tell(fail(e, "That folder could not be used."));
  }
}
/** A film's file as Windows names it, whole: the film's folder, then the file from it ("out/timeline-1.mp4"). */
export const wholePath = (filmPath: string, rel: string) => [filmPath.replace(/[\\/]+$/, ""), ...rel.split(/[\\/]+/).filter(Boolean)].join("\\");
/** A file inside a film as its chat names it, from the film's folder with forward slashes; null when it isn't in that film. */
export function relIn(filmPath: string, file: string): string | null {
  const root = filmPath.replace(/[\\/]+$/, "");
  if (file.length <= root.length + 1 || file.slice(0, root.length).toLowerCase() !== root.toLowerCase() || !/[\\/]/.test(file[root.length])) return null;
  return file.slice(root.length + 1).replace(/\\/g, "/");
}
/**
 * Show in folder: one of a film's files (an export), selected in Explorer. When Windows can't
 * select the file itself, the folder it is in opens instead, so the button never does nothing.
 */
export async function revealFile(filmPath: string, rel: string) {
  try {
    await studio.revealFile(filmPath, rel);
    if (!inTauri()) tell("Explorer opens here in the app.");
  } catch (e) {
    const whole = wholePath(filmPath, rel);
    try {
      await studio.reveal(whole.slice(0, whole.lastIndexOf("\\")));
    } catch {
      tell(why(e, "The folder could not be opened."));
    }
  }
}
export async function revealFilm(path?: string) {
  const target = path ?? film.path ?? selectedFilms()[0]?.path;
  if (!target) return;
  if (!inTauri()) return tell("Explorer opens here in the app.");
  try {
    await studio.reveal(target);
  } catch (e) {
    tell(why(e, "Explorer could not be opened."));
  }
}
