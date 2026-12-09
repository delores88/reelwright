// Slice 4's answers in the browser preview (development only, never in the
// app): the first-launch download, the hardware verdict, Recorder capture,
// Accounts and publishing, and the Machines recovery list.
//
// URL switches: ?setup=missing (the narrator model and FFmpeg are missing),
// ?setup=error (the first download attempt fails part way), ?setup=older (the
// store holds an earlier generation's narrator model), ?space=6 (6.0 GB free
// where the components go), ?stall=1 (the
// microphone stalls 7.4 s into a clip), ?accounts=youtube (a connected
// YouTube channel), ?publish=unknown (the upload's end is not confirmed),
// ?publish=slowreview (a card takes 1.5 s), ?publish=pending (an upload an
// earlier session left open, from the records), ?publish=norecords (the
// upload failed and the records could not be read),
// ?recovery=1 (results folders the bridge could not settle),
// ?helpers=removing (a helper whose removal did not finish), ?install=fenced
// (a repair refused for someone's folder where the worker belongs; Remove
// worker keeps it), ?install=rollback (a repair whose rollback copy is left),
// ?install=unconfirmed (a first install whose last answer was lost; a repair
// then confirms it), ?remove=leftover (Remove worker kept files and left a
// file in use, and names what it left alone), ?remove=replaced (the id names another enrollment by now),
// ?install=replaced (Install for a card whose helper was replaced meanwhile), ?install=repairlost (a repair of a confirmed
// worker whose last answer was lost; the next repair confirms it), ?render=fast|fastfail (a test render that ends, or fails,
// before Start returns its id), ?render=poll (a test render whose record moves from running to finished; with ?listen=fail no
// live event reaches the screen).
import { emit } from "@tauri-apps/api/event";
import type { AccountView, Card, ClipView, Outcome, Pending, PlatformRow, PublishRequest, SetupStatus } from "../engine/slice4";
import hardwareLaptop from "./fixtures/hardware-laptop.json";

const q = () => new URLSearchParams(location.search);
const MB = 1e6;

/* ---------------------------------------------------------------- first launch */

// As rw_studio::engine_setup reports the vendor catalog (generation 3, components/vendor.windows-x64.json):
// signed with the development key, as on a developer computer. ?catalog=pinned shows a release's pinned catalog.
const NEEDS = [
  { id: "ming-voice", role: "weights", name: "The narrator's voice model", purpose: "Narrator model, speaker encoder, tokenizer and config for the bundled Charlotte preset", version: "e5bd8da31ecf1b9276cdbdda821fa891068f1368", files: [{ name: "model.safetensors", bytes: 2_959_055_504 }, { name: "campplus.onnx", bytes: 28_303_423 }, { name: "tokenizer.json", bytes: 11_431_389 }, { name: "config.json", bytes: 4_754 }], bytes: 2_998_795_070, source: "inclusionAI on Hugging Face", host: "huggingface.co", license: "Ming model card declares MIT" },
  { id: "ffmpeg", role: "ffmpeg", name: "FFmpeg", purpose: "Joins the narration and the pictures into the finished film", version: "9.1", files: [{ name: "ffmpeg-9.1-essentials_build.zip", bytes: 119_467_219 }], bytes: 119_467_219, source: "Gyan's FFmpeg builds on GitHub Releases", host: "github.com", license: "GPL-3.0-or-later" },
];
const BIN = "C:\\Users\\you\\AppData\\Local\\Programs\\Reelwright\\bin";
const PINNED = q().get("catalog") === "pinned";
const CATALOG: SetupStatus["catalog"] = {
  trust: PINNED ? "pinned" : "development",
  key_id: PINNED ? null : "sha256:3097e2dee2cb4a34b53840cdb705aed71067c36f68db0e0f559c3f3fa043315f",
  manifest: `${BIN}\\components\\vendor.windows-x64.json`,
  signature: PINNED ? null : `${BIN}\\components\\vendor.windows-x64.dev.sig`,
  manager: `${BIN}\\rw-components.exe`,
  accepted: true,
  generation: 3,
  sha256: "258b2d980bd9556df5930835e5e247072fb1ac088556c065821292e4b247655b",
  minimum_app_version: "0.0.1-beta.1",
  problem: null,
};
const got: Record<string, number> = {};
let installed = false;
let cancelled = false;
let failedOnce = false;

/** The catalog's installed bound per part (unpackedSizeBytes): Ming is copied out of the cache, FFmpeg's archive expands. */
const UNPACKED: Record<string, number> = { "ming-voice": 2_998_795_070, ffmpeg: 1_073_741_824 };
const HEADROOM = 128 * 1024 * 1024;
function setupStatus(): SetupStatus {
  const missing = q().has("setup") && !installed;
  // ?setup=older: the store has the narrator model of an earlier catalog generation.
  const older = q().get("setup") === "older" && !installed;
  // ?ffmpeg=old: FFmpeg 7.1 is on the PATH and passed over (older than 9.0); ?ffmpeg=path: 9.0.2 is there and used.
  const onPath = installed ? null : q().get("ffmpeg");
  const needs = NEEDS.map((n) => {
    const base = { ...n, files: [...n.files], unpacked_bytes: UNPACKED[n.id], cached_bytes: 0, installed_version: null, found_version: null, too_old: null };
    if (n.id === "ffmpeg" && onPath === "old") return { ...base, present: false, found_at: null, found_by: null, too_old: "FFmpeg 7.1 on PATH" };
    if (n.id === "ffmpeg" && onPath === "path") return { ...base, present: true, found_at: "C:\\Tools\\ffmpeg\\bin\\ffmpeg.exe", found_by: "PATH", found_version: "9.0.2" };
    const stale = older && n.id === "ming-voice";
    const here = !(missing && !older) && !stale;
    return { ...base, installed_version: stale ? "1f0c2b9e7d4a3c5b6e8f9a0b1c2d3e4f5a6b7c8d" : null, present: here, found_at: here || stale ? `C:\\Users\\you\\AppData\\Local\\Reelwright\\components\\installed\\${n.id}` : null, found_by: here || stale ? "component store" : null };
  });
  const absent = needs.filter((n) => !n.present);
  // ?space=6: 6.0 GB free on the drive, more than 1.6 times the downloads but less than the install needs.
  const free = q().get("space") === "6" ? 6.0e9 : 41.8e9;
  return {
    ready: !absent.length,
    needs,
    missing_bytes: absent.reduce((s, n) => s + n.bytes, 0),
    space_needed: absent.length ? absent.reduce((s, n) => s + n.bytes - n.cached_bytes + n.unpacked_bytes, 0) + HEADROOM : 0,
    installed_generation: older ? 2 : null,
    reinstall: [],
    store: "C:\\Users\\you\\AppData\\Local\\Reelwright\\components",
    free_bytes: free,
    source: "catalog",
    catalog: { ...CATALOG },
  };
}

/** A download in steps: each tick a little more of each part, cancellable, resumable. */
async function setupStart(): Promise<SetupStatus> {
  cancelled = false;
  const failAt = q().get("setup") === "error" && !failedOnce ? 0.42 : 2;
  for (const n of NEEDS) {
    void emit("engine-setup", { component: n.id, phase: "check_cache", received: got[n.id] ?? 0, total: n.bytes, mirror: 0 });
    while ((got[n.id] ?? 0) < n.bytes) {
      await new Promise((r) => setTimeout(r, 90));
      if (cancelled) throw { kind: "cancelled", title: "Download stopped", detail: "What arrived is kept.", fix: "Press Resume to carry on from there." };
      got[n.id] = Math.min(n.bytes, (got[n.id] ?? 0) + n.bytes / 14);
      // As rw-components reports it: the final host after Hugging Face's and GitHub's redirects.
      void emit("engine-setup", { component: n.id, phase: "download", received: got[n.id], total: n.bytes, mirror: 0, source_host: n.id === "ffmpeg" ? "release-assets.githubusercontent.com" : "us.aws.cdn.hf.co", source_kind: "response" });
      if (n.id === NEEDS[0].id && got[n.id] / n.bytes > failAt) {
        failedOnce = true;
        throw { kind: "download", title: "The download stopped", detail: "Source 1: error sending request for url (https://huggingface.co/inclusionAI/Ming-3.0-tts-0.5B/resolve/e5bd8da31ecf1b9276cdbdda821fa891068f1368/model.safetensors): connection closed before message completed.", fix: "Check the internet connection, then press Resume: what arrived is kept and checked again." };
      }
    }
    void emit("engine-setup", { component: n.id, phase: "verify", received: n.bytes, total: n.bytes, mirror: 0 });
  }
  installed = true;
  return setupStatus();
}

/* ---------------------------------------------------------------- Recorder */

let session = "";
let timer = 0;
let t0 = 0;
let limit = 60;
let clipN = 0;
const clips = new Map<string, ClipView>();

function stopTimer() {
  window.clearInterval(timer);
  timer = 0;
}
function makeClip(film: string, label: Record<string, unknown>, ms: number, stalledAt: number | null): ClipView {
  const id = `${Date.now()}-${String(label.label === "audio" ? "audio" : label.label)}-${(++clipN).toString(16).padStart(32, "0")}`;
  const wave = Array.from({ length: 128 }, (_, k) => Math.max(0.05, 0.3 + 0.55 * Math.abs(Math.sin(k / 6.3)) * (0.55 + 0.45 * Math.sin(k / 1.7))));
  const c: ClipView = {
    id,
    path: `${film}\\recordings\\${id}.wav`,
    original: `${film}\\recordings\\${id}.wav`,
    device: "Microphone array (Intel Smart Sound)",
    created_ms: Date.now(),
    frames: Math.round((ms / 1000) * 48000),
    seconds: ms / 1000,
    trim_start_ms: 0,
    trim_end_ms: ms,
    kept_seconds: ms / 1000,
    waveform: wave,
    label: (label.label === "audio" ? "audio" : label.label) as ClipView["label"],
    word: (label.word as string) ?? null,
    position_ms: (label.position_ms as number) ?? null,
    description: "",
    stalled_at_limit_seconds: stalledAt,
    bytes: Math.round((ms / 1000) * 96000 + 44),
  };
  clips.set(id, c);
  return c;
}
function recordStart(args: Record<string, unknown>): string {
  stopTimer();
  session = `rec-preview-${Date.now()}`;
  t0 = performance.now();
  limit = 60;
  const film = String(args.path);
  const label = (args.label ?? { label: "note", position_ms: 0 }) as Record<string, unknown>;
  const stall = q().get("stall") === "1";
  const me = session;
  timer = window.setInterval(() => {
    const t = (performance.now() - t0) / 1000;
    const recorded = stall ? Math.min(t, 7.4) : t;
    const level = stall && t > 7.4 ? 0 : Math.max(0.06, Math.min(1, 0.25 + 0.55 * Math.abs(Math.sin(t * 2.7)) * (0.6 + 0.4 * Math.sin(t * 9.1)) + Math.random() * 0.12));
    void emit("record-event", { event: "recording", session: me, device: "Microphone array (Intel Smart Sound)", elapsed_ms: Math.round(t * 1000), recorded_ms: Math.round(recorded * 1000), limit_seconds: limit, level, rms: level * 0.7, waveform: [level] });
    // A stalled capture ends at the limit; the preview's limit for it is 9 s so a check can see it.
    if (stall && t >= 9) {
      stopTimer();
      void emit("record-event", { event: "stalled", session: me, recorded_ms: 7400, limit_seconds: 60, clip: makeClip(film, label, 7400, 60) });
    }
  }, 100);
  (window as { __rwRec?: { film: string; label: Record<string, unknown> } }).__rwRec = { film, label };
  return session;
}
function recordControl(args: Record<string, unknown>) {
  if (args.session !== session || !timer) throw { kind: "recorder", title: "That recording has ended", detail: "There is no clip recording now.", fix: "Look for it in the Recorder." };
  const rec = (window as { __rwRec?: { film: string; label: Record<string, unknown> } }).__rwRec!;
  if (args.command === "extend") {
    limit += 30;
    return null;
  }
  stopTimer();
  const ms = Math.max(600, Math.round(performance.now() - t0));
  if (args.command === "cancel") void emit("record-event", { event: "cancelled", session });
  else void emit("record-event", { event: "saved", session, clip: makeClip(rec.film, rec.label, ms, null) });
  return null;
}
function relabel(args: Record<string, unknown>): ClipView {
  const c = clips.get(String(args.id))!;
  const l = args.label as Record<string, unknown>;
  if (l.label === "pronunciation" && !String(l.word ?? "").trim()) throw { kind: "recorder", title: "Which word is this?", detail: "A pronunciation clip needs the word it shows how to say.", fix: "Type the word." };
  Object.assign(c, { label: l.label, word: (l.word as string) ?? null, position_ms: (l.position_ms as number) ?? null, description: String(args.description ?? "") });
  return { ...c };
}
function trim(args: Record<string, unknown>): ClipView {
  const c = clips.get(String(args.id))!;
  const s = Number(args.startMs);
  const e = Number(args.endMs);
  Object.assign(c, { trim_start_ms: s, trim_end_ms: e, kept_seconds: (e - s) / 1000, path: `${c.original.replace(/recordings\\/, "recordings\\.edits\\").replace(/\.wav$/, "")}-${Math.round(s * 48)}-${Math.round(e * 48)}.wav`, bytes: Math.round(((e - s) / 1000) * 96000 + 44) });
  return { ...c };
}

/* ---------------------------------------------------------------- publishing */

/** YouTube's row in a copy without Google's desktop registration (the host's YOUTUBE_WAITS). */
const YOUTUBE_WAITS = "Direct posting opens once Google approves Reelwright. Until then, Reelwright prepares the video and text and opens YouTube's upload page.";
/**
 * The rows as the host gives them (slice4.rs publish_platforms): LinkedIn has no client in this release, so it is a guided
 * export. YouTube is the owner's private build by default (registration present: Connect), and ?youtube=public is the public
 * installer, where direct posting waits for Google's approval and YouTube is a guided export.
 */
const PLATFORMS: PlatformRow[] = [
  q().get("youtube") === "public"
    ? { platform: "youtube", name: "YouTube", route: "manual", registered: false, awaiting: true, note: YOUTUBE_WAITS, composer: "https://studio.youtube.com/" }
    : { platform: "youtube", name: "YouTube", route: "api", registered: true, awaiting: false, note: "Uploads through YouTube's official API. You choose who can see it, and whether it is made for kids, on each card.", composer: "https://studio.youtube.com/" },
  { platform: "linkedin", name: "LinkedIn", route: "manual", registered: false, awaiting: true, note: "Direct posting opens once LinkedIn approves Reelwright. Until then, Reelwright prepares the video and text and opens LinkedIn's posting page.", composer: "https://www.linkedin.com/feed/?shareActive=true" },
  { platform: "tiktok", name: "TikTok", route: "manual", registered: false, note: "Export, then post in TikTok Studio. TikTok keeps posts from unreviewed apps private.", composer: "https://www.tiktok.com/tiktokstudio/upload" },
  { platform: "instagram", name: "Instagram", route: "manual", registered: false, note: "Export, then post in Instagram. Personal accounts are always posted by hand.", composer: "https://www.instagram.com/" },
  { platform: "facebook", name: "Facebook Pages", route: "manual", registered: false, note: "Export, then post from Meta Business Suite.", composer: "https://business.facebook.com/latest/content_calendar" },
  { platform: "x", name: "X", route: "manual", registered: false, note: "Export, then post on X. X charges per post through its API, so Reelwright does not post there.", composer: "https://x.com/compose/post" },
  { platform: "vimeo", name: "Vimeo", route: "manual", registered: false, note: "Export, then upload on Vimeo.", composer: "https://vimeo.com/upload" },
];
const ACCOUNTS: AccountView[] = [{ platform: "youtube", id: "UCdelores01", display: "Delores Films", kind: "channel", availability: "available", health: "Signed in · renews in 29 days", expires_unix: Date.now() / 1000 + 29 * 86400 }];
const accounts = () => (q().get("accounts") === "youtube" ? ACCOUNTS : []);
let reviews = 0;
const NAMES: Record<string, string> = { youtube: "YouTube", linkedin: "LinkedIn" };

function review(args: Record<string, unknown>): Card {
  const r = args.request as PublishRequest;
  const account = accounts().find((a) => a.platform === r.platform);
  if (!account) throw { kind: "publish", title: "That account is not connected", detail: "Reelwright has no connected account for this destination.", fix: "Connect it in Accounts, then review again." };
  return {
    review_id: `9f4c2a1e-preview-${++reviews}`,
    platform: r.platform,
    account,
    video: r.video,
    bytes: 52_418_903,
    sha256: "c41d77a0e9b3f2d65a18c0b7e4f9a2d3c5b6e7f8091a2b3c4d5e6f708192a3b4",
    title: r.title,
    caption: r.caption,
    visibility: r.visibility,
    youtube: r.youtube,
    route: `Uploads through ${NAMES[r.platform]}'s official API as ${account.display}, after you press Publish.`,
    price_usd_micros: null,
  };
}
/** ?publish=pending: an upload a previous session left open, as the publishing records list it after a restart. */
let open: Pending[] | null = null;
const openUploads = (): Pending[] =>
  (open ??=
    q().get("publish") === "pending" && accounts().length
      ? [
          {
            intent_id: "5d2c7e10-preview-open",
            platform: "youtube",
            account: ACCOUNTS[0],
            status: "unknown",
            phase: "resumable",
            approved_at: "2026-11-24T21:14:00Z",
            title: "Front Desk Tour, the short",
            film: "C:\\Users\\you\\Videos\\Reelwright\\Retail\\Front Desk Tour",
            film_name: "Front Desk Tour",
            said: "The upload to YouTube stopped part way. Try to finish it, or look at YouTube and say what you see; nothing more is sent until you do.",
          },
        ]
      : []);
async function click(args: Record<string, unknown>): Promise<Outcome> {
  await new Promise((r) => setTimeout(r, 900));
  if (q().get("publish") === "norecords") {
    // The upload failed and the publishing records could not be read to tell whether it started (S10 review).
    return { intent_id: String(args.reviewId), status: "unknown", url: null, post_id: null, said: "The upload stopped (Connection reset while sending the video), and Reelwright could not read its publishing records to tell whether anything was sent (Database disk image is malformed). It may or may not be posted. Check the records again, or look at the destination and say what you see; nothing more is sent until you do." };
  }
  if (q().get("publish") === "unknown") {
    return { intent_id: String(args.reviewId), status: "unknown", url: null, post_id: null, said: "The upload stopped before the platform confirmed it (Connection reset while finishing the upload). It may or may not be posted. Look at the destination and say what you see; nothing more is sent until you do." };
  }
  return { intent_id: String(args.reviewId), status: "published", url: "https://youtu.be/Rw7xQ2pLm0A", post_id: "Rw7xQ2pLm0A", said: "Posted." };
}

/* ---------------------------------------------------------------- the dispatcher */

/** Answer a slice 4 command, or `undefined` when it is not one. */
/** A Repair worker was chosen (the preview's refused removal then goes through). */
let repaired = false;
/** Remove worker was chosen (the helper stays, with no worker). */
let workerRemoved = false;
/** ?install=unconfirmed: the first install's last answer was lost, so it is recorded as unconfirmed. */
let unconfirmed = false;
/** Where Remove worker kept someone's files on the helper, as the bridge names it: in the helper account's own local app data. */
const KEPT_AT = "%LOCALAPPDATA%\\Reelwright\\kept-3f9a0c1d2e4b5a6978f0e1d2c3b4a596-0";
/** What Remove worker left alone (?remove=leftover): a backup of the owner's whose name only looks like a moved worker. */
const LEFT_ALONE = "%LOCALAPPDATA%\\Reelwright\\worker.removing-backup";

/** ?render=fast|fastfail|poll: the test render this preview started on RenderPC, and when. */
let started: { id: string; at: number } | null = null;
function renderDone(id: string, failed: boolean) {
  return {
    helper_id: "renderpc", request_id: id, passed: null, frames: [], thumbnails_skipped: 0, cancel: "not_requested", reconciled: null,
    frames_verified: failed ? 0 : 10,
    folder: failed ? null : `C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders\\${id}`,
    error: failed ? { kind: "job_failed", title: "The test render failed on RenderPC", detail: "Blender stopped with exit code 1 before the first frame.", fix: "Check the Blender path, then try again." } : null,
  };
}
/** The native record for those modes (undefined for any other): running for the first 2.5 s of ?render=poll, then finished. */
/** For the headless checks: the film's chat changes a Recorder clip's sidecar (recordings/<id>.json) behind the card's back. */
export function chatChangesClip(id: string, change: Partial<ClipView>): boolean {
  const c = clips.get(id);
  if (!c) return false;
  clips.set(id, { ...c, ...change });
  return true;
}

export function renderSnapshot(): unknown {
  const mode = q().get("render");
  if (!["fast", "fastfail", "poll"].includes(mode ?? "")) return undefined;
  if (!started) return { active: [], finished: [], revision: 0 };
  const dismissed = (window as unknown as { __dismissed?: string[] }).__dismissed ?? [];
  const elapsed = Date.now() - started.at;
  if (mode === "poll" && elapsed < 2500) {
    const frame = Math.min(9, Math.floor(elapsed / 250));
    return {
      active: [{ helper_id: "renderpc", request_id: started.id, started_at: 1764050600, phase: "running", frame, total: 10, message: "", frame_seconds: Array(frame).fill(0.25), cancel: "not_requested", revision: 1 + frame }],
      finished: [],
      revision: 1 + frame,
    };
  }
  const done = { helper_id: "renderpc", request_id: started.id, finished_at: 1764050610, revision: 50, result: renderDone(started.id, mode === "fastfail") };
  return { active: [], finished: dismissed.includes(started.id) ? [] : [done], revision: 50 };
}
export async function answer(cmd: string, args: Record<string, unknown>): Promise<unknown> {
  switch (cmd) {
    case "engine_setup_status":
      return setupStatus();
    case "engine_setup_start":
      return setupStart();
    case "engine_setup_cancel":
      cancelled = true;
      return true;
    case "hardware_check":
      await new Promise((r) => setTimeout(r, 300));
      return hardwareLaptop;
    case "record_devices":
      return [{ id: "{0.0.1.00000000}.{preview}", name: "Microphone array (Intel Smart Sound)", default: true }];
    case "record_start":
      return recordStart(args);
    case "record_control":
      return recordControl(args);
    case "record_clips":
      // ?clips=one: the film already has one Recorder clip (a door knock, labelled Sound).
      if (q().get("clips") === "one" && !clips.size) {
        const c = makeClip(String(args.path), { label: "sound" }, 2400, null);
        clips.set(c.id, { ...c, description: "Door knock" });
      }
      return [...clips.values()];
    case "record_trim":
      return trim(args);
    case "record_label":
      return relabel(args);
    case "record_route": {
      const c = clips.get(String(args.id))!;
      if (args.to === "pronunciation" && c.label !== "pronunciation") throw { kind: "recorder", title: "The clip could not be handed on", detail: "Recording label does not match destination.", fix: "Relabel it." };
      return { handoff: { path: c.path, duration_ms: c.kept_seconds * 1000, route: { target: args.to, word: c.word } }, notes: null };
    }
    case "publish_platforms":
      return PLATFORMS;
    case "publish_accounts":
      return accounts();
    case "publish_connect": {
      // The host refuses a sign-in this copy can't complete before anything opens; the private build's YouTube sign-in
      // happens on Google's page in the browser, which the preview never opens: it says so instead.
      const p = PLATFORMS.find((x) => x.platform === args.platform)!;
      (window as { __connects?: string[] }).__connects = [...((window as { __connects?: string[] }).__connects ?? []), String(args.platform)];
      if (p.awaiting || p.route !== "api") throw { kind: "not_registered", title: `${p.name} cannot be connected in this copy of Reelwright`, detail: p.note, fix: "Use Export: Reelwright prepares the video and the text, and you post it on the platform's own page. Nothing was opened." };
      throw { kind: "preview", title: "The preview opens no sign-in page", detail: `In the app, ${p.name}'s own sign-in page opens in your browser here.`, fix: "Nothing was opened." };
    }
    case "publish_connect_cancel":
    case "publish_disconnect":
    case "publish_open":
      return null;
    case "publish_review":
      // ?publish=slowreview: the card takes a moment, so the film can change before it arrives.
      if (q().get("publish") === "slowreview") await new Promise((r) => setTimeout(r, 1500));
      return review(args);
    case "publish_click":
      return click(args);
    case "publish_pending":
      return openUploads();
    case "publish_status":
      // The records read again: this upload never started.
      return { intent_id: String(args.intent), status: "not_sent", url: null, post_id: null, said: "Reelwright's records show this upload never started: nothing was sent. You can review and publish it again." };
    case "publish_reconcile":
      open = openUploads().filter((p) => p.intent_id !== args.intent);
      return { intent_id: String(args.intent), status: args.present ? "published" : "not_posted", url: null, post_id: null, said: args.present ? "Recorded: you saw the post on YouTube. It will not be posted again." : "Recorded: the post is not on YouTube. You can review and publish it again." };
    case "publish_recover":
      return { intent_id: String(args.intent), status: "published", url: "https://youtu.be/Rw7xQ2pLm0A", post_id: "Rw7xQ2pLm0A", said: "Posted." };
    case "publish_export": {
      const r = args.request as PublishRequest;
      return { platform: r.platform, folder: `${String(args.path)}\\publishing\\manual\\4b1e8c2d-preview`, video_sha256: "c41d77a0e9b3", composer: PLATFORMS.find((x) => x.platform === r.platform)!.composer };
    }
    case "helper_forget":
      // What the host was asked, exactly, for the checks. ?forget=repair: the refused removal could not put things back.
      (window as unknown as { __forget?: unknown }).__forget = { id: args.id, enrollment: args.enrollment, removeWorker: args.removeWorker };
      if (q().get("forget") === "repair" && !repaired) throw { kind: "worker_failed", title: "The worker on RenderPC needs repair", detail: "A change to the worker on RenderPC was refused part way, and Reelwright couldn't put back everything it had moved: the worker program, or an earlier version's install lock. Nothing was deleted; what was moved is still in Reelwright's worker folder on RenderPC.", fix: "Choose Repair worker on RenderPC. If the worker should go, choose Remove again." };
      return { worker: { leftover: false, kept: [] }, retired_jobs: 0 };
    case "helper_set_blender":
      if (q().get("blender") === "replaced") {
        (window as unknown as { __blenderSetter?: unknown }).__blenderSetter = { id: args.id, enrollment: args.enrollment };
        throw { kind: "invalid_input", title: "The selected helper was replaced", detail: "The enrollment changed.", fix: "Read the helper list again." };
      }
      return undefined;
    // ?blender=install: the helper has no Blender and the set-up installs it (?blender=fail: the download fails;
    // ?blender=slow: each step takes a while, for looking at the progress).
    case "helper_install_blender": {
      const mode = q().get("blender") ?? "install";
      const id = `blender-${Date.now().toString(16)}`;
      const pause = (ms: number) => new Promise((r) => setTimeout(r, ms));
      const steps: [number, string][] = [
        [1, "Looking for Blender"],
        [2, "Downloading Blender 4.5.10 (344 MB) from mirrors.ocf.berkeley.edu"],
        [3, "Checking the installer"],
        [4, "Installing Blender 4.5.10 for this user"],
      ];
      void (async () => {
        await pause(300);
        for (const [step, message] of steps) {
          if (mode === "fail" && step === 3) break;
          await emit("blender-progress", { helper_id: args.id, request_id: id, step, total: 4, message });
          await pause(mode === "slow" ? 5000 : 700);
        }
        if (mode === "fail") {
          await emit("blender-done", {
            helper_id: args.id, request_id: id, found: null, blender: null, version: null, helper: null,
            error: { kind: "job_failed", title: "Blender wasn't set up on RenderPC", detail: "Blender's installer couldn't be downloaded from any of Blender's mirrors. Check that the helper is online. Couldn't download Blender's installer from any mirror.", fix: "Try again, or install Blender on RenderPC yourself and point Reelwright at its python.exe.", exit_code: 4 },
          });
          return;
        }
        blenderSet = true;
        const helper = { ...(helpers()[0] as Record<string, unknown>) };
        await emit("blender-done", {
          helper_id: args.id, request_id: id, found: "installed", version: "4.5",
          blender: "C:\\Users\\alex\\AppData\\Local\\Programs\\Blender Foundation\\Blender 4.5\\blender.exe", helper, error: null,
        });
      })();
      return id;
    }
    case "blender_install_cancel":
      return null;
    case "test_render_start": {
      (window as unknown as { __renderStart?: unknown }).__renderStart = { id: args.id, enrollment: args.enrollment };
      const mode = q().get("render") ?? "";
      if (!["fast", "fastfail", "poll"].includes(mode)) return null;
      const id = `test-render-${mode}-${Date.now().toString(16)}`;
      started = { id, at: Date.now() };
      // The job ends, and says so, before Start returns its id.
      if (mode !== "poll") {
        await emit("render-done", renderDone(id, mode === "fastfail"));
        await new Promise((r) => setTimeout(r, 400));
      }
      return id;
    }
    case "worker_version":
      return { version: "0.1.0+worker.1", protocol: 3 };
    case "helper_live": {
      // ?live=incompatible (the live check refuses the worker until a repair), compatible, or offline.
      const live = q().get("live");
      if (!live) return undefined;
      const at = Math.floor(Date.now() / 1000);
      if (live === "offline")
        return { helper_id: args.id, reachable: false, gpus: [], worker: null, checked_at: at, error: { kind: "unreachable", title: "RenderPC isn't answering", detail: "Reelwright couldn't reach RenderPC on this network. It may be asleep, off, or on another network.", fix: "Wake RenderPC or check its network, then choose Check again." } };
      const status = { worker: "0.1.0+worker.1", hostname: "RENDERPC", disk_free_bytes: 812e9, disk_total_bytes: 1.9e12, gpus: [], gpu_query_ok: true, jobs: [], admission_gate: true, protocol: 3, capabilities: ["retires_cleaned_ids", "retiring_requests"] };
      if (live === "incompatible" && !repaired)
        return { helper_id: args.id, reachable: true, gpus: [], worker: null, checked_at: at, error: { kind: "worker_failed", title: "The worker on RenderPC needs repair", detail: "The installed worker on RenderPC is incompatible with this version of Reelwright.", fix: "Choose Repair worker on RenderPC, then try again." } };
      return { helper_id: args.id, reachable: true, gpus: [], worker: status, checked_at: at, error: null };
    }
    case "helper_install_worker": {
      // What the host was asked, exactly, for the checks.
      (window as unknown as { __installWorker?: unknown }).__installWorker = { id: args.id, enrollment: args.enrollment };
      const w = window as unknown as { __installs?: number };
      w.__installs = (w.__installs ?? 0) + 1;
      // ?install=busy: the first repair finds a job running on the helper; nothing changes, and it can be tried again.
      if (q().get("install") === "busy" && w.__installs === 1)
        throw { kind: "worker_failed", title: "The worker on RenderPC is busy", detail: "The worker is running a job on RenderPC, or another install is under way there, so nothing was changed.", fix: "Wait for it to finish, then try again." };
      if (q().get("install") === "replaced")
        throw { kind: "invalid_input", title: "RenderPC was replaced before the worker could be installed", detail: "The helper you chose was removed and another computer was added as RenderPC meanwhile, so nothing was installed or changed on either.", fix: "Check the list, then install the worker on RenderPC again if that is what you want." };
      if (q().get("install") === "repairlost" && !unconfirmed) {
        unconfirmed = true;
        throw {
          kind: "worker_failed",
          title: "The install on RenderPC wasn't confirmed",
          detail: "The connection to RenderPC closed before it answered Reelwright's last check, so Reelwright can't tell whether the worker it installed is still the one in place. It didn't record this install and deleted nothing.",
          fix: "Choose Repair worker on RenderPC.",
        };
      }
      if (q().get("install") === "unconfirmed" && !unconfirmed) {
        unconfirmed = true;
        throw {
          kind: "worker_failed",
          title: "The install on RenderPC wasn't confirmed",
          detail: "The connection to RenderPC closed before it answered Reelwright's last check, so Reelwright can't tell whether the worker it installed is still the one in place. It didn't record this install and deleted nothing.",
          fix: "Choose Repair worker on RenderPC.",
        };
      }
      if (q().get("install") === "fenced" && !workerRemoved)
        throw {
          kind: "worker_failed",
          title: "The worker on RenderPC needs to be removed and installed again",
          detail: "Where the worker program belongs on RenderPC (the folder named rw-worker.exe in %LOCALAPPDATA%\\Reelwright\\worker) there is a folder with files in it that Reelwright didn't leave there; an older Reelwright's install may have put them there. Reelwright won't delete it to make room, so nothing was installed or deleted. Removing the worker keeps those files: they are moved, whole, to a folder named kept-… in %LOCALAPPDATA%\\Reelwright on RenderPC, and nothing in them is deleted.",
          fix: "Choose Remove worker on RenderPC, then Install worker. Afterwards, look through the kept folder on RenderPC and delete it yourself if you don't need it.",
        };
      repaired = true;
      workerRemoved = false;
      unconfirmed = false;
      const h = helpers()[0] as { worker: unknown };
      return { ...h, worker: { version: "0.0.1", sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", installed_at: 1764000300, rollback_left: q().get("install") === "rollback" } };
    }
    case "helper_remove_worker": {
      // Remove worker alone, for the enrollment the card showed: the helper stays, and files someone left where the worker
      // belongs are kept on it and named. What the host was asked, exactly, for the checks.
      (window as unknown as { __removeWorker?: unknown }).__removeWorker = { id: args.id, enrollment: args.enrollment };
      if (q().get("remove") === "replaced")
        throw { kind: "invalid_input", title: "RenderPC was replaced before it could be removed", detail: "The helper you asked to remove was removed and another computer was added as RenderPC meanwhile, so nothing was removed or changed.", fix: "Check the list, then remove RenderPC again if that is what you want." };
      workerRemoved = true;
      unconfirmed = false;
      const fenced = q().get("install") === "fenced" || q().get("remove") === "leftover";
      const leftover = q().get("remove") === "leftover";
      return { helper: helpers()[0], worker: { leftover, kept: fenced ? [KEPT_AT] : [], ...(leftover ? { left_alone: [LEFT_ALONE] } : {}) } };
    }
    case "results_recovery":
      // ?recovery=2, 3 and 4 are slice 5's lists (the sixth bridge pass's kinds, and Keep earlier results).
      if (["2", "3", "4"].includes(q().get("recovery") ?? "")) return undefined;
      return q().get("recovery") === "1"
        ? {
            settled: 0,
            unresolved: [
              { pending: "conflict", folder: "C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders\\test-render-1764051200-004", earlier: null },
              { pending: "cleanup_pending", folder: "C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders\\test-render-1764049900-002", earlier: "C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders\\.test-render-1764049900-002.aside" },
            ],
          }
        : null;
    case "results_recover":
      if (["2", "3", "4"].includes(q().get("recovery") ?? "")) return undefined;
      return { settled: 1, unresolved: [{ pending: "conflict", folder: "C:\\Users\\you\\AppData\\Local\\Reelwright\\bridge\\data\\renders\\test-render-1764051200-004", earlier: null }] };
    case "results_open":
      return null;
    default:
      return undefined;
  }
}

/** The preview's Blender set-up has run (?blender=install). */
let blenderSet = false;
/** Preview helpers lists with the switches (?helpers=removing; ?helpers=preenroll, a helper saved before enrollment ids, whose enrollment the bridge derives). */
export function helpers(): unknown[] {
  const mode = q().get("helpers");
  if (mode !== "removing" && mode !== "preenroll" && !q().has("live")) return [];
  return [
    {
      id: "renderpc", name: "RenderPC", target: "renderpc", lan_address: "192.168.1.40", user: "alex", port: 22, identity_file: null,
      host_key: { key_type: "ssh-ed25519", fingerprint: "SHA256:7k3XQm1pXz5o0d2s9u4w6b8n1c3v5x7z9a2s4d6f8g0", pinned_at: 1764000000 },
      signed_in_at: 1764000100, os: { family: "windows", label: "Windows 11 Pro", hostname: "RENDERPC", shell: "cmd" },
      gpus: [{ index: 0, vendor: "nvidia", name: "NVIDIA GeForce RTX 4090", vram_total_mb: 24564, vram_used_mb: 1200, driver: "596.21", utilization_pct: 2, temperature_c: 41 }],
      // ?install=unconfirmed starts from an empty profile: no worker until a repair confirms one.
      worker: workerRemoved || (q().get("install") === "unconfirmed" && !repaired) ? null : { version: "0.0.1", sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", installed_at: 1764000200 },
      worker_unconfirmed: unconfirmed ? 1764000250 : null,
      // The test-render modes have Blender set, so Test render starts at once.
      blender_python: ["fast", "fastfail", "poll"].includes(q().get("render") ?? "") ? "C:\\Blender\\python.exe" : blenderSet ? "C:\\Users\\alex\\AppData\\Local\\Programs\\Blender Foundation\\Blender 4.5\\4.5\\python\\bin\\python.exe" : null, vram_reserve_mb: 1024, max_slots_per_gpu: 1, added_at: 1764000000, enrollment: mode === "preenroll" ? "pinned-9f2c41d07a3b5e68" : "enr-7f3a", removing_since: mode === "removing" ? 1764052000 : null,
    },
  ];
}
export const publishMedia = (path: string) => (q().has("publish") || q().has("accounts") ? { film: { path: `${path}\\out\\film.mp4`, bytes: 52_418_903, modified_ms: 1764050000000 }, scenes: [], poster: null } : null);
export const MBs = MB;
