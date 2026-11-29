// Where the Socials view is: its platform and tab. Every Connect, Fix or
// account link in the app opens the view through openSocials, so no other
// screen keeps an account dialog of its own.
import { createStore } from "solid-js/store";
import type { Social } from "../engine/socials";
import { setUi } from "./ui";

/** The three tabs every platform has, in every state (owner, 2026-11-29). */
export type SocialsTab = "manual" | "explainer" | "guided";

interface Nav {
  platform: Social;
  /** Null: the platform's default (Do it myself when it has no direct posting, else Guided setup). */
  tab: SocialsTab | null;
}
export const [socialsNav, setSocialsNav] = createStore<Nav>({ platform: "youtube", tab: null });

const SOCIAL = new Set(["youtube", "linkedin", "instagram", "tiktok"]);

/** Open the Socials view, on a platform and tab when given. */
export function openSocials(platform?: string, tab?: SocialsTab) {
  if (platform && SOCIAL.has(platform)) setSocialsNav({ platform: platform as Social, tab: tab ?? null });
  else if (tab) setSocialsNav("tab", tab);
  setUi("view", "socials");
}
