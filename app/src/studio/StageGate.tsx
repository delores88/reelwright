// The gate on a production step's review (storyboard, voice, music, cut):
// what the film engine presented, where it came from, and the two ways out,
// Approve and Ask for changes. Approve sends the engine's own revision for
// the review on screen (shell/actions.ts approveStage); nothing here
// computes one. Without a gate, the strip says why and points at Review
// settings, and Approve stays off.
import { Show } from "solid-js";
import type { StageId } from "../engine";
import { film } from "../state/film";
import { jobFor, STAGE_WORDS } from "../state/jobs";
import { review } from "../state/review";
import { approveStage, askForChanges, makeFilm, setReviewSettingsOpen } from "../shell/actions";
import { I } from "../ui/icons";

/** The first 12 hex digits of a revision, the way the strip shows it (the whole one is in the tooltip). */
export const shortRev = (r: string) => r.slice(0, 12);

/** One line above the footer: the gate's state, or why there is none. */
export function GateNote(props: { stage: StageId }) {
  const g = () => review.gates[props.stage];
  const w = () => STAGE_WORDS[props.stage];
  const stale = () => props.stage === "voice" && review.staleVoice;
  return (
    <div class="gate" data-gate={props.stage} data-state={g() ? (g()!.approved ? "approved" : stale() ? "stale" : g()!.status) : "none"}>
      <Show
        when={g()}
        fallback={
          <>
            <I n="shield" s="s" />
            <span class="ell">{review.gateWhy[props.stage] ?? "Reading what the film engine presented…"}</span>
            <span class="grow" />
            <button type="button" class="lnk" onClick={() => setReviewSettingsOpen(true)}>
              Review settings…
            </button>
          </>
        }
      >
        <Show
          when={!stale()}
          fallback={
            <>
              <I n="sound" s="s" />
              <span>A different take is picked since {w().the} was presented. Make the film again to review the voice as the film will use it.</span>
              <span class="grow" />
              <button type="button" class="tbn" disabled={!!jobFor(film.path)} onClick={() => void makeFilm()}>
                Make it again
              </button>
            </>
          }
        >
          <I n={g()!.approved ? "check" : g()!.status === "awaiting_review" ? "pausec" : "clock"} s="s" />
          <span>
            {g()!.approved
              ? `Approved: ${w().the} as the film engine presented it.`
              : g()!.status === "awaiting_review"
                ? `The film stopped here for your review of ${w().the}.`
                : g()!.status === "review_available"
                  ? `Presented while the film carried on. Approving ${w().the} is yours to do.`
                  : `This is ${w().the} as the film engine last presented it.`}
          </span>
          <span class="grow" />
          <span class="rev num" title={`The film engine's revision for this review:\n${g()!.revision}`}>
            revision {shortRev(g()!.revision)}
          </span>
        </Show>
      </Show>
    </div>
  );
}

/** Ask for changes and Approve, bound to the gate on screen. */
export function GateActions(props: { stage: StageId; ask?: string; onAsk?: () => void; disabled?: boolean; revision?: string }) {
  const g = () => review.gates[props.stage];
  const w = () => STAGE_WORDS[props.stage];
  const off = () => !g() || g()!.approved || review.busy || !!jobFor(film.path) || (props.stage === "voice" && review.staleVoice) || !!props.disabled;
  return (
    <>
      <button type="button" class="tbn big" data-action="ask-changes" onClick={() => (props.onAsk ? props.onAsk() : askForChanges(props.ask ?? w().the))}>
        Ask for changes
      </button>
      <button type="button" class="pbn big" data-action="approve-stage" disabled={off()} title={g() ? `Approve revision ${shortRev(g()!.revision)}` : (review.gateWhy[props.stage] ?? "")} onClick={() => void approveStage(props.stage, props.revision)}>
        <Show when={review.busy} fallback={<I n="check" s="s" />}>
          <I n="spin" s="s" />
        </Show>
        {g()?.approved ? "Approved" : `Approve ${w().name.toLowerCase()}`}
      </button>
    </>
  );
}
