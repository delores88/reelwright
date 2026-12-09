// The media realtest080.mjs gives the installed app, and the checks it runs on the files the app
// saves with 0.8.0's Look, Fix and Mixer tools. Kept here so checks080.test.mjs can try each check
// on files made with ffmpeg the right way and the wrong way, so a pass on the app means something.
// Every check reads the files with ffmpeg (passed in, never looked up here).
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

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

/**
 * One clip for a timeline clip's three prepared effects at once. The picture is testsrc2's first
 * frame, held still with its blue turned down (so red and blue are far apart: a swap LUT shows in
 * the averages) and seen by a camera that jumps every frame (SHAKE): something to stabilize. The
 * sound is a 440 Hz tone for 0.6 s of every second over steady white noise about 24 dB under it:
 * a noise floor for Clean up to take down.
 */
export function makeFxClip(ffmpeg, file, seconds = 4) {
  make(ffmpeg, file, ["-f", "lavfi", "-i", `testsrc2=size=1280x720:rate=30,trim=end_frame=1,loop=loop=${seconds * 30 - 1}:size=1,setpts=N/30/TB,colorchannelmixer=bb=0.35`,
    "-f", "lavfi", "-i", `aevalsrc=exprs=0.25*sin(2*PI*440*t)*lt(mod(t\\,1)\\,0.6)+0.02*(2*random(0)-1):s=48000:d=${seconds}`,
    "-vf", `crop=w=${SHAKE.w}:h=${SHAKE.h}:x='${SHAKE.x}':y='${SHAKE.y}',scale=1280:720`, "-map", "0:v", "-map", "1:a", "-t", String(seconds),
    "-c:v", "libx264", "-preset", "veryfast", "-crf", "16", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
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
/**
 * Every frame, small, as the plain average of red, green and blue: unlike luma, a LUT that swaps
 * red and blue leaves it as it was, so a swap can't pass for (or hide) a change in motion.
 */
export function evenFrames(ffmpeg, file, w = 280, h = 150) {
  const third = "0.333:0.334:0.333:0";
  const buf = ff(ffmpeg, ["-i", plain(file), "-vf", `scale=${w}:${h},format=rgb24,colorchannelmixer=${third}:${third}:${third},format=gray`, "-f", "rawvideo", "-"]);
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
/**
 * The levels of the sound's 50 ms stretches (dBFS): `floor` is the quietest tenth's, which is how
 * the app measures a clip's noise floor for Clean up (rw_studio::effects::audio::floor_of), and
 * `loud` the loudest tenth's, the sound itself.
 */
export function levels(s, rate = 48000) {
  const n = Math.max(1, Math.floor(rate / 20));
  const out = [];
  for (let at = 0; at + n <= s.length; at += n) {
    let e = 0;
    for (let i = at; i < at + n; i++) e += s[i] * s[i];
    out.push(10 * Math.log10(Math.max(e / n, 1e-12)));
  }
  assert(out.length >= 10, `only ${out.length} stretches of sound`);
  out.sort((a, b) => a - b);
  return { floor: out[Math.floor(out.length / 10)], loud: out[Math.floor((out.length * 9) / 10)] };
}
/** Red, green and blue averaged over a few frames, small. */
export function rgbMeans(ffmpeg, file, frames = [15, 45, 75]) {
  const all = frames.map((n) => channelMeans(rgbFrame(ffmpeg, file, n)));
  const avg = (k) => all.reduce((a, m) => a + m[k], 0) / all.length;
  return { r: avg("r"), g: avg("g"), b: avg("b") };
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

/**
 * The saved file moves less from frame to frame than the original: at most `most` of it. `even`
 * measures on the average of red, green and blue (evenFrames), for a file whose colors a LUT
 * changed too.
 */
export function checkSteadier(ffmpeg, before, after, most = 0.75, { even = false } = {}) {
  const frames = even ? evenFrames : greyFrames;
  const shaky = motion(frames(ffmpeg, before));
  const steady = motion(frames(ffmpeg, after));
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

/**
 * Red and blue are swapped in the rendered file's colors, averaged over a few frames (a stabilizer
 * zooms and moves the picture, so the swap is checked on the averages, not pixel by pixel).
 */
export function checkLutMeans(ffmpeg, before, after, frames) {
  const [a, b] = [rgbMeans(ffmpeg, before, frames), rgbMeans(ffmpeg, after, frames)];
  const f = (m) => `red ${m.r.toFixed(0)}, green ${m.g.toFixed(0)}, blue ${m.b.toFixed(0)}`;
  assert(Math.abs(a.r - a.b) >= 30, `the original's red and blue are too alike (${f(a)}) to show a swap`);
  const swapped = (Math.abs(b.r - a.b) + Math.abs(b.g - a.g) + Math.abs(b.b - a.r)) / 3;
  const same = (Math.abs(b.r - a.r) + Math.abs(b.g - a.g) + Math.abs(b.b - a.b)) / 3;
  assert(swapped <= 10, `the rendered colors (${f(b)}) are ${swapped.toFixed(1)} away from the original's (${f(a)}) with red and blue swapped: the LUT was not applied`);
  assert(same >= swapped + 15, `the rendered colors (${f(b)}) are as close to the original's (${f(a)}) as to the swapped ones: the LUT changed nothing`);
  return { before: a, after: b, swapped, same };
}

/**
 * Clean up took the noise down: the noise floor sits at least `more` dB further under the sound
 * than in the original. Measured against the sound itself, so a file that is only quieter or
 * louder overall does not pass.
 */
export function checkCleaner(ffmpeg, before, after, more = 10) {
  const [a, b] = [levels(samples(ffmpeg, before)), levels(samples(ffmpeg, after))];
  const [gapA, gapB] = [a.loud - a.floor, b.loud - b.floor];
  assert(gapA >= 12, `the original's noise floor (${a.floor.toFixed(1)} dBFS) is only ${gapA.toFixed(1)} dB under its sound, too close to show Clean up`);
  assert(b.loud >= a.loud - 20, `the rendered sound is at ${b.loud.toFixed(1)} dBFS against the original's ${a.loud.toFixed(1)}: the sound itself is gone`);
  assert(gapB >= gapA + more, `the noise floor is ${gapB.toFixed(1)} dB under the sound (${b.floor.toFixed(1)} dBFS), against ${gapA.toFixed(1)} dB in the original: ${(gapB - gapA).toFixed(1)} dB less noise, not ${more} dB or more, so Clean up did not reach the file`);
  return { before: a, after: b, gain: gapB - gapA };
}

/**
 * A timeline clip with a LUT, Stabilize and Clean up, rendered: all three are in the file. Every
 * check runs, and a failure names each effect that is missing.
 */
export function checkTimelineFx(ffmpeg, source, render, { stabilizeMost = 0.75, cleanMore = 10 } = {}) {
  const out = {};
  const missing = [];
  const run = (key, what, fn) => {
    try {
      out[key] = fn();
    } catch (e) {
      missing.push(`${what}: ${e.message}`);
    }
  };
  run("lut", "LUT", () => checkLutMeans(ffmpeg, source, render));
  run("steady", "Stabilize", () => checkSteadier(ffmpeg, source, render, stabilizeMost, { even: true }));
  run("clean", "Clean up", () => checkCleaner(ffmpeg, source, render, cleanMore));
  assert(!missing.length, `${missing.length} of 3 effects missing from the render. ${missing.join(" | ")}`);
  return out;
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

/* ------------------------------------------------------------ values set by hand (edit/timeline.json) */
// The rule (ARCHITECTURE D17): the AI sets every setting; what the user sets by hand stays theirs. Each
// timeline item lists its paths set by hand in effects.set_by_hand (a sorted list of unique dotted
// paths into its effects, or "item." and one of its own fields). These checks read the edit file
// itself, as the app saved it or as the film's chat wrote it.

const itemsOf = (tl) => (tl?.tracks ?? []).flatMap((t) => t.items ?? []);
function itemOf(tl, id) {
  const it = itemsOf(tl).find((i) => i.id === id);
  assert(it, `the edit has no item ${id}`);
  return it;
}
/** An item's paths set by hand, as the file has them (missing: none). */
export const handOf = (it) => it?.effects?.set_by_hand ?? [];
/** The value at a path on an item: "item.speed" is its own field, "audio.cleanup" is in its effects. */
export const valueAt = (it, p) => (p.startsWith("item.") ? it?.[p.slice(5)] : p.split(".").reduce((o, k) => (o && typeof o === "object" ? o[k] : undefined), it?.effects ?? {}));
const same = (a, b) => (typeof a === "number" && typeof b === "number" ? Math.abs(a - b) <= 1e-9 : JSON.stringify(a) === JSON.stringify(b));
const shown = (v) => (v === undefined ? "not set" : JSON.stringify(v));

/** The item lists these paths as set by hand, in a sorted list of unique paths; returns its list. */
export function checkSetByHand(tl, id, paths) {
  const it = itemOf(tl, id);
  const l = handOf(it);
  assert(Array.isArray(l), `${id}'s set_by_hand is ${JSON.stringify(l)}, not a list`);
  const missing = paths.filter((p) => !l.includes(p));
  assert(!missing.length, `${id} lists ${JSON.stringify(l)} as set by hand, without ${missing.join(", ")}`);
  assert(l.every((p, i) => typeof p === "string" && (i === 0 || l[i - 1] < p)), `${id}'s set_by_hand ${JSON.stringify(l)} is not a sorted list of unique paths`);
  return l;
}

/**
 * After the film's chat wrote the edit: each `taken` path has the chat's value, unlisted as before (it
 * was the AI's to set); each `kept` path has the user's value again and is still listed as set by hand.
 */
export function checkKept(tl, id, { kept = {}, taken = {} }) {
  const it = itemOf(tl, id);
  const off = [];
  for (const [p, v] of Object.entries(taken)) {
    if (!same(valueAt(it, p), v)) off.push(`${p} is ${shown(valueAt(it, p))}, not the chat's ${shown(v)}`);
    if (handOf(it).includes(p)) off.push(`${p} is listed as set by hand though the chat set it`);
  }
  for (const [p, v] of Object.entries(kept)) {
    if (!same(valueAt(it, p), v)) off.push(`${p} is ${shown(valueAt(it, p))}: the chat's write over the value set by hand was not put back to ${shown(v)}`);
    if (!handOf(it).includes(p)) off.push(`${p} is no longer listed as set by hand`);
  }
  assert(!off.length, `${id}: ${off.join("; ")}`);
}

/** "Let the AI set this": the path is off the item's list and its value is `value` (the one it had). */
export function checkReleased(tl, id, p, value) {
  const it = itemOf(tl, id);
  assert(!handOf(it).includes(p), `${id} still lists ${p} as set by hand: ${JSON.stringify(handOf(it))}`);
  assert(same(valueAt(it, p), value), `${id}'s ${p} is ${shown(valueAt(it, p))}, not ${shown(value)}: letting the AI set it changed the value`);
}

/** The edit with every set_by_hand list taken out (and a title's or image's effects that held only one). */
function withoutHand(tl) {
  return JSON.stringify(tl, function (k, v) {
    if (k === "set_by_hand") return undefined;
    if (k === "effects" && this && this.kind !== "clip" && v && typeof v === "object" && Object.keys(v).every((x) => x === "set_by_hand")) return undefined;
    return v;
  });
}
/** "Let Auto choose": no item lists a path, and every value is as it was in `before`. Returns how many paths went. */
export function checkAllReleased(before, after) {
  const left = itemsOf(after).filter((it) => it.effects?.set_by_hand !== undefined);
  assert(!left.length, `still listed as set by hand: ${left.map((it) => `${it.id} ${JSON.stringify(it.effects.set_by_hand)}`).join(", ")}`);
  const a = JSON.parse(withoutHand(before));
  const b = JSON.parse(withoutHand(after));
  const changed = [];
  for (const it of itemsOf(a)) {
    const now = itemsOf(b).find((x) => x.id === it.id);
    if (!now) changed.push(`${it.id} is gone`);
    else if (JSON.stringify(it) !== JSON.stringify(now)) changed.push(`${it.id} ${JSON.stringify(it.effects ?? {}).slice(0, 120)} became ${JSON.stringify(now.effects ?? {}).slice(0, 120)}`);
  }
  assert(!changed.length, `letting Auto choose changed values: ${changed.join("; ")}`);
  return itemsOf(before).reduce((n, it) => n + handOf(it).length, 0);
}

/**
 * What the app did with the chat's write over a value set by hand, from the edit file and the dock's
 * quiet line: "kept" (the user's value back in the file, and the line names it); "none" (the chat's value
 * stayed and nothing was said: a build without te-ai-settings' keeper). Anything between is a broken
 * keeper and throws.
 */
export function keeperOutcome(tl, id, p, { hand, chat, label }, line = "") {
  const v = valueAt(itemOf(tl, id), p);
  const said = new RegExp(`Kept your .*\\b${label}\\b`).test(line);
  if (same(v, hand) && said) return "kept";
  if (same(v, chat) && !line) return "none";
  if (same(v, hand)) throw new Error(`${id}'s ${p} is back to ${shown(hand)} in the file, but the dock ${line ? `says "${line}", not that it kept your ${label}` : "says nothing about keeping it"}`);
  if (same(v, chat)) throw new Error(`the dock says "${line}" but ${id}'s ${p} is still the chat's ${shown(chat)} in the file`);
  throw new Error(`${id}'s ${p} is ${shown(v)}: neither the value set by hand (${shown(hand)}) nor the chat's (${shown(chat)})`);
}

/* ------------------------------------------------------------ 0.8.0's own: a speed and its end, kept originals, files the chat made */

/** A file's SHA-256, lowercase hex: an asset's id in the film's index. */
export const sha256 = (file) => createHash("sha256").update(fs.readFileSync(plain(file))).digest("hex");
/** Windows' read-only flag, as Node reads it: no write permission for anyone. */
export const readOnly = (file) => (fs.statSync(plain(file)).mode & 0o222) === 0;

/** A kept original in assets/: there, read-only, and still the bytes it arrived with (`id`, its SHA-256). */
export function checkOriginal(file, id) {
  const name = path.basename(file);
  assert(fs.existsSync(plain(file)), `${name} is not there`);
  const h = sha256(file);
  assert(h === id, `${name} is not the original: its SHA-256 is ${h.slice(0, 16)}..., not ${id.slice(0, 16)}...`);
  assert(readOnly(file), `${name} is not read-only`);
  return h;
}

/** Where an item ends on the edit (a clip lasts (out - in) / speed). */
const endOn = (it) => it.at + (it.kind === "clip" ? (it.out - it.in) / (it.speed || 1) : it.duration);
/**
 * A speed set in the Edit inspector and the end it trimmed so the clip doesn't run into the next one:
 * on each of `ids` (the clip and its linked sound) both paths listed as set by hand and both at the
 * user's values, and the clip ending where `next` starts, with no gap and no overlap (to half a
 * frame). Returns the gap in seconds.
 */
export function checkSpeedAndEnd(tl, ids, { speed, out }, next) {
  const off = [];
  for (const id of ids) {
    const it = itemOf(tl, id);
    const missing = ["item.out", "item.speed"].filter((p) => !handOf(it).includes(p));
    if (missing.length) off.push(`${id} doesn't list ${missing.join(" or ")} as set by hand (${JSON.stringify(handOf(it))})`);
    if (!same(it.speed, speed) || Math.abs(it.out - out) > 1e-6) off.push(`${id} plays at ${it.speed}x to ${it.out} s of its source, not the user's ${speed}x to ${out} s`);
  }
  const gap = itemOf(tl, next).at - endOn(itemOf(tl, ids[0]));
  const half = 0.5 / (tl.fps || 30);
  if (gap > half) off.push(`${ids[0]} ends ${gap.toFixed(2)} s before ${next} starts: a gap`);
  if (gap < -half) off.push(`${ids[0]} runs ${(-gap).toFixed(2)} s into ${next}`);
  assert(!off.length, off.join("; "));
  return gap;
}

/**
 * "Use the original" on a clip on a file the chat made: each of `ids` (the clip, and its linked half on
 * the same file) plays `from` again, lists item.source as set by hand so the chat can't swap it back
 * unasked, and keeps its place and its part of the file.
 */
export function checkOnOriginal(before, after, ids, from) {
  const off = [];
  for (const id of ids) {
    const was = itemOf(before, id);
    const it = itemOf(after, id);
    if (it.source !== from) off.push(`${id} plays ${it.source}, not the original ${from}`);
    if (!handOf(it).includes("item.source")) off.push(`${id} doesn't list item.source as set by hand, so the chat could swap it back unasked`);
    if (!same(it.in, was.in) || !same(it.out, was.out) || !same(it.at, was.at)) off.push(`${id} moved: ${was.in} to ${was.out} s at ${was.at} became ${it.in} to ${it.out} s at ${it.at}`);
  }
  assert(!off.length, off.join("; "));
}

/* ------------------------------------------------------------ the privacy blur (blur boxes) */

/** Where a new Blur box lands on the picture (app/src/state/finish.ts addBlur), as fractions. */
export const BLUR_BOX = { x: 0.38, y: 0.32, w: 0.24, h: 0.3 };
/** The face-sized checker the blur clips carry: inside that box, with room to spare on each side. */
export const BLUR_TARGET = { x: 0.425, y: 0.37, w: 0.15, h: 0.22 };
/** A frame whose target reads below this standard deviation (0-255 grey) is blurred; the checker itself reads about 110. */
export const BLURRED_SD = 40;

/**
 * A clip for the blur step: a moving test picture (testsrc2) with a black-and-white checker the size
 * of a face (BLUR_TARGET) and a 440 Hz tone. `drop` > 0 makes it phone-style: 30 fps with every
 * `drop`th frame missing and the gap kept in the timestamps, as a phone's variable-rate clip has.
 * Returns the timestamps of its frames.
 */
export function makeBlurClip(ffmpeg, file, { seconds = 4, fps = 30, drop = 0, width = 1280, height = 720 } = {}) {
  const even = (v) => Math.round(v / 2) * 2;
  const [tx, ty, tw, th] = [BLUR_TARGET.x * width, BLUR_TARGET.y * height, BLUR_TARGET.w * width, BLUR_TARGET.h * height].map(even);
  const sq = Math.max(6, Math.round(tw / 12));
  const keep = drop > 0 ? `,select='not(eq(mod(n,${drop}),${drop - 1}))'` : "";
  make(ffmpeg, file, [
    "-f", "lavfi", "-i", `testsrc2=s=${width}x${height}:r=${fps}:d=${seconds}`,
    "-f", "lavfi", "-i", `color=c=black:s=${tw}x${th}:r=${fps}:d=${seconds},format=gray,geq=lum='if(mod(floor(X/${sq})+floor(Y/${sq}),2),235,16)'`,
    "-f", "lavfi", "-i", `sine=frequency=440:sample_rate=48000:duration=${seconds}`,
    "-filter_complex", `[1:v]format=yuv420p[t];[0:v][t]overlay=${tx}:${ty}${keep}[v]`,
    "-map", "[v]", "-map", "2:a", "-fps_mode", "passthrough",
    "-c:v", "libx264", "-preset", "veryfast", "-crf", "16", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
  ]);
  return frameSd(ffmpeg, file).map((f) => f.t);
}

/**
 * Every frame's time and how much the target area varies (the standard deviation of its grey,
 * 0-255): the checker reads about 110, blurred it reads a few. The area is the target less a tenth
 * on each side, so the blur box's own edges stay out of it. Read with showinfo, frames as stored.
 */
export function frameSd(ffmpeg, file, target = BLUR_TARGET, inset = 0.1) {
  const [x, y, w, h] = [target.x + target.w * inset, target.y + target.h * inset, target.w * (1 - 2 * inset), target.h * (1 - 2 * inset)];
  const r = spawnSync(
    ffmpeg,
    ["-hide_banner", "-nostats", "-i", plain(file), "-an", "-vf", `crop=w=iw*${w}:h=ih*${h}:x=iw*${x}:y=ih*${y},format=gray,showinfo`, "-fps_mode", "passthrough", "-f", "null", "-"],
    { encoding: "utf8", maxBuffer: 1 << 28 },
  );
  const frames = [];
  for (const line of (r.stderr ?? "").split(/\r?\n/)) {
    const m = line.match(/\bn:\s*(\d+)\s+pts:\s*-?\d+\s+pts_time:(-?[\d.]+(?:e-?\d+)?)\b.*?\bstdev:\[\s*([\d.]+)/);
    if (m) frames.push({ n: Number(m[1]), t: Number(m[2]), sd: Number(m[3]) });
  }
  assert(frames.length, `ffmpeg read no frames from ${file}: ${(r.stderr ?? "").trim().split("\n").slice(-2).join(" ")}`);
  return frames.sort((a, b) => a.t - b.t);
}

/**
 * The privacy blur held to its box's time. `source` is when the clip's own frames start (its
 * seconds, as makeBlurClip returns them); `toBox` turns a time in `file` into the clip's time (x
 * speed for a saved slow-motion file; in + (t - at) x speed on the edit). Each frame of `file` is on
 * screen from its time until the next frame's. Every frame on screen at any moment from `start` to
 * `end` must be blurred (its target's sd under BLURRED_SD), or the face shows while the box is on.
 * Outside that, a frame may be blurred only within one of the clip's own frames either side of the
 * frames the box covers (a 0.5x smooth file makes two or three frames of each): a blurred frame
 * further out, or the whole clip blurred, fails too, and the target must read sharp somewhere.
 */
export function checkBlurFrames(ffmpeg, file, { start, end, source, toBox = (t) => t, target = BLUR_TARGET, sd = BLURRED_SD }) {
  assert(source?.length > 1, "checkBlurFrames needs the clip's own frame times");
  const eps = 0.0005;
  const f = frameSd(ffmpeg, file, target);
  const step = (list, i) => (i + 1 < list.length ? list[i + 1] - list[i] : list.length > 1 ? list[1] - list[0] : 1 / 30);
  const box = f.map((x, i) => ({ ...x, a: toBox(x.t), b: toBox(x.t + step(f.map((y) => y.t), i)) }));
  // The clip's own frames on screen while the box is on, and one more either side.
  const src = source.map((t, j) => ({ a: t, b: t + step(source, j) }));
  const covered = src.map((x, j) => j).filter((j) => src[j].b > start + eps && src[j].a <= end + eps);
  assert(covered.length, `none of the clip's frames is on screen from ${start.toFixed(3)} to ${end.toFixed(3)} s`);
  const zone = { from: src[Math.max(0, covered[0] - 1)].a, to: src[Math.min(src.length - 1, covered[covered.length - 1] + 1)].b };
  const on = box.map((x) => x.b > start + eps && x.a <= end + eps);
  const blurred = box.map((x) => x.sd < sd);
  const at = (i) => `frame ${i} at ${box[i].t.toFixed(3)} s (the clip's ${box[i].a.toFixed(3)} s) sd ${box[i].sd.toFixed(1)}`;
  const shown = `the box's ${start.toFixed(3)}-${end.toFixed(3)} s of the clip`;
  assert(on.some(Boolean), `no frame of ${path.basename(file)} is on screen during ${shown}`);
  const open = box.map((x, i) => i).filter((i) => on[i] && !blurred[i]);
  assert(!open.length, `${open.length} frame${open.length === 1 ? "" : "s"} on screen during ${shown} not blurred: ${open.slice(0, 4).map(at).join("; ")}`);
  const extra = box.map((x, i) => i).filter((i) => blurred[i] && !on[i]);
  const stray = extra.filter((i) => box[i].a < zone.from - eps || box[i].b > zone.to + eps);
  assert(
    !stray.length,
    `${stray.length} frame${stray.length === 1 ? "" : "s"} blurred outside ${shown}, more than one of the clip's frames from it (${zone.from.toFixed(3)}-${zone.to.toFixed(3)} s): ${stray.slice(0, 4).map(at).join("; ")}`,
  );
  const sharp = box.filter((x, i) => !on[i] && !blurred[i]);
  assert(sharp.length, `the target is blurred in every frame of ${path.basename(file)}, so the box's time can't be told apart`);
  const onIdx = box.map((x, i) => i).filter((i) => on[i]);
  return {
    frames: box.length,
    on: onIdx.length,
    covered: covered.length,
    before: extra.filter((i) => i < onIdx[0]).length,
    after: extra.filter((i) => i > onIdx[onIdx.length - 1]).length,
    from: box[onIdx[0]].t,
    to: box[onIdx[onIdx.length - 1]].t,
    sdOn: Math.max(...onIdx.map((i) => box[i].sd)),
    sdOff: Math.min(...sharp.map((x) => x.sd)),
  };
}
