//! rw-motion: the motion engine's command line (see docs/SLICE.md).
//!
//!   rw-motion film  --project DIR --size 1920x1080 --fps 60 --ffmpeg PATH [--device auto|cpu] [--only SCENE_ID]
//!   rw-motion check --project DIR [--size 1920x1080] [--fps 60] [--only SCENE_ID]
//!
//! `film` writes `DIR/render/<scene_id>.mp4` (picture only) for every scene of `DIR/script.json`, timed by
//! `DIR/voice/timeline.json`, and skips scenes whose inputs have not changed. `check` validates the same
//! inputs and reports each scene's length without rendering.
//!
//! Output is JSON lines on stdout. Progress lines carry `stage`, `done` and `total` (frames). The last
//! line has `ok`: `{"ok":true,...}` and exit code 0, or `{"ok":false,"code":"...","message":"..."}` and
//! exit code 1. The program never opens a window.

#[path = "../../../film-protocol.rs"]
mod film_protocol;

use std::path::PathBuf;

use rw_motion::film::{self, Device, FilmArgs, FilmError};
use serde_json::{Value, json};

fn bad(message: impl Into<String>) -> FilmError {
    FilmError { code: "bad_args", message: message.into() }
}

fn parse(argv: &[String]) -> Result<(FilmArgs, Option<&str>), FilmError> {
    let command = argv.first().map(String::as_str).unwrap_or("");
    if command != "film" && command != "check" {
        return Err(bad("usage: rw-motion film --project DIR --size 1920x1080 --fps 60 --ffmpeg PATH [--device auto|cpu] [--only SCENE_ID]"));
    }
    let mut a = FilmArgs {
        project: PathBuf::new(),
        width: 1920,
        height: 1080,
        fps: 60,
        device: Device::Auto,
        adapter: None,
        only: None,
        ffmpeg: None,
        check_only: command == "check",
        burn_captions: false,
    };
    let mut have_project = false;
    let mut reviewed_design = None;
    let mut i = 1;
    while i < argv.len() {
        let key = argv[i].as_str();
        if key == "--burn-captions" {
            a.burn_captions = true;
            i += 1;
            continue;
        }
        let Some(value) = argv.get(i + 1) else { return Err(bad(format!("{key} needs a value"))) };
        match key {
            "--project" => {
                a.project = PathBuf::from(value);
                have_project = true;
            }
            "--size" => {
                let wh = value.split_once(['x', 'X']).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                let Some((w, h)) = wh else { return Err(bad(format!("--size {value}: write it as WIDTHxHEIGHT, for example 1920x1080"))) };
                (a.width, a.height) = (w, h);
            }
            "--fps" => match value.parse() {
                Ok(f) => a.fps = f,
                Err(_) => return Err(bad(format!("--fps {value}: use a whole number, for example 60"))),
            },
            "--device" => {
                a.device = match value.as_str() {
                    "auto" => Device::Auto,
                    "cpu" => Device::Cpu,
                    _ => return Err(bad(format!("--device {value}: use auto or cpu"))),
                }
            }
            "--adapter" => a.adapter = Some(value.clone()),
            "--only" => a.only = Some(value.clone()),
            "--ffmpeg" => a.ffmpeg = Some(PathBuf::from(value)),
            "--reviewed-design" if reviewed_design.is_none() => reviewed_design = Some(value.as_str()),
            _ => return Err(bad(format!("unknown option {key}"))),
        }
        i += 2;
    }
    if !have_project {
        return Err(bad("--project DIR is required"));
    }
    Ok((a, reviewed_design))
}

fn portable(argv:&[String])->Result<Value,FilmError>{
    use std::collections::BTreeMap;
    use std::path::Path;
    let export=argv[0]=="export-plan";
    let mut flags=BTreeMap::new();
    let mut burn=false;
    let mut args=argv[1..].iter();
    while let Some(key)=args.next(){
        if export && key=="--burn-captions" && !burn {burn=true;continue;}
        let shared=matches!(key.as_str(),"--output"|"--ffmpeg"|"--device");
        if !(shared || (export && matches!(key.as_str(),"--project"|"--scene"|"--size"|"--fps"|"--reviewed-design")) || (!export && key=="--input")) {
            return Err(bad(format!("Unknown plan option {key}.")));
        }
        let val=args.next().ok_or_else(||bad(format!("{key} needs a value.")))?;
        if flags.insert(key.as_str(),val.as_str()).is_some(){return Err(bad(format!("Repeated option {key}.")));}
    }
    let required=|name:&str|flags.get(name).copied().ok_or_else(||bad(format!("{name} is required.")));
    let cpu=match flags.get("--device").copied(){None|Some("auto")=>false,Some("cpu")=>true,_=>return Err(bad("Choose cpu or auto."))};
    let output=Path::new(required("--output")?);
    let ffmpeg=Path::new(required("--ffmpeg")?);
    let result=if export{
        let (w,h)=required("--size")?.split_once(['x','X']).ok_or_else(||bad("Supply WIDTHxHEIGHT."))?;
        let width=w.parse().map_err(|_|bad("Invalid width."))?;
        let height=h.parse().map_err(|_|bad("Invalid height."))?;
        let fps=required("--fps")?.parse().map_err(|_|bad("Invalid frame rate."))?;
        rw_motion::export_plan(Path::new(required("--project")?),required("--scene")?,width,height,fps,ffmpeg,output,burn,cpu,flags.get("--reviewed-design").copied())
    } else{
        rw_motion::render_plan(Path::new(required("--input")?),output,ffmpeg,cpu)
    };
    result.map_err(|e|FilmError{code:"render_plan_failed",message:format!("{e:#}")})
}

fn main() {
    // a crash still ends with one JSON line, never with a bare panic message
    std::panic::set_hook(Box::new(|info| {
        println!("{}", json!({ "ok": false, "code": "internal", "message": info.to_string() }));
    }));
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.len() == 1 && argv[0] == film_protocol::QUERY {
        println!("{}", film_protocol::declaration("rw-motion"));
        return;
    }
    let outcome = if matches!(argv.first().map(String::as_str),Some("export-plan"|"render-plan")){
        portable(&argv)
    }else{parse(&argv).and_then(|(args,reviewed)| film::run_reviewed(&args,reviewed,&mut |line: Value| println!("{line}")))};
    match outcome {
        Ok(last) => println!("{last}"),
        Err(e) => {
            println!("{}", json!({ "ok": false, "code": e.code, "message": e.message }));
            std::process::exit(1);
        }
    }
}
