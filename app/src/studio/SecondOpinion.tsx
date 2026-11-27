// The second opinion beside Script review (rw_studio::opinion): the provider
// that did not write the script reads it and returns a verdict (ready or
// revise) and findings, each with how much it matters (blocking or a
// suggestion), the line it is about (click to go there), the issue and,
// sometimes, a replacement line. Apply is the ordinary edit of that line,
// recorded as suggested by the reviewer and applied by you; Undo takes it
// back. Findings made before the script changed are shown as stale and can be
// run again. It is off unless turned on, and only offered while both Claude
// and Codex are signed in, because it uses the other subscription's usage.
import { For, Show } from "solid-js";
import { film } from "../state/film";
import { jobFor } from "../state/jobs";
import { bothSignedIn, countWords, lineLabel, lineText, nameOf, opinion, secondOpinionOn } from "../state/opinion";
import { review } from "../state/review";
import { setUi } from "../state/ui";
import { applyFinding, opinionReviewer, setReviewSettingsOpen, showFindingLine, startOpinion, stopOpinion, undoFilm } from "../shell/actions";
import { I } from "../ui/icons";

const clockTime = (ms: number) => new Date(ms).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });

export default function SecondOpinion() {
  const mine = () => opinion.path === film.path;
  const job = () => (mine() ? opinion.job : null);
  const result = () => (mine() ? opinion.result : null);
  const stale = () => mine() && opinion.stale;
  const running = () => job()?.state === "running";
  const who = () => nameOf(job()?.provider ?? result()?.provider ?? opinionReviewer());
  const hasScript = () => !!review.data?.scenes.length && !!review.data?.gate.script_done;
  const approved = () => review.data?.gate.state === "approved";
  /** Why Ask can't run now, or null. */
  const blocked = () => {
    if (!bothSignedIn()) return "Sign in to both Claude and Codex to get a second opinion.";
    if (!hasScript()) return "There is no finished script to read yet.";
    if (approved()) return "This script is approved. Reopen it for review to ask again.";
    if (jobFor(film.path)) return "The film is being made right now.";
    return null;
  };
  const ended = () => {
    const j = job();
    if (!j || j.state === "running" || j.state === "done") return null;
    if (j.state === "stopped") return "Stopped. Nothing from it was saved.";
    return j.message ?? "It did not run.";
  };
  /** The suggested text is in the script now: applied from this review (an Undo takes it out, and so off this list). Read
   *  from the script itself, so it survives a reopened window; several findings of one review can be applied in turn. */
  const applied = (i: number) => {
    const f = result()?.findings[i];
    return !!f?.suggested_text && lineText(review.data, f.line) === f.suggested_text;
  };
  return (
    <aside class="opn" aria-label="Second opinion" data-state={running() ? "running" : result() ? (stale() ? "stale" : "done") : job()?.state ?? "none"}>
      <div class="oph">
        <I n="shield" s="s" />
        <b>Second opinion</b>
        <span class="muted">from {who()}</span>
        <span class="grow" />
        <Show when={result() && !running()}>
          <span class="verdict" data-verdict={result()!.verdict} classList={{ stale: stale() }}>
            {result()!.verdict === "ready" ? "Ready" : "Revise"}
          </span>
        </Show>
      </div>

      <Show when={running()}>
        <div class="oprun" role="status">
          <I n="spin" s="s" />
          <span class="grow">
            {who()} is reading the script
            <small class="faint">Started {clockTime(job()!.started_ms)} · uses your {who()} subscription</small>
          </span>
          <button type="button" class="tbn ol" data-action="opinion-stop" onClick={() => void stopOpinion()}>
            <I n="stopi" s="s" />
            Stop
          </button>
        </div>
      </Show>
      <Show when={ended()}>
        {(words) => (
          <div class="opmsg" role="status" data-ended={job()!.state}>
            <I n="alert" s="s" />
            <span>{words()}</span>
          </div>
        )}
      </Show>
      <Show when={mine() && opinion.error}>
        <div class="opmsg" role="status">
          <I n="alert" s="s" />
          <span>{opinion.error}</span>
        </div>
      </Show>

      <Show
        when={result()}
        fallback={
          <Show when={!running()}>
            <div class="opnone">
              <p>
                {who()} has not read this script. It reads the brief and the script in a fresh session and says whether the script is ready, with findings you can apply line by line.
              </p>
              <p class="faint">It uses your {who()} subscription's usage. Nothing in the film changes until you apply a finding.</p>
            </div>
          </Show>
        }
      >
        {(r) => (
          <>
            <Show when={stale()}>
              <div class="opst" data-stale>
                <I n="history" s="s" />
                <span>
                  {`The script changed since ${nameOf(r().provider)} read it, other than by applying its suggestions. These findings belong to an earlier version and can't be applied; run it again to check the script as it is now.`}
                </span>
              </div>
            </Show>
            <div class="opsum faint">
              {r().verdict === "ready" ? "Ready to approve" : "Worth revising first"} · {countWords(r())}
            </div>
            <div class="opl">
              <For each={r().findings}>
                {(f, i) => (
                  <div class="opf" data-finding={i()} data-severity={f.severity} classList={{ done: applied(i()) }}>
                    <div class="opfh">
                      <span class="sev" data-severity={f.severity}>
                        {f.severity === "blocking" ? "Blocking" : "Suggestion"}
                      </span>
                      <button type="button" class="lnk" data-action="finding-line" title="Show this line in the script" onClick={() => showFindingLine(f.line)}>
                        {lineLabel(review.data, f.line)}
                      </button>
                    </div>
                    <p class="opi">{f.issue}</p>
                    <Show when={f.suggested_text}>
                      <div class="ops">
                        <small class="faint">Suggested line</small>
                        <span>{f.suggested_text}</span>
                      </div>
                    </Show>
                    <Show
                      when={applied(i())}
                      fallback={
                        <Show when={f.suggested_text && f.line.sentence_id && review.data?.gate.state !== "draft"}>
                          <div class="opa">
                            <button
                              type="button"
                              class="tbn ol"
                              data-action="finding-apply"
                              disabled={stale() || review.busy || opinion.applying !== null || !!jobFor(film.path)}
                              title={stale() ? "The script changed since this was suggested; run the second opinion again" : "Change the line to the suggested one (Edit > Undo takes it back)"}
                              onClick={() => void applyFinding(i())}
                            >
                              {opinion.applying === i() ? "Applying…" : "Apply"}
                            </button>
                          </div>
                        </Show>
                      }
                    >
                      <div class="opa okc" data-applied>
                        <I n="check" s="s" />
                        <span class="grow">Applied · suggested by {nameOf(r().provider)}, applied by you</span>
                        <button type="button" class="lnk" data-action="finding-undo" onClick={() => void undoFilm(false)}>
                          Undo
                        </button>
                      </div>
                    </Show>
                  </div>
                )}
              </For>
            </div>
          </>
        )}
      </Show>

      <div class="opfoot">
        <Show when={!running()}>
          <button
            type="button"
            class={result() && !stale() ? "tbn ol" : "pbn"}
            data-action="opinion-run"
            disabled={!secondOpinionOn() || !!blocked()}
            title={blocked() ?? (secondOpinionOn() ? `Ask ${who()} to read the script (uses your ${who()} subscription's usage)` : "Turn the second opinion on first")}
            onClick={() => void startOpinion()}
          >
            {result() || ended() ? "Run again" : `Ask ${who()}`}
          </button>
        </Show>
        <span class="grow" />
        <Show
          when={secondOpinionOn()}
          fallback={
            <Show when={bothSignedIn()}>
              <button type="button" class="lnk" data-action="opinion-turn-on" onClick={() => setUi("secondOpinion", true)}>
                Turn it on
              </button>
            </Show>
          }
        >
          <button type="button" class="lnk" onClick={() => setReviewSettingsOpen(true)}>
            Review settings
          </button>
        </Show>
      </div>
    </aside>
  );
}
