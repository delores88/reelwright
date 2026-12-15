// "Download voice and video tools" (till 0.9.1 "Get the film engine"): the first-launch step (docs/LISTING.md gate G2).
// The installer carries the engine programs; the narrator's voice model and
// FFmpeg download once. This screen says what is needed (names, sizes, where
// each comes from, its license), downloads with progress, Cancel and Resume,
// and shows a clear error card. It fills the window's body like a workspace,
// inside the same title bar and status bar; nothing here opens a window.
import { For, onCleanup, onMount, Show } from "solid-js";
import { film } from "../state/film";
import { setUi } from "../state/ui";
import { bytesText } from "../engine/slice4";
import { cancelDownload, checkEngine, downloadEngine, keptBytes, setSetup, setup } from "../state/slice4";
import { I } from "../ui/icons";

/** The component manager's phases, in words. */
const PHASE: Record<string, string> = { check_cache: "Checking what is already here:", download: "Downloading", verify: "Checking", unpack: "Unpacking", install: "Installing", active: "Switching to the new set:" };

export default function Setup() {
  const s = () => setup.status;
  const missing = () => s()?.needs.filter((n) => !n.present) ?? [];
  const received = () => missing().reduce((sum, n) => sum + Math.min(n.bytes, keptBytes(n.id)), 0);
  const total = () => s()?.missing_bytes ?? 0;
  const busy = () => setup.phase === "downloading" || setup.phase === "cancelling";
  const resumable = () => !busy() && received() > 0 && received() < total();
  // The room the download and install take (rw_studio::engine_setup): the downloads still to come, kept in
  // the cache, plus each part's installed copy. A pinned build's status without the figure keeps the old guess.
  const needed = () => s()?.space_needed ?? total() * 1.6;
  const enough = () => s()?.free_bytes == null || (s()!.free_bytes ?? 0) >= needed();
  const leave = () => {
    setSetup({ open: false, skipped: true });
    // Back to where you were; with no film open that is the Library.
    if (!film.path) setUi("view", "library");
  };
  // Escape is "Not now" (or "Open Reelwright" once everything is here); never during a download.
  const onKey = (e: KeyboardEvent) => {
    if (e.key !== "Escape" || e.defaultPrevented || busy() || document.querySelector(".dlg, .pop.ov")) return;
    e.preventDefault();
    if (s()?.ready) setSetup("open", false);
    else leave();
  };
  onMount(() => window.addEventListener("keydown", onKey));
  onCleanup(() => window.removeEventListener("keydown", onKey));
  return (
    <div class="col grow setupw" data-screen="setup">
      <div class="surf setup">
        <div class="sh">
          <span class="sm">
            <I n="download" />
          </span>
          <div>
            <h2>Download voice and video tools</h2>
            <p class="muted">
              <Show
                when={s()?.ready}
                fallback={
                  <Show when={missing().length} fallback={<>The downloads are here, but this copy of Reelwright is missing one of its own programs.</>}>
                    Reelwright needs {missing().length === 1 ? "one more part" : `${missing().length} more parts`} before it can make a film. They download once, {bytesText(total())} in all, and stay on this computer.
                  </Show>
                }
              >
                Everything Reelwright needs to make films is on this computer.
              </Show>
            </p>
          </div>
        </div>

        <div class="needs">
          <For each={s()?.needs ?? []}>
            {(n) => {
              const p = () => setup.progress[n.id];
              const got = () => Math.min(n.bytes, keptBytes(n.id));
              return (
                <div class="need" data-need={n.role} classList={{ here: n.present }}>
                  <span class="nst" title={n.present ? "On this computer" : "To download"}>
                    <I n={n.present ? "check" : "download"} s="s" />
                  </span>
                  <div class="nb">
                    <div class="nt">
                      <b>{n.name}</b>
                      <span class="muted" title={n.version}>{/^[0-9a-f]{40}$/.test(n.version) ? `revision ${n.version.slice(0, 8)}` : n.version}</span>
                      <span class="grow" />
                      <span class="num">{n.present ? "On this computer" : bytesText(n.bytes)}</span>
                    </div>
                    <div class="muted">{n.purpose}.</div>
                    <div class="faint nf">
                      <For each={n.files}>{(f, i) => <>{i() ? " · " : ""}<span class="mono">{f.name}</span> {bytesText(f.bytes)}</>}</For>
                    </div>
                    <div class="faint">
                      From {n.source} ({n.host}) · {n.license}
                      <Show when={n.present && n.found_by}>
                        {" · "}
                        <span data-found>
                          found {n.found_by === "PATH" ? "already installed on this computer" : `as ${n.found_by}`}
                          {n.found_version ? `, version ${n.found_version}` : ""}
                        </span>
                      </Show>
                    </div>
                    {/* An FFmpeg older than 9.0 was passed over: the timeline's effects are measured on 9.0 and later. */}
                    <Show when={!n.present && n.too_old}>
                      <div class="faint" data-too-old>
                        Found {n.too_old}. Reelwright needs FFmpeg 9.0 or later. Download installs {n.version.split(" ")[0]}.
                      </div>
                    </Show>
                    <Show when={!n.present && n.installed_version}>
                      <div class="faint" data-older>
                        An older version is on this computer ({/^[0-9a-f]{40}$/.test(n.installed_version!) ? `revision ${n.installed_version!.slice(0, 8)}` : n.installed_version}). This downloads the one listed here and switches to it.
                      </div>
                    </Show>
                    <Show when={!n.present && (busy() || got() > 0)}>
                      <div class="nprog">
                        <span class="bar">
                          <i style={{ width: `${Math.round((got() / n.bytes) * 100)}%` }} />
                        </span>
                        <span class="num faint">
                          {!busy() ? "Kept" : PHASE[p()?.phase ?? ""] ?? "Downloading"} {bytesText(got())} of {bytesText(n.bytes)}
                          {/* The host the component manager names now: the chosen source, or where a redirect led. */}
                          <Show when={busy() && (p()?.source_host ?? n.host)}>
                            {" "}from <span class="mono" data-source-host>{p()?.source_host ?? n.host}</span>
                            {p()?.source_kind === "response" && p()?.source_host && p()!.source_host !== n.host ? ` (redirected from ${n.host})` : ""}
                            {(p()?.mirror ?? 0) > 0 ? ` (source ${p()!.mirror + 1})` : ""}
                          </Show>
                        </span>
                      </div>
                    </Show>
                  </div>
                </div>
              );
            }}
          </For>
        </div>

        <div class="faint ctrust" data-trust={s()?.catalog.trust ?? "none"}>
          <I n="shield" s="s" />
          <span>
            <Show
              when={s()?.catalog.accepted}
              fallback={<>The download catalog could not be read{s()?.catalog.problem ? `: ${s()!.catalog.problem}` : "."} The sizes shown are the release's pinned ones.</>}
            >
              <Show
                when={s()!.catalog.trust !== "pinned"}
                fallback={
                  <>
                    Download catalog, generation {s()!.catalog.generation}: the component manager accepts only the catalog this copy of Reelwright was built with
                    <Show when={s()!.catalog.sha256}>
                      {" "}(SHA-256 <span class="mono" data-catalog-sha256 title={s()!.catalog.sha256!}>{s()!.catalog.sha256!.slice(0, 16)}…</span>)
                    </Show>
                    .
                  </>
                }
              >
                Signed catalog, generation {s()!.catalog.generation}: the component manager verified it with the{" "}
                {s()!.catalog.trust === "production" ? "publisher's production key" : "development key, which only development builds trust; a release build accepts only the catalog it was built with"}
                <Show when={s()!.catalog.key_id}>
                  {" "}(<span class="mono" data-key-id title={s()!.catalog.key_id!}>{s()!.catalog.key_id!.slice(0, 23)}…</span>)
                </Show>
                .
              </Show>
            </Show>
          </span>
        </div>

        <Show when={(s()?.reinstall.length ?? 0) > 0}>
          <div class="callout" data-reinstall>
            <I n="alert" s="s" />
            <span>
              This copy of Reelwright is missing {s()!.reinstall.join(", ")}. A download cannot fix that: reinstall Reelwright.
            </span>
          </div>
        </Show>

        <Show when={setup.error}>
          {(e) => (
            <div class="callout err" role="alert" data-setup-error>
              <I n="alert" s="s" />
              <span>
                <b>{e().title}.</b> {e().detail} <span class="muted">{e().fix}</span>
              </span>
            </div>
          )}
        </Show>
        <Show when={setup.phase === "stopped"}>
          <div class="callout" role="status" data-setup-stopped>
            <I n="pause" s="s" />
            <span>
              Download stopped. {received() > 0 ? `${bytesText(received())} already here are kept; Resume carries on from there.` : "Nothing was kept."}
            </span>
          </div>
        </Show>

        <div class="sfoot">
          <span class="faint">
            Saved in <span class="mono">{s()?.store ?? "Reelwright's components folder"}</span>
            <Show when={s()?.free_bytes != null}> · {bytesText(s()!.free_bytes!)} free there</Show>
            <Show when={!s()?.ready && needed() > 0}>
              <span data-space-needed={needed()}> · needs {bytesText(needed())} free to download and install</span>
            </Show>
            <Show when={!enough()}>
              <span data-not-enough> · not enough room: free {bytesText(needed() - (s()!.free_bytes ?? 0))} more on this drive</span>
            </Show>
          </span>
          <span class="grow" />
          <Show
            when={!s()?.ready}
            fallback={
              <button type="button" class="pbn big" onClick={() => setSetup("open", false)}>
                Open Reelwright
              </button>
            }
          >
            <button type="button" class="tbn pl" onClick={leave} disabled={busy()} title="Open the Library now; making a film waits for the engine">
              Not now
            </button>
            <button type="button" class="tbn ol" onClick={() => void checkEngine(false)} disabled={busy()}>
              Check again
            </button>
            <Show
              when={busy()}
              fallback={
                <button type="button" class="pbn big" data-action="download" onClick={() => void downloadEngine()} disabled={!enough() || !missing().length}>
                  <I n="download" s="s" />
                  {resumable() ? `Resume (${bytesText(total() - received())} left)` : setup.phase === "failed" ? "Try again" : `Download ${bytesText(total())}`}
                </button>
              }
            >
              <span class="num muted">
                {bytesText(received())} of {bytesText(total())}
              </span>
              <button type="button" class="tbn ol" data-action="cancel-download" onClick={() => void cancelDownload()} disabled={setup.phase === "cancelling"}>
                {setup.phase === "cancelling" ? "Stopping…" : "Cancel"}
              </button>
            </Show>
          </Show>
        </div>
      </div>
    </div>
  );
}
