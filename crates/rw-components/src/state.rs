use crate::{
    Component,
    disk::{Dir, regular, snapshot_file},
    install,
    manifest::Definition,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{ErrorKind, Write},
    path::Path,
};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct State {
    highest_generation: u64,
    highest_digest: String,
    /// Once accepted, a component's version fixes its payload bytes and extraction layout.
    #[serde(default)]
    versions: BTreeMap<String, String>,
    #[serde(default)]
    activated_generation: Option<u64>,
    pub(crate) active: Option<Activation>,
}

/// Version directories below installed/ that constitute the entire active set.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Activation {
    pub generation: u64,
    pub catalog_sha256: String,
    pub components: BTreeMap<String, String>,
}

impl State {
    pub(crate) fn read(dir: &Dir) -> Result<Option<Self>> {
        let path = dir.path().join("state.json");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            result => {
                result?;
                let file = snapshot_file(&path)?;
                ensure!(
                    file.metadata()?.len() <= 256 * 1024,
                    "oversized component registry"
                );
                let state: Self =
                    serde_json::from_reader(file).context("invalid component registry")?;
                if let Some(active) = &state.active {
                    ensure!(
                        active.generation > 0
                            && active.generation <= state.highest_generation
                            && state
                                .activated_generation
                                .is_none_or(|g| g == active.generation)
                            && (active.generation < state.highest_generation
                                || active.catalog_sha256 == state.highest_digest),
                        "active component receipt disagrees with the accepted or activated generation"
                    );
                } else {
                    ensure!(
                        state.activated_generation.is_none(),
                        "active component receipt is missing"
                    );
                }
                Ok(Some(state))
            }
        }
    }

    pub(crate) fn accept(&mut self, root: &Dir, dir: &Dir, c: &Component) -> Result<()> {
        let next = c.catalog.generation;
        ensure!(
            next >= self.highest_generation,
            "manifest rollback refused: {next} < {}",
            self.highest_generation
        );
        if next == self.highest_generation {
            ensure!(
                self.highest_digest == c.digest,
                "different manifest for an accepted generation"
            );
        }

        let mut changed = next != self.highest_generation;
        for component in &c.catalog.components {
            let key = format!("{}/{}", component.id, component.version).to_ascii_lowercase();
            let identity = component.payload_identity()?;
            if let Some(prior) = self.versions.get(&key) {
                ensure!(
                    prior == &identity,
                    "immutable component {key}: signed payload bytes or layout changed; publish a new version"
                );
            } else {
                let active = self.active.as_ref().is_some_and(|set| {
                    set.components.iter().any(|(id, version)| {
                        id.eq_ignore_ascii_case(&component.id)
                            && version.eq_ignore_ascii_case(&component.version)
                    })
                });
                verify_legacy(root, component, active)
                    .with_context(|| format!("immutable component {key}: cannot establish matching prior payload bytes and layout"))?;
                self.versions.insert(key, identity);
                changed = true;
            }
        }
        if !changed {
            return Ok(());
        }
        self.highest_generation = next;
        self.highest_digest.clone_from(&c.digest);
        self.save(dir)
    }

    pub(crate) fn activate(
        &mut self,
        dir: &Dir,
        c: &Component,
        selected: &[&Definition],
    ) -> Result<()> {
        self.activated_generation = Some(c.catalog.generation);
        self.active = Some(Activation {
            generation: c.catalog.generation,
            catalog_sha256: c.digest.clone(),
            components: selected
                .iter()
                .map(|m| (m.id.clone(), m.version.clone()))
                .collect(),
        });
        self.save(dir)
    }

    fn save(&self, dir: &Dir) -> Result<()> {
        let bytes = serde_json::to_vec(self)?;
        ensure!(bytes.len() <= 256 * 1024, "oversized component registry");
        let next = dir.path().join("state.next");
        let mut out = regular(&next, true, false, false)?;
        out.set_len(0)?;
        out.write_all(&bytes)?;
        out.flush()?;
        out.sync_all()?;
        drop(out);
        fs::rename(next, dir.path().join("state.json")).context("publish component registry")
    }
}

/// Old registries had no per-version identities. Establish the identity from the retained
/// content-addressed archive(s) and the existing installed tree before accepting new URLs.
fn verify_legacy(root: &Dir, component: &Definition, previously_active: bool) -> Result<()> {
    let version = Path::new(&component.id).join(&component.version);
    let installed = existing_dir(root, &Path::new("installed").join(&version))?;
    let cache = existing_dir(root, &Path::new("cache").join(&version))?;
    ensure!(
        !previously_active || installed.is_some(),
        "missing previously active component"
    );
    let Some(archive) = cache else {
        ensure!(
            installed.is_none(),
            "missing cached payloads for installed version"
        );
        return Ok(());
    };
    let expected: BTreeSet<_> = component
        .files
        .iter()
        .map(|file| format!("{}.part", file.sha256))
        .collect();
    for entry in fs::read_dir(archive.path())? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("unexpected cache entry"))?;
        ensure!(
            expected.contains(&name),
            "previously cached payload digest differs"
        );
    }
    if let Some(installed) = installed {
        install::materialize(component, &archive, &installed, true)?;
    }
    Ok(())
}

fn existing_dir(root: &Dir, relative: &Path) -> Result<Option<Dir>> {
    match root.sub(relative, false) {
        Ok(dir) => Ok(Some(dir)),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|err| err.kind() == ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
