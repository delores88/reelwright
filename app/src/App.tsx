// Reelwright's window: the title strip with the menu bar, one workspace
// (Studio, Library, Machines or Socials) in the body, the status bar, and the one
// menu or popover that may be open. Light by default; charcoal dark is one
// click away and remembered (state/ui.ts).
import { createEffect, For, Match, on, onCleanup, onMount, Show, Switch } from "solid-js";
import { COMMANDS, runShortcut } from "./shell/commands";
import { closeOverlay, openOverlay } from "./shell/overlay";
import { IB } from "./ui/icons";
import { OverlayHost } from "./shell/overlay";
import { PreviewHost } from "./studio/Preview";
import { PhoneHost } from "./studio/Phone";
import { AnimationEditor } from "./studio/Animate";
import Navigator, { ChatsManager } from "./studio/Navigator";
import { refreshJobs } from "./shell/actions";
import StatusBar from "./shell/StatusBar";
import TitleBar from "./shell/TitleBar";
import Studio, { SideDirector } from "./studio/Studio";
import LibraryView from "./library/Library";
import Machines from "./screens/Machines";
import { loadProviders, watchDirector } from "./state/chat";
import { loadPrefs } from "./state/prefs";
import { isPreview, STAGES } from "./engine";
import { film, openFilm, reloadFilm } from "./state/film";
import { finishedTick } from "./state/jobs";
import { closeReview, loadReview, review, setReview } from "./state/review";
import { Dialogs } from "./shell/dialogs";
import { lib, scan } from "./state/library";
import { setUi, ui } from "./state/ui";
import { recorder, stopRecording } from "./studio/recorder-state";
import Setup from "./screens/Setup";
import { HardwareDialog } from "./screens/Hardware";
import Socials, { SecretDialogHost } from "./socials/Socials";
import { checkEngine, hardware, setup } from "./state/slice4";
import { startUpdates } from "./state/updates";
import { watchOpinions } from "./state/opinion";
import { opinionAfterScript } from "./shell/actions";
import { checkAi, onboardingOpen, setOnboardingOpen } from "./state/onboarding";

function Shortcuts() {
  const rows = Object.values(COMMANDS).filter((c) => c.accel);
  return (
    <div class="keys">
      <div class="ph">
        Keyboard shortcuts
        <span class="grow" />
        <IB n="x" title="Close (Esc)" onClick={closeOverlay} />
      </div>
      <div class="kgrid">
        <For each={rows}>
          {(c) => (
            <>
              <span>{c.label}</span>
              <span class="kbd">{c.accel}</span>
            </>
          )}
        </For>
      </div>
    </div>
  );
}

export default function App() {
  let heldSince = 0;
  const onKey = (e: KeyboardEvent) => {
    if (e.defaultPrevented) return;
    // Escape leaves a review area (an open menu or a line being edited takes it first).
    if (e.key === "Escape" && review.open && !review.editing && !document.querySelector(".pop.ov, .dlg")) {
      closeReview();
      return;
    }
    // Ctrl+Shift+R: press to start and press again to stop, or hold it and let go.
    if (e.ctrlKey && e.shiftKey && e.code === "KeyR") {
      e.preventDefault();
      if (e.repeat) return;
      heldSince = Date.now();
    }
    if (runShortcut(e)) e.preventDefault();
  };
  const onKeyUp = (e: KeyboardEvent) => {
    if (e.code === "KeyR" && heldSince && recorder.state === "recording" && Date.now() - heldSince > 600) void stopRecording();
    if (e.code === "KeyR") heldSince = 0;
  };
  // Interface text is not selectable like a web page, and the webview's own menu never shows.
  const noMenu = (e: MouseEvent) => {
    const t = e.target as HTMLElement;
    if (!(t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement)) e.preventDefault();
  };
  COMMANDS["help.keys"].run = () => openOverlay({ x: window.innerWidth / 2 - 260, y: 60, width: 520, render: () => <Shortcuts /> });

  // A job for the open film ended: show what it made, and open the script
  // review when it stopped there (BRIEF item 4: review is part of the flow).
  createEffect(
    on(finishedTick, async (done) => {
      if (!done || done.film !== film.path) return;
      await reloadFilm().catch(() => {});
      await loadReview(done.film);
      if (done.job.state === "awaiting_review" && ui.view === "studio") setReview({ open: true, area: "script" });
    }),
  );
  // The writer finished a script and the make stopped for its review: with the second opinion on
  // (and both providers signed in), the other provider reads it now, whichever film is open.
  createEffect(
    on(finishedTick, (done) => {
      if (done && done.job.state === "awaiting_review" && !(STAGES as string[]).includes(done.job.stage) && !done.job.retry_save) opinionAfterScript(done.film);
    }),
  );

  // First run (0.1.1): the Claude Code step opens once, after "Get the film engine" when that screen is up.
  // The browser preview opens it only when asked (?onboarding=1), so the other checks start as before.
  const firstRun = !ui.onboarded && (!isPreview() || new URLSearchParams(location.search).has("onboarding"));
  createEffect(() => {
    if (firstRun && !ui.onboarded && (setup.status || setup.error) && !setup.open && !onboardingOpen()) {
      setOnboardingOpen(true);
      void checkAi();
    }
  });

  onMount(async () => {
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("contextmenu", noMenu);
    void loadProviders();
    void loadPrefs();
    void refreshJobs();
    // First launch: when the narrator's voice model or FFmpeg is missing, the
    // "Get the film engine" screen opens in place of the workspace.
    void checkEngine(true);
    void watchDirector();
    void watchOpinions();
    // The updater's state, and what its automatic check finds (state/updates.ts).
    void startUpdates();
    // On start with no film open, the Library opens (BRIEF item 6). The
    // browser preview opens its sample film instead, like the mockups.
    await scan();
    const asked = new URLSearchParams(location.search).get("film");
    const want = asked ?? "Shelf Reset Basics";
    const sample = isPreview() ? lib.data?.films.find((f) => f.name === want) : null;
    // The film that was open last time comes back, whichever workspace was showing, so the title
    // bar's "Back to" goes to it (a film that was moved or deleted is skipped).
    const last = ui.lastFilm ? lib.data?.films.find((f) => f.path === ui.lastFilm!.path) : null;
    if (last && !asked) {
      await openFilm(last.path, last.name, last.review).catch(() => setUi("lastFilm", null));
      void loadReview(last.path);
    } else if (sample && ui.view !== "library") {
      await openFilm(sample.path, sample.name, sample.review);
    }
    if (!film.path && ui.view === "studio") setUi("view", "library");
  });
  onCleanup(() => {
    window.removeEventListener("keydown", onKey);
    window.removeEventListener("keyup", onKeyUp);
    window.removeEventListener("contextmenu", noMenu);
  });
  return (
    <div class="win">
      <TitleBar />
      <div class="body">
        <Show when={!setup.open && ui.view !== "library" && ui.view !== "socials"}>
          <Navigator />
        </Show>
        <Switch>
          <Match when={setup.open}>
            <Setup />
          </Match>
          <Match when={ui.view === "studio"}>
            <Studio />
          </Match>
          <Match when={ui.view === "library"}>
            <LibraryView />
          </Match>
          <Match when={ui.view === "socials"}>
            <Socials />
          </Match>
          <Match when={ui.view === "machines"}>
            <SideDirector>
              <div class="col grow">
                <div class="surf mx">
                  <Machines />
                </div>
              </div>
            </SideDirector>
          </Match>
        </Switch>
      </div>
      <StatusBar />
      <OverlayHost />
      <PreviewHost />
      <PhoneHost />
      <AnimationEditor />
      <ChatsManager />
      <Dialogs />
      <SecretDialogHost />
      <Show when={hardware.open}>
        <HardwareDialog />
      </Show>
    </div>
  );
}

