// The asset bin (0.3): a dock beside Manual mode's docks and a drop target.
// It lists the film's assets from `rw assets index` (kind, length, size, a
// poster and the first words heard), adds files from the Windows picker or a
// drop, removes one after asking, and puts a reference to an asset in the
// composer. The writer and the Director read the assets themselves; this is
// only a view and a way in.
import { createEffect, createSignal, For, on, Show } from "solid-js";
import { mediaUrl, studio, type HarnessArtifact } from "../engine";
import { addDropped, addPicked, ASSET_ICON, askAbout, bins, heard, loadAssets, loadMade, made, metaOf, nameOf, removeAsset } from "../state/assets";
import { sizeText } from "../state/chat";
import { Modal } from "../shell/dialogs";
import { film } from "../state/film";
import { setConfirm } from "../shell/actions";
import { I, IB } from "../ui/icons";
import { DockFrame } from "./Docks";

export function AssetsDock(props: { width: number }) {
  const [over, setOver] = createSignal(false);
  createEffect(on(() => film.path, (p) => (void loadAssets(p), void loadMade(p))));
  // The app's own bookkeeping files are not things the session made for the user.
  const OWN = new Set(["asset-index.json", "film.json", "state.json", "script.json", "timeline.json", "brief.md"]);
  const madeList = () => (film.path ? (made[film.path] ?? []).filter((a) => !OWN.has(a.path)) : []);
  const [preview, setPreview] = createSignal<{ title: string; kind: string; url?: string; text?: string } | null>(null);
  const open = async (a: HarnessArtifact) => {
    if (!film.path) return;
    try {
      if (a.kind === "video" || a.kind === "image" || a.kind === "audio") setPreview({ title: a.title || a.path, kind: a.kind, url: mediaUrl(await studio.harnessMedia(film.path, a.path)) });
      else setPreview({ title: a.title || a.path, kind: "text", text: (await studio.harnessText(film.path, a.path)).text });
    } catch {
      setPreview({ title: a.title || a.path, kind: "text", text: "This file can't be previewed here. Use the folder button to open it." });
    }
  };
  const bin = () => (film.path ? bins[film.path] : undefined);
  const list = () => bin()?.index?.assets ?? [];
  const sub = () => (list().length ? `${list().length} file${list().length === 1 ? "" : "s"}` : "");
  return (
    <DockFrame id="assets" sub={sub()} width={props.width} row>
      <div
        class="abin"
        classList={{ drop: over() }}
        data-asset-bin
        onDragOver={(e) => {
          if (!e.dataTransfer?.types.includes("Files")) return;
          e.preventDefault();
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={(e) => {
          if (!e.dataTransfer?.files.length) return;
          e.preventDefault();
          setOver(false);
          void addDropped(film.path, e.dataTransfer.files);
        }}
      >
        <Show when={film.path} fallback={<div class="aempty faint">Open a film to see its assets.</div>}>
          <Show when={bin()?.error}>
            <div class="snote" data-asset-error>
              <I n="alert" s="s" />
              {bin()!.error}
            </div>
          </Show>
          <Show when={list().length} fallback={<div class="aempty faint">{bin()?.busy ? "Reading the film's assets…" : "Drop photos, clips, audio, music, logos or fonts here, or use Add. The writer and the Director look at them when you ask."}</div>}>
            <div class="alist">
              <For each={list()}>
                {(a) => (
                  <div class="arow" data-asset={a.file} data-kind={a.kind} title={a.warnings.length ? a.warnings.join(" ") : a.file}>
                    <span class="athumb">
                      <Show when={a.poster_media} fallback={<I n={ASSET_ICON[a.kind]} s="s" />}>
                        <img src={mediaUrl(a.poster_media!)} alt="" loading="lazy" />
                      </Show>
                    </span>
                    <span class="atext">
                      <b class="ell">{nameOf(a)}</b>
                      <small>{metaOf(a)}</small>
                      <Show when={heard(a)}>
                        <small class="aheard ell" data-heard>
                          {heard(a)}
                        </small>
                      </Show>
                    </span>
                    <IB n="quest" title="Ask the Director about this" onClick={() => askAbout(a)} />
                    <IB
                      n="trash"
                      title="Remove from the film's assets"
                      onClick={() =>
                        setConfirm({
                          title: `Remove "${nameOf(a)}"?`,
                          text: `It comes out of this film's assets folder (${a.file}). Your original file, wherever you added it from, is not touched.`,
                          detail: "A file a scene still uses is kept; the Director can take it out of the film first.",
                          ok: "Remove",
                          run: () => removeAsset(film.path!, a),
                        })
                      }
                    />
                  </div>
                )}
              </For>
            </div>
          </Show>
        </Show>
      </div>
      <Show when={madeList().length}>
        <div class="alist" data-made>
          <div class="faint" style={{ padding: "4px 8px", "font-size": "11px" }}>Made in this film</div>
          <For each={madeList()}>
            {(a) => (
              <div class="arow" data-made-file={a.path} title={a.path} onClick={() => void open(a)} style={{ cursor: "pointer" }}>
                <span class="athumb">
                  <I n={a.kind === "video" ? "video" : a.kind === "image" ? "image" : a.kind === "audio" ? "sound" : "file"} s="s" />
                </span>
                <span class="atext">
                  <b class="ell">{a.title || a.path.split("/").pop()}</b>
                  <small>{[a.kind, sizeText(a.bytes), a.final_artifact ? "final" : ""].filter(Boolean).join(" · ")}</small>
                </span>
              </div>
            )}
          </For>
        </div>
      </Show>
      <Show when={preview()} keyed>
        {(p) => (
          <Modal title={p.title} width={880} onClose={() => setPreview(null)} foot={<span class="grow" />}>
            <Show when={p.kind === "video"}>
              <video src={p.url} controls autoplay style={{ width: "100%", "max-height": "70vh", background: "#000" }} />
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
      <div class="tb2">
        <IB n="plus" title="Add files to the film's assets" onClick={() => void addPicked(film.path)} disabled={!film.path} />
        <IB n="refresh" title="Look at the assets folder again" onClick={() => (void loadAssets(film.path), void loadMade(film.path))} disabled={!film.path} />
        <span class="inf">{bin()?.busy ? "Working…" : "Drop files here"}</span>
      </div>
    </DockFrame>
  );
}
