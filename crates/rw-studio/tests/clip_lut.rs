//! Each clip in the edit wears its own LUT and grade, set by the film's chat, end to end (0.9.2).
//!
//! A real film folder with two camera clips and a finished graphic between them. The chat sets a
//! different `.cube` LUT on each camera clip with `rw timeline look` (never baked), the user's own
//! "no LUT" on the graphic stays, and the edit is saved as a final (H.264 and a ProRes master) and
//! as a preview. Each clip's pixels are then read from the saved files:
//! - each camera clip shows its own LUT, in the final and in the preview;
//! - the graphic's frames are the same, bit for bit, as in a save where no clip has a LUT;
//! - a grade value set on one clip changes that clip only.
//!
//! Real ffmpeg, so it runs when asked:
//!   RW_FFMPEG=<ffmpeg.exe> [RW_EXE=<rw.exe>] cargo test -p rw-studio --test clip_lut -- --ignored --nocapture
//! With RW_EXE the chat's step runs the `rw` program as the chat does; without it, the same
//! function the program calls.

use rw_studio::finish::Format;
use rw_studio::timeline::{self, Item, render, render::Quality};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;

fn ff() -> PathBuf {
    PathBuf::from(std::env::var("RW_FFMPEG").expect("RW_FFMPEG names an ffmpeg.exe"))
}

fn make(ff: &Path, out: &Path, args: &[&str]) {
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let ok = Command::new(ff).args(["-v", "error", "-y"]).args(args).arg(out).status().unwrap();
    assert!(ok.success(), "making {}", out.display());
}

/// The average colour of a region of frame `n`: `(x, y, w, h)` as fractions of the picture.
fn color(ff: &Path, video: &Path, n: usize, (x, y, w, h): (f64, f64, f64, f64)) -> [u8; 3] {
    let vf = format!("select=eq(n\\,{n}),crop=iw*{w}:ih*{h}:iw*{x}:ih*{y},scale=1:1:flags=area,format=rgb24");
    let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-vf", &vf, "-frames:v", "1", "-f", "rawvideo", "pipe:1"]).output().unwrap();
    assert_eq!(out.stdout.len(), 3, "frame {n} of {}: {}", video.display(), String::from_utf8_lossy(&out.stderr));
    [out.stdout[0], out.stdout[1], out.stdout[2]]
}

/// Every frame's MD5, as decoded.
fn frame_md5s(ff: &Path, video: &Path) -> Vec<String> {
    let out = Command::new(ff).args(["-v", "error", "-i"]).arg(video).args(["-map", "0:v", "-f", "framemd5", "pipe:1"]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(|l| l.rsplit(',').next().unwrap().trim().to_owned()).collect()
}

fn near(a: [u8; 3], b: [i32; 3], tol: i32) -> bool {
    (0..3).all(|i| (a[i] as i32 - b[i]).abs() <= tol)
}

/// The chat's step: `rw timeline look <film> --items <items> [--lut <lut>] [--set path=value]...`
/// (with neither, it reads each clip's look).
fn chat_sets(film: &Path, items: &str, lut: Option<&str>, set: &[&str]) -> Value {
    if let Some(rw) = std::env::var_os("RW_EXE") {
        let mut c = Command::new(rw);
        c.args(["timeline", "look"]).arg(film).args(["--items", items]);
        if let Some(l) = lut {
            c.args(["--lut", l]);
        }
        for s in set {
            c.args(["--set", s]);
        }
        let out = c.output().expect("RW_EXE runs");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        return serde_json::from_str(text.trim()).unwrap_or_else(|_| panic!("rw timeline look said: {text} {}", String::from_utf8_lossy(&out.stderr)));
    }
    // `--lut none` takes a LUT off, as the program reads it.
    let mut values: Vec<(String, Value)> = lut.map(|l| ("color.lut".to_owned(), if l == "none" { Value::Null } else { json!(l) })).into_iter().collect();
    values.extend(set.iter().map(|s| rw_core::cut::setting(s).unwrap()));
    match rw_core::cut::look(&rw_core::cut::Film::open(film, None).unwrap(), items, &values, false) {
        Ok(v) => v,
        Err(e) => json!({"ok": false, "message": format!("{e:#}")}),
    }
}

/// A 2-point `.cube`: each corner of the colour cube sent where `to` says (red changes fastest).
fn cube(to: impl Fn(f64, f64, f64) -> (f64, f64, f64)) -> String {
    let mut s = String::from("LUT_3D_SIZE 2\n");
    for b in [0.0, 1.0] {
        for g in [0.0, 1.0] {
            for r in [0.0, 1.0] {
                let (x, y, z) = to(r, g, b);
                s.push_str(&format!("{x} {y} {z}\n"));
            }
        }
    }
    s
}

fn edit(film: &Path) -> timeline::Timeline {
    timeline::load(film).unwrap().timeline.expect("the film has an edit")
}

/// Each video clip's `color.lut` as the render reads it, by clip id.
fn luts(t: &timeline::Timeline) -> Vec<(String, Option<String>)> {
    t.tracks[0].items.iter().filter_map(|i| if let Item::Clip(c) = i { Some((c.id.clone(), render::edits(&c.id, &c.effects).unwrap().color.lut)) } else { None }).collect()
}

#[test]
#[ignore]
fn each_clip_wears_its_own_lut_and_a_clip_without_one_is_untouched() {
    let ff = ff();
    let dir = tempfile::tempdir().unwrap();
    // RW_KEEP_FILM=1 leaves the film folder behind to look at.
    let film = &if std::env::var_os("RW_KEEP_FILM").is_some() { dir.keep() } else { dir.path().to_path_buf() };
    println!("film folder: {}", film.display());
    let a = |p: &str| film.join(p);

    // Two camera clips in one flat colour and a finished graphic (colour bars with moving parts).
    let flat = "color=c=0xC04020:s=320x180:r=30:d=2";
    make(&ff, &a("assets/cam-a.mp4"), &["-f", "lavfi", "-i", flat, "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
    make(&ff, &a("assets/cam-b.mp4"), &["-f", "lavfi", "-i", flat, "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
    make(&ff, &a("assets/graphic.mp4"), &["-f", "lavfi", "-i", "testsrc2=s=320x180:r=30:d=2", "-c:v", "libx264", "-pix_fmt", "yuv420p"]);
    // Two LUTs that can't be mistaken for each other: one swaps red and blue, one inverts.
    std::fs::create_dir_all(a("assets/luts")).unwrap();
    std::fs::write(a("assets/luts/swap.cube"), cube(|r, g, b| (b, g, r))).unwrap();
    std::fs::write(a("assets/luts/invert.cube"), cube(|r, g, b| (1.0 - r, 1.0 - g, 1.0 - b))).unwrap();

    // The edit as the chat writes it (docs/TIMELINE.md): camera A 0-1 s, the graphic 1-2 s, camera
    // B 2-3 s. The user chose "None" for the graphic's LUT by hand, so it is listed as theirs.
    let clip = |id: &str, source: &str, at: f64, effects: Value| json!({"id": id, "kind": "clip", "source": source, "in": 0.5, "out": 1.5, "at": at, "speed": 1.0, "volume_db": 0, "muted": false, "link": null, "transition_in": null, "effects": effects});
    let written = json!({
        "version": 1, "fps": 30, "width": 320, "height": 180, "sample_rate": 48000,
        "tracks": [
            {"id": "V1", "kind": "video", "name": "V1", "muted": false, "locked": false, "items": [
                clip("cam-a", "assets/cam-a.mp4", 0.0, json!({})),
                clip("graphic", "assets/graphic.mp4", 1.0, json!({"color": {"lut": null}, "set_by_hand": ["color.lut"]})),
                clip("cam-b", "assets/cam-b.mp4", 2.0, json!({})),
            ]},
            {"id": "A1", "kind": "audio", "name": "A1", "muted": false, "locked": false, "items": []},
        ],
        "markers": [],
    });
    std::fs::create_dir_all(a("edit")).unwrap();
    std::fs::write(a("edit/timeline.json"), serde_json::to_string_pretty(&written).unwrap()).unwrap();

    let save = |t: &timeline::Timeline, quality: Quality, format: Format| film.join(render::render(&ff, film, t, quality, format, |_| {}).unwrap());
    let whole = (0.0, 0.0, 1.0, 1.0);
    // Frames 15, 45 and 75 are the middle of camera A, the graphic and camera B.
    let (in_a, in_graphic, in_b) = (15, 45, 75);
    // Four parts of the graphic, each its own colours.
    let parts = [(0.0, 0.0, 0.5, 0.5), (0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)];

    // Before any LUT: the camera clips' own colour, and the graphic's frames.
    let plain = edit(film);
    assert_eq!(luts(&plain), [("cam-a".to_owned(), None), ("graphic".to_owned(), None), ("cam-b".to_owned(), None)]);
    let plain_mp4 = save(&plain, Quality::Final, Format::H264);
    let plain_mov = save(&plain, Quality::Final, Format::ProresHq);
    let own = color(&ff, &plain_mp4, in_a, whole);
    println!("the camera clips' own colour: {own:?}");
    assert!(near(own, [192, 64, 32], 10) && near(color(&ff, &plain_mp4, in_b, whole), [192, 64, 32], 10), "the source colour {own:?}");
    let plain_parts: Vec<[u8; 3]> = parts.iter().map(|p| color(&ff, &plain_mp4, in_graphic, *p)).collect();
    let plain_frames = frame_md5s(&ff, &plain_mov);
    assert_eq!(plain_frames.len(), 90);

    // The chat: one LUT on every clip, then camera B's own. The user's "None" on the graphic stays.
    let all = chat_sets(film, "all", Some("assets/luts/swap.cube"), &[]);
    println!("rw timeline look --items all: {all}");
    assert_eq!(all["ok"], true, "{all}");
    assert_eq!(all["left_as_set_by_hand"], json!(["graphic color.lut"]), "{all}");
    assert_eq!(all["clips"], json!(["cam-a", "cam-b"]), "the graphic was counted as changed: {all}");
    let b = chat_sets(film, "source:assets/cam-b.mp4", Some("assets/luts/invert.cube"), &[]);
    println!("rw timeline look --items source:assets/cam-b.mp4: {b}");
    assert_eq!((b["ok"].clone(), b["clips"].clone()), (json!(true), json!(["cam-b"])), "{b}");
    // A LUT that isn't in the film is refused and changes nothing.
    let none = chat_sets(film, "cam-a", Some("assets/luts/missing.cube"), &[]);
    assert_ne!(none["ok"], true, "{none}");
    // Asked through the whole color group, the user's "None" on the graphic still stays.
    let group = chat_sets(film, "graphic", None, &[r#"color={"lut":"assets/luts/invert.cube"}"#]);
    println!("rw timeline look --items graphic --set color={{\"lut\":...}}: {group}");
    assert_eq!((group["ok"].clone(), group["clips"].clone()), (json!(true), json!([])), "the user's LUT choice was set through its group: {group}");

    // Read back: with the program (nothing to set lists each clip's look), in the file, and as
    // the render reads it.
    let read = chat_sets(film, "all", None, &[]);
    println!("rw timeline look (read): {read}");
    let looks: Vec<(String, Value, Value)> = read["looks"].as_array().expect("the looks are listed").iter().map(|l| (l["id"].as_str().unwrap().to_owned(), l["lut"].clone(), l["set_by_hand"].clone())).collect();
    assert_eq!(looks, [("cam-a".to_owned(), json!("assets/luts/swap.cube"), json!([])), ("graphic".to_owned(), Value::Null, json!(["color.lut"])), ("cam-b".to_owned(), json!("assets/luts/invert.cube"), json!([]))]);
    let on_disk: Value = serde_json::from_slice(&std::fs::read(a("edit/timeline.json")).unwrap()).unwrap();
    let lut_of = |i: usize| on_disk["tracks"][0]["items"][i]["effects"]["color"]["lut"].clone();
    assert_eq!((lut_of(0), lut_of(1), lut_of(2)), (json!("assets/luts/swap.cube"), Value::Null, json!("assets/luts/invert.cube")));
    assert_eq!(on_disk["tracks"][0]["items"][1]["effects"]["set_by_hand"], json!(["color.lut"]));
    let graded = edit(film);
    assert_eq!(luts(&graded), [("cam-a".to_owned(), Some("assets/luts/swap.cube".to_owned())), ("graphic".to_owned(), None), ("cam-b".to_owned(), Some("assets/luts/invert.cube".to_owned()))]);

    // What each LUT makes of the camera clips' own colour.
    let own = own.map(|v| v as i32);
    let (swapped, inverted) = ([own[2], own[1], own[0]], [255 - own[0], 255 - own[1], 255 - own[2]]);

    // The final (H.264) and the preview: each camera clip in its own LUT, the graphic as it was.
    for (name, quality) in [("final", Quality::Final), ("preview", Quality::Preview)] {
        let out = save(&graded, quality, Format::H264);
        let (pa, pb) = (color(&ff, &out, in_a, whole), color(&ff, &out, in_b, whole));
        println!("{name} {}: camera A {pa:?} (swap gives {swapped:?}), camera B {pb:?} (invert gives {inverted:?})", out.display());
        assert!(near(pa, swapped, 12), "{name}: camera A shows {pa:?}, its LUT gives {swapped:?}");
        assert!(near(pb, inverted, 12), "{name}: camera B shows {pb:?}, its LUT gives {inverted:?}");
        for (p, before) in parts.iter().zip(&plain_parts) {
            let now = color(&ff, &out, in_graphic, *p);
            assert!(near(now, before.map(|v| v as i32), 6), "{name}: the graphic's part {p:?} was {before:?} and is {now:?}");
        }
    }

    // The master (ProRes, every frame coded on its own): the graphic's 30 frames are the same bit
    // for bit as in the save with no LUT anywhere; every frame of the camera clips changed.
    let mov = save(&graded, Quality::Final, Format::ProresHq);
    let frames = frame_md5s(&ff, &mov);
    assert_eq!(frames.len(), 90);
    let same = |from: usize, to: usize| (from..to).filter(|i| frames[*i] == plain_frames[*i]).count();
    println!("master frames unchanged: camera A {}/30, the graphic {}/30, camera B {}/30", same(0, 30), same(30, 60), same(60, 90));
    assert_eq!(same(30, 60), 30, "another clip's LUT changed the graphic's frames");
    assert_eq!((same(0, 30), same(60, 90)), (0, 0), "a camera clip's frames kept their look");

    // A grade value on one clip: camera A brighter by a stop, the other two as they were.
    let lit = chat_sets(film, "cam-a", None, &["exposure=1"]);
    assert_eq!((lit["ok"].clone(), lit["clips"].clone()), (json!(true), json!(["cam-a"])), "{lit}");
    let brighter = edit(film);
    let mov2 = save(&brighter, Quality::Final, Format::ProresHq);
    let frames2 = frame_md5s(&ff, &mov2);
    let same2 = |from: usize, to: usize| (from..to).filter(|i| frames2[*i] == frames[*i]).count();
    let (before, after) = (color(&ff, &mov, in_a, whole), color(&ff, &mov2, in_a, whole));
    println!("camera A before the grade {before:?}, after {after:?}; unchanged frames: camera A {}/30, the graphic {}/30, camera B {}/30", same2(0, 30), same2(30, 60), same2(60, 90));
    assert!(after.iter().map(|v| *v as i32).sum::<i32>() > before.iter().map(|v| *v as i32).sum::<i32>() + 30, "camera A didn't get brighter: {before:?} to {after:?}");
    assert_eq!((same2(0, 30), same2(30, 60), same2(60, 90)), (0, 30, 30), "camera A's grade reached another clip, or missed its own");

    // `--lut none` takes camera B's LUT off; camera A keeps its own.
    let off = chat_sets(film, "cam-b", Some("none"), &[]);
    assert_eq!((off["ok"].clone(), off["clips"].clone()), (json!(true), json!(["cam-b"])), "{off}");
    assert_eq!(luts(&edit(film)), [("cam-a".to_owned(), Some("assets/luts/swap.cube".to_owned())), ("graphic".to_owned(), None), ("cam-b".to_owned(), None)]);
}
