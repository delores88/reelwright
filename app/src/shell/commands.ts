// Every action the window offers, with its shortcut, and the menu bar built
// from them (File, Edit, View, Docks, Film, Machines, Tools, Help). A
// shortcut works whether or not its menu is open, and every menu row shows
// its shortcut (BRIEF: "keyboard accelerators on everything, shown in the menus").
import { version } from "../../src-tauri/tauri.conf.json";
import { navOpen, openChatsManager, toggleNav } from "../studio/Navigator";
import { film } from "../state/film";
import { DOCK_NAMES, isOpen, resetDocks, setUi, toggleDock, ui, type DockId } from "../state/ui";
import { pending } from "../engine";
import { setFocusTick } from "../state/chat";
import {
  addExistingFolder,
  addNote,
  closeCurrentFilm,
  makeFilm,
  duplicateFilms,
  newFilm,
  newProject,
  openFromLibrary,
  openSettings,
  recycleFilms,
  renameFilm,
  playFilm,
  revealFilm,
  setMode,
  setReviewSettingsOpen,
  showPanel,
  stopJob,
  tell,
  toggleRecording,
  transport,
  undoFilm,
  undoLabels,
  windowDo,
} from "./actions";
import { jobFor } from "../state/jobs";
import { selectedFilms } from "../state/library";
import { closeReview, openAudio, openBoard, openReview, openStageArea, review } from "../state/review";
import type { MenuItem } from "./overlay";
import { checkEngine, runHardwareCheck, setSetup } from "../state/slice4";
import { act, nextStep } from "../state/updates";
import { checkAi, setOnboardingOpen } from "../state/onboarding";
import { setReportOpen } from "./report";
import { back, forward, goBack, goEdit, goForward, goView } from "./nav";
import { addMedia } from "../state/media";
import { openExport } from "../studio/ExportSheet";
import { closeAnimator } from "../studio/Animate";
import { recordVideo } from "../studio/capture-state";

export interface Command {
  label: string;
  accel?: string;
  icon?: string;
  run: () => void;
  enabled?: () => boolean;
  checked?: () => boolean;
}

const hasFilm = () => !!film.path;
const nativeEdit = (what: "undo" | "redo" | "cut" | "copy" | "paste" | "selectAll") => () => {
  // Text fields handle these themselves; elsewhere Undo and Redo go to the
  // film's history: rw-core's recorded inverse of each edit (rw_studio::edit).
  const el = document.activeElement;
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
    if (what === "paste") return; // the field's own paste runs from the key itself
    document.execCommand(what);
  } else if (what === "undo" || what === "redo") {
    void undoFilm(what === "redo");
  }
};

const DOCK_KEYS: Partial<Record<DockId, string>> = {
  director: "Ctrl+Alt+D",
  scenes: "Ctrl+Alt+S",
  contents: "Ctrl+Alt+C",
  effects: "Shift+F5",
  mixer: "Ctrl+Alt+A",
  look: "Ctrl+Alt+K",
  scopes: "Ctrl+Alt+W",
  export: "Ctrl+Alt+E",
  assets: "Ctrl+Alt+F",
  notes: "Ctrl+Alt+N",
  issues: "Ctrl+Alt+I",
  jobs: "Ctrl+Alt+J",
  accounts: "Ctrl+Alt+P",
  projects: "Ctrl+Alt+O",
  details: "Ctrl+Alt+T",
  edit: "Ctrl+Alt+V",
};

export const COMMANDS: Record<string, Command> = {
  // File
  "film.new": { label: "New film", accel: "Ctrl+N", icon: "plus", run: () => void newFilm() },
  "project.new": { label: "New project…", icon: "folder", run: () => newProject() },
  "view.library": { label: "Library", accel: "Ctrl+L", icon: "library", run: () => goView("library") },
  "view.navigator": { label: "Projects and chats panel", accel: "Ctrl+B", icon: "list", run: toggleNav, checked: () => navOpen() },
  "film.projects": { label: "Manage projects and films…", icon: "library", run: () => goView("library") },
  "film.chats": { label: "Manage chats…", icon: "newchat", run: () => void openChatsManager() },
  "film.phone": { label: "Use chats on your phone…", icon: "phone", run: () => void import("../studio/Phone").then((m) => m.phoneHelp()) },
  // Anywhere: the film switcher (search every film and project). In the Library with films selected: open the first.
  "film.open": {
    label: "Open a film…",
    accel: "Ctrl+O",
    icon: "studio",
    run: () => (ui.view === "library" && selectedFilms().length ? void openFromLibrary() : void import("./finder").then((m) => m.openSwitcher())),
  },
  "film.media": { label: "Add media…", accel: "Ctrl+I", icon: "plus", run: () => void addMedia(), enabled: hasFilm },
  "film.reveal": { label: "Show in Explorer", accel: "Ctrl+Shift+E", icon: "folder", run: () => void revealFilm() },
  "library.add": { label: "Add existing folder...", icon: "folder", run: () => void addExistingFolder() },
  "film.export": { label: "Export video…", accel: "Ctrl+E", icon: "publish", run: () => openExport(), enabled: hasFilm },
  "film.close": { label: "Close film", accel: "Ctrl+W", run: closeCurrentFilm, enabled: hasFilm },
  "app.exit": { label: "Exit", accel: "Alt+F4", run: () => windowDo("close") },
  // Edit
  // The film's Undo and Redo name the edit they take back and who made it: you or the Director (rw_studio::edit::undo_state).
  "edit.undo": {
    get label() {
      return undoLabels().undo ?? "Undo";
    },
    accel: "Ctrl+Z",
    icon: "undo",
    run: nativeEdit("undo"),
  },
  "edit.redo": {
    get label() {
      return undoLabels().redo ?? "Redo";
    },
    accel: "Ctrl+Y",
    run: nativeEdit("redo"),
  },
  "edit.cut": { label: "Cut", accel: "Ctrl+X", icon: "cut", run: nativeEdit("cut") },
  "edit.copy": { label: "Copy", accel: "Ctrl+C", icon: "copy", run: nativeEdit("copy") },
  "edit.paste": { label: "Paste", accel: "Ctrl+V", run: nativeEdit("paste") },
  "edit.all": { label: "Select all", accel: "Ctrl+A", run: nativeEdit("selectAll") },
  "edit.note": { label: "Add note at the playhead", accel: "N", icon: "noteadd", run: addNote, enabled: hasFilm },
  "edit.ask": { label: "Ask the Director", accel: "Ctrl+J", icon: "note", run: () => setFocusTick((n) => n + 1) },
  "edit.palette": { label: "Find a command, panel or setting…", accel: "Ctrl+K", icon: "search", run: () => void import("./finder").then((m) => m.openPalette()) },
  // View
  "view.studio": { label: "Edit", accel: "Ctrl+1", icon: "studio", run: goEdit, checked: () => ui.view === "studio" },
  "view.library2": { label: "Library", accel: "Ctrl+2", icon: "library", run: () => goView("library"), checked: () => ui.view === "library" },
  "view.machines": { label: "Machines", accel: "Ctrl+3", icon: "machines", run: () => goView("machines"), checked: () => ui.view === "machines" },
  "view.socials": { label: "Socials", accel: "Ctrl+4", icon: "globe", run: () => goView("socials"), checked: () => ui.view === "socials" },
  // Getting around (0.9.0): back where the window was, and between the films used last.
  "nav.back": {
    get label() {
      const b = back();
      return b ? `Back to ${b.view === "studio" ? (b.film?.name ?? "the edit view") : b.view === "library" ? "the Library" : b.view === "machines" ? "Machines" : "Socials"}` : "Back";
    },
    accel: "Alt+Left",
    icon: "cl",
    run: () => void goBack(),
    enabled: () => !!back(),
  },
  "nav.forward": { label: "Forward", accel: "Alt+Right", icon: "cr", run: () => void goForward(), enabled: () => !!forward() },
  "nav.next": { label: "Next film used last", accel: "Ctrl+Tab", icon: "studio", run: () => void import("./finder").then((m) => m.cycleFilms(1)) },
  "nav.prev": { label: "Film used before that", accel: "Ctrl+Shift+Tab", run: () => void import("./finder").then((m) => m.cycleFilms(-1)) },
  "view.light": { label: "Light", icon: "sun", run: () => setUi("theme", "light"), checked: () => ui.theme === "light" },
  "view.dark": { label: "Dark (charcoal)", icon: "moon", run: () => setUi("theme", "dark"), checked: () => ui.theme === "dark" },
  "view.theme": { label: "Switch light and dark", accel: "Ctrl+Shift+L", run: () => setUi("theme", ui.theme === "dark" ? "light" : "dark") },
  "view.script": { label: "Script review", accel: "Ctrl+Shift+1", icon: "script", run: () => (review.open && review.area === "script" ? closeReview() : void openReview()), enabled: hasFilm, checked: () => review.open && review.area === "script" },
  "view.board": { label: "Storyboard review", accel: "Ctrl+Shift+2", icon: "board", run: () => (review.open && review.area === "board" ? closeReview() : void openBoard()), enabled: hasFilm, checked: () => review.open && review.area === "board" },
  "view.audio": { label: "Voice review", accel: "Ctrl+Shift+3", icon: "voice", run: () => (review.open && review.area === "audio" ? closeReview() : void openAudio()), enabled: hasFilm, checked: () => review.open && review.area === "audio" },
  "view.music": { label: "Music review", accel: "Ctrl+Shift+4", icon: "sound", run: () => (review.open && review.area === "music" ? closeReview() : void openStageArea("music")), enabled: hasFilm, checked: () => review.open && review.area === "music" },
  "view.cut": { label: "Cut review", accel: "Ctrl+Shift+5", icon: "cut", run: () => (review.open && review.area === "cut" ? closeReview() : void openStageArea("cut")), enabled: hasFilm, checked: () => review.open && review.area === "cut" },
  // Film
  "mode.toggle": { label: "Manual mode", accel: "Ctrl+M", icon: "lock", run: () => setMode(ui.mode === "auto" ? "manual" : "auto"), checked: () => ui.mode === "manual" },
  "film.draft": { label: "Make the film (draft)", accel: "Ctrl+Shift+D", icon: "playc", run: () => void makeFilm(), enabled: () => hasFilm() && !jobFor(film.path) },
  "film.stop": {
    label: "Stop making the film",
    accel: "Ctrl+Shift+X",
    icon: "stopi",
    run: () => {
      const j = jobFor(film.path);
      if (j) void stopJob(j.id);
    },
    enabled: () => !!jobFor(film.path),
  },
  "film.play": { label: "Play the film from the start", accel: "Ctrl+Shift+Space", icon: "play", run: playFilm, enabled: () => !!film.media?.film || !!film.media?.scenes.some((s) => s.video) },
  // Review cuts and a final render (pending.render) are not built yet; their commands come back with them.
  "film.publish": { label: "Publish...", accel: "Ctrl+Shift+P", icon: "publish", run: () => showPanel("accounts"), enabled: hasFilm },
  "film.reviews": { label: "Review settings...", icon: "shield", run: () => setReviewSettingsOpen(true) },
  // Player
  "play.toggle": { label: "Play or pause", accel: "Space", icon: "play", run: () => transport("play"), enabled: hasFilm },
  "play.first": { label: "Go to start", accel: "Home", run: () => transport("first"), enabled: hasFilm },
  "play.last": { label: "Go to end", accel: "End", run: () => transport("last"), enabled: hasFilm },
  "play.prev": { label: "Back one frame", accel: "Left", run: () => transport("prev"), enabled: hasFilm },
  "play.next": { label: "Forward one frame", accel: "Right", run: () => transport("next"), enabled: hasFilm },
  "play.back": { label: "Back one second", accel: "Shift+Left", run: () => transport("back"), enabled: hasFilm },
  "play.fwd": { label: "Forward one second", accel: "Shift+Right", run: () => transport("fwd"), enabled: hasFilm },
  "view.animate": { label: "Animation and effects editor", icon: "cube", run: () => void import("../studio/Animate").then((m) => m.openAnimator()), enabled: () => !!film.path },
  "trim.in": { label: "Set In at the playhead", accel: "I", run: () => void import("../state/finish").then((m) => m.setIn(film.playhead)), enabled: () => !!film.path && !film.scenes.length },
  "trim.out": { label: "Set Out at the playhead", accel: "O", run: () => void import("../state/finish").then((m) => m.setOut(film.playhead)), enabled: () => !!film.path && !film.scenes.length },
  "play.J": { label: "Play backward (again: faster)", accel: "J", run: () => transport("J"), enabled: hasFilm },
  "play.K": { label: "Stop", accel: "K", run: () => transport("K"), enabled: hasFilm },
  "play.L": { label: "Play forward (again: faster)", accel: "L", run: () => transport("L"), enabled: hasFilm },
  "play.prevScene": { label: "Previous scene", accel: "Up", run: () => transport("prevScene"), enabled: hasFilm },
  "play.nextScene": { label: "Next scene", accel: "Down", run: () => transport("nextScene"), enabled: hasFilm },
  "play.prevScene2": { label: "Previous scene", accel: "PageUp", run: () => transport("prevScene"), enabled: hasFilm },
  "play.nextScene2": { label: "Next scene", accel: "PageDown", run: () => transport("nextScene"), enabled: hasFilm },
  // Machines
  "machines.add": { label: "Add a render helper...", icon: "plus", run: () => goView("machines") },
  "machines.test": { label: "Test render on a helper...", icon: "playc", run: () => goView("machines") },
  "machines.hardware": { label: "Hardware check...", icon: "chip", run: () => void runHardwareCheck() },
  // Tools
  "tools.recorder": { label: "Record a clip", accel: "Ctrl+Shift+R", icon: "rec", run: toggleRecording },
  "tools.recorderDock": { label: "Recorder panel", icon: "mic2", run: () => toggleDock("recorder"), checked: () => isOpen("recorder") },
  "tools.recordVideo": { label: "Record the camera or screen", icon: "video", run: recordVideo, enabled: hasFilm },
  "tools.dictate": { label: "Dictate into the composer", accel: "Ctrl+Shift+M", icon: "mic", run: () => void pending.dictate() },
  "tools.accounts": { label: "Socials and accounts", icon: "user", run: () => goView("socials") },
  "tools.engine": {
    label: "Get the film engine...",
    icon: "download",
    run: () => {
      void closeAnimator();
      setSetup({ open: true, skipped: false });
      void checkEngine(false);
    },
  },
  "tools.settings": { label: "Settings...", accel: "Ctrl+,", icon: "settings", run: openSettings },
  "library.location": { label: "Library location...", icon: "folder", run: openSettings },
  "library.rename": { label: "Rename the selected film", accel: "F2", icon: "edit", run: () => renameFilm(selectedFilms()[0]), enabled: () => ui.view === "library" && selectedFilms().length === 1 },
  "library.duplicate": { label: "Duplicate the selected films", accel: "Ctrl+D", icon: "copy", run: () => duplicateFilms(selectedFilms(), false), enabled: () => ui.view === "library" && selectedFilms().length > 0 },
  "library.delete": { label: "Delete the selected films", accel: "Delete", icon: "trash", run: () => recycleFilms(selectedFilms()), enabled: () => ui.view === "library" && selectedFilms().length > 0 },
  // Help
  "help.start": { label: "Getting started", icon: "help", run: () => void import("./GettingStarted").then((m) => m.setStartOpen(true)) },
  "help.keys": { label: "Keyboard shortcuts", accel: "Ctrl+/", icon: "keyboard", run: () => void import("./finder").then((m) => m.openFinder("keys")) },
  "help.updates": {
    label: "Check for updates...",
    icon: "download",
    run: () => {
      openSettings();
      if (nextStep()?.action === "check") void act("check");
    },
  },
  "help.claude": {
    label: "Claude Code setup...",
    icon: "user",
    run: () => {
      setOnboardingOpen(true);
      void checkAi();
    },
  },
  "help.report": { label: "Send a report...", icon: "brief", run: () => setReportOpen(true) },
  "help.about": { label: "About Reelwright", icon: "help", run: () => tell(`Reelwright ${version} · DeloresAI · early access`) },
  // Docks
  "docks.lock": { label: "Lock panels", run: () => setUi("locked", (l) => !l), checked: () => ui.locked },
  "docks.reset": { label: "Reset panels", run: resetDocks },
  "docks.side": { label: "Director on the left", run: () => setUi("directorSide", (s) => (s === "left" ? "right" : "left")), checked: () => ui.directorSide === "left" },
};
for (const d of Object.keys(DOCK_NAMES) as DockId[]) {
  COMMANDS[`dock.${d}`] = { label: DOCK_NAMES[d], accel: DOCK_KEYS[d], run: () => toggleDock(d), checked: () => isOpen(d) };
}
COMMANDS["dock.recorder"].accel = undefined;

export const MENUS: { name: string; items: string[] }[] = [
  { name: "File", items: ["film.new", "project.new", "film.media", "view.library", "film.open", "-", "film.projects", "film.chats", "film.phone", "-", "film.reveal", "library.add", "library.location", "-", "film.export", "-", "film.close", "app.exit"] },
  { name: "Edit", items: ["edit.undo", "edit.redo", "-", "edit.cut", "edit.copy", "edit.paste", "edit.all", "-", "edit.note", "edit.ask", "edit.palette"] },
  { name: "View", items: ["view.studio", "view.library2", "view.machines", "view.socials", "view.animate", "view.navigator", "-", "nav.back", "nav.forward", "nav.next", "film.open", "edit.palette", "-", "view.script", "view.board", "view.audio", "view.music", "view.cut", "-", "view.light", "view.dark", "view.theme"] },
  {
    name: "Panels",
    items: ["dock.director", "dock.notes", "dock.issues", "-", "dock.edit", "dock.scenes", "dock.contents", "dock.effects", "dock.mixer", "dock.look", "dock.scopes", "dock.export", "dock.assets", "dock.transcript", "-", "dock.jobs", "dock.recorder", "dock.accounts", "-", "dock.projects", "dock.details", "-", "docks.side", "docks.lock", "docks.reset"],
  },
  { name: "Film", items: ["mode.toggle", "-", "film.draft", "film.stop", "film.publish", "-", "film.play", "play.toggle", "play.J", "play.L", "play.prevScene", "play.nextScene", "-", "trim.in", "trim.out", "-", "film.reviews"] },
  { name: "Machines", items: ["view.machines", "machines.add", "machines.test", "machines.hardware", "-", "dock.jobs"] },
  { name: "Tools", items: ["tools.recorder", "tools.recordVideo", "tools.recorderDock", "tools.dictate", "-", "tools.accounts", "tools.engine", "tools.settings"] },
  { name: "Help", items: ["help.start", "help.keys", "-", "help.claude", "help.updates", "help.report", "-", "help.about"] },
];

export function menuItems(name: string): MenuItem[] {
  const m = MENUS.find((x) => x.name === name);
  return (m?.items ?? []).map((id) => {
    if (id === "-") return { sep: true };
    const c = COMMANDS[id];
    return { label: c.label, accel: c.accel, icon: c.icon, run: c.run, disabled: c.enabled ? !c.enabled() : false, checked: c.checked?.() };
  });
}

/** The shortcut a key press spells, the way menus write it ("Ctrl+Shift+R"). */
export function chord(e: KeyboardEvent): string {
  const names: Record<string, string> = { " ": "Space", ArrowLeft: "Left", ArrowRight: "Right", ArrowUp: "Up", ArrowDown: "Down", ",": ",", "/": "/" };
  let key = names[e.key] ?? (e.key.length === 1 ? e.key.toUpperCase() : e.key);
  if (e.code.startsWith("Digit")) key = e.code.slice(5);
  if (e.code.startsWith("Key")) key = e.code.slice(3);
  return [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", key].filter(Boolean).join("+");
}

/** Keys that belong to a text field while one has focus. */
const TYPING = new Set(["Space", "Left", "Right", "Up", "Down", "Shift+Left", "Shift+Right", "Home", "End", "N", "J", "K", "L", "PageUp", "PageDown", "Ctrl+Z", "Ctrl+Y", "Ctrl+X", "Ctrl+C", "Ctrl+V", "Ctrl+A", "Shift+N", "Ctrl+D", "Delete", "F2", "Alt+Left", "Alt+Right"]);

export function runShortcut(e: KeyboardEvent): boolean {
  const c = chord(e);
  const typing = e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement || (e.target as HTMLElement)?.isContentEditable;
  if (typing && (TYPING.has(c) || (!e.ctrlKey && !e.altKey))) return false;
  const hit = Object.values(COMMANDS).find((cmd) => cmd.accel === c);
  if (!hit || (hit.enabled && !hit.enabled())) return false;
  if (c === "Ctrl+Shift+R" && e.repeat) return true;
  hit.run();
  return true;
}
