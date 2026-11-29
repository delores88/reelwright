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
import { defaultTab, expiryText, guideState, loadGuide, SOCIAL_NAMES, statusOf, tick } from "../state/socials";
import { setSocialsNav, socialsNav, type SocialsTab } from "../state/socialsNav";
import Markdown from "../ui/Markdown";
import { I } from "../ui/icons";

const TABS: { id: SocialsTab; label: string }[] = [
  { id: "manual", label: "Do it myself" },
  { id: "explainer", label: "Why it works this way" },
  { id: "guided", label: "Guided setup" },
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
              <button type="button" class="pbn" data-action="connect" disabled={!!pub.connecting} onClick={() => void connect(props.p).then(() => loadAccounts())}>
                {st().state === "needs" ? `Reconnect ${name()}` : st().accounts.length ? "Connect another account" : `Connect ${name()}`}
              </button>
            }
          >
            <span class="faint">
              <I n="spin" s="s" /> Waiting for you on {name()}'s sign-in page in your browser…
            </span>
            <button type="button" class="tbn pl" onClick={() => void s4.connectCancel()}>
              Cancel
            </button>
          </Show>
        </Show>
        <Show when={said()}>{(e) => <Callout title={e().title} detail={e().detail} fix={e().fix} tone="" />}</Show>
        <Show when={done()?.p === props.p}>
          <p class="socsaid" role="status">{done()!.text}</p>
        </Show>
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
                <span class="grow">
                  {s.text}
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

/** Set by the setup-chat build (state/setup.ts); the Guided setup tab shows it beside the checklist. */
export const slots: { chat: (() => JSX.Element) | null; cards: (() => JSX.Element) | null } = { chat: null, cards: null };

function Tabs(props: { p: Social }) {
  const g = () => guideState.guides[props.p];
  const st = () => statusOf(props.p);
  return (
    <div class="surf dock grow socright">
      <div class="dh">
        <For each={TABS}>
          {(t) => (
            <button type="button" class="t" classList={{ on: tab() === t.id }} data-tab={t.id} onClick={() => setSocialsNav("tab", t.id)}>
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
      {slots.cards?.()}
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
                  <button type="button" class="lnk" data-action="manual" onClick={() => setSocialsNav("tab", "manual")}>
                    Here's exactly what Reelwright does, step by step.
                  </button>
                </p>
              </Show>
              <Checklist p={props.p} />
            </div>
            <Show when={slots.chat}>{(c) => <div class="socgc">{c()()}</div>}</Show>
          </div>
        </Match>
      </Switch>
    </div>
  );
}

export default function Socials() {
  onMount(() => void loadAccounts());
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
