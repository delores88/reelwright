// Export video (0.9.0): one place that makes the video file. File > Export video (Ctrl+E), the
// Edit timeline's Export video button and the Export panel all show the same choices: what is
// exported (the edit, or the film made from its script), its format, where it is saved, and Start.
// The film's shape and captions are the film's own (film.json, through state/film02); the edit's
// size and frame rate are the edit's (edit/timeline.json). Sending the edit to another editor
// (OTIO, FCPXML, XML, EDL) stays on the Edit timeline's "Send to another editor".
import { createEffect, createSignal, For, on, Show } from "solid-js";
import { CAPTIONS, FORMATS as SHAPES } from "../engine/film02";
import { cardWorks, checkCard, setUseCard, useCard } from "../state/card";
import { committed, ed, edVersion, load, renderEdit } from "../state/edit";
import { tc, total } from "../state/editops";
import { film } from "../state/film";
import { captionsName, chooseLook, formatOf, look } from "../state/film02";
import { FORMATS, type Format } from "../state/finish";
import { jobFor } from "../state/jobs";
import { lib } from "../state/library";
import { addMedia } from "../state/media";
import { makeFilm, revealFilm, shortRoot } from "../shell/actions";
import { Modal } from "../shell/dialogs";
import { I } from "../ui/icons";
import "../styles/start.css";

export const [exportOpen, setExportOpen] = createSignal(false);
/** The format chosen for each film this run (the next step keeps it in film.json, docs/SETTINGS.md `export.format`). */
const formatOfFilm = new Map<string, Format>();
const [formatTick, setFormatTick] = createSignal(0);
export const exportFormat = (path = film.path): Format => (formatTick(), (path && formatOfFilm.get(path)) || "h264");
function setFormat(f: Format) {
  if (!film.path) return;
  formatOfFilm.set(film.path, f);
  setFormatTick((n) => n + 1);
}

/**
 * The film's edit is read only while the Edit timeline is open: with it closed, Export video would not
 * know the film has one and would offer the film from its script. Read it, as the timeline would.
 */
export function readEdit() {
  const p = film.path;
  if (p && (ed.path !== p || (!ed.loaded && !ed.loading))) void load(p);
}
/** What Export video makes for the open film: its edit, the film from its script, or nothing yet ("reading": its edit is being read). */
export function exportWhat(): "edit" | "film" | "none" | "reading" {
  if (!film.path) return "none";
  if (ed.path !== film.path || !ed.loaded) return "reading";
  // committed() is a plain read: edVersion() follows it (load() marks the edit loaded just before it sets it).
  if ((edVersion(), committed())) return "edit";
  if (film.scenes.length) return "film";
  return "none";
}
/** Why Start can't go now, in words; null when it can. */
export function exportBlocked(): string | null {
  const what = exportWhat();
  if (what === "reading") return "Reading the film's edit…";
  if (what === "none") return film.path ? "Nothing to export yet: add media, or make the film first." : "Open a film first.";
  if (what === "edit" && ed.rendering) return `The edit is rendering (${Math.round(ed.pct)}%).`;
  if (what === "film" && jobFor(film.path)) return "The film is being made now.";
  return null;
}
/** What Start does, by what is exported: the Edit timeline renders in place, a film from its script is made as a job. */
export function startTip() {
  return exportWhat() === "edit"
    ? "Write the video file from the Edit timeline with these settings: its progress shows on the Edit timeline's Export video button"
    : "Make the film from its script and write the video file: it shows in Jobs while it is made";
}
/** Start the export with the choices shown. */
export function startExport() {
  if (exportBlocked()) return;
  setExportOpen(false);
  if (exportWhat() === "edit") void renderEdit("final", exportFormat());
  else void makeFilm(film.path);
}
/**
 * The size and frame rate the open film is exported at, when what is exported is its edit: the edit's
 * own (edit/timeline.json). The Export sheet and the player's readout both say these (0.9.2: the readout
 * showed a script film's 60 frames a second beside an edit at 30).
 */
export function editShape(): { width: number; height: number; fps: number } | null {
  const t = exportWhat() === "edit" ? committed() : null;
  return t ? { width: t.width, height: t.height, fps: t.fps } : null;
}
/** Where an edit's frame rate comes from, in words (rw_studio::timeline::starting takes the first clip's). */
export const RATE_FROM = "This is the edit's own frame rate. An edit started from your footage takes it from the first clip, so the video keeps the footage's rate.";
export function openExport() {
  checkCard(film.path);
  readEdit();
  setExportOpen(true);
}

/** The film's out folder, the way people say it ("Videos\Reelwright\Retail\Front Desk Tour\out"). */
function outFolder(): string {
  const root = lib.data?.root ?? "";
  const path = film.path ?? "";
  const rel = root && path.toLowerCase().startsWith(root.toLowerCase()) ? path.slice(root.length).replace(/^[\\/]+/, "") : path.split(/[\\/]/).pop() ?? "";
  return `${shortRoot()}\\${rel}\\out`;
}

/** The choices, in the sheet and in the Export panel. */
export function ExportForm() {
  const tl = () => (exportWhat() === "edit" ? committed() : null);
  // The panel stays open across films: each film's edit is read when it opens.
  createEffect(on(() => film.path, readEdit));
  return (
    <div class="xform" data-export-form>
      <div class="xwhat" data-export-what={exportWhat()}>
        <I n={exportWhat() === "edit" ? "cut" : exportWhat() === "film" ? "script" : exportWhat() === "reading" ? "clock" : "alert"} s="s" />
        <Show
          when={exportWhat() !== "none"}
          fallback={
            <span>
              <b>Nothing to export yet.</b> Add your footage, or make the film from its script first.{" "}
              <Show when={film.path}>
                <button type="button" class="lnk" title="Close this and pick video, picture or sound files to add to this film" onClick={() => (setExportOpen(false), void addMedia())}>
                  Add media… (Ctrl+I)
                </button>
              </Show>
            </span>
          }
        >
          <Show
            when={tl()}
            fallback={
              exportWhat() === "reading" ? (
                <span class="faint">Reading the film's edit…</span>
              ) : (
                <span>
                  <b>The film, made from its script</b> · {film.scenes.length} scene{film.scenes.length === 1 ? "" : "s"}, in H.264 (MP4)
                </span>
              )
            }
          >
            {(t) => (
              <span>
                <b>The edit on the Edit timeline</b> · {tc(t(), total(t()))} ·{" "}
                <span data-export-shape title={RATE_FROM}>
                  {t().width}×{t().height} at {t().fps} frames a second
                </span>
                <small class="xrate" data-export-rate>
                  {RATE_FROM}
                </small>
              </span>
            )}
          </Show>
        </Show>
      </div>
      <Show when={exportWhat() === "edit"}>
        <div class="xfield" role="radiogroup" aria-label="Format">
          <span class="xl">Format</span>
          <For each={FORMATS}>
            {(f) => (
              <label class="xopt" classList={{ on: exportFormat() === f.id }} data-format={f.id}>
                <input type="radio" name="xformat" checked={exportFormat() === f.id} onChange={() => setFormat(f.id)} />
                <span>
                  <b>{f.label}</b>
                  <small>{f.note}</small>
                </span>
              </label>
            )}
          </For>
        </div>
        <Show when={cardWorks(film.path)}>
          <label class="xcheck" data-export-card>
            <input type="checkbox" checked={useCard()} onChange={(e) => setUseCard(e.currentTarget.checked)} />
            <span>
              Use the graphics card
              <small>H.264 and HEVC on the NVIDIA card; masters and 10-bit H.264 stay on the processor.</small>
            </span>
          </label>
        </Show>
      </Show>
      <Show when={exportWhat() === "film"}>
        <label class="xrow">
          <span class="xl">Shape</span>
          <select class="nfi" value={formatOf(look.aspect_ratio).name} aria-label="Shape" onChange={(e) => void chooseLook("size", e.currentTarget.value)}>
            <For each={SHAPES}>{(s) => <option value={s.name}>{s.name}</option>}</For>
          </select>
        </label>
        {/* The pixels on their own line: in a narrow Export panel the name alone fits the field. */}
        <div class="xsub faint" data-size-out>
          {((f) => `${f.width}×${f.height} pixels`)(formatOf(look.aspect_ratio))}
        </div>
        <label class="xrow">
          <span class="xl">Captions</span>
          <select class="nfi" value={captionsName(look.captions)} aria-label="Captions" onChange={(e) => void chooseLook("captions", e.currentTarget.value)}>
            <For each={CAPTIONS}>{(c) => <option value={c.name}>{c.name}</option>}</For>
          </select>
        </label>
      </Show>
      <Show when={film.path}>
        <div class="xrow xwhere" data-export-where>
          <span class="xl">Saved in</span>
          <span class="xpath" title={`${film.path}\\out`}>{outFolder()}</span>
          <button type="button" class="lnk" title="Open the folder the exported video is saved in" onClick={() => void revealFilm()}>
            Show the folder
          </button>
        </div>
      </Show>
    </div>
  );
}

/** The sheet (File > Export video, Ctrl+E; the Edit timeline's Export video). */
export function ExportSheet() {
  return (
    <Modal
      title="Export video"
      sub={film.name || undefined}
      width={560}
      onClose={() => setExportOpen(false)}
      foot={
        <>
          <span class="faint xwhy">{exportBlocked() ?? ""}</span>
          <span class="grow" />
          <button type="button" class="tbn big pl" title="Close this without exporting (Esc)" onClick={() => setExportOpen(false)}>
            Cancel
          </button>
          <button type="button" class="pbn big" data-export-start disabled={!!exportBlocked()} title={exportBlocked() ?? startTip()} onClick={startExport}>
            <I n="playc" s="s" />
            Start
          </button>
        </>
      }
    >
      <ExportForm />
    </Modal>
  );
}
