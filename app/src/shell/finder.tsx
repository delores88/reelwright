// Finding anything by name (0.9.0: everything one search away, not a menu hunt). One
// search box over one list, in three uses:
//   - the command palette (Ctrl+K, the title bar's search button): every command in the menus with
//     its shortcut and the menu it is in, every panel, every setting (the window's, the chat's, and
//     each clip value docs/SETTINGS.md names, opening the panel it is in), and the films;
//   - the keyboard shortcuts (Help > Keyboard shortcuts, Ctrl+/): the commands that have one, by menu;
//   - the film switcher (Ctrl+O, the title bar's film name): Back, the films used last with what
//     each is busy with, every film and project; choosing a project opens its film used last.
// Ctrl+Tab moves between the films used last (hold Ctrl, Tab again for the next, let go to open).
// Up, Down and Enter, or a click; Escape closes.
import { createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import settingsMd from "../../../docs/SETTINGS.md?raw";
import type { LibFilm } from "../engine";
import { busyIn } from "../state/busy";
import { film } from "../state/film";
import { lib, placeOf, projectOf, scan } from "../state/library";
import { setDock, type DockId } from "../state/ui";
import { I, IB } from "../ui/icons";
import { openLibFilm, tell } from "./actions";
import { COMMANDS, MENUS, type Command } from "./commands";
import { back, ctrlHeld, goBack, placeName, recentFilms } from "./nav";
import { showProject } from "../studio/Navigator";
import { closeOverlay, openOverlay, overlay } from "./overlay";
import "../styles/finder.css";

export type FinderMode = "palette" | "keys" | "films";

interface Row {
  key: string;
  /** What it is, said at its right: a panel, a setting, a film. */
  tag?: string;
  label: string;
  detail?: string;
  /** The menu it is in, so the next time it can be found there too. */
  where?: string;
  accel?: string;
  icon?: string;
  swatch?: string;
  busy?: string | null;
  disabled?: string | null;
  checked?: boolean;
  /** The commands.ts ids this row runs (rows with one name share it). */
  cmds?: string[];
  group: string;
  /** Extra words it is found by. */
  words?: string;
  run: () => void;
}

/* ------------------------------------------------------------ what can be found */

const clean = (s: string) => s.replace(/(…|\.\.\.)$/, "");
const menuOf = (id: string) => MENUS.find((m) => m.items.includes(id))?.name;
/** Where a command is in the menu bar, in words ("View menu"); none for the player's and timeline's own keys. */
const whereOf = (id: string) => {
  const m = menuOf(id);
  return m ? `${m} menu` : undefined;
};
/** Commands that change a setting of the window, said as settings. */
const SETTING_CMDS = new Set(["view.light", "view.dark", "view.theme", "mode.toggle", "docks.lock", "docks.side", "view.navigator", "film.reviews", "tools.settings", "library.location", "help.claude", "help.updates"]);
const WORDS: Record<string, string> = {
  "view.studio": "edit view main back home film timeline",
  "view.library": "films projects open",
  "view.library2": "films projects open",
  "mode.toggle": "auto automatic manual mode",
  "film.draft": "render make export",
  "film.publish": "upload youtube linkedin instagram share",
  "tools.settings": "preferences options",
  "view.theme": "dark light theme colors",
  "view.navigator": "sidebar films list",
  "edit.ask": "chat director ai codex claude",
  "tools.recorder": "microphone voice",
  "film.reveal": "folder explorer files",
  "help.keys": "keyboard shortcuts keys",
  "dock.director": "chat ai claude codex",
  "dock.accounts": "publish upload socials",
  "dock.contents": "layers",
  "dock.effects": "animation keyframes",
  "dock.mixer": "audio sound volume",
  "dock.look": "color grade scopes lut",
  "dock.export": "export format settings",
  "dock.assets": "media footage files import add",
  "dock.edit": "timeline cut",
};
/** Why a command is off here, in a few words. */
function offWhy(id: string, c: Command): string | null {
  if (!c.enabled || c.enabled()) return null;
  if (id.startsWith("library.") || id === "film.open") return "In the Library, with a film selected";
  if (!film.path) return "Open a film first";
  return "Not available right now";
}

function commandRows(onlyKeys: boolean): Row[] {
  const byName = new Map<string, Row>();
  for (const [id, c] of Object.entries(COMMANDS)) {
    if (id === "edit.palette" && !onlyKeys) continue;
    if (onlyKeys && !c.accel) continue;
    const label = clean(c.label);
    const panel0 = id.startsWith("dock.");
    // Rows with one name are one row (Library is Ctrl+L and Ctrl+2); a panel stays apart from a command named like it.
    const name = `${label.toLowerCase()}${panel0 ? "|panel" : ""}`;
    const menu = menuOf(id);
    const where = whereOf(id);
    const panel = id.startsWith("dock.");
    const had = byName.get(name);
    if (had) {
      // One name, one row: Library is Ctrl+L and Ctrl+2.
      had.cmds!.push(id);
      if (c.accel && !had.accel?.split(", ").includes(c.accel)) had.accel = had.accel ? `${had.accel}, ${c.accel}` : c.accel;
      had.where ??= where;
      continue;
    }
    byName.set(name, {
      key: `cmd:${id}`,
      label,
      tag: panel ? "Panel" : SETTING_CMDS.has(id) ? "Setting" : undefined,
      where,
      accel: c.accel,
      icon: c.icon,
      checked: c.checked?.(),
      disabled: offWhy(id, c),
      cmds: [id],
      group: onlyKeys ? (menu ?? "Player and timeline") : panel ? "Panels" : "Commands",
      words: WORDS[id],
      run: () => c.run(),
    });
  }
  const rows = [...byName.values()];
  if (!onlyKeys) return rows;
  // The shortcuts by menu, in the menu bar's order, then the player's and timeline's own keys.
  const order = [...MENUS.map((m) => m.name), "Player and timeline"];
  return rows.map((r, i) => ({ r, i })).sort((a, b) => order.indexOf(a.r.group) - order.indexOf(b.r.group) || a.i - b.i).map((x) => x.r);
}

/** The Edit timeline's own keys (studio/Edit.tsx), when it has the focus. */
const EDIT_KEYS: [string, string][] = [
  ["Play or pause", "Space"],
  ["Play backward, stop, play forward", "J, K, L"],
  ["Back or forward one frame", "Left, Right"],
  ["Back or forward one second", "Shift+Left, Shift+Right"],
  ["Previous or next cut", "Up, Down"],
  ["Split the clip at the playhead", "S"],
  ["Delete the selected clips", "Delete"],
  ["Delete and close the gap", "Shift+Delete"],
  ["Add a marker", "M"],
  ["Dissolve at the cut", "Ctrl+D"],
  ["Select every clip", "Ctrl+A"],
  ["Undo", "Ctrl+Z"],
  ["Redo", "Ctrl+Y"],
  ["Select tool", "V"],
  ["Ripple trim tool", "B"],
  ["Roll tool", "R"],
  ["Slip tool", "Y"],
  ["Blade tool", "C"],
  ["Title tool", "T"],
  ["Zoom in, zoom out", "+, -"],
  ["Fit the edit in the window", "\\"],
];
const editKeyRows = (): Row[] =>
  EDIT_KEYS.map(([label, accel]) => ({ key: `ek:${label}`, label, accel, where: "Edit timeline, when it has the focus", group: "Edit timeline", run: () => setDock("edit", true) }));

/** Which panel each control in docs/SETTINGS.md is in ("Look: Exposure" is in the Look panel). */
const PANEL_OF: Record<string, { dock: DockId; name: string }> = {
  Look: { dock: "look", name: "Look panel" },
  Fix: { dock: "look", name: "Look panel, Fix" },
  Finish: { dock: "look", name: "Look panel" },
  Mixer: { dock: "mixer", name: "Audio mixer" },
  Edit: { dock: "edit", name: "Edit timeline, the selected clip" },
};
/** Every control docs/SETTINGS.md names, once: its name and the panel it is in. */
const CONTROLS: { name: string; dock: DockId; where: string; path: string }[] = (() => {
  const out = new Map<string, { name: string; dock: DockId; where: string; path: string }>();
  for (const line of settingsMd.split(/\r?\n/)) {
    if (!line.startsWith("| `")) continue;
    const cells = line.split("|").map((c) => c.trim());
    const path = cells[1]?.replace(/`/g, "") ?? "";
    for (const part of (cells[cells.length - 2] ?? "").split(";")) {
      const m = /^(Look|Fix|Finish|Mixer|Edit): ([^(]+?)(?: \(|$)/.exec(part.trim());
      if (!m) continue;
      const p = PANEL_OF[m[1]];
      const name = m[2].trim();
      if (name.length > 40 || /dragging/.test(name)) continue;
      const key = `${name.toLowerCase()}|${p.dock}`;
      if (!out.has(key)) out.set(key, { name, dock: p.dock, where: p.name, path });
    }
  }
  return [...out.values()];
})();

/** Open a panel and bring a control in it into view, marked for a moment. */
function showIn(dock: DockId, name?: string) {
  setDock(dock, true);
  if (!name) return;
  setTimeout(() => {
    const root = document.querySelector(`[data-dock="${dock}"]`);
    if (!root) return;
    const want = name.toLowerCase();
    const hit = [...root.querySelectorAll<HTMLElement>("label, span, summary, button, h4, b")].find((el) => el.textContent?.trim().toLowerCase() === want);
    const target = (hit?.closest<HTMLElement>("label, .frow, .fr, details, button") ?? hit) as HTMLElement | null;
    // A clip's own values show once a clip is chosen.
    if (!target) return tell(dock === "look" || dock === "mixer" || dock === "edit" ? `${name}: select a clip on the Edit timeline, and it shows in the ${dock === "mixer" ? "Audio mixer" : dock === "look" ? "Look panel" : "Edit timeline's inspector"}.` : `${name} is in that panel.`);
    const details = target.closest("details");
    if (details && !details.open) details.open = true;
    target.scrollIntoView({ block: "nearest" });
    target.classList.add("fnd-hit");
    setTimeout(() => target.classList.remove("fnd-hit"), 1600);
  }, 120);
}
/** Click one of the composer's pickers (the Director panel opens first). */
function picker(which: "model" | "effort" | "behavior") {
  setDock("director", true);
  setTimeout(() => document.querySelector<HTMLElement>(`.comp [data-picker="${which}"]`)?.click(), 80);
}

function settingRows(): Row[] {
  const own: Row[] = [
    { key: "set:model", label: "Which AI answers in the chat", words: "model claude codex provider auto", where: "the chat's box", run: () => picker("model") },
    { key: "set:effort", label: "How hard the AI thinks", words: "effort reasoning high medium low", where: "the chat's box", run: () => picker("effort") },
    { key: "set:behavior", label: "Ask first or go ahead", words: "bypass permissions behavior ask always", where: "the chat's box", run: () => picker("behavior") },
    { key: "set:location", label: "Library location", words: "folder where films are kept", where: "Settings", run: () => COMMANDS["library.location"].run() },
    { key: "set:updates", label: "Updates", words: "update version automatic install", where: "Settings", run: () => COMMANDS["tools.settings"].run() },
    { key: "set:stops", label: "When a film stops for your review", words: "review settings script storyboard voice music cut stop tell skip second opinion", where: "Film menu, Review settings", run: () => COMMANDS["film.reviews"].run() },
  ].map((r) => ({ ...r, tag: "Setting", icon: "settings", group: "Settings" }));
  const clip: Row[] = CONTROLS.map((c) => ({
    key: `ctl:${c.dock}:${c.name}`,
    label: c.name,
    tag: "Setting",
    where: c.where,
    icon: "settings",
    group: "Settings",
    words: c.path.replace(/[._]/g, " "),
    run: () => showIn(c.dock, c.name),
  }));
  return [...own, ...clip];
}

/** The film's project; every film is in one (0.9.2). One the start couldn't move yet, or one kept elsewhere on the
 *  computer, is named by the folder it is in. */
const projectName = (f: LibFilm) => `${placeOf(f)}${projectOf(f)?.archived ? " (archived)" : ""}`;
const projectSwatch = (f: LibFilm) => {
  const p = f.project ? lib.data?.projects.find((x) => x.id === f.project) : null;
  return p?.color ? `--${p.color}` : "--faint";
};
function filmRow(f: LibFilm, group: string): Row {
  return {
    key: `film:${f.path}`,
    label: f.name,
    tag: "Film",
    where: projectName(f),
    swatch: projectSwatch(f),
    busy: busyIn(f.path),
    checked: f.path === film.path,
    group,
    run: () => void openLibFilm(f),
  };
}
function filmRows(all: boolean): Row[] {
  const films = (lib.data?.films ?? []).filter((f) => !f.archived);
  const recent = recentFilms().map((r) => films.find((f) => f.path === r.path)).filter((f): f is LibFilm => !!f);
  const rows: Row[] = [];
  const b = back();
  if (b) rows.push({ key: "go:back", label: `Back to ${placeName(b)}`, accel: COMMANDS["nav.back"]?.accel, icon: "cl", group: "Go", run: goBack });
  rows.push(...recent.slice(0, 8).map((f) => filmRow(f, "Recent films")));
  if (all) {
    const seen = new Set(recent.slice(0, 8).map((f) => f.path));
    const byName = (a: LibFilm, c: LibFilm) => a.name.localeCompare(c.name, undefined, { numeric: true, sensitivity: "base" });
    rows.push(...films.filter((f) => !seen.has(f.path)).sort(byName).map((f) => filmRow(f, "All films")));
    for (const p of (lib.data?.projects ?? []).filter((x) => !x.archived)) {
      const n = films.filter((f) => f.project === p.id).length;
      rows.push({ key: `project:${p.id}`, label: p.name, tag: "Project", detail: n ? `${n} film${n === 1 ? "" : "s"}: shows them` : "No films yet", swatch: p.color ? `--${p.color}` : "--faint", group: "Projects", run: () => showProject(p.id) });
    }
    rows.push({ key: "go:library", label: "Open the Library", detail: "Every film and project, to open, rename, move or delete", icon: "library", accel: COMMANDS["view.library2"].accel, group: "Library", run: () => COMMANDS["view.library2"].run() });
  }
  return rows;
}

/* ------------------------------------------------------------ matching */

/** Every word typed is in the row's name, its menu or its extra words; rows whose name starts with it come first. */
function match(rows: Row[], q: string): Row[] {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return rows;
  const scored: { r: Row; s: number }[] = [];
  for (const r of rows) {
    const name = r.label.toLowerCase();
    const hay = `${name} ${(r.where ?? "").toLowerCase()} ${(r.detail ?? "").toLowerCase()} ${(r.tag ?? "").toLowerCase()} ${(r.words ?? "").toLowerCase()} ${(r.accel ?? "").toLowerCase()}`;
    if (!words.every((w) => hay.includes(w))) continue;
    const first = words[0];
    const s = (name === q.toLowerCase() ? 0 : name.startsWith(first) ? 1 : new RegExp(`\\b${first.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`).test(name) ? 2 : name.includes(first) ? 3 : 4) * 2 + (r.disabled ? 1 : 0);
    scored.push({ r, s });
  }
  return scored.sort((a, b) => a.s - b.s).map((x) => x.r);
}

/* ------------------------------------------------------------ the box */

const TITLES: Record<FinderMode, { place: string; empty: string }> = {
  palette: { place: "Find a command, panel, setting or film", empty: "Nothing by that name. Try another word, or Help > Getting started." },
  keys: { place: "Find a keyboard shortcut", empty: "No shortcut by that name." },
  films: { place: "Find a film or project", empty: "No film or project by that name. The Library has them all." },
};

function Finder(props: { mode: FinderMode }) {
  const [q, setQ] = createSignal("");
  const [at, setAt] = createSignal(0);
  let input: HTMLInputElement | undefined;
  let list: HTMLDivElement | undefined;
  if (!lib.data) void scan();
  const all = createMemo(() => {
    if (props.mode === "keys") return [...commandRows(true), ...editKeyRows()];
    if (props.mode === "films") return filmRows(true);
    const films = filmRows(true).filter((r) => r.key !== "go:library");
    // The films used last (and Back) first: going back to a film is the commonest move.
    return [...films.filter((r) => r.group === "Go" || r.group === "Recent films"), ...commandRows(false), ...settingRows(), ...films.filter((r) => r.group !== "Go" && r.group !== "Recent films")];
  });
  const rows = createMemo(() => {
    const text = q().trim();
    // With nothing typed the palette starts with the films used last and the commands.
    const base = props.mode === "palette" && !text ? all().filter((r) => r.group !== "All films" && r.group !== "Projects" && r.group !== "Settings") : all();
    return match(base, text);
  });
  const go = (r: Row | undefined) => {
    if (!r || r.disabled) return;
    closeOverlay();
    r.run();
  };
  const move = (d: number) => {
    const n = rows().length;
    if (!n) return;
    let i = at();
    for (let k = 0; k < n; k++) {
      i = (i + d + n) % n;
      if (!rows()[i].disabled) break;
    }
    setAt(i);
    list?.querySelector(`[data-i="${i}"]`)?.scrollIntoView({ block: "nearest" });
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "ArrowDown") move(1);
    else if (e.key === "ArrowUp") move(-1);
    else if (e.key === "Enter") go(rows()[at()]);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  onMount(() => queueMicrotask(() => input?.focus()));
  return (
    <div class="fnd" data-finder={props.mode} onKeyDown={onKey}>
      <div class="fnd-q">
        <I n="search" s="s" />
        <input
          ref={input}
          value={q()}
          placeholder={TITLES[props.mode].place}
          aria-label={TITLES[props.mode].place}
          spellcheck={false}
          onInput={(e) => {
            setQ(e.currentTarget.value);
            setAt(rows().findIndex((r) => !r.disabled) || 0);
          }}
        />
        <IB n="x" title="Close (Esc)" onClick={closeOverlay} />
      </div>
      <div class="fnd-list" ref={list} role="listbox" aria-label={TITLES[props.mode].place}>
        <For each={rows()} fallback={<div class="fnd-none">{TITLES[props.mode].empty}</div>}>
          {(r, i) => (
            <>
              <Show when={!q().trim() && (i() === 0 || rows()[i() - 1].group !== r.group)}>
                <div class="fnd-h">{r.group}</div>
              </Show>
              <div
                class="fnd-r"
                role="option"
                data-i={i()}
                data-row={r.key}
                data-cmds={r.cmds?.join(" ")}
                aria-selected={at() === i()}
                aria-disabled={!!r.disabled}
                classList={{ on: at() === i(), dis: !!r.disabled }}
                onMouseMove={() => at() !== i() && setAt(i())}
                onClick={() => go(r)}
              >
                <span class="fnd-i">
                  <Show when={r.swatch} fallback={r.icon ? <I n={r.icon} s="s" /> : null}>
                    <i class="ptag" style={{ background: `var(${r.swatch})` }} />
                  </Show>
                </span>
                <span class="fnd-l">
                  <span class="fnd-n">
                    {r.label}
                    <Show when={r.checked}>
                      <I n="check" s="xs" />
                    </Show>
                  </span>
                  {/* Under a menu's heading the shortcuts don't say the menu again. */}
                  <Show when={r.busy || r.disabled || r.detail || (r.where && (props.mode !== "keys" || q().trim()))}>
                    <small classList={{ busy: !!r.busy }}>
                      <Show when={r.busy}>
                        <i class="fnd-run" />
                      </Show>
                      {r.busy ?? r.disabled ?? r.detail ?? r.where}
                    </small>
                  </Show>
                </span>
                <Show when={r.tag && r.tag !== "Film"}>
                  <span class="fnd-tag">{r.tag}</span>
                </Show>
                <Show when={r.accel}>
                  <span class="kbd">{r.accel}</span>
                </Show>
              </div>
            </>
          )}
        </For>
      </div>
    </div>
  );
}

/** Open the box in the middle of the window, under the title bar. */
export function openFinder(mode: FinderMode) {
  const width = Math.min(640, window.innerWidth - 40);
  openOverlay({ x: (window.innerWidth - width) / 2, y: 52, width, class: "fnd-pop", owner: "finder", render: () => <Finder mode={mode} /> });
}
export const openPalette = () => openFinder("palette");
export const openSwitcher = () => openFinder("films");

/* ------------------------------------------------------------ Ctrl+Tab */

const [cycling, setCycling] = createSignal<number | null>(null);
/** Ctrl+Tab: the films used last, the one before this one marked; Tab again moves on, letting go of Ctrl opens it. */
export function cycleFilms(step: 1 | -1) {
  const list = cycleList();
  if (list.length < 2) {
    openFinder("films");
    return;
  }
  const now = cycling();
  const next = now === null ? (step === 1 ? 1 : list.length - 1) : (now + step + list.length) % list.length;
  setCycling(next);
  if (overlay()?.owner !== "cycle") {
    const width = 360;
    openOverlay({ x: (window.innerWidth - width) / 2, y: 120, width, class: "fnd-pop", owner: "cycle", render: () => <Cycle />, onClose: () => setCycling(null) });
  }
}
const cycleList = () => {
  const films = lib.data?.films ?? [];
  return recentFilms()
    .map((r) => films.find((f) => f.path === r.path && !f.archived))
    .filter((f): f is LibFilm => !!f)
    .slice(0, 9);
};
function Cycle() {
  const pick = () => {
    const f = cycleList()[cycling() ?? -1];
    closeOverlay();
    if (f && f.path !== film.path) void openLibFilm(f);
  };
  const onUp = (e: KeyboardEvent) => e.key === "Control" && pick();
  onMount(() => {
    window.addEventListener("keyup", onUp, true);
    // Ctrl was let go before the list showed: open the film it stopped on now.
    if (!ctrlHeld()) queueMicrotask(pick);
  });
  onCleanup(() => window.removeEventListener("keyup", onUp, true));
  return (
    <div class="fnd fnd-cycle" data-finder="cycle">
      <div class="fnd-h">Films used last · let go of Ctrl to open</div>
      <For each={cycleList()}>
        {(f, i) => (
          <div class="fnd-r" role="option" data-row={`film:${f.path}`} aria-selected={cycling() === i()} classList={{ on: cycling() === i() }} onClick={() => (closeOverlay(), void openLibFilm(f))}>
            <span class="fnd-i">
              <i class="ptag" style={{ background: `var(${projectSwatch(f)})` }} />
            </span>
            <span class="fnd-l">
              <span class="fnd-n">{f.name}</span>
              <small classList={{ busy: !!busyIn(f.path) }}>{busyIn(f.path) ?? (f.path === film.path ? "On screen now" : projectName(f))}</small>
            </span>
          </div>
        )}
      </For>
    </div>
  );
}
