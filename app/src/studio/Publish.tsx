// Accounts and the Publish dock (BRIEF item 8, docs/PUBLISHING.md) over
// crates/rw-publish: connect an account on the platform's own sign-in page in
// the system browser; per destination, a review card shows exactly what will
// post (the file with its size and fingerprint, the text, who can see it, the
// platform's own required choices); the card's Publish button is the user's
// approval for that reviewed file; an upload whose end is uncertain waits for
// the user to look at the destination and say what is there. Platforms with
// no approved API route get a guided export. Nothing here holds a token.
//
// S10 review: every card belongs to the film it was made for (its path and
// name are on it), a review answer that arrives after the film changed is
// dropped, and switching films drops the cards. An upload whose end is not
// known is listed from the publishing records themselves ("Waiting for you"),
// so it can be settled after a restart, without the card that started it.
import { createEffect, createRoot, createSignal, For, on, Show } from "solid-js";
import { createStore, produce } from "solid-js/store";
import { asError, type BridgeError } from "../bridge";
import { bytesText, s4, type AccountView, type Card, type Exported, type Outcome, type Pending, type Platform, type PlatformRow, type PublishRequest, type Visibility } from "../engine/slice4";
import { Modal } from "../shell/dialogs";
import { film } from "../state/film";
import { accountsOpen, setAccountsOpen } from "../state/slice4";
import { I } from "../ui/icons";
import { draftFor } from "../state/posttext";
import { PostTextPanel } from "./PostText";

interface Dest {
  /** This card on screen: one per destination per review. */
  key: string;
  platform: Platform;
  /** The film the card was made for, and its name as the card shows it. */
  film: string;
  filmName: string;
  kind: "review" | "connect" | "export";
  card?: Card;
  exported?: Exported;
  state: "ready" | "working" | "done";
  outcome?: Outcome;
  error?: BridgeError | null;
}
interface PubState {
  platforms: PlatformRow[];
  accounts: AccountView[];
  loaded: boolean;
  error: BridgeError | null;
  connecting: Platform | null;
  connectError: Partial<Record<Platform, BridgeError>>;
  selected: Platform[];
  title: string;
  caption: string;
  ytVisibility: Visibility;
  liVisibility: Visibility;
  /** YouTube's required choices: unset until the user picks (never defaulted). */
  kids: boolean | null;
  synthetic: boolean | null;
  notify: boolean | null;
  dests: Dest[];
  reviewing: boolean;
  /** Uploads the publishing records still hold open, for every connected account. */
  pending: Pending[];
  pendingError: BridgeError | null;
}
export const [pub, setPub] = createStore<PubState>({
  platforms: [],
  accounts: [],
  loaded: false,
  error: null,
  connecting: null,
  connectError: {},
  selected: ["youtube"],
  title: "",
  caption: "",
  ytVisibility: "unlisted",
  liVisibility: "public",
  kids: null,
  synthetic: null,
  notify: null,
  dests: [],
  reviewing: false,
  pending: [],
  pendingError: null,
});

export async function loadAccounts() {
  try {
    const [platforms, accounts] = await Promise.all([s4.platforms(), s4.accounts()]);
    setPub({ platforms, accounts, loaded: true, error: null });
  } catch (reason) {
    setPub({ error: asError(reason), loaded: true });
  }
  await loadPending();
}

/** The uploads the publishing records hold open (they survive a restart; each blocks its account's next upload). */
export async function loadPending() {
  try {
    setPub({ pending: await s4.pending(), pendingError: null });
  } catch (reason) {
    setPub({ pendingError: asError(reason) });
  }
}

/** Each review gets a number; an answer for an older review, or for another film, is dropped. */
let reviewGen = 0;
/** The film changed: its cards go, and a review still on its way for it is dropped when it arrives. */
export function forgetCards() {
  reviewGen++;
  setPub({ dests: [], reviewing: false });
}
/** The cards on screen: only the open film's. */
const cardsNow = () => pub.dests.filter((d) => d.film === film.path);
// Another film opened (with the dock open or not): the cards were for the one before.
createRoot(() => createEffect(on(() => film.path, (now, before) => void (before !== undefined && now !== before && forgetCards()))));
const rowOf = (p: Platform) => pub.platforms.find((r) => r.platform === p);
const nameOf = (p: Platform) => rowOf(p)?.name ?? p;
const accountOf = (p: Platform) => pub.accounts.find((a) => a.platform === p && a.availability === "available") ?? pub.accounts.find((a) => a.platform === p);

async function connect(p: Platform) {
  setPub(produce((s) => {
    s.connecting = p;
    delete s.connectError[p];
  }));
  try {
    const account = await s4.connect(p);
    setPub("accounts", (list) => [...list.filter((a) => !(a.platform === account.platform && a.id === account.id)), account]);
  } catch (reason) {
    setPub("connectError", p, asError(reason));
  } finally {
    setPub("connecting", null);
  }
}
async function disconnect(a: AccountView) {
  try {
    await s4.disconnect(a.platform, a.id);
    setPub("accounts", (list) => list.filter((x) => !(x.platform === a.platform && x.id === a.id)));
  } catch (reason) {
    setPub("connectError", a.platform, asError(reason));
  }
}

/** The film's file in out\ (rw-publish reads it from there by name). */
const videoName = () => film.media?.film?.path.split("\\").pop() ?? "film.mp4";
function request(p: Platform): PublishRequest {
  // A destination's own draft (Post text), as the user left it, before the shared title and description.
  const draft = draftFor(p);
  return {
    platform: p,
    account: accountOf(p)?.id ?? null,
    video: videoName(),
    title: (draft?.title.trim() || pub.title || film.name).trim(),
    caption: draft?.text.trim() ? draft.text : pub.caption,
    visibility: p === "youtube" ? pub.ytVisibility : p === "linkedin" ? pub.liVisibility : "public",
    youtube: p === "youtube" ? { made_for_kids: pub.kids!, contains_synthetic_media: pub.synthetic!, notify_subscribers: pub.notify! } : null,
  };
}
const youtubeReady = () => !pub.selected.includes("youtube") || (pub.kids != null && pub.synthetic != null && pub.notify != null);

/** Make every selected destination's card for the open film. Nothing is sent. */
async function reviewAll() {
  if (!film.path || !youtubeReady()) return;
  if (!pub.loaded) await loadAccounts();
  // The film, and what each card asks for, as they are now: a later film switch cannot change them.
  const path = film.path;
  const filmName = film.name;
  const gen = ++reviewGen;
  const asked = pub.selected.map((p) => ({ p, req: request(p) }));
  const current = () => gen === reviewGen && film.path === path;
  setPub({ reviewing: true, dests: [] });
  const dests: Dest[] = [];
  for (const { p, req } of asked) {
    const base = { key: `${gen}-${p}`, platform: p, film: path, filmName, state: "ready" as const };
    const row = rowOf(p);
    if (row?.route !== "api") {
      dests.push({ ...base, kind: "export" });
      continue;
    }
    if (!accountOf(p)) {
      dests.push({ ...base, kind: "connect" });
      continue;
    }
    try {
      const card = await s4.review(path, req);
      dests.push({ ...base, key: card.review_id, kind: "review", card });
    } catch (reason) {
      dests.push({ ...base, kind: "review", error: asError(reason) });
    }
    // The film changed (or another review started) while this one was made: drop it.
    if (!current()) return;
  }
  if (!current()) return;
  setPub({ dests, reviewing: false });
}

const patchDest = (key: string, change: (d: Dest) => void) => setPub("dests", (d) => d.key === key, produce(change));
/** Not the open film's card any more: nothing is sent from it. */
const stale = (d: Dest) => d.film !== film.path;

/** The user's Publish click on this card: bound to the film, file and text it shows. */
async function publishCard(d: Dest) {
  if (!d.card || stale(d)) return;
  patchDest(d.key, (x) => {
    x.state = "working";
    x.error = null;
  });
  try {
    const outcome = await s4.publish(d.card.review_id, d.platform, d.card.account.id);
    patchDest(d.key, (x) => {
      x.state = "done";
      x.outcome = outcome;
    });
  } catch (reason) {
    patchDest(d.key, (x) => {
      x.state = "ready";
      x.error = asError(reason);
    });
  }
  // An upload left open is listed from the records too, even if this card has gone.
  void loadPending();
}
async function settle(d: Dest, how: "recover" | "present" | "absent" | "recheck") {
  if (!d.card || !d.outcome) return;
  patchDest(d.key, (x) => void (x.state = "working"));
  try {
    const o = await settleIntent(d.outcome.intent_id, d.platform, d.card.account.id, how);
    patchDest(d.key, (x) => {
      x.state = "done";
      x.outcome = o;
      x.error = null;
    });
  } catch (reason) {
    patchDest(d.key, (x) => {
      x.state = "done";
      x.error = asError(reason);
    });
  }
  void loadPending();
}
/** Finish, record what the user saw, or read the records again, for one upload. */
const settleIntent = (intent: string, platform: Platform, account: string, how: "recover" | "present" | "absent" | "recheck") =>
  how === "recover" ? s4.recover(intent, platform, account) : how === "recheck" ? s4.status(intent, platform, account) : s4.reconcile(intent, platform, account, how === "present");
async function exportFor(d: Dest) {
  if (stale(d)) return;
  patchDest(d.key, (x) => void (x.state = "working"));
  try {
    const exported = await s4.exportFor(d.film, request(d.platform));
    patchDest(d.key, (x) => {
      x.state = "done";
      x.exported = exported;
    });
  } catch (reason) {
    patchDest(d.key, (x) => {
      x.state = "ready";
      x.error = asError(reason);
    });
  }
}

/** One open upload from the records: settled here, then the list is read again. */
const [busyIntent, setBusyIntent] = createSignal<string | null>(null);
const [pendingSaid, setPendingSaid] = createStore<Record<string, { said: string; error?: BridgeError }>>({});
async function settlePending(p: Pending, how: "recover" | "present" | "absent" | "recheck") {
  setBusyIntent(p.intent_id);
  try {
    const o = await settleIntent(p.intent_id, p.platform, p.account.id, how);
    setPendingSaid(p.intent_id, { said: o.said });
  } catch (reason) {
    setPendingSaid(p.intent_id, { said: p.said, error: asError(reason) });
  } finally {
    setBusyIntent(null);
  }
  await loadPending();
}

const VIS: Record<string, string> = { private: "Only you", unlisted: "Anyone with the link", public: "Everyone", connections: "Your connections" };

function Callout(props: { error: BridgeError; tone?: "err" | "" }) {
  return (
    <div class={`callout ${props.tone ?? "err"}`} role="alert">
      <I n="alert" s="s" />
      <span>
        <b>{props.error.title}.</b> {props.error.detail} <span class="muted">{props.error.fix}</span>
      </span>
    </div>
  );
}

function YesNo(props: { label: string; hint?: string; value: boolean | null; set: (v: boolean) => void; name: string }) {
  return (
    <div class="yn" data-choice={props.name}>
      <span class="ynl">
        {props.label}
        <Show when={props.hint}>
          <small class="faint">{props.hint}</small>
        </Show>
      </span>
      <span class="seg">
        <button type="button" classList={{ on: props.value === true }} onClick={() => props.set(true)}>
          Yes
        </button>
        <button type="button" classList={{ on: props.value === false }} onClick={() => props.set(false)}>
          No
        </button>
      </span>
    </div>
  );
}

function ReviewCard(props: { d: Dest }) {
  const d = () => props.d;
  const c = () => d().card!;
  const o = () => d().outcome;
  return (
    <div class="pcard" data-platform={d().platform} data-state={o()?.status ?? d().state}>
      <div class="pch">
        <b>{nameOf(d().platform)}</b>
        <span class="muted">· {c().account.display}</span>
        <span class="grow" />
        <span class="faint">{c().account.health}</span>
      </div>
      <div class="pcb">
        <div class="pv" data-film={d().film}>
          <I n="video" s="s" />
          <span class="ell" title={d().film}>
            <b>{d().filmName}</b> <span class="mono">out\{c().video}</span>
          </span>
          <span class="faint num">
            {bytesText(c().bytes)} · {c().sha256.slice(0, 12)}
          </span>
        </div>
        <div class="pt">{c().title}</div>
        <Show when={c().caption}>
          <div class="pd muted">{c().caption}</div>
        </Show>
        <div class="pk faint">
          <span>{VIS[c().visibility] ?? c().visibility}</span>
          <Show when={c().youtube}>
            {(y) => (
              <>
                <span>· {y().made_for_kids ? "Made for kids" : "Not made for kids"}</span>
                <span>· {y().contains_synthetic_media ? "Altered or synthetic content: yes" : "Altered or synthetic content: no"}</span>
                <span>· {y().notify_subscribers ? "Subscribers notified" : "No notification"}</span>
              </>
            )}
          </Show>
        </div>
        <div class="pr faint">{c().route}</div>
      </div>
      <Show when={d().error}>{(e) => <Callout error={e()} />}</Show>
      <Show
        when={o()}
        fallback={
          <div class="pcf">
            <span class="faint">Nothing has left this computer. Publish sends this exact file of {d().filmName}.</span>
            <span class="grow" />
            <button type="button" class="pbn" data-action="publish" disabled={d().state === "working" || c().account.availability !== "available" || stale(d())} onClick={() => void publishCard(d())}>
              <Show when={d().state === "working"} fallback={<I n="publish" s="s" />}>
                <I n="spin" s="s" />
              </Show>
              {d().state === "working" ? `Uploading to ${nameOf(d().platform)}…` : `Publish to ${nameOf(d().platform)}`}
            </button>
          </div>
        }
      >
        {(out) => (
          <div class="pco" data-outcome={out().status}>
            <p>
              <Show when={out().status === "published"}>
                <I n="checkc" s="s" />{" "}
              </Show>
              {out().said}
              <Show when={out().url}>
                {" "}
                <span class="mono">{out().url}</span>
              </Show>
            </p>
            <Show when={out().status === "processing"}>
              <button type="button" class="tbn ol" onClick={() => void settle(d(), "recover")} disabled={d().state === "working"}>
                Check again
              </button>
            </Show>
            <Show when={out().status === "unknown"}>
              <div class="reconcile" data-reconcile>
                <span>
                  Look on {nameOf(d().platform)} for "{c().title}". Is it there?
                </span>
                <button type="button" class="tbn ol" onClick={() => void s4.open(rowOf(d().platform)?.composer ?? "").catch(() => {})}>
                  Open {nameOf(d().platform)}
                </button>
                <button type="button" class="tbn ol" data-answer="present" onClick={() => void settle(d(), "present")} disabled={d().state === "working"}>
                  It is there
                </button>
                <button type="button" class="tbn ol" data-answer="absent" onClick={() => void settle(d(), "absent")} disabled={d().state === "working"}>
                  It is not there
                </button>
                <Show when={d().platform === "youtube" || d().platform === "instagram"}>
                  <button type="button" class="tbn" onClick={() => void settle(d(), "recover")} disabled={d().state === "working"}>
                    Try to finish the upload
                  </button>
                </Show>
                <button type="button" class="tbn" data-action="recheck" onClick={() => void settle(d(), "recheck")} disabled={d().state === "working"}>
                  Check the records again
                </button>
              </div>
            </Show>
            <Show when={out().status === "not_sent" || out().status === "not_posted"}>
              <button type="button" class="tbn ol" onClick={() => void reviewAll()}>
                Review again
              </button>
            </Show>
          </div>
        )}
      </Show>
    </div>
  );
}

function ExportCard(props: { d: Dest }) {
  const d = () => props.d;
  const row = () => rowOf(d().platform);
  return (
    <div class="pcard exp" data-platform={d().platform} data-state={d().exported ? "exported" : d().state}>
      <div class="pch">
        <b>{nameOf(d().platform)}</b>
        <span class="muted">· export, then post on {nameOf(d().platform)}'s own page</span>
      </div>
      <div class="pcb">
        <div class="pv" data-film={d().film}>
          <I n="video" s="s" />
          <b class="ell">{d().filmName}</b>
        </div>
        <div class="pd muted">{row()?.note}</div>
        <Show when={d().exported}>
          {(e) => (
            <div class="pv">
              <I n="folder" s="s" />
              <span class="mono ell" title={e().folder}>
                {e().folder}
              </span>
              <span class="faint">video.mp4 · caption.txt</span>
            </div>
          )}
        </Show>
      </div>
      <Show when={d().error}>{(e) => <Callout error={e()} />}</Show>
      <div class="pcf">
        <span class="grow" />
        <Show
          when={d().exported}
          fallback={
            <button type="button" class="pbn" data-action="export" disabled={d().state === "working"} onClick={() => void exportFor(d())}>
              <I n="download" s="s" />
              Export for {nameOf(d().platform)}
            </button>
          }
        >
          {(e) => (
            <>
              <button type="button" class="tbn ol" onClick={() => void s4.open(e().composer).catch(() => {})}>
                Open {nameOf(d().platform)}'s upload page
              </button>
            </>
          )}
        </Show>
      </div>
    </div>
  );
}

/**
 * Uploads the publishing records hold open, from any film and any earlier
 * session: each names its film and title, and is settled by the user's look
 * at the destination (or finished, or checked again). Until then that
 * account takes no new upload, so they are listed above the cards.
 */
function PendingList() {
  // A card on screen already shows its own open upload.
  const shown = () => new Set(pub.dests.map((d) => d.outcome?.intent_id).filter(Boolean));
  const list = () => pub.pending.filter((p) => !shown().has(p.intent_id));
  return (
    <Show when={list().length || pub.pendingError}>
      <div class="ppend" data-pending>
        <div class="pph">
          <b>Waiting for you</b>
          <span class="faint">Uploads whose end Reelwright could not confirm. Each account takes no new upload until its own is settled.</span>
        </div>
        <Show when={pub.pendingError}>{(e) => <Callout error={e()} />}</Show>
        <For each={list()}>
          {(p) => {
            const busy = () => busyIntent() === p.intent_id;
            const note = () => pendingSaid[p.intent_id];
            return (
              <div class="pcard" data-intent={p.intent_id} data-platform={p.platform} data-state="pending">
                <div class="pch">
                  <b>{nameOf(p.platform)}</b>
                  <span class="muted">· {p.account.display}</span>
                  <span class="grow" />
                  <Show when={p.approved_at}>
                    <span class="faint">started {new Date(p.approved_at!).toLocaleString("en-US", { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" })}</span>
                  </Show>
                </div>
                <div class="pcb">
                  <div class="pv" data-film={p.film ?? ""}>
                    <I n="video" s="s" />
                    <span class="ell" title={p.film ?? ""}>
                      <b>{p.film_name ?? "A film"}</b>
                    </span>
                  </div>
                  <Show when={p.title}>
                    <div class="pt">{p.title}</div>
                  </Show>
                </div>
                <Show when={note()?.error}>{(e) => <Callout error={e()} />}</Show>
                <div class="pco" data-outcome={p.status}>
                  <p>{note()?.said ?? p.said}</p>
                  <div class="reconcile">
                    <Show
                      when={p.status === "processing"}
                      fallback={
                        <>
                          <button type="button" class="tbn ol" onClick={() => void s4.open(rowOf(p.platform)?.composer ?? "").catch(() => {})}>
                            Open {nameOf(p.platform)}
                          </button>
                          <button type="button" class="tbn ol" data-answer="present" disabled={busy()} onClick={() => void settlePending(p, "present")}>
                            It is there
                          </button>
                          <button type="button" class="tbn ol" data-answer="absent" disabled={busy()} onClick={() => void settlePending(p, "absent")}>
                            It is not there
                          </button>
                          <Show when={p.phase === "resumable" || p.phase === "instagram_upload"}>
                            <button type="button" class="tbn" disabled={busy()} onClick={() => void settlePending(p, "recover")}>
                              Try to finish the upload
                            </button>
                          </Show>
                        </>
                      }
                    >
                      <button type="button" class="tbn ol" disabled={busy()} onClick={() => void settlePending(p, "recover")}>
                        Check again
                      </button>
                    </Show>
                  </div>
                </div>
              </div>
            );
          }}
        </For>
      </div>
    </Show>
  );
}

/** The Publish dock: destinations, the text, the platform's own choices, then a card per destination. */
export function PublishPanel() {
  const choose = (p: Platform) => setPub("selected", (s) => (s.includes(p) ? s.filter((x) => x !== p) : [...s, p]));
  const ready = () => !!film.path && !!film.media?.film && pub.selected.length > 0 && youtubeReady();
  if (!pub.loaded) void loadAccounts();
  else void loadPending();
  return (
    <div class="pubp">
      <PendingList />
      <Show when={film.path} fallback={<div class="dempty">Open a film to publish it.</div>}>
        <div class="pdests">
          <For each={pub.platforms.length ? pub.platforms : []}>
            {(r) => (
              <button type="button" class="pchip" classList={{ on: pub.selected.includes(r.platform) }} data-platform={r.platform} onClick={() => choose(r.platform)} title={r.note}>
                {r.name}
                <small>{r.route === "api" ? (accountOf(r.platform) ? "connected" : "not connected") : "export"}</small>
              </button>
            )}
          </For>
          <span class="grow" />
          <button type="button" class="tbn" onClick={() => setAccountsOpen(true)}>
            <I n="user" s="s" />
            Accounts
          </button>
        </div>
        <div class="pform">
          <input class="pubin" placeholder={`Title (${film.name})`} value={pub.title} onInput={(e) => setPub("title", e.currentTarget.value)} aria-label="Title" />
          <textarea class="pubin" rows={2} placeholder="Description" value={pub.caption} onInput={(e) => setPub("caption", e.currentTarget.value)} aria-label="Description" />
          <Show when={pub.selected.length}>
            <PostTextPanel selected={pub.selected} name={nameOf} />
          </Show>
          <Show when={pub.selected.includes("youtube")}>
            <div class="ytbox">
              <div class="yn">
                <span class="ynl">Who can see it on YouTube</span>
                <span class="seg">
                  <For each={["private", "unlisted", "public"] as Visibility[]}>
                    {(v) => (
                      <button type="button" classList={{ on: pub.ytVisibility === v }} onClick={() => setPub("ytVisibility", v)}>
                        {VIS[v]}
                      </button>
                    )}
                  </For>
                </span>
              </div>
              <YesNo name="kids" label="Made for kids?" hint="YouTube asks this of every video" value={pub.kids} set={(v) => setPub("kids", v)} />
              <YesNo name="synthetic" label="Altered or synthetic content?" hint="The narration is a synthetic voice" value={pub.synthetic} set={(v) => setPub("synthetic", v)} />
              <YesNo name="notify" label="Notify subscribers?" value={pub.notify} set={(v) => setPub("notify", v)} />
            </div>
          </Show>
          <Show when={pub.selected.includes("linkedin")}>
            <div class="yn">
              <span class="ynl">Who can see it on LinkedIn</span>
              <span class="seg">
                <For each={["public", "connections"] as Visibility[]}>
                  {(v) => (
                    <button type="button" classList={{ on: pub.liVisibility === v }} onClick={() => setPub("liVisibility", v)}>
                      {VIS[v]}
                    </button>
                  )}
                </For>
              </span>
            </div>
          </Show>
          <div class="prow">
            <span class="faint">
              {!film.media?.film ? "Make the film first: there is no film.mp4 to publish yet." : !youtubeReady() ? "Answer YouTube's three questions to continue." : "Review makes a card for each destination. Nothing is sent."}
            </span>
            <span class="grow" />
            <button type="button" class="pbn" data-action="review" disabled={!ready() || pub.reviewing} onClick={() => void reviewAll()}>
              {pub.reviewing ? "Making the cards…" : "Review"}
            </button>
          </div>
        </div>
        <div class="pcards">
          <For each={cardsNow()}>
            {(d) => (
              <Show
                when={d.kind === "review" && d.card}
                fallback={
                  <Show
                    when={d.kind === "export"}
                    fallback={
                      <div class="pcard" data-platform={d.platform} data-state="connect">
                        <div class="pch">
                          <b>{nameOf(d.platform)}</b>
                          <span class="muted">· not connected</span>
                        </div>
                        <Show when={d.error}>{(e) => <Callout error={e()} />}</Show>
                        <div class="pcf">
                          <span class="faint">Connect an account to publish here, or export instead.</span>
                          <span class="grow" />
                          <button type="button" class="tbn ol" onClick={() => setAccountsOpen(true)}>
                            Connect {nameOf(d.platform)}
                          </button>
                        </div>
                      </div>
                    }
                  >
                    <ExportCard d={d} />
                  </Show>
                }
              >
                <ReviewCard d={d} />
              </Show>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

/** Accounts (Tools > Accounts): one row per platform and connected account. */
export function AccountsDialog() {
  const [, setTick] = createSignal(0);
  void loadAccounts();
  return (
    <Modal
      title="Accounts"
      sub="where your films can be published"
      width={640}
      onClose={() => {
        if (pub.connecting) void s4.connectCancel();
        setAccountsOpen(false);
      }}
      foot={
        <>
          <span class="faint">Reelwright never sees your password. Sign-in tokens stay in Windows Credential Manager.</span>
          <span class="grow" />
          <button type="button" class="pbn big" onClick={() => setAccountsOpen(false)}>
            Done
          </button>
        </>
      }
    >
      <Show when={pub.error}>{(e) => <Callout error={e()} />}</Show>
      <div class="accl">
        <For each={pub.platforms}>
          {(r) => {
            const mine = () => pub.accounts.filter((a) => a.platform === r.platform);
            return (
              <div class="accr" data-platform={r.platform} data-route={r.route} data-awaiting={r.awaiting ? "" : undefined}>
                <div class="accn">
                  <b>{r.name}</b>
                  <small class="faint">{r.note}</small>
                </div>
                <div class="acca">
                  <For each={mine()}>
                    {(a) => (
                      <div class="acc1">
                        <span class="dot" classList={{ ok: a.availability === "available", wait: a.availability !== "available" }} />
                        <span>
                          <b>{a.display}</b> <span class="faint">· {a.health}</span>
                          <Show when={a.platform === "linkedin" || a.platform === "instagram"}>
                            <br />
                            <small class="faint">Sign-in expiry {new Date(a.expires_unix * 1000).toLocaleString()}</small>
                          </Show>
                        </span>
                        <button type="button" class="tbn pl" onClick={() => void disconnect(a).then(() => setTick((n) => n + 1))}>
                          Disconnect
                        </button>
                      </div>
                    )}
                  </For>
                  <Show
                    when={r.route === "api"}
                    fallback={<span class="faint">{r.awaiting ? "Guided export for now" : "Export only"}</span>}
                  >
                    <Show
                      when={pub.connecting === r.platform}
                      fallback={
                        <button type="button" class="tbn ol" data-action="connect" disabled={!!pub.connecting} onClick={() => void connect(r.platform)}>
                          {mine().length && (r.platform === "linkedin" || r.platform === "instagram") ? `Reconnect ${r.name}` : mine().length ? "Connect another" : `Connect ${r.name}`}
                        </button>
                      }
                    >
                      <span class="faint">
                        <I n="spin" s="s" /> Waiting for you on {r.name}'s sign-in page in your browser…
                      </span>
                      <button type="button" class="tbn pl" onClick={() => void s4.connectCancel()}>
                        Cancel
                      </button>
                    </Show>
                  </Show>
                </div>
                <Show when={pub.connectError[r.platform]}>{(e) => <Callout error={e()} tone="" />}</Show>
              </div>
            );
          }}
        </For>
      </div>
      <p class="faint">Uploads follow each platform's rules and may need you for codes or checks. Nothing posts until you press Publish on its review card.</p>
    </Modal>
  );
}

export const AccountsHost = () => (
  <Show when={accountsOpen()}>
    <AccountsDialog />
  </Show>
);
