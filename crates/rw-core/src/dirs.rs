//! Keep the same Windows directory objects pinned while child processes use their paths.
#[allow(dead_code)]
#[path = "../../rw-components/src/disk.rs"]
pub(crate) mod disk;

use anyhow::{Context, Result, ensure};
use disk::ProjectDir as Dir;
use std::{collections::BTreeMap, fs, io::ErrorKind, path::Path};

/// Keep an admitted engine executable stable while its film uses it.
pub fn pin_sidecar(path: &Path, name: &str) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
    // Cargo hard-links the release binary to its deps artifact. Windows share
    // modes on the open file object protect its bytes through every hard link.
    let pin = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .with_context(|| format!("pin {name} at {}", path.display()))?;
    let metadata = pin.metadata()?;
    ensure!(
        metadata.is_file() && disk::cloud::plain_handle(&pin)?,
        "invalid sidecar file for {name}"
    );
    Ok(pin)
}

const OUTPUT_DIRS: &[(&str, &str)] = &[
    ("", "handoffs"),
    ("", "voice"),
    ("voice", "takes"),
    ("voice", "scenes"),
    ("", "render"),
    ("", "out"),
];

/// Preflight every existing generated directory before starting even the writer.
/// Create the missing narration/render paths only after the review gate opens.
pub struct Outputs(BTreeMap<String, Dir>);

impl Outputs {
    pub(crate) fn open(root: &Dir) -> Result<Self> {
        let mut result = Self(BTreeMap::from([(String::new(), root.clone())]));
        result.pin(false, true)?;
        Ok(result)
    }

    /// Recheck existing directories before retrying a paid writer, without
    /// creating output directories or publication anchors before admission.
    pub fn check_for_retry(project: &crate::project::Project) -> Result<()> {
        Self(BTreeMap::from([(String::new(), project.root.clone())])).pin(false, false)
    }

    pub fn prepare_render(&mut self) -> Result<()> {
        self.pin(true, true)
    }

    fn pin(&mut self, create_all: bool, for_publish: bool) -> Result<()> {
        for &(parent, name) in OUTPUT_DIRS {
            let key = if parent.is_empty() {
                name.to_owned()
            } else {
                format!("{parent}/{name}")
            };
            if self.0.contains_key(&key) {
                continue;
            }
            let Some(ancestor) = self.0.get(parent) else {
                continue;
            };
            let create = create_all || (for_publish && name == "handoffs");
            if !create {
                match fs::symlink_metadata(ancestor.path().join(name)) {
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    result => {
                        result?;
                    }
                }
            }
            let dir = ancestor.sub(Path::new(name), create)?;
            let held = if for_publish { dir.for_publish()? } else { dir };
            for entry in fs::read_dir(held.path())? {
                let entry = entry?;
                let path = entry.path();
                let meta = fs::symlink_metadata(&path)?;
                ensure!(
                    disk::cloud::eligible(&path, &meta)?,
                    "unsafe project entry {}",
                    path.display()
                );
                if meta.is_file() && entry.file_name() != "!directory-anchor" {
                    disk::project_inspect(&path)?;
                }
            }
            self.0.insert(key, held);
        }
        Ok(())
    }
}

pub fn check_file_if_present(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => {
            result?;
            disk::project_snapshot(path)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Project, write};
    use serde_json::json;
    use std::process::Command;

    #[test]
    fn rejects_existing_junction_before_child_or_publication() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let project = scratch.path().join("project");
        let outside = scratch.path().join("inert");
        fs::create_dir(&project)?;
        fs::create_dir(&outside)?;
        let sentinel = outside.join("sentinel.txt");
        fs::write(&sentinel, b"inert fixture")?;
        // All operands are fixed names relative to the private fixture directory.
        let link = Command::new("cmd.exe")
            .current_dir(scratch.path())
            .args(["/d", "/c", "mklink", "/j", "project\\out", "inert"])
            .output()?;
        ensure!(link.status.success(), "cannot prepare junction fixture");
        let p = Project::open(&project)?;
        let error = Outputs::open(&p.root)
            .err()
            .expect("junction was accepted")
            .to_string();
        assert!(error.contains("unsafe directory"), "{error}");
        assert_eq!(fs::read(&sentinel)?, b"inert fixture");
        assert_eq!(fs::read_dir(&outside)?.count(), 1);
        Ok(())
    }

    #[test]
    fn rejects_a_shared_output_file() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let project = scratch.path().join("project");
        fs::create_dir_all(project.join("render"))?;
        let sentinel = scratch.path().join("sentinel");
        fs::write(&sentinel, b"fixture")?;
        fs::hard_link(&sentinel, project.join("render/s01.json"))?;
        let p = Project::open(&project)?;
        let error = Outputs::open(&p.root)
            .err()
            .expect("shared output was accepted");
        assert!(error.to_string().contains("hard-linked file"));
        assert_eq!(fs::read(sentinel)?, b"fixture");
        Ok(())
    }

    #[test]
    fn held_output_directories_allow_publication_and_refuse_rename() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let project = scratch.path().join("project");
        fs::create_dir(&project)?;
        let p = Project::open(&project)?;
        let mut outputs = Outputs::open(&p.root)?;
        assert!(!project.join("voice").exists());
        outputs.prepare_render()?;
        for name in [
            "handoffs",
            "voice",
            "voice/takes",
            "voice/scenes",
            "render",
            "out",
        ] {
            let dir = project.join(name);
            write(&dir.join("receipt.json"), &json!({"complete": true}))?;
            assert!(
                fs::rename(&dir, project.join("moved")).is_err(),
                "{name} was movable"
            );
        }
        drop(outputs);
        fs::rename(project.join("render"), project.join("moved"))?;
        Ok(())
    }

    #[test]
    fn stage_mutations_share_one_lock_and_require_the_child_revision() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let project = scratch.path();
        let mut p = Project::open(project)?;
        assert!(rw_agents::film::lock_stage(project).is_err());
        let script = project.join("script.json");
        let report = p.delegate_writer(|_| {
            let _writer = rw_agents::film::lock_stage(project)?;
            fs::write(&script, b"one")?;
            Ok(json!({"script_sha256": crate::project::project_hash(&script)?}))
        })?;
        assert!(report["script_sha256"].is_string());
        assert!(rw_agents::film::lock_stage(project).is_err());
        let error = p
            .delegate_writer(|_| {
                fs::write(&script, b"two")?;
                Ok(report)
            })
            .unwrap_err();
        assert!(error.to_string().contains("script changed"));
        Ok(())
    }
}
