// The Socials view's state: each platform's guides (read from kb/socials at
// run time) and its status. The status is worked out from the publishing
// store Publish already reads (studio/Publish.tsx `pub`: the platform routes
// and the connected accounts), so the two can never disagree.
import { createStore } from "solid-js/store";
import { asError, type BridgeError } from "../bridge";
import { inTauri, isPreview } from "../engine";
import type { AccountView, PlatformRow } from "../engine/slice4";
import { setupTools, socials, type Check, type Guide, type Handoff, type SecretAsk, type Social, type Stored } from "../engine/socials";
import { loadAccounts, pub } from "../studio/Publish";
import type { SocialsTab } from "./socialsNav";
import { ui } from "./ui";

export const SOCIAL_NAMES: Record<Social, string> = { youtube: "YouTube", linkedin: "LinkedIn", instagram: "Instagram", tiktok: "TikTok" };

interface GuideState {
  guides: Partial<Record<Social, Guide>>;
  errors: Partial<Record<Social, BridgeError>>;
}
export const [guideState, setGuideState] = createStore<GuideState>({ guides: {}, errors: {} });

/** Read a platform's guides again (they are files on disk; a newer copy shows without a restart). */
export async function loadGuide(p: Social) {
  // The browser preview answers socials_guide with ?socialguide=1 (preview/install.ts); without it, nothing.
  if (!inTauri() && !isPreview()) return;
  try {
    const g = await socials.guide(p);
    setGuideState("guides", p, g);
    setGuideState("errors", p, undefined);
  } catch (e) {
    setGuideState("errors", p, asError(e));
  }
}

export async function tick(p: Social, step: string, state: Check["state"]) {
  // Shown at once; the file follows.
  setGuideState("guides", p, "checks", step, { state, note: "", at_ms: Date.now() });
  try {
    await socials.check(p, step, state);
  } finally {
    void loadGuide(p);
  }
}

export type SocialState = "connected" | "needs" | "not_set_up" | "export";
export interface SocialStatus {
  state: SocialState;
  /** The words on the platform's row. */
  label: string;
  /** One plain line under it. */
  line: string;
  row: PlatformRow | undefined;
  accounts: AccountView[];
  /** The account Publish posts through (the available one first). */
  account: AccountView | undefined;
  /** Direct posting is possible for this user (an API route in this copy). */
  direct: boolean;
}

/** When a sign-in runs out, in plain words; nothing for short-lived tokens that renew on their own. */
export function expiryText(a: AccountView): string {
  const left = a.expires_unix - Date.now() / 1000;
  if (!a.expires_unix || left < 86_400) return "";
  return `sign-in good until ${new Date(a.expires_unix * 1000).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" })}`;
}

/** A platform's status, from the same rows and accounts Publish uses. */
export function statusOf(p: Social): SocialStatus {
  const row = pub.platforms.find((r) => r.platform === p);
  const accounts = pub.accounts.filter((a) => a.platform === p);
  const account = accounts.find((a) => a.availability === "available") ?? accounts[0];
  const direct = row?.route === "api";
  const base = { row, accounts, account, direct };
  if (!direct) {
    return {
      ...base,
      state: "export",
      label: "Export only",
      line: row?.awaiting ? "Waiting on the platform to approve Reelwright. Export and post by hand for now." : "Reelwright prepares the video and text; you post it on the platform's own page.",
    };
  }
  if (account?.availability === "available") {
    const exp = expiryText(account);
    return { ...base, state: "connected", label: "Connected", line: [account.display, exp].filter(Boolean).join(" · ") };
  }
  if (account) return { ...base, state: "needs", label: "Needs action", line: account.health };
  return { ...base, state: "not_set_up", label: "Not set up", line: "Connect an account to post here directly." };
}

/** The tab a platform opens on: Do it myself without direct posting; otherwise Guided setup. */
export function defaultTab(p: Social): SocialsTab {
  return statusOf(p).direct ? "guided" : "manual";
}

/* ------------------------------------------------------------ setup tools: "Your turn" cards, the masked dialog, stored items */

interface ToolState {
  /** "Your turn" cards raised by setup chats, oldest first. */
  cards: Handoff[];
  /** The masked dialog a setup chat asked for (one at a time). */
  asks: SecretAsk[];
  stored: Stored[];
}
export const [tools, setTools] = createStore<ToolState>({ cards: [], asks: [], stored: [] });

export async function loadStored() {
  if (!inTauri()) return;
  try {
    setTools("stored", await setupTools.stored());
  } catch {
    // The list stays as it was.
  }
}
export async function deleteStored(target: string) {
  await setupTools.deleteStored(target);
  await loadStored();
}
/** Done (true) or Cancel on a "Your turn" card. */
export async function answerCard(card: Handoff, done: boolean) {
  setTools("cards", (l) => l.filter((c) => c.id !== card.id));
  if (card.wait) await setupTools.answer(card.id, done).catch(() => false);
}
/** The masked dialog's Store: the value goes to the waiting tool and is not kept here. */
export async function submitSecret(ask: SecretAsk, value: string) {
  setTools("asks", (l) => l.filter((a) => a.id !== ask.id));
  await setupTools.submitSecret(ask.id, value).catch(() => false);
}
export async function cancelSecret(ask: SecretAsk) {
  setTools("asks", (l) => l.filter((a) => a.id !== ask.id));
  await setupTools.cancelSecret(ask.id).catch(() => false);
}

if (inTauri())
  void import("@tauri-apps/api/event").then(async ({ listen }) => {
    const { tell } = await import("../shell/actions");
    const needYou = (p: Social | null) => {
      if (ui.view !== "socials") tell(`A setup chat needs you${p ? ` for ${SOCIAL_NAMES[p]}` : ""}: open Socials (View > Socials).`);
    };
    await listen<Handoff>("setup-handoff", ({ payload }) => {
      setTools("cards", (l) => [...l, payload]);
      needYou(payload.platform);
    });
    await listen<SecretAsk>("setup-secret", ({ payload }) => {
      setTools("asks", (l) => [...l, payload]);
      needYou(payload.platform);
    });
    // The message ended: the cards and dialogs it was waiting on close.
    await listen<{ chat: string }>("setup-cancel", ({ payload }) => {
      setTools("cards", (l) => l.filter((c) => c.chat !== payload.chat || !c.wait));
      setTools("asks", (l) => l.filter((a) => a.chat !== payload.chat));
    });
    await listen<Stored>("setup-stored", () => void loadStored());
    await listen<{ platform: Social }>("setup-checklist", ({ payload }) => void loadGuide(payload.platform));
    await listen<{ platform: Social }>("setup-accounts", () => void loadAccounts());
  });
