#[allow(dead_code)]
#[path = "../../bundled-voice.rs"]
mod bundled_voice;
use crate::{
    Component,
    disk::{Dir, snapshot_file},
    manifest::{Definition, checked_path},
    state::Activation,
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    io::Read,
    path::{Path, PathBuf},
};
use tokio::sync::watch;

#[derive(Debug)]
pub struct Cancelled;
impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("component installation cancelled")
    }
}
impl std::error::Error for Cancelled {}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Running,
    Cancelled,
    Committing,
}

/// Use one token for each attempt. A true return from cancel guarantees that
/// this attempt cannot publish an activation, even if all payloads have arrived.
#[derive(Clone)]
pub struct Cancellation(watch::Sender<Phase>);
impl Default for Cancellation {
    fn default() -> Self {
        Self(watch::channel(Phase::Running).0)
    }
}
impl Cancellation {
    pub fn cancel(&self) -> bool {
        self.0.send_if_modified(|phase| {
            if *phase != Phase::Running {
                return false;
            }
            *phase = Phase::Cancelled;
            true
        })
    }
    pub(crate) fn check(&self) -> Result<()> {
        if *self.0.borrow() == Phase::Cancelled {
            Err(Cancelled.into())
        } else {
            Ok(())
        }
    }
    pub(crate) fn begin_commit(&self) -> Result<()> {
        let accepted = self.0.send_if_modified(|phase| {
            if *phase != Phase::Running {
                return false;
            }
            *phase = Phase::Committing;
            true
        });
        self.check()?;
        ensure!(accepted, "use a new cancellation token for each install");
        Ok(())
    }
    pub(crate) async fn run_until_cancelled<T>(
        &self,
        work: impl std::future::Future<Output = Result<T>>,
    ) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.wait() => Err(Cancelled.into()),
            result = work => result,
        }
    }
    async fn wait(&self) {
        let mut receiver = self.0.subscribe();
        let _ = receiver.wait_for(|state| *state == Phase::Cancelled).await;
    }
    pub(crate) fn reader<R: Read>(&self, reader: R) -> CheckedReader<'_, R> {
        CheckedReader(reader, self)
    }
}
pub(crate) struct CheckedReader<'a, R>(R, &'a Cancellation);
impl<R: Read> Read for CheckedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.1.check().is_err() {
            return Err(std::io::Error::other(Cancelled));
        }
        self.0.read(buf)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing<'a> {
    pub generation: u64,
    /// How the exact catalog bytes were authenticated: "pinned" (their SHA-256
    /// is compiled into this build; `catalogSha256` is that pin), "production"
    /// or "development" (an Ed25519 signature). For a signature, the SHA-256
    /// fingerprint of the raw verification key; absent for a pinned catalog.
    pub trust: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signing_key_id: Option<&'a str>,
    pub catalog_sha256: &'a str,
    pub minimum_app_version: &'a str,
    /// Present only when the exact fixed preset was verified beside the calling program.
    pub bundled_anchor: Option<PathBuf>,
    pub components: Vec<Entry<'a>>,
    pub missing_first_launch_roles: Vec<&'static str>,
    pub required_download_bytes: u64,
    pub required_unpacked_size_bytes: u64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry<'a> {
    pub id: &'a str,
    pub version: &'a str,
    pub purpose: &'a str,
    pub license: &'a str,
    pub notices: &'a str,
    pub optional: bool,
    pub download_bytes: u64,
    pub unpacked_size_bytes: u64,
    pub installed_bytes: Option<u64>,
    pub runtime_files: &'a BTreeMap<String, String>,
    pub files: Vec<FileFact<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileFact<'a> {
    pub name: Option<String>,
    pub size_bytes: u64,
    pub sha256: &'a str,
}

impl<'a> From<&'a crate::Payload> for FileFact<'a> {
    fn from(payload: &'a crate::Payload) -> Self {
        Self {
            name: payload.file_name(),
            size_bytes: payload.size_bytes,
            sha256: &payload.sha256,
        }
    }
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Locations {
    pub generation: u64,
    pub catalog_sha256: String,
    pub components: BTreeMap<String, PathBuf>,
    /// Absolute paths for native consumers. The weights role returns the model directory.
    pub runtime_files: BTreeMap<String, PathBuf>,
    pub first_launch_ready: bool,
    pub bundled_anchor: Option<PathBuf>,
    pub missing_first_launch_roles: Vec<&'static str>,
}
impl Component {
    fn missing_first_launch_roles(&self, bundled: bool) -> Vec<&'static str> {
        ["weights", "anchor", "ffmpeg"]
            .into_iter()
            .filter(|role| {
                !(*role == "anchor" && bundled)
                    && !self
                        .catalog
                        .components
                        .iter()
                        .any(|c| !c.optional && c.runtime_files.contains_key(*role))
            })
            .collect()
    }

    fn bundled_anchor() -> Option<PathBuf> {
        bundled_voice::bundled(&bundled_voice::beside_executable().ok()?)
            .ok()
            .map(|pin| pin.path)
    }

    pub fn list(&self) -> Listing<'_> {
        let bundled_anchor = Self::bundled_anchor();
        let components: Vec<_> = self
            .catalog
            .components
            .iter()
            .map(|c| Entry {
                id: &c.id,
                version: &c.version,
                purpose: &c.purpose,
                license: &c.license,
                notices: &c.notices,
                optional: c.optional,
                download_bytes: c.files.iter().map(|p| p.size_bytes).sum(),
                unpacked_size_bytes: c.files.iter().map(|p| p.max_installed_bytes).sum(),
                installed_bytes: c
                    .files
                    .iter()
                    .map(|p| {
                        p.installed_bytes.or_else(|| {
                            matches!(&p.unpack, crate::Rule::Copy { .. }).then_some(p.size_bytes)
                        })
                    })
                    .sum(),
                runtime_files: &c.runtime_files,
                files: c.files.iter().map(FileFact::from).collect(),
            })
            .collect();
        Listing {
            generation: self.catalog.generation,
            trust: self.trust,
            signing_key_id: self.signing_key_id.as_deref(),
            catalog_sha256: &self.digest,
            minimum_app_version: &self.catalog.minimum_app_version,
            missing_first_launch_roles: self.missing_first_launch_roles(bundled_anchor.is_some()),
            bundled_anchor,
            required_download_bytes: components
                .iter()
                .filter(|c| !c.optional)
                .map(|c| c.download_bytes)
                .sum(),
            required_unpacked_size_bytes: components
                .iter()
                .filter(|c| !c.optional)
                .map(|c| c.unpacked_size_bytes)
                .sum(),
            components,
        }
    }

    pub(crate) fn selection<'a>(
        &'a self,
        include: &[String],
        previous: Option<&Activation>,
    ) -> Result<Vec<&'a Definition>> {
        let wanted: BTreeSet<_> = include.iter().map(String::as_str).collect();
        for id in &wanted {
            ensure!(
                self.catalog.components.iter().any(|c| c.id == *id),
                "unknown component {id}"
            );
        }
        let chosen = self
            .catalog
            .components
            .iter()
            .filter(|c| {
                !c.optional
                    || wanted.contains(c.id.as_str())
                    || previous.is_some_and(|set| set.components.contains_key(&c.id))
            })
            .collect();
        Ok(chosen)
    }

    pub(crate) fn locations(
        &self,
        root: &Dir,
        active: &Activation,
        include: &[String],
    ) -> Result<Locations> {
        ensure!(
            active.catalog_sha256 == self.digest && active.generation == self.catalog.generation,
            "catalog is not active"
        );
        let mut components = BTreeMap::new();
        let mut runtime_files = BTreeMap::new();
        for c in self.selection(include, Some(active))? {
            ensure!(
                active.components.get(&c.id) == Some(&c.version),
                "component {} is not active at the signed version",
                c.id
            );
            let dir = root
                .sub(Path::new("installed"), false)?
                .anchored_child(std::ffi::OsStr::new(&c.id))?
                .sub(Path::new(&c.version), false)?;
            for (role, relative) in &c.runtime_files {
                let checked = checked_path(relative)?;
                let parent = dir.sub(
                    checked.parent().context("runtime file lacks parent")?,
                    false,
                )?;
                let file = parent
                    .path()
                    .join(checked.file_name().context("invalid runtime file")?);
                snapshot_file(&file).with_context(|| {
                    format!("missing or unsafe runtime file {role} for {}", c.id)
                })?;
                runtime_files.insert(
                    role.clone(),
                    if role == "weights" {
                        parent.path().to_owned()
                    } else {
                        file
                    },
                );
            }
            components.insert(c.id.clone(), dir.path().to_owned());
        }
        ensure!(
            components.len() == active.components.len(),
            "unexpected active component"
        );
        let bundled = Self::bundled_anchor();
        let missing_first_launch_roles = self.missing_first_launch_roles(bundled.is_some());
        let bundled_anchor = bundled.filter(|_| !runtime_files.contains_key("anchor"));
        if let Some(preset) = &bundled_anchor {
            runtime_files.insert("anchor".to_string(), preset.clone());
        }
        Ok(Locations {
            first_launch_ready: missing_first_launch_roles.is_empty(),
            bundled_anchor,
            missing_first_launch_roles,
            generation: active.generation,
            catalog_sha256: active.catalog_sha256.clone(),
            components,
            runtime_files,
        })
    }
}
