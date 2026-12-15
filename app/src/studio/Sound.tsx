// Sound and the mixer (0.2, 0.2.1): the Audio mixer dock (Auto or Manual,
// like the other settings) with the narration bus and music, effects,
// ambience and recording tracks, each with level, mute, solo and pan; the
// Add sound picker (Openverse search with credits, Get from Pixabay with the
// user's own Claude or Codex session, an import of your own, licensed or
// Pixabay file, or a Recorder clip); Remove (rw music remove); and the mix
// preview the music review plays before it is approved. Everything is the
// film engine's: `rw music …`, `rw film mix` and `rw film mix-preview`
// (state/sound.ts). The played preview's revision is what Approve sends, so
// what is approved is what was heard.
import { createEffect, createSignal, For, Match, on, onCleanup, Show, Switch } from "solid-js";
import { isPreview, mediaUrl, studio, type MediaRef } from "../engine";
import type { MixKeyframe, MusicAsset, MusicCandidate, MusicRights, MusicSearch, PixabayAsk, SoundKind } from "../engine/sound";
import { sound as engine } from "../engine/sound";
import { s4, type ClipView } from "../engine/slice4";
import { film } from "../state/film";
import { addMusic, clipsOf, editFilm, forCredit, forgetMusicPlace, onTimeline, placeSound, takeOffTimeline } from "../state/addmusic";
import { review, setReview } from "../state/review";
import {
  addToMix,
  assetOf,
  busyFilm,
  CAPS,
  dbText,
  fromDb,
  getTrack,
  importClip,
  importTrack,
  KIND_WORDS,
  loadSound,
  makePreview,
  mixKey,
  panText,
  PIXABAY_QUERY,
  pixabayRunning,
  pixabayTrack,
  pickerOpen,
  removeFromFilm,
  setKeyframes,
  setMode,
  setNarration,
  setPickerOpen,
  setSnd,
  setTrack,
  snd,
  toDb,
  type PickerTab,
} from "../state/sound";
import { Modal } from "../shell/dialogs";
import { confirm, setConfirm, tell } from "../shell/actions";
import { I, IB } from "../ui/icons";
import "../styles/sound.css";

/* ------------------------------------------------------------ one player */

const audio = typeof Audio !== "undefined" ? new Audio() : null;
/** What is playing: a search result's id, a track's asset id, or "mix". */
export const [nowPlaying, setNowPlaying] = createSignal<string | null>(null);
if (audio) {
  audio.onended = audio.onpause = () => setNowPlaying(null);
  audio.onerror = () => {
    if (nowPlaying()) tell("That audio could not be played on this computer.");
    setNowPlaying(null);
  };
}
// The browser preview has no audio files: it plays a second of silence in their place.
let silence = "";
function silent(): string {
  if (silence) return silence;
  const rate = 8000;
  const n = rate;
  const buf = new ArrayBuffer(44 + n);
  const v = new DataView(buf);
  const w = (o: number, s: string) => [...s].forEach((c, i) => v.setUint8(o + i, c.charCodeAt(0)));
  w(0, "RIFF"), v.setUint32(4, 36 + n, true), w(8, "WAVEfmt "), v.setUint32(16, 16, true), v.setUint16(20, 1, true), v.setUint16(22, 1, true);
  v.setUint32(24, rate, true), v.setUint32(28, rate, true), v.setUint16(32, 1, true), v.setUint16(34, 8, true), w(36, "data"), v.setUint32(40, n, true);
  for (let i = 0; i < n; i++) v.setUint8(44 + i, 128);
  silence = URL.createObjectURL(new Blob([buf], { type: "audio/wav" }));
  return silence;
}
/** Play (or stop) one thing: a web preview link, or a file inside the film. */
export function playSound(key: string, src: { url: string } | { media: MediaRef | null | undefined }) {
  if (!audio) return;
  if (nowPlaying() === key) return audio.pause();
  const url = "url" in src ? src.url : src.media ? mediaUrl(src.media) : "";
  if (!url) return tell("That audio is not on this computer yet.");
  audio.muted = isPreview();
  // For the headless checks only: the preview's player, and what it was asked to play.
  if (isPreview()) (window as { __rwSoundPlayer?: HTMLAudioElement }).__rwSoundPlayer = audio;
  audio.src = isPreview() ? silent() : url;
  audio.dataset.wanted = url;
  setNowPlaying(key);
  void audio.play().catch(() => setNowPlaying(null));
}
export const stopSound = () => audio?.pause();

/* ------------------------------------------------------------ the mixer dock */

const dbOf = (g: number) => Math.max(-40, Math.min(12, Math.round(toDb(g) * 2) / 2));
const secs = (s: number | null) => (s == null ? "" : String(Math.round(s * 100) / 100));
const mmss = (s: number) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, "0")}`;
const KIND_CHOICES: SoundKind[] = ["music", "effects", "ambience", "recording"];

/** A number field that saves on Enter or when it loses focus. Blank is null when `blank` is allowed. */
function Num(props: { label: string; value: number | null; blank?: string; onSave: (v: number | null) => void; disabled?: boolean }) {
  return (
    <label class="snum">
      <span>{props.label}</span>
      <input
        type="number"
        min="0"
        step="0.1"
        value={secs(props.value)}
        placeholder={props.blank ?? "0"}
        disabled={props.disabled}
        aria-label={props.label}
        onChange={(e) => {
          const raw = e.currentTarget.value.trim();
          if (!raw && props.blank) return props.onSave(null);
          const n = Number(raw);
          if (!Number.isFinite(n) || n < 0) return (e.currentTarget.value = secs(props.value));
          props.onSave(n);
        }}
      />
    </label>
  );
}

function Level(props: { gain: number; label: string; onSave: (g: number) => void; disabled?: boolean }) {
  const [live, setLive] = createSignal<number | null>(null);
  const shown = () => (live() ?? props.gain);
  return (
    <div class="slv">
      <input
        type="range"
        min="-40"
        max="12"
        step="0.5"
        value={dbOf(props.gain)}
        disabled={props.disabled}
        aria-label={props.label}
        onInput={(e) => setLive(fromDb(Number(e.currentTarget.value)))}
        onChange={(e) => {
          setLive(null);
          props.onSave(fromDb(Number(e.currentTarget.value)));
        }}
      />
      <span class="db num">{dbText(shown())}</span>
    </div>
  );
}

/** Mute, solo and pan for one row. A muted solo stays silent, as the engine mixes it. */
function Controls(props: { what: string; mute: boolean; solo: boolean; pan: number; disabled?: boolean; onSave: (change: { mute?: boolean; solo?: boolean; pan?: number }) => void }) {
  const [live, setLive] = createSignal<number | null>(null);
  return (
    <div class="sctl">
      <Show when={CAPS.mute}>
        <button type="button" class="sms" data-action="mute" aria-pressed={props.mute} title={props.mute ? `Unmute ${props.what}` : `Mute ${props.what}`} disabled={props.disabled} onClick={() => props.onSave({ mute: !props.mute })}>
          M
        </button>
      </Show>
      <Show when={CAPS.solo}>
        <button type="button" class="sms" data-action="solo" aria-pressed={props.solo} title={props.solo ? `Stop playing ${props.what} alone` : `Play ${props.what} alone (solo)`} disabled={props.disabled} onClick={() => props.onSave({ solo: !props.solo })}>
          S
        </button>
      </Show>
      <Show when={CAPS.pan}>
        <span class="span faint">Pan</span>
        <input
          type="range"
          min="-1"
          max="1"
          step="0.05"
          value={props.pan}
          disabled={props.disabled}
          aria-label={`${props.what} pan`}
          onInput={(e) => setLive(Number(e.currentTarget.value))}
          onChange={(e) => {
            setLive(null);
            props.onSave({ pan: Math.round(Number(e.currentTarget.value) * 100) / 100 });
          }}
          onDblClick={() => props.onSave({ pan: 0 })}
        />
        <span class="db num" data-pan>{panText(live() ?? props.pan)}</span>
      </Show>
    </div>
  );
}

function Keyframes(props: { frames: MixKeyframe[]; onSave: (frames: MixKeyframe[]) => void; start?: number; disabled?: boolean }) {
  const save = (frames: MixKeyframe[]) => props.onSave(frames);
  const next = () => {
    const last = props.frames.at(-1);
    return { seconds: last ? Math.round((last.seconds + 2) * 10) / 10 : 1, gain: last?.gain ?? props.start ?? 0.25 };
  };
  return (
    <div class="skf">
      <div class="skh">
        <span>Level changes</span>
        <span class="grow" />
        <button type="button" class="lnk" data-action="add-keyframe" disabled={props.disabled || props.frames.length >= 32} onClick={() => save([...props.frames, next()])}>
          Add one
        </button>
      </div>
      <For each={props.frames} fallback={<div class="faint">None: the level stays where it is set.</div>}>
        {(k, j) => (
          <div class="skr" data-keyframe={j()}>
            <Num label="At (s)" value={k.seconds} disabled={props.disabled} onSave={(v) => save(props.frames.map((f, n) => (n === j() ? { ...f, seconds: v ?? 0 } : f)))} />
            <Level gain={k.gain} label={`Level at ${k.seconds} s`} disabled={props.disabled} onSave={(g) => save(props.frames.map((f, n) => (n === j() ? { ...f, gain: g } : f)))} />
            <IB n="x" title="Remove this level change" disabled={props.disabled} onClick={() => save(props.frames.filter((_, n) => n !== j()))} />
          </div>
        )}
      </For>
    </div>
  );
}

/** Ask, then take a track out of the film with `rw music remove`. */
export function askRemove(assetId: string) {
  const a = assetOf(assetId);
  const name = a ? `“${a.title}”` : "This track";
  // In a film with an edit its clips go with it: a clip whose file is gone stops the next export.
  const clips = a ? clipsOf(a.path).length : 0;
  const clipWords = (n: number) => (n === 1 ? "its clip" : `its ${n} clips`);
  setConfirm({
    title: "Remove this track from the film?",
    text: clips
      ? `${name} comes out of this film, ${clips === 1 ? "its clip comes" : `its ${clips} clips come`} off the Edit timeline, and its credit leaves the post text.`
      : editFilm()
        ? `${name} comes out of this film, and its credit leaves the post text.`
        : `${name} comes out of the mix and out of this film, and its credit leaves the post text.`,
    detail: clips ? "Its file is deleted, unless another film uses it. Undo brings the clip back, but not a deleted file." : "Its file is deleted, unless another film uses it.",
    ok: "Remove",
    run: async () => {
      const r = await removeFromFilm(assetId);
      if (!r) return;
      const went = a ? takeOffTimeline(a) : 0;
      const off = went ? ` and took ${clipWords(went)} off the Edit timeline` : "";
      tell(!r.removed ? `${name} was already gone from this film${off}.` : r.shared_file ? `Removed ${name}${off}. Its file stays because another film uses it.` : `Removed ${name}${off} and deleted its file.`);
    },
  });
}
function RemoveButton(props: { assetId: string; disabled?: boolean }) {
  return (
    <button type="button" class="ib" data-action="remove-track" title="Remove it from the film…" aria-label="Remove it from the film" disabled={props.disabled} onClick={() => askRemove(props.assetId)}>
      <I n="trash" />
    </button>
  );
}

function NarrationRow() {
  const b = () => snd.settings.narration;
  const off = () => !film.path || snd.busy || busyFilm();
  const manual = () => snd.settings.mode === "manual";
  return (
    <div class="strk" data-kind="narration" data-mute={b().mute} data-solo={b().solo}>
      <div class="sth">
        <span class="skind">{KIND_WORDS.narration}</span>
        <span class="stn ell">The narration</span>
        <span class="faint">the film's voiced scenes</span>
      </div>
      <Show when={CAPS.narrationGain}>
        <Level gain={b().gain} label="Narration level" disabled={off()} onSave={(g) => void setNarration({ gain: g })} />
      </Show>
      <Controls what="the narration" mute={b().mute} solo={b().solo} pan={b().pan} disabled={off()} onSave={(c) => void setNarration(c)} />
      <Show when={manual()}>
        <Keyframes frames={b().keyframes} start={b().gain} disabled={off()} onSave={(frames) => void setNarration({ keyframes: frames })} />
      </Show>
    </div>
  );
}

function TrackRow(props: { i: number }) {
  const t = () => snd.settings.tracks[props.i];
  const a = () => assetOf(t().asset_id);
  const off = () => snd.busy || busyFilm();
  const manual = () => snd.settings.mode === "manual";
  const name = () => a()?.title ?? "this track";
  return (
    <div class="strk" data-kind={t().kind} data-asset={t().asset_id} data-mute={t().mute} data-solo={t().solo}>
      <div class="sth">
        <select class="skind ksel" aria-label="Kind" title="What this track is in the mix" value={t().kind} disabled={off()} onChange={(e) => void setTrack(props.i, { kind: e.currentTarget.value as SoundKind })}>
          <For each={KIND_CHOICES}>{(k) => <option value={k}>{KIND_WORDS[k]}</option>}</For>
        </select>
        <span class="stn ell" title={a()?.credit ?? t().asset_id}>
          {a()?.title ?? "A track this film no longer has"}
        </span>
        <IB n={nowPlaying() === t().asset_id ? "pause" : "play"} title="Play this track on its own" onClick={() => playSound(t().asset_id, { media: a()?.media })} />
        <RemoveButton assetId={t().asset_id} disabled={off()} />
      </div>
      <Show when={a()}>
        <div class="scred ell" title={a()!.credit}>
          {a()!.credit}
        </div>
      </Show>
      <Show when={forCredit(t().asset_id)}>
        <div class="faint" data-on-timeline>
          On the Edit timeline: it plays from its clip there, and the clip's own level sets how loud. It is listed here, muted, for its credit.
        </div>
      </Show>
      <Level gain={t().gain} label={`${a()?.title ?? "Track"} level`} disabled={off()} onSave={(g) => void setTrack(props.i, { gain: g })} />
      <Controls what={name()} mute={t().mute} solo={t().solo} pan={t().pan} disabled={off()} onSave={(c) => void setTrack(props.i, c)} />
      <Show when={manual()}>
        <div class="stim">
          <Num label="Starts at (s)" value={t().start_seconds} disabled={off()} onSave={(v) => void setTrack(props.i, { start_seconds: v ?? 0 })} />
          <Num label="Trim (s)" value={t().trim_seconds} disabled={off()} onSave={(v) => void setTrack(props.i, { trim_seconds: v ?? 0 })} />
          <Num label="Length (s)" value={t().duration_seconds} blank="all" disabled={off()} onSave={(v) => void setTrack(props.i, { duration_seconds: v && v > 0 ? v : null })} />
        </div>
        <Keyframes frames={t().keyframes} start={t().gain} disabled={off()} onSave={(frames) => void setKeyframes(props.i, frames)} />
      </Show>
    </div>
  );
}

/** The Audio mixer dock's contents. */
export function MixerBody() {
  createEffect(on(() => film.path, (p) => void loadSound(p)));
  onCleanup(stopSound);
  const off = () => !film.path || snd.busy || busyFilm();
  return (
    <div class="snd" data-mode={snd.settings.mode}>
      <div class="sbar">
        <div class="seg3 sm" role="radiogroup" aria-label="Mix">
          <For each={["auto", "manual"] as const}>
            {(m) => (
              <span role="radio" data-mix-mode={m} aria-checked={snd.settings.mode === m} classList={{ on: snd.settings.mode === m, off: off() }} onClick={() => !off() && void setMode(m)}>
                {m === "auto" ? "Auto" : "Manual"}
              </span>
            )}
          </For>
        </div>
        <span class="grow" />
        <PlayMix compact />
      </div>
      <div class="swhy faint" data-loudness={snd.settings.mode}>
        {snd.settings.mode === "auto" ? (
          <>
            <b>-14 LUFS, ducked under narration.</b> Music, effects and ambience dip while the narration speaks; peaks stay under -1 dBTP. Set each level, mute, solo and pan.
          </>
        ) : (
          "Only your levels, pans, times and level changes; nothing ducks and the film is not levelled."
        )}
      </div>
      <div class="slist">
        <NarrationRow />
        <For each={snd.settings.tracks}>{(_, i) => <TrackRow i={i()} />}</For>
      </div>
      <Show when={snd.loaded && !snd.settings.tracks.length}>
        <div class="faint snone">No music, effects, ambience or recordings in this film's mix.</div>
      </Show>
      <button type="button" class="tbn" data-action="add-music" title="Add music, a sound effect, background sound or a recording to this film" disabled={!film.path} onClick={() => addMusic()}>
        <I n="plus" s="s" />
        Add sound
      </button>
      <Show when={snd.error}>
        <div class="snote" role="status">
          <I n="alert" s="s" />
          <span>{snd.error}</span>
        </div>
      </Show>
      <Credits />
    </div>
  );
}

/** The mix's credits, as they go in the post text. */
function Credits() {
  return (
    <Show when={snd.credits.length}>
      <div class="scredits" data-credits={snd.credits.length}>
        <b>Credits</b> <span class="faint">(added to the post text for each platform)</span>
        <For each={snd.credits}>{(c) => <div class="ell" title={c}>{c}</div>}</For>
      </div>
    </Show>
  );
}

/**
 * At the music review, after a preview of a changed mix: the engine recorded
 * that preview as the presented music (0.2.1), so the review on screen is
 * read again to show what Approve now approves. Best effort: the preview's
 * revision goes with Approve either way.
 */
async function presentedAgain(rev: string) {
  const path = film.path;
  const g = review.gates.music;
  if (!path || !g || g.approved || g.revision === rev) return;
  try {
    const p = await studio.stageReview(path, "music");
    if (film.path === path && p.revision === rev && review.gates.music) setReview("gates", "music", { ...review.gates.music, revision: p.revision, content: p.content });
  } catch {
    /* the review keeps what it showed; Approve still sends the played revision */
  }
}

/** Play the mix as the film will play it (rw film mix-preview), audio only. */
export function PlayMix(props: { compact?: boolean }) {
  const play = async () => {
    if (nowPlaying() === "mix") return stopSound();
    const p = await makePreview();
    if (p) {
      playSound("mix", { media: p.media });
      void presentedAgain(p.revision);
    }
  };
  const label = () => (snd.previewing ? "Mixing…" : nowPlaying() === "mix" ? "Stop" : "Play the mix");
  return (
    <button type="button" class={props.compact ? "tbn" : "pbn"} data-action="play-mix" disabled={!film.path || snd.previewing || busyFilm()} title="The narration and every track as the film will play them" onClick={() => void play()}>
      <I n={snd.previewing ? "spin" : nowPlaying() === "mix" ? "pause" : "play"} s="s" />
      {label()}
    </button>
  );
}

/* ------------------------------------------------------------ the music review's mix */

/** The mix on screen differs from the one the music review presented, and has not been played since. */
export const gateMixChanged = () => {
  const g = review.gates.music;
  if (!g || snd.preview) return false;
  return snd.loaded && mixKey((g.content as Record<string, unknown>)?.mix) !== mixKey(snd.settings);
};
/**
 * The revision Approve sends at the music review: the played preview's. The
 * engine records each preview as the presented music (0.2.1), so a mix
 * changed at the review is approved as heard, without making the film again.
 */
export const gateRevision = () => (review.gates.music && snd.preview ? snd.preview.revision : undefined);

/** At the music review: play the mix before approving, and add sound. */
export function GateMix() {
  createEffect(on(() => film.path, (p) => void loadSound(p)));
  onCleanup(stopSound);
  const p = () => snd.preview;
  const heard = () => (!p() ? "not-yet" : p()!.revision === review.gates.music?.revision ? "matches" : "new");
  return (
    <div class="sgate" data-heard={heard()}>
      <div class="sgrow">
        <PlayMix />
        <button type="button" class="tbn" data-action="add-music" title="Add music, a sound effect, background sound or a recording to this film" disabled={busyFilm()} onClick={() => setPickerOpen("search")}>
          <I n="plus" s="s" />
          Add sound
        </button>
        <span class="grow" />
        <Show when={p()}>
          <span class="num faint" title={`Preview ${p()!.path}\nRevision ${p()!.revision}`}>
            {mmss(p()!.duration)} · revision {p()!.revision.slice(0, 12)}
          </span>
        </Show>
      </div>
      <Show
        when={!gateMixChanged()}
        fallback={
          <div class="snote" data-mix="changed">
            <I n="history" s="s" />
            <span>The mix changed after the film stopped here. Play it to hear the new mix; Approve then approves what you heard, with no need to make the film again.</span>
          </div>
        }
      >
        <div class="faint">{p() ? "This is the mix you are approving: Approve sends its revision." : "Play the mix to hear the narration and every track together before you approve."}</div>
      </Show>
      <Credits />
    </div>
  );
}

/* ------------------------------------------------------------ Add sound */

function credit(title: string, artist: string, license: string, ...links: (string | null | undefined)[]) {
  return [`“${title || "Title"}” by ${artist || "Artist"} (${license || "License"})`, ...links.filter((l) => l && l.trim())].join(" · ");
}
const minutes = (ms: number | null) => (ms ? mmss(ms / 1000) : "");
const errText = (err: unknown, fallback: string) => {
  const x = err as { title?: string; detail?: string };
  return x?.title ? `${x.title}. ${x.detail ?? ""}`.trim() : fallback;
};

/** Which kind a file or clip goes in the mix as. */
function KindChoice(props: { value: SoundKind; onChange: (k: SoundKind) => void; kinds: SoundKind[]; label: string }) {
  return (
    <div class="skc">
      <span class="faint">{props.label}</span>
      <div class="seg3 sm" role="radiogroup" aria-label={props.label}>
        <For each={props.kinds}>
          {(k) => (
            <span role="radio" data-kind-choice={k} aria-checked={props.value === k} classList={{ on: props.value === k }} onClick={() => props.onChange(k)}>
              {KIND_WORDS[k]}
            </span>
          )}
        </For>
      </div>
    </div>
  );
}

function SearchTab() {
  const [q, setQ] = createSignal("");
  const [res, setRes] = createSignal<MusicSearch | null>(null);
  const [searching, setSearching] = createSignal(false);
  const [why, setWhy] = createSignal<string | null>(null);
  const [adding, setAdding] = createSignal<string | null>(null);
  const had = (c: MusicCandidate) => snd.assets.find((a) => a.provider === "openverse" && a.source_url === c.source_url);
  const added = (c: MusicCandidate) => !!had(c);
  const go = async (e?: Event) => {
    e?.preventDefault();
    if (!q().trim()) return;
    setSearching(true);
    setWhy(null);
    try {
      setRes(await engine.search(q().trim(), 12));
    } catch (err) {
      setWhy(errText(err, "The search failed."));
    } finally {
      setSearching(false);
    }
  };
  const add = async (c: MusicCandidate) => {
    setAdding(c.id);
    const forEdit = editFilm();
    const a = await getTrack(c.id, !forEdit);
    setAdding(null);
    if (!a) return;
    const put = await placeSound(a, c.duration_ms ? c.duration_ms / 1000 : null);
    // No edit after all (the film changed under the picker): the track is in the film, and the row offers the rest.
    tell(put ?? (forEdit ? `“${a.title}” by ${a.artist} is in the film.` : `Added “${a.title}” by ${a.artist} to the mix.`));
  };
  /** A track the film already has goes on the edit (again): its clip was deleted, or the add was undone. */
  const put = async (c: MusicCandidate) => {
    const a = had(c);
    if (!a) return;
    setAdding(c.id);
    const said = await placeSound(a, c.duration_ms ? c.duration_ms / 1000 : null);
    setAdding(null);
    if (said) tell(said);
  };
  return (
    <>
      <div class="callout snotice" data-notice="openverse">
        <I n="globe" s="s" />
        <span>
          <b>{res()?.provider_notice ?? "Made using Openverse. Openverse does not endorse or certify Reelwright."}</b> The search finds CC BY and CC0 recordings on Wikimedia Commons. Adding one checks its license at its source and records its credit.
        </span>
      </div>
      <form class="ssearch" onSubmit={go}>
        <div class="fld">
          <I n="search" s="s" />
          <input value={q()} onInput={(e) => setQ(e.currentTarget.value)} placeholder="calm piano, documentary, ambient…" aria-label="Search music" maxLength={200} spellcheck={false} />
        </div>
        <button type="submit" class="pbn" data-action="search-music" disabled={searching() || !q().trim()}>
          <Show when={searching()} fallback={<I n="search" s="s" />}>
            <I n="spin" s="s" />
          </Show>
          Search
        </button>
      </form>
      <Show when={why()}>
        <div class="snote">
          <I n="alert" s="s" />
          <span>{why()}</span>
        </div>
      </Show>
      <Show when={res()}>
        <div class="sres" data-results={res()!.results.length}>
          <For each={res()!.results} fallback={<div class="faint">Nothing found. Try other words.</div>}>
            {(c) => (
              <div class="sresr" data-id={c.id}>
                <IB n={nowPlaying() === c.id ? "pause" : "play"} title="Listen (streams from Wikimedia Commons)" onClick={() => playSound(c.id, { url: c.preview_url })} />
                <div class="srest">
                  <div class="ell">
                    <b>{c.title}</b> <span class="faint">by {c.artist}</span>
                  </div>
                  <div class="scred ell" data-credit title={c.source_url}>
                    {credit(c.title, c.artist, c.license)}
                    <span class="faint"> · {c.license}{c.duration_ms ? ` · ${minutes(c.duration_ms)}` : ""}</span>
                  </div>
                </div>
                <Show
                  when={!added(c)}
                  fallback={
                    <Show
                      when={editFilm() && !onTimeline(had(c)!)}
                      fallback={
                        <span class="faint sin">
                          <I n="check" s="s" />
                          {editFilm() ? "On the Edit timeline" : "In the film"}
                        </span>
                      }
                    >
                      <button type="button" class="tbn" data-action="put-on-timeline" title="It is in the film but not on the Edit timeline" disabled={!!adding() || snd.busy || busyFilm()} onClick={() => void put(c)}>
                        <I n="plus" s="s" />
                        Put on the timeline
                      </button>
                    </Show>
                  }
                >
                  <button type="button" class="tbn" data-action="get-music" disabled={!!adding() || snd.busy || busyFilm()} onClick={() => void add(c)}>
                    <Show when={adding() === c.id} fallback={<I n="plus" s="s" />}>
                      <I n="spin" s="s" />
                    </Show>
                    Add
                  </button>
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </>
  );
}

const PIXABAY_PAGE = /^https:\/\/(www\.)?pixabay\.com\/(.*\/)?music\/[^/?#]*-\d+\/?(\?.*)?$/;
const WHO: Record<PixabayAsk["session"], string> = { claude: "Claude", codex: "Codex" };

/**
 * Get from Pixabay (0.2.1, `rw music pixabay`): the user's own Claude or Codex
 * session searches Pixabay (or opens the track page they paste) in a browser
 * window they can see, using computer use. They pick the track and check the
 * download and its credit there before anything comes into the film; the
 * reply is the imported track, or a cancellation that imported nothing.
 */
function PixabayTab() {
  const [session, setSession] = createSignal<PixabayAsk["session"]>("claude");
  const [query, setQuery] = createSignal("");
  const [page, setPage] = createSignal("");
  const [why, setWhy] = createSignal<string | null>(null);
  const [done, setDone] = createSignal<MusicAsset | "cancelled" | null>(null);
  /** Where the track went, in a film with an edit. */
  const [where, setWhere] = createSignal<string | null>(null);
  const running = () => pixabayRunning();
  const ask = (): PixabayAsk | string => {
    const u = page().trim();
    const words = query().trim();
    if (u) return PIXABAY_PAGE.test(u) ? { session: session(), track_url: u, query: null } : "Paste the link to the track's own page on Pixabay, like https://pixabay.com/music/…-123456/.";
    if (PIXABAY_QUERY && words) return words.length <= 200 ? { session: session(), track_url: null, query: words } : "Search for a few words (200 characters at most).";
    return PIXABAY_QUERY ? "Type a few words to search for, or paste a track's page on Pixabay." : "Paste the link to the track's page on Pixabay.";
  };
  const go = async (e?: Event) => {
    e?.preventDefault();
    const a = ask();
    if (typeof a === "string") return setWhy(a);
    setWhy(null);
    setDone(null);
    setWhere(null);
    try {
      const r = await pixabayTrack(a, () => !editFilm());
      if (!r) return;
      // In a film with an edit the track goes on the timeline, also when this window was closed meanwhile.
      const put = r === "cancelled" ? null : await placeSound(r, null);
      setWhere(put);
      setDone(r);
      if (r === "cancelled") tell("Cancelled. Nothing was imported.");
      else tell(put ?? `Added “${r.title}” by ${r.artist} from Pixabay to the mix.`);
    } catch (err) {
      setWhy(errText(err, "The Pixabay session did not bring a track."));
    }
  };
  return (
    <form class="simp" data-pixabay={running() ? "working" : done() === "cancelled" ? "cancelled" : done() ? "done" : "ready"} onSubmit={go}>
      <div class="callout" data-notice="pixabay-session">
        <I n="globe" s="s" />
        <span>
          <b>Your own {WHO[session()]} session does this, using computer use.</b> It opens Pixabay in a browser window you can see{PIXABAY_QUERY ? ", searches it for your words and shows you a few tracks" : " at the track page you paste"}. Nothing is downloaded until you pick a track there, and nothing comes into this film until you have checked the download and its credit. Cancel in that window and nothing is imported.
        </span>
      </div>
      <div class="skc">
        <span class="faint">Session</span>
        <div class="seg3 sm" role="radiogroup" aria-label="Which session">
          <For each={["claude", "codex"] as const}>
            {(s) => (
              <span role="radio" data-session={s} aria-checked={session() === s} classList={{ on: session() === s, off: !!running() }} onClick={() => !running() && setSession(s)}>
                {WHO[s]}
              </span>
            )}
          </For>
        </div>
        <span class="faint">signed in on this computer</span>
      </div>
      <div class="sform">
        <Show when={PIXABAY_QUERY}>
          <label class="wide">
            Search Pixabay
            <input class="nfi" value={query()} onInput={(e) => (setQuery(e.currentTarget.value), setPage(""))} placeholder="calm piano, documentary, ambient…" maxLength={200} aria-label="Search Pixabay" data-field="pixabay-query" disabled={!!running()} />
          </label>
        </Show>
        <label class="wide">
          {PIXABAY_QUERY ? "Or a track page you already found" : "Track page on Pixabay"}
          <input class="nfi" value={page()} onInput={(e) => (setPage(e.currentTarget.value), setQuery(""))} placeholder="https://pixabay.com/music/…-123456/" aria-label="Pixabay track page" data-field="pixabay-page" disabled={!!running()} />
        </label>
      </div>
      <div class="faint">Pixabay's license needs no credit, but many of its tracks are registered with Content ID, so the artist is credited anyway and the Content ID note is kept with the film.</div>
      <Show when={running()}>
        <div class="callout" data-working>
          <I n="spin" s="s" />
          <span>
            <b>Your {WHO[running()!]} session is working in its own browser window.</b> {PIXABAY_QUERY && !page().trim() ? "Pick a track there, then check" : "Check"} the download and its credit there. This waits for you; you can close this window meanwhile.
          </span>
        </div>
      </Show>
      <Show when={done()}>
        {(d) => (
          <Show
            when={d() !== "cancelled" && (d() as MusicAsset)}
            fallback={
              <div class="callout" data-result="cancelled">
                <I n="x" s="s" />
                <span>Cancelled. Nothing was imported.</span>
              </div>
            }
          >
            {(a) => (
              <div class="callout" data-result="added">
                <I n="check" s="s" />
                <span>
                  <b>{where() ?? `Added “${a().title}” by ${a().artist} to the mix.`}</b>
                  <div class="scred" data-credit>
                    {a().credit}
                  </div>
                  <Show when={a().content_id_note}>
                    <div class="faint">Content ID: {a().content_id_note}</div>
                  </Show>
                </span>
              </div>
            )}
          </Show>
        )}
      </Show>
      <Show when={why()}>
        <div class="snote">
          <I n="alert" s="s" />
          <span>{why()}</span>
        </div>
      </Show>
      <div class="row" style={{ gap: "8px" }}>
        <span class="grow" />
        <button type="submit" class="pbn" data-action="start-pixabay" disabled={!!running() || snd.busy || busyFilm()}>
          <Show when={running()} fallback={<I n="play" s="s" />}>
            <I n="spin" s="s" />
          </Show>
          {running() ? `Waiting for your ${WHO[running()!]} session…` : `Start the ${WHO[session()]} session`}
        </button>
      </div>
    </form>
  );
}

const SOURCES: [MusicRights["provider"], string][] = [
  ["own", "Your own"],
  ["licensed", "Licensed"],
  ["pixabay", "Pixabay"],
];

function ImportTab() {
  const [provider, setProvider] = createSignal<MusicRights["provider"]>("own");
  const [kind, setKind] = createSignal<SoundKind>("music");
  const [f, setF] = createSignal({ title: "", artist: "", source_url: "", license: "", license_url: "", content_id_note: "" });
  const [why, setWhy] = createSignal<string | null>(null);
  const [working, setWorking] = createSignal(false);
  const set = (k: keyof ReturnType<typeof f>) => (e: { currentTarget: HTMLInputElement }) => setF({ ...f(), [k]: e.currentTarget.value });
  const license = () => (provider() === "pixabay" ? "Pixabay Content License" : provider() === "own" ? f().license || "Original work" : f().license);
  const missing = () => {
    if (!f().title.trim() || !f().artist.trim()) return "Fill in the title and artist.";
    if (provider() === "licensed" && !f().license.trim()) return "Say what license it has.";
    if (provider() === "pixabay" && !/^https?:\/\/(www\.)?pixabay\.com\/(.*\/)?music\/[^/]*-\d+\/?(\?.*)?$/.test(f().source_url.trim())) return "Paste the link to the track's page on Pixabay.";
    return null;
  };
  const go = async () => {
    const m = missing();
    if (m) return setWhy(m);
    setWhy(null);
    setWorking(true);
    const o = (s: string) => (s.trim() ? s.trim() : null);
    const pix = provider() === "pixabay";
    const forEdit = editFilm();
    try {
      const a = await importTrack(
        {
          provider: provider(),
          title: f().title.trim(),
          artist: f().artist.trim(),
          source_url: o(f().source_url),
          license: pix ? null : o(f().license),
          license_url: pix ? null : o(f().license_url),
          content_id_note: o(f().content_id_note),
        },
        kind(),
        !forEdit,
      );
      if (a) {
        tell((await placeSound(a, null, kind())) ?? (forEdit ? `“${a.title}” by ${a.artist} is in the film.` : `Added “${a.title}” by ${a.artist} to the mix as ${KIND_WORDS[kind()].toLowerCase()}.`));
        setF({ title: "", artist: "", source_url: "", license: "", license_url: "", content_id_note: "" });
      }
    } catch (e) {
      setWhy(errText(e, "The file could not be imported."));
    } finally {
      setWorking(false);
    }
  };
  return (
    <div class="simp" data-source={provider()}>
      <KindChoice label="Use it as" value={kind()} onChange={setKind} kinds={["music", "effects", "ambience"]} />
      <div class="seg3" role="radiogroup" aria-label="Where the sound comes from">
        <For each={SOURCES}>
          {([id, label]) => (
            <span role="radio" data-source={id} aria-checked={provider() === id} classList={{ on: provider() === id }} onClick={() => setProvider(id)}>
              {label}
            </span>
          )}
        </For>
      </div>
      <Show when={provider() === "pixabay"}>
        <div class="callout" data-notice="pixabay">
          <I n="download" s="s" />
          <span>Download the track yourself from its page on Pixabay, then add the file here with the page link. Pixabay's license needs no credit, but many of its tracks are registered with Content ID, so the artist is credited anyway and the note is kept with the film.</span>
        </div>
      </Show>
      <div class="sform">
        <label>
          Title
          <input class="nfi" value={f().title} onInput={set("title")} maxLength={512} data-field="title" />
        </label>
        <label>
          Artist
          <input class="nfi" value={f().artist} onInput={set("artist")} maxLength={1024} data-field="artist" />
        </label>
        <label class="wide">
          {provider() === "pixabay" ? "Track page on Pixabay" : "Page link (optional)"}
          <input class="nfi" value={f().source_url} onInput={set("source_url")} placeholder={provider() === "pixabay" ? "https://pixabay.com/music/…-123456/" : "https://…"} data-field="source_url" />
        </label>
        <Show
          when={provider() !== "pixabay"}
          fallback={
            <label class="wide">
              License
              <span class="sfixed">Pixabay Content License (recorded by the film engine)</span>
            </label>
          }
        >
          <label>
            {provider() === "licensed" ? "License" : "License (optional)"}
            <input class="nfi" value={f().license} onInput={set("license")} placeholder={provider() === "own" ? "Original work" : "CC BY 4.0, or the name on your license"} maxLength={256} data-field="license" />
          </label>
          <label>
            License link (optional)
            <input class="nfi" value={f().license_url} onInput={set("license_url")} placeholder="https://…" data-field="license_url" />
          </label>
        </Show>
        <label class="wide">
          Content ID note (optional)
          <input class="nfi" value={f().content_id_note} onInput={set("content_id_note")} placeholder={provider() === "pixabay" ? "Content ID status unknown" : "For example: registered with Content ID by the artist"} maxLength={1024} data-field="content_id_note" />
        </label>
      </div>
      <div class="scred" data-credit-preview>
        <span class="faint">Credit: </span>
        {credit(f().title.trim(), f().artist.trim(), license(), f().source_url.trim(), provider() === "pixabay" ? null : f().license_url.trim())}
      </div>
      <Show when={why()}>
        <div class="snote">
          <I n="alert" s="s" />
          <span>{why()}</span>
        </div>
      </Show>
      <div class="row" style={{ gap: "8px" }}>
        <span class="grow" />
        <button type="button" class="pbn" data-action="import-music" disabled={working() || snd.busy || busyFilm()} onClick={() => void go()}>
          <Show when={working()} fallback={<I n="file" s="s" />}>
            <I n="spin" s="s" />
          </Show>
          Choose the file and add it
        </button>
      </div>
    </div>
  );
}

const CLIP_WORDS: Record<ClipView["label"], string> = { audio: "Audio", sound: "Sound", note: "Voice note", pronunciation: "Pronunciation" };

/** The film's own Recorder clips, added as tracks: each one's trimmed copy comes in as your own audio with its credit. */
function RecorderTab() {
  const [clips, setClips] = createSignal<ClipView[] | null>(null);
  const [chosen, setChosen] = createSignal<string | null>(null);
  const [kind, setKind] = createSignal<SoundKind>("recording");
  const [title, setTitle] = createSignal("");
  const [artist, setArtist] = createSignal("");
  const [why, setWhy] = createSignal<string | null>(null);
  const [working, setWorking] = createSignal(false);
  createEffect(
    on(
      () => film.path,
      async (p) => {
        if (!p) return;
        try {
          setClips(await s4.recordClips(p));
        } catch (e) {
          setClips([]);
          setWhy(errText(e, "The Recorder's clips could not be read."));
        }
      },
    ),
  );
  const pick = (c: ClipView) => {
    setChosen(c.id);
    setTitle(c.description.trim() || c.word || `${CLIP_WORDS[c.label]} recorded ${new Date(c.created_ms).toLocaleString("en-GB", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}`);
    setKind(c.label === "sound" ? "effects" : "recording");
  };
  const go = async () => {
    const id = chosen();
    if (!id) return setWhy("Choose a clip first.");
    if (!title().trim() || !artist().trim()) return setWhy("Fill in the title and who recorded it.");
    setWhy(null);
    setWorking(true);
    try {
      const forEdit = editFilm();
      const seconds = clips()?.find((c) => c.id === id)?.kept_seconds ?? null;
      const a = await importClip(id, { provider: "own", title: title().trim(), artist: artist().trim(), source_url: null, license: null, license_url: null, content_id_note: null }, kind(), !forEdit);
      if (a) {
        tell((await placeSound(a, seconds, kind())) ?? (forEdit ? `“${a.title}” is in the film.` : `Added “${a.title}” to the mix as ${KIND_WORDS[kind()].toLowerCase()}.`));
        setChosen(null);
      }
    } catch (e) {
      setWhy(errText(e, "The clip could not be added."));
    } finally {
      setWorking(false);
    }
  };
  return (
    <div class="simp" data-recorder={clips()?.length ?? "reading"}>
      <div class="callout" data-notice="recorder">
        <I n="mic" s="s" />
        <span>Your own recordings from the Recorder panel. The clip as you trimmed it is copied into the film's sound, and its credit goes in the post text like every track's.</span>
      </div>
      <div class="sres" data-clips={clips()?.length ?? 0}>
        <For each={clips() ?? []} fallback={<div class="faint">{clips() ? "This film has no Recorder clips yet. Record one in the Recorder panel (Ctrl+Shift+R)." : "Reading the Recorder's clips…"}</div>}>
          {(c) => (
            <div class="sresr" data-clip={c.id} classList={{ on: chosen() === c.id }} role="radio" aria-checked={chosen() === c.id} onClick={() => pick(c)}>
              <I n={chosen() === c.id ? "checkc" : "rec"} s="s" />
              <div class="srest">
                <div class="ell">
                  <b>{c.description.trim() || c.word || CLIP_WORDS[c.label]}</b> <span class="faint">· {c.kept_seconds.toFixed(1)} s</span>
                </div>
                <div class="faint ell">{CLIP_WORDS[c.label]} · recorded {new Date(c.created_ms).toLocaleString("en-GB", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}</div>
              </div>
            </div>
          )}
        </For>
      </div>
      <Show when={chosen()}>
        <KindChoice label="Use it as" value={kind()} onChange={setKind} kinds={["recording", "effects", "ambience"]} />
        <div class="sform">
          <label>
            Title
            <input class="nfi" value={title()} onInput={(e) => setTitle(e.currentTarget.value)} maxLength={512} data-field="clip-title" />
          </label>
          <label>
            Recorded by
            <input class="nfi" value={artist()} onInput={(e) => setArtist(e.currentTarget.value)} maxLength={1024} placeholder="Your name" data-field="clip-artist" />
          </label>
        </div>
        <div class="scred" data-credit-preview>
          <span class="faint">Credit: </span>
          {credit(title().trim(), artist().trim(), "Original work")}
        </div>
      </Show>
      <Show when={why()}>
        <div class="snote">
          <I n="alert" s="s" />
          <span>{why()}</span>
        </div>
      </Show>
      <div class="row" style={{ gap: "8px" }}>
        <span class="grow" />
        <button type="button" class="pbn" data-action="add-clip" disabled={!chosen() || working() || snd.busy || busyFilm()} onClick={() => void go()}>
          <Show when={working()} fallback={<I n="plus" s="s" />}>
            <I n="spin" s="s" />
          </Show>
          {editFilm() ? "Add the clip to the timeline" : "Add the clip to the mix"}
        </button>
      </div>
    </div>
  );
}

function FilmTracks() {
  const inMix = (a: MusicAsset) => snd.settings.tracks.find((t) => t.asset_id === a.id);
  const [putting, setPutting] = createSignal<string | null>(null);
  /** A track of the film goes on its edit (again): its clip was deleted, or the add was undone. */
  const put = async (a: MusicAsset) => {
    setPutting(a.id);
    const said = await placeSound(a, null, inMix(a)?.kind ?? "music");
    setPutting(null);
    if (said) tell(said);
  };
  return (
    <Show when={snd.assets.length}>
      <div class="sech2">
        In this film <span>{snd.assets.length} track{snd.assets.length === 1 ? "" : "s"}</span>
      </div>
      <div class="sres" data-film-tracks={snd.assets.length}>
        <For each={snd.assets}>
          {(a) => (
            <div class="sresr" data-asset={a.id}>
              <IB n={nowPlaying() === a.id ? "pause" : "play"} title="Play this track" onClick={() => playSound(a.id, { media: a.media })} />
              <div class="srest">
                <div class="ell">
                  <b>{a.title}</b> <span class="faint">by {a.artist}</span>
                </div>
                <div class="scred ell" title={a.credit}>
                  {a.credit}
                </div>
                <Show when={a.content_id_note}>
                  <div class="faint ell">Content ID: {a.content_id_note}</div>
                </Show>
              </div>
              {/* A film with an edit plays its timeline: the row says whether the track is there, and puts it there. */}
              <Show
                when={!editFilm()}
                fallback={
                  <Show
                    when={!onTimeline(a)}
                    fallback={
                      <span class="faint sin" data-where="timeline">
                        <I n="check" s="s" />
                        On the Edit timeline
                      </span>
                    }
                  >
                    <button type="button" class="tbn" data-action="put-on-timeline" title="It is in the film but not on the Edit timeline, so it is not in the export" disabled={!!putting() || snd.busy || busyFilm()} onClick={() => void put(a)}>
                      <I n="plus" s="s" />
                      Put on the timeline
                    </button>
                  </Show>
                }
              >
                <Show
                  when={!inMix(a)}
                  fallback={
                    <span class="faint sin">
                      <I n="check" s="s" />
                      In the mix as {KIND_WORDS[inMix(a)!.kind].toLowerCase()}
                    </span>
                  }
                >
                  <button type="button" class="tbn" disabled={snd.busy || busyFilm()} onClick={() => void addToMix(a)}>
                    Add to the mix
                  </button>
                </Show>
              </Show>
              <RemoveButton assetId={a.id} disabled={snd.busy || busyFilm()} />
            </div>
          )}
        </For>
      </div>
    </Show>
  );
}

const TABS: [PickerTab, string][] = [
  ["search", "Search Openverse"],
  ["pixabay", "Get from Pixabay"],
  ["import", "Import a file"],
  ["recorder", "From the Recorder"],
];

function MusicPicker() {
  // Read again on open: the Director may have added music to the film since.
  createEffect(on(() => film.path, (p) => void loadSound(p)));
  onCleanup(stopSound);
  const close = () => {
    // A confirmation above the picker closes first. A running Pixabay session carries on when the picker
    // closes: its track still comes into the film and the mix, and reopening Get from Pixabay shows it working.
    if (confirm()) return;
    setPickerOpen(null);
    forgetMusicPlace();
    setSnd("error", null);
  };
  return (
    <Modal
      title="Add sound"
      sub={editFilm() ? "each one goes on an audio track of the Edit timeline; each credit goes in the post text" : "music, effects, ambience and recordings; each credit goes in the post text"}
      width={780}
      onClose={close}
      foot={
        <>
          <span class="faint">The Director can also find music and add it to this film when you ask in the chat.</span>
          <span class="grow" />
          <button type="button" class="tbn big pl" onClick={close}>
            Done
          </button>
        </>
      }
    >
      <div class="seg3" role="tablist" aria-label="Add sound from">
        <For each={TABS}>
          {([id, label]) => (
            <span role="tab" data-tab={id} aria-selected={pickerOpen() === id} classList={{ on: pickerOpen() === id, off: !!pixabayRunning() && id !== "pixabay" }} onClick={() => !pixabayRunning() && setPickerOpen(id)}>
              {label}
            </span>
          )}
        </For>
      </div>
      <Switch>
        <Match when={pickerOpen() === "search"}>
          <SearchTab />
        </Match>
        <Match when={pickerOpen() === "pixabay"}>
          <PixabayTab />
        </Match>
        <Match when={pickerOpen() === "import"}>
          <ImportTab />
        </Match>
        <Match when={pickerOpen() === "recorder"}>
          <RecorderTab />
        </Match>
      </Switch>
      <Show when={snd.error}>
        <div class="snote" role="status">
          <I n="alert" s="s" />
          <span>{snd.error}</span>
        </div>
      </Show>
      <FilmTracks />
    </Modal>
  );
}

/** Mounted once with the app's dialogs. */
export function SoundHost() {
  return (
    <Show when={pickerOpen() && film.path}>
      <MusicPicker />
    </Show>
  );
}

/** The dock's header: the mode and how many tracks of each kind. */
export const mixerSub = () => {
  // A sound on the Edit timeline is in the mix only for its credit: it is counted as what it is.
  const mixed = snd.settings.tracks.filter((t) => !forCredit(t.asset_id));
  const onEdit = snd.settings.tracks.length - mixed.length;
  const counts = KIND_CHOICES.map((k) => [k, mixed.filter((t) => t.kind === k).length] as const).filter(([, n]) => n);
  return (snd.settings.mode === "manual" ? "Manual" : "Auto") + (counts.length ? ` · ${counts.map(([k, n]) => `${n} ${KIND_WORDS[k].toLowerCase()}`).join(", ")}` : "") + (onEdit ? ` · ${onEdit} on the Edit timeline` : "");
};
export { CAPS };
