// Script review (BRIEF item 4): the script as a clean document, scene by
// scene, with each scene's spoken length in the margin and the film's total
// at the foot. A line is edited in place (rw-core set_sentence_text); changes
// since the last approval are marked; it ends in Approve or Ask for changes.
// Source chips, comments, "Read it to me" and pronunciation underlines come
// with the engine pieces they need. With a second opinion on (or one saved),
// its findings sit beside the script (SecondOpinion.tsx). A new v2 film's
// first draft (0.3) is reviewed here before it has a script.json: each
// scene's layers in plain words, the shape, look and brand, and Approve
// sends the draft's revision (rw_studio::draft). Ask for changes on a draft
// (0.3.1) opens the Director; that message carries the revision shown here,
// and the review is read again when the Director has answered.
import { createEffect, For, on, Show } from "solid-js";
import { loadOpinion, opinion, secondOpinionOn } from "../state/opinion";
import SecondOpinion from "./SecondOpinion";
import { film, sceneAt, seek } from "../state/film";
import { jobFor } from "../state/jobs";
import { closeReview, review, setReview, spoken } from "../state/review";
import { approveScript, askForChanges, askForDraftChanges, reopenScript, saveLine, tell } from "../shell/actions";
import { I, IB } from "../ui/icons";
import { ModeSwitch } from "./Player";
import type { ReviewLine, ReviewScene } from "../engine";
import { templateName } from "../ui/art";

const two = (i: number) => String(i + 1).padStart(2, "0");

function Line(props: { scene: ReviewScene; line: ReviewLine }) {
  let box: HTMLTextAreaElement | undefined;
  const editing = () => !!props.line.id && review.editing === props.line.id;
  const size = () => {
    if (!box) return;
    box.style.height = "auto";
    box.style.height = `${box.scrollHeight}px`;
  };
  createEffect(
    on(editing, (e) => {
      if (e && box) {
        box.focus();
        box.setSelectionRange(box.value.length, box.value.length);
        size();
      }
    }),
  );
  const save = async () => {
    const text = box?.value ?? "";
    if (text.trim() === props.line.text) return setReview("editing", null);
    await saveLine(props.scene.id, props.line.id!, text);
  };
  return (
    <Show
      when={editing()}
      fallback={
        <span
          class="ln"
          data-sid={props.line.id ?? undefined}
          classList={{ chgd: !!props.line.was, fnd: !!props.line.id && opinion.focus?.sentence === props.line.id }}
          title={`${props.line.words} words · ${props.line.estimated ? "about " : ""}${spoken(props.line.seconds)} spoken${props.line.id && review.data?.gate.state !== "draft" ? " · click to change it" : ""}`}
          onClick={() => {
            if (review.data?.gate.state === "draft") return tell("This is the writer's first draft. Approve it, or ask the Director for changes.");
            if (!props.line.id) return tell("Lines can be changed once the film has been made once; it stops for review before voicing.");
            if (jobFor(film.path)) return tell("The film is being made right now. Stop it in the Jobs panel to change a line.");
            setReview("editing", props.line.id);
          }}
        >
          <Show when={props.line.was && review.showChanges} fallback={props.line.text}>
            <del>{props.line.was}</del> <span class="chg">{props.line.text}</span>
          </Show>{" "}
        </span>
      }
    >
      <span class="lnedit">
        <textarea
          ref={box}
          rows={1}
          aria-label={`Line ${props.line.id}`}
          value={props.line.text}
          disabled={review.busy}
          onInput={size}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void save();
            }
            if (e.key === "Escape") {
              e.stopPropagation();
              setReview("editing", null);
            }
          }}
        />
        <span class="lnbar">
          <span class="faint">Enter to save · Esc to cancel · only this line is voiced again</span>
          <span class="grow" />
          <button type="button" class="tbn pl" onClick={() => setReview("editing", null)}>
            Cancel
          </button>
          <button type="button" class="pbn" disabled={review.busy} onClick={() => void save()}>
            Save line
          </button>
        </span>
      </span>
    </Show>
  );
}

export default function ReviewScript() {
  const d = () => review.data;
  const g = () => d()?.gate;
  const busy = () => !!jobFor(film.path);
  const cur = () => film.scenes[sceneAt(film.playhead)]?.id;
  // The second opinion for this script: read again when the film or its revision changes.
  createEffect(on([() => film.path, () => d()?.reviewed_script_sha256 ?? d()?.draft?.revision], ([path]) => void loadOpinion(path)));
  const panel = () => !!d()?.scenes.length && (secondOpinionOn() || (opinion.path === film.path && (!!opinion.result || !!opinion.job)));
  const approve = () => {
    const s = g()?.state;
    if (busy()) return { label: "Making the film", on: false };
    if (!s || s === "none") return { label: "No script yet", on: false };
    if (g()?.brief_changed) return { label: "Make it from the new brief", on: false };
    if (s === "approved") return { label: "Approved", on: false };
    if (s === "review") return { label: "Approve script", on: true };
    if (s === "draft") return { label: "Approve draft", on: true };
    return { label: g()?.approved_once ? "Approve changes" : "Approve script", on: true };
  };
  const state = () => {
    const s = g();
    if (!s) return "";
    if (s.brief_changed) return "The brief changed after this script was written";
    if (s.state === "review") return "Waiting for your review";
    if (s.state === "draft") return "First draft waiting for your review";
    if (s.state === "approved") return "Approved";
    if (s.state === "open" && s.approved_once) return "Changed since you approved it";
    return s.policy === "stop" ? "Not approved yet" : "Your settings do not stop for script review";
  };
  return (
    <div class="surf rv">
      <div class="rvh">
        <button type="button" class="tbn pl" title="Back to the film (Esc)" onClick={closeReview}>
          <I n="cl" s="s" />
          Back to the film
        </button>
        <h1>Script</h1>
        <Show when={d()}>
          <span class="meta">
            {d()!.words.toLocaleString("en-US")} words · {d()!.estimated ? "about " : ""}
            {spoken(d()!.seconds)} {d()!.draft ? "long" : "spoken"}
          </span>
        </Show>
        <span class="grow" />
        <button type="button" class="tbn" classList={{ pl: !review.showChanges }} aria-pressed={review.showChanges} onClick={() => setReview("showChanges", (v) => !v)}>
          <I n={review.showChanges ? "eye" : "eyeoff"} s="s" />
          Show changes
        </button>
        {/* "Read it to me" (rw-voice line preview) comes with the voice review tools; nothing is shown until it works. */}
        <span style={{ width: "8px" }} />
        <ModeSwitch />
      </div>
      <div class="rvb">
      <div class="doc">
        <Show
          when={d()?.scenes.length}
          fallback={
            <div class="docin">
              <div class="ttl">{film.name}</div>
              <div class="tsub">{review.error ?? (busy() ? "The writer is working on the script." : "There is no script yet. Make the film and it stops here when the script is ready.")}</div>
            </div>
          }
        >
          <div class="docin">
            <div class="ttl">{d()!.title ?? film.name}</div>
            <div class="tsub">
              {d()!.draft ? "First draft" : "Script"} · {d()!.scenes.length} scene{d()!.scenes.length === 1 ? "" : "s"}
              {d()!.changes ? ` · ${d()!.changes} line${d()!.changes === 1 ? "" : "s"} changed since ${d()!.baseline === "approval" ? "you approved it" : "the writer's draft"}` : ""}
              {g()?.provider ? ` · written by ${g()!.provider === "codex" ? "Codex" : "Claude"}` : ""}
              {g()?.tokens ? ` · ${g()!.tokens!.toLocaleString("en-US")} tokens` : ""}
            </div>
            <Show when={d()!.draft}>
              {(dr) => (
                <div class="dft" data-draft>
                  <span data-shape>{dr().shape}</span>
                  <Show when={dr().style}>
                    <span data-style>Look: {dr().style}</span>
                  </Show>
                  <Show when={dr().brand}>
                    <span data-brand>Brand: {dr().brand}</span>
                  </Show>
                </div>
              )}
            </Show>
            <For each={d()!.scenes}>
              {(s, i) => (
                <>
                  <div class="gut">
                    <b class="num" title={s.estimated ? "Estimated from the narrator's pace" : "Measured from the narration"}>
                      {s.estimated ? "≈" : ""}
                      {spoken(s.seconds)}
                    </b>
                    <IB
                      n="playc"
                      class="ply"
                      title={s.rendered ? "Play this scene in the player" : "Not rendered yet"}
                      disabled={!s.rendered}
                      onClick={() => {
                        const sc = film.scenes.find((x) => x.id === s.id);
                        closeReview();
                        if (sc) seek(sc.start);
                      }}
                    />
                  </div>
                  <div class="sct" data-scene={s.id} classList={{ cur: cur() === s.id, fnd: opinion.focus?.scene === s.id && !opinion.focus?.sentence }}>
                    <h3>
                      <span class="faint num">{two(i())}</span>
                      {s.name}
                      <Show when={s.lines.some((l) => l.was)}>
                        <span class="tagc">changed</span>
                      </Show>
                      <Show when={s.timing} fallback={<span class="tpl" data-template={s.template}>{templateName(s.template)}</span>}>
                        <span class="tpl">{s.timing}</span>
                      </Show>
                    </h3>
                    <Show when={s.lines.length || !s.layers?.length}>
                      <p>
                        <For each={s.lines}>{(l) => <Line scene={s} line={l} />}</For>
                      </p>
                    </Show>
                    <Show when={s.layers?.length}>
                      <ul class="lyr" aria-label="On screen">
                        <For each={s.layers}>{(w) => <li>{w}</li>}</For>
                      </ul>
                    </Show>
                  </div>
                  <div />
                </>
              )}
            </For>
          </div>
        </Show>
      </div>
      <Show when={panel()}>
        <SecondOpinion />
      </Show>
      </div>
      <div class="rvf">
        <div class="sum">
          <Show when={d()}>
            <span>
              <I n="clock" s="s" />
              {d()!.estimated ? "About " : ""}
              {spoken(d()!.seconds)} {d()!.draft ? "long" : "spoken"}
            </span>
            <Show when={!d()!.draft}>
              <span>
                {d()!.changes} change{d()!.changes === 1 ? "" : "s"} since {d()!.baseline === "approval" ? "approval" : "the draft"}
              </span>
            </Show>
          </Show>
          <span classList={{ wait: g()?.state === "review" || g()?.state === "draft" }}>
            <Show when={g()?.state === "review" || g()?.state === "draft"}>
              <span class="dot" style={{ background: "var(--hl-line)" }} />
            </Show>
            {state()}
          </span>
        </div>
        <span class="grow" />
        <Show when={g()?.state === "approved" && !busy()}>
          <button type="button" class="tbn big pl" title="Take the approval back; the film stops for review again" onClick={() => void reopenScript()}>
            Reopen for review
          </button>
        </Show>
        <button
          type="button"
          class="tbn big"
          disabled={!d()?.scenes.length}
          data-action="ask-for-changes"
          title={d()?.draft ? "Tell the Director what to change in this draft; the changed draft comes back here for your approval" : undefined}
          onClick={() => {
            const shown = d();
            if (shown?.draft && busy()) return tell("The film is being made right now. Ask for changes once it stops.");
            // A pending first draft (0.3.1): the request is about this film and the draft revision shown here, as clicked.
            if (shown?.draft && shown.gate.state === "draft") askForDraftChanges(shown.path, shown.draft.revision);
            else askForChanges("the script");
          }}
        >
          Ask for changes
        </button>
        <button type="button" class="pbn big" disabled={!approve().on || review.busy} onClick={() => void approveScript()}>
          <I n="check" s="s" />
          {approve().label}
        </button>
      </div>
    </div>
  );
}
