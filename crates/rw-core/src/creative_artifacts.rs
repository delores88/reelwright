//! Discover the creative session's files independently of provider announcements.
//! A session baseline hides unchanged source assets; a separate per-turn baseline
//! attributes new and edited files to the completed turn.
use crate::{
    assets::valid_component,
    creative_files::{open_project_file, safe_relative},
    dirs::disk::{self, ProjectDir},
    project,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    time::UNIX_EPOCH,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileBasicInfo,
    GetFileInformationByHandle, GetFileInformationByHandleEx,
};

const MANIFEST: &str = "out/artifacts.json";
const STATE: &str = ".reelwright/creative";
const FLAGS: &str = "artifact-flags.json";
const MAX_TEXT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub bytes: u64,
    pub modified_ns: u64,
    pub identity: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Inventory(pub BTreeMap<String, Stamp>);

impl Inventory {
    /// Existing file paths a provider created or changed since an earlier inventory.
    pub fn changed_paths(&self, earlier: &Inventory) -> Vec<String> {
        self.0
            .iter()
            .filter(|(p, s)| earlier.0.get(*p) != Some(*s))
            .map(|(p, _)| p.clone())
            .collect()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Artifact {
    pub path: String,
    pub title: String,
    pub kind: &'static str,
    pub bytes: u64,
    pub modified_ms: u64,
    pub pinned: bool,
    pub final_artifact: bool,
    pub changed: bool,
    pub order: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct TextPreview {
    pub text: String,
    pub truncated: bool,
}

fn excluded(name: &str) -> bool {
    name.starts_with('.')
        || !valid_component(name)
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "node_modules" | "target" | "__pycache__" | "venv"
        )
}

fn artifact_path(path: &str) -> bool {
    safe_relative(path)
        && !path.eq_ignore_ascii_case(MANIFEST)
        && path.split('/').all(|s| !excluded(s))
}

fn kind(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "md" | "markdown" => "markdown",
        "json" | "jsonl" | "geojson" => "json",
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "ppt" | "pptx" | "ods" | "xls" | "xlsx" => {
            "document"
        }
        "txt" | "csv" | "tsv" | "yaml" | "yml" | "toml" | "xml" | "ini" | "html" | "htm"
        | "css" | "js" | "jsx" | "ts" | "tsx" | "py" | "rs" | "c" | "cpp" | "h" | "sh" | "ps1"
        | "srt" | "vtt" => "text",
        _ => match crate::assets::source_kind(path) {
            "photo" | "logo" => "image",
            "video" => "video",
            "audio" => "audio",
            _ => "file",
        },
    }
}

fn stamp(file: &File) -> Result<Stamp> {
    let meta = file.metadata()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut basic = FILE_BASIC_INFO::default();
    let handle = file.as_raw_handle();
    // SAFETY: the file owns this handle and both output buffers have the appropriate Win32 layout.
    unsafe {
        if GetFileInformationByHandle(handle, &mut info) == 0
            || GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                (&mut basic as *mut FILE_BASIC_INFO).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            ) == 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    let modified_ns = meta
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64;
    // Replacing a file can preserve its size and last-write time; an in-place
    // edit can restore its timestamp. The file id and change time distinguish both.
    let identity = format!(
        "{:08x}-{:08x}{:08x}-{:016x}",
        info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow, basic.ChangeTime
    );
    Ok(Stamp {
        bytes: meta.len(),
        modified_ns,
        identity,
    })
}

/// No hydration or file-content hashing during periodic discovery.
pub fn inventory(project: &Path) -> Result<Inventory> {
    let root = ProjectDir::root(project, false)?;
    let mut files = BTreeMap::new();
    let mut stack = vec![(String::new(), root)];
    while let Some((prefix, dir)) = stack.pop() {
        for entry in fs::read_dir(dir.path())? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|s| !excluded(s)) else {
                continue;
            };
            let path = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            if path.eq_ignore_ascii_case(MANIFEST) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if !disk::cloud::eligible(&entry.path(), &meta).unwrap_or(false) {
                continue;
            }
            if meta.is_dir() {
                if let Ok(child) = dir.sub(Path::new(name), false) {
                    stack.push((path, child));
                }
            } else {
                let mut options = fs::OpenOptions::new();
                options
                    .access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
                if let Ok(file) = disk::checked_regular(options, &entry.path(), true, false) {
                    files.insert(path, stamp(&file)?);
                }
            }
        }
    }
    Ok(Inventory(files))
}

/// Return the checked handle for preview/download or for locating a selected
/// file. The caller must consume this handle when serving file bytes.
pub fn open_artifact(project: &Path, path: &str) -> Result<File> {
    ensure!(artifact_path(path), "Choose a project artifact.");
    open_project_file(project, path)
}

pub fn text_preview(project: &Path, path: &str) -> Result<TextPreview> {
    ensure!(
        matches!(kind(path), "text" | "markdown" | "json"),
        "This artifact has no text preview."
    );
    let file = open_artifact(project, path)?;
    let mut bytes = Vec::new();
    file.take((MAX_TEXT_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_TEXT_BYTES;
    bytes.truncate(MAX_TEXT_BYTES);
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        let mut words: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|v| {
                if little {
                    u16::from_le_bytes([v[0], v[1]])
                } else {
                    u16::from_be_bytes([v[0], v[1]])
                }
            })
            .collect();
        if truncated && words.last().is_some_and(|n| (0xd800..=0xdbff).contains(n)) {
            words.pop();
        }
        String::from_utf16_lossy(&words)
    } else {
        let mut data = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        if truncated
            && let Err(e) = std::str::from_utf8(data)
            && e.error_len().is_none()
        {
            data = &data[..e.valid_up_to()];
        }
        String::from_utf8_lossy(data).into_owned()
    };
    Ok(TextPreview { text, truncated })
}

#[derive(Default, Deserialize, Serialize)]
struct Flags {
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    final_artifact: bool,
}

fn absent(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
}

fn read_flags(state: &ProjectDir) -> Result<BTreeMap<String, Flags>> {
    match disk::project_snapshot(&state.path().join(FLAGS)) {
        Ok(file) => Ok(serde_json::from_reader(file)?),
        Err(e) if absent(&e) => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

pub fn set_flags(
    project: &Path,
    path: &str,
    pinned: Option<bool>,
    final_artifact: Option<bool>,
) -> Result<()> {
    let _file = open_artifact(project, path)?;
    let root = ProjectDir::root(project, false)?;
    let state = root.sub(Path::new(STATE), true)?.for_publish()?;
    let lock = disk::project_regular(&state.path().join("artifact-flags.lock"), true, false, true)?;
    lock.lock()?;
    let mut all = read_flags(&state)?;
    let key = path.to_lowercase();
    let meta = all.entry(key.clone()).or_default();
    if let Some(value) = pinned {
        meta.pinned = value;
    }
    if let Some(value) = final_artifact {
        meta.final_artifact = value;
    }
    if !meta.pinned && !meta.final_artifact {
        all.remove(&key);
    }
    project::write(&state.path().join(FLAGS), &all)
}

#[derive(Deserialize)]
struct Manifest {
    artifacts: Vec<Named>,
}
#[derive(Deserialize)]
struct Named {
    path: String,
    title: Option<String>,
}

/// A provider may publish without a manifest, or be halfway through replacing
/// one. Titles and order are optional hints over the admitted inventory.
fn named(project: &Path, files: &Inventory) -> BTreeMap<String, (usize, Option<String>)> {
    let mut entries = BTreeMap::new();
    let Ok(file) = open_project_file(project, MANIFEST) else {
        return entries;
    };
    const MAX: usize = 512 * 1024;
    let mut bytes = Vec::new();
    if file.take((MAX + 1) as u64).read_to_end(&mut bytes).is_err() || bytes.len() > MAX {
        return entries;
    }
    let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes) else {
        return entries;
    };
    for (index, item) in manifest.artifacts.into_iter().enumerate() {
        if !artifact_path(&item.path) {
            continue;
        }
        let path = if files.0.contains_key(&item.path) {
            item.path
        } else {
            format!("out/{}", item.path)
        };
        if files.0.contains_key(&path) {
            entries
                .entry(path)
                .or_insert((index, item.title.filter(|s| !s.trim().is_empty())));
        }
    }
    entries
}

pub fn list(project: &Path, baseline: &Inventory) -> Result<Vec<Artifact>> {
    let files = inventory(project)?;
    let named = named(project, &files);
    let root = ProjectDir::root(project, false)?;
    let flags = match root.sub(Path::new(STATE), false) {
        Ok(state) => read_flags(&state)?,
        Err(e) if absent(&e) => BTreeMap::new(),
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for (path, stamp) in files.0 {
        let changed = baseline.0.get(&path) != Some(&stamp);
        let key = path.to_lowercase();
        let tags = flags.get(&key);
        let name = named.get(&path);
        if !changed
            && !key.starts_with("out/")
            && !key.starts_with("work/")
            && tags.is_none()
            && name.is_none()
        {
            continue;
        }
        let title = name
            .and_then(|(_, title)| title.clone())
            .unwrap_or_else(|| path.rsplit('/').next().unwrap().to_owned());
        found.push(Artifact {
            title,
            kind: kind(&path),
            order: name.map(|(index, _)| *index),
            path,
            bytes: stamp.bytes,
            modified_ms: stamp.modified_ns / 1_000_000,
            changed,
            pinned: tags.is_some_and(|t| t.pinned),
            final_artifact: tags.is_some_and(|t| t.final_artifact),
        });
    }
    found.sort_by(|a, b| {
        a.order
            .unwrap_or(usize::MAX)
            .cmp(&b.order.unwrap_or(usize::MAX))
            .then_with(|| b.modified_ms.cmp(&a.modified_ms))
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_turn_artifacts_beyond_work_and_orders_optional_manifest_entries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        crate::creative_files::prepare(root)?;
        fs::write(root.join("assets/source.jpg"), b"source")?;
        fs::write(root.join("work/old.mp3"), b"song")?;
        let before = inventory(root)?;
        fs::create_dir(root.join("stage"))?;
        fs::write(root.join("stage/story.md"), b"## Scene one")?;
        fs::write(root.join("out/master.webm"), b"movie")?;
        fs::create_dir(root.join("node_modules"))?;
        fs::write(root.join("node_modules/internal.md"), b"internal")?;
        fs::write(root.join(MANIFEST),br#"{"artifacts":[{"path":"master.webm","title":"Master cut"},{"path":"stage/story.md","title":"Script"}]}"#)?;
        let visible = list(root, &before)?;
        assert_eq!(
            visible
                .iter()
                .map(|f| (f.title.as_str(), f.kind, f.changed))
                .collect::<Vec<_>>(),
            [
                ("Master cut", "video", true),
                ("Script", "markdown", true),
                ("old.mp3", "audio", false)
            ]
        );
        assert_eq!(
            inventory(root)?.changed_paths(&before),
            ["out/master.webm", "stage/story.md"]
        );
        set_flags(root, "stage/story.md", Some(true), Some(true))?;
        fs::write(root.join(MANIFEST), "{")?; // A file still being written cannot hide discovered files.
        let next = inventory(root)?;
        let visible = list(root, &next)?;
        let story = visible.iter().find(|f| f.path == "stage/story.md").unwrap();
        assert!(story.pinned && story.final_artifact && !story.changed);
        assert_eq!(text_preview(root, "stage/story.md")?.text, "## Scene one");
        assert!(open_artifact(root, "node_modules/internal.md").is_err());
        assert!(open_artifact(root, ".reelwright/creative/artifact-flags.json").is_err());
        assert!(open_artifact(root, "stage/../assets/source.jpg").is_err());
        Ok(())
    }

    #[test]
    fn text_previews_are_bounded_and_flags_do_not_admit_hardlinks() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("film");
        fs::create_dir(&root)?;
        crate::creative_files::prepare(&root)?;
        let large = format!("{}é", "x".repeat(MAX_TEXT_BYTES - 1));
        fs::write(root.join("work/large.md"), large)?;
        let checked = text_preview(&root, "work/large.md")?;
        assert!(checked.truncated);
        assert_eq!(checked.text.len(), MAX_TEXT_BYTES - 1);
        let outside = tmp.path().join("outside.md");
        fs::write(&outside, b"outside")?;
        fs::hard_link(outside, root.join("work/linked.md"))?;
        assert!(set_flags(&root, "work/linked.md", Some(true), None).is_err());
        assert!(!inventory(&root)?.0.contains_key("work/linked.md"));
        Ok(())
    }
}
