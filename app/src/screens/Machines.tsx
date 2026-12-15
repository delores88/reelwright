// Machines: this computer, and the render helpers Reelwright can send GPU
// work to. Adapted from RTX Bridge's Devices and Connection screens
// (ui/index.html and ui/app.js at dbc1e2c): a card for this computer, the
// list of devices with live status, an Add a device wizard, and per-device
// Test / repair / remove. See PROVENANCE.md.
import { createResource, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { createStore, produce, reconcile, unwrap } from "solid-js/store";
import {
  asError,
  bridge,
  BLENDER_VERSION,
  diskGigabytes,
  gigabytes,
  vendorLabel,
  type BridgeError,
  type GpuInfo,
  type HelperProfile,
  type ActiveJob,
  type LiveStatus,
  type Receipt,
  type KeptReport,
  type Recovery,
  type Shown,
  type Unresolved,
  type RenderDone,
  type RenderSnapshot,
  type WorkerRemoval,
} from "../bridge";
import { openHardware } from "./Hardware";
import { ErrorCard, Icon, Meter } from "../components/parts";
import AddHelper from "./AddHelper";

interface RenderState {
  requestId: string | null;
  phase: "starting" | "running" | "fetching" | "done" | "failed";
  frame: number;
  total: number;
  device: string;
  frameSeconds: number[];
  log: string[];
  frames: { name: string; data_url: string }[];
  folder: string | null;
  cleaned: boolean;
  elapsed: number | null;
  /** What rendered, as the native side established it. */
  evidence: string | null;
  /** Frames that passed every check, and previews that could not be made. */
  verified: number;
  previewsSkipped: number;
  cancel: string;
  error: BridgeError | null;
  reconciled: string | null;
}

/** The test render is ten frames. A helper's word never changes that. */
const TEST_FRAMES = 10;

/** A card's render state from the native side's record of a running job. */
function fromActive(job: ActiveJob, log: string[]): RenderState {
  return {
    requestId: job.request_id,
    phase: job.phase,
    frame: Math.min(job.frame, TEST_FRAMES),
    total: TEST_FRAMES,
    device: job.message,
    frameSeconds: job.frame_seconds.slice(0, TEST_FRAMES),
    log,
    frames: [],
    folder: null,
    cleaned: false,
    elapsed: null,
    evidence: null,
    verified: 0,
    previewsSkipped: 0,
    cancel: job.cancel,
    error: null,
    reconciled: null,
  };
}

/** What a helper's own record says about how a job ended, in words. */
export function receiptWords(name: string, receipt: Receipt): string {
  return receipt.state === "finished"
    ? receipt.cancelled
      ? `${name} says the job was stopped before it finished.`
      : `${name} says the job finished (exit code ${receipt.exit_code ?? "unknown"}) with ${receipt.outputs.length} files.`
    : receipt.state === "running"
      ? `${name} says the job is still running.`
      : `${name} says the job was interrupted, and it doesn't know how far it got.`;
}

/** Unsettled results folders, grouped by what is wrong, in a fixed order. */
function byKind(list: Recovery["unresolved"]): [string, Recovery["unresolved"]][] {
  const groups = new Map<string, Recovery["unresolved"]>();
  for (const u of list) groups.set(u.pending, [...(groups.get(u.pending) ?? []), u]);
  return [...groups.entries()];
}

/** One line per kind of results folder that recovery could not settle. */
/** The worker card a refused change gives when it could not put back what it had moved (rw-bridge `unrestored`). */
const needsRepair = (error: BridgeError) => error.kind === "worker_failed" && error.title.endsWith("needs repair");
/** The helper is running a job, a check or another install, so a repair changed nothing (rw-bridge `busy`, `worker_running`). */
const workerBusy = (error: BridgeError) => error.kind === "worker_failed" && (error.title.endsWith(" is busy") || error.title.endsWith(" is in use"));
/** The live check's refusal of a worker this version can't use (rw-bridge worker::current). Whether that worker is older or
 *  newer is not known (a helper shared with a newer Reelwright can be newer), so the card says incompatible, never older. */
const incompatible = (error: BridgeError) => needsRepair(error) && error.detail.includes("incompatible");
/** The card a repair gives when someone's folder is where the worker program belongs (rw-bridge `fenced`): Remove worker keeps those files, then Install worker. */
const needsReinstall = (error: BridgeError) => error.kind === "worker_failed" && error.title.endsWith("needs to be removed and installed again");
/** The Keep earlier results error that means the owner's choice is not on disk (rw-bridge `unrecorded_keep`). */
const UNSAVED_KEEP = "Your choice to keep earlier results wasn't saved";

const PENDING_WORDS: Record<string, string> = {
  unreadable_journal: "the record of a half-done replacement can't be read. It is kept as it is.",
  restore_blocked: "the folder is missing and the earlier set couldn't be put back yet: something in it is open.",
  conflict: "the folder holds files that are not the set being saved. Both sets are kept.",
  cleanup_pending: "saved, but the earlier set beside it couldn't be deleted yet. Reelwright tries again on every start.",
  unreadable_index: "a record Reelwright can't read or reach. It is kept.",
  inaccessible: "something recovery has to look at can't be examined: Windows denied access or answered with another error. Nothing is taken as missing; everything is kept.",
  earlier_kept: "an earlier set of results is kept beside the folder, because nothing proves the replacement that moved it aside finished.",
  recovery_unavailable: "recovery couldn't run: Reelwright's results folder or its own record files can't be opened. Nothing was changed.",
};
/** Kinds where the owner can keep the earlier results (rw_bridge keep_earlier_results): put back, or made visible beside the folder. */
const KEEPABLE = new Set(["unreadable_journal", "earlier_kept"]);

function fromDone(done: RenderDone, log: string[]): RenderState {
  const evidence = done.passed?.evidence;
  return {
    requestId: done.request_id,
    phase: done.error ? "failed" : "done",
    frame: done.error ? 0 : TEST_FRAMES,
    total: TEST_FRAMES,
    device: evidence
      ? `Rendered on ${evidence.device_names.join(", ") || "the GPU"} (${evidence.device})${
          evidence.driver_confirmed === true ? ", confirmed by the graphics driver" : ""
        }`
      : "",
    frameSeconds: [],
    log,
    frames: done.frames,
    folder: done.folder,
    cleaned: done.passed?.cleaned ?? false,
    elapsed: done.passed?.report.receipt.elapsed_s ?? null,
    evidence: evidence ? evidence.device : null,
    verified: done.frames_verified,
    previewsSkipped: done.thumbnails_skipped,
    cancel: done.cancel,
    error: done.error,
    reconciled: done.reconciled ? receiptWords(done.helper_id, done.reconciled) : null,
  };
}

interface CardState {
  busy: string | null;
  note: string | null;
  error: BridgeError | null;
  confirmRemove: boolean;
  removeLocalOnly: boolean;
  /** A refused removal that could not put back what it moved: the worker needs Repair, not a removal. */
  needsRepair: BridgeError | null;
  /** A repair refused because someone's folder is where the worker belongs: Remove worker (which keeps it), then Install worker. */
  needsReinstall: BridgeError | null;
  /** The last Repair or Install found the helper busy: nothing was changed, and it can be tried again. */
  repairBusy: BridgeError | null;
  blenderDraft: string;
  blenderEnrollment: string | null;
  /** The path box for a Blender that is already on the helper, opened from the Blender panel. */
  blenderManual: boolean;
  /** Finding or installing Blender on the helper (rw_bridge::blender_install); thenRender is the enrollment a Test render waits on. */
  blender: { requestId: string | null; step: number; total: number; message: string; cancelling: boolean; thenRender: string | null } | null;
  render: RenderState | null;
}

const emptyCard = (): CardState => ({
  busy: null,
  note: null,
  error: null,
  confirmRemove: false,
  removeLocalOnly: false,
  needsRepair: null,
  needsReinstall: null,
  repairBusy: null,
  blenderDraft: "",
  blenderEnrollment: null,
  blenderManual: false,
  blender: null,
  render: null,
});

type Health = { state: "checking" | "ready" | "busy" | "attention" | "offline"; label: string };

/** An earlier test render on a helper whose outcome is unknown, kept reachable while a newer one is on the card. */
interface OlderJob {
  requestId: string;
  /** The helper's own record, once Check result asked. */
  reconciled: Receipt | null;
}

/** What Keep earlier results reported, and the folder it was about. */
type KeptShown = KeptReport & { folder: string };

/**
 * The results-folder panel's state, kept for this run of the app rather than for one visit to Machines: the latest recovery
 * list, the Keep or Check again in flight, the last Keep report, each line's own failed Keep (keyed by the line's set), and the
 * kept sets recovery moved into view. Leaving Machines and coming back shows the same state, a Keep that ends while the screen
 * is away still lands here, and one line's Keep never clears another line's warning.
 */
const [recoveryNow, setRecoveryNow] = createSignal<Recovery | null | undefined>(undefined);
const [keepingKey, setKeepingKey] = createSignal<string | null>(null);
const [rechecking, setRechecking] = createSignal(false);
const [keptReport, setKeptReport] = createSignal<KeptShown | null>(null);
/** Each line's failed Keep, with the line itself, so the choice can always be tried again even after its line has left the list. */
const [keepErrors, setKeepErrors] = createSignal<Record<string, { folder: string; item: Unresolved; error: BridgeError }>>({});
const [shownSets, setShownSets] = createSignal<Shown[]>([]);
/** Every line's failed Keep but `key`'s. */
const keepErrorsWithout = (key: string) => setKeepErrors((all) => Object.fromEntries(Object.entries(all).filter(([other]) => other !== key)));

/** What a worker removal left on the helper, in words: where kept files are, by path, and whether a file in use stayed. */
function removalWords(name: string, worker: WorkerRemoval | null): string {
  if (!worker) return "";
  const kept = worker.kept.length
    ? ` Files someone had left where the worker belongs are kept on ${name}, whole, in ${worker.kept.join("; ")}; nothing in them was deleted. Look through them and delete them there if you don't need them.`
    : "";
  const left = worker.leftover ? ` A file that was in use stayed in Reelwright's folder on ${name}; the next install or removal clears it.` : "";
  const alone = worker.left_alone?.length
    ? ` Reelwright left ${worker.left_alone.join("; ")} on ${name} exactly as ${worker.left_alone.length === 1 ? "it was" : "they were"}: ${worker.left_alone.length === 1 ? "its name looks like" : "their names look like"} a worker Reelwright moved out of service, but nothing shows Reelwright put ${worker.left_alone.length === 1 ? "it" : "them"} there.`
    : "";
  return kept + left + alone;
}
/** A card with no enrollment from the bridge can't say which saved computer it means: nothing is sent. */
const staleCard = (helper: HelperProfile): BridgeError => ({
  kind: "local",
  title: `${helper.name} must be read again before it can be changed`,
  detail: "This card has no enrollment from Reelwright, so it cannot say which saved computer it means.",
  fix: "The list is being read again. Choose it once more once it has refreshed.",
});

function health(helper: HelperProfile, live: LiveStatus | undefined): Health {
  if (!live) return { state: "checking", label: "Checking…" };
  if (!live.reachable) {
    const kind = live.error?.kind;
    if (kind === "unreachable" || kind === "timeout" || kind === "dropped") return { state: "offline", label: "Can't reach it" };
    return { state: "attention", label: "Needs attention" };
  }
  // A worker an install or repair didn't confirm comes first, even beside an earlier record: it may not be the one recorded.
  if (helper.worker_unconfirmed) return { state: "attention", label: "Worker not confirmed" };
  if (live.error || !helper.worker) return { state: "attention", label: helper.worker ? "Needs attention" : "Worker not installed" };
  if (live.worker && live.worker.jobs.length > 0) return { state: "busy", label: "Running a job" };
  return { state: "ready", label: "Ready" };
}

function GpuLine(props: { gpu: GpuInfo }) {
  return (
    <div class="gpu-line">
      <div class="gpu-head">
        <Icon name="chip" />
        <strong>{props.gpu.name}</strong>
        <span class="muted">
          {gigabytes(props.gpu.vram_used_mb)} of {gigabytes(props.gpu.vram_total_mb)} in use
          {props.gpu.utilization_pct != null ? ` · ${props.gpu.utilization_pct}% busy` : ""}
        </span>
      </div>
      <Meter
        value={props.gpu.vram_used_mb}
        max={props.gpu.vram_total_mb}
        label={`${gigabytes(props.gpu.vram_used_mb)} of ${gigabytes(props.gpu.vram_total_mb)} graphics memory in use`}
      />
    </div>
  );
}

export default function Machines() {
  const [machine] = createResource(() => bridge.thisComputer());
  /** The worker this PC installs, shown on a Needs repair card before anything is replaced. */
  const [ownWorker] = createResource(() => bridge.workerVersion().catch(() => null));
  // A store reconciled by id, so a live refresh updates the numbers in place
  // and never rebuilds a card someone is typing in.
  const [helpers, setHelpers] = createStore<HelperProfile[]>([]);
  const putHelpers = (fresh: HelperProfile[]) => setHelpers(reconcile(fresh, { key: "id" }));
  const [loadError, setLoadError] = createSignal<BridgeError | null>(null);
  const [live, setLive] = createStore<Record<string, LiveStatus | undefined>>({});
  const [cards, setCards] = createStore<Record<string, CardState>>({});
  const [adding, setAdding] = createSignal(false);
  // A live check on a helper without a worker probes its GPU. Wait for a card action
  // when the owner closed setup before installation, including on the next poll.
  const deferredEnrollments = new Set<string>();
  /** What the last removal left behind, said once the card is gone. */
  const [removed, setRemoved] = createSignal<string | null>(null);
  /** The highest board revision applied per job, and the jobs whose end was shown. */
  const revisions = new Map<string, number>();
  const ended = new Set<string>();
  /** Set once this screen has closed: nothing that arrives later acts for it. */
  let disposed = false;
  /** The app refused this screen's registration for live progress or job ends: the native record is read instead. */
  const [liveLost, setLiveLost] = createSignal(false);
  /** Per helper, older jobs whose outcome is unknown, kept reachable while a newer one is on the card. */
  const [older, setOlder] = createStore<Record<string, OlderJob[]>>({});
  const rememberOlder = (helperId: string, requestId: string, reconciled: Receipt | null) => {
    if ((older[helperId] ?? []).some((job) => job.requestId === requestId)) return;
    setOlder(helperId, (list) => [...(list ?? []), { requestId, reconciled }]);
  };
  const jobKey = (helperId: string, requestId: string) => `${helperId}\n${requestId}`;

  const card = (id: string): CardState => cards[id] ?? emptyCard();
  const patch = (id: string, change: (state: CardState) => void) => {
    if (!cards[id]) setCards(id, emptyCard());
    setCards(id, produce(change));
  };
  const replaceHelper = (helper: HelperProfile) => {
    if (helper.enrollment) deferredEnrollments.delete(helper.enrollment);
    setHelpers((item) => item.id === helper.id, reconcile(helper));
  };

  async function loadHelpers() {
    try {
      putHelpers(await bridge.listHelpers());
      setLoadError(null);
    } catch (reason) {
      setLoadError(asError(reason));
    }
  }
  async function refreshLive(id: string) {
    try {
      const status = await bridge.live(id);
      setLive(id, status);
      // The check also refreshes what is saved (GPU reading, worker state).
      putHelpers(await bridge.listHelpers());
    } catch (reason) {
      setLive(id, { helper_id: id, reachable: false, gpus: [], worker: null, error: asError(reason), checked_at: 0 });
    }
  }
  const refreshAll = () => {
    for (const helper of helpers) {
      if (!helper.enrollment || !deferredEnrollments.has(helper.enrollment)) void refreshLive(helper.id);
    }
  };

  /** One action on one helper: busy label while it runs, a card if it fails. */
  async function act(id: string, label: string, work: () => Promise<string | void>) {
    patch(id, (state) => {
      state.busy = label;
      state.error = null;
      state.note = null;
    });
    try {
      const note = await work();
      patch(id, (state) => {
        state.note = note ?? null;
      });
    } catch (reason) {
      patch(id, (state) => {
        state.error = asError(reason);
      });
    } finally {
      patch(id, (state) => {
        state.busy = null;
      });
    }
  }

  const test = (helper: HelperProfile) =>
    act(helper.id, "Testing…", async () => {
      const result = await bridge.test(helper.id);
      replaceHelper(result.helper);
      void refreshLive(helper.id);
      return `Signed in to ${result.sign_in.os.hostname || helper.name} in ${(result.sign_in.latency_ms / 1000).toFixed(1)} s. ${result.sign_in.os.label}.`;
    });
  /** Install or Repair worker, for the enrollment this card shows: if the id names another computer by now, the bridge installs
   *  nothing. The bridge records that an install is under way before it sends anything, so a failure (or a stop) part way
   *  leaves the card saying the worker isn't confirmed. */
  const installWorker = (helper: HelperProfile) =>
    act(helper.id, helper.worker || helper.worker_unconfirmed ? "Repairing the worker…" : "Installing the worker…", async () => {
      const wasInstalled = helper.worker != null || helper.worker_unconfirmed != null;
      if (!helper.enrollment) {
        void loadHelpers();
        throw staleCard(helper);
      }
      let updated: HelperProfile;
      patch(helper.id, (state) => {
        state.repairBusy = null;
      });
      try {
        updated = await bridge.installWorker(helper.id, helper.enrollment);
      } catch (reason) {
        const error = asError(reason);
        // An install that may have put its program in place is recorded on the helper as not confirmed, and a helper that
        // was replaced meanwhile is another computer now: either way, show the list as it is.
        void loadHelpers();
        if (workerBusy(error)) {
          // The helper is running a job or another install: nothing was changed. Say so where Repair was chosen, and let it be tried again.
          patch(helper.id, (state) => {
            state.repairBusy = error;
          });
          return;
        }
        if (needsReinstall(error)) {
          // Someone's folder is where the worker belongs: nothing was installed or deleted.
          // The way on is Remove worker (which keeps that folder), then Install worker.
          patch(helper.id, (state) => {
            state.needsReinstall = error;
          });
          return;
        }
        throw error;
      }
      patch(helper.id, (state) => {
        state.needsRepair = null;
        state.needsReinstall = null;
        state.repairBusy = null;
      });
      replaceHelper(updated);
      void refreshLive(helper.id);
      // Confirmed by the install's last check. A rollback copy of an earlier worker that a program
      // still has open stays until the next Repair worker.
      const left = updated.worker?.rollback_left
        ? ` A rollback copy of the earlier worker on ${helper.name} couldn't be deleted yet because a program has it open; it is kept, and the next Repair worker deletes it.`
        : "";
      return (wasInstalled ? `Worker ${updated.worker?.version} reinstalled and checked.` : `Worker ${updated.worker?.version} installed and checked.`) + left;
    });
  /** Remove only the worker (the helper stays), for the enrollment this card shows: if the id names another computer by now,
   *  the bridge removes nothing. Files someone left where the worker belongs are kept on the helper, and named. */
  const removeWorker = (helper: HelperProfile) =>
    act(helper.id, "Removing the worker…", async () => {
      if (!helper.enrollment) {
        void loadHelpers();
        throw staleCard(helper);
      }
      let done;
      try {
        done = await bridge.removeWorker(helper.id, helper.enrollment);
      } catch (reason) {
        const error = asError(reason);
        // Another computer holds this name now: show the list as it is.
        if (error.title.endsWith("was replaced before it could be removed")) void loadHelpers();
        throw error;
      }
      patch(helper.id, (state) => {
        state.needsReinstall = null;
      });
      replaceHelper(done.helper);
      void refreshLive(helper.id);
      return `Worker removed from ${helper.name}.${removalWords(helper.name, done.worker)} Choose Install worker to put it back.`;
    });
  const remove = (helper: HelperProfile, localOnly: boolean) =>
    act(helper.id, "Removing…", async () => {
      let report;
      // The enrollment goes exactly as the bridge gave it, even for a helper saved before enrollment ids
      // (the bridge derives one for those). A card with none is stale: nothing is sent.
      if (!helper.enrollment) {
        void loadHelpers();
        throw staleCard(helper);
      }
      try {
        // One call, for the enrollment this card shows: if the id names another
        // computer by now, the bridge removes nothing.
        report = await bridge.forget(helper.id, helper.enrollment, !localOnly);
      } catch (reason) {
        const error = asError(reason);
        if (needsRepair(error)) {
          // The refused removal could not put everything back. Nothing was deleted; the worker
          // needs Repair, and "Remove from this computer only" is not the answer.
          patch(helper.id, (state) => {
            state.needsRepair = error;
            state.removeLocalOnly = false;
          });
          return;
        }
        if (error.title.endsWith("was replaced before it could be removed")) {
          // Another computer holds this name now: show the list as it is.
          void loadHelpers();
        } else {
          // The worker couldn't be taken off the helper. Keep the helper in
          // the list and offer to forget it on this computer only.
          patch(helper.id, (state) => {
            state.removeLocalOnly = true;
          });
        }
        throw error;
      }
      putHelpers(unwrap(helpers).filter((item) => item.id !== helper.id));
      const jobs = report.retired_jobs ? ` ${report.retired_jobs} job${report.retired_jobs === 1 ? "" : "s"} it had closed here.` : "";
      setRemoved(`Removed ${helper.name}.${jobs}${removalWords(helper.name, report.worker)} This computer's SSH key is still authorized on ${helper.name} until you remove it there.`);
    });

  async function startRender(helper: HelperProfile, enrollment: string) {
    // The new job takes the card: what it showed is superseded (kept reachable below if its outcome is unknown).
    supersede(helper.id, card(helper.id).render, null);
    patch(helper.id, (state) => {
      state.error = null;
      state.note = null;
      state.blenderEnrollment = null;
      state.render = {
        requestId: null,
        phase: "starting",
        frame: 0,
        total: 10,
        device: "",
        frameSeconds: [],
        log: [],
        frames: [],
        folder: null,
        cleaned: false,
        elapsed: null,
        evidence: null,
        verified: 0,
        previewsSkipped: 0,
        cancel: "not_requested",
        error: null,
        reconciled: null,
      };
    });
    try {
      const requestId = await bridge.testRenderStart(helper.id, enrollment);
      patch(helper.id, (state) => {
        // Only the card that is still waiting for this start takes the id.
        if (state.render && state.render.requestId === null && state.render.phase === "starting") {
          state.render.requestId = requestId;
        }
      });
      // A fast job may have ended before its id came back: its end was held, and lands now.
      releaseHeld(helper.id);
      // The job may have moved on, or even ended, before its id arrived
      // here. Ask the native side where it stands now. The job did start:
      // if the record can't be read, live events still arrive, so this is
      // not a failed render.
      try {
        const now = await bridge.renderState();
        if (!disposed) applySnapshot(now, requestId);
      } catch {
        // Keep the card as it is; progress and the end arrive as events.
      }
    } catch (reason) {
      patch(helper.id, (state) => {
        if (state.render) {
          state.render.phase = "failed";
          state.render.error = asError(reason);
        }
      });
      // Ends held for this start belong to other jobs: they take their usual way.
      releaseHeld(helper.id);
    }
  }
  /** Per helper, job ends that arrived while its card was starting a job whose id hadn't come back yet (a fast job can end
   *  first). Held, never dismissed, until that id is known; then each lands as any end would. */
  const held = new Map<string, RenderDone[]>();
  const startingWithoutId = (helperId: string) => {
    const render = card(helperId).render;
    return render != null && render.requestId === null && render.phase === "starting";
  };
  function releaseHeld(helperId: string) {
    const waiting = held.get(helperId) ?? [];
    held.delete(helperId);
    for (const done of waiting) landDone(done);
  }
  async function testRender(helper: HelperProfile) {
    const enrollment = helper.enrollment;
    if (!enrollment) {
      patch(helper.id, (state) => { state.error = staleCard(helper); });
      void loadHelpers();
      return;
    }
    if (!helper.blender_python) {
      patch(helper.id, (state) => {
        state.blenderEnrollment = enrollment;
      });
      return;
    }
    await startRender(helper, enrollment);
  }
  const saveBlenderAndRender = (helper: HelperProfile) =>
    act(helper.id, "Saving…", async () => {
      const enrollment = card(helper.id).blenderEnrollment;
      if (!enrollment || enrollment !== helper.enrollment) {
        void loadHelpers();
        throw staleCard(helper);
      }
      const updated = await bridge.setBlender(helper.id, enrollment, card(helper.id).blenderDraft.trim() || null);
      replaceHelper(updated);
      if (updated.blender_python) await startRender(helper, enrollment);
    });
  /** Find Blender on the helper, or install it there for its user; after a Test render asked for it, the render follows. */
  async function setUpBlender(helper: HelperProfile, thenRender: boolean) {
    const enrollment = helper.enrollment;
    if (!enrollment) {
      patch(helper.id, (state) => {
        state.error = staleCard(helper);
      });
      void loadHelpers();
      return;
    }
    patch(helper.id, (state) => {
      state.error = null;
      state.note = null;
      state.blenderEnrollment = null;
      state.blenderManual = false;
      state.blender = { requestId: null, step: 0, total: 4, message: `Starting on ${helper.name}…`, cancelling: false, thenRender: thenRender ? enrollment : null };
    });
    try {
      const requestId = await bridge.installBlender(helper.id, enrollment);
      patch(helper.id, (state) => {
        if (state.blender && !state.blender.requestId) state.blender.requestId = requestId;
      });
    } catch (reason) {
      patch(helper.id, (state) => {
        state.blender = null;
        state.error = asError(reason);
      });
    }
  }
  async function cancelBlender(helper: HelperProfile) {
    const requestId = card(helper.id).blender?.requestId;
    if (!requestId) return;
    try {
      await bridge.installBlenderCancel(requestId);
      patch(helper.id, (state) => {
        if (state.blender) state.blender.cancelling = true;
      });
    } catch (reason) {
      patch(helper.id, (state) => {
        state.error = asError(reason);
      });
    }
  }
  // The native side keeps the answer on its record of the job, so it is
  // shown again after this screen leaves and comes back.
  const checkResult = (helper: HelperProfile, requestId: string) =>
    act(helper.id, "Checking…", async () => {
      const receipt = await bridge.reconcile(helper.id, requestId);
      patch(helper.id, (state) => {
        if (state.render?.requestId === requestId) state.render.reconciled = receiptWords(helper.name, receipt);
      });
    });

  /** Check result for an older job kept reachable below the card. A job its helper says is still running keeps its Check result. */
  const checkOlder = (helper: HelperProfile, requestId: string) =>
    act(helper.id, "Checking…", async () => {
      const receipt = await bridge.reconcile(helper.id, requestId);
      setOlder(helper.id, (list) => (list ?? []).map((job) => (job.requestId === requestId ? { ...job, reconciled: receipt } : job)));
    });
  /** An older job whose result was checked can be cleared from the list (and from the app's record). */
  const dismissOlder = (helper: HelperProfile, requestId: string) => {
    setOlder(helper.id, (list) => (list ?? []).filter((job) => job.requestId !== requestId));
    void bridge.renderDismiss(helper.id, requestId);
  };

  /** Cancel is marked requested only after the app accepted it. */
  async function cancelRender(helper: HelperProfile, requestId: string) {
    try {
      await bridge.testRenderCancel(requestId);
      patch(helper.id, (s) => {
        if (s.render?.requestId === requestId && s.render.cancel === "not_requested") s.render.cancel = "requested";
      });
    } catch (reason) {
      patch(helper.id, (s) => void (s.error = asError(reason)));
    }
  }

  /**
   * Apply the native record (all jobs, or one request). Each entry is applied
   * only if its board revision is newer than what this card already showed,
   * an ended job is never turned back into a running one, and an entry only
   * lands on an empty card or the card showing that very request.
   *
   * On return to this screen (all jobs), each helper's card shows its newest
   * entry: a running job, or else the completion with the highest revision.
   * An older job whose outcome is unknown stays reachable below the card
   * (Check result); an older known completion is superseded and leaves the
   * record. The completion on the card stays on the native record until a
   * newer job supersedes it, so the next visit shows it again rather than an
   * older job. Nothing is applied once the screen has closed.
   */
  function applySnapshot(kept: RenderSnapshot, only?: string) {
    if (disposed) return;
    const fresh = (key: string, revision?: number) => revision == null || revision > (revisions.get(key) ?? -1);
    const applyDone = (done: RenderSnapshot["finished"][number]) => {
      const key = jobKey(done.helper_id, done.request_id);
      if (!fresh(key, done.revision)) return false;
      let applied = false;
      patch(done.helper_id, (state) => {
        if (state.render && state.render.requestId !== done.request_id) return;
        state.render = fromDone(done.result, [...(state.render?.log ?? [])]);
        applied = true;
      });
      if (!applied) return false;
      revisions.set(key, done.revision ?? 0);
      ended.add(key);
      return true;
    };
    const applyActive = (job: RenderSnapshot["active"][number]) => {
      const key = jobKey(job.helper_id, job.request_id);
      if (ended.has(key) || !fresh(key, job.revision)) return;
      const previous = card(job.helper_id).render;
      if (previous && previous.requestId !== job.request_id && !["done", "failed"].includes(previous.phase)) return;
      supersede(job.helper_id, previous, job.request_id);
      patch(job.helper_id, (state) => {
        state.render = fromActive(job, [...(state.render?.requestId === job.request_id ? state.render.log : [])]);
      });
      revisions.set(key, job.revision ?? 0);
    };
    const newestFirst = <T extends { revision?: number }>(list: T[]) => [...list].sort((a, b) => (b.revision ?? 0) - (a.revision ?? 0));
    if (only) {
      for (const done of newestFirst(kept.finished.filter((d) => d.request_id === only))) applyDone(done);
      for (const job of kept.active.filter((j) => j.request_id === only)) applyActive(job);
      return;
    }
    const helperIds = new Set([...kept.finished.map((d) => d.helper_id), ...kept.active.map((j) => j.helper_id)]);
    for (const helperId of helperIds) {
      // A card starting a job whose id hasn't come back yet: what this record holds may be that very job, so nothing of
      // this helper's is applied or superseded now. The start applies its own job once the id is known.
      if (startingWithoutId(helperId)) continue;
      const active = newestFirst(kept.active.filter((j) => j.helper_id === helperId && !ended.has(jobKey(helperId, j.request_id))));
      const finished = newestFirst(kept.finished.filter((d) => d.helper_id === helperId));
      if (active.length > 0) applyActive(active[0]);
      else if (finished.length > 0) applyDone(finished[0]);
      const onCard = card(helperId).render?.requestId;
      for (const done of finished) {
        if (done.request_id === onCard) continue;
        if (done.result.error?.kind === "result_unknown") rememberOlder(helperId, done.request_id, done.result.reconciled ?? null);
        else void bridge.renderDismiss(helperId, done.request_id);
      }
    }
  }

  /** A card entry replaced by another job: a known completion leaves the native record; one whose outcome is unknown stays
   *  reachable below the card (Check result). Anything still running, or the same job, is not superseded. */
  function supersede(helperId: string, previous: RenderState | null | undefined, next: string | null) {
    if (!previous?.requestId || previous.requestId === next || !["done", "failed"].includes(previous.phase)) return;
    if (previous.error?.kind === "result_unknown") rememberOlder(helperId, previous.requestId, null);
    else void bridge.renderDismiss(helperId, previous.requestId);
  }
  /** A job's end, as it arrives. It takes the card when the card is empty, shows this job, or shows an earlier completion (a
   *  live end is newer than any end already shown). While another job is starting or running on the card it never lands there:
   *  an unknown end is listed below the card, a known one leaves the record. */
  function landDone(done: RenderDone) {
    if (disposed) return;
    // The card is starting a job whose id isn't known yet: this end may be that job's. Held until the id arrives.
    if (startingWithoutId(done.helper_id)) {
      held.set(done.helper_id, [...(held.get(done.helper_id) ?? []), done]);
      return;
    }
    const current = card(done.helper_id).render;
    const takes = !current || current.requestId === done.request_id || current.phase === "done" || current.phase === "failed";
    if (!takes) {
      if (done.error?.kind === "result_unknown") rememberOlder(done.helper_id, done.request_id, done.reconciled ?? null);
      else void bridge.renderDismiss(done.helper_id, done.request_id);
      return;
    }
    supersede(done.helper_id, current, done.request_id);
    patch(done.helper_id, (state) => {
      state.render = fromDone(done, [...(state.render?.requestId === done.request_id ? state.render.log : [])]);
    });
    void refreshLive(done.helper_id);
  }

  /** While a line's choice to keep isn't on disk, nothing else is run on the results folders until Keep is tried again there. */
  const keepUnsaved = () => Object.values(keepErrors()).some((failed) => failed.error.title === UNSAVED_KEEP);
  /** One Keep or Check again at a time: they act on the same folders. */
  const resultsBusy = () => keepingKey() != null || rechecking();
  /** One line's own set (two lines can share a folder). */
  const keyOf = (u: Unresolved) => u.earlier ?? u.folder ?? "";
  /** Whether a Keep on `item` dealt with line `u`. Named sets first: a line about one hidden set is dealt with by a Keep of that
   *  set, or by a Keep of the whole folder (no set named), never by a Keep of a sibling set, even one that set the folder's note
   *  aside (that sibling's set is still hidden and still the owner's to keep). A line about no set: the note's line once the note
   *  was set aside; other keepable lines only by a Keep of the whole folder. While the note stays, its kind keeps waiting. */
  const keptBy = (item: Unresolved, report: KeptReport, u: Unresolved) => {
    if (u.folder !== item.folder) return false;
    if (u.pending === "unreadable_journal") {
      if (report.note_stays) return false;
      if (u.earlier == null) return report.note_set_aside != null;
    }
    if (u.earlier != null) return item.earlier == null || u.earlier === item.earlier;
    return item.earlier == null && KEEPABLE.has(u.pending);
  };
  /** Each item's own folder and its own earlier folder go to the bridge, never a path typed or picked elsewhere. No general
   *  recovery follows: it could settle other folders' earlier results before the owner chose. Check again does that. The
   *  outcome is kept for this run of the app, so it lands even if the screen was left meanwhile, and it clears only this
   *  line's own earlier failure. */
  async function keepEarlier(item: Unresolved) {
    if (!item.folder || resultsBusy()) return;
    const key = keyOf(item);
    const folder = item.folder;
    setKeepingKey(key);
    try {
      const report = await bridge.keepEarlier(folder, item.earlier);
      setKeptReport({ ...report, folder });
      // Each completed choice is reconciled with this report: this line's own failure clears; a Keep of the whole folder (no
      // set named) kept every set there or failed, so every earlier failure at that folder clears too. A sibling set's failure
      // stays, with its line, after a Keep of another set.
      setKeepErrors((all) => Object.fromEntries(Object.entries(all).filter(([other, failed]) => other !== key && !(item.earlier == null && failed.folder === folder))));
      setRecoveryNow((now) => now && { ...now, unresolved: now.unresolved.filter((u) => !keptBy(item, report, u)) });
    } catch (reason) {
      setKeepErrors((all) => ({ ...all, [key]: { folder, item, error: asError(reason) } }));
    } finally {
      setKeepingKey(null);
    }
  }
  /** Kept sets recovery moved into view: a Keep report that still named their hidden folder names where they are now. */
  function noteShown(found: Recovery | null) {
    const moved = found?.shown ?? [];
    if (moved.length === 0) return;
    setKeptReport((kept) => {
      const now = kept ? moved.filter((s) => kept.still_hidden.includes(s.earlier)) : [];
      if (!kept || now.length === 0) return kept;
      return { ...kept, still_hidden: kept.still_hidden.filter((h) => !now.some((s) => s.earlier === h)), now_at: [...kept.now_at, ...now.map((s) => s.now_at)] };
    });
    setShownSets((list) => [...list, ...moved.filter((s) => !list.some((known) => known.now_at === s.now_at))]);
  }

  async function recheckResults() {
    if (keepUnsaved() || resultsBusy()) return;
    setRechecking(true);
    try {
      const found = await bridge.resultsRecover();
      setRecoveryNow(found);
      noteShown(found);
    } catch (reason) {
      setLoadError(asError(reason));
    } finally {
      setRechecking(false);
    }
  }

  let retryInitialSnapshot = false;
  const unlisten: (() => void)[] = [];
  /** Keep a registration's release as soon as it arrives; one that arrives after the screen closed is released at once. */
  const hold = (stop: () => void) => {
    if (disposed) stop();
    else unlisten.push(stop);
  };
  onMount(async () => {
    // Every update names its helper and its request. It is applied only to the
    // card that is showing that very request, so an older job's late progress
    // or completion can never land on a newer job's card.
    const showing = (helperId: string, requestId: string) => cards[helperId]?.render?.requestId === requestId;
    // Each registration is held (or released, if the screen has closed) on its own as it
    // arrives, so leaving while they are pending leaves no listener behind.
    const progress = bridge.onRenderProgress(({ job, log }) => {
      if (disposed || !showing(job.helper_id, job.request_id)) return;
      const key = jobKey(job.helper_id, job.request_id);
      const revision = (job as { revision?: number }).revision;
      if (ended.has(key) || (revision != null && revision < (revisions.get(key) ?? -1))) return;
      if (revision != null) revisions.set(key, revision);
      patch(job.helper_id, (state) => {
        const lines = [...(state.render?.log ?? [])];
        if (log) {
          lines.push(log);
          if (lines.length > 40) lines.shift();
        }
        state.render = fromActive(job, lines);
      });
    });
    // Blender set-up: progress and the end land only on the card that started that request.
    bridge
      .onBlenderProgress((p) => {
        if (disposed) return;
        patch(p.helper_id, (state) => {
          const b = state.blender;
          if (!b || (b.requestId && b.requestId !== p.request_id)) return;
          b.requestId = p.request_id;
          if (p.step != null) b.step = p.step;
          if (p.total != null) b.total = p.total;
          if (p.message) b.message = p.message;
        });
      })
      .then(hold, () => setLiveLost(true));
    bridge
      .onBlenderDone((done) => {
        if (disposed) return;
        const b = card(done.helper_id).blender;
        if (!b || (b.requestId && b.requestId !== done.request_id)) return;
        const thenRender = b.thenRender;
        const helper = done.helper;
        patch(done.helper_id, (state) => {
          state.blender = null;
          if (done.error) state.error = done.error;
          else
            state.note =
              done.found === "installed"
                ? `Blender ${done.version} is installed on ${helper?.name} for its user. Reelwright will use it.`
                : `Found Blender ${done.version} on ${helper?.name}. Reelwright will use it.`;
        });
        if (helper) replaceHelper(helper);
        if (!done.error && helper?.blender_python && thenRender && thenRender === helper.enrollment) void startRender(helper, thenRender);
      })
      .then(hold, () => setLiveLost(true));
    // A job's end is never undone by a snapshot read before it: its key is
    // marked ended at once. Until the first snapshot has been applied, ends
    // wait, then each is merged: one the snapshot already had was settled by
    // revision there; any other ended after the snapshot was taken, so it is
    // the newest thing that happened to its job (`landDone`).
    let hydrating = true;
    const early: RenderDone[] = [];
    const finished = bridge.onRenderDone((done: RenderDone) => {
      if (disposed) return;
      ended.add(jobKey(done.helper_id, done.request_id));
      if (hydrating) early.push(done);
      else landDone(done);
    });
    // A registration the app refused is not swallowed: the screen says live progress isn't arriving and reads the native
    // record instead while a test render is under way, so an active card still finishes.
    await Promise.all([progress.then(hold, () => setLiveLost(true)), finished.then(hold, () => setLiveLost(true))]);
    if (disposed) return;
    // This screen may have been away while a job ran. The native side kept
    // the record: restore what is running (with its id, so Cancel and Check
    // result still work) and what finished meanwhile.
    const inSnapshot = new Set<string>();
    try {
      const now = await bridge.renderState();
      if (disposed) return;
      applySnapshot(now);
      for (const done of now.finished) inSnapshot.add(jobKey(done.helper_id, done.request_id));
    } catch {
      retryInitialSnapshot = true;
    }
    hydrating = false;
    for (const done of early.splice(0)) if (!inSnapshot.has(jobKey(done.helper_id, done.request_id))) landDone(done);
    // The results panel is this run's: read the start's list only the first time.
    if (recoveryNow() === undefined) {
      try {
        const found = await bridge.resultsRecovery();
        if (recoveryNow() === undefined) {
          setRecoveryNow(found);
          noteShown(found);
        }
      } catch {
        // Shown again on the next start.
      }
    }
    await loadHelpers();
    if (disposed) return;
    refreshAll();
  });
  const timer = setInterval(() => {
    if (!document.hidden && !adding()) refreshAll();
  }, 20000);
  /** Retry discovery after a failed first snapshot. Once it succeeds, poll active jobs if live events are unavailable. */
  const anyUnderway = () => Object.values(cards).some((state) => ["starting", "running", "fetching"].includes(state?.render?.phase ?? ""));
  let polling = false;
  const poll = setInterval(async () => {
    if (disposed || polling || (!retryInitialSnapshot && !(liveLost() && anyUnderway()))) return;
    polling = true;
    try {
      const now = await bridge.renderState();
      if (disposed) return;
      applySnapshot(now);
      retryInitialSnapshot = false;
    } catch {
      // Read again on the next tick.
    } finally {
      polling = false;
    }
  }, 2000);
  onCleanup(() => {
    disposed = true;
    clearInterval(timer);
    clearInterval(poll);
    unlisten.splice(0).forEach((stop) => stop());
  });

  const secondsLeft = (render: RenderState) => {
    if (!render.frameSeconds.length) return null;
    const average = render.frameSeconds.reduce((a, b) => a + b, 0) / render.frameSeconds.length;
    return Math.max(1, Math.round(average * (render.total - render.frame)));
  };

  return (
    <div class="page" data-page="machines">
      <header class="page-head">
        <div>
          <h1>Machines</h1>
          <p class="page-sub">
            This computer does the work by default. Add render helpers to send GPU jobs to other PCs on your network.
          </p>
        </div>
      </header>

      <section class="card this-computer" aria-labelledby="this-computer-title">
        <div class="card-head">
          <span class="card-mark">
            <Icon name="computer" />
          </span>
          <div>
            <h2 id="this-computer-title">This computer</h2>
            <p class="muted">{machine()?.hostname || "Checking…"}</p>
          </div>
        </div>
        <Show when={machine()} fallback={<p class="muted">Looking at this computer's graphics hardware…</p>}>
          {(local) => (
            <div class="facts">
              <div class="fact">
                <span class="fact-label">Graphics</span>
                <Show
                  when={local().gpus.length > 0}
                  fallback={
                    <p class="fact-value" data-local-gpu="none">
                      No graphics card found. Reelwright will render on the processor, which works but is slower.
                    </p>
                  }
                >
                  <ul class="plain-list">
                    <For each={local().gpus}>
                      {(gpu) => (
                        <li class="local-gpu" data-vendor={gpu.vendor}>
                          <div class="gpu-head">
                            <span class="vendor-chip">{vendorLabel(gpu.vendor)}</span>
                            <strong>{gpu.name}</strong>
                            <span class="muted">
                              {gpu.vram_total_mb != null
                                ? gpu.vram_used_mb != null
                                  ? `${gigabytes(gpu.vram_used_mb)} of ${gigabytes(gpu.vram_total_mb)} in use`
                                  : `${gigabytes(gpu.vram_total_mb)} of graphics memory`
                                : "Shares the computer's memory"}
                            </span>
                          </div>
                          <Show when={gpu.vram_total_mb != null && gpu.vram_used_mb != null}>
                            <Meter
                              value={gpu.vram_used_mb ?? 0}
                              max={gpu.vram_total_mb ?? 1}
                              label={`${gigabytes(gpu.vram_used_mb ?? 0)} of ${gigabytes(gpu.vram_total_mb ?? 0)} graphics memory in use`}
                            />
                          </Show>
                        </li>
                      )}
                    </For>
                  </ul>
                </Show>
              </div>
              <div class="fact">
                <span class="fact-label">Free disk</span>
                <Show
                  when={local().disk_free_bytes != null && local().disk_total_bytes != null}
                  fallback={<p class="fact-value">Couldn't read the disk Reelwright saves to.</p>}
                >
                  <p class="fact-value">
                    <strong>{diskGigabytes(local().disk_free_bytes ?? 0)} free</strong> of{" "}
                    {diskGigabytes(local().disk_total_bytes ?? 0)} on {local().disk_label}
                  </p>
                  <Meter
                    value={(local().disk_total_bytes ?? 0) - (local().disk_free_bytes ?? 0)}
                    max={local().disk_total_bytes ?? 1}
                    label="Disk space in use"
                    tone={(local().disk_free_bytes ?? 0) < 20 * 1024 ** 3 ? "warning" : "accent"}
                  />
                </Show>
              </div>
            </div>
          )}
        </Show>
        <div class="row">
          <button class="button secondary small" type="button" data-action="hardware" title="See what this computer has for making films: its processor, memory and graphics card" onClick={openHardware}>
            Hardware check
          </button>
        </div>
      </section>

      <Show when={(recoveryNow()?.unresolved.length ?? 0) > 0 || keptReport() || Object.keys(keepErrors()).length > 0 || shownSets().length > 0}>
        <section class="card recovery" aria-label="Results folders waiting">
          <h3>{(recoveryNow()?.unresolved.length ?? 0) > 0 ? "Some render results are waiting" : "Render results"}</h3>
          <p class="muted">Reelwright stopped part way through saving these results. Nothing was deleted or guessed at.</p>
          {/* Each line's own failed Keep, until that line's Keep succeeds: another line's Keep, or leaving Machines, never clears it. */}
          <For each={Object.entries(keepErrors())}>
            {([key, failed]) => (
              <div data-keep-error={failed.error.title === UNSAVED_KEEP ? "unsaved" : "refused"} data-keep-key={key}>
                <p class="fine mono ell" title={key}>
                  {failed.folder.split("\\").pop()}
                </p>
                <ErrorCard
                  error={failed.error}
                  onDismiss={failed.error.title === UNSAVED_KEEP ? undefined : () => keepErrorsWithout(key)}
                >
                  {/* A choice that isn't saved can always be tried again, even when its line has left the list. */}
                  <Show when={failed.error.title === UNSAVED_KEEP && !(recoveryNow()?.unresolved ?? []).some((u) => keyOf(u) === key)}>
                    <button class="button secondary small" type="button" data-action="keep-again" disabled={resultsBusy()} onClick={() => void keepEarlier(failed.item)}>
                      {keepingKey() === key ? "Keeping…" : "Keep earlier results again"}
                    </button>
                  </Show>
                </ErrorCard>
              </div>
            )}
          </For>
          <ul class="plain-list">
            <For each={byKind(recoveryNow()?.unresolved ?? [])}>
              {([kind, items]) => (
                <li class="recovery-line" data-pending={kind}>
                  <span>
                    {items!.length === 1 ? "One results folder" : `${items!.length} results folders`}: {PENDING_WORDS[kind] ?? "waiting."}
                  </span>
                  <Show when={kind !== "recovery_unavailable" && (items![0].folder ?? items![0].earlier)}>
                    {(folder) => (
                      <button class="button subtle small" type="button" onClick={() => void bridge.openResults(folder()).catch((r) => setLoadError(asError(r)))}>
                        Open folder
                      </button>
                    )}
                  </Show>
                  {/* The owner's way out where recovery can't settle on its own: each folder's earlier set is kept, nothing deleted. */}
                  <Show when={items!.some((u) => u.folder && (KEEPABLE.has(kind) || u.earlier))}>
                    <ul class="plain-list keep-list">
                      <For each={items!.filter((u) => u.folder && (KEEPABLE.has(kind) || u.earlier))}>
                        {(u) => (
                          <li class="keep-line" data-folder={u.folder!} data-earlier={u.earlier ?? ""}>
                            <span class="mono ell" title={u.earlier ?? u.folder!}>
                              {u.folder!.split("\\").pop()}
                            </span>
                            <button class="button secondary small" type="button" data-action="keep-earlier" disabled={resultsBusy()} onClick={() => void keepEarlier(u)}>
                              {keepingKey() === keyOf(u)
                                ? "Keeping…"
                                : keepErrors()[keyOf(u)]?.error.title === UNSAVED_KEEP
                                  ? "Keep earlier results again"
                                  : "Keep earlier results"}
                            </button>
                          </li>
                        )}
                      </For>
                    </ul>
                  </Show>
                </li>
              )}
            </For>
          </ul>
          <Show when={keptReport()}>
            {(kept) => (
              <div class="kept-report" data-kept>
                <For each={kept().now_at}>
                  {(where) => (
                    <p data-kept-now>
                      Your earlier results are in <span class="mono">{where}</span>{" "}
                      <button class="button subtle small" type="button" onClick={() => void bridge.openResults(where).catch((r) => setLoadError(asError(r)))}>
                        Open folder
                      </button>
                    </p>
                  )}
                </For>
                <Show when={kept().still_hidden.length > 0}>
                  <p data-kept-hidden>
                    {kept().still_hidden.length === 1 ? "One earlier set" : `${kept().still_hidden.length} earlier sets`} couldn't be moved yet because a file in {kept().still_hidden.length === 1 ? "it is" : "them is"} open. {kept().still_hidden.length === 1 ? "It is" : "They are"} kept and safe, and Reelwright moves {kept().still_hidden.length === 1 ? "it" : "them"} into view the next time it checks:{" "}
                    <span class="mono">{kept().still_hidden.join("; ")}</span>
                  </p>
                </Show>
                <Show when={kept().note_set_aside}>
                  <p data-kept-note>
                    The unfinished-copy note was set aside at <span class="mono">{kept().note_set_aside}</span>. It was kept, not read.
                  </p>
                </Show>
                <Show when={kept().note_stays}>
                  <p data-kept-note-stays>
                    The unfinished-copy note stays in place for now: it couldn't be set aside, or Reelwright needs it to find these earlier results
                    again. Nothing is saved into that folder until it is set aside. Choose Check again, then Keep earlier results again once the
                    earlier results are in view.
                  </p>
                </Show>
                <Show when={(kept().unlisted ?? []).length > 0}>
                  <p data-kept-unlisted>
                    Reelwright couldn't record where {kept().unlisted.length === 1 ? "this earlier set is" : "these earlier sets are"}, so it
                    won't list {kept().unlisted.length === 1 ? "it" : "them"} again by itself. {kept().unlisted.length === 1 ? "It is" : "They are"} kept
                    and nothing deletes {kept().unlisted.length === 1 ? "it" : "them"}; open the folder and copy{" "}
                    {kept().unlisted.length === 1 ? "it" : "them"} somewhere safe: <span class="mono">{kept().unlisted.join("; ")}</span>
                  </p>
                </Show>
                <Show when={kept().now_at.length === 0 && kept().still_hidden.length === 0}>
                  <p>
                    There were no hidden earlier results left there. Any you chose to keep before are in folders named{" "}
                    <span class="mono">{kept().folder.split("\\").pop()}-earlier-…</span> beside it.
                  </p>
                </Show>
                <p class="muted">Nothing was deleted.</p>
                <button class="button subtle small" type="button" data-action="hide-kept" onClick={() => setKeptReport(null)}>
                  Hide this note
                </button>
              </div>
            )}
          </Show>
          {/* Kept sets a later check moved into view, by where they are now (a Keep report above already names its own). */}
          <Show when={shownSets().some((s) => !keptReport()?.now_at.includes(s.now_at))}>
            <div class="kept-report" data-shown-list>
              <For each={shownSets().filter((s) => !keptReport()?.now_at.includes(s.now_at))}>
                {(s) => (
                  <p data-shown>
                    Earlier results you chose to keep are now in <span class="mono">{s.now_at}</span>{" "}
                    <button class="button subtle small" type="button" onClick={() => void bridge.openResults(s.now_at).catch((r) => setLoadError(asError(r)))}>
                      Open folder
                    </button>
                  </p>
                )}
              </For>
              <button class="button subtle small" type="button" data-action="hide-shown" onClick={() => setShownSets([])}>
                Hide this note
              </button>
            </div>
          </Show>
          <Show when={keepUnsaved()}>
            <p class="fine" data-recheck-waits>
              Check again waits until your choice to keep is saved: choose Keep earlier results again first.
            </p>
          </Show>
          <button
            class="button secondary small"
            type="button"
            data-action="recheck-results"
            disabled={resultsBusy() || keepUnsaved()}
            onClick={() => void recheckResults()}
          >
            {rechecking() ? "Checking…" : "Check again"}
          </button>
        </section>
      </Show>

      <section class="helpers" aria-labelledby="helpers-title">
        <div class="section-head">
          <div>
            <h2 id="helpers-title">Render helpers</h2>
            <p class="muted">
              Other Windows PCs with an NVIDIA RTX card. Reelwright signs in over SSH, checks the card is free and runs
              the job there.
            </p>
          </div>
          <button class="button primary" type="button" data-action="add-helper" title="Add another computer on your network to make films faster" onClick={() => setAdding(true)}>
            <Icon name="plus" />
            Add a helper
          </button>
        </div>

        <Show when={loadError()}>{(error) => <ErrorCard error={error()} />}</Show>
        <Show when={liveLost()}>
          <p class="fine" role="status" data-live-lost>
            Live progress isn't reaching this screen, so Reelwright reads where each test render stands every two seconds instead.
            Progress may show in steps.
          </p>
        </Show>
        <Show when={removed()}>
          {(note) => (
            <p class="note" role="status" data-removed>
              <Icon name="check" />
              {note()}
            </p>
          )}
        </Show>

        <Show when={helpers.length === 0 && !loadError()}>
          <div class="card empty-helpers">
            <span class="empty-mark">
              <Icon name="machines" />
            </span>
            <h3>No helpers yet</h3>
            <p>
              A helper is another Windows PC on your network with an NVIDIA RTX card. Turn on <strong>OpenSSH Server</strong>{" "}
              on it (Windows Settings, Optional features), make sure you can sign in to it with an SSH key, then add it
              here. Reelwright installs one small program on it and removes it again when you remove the helper.
            </p>
            <button class="button secondary" type="button" title="Add another computer on your network to make films faster" onClick={() => setAdding(true)}>
              Add your first helper
            </button>
          </div>
        </Show>

        <ul class="helper-list">
          <For each={helpers}>
            {(helper) => {
              const state = () => card(helper.id);
              const status = () => health(helper, live[helper.id]);
              const gpus = () => (live[helper.id]?.gpus.length ? live[helper.id]!.gpus : helper.gpus);
              const working = () =>
                state().busy != null || state().blender != null || ["starting", "running", "fetching"].includes(state().render?.phase ?? "");
              return (
                <li class="card helper" data-helper={helper.id} data-health={status().state}>
                  <div class="helper-top">
                    <div class="helper-title">
                      <span class="status-dot" data-state={status().state} />
                      <div>
                        <h3>{helper.name}</h3>
                        <p class="muted mono">
                          {helper.user}@{helper.lan_address}
                          {helper.port !== 22 ? `:${helper.port}` : ""}
                        </p>
                      </div>
                    </div>
                    <span class="status-pill" data-state={status().state} role="status">
                      {state().busy ?? status().label}
                    </span>
                  </div>

                  <ul class="chips">
                    <li class="chip" data-tone="ok" title={`Confirmed fingerprint: ${helper.host_key.fingerprint}`}>
                      <Icon name="shield" />
                      Identity confirmed
                    </li>
                    <li class="chip" data-tone={helper.signed_in_at ? "ok" : "idle"}>
                      {helper.signed_in_at ? `Signs in as ${helper.user}` : "Not signed in yet"}
                    </li>
                    <Show when={helper.os}>{(os) => <li class="chip">{os().label}</li>}</Show>
                    {/* Not confirmed comes first, even beside an earlier record: the worker there may not be the one recorded. */}
                    <li
                      class="chip"
                      data-tone={helper.worker && !helper.worker_unconfirmed ? "ok" : "warning"}
                      data-worker={helper.worker_unconfirmed ? "unconfirmed" : helper.worker ? "installed" : "none"}
                    >
                      {helper.worker_unconfirmed ? "Worker not confirmed" : helper.worker ? `Worker ${helper.worker.version}` : "No worker"}
                    </li>
                    <li class="chip" data-tone={helper.blender_python ? "ok" : "idle"} data-blender={helper.blender_python ? "set" : "none"} title={helper.blender_python ?? undefined}>
                      {helper.blender_python ? "Blender set up" : "No Blender yet"}
                    </li>
                  </ul>
                  <Show when={helper.worker_unconfirmed}>
                    <p class="fine" data-unconfirmed>
                      {helper.worker
                        ? `A repair of the worker on ${helper.name} wasn't confirmed, so the worker there may not be the one Reelwright last checked. Nothing new is sent to it until Repair worker installs and checks it again; removing ${helper.name} takes it off.`
                        : `An install on ${helper.name} wasn't confirmed, so a worker may be there that Reelwright hasn't checked. Repair worker installs and checks it again; removing ${helper.name} takes it off.`}
                    </p>
                  </Show>

                  <Show
                    when={gpus().length > 0}
                    fallback={<p class="muted">Its graphics card hasn't been detected yet. Choose Test.</p>}
                  >
                    <div class="gpu-list">
                      <For each={gpus()}>{(gpu) => <GpuLine gpu={gpu} />}</For>
                    </div>
                  </Show>

                  <Show when={live[helper.id]?.error && !state().error && !needsRepair(live[helper.id]!.error!)}>
                    <ErrorCard error={live[helper.id]!.error!} />
                  </Show>
                  {/* After an update (here or on another computer that shares this helper) the live check refuses a worker this
                      version can't use (rw-bridge worker::current). Whether it is older or newer is not known, so the card says
                      incompatible and shows both versions before Repair replaces it. Never a silent failure. */}
                  <Show when={!state().needsRepair && live[helper.id]?.error && needsRepair(live[helper.id]!.error!) ? live[helper.id]!.error! : null}>
                    {(error) => (
                      <div class="repair-card" role="status" data-worker-outdated data-incompatible={incompatible(error()) ? "" : undefined}>
                        <Icon name="alert" class="repair-icon" />
                        <div class="repair-body">
                          <strong>{incompatible(error()) ? "Needs repair: incompatible worker" : "Needs repair"}</strong>
                          <p>{error().detail}</p>
                          <Show when={incompatible(error())}>
                            <div class="repair-versions" data-versions>
                              <span>This PC installs</span>
                              <span>
                                <b data-version="local">{ownWorker()?.version ?? "unknown"}</b>
                                {ownWorker() ? ` · protocol ${ownWorker()!.protocol}` : ""}
                              </span>
                              <span>On {helper.name}</span>
                              <span>
                                <Show when={helper.worker} fallback={<span data-version="helper">not recorded on this PC</span>}>
                                  <b data-version="helper">{helper.worker!.version}</b> when this PC last installed it; what runs there now did not pass the check
                                </Show>
                              </span>
                            </div>
                            <p class="fine">
                              Repair worker replaces the worker on {helper.name} with this PC's. If another computer with a different version of Reelwright also uses {helper.name}, bring both to the same version first, or the other one will need a repair next.
                            </p>
                          </Show>
                          <Show when={state().repairBusy}>
                            {(busy) => (
                              <p class="repair-busy" role="status" data-repair-busy>
                                <Icon name="alert" />
                                <span>
                                  <b>Busy.</b> {busy().detail} Try again when it is free.
                                </span>
                              </p>
                            )}
                          </Show>
                          <p class="repair-fix">
                            <span>What to do</span>
                            {error().fix}
                          </p>
                          <div class="actions">
                            <button class="button primary small" type="button" data-action="repair-outdated-worker" disabled={working()} onClick={() => void installWorker(helper)}>
                              {state().repairBusy ? "Try again" : "Repair worker"}
                            </button>
                          </div>
                        </div>
                      </div>
                    )}
                  </Show>
                  <Show when={state().needsRepair}>
                    {(error) => (
                      <div class="repair-card" role="status" data-needs-repair>
                        <Icon name="alert" class="repair-icon" />
                        <div class="repair-body">
                          <strong>Needs repair</strong>
                          <p>{error().detail}</p>
                          <Show when={state().repairBusy}>
                            {(busy) => (
                              <p class="repair-busy" role="status" data-repair-busy>
                                <Icon name="alert" />
                                <span>
                                  <b>Busy.</b> {busy().detail} Try again when it is free.
                                </span>
                              </p>
                            )}
                          </Show>
                          <p class="repair-fix">
                            <span>What to do</span>
                            {error().fix}
                          </p>
                          <div class="actions">
                            <button class="button primary small" type="button" data-action="repair-worker" disabled={working()} onClick={() => void installWorker(helper)}>
                              {state().repairBusy ? "Try again" : "Repair worker"}
                            </button>
                            <button class="button secondary small" type="button" data-action="remove-after-repair" disabled={working()} onClick={() => void remove(helper, false)}>
                              Remove again
                            </button>
                          </div>
                        </div>
                      </div>
                    )}
                  </Show>
                  {/* A Repair or Install from the card's own buttons found the helper busy: say so plainly, and offer it again. */}
                  <Show when={!state().needsRepair && !(live[helper.id]?.error && needsRepair(live[helper.id]!.error!)) ? state().repairBusy : null}>
                    {(busy) => (
                      <div class="repair-card" role="status" data-repair-busy-card>
                        <Icon name="alert" class="repair-icon" />
                        <div class="repair-body">
                          <strong>Busy</strong>
                          <p>{busy().detail}</p>
                          <div class="actions">
                            <button class="button primary small" type="button" data-action="repair-again" disabled={working()} onClick={() => void installWorker(helper)}>
                              Try again
                            </button>
                            <button class="button subtle small" type="button" onClick={() => patch(helper.id, (s) => void (s.repairBusy = null))}>
                              Not now
                            </button>
                          </div>
                        </div>
                      </div>
                    )}
                  </Show>
                  <Show when={state().needsReinstall}>
                    {(error) => (
                      <div class="repair-card" role="status" data-needs-reinstall>
                        <Icon name="alert" class="repair-icon" />
                        <div class="repair-body">
                          <strong>{error().title}</strong>
                          <p>{error().detail}</p>
                          <p class="repair-fix">
                            <span>What to do</span>
                            {error().fix}
                          </p>
                          <div class="actions">
                            <button class="button primary small" type="button" data-action="remove-worker" disabled={working()} onClick={() => void removeWorker(helper)}>
                              Remove worker
                            </button>
                          </div>
                        </div>
                      </div>
                    )}
                  </Show>
                  <Show when={state().error}>
                    {(error) => (
                      <ErrorCard error={error()} onDismiss={() => patch(helper.id, (s) => void (s.error = null))}>
                        <Show when={state().removeLocalOnly}>
                          <button class="button secondary small" type="button" onClick={() => void remove(helper, true)}>
                            Remove from this computer only
                          </button>
                        </Show>
                      </ErrorCard>
                    )}
                  </Show>
                  <Show when={state().note}>
                    <p class="note" role="status">
                      <Icon name="check" />
                      {state().note}
                    </p>
                  </Show>

                  <Show when={state().blenderEnrollment && !state().blenderManual}>
                    <div class="inline-form" data-blender-panel>
                      <p>
                        <strong>Blender isn't set up on {helper.name} yet.</strong> The test render and render jobs run Blender there.
                      </p>
                      <p class="fine">
                        Reelwright uses a Blender 4 or newer that's already on {helper.name}. If there isn't one, it installs Blender{" "}
                        {BLENDER_VERSION} for {helper.user} in their own Programs folder, with no administrator rights needed: Blender's
                        official installer (344 MB, from Blender's mirrors), checked against Blender's published checksum and Blender
                        Foundation's signature before it runs.
                      </p>
                      <div class="row">
                        <button class="button primary small" type="button" data-action="blender-install" onClick={() => void setUpBlender(helper, true)}>
                          Find or install Blender, then test
                        </button>
                        <button class="button subtle small" type="button" onClick={() => patch(helper.id, (s) => void (s.blenderManual = true))}>
                          Point at a Blender that's there
                        </button>
                        <button class="button subtle small" type="button" onClick={() => patch(helper.id, (s) => void (s.blenderEnrollment = null))}>
                          Cancel
                        </button>
                      </div>
                    </div>
                  </Show>
                  <Show when={state().blender}>
                    {(b) => (
                      <div class="render" data-phase="running" data-blender-progress>
                        <div class="render-head">
                          <strong>{b().cancelling ? "Stopping…" : `Setting up Blender on ${helper.name}`}</strong>
                          <span class="muted">
                            {b().step > 0 ? `Step ${Math.min(b().step, b().total)} of ${b().total}: ` : ""}
                            {b().message}
                          </span>
                        </div>
                        <Meter value={Math.max(0, b().step - 0.5)} max={b().total} label={`Setting up Blender: step ${b().step} of ${b().total}`} />
                        <div class="row">
                          <button class="button subtle small" type="button" disabled={!b().requestId || b().cancelling} onClick={() => void cancelBlender(helper)}>
                            Cancel
                          </button>
                        </div>
                      </div>
                    )}
                  </Show>
                  <Show when={state().blenderEnrollment && state().blenderManual}>
                    <form
                      class="inline-form"
                      onSubmit={(event) => {
                        event.preventDefault();
                        void saveBlenderAndRender(helper);
                      }}
                    >
                      <label>
                        Where is Blender on {helper.name}?
                        <input
                          name="blender-python"
                          spellcheck={false}
                          autocomplete="off"
                          placeholder="C:\Program Files\Blender Foundation\Blender 4.5\blender.exe"
                          value={state().blenderDraft}
                          onInput={(event) => patch(helper.id, (s) => void (s.blenderDraft = event.currentTarget.value))}
                        />
                      </label>
                      <p class="fine">
                        The full path of blender.exe (Blender 4 or newer). A Python that has Blender's bpy module works too; the
                        python.exe inside Blender's own folder doesn't, because it has no bpy.
                      </p>
                      <div class="row">
                        <button class="button primary small" type="submit" disabled={!state().blenderDraft.trim()}>
                          Save and start the test render
                        </button>
                        <button class="button subtle small" type="button" onClick={() => patch(helper.id, (s) => void (s.blenderManual = false))}>
                          Back
                        </button>
                      </div>
                    </form>
                  </Show>

                  <Show when={state().render}>
                    {(render) => (
                      <div class="render" data-phase={render().phase}>
                        <div class="render-head">
                          <strong>
                            {render().phase === "done"
                              ? `Test render finished: ${render().verified} frames${render().elapsed != null ? ` in ${render().elapsed!.toFixed(1)} s` : ""}`
                              : render().phase === "failed"
                                ? "Test render"
                                : render().phase === "fetching"
                                  ? "Bringing the frames back…"
                                  : render().frame > 0
                                    ? `Rendering frame ${Math.min(render().frame + 1, render().total)} of ${render().total}`
                                    : "Starting the test render…"}
                          </strong>
                          <span class="muted">
                            {render().phase === "running" && secondsLeft(render()) != null
                              ? `about ${secondsLeft(render())} s left`
                              : render().device}
                          </span>
                          <Show when={["starting", "running"].includes(render().phase) && render().requestId}>
                            <button
                              class="button subtle small"
                              type="button"
                              disabled={render().cancel !== "not_requested"}
                              onClick={() => void cancelRender(helper, render().requestId!)}
                            >
                              {render().cancel === "not_requested" ? "Cancel" : "Cancel requested…"}
                            </button>
                          </Show>
                        </div>
                        <Show when={render().phase !== "failed"}>
                          <Meter
                            value={render().frame}
                            max={render().total}
                            label={`${render().frame} of ${render().total} frames rendered`}
                            tone={render().phase === "done" ? "ok" : "accent"}
                          />
                          <ol class="frame-ticks" aria-hidden="true">
                            <For each={Array.from({ length: Math.min(render().total, TEST_FRAMES) }, (_, index) => index + 1)}>
                              {(number) => (
                                <li data-done={number <= render().frame}>
                                  {number}
                                  <Show when={render().frameSeconds[number - 1] != null}>
                                    <small>{render().frameSeconds[number - 1].toFixed(1)}s</small>
                                  </Show>
                                </li>
                              )}
                            </For>
                          </ol>
                        </Show>
                        <Show when={render().frames.length > 0}>
                          <ul class="frames">
                            <For each={render().frames}>
                              {(frame) => (
                                <li>
                                  <img src={frame.data_url} alt={`Rendered ${frame.name}`} width="128" height="72" />
                                </li>
                              )}
                            </For>
                          </ul>
                        </Show>
                        <Show when={render().folder}>
                          <p class="fine">
                            Saved to <span class="mono">{render().folder}</span>.{" "}
                            {render().cleaned
                              ? `The job's files were removed from ${helper.name}.`
                              : `The job's files are still on ${helper.name}.`}
                            {render().previewsSkipped > 0
                              ? ` ${render().previewsSkipped} of the saved frames couldn't be previewed here.`
                              : ""}
                          </p>
                        </Show>
                        <Show when={render().error}>
                          {(error) => (
                            <ErrorCard error={error()}>
                              <Show when={error().kind === "result_unknown" && render().requestId}>
                                <button
                                  class="button secondary small"
                                  type="button"
                                  onClick={() => void checkResult(helper, render().requestId!)}
                                >
                                  Check result
                                </button>
                              </Show>
                              <Show when={render().reconciled}>
                                <p class="fine">{render().reconciled}</p>
                              </Show>
                            </ErrorCard>
                          )}
                        </Show>
                        <Show when={render().log.length > 0}>
                          <details class="log">
                            <summary>What Blender printed</summary>
                            <pre>{render().log.slice(-12).join("\n")}</pre>
                          </details>
                        </Show>
                      </div>
                    )}
                  </Show>

                  <Show when={(older[helper.id] ?? []).length > 0}>
                    <div class="older-jobs" data-older-jobs>
                      <p class="muted">
                        {(() => {
                          const open = (older[helper.id] ?? []).filter((job) => !job.reconciled || job.reconciled.state === "running").length;
                          return open === 0
                            ? "Older test renders, checked:"
                            : `${open === 1 ? "1 older job needs" : `${open} older jobs need`} checking: Reelwright doesn't know how ${open === 1 ? "it" : "they"} ended on ${helper.name}.`;
                        })()}
                      </p>
                      <ul class="plain-list">
                        <For each={older[helper.id]}>
                          {(job) => (
                            <li class="older-job" data-request={job.requestId}>
                              <span class="mono ell" title={job.requestId}>
                                {job.requestId}
                              </span>
                              <Show when={job.reconciled}>{(receipt) => <span class="fine">{receiptWords(helper.name, receipt())}</span>}</Show>
                              {/* A job its helper says is still running can be checked again; only an ended one can be cleared. */}
                              <Show
                                when={job.reconciled && job.reconciled.state !== "running"}
                                fallback={
                                  <button class="button secondary small" type="button" data-action="check-older" disabled={working()} onClick={() => void checkOlder(helper, job.requestId)}>
                                    {job.reconciled ? "Check again" : "Check result"}
                                  </button>
                                }
                              >
                                <button class="button subtle small" type="button" data-action="dismiss-older" onClick={() => dismissOlder(helper, job.requestId)}>
                                  Clear
                                </button>
                              </Show>
                            </li>
                          )}
                        </For>
                      </ul>
                    </div>
                  </Show>

                  <Show when={helper.removing_since}>
                    <div class="confirm-row" role="status" data-removing>
                      <p>
                        Removing {helper.name} didn't finish. Nothing new is sent to it. Remove it again to finish.
                      </p>
                      <button class="button danger small" type="button" data-action="remove-again" disabled={working()} onClick={() => void remove(helper, false)}>
                        Remove again
                      </button>
                    </div>
                  </Show>
                  <Show when={!helper.removing_since}>
                  <Show
                    when={!state().confirmRemove}
                    fallback={
                      <div class="confirm-row" role="alertdialog" aria-label={`Remove ${helper.name}`}>
                        <p>
                          Remove {helper.name}? Reelwright takes its worker off {helper.name}, closes here every job
                          this computer sent it, and forgets its confirmed identity. Files someone else left where the
                          worker belongs on {helper.name} are kept there, not deleted. This computer's SSH key stays
                          authorized on {helper.name} until you remove it there.
                        </p>
                        <button
                          class="button danger small"
                          type="button"
                          data-action="confirm-remove"
                          onClick={() => {
                            patch(helper.id, (s) => void (s.confirmRemove = false));
                            void remove(helper, false);
                          }}
                        >
                          Remove helper
                        </button>
                        <button class="button subtle small" type="button" onClick={() => patch(helper.id, (s) => void (s.confirmRemove = false))}>
                          Keep it
                        </button>
                      </div>
                    }
                  >
                    <div class="actions">
                      <button class="button secondary small" type="button" data-action="test" disabled={working()} onClick={() => void test(helper)}>
                        Test
                      </button>
                      <button
                        class="button secondary small"
                        type="button"
                        data-action="worker"
                        disabled={working()}
                        onClick={() => void installWorker(helper)}
                      >
                        {helper.worker || helper.worker_unconfirmed ? "Repair worker" : "Install worker"}
                      </button>
                      <button
                        class="button secondary small"
                        type="button"
                        data-action="test-render"
                        disabled={working() || !helper.worker || helper.worker_unconfirmed != null}
                        title={
                          helper.worker_unconfirmed
                            ? "Repair the worker first: it isn't confirmed"
                            : helper.worker
                              ? "Render 10 small frames on this helper"
                              : "Install the worker first"
                        }
                        onClick={() => void testRender(helper)}
                      >
                        Test render
                      </button>
                      <button
                        class="button secondary small"
                        type="button"
                        data-action="blender"
                        disabled={working() || !helper.worker || helper.worker_unconfirmed != null}
                        title={
                          helper.blender_python
                            ? `Blender: ${helper.blender_python}. Look again, and install it if it's gone`
                            : `Find Blender on ${helper.name}, or install Blender ${BLENDER_VERSION} for its user`
                        }
                        onClick={() => void setUpBlender(helper, false)}
                      >
                        {helper.blender_python ? "Check Blender" : "Install Blender"}
                      </button>
                      <span class="spacer" />
                      <button
                        class="button subtle small"
                        type="button"
                        data-action="remove"
                        disabled={working()}
                        onClick={() => patch(helper.id, (s) => void (s.confirmRemove = true))}
                      >
                        Remove
                      </button>
                    </div>
                  </Show>
                  </Show>
                </li>
              );
            }}
          </For>
        </ul>
      </section>

      <Show when={adding()}>
        <AddHelper
          onClose={(deferredEnrollment) => {
            if (deferredEnrollment) deferredEnrollments.add(deferredEnrollment);
            setAdding(false);
            void loadHelpers().then(refreshAll);
          }}
        />
      </Show>
    </div>
  );
}
