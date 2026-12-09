// The status bar: three or four items, the rest behind one "more" control
// (BRIEF round 2). What is rendering and when it finishes, what needs you,
// and notices such as a command that is not built yet.
import { Show } from "solid-js";
import { chat, usage, waitsForAnswer } from "../state/chat";
import { film } from "../state/film";
import { activeFilms, activeProjects, lib } from "../state/library";
import { ui } from "../state/ui";
import { recorder } from "../studio/recorder-state";
import { busy, cap, clock } from "../studio/capture-state";
import { I } from "../ui/icons";
import { holdNotice, notice, openSettings, show, type Notice } from "./actions";
import { savedAt } from "../bridge";
import { finishText, jobs, running } from "../state/jobs";
import { openReview, review } from "../state/review";
import { createEffect, createSignal, on, onCleanup, onMount } from "solid-js";
import { menuAt } from "./overlay";
import { indicator } from "../state/updates";

/** Questions in the open film's chat, and films whose last job waits on you (a review, an answer, a sign-in). */
export const needsYou = () => {
  const thread = chat.threads[film.path ?? ""] ?? [];
  const latest = new Map<string, string>();
  for (const j of [...jobs.list].sort((a, b) => a.started_ms - b.started_ms)) latest.set(j.film, j.state);
  const waiting = [...latest.values()].filter((s) => s === "awaiting_review" || s === "awaiting_user" || s === "needs_sign_in" || s === "provider_limit").length;
  return thread.filter(waitsForAnswer).length + waiting;
};

/** The Director's provider-reported usage for the open film: "5,038 tokens", with turns that reported none. */
export const usageText = () => {
  const u = film.path ? usage[film.path] : null;
  if (!u?.providers.length) return null;
  const tokens = u.providers.reduce((a, p) => a + p.reported_tokens, 0);
  const missing = u.providers.reduce((a, p) => a + p.turns_without_usage, 0);
  const turns = u.providers.reduce((a, p) => a + p.completed_turns, 0);
  return { short: `${tokens.toLocaleString("en-US")} tokens`, long: `${turns} Director turn${turns === 1 ? "" : "s"}: ${u.providers.map((p) => `${p.provider === "claude" ? "Claude" : "Codex"} ${p.reported_tokens.toLocaleString("en-US")}`).join(", ")} tokens, as the providers reported them${missing ? `; ${missing} turn${missing === 1 ? "" : "s"} reported no usage` : ""}` };
};

/**
 * The notice, on one line. When it is cut short, hovering shows all of it in the app's tooltip (data-tip, set here
 * rather than as a title, which shell/native.ts would adopt once and not clear), and a timed one waits while the
 * pointer is on it.
 */
function NoticeLine(props: { n: Notice }) {
  let el!: HTMLSpanElement;
  const [cut, setCut] = createSignal(false);
  const measure = () => setCut(el.scrollWidth > el.clientWidth + 1);
  createEffect(on(() => props.n.text, () => requestAnimationFrame(measure)));
  onMount(() => {
    const seen = new ResizeObserver(measure);
    seen.observe(el);
    onCleanup(() => seen.disconnect());
  });
  return (
    <span
      ref={el}
      class="notice"
      classList={{ stub: props.n.tone === "stub" }}
      data-tip={cut() ? props.n.text : undefined}
      onMouseEnter={() => {
        measure();
        holdNotice(true);
      }}
      onMouseLeave={() => holdNotice(false)}
    >
      <I n={props.n.tone === "stub" ? "wrench" : "check"} s="xs" />
      {props.n.text}
    </span>
  );
}

export default function StatusBar() {
  const job = () => running()[0];
  const [, tick] = createSignal(0);
  const timer = window.setInterval(() => tick((n) => n + 1), 1000);
  onCleanup(() => window.clearInterval(timer));
  const waitingReview = () => ui.view === "studio" && !job() && review.data?.path === film.path && (review.data?.gate.state === "review" || review.data?.gate.state === "draft");
  // The time the app last saved the user's work (0.9.0; it was the time the app started, and never changed).
  const saved = () => {
    const at = savedAt();
    return at === null ? null : new Date(at).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" });
  };
  const more = (el: Element) =>
    menuAt(
      el,
      () => [
        { head: "This computer" },
        { label: "Graphics and helpers", icon: "machines", hint: "Machines", run: () => show("machines") },
        { label: "Jobs", icon: "jobs", hint: `${running().length} running`, run: () => show("studio") },
        { sep: true },
        { head: "Sessions" },
        { label: "Director usage, this film", icon: "gauge", hint: usageText()?.short ?? "none yet", detail: usageText()?.long, disabled: !usageText() },
      ],
      { up: true, right: true, width: 260 },
    );
  return (
    <footer class="sb">
      <Show
        when={recorder.state === "idle" && !busy()}
        fallback={
          <>
            <span>
              <span class="dot run" />
              <Show when={busy()} fallback={<><b>Recording a clip</b> · microphone on, {Math.floor(recorder.elapsed / 60)}:{String(Math.floor(recorder.elapsed % 60)).padStart(2, "0")}</>}>
                <b>{cap.phase === "saving" ? "Saving the take" : `Recording ${({ camera: "the camera", screen: "the screen", screen_camera: "the screen and the camera" })[cap.settings.source]}`}</b> · {clock(cap.elapsed)}
              </Show>
            </span>
            <span class="faint">Nothing leaves this computer until you send it</span>
          </>
        }
      >
        <Show when={ui.view === "library" && lib.data}>
          <span>
            <I n="folder" s="s" />
            <b>
              {activeFilms()} film{activeFilms() === 1 ? "" : "s"}
            </b>{" "}
            in {activeProjects()} project{activeProjects() === 1 ? "" : "s"}
          </span>
        </Show>
        <Show when={job()}>
          {(j) => (
            <span>
              <span class="dot run" />
              <b>{j().film_name}</b> {j().text}{" "}
              <span class="bar">
                <i style={{ width: `${Math.round(j().fraction * 100)}%` }} />
              </span>{" "}
              {finishText(j())}
            </span>
          )}
        </Show>
        <Show when={waitingReview()}>
          <span class="sbl" onClick={() => void openReview()} title="Open the script review (Ctrl+Shift+1)">
            <span class="dot" style={{ background: "var(--hl-line)" }} />
            <b>Waiting for your review</b> of the script
          </span>
        </Show>
        <Show when={needsYou() > 0 && ui.view === "studio"}>
          <span class="need">
            <I n="quest" s="xs" />
            Needs you: {needsYou()}
          </span>
        </Show>
      </Show>
      <Show when={notice()}>{(n) => <NoticeLine n={n()} />}</Show>
      <span class="grow" />
      <Show when={indicator()}>
        {(t) => (
          <span class="sbl sbupd" role="button" tabIndex={0} title="Settings > Updates" onClick={openSettings} onKeyDown={(e) => (e.key === "Enter" ? openSettings() : undefined)}>
            <I n="download" s="xs" />
            {t()}
          </span>
        )}
      </Show>
      <Show when={ui.view === "studio" && usageText()}>
        {(u) => (
          <span title={u().long}>
            <I n="gauge" s="xs" />
            Director {u().short}
          </span>
        )}
      </Show>
      <span class="sbsaved" title={saved() ? `Your work was last saved at ${saved()}` : "Your work is saved as you go"}>
        <I n="check" s="xs" />
        {saved() ? `Saved ${saved()}` : "Saved"}
      </span>
      <button type="button" class="ib sbm" title="More" aria-label="More" onClick={(e) => more(e.currentTarget)}>
        <I n="more" s="s" />
      </button>
    </footer>
  );
}
