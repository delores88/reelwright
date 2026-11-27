// The optional second opinion on a script (rw_studio::opinion, the host's
// opinion.rs): the provider that did not write the script reads the brief and
// the script in a fresh session and returns a verdict (ready or revise) and
// findings. It is off unless the user turns it on, and offered only while
// both Claude and Codex are signed in: it uses the other subscription's
// usage, and one subscription is always enough to make a film.
//
// This file keeps what Script review shows for the open film: this window's
// latest job for it, the saved review for the current script (or the latest
// one, marked stale when the script changed since), and which findings were
// applied. Starting, stopping and applying are in shell/actions.ts.
import { createStore } from "solid-js/store";
import { inTauri, isPreview, studio, type OpinionJob, type OpinionReport, type ScriptReview } from "../engine";
import { addParts, providers } from "./chat";
import { film } from "./film";
import { ui } from "./ui";

export type ProviderId = "claude" | "codex";
export const PROVIDER_NAME: Record<string, string> = { claude: "Claude", codex: "Codex" };
export const nameOf = (p: string | null | undefined) => (p ? PROVIDER_NAME[p] ?? p : "");
export const otherOf = (p: string | null | undefined): ProviderId => (p === "codex" ? "claude" : "codex");

/** Both Claude and Codex are signed in: only then is a second opinion offered. */
export function bothSignedIn(): boolean {
  const signed = providers().filter((p) => p.signed_in).map((p) => p.id);
  return signed.includes("claude") && signed.includes("codex");
}
/** The second opinion is on and can run. */
export const secondOpinionOn = () => ui.secondOpinion && bothSignedIn();

interface OpinionState {
  /** The film these belong to. */
  path: string | null;
  job: OpinionJob | null;
  result: OpinionReport | null;
  stale: boolean;
  /** Why the review could not be read, in plain words. */
  error: string | null;
  /** The finding being applied, and the ones applied from this review. */
  applying: number | null;
  applied: number[];
  /** The line a finding pointed at (Script review marks it). */
  focus: { scene: string; sentence: string | null } | null;
}
export const [opinion, setOpinion] = createStore<OpinionState>({ path: null, job: null, result: null, stale: false, error: null, applying: null, applied: [], focus: null });

/** Read the film's second opinion again (its job and saved review). */
export async function loadOpinion(path: string | null = film.path) {
  if (!path) return;
  try {
    const read = await studio.opinionRead(path);
    if (path !== film.path) return;
    const sameReview = opinion.path === path && opinion.result?.revision === read.result?.revision;
    setOpinion({ path, job: read.job, result: read.result, stale: read.stale, error: null, applied: sameReview ? opinion.applied : [], applying: null });
  } catch (e) {
    if (path !== film.path) return;
    const err = e as { title?: string; detail?: string };
    setOpinion({ path, error: err.detail ?? err.title ?? "The second opinion could not be read.", applying: null });
  }
}

/** Where a finding points, in the script's own numbering: "Scene 03, line 2". */
export function lineLabel(data: ScriptReview | null, line: { scene_id: string; sentence_id?: string }): string {
  const si = data?.scenes.findIndex((s) => s.id === line.scene_id) ?? -1;
  if (si < 0) return `Scene ${line.scene_id}`;
  const scene = `Scene ${String(si + 1).padStart(2, "0")}`;
  if (!line.sentence_id) return scene;
  const li = data!.scenes[si].lines.findIndex((l) => l.id === line.sentence_id);
  return li < 0 ? scene : `${scene}, line ${li + 1}`;
}

/** How many findings of each kind, in words: "2 blocking, 3 suggestions". */
export function countWords(r: OpinionReport): string {
  const blocking = r.findings.filter((f) => f.severity === "blocking").length;
  const suggestions = r.findings.length - blocking;
  if (!r.findings.length) return "no findings";
  const parts = [];
  if (blocking) parts.push(`${blocking} blocking`);
  if (suggestions) parts.push(`${suggestions} suggestion${suggestions === 1 ? "" : "s"}`);
  return parts.join(", ");
}

/** A finished second opinion says how it ended in the film's conversation, once. */
const announced = new Set<string>();
async function announce(path: string, job: OpinionJob) {
  if (announced.has(job.id)) return;
  announced.add(job.id);
  const who = nameOf(job.provider);
  if (job.state === "done") {
    const read = await studio.opinionRead(path, job.revision).catch(() => null);
    const r = read?.result;
    if (!r) return;
    addParts(path, {
      kind: "reply",
      text: `**Second opinion from ${who}: ${r.verdict === "ready" ? "ready" : "revise"}.** ${countWords(r)[0].toUpperCase()}${countWords(r).slice(1)}. Nothing changes until you apply a suggestion.`,
      actions: [{ label: "See the findings", primary: true, send: "__review" }],
    });
  } else if (job.state === "stopped") {
    addParts(path, { kind: "acts", acts: [{ text: `**Second opinion from ${who}** · stopped, nothing from it was saved`, off: true }] });
  } else if (job.state !== "running") {
    addParts(path, { kind: "reply", text: `**The second opinion from ${who} did not run.** ${job.message ?? ""}` });
  }
}

/** The line a finding is about, as the script reads now (null when it is not there). */
export function lineText(data: ScriptReview | null, line: { scene_id: string; sentence_id?: string }): string | null {
  if (!line.sentence_id) return null;
  return data?.scenes.find((s) => s.id === line.scene_id)?.lines.find((l) => l.id === line.sentence_id)?.text ?? null;
}

let following = false;
/** Follow second-opinion jobs: each change reads the open film's review again. */
export async function watchOpinions() {
  if (following || !(inTauri() || isPreview())) return;
  following = true;
  try {
    await studio.onOpinion(({ film: path, job }) => {
      if (path === film.path) {
        setOpinion({ path, job });
        if (job.state !== "running") void loadOpinion(path);
      }
      if (job.state !== "running") void announce(path, job);
    });
  } catch {
    following = false;
  }
}
