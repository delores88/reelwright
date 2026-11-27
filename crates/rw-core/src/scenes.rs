//! Validate a candidate against the present bytes in its film, without publishing a draft.
pub mod layout;
use crate::{assets::valid_component, dirs::disk, project};
use anyhow::{Context, Result, ensure};
use rw_agents::scene_v2::Issue;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    fmt,
    fs::File,
    io::{ErrorKind, Read, Seek},
    path::{Path, PathBuf},
};

pub(crate) fn validate_project_script(p: &project::Project, script: &Value) -> Result<()> {
    if script.get("version").is_none() {
        return project::validate(script);
    }
    validate_saved_context(
        &p.root,
        script,
        crate::design::snapshot(p, crate::design::Kind::Look)?.as_ref(),
        crate::design::snapshot(p, crate::design::Kind::Brand)?.as_ref(),
    )
}

/// Check every schema field and asset pin, including unchanged scenes. Earlier
/// films can be repaired one scene at a time before the full production gate.
pub(crate) fn validate_project_change(
    p: &project::Project,
    previous: &Value,
    candidate: &Value,
) -> Result<()> {
    if candidate.get("version").is_none() {
        return project::validate(candidate);
    }
    validate_context(
        &p.root, candidate,
        crate::design::snapshot(p, crate::design::Kind::Look)?.as_ref(),
        crate::design::snapshot(p, crate::design::Kind::Brand)?.as_ref(),
        crate::format::current(p)?.aspect_ratio, Some(previous),
    )
}

/// The film schedule and individual scene receipts occupy distinct names on NTFS.
pub fn receipt_name(id: &str, composed: bool) -> String {
    if composed && id.eq_ignore_ascii_case("timeline-v2") {
        format!("{id}.scene.json")
    } else {
        format!("{id}.json")
    }
}

/// An admitted local composition. Keep this alive through decoding, drawing and encoding.
pub struct RenderInputs {
    pub script: Value,
    pub style: Value,
    pub brand: Option<Value>,
    sources: Sources,
    paths: BTreeMap<(String, String), (Option<PathBuf>, usize)>,
    logo: Option<(PathBuf, disk::ProjectDir, File)>,
    root: disk::ProjectDir,
    documents: DocumentPins,
}

#[derive(Default)]
struct DocumentPins {
    held: Vec<(disk::ProjectDir, File)>,
    missing: Vec<PathBuf>,
}

impl DocumentPins {
    fn pin(&mut self, root: &disk::ProjectDir, relative: &Path) -> Result<Option<File>> {
        let opened = (|| -> Result<_> {
            let parent = root.sub(
                relative.parent().context("Missing document folder.")?,
                false,
            )?;
            let name = relative.file_name().context("Missing document name.")?;
            let file = disk::project_regular(&parent.path().join(name), false, false, false)?;
            Ok((parent, file))
        })();
        match opened {
            Ok((dir, file)) => {
                let reader = file.try_clone()?;
                self.held.push((dir, file));
                Ok(Some(reader))
            }
            Err(e) if absent(&e) => {
                self.missing.push(relative.into());
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
    fn json(&mut self, root: &disk::ProjectDir, name: &str) -> Result<Option<Value>> {
        self.pin(root, Path::new(name))?
            .map(|mut f| -> Result<_> {
                let mut text = String::new();
                f.read_to_string(&mut text)?;
                Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))?)
            })
            .transpose()
    }
    fn verify(&self, root: &disk::ProjectDir) -> Result<()> {
        for relative in &self.missing {
            let parent = match root.sub(
                relative.parent().context("Missing document folder.")?,
                false,
            ) {
                Ok(dir) => dir,
                Err(e) if absent(&e) => continue,
                Err(e) => return Err(e),
            };
            match disk::project_regular(
                &parent.path().join(relative.file_name().unwrap()),
                false,
                false,
                false,
            ) {
                Ok(_) => anyhow::bail!(
                    "The film inputs changed. {} appeared after review.",
                    relative.display()
                ),
                Err(e) if absent(&e) => (),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

fn overlay(target: &mut Value, source: &Value) {
    if let (Some(to), Some(from)) = (target.as_object_mut(), source.as_object()) {
        for (k, v) in from {
            // A font selection is an exclusive choice between bundled and user bytes.
            if k == "font" {
                to.insert(k.clone(), v.clone());
            } else {
                overlay(to.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
    } else {
        *target = source.clone();
    }
}

pub(crate) fn resolved_style(look: Option<&Value>, brand: Option<&Value>) -> Result<Value> {
    let mut style: Value = serde_json::from_str(crate::design::EXPLAINER)?;
    if let Some(b) = brand {
        overlay(&mut style["palette"], &b["palette"]);
        for (token, key) in [("title", "heading"), ("body", "body")] {
            if let Some(font) = b["type"].get(key) {
                style["type"][token]["font"] = font.clone();
            }
        }
    }
    if let Some(look) = look { overlay(&mut style, look); }
    Ok(style)
}

/// Oriented source dimensions for containing a logo. Older indexes can lack
/// dimensions; native rendering can measure the decoded image in that case.
pub(crate) fn indexed_logo_size(
    layer: &Value,
    rows: &[Value],
    brand: Option<&Value>,
) -> Result<Option<(f64, f64)>> {
    if layer["kind"] != "logo" {
        return Ok(None);
    }
    if layer["source"] == "brand" {
        let svg = brand
            .and_then(|b| b.pointer("/logo/svg"))
            .and_then(Value::as_str)
            .context("Missing brand artwork.")?;
        return crate::assets::svg::brand_size(svg).map(Some);
    }
    let Some(row) = rows
        .iter()
        .find(|r| r["kind"] == "logo" && r["id"] == layer["asset"])
    else {
        return Ok(None);
    };
    let Some((w, h)) = row["width"].as_f64().zip(row["height"].as_f64()) else {
        return Ok(None);
    };
    if w <= 0.0 || h <= 0.0 {
        return Ok(None);
    }
    // FFmpeg autorotates quarter-turn display matrices before it scales the raster.
    let rotation = row["rotation"].as_f64().unwrap_or(0.0).rem_euclid(180.0);
    Ok(Some(if (rotation - 90.0).abs() < 1.0 {
        (h, w)
    } else {
        (w, h)
    }))
}

impl RenderInputs {
    pub fn open(folder: &Path) -> Result<Self> {
        let root = disk::ProjectDir::root(folder, false)?;
        Self::from_root(root)
    }

    /// The coordinator's existing publishable root permits stage and review
    /// receipts to be atomically replaced while the source files stay pinned.
    pub fn open_project(p: &project::Project) -> Result<Self> {
        Self::from_root(p.root.clone())
    }

    fn from_root(root: disk::ProjectDir) -> Result<Self> {
        let mut documents = DocumentPins::default();
        let script = documents
            .json(&root, "script.json")?
            .context("Missing script.json.")?;
        let look = documents.json(&root, "design/style.json")?;
        let brand = documents.json(&root, "design/brand.json")?;
        documents.pin(&root, Path::new("film.json"))?;
        documents.pin(&root, Path::new("asset-index.json"))?;
        let style = resolved_style(look.as_ref(), brand.as_ref())?;
        let mut needed = HashSet::new();
        for doc in [Some(&script), Some(&style), brand.as_ref()]
            .into_iter()
            .flatten()
        {
            collect_hashes(doc, &mut needed);
        }
        let sources = Sources::resolve(&root, &needed)?;
        let issues = rw_agents::scene_v2::validate(
            &script,
            &json!({"version":1,"assets":sources.rows}),
            Some(&style),
            brand.as_ref(),
        );
        if !issues.is_empty() {
            return Err(Invalid(issues).into());
        }
        let mut paths = BTreeMap::new();
        for (i, row) in sources.rows.iter().enumerate() {
            let key = (
                row["id"].as_str().context("Missing media hash.")?.into(),
                row["kind"].as_str().context("Missing media kind.")?.into(),
            );
            paths.entry(key).or_insert((
                Some(
                    root.path()
                        .join(row["file"].as_str().context("Missing file.")?),
                ),
                i,
            ));
        }
        let logo = if let Some(b) = &brand {
            let svg = b
                .pointer("/logo/svg")
                .and_then(Value::as_str)
                .context("Missing brand artwork.")?;
            let hash = project::hash_reader(svg.as_bytes())?;
            let dir = root.sub(Path::new("design/files"), false)?;
            let path = dir.path().join(format!("{hash}.svg"));
            let (file, actual) = project::pin_hashed(&path)?;
            ensure!(
                actual == hash,
                "Brand artwork changed. Apply the brand again."
            );
            Some((path, dir, file))
        } else {
            None
        };
        documents.verify(&root)?;
        Ok(Self {
            script,
            style,
            brand,
            sources,
            paths,
            logo,
            root,
            documents,
        })
    }

    pub fn verify_documents(&self) -> Result<()> {
        self.documents.verify(&self.root)
    }

    pub fn path(&self, id: &str, kind: &str) -> Result<&Path> {
        self.paths
            .get(&(id.into(), kind.into()))
            .and_then(|(path, _)| path.as_deref())
            .with_context(|| format!("Missing verified {kind} {id}."))
    }
    pub fn row(&self, id: &str, kind: &str) -> Result<&Value> {
        let (_, i) = self
            .paths
            .get(&(id.into(), kind.into()))
            .context("Missing media metadata.")?;
        Ok(&self.sources.rows[*i])
    }
    pub fn brand_logo(&self) -> Result<&Path> {
        self.logo
            .as_ref()
            .map(|(path, _, _)| path.as_path())
            .context("Missing brand logo.")
    }
    pub fn logo_size(&self, layer: &Value) -> Result<Option<(f64, f64)>> {
        indexed_logo_size(layer, &self.sources.rows, self.brand.as_ref())
    }
    pub fn prepare_output(&self) -> Result<impl Sized + use<>> {
        self.root.sub(Path::new("render"), true)?.for_publish()
    }
    pub fn inspect_output(&self) -> Result<()> {
        let render = match self.root.sub(Path::new("render"), false) {
            Ok(dir) => dir,
            Err(e) if absent(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        for s in self.script["scenes"]
            .as_array()
            .context("Missing scenes.")?
        {
            let id = s["id"].as_str().context("Missing scene id.")?;
            for name in [receipt_name(id, true), format!("{id}.mp4")] {
                crate::dirs::check_file_if_present(&render.path().join(name))?;
            }
        }
        crate::dirs::check_file_if_present(&render.path().join("timeline-v2.json"))
    }
    pub fn media_properties(&self, scene: &Value) -> Value {
        let mut needed = HashSet::new();
        collect_hashes(scene, &mut needed);
        Value::Array(
            self.paths
                .iter()
                .filter(|((id, _), _)| needed.contains(id))
                .map(|((id, kind), (_, index))| {
                    let row = &self.sources.rows[*index];
                    json!([
                        id,
                        kind,
                        row["width"],
                        row["height"],
                        row["rotation"],
                        row["fps"],
                        row["duration_ms"]
                    ])
                })
                .collect(),
        )
    }

    /// Only transport fields used by picture selection, validation and timing.
    /// Original paths, transcripts, posters and unrelated drops stay on the host.
    pub fn transport_rows(&self, scene: &Value) -> Vec<Value> {
        let mut ids = HashSet::new();
        collect_hashes(scene, &mut ids);
        collect_hashes(&self.style, &mut ids);
        if let Some(brand) = &self.brand {
            collect_hashes(&brand["type"], &mut ids);
        }
        self.paths
            .iter()
            .filter(|((id, _), _)| ids.contains(id))
            .map(|((id, kind), (_, i))| {
                let source = &self.sources.rows[*i];
                let mut row = serde_json::json!({"id":id,"kind":kind});
                for key in [
                    "width",
                    "height",
                    "rotation",
                    "fps",
                    "duration_ms",
                    "has_audio",
                ] {
                    row[key] = source[key].clone();
                }
                row
            })
            .collect()
    }

    /// Reconstruct the same lookup tables from admitted, flat helper inputs.
    /// Audio-only timing can carry metadata without sending its audio file.
    pub fn from_plan(
        dir: &PlanDirectory,
        script: Value,
        style: Value,
        brand: Option<Value>,
        rows: Vec<Value>,
        logo: Option<&str>,
    ) -> Result<Self> {
        let root = dir.0.clone();
        let mut sources = Sources::default();
        let mut paths = BTreeMap::new();
        for (i, row) in rows.iter().enumerate() {
            let id = row["id"].as_str().context("Missing resource hash.")?;
            let kind = row["kind"].as_str().context("Missing resource kind.")?;
            let path = if let Some(name) = row["file"].as_str() {
                let (mut file, hash) = dir.pin(name)?;
                ensure!(
                    hash == id,
                    "Transferred resource differs from its asset ID."
                );
                if matches!(kind, "font" | "lut") {
                    file.rewind()?;
                    crate::design::definition::check_file(kind, &mut file)?;
                }
                sources.pins.push((root.clone(), file));
                Some(root.path().join(name))
            } else {
                None
            };
            ensure!(
                paths
                    .insert((id.to_owned(), kind.to_owned()), (path, i))
                    .is_none(),
                "Duplicate resource role."
            );
        }
        let index = json!({"version":1,"assets":rows});
        crate::design::definition::validate_definition("look", &style, &index)?;
        if let Some(def) = &brand {
            crate::design::definition::validate_definition("brand", def, &index)?;
            crate::assets::svg::check_brand(
                def["logo"]["svg"].as_str().context("Missing brand SVG.")?,
            )?;
        }
        let issues = rw_agents::scene_v2::validate(&script, &index, Some(&style), brand.as_ref());
        if !issues.is_empty() {
            return Err(Invalid(issues).into());
        }
        sources.rows = rows;
        let logo = logo
            .map(|name| -> Result<_> {
                let (file, hash) = dir.pin(name)?;
                let svg = brand
                    .as_ref()
                    .and_then(|b| b.pointer("/logo/svg"))
                    .and_then(Value::as_str)
                    .context("Missing brand artwork.")?;
                ensure!(
                    project::hash_reader(svg.as_bytes())? == hash,
                    "Brand artwork differs from the transferred file."
                );
                Ok((root.path().join(name), root.clone(), file))
            })
            .transpose()?;
        Ok(Self {
            script,
            style,
            brand,
            sources,
            paths,
            logo,
            root,
            documents: DocumentPins::default(),
        })
    }
}

/// Pins the helper job's local directory chain, refusing reparse-point escapes.
/// The transport only admits single filenames and produces new files per job.
pub struct PlanDirectory(disk::ProjectDir);
impl PlanDirectory {
    pub fn open(path: &Path, create: bool) -> Result<Self> {
        Ok(Self(disk::ProjectDir::root(path, create)?))
    }
    pub fn path(&self) -> &Path {
        self.0.path()
    }
    pub fn pin(&self, name: &str) -> Result<(File, String)> {
        ensure!(valid_component(name), "Unsafe render input filename.");
        project::pin_hashed(&self.0.path().join(name))
    }
}

#[derive(Debug)]
pub struct Invalid(Vec<Issue>);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0[0].message)
    }
}

impl std::error::Error for Invalid {}

impl Invalid {
    fn document(message: impl Into<String>) -> Self {
        Self(vec![Issue {
            path: String::new(),
            message: message.into(),
        }])
    }

    pub fn reply(&self) -> Value {
        json!({"ok":false,"code":"invalid_scene","message":self.to_string(),"errors":self.0})
    }
}

fn absent(err: &anyhow::Error) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}

fn optional_json(path: &Path) -> Result<Option<Value>> {
    match project::read(path) {
        Ok(v) => Ok(Some(v)),
        Err(e) if absent(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn collect_hashes(value: &Value, hashes: &mut HashSet<String>) {
    match value {
        Value::String(s) if s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) => {
            hashes.insert(s.clone());
        }
        Value::Object(obj) => obj.values().for_each(|v| collect_hashes(v, hashes)),
        Value::Array(arr) => arr.iter().for_each(|v| collect_hashes(v, hashes)),
        _ => (),
    }
}

// Keep admitted bytes and their directories pinned for the entire validation. An indexed alias
// can disappear between scans; another verified copy of the required kind can still satisfy it.
#[derive(Default)]
pub(crate) struct Sources {
    pub(crate) rows: Vec<Value>,
    pub(crate) pins: Vec<(disk::ProjectDir, File)>,
    // True only if every declared copy for this content ID opened with different bytes.
    replaced: BTreeMap<String, bool>,
    pub(crate) replaced_rows: Vec<Value>,
}

impl Sources {
    pub(crate) fn all_aliases_replaced(&self, id: &str) -> bool {
        self.replaced.get(id) == Some(&true) && !self.rows.iter().any(|row| row["id"] == id)
    }

    /// Record what happened for every declared copy. Probes for legacy filenames only
    /// count when the file exists, since an absent speculative extension proves nothing.
    fn admit(
        &mut self,
        root: &disk::ProjectDir,
        relative: &str,
        hash: &str,
        row: Value,
        declared: bool,
    ) -> Result<()> {
        let (parent, name) = relative
            .rsplit_once('/')
            .context("invalid indexed asset path")?;
        ensure!(
            relative.split('/').all(valid_component),
            "invalid indexed asset path"
        );
        let opened = root.sub(Path::new(parent), false).and_then(|dir| {
            let (file, actual) = project::pin_hashed(&dir.path().join(name))?;
            Ok((dir, file, actual))
        });
        match opened {
            Ok((dir, file, actual)) => {
                *self.replaced.entry(hash.to_owned()).or_insert(true) &= actual != hash;
                if actual == hash {
                    self.pins.push((dir, file));
                    self.rows.push(row);
                } else if declared || !self.replaced_rows.iter().any(|prior| {
                    prior["id"] == hash && prior["kind"] == row["kind"]
                }) {
                    // A typed source that previously matched would have suppressed
                    // the legacy extension probe below, so count that row only once.
                    self.replaced_rows.push(row);
                }
            }
            Err(e) if absent(&e) => {
                if declared {
                    self.replaced.insert(hash.to_owned(), false);
                }
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub(crate) fn resolve(root: &disk::ProjectDir, needed: &HashSet<String>) -> Result<Self> {
        let mut sources = Self::default();
        if needed.is_empty() {
            return Ok(sources);
        }
        if let Some(index) = optional_json(&root.path().join("asset-index.json"))? {
            ensure!(
                index["version"] == 1,
                "Unsupported asset index. Run rw assets index again."
            );
            for row in index["assets"]
                .as_array()
                .context("Asset index needs an assets array.")?
            {
                let id = row["id"].as_str().context("Asset index row needs an id.")?;
                if needed.contains(id) {
                    let path = row["file"]
                        .as_str()
                        .filter(|p| p.starts_with("assets/"))
                        .context("Asset index contains a file outside assets/.")?;
                    sources.admit(root, path, id, row.clone(), true)?;
                }
            }
        }
        // Installed brand stings can carry video, audio, photos or logos from a different film.
        // Look up only the requested hashes, retaining typed aliases (e.g. a logo and a photo
        // can share bytes). Every row must resolve to the immutable file of that same hash.
        let design_files = match root.sub(Path::new("design/files"), false) {
            Ok(dir) => Some(dir),
            Err(e) if absent(&e) => None,
            Err(e) => return Err(e),
        };
        for hash in needed {
            if let Some(dir) = &design_files {
                for kind in ["video", "audio", "music", "photo", "logo", "lut", "font"] {
                    let Some(row) = optional_json(&dir.path().join(format!("{hash}.{kind}.json")))?
                    else {
                        continue;
                    };
                    let relative = row["file"]
                        .as_str()
                        .context("Design file entry needs a file name.")?;
                    let ext = relative
                        .strip_prefix(&format!("design/files/{hash}."))
                        .unwrap_or("");
                    ensure!(
                        row["id"] == *hash
                            && row["kind"] == kind
                            && !ext.is_empty()
                            && ext.bytes().all(|c| c.is_ascii_alphanumeric()),
                        "Design file entry does not match its pinned content id and kind."
                    );
                    // A portable design can own an additional copy outside the asset index.
                    sources.admit(root, relative, hash, row.clone(), true)?;
                }
            }
            // Accept legacy font/LUT pins that predate reusable sting metadata.
            for (ext, kind) in [("ttf", "font"), ("otf", "font"), ("cube", "lut")] {
                if sources
                    .rows
                    .iter()
                    .any(|r| r["id"] == *hash && r["kind"] == kind)
                {
                    continue;
                }
                let path = format!("design/files/{hash}.{ext}");
                sources.admit(
                    root,
                    &path,
                    hash,
                    json!({"kind":kind,"id":hash,"file":path}),
                    false,
                )?;
            }
        }
        Ok(sources)
    }
}

pub(crate) fn validate_saved_context(
    root: &disk::ProjectDir,
    script: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
) -> Result<()> {
    let meta = optional_json(&root.path().join("film.json"))?.unwrap_or_default();
    let aspect = meta["aspect_ratio"].as_str()
        .or_else(|| meta.pointer("/short/aspect_ratio").and_then(Value::as_str))
        .unwrap_or("16:9");
    validate_for_aspect(root, script, style, brand, aspect)
}

pub(crate) fn validate_for_aspect(
    root: &disk::ProjectDir, script: &Value, style: Option<&Value>, brand: Option<&Value>, aspect: &str,
) -> Result<()> {
    validate_context(root, script, style, brand, aspect, None)
}

fn validate_context(
    root: &disk::ProjectDir,
    script: &Value,
    style: Option<&Value>,
    brand: Option<&Value>,
    aspect: &str,
    previous: Option<&Value>,
) -> Result<()> {
    if script.get("version").is_none() {
        return rw_agents::film::validate(script)
            .map(|_| ())
            .map_err(|e| Invalid::document(e.to_string()).into());
    }
    let mut needed = HashSet::new();
    for value in [Some(script), style, brand].into_iter().flatten() {
        collect_hashes(value, &mut needed);
    }
    let sources = Sources::resolve(root, &needed)?;
    let index = json!({"version":1,"assets":sources.rows});
    let mut errors = rw_agents::scene_v2::validate(script, &index, style, brand);
    if errors.is_empty() {
        errors = layout::draft_checks(root.path(), &sources.rows, script, style, brand, aspect, previous)?;
    }
    if !errors.is_empty() {
        return Err(Invalid(errors).into());
    }
    Ok(())
}

pub fn validate(folder: &Path, input: Option<&Path>) -> Result<Value> {
    let root = disk::ProjectDir::root(folder, false)?;
    let lock = disk::project_regular(&root.path().join(".rw-film.lock"), true, false, true)?;
    lock.try_lock()
        .context("Another film operation is using this project.")?;
    let _stage = rw_agents::film::lock_stage(root.path())?;
    let path = match input {
        Some(p) => std::path::absolute(p)?,
        None => root.path().join("script.json"),
    };
    let _parent =
        disk::ProjectDir::root(path.parent().context("Missing script directory.")?, false)?;
    let mut text = String::new();
    let file = disk::project_regular(&path, false, false, false)?;
    const MAX_SCRIPT_BYTES: u64 = 2 * 1024 * 1024;
    if file.metadata()?.len() > MAX_SCRIPT_BYTES {
        return Err(Invalid::document("The scene document exceeds the 2 MiB limit.").into());
    }
    if let Err(e) = (&file).read_to_string(&mut text) {
        if e.kind() == ErrorKind::InvalidData {
            return Err(Invalid::document("Save the scene JSON as UTF-8 text.").into());
        }
        return Err(e.into());
    }
    let script: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| Invalid::document(format!("Cannot read the scene JSON: {e}")))?;
    let version = match script.get("version") {
        None => {
            rw_agents::film::validate(&script).map_err(|e| Invalid::document(e.to_string()))?;
            1
        }
        Some(v) if v.as_f64() == Some(2.0) => {
            let (style, brand) = match root.sub(Path::new("design"), false) {
                Ok(dir) => (
                    optional_json(&dir.path().join("style.json"))?,
                    optional_json(&dir.path().join("brand.json"))?,
                ),
                Err(e) if absent(&e) => (None, None),
                Err(e) => return Err(e),
            };
            validate_saved_context(&root, &script, style.as_ref(), brand.as_ref())?;
            2
        }
        Some(_) => {
            return Err(Invalid(vec![Issue {
                path: "/version".into(),
                message: "Choose scene version 2, or open an existing unversioned film.".into(),
            }])
            .into());
        }
    };
    Ok(
        json!({"ok":true,"version":version,"scene_count":script["scenes"].as_array().map_or(0,Vec::len)}),
    )
}
