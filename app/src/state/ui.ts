// The window's own state: theme, workspace, Auto or Manual, which docks are
// open, collapsed or where, and panel sizes. Remembered between runs in the
// webview's local storage; every read and write is guarded, and the defaults
// are the simple layout: dark (charcoal), Auto, player + Director only. A theme picked before stays.
import { createEffect, createRoot } from "solid-js";
import { createStore, produce } from "solid-js/store";
import type { ReviewPolicies } from "../engine";

export type View = "studio" | "library" | "machines" | "socials";
/** What each workspace is called in the title bar's switcher and the View menu. "studio" is the edit view: the open film with its player, chat and docks. */
export const VIEW_NAMES: Record<View, string> = { studio: "Edit", library: "Library", machines: "Machines", socials: "Socials" };
export type Mode = "auto" | "manual";
export type DockId =
  | "director"
  | "notes"
  | "issues"
  | "scenes"
  | "contents"
  | "effects"
  | "mixer"
  | "look"
  | "scopes"
  | "export"
  | "assets"
  | "transcript"
  | "jobs"
  | "recorder"
  | "accounts"
  | "projects"
  | "details"
  | "edit";

export const DOCK_NAMES: Record<DockId, string> = {
  director: "Director",
  notes: "Notes",
  issues: "Issues",
  scenes: "Scenes",
  contents: "Layers",
  effects: "Animation timeline",
  mixer: "Audio mixer",
  look: "Look",
  scopes: "Scopes",
  export: "Export",
  assets: "Assets",
  transcript: "Transcript",
  jobs: "Jobs",
  recorder: "Recorder",
  accounts: "Publish",
  projects: "Projects",
  details: "Details",
  edit: "Edit timeline",
};

/** Docks that sit in the row under the player, in their default order. */
export const ROW_DOCKS: DockId[] = ["scenes", "contents", "effects", "mixer", "look", "scopes", "export", "assets", "transcript", "jobs", "recorder", "accounts"];
/** Docks Manual opens; Auto starts with them closed. */
export const MANUAL_DOCKS: DockId[] = ["scenes", "contents", "effects", "mixer", "look", "scopes", "export", "assets", "notes", "issues"];

interface UiState {
  theme: "light" | "dark";
  view: View;
  mode: Mode;
  /** Open docks, remembered separately for Auto and Manual. */
  open: Record<Mode, DockId[]>;
  collapsed: DockId[];
  rowOrder: DockId[];
  locked: boolean;
  /** The Director dock's width in each workspace. */
  directorWidth: Record<View, number>;
  directorSide: "right" | "left";
  rowHeight: number;
  /** The Edit dock's height: a full-width band under the player (0.7.0). */
  editHeight: number;
  libraryView: "grid" | "list";
  /** The Director dock's tab when Notes or Issues are stacked with it. */
  directorTab: "director" | "notes" | "issues";
  /**
   * Review settings (BRIEF item 4): for the script and each production step,
   * stop for my review, tell me and keep going, or skip. Passed to every
   * `rw film make` (start_with_reviews); rw-core records them in the film's
   * state.json and stops, tells or skips at each step.
   */
  reviewScript: "stop" | "notify" | "skip";
  reviews: ReviewPolicies;
  /**
   * A second opinion on each script from the provider that did not write it
   * (rw_studio::opinion). Off by default; offered only while both Claude and
   * Codex are signed in, because it uses the other subscription's usage.
   */
  secondOpinion: boolean;
  /** The film that was open, reopened at the next start (the Library opens when it is gone). */
  lastFilm: { path: string; name: string } | null;
  /** The first-run Claude Code step was seen (it opens once; Settings > Claude Code has it after). */
  onboarded: boolean;
}

const WINDOW_STORAGE_NAME = "reelwright.window.v1";
const DEFAULTS: UiState = {
  theme: "dark",
  view: "studio",
  mode: "auto",
  open: { auto: ["director", "projects", "details"], manual: ["director", "projects", "details", ...MANUAL_DOCKS] },
  collapsed: [],
  rowOrder: [...ROW_DOCKS],
  locked: false,
  directorWidth: { studio: 440, library: 366, machines: 440, socials: 440 },
  directorSide: "right",
  rowHeight: 246,
  editHeight: 380,
  libraryView: "grid",
  directorTab: "director",
  reviewScript: "stop",
  secondOpinion: false,
  lastFilm: null,
  onboarded: false,
  // The default for a new user: stop at the script and at the cut.
  reviews: { storyboard: "skip", voice: "skip", music: "skip", cut: "stop" },
};

function load(): UiState {
  try {
    const saved = JSON.parse(localStorage.getItem(WINDOW_STORAGE_NAME) ?? "null") as Partial<UiState> | null;
    if (saved && typeof saved === "object") {
      const merged = { ...DEFAULTS, ...saved };
      merged.reviews = { ...DEFAULTS.reviews, ...(typeof saved.reviews === "object" ? saved.reviews : {}) };
      if (typeof merged.directorWidth !== "object") merged.directorWidth = { ...DEFAULTS.directorWidth };
      // A dock added in a later version joins the row after the dock it follows by default (Scopes
      // after Look, 0.9.0), or at the end; and opens wherever Look was open, as the scopes were in it.
      const order = merged.rowOrder.filter((d) => ROW_DOCKS.includes(d));
      for (const d of ROW_DOCKS.filter((x) => !order.includes(x))) {
        const before = ROW_DOCKS[ROW_DOCKS.indexOf(d) - 1];
        const at = before ? order.indexOf(before) : -1;
        order.splice(at < 0 ? order.length : at + 1, 0, d);
      }
      if (!merged.rowOrder.includes("scopes") && typeof merged.open === "object" && merged.open) {
        merged.open = { ...merged.open };
        for (const m of ["auto", "manual"] as Mode[]) {
          const list = Array.isArray(merged.open[m]) ? merged.open[m] : [];
          if (list.includes("look") && !list.includes("scopes")) merged.open[m] = [...list, "scopes"];
        }
      }
      merged.rowOrder = order;
      return merged;
    }
  } catch {
    // No storage, or it held something else: start from the defaults.
  }
  return structuredClone(DEFAULTS);
}

export const [ui, setUi] = createStore<UiState>(load());

createRoot(() => {
  createEffect(() => {
    const snapshot = JSON.stringify(ui);
    try {
      localStorage.setItem(WINDOW_STORAGE_NAME, snapshot);
    } catch {
      // Not remembered this time; the window still works.
    }
  });
  createEffect(() => {
    document.documentElement.classList.toggle("dark", ui.theme === "dark");
    document.documentElement.style.colorScheme = ui.theme;
  });
});

export const isOpen = (d: DockId) => ui.open[ui.mode].includes(d);
export const isCollapsed = (d: DockId) => ui.collapsed.includes(d);

export function setDock(d: DockId, open: boolean) {
  setUi(
    produce((s) => {
      const list = s.open[s.mode];
      const has = list.includes(d);
      if (open && !has) list.push(d);
      if (!open && has) list.splice(list.indexOf(d), 1);
      if (open) s.collapsed = s.collapsed.filter((x) => x !== d);
      if (open && (d === "notes" || d === "issues")) s.directorTab = d;
      if (!open && s.directorTab === d) s.directorTab = "director";
    }),
  );
}
export const toggleDock = (d: DockId) => setDock(d, !isOpen(d));
export function toggleCollapsed(d: DockId) {
  setUi("collapsed", (c) => (c.includes(d) ? c.filter((x) => x !== d) : [...c, d]));
}
export function moveRowDock(d: DockId, before: DockId) {
  if (d === before) return;
  setUi("rowOrder", (order) => {
    const rest = order.filter((x) => x !== d);
    const at = rest.indexOf(before);
    rest.splice(at < 0 ? rest.length : at, 0, d);
    return rest;
  });
}
export function resetDocks() {
  setUi(
    produce((s) => {
      s.open = structuredClone(DEFAULTS.open);
      s.collapsed = [];
      s.rowOrder = [...ROW_DOCKS];
      s.directorWidth = { ...DEFAULTS.directorWidth };
      s.directorSide = "right";
      s.rowHeight = DEFAULTS.rowHeight;
      s.editHeight = DEFAULTS.editHeight;
      s.directorTab = "director";
    }),
  );
}
