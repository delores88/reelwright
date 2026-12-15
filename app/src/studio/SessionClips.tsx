// A film session's work in the Studio (0.5): the videos and pictures the chat made play in the
// main player, and the Scenes dock lists them as the film's clips, newest first, like a bin in
// Premiere or DaVinci. Click a clip to play it in the player; pictures and text open in the preview.
import { createEffect, createSignal, For, on, Show } from "solid-js";
import { mediaUrl, studio, type HarnessArtifact } from "../engine";
import { film } from "../state/film";
import { loadMade, made } from "../state/assets";
import { placeClip } from "../state/places";
import { isHarness } from "../state/chat";
import { pickStart, refreshSource, sessionClip, setSessionClip } from "./player-state";
import { kindOfFile, previewFile } from "./Preview";
import { I } from "../ui/icons";

/** The app's own bookkeeping files are not clips. */
const OWN = new Set(["asset-index.json", "film.json", "state.json", "script.json", "timeline.json", "brief.md"]);
const isVideo = (a: HarnessArtifact) => a.kind === "video" || /\.(mp4|mov|webm|mkv)$/i.test(a.path);
const media = () =>
  (film.path ? (made[film.path] ?? []) : [])
    .filter((a) => !OWN.has(a.path) && (isVideo(a) || a.kind === "image" || a.kind === "audio"))
    .sort((a, b) => Number(b.final_artifact) - Number(a.final_artifact) || b.modified_ms - a.modified_ms);
/** A finished file: marked final by the session, or saved in the film's out folder. */
const isFinal = (a: HarnessArtifact) => a.final_artifact || /^out[\\/]/i.test(a.path);
/** The film's clips: its finished files, finals first, then newest first. */
export const clips = () => media().filter(isFinal);
/** Everything else the session made along the way (frames, test renders, sheets). */
export const workClips = () => media().filter((a) => !isFinal(a));

/** Play one of the session's videos in the main player. */
export async function playClip(a: HarnessArtifact, start = false) {
  if (!film.path) return;
  // A new pick forgets a start still pending from the last one (0.8.3: a double-click used to play
  // a few frames and stop).
  const pick = pickStart();
  try {
    const url = mediaUrl(await studio.harnessMedia(film.path, a.path));
    setSessionClip({ film: film.path, path: a.path, title: a.title || a.path.split(/[\\/]/).pop() || a.path, url });
    pick.seek(0);
    refreshSource();
    // It plays once the player has it, unless the user played, paused or sought meanwhile.
    if (start) pick.after(300);
  } catch {
    void previewFile(a.path, a.title);
  }
}

/** Show the newest video when a session film opens, and whenever a message makes a newer one. */
export function autoClip() {
  createEffect(on(() => film.path, (p) => p && isHarness(p) && void loadMade(p)));
  createEffect(
    on(
      () => [film.path, film.scenes.length, (film.path ? made[film.path] : undefined)?.length, (film.path ? made[film.path] : undefined)?.[0]?.modified_ms],
      () => {
        if (!film.path || film.scenes.length || !isHarness(film.path)) return;
        const first = clips().find(isVideo) ?? workClips().find(isVideo);
        const cur = sessionClip();
        if (!first) return;
        // Back in a film the window left with a clip in the player: that clip returns at its time
        // (state/places.ts), not the newest one from its start.
        if (cur?.film !== film.path && placeClip(film.path)) return;
        if (!cur || cur.film !== film.path || !media().some((a) => a.path === cur.path)) void playClip(first);
      },
    ),
  );
}

const size = (b: number) => (b >= 1e9 ? `${(b / 1e9).toFixed(1)} GB` : b >= 1e6 ? `${Math.round(b / 1e6)} MB` : `${Math.max(1, Math.round(b / 1e3))} KB`);
const when = (ms: number) => new Date(ms).toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });

/** The Scenes dock for a session film: its clips, newest first. */
export function SessionClips() {
  const [showWork, setShowWork] = createSignal(false);
  return (
    <div class="sclips">
      <For each={showWork() ? [...clips(), ...workClips().slice(0, 300)] : clips()} fallback={<div class="sc-empty">Nothing made yet. What the chat renders shows up here and plays in the player.</div>}>
        {(a) => (
          <button
            type="button"
            class="sclip"
            classList={{ on: sessionClip()?.path === a.path && sessionClip()?.film === film.path }}
            title={`${a.path} · ${size(a.bytes)}`}
            onClick={() => (isVideo(a) ? void playClip(a, true) : void previewFile(a.path, a.title, kindOfFile(a.path)))}
          >
            <span class="sc-ic">
              <I n={isVideo(a) ? "video" : a.kind === "image" ? "image" : "sound"} s="s" />
            </span>
            <span class="sc-t">
              <span class="ell">{a.title || a.path.split(/[\\/]/).pop()}</span>
              <span class="sc-m ell">
                {a.final_artifact ? "Final · " : ""}
                {when(a.modified_ms)} · {size(a.bytes)}
              </span>
            </span>
            <Show when={isVideo(a)}>
              <I n="play" s="xs" />
            </Show>
          </button>
        )}
      </For>
      <Show when={workClips().length}>
        <button type="button" class="sclip work" onClick={() => setShowWork((w) => !w)}>
          <span class="sc-ic">
            <I n={showWork() ? "cd" : "cr"} s="xs" />
          </span>
          <span class="sc-t">
            <span class="ell">{showWork() ? "Hide work files" : `Work files (${workClips().length})`}</span>
            <span class="sc-m ell">Frames, tests and sheets the chat made along the way</span>
          </span>
        </button>
      </Show>
    </div>
  );
}

/** The Mixer and Look docks for a session film: the chat sets these, so the dock says how. */
export function SessionNote(props: { what: string }) {
  return (
    <div class="snote">
      <I n="newchat" s="s" />
      <span>
        This film is made by its chats, so the {props.what} is set there. Ask in the Director, for example "make the music quieter under the captions" or "use a warmer look".
      </span>
    </div>
  );
}
