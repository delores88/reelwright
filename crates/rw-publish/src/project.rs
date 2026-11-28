use crate::{Draft, Result, disk};
use anyhow::{Context, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// The same pinned file is hashed and read for transfer. Reelwright's directory
/// helper holds its ancestors and rejects reparse points and hard links.
pub(crate) struct Media {
    pub root: disk::Dir,
    _out: disk::Dir,
    pub file: File,
    pub bytes: u64,
    pub sha256: String,
}

/// Query only the drive root before any project file or directory is opened.
pub(crate) fn local_path(project: &Path) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    local_path_with(project, |root| {
        let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
        unsafe { GetDriveTypeW(wide.as_ptr()) }
    })
}

fn local_path_with(project: &Path, drive_type: impl FnOnce(&Path) -> u32) -> Result<PathBuf> {
    use std::path::{Component, Prefix};
    let path = std::path::absolute(project)?;
    ensure!(
        matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
        "select a local film project"
    );
    let root = path.ancestors().last().context("missing drive root")?;
    ensure!(
        matches!(drive_type(root), 2 | 3 | 5 | 6),
        "choose a local volume"
    );
    Ok(path)
}

#[cfg(test)]
mod volume_tests {
    use super::*;
    #[test]
    fn mapped_and_unc_paths_refused_before_open() {
        let path = Path::new("Q:/film/out");
        for kind in [0, 1, 4] {
            assert!(
                local_path_with(path, |root| {
                    assert_eq!(root, Path::new("Q:/"));
                    kind
                })
                .is_err()
            );
        }
        assert!(
            local_path_with(Path::new(r"\\fixture\share\film"), |_| panic!(
                "UNC drive queried"
            ))
            .is_err()
        );
    }
}

impl Media {
    pub fn open(project: &Path, name: &str) -> Result<Self> {
        let absolute = local_path(project)?;
        ensure!(
            name.len() <= 160
                && !name.starts_with('.')
                && name.to_ascii_lowercase().ends_with(".mp4")
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b)),
            "select an MP4 basename inside the film's out folder"
        );
        let stem = name
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !["COM", "LPT"].iter().any(|p| stem
                    .strip_prefix(*p)
                    .is_some_and(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit())),
            "reserved video basename"
        );
        let root = disk::Dir::root(&absolute, false)?;
        let out = root.sub(Path::new("out"), false)?;
        let mut file = disk::regular(&out.path().join(name), false, false, false)?;
        let bytes = file.metadata()?.len();
        ensure!(bytes >= 12, "empty or truncated video");
        let mut header = [0; 12];
        file.read_exact(&mut header)?;
        ensure!(&header[4..8] == b"ftyp", "expected an MP4 container");
        file.rewind()?;
        let mut digest = Sha256::new();
        io::copy(&mut file, &mut digest)?;
        file.rewind()?;
        let sha256 = hex::encode(digest.finalize());
        // A prepared LinkedIn variant can be reopened later by a review or guided export.
        if let Some(expected) = name.strip_prefix("linkedin-").and_then(|s| s.strip_suffix(".mp4"))
            && expected.len() == 64 && expected.bytes().all(|c| c.is_ascii_hexdigit()) {
            ensure!(expected == sha256, "the prepared LinkedIn video has changed; prepare it again");
        }
        Ok(Self {
            root,
            _out: out,
            file,
            bytes,
            sha256,
        })
    }
}

pub(crate) fn receipt(root: &disk::Dir, id: &str, value: &Value) -> Result<()> {
    let dir = root
        .sub(Path::new("publishing/receipts"), true)?
        .for_publish()?;
    let file = dir.path().join(format!("{id}.json"));
    let mut tmp = tempfile::NamedTempFile::new_in(dir.path())?;
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.as_file().sync_all()?;
    tmp.persist(&file)
        .context("save confirmed publication receipt")?;
    Ok(())
}

pub fn manual_export(project: &Path, draft: &Draft) -> Result<Value> {
    draft.validate()?;
    let mut media = Media::open(project, &draft.video)?;
    let id = Uuid::new_v4().to_string();
    let relative = PathBuf::from("publishing/manual").join(id);
    let dir = media.root.sub(&relative, true)?;
    let mut file = disk::regular(&dir.path().join("video.mp4"), true, true, false)?;
    io::copy(&mut media.file, &mut file)?;
    file.sync_all()?;
    let mut caption = disk::regular(&dir.path().join("caption.txt"), true, true, false)?;
    write!(caption, "{}\n\n{}", draft.title, draft.caption)?;
    caption.sync_all()?;
    Ok(
        json!({"status":"manual_export","directory":relative,"video":"video.mp4","caption":"caption.txt",
        "video_sha256":media.sha256,"platform":draft.platform,"official_composer":draft.platform.composer()}),
    )
}
