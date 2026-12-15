// The in-app updater's interface state (app/src-tauri/src/updates.rs, docs/UPDATER.md).
//
// The native side owns everything that matters: the browser approval, the
// one-use download, the checks and the handoff to Windows setup. This store
// only shows its public snapshot (status, versions, the approval code and
// address, progress and the last update's receipt) and sends the user's
// clicks. No proof, capability, plan or local path ever reaches it.
//
// Approve, Download and Install are one click each. While an approval waits
// in the browser, this asks the native side to poll (it sends at most one
// request per five seconds); a finished approval still needs the Download click.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createSignal } from "solid-js";
import { createStore, reconcile } from "solid-js/store";

export type UpdateStatus =
  | "idle"
  | "checking"
  | "current"
  /** A newer Reelwright exists that this copy cannot verify: named, with the Marketplace page; never offered. */
  | "unverifiable"
  | "available"
  | "awaiting_approval"
  | "approved"
  | "downloading"
  | "ready"
  | "installing"
  | "denied"
  | "expired"
  | "error";

/**
 * The last update's receipt, as the native side projects it (no paths).
 * `setup` is what became of Windows setup (`not_started` only when it never
 * ran); `relaunch` is the reopen request made after it, kept beside setup's
 * outcome, never in its place. No field claims that user data was preserved:
 * nothing checks that.
 */
export interface UpdateReceipt {
  status?: string;
  message?: string;
  from_version?: string;
  to_version?: string;
  launched_version?: string;
  installer_exit_code?: number;
  finished_at?: string;
  failed_at?: string;
  relaunch_at?: string;
  visible_readiness?: string;
  setup?: "not_started" | "finished" | "cancelled_or_failed" | "unknown" | "unconfirmed";
  /**
   * How setup's end was established: its exit seen through the handle Windows
   * gave (`observed`) or through one found by its program's path
   * (`observed_by_path`); not running when looked for (`not_running`); not
   * recorded (`not_recorded`); or not established (`unconfirmed`).
   */
  setup_end?: "observed" | "observed_by_path" | "not_running" | "not_recorded" | "unconfirmed";
  /** The person chose to continue past a setup whose end could not be established. */
  setup_guard?: "released_by_person";
  relaunch?: "requested" | "already_running" | "failed" | "deferred";
  relaunch_message?: string;
}
/**
 * Windows setup from an update that may still be running (the native
 * install-in-progress guard): no work starts until its end is established.
 * `can_continue` turns true only after the bound (15 minutes after setup
 * started), and never while the updater's helper is still open
 * (`setup_open`: setup or its security prompt is open); the message says
 * what Reelwright last saw.
 */
export interface SetupGuardView {
  state: "setup_open" | "running" | "unconfirmed" | "checking";
  to_version?: string | null;
  started_at?: string;
  can_continue: boolean;
  message: string;
}
export interface UpdateView {
  ok: boolean;
  status: UpdateStatus;
  busy: boolean;
  current_version: string;
  available_version: string | null;
  message: string;
  /** With status "unverifiable": the newer version this copy cannot verify, and where to get it. */
  unverifiable_version?: string | null;
  marketplace_page?: string | null;
  checked_at?: string | null;
  verification_code?: string | null;
  verification_uri?: string | null;
  expires_at?: string | null;
  progress_bytes?: number | null;
  total_bytes?: number | null;
  last_update?: UpdateReceipt | null;
  setup_guard?: SetupGuardView | null;
  /** A correction of the last update's receipt that could not be saved yet (the native side keeps trying). */
  receipt_note?: string | null;
}
export type UpdateAction = "check" | "authorize" | "poll" | "download" | "install" | "status" | "open" | "continue";

const START: UpdateView = { ok: true, status: "idle", busy: false, current_version: "", available_version: null, message: "" };
export const [update, setUpdate] = createStore<UpdateView>({ ...START });
/** Settings > Updates: "Check for updates automatically" (on by default, kept in the app's settings). */
export const [autoCheck, setAutoCheckSignal] = createSignal(true);
/** A refusal the native side gave a click (for example, the updater is only in the app). */
export const [updateNote, setUpdateNote] = createSignal<string | null>(null);

const inApp = () => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
const text = (reason: unknown) => (typeof reason === "string" ? reason : reason && typeof reason === "object" && "detail" in reason ? String((reason as { detail: unknown }).detail) : "The updater could not do that.");

function show(view: UpdateView) {
  setUpdate(reconcile({ ...START, ...view }));
  watchGuard();
}

/** While setup from an update may still be running, read the native state every 5 s (its words and the way on change). */
let guarding: number | null = null;
function watchGuard() {
  if (!update.setup_guard || !inApp()) {
    if (guarding !== null) window.clearInterval(guarding);
    guarding = null;
    return;
  }
  if (guarding !== null) return;
  guarding = window.setInterval(async () => {
    try {
      show(await invoke<UpdateView>("update_action", { action: "status" }));
    } catch {
      /* the next tick tries again */
    }
  }, 5000);
}

/** Statuses in which the window keeps reading the native state on its own. */
const MOVING: UpdateStatus[] = ["checking", "downloading", "installing"];
let reading: number | null = null;
let polling: number | null = null;

/** Read status every 0.7 s while an operation runs; stop when it settles. */
function follow() {
  if (reading !== null) return;
  reading = window.setInterval(async () => {
    try {
      show(await invoke<UpdateView>("update_action", { action: "status" }));
    } catch {
      /* the next tick tries again */
    }
    if (!update.busy && !MOVING.includes(update.status)) {
      window.clearInterval(reading!);
      reading = null;
      watchApproval();
    }
  }, 700);
}

/** While the approval waits in the browser, ask the native side to poll (it rate-limits itself). */
function watchApproval() {
  if (update.status !== "awaiting_approval") {
    if (polling !== null) window.clearInterval(polling);
    polling = null;
    return;
  }
  if (polling !== null) return;
  polling = window.setInterval(async () => {
    const expires = update.expires_at ? Date.parse(update.expires_at) : 0;
    if (update.status !== "awaiting_approval" || (expires && Date.now() > expires + 30_000)) {
      window.clearInterval(polling!);
      polling = null;
      if (update.status === "awaiting_approval") void act("poll");
      return;
    }
    if (!update.busy) await act("poll", true);
  }, 5500);
}

/** One of the user's clicks (or the approval poll). Returns at once; progress follows. */
export async function act(action: UpdateAction, quiet = false) {
  if (!inApp()) {
    if (!quiet) setUpdateNote("Updates are checked and installed by the Reelwright app itself.");
    return;
  }
  if (!quiet) setUpdateNote(null);
  try {
    show(await invoke<UpdateView>("update_action", { action }));
  } catch (reason) {
    if (!quiet) setUpdateNote(text(reason));
    return;
  }
  if (update.busy || MOVING.includes(update.status)) follow();
  else watchApproval();
}

export async function setAutoCheck(on: boolean) {
  if (!inApp()) return setAutoCheckSignal(on);
  try {
    setAutoCheckSignal(await invoke<boolean>("update_auto_check", { enabled: on }));
  } catch (reason) {
    setUpdateNote(text(reason));
  }
}

/** On start: read the native state and the setting, and hear the automatic check's findings. */
export async function startUpdates() {
  if (!inApp()) return;
  try {
    show(await invoke<UpdateView>("update_action", { action: "status" }));
    setAutoCheckSignal(await invoke<boolean>("update_auto_check", {}));
  } catch {
    /* Settings shows the state when it opens */
  }
  await listen<UpdateView>("update-status", (e) => {
    if (!update.busy) show(e.payload);
  });
  if (update.busy || MOVING.includes(update.status)) follow();
  else watchApproval();
}

/** The quiet indicator's words, or none when there is nothing to say. */
export function indicator(): string | null {
  const v = update.available_version;
  switch (update.status) {
    case "available":
      return v ? `Update ${v} available` : "Update available";
    case "unverifiable":
      return "Newer Reelwright on the Marketplace";
    case "awaiting_approval":
      return "Approve the update in your browser";
    case "approved":
      return "Update approved: ready to download";
    case "downloading": {
      const total = update.total_bytes ?? 0;
      const pct = total ? Math.floor(((update.progress_bytes ?? 0) / total) * 100) : 0;
      return `Downloading update ${pct}%`;
    }
    case "ready":
      return "Update ready to install";
    case "installing":
      return "Installing update";
    default:
      return null;
  }
}

/** The one next step a status offers, as the button says it. */
export function nextStep(): { action: UpdateAction; label: string } | null {
  switch (update.status) {
    case "idle":
    case "current":
    case "unverifiable":
    case "error":
    case "denied":
    case "expired":
      return { action: "check", label: "Check for updates" };
    case "available":
      return { action: "authorize", label: "Approve in browser" };
    case "approved":
      return { action: "download", label: "Download update" };
    case "ready":
      return { action: "install", label: "Install update..." };
    default:
      return null;
  }
}

/**
 * Plain words for the last update's receipt, or none. Each says only what the
 * receipt shows: setup's own outcome first, then the reopen's when it failed.
 * "Did not install" only when setup never started.
 */
/** Compare two version numbers (0.9.1, 0.10.0): below zero when `a` is the older; null when either isn't numbers and dots. */
export function compareVersions(a: string, b: string): number | null {
  const parts = (v: string) => (/^\d+(\.\d+)*$/.test(v.trim()) ? v.trim().split(".").map(Number) : null);
  const x = parts(a);
  const y = parts(b);
  if (!x || !y) return null;
  for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (x[i] ?? 0) - (y[i] ?? 0);
  return 0;
}
export function receiptText(r: UpdateReceipt | null | undefined, current?: string | null): string | null {
  if (!r?.status) return null;
  // What became of an update is told only while it's about this copy (0.9.2: 0.9.1's Settings still
  // said "Last update to 0.5.2: setup was started."). A record of an update to a version older than
  // the one running is history; one to the version running is settled by the fact that it runs.
  const age = current && r.to_version ? compareVersions(r.to_version, current) : null;
  if (age !== null && age < 0) return null;
  if (age === 0 && r.status !== "relaunch_version_confirmed") return `Last update: ${r.from_version ? `${r.from_version} to ${r.to_version}` : `to ${r.to_version}`}, installed.`;
  const to = r.to_version ? ` to ${r.to_version}` : "";
  const code = typeof r.installer_exit_code === "number" ? ` (exit code ${r.installer_exit_code})` : "";
  const reopen = r.relaunch === "failed" ? ` Reelwright could not be reopened on its own. ${r.relaunch_message ?? "Open it from its Windows shortcut."}` : "";
  switch (r.status) {
    case "relaunch_version_confirmed":
      return `Last update: ${r.from_version ?? "earlier version"}${to}, installed and reopened.`;
    case "installer_finished":
      return `Last update: Windows setup finished${to}.${reopen}`;
    case "installer_cancelled_or_failed":
      return `Last update${to}: Windows setup was cancelled or did not finish${code}.${reopen}`;
    case "installer_result_unknown":
      if (r.setup_end === "not_running" || r.setup_end === "not_recorded") return `Last update${to}: ${r.message ?? "its result is not known."}${reopen}`;
      return `Last update${to}: Windows setup was started, but its result could not be read.${reopen}`;
    case "installer_unconfirmed":
      return r.setup_guard === "released_by_person"
        ? `Last update${to}: Windows setup was started, and Reelwright could not confirm that it ended. You chose to continue.`
        : `Last update${to}: Windows setup was started, and Reelwright could not confirm that it has ended.`;
    case "installing":
    case "waiting_for_shutdown":
      // Reelwright is open, so setup is not running now; the copy that runs says how it ended.
      return current && age !== null ? `Last update${to}: Windows setup was started, but this is still Reelwright ${current}.` : `Last update${to}: Windows setup was started.`;
    case "failed":
      // The helper writes "failed" only when setup never started.
      if (r.setup && r.setup !== "not_started") return `Last update${to}: ${r.message ?? "its result is not known."}`;
      return `Last update did not install. ${r.message ?? ""}`.trim();
    default:
      return null;
  }
}
