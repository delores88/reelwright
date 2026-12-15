use crate::{Asset, Film, Project, disk, windows_ops};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

pub fn metadata(path: &Path) -> Result<Value> {
    let file = match disk::project_snapshot(path) {
        Ok(file) => file,
        Err(err)
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
        {
            return Ok(Value::Null);
        }
        Err(err) => return Err(err),
    };
    let mut buf = Vec::new();
    file.take(8_388_609).read_to_end(&mut buf)?;
    ensure!(
        buf.len() <= 8_388_608,
        "metadata is too large at {}",
        path.display()
    );
    Ok(
        serde_json::from_slice(buf.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&buf))
            .with_context(|| format!("invalid JSON at {}", path.display()))?,
    )
}

// Existing film folders can contain an incomplete hand edit. Optional display
// metadata stays absent until the user finishes that file.
fn display_metadata(path: &Path) -> Result<Value> {
    match metadata(path) {
        Err(e) if e.downcast_ref::<serde_json::Error>().is_some() => Ok(Value::Null),
        other => other,
    }
}

pub(crate) fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
pub fn is_film(dir: &Path) -> bool {
    FILM_MARKERS.iter().any(|name| {
        let path = dir.join(name);
        fs::symlink_metadata(&path).is_ok_and(|meta| {
            meta.is_file() && disk::cloud::eligible(&path, &meta).unwrap_or(false)
        })
    })
}
pub const FILM_MARKERS: [&str; 4] = ["brief.md", "script.json", "state.json", "film.json"];
fn modified(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |s| s.as_millis() as i64)
}
pub(crate) fn folders(dir: &Path) -> Result<Vec<PathBuf>> {
    let _pin = disk::ProjectDir::root(dir, false)?;
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.is_dir()
            && disk::cloud::eligible(&entry.path(), &meta)?
            && !entry.file_name().to_string_lossy().starts_with('.')
        {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}
fn label(value: &Value, field: &str) -> Option<String> {
    value
        .get(field)?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
pub(crate) fn project(dir: &Path) -> Result<Project> {
    let v = display_metadata(&dir.join("project.json"))?;
    Ok(Project {
        id: windows_ops::folder_id(dir)?,
        path: dir.to_owned(),
        name: label(&v, "name").unwrap_or_else(|| folder_name(dir)),
        color_tag: label(&v, "color_tag").or_else(|| label(&v, "color")),
        brand_kit: v.get("brand_kit").cloned().filter(|x| !x.is_null()),
        archived: v["archived"].as_bool().unwrap_or(false),
    })
}

struct Media {
    size: u64,
    modified: i64,
    files: BTreeMap<String, Asset>,
    poster: Option<String>,
    has_render: bool,
}
/// What the app derives from a film's files rather than the user's edits: the asset reader's cache (posters,
/// receipts) and its index, and the Edit panel's preview renders (`edit/previews/`, made when Preview is pressed
/// and named for the edit they show). Reading or previewing a film writes these, so they never count as its last edit.
fn derived(relative: &str) -> bool {
    let lower = relative.to_ascii_lowercase();
    ["asset-cache", "edit/previews"]
        .iter()
        .any(|d| lower.strip_prefix(d).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
        || lower == "asset-index.json"
}
/// The folders whose own time counts as an edit: the film's media (`assets/` and its bins). Adding a clip there
/// keeps the clip's old file time and taking one out leaves no file behind, so only the folder says it happened.
/// The app makes no scratch files there (the asset reader works in `asset-cache/` and the film's own folder).
/// No other folder's time counts: `edit/`, `out/` and the film's own folder change whenever the app makes a
/// preview folder, a cache or a scratch file in them, and their files' own times already say what was edited.
fn counted_folder(relative: &str) -> bool {
    let lower = relative.to_ascii_lowercase();
    lower == "assets" || lower.starts_with("assets/")
}
fn inspect_media(root: &Path) -> Result<Media> {
    let folder = modified(&fs::metadata(root)?);
    let mut found = Media {
        size: 0,
        // The film's own folder time changes whenever anything is made in it (a cache folder, a temporary file), so
        // it counts only for a film with nothing else in it; the times of its files and of its media folders count.
        modified: 0,
        has_render: false,
        files: BTreeMap::new(),
        poster: None,
    };
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let _pin = disk::ProjectDir::root(&dir, false)?;
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let leaf = entry.file_name();
            let leaf = leaf.to_string_lossy();
            if leaf.starts_with('.') || leaf == "!directory-anchor" {
                continue;
            }
            let meta = fs::symlink_metadata(&path)?;
            if !disk::cloud::eligible(&path, &meta)? {
                continue;
            }
            let relative = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            if meta.is_dir() {
                if counted_folder(&relative) {
                    found.modified = found.modified.max(modified(&meta));
                }
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            found.size = found.size.saturating_add(meta.len());
            if !derived(&relative) {
                found.modified = found.modified.max(modified(&meta));
            }
            let lower = relative.to_ascii_lowercase();
            let ext = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
            found.has_render |= lower.starts_with("render/") && ext == "mp4";
            if matches!(
                lower.as_str(),
                "poster.jpg" | "poster.png" | "poster.webp" | "out/poster.jpg" | "out/poster.png"
            ) {
                found.poster = Some(relative.clone());
            }
            let kind =
                if matches!(ext, "mp4" | "mov" | "webm" | "mkv") && lower.starts_with("cuts/") {
                    "cut"
                } else if matches!(ext, "mp4" | "mov" | "webm" | "mkv")
                    && (lower.starts_with("out/") || lower.starts_with("exports/"))
                {
                    "export"
                } else if ext == "wav" && lower.starts_with("recordings/") {
                    "recording"
                } else {
                    continue;
                };
            let sidecar = if kind == "recording" {
                display_metadata(&path.with_extension("json"))?
            } else {
                Value::Null
            };
            found.files.insert(
                relative.clone(),
                Asset {
                    kind: kind.into(),
                    path: relative,
                    name: leaf.into_owned(),
                    bytes: meta.len(),
                    modified: modified(&meta) / 1000,
                    label: label(&sidecar, "label"),
                    description: label(&sidecar, "description"),
                },
            );
        }
    }
    if found.modified == 0 {
        found.modified = folder;
    }
    Ok(found)
}
fn publications(dir: &Path) -> Result<Vec<Value>> {
    let root = dir.join("publishing/receipts");
    if !root.try_exists()? {
        return Ok(vec![]);
    }
    let _pin = disk::ProjectDir::root(&root, false)?;
    let mut results = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.extension().and_then(|v| v.to_str()) != Some("json") {
            continue;
        }
        let v = display_metadata(&path)?;
        if v["status"] == "published" && v["platform"].is_string() {
            let mut public = serde_json::Map::new();
            for key in ["platform", "post_id", "url", "published_at", "visibility"] {
                if let Some(text) = v[key].as_str() {
                    public.insert(key.into(), Value::String(text.into()));
                }
            }
            results.push(Value::Object(public));
        }
    }
    results.sort_by_cached_key(|r| r.to_string());
    Ok(results)
}
pub(crate) fn film(dir: &Path, parent: Option<&Project>) -> Result<Film> {
    let _pin = disk::ProjectDir::root(dir, false)?;
    anyhow::ensure!(is_film(dir), "this folder has no Reelwright film marker");
    let v = display_metadata(&dir.join("film.json"))?;
    let state = display_metadata(&dir.join("state.json"))?;
    let stages = &state["stages"];
    let pending = display_metadata(&dir.join(".rw-script-session.json"))?;
    let waits = |s: &str| {
        matches!(
            s,
            "awaiting_user" | "awaiting_review" | "needs_sign_in" | "failed"
        )
    };
    let needs_you = pending["status"].as_str().is_some_and(waits)
        || stages.as_object().is_some_and(|m| {
            m.values()
                .any(|item| item["status"].as_str().is_some_and(waits))
        });
    let media = inspect_media(dir)?;
    let published = publications(dir)?;
    let status = if !published.is_empty() {
        "Published".into()
    } else if stages["script"]["status"] == "awaiting_review" {
        "Script review".into()
    } else if let Some(status) = label(&v, "status") {
        status
    } else if let Some(cut) = media
        .files
        .values()
        .filter(|a| a.kind == "cut")
        .max_by_key(|a| a.modified)
    {
        Path::new(&cut.name)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else if stages["join"]["status"] == "done" || media.files.contains_key("out/film.mp4") {
        "Draft".into()
    } else {
        "Writing".into()
    };
    let timeline = if dir.join("voice").is_dir() {
        let _voice = disk::ProjectDir::root(&dir.join("voice"), false)?;
        display_metadata(&dir.join("voice/timeline.json"))?
    } else {
        Value::Null
    };
    let script = display_metadata(&dir.join("script.json"))?;
    let scenes = script["scenes"].as_array().map_or(0, Vec::len);
    let phase = if media.files.contains_key("out/film.mp4") {
        "made"
    } else if media.has_render {
        "rendered"
    } else if !timeline.is_null() {
        "voiced"
    } else if !script.is_null() {
        "script"
    } else {
        "writing"
    };
    let duration = stages["join"]["report"]["duration"]
        .as_f64()
        .or_else(|| v["duration_seconds"].as_f64())
        .or_else(|| timeline["duration"].as_f64())
        .filter(|d| d.is_finite() && *d >= 0.);
    let archived = parent.is_some_and(|p| p.archived) || v["archived"].as_bool().unwrap_or(false);
    Ok(Film {
        id: windows_ops::folder_id(dir)?,
        path: dir.to_path_buf(),
        name: folder_name(dir),
        project_id: parent.map(|p| p.id.clone()),
        project_name: parent.map(|p| p.name.clone()),
        status,
        needs_you,
        archived,
        duration_seconds: duration,
        edited: media.modified / 1000,
        edited_ms: media.modified as u64,
        phase: phase.into(),
        scenes,
        rendered_on: label(&stages["render"]["report"], "device")
            .or_else(|| label(&v, "rendered_on")),
        bytes: media.size,
        poster: media.poster,
        assets: media.files.into_values().collect(),
        published,
        tags: v["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s.as_str().map(String::from))
            .collect(),
    })
}

#[cfg(test)]
mod edited_tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::{Duration, SystemTime};

    fn age(path: &Path, by: Duration) -> Result<SystemTime> {
        let at = SystemTime::now() - by;
        fs::File::options().write(true).open(path)?.set_modified(at)?;
        Ok(at)
    }
    fn ms(at: SystemTime) -> u64 {
        at.duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
    }

    /// Opening a film reads its assets, which can write the asset cache (posters, receipts) and the asset index.
    /// None of that is an edit: the Library's "last edited" stays at the user's own last change (0.9.2 newcomer test).
    #[test]
    fn reading_a_films_assets_never_changes_its_last_edit() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let film_dir = temp.path().join("Film");
        fs::create_dir_all(film_dir.join("assets"))?;
        fs::write(film_dir.join("brief.md"), "A film")?;
        fs::write(film_dir.join("assets/clip.mp4"), b"clip")?;
        let edited = age(&film_dir.join("brief.md"), Duration::from_secs(9 * 86_400))?;
        age(&film_dir.join("assets/clip.mp4"), Duration::from_secs(10 * 86_400))?;
        let assets_dir = fs::File::options().write(true).custom_flags(0x0200_0000).open(film_dir.join("assets"))?;
        assets_dir.set_modified(SystemTime::now() - Duration::from_secs(10 * 86_400))?;
        drop(assets_dir);
        // What a read of the assets writes, today.
        fs::create_dir_all(film_dir.join("asset-cache/abc"))?;
        fs::write(film_dir.join("asset-cache/abc/poster.jpg"), b"jpg")?;
        fs::write(film_dir.join("asset-cache/abc/analysis-video.json"), b"{}")?;
        fs::write(film_dir.join("asset-index.json"), b"{}")?;
        let film = film(&film_dir, None)?;
        assert_eq!(film.edited_ms, ms(edited), "the asset cache counted as an edit");
        // A real edit still counts.
        fs::write(film_dir.join("script.json"), "{}")?;
        let now = ms(fs::metadata(film_dir.join("script.json"))?.modified()?);
        assert_eq!(super::film(&film_dir, None)?.edited_ms, now);
        Ok(())
    }

    fn age_folder(path: &Path, days: u64) -> Result<()> {
        let dir = fs::File::options().write(true).custom_flags(0x0200_0000).open(path)?;
        dir.set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))?;
        Ok(())
    }
    /// A film last edited nine days ago, with an edit, a preview of it, a clip and an export, every time set back.
    fn old_film(root: &Path) -> Result<(PathBuf, u64)> {
        let dir = root.join("Film");
        for sub in ["assets", "edit/previews", "out", "asset-cache/abc"] {
            fs::create_dir_all(dir.join(sub))?;
        }
        let files = ["brief.md", "assets/clip.mp4", "edit/timeline.json", "edit/previews/preview-old.mp4", "out/timeline-1.mp4", "asset-cache/abc/poster.jpg", "asset-index.json"];
        for (i, file) in files.iter().enumerate() {
            fs::write(dir.join(file), "x")?;
            age(&dir.join(file), Duration::from_secs((10 + i as u64) * 86_400))?;
        }
        let edited = age(&dir.join("edit/timeline.json"), Duration::from_secs(9 * 86_400))?;
        for sub in ["assets", "edit/previews", "edit", "out", "asset-cache/abc", "asset-cache"] {
            age_folder(&dir.join(sub), 12)?;
        }
        age_folder(&dir, 12)?;
        Ok((dir, ms(edited)))
    }
    fn moved(change: impl Fn(&Path) -> Result<()>) -> Result<bool> {
        let temp = tempfile::tempdir()?;
        let (dir, edited) = old_film(temp.path())?;
        assert_eq!(film(&dir, None)?.edited_ms, edited, "the fixture's own last edit");
        change(&dir)?;
        Ok(film(&dir, None)?.edited_ms != edited)
    }

    /// Pressing Preview renders `edit/previews/preview-<edit>.mp4` and clears the earlier one. The edit is the
    /// same edit, so an old film that is only previewed keeps its "last edited" (0.9.2 review).
    #[test]
    fn a_preview_render_is_not_an_edit() -> Result<()> {
        assert!(!moved(|d| {
            fs::write(d.join("edit/previews/preview-new.mp4"), "new")?;
            Ok(fs::remove_file(d.join("edit/previews/preview-old.mp4"))?)
        })?, "a second preview render counted as an edit");
        assert!(!moved(|d| {
            fs::remove_dir_all(d.join("edit/previews"))?;
            age_folder(&d.join("edit"), 12)?;
            fs::create_dir_all(d.join("edit/previews"))?;
            Ok(fs::write(d.join("edit/previews/preview-new.mp4"), "new")?)
        })?, "a first preview render (edit/previews made) counted as an edit");
        // A file beside the previews folder that only looks like it still counts.
        assert!(moved(|d| Ok(fs::write(d.join("edit/previews.json"), "{}")?))?);
        Ok(())
    }

    /// A scratch file made and removed in the film's own folder, in `edit/` or in `out/` leaves only a folder
    /// time behind, and that is not an edit.
    #[test]
    fn a_scratch_file_made_and_removed_is_not_an_edit() -> Result<()> {
        for folder in ["", "edit", "out"] {
            assert!(!moved(|d| {
                fs::write(d.join(folder).join("x.tmp"), "t")?;
                Ok(fs::remove_file(d.join(folder).join("x.tmp"))?)
            })?, "a scratch file in {folder:?} counted as an edit");
        }
        Ok(())
    }

    /// What the user does to the film still counts: a saved edit, a setting, an export, and media added (even
    /// with an old file time, as a copy keeps it) or taken out.
    #[test]
    fn the_users_own_changes_still_count() -> Result<()> {
        assert!(moved(|d| Ok(fs::write(d.join("edit/timeline.json"), "{\"a\":1}")?))?, "a saved edit");
        assert!(moved(|d| Ok(fs::write(d.join("film.json"), "{}")?))?, "a setting");
        assert!(moved(|d| Ok(fs::write(d.join("out/timeline-2.mp4"), "v")?))?, "an export");
        assert!(moved(|d| {
            fs::write(d.join("assets/new.mp4"), "n")?;
            age(&d.join("assets/new.mp4"), Duration::from_secs(30 * 86_400))?;
            Ok(())
        })?, "a clip added with an old file time");
        assert!(moved(|d| Ok(fs::remove_file(d.join("assets/clip.mp4"))?))?, "a clip taken out");
        Ok(())
    }
}
