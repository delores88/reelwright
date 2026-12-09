// The checks realtest070.mjs runs on files the installed app writes: the edit's exports and its
// preview render. Kept here so checks.test.mjs can try them on known good and known broken files.
import { execFileSync, spawn, spawnSync } from "node:child_process";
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

/* ------------------------------------------------------------ a portrait phone clip */

/**
 * A phone clip stored the way a phone stores portrait video: landscape frames (blue on the left, red
 * on the right) with a 90-degree display rotation, so a player that follows the rotation shows it
 * upright, red above blue. Made like te-review-render's test: the frames first, then the rotation set
 * with -display_rotation and -c copy. Returns what ffmpeg says about the rotated file.
 */
export function makePhoneClip(ffmpeg, file, { seconds = 3, width = 1280, height = 720 } = {}) {
  const stored = file.replace(/\.mp4$/i, "") + "-stored.mp4";
  const half = `${width / 2}x${height}`;
  execFileSync(ffmpeg, [
    "-y", "-v", "error",
    "-f", "lavfi", "-i", `color=c=blue:s=${half}:r=30:d=${seconds}[l];color=c=red:s=${half}:r=30:d=${seconds}[r];[l][r]hstack`,
    "-f", "lavfi", "-i", `sine=frequency=523:sample_rate=48000:duration=${seconds}`,
    "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", stored,
  ]);
  execFileSync(ffmpeg, ["-y", "-v", "error", "-display_rotation:v:0", "90", "-i", stored, "-c", "copy", file]);
  fs.rmSync(stored, { force: true });
  const info = spawnSync(ffmpeg, ["-hide_banner", "-i", file], { encoding: "utf8" }).stderr ?? "";
  const rotation = info.match(/rotation of (-?\d+(?:\.\d+)?) degrees/)?.[1];
  assert(rotation, `${file} has no display rotation (ffmpeg says: ${info.split("\n").filter((l) => /Video:|rotation/.test(l)).join(" | ").trim()})`);
  return { file, rotation: Number(rotation), stored: `${width}x${height}` };
}

const W = 64;
const H = 36;
/** Frame `n` (counted from 0) scaled to 64x36, as RGB bytes. */
export function frameRgb(ffmpeg, file, n) {
  const buf = execFileSync(ffmpeg, ["-v", "error", "-i", file, "-vf", `select=eq(n\\,${n}),scale=${W}:${H},format=rgb24`, "-frames:v", "1", "-f", "rawvideo", "-"], { maxBuffer: 1 << 20 });
  assert(buf.length === W * H * 3, `ffmpeg gave no frame ${n} from ${file}`);
  return buf;
}
/** The mean [r, g, b] of a box of a 64x36 frame, x0..x1 and y0..y1 (ends excluded). */
function mean(buf, x0, y0, x1, y1) {
  const s = [0, 0, 0];
  for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) for (let c = 0; c < 3; c++) s[c] += buf[(y * W + x) * 3 + c];
  const k = (x1 - x0) * (y1 - y0);
  return s.map((v) => Math.round(v / k));
}
const rgb = (c) => `[${c.join(",")}]`;

/**
 * Frame `n` of a landscape render shows makePhoneClip's clip upright: pillarboxed (black down the
 * left and right edges) with red above blue in the middle. A clip rendered sideways fills the frame
 * (blue left edge, red right edge); one upside down has blue on top.
 */
export function checkUprightPortrait(ffmpeg, file, n) {
  const f = frameRgb(ffmpeg, file, n);
  const left = mean(f, 0, 0, 6, H);
  const right = mean(f, W - 6, 0, W, H);
  const top = mean(f, 28, 4, 36, 12);
  const bottom = mean(f, 28, 24, 36, 32);
  const black = (c) => Math.max(...c) < 40;
  const red = (c) => c[0] > 150 && c[2] < 90;
  const blue = (c) => c[2] > 150 && c[0] < 90;
  assert(
    black(left) && black(right),
    `frame ${n} has no black bars: left edge ${rgb(left)}, right edge ${rgb(right)}. An upright portrait clip in a landscape edit is pillarboxed; this one fills the frame, so it is sideways`,
  );
  assert(red(top) && blue(bottom), `frame ${n} has ${rgb(top)} above ${rgb(bottom)} in the middle, not red above blue: the clip is not upright`);
  return { left, right, top, bottom };
}

/* ------------------------------------------------------------ a long edit's render */

/** The number of video frames in a file, by decoding every one (framemd5). */
export function frameCount(ffmpeg, file) {
  const out = execFileSync(ffmpeg, ["-v", "error", "-i", file, "-map", "0:v:0", "-f", "framemd5", "-"], { encoding: "utf8", maxBuffer: 1 << 26 });
  return out.split("\n").filter((l) => l.trim() && !l.startsWith("#")).length;
}
/** The render has exactly the edit's frames. */
export function checkFrameCount(ffmpeg, file, frames) {
  const got = frameCount(ffmpeg, file);
  assert(got === frames, `${path.basename(file)} has ${got} frames; the edit is ${frames} frames long`);
  return got;
}

const GB = 2 ** 30;
export const gb = (bytes) => `${(bytes / GB).toFixed(2)} GB`;

/**
 * Watches the memory of every process named `name` that runs under process `root` (its children,
 * theirs, and so on): a PowerShell loop reads each one's peak working set every `everyMs` (Windows
 * only). `ready` resolves with the first reading; `stop()` ends the watch and resolves with
 * { peak, by: { pid: peak bytes }, samples, everyMs }.
 */
export function watchMemory({ root, name = "ffmpeg", everyMs = 250 }) {
  assert(Number.isInteger(root) && root > 0, `watchMemory: no root process id (${root})`);
  assert(/^[\w.-]+$/.test(name), `watchMemory: "${name}" is not a process name`);
  const script = `
$root = ${root}; $known = @{}
function Under([int]$id) {
  for ($hops = 0; $id -gt 0 -and $hops -lt 32; $hops++) {
    if ($id -eq $root) { return $true }
    $p = Get-CimInstance Win32_Process -Filter "ProcessId=$id" -Property ParentProcessId -ErrorAction SilentlyContinue
    if (-not $p -or [int]$p.ParentProcessId -eq $id) { return $false }
    $id = [int]$p.ParentProcessId
  }
  return $false
}
while ($true) {
  $seen = foreach ($p in @(Get-Process -Name '${name}' -ErrorAction SilentlyContinue)) {
    if (-not $known.ContainsKey($p.Id)) { $known[$p.Id] = Under $p.Id }
    if ($known[$p.Id]) { "$($p.Id):$($p.PeakWorkingSet64)" }
  }
  [Console]::Out.WriteLine('m ' + (@($seen) -join ' '))
  [Console]::Out.Flush()
  Start-Sleep -Milliseconds ${everyMs}
}`;
  const child = spawn("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { stdio: ["ignore", "pipe", "pipe"] });
  const by = {};
  let samples = 0;
  let buffered = "";
  let firstLine;
  const ready = new Promise((resolve, reject) => {
    firstLine = resolve;
    child.on("error", reject);
  });
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (d) => {
    buffered += d;
    const lines = buffered.split(/\r?\n/);
    buffered = lines.pop();
    for (const line of lines) {
      if (!line.startsWith("m")) continue;
      samples++;
      for (const tok of line.slice(1).trim().split(/\s+/).filter(Boolean)) {
        const [pid, bytes] = tok.split(":").map(Number);
        if (bytes > (by[pid] ?? 0)) by[pid] = bytes;
      }
      firstLine(samples);
    }
  });
  const result = () => ({ peak: Math.max(0, ...Object.values(by)), by: { ...by }, samples, everyMs });
  return {
    ready,
    stop: () =>
      new Promise((resolve) => {
        if (child.exitCode !== null) return resolve(result());
        child.once("exit", () => resolve(result()));
        child.kill();
      }),
  };
}

/** A watch saw at least one such process, and none went over `ceiling` bytes. */
export function checkPeakMemory(watched, ceiling, what = "ffmpeg") {
  const pids = Object.keys(watched.by);
  assert(watched.samples > 0, `the memory watch took no readings`);
  assert(pids.length, `no ${what} process ran while the memory was watched (${watched.samples} readings)`);
  assert(watched.peak <= ceiling, `${what} peaked at ${gb(watched.peak)} of memory, over the ${gb(ceiling)} ceiling (${pids.length} process${pids.length === 1 ? "" : "es"}, ${watched.samples} readings)`);
  return `${what} peaked at ${gb(watched.peak)} (ceiling ${gb(ceiling)}; ${pids.length} process${pids.length === 1 ? "" : "es"}, ${watched.samples} readings every ${watched.everyMs} ms)`;
}
