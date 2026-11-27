#![cfg_attr(windows, windows_subsystem = "windows")]
use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use rw_record::{Annotation, Destination, Store, capture};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::mpsc,
};

#[derive(Parser)]
#[command(version, about = "Local Reelwright snippet recording")]
struct Cli {
    #[arg(long, global = true, conflicts_with = "brand_kit")]
    film: Option<PathBuf>,
    #[arg(long, global = true)]
    brand_kit: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    /// List input endpoints without opening a microphone.
    Devices,
    /// Begin local capture. Send stop, cancel or extend JSON commands on stdin.
    Start {
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        annotation_file: Option<PathBuf>,
    },
    /// Convert an explicitly selected PCM WAV to a local recording.
    Import {
        wav: PathBuf,
        #[arg(long)]
        annotation_file: Option<PathBuf>,
    },
    List,
    Show {
        id: String,
    },
    /// Bounds in original 48 kHz mono frames, exclusive end.
    Trim {
        id: String,
        #[arg(long)]
        start_frame: u32,
        #[arg(long)]
        end_frame: u32,
    },
    /// Replace label, description, transcript and selected word timings.
    Annotate {
        id: String,
        annotation_file: PathBuf,
    },
    /// Emit an explicit local handoff for the calling app.
    Route {
        id: String,
        to: Target,
    },
}
#[derive(Clone, Copy, ValueEnum)]
enum Target {
    Chat,
    Note,
    Pronunciation,
    SoundClip,
    SoundReference,
    Local,
}
impl From<Target> for Destination {
    fn from(t: Target) -> Self {
        match t {
            Target::Chat => Self::Chat,
            Target::Note => Self::Note,
            Target::Pronunciation => Self::Pronunciation,
            Target::SoundClip => Self::SoundClip,
            Target::SoundReference => Self::SoundReference,
            Target::Local => Self::Local,
        }
    }
}
fn emit(v: Value) -> Result<()> {
    let mut out = io::stdout().lock();
    serde_json::to_writer(&mut out, &v)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}
fn annotation(path: Option<PathBuf>) -> Result<Annotation> {
    path.map(|p| Ok(serde_json::from_reader::<_, Annotation>(File::open(p)?)?))
        .unwrap_or_else(|| Ok(Annotation::default()))
}
fn run() -> Result<()> {
    let cli = Cli::parse();
    if matches!(cli.cmd, Cmd::Devices) {
        return emit(json!({"devices":capture::devices()?}));
    }
    let root = cli
        .brand_kit
        .as_ref()
        .or(cli.film.as_ref())
        .context("choose --film DIR or --brand-kit DIR")?;
    let store = Store::open(root, cli.brand_kit.is_some())?;
    let output = match cli.cmd {
        Cmd::Devices => unreachable!(),
        Cmd::Start {
            device,
            annotation_file,
        } => {
            let annotation = annotation(annotation_file)?;
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                for line in io::stdin().lock().lines() {
                    let Ok(line) = line else {
                        break;
                    };
                    let Ok(command) = serde_json::from_str::<capture::Control>(&line) else {
                        let _ = tx.send(capture::Control::Cancel);
                        break;
                    };
                    let finished =
                        matches!(command, capture::Control::Cancel | capture::Control::Stop);
                    if tx.send(command).is_err() || finished {
                        break;
                    }
                }
            });
            match capture::record(&store, device.as_deref(), annotation, rx, |live| {
                emit(json!({"event":"recording","status":live}))
            })? {
                Some(clip) => json!({"event":"saved","clip":clip}),
                None => json!({"event":"cancelled"}),
            }
        }
        Cmd::Import {
            wav,
            annotation_file,
        } => json!(rw_record::import_wav(
            &store,
            &wav,
            annotation(annotation_file)?
        )?),
        Cmd::List => json!(store.list()?),
        Cmd::Show { id } => json!(store.get(&id)?),
        Cmd::Trim {
            id,
            start_frame,
            end_frame,
        } => json!(store.trim(&id, start_frame, end_frame)?),
        Cmd::Annotate {
            id,
            annotation_file,
        } => json!(store.annotate(&id, annotation(Some(annotation_file))?)?),
        Cmd::Route { id, to } => store.route(&id, to.into())?,
    };
    emit(output)
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            if let Some(stalled) = e.downcast_ref::<capture::CaptureStalled>() {
                let _ = emit(json!(stalled));
            } else {
                let _ = emit(json!({"event":"error","message":format!("{e:#}")}));
            }
            std::process::ExitCode::FAILURE
        }
    }
}
