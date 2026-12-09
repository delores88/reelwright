//! "Get the film engine": the first-launch step that fetches what the
//! installer does not carry. The installer brings the engine programs, the
//! component manager (`rw-components.exe`) with its download catalog, and the
//! Charlotte preset; the narrator's voice model and FFmpeg are downloaded
//! once, on first launch, by the component manager (docs/LISTING.md gate G2;
//! spikes/first-launch). Blender is optional in the catalog and not offered.
//!
//! [`status`] lists the catalog's required components through the manager
//! (catalog authenticated, no network), says in plain words which are still
//! needed and how this copy trusts the catalog; a part counts as present when
//! [`crate::tools`] finds it, exactly as `rw film make` will.
//!
//! A release's manager is built with the SHA-256 of the catalog it ships with
//! and accepts only those bytes (trust "pinned"); the installer, which the
//! Marketplace admits by its own SHA-256, carries both, so no signature file
//! ships. A signature file beside the catalog (`vendor.windows-x64.sig`, or the
//! development `vendor.windows-x64.dev.sig`) is passed when present, for
//! managers built with a key (docs/RELEASE-KEYS.md).
//! [`download`] runs the manager's install with progress, Cancel (the
//! manager keeps what arrived) and resume (the next install carries on).

use crate::{
    StudioError,
    tools::{self, Places},
};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const NO_WINDOW: u32 = 0x0800_0000;
const CATALOG: &str = "vendor.windows-x64.json";
const PRODUCTION_SIGNATURE: &str = "vendor.windows-x64.sig";
const DEVELOPMENT_SIGNATURE: &str = "vendor.windows-x64.dev.sig";
/// The manager's word for "no signature file" (rw_components::NO_SIGNATURE).
const NO_SIGNATURE: &str = "-";

/// One file of a part, as the catalog pins it.
#[derive(Debug, Clone, Serialize)]
pub struct FileFact {
    pub name: String,
    pub bytes: u64,
}

/// One thing the film engine needs that the installer does not carry.
#[derive(Debug, Clone, Serialize)]
pub struct Need {
    /// The catalog's component id.
    pub id: String,
    /// The engine part it fills (`tools` key): "weights" or "ffmpeg".
    pub role: String,
    pub name: String,
    /// What it is for, in plain words.
    pub purpose: String,
    pub version: String,
    pub files: Vec<FileFact>,
    /// Download size of every file together (the catalog's figure).
    pub bytes: u64,
    /// The catalog's bound on what it takes once installed (`unpackedSizeBytes`):
    /// copied files at their size, an archive at its declared expanded maximum.
    pub unpacked_bytes: u64,
    /// Bytes of this version's downloads already kept in the store's cache.
    pub cached_bytes: u64,
    /// The store holds an older version of this part than the one offered
    /// (an earlier catalog generation): the download replaces it.
    pub installed_version: Option<String>,
    /// Who publishes it and where it is fetched from.
    pub source: &'static str,
    pub host: &'static str,
    pub license: String,
    /// Found on this computer (by any of the engine's rules).
    pub present: bool,
    pub found_at: Option<String>,
    /// Which rule found it ("component store", "developer build", ...).
    pub found_by: Option<&'static str>,
    /// FFmpeg found in the install folder, beside the app or on the PATH: its version ("9.0.2").
    pub found_version: Option<String>,
    /// FFmpeg only: a copy on this computer passed over for being older than 9.0 ("FFmpeg 7.1 on PATH").
    pub too_old: Option<String>,
}

/// Which catalog this copy reads and how it trusts it.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Catalog {
    /// "pinned" (the manager was built with this catalog's SHA-256 and accepts
    /// only those bytes: a release), "production" (signed with the publisher's
    /// key), "development" (signed with the development key, trusted only by
    /// development builds of the manager) or "none". Once the manager has
    /// listed the catalog, this is its own report (`trust`), not the guess made
    /// from which signature file, if any, sits beside the catalog.
    pub trust: &'static str,
    /// The verifying key, as the manager reports it: `sha256:` and the SHA-256
    /// of the 32 raw Ed25519 public-key bytes (`signingKeyId`). None when the
    /// catalog is pinned: no key verified it.
    pub key_id: Option<String>,
    pub manifest: Option<String>,
    /// The signature file passed to the manager; None when there is none.
    pub signature: Option<String>,
    pub manager: Option<String>,
    /// The manager authenticated the catalog, checked the host version, and listed it.
    pub accepted: bool,
    pub generation: Option<u64>,
    pub sha256: Option<String>,
    pub minimum_app_version: Option<String>,
    /// Why it could not be read, in plain words.
    pub problem: Option<String>,
}

/// What the first-launch screen shows.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// Every downloaded part and the Charlotte preset are present: the Studio can make a film.
    pub ready: bool,
    pub needs: Vec<Need>,
    /// Bytes still to download (the parts not present).
    pub missing_bytes: u64,
    /// Free space the download and install need on the store's drive: what is
    /// still to download into the cache (which is kept), plus each missing
    /// part's installed size (staged next to its final place, then renamed),
    /// plus [`HEADROOM`].
    pub space_needed: u64,
    /// The generation of the set active in the component store, when it is
    /// older than the catalog offered.
    pub installed_generation: Option<u64>,
    /// Parts the installer should have carried and that are missing: these
    /// are fixed by reinstalling, not by downloading.
    pub reinstall: Vec<String>,
    /// Where the downloads go, and the free space there.
    pub store: Option<String>,
    pub free_bytes: Option<u64>,
    /// "catalog" when the manager listed the catalog, "pinned" when the facts
    /// are the release inventory's because no catalog could be read. (Not the
    /// catalog's trust, which is `catalog.trust`.)
    pub source: &'static str,
    pub catalog: Catalog,
}

/// The release inventory's facts per role: file names, the host, the
/// publisher (tools/release/component-inventory.json; a test keeps them equal).
struct Fact {
    id: &'static str,
    role: &'static str,
    name: &'static str,
    purpose: &'static str,
    version: &'static str,
    files: &'static [(&'static str, u64)],
    /// The vendor catalog's `unpackedSizeBytes` for this part (a test keeps them equal).
    unpacked: u64,
    source: &'static str,
    host: &'static str,
    license: &'static str,
}
const FIRST_LAUNCH: [Fact; 2] = [
    Fact {
        id: "voice-ming-3.0-tts-0.5b",
        role: "weights",
        name: "The narrator's voice model",
        purpose: "Speaks the narration in the one locked narrator voice (UK Charlotte)",
        version: "Ming-3.0-tts 0.5B, revision e5bd8da3",
        files: &[("model.safetensors", 2_959_055_504), ("campplus.onnx", 28_303_423)],
        unpacked: 2_998_795_070,
        source: "inclusionAI on Hugging Face",
        host: "huggingface.co",
        license: "MIT",
    },
    Fact {
        id: "ffmpeg",
        role: "ffmpeg",
        name: "FFmpeg",
        purpose: "Joins the narration and the pictures into the finished film",
        version: "9.1 essentials build for Windows x64",
        files: &[("ffmpeg-9.1-essentials_build.zip", 119_467_219)],
        unpacked: 1_073_741_824,
        source: "Gyan's FFmpeg builds on GitHub Releases",
        host: "github.com",
        license: "GPL-3.0-or-later",
    },
];

/// The engine parts the installer carries: missing ones need a reinstall.
const INSTALLED: [&str; 5] = ["rw", "agents", "voice", "motion", "anchor"];
/// The sessions' engine tool server, which the installer puts beside
/// rw-agents.exe (tools/release/engine-programs.json). The script writer and
/// the Director cannot work without it.
const AGENT_MCP: &str = "rw-agent-mcp.exe";
/// Room beyond the catalog's figures: the store's registry and catalog copies,
/// and the file system's rounding of the installed files.
pub const HEADROOM: u64 = 128 << 20;
/// The whole first-launch set on an empty store, as [`Status::space_needed`]
/// reckons it for the vendor catalog: 3,118,262,289 bytes of downloads kept in
/// the cache, 4,072,536,894 installed, and [`HEADROOM`] (a test keeps it equal).
/// The hardware check uses it before any catalog has been read.
pub const FIRST_LAUNCH_SPACE: u64 = 3_118_262_289 + 4_072_536_894 + HEADROOM;

/// Where first-launch components are kept: `%LOCALAPPDATA%\Reelwright\components`.
pub fn store(places: &Places) -> Option<PathBuf> {
    places.local_app_data.as_ref().map(|l| l.join("Reelwright").join("components"))
}

/// The component manager and the catalog it is given.
struct Manager {
    exe: PathBuf,
    manifest: PathBuf,
    /// None: no signature file, so the manager is given `-` (a pinned release).
    signature: Option<PathBuf>,
    trust: &'static str,
    version: String,
}

impl Manager {
    /// The SIGNATURE argument: the file, or `-` for none.
    fn signature_arg(&self) -> std::ffi::OsString {
        self.signature.as_ref().map_or_else(|| NO_SIGNATURE.into(), |p| p.as_os_str().to_owned())
    }
}

/// The manager: `RW_COMPONENTS_EXE` (a developer's build), then the
/// installer's `bin\rw-components.exe`, then beside the app. The catalog is
/// `components\` beside it (`RW_COMPONENT_CATALOG` names another folder). A
/// production signature beside it is preferred over the development one; with
/// neither, the manager is given no signature and must be a release build that
/// pins this catalog's SHA-256.
fn manager(places: &Places, catalog: &mut Catalog) -> Option<Manager> {
    let exe = std::env::var_os("RW_COMPONENTS_EXE")
        .map(PathBuf::from)
        .into_iter()
        .chain(places.resources.iter().map(|r| r.join("bin").join("rw-components.exe")))
        .chain(places.beside.iter().map(|b| b.join("rw-components.exe")))
        .find(|p| p.is_absolute() && p.is_file());
    let Some(exe) = exe else {
        catalog.problem = Some("The component manager (rw-components.exe) is not in this copy of Reelwright.".into());
        return None;
    };
    catalog.manager = Some(crate::library::display(&exe));
    let dir = std::env::var_os("RW_COMPONENT_CATALOG").map(PathBuf::from).unwrap_or_else(|| exe.parent().unwrap_or(Path::new(".")).join("components"));
    let manifest = dir.join(CATALOG);
    if !manifest.is_file() {
        catalog.problem = Some(format!("The download catalog is missing ({}).", crate::library::display(&manifest)));
        return None;
    }
    catalog.manifest = Some(crate::library::display(&manifest));
    let (signature, trust) = [(PRODUCTION_SIGNATURE, "production"), (DEVELOPMENT_SIGNATURE, "development")]
        .into_iter()
        .map(|(name, trust)| (dir.join(name), trust))
        .find(|(p, _)| p.is_file())
        .map_or((None, "pinned"), |(p, trust)| (Some(p), trust));
    catalog.signature = signature.as_deref().map(crate::library::display);
    catalog.trust = trust;
    let Some(version) = places.app_version.clone() else {
        catalog.problem = Some("This copy did not say its own version, so the catalog cannot be checked against it.".into());
        return None;
    };
    Some(Manager { exe, manifest, signature, trust, version })
}

/// The manager's last error line, in plain words (it writes one line, no paths of ours).
fn said(stderr: &str) -> String {
    let line = stderr.lines().rev().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('{')).unwrap_or("The component manager stopped.");
    let mut words = line.to_owned();
    if let Some(first) = words.get(..1) {
        words.replace_range(..1, &first.to_uppercase());
    }
    if !words.ends_with('.') {
        words.push('.');
    }
    words
}

fn list(m: &Manager) -> Result<Value, String> {
    let out = Command::new(&m.exe)
        .args(["--app-version", &m.version, "list"])
        .arg(&m.manifest)
        .arg(m.signature_arg())
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "The component manager could not be started.".to_owned())?;
    if !out.status.success() {
        return Err(said(&String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| "The component manager's answer could not be read.".to_owned())
}

/// What the film engine still needs on this computer, from the catalog.
pub fn status(places: &Places) -> Status {
    let mut catalog = Catalog { trust: "none", ..Default::default() };
    let mut files = BTreeMap::new();
    let listing = manager(places, &mut catalog).and_then(|m| match list(&m) {
        Ok(v) => {
            files = listed_files(&v, catalog_files(&m.manifest));
            accepted(&mut catalog, &v);
            Some(v)
        }
        Err(problem) => {
            catalog.problem = Some(explained(m.trust, problem));
            None
        }
    });
    status_from(places, listing.as_ref(), &files, catalog)
}

/// Record what the manager's listing says about the catalog it accepted.
fn accepted(catalog: &mut Catalog, v: &Value) {
    catalog.accepted = true;
    // The manager says how it authenticated the catalog (slice4-components); a manager
    // from before that leaves the guess from the signature file beside the catalog.
    match v["trust"].as_str() {
        Some("pinned") => catalog.trust = "pinned",
        Some("production") => catalog.trust = "production",
        Some("development") => catalog.trust = "development",
        _ => {}
    }
    catalog.key_id = v["signingKeyId"].as_str().filter(|k| k.starts_with("sha256:") && k.len() == 71).map(str::to_owned);
    catalog.generation = v["generation"].as_u64();
    catalog.sha256 = v["catalogSha256"].as_str().map(str::to_owned);
    catalog.minimum_app_version = v["minimumAppVersion"].as_str().map(str::to_owned);
}

/// The manager's refusal, with what it means for this copy in plain words.
fn explained(guess: &str, problem: String) -> String {
    if guess == "development" && problem.contains("signature rejected") {
        format!("{problem} This copy's component manager trusts only the publisher's key, and the catalog here is signed with the development key.")
    } else if guess == "pinned" && problem.contains("no signature file was given") {
        format!("{problem} This copy's component manager checks signatures, and no signature file is beside the catalog.")
    } else if problem.contains("accepts only the download catalog it was built with") {
        format!("{problem} The catalog beside it was changed or replaced.")
    } else {
        problem
    }
}

/// File names and sizes per component as the manager listed them after
/// authenticating the catalog (`components[].files[]`: name, sizeBytes, sha256,
/// in catalog order). A file the listing leaves unnamed, or a manager from before
/// the listing carried files, falls back to the name read from the catalog file.
fn listed_files(listing: &Value, fallback: BTreeMap<String, Vec<FileFact>>) -> BTreeMap<String, Vec<FileFact>> {
    let mut out = fallback;
    for c in listing["components"].as_array().into_iter().flatten() {
        let (Some(id), Some(list)) = (c["id"].as_str(), c["files"].as_array()) else { continue };
        let before = out.get(id).cloned().unwrap_or_default();
        let files: Vec<FileFact> = list
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let bytes = f["sizeBytes"].as_u64()?;
                let name = f["name"].as_str().map(str::to_owned).or_else(|| before.get(i).map(|b| b.name.clone())).unwrap_or_else(|| "(archive)".into());
                Some(FileFact { name, bytes })
            })
            .collect();
        if !files.is_empty() {
            out.insert(id.to_owned(), files);
        }
    }
    out
}

/// File names and sizes per component, from the catalog the manager has just
/// authenticated (a fallback for a manager whose listing has no files). Display only.
fn catalog_files(manifest: &Path) -> BTreeMap<String, Vec<FileFact>> {
    let Ok(text) = std::fs::read(manifest) else { return BTreeMap::new() };
    let Ok(v) = serde_json::from_slice::<Value>(&text) else { return BTreeMap::new() };
    v["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let files = c["files"].as_array()?.iter().filter_map(|f| {
                let url = f["urls"].get(0)?.as_str()?;
                let name = url.rsplit('/').next()?.split('?').next()?.to_owned();
                Some(FileFact { name, bytes: f["sizeBytes"].as_u64()? })
            });
            Some((c["id"].as_str()?.to_owned(), files.collect()))
        })
        .collect()
}

fn status_from(places: &Places, listing: Option<&Value>, files: &BTreeMap<String, Vec<FileFact>>, catalog: Catalog) -> Status {
    let (report, active) = tools::report_with_active(places);
    // The sessions' engine tool comes with rw-agents.exe; the host finds it beside it unless named.
    let agent_mcp = std::env::var_os("RW_AGENT_MCP_EXE").map(PathBuf::from).filter(|p| p.is_file()).is_some()
        || report.iter().find(|f| f.key == "agents").and_then(|f| f.path.as_ref()).is_some_and(|p| Path::new(p).with_file_name(AGENT_MCP).is_file());
    status_with(places, &report, active.as_ref(), agent_mcp, listing, files, catalog)
}

/// Bytes of one component version already in the store's download cache
/// (`cache/<id>/<version>/<sha256>.part`), at most its download size.
fn cached(places: &Places, id: &str, version: &str, bytes: u64) -> u64 {
    let Some(dir) = store(places).map(|s| s.join("cache").join(id).join(version)) else { return 0 };
    let kept: u64 = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
    kept.min(bytes)
}

/// The status from what was found (`report`), the store's active set and the catalog's listing.
fn status_with(places: &Places, report: &[tools::Found], active: Option<&tools::ActiveSet>, agent_mcp: bool, listing: Option<&Value>, files: &BTreeMap<String, Vec<FileFact>>, catalog: Catalog) -> Status {
    let found = |key: &str| report.iter().find(|f| f.key == key && f.path.is_some());
    let too_old = |key: &str| report.iter().find(|f| f.key == key).and_then(|f| f.too_old.clone());
    let fact = |role: &str| FIRST_LAUNCH.iter().find(|f| f.role == role);
    // A part the component store serves at another version than the one offered is an
    // earlier generation's: it is not what the catalog offers, so it still has to come.
    let older = |id: &str, version: &str, from: Option<&str>| -> Option<String> {
        let set = active.filter(|_| from == Some("component store"))?;
        match set.versions.get(id) {
            Some(v) if v == version => None,
            Some(v) => Some(v.clone()),
            None => Some(set.generation.map_or_else(|| "an earlier set".to_owned(), |g| format!("generation {g}"))),
        }
    };
    let mut needs = Vec::new();
    match listing.and_then(|v| v["components"].as_array()) {
        Some(components) => {
            for c in components.iter().filter(|c| c["optional"] != true) {
                // A component fills the roles it declares; the preset ships in the installer.
                let roles: Vec<String> = c["runtimeFiles"].as_object().map(|r| r.keys().filter(|k| *k != "anchor").cloned().collect()).unwrap_or_default();
                let Some(role) = roles.iter().find(|r| fact(r).is_some()).cloned().or_else(|| roles.first().cloned()) else { continue };
                let f = fact(&role);
                let at = found(&role);
                let id = c["id"].as_str().unwrap_or("").to_owned();
                let version = c["version"].as_str().unwrap_or("").to_owned();
                let bytes = c["downloadBytes"].as_u64().unwrap_or(0);
                let installed_version = at.and_then(|p| older(&id, &version, p.from));
                needs.push(Need {
                    name: f.map(|f| f.name.to_owned()).unwrap_or_else(|| id.clone()),
                    purpose: c["purpose"].as_str().unwrap_or("").to_owned(),
                    files: files.get(&id).cloned().unwrap_or_default(),
                    bytes,
                    unpacked_bytes: c["unpackedSizeBytes"].as_u64().or(f.map(|f| f.unpacked)).unwrap_or(bytes),
                    cached_bytes: cached(places, &id, &version, bytes),
                    source: f.map(|f| f.source).unwrap_or("the download catalog"),
                    host: f.map(|f| f.host).unwrap_or(""),
                    license: c["license"].as_str().unwrap_or("").to_owned(),
                    present: at.is_some() && installed_version.is_none(),
                    found_at: at.and_then(|p| p.path.clone()),
                    found_by: at.and_then(|p| p.from),
                    found_version: at.and_then(|p| p.version.clone()),
                    too_old: too_old(&role),
                    installed_version,
                    role,
                    id,
                    version,
                });
            }
        }
        None => {
            for f in &FIRST_LAUNCH {
                let at = found(f.role);
                let bytes = f.files.iter().map(|(_, b)| b).sum();
                needs.push(Need {
                    id: f.id.into(),
                    role: f.role.into(),
                    name: f.name.into(),
                    purpose: f.purpose.into(),
                    version: f.version.into(),
                    files: f.files.iter().map(|&(name, bytes)| FileFact { name: name.into(), bytes }).collect(),
                    bytes,
                    unpacked_bytes: f.unpacked,
                    cached_bytes: 0,
                    source: f.source,
                    host: f.host,
                    license: f.license.into(),
                    present: at.is_some(),
                    found_at: at.and_then(|p| p.path.clone()),
                    found_by: at.and_then(|p| p.from),
                    found_version: at.and_then(|p| p.version.clone()),
                    too_old: too_old(f.role),
                    installed_version: None,
                });
            }
        }
    }
    let mut reinstall = INSTALLED
        .iter()
        .filter_map(|key| report.iter().find(|f| f.key == *key).filter(|p| p.path.is_none()).map(|p| p.what.to_owned()))
        .collect::<Vec<_>>();
    if found("agents").is_some() && !agent_mcp {
        reinstall.push(format!("the sessions' engine tool ({AGENT_MCP})"));
    }
    let store = store(places);
    let free_bytes = store.as_deref().and_then(free_space);
    let parts_ready = ["weights", "ffmpeg", "anchor"].iter().all(|k| found(k).is_some());
    let missing = || needs.iter().filter(|n| !n.present);
    let space_needed = missing().map(|n| n.bytes.saturating_sub(n.cached_bytes) + n.unpacked_bytes).sum::<u64>() + if missing().next().is_some() { HEADROOM } else { 0 };
    let offered = listing.and_then(|v| v["generation"].as_u64());
    Status {
        // Every part present at the offered version, and nothing the installer carries missing.
        ready: parts_ready && needs.iter().all(|n| n.present) && reinstall.is_empty(),
        missing_bytes: missing().map(|n| n.bytes).sum(),
        space_needed,
        installed_generation: active.and_then(|a| a.generation).filter(|g| offered.is_some_and(|o| *g < o)),
        needs,
        reinstall,
        store: store.map(|s| crate::library::display(&s)),
        free_bytes,
        source: if listing.is_some() { "catalog" } else { "pinned" },
        catalog,
    }
}

/// Free bytes on the volume that holds `path` (or its nearest existing parent).
fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent()?;
    }
    let wide: Vec<u16> = probe.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is a live NUL-terminated path; the out pointer is valid.
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// Progress of one component, for the screen's bars.
#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    /// The component being worked on (a [`Need::id`]).
    pub component: String,
    /// "check_cache", "download", "verify", "unpack" or "activate" (the manager's words).
    pub phase: String,
    /// Bytes of this component already here (the latest count of each of its files).
    pub received: u64,
    pub total: u64,
    /// Which of the catalog's sources is in use (0 is the first).
    pub mirror: u64,
    /// The host the bytes come from now, as the manager reports it (`sourceHost`:
    /// the chosen source for a request, the final host after redirects for a
    /// response; none while checking the cache or unpacking). Hostname only.
    pub source_host: Option<String>,
    /// `request` or `response` (`sourceKind`).
    pub source_kind: Option<String>,
}

/// Turns the manager's per-file progress lines into per-component totals.
#[derive(Default)]
struct Tally {
    files: BTreeMap<(String, String), u64>,
    totals: BTreeMap<String, u64>,
}
impl Tally {
    fn line(&mut self, line: &str) -> Option<Progress> {
        let v: Value = serde_json::from_str(line).ok()?;
        let component = v["component"].as_str()?.to_owned();
        let phase = v["phase"].as_str()?.to_owned();
        if let Some(sha) = v["sha256"].as_str().filter(|s| !s.is_empty()) {
            // A retry or a mirror switch replaces that file's count.
            self.files.insert((component.clone(), sha.to_owned()), v["received"].as_u64().unwrap_or(0));
        }
        let received = self.files.iter().filter(|((c, _), _)| *c == component).map(|(_, n)| n).sum();
        // A hostname only: anything with a path, port or space is not shown.
        let host = v["sourceHost"].as_str().filter(|h| !h.is_empty() && h.len() <= 253 && h.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')).map(str::to_owned);
        Some(Progress {
            total: self.totals.get(&component).copied().unwrap_or(0),
            component,
            phase,
            received,
            mirror: v["mirror"].as_u64().unwrap_or(0),
            source_kind: host.as_ref().and(v["sourceKind"].as_str()).filter(|k| matches!(*k, "request" | "response")).map(str::to_owned),
            source_host: host,
        })
    }
}

fn not_available(problem: Option<String>) -> StudioError {
    StudioError::new(
        "setup",
        "The download cannot start in this copy",
        problem.unwrap_or_else(|| "The download catalog could not be read.".into()),
        "Reinstall Reelwright. On a developer computer, set RW_COMPONENTS_EXE to a development build of rw-components.exe.",
    )
}

/// Fetch, check and install every missing required part through the
/// component manager. Resumable: a cancelled or failed download keeps what
/// arrived, and the next call carries on from there. `cancel` is polled;
/// when it is set the manager is told to stop, and the call returns
/// `Err(kind "cancelled")` with the partial bytes kept.
pub fn download(places: &Places, cancel: &AtomicBool, mut progress: impl FnMut(Progress)) -> Result<Status, StudioError> {
    let mut catalog = Catalog { trust: "none", ..Default::default() };
    let Some(m) = manager(places, &mut catalog) else { return Err(not_available(catalog.problem)) };
    let listing = list(&m).map_err(|p| not_available(Some(p)))?;
    let Some(store) = store(places) else { return Err(not_available(Some("Windows did not say where this account keeps app data.".into()))) };
    std::fs::create_dir_all(&store).map_err(|e| StudioError::io("Making the components folder", &e))?;
    let mut tally = Tally::default();
    for c in listing["components"].as_array().into_iter().flatten() {
        if let (Some(id), Some(n)) = (c["id"].as_str(), c["downloadBytes"].as_u64()) {
            tally.totals.insert(id.to_owned(), n);
        }
    }
    let mut child = Command::new(&m.exe)
        .args(["--app-version", &m.version, "install"])
        .arg(&m.manifest)
        .arg(m.signature_arg())
        .arg(&store)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| not_available(Some("The component manager could not be started.".into())))?;
    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take().expect("piped");
    let stderr = child.stderr.take().expect("piped");
    let lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let reader = {
        let lines = Arc::clone(&lines);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                lines.lock().map(|mut l| l.push(line)).ok();
            }
        })
    };
    let answer = std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        out
    });
    let mut seen = 0;
    let mut asked = false;
    let exit = loop {
        let fresh: Vec<String> = lines.lock().map(|l| l[seen..].to_vec()).unwrap_or_default();
        seen += fresh.len();
        for line in &fresh {
            if let Some(p) = tally.line(line) {
                progress(p);
            }
        }
        if cancel.load(Ordering::Acquire) && !asked {
            asked = true;
            if let Some(mut pipe) = stdin.take() {
                let _ = pipe.write_all(b"cancel\n");
                let _ = pipe.flush();
            }
        }
        match child.try_wait() {
            Ok(Some(code)) => break code,
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return Err(not_available(Some("The component manager stopped answering.".into()))),
        }
    };
    drop(stdin);
    let _ = reader.join();
    let out = answer.join().unwrap_or_default();
    let all = lines.lock().map(|l| l.join("\n")).unwrap_or_default();
    for line in all.lines().skip(seen) {
        if let Some(p) = tally.line(line) {
            progress(p);
        }
    }
    if !exit.success() {
        let words = said(&all);
        if asked || words.to_lowercase().contains("cancelled") {
            return Err(StudioError::new("cancelled", "Download stopped", "What arrived is kept.", "Press Resume to carry on from there."));
        }
        return Err(StudioError::new("download", "The download stopped", words, "Check the internet connection, then press Resume: what arrived is kept and checked again."));
    }
    let located: Value = serde_json::from_slice(&out).unwrap_or(Value::Null);
    let after = status(places);
    if !after.ready && located["firstLaunchReady"] == false {
        let roles = located["missingFirstLaunchRoles"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        return Err(StudioError::new("setup", "The film engine is still incomplete", format!("The download finished, but these are still missing: {roles}."), "Reinstall Reelwright, then press Check again."));
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_launch_facts_match_the_release_inventory() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/release/component-inventory.json")).unwrap();
        let inventory: Value = serde_json::from_str(&text).unwrap();
        let first: Vec<&Value> = inventory["components"].as_array().unwrap().iter().filter(|c| c["firstLaunch"] == true).collect();
        assert_eq!(first.len(), FIRST_LAUNCH.len(), "the inventory's first-launch set changed");
        for fact in &FIRST_LAUNCH {
            let c = first.iter().find(|c| c["id"] == fact.id).unwrap_or_else(|| panic!("{} is not in the inventory's first-launch set", fact.id));
            let files: Vec<(String, u64)> = c["files"].as_array().unwrap().iter().map(|f| (f["name"].as_str().unwrap().to_owned(), f["bytes"].as_u64().unwrap())).collect();
            let ours: Vec<(String, u64)> = fact.files.iter().map(|(n, b)| ((*n).to_owned(), *b)).collect();
            assert_eq!(files, ours, "{}: files and sizes", fact.id);
            assert!(c["license"].as_str().unwrap().starts_with(fact.license), "{}: license", fact.id);
            assert!(c["files"][0]["url"].as_str().unwrap().contains(fact.host), "{}: host", fact.id);
        }
    }

    /// The catalog's listing as the manager printed it for the vendor catalog
    /// (spikes/first-launch/api/vendor-list.json): Blender is optional and not
    /// offered; Ming and FFmpeg are the required download.
    #[test]
    fn the_signed_listing_becomes_the_needs_and_blender_is_not_offered() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/vendor-list.json")).unwrap();
        let listing: Value = serde_json::from_str(&text).unwrap();
        let listing = if listing.get("components").is_some() { listing } else { listing["result"].clone() };
        let base = std::env::temp_dir().join(format!("rw-setup-list-{}", std::process::id()));
        let places = Places { local_app_data: Some(base.join("Local")), developer: false, ..Default::default() };
        let files = catalog_files(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../components/vendor.windows-x64.json")));
        let s = status_from(&places, Some(&listing), &files, Catalog { trust: "development", accepted: true, ..Default::default() });
        let ming = s.needs.iter().find(|n| n.role == "weights").unwrap();
        assert!(ming.files.iter().any(|f| f.name == "model.safetensors" && f.bytes == 2_959_055_504), "{:?}", ming.files);
        assert_eq!(ming.files.iter().map(|f| f.bytes).sum::<u64>(), ming.bytes);
        let roles: Vec<&str> = s.needs.iter().map(|n| n.role.as_str()).collect();
        assert!(roles.contains(&"weights") && roles.contains(&"ffmpeg") && !roles.contains(&"blender"), "{roles:?}");
        assert_eq!(s.source, "catalog");
        assert_eq!(s.missing_bytes, listing["requiredDownloadBytes"].as_u64().unwrap(), "the catalog's figure, 3,118,262,289 bytes");
        assert!(!s.ready);
        // S10 review (P1): the room needed is the downloads kept in the cache plus the
        // installed copies, not 1.6 times the downloads. With the real catalog:
        // 3,118,262,289 + 4,072,536,894 (Ming copied out of the cache, FFmpeg's
        // declared expanded bound) + headroom = 7,325,016,911 bytes.
        assert_eq!(listing["requiredUnpackedSizeBytes"].as_u64().unwrap(), 4_072_536_894);
        assert_eq!(s.space_needed, 3_118_262_289 + 4_072_536_894 + HEADROOM);
        assert_eq!(s.space_needed, 7_325_016_911);
        assert_eq!(FIRST_LAUNCH_SPACE, s.space_needed, "the hardware check's figure is the setup's");
        assert!(s.space_needed as f64 > s.missing_bytes as f64 * 1.6, "the old allowance (4,989,219,662) was too low");
        for fact in &FIRST_LAUNCH {
            let listed = listing["components"].as_array().unwrap().iter().find(|c| c["runtimeFiles"].get(fact.role).is_some()).unwrap();
            assert_eq!(listed["unpackedSizeBytes"].as_u64(), Some(fact.unpacked), "{}: the pinned installed size matches the catalog", fact.id);
        }
    }

    fn found(key: &'static str, from: &'static str) -> tools::Found {
        tools::Found { key, what: key, path: Some(format!("C:\\fixture\\{key}")), from: Some(from), version: None, too_old: None }
    }
    fn vendor_listing() -> Value {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/vendor-list.json")).unwrap();
        let listing: Value = serde_json::from_str(&text).unwrap();
        if listing.get("components").is_some() { listing } else { listing["result"].clone() }
    }
    fn scratch_places(tag: &str) -> (PathBuf, Places) {
        let base = std::env::temp_dir().join(format!("rw-setup-{tag}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let places = Places { local_app_data: Some(base.join("Local")), developer: false, ..Default::default() };
        (base, places)
    }

    /// S10 review (P1): bytes already kept in the store's cache are not asked for again;
    /// the installed copy still is.
    #[test]
    fn space_needed_counts_what_is_cached_once() {
        let listing = vendor_listing();
        let (base, places) = scratch_places("cache");
        let ffmpeg = listing["components"].as_array().unwrap().iter().find(|c| c["id"] == "ffmpeg").unwrap();
        let dir = store(&places).unwrap().join("cache").join("ffmpeg").join(ffmpeg["version"].as_str().unwrap());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("partial.part"), vec![0u8; 1_000_000]).unwrap();
        let s = status_with(&places, &[], None, true, Some(&listing), &BTreeMap::new(), Catalog::default());
        let need = s.needs.iter().find(|n| n.id == "ffmpeg").unwrap();
        assert_eq!((need.cached_bytes, need.unpacked_bytes), (1_000_000, 1_073_741_824));
        assert_eq!(s.space_needed, 7_325_016_911 - 1_000_000);
        let _ = std::fs::remove_dir_all(base);
    }

    /// S10 review (P2): a part the component store serves from an earlier catalog
    /// generation is not the one offered: it is listed as an older version, it
    /// counts toward the download, and the set is not ready.
    #[test]
    fn an_older_generation_in_the_store_is_not_the_one_offered() {
        let listing = vendor_listing();
        let (base, places) = scratch_places("older");
        let version = |id: &str| listing["components"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()["version"].as_str().unwrap().to_owned();
        let report = [found("weights", "component store"), found("ffmpeg", "component store"), found("anchor", "bundled preset"), found("rw", "installed"), found("agents", "installed"), found("voice", "installed"), found("motion", "installed")];
        let older = tools::ActiveSet {
            generation: Some(2),
            catalog_sha256: Some("0".repeat(64)),
            versions: BTreeMap::from([("ming-voice".to_owned(), "0123456789abcdef0123456789abcdef01234567".to_owned()), ("ffmpeg".to_owned(), version("ffmpeg"))]),
        };
        let s = status_with(&places, &report, Some(&older), true, Some(&listing), &BTreeMap::new(), Catalog::default());
        let ming = s.needs.iter().find(|n| n.id == "ming-voice").unwrap();
        assert!(!ming.present && ming.installed_version.as_deref() == Some("0123456789abcdef0123456789abcdef01234567"), "{ming:?}");
        assert!(s.needs.iter().find(|n| n.id == "ffmpeg").unwrap().present, "the same FFmpeg version is the one offered");
        assert!(!s.ready);
        assert_eq!(s.installed_generation, Some(2));
        assert_eq!(s.missing_bytes, 2_998_795_070);
        // The current generation, at the offered versions: ready.
        let current = tools::ActiveSet { generation: Some(3), catalog_sha256: listing["catalogSha256"].as_str().map(str::to_owned), versions: BTreeMap::from([("ming-voice".to_owned(), version("ming-voice")), ("ffmpeg".to_owned(), version("ffmpeg"))]) };
        let s = status_with(&places, &report, Some(&current), true, Some(&listing), &BTreeMap::new(), Catalog::default());
        assert!(s.ready && s.installed_generation.is_none() && s.space_needed == 0, "{s:?}");
        // A part named by an explicit override is the user's choice, not the store's generation.
        let named = [found("weights", "environment"), found("ffmpeg", "engine.json"), found("anchor", "bundled preset"), found("rw", "installed"), found("agents", "installed"), found("voice", "installed"), found("motion", "installed")];
        assert!(status_with(&places, &named, Some(&older), true, Some(&listing), &BTreeMap::new(), Catalog::default()).ready);
        let _ = std::fs::remove_dir_all(base);
    }

    /// S10 review (P2): a program the installer carries is part of readiness, the
    /// sessions' engine tool beside rw-agents.exe included.
    #[test]
    fn a_missing_bundled_program_keeps_setup_from_ready() {
        let listing = vendor_listing();
        let (base, places) = scratch_places("helpers");
        let mut report = vec![found("weights", "environment"), found("ffmpeg", "environment"), found("anchor", "bundled preset"), found("rw", "installed"), found("agents", "installed"), found("voice", "installed"), found("motion", "installed")];
        assert!(status_with(&places, &report, None, true, Some(&listing), &BTreeMap::new(), Catalog::default()).ready);
        let s = status_with(&places, &report, None, false, Some(&listing), &BTreeMap::new(), Catalog::default());
        assert!(!s.ready && s.reinstall == ["the sessions' engine tool (rw-agent-mcp.exe)"], "{:?}", s.reinstall);
        report[6] = tools::Found { key: "motion", what: "the motion renderer (rw-motion.exe)", path: None, from: None, version: None, too_old: None };
        let s = status_with(&places, &report, None, true, Some(&listing), &BTreeMap::new(), Catalog::default());
        assert!(!s.ready && s.reinstall == ["the motion renderer (rw-motion.exe)"], "{:?}", s.reinstall);
        assert!(s.needs.iter().all(|n| n.present), "every download is here; only a reinstall is missing");
        let _ = std::fs::remove_dir_all(base);
    }

    /// slice4-components: the listing names the verifying key and each file; progress names the host.
    #[test]
    fn the_listing_names_its_key_and_files_and_progress_its_host() {
        let listing = serde_json::json!({"trust":"development","signingKeyId":"sha256:3097e2dee2cb4a34b53840cdb705aed71067c36f68db0e0f559c3f3fa043315f",
            "components":[{"id":"ming-voice","files":[{"name":"model.safetensors","sizeBytes":2_959_055_504u64,"sha256":"a"},{"name":null,"sizeBytes":28_303_423,"sha256":"b"}]},
                          {"id":"ffmpeg","files":[{"name":"ffmpeg-9.1-essentials_build.zip","sizeBytes":119_467_219,"sha256":"c"}]}]});
        let fallback = BTreeMap::from([("ming-voice".to_owned(), vec![FileFact { name: "x".into(), bytes: 1 }, FileFact { name: "campplus.onnx".into(), bytes: 28_303_423 }])]);
        let files = listed_files(&listing, fallback);
        let names: Vec<&str> = files["ming-voice"].iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["model.safetensors", "campplus.onnx"], "an unnamed archive keeps the catalog's name");
        assert_eq!(files["ffmpeg"][0].bytes, 119_467_219);
        let mut t = Tally::default();
        let p = t.line(r#"{"component":"ffmpeg","phase":"download","sha256":"c","mirror":1,"received":10,"total":20,"sourceHost":"release-assets.githubusercontent.com","sourceKind":"response"}"#).unwrap();
        assert_eq!((p.source_host.as_deref(), p.source_kind.as_deref(), p.mirror), (Some("release-assets.githubusercontent.com"), Some("response"), 1));
        let cache = t.line(r#"{"component":"ffmpeg","phase":"check_cache","sha256":"c","received":20,"total":20,"sourceHost":null}"#).unwrap();
        assert!(cache.source_host.is_none() && cache.source_kind.is_none());
        let odd = t.line(r#"{"component":"ffmpeg","phase":"download","sha256":"c","received":1,"total":2,"sourceHost":"evil.example/path?x","sourceKind":"request"}"#).unwrap();
        assert!(odd.source_host.is_none(), "only a bare hostname is shown");
    }

    #[test]
    fn progress_lines_become_component_totals_and_errors_plain_words() {
        let mut t = Tally::default();
        t.totals.insert("ming".into(), 100);
        assert!(t.line("not json").is_none());
        let a = t.line(r#"{"component":"ming","phase":"check_cache","sha256":"","mirror":0,"received":0,"total":0}"#).unwrap();
        assert_eq!((a.received, a.total, a.phase.as_str()), (0, 100, "check_cache"));
        t.line(r#"{"component":"ming","phase":"download","sha256":"aa","mirror":0,"received":40,"total":60}"#).unwrap();
        let b = t.line(r#"{"component":"ming","phase":"download","sha256":"bb","mirror":1,"received":30,"total":40}"#).unwrap();
        assert_eq!((b.received, b.mirror), (70, 1));
        // A retry of file aa from the start replaces its count.
        let c = t.line(r#"{"component":"ming","phase":"download","sha256":"aa","mirror":1,"received":5,"total":60}"#).unwrap();
        assert_eq!(c.received, 35);
        assert_eq!(said("{\"component\":\"x\"}\nsource 1: connection refused\n"), "Source 1: connection refused.");
        assert_eq!(said(""), "The component manager stopped.");
    }

    #[test]
    fn without_a_manager_the_pinned_facts_show_and_the_download_says_why() {
        if std::env::var_os("RW_COMPONENTS_EXE").is_some() {
            return;
        }
        let base = std::env::temp_dir().join(format!("rw-setup-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let install = base.join("Reelwright");
        std::fs::create_dir_all(install.join("bin")).unwrap();
        let places = Places { resources: Some(install.clone()), beside: Some(install.clone()), local_app_data: Some(base.join("Local")), developer: false, ..Default::default() }.with_app_version("0.0.1-beta.1");
        let s = status(&places);
        assert_eq!((s.source, s.catalog.trust, s.catalog.accepted), ("pinned", "none", false));
        assert!(s.catalog.problem.as_deref().unwrap().contains("rw-components.exe"));
        assert_eq!(s.needs.len(), 2);
        let err = download(&places, &AtomicBool::new(false), |_| panic!("nothing runs")).unwrap_err();
        assert_eq!(err.title, "The download cannot start in this copy");
        assert!(!base.join("Local").exists(), "nothing was written");
        let _ = std::fs::remove_dir_all(base);
    }

    /// A release ships no signature file: the manager is given `-`, the guess is
    /// "pinned", and the manager's own report then decides. A signature file
    /// beside the catalog is still passed, the production one first.
    #[test]
    fn without_a_signature_file_the_manager_is_given_none_and_trust_is_pinned() {
        if std::env::var_os("RW_COMPONENTS_EXE").is_some() || std::env::var_os("RW_COMPONENT_CATALOG").is_some() {
            return;
        }
        let base = std::env::temp_dir().join(format!("rw-setup-pin-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let install = base.join("Reelwright");
        let dir = install.join("bin").join("components");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(install.join("bin").join("rw-components.exe"), b"fixture").unwrap();
        std::fs::write(dir.join(CATALOG), b"{}").unwrap();
        let places = Places { resources: Some(install.clone()), local_app_data: Some(base.join("Local")), developer: false, ..Default::default() }.with_app_version("0.0.1-beta.1");
        let mut catalog = Catalog { trust: "none", ..Default::default() };
        let m = manager(&places, &mut catalog).expect("a manager without a signature file");
        assert_eq!((m.signature.as_deref(), m.trust, m.signature_arg()), (None, "pinned", std::ffi::OsString::from("-")));
        assert_eq!((catalog.trust, catalog.signature.as_deref(), catalog.problem.as_deref()), ("pinned", None, None));
        std::fs::write(dir.join(DEVELOPMENT_SIGNATURE), b"00").unwrap();
        let m = manager(&places, &mut Catalog::default()).unwrap();
        assert_eq!((m.trust, m.signature_arg()), ("development", dir.join(DEVELOPMENT_SIGNATURE).into_os_string()));
        std::fs::write(dir.join(PRODUCTION_SIGNATURE), b"00").unwrap();
        assert_eq!(manager(&places, &mut Catalog::default()).unwrap().trust, "production");
        let _ = std::fs::remove_dir_all(base);
    }

    /// The manager's listing of a pinned catalog has no key; its refusals are explained.
    #[test]
    fn a_pinned_listing_is_accepted_and_refusals_say_why() {
        let listing = serde_json::json!({"generation":3,"trust":"pinned","catalogSha256":"258b2d980bd9556df5930835e5e247072fb1ac088556c065821292e4b247655b","minimumAppVersion":"0.0.1-beta.1","components":[]});
        let mut catalog = Catalog { trust: "pinned", ..Default::default() };
        accepted(&mut catalog, &listing);
        assert_eq!((catalog.trust, catalog.accepted, catalog.key_id.as_deref(), catalog.generation), ("pinned", true, None, Some(3)));
        assert_eq!(catalog.sha256.as_deref(), Some("258b2d980bd9556df5930835e5e247072fb1ac088556c065821292e4b247655b"));
        let mut guessed = Catalog { trust: "production", ..Default::default() };
        accepted(&mut guessed, &listing);
        assert_eq!(guessed.trust, "pinned", "the manager's report wins over the file-name guess");
        let changed = explained("pinned", said("this copy of Reelwright accepts only the download catalog it was built with, and this catalog is different"));
        assert!(changed.starts_with("This copy of Reelwright accepts only") && changed.ends_with("changed or replaced."), "{changed}");
        let keyed = explained("pinned", said("this component manager checks the catalog's signature, and no signature file was given"));
        assert!(keyed.ends_with("no signature file is beside the catalog."), "{keyed}");
        assert_eq!(explained("production", "Source 1: refused.".into()), "Source 1: refused.");
    }
}
