//! The fixed Charlotte preset shipped beside the native programs.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

pub const RELATIVE: &str = "assets/voice/charlotte.preset.json";
const LENGTH: u64 = 5642;
const SHA256: &str = "b5f1a7d532b9a9003fe175ef97043abe2a787ff3076f6fbd59d5f1c0788849e7";

/// A held, already verified packaged file or an explicit caller-supplied override.
pub struct Anchor {
    pub path: PathBuf,
    _pins: Vec<File>,
}

pub fn beside_executable() -> Result<PathBuf> {
    std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .context("installed executable has no parent")
}

pub fn bundled(dir: &Path) -> Result<Anchor> {
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const REPARSE: u32 = 0x400;
    let path = std::path::absolute(dir)?.join(RELATIVE);
    let parent = path.parent().context("missing preset directory")?;
    let mut pins = Vec::new();
    for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let f = OpenOptions::new()
            .read(true)
            .share_mode(3)
            .custom_flags(OPEN_REPARSE_POINT | BACKUP_SEMANTICS)
            .open(dir)
            .with_context(|| {
                format!(
                    "opening bundled Charlotte preset directory {}",
                    dir.display()
                )
            })?;
        let meta = f.metadata()?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & REPARSE == 0,
            "unsafe packaged voice directory"
        );
        pins.push(f);
    }
    let mut f = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(&path)
        .with_context(|| format!("opening bundled Charlotte preset {}", path.display()))?;
    let meta = f.metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & REPARSE == 0 && meta.len() == LENGTH,
        "bundled Charlotte preset has an invalid file type or length"
    );
    let mut bytes = Vec::with_capacity(LENGTH as usize);
    (&mut f).take(LENGTH + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() == LENGTH as usize && format!("{:x}", Sha256::digest(bytes)) == SHA256,
        "bundled Charlotte preset SHA-256 mismatch"
    );
    pins.push(f);
    Ok(Anchor { path, _pins: pins })
}

pub fn select(explicit: Option<&Path>) -> Result<Anchor> {
    let dir = beside_executable()?;
    let Some(path) = explicit else {
        return bundled(&dir);
    };
    let absolute = std::path::absolute(path)?;
    let resolved = path.canonicalize().ok();
    // Studio can forward its own packaged preset to a sidecar in bin.
    // Only treat the explicitly supported install layouts as the product default.
    let mut roots = vec![
        dir.clone(),
        dir.join("resources/bin"),
        dir.join("resources"),
    ];
    if let Some(parent) = dir.parent() {
        if dir
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
        {
            roots.push(parent.to_owned());
            if parent
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("resources"))
            {
                if let Some(root) = parent.parent() {
                    roots.push(root.to_owned());
                }
            }
        }
    }
    for root in roots {
        let packaged = root.join(RELATIVE);
        if absolute
            .as_os_str()
            .eq_ignore_ascii_case(packaged.as_os_str())
            || resolved
                .as_ref()
                .zip(packaged.canonicalize().ok())
                .is_some_and(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
        {
            return bundled(&root);
        }
    }
    Ok(Anchor {
        path: path.to_owned(),
        _pins: Vec::new(),
    })
}
