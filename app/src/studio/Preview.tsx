// One preview window for the whole app (0.4.4): the Assets dock's "Made in this film" list and the
// file chips in a chat reply both open files here, video, picture, sound or text.
import { createSignal, Show } from "solid-js";
import { mediaUrl, studio } from "../engine";
import { film } from "../state/film";
import { Modal } from "../shell/dialogs";

interface Shown {
  title: string;
  /** Under the picture: where the file is, whole. */
  sub?: string;
  kind: string;
  url?: string;
  text?: string;
}
const [shown, setShown] = createSignal<Shown | null>(null);

const KINDS: [RegExp, string][] = [
  [/\.(mp4|mov|webm|mkv)$/i, "video"],
  [/\.(png|jpe?g|gif|webp|bmp|svg)$/i, "image"],
  [/\.(wav|mp3|m4a|flac|ogg|aac)$/i, "audio"],
];
export const kindOfFile = (path: string) => KINDS.find(([re]) => re.test(path))?.[1] ?? "text";

/** A path as the film session reads it: relative to the open film's folder ("out/cut.mp4"). */
function inFilm(path: string): string | null {
  const root = (film.path ?? "").replace(/\\/g, "/").replace(/\/+$/, "");
  const p = path.trim().replace(/\\/g, "/").replace(/^\.\//, "");
  if (!root) return null;
  if (/^[A-Za-z]:\//.test(p)) return p.toLowerCase().startsWith(`${root.toLowerCase()}/`) ? p.slice(root.length + 1) : null;
  return p.startsWith("../") ? null : p;
}

/** Open a file of the open film in the preview window. */
export async function previewFile(path: string, title?: string, kind?: string) {
  const name = title || path.split(/[\\/]/).pop() || path;
  const rel = inFilm(path);
  if (!film.path || rel === null) {
    setShown({ title: name, kind: "text", text: `${path}\n\nThis file is outside the film's folder, so it can't be previewed here.` });
    return;
  }
  const k = kind ?? kindOfFile(rel);
  // Videos play in the main player (0.5), like a clip in an editor; pictures, sound and text open here.
  if (k === "video") {
    const m = await import("./SessionClips");
    await m.playClip({ path: rel, title: name, kind: "video", bytes: 0, modified_ms: 0, pinned: false, final_artifact: false, changed: false, order: null }, true);
    return;
  }
  try {
    if (k === "video" || k === "image" || k === "audio") setShown({ title: name, kind: k, url: mediaUrl(await studio.harnessMedia(film.path, rel)) });
    else setShown({ title: name, kind: "text", text: (await studio.harnessText(film.path, rel)).text });
  } catch {
    setShown({ title: name, kind: "text", text: "This file can't be previewed here. Use the folder button to open it." });
  }
}

/**
 * Play one video file of a film here, in the preview window: the file itself (an export), whatever
 * the player shows and whichever film is open. The player stops first, so two sounds never play at once.
 */
export async function playFileOf(filmPath: string, rel: string, title?: string) {
  const name = title || rel.split(/[\\/]/).pop() || rel;
  const sub = [filmPath.replace(/[\\/]+$/, ""), ...rel.split(/[\\/]+/).filter(Boolean)].join("\\");
  try {
    const url = mediaUrl(await studio.harnessMedia(filmPath, rel));
    (await import("./player-state")).stop();
    setShown({ title: name, sub, kind: "video", url });
  } catch {
    setShown({ title: name, sub, kind: "text", text: "This file can't be played here. Use Show in folder to open it in another player." });
  }
}

export function PreviewHost() {
  return (
    <Show when={shown()} keyed>
      {(p) => (
        <Modal title={p.title} width={880} onClose={() => setShown(null)} foot={<span class="grow faint ell" data-preview-path title={p.sub}>{p.sub ?? ""}</span>}>
          <Show when={p.kind === "video"}>
            <video src={p.url} data-preview-video={p.sub ?? p.title} controls autoplay style={{ width: "100%", "max-height": "70vh", background: "#000" }} />
          </Show>
          <Show when={p.kind === "image"}>
            <img src={p.url} alt={p.title} style={{ width: "100%", "max-height": "70vh", "object-fit": "contain" }} />
          </Show>
          <Show when={p.kind === "audio"}>
            <audio src={p.url} controls autoplay style={{ width: "100%" }} />
          </Show>
          <Show when={p.kind === "text"}>
            <pre style={{ "white-space": "pre-wrap", "max-height": "60vh", overflow: "auto", "font-size": "12px" }}>{p.text}</pre>
          </Show>
        </Modal>
      )}
    </Show>
  );
}
