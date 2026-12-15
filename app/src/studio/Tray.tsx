// The tool tray (0.3), by the composer. The conversation is the tool: every
// item here becomes words in the composer or a request that makes the
// Director ask, never an editor of its own. Typing the same thing works just
// as well.
// - Quick starts put an editable starter in the composer, its first blank selected.
// - Ask me sends a short request; the Director asks 2 to 4 questions on its
//   usual question cards, with answers to click.
// - Always holds standing preferences (state/prefs.ts), set by a click or by
//   saying "Always …" in chat; they go at the top of every request.
// - Files dropped on the tray go into the film's assets (state/assets.ts).
import { createSignal, For, Show } from "solid-js";
import type { TrayPrefs } from "../engine/assets";
import { addDropped } from "../state/assets";
import { addToComposer, chat, openQuestion, send } from "../state/chat";
import { CAPTIONS, MOODS, NO_PREFS, PACES, prefChips, prefs, savePrefs, setPref, SHAPES } from "../state/prefs";
import { tell } from "../shell/actions";
import { I } from "../ui/icons";

/** Starters: plain words with blanks (___) to fill in. Cutdowns, thumbnails and languages say when their engine arrives. */
export const STARTERS: { id: string; label: string; text: string }[] = [
  { id: "assets", label: "Assets", text: "Use the files in this film's assets: open on ___, and show ___ while the narration talks about ___." },
  { id: "brand", label: "Brand", text: "Build a brand for ___: mood ___, audience ___, colors ___." },
  { id: "style", label: "Style", text: "Give this film a style: ___ (for example a navy stage with glowing shapes, or warm paper and hand-drawn lines)." },
  { id: "animation", label: "Animation", text: "Animate ___: bring the words in one at a time, and ___." },
  { id: "music", label: "Music", text: "Find music for this film: mood ___, tempo ___, no vocals." },
  { id: "captions", label: "Captions", text: "Add captions: ___ (burned in, or as subtitle files), styled ___." },
  { id: "shape", label: "Shape", text: "Make this film ___ (vertical 9:16, square 1:1, portrait 4:5 or landscape 16:9)." },
  { id: "cutdowns", label: "Cutdowns", text: "Plan a ___-second cutdown for ___ from this film, with the moments to keep. (Making cutdowns is coming in 0.3.1; for now the Director can plan one.)" },
  { id: "thumbnail", label: "Thumbnail", text: "Plan a thumbnail for ___ showing ___, with the words ___. (Making thumbnails is coming in 0.3.1; for now the Director can plan one.)" },
  { id: "language", label: "Language", text: "Plan captions in ___ for this film. (Translated captions are coming in 0.3.2; for now the Director can draft the wording.)" },
];

/** Guided requests: the Director asks a few questions with answers to click, then gets on with it. */
export const GUIDED: { id: string; label: string; text: string }[] = [
  { id: "brand", label: "Brand", text: "Ask me 2 to 4 quick questions about a brand for this film (name, mood, audience, colors), one at a time with answers I can click. Then propose the brand." },
  { id: "style", label: "Style", text: "Ask me 2 to 4 quick questions about the style of this film (look, colors, type, how things move), one at a time with answers I can click. Then propose the style." },
  { id: "animation", label: "Animation", text: "Ask me 2 to 4 quick questions about how things should move in this film, one at a time with answers I can click. Then propose the animation." },
  { id: "music", label: "Music", text: "Ask me 2 to 4 quick questions about music for this film (mood, tempo, vocals), one at a time with answers I can click. Then suggest tracks." },
];

type Tab = "start" | "ask" | "always";

function Opt<T>(props: { on: boolean; label: string; value: T; set: (v: T | null) => void }) {
  return (
    <button type="button" class="trc" classList={{ on: props.on }} aria-pressed={props.on} onClick={() => props.set(props.on ? null : props.value)}>
      {props.label}
    </button>
  );
}

export default function Tray(props: { thread: string; width: number }) {
  const [tab, setTab] = createSignal<Tab | null>(null);
  const [over, setOver] = createSignal(false);
  const [mood, setMood] = createSignal("");
  const film = () => (props.thread === "library" || props.thread === "none" ? null : props.thread);
  const toggle = (t: Tab) => setTab((x) => (x === t ? null : t));
  const saving = async <K extends keyof TrayPrefs>(key: K, value: TrayPrefs[K]) => {
    try {
      await setPref(key, value);
    } catch (e) {
      tell((e as { title?: string }).title ?? "The preference was not saved.");
    }
  };
  const answering = () => chat.working && chat.request?.film === props.thread;
  const busy = () => answering() || !!openQuestion(props.thread);
  const ask = (text: string) => {
    if (busy()) return tell(answering() ? "The Director is still answering; ask once it finishes." : "Answer the open question first.");
    void send(props.thread, text);
  };
  const chips = () => prefChips();
  return (
    <div
      class="tray"
      classList={{ drop: over() }}
      data-tray
      onDragOver={(e) => {
        if (!e.dataTransfer?.types.includes("Files")) return;
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        if (e.dataTransfer?.files.length) void addDropped(film(), e.dataTransfer.files);
      }}
    >
      <div class="trh">
        <button type="button" class="trt" classList={{ on: tab() === "start" }} data-tray-tab="start" title="Ready-made requests to start from: pick one and fill in its blanks" onClick={() => toggle("start")}>
          Quick starts
        </button>
        <button type="button" class="trt" classList={{ on: tab() === "ask" }} data-tray-tab="ask" title="Have the chat ask you a few short questions, with answers to click" onClick={() => toggle("ask")}>
          Ask me
        </button>
        <button type="button" class="trt" classList={{ on: tab() === "always" }} data-tray-tab="always" title="Things the chat should do every time in this film, like a pace, a mood or a shape" onClick={() => toggle("always")}>
          Always
          <Show when={chips().length}>
            <em>{chips().length}</em>
          </Show>
        </button>
        <Show when={over()} fallback={
          <Show when={chips().length && tab() !== "always"} fallback={<Show when={props.width >= 420}><span class="trp faint">Drop files to add them to the film</span></Show>}>
            <span class="trp" data-tray-prefs title="Standing preferences: they go at the top of every request">
              {chips().map((c) => c.text).join(" · ")}
            </span>
          </Show>
        }>
          <span class="trp drophint">
            <I n="plus" s="xs" />
            {film() ? "Drop to add to the film's assets" : "Open a film to add files"}
          </span>
        </Show>
      </div>
      <Show when={tab() === "start"}>
        <div class="trb" data-tray-body="start">
          <For each={STARTERS}>
            {(s) => (
              <button type="button" class="trc" data-starter={s.id} title={s.text} onClick={() => addToComposer(s.text)}>
                {s.label}
              </button>
            )}
          </For>
        </div>
      </Show>
      <Show when={tab() === "ask"}>
        <div class="trb" data-tray-body="ask">
          <span class="trl">The Director asks a few questions about</span>
          <For each={GUIDED}>
            {(g) => (
              <button type="button" class="trc" data-guided={g.id} title={g.text} disabled={busy()} onClick={() => ask(g.text)}>
                {g.label}
              </button>
            )}
          </For>
        </div>
      </Show>
      <Show when={tab() === "always"}>
        <div class="trb trg" data-tray-body="always">
          <span class="trl">Shape</span>
          <div class="tro">
            <For each={SHAPES}>{([v, l]) => <Opt on={prefs.shape === v} label={l} value={v} set={(x) => void saving("shape", x)} />}</For>
          </div>
          <span class="trl">Captions</span>
          <div class="tro">
            <For each={CAPTIONS}>{([v, l]) => <Opt on={prefs.captions === v} label={l} value={v} set={(x) => void saving("captions", x)} />}</For>
          </div>
          <span class="trl">Brand</span>
          <div class="tro">
            <Opt on={prefs.brand === true} label="Use my brand" value={true} set={(x) => void saving("brand", x)} />
            <Opt on={prefs.brand === false} label="No brand" value={false} set={(x) => void saving("brand", x)} />
          </div>
          <span class="trl">Music</span>
          <div class="tro">
            <For each={MOODS}>{(m) => <Opt on={prefs.music === m} label={m} value={m} set={(x) => void saving("music", x)} />}</For>
            <input
              class="trin"
              placeholder="or type a mood"
              aria-label="Music mood"
              maxLength={60}
              value={mood()}
              onInput={(e) => setMood(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && mood().trim()) {
                  e.preventDefault();
                  void saving("music", mood().trim()).then(() => setMood(""));
                }
              }}
            />
          </div>
          <span class="trl">Pace</span>
          <div class="tro">
            <For each={PACES}>{([v, l]) => <Opt on={prefs.pace === v} label={l} value={v} set={(x) => void saving("pace", x)} />}</For>
          </div>
          <span class="trf faint">
            Or say it in chat, like “Always make them vertical”. They go at the top of every request, for every film in this Library.
            <Show when={chips().length}>
              {" "}
              <button type="button" class="lnk" data-tray-clear onClick={() => void savePrefs(NO_PREFS).catch(() => tell("The preferences were not cleared."))}>
                Clear all
              </button>
            </Show>
          </span>
        </div>
      </Show>
    </div>
  );
}
