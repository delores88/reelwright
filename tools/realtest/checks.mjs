// The checks realtest070.mjs runs on files the installed app writes: the edit's exports and its
// preview render. Kept here so checks.test.mjs can try them on known good and known broken files.
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}
/** Windows' \\?\ path prefix, which the app's own film paths carry. */
const VERBATIM = "\\\\?\\";
const unescapeXml = (s) =>
  s
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&#(\d+);/g, (_, d) => String.fromCharCode(Number(d)))
    .replace(/&amp;/g, "&");

/**
 * A file URL (file:///C:/..., or Premiere's file://localhost/C%3a/...) as a Windows path. Throws if
 * it carries the \\?\ prefix (%3F, ?, //?/) or names a file that isn't there.
 */
export function fileUrlToPath(url, where) {
  assert(/^file:\/\//i.test(url), `${where}: "${url}" is not a file URL`);
  assert(!/%3F/i.test(url) && !url.includes("?"), `${where}: "${url}" carries the \\\\?\\ prefix`);
  let p = decodeURIComponent(url.replace(/^file:\/\/(localhost)?/i, ""));
  if (/^\/[A-Za-z]:/.test(p)) p = p.slice(1);
  p = p.split("/").join(path.sep);
  assert(!p.startsWith(VERBATIM), `${where}: "${url}" carries the \\\\?\\ prefix`);
  assert(fs.existsSync(p), `${where}: ${url} points at ${p}, which does not exist`);
  return p;
}

/**
 * The four exports of one edit ({ otio, fcpxml, xml, edl }: file paths) link to media that exists,
 * without the \\?\ prefix: Premiere's pathurl values start with file://localhost/ and hold no %3F,
 * the EDL has no //?/, and the OTIO links every clip named in `clipNames`.
 */
export function checkExportLinks(files, clipNames = []) {
  const xml = fs.readFileSync(files.xml, "utf8");
  const pathurls = [...xml.matchAll(/<pathurl>([^<]*)<\/pathurl>/g)].map((m) => unescapeXml(m[1]).trim());
  assert(pathurls.length, `${files.xml} has no <pathurl>`);
  for (const u of pathurls) {
    assert(u.startsWith("file://localhost/"), `Premiere XML: pathurl "${u}" does not start with file://localhost/`);
    assert(!/%3F/i.test(u), `Premiere XML: pathurl "${u}" contains %3F`);
    fileUrlToPath(u, "Premiere XML");
  }

  const edl = fs.readFileSync(files.edl, "utf8");
  assert(!edl.includes("//?/"), `${files.edl} contains "//?/"`);
  assert(!edl.includes(VERBATIM), `${files.edl} contains the \\\\?\\ prefix`);

  const targets = [];
  (function walk(o) {
    if (Array.isArray(o)) o.forEach(walk);
    else if (o && typeof o === "object") {
      if (typeof o.target_url === "string") targets.push(o.target_url);
      Object.values(o).forEach(walk);
    }
  })(JSON.parse(fs.readFileSync(files.otio, "utf8")));
  assert(targets.length, `${files.otio} has no media references (target_url)`);
  const linked = targets.map((u) => fileUrlToPath(u, "OTIO"));
  for (const name of clipNames) assert(linked.some((p) => p.toLowerCase().endsWith(name.toLowerCase())), `the OTIO does not link ${name}`);

  const srcs = [...fs.readFileSync(files.fcpxml, "utf8").matchAll(/\bsrc="([^"]*)"/g)].map((m) => unescapeXml(m[1])).filter((u) => /^file:/i.test(u));
  assert(srcs.length, `${files.fcpxml} has no media src`);
  for (const u of srcs) fileUrlToPath(u, "FCPXML");

  return `Premiere XML ${pathurls.length} pathurl (file://localhost/, no %3F), OTIO ${targets.length} and FCPXML ${srcs.length} media links, all to files that exist; the EDL has no //?/`;
}

/** A video's frame rate, from ffmpeg's description of the file; null if it doesn't say. */
export function videoFps(ffmpeg, file) {
  const info = spawnSync(ffmpeg, ["-hide_banner", "-i", file], { encoding: "utf8" }).stderr ?? "";
  const m = info.match(/, (\d+(?:\.\d+)?) fps,/);
  return m ? Number(m[1]) : null;
}

/** The mean level (0-255) of frame `n` (counted from 0), scaled down and in gray. */
export function frameLevel(ffmpeg, file, n) {
  const buf = execFileSync(ffmpeg, ["-v", "error", "-i", file, "-vf", `select=eq(n\\,${n}),scale=64:36,format=gray`, "-frames:v", "1", "-f", "rawvideo", "-"], { maxBuffer: 1 << 20 });
  assert(buf.length === 64 * 36, `ffmpeg gave no frame ${n} from ${file}`);
  return buf.reduce((s, v) => s + v, 0) / buf.length;
}

/**
 * A clip that starts at frame `k` of a render over black shows its picture on frame k (not black:
 * the first-frame bug), and frame k-1 is still black (it doesn't start early).
 */
export function checkClipStartsAt(ffmpeg, file, k) {
  const lit = frameLevel(ffmpeg, file, k);
  const before = frameLevel(ffmpeg, file, k - 1);
  assert(lit > 40, `frame ${k} is black (mean level ${lit.toFixed(1)} of 255): the clip that starts there shows nothing on its first frame`);
  assert(before < 24, `frame ${k - 1}, before the clip starts, is not black (mean level ${before.toFixed(1)}): the clip starts early`);
  return { lit, before };
}
