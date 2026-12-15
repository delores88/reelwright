//! Where the film engine's parts are on this computer: the one settings
//! function the Studio uses before it runs anything.
//!
//! `rw film make` needs seven parts (docs/SLICE.md): `rw.exe`, the writer
//! (`rw-agents.exe`), the narrator (`rw-voice.exe`), motion (`rw-motion.exe`),
//! `ffmpeg.exe`, the Ming-3.0-tts weights folder and the Charlotte anchor.
//! The Codex or Claude CLI is found too, for the script stage.
//!
//! Each part is looked for in this order, and the first that exists wins:
//! 1. an environment variable (`RW_EXE`, `RW_AGENTS_EXE`, `RW_VOICE_EXE`,
//!    `RW_MOTION_EXE`, `RW_FFMPEG_EXE`, `RW_MING_WEIGHTS`, `RW_CHARLOTTE_ANCHOR`);
//! 2. `engine.json` in the app's settings folder (`{"voice": "D:\\...\\rw-voice.exe", ...}`);
//! 3. signed first-launch component paths for models and FFmpeg, then the installer's `bin\` and `models\` folders beside the app's resources;
//! 4. beside `reelwright.exe`;
//! 5. the developer builds, exactly the programs the S9 acceptance run used
//!    (`spikes/s9-core/acceptance.json`): the shared `DeloresStudio\target` folder
//!    under `%LOCALAPPDATA%`, and the S9 fix builds under the home folder. Never a
//!    drive path written into the app: FFmpeg and the Ming weights have no developer
//!    place, so a developer names them with `RW_FFMPEG_EXE` and `RW_MING_WEIGHTS`;
//! 6. `ffmpeg.exe` only: the `PATH`.
//!
//! Nothing is downloaded or installed here. A missing part is an error card
//! that names every missing part and every place that was looked in.

#[allow(dead_code)]
#[path = "../../bundled-voice.rs"]
mod bundled_voice;
use crate::StudioError;
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// The places to look, filled in by the app (or a test harness).
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// The installer's resource folder (it holds `bin\` and, later, `models\`).
    pub resources: Option<PathBuf>,
    /// Actual running host version, including prerelease, for the signed registry.
    pub app_version: Option<String>,
    /// The folder `reelwright.exe` runs from.
    pub beside: Option<PathBuf>,
    /// `engine.json`, the user's or developer's own list of parts.
    pub engine_json: Option<PathBuf>,
    /// `%LOCALAPPDATA%`, `%APPDATA%`: for the developer builds and the Codex CLI.
    pub local_app_data: Option<PathBuf>,
    pub app_data: Option<PathBuf>,
    /// Look in the developer builds on the development laptop too (rule 6).
    pub developer: bool,
}

impl Places {
    pub fn with_app_version(mut self, version: impl Into<String>) -> Self {
        self.app_version = Some(version.into());
        self
    }
    /// The places a plain process sees: environment folders, beside this exe.
    pub fn from_env(resources: Option<PathBuf>, engine_json: Option<PathBuf>) -> Self {
        Self {
            resources,
            app_version: None,
            beside: std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)),
            engine_json,
            local_app_data: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
            app_data: std::env::var_os("APPDATA").map(PathBuf::from),
            developer: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exe,
    /// A folder that must hold these files.
    Dir(&'static [&'static str]),
    File,
}

struct Part {
    key: &'static str,
    /// What the part is, in plain words, for the error card.
    what: &'static str,
    /// The file or folder name looked for in the app's own folders.
    name: &'static str,
    env: &'static str,
    kind: Kind,
    /// Sub-folder of the installer's resources.
    bundled: &'static str,
    /// Developer locations, relative to `%LOCALAPPDATA%` (`L:`), or absolute.
    developer: &'static [&'static str],
}

const MING: &str = "Ming-3.0-tts-0.5B";
/// The Claude app's package-local copy of `%LOCALAPPDATA%` (Windows redirects
/// Claude's sandboxed writes there), where its developer builds land.
const CLAUDE_PKG: &str = "L:Packages/AnthropicPBC.Claude_fnn82j28hfe8t/LocalCache/Local/";

/// The narrator and motion builds the S9 review fixes were accepted with
/// (spikes/s9-core/fix-evidence: rw-motion d8455b69..., which writes the
/// receipt digest the fixed rw-core checks before joining), in the developer's home folder.
const S9_FIXED_MOTION: &str = "~:worktrees/reelwright-backend/s9-fix-evidence/tested-bin/rw-motion.exe";
const S9_FIXED_VOICE: &str = "~:worktrees/reelwright-backend/s9-fix-evidence/tested-bin/rw-voice.exe";

const PARTS: [Part; 7] = [
    Part {
        key: "rw",
        what: "the film engine (rw.exe)",
        name: "rw.exe",
        env: "RW_EXE",
        kind: Kind::Exe,
        bundled: "bin",
        developer: &["L:DeloresStudio/target/release/rw.exe", "L:DeloresStudio/target/debug/rw.exe"],
    },
    Part {
        key: "agents",
        what: "the script writer (rw-agents.exe)",
        name: "rw-agents.exe",
        env: "RW_AGENTS_EXE",
        kind: Kind::Exe,
        bundled: "bin",
        developer: &["L:DeloresStudio/target/release/rw-agents.exe", "L:DeloresStudio/target/debug/rw-agents.exe"],
    },
    Part {
        key: "voice",
        what: "the narrator (rw-voice.exe)",
        name: "rw-voice.exe",
        env: "RW_VOICE_EXE",
        kind: Kind::Exe,
        bundled: "bin",
        developer: &[S9_FIXED_VOICE, "L:DeloresStudio/target/release/rw-voice.exe"],
    },
    Part {
        key: "motion",
        what: "the motion renderer (rw-motion.exe)",
        name: "rw-motion.exe",
        env: "RW_MOTION_EXE",
        kind: Kind::Exe,
        bundled: "bin",
        developer: &[S9_FIXED_MOTION, "L:DeloresStudio/target/release/rw-motion.exe"],
    },
    Part {
        key: "ffmpeg",
        what: "FFmpeg (ffmpeg.exe)",
        name: "ffmpeg.exe",
        env: "RW_FFMPEG_EXE",
        kind: Kind::Exe,
        bundled: "bin",
        developer: &[],
    },
    Part {
        key: "weights",
        what: "the narrator's voice model (Ming-3.0-tts weights)",
        name: MING,
        env: "RW_MING_WEIGHTS",
        kind: Kind::Dir(&["model.safetensors", "tokenizer.json"]),
        bundled: "models",
        developer: &[],
    },
    Part {
        key: "anchor",
        what: "the narrator's voice (the Charlotte anchor)",
        name: "charlotte.preset.json",
        env: "RW_CHARLOTTE_ANCHOR",
        kind: Kind::File,
        bundled: "models",
        developer: &[],
    },
];

/// Every part `rw film make` needs, found.
#[derive(Debug, Clone, Serialize)]
pub struct Tools {
    pub rw: PathBuf,
    pub agents: PathBuf,
    pub voice: PathBuf,
    pub motion: PathBuf,
    pub ffmpeg: PathBuf,
    pub weights: PathBuf,
    pub anchor: PathBuf,
    /// The Codex CLI, when installed. Passed to the writer as `RW_CODEX_EXE`.
    pub codex: Option<PathBuf>,
    /// The Claude Code CLI, when found on the PATH or named. Otherwise the
    /// writer looks in the Claude app's own folders itself.
    pub claude: Option<PathBuf>,
}

/// One part as the Settings view shows it.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    pub key: &'static str,
    pub what: &'static str,
    pub path: Option<String>,
    /// Which rule found it: "environment", "engine.json", "installed", "beside the app", "PATH", "developer build".
    pub from: Option<&'static str>,
    /// FFmpeg only: the found copy's version, when the version floor read it ("9.0.2").
    pub version: Option<String>,
    /// FFmpeg only: the first copy passed over for being older than the floor ("FFmpeg 7.1 on PATH").
    pub too_old: Option<String>,
}

/// The oldest FFmpeg the timeline is measured on. On 7.1 an effect that carries across frames
/// (Stabilize, Noise) changes at a window join; 9.0 and 9.1 keep it unchanged.
const FFMPEG_FLOOR: (u32, u32) = (9, 0);

/// What `ffmpeg -version` says the build is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FfmpegVersion {
    /// As the build names itself, the number alone for a release: "9.1", "9.0.2", "N-118000-g1a2b3c4d5e".
    shown: String,
    /// Major and minor of a numbered release. None for a git or nightly build, which has no number.
    number: Option<(u32, u32)>,
}

impl FfmpegVersion {
    fn below_floor(&self) -> bool {
        self.number.is_some_and(|n| n < FFMPEG_FLOOR)
    }
}

/// Read the first line of `ffmpeg -version`: "ffmpeg version 9.1-essentials_build-www.gyan.dev Copyright ...".
/// Numbered releases are "9.1", "9.0.2-full_build", "7.1" and, from BtbN, "n7.1.1-6-g…"; BtbN's
/// nightlies ("N-118000-g…") and gyan.dev's git builds ("2025-11-03-git-…") carry no number.
fn parse_ffmpeg_version(banner: &str) -> Option<FfmpegVersion> {
    let line = banner.lines().next()?.trim();
    let rest = line.get(..15).filter(|p| p.eq_ignore_ascii_case("ffmpeg version "))?;
    let token = line[rest.len()..].split_whitespace().next()?;
    let digits = token.strip_prefix('n').filter(|r| r.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(token);
    let lead = &digits[..digits.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(digits.len())];
    // A part of one to three digits: the git date's "2025" is no major version.
    let part = |s: Option<&str>| s.filter(|s| (1..=3).contains(&s.len())).and_then(|s| s.parse::<u32>().ok());
    let mut parts = lead.split('.');
    let number = match (part(parts.next()), part(parts.next())) {
        (Some(major), Some(minor)) => Some((major, minor)),
        _ => None,
    };
    let shown = if number.is_some() { lead.trim_end_matches('.') } else { token };
    Some(FfmpegVersion { shown: shown.to_owned(), number })
}

/// Run `ffmpeg -version` once per copy (its path, size and time; a replaced copy is read again),
/// without a console window, giving up after five seconds. None when it doesn't run or doesn't
/// say a version: such a copy is used as before.
fn ffmpeg_version(path: &Path) -> Option<FfmpegVersion> {
    use std::{
        io::Read,
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        sync::{Mutex, OnceLock},
        time::{Duration, Instant, SystemTime},
    };
    type Key = (PathBuf, u64, Option<SystemTime>);
    static SEEN: OnceLock<Mutex<BTreeMap<Key, Option<FfmpegVersion>>>> = OnceLock::new();
    let meta = fs::metadata(path).ok()?;
    let key = (path.to_path_buf(), meta.len(), meta.modified().ok());
    let seen = SEEN.get_or_init(Default::default);
    if let Some(known) = seen.lock().ok().and_then(|s| s.get(&key).cloned()) {
        return known;
    }
    let read = || -> Option<FfmpegVersion> {
        let mut child = Command::new(path)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = (&mut out).take(64 * 1024).read_to_end(&mut bytes);
            bytes
        });
        let start = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if start.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
        parse_ffmpeg_version(&String::from_utf8_lossy(&reader.join().ok()?))
    };
    let version = read();
    if let Ok(mut s) = seen.lock() {
        s.insert(key, version.clone());
    }
    version
}

/// Where a passed-over FFmpeg was, in the words of a missing part's card and the setup screen.
fn place_words(from: &str) -> &'static str {
    match from {
        "installed" => "in Reelwright's install folder",
        "beside the app" => "beside Reelwright",
        _ => "on PATH",
    }
}

fn usable(path: &Path, kind: Kind) -> bool {
    match kind {
        Kind::Exe | Kind::File => path.is_file(),
        Kind::Dir(needs) => path.is_dir() && needs.iter().all(|f| path.join(f).is_file()),
    }
}

fn engine_json(places: &Places) -> BTreeMap<String, String> {
    let Some(file) = places.engine_json.as_ref() else { return BTreeMap::new() };
    let Ok(text) = fs::read_to_string(file) else { return BTreeMap::new() };
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else { return BTreeMap::new() };
    map.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_owned()))).collect()
}

/// A developer build's path: `L:` is under `%LOCALAPPDATA%`, `~:` under the user's home folder.
/// Anything else is no place at all: the app never looks at a drive path written into it.
fn developer_path(places: &Places, spec: &str) -> Option<PathBuf> {
    if let Some(rest) = spec.strip_prefix("~:") {
        return std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(rest));
    }
    spec.strip_prefix("L:").and_then(|rest| places.local_app_data.as_ref().map(|l| l.join(rest)))
}

fn on_path(name: &str) -> Option<PathBuf> {
    on_path_all(name).into_iter().next()
}

/// Every copy on the PATH, in its order: an FFmpeg below the floor gives way to the next one.
fn on_path_all(name: &str) -> Vec<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else { return Vec::new() };
    let mut out: Vec<PathBuf> = Vec::new();
    for p in std::env::split_paths(&path).filter(|p| p.is_absolute()).map(|p| p.join(name)).filter(|p| p.is_file()) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

enum Registry {
    Missing,
    Invalid,
    Active(BTreeMap<String, PathBuf>, ActiveSet),
}

/// The component store's active set, as the installed manager reports it
/// (`locate`): its catalog generation and digest, and each component's version.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveSet {
    pub generation: Option<u64>,
    pub catalog_sha256: Option<String>,
    /// Component id to the version installed for it (the last folder of `installed/<id>/<version>`).
    pub versions: BTreeMap<String, String>,
}

/// Ask the installed sibling manager to authenticate the active catalog and
/// resolve its relative roles. Never search PATH for the component manager.
fn component_paths(places: &Places) -> Registry {
    use std::os::windows::process::CommandExt;
    let Some(local) = places.local_app_data.as_ref() else {
        return Registry::Missing;
    };
    let store = local.join("Reelwright/components");
    if !store.join("registry/state.json").is_file() {
        return Registry::Missing;
    }
    // RW_COMPONENTS_EXE names a developer's build of the manager, as engine_setup does.
    let manager = std::env::var_os("RW_COMPONENTS_EXE")
        .map(PathBuf::from)
        .into_iter()
        .chain(places.resources.iter().map(|r| r.join("bin/rw-components.exe")))
        .chain(places.beside.iter().map(|d| d.join("rw-components.exe")))
        .find(|p| p.is_absolute() && p.is_file());
    let (Some(manager), Some(version)) = (manager, places.app_version.as_deref()) else {
        return Registry::Invalid;
    };
    let Ok(answer) = std::process::Command::new(manager)
        .args(["--app-version", version, "locate"])
        .arg(store)
        .creation_flags(0x08000000)
        .output()
    else {
        return Registry::Invalid;
    };
    if !answer.status.success() {
        return Registry::Invalid;
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Active {
        runtime_files: BTreeMap<String, PathBuf>,
        bundled_anchor: Option<PathBuf>,
        #[serde(default)]
        generation: Option<u64>,
        #[serde(default)]
        catalog_sha256: Option<String>,
        #[serde(default)]
        components: BTreeMap<String, PathBuf>,
    }
    let Ok(mut active) = serde_json::from_slice::<Active>(&answer.stdout) else {
        return Registry::Invalid;
    };
    // A manager-reported bundled preset is verified again below at its installed location.
    if active.bundled_anchor.is_some() {
        active.runtime_files.remove("anchor");
    }
    let set = ActiveSet {
        generation: active.generation,
        catalog_sha256: active.catalog_sha256,
        versions: active.components.iter().filter_map(|(id, dir)| Some((id.clone(), dir.file_name()?.to_string_lossy().into_owned()))).collect(),
    };
    Registry::Active(active.runtime_files, set)
}

fn find_part(
    part: &Part,
    places: &Places,
    json: &BTreeMap<String, String>,
    active: &Registry,
) -> (Option<PathBuf>, Option<&'static str>, Vec<String>) {
    let p = pick(part, places, json, active);
    (p.path, p.from, p.looked)
}

/// What [`pick`] found, every place it looked, and for FFmpeg what the version floor saw.
struct Pick {
    path: Option<PathBuf>,
    from: Option<&'static str>,
    looked: Vec<String>,
    version: Option<String>,
    too_old: Option<String>,
}

fn pick(part: &Part, places: &Places, json: &BTreeMap<String, String>, active: &Registry) -> Pick {
    let mut looked = Vec::new();
    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(v) = std::env::var_os(part.env) {
        candidates.push((PathBuf::from(v), "environment"));
    }
    if let Some(v) = json.get(part.key) {
        candidates.push((PathBuf::from(v), "engine.json"));
    }
    if let Registry::Active(files, _) = active
        && let Some(path) = files.get(part.key)
    {
        candidates.push((path.clone(), "component store"));
    }
    if part.key == "anchor" {
        let directories = places
            .beside
            .iter()
            .cloned()
            .chain(places.resources.iter().map(|r| r.join("bin")))
            .chain(places.resources.iter().cloned());
        for dir in directories {
            if let Ok(preset) = bundled_voice::bundled(&dir) {
                candidates.push((preset.path, "bundled preset"));
                break;
            }
            looked.push(crate::library::display(&dir.join(bundled_voice::RELATIVE)));
        }
    }
    // Explicit overrides remain available. Once managed, missing roles must
    // not silently fall through to unrelated local installs, PATH or developer builds.
    let managed = part.key == "anchor"
        || (!matches!(active, Registry::Missing) && matches!(part.key, "weights" | "ffmpeg"));
    if !managed {
        if let Some(r) = &places.resources {
            candidates.push((r.join(part.bundled).join(part.name), "installed"));
        }
        if let Some(b) = &places.beside {
            candidates.push((b.join(part.name), "beside the app"));
        }
        for spec in part.developer.iter().filter(|_| places.developer) {
            if let Some(p) = developer_path(places, spec) {
                candidates.push((p, "developer build"));
            }
            // The same developer build as the Claude app's sandbox stores it.
            if let (Some(rest), Some(l)) = (spec.strip_prefix("L:"), places.local_app_data.as_ref())
            {
                candidates.push((l.join(&CLAUDE_PKG[2..]).join(rest), "developer build"));
            }
        }
        // Last, ffmpeg on the PATH (after the developer builds, so a developer's
        // pinned FFmpeg wins over whichever one another tool put on the PATH).
        if part.key == "ffmpeg" {
            candidates.extend(on_path_all(part.name).into_iter().map(|p| (p, "PATH")));
        }
    }
    let mut too_old = None;
    for (path, from) in candidates {
        if path.is_absolute() && usable(&path, part.kind) {
            // An FFmpeg that came with nobody's say-so (the install folder, beside the app, the
            // PATH) must be 9.0 or later. One named in the environment or engine.json, and the
            // component store's, are used as they are.
            let floored = part.key == "ffmpeg" && matches!(from, "installed" | "beside the app" | "PATH");
            let version = if floored { ffmpeg_version(&path) } else { None };
            if let Some(old) = version.as_ref().filter(|v| v.below_floor()) {
                let what = format!("FFmpeg {} {}", old.shown, place_words(from));
                looked.push(format!("{} ({what} is older than {}.{})", crate::library::display(&path), FFMPEG_FLOOR.0, FFMPEG_FLOOR.1));
                too_old.get_or_insert(what);
                continue;
            }
            return Pick { path: Some(path), from: Some(from), looked, version: version.map(|v| v.shown), too_old };
        }
        looked.push(crate::library::display(&path));
    }
    Pick { path: None, from: None, looked, version: None, too_old }
}

/// Every part and where it was found, for Settings and for error cards.
pub fn report(places: &Places) -> Vec<Found> {
    report_with_active(places).0
}

/// [`report`], and the component store's active set when the manager could
/// read one (first launch compares it with the catalog it offers).
pub fn report_with_active(places: &Places) -> (Vec<Found>, Option<ActiveSet>) {
    let json = engine_json(places);
    let active = component_paths(places);
    let mut out: Vec<Found> = PARTS
        .iter()
        .map(|part| {
            let p = pick(part, places, &json, &active);
            Found { key: part.key, what: part.what, path: p.path.map(|p| crate::library::display(&p)), from: p.from, version: p.version, too_old: p.too_old }
        })
        .collect();
    // The pronunciation ranker ships in the installer's bin\ too (engine-programs.json); Voice review needs it.
    let (path, from, _) = find_part(&PRONOUNCE, places, &json, &Registry::Missing);
    out.push(Found { key: PRONOUNCE.key, what: PRONOUNCE.what, path: path.map(|p| crate::library::display(&p)), from, version: None, too_old: None });
    let codex = codex(places);
    out.push(Found { key: "codex", what: "the Codex CLI (for scripts by Codex)", from: codex.as_ref().map(|_| "installed"), path: codex.map(|p| crate::library::display(&p)), version: None, too_old: None });
    let set = match active {
        Registry::Active(_, set) => Some(set),
        _ => None,
    };
    (out, set)
}

/// FFmpeg isn't here when the edit's render or an artifact's preview needs it (none found, or
/// only copies older than 9.0). The edit's note shows the title and the detail: "FFmpeg isn't
/// set up yet. Reelwright needs FFmpeg 9.0 or later. Tools > Download voice and video tools installs it."
pub fn ffmpeg_not_set_up() -> StudioError {
    StudioError::new(
        "engine",
        "FFmpeg isn't set up yet",
        "Reelwright needs FFmpeg 9.0 or later. Tools > Download voice and video tools installs it.",
        "Open Tools > Download voice and video tools and press Download.",
    )
}

/// Find one part by its key (`"ffmpeg"`, `"voice"`, ...).
pub fn find(places: &Places, key: &str) -> Result<PathBuf, StudioError> {
    let json = engine_json(places);
    let active = component_paths(places);
    let part = PARTS.iter().find(|p| p.key == key).ok_or_else(|| StudioError::new("engine", "Unknown engine part", format!("\"{key}\" is not a part of the film engine."), "This is a bug in Reelwright."))?;
    let (path, _, looked) = find_part(part, places, &json, &active);
    path.ok_or_else(|| missing(&[(part, looked)]))
}

/// Parts a creative session can use independently, even when a voice model or another tool is missing.
pub(crate) fn creative_parts(places: &Places) -> BTreeMap<String, PathBuf> {
    let json = engine_json(places);
    let active = component_paths(places);
    let mut parts = BTreeMap::new();
    for part in PARTS.iter().filter(|p| p.key != "agents") {
        if let (Some(path), _, _) = find_part(part, places, &json, &active) {
            parts.insert(part.key.to_owned(), path);
        }
    }
    let blender = Part {
        key: "blender", what: "Blender", name: "blender.exe", env: "RW_BLENDER_EXE",
        kind: Kind::Exe, bundled: "bin", developer: &[],
    };
    let installed = find_part(&blender, places, &json, &active).0
        .or_else(|| on_path("blender.exe"))
        .or_else(|| {
            // Blender's installer puts it in Program Files, or in the user's own Programs folder
            // when installed for one user; the newest version wins.
            let vendors = [
                std::env::var_os("ProgramFiles").map(|p| PathBuf::from(p).join("Blender Foundation")),
                std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs").join("Blender Foundation")),
            ];
            vendors.into_iter().flatten().filter(|v| v.is_absolute()).flat_map(|vendor| {
                std::fs::read_dir(vendor).into_iter().flatten().flatten().filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    let version = name.strip_prefix("Blender ")?.split('.')
                        .map(str::parse::<u32>).collect::<Result<Vec<_>, _>>().ok()?;
                    let exe = entry.path().join("blender.exe");
                    exe.is_file().then_some((version, exe))
                })
            }).max().map(|(_, exe)| exe)
        });
    if let Some(exe) = installed { parts.insert("blender".to_owned(), exe); }
    for (key, name) in [("node", "node.exe"), ("python", "python.exe"), ("ssh", "ssh.exe")] {
        let path = on_path(name).or_else(|| match key {
            "python" => on_path("py.exe"),
            "ssh" => std::env::var_os("SystemRoot").map(PathBuf::from)
                .map(|root| root.join("System32/OpenSSH/ssh.exe")).filter(|p| p.is_absolute() && p.is_file()),
            _ => None,
        });
        if let Some(path) = path { parts.insert(key.into(), path); }
    }
    parts
}

/// The pronunciation ranker (`rw-pronounce.exe`, crates/rw-pronounce): not a
/// part of `rw film make`, so looked for on its own, in the same places
/// (`RW_PRONOUNCE_EXE`, engine.json's "pronounce", the installer's `bin\`,
/// where tools/release/engine-programs.json stages it, beside the app, the
/// developer build).
const PRONOUNCE: Part = Part {
    key: "pronounce",
    what: "the pronunciation ranker (rw-pronounce.exe)",
    name: "rw-pronounce.exe",
    env: "RW_PRONOUNCE_EXE",
    kind: Kind::Exe,
    bundled: "bin",
    developer: &["L:DeloresStudio/target/release/rw-pronounce.exe"],
};
pub fn pronounce(places: &Places) -> Result<PathBuf, StudioError> {
    let (path, _, looked) = find_part(&PRONOUNCE, places, &engine_json(places), &Registry::Missing);
    path.ok_or_else(|| missing(&[(&PRONOUNCE, looked)]))
}

/// Every part `rw film make` needs. The one function the Studio calls before
/// it starts the engine; its error names every part that is missing.
pub fn resolve(places: &Places) -> Result<Tools, StudioError> {
    let json = engine_json(places);
    let active = component_paths(places);
    let mut found = BTreeMap::new();
    let mut gaps = Vec::new();
    for part in &PARTS {
        match find_part(part, places, &json, &active) {
            (Some(p), _, _) => {
                found.insert(part.key, p);
            }
            (None, _, looked) => gaps.push((part, looked)),
        }
    }
    if !gaps.is_empty() {
        return Err(missing(&gaps));
    }
    let mut take = |k: &str| found.remove(k).unwrap_or_default();
    Ok(Tools {
        rw: take("rw"),
        agents: take("agents"),
        voice: take("voice"),
        motion: take("motion"),
        ffmpeg: take("ffmpeg"),
        weights: take("weights"),
        anchor: take("anchor"),
        codex: codex(places),
        claude: std::env::var_os("RW_CLAUDE_EXE").map(PathBuf::from).filter(|p| p.is_file()).or_else(|| on_path("claude.exe")),
    })
}

fn missing(gaps: &[(&Part, Vec<String>)]) -> StudioError {
    let names: Vec<&str> = gaps.iter().map(|(p, _)| p.what).collect();
    let looked: Vec<String> = gaps.iter().map(|(p, l)| format!("{}: {}", p.name, if l.is_empty() { "nowhere to look".to_owned() } else { l.join("; ") })).collect();
    let vars: Vec<&str> = gaps.iter().map(|(p, _)| p.env).collect();
    StudioError::new(
        "engine",
        if gaps.len() == 1 { "A part of the film engine is missing".to_owned() } else { format!("{} parts of the film engine are missing", gaps.len()) },
        format!("Reelwright could not find {}. Looked in: {}.", names.join(", "), looked.join(" | ")),
        format!("Reinstall Reelwright. On a developer computer, name each part in engine.json in Reelwright's settings folder, or set {}.", vars.join(", ")),
    )
}

/// The Codex CLI: `RW_CODEX_EXE`, the `PATH`, the Codex app's own copy (the
/// newest), then the npm package's native binary.
pub fn codex(places: &Places) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RW_CODEX_EXE").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_file()) {
        return Some(p);
    }
    if let Some(p) = on_path("codex.exe") {
        return Some(p);
    }
    if let Some(local) = &places.local_app_data {
        let bin = local.join("OpenAI").join("Codex").join("bin");
        let newest = fs::read_dir(&bin)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("codex.exe"))
            .filter(|p| p.is_file())
            .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
        if newest.is_some() {
            return newest;
        }
    }
    let npm = places
        .app_data
        .as_ref()?
        .join("npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe");
    npm.is_file().then_some(npm)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A developer build named from the home folder (`~:`) is looked for there, under no one's name.
    #[test]
    fn a_developer_build_in_the_home_folder_is_found_there() {
        let home = PathBuf::from(std::env::var_os("USERPROFILE").expect("a home folder"));
        assert_eq!(developer_path(&Places::default(), S9_FIXED_VOICE), Some(home.join("worktrees/reelwright-backend/s9-fix-evidence/tested-bin/rw-voice.exe")));
        let l = PathBuf::from("C:/local");
        assert_eq!(developer_path(&Places { local_app_data: Some(l.clone()), ..Default::default() }, "L:DeloresStudio/x.exe"), Some(l.join("DeloresStudio/x.exe")));
    }

    /// Every developer build is under `%LOCALAPPDATA%` (`L:`) or the home folder (`~:`): none is a
    /// drive path written into the app, and a spec that is one finds nothing.
    #[test]
    fn developer_builds_are_never_at_a_drive_path() {
        let l = PathBuf::from("C:/local");
        let places = Places { local_app_data: Some(l.clone()), ..Default::default() };
        for part in PARTS.iter().chain([&PRONOUNCE]) {
            for spec in part.developer {
                assert!(spec.starts_with("L:") || spec.starts_with("~:"), "{}: {spec}", part.key);
            }
        }
        for key in ["ffmpeg", "weights"] {
            assert!(PARTS.iter().find(|p| p.key == key).unwrap().developer.is_empty(), "{key} has a developer place");
        }
        assert_eq!(developer_path(&places, "E:/tools/bin/ffmpeg.exe"), None);
        assert_eq!(developer_path(&places, r"C:\tools\Ming-3.0-tts-0.5B"), None);
        assert_eq!(developer_path(&places, "L:DeloresStudio/x.exe"), Some(l.join("DeloresStudio/x.exe")));
    }

    /// A developer computer names FFmpeg and the Ming weights with `RW_FFMPEG_EXE` and
    /// `RW_MING_WEIGHTS`: both are found from those, and without them neither is found in a
    /// developer place. The lookup reads the process's environment, so the test runs itself again
    /// as a child process with the variables set, then cleared, rather than changing the
    /// environment the other tests read while they run.
    #[test]
    fn a_developer_names_ffmpeg_and_the_weights_with_their_variables() {
        const NAME: &str = "tools::tests::a_developer_names_ffmpeg_and_the_weights_with_their_variables";
        if let Some(mode) = std::env::var_os("RW_TOOLS_TEST_CHILD") {
            let local = PathBuf::from(std::env::var_os("RW_TOOLS_TEST_LOCAL").unwrap());
            let places = Places { local_app_data: Some(local), developer: true, ..Default::default() };
            let rows = report(&places);
            for (key, var) in [("ffmpeg", "RW_FFMPEG_EXE"), ("weights", "RW_MING_WEIGHTS")] {
                let row = rows.iter().find(|r| r.key == key).unwrap();
                if mode == "with" {
                    let want = std::env::var(var).unwrap();
                    assert_eq!((row.path.as_deref(), row.from), (Some(want.as_str()), Some("environment")), "{key}");
                } else {
                    assert_eq!((row.path.as_deref(), row.from), (None, None), "{key} found without {var}");
                    assert!(find(&places, key).is_err(), "{key}");
                }
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (ffmpeg, weights, local, empty) = (dir.path().join("ffmpeg.exe"), dir.path().join(MING), dir.path().join("local"), dir.path().join("empty"));
        fs::write(&ffmpeg, b"MZ").unwrap();
        fs::create_dir_all(&weights).unwrap();
        fs::write(weights.join("model.safetensors"), b"w").unwrap();
        fs::write(weights.join("tokenizer.json"), b"{}").unwrap();
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&empty).unwrap();
        for mode in ["with", "without"] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args([NAME, "--exact", "--test-threads=1", "--nocapture"]).env("RW_TOOLS_TEST_CHILD", mode).env("RW_TOOLS_TEST_LOCAL", &local);
            // Without the variables, no FFmpeg on the PATH either: only a developer place could find one.
            child.env("PATH", &empty).env_remove("RW_FFMPEG_EXE").env_remove("RW_MING_WEIGHTS").env_remove("RW_COMPONENTS_EXE");
            if mode == "with" {
                child.env("RW_FFMPEG_EXE", &ffmpeg).env("RW_MING_WEIGHTS", &weights);
            }
            let out = child.output().unwrap();
            let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(out.status.success() && said.contains("1 passed"), "{mode} the variables:\n{said}");
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("rw-tools-{name}-{}-{nanos}", std::process::id()))
    }

    /// `ffmpeg -version`'s first line as the builds people have print it, and the 9.0 floor.
    #[test]
    fn ffmpeg_versions_are_read_from_the_banner() {
        let v = |banner: &str| parse_ffmpeg_version(banner).map(|v| (v.shown, v.number));
        let numbered = |shown: &str, major, minor| Some((shown.to_owned(), Some((major, minor))));
        let unnumbered = |shown: &str| Some((shown.to_owned(), None));
        assert_eq!(v("ffmpeg version 9.1-essentials_build-www.gyan.dev Copyright (c) 2000-2025 the FFmpeg developers"), numbered("9.1", 9, 1));
        assert_eq!(v("ffmpeg version 7.1 Copyright (c) 2000-2024 the FFmpeg developers\r\nbuilt with gcc 14.2.0 (Rev1, Built by MSYS2 project)"), numbered("7.1", 7, 1));
        assert_eq!(v("ffmpeg version 9.0.2-full_build-www.gyan.dev Copyright (c) 2000-2025 the FFmpeg developers"), numbered("9.0.2", 9, 0));
        // BtbN's release builds put an "n" before the number; its nightlies are "N-" and a count.
        assert_eq!(v("ffmpeg version n7.1.1-6-g48c0f071d4-20250405 Copyright (c) 2000-2025 the FFmpeg developers"), numbered("7.1.1", 7, 1));
        assert_eq!(v("ffmpeg version N-118000-g1a2b3c4d5e-20250101 Copyright (c) 2000-2025 the FFmpeg developers"), unnumbered("N-118000-g1a2b3c4d5e-20250101"));
        // gyan.dev's git builds start with the date.
        assert_eq!(v("ffmpeg version 2025-11-03-git-1a2b3c4d5e-essentials_build-www.gyan.dev Copyright (c) 2000-2025 the FFmpeg developers"), unnumbered("2025-11-03-git-1a2b3c4d5e-essentials_build-www.gyan.dev"));
        assert_eq!(v("ffmpeg version 4.4.2-0ubuntu0.22.04.1 Copyright (c) 2000-2021 the FFmpeg developers"), numbered("4.4.2", 4, 4));
        assert_eq!(v("ffmpeg version 10.0 Copyright"), numbered("10.0", 10, 0));
        // Not FFmpeg's banner, or no version in it: nothing is read, and such a copy is used as before.
        for garbage in ["", "\r\n", "Usage: ffmpeg [options]", "ffmpeg version", "ffmpeg version   ", "error: unrecognized option '-version'", "\u{fffd}\u{fffd}MZ", "ffmpeg"] {
            assert_eq!(v(garbage), None, "{garbage:?}");
        }
        assert_eq!(v("ffmpeg version custom-build Copyright"), unnumbered("custom-build"));
        let below = |banner: &str| parse_ffmpeg_version(banner).unwrap().below_floor();
        for old in ["ffmpeg version 7.1 x", "ffmpeg version 8.1.1 x", "ffmpeg version n7.1.1-6-g48c0f071d4 x", "ffmpeg version 4.4.2-0ubuntu0.22.04.1 x"] {
            assert!(below(old), "{old}");
        }
        for fine in ["ffmpeg version 9.0 x", "ffmpeg version 9.0.2-full_build-www.gyan.dev x", "ffmpeg version 9.1-essentials_build-www.gyan.dev x", "ffmpeg version 10.0 x", "ffmpeg version N-118000-g1a2b3c4d5e x", "ffmpeg version 2025-11-03-git-1a2b3c4d5e x", "ffmpeg version custom-build x"] {
            assert!(!below(fine), "{fine}");
        }
    }

    /// When this test program runs under the name ffmpeg.exe (the tests below link it in as a
    /// stand-in FFmpeg), it answers like FFmpeg: it prints banner.txt from its own folder and
    /// exits, before the test harness starts. Under its own name this does nothing.
    #[used]
    #[unsafe(link_section = ".CRT$XCU")]
    static STAND_IN_FFMPEG: extern "C" fn() = stand_in_ffmpeg;
    extern "C" fn stand_in_ffmpeg() {
        let Ok(exe) = std::env::current_exe() else { return };
        if !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg.exe")) {
            return;
        }
        let banner = fs::read(exe.with_file_name("banner.txt")).unwrap_or_default();
        let mut out = std::io::stdout();
        let _ = std::io::Write::write_all(&mut out, &banner);
        let _ = std::io::Write::flush(&mut out);
        std::process::exit(0);
    }

    /// A stand-in FFmpeg in `dir` whose `-version` says `banner`: this test program, linked (or
    /// copied) there as ffmpeg.exe.
    fn stand_in(dir: &Path, banner: &str) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let exe = dir.join("ffmpeg.exe");
        let me = std::env::current_exe().unwrap();
        if fs::hard_link(&me, &exe).is_err() {
            fs::copy(&me, &exe).unwrap();
        }
        fs::write(dir.join("banner.txt"), banner).unwrap();
        exe
    }

    /// An FFmpeg older than 9.0 in the install folder is passed over for the next copy (here the
    /// one beside the app), and the place it was looked in says its version; the copy used shows
    /// its own. One named in engine.json is used whatever its version. These are real programs
    /// answering `-version`.
    #[test]
    fn an_ffmpeg_older_than_9_is_passed_over_for_the_next() {
        if std::env::var_os("RW_FFMPEG_EXE").is_some() {
            println!("skipped: RW_FFMPEG_EXE is set");
            return;
        }
        let base = scratch("ffmpeg-floor");
        let res = base.join("resources");
        let old = stand_in(&res.join("bin"), "ffmpeg version 7.1 Copyright (c) 2000-2024 the FFmpeg developers\r\nbuilt with gcc 14.2.0\r\n");
        let new = stand_in(&base.join("app"), "ffmpeg version 9.1-essentials_build-www.gyan.dev Copyright (c) 2000-2025 the FFmpeg developers\r\n");
        fs::create_dir_all(base.join("local")).unwrap();
        let places = Places { resources: Some(res.clone()), beside: Some(base.join("app")), local_app_data: Some(base.join("local")), ..Default::default() };
        let ffmpeg = PARTS.iter().find(|p| p.key == "ffmpeg").unwrap();
        let p = pick(ffmpeg, &places, &BTreeMap::new(), &Registry::Missing);
        assert_eq!((p.path.as_deref(), p.from, p.version.as_deref()), (Some(new.as_path()), Some("beside the app"), Some("9.1")));
        assert_eq!(p.too_old.as_deref(), Some("FFmpeg 7.1 in Reelwright's install folder"));
        let said = format!("{} (FFmpeg 7.1 in Reelwright's install folder is older than 9.0)", crate::library::display(&old));
        assert!(p.looked.contains(&said), "{:?}", p.looked);
        let row = report(&places).into_iter().find(|f| f.key == "ffmpeg").unwrap();
        assert_eq!((row.from, row.version.as_deref(), row.too_old.as_deref()), (Some("beside the app"), Some("9.1"), Some("FFmpeg 7.1 in Reelwright's install folder")));
        let json = BTreeMap::from([("ffmpeg".to_owned(), old.to_string_lossy().into_owned())]);
        let named = pick(ffmpeg, &places, &json, &Registry::Missing);
        assert_eq!((named.path.as_deref(), named.from, named.version, named.too_old), (Some(old.as_path()), Some("engine.json"), None, None));
        let _ = fs::remove_dir_all(base);
    }

    /// In a child process with only `dirs` on the PATH and no component store, FFmpeg is found
    /// as `want` says: "missing 7.1" (passed over, and the card names 7.1), "found 9.0.2" (the
    /// first copy on the PATH, with that version shown) or "next 9.0.2" (the second copy, the
    /// first named as 7.1 and too old).
    fn floor_child(name: &str, dirs: &[&Path], want: &str) {
        let local = scratch("ffmpeg-floor-local");
        fs::create_dir_all(&local).unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([name, "--exact", "--test-threads=1", "--nocapture", "--include-ignored"])
            .env("RW_FLOOR_CHILD", want)
            .env("RW_FLOOR_CHILD_LOCAL", &local)
            .env("PATH", std::env::join_paths(dirs).unwrap())
            .env_remove("RW_FFMPEG_EXE")
            .env_remove("RW_COMPONENTS_EXE")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && said.contains("1 passed"), "PATH {dirs:?}, want {want}:\n{said}");
        let _ = fs::remove_dir_all(local);
    }

    /// The child's half of [`floor_child`]: true when this process is that child (and checked).
    fn floor_child_checks() -> bool {
        let Some(want) = std::env::var("RW_FLOOR_CHILD").ok() else { return false };
        let local = PathBuf::from(std::env::var_os("RW_FLOOR_CHILD_LOCAL").unwrap());
        let places = Places { local_app_data: Some(local), ..Default::default() };
        let row = report(&places).into_iter().find(|f| f.key == "ffmpeg").unwrap();
        let first = std::env::split_paths(&std::env::var_os("PATH").unwrap()).next().unwrap().join("ffmpeg.exe");
        match want.split_once(' ').unwrap() {
            ("missing", version) => {
                let err = find(&places, "ffmpeg").unwrap_err();
                let said = format!("FFmpeg {version} on PATH is older than 9.0");
                assert!(err.detail.contains(&said), "{}", err.detail);
                assert_eq!((row.path, row.too_old), (None, Some(format!("FFmpeg {version} on PATH"))));
            }
            ("found", version) => {
                assert_eq!(find(&places, "ffmpeg").unwrap(), first);
                assert_eq!((row.from, row.version.as_deref(), row.too_old), (Some("PATH"), Some(version), None));
            }
            ("next", version) => {
                let second = std::env::split_paths(&std::env::var_os("PATH").unwrap()).nth(1).unwrap().join("ffmpeg.exe");
                assert_eq!(find(&places, "ffmpeg").unwrap(), second);
                assert_eq!((row.from, row.version.as_deref(), row.too_old.as_deref()), (Some("PATH"), Some(version), Some("FFmpeg 7.1 on PATH")));
            }
            other => panic!("{other:?}"),
        }
        true
    }

    /// On the PATH: a copy below 9.0 alone reads as missing, its card naming the version; with a
    /// 9.0.2 after it, the 9.0.2 is used and the 7.1 noted; a nightly with no number is used. The
    /// lookup reads the process's PATH, so each case runs in a child process with its own PATH.
    #[test]
    fn a_path_ffmpeg_below_9_reads_as_missing() {
        if floor_child_checks() {
            return;
        }
        let base = scratch("ffmpeg-path");
        let old = stand_in(&base.join("old"), "ffmpeg version 7.1 Copyright (c) 2000-2024 the FFmpeg developers\r\n");
        let new = stand_in(&base.join("new"), "ffmpeg version 9.0.2-full_build-www.gyan.dev Copyright (c) 2000-2025 the FFmpeg developers\r\n");
        let nightly = stand_in(&base.join("nightly"), "ffmpeg version N-118000-g1a2b3c4d5e-20250101 Copyright (c) 2000-2025 the FFmpeg developers\r\n");
        let (old, new, nightly) = (old.parent().unwrap(), new.parent().unwrap(), nightly.parent().unwrap());
        const NAME: &str = "tools::tests::a_path_ffmpeg_below_9_reads_as_missing";
        floor_child(NAME, &[old], "missing 7.1");
        floor_child(NAME, &[nightly, old], "found N-118000-g1a2b3c4d5e-20250101");
        floor_child(NAME, &[new], "found 9.0.2");
        // The 7.1 first on the PATH gives way to the 9.0.2 after it.
        floor_child(NAME, &[old, new], "next 9.0.2");
        let _ = fs::remove_dir_all(base);
    }

    /// A real FFmpeg alone on the PATH with no component store. RW_FLOOR_FFMPEG names it and
    /// RW_FLOOR_WANT says what should happen: "missing 7.1" or "found 9.0.2".
    #[test]
    #[ignore = "needs a real FFmpeg: set RW_FLOOR_FFMPEG and RW_FLOOR_WANT"]
    fn a_real_ffmpeg_on_the_path_is_held_to_the_floor() {
        if floor_child_checks() {
            return;
        }
        let ffmpeg = PathBuf::from(std::env::var_os("RW_FLOOR_FFMPEG").expect("RW_FLOOR_FFMPEG"));
        let want = std::env::var("RW_FLOOR_WANT").expect("RW_FLOOR_WANT");
        let out = std::process::Command::new(&ffmpeg).arg("-version").output().unwrap();
        println!("{}", String::from_utf8_lossy(&out.stdout).lines().next().unwrap_or(""));
        floor_child("tools::tests::a_real_ffmpeg_on_the_path_is_held_to_the_floor", &[ffmpeg.parent().unwrap()], &want);
    }

    #[test]
    #[ignore = "requires the disposable signed native component-manager fixture"]
    fn first_launch_active_files_reach_engine_lookup() {
        let local = PathBuf::from(
            std::env::var_os("RW_TEST_FIRST_LAUNCH_LOCAL").expect("native fixture local app data"),
        );
        let manager = PathBuf::from(
            std::env::var_os("RW_TEST_FIRST_LAUNCH_MANAGER").expect("fixture manager"),
        );
        let places = Places {
            local_app_data: Some(local.clone()),
            beside: manager.parent().map(Path::to_owned),
            ..Default::default()
        };
        assert!(
            matches!(component_paths(&places), Registry::Invalid),
            "managed lookup requires the actual host version"
        );
        let places = places.with_app_version("0.0.1");
        let rows = report(&places);
        let installed = local.join("Reelwright/components/installed");
        for (key, expected, source) in [
            ("weights", installed.join("ming/2"), "component store"),
            (
                "ffmpeg",
                installed.join("ffmpeg/1/ffmpeg/bin/ffmpeg.exe"),
                "component store",
            ),
            (
                "anchor",
                manager.parent().unwrap().join(bundled_voice::RELATIVE),
                "bundled preset",
            ),
        ] {
            let row = rows.iter().find(|r| r.key == key).unwrap();
            assert_eq!(row.from, Some(source));
            assert_eq!(
                find(&places, key).unwrap().canonicalize().unwrap(),
                expected.canonicalize().unwrap()
            );
        }
        assert!(matches!(
            component_paths(&places.with_app_version("0.0.1-alpha")),
            Registry::Invalid
        ));
        println!(
            "Native Studio lookup resolved signed active weights and FFmpeg, and verified the bundled Charlotte preset. Missing or prerelease-too-old host version refused."
        );
    }

    #[test]
    #[ignore = "requires RW_COMPONENTS_EXE and the disposable signed native component store"]
    fn manager_override_precedes_the_installed_copy() {
        let local = PathBuf::from(std::env::var_os("RW_TEST_FIRST_LAUNCH_LOCAL").expect("fixture store"));
        let manager = PathBuf::from(std::env::var_os("RW_COMPONENTS_EXE").expect("fixture manager override"));
        assert!(manager.is_absolute() && manager.is_file());
        let other = tempfile::tempdir().unwrap();
        // An ordinary existing sibling file would be selected but cannot run.
        // Resolving the real signed registry therefore requires the override.
        fs::write(other.path().join("rw-components.exe"), b"fixture").unwrap();
        let places = Places {
            local_app_data: Some(local.clone()),
            beside: Some(other.path().to_owned()),
            ..Default::default()
        }.with_app_version("0.0.1");
        let expected = local.join("Reelwright/components/installed/ffmpeg/1/ffmpeg/bin/ffmpeg.exe");
        assert_eq!(find(&places, "ffmpeg").expect("verified FFmpeg location").canonicalize().unwrap(), expected.canonicalize().unwrap());
        println!("RW_COMPONENTS_EXE: located signed FFmpeg with a different manager beside the host.");
    }

    #[test]
    fn installed_parts_are_found_and_gaps_are_named() {
        let base = scratch("installed");
        let res = base.join("resources");
        fs::create_dir_all(res.join("bin")).unwrap();
        fs::create_dir_all(res.join("models").join(MING)).unwrap();
        for exe in ["rw.exe", "rw-agents.exe", "rw-voice.exe", "rw-motion.exe", "ffmpeg.exe"] {
            fs::write(res.join("bin").join(exe), b"MZ").unwrap();
        }
        let places = Places { resources: Some(res.clone()), ..Default::default() };
        // The weights folder exists but is incomplete, and there is no anchor.
        let err = resolve(&places).unwrap_err();
        assert_eq!(err.kind, "engine");
        assert!(err.title.starts_with("2 parts"), "{}", err.title);
        assert!(err.detail.contains("voice model") && err.detail.contains("Charlotte"), "{}", err.detail);
        assert!(err.fix.contains("RW_MING_WEIGHTS") && err.fix.contains("RW_CHARLOTTE_ANCHOR"));
        fs::write(res.join("models").join(MING).join("model.safetensors"), b"w").unwrap();
        fs::write(res.join("models").join(MING).join("tokenizer.json"), b"{}").unwrap();
        let preset = res.join("bin").join(bundled_voice::RELATIVE);
        fs::create_dir_all(preset.parent().unwrap()).unwrap();
        fs::write(
            &preset,
            include_bytes!("../../../assets/voice/charlotte.preset.json"),
        )
        .unwrap();
        let tools = resolve(&places).unwrap();
        assert_eq!(tools.voice, res.join("bin").join("rw-voice.exe"));
        assert_eq!(tools.weights, res.join("models").join(MING));
        assert_eq!(tools.anchor, preset);
        let mut changed = fs::read(&preset).unwrap();
        changed[0] ^= 1;
        fs::write(&preset, changed).unwrap();
        assert!(
            find(&places, "anchor").is_err(),
            "same-size modified preset passed"
        );
        fs::remove_file(&preset).unwrap();
        assert!(find(&places, "anchor").is_err(), "absent preset passed");
        fs::write(
            &preset,
            include_bytes!("../../../assets/voice/charlotte.preset.json"),
        )
        .unwrap();
        let ffmpeg = PARTS.iter().find(|p| p.key == "ffmpeg").unwrap();
        let (selected, _, _) = find_part(ffmpeg, &places, &BTreeMap::new(), &Registry::Active(BTreeMap::new(), ActiveSet::default()));
        assert!(selected.is_none(), "an active catalog missing a role cannot select an unrelated installed FFmpeg");
        // engine.json beats the installed copy.
        let other = base.join("other-voice.exe");
        fs::write(&other, b"MZ").unwrap();
        let json = base.join("engine.json");
        fs::write(&json, serde_json::to_vec(&serde_json::json!({ "voice": other })).unwrap()).unwrap();
        let tools = resolve(&Places { engine_json: Some(json), ..places }).unwrap();
        assert_eq!(tools.voice, other);
        let _ = fs::remove_dir_all(base);
    }

    /// The installer stages rw-pronounce.exe in bin\ (tools/release/engine-programs.json);
    /// a clean install finds it there for Voice review, and the engine report lists it.
    #[test]
    fn the_installed_pronunciation_ranker_is_found_in_bin() {
        if std::env::var_os(PRONOUNCE.env).is_some() {
            println!("skipped: {} is set", PRONOUNCE.env);
            return;
        }
        let base = scratch("pronounce");
        let res = base.join("resources");
        fs::create_dir_all(res.join("bin")).unwrap();
        let places = Places { resources: Some(res.clone()), ..Default::default() };
        let err = pronounce(&places).unwrap_err();
        assert!(err.detail.contains("pronunciation ranker"), "{}", err.detail);
        let row = |p: &Places| report(p).into_iter().find(|f| f.key == "pronounce").unwrap();
        assert!(row(&places).path.is_none());
        fs::write(res.join("bin").join("rw-pronounce.exe"), b"MZ").unwrap();
        assert_eq!(pronounce(&places).unwrap(), res.join("bin").join("rw-pronounce.exe"));
        assert_eq!(row(&places).from, Some("installed"));
        let _ = fs::remove_dir_all(base);
    }
}
