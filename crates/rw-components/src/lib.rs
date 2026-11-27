mod disk;
mod download;
mod install;
mod manifest;
mod setup;
mod state;
pub use setup::{Cancellation, Cancelled, Listing, Locations};
use sha2::{Digest, Sha256};
pub use state::Activation;
use state::State;

use anyhow::{Context, Result, ensure};
use disk::{Dir, regular};
use manifest::Manifest;
use rayon::prelude::*;
use reqwest::Client;
#[cfg(test)]
use reqwest::ClientBuilder;
use serde::Serialize;
use std::{collections::BTreeMap, io::Write, time::Duration};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub use manifest::Manifest as ComponentManifest;
pub use manifest::{Payload, Rule};

#[derive(Serialize, Debug)]
pub struct Progress {
    pub component: String,
    pub phase: &'static str,
    /// Signed payload filename when this event describes a download.
    pub name: Option<String>,
    pub sha256: String,
    /// Zero-based index in the manifest's ordered URL list.
    pub mirror: usize,
    /// Hostname only. A request names the selected mirror; a response names the
    /// serving host after redirects. Cache hits and local phases have no host.
    #[serde(rename = "sourceHost")]
    pub source_host: Option<String>,
    #[serde(rename = "sourceKind", skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<&'static str>,
    pub received: u64,
    pub total: u64,
}

impl Progress {
    fn download(
        component: &str,
        payload: &Payload,
        mirror: usize,
        received: u64,
        source: Option<(&'static str, &str)>,
    ) -> Self {
        Self {
            component: component.to_owned(),
            phase: "download",
            name: payload.file_name(),
            sha256: payload.sha256.clone(),
            mirror,
            source_host: source.map(|(_, host)| host.to_owned()),
            source_kind: source.map(|(kind, _)| kind),
            received,
            total: payload.size_bytes,
        }
    }
    fn stage(component: &str, phase: &'static str) -> Self {
        Self {
            component: component.to_owned(),
            phase,
            name: None,
            sha256: String::new(),
            mirror: 0,
            source_host: None,
            source_kind: None,
            received: 0,
            total: 0,
        }
    }
}

/// The signature argument meaning "none": accepted only by a build that pins
/// the catalog's SHA-256 (a release built without a publisher key).
pub const NO_SIGNATURE: &str = "-";

/// A manifest becomes installable only after it is authenticated: by the
/// SHA-256 this build pins (trust "pinned"), or by a signature against the
/// binary's public key ("production" or "development").
pub struct Component {
    catalog: Manifest,
    digest: String,
    trust: &'static str,
    /// Absent for a pinned catalog: no key verified it.
    signing_key_id: Option<String>,
    signed_bytes: Vec<u8>,
    signature: String,
}

impl Component {
    /// Pass the running Reelwright host version that will consume the installed components.
    /// A pinned build ignores `signature` (pass [`NO_SIGNATURE`]); a key build requires one.
    pub fn open(bytes: &[u8], signature: &str, app_version: &str) -> Result<Self> {
        ensure!(
            bytes.len() <= 256 * 1024 && signature.len() <= 256,
            "oversized manifest or signature"
        );
        Self::authenticated(bytes, signature, app_version)
    }

    /// A release built without a publisher key: the pin decides, not a signature.
    #[cfg(rw_pinned_catalog)]
    fn authenticated(bytes: &[u8], _signature: &str, app_version: &str) -> Result<Self> {
        Self::with_pin(bytes, env!("RW_COMPONENT_CATALOG_SHA256"), app_version)
    }

    #[cfg(not(rw_pinned_catalog))]
    fn authenticated(bytes: &[u8], signature: &str, app_version: &str) -> Result<Self> {
        let given = signature.trim();
        ensure!(
            !given.is_empty() && given != NO_SIGNATURE,
            "this component manager checks the catalog's signature, and no signature file was given"
        );
        #[cfg(rw_debug_catalog_keys)]
        let public = if bytes
            == include_bytes!("../fixtures/v1/blender.windows-x64.json")
        {
            include_str!("spike-public.hex").trim()
        } else if bytes == include_bytes!("../../../components/vendor.windows-x64.json") {
            include_str!("dev-vendor-public.hex").trim()
        } else {
            include_str!("spike-v2-public.hex").trim()
        };
        #[cfg(not(rw_debug_catalog_keys))]
        let public = env!("RW_COMPONENT_PUBLIC_KEY_HEX");
        let key = hex::decode(public)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("invalid compiled key length"))?;
        let trust = if cfg!(rw_debug_catalog_keys) {
            "development"
        } else {
            "production"
        };
        Self::with_key(bytes, signature, &key, app_version, trust)
    }

    #[cfg_attr(all(rw_pinned_catalog, not(test)), allow(dead_code))]
    fn with_key(
        bytes: &[u8],
        signature: &str,
        key: &[u8; 32],
        app_version: &str,
        trust: &'static str,
    ) -> Result<Self> {
        Ok(Self {
            catalog: Manifest::verified(bytes, signature, key, app_version)?,
            trust,
            signing_key_id: Some(format!("sha256:{}", hex::encode(Sha256::digest(key)))),
            digest: hex::encode(Sha256::digest(bytes)),
            signed_bytes: bytes.to_vec(),
            signature: signature.trim().to_owned(),
        })
    }

    /// Accept exactly the catalog whose SHA-256 is `pin` (lowercase hex), with
    /// the same parsing, app-version and minimum-version checks as a signed one.
    /// The installer that carries this binary and its catalog is admitted by its
    /// own SHA-256, which covers the pin as strongly as a signature would.
    #[cfg_attr(not(any(rw_pinned_catalog, test)), allow(dead_code))]
    fn with_pin(bytes: &[u8], pin: &str, app_version: &str) -> Result<Self> {
        let digest = hex::encode(Sha256::digest(bytes));
        ensure!(
            pin.len() == 64 && digest == pin,
            "this copy of Reelwright accepts only the download catalog it was built with, and this catalog is different"
        );
        Ok(Self {
            catalog: Manifest::admitted(bytes, app_version)?,
            trust: "pinned",
            signing_key_id: None,
            digest,
            signed_bytes: bytes.to_vec(),
            signature: NO_SIGNATURE.to_owned(),
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.catalog
    }

    /// Read the currently activated set while a newer catalog downloads.
    /// Consumers select their installed version from this snapshot.
    pub fn active(root: &Path) -> Result<Option<Activation>> {
        let root = Dir::root(root, false)?;
        if !root.path().join("registry/state.json").try_exists()? {
            return Ok(None);
        }
        let registry = root.registry_snapshot()?;
        let active = State::read(&registry)?.and_then(|s| s.active);
        if let Some(set) = &active {
            for (id, version) in &set.components {
                manifest::identifier(id)?;
                manifest::identifier(version)?;
            }
        }
        Ok(active)
    }

    pub fn fetch(&self, root: &Path, notify: impl Fn(Progress) + Sync) -> Result<PathBuf> {
        self.install(root, &[], &Cancellation::default(), notify)?;
        Ok(self.output(&Dir::root(root, false)?))
    }

    /// Resume verified payloads and add the requested optional IDs. Previously
    /// selected components remain active together, or are updated as one set.
    pub fn install(
        &self,
        root: &Path,
        include: &[String],
        stop: &Cancellation,
        notify: impl Fn(Progress) + Sync,
    ) -> Result<Locations> {
        self.install_with(
            root,
            include,
            stop,
            &notify,
            |cache, id, payload, notify, stop| {
                download::acquire(cache, id, payload, Client::builder(), notify, stop)
            },
        )
    }

    #[cfg(test)]
    fn fetch_with(
        &self,
        root: &Path,
        notify: download::Notify,
        builder: impl Fn() -> ClientBuilder + Sync,
    ) -> Result<PathBuf> {
        self.install_with(
            root,
            &[],
            &Cancellation::default(),
            notify,
            |cache, id, payload, notify, stop| {
                download::acquire(cache, id, payload, builder(), notify, stop)
            },
        )?;
        Ok(self.output(&Dir::root(root, false)?))
    }

    fn install_with(
        &self,
        root: &Path,
        include: &[String],
        stop: &Cancellation,
        notify: download::Notify,
        acquire: impl Fn(&Dir, &str, &Payload, download::Notify, &Cancellation) -> Result<()> + Sync,
    ) -> Result<Locations> {
        stop.check()?;
        self.selection(include, None)?;
        let root = Dir::root(root, true)?;
        let lock = regular(&root.path().join("catalog.lock"), true, false, true)?;
        loop {
            stop.check()?;
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Err(e) => return Err(e.into()),
            }
        }
        let registry = root.sub(Path::new("registry"), true)?.for_publish()?;
        let mut state = match State::read(&registry)? {
            Some(state) => state,
            None => {
                ensure!(
                    !root.path().join("installed").exists(),
                    "missing catalog registry for an existing store"
                );
                State::default()
            }
        };
        let selected = self.selection(include, state.active.as_ref())?;
        state.accept(&root, &registry, self)?;
        let mut plans = Vec::new();
        for c in &selected {
            plans.push((
                *c,
                root.sub(&Path::new("cache").join(&c.id).join(&c.version), true)?,
            ));
        }
        let workers = selected
            .iter()
            .map(|c| c.files.len())
            .sum::<usize>()
            .clamp(1, 3);
        let result = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()?
            .install(|| {
                plans.par_iter().try_for_each(|(c, cache)| {
                    c.files.par_iter().try_for_each(|payload| {
                        stop.check()?;
                        acquire(cache, &c.id, payload, notify, stop)
                    })
                })
            });
        stop.check()?;
        result?;
        for (c, cache) in plans {
            stop.check()?;
            notify(Progress::stage(&c.id, "install"));
            let result = Self::prepare(c, &root, &cache, stop);
            stop.check()?;
            result?;
        }
        let next = Activation {
            generation: self.catalog.generation,
            catalog_sha256: self.digest.clone(),
            components: selected
                .iter()
                .map(|c| (c.id.clone(), c.version.clone()))
                .collect::<BTreeMap<_, _>>(),
        };
        let landed = self.locations(&root, &next, include)?;
        self.retain_catalog(&registry)?;
        stop.begin_commit()?;
        state.activate(&registry, self, &selected)?;
        notify(Progress::stage("", "active"));
        Ok(landed)
    }

    /// Keep the exact catalog (and its signature, or `-` when pinned) that
    /// describes the active registry. During a later interrupted update
    /// consumers can still locate the previous set.
    fn retain_catalog(&self, registry: &Dir) -> Result<()> {
        // A pinned catalog is authenticated by its digest, which names the file,
        // so a signature kept by a development build of the same bytes is
        // replaced by `-` rather than refused, and a kept `-` by a signature.
        let pinned = self.trust == "pinned";
        for (ext, data, replaceable) in [
            ("json", self.signed_bytes.as_slice(), false),
            ("sig", self.signature.as_bytes(), pinned),
        ] {
            let path = registry.path().join(format!("{}.{}", self.digest, ext));
            let same = if path.try_exists()? {
                let mut file = disk::snapshot_file(&path)?;
                let mut old = Vec::new();
                if file.metadata()?.len() <= 256 * 1024 {
                    std::io::Read::read_to_end(&mut file, &mut old)?;
                }
                let same = old == data;
                ensure!(
                    same || replaceable || (ext == "sig" && old == NO_SIGNATURE.as_bytes()),
                    "retained catalog changed"
                );
                Some(same)
            } else {
                None
            };
            if same == Some(true) {
                continue;
            }
            let next = registry.path().join("catalog.next");
            let mut file = regular(&next, true, false, false)?;
            file.set_len(0)?;
            file.write_all(data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&next, path)?;
        }
        Ok(())
    }
    fn output(&self, root: &Dir) -> PathBuf {
        if let [single] = self.catalog.components.as_slice()
            && !single.optional
        {
            single.install_path(root.path())
        } else {
            root.path().join("registry/state.json")
        }
    }

    fn prepare(
        component: &manifest::Definition,
        root: &Dir,
        cache: &Dir,
        stop: &Cancellation,
    ) -> Result<()> {
        let id = Path::new(&component.id);
        let version = Path::new(&component.version);
        let installed = root
            .sub(&Path::new("installed").join(id), true)?
            .for_publish()?;
        let location = installed.path().join(version);

        match fs::symlink_metadata(&location) {
            Ok(_) => {
                install::materialize_with(
                    component,
                    cache,
                    &installed.sub(version, false)?,
                    true,
                    stop,
                )?;
                return Ok(());
            }
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }

        // A deterministic work directory can be reclaimed after a process kill.
        // No archive data becomes visible in installed/ before the final rename.
        let staging = root.sub(&Path::new("staging").join(id), true)?;
        let stage = staging.path().join(version);
        match fs::symlink_metadata(&stage) {
            Ok(meta) => {
                ensure!(
                    disk::plain(&meta) && meta.is_dir(),
                    "unsafe prior staging directory"
                );
                for item in walkdir::WalkDir::new(&stage).follow_links(false) {
                    ensure!(
                        disk::plain(&fs::symlink_metadata(item?.path())?),
                        "reparse point in prior staging directory"
                    );
                }
                fs::remove_dir_all(&stage)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
        let work = staging.sub(version, true)?;
        let assembled = install::materialize_with(component, cache, &work, false, stop);
        drop(work);
        if let Err(e) = assembled {
            fs::remove_dir_all(&stage).context("clean failed installation")?;
            return Err(e);
        }
        fs::rename(stage, &location).context("atomic installation rename")?;
        Ok(())
    }

    pub fn verify(&self, root: &Path) -> Result<PathBuf> {
        self.verify_selected(root, &[])?;
        Ok(self.output(&Dir::root(root, false)?))
    }

    pub fn verify_selected(&self, root: &Path, include: &[String]) -> Result<Locations> {
        let root = Dir::root(root, false)?;
        let lock = regular(&root.path().join("catalog.lock"), false, false, true)?;
        lock.lock_shared()?;
        let registry = root.sub(Path::new("registry"), false)?;
        let active = State::read(&registry)?
            .and_then(|s| s.active)
            .context("no active catalog")?;
        let landed = self.locations(&root, &active, include)?;
        for c in self.selection(include, Some(&active))? {
            let version = Path::new(&c.id).join(&c.version);
            let cache = root.sub(&Path::new("cache").join(&version), false)?;
            let installed = root.sub(&Path::new("installed").join(version), false)?;
            install::materialize(c, &cache, &installed, true)?;
        }
        Ok(landed)
    }

    /// Look up runtime files in one active snapshot while another catalog is
    /// downloading. verify_selected performs the separate full content check.
    pub fn locate_active(root: &Path, app_version: &str) -> Result<Locations> {
        use std::io::Read;
        let root = Dir::root(root, false)?;
        let registry = root.registry_snapshot()?;
        let active = State::read(&registry)?
            .and_then(|s| s.active)
            .context("no active catalog")?;
        let hash = &active.catalog_sha256;
        ensure!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid active catalog digest"
        );
        let read = |ext: &str, limit: u64| -> Result<Vec<u8>> {
            let f = disk::snapshot_file(&registry.path().join(format!("{hash}.{ext}")))?;
            let mut buf = Vec::new();
            f.take(limit + 1).read_to_end(&mut buf)?;
            ensure!((buf.len() as u64) <= limit, "oversized retained catalog");
            Ok(buf)
        };
        let c = Self::open(
            &read("json", 256 * 1024)?,
            std::str::from_utf8(&read("sig", 256)?)?,
            app_version,
        )?;
        c.locations(&root, &active, &[])
    }
}

#[cfg(test)]
mod tests;
