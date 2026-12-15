// The Director chat: one conversation per film (UX section 8), the composer's
// draft, attachments, and the model / effort / behavior choice.
//
// Where a message goes:
// - the writer of a running make asked a question: the message answers it;
// - the Director asked a question in a turn that waits: the message answers it;
// - the film has no script yet and nothing is running: the message becomes
//   the brief and the film is made, with the composer's model, effort,
//   behavior and files going to the writer (rw_studio::make::Writer);
// - otherwise it is a Director message (rw_studio::director), with the same
//   choices and files, and the window's Auto or Manual mode. The Director
//   edits the film with its typed tools on the same journal as the user (S10);
//   when the film engine wants the user's word first (Manual mode, a pinned
//   take, any scene removal), its question is a confirmation card.
import { batch, createComputed, createEffect, createRoot, createSignal, on } from "solid-js";
import { createStore, produce, unwrap } from "solid-js/store";
import { inTauri, isPreview, studio, type ChatPart, type DirectorEdit, type DirectorEditResult, type DirectorTurn, type DirectorUsage, type EditTarget, type FilmChat, type HarnessState, type HarnessTurn, type KeptFile, type Model, type Provider, type SentMessage, type Staged, type Writer } from "../engine";
import { NO_PREFS, parseStanding, prefChips, prefs, savePrefs, stripPreamble, withPreamble } from "./prefs";
import { ui } from "./ui";
import { film } from "./film";
import { lib } from "./library";

/** A Director question that asks before it changes the film (S10): its change, the tool call and why it asks. */
function confirmOf(text: string, source: string | undefined, target: EditTarget | null | undefined, result?: DirectorEditResult): ChatPart["confirm"] {
  if (source !== "film_edit_confirmation" || !target?.command) return undefined;
  const call = /Apply (\w+) to this film\?/.exec(text)?.[1] ?? target.command;
  return { target, call, reason: text.split("\n")[0] ?? "", result };
}

export interface Attachment {
  id: number;
  name: string;
  kind: "doc" | "video" | "image" | "audio" | "other";
  bytes: number;
  /** For video and audio when known, e.g. "0:47". */
  length?: string;
  /** Where the file is on this computer (picked), or its copy in the app's inbox (dropped or pasted). */
  path?: string;
  /** The session can read this kind of file. */
  supported: boolean;
  /** Still being copied into the inbox. */
  staging?: boolean;
  /** What the session gets when it is not simply the file (an SVG), or why it cannot be sent. */
  note?: string;
}

interface ChatState {
  /** Conversations by film path ("library" for the Library's own chat). */
  threads: Record<string, ChatPart[]>;
  draft: string;
  files: Attachment[];
  working: boolean;
  /** The Director turn running now, so Stop can name it, and the Auto or Manual mode it runs in. */
  request: { film: string; rid: string; mode: "auto" | "manual" } | null;
  /** "auto", or "<provider>:<model id>". */
  model: string;
  /** The effort for the chosen model, named as its provider names it. With Auto, the effort Auto picked. */
  effort: string;
  behavior: "ask" | "do";
  /** The user picked the behavior themselves (film sessions bypass permissions unless they chose to be asked). */
  behaviorChosen?: boolean;
  /** The writer's Writing time limit in minutes (5, 15, 30 or 60; 15 is the engine's default). */
  writeMinutes: number;
  /**
   * Ask for changes on a first draft (0.3.1): the film and the draft revision Script review showed
   * when the button was clicked. Only the composer's message carries it; any other message has none.
   */
  ask: DraftTarget | null;
  /** Each film's chats (film sessions), most recent first; one AI per chat. */
  chats: Record<string, FilmChat[]>;
  /** The chat open in each film ("" is the film's first chat). */
  current: Record<string, string>;
  /** Chats archived in each film: hidden from the tabs, kept with the film, back with Unarchive. */
  archived: Record<string, string[]>;
  /** Chats on the user's phone now (Claude's Remote Control), by film. */
  phone: Record<string, string[]>;
}
/** The first draft an Ask for changes request is about: its film and the revision shown. */
export interface DraftTarget {
  film: string;
  draft: string;
  /**
   * What remains of a draft change that was cut short after it had already changed the draft (Say
   * what remains): it stays about the draft, but nothing is sent until the user has looked at the
   * changed draft and clicked Ask for changes on it, which replaces this with that revision.
   */
  review?: boolean;
}

export const [chat, setChat] = createStore<ChatState>({ threads: {}, draft: "", files: [], working: false, request: null, model: "auto", effort: "high", behavior: "ask", writeMinutes: 15, ask: null, chats: {}, current: {}, archived: {}, phone: {} });
/** The composer's Writing time limit choices, in minutes (the default is 15). */
export const WRITE_MINUTES = [5, 15, 30, 60] as const;
export const [providers, setProviders] = createSignal<Provider[]>([]);
/** A request to focus the composer (bumped by menus and "Change it in chat"). */
export const [focusTick, setFocusTick] = createSignal(0);
/** Provider-reported Director usage for each film (director_usage). */
export const [usage, setUsage] = createStore<Record<string, DirectorUsage>>({});

let fileId = 0;
const KIND: [RegExp, Attachment["kind"]][] = [
  [/\.(docx?|pdf|txt|md|rtf|pptx?|xlsx?|csv|json|srt|vtt|odt)$/i, "doc"],
  [/\.(mp4|mov|mkv|webm|avi)$/i, "video"],
  [/\.(png|jpe?g|svg|gif|webp|bmp)$/i, "image"],
  [/\.(wav|mp3|m4a|flac|ogg|aac)$/i, "audio"],
];
/** The file types a session can read (crates/rw-agents/src/attachments.rs; an SVG up to 4 MB, by its code). */
const READABLE = /\.(svg|png|jpe?g|webp|gif|pdf|txt|srt|vtt|md|csv|json|wav|mp3|m4a|flac|ogg|aac|mp4|mov|webm|mkv|avi|docx|xlsx|pptx|rtf|odt)$/i;
const kindOf = (name: string) => KIND.find(([re]) => re.test(name))?.[1] ?? "other";

let warn: (text: string) => void = () => {};
/** The shell shows attachment problems on the status bar. */
export function onAttachWarning(fn: (text: string) => void) {
  warn = fn;
}

/** Dropped or pasted files: each is copied into the app's inbox, so the session gets a path. */
export function attach(list: FileList | File[]) {
  for (const f of Array.from(list)) {
    const id = ++fileId;
    setChat("files", (files) => [...files, { id, name: f.name, bytes: f.size, kind: kindOf(f.name), supported: READABLE.test(f.name), staging: true }]);
    studio
      .attachmentStage(f)
      .then((s) => patchFile(id, { path: s.path, staging: false, supported: s.supported, note: s.note ?? undefined }))
      .catch((e: { title?: string; detail?: string }) => {
        patchFile(id, null);
        warn(`${f.name}: ${e.title ?? "it could not be attached"}. ${e.detail ?? ""}`);
      });
  }
}
/** Files picked with the Windows picker: sent by their own paths. */
export function attachPicked(list: Staged[]) {
  setChat("files", (files) => [...files, ...list.map((s) => ({ id: ++fileId, name: s.name, bytes: s.bytes, kind: kindOf(s.name), path: s.path, supported: s.supported, note: s.note ?? undefined }))]);
}
export function attachClip(name: string, bytes: number, length: string, path: string | null = null) {
  setChat("files", (files) => [...files, { id: ++fileId, name, bytes, kind: "audio", length, path: path ?? undefined, supported: !!path }]);
}
export const unattach = (id: number) => setChat("files", (files) => files.filter((f) => f.id !== id));

export function sizeText(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${Math.round(bytes / 1024 ** 2)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
}
export const KIND_WORD: Record<Attachment["kind"], string> = { doc: "Document", video: "Video", image: "Image", audio: "Audio", other: "File" };
export const KIND_ICON: Record<Attachment["kind"], string> = { doc: "brief", video: "video", image: "image", audio: "mic2", other: "file" };
const chip = (f: { name: string; bytes: number; kind?: Attachment["kind"]; length?: string }) => {
  const kind = f.kind ?? kindOf(f.name);
  return { icon: KIND_ICON[kind], name: f.name, meta: `${KIND_WORD[kind]} · ${f.length ? f.length + " · " : ""}${sizeText(f.bytes)}` };
};

/** When the providers' model lists were last read (each provider's own list: Codex's model/list, Claude Code's). */
let providersAt = 0;
let reading: Promise<void> | null = null;
/**
 * How long a read of the model lists stays fresh. The model menu reads them again when it opens after
 * this, so a model the provider adds (a new Codex model) shows up without a new Reelwright. The preview
 * takes ?modelsttl= (milliseconds) for its checks.
 */
const MODELS_TTL_MS = (() => {
  const t = isPreview() ? new URLSearchParams(location.search).get("modelsttl") : null;
  return t != null && Number.isFinite(Number(t)) ? Number(t) : 2 * 60_000;
})();
/**
 * A provider's row when its lists could not be read (its program did not answer in time, say): the
 * engine gives it as not signed in, with no models and no sign-in reason. It is not a sign-out.
 */
const unreadable = (p: Provider) => !p.signed_in && !/sign-in|subscription/i.test(p.source);
/** Providers whose last read failed while an earlier one worked: their earlier lists stay shown. */
const [unread, setUnread] = createSignal<string[]>([]);
/** The provider's lists shown now are from an earlier read: the last one could not read them. */
export const listsKept = (provider: string): boolean => unread().includes(provider);
/** Every model a read has listed this session, by "<provider>:<model id>": a chosen one keeps its name and effort levels if a later list drops it. */
const listed = new Map<string, Model>();
export function loadProviders(): Promise<void> {
  reading ??= (async () => {
    try {
      const list = await studio.providers();
      // A read that fails for one provider keeps that provider's last good lists (0.9.2: the lists are
      // read again as the model menu opens, so one slow start of Codex must not empty its menu or
      // change the chosen model). A sign-out is not a failed read: its row is shown as it is.
      const before = providers();
      const kept: string[] = [];
      const next = list.map((p) => {
        const good = unreadable(p) ? before.find((b) => b.id === p.id && b.signed_in) : undefined;
        if (good) kept.push(p.id);
        return good ?? p;
      });
      for (const p of next) for (const m of p.models) listed.set(`${p.id}:${m.id}`, m);
      batch(() => {
        setProviders(next);
        setUnread(kept);
      });
      providersAt = Date.now();
    } catch {
      // A failed read keeps the lists already shown (none before the first read).
      if (!providersAt) setProviders([]);
    } finally {
      reading = null;
    }
  })();
  return reading;
}
/** After a read that failed for a provider, the next one may come this soon. */
const RETRY_MS = 15_000;
/** Read the model lists again when the last read is older than MODELS_TTL_MS (the model menu opening). */
export function refreshProviders(): Promise<void> {
  const fresh = unread().length ? Math.min(MODELS_TTL_MS, RETRY_MS) : MODELS_TTL_MS;
  if (reading || Date.now() - providersAt < fresh) return reading ?? Promise.resolve();
  return loadProviders();
}

/**
 * Models the provider refused this session ("model_at_capacity", "model_unavailable" from the film
 * chat): they stay in the menu, marked unavailable right now, and Auto passes them over. A model at
 * capacity is marked for 30 minutes; one the account can't use, until Reelwright closes. A reply that
 * the model finishes clears its mark.
 */
const [refusals, setRefusals] = createSignal<Record<string, { code: string; at: number }>>({});
const CAPACITY_MS = 30 * 60_000;
export function refusedNow(provider: string, model: string): boolean {
  const r = refusals()[`${provider}:${model}`];
  return !!r && (r.code !== "model_at_capacity" || Date.now() - r.at < CAPACITY_MS);
}
export function noteModelOutcome(provider: string, model: string | null, status: string | undefined) {
  if (!model) return;
  const key = `${provider}:${model}`;
  if (status === "model_at_capacity" || status === "model_unavailable") setRefusals((r) => ({ ...r, [key]: { code: status, at: Date.now() } }));
  else if ((status === "done" || status === "completed") && refusals()[key]) setRefusals(({ [key]: _gone, ...rest }) => rest);
}
/**
 * Auto's model for a film chat: for Codex, the newest model the account lists (Codex lists its models
 * newest first) that it hasn't refused this session; null leaves the choice to the provider's own
 * default (Claude Code's, which it keeps current itself). Never used over a model the user chose.
 */
export function autoModel(provider: "codex" | "claude"): Model | null {
  if (provider !== "codex") return null;
  const models = providers().find((p) => p.id === provider && p.signed_in)?.models ?? [];
  return models.find((m) => !refusedNow(provider, m.id)) ?? null;
}

/**
 * The model a "<provider>:<model id>" choice names, or null for Auto ("auto", or another AI's model in a
 * chat locked to `lock`: a chat keeps the AI it started with). Film chats and setup chats both use it.
 * A choice stays the choice, by its id, whatever a later read of the lists says: a list that no longer
 * names it, or a provider whose lists could not be read or that is signed out. It is never swapped for
 * Auto's without a word; the provider says plainly if it can't use it.
 */
export function modelOf(key: string, lock?: "codex" | "claude"): { provider: Provider; model: Model } | null {
  if (key === "auto") return null;
  const at = key.indexOf(":");
  const pid = key.slice(0, at);
  const mid = key.slice(at + 1);
  if (at < 1 || !mid || (lock && pid !== lock)) return null;
  const provider = providers().find((p) => p.id === pid);
  if (!provider) return null;
  const model = provider.models.find((m) => m.id === mid) ?? listed.get(key) ?? { id: mid, label: mid, description: null, efforts: [], default_effort: null };
  return { provider, model };
}
/** The chosen model, or null for Auto. */
export function chosenModel(): { provider: Provider; model: Model } | null {
  return modelOf(chat.model, chatProvider(film.path ?? "none"));
}
export function chooseModel(key: string) {
  setChat("model", key);
  const chosen = chosenModel();
  if (chosen?.model.efforts.length) {
    const levels = chosen.model.efforts.map((e) => e.id);
    if (!levels.includes(chat.effort)) setChat("effort", chosen.model.default_effort && levels.includes(chosen.model.default_effort) ? chosen.model.default_effort : levels[Math.min(2, levels.length - 1)]);
  }
}

/**
 * The AI that answers or writes: the composer's choice, or Auto's pick. Claude is the default (the owner,
 * 2026-11-25: "Claude is the marquee"): Auto picks Claude whenever Claude is signed in, and Codex only
 * when Claude is not and Codex is. With neither signed in it is Claude, so the sign-in card names Claude.
 */
export function chosenProvider(): "codex" | "claude" {
  const lock = chatProvider(film.path ?? "none");
  if (lock) return lock;
  if (chat.model.startsWith("codex:")) return "codex";
  if (chat.model.startsWith("claude:")) return "claude";
  return autoProvider();
}
/** The chat open in a film ("" is the film's first chat). */
export function currentChat(key: string): string {
  return chat.current[key] ?? "";
}
/** The AI the film's open chat is locked to: the one that answered it, or the one it was started with. */
export function chatProvider(key: string): "codex" | "claude" | undefined {
  const id = currentChat(key);
  return (chat.chats[key] ?? []).find((c) => c.id === id)?.provider;
}
export const aiName = (p: string) => (p === "codex" ? "Codex" : "Claude");
/** Chats started here that have no message yet (they are kept once their first message is sent). */
const fresh = new Map<string, FilmChat[]>();
function withFresh(key: string, saved: FilmChat[]): FilmChat[] {
  const left = (fresh.get(key) ?? []).filter((c) => !saved.some((s) => s.id === c.id));
  fresh.set(key, left);
  return [...left, ...saved];
}
const archiveKey = (key: string) => `rw.chats.archived.${key}`;
/** The film's chats that are not archived, most recent first. */
export function visibleChats(key: string): FilmChat[] {
  const hidden = chat.archived[key] ?? [];
  return (chat.chats[key] ?? []).filter((c) => !hidden.includes(c.id));
}
export function archivedChats(key: string): FilmChat[] {
  const hidden = chat.archived[key] ?? [];
  return (chat.chats[key] ?? []).filter((c) => hidden.includes(c.id));
}
export function loadArchived(key: string) {
  try {
    setChat("archived", key, JSON.parse(localStorage.getItem(archiveKey(key)) ?? "[]") as string[]);
  } catch {
    setChat("archived", key, []);
  }
}
/** Archive a chat (or bring it back). Archiving the open chat opens the next one. */
export async function archiveChat(key: string, id: string, on: boolean) {
  if (!chat.archived[key]) loadArchived(key);
  const next = on ? [...new Set([...(chat.archived[key] ?? []), id])] : (chat.archived[key] ?? []).filter((x) => x !== id);
  setChat("archived", key, next);
  try {
    localStorage.setItem(archiveKey(key), JSON.stringify(next));
  } catch {
    // not kept this time
  }
  if (on && currentChat(key) === id) {
    const other = visibleChats(key)[0];
    if (other) await openChat(key, other.id);
    else {
      setChat("current", key, "");
      setChat("threads", key, []);
    }
  } else if (!on) await openChat(key, id);
}
/** Open a film in one of its chats (the Library's chat list): the film opens on that chat. */
export function pickChat(key: string, id: string) {
  setChat("current", key, id);
  setChat("threads", key, undefined as unknown as ChatPart[]);
  try {
    localStorage.setItem(`rw.chat.${key}`, id);
  } catch {
    // not kept this time
  }
}
/** Phone links of live chats, by film and chat. */
export const phoneLinks: Record<string, Record<string, string | null>> = {};
/** Which of the film's chats are live on the phone now. */
export async function loadPhone(key: string) {
  if ((!inTauri() && !isPreview()) || key === "library" || key === "none") return;
  try {
    const list = await studio.phoneList(key);
    phoneLinks[key] = Object.fromEntries(list.map((p) => [p.chat, p.link ?? null]));
    setChat("phone", key, list.map((p) => p.chat));
  } catch {
    // none
  }
}
/** Continue a Claude chat on the phone: its Remote Control link, or why it could not ("trust: ..." when Claude must trust the folder first). */
export async function toPhone(key: string, id: string, title: string): Promise<{ ok: true; link: string | null } | { ok: false; why: string }> {
  try {
    const link = await studio.phoneStart(key, id, title);
    await loadPhone(key);
    return { ok: true, link };
  } catch (e) {
    return { ok: false, why: (e as { detail?: string; title?: string }).detail ?? (e as { title?: string }).title ?? "It could not go to the phone." };
  }
}
/** Take a chat off the phone (its live session closes); what it did there stays in the chat. */
export async function fromPhone(key: string, id: string): Promise<number> {
  const n = await studio.phoneStop(key, id);
  await loadPhone(key);
  if (currentChat(key) === id) await loadThread(key, true);
  else await refreshChats(key);
  return n;
}
/** Read a film's chats again (after a message, or a rename). */
export async function refreshChats(key: string): Promise<HarnessState | null> {
  // The browser preview reads its engine's film history only with ?history=1 (tests/chathistory.e2e.mjs).
  const previewHistory = isPreview() && new URLSearchParams(location.search).get("history") === "1";
  if ((!inTauri() && !previewHistory) || key === "library" || key === "none") return null;
  try {
    const st = await studio.harnessState(key);
    if (!chat.archived[key]) loadArchived(key);
    void loadPhone(key);
    setChat("chats", key, withFresh(key, st.chats));
    return st;
  } catch {
    return null;
  }
}
/**
 * A request "AI sets each clip" sent (state/firstpass.ts), as the chat shows it: one plain line, not its
 * text for the AI ("Setting colour and sound for 3 new clips…"). Any other message as it is.
 */
export function plainPrepared(text: string): string {
  if (!text.includes(`"AI sets the look and sound of new clips" is on`) || !/^Set the look, sound and fixes of/.test(text.trim())) return text;
  const lists = [...text.matchAll(/just put on the edit \(([^)]*)\)|fixes of ([^,]+(?:, [^,]+)*?), playing in the player/g)];
  const n = lists.reduce((k, m) => k + (m[1] ?? m[2] ?? "").split(", ").filter(Boolean).length, 0) || 1;
  return preparedLine(n);
}
/** The plain line for a request about `n` new clips. */
export const preparedLine = (n: number) => `Setting colour and sound for ${n} new clip${n === 1 ? "" : "s"}…`;

/** A note from the film's history ("Timeline changed outside the chat: ..."), as a chat line. */
function noteParts(n: { at_ms: number; text: string }): ChatPart[] {
  const at = n.text.indexOf(": ");
  const text = at > 0 ? `**${n.text.slice(0, at)}** · ${n.text.slice(at + 2)}` : `**${n.text}**`;
  return [{ kind: "acts", acts: [{ text }], rid: `note-${n.at_ms}` }];
}
/**
 * One chat's turns as chat parts: each message, the steps it took and how it ended (or what it is doing
 * now), from the film's history, so a restart or another chat page shows the same (0.9.2). The film's
 * notes (a change made to the edit outside the chat) come in where they happened.
 */
function chatParts(st: HarnessState, id: string): ChatPart[] {
  const notes = [...(st.notes ?? [])].sort((a, b) => a.at_ms - b.at_ms);
  const out: ChatPart[] = [];
  for (const t of st.turns.filter((t) => (t.chat ?? "") === id)) {
    while (notes.length && notes[0].at_ms < t.started_ms) out.push(...noteParts(notes.shift()!));
    const user: ChatPart = { kind: "user", text: plainPrepared(stripPreamble(t.text)), rid: t.request_id };
    if (st.active?.request_id === t.request_id) {
      out.push(user, { kind: "acts", acts: [{ text: `**Working** · ${st.active.activity}`, run: true }], rid: t.request_id });
      continue;
    }
    const steps = (t.steps ?? []).map((s) => ({ tool: s.tool, cmd: s.action }));
    out.push(user, ...(steps.length ? [{ kind: "tools" as const, rid: t.request_id, steps }] : []), ...harnessOutcome(t, aiName(t.provider), t.request_id));
  }
  for (const n of notes) out.push(...noteParts(n));
  return out;
}
/** Open one of the film's chats: its own conversation, with its own AI. */
export async function openChat(key: string, id: string) {
  setChat("current", key, id);
  try {
    localStorage.setItem(`rw.chat.${key}`, id);
  } catch {
    // not kept this time
  }
  await loadThread(key, true);
}
/** Start a new chat in the film with one AI; it keeps that AI for good. */
export function newChat(key: string, provider: "codex" | "claude") {
  const c: FilmChat = { id: `c${Date.now().toString(36)}`, provider, title: `New ${aiName(provider)} chat`, turns: 0, last_ms: Date.now() };
  fresh.set(key, [c, ...(fresh.get(key) ?? [])]);
  batch(() => {
    setChat("chats", key, (l) => [c, ...(l ?? [])]);
    setChat("current", key, c.id);
    setChat("threads", key, []);
    if (!chat.model.startsWith(`${provider}:`)) chooseModel("auto");
  });
  try {
    localStorage.setItem(`rw.chat.${key}`, c.id);
    localStorage.setItem(`rw.harness.${key}`, "1");
  } catch {
    // not kept this time
  }
  setFocusTick((n) => n + 1);
}

/** Auto's pick between the providers as signed in now (see chosenProvider). */
export function autoProvider(): "codex" | "claude" {
  const signed = providers().filter((p) => p.signed_in).map((p) => p.id);
  return signed.includes("claude") || !signed.includes("codex") ? "claude" : "codex";
}

/** The composer's choices for the writer; `files` are the attachments being sent with it. */
export function writerChoices(files: Attachment[]): Writer {
  const chosen = chosenModel();
  return {
    model: chosen?.model.id ?? null,
    // Auto picks the effort with the model; an effort goes only with a chosen model.
    effort: chosen ? chat.effort : null,
    behavior: chat.behavior,
    attach: files.filter((f) => f.path && f.supported).map((f) => f.path!),
    // Always the chosen limit, 15 minutes included, so a new request never inherits an earlier one's.
    // Resuming a paused request passes no choices at all (shell/actions.ts resumeWriter).
    script_timeout_seconds: chat.writeMinutes * 60,
  };
}

/** Take the composer's files for a send: the ready ones go; the rest stay with a word why. */
export function takeFiles(key = showing): Attachment[] {
  const parkedHere = key !== showing ? parked[key] : undefined;
  const all = parkedHere ? parkedHere.files : chat.files;
  const ready = all.filter((f) => f.path && f.supported && !f.staging);
  const left = all.filter((f) => !ready.includes(f));
  if (left.some((f) => !f.supported)) warn(`Not sent: ${left.filter((f) => !f.supported).map((f) => f.name).join(", ")} (the session cannot read that kind of file).`);
  // Files still being attached, and files the session cannot read, stay in the composer.
  if (parkedHere) parkedHere.files = left;
  else if (key === showing) setChat("files", left);
  return ready;
}

/* ------------------------------------------------------------ one composer per conversation (0.9.0) */

/** The conversation the composer shows: the Library's, or the open film's (as the Director dock picks it). */
const composerKey = () => (ui.view === "library" ? "library" : (film.path ?? "none"));
let showing = composerKey();
/**
 * Each conversation's unsent message while another is on screen: its words, its files and the draft it
 * is about. A message typed for one film never shows in another film's composer, and it is there
 * again when its film is.
 */
const parked: Record<string, { draft: string; files: Attachment[]; ask: DraftTarget | null }> = {};
createRoot(() =>
  createEffect(
    on(composerKey, (next) => {
      if (next === showing) return;
      if (chat.draft || chat.files.length || chat.ask) parked[showing] = { draft: chat.draft, files: structuredClone(unwrap(chat.files)), ask: chat.ask ? { ...chat.ask } : null };
      const back = parked[next];
      delete parked[next];
      showing = next;
      setChat({ draft: back?.draft ?? "", files: back?.files ?? [], ask: back?.ask ?? null });
    }),
  ),
);
/** Files taken for a message that did not go: back to that conversation's composer. */
function returnFiles(key: string, files: Attachment[]) {
  if (key === showing) setChat("files", (f) => [...files, ...f]);
  else (parked[key] ??= { draft: "", files: [], ask: null }).files.unshift(...files);
}
/** Why a message waits: this film's Director is answering, or another film's chat is (one message runs at a time). */
function busyWords(key: string) {
  const other = chat.request?.film;
  if (!other || other === key) return BUSY;
  const name = lib.data?.films.find((f) => f.path === other)?.name ?? "Another film";
  return `${name}'s chat is still answering. One message runs at a time: send this one when it finishes. Your message stays here.`;
}
/** A file finished (or failed) being attached, wherever its message is now; null removes it. */
function patchFile(id: number, patch: Partial<Attachment> | null) {
  if (patch) setChat("files", (x) => x.id === id, patch);
  else setChat("files", (files) => files.filter((x) => x.id !== id));
  for (const p of Object.values(parked)) {
    const f = p.files.find((x) => x.id === id);
    if (f && patch) Object.assign(f, patch);
    else if (f) p.files = p.files.filter((x) => x.id !== id);
  }
}

/* ------------------------------------------------------------ the conversation */

/** A finished or running Director turn as chat parts; `film` is the film it belongs to. */
export function turnParts(t: DirectorTurn, film: string): ChatPart[] {
  const who = t.provider === "claude" ? "Claude" : "Codex";
  const parts: ChatPart[] = [{ kind: "user", text: stripPreamble(t.text), rid: t.request_id, files: t.attachments.length ? t.attachments.map((a) => chip({ name: a.name, bytes: a.bytes })) : undefined }];
  // A question is open only while its turn waits for it; one left unanswered by a turn that ended
  // (stopped, failed, interrupted) is shown as such and takes no answer (0.3.1).
  const waiting = t.status === "awaiting_user" || t.status === "running";
  for (const q of t.questions) {
    const confirm = confirmOf(q.text, q.source, q.target, q.result);
    parts.push({ kind: "question", origin: "director", who: confirm ? "The Director asks before changing the film" : "The Director asks", text: q.text, options: q.options, allowText: q.allow_text, qid: q.id, rid: t.request_id, answered: q.answer ?? (waiting ? undefined : NOT_ANSWERED), confirm });
  }
  parts.push(...outcome(t, who, sentOf(t, film)));
  return parts;
}
/**
 * A turn read back from the film's history, as it was sent: its text, the copies of its files the
 * engine kept in the film's folder, the draft revision it was about, and its options.
 */
function sentOf(t: DirectorTurn, film: string): SentMessage {
  const dir = film.replace(/[\\/]+$/, "");
  const sep = dir.includes("\\") ? "\\" : "/";
  return {
    text: t.text,
    attach: t.attachments.map((a) => (/^([a-z]:|[\\/])/i.test(a.path) ? a.path : `${dir}${sep}${a.path.replace(/[\\/]/g, sep)}`)),
    files: t.attachments.length ? t.attachments.map((a) => chip({ name: a.name, bytes: a.bytes })) : undefined,
    kept: keptOf(t),
    draft: t.reviewed_draft_revision ?? null,
    provider: t.provider,
    model: t.options?.model ?? null,
    effort: t.options?.effort ?? null,
    behavior: t.options?.behavior ?? "ask",
  };
}
/** The engine's receipts for the files a turn carried: the copies it took, by content ID. */
const keptOf = (t: DirectorTurn): KeptFile[] => t.attachments.map((a) => ({ id: a.id, name: a.name, path: a.path, bytes: a.bytes }));
/** One edit a turn made, in words, from the editor's receipt (its command and stable ids). */
function editWord(command: string, scene?: string, sentence?: string): string {
  const id = (s?: string) => (s ? ` ${s}` : "");
  switch (command) {
    case "set_sentence_text":
      return `changed line${id(sentence)}`;
    case "set_scene_params":
      return `changed what scene${id(scene)} shows`;
    case "add_scene":
      return `added scene${id(scene)}`;
    case "move_scene":
      return `moved scene${id(scene)}`;
    case "remove_scene":
      return `removed scene${id(scene)}`;
    case "take_pick":
      return `changed the take for line${id(sentence)}`;
    case "revise_pending_draft":
      return "changed the first draft";
    // Changes outside the script, which the engine now records when they took effect (0.3.1).
    case "asset_remove":
      return "removed a file from the film's assets";
    case "asset_add":
      return "added a file to the film's assets";
    case "asset_index":
      return "updated the film's asset list";
    case "set_mix":
      return "changed the mix";
    case "set_format":
      return "changed the film's size";
    case "set_style":
      return "changed the style";
    case "apply_look":
      return "applied a look";
    case "apply_brand":
      return "applied a brand";
    case "save_look":
      return "saved a look";
    case "save_brand":
      return "saved a brand";
    case "remove_layer":
      return "removed a layer";
    default:
      return command.replace(/_/g, " ");
  }
}
/** Older summaries only prove a file change when the engine warned after publishing it. */
function fileChanged(e: DirectorEdit): boolean | undefined {
  const changed = e.command === "asset_add" ? e.added : e.removed;
  if (changed !== undefined) return changed;
  if (e.message || e.index_updated === false || e.receipt_saved === false) return true;
}
export function editWords(e: DirectorEdit): string {
  if (e.command === "asset_add" || e.command === "asset_remove") {
    const changed = fileChanged(e);
    if (changed === false) return editWord("asset_index");
    if (changed === undefined) return "updated the film's assets";
  }
  if (e.command === "undo" || e.command === "redo") {
    const r = e.command === "undo" ? e.undone : e.redone;
    return `${e.command === "undo" ? "undid" : "redid"}: ${r ? editWord(r.command, r.scene_id, r.sentence_id) : "an edit"}`;
  }
  return editWord(e.command, e.entry?.scene_id, e.entry?.sentence_id);
}
/** File operations do not go on the film edit stack. Keep the editor's warning and the recovery for each effect. */
function assetRecovery(edits: DirectorEdit[]): string {
  const advice = new Set<string>();
  for (const e of edits) {
    if (e.message) advice.add(e.message);
    else {
      if (e.receipt_saved === false) advice.add("Restore write access and review the film before another edit.");
      if (e.index_updated === false) advice.add("Refresh the Assets panel so it reads the film's files again.");
    }
    if (e.command === "asset_index" || (e.command === "asset_remove" && e.removed === false)) {
      advice.add("The Assets panel shows the refreshed list.");
    } else if (e.command === "asset_remove" && fileChanged(e)) {
      advice.add("To restore the removed file, add it again from another copy.");
    } else if (e.command === "asset_remove") {
      advice.add("Check the Assets panel. If a file is missing, add it again from another copy.");
    } else {
      switch (fileChanged(e)) {
        case true: advice.add("To take the imported copy back out, remove it in the Assets panel."); break;
        case false: advice.add("The file was already in the film's assets."); break;
        default: advice.add("Check the Assets panel to see the current files.");
      }
    }
  }
  return [...advice].join(" ");
}
/** A turn that ended without finishing may already have changed the film: say what, before any retry. */
function madeBefore(t: DirectorTurn): ChatPart[] {
  const edits = t.edits ?? [];
  if (!edits.length) return [];
  const count = edits.length === 1 ? "1 change was already made" : `${edits.length} changes were already made`;
  // A change to a first draft waits for review; it is not a film edit that Undo takes back.
  const draft = edits.some((e) => e.command === "revise_pending_draft");
  const filmEdits = edits.some((e) => e.command !== "revise_pending_draft");
  const assets = edits.filter((e) => ["asset_add", "asset_remove", "asset_index"].includes(e.command));
  const keep = assets.length
    ? assetRecovery(assets) + (draft ? " The changed first draft waits for your review." : "")
    : !filmEdits
    ? "The first draft waits for your review with this change; Script review shows it."
    : draft
      ? "They stay: the first draft waits for your review with its change, and Edit > Undo takes back the film changes, newest first."
      : edits.length === 1
        ? "It stays in the film; Edit > Undo takes it back."
        : "They stay in the film; Edit > Undo takes them back, newest first.";
  return [{ kind: "acts", acts: [{ text: `**${count}** · ${edits.map(editWords).join("; ")}. ${keep}` }], rid: t.request_id }];
}
/** `sent`: the message as it went, kept on a usage-limit card for Try again. */
function outcome(t: DirectorTurn, who: string, sent: SentMessage): ChatPart[] {
  const how = [t.model ?? who, t.effort, t.tokens != null ? `${t.tokens.toLocaleString("en-US")} tokens` : "usage not reported"].filter(Boolean).join(" · ");
  switch (t.status) {
    case "done":
      return [{ kind: "reply", text: t.reply ?? "", meta: how, rid: t.request_id }];
    case "needs_sign_in":
      return [...madeBefore(t), { kind: "signin", provider: t.provider, reason: t.sign_in_reason ?? "not_signed_in", rid: t.request_id }];
    case "provider_limit":
      // The plan's usage limit: a calm card with the reset time, Try again and the other provider (not a sign-in).
      // The card keeps the message as it was sent (text, files, draft), so Try again sends exactly that.
      // A message that already changed something is not sent again whole: the card asks what remains.
      return [...madeBefore(t), { kind: "limit", provider: t.provider, resetsAt: t.resets_at ?? null, resetHint: t.reset_hint ?? null, rid: t.request_id, retry: sent, made: t.edits?.length ?? 0, qid: `limit-${t.request_id}` }];
    case "failed":
      return [...madeBefore(t), { kind: "reply", text: `**The Director could not answer.** ${t.error ?? ""}`, rid: t.request_id }];
    case "stopped":
      return t.edits?.length
        ? [{ kind: "acts", acts: [{ text: "**Stopped**", off: true }], rid: t.request_id }, ...madeBefore(t)]
        : [{ kind: "acts", acts: [{ text: "**Stopped** · nothing was changed", off: true }], rid: t.request_id }];
    case "interrupted":
      return [{ kind: "acts", acts: [{ text: "**Interrupted** · Reelwright closed while this was running", off: true }], rid: t.request_id }, ...madeBefore(t)];
    default:
      return [{ kind: "acts", acts: [{ text: `**${who} is answering**`, run: true }], rid: t.request_id }];
  }
}

const loading = new Set<string>();
export async function loadThread(key: string, force = false) {
  if ((chat.threads[key] && !force) || loading.has(key)) return;
  // The Director works per film; the Library has no conversation of its own in the app.
  if ((key === "library" || key === "none") && !isPreview()) {
    setChat("threads", key, []);
    return;
  }
  loading.add(key);
  try {
    const raw = (await studio.directorHistory(key)) as unknown[];
    // The browser preview draws its sample conversations as chat parts (the mockups' moments).
    let parts = isPreview() && raw.length && "kind" in (raw[0] as object) ? (raw as ChatPart[]) : (raw as DirectorTurn[]).flatMap((t) => turnParts(t, key));
    // Film sessions (0.4.2): the film's chats, each with one AI. The chat last open here opens again.
    const st = await refreshChats(key);
    if (st && (st.turns.length || (chat.chats[key] ?? []).length)) {
      const all = chat.chats[key] ?? [];
      let kept: string | null = chat.current[key] ?? null;
      try {
        kept ??= localStorage.getItem(`rw.chat.${key}`);
        if (st.turns.length) localStorage.setItem(`rw.harness.${key}`, "1");
      } catch {
        // not kept this time
      }
      const id = kept !== null && all.some((c) => c.id === kept) ? kept : (all[0]?.id ?? "");
      setChat("current", key, id);
      // The Director's earlier conversation belongs to the film's first chat.
      parts = [...(id === "" ? parts : []), ...chatParts(st, id)];
    }
    setChat("threads", key, (t) => (force ? parts : [...parts, ...(t ?? [])]));
    if (isPreview() && new URLSearchParams(location.search).get("cmdcard") === "1") previewCommandCard(key);
    if (isPreview() && new URLSearchParams(location.search).get("md") === "1") {
      previewMarkdown(key);
      previewRunning(key);
    }
    if (isPreview() && previewChats() && key !== "library" && key !== "none" && !chat.chats[key]) {
      const now = Date.now();
      setChat("chats", key, [
        { id: "", provider: "claude", title: "Plan the bakery film", turns: 6, last_ms: now - 4 * 60000 },
        { id: "c2", provider: "codex", title: "Color grade the morning shots", turns: 3, last_ms: now - 3 * 3600000 },
        { id: "c3", provider: "claude", title: "Music edit on the beat", turns: 2, last_ms: now - 26 * 3600000 },
      ]);
      setChat("current", key, "");
      void loadPhone(key);
    }
    void loadUsage(key);
  } catch {
    setChat("threads", key, (t) => t ?? []);
  } finally {
    loading.delete(key);
  }
}

export async function loadUsage(film: string) {
  try {
    setUsage(film, await studio.directorUsage(film));
  } catch {
    // Usage stays as it was.
  }
}

/** Append the app's own parts (job activity, cards) to a film's conversation. */
export function addParts(key: string, ...parts: ChatPart[]) {
  if (!parts.length) return;
  // One usage-limit or sign-in card per paused request (0.3.2): when Try again comes back to the same card
  // (still at the limit, still signed out), the newer card replaces the one marked "Trying again", so the
  // conversation never shows two cards for one request.
  const again = new Set(parts.filter((p) => (p.kind === "limit" || p.kind === "signin") && p.qid).map((p) => p.qid));
  setChat("threads", key, (t) => [...(t ?? []).filter((p) => !((p.kind === "limit" || p.kind === "signin") && p.qid && again.has(p.qid))), ...parts]);
}

/** A Director question whose message ended before it was answered. */
const NOT_ANSWERED = "Not answered: the message ended";

/**
 * A question still waiting for you: not answered (nor ended), and one you can answer, by its id
 * (every writer and Director question has one, options or typed words) or by its options. The
 * Issues list, the number on its tab and the status bar's "Needs you" all count exactly these.
 */
export const waitsForAnswer = (p: ChatPart) => p.kind === "question" && p.answered == null && !!(p.qid || p.options?.length);

/** Whether a question takes typed words as its answer: its card shows an answer field. A writer or
 *  Director question with options and no allow_text, a film-edit confirmation and a command card
 *  take only their options or buttons (rw-agents refuses other words). */
export const takesTypedAnswer = (p: ChatPart) => p.allowText ?? !p.qid;

/** A question waiting for you that is answered only by picking one of its options or buttons. */
export const choiceOnly = (p: ChatPart) => waitsForAnswer(p) && !!p.options?.length && !takesTypedAnswer(p);

/** Where the answer to a choice-only question is given, in the composer's words. */
export const pickHint = (p: ChatPart) =>
  p.qid?.startsWith("harness:") ? "Choose Allow or Don't run on the command above" : `Pick one of ${p.origin === "director" ? "the Director's" : "the writer's"} options above`;
/** Retire a message's unanswered Director questions once it has ended, so no later message goes to them. */
function retireQuestions(key: string, rid: string) {
  setChat("threads", key, (t) => (t ?? []).map((p) => (p.kind === "question" && p.origin === "director" && p.rid === rid && p.answered == null ? { ...p, answered: NOT_ANSWERED } : p)));
}

/** Mark a question card answered (it shows the answer and takes no more). */
export function markAnswered(key: string, qid: string, text: string) {
  setChat("threads", key, (t) => (t ?? []).map((p) => ((p.kind === "question" || p.kind === "signin" || p.kind === "limit" || p.kind === "legacy_review") && p.qid === qid ? { ...p, answered: text } : p)));
}

/** A user answer authorizes a single attempt. Only its editor result tells us what happened. */
function recordEditResult(film: string, rid: string, qid: string, result: DirectorEditResult) {
  setChat("threads", film, (t) => (t ?? []).map((p) => p.rid === rid && p.qid === qid && p.confirm
    ? { ...p, answered: "Apply this edit", confirm: { ...p.confirm, result } } : p));
}

/** The question card in a film's conversation still waiting for an answer, newest first. */
export function openQuestion(key: string): ChatPart | null {
  const t = chat.threads[key] ?? [];
  for (let i = t.length - 1; i >= 0; i--) if (t[i].qid && waitsForAnswer(t[i])) return t[i];
  return null;
}

/* Hooks the shell fills in (shell/actions.ts), so this file does not import it. */
export const hooks = {
  /** The film has no script and nothing runs: the message is the brief; make the film with these files. */
  makeFromMessage: async (_film: string, _text: string, _files: Attachment[]): Promise<boolean> => false,
  /** A detached writer finished. Continue only the request on its completion receipt. */
  writerAnswered: (_film: string, _provider: "claude" | "codex", _request: string) => {},
  /** A Director turn ended (it may have edited the film): read the open film again. With `draft`, the
   *  turn was Ask for changes on that displayed first-draft revision: the review is read again and the
   *  outcome said (a new revision to approve, or a draft that had changed meanwhile). */
  directorDone: (_film: string, _turn?: DirectorTurn, _draft?: string | null) => {},
  /** A film-session (0.4) turn ended: show what it made. */
  harnessDone: (_film: string) => {},
  /** The film's first-draft revision waiting for review now, read again from the engine (the review shows it); null when none waits (0.3.1). */
  draftNow: async (_film: string): Promise<string | null> => null,
  tell: (_text: string) => {},
};

/** Answer a question card: the writer's (rw-agents answer) or the Director's (director_answer). */
export async function answerQuestion(key: string, part: ChatPart, text: string, typed = false) {
  const answer = text.trim();
  if (!answer || !part.qid || part.answered != null) return;
  if (answer === "Apply this edit" && part.confirm?.target.command === "asset_remove" && !part.confirm.target.file) {
    hooks.tell("The Director must identify the file before you can approve removing it.");
    return;
  }
  markAnswered(key, part.qid, answer);
  try {
    if (part.qid.startsWith("live:")) {
      // A question Claude Code showed on this PC: the choice goes to its terminal (null: left unanswered).
      const [, rid, question] = part.qid.split(":");
      const at = (part.options ?? []).indexOf(answer);
      // The last choice is the card's own Not now or Cancel. Trust this folder is Claude Code's yes (the engine finds it).
      const choice = at >= 0 && at < (part.options ?? []).length - 1 ? at : null;
      await studio.harnessLiveAnswer(key, rid, question, choice);
      return;
    }
    if (part.qid.startsWith("harness:")) {
      const [, rid, approval] = part.qid.split(":");
      await studio.harnessAnswer(key, rid, approval, answer === "Allow");
      return;
    }
    if (part.origin === "director") {
      await studio.directorAnswer(key, part.rid ?? "", part.qid, answer);
    } else {
      writerSaid(key, await studio.answerWriter(key, part.qid, answer), part.qid);
    }
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    // The Director's message ended meanwhile: the question is retired, not reopened, and a typed
    // message goes back to the composer to send on its own.
    const ended = part.origin === "director" && (err.title === "That message is no longer running" || /unknown director question/i.test(err.detail ?? ""));
    if (ended) {
      setChat("threads", key, (t) => (t ?? []).map((p) => (p.kind === "question" && p.qid === part.qid ? { ...p, answered: NOT_ANSWERED } : p)));
      if (typed && !chat.draft.trim()) startInComposer(answer);
      addParts(key, { kind: "reply", text: `**That question had ended.** The message it belonged to finished or was stopped, so nothing was sent.${typed ? " Your words are back in the composer: send them as a new message." : ""}` });
      return;
    }
    setChat("threads", key, (t) => (t ?? []).map((p) => (p.kind === "question" && p.qid === part.qid ? { ...p, answered: undefined } : p)));
    addParts(key, { kind: "reply", text: `**${err.title ?? "The answer did not reach it"}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
  }
}

/**
 * What a writer said after taking an answer: from the answer call itself, or later (writer-answer
 * events) from a writer that asked again and kept waiting with no make running.
 */
export function writerSaid(key: string, r: Record<string, unknown>, answered = "") {
  // Routed to a waiting writer: the running make (or the waiting writer) carries on.
  if (r.status === "answer_routed") return;
  const request = typeof r.request_id === "string" ? r.request_id : undefined;
  const provider = r.provider === "codex" ? "codex" : "claude";
  // The writer asked again and waits for that answer: its card shows now (once).
  if (r.status === "awaiting_user" && typeof r.question_id === "string") {
    const qid = r.question_id;
    if ((chat.threads[key] ?? []).some((p) => p.qid === qid)) return;
    addParts(key, {
      kind: "question",
      origin: "writer",
      who: "The writer asks",
      where: typeof r.scene_id === "string" ? `Scene ${r.scene_id}` : undefined,
      text: String(r.question ?? ""),
      options: Array.isArray(r.options) ? r.options.map(String) : [],
      allowText: r.allow_text !== false,
      qid,
      foot: "The script is paused until you answer",
    });
    return;
  }
  // The writer took the answer but is paused at its plan's usage limit (or needs a sign-in): it waits
  // for the card's Try again. Nothing else starts the writer, so no provider turn runs without that click.
  if (r.status === "provider_limit" || r.code === "usage_limit_exceeded") {
    const l = (r.limit ?? {}) as { provider?: string; resets_at?: string | null; reset_hint?: string | null; request_id?: string | null };
    const id = l.request_id ?? request;
    const qid = `limit-${id ?? answered}`;
    if (!(chat.threads[key] ?? []).some((p) => p.kind === "limit" && p.qid === qid && p.answered == null))
      addParts(key, { kind: "limit", provider: l.provider ?? provider, resetsAt: l.resets_at ?? null, resetHint: l.reset_hint ?? null, request: id ?? undefined, qid });
    return;
  }
  if (r.status === "needs_sign_in") {
    addParts(key, { kind: "signin", provider, reason: typeof r.reason === "string" ? r.reason : "not_signed_in", request, qid: request ? `signin-${request}` : undefined });
    return;
  }
  if (r.status === "cancelled") {
    addParts(key, { kind: "acts", acts: [{ text: "**The script request was closed** · making the film starts a new one", off: true }] });
    return;
  }
  if (r.ok === true && r.stage === "script" && (r.status === "done" || r.status === "draft_ready")
      && request && /^\d{1,39}$/.test(request) && (r.provider === "codex" || r.provider === "claude")) {
    hooks.writerAnswered(key, r.provider, request);
    return;
  }
  addParts(key, { kind: "reply", text: "The writer returned an incomplete receipt. Open Script review to check the film before continuing." });
}

const newId = () => `m${Date.now().toString(36)}${Math.floor(Math.random() * 1e6).toString(36)}`;

/** The composer's text was sent (or became an answer): the text goes, and the draft it was about with it. */
function clearComposer(key = showing) {
  if (key === showing) setChat({ draft: "", ask: null });
  else if (parked[key]) Object.assign(parked[key], { draft: "", ask: null });
}
const DRAFT_CHANGED = {
  moved: "The draft changed after you clicked Ask for changes, so nothing was sent. Script review now shows the current draft. Your message is still here: click Ask for changes to send it about this draft.",
  gone: "The draft is no longer waiting for review, so nothing was sent. Script review shows the film as it is now. Your message is still here.",
};
/**
 * Ask for changes is about the draft revision that was shown when it was clicked. Before anything
 * is sent, the film's pending draft is read again (the review shows it): when it is no longer that
 * revision (replaced or approved meanwhile), nothing is sent and the user is told so in plain words.
 */
async function draftStillShown(key: string, draft: string): Promise<boolean> {
  const now = await hooks.draftNow(key);
  if (now === draft) return true;
  const words = now ? DRAFT_CHANGED.moved : DRAFT_CHANGED.gone;
  addParts(key, { kind: "reply", text: `**The draft had changed.** ${words}` });
  hooks.tell(`${words.split(". ")[0]}.`);
  return false;
}

/** What remains of a draft change waits until the changed draft is reviewed. */
const REVIEW_FIRST = "The draft already has part of this change. Look at it in Script review, then click Ask for changes there to send what is left about it. Your message stays here.";
/** One Director message runs at a time; another waits until it ends or is stopped. */
const BUSY = "The Director is still answering. Wait for its answer, or press Stop; your message stays here.";
/** Turns waiting to be admitted by the engine, with what to do then (a usage-limit card marks itself sent). */
const admitted = new Map<string, () => void>();
/** Marks a film-session turn that ended normally (its outcome is already shown). */
const HARNESS_DONE = Symbol("harness-done");
const admit = (rid: string) => {
  const go = admitted.get(rid);
  admitted.delete(rid);
  go?.();
};

/**
 * 0.4, Reelwright as a harness: in the app, a film with no Reelwright script (or one that has already
 * talked to the film session) sends its messages to the user's own Claude Code or Codex at full power,
 * working in the film's folder. What it makes shows in the Assets panel and plays in the app.
 */
export function isHarness(key: string): boolean {
  if (isPreview() && previewChats()) return key !== "library" && key !== "none";
  if (!inTauri()) return false;
  try {
    if (localStorage.getItem(`rw.harness.${key}`) === "1") return true;
  } catch {
    // not kept this time
  }
  return film.path === key && film.scenes.length === 0;
}

/**
 * How the chat acts on a request, in one place (0.9.2): the composer's mode button reads this in the film and
 * in the Library, so the two can't disagree. The Library's chat belongs to no film, so it says what the open
 * film's chat does (the film "Back to" returns to); before, it read "Ask first" there while the same film's
 * chat read "No asking".
 *  - runs: the film's chat is the user's own Claude Code or Codex, which runs commands without stopping to ask.
 *  - ask / do: the Director of a film made from a script asks before big changes, or makes them and shows Undo.
 *  - null: no film is open, so there is no chat to have a mode; the composer shows no mode button then.
 */
export function chatMode(thread: string): { kind: "runs" | "ask" | "do"; short: string; long: string; tip: string } | null {
  const key = thread === "library" || thread === "none" ? (film.path ?? thread) : thread;
  // No film is open: this chat can run nothing (send answers "Open a film to talk to the Director"), so it has
  // no mode to state. Stating one here said "Ask first" while the next film opened said "No asking".
  if (key === "library" || key === "none") return null;
  if (isHarness(key))
    return {
      kind: "runs",
      short: "No asking",
      long: "Runs without asking",
      tip: "How the AI works in this film: it runs commands in the film's folder without stopping to ask you. Stop it any time with the stop button.",
    };
  const tip = "How the AI acts on a request: ask you first, or make the change and show it with Undo";
  return chat.behavior === "ask" ? { kind: "ask", short: "Ask first", long: "Ask before big changes", tip } : { kind: "do", short: "Just do it", long: "Just do it", tip };
}

function harnessOutcome(h: HarnessTurn, who: string, rid: string): ChatPart[] {
  const out: ChatPart[] = [];
  const text = (h.reply || "").trim();
  if (text) out.push({ kind: "reply", text, rid });
  // What the message changed in the edit, in one line (0.9.2).
  if (h.edit) out.push({ kind: "acts", acts: [{ text: `**Edit** · ${h.edit}` }], rid });
  if (h.artifacts?.length)
    out.push({ kind: "acts", acts: [{ text: `**Made** · ${h.artifacts.map((a) => a.split("/").pop()).join(", ")}. Open them in the Assets panel.` }], rid });
  if (h.status && h.status !== "completed" && h.status !== "done" && h.detail) out.push({ kind: "reply", text: `**${who} stopped** · ${h.detail}`, rid });
  if (!out.length) out.push({ kind: "acts", acts: [{ text: `**${who} finished**`, off: true }], rid });
  return out;
}

/** A prepared request's one failure line; the line of the one before it goes (with its request). */
function preparedFailure(key: string, rid: string, why: string): ChatPart[] {
  const old = new Set(preparedFails);
  preparedFails.clear();
  preparedFails.add(rid);
  if (old.size) setChat("threads", key, (t) => (t ?? []).filter((p) => !(p.rid && old.has(p.rid))));
  const short = why.split("\n")[0].slice(0, 240);
  return [{ kind: "acts", acts: [{ text: `**Colour and sound weren't set** · ${short} Retry is on AI sets each clip in the Edit panel.`, off: true }], rid }];
}

/** Messages whose remaining commands the user allowed all at once. */
const allowAll = new Set<string>();
/** Allow this command and every later one in the same message (the card's "Allow all" button). */
export function allowAllCommands(key: string, part: ChatPart) {
  if (part.rid) allowAll.add(part.rid);
  void answerQuestion(key, part, "Allow");
}

/**
 * A running message's steps come in folded: one line saying what it is doing now, the whole list behind
 * Show steps (0.8.1 listed every command as it ran, 19 lines of PowerShell for one small change). The
 * newest step is the one running; the same step again is no new step.
 */
function addStep(key: string, rid: string, tool: string, cmd: string) {
  setChat("threads", key, (t) => {
    const list = t ?? [];
    const at = list.findIndex((p) => p.rid === rid && p.kind === "tools" && p.running);
    if (at < 0) return [...list, { kind: "tools", rid, steps: [{ tool, cmd }], running: true } as ChatPart];
    const steps = list[at].steps ?? [];
    const newest = steps[steps.length - 1];
    if (newest?.tool === tool && newest.cmd === cmd) return list;
    return list.map((p, i) => (i === at ? { ...p, steps: [...steps, { tool, cmd }] } : p));
  });
}

/** Live film-session events: what it is doing now, and (Manual) each command it asks to run. */
function harnessEvent(key: string, rid: string, e: Record<string, unknown>) {
  const kind = String(e.event ?? "");
  if (kind === "question") {
    // Claude Code asks something on this PC before it carries on (its folder trust, or another question):
    // a card here answers it, and the message carries on.
    const trust = e.kind === "trust";
    const said = (Array.isArray(e.options) ? e.options : []).map(String);
    const qid = `live:${rid}:${String(e.id ?? "")}`;
    addParts(key, {
      kind: "question",
      origin: "director",
      who: trust ? "Claude Code asks whether to trust this film's folder" : "Claude Code asks a question on this PC",
      text: String(e.text ?? "").slice(0, 8000),
      options: trust ? ["Trust this folder", "Not now"] : [...said, "Cancel"],
      allowText: false,
      qid,
      rid,
      live: { kind: trust ? "trust" : "other", screen: String(e.text ?? "").slice(0, 8000), folder: String(e.folder ?? "") },
    });
    return;
  }
  if (kind === "activity") {
    addStep(key, rid, String(e.tool ?? ""), String(e.action ?? "").slice(0, 8000));
  } else if (kind === "approval_request") {
    const approval = String(e.request_id ?? "");
    const part: ChatPart = {
      kind: "question",
      origin: "director",
      who: String(e.tool ?? "Command"),
      text: String(e.command ?? "").slice(0, 8000),
      options: ["Allow", "Deny"],
      allowText: false,
      qid: `harness:${rid}:${approval}`,
      rid,
    };
    // "Allow all for this message": later commands in the same message run without asking again.
    if (allowAll.has(rid)) {
      addParts(key, { ...part, answered: "Allow" });
      void studio.harnessAnswer(key, rid, approval, true);
      return;
    }
    addParts(key, part);
  }
}
/** Browser preview only (?chats=1): the film has three chats, so the chat tabs show. */
const previewChats = () => new URLSearchParams(location.search).get("chats") === "1";
/** Browser preview only (?md=1): a reply with headings, a table, code, math, a task list and file chips. */
export function previewMarkdown(key: string) {
  addParts(key, { kind: "user", text: "Plan the bakery film and show me the render settings." });
  addParts(key, {
    kind: "tools",
    rid: "md",
    steps: [
      { tool: "Read", cmd: "brief.md" },
      { tool: "Bash", cmd: "ffprobe -v error -show_entries format=duration music/bakery-edit.wav" },
      { tool: "Edit", cmd: "stage/projects/bakery/film.js" },
      { tool: "Bash", cmd: "node tools/render.mjs --project bakery --frames 1-120 --out out/draft.mp4" },
      { tool: "Bash", cmd: "ffmpeg -y -i out/draft.mp4 -vf fps=1,scale=320:-1,tile=6x2 out/contact.jpg" },
    ],
  });
  addParts(key, {
    kind: "reply",
    rid: "md",
    text: [
      "## Plan",
      "Three scenes, **about 45 s** in all. The cut sits on the beat at $t_n = 0.5\\,n$ seconds.",
      "",
      "| Scene | Length | Shot |",
      "|---|---|---|",
      "| Open | 6 s | Racks at dawn |",
      "| The order | 10 s | Loaves on the counter |",
      "| Close | 8 s | Logo |",
      "",
      "- [x] Script written",
      "- [ ] Music edit",
      "",
      "> Every loaf counts.",
      "",
      "Render with:",
      "```powershell",
      "ffmpeg -i out/draft.mp4 -c:v libx264 -crf 18 -preset slow -pix_fmt yuv420p -movflags +faststart out/final-1080p60-for-the-website-and-social.mp4  # 1080p60",
      "```",
      "",
      "The session ran:",
      "```bash",
      ...Array.from({ length: 16 }, (_, i) => `blender -b 3d/scene.blend -o //frames/shot${i + 1}_#### -F PNG -s ${i * 60 + 1} -e ${i * 60 + 60} -a`),
      "```",
      "",
      "```json",
      '{"cut":"bakery","fps":60,"size":[1920,1080],"music":{"track":"music/bakery-edit.wav","lufs":-14}}',
      "```",
      "",
      "$$\\text{bitrate} = \\frac{\\text{size}}{\\text{duration}}$$",
      "",
      "The draft is `out/draft.mp4` and the storyboard is `review/board.png`. Docs: https://example.com/guide",
    ].join("\n"),
  });
}
/** Browser preview only (?md=1): the next message, still running: two steps done, one running now. */
export function previewRunning(key: string) {
  addParts(key, { kind: "user", text: "Render the vertical cut too." });
  addStep(key, "run", "Bash", "node tools/render.mjs --project bakery --shape 9x16 --frames 1-120");
  addStep(key, "run", "Edit", "stage/projects/bakery/film-vertical.js");
  addStep(key, "run", "Bash", "ffmpeg -y -framerate 60 -i frames/v_%04d.png -c:v libx264 -crf 16 -pix_fmt yuv420p out/vertical.mp4");
}
/** Browser preview only (?cmdcard=1): a sample command card, to look at and check its design. */
export function previewCommandCard(key: string) {
  addParts(key, { kind: "user", text: "Make a 2x2 contact sheet of the four style frames with ffmpeg." });
  addParts(key, {
    kind: "question",
    origin: "director",
    who: "Bash",
    text: 'cd "C:/Users/you/Films/Launch" && mkdir -p out && ffmpeg -hide_banner -loglevel error -i review/01-the-maze.png -i review/02-the-fold.png -i review/03-the-exploded-app.png -i review/04-every-screen.png -filter_complex "[0:v]scale=960:540[a];[1:v]scale=960:540[b];[2:v]scale=960:540[c];[3:v]scale=960:540[d];[a][b][c][d]xstack=inputs=4:layout=0_0|w0_0|0_h0|w0_h0" -frames:v 1 out/3d-style-sheet.png',
    options: ["Allow", "Deny"],
    allowText: false,
    qid: "harness:preview:approval-2",
    rid: "preview",
  });
  addParts(key, { kind: "question", origin: "director", who: "Bash", text: 'ls -la "review/"', options: ["Allow", "Deny"], allowText: false, qid: "harness:preview:approval-1", rid: "preview", answered: "Allow" });
}
// The browser preview sends them too (its film chat answers as Codex does), so its steps can be checked headless.
if (inTauri() || isPreview())
  void import("@tauri-apps/api/event").then(({ listen }) =>
    listen<{ path: string; request_id: string; event: Record<string, unknown> }>("film-harness", ({ payload }) => harnessEvent(payload.path, payload.request_id, payload.event ?? {})),
  );
// Another program changed a film's edit (0.9.2): the film's open chat reads its history again, which
// now says so, unless a message is running there (its outcome comes in when it ends).
if (inTauri() || isPreview())
  void import("@tauri-apps/api/event").then(({ listen }) =>
    listen<{ path: string }>("film-chat-note", ({ payload }) => {
      const key = String(payload.path ?? "");
      if (!key || !chat.threads[key] || (chat.working && chat.request?.film === key)) return;
      void loadThread(key, true);
    }),
  );

/**
 * Send one Director message as given and show its outcome; the composer is not read or changed here.
 * The turn it returns, or null when the engine refused it (nothing ran). Stop and Auto or Manual follow
 * this turn while it runs; when it ends, only its own hold on them is let go.
 */
/** The running line's words for a film chat's message sent with Auto: the model Auto picked. */
function autoLabel(key: string, m: SentMessage, via: "claude" | "codex"): string {
  const auto = !m.model && isHarness(key) && !m.draft ? autoModel(via) : null;
  return auto ? ` · ${auto.label} (Auto)` : "";
}
async function runTurn(key: string, m: SentMessage, via: "claude" | "codex", label: string, onAdmitted?: () => void): Promise<DirectorTurn | null> {
  const rid = newId();
  if (onAdmitted) admitted.set(rid, onAdmitted);
  setChat(
    produce((c) => {
      c.threads[key] = [
        ...(c.threads[key] ?? []),
        { kind: "user", text: m.shown ?? stripPreamble(m.text), rid, files: m.files },
        { kind: "acts", acts: [{ text: `**${via === "codex" ? "Codex" : "Claude"} is answering**${label || autoLabel(key, m, via)}`, run: true }], rid },
      ];
      c.working = true;
      c.request = { film: key, rid, mode: ui.mode };
    }),
  );
  let parts: ChatPart[] = [];
  let turn: DirectorTurn | null = null;
  try {
    if (isHarness(key) && !m.draft) {
      // Every film chat bypasses permissions (the owner, 0.4.3: "All chats should be set to bypass permissions"),
      // as Claude Code and Codex allow: the session never stops to ask before a command.
      const cid = currentChat(key);
      // Auto (no model chosen): the newest model the account can use, named on the running line; a model
      // the user chose is sent as chosen.
      const model = m.model ?? autoModel(via)?.id ?? null;
      const h = await studio.harnessSend(key, rid, cid, via, m.text, model, m.model ? m.effort : null, m.behavior, m.attach, "bypass");
      noteModelOutcome(via, model, h.status);
      try {
        localStorage.setItem(`rw.harness.${key}`, "1");
      } catch {
        // not kept this time
      }
      admit(rid);
      parts = harnessOutcome(h, via === "codex" ? "Codex" : "Claude", rid);
      if (m.shown) {
        // A prepared request (AI sets each clip) that didn't go through: one plain line, and it replaces
        // the last such line, so failures never stack; Retry is on AI sets each clip.
        const ok = !h.status || h.status === "completed" || h.status === "done";
        lastPrepared.failed = ok ? null : (h.detail || "The chat stopped before it finished.").trim();
        if (!ok) parts = preparedFailure(key, rid, lastPrepared.failed!);
      }
      // The user moved to another chat meanwhile: the outcome stays with its own chat.
      if (currentChat(key) !== cid) parts = [];
      void refreshChats(key);
      hooks.harnessDone(key);
      throw HARNESS_DONE;
    }
    turn = await studio.directorSend(key, rid, via, m.text, m.model, m.model ? m.effort : null, m.behavior, m.attach, ui.mode, m.draft);
    admit(rid);
    for (const q of turn.questions) if (q.result) recordEditResult(key, rid, q.id, q.result);
    // A usage-limit card keeps the engine's receipts for the files (the copies it took), not the picked paths.
    parts = outcome(turn, via === "codex" ? "Codex" : "Claude", { ...m, provider: via, kept: keptOf(turn) });
    // The Director may have edited the film: the open film and its reviews are read again.
    hooks.directorDone(key, turn, m.draft);
  } catch (e) {
    if (e === HARNESS_DONE) {
      // The film session's own outcome is already in parts.
    } else {
    const err = e as { title?: string; detail?: string; fix?: string };
    admitted.delete(rid);
    parts = [{ kind: "reply", text: `**${err.title ?? "The Director could not answer"}.** ${err.detail ?? ""} ${err.fix ?? ""}`, rid }];
    if (m.shown) {
      lastPrepared.failed = (err.title ?? "The chat could not be reached.").trim();
      parts = preparedFailure(key, rid, lastPrepared.failed);
    }
    if (m.draft) hooks.directorDone(key, undefined, m.draft);
    }
  }
  // The running line gives way to the outcome; questions asked meanwhile stay where they are, and the
  // ones still unanswered are retired now that the message has ended.
  setChat("threads", key, (t) => {
    const list = t ?? [];
    // The message's steps fold into one line ("Ran 12 commands · edited 3 files"), opened with Show steps.
    const running = (p: ChatPart) => p.rid === rid && (p.kind === "tool" || (p.kind === "tools" && !!p.running));
    const steps = list.filter(running).flatMap((p) => (p.kind === "tool" ? [{ tool: p.who ?? "", cmd: p.text ?? "" }] : (p.steps ?? [])));
    const kept = list.filter((p) => !running(p) && !(p.rid === rid && p.kind === "acts" && p.acts?.some((a) => a.run)));
    return [...kept, ...(steps.length ? [{ kind: "tools" as const, rid, steps }] : []), ...parts];
  });
  if (turn?.status !== "awaiting_user") retireQuestions(key, rid);
  // Only this turn's own hold on Stop and the mode switch ends here.
  if (chat.request?.rid === rid) setChat({ working: false, request: null });
  void loadUsage(key);
  return turn;
}

/**
 * Send the composer's message, or `text` (a tray starter, a card's choice). Only the composer's own
 * message carries an Ask for changes draft target (chat.ask); any other message carries none.
 */
export async function send(key: string, text?: string) {
  const body = (text ?? chat.draft).trim();
  if (!body && !chat.files.length) return;
  if (chat.files.some((f) => f.staging)) return hooks.tell("A file is still being attached; send again in a moment.");
  // Ask for changes on a first draft (0.3.1): the film and revision captured when it was clicked.
  const target = text === undefined ? chat.ask : null;
  // An open question takes the message as its answer (not an Ask for changes request, which is about the draft).
  const q = target ? null : openQuestion(key);
  if (q && body) {
    // A question answered only by its options takes no typed words: rw-agents refuses them, and a
    // command card would read anything but "Allow" as Don't run. The words stay in the composer.
    if (choiceOnly(q)) return hooks.tell(`${pickHint(q)}. It takes no typed answer, so your words stay in the box.`);
    clearComposer(key);
    addParts(key, { kind: "user", text: body });
    return answerQuestion(key, q, body, true);
  }
  // "Always make them vertical": a message that only sets standing preferences is kept, not sent.
  const standing = body && !chat.files.length && !target ? parseStanding(body) : null;
  if (standing) {
    clearComposer(key);
    addParts(key, { kind: "user", text: body });
    try {
      await savePrefs(standing === "clear" ? NO_PREFS : { ...prefs, ...standing });
      const words = prefChips().map((c) => c.text).join(" · ");
      addParts(key, {
        kind: "acts",
        acts: [{ text: standing === "clear" ? "**Standing preferences cleared** · requests go without them" : `**Standing preferences** · ${words}. They go at the top of every request; change them in the tray or by saying so.` }],
      });
    } catch (e) {
      const err = e as { title?: string; detail?: string; fix?: string };
      addParts(key, { kind: "reply", text: `**${err.title ?? "The preference was not saved"}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
    }
    return;
  }
  if (key === "library" || key === "none") {
    clearComposer(key);
    addParts(key, { kind: "user", text: body }, { kind: "acts", acts: [{ text: "**Open a film to talk to the Director** · the Director's conversations are kept with each film", off: true }] });
    return;
  }
  if (target) {
    // Nothing is taken from the composer until the draft is known to be the one shown.
    if (target.film !== key) return hooks.tell("This request is about another film's draft. Open that film to send it, or remove the draft from the message.");
    // What remains of a cut-short draft change: the draft has changed since, so it waits for review.
    if (target.review) return hooks.tell(REVIEW_FIRST);
    if (!body) return hooks.tell("Say what to change in the draft, then send.");
    if (!(await draftStillShown(key, target.draft))) return;
  }
  const files = takeFiles(key);
  // A film with no script yet: the message is its brief, and the writer gets the files.
  // The standing preferences go at the top of every request to the writer and the Director.
  if (!target && !isHarness(key) && (await hooks.makeFromMessage(key, body ? withPreamble(body) : body, files))) {
    clearComposer(key);
    return;
  }
  if (!body) {
    returnFiles(key, files);
    return hooks.tell("Say what the files are for, then send.");
  }
  // Another Director message is still running: this one waits in the composer, files and all.
  if (chat.request) {
    returnFiles(key, files);
    return hooks.tell(busyWords(key));
  }
  const provider = chosenProvider();
  const chosen = chosenModel();
  clearComposer(key);
  await runTurn(
    key,
    {
      text: withPreamble(body),
      attach: files.map((f) => f.path!),
      files: files.length ? files.map((f) => chip(f)) : undefined,
      draft: target?.draft ?? null,
      provider,
      model: chosen?.model.id ?? null,
      effort: chosen ? chat.effort : null,
      behavior: chat.behavior,
    },
    provider,
    chosen ? ` · ${chosen.model.label}, ${chat.effort}` : "",
  );
}

/**
 * A request the app prepares and sends for the user (0.9.0: the AI sets the look and sound of new
 * clips): to the film's chat, as its own message, without the composer's words or files, and never
 * as the answer to an open question. Nothing is sent (false) while another message is running or a
 * question waits, or when the film has no film chat.
 */
export function sendPrepared(key: string, text: string, opts: { shown?: string; onEnd?: (failed: string | null) => void } = {}): boolean {
  if (chat.request || !isHarness(key) || openQuestion(key)) return false;
  const provider = chosenProvider();
  const chosen = chosenModel();
  lastPrepared.failed = null;
  void runTurn(
    key,
    { text: withPreamble(text), shown: opts.shown ?? plainPrepared(text), attach: [], draft: null, provider, model: chosen?.model.id ?? null, effort: chosen ? chat.effort : null, behavior: chat.behavior },
    provider,
    chosen ? ` · ${chosen.model.label}, ${chat.effort}` : "",
  ).then(() => opts.onEnd?.(lastPrepared.failed));
  return true;
}
/** How the last prepared request ended: null when it went through, else why not (for its onEnd). */
const lastPrepared: { failed: string | null } = { failed: null };
/** The request ids of prepared requests that failed: only the newest one's line stays in the chat. */
const preparedFails = new Set<string>();

/**
 * The user's note to a film's chat from the Review screen (0.9.2): sent as the user's own request to
 * the film's chat (its chat open last, with the AI that chat keeps), whichever film is open here,
 * and kept in the film's chat history like any message. `harness` says the film is a chat film (it
 * has no Reelwright script), as opening it would. Nothing is sent (false) while another message is
 * running or the film's chat waits on a question; the Review screen sends it when that ends.
 */
export async function sendToFilmChat(key: string, text: string, harness: boolean): Promise<boolean> {
  if (chat.request || openQuestion(key)) return false;
  if (harness)
    try {
      localStorage.setItem(`rw.harness.${key}`, "1");
    } catch {
      // the film is asked as a chat film this time
    }
  if (chat.current[key] === undefined)
    try {
      const saved = localStorage.getItem(`rw.chat.${key}`);
      if (saved) setChat("current", key, saved);
    } catch {
      // its first chat
    }
  await refreshChats(key);
  if (chat.request || openQuestion(key)) return false;
  const lock = chatProvider(key);
  const provider = lock ?? chosenProvider();
  const picked = chosenModel();
  const chosen = picked && picked.provider.id === provider ? picked : null;
  void runTurn(
    key,
    { text: withPreamble(text), attach: [], draft: null, provider, model: chosen?.model.id ?? null, effort: chosen ? chat.effort : null, behavior: chat.behavior },
    provider,
    chosen ? ` · ${chosen.model.label}, ${chat.effort}` : "",
  );
  return true;
}

/** What became of a usage-limit card's Try again or other provider. */
export type Resent = "sent" | "busy" | "draft" | "files" | "refused";
/**
 * A usage-limit card's Try again, or its other provider: the limited message exactly as it was sent
 * (its text, the bytes and names of its files, and the draft it was about), never the composer's text
 * or staged files, and never as the answer to another open question. The other provider answers with
 * Auto's choice of model. The files come from the copies the engine kept when the message was first
 * sent, checked against their content IDs; when a copy is gone or changed, nothing is sent and the
 * chat says so. `onAdmitted` runs once the engine takes the message.
 */
export async function resend(key: string, kept: SentMessage, via: "claude" | "codex", onAdmitted?: () => void): Promise<Resent> {
  if (chat.request) {
    hooks.tell(busyWords(key));
    return "busy";
  }
  // The card's copy lives in the chat store: send plain data, not the store's view of it.
  const m: SentMessage = structuredClone(unwrap(kept));
  if (m.draft && !(await draftStillShown(key, m.draft))) return "draft";
  const files = await keptFiles(key, m);
  if (!files) return "files";
  if (chat.request) {
    hooks.tell(busyWords(key));
    return "busy";
  }
  const same = via === m.provider;
  const model = same ? m.model : null;
  const turn = await runTurn(key, { ...m, attach: files.map((f) => f.path), provider: via, model, effort: same && model ? m.effort : null }, via, model ? ` · ${model}${m.effort && same ? `, ${m.effort}` : ""}` : "", onAdmitted);
  return turn ? "sent" : "refused";
}
/** The kept copies of a message's files, staged again under their own names; null (and said in the chat) when one cannot be. */
async function keptFiles(key: string, m: SentMessage): Promise<Staged[] | null> {
  const kept = m.kept ?? [];
  if (!kept.length) {
    if (!m.attach.length) return [];
    addParts(key, { kind: "reply", text: "**A file this message carried is gone.** Reelwright has no kept copy of it, so the message cannot be sent again exactly as it was. Write the message again and attach the file again." });
    return null;
  }
  try {
    return await studio.attachmentsRestage(key, kept);
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    addParts(key, { kind: "reply", text: `**${err.title ?? "A file this message carried is gone"}.** ${err.detail ?? ""} ${err.fix ?? ""}` });
    hooks.tell(err.title ?? "A file this message carried is gone.");
    return null;
  }
}
/**
 * A limited message that already changed the film or the draft is not sent again whole (it could
 * repeat those changes): its words go back to the composer, with its kept files, to say what remains.
 */
export async function sayWhatRemains(key: string, kept: SentMessage): Promise<boolean> {
  const occupied = () => !!chat.draft || !!chat.files.length || !!chat.ask;
  if (occupied()) {
    hooks.tell("The composer holds a message you have not sent. Send it or clear it, then click Say what remains.");
    return false;
  }
  const m: SentMessage = structuredClone(unwrap(kept));
  // Watch throughout the copy: a different message might have been typed and sent (or another
  // film opened and closed) by the time Windows finishes. An empty composer alone cannot tell.
  let available = true;
  const stopWatching = createRoot((dispose) => {
    createComputed(() => {
      if (occupied() || chat.request || film.path !== key || ui.view === "library") available = false;
    });
    return dispose;
  });
  const restored = await keptFiles(key, m).finally(stopWatching);
  if (!restored || !available) return false;
  batch(() => {
    startInComposer(stripPreamble(m.text));
    if (m.draft) setChat("ask", { film: key, draft: m.draft, review: true });
    attachPicked(restored);
  });
  hooks.tell(m.draft ? "Edit the message to what is left. Then look at the changed draft in Script review and click Ask for changes there to send it." : "Edit the message to what is left, then send it.");
  return true;
}

/** Tell the running Director turn the window's current Auto or Manual mode. */
async function syncOnce() {
  const r = chat.request;
  const want = ui.mode;
  if (!r || r.mode === want) return;
  try {
    await studio.directorMode(r.film, r.rid, want);
    if (chat.request?.rid !== r.rid) return;
    setChat("request", "mode", want);
    addParts(r.film, {
      kind: "acts",
      rid: r.rid,
      acts: [
        {
          text:
            want === "manual"
              ? "**Manual from the next change** · the Director asks before each change it still makes for this message"
              : "**Auto from the next change** · the Director goes ahead with the changes it still makes for this message; removing a scene still asks",
        },
      ],
    });
  } catch (e) {
    const err = e as { title?: string; detail?: string };
    // Ended meanwhile: nothing is left to switch. Not admitted yet: its start event switches it.
    if (err.title === "That message is no longer running" || /unknown or damaged Director request/i.test(err.detail ?? "")) return;
    if (chat.request?.rid !== r.rid) return;
    const was = r.mode === "manual" ? "Manual" : "Auto";
    addParts(r.film, {
      kind: "acts",
      rid: r.rid,
      acts: [{ text: `**This message stays in ${was}** · the switch did not reach it (${err.title ?? "no answer"}). Press Stop to end it; your next message uses ${want === "manual" ? "Manual" : "Auto"}.`, off: true }],
    });
  }
}
let syncing: Promise<void> = Promise.resolve();
/** The window switched Auto or Manual: a running Director message follows from its next edit (one call at a time; the latest mode wins). */
export function syncMode(): Promise<void> {
  syncing = syncing.then(syncOnce, syncOnce);
  return syncing;
}

/** Stop the running Director turn. */
export async function stopDirector() {
  const r = chat.request;
  if (!r) return;
  try {
    if (isHarness(r.film)) await studio.harnessStop(r.film, r.rid);
    else await studio.directorStop(r.film, r.rid);
  } catch (e) {
    hooks.tell((e as { title?: string }).title ?? "It could not be stopped.");
  }
}

let watching = false;
/** Director questions arrive while a send runs (director-event); a waiting writer's later words arrive as writer-answer. */
export async function watchDirector() {
  if (watching || !(inTauri() || isPreview())) return;
  watching = true;
  try {
    await studio.onWriterAnswer(({ film, row, error }) => {
      if (row) return writerSaid(film, row);
      if (error) addParts(film, { kind: "reply", text: `**${error.title ?? "The writer stopped"}.** ${error.detail ?? ""} ${error.fix ?? ""}` });
    });
    await studio.onDirector(({ film, event }) => {
      // Admitted: a switch made before the turn existed reaches it now, and a resent card says it went.
      if (event.event === "director_started") {
        const rid = String(event.request_id ?? "");
        admit(rid);
        if (chat.request?.rid === rid) void syncMode();
      }
      if (event.event === "director_edit_result") {
        recordEditResult(film, String(event.request_id), String(event.question_id), event.result as DirectorEditResult);
        return;
      }
      if (event.event !== "NeedsAnswer") return;
      const qid = String(event.question_id ?? "");
      if ((chat.threads[film] ?? []).some((p) => p.qid === qid)) return;
      const confirm = confirmOf(String(event.question ?? ""), event.source as string | undefined, event.target as EditTarget | undefined);
      addParts(film, {
        kind: "question",
        origin: "director",
        who: confirm ? "The Director asks before changing the film" : "The Director asks",
        confirm,
        text: String(event.question ?? ""),
        options: (event.options as string[] | undefined) ?? [],
        allowText: !!event.allow_text,
        qid,
        rid: String(event.request_id ?? ""),
        foot: "The Director waits for your answer",
      });
    });
  } catch {
    watching = false;
  }
}

/** Start the composer with `text`; it replaces what was typed, and any draft it was about. */
export function startInComposer(text: string) {
  setChat({ draft: text, ask: null });
  setFocusTick((n) => n + 1);
}
/** Add to what is already typed (a tray starter, a reference to an asset) and focus the composer. */
export function addToComposer(text: string) {
  setChat("draft", (d) => (d.trim() ? `${d.trimEnd()}\n${text}` : text));
  setFocusTick((n) => n + 1);
}
