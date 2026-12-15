// The Transcript dock (0.7.0, docs/TIMELINE.md section 6): the words of the
// clip selected in the Edit dock, or of the clip under the playhead, laid
// out as text. The word being played is marked; clicking a word goes there;
// selecting words and pressing Delete cuts them out of the edit (the clip
// becomes pieces that skip them, its sound stays in sync, later clips move
// up). "Remove filler words" and "Remove pauses longer than ..." list what
// would go, to check first. Find looks for a word or phrase.
import { createEffect, createMemo, createSelector, createSignal, For, on, onCleanup, Show } from "solid-js";
import "../styles/transcript.css";
import { film, mmss } from "../state/film";
import { committed, ph, seekEdit, setPh } from "../state/edit";
import {
  applyReview, clipAt, cutRanges, findWords, loadTimeline, loadWords, plural, runOf, secs, setTx, shownWords, startReview, transcriptFocus, tx, undoCut, type Piece,
} from "../state/transcript";
import { I, IB } from "../ui/icons";
import { DockFrame } from "./Docks";

const PAUSES = [0.5, 0.75, 1, 1.5, 2, 3];

/** Timeline time of source time `s` in the run (the piece that plays it). */
function timeOf(run: Piece[], s: number): number | null {
  const p = run.find((x) => s >= x.inn - 1e-6 && s < x.out + 1e-6) ?? run.find((x) => s < x.out);
  return p ? p.at + (Math.max(s, p.inn) - p.inn) / p.speed : null;
}

/**
 * The edit's playhead (timeline time, state/edit.ts), not the film player's: the player follows it
 * while it shows the edit's preview. Before the Edit dock has read the edit there is nothing to clamp
 * against, so the playhead is set as is.
 */
function seekTo(t: number) {
  if (committed()) seekEdit(t);
  else setPh(Math.max(0, t));
}

export function TranscriptDock(props: { width: number }) {
  createEffect(on(() => film.path, (p) => void loadTimeline(p)));

  // The run shown: the focused clip's, else the one under the playhead. Named by its first piece, so
  // playing through the run (or across an earlier cut) keeps the same words on screen.
  const targetId = createMemo(() => {
    const tl = tx.timeline;
    if (!tl) return null;
    const f = transcriptFocus();
    const id = f && runOf(tl, f).length ? f : clipAt(tl, ph());
    return id ? (runOf(tl, id)[0]?.id ?? null) : null;
  });
  const run = createMemo(() => (tx.timeline && targetId() ? runOf(tx.timeline, targetId()!) : []));
  const source = createMemo(() => run()[0]?.source ?? null);
  createEffect(on(source, (s) => s && void loadWords(s)));
  const words = createMemo(() => {
    const s = source();
    const list = s ? tx.words[s] : undefined;
    return list ? shownWords(run(), list) : [];
  });

  // The word being played: the last one started, while it (or a short breath after it) lasts.
  const nowIndex = createMemo(() => {
    const ws = words();
    const t = ph();
    let lo = 0;
    let hi = ws.length - 1;
    let found = -1;
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      if (ws[mid].t <= t + 1e-6) {
        found = mid;
        lo = mid + 1;
      } else hi = mid - 1;
    }
    return found >= 0 && t < ws[found].te + 0.25 ? found : -1;
  });
  const isNow = createSelector(nowIndex);

  // Selection: a span of words, by index.
  const [anchor, setAnchor] = createSignal<number | null>(null);
  const [head, setHead] = createSignal<number | null>(null);
  const sel = createMemo<[number, number] | null>(() => {
    const a = anchor();
    const h = head();
    return a === null || h === null ? null : [Math.min(a, h), Math.max(a, h)];
  });
  const inSel = (i: number) => {
    const s = sel();
    return !!s && i >= s[0] && i <= s[1];
  };
  const clearSel = () => {
    setAnchor(null);
    setHead(null);
  };
  // A new clip or a saved cut: the old indexes mean other words now.
  createEffect(on(words, clearSel, { defer: true }));

  let dragging = false;
  let moved = false;
  const up = () => {
    dragging = false;
  };
  window.addEventListener("mouseup", up);
  onCleanup(() => window.removeEventListener("mouseup", up));

  // Find.
  const [query, setQuery] = createSignal("");
  const [cur, setCur] = createSignal(0);
  const hits = createMemo(() => findWords(words(), query()));
  const hitSet = createMemo(() => new Set(hits().flatMap(([a, b]) => Array.from({ length: b - a + 1 }, (_, k) => a + k))));
  createEffect(on(hits, () => setCur(0), { defer: true }));
  let body: HTMLDivElement | undefined;
  let find: HTMLInputElement | undefined;
  const reveal = (i: number) => body?.querySelector(`[data-i="${i}"]`)?.scrollIntoView({ block: "nearest" });
  const goHit = (k: number) => {
    const h = hits();
    if (!h.length) return;
    const n = ((k % h.length) + h.length) % h.length;
    setCur(n);
    setAnchor(h[n][0]);
    setHead(h[n][1]);
    seekTo(words()[h[n][0]].t);
    reveal(h[n][0]);
  };

  const selected = createMemo(() => {
    const s = sel();
    const ws = words();
    if (!s || !ws[s[0]] || !ws[s[1]]) return null;
    return { n: s[1] - s[0] + 1, s: ws[s[0]].s, e: ws[s[1]].e, seconds: ws[s[1]].te - ws[s[0]].t, first: ws[s[0]].w };
  });
  const cutSelection = async () => {
    const s = selected();
    const id = targetId();
    if (!s || !id) return;
    if (await cutRanges(id, [[s.s, s.e]], s.n === 1 ? `"${s.first}"` : plural(s.n, "word"))) clearSel();
  };

  const onKey = (e: KeyboardEvent) => {
    if (e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement) return;
    const ws = words();
    if (e.key === "Delete" || e.key === "Backspace") {
      if (!sel()) return;
      e.preventDefault();
      e.stopPropagation();
      void cutSelection();
    } else if (e.key === "Escape" && sel()) {
      e.stopPropagation();
      clearSel();
    } else if ((e.key === "f" || e.key === "F") && e.ctrlKey) {
      e.preventDefault();
      e.stopPropagation();
      find?.focus();
    } else if ((e.key === "ArrowLeft" || e.key === "ArrowRight") && ws.length && !e.ctrlKey && !e.altKey) {
      e.preventDefault();
      e.stopPropagation();
      const step = e.key === "ArrowLeft" ? -1 : 1;
      const h = Math.max(0, Math.min(ws.length - 1, (head() ?? (step > 0 ? -1 : ws.length)) + step));
      if (!e.shiftKey || anchor() === null) setAnchor(h);
      setHead(h);
      if (!e.shiftKey) seekTo(ws[h].t);
      reveal(h);
    }
  };

  const [pause, setPause] = createSignal(1);
  const sub = () => {
    const r = run();
    if (!r.length) return "";
    const name = r[0].source.split("/").pop() ?? r[0].source;
    return r.length > 1 ? `${name} · ${r.length} pieces` : name;
  };
  const wordError = () => {
    const s = source();
    return s ? tx.wordErrors[s] : undefined;
  };
  const reviewTotal = () => (tx.review?.items ?? []).filter((g) => g.on).reduce((t, g) => t + (g.e - g.s), 0);
  const reviewOn = () => (tx.review?.items ?? []).filter((g) => g.on).length;

  return (
    <DockFrame id="transcript" sub={sub()} width={props.width} row>
      <div class="tx" data-transcript>
        <div class="txbar">
          <label class="fld txfind" title="Find a word or phrase (Ctrl+F). Enter for the next, Shift+Enter for the one before.">
            <I n="search" s="s" />
            <input
              ref={find}
              type="search"
              placeholder="Find words"
              value={query()}
              disabled={!words().length || !!tx.review}
              onInput={(e) => setQuery(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  goHit(cur() + (e.shiftKey ? -1 : hits().length && sel() ? 1 : 0));
                } else if (e.key === "Escape") {
                  setQuery("");
                  body?.focus();
                }
              }}
              aria-label="Find words"
            />
          </label>
          <Show when={query().trim()}>
            <span class="txcount faint num" data-find-count>
              {hits().length ? `${cur() + 1} of ${hits().length}` : "Not found"}
            </span>
            <IB n="up" title="The one before (Shift+Enter)" onClick={() => goHit(cur() - 1)} disabled={!hits().length} />
            <IB n="down" title="The next (Enter)" onClick={() => goHit(cur() + 1)} disabled={!hits().length} />
          </Show>
        </div>

        <Show
          when={tx.review}
          fallback={
            <div
              ref={body}
              class="txt"
              tabIndex={0}
              onKeyDown={onKey}
              aria-label="The clip's words. Click a word to go there; drag or Shift+click to select; Delete cuts the selection."
            >
              <Show when={film.path} fallback={<div class="aempty faint">Open a film to edit its words.</div>}>
                <Show when={!tx.error} fallback={<Problem title={tx.error!.title} detail={tx.error!.detail} fix={tx.error!.fix} />}>
                  <Show when={!tx.loaded || tx.timeline} fallback={<div class="aempty faint">This film has no edit yet. Start one on the Edit timeline; the words of the clip you select show here.</div>}>
                    <Show when={targetId()} fallback={<div class="aempty faint">{tx.loaded ? "Select a clip on the Edit timeline, or move the playhead onto one, to see its words." : "Reading the edit…"}</div>}>
                      <Show when={!wordError()} fallback={<Problem title={wordError()!.title} detail={wordError()!.detail} fix={wordError()!.fix} />}>
                        <Show when={source() && tx.words[source()!]} fallback={<div class="aempty faint">Reading the words…</div>}>
                          <Show when={words().length} fallback={<div class="aempty faint">No speech was heard in this clip.</div>}>
                            <p class="txp">
                              <For each={words()}>
                                {(w) => (
                                  <>
                                    <Show when={w.cutBefore}>
                                      <span class="txcut" title="An earlier cut joins here" aria-hidden="true" />
                                    </Show>
                                    <Show when={w.gap >= 1}>
                                      <span class="txgap num" title={`A ${secs(w.gap)} pause`}>
                                        {secs(w.gap)}
                                      </span>
                                    </Show>
                                    <span
                                      class="tw"
                                      data-i={w.i}
                                      classList={{ now: isNow(w.i), sel: inSel(w.i), hit: hitSet().has(w.i), cur: !!hits()[cur()] && w.i >= hits()[cur()][0] && w.i <= hits()[cur()][1] }}
                                      title={`${mmss(w.t)} · ${w.w}`}
                                      onMouseDown={(e) => {
                                        if (e.button !== 0) return;
                                        // The text takes focus from the click itself (for Delete), without a keyboard focus ring.
                                        dragging = true;
                                        moved = false;
                                        if (e.shiftKey && anchor() !== null) setHead(w.i);
                                        else {
                                          setAnchor(w.i);
                                          setHead(w.i);
                                        }
                                      }}
                                      onMouseEnter={() => {
                                        if (!dragging) return;
                                        moved = true;
                                        setHead(w.i);
                                      }}
                                      onMouseUp={(e) => {
                                        if (!moved && !e.shiftKey) seekTo(w.t);
                                      }}
                                    >
                                      {w.w}
                                    </span>
                                    <span class="tsp" classList={{ sel: inSel(w.i) && inSel(w.i + 1) }}>
                                      {" "}
                                    </span>
                                  </>
                                )}
                              </For>
                            </p>
                          </Show>
                        </Show>
                      </Show>
                    </Show>
                  </Show>
                </Show>
              </Show>
            </div>
          }
        >
          <div class="txt txrev" data-review={tx.review!.kind}>
            <div class="txrevh">
              {tx.review!.items.length
                ? tx.review!.kind === "filler"
                  ? `${plural(tx.review!.items.length, "filler word")} found. Untick any to keep.`
                  : `${plural(tx.review!.items.length, "pause")} longer than ${tx.review!.threshold} s, each shortened to 0.3 s. Untick any to keep.`
                : tx.review!.kind === "filler"
                  ? "No filler words found: um, uh, er, ah, and \"you know\" or \"I mean\" said on their own."
                  : `No pauses longer than ${tx.review!.threshold} s.`}
            </div>
            <For each={tx.review!.items}>
              {(g, k) => (
                <label class="txri" data-suggestion={k()}>
                  <input type="checkbox" checked={g.on} onChange={(e) => setTx("review", "items", k(), "on", e.currentTarget.checked)} />
                  <button
                    type="button"
                    class="t0 num lnk"
                    title="Go there"
                    onClick={(e) => {
                      e.preventDefault();
                      const t = timeOf(run(), g.s);
                      if (t !== null) seekTo(t);
                    }}
                  >
                    {mmss(timeOf(run(), g.s) ?? 0)}
                  </button>
                  <span class="ell">
                    <span class="faint">{g.before ? `…${g.before} ` : ""}</span>
                    <span class="txgo" classList={{ keep: !g.on }}>
                      {g.text}
                    </span>
                    <span class="faint">{g.after ? ` ${g.after}…` : ""}</span>
                  </span>
                </label>
              )}
            </For>
          </div>
        </Show>

        <Show when={tx.cutError}>
          <div class="txmsg" data-cut-error>
            <Problem title={tx.cutError!.title} detail={tx.cutError!.detail} fix={tx.cutError!.fix} />
          </div>
        </Show>
        <Show when={tx.notice && !tx.cutError}>
          <div class="txmsg txnote" data-cut-notice>
            <I n="check" s="s" />
            {/* Wraps: the notice can carry the engine's words about an edit it couldn't keep (0.8.2), said whole. */}
            <span class="grow">{tx.notice}</span>
            <Show when={tx.canUndo}>
              <button type="button" class="tbn sm" disabled={tx.busy} onClick={() => void undoCut()}>
                <I n="undo" s="s" />
                Undo
              </button>
            </Show>
          </div>
        </Show>

        <div class="txfoot">
          <Show
            when={tx.review}
            fallback={
              <>
                <button type="button" class="tbn sm std" disabled={!words().length || tx.busy} onClick={() => void startReview("filler", run(), words(), pause())} data-remove-filler title="Find words like um and uh in what is said, then choose which ones to cut">
                  Remove filler words
                </button>
                <span class="txpause">
                  <button type="button" class="tbn sm std" disabled={!words().length || tx.busy} onClick={() => void startReview("silence", run(), words(), pause())} data-remove-pauses title="Find the silences longer than the time beside this, then choose which ones to cut">
                    Remove pauses longer than
                  </button>
                  <select value={String(pause())} onChange={(e) => setPause(Number(e.currentTarget.value))} aria-label="Pause length" title="How long a silence must be to count as a pause" disabled={tx.busy}>
                    <For each={PAUSES}>{(p) => <option value={String(p)}>{`${p} s`}</option>}</For>
                  </select>
                </span>
                <span class="grow" />
                <Show when={selected()}>
                  <span class="txselgrp">
                    <span class="faint num txselinfo" data-selection>
                      {plural(selected()!.n, "word")} · {secs(selected()!.seconds)}
                    </span>
                    <button type="button" class="pbn sm" disabled={tx.busy} title="Cut the selected words (Delete)" onClick={() => void cutSelection()} data-cut>
                      <I n={tx.busy ? "spin" : "cut"} s="s" />
                      Cut
                    </button>
                  </span>
                </Show>
              </>
            }
          >
            <span class="faint num">{reviewOn() ? `${plural(reviewOn(), tx.review!.kind === "filler" ? "word" : "pause")} · ${secs(reviewTotal())} shorter` : "Nothing ticked"}</span>
            <span class="grow" />
            <button type="button" class="tbn sm std" disabled={tx.busy} onClick={() => setTx("review", null)}>
              Cancel
            </button>
            <button type="button" class="pbn sm" disabled={tx.busy || !reviewOn() || !targetId()} onClick={() => void applyReview(targetId()!)} data-apply-review>
              <I n={tx.busy ? "spin" : "cut"} s="s" />
              Remove {reviewOn() || ""}
            </button>
          </Show>
        </div>
      </div>
    </DockFrame>
  );
}

function Problem(props: { title: string; detail: string; fix: string }) {
  return (
    <div class="snote" data-transcript-problem>
      <I n="alert" s="s" />
      <span>
        <b>{props.title}.</b> {props.detail} {props.fix}
      </span>
    </div>
  );
}
