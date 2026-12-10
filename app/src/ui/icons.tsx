// The interface's line icons: the same paths the approved mockups use
// (app/design/src/parts.mjs, build-obs2.mjs and obs2-library-pages.mjs), so
// the app and the mockups draw identical icons. Each is a 24 x 24 path drawn
// in the current text colour; the markup is fixed text from this file.
import type { JSX } from "solid-js";

const P: Record<string, string> = {
  home: '<path d="M3.5 10.5 12 3.5l8.5 7V20a.8.8 0 0 1-.8.8H15v-6H9v6H4.3a.8.8 0 0 1-.8-.8z"/>',
  studio: '<path d="M4 11h16v8.2a.8.8 0 0 1-.8.8H4.8a.8.8 0 0 1-.8-.8z"/><path d="m4 11-.9-3.3a.9.9 0 0 1 .6-1.1l13.7-3.7a.9.9 0 0 1 1.1.6l.9 3.3z"/><path d="m8.2 5.6 2.4 3.6M13.2 4.2l2.4 3.6"/>',
  library: '<rect x="4" y="4" width="4.2" height="16" rx="1"/><rect x="10" y="4" width="4.2" height="16" rx="1"/><path d="m16.6 7 3.4 12.4"/>',
  download: '<path d="M12 4v11.5M7.5 11 12 15.5l4.5-4.5M5 15v3.2A1.8 1.8 0 0 0 6.8 20h10.4a1.8 1.8 0 0 0 1.8-1.8V15"/>',
  publish: '<path d="M12 15.5V4M7.5 8.5 12 4l4.5 4.5M5 15v3.2A1.8 1.8 0 0 0 6.8 20h10.4a1.8 1.8 0 0 0 1.8-1.8V15"/>',
  machines: '<rect x="2.8" y="4.5" width="13" height="9" rx="1.4"/><path d="M6.5 17.5h5.5M9.3 13.5v4"/><rect x="17.2" y="8.5" width="4.3" height="11.5" rx="1"/><path d="M19.3 11.3h.1"/>',
  jobs: '<path d="M8 6h12M8 12h12M8 18h8"/><path d="m3.2 5.5 1 1 1.8-2M3.2 11.5l1 1 1.8-2"/><circle cx="4.4" cy="18" r="1.2"/>',
  settings: '<path d="M4 7h9M18 7h2M4 17h2M11 17h9"/><circle cx="15.5" cy="7" r="2.2"/><circle cx="8.5" cy="17" r="2.2"/>',
  search: '<circle cx="11" cy="11" r="6.3"/><path d="m15.8 15.8 4.4 4.4"/>',
  sun: '<circle cx="12" cy="12" r="3.8"/><path d="M12 2.8v2M12 19.2v2M2.8 12h2M19.2 12h2M5.5 5.5l1.4 1.4M17.1 17.1l1.4 1.4M5.5 18.5l1.4-1.4M17.1 6.9l1.4-1.4"/>',
  moon: '<path d="M19.8 14.2A8.3 8.3 0 1 1 9.8 4.2a6.8 6.8 0 0 0 10 10z"/>',
  cl: '<path d="m14.5 6-6 6 6 6"/>',
  cr: '<path d="m9.5 6 6 6-6 6"/>',
  cd: '<path d="m6 9.5 6 6 6-6"/>',
  cu: '<path d="m6 14.5 6-6 6 6"/>',
  play: '<path d="M7.5 4.8v14.4L19 12z" fill="currentColor"/>',
  pause: '<rect x="6.5" y="5" width="3.6" height="14" rx=".8" fill="currentColor"/><rect x="13.9" y="5" width="3.6" height="14" rx=".8" fill="currentColor"/>',
  first: '<path d="M18.5 5.5v13L9 12z" fill="currentColor"/><path d="M6 5.5v13"/>',
  last: '<path d="M5.5 5.5v13L15 12z" fill="currentColor"/><path d="M18 5.5v13"/>',
  prevf: '<path d="m13.5 7-5 5 5 5"/><path d="M17 7v10"/>',
  nextf: '<path d="m10.5 7 5 5-5 5"/><path d="M7 7v10"/>',
  vol: '<path d="M4 9.5v5h3.4L12 18V6L7.4 9.5z"/><path d="M15.3 9.2a4 4 0 0 1 0 5.6M17.8 6.7a7.5 7.5 0 0 1 0 10.6"/>',
  mute: '<path d="M4 9.5v5h3.4L12 18V6L7.4 9.5z"/><path d="m16 9.5 5 5M21 9.5l-5 5"/>',
  full: '<path d="M4 9V4.5h4.5M20 9V4.5h-4.5M4 15v4.5h4.5M20 15v4.5h-4.5"/>',
  unfull: '<path d="M8.5 4v4.5H4M15.5 4v4.5H20M8.5 20v-4.5H4M15.5 20v-4.5H20"/>',
  loop: '<path d="M17 3.5 20 6.5l-3 3"/><path d="M4 11.5V10a3.5 3.5 0 0 1 3.5-3.5H20M7 20.5l-3-3 3-3"/><path d="M20 12.5V14a3.5 3.5 0 0 1-3.5 3.5H4"/>',
  mic: '<rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0 0 13 0M12 17.5V21"/>',
  mic2: '<rect x="9" y="3.5" width="6" height="11" rx="3"/><path d="M5.5 11.5a6.5 6.5 0 0 0 13 0M12 18v2.5"/>',
  check: '<path d="m5 12.5 4.5 4.5L19 7.5"/>',
  checkc: '<circle cx="12" cy="12" r="8.6"/><path d="m8 12.3 2.8 2.8L16 9.6"/>',
  note: '<path d="M4.5 5h15v11H10l-5.5 4z"/>',
  noteadd: '<path d="M4.5 5h15v11H10l-5.5 4z"/><path d="M12 8v5M9.5 10.5h5"/>',
  more: '<circle cx="5.5" cy="12" r="1.2" fill="currentColor"/><circle cx="12" cy="12" r="1.2" fill="currentColor"/><circle cx="18.5" cy="12" r="1.2" fill="currentColor"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  minus: '<path d="M5 12h14"/>',
  refresh: '<path d="M19.5 11A7.6 7.6 0 0 0 6 6.8L4.2 8.6M4.2 4.3v4.3h4.3M4.5 13A7.6 7.6 0 0 0 18 17.2l1.8-1.8M19.8 19.7v-4.3h-4.3"/>',
  phone: '<rect x="7" y="2.5" width="10" height="19" rx="2"/><path d="M11 18.5h2"/>',
  laptop: '<rect x="5" y="5" width="14" height="10" rx="1.5"/><path d="M2.5 18.5h19"/>',
  monitor: '<rect x="3" y="4.5" width="18" height="12" rx="1.5"/><path d="M8.5 20h7M12 16.5V20"/>',
  chip: '<rect x="7" y="7" width="10" height="10" rx="1.5"/><path d="M10 3.5V7M14 3.5V7M10 17v3.5M14 17v3.5M3.5 10H7M3.5 14H7M17 10h3.5M17 14h3.5"/>',
  disk: '<path d="M4 14.5 6.5 6h11l2.5 8.5"/><rect x="4" y="14.5" width="16" height="5" rx="1.5"/><path d="M16.5 17h.1"/>',
  alert: '<path d="M12 4.2 2.9 19.5h18.2z"/><path d="M12 10.2v4.3M12 17v.1"/>',
  x: '<path d="M6 6l12 12M18 6 6 18"/>',
  brief: '<path d="M7 3.5h7l4 4v13H7z"/><path d="M14 3.5v4h4M10 12.5h5M10 16h5"/>',
  script: '<path d="M5 6h14M5 10h14M5 14h9M5 18h11"/>',
  board: '<rect x="3.5" y="4.5" width="7" height="6.5" rx="1"/><rect x="13.5" y="4.5" width="7" height="6.5" rx="1"/><rect x="3.5" y="13.5" width="7" height="6.5" rx="1"/><rect x="13.5" y="13.5" width="7" height="6.5" rx="1"/>',
  voice: '<path d="M4 10v4M8 6.5v11M12 9v6M16 4.5v15M20 10v4"/>',
  cut: '<circle cx="6.5" cy="7" r="2.5"/><circle cx="6.5" cy="17" r="2.5"/><path d="M8.6 8.4 20 18M8.6 15.6 20 6"/>',
  finish: '<path d="m11 4 1.9 4.9 4.9 1.9-4.9 1.9L11 17.6l-1.9-4.9-4.9-1.9 4.9-1.9z"/><path d="M18.5 15.5v4M16.5 17.5h4"/>',
  clock: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
  bolt: '<path d="M13 3 5 13.5h6L10 21l8.5-11h-6z"/>',
  shield: '<path d="M12 3.5 5 6v5.5c0 4.5 3 7.5 7 9 4-1.5 7-4.5 7-9V6z"/><path d="m9 12 2.2 2.2 3.8-4"/>',
  globe: '<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.4 2.6 3.5 5.3 3.5 8.5s-1.1 5.9-3.5 8.5c-2.4-2.6-3.5-5.3-3.5-8.5s1.1-5.9 3.5-8.5z"/>',
  pausec: '<circle cx="12" cy="12" r="8.5"/><path d="M10 9v6M14 9v6"/>',
  playc: '<circle cx="12" cy="12" r="8.5"/><path d="M10.2 8.5v7l5.6-3.5z"/>',
  list: '<path d="M8.5 6.5h11M8.5 12h11M8.5 17.5h11M4.5 6.5h.1M4.5 12h.1M4.5 17.5h.1"/>',
  grid: '<rect x="4" y="4" width="6.5" height="6.5" rx="1"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="1"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="1"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="1"/>',
  trash: '<path d="M5 7h14M10 7V4.5h4V7M7 7l.8 12.5h8.4L17 7"/>',
  edit: '<path d="m4.5 19.5.9-4.2L16.6 4l3.4 3.4L8.7 18.6z"/>',
  history: '<path d="M4.5 12a7.5 7.5 0 1 0 2.3-5.4L4.5 8.8M4.5 4.5v4.3h4.3"/><path d="M12 8v4.2l2.8 1.6"/>',
  copy: '<rect x="8.5" y="8.5" width="11" height="11" rx="1.5"/><path d="M5 15.5V5.5a1 1 0 0 1 1-1h9.5"/>',
  folder: '<path d="M3.5 7a1.5 1.5 0 0 1 1.5-1.5h4.3l2 2.2H19A1.5 1.5 0 0 1 20.5 9.2V17.5A1.5 1.5 0 0 1 19 19H5a1.5 1.5 0 0 1-1.5-1.5z"/>',
  help: '<circle cx="12" cy="12" r="8.5"/><path d="M9.7 9.5a2.4 2.4 0 1 1 3.4 2.2c-.7.4-1.1.9-1.1 1.8M12 16.7v.1"/>',
  eye: '<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="2.8"/>',
  eyeoff: '<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><path d="M4 20 20 4"/>',
  lock: '<rect x="5" y="10.5" width="14" height="9.5" rx="2"/><path d="M8 10.5V8a4 4 0 0 1 8 0v2.5"/>',
  unlock: '<rect x="5" y="10.5" width="14" height="9.5" rx="2"/><path d="M8 10.5V8a4 4 0 0 1 7.6-1.7"/>',
  // A value the user set by hand (state/byhand.ts): a push pin.
  pin: '<path d="M8.5 3.5h7M10 3.5v6.2L7 13.5h10l-3-3.8V3.5M12 13.5v7"/>',
  float: '<rect x="8.5" y="4" width="11.5" height="11.5" rx="2"/><path d="M15.5 15.5v3A1.5 1.5 0 0 1 14 20H5.5A1.5 1.5 0 0 1 4 18.5V10a1.5 1.5 0 0 1 1.5-1.5h3"/>',
  text: '<path d="M5 6.5v-2h14v2M12 4.5v15M9 19.5h6"/>',
  hash: '<path d="M9.5 4 7.5 20M16.5 4l-2 16M4.5 9h15.5M4 15h15.5"/>',
  cube: '<path d="m12 3.5 7.5 4.2v8.6L12 20.5l-7.5-4.2V7.7z"/><path d="M4.5 7.7 12 12l7.5-4.3M12 12v8.5"/>',
  gear: '<circle cx="12" cy="12" r="2.8"/><path d="M12 3l1.2 2.5 2.7-.8.6 2.8 2.8.6-.8 2.7L21 12l-2.5 1.2.8 2.7-2.8.6-.6 2.8-2.7-.8L12 21l-1.2-2.5-2.7.8-.6-2.8-2.8-.6.8-2.7L3 12l2.5-1.2-.8-2.7 2.8-.6.6-2.8 2.7.8z"/>',
  up: '<path d="M12 19V5.5M6.5 11 12 5.5 17.5 11"/>',
  down: '<path d="M12 5v13.5M6.5 13 12 18.5 17.5 13"/>',
  undo: '<path d="M8 5 4 9l4 4"/><path d="M4 9h10a5.5 5.5 0 0 1 0 11H9"/>',
  quest: '<circle cx="12" cy="12" r="8.5"/><path d="M9.7 9.5a2.4 2.4 0 1 1 3.4 2.2c-.7.4-1.1.9-1.1 1.8M12 16.7v.1"/>',
  spin: '<path d="M12 4a8 8 0 1 0 8 8"/>',
  stopi: '<rect x="7.5" y="7.5" width="9" height="9" rx="2" fill="currentColor" stroke="none"/>',
  gauge: '<path d="M5.2 17a8 8 0 1 1 13.6 0"/><path d="m12 13.5 3.5-4.5"/>',
  image: '<rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="m4 16.5 4.5-4.5 4 4 2.5-2.5 5 5"/><circle cx="9" cy="9.5" r="1.3"/>',
  video: '<rect x="3.5" y="5" width="17" height="14" rx="2"/><path d="M10 9.3v5.4l4.6-2.7z" fill="currentColor" stroke="none"/>',
  newchat: '<path d="M12 5H6.5A1.5 1.5 0 0 0 5 6.5v11A1.5 1.5 0 0 0 6.5 19h11a1.5 1.5 0 0 0 1.5-1.5V12"/><path d="m10 14 .6-2.9L18.3 3.4l2.3 2.3-7.7 7.7z"/>',
  rec: '<circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="3.4" fill="currentColor" stroke="none"/>',
  tag: '<path d="M4 12.2V5.5A1.5 1.5 0 0 1 5.5 4h6.7a1.5 1.5 0 0 1 1.1.4l6.3 6.3a1.5 1.5 0 0 1 0 2.1l-6.7 6.7a1.5 1.5 0 0 1-2.1 0L4.4 13.3a1.5 1.5 0 0 1-.4-1.1z"/><circle cx="8.5" cy="8.5" r="1.3"/>',
  sound: '<path d="M4 9.5v5h3.5L12 18.5v-13L7.5 9.5z"/><path d="M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"/>',
  file: '<path d="M7 3.5h7l4 4v13H7z"/><path d="M14 3.5v4h4"/>',
  user: '<circle cx="12" cy="8.5" r="3.5"/><path d="M5 20c.8-3.8 3.5-5.8 7-5.8s6.2 2 7 5.8"/>',
  keyboard: '<rect x="3" y="6" width="18" height="12" rx="2"/><path d="M7 10h.1M10.5 10h.1M14 10h.1M17.5 10h.1M7 14h10"/>',
  wrench: '<path d="M14.5 6.2a4 4 0 0 0-5 5L4 16.7 7.3 20l5.5-5.5a4 4 0 0 0 5-5l-2.6 2.6-2.4-.7-.7-2.4z"/>',
  collapse: '<path d="m15 6-6 6 6 6"/><path d="M19 5v14"/>',
};

export type IconName = keyof typeof P;

/** One icon. `size` is the mockups' scale: default 16 px, "s" 14 px, "xs" 12 px. */
export function I(props: { n: string; s?: "s" | "xs"; class?: string }): JSX.Element {
  return <svg class={`i ${props.s ?? ""} ${props.class ?? ""}`} viewBox="0 0 24 24" aria-hidden="true" innerHTML={P[props.n] ?? ""} />;
}

/** A small icon button with a tooltip (the shortcut, when it has one, goes in the tooltip). */
export function IB(props: {
  n: string;
  title: string;
  onClick?: (e: MouseEvent) => void;
  class?: string;
  disabled?: boolean;
  pressed?: boolean;
}): JSX.Element {
  return (
    <button
      type="button"
      class={`ib ${props.class ?? ""}`}
      title={props.title}
      aria-label={props.title}
      aria-pressed={props.pressed}
      disabled={props.disabled}
      onClick={(e) => props.onClick?.(e)}
    >
      <I n={props.n} />
    </button>
  );
}
