// The Review screen (0.9.2): several films in one place. The films on the left, each with its
// picture, name, length and shape; one player in the middle that plays the picked film's latest
// preview whole (any shape, letterboxed, never cropped); on the right, Approve or Needs changes with
// a note for the film's chat, and how far the review has got. Everything is on screen: no menus.
// Keys: J, K and L shuttle, Space plays or pauses, the Up and Down arrows go to the film before or after.
import { createEffect, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import type { LibFilm } from "../engine";
import { mmss } from "../state/film";
import { APPROVAL_WORD } from "../state/film02";
import { lib } from "../state/library";
import { aspectOf, closeReview, current, go, keepPosition, newerPreview, next, positionOf, previous, readyFilms, review, reviewFilms, rv, secondsOf, setRv } from "../state/filmreview";
import { seedOf, thumb } from "../ui/art";
import { I } from "../ui/icons";

const picture = (f: LibFilm) => (f.poster != null ? thumb(f.poster, f.name) : thumb(seedOf(f.name) % 17, f.name, seedOf(f.project ?? "") % 6));
const len = (f: LibFilm) => {
  const s = secondsOf(f);
  return s ? mmss(s) : "";
};

/**
 * A film's review as a small mark (the Library's cards and list too): Approved, or Needs changes with the note on hover.
 * `older` (the Review screen knows it): the film's preview was made after the review, so an approval isn't of what plays now.
 */
export function ApprovalMark(props: { f: LibFilm; older?: boolean }) {
  const old = (a: string) => !!props.older && a === "approved";
  return (
    <Show when={props.f.approval}>
      {(a) => (
        <span
          class={`apv ${a() === "approved" && !old(a()) ? "apv-yes" : "apv-chg"}`}
          data-approval={a()}
          data-older={old(a()) ? "" : undefined}
          title={old(a()) ? "Approved before the newest preview was made. Watch it and review it again." : a() === "approved" ? "Approved in Review" : `Needs changes: ${props.f.approval_note ?? ""}`}
        >
          <I n={a() === "approved" && !old(a()) ? "check" : "edit"} s="xs" />
          {old(a()) ? "Approved earlier" : APPROVAL_WORD[a()]}
        </span>
      )}
    </Show>
  );
}

function FilmList() {
  return (
    <div class="rvl" role="listbox" aria-label="Films to review">
      <For each={reviewFilms()}>
        {(f, i) => (
          <button
            type="button"
            role="option"
            class="rvf"
            classList={{ on: i() === rv.at }}
            aria-selected={i() === rv.at}
            data-film={f.name}
            title={`Play ${f.name}`}
            onClick={() => go(i())}
          >
            <span class="rvt">
              <Show when={lib.posters[f.path]} fallback={<span class="phs" innerHTML={picture(f)} />}>
                {(url) => <img class="phs real" src={url()} alt="" draggable={false} />}
              </Show>
            </span>
            <span class="rvm">
              <b class="ell" dir="auto">{f.name}</b>
              <span class="faint num">{[len(f), aspectOf(f)].filter(Boolean).join(" · ")}</span>
              <ApprovalMark f={f} older={newerPreview(f)} />
            </span>
          </button>
        )}
      </For>
    </div>
  );
}

/** The player: the film's preview whole, in any shape. */
function Stage() {
  let video: HTMLVideoElement | undefined;
  const [playing, setPlaying] = createSignal(false);
  const [time, setTime] = createSignal(0);
  const [length, setLength] = createSignal(0);
  const [speed, setSpeed] = createSignal(1);
  let rewind = 0;
  const f = () => current();
  const src = () => (f() ? rv.sources[f()!.path] : undefined);
  const stopRewind = () => {
    cancelAnimationFrame(rewind);
    rewind = 0;
  };
  const pause = () => {
    stopRewind();
    video?.pause();
    setSpeed(1);
  };
  const play = (rate = 1) => {
    // Nothing plays for a film with no preview (never the film before's, 0.9.2 review).
    if (!video || !src()) return;
    stopRewind();
    setSpeed(rate);
    if (rate > 0) {
      video.playbackRate = rate;
      void video.play().catch(() => {});
      return;
    }
    // Backwards (J): the picture steps back at the speed asked, as the player's J does.
    video.pause();
    setPlaying(true);
    let last = performance.now();
    const step = (now: number) => {
      if (!video) return;
      video.currentTime = Math.max(0, video.currentTime + ((now - last) / 1000) * rate);
      last = now;
      if (video.currentTime <= 0) return pause(), setPlaying(false);
      rewind = requestAnimationFrame(step);
    };
    rewind = requestAnimationFrame(step);
  };
  /** Playing now, as the video has it (its play event may not have come in yet). */
  const isPlaying = () => !!video && (!video.paused || !!rewind);
  const toggle = () => (isPlaying() ? (pause(), setPlaying(false)) : play(1));
  const shuttle = (key: "J" | "K" | "L") => {
    if (key === "K" || !src()) return pause(), setPlaying(false);
    const dir = key === "L" ? 1 : -1;
    const cur = isPlaying() ? speed() : 0;
    play(Math.sign(cur) === dir ? Math.min(4, Math.abs(cur) * 2) * dir : dir);
  };
  // A film picked: its preview, from where it was left.
  /** Back to back: the film that plays as soon as its preview is loaded. Only that film: one picked by hand doesn't start on its own. */
  let autoplayFor: string | null = null;
  /** Back to back: the film that ended while its note was being written; the next one plays when the note is sent or put away. */
  let heldAt: string | null = null;
  /** The film whose preview the player has loaded: until then its times aren't that film's place. */
  let loadedFor: string | null = null;
  /** Back to back, from the film at `from`: the next film that has something to watch plays; a film with no preview is passed over. */
  const playNext = (from: number) => {
    const i = rv.paths.findIndex((p, n) => n > from && rv.sources[p] !== null);
    autoplayFor = i < 0 ? null : rv.paths[i];
    if (i >= 0) go(i);
  };
  /** What the player should hold: the film's preview file as it is now (a new render of the same film is another). */
  const holds = () => {
    const s = src();
    return s ? `${s.url}
${s.modified_ms}` : s;
  };
  createEffect(
    on(holds, (now, was) => {
      const s = src();
      if (!video || now === was) return;
      // The film being left keeps where it was.
      if (loadedFor) keepPosition(loadedFor, video.currentTime);
      loadedFor = null;
      pause();
      setPlaying(false);
      setTime(0);
      setLength(0);
      if (s) video.src = s.url;
      else {
        // No preview (or still looked for): the film before's picture goes; taking the address away alone leaves it loaded.
        video.removeAttribute("src");
        video.load();
      }
    }),
  );
  // Back to back came to a film that turns out to have no preview: on to the next one that has.
  createEffect(() => {
    const film = f();
    if (film && autoplayFor === film.path && src() === null) playNext(rv.at);
  });
  // A film picked by hand ends what back to back was waiting to do.
  createEffect(
    on(
      () => f()?.path,
      (path) => {
        if (autoplayFor && autoplayFor !== path) autoplayFor = null;
        if (heldAt && heldAt !== path) heldAt = null;
      },
    ),
  );
  // Needs changes: the film waits where the note is about. When the note is sent or put away, a film
  // that ended meanwhile hands over to the next one.
  createEffect(
    on(
      () => !!(f() && rv.writing[f()!.path]),
      (writing) => {
        if (writing) return pause(), setPlaying(false);
        const film = f();
        if (film && heldAt === film.path && rv.backToBack) playNext(rv.at);
        heldAt = null;
      },
      { defer: true },
    ),
  );
  const loaded = () => {
    if (!video || !f()) return;
    setLength(video.duration || 0);
    const at = positionOf(f()!.path);
    video.currentTime = at < (video.duration || 0) - 0.25 ? at : 0;
    setTime(video.currentTime);
    loadedFor = f()!.path;
    const start = autoplayFor === loadedFor;
    autoplayFor = null;
    if (start) play(1);
  };
  const ended = () => {
    setPlaying(false);
    if (f()) keepPosition(f()!.path, 0);
    // Back to back: the next film plays when this one ends. Not while this film's note is being written:
    // the note box stays with its film, and the next one plays when the note is sent or put away.
    if (!rv.backToBack || !f()) return;
    if (rv.writing[f()!.path]) heldAt = f()!.path;
    else playNext(rv.at);
  };
  /** Typing goes to the box it is typed in. The seek bar and the tick box take no typing, and keep the focus after a click: the keys stay the player's there. */
  const typing = (t: EventTarget | null) =>
    t instanceof HTMLTextAreaElement || (t instanceof HTMLElement && t.isContentEditable) || (t instanceof HTMLInputElement && !["range", "checkbox", "radio", "button"].includes(t.type));
  const onKey = (e: KeyboardEvent) => {
    if (e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey || typing(e.target) || document.querySelector(".pop.ov, .dlg")) return;
    const k = e.key.length === 1 ? e.key.toUpperCase() : e.key;
    if (k === "J" || k === "K" || k === "L") shuttle(k);
    else if (k === " ") toggle();
    else if (k === "ArrowDown") next();
    else if (k === "ArrowUp") previous();
    else if (k === "Escape") closeReview();
    else return;
    // These keys are the Review player's here: the open film's player (the app's own J K L and Space) stays as it is.
    e.preventDefault();
    e.stopPropagation();
  };
  // Before the app's shortcuts, which drive the open film's player with the same keys.
  onMount(() => window.addEventListener("keydown", onKey, true));
  onCleanup(() => {
    window.removeEventListener("keydown", onKey, true);
    stopRewind();
    if (video && f() && loadedFor === f()!.path) keepPosition(f()!.path, video.currentTime);
  });
  return (
    <div class="rvp">
      <div class="rvs" data-stage>
        <video
          ref={video}
          playsinline
          classList={{ none: !src() }}
          onLoadedMetadata={loaded}
          onPlay={() => setPlaying(true)}
          onPause={() => !rewind && setPlaying(false)}
          onTimeUpdate={() => {
            setTime(video!.currentTime);
            if (f() && loadedFor === f()!.path) keepPosition(f()!.path, video!.currentTime);
          }}
          onEnded={ended}
          onClick={toggle}
        />
        <Show when={f() && src() === null}>
          <div class="rvnone">
            <b>No preview yet</b>
            <span>This film has nothing rendered to watch. Open it and ask its chat for a render.</span>
          </div>
        </Show>
        <Show when={src()}>
          {(s) => (
            <div class="ov rvsrc" title={`Playing ${s().file}`}>
              {s().file}
              <Show when={playing() && speed() !== 1}>
                <b> · {speed() > 0 ? `${speed()}×` : `◀ ${-speed()}×`}</b>
              </Show>
            </div>
          )}
        </Show>
      </div>
      <div class="rvc">
        <button type="button" class="tbn ol" title="The film before (Up arrow)" disabled={rv.at === 0} onClick={previous}>
          <I n="cu" s="s" />
          Previous
        </button>
        <button type="button" class="ib big" data-play title={playing() ? "Pause (Space or K)" : "Play (Space or L)"} disabled={!src()} onClick={toggle}>
          <I n={playing() ? "pause" : "play"} />
        </button>
        <span class="num rvtime" title="Where the film is, and its length">
          {mmss(time())} / {mmss(length())}
        </span>
        <input
          type="range"
          class="rvseek"
          aria-label="Where the film is"
          title="Drag to move through the film"
          min="0"
          max={length() || 0}
          step="0.01"
          value={time()}
          disabled={!src()}
          onInput={(e) => {
            if (!video) return;
            video.currentTime = Number(e.currentTarget.value);
            setTime(video.currentTime);
          }}
        />
        <button type="button" class="tbn ol" title="The film after (Down arrow)" disabled={rv.at >= rv.paths.length - 1} onClick={next}>
          Next
          <I n="cd" s="s" />
        </button>
        <label class="rvb2b" title="When a film ends, the next one plays">
          <input type="checkbox" checked={rv.backToBack} onChange={(e) => setRv("backToBack", e.currentTarget.checked)} />
          Play back to back
        </label>
      </div>
      <div class="rvkeys faint">J K L shuttle · Space plays or pauses · Up and Down arrows: the film before or after</div>
    </div>
  );
}

/** Approve, or Needs changes with a note for the film's chat. */
function Decide() {
  const f = () => current();
  // Each film has its own note box and its own words: another film playing (picked, or back to back)
  // leaves them as they are, and they are there again when the film comes back.
  const writing = () => !!(f() && rv.writing[f()!.path]);
  const setWriting = (on: boolean) => f() && setRv("writing", f()!.path, on || undefined);
  const note = () => (f() ? (rv.drafts[f()!.path] ?? "") : "");
  const setNote = (text: string) => f() && setRv("drafts", f()!.path, text);
  const send = async () => {
    const film = f();
    const text = note();
    if (!film || !text.trim()) return;
    await review(film, "changes", text);
    if (!rv.errors[film.path]) setRv("writing", film.path, undefined);
  };
  /** Nothing to watch: there is nothing to approve yet. Undefined while the preview is looked for. */
  const nothing = () => (f() ? rv.sources[f()!.path] === null : false);
  const looking = () => (f() ? rv.sources[f()!.path] === undefined : false);
  const waiting = () => (f() ? rv.notes[f()!.path] : undefined);
  return (
    <div class="rvd">
      <Show when={f()}>
        {(film) => (
          <>
            <div class="rvh">
              <h2 class="ell" dir="auto" title={film().name}>
                {film().name}
              </h2>
              <span class="faint">
                {rv.at + 1} of {rv.paths.length}
              </span>
            </div>
            <div class="rvnow">
              <Show when={film().approval} fallback={<span class="faint">Not reviewed yet</span>}>
                <ApprovalMark f={film()} older={newerPreview(film())} />
              </Show>
            </div>
            <Show when={newerPreview(film())}>
              <div class="faint rvsent" data-newer>
                {film().approval === "approved" ? "A newer preview was made after you approved this film. Watch it and review it again." : "A new preview was made after your note. Watch it and review it again."}
              </div>
            </Show>
            <Show when={film().approval === "approved" && nothing()}>
              <div class="faint rvsent" data-unrendered>
                Marked approved, but it has nothing rendered to post yet.
              </div>
            </Show>
            <Show when={film().approval === "changes" && film().approval_note}>
              <div class="rvnote" data-note>
                {film().approval_note}
              </div>
            </Show>
            <Show when={waiting()}>
              <div class="faint rvsent" data-sent={waiting()}>
                {waiting() === "sent" ? "Sent to the film's chat. It's in the film's chat history." : "Waiting to go to the film's chat: it goes when the message running now ends."}
              </div>
            </Show>
            <Show when={rv.kept[film().path]}>
              <div class="faint rvsent" data-kept>
                Kept your review: the film's chat changed it, and you set it here.
              </div>
            </Show>
            <Show when={rv.errors[film().path]}>
              <div class="rverr" role="alert">
                {rv.errors[film().path]}
              </div>
            </Show>
            <div class="rvact">
              <button
                type="button"
                class="pbn"
                data-approve
                title={nothing() ? "Nothing to approve yet: this film has no preview to watch" : looking() ? "Looking for this film's preview" : "This film is ready to post"}
                disabled={nothing() || looking()}
                onClick={() => void review(film(), "approved")}
              >
                <I n="check" s="s" />
                Approve
              </button>
              <button type="button" class="tbn ol" data-changes title="Say what to change; the note goes to the film's chat" onClick={() => setWriting(true)}>
                <I n="edit" s="s" />
                Needs changes
              </button>
            </div>
            <Show when={writing()}>
              <div class="rvwrite">
                <textarea
                  rows="4"
                  placeholder="What needs changing? It goes to the film's chat."
                  aria-label="What needs changing"
                  title="What needs changing; it goes to the film's chat as your request"
                  value={note()}
                  onInput={(e) => setNote(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && e.ctrlKey) void send();
                    if (e.key === "Escape") setWriting(false);
                  }}
                  data-for={film().name}
                  ref={(el) => setTimeout(() => el.focus())}
                />
                <div class="row">
                  <button type="button" class="pbn" data-send title="Mark it Needs changes and send the note to the film's chat (Ctrl+Enter)" disabled={!note().trim()} onClick={() => void send()}>
                    <I n="newchat" s="s" />
                    Send to the chat
                  </button>
                  <button type="button" class="tbn" title="Keep the review as it is (Esc)" onClick={() => setWriting(false)}>
                    Cancel
                  </button>
                </div>
              </div>
            </Show>
          </>
        )}
      </Show>
      <div class="rvsum" data-summary>
        <div class="sec">
          {readyFilms().length} of {reviewFilms().length} approved
        </div>
        <div class="sec sm">Ready to post</div>
        <For each={readyFilms()} fallback={<div class="faint">None yet. Approve a film and it's listed here.</div>}>
          {(a) => (
            <div class="dr rvready" title={a.name}>
              <I n="check" s="xs" />
              <span class="ell" dir="auto">
                {a.name}
              </span>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}

export default function ReviewView() {
  return (
    <div class="surf rvw" data-review>
      <div class="libh">
        <button type="button" class="tbn ol" data-leave title="Back to the Library (Esc)" onClick={closeReview}>
          <I n="cl" s="s" />
          Library
        </button>
        <h1>Review</h1>
        <span class="meta">
          {reviewFilms().length} films · {readyFilms().length} approved
        </span>
      </div>
      <div class="rvbody">
        <FilmList />
        <Stage />
        <Decide />
      </div>
    </div>
  );
}
