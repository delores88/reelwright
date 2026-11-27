//! Library-scoped design records. Hold the catalog while importing into a film so that the
//! library revision and the files copied into the film come from a single reviewed selection.
use crate::{atomic_json, disk, library_state_path, lock_library_state, windows_ops};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Look,
    Brand,
}

#[derive(Debug)]
pub struct OperationConflict;

impl std::fmt::Display for OperationConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This call id already belongs to another design operation.")
    }
}

impl std::error::Error for OperationConflict {}

impl Kind {
    fn dir(self) -> &'static str {
        match self {
            Self::Look => "looks",
            Self::Brand => "brands",
        }
    }
}

const BUNDLED: [&str; 2] = [
    include_str!("../../rw-motion/looks/explainer.json"),
    include_str!("../../rw-motion/looks/midnight-stage.json"),
];

pub struct Catalog {
    _root: disk::ProjectDir,
    _lock: File,
    id: String,
    looks: disk::Dir,
    brands: disk::Dir,
    files: disk::Dir,
    receipts: disk::Dir,
}

fn checked_id(id: &str) -> Result<()> {
    let upper = id.to_ascii_uppercase();
    let device = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || upper
            .strip_prefix("COM")
            .or_else(|| upper.strip_prefix("LPT"))
            .is_some_and(|digit| digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit());
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && !device
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "Use a design id of 1–64 letters, numbers, hyphens or underscores, excluding Windows device names."
    );
    Ok(())
}

fn checked_hash(hash: &str) -> Result<()> {
    ensure!(
        hash.len() == 64
            && hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Design files require a lowercase SHA-256 content id."
    );
    Ok(())
}

fn file_hash(name: &str) -> Result<&str> {
    let (hash, extension) = name
        .split_once('.')
        .context("Design files require a content id and extension.")?;
    checked_hash(hash)?;
    ensure!(
        !extension.is_empty()
            && extension.len() <= 12
            && extension
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        "Design files require a lowercase filename extension."
    );
    Ok(hash)
}

fn check_record(value: &Value) -> Result<&str> {
    let id = value["id"].as_str().context("The design needs an id.")?;
    checked_id(id)?;
    ensure!(
        value["name"].as_str().is_some_and(|s| !s.trim().is_empty()),
        "The design needs a display name."
    );
    Ok(id)
}

fn hash_reader(mut input: impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut input, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn missing(err: &anyhow::Error) -> bool {
    err.downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
}

fn read_json(path: &Path) -> Result<Value> {
    let file = disk::regular(path, false, false, false)?;
    ensure!(
        file.metadata()?.len() <= 8 * 1024 * 1024,
        "Design JSON exceeds the 8 MiB limit."
    );
    serde_json::from_reader(io::BufReader::new(file))
        .with_context(|| format!("Read design at {}", path.display()))
}

impl Catalog {
    pub fn for_root(root: &Path) -> Result<Self> {
        let root = disk::ProjectDir::root(root, false)?;
        let id = windows_ops::folder_id(root.path())?;
        let state = library_state_path(&id)?;
        Self::open_pinned(root, id, &state)
    }

    pub fn open(root: &Path, state: &Path) -> Result<Self> {
        let root = disk::ProjectDir::root(root, false)?;
        let id = windows_ops::folder_id(root.path())?;
        Self::open_pinned(root, id, state)
    }

    fn open_pinned(root: disk::ProjectDir, id: String, path: &Path) -> Result<Self> {
        let (state, lock) = lock_library_state(path)?;
        let child = |name: &str| state.sub(Path::new(name), true)?.for_publish();
        let catalog = Self {
            _root: root,
            _lock: lock,
            id,
            looks: child(Kind::Look.dir())?,
            brands: child(Kind::Brand.dir())?,
            files: child("design-files")?,
            receipts: child("design-operations")?,
        };
        catalog.finish_save()?;
        Ok(catalog)
    }

    fn dir(&self, kind: Kind) -> &disk::Dir {
        match kind {
            Kind::Look => &self.looks,
            Kind::Brand => &self.brands,
        }
    }

    fn records(&self, kind: Kind) -> Result<BTreeMap<String, Value>> {
        let mut records = BTreeMap::new();
        if kind == Kind::Look {
            for text in BUNDLED {
                let look: Value = serde_json::from_str(text)?;
                records.insert(check_record(&look)?.to_lowercase(), look);
            }
        }
        for entry in fs::read_dir(self.dir(kind).path())? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .context("A catalog filename is not Unicode.")?;
            let Some(id) = name.strip_suffix(".json") else {
                continue;
            };
            checked_id(id)?;
            let record = read_json(&entry.path())?;
            ensure!(
                check_record(&record)? == id,
                "The design id must match its filename {name}."
            );
            let key = id.to_ascii_lowercase();
            if let Some(previous) = records.insert(key, record) {
                ensure!(
                    previous["id"] == id,
                    "A design named {id} already exists with another capitalization."
                );
            }
        }
        Ok(records)
    }

    /// Sign the identity and normalized definitions, including built-ins. Blob names are
    /// immutable content ids; their actual bytes are checked before each use.
    pub fn revision(&self) -> Result<String> {
        self.revision_with(None)
    }
    fn revision_with(&self, change: Option<(Kind, &Value)>) -> Result<String> {
        let mut looks = self.records(Kind::Look)?;
        let mut brands = self.records(Kind::Brand)?;
        if let Some((kind, value)) = change {
            let records = if kind == Kind::Look {
                &mut looks
            } else {
                &mut brands
            };
            let id = check_record(value)?;
            ensure!(
                records
                    .get(&id.to_ascii_lowercase())
                    .is_none_or(|old| old["id"] == id),
                "A design already uses this id with different capitalization."
            );
            records.insert(id.to_ascii_lowercase(), value.clone());
        }
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &("design-catalog-v1", &self.id, looks, brands))?;
        Ok(format!("{:x}", hash.finalize()))
    }

    pub fn saved_operation(&self, key: &str, digest: &str) -> Result<Option<Value>> {
        checked_hash(key)?;
        match read_json(&self.receipts.path().join(format!("{key}.json"))) {
            Ok(record) => {
                if record["digest"] != digest {
                    return Err(OperationConflict.into());
                }
                Ok(Some(record["reply"].clone()))
            }
            Err(e) if missing(&e) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Record the catalog change and its original Director reply under the same library lock.
    pub fn save_operation(
        &self,
        kind: Kind,
        expected: &str,
        value: &Value,
        key: &str,
        digest: &str,
        mut reply: Value,
    ) -> Result<Value> {
        if let Some(done) = self.saved_operation(key, digest)? {
            return Ok(done);
        }
        self.check_revision(expected)?;
        let after = self.revision_with(Some((kind, value)))?;
        reply["library_revision"] = json!(after);
        let pending = self.receipts.path().join("pending.json");
        atomic_json(
            &pending,
            &json!({"kind":kind.dir(),"key":key,"digest":digest,"before":expected,"after":after,"value":value,"reply":reply}),
        )?;
        self.finish_save()?;
        Ok(reply)
    }

    fn finish_save(&self) -> Result<()> {
        let path = self.receipts.path().join("pending.json");
        let entry = match read_json(&path) {
            Ok(v) => v,
            Err(e) if missing(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        let key = entry["key"]
            .as_str()
            .context("Incomplete design receipt.")?;
        checked_hash(key)?;
        let kind = match entry["kind"].as_str() {
            Some("looks") => Kind::Look,
            Some("brands") => Kind::Brand,
            _ => anyhow::bail!("Unknown pending design kind."),
        };
        let now = self.revision()?;
        if entry["after"] != now {
            ensure!(
                entry["before"] == now
                    && self.revision_with(Some((kind, &entry["value"])))? == entry["after"],
                "A newer catalog edit conflicts with the pending save."
            );
            self.save(kind, &now, &entry["value"])?;
        }
        atomic_json(
            &self.receipts.path().join(format!("{key}.json")),
            &json!({"digest":entry["digest"],"reply":entry["reply"]}),
        )?;
        fs::remove_file(path)?;
        Ok(())
    }

    pub fn check_revision(&self, expected: &str) -> Result<()> {
        ensure!(
            self.revision()? == expected,
            "The library design catalog changed. Review its current revision and retry."
        );
        Ok(())
    }

    pub fn list(&self, kind: Kind) -> Result<Vec<Value>> {
        Ok(self
            .records(kind)?
            .into_values()
            .map(|v| json!({"id":v["id"], "name":v["name"]}))
            .collect())
    }

    pub fn get(&self, kind: Kind, id: &str) -> Result<Value> {
        checked_id(id)?;
        self.records(kind)?
            .remove(&id.to_ascii_lowercase())
            .with_context(|| format!("No saved design has the id {id}."))
    }

    /// Dependencies have been admitted by the design validator and staged with put_file.
    /// This single atomic rename publishes the entire new definition.
    pub fn save(&self, kind: Kind, expected: &str, value: &Value) -> Result<String> {
        self.check_revision(expected)?;
        let id = check_record(value)?;
        if let Some(prior) = self.records(kind)?.get(&id.to_ascii_lowercase()) {
            ensure!(
                prior["id"] == id,
                "A design named {id} already exists with another capitalization."
            );
        }
        ensure!(
            serde_json::to_vec_pretty(value)?.len() < 8 * 1024 * 1024,
            "Design JSON exceeds the 8 MiB limit."
        );
        atomic_json(&self.dir(kind).path().join(format!("{id}.json")), value)?;
        self.revision()
    }

    pub fn put_file(&self, name: &str, mut input: impl Read) -> Result<()> {
        let expected = file_hash(name)?;
        let path = self.files.path().join(name);
        match self.open_file(name) {
            Ok(_) => return Ok(()),
            Err(e) if missing(&e) => (),
            Err(e) => return Err(e),
        }
        let mut tmp = tempfile::NamedTempFile::new_in(self.files.path())?;
        io::copy(&mut input, &mut tmp)?;
        tmp.rewind()?;
        ensure!(
            hash_reader(&mut tmp)? == expected,
            "Content changed while copying design file {name}."
        );
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path)?;
        Ok(())
    }

    pub fn open_file(&self, name: &str) -> Result<File> {
        let expected = file_hash(name)?;
        let mut file = disk::regular(&self.files.path().join(name), false, false, false)?;
        ensure!(
            hash_reader(&mut file)? == expected,
            "Design file {name} no longer matches its saved bytes."
        );
        file.rewind()?;
        Ok(file)
    }

    pub fn file_name(&self, hash: &str) -> Result<String> {
        checked_hash(hash)?;
        let mut names = Vec::new();
        for entry in fs::read_dir(self.files.path())? {
            let name = entry?.file_name();
            if let Some(name) = name
                .to_str()
                .filter(|name| file_hash(name).is_ok_and(|h| h == hash))
            {
                names.push(name.to_owned());
            }
        }
        names
            .into_iter()
            .min()
            .with_context(|| format!("Missing design file {hash}."))
    }

    /// Store only portable probe fields. A role (e.g. photo vs logo) belongs to an indexed
    /// use of the bytes, so the same content id can retain rows for multiple roles.
    pub fn put_row(&self, name: &str, row: &Value) -> Result<()> {
        let hash = file_hash(name)?;
        ensure!(
            row["id"] == hash,
            "Design metadata refers to a different asset."
        );
        let kind = row["kind"].as_str().context("Missing design asset kind.")?;
        ensure!(
            matches!(
                kind,
                "video" | "photo" | "audio" | "music" | "logo" | "font" | "lut"
            ),
            "Unsupported design asset kind."
        );
        let file = disk::regular(&self.files.path().join(name), false, false, false)?;
        let size = file.metadata()?.len();
        ensure!(
            row["size"].as_u64().is_none_or(|n| n == size),
            "Design metadata has a different asset size."
        );
        let mut portable = json!({"id":hash, "kind":kind, "size":size, "file":name});
        for field in [
            "duration_ms",
            "width",
            "height",
            "fps",
            "has_audio",
            "rotation",
        ] {
            portable[field] = row[field].clone();
        }
        let path = self.files.path().join(format!("{hash}.row-{kind}.json"));
        match read_json(&path) {
            Ok(existing) => {
                // Another original filename can be a valid alias of the same bytes and role.
                portable["file"] = existing["file"].clone();
                ensure!(
                    portable == existing,
                    "Saved {kind} metadata for {hash} differs from the new measurements."
                );
                Ok(())
            }
            Err(e) if missing(&e) => atomic_json(&path, &portable),
            Err(e) => Err(e),
        }
    }

    pub fn rows(&self, hash: &str) -> Result<Vec<Value>> {
        checked_hash(hash)?;
        let mut rows = Vec::new();
        for kind in ["audio", "font", "logo", "lut", "music", "photo", "video"] {
            let path = self.files.path().join(format!("{hash}.row-{kind}.json"));
            match read_json(&path) {
                Ok(row) => {
                    ensure!(
                        row["id"] == hash
                            && row["kind"] == kind
                            && row["file"]
                                .as_str()
                                .is_some_and(|n| file_hash(n).is_ok_and(|h| h == hash)),
                        "Invalid saved metadata for {kind} asset {hash}."
                    );
                    rows.push(row);
                }
                Err(e) if missing(&e) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_save_recovers_and_keeps_the_original_reply_after_a_later_save() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("library");
        let state = tmp.path().join("state");
        fs::create_dir(&root)?;
        let catalog = Catalog::open(&root, &state)?;
        let mut look = catalog.get(Kind::Look, "explainer")?;
        look["id"] = json!("day");
        let before = catalog.save(Kind::Look, &catalog.revision()?, &look)?;
        let key = "1".repeat(64);
        let digest = "2".repeat(64);
        let reply = json!({"ok":true,"id":"day","revision":"original-film"});
        let path = catalog.looks.path().join("day.json");
        let held = disk::regular(&path, false, false, false)?;
        look["name"] = json!("First edit");
        // Windows denies the actual definition rename after the journal has been written.
        assert!(
            catalog
                .save_operation(Kind::Look, &before, &look, &key, &digest, reply.clone())
                .is_err()
        );
        let pending = read_json(&catalog.receipts.path().join("pending.json"))?;
        assert_eq!(pending["before"], before);
        assert_eq!(pending["reply"]["revision"], "original-film");
        drop(held);
        // Simulate an interruption just after that rename and before the final receipt.
        let published = catalog.save(Kind::Look, &before, &look)?;
        assert_eq!(pending["after"], published);
        drop(catalog);
        let catalog = Catalog::open(&root, &state)?;
        assert!(!catalog.receipts.path().join("pending.json").exists());
        let mut latest = look.clone();
        latest["name"] = json!("A later design");
        let now = catalog.save(Kind::Look, &published, &latest)?;
        let replay = catalog.save_operation(
            Kind::Look,
            &before,
            &look,
            &key,
            &digest,
            json!({"revision":"later-film"}),
        )?;
        assert_eq!(replay, pending["reply"]);
        assert_eq!(replay["library_revision"], published);
        assert_ne!(replay["library_revision"], now);
        assert!(
            catalog
                .save_operation(Kind::Look, &now, &latest, &key, &"3".repeat(64), reply)
                .is_err()
        );
        assert_eq!(catalog.get(Kind::Look, "day")?, latest);
        Ok(())
    }

    #[test]
    fn catalog_revisions_are_library_bound_and_save_is_atomic() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("library");
        let state = temp.path().join("state");
        fs::create_dir(&root)?;
        let catalog = Catalog::open(&root, &state)?;
        assert_eq!(catalog.list(Kind::Look)?.len(), 2);
        let rev = catalog.revision()?;
        let mut look = catalog.get(Kind::Look, "explainer")?;
        look["id"] = json!("studio");
        look["name"] = json!("Studio");
        let next = catalog.save(Kind::Look, &rev, &look)?;
        assert_ne!(next, rev);
        assert!(catalog.save(Kind::Look, &rev, &look).is_err());
        for id in ["../escape", "NUL", "COM1", "sTudiO"] {
            let mut invalid = look.clone();
            invalid["id"] = json!(id);
            assert!(catalog.save(Kind::Look, &next, &invalid).is_err());
        }
        drop(catalog);
        let reopened = Catalog::open(&root, &state)?;
        assert_eq!(reopened.get(Kind::Look, "studio")?, look);
        assert_eq!(reopened.revision()?, next);
        let other = temp.path().join("other");
        fs::create_dir(&other)?;
        assert_ne!(
            Catalog::open(&other, &temp.path().join("other-state"))?.revision()?,
            rev
        );
        Ok(())
    }

    #[test]
    fn content_is_pinned_and_rows_are_portable_across_aliases() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("library");
        let state = temp.path().join("state");
        fs::create_dir(&root)?;
        let catalog = Catalog::open(&root, &state)?;
        let bytes = b"spoken sample";
        let hash = hash_reader(bytes.as_slice())?;
        let name = format!("{hash}.wav");
        assert!(catalog.put_file(&name, b"bad".as_slice()).is_err());
        catalog.put_file(&name, bytes.as_slice())?;
        let row = json!({"id":hash,"kind":"audio","file":"assets/private.wav","size":bytes.len(),"duration_ms":400,"transcript":{"words":["test"]}});
        catalog.put_row(&name, &row)?;
        let mut music = row.clone();
        music["kind"] = json!("music");
        catalog.put_row(&name, &music)?;
        let rows = catalog.rows(&hash)?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["file"], name);
        assert!(rows[0].get("transcript").is_none());
        assert_eq!(catalog.file_name(&hash)?, name);
        let mut pinned = catalog.open_file(&name)?;
        let path = state.join("design-files").join(&name);
        assert!(fs::write(&path, b"changed").is_err());
        let mut data = Vec::new();
        pinned.read_to_end(&mut data)?;
        assert_eq!(data, bytes);
        drop(pinned);
        fs::write(&path, b"changed")?;
        assert!(catalog.open_file(&name).is_err());
        Ok(())
    }
}
