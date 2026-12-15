// Slice 3's answers in the browser preview (development only, never in the
// app): the Library operations on an in-memory copy of the sample Library,
// search and recents, the storyboard and voice review of the sample film, the
// pronunciation ranking, attachments, and Director turns with a question.
import { emit } from "@tauri-apps/api/event";
import type { AudioReview, Board, DirectorTurn, LibFilm, LibLocation, Library, Ranking } from "../engine";
import { ROOT, sampleScenes, sampleSelectionId } from "./sample";

const now = () => Date.now();
const nameOf = (p: string) => p.split("\\").pop() ?? p;

/** The sample Library, changed by the operations as the real one would be. */
export function libraryOps(lib: Library) {
  const films = lib.films;
  const find = (p: string) => films.find((f) => f.path === p || f.id === p);
  const projectFolder = (project: string | null) => (project ? lib.projects.find((x) => x.path === project || x.id === project) ?? null : null);
  const rehome = (f: LibFilm, project: string | null, name = f.name) => {
    const p = projectFolder(project);
    // Every film is in a project (0.9.2): the preview's own rehome is only ever given one.
    f.project = p?.id ?? null;
    f.name = name;
    f.path = p ? `${p.path}\\${name}` : `${ROOT}\\${name}`;
    f.id = p ? `${p.id}/${name}` : name;
    f.edited_ms = now();
  };
  /** As rw_studio's new_project_named: a project in the folder `id`, shown as `name`, its colour picked from its name. */
  const addProject = (id: string, name = id) => {
    const colors = ["c1", "c2", "c3", "c4", "c5", "c6"];
    const color = colors[[...name].reduce((a, c) => (a * 31 + c.charCodeAt(0)) >>> 0, 0) % colors.length];
    const p = { id, selection_id: sampleSelectionId(`project ${id}`), name, color, archived: false, path: `${ROOT}\\${id}` };
    lib.projects.push(p);
    return p;
  };
  /** As rw_studio's project_showing: the project that shows `name`, in any letter case (Rename keeps a project's folder,
   *  so its id may be another name). */
  const showing = (name: string, but?: { id: string }) => lib.projects.find((x) => x !== but && x.name.trim().toLowerCase() === name.trim().toLowerCase());
  /** As rw_studio's free_folder: the next folder name nothing at the top of the Library has, `name 2`, `name 3`... */
  const freeFolder = (name: string) => {
    for (let n = 2; n <= 100; n++) if (!onTop(`${name} ${n}`)) return `${name} ${n}`;
    throw { kind: "refused", title: "That is not in the Library", detail: `There are too many folders called "${name}" in the Library already.`, fix: "Pick a film from the Library and try again." };
  };
  /** What Rename project and New project… say for a name another project already shows. */
  const nameTaken = (name: string) => ({ kind: "refused", title: "That is not in the Library", detail: `Another project is already called "${name}". Choose another name.`, fix: "Pick a film from the Library and try again." });
  /** A folder at the top of the Library other than `but`: a project, or a film outside every project. */
  const onTop = (id: string, but?: LibFilm) => lib.projects.some((x) => x.id === id) || films.some((x) => x !== but && x.project === null && x.path === `${ROOT}\\${id}`);
  /** As rw_studio::library::ensure_project: the project that shows `name`, made when there is none; a film of that name
   *  at the top of the Library passes it to `name 2`, `name 3`...; the folder of a project renamed to something else
   *  passes the new one, still shown as `name`, to the next free folder. */
  const ensureProject = (name: string) => {
    for (let n = 1; n <= 100; n++) {
      const id = n === 1 ? name : `${name} ${n}`;
      const p = showing(id);
      if (p) return p;
      if (!onTop(id)) return addProject(id);
      if (lib.projects.some((x) => x.id === id)) return addProject(freeFolder(id), id);
    }
    throw { kind: "refused", title: "That is not in the Library", detail: `There are too many folders called "${name}" in the Library already.`, fix: "Pick a film from the Library and try again." };
  };
  /** As rw_studio's library_move_into_own_project: into the project named after the film (one already holding a film of
   *  its name passes to the next free name), made when there is none. Returns the project's id. */
  const ownProject = (f: LibFilm) => {
    for (let n = 1; n <= 100; n++) {
      const id = n === 1 ? f.name : `${f.name} ${n}`;
      const p = showing(id);
      const renamedAway = !p && lib.projects.some((x) => x.id === id);
      const free = p ? !films.some((x) => x !== f && x.path === `${p.path}\\${f.name}`) : renamedAway || !onTop(id, f) || f.path === `${ROOT}\\${id}`;
      if (!free) continue;
      const into = p ?? (renamedAway ? addProject(freeFolder(id), id) : addProject(id));
      rehome(f, into.id);
      return into.id;
    }
    throw { kind: "refused", title: "That is not in the Library", detail: `There are too many folders called "${f.name}" in the Library already.`, fix: "Pick a film from the Library and try again." };
  };
  /** For the checks: films the start's move can't move (in use), and the film each Short was made from. */
  const busyFilms = new Set<string>();
  const shortOf = new Map<string, string>();
  const plain = (n: string) => {
    if (!n.trim() || /[<>:"/\\|?*]/.test(n)) throw { kind: "refused", title: "That is not in the Library", detail: `"${n}" cannot be a folder name.`, fix: "Choose a plain Windows folder name." };
    return n.trim();
  };
  const pending = new Map<string, string[]>();
  /** As rw-studio's selected mutations: the row's identity must still be the folder at its path. */
  const selected = (s: unknown) => {
    const want = s as { selection_id?: string; path?: string } | null;
    const f = want?.path ? films.find((x) => x.path === want.path) : undefined;
    if (!f || f.selection_id !== want?.selection_id) throw { kind: "refused", title: "That is not in the Library", detail: "Refresh the Library and send both the selected film ID and its displayed path.", fix: "Pick a film from the Library and try again." };
    return f;
  };
  const recycled: string[] = [];
  let asks = 0;
  /** As the app's PendingRecycles: each running delete's stop and the app's word that it closed its film, and tokens
   *  Keep it answered before their batch began. */
  const running = new Map<string, { stop: boolean; closed: boolean }>();
  const kept: string[] = [];
  /** For the checks: how long each film takes to reach the Recycle Bin (0: at once). */
  let holdMs = 0;
  /** For the checks: the app isn't asked to close its open film, and the delete waits this long for it (0: asked, 10 s). */
  let unansweredMs = 0;
  /** As rw_studio's recycle_not_closed_words: the open film couldn't be closed in its turn. */
  const notClosed = (done: number, total: number, name: string) => {
    const rest = total - done;
    const them = rest <= 1 ? "it" : "them";
    const close = `"${name}" if it's still open (File > Close film), then delete ${them} again.`;
    const why = `Reelwright didn't close "${name}" in time to move it.`;
    if (done === 0) {
      const stays = total <= 1 ? "It stays in the Library." : `Nothing went to the Recycle Bin: all ${total} films stay in the Library.`;
      return { kind: "stopped", title: "Delete stopped", detail: `${why} ${stays}`, fix: `Close ${close}` };
    }
    const what = rest <= 1 ? "the last one" : "the rest";
    return {
      kind: "stopped",
      title: "Delete stopped",
      detail: `${why} ${stopped(done, total).detail}`,
      fix: `You can put them back from the Recycle Bin until it is emptied. To delete ${what}, close ${close}`,
    };
  };
  /** As rw_studio's recycle_kept_words, in the error library_recycle_confirmed gives for a stopped batch. */
  const stopped = (done: number, total: number) => {
    const rest = total - done;
    const detail =
      done === 0
        ? "Nothing went to the Recycle Bin."
        : rest === 0
          ? `All ${total} films went to the Recycle Bin.`
          : rest === 1
            ? done === 1
              ? "1 of 2 films went to the Recycle Bin. The other one stays in the Library."
              : `${done} of ${total} films went to the Recycle Bin. The last one stays in the Library.`
            : `${done} of ${total} films went to the Recycle Bin. The other ${rest} stay in the Library.`;
    return { kind: "stopped", title: "Delete stopped", detail, fix: done ? "You can put them back from the Recycle Bin until it is emptied." : "" };
  };
  const shorts: unknown[] = [];
  return {
    /** Every Make a Short the host was asked for: the film, the project, the name and the cut. */
    shorts: () => shorts,
    duplicate(args: Record<string, unknown>) {
      const f = find(String(args.path));
      if (!f) return null;
      // A Short cut by hand (0.9.2) is refused as the host refuses it, and is as long as its part of the film.
      const cut = args.short ? (args.cut as { aspect: string; across: number; down: number; from: number; to: number | null } | null) : null;
      if (cut && !["9:16", "4:5", "1:1"].includes(cut.aspect)) throw { kind: "short", title: "The Short could not be made", detail: `A Short is 9:16, 4:5 or 1:1, not "${cut.aspect}".`, fix: "Pick one of the three shapes." };
      if (cut && (cut.to ?? f.seconds ?? cut.from + 60) - cut.from < 0.1) throw { kind: "short", title: "The Short could not be made", detail: "That part of the edit is empty.", fix: "Pick a start before the end, inside the edit." };
      if (args.short) shorts.push({ path: String(args.path), project: (args.project as string | null) ?? null, name: String(args.name), cut });
      const copy: LibFilm = { ...f, selection_id: sampleSelectionId(`${f.id} copy ${now()}`), review: args.short ? "Writing" : f.review, seconds: cut ? (cut.to ?? f.seconds ?? cut.from + 60) - cut.from : args.short ? 60 : f.seconds };
      const name = plain(String(args.name));
      rehome(copy, (args.project as string | null) ?? ensureProject(name).id, name);
      films.unshift(copy);
      return copy.path;
    },
    rename(args: Record<string, unknown>) {
      const f = selected(args.film);
      if (!f) return null;
      rehome(f, f.project, plain(String(args.name)));
      return f.path;
    },
    move(args: Record<string, unknown>) {
      const to = args.project as { selection_id: string; path: string } | null;
      const project = to ? lib.projects.find((x) => x.path === to.path && x.selection_id === to.selection_id) : null;
      if (to && !project) throw { kind: "refused", title: "That is not in the Library", detail: "The chosen project changed. Refresh the Library.", fix: "Pick the project again." };
      const picked = (args.films as unknown[]).map(selected);
      // As the engine: a film in use (a stage holds its folder) does not move, and nothing moves with it.
      const held = picked.find((f) => busyFilms.has(f.name));
      if (held) throw { kind: "refused", title: "That film is in use", detail: "The film is in use. Finish the active stage before changing its folder.", fix: "Wait for it, then try again." };
      return picked.map((f) => {
        // None: each film into a project named after it (a film is never moved out of every project, 0.9.2).
        if (project) rehome(f, project.id);
        else ownProject(f);
        return f.path;
      });
    },
    /** library_new_project: a project showing that name. A name another project shows is refused; the folder of a project
     *  renamed to something else passes the new one to the next free folder; a film with the name at the top is refused. */
    newProject(args: Record<string, unknown>) {
      const name = plain(String(args.name));
      if (showing(name)) throw nameTaken(name);
      const renamedAway = lib.projects.some((x) => x.id === name);
      if (!renamedAway && onTop(name)) throw { kind: "io", title: "Reelwright could not use a folder", detail: `Making the project "${name}": something with that name is already there.`, fix: "Check the folder in Explorer, then try again." };
      const p = addProject(renamedAway ? freeFolder(name) : name, name);
      if (args.color) p.color = String(args.color);
      return structuredClone(p);
    },
    /** As rw_studio's library_ops: the project row by its id and folder identity, else "changed". */
    projectRow(args: Record<string, unknown>) {
      const p = lib.projects.find((x) => x.id === String(args.id) && x.selection_id === String(args.selectionId));
      if (!p) throw { kind: "refused", title: "That is not in the Library", detail: `The project "${String(args.id)}" changed. Refresh the Library.`, fix: "Pick a film from the Library and try again." };
      return p;
    },
    /** library_rename_project: the name shown; the folder (id, path) and the films stay. A name another project shows is refused. */
    renameProject(args: Record<string, unknown>) {
      const p = this.projectRow(args);
      const name = plain(String(args.name));
      if (showing(name, p)) throw nameTaken(name);
      p.name = name;
      return p.name;
    },
    /** library_recycle_project: an empty project only; one with films is refused and says how many. */
    recycleProject(args: Record<string, unknown>) {
      const p = this.projectRow(args);
      const n = films.filter((f) => f.project === p.id).length;
      if (n) throw { kind: "refused", title: "That is not in the Library", detail: `"${p.id}" still holds ${n} film${n === 1 ? "" : "s"}. Move ${n === 1 ? "it" : "them"} to another project or delete ${n === 1 ? "it" : "them"} first; nothing was deleted.`, fix: "Pick a film from the Library and try again." };
      lib.projects.splice(lib.projects.indexOf(p), 1);
      return null;
    },
    /** library_new_film: in `project`, else the project called `newProject`, else one named after the film. */
    newFilm(args: Record<string, unknown>, selection_id: string) {
      const name = plain(String(args.name));
      const project = (args.project as string | null) ? projectFolder(String(args.project)) : ensureProject(String(args.newProject ?? "").trim() || name);
      if (!project) throw { kind: "refused", title: "That is not in the Library", detail: `There is no project called "${String(args.project)}".`, fix: "Pick a film from the Library and try again." };
      if (films.some((x) => x.path === `${project.path}\\${name}`)) throw { kind: "io", title: "Reelwright could not use a folder", detail: `Making the folder for "${name}": something with that name is already there.`, fix: "Check the folder in Explorer, then try again." };
      const f: LibFilm = { id: `${project.id}/${name}`, selection_id, name, project: project.id, path: `${project.path}\\${name}`, status: "writing", seconds: null, scenes: 0, edited_ms: now() };
      films.unshift(f);
      return f;
    },
    /** library_gather, as at the app's start: each film at the top of the Library into a project named after it, a Short
     *  into its film's project; one in use stays where it is, and says why. */
    gather() {
      const top = films.filter((f) => f.project === null && f.path === `${ROOT}\\${f.name}`);
      const order = [...top.filter((f) => !shortOf.has(f.name)), ...top.filter((f) => shortOf.has(f.name))];
      const moved: { selection_id: string; name: string; from: string; to: string; project: string }[] = [];
      const kept: { name: string; path: string; why: string }[] = [];
      for (const f of order) {
        const from = f.path;
        if (busyFilms.has(f.name)) {
          kept.push({ name: f.name, path: from, why: "The film is in use. Finish the active stage before changing its folder." });
          continue;
        }
        const source = films.find((x) => x.name === shortOf.get(f.name) && x.project);
        if (source) rehome(f, source.project);
        const project = source?.project ?? ownProject(f);
        moved.push({ selection_id: f.selection_id, name: f.name, from, to: f.path, project: project! });
      }
      return { moved, kept };
    },
    /** For the checks (?strays=1): films an older version left at the top of the Library. */
    stray(name: string, opts: { shortOf?: string; busy?: boolean; minutesAgo?: number } = {}) {
      films.unshift({ id: name, selection_id: sampleSelectionId(`stray ${name}`), name, project: null, path: `${ROOT}\\${name}`, status: "writing", seconds: null, scenes: 0, edited_ms: now() - (opts.minutesAgo ?? 30) * 60_000 });
      if (opts.shortOf) shortOf.set(name, opts.shortOf);
      if (opts.busy) busyFilms.add(name);
    },
    /** For the checks: a project with no films yet, as one made in Explorer. */
    emptyProject: (id: string) => structuredClone(addProject(id)),
    /** The film in use is free again (the next start moves it). */
    freeFilm: (name: string) => void busyFilms.delete(name),
    archive(args: Record<string, unknown>) {
      return (args.films as unknown[]).map((s) => {
        const f = selected(s);
        if (f) f.archived = !args.restore;
        return f?.path ?? null;
      });
    },
    /** library_prepare_recycle: each selected row's identity must still be the folder at its path. */
    prepareRecycle(args: Record<string, unknown>) {
      const asked = (args.films as { selection_id: string; path: string }[]).map((s) => {
        const f = films.find((x) => x.path === s.path);
        if (!f || f.selection_id !== s.selection_id) throw { kind: "refused", title: "That is not in the Library", detail: "The selected film changed. Refresh the Library.", fix: "Pick a film from the Library and try again." };
        return f;
      });
      const token = `recycle-preview-${++asks}`;
      pending.set(token, asked.map((f) => f.selection_id));
      return { token, films: asked.map((f) => ({ name: f.name, path: f.path })) };
    },
    /** library_recycle_confirmed: exactly the films that confirmation named, by identity, one at a time; a stop
     *  (Keep it during the batch) is checked before each film, as the host does. */
    async recycleConfirmed(args: Record<string, unknown>) {
      const token = String(args.token);
      if (kept.includes(token)) throw stopped(0, 0);
      const ids = pending.get(token);
      pending.delete(token);
      if (!ids) throw { kind: "local", title: "The delete was not confirmed", detail: "This confirmation was already answered, or it is from before Reelwright restarted.", fix: "Select the films and press Delete again." };
      const open = args.open ? String(args.open).replace(/^@/, "") : null;
      const run = { stop: false, closed: false };
      running.set(token, run);
      try {
        let n = 0;
        for (const id of ids) {
          if (run.stop) throw stopped(n, ids.length);
          // The film open in the app goes in its turn: it is asked to close it now, and the film moves once it has (0.8.2).
          if (id === open) {
            const f = films.find((x) => x.selection_id === id);
            if (!unansweredMs) void emit("library-recycle-closing", { token, path: f?.path ?? "" });
            const until = Date.now() + (unansweredMs || 10000);
            // Keep the rest ends the wait too, and the film stays, as the host does.
            while (!run.closed && !run.stop && Date.now() < until) await new Promise((go) => setTimeout(go, 20));
            if (run.stop) throw stopped(n, ids.length);
            if (!run.closed) throw notClosed(n, ids.length, f?.name ?? "");
          }
          if (holdMs) await new Promise((go) => setTimeout(go, holdMs));
          const i = films.findIndex((f) => f.selection_id === id);
          if (i >= 0) {
            films.splice(i, 1);
            n++;
          }
          recycled.push(id);
        }
        return n;
      } finally {
        running.delete(token);
      }
    },
    /** library_recycle_cancel: stops a running delete before its next film (true), or forgets an unanswered one. */
    recycleCancel(args: Record<string, unknown>) {
      const token = String(args.token);
      const run = running.get(token);
      if (run) {
        run.stop = true;
        return true;
      }
      pending.delete(token);
      kept.push(token);
      return false;
    },
    /** library_recycle_closed: the app closed the film it had open, as the running delete asked (true while it runs). */
    recycleClosed(args: Record<string, unknown>) {
      const run = running.get(String(args.token));
      if (run) run.closed = true;
      return !!run;
    },
    recycleHold(ms: number) {
      holdMs = ms;
    },
    recycleUnanswered(ms: number) {
      unansweredMs = ms;
    },
    /** For the checks: the folder at `path` is replaced by another one behind the Library's back. */
    replace(path: string) {
      const f = find(path);
      if (f) f.selection_id = sampleSelectionId(`${path} replaced ${now()}`);
      return !!f;
    },
    pendingCount: () => pending.size,
    recycled: () => [...recycled],
    search(args: Record<string, unknown>) {
      const q = String(args.query ?? "").toLowerCase();
      return films.filter((f) => f.name.toLowerCase().includes(q) || (f.project ?? "").toLowerCase().includes(q)).map((f) => f.path);
    },
    recents() {
      return films.filter((f) => ["Shelf Reset Basics", "Budget Walkthrough", "Front Desk Tour"].includes(f.name)).map((f) => f.path);
    },
  };
}

export const location = (): LibLocation => ({ root: ROOT, default_root: ROOT, chosen: false, onedrive: false });

/* ------------------------------------------------------------ the storyboard */

export function board(path: string): Board | null {
  if (!path.endsWith("Shelf Reset Basics")) {
    return { path, title: null, gate: { state: "none", policy: "stop", approved_once: false, brief_changed: false, script_done: false, provider: null, tokens: null }, seconds: 0, estimated: true, rendered: 0, voiced: 0, scenes: [] };
  }
  const scenes = sampleScenes().map((s) => ({
    id: s.id,
    name: s.name,
    template: s.template || "statement",
    narration: s.narration[0] === "(narration)" ? [`${s.name}.`] : s.narration,
    on_screen: s.on_screen,
    seconds: (s.end ?? 0) - (s.start ?? 0),
    estimated: false,
    start: s.start,
    render: null,
    poster: null,
    voice: null,
  }));
  return {
    path,
    title: "Shelf Reset Basics",
    gate: { state: "approved", policy: "stop", approved_once: true, brief_changed: false, script_done: true, provider: "codex", tokens: 58210 },
    seconds: scenes.reduce((a, s) => a + s.seconds, 0),
    estimated: false,
    rendered: scenes.length,
    voiced: scenes.length,
    scenes,
  };
}

/* ------------------------------------------------------------ voice review */

const LINES: [string, string][] = [
  ["s09", "Take one real day and play it again with a different rule."],
  ["s10", "Three questions decide what the shelf should hold."],
  ["s11", "Then one instruction, in plain words."],
  ["s12", "The first path counts volume: every loaf gets the same weight."],
  ["s13", "The second path counts value."],
  ["s14", "The third balances the two, and it is the one we recommend."],
  ["s15", "Here is the recommendation, and what it costs."],
  ["s16", "One result nobody expected."],
  ["s17", "Some orders carry more than one loaf."],
  ["s18", "What the shelf earns back on the money tied up in it."],
  ["s19", "One yardstick for every branch."],
  ["s20", "The economics, in one picture."],
  ["s21", "The rule for what to buy."],
  ["s22", "Five routes a part can take to the counter."],
];
const WPM = [161, 166, 158, 164, 181, 160, 163, 159, 165, 162, 160, 167, 163, 164];
function peaks(seed: number): number[] {
  let r = seed * 7919;
  return Array.from({ length: 48 }, (_, k) => {
    r = (r * 1103515245 + 12345) & 0x7fffffff;
    const edge = k < 3 || k > 44 ? 0.25 : 1;
    return Math.round((35 + (r % 65)) * edge);
  });
}

export function audio(path: string): AudioReview | null {
  if (!path.endsWith("Shelf Reset Basics")) return null;
  const take = (n: number, seed: number, picked: boolean) => ({
    seed,
    path: `${path}\\voice\\takes\\take-${n}-${seed}.wav`,
    bytes: 380_000,
    modified_ms: 1,
    seconds: 3.2,
    speech_seconds: 2.9,
    picked,
    peaks: peaks(n * 10 + seed),
    level_db: -14 + ((n * 37) % 7) / 10 - 0.3,
  });
  const lines = LINES.map(([scene, text], i) => {
    const n = i + 9;
    const two = n === 10 || n === 14 || n === 18 || n === 12;
    const second = two && n !== 12;
    return {
      id: `${scene}-n001`,
      written_sha256: "",
      scene,
      n,
      text,
      words: text.split(/\s+/).length,
      wpm: WPM[i],
      start: null,
      end: null,
      takes: two ? [take(n, 7, !second), take(n, 107, second)] : [take(n, 7, true)],
    };
  });
  return { path, title: "Shelf Reset Basics", voiced: true, lines, wpm: 163, target_wpm: 156, dictionary: [{ written: "SQL", spoken: "Ess Cue Ell" }], dictionary_path: `${ROOT}\\SQL\\.brand-kit\\pronunciation.json`, dictionary_in_use: null, dictionary_options: [], film: null };
}

export function candidates(word: string, hint: string | null): string[] {
  if (word.toUpperCase() === "GIF") return [...(hint ? [hint] : []), "GIF", "G I F", "Jee Eye Eff", "Jee-eye-eff", "Jiff", "Jif", "Ghif", "Giff"];
  return [...(hint ? [hint] : []), word, word.toUpperCase().split("").join(" "), `${word}-uh`, `${word}ee`, `${word.toLowerCase()}h`, `${word}ah`];
}
export const clipFor = (path: string, word: string) => ({ path: `${path}\\recordings\\1407 Pronunciation ${word}.wav`, bytes: 192 * 1024, modified_ms: 1 });

export function ranking(path: string, word: string, clip: string, list: string[]): Ranking {
  const order = ["Jif", "Ghif", "Jiff", "Jee Eye Eff", "GIF", "G I F", "Jee-eye-eff", "Giff"];
  const ranked = [...list].sort((a, b) => (order.indexOf(a) + 1 || 99) - (order.indexOf(b) + 1 || 99));
  return {
    word,
    reference: clip,
    reference_trimmed: clip,
    candidates: ranked.map((c, i) => ({ candidate: c, score: 9.1 + i * 0.9 + (i === 0 ? 0 : 0.6), clip: `${path}\\.reelwright\\pronounce\\run-1\\words\\${String(i).padStart(2, "0")}.wav`, duration_ratio: [0.97, 1.12, 0.84, 1.6, 0.6, 1.4, 1.5, 0.7][i] ?? 1, segmentation: "aligned" })),
    run_dir: `${path}\\.reelwright\\pronounce\\run-1`,
    seconds: 1.2,
  };
}

/* ------------------------------------------------------------ the Director */

const turns: Record<string, DirectorTurn[]> = {};
const waiting = new Map<string, (answer: string) => void>();
/** A turn waiting on its question ends when Stop reaches it (as the engine's stopped turn). */
const stopping = new Map<string, () => void>();

export function directorHistory(path: string): DirectorTurn[] {
  // ?dstopped=1: the film's history holds a stopped turn whose question was never answered (an older receipt).
  if (new URLSearchParams(window.location.search).get("dstopped") === "1" && !turns[path]) {
    turns[path] = [{
      request_id: "m-stopped-1", provider: "claude", status: "stopped", started_ms: now() - 60000, text: "Which length should the cut aim for?", reply: null, attachments: [],
      options: { model: null, effort: null, behavior: "ask" }, model: "opus", effort: "medium", tokens: null, sign_in_reason: null, error: null,
      questions: [{ id: "m-stopped-1-q1", text: "Which length should the cut aim for?", options: ["About 10 minutes", "About 12 minutes"], allow_text: true, scene_id: null, source: "ask_user", answer: null }],
    }];
  }
  return turns[path] ?? [];
}

/** A Director turn: a plain reply after a moment; a message asking for a choice gets a question first. */
export function directorSend(args: Record<string, unknown>): Promise<DirectorTurn> {
  const path = String(args.path);
  const text = String(args.text);
  const turn: DirectorTurn = {
    request_id: String(args.requestId), provider: String(args.provider), status: "running", started_ms: now(), text, reply: null,
    attachments: ((args.attachments as string[]) ?? []).map((p, i) => ({ id: `a${i}`, name: nameOf(p), path: p, media_type: "text/plain", bytes: 48 * 1024 })),
    options: { model: (args.model as string) ?? null, effort: (args.effort as string) ?? null, behavior: String(args.behavior) }, model: (args.model as string) ?? (args.provider === "claude" ? "opus" : "gpt-6.2-sol"), effort: (args.effort as string) ?? "medium",
    tokens: null, questions: [], sign_in_reason: null, error: null,
  };
  (turns[path] ??= []).push(turn);
  const finish = (reply: string) => Object.assign(turn, { status: "done", reply, tokens: 4120 + text.length * 3 });
  if (/which|choose|options/i.test(text)) {
    return new Promise((resolve) => {
      setTimeout(() => {
        const qid = `${turn.request_id}-q1`;
        turn.status = "awaiting_user";
        turn.questions.push({ id: qid, text: "Which length should the cut aim for?", options: ["About 10 minutes", "About 12 minutes"], allow_text: true, scene_id: null, source: "ask_user", answer: null });
        void emit("director-event", { film: path, event: { event: "NeedsAnswer", status: "awaiting_user", stage: "director", request_id: turn.request_id, question_id: qid, provider: turn.provider, question: "Which length should the cut aim for?", options: ["About 10 minutes", "About 12 minutes"], allow_text: true, source: "ask_user", scene_id: null } });
        stopping.set(turn.request_id, () => resolve(Object.assign(turn, { status: "stopped" })));
        waiting.set(qid, (answer) => {
          stopping.delete(turn.request_id);
          turn.questions[0].answer = answer;
          setTimeout(() => resolve(finish(`Then the cut aims for ${answer.toLowerCase()}. Say which scenes to shorten and I will change them; you can undo each change.`)), 400);
        });
      }, 300);
    });
  }
  const reply = /gif|jif/i.test(text)
    ? "Open Voice review (Ctrl+Shift+3), click GIF in line 12, and record how it should sound. I can change the line's wording or pick another take for it if you want."
    : "In the preview the Director answers with sample words. In the app, the session you chose answers here.";
  return new Promise((resolve) => setTimeout(() => resolve(finish(reply)), 350));
}
export function directorAnswer(args: Record<string, unknown>): DirectorTurn | null {
  const t = (turns[String(args.path)] ?? []).find((x) => x.request_id === args.requestId);
  if (t && !["running", "awaiting_user"].includes(t.status)) throw { kind: "refused", title: "That message is no longer running", detail: "It finished or was stopped.", fix: "Send it again if you still need it." };
  const go = waiting.get(String(args.questionId));
  if (go) {
    waiting.delete(String(args.questionId));
    go(String(args.answer));
  }
  return (turns[String(args.path)] ?? []).find((t) => t.request_id === args.requestId) ?? null;
}
/** The window switched Auto or Manual while a turn runs (director_mode); refused once it has ended, as the host refuses it. */
export function directorMode(args: Record<string, unknown>): DirectorTurn {
  const t = (turns[String(args.path)] ?? []).find((x) => x.request_id === args.requestId);
  if (!t || !["running", "awaiting_user", "stopping"].includes(t.status)) throw { kind: "refused", title: "That message is no longer running", detail: "It finished or was stopped.", fix: "Send it again if you still need it." };
  t.manual = args.mode === "manual";
  return t;
}
export function directorStop(args: Record<string, unknown>): DirectorTurn | null {
  const t = (turns[String(args.path)] ?? []).find((x) => x.request_id === args.requestId);
  if (t) t.status = "stopping";
  // A turn waiting on its question stops there; the question stays on it unanswered (the Studio retires it).
  const end = stopping.get(String(args.requestId));
  if (end) {
    stopping.delete(String(args.requestId));
    waiting.delete(`${String(args.requestId)}-q1`);
    setTimeout(end, 150);
  }
  return t ?? null;
}
export function directorUsage(path: string) {
  const done = (turns[path] ?? []).filter((t) => t.status === "done");
  const extra = path.endsWith("Shelf Reset Basics") ? 58210 : 0;
  return { unit: "provider_reported_tokens", providers: done.length || extra ? [{ provider: "codex", completed_turns: done.length + (extra ? 3 : 0), reported_tokens: done.reduce((a, t) => a + (t.tokens ?? 0), 0) + extra, turns_without_usage: 0 }] : [] };
}
