// The film's shape and captions (0.2): read from the film when it opens, and
// set from the Export and Look docks (or New film). They are the film's own
// settings: the shape is rw-core's (rw film format), the captions choice sits
// beside it in film.json, and the next make uses both.
import { createSignal } from "solid-js";
import { createStore } from "solid-js/store";
import { CAPTIONS, film02, FORMATS, type AspectRatio, type CaptionsChoice, type FilmLook } from "../engine/film02";
import { film } from "./film";
import { jobs } from "./jobs";
import { setSettings } from "./settings";

/** The open film's look as the host last said it (`path` names the film it is for). */
export const [look, setLook] = createStore<FilmLook & { path: string | null }>({ path: null, aspect_ratio: "16:9", width: 1920, height: 1080, captions: "off", subtitles: [] });
/** A change that could not be saved, in plain words (shown under the field; never red). */
export const [lookNote, setLookNote] = createSignal<{ id: "size" | "captions"; text: string } | null>(null);

export const formatOf = (ratio: AspectRatio) => FORMATS.find((f) => f.ratio === ratio) ?? FORMATS[0];
export const formatByName = (name: string) => FORMATS.find((f) => f.name === name);
export const captionsName = (id: CaptionsChoice) => CAPTIONS.find((c) => c.id === id)?.name ?? "Off";
export const captionsByName = (name: string) => CAPTIONS.find((c) => c.name === name);

/** Show a look in the docks and the readout: a choice other than Auto's default reads as set by you, and so does the one just set by hand. */
function apply(path: string | null, l: FilmLook, byHand?: "size" | "captions") {
  setLook({ path, ...l, subtitles: [...l.subtitles] });
  setSettings("size", { value: formatOf(l.aspect_ratio).name, pinned: byHand === "size" || l.aspect_ratio !== "16:9" });
  setSettings("captions", { value: captionsName(l.captions), pinned: byHand === "captions" || l.captions !== "off" });
}

/** Read the film's shape and captions when it opens (and after a make). */
export async function loadLook(path: string) {
  try {
    const l = await film02.look(path);
    if (film.path === path) apply(path, l);
  } catch {
    // An unreadable film.json keeps the defaults; changing a choice says why it cannot be saved.
  }
}

/** The Size or Captions field was set by hand: save it in the film, then show what the film now has. */
export async function chooseLook(id: "size" | "captions", value: string) {
  setLookNote(null);
  const path = film.path;
  if (!path) return;
  try {
    const l =
      id === "size"
        ? await film02.setFormat(path, (formatByName(value) ?? FORMATS[0]).ratio)
        : await film02.setCaptions(path, captionsByName(value)?.id ?? "off");
    if (film.path === path) apply(path, l, id);
  } catch (e) {
    const err = e as { title?: string; detail?: string; fix?: string };
    setLookNote({ id, text: `${err.title ?? "That could not be saved"}. ${err.fix ?? ""}`.trim() });
    // Show what the film still has.
    void loadLook(path);
  }
}

/** The captions choice that goes with a make of `path`, once the film's own is known. */
export const captionsFor = (path: string): CaptionsChoice | null => (look.path === path ? look.captions : null);

/** The Look dock's line under Captions: what the next make does, the files the last one wrote, or why it could not. */
export function captionStatus(): string {
  const path = film.path;
  if (!path) return "";
  const last = [...jobs.list].filter((j) => j.film === path && j.state !== "running").sort((a, b) => b.started_ms - a.started_ms)[0];
  if (last?.state === "failed" && last.error?.kind === "captions") return `${last.error.title}. ${last.error.fix}`;
  if (look.path !== path) return "";
  const files = look.subtitles.map((s) => `captions.${s.kind}`).join(" and ");
  switch (look.captions) {
    case "off":
      return "Optional. Made with the film when you turn them on.";
    case "export":
      return files ? `Subtitle files: ${files} in the film's out folder.` : "Subtitle files are written the next time the film is made.";
    case "burn-in":
      return "Drawn into the picture the next time the film is made.";
    case "both":
      return files ? `Drawn into the picture, and ${files} in the film's out folder.` : "Drawn in and written as subtitle files the next time the film is made.";
  }
}
