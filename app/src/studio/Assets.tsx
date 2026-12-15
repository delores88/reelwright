// The asset bin (0.3): a dock beside Manual mode's docks and a drop target.
// It lists the film's assets from `rw assets index` (kind, length, size, a
// poster and the first words heard), adds files from the Windows picker or a
// drop, removes one after asking, and puts a reference to an asset in the
// composer. The writer and the Director read the assets themselves; this is
// only a view and a way in. The files added here are read-only, and Reelwright
// keeps a second name for each (rw_core::originals): one deleted or replaced
// outside the app is listed under the bin to put back, or let go to free its space.
import { createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";
import { mediaUrl, type HarnessArtifact } from "../engine";
import { addMedia } from "../state/media";
import { addDropped, ASSET_ICON, askAbout, bins, heard, letGo, loadAssets, loadMade, made, metaOf, nameOf, notAddedText, putBack, removeAsset, stillText } from "../state/assets";
import { sizeText } from "../state/chat";
import { film } from "../state/film";
import { ASSET_DRAG, assetDrag, editFilm, placedOf } from "../state/addmusic";
import { setConfirm } from "../shell/actions";
import { I, IB } from "../ui/icons";
import { DockFrame } from "./Docks";
import { previewFile } from "./Preview";

/** A made file's kind in plain words (the host says "markdown", "file"). */
const MADE_WORD: Record<string, string> = { video: "Video", image: "Picture", audio: "Sound", markdown: "Notes", text: "Text", document: "Document", file: "File" };

export function AssetsDock(props: { width: number }) {
  const [over, setOver] = createSignal(false);
  createEffect(on(() => film.path, (p) => (void loadAssets(p), void loadMade(p))));
  // Reelwright's own record files are not things the film's chat made for the user: loadMade leaves them
  // out (state/assets.ts ownFile); the film's brief is its own too.
  const OWN = new Set(["brief.md"]);
  const open = (a: HarnessArtifact) => void previewFile(a.path, a.title || a.path, a.kind === "video" || a.kind === "image" || a.kind === "audio" ? a.kind : "text");
  const bin = () => (film.path ? bins[film.path] : undefined);
  const list = () => bin()?.index?.assets ?? [];
  const kept = () => bin()?.index?.originals ?? [];
  // A step the film engine has been on for a few seconds is named, with its clock (0.8.1).
  const [now, setNow] = createSignal(Date.now());
  const tick = window.setInterval(() => setNow(Date.now()), 1000);
  onCleanup(() => window.clearInterval(tick));
  const longStep = () => {
    const step = bin()?.busy ? bin()?.step : null;
    return step && now() - step.at >= 3000 ? step : null;
  };
  // A file dropped in the bin is also new in the film's folder: list it once, in the bin.
  const madeList = () => {
    const inBin = new Set(list().map((a) => a.file));
    return (film.path ? (made[film.path] ?? []) : []).filter((a) => !OWN.has(a.path) && !inBin.has(a.path));
  };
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
          {/* A drop waits for the bin's other calls on the film (0.8.0); until it lands, the bin says so. */}
          <Show when={bin()?.adding.length}>
            <div class="snote" data-asset-adding>
              <I n="plus" s="s" />
              {`Adding ${bin()!.adding.join(", ")}…`}
            </div>
          </Show>
          <Show when={longStep()}>
            {(step) => (
              <div class="snote" data-asset-reading>
                <I n="clock" s="s" />
                {stillText(step(), now())}
              </div>
            )}
          </Show>
          <Show when={bin()?.notAdded.length}>
            <div class="snote" data-asset-not-added>
              <I n="alert" s="s" />
              {notAddedText(bin()!.notAdded)}
            </div>
          </Show>
          <Show when={kept().length}>
            <div class="akept" data-kept>
              <div class="akhead">
                <I n="refresh" s="s" />
                <span>Changed outside Reelwright. {kept().length === 1 ? "Your original was kept, so it can go back in." : "Your originals were kept, so they can go back in."}</span>
              </div>
              <For each={kept()}>
                {(k) => {
                  const name = k.file.split("/").pop() ?? k.file;
                  return (
                    <div class="arow" data-kept-file={k.file} data-state={k.state} title={k.file}>
                      <span class="athumb">
                        <I n="file" s="s" />
                      </span>
                      <span class="atext">
                        <b class="ell">{name}</b>
                        <small>{k.state === "deleted" ? `Deleted · ${sizeText(k.size)}` : `Replaced by another file · ${sizeText(k.size)}`}</small>
                      </span>
                      <span class="akbtns">
                        <button
                          class="tbn sm"
                          data-put-back
                          title={k.state === "changed" ? "The file there now stays too, with (changed) after its name." : "Puts the original back in the film's assets."}
                          onClick={() => void putBack(film.path!, k.file)}
                        >
                          Put back
                        </button>
                        <button
                          class="tbn sm"
                          data-let-go
                          title="Stop keeping it and free its space."
                          onClick={() =>
                            setConfirm({
                              title: `Let "${name}" go?`,
                              text: `Reelwright stops keeping this original, which frees its ${sizeText(k.size)} unless the Recycle Bin still holds it. It can't be put back after this.`,
                              ok: "Let it go",
                              working: "Letting it go…",
                              run: () => letGo(film.path!, k.file),
                            })
                          }
                        >
                          Let it go
                        </button>
                      </span>
                    </div>
                  );
                }}
              </For>
            </div>
          </Show>
          <Show when={list().length} fallback={<div class="aempty faint">{bin()?.busy ? "Reading the film's assets…" : "Drop photos, clips, audio, music, logos or fonts here, or use Add. The writer and the Director look at them when you ask."}</div>}>
            <div class="alist">
              <For each={list()}>
                {(a) => (
                  <div
                    class="arow"
                    data-asset={a.file}
                    data-kind={a.kind}
                    // 0.9.2: drag a clip, picture or sound onto a track of the Edit timeline.
                    draggable={editFilm() && !!placedOf(assetDrag(a))}
                    onDragStart={(e) => {
                      e.dataTransfer?.setData(ASSET_DRAG, assetDrag(a));
                      if (e.dataTransfer) e.dataTransfer.effectAllowed = "copy";
                    }}
                    title={`${a.warnings.length ? a.warnings.join(" ") : a.file} · ${editFilm() && placedOf(assetDrag(a)) ? "Drag it onto a track of the Edit timeline. " : ""}Read-only, so a chat can't write over it. Remove takes it out of the film.`}
                  >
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
                          text: `It comes out of this film's assets folder (${a.file}), with the copy Reelwright keeps to put it back. Your original file, wherever you added it from, is not touched.`,
                          detail: "A file a scene still uses is kept; the Director can take it out of the film first.",
                          ok: "Remove",
                          working: "Removing…",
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
        {/* Work files after the bin's own, in the same scrolling list: listed below it, they took a short dock's
            room and covered Put back. */}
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
                    <small>{[MADE_WORD[a.kind] ?? "File", sizeText(a.bytes), a.final_artifact ? "Finished" : ""].filter(Boolean).join(" · ")}</small>
                  </span>
                </div>
              )}
            </For>
          </div>
        </Show>
      </div>
      <div class="tb2">
        <button type="button" class="tbn ol aadd" title="Add videos, pictures and sound to the film (Ctrl+I)" onClick={() => void addMedia()} disabled={!film.path}>
          <I n="plus" s="xs" />
          Add media
        </button>
        <IB n="refresh" title="Look at the assets folder again" onClick={() => (void loadAssets(film.path), void loadMade(film.path))} disabled={!film.path} />
        <span class="inf">{bin()?.busy ? "Working…" : "Drop files here"}</span>
      </div>
    </DockFrame>
  );
}
