// The Scopes dock's settings (0.9.0): how many scopes it shows side by side (one, two or three),
// and for each pane which scope, how bright its trace is drawn and whether the vectorscope is
// zoomed in. Remembered between runs with the window's layout; three panes are always kept, so
// going from two to three and back keeps the third pane's choice. (App-wide like the layout: the
// film's chat doesn't set it yet; it joins the app-wide settings when the chat can set those.)
import { createEffect, createRoot } from "solid-js";
import { createStore } from "solid-js/store";

export type ScopeKind = "waveform" | "parade" | "vectorscope" | "histogram";
export const SCOPES: { id: ScopeKind; name: string; alt: string }[] = [
  { id: "waveform", name: "Waveform", alt: "Waveform: brightness across the picture, 0 to 100" },
  { id: "parade", name: "RGB parade", alt: "RGB parade: red, green and blue across the picture, 0 to 100" },
  { id: "vectorscope", name: "Vectorscope", alt: "Vectorscope: hue round the circle, saturation out from the middle" },
  { id: "histogram", name: "Histogram", alt: "Histogram: how much of the picture sits at each level, luma filled, red, green and blue as lines" },
];

export interface Pane {
  kind: ScopeKind;
  /** How bright the trace is drawn: 1 as read, up to 4 times for a thin trace on a dark frame. */
  bright: number;
  /** The vectorscope at twice the scale: the middle half of the circle, where natural footage sits. */
  zoom: boolean;
}
export interface ScopesUi {
  count: 1 | 2 | 3;
  panes: [Pane, Pane, Pane];
}

export const BRIGHT_MIN = 0.5;
export const BRIGHT_MAX = 4;
const KEY = "rw.scopes";
/** 0.8.x kept the one scope it showed here. */
const OLD_KEY = "rw.scope";
const pane = (kind: ScopeKind): Pane => ({ kind, bright: 1, zoom: false });
const isKind = (k: unknown): k is ScopeKind => SCOPES.some((s) => s.id === k);

/** Two scopes, the waveform and the vectorscope; a third pane holds the RGB parade. */
export function defaults(first?: ScopeKind): ScopesUi {
  const order: ScopeKind[] = ["waveform", "vectorscope", "parade"];
  const kinds = first ? [first, ...order.filter((k) => k !== first)] : order;
  return { count: 2, panes: [pane(kinds[0]), pane(kinds[1]), pane(kinds[2])] };
}

function load(): ScopesUi {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null") as Partial<ScopesUi> | null;
    if (saved && typeof saved === "object") {
      const d = defaults();
      const panes = [0, 1, 2].map((i) => {
        const p = (Array.isArray(saved.panes) ? saved.panes[i] : null) as Partial<Pane> | null;
        if (!p || typeof p !== "object") return d.panes[i];
        const bright = Number(p.bright);
        return { kind: isKind(p.kind) ? p.kind : d.panes[i].kind, bright: Number.isFinite(bright) ? Math.min(BRIGHT_MAX, Math.max(BRIGHT_MIN, bright)) : 1, zoom: p.zoom === true };
      }) as ScopesUi["panes"];
      const count = saved.count === 1 || saved.count === 3 ? saved.count : 2;
      return { count, panes };
    }
    // The scope picked in 0.8.x goes first.
    const old = localStorage.getItem(OLD_KEY);
    return defaults(isKind(old) ? old : undefined);
  } catch {
    return defaults();
  }
}

export const [scopesUi, setScopesUi] = createStore<ScopesUi>(load());

createRoot(() => {
  createEffect(() => {
    const snapshot = JSON.stringify(scopesUi);
    try {
      localStorage.setItem(KEY, snapshot);
    } catch {
      // Not remembered this time; the dock still works.
    }
  });
});

/** The panes on show, in order. */
export const shownPanes = () => scopesUi.panes.slice(0, scopesUi.count);
