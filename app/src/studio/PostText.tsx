// The Publish dock's post text (0.2): for each selected destination, which parts
// to draft (title, post text, hashtags, SEO tags, chapters, the captions file),
// "Write post text" (rw film post-text, in the film's own writer session), and
// the drafts as editable boxes with the platform's limit and any overflow. The
// review cards and exports use these drafts; nothing is posted from here.
import { For, Show } from "solid-js";
import type { Platform } from "../engine/slice4";
import { clearDrafts, draftFor, editDraft, FIELD_NAMES, fieldsOf, limitOf, post, TITLE_MAX, toggleField, used, writePostText } from "../state/posttext";
import { I } from "../ui/icons";

const n = (x: number) => x.toLocaleString("en-US");

function DraftBox(props: { p: Platform; name: string }) {
  const d = () => draftFor(props.p)!;
  const limit = () => limitOf(props.p);
  // The engine's count of the draft as written, then the live count once it is edited.
  const count = () => (d().text === d().written && limit()?.used != null ? limit()!.used! : used(props.p, d().text));
  const over = () => (limit()?.max != null ? count() - limit()!.max! : 0);
  // X's count is the engine's estimate of X's weighting: say "about".
  const about = () => (limit()?.estimated ? "about " : "");
  const titleOver = () => Array.from(d().title).length - TITLE_MAX;
  const lostCredits = () => d().credits.filter((c) => !d().text.includes(c));
  // The engine's own overflow note stands until the text is edited; then the live count speaks. Its other notes (chapters) always show.
  const engineOver = () => (d().text === d().written ? (post.warnings[props.p] ?? []).find((w) => /limit of/.test(w)) : undefined);
  const notes = () => (post.warnings[props.p] ?? []).filter((w) => !/limit of/.test(w));
  return (
    <div class="ptd" data-draft={props.p}>
      <div class="ptdh">
        <b>{props.name}</b>
        <span class="grow" />
        <span class="faint num" data-count data-limit-from={limit()?.from ?? "none"}>
          {!limit() ? `${n(Array.from(d().text).length)} characters · no limit checked` : limit()!.max == null ? `${about()}${n(count())} ${limit()!.words} · no fixed limit` : `${about()}${n(count())} / ${n(limit()!.max!)} ${limit()!.words}`}
        </span>
      </div>
      <Show when={fieldsOf(props.p).includes("title") || d().title}>
        <input class="pubin" value={d().title} onInput={(e) => editDraft(props.p, { title: e.currentTarget.value })} aria-label={`${props.name} title`} data-field="title" />
        <Show when={titleOver() > 0}>
          <div class="ptover" data-over="title">
            The title is {n(titleOver())} characters over {TITLE_MAX}. Shorten it.
          </div>
        </Show>
      </Show>
      <textarea class="pubin" rows={4} value={d().text} onInput={(e) => editDraft(props.p, { text: e.currentTarget.value })} aria-label={`${props.name} post text`} data-field="text" />
      <Show when={engineOver() || over() > 0}>
        <div class="ptover" data-over="text">
          {engineOver() ?? `Over by ${about()}${n(over())} ${limit()!.words}. Shorten the text, hashtags or chapters; keep the music credits.${props.p === "x" ? " Confirm the count in the X composer." : ""}`}
        </div>
      </Show>
      <For each={notes()}>{(w) => <div class="ptnote" data-warning>{w}</div>}</For>
      <Show when={lostCredits().length}>
        <div class="ptover" data-over="credits">
          The music credits must stay in the post. Put back: {lostCredits().join(" · ")}
        </div>
      </Show>
      <Show when={fieldsOf(props.p).includes("tags") || d().tags}>
        <input class="pubin" value={d().tags} onInput={(e) => editDraft(props.p, { tags: e.currentTarget.value })} aria-label={`${props.name} SEO tags`} data-field="tags" />
        <div class="ptnote">SEO tags are not sent with the upload yet. Copy them into {props.name}'s own page.</div>
      </Show>
      <Show when={d().captions}>
        {(c) => (
          <div class="ptnote" data-captions-file>
            <I n="text" s="xs" /> Captions file: <span class="mono">{c().path.replace(/\//g, "\\")}</span>, checked against the current narration. Uploads do not carry it yet; add it on {props.name}'s own page.
          </div>
        )}
      </Show>
    </div>
  );
}

/** Toggles per destination, the Write action and the drafts. `names` gives each platform's shown name. */
export function PostTextPanel(props: { selected: Platform[]; name: (p: Platform) => string }) {
  const drafted = () => props.selected.filter((p) => draftFor(p));
  return (
    <div class="ptx" data-posttext>
      <div class="ptxh">
        <b>Post text</b>
        <span class="faint">Choose what to draft for each destination. Drafts come from the film's own writer and stay editable here.</span>
      </div>
      <For each={props.selected}>
        {(p) => (
          <div class="ptrow" data-post-dest={p}>
            <span class="ptn">{props.name(p)}</span>
            <span class="ptchips">
              <For each={FIELD_NAMES}>
                {([f, label]) => (
                  <button type="button" class="ptchip" classList={{ on: fieldsOf(p).includes(f) }} aria-pressed={fieldsOf(p).includes(f)} data-field={f} onClick={() => toggleField(p, f)}>
                    {label}
                  </button>
                )}
              </For>
            </span>
          </div>
        )}
      </For>
      <div class="prow">
        <span class="faint" data-post-status>
          {post.busy ? "Writing the post text in the film's writer session…" : post.error ? `${post.error.title}. ${post.error.detail} ${post.error.fix}` : drafted().length ? "Review uses these drafts for each destination's title and text." : "Nothing is posted: drafts fill the boxes below for you to edit."}
        </span>
        <span class="grow" />
        <Show when={drafted().length}>
          <button type="button" class="tbn pl" onClick={clearDrafts}>
            Clear drafts
          </button>
        </Show>
        <button type="button" class="tbn ol" data-action="write-post" disabled={post.busy || !props.selected.length} onClick={() => void writePostText(props.selected)}>
          <Show when={post.busy} fallback={<I n="text" s="s" />}>
            <I n="spin" s="s" />
          </Show>
          Write post text
        </button>
      </div>
      <For each={drafted()}>{(p) => <DraftBox p={p} name={props.name(p)} />}</For>
    </div>
  );
}
