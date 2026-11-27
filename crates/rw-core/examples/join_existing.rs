//! Replay the production join on a writable working copy of a rendered film.
use anyhow::{Context, Result};
use rw_core::{join, mix, project::Project};
use std::{env, fs, path::PathBuf};

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let film = PathBuf::from(
        args.next()
            .context("Specify a working copy of a rendered film.")?,
    );
    let ffmpeg = PathBuf::from(args.next().context("Specify ffmpeg.exe.")?);
    let project = Project::open(&film)?;
    let script: serde_json::Value = serde_json::from_slice(&fs::read(film.join("script.json"))?)?;
    let ids = script["scenes"]
        .as_array()
        .context("Missing scenes.")?
        .iter()
        .map(|s| {
            s["id"]
                .as_str()
                .map(str::to_owned)
                .context("Missing scene id.")
        })
        .collect::<Result<Vec<_>>>()?;
    let sound = mix::Prepared::current(&project)?;
    let duration = join::mux(&project.dir, &ids, &ffmpeg, &sound)?;
    println!(
        "Joined {} scenes into {} ({duration:.5}s)",
        ids.len(),
        film.join("out/film.mp4").display()
    );
    Ok(())
}
