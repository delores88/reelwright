//! Present the existing narrator with the spoken subset of a mixed timeline.
use crate::{
    assets::valid_component,
    dirs::{Outputs, check_file_if_present, disk},
    project::{self, Project},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::{self, Seek},
    path::Path,
};

pub fn validate(project: &Project, script: &Value) -> Result<()> {
    crate::scenes::validate_project_script(project, script)
}

/// Keep the narrator's normal cache in the film. Publish its checked scene WAVs and timeline
/// into the existing film locations only once synthesis finishes.
pub struct SpokenProject {
    dir: disk::ProjectDir,
    voice: disk::ProjectDir,
    _outputs: Outputs,
}

fn copy_file(source: &Path, folder: &disk::ProjectDir, name: &str) -> Result<()> {
    ensure!(valid_component(name), "Invalid narrator output filename.");
    let (mut pin, hash) = project::pin_hashed(source)?;
    let destination = folder.path().join(name);
    if destination.try_exists()? && project::project_hash(&destination)? == hash {
        return Ok(());
    }
    pin.rewind()?;
    let mut temp = tempfile::NamedTempFile::new_in(folder.path())?;
    io::copy(&mut pin, &mut temp)?;
    temp.as_file().sync_all()?;
    check_file_if_present(&destination)?;
    temp.persist(destination)?;
    Ok(())
}

fn copy_takes(source: &disk::ProjectDir, to: &disk::ProjectDir) -> Result<()> {
    for entry in fs::read_dir(source.path())? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().context("Invalid take filename.")?;
        if !name.starts_with("take-") || !(name.ends_with(".wav") || name.ends_with(".json")) {
            continue;
        }
        copy_file(&entry.path(), to, name)?;
    }
    Ok(())
}

impl SpokenProject {
    pub fn open(p: &Project, script: &Value) -> Result<Self> {
        let voice = p.root.sub(Path::new("voice"), true)?.for_publish()?;
        let dir = voice.sub(Path::new("composition"), true)?.for_publish()?;
        let mut outputs = Outputs::open(&dir)?;
        outputs.prepare_render()?;
        let file = dir.path().join("script.json");
        check_file_if_present(&file)?;
        project::write(&file, script)?;
        let base = voice.sub(Path::new("takes"), true)?;
        let projected = dir.sub(Path::new("voice/takes"), true)?.for_publish()?;
        copy_takes(&base, &projected)?;
        Ok(Self {
            dir,
            voice,
            _outputs: outputs,
        })
    }
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    pub fn publish(&self, ids: &[String]) -> Result<()> {
        let source = self.dir.sub(Path::new("voice/scenes"), false)?;
        let scenes = self.voice.sub(Path::new("scenes"), true)?.for_publish()?;
        for id in ids {
            let name = format!("{id}.wav");
            copy_file(&source.path().join(&name), &scenes, &name)?;
        }
        let takes = self.voice.sub(Path::new("takes"), true)?.for_publish()?;
        copy_takes(&self.dir.sub(Path::new("voice/takes"), false)?, &takes)?;
        copy_file(
            &self.dir.path().join("voice/timeline.json"),
            &self.voice,
            "timeline.json",
        )
    }
}
