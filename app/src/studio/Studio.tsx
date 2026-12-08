// The Studio workspace: the player column (stage, time strip, Controls strip,
// and in Manual the row of docks) beside the Director dock. Auto opens simple:
// player, Director and the Controls strip. Every other dock is in the Docks
// menu, and each mode remembers its own docks.
import { For, Match, Show, Switch } from "solid-js";
import { isOpen, setUi, ui } from "../state/ui";
import { askRelease, releaseAll, setAskRelease } from "../shell/actions";
import Gutter from "../shell/Gutter";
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
import { pinnedIds } from "../state/settings";

/**
 * The Edit band's least height: the dock's header (40) and toolbar (36), the ruler (36) over one whole
 * video track (56) with the scrollbar under it (12), the selection's line (40) and the dock's foot (4).
 * Less, and the ruler covers the clips (tests/edit.e2e.mjs checks it at the smallest window).
 */
const EDIT_MIN = 224;

export function directorWidth() {
  return Math.max(320, Math.min(760, ui.directorWidth[ui.view]));
}

export function SideDirector(props: { children: any }) {
  const dragDirector = (dx: number) => setUi("directorWidth", ui.view, (w) => Math.max(320, Math.min(760, w + (ui.directorSide === "right" ? -dx : dx))));
  return (
    <Show when={isOpen("director")} fallback={props.children}>
      <Show
        when={ui.directorSide === "right"}
        fallback={
          <>
            <DirectorDock width={directorWidth()} />
            <Gutter dir="v" onDrag={dragDirector} title="Drag to resize the Director" />
            {props.children}
          </>
        }
      >
        {props.children}
        <Gutter dir="v" onDrag={dragDirector} title="Drag to resize the Director" />
        <DirectorDock width={directorWidth()} />
      </Show>
    </Show>
  );
}

export default function Studio() {
  const rowDocks = () => ui.rowOrder.filter((d) => isOpen(d));
  const narrow = () => isOpen("director") && directorWidth() > 560;
  return (
    <SideDirector>
      <div class="col grow">
        {/* A review area fills the main area in place of the player (BRIEF item 4). */}
        <Show
          when={review.open}
          fallback={
            <>
              <Stage />
              <Gutter dir="h" />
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
        {/* The docks under the player: the Edit band, the Back-in-Auto question and the row. On a short window
            they give way to the picture (the stage keeps 160 px): each shrinks to its own least height,
            then they scroll as one (shell.css .under). */}
        <div class="under">
          {/* The Edit dock (0.7.0): the film's multi-track timeline, a full-width band under the player. */}
          <Show when={isOpen("edit")}>
            <Gutter dir="h" onDrag={(dy) => setUi("editHeight", (h) => Math.max(EDIT_MIN, Math.min(720, h - dy)))} title="Drag to resize the edit" />
            <div class="editwrap" style={{ height: `min(${Math.max(EDIT_MIN, ui.editHeight)}px, max(${EDIT_MIN}px, calc(100vh - 420px)))` }}>
              <EditDock />
            </div>
          </Show>
          <Show when={askRelease()}>
            <div class="relq">
              <I n="lock" s="s" />
              <span>
                Back in Auto. Keep the {pinnedIds().length} setting{pinnedIds().length === 1 ? "" : "s"} you set by hand, or let Auto choose them again?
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
            <Gutter dir="h" onDrag={(dy) => setUi("rowHeight", (h) => Math.max(150, Math.min(460, h - dy)))} title="Drag to resize the docks" />
            {/* The row keeps the height the user dragged it to, but on a short window (Manual at the 600 px minimum)
                it gives way first, so the player keeps about 200 px of picture; it never goes under 150 px. */}
            <div class="dockrow" style={{ height: `min(${ui.rowHeight}px, max(150px, calc(100vh - 450px)))` }}>
              <For each={rowDocks()}>{(d) => ROW_PARTS[d](ROW_WIDTHS[d])}</For>
            </div>
          </Show>
        </div>
      </div>
    </SideDirector>
  );
}
