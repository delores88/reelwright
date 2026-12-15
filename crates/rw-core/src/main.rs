mod film;
mod helper;
mod narration_plan;
use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use rw_core::{
    child, join,
    project::{self, Project},
};
use serde_json::{Value, json};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(name = "rw", about = "Build a narrated film from its project folder")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Browse, save and apply reusable looks in the selected library.
    Looks {
        #[command(subcommand)]
        action: rw_core::design::CatalogCommand,
    },
    /// Browse, save and apply library brand definitions.
    Brands {
        #[command(subcommand)]
        action: rw_core::design::CatalogCommand,
    },
    /// Index project media, import a file, or remove one reviewed copy.
    Assets {
        #[command(subcommand)]
        action: Assets,
    },
    /// Find, audition and import attributed film music.
    Music {
        #[command(subcommand)]
        action: rw_core::music::Music,
    },
    /// Private native editor protocol used by the admitted Director turn.
    DirectorTool {
        #[arg(long)]
        project: PathBuf,
    },
    /// Project-bound read tools delegated by the film writer.
    WriterTool {
        #[arg(long)]
        project: PathBuf,
    },
    Film {
        #[command(subcommand)]
        action: Film,
    },
    /// Cut an interview into the film's edit (edit/timeline.json) and check it: sentences, cut,
    /// joins, look, short. Each prints JSON with a one-line `summary`.
    Timeline {
        #[command(subcommand)]
        action: TimelineCmd,
    },
    Edit {
        command: String,
        #[arg(long)]
        project: PathBuf,
        #[arg(long, default_value = "{}")]
        args: String,
    },
}
#[derive(Subcommand)]
enum TimelineCmd {
    /// The source's words as numbered sentences with their times (for `cut --keep s3-7`).
    Sentences {
        film: PathBuf,
        #[arg(long)]
        source: String,
        /// A transcript to use instead of the asset index's (Whisper's JSON is read as it is).
        #[arg(long)]
        words: Option<PathBuf>,
    },
    /// Keep passages of a source as clips on a video track and its linked audio track, each end
    /// snapped to the speaker's pause on the waveform, the sound joined with a room-tone crossfade.
    Cut {
        film: PathBuf,
        #[arg(long)]
        source: String,
        /// A passage to keep, in the speaker's order: `12.5-40.2` (seconds), `s3` or `s3-7`
        /// (sentences), or `text:First words ... last words`. Repeat for each passage.
        #[arg(long, required = true)]
        keep: Vec<String>,
        #[arg(long)]
        words: Option<PathBuf>,
        #[arg(long, default_value = "V1")]
        video_track: String,
        #[arg(long, default_value = "A1")]
        audio_track: String,
        /// Frames of room-tone crossfade at each join (2-4 for speech).
        #[arg(long, default_value_t = rw_core::cut::CROSSFADE_FRAMES)]
        crossfade_frames: u32,
        /// Take everything off the two tracks first (a new cut); otherwise the passages go after what is there.
        #[arg(long)]
        replace: bool,
        /// Report the snapped passages and their joins without writing the edit.
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
    },
    /// Check every join in the edit's sound for dead air (over 0.35 s) and words cut in half.
    Joins {
        film: PathBuf,
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
    },
    /// Set a LUT, a log conversion or any look value (SETTINGS.md) on video clips, never baked.
    Look {
        film: PathBuf,
        /// `all`, clip ids (`cut1-v,cut2-v`), or `source:assets/raw/A001.mp4`.
        #[arg(long, default_value = "all")]
        items: String,
        /// A .cube LUT in the film (sets `color.lut`).
        #[arg(long)]
        lut: Option<String>,
        /// `slog3_cine`, `slog3` or `none` (sets `log`).
        #[arg(long)]
        log: Option<String>,
        /// Any other setting as path=value (`exposure=0.2`, `color.temperature=-0.1`).
        #[arg(long)]
        set: Vec<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// A portrait short of a range of the edit, every clip in one fixed crop window, written to
    /// edit/shorts/<name>.json (and rendered to out/shorts/<name>.mp4 with --render).
    Short {
        film: PathBuf,
        #[arg(long)]
        name: String,
        /// Start on the edit, in seconds.
        #[arg(long)]
        from: f64,
        /// End on the edit, in seconds.
        #[arg(long)]
        to: f64,
        #[arg(long, default_value = "4:5")]
        aspect: String,
        #[arg(long, default_value_t = 1080)]
        width: u32,
        /// Where the crop window's centre sits across the source: 0 (left edge) to 1 (right edge).
        #[arg(long, default_value_t = 0.5)]
        center: f64,
        #[arg(long)]
        render: bool,
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
    },
}
impl TimelineCmd {
    fn run(self) -> Result<Value> {
        use rw_core::cut;
        child::contain_this_run()?;
        match self {
            Self::Sentences { film, source, words } => cut::list_sentences(&mut cut::Film::open(&film, None)?, &source, words.as_deref()),
            Self::Cut { film, source, keep, words, video_track, audio_track, crossfade_frames, replace, dry_run, ffmpeg } => {
                let mut f = cut::Film::open(&film, ffmpeg)?;
                cut::cut(&mut f, &cut::CutPlan { source: &source, keep: &keep, words: words.as_deref(), video_track: &video_track, audio_track: &audio_track, crossfade_frames, replace, dry_run })
            }
            Self::Joins { film, ffmpeg } => cut::joins(&mut cut::Film::open(&film, ffmpeg)?),
            Self::Look { film, items, lut, log, set, dry_run } => {
                let mut values = Vec::new();
                if let Some(l) = lut {
                    values.push(("color.lut".to_owned(), json!(l)));
                }
                if let Some(l) = log {
                    anyhow::ensure!(matches!(l.as_str(), "slog3_cine" | "slog3" | "none"), "--log is slog3_cine, slog3 or none.");
                    values.push(("log".to_owned(), if l == "none" { Value::Null } else { json!(l) }));
                }
                for s in &set {
                    values.push(cut::setting(s)?);
                }
                cut::look(&cut::Film::open(&film, None)?, &items, &values, dry_run)
            }
            Self::Short { film, name, from, to, aspect, width, center, render, ffmpeg } => {
                let mut f = cut::Film::open(&film, ffmpeg)?;
                cut::short(&mut f, &cut::ShortPlan { name: &name, from, to, aspect: &aspect, width, center, render })
            }
        }
    }
}

#[derive(clap::Args)]
struct AssetProject {
    project: PathBuf,
    #[arg(long)]
    ffmpeg: Option<PathBuf>,
    /// Before each file and each step of reading it, print an asset_step line (rw_core::assets::report_steps).
    #[arg(long)]
    steps: bool,
}

#[derive(Subcommand)]
enum Assets {
    Index(AssetProject),
    Add {
        #[command(flatten)]
        project: AssetProject,
        source: PathBuf,
    },
    Remove {
        #[command(flatten)]
        project: AssetProject,
        #[arg(long)]
        file: String,
        #[arg(long)]
        expected_id: String,
    },
    /// Put an original the app keeps back in assets/ (rw_core::originals).
    Restore {
        #[command(flatten)]
        project: AssetProject,
        #[arg(long)]
        file: String,
    },
    /// Let a kept original whose asset was deleted or replaced go, freeing its space.
    Forget {
        #[command(flatten)]
        project: AssetProject,
        #[arg(long)]
        file: String,
    },
}

impl Assets {
    fn run(self) -> Result<Value> {
        let input = match &self {
            Self::Index(p)
            | Self::Add { project: p, .. }
            | Self::Remove { project: p, .. }
            | Self::Restore { project: p, .. }
            | Self::Forget { project: p, .. } => p,
        };
        child::contain_this_run()?;
        if input.steps {
            rw_core::assets::report_steps();
        }
        let project = Project::open(&input.project)?;
        let installed = std::env::current_exe()?.with_file_name("ffmpeg.exe");
        let program = input.ffmpeg.as_deref().or_else(|| installed.is_file().then_some(installed.as_path()));
        let exe = program.map(|path| film::program(Some(path), "ffmpeg")).transpose()?;
        let _pin = exe.as_deref().map(|path| rw_core::dirs::pin_sidecar(path, "ffmpeg")).transpose()?;
        match self {
            Self::Index(_) => rw_core::assets::index(&project, exe.as_deref()),
            Self::Add { source, .. } => rw_core::assets::add(&project, &source, exe.as_deref()),
            Self::Remove { file, expected_id, .. } => rw_core::assets::remove(&project, &file, &expected_id, exe.as_deref()),
            Self::Restore { file, .. } => {
                rw_core::originals::restore(&project, &file)?;
                rw_core::assets::index(&project, exe.as_deref())
            }
            Self::Forget { file, .. } => {
                rw_core::originals::forget(&project, &file)?;
                rw_core::assets::index(&project, exe.as_deref())
            }
        }
    }
}
#[derive(Subcommand)]
enum Film {
    Make(Make),
    /// Validate a complete writer proposal against this film's assets and design.
    Draft { #[command(subcommand)] action: Draft },
    /// Read or revise the current film's style.
    Style {
        #[command(subcommand)]
        action: rw_core::design::StyleCommand,
    },
    /// Check a saved film or a proposed composition against its project.
    Scenes {
        #[command(subcommand)]
        action: Scenes,
    },
    /// Audition the current soundtrack before approving the music stage.
    MixPreview {
        project: PathBuf,
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
    },
    /// Inspect or replace the soundtrack settings. An empty tracks array clears music.
    Mix {
        project: PathBuf,
        #[arg(long, value_name = "JSON")]
        settings: Option<String>,
    },
    /// Generate selected publishing fields for each destination in the film writer session.
    PostText {
        project: PathBuf,
        #[arg(long, value_name = "JSON")]
        destinations: String,
    },
    /// Inspect the film format or set it for subsequent renders and exports.
    Format {
        project: PathBuf,
        #[arg(long, value_name = "RATIO")]
        aspect_ratio: Option<String>,
    },
    /// Align current narration and export out/captions.srt and out/captions.vtt.
    Captions { project: PathBuf },
    /// Generate one additional stored take. Reuse the seed when retrying.
    LineTake(LineTake),
    /// Inspect the exact version offered by a non-script production review.
    Review {
        project: PathBuf,
        #[arg(long)]
        stage: String,
    },
}

#[derive(Subcommand)]
enum Draft {
    Validate { project:PathBuf, #[arg(long)] input:PathBuf },
    /// Keep an older blocked review in the film archive and release its pending review slot.
    Archive { project: PathBuf, #[arg(long)] reviewed_revision: String },
}

#[derive(Subcommand)]
enum Scenes {
    /// Expand one classic template into editable v2 layers.
    Preset { project: PathBuf, name: String, #[arg(long)] params: String, #[arg(long)] scene_id: Option<String> },
    /// Upgrade a reviewed legacy film in a single undoable edit.
    Upgrade { project: PathBuf, #[arg(long)] reviewed_revision: String },
    Validate {
        project: PathBuf,
        #[arg(long, value_name = "FILE")]
        input: Option<PathBuf>,
    },
}

#[derive(clap::Args)]
struct LineTake {
    project: PathBuf,
    #[arg(long)]
    scene_id: String,
    #[arg(long)]
    sentence_id: String,
    #[arg(long)]
    written_sha256: String,
    /// Desired candidate seed (film defaults start at 7, 107, 207, ...).
    #[arg(long)]
    seed: u64,
    #[arg(long)]
    weights: PathBuf,
    #[arg(long)]
    voice: Option<PathBuf>,
    #[arg(long)]
    anchor: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Provider {
    Claude,
    Codex,
}
impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}
#[derive(Clone, Copy, ValueEnum)]
enum Review {
    Stop,
    Notify,
    Skip,
}
impl Review {
    fn name(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Notify => "notify",
            Self::Skip => "skip",
        }
    }
}
#[derive(Clone, Copy, ValueEnum, PartialEq)]
enum Captions {
    Off,
    Export,
    BurnIn,
    Both,
}
impl Captions {
    fn burn(self) -> bool { matches!(self, Self::BurnIn | Self::Both) }
    fn export(self) -> bool { matches!(self, Self::Export | Self::Both) }
}
#[derive(clap::Args)]
struct Make {
    project: PathBuf,
    /// Resume only this pending writer request. Get its ID from the writer's pause receipt.
    #[arg(long, value_name = "ID")]
    resume_request: Option<String>,
    /// Continue the published result of exactly this finished writer, without starting a writer.
    #[arg(long, value_name = "ID", conflicts_with_all = ["resume_request", "model", "effort", "behavior", "attach", "script_timeout_seconds"])]
    continue_request: Option<String>,
    /// Selected library for this film's reusable looks and brands.
    #[arg(long)]
    library: Option<PathBuf>,
    /// Send composed picture jobs to this enrolled helper when its runtime matches.
    #[arg(long)]
    render_helper: Option<String>,
    /// Word-aligned captions from the installed English Windows desktop speech model.
    #[arg(long, value_enum, default_value="off")]
    captions: Captions,
    #[arg(long, value_enum)]
    provider: Option<Provider>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    effort: Option<String>,
    /// Maximum provider time for a script request, in seconds (new requests default to 900).
    #[arg(long, value_parser=clap::value_parser!(u32).range(1..))]
    script_timeout_seconds: Option<u32>,
    #[arg(long, value_parser=["ask_before_large_changes", "proceed"])]
    behavior: Option<String>,
    #[arg(long, value_name = "FILE")]
    attach: Vec<PathBuf>,
    #[arg(long)]
    agents: Option<PathBuf>,
    #[arg(long)]
    voice: Option<PathBuf>,
    #[arg(long)]
    motion: Option<PathBuf>,
    #[arg(long)]
    ffmpeg: Option<PathBuf>,
    #[arg(long)]
    weights: Option<PathBuf>,
    #[arg(long)]
    anchor: Option<PathBuf>,
    #[arg(long,default_value_t=3,value_parser=clap::value_parser!(u32).range(1..=20))]
    takes: u32,
    #[arg(long,default_value="auto",value_parser=["auto","cpu"])]
    device: String,
    #[arg(long, value_enum)]
    review_script: Option<Review>,
    #[arg(long, value_enum)]
    review_storyboard: Option<Review>,
    #[arg(long, value_enum)]
    review_voice: Option<Review>,
    #[arg(long, value_enum)]
    review_music: Option<Review>,
    #[arg(long, value_enum)]
    review_cut: Option<Review>,
}
fn run(cli: Cli) -> Result<Value> {
    match cli.command {
        Command::Film { action: Film::Draft {action: Draft::Validate{project,input}} } =>
            rw_core::draft::validate_file(&project,&input),
        Command::Film { action: Film::Draft { action: Draft::Archive { project, reviewed_revision } } } => {
            rw_core::draft::archive_legacy(&mut Project::open(&project)?, &reviewed_revision)?;
            Ok(json!({"ok":true,"status":"archived","draft_revision":reviewed_revision}))
        }
        Command::Film { action: Film::Scenes { action: Scenes::Preset { project, name, params, scene_id } } } =>
            rw_core::presets::expand(&Project::open(&project)?, &name, &serde_json::from_str(&params)?, scene_id.as_deref()),
        Command::Film { action: Film::Scenes { action: Scenes::Upgrade { project, reviewed_revision } } } =>
            rw_core::presets::upgrade(&mut Project::open(&project)?, &reviewed_revision),
        Command::Looks { action } => action.run(rw_core::design::Kind::Look),
        Command::Brands { action } => action.run(rw_core::design::Kind::Brand),
        Command::Film { action: Film::Style { action } } => action.run(),
        Command::Assets { action } => action.run(),
        Command::Timeline { action } => action.run(),
        Command::Film { action: Film::Scenes { action: Scenes::Validate { project, input } } } => {
            rw_core::scenes::validate(&project, input.as_deref())
        }
        Command::Film { action: Film::MixPreview { project, ffmpeg } } => {
            child::contain_this_run()?;
            let ffmpeg = film::program(ffmpeg.as_deref(), "ffmpeg")?;
            let _pin = rw_core::dirs::pin_sidecar(&ffmpeg, "ffmpeg")?;
            join::mix_preview(&mut Project::open(&project)?, &ffmpeg)
        }
        Command::Music { action } => action.run(),
        Command::WriterTool { project } => Ok(rw_core::writer_tool::dispatch(&project, std::io::stdin().lock())),
        Command::DirectorTool { project } => Ok(rw_core::director::dispatch_with(
            &project,
            std::io::stdin().lock(),
            director_production,
        )),
        Command::Edit {
            command,
            project,
            args,
        } => {
            let report = rw_core::edit(
                &project,
                &command,
                serde_json::from_str(&args).context("edit args must be JSON")?,
            )?;
            let mut reply = serde_json::to_value(report)?;
            reply["ok"] = json!(true);
            reply["command"] = json!(command);
            Ok(reply)
        }
        Command::Film { action: Film::PostText { project, destinations } } => {
            child::contain_this_run()?;
            rw_core::post::draft(&Project::open(&project)?, &destinations)
        }
        Command::Film { action: Film::Mix { project, settings } } => {
            rw_core::mix::configure(&mut Project::open(&project)?, settings.as_deref())
        }
        Command::Film {
            action: Film::Format { project, aspect_ratio },
        } => rw_core::format::inspect_or_set(&Project::open(&project)?, aspect_ratio.as_deref()),
        Command::Film { action: Film::Captions { project } } => {
            child::contain_this_run()?;
            let mut p = Project::open(&project)?;
            let mut outputs = p.outputs()?;
            outputs.prepare_render()?;
            let settings = rw_core::review::NarrationInputs::for_script(&p, &p.script()?)?;
            rw_core::captions::generate(&mut p, &settings, true)
        }
        Command::Film {
            action: Film::Review { project, stage },
        } => if stage=="script" {rw_core::draft::review(&Project::open(&project)?)} else {rw_core::review::inspect(&project, &stage)},
        Command::Film {
            action: Film::LineTake(args),
        } => {
            child::contain_this_run()?;
            rw_core::additional_take(
                &args.project,
                &args.scene_id,
                &args.sentence_id,
                &args.written_sha256,
                args.seed,
                |scratch, identity| film::generate_line_take(&args, scratch, identity),
            )
        }
        Command::Film {
            action: Film::Make(make),
        } => {
            child::contain_this_run()?;
            let provider = make.provider.map(Provider::name);
            let (mut project, finished) = if let Some(id) = &make.continue_request {
                let (project, receipt) = Project::open_for_handoff(&make.project, id, provider, make.library.as_deref())?;
                (project, Some(receipt))
            } else {
                (Project::open_for_make(&make.project, make.resume_request.as_deref(), provider)?, None)
            };
            let mut admitted = make.resume_request.is_none() && finished.is_none();
            let result = film::make(&mut project, &make, finished, || admitted = true);
            if let Err(e) = &result && admitted && project.holds_stage_lock()
                && !e.is::<rw_agents::film::StaleWriterRequest>()
                && project.state.stages.values().any(|s| s.status == "running") {
                for stage in project
                    .state
                    .stages
                    .values_mut()
                    .filter(|s| s.status == "running")
                {
                    stage.status = "failed".into();
                    stage.report = json!({"message":format!("{e:#}")});
                }
                project.save()?;
            }
            result
        }
    }
}
fn director_production(project: &mut Project, command: &str, args: &Value) -> Result<Value> {
    // These paths come from the installed host. Tool arguments only select film features.
    let configured = |key: &str| std::env::var_os(key).map(PathBuf::from);
    child::contain_this_run()?;
    match command {
        "mix_preview" => {
            let ffmpeg = film::program(configured("RW_FFMPEG_EXE").as_deref(),"ffmpeg")?;
            let _pin = rw_core::dirs::pin_sidecar(&ffmpeg,"ffmpeg")?;
            join::mix_preview(project,&ffmpeg)
        }
        "render_film" => {
            if project.state.pending_draft.is_some() {return rw_core::draft::review(project);}
            let brief = project::project_hash(&project.dir.join("brief.md"))?;
            anyhow::ensure!(project.dir.join("script.json").is_file() && project.state.stages.get("script")
                .is_some_and(|s|s.inputs==brief && matches!(s.status.as_str(),"done"|"awaiting_review")),
                "Draft the current brief and review its script before requesting a render.");
            let value = args["captions"].as_str().unwrap_or("off");
            let parsed=Cli::try_parse_from([std::ffi::OsStr::new("rw"),"film".as_ref(),"make".as_ref(),
                project.dir.as_os_str(),"--captions".as_ref(),value.as_ref()])?;
            let Command::Film {action:Film::Make(mut make)}=parsed.command else {unreachable!()};
            make.ffmpeg=configured("RW_FFMPEG_EXE");
            make.render_helper=std::env::var("RW_RENDER_HELPER").ok();
            make.motion=configured("RW_MOTION_EXE");
            make.voice=configured("RW_VOICE_EXE");
            make.weights=configured("RW_MING_WEIGHTS");
            make.anchor=configured("RW_CHARLOTTE_ANCHOR");
            child::tool_reply(||film::make(project,&make, None, || ()))
        }
        _ => anyhow::bail!("Unknown production tool."),
    }
}
fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) if e.use_stderr() => {
            println!(
                "{}",
                json!({"ok":false,"code":"usage","message":e.to_string()})
            );
            return ExitCode::from(2);
        }
        Err(e) => {
            print!("{e}");
            return ExitCode::SUCCESS;
        }
    };
    match run(cli) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            if e.is::<rw_core::draft::UnsavedReview>() {
                println!("{}", json!({"ok":false,"code":"draft_review_save_failed","message":format!("{e:#}")}));
                return ExitCode::FAILURE;
            }
            if e.is::<rw_agents::film::UnreadableWriterHandoff>() {
                println!("{}", json!({"ok":false,"code":"draft_review_read_failed","message":rw_agents::film::UnreadableWriterHandoff.to_string()}));
                return ExitCode::FAILURE;
            }
            if e.is::<rw_agents::film::StaleWriterHandoff>() {
                println!("{}", json!({"ok":false,"code":"stale_writer_handoff","message":rw_agents::film::StaleWriterHandoff.to_string()}));
                return ExitCode::FAILURE;
            }
            if e.is::<rw_agents::film::StaleWriterRequest>() {
                println!("{}", json!({"ok":false,"code":"stale_writer_request","message":e.to_string()}));
                return ExitCode::FAILURE;
            }
            if let Some(invalid) = e.downcast_ref::<rw_core::draft::Invalid>() {
                println!("{}", invalid.reply());
                return ExitCode::FAILURE;
            }
            if let Some(legacy) = e.downcast_ref::<rw_core::draft::LegacyReviewInputs>() {
                println!("{}", json!({"ok":false,"code":"legacy_review_inputs",
                    "draft_revision":legacy.revision,"message":legacy.to_string()}));
                return ExitCode::FAILURE;
            }
            if let Some(invalid) = e.downcast_ref::<rw_core::scenes::Invalid>() {
                println!("{}", invalid.reply());
                return ExitCode::FAILURE;
            }
            println!(
                "{}",
                json!({"ok":false,"code":"film_error","message":format!("{e:#}")})
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command line as a shell splits it: spaces, with "double quotes" holding a part together.
    fn split(line: &str) -> Vec<String> {
        let (mut out, mut part, mut quoted) = (Vec::new(), String::new(), false);
        for c in line.chars() {
            match c {
                '"' => quoted = !quoted,
                ' ' if !quoted => {
                    if !part.is_empty() {
                        out.push(std::mem::take(&mut part));
                    }
                }
                c => part.push(c),
            }
        }
        if !part.is_empty() {
            out.push(part);
        }
        out
    }

    /// Every command the interview recipe gives the film's chat is one this program takes, with
    /// those options (0.9.2 r1: the recipe named its look and short tools by two git branches,
    /// which nothing can run).
    #[test]
    fn the_interview_recipes_commands_are_real() {
        let recipe = include_str!("../../../docs/INTERVIEW.md");
        let mut seen = Vec::new();
        for row in recipe.lines().filter(|l| l.starts_with("| `rw ")) {
            let cell = row.trim_start_matches("| `").split('`').next().unwrap();
            // [--replace] marks an option that may be left out: with them all, the line must still parse.
            let line: String = cell.chars().filter(|c| *c != '[' && *c != ']').collect();
            let args = split(&line);
            if let Err(e) = Cli::try_parse_from(&args) {
                panic!("INTERVIEW.md gives `{line}`, which rw doesn't take: {e}");
            }
            seen.push(args[2].clone());
        }
        assert_eq!(seen, ["sentences", "cut", "joins", "look", "short"], "the recipe's table of commands");
        // Wherever the recipe says `rw timeline <something>`, that something is one of them.
        for said in recipe.split("`rw timeline ").skip(1) {
            let sub: String = said.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            assert!(seen.contains(&sub), "INTERVIEW.md names `rw timeline {sub}`, which is not a command");
        }
        assert!(!recipe.contains("feat/") && !recipe.contains("the per-clip LUT tool") && !recipe.contains("the portrait-short tool"), "the recipe names a tool that is not a command");
    }
}
