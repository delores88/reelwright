//! Admit an editable definition and pin all bytes needed to reuse it outside its source film.
use crate::{
    assets::{svg, valid_component},
    dirs::disk::ProjectDir,
    project,
    scenes::Sources,
};
use anyhow::{Context, Result, bail, ensure};
use rw_agents::scene_v2::{self, Issue};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Cursor, ErrorKind, Read, Seek},
    path::Path,
};
use studio_library::design::Catalog;

enum Bytes {
    Media(File),
    Logo(Vec<u8>),
}

struct Dependency {
    name: String,
    bytes: Bytes,
    row: Option<Value>,
}

impl Dependency {
    fn open(&self) -> Result<Box<dyn Read + '_>> {
        match &self.bytes {
            Bytes::Logo(bytes) => Ok(Box::new(Cursor::new(bytes))),
            Bytes::Media(pin) => {
                let mut f = pin.try_clone()?;
                f.rewind()?;
                Ok(Box::new(f))
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Prepared {
    files: Vec<Dependency>,
}

impl Prepared {
    pub(crate) fn publish_library(&self, catalog: &Catalog) -> Result<()> {
        for dep in &self.files {
            catalog.put_file(&dep.name, dep.open()?)?;
            if let Some(row) = &dep.row {
                catalog.put_row(&dep.name, row)?;
            }
        }
        Ok(())
    }

    pub(crate) fn publish_film(&self, root: &ProjectDir) -> Result<()> {
        if self.files.is_empty() {
            return Ok(());
        }
        let destination = root.sub(Path::new("design/files"), true)?.for_publish()?;
        for dep in &self.files {
            let target = destination.path().join(&dep.name);
            let (hash, _) = dep
                .name
                .split_once('.')
                .context("Invalid design file name.")?;
            match project::pin_hashed(&target) {
                Ok((_, existing)) => {
                    ensure!(existing == hash, "Stored design file {} changed.", dep.name)
                }
                Err(err) if missing(&err) => {
                    let mut temp = tempfile::NamedTempFile::new_in(destination.path())?;
                    std::io::copy(&mut dep.open()?, &mut temp)?;
                    temp.rewind()?;
                    ensure!(
                        project::hash_reader(&mut temp)? == hash,
                        "Design file bytes changed."
                    );
                    temp.as_file().sync_all()?;
                    temp.persist_noclobber(&target)
                        .context("Install design file")?;
                }
                Err(err) => return Err(err),
            }
            if let Some(row) = &dep.row {
                let kind = row["kind"].as_str().context("Missing design file kind.")?;
                let mut portable = row.clone();
                portable["file"] = format!("design/files/{}", dep.name).into();
                let path = destination.path().join(format!("{hash}.{kind}.json"));
                match project::read(&path) {
                    Ok(mut existing) => {
                        let old = existing["file"]
                            .as_str()
                            .context("Missing stored design filename.")?;
                        let leaf = old
                            .strip_prefix("design/files/")
                            .filter(|s| valid_component(s))
                            .context("Unsafe stored design file.")?;
                        ensure!(
                            leaf.split_once('.').is_some_and(|(id, _)| id == hash),
                            "Invalid stored design hash."
                        );
                        let old_path = destination.path().join(leaf);
                        existing["file"] = portable["file"].clone();
                        ensure!(
                            existing == portable,
                            "Conflicting stored metadata for {}.",
                            dep.name
                        );
                        match project::pin_hashed(&old_path) {
                            Ok((_, actual)) => {
                                ensure!(actual == hash, "Stored design file changed.")
                            }
                            Err(err) if missing(&err) => project::write(&path, &portable)?,
                            Err(err) => return Err(err),
                        }
                    }
                    Err(err) if missing(&err) => project::write(&path, &portable)?,
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(())
    }
}

fn missing(err: &anyhow::Error) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}

fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

// Property tracks can change a source by setting /asset directly or replacing an object
// containing an asset reference. A caption or title that happens to be a hash is just text.
pub(super) fn references(value: &Value, needed: &mut HashSet<String>) {
    match value {
        Value::Object(map) => {
            if let Some(hash) = map
                .get("asset")
                .and_then(Value::as_str)
                .filter(|id| is_hash(id))
            {
                needed.insert(hash.into());
            }
            if value["property"]
                .as_str()
                .is_some_and(|p| p.ends_with("/asset"))
            {
                for key in value["keys"].as_array().into_iter().flatten() {
                    if let Some(hash) = key["value"].as_str().filter(|id| is_hash(id)) {
                        needed.insert(hash.into());
                    }
                }
            }
            map.values().for_each(|v| references(v, needed));
        }
        Value::Array(arr) => arr.iter().for_each(|v| references(v, needed)),
        _ => (),
    }
}

fn portable_row(row: &Value, name: &str, size: u64) -> Result<Value> {
    let kind = row["kind"].as_str().context("Asset needs a kind.")?;
    ensure!(
        matches!(
            kind,
            "video" | "photo" | "audio" | "music" | "logo" | "font" | "lut"
        ),
        "Unsupported design dependency kind {kind:?}."
    );
    let mut result = json!({"id":row["id"], "kind":kind, "file":name, "size":size});
    for field in [
        "duration_ms",
        "width",
        "height",
        "fps",
        "has_audio",
        "rotation",
    ] {
        result[field] = row[field].clone();
    }
    Ok(result)
}

fn media(row: &Value, pin: File) -> Result<Dependency> {
    let kind = row["kind"].as_str().context("Missing dependency kind.")?;
    let id = row["id"]
        .as_str()
        .filter(|id| is_hash(id))
        .context("Invalid asset ID.")?;
    let ext = Path::new(row["file"].as_str().context("Missing design asset file.")?)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() <= 12 && e.bytes().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin")
        .to_ascii_lowercase();
    let name = format!("{id}.{ext}");
    let row = portable_row(row, &name, pin.metadata()?.len())?;
    let dep = Dependency {
        name,
        row: Some(row),
        bytes: Bytes::Media(pin),
    };
    if matches!(kind, "font" | "lut") {
        check_file(kind, dep.open()?)?;
    }
    Ok(dep)
}

pub(crate) fn check_file(kind: &str, reader: impl Read) -> Result<()> {
    match kind {
        "font" => font_bytes(reader).context("Cannot admit user font"),
        "lut" => cube(BufReader::new(reader)).context("Cannot admit color LUT"),
        _ => Ok(()),
    }
}

pub(crate) fn prepare(kind: &str, value: &Value, root: Option<&ProjectDir>) -> Result<Prepared> {
    let mut needed = HashSet::new();
    references(value, &mut needed);
    let mut files = Vec::new();
    if let Some(root) = root {
        let sources = Sources::resolve(root, &needed)?;
        let mut seen = HashSet::new();
        // Once admitted, all reads use the non-writable file handle. Release the traversal
        // directory pins so copying an existing design and new files can publish together.
        for (row, (_, pin)) in sources.rows.into_iter().zip(sources.pins) {
            let Some(kind @ ("video" | "photo" | "audio" | "music" | "logo" | "font" | "lut")) =
                row["kind"].as_str()
            else {
                continue;
            };
            let id = row["id"].as_str().context("Asset needs a content id.")?;
            if seen.insert((id.to_owned(), kind.to_owned())) {
                files.push(media(&row, pin)?);
            }
        }
    }
    finish(kind, value, files, None)
}

pub(crate) fn prepare_catalog(kind: &str, value: &Value, catalog: &Catalog) -> Result<Prepared> {
    finish(kind, value, catalog_media(value, catalog)?, Some(catalog))
}

pub(crate) fn prepare_catalog_save(
    kind: &str,
    value: &Value,
    catalog: &Catalog,
) -> Result<Prepared> {
    finish(kind, value, catalog_media(value, catalog)?, None)
}

fn catalog_media(value: &Value, catalog: &Catalog) -> Result<Vec<Dependency>> {
    let mut needed = HashSet::new();
    references(value, &mut needed);
    let mut hashes: Vec<_> = needed.into_iter().collect();
    hashes.sort();
    let mut files = Vec::new();
    for hash in hashes {
        for row in catalog.rows(&hash)? {
            ensure!(
                row["id"] == hash,
                "Library file has a different content id."
            );
            let name = row["file"].as_str().context("Library file needs a name.")?;
            let file = catalog.open_file(name)?;
            let dep = media(&row, file)?;
            ensure!(
                dep.name == name,
                "Library design file does not match its content id and extension."
            );
            files.push(dep);
        }
    }
    Ok(files)
}

fn finish(
    kind: &str,
    value: &Value,
    mut files: Vec<Dependency>,
    catalog: Option<&Catalog>,
) -> Result<Prepared> {
    let index = json!({"version":1,"assets": files.iter().filter_map(|d| d.row.as_ref()).collect::<Vec<_>>()});
    validate_definition(kind, value, &index)?;
    if kind == "brand" {
        let svg = value["logo"]["svg"]
            .as_str()
            .context("/logo/svg: Provide SVG logo artwork.")?;
        svg::check_brand(svg).context("/logo/svg")?;
        let name = format!("{}.svg", hex::encode(Sha256::digest(svg.as_bytes())));
        let bytes = match catalog {
            Some(catalog) => Bytes::Media(catalog.open_file(&name)?),
            None => Bytes::Logo(svg.as_bytes().to_vec()),
        };
        files.push(Dependency {
            name,
            bytes,
            row: None,
        });
    }
    Ok(Prepared { files })
}

fn font_bytes(mut reader: impl Read) -> Result<()> {
    const MAX: u64 = 64 * 1024 * 1024;
    let mut bytes = Vec::new();
    reader.by_ref().take(MAX + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX, "User font exceeds 64 MiB.");
    ensure!(
        bytes.starts_with(b"OTTO")
            || bytes.starts_with(&[0, 1, 0, 0])
            || bytes.starts_with(b"true"),
        "Choose an OpenType or TrueType font."
    );
    let mut opts = resvg::usvg::Options::default();
    let db = opts.fontdb_mut();
    db.load_font_data(bytes);
    ensure!(
        db.faces().next().is_some(),
        "Cannot read any typeface in this font file."
    );
    Ok(())
}

/// Validate IRIDAS and Resolve CUBE files before publishing them as a reusable effect.
fn cube(mut reader: impl BufRead) -> Result<()> {
    let mut size = [None; 2];
    let mut samples = 0_u64;
    let mut domains = HashMap::new();
    let mut line = String::new();
    let mut at = 0;
    loop {
        line.clear();
        let len = reader.by_ref().take(65_537).read_line(&mut line)?;
        if len == 0 {
            break;
        }
        at += 1;
        ensure!(len <= 65_536, "CUBE line {at} exceeds 64 KiB.");
        let mut fields = line.split('#').next().unwrap_or("").split_whitespace();
        let Some(first) = fields.next() else { continue };
        match first {
            "TITLE" if samples == 0 => (),
            "LUT_1D_SIZE" | "LUT_3D_SIZE" if samples == 0 => {
                let slot = usize::from(first == "LUT_3D_SIZE");
                let n: u64 = fields
                    .next()
                    .context("CUBE header needs a table size.")?
                    .parse()?;
                let count = if slot == 0 { Some(n) } else { n.checked_pow(3) };
                ensure!(
                    n >= 2 && fields.next().is_none() && count.is_some() && size[slot].is_none(),
                    "Invalid CUBE table size on line {at}."
                );
                size[slot] = count;
            }
            "DOMAIN_MIN" | "DOMAIN_MAX" | "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE"
                if samples == 0 =>
            {
                let values = fields
                    .map(str::parse::<f64>)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let domain = first.starts_with("DOMAIN");
                ensure!(
                    values.len() == if domain { 3 } else { 2 }
                        && values.iter().all(|x| x.is_finite())
                        && (domain || values[0] < values[1])
                        && domains.insert(first.to_owned(), values).is_none(),
                    "Invalid CUBE domain on line {at}."
                );
            }
            _ => {
                let mut values = std::iter::once(first).chain(fields);
                ensure!(
                    size.iter().any(Option::is_some)
                        && (0..3).all(|_| values
                            .next()
                            .and_then(|n| n.parse::<f64>().ok())
                            .is_some_and(f64::is_finite))
                        && values.next().is_none(),
                    "Expected three finite CUBE sample values on line {at}."
                );
                samples = samples
                    .checked_add(1)
                    .context("CUBE has too many samples.")?;
            }
        }
    }
    let count = size
        .iter()
        .flatten()
        .try_fold(0_u64, |sum, n| sum.checked_add(*n));
    ensure!(
        samples > 0 && count == Some(samples),
        "CUBE sample count does not match the declared table size."
    );
    for channel in 0..3 {
        let min = domains.get("DOMAIN_MIN").map_or(0.0, |v| v[channel]);
        let max = domains.get("DOMAIN_MAX").map_or(1.0, |v| v[channel]);
        ensure!(min < max, "CUBE DOMAIN_MIN must be below DOMAIN_MAX.");
    }
    Ok(())
}

fn fields<'a>(
    v: &'a Value,
    at: &str,
    required: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>> {
    let map = v
        .as_object()
        .with_context(|| format!("{at}: Expected an object."))?;
    for key in required {
        ensure!(
            map.contains_key(*key),
            "{at}/{key}: Add this required field."
        );
    }
    for key in map.keys() {
        ensure!(
            required.contains(&key.as_str()) || optional.contains(&key.as_str()),
            "{at}/{}: Unknown field.",
            pointer(key)
        );
    }
    Ok(map)
}

fn pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn check(issues: Vec<Issue>) -> Result<()> {
    if let Some(err) = issues.first() {
        bail!("{}: {}", err.path, err.message);
    }
    Ok(())
}

pub(crate) fn validate_definition(kind: &str, def: &Value, index: &Value) -> Result<()> {
    let look = kind == "look";
    if look {
        fields(
            def,
            "",
            &[
                "version",
                "id",
                "name",
                "palette",
                "type",
                "motion",
                "transition",
                "grade",
                "effects",
            ],
            &["music_mood", "captions"],
        )?;
    } else {
        ensure!(kind == "brand", "Choose look or brand.");
        fields(
            def,
            "",
            &[
                "version", "id", "name", "palette", "type", "logo", "intro", "outro",
            ],
            &[],
        )?;
    }
    ensure!(
        def["version"] == 1,
        "/version: Choose definition version 1."
    );
    let id = def["id"].as_str().unwrap_or("");
    ensure!(
        valid_component(id)
            && id.len() <= 64
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "/id: Use 1–64 letters, digits, hyphens or underscores and a Windows-safe name."
    );
    ensure!(
        def["name"].as_str().is_some_and(|s| !s.trim().is_empty()),
        "/name: Give the design a name."
    );
    let palette = def["palette"]
        .as_object()
        .context("/palette: Provide named colors.")?;
    ensure!(!palette.is_empty(), "/palette: Add at least one color.");
    for (token, color) in palette {
        ensure!(
            !token.trim().is_empty()
                && color
                    .as_str()
                    .and_then(|s| s.strip_prefix('#'))
                    .is_some_and(
                        |s| matches!(s.len(), 6 | 8) && s.bytes().all(|c| c.is_ascii_hexdigit())
                    ),
            "/palette/{}: Give this color a name and a literal #RRGGBB or #RRGGBBAA value.",
            pointer(token)
        );
    }
    let field = |key: &str, v: &Value, path: &str| {
        check(scene_v2::design_field(
            key,
            v,
            path,
            index,
            look.then_some(def),
            (!look).then_some(def),
        ))
    };
    if look {
        let types = def["type"]
            .as_object()
            .context("/type: Provide named type styles.")?;
        ensure!(!types.is_empty(), "/type: Add at least one type style.");
        for (token, entry) in types {
            let at = format!("/type/{}", pointer(token));
            ensure!(
                !token.trim().is_empty(),
                "{at}: Give this type style a name."
            );
            fields(entry, &at, &["font", "size", "color"], &[])?;
            field("font", &entry["font"], &format!("{at}/font"))?;
            ensure!(
                entry["size"].as_f64().is_some_and(|n| n > 0.),
                "{at}/size: Choose a positive font size."
            );
            field("color", &entry["color"], &format!("{at}/color"))?;
        }
        fields(&def["motion"], "/motion", &["ease", "pace"], &[])?;
        field("ease", &def["motion"]["ease"], "/motion/ease")?;
        ensure!(
            def["motion"]["pace"].as_f64().is_some_and(|n| n > 0.),
            "/motion/pace: Choose a positive motion speed."
        );
        field("transition", &def["transition"], "/transition")?;
        fields(
            &def["grade"],
            "/grade",
            &["exposure_ev", "contrast", "saturation"],
            &[],
        )?;
        for key in ["exposure_ev", "contrast", "saturation"] {
            ensure!(
                def["grade"][key]
                    .as_f64()
                    .is_some_and(|n| key == "exposure_ev" || n >= 0.),
                "/grade/{key}: Choose a valid grade setting."
            );
        }
        for (i, effect) in def["effects"]
            .as_array()
            .context("/effects: Expected a list of effects.")?
            .iter()
            .enumerate()
        {
            field("effect", effect, &format!("/effects/{i}"))?;
        }
        if let Some(mood) = def.get("music_mood") {
            ensure!(
                mood.is_string(),
                "/music_mood: Describe the music mood in words."
            );
        }
        if let Some(captions) = def.get("captions") {
            fields(captions, "/captions", &["style", "background"], &[])?;
            ensure!(
                captions["style"]
                    .as_str()
                    .is_some_and(|s| types.contains_key(s) || matches!(s, "body" | "title")),
                "/captions/style: Choose a defined type style."
            );
            field("color", &captions["background"], "/captions/background")?;
        }
    } else {
        fields(&def["type"], "/type", &["heading", "body"], &[])?;
        for key in ["heading", "body"] {
            field("font", &def["type"][key], &format!("/type/{key}"))?;
        }
        fields(&def["logo"], "/logo", &["svg"], &[])?;
        for slot in ["intro", "outro"] {
            let scene = &def[slot];
            if scene.is_null() {
                continue;
            }
            // A sting may be inserted after an existing scene and carry an incoming blend.
            let mut prior_id = "preceding-scene".to_string();
            if scene["id"]
                .as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(&prior_id))
            {
                prior_id.push('2');
            }
            let prior = json!({"id":prior_id,"timing":{"kind":"silent","duration_ms":1},
                "layers":[{"id":"bg","kind":"shape","shape":"rect","fill":"#000000"}]});
            let script = json!({"version":2,"title":"Sting","scenes":[prior,scene]});
            if let Some(err) = scene_v2::validate(&script, index, None, Some(def)).first() {
                bail!(
                    "/{slot}{}: {}",
                    err.path.strip_prefix("/scenes/1").unwrap_or(&err.path),
                    err.message
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scenes::validate_saved_context;
    use std::fs;

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><circle cx="10" cy="10" r="9" fill="red"/></svg>"#;
    const INTER: &[u8] = include_bytes!("../../../rw-motion/assets/fonts/Inter-Regular.ttf");
    const CUBE: &str = "TITLE \"Soft\"\nLUT_1D_SIZE 2\n0 0 0\n1 1 1\n";

    fn brand() -> Value {
        json!({"id":"mark","version":1,"name":"Mark","palette":{"ink":"#223344"},
            "type":{"heading":{"bundled":"Inter SemiBold"},"body":{"bundled":"Inter Regular"}},
            "logo":{"svg":SVG},"intro":null,"outro":null})
    }

    #[test]
    fn rejects_invalid_svg_lut_font_and_style_fields() -> Result<()> {
        let mut logo = brand();
        for bad in [
            "<svg xmlns='http://www.w3.org/2000/svg'/>",
            "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 20 20'><rect fill='url(https://example.invalid/p)'/></svg>",
        ] {
            logo["logo"]["svg"] = bad.into();
            assert!(prepare("brand", &logo, None).is_err());
        }
        font_bytes(INTER)?;
        assert!(font_bytes(&b"OTTOinvalid"[..]).is_err());
        cube(Cursor::new(CUBE))?;
        for bad in ["LUT_3D_SIZE 2\n1 1 1", "LUT_1D_SIZE 2\nNaN 0 0\n1 1 1"] {
            assert!(cube(Cursor::new(bad)).is_err());
        }
        let style: Value = serde_json::from_str(super::super::EXPLAINER)?;
        prepare("look", &style, None)?;
        for (pointer, invalid) in [
            ("/motion/ease", json!({"cubic_bezier":[2,0,0,1]})),
            ("/transition/duration_ms", json!(10)),
            ("/effects", json!([{"kind":"blur","amount":2}])),
            ("/grade/contrast", json!(-1)),
            ("/type/title/color", json!("$missing")),
        ] {
            let mut candidate = style.clone();
            *candidate.pointer_mut(pointer).unwrap() = invalid;
            assert!(prepare("look", &candidate, None).is_err(), "{pointer}");
        }
        Ok(())
    }

    #[test]
    fn reusable_sting_font_and_lut_survive_removal_of_original_film() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("source");
        let inputs = source.join("assets");
        fs::create_dir_all(&inputs)?;
        let mut rows = Vec::new();
        for (name, kind, bytes) in [
            ("font.ttf", "font", INTER),
            ("fixture.cube", "lut", CUBE.as_bytes()),
            ("still.svg", "logo", SVG.as_bytes()),
        ] {
            fs::write(inputs.join(name), bytes)?;
            rows.push(json!({"id": project::file_hash(&inputs.join(name))?, "file":format!("assets/{name}"),
                "kind":kind, "size":bytes.len(), "width":20, "height":20}));
        }
        project::write(
            &source.join("asset-index.json"),
            &json!({"version":1,"assets":rows}),
        )?;
        let mut brand = brand();
        brand["type"]["heading"] = json!({"asset":rows[0]["id"]});
        brand["intro"] = json!({"id":"mark-in","timing":{"kind":"silent","duration_ms":400},
            "layers":[{"id":"mark","kind":"logo","source":"asset","asset":rows[2]["id"],
            "effects":[{"kind":"lut","asset":rows[1]["id"],"amount":0.2}]}]});
        let lib = tmp.path().join("library");
        fs::create_dir(&lib)?;
        let catalog = Catalog::open(&lib, &tmp.path().join("state"))?;
        {
            let root = ProjectDir::root(&source, false)?;
            prepare("brand", &brand, Some(&root))?.publish_library(&catalog)?;
        }
        fs::remove_dir_all(source)?;
        let film = tmp.path().join("film");
        fs::create_dir(&film)?;
        let root = ProjectDir::root(&film, false)?;
        prepare_catalog("brand", &brand, &catalog)?.publish_film(&root)?;
        let script = json!({"version":2, "title":"Reusable", "scenes":[brand["intro"]]});
        validate_saved_context(&root, &script, None, Some(&brand))?;
        prepare("brand", &brand, Some(&root))?.publish_film(&root)?;
        fs::write(
            film.join(format!(
                "design/files/{}.cube",
                rows[1]["id"].as_str().unwrap()
            )),
            b"changed",
        )?;
        assert!(prepare("brand", &brand, Some(&root)).is_err());
        Ok(())
    }
}
#[test]
fn equivalent_file_extensions_share_the_existing_typed_media_record() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = ProjectDir::root(tmp.path(), false)?.for_publish()?;
    let bytes = b"identical indexed bytes";
    let id = project::hash_reader(bytes.as_slice())?;
    for ext in ["jpg", "jpeg"] {
        let name = format!("{id}.{ext}");
        let row = json!({"id":id,"kind":"photo","file":name,"size":bytes.len()});
        Prepared {
            files: vec![Dependency {
                name,
                bytes: Bytes::Logo(bytes.to_vec()),
                row: Some(row),
            }],
        }
        .publish_film(&root)?;
    }
    let row = project::read(&root.path().join(format!("design/files/{id}.photo.json")))?;
    assert_eq!(row["file"], format!("design/files/{id}.jpg"));
    Ok(())
}
