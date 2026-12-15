// The Studio workspace: the player column (stage, time strip, Controls strip,
// and in Manual the row of docks) beside the Director dock. Auto opens simple:
// player, Director and the Controls strip. Every other dock is in the Docks
// menu, and each mode remembers its own docks.
import { createEffect, createMemo, createSignal, For, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import { canMax, DIRECTOR, directorFor, DOCK_NAMES, isCollapsed, isOpen, maxDock, paneSize, ROW_FOLDED, setDirector, setMaxDock, setPane, setRowOpener, setUi, SIZE_DEFAULTS, ui, winWidth, type DockId } from "../state/ui";
import { askRelease, byHandCount, releaseAll, setAskRelease } from "../shell/actions";
import Gutter, { resizer, type Side, type Split } from "../shell/Gutter";
import { I } from "../ui/icons";
import DirectorDock from "./Director";
import { ROW_PARTS, ROW_WIDTHS } from "./Docks";
import { EditDock } from "./Edit";
import { PlayerBar, Stage } from "./Player";
import ReviewScript from "./ReviewScript";
import ReviewBoard from "./ReviewBoard";
import ReviewAudio from "./ReviewAudio";
import { ReviewCut, ReviewMusic } from "./ReviewStage";
import { review } from "../state/review";

/**
 * The Edit band's least height: the dock's header (40) and toolbar (36), the ruler (36) over one whole
 * video track (56) with the scrollbar under it (12), the selection's line (40) and the dock's foot (4).
 * Less, and the ruler covers the clips (tests/edit.e2e.mjs checks it at the smallest window).
 */
const EDIT_MIN = 224;
/**
 * The Edit band and the row of docks under the player: least, greatest and default heights. A default is the
 * most the panel takes until it is dragged. 0.9.1: no greatest height (0.9.0 stopped the band at 720 and the
 * row at 460): a drag takes them up until the picture is at its least.
 */
const BAND = { min: EDIT_MIN, max: Infinity, def: 380 };
const ROW = { min: 150, max: Infinity, def: 246 };
/**
 * The picture's share of the window's height: until the docks under it are dragged it gets 45% (they take
 * less than their defaults to leave it that). A drag can take it down to 160 px (shell.css .col > .stage),
 * a review area in its place too. 0.9.1: 0.9.0 stopped drags at 30% of the window (320 px of a 1066 px
 * one), so on a laptop the panels under the player could never be tall enough to show what they hold (Ben:
 * "I can't size windows to see the full content in them"). Heights the user dragged keep the picture they
 * left it on that window and on taller ones; on a shorter one they give way to keep it the same share of the
 * window, at most 30% (heights dragged before 0.9.1, with no window of their own: 30%, as in 0.9.0).
 */
const PICTURE_SHARE = 0.45;
const PICTURE_FLOOR = 0.3;
/** First run folds the row to its docks' headers only when the row and the Edit band at their least heights would leave the picture under this share. */
const FOLD_UNDER = 0.4;
const PICTURE_MIN = 160;
/**
 * The least the picture keeps before dragged heights give way. `at`: the window's height when they were last
 * dragged (ui.panes.studio.draggedAt). `picture`: what the picture would have with them as they are.
 */
function pictureFloor(win: number, picture: number, at: number | undefined) {
  if (at == null) return Math.max(PICTURE_MIN, PICTURE_FLOOR * win);
  if (win >= at - 0.5) return PICTURE_MIN;
  // On a shorter window the chrome around the column is as tall as before: the picture had what it has now and the difference.
  return Math.max(PICTURE_MIN, Math.min(PICTURE_FLOOR, (picture + at - win) / at) * win);
}
/** A row dock dragged narrower than its own CSS minimum stops here. */
const DOCK_MIN = 160;

/**
 * The heights of the Edit band and the row under the player, from the window's height and the room the
 * column has for the picture and them (`avail`). Each is absent when not shown, null when never dragged,
 * else the dragged height. A never-dragged one takes what leaves the picture 45% of the window, at most its
 * default and at least its least height. When `fold` allows it (the user hasn't opened the row, dragged it
 * or opened a dock into it yet) and the row at its least height beside the Edit band (at its least, or the
 * height it was dragged to) would leave the picture under 40% of the window, the row is folded to its docks'
 * headers instead; between 40% and 45% the row is open and the picture takes what is left. A dragged one
 * keeps its height until the picture would go under its floor (pictureFloor: 160 px on the window it was
 * dragged on, `at`), then gives way (down to its least height). When even the least heights don't fit, the
 * picture takes what is left (and .under keeps it 160 px or more). `need`: the height at which the Edit band
 * shows all its tracks (0.9.2); a never-dragged band takes it from the picture, down to 30% of the window.
 */
export function underHeights(win: number, avail: number, band: number | null | undefined, row: number | null | undefined, fold = false, at?: number, need = 0) {
  const target = Math.max(PICTURE_MIN, PICTURE_SHARE * win);
  const h: { band?: number; row?: number; folded?: boolean } = {};
  if (typeof band === "number") h.band = Math.max(BAND.min, Math.min(BAND.max, band));
  // A dragged row can be anywhere from its headers up; it only gives way down to its least height.
  if (typeof row === "number") h.row = Math.max(ROW_FOLDED, Math.min(ROW.max, row));
  if (fold && band !== undefined && row === null && avail - (h.band ?? BAND.min) - ROW.min < FOLD_UNDER * win) {
    h.folded = true;
    h.row = ROW_FOLDED;
  }
  const auto = [band === null ? { key: "band" as const, ...BAND } : null, row === null && !h.folded ? { key: "row" as const, ...ROW } : null].filter((p) => !!p);
  const room = avail - target - (h.band ?? 0) - (h.row ?? 0);
  const weight = auto.reduce((a, p) => a + p.def, 0);
  for (const p of auto) h[p.key] = Math.max(p.min, Math.min(p.def, (room * p.def) / weight));
  // 0.9.2: a never-dragged Edit band takes what its tracks need (`need`), at most its default, while the picture
  // keeps 30% of the window: at its least it showed one video track, and the audio tracks under it were out of
  // sight (a newcomer on 1920x1080: "audio tracks are hidden"). The row keeps what it has.
  if (band === null && need > h.band!) h.band = Math.max(h.band!, Math.min(need, BAND.def, avail - (h.row ?? 0) - Math.max(PICTURE_MIN, PICTURE_FLOOR * win)));
  // Dragged heights give way, in step, before the picture goes under its floor.
  const picture = avail - (h.band ?? 0) - (h.row ?? 0);
  const over = pictureFloor(win, picture, at) - picture;
  const give = [typeof band === "number" ? { key: "band" as const, least: BAND.min } : null, typeof row === "number" ? { key: "row" as const, least: Math.min(ROW.min, h.row!) } : null].filter((p) => !!p);
  const slack = give.reduce((a, p) => a + (h[p.key]! - p.least), 0);
  if (over > 0 && slack > 0) for (const p of give) h[p.key]! -= (Math.min(over, slack) * (h[p.key]! - p.least)) / slack;
  return h;
}

/** The Director's width on this window: its default follows the window, a dragged width is the user's (ui.ts directorFor). */
export function directorWidth() {
  return directorFor(winWidth(), ui.directorWidth[ui.view], SIZE_DEFAULTS.directorWidth[ui.view], ui.directorAt[ui.view]);
}
/** The Director was never dragged in this workspace: its width follows the window. */
const directorAuto = () => ui.directorAt[ui.view] == null && ui.directorWidth[ui.view] === SIZE_DEFAULTS.directorWidth[ui.view];

/** The panel in the middle of the window that fills what the side panels leave: the player column, the Library's films. */
const middle = () => document.querySelector(".body > .col.grow");
const width = (el: Element | null | undefined) => el?.getBoundingClientRect().width ?? 0;

/**
 * Before a side bar first moves, the side panels take the widths they have on screen: a narrow window
 * shrinks them below their saved widths, and a drag that started from the saved ones would jump.
 */
export function settleSides() {
  // The Director is kept only where the window squeezed it under the width it is given: one that follows
  // the window, or shows a saved width as it is, has nothing to settle (and keeps following, or its saved width).
  const director = document.querySelector(".body > .director");
  if (director && width(director) >= DIRECTOR.min && !directorAuto() && Math.abs(width(director) - directorWidth()) > 0.5) setDirector(ui.view, width(director));
  for (const id of ["projects", "details"]) {
    const el = document.querySelector(`.body > [data-pane="${id}"]`);
    if (el) setPane(ui.view, id, width(el));
  }
}

/** A side panel's bar: the panel takes what the pointer moved, the middle gives or takes it. */
export function sideSplit(owner: Side, after: boolean, reset: () => void): Split {
  return { begin: resizer("v", owner, after, [{ el: middle }], settleSides), reset };
}

export function SideDirector(props: { children: any }) {
  const director: Side = {
    el: () => document.querySelector(".body > .director"),
    set: (w) => setDirector(ui.view, w),
    min: DIRECTOR.min,
    max: DIRECTOR.max,
  };
  const split = () => sideSplit(director, ui.directorSide === "right", () => setDirector(ui.view, null));
  return (
    <Show when={isOpen("director")} fallback={props.children}>
      <Show
        when={ui.directorSide === "right"}
        fallback={
          <>
            <DirectorDock width={directorWidth()} />
            <Gutter dir="v" split={split()} name="director" title="Drag to resize the Director" />
            {props.children}
          </>
        }
      >
        {props.children}
        <Gutter dir="v" split={split()} name="director" title="Drag to resize the Director" />
        <DirectorDock width={directorWidth()} />
      </Show>
    </Show>
  );
}

export default function Studio() {
  let col: HTMLDivElement | undefined;
  let band: HTMLDivElement | undefined;
  let row: HTMLDivElement | undefined;
  const rowDocks = () => ui.rowOrder.filter((d) => isOpen(d));
  const narrow = () => isOpen("director") && directorWidth() > 560;

  const bandSized = () => isOpen("edit") && !isCollapsed("edit");
  const rowShown = () => rowDocks().length > 0;

  /* A panel under the player maximized (0.9.1, its header's Maximize button): it fills the player column,
     and the picture, the player bar, the bars and the other panels step aside (shell.css .col.maxed) without
     being closed, so Restore or Esc puts everything back as it was. Nothing is saved: the sizes stay theirs. */
  const maxed = () => {
    const d = maxDock();
    return d && canMax(d) && !isCollapsed(d) && (d === "edit" ? isOpen("edit") : rowDocks().includes(d)) ? d : null;
  };
  // A maximized panel that is closed or folded (or gone with the other mode's docks) is restored for good.
  createEffect(() => {
    if (maxDock() && !maxed()) setMaxDock(null);
  });
  // A review area opening (a make stopped for the user's review) takes the player's place: it is shown.
  createEffect(on(() => review.open, (open) => open && setMaxDock(null), { defer: true }));
  const restoreKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || !maxed() || e.defaultPrevented) return;
    // An open menu or dialog, and a field being typed in, take Esc first.
    const t = e.target as HTMLElement | null;
    if (t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement || t instanceof HTMLSelectElement || t?.isContentEditable) return;
    if (document.querySelector(".pop.ov, .dlg")) return;
    e.preventDefault();
    setMaxDock(null);
  };
  // On the document, so it comes before the window's Esc (App.tsx: leaving a review area).
  document.addEventListener("keydown", restoreKey);
  onCleanup(() => {
    document.removeEventListener("keydown", restoreKey);
    setMaxDock(null);
  });

  /* The room the column has for the picture, the Edit band and the row: its height less the player bar, the
     bars and the Back-in-Auto question. Measured again when the window, the player bar or the docks change. */
  const [space, setSpace] = createSignal({ win: window.innerHeight, avail: 0 }, { equals: (a, b) => a.win === b.win && Math.abs(a.avail - b.avail) < 0.5 });
  let watch: ResizeObserver | undefined;
  const outer = (el: Element) => {
    const cs = getComputedStyle(el);
    return el.getBoundingClientRect().height + (parseFloat(cs.marginTop) || 0) + (parseFloat(cs.marginBottom) || 0);
  };
  const measure = () => {
    if (!col) return;
    const under = col.querySelector(":scope > .under");
    const fixed = [...col.children].filter((el) => el !== col!.firstElementChild && el !== under);
    if (under) fixed.push(...[...under.children].filter((el) => !(el === band && bandSized()) && el !== row));
    for (const el of fixed) watch?.observe(el);
    setSpace({ win: window.innerHeight, avail: col.getBoundingClientRect().height - fixed.reduce((a, el) => a + outer(el), 0) });
  };
  onMount(() => {
    watch = new ResizeObserver(measure);
    if (col) watch.observe(col);
    window.addEventListener("resize", measure);
    measure();
  });
  onCleanup(() => {
    watch?.disconnect();
    window.removeEventListener("resize", measure);
  });
  createEffect(on([askRelease, () => review.open, bandSized, rowShown, () => isOpen("edit"), maxed], () => queueMicrotask(measure), { defer: true }));
  /* The height at which the Edit band shows all its tracks (0.9.2): what it has around the tracks' own
     scrolling area, and the ruler and every track in it (not the "add a track" line under them). Read again
     when the band or its tracks change; 0 while there is no timeline in it (no edit yet, folded, maximized). */
  const [tracksNeed, setTracksNeed] = createSignal(0);
  let needWatch: ResizeObserver | undefined;
  let needSeen: MutationObserver | undefined;
  let needContent: Element | null = null;
  let needFrame = 0;
  const lookNeed = () => {
    needFrame = 0;
    const scroller = band?.querySelector<HTMLElement>(".edscroll");
    const content = scroller?.querySelector<HTMLElement>(":scope > .edcontent") ?? null;
    if (content !== needContent) {
      if (needContent) needWatch?.unobserve(needContent);
      if (content) needWatch?.observe(content);
      needContent = content;
    }
    if (!band || !scroller || !content || maxed()) return setTracksNeed(0);
    const add = content.querySelector<HTMLElement>(":scope > .edadd")?.offsetHeight ?? 0;
    setTracksNeed(Math.ceil(band.getBoundingClientRect().height - scroller.clientHeight + content.offsetHeight - add));
  };
  const needSoon = () => {
    if (!needFrame) needFrame = requestAnimationFrame(lookNeed);
  };
  onMount(() => {
    needWatch = new ResizeObserver(needSoon);
    needSeen = new MutationObserver(needSoon);
    createEffect(() => {
      bandSized();
      maxed();
      needSeen?.disconnect();
      if (band && isOpen("edit")) {
        needWatch?.observe(band);
        // The timeline arrives after the band (the edit is read first), and a new one with another film.
        needSeen?.observe(band, { childList: true, subtree: true });
      }
      needSoon();
    });
  });
  onCleanup(() => {
    needWatch?.disconnect();
    needSeen?.disconnect();
    if (needFrame) cancelAnimationFrame(needFrame);
  });
  const heights = createMemo(() =>
    underHeights(space().win, space().avail, bandSized() ? paneSize("studio", "edit") ?? null : undefined, rowShown() ? paneSize("studio", "row") ?? null : undefined, !ui.rowOpened, paneSize("studio", "draggedAt"), tracksNeed()),
  );

  /* The bars up and down the player column. The picture (or a review area in its place) fills what the
     docks under it leave; each bar resizes its own panel 1:1 and the picture gives or takes the room, down
     to its least, 160 px. The Edit band and the row keep their heights unless the picture is down to that:
     then the row's bar takes room from the Edit band, and the picture's bar from the band and then the row.
     The Edit band's bar, dragged down with the band at its least, moves the band down whole: the picture
     takes the room from the row (0.9.1: 0.9.0's bar there couldn't move either way). */
  const picture: Side = { el: () => col?.firstElementChild, min: PICTURE_MIN };
  /**
   * A drag sizes the band and the row for this window: here and on taller ones they keep the picture they leave
   * it (pictureFloor). Dragged heights that gave way are kept as they are first, so nothing jumps as the floor drops.
   */
  const draggedHere = () => {
    if (paneSize("studio", "draggedAt") === window.innerHeight) return;
    if (bandSized() && band && paneSize("studio", "edit") != null) setPane("studio", "edit", band.getBoundingClientRect().height);
    if (rowShown() && row && paneSize("studio", "row") != null) setPane("studio", "row", row.getBoundingClientRect().height);
    setPane("studio", "draggedAt", window.innerHeight);
  };
  const bandSide: Side = {
    el: () => band,
    set: (h) => {
      draggedHere();
      setPane("studio", "edit", h);
    },
    min: BAND.min,
    max: BAND.max,
  };
  /** The row folded by first run (not by the user): the other bars' drags leave it be, so it opens where it fits. */
  const firstRunFold = () => !!heights().folded;
  const rowSide: Side = {
    el: () => row,
    set: (h) => {
      // A move that leaves first run's folded row where it is (a drag on another bar, or this one pushed down) keeps nothing.
      if (firstRunFold() && h <= ROW_FOLDED + 0.5) return;
      // A drag that changes the row is the user's choice: first run's folding is over.
      if (Math.abs(h - (paneSize("studio", "row") ?? -1)) > 0.5) setUi("rowOpened", true);
      draggedHere();
      setPane("studio", "row", h);
    },
    // A drag takes the row down to its docks' headers, as ui.ts ROW_FOLDED says (0.9.0's bar stopped at 150 px,
    // the min-height that keeps .under from squeezing it, so the Edit band's bar couldn't move it on a short window).
    min: ROW_FOLDED,
    max: ROW.max,
    css: false,
  };
  /** The row is down to its docks' headers: folded on first run, or dragged there. */
  const rowFolded = () => (heights().row ?? ROW.min) <= ROW_FOLDED + 0.5;
  /**
   * A click on a folded row (not on its buttons) opens it to its default height. The Edit band keeps the
   * height it has on screen, as on a drag: the picture gives the room, down to its least (160 px). A
   * double-click there doesn't then fold the dock under the pointer.
   */
  let openedAt = 0;
  const unfold = () => {
    if (bandSized() && band) setPane("studio", "edit", band.getBoundingClientRect().height);
    setPane("studio", "row", ROW.def);
    setUi("rowOpened", true);
  };
  const openRow = (e: MouseEvent) => {
    if (!rowFolded() || maxed() || (e.target as Element).closest("button, input, select, [role='separator']")) return;
    openedAt = Date.now();
    unfold();
  };
  // A dock opened into a folded row (the Docks menu, Tools > Record, the chat) opens it the same way.
  setRowOpener(() => {
    if (rowShown() && rowFolded()) unfold();
  });
  onCleanup(() => setRowOpener(null));
  const keepDock = (e: MouseEvent) => {
    if (Date.now() - openedAt < 600) e.stopPropagation();
  };
  // Before the first move, the band and the row keep the heights they have on screen, so a height that
  // followed the window (or gave way on a short one) stays put while the picture gives the room. A row folded
  // by first run isn't kept folded: it still opens on a window where it fits.
  const settle = () => {
    if (bandSized() && band) setPane("studio", "edit", band.getBoundingClientRect().height);
    if (rowShown() && row && !firstRunFold()) setPane("studio", "row", row.getBoundingClientRect().height);
  };
  const resetBand = () => setPane("studio", "edit", null);
  // A double-click on the row's bar puts its default height back, open: first run's folding is over.
  const resetRow = () => {
    setPane("studio", "row", null);
    setUi("rowOpened", true);
  };
  const pictureBar = (): Split | null => {
    const under = [bandSized() ? bandSide : null, rowShown() ? rowSide : null].filter((x): x is Side => !!x);
    if (!under.length) return null;
    return { begin: resizer("h", picture, false, under, settle), reset: bandSized() ? resetBand : resetRow };
  };
  const bandBar = (): Split | null => (bandSized() ? { begin: resizer("h", bandSide, true, [picture], settle, rowShown() ? [rowSide] : []), reset: resetBand } : null);
  const rowBar = (): Split => ({ begin: resizer("h", rowSide, true, bandSized() ? [picture, bandSide] : [picture], settle), reset: resetRow });

  /* The bars between the docks in the row: the two docks beside a bar trade width, so the rest of the row
     stays where it is. A folded dock can't be resized: next to one, the gap is plain. */
  const dock = (id: DockId): Side => ({
    el: () => row?.querySelector(`:scope > [data-dock="${id}"]`),
    set: (w) => setPane("studio", id, w),
    min: DOCK_MIN,
  });
  const dockBar = (left: DockId | undefined, right: DockId): Split | null => {
    if (!left || isCollapsed(left) || isCollapsed(right)) return null;
    return {
      begin: resizer("v", dock(left), false, [dock(right)]),
      reset: () => {
        setPane("studio", left, null);
        setPane("studio", right, null);
      },
    };
  };

  /* The row holds more panels than fit (each already at its least width): it scrolls sideways, and a button
     at each edge with more beyond it says so and brings the next ones in (0.9.2; a newcomer on 1920x1080:
     "the bottom panel row runs off the right edge", with only a thin scrollbar to say there was more). */
  const [beyond, setBeyond] = createSignal<{ left: DockId[]; right: DockId[] }>({ left: [], right: [] }, { equals: (a, b) => a.left.join() === b.left.join() && a.right.join() === b.right.join() });
  let rowWatch: ResizeObserver | undefined;
  const lookBeyond = () => {
    if (!row) return;
    const r = row.getBoundingClientRect();
    const out = { left: [] as DockId[], right: [] as DockId[] };
    for (const d of row.querySelectorAll<HTMLElement>(":scope > .dock[data-dock]")) {
      const b = d.getBoundingClientRect();
      // A panel counts as out of sight when its name, at its left, can't be read: under 48 px of it shows.
      if (b.left < r.left - 0.5 && b.right - r.left < 48) out.left.push(d.dataset.dock as DockId);
      else if (b.right > r.right + 0.5 && r.right - b.left < 48) out.right.push(d.dataset.dock as DockId);
    }
    // Cut off at an edge, with every name still readable: the cue still shows there is more that way.
    if (!out.left.length && row.scrollLeft > 0.5) out.left = [rowDocks()[0]];
    if (!out.right.length && row.scrollLeft + row.clientWidth < row.scrollWidth - 0.5) out.right = [rowDocks()[rowDocks().length - 1]];
    setBeyond(out);
  };
  const slideRow = (way: -1 | 1) => row?.scrollBy({ left: way * Math.max(240, row.clientWidth * 0.75), behavior: "smooth" });
  const beyondNames = (side: "left" | "right") => beyond()[side].map((d) => DOCK_NAMES[d]).join(", ");
  const beyondTip = (side: "left" | "right") => `${beyond()[side].length === 1 ? "Another panel" : "More panels"} this way: ${beyondNames(side)}. Click to bring ${beyond()[side].length === 1 ? "it" : "them"} into view, or scroll sideways.`;
  createEffect(() => {
    rowDocks();
    heights();
    directorWidth();
    ui.panes.studio && Object.values(ui.panes.studio);
    maxed();
    queueMicrotask(lookBeyond);
  });
  onCleanup(() => rowWatch?.disconnect());

  return (
    <SideDirector>
      <div class="col grow" classList={{ maxed: !!maxed() }} ref={col}>
        {/* A review area fills the main area in place of the player (BRIEF item 4). */}
        <Show
          when={review.open}
          fallback={
            <>
              <Stage />
              <Gutter dir="h" split={pictureBar()} name="picture" title="Drag to resize the picture" />
              <PlayerBar narrow={narrow()} />
            </>
          }
        >
          <Switch fallback={<ReviewScript />}>
            <Match when={review.area === "board"}>
              <ReviewBoard />
            </Match>
            <Match when={review.area === "audio"}>
              <ReviewAudio />
            </Match>
            <Match when={review.area === "music"}>
              <ReviewMusic />
            </Match>
            <Match when={review.area === "cut"}>
              <ReviewCut />
            </Match>
          </Switch>
        </Show>
        {/* The docks under the player: the Edit band, the Back-in-Auto question and the row, at the heights
            underHeights gives them. When even their least heights don't fit, the picture still keeps 160 px:
            each shrinks to its own least height, then they scroll as one (shell.css .under). */}
        <div class="under">
          {/* The Edit dock (0.7.0): the film's multi-track timeline, a full-width band under the player. */}
          <Show when={isOpen("edit")}>
            <Gutter dir="h" split={bandBar()} name="edit" title="Drag to resize the Edit timeline" />
            <div class="editwrap" ref={band} style={{ height: `${heights().band ?? BAND.min}px` }}>
              <EditDock />
            </div>
          </Show>
          <Show when={askRelease()}>
            <div class="relq">
              <I n="lock" s="s" />
              <span>
                Back in Auto. Keep the {byHandCount()} setting{byHandCount() === 1 ? "" : "s"} you set by hand, or let Auto choose them again?
              </span>
              <span class="grow" />
              <button type="button" class="tbn pl" onClick={() => setAskRelease(false)}>
                Keep them
              </button>
              <button type="button" class="pbn" onClick={releaseAll}>
                Let Auto choose
              </button>
            </div>
          </Show>
          <Show when={rowDocks().length}>
            <Gutter dir="h" split={rowBar()} name="row" title="Drag to resize the panels" />
            <div
              class="dockrow"
              classList={{ folded: rowFolded() }}
              ref={(el) => {
                row = el;
                el.addEventListener("dblclick", keepDock, true);
                el.addEventListener("scroll", lookBeyond, { passive: true });
                rowWatch?.disconnect();
                rowWatch = new ResizeObserver(lookBeyond);
                rowWatch.observe(el);
              }}
              // On a window too short for all of .under, the row gives way down to its least height (or the
              // smaller height it was dragged to), then .under scrolls: it isn't squeezed to its headers.
              style={{ height: `${heights().row ?? ROW.min}px`, "min-height": `${Math.min(ROW.min, heights().row ?? ROW.min)}px` }}
              title={rowFolded() ? "Click a panel's name, or drag the bar above, to open the panels" : undefined}
              onClick={openRow}
            >
              <Show when={beyond().left.length}>
                <span class="rowcue l">
                  <button type="button" title={beyondTip("left")} aria-label={`Show the panels to the left: ${beyondNames("left")}`} onClick={() => slideRow(-1)}>
                    <I n="cl" s="s" />
                  </button>
                </span>
              </Show>
              <For each={rowDocks()}>
                {(d, i) => (
                  <>
                    <Show when={i() > 0}>
                      <Gutter dir="v" split={dockBar(rowDocks()[i() - 1], d)} name={`dock:${d}`} title={`Drag to resize ${DOCK_NAMES[rowDocks()[i() - 1]]} and ${DOCK_NAMES[d]}`} />
                    </Show>
                    {ROW_PARTS[d](ROW_WIDTHS[d])}
                  </>
                )}
              </For>
              <Show when={beyond().right.length}>
                <span class="rowcue r">
                  <button type="button" title={beyondTip("right")} aria-label={`Show the panels to the right: ${beyondNames("right")}`} onClick={() => slideRow(1)}>
                    <I n="cr" s="s" />
                  </button>
                </span>
              </Show>
            </div>
          </Show>
        </div>
      </div>
    </SideDirector>
  );
}
