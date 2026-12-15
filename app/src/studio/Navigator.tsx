// The navigator (0.4.5): a collapsible drawer on the left, like the panels in Photoshop and Premiere
// and the sidebars in Claude and Codex. Projects hold films, films hold chats; the film and chat on
// screen are always the ones highlighted here. Collapsed, it is a thin rail with one button.
// "Manage chats…" (File menu) opens the full page: every film's chats, to open, rename or archive.
import { onPhone, phoneItems } from "./Phone";
import { createEffect, createSignal, For, on, onMount, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { studio, type FilmChat, type LibFilm } from "../engine";
import { lib, scan, setLib } from "../state/library";
import { film } from "../state/film";
import { busyIn } from "../state/busy";
import { MidName } from "../ui/MidName";
import { aiName, archiveChat, chat, currentChat, loadArchived, newChat, openChat, pickChat, refreshChats } from "../state/chat";
import { openLibFilm, setConfirm, setPrompt, tell } from "../shell/actions";
import { menuAt } from "../shell/overlay";
import { Modal } from "../shell/dialogs";
import { setDock, setUi, ui } from "../state/ui";
import { clips, playClip } from "./SessionClips";
import { sessionClip } from "./player-state";
import { kindOfFile, previewFile } from "./Preview";
import { I, IB } from "../ui/icons";

const KEY = "rw.nav.open";
function loadOpen(): boolean {
  try {
    return localStorage.getItem(KEY) !== "0";
  } catch {
    return true;
  }
}
export const [navOpen, setNavOpenSignal] = createSignal(loadOpen());
export function toggleNav() {
  const next = !navOpen();
  setNavOpenSignal(next);
  try {
    localStorage.setItem(KEY, next ? "1" : "0");
  } catch {
    // not kept this time
  }
}

/** Chats of films that are not open, read when their row is expanded. */
const [other, setOther] = createStore<Record<string, FilmChat[]>>({});
async function loadChats(path: string) {
  if (film.path === path) return void refreshChats(path);
  if (!chat.archived[path]) loadArchived(path);
  try {
    setOther(path, (await studio.harnessState(path)).chats);
  } catch {
    setOther(path, []);
  }
}
const chatsOf = (path: string): FilmChat[] => {
  const hidden = chat.archived[path] ?? [];
  return (film.path === path ? (chat.chats[path] ?? []) : (other[path] ?? [])).filter((c) => !hidden.includes(c.id));
};

/** Open a film (and, given one, a chat of it). */
async function openFilmChat(f: LibFilm, id?: string) {
  if (film.path === f.path) {
    setUi("view", "studio");
    if (id !== undefined) await openChat(f.path, id);
    return;
  }
  if (id !== undefined) pickChat(f.path, id);
  await openLibFilm(f);
}

const [open, setOpen] = createSignal<Set<string>>(new Set());
const isOpenNode = (k: string) => open().has(k);
function toggle(k: string, on?: boolean) {
  const s = new Set(open());
  if (on ?? !s.has(k)) s.add(k);
  else s.delete(k);
  setOpen(s);
}


/** Start a chat with one AI in a film (opening the film first). */
async function startChat(f: LibFilm, p: "claude" | "codex") {
  if (film.path !== f.path) await openLibFilm(f);
  newChat(f.path, p);
}

/** Delete a chat for good, after the user confirms. */
function deleteChat(f: LibFilm, c: FilmChat) {
  setConfirm({
    title: `Delete "${c.title || "Chat"}"?`,
    text: `Its ${c.turns} message${c.turns === 1 ? "" : "s"} leave ${f.name} for good. The film's files and what the chat made stay.`,
    detail: "This can't be undone in Reelwright.",
    ok: "Delete the chat",
    run: async () => {
      try {
        await studio.harnessDeleteChat(f.path, c.id);
        if (film.path === f.path) await refreshChats(f.path);
        else await loadChats(f.path);
        tell(`Deleted "${c.title || "Chat"}".`);
      } catch (e) {
        tell((e as { detail?: string }).detail ?? "The chat could not be deleted.");
      }
    },
  });
}

/** A chat's menu in the panel: open, rename, archive, delete, open its film. */
function chatMenu(f: LibFilm, c: FilmChat) {
  return [
    { label: "Open", icon: "newchat", run: () => void openFilmChat(f, c.id) },
    {
      label: "Rename",
      icon: "edit",
      disabled: !c.turns,
      run: () =>
        setPrompt({
          title: "Rename chat",
          label: `This chat uses ${aiName(c.provider)} · ${f.name}`,
          value: c.title,
          ok: "Rename",
          run: async (name: string) => {
            try {
              await studio.harnessRename(f.path, c.id, name);
              await loadChats(f.path);
              return null;
            } catch (e) {
              return (e as { title?: string }).title ?? "The chat could not be renamed.";
            }
          },
        }),
    },
    { label: "Archive", detail: "Hidden here and in the tabs; kept with the film", icon: "folder", run: () => void archiveChat(f.path, c.id, true).then(() => tell("Archived. File > Manage chats brings it back.")) },
    { label: "Delete…", detail: "Removes its messages from Reelwright for good", icon: "trash", run: () => deleteChat(f, c) },
    { sep: true },
    ...phoneItems(f.path, c),
    { sep: true },
    { label: `Open the film ${f.name}`, icon: "studio", run: () => void openFilmChat(f) },
  ];
}

/** The project the panel shows: the open film's, unless the user picked another (kept per session). Every film is
 *  in a project (0.9.2), so there is no "no project" to pick; one kept by an older version is let go. */
const [picked, setPicked] = createSignal<string | null | undefined>(undefined);
const PROJECT_KEY = "rw.nav.project";
try {
  const v = localStorage.getItem(PROJECT_KEY);
  if (v) setPicked(v);
} catch {
  // none kept
}
function pickProject(id: string | null) {
  setPicked(id ?? undefined);
  try {
    if (id) localStorage.setItem(PROJECT_KEY, id);
    else localStorage.removeItem(PROJECT_KEY);
  } catch {
    // not kept this time
  }
}

/** Show a project's films (0.9.2, the film switcher's project rows): in the Library, its films; elsewhere, the project
 *  panel opens on it. Nothing opens until a film is chosen. */
export function showProject(id: string) {
  if (ui.view === "library") {
    setLib("scope", { kind: "project", id });
    return;
  }
  if (!navOpen()) toggleNav();
  pickProject(id);
}

const shortAgo = (ms: number) => {
  const m = Math.max(0, (Date.now() - ms) / 60000);
  if (m < 1) return "now";
  if (m < 60) return `${Math.round(m)}m`;
  if (m < 1440) return `${Math.round(m / 60)}h`;
  return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric" });
};

/** One film in the panel: its chats and, when it's open, what it made (finals first). */
function FilmNode(props: { f: LibFilm }) {
  const f = () => props.f;
  const isOpen = () => film.path === f().path;
  const expanded = () => isOpenNode(f().path);
  createEffect(() => {
    if (expanded() && !isOpen() && !other[f().path]) void loadChats(f().path);
  });
  // A chat, a make or render job, or an edit render keeps going while another film is open (0.9.0).
  const running = () => busyIn(f().path);
  const newIn = (e: MouseEvent) =>
    menuAt(e.currentTarget as Element, () => (["claude", "codex"] as const).map((p) => ({ label: `New ${aiName(p)} chat`, detail: `in ${f().name}`, icon: "newchat", run: () => void startChat(f(), p) })), { width: 240 });
  return (
    <div class="nv2-film" classList={{ open: expanded() }}>
      <div class="nv2-row nv2-f" classList={{ on: isOpen() }}>
        <button type="button" class="nv2-tw" title={expanded() ? "Hide this film's chats and clips" : "Show this film's chats and clips"} aria-label={expanded() ? "Hide this film's chats and clips" : "Show this film's chats and clips"} onClick={() => toggle(f().path)}>
          <I n={expanded() ? "cd" : "cr"} s="xs" />
        </button>
        <button type="button" class="nv2-name" title={`${f().name}
${f().path}`} onClick={() => void openFilmChat(f())}>
          <I n="studio" s="xs" />
          <MidName text={f().name} class="ell" />
        </button>
        <Show when={running()}>
          {(words) => <span class="nv2-run" role="img" aria-label={words()} title={words()} />}
        </Show>
        <button type="button" class="nv2-act" title={`New chat in ${f().name}`} aria-label="New chat" onClick={newIn}>
          <I n="plus" s="xs" />
        </button>
      </div>
      <Show when={expanded()}>
        <For each={chatsOf(f().path)} fallback={<div class="nv2-row none">No chats yet</div>}>
          {(c) => (
            <div
              class="nv2-row nv2-c"
              classList={{ on: isOpen() && currentChat(f().path) === c.id }}
              onContextMenu={(e) => {
                e.preventDefault();
                menuAt(e.currentTarget as Element, () => chatMenu(f(), c), { width: 260 });
              }}
            >
              <button type="button" class="nv2-name" title={`${c.title || "Chat"} · ${aiName(c.provider)}`} onClick={() => void openFilmChat(f(), c.id)}>
                <span class="nv2-ai" data-ai={c.provider}>{c.provider === "codex" ? "X" : "C"}</span>
                <span class="ell">{c.title || "Chat"}</span>
              </button>
              <Show when={onPhone(f().path, c.id)}>
                <span class="nv2-ph" title="Live on your phone">
                  <I n="phone" s="xs" />
                </span>
              </Show>
              <span class="nv2-t">{shortAgo(c.last_ms)}</span>
              <button type="button" class="nv2-act" title="Rename, archive, delete" aria-label="Chat actions" onClick={(e) => menuAt(e.currentTarget as Element, () => chatMenu(f(), c), { width: 260 })}>
                <I n="more" s="xs" />
              </button>
            </div>
          )}
        </For>
        <Show when={isOpen() && clips().length > 0}>
          <div class="nv2-sub">Made</div>
          <For each={clips().slice(0, 5)}>
            {(a) => {
              const video = () => a.kind === "video" || /\.(mp4|mov|webm|mkv)$/i.test(a.path);
              return (
                <button
                  type="button"
                  class="nv2-row nv2-m"
                  classList={{ on: sessionClip()?.path === a.path }}
                  title={`${a.path}${video() ? " · plays in the player" : ""}`}
                  onClick={() => (video() ? void playClip(a, true) : void previewFile(a.path, a.title, kindOfFile(a.path)))}
                >
                  <I n={video() ? "play" : a.kind === "image" ? "image" : "sound"} s="xs" />
                  <span class="ell">{a.title || a.path.split(/[\\/]/).pop()}</span>
                  <Show when={a.final_artifact}>
                    <span class="nv2-tag">Final</span>
                  </Show>
                </button>
              );
            }}
          </For>
          <Show when={clips().length > 5}>
            <button type="button" class="nv2-row nv2-m more" onClick={() => setDock("scenes", true)}>
              <span class="ell">All {clips().length} in the Scenes panel</span>
            </button>
          </Show>
        </Show>
      </Show>
    </div>
  );
}

export default function Navigator() {
  onMount(() => {
    if (!lib.data) void scan();
  });
  const openProject = () => lib.data?.films.find((x) => x.path === film.path)?.project ?? null;
  // The open film unfolds, and the panel follows it to its project.
  createEffect(
    on(
      () => film.path,
      (p) => {
        if (!p) return;
        toggle(p, true);
        if (picked() !== undefined && picked() !== openProject()) pickProject(openProject());
      },
    ),
  );
  const projects = () => (lib.data?.projects ?? []).filter((p) => !p.archived);
  // A picked project that is gone (renamed, archived) gives way to the open film's.
  const shown = () => {
    const p = picked();
    return p && (!lib.data || projects().some((x) => x.id === p)) ? p : openProject();
  };
  const project = () => projects().find((p) => p.id === shown());
  /** The open film when it is outside every project: one the start couldn't move (it was in use), or one kept
   *  elsewhere on the computer. The panel shows it alone, with a way into a project. */
  const loose = () => (shown() === null ? (lib.data?.films.find((f) => f.path === film.path && !f.project) ?? null) : null);
  // By name, so a film stays where it is when it is clicked (0.9.0: the open film used to jump to the top).
  const films = () =>
    shown() === null
      ? [loose()].filter((f): f is LibFilm => !!f)
      : (lib.data?.films ?? []).filter((f) => f.project === shown() && !f.archived).sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" }));
  /**
   * Choosing a project shows its films in the panel (0.9.2); the film on screen stays until one is clicked. (0.9.0
   * opened the project's last film at once, and a newcomer opened a film by mistake that way.) A project with no
   * films says so, with New film.
   */
  const goProject = (id: string) => pickProject(id);
  const intoOwnProject = (f: LibFilm) => void import("../shell/actions").then((m) => m.moveFilms([f], null));
  const elsewhere = () => {
    if (!film.path || films().some((f) => f.path === film.path)) return null;
    const f = lib.data?.films.find((x) => x.path === film.path);
    const p = f?.project ? lib.data?.projects.find((x) => x.id === f.project)?.name : null;
    return `${film.name} is open${p ? `, in ${p}` : ""}.`;
  };
  const projectMenu = (e: MouseEvent) =>
    menuAt(
      e.currentTarget as Element,
      () => [
        { head: "Projects" },
        ...projects().map((p) => ({ label: p.name, swatch: p.color ? `--${p.color}` : "--faint", checked: shown() === p.id, run: () => goProject(p.id) })),
        ...(loose() ? [{ sep: true }, { label: `A new project named "${loose()!.name}"`, detail: "The open film moves into it", icon: "plus", run: () => intoOwnProject(loose()!) }] : []),
        { sep: true },
        { label: "New project…", icon: "plus", run: () => void import("../shell/actions").then((m) => m.newProject()) },
        { label: "Manage projects and films…", icon: "library", run: () => setUi("view", "library") },
        { label: "Manage chats…", icon: "newchat", run: () => void openChatsManager() },
      ],
      { width: 260 },
    );
  return (
    <Show
      when={navOpen()}
      fallback={
        <div class="nvrail">
          {/* 0.9.2: a word beside the icon, so the hidden list says what the button brings back. */}
          <button type="button" class="nvshow" title="Show the films list: this project's films and their chats (Ctrl+B)" aria-label="Show the films list" onClick={toggleNav}>
            <I n="list" s="s" />
            <span>Films</span>
          </button>
        </div>
      }
    >
      <div class="surf nav nv2">
        <div class="nv2-head">
          <button type="button" class="nv2-proj" title="Switch project" onClick={projectMenu}>
            <i class="sw" style={{ background: project()?.color ? `var(--${project()!.color})` : "var(--faint)" }} />
            <span class="ell">{project()?.name ?? "Choose a project"}</span>
            <I n="cd" s="xs" />
          </button>
          <IB n="collapse" title="Hide the films list (Ctrl+B). The Films button at the left edge brings it back." onClick={toggleNav} />
        </div>
        <div class="nv2-label">
          <span>Films</span>
          <span class="grow" />
          <button type="button" class="nv2-act vis" title="New film in this project" aria-label="New film" onClick={() => void import("../shell/actions").then((m) => m.newFilm(shown()))}>
            <I n="plus" s="xs" />
          </button>
        </div>
        <div class="nv2-tree">
          <For
            each={films()}
            fallback={
              <Show when={lib.data && shown() !== null} fallback={<div class="nv2-row none">{!lib.data ? "Reading the Library…" : "Choose a project above."}</div>}>
                <div class="nv2-row none" data-no-films style={{ "flex-direction": "column", "align-items": "flex-start", gap: "4px", height: "auto" }}>
                  <span>
                    No films yet ·{" "}
                    <button type="button" class="lnk" onClick={() => void import("../shell/actions").then((m) => m.newFilm(shown()))}>
                      New film
                    </button>
                  </span>
                  <Show when={elsewhere()}>{(w) => <span class="faint">{w()}</span>}</Show>
                </div>
              </Show>
            }
          >
            {(f) => <FilmNode f={f} />}
          </For>
          <Show when={loose()}>
            {(f) => (
              <button type="button" class="nv2-row nv2-m more" data-into-project title={`Move "${f().name}" and its files into a new project named after it`} onClick={() => intoOwnProject(f())}>
                <I n="plus" s="xs" />
                <span class="ell">Put it in its own project</span>
              </button>
            )}
          </Show>
        </div>
      </div>
    </Show>
  );
}

// ---- Manage chats: the full page ----
const [managing, setManaging] = createSignal(false);
const [rows, setRows] = createStore<{ f: LibFilm; c: FilmChat; archived: boolean }[]>([]);
export async function openChatsManager() {
  setManaging(true);
  if (!lib.data) await scan();
  const out: { f: LibFilm; c: FilmChat; archived: boolean }[] = [];
  for (const f of lib.data?.films ?? []) {
    try {
      const st = await studio.harnessState(f.path);
      let hidden: string[] = chat.archived[f.path] ?? [];
      try {
        hidden = chat.archived[f.path] ?? JSON.parse(localStorage.getItem(`rw.chats.archived.${f.path}`) ?? "[]");
      } catch {
        // none archived
      }
      for (const c of st.chats) out.push({ f, c, archived: hidden.includes(c.id) });
    } catch {
      // a film without a session
    }
  }
  out.sort((a, b) => b.c.last_ms - a.c.last_ms);
  setRows(out);
}
const when = (ms: number) => new Date(ms).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

export function ChatsManager() {
  return (
    <Show when={managing()}>
      <Modal title="Chats" width={900} onClose={() => setManaging(false)} foot={<span class="faint">One AI per chat. Archived chats stay with their film.</span>}>
        <div class="cmgr">
          <table>
            <thead>
              <tr>
                <th>Chat</th>
                <th>AI</th>
                <th>Film</th>
                <th>Messages</th>
                <th>Last used</th>
                <th />
              </tr>
            </thead>
            <tbody>
              <For each={rows} fallback={<tr><td colSpan={6} class="faint">No chats yet. A film's first message starts one.</td></tr>}>
                {(r, i) => (
                  <tr classList={{ off: r.archived }}>
                    <td class="ell">{r.c.title || "Chat"}</td>
                    <td>
                      <span class="aib" data-ai={r.c.provider}>{aiName(r.c.provider)}</span>
                    </td>
                    <td class="ell">{r.f.name}</td>
                    <td>{r.c.turns}</td>
                    <td>{when(r.c.last_ms)}</td>
                    <td class="acts">
                      <div class="cacts">
                      <button
                        type="button"
                        class="tbn"
                        title="Close this list and open the chat in its film"
                        onClick={async () => {
                          setManaging(false);
                          await openFilmChat(r.f, r.c.id);
                        }}
                      >
                        Open
                      </button>
                      <button
                        type="button"
                        class="tbn"
                        title="Give this chat another name"
                        onClick={() =>
                          setPrompt({
                            title: "Rename chat",
                            label: `This chat uses ${aiName(r.c.provider)}`,
                            value: r.c.title,
                            ok: "Rename",
                            run: async (name) => {
                              try {
                                await studio.harnessRename(r.f.path, r.c.id, name);
                                setRows(i(), "c", "title", name.trim() || r.c.title);
                                if (film.path === r.f.path) await refreshChats(r.f.path);
                                return null;
                              } catch (e) {
                                return (e as { title?: string }).title ?? "The chat could not be renamed.";
                              }
                            },
                          })
                        }
                      >
                        Rename
                      </button>
                      <button
                        type="button"
                        class="tbn"
                        title={r.archived ? "Put this chat back in its film's tabs" : "Take this chat out of its film's tabs: it stays with the film"}
                        onClick={async () => {
                          await archiveChat(r.f.path, r.c.id, !r.archived);
                          setRows(i(), "archived", !r.archived);
                          tell(r.archived ? "Archived. It stays with the film." : "Back in the film's tabs.");
                        }}
                      >
                        {r.archived ? "Unarchive" : "Archive"}
                      </button>
                      </div>
                    </td>
                  </tr>
                )}
              </For>
            </tbody>
          </table>
        </div>
      </Modal>
    </Show>
  );
}
