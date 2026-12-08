// Tries realtest070's file checks (checks.mjs) on known good and known broken files, so a pass on the
// installed app means something. The exports are written the way rw_studio's timeline/interchange.rs
// writes them (OTIO target_url and FCPXML media-rep src from Rust's url crate; Premiere's pathurl as
// file://localhost/C%3a/...; the EDL's "* SOURCE FILE:" line), then broken the way a \\?\ film path
// breaks them. The render checks make short videos with ffmpeg (RW_FFMPEG, else ffmpeg on PATH; they
// are skipped if there is none).
//   node --test tools/realtest/checks.test.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { checkClipStartsAt, checkExportLinks, checkFrameCount, checkPeakMemory, checkUprightPortrait, fileUrlToPath, frameCount, frameLevel, makePhoneClip, videoFps, watchMemory } from "./checks.mjs";

const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rw-realtest-checks-"));
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));
const clips = ["realtest-a.mp4", "realtest-b.mp4"].map((n) => {
  const p = path.join(dir, "assets", n);
  fs.mkdirSync(path.dirname(p), { recursive: true });
  fs.writeFileSync(p, "not a real video");
  return p;
});
const fileUrl = (p) => pathToFileURL(p).href; // file:///C:/... as the url crate writes it
const premiereUrl = (p) => "file://localhost/" + p.split(path.sep).join("/").replace(/^\/+/, "").replace(":", "%3a");
const verbatim = (p) => (process.platform === "win32" ? `\\\\?\\${p}` : `//?/${p}`);

function exportsWith({ otioUrl = fileUrl, fcpUrl = fileUrl, prUrl = premiereUrl, edlPath = (p) => p } = {}) {
  const out = fs.mkdtempSync(path.join(dir, "out-"));
  const files = { otio: path.join(out, "e.otio"), fcpxml: path.join(out, "e.fcpxml"), xml: path.join(out, "e.xml"), edl: path.join(out, "e.edl") };
  const refs = clips.map((p) => ({ OTIO_SCHEMA: "ExternalReference.1", name: path.basename(p), metadata: {}, target_url: otioUrl(p), available_range: null }));
  fs.writeFileSync(files.otio, JSON.stringify({ OTIO_SCHEMA: "Timeline.1", tracks: { OTIO_SCHEMA: "Stack.1", children: [{ OTIO_SCHEMA: "Track.1", kind: "Video", children: refs.map((r) => ({ OTIO_SCHEMA: "Clip.1", name: r.name, media_reference: r })) }] } }));
  fs.writeFileSync(files.fcpxml, `<?xml version="1.0" encoding="UTF-8"?>\n<fcpxml version="1.10"><resources>${clips.map((p, i) => `<asset id="r${i + 2}" name="${path.basename(p)}"><media-rep kind="original-media" src="${fcpUrl(p).replace(/&/g, "&amp;")}"/></asset>`).join("")}</resources></fcpxml>\n`);
  fs.writeFileSync(files.xml, `<?xml version="1.0" encoding="UTF-8"?>\n<xmeml version="4"><sequence>${clips.map((p, i) => `<file id="file-${i + 1}"><name>${path.basename(p)}</name><pathurl>${prUrl(p)}</pathurl></file>`).join("")}</sequence></xmeml>\n`);
  fs.writeFileSync(files.edl, `TITLE: e\nFCM: NON-DROP FRAME\n\n${clips.map((p, i) => `00${i + 1}  AX       V     C        00:00:00:00 00:00:05:00 00:00:0${i * 5}:00 00:00:0${i * 5 + 5}:00\n* FROM CLIP NAME: ${path.basename(p)}\n* SOURCE FILE: ${edlPath(p)}\n`).join("\n")}`);
  return files;
}

test("good exports pass: file:///, Premiere's file://localhost/C%3a/, an EDL with plain paths", () => {
  const note = checkExportLinks(exportsWith(), clips.map((p) => path.basename(p)));
  assert.match(note, /Premiere XML 2 pathurl.*OTIO 2 and FCPXML 2 media links/);
});

test("a file URL becomes the Windows path it names", () => {
  assert.equal(fileUrlToPath(fileUrl(clips[0]), "t"), clips[0]);
  assert.equal(fileUrlToPath(premiereUrl(clips[1]), "t"), clips[1]);
});

test("the \\\\?\\ prefix is caught in every export", () => {
  const prefixed = (p) => "file:///" + encodeURI(verbatim(p).split("\\").join("/")).replace(/\?/g, "%3F");
  assert.throws(() => checkExportLinks(exportsWith({ prUrl: (p) => "file://localhost/" + "%3F/" + premiereUrl(p).slice("file://localhost/".length) })), /Premiere XML: pathurl .* contains %3F/);
  assert.throws(() => checkExportLinks(exportsWith({ edlPath: (p) => verbatim(p).split("\\").join("/") })), /contains "\/\/\?\/"/);
  assert.throws(() => checkExportLinks(exportsWith({ otioUrl: prefixed })), /OTIO: .* carries the \\\\\?\\ prefix/);
  assert.throws(() => checkExportLinks(exportsWith({ fcpUrl: prefixed })), /FCPXML: .* carries the \\\\\?\\ prefix/);
});

test("a Premiere pathurl without file://localhost/, or a link to a missing file, fails", () => {
  assert.throws(() => checkExportLinks(exportsWith({ prUrl: fileUrl })), /does not start with file:\/\/localhost\//);
  assert.throws(() => checkExportLinks(exportsWith({ otioUrl: (p) => fileUrl(p + ".gone") })), /OTIO: .* which does not exist/);
  assert.throws(() => checkExportLinks(exportsWith(), ["realtest-c.mp4"]), /the OTIO does not link realtest-c\.mp4/);
});

/* ------------------------------------------------------------ renders */

const FFMPEG = process.env.RW_FFMPEG ?? "ffmpeg";
const haveFfmpeg = spawnSync(FFMPEG, ["-version"]).status === 0;
/** A 4 s, 30 fps testsrc2 picture with frames before `first` painted black, as a render of a clip starting there. */
function render(name, first) {
  const file = path.join(dir, name);
  execFileSync(FFMPEG, ["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30:duration=4", "-vf", `drawbox=color=black:t=fill:enable='lt(n,${first})'`, "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", file]);
  return file;
}

test("a clip starting at frame 62 passes; black on 62, or a start at 61, fails", { skip: !haveFfmpeg && "no ffmpeg (set RW_FFMPEG)" }, () => {
  const good = render("good.mp4", 62);
  assert.equal(videoFps(FFMPEG, good), 30);
  const { lit, before } = checkClipStartsAt(FFMPEG, good, 62);
  assert.ok(lit > 40 && before < 24, `levels ${lit} ${before}`);
  assert.throws(() => checkClipStartsAt(FFMPEG, render("late.mp4", 63), 62), /frame 62 is black/);
  assert.throws(() => checkClipStartsAt(FFMPEG, render("early.mp4", 61), 62), /frame 61, before the clip starts, is not black/);
  assert.throws(() => frameLevel(FFMPEG, good, 500), /gave no frame 500/);
});

/* ------------------------------------------------------------ a portrait phone clip */

/** ffmpeg on `src` into the test folder, `pre` before the input (e.g. -noautorotate). */
function via(src, name, args, pre = []) {
  const file = path.join(dir, name);
  execFileSync(FFMPEG, ["-y", "-v", "error", ...pre, "-i", src, ...args, "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-an", file]);
  return file;
}

test("the phone clip carries a 90-degree rotation; shown upright and pillarboxed it passes, sideways or upside down it fails", { skip: !haveFfmpeg && "no ffmpeg (set RW_FFMPEG)" }, () => {
  const phone = path.join(dir, "phone.mp4");
  const made = makePhoneClip(FFMPEG, phone, { seconds: 1, width: 320, height: 180 });
  assert.equal(Math.abs(made.rotation), 90);
  // Upright: ffmpeg's command line follows the rotation; scaled into a landscape frame with bars.
  const r = checkUprightPortrait(FFMPEG, via(phone, "upright.mp4", ["-vf", "scale=-2:180,pad=320:180:(ow-iw)/2:0"]), 10);
  console.log(`  upright: left ${r.left}, right ${r.right}, top ${r.top}, bottom ${r.bottom}`);
  // Sideways: the frames as stored (the rotation ignored), filling the frame, as the regression renders it.
  assert.throws(() => checkUprightPortrait(FFMPEG, via(phone, "sideways.mp4", ["-vf", "scale=320:180"], ["-noautorotate"]), 10), /has no black bars.*sideways/);
  // Pillarboxed but turned the wrong way: blue on top.
  assert.throws(() => checkUprightPortrait(FFMPEG, via(phone, "flipped.mp4", ["-vf", "scale=-2:180,pad=320:180:(ow-iw)/2:0,vflip"]), 10), /not red above blue/);
});

/* ------------------------------------------------------------ a long edit's render */

test("a 2 s 30 fps render has 60 frames: 60 passes, 59 or 61 fails", { skip: !haveFfmpeg && "no ffmpeg (set RW_FFMPEG)" }, () => {
  const file = path.join(dir, "sixty.mp4");
  execFileSync(FFMPEG, ["-y", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30:duration=2", "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", file]);
  assert.equal(frameCount(FFMPEG, file), 60);
  assert.equal(checkFrameCount(FFMPEG, file, 60), 60);
  assert.throws(() => checkFrameCount(FFMPEG, file, 59), /has 60 frames; the edit is 59 frames long/);
  assert.throws(() => checkFrameCount(FFMPEG, file, 61), /has 60 frames; the edit is 61 frames long/);
});

const MB = 2 ** 20;
test("the memory ceiling: a peak under it passes; over it, no process seen, or no readings fails", () => {
  const ceiling = 3 * 1024 * MB;
  assert.match(checkPeakMemory({ peak: 2.5 * 1024 * MB, by: { 11: 2.5 * 1024 * MB, 12: 90 * MB }, samples: 40, everyMs: 250 }, ceiling), /peaked at 2\.50 GB \(ceiling 3\.00 GB; 2 processes, 40 readings/);
  assert.throws(() => checkPeakMemory({ peak: 8.7 * 1024 * MB, by: { 11: 8.7 * 1024 * MB }, samples: 40, everyMs: 250 }, ceiling), /peaked at 8\.70 GB of memory, over the 3\.00 GB ceiling/);
  assert.throws(() => checkPeakMemory({ peak: 0, by: {}, samples: 40, everyMs: 250 }, ceiling), /no ffmpeg process ran/);
  assert.throws(() => checkPeakMemory({ peak: 0, by: {}, samples: 0, everyMs: 250 }, ceiling), /took no readings/);
});

test("watchMemory sees a child process's peak working set, and no process outside the tree", { skip: process.platform !== "win32" && "Windows only" }, async () => {
  const w = watchMemory({ root: process.pid, name: "node", everyMs: 100 });
  await w.ready;
  // A child that holds 400 MB (written, so it is in its working set) for 1.5 s.
  let child = 0;
  await new Promise((resolve, reject) => {
    const c = spawn(process.execPath, ["-e", "const b = Buffer.alloc(400 * 2 ** 20, 1); setTimeout(() => b[7], 1500)"], { stdio: "ignore" });
    child = c.pid;
    c.on("exit", resolve);
    c.on("error", reject);
  });
  const seen = await w.stop();
  console.log(`  child ${child}: peak ${(seen.by[child] / MB).toFixed(0)} MB; ${seen.samples} readings; pids ${Object.keys(seen.by).join(", ")}`);
  assert.ok(seen.by[child] > 400 * MB, `the child's peak is ${seen.by[child]} bytes`);
  // Only this test's own process and its child: other node processes on the machine are not counted.
  for (const pid of Object.keys(seen.by).map(Number)) assert.ok(pid === process.pid || pid === child, `process ${pid} is not under the test`);
  assert.match(checkPeakMemory(seen, 2 * 1024 * MB, "node"), /node peaked at 0\.\d\d GB/);
  assert.throws(() => checkPeakMemory(seen, 200 * MB, "node"), /over the 0\.20 GB ceiling/);
});
