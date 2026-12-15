// The Socials view (docs/SOCIAL-SETUP.md §2): a two-pane workspace like the
// Studio docks, no navigation sidebar. Left: the platforms and the selected
// platform's account (Connect, Disconnect). Right: three tabs that every
// platform has in every state: Do it myself (manual.md), Why it works this way
// (explainer.md) and Guided setup (the playbook's checklist and a setup chat).
//
// Accounts come from the publishing store Publish reads (studio/Publish.tsx);
// Connect and Disconnect are the publishing commands. The guides are read from
// kb/socials at run time; a missing one says so.
import { createEffect, createSignal, For, Match, on, onMount, Show, Switch, type JSX } from "solid-js";
import { s4 } from "../engine/slice4";
import { SOCIALS, type Social, type Step } from "../engine/socials";
import { connect, disconnect, loadAccounts, pub } from "../studio/Publish";
import { answerCard, cancelSecret, defaultTab, deleteStored, expiryText, guideState, loadGuide, loadStored, SOCIAL_NAMES, statusOf, submitSecret, tick, tools } from "../state/socials";
import { Modal } from "../shell/dialogs";
import { setSocialsNav, socialsNav, type SocialsTab } from "../state/socialsNav";
import Markdown, { MarkdownLine } from "../ui/Markdown";
import SetupChat from "./SetupChat";
import { I } from "../ui/icons";

const TABS: { id: SocialsTab; label: string; tip: string }[] = [
  { id: "manual", label: "Do it myself", tip: "Read the steps for posting a film by hand, written out in full" },
  { id: "explainer", label: "Why it works this way", tip: "Read why posting here is set up the way it is, and what each part is for" },
  { id: "guided", label: "Guided setup", tip: "Show the checklist and a chat that walks you through the setup one step at a time" },
];
const WHO: Record<string, string> = { agent: "AI", you: "You", app: "App" };
const WHO_HINT: Record<string, string> = { agent: "Claude or Codex does this step", you: "Only you can do this step (a password, a code, a decision)", app: "Reelwright does this itself" };

/** The tab shown now: the user's pick, or the platform's default. */
const tab = (): SocialsTab => socialsNav.tab ?? defaultTab(socialsNav.platform);

function Callout(props: { title: string; detail: string; fix?: string; tone?: "err" | "" }) {
  return (
    <div class={`callout ${props.tone ?? "err"}`} role="alert">
      <I n="alert" s="s" />
      <span>
        <b>{props.title}.</b> {props.detail} <span class="muted">{props.fix}</span>
      </span>
    </div>
  );
}

function PlatformList() {
  return (
    <div class="socl" role="listbox" aria-label="Platforms">
      <For each={[...SOCIALS]}>
        {(p) => {
          const st = () => statusOf(p);
          return (
            <button
              type="button"
              role="option"
              class="socr"
              classList={{ on: socialsNav.platform === p }}
              aria-selected={socialsNav.platform === p}
              data-platform={p}
              data-state={st().state}
              title={socialsNav.platform === p ? `${SOCIAL_NAMES[p]}'s account and guides are shown now` : `Show ${SOCIAL_NAMES[p]}'s account and its setup guides`}
              onClick={() => setSocialsNav({ platform: p, tab: null })}
            >
              <span class="sdot" data-state={st().state} />
              <span class="socn">
                <b>{SOCIAL_NAMES[p]}</b>
                <small class="faint ell">{st().line}</small>
              </span>
              <span class="socs">{st().label}</span>
            </button>
          );
        }}
      </For>
    </div>
  );
}

/** The selected platform's account: who is connected, Connect, Disconnect. */
function AccountPane(props: { p: Social }) {
  const st = () => statusOf(props.p);
  const name = () => SOCIAL_NAMES[props.p];
  const said = () => pub.connectError[props.p];
  const [done, setDone] = createSignal<{ p: Social; text: string } | null>(null);
  return (
    <div class="socacc" data-platform={props.p}>
      <div class="dh">
        <span>{name()}</span>
        <span class="sub">{st().label}</span>
      </div>
      <div class="socab">
        <Show when={pub.error}>{(e) => <Callout title={e().title} detail={e().detail} fix={e().fix} />}</Show>
        <For each={st().accounts}>
          {(a) => (
            <div class="soca1">
              <span class="dot" classList={{ ok: a.availability === "available" }} />
              <span class="grow">
                <b>{a.display}</b>
                <br />
                <small class="faint">
                  {a.health}
                  {expiryText(a) ? ` · ${expiryText(a)}` : ""}
                </small>
              </span>
              <button
                type="button"
                class="tbn pl"
                data-action="disconnect"
                title={`Stop posting as ${a.display} and remove its sign-in tokens from this PC`}
                onClick={() =>
                  void disconnect(a).then(() => {
                    setDone({ p: props.p, text: `${a.display} is disconnected from ${name()}. Its sign-in tokens were removed from Windows Credential Manager.` });
                    void loadAccounts();
                  })
                }
              >
                Disconnect
              </button>
            </div>
          )}
        </For>
        <Show
          when={st().direct}
          fallback={
            <p class="faint">
              {st().row?.note ?? "Direct posting isn't available for this platform yet."}
            </p>
          }
        >
          <Show
            when={pub.connecting === props.p}
            fallback={
              <button
                type="button"
                class="pbn"
                data-action="connect"
                disabled={!!pub.connecting}
                title={st().state === "needs" ? `Sign in to ${name()} again in your browser, so Reelwright can post there` : st().accounts.length ? `Sign in to one more ${name()} account in your browser` : `Open ${name()}'s sign-in page in your browser, so Reelwright can post your films there`}
                onClick={() => void connect(props.p).then(() => loadAccounts())}>
                {st().state === "needs" ? `Reconnect ${name()}` : st().accounts.length ? "Connect another account" : `Connect ${name()}`}
              </button>
            }
          >
            <span class="faint">
              <I n="spin" s="s" /> Waiting for you on {name()}'s sign-in page in your browser…
            </span>
            <button type="button" class="tbn pl" title="Stop waiting for the sign-in: no account is connected" onClick={() => void s4.connectCancel()}>
              Cancel
            </button>
          </Show>
        </Show>
        <Show when={said()}>{(e) => <Callout title={e().title} detail={e().detail} fix={e().fix} tone="" />}</Show>
        <Show when={done()?.p === props.p}>
          <p class="socsaid" role="status">{done()!.text}</p>
        </Show>
        <StoredList p={props.p} />
        <p class="faint small">Reelwright never sees your password. Sign-in tokens stay in Windows Credential Manager on this PC.</p>
      </div>
    </div>
  );
}

function Checklist(props: { p: Social }) {
  const g = () => guideState.guides[props.p];
  const state = (s: Step) => g()?.checks[s.id]?.state ?? "todo";
  const next = (s: Step) => (state(s) === "done" ? "todo" : "done");
  return (
    <div class="sockl" data-platform={props.p}>
      <div class="sockh">
        <b>Checklist: {SOCIAL_NAMES[props.p]}</b>
        <Show when={g()?.verified_at}>
          <small class="faint">Knowledge verified {g()!.verified_at}</small>
        </Show>
      </div>
      <Show when={g()?.stale && g()?.playbook}>
        <p class="sockw">Instructions may be out of date. Check the platform's own pages too.</p>
      </Show>
      <Show
        when={g()?.steps.length}
        fallback={
          <Show when={g()?.playbook} fallback={<p class="dempty">No guide yet.</p>}>
            <Markdown text={g()!.playbook!} />
          </Show>
        }
      >
        <ol class="socst">
          <For each={g()!.steps}>
            {(s) => (
              <li data-step={s.id} data-state={state(s)}>
                <button type="button" class="sckb" title={state(s) === "done" ? "Mark as not done" : "Mark as done"} aria-pressed={state(s) === "done"} onClick={() => void tick(props.p, s.id, next(s))}>
                  <I n={state(s) === "done" ? "check" : state(s) === "blocked" ? "alert" : state(s) === "doing" ? "spin" : "minus"} s="xs" />
                </button>
                <span class="grow" data-step-text>
                  <MarkdownLine text={s.text} />
                  <Show when={g()?.checks[s.id]?.note}>
                    <small class="faint"> · {g()!.checks[s.id].note}</small>
                  </Show>
                </span>
                <Show when={s.who}>
                  <span class="scwho" data-who={s.who!} title={WHO_HINT[s.who!]}>
                    {WHO[s.who!]}
                  </span>
                </Show>
              </li>
            )}
          </For>
        </ol>
      </Show>
    </div>
  );
}

/** A guide file rendered with the app's markdown, or "Guide coming soon". */
function GuideText(props: { text: string | null | undefined; lead?: JSX.Element }) {
  return (
    <div class="socdoc">
      {props.lead}
      <Show when={props.text} fallback={<p class="dempty">Guide coming soon.</p>}>
        <Markdown text={props.text!} />
      </Show>
    </div>
  );
}

function Tabs(props: { p: Social }) {
  const g = () => guideState.guides[props.p];
  const st = () => statusOf(props.p);
  return (
    <div class="surf dock grow socright">
      <div class="dh">
        <For each={TABS}>
          {(t) => (
            <button type="button" class="t" classList={{ on: tab() === t.id }} data-tab={t.id} title={t.tip} onClick={() => setSocialsNav("tab", t.id)}>
              {t.label}
            </button>
          )}
        </For>
        <span class="grow" />
        <button type="button" class="ib" title="Read the guides again" aria-label="Read the guides again" onClick={() => void loadGuide(props.p)}>
          <I n="refresh" s="s" />
        </button>
      </div>
      <Show when={guideState.errors[props.p]}>{(e) => <Callout title={e().title} detail={e().detail} fix={e().fix} />}</Show>
      <YourTurn />
      <Switch>
        <Match when={tab() === "manual"}>
          <GuideText
            text={g()?.manual}
            lead={
              <Show
                when={st().direct}
                fallback={<p class="soclead">Direct posting isn't available for this platform yet. Here's how to post your export by hand.</p>}
              >
                <p class="soclead">Here's exactly what Reelwright does, step by step, so you can do it yourself any time.</p>
              </Show>
            }
          />
        </Match>
        <Match when={tab() === "explainer"}>
          <GuideText text={g()?.explainer} />
        </Match>
        <Match when={tab() === "guided"}>
          <div class="socguided">
            <div class="socgl">
              <Show when={st().direct}>
                <p class="soclead">
                  Prefer to do it yourself?{" "}
                  <button type="button" class="lnk" data-action="manual" title="Go to the Do it myself tab, where every step is written out" onClick={() => setSocialsNav("tab", "manual")}>
                    Here's exactly what Reelwright does, step by step.
                  </button>
                </p>
              </Show>
              <Checklist p={props.p} />
            </div>
            <div class="socgc">
              <SetupChat platform={props.p} />
            </div>
          </div>
        </Match>
      </Switch>
    </div>
  );
}

/** Items setup chats stored in Credential Manager for this platform: names and dates, with Delete. */
function StoredList(props: { p: Social }) {
  const mine = () => tools.stored.filter((s) => s.platform === props.p);
  const [error, setError] = createSignal("");
  return (
    <Show when={mine().length}>
      <div class="socstored">
        <b>Stored on this PC</b>
        <For each={mine()}>
          {(s) => (
            <div class="socsi" data-target={s.target}>
              <I n="lock" s="s" />
              <span class="grow">
                {s.kind.replace(/_/g, " ")}
                <Show when={s.public_id}>
                  <small class="faint"> · app {s.public_id}</small>
                </Show>
                <br />
                <small class="faint ell" title={s.target}>
                  {s.target} · {new Date(s.stored_ms).toLocaleDateString()}
                </small>
              </span>
              <button type="button" class="tbn pl" title="Remove this item from Windows Credential Manager on this PC" onClick={() => void deleteStored(s.target).then(() => setError("")).catch((e: { title?: string; detail?: string }) => setError(e.detail ?? e.title ?? "It could not be deleted."))}>
                Delete
              </button>
            </div>
          )}
        </For>
        <Show when={error()}>
          <p class="faint">{error()}</p>
        </Show>
      </div>
    </Show>
  );
}

/** "Your turn" cards a setup chat raised: exactly what to do and where, with one Done button. Never a secret.
 *  Confirm cards are Reelwright's own (Connect, replacing a stored item): nothing happens until the user confirms. */
function YourTurn() {
  return (
    <Show when={tools.cards.length}>
      <div class="socturns">
        <For each={tools.cards}>
          {(c) => (
            <div class="socturn" data-card={c.id} role="alert">
              <div class="sth">
                <I n={c.confirm ? "shield" : "user"} s="s" />
                <b>{c.confirm ? "Confirm" : "Your turn"}</b>
                <Show when={c.platform}>
                  <span class="faint">· {SOCIAL_NAMES[c.platform!]}</span>
                </Show>
                <Show when={c.step}>
                  <span class="faint">· step {c.step}</span>
                </Show>
              </div>
              <p>{c.instructions}</p>
              <div class="stf">
                <span class="faint">{c.confirm ? `Nothing happens until you press ${c.confirm}.` : "Reelwright can't see what you type on the site."}</span>
                <span class="grow" />
                <Show when={c.wait}>
                  <button type="button" class="tbn pl" title="Close this card and tell the setup chat it was not done" onClick={() => void answerCard(c, false)}>
                    Cancel
                  </button>
                </Show>
                <button type="button" class="pbn" data-action="done" title={c.confirm ? "Go ahead with what this card says" : "Tell the setup chat you have done this, so it can go on"} onClick={() => void answerCard(c, true)}>
                  {c.confirm ?? "Done"}
                </button>
              </div>
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}

/**
 * The app's own masked dialog for a setup chat's secret_prompt: the value goes to Windows
 * Credential Manager through the waiting tool. The chat is told only that it was stored.
 * Mounted at the window's top level, so it shows over any view.
 */
export function SecretDialogHost() {
  const ask = () => tools.asks[0];
  let field: HTMLInputElement | undefined;
  const store = () => {
    const a = ask();
    if (!a || !field?.value) return;
    const value = field.value;
    field.value = "";
    void submitSecret(a, value);
  };
  return (
    <Show when={ask()} keyed>
      {(a) => (
        <Modal
          title="Keep a secret on this PC"
          sub={SOCIAL_NAMES[a.platform]}
          width={460}
          onClose={() => void cancelSecret(a)}
          foot={
            <>
              <span class="faint">Stored in Windows Credential Manager. Claude and Codex never see it.</span>
              <span class="grow" />
              <button type="button" class="tbn pl" title="Close this without storing anything" onClick={() => void cancelSecret(a)}>
                Cancel
              </button>
              <button type="button" class="pbn" data-action="store" title="Keep what you typed in Windows Credential Manager on this PC" onClick={store}>
                Store
              </button>
            </>
          }
        >
          <p>{a.purpose}</p>
          <input
            ref={(el) => {
              field = el;
              queueMicrotask(() => el.focus());
            }}
            class="pubin"
            type="password"
            autocomplete="new-password"
            spellcheck={false}
            aria-label={a.kind.replace(/_/g, " ")}
            placeholder={a.kind.replace(/_/g, " ")}
            onKeyDown={(e) => e.key === "Enter" && store()}
          />
        </Modal>
      )}
    </Show>
  );
}

export default function Socials() {
  onMount(() => {
    void loadAccounts();
    void loadStored();
  });
  createEffect(on(() => socialsNav.platform, (p) => void loadGuide(p)));
  return (
    <div class="socials">
      <div class="surf dock socleft">
        <div class="dh">
          <span>Platforms</span>
          <span class="grow" />
          <button type="button" class="ib" title="Check the accounts again" aria-label="Check the accounts again" onClick={() => void loadAccounts()}>
            <I n="refresh" s="s" />
          </button>
        </div>
        <PlatformList />
        <AccountPane p={socialsNav.platform} />
      </div>
      <Tabs p={socialsNav.platform} />
    </div>
  );
}
