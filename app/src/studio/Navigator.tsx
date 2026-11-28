// The navigator (0.4.5): a collapsible drawer on the left, like the panels in Photoshop and Premiere
// and the sidebars in Claude and Codex. Projects hold films, films hold chats; the film and chat on
// screen are always the ones highlighted here. Collapsed, it is a thin rail with one button.
// "Manage chats…" (File menu) opens the full page: every film's chats, to open, rename or archive.
import { onPhone, phoneItems } from "./Phone";
import { createEffect, createSignal, For, on, onMount, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { studio, type FilmChat, type LibFilm } from "../engine";
import { lib, scan } from "../state/library";
import { film } from "../state/film";
import { aiName, archiveChat, chat, currentChat, loadArchived, newChat, openChat, pickChat, refreshChats } from "../state/chat";
import { openLibFilm, setPrompt, tell } from "../shell/actions";
import { menuAt } from "../shell/overlay";
import { Modal } from "../shell/dialogs";
import { setDock, setUi } from "../state/ui";
import { clips, playClip } from "./SessionClips";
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

const agoText = (ms: number) => {
  const m = Math.max(0, (Date.now() - ms) / 60000);
  if (m < 2) return "just now";
  if (m < 60) return `${Math.round(m)} min ago`;
  if (m < 1440) return `${Math.round(m / 60)} h ago`;
  if (m < 2880) return "yesterday";
  return new Date(ms).toLocaleDateString(undefined, { month: "short", day: "numeric" });
};

/** Start a chat with one AI in a film (opening the film first). */
async function startChat(f: LibFilm, p: "claude" | "codex") {
  if (film.path !== f.path) await openLibFilm(f);
  newChat(f.path, p);
}

/** A chat's menu in the panel: open, rename, archive, open its film. */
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
    { sep: true },
    ...phoneItems(f.path, c),
    { sep: true },
    { label: `Open the film ${f.name}`, icon: "studio", run: () => void openFilmChat(f) },
  ];
}

/** A project in the panel: its chats (from all its films), newest first, then its films. The open
 *  film's project lists its films, and the open film lists what it made (finals first), so a click
 *  plays it; other projects keep their films folded (0.5.3, Ben: "films ... associated with the
 *  current project", "navigate to relevant assets"). */
function ProjectNode(props: { id: string | null; name: string; color: string | null; films: LibFilm[] }) {
  const key = `p:${props.id ?? ""}`;
  const expanded = () => isOpenNode(key);
  createEffect(() => {
    if (expanded()) for (const f of props.films) if (film.path !== f.path && !other[f.path]) void loadChats(f.path);
  });
  const rows = () =>
    props.films
      .flatMap((f) => chatsOf(f.path).map((c) => ({ f, c })))
      .sort((x, y) => y.c.last_ms - x.c.last_ms);
  const [showFilms, setShowFilms] = createSignal(false);
  const current = () => props.films.some((f) => f.path === film.path);
  const newIn = (e: MouseEvent) =>
    menuAt(e.currentTarget as Element, () =>
      (["claude", "codex"] as const).map((p) =>
        props.films.length > 1
          ? { label: `New ${aiName(p)} chat`, icon: "newchat", sub: () => props.films.map((f) => ({ label: `in ${f.name}`, run: () => void startChat(f, p) })) }
          : { label: `New ${aiName(p)} chat`, icon: "newchat", run: () => void startChat(props.films[0], p) },
      ),
    );
  return (
    <>
      <div class="nvrow proj">
        <button type="button" class="nvpl" onClick={() => toggle(key)}>
          <I n={expanded() ? "cd" : "cr"} s="xs" />
          <i class="sw" style={{ background: props.color ? `var(--${props.color})` : "var(--faint)" }} />
          <span class="ell">{props.name}</span>
        </button>
        <button type="button" class="nvadd" title={`New chat in ${props.name}`} aria-label={`New chat in ${props.name}`} onClick={newIn}>
          <I n="plus" s="xs" />
        </button>
      </div>
      <Show when={expanded()}>
        <For each={rows()} fallback={<div class="nvrow nchat none">No chats yet. + starts one.</div>}>
          {(r) => (
            <div
              class="nvrow nchat"
              classList={{ on: film.path === r.f.path && currentChat(r.f.path) === r.c.id }}
              onContextMenu={(e) => {
                e.preventDefault();
                menuAt(e.currentTarget as Element, () => chatMenu(r.f, r.c), { width: 260 });
              }}
            >
              <button type="button" class="nvc" title={`${r.c.title || "Chat"} · ${aiName(r.c.provider)} · ${r.f.name}`} onClick={() => void openFilmChat(r.f, r.c.id)}>
                <span class="ai" data-ai={r.c.provider}>{aiName(r.c.provider)}</span>
                <span class="nvt">
                  <span class="ell">{r.c.title || "Chat"}</span>
                  <span class="nvs ell">
                    <Show when={onPhone(r.f.path, r.c.id)}>
                      <span class="phl" title="On your phone now. Its menu takes it back.">
                        <I n="phone" s="xs" /> On your phone ·{" "}
                      </span>
                    </Show>
                    {r.f.name} · {agoText(r.c.last_ms)}
                  </span>
                </span>
              </button>
              <button type="button" class="nvmore" title="Rename, archive or open" aria-label="Chat actions" onClick={(e) => menuAt(e.currentTarget as Element, () => chatMenu(r.f, r.c), { width: 260 })}>
                <I n="more" s="xs" />
              </button>
            </div>
          )}
        </For>
        <Show
          when={current()}
          fallback={
            <>
              <button type="button" class="nvrow nfilms" onClick={() => setShowFilms((x) => !x)}>
                <I n={showFilms() ? "cd" : "cr"} s="xs" />
                <span class="ell">Films</span>
                <span class="n">{props.films.length}</span>
              </button>
              <Show when={showFilms()}>
                <For each={props.films}>
                  {(f) => (
                    <button type="button" class="nvrow nfilm" title={f.path} onClick={() => void openFilmChat(f)}>
                      <I n="studio" s="xs" />
                      <span class="ell">{f.name}</span>
                    </button>
                  )}
                </For>
              </Show>
            </>
          }
        >
          <div class="nvrow nfilms static">
            <span class="ell">Films in {props.name}</span>
            <span class="n">{props.films.length}</span>
          </div>
          <For each={props.films}>
            {(f) => (
              <>
                <button type="button" class="nvrow nfilm" classList={{ on: film.path === f.path }} title={f.path} onClick={() => void openFilmChat(f)}>
                  <I n="studio" s="xs" />
                  <span class="ell">{f.name}</span>
                </button>
                <Show when={film.path === f.path}>
                  <For each={clips().slice(0, 6)}>
                    {(a) => {
                      const video = () => a.kind === "video" || /\.(mp4|mov|webm|mkv)$/i.test(a.path);
                      return (
                        <button
                          type="button"
                          class="nvrow nasset"
                          title={`${a.path}${video() ? " · plays in the player" : ""}`}
                          onClick={() => (video() ? void playClip(a, true) : void previewFile(a.path, a.title, kindOfFile(a.path)))}
                        >
                          <I n={video() ? "video" : a.kind === "image" ? "image" : "sound"} s="xs" />
                          <span class="ell">{a.title || a.path.split(/[\\/]/).pop()}</span>
                          <Show when={a.final_artifact}>
                            <span class="n">Final</span>
                          </Show>
                        </button>
                      );
                    }}
                  </For>
                  <Show when={clips().length > 0}>
                    <button type="button" class="nvrow nasset more" onClick={() => setDock("scenes", true)}>
                      <span class="ell">Show all in Scenes ({clips().length})</span>
                    </button>
                  </Show>
                </Show>
              </>
            )}
          </For>
        </Show>
      </Show>
    </>
  );
}

export default function Navigator() {
  onMount(() => {
    if (!lib.data) void scan();
  });
  // The film on screen: its project and its chats are unfolded.
  createEffect(
    on(
      () => film.path,
      (p) => {
        if (!p) return;
        const f = lib.data?.films.find((x) => x.path === p);
        toggle(p, true);
        toggle(`p:${f?.project ?? ""}`, true);
      },
    ),
  );
  const currentProject = () => lib.data?.films.find((x) => x.path === film.path)?.project ?? null;
  const projects = () =>
    (lib.data?.projects ?? []).filter((p) => !p.archived).sort((a, b) => Number(b.id === currentProject()) - Number(a.id === currentProject()));
  const filmsIn = (id: string | null) =>
    (lib.data?.films ?? []).filter((f) => (f.project ?? null) === id && !f.archived).sort((a, b) => (b.edited_ms ?? 0) - (a.edited_ms ?? 0));
  return (
    <Show
      when={navOpen()}
      fallback={
        <div class="nvrail">
          <IB n="list" title="Show projects and chats (Ctrl+B)" onClick={toggleNav} />
        </div>
      }
    >
      <div class="surf nav">
        <div class="dh">
          <span>Projects</span>
          <span class="grow" />
          <IB n="collapse" title="Hide projects and chats (Ctrl+B)" onClick={toggleNav} />
        </div>
        <div class="nvtree">
          <For each={[...projects().map((p) => ({ id: p.id as string | null, name: p.name, color: p.color })), { id: null, name: "Not in a project", color: null }]}>
            {(p) => (
              <Show when={filmsIn(p.id).length}>
                <ProjectNode id={p.id} name={p.name} color={p.color} films={filmsIn(p.id)} />
              </Show>
            )}
          </For>
          <Show when={!lib.data}>
            <div class="nvrow none">Reading the Library…</div>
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
