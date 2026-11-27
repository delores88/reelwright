//! Shared, read-only film tools for the writer and Director.
use crate::{
    design,
    director::{Call, page},
    dirs::disk,
    project::{self, Project},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{Read, Seek, Write},
    path::Path,
};
use studio_library::design::{Catalog, Kind};

pub(crate) const READS: &[&str] = &[
    "asset_list",
    "asset_words",
    "asset_poster",
    "validate_scenes",
    "expand_preset",
    "get_style",
    "list_looks",
    "get_look",
    "list_brands",
    "get_brand",
];

pub(crate) fn kind(cmd: &str) -> Kind {
    if cmd.ends_with("look") || cmd.ends_with("looks") {
        Kind::Look
    } else {
        Kind::Brand
    }
}

pub(crate) fn catalog(call: &Call) -> Result<Catalog> {
    let library = call
        .library
        .as_ref()
        .context("The host has not bound a library to this film.")?;
    Catalog::for_root(library)
}

fn index(p: &Project) -> Result<Value> {
    Ok(design::optional_json(&p.dir.join("asset-index.json"))?
        .unwrap_or_else(|| json!({"version":1,"assets":[]})))
}

fn asset<'a>(index: &'a Value, id: &str) -> Result<&'a Value> {
    ensure!(
        id.len() == 64
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
        "Choose an indexed asset id."
    );
    index["assets"]
        .as_array()
        .context("Invalid asset manifest.")?
        .iter()
        .find(|r| r["id"] == id)
        .context("Unknown asset id.")
}

fn pager(rows: &[Value], offset: usize, limit: usize, map: impl Fn(&Value) -> Value) -> Value {
    let end = offset.saturating_add(limit);
    json!({"ok":true,"items":rows.iter().skip(offset).take(limit).map(map).collect::<Vec<_>>(),
        "next_offset":(end<rows.len()).then_some(end)})
}

fn poster(p: &Project, call: &Call, row: &Value) -> Result<Value> {
    let id = row["id"].as_str().context("Missing asset id.")?;
    ensure!(
        row["poster"] == format!("asset-cache/{id}/poster.jpg"),
        "This asset has no poster."
    );
    let dir = p.root.sub(Path::new(&format!("asset-cache/{id}")), false)?;
    let (mut file, sha) = project::pin_hashed(&dir.path().join("poster.jpg"))?;
    ensure!(
        ["photo", "logo", "video"]
            .iter()
            .any(
                |kind| design::optional_json(&dir.path().join(format!("analysis-{kind}.json")))
                    .ok()
                    .flatten()
                    .is_some_and(
                        |v| v["poster_hash"] == sha && v["result"]["poster"] == "poster.jpg"
                    )
            ),
        "The poster changed. Re-index the project assets."
    );
    let size = file.metadata()?.len();
    ensure!(
        size <= 2 * 1024 * 1024,
        "Poster exceeds the image transport limit."
    );
    file.rewind()?;
    let mut bytes = Vec::with_capacity(size as usize);
    file.read_to_end(&mut bytes)?;
    ensure!(
        bytes.starts_with(&[0xff, 0xd8]) && bytes.ends_with(&[0xff, 0xd9]),
        "Stored poster is not a JPEG."
    );
    let output = call
        .poster_output
        .as_ref()
        .context("The host did not provide a poster destination.")?;
    let name = format!("poster-{}.jpg", call.call_id);
    ensure!(
        output.is_absolute() && output.file_name() == Some(name.as_ref()),
        "Invalid poster destination."
    );
    let dest =
        disk::ProjectDir::root(output.parent().context("Missing output directory.")?, false)?
            .for_publish()?;
    let mut temp = tempfile::NamedTempFile::new_in(dest.path())?;
    temp.write_all(&bytes)?;
    temp.persist_noclobber(dest.path().join(name))?;
    Ok(json!({"ok":true,"mime":"image/jpeg","byte_len":size,"sha256":sha}))
}

pub(crate) fn read(
    p: &Project,
    call: &Call,
    revision: &str,
    library: Option<&Catalog>,
) -> Result<Value> {
    let a = &call.args;
    let mut value = match call.command.as_str() {
        "asset_list" => {
            let index = index(p)?;
            let rows = index["assets"]
                .as_array()
                .context("Invalid asset manifest.")?;
            let (offset, limit) = page(a, 16)?;
            pager(rows, offset, limit, |r| {
                let mut meta = json!({});
                for k in [
                    "id",
                    "file",
                    "kind",
                    "size",
                    "duration_ms",
                    "width",
                    "height",
                    "fps",
                    "has_audio",
                    "rotation",
                ] {
                    meta[k] = r[k].clone();
                }
                meta["has_poster"] = json!(!r["poster"].is_null());
                meta["transcript_status"] = r["transcript"]["status"].clone();
                meta
            })
        }
        "asset_words" | "asset_poster" => {
            let index = index(p)?;
            let row = asset(&index, a["id"].as_str().context("Missing asset id.")?)?;
            if call.command == "asset_poster" {
                return poster(p, call, row);
            }
            let (offset, limit) = page(a, 32)?;
            let mut page = pager(
                row["transcript"]["words"]
                    .as_array()
                    .context("Invalid transcript.")?,
                offset,
                limit,
                Clone::clone,
            );
            page["status"] = row["transcript"]["status"].clone();
            page
        }
        "validate_scenes" => return crate::draft::validate(&p.dir, &a["draft"]),
        "expand_preset" => crate::presets::expand(
            p,
            a["name"].as_str().context("Choose a preset.")?,
            &a["params"],
            a["scene_id"].as_str(),
        )?,
        "get_style" => {
            json!({"ok":true,"style":design::snapshot(p,Kind::Look)?.unwrap_or(serde_json::from_str(design::EXPLAINER)?)})
        }
        "list_looks" | "list_brands" | "get_look" | "get_brand" => {
            let catalog = library.context("A bound library is required.")?;
            let kind = kind(&call.command);
            let mut result = json!({"ok":true,"library_revision":catalog.revision()?});
            if call.command.starts_with("list") {
                result["items"] = json!(catalog.list(kind)?);
            } else {
                result[if call.command == "get_look" {
                    "style"
                } else {
                    "brand"
                }] = catalog.get(kind, a["id"].as_str().context("Missing design id.")?)?;
            }
            result
        }
        _ => bail!("This writer operation is unavailable."),
    };
    value["revision"] = json!(revision);
    Ok(value)
}

pub fn dispatch(folder: &Path, input: impl Read) -> Value {
    crate::director::envelope(input, |call| {
        call.validate()?;
        ensure!(
            READS.contains(&call.command.as_str()),
            "The writer can only read film inputs."
        );
        rw_agents::session::director_tools::validate_args(&call.command, &call.args)?;
        let library = matches!(
            call.command.as_str(),
            "list_looks" | "get_look" | "list_brands" | "get_brand"
        )
        .then(|| catalog(&call))
        .transpose()?;
        Project::inspect_writer(folder, |p| {
            let revision = design::revision(p)?;
            ensure!(
                call.base_revision.as_deref().is_none_or(|r| r == revision),
                "The writer's film revision changed."
            );
            read(p, &call, &revision, library.as_ref())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_tools_page_transcripts_and_verify_posters_under_the_make_lock() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let output = tempfile::tempdir()?;
        let p = Project::open(dir.path())?;
        let id = "a".repeat(64);
        let cache = p
            .root
            .sub(Path::new(&format!("asset-cache/{id}")), true)?
            .for_publish()?;
        let jpeg = [0xff, 0xd8, 0xff, 0xd9];
        let hash = project::hash_reader(jpeg.as_slice())?;
        std::fs::write(cache.path().join("poster.jpg"), jpeg)?;
        project::write(
            &cache.path().join("analysis-photo.json"),
            &json!({"poster_hash":hash,"result":{"poster":"poster.jpg"}}),
        )?;
        project::write(
            &dir.path().join("asset-index.json"),
            &json!({"version":1,"assets":[{
                "id":id,"kind":"photo","file":"assets/frame.jpg","poster":format!("asset-cache/{id}/poster.jpg"),
                "transcript":{"status":"ok","words":[{"word":"red"},{"word":"green"}]}
            }]}),
        )?;
        let revision = design::revision(&p)?;
        let invoke = |command: &str, args: Value, extra: Value| {
            let mut call = json!({"protocol":1,"provider":"codex","session_id":"writer","turn_id":"stage","call_id":"one",
                "command":command,"args":args,"base_revision":revision});
            for (k, v) in extra.as_object().unwrap() {
                call[k] = v.clone();
            }
            dispatch(dir.path(), serde_json::to_vec(&call).unwrap().as_slice())
        };
        let words = invoke(
            "asset_words",
            json!({"id":id,"offset":1,"limit":1}),
            json!({}),
        );
        assert_eq!(words["items"], json!([{"word":"green"}]), "{words}");
        let file = output.path().join("poster-one.jpg");
        let poster = invoke(
            "asset_poster",
            json!({"id":id}),
            json!({"poster_output":file}),
        );
        assert_eq!(poster["sha256"], hash, "{poster}");
        assert!(poster.get("path").is_none());
        assert_eq!(std::fs::read(file)?, jpeg);
        assert_eq!(
            invoke("validate_scenes", json!({"draft":{}}), json!({}))["code"],
            "invalid_draft"
        );
        assert_eq!(
            invoke(
                "asset_index",
                json!({"reviewed_revision":revision}),
                json!({})
            )["ok"],
            false
        );
        assert!(!dir.path().join("state.json").exists());
        Ok(())
    }
}
