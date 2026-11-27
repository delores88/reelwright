//! Pin the exact local scene package before passing it to the existing bridge transfer.
use crate::{
    JobInput,
    error::{BridgeError, Result},
    protocol::{self, InputFile, JobSpec, safe_file_name},
};
use serde_json::Value;
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

/// Hold a regular plan input or plain directory by identity through dispatch and execution.
pub fn pin_plan_entry(path: &Path, dir: bool) -> Option<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const SHARE_READ: u32 = 1;
        const SHARE_WRITE: u32 = 2;
        // Keep directories in place while allowing the renderer to publish children.
        options
            .custom_flags(OPEN_REPARSE_POINT | if dir { BACKUP_SEMANTICS } else { 0 })
            .share_mode(if dir {
                SHARE_READ | SHARE_WRITE
            } else {
                SHARE_READ
            });
    }
    let file = options.open(path).ok()?;
    let meta = file.metadata().ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    #[cfg(not(windows))]
    if std::fs::symlink_metadata(path)
        .ok()?
        .file_type()
        .is_symlink()
    {
        return None;
    }
    ((dir && meta.is_dir()) || (!dir && meta.is_file())).then_some(file)
}

pub(crate) struct Upload {
    pub capability: String,
    document: Value,
    _pins: Vec<File>,
}

impl Upload {
    pub fn open(spec: &JobSpec, inputs: &[JobInput]) -> Result<Self> {
        let invalid = || {
            BridgeError::local("The compositor package and its declared inputs must match.")
                .proving_nothing_ran()
        };
        let (motion, ffmpeg) = protocol::render_plan::runtimes(spec).ok_or_else(invalid)?;
        let input = inputs
            .iter()
            .find(|i| i.name == "plan.json")
            .ok_or_else(invalid)?;
        let mut pins = vec![pin_plan_entry(&input.dir, true).ok_or_else(invalid)?];
        for item in inputs {
            if item.dir != input.dir || !safe_file_name(&item.name) {
                return Err(invalid());
            }
            pins.push(pin_plan_entry(&item.dir.join(&item.name), false).ok_or_else(invalid)?);
        }
        let file = File::open(input.dir.join("plan.json")).map_err(|_| invalid())?;
        if file.metadata().map_err(|_| invalid())?.len() > protocol::render_plan::MAX_PLAN_BYTES {
            return Err(invalid());
        }
        let document: Value = serde_json::from_reader(file).map_err(|_| invalid())?;
        if document["motion_sha256"] != motion || document["ffmpeg_sha256"] != ffmpeg {
            return Err(invalid());
        }
        Ok(Self {
            capability: protocol::render_plan::capability(motion, ffmpeg),
            document,
            _pins: pins,
        })
    }

    pub fn check_inventory(&self, manifest: &[InputFile]) -> Result<()> {
        if protocol::render_plan::inventory(&self.document, manifest) {
            Ok(())
        } else {
            Err(
                BridgeError::local("A staged file differs from the scene plan.")
                    .proving_nothing_ran(),
            )
        }
    }
}
