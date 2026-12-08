// Tries realtest080's file checks (checks080.mjs) on files made with ffmpeg the right way and the
// wrong way: the swap LUT applied and not; a blue push and a red one; the shaky clip stabilized the
// way the app does it (vid.stab's two passes with its 100% settings, and the one-pass deshake it
// falls back to) and not; 2x with the pitch kept and with it raised; loudnorm to -16 LUFS; stems.
// Needs ffmpeg (RW_FFMPEG, else ffmpeg on PATH); skipped without one.
//   node --test tools/realtest/checks080.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import * as c from "./checks080.mjs";

const FFMPEG = process.env.RW_FFMPEG ?? "ffmpeg";
const haveFfmpeg = spawnSync(FFMPEG, ["-version"]).status === 0;
const filters = haveFfmpeg ? spawnSync(FFMPEG, ["-hide_banner", "-filters"], { encoding: "utf8" }).stdout : "";
const haveVidstab = /\bvidstabdetect\b/.test(filters);
const skip = !haveFfmpeg && "no ffmpeg (set RW_FFMPEG)";

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rw-realtest080-"));
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));
const at = (n) => path.join(dir, n);
/** ffmpeg on `src` with extra arguments, run in the test folder (so filter files are named plainly). */
function via(src, name, args) {
  execFileSync(FFMPEG, ["-y", "-hide_banner", "-v", "error", "-i", src, ...args, at(name)], { cwd: dir });
  return at(name);
}
const H264 = ["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p"];
let look = null;
const lookClip = () => look ?? (c.makeLookClip(FFMPEG, (look = at("look.mp4"))), look);

test("the swap LUT, applied by ffmpeg's lut3d, passes; a copy without it fails", { skip }, () => {
  c.writeSwapCube(at("swap.cube"));
  const good = via(lookClip(), "lut.mp4", ["-vf", "lut3d=file=swap.cube", ...H264, "-c:a", "copy"]);
  const r = c.checkSwapped(FFMPEG, lookClip(), good);
  console.log(`  lut: ${r.swapped.toFixed(2)} from the swapped original, ${r.same.toFixed(2)} from the original`);
  const copy = via(lookClip(), "copy.mp4", [...H264, "-c:a", "copy"]);
  assert.throws(() => c.checkSwapped(FFMPEG, lookClip(), copy), /LUT was not applied/);
});

test("a push towards blue passes; a copy and a push towards red fail", { skip }, () => {
  const blue = via(lookClip(), "blue.mp4", ["-vf", "colorchannelmixer=rr=0.9:bb=1.1", ...H264, "-c:a", "copy"]);
  const r = c.checkGraded(FFMPEG, lookClip(), blue);
  console.log(`  blue: ${r.diff.toFixed(2)} apart, blue minus red up ${r.blue.toFixed(2)}`);
  assert.throws(() => c.checkGraded(FFMPEG, lookClip(), via(lookClip(), "copy2.mp4", [...H264, "-c:a", "copy"])), /did not reach the file/);
  assert.throws(() => c.checkGraded(FFMPEG, lookClip(), via(lookClip(), "red.mp4", ["-vf", "colorchannelmixer=rr=1.1:bb=0.9", ...H264, "-c:a", "copy"])), /not bluer/);
});

test("stabilizing the shaky clip as the app does passes; the shaky clip itself fails", { skip }, () => {
  const shaky = at("shaky.mp4");
  c.makeShakyClip(FFMPEG, shaky);
  const steady = at("steady.mp4");
  c.makeShakyClip(FFMPEG, steady, 4, true);
  const r = c.checkSteadier(FFMPEG, shaky, steady);
  console.log(`  never moves: ${r.shaky.toFixed(2)} -> ${r.steady.toFixed(2)}`);
  // rw_studio::effects::motion at Stabilize 100%: vid.stab, or deshake without it.
  const de = c.checkSteadier(FFMPEG, shaky, via(shaky, "deshake.mp4", ["-vf", "deshake=rx=32:ry=32:edge=mirror", ...H264]));
  console.log(`  deshake (the fallback): ${de.shaky.toFixed(2)} -> ${de.steady.toFixed(2)} (${Math.round((100 * de.steady) / de.shaky)}%)`);
  if (haveVidstab) {
    via(shaky, "detect.null", ["-vf", "vidstabdetect=shakiness=10:accuracy=15:stepsize=6:result=shaky.trf", "-f", "null"]);
    const vs = c.checkSteadier(FFMPEG, shaky, via(shaky, "vidstab.mp4", ["-vf", "vidstabtransform=input=shaky.trf:smoothing=40:optzoom=1:interpol=bicubic,unsharp=5:5:0.3:3:3:0.15", ...H264]));
    console.log(`  vid.stab: ${vs.shaky.toFixed(2)} -> ${vs.steady.toFixed(2)} (${Math.round((100 * vs.steady) / vs.shaky)}%)`);
  } else console.log("  vid.stab: not in this ffmpeg");
  assert.throws(() => c.checkSteadier(FFMPEG, shaky, via(shaky, "shaky2.mp4", H264)), /not under 75%/);
});

test("2x with the pitch kept passes; the pitch raised, or no speed change, fails", { skip }, () => {
  const r = c.checkSpeed(FFMPEG, lookClip(), via(lookClip(), "fast.mp4", ["-vf", "setpts=PTS/2", "-af", "atempo=2", ...H264]), 2, 440);
  console.log(`  2x: ${r.d0.toFixed(2)} s -> ${r.d1.toFixed(2)} s, tone ${r.hz} Hz`);
  assert.throws(() => c.checkSpeed(FFMPEG, lookClip(), via(lookClip(), "chipmunk.mp4", ["-vf", "setpts=PTS/2", "-af", "asetrate=96000,aresample=48000", "-t", "2", ...H264]), 2, 440), /pitch rose/);
  assert.throws(() => c.checkSpeed(FFMPEG, lookClip(), via(lookClip(), "same.mp4", [...H264, "-c:a", "copy"]), 2, 440), /became/);
});

test("the talk clip levelled by loudnorm to -16 LUFS passes; the original fails", { skip }, () => {
  const talk = at("talk.mp4");
  c.makeTalkClip(FFMPEG, talk);
  const r = c.checkLevelled(FFMPEG, talk, via(talk, "voice.mp4", ["-c:v", "copy", "-af", "loudnorm=I=-16.0:TP=-1:LRA=11,aresample=48000", "-c:a", "aac", "-b:a", "192k"]), -16);
  console.log(`  voice: ${r.before.toFixed(1)} -> ${r.after.toFixed(1)} LUFS`);
  assert.throws(() => c.checkLevelled(FFMPEG, talk, talk, -16), /not -16 LUFS/);
});

test("a stem with its own tone passes; the wrong tone or length fails", { skip }, () => {
  c.makeMusicWav(FFMPEG, at("music-src.wav"));
  const music = via(at("music-src.wav"), "music.wav", ["-ac", "2", "-c:a", "pcm_s24le"]);
  const r = c.checkStem(FFMPEG, music, { hz: 523, other: 300, length: 6 });
  console.log(`  music stem: ${r.codec} ${r.rate} Hz ${r.layout}, ${r.seconds.toFixed(2)} s, 523 Hz at ${r.mine.toFixed(3)}, 300 Hz at ${r.theirs.toFixed(4)}`);
  assert.equal(r.layout, "stereo");
  assert.throws(() => c.checkStem(FFMPEG, music, { hz: 300, other: 523, length: 6 }), /almost none of its 300 Hz/);
  assert.throws(() => c.checkStem(FFMPEG, music, { hz: 523, other: 300, length: 4 }), /not the edit's 4\.00 s/);
  assert.throws(() => c.checkStem(FFMPEG, at("gone.wav"), { hz: 523, other: 300, length: 6 }), /does not exist/);
});
