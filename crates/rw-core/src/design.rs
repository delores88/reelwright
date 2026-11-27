//! Film snapshots and library commands share validation, dependency admission and edit history.
pub(crate) mod definition;

use crate::{
    dirs::disk,
    project::{self, Project},
};
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};
use studio_library::design::Catalog;
pub use studio_library::design::Kind;

pub const EXPLAINER: &str = include_str!("../../rw-motion/looks/explainer.json");

fn absent(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}

pub(crate) fn optional_json(path: &Path) -> Result<Option<Value>> {
    match project::read(path) {
        Ok(value) => Ok(Some(value)),
        Err(e) if absent(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn labels(kind: Kind) -> (&'static str, &'static str, &'static str) {
    match kind {
        Kind::Look => ("look", "style", "style.json"),
        Kind::Brand => ("brand", "brand", "brand.json"),
    }
}

pub(crate) fn snapshot(p: &Project, kind: Kind) -> Result<Option<Value>> {
    match p.root.sub(Path::new("design"), false) {
        Ok(dir) => optional_json(&dir.path().join(labels(kind).2)),
        Err(e) if absent(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn file_input(path: &Path) -> Result<Value> {
    let path = std::path::absolute(path)?;
    let _parent =
        disk::ProjectDir::root(path.parent().context("Missing input directory.")?, false)?;
    let file = disk::project_regular(&path, false, false, false)?;
    ensure!(
        file.metadata()?.len() <= 2 * 1024 * 1024,
        "The design exceeds 2 MiB."
    );
    let mut text = String::new();
    (&file).read_to_string(&mut text)?;
    Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))?)
}

pub(crate) struct RevisionInputs {
    definitions: Value,
    active_hashes: HashSet<String>,
    files: BTreeMap<String, String>,
    pub(crate) index: Option<Value>,
}

impl RevisionInputs {
    pub(crate) fn digest_input(&self, aspect: &str) -> Value {
        // Keep the original digest format for reviews written by earlier engines.
        json!([self.definitions, self.files, self.index, aspect])
    }

    fn film_revision(&self, p: &Project) -> Result<String> {
        let id = rw_agents::session::director_tools::folder_identity(&p.dir)?;
        let script = optional_json(&p.dir.join("script.json"))?.unwrap_or_default();
        let aspect = crate::format::current(p)?.aspect_ratio;
        crate::director::revision_from_design(p, &script, &id, self.digest_input(aspect))
    }

    pub(crate) fn filenames(&self) -> Vec<&String> {
        self.files.keys().collect()
    }

    pub(crate) fn document_hashes(&self) -> Result<Value> {
        Ok(json!([
            project::digest(&self.definitions[0])?,
            project::digest(&self.definitions[1])?
        ]))
    }

    /// A directory listing alone cannot establish that a missing pin changed bytes.
    pub(crate) fn confirm_pins(
        mut self, p: &Project, pending: &Value, reviewed_base: &Value,
    ) -> Result<()> {
        if let Some(prior) = pending.get("design_documents") {
            let prior = prior
                .as_array()
                .filter(|v| v.len() == 2)
                .context("Invalid saved design document list.")?;
            let current = self.document_hashes()?;
            let mut missing_document = false;
            for (i, prior) in prior.iter().enumerate() {
                let previous = prior
                    .as_str()
                    .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    .context("Invalid saved design document digest.")?;
                // A readable, changed definition proves the film changed, including when
                // the editor replaced a look whose former pin is no longer available.
                if self.definitions[i].is_object() && current[i] != previous {
                    return Ok(());
                }
                missing_document |= self.definitions[i].is_null() && current[i] != previous;
            }
            // An Undo can intentionally remove an applied definition. A file that
            // simply went offline leaves the film's edit history exactly as it was.
            if let Some(count) = pending["reviewed_edit_count"].as_u64()
                && count != p.state.history.len() as u64 {
                return Ok(());
            }
            ensure!(!missing_document, "The reviewed look or brand file is unavailable. Restore it and retry.");
        } else if self.definitions[0].is_null() || self.definitions[1].is_null() {
            // A legacy digest does not tell us whether a missing definition was applied.
            // If substituting the content IDs for readable payloads reproduces that exact
            // base, the payloads changed and the absent definition was absent at review.
            let mut replaced = false;
            for (name, digest) in &mut self.files {
                if let Some((id, extension)) = name.split_once('.')
                    && !extension.contains('.')
                    && self.active_hashes.contains(id)
                    && digest != id
                {
                    id.clone_into(digest);
                    replaced = true;
                }
            }
            if !(replaced && reviewed_base == &self.film_revision(p)?) {
                return Err(crate::draft::LegacyReviewInputs::from_pending(pending)?.into());
            }
            return Ok(());
        }
        if let Some(recorded) = pending.get("design_files") {
            for filename in recorded
                .as_array()
                .context("Invalid saved design pin list.")?
            {
                let name = filename
                    .as_str()
                    .filter(|s| crate::assets::valid_component(s))
                    .context("Invalid saved design pin name.")?;
                if !self.files.contains_key(name) {
                    ensure!(
                        !name
                            .split('.')
                            .next()
                            .is_some_and(|id| self.active_hashes.contains(id)),
                        "The reviewed design pin {name} is unavailable. Restore it and retry."
                    );
                    // Changing the applied design legitimately drops names from the digest.
                    // Its former files are retained for undo, so check the actual directory.
                    let dir = p.root.sub(Path::new("design/files"), false)?;
                    disk::project_regular(&dir.path().join(name), false, false, false)
                        .with_context(|| format!("The reviewed design pin {name} is unavailable. Restore it and retry."))?;
                }
            }
            return Ok(());
        }

        // Older reviews have only the digest. Check the pins required by their active
        // definitions, even if the original file in assets/ can also satisfy a reference.
        let mut required = HashSet::new();
        definition::references(&self.definitions, &mut required);
        for hash in required {
            let prefix = format!("{hash}.");
            let rows: Vec<_> = self
                .files
                .range(prefix.clone()..)
                .map(|(name, _)| name)
                .take_while(|name| name.starts_with(&prefix))
                .filter(|name| name.ends_with(".json"))
                .collect();
            // Before typed sidecars, user fonts and LUTs were installed directly under
            // their immutable content IDs. Opening a raw pin with different bytes proves
            // replacement even if this review has no saved filename manifest.
            if rows.is_empty()
                && ["ttf", "otf", "cube"].iter().any(|ext| {
                    self.files
                        .get(&format!("{prefix}{ext}"))
                        .is_some_and(|actual| actual != &hash)
                })
            {
                continue;
            }
            ensure!(
                !rows.is_empty(),
                "The reviewed design pin for {hash} could not be confirmed. Restore its files and retry."
            );
            let dir = p.root.sub(Path::new("design/files"), false)?;
            for row in rows {
                let meta = project::read(&dir.path().join(row))?;
                let name = meta["file"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("design/files/"))
                    .filter(|s| s.starts_with(&prefix) && crate::assets::valid_component(s))
                    .context("Invalid design pin metadata.")?;
                ensure!(
                    self.files.contains_key(name),
                    "The reviewed design pin {name} is unavailable. Restore it and retry."
                );
            }
        }
        if let Some(svg) = self
            .definitions
            .pointer("/1/logo/svg")
            .and_then(Value::as_str)
        {
            let name = format!("{}.svg", project::hash_reader(svg.as_bytes())?);
            ensure!(
                self.files.contains_key(&name),
                "The reviewed brand logo {name} is unavailable. Restore it and retry."
            );
        }
        Ok(())
    }
}

// Bind revisions to the bytes of dependency files used by the current definitions.
// Unreferenced immutable copies from older snapshots stay available for undo.
pub(crate) fn revision_inputs(p: &Project) -> Result<RevisionInputs> {
    let style = snapshot(p, Kind::Look)?;
    let brand = snapshot(p, Kind::Brand)?;
    let definitions = json!([style, brand]);
    let mut hashes = HashSet::new();
    crate::scenes::collect_hashes(&definitions, &mut hashes);
    if let Some(svg) = definitions.pointer("/1/logo/svg").and_then(Value::as_str) {
        hashes.insert(project::hash_reader(svg.as_bytes())?);
    }
    let mut files = BTreeMap::new();
    match p.root.sub(Path::new("design/files"), false) {
        Ok(dir) => {
            for entry in fs::read_dir(dir.path())? {
                let entry = entry?;
                let name = entry.file_name();
                if let Some(s) = name.to_str()
                    && s.split('.').next().is_some_and(|id| hashes.contains(id))
                {
                    files.insert(s.to_owned(), project::project_hash(&entry.path())?);
                }
            }
        }
        Err(e) if absent(&e) => (),
        Err(e) => return Err(e),
    }
    let index = optional_json(&p.dir.join("asset-index.json"))?;
    Ok(RevisionInputs {
        definitions,
        active_hashes: hashes,
        files,
        index,
    })
}

pub(crate) fn revision(p: &Project) -> Result<String> {
    Ok(revision_with_inputs(p)?.0)
}

pub(crate) fn revision_with_inputs(p: &Project) -> Result<(String, RevisionInputs)> {
    let inputs = revision_inputs(p)?;
    Ok((inputs.film_revision(p)?, inputs))
}

pub(crate) fn kind_for_edit(command: &str) -> Option<Kind> {
    match command {
        "set_style" => Some(Kind::Look),
        "set_brand" => Some(Kind::Brand),
        _ => None,
    }
}

pub(crate) fn prepare_edit(
    p: &Project,
    kind: Kind,
    args: &Value,
    prior: Option<&Value>,
) -> Result<Option<Value>> {
    let (name, field, _) = labels(kind);
    let value = args
        .get(field)
        .context("The edit needs a design definition.")?;
    let old = snapshot(p, kind)?.unwrap_or_default();
    if let Some(last) = prior {
        ensure!(
            last["args"][field] == old,
            "The design changed since this edit. Its current snapshot was preserved."
        );
    } else {
        ensure!(
            args["reviewed_revision"].as_str() == Some(&revision(p)?),
            "The film changed. Read its current revision and review the design again."
        );
        ensure!(!value.is_null(), "Supply a design definition.");
    }
    if !value.is_null() {
        let admitted = definition::prepare(name, value, Some(&p.root))?;
        admitted.publish_film(&p.root)?;
    }
    validate_overlay(p, kind, value)?;
    if old == *value {
        return Ok(None);
    }
    let command = match kind {
        Kind::Look => "set_style",
        Kind::Brand => "set_brand",
    };
    Ok(Some(
        json!({"command":command,"actor":"user","args":{(field):value},
        "inverse":{"command":command,"args":{(field):old}}}),
    ))
}

fn validate_overlay(p: &Project, kind: Kind, value: &Value) -> Result<()> {
    if let Some(script) = optional_json(&p.dir.join("script.json"))?
        && script["version"] == 2
    {
        let (style, brand) = match kind {
            Kind::Look => (Some(value.clone()), snapshot(p, Kind::Brand)?),
            Kind::Brand => (snapshot(p, Kind::Look)?, Some(value.clone())),
        };
        crate::scenes::validate_saved_context(
            &p.root,
            &script,
            style.as_ref().filter(|v| !v.is_null()),
            brand.as_ref().filter(|v| !v.is_null()),
        )?;
    }
    Ok(())
}

pub(crate) fn finish_edit(p: &Project, kind: Kind, entry: &Value) -> Result<()> {
    let (_, field, file) = labels(kind);
    let wanted = entry["args"]
        .get(field)
        .context("Missing pending design.")?;
    let current = snapshot(p, kind)?.unwrap_or_default();
    validate_overlay(p, kind, wanted).context("The current film cannot use the pending design.")?;
    if !wanted.is_null() {
        definition::prepare(labels(kind).0, wanted, Some(&p.root))
            .context("The pending design's dependencies changed before publication.")?;
    }
    if current == *wanted {
        return Ok(());
    }
    ensure!(
        entry.pointer("/inverse/args").and_then(|v| v.get(field)) == Some(&current),
        "The pending design conflicts with a newer snapshot."
    );
    let dir = p.root.sub(Path::new("design"), true)?.for_publish()?;
    let path = dir.path().join(file);
    crate::dirs::check_file_if_present(&path)?;
    if wanted.is_null() {
        fs::remove_file(path)?;
    } else {
        project::write(&path, wanted)?;
    }
    Ok(())
}

fn apply_snapshot(p: &mut Project, kind: Kind, value: Value, reviewed: &str) -> Result<Value> {
    let (_, field, _) = labels(kind);
    let command = match kind {
        Kind::Look => "set_style",
        Kind::Brand => "set_brand",
    };
    let report = p.edit(
        command,
        json!({(field):value, "reviewed_revision":reviewed}),
    )?;
    let mut reply = serde_json::to_value(report)?;
    reply["ok"] = json!(true);
    reply["revision"] = json!(revision(p)?);
    Ok(reply)
}

#[derive(Subcommand)]
pub enum StyleCommand {
    Get {
        project: PathBuf,
    },
    Set {
        project: PathBuf,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        reviewed_revision: String,
    },
}

impl StyleCommand {
    pub fn run(self) -> Result<Value> {
        match self {
            Self::Get { project } => {
                let p = Project::open(&project)?;
                let style = snapshot(&p, Kind::Look)?.unwrap_or(serde_json::from_str(EXPLAINER)?);
                Ok(json!({"ok":true,"style":style,"revision":revision(&p)?}))
            }
            Self::Set {
                project,
                input,
                reviewed_revision,
            } => {
                let mut p = Project::open(&project)?;
                let value = file_input(&input)?;
                let mut reply =
                    apply_snapshot(&mut p, Kind::Look, value.clone(), &reviewed_revision)?;
                reply["style"] = value;
                Ok(reply)
            }
        }
    }
}

#[derive(Subcommand)]
pub enum CatalogCommand {
    List {
        library: PathBuf,
    },
    Get {
        library: PathBuf,
        id: String,
    },
    Save {
        library: PathBuf,
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        library_revision: String,
        #[arg(long)]
        project: Option<PathBuf>,
    },
    Apply {
        library: PathBuf,
        id: String,
        #[arg(long)]
        project: PathBuf,
        #[arg(long)]
        reviewed_revision: String,
        #[arg(long)]
        library_revision: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_rechecks_the_restored_film_before_replacing_its_style() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut p = Project::open(tmp.path())?;
        let next: Value = serde_json::from_str(EXPLAINER)?;
        let mut previous = next.clone();
        previous["type"]["custom"] = previous["type"]["title"].clone();
        let design = p.root.sub(Path::new("design"), true)?.for_publish()?;
        project::write(&design.path().join("style.json"), &previous)?;
        let restored = json!({"version":2,"title":"Restored","scenes":[{"id":"s","timing":{"kind":"silent","duration_ms":700},
            "layers":[{"id":"headline","kind":"text","text":"Welcome","style":"custom"}]}]});
        project::write(&p.dir.join("script.json"), &restored)?;
        p.state.pending_edit = Some(
            json!({"entry":{"command":"set_style","args":{"style":next},"actor":"user",
            "inverse":{"command":"set_style","args":{"style":previous}}}}),
        );
        p.save()?;
        drop(design);
        drop(p);
        assert!(Project::open(tmp.path()).is_err());
        assert_eq!(
            project::read(&tmp.path().join("design/style.json"))?,
            previous
        );
        ensure!(project::read(&tmp.path().join("state.json"))?["pending_edit"].is_object());
        Ok(())
    }
}

impl CatalogCommand {
    pub fn run(self, kind: Kind) -> Result<Value> {
        let (name, field, _) = labels(kind);
        match self {
            Self::List { library } => {
                let catalog = Catalog::for_root(&library)?;
                Ok(
                    json!({"ok":true,"items":catalog.list(kind)?,"library_revision":catalog.revision()?}),
                )
            }
            Self::Get { library, id } => {
                let catalog = Catalog::for_root(&library)?;
                Ok(
                    json!({"ok":true,(field):catalog.get(kind,&id)?,"library_revision":catalog.revision()?}),
                )
            }
            Self::Save {
                library,
                input,
                library_revision,
                project,
            } => {
                let catalog = Catalog::for_root(&library)?;
                catalog.check_revision(&library_revision)?;
                let p = project.as_deref().map(Project::open).transpose()?;
                let value = file_input(&input)?;
                let prepared = if p.is_some() {
                    definition::prepare(name, &value, p.as_ref().map(|p| &p.root))?
                } else {
                    definition::prepare_catalog_save(name, &value, &catalog)?
                };
                prepared.publish_library(&catalog)?;
                let rev = catalog.save(kind, &library_revision, &value)?;
                Ok(json!({"ok":true,"id":value["id"],"library_revision":rev}))
            }
            Self::Apply {
                library,
                id,
                project,
                reviewed_revision,
                library_revision,
            } => {
                let catalog = Catalog::for_root(&library)?;
                catalog.check_revision(&library_revision)?;
                let mut p = Project::open(&project)?;
                ensure!(
                    revision(&p)? == reviewed_revision,
                    "The film changed. Review its current revision."
                );
                let value = catalog.get(kind, &id)?;
                definition::prepare_catalog(name, &value, &catalog)?.publish_film(&p.root)?;
                let mut reply = apply_snapshot(&mut p, kind, value, &reviewed_revision)?;
                reply["id"] = json!(id);
                reply["library_revision"] = json!(library_revision);
                Ok(reply)
            }
        }
    }
}
