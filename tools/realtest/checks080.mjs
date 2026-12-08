// The media realtest080.mjs gives the installed app, and the checks it runs on the files the app
// saves with 0.8.0's Look, Fix and Mixer tools. Kept here so checks080.test.mjs can try each check
// on files made with ffmpeg the right way and the wrong way, so a pass on the app means something.
// Every check reads the files with ffmpeg (passed in, never looked up here).
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";

function assert(cond, msg) {
  if (!cond) throw new Error(msg);
}
/** Windows' \\?\ prefix, which the app's film paths carry; ffmpeg is given plain paths. */
export const plain = (p) => p.replace(/^\\\\\?\\/, "");
const ff = (ffmpeg, args, maxBuffer = 1 << 28) => execFileSync(ffmpeg, ["-hide_banner", "-v", "error", ...args], { maxBuffer, stdio: ["ignore", "pipe", "pipe"] });
const make = (ffmpeg, file, args) => ff(ffmpeg, ["-y", ...args, plain(file)]);

/* ------------------------------------------------------------ the test media */

/** A moving test picture (testsrc2, 1280x720, 30 fps) with a steady tone: the grade, LUT and speed clip. */
export function makeLookClip(ffmpeg, file, seconds = 4, hz = 440) {
  make(ffmpeg, file, ["-f", "lavfi", "-i", `testsrc2=size=1280x720:rate=30:duration=${seconds}`, "-f", "lavfi", "-i", `sine=frequency=${hz}:sample_rate=48000:duration=${seconds}`,
    "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-shortest", "-movflags", "+faststart"]);
}

/** The crop offsets of the shaky clip: a still scene seen by a camera that jumps every frame. */
export const SHAKE = { w: 1216, h: 684, x: "32+12*sin(n*2.1)+5*sin(n*5.3)", y: "18+9*sin(n*1.7)+4*sin(n*4.1)" };
/** testsrc2's first frame held still and cut out at a position that moves every frame (`steady`: never moves). */
export function makeShakyClip(ffmpeg, file, seconds = 4, steady = false) {
  const crop = steady ? `crop=w=${SHAKE.w}:h=${SHAKE.h}:x=32:y=18` : `crop=w=${SHAKE.w}:h=${SHAKE.h}:x='${SHAKE.x}':y='${SHAKE.y}'`;
  make(ffmpeg, file, ["-f", "lavfi", "-i", `testsrc2=size=1280x720:rate=30,trim=end_frame=1,loop=loop=${seconds * 30 - 1}:size=1,setpts=N/30/TB`, "-f", "lavfi", "-i", `sine=frequency=330:sample_rate=48000:duration=${seconds}`,
    "-vf", crop, "-map", "0:v", "-map", "1:a", "-t", String(seconds), "-c:v", "libx264", "-preset", "veryfast", "-crf", "16", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart"]);
}

/** Speech-like sound: a 300 Hz tone for 0.6 s of every second, quiet (about -25 LUFS), under a test picture. */
export function makeTalkClip(ffmpeg, file, seconds = 6) {
  make(ffmpeg, file, ["-f", "lavfi", "-i", `testsrc2=size=1280x720:rate=30:duration=${seconds}`, "-f", "lavfi", "-i", `aevalsrc=exprs=0.1*sin(2*PI*300*t)*lt(mod(t\\,1)\\,0.6):s=48000:d=${seconds}`,
    "-c:v", "libx264", "-preset", "veryfast", "-crf", "22", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-shortest", "-movflags", "+faststart"]);
}

/** Music: a steady 523 Hz tone, as a WAV. */
export function makeMusicWav(ffmpeg, file, seconds = 6, hz = 523) {
  make(ffmpeg, file, ["-f", "lavfi", "-i", `sine=frequency=${hz}:sample_rate=48000:duration=${seconds}`, "-c:a", "pcm_s16le"]);
}

/** A 3D .cube LUT that swaps red and blue (exact at any size: the map is linear). */
export function writeSwapCube(file) {
  const rows = [];
  for (let b = 0; b < 2; b++) for (let g = 0; g < 2; g++) for (let r = 0; r < 2; r++) rows.push(`${b}.000000 ${g}.000000 ${r}.000000`);
  fs.writeFileSync(file, `TITLE "swap red and blue"\nLUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 1 1 1\n${rows.join("\n")}\n`);
}

/* ------------------------------------------------------------ reading files */

/** A file's length in seconds, from ffmpeg's Duration line. */
export function seconds(ffmpeg, file) {
  const info = spawnSync(ffmpeg, ["-hide_banner", "-i", plain(file)], { encoding: "utf8" }).stderr ?? "";
  const m = info.match(/Duration: (\d+):(\d+):(\d+(?:\.\d+)?)/);
  assert(m, `ffmpeg reads no duration from ${file}`);
  return Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3]);
}
/** The first audio stream's codec, sample rate and channel layout, as ffmpeg describes them. */
export function audioInfo(ffmpeg, file) {
  const info = spawnSync(ffmpeg, ["-hide_banner", "-i", plain(file)], { encoding: "utf8" }).stderr ?? "";
  const m = info.match(/Audio: (\w+)[^,]*, (\d+) Hz, ([\w.()]+)/);
  assert(m, `${file} has no audio stream`);
  return { codec: m[1], rate: Number(m[2]), layout: m[3] };
}
/** Frame `n` (from 0) as small RGB pixels. */
export function rgbFrame(ffmpeg, file, n, w = 64, h = 36) {
  const buf = ff(ffmpeg, ["-i", plain(file), "-vf", `select=eq(n\\,${n}),scale=${w}:${h}`, "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"]);
  assert(buf.length === w * h * 3, `ffmpeg gave no frame ${n} from ${file}`);
  return buf;
}
/** Every frame, small and grey. */
export function greyFrames(ffmpeg, file, w = 280, h = 150) {
  const buf = ff(ffmpeg, ["-i", plain(file), "-vf", `scale=${w}:${h},format=gray`, "-f", "rawvideo", "-"]);
  const size = w * h;
  return Array.from({ length: Math.floor(buf.length / size) }, (_, i) => buf.subarray(i * size, (i + 1) * size));
}
/** The sound, mixed to mono, as samples. */
export function samples(ffmpeg, file, rate = 48000) {
  const buf = ff(ffmpeg, ["-i", plain(file), "-vn", "-ac", "1", "-ar", String(rate), "-f", "f32le", "-"]);
  return new Float32Array(buf.buffer, buf.byteOffset, Math.floor(buf.length / 4));
}
/** Integrated loudness in LUFS (EBU R128, ffmpeg's ebur128). */
export function loudness(ffmpeg, file) {
  const out = spawnSync(ffmpeg, ["-hide_banner", "-nostats", "-i", plain(file), "-vn", "-af", "ebur128=framelog=quiet", "-f", "null", "-"], { encoding: "utf8" }).stderr ?? "";
  const all = [...out.matchAll(/I:\s+(-?\d+(?:\.\d+)?) LUFS/g)];
  assert(all.length, `ffmpeg's ebur128 measured nothing in ${file}`);
  return Number(all[all.length - 1][1]);
}

/* ------------------------------------------------------------ measures */

export const meanAbsDiff = (a, b) => {
  let d = 0;
  for (let i = 0; i < a.length; i++) d += Math.abs(a[i] - b[i]);
  return d / a.length;
};
export function swapRB(rgb) {
  const out = Buffer.from(rgb);
  for (let i = 0; i < out.length; i += 3) [out[i], out[i + 2]] = [rgb[i + 2], rgb[i]];
  return out;
}
export function channelMeans(rgb) {
  const m = [0, 0, 0];
  for (let i = 0; i < rgb.length; i++) m[i % 3] += rgb[i];
  const n = rgb.length / 3;
  return { r: m[0] / n, g: m[1] / n, b: m[2] / n };
}
/** Mean absolute difference between neighbouring frames inside a margin of an eighth (the edges a stabilizer fills are left out). */
export function motion(frames, w = 280, h = 150) {
  const [mx, my] = [Math.floor(w / 8), Math.floor(h / 8)];
  const use = frames.slice(5, frames.length - 5);
  assert(use.length >= 2, `only ${frames.length} frames`);
  let total = 0;
  for (let k = 1; k < use.length; k++) {
    let d = 0;
    for (let y = my; y < h - my; y++) for (let x = mx; x < w - mx; x++) d += Math.abs(use[k][y * w + x] - use[k - 1][y * w + x]);
    total += d / ((w - 2 * mx) * (h - 2 * my));
  }
  return total / (use.length - 1);
}
/** The amplitude of one frequency in the samples (Goertzel). */
export function toneLevel(s, rate, hz) {
  const k = (2 * Math.PI * hz) / rate;
  const c = 2 * Math.cos(k);
  let [p1, p2] = [0, 0];
  for (let i = 0; i < s.length; i++) [p1, p2] = [s[i] + c * p1 - p2, p1];
  const re = p1 - p2 * Math.cos(k);
  const im = p2 * Math.sin(k);
  return (2 * Math.hypot(re, im)) / s.length;
}
/** The strongest frequency between lo and hi (10 Hz steps, then 1 Hz round the best). */
export function dominantHz(s, rate, lo = 80, hi = 2000) {
  const best = (from, to, step) => {
    let [f, top] = [from, -1];
    for (let x = from; x <= to; x += step) {
      const v = toneLevel(s, rate, x);
      if (v > top) [f, top] = [x, v];
    }
    return f;
  };
  const coarse = best(lo, hi, 10);
  return best(Math.max(lo, coarse - 10), coarse + 10, 1);
}
/** Up to two seconds from the middle of the sound, so the measures stay quick and away from fades. */
function middle(s, rate) {
  const n = Math.min(s.length - rate / 5, 2 * rate);
  const at = Math.max(0, Math.floor((s.length - n) / 2));
  return s.subarray(at, at + n);
}

/* ------------------------------------------------------------ checks */

/**
 * The saved file's picture differs from the original's on frame `n`, and is bluer in the bright
 * parts (the Highlights wheel pushed towards blue).
 */
export function checkGraded(ffmpeg, before, after, n = 60) {
  const [a, b] = [rgbFrame(ffmpeg, before, n), rgbFrame(ffmpeg, after, n)];
  const diff = meanAbsDiff(a, b);
  const [ma, mb] = [channelMeans(a), channelMeans(b)];
  const blue = mb.b - mb.r - (ma.b - ma.r);
  assert(diff >= 3, `frame ${n} of the saved file differs from the original by only ${diff.toFixed(2)} of 255 on average: the grade did not reach the file`);
  assert(blue >= 2, `the saved file is not bluer (blue minus red moved by ${blue.toFixed(2)}), though the wheel was pushed towards blue`);
  return { diff, blue };
}

/** The saved file looks like the original with red and blue swapped (the swap LUT), and not like the original. */
export function checkSwapped(ffmpeg, before, after, n = 60) {
  const [a, b] = [rgbFrame(ffmpeg, before, n), rgbFrame(ffmpeg, after, n)];
  const swapped = meanAbsDiff(b, swapRB(a));
  const same = meanAbsDiff(b, a);
  assert(swapped <= 8, `frame ${n} of the saved file is ${swapped.toFixed(2)} away from the original with red and blue swapped: the LUT was not applied as it says`);
  assert(same >= swapped + 10, `frame ${n} of the saved file is as close to the original (${same.toFixed(2)}) as to the swapped original (${swapped.toFixed(2)}): the LUT changed nothing`);
  return { swapped, same };
}

/** The saved file moves less from frame to frame than the original: at most `most` of it. */
export function checkSteadier(ffmpeg, before, after, most = 0.75) {
  const shaky = motion(greyFrames(ffmpeg, before));
  const steady = motion(greyFrames(ffmpeg, after));
  assert(shaky >= 4, `the original hardly moves (${shaky.toFixed(2)}), so it can't show stabilizing`);
  assert(steady <= shaky * most, `frame-to-frame motion went from ${shaky.toFixed(2)} to ${steady.toFixed(2)} (${Math.round((100 * steady) / shaky)}%), not under ${Math.round(most * 100)}%`);
  return { shaky, steady };
}

/** At `speed`, the saved file is 1/speed as long, and its tone is still at `hz` (the pitch kept). */
export function checkSpeed(ffmpeg, before, after, speed, hz) {
  const [d0, d1] = [seconds(ffmpeg, before), seconds(ffmpeg, after)];
  assert(Math.abs(d1 - d0 / speed) <= 0.12, `${d0.toFixed(2)} s became ${d1.toFixed(2)} s, not ${(d0 / speed).toFixed(2)} s at ${speed}x`);
  const f = dominantHz(middle(samples(ffmpeg, after), 48000), 48000);
  assert(Math.abs(f - hz * speed) > hz * 0.03 || speed === 1, `the tone went from ${hz} Hz to ${f} Hz: the pitch rose with the speed`);
  assert(Math.abs(f - hz) <= hz * 0.03, `the tone is at ${f} Hz, not ${hz} Hz`);
  return { d0, d1, hz: f };
}

/** The saved file's integrated loudness is `target` LUFS, within `tol`. */
export function checkLevelled(ffmpeg, before, after, target, tol = 2) {
  const [l0, l1] = [loudness(ffmpeg, before), loudness(ffmpeg, after)];
  assert(Math.abs(l1 - target) <= tol, `the saved sound is at ${l1.toFixed(1)} LUFS (the original ${l0.toFixed(1)}), not ${target} LUFS`);
  return { before: l0, after: l1 };
}

/** A stem: a 48 kHz WAV the edit's length, whose tone is `hz` and not the other stem's `other`. */
export function checkStem(ffmpeg, file, { hz, other, length }) {
  assert(fs.existsSync(file), `${file} does not exist`);
  const info = audioInfo(ffmpeg, file);
  assert(info.rate === 48000, `${file} is ${info.rate} Hz, not 48000`);
  const d = seconds(ffmpeg, file);
  assert(Math.abs(d - length) <= 0.15, `${file} is ${d.toFixed(2)} s, not the edit's ${length.toFixed(2)} s`);
  const s = samples(ffmpeg, file);
  const [mine, theirs] = [toneLevel(s, 48000, hz), toneLevel(s, 48000, other)];
  assert(mine >= 0.005, `${file} has almost none of its ${hz} Hz tone (${mine.toFixed(4)})`);
  assert(mine >= theirs * 10, `${file} carries the other stem's ${other} Hz (${theirs.toFixed(4)}) nearly as much as its own ${hz} Hz (${mine.toFixed(4)})`);
  return { ...info, seconds: d, mine, theirs };
}
