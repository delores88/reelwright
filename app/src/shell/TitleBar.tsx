// The title strip: the mark, the menu bar, the film's name (click it for a
// quick switcher of films), search, the light/dark toggle and the window
// buttons, in one draggable strip like OBS or VS Code with a custom title bar.
// The maximize button tells the host where it is (window_caption), so Windows
// 11 offers snap layouts when the pointer rests on it (src-tauri/src/window.rs);
// the host sends the pointer's hover and press back (caption-hover).
import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { inTauri } from "../engine";
import { film } from "../state/film";
import { activeFilms, lib } from "../state/library";
import { setUi, ui, VIEW_NAMES } from "../state/ui";
import { I } from "../ui/icons";
import markLight from "../assets/mark-light-40.png";
import markDark from "../assets/mark-dark-40.png";
import { windowDo } from "./actions";
import { COMMANDS, MENUS, menuItems } from "./commands";
import { openPalette, openSwitcher } from "./finder";
import { closeOverlay, menuAt, overlay } from "./overlay";
import { MidName, midCut } from "../ui/MidName";
import { atEdit, goEdit, goView, VIEWS } from "./nav";

/** What each workspace is for, in its tooltip (0.9.0: "Machines" alone said nothing to a newcomer). */
const VIEW_TIPS: Record<string, string> = {
  studio: "the open film, with its player, Edit timeline and chat",
  library: "every film and project, to open, move or delete",
  machines: "the computers that make your films, this one and any you add",
  socials: "the accounts your films are published to",
};

/** The maximize button: where it is goes to the host; whether the window is maximized and the host's hover come back. */
function MaximizeButton() {
  let button: HTMLButtonElement | undefined;
  const [maximized, setMaximized] = createSignal(false);
  const [pointer, setPointer] = createSignal({ hover: false, pressed: false });
  onMount(() => {
    if (!inTauri()) return;
    const report = () => {
      if (!button) return;
      const r = button.getBoundingClientRect();
      void invoke("window_caption", { x: r.left, y: r.top, width: r.width, height: r.height }).catch(() => {});
      void getCurrentWindow()
        .isMaximized()
        .then(setMaximized)
        .catch(() => {});
    };
    const watch = new ResizeObserver(report);
    if (button) watch.observe(button);
    window.addEventListener("resize", report);
    report();
    let stop: (() => void) | undefined;
    let gone = false;
    void listen<{ hover: boolean; pressed: boolean }>("caption-hover", (e) => setPointer(e.payload)).then((u) => (gone ? u() : (stop = u)));
    onCleanup(() => {
      gone = true;
      watch.disconnect();
      window.removeEventListener("resize", report);
      stop?.();
    });
  });
  const label = () => (maximized() ? "Restore down" : "Maximize");
  return (
    <button ref={button} type="button" data-caption="maximize" title={label()} aria-label={label()} classList={{ hov: pointer().hover, prs: pointer().pressed }} onClick={() => windowDo("maximize")}>
      <Show
        when={maximized()}
        fallback={
          <svg viewBox="0 0 10 10">
            <rect x=".5" y=".5" width="9" height="9" />
          </svg>
        }
      >
        <svg viewBox="0 0 10 10">
          <path d="M2.5 2.5V.5h7v7h-2" />
          <rect x=".5" y="2.5" width="7" height="7" />
        </svg>
      </Show>
    </button>
  );
}

export default function TitleBar() {
  const [altHeld, setAltHeld] = createSignal(false);
  let bar: HTMLDivElement | undefined;
  const openMenu = (name: string) => {
    const el = bar?.querySelector(`[data-menu="${name}"]`);
    if (el) menuAt(el, () => menuItems(name), { owner: "menubar", class: "menu-dd", onClose: () => setOpenName(null) });
    setOpenName(name);
  };
  const [openName, setOpenName] = createSignal<string | null>(null);
  const isMenuOpen = () => openName() !== null && overlay()?.owner === "menubar";

  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Alt" && e.type === "keydown") setAltHeld(true);
    if (e.type === "keyup" && e.key === "Alt") {
      // Alt alone opens the first menu, the Windows way.
      if (altHeld() && !isMenuOpen()) openMenu("File");
      setAltHeld(false);
      e.preventDefault();
    }
    if (e.type === "keydown" && e.altKey && !e.ctrlKey && e.key.length === 1) {
      const m = MENUS.find((x) => x.name[0].toLowerCase() === e.key.toLowerCase());
      if (m) {
        e.preventDefault();
        setAltHeld(false);
        openMenu(m.name);
      }
    }
    if (e.type === "keydown" && isMenuOpen() && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      const names = MENUS.map((m) => m.name);
      const at = names.indexOf(openName() ?? "File");
      const sub = document.querySelector(".pop.menu-dd .pop.sub");
      if (sub && e.key === "ArrowLeft") return;
      openMenu(names[(at + (e.key === "ArrowRight" ? 1 : names.length - 1)) % names.length]);
      e.preventDefault();
    }
    if (e.type === "keydown" && e.key !== "Alt") setAltHeld(false);
  };
  // A press while Alt is held (Alt-click or Alt-drag on the edit) is not "Alt alone": no menu on release.
  const onPress = () => setAltHeld(false);
  onMount(() => {
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKey);
    window.addEventListener("pointerdown", onPress, true);
  });
  onCleanup(() => {
    window.removeEventListener("keydown", onKey);
    window.removeEventListener("keyup", onKey);
    window.removeEventListener("pointerdown", onPress, true);
  });

  const title = () => {
    if (ui.view === "library") return { b: "Library", rest: lib.data ? ` · ${activeFilms()} film${activeFilms() === 1 ? "" : "s"}` : "" };
    if (ui.view === "machines") return { b: "Machines", rest: "" };
    if (ui.view === "socials") return { b: "Socials", rest: " · accounts and setup" };
    if (!film.path) return { b: "No film open", rest: "" };
    return { b: film.name, rest: film.cut ? ` · ${film.cut}` : "" };
  };

  return (
    <header class="mb" data-tauri-drag-region ref={bar}>
      <img class="mark" src={ui.theme === "dark" ? markDark : markLight} alt="" draggable={false} />
      <nav class="menu" aria-label="Menu bar" data-owner="menubar">
        <For each={MENUS}>
          {(m) => (
            <button
              type="button"
              data-menu={m.name}
              classList={{ open: openName() === m.name && isMenuOpen() }}
              onMouseDown={(e) => {
                e.preventDefault();
                if (openName() === m.name && isMenuOpen()) closeOverlay();
                else openMenu(m.name);
              }}
              onMouseEnter={() => {
                if (isMenuOpen() && openName() !== m.name) openMenu(m.name);
              }}
            >
              <Show when={altHeld()} fallback={m.name}>
                <u>{m.name[0]}</u>
                {m.name.slice(1)}
              </Show>
            </button>
          )}
        </For>
      </nav>
      {/* The four workspaces, always here; the one showing is marked. */}
      <div class="vsw" role="tablist" aria-label="Workspaces">
        <For each={VIEWS}>
          {(v) => (
            <button
              type="button"
              role="tab"
              data-view={v.id}
              aria-selected={ui.view === v.id}
              aria-label={VIEW_NAMES[v.id]}
              classList={{ on: ui.view === v.id }}
              title={`${VIEW_NAMES[v.id]}: ${VIEW_TIPS[v.id]} (${COMMANDS[v.command].accel})${v.id === "studio" && !atEdit() ? ". Back to the film" : ""}`}
              onClick={() => goView(v.id)}
            >
              <I n={v.icon} s="s" />
              <span>{VIEW_NAMES[v.id]}</span>
            </button>
          )}
        </For>
      </div>
      <div class="wt" data-tauri-drag-region>
        <Show
          when={film.path && !atEdit()}
          fallback={
            <button type="button" class="wt-film" data-owner="finder" title={`${ui.view === "studio" && film.path ? `${film.name}
` : ""}Switch film or project (${COMMANDS["film.open"].accel})`} aria-haspopup="dialog" onClick={openSwitcher}>
              {/* A name too long for the bar is cut in the middle, so its end shows (0.9.0). */}
              <b>
                <MidName text={title().b} />
              </b>
              {/* Its own box keeps the space before " · Final" (a flex item drops a leading space). */}
              <span class="wt-rest">{title().rest}</span>
              <I n="cd" s="xs" />
            </button>
          }
        >
          {/* Anywhere but the edit view, the open film's name takes you back to it. */}
          <button type="button" class="wt-film wt-back" data-back title={`Back to ${film.name} (Ctrl+1)`} onClick={goEdit}>
            <I n="cl" s="s" />
            Back to <b>{midCut(film.name, 36)}</b>
          </button>
          <button type="button" class="wt-sw" data-owner="finder" title={`Switch film or project (${COMMANDS["film.open"].accel})`} aria-label="Switch film or project" aria-haspopup="dialog" onClick={openSwitcher}>
            <I n="cd" s="xs" />
          </button>
        </Show>
        <span data-tauri-drag-region> - Reelwright</span>
      </div>
      <div class="r" data-tauri-drag-region>
        {/* Find anything by name: every command, panel, setting and film. */}
        <button type="button" class="find" data-owner="finder" title={`Find a command, panel, setting or film (${COMMANDS["edit.palette"].accel})`} aria-label="Find" onClick={openPalette}>
          <I n="search" s="s" />
          <span>Find</span>
          <span class="kbd">{COMMANDS["edit.palette"].accel}</span>
        </button>
        <div class="theme" role="radiogroup" aria-label="Theme">
          <button type="button" role="radio" aria-checked={ui.theme === "light"} classList={{ on: ui.theme === "light" }} title="Light (Ctrl+Shift+L)" onClick={() => setUi("theme", "light")}>
            <I n="sun" s="s" />
          </button>
          <button type="button" role="radio" aria-checked={ui.theme === "dark"} classList={{ on: ui.theme === "dark" }} title="Dark, charcoal (Ctrl+Shift+L)" onClick={() => setUi("theme", "dark")}>
            <I n="moon" s="s" />
          </button>
        </div>
        <div class="wc">
          <button type="button" title="Minimize" aria-label="Minimize" onClick={() => windowDo("minimize")}>
            <svg viewBox="0 0 10 10">
              <path d="M0 5.5h10" />
            </svg>
          </button>
          <MaximizeButton />
          <button type="button" class="close" title="Close" aria-label="Close" onClick={() => windowDo("close")}>
            <svg viewBox="0 0 10 10">
              <path d="M0 0l10 10M10 0 0 10" />
            </svg>
          </button>
        </div>
      </div>
    </header>
  );
}
