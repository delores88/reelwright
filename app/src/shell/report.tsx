// Help > Send a report (0.1.1, opt-in): Reelwright gathers a small diagnostics
// file in the DeloresAI Marketplace's private-report format (report.rs),
// shows every line of it, and on Save writes exactly that file where the
// person chooses and opens Reelwright's report page on deloresai.com, where
// they sign in and attach it. Reelwright never uploads it: the Marketplace
// takes reports only from a signed-in DeloresAI account, in the browser.
import { createSignal, For, onMount, Show } from "solid-js";
import { studio, type PreparedReport, type ReportClient, type SavedReport } from "../engine";
import { aiCheck, checkAi } from "../state/onboarding";
import { providers } from "../state/chat";
import { film } from "../state/film";
import { lib } from "../state/library";
import { setup } from "../state/slice4";
import { ui } from "../state/ui";
import { I } from "../ui/icons";
import { Modal } from "./dialogs";
import { recentNotices } from "./actions";

export const [reportOpen, setReportOpen] = createSignal(false);

/** What the window adds; the host redacts all of it (and the names are only used to keep them out). */
function client(): ReportClient {
  const films = [...(lib.data?.films.map((f) => f.name) ?? []), ...(film.name ? [film.name] : [])];
  return {
    notices: recentNotices.slice(-40),
    providers: providers().map((p) => ({ id: p.id, signed_in: p.signed_in, source: p.source, models: p.models.length })),
    programs: aiCheck.programs.map((p) => ({ id: p.id, found: p.found, version: p.version })),
    engine: setup.status ? { ready: setup.status.ready, missing: setup.status.needs.filter((n) => !n.present).map((n) => n.id) } : null,
    view: ui.view,
    mode: ui.mode,
    films,
    projects: lib.data?.projects.map((p) => p.name) ?? [],
  };
}

const kb = (n: number) => (n < 1024 ? `${n} bytes` : `${(n / 1024).toFixed(1)} KB`);

function ReportDialog() {
  const [prepared, setPrepared] = createSignal<PreparedReport | null>(null);
  const [saved, setSaved] = createSignal<SavedReport | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const prepare = async () => {
    setBusy(true);
    setError(null);
    try {
      // The programs' versions go in too: check them first when they have not been checked.
      if (!aiCheck.checked) await checkAi();
      setPrepared(await studio.reportPrepare(client()));
    } catch (e) {
      const err = e as { title?: string; detail?: string };
      setError(`${err.title ?? "The report could not be prepared"}. ${err.detail ?? ""}`);
    } finally {
      setBusy(false);
    }
  };
  onMount(() => void prepare());
  const save = async () => {
    const p = prepared();
    if (!p || busy()) return;
    setBusy(true);
    setError(null);
    try {
      const s = await studio.reportSave(p.token);
      if (s) setSaved(s);
    } catch (e) {
      const err = e as { title?: string; detail?: string; fix?: string };
      setError(`${err.title ?? "The report could not be saved"}. ${err.detail ?? ""} ${err.fix ?? ""}`);
    } finally {
      setBusy(false);
    }
  };
  const act = async (what: "page" | "file") => {
    try {
      await (what === "page" ? studio.reportOpenPage() : studio.reportShowFile());
    } catch (e) {
      const err = e as { title?: string; detail?: string };
      setError(`${err.title ?? "That did not open"}. ${err.detail ?? ""}`);
    }
  };
  return (
    <Modal
      title="Send a report"
      sub="to DeloresAI, through the Marketplace"
      width={720}
      onClose={() => setReportOpen(false)}
      foot={
        <Show
          when={!saved()}
          fallback={
            <>
              <button type="button" class="tbn" data-action="report-show-file" title="Show the saved report file in Explorer" onClick={() => void act("file")}>
                <I n="folder" s="s" />
                Show in Explorer
              </button>
              <button type="button" class="tbn" data-action="report-open-page" title="Open the Marketplace page where you send the saved report" onClick={() => void act("page")}>
                <I n="globe" s="s" />
                Open the report page
              </button>
              <span class="grow" />
              <button type="button" class="pbn big" title="Close this; the report stays saved" onClick={() => setReportOpen(false)}>
                Done
              </button>
            </>
          }
        >
          <span class="faint">Nothing has been sent. Saving writes this file on your PC and opens the report page.</span>
          <span class="grow" />
          <button type="button" class="tbn big pl" title="Close this: nothing is saved or sent (Esc)" onClick={() => setReportOpen(false)}>
            Cancel
          </button>
          <button type="button" class="pbn big" data-action="report-save" disabled={busy() || !prepared()} title="Write the report to a file on this PC and open the report page: nothing is sent by itself" onClick={() => void save()}>
            <I n="download" s="s" />
            Save report…
          </button>
        </Show>
      }
    >
      <Show
        when={!saved()}
        fallback={
          <div class="rpdone" role="status" data-saved={saved()!.name}>
            <p>
              <b>Saved as {saved()!.name}.</b> {saved()!.page_opened ? "Reelwright's report page opened in your browser." : `Open ${prepared()?.page} in your browser.`}
            </p>
            <ol>
              <li>Sign in to your DeloresAI account there (and verify your email if it asks).</li>
              <li>Give the report a short title and say what happened.</li>
              <li>Choose the file you saved, tick the box that you agree to send it, and send it.</li>
            </ol>
            <p class="faint">Only you and Reelwright's publisher can read it there. The Marketplace keeps it for 90 days, and you can delete it sooner.</p>
          </div>
        }
      >
        <p class="rpintro">
          A report helps DeloresAI see what went wrong. Reelwright puts it together on this computer and shows you all of it below. <b>Reelwright does not send it.</b> You save the
          file, then attach it on Reelwright's private report page on deloresai.com, signed in to your DeloresAI account.
        </p>
        <div class="rpcols">
          <div>
            <h4>In it</h4>
            <span class="muted">The Reelwright and Windows versions; whether Claude Code and Codex are found and signed in; whether the film engine is ready; this session's film jobs (steps, states, counts, timings, error titles); the status bar's recent messages.</span>
          </div>
          <div>
            <h4>Never in it</h4>
            <span class="muted">Your films, briefs, scripts, narration or attached files; sign-ins, tokens, passwords or cookies; account names or email addresses. Folders under your user folder show as %USERPROFILE%.</span>
          </div>
        </div>
        <Show when={error()}>
          <div class="callout" role="alert" data-report-error>
            <I n="alert" s="s" />
            <span>{error()}</span>
          </div>
        </Show>
        <Show when={prepared()} fallback={<div class="rpwait muted">{busy() ? "Putting the report together…" : ""}</div>}>
          {(p) => (
            <>
              <div class="rphead">
                <b>What will be sent</b>
                <span class="faint">
                  <span class="mono">{p().filename}</span> · {kb(p().bytes)} of the Marketplace's 1 MB limit
                </span>
              </div>
              <pre class="rpbody mono" tabIndex={0} aria-label="The report, exactly as it will be saved" data-report-body>
                {p().content}
              </pre>
              <Show when={p().replaced.length} fallback={<div class="faint rprep">Nothing needed replacing.</div>}>
                <div class="faint rprep" data-replaced>
                  Replaced before showing:{" "}
                  <For each={p().replaced}>
                    {([what, n], i) => (
                      <>
                        {i() ? "; " : ""}
                        {n} {what}
                      </>
                    )}
                  </For>
                  .
                </div>
              </Show>
            </>
          )}
        </Show>
      </Show>
    </Modal>
  );
}

export function ReportHost() {
  return (
    <Show when={reportOpen()}>
      <ReportDialog />
    </Show>
  );
}
