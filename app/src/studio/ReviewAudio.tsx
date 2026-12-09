// Voice review (BRIEF item 4): every narration line with its takes (play
// each), its pace and level against the narrator's targets. Mark a word as
// said wrong: the Recorder opens labelled Pronunciation for that word, and
// with a clip of how it should sound, candidate spellings are ranked against
// it (rw-pronounce rank) and the top three are played and picked by ear; the
// pick is saved in the brand kit's dictionary (rw-pronounce dict add). The
// spellings come from the film's own writer session, when the user asks for
// them (one provider turn); nothing here makes spellings up.
//
// Pick another take: rw-core take_pick with the line's written revision as
// shown; the film uses that take at the next make. When the film engine
// presented the voice for review (StageGate.tsx), the area ends in Approve
// with its revision; a take picked since makes that review out of date.
//
// Not in the engine yet: re-voicing a line for new takes, and the music step.
import { createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";
import { isPreview, mediaUrl, studio, type AudioLine, type MediaRef, type Ranking, type Take } from "../engine";
import { film } from "../state/film";
import { jobFor } from "../state/jobs";
import { closeReview, loadAudio, review } from "../state/review";
import { addParts, startInComposer } from "../state/chat";
import { isOpen, setDock } from "../state/ui";
import { pickTake, playFilm, tell } from "../shell/actions";
import { menuAt } from "../shell/overlay";
import { I, IB } from "../ui/icons";
import { ModeSwitch } from "./Player";
import { recorder, startRecording } from "./recorder-state";
import { GateActions, GateNote } from "./StageGate";

const two = (n: number) => String(n).padStart(2, "0");

/** One player for every take and clip; muted in the browser preview, never two at once. */
const player = typeof Audio !== "undefined" ? new Audio() : null;
const [playingSrc, setPlayingSrc] = createSignal<string | null>(null);
if (player) {
  player.onended = () => setPlayingSrc(null);
  player.onpause = () => setPlayingSrc(null);
}
function play(path: string, modified = 0) {
  if (!player) return;
  const src = mediaUrl({ path, bytes: 0, modified_ms: modified });
  if (playingSrc() === src) {
    player.pause();
    return;
  }
  player.muted = isPreview();
  player.src = src;
  setPlayingSrc(src);
  void player.play().catch(() => setPlayingSrc(null));
}
const isPlaying = (path: string, modified = 0) => playingSrc() === mediaUrl({ path, bytes: 0, modified_ms: modified });

function wave(peaks: number[], color: string): string {
  const n = Math.max(1, peaks.length);
  let s = "";
  for (let k = 0; k < n; k++) {
    const h = Math.max(2, ((peaks[k] ?? 0) / 100) * 16);
    s += `<rect x="${(k * 74) / n + 0.3}" y="${9 - h / 2}" width="${Math.max(0.8, 74 / n - 0.6)}" height="${h}" rx="0.6" fill="${color}"/>`;
  }
  return `<svg class="w" viewBox="0 0 74 18" preserveAspectRatio="none">${s}</svg>`;
}

function TakeChip(props: { line: AudioLine; take: Take; n: number }) {
  return (
    <span class="take" classList={{ on: props.take.picked }} data-seed={props.take.seed} title={`Take ${props.n} · seed ${props.take.seed}${props.take.speech_seconds ? ` · ${props.take.speech_seconds.toFixed(2)} s of speech` : ""}`}>
      <button type="button" class="pl" aria-label={`Play take ${props.n}`} onClick={() => play(props.take.path, props.take.modified_ms)}>
        <I n={isPlaying(props.take.path, props.take.modified_ms) ? "pause" : "play"} s="xs" />
      </button>
      <span innerHTML={wave(props.take.peaks, props.take.picked ? "var(--accent-fill)" : "var(--muted)")} />
      <Show
        when={props.take.picked}
        fallback={
          <button type="button" class="lnk" data-action="use-take" title={`Use take ${props.n} for this line`} disabled={!!jobFor(film.path)} onClick={() => void pickTake(props.line, props.take, props.n)}>
            Use
          </button>
        }
      >
        <I n="check" s="xs" />
      </Show>
    </span>
  );
}

/** "Pick another take": every stored take of the line that is not in use, by number, seed and length. */
function pickMenu(el: Element, line: AudioLine) {
  menuAt(
    el,
    () => [
      { head: `Line ${two(line.n)}: pick another take` },
      ...line.takes.map((t, i) => ({
        label: `Take ${i + 1}`,
        icon: t.picked ? "check" : "voice",
        detail: `seed ${t.seed}${t.speech_seconds ? ` · ${t.speech_seconds.toFixed(2)} s of speech` : ""}${t.picked ? " · in use" : ""}`,
        disabled: t.picked || !!jobFor(film.path),
        run: () => void pickTake(line, t, i + 1),
      })),
      { sep: true },
      { label: "Re-voicing a line for new takes is not built yet", disabled: true },
    ],
    { width: 300 },
  );
}

/** The marked word and its pronunciation work. */
interface Fix {
  line: AudioLine;
  word: string;
  hint: string;
  clip: MediaRef | null;
  candidates: string[];
  ranking: Ranking | null;
  ranking_busy: boolean;
  error: string | null;
  saved: string | null;
  /** The writer session is suggesting spellings. */
  asking: boolean;
  /** Stop was clicked; waiting for the suggestion to end. */
  stopping: boolean;
  /** Who suggested the spellings ("Codex's writer session · gpt-6.1-sol, medium"), or why none came. */
  from: string | null;
  note: string | null;
}
const [fix, setFix] = createSignal<Fix | null>(null);
const patch = (p: Partial<Fix>) => setFix((f) => (f ? { ...f, ...p } : f));

function mark(line: AudioLine, word: string) {
  const w = word.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "");
  if (!w) return;
  setFix({ line, word: w, hint: "", clip: null, candidates: [], ranking: null, ranking_busy: false, error: null, saved: null, asking: false, stopping: false, from: null, note: null });
  if (film.path) addParts(film.path, { kind: "acts", acts: [{ text: `**Marked "${w}"** in scene ${line.scene} · waiting for how it should sound` }] });
}

/**
 * Ask the film's own writer session for spellings (rw-agents pronunciation):
 * one provider turn on the user's subscription, so only on this click. The
 * spellings are exactly the writer's; a film without its writer session, or
 * a signed-out writer, gets none and says so.
 */
async function askWriter() {
  const f = fix();
  if (!f || !film.path || f.asking) return;
  patch({ asking: true, error: null, note: null });
  try {
    const s = await studio.suggest(film.path, f.word);
    if (fix()?.word !== f.word) return;
    const who = s.provider === "claude" ? "Claude" : s.provider === "codex" ? "Codex" : "The writer";
    if (s.status === "done") {
      patch({ candidates: [...new Set([...fix()!.candidates, ...s.candidates])], from: `${who}'s writer session${s.model ? ` · ${s.model}${s.effort ? `, ${s.effort}` : ""}` : ""}` });
      addParts(film.path, { kind: "acts", acts: [{ text: `**${who} suggested ${s.candidates.length} spellings** of "${f.word}" from the film's writer session` }] });
    } else if (s.status === "cancelled") {
      patch({ note: "Stopped. No spellings were added and nothing in the film changed. Ask again, or type your own." });
    } else if (s.status === "needs_sign_in") {
      patch({ note: `Sign in to ${who} to get spellings from the writer (${s.reason === "expired" ? "the sign-in has expired" : s.reason === "subscription_required" ? "the plan does not include it" : "not signed in"}). Or type your own.` });
    } else {
      patch({ note: "This film has no writer session of its own to ask (it was made before the writer kept one, or copied from another film). Type the spellings you want to try." });
    }
  } catch (e) {
    const err = e as { title?: string; detail?: string };
    patch({ error: `${err.title ?? "The writer could not suggest spellings"}. ${err.detail ?? ""}` });
  } finally {
    patch({ asking: false, stopping: false });
  }
}
/**
 * Stop the running suggestion. The host holds the suggestion's own id (the
 * engine admits it a moment after the click), so Stop asks again until it
 * has something to stop, or the suggestion ends by itself. The suggestion
 * then answers "cancelled" through askWriter.
 */
async function stopWriter() {
  const f = fix();
  if (!f || !film.path || !f.asking || f.stopping) return;
  patch({ stopping: true });
  try {
    for (let tries = 0; tries < 25 && fix()?.asking; tries++) {
      if (await studio.stopSuggestion(film.path)) return;
      await new Promise((r) => setTimeout(r, 400));
    }
  } catch (e) {
    const err = e as { title?: string; detail?: string };
    patch({ error: `${err.title ?? "The suggestion could not be stopped"}. ${err.detail ?? ""}`, stopping: false });
  }
}
/** A spelling the user types, added to the ones to rank. */
function addSpelling(text: string) {
  const t = text.trim();
  const f = fix();
  if (!t || !f || f.candidates.some((c) => c.toLowerCase() === t.toLowerCase())) return;
  patch({ candidates: [...f.candidates, t].slice(0, 12), ranking: null });
}

/** Record how it should sound: the Recorder opens with the label Pronunciation for this word. */
function recordWord(word: string) {
  if (!isOpen("recorder")) setDock("recorder", true);
  void startRecording("dock", { label: "pronunciation", word });
}

async function clipMenu(el: Element) {
  const f = fix();
  if (!f || !film.path) return;
  let clips: MediaRef[] = [];
  try {
    clips = await studio.clips(film.path);
  } catch {
    clips = [];
  }
  menuAt(
    el,
    () => [
      { head: "A clip of how it should sound" },
      ...clips.slice(0, 8).map((c) => ({ label: c.path.split("\\").pop() ?? c.path, icon: "mic2", detail: `in the film's recordings · ${Math.max(1, Math.round(c.bytes / 1024))} KB`, run: () => patch({ clip: c, ranking: null }) })),
      ...(clips.length ? [] : [{ label: "No recordings in this film yet", disabled: true }]),
      { sep: true },
      {
        label: "Choose a clip...",
        icon: "folder",
        detail: "Copied into the film's recordings",
        run: async () => {
          try {
            const c = await studio.clipPick(film.path!, f.word);
            if (c) patch({ clip: c, ranking: null });
          } catch (e) {
            tell((e as { title?: string }).title ?? "That clip could not be used.");
          }
        },
      },
    ],
    { width: 330 },
  );
}

async function rank() {
  const f = fix();
  if (!f?.clip || !film.path) return;
  const list = [...new Set([f.hint.trim(), ...f.candidates].filter(Boolean))].slice(0, 10);
  patch({ ranking_busy: true, error: null, ranking: null });
  try {
    patch({ ranking: await studio.rank(film.path, f.word, f.clip.path, list) });
    addParts(film.path, { kind: "acts", acts: [{ text: `**Ranked ${list.length} spellings** of "${f.word}" against your clip` }] });
  } catch (e) {
    const err = e as { title?: string; detail?: string };
    patch({ error: `${err.title ?? "The spellings could not be ranked"}. ${err.detail ?? ""}` });
  } finally {
    patch({ ranking_busy: false });
  }
}

async function pickSpelling(spoken: string, chosen: string | null) {
  const f = fix();
  if (!f || !film.path || !spoken.trim()) return;
  try {
    const n = await studio.pick(film.path, f.word, spoken.trim(), f.clip?.path ?? null, chosen);
    patch({ saved: spoken.trim() });
    addParts(film.path, { kind: "acts", acts: [{ text: `**Saved "${f.word}" as "${spoken.trim()}"** in the brand kit's pronunciations · ${n} word${n === 1 ? "" : "s"} there` }] });
    tell(`Saved in the brand kit's dictionary. Under Dictionary, choose it for this film so the narrator says "${f.word}" as "${spoken.trim()}" the next time the film is made.`);
    await loadAudio();
  } catch (e) {
    const err = e as { title?: string; detail?: string };
    patch({ error: `${err.title ?? "It was not saved"}. ${err.detail ?? ""}` });
  }
}

function FixCard() {
  const f = () => fix()!;
  const picked = () => f().line.takes.find((t) => t.picked);
  const top = () => f().ranking?.candidates.slice(0, 3) ?? [];
  const best = () => top()[0]?.score ?? 0;
  const worst = () => f().ranking?.candidates[f().ranking!.candidates.length - 1]?.score ?? 1;
  /** How close each spelling is next to the others in this run (the scores carry a large floor; see spikes/s11-pronounce). */
  const closeness = (score: number) => Math.round(100 - ((score - best()) / Math.max(0.001, worst() - best())) * 70);
  let own: HTMLInputElement | undefined;
  return (
    <div class="pcard">
      <div class="ph1">
        <I n="sound" s="s" />
        Say how it should sound: <span class="mkw">{f().word}</span>
        <span class="grow">
          scene {f().line.scene} · line {f().line.n}
        </span>
        <IB n="x" title="Close" onClick={() => setFix(null)} />
      </div>
      <div class="src2">
        <span class="lab">As the narrator says it</span>
        <button type="button" class="pl2" disabled={!picked()} onClick={() => picked() && play(picked()!.path, picked()!.modified_ms)}>
          <I n="play" s="xs" />
        </button>
        <span innerHTML={picked() ? wave(picked()!.peaks, "var(--muted)") : ""} />
        <span class="faint">{picked() ? "the line's picked take" : "not voiced yet"}</span>
      </div>
      <div class="src2">
        <span class="lab">Your recording</span>
        <button type="button" class="pl2 hi" disabled={!f().clip} onClick={() => f().clip && play(f().clip!.path, f().clip!.modified_ms)}>
          <I n="play" s="xs" />
        </button>
        <span class="muted ell">
          {f().clip ? (f().clip!.path.split("\\").pop() ?? "") : recorder.state !== "idle" ? "Recording in the Recorder panel…" : "No clip yet: record one, or use a clip you have."}
        </span>
        <span class="row" style={{ gap: "4px" }}>
          <button type="button" class="tbn" onClick={() => recordWord(f().word)}>
            <I n="mic" s="s" />
            Record
          </button>
          <button type="button" class="tbn" onClick={(e) => void clipMenu(e.currentTarget)}>
            <I n="folder" s="s" />
            Use a clip
            <I n="cd" s="xs" />
          </button>
        </span>
      </div>
      <div class="sech2">
        Closest spellings <span>ranked by how the narrator's voice sounds next to your clip</span>
      </div>
      <Show
        when={f().ranking}
        fallback={
          <div class="cands">
            <For each={f().candidates}>
              {(c) => (
                <span class="cchip">
                  {c}
                  <button type="button" aria-label={`Remove ${c}`} onClick={() => patch({ candidates: f().candidates.filter((x) => x !== c) })}>
                    <I n="x" s="xs" />
                  </button>
                </span>
              )}
            </For>
            <span class="addsp">
              <input class="fs" placeholder="add a spelling" aria-label="Add a spelling" onKeyDown={(e) => e.key === "Enter" && (addSpelling(e.currentTarget.value), (e.currentTarget.value = ""))} />
            </span>
            <div class="suggest" data-suggest={f().from ? "done" : f().note ? "none" : "ask"}>
              <Show
                when={f().from}
                fallback={
                  <>
                    <button type="button" class="tbn" data-action="ask-writer" disabled={f().asking} title="One turn of the film's writer session on your own subscription" onClick={() => void askWriter()}>
                      <Show when={f().asking} fallback={<I n="script" s="s" />}>
                        <I n="spin" s="s" />
                      </Show>
                      {f().asking ? "The writer is suggesting spellings…" : "Ask the writer for spellings"}
                    </button>
                    <Show when={f().asking}>
                      <button type="button" class="tbn" data-action="stop-writer" disabled={f().stopping} title="Stop this suggestion; nothing in the film changes" onClick={() => void stopWriter()}>
                        <I n="x" s="s" />
                        {f().stopping ? "Stopping…" : "Stop"}
                      </button>
                    </Show>
                    <span class="faint">{f().note ?? "The film's own writer session suggests six to ten; it uses your subscription once."}</span>
                  </>
                }
              >
                <span class="who">Suggested by {f().from}</span>
              </Show>
            </div>
            <span class="grow" />
            <button type="button" class="pbn" disabled={!f().clip || f().ranking_busy || f().candidates.length < 2} onClick={() => void rank()}>
              <Show when={f().ranking_busy} fallback={<I n="sound" s="s" />}>
                <I n="spin" s="s" />
              </Show>
              {f().ranking_busy ? `Ranking ${f().candidates.length} spellings · about ${Math.round(f().candidates.length * 8 + 6)} s` : `Rank ${f().candidates.length} spellings`}
            </button>
          </div>
        }
      >
        <For each={top()}>
          {(c, i) => (
            <div class="cand" classList={{ top: i() === 0 }}>
              <span class="rk">{i() + 1}</span>
              <span class="sp">
                {c.candidate}
                <small>{c.segmentation === "aligned" ? `${(c.duration_ratio * 100).toFixed(0)}% of your clip's length` : "edges guessed"}</small>
              </span>
              <span class="hint">score {c.score.toFixed(1)} · lower is closer</span>
              <span class="mt">
                <span class="bar">
                  <i style={{ width: `${closeness(c.score)}%` }} />
                </span>
              </span>
              <button type="button" class="pl2" aria-label={`Play ${c.candidate}`} onClick={() => play(c.clip)}>
                <I n={isPlaying(c.clip) ? "pause" : "play"} s="xs" />
              </button>
              <button type="button" class="pickb" onClick={() => void pickSpelling(c.candidate, c.clip)}>
                <Show when={f().saved === c.candidate}>
                  <I n="check" s="xs" />
                </Show>
                Pick
              </button>
            </div>
          )}
        </For>
      </Show>
      <div class="own">
        Or type your own
        <input ref={own} class="fs" placeholder="a spelling" value={f().hint} onInput={(e) => patch({ hint: e.currentTarget.value })} onKeyDown={(e) => e.key === "Enter" && void pickSpelling(e.currentTarget.value, null)} />
        <button type="button" class="tbn" disabled={!f().hint.trim()} onClick={() => void pickSpelling(f().hint, null)}>
          Save it
        </button>
        <span class="grow">{f().saved ? `Saved "${f().word}" as "${f().saved}".` : "Saved to the brand kit with your clip. Nothing is saved until you pick."}</span>
      </div>
      <Show when={f().error}>
        <div class="nferr">
          <I n="quest" s="s" />
          {f().error}
        </div>
      </Show>
    </div>
  );
}

function LineText(props: { line: AudioLine }) {
  const dict = () => new Set((review.audio?.dictionary ?? []).map((d) => d.written.toLowerCase()));
  const parts = () => props.line.text.split(/(\s+)/);
  const clean = (w: string) => w.replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, "");
  return (
    <span class="ltx">
      <For each={parts()}>
        {(w) => (
          <Show when={w.trim()} fallback={w}>
            <span
              class="wd"
              classList={{ pron: dict().has(clean(w).toLowerCase()), mkw: fix()?.line.n === props.line.n && fix()?.word === clean(w) }}
              title="Said wrong? Click the word"
              onClick={() => void mark(props.line, w)}
            >
              {w}
            </span>
          </Show>
        )}
      </For>
    </span>
  );
}

/**
 * Which brand kit dictionary applies. Saving a pronunciation writes the brand
 * kit's file; the film uses a word only when its own setting names that file
 * (rw-core select_pronunciation_dictionary). The choice is the engine's edit,
 * so Undo takes it back, and it takes effect the next time the film is made.
 */
const [dictBusy, setDictBusy] = createSignal(false);
const [dictError, setDictError] = createSignal<string | null>(null);
async function chooseDictionary(path: string | null) {
  if (!film.path || dictBusy()) return;
  setDictBusy(true);
  setDictError(null);
  try {
    await studio.selectDictionary(film.path, path);
    const label = review.audio?.dictionary_options?.find((o) => o.path === path)?.label;
    addParts(film.path, { kind: "acts", acts: [{ text: path ? `**Chose ${label?.toLowerCase() ?? "a dictionary"}** for this film's pronunciations · used the next time it is made` : "**Stopped using a pronunciation dictionary** for this film" }] });
    await loadAudio();
  } catch (e) {
    const err = e as { title?: string; detail?: string };
    setDictError(`${err.title ?? "The dictionary was not chosen"}. ${err.detail ?? ""}`);
  } finally {
    setDictBusy(false);
  }
}
function DictionaryChoice() {
  const a = () => review.audio;
  const using = () => a()?.dictionary_options?.find((o) => o.in_use);
  return (
    <Show when={a()?.lines.length}>
      <div class="dictrow" data-dictionary={using() ? "in-use" : a()?.dictionary_in_use ? "other" : "none"}>
        <span class="lbl">Dictionary</span>
        <span class="state">
          {using()
            ? `This film uses ${using()!.label.toLowerCase()} (${using()!.entries} saved)`
            : a()?.dictionary_in_use
              ? `This film uses a dictionary outside the brand kits: ${a()!.dictionary_in_use}`
              : "This film does not use a pronunciation dictionary yet, so saved pronunciations are not applied"}
        </span>
        <For each={(a()!.dictionary_options ?? []).filter((o) => !o.in_use)}>
          {(o) => (
            <button type="button" class="tbn" data-action="use-dictionary" data-path={o.path} disabled={!o.exists || dictBusy()} title={o.exists ? o.path : "Save a pronunciation here first"} onClick={() => void chooseDictionary(o.path)}>
              Use {o.label.toLowerCase()}
              <span class="faint">{o.exists ? ` · ${o.entries} saved` : " · none saved yet"}</span>
            </button>
          )}
        </For>
        <Show when={a()?.dictionary_in_use}>
          <button type="button" class="tbn" data-action="no-dictionary" disabled={dictBusy()} onClick={() => void chooseDictionary(null)}>
            Use none
          </button>
        </Show>
        <Show when={dictError()}>
          <span class="faint" data-dictionary-error>{dictError()}</span>
        </Show>
      </div>
    </Show>
  );
}

export default function ReviewAudio() {
  const a = () => review.audio;
  // A Recorder clip for the marked word, once captured (rw-record), becomes the reference.
  createEffect(
    on(
      () => recorder.clip,
      (c) => {
        const f = fix();
        if (c && f && c.label === "pronunciation" && c.word === f.word && c.path) patch({ clip: { path: c.path, bytes: c.bytes, modified_ms: Date.now() }, ranking: null });
      },
    ),
  );
  onCleanup(() => player?.pause());
  const voicedLines = () => (a()?.lines ?? []).filter((l) => l.takes.length).length;
  const fast = () => (a()?.lines ?? []).filter((l) => l.wpm != null && Math.abs(l.wpm - (a()?.target_wpm ?? 156)) > 18);
  const askChanges = () => {
    if (!isOpen("director")) setDock("director", true);
    startInComposer(fix() ? `The narrator says "${fix()!.word}" wrong in line ${fix()!.line.n}: ` : "Change the narration: ");
  };
  return (
    <div class="surf rv audio">
      <div class="rvh">
        <button type="button" class="tbn pl" title="Back to the film (Esc)" onClick={closeReview}>
          <I n="cl" s="s" />
          Back to the film
        </button>
        <h1>Voice</h1>
        <Show when={a()}>
          <span class="meta">
            {a()!.lines.length} line{a()!.lines.length === 1 ? "" : "s"}
            {a()!.wpm ? ` · ${a()!.wpm} words a minute` : ""} · target {a()!.target_wpm}
          </span>
        </Show>
        <span class="grow" />
        <button type="button" class="tbn" disabled={!a()?.film} title="Play the made film in the player" onClick={playFilm}>
          <I n="playc" s="s" />
          Play the whole film
        </button>
        <span style={{ width: "8px" }} />
        <ModeSwitch />
      </div>
      <Show
        when={a()?.lines.length}
        fallback={
          <div class="docin">
            <div class="tsub">{review.error ?? (jobFor(film.path) ? "The film is being made; the narration follows the script." : "There is no script yet, so there is nothing to voice.")}</div>
          </div>
        }
      >
        <div class="aud">
          <div class="al hd">
            <span />
            <span>Line · click a word the narrator says wrong</span>
            <span>Take in use</span>
            <span>Another take</span>
            <span>Words a min</span>
            <span>Level</span>
          </div>
          <div class="alist">
            <For each={a()!.lines}>
              {(l) => (
                <>
                  <div class="al" classList={{ on: fix()?.line.n === l.n }}>
                    <span class="n num">{two(l.n)}</span>
                    <LineText line={l} />
                    <span>
                      <Show when={l.takes.find((t) => t.picked) ?? l.takes[0]} fallback={<span class="faint">not voiced</span>}>
                        {(t) => <TakeChip line={l} take={t()} n={l.takes.indexOf(t()) + 1} />}
                      </Show>
                    </span>
                    <span class="takes">
                      <Show when={l.takes.length > 1} fallback={<Show when={l.takes.length}><span class="faint" title="The narrator kept the first take that passed its check">only one take</span></Show>}>
                        <Show when={l.takes.length === 2} fallback={<button type="button" class="pickt" data-action="pick-take" onClick={(e) => pickMenu(e.currentTarget, l)}>Pick another take ({l.takes.length - 1}) <I n="cd" s="xs" /></button>}>
                          {(() => {
                            const other = l.takes.find((t) => !t.picked) ?? l.takes[1];
                            return <TakeChip line={l} take={other} n={l.takes.indexOf(other) + 1} />;
                          })()}
                        </Show>
                      </Show>
                    </span>
                    <span class="num" classList={{ hlv: l.wpm != null && Math.abs(l.wpm - (a()?.target_wpm ?? 156)) > 18 }}>
                      {l.wpm ?? ""}
                    </span>
                    <span class="num muted">{l.takes.find((t) => t.picked)?.level_db != null ? `${l.takes.find((t) => t.picked)!.level_db!.toFixed(1)} dB` : ""}</span>
                  </div>
                  <Show when={fix()?.line.n === l.n}>
                    <Show
                      when={fix()!.clip || fix()!.ranking}
                      fallback={
                        <div class="fix">
                          <I n="quest" s="s" />
                          <span>
                            <b>"{fix()!.word}" is said wrong.</b> Say how it should sound, or use a clip of it.
                          </span>
                          <span class="grow" />
                          <button type="button" class="rec" title={`Record how "${fix()!.word}" should sound`} onClick={() => recordWord(fix()!.word)}>
                            <I n="mic" s="s" />
                          </button>
                          <button type="button" class="tbn" onClick={(e) => void clipMenu(e.currentTarget)}>
                            Use a clip
                            <I n="cd" s="xs" />
                          </button>
                          <input class="fs fixin" placeholder="or type how it sounds" value={fix()!.hint} onInput={(e) => patch({ hint: e.currentTarget.value })} onKeyDown={(e) => e.key === "Enter" && void pickSpelling(e.currentTarget.value, null)} />
                          <button type="button" class="pbn" disabled={!fix()!.hint.trim()} onClick={() => void pickSpelling(fix()!.hint, null)}>
                            Save
                          </button>
                          <IB n="x" title="Unmark" onClick={() => setFix(null)} />
                        </div>
                      }
                    >
                      <FixCard />
                    </Show>
                  </Show>
                </>
              )}
            </For>
          </div>
          <div class="sech">
            Music <span>the engine has no music step yet; Music review (Ctrl+Shift+4) shows the soundtrack it presents</span>
          </div>
        </div>
      </Show>
      <DictionaryChoice />
      <GateNote stage="voice" />
      <div class="rvf">
        <div class="sum">
          <span>
            <I n="check" s="s" />
            {voicedLines()} of {a()?.lines.length ?? 0} lines voiced
          </span>
          <Show when={fix()}>
            <span>
              <I n="quest" s="s" />1 word to fix
            </span>
          </Show>
          <Show when={fast().length}>
            <span>
              {fast().length} line{fast().length === 1 ? "" : "s"} off pace
            </span>
          </Show>
          <span>{a()?.dictionary.length ?? 0} saved pronunciations</span>
        </div>
        <span class="grow" />
        <GateActions stage="voice" onAsk={askChanges} />
      </div>
    </div>
  );
}
