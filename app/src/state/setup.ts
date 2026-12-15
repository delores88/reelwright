// Setup chats (docs/SOCIAL-SETUP.md §3): the same native harness and turn
// record as film chats, kept in a store of their own. Nothing here touches the
// film chats' store (state/chat.ts `chat`): the Library, Studio and Navigator
// never see a setup chat, and the Socials view never lists a film chat.
import { batch } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { inTauri, isPreview, studio, type HarnessState, type HarnessTurn, type Staged } from "../engine";
import { setupChats, type SetupChat, type SetupMode, type Social } from "../engine/socials";
import { aiName, autoModel, autoProvider, modelOf, noteModelOutcome } from "./chat";

export interface SetupPart {
  kind: "user" | "reply" | "tool" | "tools" | "acts" | "approval";
  rid?: string;
  text?: string;
  who?: string;
  running?: boolean;
  off?: boolean;
  steps?: { tool: string; cmd: string }[];
  /** An approval card: the harness's approval id, and the answer once given. */
  approval?: string;
  answered?: "Allow" | "Deny";
  files?: string[];
}

interface SetupState {
  chats: SetupChat[];
  loaded: boolean;
  current: string | null;
  threads: Record<string, SetupPart[]>;
  draft: string;
  files: Staged[];
  /** The message running now: its chat and request id. */
  working: { chat: string; rid: string } | null;
  mode: SetupMode;
  /** "auto", or "<provider>:<model id>". */
  model: string;
  effort: string;
  error: string | null;
}
export const [setup, setSetup] = createStore<SetupState>({
  chats: [],
  loaded: false,
  current: null,
  threads: {},
  draft: "",
  files: [],
  working: null,
  // Auto by default: the provider asks before commands, and the card shows each one.
  mode: "auto",
  model: "auto",
  effort: "high",
  error: null,
});

const said = (e: unknown, fallback: string) => {
  const err = e as { title?: string; detail?: string };
  return err.detail ? `${err.title ?? fallback}: ${err.detail}` : (err.title ?? fallback);
};

export const currentChat = () => setup.chats.find((c) => c.id === setup.current) ?? null;
export const visibleChats = () => setup.chats.filter((c) => !c.archived);
export const archivedChats = () => setup.chats.filter((c) => c.archived);

/**
 * The chosen model, or null for Auto (a chat keeps the AI it started with). As in a film chat
 * (chat.ts modelOf): the choice stays the choice whatever a later read of the model lists says.
 */
export function chosenModel() {
  return modelOf(setup.model, currentChat()?.provider);
}
/** The AI that answers: the open chat's, else the composer's choice, else Auto's pick (Claude first). */
export function chosenProvider(): "claude" | "codex" {
  const lock = currentChat()?.provider;
  if (lock) return lock;
  if (setup.model.startsWith("codex:")) return "codex";
  if (setup.model.startsWith("claude:")) return "claude";
  return autoProvider();
}
export function chooseModel(key: string) {
  setSetup("model", key);
  const chosen = chosenModel();
  if (chosen?.model.efforts.length) {
    const levels = chosen.model.efforts.map((e) => e.id);
    if (!levels.includes(setup.effort)) setSetup("effort", chosen.model.default_effort && levels.includes(chosen.model.default_effort) ? chosen.model.default_effort : levels[Math.min(2, levels.length - 1)]);
  }
}

export async function loadChats() {
  // The browser preview has sample setup chats too, so their model menu can be checked headless.
  if (!inTauri() && !isPreview()) return;
  try {
    const list = await setupChats.list();
    batch(() => {
      setSetup({ chats: list, loaded: true, error: null });
      if (!setup.current || !list.some((c) => c.id === setup.current)) setSetup("current", list.find((c) => !c.archived)?.id ?? null);
    });
    if (setup.current) await loadThread(setup.current);
  } catch (e) {
    setSetup({ loaded: true, error: said(e, "The setup chats could not be read") });
  }
}

function outcome(t: HarnessTurn): SetupPart[] {
  const who = aiName(t.provider);
  const out: SetupPart[] = [];
  const text = (t.reply || "").trim();
  if (text) out.push({ kind: "reply", text, rid: t.request_id });
  if (t.status && t.status !== "done" && t.status !== "completed" && t.detail) out.push({ kind: "reply", text: `**${who} stopped** · ${t.detail}`, rid: t.request_id });
  if (!out.length) out.push({ kind: "acts", text: `**${who} finished**`, off: true, rid: t.request_id });
  return out;
}
function parts(st: HarnessState): SetupPart[] {
  return st.turns.flatMap((t): SetupPart[] => {
    const user: SetupPart = { kind: "user", text: t.text, rid: t.request_id };
    if (st.active?.request_id === t.request_id) return [user, { kind: "acts", text: `**Working** · ${st.active.activity}`, running: true, rid: t.request_id }];
    return [user, ...outcome(t)];
  });
}
export async function loadThread(id: string) {
  try {
    const st = await setupChats.state(id);
    // A message running now keeps its live steps; otherwise the record is the truth.
    if (setup.working?.chat === id) return;
    setSetup("threads", id, parts(st));
  } catch (e) {
    setSetup("threads", id, [{ kind: "reply", text: `**${said(e, "This setup chat could not be read")}.**` }]);
  }
}
export async function openChat(id: string) {
  setSetup("current", id);
  await loadThread(id);
}

/** "Set up <platform>" (briefed from its playbook) or "Ask about setup" (platform null). */
export async function newChat(platform: Social | null, provider?: "claude" | "codex", firstWords?: string) {
  try {
    // A new chat takes the composer's AI (not the open chat's lock): Auto picks Claude first.
    const pick = setup.model.startsWith("codex:") ? "codex" : setup.model.startsWith("claude:") ? "claude" : autoProvider();
    const c = await setupChats.create(platform, provider ?? pick);
    batch(() => {
      setSetup("chats", (l) => [c, ...l]);
      setSetup({ current: c.id, error: null });
      setSetup("threads", c.id, []);
      if (firstWords && !setup.draft.trim()) setSetup("draft", firstWords);
    });
    return c;
  } catch (e) {
    setSetup("error", said(e, "The setup chat could not be started"));
    return null;
  }
}
export async function renameChat(id: string, name: string): Promise<string | null> {
  try {
    await setupChats.rename(id, name);
    setSetup("chats", (c) => c.id === id, "title", name.trim());
    return null;
  } catch (e) {
    return said(e, "The chat could not be renamed");
  }
}
export async function archiveChat(id: string, on: boolean) {
  try {
    await setupChats.archive(id, on);
    setSetup("chats", (c) => c.id === id, "archived", on);
    if (on && setup.current === id) setSetup("current", visibleChats()[0]?.id ?? null);
    if (!on) await openChat(id);
  } catch (e) {
    setSetup("error", said(e, "The chat could not be archived"));
  }
}

const add = (id: string, ...p: SetupPart[]) => setSetup("threads", id, (t) => [...(t ?? []), ...p]);
const newId = () => `s${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

/** Send the composer's message in the open setup chat (a new one when none is open). */
export async function send() {
  const text = setup.draft.trim();
  if (!text || setup.working) return;
  let chat = currentChat();
  if (!chat) chat = await newChat(null);
  if (!chat) return;
  const id = chat.id;
  const provider = chat.provider;
  if (provider === "codex" && setup.mode === "manual") {
    setSetup("error", "Codex runs trusted commands without asking. Choose Auto for Codex, or start a Claude chat for Manual.");
    return;
  }
  const chosen = chosenModel();
  const rid = newId();
  const files = setup.files.filter((f) => f.supported);
  batch(() => {
    setSetup({ draft: "", files: [], working: { chat: id, rid }, error: null });
    add(id, { kind: "user", text, rid, files: files.map((f) => f.name) }, { kind: "acts", text: `**${aiName(provider)} is answering**`, running: true, rid });
  });
  let out: SetupPart[];
  try {
    // As in a film chat: a chosen model is sent as chosen; Auto sends the newest model the account
    // lists that it hasn't refused this session (Codex), or leaves it to the provider (Claude Code).
    const model = chosen?.model.id ?? autoModel(provider)?.id ?? null;
    const t = await setupChats.send(id, rid, provider, text, setup.mode, model, chosen ? setup.effort : null, files.map((f) => f.path));
    noteModelOutcome(provider, model, t.status);
    out = outcome(t);
  } catch (e) {
    out = [{ kind: "reply", text: `**${said(e, `${aiName(provider)} could not answer`)}.**`, rid }];
  }
  setSetup(
    "threads",
    id,
    produce((list) => {
      const steps = list.filter((p) => p.rid === rid && p.kind === "tool").map((p) => ({ tool: p.who ?? "", cmd: p.text ?? "" }));
      const kept = list.filter((p) => !(p.rid === rid && ((p.kind === "acts" && p.running) || p.kind === "tool")));
      list.splice(0, list.length, ...kept, ...(steps.length ? [{ kind: "tools" as const, rid, steps }] : []), ...out);
      for (const p of list) if (p.rid === rid && p.kind === "approval" && !p.answered) p.answered = "Deny";
    }),
  );
  setSetup("working", null);
  void loadChats();
}

export async function stop() {
  const w = setup.working;
  if (!w) return;
  try {
    await setupChats.stop(w.chat, w.rid);
  } catch (e) {
    setSetup("error", said(e, "It could not be stopped"));
  }
}

export async function answer(chatId: string, part: SetupPart, allow: boolean) {
  if (!part.rid || !part.approval || part.answered) return;
  setSetup("threads", chatId, (p) => p.rid === part.rid && p.approval === part.approval, "answered", allow ? "Allow" : "Deny");
  try {
    await setupChats.answer(chatId, part.rid, part.approval, allow);
  } catch (e) {
    setSetup("error", said(e, "The answer did not reach the chat"));
  }
}

export async function attach() {
  try {
    const picked = await studio.attachmentsPick();
    setSetup("files", (f) => [...f, ...picked]);
  } catch (e) {
    setSetup("error", said(e, "Those files could not be attached"));
  }
}

/** Live events of a running setup message: its steps, and (Auto, Manual) each action it asks to take. */
function onEvent(chatId: string, rid: string, e: Record<string, unknown>) {
  const kind = String(e.event ?? "");
  if (kind === "activity") {
    const tool = String(e.tool ?? "");
    const cmd = String(e.action ?? "").slice(0, 8000);
    setSetup("threads", chatId, (t): SetupPart[] => {
      const list = t ?? [];
      return [...list.map((p) => (p.rid === rid && p.kind === "tool" && p.running ? { ...p, running: false } : p)), { kind: "tool", rid, who: tool, text: cmd, running: true }];
    });
  } else if (kind === "approval_request") {
    add(chatId, { kind: "approval", rid, approval: String(e.request_id ?? ""), who: String(e.tool ?? "Step"), text: String(e.command ?? "").slice(0, 8000) });
  }
}
if (inTauri())
  void import("@tauri-apps/api/event").then(({ listen }) =>
    listen<{ chat: string; request_id: string; event: Record<string, unknown> }>("setup-harness", ({ payload }) => onEvent(payload.chat, payload.request_id, payload.event ?? {})),
  );
