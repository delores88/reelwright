// State for slice 4's screens: the first-launch "Get the film engine" step,
// the Hardware check and the Accounts dialog.
import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import { asError, type BridgeError } from "../bridge";
import { s4, type HardwareVerdict, type SetupProgress, type SetupStatus } from "../engine/slice4";

/* ---------------------------------------------------------------- first launch */

interface SetupState {
  /** Show the first-launch screen in place of the workspace. */
  open: boolean;
  status: SetupStatus | null;
  phase: "idle" | "checking" | "downloading" | "cancelling" | "stopped" | "failed" | "done";
  progress: Record<string, SetupProgress>;
  error: BridgeError | null;
  /** The user chose "Not now": the Library opens, the Studio's make card says what is missing. */
  skipped: boolean;
}
export const [setup, setSetup] = createStore<SetupState>({ open: false, status: null, phase: "idle", progress: {}, error: null, skipped: false });

/** On start: open the first-launch screen when the narrator model or FFmpeg is
 * missing. Also "Check again" and the check after a download stops: it only
 * reads the status, and never hides a stopped or failed download's notice. */
export async function checkEngine(open = true) {
  try {
    const status = await s4.setupStatus();
    setSetup("status", status);
    if (status.ready) setSetup({ phase: "done", error: null });
    if (!status.ready && open && !setup.skipped) setSetup("open", true);
    return status;
  } catch (reason) {
    setSetup("error", asError(reason));
    return null;
  }
}

let unlisten: (() => void) | null = null;

/** Download what is missing (resumes what an earlier attempt kept). */
export async function downloadEngine() {
  if (setup.phase === "downloading") return;
  setSetup({ phase: "downloading", error: null });
  unlisten ??= await s4.onSetup((p) => setSetup("progress", p.component, p));
  try {
    const status = await s4.setupStart();
    setSetup({ status, phase: status.ready ? "done" : "idle" });
  } catch (reason) {
    const error = asError(reason);
    setSetup({ phase: error.kind === "cancelled" ? "stopped" : "failed", error: error.kind === "cancelled" ? null : error });
    void checkEngine(false);
  }
}

export async function cancelDownload() {
  if (setup.phase !== "downloading") return;
  setSetup("phase", "cancelling");
  try {
    await s4.setupCancel();
  } catch {
    // The download ends by itself; its answer says how.
  }
}

/** Bytes already here for a part, from the last progress seen (resume). */
export const keptBytes = (id: string): number => setup.progress[id]?.received ?? 0;

/* ---------------------------------------------------------------- hardware */

export const [hardware, setHardware] = createStore<{ open: boolean; busy: boolean; verdict: HardwareVerdict | null; error: BridgeError | null }>({ open: false, busy: false, verdict: null, error: null });

export async function runHardwareCheck() {
  setHardware({ open: true, busy: true, error: null });
  try {
    setHardware({ verdict: await s4.hardware(), busy: false });
  } catch (reason) {
    setHardware({ error: asError(reason), busy: false });
  }
}

/* ---------------------------------------------------------------- accounts dialog */

export const [accountsOpen, setAccountsOpen] = createSignal(false);
