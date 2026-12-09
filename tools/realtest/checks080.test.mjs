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

/* A timeline clip with a LUT, Stabilize and Clean up (realtest080's timeline step): the fx clip made
   the way the render makes it, and the ways it can come out wrong. */
let fxSrc = null;
let fxFloor = null;
const fxClip = () => {
  if (!fxSrc) {
    c.makeFxClip(FFMPEG, (fxSrc = at("fx.mp4")));
    c.writeSwapCube(at("swap.cube"));
    // The floor the app measures (rw_studio::effects::audio::noise_floor), rounded and kept in afftdn's range.
    fxFloor = Math.round(Math.min(-25, Math.max(-80, c.levels(c.samples(FFMPEG, fxSrc)).floor)));
  }
  return fxSrc;
};
/** Stabilize at 100% as rw_studio::effects::motion does it: vid.stab's two passes, else deshake. */
function stabilized(src, name, after = "") {
  const tail = after ? `,${after}` : "";
  if (haveVidstab) {
    via(src, `${name}.null`, ["-vf", `vidstabdetect=shakiness=10:accuracy=15:stepsize=6:result=${name}.trf`, "-f", "null"]);
    return `vidstabtransform=input=${name}.trf:smoothing=40:optzoom=1:interpol=bicubic,unsharp=5:5:0.3:3:3:0.15${tail}`;
  }
  return `deshake=rx=32:ry=32:edge=mirror${tail}`;
}
const AAC = ["-c:a", "aac", "-b:a", "192k"];
const clean = () => `afftdn=nr=36:nf=${fxFloor}`;

test("the fx clip with the swap LUT, Stabilize 100% and Clean up 100%, made as the render makes them, passes", { skip }, () => {
  const src = fxClip();
  const good = via(src, "fx-all.mp4", ["-vf", stabilized(src, "all", "lut3d=file=swap.cube"), "-af", clean(), ...H264, ...AAC]);
  const r = c.checkTimelineFx(FFMPEG, src, good);
  console.log(`  ${haveVidstab ? "vid.stab" : "deshake"}; floor ${fxFloor} dBFS`);
  console.log(`  lut: red ${r.lut.before.r.toFixed(0)} blue ${r.lut.before.b.toFixed(0)} -> red ${r.lut.after.r.toFixed(0)} blue ${r.lut.after.b.toFixed(0)} (${r.lut.swapped.toFixed(1)} from swapped, ${r.lut.same.toFixed(1)} from as-is)`);
  console.log(`  motion: ${r.steady.shaky.toFixed(2)} -> ${r.steady.steady.toFixed(2)} (${Math.round((100 * r.steady.steady) / r.steady.shaky)}%)`);
  console.log(`  noise: floor ${r.clean.before.floor.toFixed(1)} -> ${r.clean.after.floor.toFixed(1)} dBFS, sound ${r.clean.before.loud.toFixed(1)} -> ${r.clean.after.loud.toFixed(1)}; ${r.clean.gain.toFixed(1)} dB less noise`);
});

test("the fx clip as it was: all three named missing", { skip }, () => {
  const src = fxClip();
  const copy = via(src, "fx-copy.mp4", [...H264, ...AAC]);
  assert.throws(() => c.checkTimelineFx(FFMPEG, src, copy), (e) => /3 of 3 effects missing/.test(e.message) && /LUT:/.test(e.message) && /Stabilize:/.test(e.message) && /Clean up:/.test(e.message));
});

test("the LUT alone: the swapped colors don't pass for Stabilize or Clean up", { skip }, () => {
  const src = fxClip();
  const lutOnly = via(src, "fx-lut.mp4", ["-vf", "lut3d=file=swap.cube", ...H264, ...AAC]);
  assert.doesNotThrow(() => c.checkLutMeans(FFMPEG, src, lutOnly));
  const s = (() => { try { c.checkSteadier(FFMPEG, src, lutOnly, 0.75, { even: true }); return "passed"; } catch (e) { return e.message; } })();
  console.log(`  even motion with the LUT only: ${s}`);
  assert.throws(() => c.checkTimelineFx(FFMPEG, src, lutOnly), (e) => /2 of 3 effects missing/.test(e.message) && /Stabilize:/.test(e.message) && /Clean up:/.test(e.message) && !/LUT:/.test(e.message));
});

test("Stabilize and Clean up without the LUT: only the LUT named", { skip }, () => {
  const src = fxClip();
  const noLut = via(src, "fx-nolut.mp4", ["-vf", stabilized(src, "nolut"), "-af", clean(), ...H264, ...AAC]);
  assert.throws(() => c.checkTimelineFx(FFMPEG, src, noLut), (e) => /1 of 3 effects missing/.test(e.message) && /LUT: .*the LUT was not applied/.test(e.message));
});

test("the sound only made quieter, or cleaned at the lightest setting, is not Clean up at 100%", { skip }, () => {
  const src = fxClip();
  const quieter = via(src, "fx-quiet.mp4", ["-c:v", "copy", "-af", "volume=0.5", ...AAC]);
  assert.throws(() => c.checkCleaner(FFMPEG, src, quieter), /Clean up did not reach the file/);
  const light = via(src, "fx-light.mp4", ["-c:v", "copy", "-af", `afftdn=nr=6:nf=${fxFloor}`, ...AAC]);
  const l = (() => { try { return `passed, ${c.checkCleaner(FFMPEG, src, light).gain.toFixed(1)} dB`; } catch (e) { return e.message; } })();
  console.log(`  Clean up at 0% (nr 6): ${l}`);
  assert.throws(() => c.checkCleaner(FFMPEG, src, light), /Clean up did not reach the file/);
});

test("a fx clip whose red and blue are alike can't show a swap", { skip }, () => {
  assert.throws(() => c.checkLutMeans(FFMPEG, lookClip(), lookClip()), /too alike|LUT changed nothing|not applied/);
});

/* ------------------------------------------------------------ values set by hand (no ffmpeg needed) */

/** An edit as the app saves it after the user set Exposure (and the LUT, Stabilize) and Clean up by hand. */
function handEdit() {
  const cut = { kind: "clip", source: "assets/rt080-fx.mp4", in: 0, out: 4, at: 0, speed: 1 };
  return {
    version: 1, fps: 30, width: 1280, height: 720, markers: [],
    tracks: [
      { id: "V1", kind: "video", name: "V1", muted: false, locked: false, items: [
        { id: "fx-v", ...cut, link: "fx-a", effects: { exposure: 0.4, contrast: 0, color: { lut: "assets/rt080-swap-rb.cube", gain: { r: 0, g: 0, b: 0.2, y: 0 } }, motion: { stabilize: 1 }, set_by_hand: ["color.lut", "exposure", "motion.stabilize"] } },
      ] },
      { id: "V2", kind: "video", name: "V2", muted: false, locked: false, items: [
        { id: "title-1", kind: "title", text: "Hello", at: 0, duration: 2, effects: { set_by_hand: ["item.text"] } },
      ] },
      { id: "A1", kind: "audio", name: "A1", muted: false, locked: false, items: [
        { id: "fx-a", ...cut, link: "fx-v", effects: { audio: { cleanup: 0.5, deess: 0.3 }, set_by_hand: ["audio.cleanup"] } },
      ] },
    ],
  };
}
const fx = (tl, id) => tl.tracks.flatMap((t) => t.items).find((i) => i.id === id);
const edited = (f) => {
  const tl = handEdit();
  f(tl);
  return tl;
};

test("set by hand: the saved edit listing Exposure and Clean up passes; a missing, unsorted, doubled or non-list one fails", () => {
  assert.deepEqual(c.checkSetByHand(handEdit(), "fx-v", ["exposure"]), ["color.lut", "exposure", "motion.stabilize"]);
  assert.doesNotThrow(() => c.checkSetByHand(handEdit(), "fx-a", ["audio.cleanup"]));
  assert.throws(() => c.checkSetByHand(edited((t) => (fx(t, "fx-v").effects.set_by_hand = ["color.lut", "motion.stabilize"])), "fx-v", ["exposure"]), /without exposure/);
  assert.throws(() => c.checkSetByHand(edited((t) => delete fx(t, "fx-a").effects.set_by_hand), "fx-a", ["audio.cleanup"]), /without audio\.cleanup/);
  assert.throws(() => c.checkSetByHand(edited((t) => (fx(t, "fx-v").effects.set_by_hand = ["exposure", "color.lut"])), "fx-v", ["exposure"]), /not a sorted list/);
  assert.throws(() => c.checkSetByHand(edited((t) => (fx(t, "fx-v").effects.set_by_hand = ["exposure", "exposure"])), "fx-v", ["exposure"]), /not a sorted list/);
  assert.throws(() => c.checkSetByHand(edited((t) => (fx(t, "fx-v").effects.set_by_hand = "exposure")), "fx-v", ["exposure"]), /not a list/);
  assert.throws(() => c.checkSetByHand(handEdit(), "fx-x", ["exposure"]), /has no item fx-x/);
});

test("kept: the chat's Contrast taken and the hand-set Exposure put back passes; the chat's Exposure left, or the path dropped, fails", () => {
  // The chat wrote Exposure -0.5 (set by hand at 0.4) and Contrast 0.3 (the AI's): the app keeps 0.4.
  const good = edited((t) => (fx(t, "fx-v").effects.contrast = 0.3));
  assert.doesNotThrow(() => c.checkKept(good, "fx-v", { kept: { exposure: 0.4 }, taken: { contrast: 0.3 } }));
  const chatWon = edited((t) => Object.assign(fx(t, "fx-v").effects, { contrast: 0.3, exposure: -0.5 }));
  assert.throws(() => c.checkKept(chatWon, "fx-v", { kept: { exposure: 0.4 }, taken: { contrast: 0.3 } }), /exposure is -0\.5: the chat's write over the value set by hand was not put back to 0\.4/);
  const pathLost = edited((t) => Object.assign(fx(t, "fx-v").effects, { contrast: 0.3, set_by_hand: ["color.lut", "motion.stabilize"] }));
  assert.throws(() => c.checkKept(pathLost, "fx-v", { kept: { exposure: 0.4 }, taken: { contrast: 0.3 } }), /exposure is no longer listed as set by hand/);
  assert.throws(() => c.checkKept(handEdit(), "fx-v", { kept: { exposure: 0.4 }, taken: { contrast: 0.3 } }), /contrast is 0, not the chat's 0\.3/);
  const pinnedChat = edited((t) => Object.assign(fx(t, "fx-v").effects, { contrast: 0.3, set_by_hand: ["color.lut", "contrast", "exposure", "motion.stabilize"] }));
  assert.throws(() => c.checkKept(pinnedChat, "fx-v", { kept: { exposure: 0.4 }, taken: { contrast: 0.3 } }), /contrast is listed as set by hand though the chat set it/);
  // A path in the sound clip's nested effects, and an item's own field, read the same way.
  assert.doesNotThrow(() => c.checkKept(handEdit(), "fx-a", { kept: { "audio.cleanup": 0.5 } }));
  assert.doesNotThrow(() => c.checkKept(handEdit(), "title-1", { kept: { "item.text": "Hello" } }));
});

test("Let the AI set this: the path off and the value kept passes; still listed or a changed value fails", () => {
  const good = edited((t) => (fx(t, "fx-v").effects.set_by_hand = ["color.lut", "motion.stabilize"]));
  assert.doesNotThrow(() => c.checkReleased(good, "fx-v", "exposure", 0.4));
  assert.throws(() => c.checkReleased(handEdit(), "fx-v", "exposure", 0.4), /still lists exposure as set by hand/);
  const moved = edited((t) => Object.assign(fx(t, "fx-v").effects, { exposure: 0, set_by_hand: ["color.lut", "motion.stabilize"] }));
  assert.throws(() => c.checkReleased(moved, "fx-v", "exposure", 0.4), /exposure is 0, not 0\.4: letting the AI set it changed the value/);
});

test("Let Auto choose: every list gone and every value kept passes; a list left, a value changed or an item lost fails", () => {
  const before = handEdit();
  const good = edited((t) => {
    for (const it of t.tracks.flatMap((tr) => tr.items)) delete it.effects.set_by_hand;
    delete fx(t, "title-1").effects; // a title keeps no empty effects
  });
  assert.equal(c.checkAllReleased(before, good), 5);
  const left = edited((t) => delete fx(t, "fx-v").effects.set_by_hand);
  assert.throws(() => c.checkAllReleased(before, left), /still listed as set by hand: title-1 \["item\.text"\], fx-a \["audio\.cleanup"\]/);
  const changed = edited((t) => {
    for (const it of t.tracks.flatMap((tr) => tr.items)) delete it.effects.set_by_hand;
    fx(t, "fx-a").effects.audio.cleanup = 0;
  });
  assert.throws(() => c.checkAllReleased(before, changed), /letting Auto choose changed values: fx-a/);
  const lost = edited((t) => {
    for (const it of t.tracks.flatMap((tr) => tr.items)) delete it.effects.set_by_hand;
    t.tracks[1].items = [];
  });
  assert.throws(() => c.checkAllReleased(before, lost), /title-1 is gone/);
});

test("the keeper's outcome: put back and said is kept; the chat's value and silence is none; anything between fails", () => {
  const ask = { hand: 0.4, chat: -0.5, label: "Exposure" };
  const back = handEdit();
  const chatWon = edited((t) => (fx(t, "fx-v").effects.exposure = -0.5));
  assert.equal(c.keeperOutcome(back, "fx-v", "exposure", ask, "Kept your Exposure at +0.40 EV"), "kept");
  assert.equal(c.keeperOutcome(back, "fx-v", "exposure", ask, "Kept your Clean up at 50% and Exposure at +0.40 EV"), "kept");
  assert.equal(c.keeperOutcome(chatWon, "fx-v", "exposure", ask, ""), "none");
  assert.throws(() => c.keeperOutcome(back, "fx-v", "exposure", ask, ""), /back to 0\.4 in the file, but the dock says nothing about keeping it/);
  assert.throws(() => c.keeperOutcome(back, "fx-v", "exposure", ask, "Kept your Clean up at 50%"), /says "Kept your Clean up at 50%", not that it kept your Exposure/);
  assert.throws(() => c.keeperOutcome(chatWon, "fx-v", "exposure", ask, "Kept your Exposure at +0.40 EV"), /still the chat's -0\.5 in the file/);
  assert.throws(() => c.keeperOutcome(edited((t) => (fx(t, "fx-v").effects.exposure = 0)), "fx-v", "exposure", ask, ""), /exposure is 0: neither the value set by hand \(0\.4\) nor the chat's \(-0\.5\)/);
});

/* ------------------------------------------------------------ 0.8.0's own: originals, a speed and its end, Use the original */

test("a kept original: there, read-only and its arrival hash passes; writable, changed or gone fails", () => {
  const f = at("keep.bin");
  fs.writeFileSync(f, "the user's take");
  const id = c.sha256(f);
  assert.match(id, /^[0-9a-f]{64}$/);
  assert.throws(() => c.checkOriginal(f, id), /keep\.bin is not read-only/);
  fs.chmodSync(f, 0o444);
  assert.equal(c.checkOriginal(f, id), id);
  // Written over in place after the flag was cleared, as ffmpeg -y could then.
  fs.chmodSync(f, 0o666);
  fs.writeFileSync(f, "the chat's version");
  fs.chmodSync(f, 0o444);
  assert.throws(() => c.checkOriginal(f, id), /keep\.bin is not the original: its SHA-256 is/);
  fs.chmodSync(f, 0o666);
  fs.rmSync(f);
  assert.throws(() => c.checkOriginal(f, id), /keep\.bin is not there/);
});

/** The fx clip and its sound at the user's 0.5x, ended where next-v starts (at 4 s): 4 s of source would run to 8 s, so the end was trimmed to 2 s. */
const speedEdit = (v = {}, a = v) => {
  const hand = { set_by_hand: ["item.out", "item.speed"] };
  const half = (id, link, o) => ({ id, kind: "clip", source: "assets/rt080-fx.mp4", in: 0, out: 2, at: 0, speed: 0.5, link, effects: { ...hand }, ...o });
  return {
    version: 1,
    fps: 30,
    tracks: [
      { id: "V1", kind: "video", items: [half("fx-v", "fx-a", v), { id: "next-v", kind: "clip", source: "assets/rt080-look.mp4", in: 0, out: 2, at: 4, speed: 1 }] },
      { id: "A1", kind: "audio", items: [half("fx-a", "fx-v", a)] },
    ],
  };
};
test("a speed and its end: both halves back at 0.5x to 2 s, ending where the next clip starts, passes; the chat's, a split or an unlisted one fails", () => {
  const user = { speed: 0.5, out: 2 };
  assert.equal(c.checkSpeedAndEnd(speedEdit(), ["fx-v", "fx-a"], user, "next-v"), 0);
  // The chat's write: 1x to 3 s on both halves, a second's gap before next-v.
  assert.throws(() => c.checkSpeedAndEnd(speedEdit({ speed: 1, out: 3 }), ["fx-v", "fx-a"], user, "next-v"), /fx-v plays at 1x to 3 s of its source, not the user's 0\.5x to 2 s.*fx-v ends 1\.00 s before next-v starts: a gap/);
  // Split: the user's end with the chat's speed (the gap neither made), or the speed back without the end.
  assert.throws(() => c.checkSpeedAndEnd(speedEdit({ speed: 1 }), ["fx-v", "fx-a"], user, "next-v"), /fx-v ends 2\.00 s before next-v starts: a gap/);
  assert.throws(() => c.checkSpeedAndEnd(speedEdit({ out: 3 }), ["fx-v", "fx-a"], user, "next-v"), /fx-v runs 2\.00 s into next-v/);
  // The picture back, its sound left at the chat's speed.
  assert.throws(() => c.checkSpeedAndEnd(speedEdit({}, { speed: 1, out: 3 }), ["fx-v", "fx-a"], user, "next-v"), /fx-a plays at 1x to 3 s/);
  assert.throws(() => c.checkSpeedAndEnd(speedEdit({ effects: { set_by_hand: ["item.speed"] } }), ["fx-v", "fx-a"], user, "next-v"), /fx-v doesn't list item\.out as set by hand/);
  assert.throws(() => c.checkSpeedAndEnd(speedEdit(), ["fx-v", "fx-a"], user, "next-x"), /has no item next-x/);
});

const madeEdit = (source = "assets/rt080-fx-warm.mp4", hand = undefined, o = {}) => ({
  version: 1,
  fps: 30,
  tracks: [
    { id: "V1", kind: "video", items: [{ id: "fx-v", kind: "clip", source, in: 0, out: 4, at: 0, speed: 1, link: "fx-a", ...(hand ? { effects: { set_by_hand: hand } } : {}), ...o }] },
    { id: "A1", kind: "audio", items: [{ id: "fx-a", kind: "clip", source, in: 0, out: 4, at: 0, speed: 1, link: "fx-v", ...(hand ? { effects: { set_by_hand: hand } } : {}) }] },
  ],
});
test("Use the original: both halves back on the original, item.source listed, nothing moved, passes; one half, unlisted or moved fails", () => {
  const before = madeEdit();
  const from = "assets/rt080-fx.mp4";
  assert.doesNotThrow(() => c.checkOnOriginal(before, madeEdit(from, ["item.source"]), ["fx-v", "fx-a"], from));
  const oneHalf = madeEdit(from, ["item.source"]);
  oneHalf.tracks[1].items[0].source = "assets/rt080-fx-warm.mp4";
  assert.throws(() => c.checkOnOriginal(before, oneHalf, ["fx-v", "fx-a"], from), /fx-a plays assets\/rt080-fx-warm\.mp4, not the original assets\/rt080-fx\.mp4/);
  assert.throws(() => c.checkOnOriginal(before, madeEdit(from), ["fx-v", "fx-a"], from), /fx-v doesn't list item\.source as set by hand, so the chat could swap it back unasked/);
  assert.throws(() => c.checkOnOriginal(before, madeEdit(from, ["item.source"], { at: 1 }), ["fx-v", "fx-a"], from), /fx-v moved: 0 to 4 s at 0 became 0 to 4 s at 1/);
  assert.throws(() => c.checkOnOriginal(before, before, ["fx-v"], from), /fx-v plays assets\/rt080-fx-warm\.mp4/);
});

/* ------------------------------------------------------------ the privacy blur */

/**
 * A Blur box at full strength as rw_studio::effects::motion::blur draws it, on from `from` to `to`
 * (seconds of the clip), with the frames within 2 ms of `skip` left sharp: a planted leak.
 */
function blurVf([from, to], skip = null) {
  const B = c.BLUR_BOX;
  const on = `between(t,${from.toFixed(4)},${to.toFixed(4)})${skip === null ? "" : `*not(between(t,${(skip - 0.002).toFixed(4)},${(skip + 0.002).toFixed(4)}))`}`;
  return `split[ba][bb];[bb]crop=w='max(16,iw*${B.w})':h='max(16,ih*${B.h})':x='iw*${B.x}':y='ih*${B.y}',boxblur=lr='max(1,(min(w,h)/2-1)*1)':lp=3:cr='max(1,(min(cw,ch)/2-1)*1)':cp=3[bc];[ba][bc]overlay=x='W*${B.x}':y='H*${B.y}':enable='${on}'`;
}
/**
 * When the engine's fix for dropped frames (b41d822, rw_studio::effects::motion::on_screen) has a box
 * on: from halfway between the frame on screen at its start and the one before, to halfway between its
 * last frame (with smooth slow motion, the frame after it) and the next.
 */
function onScreen(frames, { start, end }, mixed = false) {
  const first = frames.findLastIndex((t) => t < start + 0.0005);
  let last = Math.max(frames.findLastIndex((t) => t <= end + 0.001), first);
  if (mixed && last + 1 < frames.length) last++;
  return [first > 0 ? (frames[first - 1] + frames[first]) / 2 : frames[first] - 1 / 60, last + 1 < frames.length ? (frames[last] + frames[last + 1]) / 2 : end + 1];
}
/** As a box was on before that fix: a frame back by the rate (1/30 s, less half a millisecond), 2 ms past its end. */
const byRate = ({ start, end }) => [start - 1 / 30 + 0.0005, end + 0.002];
/** Finish's 0.5x with smooth slow motion (motion::retime): in-between frames, then the new timestamps, then the clip's rate. */
const SMOOTH = ",minterpolate=fps=60:mi_mode=mci:mc_mode=aobmc:me_mode=bidir:vsbmc=1,setpts=PTS/0.5,fps=30";
/** A save of `clip` with a box on for `on`: as Finish saves at 1x (the frames as they are), at 0.5x smooth, or as the edit renders at 30 fps. */
function blurred(clip, name, on, { as = "1x", skip = null } = {}) {
  const vf = blurVf(on, skip) + (as === "0.5x" ? SMOOTH : as === "edit" ? ",fps=30" : "");
  return via(clip.file, name, ["-an", "-vf", vf, ...(as === "1x" ? ["-fps_mode", "passthrough"] : []), ...H264]);
}
// The realtest's clips at a quarter of the pixels (the check reads the target as fractions of the picture).
const blurClips = {};
const blurClip = (name, drop = 0) => (blurClips[name] ??= { file: at(`${name}.mp4`), frames: c.makeBlurClip(FFMPEG, at(`${name}.mp4`), { seconds: 3, width: 640, height: 360, drop }) });
const phone = () => blurClip("blur-phone", 7);
const even = () => blurClip("blur-even");
// realtest080's boxes in Finish (its steps are 1/60 s): from inside frame 34's gap, frame 33 still on
// screen, to frame 63, the first after frame 62's gap; and on ordinary frames, from the second half
// of frame 30 to the second half of frame 60.
const PHONE_BOX = { start: 69 / 60, end: 126 / 60 };
const EVEN_BOX = { start: 61 / 60, end: 121 / 60 };
const blurCheck = (file, clip, box, speed = 1) => c.checkBlurFrames(FFMPEG, file, { ...box, source: clip.frames, toBox: (t) => t * speed });
const said = (r) => `${r.on} of ${r.frames} frames on, sd ${r.sdOn.toFixed(1)} at most (sharp ${r.sdOff.toFixed(1)}+), ${r.before} extra before, ${r.after} after`;

test("the blur clips: the phone-style one is 30 fps with every 7th frame dropped, the even one has every frame, and the checker reads sharp", { skip }, () => {
  const has = (t) => phone().frames.some((x) => Math.abs(x - t) < 0.002);
  assert.equal(even().frames.length, 90);
  assert.equal(phone().frames.length, 78, "90 frames less the 12 dropped (6, 13, ... 83)");
  assert.ok(has(33 / 30) && !has(34 / 30) && has(35 / 30) && !has(62 / 30) && has(63 / 30), "frames 34 and 62 dropped, 33, 35 and 63 there");
  for (const clip of [phone(), even()]) {
    const sd = c.frameSd(FFMPEG, clip.file).map((f) => f.sd);
    assert.ok(Math.min(...sd) > 90, `${path.basename(clip.file)}: the checker reads sd ${Math.min(...sd).toFixed(1)} at least`);
  }
});

test("a box from inside a dropped frame's gap, blurred on the frames' own times as the engine's fix does, passes at 1x, at 0.5x smooth and on the edit at 30 fps", { skip }, () => {
  for (const [as, speed] of [["1x", 1], ["0.5x", 0.5], ["edit", 1]]) {
    const r = blurCheck(blurred(phone(), `phone-good-${as}.mp4`, onScreen(phone().frames, PHONE_BOX, speed < 1), { as }), phone(), PHONE_BOX, speed);
    console.log(`  phone ${as}: ${said(r)}`);
    assert.equal(r.covered, 26, "frames 33 to 63, less 62's gap");
  }
});

test("the same box reaching back a frame by the rate (the blur before the fix) leaves frame 33 sharp while it is on, and fails", { skip }, () => {
  const file = blurred(phone(), "phone-byrate-1x.mp4", byRate(PHONE_BOX));
  assert.throws(() => blurCheck(file, phone(), PHONE_BOX), /1 frame on screen during the box's 1\.150-2\.100 s of the clip not blurred: frame 29 at 1\.100 s/);
});

test("a box on ordinary frames passes at 1x and 0.5x smooth; at 0.5x without the frame after it blurred, its last in-between frame shows the face at half strength, and fails", { skip }, () => {
  const r1 = blurCheck(blurred(even(), "even-good-1x.mp4", onScreen(even().frames, EVEN_BOX)), even(), EVEN_BOX);
  const r2 = blurCheck(blurred(even(), "even-good-0.5x.mp4", onScreen(even().frames, EVEN_BOX, true), { as: "0.5x" }), even(), EVEN_BOX, 0.5);
  console.log(`  even 1x: ${said(r1)}; 0.5x: ${said(r2)}`);
  const half = blurred(even(), "even-byrate-0.5x.mp4", byRate(EVEN_BOX), { as: "0.5x" });
  assert.throws(() => blurCheck(half, even(), EVEN_BOX, 0.5), /on screen during the box's 1\.017-2\.017 s of the clip not blurred: frame \d+ at 4\.033 s \(the clip's 2\.017 s\)/);
});

test("a planted sharp frame fails: the box's first frame, and one in its middle", { skip }, () => {
  const on = onScreen(even().frames, EVEN_BOX);
  assert.throws(() => blurCheck(blurred(even(), "even-first.mp4", on, { skip: 1 }), even(), EVEN_BOX), /1 frame on screen .* not blurred: frame 30 at 1\.000 s/);
  assert.throws(() => blurCheck(blurred(even(), "even-mid.mp4", on, { skip: 1.5 }), even(), EVEN_BOX), /1 frame on screen .* not blurred: frame 45 at 1\.500 s/);
});

test("blurred two frames early, or over the whole clip, fails; one frame either side passes", { skip }, () => {
  const [from, to] = onScreen(even().frames, EVEN_BOX);
  assert.doesNotThrow(() => blurCheck(blurred(even(), "even-one-more.mp4", [from - 1 / 30, to + 1 / 30]), even(), EVEN_BOX));
  assert.throws(() => blurCheck(blurred(even(), "even-early.mp4", [from - 2 / 30, to]), even(), EVEN_BOX), /1 frame blurred outside the box's 1\.017-2\.017 s .*: frame 28 at 0\.933 s/);
  assert.throws(() => blurCheck(blurred(even(), "even-whole.mp4", [-1, 9]), even(), EVEN_BOX), /frames blurred outside the box's/);
});
