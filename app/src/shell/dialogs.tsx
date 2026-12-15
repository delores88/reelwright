// The app's dialogs: New film (a name, a project and the brief, BRIEF item
// 6), Review settings (BRIEF item 4), a name for Rename / Duplicate / Make a
// Short, the confirmation before Delete (the Recycle Bin), and Settings with
// Claude Code, the Library location and Updates. The Claude Code step and
// Send a report are in onboarding.tsx and report.tsx, mounted here too. Each is a modal over the window with a
// scrim, closed by Escape or Cancel.
import { createSignal, For, onCleanup, onMount, Show, type JSX } from "solid-js";
import { createStore } from "solid-js/store";
import type { Review, StageId } from "../engine";
import { FORMATS, type AspectRatio } from "../engine/film02";
import { film } from "../state/film";
import { lib } from "../state/library";
import { bothSignedIn, nameOf, otherOf } from "../state/opinion";
import { setUi, ui } from "../state/ui";
import { act, autoCheck, nextStep, receiptText, setAutoCheck, update, updateNote } from "../state/updates";
import { I, IB } from "../ui/icons";
import { ClaudeCodePanel, OnboardingHost } from "./onboarding";
import { ReportHost } from "./report";
import { SoundHost } from "../studio/Sound";
import { RecoverHost } from "../studio/CaptureRecover";
import { ExportSheet, exportOpen } from "../studio/ExportSheet";
import { GettingStarted, startOpen } from "./GettingStarted";
import "../styles/start.css";
import { ShortDialog } from "./ShortDialog";
import {
  chooseLocation,
  confirm,
  createFilm,
  location,
  newFilmIn,
  newFilmOpen,
  prompt,
  reviewSettingsOpen,
  scriptProvider,
  setConfirm,
  setNewFilmOpen,
  setPrompt,
  setReviewSettingsOpen,
  setSettingsOpen,
  settingsOpen,
  shortFor,
  shortRoot,
} from "./actions";

/** `closeDisabled`: the dialog can't be closed now (its action is going ahead), so its × shows it can't be pressed. */
export function Modal(props: { title: string; sub?: string; width: number; onClose: () => void; closeDisabled?: boolean; children: JSX.Element; foot: JSX.Element }) {
  const key = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      props.onClose();
    }
  };
  onMount(() => window.addEventListener("keydown", key, true));
  onCleanup(() => window.removeEventListener("keydown", key, true));
  return (
    <>
      <div class="dscrim fixed" onMouseDown={props.onClose} />
      <div class="dlg fixed" role="dialog" aria-modal="true" aria-label={props.title} style={{ width: `${props.width}px` }}>
        <div class="dt">
          {props.title}
          <Show when={props.sub}>
            <span>· {props.sub}</span>
          </Show>
          <span class="grow" />
          <IB n="x" title={props.closeDisabled ? "Closes by itself when this is done" : "Close (Esc)"} disabled={props.closeDisabled} onClick={props.onClose} />
        </div>
        <div class="dbd">{props.children}</div>
        <div class="dft">{props.foot}</div>
      </div>
    </>
  );
}

/** The way New film offered last (Edit my footage, or Let AI write it). */
const WAY_KEY = "reelwright.newfilm.way";
const today = () => `Untitled film ${new Date().toLocaleDateString("en-US", { month: "short", day: "numeric" })}`;

/** The Project choice that makes a new project for the film (every film is in a project, 0.9.2). */
const NEW_PROJECT = "+new";

function NewFilm() {
  // The film goes into the open project: the one the project panel's + was pressed in, the Library's project, or the
  // open film's. With none of those, into a new project named after the film, which the user can name or change.
  const live = (lib.data?.projects ?? []).filter((p) => !p.archived);
  const openFilmProject = film.path ? (lib.data?.films.find((f) => f.path === film.path)?.project ?? null) : null;
  const scoped = [newFilmIn(), ui.view === "library" && lib.scope.kind === "project" ? lib.scope.id : null, ui.view !== "library" ? openFilmProject : null].find((id) => id && live.some((p) => p.id === id)) ?? NEW_PROJECT;
  const [name, setName] = createSignal(today());
  const [project, setProject] = createSignal<string>(scoped);
  // The new project's name follows the film's until the user types one.
  const [ownName, setOwnName] = createSignal<string | null>(null);
  const newName = () => ownName() ?? name().trim();
  const folder = () => (project() === NEW_PROJECT ? newName() : project());
  const [brief, setBrief] = createSignal("");
  const [shape, setShape] = createSignal<AspectRatio>("16:9");
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  let briefBox: HTMLTextAreaElement | undefined;
  onMount(() => queueMicrotask(() => (way() === "ai" ? briefBox?.focus() : document.querySelector<HTMLElement>(".nfway [aria-checked=true]")?.focus())));
  // Two ways to start (0.9.0): edit your own footage, or let the AI write the film from a brief.
  const [way, setWay] = createSignal<"footage" | "ai">(localStorage.getItem(WAY_KEY) === "ai" ? "ai" : "footage");
  const pickWay = (w: "footage" | "ai") => {
    setWay(w);
    localStorage.setItem(WAY_KEY, w);
    if (w === "ai") queueMicrotask(() => briefBox?.focus());
  };
  const go = async (start: boolean, then?: "media") => {
    setBusy(true);
    const fresh = project() === NEW_PROJECT;
    setError(await createFilm(name().trim(), fresh ? null : project(), way() === "ai" ? brief() : "", start, shape(), then, fresh ? newName() || null : null));
    setBusy(false);
  };
  const who = () => (scriptProvider() === "codex" ? "Codex" : "Claude");
  // While the film is made and opened the dialog stays: it closes by itself on the new film.
  const close = () => !busy() && setNewFilmOpen(false);
  return (
    <Modal
      title="New film"
      width={600}
      onClose={close}
      closeDisabled={busy()}
      foot={
        <>
          <span class="nfm">
            <I n="shield" s="s" />
            Script by {who()}
            {ui.secondOpinion && bothSignedIn() ? `, second opinion from ${nameOf(otherOf(scriptProvider()))}` : ""} · {ui.reviewScript === "stop" ? "stops for your review before voicing" : ui.reviewScript === "notify" ? "tells you and keeps going" : "no script review"}
            {ui.reviews.cut === "stop" ? ", and before the film is done" : ""}
          </span>
          <span class="grow" />
          <button type="button" class="tbn big pl" disabled={busy()} title="Close this without making a film (Esc)" onClick={close}>
            Cancel
          </button>
          <button type="button" class="tbn big" disabled={busy() || !name().trim()} title="The film's folder, with nothing in it yet: add media or write the brief later" onClick={() => void go(false)}>
            Make an empty film
          </button>
          <Show
            when={way() === "ai"}
            fallback={
              <button type="button" class="pbn big" disabled={busy() || !name().trim()} title={name().trim() ? "Make the film's folder, then pick the videos, pictures and sound to put in it" : "Give the film a name first"} onClick={() => void go(false, "media")}>
                <I n="plus" s="s" />
                Make it and add media…
              </button>
            }
          >
            <button type="button" class="pbn big" disabled={busy() || !name().trim() || !brief().trim()} title={brief().trim() ? "The AI writes the script from the brief, then the film is made (Ctrl+Enter)" : "Say what the film is for first"} onClick={() => void go(true)}>
              <I n="playc" s="s" />
              Make the film
            </button>
          </Show>
        </>
      }
    >
      <div class="nfway" role="radiogroup" aria-label="How to start">
        <button type="button" role="radio" aria-checked={way() === "footage"} classList={{ on: way() === "footage" }} data-way="footage" title="Start from your own videos, pictures and sound" onClick={() => pickWay("footage")}>
          <I n="video" />
          <b>Edit my footage</b>
          <small>Pick your videos, pictures and sound: they go on the Edit timeline. The AI can help you edit.</small>
        </button>
        <button type="button" role="radio" aria-checked={way() === "ai"} classList={{ on: way() === "ai" }} data-way="ai" title="Start from a few words: the AI writes the script and makes the film" onClick={() => pickWay("ai")}>
          <I n="script" />
          <b>Let AI write it</b>
          <small>Say what the film is for: the AI writes the script, then voices and makes the film.</small>
        </button>
      </div>
      <div class="nfrow">
        <label class="nfl">
          <span>Name</span>
          <input class="nfi" value={name()} onInput={(e) => setName(e.currentTarget.value)} aria-label="Film name" spellcheck={false} />
        </label>
        <label class="nfl">
          <span>Project</span>
          <select class="nfi" value={project()} onChange={(e) => setProject(e.currentTarget.value)} aria-label="Project" title="The project this film is filed under in the Library">
            <For each={live}>{(p) => <option value={p.id}>{p.name}</option>}</For>
            <option value={NEW_PROJECT}>New project…</option>
          </select>
        </label>
        <label class="nfl">
          <span>Shape</span>
          <select class="nfi" value={shape()} onChange={(e) => setShape(e.currentTarget.value as AspectRatio)} aria-label="Shape" title="The film's frame: wide for YouTube, tall for phones, square" data-new-shape>
            <For each={FORMATS}>{(f) => <option value={f.ratio}>{`${f.name} · ${f.width}×${f.height}`}</option>}</For>
          </select>
        </label>
      </div>
      <Show when={project() === NEW_PROJECT}>
        <label class="nfl nfnp">
          <span>New project's name</span>
          <input class="nfi" value={newName()} onInput={(e) => setOwnName(e.currentTarget.value)} aria-label="New project's name" spellcheck={false} placeholder="The film's name" />
        </label>
      </Show>
      <Show when={way() === "ai"}>
      <label class="nfl">
        <span>Brief: what the film is for, who watches it, and what it should say</span>
        <textarea
          ref={briefBox}
          class="nfi nfb"
          value={brief()}
          onInput={(e) => setBrief(e.currentTarget.value)}
          aria-label="Brief"
          placeholder="A 60-second film for store managers on why the busiest shop runs out first. Three scenes: a title, one statement, a close."
          onKeyDown={(e) => {
            if (e.key === "Enter" && e.ctrlKey) {
              e.preventDefault();
              if (name().trim() && brief().trim()) void go(true);
            }
          }}
        />
      </label>
      <div class="faint nfh">
        Saved as brief.md in {shortRoot()}\{folder() ? `${folder()}\\` : ""}
        {name().trim() || "…"}. {brief().trim() ? "Ctrl+Enter makes the film." : "Say what the film is for, then Make the film."}
      </div>
      </Show>
      <Show when={way() === "footage"}>
        <div class="faint nfh" data-way-note>
          Made in {shortRoot()}\{folder() ? `${folder()}\\` : ""}
          {name().trim() || "…"}. The picker opens next; you can add more any time with File &gt; Add media (Ctrl+I) or by dropping files on the window.
        </div>
      </Show>
      <Show when={error()}>
        <div class="nferr">
          <I n="quest" s="s" />
          {error()}
        </div>
      </Show>
    </Modal>
  );
}

const STEPS: { id: "script" | StageId; name: string; d: string }[] = [
  { id: "script", name: "Script", d: "Words, numbers and their sources, before anything is voiced" },
  { id: "storyboard", name: "Storyboard", d: "One card a scene, before the narrator starts" },
  { id: "voice", name: "Voice", d: "Every line's narration and its takes, before the music" },
  { id: "music", name: "Music", d: "The soundtrack under the narration, before rendering" },
  { id: "cut", name: "Cut", d: "The finished film, before it is done" },
];
const CHOICES: [Review, string][] = [
  ["stop", "Stop for my review"],
  ["notify", "Tell me and keep going"],
  ["skip", "Skip"],
];
type Choices = Record<"script" | StageId, Review>;
const PRESETS: { name: string; d: string; set: Choices }[] = [
  { name: "Review everything", d: "Stop at all five steps", set: { script: "stop", storyboard: "stop", voice: "stop", music: "stop", cut: "stop" } },
  { name: "Script and final cut only", d: "The default: stop twice", set: { script: "stop", storyboard: "skip", voice: "skip", music: "skip", cut: "stop" } },
  { name: "Just make it", d: "No stops, tell me at the end", set: { script: "skip", storyboard: "skip", voice: "skip", music: "skip", cut: "notify" } },
];
/** What picking each choice does, for its tooltip. */
const CHOICE_TIP: Record<Review, (step: string) => string> = {
  stop: (s) => `The film waits at the ${s} step until you look at it and say go on`,
  notify: (s) => `You hear when the ${s} step is ready; the film goes on without waiting`,
  skip: (s) => `The ${s} step goes on by itself, with no stop and no note`,
};

function ReviewSettings() {
  const [choices, setChoices] = createStore<Choices>({ script: ui.reviewScript, ...ui.reviews });
  const [second, setSecond] = createSignal(ui.secondOpinion);
  const writer = () => scriptProvider();
  const other = () => otherOf(writer());
  const preset = () => PRESETS.findIndex((p) => STEPS.every((st) => p.set[st.id] === choices[st.id]));
  const stops = () => STEPS.filter((st) => choices[st.id] === "stop").length;
  const save = () => {
    setUi("reviewScript", choices.script);
    setUi("secondOpinion", second());
    setUi("reviews", { storyboard: choices.storyboard, voice: choices.voice, music: choices.music, cut: choices.cut });
    setReviewSettingsOpen(false);
  };
  return (
    <Modal
      title="Review settings"
      sub="every film you make on this computer"
      width={940}
      onClose={() => setReviewSettingsOpen(false)}
      foot={
        <>
          <span>
            With these settings: <b style={{ color: "var(--text)" }}>{stops() === 0 ? "no stops" : `${stops()} stop${stops() === 1 ? "" : "s"}`}</b> while a film is made. The film engine stops, tells you or skips at each step.
          </span>
          <span class="grow" />
          <button type="button" class="tbn big pl" title="Close this and keep the review settings as they were (Esc)" onClick={() => setReviewSettingsOpen(false)}>
            Cancel
          </button>
          <button type="button" class="pbn big" title="Keep these review settings for the films made from now on" onClick={save}>
            Save
          </button>
        </>
      }
    >
      <div class="seg3 lg" role="radiogroup" aria-label="Presets">
        <For each={PRESETS}>
          {(p, i) => (
            <span classList={{ on: preset() === i() }} role="radio" aria-checked={preset() === i()} title={`Sets every step below at once: ${p.d.toLowerCase()}`} onClick={() => setChoices({ ...p.set })}>
              {p.name}
              <small>{p.d}</small>
            </span>
          )}
        </For>
      </div>
      <div class="stph">
        <span>Step</span>
        <span>When it is ready</span>
        <span>Have a second AI check it first</span>
      </div>
      <For each={STEPS}>
        {(st) => (
          <div class="stp" data-step={st.id}>
            <div>
              <h4>{st.name}</h4>
              <small>{st.d}</small>
            </div>
            <div class="seg3" role="radiogroup" aria-label={`${st.name}: when it is ready`}>
              <For each={CHOICES}>
                {([id, label]) => (
                  <span role="radio" data-choice={id} aria-checked={choices[st.id] === id} classList={{ on: choices[st.id] === id }} title={CHOICE_TIP[id](st.name.toLowerCase())} onClick={() => setChoices(st.id, id)}>
                    {label}
                  </span>
                )}
              </For>
            </div>
            <Show
              when={st.id === "script"}
              fallback={
                <div class="chk off" title="A second AI check for this step is not built yet; the script's is">
                  <span class="swt" />
                  <span>Not built yet</span>
                </div>
              }
            >
              <Show
                when={bothSignedIn()}
                fallback={
                  <div class="chk na" data-second-opinion="unavailable">
                    <span class="swt" />
                    <span>Needs Claude and Codex both signed in. One is enough to make films.</span>
                  </div>
                }
              >
                <label class="chk live" data-second-opinion={second() ? "on" : "off"}>
                  <span class="swt" classList={{ on: second() }} role="switch" aria-checked={second()} aria-label={`Second opinion from ${nameOf(other())}`} title={`Turn on or off: ${nameOf(other())} also checks each script, on your ${nameOf(other())} usage`} tabIndex={0} onClick={() => setSecond((v) => !v)} onKeyDown={(e) => (e.key === " " || e.key === "Enter") && (e.preventDefault(), setSecond((v) => !v))} />
                  <span>
                    Second opinion from {nameOf(other())}
                    <small>Uses your {nameOf(other())} subscription's usage on each script</small>
                  </span>
                </label>
              </Show>
            </Show>
          </div>
        )}
      </For>
      <div class="row muted" style={{ gap: "8px", "font-size": "12px", padding: "0 2px" }}>
        <I n="bolt" s="s" />
        Only the script step spends AI usage (and its second opinion, when on, spends the other provider's); the other steps run on this computer. A stop waits for your Approve in that step's review; "Tell me" puts a card in the chat and carries on.
      </div>
    </Modal>
  );
}

/** A name: Rename, Duplicate as a new film, Make a Short. */
function NameDialog() {
  const p = prompt()!;
  const [value, setValue] = createSignal(p.value);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  let box: HTMLInputElement | undefined;
  onMount(() =>
    queueMicrotask(() => {
      box?.focus();
      box?.select();
    }),
  );
  const go = async () => {
    if (!value().trim() || busy()) return;
    setBusy(true);
    const err = await p.run(value().trim());
    setBusy(false);
    if (err) setError(err);
    else setPrompt(null);
  };
  return (
    <Modal
      title={p.title}
      width={440}
      onClose={() => setPrompt(null)}
      foot={
        <>
          <span class="grow" />
          <button type="button" class="tbn big pl" title="Close this and change nothing (Esc)" onClick={() => setPrompt(null)}>
            Cancel
          </button>
          <button type="button" class="pbn big" disabled={busy() || !value().trim()} title="Go ahead with what is typed above (Enter)" onClick={() => void go()}>
            {p.ok}
          </button>
        </>
      }
    >
      <label class="nfl">
        <span>{p.label}</span>
        <input
          ref={box}
          class="nfi"
          value={value()}
          aria-label="Name"
          spellcheck={false}
          onInput={(e) => setValue(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              void go();
            }
          }}
        />
      </label>
      <Show when={error()}>
        <div class="nferr">
          <I n="quest" s="s" />
          {error()}
        </div>
      </Show>
    </Modal>
  );
}

/** The app's own confirmation (Delete goes to the Recycle Bin). */
function ConfirmDialog() {
  const c = confirm()!;
  const [busy, setBusy] = createSignal(false);
  // Once the affirmative button is pressed the action goes ahead (it may wait for the film's other work first,
  // as a Remove behind a long read of the assets does): Keep it can't close the dialog then, or it would say
  // "kept" over something that still happens.
  const go = async () => {
    setBusy(true);
    try {
      await c.run();
    } finally {
      setBusy(false);
      setConfirm(null);
    }
  };
  // Esc and the × never stop a running action: only the button that says what it stops does.
  const keep = () => {
    if (busy()) return;
    c.cancel?.();
    setConfirm(null);
  };
  const [stopping, setStopping] = createSignal(false);
  const stoppable = () => busy() && !!c.stop;
  const stop = () => {
    if (!c.stop || stopping()) return;
    setStopping(true);
    c.stop.run();
  };
  return (
    <Modal
      title={c.title}
      width={440}
      onClose={keep}
      closeDisabled={busy()}
      foot={
        <>
          <span class="grow" />
          <button
            type="button"
            class="tbn big pl"
            data-confirm-keep
            disabled={busy() && (!c.stop || stopping())}
            title={stoppable() ? c.stop!.note : "Close this and change nothing (Esc)"}
            onClick={() => (busy() ? stop() : keep())}
          >
            {stopping() ? "Stopping…" : stoppable() ? c.stop!.label : "Keep it"}
          </button>
          <button type="button" class="pbn big" disabled={busy()} title="Go ahead with what the words above describe" onClick={() => void go()}>
            <I n="trash" s="s" />
            {busy() ? (c.working ?? "Working…") : c.ok}
          </button>
        </>
      }
    >
      <div class="cfm">
        <span class="cfi">
          <I n="trash" />
        </span>
        <div>
          <p>{c.text}</p>
          <Show when={c.detail}>
            <p class="muted">{c.detail}</p>
          </Show>
          <Show when={stoppable()}>
            <p class="muted" data-confirm-stop>
              {stopping() ? c.stop!.stopping : c.stop!.note}
            </p>
          </Show>
        </div>
      </div>
    </Modal>
  );
}

/** Settings > Updates (docs/UPDATER.md): the native updater's state and its one next step. */
function UpdatesSection() {
  const [confirming, setConfirming] = createSignal(false);
  const step = () => nextStep();
  const pct = () => {
    const total = update.total_bytes ?? 0;
    return total ? Math.min(100, Math.floor(((update.progress_bytes ?? 0) / total) * 100)) : 0;
  };
  const mb = (n: number | null | undefined) => ((n ?? 0) / 1e6).toFixed(1);
  const expires = () => (update.expires_at ? new Date(update.expires_at).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" }) : null);
  const checked = () => (update.checked_at ? new Date(update.checked_at).toLocaleString("en-US", { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }) : null);
  const run = () => {
    const s = step();
    if (!s) return;
    if (s.action === "install") setConfirming(true);
    else void act(s.action);
  };
  return (
    <div class="sset upd" data-update-status={update.status}>
      <h4>Updates</h4>
      <p class="muted">
        Reelwright {update.current_version || ""}
        <Show when={update.available_version}>
          {(v) => <> · {v()} available</>}
        </Show>
        <Show when={update.status === "current" && checked()}>{(c) => <> · up to date, checked {c()}</>}</Show>
        <Show when={update.status === "unverifiable" && update.unverifiable_version}>{(v) => <> · {v()} on the DeloresAI Marketplace</>}</Show>
      </p>
      <div class="updrow" classList={{ warn: !update.ok || update.status === "unverifiable" }}>
        <I n={!update.ok || update.status === "unverifiable" ? "alert" : update.status === "current" ? "checkc" : "download"} s="s" />
        <span class="grow">{update.message || "Check for an approved Reelwright update."}</span>
        <Show when={step()}>
          {(s) => (
            <button type="button" class={s().action === "check" ? "tbn ol" : "pbn"} disabled={update.busy || confirming()} title={s().action === "check" ? "Look for a newer approved Reelwright now" : "Go on with this update step"} onClick={run}>
              {s().label}
            </button>
          )}
        </Show>
      </div>
      <Show when={update.setup_guard}>
        {(g) => (
          <div class="updguard" role="status" data-guard={g().state}>
            <p>{g().message}</p>
            <Show when={g().can_continue}>
              <div class="row">
                <span class="grow" />
                <button type="button" class="tbn" disabled={update.busy} title="Go on with the update even so" onClick={() => void act("continue")}>
                  Continue anyway
                </button>
              </div>
            </Show>
          </div>
        )}
      </Show>
      <Show when={update.status === "awaiting_approval" && update.verification_code}>
        <div class="updcode">
          <div>
            <small class="muted">Code to compare on the approval page</small>
            <code>{update.verification_code}</code>
          </div>
          <span class="grow" />
          <Show when={expires()}>{(t) => <span class="faint">Expires at {t()}</span>}</Show>
          <button type="button" class="tbn ol" title="Open the approval page in your browser, where you compare this code" onClick={() => void act("open")}>
            Open browser
          </button>
        </div>
      </Show>
      <Show when={update.status === "downloading"}>
        <div class="updprog">
          <span class="bar">
            <i style={{ width: `${pct()}%` }} />
          </span>
          <span class="faint">
            {mb(update.progress_bytes)} of {mb(update.total_bytes)} MB
          </span>
        </div>
      </Show>
      <Show when={confirming()}>
        <div class="updconfirm" role="alertdialog" aria-label="Install the update">
          <p>
            Reelwright closes and Windows setup opens. Setup replaces Reelwright's programs only; it is not meant to touch your films, the components it downloaded, your settings or
            your accounts. Reelwright is asked to open again when setup finishes.
          </p>
          <p class="muted">
            Running work must finish first: a film being made, a Director message, a publish upload or export, a Library move, copy or delete, a recording or a render-helper action.
            If an outside Claude or Codex session uses Reelwright's tools, disconnect it (or close that session) first.
          </p>
          <div class="row">
            <span class="grow" />
            <button type="button" class="tbn" title="Keep using this version; you can install the update later" onClick={() => setConfirming(false)}>
              Not now
            </button>
            <button
              type="button"
              class="pbn"
              title="Close Reelwright and run Windows setup for the new version"
              onClick={() => {
                setConfirming(false);
                void act("install");
              }}
            >
              Install update
            </button>
          </div>
        </div>
      </Show>
      <Show when={updateNote()}>{(n) => <p class="faint">{n()}</p>}</Show>
      <Show when={receiptText(update.last_update, update.current_version)}>{(r) => <p class="faint" data-last-update>{r()}</p>}</Show>
      <Show when={update.receipt_note}>{(n) => <p class="faint updnote">{n()}</p>}</Show>
      <label class="updauto">
        <span class="swt" classList={{ on: autoCheck() }} />
        <input type="checkbox" checked={autoCheck()} onChange={(e) => void setAutoCheck(e.currentTarget.checked)} />
        <span>
          <b>Check for updates automatically</b>
          <small class="muted">
            When Reelwright starts and once a day, it asks deloresai.com whether a newer release exists. It sends no account, file or usage information. Nothing downloads or
            installs until you approve it in your browser and choose Install.
          </small>
        </span>
      </label>
    </div>
  );
}

/** Settings > Claude Code: the first-run check, any time (shell/onboarding.tsx). */
function ClaudeCodeSection() {
  return (
    <div class="sset aiset" data-settings="claude-code">
      <h4>Claude Code</h4>
      <p class="muted">Claude writes your films through the Claude Code program and your own Claude plan. Codex can write them instead.</p>
      <ClaudeCodePanel />
    </div>
  );
}

/** Settings: Claude Code, the Library location (BRIEF item 6) and Updates. */
function SettingsDialog() {
  const l = () => location();
  return (
    <Modal
      title="Settings"
      width={560}
      onClose={() => setSettingsOpen(false)}
      foot={
        <>
          <span class="grow" />
          <button type="button" class="pbn big" title="Close Settings: each change is already kept (Esc)" onClick={() => setSettingsOpen(false)}>
            Done
          </button>
        </>
      }
    >
      <ClaudeCodeSection />
      {/* 0.9.0: the theme where newcomers look for it, as well as View > Light / Dark and the title bar's switch. */}
      <div class="sset" data-settings="theme">
        <h4>Look of the app</h4>
        <div class="seg" role="radiogroup" aria-label="Look of the app">
          <button type="button" role="radio" aria-checked={ui.theme === "dark"} classList={{ on: ui.theme === "dark" }} title="Use the dark (charcoal) look" onClick={() => setUi("theme", "dark")}>
            <I n="moon" s="s" />
            Dark
          </button>
          <button type="button" role="radio" aria-checked={ui.theme === "light"} classList={{ on: ui.theme === "light" }} title="Use the light look" onClick={() => setUi("theme", "light")}>
            <I n="sun" s="s" />
            Light
          </button>
        </div>
        <p class="faint">Also View &gt; Light or Dark, and Ctrl+Shift+L.</p>
      </div>
      <div class="sset">
        <h4>Library location</h4>
        <p class="muted">Every film is a plain folder here. Reelwright keeps it in Videos by default, which stays on this computer.</p>
        <div class="locrow">
          <I n="folder" s="s" />
          <span class="ell" title={l()?.root}>
            {l()?.root ?? lib.data?.root ?? ""}
          </span>
          <span class="grow" />
          <Show when={l()?.chosen}>
            <button type="button" class="tbn" title={l()?.default_root} onClick={() => void chooseLocation(true)}>
              Use Videos\Reelwright
            </button>
          </Show>
          <button type="button" class="tbn ol" title="Pick another folder for new films: films already made stay where they are" onClick={() => void chooseLocation(false)}>
            Change...
          </button>
        </div>
        <Show when={l()?.onedrive}>
          <div class="odn">
            <I n="globe" s="s" />
            This folder is in OneDrive: renders there will sync to OneDrive.
          </div>
        </Show>
        <p class="faint">Changing it moves nothing: films already in the old folder stay there, and Add existing folder brings one in.</p>
      </div>
      <UpdatesSection />
    </Modal>
  );
}

export function Dialogs() {
  return (
    <>
      <Show when={newFilmOpen()}>
        <NewFilm />
      </Show>
      <Show when={reviewSettingsOpen()}>
        <ReviewSettings />
      </Show>
      <Show when={prompt()} keyed>
        <NameDialog />
      </Show>
      <Show when={shortFor()} keyed>
        <ShortDialog />
      </Show>
      {/* Before the confirmation, so a confirmation asked from the Add sound picker shows above it. */}
      <SoundHost />
      <Show when={confirm()} keyed>
        <ConfirmDialog />
      </Show>
      <Show when={settingsOpen()}>
        <SettingsDialog />
      </Show>
      <Show when={exportOpen()}>
        <ExportSheet />
      </Show>
      <Show when={startOpen()}>
        <GettingStarted />
      </Show>
      <OnboardingHost />
      <ReportHost />
      <RecoverHost />
    </>
  );
}
