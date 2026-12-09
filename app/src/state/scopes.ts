// The Scopes dock's settings (0.9.0): how many scopes it shows side by side (one, two or three),
// and for each pane which scope, how bright its trace is drawn and whether the vectorscope is
// zoomed in. Remembered between runs with the window's layout; three panes are always kept, so
// going from two to three and back keeps the third pane's choice.
//
// The film's chat reads and sets them in the film's view file, edit/view.json (docs/SETTINGS.md,
// "The film's view"): what it writes there is shown (the dock opened or closed, its scopes picked),
// and what the user changes while the film is open is written back, so the chat can see what is on
// screen. Opening a film shows its file, as it was last left or the chat set it, and writes nothing.
import { batch, createEffect, createMemo, createRoot, on } from "solid-js";
import { createStore } from "solid-js/store";
import { studio } from "../engine";
import { film } from "./film";
import { isOpen, setDock } from "./ui";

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

/* ------------------------------------------------------------ the film's view file */

const clampBright = (b: number) => Math.min(BRIGHT_MAX, Math.max(BRIGHT_MIN, b));

/** The view as the film's file holds it: whether the dock is open, how many scopes, and all three panes. */
export function viewOf(open: boolean): { scopes: Record<string, unknown> } {
  return { scopes: { open, count: scopesUi.count, panes: scopesUi.panes.map((p) => ({ kind: p.kind, brightness: p.bright, zoom: p.zoom })) } };
}

/**
 * Show a view the film's chat wrote: each value it holds that makes sense (a known scope, a count
 * of 1 to 3, a brightness, clamped to 0.5..4, a zoom, open or closed); the rest stay as they are.
 */
export function applyView(v: unknown): void {
  const s = v && typeof v === "object" ? (v as { scopes?: unknown }).scopes : null;
  if (!s || typeof s !== "object") return;
  const o = s as { open?: unknown; count?: unknown; panes?: unknown };
  batch(() => {
    if (o.count === 1 || o.count === 2 || o.count === 3) setScopesUi("count", o.count);
    if (Array.isArray(o.panes))
      o.panes.slice(0, 3).forEach((p, i) => {
        if (!p || typeof p !== "object") return;
        const q = p as { kind?: unknown; brightness?: unknown; zoom?: unknown };
        if (isKind(q.kind)) setScopesUi("panes", i, "kind", q.kind);
        if (typeof q.brightness === "number" && Number.isFinite(q.brightness)) setScopesUi("panes", i, "bright", clampBright(q.brightness));
        if (typeof q.zoom === "boolean") setScopesUi("panes", i, "zoom", q.zoom);
      });
  });
  if (typeof o.open === "boolean") setDock("scopes", o.open);
}

createRoot(() => {
  // The film whose view file was read and shown: the user's changes are written to it from then on.
  let readFor: string | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  createEffect(
    on(
      () => film.path,
      (path) => {
        readFor = null;
        if (!path) return;
        void studio
          .filmViewGet(path)
          .catch(() => null)
          .then((v) => {
            if (film.path !== path) return;
            if (v) applyView(v);
            readFor = path;
          });
      },
    ),
  );
  void studio.onViewChanged((e) => {
    if (e.path === film.path) applyView(e.view);
  });
  // A change to what the dock shows, by the user or the chat, written once it settles; a refusal
  // means the chat wrote again meanwhile, which is shown next.
  const text = createMemo(() => JSON.stringify(viewOf(isOpen("scopes"))));
  createEffect(
    on(
      text,
      (t) => {
        const path = readFor;
        if (!path) return;
        clearTimeout(timer);
        timer = setTimeout(() => void studio.filmViewSet(path, JSON.parse(t)).catch(() => undefined), 500);
      },
      { defer: true },
    ),
  );
});
