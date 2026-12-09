// Film jobs (`rw film make` run by the app): the list the Jobs dock, the
// status bar and the time strip read, kept current by `film-job` events.
// When a job for a film ends, the film, its script review and its chat are
// brought up to date here, so every view shows the same outcome.
import { createSignal } from "solid-js";
import { createStore, produce, reconcile } from "solid-js/store";
import { inTauri, isPreview, studio, STAGES, type ChatPart, type JobView, type StageId } from "../engine";
import { addParts, chat, markAnswered } from "./chat";

export const [jobs, setJobs] = createStore<{ list: JobView[] }>({ list: [] });
/** Bumped when a film's job ends: views that show the film reload it. */
export const [finishedTick, setFinishedTick] = createSignal<{ film: string; job: JobView } | null>(null);

const seen = new Map<string, string>();
/** Each step's review a film's chat has already announced, by film and step: the revision. */
const announced = new Map<string, string>();

/** The steps in words, for cards and activity lines. */
export const STAGE_WORDS: Record<StageId, { name: string; the: string; next: string }> = {
  storyboard: { name: "Storyboard", the: "the storyboard", next: "voicing next" },
  voice: { name: "Voice", the: "the voice", next: "music next" },
  music: { name: "Music", the: "the music", next: "rendering next" },
  cut: { name: "Cut", the: "the cut", next: "finishing the film" },
};

/** Routes a finished job takes into the rest of the app (set by shell/actions.ts). */
export const jobHooks = {
  /** A provider switch wrote the script: make the film again with that provider to carry on. */
  switched: (_film: string, _provider: "claude" | "codex") => {},
};
/** The writer's open question per job, to add its card once and see it answered. */
const asking = new Map<string, string | null>();

export const running = () => jobs.list.filter((j) => j.state === "running");
export const jobFor = (film: string | null) => (film ? jobs.list.find((j) => j.film === film && j.state === "running") ?? null : null);
export const lastJobFor = (film: string | null) => (film ? jobs.list.find((j) => j.film === film) ?? null : null);

/** Recover the action from the host's job history, including after a window reload. */
export function unsavedReviewFor(film: string): JobView | undefined {
  const attempts = jobs.list.filter(j => j.film === film && j.continue_request)
    .sort((a, b) => b.started_ms - a.started_ms);
  const resolved = new Set<string>();
  for (const j of attempts) {
    const target = `${j.provider}/${j.continue_request}`;
    if (resolved.has(target)) continue;
    if (j.state === "failed" && j.error?.kind === "draft_review_save_failed") return j;
    if (j.state === "awaiting_review" || j.state === "done" || j.error?.kind === "stale_request") resolved.add(target);
  }
}

/** A one-second clock, so finish times count down between progress events. */
export const [clock, setClock] = createSignal(Date.now());
if (typeof window !== "undefined") window.setInterval(() => setClock(Date.now()), 1000);

/** "ready about 2:41 AM", or "about 40 s left" when it is soon. */
export function finishText(j: JobView): string {
  if (j.state !== "running" || !j.finish_ms) return "";
  const left = Math.max(0, (j.finish_ms - clock()) / 1000);
  if (left < 90) return `about ${Math.max(1, Math.round(left / 5) * 5)} s left`;
  return `ready about ${new Date(j.finish_ms).toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" })}`;
}
export function took(seconds: number): string {
  if (seconds < 60) return `${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)} s`;
  return `${Math.floor(seconds / 60)} min ${Math.round(seconds % 60)} s`;
}

function markRetried(j: JobView, outcome: string) {
  if (j.resume_request) {
    markAnswered(j.film, `limit-${j.resume_request}`, outcome);
    markAnswered(j.film, `signin-${j.resume_request}`, outcome);
  }
}

/** What a finished job says in the film's conversation: activity lines and, when it waits on you, a card. */
function chatFor(j: JobView): ChatPart[] {
  const who = j.provider === "codex" ? "Codex" : "Claude";
  const acts: NonNullable<ChatPart["acts"]> = [];
  const st = j.stage_seconds;
  if (st.script != null && j.tokens != null && (j.state === "awaiting_review" || j.scenes.length)) {
    acts.push({ text: `**Wrote the script** with ${who} · ${j.scenes.length} scene${j.scenes.length === 1 ? "" : "s"}${j.tokens ? ` · ${j.tokens.toLocaleString("en-US")} tokens` : ""}` });
  }
  if (j.takes_voiced || j.takes_reused) acts.push({ text: `**Voiced ${j.takes_voiced} line${j.takes_voiced === 1 ? "" : "s"}**${j.takes_reused ? ` · kept ${j.takes_reused}` : ""}${st.voice != null ? ` · ${took(st.voice)}` : ""}` });
  if (j.rendered.length || j.skipped.length) {
    acts.push({ text: `**Rendered ${j.rendered.length ? j.rendered.join(", ") : "nothing new"}**${j.skipped.length ? ` · kept ${j.skipped.join(", ")}` : ""}${j.device ? ` · ${j.device.replace(/^D3D12: /, "")}` : ""}${st.render != null ? ` · ${took(st.render)}` : ""}` });
  }
  const parts: ChatPart[] = acts.length ? [{ kind: "acts", acts }] : [];
  if (j.kind === "switch") {
    if (j.state === "done") parts.push({ kind: "acts", acts: [{ text: `**${who} wrote the script** in a fresh session${j.tokens ? ` · ${j.tokens.toLocaleString("en-US")} tokens` : ""} · carrying on` }] });
    else if (j.state === "failed" && j.error) parts.push({ kind: "reply", text: `**${j.error.title}.** ${j.error.detail} ${j.error.fix}` });
    else if (j.state === "cancelled") parts.push({ kind: "acts", acts: [{ text: `**Stopped** · ${j.text}`, off: true }] });
    else if (j.state === "needs_sign_in") parts.push({ kind: "signin", provider: j.sign_in ?? j.provider, reason: j.sign_in_reason ?? "not_signed_in", request: j.sign_in_request ?? undefined, qid: j.sign_in_request ? `signin-${j.sign_in_request}` : undefined });
    else if (j.state === "provider_limit") parts.push(limitCard(j));
    else if (j.state === "awaiting_user") {
      const card = questionCard(j);
      if (card) parts.push(card);
    }
    return parts;
  }
  const stopped = STAGES.find((s) => s === j.stage);
  if (j.state === "awaiting_review" && stopped) {
    const w = STAGE_WORDS[stopped];
    announced.set(`${j.film}|${stopped}`, j.stage_reviews?.[stopped]?.revision ?? "");
    parts.push({
      kind: "ready",
      stage: stopped,
      who: `${w.name} ready for your review`,
      text: `It stops here because your review settings say so; nothing goes on until you approve ${w.the}.`,
      actions: [{ label: `Review ${w.the}`, primary: true, send: `__stage:${stopped}` }],
    });
  } else if (j.state === "awaiting_review") {
    const lines = j.scenes.length ? `${j.scenes.length} scene${j.scenes.length === 1 ? "" : "s"}` : "The script";
    parts.push({
      kind: "ready",
      who: "Script ready for your review",
      text: `${lines}. Review and approve the script before voicing begins.`,
      actions: [{ label: "Review the script", primary: true, send: "__review" }],
    });
  } else if (j.state === "done") {
    parts.push({ kind: "reply", text: `The film is made: **${j.duration ? `${Math.floor(j.duration / 60)}:${String(Math.round(j.duration % 60)).padStart(2, "0")}` : ""}** in ${took(j.seconds)}.`, actions: [{ label: "Play it", icon: "clip", send: "__play" }] });
  } else if (j.state === "legacy_review" && j.legacy_draft_revision) {
    const qid = `legacy-review-${j.legacy_draft_revision}`;
    if (!(chat.threads[j.film] ?? []).some((p) => p.qid === qid))
      parts.push({ kind: "legacy_review", qid, legacyRevision: j.legacy_draft_revision });
  } else if (j.state === "request_changed") {
    const outcome = j.admitted
      ? "The writer accepted the retry before its request changed. Check the current request in the film."
      : "The writer had not accepted this retry, so nothing was sent. Check the current request before you start it again.";
    parts.push({ kind: "acts", acts: [{ text: `**This request changed since it paused.** ${outcome}`, off: true }] });
    markRetried(j, j.admitted ? "Retry accepted before the request changed" : "Not sent: the request changed since it paused");
  } else if (j.state === "failed" && j.error) {
    // The active save-retry card shows this error and acts on its exact completed handoff.
    if (!j.continue_request || j.error.kind !== "draft_review_save_failed")
      parts.push({ kind: "reply", text: `**${j.error.title}.** ${j.error.detail} ${j.error.fix}` });
  } else if (j.state === "cancelled") {
    parts.push({ kind: "acts", acts: [{ text: "**Stopped** · finished scenes are kept; making it again carries on from there", off: true }] });
  } else if (j.state === "awaiting_user" && j.question?.question) {
    const card = questionCard(j);
    if (card) parts.push(card);
  } else if (j.state === "needs_sign_in") {
    parts.push({ kind: "signin", provider: j.sign_in ?? j.provider, reason: j.sign_in_reason ?? "not_signed_in", request: j.sign_in_request ?? undefined, qid: j.sign_in_request ? `signin-${j.sign_in_request}` : undefined });
  } else if (j.state === "provider_limit") {
    parts.push(limitCard(j));
  }
  return parts;
}

/** The writer paused at its plan's usage limit (0.3.1): when it resets, and the paused request the card acts on. */
function limitCard(j: JobView): ChatPart {
  const l = j.limit;
  const request = l?.request_id ?? undefined;
  return { kind: "limit", provider: l?.provider ?? j.provider, resetsAt: l?.resets_at ?? null, resetHint: l?.reset_hint ?? null, request, qid: `limit-${request ?? j.id}` };
}

/** A step the engine presented and carried on past ("Tell me and keep going"): one card per revision. */
function notices(j: JobView): ChatPart[] {
  const out: ChatPart[] = [];
  for (const stage of STAGES) {
    const r = j.stage_reviews?.[stage];
    const key = `${j.film}|${stage}`;
    if (!r || r.status !== "review_available" || announced.get(key) === r.revision) continue;
    announced.set(key, r.revision);
    const w = STAGE_WORDS[stage];
    out.push({ kind: "ready", stage, who: `${w.name} ready to look at`, text: `The film carries on; your review settings say to tell you. Approving ${w.the} is still yours to do.`, actions: [{ label: `Look at ${w.the}`, primary: true, send: `__stage:${stage}` }] });
  }
  return out;
}

/** The writer's question as a card in the film's conversation (once per question). */
function questionCard(j: JobView): ChatPart | null {
  const q = j.question;
  const qid = q?.question_id;
  if (!q?.question || !qid || (chat.threads[j.film] ?? []).some((p) => p.qid === qid)) return null;
  return {
    kind: "question",
    origin: "writer",
    who: "The writer asks",
    where: q.scene_id ? `Scene ${q.scene_id}` : undefined,
    text: q.question,
    options: q.options ?? [],
    allowText: q.allow_text ?? true,
    qid,
    foot: j.state === "running" ? "The script is paused until you answer. Nothing else runs meanwhile." : "The script is paused until you answer",
  };
}

/** How a make starts, in the chat: who writes, with what, and where it stops. */
function startText(j: JobView): string {
  const who = j.provider === "codex" ? "Codex" : "Claude";
  if (j.kind === "switch") return `**Switching the writer to ${who}** · a fresh session with the same brief; the stopped request is closed`;
  const how = [j.model, j.model && j.effort].filter(Boolean).join(", ");
  const files = j.attachments?.length ? ` · ${j.attachments.length} file${j.attachments.length === 1 ? "" : "s"} for the writer` : "";
  const stop = j.review === "stop" ? "stopping for your review" : j.review === "notify" ? "telling you and carrying on" : "no script review";
  return `**Making the film** · script by ${who}${how ? ` (${how})` : ""}${files}, ${stop}`;
}

export function applyJob(j: JobView) {
  const prior = jobs.list.find((job) => job.id === j.id);
  // The initial command reply or a timer tick can arrive after a newer event.
  if (prior && j.state === "running" && (prior.state !== "running" || prior.updated_ms > j.updated_ms || (prior.admitted && !j.admitted))) return;
  if (j.resume_request && j.admitted && !prior?.admitted) markRetried(j, "Trying again");
  setJobs(
    "list",
    produce((list) => {
      const i = list.findIndex((x) => x.id === j.id);
      if (i >= 0) list[i] = j;
      else list.unshift(j);
    }),
  );
  // The writer asks while the job runs (rw film make waits for the answer).
  const qid = j.question?.question_id ?? null;
  const asked = asking.get(j.id) ?? null;
  if (qid && qid !== asked) {
    const card = questionCard(j);
    if (card) addParts(j.film, card);
  } else if (!qid && asked && j.state === "running") {
    // answer_received: the writer took the answer and carries on.
    const card = (chat.threads[j.film] ?? []).find((p) => p.qid === asked);
    if (card && card.answered == null) markAnswered(j.film, asked, "answered");
  }
  asking.set(j.id, qid);
  const before = seen.get(j.id);
  seen.set(j.id, j.state);
  const told = notices(j);
  if (told.length) addParts(j.film, ...told);
  if (before === j.state) return;
  if (j.state === "running" && !before) {
    addParts(j.film, { kind: "acts", acts: [{ text: startText(j) }] });
  }
  if (j.state !== "running") {
    const parts = chatFor(j);
    if (j.caption_save_error) {
      parts.push({ kind: "reply", text: `**The captions choice could not be saved for future runs.** ${j.caption_save_error.detail} Choose captions again in the Look panel or in Export video.` });
    }
    addParts(j.film, ...parts);
    setFinishedTick({ film: j.film, job: j });
    if (j.kind === "switch" && j.state === "done") jobHooks.switched(j.film, j.provider);
  }
}

let started = false;
/** Read the job list once and follow it. */
export async function watchJobs() {
  if (started) return;
  started = true;
  if (inTauri() || isPreview()) {
    try {
      await studio.onJob(applyJob);
    } catch {
      // The host's current job list is still available without live updates.
    }
  }
  try {
    const list = await studio.jobs();
    const history: JobView[] = [];
    for (const j of list) {
      const live = jobs.list.find(job => job.id === j.id);
      if (live) {
        // A terminal event can beat a snapshot that still shows its job running.
        if (live.state === "running") applyJob(j);
      } else {
        seen.set(j.id, j.state);
        history.push(j);
      }
    }
    if (history.length) setJobs("list", reconcile([...jobs.list, ...history].sort((a, b) => b.started_ms - a.started_ms)));
  } catch {
    // Keep any job events already received.
  }
}
