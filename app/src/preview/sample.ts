// Sample data for the browser preview only (never in the app): the film and
// conversations the approved mockups show, so the screenshots can be compared
// with them. Scene names and lengths are the "Shelf Reset Basics" film's
// own (spikes/s1-voice/out pace file, via app/design/src/parts.mjs).
import type { ChatPart, FilmDetails, JobView, LibFilm, LibProject, Library, Note, Provider, ScriptReview, SceneView } from "../engine";

/**
 * ?listing=1: the Marketplace screenshots' sample (0.1.1). Everything shown is something 0.1.1 does: no client or
 * person names, no film scenes rendered on a helper PC, no review cuts or final renders, Claude wrote the script
 * and answers in the Director. The default sample (the approved mockups' moments) is unchanged for the checks.
 */
export const LISTING = new URLSearchParams(location.search).has("listing");
export const ROOT = "C:\\Users\\you\\Videos\\Reelwright";
const PROJECT_NAME: Record<string, string> = { Retail: "Store training" };
const FILM_NAME: Record<string, string> = {};
const P = (name: string) => (LISTING ? PROJECT_NAME[name] ?? name : name);
const F = (name: string) => (LISTING ? FILM_NAME[name] ?? name : name);
/** Only what 0.1.1 makes: a draft (1080p60) and the final film; nothing rendered elsewhere. */
const listingReview = (review: string) => (/^Review cut/.test(review) ? "Draft" : review === "Published" ? "Final" : review);

const SC: [string, number, number][] = [
  ["Cold open", 29.04, 0], ["Intro", 17.98, 0], ["Roadmap", 35.84, 1], ["Today: orders", 27.55, 2], ["Today: ovens", 8.16, 2], ["Today: costs", 26.34, 2],
  ["First week", 24.17, 3], ["Zoom out", 11.23, 3], ["Replay a morning", 22.88, 4], ["Questions", 40.93, 4], ["The plan", 16.12, 4],
  ["Path: volume", 24.94, 5], ["Path: price", 14.69, 5], ["Path: balanced", 26.92, 5], ["Recommendation", 22.67, 6], ["The surprise", 15.41, 6], ["Big orders", 8.98, 6],
  ["Payback", 26.98, 7], ["Yardstick", 22.75, 7], ["Economics", 29.57, 7], ["Rule: bake", 29.23, 8], ["Five recipes", 47.17, 8], ["Rhythm", 37.59, 8], ["Prove it", 18.52, 9], ["Close", 26.26, 9],
];
const CH = ["Cold open", "Roadmap", "Today", "The first week", "Replay a morning", "Three paths", "Recommendation", "Economics", "The rule", "Prove and close"];
const NARR: Record<number, string[]> = {
  0: ["Six in the morning, and the line is already out the door."],
  1: ["This film is about one promise: fresh bread for everyone in line."],
  2: ["Four stops. Today, the first week, the three paths, and the rule."],
  3: ["A customer walks in with an order.", "Three loaves on the list.", "Two are on the rack.", "One is not, and that one is why she came."],
  4: ["Count the loaves that left with the customer."],
  5: ["Every loaf on the rack has a line in the costs."],
};

const SHORT: [string, number][] = [["Open", 6], ["The order", 10], ["Loaf one", 9], ["Loaf two", 9], ["The missing loaf", 12], ["The promise", 12]];
export function shortScenes(): (SceneView & { chapter: string })[] {
  let t = 0;
  return SHORT.map(([name, secs], i) => {
    const s = { id: `s${i + 1}`, template: "", name, narration: ["(narration)"], on_screen: [name], start: t, end: t + secs, chapter: name };
    t += secs;
    return s;
  });
}

export function sampleScenes(): (SceneView & { chapter: string })[] {
  let t = 0;
  return SC.map(([name, secs, ch], i) => {
    const s = { id: `s${String(i + 1).padStart(2, "0")}`, template: i === 3 ? "Falling loaves" : "", name, narration: NARR[i] ?? ["(narration)"], on_screen: i === 3 ? ["TODAY · One order. Every loaf.", "3 loaves on the list", "2 on the rack"] : [name], start: t, end: t + secs, chapter: CH[ch] };
    t += secs;
    return s;
  });
}

const today = (h: number, m: number) => {
  const d = new Date();
  d.setHours(h, m, 0, 0);
  return d.getTime();
};
const day = (month: number, date: number) => new Date(2026, month - 1, date, 10, 0).getTime();

export const PROJECTS: LibProject[] = [
  { id: P("Retail"), selection_id: sampleSelectionId("project Retail"), name: P("Retail"), color: "c3", archived: false, path: `${ROOT}\\${P("Retail")}` },
  { id: P("Planning"), selection_id: sampleSelectionId("project Planning"), name: P("Planning"), color: "c5", archived: false, path: `${ROOT}\\${P("Planning")}` },
  { id: "Marketing Shorts", selection_id: sampleSelectionId("project Marketing Shorts"), name: "Marketing Shorts", color: "c1", archived: false, path: `${ROOT}\\Marketing Shorts` },
  { id: "Reelwright", selection_id: sampleSelectionId("project Reelwright"), name: "Reelwright", color: "c2", archived: false, path: `${ROOT}\\Reelwright` },
  { id: "Pilots 2025", selection_id: sampleSelectionId("project Pilots 2025"), name: "Pilots 2025", color: "c4", archived: true, path: `${ROOT}\\Pilots 2025` },
];
/** A stand-in for the folder identity the real scan reads (volume serial, then the folder's file ID). */
export function sampleSelectionId(seed: string): string {
  let h = 2166136261;
  const hex = (n: number) => {
    let out = "";
    for (let i = 0; i < n; i++) {
      for (const c of `${seed}:${i}`) h = Math.imul(h ^ c.charCodeAt(0), 16777619);
      out += ((h >>> 0) & 15).toString(16);
    }
    return out;
  };
  return `${hex(16)}-${hex(32)}`;
}
const film = (name0: string, project0: string, seconds: number, review0: string, edited: number, ren0: string, poster: number, needs = false): LibFilm =>
  filmRow(F(name0), P(project0), seconds, LISTING ? listingReview(review0) : review0, edited, LISTING && ren0 !== "Not yet" ? "This laptop" : ren0, poster, needs);
const filmRow = (name: string, project: string, seconds: number, review: string, edited: number, ren: string, poster: number, needs = false): LibFilm => ({
  id: `${project}/${name}`,
  selection_id: sampleSelectionId(`${project}/${name}`),
  name,
  project,
  path: `${ROOT}\\${project}\\${name}`,
  status: review === "Writing" ? "writing" : review === "Script review" ? "script" : "made",
  seconds,
  scenes: name === "Shelf Reset Basics" ? 25 : 6,
  edited_ms: edited,
  review,
  needs_you: needs,
  rendered_on: ren,
  poster,
});
export const FILMS: LibFilm[] = [
  film("Shelf Reset Basics", "Retail", 612, "Review cut v3", today(14, 9), "RenderPC", 3),
  film("Budget Walkthrough", "Retail", 760, "Script review", today(11, 30), "Not yet", 13, true),
  film("Front Desk Tour", "Retail", 185, "Final", day(11, 22), "This laptop", 2),
  film("Week in Review", "Planning", 800, "Published", day(11, 20), "RenderPC", 9),
  film("Week in Review, short cut", "Planning", 725, "Review cut v2", day(11, 19), "RenderPC", 10, true),
  film("One Order, Every Loaf", "Marketing Shorts", 45, "Final", day(11, 18), "This laptop", 5),
  film("The Missing Loaf", "Marketing Shorts", 38, "Draft", day(11, 17), "This laptop", 14),
  film("Four Stops", "Marketing Shorts", 52, "Writing", day(11, 16), "Not yet", 11),
  film("Reelwright, the First Look", "Reelwright", 150, "Draft", day(11, 14), "This laptop", 16),
  film("Branch pilot, north", "Pilots 2025", 240, "Final", day(3, 2), "This laptop", 8),
  film("Branch pilot, south", "Pilots 2025", 230, "Final", day(3, 4), "This laptop", 6),
  // The chat-only mockup's film, kept in the archived project so the Library matches its mockup.
  film("Parts counter intro", "Pilots 2025", 58, "Draft", day(3, 9), "This laptop", 3),
];

export function library(empty: boolean): Library {
  // ?conflict=1: a film Explorer put back from the Recycle Bin while another folder has its old name.
  // ?conflict=2: that one, and a film whose name is free but which couldn't be moved back.
  const conflict = new URLSearchParams(location.search).get("conflict");
  const restore_conflicts: Library["restore_conflicts"] = [];
  if (conflict === "1" || conflict === "2")
    restore_conflicts.push({ selection_id: sampleSelectionId("restored"), name: "Front Desk Tour", original: `${ROOT}\\Retail\\Front Desk Tour`, restored: `${ROOT}\\Retail\\.rw-recycle-gK7rcy\\Front Desk Tour`, reason: "original_name_occupied" });
  if (conflict === "2")
    restore_conflicts.push({ selection_id: sampleSelectionId("held"), name: "Parts counter intro", original: `${ROOT}\\Parts counter intro`, restored: `${ROOT}\\.rw-recycle-Rt4mQe\\Parts counter intro`, reason: "not_moved_back" });
  // ?editfilm=1: two films cut on the Edit timeline (no script), as the scan reports them: one with three
  // clips and an exported video, one with an edit nothing was exported from.
  const cut = (name: string, edit_clips: number, exports: number, edited: number): LibFilm => ({
    id: `${P("Retail")}/${name}`, selection_id: sampleSelectionId(`edit ${name}`), name, project: P("Retail"), path: `${ROOT}\${P("Retail")}\${name}`,
    status: "writing", seconds: null, scenes: 0, edited_ms: edited, edit_clips, exports, poster: 4,
  });
  const edits = new URLSearchParams(location.search).get("editfilm") === "1" ? [cut("Counter Walkthrough", 3, 1, today(15, 5)), cut("Stockroom Notes", 1, 0, today(15, 0))] : [];
  return empty ? { root: ROOT, created: true, projects: [], films: [], restore_conflicts: [] } : { root: ROOT, created: false, projects: PROJECTS, films: [...edits, ...FILMS], restore_conflicts };
}

const GB = 1024 ** 3;
export function details(path: string): FilmDetails {
  const p = (name: string, bytes: number, ms: number, sub = "out") => ({ name, path: `${path}\\${sub}\\${name}.mp4`, bytes, modified_ms: ms });
  if (path.endsWith("Shelf Reset Basics"))
    return {
      path,
      cuts: LISTING ? [p("Draft", 0.41 * GB, today(10, 12))] : [p("Review cut v3", 0.41 * GB, today(10, 12)), p("Review cut v2", 0.4 * GB, day(11, 22)), p("Draft", 0.38 * GB, day(11, 21))],
      exports: [p("16:9 · 1080p", 412 * 1024 ** 2, day(11, 22), "exports")],
      recordings: [
        { name: "gif Pronunciation", path: `${path}\\recordings\\gif.wav`, bytes: 192 * 1024, modified_ms: today(13, 40) },
        { name: "cash register Sound I need", path: `${path}\\recordings\\cash-register.wav`, bytes: 384 * 1024, modified_ms: today(13, 10) },
        { name: "flicker at 1:48 Note", path: `${path}\\recordings\\flicker.wav`, bytes: 672 * 1024, modified_ms: today(12, 2) },
      ],
      size: { renders: 2.9 * GB, voice: 1.0 * GB, recordings: 0.6 * GB, other: 1.9 * GB, total: 6.4 * GB },
    };
  return { path, cuts: [p("Draft", 0.2 * GB, day(11, 18))], exports: [], recordings: [], size: { renders: 0.6 * GB, voice: 0.2 * GB, recordings: 0, other: 0.1 * GB, total: 0.9 * GB } };
}

export const NOTES: Note[] = [
  { n: 1, t: 42, text: "The title holds too long", state: "fixed" },
  { n: 2, t: 108, text: "Loaves flicker as they fall", state: "act" },
  { n: 3, t: 349, text: "Say the path names slower", state: "open" },
  { n: 4, t: 482, text: "Gold for the third bar", state: "open" },
];
/** A make in progress on the sample film, as rw_studio::make reports one. */
export function sampleJob(): JobView {
  const now = Date.now();
  const finish = new Date();
  finish.setHours(14, 14, 0, 0);
  return {
    id: "make-sample-1", film: `${ROOT}\\Retail\\Shelf Reset Basics`, film_name: "Shelf Reset Basics", kind: "make", provider: "codex", review: "stop",
    state: "running", stage: "render", text: "Rendering scene 04 · frame 6 of 48", fraction: 0.13, started_ms: now - 40_000, updated_ms: now,
    finish_ms: Math.max(finish.getTime(), now + 120_000), finished_ms: null, seconds: 40,
    scenes: SC.map((_s, i) => ({ id: `s${String(i + 1).padStart(2, "0")}`, voice: "reused", render: i === 3 ? "rendering" : "skipped", frames_done: i === 3 ? 6 : 0, frames: i === 3 ? 48 : 0 })),
    lines_total: 25, lines_done: 25, takes_voiced: 0, takes_reused: 25, rendered: [], skipped: [], device: "D3D12: NVIDIA GeForce RTX 4090", tokens: null, output: null, duration: null,
    stage_seconds: {}, error: null, question: null, sign_in: null, log: null,
  };
}

/**
 * The sample film's script as script_review reads it: script v4, one line
 * changed since v3. It is approved (the film is at Review cut v3) unless the
 * URL asks for ?scriptgate=review, the review-script mockup's moment.
 */
export function sampleReview(path: string): ScriptReview {
  const waiting = new URLSearchParams(location.search).get("scriptgate") === "review";
  const lines: Record<number, [string, string | null][]> = {
    2: [["Four stops. Today, the first week, the three paths, and the rule.", null]],
    3: [["A customer walks in with an order.", null], ["Three loaves on the list.", null], ["Two are on the rack.", null], ["One is not, and that one is why she came.", null]],
    4: [["Count the loaves that left with the customer.", "Count what left with the customer."]],
    5: [["Every loaf on the rack has a line in the costs.", null], [LISTING ? "Every line of it started as a guess about a morning like this one." : "Last year flour alone cost twelve thousand dollars, and every line of it started as a guess about a morning like this one.", null]],
    6: [["The first week ran one oven and kept every order it saw.", null]],
    7: [["Now step back from one bakery to the whole street.", null]],
    8: [["Take one real morning and play it again with a different rule.", null]],
    9: [["Three questions decide what the rack should hold.", null], ["What sells every day?", null], ["What does a customer wait for?", null], ["What sits and goes stale?", null]],
  };
  const scenes = SC.map(([name, secs], i) => ({
    id: `s${String(i + 1).padStart(2, "0")}`,
    template: i === 3 ? "units_stack" : i === 5 ? "bar_chart" : "statement",
    name,
    on_screen: [name],
    seconds: secs,
    estimated: false,
    rendered: true,
    lines: (lines[i] ?? [[NARR[i]?.[0] ?? `${name}.`, null]]).map(([text, was], k) => ({ id: `s${String(i + 1).padStart(2, "0")}-n${String(k + 1).padStart(3, "0")}`, text, words: text.split(/\s+/).length, seconds: secs / Math.max(1, (lines[i] ?? [1]).length), estimated: false, was: waiting ? was : null })),
  }));
  return {
    path, title: "Shelf Reset Basics", words: 1658, seconds: 612, estimated: false, changes: waiting ? 1 : 0, baseline: "approval",
    gate: { state: waiting ? "review" : "approved", policy: "stop", approved_once: true, brief_changed: false, script_done: true, provider: LISTING ? "claude" : "codex", tokens: 58210 },
    scenes,
  };
}

/** ?listing=1: what the Director really does in 0.1.1, with Claude: a line edit (Edit > Undo takes it back) and a question. */
const LISTING_MAIN: ChatPart[] = [
  { kind: "acts", acts: [{ text: "**Made the draft** · 25 scenes, 10:12 · narrated and rendered on this laptop" }] },
  { kind: "reply", text: "The draft is ready: 1080p, 60 frames a second.", actions: [{ label: "Play it", icon: "play", send: "__play" }] },
  { kind: "user", text: "The last line of Today: orders is too long. Make it shorter." },
  { kind: "acts", acts: [{ text: "**Changed line s04-n004** · by the Director (Claude)" }] },
  { kind: "reply", text: "It now reads: One is missing, and that is why he came. Only that line is voiced again when you make the film. Edit > Undo takes it back.", meta: "claude-opus-5-5 · high · 6,240 tokens" },
  {
    kind: "question",
    who: "The Director asks",
    where: "Scene 06 · Today: costs",
    text: "The brief gives two figures for the cost total. Which one should scene 06 use?",
    options: ["The finance figure", "The sales figure", "Neither"],
    foot: "The Director waits for your answer",
  },
];
/** The demo writer question's id: the preview's question_answer takes one answer for it, as a
 *  waiting writer would (install.ts), so answering the card really closes it. */
export const WRITER_QID = "1764100000000-q1";
/** ?issues=typed: the writer's question that wants typed words (no options; rw-agents allows one
 *  with allow_text and no options). It waits for an answer like the one with options. */
export const TYPED_QID = "1764100000000-q3";
const DEFAULT_MAIN: ChatPart[] = [
  { kind: "acts", acts: [{ text: "**Built Review cut v3** · 10:12 · 2 changes since v2" }] },
  { kind: "reply", text: "Review cut v3 is ready.", actions: [{ label: "Play v3", icon: "clip" }, { label: "What changed" }] },
  { kind: "user", text: "The loaves flicker when they fall. Calm it down.", meta: "Spoken · pinned as note 2 at 1:48" },
  {
    kind: "reply",
    text: "Scene 04 flickers between 1:48 and 1:50: the falling loaves strobe at this speed. I would turn motion blur on and lower the stripe contrast.",
    actions: [{ label: "Calm the motion", primary: true, send: "calm it" }, { label: "Leave it" }, { label: "Show me" }],
  },
  { kind: "user", text: "calm it" },
  {
    kind: "acts",
    acts: [{ text: "**Changed scene 04** · motion blur on, stripe contrast down" }, { text: "**Rendering scene 04** on RenderPC · frame 6 of 48", run: true, open: true }],
    progress: { pct: 13, text: "done 2:14 PM" },
  },
  { kind: "reply", text: "Narration timing is unchanged. Only scene 04 is being redone.", actions: [{ label: "Undo", icon: "undo" }, { label: "Play 1:46 to 1:52, before", icon: "play" }] },
  {
    kind: "question",
    who: "The writer asks",
    where: "Scene 06 · Today: costs",
    text: "The brief gives two cost figures, $12K and $9K. Which one is the cost total?",
    options: ["$12K", "$9K", "Neither"],
    origin: "writer",
    qid: WRITER_QID,
    allowText: true,
    foot: "Scene 06 is paused until you answer. Everything else keeps going.",
  },
];

export const MAIN_CHAT: ChatPart[] = LISTING ? LISTING_MAIN : DEFAULT_MAIN;

/**
 * Shelf Reset Basics' conversation with ?issues: questions that are done never wait for you.
 *  - issues=1: an earlier writer question answered with one of its options, and a Director question
 *    whose message ended before an answer came; the open cost question stays last.
 *  - issues=typed: the open question is the writer's typed one (TYPED_QID, no options), and the
 *    conversation went on below it (the Director changed two scenes meanwhile), so its card is
 *    out of view at the bottom of the chat.
 *  - issues=choice: the open question is the Director's, answered by its options only.
 */
export function issuesChat(which: string | null): ChatPart[] {
  if (LISTING || !which) return MAIN_CHAT;
  const open = DEFAULT_MAIN[DEFAULT_MAIN.length - 1];
  const before = DEFAULT_MAIN.slice(0, -1);
  if (which === "typed")
    return [...before, {
      kind: "question", origin: "writer", who: "The writer asks", where: "Scene 25 · End card",
      text: "What should the end card say under the store's name?", options: [], allowText: true, qid: TYPED_QID,
      foot: "The script is paused until you answer",
    },
    { kind: "user", text: "While that waits: make the restock scene two seconds shorter." },
    { kind: "acts", acts: [{ text: "**Changed scene 11** · 2 seconds shorter, narration unchanged" }] },
    { kind: "reply", text: "Scene 11 now runs 0:14. Its narration still fits; only its pictures are redone when you make the film. Edit > Undo takes it back." },
    { kind: "user", text: "And slow the shelf pan in scene 12 a little." },
    { kind: "acts", acts: [{ text: "**Changed scene 12** · the shelf pan 20% slower" }] },
    { kind: "reply", text: "The pan in scene 12 now takes 3.6 seconds instead of 3. Edit > Undo takes it back." },
    { kind: "user", text: "Make the cold open's title a little bigger." },
    { kind: "acts", acts: [{ text: "**Changed scene 01** · the title 10% larger" }] },
    { kind: "reply", text: "The cold open's title is 10% larger. Edit > Undo takes it back." },
    { kind: "user", text: "Is the music too loud under the narration in scene 07?" },
    { kind: "reply", text: "Scene 07's music sits 14 dB under the narration, the same as the other scenes. I would leave it." },
    { kind: "user", text: "How long is the film now?" },
    { kind: "reply", text: "10:10, two seconds shorter than Review cut v3." },
    { kind: "user", text: "Good. Keep the captions as they are." },
    { kind: "reply", text: "The captions stay as they are." }];
  if (which === "choice")
    return [...before, {
      kind: "question", origin: "director", who: "The Director asks", where: "Scene 11 · Restock",
      text: "Should the restock scene keep its music?", options: ["Keep it", "Take it out"], allowText: false,
      qid: "d-1764100000000-2", rid: "1764100000001",
    }];
  return [
    before[0],
    {
      kind: "question", origin: "writer", who: "The writer asks", where: "Scene 02 · Opening",
      text: "Should the opening show the store sign or the empty shelf first?", options: ["The store sign", "The empty shelf"],
      qid: "1764100000000-q0", answered: "The empty shelf",
    },
    {
      kind: "question", origin: "director", who: "The Director asks", where: "Scene 11 · Restock",
      text: "Should the restock scene keep its music?", options: ["Keep it", "Take it out"],
      qid: "d-1764100000000-1", rid: "1764100000000", answered: "Not answered: the message ended",
    },
    ...before.slice(1),
    open,
  ];
}

/** ?listing=1: the script review's conversation, with Claude as the writer. */
const LISTING_REVIEW: ChatPart[] = [
  { kind: "acts", acts: [{ text: "**Claude wrote script v4** · 1,658 words · 25 scenes" }, { text: "**Asked you 1 question** · which figure scene 06 uses" }] },
  { kind: "ready", who: "Script ready for your review", text: "It stops here because your review settings say so. Nothing is voiced until you approve it.", actions: [{ label: "Review the script", primary: true, send: "__review" }] },
];
/** The script review mockup's conversation (app/design/src/build-obs2.mjs, chatFor("script")). */
const DEFAULT_REVIEW: ChatPart[] = [
  { kind: "acts", acts: [{ text: "**Wrote script v4** · 1,658 words · 25 scenes" }, { text: "**Asked you 1 question** · the cost total" }, { text: "**Second opinion from Claude** · 2 suggestions" }] },
  { kind: "ready", who: "Script ready for your review", text: "It stops here because your review settings say so. Voicing it next takes about 11 minutes on this laptop.", actions: [{ label: "Review the script", primary: true, send: "__review" }] },
  { kind: "user", text: "is the costs scene too long?" },
  { kind: "reply", text: "Scene 06 runs 26 seconds, the longest in Today. I can cut its second sentence and save 7 seconds.", actions: [{ label: "Show the cut" }, { label: "Do it" }] },
];

export const REVIEW_CHAT: ChatPart[] = LISTING ? LISTING_REVIEW : DEFAULT_REVIEW;

// ?listing=1: the app's Library has no conversation of its own (state/chat.ts), so the listing shows none.
export const LIBRARY_CHAT: ChatPart[] = LISTING ? [] : [
  { kind: "user", text: "show me what is waiting on me" },
  { kind: "acts", acts: [{ text: "**Filtered the Library** · 2 films need you" }] },
  {
    kind: "reply",
    text: "**Budget Walkthrough** is waiting on your script review, and **Week in Review, short cut** has a question open.",
    actions: [{ label: "Show them", primary: true }, { label: "Open the script" }],
  },
  { kind: "user", text: "put the Retail films in one project" },
  { kind: "acts", acts: [{ text: "**Moved 3 films** into Retail · folders moved in Videos\\Reelwright", open: true }] },
  { kind: "reply", text: "Done. You can undo it.", actions: [{ label: "Undo", icon: "undo" }] },
];

// The chat-only mockup's conversation: a typed request to a preview, with a treatment choice,
// a settings line and render progress.
export const START_CHAT: ChatPart[] = [
  { kind: "user", text: "Make a 60-second intro for our parts counter, for LinkedIn. Use these.", files: [{ icon: "brief", name: "about-us.docx", meta: "Word · 48 KB" }, { icon: "image", name: "logo.svg", meta: "Image · 14 KB" }] },
  { kind: "acts", acts: [{ text: "**Read 2 files** · found the company name, 3 services and the brand colors" }] },
  { kind: "reply", text: "Three treatments. Say which one, or ask for different ones." },
  {
    kind: "cards",
    cards: [
      { n: 1, title: "The morning rush", text: "Six in the morning, out the door at the bakery.", poster: 10 },
      { n: 2, title: "Every order filled", text: "One order fills loaf by loaf while the narrator counts.", poster: 3, on: true },
      { n: 3, title: "By the numbers", text: "Three numbers about the bakery, one per beat.", poster: 9 },
    ],
  },
  { kind: "user", text: "the second one" },
  { kind: "acts", acts: [{ text: "**Wrote the script, drew 6 scenes, voiced and rendered a preview** · 3 min 28 s on this laptop" }] },
  { kind: "strip", posters: [8, 3, 4, 5, 9, 2] },
  {
    kind: "reply",
    text: "**1080p 30, 16:9, loudness for LinkedIn.** Chosen because you said LinkedIn, and it renders on this laptop in about 3 minutes.",
    actions: [{ label: "Preview · 0:58", icon: "clip" }],
  },
  { kind: "user", text: "make it 4K 60" },
  { kind: "reply", text: "Output is now **4K 60**. Same film, same timing. Sent to RenderPC because it is faster for this." },
  { kind: "acts", acts: [{ text: "**Final render, 4K 60** on RenderPC · scene 2 of 6", run: true, open: true }], progress: { pct: 28, text: "done 3:12 PM" } },
  { kind: "user", text: "publish it to LinkedIn when it finishes" },
  { kind: "question", who: "Reelwright asks", text: '**Post "Parts counter intro" publicly on LinkedIn at about 3:12 PM?**', meta: "Nothing is posted until you answer. Type yes to confirm, or no." },
  { kind: "user", text: "yes" },
  { kind: "acts", acts: [{ text: "**Confirmed by you** at 2:47 PM · posts when the render finishes · type cancel to stop it" }] },
];

export function answer(text: string): ChatPart[] {
  if (/gif|jif/i.test(text))
    return [
      { kind: "acts", acts: [{ text: '**Marked "GIF"** in scene 12 · waiting for how it should sound' }] },
      { kind: "reply", text: "Record it once and I will match it to a spelling. Hold Ctrl+Shift+R, or click Record clip." },
    ];
  return [{ kind: "acts", acts: [{ text: "**Preview** · in the app, the Director session answers here (rw-agents)" }] }];
}

// The providers as providers_list reads them on a developer's laptop (Codex's list from
// its models_cache.json on 2026-11-24, hidden models left out).
const CODEX_ULTRA = ["low", "medium", "high", "xhigh", "max", "ultra"];
const CODEX_MAX = ["low", "medium", "high", "xhigh", "max"];
const DESC: Record<string, string> = {
  low: "Fast responses with lighter reasoning",
  medium: "Balances speed and reasoning depth for everyday tasks",
  high: "Greater reasoning depth for complex problems",
  xhigh: "Extra high reasoning depth for complex problems",
  max: "Maximum reasoning depth for the hardest problems",
  ultra: "Maximum reasoning with automatic task delegation",
};
const codex = (id: string, levels: string[], def: string) => ({ id, label: id, description: null, efforts: levels.map((e) => ({ id: e, description: DESC[e] })), default_effort: def });
export const PROVIDERS: Provider[] = [
  {
    id: "claude",
    name: "Claude",
    signed_in: true,
    source: "Claude Code's effort levels",
    models: [
      ["fable", "Fable 5.2"],
      ["opus", "Opus 5.5"],
      ["sonnet", "Sonnet 5.5"],
      ["haiku", "Haiku 5.5"],
    ].map(([id, label]) => ({ id, label, description: null, efforts: CODEX_MAX.map((e) => ({ id: e, description: null })), default_effort: "high" })),
  },
  {
    id: "codex",
    name: "Codex",
    signed_in: true,
    source: "The Codex CLI's model list",
    models: [
      codex("gpt-6.2-sol", CODEX_ULTRA, "low"),
      codex("gpt-6.2-astra", CODEX_ULTRA, "low"),
      codex("gpt-6.1-terra", CODEX_ULTRA, "low"),
      codex("gpt-6.1-sol", CODEX_ULTRA, "low"),
      codex("gpt-6-astra", CODEX_ULTRA, "medium"),
      codex("gpt-6-sol", CODEX_ULTRA, "medium"),
      codex("gpt-6-luna", CODEX_MAX, "medium"),
      codex("gpt-5.6-sol", CODEX_ULTRA, "low"),
      codex("gpt-5.6-terra", CODEX_ULTRA, "medium"),
      codex("gpt-5.6-luna", CODEX_MAX, "medium"),
    ],
  },
];
