//! Export a film's edit the way the app's Export video does (`timeline_render` with a final):
//! `rw_studio::timeline::load`, then `render::render` into the film's out folder. For headless
//! checks that drive the Studio's docks and then look at the exported file
//! (app/tests/edittarget.e2e.mjs).
//!
//!   cargo run -p rw-studio --example timeline_export -- <ffmpeg.exe> <film folder>
//!
//! Prints the exported file, film-relative.
use std::path::PathBuf;

use rw_studio::finish::Format;
use rw_studio::timeline::{self, render};

fn main() {
    let mut args = std::env::args().skip(1);
    let ffmpeg = PathBuf::from(args.next().expect("the ffmpeg to use"));
    let film = PathBuf::from(args.next().expect("the film folder"));
    let t = timeline::load(&film).expect("the film's edit").timeline.expect("the film has an edit");
    match render::render(&ffmpeg, &film, &t, render::Quality::Final, Format::H264, |_| {}) {
        Ok(rel) => println!("{rel}"),
        Err(e) => {
            eprintln!("{e:?}");
            std::process::exit(1);
        }
    }
}
