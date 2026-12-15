// The AI sets each new clip's look and sound from the start (0.9.0; docs/SETTINGS.md, "The film").
// When the user puts a clip on the edit, or a clip the chat made plays in the player with nothing
// set yet, the film's chat gets a prepared request on its own to set its look, sound and fixes, by
// the setting names in .reelwright/reference/SETTINGS.md. The user then changes what they like;
// what they change is theirs (state/pins.ts).
//
// It's on unless the film says otherwise ("AI sets the look and sound of new clips", film.json
// `ai_sets_new_clips`, which the chat can read too). Off, the same request waits behind one click.
// A request is never sent while another message is running or a question waits for the user's
// answer (it waits, then goes), and never for a clip with a value set by hand; a clip in the
// player is asked about once. Clips the chat put on the edit itself aren't asked about: it set
// them as it chose. Nor are files the app rendered itself (the edit's exports and previews), and
// clips added close together go as one request (0.9.2). In a film just made as a copy (Duplicate,
// Make a Short) nothing goes on its own for the clip in the player until the copy's chat has been
// used: the clip waits behind "Let the AI set this clip", whether it came with the copy or the
// user added it, and it is never remembered as asked unless it was sent (the first 0.9.2 cut
// skipped every clip in a copy and remembered it as asked, so a file the user added to a copy was
// never set). The chat shows the request as one plain line ("Setting colour and sound for 3 new
// clips…"); when one fails, nothing more goes on its own until Retry, and its one failure line
// replaces the last (0.9.1 stacked a "Claude stopped" card per request).
//
// It also reads the film's own settings again when the chat's turn ends: film.json (a value set by
// hand that the chat changed goes back, state/film02.ts) and the film's mix (state/sound.ts).
import { createEffect, createRoot, on } from "solid-js";
import { createStore } from "solid-js/store";
import { inTauri, isPreview } from "../engine";
import type { Timeline, TlClip } from "../engine/timeline";
import { chat, isHarness, openQuestion, preparedLine, sendPrepared } from "./chat";
import { ed, edReplaced, edVersion, view } from "./edit";
import { editsOf, onEdit } from "./clipfx";
import { changedPaths, handOf } from "./byhand";
import { fin, noEdits } from "./finish";
import { film } from "./film";
import { look, lookAfterChat, lookBeforeChat } from "./film02";
import { loadSound, snd } from "./sound";
import { sessionClip } from "../studio/player-state";
import { finishFileOf } from "../engine/finishfile";

/** A clip waiting for the AI: footage on the edit (by its file) or a clip in the player. */
export interface NewClip {
  /** "edit:<source>" or "finish:<clip path>". */
  key: string;
  where: "edit" | "finish";
  /** The file, from the film's folder. */
  file: string;
  /** It plays in a film just made as a copy: it waits for the user's click and never goes on its own. */
  held?: boolean;
}

export const [fp, setFp] = createStore<{
  /** The film these are for. */
  film: string | null;
  /** New clips with nothing set, waiting to go to the chat (or for the user's click when it's off). */
  waiting: NewClip[];
  /** The last request sent: when and for which files. */
  sent: { at: number; files: string[] } | null;
  /** The last request didn't go through: why, and its clips (Retry sends them again). Nothing more
   *  goes on its own meanwhile, so failures never stack up in the chat. */
  failed: { why: string; clips: NewClip[] } | null;
}>({ film: null, waiting: [], sent: null, failed: null });

/**
 * A file the app rendered itself is no new footage: the edit's exports and previews (out/timeline-*,
 * and what this session exported), its stems, variants and music previews, and the film's other
 * versions in exports/ (the Library counts that folder as renders too: rw-studio library.rs). A
 * folder of the user's with a like name (export/) is theirs.
 * 0.9.1 asked the chat to set the look and sound of the edit's own export when it played.
 */
export function appRendered(file: string): boolean {
  const f = file.replace(/\\/g, "/").replace(/^\.\//, "");
  if (ed.exports.includes(f) || ed.preview === f) return true;
  return /^out\/(timeline-[^/]*|stems\/.*|variants\/.*|music-preview-[^/]*)$/i.test(f) || /^exports\//i.test(f);
}

/* A film made as a copy (Duplicate, Make a Short) has its clips already: nothing goes on its own
   for the clip in its player (it waits for the user's click). From the first message its chat
   finishes there, clips are new as usual. */
const COPY = (path: string) => `rw.firstpass.copy.${path}`;
/** The film at `path` was just made as a copy of another (shell/actions.ts duplicateFilms). */
export function markCopy(path: string) {
  try {
    localStorage.setItem(COPY(path), "1");
  } catch {
    // not kept this time
  }
}
const isCopy = (path: string) => {
  try {
    return localStorage.getItem(COPY(path)) === "1";
  } catch {
    return false;
  }
};

/** On unless the film's film.json says it's off (read when the film opens). */
export const aiSetsNewClips = () => (look.path === film.path ? look.ai_sets_new_clips : true);

/* ------------------------------------------------------------ remembered */

// Clips in the player are asked about once (they play again and again). Clips on the edit are
// asked about when they're put there: a file new to the edit, or every file of a new edit.
const STORE = (path: string) => `rw.firstpass.${path}`;
function asked(path: string): Set<string> {
  try {
    return new Set(JSON.parse(localStorage.getItem(STORE(path)) ?? "[]") as string[]);
  } catch {
    return new Set();
  }
}
/** These clips in the player were asked about (or saved with their look): never again. */
export function markAsked(path: string, keys: string[]) {
  if (!keys.length) return;
  const s = asked(path);
  for (const k of keys) s.add(k);
  try {
    // The newest 500 are plenty: an edit's clips, and the films the chat made.
    localStorage.setItem(STORE(path), JSON.stringify([...s].slice(-500)));
  } catch {
    // not kept this time
  }
}

/* ------------------------------------------------------------ what's set */

const clipsOf = (tl: Timeline | null): { clip: TlClip; kind: "video" | "audio" }[] =>
  (tl?.tracks ?? []).flatMap((t) => t.items.filter((i): i is TlClip => i.kind === "clip").map((clip) => ({ clip, kind: t.kind })));
const sourcesOf = (tl: Timeline | null) => new Set(clipsOf(tl).map((c) => c.clip.source));

/** Every clip on the edit from `source` is as it came: no value set, by the AI or by hand. */
function untouchedOnEdit(source: string): boolean {
  const all = clipsOf(view.tl);
  const mine = all.filter((c) => c.clip.source === source);
  if (!mine.length) return false;
  const byId = new Map(all.map((c) => [c.clip.id, c]));
  return mine.every(({ clip, kind }) => {
    if (handOf(clip.effects).length) return false;
    const mate = clip.link ? byId.get(clip.link)?.clip ?? null : null;
    const [pic, snd] = kind === "video" ? [clip, mate] : [mate, clip];
    return !changedPaths(noEdits(), editsOf(pic, snd), "edit").length;
  });
}
/** The clip in the player is as it came: no file of settings yet, nothing set by hand. */
const untouchedInFinish = (file: string) => !onEdit() && sessionClip()?.path === file && fin.file === "absent" && !fin.edits.set_by_hand.length;
const stillNew = (c: NewClip) => (c.where === "edit" ? untouchedOnEdit(c.file) : untouchedInFinish(c.file));

/* ------------------------------------------------------------ the request */

const NOTE = `(Reelwright sent this because "AI sets the look and sound of new clips" is on.)`;
/** The prepared request: plain, by the names in SETTINGS.md, with the hand-set rule. */
export function requestFor(clips: NewClip[], auto = true): string {
  const edit = clips.filter((c) => c.where === "edit").map((c) => c.file);
  const finish = clips.filter((c) => c.where === "finish").map((c) => c.file);
  const list = (l: string[]) => l.join(", ");
  const parts: string[] = [];
  if (edit.length)
    parts.push(
      `Set the look, sound and fixes of the ${edit.length === 1 ? "clip" : "clips"} just put on the edit (${list(edit)}), as you would from the start: in each clip's effects in edit/timeline.json, by the names in .reelwright/reference/SETTINGS.md (the picture's values on its video clip, the sound's on its audio clip).`,
    );
  if (finish.length)
    parts.push(
      `Set the look, sound and fixes of ${list(finish)}, playing in the player: in ${list(finish.map(finishFileOf))}, by the names in .reelwright/reference/SETTINGS.md.`,
    );
  parts.push("Leave every value listed in set_by_hand as it is. Then say in a line or two what you set and why.");
  if (auto) parts.push(NOTE);
  return parts.join(" ");
}

let timer: ReturnType<typeof setTimeout> | undefined;
/** Send what's waiting, if it can go now: on, no message running, a film chat. */
function flush(byClick = false) {
  clearTimeout(timer);
  timer = undefined;
  const path = fp.film;
  if (!path || path !== film.path) return false;
  const done = asked(path);
  const all = fp.waiting.filter((c) => (c.where === "edit" || !done.has(c.key)) && stillNew(c));
  // Gone from the edit, set by hand or by the chat meanwhile: nothing to ask about those.
  setFp("waiting", all);
  // A fresh copy's clip in the player goes only on the user's click.
  const now = byClick ? all : all.filter((c) => !c.held);
  if (!now.length || (!byClick && !aiSetsNewClips())) return false;
  // The last one didn't go through: nothing more goes on its own until Retry.
  if (!byClick && fp.failed) return false;
  if (chat.request || !isHarness(path)) return false;
  const files = new Set(now.map((c) => c.file)).size;
  const ok = sendPrepared(path, requestFor(now, !byClick), {
    shown: preparedLine(files),
    onEnd: (failed) => {
      if (fp.film !== path) return;
      setFp("failed", failed ? { why: failed, clips: now } : null);
    },
  });
  if (!ok) return false;
  markAsked(
    path,
    now.filter((c) => c.where === "finish").map((c) => c.key),
  );
  setFp({ waiting: all.filter((c) => !now.includes(c)), sent: { at: Date.now(), files: now.map((c) => c.file) } });
  return true;
}
/** "Let the AI set them": the waiting request, now (when it's off, or it waits behind a running message). */
export const askNow = () => flush(true);
/** Retry: what didn't go through goes again, with anything new, in one request. */
export function retry() {
  const f = fp.failed;
  if (!f) return false;
  setFp({ failed: null, waiting: [...f.clips.filter((c) => !fp.waiting.some((w) => w.key === c.key)), ...fp.waiting] });
  return flush(true);
}

function queue(clips: NewClip[]) {
  const path = film.path;
  if (!path || !clips.length) return;
  const done = asked(path);
  // Files the app rendered itself are never asked about.
  const mine = clips.filter((c) => appRendered(c.file));
  if (mine.length) markAsked(path, mine.filter((c) => c.where === "finish").map((c) => c.key));
  // In a film just made as a copy, the clip in the player waits for the user's click (held): it may
  // have come with the copy, or be a file the user added, and only a clip that was sent is remembered.
  const copy = isCopy(path);
  const fresh = clips
    .filter((c) => !mine.includes(c) && (c.where === "edit" || !done.has(c.key)) && !fp.waiting.some((w) => w.key === c.key))
    .map((c): NewClip => (copy && c.where === "finish" ? { ...c, held: true } : c));
  if (!fresh.length) return;
  setFp("waiting", (w) => [...w, ...fresh]);
  // Clips added one after another (a drop, then another) are one request.
  clearTimeout(timer);
  timer = setTimeout(() => void flush(), 2000);
}

/* ------------------------------------------------------------ watching */

createRoot(() => {
  if (!inTauri() && !isPreview()) return;
  // Another film: start again.
  createEffect(
    on(
      () => film.path,
      (path) => {
        clearTimeout(timer);
        setFp({ film: path, waiting: [], sent: null, failed: null });
      },
    ),
  );

  // The edit: a file the user puts on it is new, and so is every file of a new edit or an import
  // (its clips have nothing set). The clips on it when it opens, and those the chat put there (read
  // from the file after the chat wrote it), aren't asked about; nor are a cut's halves or a copy of
  // a clip already on it. What the user adds while a message runs waits for it to end.
  let known: { path: string; sources: Set<string>; replaced: number } | null = null;
  createEffect(
    on(
      () => [ed.path, ed.loaded, edVersion()] as const,
      ([path, loaded]) => {
        if (!path || !loaded) return;
        const now = sourcesOf(view.tl);
        const replaced = edReplaced();
        const was = known?.path === path ? known : null;
        known = { path, sources: now, replaced };
        if (!was || ed.loading || path !== film.path) return;
        const added = replaced !== was.replaced ? [...now] : [...now].filter((s) => !was.sources.has(s));
        queue(added.map((file): NewClip => ({ key: `edit:${file}`, where: "edit", file })));
      },
    ),
  );

  // A clip the chat made plays with nothing set yet (no settings file).
  createEffect(
    on(
      () => (fin.file === "absent" && !onEdit() ? sessionClip()?.path ?? null : null),
      (file) => {
        if (file && untouchedInFinish(file)) queue([{ key: `finish:${file}`, where: "finish", file }]);
      },
    ),
  );

  // A message began: the film's own settings as the user left them, for its end. A message ended:
  // the film's own settings again (whichever film is open now), and what waited behind it goes.
  createEffect(
    on(
      () => chat.request?.film ?? null,
      (now, was) => {
        if (was && was !== now && isHarness(was)) void lookAfterChat(was);
        if (now && now !== was && isHarness(now)) void lookBeforeChat(now);
        if (now || !was) return;
        // A copied film's chat has worked in it: what it makes from now on is new.
        if (isCopy(was))
          try {
            localStorage.removeItem(COPY(was));
          } catch {
            // kept a while longer
          }
        if (was === film.path && snd.path === was) void loadSound(was);
        if (fp.waiting.length) timer = setTimeout(() => void flush(), 600);
      },
    ),
  );
  // A question the chat asked is answered: what waited behind it goes.
  createEffect(
    on(
      () => (film.path ? !!openQuestion(film.path) : false),
      (open, was) => {
        if (was && !open && fp.waiting.length) timer = setTimeout(() => void flush(), 600);
      },
    ),
  );
  // Turned on with clips waiting: they go.
  createEffect(
    on(aiSetsNewClips, (yes) => {
      if (yes && fp.waiting.length) void flush();
    }),
  );
});
