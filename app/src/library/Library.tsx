// The Library (BRIEF item 6): the Projects dock, the films as a grid of poster
// frames or a dense list, the Details dock, and the Director. Everything is
// read from the Library folder (Videos\Reelwright by default, or the folder in
// Settings) by library_scan; selection works like a desktop list (click,
// ctrl-click, shift-click), with a right-click menu. The file operations are
// rw_studio's Library operations; Delete asks first, then uses the Recycle Bin.
import { createEffect, createResource, createSignal, For, on, Match, onCleanup, onMount, Show, Switch, untrack } from "solid-js";
import type { LibFilm } from "../engine";
import { studio } from "../engine";
import { s4 } from "../engine/slice4";
import { ago, colorOf, gb, keepSelectionInView, lib, placeOf, progressOf, projectOf, refreshOnFocus, scan, search, select, selectedFilms, setLib, statusOf, statusTip, visible, type Scope, type SortKey } from "../state/library";
import { isCollapsed, isOpen, paneSize, setDock, setPane, setUi, toggleCollapsed, ui } from "../state/ui";
import { mmss } from "../state/film";
import { addExistingFolder, archiveFilms, deleteProject, duplicateFilms, filmsInProject, moveFilms, newFilm, newProject, renameProject, openFromLibrary, openSettings, recycleFilms, relIn, renameFilm, revealFile, revealFilm, shortRoot, tell } from "../shell/actions";
import { playFileOf } from "../studio/Preview";
import { contextMenu, menuAt, type MenuItem } from "../shell/overlay";
import Gutter, { type Side } from "../shell/Gutter";
import { SideDirector, sideSplit } from "../studio/Studio";
import { seedOf, thumb } from "../ui/art";
import { I, IB } from "../ui/icons";
import { aiName, chat, pickChat } from "../state/chat";
import { rv, shortsOf, startReview, withShorts } from "../state/filmreview";
import ReviewView, { ApprovalMark } from "./Review";

const len = (f: LibFilm) => (f.seconds != null ? mmss(f.seconds) : "");
const stClass = (f: LibFilm) => {
  const s = statusOf(f);
  if (/^Review cut/.test(s)) return "r";
  if (f.needs_you) return "n";
  if (s === "Final") return "f";
  if (s === "Published") return "p";
  return "w";
};
const art = (f: LibFilm) => thumb(seedOf(f.name) % 17, f.name, seedOf(f.project ?? "") % 6);
const posterOf = (f: LibFilm) => f.poster;
const posterHtml = (f: LibFilm) => (posterOf(f) != null ? thumb(posterOf(f)!, f.name) : art(f));

function Status(props: { f: LibFilm }) {
  const k = () => stClass(props.f);
  return (
    <span class={`st ${k()}`} data-film-status title={statusTip(props.f)}>
      <Show when={k() === "n"}>
        <I n="quest" s="xs" />
      </Show>
      <Show when={k() === "f"}>
        <I n="check" s="xs" />
      </Show>
      <Show when={k() === "p"}>
        <I n="globe" s="xs" />
      </Show>
      {statusOf(props.f)}
    </span>
  );
}
const Tag = (props: { f: LibFilm }) => <i class="ptag" style={{ background: colorOf(props.f) ? `var(--${colorOf(props.f)})` : "var(--faint)" }} />;

// The file operations (duplicate, Short, rename, move, archive and restore,
// Recycle Bin) are rw_studio::library operations over the Library index.
function filmMenu(): MenuItem[] {
  const sel = selectedFilms();
  const n = sel.length;
  const one = n === 1;
  const projects = lib.data?.projects.filter((p) => !p.archived) ?? [];
  const archived = sel.length > 0 && sel.every((f) => f.archived || lib.data?.projects.find((p) => p.id === f.project)?.archived);
  const shorts = one ? withShorts(sel[0]) : [];
  return [
    one
      ? { label: "Open", icon: "studio", accel: "Enter", run: () => void openFromLibrary() }
      : { label: `Review ${n} films`, icon: "play", run: () => startReview(sel) },
    ...(shorts.length > 1 ? [{ label: sel[0].short_of ? "Review with its film and Shorts" : "Review with its shorts", icon: "play", run: () => startReview(shorts) }] : []),
    { label: one ? "Duplicate as a new film" : "Duplicate as new films", icon: "copy", accel: "Ctrl+D", run: () => duplicateFilms(sel, false) },
    { label: "Make a Short from this", icon: "video", hint: one ? undefined : "one film only", disabled: !one, run: () => duplicateFilms(sel, true) },
    { label: "Rename", icon: "edit", accel: "F2", disabled: !one, run: () => renameFilm(sel[0]) },
    { sep: true },
    {
      label: "Move to project",
      icon: "folder",
      sub: () => [
        ...projects.map((p) => ({
          label: p.name,
          swatch: p.color ? `--${p.color}` : "--faint",
          checked: sel.every((f) => f.project === p.id),
          run: () => void moveFilms(sel, p.id),
        })),
        { sep: true },
        // Every film is in a project (0.9.2): out of one is into another, a new one named after the film.
        { label: one ? `A new project named "${sel[0]?.name}"` : "A new project for each, named after it", icon: "plus", run: () => void moveFilms(sel, null) },
      ],
    },
    { label: "Reveal in Explorer", icon: "laptop", accel: "Ctrl+Shift+E", disabled: !one, run: () => void revealFilm(sel[0]?.path) },
    { sep: true },
    archived
      ? { label: "Restore from the archive", icon: "library", run: () => void archiveFilms(sel, true) }
      : { label: "Archive", icon: "library", run: () => void archiveFilms(sel, false) },
    { label: "Delete", icon: "trash", accel: "Delete", hint: "to the Recycle Bin", run: () => recycleFilms(sel) },
  ];
}

/** A project row's right-click menu (0.9.2): Rename, and Delete (an empty project only; one with films says so). */
function projectMenu(id: string): MenuItem[] {
  const n = filmsInProject(id).length;
  return [
    { label: "New film in this project", icon: "plus", run: () => newFilm(id) },
    { sep: true },
    { label: "Rename", icon: "edit", run: () => renameProject(id) },
    { label: "Delete", icon: "trash", hint: n ? `holds ${n} film${n === 1 ? "" : "s"}` : "to the Recycle Bin", run: () => deleteProject(id) },
  ];
}

/** The Projects and Details docks' widths until their bars are dragged (then ui.panes.library keeps them). */
const PROJECTS_W = 196;
const DETAILS_W = 256;

function ProjectsDock() {
  const counts = () => ({
    all: visible({ kind: "all" }).length,
    recent: visible({ kind: "recent" }).length,
    needs: visible({ kind: "needs" }).length,
    archived: visible({ kind: "archived" }).length,
  });
  const is = (s: Scope) => lib.scope.kind === s.kind && (s.kind !== "project" || (lib.scope.kind === "project" && lib.scope.id === s.id));
  // Films dragged onto a project move there.
  const dropTo = (s: Scope) => (s.kind === "project" ? s.id : undefined);
  const Row = (p: { s: Scope; icon?: string; swatch?: string; name: string; n: number; badge?: boolean }) => (
    <button
      type="button"
      class="pj"
      title={rowTip(p.s, p.name)}
      classList={{ on: is(p.s) }}
      onClick={() => setLib("scope", p.s)}
      onContextMenu={(e) => {
        const s = p.s;
        if (s.kind === "project") contextMenu(e, () => [...projectMenu(s.id), ...projectReviewItems(s)]);
      }}
      onDragOver={(e) => {
        if (dropTo(p.s) === undefined || !e.dataTransfer?.types.includes("application/x-rw-films")) return;
        e.preventDefault();
        e.currentTarget.classList.add("dropon");
      }}
      onDragLeave={(e) => e.currentTarget.classList.remove("dropon")}
      onDrop={(e) => {
        e.currentTarget.classList.remove("dropon");
        const to = dropTo(p.s);
        const raw = e.dataTransfer?.getData("application/x-rw-films");
        if (to === undefined || !raw) return;
        e.preventDefault();
        const paths: string[] = JSON.parse(raw);
        void moveFilms((lib.data?.films ?? []).filter((f) => paths.includes(f.path)), to);
      }}
    >
      <Show when={p.swatch} fallback={<I n={p.icon ?? "folder"} s="s" />}>
        <i class="ptag" style={{ background: p.swatch }} />
      </Show>
      <span class="ell">{p.name}</span>
      <Show when={p.badge && p.n > 0} fallback={<span class="c">{p.n || ""}</span>}>
        <span class="npm">{p.n}</span>
      </Show>
    </button>
  );
  return (
    <Show
      when={!isCollapsed("projects")}
      fallback={
        <button type="button" class="surf dock folded" title="Projects: click to open" onClick={() => toggleCollapsed("projects")}>
          <I n="cr" s="xs" />
          <span>Projects</span>
        </button>
      }
    >
      <div class="surf dock" data-pane="projects" style={{ width: `${paneSize("library", "projects") ?? PROJECTS_W}px` }}>
        <div class="dh" onDblClick={() => toggleCollapsed("projects")} title="Double-click to fold">
          <span>Projects</span>
          <span class="grow" />
          <IB n="float" title="Float (next round)" onClick={() => tell("Not built yet: floating panels", "stub")} />
          <IB n="x" title="Close Projects (Ctrl+Alt+O)" onClick={() => setDock("projects", false)} disabled={ui.locked} />
        </div>
        <div class="ls pjs">
          <Row s={{ kind: "all" }} icon="library" name="All films" n={counts().all} />
          <Row s={{ kind: "recent" }} icon="clock" name="Recent" n={counts().recent} />
          <Row s={{ kind: "needs" }} icon="quest" name="Needs you" n={counts().needs} badge />
          <div class="pjh">
            Projects
            <span class="grow" />
            <IB n="plus" title="New project…" onClick={() => newProject()} />
          </div>
          <For each={lib.data?.projects.filter((p) => !p.archived) ?? []}>
            {(p) => (
              <Row s={{ kind: "project", id: p.id }} swatch={p.color ? `var(--${p.color})` : "var(--faint)"} name={p.name} n={(lib.data?.films ?? []).filter((f) => f.project === p.id).length} />
            )}
          </For>
          <Show when={!(lib.data?.projects.length)}>
            <div class="dempty">No projects yet. A project holds a client's or a series' films.</div>
          </Show>
          <div class="pjh other">Other</div>
          <Row s={{ kind: "archived" }} icon="folder" name="Archived" n={counts().archived} />
        </div>
        <div class="pjfoot">
          <button type="button" class="tbn" title="Pick a film folder kept elsewhere; it is copied into the Library" onClick={() => void addExistingFolder()}>
            <I n="folder" s="s" />
            Add existing folder
          </button>
          <button type="button" class="lnk faint" title={`${lib.data?.root ?? ""} · Settings > Library location`} onClick={openSettings}>
            {shortRoot()}
          </button>
        </div>
      </div>
    </Show>
  );
}

/** A project's right-click items for Review (kept apart so other project items sit beside them). */
function projectReviewItems(s: Scope) {
  const films = visible(s);
  return [{ label: films.length ? `Review all films (${films.length})` : "Review all films", icon: "play", disabled: !films.length, hint: films.length ? undefined : "no films yet", run: () => startReview(films) }];
}

function Head() {
  const sortMenu = (el: Element) =>
    menuAt(el, () =>
      ([["edited", "Last edited"], ["name", "Name"], ["project", "Project"], ["length", "Length"], ["status", "Status"]] as [SortKey, string][]).map(([k, label]) => ({
        label,
        checked: lib.sort === k,
        run: () => setLib({ sort: k, desc: k === "edited" || k === "length" }),
      })),
    );
  const sortName: Record<SortKey, string> = { edited: "Last edited", name: "Name", project: "Project", length: "Length", status: "Status" };
  return (
    <div class="libh">
      <h1>Library</h1>
      <label class="fld">
        <I n="search" s="s" />
        <input placeholder="Search films" value={lib.search} onInput={(e) => search(e.currentTarget.value)} aria-label="Search films" />
      </label>
      <button type="button" class="chipf" title="Show films by their status. Not built yet: every film shows for now." onClick={(e) => menuAt(e.currentTarget, () => [{ label: "Every status", checked: true, run: () => {} }, { label: "Filtering by status arrives with rw-core's film states", disabled: true }])}>
        Status
        <I n="cd" s="xs" />
      </button>
      <button
        type="button"
        class="chipf"
        title="Show every film, or only the films in one project"
        onClick={(e) =>
          menuAt(e.currentTarget, () => [
            { label: "Every project", checked: lib.scope.kind === "all", run: () => setLib("scope", { kind: "all" }) },
            ...(lib.data?.projects ?? []).map((p) => ({ label: p.name, swatch: p.color ? `--${p.color}` : "--faint", checked: lib.scope.kind === "project" && lib.scope.id === p.id, run: () => setLib("scope", { kind: "project", id: p.id }) })),
          ])
        }
      >
        Project
        <I n="cd" s="xs" />
      </button>
      <button type="button" class="chipf" title="Show films from any time, or only those from the last two weeks" onClick={(e) => menuAt(e.currentTarget, () => [{ label: "Any time", checked: lib.scope.kind !== "recent", run: () => setLib("scope", { kind: "all" }) }, { label: "Last two weeks", checked: lib.scope.kind === "recent", run: () => setLib("scope", { kind: "recent" }) }])}>
        Date
        <I n="cd" s="xs" />
      </button>
      <span class="grow" />
      <Show when={lib.scope.kind === "project" && visible().length > 0}>
        <button type="button" class="tbn ol" data-review-project title="Watch this project's films one after another and approve each one" onClick={() => startReview(visible())}>
          <I n="play" s="s" />
          Review all films
        </button>
      </Show>
      <button type="button" class="chipf" title="Choose the order the films are shown in" onClick={(e) => sortMenu(e.currentTarget)}>
        Sort <b>{sortName[lib.sort]}</b>
        <I n="cd" s="xs" />
      </button>
      <div class="vt" role="radiogroup" aria-label="View">
        <button type="button" role="radio" aria-checked={ui.libraryView === "grid"} classList={{ on: ui.libraryView === "grid" }} title="Poster frames" onClick={() => setUi("libraryView", "grid")}>
          <I n="grid" s="s" />
        </button>
        <button type="button" role="radio" aria-checked={ui.libraryView === "list"} classList={{ on: ui.libraryView === "list" }} title="List" onClick={() => setUi("libraryView", "list")}>
          <I n="list" s="s" />
        </button>
      </div>
      <button type="button" class="pbn" title="New film (Ctrl+N)" onClick={() => void newFilm()}>
        <I n="plus" s="s" />
        New film
      </button>
    </div>
  );
}

const how = (e: MouseEvent) => (e.ctrlKey ? "ctrl" : e.shiftKey ? "shift" : "plain");
/** Dragging a film carries the whole selection when the film is in it. */
function dragFilms(e: DragEvent, f: LibFilm) {
  const sel = lib.selected.includes(f.id) ? selectedFilms() : [f];
  e.dataTransfer?.setData("application/x-rw-films", JSON.stringify(sel.map((x) => x.path)));
  e.dataTransfer?.setData("text/plain", sel.map((x) => x.path).join("\n"));
  if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
}

function Grid() {
  return (
    <div class="pgrid" onClick={(e) => e.target === e.currentTarget && setLib("selected", [])}>
      <For each={visible()}>
        {(f) => {
          // Drawn once per card: re-drawing it between the two clicks of a double-click would lose the double-click.
          const poster = untrack(() => posterHtml(f));
          return (
          <div
            class="pc"
            classList={{ on: lib.selected.includes(f.id) }}
            onClick={(e) => select(f.id, how(e))}
            onDblClick={() => void openFromLibrary()}
            onContextMenu={(e) => {
              select(f.id, "keep");
              contextMenu(e, filmMenu);
            }}
            draggable="true"
            onDragStart={(e) => dragFilms(e, f)}
          >
            <div class="ph">
              <Show when={lib.posters[f.path]} fallback={<div class="phs" innerHTML={poster} />}>
                {(url) => <img class="phs real" src={url()} alt="" draggable={false} />}
              </Show>
              <Show when={len(f)}>
                <span class="dur num">{len(f)}</span>
              </Show>
              <Show when={f.needs_you}>
                <span class="nd npm">?</span>
              </Show>
              <ApprovalMark f={f} />
            </div>
            <div class="nm">{f.name}</div>
            <div class="ml">
              <Show when={projectOf(f)}>
                <Tag f={f} />
                <span class="ell">{projectOf(f)!.name}</span>
              </Show>
              <Status f={f} />
            </div>
            <div class="ed" data-film-progress title={statusTip(f)}>
              {ago(f.edited_ms)} · {progressOf(f)}
            </div>
          </div>
          );
        }}
      </For>
      <button type="button" class="pc new" title="Start a new film (Ctrl+N). You can also drop a folder or files here." onClick={() => void newFilm()}>
        <I n="plus" />
        <span>New film</span>
        <small>or drop a folder or files here</small>
      </button>
    </div>
  );
}

function List() {
  const col = (k: SortKey, label: string) => (
    <button type="button" classList={{ s: lib.sort === k }} title={`Put the films in order by ${label.toLowerCase()}. Click again to turn the order around.`} onClick={() => setLib({ sort: k, desc: lib.sort === k ? !lib.desc : k === "edited" || k === "length" })}>
      {label}
      <Show when={lib.sort === k}>
        <I n={lib.desc ? "down" : "up"} s="xs" />
      </Show>
    </button>
  );
  return (
    <>
      <div class="lgr hd">
        <span />
        {col("name", "Name")}
        {col("project", "Project")}
        {col("length", "Length")}
        {col("status", "Status")}
        {col("edited", "Last edited")}
        <span>Rendered on</span>
      </div>
      <div class="lrs" role="listbox" aria-multiselectable="true" aria-label="Films">
        <For each={visible()}>
          {(f) => {
            const poster = untrack(() => posterHtml(f));
            return (
            <div
              class="lgr lr"
              role="option"
              aria-selected={lib.selected.includes(f.id)}
              classList={{ on: lib.selected.includes(f.id) }}
              onClick={(e) => select(f.id, how(e))}
              onDblClick={() => void openFromLibrary()}
              onContextMenu={(e) => {
                select(f.id, "keep");
                contextMenu(e, filmMenu);
              }}
              draggable="true"
              onDragStart={(e) => dragFilms(e, f)}
            >
              <Show when={lib.posters[f.path]} fallback={<div class="th" innerHTML={poster} />}>
                {(url) => <img class="th real" src={url()} alt="" draggable={false} />}
              </Show>
              <span class="nm ell">
                {f.name} <ApprovalMark f={f} />
              </span>
              <span class="pj2">
                <Show when={projectOf(f)} fallback={<span class="fa ell">{placeOf(f)}</span>}>
                  <Tag f={f} />
                  <span class="ell">{projectOf(f)!.name}</span>
                </Show>
              </span>
              <span class="mu num">{len(f)}</span>
              <span>
                <Status f={f} />
              </span>
              <span class="mu">{ago(f.edited_ms)}</span>
              <span class="fa">{f.rendered_on ?? ""}</span>
            </div>
            );
          }}
        </For>
      </div>
    </>
  );
}

function Empty() {
  return (
    <div class="libempty">
      <span class="em">
        <I n="library" />
      </span>
      <b data-empty-head>{lib.search ? "No films match that search" : lib.scope.kind === "project" ? "No films yet" : "No films here yet"}</b>
      <span>
        {lib.search
          ? "Try another word, or clear the search."
          : `Each film is a folder in ${shortRoot()}. Start one, or open a film and tell the Director what you need.`}
      </span>
      <Show when={!lib.search}>
        <div class="row" style={{ gap: "8px", "margin-top": "6px" }}>
          <button type="button" class="pbn" title="Start a new film (Ctrl+N)" onClick={() => void newFilm()}>
            <I n="plus" s="s" />
            New film
          </button>
          <button type="button" class="tbn ol" title="Pick a film folder kept elsewhere; it is copied into the Library" onClick={() => void addExistingFolder()}>
            <I n="folder" s="s" />
            Add existing folder
          </button>
        </div>
      </Show>
    </div>
  );
}

function Details() {
  const sel = () => selectedFilms();
  const one = () => (sel().length === 1 ? sel()[0] : null);
  // The film's chats (0.4.4): each opens the film straight into that chat.
  const [chats] = createResource(
    () => one()?.path,
    async (p) => {
      try {
        const hidden = chat.archived[p] ?? JSON.parse(localStorage.getItem(`rw.chats.archived.${p}`) ?? "[]");
        return (await studio.harnessState(p)).chats.filter((c) => !hidden.includes(c.id));
      } catch {
        return [];
      }
    },
  );
  const openInChat = async (path: string, id: string) => {
    pickChat(path, id);
    await openFromLibrary();
  };
  const d = () => lib.details;
  /**
   * The film's exports: every finished file in its out and exports folders (what Export video, a make
   * and the chat saved there) and its subtitle files, newest first. One list, one word.
   */
  const exportsOf = () => {
    const x = d();
    if (!x) return [];
    return [...x.cuts, ...x.exports]
      .map((m) => {
        const file = m.path.split(/[\\/]/).pop() ?? m.name;
        const video = /\.(mp4|mov|mkv)$/i.test(file);
        // Subtitles keep their plain name; a video shows its real file name, the one to look for in the folder.
        return { m, video, rel: relIn(x.path, m.path), label: video ? file : m.name };
      })
      .sort((a, b) => b.m.modified_ms - a.m.modified_ms);
  };
  const Export = (p: { e: ReturnType<typeof exportsOf>[number]; film: string; cur: boolean }) => (
    <div class="dr" classList={{ cur: p.cur }} data-export={p.e.rel ?? p.e.m.path}>
      <Show when={p.e.video && p.e.rel} fallback={<I n="file" s="xs" />}>
        <button type="button" class="pl" data-export-play title={`Play ${p.e.m.path}`} onClick={() => void playFileOf(p.film, p.e.rel!, p.e.label)}>
          <I n="play" s="xs" />
        </button>
      </Show>
      <span class="ell" title={p.e.m.path}>{p.cur ? <b>{p.e.label}</b> : p.e.label}</span>
      <span class="m">{gb(p.e.m.bytes)}</span>
      <Show when={p.e.rel}>
        <button type="button" class="pl fd" data-export-show title={`Show ${p.e.m.path} in its folder`} onClick={() => void revealFile(p.film, p.e.rel!)}>
          <I n="folder" s="xs" />
        </button>
      </Show>
    </div>
  );
  const sizes = () => {
    const s = d()?.size;
    if (!s || !s.total) return [];
    return [
      ["Renders", s.renders, "--c4"],
      ["audio", s.voice, "--c3"],
      ["recordings", s.recordings, "--c1"],
      ["other", s.other, "--c5"],
    ].filter(([, b]) => (b as number) > 0) as [string, number, string][];
  };
  return (
    <Show
      when={!isCollapsed("details")}
      fallback={
        <button type="button" class="surf dock folded" title="Details: click to open" onClick={() => toggleCollapsed("details")}>
          <I n="cr" s="xs" />
          <span>Details</span>
        </button>
      }
    >
      <div class="surf dock" data-pane="details" style={{ width: `${paneSize("library", "details") ?? DETAILS_W}px` }}>
        <div class="dh" onDblClick={() => toggleCollapsed("details")} title="Double-click to fold">
          <span>Details</span>
          <Show when={sel().length > 1}>
            <span class="sub">{sel().length} films selected</span>
          </Show>
          <span class="grow" />
          <IB n="float" title="Float (next round)" onClick={() => tell("Not built yet: floating panels", "stub")} />
          <IB n="x" title="Close Details (Ctrl+Alt+T)" onClick={() => setDock("details", false)} disabled={ui.locked} />
        </div>
        <Switch fallback={<div class="dp"><div class="dempty">Select a film to see its exports, recordings, chats and size on disk.</div></div>}>
          <Match when={one()}>
            {(f) => (
              <div class="dp">
                <div class="ph">
                  <Show when={lib.posters[f().path]} fallback={<div class="phs" innerHTML={posterOf(f()) != null ? thumb(posterOf(f())!, f().name) : art(f())} />}>
                    {(url) => <img class="phs real" src={url()} alt="" draggable={false} />}
                  </Show>
                  <button type="button" class="pb" title="Open" onClick={() => void openFromLibrary()}>
                    <I n="play" />
                  </button>
                </div>
                <h2>{f().name}</h2>
                <div class="sub">
                  <Show when={projectOf(f())}>
                    <Tag f={f()} />
                    {projectOf(f())!.name}
                  </Show>
                  <Status f={f()} />
                  <span class="faint">
                    {len(f()) ? `${len(f())} · ` : ""}edited {ago(f().edited_ms).toLowerCase()}
                  </span>
                </div>
                <Show when={f().linkedin_posts?.length}>
                  <div class="sec">Posted to LinkedIn</div>
                  <For each={f().linkedin_posts}>
                    {(url) => (
                      <div class="dr">
                        <I n="globe" s="xs" />
                        <a href={url} class="ell" title={url} onClick={(event) => {
                          event.preventDefault();
                          void s4.open(url).catch(() => tell("The LinkedIn post could not be opened."));
                        }}>{url}</a>
                      </div>
                    )}
                  </For>
                </Show>
                <Show when={f().instagram_posts?.length}>
                  <div class="sec">Posted to Instagram</div>
                  <For each={f().instagram_posts}>
                    {(url) => (
                      <div class="dr">
                        <I n="globe" s="xs" />
                        <a href={url} class="ell" title={url} onClick={(event) => {
                          event.preventDefault();
                          void s4.open(url).catch(() => tell("The Instagram post could not be opened."));
                        }}>{url}</a>
                      </div>
                    )}
                  </For>
                </Show>
                <div class="sec" data-exports>
                  Exports<span>{exportsOf().length || ""}</span>
                </div>
                <For each={exportsOf()} fallback={<div class="dr off"><span class="faint">No exports yet</span></div>}>
                  {(e, i) => <Export e={e} film={f().path} cur={i() === 0 && e.video} />}
                </For>
                <div class="sec">
                  Size on disk<span>{gb(d()?.size.total ?? 0)}</span>
                </div>
                <Show when={sizes().length}>
                  <div class="szb">
                    <For each={sizes()}>{([, b, c]) => <i style={{ flex: `${b} 1 0`, background: `var(${c})` }} />}</For>
                  </div>
                  <div class="faint szt">{sizes().map(([n, b]) => `${n} ${gb(b)}`).join(" · ")}</div>
                </Show>
                <div class="sec">
                  Recordings<span>{d()?.recordings.length ?? 0} clips</span>
                </div>
                <For each={d()?.recordings ?? []} fallback={<div class="dr off"><span class="faint">No recordings</span></div>}>
                  {(r) => (
                    <div class="dr">
                      <button type="button" class="pl" title="Play (next round)" onClick={() => tell("Not built yet: clip playback (rw-record)", "stub")}>
                        <I n="play" s="xs" />
                      </button>
                      <I n={/pron/i.test(r.name) ? "mic2" : /sound/i.test(r.name) ? "sound" : "note"} s="xs" />
                      <span class="ell">{r.name.replace(/^[\d-]+ /, "")}</span>
                      <span class="m">{gb(r.bytes)}</span>
                    </div>
                  )}
                </For>
                <div class="sec">
                  Chats<span>{chats()?.length ?? 0}</span>
                </div>
                <For each={chats() ?? []} fallback={<div class="dr off"><span class="faint">No chats yet</span></div>}>
                  {(c) => (
                    <div class="dr" title="Double-click to open the film in this chat" onDblClick={() => void openInChat(f().path, c.id)}>
                      <button type="button" class="pl" title="Open the film in this chat" onClick={() => void openInChat(f().path, c.id)}>
                        <I n="newchat" s="xs" />
                      </button>
                      <span class="aib" data-ai={c.provider}>{aiName(c.provider)}</span>
                      <span class="ell">{c.title || "Chat"}</span>
                      <span class="m">{ago(c.last_ms)}</span>
                    </div>
                  )}
                </For>
                <div class="path" title={f().path}>
                  {f().path.split("\\").slice(-3).join("\\")}
                </div>
                <div class="foot">
                  <button type="button" class="pbn" title="Open this film to work on it" onClick={() => void openFromLibrary()}>
                    <I n="studio" s="s" />
                    Open
                  </button>
                  <button type="button" class="tbn ol" title="Show this film's folder in Explorer (Ctrl+Shift+E)" onClick={() => void revealFilm(f().path)}>
                    <I n="folder" s="s" />
                    Open folder
                  </button>
                  <Show when={shortsOf(f()) > 0}>
                    <button type="button" class="tbn ol" data-review-shorts title={`Watch ${f().short_of ? "this Short with its film and the other Shorts" : "this film and its Shorts"} one after another and approve each one`} onClick={() => startReview(withShorts(f()))}>
                      <I n="play" s="s" />
                      {f().short_of ? "Review with its film" : "Review with its shorts"}
                    </button>
                  </Show>
                  <span class="grow" />
                  <IB n="more" title="More" onClick={(e) => menuAt(e.currentTarget as Element, filmMenu, { up: true, right: true, width: 292 })} />
                </div>
              </div>
            )}
          </Match>
          <Match when={sel().length > 1}>
            <div class="dp">
              <div class="minis">
                <For each={sel().slice(0, 3)}>{(f) => <div class="ph mini" innerHTML={posterOf(f) != null ? thumb(posterOf(f)!, f.name) : art(f)} />}</For>
              </div>
              <h2>
                {sel().length} films
                {new Set(sel().map((f) => f.project)).size === 1 && projectOf(sel()[0]) ? `, all in ${projectOf(sel()[0])!.name}` : ""}
              </h2>
              <div class="sub">
                {mmss(sel().reduce((a, f) => a + (f.seconds ?? 0), 0))} in total · {sel().filter((f) => /cut|review/i.test(statusOf(f))).length} cuts waiting
              </div>
              <div class="sec">Together</div>
              <div class="dr">
                Scenes<span class="m">{sel().reduce((a, f) => a + f.scenes, 0)}</span>
              </div>
              <div class="dr">
                Published<span class="m">{sel().some((f) => statusOf(f) === "Published") ? "some" : "none yet"}</span>
              </div>
              <div class="sec">Drag them onto a project, or right-click</div>
              <div class="foot">
                <button type="button" class="pbn" data-review-selected title="Watch the selected films one after another and approve each one" onClick={() => startReview(sel())}>
                  <I n="play" s="s" />
                  Review {sel().length} films
                </button>
                <button type="button" class="tbn ol" title="Move the picked films into a project" onClick={(e) => menuAt(e.currentTarget, () => filmMenu().find((m) => m.label === "Move to project")!.sub!(), { up: true, width: 218 })}>
                  <I n="folder" s="s" />
                  Move to project
                </button>
              </div>
            </div>
          </Match>
        </Switch>
      </div>
    </Show>
  );
}

/** A path inside the Library as the Library shows it ("Retail\Shelf"); anything else in full. */
const inRoot = (path: string) => {
  const root = lib.data?.root ?? "";
  return root && path.toLowerCase().startsWith(root.toLowerCase() + "\\") ? path.slice(root.length + 1) : path;
};

/** Films Explorer put back from the Recycle Bin that the Library couldn't return to their place yet. */
function RestoreConflicts() {
  return (
    <Show when={lib.data?.restore_conflicts?.length}>
      <div class="libconf" role="status">
        <For each={lib.data!.restore_conflicts}>
          {(c) => (
            <div class="lcf">
              <span class="lci">
                <I n="history" s="s" />
              </span>
              <div class="grow">
                <Show
                  when={c.reason === "not_moved_back"}
                  fallback={
                    <>
                      <b>"{c.name}" is back from the Recycle Bin, but its old place is taken.</b>
                      <span>
                        Another folder is now at {inRoot(c.original)}, so the film is kept at {inRoot(c.restored)} and nothing was replaced. Rename or move the other folder,
                        then refresh the Library to put the film back.
                      </span>
                    </>
                  }
                >
                  <b>"{c.name}" is back from the Recycle Bin, but Reelwright couldn't put it back in its place.</b>
                  <span>
                    It's kept at {inRoot(c.restored)}. Close anything that has the film open, then refresh the Library to try again.
                  </span>
                </Show>
              </div>
              <button type="button" class="tbn" title="Show where the film is kept, in Explorer" onClick={() => revealFilm(c.restored)}>
                Show it
              </button>
              <button type="button" class="tbn" title="Read the Library's folder again" onClick={() => void scan()}>
                Refresh
              </button>
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}

/** A Library dock's bar: the dock takes what the pointer moved, the films beside it give it room. A folded dock has a plain gap. */
function dockSplit(id: "projects" | "details") {
  if (isCollapsed(id)) return null;
  const side: Side = { el: () => document.querySelector(`.body > [data-pane="${id}"]`), set: (w) => setPane("library", id, w), max: 560 };
  return sideSplit(side, id === "details", () => setPane("library", id, null));
}

export default function LibraryView() {
  const [ready, setReady] = createSignal(false);
  // A film put back from the Recycle Bin in Explorer shows when the window comes back.
  onCleanup(refreshOnFocus());
  onMount(async () => {
    if (!lib.data) await scan();
    setReady(true);
  });
  // Another project, or another of All films, Recent, Needs you and Archived: films left behind are let go.
  createEffect(on(() => (lib.scope.kind === "project" ? `project:${lib.scope.id}` : lib.scope.kind), () => keepSelectionInView(), { defer: true }));
  // The Review screen takes the whole window: the player as large as it can be.
  return (
    <Show when={!rv.open} fallback={<ReviewView />}>
    <SideDirector>
      <Show when={isOpen("projects")}>
        <ProjectsDock />
        <Gutter dir="v" split={dockSplit("projects")} name="projects" title="Drag to resize Projects" />
      </Show>
      <div class="col grow">
        <div class="surf rv">
          <Head />
          <RestoreConflicts />
          <Switch>
            <Match when={lib.error}>
              <div class="libempty">
                <b>The Library could not be read</b>
                <span>{lib.error}</span>
                <button type="button" class="tbn" title="Read the Library's folder again" onClick={() => void scan()}>
                  Try again
                </button>
              </div>
            </Match>
            <Match when={ready() && visible().length === 0}>
              <Empty />
            </Match>
            <Match when={ui.libraryView === "grid"}>
              <Grid />
            </Match>
            <Match when={ui.libraryView === "list"}>
              <List />
            </Match>
          </Switch>
        </div>
      </div>
      <Show when={isOpen("details")}>
        <Gutter dir="v" split={dockSplit("details")} name="details" title="Drag to resize Details" />
        <Details />
      </Show>
    </SideDirector>
    </Show>
  );
}

/** What a click on a row of the Projects panel shows, in words (its tooltip). */
function rowTip(s: Scope, name: string): string {
  if (s.kind === "all") return "Show every film";
  if (s.kind === "recent") return "Show the films from the last two weeks";
  if (s.kind === "needs") return "Show the films that wait on you: a review or a question";
  if (s.kind === "archived") return "Show the films you archived";
  return `Show the films in ${name}. Drag films here to move them into it.`;
}
