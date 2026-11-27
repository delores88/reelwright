use crate::{
    Cancellation,
    disk::{Dir, plain, regular},
    download::{digest, valid_for},
    manifest::{Definition, Payload, Rule, checked_path},
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::Path,
};
use zip::ZipArchive;

pub(crate) fn materialize(
    manifest: &Definition,
    cache: &Dir,
    destination: &Dir,
    verify: bool,
) -> Result<()> {
    materialize_with(
        manifest,
        cache,
        destination,
        verify,
        &Cancellation::default(),
    )
}
pub(crate) fn materialize_with(
    manifest: &Definition,
    cache: &Dir,
    destination: &Dir,
    verify: bool,
    stop: &Cancellation,
) -> Result<()> {
    let mut files = HashSet::new();
    let mut directories = HashSet::new();
    for payload in &manifest.files {
        stop.check()?;
        let path = cache.path().join(format!("{}.part", payload.sha256));
        let mut source = regular(&path, false, false, false)?;
        ensure!(
            valid_for(&mut source, payload, stop)?,
            "cached payload SHA-256 or length mismatch"
        );
        match &payload.unpack {
            Rule::Copy { path } => {
                write_or_compare(
                    destination,
                    &checked_path(path)?,
                    payload.size_bytes,
                    &mut stop.reader(&mut source),
                    verify,
                    &mut files,
                    &mut directories,
                    stop,
                )?;
            }
            Rule::Zip => {
                let mut archive = ZipArchive::new(source)?;
                ensure!(
                    archive.len() <= 200_000 && !archive.has_duplicate_names(),
                    "invalid ZIP entry count or duplicate names"
                );
                let mut total = 0;
                for i in 0..archive.len() {
                    stop.check()?;
                    let mut entry = archive.by_index(i)?;
                    let mode = entry.unix_mode().unwrap_or(0) & 0o170000;
                    ensure!(
                        !entry.is_symlink()
                            && matches!(mode, 0 | 0o040000 | 0o100000)
                            && entry.external_attributes() & 0x400 == 0,
                        "ZIP link, reparse point or special file rejected"
                    );
                    let name = entry.name()?;
                    let path = checked_path(name.strip_suffix('/').unwrap_or(&name))?;
                    if entry.is_dir() {
                        ensure!(entry.size() == 0, "directory contains file bytes");
                        record_dirs(&path, &mut directories);
                        destination.sub(&path, !verify)?;
                    } else {
                        total = add_size(total, entry.size(), payload)?;
                        write_or_compare(
                            destination,
                            &path,
                            entry.size(),
                            &mut stop.reader(&mut entry),
                            verify,
                            &mut files,
                            &mut directories,
                            stop,
                        )?;
                    }
                }
                ensure!(
                    payload.installed_bytes.is_none_or(|n| n == total),
                    "expanded size differs from manifest"
                );
            }
        }
    }
    if verify {
        for item in walkdir::WalkDir::new(destination.path())
            .min_depth(1)
            .follow_links(false)
        {
            stop.check()?;
            let item = item?;
            let meta = fs::symlink_metadata(item.path())?;
            ensure!(plain(&meta), "reparse point in installed component");
            let path = key(item.path().strip_prefix(destination.path())?);
            let expected = if meta.is_dir() {
                directories.contains(&path)
            } else {
                files.contains(&path) && meta.is_file()
            };
            ensure!(expected, "unexpected installed entry {path}");
        }
    }
    Ok(())
}

fn add_size(total: u64, size: u64, payload: &Payload) -> Result<u64> {
    let total = total.checked_add(size).context("ZIP expansion overflow")?;
    ensure!(
        total <= payload.max_installed_bytes,
        "ZIP exceeds signed expansion limit"
    );
    Ok(total)
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn record_dirs(path: &Path, directories: &mut HashSet<String>) {
    for parent in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        directories.insert(key(parent));
    }
}

fn write_or_compare(
    destination: &Dir,
    path: &Path,
    size: u64,
    source: &mut impl Read,
    verify: bool,
    files: &mut HashSet<String>,
    directories: &mut HashSet<String>,
    stop: &Cancellation,
) -> Result<()> {
    ensure!(
        files.insert(key(path)),
        "duplicate installed file {}",
        path.display()
    );
    let parent = path.parent().context("no entry parent")?;
    record_dirs(parent, directories);
    let held = destination.sub(parent, !verify)?;
    let leaf = held.path().join(path.file_name().context("no entry name")?);
    let mut output = regular(&leaf, !verify, !verify, false)?;
    let mut bounded = source.take(size.saturating_add(1));
    if verify {
        ensure!(
            output.metadata()?.len() == size,
            "installed size mismatch {}",
            path.display()
        );
        let expected = digest(&mut bounded)?;
        ensure!(
            bounded.limit() == 1 && expected == digest(&mut stop.reader(&mut output))?,
            "installed digest mismatch {}",
            path.display()
        );
    } else {
        let n = std::io::copy(&mut bounded, &mut output)?;
        ensure!(n == size, "expanded size mismatch {}", path.display());
        output.flush()?;
    }
    Ok(())
}
