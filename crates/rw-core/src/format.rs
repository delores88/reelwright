//! Persist the film's output shape alongside other Library metadata under the project lock.
use crate::project::{self, Project};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::ErrorKind;

#[path = "../../film-format.rs"]
mod canvas;
use canvas::{FORMATS, FilmFormat};

fn metadata(project: &Project) -> Result<Value> {
    let path = project.dir.join("film.json");
    match std::fs::symlink_metadata(&path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(json!({})),
        result => {
            result?;
            let value = project::read(&path)?;
            if value.is_null() {
                return Ok(json!({}));
            }
            ensure!(value.is_object(), "film.json must be an object");
            Ok(value)
        }
    }
}

fn find(value: &str) -> Result<FilmFormat> {
    FORMATS
        .into_iter()
        .find(|f| f.aspect_ratio == value)
        .context("unsupported film aspect ratio (choose 16:9, 9:16, 1:1 or 4:5)")
}

fn selected(meta: &Value) -> Result<FilmFormat> {
    match meta
        .get("aspect_ratio")
        .or_else(|| meta.pointer("/short/aspect_ratio"))
    {
        Some(value) => find(
            value
                .as_str()
                .context("film aspect_ratio must be a string")?,
        ),
        None => Ok(FORMATS[0]),
    }
}

pub(crate) fn dimensions(aspect: &str) -> Result<(u32, u32)> {
    let f = find(aspect)?;
    Ok((f.width, f.height))
}

pub(crate) fn check_layout(project: &Project, script: &Value, aspect: &str) -> Result<()> {
    if script["version"] == 2 {
        crate::scenes::validate_for_aspect(
            &project.root,
            script,
            crate::design::snapshot(project, crate::design::Kind::Look)?.as_ref(),
            crate::design::snapshot(project, crate::design::Kind::Brand)?.as_ref(),
            aspect,
        )?;
    }
    Ok(())
}

pub(crate) fn describe(value: &str) -> Result<Value> {
    Ok(report(find(value)?))
}

fn report(format: FilmFormat) -> Value {
    json!({"ok":true,"aspect_ratio":format.aspect_ratio,"width":format.width,"height":format.height})
}

pub fn current(project: &Project) -> Result<FilmFormat> {
    selected(&metadata(project)?)
}

pub fn inspect_or_set(project: &Project, ratio: Option<&str>) -> Result<Value> {
    let mut meta = metadata(project)?;
    let format = match ratio {
        Some(value) => {
            let format = find(value)?;
            if let Some(script) = crate::design::optional_json(&project.dir.join("script.json"))? {
                check_layout(project, &script, value)?;
            }
            meta["aspect_ratio"] = json!(format.aspect_ratio);
            project::write(&project.dir.join("film.json"), &meta)?;
            format
        }
        None => selected(&meta)?,
    };
    Ok(report(format))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_round_trip_preserves_library_metadata_and_recognizes_existing_shorts() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let project = Project::open(dir.path())?;
        assert_eq!(current(&project)?.aspect_ratio, "16:9");
        let path = dir.path().join("film.json");
        project::write(&path, &Value::Null)?;
        assert_eq!(current(&project)?.aspect_ratio, "16:9");
        let short = json!({"source_film_id":"old","aspect_ratio":"9:16"});
        project::write(&path, &json!({"short":short, "archived":false}))?;
        assert_eq!(current(&project)?.height, 1920);
        for f in FORMATS {
            inspect_or_set(&project, Some(f.aspect_ratio))?;
            assert_eq!(current(&project)?, f);
        }
        assert!(inspect_or_set(&project, Some("3:4")).is_err());
        assert_eq!(
            project::read(&path)?,
            json!({"short":short,"archived":false,"aspect_ratio":"4:5"})
        );
        Ok(())
    }
}
