//! The effects on real ffmpeg, measured on made-up sources (0.8.0). Each test makes a source
//! with ffmpeg's generators, saves it through Finish (`finish::render`, the same path the Studio
//! takes) and measures what changed.
//!
//! RW_FFMPEG=<ffmpeg.exe> cargo test -p rw-studio --lib effects::real -- --ignored --nocapture --test-threads=1
use crate::effects::{audio::Audio, color::{Color, Curves, Wheel}, motion::{BlurBox, Motion}};
use crate::effects::scopes::Size;
use crate::finish::{self, Edits};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn ff() -> PathBuf {
    PathBuf::from(std::env::var("RW_FFMPEG").expect("set RW_FFMPEG to an ffmpeg.exe"))
}

/// Run ffmpeg quietly; panic with its last line when it fails.
fn ffmpeg(args: &[&str]) {
    let out = Command::new(ff()).args(["-hide_banner", "-nostdin", "-y", "-v", "error"]).args(args).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Decode with ffmpeg into raw bytes on stdout.
fn decode(input: &Path, args: &[&str]) -> Vec<u8> {
    let out = Command::new(ff()).args(["-hide_banner", "-nostdin", "-v", "error", "-i"]).arg(input).args(args).arg("pipe:1").stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "decode {}: {}", input.display(), String::from_utf8_lossy(&out.stderr));
    out.stdout
}

/// Mono float samples at 48 kHz, after `af` (or as they are).
fn samples(input: &Path, af: Option<&str>) -> Vec<f32> {
    let mut a = vec!["-vn"];
    if let Some(af) = af {
        a.extend(["-af", af]);
    }
    a.extend(["-ac", "1", "-ar", "48000", "-f", "f32le"]);
    decode(input, &a).as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

fn rms_db(s: &[f32]) -> f64 {
    let ms = s.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / s.len().max(1) as f64;
    10.0 * ms.max(1e-20).log10()
}
fn peak_db(s: &[f32]) -> f64 {
    20.0 * (s.iter().fold(0f32, |m, v| m.max(v.abs())) as f64).max(1e-10).log10()
}

/// Grey frames (w x h each) of a video.
fn grey_frames(input: &Path, w: usize, h: usize) -> Vec<Vec<u8>> {
    decode(input, &["-vf", &format!("scale={w}:{h}"), "-f", "rawvideo", "-pix_fmt", "gray"]).chunks_exact(w * h).map(<[u8]>::to_vec).collect()
}

/// One RGB frame at `t` seconds.
fn rgb_at(input: &Path, t: f64) -> (Vec<u8>, usize, usize) {
    let text = Command::new(ff()).arg("-hide_banner").arg("-i").arg(input).stdin(Stdio::null()).output().unwrap();
    let line = String::from_utf8_lossy(&text.stderr).lines().find(|l| l.contains("Video:")).unwrap().to_owned();
    let size = line.split([',', ' ']).find_map(|w| {
        let (a, b) = w.split_once('x')?;
        Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))
    });
    let (w, h) = size.unwrap();
    let out = Command::new(ff()).args(["-hide_banner", "-nostdin", "-v", "error", "-ss", &format!("{t:.3}"), "-i"]).arg(input).args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"]).output().unwrap();
    assert!(out.status.success());
    (out.stdout, w, h)
}

/// A film folder with a clip in it.
fn film_with(name: &str, make: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let film = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(film.path().join("assets")).unwrap();
    let clip = film.path().join("assets").join(name);
    let mut a: Vec<&str> = make.to_vec();
    let c = clip.to_string_lossy().into_owned();
    a.push(&c);
    ffmpeg(&a);
    (film, clip)
}

fn save(film: &Path, clip: &Path, e: &Edits) -> PathBuf {
    let t = std::time::Instant::now();
    let out = finish::render(&ff(), film, clip, e, |_| {}).unwrap();
    println!("  saved {} in {:.1}s", out.file_name().unwrap().to_string_lossy(), t.elapsed().as_secs_f64());
    out
}

#[test]
#[ignore]
fn noise_reduction_lowers_the_noise_floor() {
    // Speech-like: a 1 kHz tone at -9 dBFS for half of each second, pauses between, and white
    // noise at about -36 dBFS under all of it.
    let (film, clip) = film_with("talk.mov", &[
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=6",
        "-f", "lavfi", "-i", "aevalsrc=exprs='0.5*sin(2*PI*1000*t)*gt(mod(t\\,1)\\,0.5)':s=48000:d=6",
        "-f", "lavfi", "-i", "anoisesrc=c=white:a=0.03:r=48000:d=6:seed=7",
        "-filter_complex", "[1:a][2:a]amix=inputs=2:normalize=0[a]", "-map", "0:v", "-map", "[a]",
        "-c:v", "libx264", "-crf", "20", "-c:a", "pcm_s16le", "-ar", "48000",
    ]);
    let floor = crate::effects::audio::noise_floor(&ff(), &clip, 0.0, 6.0).unwrap().unwrap();
    let out = save(film.path(), &clip, &Edits { audio: Audio { cleanup: 0.8, ..Default::default() }, ..Default::default() });
    // The pauses (0.1-0.4 s of each second) and the tone (0.6-0.9 s), from the second second on.
    let parts = |f: &Path| {
        let s = samples(f, None);
        let (mut gap, mut tone) = (vec![], vec![]);
        for sec in 1..6 {
            gap.extend_from_slice(&s[sec * 48_000 + 4_800..sec * 48_000 + 19_200]);
            tone.extend_from_slice(&s[sec * 48_000 + 28_800..sec * 48_000 + 43_200]);
        }
        (rms_db(&gap), rms_db(&tone))
    };
    let ((g0, t0), (g1, t1)) = (parts(&clip), parts(&out));
    println!("measured floor {floor:.1} dBFS; noise in the pauses {g0:.1} -> {g1:.1} dB ({:.1} dB lower); the tone {t0:.1} -> {t1:.1} dB", g0 - g1);
    assert!((floor - g0).abs() < 3.0, "the floor measured {floor:.1}, the pauses are {g0:.1}");
    assert!(g0 - g1 >= 10.0, "the noise fell only {:.1} dB", g0 - g1);
    assert!((t0 - t1).abs() <= 1.5, "the tone itself moved {:.1} dB", t1 - t0);
}

#[test]
#[ignore]
fn the_compressor_lowers_peak_to_rms() {
    // A 440 Hz tone whose level rises and falls between 0.1 and 0.9 every two seconds, like phrases.
    let (film, clip) = film_with("dyn.mov", &[
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=6",
        "-f", "lavfi", "-i", "aevalsrc=exprs='sin(2*PI*440*t)*(0.5+0.4*sin(2*PI*0.5*t))':s=48000:d=6",
        "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-crf", "20", "-c:a", "pcm_s16le",
    ]);
    let out = save(film.path(), &clip, &Edits { audio: Audio { compress: 1.0, ..Default::default() }, ..Default::default() });
    let crest = |f: &Path| {
        let s = samples(f, None);
        let s = &s[9_600..s.len() - 9_600];
        (peak_db(s) - rms_db(s), peak_db(s), rms_db(s))
    };
    let (before, after) = (crest(&clip), crest(&out));
    println!("peak-to-RMS {:.2} dB -> {:.2} dB ({:.2} dB lower); peak {:.1} -> {:.1} dBFS, RMS {:.1} -> {:.1} dBFS", before.0, after.0, before.0 - after.0, before.1, after.1, before.2, after.2);
    assert!(before.0 - after.0 >= 1.5, "peak-to-RMS fell only {:.2} dB", before.0 - after.0);
    // A sudden jump from quiet to loud: the limiter after the compressor keeps the make-up gain's overshoot under -1 dBFS.
    let (film, jump) = film_with("jump.mov", &[
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=4",
        "-f", "lavfi", "-i", "aevalsrc=exprs='sin(2*PI*440*t)*(0.1+0.8*gt(mod(t\\,1)\\,0.5))':s=48000:d=4",
        "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-crf", "20", "-c:a", "pcm_s16le",
    ]);
    let out = save(film.path(), &jump, &Edits { audio: Audio { compress: 1.0, ..Default::default() }, format: finish::Format::ProresHq, ..Default::default() });
    let peak = peak_db(&samples(&out, None));
    println!("sudden jumps: peak {peak:.2} dBFS after compression");
    assert!(peak <= -0.5, "the make-up gain pushed a jump to {peak:.2} dBFS");
}

/// Mean absolute difference between neighbouring frames, inside a margin.
fn motion(frames: &[Vec<u8>], w: usize, h: usize) -> f64 {
    let (mx, my) = (w / 8, h / 8);
    let mut total = 0.0;
    let mut n = 0.0;
    for pair in frames[5..frames.len() - 5].windows(2) {
        let mut d = 0u64;
        for y in my..h - my {
            for x in mx..w - mx {
                d += (pair[0][y * w + x] as i32 - pair[1][y * w + x] as i32).unsigned_abs() as u64;
            }
        }
        total += d as f64 / ((w - 2 * mx) * (h - 2 * my)) as f64;
        n += 1.0;
    }
    total / n
}

#[test]
#[ignore]
fn stabilizing_reduces_frame_to_frame_motion() {
    // testsrc2's first frame held for 4 s, cut out at a position that jumps every frame: a shaky camera on a still scene.
    let (film, clip) = film_with("shaky.mp4", &[
        "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30,trim=end_frame=1,loop=loop=119:size=1,setpts=N/30/TB",
        "-vf", "crop=w=560:h=300:x='40+22*sin(n*2.1)+9*sin(n*5.3)':y='30+16*sin(n*1.7)+6*sin(n*4.1)'",
        "-c:v", "libx264", "-crf", "12", "-pix_fmt", "yuv420p",
    ]);
    // This ffmpeg's filter list is read (its layout differs from 7 to 8 and later), and its help
    // agrees: vid.stab is there, a made-up filter isn't.
    let fx = ff();
    let listed = crate::effects::parse_filters(&String::from_utf8_lossy(&Command::new(&fx).args(["-hide_banner", "-filters"]).output().unwrap().stdout));
    println!("-filters: {} filters read, vid.stab among them: {}", listed.len(), listed.iter().any(|f| f == "vidstabdetect"));
    assert!(listed.len() > 100 && listed.iter().any(|f| f == "vidstabdetect"), "vid.stab not read from this ffmpeg's -filters");
    assert!(crate::effects::has_filter(&fx, "vidstabdetect") && crate::effects::has_filter(&fx, "vidstabtransform"));
    assert!(crate::effects::described(&fx, "vidstabdetect") && !crate::effects::described(&fx, "nosuchfilter"));
    let (w, h) = (280, 150);
    let before = motion(&grey_frames(&clip, w, h), w, h);
    let e = Edits { motion: Motion { stabilize: 1.0, ..Default::default() }, ..Default::default() };
    let out = save(film.path(), &clip, &e);
    let after = motion(&grey_frames(&out, w, h), w, h);
    let measured: Vec<_> = std::fs::read_dir(film.path().join("work/.stabilize")).unwrap().flatten().map(|f| f.file_name()).collect();
    println!("vid.stab: frame-to-frame motion {before:.2} -> {after:.2} ({:.0}% less); measured once into {measured:?}", 100.0 * (1.0 - after / before));
    assert!(after < before * 0.5, "vid.stab left {after:.2} of {before:.2}");
    assert_eq!(measured.len(), 1);
    // The second save of the same part reads the measurement again (no new file).
    let _ = save(film.path(), &clip, &e);
    assert_eq!(std::fs::read_dir(film.path().join("work/.stabilize")).unwrap().count(), 1);
    // A LUT before stabilizing leaves the picture in packed RGB, which crashed vid.stab's
    // transform (ffmpeg exited with a segmentation fault): it saves, and it's as steady.
    let mut cube = String::from("LUT_3D_SIZE 2\n");
    for i in 0..8 {
        cube.push_str(&format!("{} {} {}\n", 1 - (i & 1), 1 - ((i >> 1) & 1), 1 - ((i >> 2) & 1)));
    }
    std::fs::write(film.path().join("assets/Invert.cube"), cube).unwrap();
    let graded = Edits { color: Color { lut: Some("assets/Invert.cube".into()), ..Default::default() }, ..e.clone() };
    let both = motion(&grey_frames(&save(film.path(), &clip, &graded), w, h), w, h);
    println!("a LUT, then vid.stab: frame-to-frame motion {before:.2} -> {both:.2}");
    assert!(both < before * 0.5, "with the LUT, vid.stab left {both:.2} of {before:.2}");
    // The one-pass fallback, for an ffmpeg without vid.stab.
    let one = film.path().join("deshake.mp4");
    let f = crate::effects::motion::stabilize(1.0, None).unwrap();
    ffmpeg(&["-i", &clip.to_string_lossy(), "-vf", &f, "-c:v", "libx264", "-crf", "12", &one.to_string_lossy()]);
    let d = motion(&grey_frames(&one, w, h), w, h);
    println!("deshake: frame-to-frame motion {before:.2} -> {d:.2} ({:.0}% less)", 100.0 * (1.0 - d / before));
    assert!(d < before, "deshake made it shakier: {d:.2} vs {before:.2}");
}

#[test]
#[ignore]
fn a_lut_moves_known_pixels_to_its_values() {
    let (film, clip) = film_with("flat.mp4", &["-f", "lavfi", "-i", "color=c=0x336699:s=320x240:r=30:d=1", "-c:v", "libx264", "-crf", "10", "-pix_fmt", "yuv444p"]);
    // A 2-point cube that inverts every channel, dropped in the film.
    let mut cube = String::from("TITLE \"Invert\"\nLUT_3D_SIZE 2\n");
    for b in 0..2 {
        for g in 0..2 {
            for r in 0..2 {
                cube.push_str(&format!("{} {} {}\n", 1 - r, 1 - g, 1 - b));
            }
        }
    }
    std::fs::write(film.path().join("assets/Invert.cube"), cube).unwrap();
    let (src, w, h) = rgb_at(&clip, 0.5);
    let e = Edits { color: Color { lut: Some("assets/Invert.cube".into()), ..Default::default() }, ..Default::default() };
    let out = save(film.path(), &clip, &e);
    let (got, _, _) = rgb_at(&out, 0.5);
    let at = |px: &[u8], i: usize| [px[i * 3], px[i * 3 + 1], px[i * 3 + 2]];
    let mid = (h / 2) * w + w / 2;
    let (s, g) = (at(&src, mid), at(&got, mid));
    let want = s.map(|v| 255 - v);
    println!("source pixel {s:?}, the LUT's value {want:?}, saved {g:?}");
    for c in 0..3 {
        assert!((g[c] as i32 - want[c] as i32).abs() <= 6, "channel {c}: {g:?} vs {want:?}");
    }
    // A LUT outside the film is refused before anything runs.
    let bad = Edits { color: Color { lut: Some("../x.cube".into()), ..Default::default() }, ..Default::default() };
    assert!(finish::render(&ff(), film.path(), &clip, &bad, |_| {}).is_err());
}

/// A grey ramp, 0..255 left to right, 4:4:4 so nothing is shared between columns.
fn ramp() -> (tempfile::TempDir, PathBuf) {
    film_with("ramp.mp4", &["-f", "lavfi", "-i", "color=s=256x32:r=30:d=1,format=gbrp,geq=r='X':g='X':b='X'", "-c:v", "libx264", "-crf", "4", "-pix_fmt", "yuv444p"])
}

/// Each channel along the ramp's middle row.
fn row(file: &Path) -> Vec<[u8; 3]> {
    let (px, w, h) = rgb_at(file, 0.2);
    (0..w).map(|x| {
        let i = ((h / 2) * w + x) * 3;
        [px[i], px[i + 1], px[i + 2]]
    })
    .collect()
}

#[test]
#[ignore]
fn wheels_and_curves_move_a_grey_ramp_as_set() {
    let (film, clip) = ramp();
    let src = row(&clip);
    // Wheels: lift, gamma and gain on all channels, and a blue push in the gain.
    let wheels = Color { lift: Wheel { y: 0.4, ..Default::default() }, gamma: Wheel { y: 0.6, ..Default::default() }, gain: Wheel { y: -0.4, b: 0.5, ..Default::default() }, ..Default::default() };
    let out = row(&save(film.path(), &clip, &Edits { color: wheels.clone(), ..Default::default() }));
    let mut worst = 0i32;
    for x in 4..252 {
        for c in 0..3 {
            let k = -0.4 + if c == 2 { 0.5 } else { 0.0 };
            let want = (crate::effects::color::lgg(src[x][c] as f64 / 255.0, 0.4, 0.6, k) * 255.0).round() as i32;
            worst = worst.max((out[x][c] as i32 - want).abs());
        }
    }
    println!("wheels: black {:?} -> {:?}, mid {:?} -> {:?}, white {:?} -> {:?}; worst miss {worst} of 255", src[0], out[0], src[128], out[128], src[255], out[255]);
    assert!(worst <= 4, "the wheels missed the formula by {worst}");
    assert!(out[128][2] > out[128][0] + 10, "the gain wheel's blue push didn't show: {:?}", out[128]);
    // Curves: the master bent up through 0.5 -> 0.7, ends kept.
    let master = Color { curves: Curves { master: vec![[0.0, 0.0], [0.5, 0.7], [1.0, 1.0]], ..Default::default() }, ..Default::default() };
    let out = row(&save(film.path(), &clip, &Edits { color: master, ..Default::default() }));
    let x = (0..256).min_by_key(|&x| (src[x][1] as i32 - 128).abs()).unwrap();
    println!("master curve: {:?} -> {:?} (the knot is 0.5 -> 0.7, 178), ends {:?} -> {:?} and {:?} -> {:?}", src[x], out[x], src[2], out[2], src[253], out[253]);
    assert!((out[x][1] as f64 - 178.5).abs() <= 5.0 && (out[x][0] as f64 - 178.5).abs() <= 5.0, "master knot: {:?}", out[x]);
    assert!(out.windows(2).skip(2).take(250).all(|p| p[1][1] + 1 >= p[0][1]), "the master curve isn't monotone");
    assert!(out[2][1] <= 8 && out[253][1] >= 247, "the master curve's ends moved: {:?} {:?}", out[2], out[253]);
    assert!((4..252).all(|x| out[x][1] as i32 >= src[x][1] as i32 - 2), "a curve bent up lowered something");
    // Red alone pulled into 0.2..0.8 (two points: a straight line); green and blue untouched.
    let red = Color { curves: Curves { r: vec![[0.0, 0.2], [1.0, 0.8]], ..Default::default() }, ..Default::default() };
    let out = row(&save(film.path(), &clip, &Edits { color: red, ..Default::default() }));
    let mut worst = 0f64;
    for x in 4..252 {
        let want = (0.2 + 0.6 * src[x][0] as f64 / 255.0) * 255.0;
        worst = worst.max((out[x][0] as f64 - want).abs()).max((out[x][1] as f64 - src[x][1] as f64).abs());
    }
    println!("red curve: {:?} -> {:?}, {:?} -> {:?}; worst miss {worst:.1} of 255", src[4], out[4], src[251], out[251]);
    assert!(worst <= 5.0, "the red curve missed by {worst:.1}");
}

/// Standard base64 back to bytes (the scopes' data: links).
fn unbase64(text: &str) -> Vec<u8> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn zero_crossings_hz(s: &[f32]) -> f64 {
    let n = s.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    n as f64 / (s.len() as f64 / 48_000.0)
}

#[test]
#[ignore]
fn twice_the_speed_is_half_as_long_with_the_pitch_kept() {
    let (film, clip) = film_with("talk.mp4", &[
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=4", "-f", "lavfi", "-i", "sine=f=440:sample_rate=48000:d=4",
        "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-crf", "20", "-c:a", "aac", "-b:a", "320k",
    ]);
    let src = finish::probe(&ff(), &clip).unwrap();
    let out = save(film.path(), &clip, &Edits { motion: Motion { speed: 2.0, ..Default::default() }, ..Default::default() });
    let p = finish::probe(&ff(), &out).unwrap();
    let s = samples(&out, None);
    let hz = zero_crossings_hz(&s[4800..s.len() - 4800]);
    let frames = grey_frames(&out, 32, 24).len();
    println!("2x: {:.2}s -> {:.2}s, sound at {hz:.1} Hz (the source is 440 Hz), {frames} frames", src.seconds, p.seconds);
    assert!((p.seconds - src.seconds / 2.0).abs() < 0.1, "{} s", p.seconds);
    assert!((hz - 440.0).abs() < 440.0 * 0.03, "the pitch moved to {hz:.1} Hz");
    assert!((frames as f64 - 60.0).abs() <= 2.0, "{frames} frames at 30 fps for 2 s");
    // Half speed with smooth slow motion: twice as long, every frame of it new.
    let slow = save(film.path(), &clip, &Edits { start: Some(0.0), end: Some(2.0), motion: Motion { speed: 0.5, smooth: true, ..Default::default() }, ..Default::default() });
    let p = finish::probe(&ff(), &slow).unwrap();
    let f = grey_frames(&slow, 160, 120);
    let repeats = f.windows(2).filter(|w| w[0] == w[1]).count();
    let s = samples(&slow, None);
    let hz = zero_crossings_hz(&s[4800..s.len() - 4800]);
    println!("0.5x smooth: 2.00s -> {:.2}s, {} frames, {repeats} repeated, sound at {hz:.1} Hz", p.seconds, f.len());
    assert!((p.seconds - 4.0).abs() < 0.15);
    assert!(repeats * 10 < f.len(), "{repeats} of {} frames repeat: not smooth", f.len());
    assert!((hz - 440.0).abs() < 440.0 * 0.03);
}

/// A save at another speed shows, on each frame, the source frame on screen at its time
/// (in + k x speed), as a timeline clip at that speed and the live preview do: 3x, 2x, 1.5x and
/// 0.5x, from a source with exact timestamps (MP4) and one with millisecond ones (Matroska).
/// Each source frame's brightness is 8 x its number, and each save reads 30 source frames, so
/// its brightness names each one.
#[test]
#[ignore]
fn sped_saves_show_the_frame_on_screen() {
    let numbered = "color=c=black:s=64x36:r=30000/1001:d=20,format=gray,geq=lum='mod(N*8,256)'";
    let s = |f: i64| f as f64 * 1001.0 / 30000.0;
    let mut wrong = Vec::new();
    for (name, codec) in [("n.mkv", &["-c:v", "ffv1"][..]), ("n.mp4", &["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"])] {
        let mut make = vec!["-f", "lavfi", "-i", numbered];
        make.extend(codec);
        let (film, clip) = film_with(name, &make);
        for (speed, from) in [(3.0, 150), (2.0, 40), (1.5, 101), (0.5, 211)] {
            let e = Edits { start: Some(s(from)), end: Some(s(from + 30)), motion: Motion { speed, ..Default::default() }, ..Default::default() };
            let out = save(film.path(), &clip, &e);
            let ids: Vec<i64> = grey_frames(&out, 64, 36).iter().map(|f| ((f.iter().map(|v| *v as f64).sum::<f64>() / f.len() as f64 / 8.0).round() as i64) % 32).collect();
            let mut off = Vec::new();
            for (k, id) in ids.iter().enumerate() {
                let want = (from + (k as f64 * speed + 1e-9).floor() as i64) % 32;
                if *id != want {
                    off.push(format!("frame {k}: {id} for {want}"));
                }
            }
            println!("{name} {speed}x from {from}: {} frames, {} off the frame on screen {:?}", ids.len(), off.len(), off.iter().take(6).collect::<Vec<_>>());
            if (ids.len() as f64 - 30.0 / speed).abs() > 1.0 {
                off.push(format!("{} frames for {}", ids.len(), 30.0 / speed));
            }
            wrong.extend(off.into_iter().map(|o| format!("{name} {speed}x {o}")));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:?}", wrong.len());
}

#[test]
#[ignore]
fn scopes_are_pictures_of_the_graded_frame() {
    let (film, clip) = film_with("bars.mp4", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=2", "-c:v", "libx264", "-crf", "18", "-pix_fmt", "yuv420p"]);
    let t = std::time::Instant::now();
    let s = finish::scopes(&ff(), film.path(), &clip, 1.0, &Edits::default(), Size::default()).unwrap();
    println!("scopes in {:.2}s: waveform {}x{}, parade {}x{}, vectorscope {}x{}, histogram of {} pixels", t.elapsed().as_secs_f64(), s.waveform.width, s.waveform.height, s.parade.width, s.parade.height, s.vectorscope.width, s.vectorscope.height, s.histogram.red.iter().sum::<u32>());
    // The histogram counts the 640x360 copy the scopes read, every pixel once in each channel.
    for l in [&s.histogram.red, &s.histogram.green, &s.histogram.blue] {
        assert!(l.len() == 256 && l.iter().sum::<u32>() == 640 * 360, "{} levels, {} pixels", l.len(), l.iter().sum::<u32>());
    }
    for p in [&s.waveform, &s.parade, &s.vectorscope] {
        assert!(p.png.starts_with("data:image/png;base64,iVBORw0KGgo") && p.png.len() > 1000 && p.width >= 256 && p.height >= 160, "{}x{} {}", p.width, p.height, p.png.len());
    }
    // Darker on the Look, darker on the waveform: its trace moves down the picture.
    let dark = finish::scopes(&ff(), film.path(), &clip, 1.0, &Edits { exposure: -1.0, color: Color { gain: Wheel { y: -0.6, ..Default::default() }, ..Default::default() }, ..Default::default() }, Size::default()).unwrap();
    let centre = |p: &crate::effects::Picture| {
        let file = film.path().join("w.png");
        let b64 = p.png.split_once(',').unwrap().1;
        std::fs::write(&file, unbase64(b64)).unwrap();
        let px = decode(&file, &["-f", "rawvideo", "-pix_fmt", "gray"]);
        let (w, h) = (p.width as usize, p.height as usize);
        let (mut sum, mut weight) = (0.0, 0.0);
        for y in 0..h {
            for x in 0..w {
                let v = px[y * w + x] as f64;
                if v > 40.0 {
                    sum += y as f64 * v;
                    weight += v;
                }
            }
        }
        sum / weight.max(1.0)
    };
    let (a, b) = (centre(&s.waveform), centre(&dark.waveform));
    println!("waveform trace centre at row {a:.0} as made, {b:.0} darkened (of {})", s.waveform.height);
    assert!(b > a + 10.0, "the darker grade didn't move the waveform down: {a:.0} vs {b:.0}");
}

/// A clip played to its end stops with the playhead at its length, past its last frame. The
/// scopes there are the last frame's (the one the player shows), not an error.
#[test]
#[ignore]
fn scopes_at_the_end_of_a_clip_read_its_last_frame() {
    // 2 s at 30 fps: frame 59 at 1.9667 s is the last. testsrc2 moves, so frames differ.
    let (film, clip) = film_with("bars.mp4", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=2", "-c:v", "libx264", "-crf", "18", "-pix_fmt", "yuv420p"]);
    let read = |at: f64| finish::scopes(&ff(), film.path(), &clip, at, &Edits::default(), Size::default());
    let last = read(59.0 / 30.0).expect("the last frame's scopes");
    let first = read(0.0).expect("the first frame's scopes");
    let mut failed = vec![];
    for at in [2.0, 2.5, 30.0] {
        match read(at) {
            Ok(s) => {
                let same = [(&s.waveform, &last.waveform), (&s.parade, &last.parade), (&s.vectorscope, &last.vectorscope)].iter().all(|(a, b)| a.png == b.png) && s.histogram == last.histogram;
                println!("at {at:.3} s: waveform {}x{}, the last frame's pictures: {same}", s.waveform.width, s.waveform.height);
                if !same {
                    failed.push(format!("at {at} s the scopes are not the last frame's"));
                }
                if s.waveform.png == first.waveform.png {
                    failed.push(format!("at {at} s the waveform is the first frame's"));
                }
            }
            Err(e) => failed.push(format!("at {at} s: {e:#}")),
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("; "));
}

/// A scope picture's pixels, decoded by ffmpeg into RGB.
fn rgb_of(dir: &Path, p: &crate::effects::Picture, name: &str) -> Vec<u8> {
    let file = dir.join(format!("{name}.png"));
    std::fs::write(&file, unbase64(p.png.split_once(',').unwrap().1)).unwrap();
    let px = decode(&file, &["-f", "rawvideo", "-pix_fmt", "rgb24"]);
    assert_eq!(px.len(), (p.width * p.height * 3) as usize, "{name} is not {}x{}", p.width, p.height);
    px
}

/// A pixel that shows something: any channel above the black the scopes are drawn on.
fn lit(c: &[u8]) -> bool {
    c.iter().any(|&v| v > 24)
}

/// The app asks for the scopes at the size it shows them, in device pixels (the dock's plot times
/// the screen's pixel ratio). Each picture comes at that size, the vectorscope square at its
/// height, and none is blank; sizes past what a dock can show are held to it.
#[test]
#[ignore]
fn scopes_come_at_the_size_asked() {
    let (film, clip) = film_with("bars.mp4", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=2", "-c:v", "libx264", "-crf", "18", "-pix_fmt", "yuv420p"]);
    // The Look dock at its least width on a 1x and a 2x screen, an odd size, the old default, a wide dock, and out of range.
    for ((aw, ah), (w, h)) in [((203, 156), (203, 156)), ((406, 312), (406, 312)), ((337, 155), (337, 155)), ((480, 256), (480, 256)), ((1366, 340), (1366, 340)), ((40, 4000), (96, 1024))] {
        let s = finish::scopes(&ff(), film.path(), &clip, 1.0, &Edits::default(), Size { width: aw, height: ah, vector: None }).unwrap();
        let mut said = vec![];
        for (name, p, (pw, ph)) in [("waveform", &s.waveform, (w, h)), ("parade", &s.parade, (w, h)), ("vectorscope", &s.vectorscope, (h, h))] {
            assert_eq!((p.width, p.height), (pw, ph), "{name}, asked for {aw}x{ah}");
            let px = rgb_of(film.path(), p, name);
            let on = px.as_chunks::<3>().0.iter().filter(|c| lit(&c[..])).count();
            said.push(format!("{name} {pw}x{ph} {:.1}% lit", 100.0 * on as f64 / (pw * ph) as f64));
            assert!(on * 200 > (pw * ph) as usize, "{name} at {pw}x{ph} is nearly blank: {on} pixels lit");
        }
        // The histogram is counts, the same whatever the size: every pixel of the 640x360 copy.
        let spread = s.histogram.red.iter().filter(|&&n| n > 0).count();
        assert!([&s.histogram.red, &s.histogram.green, &s.histogram.blue].iter().all(|l| l.len() == 256 && l.iter().sum::<u32>() == 640 * 360) && spread > 50, "the histogram: {spread} red levels used");
        said.push(format!("histogram {} pixels over {spread} red levels", 640 * 360));
        println!("asked {aw}x{ah}: {}", said.join(", "));
    }
}

/// ffmpeg draws only the traces, on black: no scale lines and no labels (the app draws those in
/// its own type). On one flat colour, 75% red with a little green and blue, each scope is its
/// trace where BT.709 puts that colour and black everywhere else, within a row and a half of the
/// app's scale; the parade's thirds are red, green and blue, each tinted its own colour; the
/// histogram counts every pixel at the colour's three levels.
#[test]
#[ignore]
fn scopes_of_one_flat_colour_are_its_traces_on_black() {
    // Lossless RGB made in RGB (not through YUV), so the levels are exact: R 191, G 64, B 32.
    let (film, clip) = film_with("flat.mkv", &["-f", "lavfi", "-i", "color=c=0xBF4020:s=640x360:r=30:d=1,format=gbrp", "-c:v", "ffv1"]);
    let (w, h) = (420usize, 210usize);
    let s = finish::scopes(&ff(), film.path(), &clip, 0.5, &Edits::default(), Size { width: w as u32, height: h as u32, vector: None }).unwrap();
    let (r, g, b) = (191.0 / 255.0, 64.0 / 255.0, 32.0 / 255.0);
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    // A level on a 256 grid, as a row of the picture (0 at the top).
    let row = |level: f64| (255.5 - level) / 256.0 * h as f64;
    let mut said = vec![];

    // The waveform: one line at the colour's Y (video levels, 16 to 235), all else black.
    let px = rgb_of(film.path(), &s.waveform, "waveform");
    let want = row(16.0 + 219.0 * y);
    let mut stray = 0;
    let (mut sum, mut n) = (0.0f64, 0.0f64);
    for (i, c) in px.as_chunks::<3>().0.iter().enumerate() {
        let yy = (i / w) as f64 + 0.5;
        if lit(c) {
            if (yy - want).abs() <= 0.04 * h as f64 {
                sum += yy;
                n += 1.0;
            } else {
                stray += 1;
            }
        }
    }
    said.push(format!("waveform line at row {:.1} (BT.709 Y puts it at {want:.1}), {stray} stray pixels", sum / n.max(1.0)));
    assert!(n as usize >= w / 2 && ((sum / n.max(1.0)) - want).abs() <= 1.5 && stray == 0, "{}", said.join("; "));

    // The parade: in each third, a line at that channel's level, in that channel's colour.
    let px = rgb_of(film.path(), &s.parade, "parade");
    let mut stray = 0;
    for (k, (level, name)) in [(191.0, "red"), (64.0, "green"), (32.0, "blue")].into_iter().enumerate() {
        let want = row(level);
        let (x0, x1) = (k * w / 3 + 2, (k + 1) * w / 3 - 2);
        let (mut sum, mut n, mut tint) = (0.0f64, 0.0f64, [0.0f64; 3]);
        for yy in 0..h {
            for x in x0..x1 {
                let c = &px[(yy * w + x) * 3..][..3];
                if !lit(c) {
                    continue;
                }
                if (yy as f64 + 0.5 - want).abs() <= 0.04 * h as f64 {
                    sum += yy as f64 + 0.5;
                    n += 1.0;
                    (0..3).for_each(|j| tint[j] += c[j] as f64);
                } else {
                    stray += 1;
                }
            }
        }
        let at = sum / n.max(1.0);
        let own = tint[k] / tint.iter().cloned().fold(1.0, f64::max).max(1.0);
        said.push(format!("parade {name} at row {at:.1} (want {want:.1}), tint {:.0}/{:.0}/{:.0}", tint[0] / n.max(1.0), tint[1] / n.max(1.0), tint[2] / n.max(1.0)));
        assert!(n as usize >= (x1 - x0) / 2 && (at - want).abs() <= 1.5, "{}", said.join("; "));
        assert!(own >= 0.999 && (0..3).filter(|&j| j != k).all(|j| tint[j] < 0.75 * tint[k]), "the parade's {name} third is not tinted {name}: {}", said.join("; "));
    }
    assert_eq!(stray, 0, "the parade has {stray} lit pixels off its three lines: {}", said.join("; "));

    // The vectorscope: one dot where the colour's Cb and Cr put it, nothing else.
    let px = rgb_of(film.path(), &s.vectorscope, "vectorscope");
    let (cb, cr) = (128.0 + 224.0 * (b - y) / 1.8556, 128.0 + 224.0 * (r - y) / 1.5748);
    let (wx, wy) = ((cb + 0.5) / 256.0 * h as f64, (255.5 - cr) / 256.0 * h as f64);
    let (mut sx, mut sy, mut n, mut far) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for (i, c) in px.as_chunks::<3>().0.iter().enumerate() {
        if lit(c) {
            let (x, yy) = ((i % h) as f64 + 0.5, (i / h) as f64 + 0.5);
            sx += x;
            sy += yy;
            n += 1.0;
            far = far.max(((x - wx).powi(2) + (yy - wy).powi(2)).sqrt());
        }
    }
    said.push(format!("vectorscope dot at {:.1},{:.1} (want {wx:.1},{wy:.1}), {n} pixels, farthest {far:.1} px", sx / n.max(1.0), sy / n.max(1.0)));
    assert!(n >= 1.0 && far <= 0.03 * h as f64, "{}", said.join("; "));

    // The histogram: every pixel counted at the colour's own level in each channel, none elsewhere.
    let all = 640 * 360;
    let l = &s.histogram;
    said.push(format!("histogram red {} at 191, green {} at 64, blue {} at 32, of {all}", l.red[191], l.green[64], l.blue[32]));
    println!("{}", said.join("\n"));
    assert!(l.red[191] == all && l.green[64] == all && l.blue[32] == all, "{}", said.join("; "));
}

/// The vectorscope's target marks are where ffmpeg draws BT.709's 75% bars: six stripes of
/// them, lossless, each lands within a pixel and a half of its mark.
#[test]
#[ignore]
fn the_vectorscope_targets_are_where_the_bars_land() {
    let bars = ["0xBFBF00", "0x00BF00", "0x00BFBF", "0xBF0000", "0x0000BF", "0xBF00BF"];
    let mut make: Vec<String> = vec![];
    for c in bars {
        make.extend(["-f".into(), "lavfi".into(), "-i".into(), format!("color=c={c}:s=96x96:r=30:d=1,format=gbrp")]);
    }
    let stack = format!("{}hstack=inputs=6,format=gbrp", (0..6).map(|i| format!("[{i}]")).collect::<String>());
    make.extend(["-filter_complex".into(), stack, "-c:v".into(), "ffv1".into()]);
    let (film, clip) = film_with("bars75.mkv", &make.iter().map(String::as_str).collect::<Vec<_>>());
    // 256 high: the vectorscope at ffmpeg's own grid, one pixel per Cb and Cr step.
    let s = finish::scopes(&ff(), film.path(), &clip, 0.5, &Edits::default(), Size { width: 512, height: 256, vector: None }).unwrap();
    assert_eq!((s.vectorscope.width, s.vectorscope.height), (256, 256));
    let px = rgb_of(film.path(), &s.vectorscope, "vectorscope");
    let mut said = vec![];
    for t in &s.targets {
        let (tx, ty) = (t.x * 256.0, t.y * 256.0);
        let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
        for (i, c) in px.as_chunks::<3>().0.iter().enumerate() {
            let (x, y) = ((i % 256) as f64 + 0.5, (i / 256) as f64 + 0.5);
            if lit(c) && (x - tx).abs() <= 12.0 && (y - ty).abs() <= 12.0 {
                sx += x;
                sy += y;
                n += 1.0;
            }
        }
        let (cx, cy) = (sx / n.max(1.0), sy / n.max(1.0));
        let off = ((cx - tx).powi(2) + (cy - ty).powi(2)).sqrt();
        said.push(format!("{} mark {tx:.1},{ty:.1}, bar at {cx:.1},{cy:.1} ({off:.2} px)", t.name));
        assert!(n >= 1.0 && off <= 1.5, "{}", said.join("; "));
    }
    println!("{}", said.join("\n"));
}

#[test]
#[ignore]
fn a_blur_box_hides_its_part_for_its_time() {
    let (film, clip) = film_with("faces.mp4", &["-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=3", "-c:v", "libx264", "-crf", "12", "-pix_fmt", "yuv420p"]);
    let b = BlurBox { x: 0.25, y: 0.25, w: 0.5, h: 0.5, start: 1.0, end: 2.0, strength: 1.0 };
    let out = save(film.path(), &clip, &Edits { motion: Motion { blur: vec![b], ..Default::default() }, ..Default::default() });
    // The fine detail (second differences along each row) of a part of a frame, and how much of
    // the made clip's fine detail is still there: their correlation, 1 untouched, 0 gone.
    let detail = |file: &Path, t: f64, inside: bool| {
        let (px, w, h) = rgb_at(file, t);
        let (x0, x1, y0, y1) = if inside { (w * 3 / 10, w * 7 / 10, h * 3 / 10, h * 7 / 10) } else { (2, w / 5, 2, h - 2) };
        let mut v = vec![];
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * w + x) * 3 + 1;
                v.push(px[i - 3] as f64 - 2.0 * px[i] as f64 + px[i + 3] as f64);
            }
        }
        v
    };
    let kept = |a: &[f64], b: &[f64]| {
        let (ma, mb) = (a.iter().sum::<f64>() / a.len() as f64, b.iter().sum::<f64>() / b.len() as f64);
        let cov: f64 = a.iter().zip(b).map(|(x, y)| (x - ma) * (y - mb)).sum();
        let (va, vb): (f64, f64) = (a.iter().map(|x| (x - ma).powi(2)).sum(), b.iter().map(|y| (y - mb).powi(2)).sum());
        cov / (va * vb).sqrt().max(1e-9)
    };
    let during = kept(&detail(&clip, 1.5, true), &detail(&out, 1.5, true));
    let after = kept(&detail(&clip, 2.5, true), &detail(&out, 2.5, true));
    let outside = kept(&detail(&clip, 1.5, false), &detail(&out, 1.5, false));
    println!("fine detail kept in the box: {during:.2} while blurred, {after:.2} after it ends; outside it {outside:.2}");
    assert!(during < 0.1, "the box still shows the picture's detail: {during:.2}");
    assert!(after > 0.8, "the blur outlasted its time: {after:.2}");
    assert!(outside > 0.8, "outside the box changed: {outside:.2}");
}

/// One clip of `source` on V1 of a 29.97 fps edit, `src_len` seconds of it from `src_in` at
/// `speed`, with these effects.
fn one_clip_edit(source: &str, src_in: f64, src_len: f64, speed: f64, fx: serde_json::Value) -> crate::timeline::Timeline {
    let t = serde_json::json!({
        "version": 1, "fps": 29.97, "width": 320, "height": 180, "sample_rate": 48000,
        "tracks": [{ "id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "items": [{
            "id": "v0", "kind": "clip", "source": source, "in": src_in, "out": src_in + src_len, "at": 0.0, "speed": speed,
            "volume_db": 0, "muted": false, "link": null, "transition_in": null, "effects": fx,
        }] }],
        "markers": [],
    });
    crate::timeline::parse(serde_json::to_vec(&t).unwrap().as_slice()).unwrap()
}

/// A blur box set from edit frame 5 to edit frame 12 of a clip, as the dock sets it (the source
/// time under the playhead: in + edit time x speed), blurs every one of those frames, whatever
/// source frame each shows, and nothing more than one frame either side: on a timeline clip at
/// 1x, 1.5x and 2x from 29.97 fps sources (MP4, exact timestamps; Matroska, whole milliseconds)
/// and from 25 and 60 fps ones, and in a Finish save at 1x and 2x. The box is face-sized (a
/// quarter of the width by 0.4 of the height) over a fine checker, flat where blurred; the left
/// half is 8 x the frame's number, printed to show which source frame each edit frame is.
#[test]
#[ignore]
fn blur_boxes_cover_every_frame_on_screen_while_they_are() {
    use crate::timeline::render::{self as tl, Quality};
    let (w, h) = (320usize, 180usize);
    let edit = |k: i64| k as f64 * 1001.0 / 30000.0;
    let (frames, n, m) = (20i64, 5i64, 12i64);
    // (blurred, source frame) of each frame of a picture.
    let read = |file: &Path| -> Vec<(bool, i64)> {
        grey_frames(file, w, h)
            .iter()
            .map(|f| {
                let left = (20..160).flat_map(|y| (20..140).map(move |x| (y, x))).map(|(y, x)| f[y * w + x] as f64).sum::<f64>() / (140.0 * 120.0);
                let right: Vec<f64> = (66..114).flat_map(|y| (204..260).map(move |x| (y, x))).map(|(y, x)| f[y * w + x] as f64).collect();
                let mean = right.iter().sum::<f64>() / right.len() as f64;
                let sd = (right.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / right.len() as f64).sqrt();
                (sd < 40.0, ((left / 8.0).round() as i64) % 32)
            })
            .collect()
    };
    let mut wrong = Vec::new();
    let check = |wrong: &mut Vec<String>, what: String, got: &[(bool, i64)]| {
        let line: String = got.iter().map(|(b, id)| format!("{id}{} ", if *b { "*" } else { "" })).collect();
        println!("{what} (box on frames {n}-{m}; * blurred): {line}");
        for (k, (blurred, _)) in got.iter().enumerate() {
            let k = k as i64;
            if (n..=m).contains(&k) && !blurred {
                wrong.push(format!("{what}: frame {k} shows through"));
            }
            if (k < n - 1 || k > m + 1) && *blurred {
                wrong.push(format!("{what}: frame {k} blurred, outside the box"));
            }
        }
    };
    for (name, rate, fps, codec) in [
        ("n.mkv", "30000/1001", 30000.0 / 1001.0, &["-c:v", "ffv1"][..]),
        ("n.mp4", "30000/1001", 30000.0 / 1001.0, &["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]),
        ("n25.mkv", "25", 25.0, &["-c:v", "ffv1"]),
        ("n60.mp4", "60", 60.0, &["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]),
    ] {
        let numbered = format!("color=c=black:s=320x180:r={rate}:d=20,format=gray,geq=lum='if(lt(X,160),mod(N*8,256),if(mod(floor(X/2)+floor(Y/2),2),220,30))'");
        let mut make = vec!["-f", "lavfi", "-i", &numbered];
        make.extend(codec);
        let (film, clip) = film_with(name, &make);
        let src_in = 40.0 / fps;
        for speed in [1.0, 1.5, 2.0] {
            let b = serde_json::json!({ "x": 0.6, "y": 0.3, "w": 0.25, "h": 0.4, "start": src_in + edit(n) * speed, "end": src_in + edit(m) * speed, "strength": 1.0 });
            let t = one_clip_edit(&format!("assets/{name}"), src_in, edit(frames) * speed, speed, serde_json::json!({ "motion": { "blur": [b] } }));
            let rel = tl::render(&ff(), film.path(), &t, Quality::Final, finish::Format::H264, |_| {}).unwrap();
            let got = read(&film.path().join(&rel));
            assert_eq!(got.len() as i64, frames, "{name} {speed}x");
            check(&mut wrong, format!("timeline {name} {speed}x"), &got);
            std::fs::remove_file(film.path().join(rel)).unwrap();
        }
        if fps < 29.0 || fps > 31.0 {
            continue;
        }
        // Finish: the box on the source's frames 45 to 52 of a save from frame 40. Every frame of the
        // save that shows one of those is blurred, and none that shows a frame further than one away.
        for speed in [1.0, 2.0] {
            let b = BlurBox { x: 0.6, y: 0.3, w: 0.25, h: 0.4, start: (40 + n) as f64 / fps, end: (40 + m) as f64 / fps, strength: 1.0 };
            let e = Edits { start: Some(src_in), end: Some(src_in + 30.0 / fps), motion: Motion { speed, blur: vec![b], ..Default::default() }, ..Default::default() };
            let got = read(&save(film.path(), &clip, &e));
            let line: String = got.iter().map(|(b, id)| format!("{id}{} ", if *b { "*" } else { "" })).collect();
            println!("Finish {name} {speed}x (box on source frames {}-{}; * blurred): {line}", 40 + n, 40 + m);
            for (k, (blurred, id)) in got.iter().enumerate() {
                let shows = 40 + (id - 8).rem_euclid(32);
                if (40 + n..=40 + m).contains(&shows) && !blurred {
                    wrong.push(format!("Finish {name} {speed}x: frame {k} (source frame {shows}) shows through"));
                }
                if (shows < 40 + n - 1 || shows > 40 + m + 1) && *blurred {
                    wrong.push(format!("Finish {name} {speed}x: frame {k} (source frame {shows}) blurred, outside the box"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A 320x180 grey picture for blur boxes, `seconds` long at `rate`: the left half prints the
/// frame's number (the top in 32s, the bottom the rest, 8 levels a step), the right half is a
/// fine checker.
fn numbered(rate: &str, seconds: u32) -> String {
    format!("color=c=black:s=320x180:r={rate}:d={seconds},format=gray,geq=lum='if(lt(X,160),if(lt(Y,90),floor(N/32)*8,mod(N,32)*8),if(mod(floor(X/2)+floor(Y/2),2),220,30))'")
}

/// Above this, the checker under a blur box shows (its standard deviation: sharp it is about
/// 95, blurred about 1; a frame mixed from a blurred and a sharp one is in between).
const SHOWS: f64 = 8.0;

/// The frame number each frame of a `numbered` picture prints, and how much of the checker
/// under the box shows: the frames as stored, so a variable-rate file's are read once each, as
/// `frame_times` lists them (read at a fixed rate, ffmpeg would add copies of its own).
fn numbered_frames(file: &Path) -> Vec<(i64, f64)> {
    let (w, h) = (320usize, 180usize);
    let mean = |f: &[u8], y0: usize, y1: usize| (y0..y1).flat_map(|y| (20..140).map(move |x| (y, x))).map(|(y, x)| f[y * w + x] as f64).sum::<f64>() / ((y1 - y0) * 120) as f64;
    decode(file, &["-vf", "scale=320:180", "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "gray"])
        .chunks_exact(w * h)
        .map(|f| {
            let right: Vec<f64> = (66..114).flat_map(|y| (204..260).map(move |x| (y, x))).map(|(y, x)| f[y * w + x] as f64).collect();
            let m = right.iter().sum::<f64>() / right.len() as f64;
            let sd = (right.iter().map(|v| (v - m).powi(2)).sum::<f64>() / right.len() as f64).sqrt();
            ((mean(f, 20, 70) / 8.0).round() as i64 * 32 + (mean(f, 110, 160) / 8.0).round() as i64 % 32, sd)
        })
        .collect()
}

/// Each frame's time in a file, as decoded.
fn frame_times(file: &Path) -> Vec<f64> {
    let out = Command::new(ff()).args(["-hide_banner", "-nostdin", "-v", "error", "-i"]).arg(file).args(["-map", "0:v:0", "-fps_mode", "passthrough", "-f", "framecrc", "-"]).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "frame times of {}: {}", file.display(), String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    let tb = text.lines().find_map(|l| l.strip_prefix("#tb 0: ")).and_then(|r| r.trim().split_once('/')).map(|(a, b)| a.parse::<f64>().unwrap() / b.parse::<f64>().unwrap()).unwrap();
    let mut t: Vec<f64> = text.lines().filter(|l| l.starts_with("0,")).map(|l| l.split(',').nth(2).unwrap().trim().parse::<f64>().unwrap() * tb).collect();
    t.sort_by(f64::total_cmp);
    t
}

/// 30 fps with every 7th frame dropped (3, 10, 17, ...), as phones record, above all in low
/// light: the frame before each gap stays on screen for two frames' time. `bframes`: also
/// stored out of order (B-frames, as phones' H.264 and HEVC are) and starting 1.5 s in, which
/// the MP4 keeps in an edit list.
fn phone_footage(name: &str, bframes: bool) -> (tempfile::TempDir, PathBuf) {
    let made = numbered("30", 6);
    let vf = if bframes { "select='not(eq(mod(n,7),3))',setpts=PTS+1.5/TB" } else { "select='not(eq(mod(n,7),3))'" };
    let mut make = vec!["-f", "lavfi", "-i", &made, "-vf", vf, "-fps_mode", "passthrough", "-c:v", "libx264", "-pix_fmt", "yuv444p"];
    // Lossless H.264 has no B-frames, and x264 only uses them where they pay unless told to.
    make.extend(if bframes { ["-crf", "4", "-x264-params", "bframes=3:b-adapt=0:b-pyramid=normal", "-g", "30"].as_slice() } else { ["-qp", "0"].as_slice() });
    let (film, clip) = film_with(name, &make);
    let t = frame_times(&clip);
    let gaps = t.windows(2).filter(|w| w[1] - w[0] > 1.5 / 30.0).count();
    assert!(t.len() == 180 - 26 && gaps >= 25, "{name}: {} frames, {gaps} gaps", t.len());
    if bframes {
        let said = Command::new(ff()).arg("-hide_banner").arg("-i").arg(&clip).stdin(Stdio::null()).output().unwrap();
        let said = String::from_utf8_lossy(&said.stderr).into_owned();
        assert!(said.contains("start: 1.5"), "{name} doesn't start 1.5 s in: {said}");
        assert!(std::fs::read(&clip).unwrap().windows(4).any(|w| w == b"elst"), "{name} has no edit list");
        let out = Command::new(ff()).args(["-hide_banner", "-nostdin", "-v", "error", "-i"]).arg(&clip).args(["-map", "0:v:0", "-c", "copy", "-f", "framecrc", "-"]).stdin(Stdio::null()).output().unwrap();
        let stored: Vec<i64> = String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.starts_with("0,")).filter_map(|l| l.split(',').nth(2)?.trim().parse().ok()).collect();
        assert!(stored.windows(2).any(|w| w[1] < w[0]), "{name} has no B-frames: its frames are stored in order");
    }
    (film, clip)
}

/// The frames of a 30 fps source with every 7th frame dropped are still all blurred while a box
/// is on: the frame on screen at a box's start can have started two frames before it. On a
/// 29.97 fps timeline at 0.5x to 3x, a box set from edit frame 5 to edit frame 12 (as the dock
/// sets it) blurs those frames, with the clip's in point at 12 places across the source's frame
/// grid; in Finish at 0.5x to 3x, every frame of the save showing a source frame on screen
/// during the box is blurred, with the box's start at 12 places. Neither blurs a source frame
/// more than one away from the box's, more than one frame outside it. The same again with the
/// frames stored out of order (B-frames) and the file starting 1.5 s in (an edit list).
#[test]
#[ignore]
fn blur_boxes_cover_the_frame_before_a_dropped_one() {
    use crate::timeline::render::{self as tl, Quality};
    let present: Vec<i64> = (0..180).filter(|n| n % 7 != 3).collect();
    let edit = |k: i64| k as f64 * 1001.0 / 30000.0;
    let (frames, n, m) = (20i64, 5i64, 12i64);
    let mut wrong = Vec::new();
    let mut seen = 0;
    for (name, bframes) in [("phone.mp4", false), ("phone-b.mp4", true)] {
        let (film, clip) = phone_footage(name, bframes);
        for speed in [0.5, 1.0, 1.5, 2.0, 3.0] {
            for k in 0..12 {
                let src_in = 40.0 / 30.0 + k as f64 * 0.00731;
                let b = serde_json::json!({ "x": 0.6, "y": 0.3, "w": 0.25, "h": 0.4, "start": src_in + edit(n) * speed, "end": src_in + edit(m) * speed, "strength": 1.0 });
                let t = one_clip_edit(&format!("assets/{name}"), src_in, edit(frames) * speed, speed, serde_json::json!({ "motion": { "blur": [b] } }));
                let rel = tl::render(&ff(), film.path(), &t, Quality::Final, finish::Format::H264, |_| {}).unwrap();
                let got = numbered_frames(&film.path().join(&rel));
                std::fs::remove_file(film.path().join(rel)).unwrap();
                assert_eq!(got.len() as i64, frames, "{name} {speed}x in {src_in:.5}");
                let inside: Vec<i64> = got[n as usize..=m as usize].iter().map(|f| f.0).collect();
                // The source frames shown inside, and one either side (slower than 1x, one held over
                // two edit frames).
                let at = |f: &i64| present.iter().position(|p| p == f).unwrap();
                let (lo, hi) = (at(inside.iter().min().unwrap()), at(inside.iter().max().unwrap()));
                let near = &present[lo.saturating_sub(1)..=(hi + 1).min(present.len() - 1)];
                let what = format!("timeline {name} {speed}x in {src_in:.5}");
                let line: String = got.iter().map(|(id, sd)| format!("{id}{} ", if *sd < SHOWS { "*" } else { "" })).collect();
                println!("{what} (box on frames {n}-{m}; * blurred): {line}");
                for (i, (id, sd)) in got.iter().enumerate() {
                    let i = i as i64;
                    if (n..=m).contains(&i) && *sd >= SHOWS {
                        wrong.push(format!("{what}: frame {i} (source frame {id}) shows through, {sd:.0}"));
                    }
                    if (i < n - 1 || i > m + 1) && *sd < SHOWS && !near.contains(id) {
                        wrong.push(format!("{what}: frame {i} (source frame {id}) blurred, outside the box"));
                    }
                }
                seen += 1;
            }
        }
        // Finish: the save from source frame 40 (1.333 s), 1.2 s of it, the box 0.25 s long.
        for speed in [0.5, 1.0, 1.5, 2.0, 3.0] {
            for k in 0..12 {
                let (s, e) = (1.5 + k as f64 * 0.0231, 1.75 + k as f64 * 0.0231);
                let b = BlurBox { x: 0.6, y: 0.3, w: 0.25, h: 0.4, start: s, end: e, strength: 1.0 };
                let edits = Edits { start: Some(40.0 / 30.0), end: Some(40.0 / 30.0 + 1.2), motion: Motion { speed, blur: vec![b], ..Default::default() }, ..Default::default() };
                let got = numbered_frames(&save(film.path(), &clip, &edits));
                // A source frame is on screen from its time to the next one's (later after a gap).
                let during: Vec<i64> = present.windows(2).filter(|w| w[0] as f64 / 30.0 <= e && w[1] as f64 / 30.0 > s).map(|w| w[0]).collect();
                let (first, last) = (present.iter().position(|f| *f == during[0]).unwrap(), present.iter().position(|f| f == during.last().unwrap()).unwrap());
                let near = &present[first - 1..=last + 1];
                let what = format!("Finish {name} {speed}x box {s:.4}-{e:.4}");
                let line: String = got.iter().map(|(id, sd)| format!("{id}{} ", if *sd < SHOWS { "*" } else { "" })).collect();
                println!("{what} (on screen during it: {during:?}; * blurred): {line}");
                for (i, (id, sd)) in got.iter().enumerate() {
                    if during.contains(id) && *sd >= SHOWS {
                        wrong.push(format!("{what}: frame {i} (source frame {id}) shows through, {sd:.0}"));
                    }
                    if *sd < SHOWS && !near.contains(id) {
                        wrong.push(format!("{what}: frame {i} (source frame {id}) blurred, outside the box"));
                    }
                }
                seen += 1;
            }
        }
    }
    println!("{seen} boxes, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// A box's edges a fraction of a millisecond from a frame's start. Finish: "Start at the
/// playhead" while a frame is shown near its end puts the box's start just before the next
/// frame's, so the frame on screen at the start is the one before (29.97 fps: frame 46 starts
/// 0.2 ms after the box, 0.33 ms in Matroska; 60 fps: frame 55, 0.3 ms after it, 0.63 ms in
/// Matroska); it's blurred, at 0.5x, 1x and 2x, from MP4 and Matroska. The timeline shows each
/// frame up to a millisecond early, plus its in point rounded to the source's time base, so a
/// frame starting 1-2 ms after the box's end shows on its last edit frame (23.976 fps Matroska
/// at 0.5x, in 1.67564: frame 45 at 1.877, 1.16 ms after the end); every edit frame from 5 to
/// 12 is blurred, at 0.5x, 1.5x and 3x from 23.976 fps, 3x from 29.97 and 1.5x from 60 fps
/// Matroska, with the in point at 12 places 7.31 ms apart, in one window and cut every 3rd
/// frame. No source frame more than one away from those shown inside is blurred.
#[test]
#[ignore]
fn blur_box_edges_near_a_frame_start_cover_the_frame_on_screen() {
    use crate::timeline::render::{self as tl, Quality};
    let mut wrong = Vec::new();
    let mut boxes = 0;
    for (name, rate, codec) in [
        ("f30.mkv", "30000/1001", &["-c:v", "ffv1"][..]),
        ("f30.mp4", "30000/1001", &["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]),
        ("f60.mkv", "60", &["-c:v", "ffv1"]),
        ("f60.mp4", "60", &["-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]),
    ] {
        let made = numbered(rate, 4);
        let mut make = vec!["-f", "lavfi", "-i", &made];
        make.extend(codec);
        let (film, clip) = film_with(name, &make);
        let src = frame_times(&clip);
        let fps = if rate == "60" { 60.0 } else { 30000.0 / 1001.0 };
        let at = 40.0 / fps;
        let (s, e) = if rate == "60" { (0.91637, 0.91637 + 0.31) } else { (at + 0.2, at + 0.51) };
        assert!(src.iter().any(|t| *t > s && *t < s + 0.001), "{name}: no frame starts just after {s}: {src:?}");
        // The source frames on screen at some moment while the box is, and one either side.
        let during: Vec<i64> = (0..src.len() - 1).filter(|k| src[*k] <= e && src[k + 1] > s).map(|k| k as i64).collect();
        let near = during[0] - 1..=during[during.len() - 1] + 1;
        for speed in [0.5, 1.0, 2.0] {
            let b = BlurBox { x: 0.6, y: 0.3, w: 0.25, h: 0.4, start: s, end: e, strength: 1.0 };
            let edits = Edits { start: Some(at), end: Some(at + 0.8), motion: Motion { speed, blur: vec![b], ..Default::default() }, ..Default::default() };
            let out = save(film.path(), &clip, &edits);
            let got = numbered_frames(&out);
            std::fs::remove_file(out).unwrap();
            let what = format!("Finish {name} {speed}x box {s:.5}-{e:.5}");
            let line: String = got.iter().map(|(id, sd)| format!("{id}{} ", if *sd < SHOWS { "*" } else { "" })).collect();
            println!("{what} (on screen during it: {during:?}; * blurred): {line}");
            for (i, (id, sd)) in got.iter().enumerate() {
                if during.contains(id) && *sd >= SHOWS {
                    wrong.push(format!("{what}: frame {i} (source frame {id}) shows through, {sd:.0}"));
                }
                if *sd < SHOWS && !near.contains(id) {
                    wrong.push(format!("{what}: frame {i} (source frame {id}) blurred, outside the box"));
                }
            }
            boxes += 1;
        }
    }
    let edit = |k: i64| k as f64 * 1001.0 / 30000.0;
    let (frames, n, m) = (20i64, 5i64, 12i64);
    for (name, rate, fps, speeds) in [
        ("t24.mkv", "24000/1001", 24000.0 / 1001.0, &[0.5, 1.5, 3.0][..]),
        ("t30.mkv", "30000/1001", 30000.0 / 1001.0, &[3.0]),
        ("t60.mkv", "60", 60.0, &[1.5]),
    ] {
        let made = numbered(rate, 5);
        let (film, _) = film_with(name, &["-f", "lavfi", "-i", &made, "-c:v", "ffv1"]);
        for &speed in speeds {
            for k in 0..12 {
                let src_in = 40.0 / fps + k as f64 * 0.00731;
                let b = serde_json::json!({ "x": 0.6, "y": 0.3, "w": 0.25, "h": 0.4, "start": src_in + edit(n) * speed, "end": src_in + edit(m) * speed, "strength": 1.0 });
                let t = one_clip_edit(&format!("assets/{name}"), src_in, edit(frames) * speed, speed, serde_json::json!({ "motion": { "blur": [b] } }));
                let every_third: Vec<i64> = (1..frames / 3 + 1).map(|j| 3 * j).filter(|j| *j < frames).collect();
                for cuts in [None, Some(&every_third[..])] {
                    let scratch = tempfile::tempdir().unwrap();
                    let rel = tl::render_cut(scratch.path(), &ff(), film.path(), &t, Quality::Final, finish::Format::H264, cuts, |_| {}).unwrap();
                    let got = numbered_frames(&film.path().join(&rel));
                    std::fs::remove_file(film.path().join(rel)).unwrap();
                    let what = format!("timeline {name} {speed}x in {src_in:.5}{}", if cuts.is_some() { " cut every 3rd frame" } else { "" });
                    assert_eq!(got.len() as i64, frames, "{what}");
                    let inside: Vec<i64> = got[n as usize..=m as usize].iter().map(|f| f.0).collect();
                    let near = inside.iter().min().unwrap() - 1..=inside.iter().max().unwrap() + 1;
                    let line: String = got.iter().map(|(id, sd)| format!("{id}{} ", if *sd < SHOWS { "*" } else { "" })).collect();
                    println!("{what} (box on frames {n}-{m}; * blurred): {line}");
                    for (i, (id, sd)) in got.iter().enumerate() {
                        let i = i as i64;
                        if (n..=m).contains(&i) && *sd >= SHOWS {
                            wrong.push(format!("{what}: frame {i} (source frame {id}) shows through, {sd:.0}"));
                        }
                        if *sd < SHOWS && !near.contains(id) {
                            wrong.push(format!("{what}: frame {i} (source frame {id}) blurred, outside the box"));
                        }
                    }
                    boxes += 1;
                }
            }
        }
    }
    println!("{boxes} boxes, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Smooth slow motion makes in-between frames, each mixed from the source frames either side of
/// its time, so one made between a box's last frame and the next, sharp one would show the
/// picture under the box at part strength. At 0.5x smooth in Finish, from 25 fps (MP4 and
/// Matroska) and from a 30 fps source with every 7th frame dropped, with the box at 12 places
/// across the source's frame grid: every frame of the save whose time is the box's is fully
/// blurred, and no frame more than two source frames outside it is blurred at all.
#[test]
#[ignore]
fn smooth_slow_motion_never_mixes_a_sharp_frame_into_a_blur_box() {
    let mut wrong = Vec::new();
    let mut boxes = 0;
    let made = numbered("25", 4);
    for name in ["s25.mp4", "s25.mkv", "phone.mp4"] {
        let (film, clip) = match name {
            "s25.mp4" => film_with(name, &["-f", "lavfi", "-i", &made, "-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]),
            "s25.mkv" => film_with(name, &["-f", "lavfi", "-i", &made, "-c:v", "ffv1"]),
            _ => phone_footage(name, false),
        };
        let frame = if name == "phone.mp4" { 2.0 / 30.0 } else { 1.0 / 25.0 };
        let from = 1.6;
        for k in 0..12 {
            let (s, e) = (1.8 + k as f64 * 0.0037, 2.11 + k as f64 * 0.0037);
            let b = BlurBox { x: 0.6, y: 0.3, w: 0.25, h: 0.4, start: s, end: e, strength: 1.0 };
            let edits = Edits { start: Some(from), end: Some(from + 0.8), motion: Motion { speed: 0.5, smooth: true, blur: vec![b], ..Default::default() }, ..Default::default() };
            let out = save(film.path(), &clip, &edits);
            let (got, times) = (numbered_frames(&out), frame_times(&out));
            assert_eq!(got.len(), times.len(), "{name}");
            let what = format!("{name} 0.5x smooth box {s:.4}-{e:.4}");
            let line: String = got.iter().zip(&times).filter(|(_, t)| from + *t * 0.5 > s - 0.15 && from + *t * 0.5 < e + 0.15).map(|((_, sd), t)| format!("{:.3}:{sd:.0} ", from + t * 0.5)).collect();
            println!("{what} (source time:contrast): {line}");
            for (i, ((_, sd), t)) in got.iter().zip(&times).enumerate() {
                let at = from + t * 0.5;
                if at >= s && at <= e && *sd >= SHOWS {
                    wrong.push(format!("{what}: frame {i} (source time {at:.4}) shows the picture under the box, {sd:.0}"));
                }
                if (at < s - 2.0 * frame || at > e + 2.0 * frame) && *sd < SHOWS {
                    wrong.push(format!("{what}: frame {i} (source time {at:.4}) blurred, outside the box"));
                }
            }
            boxes += 1;
        }
    }
    println!("{boxes} boxes, {} wrong", wrong.len());
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// How much of a red and green checker shows in each frame of a 320 x 180 picture, as stored
/// (see `numbered_frames`): its red pixels and its green ones. Blurred, the two mix to the same
/// level and neither is left; grey shows as neither.
fn face_pixels(file: &Path) -> Vec<(usize, usize)> {
    decode(file, &["-vf", "scale=320:180", "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "rgb24"])
        .as_chunks::<{ 320 * 180 * 3 }>()
        .0
        .iter()
        .map(|f| {
            let px = f.as_chunks::<3>().0;
            (px.iter().filter(|p| p[0] as i32 - p[1] as i32 > 90).count(), px.iter().filter(|p| p[1] as i32 - p[0] as i32 > 90).count())
        })
        .collect()
}

/// A box over a face on shaky footage, stabilized: the box goes on the frames the user drew it
/// over (the player shows them unstabilized), before vid.stab moves and zooms the picture, so
/// the face stays hidden on every frame showing a source frame on screen while the box is on,
/// in Finish and on the timeline, and shows more than a frame before and after it. The
/// footage: a 400 x 260 picture of grey blocks shaken up to 24 px each way and cropped to
/// 320 x 180, with every 7th frame dropped as phones do; the face, a red and green checker
/// right of centre, where the zoom that hides the shaken edges (about 1.36x) carries it out
/// from under the same box laid over the stabilized picture; the box covers the face wherever
/// the shake puts it. The box starts while a frame before a dropped one is on screen.
#[test]
#[ignore]
fn a_blur_box_keeps_the_face_hidden_on_a_stabilized_clip() {
    use crate::timeline::render::{self as tl, Quality};
    let bg = "60+mod(floor(X/28)*37+floor(Y/28)*91,131)";
    let face = "between(X,270,309)*between(Y,150,185)";
    let check = "mod(floor(X/4)+floor(Y/4),2)";
    let made = format!(
        "color=c=black:s=400x260:r=30:d=6,format=gbrp,geq=r='if({face},if({check},220,40),{bg})':g='if({face},if({check},40,220),{bg})':b='if({face},40,{bg})',crop=320:180:x='40+16*sin(n*0.9)+8*sin(n*2.3)':y='40+16*sin(n*1.1+1)+8*sin(n*2.9)',select='not(eq(mod(n,7),3))'"
    );
    let (film, clip) = film_with("shaky.mkv", &["-f", "lavfi", "-i", &made, "-fps_mode", "passthrough", "-c:v", "ffv1"]);
    let src = frame_times(&clip);
    assert_eq!(src.len(), 180 - 26, "shaky.mkv frames");
    // The source frame on screen at `t` (1 ms early allowed), by its place in `src`.
    let on_screen = |t: f64| src.iter().rposition(|s| *s <= t + 0.001).unwrap_or(0);
    // The face is at x 270-309, y 150-185 of the picture, and the crop's corner 16-64 px in,
    // so in the frames it is somewhere in x 206-294, y 86-170: the box covers that.
    let (x0, x1, y0, y1) = (202.0, 298.0, 82.0, 174.0);
    // From 1.51 s, while source frame 44 (from 1.467 s, before dropped 45) is on screen, to
    // 4.5 s, frame 135's start (before dropped 136).
    let (bs, be) = (1.51, 4.5);
    let (first, last) = (on_screen(bs), on_screen(be));
    assert!(src[first] < bs - 0.04 && (src[last] - be).abs() < 0.002, "the box's edges: {} and {}", src[first], src[last]);
    let b = BlurBox { x: x0 / 320.0, y: y0 / 180.0, w: (x1 - x0) / 320.0, h: (y1 - y0) / 180.0, start: bs, end: be, strength: 1.0 };
    let mut wrong = Vec::new();
    let mut judge = |what: &str, got: &[(usize, usize)], time: &dyn Fn(usize) -> f64| {
        let line: String = got.iter().enumerate().map(|(i, (r, g))| format!("{:.3}:{r}/{g} ", time(i))).collect();
        println!("{what} (source time:red/green pixels of the face; the box on source frames {:.3}-{:.3}): {line}", src[first], src[last]);
        for (i, (r, g)) in got.iter().enumerate() {
            let (at, j) = (time(i), on_screen(time(i)));
            if (first..=last).contains(&j) && *r + *g >= 8 {
                wrong.push(format!("{what}: frame {i} (source frame from {:.3}, on screen while the box is) shows the face, {r} red and {g} green pixels", src[j]));
            }
            if (j + 1 < first || j > last + 1) && !(*r >= 8 && *g >= 8) {
                wrong.push(format!("{what}: frame {i} (source time {at:.3}): no face, outside the box ({r}/{g})"));
            }
        }
    };
    let e = Edits { motion: Motion { stabilize: 1.0, blur: vec![b.clone()], ..Default::default() }, ..Default::default() };
    // Saved at 1x to MP4, the frames keep their own times, the dropped ones' gaps included.
    let out = save(film.path(), &clip, &e);
    let (got, times) = (face_pixels(&out), frame_times(&out));
    assert!(got.len() == times.len() && got.len() >= 150, "{} frames saved, {} times", got.len(), times.len());
    judge("Finish", &got, &|i| times[i]);
    let src_in = 0.5;
    let fx = serde_json::json!({ "motion": { "stabilize": 1.0, "blur": [{ "x": b.x, "y": b.y, "w": b.w, "h": b.h, "start": bs, "end": be, "strength": 1.0 }] } });
    let t = one_clip_edit("assets/shaky.mkv", src_in, 5.0, 1.0, fx);
    let rel = tl::render(&ff(), film.path(), &t, Quality::Final, finish::Format::H264, |_| {}).unwrap();
    let got = face_pixels(&film.path().join(&rel));
    assert!(got.len() >= 140, "{} frames rendered", got.len());
    judge("timeline", &got, &|k| src_in + k as f64 * 1001.0 / 30000.0);
    println!("{} wrong", wrong.len());
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// The frame times `motion::frame_times` reads from a file's packets, for blur boxes, are the
/// times the box's filter sees: on footage stored out of order (B-frames), with frames dropped
/// and starting 1.5 s in (an edit list), and on footage whose picture starts 0.4 s after its
/// sound. Every frame decoded after a seek as Finish's and the timeline's (each one's time from
/// `showinfo`, plus the seek) is in the listing, to a tenth of a millisecond, and the listing
/// has no other frame there.
#[test]
#[ignore]
fn blur_frame_times_are_the_times_the_filter_sees() {
    let made = numbered("30", 6);
    let (film, late) = film_with("late.mp4", &[
        "-f", "lavfi", "-i", &made, "-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono", "-t", "6",
        "-filter_complex", "[0:v]select='not(eq(mod(n,7),3))',setpts=PTS+0.4/TB[v]", "-map", "[v]", "-map", "1:a",
        "-fps_mode", "passthrough", "-c:v", "libx264", "-crf", "4", "-pix_fmt", "yuv444p", "-x264-params", "bframes=3:b-adapt=0:b-pyramid=normal", "-g", "30", "-c:a", "aac",
    ]);
    let (_keep, phone) = phone_footage("phone-b.mp4", true);
    let mut said = Vec::new();
    for clip in [&phone, &late] {
        let b = BlurBox { start: 2.0, end: 2.5, w: 0.2, h: 0.2, strength: 1.0, ..Default::default() };
        let listed = crate::effects::motion::frame_times(&ff(), clip, &[b]);
        assert!(!listed.is_empty(), "no frame times read from {}", clip.display());
        for seek in [1.5, 2.2, 2.75] {
            let out = Command::new(ff()).args(["-hide_banner", "-nostdin", "-ss", &format!("{seek}"), "-t", "1.2", "-i"]).arg(clip).args(["-map", "0:v:0", "-vf", "showinfo", "-f", "null", "-"]).stdin(Stdio::null()).output().unwrap();
            let text = String::from_utf8_lossy(&out.stderr);
            let decoded: Vec<f64> = text.split("pts_time:").skip(1).filter_map(|r| r.split_whitespace().next()?.parse::<f64>().ok()).map(|t| t + seek).collect();
            assert!(decoded.len() >= 25, "{} decoded from {seek} s: {text}", decoded.len());
            for d in &decoded {
                assert!(listed.iter().any(|x| (x - d).abs() < 1e-4), "{}: the frame decoded at {d:.5} s isn't in the listing {listed:?}", clip.display());
            }
            let (lo, hi) = (decoded[0], decoded[decoded.len() - 1]);
            for x in listed.iter().filter(|x| **x > lo + 1e-4 && **x < hi - 1e-4) {
                assert!(decoded.iter().any(|d| (x - d).abs() < 1e-4), "{}: the listing has {x:.5} s, which isn't decoded", clip.display());
            }
            said.push(format!("{} from {seek} s: {} frames decoded, {:.4}-{:.4} s, all in the listing", clip.file_name().unwrap().to_string_lossy(), decoded.len(), lo, hi));
        }
    }
    drop(film);
    println!("{}", said.join("\n"));
}

/// Finish's In is where the playhead stopped, mostly inside a frame. A save starts on the frame
/// on screen at In, and each later frame shows the frame on screen at that frame's start plus
/// its time x speed: from 25 and 60 fps MP4 and Matroska, and from 30 fps footage with every
/// 7th frame dropped, stored out of order (B-frames) and starting 1.5 s in (an edit list); In
/// at 12 places 7.31 ms apart from a frame's start; at 0.5x, 0.5x smooth, 1x and 2x. Each frame
/// is allowed the frame on screen a millisecond either side, and slower or faster, up to a
/// quarter of an output frame later (the speed change's own rounding, as on the timeline).
/// Smooth slow motion's in-between frames mix two, so only those on a source frame's start are
/// read. The save has no empty edit before its first frame.
#[test]
#[ignore]
fn finish_saves_start_on_the_frame_on_screen_at_in() {
    let mut wrong = Vec::new();
    let (mut saves, mut checked, mut off_raw) = (0, 0, 0);
    for name in ["s25.mp4", "s25.mkv", "s60.mp4", "s60.mkv", "phone-b.mp4"] {
        let made = numbered(if name.starts_with("s60") { "60" } else { "25" }, 4);
        let (film, clip) = match name {
            "phone-b.mp4" => phone_footage(name, true),
            _ if name.ends_with(".mp4") => film_with(name, &["-f", "lavfi", "-i", &made, "-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]),
            _ => film_with(name, &["-f", "lavfi", "-i", &made, "-c:v", "ffv1"]),
        };
        // When each source frame starts, from the file's start as Finish's In counts, and the
        // number it shows.
        let src = frame_times(&clip);
        let ids: Vec<i64> = if name == "phone-b.mp4" { (0..180).filter(|n| n % 7 != 3).collect() } else { (0..src.len() as i64).collect() };
        assert_eq!(ids.len(), src.len(), "{name}");
        let on = |t: f64| src.iter().rposition(|s| *s <= t).unwrap_or(0);
        let shown = |lo: f64, hi: f64| -> Vec<i64> { (on(lo - 0.001)..=on(hi + 0.001)).map(|j| ids[j]).collect() };
        let in0 = if name == "phone-b.mp4" { 43.0 / 30.0 } else { 1.2 };
        assert!(src.iter().any(|s| (s - in0).abs() < 1e-4), "{name}: no frame starts at {in0}");
        for (speed, smooth) in [(0.5, false), (0.5, true), (1.0, false), (2.0, false)] {
            for k in 0..12 {
                let at = in0 + k as f64 * 0.00731;
                let edits = Edits { start: Some(at), end: Some(at + 0.8), motion: Motion { speed, smooth, ..Default::default() }, ..Default::default() };
                let out = save(film.path(), &clip, &edits);
                let (got, times) = (numbered_frames(&out), frame_times(&out));
                // Where the file says it starts: after an empty edit, a player that keeps it shows
                // nothing first, then every frame late.
                let said = String::from_utf8_lossy(&Command::new(ff()).arg("-hide_banner").arg("-i").arg(&out).stdin(Stdio::null()).output().unwrap().stderr).into_owned();
                let lead: f64 = said.split("start: ").nth(1).and_then(|r| r.split(',').next()?.trim().parse().ok()).unwrap_or(f64::NAN);
                std::fs::remove_file(&out).unwrap();
                saves += 1;
                let what = format!("{name} {speed}x{} In {at:.5}", if smooth { " smooth" } else { "" });
                assert!(got.len() == times.len() && got.len() >= 8, "{what}: {} frames, {} times", got.len(), times.len());
                let line: String = got.iter().map(|(id, _)| format!("{id} ")).collect();
                println!("{what} (on screen at In: {}): {line}", ids[on(at)]);
                if lead.is_nan() || lead.abs() >= 0.001 {
                    wrong.push(format!("{what}: the save starts {lead:.4} s in (an empty edit before its first frame)"));
                }
                if !shown(at, at).contains(&got[0].0) {
                    wrong.push(format!("{what}: starts on source frame {}, not {} (on screen at In)", got[0].0, ids[on(at)]));
                }
                // From the start of the frame on screen at In (half a millisecond after it counts).
                let from = src[on(at + 0.0005)];
                let step = (times[times.len() - 1] - times[0]) / (times.len() - 1) as f64;
                let late = if (speed - 1.0).abs() < 1e-9 || smooth { 0.0 } else { 0.25 * step * speed };
                for (i, ((id, _), t)) in got.iter().zip(&times).enumerate().skip(1) {
                    let lo = from + (t - times[0]) * speed;
                    if smooth && (src[on(lo + 0.001)] - lo).abs() > 0.001 {
                        continue;
                    }
                    checked += 1;
                    if !shown(lo, lo + late).contains(id) {
                        wrong.push(format!("{what}: frame {i} shows source frame {id}, not {:?} (on screen at {lo:.4} s)", shown(lo, lo + late)));
                    }
                    // Against the playhead's own In, for the record (not checked): slower or
                    // faster than 1x, the frames' rhythm starts at the frame's start instead.
                    let raw = at + (t - times[0]) * speed;
                    if !shown(raw, raw + late).contains(id) {
                        off_raw += 1;
                    }
                }
            }
        }
        drop(film);
    }
    println!("{saves} saves, {checked} later frames checked, {} wrong; {off_raw} frames differ from the playhead's own In + time x speed", wrong.len());
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

/// Finish with In inside the source's first frame (0.02 s into a 25 fps clip, whose first frame
/// lasts to 0.04 s) and nothing else changed. The save puts In back on that frame's start, 0, so
/// there is nothing to trim: it is refused, saying In is already on the first frame, not "trim
/// it" (the user just did). Nothing touched at all is refused as before. In just past the first
/// frame (0.05 s) saves from frame 1; In inside the first frame with Out earlier saves from frame 0.
#[test]
#[ignore]
fn an_in_inside_the_first_frame_is_refused_in_its_own_words() {
    let made = numbered("25", 2);
    let (film, clip) = film_with("s25.mp4", &["-f", "lavfi", "-i", &made, "-c:v", "libx264", "-qp", "0", "-pix_fmt", "yuv444p"]);
    let src = frame_times(&clip);
    assert!(src[0].abs() < 1e-6 && (src[1] - 0.04).abs() < 1e-4, "the source's frames start at {:?}", &src[..2]);
    let refused = |e: Edits| finish::render(&ff(), film.path(), &clip, &e, |_| {}).unwrap_err().to_string();
    let said = refused(Edits { start: Some(0.02), ..Default::default() });
    println!("  In at 0.02 s: {said}");
    assert!(said.starts_with("Nothing has changed yet: In is already on the first frame (0.02 s is still inside it)."), "{said}");
    assert!(!said.contains("trim it"), "{said}");
    let untouched = refused(Edits::default());
    println!("  nothing touched: {untouched}");
    assert!(untouched.starts_with("Nothing has changed yet: trim it,"), "{untouched}");
    let later = numbered_frames(&save(film.path(), &clip, &Edits { start: Some(0.05), ..Default::default() }));
    assert_eq!((later[0].0, later.len()), (1, 49), "In at 0.05 s");
    let first = numbered_frames(&save(film.path(), &clip, &Edits { start: Some(0.02), end: Some(1.0), ..Default::default() }));
    assert_eq!((first[0].0, first.len()), (0, 25), "In at 0.02 s, Out at 1 s");
}

/// A stabilized save from an In inside a frame starts on that frame, and its stabilize
/// measurement reads the same frames as the save, so each frame gets its own move. The
/// footage: the shaky camera on a still scene of `shaky_source` (which vid.stab follows), 30
/// fps, with each frame's number in its colour (the same all over, so moving and zooming it
/// can't change it). Saved 2 s at 1x from three places in frame 30 (on its start, 14.6 ms and
/// 29.2 ms in), stabilized and not: both show frame 30 first, then 31, 32, ...; and the
/// stabilized save moves less than half as much from frame to frame. A move measured on one
/// frame and put on the next leaves it shakier than not stabilizing at all.
#[test]
#[ignore]
fn a_stabilized_save_from_inside_a_frame_starts_on_it() {
    let made = "testsrc2=s=640x360:r=30,trim=end_frame=1,loop=loop=119:size=1,setpts=N/30/TB,format=yuv444p,\
        geq=lum='lum(X,Y)':cb='40+mod(N,16)*11':cr='40+floor(N/16)*11',\
        crop=w=560:h=300:x='40+22*sin(n*2.1)+9*sin(n*5.3)':y='30+16*sin(n*1.7)+6*sin(n*4.1)'";
    let (film, clip) = film_with("shaky-n.mkv", &["-f", "lavfi", "-i", made, "-c:v", "ffv1"]);
    let (w, h) = (280usize, 150usize);
    // Each frame's number, from its colour, every frame as stored.
    let numbers = |file: &Path| -> Vec<i64> {
        decode(file, &["-vf", &format!("scale={w}:{h}"), "-fps_mode", "passthrough", "-f", "rawvideo", "-pix_fmt", "yuv444p"])
            .chunks_exact(w * h * 3)
            .map(|f| {
                let mean = |p: &[u8]| (40..110).flat_map(|r| (60..220).map(move |c| p[r * w + c] as f64)).sum::<f64>() / (70.0 * 160.0);
                ((mean(&f[w * h..2 * w * h]) - 40.0) / 11.0).round() as i64 + 16 * ((mean(&f[2 * w * h..]) - 40.0) / 11.0).round() as i64
            })
            .collect()
    };
    let own = numbers(&clip);
    assert!(own.len() == 120 && own.iter().enumerate().all(|(n, id)| *id == n as i64), "the footage's own numbers: {own:?}");
    let mut wrong = Vec::new();
    for off in [0.0, 0.0146, 0.0292] {
        // Frame 30 is on screen from 1.0 s to 1.0333 s.
        let at = 1.0 + off;
        let saved = |stabilize: f64| save(film.path(), &clip, &Edits { start: Some(at), end: Some(at + 2.0), motion: Motion { stabilize, ..Default::default() }, ..Default::default() });
        let (plain, steady) = (saved(0.0), saved(1.0));
        for (what, file) in [("unstabilized", &plain), ("stabilized", &steady)] {
            let ids = numbers(file);
            println!("In {at:.4}, {what}: frames {ids:?}");
            if ids.len() < 58 {
                wrong.push(format!("In {at:.4}, {what}: {} frames saved", ids.len()));
            }
            for (k, id) in ids.iter().enumerate().filter(|(k, id)| **id != 30 + *k as i64) {
                wrong.push(format!("In {at:.4}, {what}: frame {k} shows source frame {id}, not {}", 30 + k));
            }
        }
        let (shaky, still) = (motion(&grey_frames(&plain, w, h), w, h), motion(&grey_frames(&steady, w, h), w, h));
        println!("In {at:.4}: frame-to-frame motion {shaky:.2} -> {still:.2} stabilized ({:.0}% less)", 100.0 * (1.0 - still / shaky));
        if still >= shaky * 0.5 {
            wrong.push(format!("In {at:.4}: stabilizing left {still:.2} of {shaky:.2} frame-to-frame motion"));
        }
    }
    assert!(wrong.is_empty(), "{} wrong: {wrong:#?}", wrong.len());
}

#[test]
#[ignore]
fn the_graphics_card_encodes_when_it_can() {
    let ok = crate::effects::gpu::works(&ff(), "h264_nvenc");
    println!("h264_nvenc works here: {ok}; hevc_nvenc: {}", crate::effects::gpu::works(&ff(), "hevc_nvenc"));
    if !ok {
        println!("no NVENC on this PC: the processor encodes, which every other test covers");
        return;
    }
    let (film, clip) = film_with("hd.mp4", &["-f", "lavfi", "-i", "testsrc2=s=1920x1080:r=30:d=8", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "18", "-pix_fmt", "yuv420p"]);
    let e = Edits { exposure: 0.2, ..Default::default() };
    let t = std::time::Instant::now();
    let cpu = save(film.path(), &clip, &e);
    let cpu_s = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    let gpu = save(film.path(), &clip, &Edits { gpu: true, ..e.clone() });
    let gpu_s = t.elapsed().as_secs_f64();
    let said = |f: &Path| String::from_utf8_lossy(&Command::new(ff()).arg("-hide_banner").arg("-i").arg(f).output().unwrap().stderr).to_string();
    println!("8 s of 1080p: processor {cpu_s:.1}s, graphics card {gpu_s:.1}s");
    assert!(said(&gpu).contains("h264_nvenc") && !said(&cpu).contains("nvenc"));
    let p = finish::probe(&ff(), &gpu).unwrap();
    assert!(p.vcodec.as_deref() == Some("h264") && (p.seconds - 8.0).abs() < 0.1);
    // A 10-bit 4:2:2 clip stays on the processor, with its depth and chroma.
    let (film2, deep) = film_with("deep.mov", &["-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=1", "-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"]);
    let out = save(film2.path(), &deep, &Edits { exposure: 0.1, gpu: true, ..Default::default() });
    let p = finish::probe(&ff(), &out).unwrap();
    assert_eq!(p.pix_fmt.as_deref(), Some("yuv422p10le"));
    assert!(!said(&out).contains("nvenc"));
}

/// The graphics card's H.264 encoder takes frames up to 4096 px wide and tall (NVENC's limit).
/// A save or a preview copy of a bigger frame fails there, really, and is made again on the
/// processor without a word: the same length, codec, pixel format and size as one made on the
/// processor from the start.
#[test]
#[ignore]
fn what_the_card_refuses_is_made_on_the_processor() {
    if !crate::effects::gpu::works(&ff(), "h264_nvenc") {
        println!("no NVENC on this PC: there is no card to fall back from");
        return;
    }
    let said = |f: &Path| String::from_utf8_lossy(&Command::new(ff()).arg("-hide_banner").arg("-i").arg(f).output().unwrap().stderr).to_string();
    // Why the encoder stopped, in its own words where it gave them, else ffmpeg's last line.
    let last = |o: &std::process::Output| {
        let text = String::from_utf8_lossy(&o.stderr).to_string();
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let own = |l: &&&str| l.contains("nvenc @") || (l.contains("nvenc") && (l.contains("Invalid") || l.contains("rror")));
        lines.iter().find(own).or(lines.last()).copied().unwrap_or("").to_owned()
    };

    // A save: a panorama 4352 px wide, with sound, saved with "Save faster on the graphics card".
    let (film, clip) = film_with("pano.mp4", &[
        "-f", "lavfi", "-i", "testsrc2=s=4352x256:r=30:d=3", "-f", "lavfi", "-i", "sine=f=440:d=3:sample_rate=48000",
        "-c:v", "libx264", "-preset", "ultrafast", "-crf", "18", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
    ]);
    let e = Edits { exposure: 0.2, gpu: true, ..Default::default() };
    let p = finish::probe(&ff(), &clip).unwrap();
    // The save is set for the card...
    let mut set = e.clone();
    finish::prepare(&ff(), film.path(), &clip, &p, &mut set, |_| {}).unwrap();
    assert!(set.ready.nvenc, "the graphics card should have been chosen");
    let args = finish::arguments(&clip, &film.path().join("tried.mp4"), &set, &p, &[]).unwrap();
    assert!(args.iter().any(|a| a == "h264_nvenc"), "{args:?}");
    // ...and the card refuses it.
    let tried = Command::new(ff()).args(&args).stdin(Stdio::null()).output().unwrap();
    println!("the card on the 4352x256 save: {}", last(&tried));
    assert!(!tried.status.success(), "the card made a 4352 px wide frame after all");
    // Saving it anyway works, on the processor, and matches a save made there from the start.
    let fell = save(film.path(), &clip, &e);
    let cpu = save(film.path(), &clip, &Edits { gpu: false, ..e.clone() });
    let (a, b) = (finish::probe(&ff(), &fell).unwrap(), finish::probe(&ff(), &cpu).unwrap());
    let (sa, sb) = ((rgb_at(&fell, 1.0).1, rgb_at(&fell, 1.0).2), (rgb_at(&cpu, 1.0).1, rgb_at(&cpu, 1.0).2));
    println!(
        "saved after the card refused: {:.2}s {:?} {:?} {:?} {}x{} (encoded by {}); on the processor from the start: {:.2}s {:?} {:?} {:?} {}x{}",
        a.seconds, a.vcodec, a.pix_fmt, a.acodec, sa.0, sa.1, if said(&fell).contains("nvenc") { "the graphics card" } else { "the processor" },
        b.seconds, b.vcodec, b.pix_fmt, b.acodec, sb.0, sb.1
    );
    assert!(!said(&fell).contains("nvenc") && said(&fell).contains("libx264"), "{}", said(&fell));
    assert_eq!(fell.extension(), cpu.extension());
    assert_eq!((&a.vcodec, &a.pix_fmt, &a.acodec, sa), (&b.vcodec, &b.pix_fmt, &b.acodec, sb));
    assert!((a.seconds - b.seconds).abs() < 0.05 && (a.seconds - 3.0).abs() < 0.1, "{} vs {}", a.seconds, b.seconds);
    assert_eq!(sa, (4352, 256));

    // A preview copy: a ProRes clip 4352 px tall (scaled to at most 1920 px wide, so still too tall).
    let (film2, tall) = film_with("tall.mov", &["-f", "lavfi", "-i", "testsrc2=s=256x4352:r=30:d=2", "-c:v", "prores_ks", "-profile:v", "0", "-pix_fmt", "yuv422p10le"]);
    let tried = Command::new(ff()).args(crate::playable::arguments_on(&tall, &film2.path().join("tried.mp4"), false, None, true)).stdin(Stdio::null()).output().unwrap();
    println!("the card on the 256x4352 preview: {}", last(&tried));
    assert!(!tried.status.success(), "the card made a 4352 px tall frame after all");
    let shown = crate::playable::for_player(Some(&ff()), film2.path(), &tall, |_| {}).unwrap();
    let (src, pv) = (finish::probe(&ff(), &tall).unwrap(), finish::probe(&ff(), &shown).unwrap());
    let size = (rgb_at(&shown, 1.0).1, rgb_at(&shown, 1.0).2);
    println!(
        "preview after the card refused: {} {:.2}s (the clip {:.2}s) {:?} {:?} {}x{} (encoded by {})",
        shown.file_name().unwrap().to_string_lossy(), pv.seconds, src.seconds, pv.vcodec, pv.pix_fmt, size.0, size.1,
        if said(&shown).contains("nvenc") { "the graphics card" } else { "the processor" }
    );
    assert!(shown != tall && crate::playable::playable("mp4", &pv) && !said(&shown).contains("nvenc"));
    assert!((pv.seconds - src.seconds).abs() < 0.05 && size == (256, 4352));
}

#[test]
#[ignore]
fn stems_come_out_of_the_timeline_lined_up() {
    let film = tempfile::tempdir().unwrap();
    let f = film.path();
    std::fs::create_dir_all(f.join("assets")).unwrap();
    std::fs::create_dir_all(f.join("edit")).unwrap();
    let a = f.join("assets/voice.wav").to_string_lossy().into_owned();
    let m = f.join("assets/song.wav").to_string_lossy().into_owned();
    let v = f.join("assets/A.mp4").to_string_lossy().into_owned();
    ffmpeg(&["-f", "lavfi", "-i", "sine=f=300:sample_rate=48000:d=5", &a]);
    ffmpeg(&["-f", "lavfi", "-i", "sine=f=1200:sample_rate=48000:d=10", &m]);
    ffmpeg(&["-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=8", "-c:v", "libx264", &v]);
    let timeline = serde_json::json!({
        "version": 1, "fps": 30, "width": 320, "height": 240, "sample_rate": 48000,
        "tracks": [
            { "id": "V1", "kind": "video", "name": "V1", "items": [ { "id": "v", "kind": "clip", "source": "assets/A.mp4", "in": 0, "out": 8, "at": 0, "speed": 1 } ] },
            { "id": "A1", "kind": "audio", "name": "Dialogue", "items": [ { "id": "d", "kind": "clip", "source": "assets/voice.wav", "in": 1, "out": 4, "at": 2, "speed": 1, "volume_db": 0, "effects": { "audio": { "highpass": 80 } } } ] },
            { "id": "A2", "kind": "audio", "name": "Music", "items": [ { "id": "m", "kind": "clip", "source": "assets/song.wav", "in": 0, "out": 8, "at": 0, "speed": 1, "volume_db": -6 } ] }
        ]
    });
    std::fs::write(f.join("edit/timeline.json"), serde_json::to_string_pretty(&timeline).unwrap()).unwrap();
    let mut heard = vec![];
    let written = crate::effects::stems::export(&ff(), f, |s| heard.push(s.to_owned())).unwrap();
    println!("stems: {written:?}");
    assert_eq!(written, ["out/stems/dialogue.wav", "out/stems/music.wav"]);
    assert_eq!(heard, ["dialogue", "music"]);
    let d = samples(&f.join(&written[0]), None);
    let mu = samples(&f.join(&written[1]), None);
    println!("dialogue {:.2}s, music {:.2}s; dialogue before 2 s {:.1} dB, from 2.5 to 4.5 s {:.1} dB at {:.0} Hz; music at {:.0} Hz, {:.1} dB", d.len() as f64 / 48e3, mu.len() as f64 / 48e3, rms_db(&d[..96_000]), rms_db(&d[120_000..216_000]), zero_crossings_hz(&d[120_000..216_000]), zero_crossings_hz(&mu[48_000..96_000]), rms_db(&mu[48_000..96_000]));
    // Both the edit's length (8 s), so they line up; the voice only from its place at 2 s, for 3 s.
    assert!((d.len() as f64 / 48e3 - 8.0).abs() < 0.02 && (mu.len() as f64 / 48e3 - 8.0).abs() < 0.02);
    let voice = rms_db(&samples(Path::new(&a), None)[48_000..192_000]);
    assert!(rms_db(&d[..90_000]) < -80.0 && (rms_db(&d[120_000..216_000]) - voice).abs() < 0.5 && rms_db(&d[260_000..]) < -80.0, "the voice at {voice:.1} dB in its source");
    assert!((zero_crossings_hz(&d[120_000..216_000]) - 300.0).abs() < 6.0);
    assert!((zero_crossings_hz(&mu[48_000..96_000]) - 1200.0).abs() < 12.0);
    // The music's -6 dB: a full-scale-0.125 sine (-21 dBFS RMS) at -27.
    assert!((rms_db(&mu[48_000..96_000]) - (rms_db(&samples(Path::new(&m), None)[48_000..96_000]) - 6.0)).abs() < 0.5);
    // A second export goes beside the first.
    assert_eq!(crate::effects::stems::export(&ff(), f, |_| {}).unwrap()[0], "out/stems-2/dialogue.wav");
}

#[test]
#[ignore]
fn previews_are_made_in_the_background_after_indexing() {
    // A ProRes clip doesn't play in the WebView, so it needs a preview copy.
    let (film, clip) = film_with("A cam.mov", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=3", "-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"]);
    let index = serde_json::json!({"version":1,"assets":[{"file":"assets/A cam.mov","kind":"video"}]});
    let files = crate::playable::videos_in_index(film.path(), &index);
    let t = std::time::Instant::now();
    let ready = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let r = ready.clone();
    let worker = crate::playable::warm(ff(), film.path().to_path_buf(), files.clone(), move |f| r.lock().unwrap().push(f.to_path_buf())).unwrap();
    // Asking again while it works queues nothing twice.
    assert!(crate::playable::warm(ff(), film.path().to_path_buf(), files, |_| {}).is_none());
    worker.join().unwrap();
    println!("background preview made in {:.1}s for {:?}", t.elapsed().as_secs_f64(), ready.lock().unwrap());
    assert_eq!(*ready.lock().unwrap(), std::slice::from_ref(&clip));
    // Playing it now is the copy, at once, made by nobody.
    let t = std::time::Instant::now();
    let shown = crate::playable::for_player(Some(&ff()), film.path(), &clip, |_| panic!("made at first play")).unwrap();
    let p = finish::probe(&ff(), &shown).unwrap();
    let said = String::from_utf8_lossy(&Command::new(ff()).arg("-hide_banner").arg("-i").arg(&shown).output().unwrap().stderr).to_string();
    println!("first play {:.0} ms: {} ({:?} {:?}, encoded by {})", t.elapsed().as_secs_f64() * 1000.0, shown.file_name().unwrap().to_string_lossy(), p.vcodec, p.pix_fmt, if said.contains("nvenc") { "the graphics card" } else { "the processor" });
    assert!(shown != clip && crate::playable::playable("mp4", &p) && t.elapsed().as_millis() < 1500);
}

/// A timeline clip gets what a Finish save gets: its LUT, its noise reduction (with the floor
/// measured by `finish::prepare`) and vid.stab's stabilizing (measured once per clip).
#[test]
#[ignore]
fn a_timeline_clip_gets_its_lut_cleanup_and_stabilizing() {
    use crate::timeline::{self, render::{self as tl, Quality}};
    // A shaky camera on a still scene, with speech-like sound: a 1 kHz tone for half of each
    // second, and white noise at about -36 dBFS under all of it.
    let (film, _) = film_with("shaky.mov", &[
        "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30,trim=end_frame=1,loop=loop=179:size=1,setpts=N/30/TB",
        "-f", "lavfi", "-i", "aevalsrc=exprs='0.5*sin(2*PI*1000*t)*gt(mod(t\\,1)\\,0.5)':s=48000:d=6",
        "-f", "lavfi", "-i", "anoisesrc=c=white:a=0.03:r=48000:d=6:seed=7",
        "-filter_complex", "[0:v]crop=w=560:h=300:x='40+22*sin(n*2.1)+9*sin(n*5.3)':y='30+16*sin(n*1.7)+6*sin(n*4.1)'[v];[1:a][2:a]amix=inputs=2:normalize=0[a]",
        "-map", "[v]", "-map", "[a]", "-c:v", "libx264", "-crf", "12", "-pix_fmt", "yuv420p", "-c:a", "pcm_s16le", "-ar", "48000",
    ]);
    let mut cube = String::from("TITLE \"Invert\"\nLUT_3D_SIZE 2\n");
    for b in 0..2 {
        for g in 0..2 {
            for r in 0..2 {
                cube.push_str(&format!("{} {} {}\n", 1 - r, 1 - g, 1 - b));
            }
        }
    }
    std::fs::write(film.path().join("assets/Invert.cube"), cube).unwrap();

    // 1.0 to 5.0 s of it at the start of the edit, its sound linked on A1.
    let edit = |video: serde_json::Value, sound: serde_json::Value| {
        let clip = |id: &str, link: &str, effects: serde_json::Value| serde_json::json!({
            "id": id, "kind": "clip", "source": "assets/shaky.mov", "in": 1.0, "out": 5.0, "at": 0.0, "speed": 1.0,
            "volume_db": 0, "muted": false, "link": link, "transition_in": null, "effects": effects,
        });
        let t = serde_json::json!({
            "version": 1, "fps": 30, "width": 560, "height": 300, "sample_rate": 48000,
            "tracks": [
                { "id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "items": [clip("v", "a", video)] },
                { "id": "A1", "kind": "audio", "name": "A1", "muted": false, "locked": false, "items": [clip("a", "v", sound)] },
            ],
            "markers": [],
        });
        timeline::parse(serde_json::to_vec(&t).unwrap().as_slice()).unwrap()
    };
    let render = |t: &timeline::Timeline| {
        let started = std::time::Instant::now();
        let rel = tl::render(&ff(), film.path(), t, Quality::Final, finish::Format::H264, |_| {}).unwrap();
        println!("  rendered {rel} in {:.1}s", started.elapsed().as_secs_f64());
        film.path().join(rel)
    };
    let plain = render(&edit(serde_json::json!({}), serde_json::json!({})));
    // Stabilizing zooms in (vid.stab's optzoom, about a fifth here), so the LUT is checked
    // against the same edit stabilized without it.
    let steady = render(&edit(serde_json::json!({ "motion": { "stabilize": 1.0 } }), serde_json::json!({})));
    let fx = render(&edit(
        serde_json::json!({ "color": { "lut": "assets/Invert.cube" }, "motion": { "stabilize": 1.0 } }),
        serde_json::json!({ "audio": { "cleanup": 0.8 } }),
    ));
    let (p, q) = (finish::probe(&ff(), &plain).unwrap(), finish::probe(&ff(), &fx).unwrap());
    assert!((p.seconds - 4.0).abs() < 0.05 && (q.seconds - 4.0).abs() < 0.05, "{} {}", p.seconds, q.seconds);

    // The LUT: the middle of the picture is the plain render's colour inverted.
    let mean = |f: &Path| {
        let (px, w, h) = rgb_at(f, 2.0);
        let mut s = [0f64; 3];
        let mut n = 0.0;
        for y in h * 2 / 5..h * 3 / 5 {
            for x in w * 2 / 5..w * 3 / 5 {
                for c in 0..3 {
                    s[c] += px[(y * w + x) * 3 + c] as f64;
                }
                n += 1.0;
            }
        }
        s.map(|v| v / n)
    };
    let (a, b) = (mean(&steady), mean(&fx));
    println!("LUT: middle of the picture {a:.0?} stabilized, {b:.0?} stabilized with the LUT (inverted: {:.0?})", a.map(|v| 255.0 - v));
    // The middle's mean, not single pixels: the picture went through 4:2:0 and back.
    assert!((0..3).all(|c| (b[c] - (255.0 - a[c])).abs() < 16.0), "{a:?} -> {b:?}");

    // Stabilizing: vid.stab, measured in prepare, takes out most of the shake.
    let (w, h) = (280, 150);
    let (shaky, steady) = (motion(&grey_frames(&plain, w, h), w, h), motion(&grey_frames(&fx, w, h), w, h));
    let trf: Vec<_> = std::fs::read_dir(film.path().join("work/.stabilize")).map(|d| d.flatten().map(|f| f.file_name()).collect()).unwrap_or_default();
    println!("stabilizing: frame-to-frame motion {shaky:.2} -> {steady:.2} ({:.0}% less); measured into {trf:?}", 100.0 * (1.0 - steady / shaky));
    assert!(!trf.is_empty(), "no vid.stab measurement: the timeline didn't call prepare (or fell back to deshake)");
    assert!(steady < shaky * 0.5, "{shaky:.2} -> {steady:.2}");

    // Noise reduction: the pauses (0.1-0.4 s of each second) drop, the tone (0.6-0.9 s) stays.
    // The edit starts at source 1.0 s, so its seconds line up with the source's.
    let parts = |f: &Path| {
        let s = samples(f, None);
        let (mut quiet, mut tone) = (vec![], vec![]);
        for sec in 1..4 {
            let at = |t: f64| (t * 48000.0) as usize;
            quiet.extend_from_slice(&s[at(sec as f64 + 0.1)..at(sec as f64 + 0.4)]);
            tone.extend_from_slice(&s[at(sec as f64 + 0.6)..at(sec as f64 + 0.9)]);
        }
        (rms_db(&quiet), rms_db(&tone))
    };
    let ((q0, t0), (q1, t1)) = (parts(&plain), parts(&fx));
    println!("noise in the pauses {q0:.1} -> {q1:.1} dB ({:.1} dB lower); the tone {t0:.1} -> {t1:.1} dB", q0 - q1);
    assert!(q0 - q1 > 10.0, "noise fell only {:.1} dB: was the floor measured (prepare)?", q0 - q1);
    assert!((t0 - t1).abs() < 1.5, "the tone moved: {t0:.1} -> {t1:.1}");
}

/// The edit's renders and the graphics card (docs/TIMELINE.md section 3): a preview on the card
/// whenever it works; a final only when asked, and only for 4:2:0: H.264 from an 8-bit picture,
/// or HEVC as NVENC's Main 10. 10-bit H.264 and the masters stay on the processor. x264 and x265
/// sign the streams they write and NVENC doesn't, so the signature says which made it.
#[test]
#[ignore]
fn the_edit_renders_on_the_card_as_asked() {
    use crate::timeline::{self, render::{self as tl, Quality}};
    use finish::Format;
    let ff = ff();
    if !crate::effects::gpu::works(&ff, "h264_nvenc") || !crate::effects::gpu::works(&ff, "hevc_nvenc") {
        println!("no NVENC with this ffmpeg on this PC: nothing to check");
        return;
    }
    let (film, _) = film_with("a.mp4", &[
        "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=2",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
    ]);
    // A 10-bit 4:2:2 camera file beside it.
    let ten_file = film.path().join("assets").join("ten.mov").to_string_lossy().into_owned();
    ffmpeg(&[
        "-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=2",
        "-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le", "-c:a", "pcm_s16le", "-shortest", &ten_file,
    ]);
    let edit = |source: &str| {
        let t = serde_json::json!({
            "version": 1, "fps": 30, "width": 320, "height": 180, "sample_rate": 48000,
            "tracks": [{ "id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "items": [{
                "id": "v", "kind": "clip", "source": source, "in": 0.0, "out": 2.0, "at": 0.0, "speed": 1.0,
                "volume_db": 0, "muted": false, "link": null, "transition_in": null, "effects": {},
            }] }],
            "markers": [],
        });
        timeline::parse(serde_json::to_vec(&t).unwrap().as_slice()).unwrap()
    };
    let (t, ten) = (edit("assets/a.mp4"), edit("assets/ten.mov"));
    let run = |t: &timeline::Timeline, q, f, gpu| tl::render_on(&ff, film.path(), t, q, f, gpu, |_| {}).unwrap();
    let preview = run(&t, Quality::Preview, Format::H264, false);
    let cpu = run(&t, Quality::Final, Format::H264, false);
    let card = run(&t, Quality::Final, Format::H264, true);
    let hevc_cpu = run(&t, Quality::Final, Format::Hevc10, false);
    let hevc_card = run(&t, Quality::Final, Format::Hevc10, true);
    let ten_h264 = run(&ten, Quality::Final, Format::H264, true);
    let prores = run(&t, Quality::Final, Format::ProresHq, true);
    let signed = |rel: &str, by: &str| std::fs::read(film.path().join(rel)).unwrap().windows(by.len()).any(|w| w == by.as_bytes());
    // The picture stream as ffmpeg describes it: codec (profile), pixel format, size...
    let video = |rel: &str| {
        let out = Command::new(&ff).args(["-hide_banner", "-nostdin", "-i"]).arg(film.path().join(rel)).stdin(Stdio::null()).output().unwrap();
        let text = String::from_utf8_lossy(&out.stderr).into_owned();
        text.lines().find_map(|l| l.split_once("Video: ").map(|(_, v)| v.trim().to_owned())).unwrap_or_default()
    };
    for rel in [&preview, &cpu, &card, &hevc_cpu, &hevc_card, &ten_h264, &prores] {
        let p = finish::probe(&ff, &film.path().join(rel)).unwrap();
        let v = video(rel);
        println!("{rel}: {:.2} s, {}, signed by x264 {}, by x265 {}", p.seconds, v.split(", ").take(2).collect::<Vec<_>>().join(", "), signed(rel, "x264 - core"), signed(rel, "x265 (build"));
        assert!((p.seconds - 2.0).abs() < 0.05, "{rel}: {} s", p.seconds);
    }
    assert!(!signed(&preview, "x264 - core"), "the preview wasn't made on the card");
    assert!(signed(&cpu, "x264 - core"), "a final without Use the graphics card left the processor");
    assert!(!signed(&card, "x264 - core") && video(&card).starts_with("h264 "), "a final with Use the graphics card wasn't made on the card: {}", video(&card));
    // HEVC: the processor's x265 unticked; ticked, NVENC's Main 10 in 10-bit 4:2:0.
    assert!(signed(&hevc_cpu, "x265 (build") && video(&hevc_cpu).starts_with("hevc (Main 10)"), "unticked HEVC: {}", video(&hevc_cpu));
    let v = video(&hevc_card);
    assert!(!signed(&hevc_card, "x265 (build") && v.starts_with("hevc (Main 10)") && v.contains("yuv420p10le"), "ticked HEVC wasn't NVENC Main 10 4:2:0: {v}");
    // 10-bit H.264 and a 4:2:2 master stay on the processor even when ticked.
    let v = video(&ten_h264);
    assert!(signed(&ten_h264, "x264 - core") && v.contains("yuv420p10le"), "10-bit H.264 left the processor: {v}");
    let v = video(&prores);
    assert!(v.starts_with("prores") && v.contains("yuv422p10le"), "the ProRes master: {v}");
}

/// A shaky camera on a still scene at `rate` ("30" or "30000/1001"), 6 seconds, with sound.
fn shaky_source(rate: &str) -> Vec<String> {
    let still = format!("testsrc2=s=640x360:r={rate},trim=end_frame=1,loop=loop=179:size=1,setpts=N/({rate})/TB");
    [
        "-f", "lavfi", "-i", &still,
        "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=6",
        "-filter_complex", "[0:v]crop=w=560:h=300:x='40+22*sin(n*2.1)+9*sin(n*5.3)':y='30+16*sin(n*1.7)+6*sin(n*4.1)'[v]",
        "-map", "[v]", "-map", "1:a", "-c:v", "libx264", "-crf", "12", "-pix_fmt", "yuv420p", "-c:a", "pcm_s16le", "-shortest",
    ]
    .map(String::from)
    .to_vec()
}

/// An edit of 560x300 clips on V1, each `(in, length, effects)`, one after another.
fn edit_of(fps: f64, source: &str, clips: &[(f64, f64, serde_json::Value)]) -> crate::timeline::Timeline {
    let mut at = 0.0;
    let items: Vec<_> = clips
        .iter()
        .enumerate()
        .map(|(i, (src_in, len, fx))| {
            let c = serde_json::json!({
                "id": format!("v{i}"), "kind": "clip", "source": source, "in": src_in, "out": src_in + len, "at": at, "speed": 1.0,
                "volume_db": 0, "muted": false, "link": null, "transition_in": null, "effects": fx,
            });
            at += len;
            c
        })
        .collect();
    let t = serde_json::json!({
        "version": 1, "fps": fps, "width": 560, "height": 300, "sample_rate": 48000,
        "tracks": [{ "id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "items": items }],
        "markers": [],
    });
    crate::timeline::parse(serde_json::to_vec(&t).unwrap().as_slice()).unwrap()
}

/// The stabilizing measurement reads the very frames the edit shows: a clip cut on a frame whose
/// time isn't a whole millisecond (frame 2 is 0.066667 s at 30 fps, 0.066733 s at 29.97, as the
/// edit stores it) comes out steadier, not shakier. Measuring from the millisecond after it
/// started one frame late, and every frame got the next frame's correction.
#[test]
#[ignore]
fn stabilizing_lines_up_with_the_frames_the_edit_shows() {
    use crate::timeline::render::{self as tl, Quality};
    let (w, h) = (280, 150);
    let mut shakier = Vec::new();
    for (rate, fps, ins) in [("30", 30.0, [0.066667, 1.066667, 1.0]), ("30000/1001", 29.97, [0.066733, 1.067733, 1.001])] {
        let make = shaky_source(rate);
        let (film, _) = film_with("shaky.mov", &make.iter().map(String::as_str).collect::<Vec<_>>());
        for src_in in ins {
            let one = |fx: serde_json::Value| {
                let t = edit_of(fps, "assets/shaky.mov", &[(src_in, 2.0, fx)]);
                let rel = tl::render(&ff(), film.path(), &t, Quality::Final, finish::Format::H264, |_| {}).unwrap();
                motion(&grey_frames(&film.path().join(rel), w, h), w, h)
            };
            let (shaky, steady) = (one(serde_json::json!({})), one(serde_json::json!({ "motion": { "stabilize": 1.0 } })));
            println!("{fps} fps, in {src_in}: frame-to-frame motion {shaky:.2} -> {steady:.2} ({:.0}% less)", 100.0 * (1.0 - steady / shaky));
            if steady >= shaky * 0.5 {
                shakier.push(format!("{fps} fps, in {src_in}: {shaky:.2} -> {steady:.2}"));
            }
        }
    }
    assert!(shakier.is_empty(), "stabilizing left at least half the motion: {shakier:?}");
}

/// Each picture frame of a video, as framemd5 hashes it.
fn frame_md5s(video: &Path) -> Vec<String> {
    let out = Command::new(ff()).args(["-v", "error", "-i"]).arg(video).args(["-map", "0:v", "-f", "framemd5", "pipe:1"]).stdin(Stdio::null()).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| l.rsplit(',').next().unwrap_or("").trim().to_owned()).collect()
}

/// Clips whose look carries from frame to frame, cut by window joins (each window of the render
/// its own ffmpeg), show the frames they show whole. A stabilized clip is read from its in point
/// in every window, so vid.stab gets every frame it would whole and the clip's one measurement
/// fits each piece; a noise-reduced clip's look (`hqdn3d`) sees each piece's half-second
/// read-ahead first. Joins 10 frames into a clip (inside the read-ahead), halfway (past it) and
/// 3 frames from its end, in a 1x and a 2x stabilized clip and a noise-reduced one, at 30 and
/// 29.97 fps; one measurement per stabilized clip however the windows cut it.
#[test]
#[ignore]
fn effects_that_carry_across_frames_cross_a_window_join_unchanged() {
    use crate::timeline::{Item, render::{self as tl, Quality}};
    let (w, h) = (280, 150);
    let mut wrong = Vec::new();
    for (rate, fps) in [("30", 30.0), ("30000/1001", 29.97)] {
        let make = shaky_source(rate);
        let (film, _) = film_with("shaky.mov", &make.iter().map(String::as_str).collect::<Vec<_>>());
        // A still scene with grain that changes every frame, for the noise reduction.
        let noisy = film.path().join("assets").join("noisy.mov").to_string_lossy().into_owned();
        let grain = format!("testsrc2=s=560x300:r={rate},trim=end_frame=1,loop=loop=149:size=1,setpts=N/({rate})/TB,noise=alls=24:allf=t");
        ffmpeg(&["-f", "lavfi", "-i", &grain, "-c:v", "libx264", "-crf", "14", "-pix_fmt", "yuv420p", &noisy]);
        // 0.5-3.5 s of the shaky source at 1x (frames 0-89), 1.0-5.0 s of it at 2x (90-149),
        // then 0.5-3.5 s of the noisy one (150-239).
        let edit = |on: bool| {
            let fx = |v: serde_json::Value| if on { v } else { serde_json::json!({}) };
            let stab = || fx(serde_json::json!({ "motion": { "stabilize": 1.0 } }));
            let mut t = edit_of(fps, "assets/shaky.mov", &[(0.5, 3.0, stab()), (1.0, 4.0, stab()), (0.5, 3.0, fx(serde_json::json!({ "color": { "denoise": 1.0 } })))]);
            if let Item::Clip(c) = &mut t.tracks[0].items[1] {
                c.speed = 2.0;
            }
            if let Item::Clip(c) = &mut t.tracks[0].items[2] {
                // Straight after the 2x clip's 2 s (edit_of placed it after 4 s of source).
                c.at = 5.0;
                c.source = "assets/noisy.mov".into();
            }
            t
        };
        let (fx, plain) = (edit(true), edit(false));
        let total = fx.rate().frames(fx.duration());
        assert_eq!(total, 240);
        let cut = |t: &crate::timeline::Timeline, cuts: &[i64]| {
            let scratch = tempfile::tempdir().unwrap();
            // ProRes: each frame encoded on its own, so equal frames in are equal frames out.
            let rel = tl::render_cut(scratch.path(), &ff(), film.path(), t, Quality::Final, finish::Format::ProresHq, Some(cuts), |_| {}).unwrap();
            film.path().join(rel)
        };
        let whole = cut(&fx, &[]);
        let want = frame_md5s(&whole);
        assert_eq!(want.len(), 240, "{fps} fps: every frame of the edit");
        // The effects did their work (vid.stab, not deshake or nothing; the noise reduction), so
        // equal frames mean something: less frame-to-frame change in both (the grain at full
        // size, which a smaller picture would average away; hqdn3d at full strength takes about
        // a fifth of this grain).
        let bare = cut(&plain, &[]);
        let (before, after) = (grey_frames(&bare, w, h), grey_frames(&whole, w, h));
        let (shaky, still) = (motion(&before[..150], w, h), motion(&after[..150], w, h));
        let (before, after) = (grey_frames(&bare, 560, 300), grey_frames(&whole, 560, 300));
        let (grainy, clean) = (motion(&before[150..], 560, 300), motion(&after[150..], 560, 300));
        println!("{fps} fps: frame-to-frame change {shaky:.2} -> {still:.2} stabilized ({:.0}% less), {grainy:.2} -> {clean:.2} noise-reduced ({:.0}% less)", 100.0 * (1.0 - still / shaky), 100.0 * (1.0 - clean / grainy));
        assert!(still < shaky * 0.5 && clean < grainy * 0.85, "{fps} fps: {shaky:.2} -> {still:.2}, {grainy:.2} -> {clean:.2}");
        for cuts in [vec![10, 100, 160], vec![45, 120, 195], vec![87, 147, 237], vec![10, 45, 87, 100, 120, 147, 160, 195, 237]] {
            let got = frame_md5s(&cut(&fx, &cuts));
            let differ: Vec<usize> = (0..want.len().max(got.len())).filter(|f| want.get(*f) != got.get(*f)).collect();
            println!("{fps} fps, joins {cuts:?}: {} frames, {} differ from one window: {differ:?}", got.len(), differ.len());
            if got.len() != 240 || !differ.is_empty() {
                wrong.push(format!("{fps} fps, joins {cuts:?}: {} frames, frames {differ:?} differ", got.len()));
            }
        }
        let trf = std::fs::read_dir(film.path().join("work/.stabilize")).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|x| x == "trf")).count();
        println!("{fps} fps: {trf} measurements for 2 stabilized clips over 5 renders");
        assert_eq!(trf, 2, "{fps} fps: a measurement per piece, not per clip");
    }
    assert!(wrong.is_empty(), "a window join changed frames: {wrong:?}");
}

/// An edit with more stabilized clips than a film keeps measurements of (24): none is removed
/// before the render reads it, rendering again measures nothing, and the extras go only once a
/// later render no longer uses them.
#[test]
#[ignore]
fn an_edit_with_more_stabilized_clips_than_are_kept_renders() {
    use crate::timeline::render::{self as tl, Quality};
    let make = shaky_source("30");
    let (film, _) = film_with("shaky.mov", &make.iter().map(String::as_str).collect::<Vec<_>>());
    let stab = || serde_json::json!({ "motion": { "stabilize": 1.0 } });
    let clips: Vec<_> = (0..26).map(|i| (0.1 * i as f64, 0.5, stab())).collect();
    let t = edit_of(30.0, "assets/shaky.mov", &clips);
    let kept = || {
        let mut v: Vec<_> = std::fs::read_dir(film.path().join("work/.stabilize")).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    };
    let rel = tl::render(&ff(), film.path(), &t, Quality::Final, finish::Format::H264, |_| {}).expect("26 stabilized clips render");
    let p = finish::probe(&ff(), &film.path().join(&rel)).unwrap();
    let first = kept();
    println!("26 stabilized clips: {rel} {:.2} s; {} measurements kept", p.seconds, first.len());
    assert!((p.seconds - 13.0).abs() < 0.05, "{} s", p.seconds);
    assert_eq!(first.len(), 26, "a measurement this render read was removed: {first:?}");
    // Again: all 26 found, none measured, none removed.
    let t0 = std::time::Instant::now();
    tl::render(&ff(), film.path(), &t, Quality::Final, finish::Format::H264, |_| {}).expect("the same edit renders again");
    println!("again in {:.1} s; {} measurements kept", t0.elapsed().as_secs_f64(), kept().len());
    assert_eq!(kept(), first);
    // A later edit of one other stabilized clip: the three oldest it doesn't use go (27 -> 24).
    std::thread::sleep(std::time::Duration::from_millis(50));
    let later = edit_of(30.0, "assets/shaky.mov", &[(3.0, 1.0, stab())]);
    tl::render(&ff(), film.path(), &later, Quality::Final, finish::Format::H264, |_| {}).unwrap();
    println!("after a later one-clip edit: {} measurements kept", kept().len());
    assert_eq!(kept().len(), 24);
}
