// The Music and Cut review areas (BRIEF item 4). Each shows exactly what the
// film engine presented for that step (its content, from the make that
// stopped or `rw film review`), and ends in Ask for changes or Approve with
// the engine's own revision (StageGate.tsx).
//
// Music: the soundtrack the engine presented (its mix and music tracks, or
// the narration alone), with Play the mix (`rw film mix-preview`, Sound.tsx)
// before Approve. Approve sends the played preview's revision when it is the
// presented one; a mix changed since then has to be made again to present it.
// Cut: the finished film (out/film.mp4) with its length and fingerprint, the
// scene renders it was joined from, and the soundtrack.
import { createSignal, For, onCleanup, Show } from "solid-js";
import { isPreview, mediaUrl } from "../engine";
import { film } from "../state/film";
import { jobFor } from "../state/jobs";
import { closeReview, review } from "../state/review";
import { I } from "../ui/icons";
import { ModeSwitch } from "./Player";
import { GateActions, GateNote } from "./StageGate";
import { GateMix, gateMixChanged, gateRevision } from "./Sound";

type Clip = { scene_id?: string; path?: string; sha256?: string };
const obj = (v: unknown): Record<string, unknown> => (v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {});
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
/** A path the engine reported inside the film ("voice/scenes/s01.wav") as a file on disk. */
const inFilm = (rel: string) => `${film.path}\\${rel.replace(/\//g, "\\")}`;
const mmss = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;

/** The soundtrack as presented: the mix, its music tracks and the narration's scene clips. */
function soundtrack(content: Record<string, unknown>) {
  const narration = obj(content.narration);
  const clips = list(narration.scenes) as Clip[];
  const timeline = obj(narration.timeline);
  const ends = list(timeline.scenes).map((s) => Number(obj(s).end) || 0);
  return { mix: String(content.mix ?? ""), tracks: list(content.music_tracks), clips, seconds: ends.length ? Math.max(...ends) : null };
}

/** How the presented mix sets its levels: Auto ducks under the narration, Manual is the user's own. */
const mixMode = (mix: unknown) => (obj(mix).mode === "manual" ? "by hand (Manual)" : "automatically (Auto: -14 LUFS, ducked under narration)");

/** One player for the narration clips; muted in the browser preview, one at a time. */
const player = typeof Audio !== "undefined" ? new Audio() : null;
const [playing, setPlaying] = createSignal<string | null>(null);
if (player) player.onended = player.onpause = () => setPlaying(null);
function playClip(rel: string) {
  if (!player || !film.path) return;
  if (playing() === rel) return player.pause();
  player.muted = isPreview();
  player.src = mediaUrl({ path: inFilm(rel), bytes: 0, modified_ms: 0 });
  setPlaying(rel);
  void player.play().catch(() => setPlaying(null));
}

function Narration(props: { clips: Clip[] }) {
  return (
    <div class="stl">
      <For each={props.clips}>
        {(c, i) => (
          <div class="stc" data-scene={c.scene_id}>
            <button type="button" class="pl2" aria-label={`Play scene ${c.scene_id}'s narration`} onClick={() => c.path && playClip(c.path)}>
              <I n={playing() === c.path ? "pause" : "play"} s="xs" />
            </button>
            <span class="num faint">{String(i() + 1).padStart(2, "0")}</span>
            <span class="ell">{c.path}</span>
            <span class="num faint" title={c.sha256}>
              {(c.sha256 ?? "").slice(0, 12)}
            </span>
          </div>
        )}
      </For>
    </div>
  );
}

function Header(props: { title: string; meta?: string }) {
  return (
    <div class="rvh">
      <button type="button" class="tbn pl" title="Back to the film (Esc)" onClick={closeReview}>
        <I n="cl" s="s" />
        Back to the film
      </button>
      <h1>{props.title}</h1>
      <Show when={props.meta}>
        <span class="meta">{props.meta}</span>
      </Show>
      <span class="grow" />
      <ModeSwitch />
    </div>
  );
}

function Waiting(props: { what: string }) {
  return (
    <div class="docin">
      <div class="tsub">{jobFor(film.path) ? `The film is being made; ${props.what} shows here when it is ready.` : (review.gateWhy[review.area === "cut" ? "cut" : "music"] ?? "Reading what the film engine presented…")}</div>
    </div>
  );
}

export function ReviewMusic() {
  onCleanup(() => player?.pause());
  const g = () => review.gates.music;
  const s = () => soundtrack(g()?.content ?? {});
  const none = () => s().mix === "narration_only" && !s().tracks.length;
  return (
    <div class="surf rv stg music" data-area="music">
      <Header title="Music" meta={g() ? (none() ? "narration only" : `${s().tracks.length} track${s().tracks.length === 1 ? "" : "s"}`) : undefined} />
      <Show when={g()} fallback={<Waiting what="the music" />}>
        <div class="stbody">
          <GateMix />
          <Show
            when={none()}
            fallback={
              <div class="callout" data-music="tracks">
                <I n="sound" s="s" />
                <span>
                  The soundtrack has {s().tracks.length} track{s().tracks.length === 1 ? "" : "s"} under the narration, mixed {mixMode(g()?.content?.mix)}.
                </span>
              </div>
            }
          >
            <div class="callout" data-music="none">
              <I n="sound" s="s" />
              <span>
                <b>This film has no music track.</b> The soundtrack is the narration alone. Add music to put a track under it, or approve to go on without music.
              </span>
            </div>
          </Show>
          <div class="sech2">
            The narration it plays <span>{s().clips.length} scene{s().clips.length === 1 ? "" : "s"}{s().seconds ? ` · ${mmss(s().seconds!)}` : ""}</span>
          </div>
          <Narration clips={s().clips} />
        </div>
      </Show>
      <GateNote stage="music" />
      <div class="rvf">
        <div class="sum">
          <span>{g() ? (none() ? "No music track" : `${s().tracks.length} track${s().tracks.length === 1 ? "" : "s"}`) : "No music to review yet"}</span>
        </div>
        <span class="grow" />
        <GateActions stage="music" ask="the music" revision={gateRevision()} disabled={gateMixChanged()} />
      </div>
    </div>
  );
}

export function ReviewCut() {
  onCleanup(() => player?.pause());
  const g = () => review.gates.cut;
  const c = () => obj(g()?.content);
  const f = () => obj(c().film);
  const renders = () => Object.entries(obj(c().scene_renders));
  const s = () => soundtrack(obj(c().soundtrack));
  const duration = () => Number(f().duration) || 0;
  return (
    <div class="surf rv stg cut" data-area="cut">
      <Header title="Cut" meta={g() ? `${mmss(duration())} · ${renders().length} scene${renders().length === 1 ? "" : "s"}` : undefined} />
      <Show when={g()} fallback={<Waiting what="the cut" />}>
        <div class="stbody cutb">
          <div class="cutv">
            {/* The film's own file, when the Library reads it (film_media); its fingerprint is the engine's, beside it. */}
            <Show
              when={film.media?.film}
              fallback={
                <div class="cutph">
                  <I n="cut" s="s" />
                  <span>{String(f().path ?? "")}</span>
                </div>
              }
            >
              {(m) => <video src={mediaUrl(m())} controls muted={isPreview()} preload="metadata" playsinline />}
            </Show>
          </div>
          <div class="cutf">
            <div class="kv">
              <span>File</span>
              <b class="ell">{String(f().path ?? "")}</b>
            </div>
            <div class="kv">
              <span>Length</span>
              <b class="num">{duration() ? `${duration().toFixed(2)} s` : "unknown"}</b>
            </div>
            <div class="kv" title={String(f().sha256 ?? "")}>
              <span>Fingerprint</span>
              <b class="num">{String(f().sha256 ?? "").slice(0, 16)}</b>
            </div>
            <div class="kv">
              <span>Soundtrack</span>
              <b>{s().mix === "narration_only" && !s().tracks.length ? "narration only, no music track" : `${s().tracks.length} music tracks`}</b>
            </div>
            <div class="sech2">
              Joined from <span>{renders().length} scene render{renders().length === 1 ? "" : "s"}</span>
            </div>
            <div class="stl">
              <For each={renders()}>
                {([id, sha]) => (
                  <div class="stc" data-scene={id}>
                    <span class="num">{id}</span>
                    <span class="ell faint">render\{id}.mp4</span>
                    <span class="num faint" title={String(sha)}>
                      {String(sha).slice(0, 12)}
                    </span>
                  </div>
                )}
              </For>
            </div>
          </div>
        </div>
      </Show>
      <GateNote stage="cut" />
      <div class="rvf">
        <div class="sum">
          <span>{g() ? `The finished film, ${mmss(duration())}` : "Nothing to review yet"}</span>
        </div>
        <span class="grow" />
        <GateActions stage="cut" ask="the cut" />
      </div>
    </div>
  );
}
