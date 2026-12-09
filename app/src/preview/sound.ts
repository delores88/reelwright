// Music and the mix in the browser preview (development only, never in the
// app), answered as the film engine answers them: `rw music search` (a few
// Openverse-shaped results), `get` and `import` (each asset with its credit,
// built as rw-core music.rs builds it), `list`, `rw film mix` (checked like
// mix.rs) and `rw film mix-preview` (the music review's revision for the mix,
// recorded as the presented music, as 0.2.1 does). 0.2.1 adds `rw music remove`,
// `rw music pixabay` and a Recorder clip's import, in the reply shapes Codex
// confirmed (docs/inbox/codex-rw-021-contract.md, codex-rw-021-query-contract.md).
//
// URL switches: ?music=one starts the sample film with one track in its mix, saved
// the way 0.2.0 saved it (music only: no narration bus, no kind, mute, solo or pan).
// ?pixabay=cancel makes the Pixabay session end cancelled; ?shared=1 says a removed
// track's file is kept for another film.
import type { MixSettings, MusicAsset, MusicCandidate, MusicRights, PixabayAsk } from "../engine/sound";
import { hex64 } from "./slice5";

const NOTICE = "Made using Openverse. Openverse does not endorse or certify Reelwright.";
const CATALOG: MusicCandidate[] = [
  { id: "4f1c2a9e-7b3d-4e2a-9c51-0a6d3e8b1f20", title: "Quiet Morning Piano", artist: "Lena Ortiz", source_url: "https://commons.wikimedia.org/wiki/File:Quiet_Morning_Piano.ogg", preview_url: "https://upload.wikimedia.org/wikipedia/commons/a/a1/Quiet_Morning_Piano.ogg", license: "CC BY 4.0", license_url: "https://creativecommons.org/licenses/by/4.0/", duration_ms: 154000 },
  { id: "9b7e3d10-2c4a-4f8e-b6d2-5e1a7c9f0b34", title: "Documentary Underscore", artist: "Tomas Reyes", source_url: "https://commons.wikimedia.org/wiki/File:Documentary_Underscore.ogg", preview_url: "https://upload.wikimedia.org/wikipedia/commons/b/b2/Documentary_Underscore.ogg", license: "CC BY 3.0", license_url: "https://creativecommons.org/licenses/by/3.0/", duration_ms: 201000 },
  { id: "c2d8f4a6-1e3b-4c7d-8a9f-6b2e0d4c1a57", title: "Field Recording, Light Rain", artist: "Ana Silva", source_url: "https://commons.wikimedia.org/wiki/File:Light_Rain.wav", preview_url: "https://upload.wikimedia.org/wikipedia/commons/c/c3/Light_Rain.wav", license: "CC0 1.0", license_url: "https://creativecommons.org/publicdomain/zero/1.0/", duration_ms: 93000 },
];

const assets: Record<string, MusicAsset[]> = {};
/** As saved in the film: a 0.2.0 film's mix lacks the 0.2.1 fields. */
const mixes: Record<string, Partial<MixSettings>> = {};
/** Every music call, for the checks. */
const calls: { cmd: string; args: Record<string, unknown> }[] = [];

const refuse = (title: string, detail: string, fix: string) => {
  throw { kind: "music", title, detail, fix };
};

/** rw-core music.rs: “title” by artist (license) · source · license link, plus the Openverse CC BY note. */
function creditOf(m: { provider: string; title: string; artist: string; license: string; source_url: string | null; license_url: string | null }) {
  let c = `“${m.title}” by ${m.artist} (${m.license})`;
  for (const u of [m.source_url, m.license_url]) if (u) c += ` · ${u}`;
  if (m.provider === "openverse" && m.license.startsWith("CC BY ")) c += " · Mixed with film audio";
  return c;
}
function store(path: string, m: Omit<MusicAsset, "id" | "path" | "sha256" | "credit" | "media">, ext: string): MusicAsset {
  const sha = hex64(`${m.provider}|${m.title}|${m.artist}|${m.source_url ?? ""}`);
  const id = sha.slice(0, 16);
  const list = (assets[path] ??= []);
  const had = list.find((a) => a.id === id);
  if (had) return had;
  const a: MusicAsset = { ...m, id, path: `music/${sha}.${ext}`, sha256: sha, credit: creditOf(m), media: { path: `${path}\\music\\${sha}.${ext}`, bytes: 1, modified_ms: 1 } };
  list.push(a);
  return a;
}

function sample(path: string) {
  if (assets[path] || new URLSearchParams(location.search).get("music") !== "one") return;
  const c = CATALOG[0];
  const a = store(path, { provider: "openverse", title: c.title, artist: c.artist, source_url: c.source_url, license: c.license, license_url: c.license_url, content_id_note: null }, "ogg");
  // A 0.2.0 mix, as that release saved it.
  mixes[path] = { mode: "auto", tracks: [{ asset_id: a.id, gain: 0.25, start_seconds: 0, trim_seconds: 0, duration_seconds: null, keyframes: [] }] as unknown as MixSettings["tracks"] };
}

/** The film's mix as rw film mix reports it (as saved). */
export function mixOf(path: string): MixSettings {
  sample(path);
  return structuredClone((mixes[path] ?? { mode: "auto", tracks: [] }) as MixSettings);
}
const creditsOf = (path: string) => [...new Set(mixOf(path).tracks.map((t) => (assets[path] ?? []).find((a) => a.id === t.asset_id)?.credit ?? ""))].filter(Boolean);

/** What slice5's music and cut reviews present for the soundtrack, and a key that changes with it. */
export function soundtrackOf(path: string): { mix: unknown; music_tracks: unknown[] } {
  const m = mixOf(path);
  if (!m.tracks.length) return { mix: "narration_only", music_tracks: [] };
  return { mix: m, music_tracks: m.tracks.map((t) => {
    const a = (assets[path] ?? []).find((x) => x.id === t.asset_id);
    return { id: t.asset_id, sha256: a?.sha256 ?? "", credit: a?.credit ?? "" };
  }) };
}
export const soundKey = (path: string) => {
  const m = mixOf(path);
  return m.tracks.length ? JSON.stringify(m) : "";
};

const time = (n: unknown) => typeof n === "number" && n >= 0 && n <= 86400;
const gain = (n: unknown) => typeof n === "number" && n >= 0 && n <= 4;
const pan = (n: unknown) => n === undefined || (typeof n === "number" && n >= -1 && n <= 1);
const flag = (b: unknown) => b === undefined || typeof b === "boolean";
const KINDS = ["music", "effects", "ambience", "recording"];
function checkMix(path: string, s: MixSettings) {
  if (!["auto", "manual"].includes(s.mode)) refuse("That mix can't be used", "invalid mix settings", "Choose Auto or Manual.");
  if (s.tracks.length > 16) refuse("That mix can't be used", "at most 16 music tracks can be mixed", "Take a track out first.");
  const n = s.narration;
  if (n && !(gain(n.gain ?? 1) && pan(n.pan) && flag(n.mute) && flag(n.solo) && (n.keyframes ?? []).every((k) => time(k.seconds) && gain(k.gain))))
    refuse("That mix can't be used", "invalid narration bus gain, pan or keyframes", "Check the narration's level and pan, then try again.");
  for (const t of s.tracks) {
    if (t.kind !== undefined && !KINDS.includes(t.kind)) refuse("That mix can't be used", "unknown track kind", "Choose music, effects, ambience or recording.");
    if (!pan(t.pan) || !flag(t.mute) || !flag(t.solo)) refuse("That mix can't be used", "invalid track pan, mute or solo", "Check the pan, then try again.");
    if (!(assets[path] ?? []).some((a) => a.id === t.asset_id)) refuse("That track is not in this film", "The mix names a track the film does not have.", "Add the track again, then set the mix.");
    const ok = time(t.start_seconds) && time(t.trim_seconds) && gain(t.gain) && (t.duration_seconds == null || (t.duration_seconds > 0 && time(t.duration_seconds)));
    let prev = -1;
    const frames = t.keyframes.every((k) => {
      const good = time(k.seconds) && gain(k.gain) && k.seconds > prev;
      prev = k.seconds;
      return good;
    });
    if (!ok || !frames) refuse("That mix can't be used", "invalid track timing or gain, or unordered music keyframes", "Check the start, trim, length and levels, then try again.");
  }
}

const pixabayPage = /^https:\/\/(www\.)?pixabay\.com\/(.*\/)?music\/[^/?#]*-\d+\/?(\?.*)?$/;
const clipId = /^\d{1,20}-(audio|pronunciation|note|sound)-[0-9a-f]{32}$/;

/** The preview's answers (a Promise for the Pixabay session, which waits); undefined for any other command. */
export function answer(cmd: string, args: Record<string, unknown>, presentMusic: (path: string) => string): unknown {
  if (!["music_search", "music_get", "music_import", "music_list", "film_mix", "film_mix_preview", "music_remove", "music_pixabay", "music_import_clip"].includes(cmd)) return undefined;
  calls.push({ cmd, args: structuredClone(args) });
  const path = String(args.path ?? "");
  if (path) sample(path);
  switch (cmd) {
    case "music_search": {
      const q = String(args.query ?? "").toLowerCase().trim();
      const words = q.split(/\s+/).filter(Boolean);
      const results = CATALOG.filter((c) => q === "music" || words.some((w) => `${c.title} ${c.artist}`.toLowerCase().includes(w)));
      return { ok: true, provider: "openverse", provider_notice: NOTICE, results: results.length ? results : CATALOG.slice(0, 2) };
    }
    case "music_get": {
      const c = CATALOG.find((x) => x.id === args.id);
      if (!c) refuse("That is not a track from the music search", "", "Search again.");
      const a = store(path, { provider: "openverse", title: c!.title, artist: c!.artist, source_url: c!.source_url, license: c!.license, license_url: c!.license_url, content_id_note: null }, c!.preview_url.split(".").pop() ?? "ogg");
      return { ok: true, asset: a, provider_notice: NOTICE };
    }
    case "music_import": {
      const r = args.rights as MusicRights;
      if (!r.title?.trim() || !r.artist?.trim()) refuse("Fill in the title and artist", "Each track needs a title and an artist on one line.", "Fill them in and try again.");
      if (r.provider === "licensed" && !r.license) refuse("Say what license it has", "Licensed music needs the name of its license.", "Fill in the license and try again.");
      if (r.provider === "pixabay" && !/^https?:\/\/(www\.)?pixabay\.com\/(.*\/)?music\/[^/]*-\d+\/?/.test(r.source_url ?? "")) refuse("That is not a Pixabay music page", "A Pixabay import needs the link to the track's own page.", "Copy the link from the track's page on Pixabay and try again.");
      const license = r.provider === "pixabay" ? "Pixabay Content License" : r.provider === "own" ? (r.license ?? "Original work") : r.license!;
      const license_url = r.provider === "pixabay" ? "https://pixabay.com/service/terms/" : r.license_url;
      const note = r.content_id_note ?? (r.provider === "pixabay" ? "Content ID status unknown" : null);
      // The Windows picker is the app's; the preview picks this file.
      return { ok: true, asset: store(path, { provider: r.provider, title: r.title.trim(), artist: r.artist.trim(), source_url: r.source_url?.split(/[?#]/)[0] ?? null, license, license_url, content_id_note: note }, "mp3") };
    }
    case "music_list":
      return { ok: true, assets: structuredClone(assets[path] ?? []) };
    case "film_mix": {
      if (args.settings) {
        const s = args.settings as MixSettings;
        checkMix(path, s);
        mixes[path] = structuredClone(s);
      }
      return { ok: true, settings: mixOf(path), credits: creditsOf(path) };
    }
    case "music_remove": {
      // rw music remove: the asset's mix rows and catalog entry go; removed:false when it was already gone.
      const id = String(args.assetId ?? "");
      if (!/^[0-9a-f]{16,64}$/.test(id)) refuse("That is not a track in this film", "", "Pick a track from the film's list.");
      const had = (assets[path] ?? []).some((a) => a.id === id);
      assets[path] = (assets[path] ?? []).filter((a) => a.id !== id);
      if (mixes[path]) mixes[path] = { ...mixes[path], tracks: (mixes[path].tracks ?? []).filter((t) => t.asset_id !== id) };
      return had ? { ok: true, asset_id: id, removed: true, shared_file: new URLSearchParams(location.search).get("shared") === "1" } : { ok: true, asset_id: id, removed: false };
    }
    case "music_pixabay":
      return pixabay(path, args.ask as PixabayAsk);
    case "music_import_clip": {
      const id = String(args.clipId ?? "");
      const r = args.rights as MusicRights;
      if (!clipId.test(id)) refuse("That is not a clip from the Recorder", "", "Choose a clip from the list.");
      if (r.provider !== "own") refuse("That is not in the Library", "A Recorder clip is your own recording.", "Pick a film from the Library and try again.");
      if (!r.title?.trim() || !r.artist?.trim()) refuse("Fill in the title and artist", "Each track needs a title and an artist on one line.", "Fill them in and try again.");
      return { ok: true, asset: store(path, { provider: "own", title: r.title.trim(), artist: r.artist.trim(), source_url: null, license: "Original work", license_url: null, content_id_note: null }, "wav") };
    }
    case "film_mix_preview": {
      // 0.2.1: the preview's revision is recorded as the presented music, so Approve takes it.
      const revision = presentMusic(path);
      const sha = hex64(`${path}|preview|${soundKey(path)}`);
      return { ok: true, path: `out/music-preview-${sha}.m4a`, sha256: sha, duration: 82.25, revision, credits: creditsOf(path), media: { path: `${path}\\out\\music-preview-${sha}.m4a`, bytes: 1, modified_ms: 1 } };
    }
  }
  return undefined;
}

/** rw music pixabay: the visible session takes its time, then one final reply. */
async function pixabay(path: string, ask: PixabayAsk): Promise<unknown> {
  if (!ask || !["claude", "codex"].includes(ask.session)) refuse("That is not in the Library", "Choose Claude or Codex for the Pixabay session.", "Pick a film from the Library and try again.");
  const page = ask.track_url?.trim() ?? "";
  const words = ask.query?.trim() ?? "";
  if (!!page === !!words) refuse("That is not in the Library", "Give the session a few words to search for, or one track page on Pixabay.", "Pick a film from the Library and try again.");
  if (page && !pixabayPage.test(page)) refuse("That is not a Pixabay music page", "The session needs the link to the track's own page.", "Copy the link from the track's page on Pixabay and try again.");
  await new Promise((r) => setTimeout(r, 700));
  if (new URLSearchParams(location.search).get("pixabay") === "cancel") return { ok: true, cancelled: true };
  const url = page ? page.split(/[?#]/)[0] : "https://pixabay.com/music/beats-calm-horizons-169621/";
  const a = store(path, { provider: "pixabay", title: "Calm Horizons", artist: "A. Composer", source_url: url, license: "Pixabay Content License", license_url: "https://pixabay.com/service/terms/", content_id_note: "Registered with Content ID" }, "mp3");
  return { ok: true, asset: a };
}

export const previewSoundCalls = () => structuredClone(calls);
/** The film's chat changes the mix in its settings (`rw film mix` or state.json), without the mixer knowing: `edit` on a copy. */
export function chatChangesMix(path: string, edit: (m: MixSettings) => void) {
  const m = structuredClone(mixOf(path)) as MixSettings;
  edit(m);
  mixes[path] = m;
  return structuredClone(m);
}
/** The mix as the film keeps it. */
export const mixNow = (path: string) => structuredClone(mixOf(path));
