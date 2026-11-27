import { type JSX, Show } from "solid-js";
import type { BridgeError } from "../bridge";

/** Line icons, drawn in the current text color. Each entry is a function,
 *  because in Solid a JSX element is a real DOM node and one node can only be
 *  in one place: a shared element would move to whichever icon used it last. */
const PATHS: Record<string, () => JSX.Element> = {
  home: () => <path d="M4 11.5 12 5l8 6.5V19a1 1 0 0 1-1 1h-4.5v-5h-5v5H5a1 1 0 0 1-1-1Z" />,
  projects: () => (
    <>
      <rect x="3.5" y="5" width="17" height="14" rx="2.5" />
      <path d="M3.5 9.5h17M8 5v4.5M16 5v4.5" />
    </>
  ),
  library: () => (
    <>
      <path d="M5 4.5v15M9.5 4.5v15" />
      <path d="m13.5 6 4-1.2 3 13.4-4 1.2Z" />
    </>
  ),
  publish: () => (
    <>
      <path d="M12 15.5V4.5M7.5 9 12 4.5 16.5 9" />
      <path d="M5 14.5v3a2.5 2.5 0 0 0 2.5 2.5h9a2.5 2.5 0 0 0 2.5-2.5v-3" />
    </>
  ),
  machines: () => (
    <>
      <rect x="3.5" y="4.5" width="17" height="6" rx="1.8" />
      <rect x="3.5" y="13.5" width="17" height="6" rx="1.8" />
      <path d="M7 7.5h.01M7 16.5h.01M11 7.5h6M11 16.5h6" />
    </>
  ),
  settings: () => (
    <>
      <path d="M5 7h9M18 7h1M5 12h3M12 12h7M5 17h11M20 17h-1" />
      <circle cx="16" cy="7" r="2" />
      <circle cx="10" cy="12" r="2" />
      <circle cx="18" cy="17" r="2" />
    </>
  ),
  plus: () => <path d="M12 5v14M5 12h14" />,
  close: () => <path d="M6 6l12 12M18 6 6 18" />,
  check: () => <path d="m5 12.5 4.5 4.5L19 7.5" />,
  alert: () => (
    <>
      <path d="M12 4 3.5 19h17Z" />
      <path d="M12 10v4.5M12 17h.01" />
    </>
  ),
  computer: () => (
    <>
      <rect x="4" y="5" width="16" height="10.5" rx="1.8" />
      <path d="M2.5 19h19" />
    </>
  ),
  chip: () => (
    <>
      <rect x="7" y="7" width="10" height="10" rx="1.5" />
      <path d="M10 3.5V7M14 3.5V7M10 17v3.5M14 17v3.5M3.5 10H7M3.5 14H7M17 10h3.5M17 14h3.5" />
    </>
  ),
  shield: () => (
    <>
      <path d="M12 3.5 5 6.2v5.3c0 4.2 2.9 7.3 7 9 4.1-1.7 7-4.8 7-9V6.2Z" />
      <path d="m9 12 2.2 2.2L15 10.2" />
    </>
  ),
  play: () => <path d="M8 5.5v13l10.5-6.5Z" />,
};

export function Icon(props: { name: keyof typeof PATHS | string; class?: string }) {
  return (
    <svg
      class={`icon ${props.class ?? ""}`}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.7"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {PATHS[props.name]?.()}
    </svg>
  );
}

/** An error as a card: what happened, why, and the one thing to do next. */
export function ErrorCard(props: { error: BridgeError; onDismiss?: () => void; children?: JSX.Element }) {
  return (
    <div class="error-card" role="alert" data-kind={props.error.kind}>
      <Icon name="alert" class="error-icon" />
      <div class="error-body">
        <strong>{props.error.title}</strong>
        <p>{props.error.detail}</p>
        <p class="error-fix">
          <span>What to do</span>
          {props.error.fix}
        </p>
        {props.children}
      </div>
      <Show when={props.onDismiss}>
        <button class="icon-button" type="button" aria-label="Dismiss" onClick={() => props.onDismiss?.()}>
          <Icon name="close" />
        </button>
      </Show>
    </div>
  );
}

/** A horizontal meter. The width is set through the style object, which the
 *  app's content security policy allows (inline style attributes are not). */
export function Meter(props: { value: number; max: number; label: string; tone?: "accent" | "ok" | "warning" }) {
  const percent = () => (props.max > 0 ? Math.min(100, Math.max(0, (props.value / props.max) * 100)) : 0);
  return (
    <div class="meter" role="img" aria-label={props.label} data-tone={props.tone ?? "accent"}>
      <span style={{ width: `${percent()}%` }} />
    </div>
  );
}

export function EmptyState(props: { icon: string; title: string; children: JSX.Element }) {
  return (
    <div class="empty-state">
      <span class="empty-mark">
        <Icon name={props.icon} />
      </span>
      <h2>{props.title}</h2>
      <div class="empty-text">{props.children}</div>
    </div>
  );
}
