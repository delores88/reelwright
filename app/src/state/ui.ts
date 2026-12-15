// The window's own state: theme, workspace, Auto or Manual, which docks are
// open, collapsed or where, and panel sizes. Remembered between runs in the
// webview's local storage; every read and write is guarded, and the defaults
// are the simple layout: dark (charcoal), Auto, player + Director only. A theme picked before stays.
import { createEffect, createRoot, createSignal } from "solid-js";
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
/**
 * Docks Manual opens; Auto starts with them closed. 0.9.0: two under the player (the picture and the
 * sound you set by hand), not seven, so the row doesn't scroll sideways in a 1280 px window; Scenes,
 * Assets, Layers, Effects and Export open from the Panels menu (and Export video is Ctrl+E, Add media
 * Ctrl+I).
 */
export const MANUAL_DOCKS: DockId[] = ["look", "mixer", "notes", "issues"];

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
  /**
   * The window's width when the Director was last dragged in each workspace (0.9.2). None, with the
   * default width saved: the Director was never dragged and follows the window (directorFor). A dragged
   * width is shown as it is on that window and on wider ones; on a narrower one it keeps its share of
   * the window, and the saved width stays for when the window is wide again.
   */
  directorAt: Partial<Record<View, number>>;
  directorSide: "right" | "left";
  /** Before 0.9.0, the row's height, saved whether dragged or not; now ui.panes.studio.row (this stays at its default). */
  rowHeight: number;
  /** Before 0.9.0, the Edit band's height (0.7.0), saved whether dragged or not; now ui.panes.studio.edit (this stays at its default). */
  editHeight: number;
  /**
   * Panel sizes set by dragging the bars between panels (0.9.0), kept per workspace: in the Library the
   * Projects and Details widths ("projects", "details"); in the Edit view the Edit band's and the dock
   * row's heights ("edit", "row"), the window's height they were last dragged on ("draggedAt", 0.9.1:
   * Studio.tsx pictureFloor) and each row dock's width (by its DockId). A panel with no size here has
   * its default, which for the Edit band and the row follows the window (Studio.tsx); double-clicking a
   * bar removes its panel's size.
   */
  panes: Partial<Record<View, Record<string, number>>>;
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
  /**
   * The user opened the row of docks from its folded strip, dragged its bar or opened a dock into it (0.9.0).
   * Until then, when the Edit band and the row at their least heights would leave the picture under 40% of
   * the window, the row starts folded to its docks' headers; after, it is never folded for them again.
   */
  rowOpened: boolean;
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
  directorAt: {},
  directorSide: "right",
  rowHeight: 246,
  editHeight: 380,
  panes: {},
  libraryView: "grid",
  directorTab: "director",
  reviewScript: "stop",
  secondOpinion: false,
  lastFilm: null,
  onboarded: false,
  rowOpened: false,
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
      if (!saved.directorAt || typeof saved.directorAt !== "object") merged.directorAt = {};
      if (!saved.panes || typeof saved.panes !== "object") merged.panes = {};
      // Before 0.9.0 the Edit band's and the row's heights were saved whether dragged or not. One that isn't
      // the old default was dragged, and is kept; the rest follow the window from now on.
      const studio = (merged.panes.studio ??= {});
      if (typeof saved.editHeight === "number" && saved.editHeight !== DEFAULTS.editHeight && studio.edit == null) studio.edit = saved.editHeight;
      if (typeof saved.rowHeight === "number" && saved.rowHeight !== DEFAULTS.rowHeight && studio.row == null) studio.row = saved.rowHeight;
      merged.editHeight = DEFAULTS.editHeight;
      merged.rowHeight = DEFAULTS.rowHeight;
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

/** The Director's default widths, which a double-click on its bar puts back (Studio.tsx). */
export const SIZE_DEFAULTS = { directorWidth: DEFAULTS.directorWidth };

/** The window's width, followed as it changes: the Director's width depends on it (directorFor). */
const [winWidth, setWinWidth] = createSignal(typeof window === "undefined" ? 1920 : window.innerWidth);
if (typeof window !== "undefined") window.addEventListener("resize", () => setWinWidth(window.innerWidth));
export { winWidth };
/** The Director's least and greatest widths. */
export const DIRECTOR = { min: 320, max: 760 };
/** The Director's share of the window's width until it is dragged, and the most a width saved before 0.9.2 takes of a window. */
const DIRECTOR_SHARE = 0.26;
const DIRECTOR_LEGACY_SHARE = 0.4;
/**
 * The Director's width in a window `win` px wide (0.9.2; a newcomer on 1280x800: the chat took half the
 * window and the player was a thumbnail). Never dragged (`saved` is the workspace's default, `def`, and
 * there is no `at`): about a quarter of the window, from 320 px up to the default, so the player and the
 * timeline get the room on a small window. Dragged on a window `at` px wide: the saved width on that
 * window and on wider ones; on a narrower one the same share of the window, never under what it would
 * have by default. A width saved before 0.9.2 has no window of its own: it is kept wherever it is at
 * most 40% of the window. The saved width itself is never changed here.
 */
export function directorFor(win: number, saved: number, def: number, at?: number) {
  const auto = Math.round(Math.max(DIRECTOR.min, Math.min(def, win * DIRECTOR_SHARE)));
  if (at == null && saved === def) return auto;
  const w = Math.max(DIRECTOR.min, Math.min(DIRECTOR.max, saved));
  if (at != null && win >= at - 0.5) return w;
  const share = at != null ? (w * win) / at : win * DIRECTOR_LEGACY_SHARE;
  return Math.max(Math.min(w, auto), Math.min(w, Math.round(share)));
}
/** Keeps the Director's width as dragged on this window; null puts its default back (it follows the window again). */
export function setDirector(view: View, px: number | null) {
  setUi(
    produce((s) => {
      s.directorWidth[view] = px ?? DEFAULTS.directorWidth[view];
      if (px == null) delete s.directorAt[view];
      else s.directorAt[view] = window.innerWidth;
    }),
  );
}
/** A panel's size set by dragging its bar in this workspace, or undefined for its default. */
export const paneSize = (view: View, id: string): number | undefined => ui.panes[view]?.[id];
/** Keeps a panel's size for this workspace; null forgets it, so the panel has its default again. */
export function setPane(view: View, id: string, px: number | null) {
  setUi(
    produce((s) => {
      const sizes = (s.panes[view] ??= {});
      if (px == null) delete sizes[id];
      else sizes[id] = px;
    }),
  );
}

export const isOpen = (d: DockId) => ui.open[ui.mode].includes(d);
export const isCollapsed = (d: DockId) => ui.collapsed.includes(d);

/** The row of docks folded to their names (tokens.css --dock-head): where first run starts it when it doesn't fit, and the least a drag takes it to (Studio.tsx). */
export const ROW_FOLDED = 40;

/**
 * The panel under the player shown in the whole player column (0.9.1, Ben: "I can't size windows to see
 * the full content in them"): the Edit timeline or a dock of the row, from the Maximize button in its
 * header. The picture, the player bar and the other panels step aside until Restore or Esc (Studio.tsx).
 * Not kept between runs: the app always opens with its panels in their places.
 */
export const [maxDock, setMaxDock] = createSignal<DockId | null>(null);
/** Docks that can be maximized: the Edit timeline and the row's. */
export const canMax = (d: DockId) => d === "edit" || ROW_DOCKS.includes(d);

let rowOpener: (() => void) | null = null;
/** The Edit view's way to open its row of docks when it is folded to their names (Studio.tsx). */
export function setRowOpener(open: (() => void) | null) {
  rowOpener = open;
}

/**
 * Opens or closes a dock. A dock opened into the row (from the Docks menu, Tools > Record, the chat) is
 * there to be seen: a row folded to its docks' names opens with it, as a click on a dock's name opens it
 * (0.9.0). Away from the Edit view, first run's folding is over and a row dragged to its names opens.
 */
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
  if (!open || !ROW_DOCKS.includes(d)) return;
  // A dock opened while another is maximized is there to be seen: the layout comes back with it.
  if (maxDock() && maxDock() !== d) setMaxDock(null);
  if (rowOpener) rowOpener();
  else
    setUi(
      produce((s) => {
        s.rowOpened = true;
        const row = s.panes.studio?.row;
        if (row != null && row <= ROW_FOLDED + 0.5) delete s.panes.studio!.row;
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
      s.directorAt = {};
      s.directorSide = "right";
      s.rowHeight = DEFAULTS.rowHeight;
      s.editHeight = DEFAULTS.editHeight;
      s.panes = {};
      s.directorTab = "director";
    }),
  );
}
