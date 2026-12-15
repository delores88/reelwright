// The browser preview: when the interface runs in a plain browser (the Vite
// dev server, headless Chrome for the screenshots), the app's commands are
// answered here from sample data through Tauri's own IPC mock. main.tsx loads
// this only in development and only outside Tauri, so it is never in the app.
//
// URL switches for the screenshots: ?empty=1 (an empty Library), ?view=library,
// ?e2e=1 (add the real film the end-to-end run made, preview/e2e.ts),
// ?jobs=e2e (a make of that film part way through) or ?jobs=none,
// ?ask=1 (the writer asks a question during a make), ?signin=codex-expired
// (the writer needs a sign-in: provider-reason).
// Second opinion (rw_studio::opinion): ?opinion=done (a saved review of the
// current script), ?opinion=stale (one of an earlier script), ?opinion=slow
// (a run that goes on until stopped), ?opinion=signin (the reviewer is not
// signed in); ?providers=one signs Codex out, so only one subscription is there.
// ?scriptgate=draft: the sample film's script review is a pending 0.3 first draft (preview/draft.ts).
import { mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import type { DirectorTurn, JobView, LoginView, Note, OpinionJob, OpinionReport, PreparedReport, Provider, ReportClient, ReviewPolicies, ScopeSize, ScriptReview, StageId, Writer } from "../engine";
import { details, issuesChat, library, LIBRARY_CHAT, NOTES, PROVIDERS, REVIEW_CHAT, ROOT, sampleJob, sampleReview, sampleScenes, sampleSelectionId, shortScenes, START_CHAT, TYPED_QID, WRITER_QID } from "./sample";
import * as s3 from "./slice3";
import * as s4p from "./slice4";
import * as s5 from "./slice5";
import * as snd from "./sound";
import * as trayp from "./tray";
import * as txp from "./transcript";
import * as f02 from "./film02";
import * as rvl from "./reviewlib";
import * as tlp from "./timeline";
import * as capp from "./capture";
import * as ffp from "./finishfile";
import { e3Audio, e3Board, e3Film, e3Open, isE3, loadE3 } from "./e3";
import { draftReview, isDraftGate } from "./draft";
import { e2eChat, e2eFilm, e2eJob, e2eMedia, e2eNotes, e2eOpen, e2eReview, isE2E, loadReceipt } from "./e2e";
import { previewScopes } from "./scopes";

/**
 * ?stagebusy=1 (tests/stage.e2e.mjs): everything the player's stage can show at once, at its longest. Every scene of
 * the sample film gets a long name, and a long note the Director is acting on sits at 0:03, where the edit's preview
 * plays (the sample's own acted note is at 1:48), a web address that has nowhere to break right after its first word.
 * ?stagebusy=rtl: the same, the scenes named in Hebrew, which reads right to left.
 */
const busy = () => new URLSearchParams(location.search).has("stagebusy");
const busyRtl = () => new URLSearchParams(location.search).get("stagebusy") === "rtl";
const stageBusy = <T extends { name: string }>(scenes: T[]): T[] =>
  busy()
    ? scenes.map((sc) => ({
        ...sc,
        name: busyRtl() ? "המאפייה נפתחת וההזמנות הראשונות של הבוקר מגיעות מהלקוחות הקבועים" : `${sc.name}, as the bakery opens and the first orders come in`,
      }))
    : scenes;
const busyNotes = (): Note[] => (busy() ? [{ n: 5, t: 3, text: "Use https://example.com/footage/OpeningShotTakeThreeTheLongVersion.mp4 for the opening, and hold it a beat longer before the title and the music come in", state: "act" }] : []);

/** The film chats' turns the preview was sent (harness_send), with the model and effort they went with. */
const harnessSends: { path: string; text: string; at: number; provider: string; model: string | null; effort: string | null }[] = [];
/** Answers to questions Claude Code showed (harness_live_answer), and the turn waiting for one. */
const liveAnswers: { question: string; choice: number | null }[] = [];
let liveWait: ((choice: number | null) => void) | undefined;
/** What Claude Code's screen shows for ?liveq=trust (2.1's wording) and ?liveq=other. */
const LIVEQ = {
  trust: { kind: "trust", options: ["No, exit", "Yes, I trust this folder"], text: ["Accessing workspace:", "", "D:/Library/New project/Film A", "", "Quick safety check: Is this a project you created or one you trust? (Like your own code, a well-known open source project, or work from your team). If not, take a moment to review what's in this folder first.", "", "> No, exit", "  Yes, I trust this folder", "", "Enter to confirm · Esc to cancel"].join("\n") },
  other: { kind: "other", options: ["Yes, continue", "No, stop"], text: ["A new setting needs your answer:", "", "  Keep going with the     change?", "", "❯ 1. Yes, continue", "  2. No, stop", "", "Enter to confirm · Esc to cancel"].join("\n") },
} as const;
/**
 * The models each provider lists for the account now (Codex's model/list, Claude Code's own list), as the
 * checks set them with __rwPreview.providerModels(); a provider not set keeps the sample list. A model in
 * `refusing` is refused when a film chat sends it, as the harness says it (its code and words).
 */
const listed = new Map<string, Provider["models"]>();
const refusing = new Map<string, { code: string; message: string }>();
let modelReads = 0;
/**
 * How a provider's row comes back from the next reads of providers_list, as the checks set it with
 * __rwPreview.providerRead(): "unreadable" is the row the engine gives when its read of that provider's
 * lists failed or ran out of time (not signed in, no models, "Model catalog unavailable"), "signed-out"
 * the one it gives after a sign-out ("Sign-in required").
 */
const reads = new Map<string, "unreadable" | "signed-out">();
/** The turns of the preview's setup chats (?setupchats=1), by chat, as their record gives them back. */
const setupTurns = new Map<string, Record<string, unknown>[]>();
/** The film last opened (film_open), for the checks. */
let filmOpened = "";
/**
 * Sign in to Claude or Codex in the app (0.8.3, onboarding.rs ai_login_*): the preview's stand-in for the provider's
 * own sign-in program. It shows its page 300 ms after it starts; the headless checks approve it in the "browser" with
 * window.__signin.approve(), run out its time with .timeout(), and read what was asked (starts, pages opened, cancels,
 * codes passed on). A provider signed in here stays signed in for the page's life. .elsewhere() signs the provider in
 * without the sign-in hearing of it (approved at the moment it was cancelled, say). As in the app, the page's address
 * (with its state) stays with the "program": the window is only told that there is one.
 */
const signedInNow = new Set<string>();
let previewLogin: LoginView | null = null;
let previewPage: string | null = null;
const loginWaits = (v: LoginView | null) => !!v && (v.phase === "starting" || v.phase === "waiting" || v.phase === "checking");
const signinHooks = {
  starts: [] as string[],
  pages: [] as string[],
  cancels: 0,
  codes: 0,
  approve() {
    if (!previewLogin || !loginWaits(previewLogin)) return false;
    previewLogin = { ...previewLogin, phase: "signed_in" };
    signedInNow.add(previewLogin.provider);
    return true;
  },
  timeout() {
    if (!previewLogin || !loginWaits(previewLogin)) return false;
    previewLogin = { ...previewLogin, phase: "timed_out" };
    return true;
  },
  elsewhere(id: string) {
    signedInNow.add(id);
  },
};
(window as { __signin?: unknown }).__signin = signinHooks;
const PREVIEW_CODE = "preview-code#preview-state";

/** Questions waiting in simulated makes, by question id. */
const asked = new Map<string, () => void>();
// The sample conversation's writer questions wait for one answer each, as a running make's writer does.
for (const id of [WRITER_QID, TYPED_QID]) asked.set(id, () => {});
/** Questions left open by a make that ended (?answerlimit=1): the answer reaches a paused writer. */
type DetachedWriter = { path: string; provider: string; review: string; reviews: ReviewPolicies | null };
const detachedAt = new Map<string, DetachedWriter>();
const completedWriter = new Map<string, DetachedWriter & { request: string; draft: ScriptReview }>();
const reviewSaveError = { kind: "draft_review_save_failed", title: "The film could not save the draft review",
  detail: "Reelwright could not update state.json.", fix: "Close any program holding state.json open." };

/**
 * A make, simulated: the script stops for review unless it was approved; then
 * voice, render and join. With ?ask=1 the writer asks a question first and
 * waits for question_answer; with ?signin=provider-reason it stops for a sign-in.
 * With ?limit=provider-utc|hint|none the first make stops at that provider's
 * plan usage limit (0.3.1 provider_limit); Try again then carries on.
 */
const limitedOnce = new Set<string>();
/**
 * The writer request rw-agents keeps paused for each film (its usage limit or a sign-in), by film:
 * a resume (film_make with `resume`) goes ahead only for that request on that provider (0.3.1).
 */
const pausedWriter = new Map<string, { request: string; provider: string }>();
function simulateMake(path: string, name: string, approved: boolean, review: string, writer: Writer | null, done: (j: JobView) => void, reviews: ReviewPolicies | null = null, rows: s5.Row[] = [], provider: "claude" | "codex" = "codex", finishedWriter = false, resume: string | null = null): JobView {
  const now = Date.now();
  const q = new URLSearchParams(location.search);
  const scenes = ["s01", "s02", "s03"].map((id) => ({ id, voice: "waiting" as const, render: "waiting" as const, frames_done: 0, frames: 0 }));
  const job: JobView = {
    id: `make-preview-${now}`, film: path, film_name: name, kind: "make", provider, resume_request: resume, admitted: !resume, review: review as JobView["review"], state: "running", stage: "starting", text: "Starting",
    fraction: 0, started_ms: now, updated_ms: now, finish_ms: now + 4000, finished_ms: null, seconds: 0, scenes, lines_total: 3, lines_done: 0, takes_voiced: 0, takes_reused: 0,
    rendered: [], skipped: [], device: null, tokens: null, output: null, duration: null, stage_seconds: {}, error: null, question: null, sign_in: null, log: null,
    model: writer?.model ?? null, effort: writer?.effort ?? null, attachments: (writer?.attach ?? []).map((p) => p.split("\\").pop() ?? p),
  };
  const step = (ms: number, change: Partial<JobView>) =>
    setTimeout(() => {
      if (stopped.has(job.id)) return;
      Object.assign(job, change, { admitted: true, updated_ms: Date.now(), seconds: (Date.now() - now) / 1000 });
      void emit("film-job", { ...job, scenes: job.scenes.map((s) => ({ ...s })) });
      if (job.state !== "running") done(job);
    }, ms);
  const who = provider === "claude" ? "Claude" : "Codex";
  const signin = q.get("signin");
  // Only the signed-out provider needs a sign-in; after Switch provider, the other one writes.
  if (!approved && !finishedWriter && signin && signin.split("-")[0] === job.provider) {
    const [provider, reason] = signin.split("-");
    if (q.get("signinnoid") !== "1") pausedWriter.set(path, { request: "1764100000123456789", provider });
    step(150, { stage: "script", text: `Writing the script with ${who}`, fraction: 0.2 });
    step(700, { state: "needs_sign_in", stage: "finished", text: `Sign in to ${provider === "claude" ? "Claude" : "Codex"} to write the script`, fraction: 1, finish_ms: null, finished_ms: Date.now() + 700, sign_in: provider, sign_in_reason: reason === "expired" ? "expired" : reason === "subscription" ? "subscription_required" : "not_signed_in", sign_in_request: q.get("signinnoid") === "1" ? null : "1764100000123456789" });
    return job;
  }
  const limit = q.get("limit");
  // ?limitagain=1: Try again finds the plan still at its limit, and the resumed make stops there again (0.3.2).
  if (!approved && !finishedWriter && limit && limit.split("-")[0] === job.provider && (!limitedOnce.has(path) || q.get("limitagain") === "1")) {
    limitedOnce.add(path);
    pausedWriter.set(path, { request: "1764100000123456789", provider: job.provider });
    const how = limit.split("-")[1];
    step(150, { stage: "script", text: `Writing the script with ${who}`, fraction: 0.2 });
    step(600, {
      state: "provider_limit", stage: "finished", text: `Your ${who} plan's usage limit is reached`, fraction: 1, finish_ms: null, finished_ms: Date.now() + 600,
      limit: { provider: job.provider, resets_at: how === "utc" ? "2026-12-02T23:33:00Z" : null, reset_hint: how === "hint" ? "7 PM" : null, request_id: "1764100000123456789" },
    });
    return job;
  }
  if (!approved && !finishedWriter && q.get("ask") === "1") {
    const qid = `${now}-q1`;
    step(150, { stage: "script", text: `Writing the script with ${who}`, fraction: 0.15 });
    step(700, { text: "The writer asks: The brief gives two figures for last week. Which one should the film use?", question: { question: "The brief gives two figures for last week's revenue: nine thousand dollars (finance) and twelve thousand dollars (sales). Which one should the film use?", question_id: qid, options: ["$9,000 (finance report)", "$12,000 (sales report)"], allow_text: true, scene_id: null, provider: "codex", source: "ask_user" } });
    // ?answerlimit=1: the make ends with the question open; the answer then reaches a writer with no make
    // running (rw-agents answer), and that writer is paused at its plan's usage limit (0.3.1).
    if (q.get("answerlimit") === "1") {
      step(1000, { state: "awaiting_user", stage: "finished", text: "The writer waits for your answer", fraction: 1, finish_ms: null, finished_ms: Date.now() + 1000 });
      detachedAt.set(qid, { path, provider, review, reviews });
      return job;
    }
    asked.set(qid, () => {
      step(300, { text: `Writing the script with ${who}`, question: null, fraction: 0.3 });
      step(1100, { state: "awaiting_review", stage: "finished", text: "Script ready for your review", fraction: 1, finish_ms: null, finished_ms: Date.now() + 1100, tokens: 21969, stage_seconds: { script: 1.1 } });
    });
    return job;
  }
  if (!approved) {
    if (!finishedWriter) step(150, { stage: "script", text: `Writing the script with ${who}`, fraction: 0.2 });
    if (review === "stop") {
      step(900, { state: "awaiting_review", stage: "finished", text: "Script ready for your review", fraction: 1, finish_ms: null, finished_ms: Date.now() + 900, tokens: 7476, stage_seconds: { script: 0.8 } });
      return job;
    }
  }
  // The production steps, each stopping, telling or passing as the review settings say (rw-core's gates).
  const gates = s5.plan(path, reviews, rows);
  const reported: NonNullable<JobView["stage_reviews"]> = {};
  let t = approved ? 150 : 900;
  const gate = (stage: StageId): boolean => {
    const g = gates.find((x) => x.stage === stage);
    if (!g) return false;
    s5.present(path, g.review);
    reported[stage] = g.review;
    t += 250;
    if (g.stops) {
      step(t, { state: "awaiting_review", stage, text: "", fraction: 1, finish_ms: null, finished_ms: Date.now() + t, stage_reviews: { ...reported }, stage_seconds: { script: 0.8 } });
      return true;
    }
    step(t, { stage_reviews: { ...reported } });
    return false;
  };
  if (gate("storyboard")) return job;
  step((t += 150), { stage: "voice", text: "Voicing line 1 of 3", fraction: 0.45 });
  if (gate("voice") || gate("music")) return job;
  step((t += 600), { stage: "render", text: "Rendering scene 2 of 3 · frame 120 of 218", fraction: 0.8, takes_voiced: 1, takes_reused: 2, lines_done: 3 });
  t += 600;
  if (gate("cut")) return job;
  step((t += 200), {
    state: "done", stage: "finished", text: "Made the film · rendered 1 scene, kept 2", fraction: 1, finish_ms: null, finished_ms: Date.now() + t, rendered: ["s02"], skipped: ["s01", "s03"],
    takes_voiced: 1, takes_reused: 2, duration: 9.87, device: "D3D12: NVIDIA GeForce RTX 4090 Laptop GPU", stage_seconds: { script: 0, voice: 1.2, render: 0.6, join: 0.2 }, stage_reviews: { ...reported },
  });
  return job;
}

/** The sign-in card's Switch provider, simulated: a fresh session on the other provider writes the script. */
function simulateSwitch(path: string, provider: "claude" | "codex", done: (j: JobView) => void): JobView {
  const now = Date.now();
  const who = provider === "claude" ? "Claude" : "Codex";
  const job: JobView = {
    id: `switch-preview-${now}`, film: path, film_name: path.split("\\").pop() ?? "", kind: "switch", provider, review: "stop", state: "running", stage: "script", text: `Switching the writer to ${who}`,
    fraction: 0.1, started_ms: now, updated_ms: now, finish_ms: now + 2000, finished_ms: null, seconds: 0, scenes: [], lines_total: 0, lines_done: 0, takes_voiced: 0, takes_reused: 0,
    rendered: [], skipped: [], device: null, tokens: null, output: null, duration: null, stage_seconds: {}, error: null, question: null, sign_in: null, log: null,
  };
  const step = (ms: number, change: Partial<JobView>) =>
    setTimeout(() => {
      if (stopped.has(job.id)) return;
      Object.assign(job, change, { updated_ms: Date.now(), seconds: (Date.now() - now) / 1000 });
      void emit("film-job", { ...job });
      if (job.state !== "running") done(job);
    }, ms);
  step(200, { text: `Writing the script with ${who} (a fresh session)`, fraction: 0.4 });
  step(900, { state: "done", stage: "finished", text: `${who} wrote the script`, fraction: 1, finish_ms: null, finished_ms: Date.now() + 900, tokens: 9120 });
  return job;
}
const stopped = new Set<string>();

/**
 * ?render=two: the native record holds two test renders on RenderPC that ended
 * while Machines was away: an older one whose outcome is unknown (revision 3)
 * and a newer one that finished (revision 7).
 */
let snapshotAttempted = false;
function renderState(q: URLSearchParams) {
  if (q.get("snapshot") === "unavailable-once" && !snapshotAttempted) {
    snapshotAttempted = true;
    throw new Error("The initial job record is unavailable");
  }
  const started = s4p.renderSnapshot();
  if (started !== undefined) return started;
  if (q.get("render") === "race") return raceState();
  if (q.get("render") !== "two") return { active: [], finished: [] };
  const base = { helper_id: "renderpc", passed: null, frames: [], thumbnails_skipped: 0, cancel: "not_requested", reconciled: null };
  return {
    active: [],
    finished: [
      {
        helper_id: "renderpc",
        request_id: "test-render-old-3f1a",
        finished_at: 1764050100,
        revision: 3,
        result: {
          ...base,
          request_id: "test-render-old-3f1a",
          frames_verified: 0,
          folder: null,
          error: { kind: "result_unknown", title: "The result of that job isn't known", detail: "The connection to RenderPC closed before the job said how it ended.", fix: "Choose Check result." },
        },
      },
      {
        helper_id: "renderpc",
        request_id: "test-render-new-8b2c",
        finished_at: 1764050400,
        revision: 7,
        result: { ...base, request_id: "test-render-new-8b2c", frames_verified: 10, folder: "C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders\\test-render-new-8b2c", error: null },
      },
    ].filter((done) => !dismissed().includes(done.request_id)),
    revision: 7,
  };
}
/** What the screen dismissed from the native record: a dismissed entry is gone from every later snapshot, as on the native side. */
const dismissed = () => (window as unknown as { __dismissed?: string[] }).__dismissed ?? [];

/**
 * ?render=race: the snapshot is taken while a test render on RenderPC is still
 * running (frame 4 of 10, revision 5), and its answer takes a while to arrive.
 * The job ends meanwhile: its render-done event arrives before the snapshot.
 */
async function raceState() {
  const request_id = "test-render-race-5d1e";
  const snapshot = {
    active: [{ helper_id: "renderpc", request_id, started_at: 1764050500, phase: "running", frame: 4, total: 10, message: "", frame_seconds: [1.1, 1.0, 1.2, 1.1], cancel: "not_requested", revision: 5 }],
    finished: [],
    revision: 5,
  };
  setTimeout(() => {
    void emit("render-done", {
      helper_id: "renderpc", request_id, passed: null, frames_verified: 10, frames: [], thumbnails_skipped: 0,
      folder: `C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders\\${request_id}`, cancel: "not_requested", error: null, reconciled: null,
    });
  }, 300);
  await new Promise((r) => setTimeout(r, 1500));
  return snapshot;
}
/** ?reconcile=running: the first Check result on a job finds it still running on the helper; the next finds it finished. */
let reconciledOnce = false;

/**
 * ?listen=slow: the screen's event registrations take two seconds to finish,
 * as they can while the app is busy, so a check can leave Machines while they
 * are pending. Every registration is counted while it is held.
 */
async function slowListeners() {
  const { bridge } = await import("../bridge");
  const w = window as unknown as { __rwListeners?: { live: number; made: number } };
  const count = (w.__rwListeners = { live: 0, made: 0 });
  const slow = <H,>(register: (handler: H) => Promise<() => void>) => (handler: H) =>
    new Promise<() => void>((done) =>
      setTimeout(async () => {
        const stop = await register(handler);
        count.live++;
        count.made++;
        let held = true;
        done(() => {
          if (held) count.live--;
          held = false;
          stop();
        });
      }, 2000),
    );
  bridge.onRenderProgress = slow(bridge.onRenderProgress);
  bridge.onRenderDone = slow(bridge.onRenderDone);
}

/** ?listen=fail: the app refuses the screen's event registrations, so no live progress or end ever reaches it. */
async function failedListeners() {
  const { bridge } = await import("../bridge");
  const refused = () => Promise.reject({ kind: "local", title: "Live updates are unavailable", detail: "The app refused the registration.", fix: "Restart Reelwright." });
  bridge.onRenderProgress = refused;
  bridge.onRenderDone = refused;
}

/**
 * Help > Send a report in the preview: the host (report.rs) builds and redacts the real report, and its
 * Rust tests check the redaction. The preview answers with a report of the same shape from what the
 * window sent, with a user folder shown as %USERPROFILE%, so the dialog can be checked.
 */
let lastReport: PreparedReport | null = null;
function previewReport(client: ReportClient): PreparedReport {
  const w = window as unknown as { __reportClients?: ReportClient[] };
  (w.__reportClients ??= []).push(structuredClone(client));
  let profiles = 0;
  const hide = (t: string) => t.replace(/[A-Z]:\\Users\\[^\\]+/gi, () => (profiles++, "%USERPROFILE%"));
  const signed = (id: string) => client.providers.some((p) => p.id === id && p.signed_in);
  const bundle = {
    schema: "reelwright.diagnostics.v1",
    app: { name: "Reelwright", version: "0.5.0", build: "preview" },
    created: new Date().toISOString().replace(/\.\d+Z$/, "Z"),
    os: { family: "windows", version: "10.0.26300", arch: "x86_64" },
    ai: {
      default_writer: signed("claude") || !signed("codex") ? "claude" : "codex",
      providers: ["claude", "codex"].map((id) => {
        const p = client.providers.find((x) => x.id === id);
        const g = client.programs.find((x) => x.id === id);
        return { id, program_found: g?.found ?? null, program_version: g?.version ?? null, signed_in: p?.signed_in ?? null, state: p?.source ?? null, models: p?.models ?? null };
      }),
    },
    engine: client.engine,
    window: { view: client.view, mode: client.mode },
    jobs: [],
    notices: client.notices.slice(-40).map((n) => ({ at: n.at, text: hide(n.text) })),
  };
  const content = JSON.stringify(bundle, null, 2);
  const stamp = new Date().toISOString().replace(/[-:]/g, "").replace("T", "-").slice(0, 15);
  lastReport = {
    token: `preview-report-${(w.__reportClients ?? []).length}`,
    content,
    bytes: new TextEncoder().encode(content).length,
    limit: 1048576,
    filename: `reelwright-report-${stamp}.json`,
    schema: "reelwright.diagnostics.v1",
    replaced: profiles ? [["folders under a user folder (shown as %USERPROFILE%)", profiles]] : [],
    page: "https://deloresai.com/apps/reelwright/reports",
  };
  return lastReport;
}

export function installPreview() {
  (window as { __RW_PREVIEW__?: boolean }).__RW_PREVIEW__ = true;
  const q = new URLSearchParams(location.search);
  if (q.get("listen") === "slow") void slowListeners();
  if (q.get("listen") === "fail") void failedListeners();
  const empty = q.get("empty") === "1";
  if (q.get("fresh") === "1") {
    try {
      localStorage.clear();
    } catch {
      // nothing remembered
    }
  }
  if (q.get("view")) {
    try {
      const saved = JSON.parse(localStorage.getItem("reelwright.window.v1") ?? "{}");
      localStorage.setItem("reelwright.window.v1", JSON.stringify({ ...saved, view: q.get("view") }));
    } catch {
      // nothing remembered
    }
  }
  const e2e = q.get("e2e") === "1";
  const jobsWanted = q.get("jobs");
  const notes: Record<string, Note[]> = {};
  const reviews: Record<string, ScriptReview> = {};
  const approved = new Set<string>();
  const jobs: JobView[] = [];
  /** A film's scene ids before the preview's scene edits (s5 applies them). */
  /** The scenes a simulated make presents: the sample film's storyboard with its edits, or three plain ones. */
  const rowsOf = (path: string): s5.Row[] => {
    const b = s3.board(path);
    if (b?.scenes.length) return s5.applyScenes(path, b.scenes, s5.newBoardScene).map((x) => ({ id: x.id, narration: x.narration }));
    return baseIds(path).map((id, i) => ({ id, narration: [`The line of scene ${i + 1}.`] }));
  };
  const baseIds = (path: string) => (path.endsWith("Shelf Reset Basics") ? sampleScenes().map((s) => s.id) : ["s01", "s02", "s03"]);
  const sampleLib = rvl.on() ? rvl.library() : library(empty);
  let libraryScans = 0;
  let scanHold: Promise<void> | undefined;
  let releaseScan: (() => void) | undefined;
  const libOps = s3.libraryOps(sampleLib);
  // ?strays=1 (or =busy): a Library an older version left, with films at its top outside every project (0.9.2 moves
  // them into projects at start). With =busy, one of them is in use and stays where it is.
  const strays = q.get("strays");
  if (strays) {
    libOps.stray("Store notes", { minutesAgo: 90 });
    libOps.stray("Launch video", { minutesAgo: 30 });
    libOps.stray("Launch video Short", { shortOf: "Launch video", minutesAgo: 25 });
    if (strays === "busy") libOps.stray("Busy film", { busy: true, minutesAgo: 10 });
  }
  const made = new Set<string>();
  const e3 = q.get("e3") === "1";
  const ready = Promise.all([e2e ? loadReceipt() : null, e3 ? loadE3() : null]);
  // Each film's script revision (rw-core's digest of script.json), and every approval asked for.
  const revisions: Record<string, number> = {};
  const revisionOf = (path: string) => `preview-revision-${revisions[path] ?? 0}`;
  const bump = (path: string) => (revisions[path] = (revisions[path] ?? 0) + 1);
  const approvals: { path: string; reviewed: string | undefined; draft?: string }[] = [];
  let lastReviewed = "";
  /** ?hold=1: a film chat's reply waits for __rwPreview.finishChat(), so the running message can be looked at. */
  let releaseChat: (() => void) | undefined;
  /** Every film_make and writer_switch asked for, with its arguments (the writer's choices). */
  const makes: { cmd: string; args: Record<string, unknown> }[] = [];
  /**
   * Every writer turn the engine would start (rw-agents film.rs): a writer_switch starts one on the
   * other provider; a make starts one unless it carries on a switched request that already wrote the
   * draft with exactly that request's options (none given: the switch's defaults), which goes to review.
   */
  const writerRuns: { cmd: string; provider: string }[] = [];
  const switchedDone = new Set<string>();
  /**
   * Ask for changes on a pending first draft (0.3.1, director_send_for_draft): the
   * Director revises exactly the displayed revision, which gets a new one. With
   * ?draftstale=1 the draft changes elsewhere first, and the engine refuses the edit.
   */
  let draftN = 0;
  // The launch film's first two confirmed edits had different validation errors. Only the third applied.
  const applyReplies = [
    { status: "refused", message: "Choose a path under /script, /style, /brand or /aspect_ratio." },
    { status: "refused", message: "Write one complete sentence with final punctuation and spell out numbers." },
    { status: "applied" },
  ] as const;
  const applyQuestion = (rid: string, i: number) => ({
    id: `${rid}-q${i + 1}`, source: "film_edit_confirmation", scene_id: null, allow_text: false,
    text: "Confirm this operation under the current film settings.", target: { command: "revise_pending_draft" },
    options: ["Apply this edit", "Keep the film unchanged"], answer: "Apply this edit", result: applyReplies[i],
  });
  const confirmations = new Map<string, () => void>();
  const draftTurn = async (args: Record<string, unknown>): Promise<DirectorTurn> => {
    const path = String(args.path);
    const r = await reviewOf(path);
    const shown = String(args.draftRevision);
    const questions = [];
    if (q.get("applyoutcome") === "live") {
      const rid = String(args.requestId);
      for (let i = 0; i < applyReplies.length; i++) {
        const exchange = applyQuestion(rid, i);
        const answer = new Promise<void>((resolve) => confirmations.set(exchange.id, resolve));
        await emit("director-event", { film: path, event: { event: "NeedsAnswer", stage: "director", status: "awaiting_user",
          provider: args.provider, request_id: rid, question_id: exchange.id, question: exchange.text, target: exchange.target,
          source: exchange.source, options: exchange.options, allow_text: exchange.allow_text, scene_id: exchange.scene_id } });
        await answer;
        await emit("director-event", { film: path, event: { event: "director_edit_result", request_id: rid,
          question_id: exchange.id, result: exchange.result } });
        questions.push(exchange);
      }
    }
    if (q.get("draftstale") === "1" && r.draft && r.draft.revision === shown) r.draft.revision = `${"e".repeat(8)}${shown.slice(8)}`;
    await new Promise((go) => setTimeout(go, 350));
    const ok = r.gate.state === "draft" && r.draft?.revision === shown;
    const next = `${(++draftN).toString(16).padStart(8, "0")}${shown.slice(8)}`;
    if (ok && r.draft) {
      r.draft.revision = next;
      r.title = "A Closer Look";
      // ?draftadvance=1: the draft changes again elsewhere right after the Director's confirmed change.
      if (q.get("draftadvance") === "1") r.draft.revision = `ffffffff${shown.slice(8)}`;
    }
    // ?draftlimit=1: the Director changed the draft, then its plan's usage limit stopped the rest of the message.
    const limited = ok && q.get("draftlimit") === "1";
    return {
      request_id: String(args.requestId), provider: String(args.provider), status: limited ? "provider_limit" : "done", started_ms: Date.now(), text: String(args.text),
      ...(limited ? { resets_at: "2026-12-02T23:33:00Z", reset_hint: null } : {}),
      reviewed_draft_revision: shown,
      reply: ok ? "Retitled the opening A Closer Look. The changed draft waits for your approval." : "The draft changed before I could edit it, so I changed nothing. Review the current draft and ask again.",
      attachments: [], options: { model: null, effort: null, behavior: String(args.behavior) }, model: null, effort: null, tokens: 3100, questions, sign_in_reason: null, error: null,
      edits: ok ? [{ call_id: "call-1", command: "revise_pending_draft", draft_revision: next }] : [],
    };
  };
  /** ?dlimit=provider: that provider's first Director message stops at its plan's usage limit (0.3.1). */
  let dlimited = false;
  // Native receipts from a committed file change followed by a failed index or state write.
  const addedBeforeIndex = { call_id: "import", command: "asset_add", index_updated: false,
    message: "The asset was added. Check the asset folder and refresh the asset index." };
  const removedBeforeIndex = { call_id: "remove", command: "asset_remove", index_updated: false,
    message: "The asset was removed. Close any file using the index, then refresh the asset index." };
  const assetScenarios = {
    mixed: [addedBeforeIndex, removedBeforeIndex, { call_id: "mix", command: "set_mix" }],
    import: [addedBeforeIndex],
    existing: [{ call_id: "index-only", command: "asset_add", added: false }],
    refresh: [{ call_id: "refresh", command: "asset_index" }],
    absent: [{ call_id: "already-absent", command: "asset_remove", removed: false }],
    legacy: [{ call_id: "old", command: "asset_add" }],
  } satisfies Record<string, { call_id: string; command: string; added?: boolean; removed?: boolean }[]>;
  const partialAssets = assetScenarios[q.get("partialassets") as keyof typeof assetScenarios] ?? [];
  /**
   * Files on this pretend disk (0.3.1 review): what each path holds now, and the copies the engine took
   * into the film's attachments folder, by content ID (rw-agents attachments.rs). A Director send reads
   * each path once and records receipts; a picked file can change afterwards without touching the copy.
   */
  const disk = new Map<string, string>();
  const keptCopies = new Map<string, string>();
  let restaged = 0;
  const contentId = (content: string) => {
    let h = 0x811c9dc5;
    let out = "";
    for (let round = 0; out.length < 64; round++) {
      for (const ch of `${round}:${content}`) h = Math.imul(h ^ ch.charCodeAt(0), 0x01000193) >>> 0;
      out += h.toString(16).padStart(8, "0");
    }
    return out.slice(0, 64);
  };
  const receiptsOf = (paths: unknown) =>
    ((paths as string[] | undefined) ?? []).map((path) => {
      const name = path.split(/[\\/]/).pop() ?? path;
      const content = disk.get(path) ?? `picked:${path}`;
      const id = contentId(content);
      keptCopies.set(id, content);
      return { id, name, path: `attachments/${id}.${name.split(".").pop()?.toLowerCase() ?? "bin"}`, media_type: "text/csv", bytes: content.length };
    });
  // Second opinions: each film's latest job, its saved reviews by revision, and every Apply (with its attribution).
  const opinionJobs: Record<string, OpinionJob> = {};
  const opinionSaved: Record<string, Record<string, OpinionReport>> = {};
  const opinionApplies: { path: string; revision: string; index: number; sentence: string; suggested_by: string; applied_by: string }[] = [];
  const undoable: { path: string; sentence: string; before: string; label: string; review?: string; index?: number }[] = [];
  // rw_studio::opinion: the script revisions reached only by applying (and undoing) findings of one saved review.
  // While the script is at one of them, that review is not stale and its other findings can still be applied.
  const ownApplied: Record<string, { review: string; revs: Set<string>; indices: number[] }> = {};
  let opinionCount = 0;
  const opinionWanted = q.get("opinion");
  const opinionStarts: { path: string; enabled: boolean }[] = [];
  /** Who wrote each film made in this preview (the sample films were written by Codex). */
  const writers: Record<string, "claude" | "codex"> = {};
  const writerOf = (path: string): "claude" | "codex" => writers[path] ?? "codex";
  const reviewerOf = (path: string): "claude" | "codex" => (writerOf(path) === "codex" ? "claude" : "codex");
  const nameOfProvider = (p: string) => (p === "claude" ? "Claude" : "Codex");
  /** The reviewer's findings on the sample script (Codex wrote it; Claude reads it). No numerals in a suggested line, as rw-agents requires. */
  const findingsFor = (path: string, revision: string): OpinionReport => ({
    revision,
    writer: writerOf(path),
    provider: reviewerOf(path),
    verdict: "revise",
    findings: path.endsWith("Shelf Reset Basics")
      ? [
          { line: { scene_id: "s06", sentence_id: "s06-n002" }, severity: "blocking", issue: "The brief gives two cost figures and does not say which is the cost total, so this line states one of them as fact.", suggested_text: "Last year that cost closed at a figure the brief still has to confirm, and every line of it started as a guess about a day like this one." },
          { line: { scene_id: "s05", sentence_id: "s05-n001" }, severity: "suggestion", issue: "The scene before talks about loaves on an order; saying so here links the two for the viewer.", suggested_text: "Count the ordered loaves that left with the customer." },
          { line: { scene_id: "s10" }, severity: "suggestion", issue: "Scene 10 asks the scene 09 questions again; the film loses nothing without the repeat." },
        ]
      : [{ line: { scene_id: "s01", sentence_id: "s01-n001" }, severity: "suggestion", issue: "Open on the customer, not the counter.", suggested_text: "A customer walks up with a list." }],
  });
  const saveOpinion = (path: string, report: OpinionReport) => ((opinionSaved[path] ??= {})[report.revision] = report);
  const finishOpinion = (path: string, id: string, state: OpinionJob["state"], message: string | null = null) => {
    const job = opinionJobs[path];
    if (!job || job.id !== id || job.state !== "running") return;
    if (state === "done") saveOpinion(path, findingsFor(path, job.revision));
    Object.assign(job, { state, message, finished_ms: Date.now() });
    void emit("second-opinion", { film: path, job: { ...job } });
  };
  const legacyDrafts = new Map<string, string | null>();
  const archiveCalls: { path: string; revision: string }[] = [];
  let releaseArchive: (() => void) | undefined;
  let releaseRestage: (() => void) | undefined;
  let reviewWriteBlocked = q.has("blockreviewsave");
  // Each film's view file, edit/view.json (0.9.0): what the Scopes dock shows; the film last read.
  const viewFiles = new Map<string, unknown>();
  let viewFilm = "";
  // For the headless checks only (this file is never in the app): change things behind the interface's back.
  // Show in folder (harness_reveal): the files Explorer was asked to select, oldest first.
  const revealed: { path: string; relative: string }[] = [];
  // Every file a player link was asked for (harness_media), oldest first.
  const mediaAsked: { path: string; file: string }[] = [];
  (window as { __rwPreview?: unknown }).__rwPreview = {
    /** The files Show in folder asked Explorer to select: the film's folder and the file from it. */
    revealed: () => structuredClone(revealed),
    /** The files a player link was asked for: the film's folder and the file from it. */
    mediaAsked: () => structuredClone(mediaAsked),
    /** The edit timeline's pretend disk and calls (preview/timeline.ts). */
    ...tlp.hooks,
    /** The camera and screen recorder (preview/capture.ts), and the chat changing a mic clip's sidecar. */
    ...capp.hooks,
    chatChangesClip: s4p.chatChangesClip,
    /** The film's chat writes its view file (edit/view.json); the watcher tells the Studio. */
    chatWritesView: (view: unknown, path = viewFilm) => {
      viewFiles.set(path, structuredClone(view));
      void emit("view-changed", { path, view });
    },
    /** What a film's view file holds (null without one). */
    viewFile: (path = viewFilm) => structuredClone(viewFiles.get(path) ?? null),
    /** Finish's settings files and the chat's writes to them (preview/finishfile.ts). */
    ...ffp.hooks,
    /** film.json's own values and the chat's writes to them (preview/film02.ts). */
    ...f02.hooks,
    ...rvl.hooks,
    /** Another editor changes a line of the script on disk; the review on screen still shows the old one. */
    editScriptElsewhere: async (text: string, path = lastReviewed) => {
      const r = await reviewOf(path);
      const line = r.scenes.flatMap((s) => s.lines)[0];
      if (line) line.text = text;
      bump(path);
    },
    approvals: () => structuredClone(approvals),
    /** Explorer's Restore puts a deleted film back in the Library folder (the next library_scan finds it). */
    restoreFilm: (name: string) =>
      void sampleLib.films.unshift({ id: name, selection_id: sampleSelectionId(`restored ${name}`), name, project: null, path: `${ROOT}\\${name}`, status: "made", seconds: 64, scenes: 4, edited_ms: Date.now() }),
    /** How many times the Library folder was scanned. */
    libraryScans: () => libraryScans,
    /** The next scans wait until finishScan, as a slow folder would. */
    holdScan: () => void (scanHold = new Promise<void>((done) => (releaseScan = done))),
    /** ?strays=busy: the film in use is free again (its stage ended). */
    freeFilm: (name: string) => libOps.freeFilm(name),
    emptyProject: (name: string) => libOps.emptyProject(name),
    finishScan: () => { releaseScan?.(); scanHold = releaseScan = undefined; },
    archives: () => structuredClone(archiveCalls),
    replaceLegacy: (path: string) => legacyDrafts.set(path, "c".repeat(64)),
    finishArchive: () => { releaseArchive?.(); releaseArchive = undefined; },
    /** ?hold=1: the film chat's running message ends with its reply (false while it hasn't all its steps yet). */
    finishChat: () => {
      const release = releaseChat;
      releaseChat = undefined;
      release?.();
      return !!release;
    },
    /** What a file holds on the pretend disk (0.3.1 review: the bytes a Director send carried). */
    contentOf: (path: string) => disk.get(path) ?? null,
    /** The user edits a picked or staged file in place after sending it. */
    editFile: (path: string, content: string) => void disk.set(path, content),
    /** The copies the engine kept for a film's messages disappear (a damaged film folder). */
    dropKept: () => keptCopies.clear(),
    restageWaiting: () => !!releaseRestage,
    finishRestage: () => { releaseRestage?.(); releaseRestage = undefined; },
    /** A newer writer request is paused for the film than the one an older card names. */
    pauseWriter: (path: string, request: string, provider = "claude") => void pausedWriter.set(path, { request, provider }),
    /** Every film_make and writer_switch with its arguments (0.3.1: the writer's time limit, a resumed request). */
    makes: () => structuredClone(makes),
    /** Every writer turn the engine would start (see writerRuns above). */
    writerRuns: () => structuredClone(writerRuns),
    restoreReviewWrite: () => { reviewWriteBlocked = false; },
    /** The pending first draft is replaced elsewhere (a new revision), as between Ask for changes and Send. */
    replaceDraft: () => {
      const now: string[] = [];
      for (const r of Object.values(reviews))
        if (r.gate.state === "draft" && r.draft) now.push((r.draft.revision = `${"d".repeat(8)}${r.draft.revision.slice(8)}`));
      return now;
    },
    /** Every music and mix call (preview/sound.ts). */
    soundCalls: () => snd.previewSoundCalls(),
    /** The film chats' turns sent (harness_send), oldest first: the text, when, and the model and effort. */
    harnessSends: () => structuredClone(harnessSends),
    /** Answers sent to questions Claude Code showed (harness_live_answer): the question and the choice. */
    liveAnswers: () => structuredClone(liveAnswers),
    /** A provider's model list changes (a new model, say): the app sees it at its next read of providers_list. */
    providerModels: (id: string, models: Provider["models"] | null) => void (models ? listed.set(id, structuredClone(models)) : listed.delete(id)),
    /** Codex refuses this model when a film chat sends it (null: no longer). */
    refuseModel: (id: string, refusal: { code: string; message: string } | null) => void (refusal ? refusing.set(id, refusal) : refusing.delete(id)),
    /** How many times the app has read the model lists (providers_list). */
    modelReads: () => modelReads,
    /** The next reads of a provider's lists fail ("unreadable"), or find it signed out ("signed-out"); null: they work again. */
    providerRead: (id: string, how: "unreadable" | "signed-out" | null) => void (how ? reads.set(id, how) : reads.delete(id)),
    /** The film last opened. */
    filmOpened: () => filmOpened,
    /** The chat sets the film mix's narration level (preview/sound.ts), as `rw film mix` would. */
    chatSetsNarration: (path: string, gain: number) => snd.chatChangesMix(path, (m) => void (m.narration = { ...m.narration, gain })),
    mixNow: (path: string) => snd.mixNow(path),
    /** Every Director text sent (with its preamble) and every tray and asset call (preview/tray.ts). */
    tray: () => trayp.previewTray(),
    /** The running job says how far it has got (its next frame, or `text`), as the engine's film-job does. */
    jobAdvances: (text?: string) => {
      const j = jobs.find((x) => x.state === "running");
      if (!j) return null;
      j.text = text ?? j.text.replace(/frame (\d+) of/, (_m, n: string) => `frame ${Number(n) + 1} of`);
      j.updated_ms = Date.now();
      void emit("film-job", structuredClone(j));
      return j.text;
    },
    /** The film engine's lock on a film's assets: hold each index read for a while, or refuse the next adds as busy. */
    assetLock: (o: Parameters<typeof trayp.assetLock>[0]) => trayp.assetLock(o),
    /** A chat deletes an original in assets/, or writes another file in its place (rw_core::originals). */
    outsideChange: (path: string, file: string, how: "deleted" | "changed") => trayp.outsideChange(path, file, how),
    /** Every timeline and transcript call with its answer, and the edit as it is now (preview/transcript.ts). */
    transcript: (path?: string) => txp.previewTranscript(path),
    /** The chat saves the edit behind the window's back. */
    chatEdit: (path: string) => txp.previewChatEdit(path),
    /** Every production-step approval asked for, with the revision it sent. */
    stageApprovals: () => s5.previewApprovals(),
    /** The window's mode each Director message carried. */
    directorModes: () => s5.directorModes(),
    /** Every Auto/Manual switch that reached a running Director message (director_mode). */
    directorSwitches: () => s5.directorSwitches(),
    /** The film's folder is replaced by another folder between the Library scan and Delete. */
    replaceFilm: (path: string) => libOps.replace(path),
    pendingDeletes: () => libOps.pendingCount(),
    recycled: () => libOps.recycled(),
    /** Every Make a Short asked of the host (0.9.2): the film, the project, the name and the cut (shape, window, part). */
    shorts: () => libOps.shorts(),
    /** Each film of a delete takes this long to reach the Recycle Bin (0.8.1 checks: Keep the rest mid-batch). */
    recycleHold: (ms: number) => libOps.recycleHold(ms),
    /** The app isn't asked to close its open film when a delete reaches it, and the delete waits `ms` for it (0: as the host). */
    recycleUnanswered: (ms: number) => libOps.recycleUnanswered(ms),
    /** Every second-opinion Apply: the line, the review's revision and who suggested and applied it. */
    opinionApplies: () => structuredClone(opinionApplies),
    /** Every second opinion started: its film and whether it was asked with enabled true. */
    opinionStarts: () => structuredClone(opinionStarts),
  };
  const reviewOf = async (path: string): Promise<ScriptReview> => {
    await ready;
    if (!reviews[path]) {
      const real = isE2E(path) ? e2eReview() : null;
      reviews[path] = structuredClone(
        real ??
          (path.endsWith("Shelf Reset Basics")
            ? isDraftGate() ? draftReview(path) : sampleReview(path)
            : { path, title: null, words: 0, seconds: 0, estimated: true, changes: 0, baseline: "draft", scenes: [], gate: { state: "none", policy: "stop", approved_once: false, brief_changed: false, script_done: false, provider: null, tokens: null } }),
      ) as ScriptReview;
    }
    return reviews[path];
  };
  mockIPC(
    async (cmd, payload) => {
      const args = (payload ?? {}) as Record<string, unknown>;
      await ready;
      // An applied second-opinion line is the newest edit until it is undone: answered before slice 5's own edit stack.
      if ((cmd === "film_undo" && !args.redo) || cmd === "film_undo_state") {
        const last = undoable.filter((u) => u.path === String(args.path)).at(-1);
        if (last && cmd === "film_undo_state") return { undo: `Undo ${last.label}`, redo: null };
        if (last) {
          undoable.splice(undoable.lastIndexOf(last), 1);
          const r = await reviewOf(last.path);
          for (const sc of r.scenes)
            for (const l of sc.lines)
              if (l.id === last.sentence) {
                l.text = last.before;
                if (l.was === l.text) l.was = null;
              }
          r.changes = r.scenes.flatMap((x) => x.lines).filter((l) => l.was).length;
          bump(last.path);
          const own = ownApplied[last.path];
          if (own && last.review === own.review) {
            own.indices = own.indices.filter((i) => i !== last.index);
            own.revs.add(revisionOf(last.path));
          }
          return `Undid the ${last.label}`;
        }
      }
      // The tray and the asset bin (0.3); a Director message is recorded, and a guided one answered, here.
      const reviewed = rvl.answer(cmd, args);
      if (reviewed !== undefined) return reviewed;
      const tray = trayp.answer(cmd, args);
      if (tray !== undefined) return await tray;
      // Edit by transcript (0.7.0): the sample edit, its words, suggestions and cuts.
      const words = txp.answer(cmd, args);
      if (words !== undefined) return await words;
      if (cmd === "director_send" && args.draftRevision) return await draftTurn(args);
      if (cmd === "director_send" && q.get("dlimit") === args.provider && !dlimited) {
        dlimited = true;
        await new Promise((go) => setTimeout(go, 300));
        return {
          request_id: String(args.requestId), provider: String(args.provider), status: "provider_limit", started_ms: Date.now(), text: String(args.text), reply: null,
          attachments: receiptsOf(args.attachments), options: { model: null, effort: null, behavior: String(args.behavior) }, model: null, effort: null, tokens: null, questions: [], sign_in_reason: null, error: null,
          // ?dlimitedits=1: the Director had already changed a line before the limit stopped it.
          edits: q.get("dlimitedits") === "1" ? [{ call_id: "call-1", command: "set_sentence_text", entry: { command: "set_sentence_text", actor: "director", scene_id: "s01", sentence_id: "s01-n001" } }] : q.get("dlimitedits") === "asset" ? [{ call_id: "call-1", command: "asset_remove", removed: true }] : partialAssets,
          resets_at: "2026-12-02T23:33:00Z", reset_hint: null,
        } satisfies DirectorTurn;
      }
      if (cmd === "film_make" || cmd === "writer_switch") makes.push({ cmd, args: structuredClone(args) });
      // A card's Try again resumes only the paused request it names, on its own provider (rw_studio::make::check_resume).
      if (cmd === "film_make" && args.resume) {
        const paused = pausedWriter.get(String(args.path));
        if (!paused || paused.request !== args.resume)
          throw { kind: "stale_request", title: "This card is for an earlier script request", detail: "The film's writer has moved on since this card appeared, so nothing was sent.", fix: "Use the newest card in the chat, or make the film again." };
        if (paused.provider !== args.provider)
          throw { kind: "stale_request", title: "That script request is paused on the other provider", detail: "Try again resumes it where it began, so nothing was sent.", fix: "Use the card's other button to move it, or make the film again." };
        pausedWriter.delete(String(args.path));
      }
      if (cmd === "writer_switch") {
        writerRuns.push({ cmd, provider: String(args.provider) });
        switchedDone.add(String(args.path));
      }
      if (cmd === "film_make" && !args.completed && !approved.has(String(args.path))) {
        const w = (args.writer as Writer | null) ?? null;
        const plain = !w || (!w.model && !w.effort && w.behavior !== "do" && !w.attach.length && w.script_timeout_seconds == null);
        if (!(switchedDone.delete(String(args.path)) && plain)) writerRuns.push({ cmd, provider: String(args.provider) });
      }
      if (cmd === "harness_reveal") {
        revealed.push({ path: String(args.path), relative: String(args.relative) });
        return null;
      }
      if (cmd === "harness_media") mediaAsked.push({ path: String(args.path), file: String(args.file) });
      // The edit timeline (0.7.0, preview/timeline.ts), before the clip media and levels below.
      const edit = await tlp.answer(cmd, args);
      if (edit !== undefined) return edit;
      const finishSettings = ffp.answer(cmd, args);
      if (finishSettings !== undefined) return finishSettings;
      const two = await f02.answer(cmd, args);
      if (two !== undefined) return two;
      const taking = await capp.answer(cmd, args);
      if (taking !== undefined) return taking;
      const four = await s4p.answer(cmd, args);
      if (four !== undefined) return four;
      const music = snd.answer(cmd, args, s5.presentMusic);
      if (music !== undefined) return await music;
      const five = await s5.answer(cmd, args, baseIds);
      if (five !== undefined) return five;
      switch (cmd) {
        case "library_scan": {
          libraryScans++;
          if (scanHold) await scanHold;
          for (const real of [e2e ? e2eFilm() : null, e3 ? e3Film() : null]) if (real && !sampleLib.films.some((f) => f.path === real.path)) sampleLib.films.unshift(real);
          // Each film's review, as its film.json has it (0.9.2).
          const scanned = structuredClone(sampleLib);
          for (const f of scanned.films) Object.assign(f, f02.approvalOf(f.path));
          return scanned;
        }
        case "library_location":
          return s3.location();
        case "library_location_pick":
          return null;
        case "library_short_source": {
          // As the host: the film's edit as it is, its picture size and its length; none for a film with no edit.
          const tl = tlp.editStore.get(String(args.path))?.timeline;
          const ends = (tl?.tracks ?? []).flatMap((t) => t.items).map((it) => it.at + (it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration));
          return tl ? { edit: true, width: tl.width, height: tl.height, seconds: Math.max(0, ...ends) } : { edit: false, width: 0, height: 0, seconds: 0 };
        }
        case "library_duplicate":
          return libOps.duplicate(args);
        case "library_rename":
          return libOps.rename(args);
        case "library_move":
          return libOps.move(args);
        case "library_archive":
          return libOps.archive(args);
        case "library_prepare_recycle":
          return libOps.prepareRecycle(args);
        case "library_recycle_confirmed":
          return libOps.recycleConfirmed(args);
        case "library_recycle_cancel":
          return libOps.recycleCancel(args);
        case "library_recycle_closed":
          return libOps.recycleClosed(args);
        case "library_search":
          return libOps.search(args);
        case "library_recents":
          return libOps.recents();
        case "film_board": {
          if (isE3(String(args.path))) return e3Board();
          const b = s3.board(String(args.path));
          if (b) b.scenes = s5.applyScenes(String(args.path), b.scenes, s5.newBoardScene);
          return b;
        }
        case "audio_review":
          return isE3(String(args.path)) ? e3Audio() : s5.audio(String(args.path), s3.audio(String(args.path)));
        case "pronounce_clips":
          return [s3.clipFor(String(args.path), "GIF")];
        case "pronounce_clip_pick":
          return s3.clipFor(String(args.path), String(args.word));
        case "pronounce_rank":
          return new Promise((r) => setTimeout(() => r(s3.ranking(String(args.path), String(args.word), String(args.clip), args.candidates as string[])), 1200));
        case "pronounce_pick":
          return 2;
        case "attachments_pick":
          return [];
        case "attachment_stage": {
          const name = String(args.name);
          // As rw_studio::attach: an SVG goes as its code, up to 4 MB.
          const svg = /\.svg$/i.test(name);
          const big = svg && Number(args.bytes) > 4 * 1024 * 1024;
          disk.set(`C:\\Users\\you\\AppData\\Local\\DeloresStudio\\Reelwright\\inbox\\1\\${name}`, `${name} as dropped (${Number(args.bytes)} bytes)`);
          return {
            path: `C:\\Users\\you\\AppData\\Local\\DeloresStudio\\Reelwright\\inbox\\1\\${name}`, name, bytes: Number(args.bytes), supported: !big && !/\.(exe|zip)$/i.test(name),
            note: big ? "SVG files over 4 MB cannot be sent" : svg ? "The session reads its code; attach a PNG too if it should see the drawing" : null,
          };
        }
        case "attachments_restage": {
          if (q.has("holdrestage")) await new Promise<void>((done) => { releaseRestage = done; });
          // As rw_studio::attach::restage: each kept copy, checked by its content ID, under its own name.
          const out = [];
          for (const k of (args.kept as { id: string; name: string; bytes: number }[]) ?? []) {
            const content = keptCopies.get(k.id);
            if (content === undefined || contentId(content) !== k.id)
              throw { kind: "refused", title: "A file this message carried is gone", detail: `${k.name} is no longer kept with this film, or it changed, so the message cannot be sent again exactly as it was.`, fix: "Write the message again and attach the file again." };
            const path = `C:\\Users\\you\\AppData\\Local\\DeloresStudio\\Reelwright\\inbox\\r${++restaged}\\${k.name}`;
            disk.set(path, content);
            out.push({ path, name: k.name, bytes: k.bytes, supported: true, note: null });
          }
          return out;
        }
        case "question_answer": {
          const away = detachedAt.get(String(args.questionId));
          if (away && (q.get("answerask") === "1" || q.get("answerask") === "immediate")) {
            // rw-agents answer with no make running: the writer takes the answer, asks again and waits for it.
            detachedAt.delete(String(args.questionId));
            const finish = () => {
              const request = "1764100000123456791";
              const draft = draftReview(away.path);
              draft.title = "The draft the writer finished";
              completedWriter.set(away.path, { ...away, request, draft });
              return { ok: true, status: "done", stage: "script", provider: away.provider, request_id: request };
            };
            if (q.get("answerask") === "immediate") return finish();
            const next = `${String(args.questionId).split("-q")[0]}-q2`;
            asked.set(next, () => {
              const row = finish();
              setTimeout(() => void emit("writer-answer", { film: away.path, row }), 400);
            });
            return { ok: true, status: "awaiting_user", event: "NeedsAnswer", stage: "script", provider: away.provider, request_id: "1764100000123456791", question_id: next, question: "Which logo should the end card show?", options: ["The round logo", "The wordmark"], allow_text: true, source: "ask_user" };
          }
          if (away) {
            // rw-agents answer with no make running: the writer takes the answer and is paused at its limit.
            detachedAt.delete(String(args.questionId));
            const request = "1764100000123456790";
            pausedWriter.set(away.path, { request, provider: away.provider });
            const limit = { provider: away.provider, resets_at: "2026-12-02T23:33:00Z", reset_hint: null, request_id: request };
            return { ok: true, status: "provider_limit", code: "usage_limit_exceeded", stage: "script", provider: away.provider, request_id: request, resets_at: limit.resets_at, limit };
          }
          const go = asked.get(String(args.questionId));
          if (!go) throw { kind: "refused", title: "The writer is no longer waiting for this answer", detail: "The question was answered or the request ended.", fix: "Make the film again if it stopped." };
          asked.delete(String(args.questionId));
          go();
          return { ok: true, status: "answer_routed", question_id: args.questionId, stage: "script", provider: "codex" };
        }
        case "director_send": {
          // ?drefuse=1: after the limited message, the engine refuses the next one (another message runs).
          if (q.get("drefuse") === "1" && dlimited) throw { kind: "busy", title: "The Director is still answering", detail: "One message at a time runs for a film.", fix: "Wait for the answer, or press Stop." };
          // The engine's receipts for the files: the copies it took, by content ID.
          const turn = await s3.directorSend(args);
          turn.attachments = receiptsOf(args.attachments);
          return turn;
        }
        case "director_answer":
          if (confirmations.has(String(args.questionId))) {
            confirmations.get(String(args.questionId))!();
            confirmations.delete(String(args.questionId));
            return;
          }
          return s3.directorAnswer(args);
        case "director_stop":
          return s3.directorStop(args);
        case "director_mode":
          return s3.directorMode(args);
        case "director_usage":
          return s3.directorUsage(String(args.path));
        case "library_film_details":
          return f02.withSubtitles(String(args.path), details(String(args.path)));
        case "film_open": {
          const path = String(args.path);
          filmOpened = path;
          if (isE2E(path)) return await e2eOpen();
          if (isE3(path)) return e3Open();
          const name = path.split("\\").pop() ?? "";
          if (name === "Shelf Reset Basics") return { path, name, title: name, scenes: s5.retime(s5.applyScenes(path, stageBusy(sampleScenes()), s5.newSceneView)), seconds: 612 };
          if (name === "Parts counter intro") return { path, name, title: name, scenes: shortScenes(), seconds: 58 };
          // A film made in the preview has no script yet, as in the app.
          if (made.has(path)) return { path, name, title: null, scenes: [], seconds: null };
          return { path, name, title: null, scenes: sampleScenes().slice(0, 6).map((s) => ({ ...s, chapter: undefined })), seconds: null };
        }
        case "library_new_film": {
          const f = libOps.newFilm(args, sampleSelectionId(`new ${args.name} ${Date.now()}`));
          made.add(f.path);
          return structuredClone(f);
        }
        case "library_gather":
          return libOps.gather();
        case "library_new_project":
          return libOps.newProject(args);
        case "library_rename_project":
          return libOps.renameProject(args);
        case "library_recycle_project":
          return libOps.recycleProject(args);
        case "film_brief":
          return `# ${String(args.path).split("\\").pop()}\n`;
        case "film_brief_set":
          return null;
        case "providers_list": {
          // ?providers=one: only Claude is signed in (one subscription is always enough; no second opinion is offered).
          // ?claude=signedout|expired|missing: Claude Code is not signed in, has an expired sign-in, or is not installed (Codex stays signed in).
          // A provider signed in with Sign in (ai_login_*) reads as signed in from then on.
          const claude = signedInNow.has("claude") ? null : q.get("claude");
          const out = (p: (typeof PROVIDERS)[number]) => ({ ...p, signed_in: false, models: [], source: claude === "expired" ? "Sign-in expired" : claude === "missing" ? "Model catalog unavailable" : "Sign-in required" });
          // With both, neither is signed in (Auto then names Claude, the default).
          modelReads++;
          const sample = PROVIDERS.map((p) => (listed.has(p.id) ? { ...p, models: structuredClone(listed.get(p.id)!) } : p));
          let list = claude && claude !== "ok" ? sample.map((p) => (p.id === "claude" ? out(p) : p)) : sample;
          if (q.get("providers") === "one" && !signedInNow.has("codex")) list = list.map((p) => (p.id === "codex" ? { ...p, signed_in: false, models: [], source: "Sign-in required" } : p));
          if (reads.size) list = list.map((p) => (reads.has(p.id) ? { ...p, signed_in: false, models: [], source: reads.get(p.id) === "unreadable" ? "Model catalog unavailable" : "Sign-in required" } : p));
          return list;
        }
        case "ai_login_start": {
          const id = args.id === "codex" ? "codex" : "claude";
          const name = (p: string) => (p === "codex" ? "Codex" : "Claude Code");
          if (previewLogin && loginWaits(previewLogin)) {
            if (previewLogin.provider === id) return { ...previewLogin };
            throw { kind: "busy", title: `The ${name(previewLogin.provider)} sign-in is still open`, detail: "Reelwright signs in to one program at a time.", fix: `Finish or cancel the ${name(previewLogin.provider)} sign-in, then try again.` };
          }
          signinHooks.starts.push(id);
          const view: LoginView = { provider: id, phase: "starting", why: null, page: false, can_paste: false, refused: 0, said: null, limit_seconds: 600 };
          previewLogin = view;
          previewPage = null;
          setTimeout(() => {
            if (previewLogin !== view) return;
            previewPage = id === "claude" ? "https://claude.ai/oauth/authorize?state=preview-page-state" : "https://auth.openai.com/oauth/authorize?state=preview-page-state";
            previewLogin = { ...view, phase: "waiting", page: true, can_paste: id === "claude" };
          }, 300);
          return { ...view };
        }
        case "ai_login_state":
          return previewLogin ? { ...previewLogin } : null;
        case "ai_login_code": {
          const v = previewLogin;
          if (!v || !loginWaits(v) || !v.can_paste) throw { kind: "ended", title: "This sign-in has ended", detail: "It is not waiting for a code any more.", fix: "Start the sign-in again." };
          signinHooks.codes++;
          const right = String(args.code).trim() === PREVIEW_CODE;
          const checking: LoginView = { ...v, phase: "checking", said: null };
          previewLogin = checking;
          setTimeout(() => {
            if (previewLogin !== checking) return;
            if (right) {
              previewLogin = { ...checking, phase: "signed_in" };
              signedInNow.add(checking.provider);
            } else previewLogin = { ...checking, phase: "waiting", refused: checking.refused + 1, said: "That doesn't look like the full code. Copy all of it, including the # in the middle." };
          }, 400);
          return { ...checking };
        }
        case "ai_login_cancel":
          if (previewLogin && loginWaits(previewLogin)) {
            signinHooks.cancels++;
            previewLogin = { ...previewLogin, phase: "cancelled" };
          }
          return previewLogin ? { ...previewLogin } : null;
        case "ai_login_open_page":
          if (!previewPage || !previewLogin || !loginWaits(previewLogin)) throw { kind: "ended", title: "The sign-in page is not open", detail: "This sign-in has ended.", fix: "Start the sign-in again." };
          signinHooks.pages.push(previewPage);
          return null;
        case "ai_programs":
          return [
            { id: "claude", name: "Claude Code", found: q.get("claude") !== "missing", version: q.get("claude") === "missing" ? null : "2.1.330", install_page: "https://code.claude.com/docs/en/setup" },
            { id: "codex", name: "Codex", found: true, version: "0.166.0-alpha.5.1", install_page: "https://developers.openai.com/codex" },
          ];
        case "open_install_page": {
          const w = window as unknown as { __installPages?: string[] };
          (w.__installPages ??= []).push(String(args.id));
          return null;
        }
        case "report_prepare":
          return previewReport(args.client as ReportClient);
        case "report_save": {
          const w = window as unknown as { __reportSaves?: string[] };
          (w.__reportSaves ??= []).push(String(args.token));
          const shown = lastReport;
          if (!shown || args.token !== shown.token) throw { kind: "stale", title: "That report is no longer the one shown", detail: "A newer report was prepared after it.", fix: "Look at the report shown now, then save it." };
          return { path: "C:\\Users\\you\\Downloads\\" + shown.filename, name: shown.filename, page_opened: true };
        }
        case "report_open_page":
        case "report_show_file": {
          const w = window as unknown as { __reportActs?: string[] };
          (w.__reportActs ??= []).push(cmd);
          return null;
        }
        // Preview only (?phone=1): the third sample chat is on the phone.
        // Preview only (?clip=1): a made clip's sound levels, for the Mixer's meter and the waveform.
        // Preview only (?clip=1): a Blender shot to edit in the Timeline.
        case "shots_list":
          return q.get("clip") === "1" ? [{ path: "shots/title-card.blend", name: "title card", modified_ms: Date.now(), render: null, preview: "out/reelwright-launch-16x9.mp4", versions: 1 }] : [];
        case "shot_inspect":
          return {
            fps: 24, start: 1, end: 120, width: 1920, height: 1080, engine: "BLENDER_EEVEE_NEXT",
            attrs: { "render.use_motion_blur": true, "render.motion_blur_shutter": 0.5 },
            objects: [
              { name: "Title", type: "font", hidden: false, text: "Launch day", color: "#39ecff", opacity: 1, attrs: { "data.size": 1, "data.extrude": 0.08, "data.bevel_depth": 0.01, "data.space_character": 1.05, glow: 4 }, props: { position: [0, 0, 0.4], rotation: [90, 0, 0], scale: [1, 1, 1] }, keys: { position: [{ frame: 1, value: [-3, 0, 0.4], easing: "ease_out" }, { frame: 24, value: [0, 0, 0.4], easing: "ease_in_out" }, { frame: 96, value: [0, 0, 1.2], easing: "linear" }], rotation: [], scale: [{ frame: 1, value: [0.6, 0.6, 0.6], easing: "smooth" }, { frame: 30, value: [1, 1, 1], easing: "smooth" }], opacity: [{ frame: 1, value: 0, easing: "linear" }, { frame: 12, value: 1, easing: "hold" }] } },
              { name: "Logo", type: "mesh", hidden: false, text: null, color: "#2b8bff", opacity: 0.85, props: { position: [3, 0, -1.5], rotation: [0, 0, 0], scale: [0.5, 0.5, 0.5] }, keys: { position: [], rotation: [{ frame: 1, value: [0, 0, 0], easing: "linear" }, { frame: 120, value: [0, 0, 360], easing: "linear" }], scale: [], opacity: [] } },
              { name: "Camera", type: "camera", hidden: false, text: null, color: null, opacity: null, attrs: { "data.lens": 35, "data.dof.use_dof": true, "data.dof.aperture_fstop": 2.8, "data.dof.focus_distance": 10 }, props: { position: [0, -10, 0], rotation: [90, 0, 0], scale: [1, 1, 1] }, keys: { position: [{ frame: 1, value: [0, -10, 0], easing: "ease_in_out" }, { frame: 120, value: [0, -8, 0.3], easing: "ease_in_out" }], rotation: [], scale: [] } },
            ],
          };
        // Preview only (?live=1): the live Blender viewer, from frames, outlines and paths that
        // Blender really rendered for a test shot (public/live, captured with blender/live.py).
        case "shot_live": {
          const req = (args as { req: { cmd: string; frame?: number; object?: string } }).req;
          const d = await fetch("/live/live.json").then((r) => r.json());
          const have = Object.keys(d.frames).map(Number);
          const n = have.reduce((b, f) => (Math.abs(f - (req.frame ?? 1)) < Math.abs(b - (req.frame ?? 1)) ? f : b), have[0]);
          if (req.cmd === "frame") return { file: `work/.live/frame-${n}.jpg` };
          if (req.cmd === "boxes") return { boxes: d.frames[n] };
          if (req.cmd === "path") return { points: d.path[req.object ?? ""] ?? [] };
          if (req.cmd === "inspect") return d.inspect;
          return {};
        }
        case "shot_live_close":
          return null;
        case "harness_media": {
          const file = (args as { file: string }).file;
          if (file.startsWith("work/.live/")) return { path: `/live/${file.split("/").pop()}`, modified_ms: 1 };
          // ?camlog=1: the chat-made clip is S-Log3 footage, as its camera file would say.
          if (q.get("camlog") === "1" && file === "out/reelwright-launch-16x9.mp4") return { path: "/preview-clip.mp4", modified_ms: 1, log: "slog3_cine" };
          // A sample film's own exports (the Library's Exports list) play: the files its details name, and no others.
          const own = details(String(args.path));
          if ([...own.cuts, ...own.exports].some((m) => m.path === `${own.path}\\${file.replace(/\//g, "\\")}`) && /\.(mp4|mov|mkv)$/i.test(file)) return { path: "/preview-clip.mp4", modified_ms: 1 };
          throw { title: "Not in the preview" };
        }
        // The loudness Finish's target is played against (0.9.2): -20 LUFS for any clip, or
        // ?lufs=<n>.
        case "harness_loudness":
          return q.get("lufs") === "none" ? null : Number(q.get("lufs") ?? -20);
        case "harness_levels":
          return tlp.givenLevels((args as { file: string }).file) ?? Array.from({ length: 600 }, (_, i) => Math.round(55 + 30 * Math.abs(Math.sin(i / 9)) * (0.6 + 0.4 * Math.sin(i / 53))));
        // Preview only (?clip=1): the 0.8.0 pro post tools. Scopes are drawn from the player's frame
        // (preview/scopes.ts); the graphics card is there unless ?gpu=0; the stems come from the
        // pretend edit as the engine reads them (preview/timeline.ts), on any film; the clip's LUT
        // is in state/finish.ts.
        case "film_view_get":
          viewFilm = String((args as { path?: string }).path ?? "");
          return structuredClone(viewFiles.get(viewFilm) ?? null);
        case "film_view_set":
          viewFiles.set(String((args as { path?: string }).path ?? ""), structuredClone((args as { view?: unknown }).view ?? null));
          return null;
        case "harness_scopes":
          // What was asked, for the tests: the file, the time, the look and the size.
          ((window as unknown as { __rwScopesAsked?: unknown[] }).__rwScopesAsked ??= []).push(JSON.parse(JSON.stringify(args)));
          await new Promise((go) => setTimeout(go, 200));
          return previewScopes(Number((args as { at: number }).at) || 0, (args as { size?: ScopeSize }).size);
        case "harness_gpu":
          return q.get("gpu") !== "0";
        case "film_stems_plan":
          return tlp.stemsPlan(String((args as { path?: string }).path ?? ""));
        case "film_stems": {
          await new Promise((go) => setTimeout(go, 900));
          return ["out/stems/dialogue.wav", "out/stems/music.wav"];
        }
        case "harness_phone_list":
          return q.get("phone") === "1" ? [{ chat: "c3", since_ms: Date.now() - 600000 }] : [];
        case "harness_phone_start":
          return "https://claude.ai/code/session_preview";
        case "harness_phone_stop":
          return 2;
        case "harness_phone_trust":
          return null;
        case "harness_live_answer": {
          const a = args as { question?: string; choice?: number | null };
          liveAnswers.push({ question: String(a.question ?? ""), choice: a.choice ?? null });
          liveWait?.(a.choice ?? null);
          liveWait = undefined;
          return null;
        }
        case "harness_send": {
          // Preview only (?chats=1): the film's chat answers as Codex does, each step coming in as the
          // engine's film-harness event (what it is doing now, in the words the harness sends), then its reply.
          // Each turn is kept for the checks (harnessSends), and lasts ?turnms= when that is given.
          if (q.get("chats") !== "1") throw { title: "No film session in the preview" };
          const path = String(args.path);
          const rid = String(args.requestId);
          const began = Date.now();
          const model = (args.model as string | null) ?? null;
          harnessSends.push({ path, text: String(args.text), at: began, provider: String(args.provider), model, effort: (args.effort as string | null) ?? null });
          const refused = model ? refusing.get(model) : undefined;
          if (refused)
            return { request_id: rid, chat: String(args.chat ?? ""), provider: String(args.provider), text: String(args.text), reply: "", status: refused.code, detail: refused.message, started_ms: Date.now(), version: null, artifacts: [] };
          const steps: [string, string][] = [
            ["commandExecution", "Read brief.md"],
            ["commandExecution", "Listed the files in assets"],
            ["commandExecution", "Searched edit/timeline.json for exposure"],
            ["fileChange", "edit/timeline.json"],
          ];
          // ?liveq=trust|other: Claude Code asks a question on this PC first, and the turn waits for the answer.
          const lq = LIVEQ[(q.get("liveq") ?? "") as keyof typeof LIVEQ];
          if (lq && !liveAnswers.some((a) => a.choice !== null)) {
            await emit("film-harness", { path, request_id: rid, event: { event: "question", id: `live-${harnessSends.length}`, kind: lq.kind, text: lq.text, options: lq.options, folder: "D:/Library/New project/Film A" } });
            const choice = await new Promise<number | null>((done) => (liveWait = done));
            if (choice === null)
              return { request_id: rid, chat: String(args.chat ?? ""), provider: String(args.provider), text: String(args.text), reply: "", status: "failed", detail: lq.kind === "trust" ? "Not trusted yet. Claude Code works in this film's folder only once you trust it; send a message again to be asked again." : "You didn't answer Claude Code's question, so the message wasn't sent.", started_ms: Date.now(), version: null, artifacts: [] };
          }
          for (const [tool, action] of steps) {
            await new Promise((r) => setTimeout(r, 120));
            await emit("film-harness", { path, request_id: rid, event: { event: "activity", provider: args.provider, tool, action } });
          }
          const turn = Number(q.get("turnms") ?? 0);
          if (turn > Date.now() - began) await new Promise((go) => setTimeout(go, turn - (Date.now() - began)));
          if (q.get("hold") === "1") await new Promise<void>((done) => (releaseChat = done));
          // ?turnfail=1: every turn ends as Claude Code closing mid-message (the newcomer's garbled "Claude stopped").
          if (q.get("turnfail") === "1")
            return { request_id: rid, chat: String(args.chat ?? ""), provider: String(args.provider), text: String(args.text), reply: "", status: "failed", detail: "Claude Code closed during the message: ──────── Accessingworkspace", started_ms: Date.now(), version: null, artifacts: [] };
          const done = { request_id: rid, chat: String(args.chat ?? ""), provider: String(args.provider), text: String(args.text), reply: "The first clip is a little brighter now.", status: "completed", detail: "", started_ms: Date.now(), version: null, artifacts: [] };
          rvl.keepTurn(path, done);
          return done;
        }
        // Setup chats (the Socials view). With ?setupchats=1 there are two, one for each AI; a message sent
        // in one is kept with the film chats' (harnessSends, its path "setup:<chat>"), and a model set to
        // refuse (refuseModel) refuses here as it does in a film chat.
        case "socials_chats": {
          const now = Date.now();
          return q.get("setupchats") === "1"
            ? [
                { id: "setup-codex", platform: null, title: "Ask Codex about setup", provider: "codex", created_ms: now - 7200000, archived: false, turns: 0, last_ms: now - 3600000 },
                { id: "setup-claude", platform: null, title: "Ask Claude about setup", provider: "claude", created_ms: now - 9000000, archived: false, turns: 0, last_ms: now - 5400000 },
              ]
            : [];
        }
        case "socials_chat_state":
          return { turns: structuredClone(setupTurns.get(String(args.chat)) ?? []), active: null, chats: [] };
        case "socials_chat_send": {
          const rid = String(args.requestId);
          const model = (args.model as string | null) ?? null;
          harnessSends.push({ path: `setup:${String(args.chat)}`, text: String(args.text), at: Date.now(), provider: String(args.provider), model, effort: (args.effort as string | null) ?? null });
          const refused = model ? refusing.get(model) : undefined;
          const turn = { request_id: rid, chat: String(args.chat), provider: String(args.provider), text: String(args.text), started_ms: Date.now(), version: null, artifacts: [] };
          const done = refused ? { ...turn, reply: "", status: refused.code, detail: refused.message } : { ...turn, reply: "Your accounts are listed in the checklist.", status: "completed", detail: "" };
          setupTurns.set(String(args.chat), [...(setupTurns.get(String(args.chat)) ?? []), done]);
          return done;
        }
        case "harness_state": {
          // Preview only (?chats=1): each sample film has a few chats, so the chat pages have something to show.
          if (q.get("chats") !== "1") throw { title: "No film session in the preview" };
          const film = String(args.path);
          const name = film.split(/[\\/]/).pop() ?? "";
          const h = 3600000;
          const now = Date.now();
          const sets: Record<string, [string, "claude" | "codex", string, number, number][]> = {
            "Shelf Reset Basics": [["", "claude", "Plan the bakery film", 6, 0.07], ["c2", "codex", "Color grade the morning shots", 3, 3], ["c3", "claude", "Music edit on the beat", 2, 26]],
            "Budget Walkthrough": [["", "claude", "Script the budget walkthrough", 9, 5], ["c2", "claude", "Tighten scene 4", 2, 30]],
            "Front Desk Tour": [["", "codex", "Shot list for the front desk", 4, 50]],
            "Week in Review": [["", "claude", "Weekly recap, vertical", 5, 72]],
            "One Order, Every Loaf": [["", "claude", "Short from the main film", 3, 96], ["c2", "codex", "Captions in Spanish", 2, 98]],
          };
          const chats = (sets[name] ?? []).map(([id, provider, title, turns, ago]) => ({ id, provider, title, turns, last_ms: now - ago * h }));
          // ?history=1 (0.9.2): Front Desk Tour's chat has a finished message as the engine keeps it, with its
          // steps and its change to the edit, and then a note that another program changed the edit.
          if (q.get("history") === "1" && name === "Front Desk Tour") {
            const turns = [{
              request_id: "hist-1", chat: "", provider: "codex", text: "Cut the interview: keep sentences 1 and 3.",
              reply: "Cut 2 passages of assets/talk.wav into V1/A1: 0:03 long from 0:00; 1 join and each clip's start and end checked, all clean. 2 warnings (read `warnings`).",
              status: "done", detail: "", started_ms: now - 2 * h, version: null, artifacts: [],
              steps: [
                { tool: "commandExecution", action: "rw timeline sentences . --source assets/talk.wav" },
                { tool: "commandExecution", action: "rw timeline cut . --source assets/talk.wav --keep s1 --keep s3" },
                { tool: "commandExecution", action: "rw timeline joins ." },
                { tool: "fileChange", action: "edit/timeline.json" },
              ],
              edit: "Started the edit: 2 clips, 0:03 long",
            }];
            const notes = [{ at_ms: now - h, text: "Timeline changed outside the chat: 1 clip removed, look or sound set on 1 clip (color.lut); length 0:03 → 0:01" }];
            return { turns, active: null, chats, notes };
          }
          return { turns: [], active: null, chats };
        }
        case "director_history": {
          // The sample conversations are drawn as chat parts (the mockups' moments); turns sent in the preview come back as turns.
          const film = String(args.path);
          if (q.get("applyoutcome") === "history" && film.endsWith("Shelf Reset Basics")) {
            const rid = "recorded-launch-attempts";
            return [{
              request_id: rid, provider: "claude", status: "done", started_ms: 1, text: "Make the intro punchier.", reply: "Opening revised.",
              attachments: [], options: { model: null, effort: null, behavior: "ask" }, model: null, effort: null, tokens: null, error: null, sign_in_reason: null,
              questions: [...applyReplies.map((_, i) => applyQuestion(rid, i)), { ...applyQuestion(rid, 3), result: undefined }],
              edits: [{ call_id: "third-attempt", command: "revise_pending_draft", draft_revision: "a".repeat(64) }],
            }];
          }
          if (q.get("partialassets") === "write-history" && film.endsWith("Shelf Reset Basics")) {
            const target = { command: "asset_add" };
            const addedBeforeReceipt = { call_id: "import", command: "asset_add", receipt_saved: false,
              message: "The asset was added, but the film could not save its receipt. Restore write access, refresh the asset index and review the film before another edit." };
            return [{
              request_id: "partial-write", provider: "claude", status: "failed", started_ms: 1,
              text: "Import my attachment.", reply: null, attachments: [], options: { model: null, effort: null, behavior: "ask" },
              model: null, effort: null, tokens: null, sign_in_reason: null, error: "The request ended.",
              questions: [{ id: "confirm-import", text: "Confirm this operation under the current film settings.", options: ["Apply this edit", "Keep the film unchanged"],
                allow_text: false, scene_id: null, source: "film_edit_confirmation", answer: "Apply this edit", target }],
              edits: [addedBeforeReceipt],
            } satisfies DirectorTurn];
          }
          const sent = s3.directorHistory(film);
          if (sent.length) return sent;
          if (empty || q.get("ask") || q.get("signin")) return [];
          if (film.endsWith("Parts counter intro")) return START_CHAT;
          if (q.get("scriptgate") === "review" && film.endsWith("Shelf Reset Basics")) return REVIEW_CHAT;
          if (isE2E(film)) return e2eChat(jobsWanted === "e2e");
          return film === "library" ? LIBRARY_CHAT : film.endsWith("Shelf Reset Basics") ? issuesChat(q.get("issues")) : [];
        }
        case "film_notes": {
          const path = String(args.path);
          return structuredClone((notes[path] ??= isE2E(path) ? [...e2eNotes()] : path.endsWith("Shelf Reset Basics") ? [...NOTES, ...busyNotes()] : []));
        }
        case "note_add": {
          const path = String(args.path);
          const list = (notes[path] ??= []);
          list.push({ n: list.reduce((m, x) => Math.max(m, x.n), 0) + 1, t: Number(args.t), text: String(args.text), state: "open" });
          return structuredClone(list.sort((a, b) => a.t - b.t));
        }
        case "note_set": {
          const list = notes[String(args.path)] ?? [];
          const it = list.find((x) => x.n === Number(args.n));
          if (it) it.state = args.state as Note["state"];
          return structuredClone(list);
        }
        case "film_media":
          return isE2E(String(args.path)) ? e2eMedia() : s4p.publishMedia(String(args.path));
        case "jobs_list":
          if (!jobs.length && jobsWanted === "review-save-race") {
            const initial = { ...sampleJob(), continue_request: "1764100000123456791", takes_reused: 0 };
            const earlier = { ...initial, id: "previous-make", state: "done" as const, continue_request: null,
              started_ms: initial.started_ms - 60_000, finished_ms: initial.started_ms };
            const snapshot = [initial, earlier];
            const failed = { ...initial, state: "failed" as const, stage: "finished" as const,
              finished_ms: Date.now(), error: reviewSaveError };
            jobs.push(failed, earlier);
            // The read captured a running job, then the host published its terminal update.
            await emit("film-job", failed);
            return snapshot;
          }
          // The first read seeds the preview's list, so Stop finds the job.
          if (!jobs.length && !empty && jobsWanted !== "none") jobs.push(...(jobsWanted === "e2e" ? [e2eJob()].filter((j): j is JobView => !!j) : [sampleJob()]));
          return structuredClone(jobs);
        case "film_make": {
          const path = String(args.path);
          writers[path] = args.provider === "claude" ? "claude" : "codex";
          const retryResult = q.get("retryresult");
          if (args.resume && (retryResult === "busy" || retryResult === "moved")) {
            const job = simulateMake(path, path.split("\\").pop() ?? "", false, "stop", null, () => {}, null, [], args.provider === "claude" ? "claude" : "codex");
            stopped.add(job.id);
            const initial = { ...structuredClone(job), resume_request: String(args.resume), admitted: false };
            const busy = retryResult === "busy" && makes.filter((m) => m.args.resume).length === 1;
            const terminal = { ...initial, state: busy ? "failed" : "request_changed", stage: "finished", admitted: !busy,
              error: busy ? { kind: "busy", title: "This film is busy", detail: "Another run is using this film's folder.", fix: "Try again when it finishes." } : null } as JobView;
            if (busy) pausedWriter.set(path, { request: String(args.resume), provider: job.provider });
            jobs.unshift(terminal);
            // The job can end before the IPC call returns its initial view.
            await emit("film-job", terminal);
            return initial;
          }
          if (args.resume && q.get("staleadmit") === "1") {
            const job = simulateMake(path, path.split("\\").pop() ?? "", false, "stop", null, () => {}, null, [], args.provider === "claude" ? "claude" : "codex");
            stopped.add(job.id);
            setTimeout(() => {
              Object.assign(job, { state: "request_changed", stage: "finished", text: "This request changed since it paused; start it again", fraction: 1, finish_ms: null, finished_ms: Date.now(), resume_request: String(args.resume), admitted: false });
              void emit("film-job", structuredClone(job));
            }, 400);
            jobs.unshift(job);
            return structuredClone(job);
          }
          if (q.has("legacyreview") && legacyDrafts.get(path) !== null) {
            const revision = legacyDrafts.get(path) ?? "b".repeat(64);
            legacyDrafts.set(path, revision);
            const job = { ...sampleJob(), id: `legacy-${Date.now()}`, film: path, film_name: path.split("\\").pop() ?? "",
              state: "legacy_review", stage: "script", legacy_draft_revision: revision, finished_ms: Date.now() } as JobView;
            jobs.unshift(job);
            await emit("film-job", job);
            return job;
          }
          const handoff = args.completed ? completedWriter.get(path) : undefined;
          if (args.completed && (!handoff || handoff.request !== args.completed || handoff.provider !== args.provider))
            throw { kind: "stale_request", title: "The finished writer request changed", detail: "The request or its film inputs changed.", fix: "Open Script review." };
          const retrySave = args.retrySave === true ? { retry_save: true } : {};
          if (handoff && reviewWriteBlocked) {
            const initial = { ...sampleJob(), id: `save-review-${Date.now()}`, film: path, provider: writers[path], continue_request: handoff.request, ...retrySave, state: "running" as const };
            const terminal = { ...initial, state: "failed" as const, stage: "finished" as const, finished_ms: Date.now(), error: reviewSaveError };
            jobs.unshift(terminal);
            // A failing native job can finish before film_make returns its initial view.
            await emit("film-job", terminal);
            return initial;
          }
          const review = handoff && (handoff.review !== args.review || JSON.stringify(handoff.reviews) !== JSON.stringify(args.reviews)) ? "stop" : String(args.review);
          const job = simulateMake(path, path.split("\\").pop() ?? "", approved.has(path), review, (args.writer as Writer | null) ?? null, (j) => {
            // The script's own stop (a production step's stop names its step instead).
            if (j.state === "awaiting_review" && j.stage === "finished") {
              if (handoff) {
                reviews[path] = handoff.draft;
                reviews[path].gate.provider = writers[path];
                return;
              }
              const r = reviews[path] ?? (reviews[path] = structuredClone(e2eReview() ?? sampleReview(path)) as ScriptReview);
              r.path = path;
              r.gate.state = "review";
              r.gate.provider = writers[path];
              r.gate.policy = "stop";
            }
          }, (args.reviews as ReviewPolicies | null) ?? null, rowsOf(path), args.provider === "claude" ? "claude" : "codex", !!handoff, typeof args.resume === "string" ? args.resume : null);
          if (handoff) Object.assign(job, { continue_request: handoff.request }, retrySave);
          jobs.unshift(job);
          return structuredClone(job);
        }
        case "writer_switch": {
          const path = String(args.path);
          const job = simulateSwitch(path, args.provider === "claude" ? "claude" : "codex", () => {});
          jobs.unshift(job);
          return structuredClone(job);
        }
        case "film_stop": {
          const j = jobs.find((x) => x.id === args.id);
          if (j && j.state === "running") {
            stopped.add(j.id);
            Object.assign(j, { state: "cancelled", stage: "finished", text: "Stopped. Finished scenes are kept; making it again carries on from there.", finish_ms: null, finished_ms: Date.now() });
            void emit("film-job", { ...j });
          }
          return null;
        }
        case "script_second_opinion_start": {
          const path = String(args.path);
          opinionStarts.push({ path, enabled: args.enabled === true });
          if (args.enabled !== true) throw { kind: "refused", title: "That can't be done here", detail: "A second opinion is turned off. Turn it on where the writer is chosen, then ask again.", fix: "Check what was chosen and try again." };
          const running = opinionJobs[path];
          if (running?.state === "running") return structuredClone(running);
          const r = await reviewOf(path);
          if (!r.gate.script_done || r.gate.state === "approved")
            throw { kind: "review", title: "Script review unavailable", detail: r.gate.state === "approved" ? "This script has already been approved." : "The writer has not finished this script.", fix: "Open the current script and try again." };
          const job: OpinionJob = { id: `opinion-preview-${++opinionCount}`, provider: reviewerOf(path), writer: writerOf(path), revision: revisionOf(path), state: "running", message: null, started_ms: Date.now(), finished_ms: null };
          opinionJobs[path] = job;
          void emit("second-opinion", { film: path, job: { ...job } });
          if (opinionWanted === "signin") setTimeout(() => finishOpinion(path, job.id, "needs_sign_in", `${nameOfProvider(job.provider)} could not start: it is not signed in. Sign in to ${nameOfProvider(job.provider)} and run the second opinion again, or review the script yourself.`), 600);
          else if (opinionWanted !== "slow") setTimeout(() => finishOpinion(path, job.id, "done"), 1200);
          return structuredClone(job);
        }
        case "script_second_opinion_read": {
          const path = String(args.path);
          const current = revisionOf(path);
          // ?opinion=done|stale: a review saved before this run of the preview.
          if (!opinionSaved[path] && (opinionWanted === "done" || opinionWanted === "stale") && path.endsWith("Shelf Reset Basics")) saveOpinion(path, findingsFor(path, opinionWanted === "stale" ? "preview-revision-earlier" : current));
          const saved = opinionSaved[path] ?? {};
          const wanted = (args.revision as string | null) ?? current;
          const result = saved[wanted] ?? (args.revision ? null : Object.values(saved).at(-1) ?? null);
          return { job: opinionJobs[path] ? structuredClone(opinionJobs[path]) : null, result: result ? structuredClone(result) : null, stale: !!result && result.revision !== current && !(ownApplied[path]?.review === result.revision && ownApplied[path].revs.has(current)) };
        }
        case "script_second_opinion_stop": {
          const job = opinionJobs[String(args.path)];
          if (!job || job.id !== args.id || job.state !== "running") return false;
          Object.assign(job, { state: "stopped", finished_ms: Date.now() });
          void emit("second-opinion", { film: String(args.path), job: { ...job } });
          return true;
        }
        case "script_second_opinion_apply": {
          // rw_studio::opinion::apply: the review must be of the script as it is now; the line changes through the ordinary edit.
          const path = String(args.path);
          const revision = String(args.revision);
          const index = Number(args.findingIndex);
          const own = ownApplied[path]?.review === revision ? ownApplied[path] : undefined;
          if (revision !== revisionOf(path) && !own?.revs.has(revisionOf(path))) throw { kind: "stale", title: "The script changed", detail: "This suggestion belongs to an earlier script.", fix: "Request a new second opinion." };
          if (own?.indices.includes(index)) throw { kind: "refused", title: "Already applied", detail: "This suggestion is already in the script.", fix: "Undo it first to apply it again." };
          const report = opinionSaved[path]?.[revision];
          const finding = report?.findings[index];
          if (!report || !finding?.suggested_text || !finding.line.sentence_id) throw { kind: "review", title: "Script review unavailable", detail: "This finding has no suggested text.", fix: "Open the current script and try again." };
          const r = await reviewOf(path);
          for (const sc of r.scenes)
            for (const l of sc.lines)
              if (l.id === finding.line.sentence_id) {
                undoable.push({ path, sentence: l.id, before: l.text, label: `change to line ${l.id} · suggested by ${report.provider === "claude" ? "Claude" : "Codex"}, applied by you`, review: revision, index });
                if (l.was == null) l.was = l.text;
                l.text = finding.suggested_text;
                l.words = l.text.split(/\s+/).length;
              }
          r.changes = r.scenes.flatMap((x) => x.lines).filter((l) => l.was).length;
          if (r.gate.state === "approved") r.gate.state = "open";
          bump(path);
          const mine = own ?? (ownApplied[path] = { review: revision, revs: new Set([revision]), indices: [] });
          mine.indices.push(index);
          mine.revs.add(revisionOf(path));
          opinionApplies.push({ path, revision, index, sentence: finding.line.sentence_id, suggested_by: report.provider, applied_by: "you" });
          return { ...structuredClone(r), reviewed_script_sha256: revisionOf(path) };
        }
        case "script_review":
          // The preview's revision stands for the digest script_review sends with the rows: it changes with every edit.
          lastReviewed = String(args.path);
          {
            const r = await reviewOf(String(args.path));
            // A pending draft has no script.json to digest: it is approved by its draft revision.
            return { ...structuredClone(r), reviewed_script_sha256: r.gate.state === "draft" ? null : revisionOf(String(args.path)) };
          }
        case "script_set_line": {
          bump(String(args.path));
          const r = await reviewOf(String(args.path));
          for (const s of r.scenes)
            for (const l of s.lines)
              if (l.id === args.sentenceId) {
                if (l.was == null) l.was = l.text;
                l.text = String(args.text);
                if (l.was === l.text) l.was = null;
                l.words = l.text.split(/\s+/).length;
              }
          r.changes = r.scenes.flatMap((s) => s.lines).filter((l) => l.was).length;
          if (r.gate.state === "approved") r.gate.state = "open";
          return structuredClone(r);
        }
        case "script_approve": {
          // rw-core's approve_stage compares the reviewed revision with the script on disk under the film lock.
          approvals.push({ path: String(args.path), reviewed: args.reviewed as string | undefined });
          if (args.reviewed !== revisionOf(String(args.path)))
            throw { kind: "script", title: "The script changed after you reviewed it", detail: "It was edited after this review was shown, so approving it would voice lines you have not seen.", fix: "Read the script again as it is now, then approve it." };
          const r = await reviewOf(String(args.path));
          approved.add(String(args.path));
          r.gate.state = "approved";
          r.gate.approved_once = true;
          return "approved";
        }
        case "script_archive_legacy": {
          const path = String(args.path);
          const revision = String(args.revision);
          archiveCalls.push({ path, revision });
          if (q.has("holdarchive")) await new Promise<void>((done) => { releaseArchive = done; });
          if (legacyDrafts.get(path) !== revision)
            throw { kind: "stale_review", title: "The older draft changed", detail: "The saved review has changed since this card appeared.", fix: "Check the current review." };
          legacyDrafts.set(path, null);
          return null;
        }
        case "script_approve_draft": {
          // rw-core's approve_stage rechecks the draft revision under the film lock, then publishes script.json.
          approvals.push({ path: String(args.path), reviewed: undefined, draft: args.revision as string | undefined });
          const r = await reviewOf(String(args.path));
          if (r.gate.state !== "draft" || args.revision !== r.draft?.revision)
            throw { kind: "script", title: "The draft changed after you reviewed it", detail: "The film changed since this proposal.", fix: "Ask the Director for a fresh draft." };
          approved.add(String(args.path));
          Object.assign(r.gate, { state: "approved", approved_once: true });
          delete r.draft;
          return "approved";
        }
        case "script_unapprove": {
          const r = await reviewOf(String(args.path));
          r.gate.state = "open";
          approved.delete(String(args.path));
          return true;
        }
        case "library_posters":
          return [];
        case "engine_check":
          return [];
        // The Machines view's bridge commands.
        case "this_computer":
          return {
            hostname: "STUDIO-PC",
            gpus: [{ name: "NVIDIA GeForce RTX 4090 Laptop GPU", vendor: "nvidia", vram_total_mb: 16376, vram_used_mb: 2100, driver: "596.21" }],
            disk_free_bytes: 31e9,
            disk_total_bytes: 1.9e12,
            disk_label: "Windows (C:)",
          };
        case "list_helpers":
          return s4p.helpers();
        case "render_state":
          return renderState(q);
        case "render_dismiss": {
          const w = window as unknown as { __dismissed?: string[] };
          (w.__dismissed ??= []).push(String(args.requestId));
          return null;
        }
        case "job_reconcile":
          if (q.get("reconcile") === "running" && !reconciledOnce) {
            reconciledOnce = true;
            return { request_id: String(args.requestId), digest: "ab".repeat(32), state: "running", started_at: 1764050000, exit_code: null, cancelled: false, timed_out: false, elapsed_s: 12.4, outputs: [], gpu_index: 0, gpu_process_seen: true };
          }
          return { request_id: String(args.requestId), digest: "ab".repeat(32), state: "finished", started_at: 1764050000, exit_code: 0, cancelled: false, timed_out: false, elapsed_s: 41.2, outputs: [], gpu_index: 0, gpu_process_seen: true };
        case "update_action": {
          // ?update=available|unverifiable|awaiting_approval|downloading|ready|error shows that state; nothing is contacted.
          // ?receipt=relaunch_failed|cancelled|unknown|not_started|unconfirmed|not_recorded shows that last-update receipt.
          // ?guard=open|running|unconfirmed|stale shows setup from an update that may still be running (open: the helper still
          // holds it, setup or its security prompt is open; stale: past the bound). ?note=1 shows an unsaved receipt correction.
          const status = new URLSearchParams(location.search).get("update") ?? "current";
          const receipts: Record<string, object> = {
            relaunch_failed: { status: "installer_finished", setup: "finished", installer_exit_code: 0, relaunch: "failed", relaunch_message: "Setup ended, but Reelwright's program is not where it was. Open Reelwright from its Windows shortcut.", from_version: "0.1.0", to_version: "0.1.1", visible_readiness: "unverified" },
            cancelled: { status: "installer_cancelled_or_failed", setup: "cancelled_or_failed", installer_exit_code: 1, relaunch: "requested", from_version: "0.1.0", to_version: "0.1.1", visible_readiness: "unverified" },
            unknown: { status: "installer_result_unknown", setup: "unknown", message: "Windows setup ended without a confirmed result.", relaunch: "requested", from_version: "0.1.0", to_version: "0.1.1", visible_readiness: "unverified" },
            not_started: { status: "failed", setup: "not_started", message: "Windows setup was cancelled or could not start. Nothing was installed. Open Reelwright to try a fresh approval.", visible_readiness: "unverified" },
            unconfirmed: { status: "installer_unconfirmed", setup: "unconfirmed", setup_end: "unconfirmed", relaunch: "deferred", message: "Windows setup was started, but Reelwright could not confirm that it has ended. Reelwright was not reopened, and starts no new work until it can tell.", from_version: "0.1.0", to_version: "0.1.1", visible_readiness: "unverified" },
            not_recorded: { status: "installer_result_unknown", setup: "unknown", setup_end: "not_recorded", message: "Reelwright could not record what became of Windows setup for this update.", from_version: "0.1.0", to_version: "0.1.1", visible_readiness: "unverified" },
          };
          // ?receipt=old|same (0.9.2): a record left by an update to a version older than this copy (0.1.0), and one to this copy's own.
          receipts.old = { status: "installing", from_version: "0.0.8", to_version: "0.0.9", visible_readiness: "unverified" };
          receipts.same = { status: "installing", from_version: "0.0.9", to_version: "0.1.0", visible_readiness: "unverified" };
          const receipt = receipts[new URLSearchParams(location.search).get("receipt") ?? ""] ?? null;
          // The preview's Continue anyway: the guard is gone afterwards (as the native side removes it).
          const w = window as unknown as { __guardContinued?: boolean };
          if (args.action === "continue") w.__guardContinued = true;
          const guards: Record<string, object> = {
            open: { state: "setup_open", to_version: "0.1.1", can_continue: false, message: "Windows setup, or its security prompt, is still open: look for it on the taskbar. Reelwright starts no new work until setup for the update to 0.1.1 (started 22 minutes ago) has ended. Finish or close it; Reelwright goes on by itself once setup has closed." },
            running: { state: "running", to_version: "0.1.1", can_continue: false, message: "Windows setup for the update to 0.1.1 is still running (started 3 minutes ago). Reelwright starts no new work until it has ended. Finish or close setup. If it still cannot tell 15 minutes after setup started, you can choose to continue." },
            unconfirmed: { state: "unconfirmed", to_version: "0.1.1", can_continue: false, message: "Windows setup for the update to 0.1.1 was started 4 minutes ago, and Reelwright cannot yet tell whether it has ended. It starts no new work until it can. If it still cannot tell 15 minutes after setup started, you can choose to continue." },
            stale: { state: "unconfirmed", to_version: "0.1.1", can_continue: true, message: "Windows setup for the update to 0.1.1 was started 22 minutes ago, and Reelwright cannot yet tell whether it has ended. It starts no new work until it can. If setup is closed or stuck, you can choose to continue: new work could then start while setup is still replacing Reelwright's programs." },
          };
          const setupGuard = w.__guardContinued ? null : (guards[new URLSearchParams(location.search).get("guard") ?? ""] ?? null);
          return {
            ok: status !== "error",
            status,
            busy: false,
            current_version: "0.1.0",
            available_version: status === "current" || status === "unverifiable" ? null : "0.1.1",
            unverifiable_version: status === "unverifiable" ? "0.2.0" : null,
            marketplace_page: status === "unverifiable" ? "https://deloresai.com/apps/reelwright" : null,
            checked_at: new Date().toISOString(),
            message:
              status === "current"
                ? "No newer approved stable release is available."
                : status === "unverifiable"
                  ? "A newer Reelwright (0.2.0) exists that this copy cannot verify; get it from the DeloresAI Marketplace page: https://deloresai.com/apps/reelwright"
                  : status === "error"
                    ? "Marketplace connection failed."
                    : "An approved stable release is available.",
            verification_code: status === "awaiting_approval" ? "RWUP-7K2Q" : null,
            verification_uri: status === "awaiting_approval" ? "https://deloresai.com/native-updates/preview0000000000000000" : null,
            expires_at: status === "awaiting_approval" ? new Date(Date.now() + 600_000).toISOString() : null,
            progress_bytes: status === "downloading" ? 41_000_000 : null,
            total_bytes: 96_000_000,
            last_update: receipt,
            setup_guard: setupGuard,
            receipt_note:
              new URLSearchParams(location.search).get("note") === "1"
                ? "Reelwright could not save what it found about the last update in its update record, so what this shows about that update may be out of date. It keeps trying."
                : null,
          };
        }
        case "update_auto_check":
          return args.enabled ?? true;
        case "socials_guide": {
          // ?socialguide=1 (0.9.2): a platform's checklist as the host reads it from its guide, with the guide's own bold and code marks.
          if (q.get("socialguide") !== "1") return null;
          const steps = [
            { id: "s1", text: "Ask which Google account and channel the user wants to post to.", who: "agent" },
            { id: "s2", text: "If Google shows \"Google hasn't verified this app\", decide whether to continue: **Advanced** > **Go to ... (unsafe)**.", who: "you" },
            { id: "s3", text: "Click **Allow** (or **Continue**).", who: "you" },
            { id: "s4", text: "Stores the sign-in in `Windows Credential Manager`.", who: "app" },
          ];
          return { platform: args.platform, kb: null, playbook: "1. **[agent]** Ask.", manual: null, explainer: null, steps, checks: {}, verified_at: "2026-11-02", stale: false };
        }
        default:
          // Window buttons, events and the commands that are stubs: nothing to answer.
          return null;
      }
    },
    { shouldMockEvents: true },
  );
}
