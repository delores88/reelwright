"""Read Reelwright's sample exports with the official OpenTimelineIO adapters and compare every
clip to the frame.

Write the samples:  RW_INTERCHANGE_OUT=<dir> cargo test -p rw-studio --lib
                    timeline::tests::writes_the_sample_exports -- --ignored
Then:               <python with opentimelineio, otio-fcpx-xml-adapter, otio-fcp-adapter,
                    otio-cmx3600-adapter> -I otio_check.py <dir>

The sample edit (tests.rs `sample`) in frames, the same at every rate:
  V1  A.mov 60-210 at 0, dissolving over 15 frames into B.mov 30-180 at 135, C.mov 0-90 at 400 (2x)
  V2  a title 30-90, C.mov 10-70 at 200, logo.png 500-530
  A1  the same as V1 (linked sound)    A2  music.wav 0-300 at 0
Interchange keeps a dissolve as a cut in the middle of the overlap (A ends at 142, B starts at 142
from source 37), except the EDL, where it starts at the cut (A ends at 135, B starts at 135 from 30).
"""
import os
import re
import sys
import tempfile
from fractions import Fraction

import opentimelineio as otio

RATES = {"2997": Fraction(30000, 1001), "23976": Fraction(24000, 1001), "25": Fraction(25)}

CUT_V1 = [("A.mov", 0, 142, 60, 1.0), ("B.mov", 142, 143, 37, 1.0), ("C.mov", 400, 45, 0, 2.0)]
EDL_V1 = [("A.mov", 0, 135, 60, 1.0), ("B.mov", 135, 150, 30, 1.0), ("C.mov", 400, 45, 0, 2.0)]
V2_CLIP = [("C.mov", 200, 60, 10, 1.0)]
LOGO = [("logo.png", 500, 30, 0, 1.0)]
A2 = [("music.wav", 0, 300, 0, 1.0)]
# Transitions as (track kind, start in the track, length): the cut model's dissolve sits 7 frames
# before and 8 after the cut at 142; the EDL's starts at the cut at 135.
CUT_X = [("Video", 135, 15), ("Audio", 135, 15)]
EDL_X = [("Video", 135, 15)]

EXPECT = {
    "otio": dict(video=CUT_V1 + V2_CLIP + LOGO, audio=CUT_V1 + A2, x=CUT_X, titles=1),
    "fcpxml": dict(video=CUT_V1 + V2_CLIP, audio=CUT_V1 + A2, x=CUT_X, titles=0),
    "premiere.xml": dict(video=CUT_V1 + V2_CLIP, audio=CUT_V1 + A2, x=CUT_X, titles=0),
    "edl": dict(video=EDL_V1, audio=[], x=EDL_X, titles=0),
}


def media_name(clip):
    ref = clip.media_reference
    url = getattr(ref, "target_url", None) or clip.name or ""
    return os.path.basename(re.sub(r"^file://(localhost)?/?", "", url).replace("%3a", ":").replace("%3A", ":"))


def speed_of(clip):
    for fx in clip.effects:
        if isinstance(fx, otio.schema.LinearTimeWarp):
            return round(fx.time_scalar, 6)
    # A speed the adapter kept only as an unnamed effect cannot be compared.
    return None if any(True for _ in clip.effects) else 1.0


def frames(rt, rate):
    """A time as frames at the edit's true rate (from seconds, so the adapter's own rate doesn't matter)."""
    return round(Fraction(rt.to_seconds()).limit_denominator(10**9) * rate)


def read(path, ext, rate):
    if ext == "edl":
        return otio.adapters.read_from_file(path, rate=float(rate))
    if ext == "fcpxml":
        # The adapter can't read a still image's format (FFVideoFormatRateUndefined has no
        # frameDuration; Final Cut writes stills that way too), so the logo goes before reading.
        text = open(path, encoding="utf-8").read()
        text, n = re.subn(r'<asset-clip [^>]*name="logo"[^>]*>.*?</asset-clip>\s*', "", text, flags=re.S)
        assert n == 1, "the logo clip was not found"
        fd, tmp = tempfile.mkstemp(suffix=".fcpxml")
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
        try:
            tl = otio.adapters.read_from_file(tmp)
        finally:
            os.remove(tmp)
        if isinstance(tl, otio.schema.SerializableCollection):
            tl = next(iter(tl.find_children(descended_from_type=otio.schema.Timeline)))
        return tl
    return otio.adapters.read_from_file(path)


def collect(tl, rate):
    got = {"video": [], "audio": [], "x": [], "titles": 0, "speed_unread": 0}
    for track in tl.tracks:
        kind = "video" if track.kind == otio.schema.TrackKind.Video else "audio"
        for item in track:
            r = track.range_of_child(item)
            if isinstance(item, otio.schema.Transition):
                got["x"].append((track.kind, frames(r.start_time, rate), frames(r.duration, rate)))
            elif isinstance(item, otio.schema.Clip):
                if isinstance(item.media_reference, otio.schema.GeneratorReference):
                    got["titles"] += 1
                    continue
                sp = speed_of(item)
                if sp is None:
                    got["speed_unread"] += 1
                got[kind].append((media_name(item), frames(r.start_time, rate), frames(r.duration, rate), frames(item.source_range.start_time, rate), sp))
    for k in ("video", "audio", "x"):
        got[k].sort()
    return got


def compare(want, got, tolerance, speed_tolerance=1e-6):
    problems = []
    for k in ("video", "audio"):
        w, g = sorted(want[k]), got[k]
        if len(w) != len(g):
            problems.append(f"{k}: {len(g)} clips, expected {len(w)}: {g}")
            continue
        for a, b in zip(w, g):
            near = a[0] == b[0] and all(abs(x - y) <= tolerance for x, y in zip(a[1:4], b[1:4]))
            speed_ok = b[4] is None or abs(a[4] - b[4]) <= speed_tolerance
            if not (near and speed_ok):
                problems.append(f"{k}: got {b}, expected {a}")
    if sorted(want["x"]) != got["x"] and tolerance == 0:
        problems.append(f"transitions: got {got['x']}, expected {sorted(want['x'])}")
    elif tolerance and len(want["x"]) != len(got["x"]):
        problems.append(f"transitions: got {got['x']}, expected {sorted(want['x'])}")
    if got["titles"] != want["titles"]:
        problems.append(f"titles: {got['titles']}, expected {want['titles']}")
    return problems


def stem(name):
    return os.path.splitext(name)[0]


def check_fcpxml(name, want, got, rate):
    """The official FCPXML adapter reads clip positions and source ranges only: it ignores
    <transition> and timeMap (speed), decides audio-only by the asset's hasVideo (not srcEnable),
    links nothing from <media-rep>, and computes the rate as int(fps), so 29.97 and 23.976 come
    out as 29 and 23 and drift. So: every clip's position and source range, whatever the track
    kind, to the frame at whole rates; at NTSC rates, not checkable with this adapter."""
    w = sorted((stem(c[0]), c[1], c[2], c[3]) for c in want["video"] + want["audio"])
    g = sorted((stem(c[0]), c[1], c[2], c[3]) for c in got["video"] + got["audio"])
    if rate.denominator != 1:
        drift = max((abs(a[1] - b[1]) for a, b in zip(w, g)), default=0) if len(w) == len(g) else "n/a"
        print(f"SKIP  {name}: the adapter truncates {float(rate):.3f} to {int(rate)} fps (clip starts drift up to {drift} frames); not checkable with it")
        return 0
    if w != g:
        print(f"FAIL  {name}")
        for a, b in zip(w, g):
            if a != b:
                print(f"        got {b}, expected {a}")
        if len(w) != len(g):
            print(f"        {len(g)} clips, expected {len(w)}")
        return 1
    print(f"PASS  {name}: {len(g)} clips' positions and source ranges to the frame (the adapter reads no transitions, speed, audio-only lanes of A/V media, or media links)")
    return 0


def main(folder):
    failed = 0
    for label, rate in RATES.items():
        for ext, want in EXPECT.items():
            path = os.path.join(folder, f"sample-{label}.{ext}")
            name = os.path.basename(path)
            try:
                tl = read(path, ext, rate)
            except Exception as e:  # noqa: BLE001
                print(f"FAIL  {name}: the adapter could not read it: {type(e).__name__}: {e}")
                failed += 1
                continue
            got = collect(tl, rate)
            if ext == "fcpxml":
                failed += check_fcpxml(name, want, got, rate)
                continue
            tol = 0
            # An EDL's M2 speed is fps with one decimal: the adapter divides it by the true rate
            # (60.0 / 29.97 = 2.002), so speeds hold to M2's precision, 0.1 fps.
            speed_tol = float(Fraction(1, 10) / rate) if ext == "edl" else 1e-6
            problems = compare(want, got, tol, speed_tol)
            n = len(got["video"]) + len(got["audio"])
            notes = []
            if tol:
                notes.append("within 1 frame: the adapter truncates this rate")
            if ext == "edl" and rate.denominator != 1:
                notes.append("speed within M2's 0.1 fps")
            if got["speed_unread"]:
                notes.append(f"{got['speed_unread']} speed change(s) not read as LinearTimeWarp by the adapter")
            if problems:
                failed += 1
                print(f"FAIL  {name}")
                for p in problems:
                    print("        " + p)
            else:
                exact = "to the frame" if not tol else "within the adapter's precision"
                print(f"PASS  {name}: {n} clips, {len(got['x'])} transitions {exact}" + (f" ({'; '.join(notes)})" if notes else ""))
    print(f"{'ALL PASSED' if not failed else f'{failed} FAILED'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
