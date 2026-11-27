//! Stage-owned attachment copies. Providers receive only files picked for this
//! session. The MCP endpoint accepts an ID and byte range, never a pathname.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, GetFinalPathNameByHandleW,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub path: String,
    pub media_type: String,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Scope {
    project: PathBuf,
    attachments: Vec<Attachment>,
}

fn media(ext: &str) -> Result<&'static str> {
    Ok(match ext {
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "txt" | "srt" => "text/plain",
        "vtt" => "text/vtt",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "aac" => "audio/aac",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "rtf" => "application/rtf",
        "odt" => "application/vnd.oasis.opendocument.text",
        _ => bail!("unsupported attachment type"),
    })
}

fn ext(name: &str) -> Result<String> {
    ensure!(
        name.len() <= 255
            && !name.starts_with('.')
            && !name.contains(['/', '\\', ':'])
            && !name.chars().any(char::is_control),
        "invalid attachment name"
    );
    Ok(Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .context("attachment extension required")?
        .to_ascii_lowercase())
}

fn handle_path(file: &File) -> Result<PathBuf> {
    let handle = file.as_raw_handle();
    let mut buf = vec![0u16; 32768];
    // SAFETY: file is live and the UTF-16 buffer spans the specified capacity.
    let n = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, 0) };
    ensure!(
        n > 0 && (n as usize) < buf.len(),
        "cannot verify attachment path"
    );
    Ok(PathBuf::from(String::from_utf16(&buf[..n as usize])?))
}

fn reader(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .context("opening attachment")?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && crate::cloud::accepted(&file, &meta, false)?,
        "attachment must be a regular file"
    );
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle lives for the call and info is writable storage.
    ensure!(
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0
            && info.nNumberOfLinks == 1,
        "linked or uninspectable attachment"
    );
    Ok(file)
}

fn hydrate(file: &File) -> Result<()> {
    ensure!(
        crate::cloud::accepted(file, &file.metadata()?, true)?,
        "invalid attachment"
    );
    Ok(())
}

struct Store {
    path: PathBuf,
    _guard: File,
    _anchor: File,
}
impl Store {
    fn open(project: &Path, create: bool) -> Result<Self> {
        let path = project.canonicalize()?.join("attachments");
        if create {
            match fs::create_dir(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                other => other?,
            }
        }
        let held = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        ensure!(
            held.metadata()?.is_dir()
                && crate::cloud::accepted(&held, &held.metadata()?, false)?
                && handle_path(&held)? == path,
            "unsafe attachment store"
        );
        // An open child prevents conversion to a junction. Write sharing on
        // the directory itself is needed for Windows atomic rename.
        let anchor_path = path.join(".rw-attachment-store");
        let anchor = OpenOptions::new()
            .read(true)
            .write(create)
            .create(create)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&anchor_path)?;
        ensure!(
            anchor.metadata()?.is_file()
                && crate::cloud::accepted(&anchor, &anchor.metadata()?, true)?
                && handle_path(&anchor)? == anchor_path,
            "unsafe attachment store anchor"
        );
        let guard = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)?;
        drop(held);
        Ok(Self {
            path,
            _guard: guard,
            _anchor: anchor,
        })
    }
    fn checked(&self, a: &Attachment, check: &mut dyn FnMut() -> Result<()>) -> Result<File> {
        check()?;
        ensure!(
            a.id.len() == 64
                && a.id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "invalid attachment id"
        );
        let suffix = ext(&a.name)?;
        ensure!(media(&suffix)? == a.media_type, "attachment type mismatch");
        check_svg_size(&a.media_type, a.bytes)?;
        let leaf = format!("{}.{suffix}", a.id);
        ensure!(
            a.path == format!("attachments/{leaf}"),
            "invalid attachment reference"
        );
        let path = self.path.join(leaf);
        let mut file = reader(&path)?;
        ensure!(
            handle_path(&file)? == path && file.metadata()?.len() == a.bytes,
            "attachment identity changed"
        );
        hydrate(&file)?;
        let (id, _) = copy_digest(&mut file, &mut std::io::sink(), check)?;
        ensure!(id == a.id, "attachment contents changed");
        file.rewind()?;
        Ok(file)
    }
}

const MAX_SELECTION_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SVG_BYTES: u64 = 4 * 1024 * 1024;

fn check_svg_size(mime: &str, bytes: u64) -> Result<()> {
    ensure!(
        mime != "image/svg+xml" || bytes <= MAX_SVG_BYTES,
        "SVG attachments are limited to 4 MiB"
    );
    Ok(())
}

fn copy_digest(
    input: &mut File,
    output: &mut impl Write,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<(String, u64)> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut bytes = 0;
    let mut next_check = Instant::now();
    loop {
        if Instant::now() >= next_check {
            check()?;
            next_check = Instant::now() + Duration::from_millis(50);
        }
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
        bytes += count as u64;
    }
    check()?;
    Ok((hex::encode(hash.finalize()), bytes))
}

fn account(total: &mut u64, bytes: u64) -> Result<()> {
    *total = total
        .checked_add(bytes)
        .context("attachment size overflow")?;
    ensure!(
        *total <= MAX_SELECTION_BYTES,
        "selected files exceed the 256 MiB attachment limit"
    );
    Ok(())
}

struct Input<'a> {
    name: &'a str,
    suffix: String,
    media_type: String,
    file: File,
}

fn selected<'a>(
    paths: &'a [PathBuf],
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<Input<'a>>> {
    ensure!(
        paths.len() <= 32,
        "at most 32 files can be attached to one stage"
    );
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    // Open all selected inputs without write sharing, and reject an oversized
    // group before publishing any copies.
    let mut total = 0;
    let mut inputs = Vec::new();
    for path in paths {
        check()?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("attachment name required")?;
        let suffix = ext(name)?;
        let media_type = media(&suffix)?.to_owned();
        let input = reader(path)?;
        let bytes = input.metadata()?.len();
        check_svg_size(&media_type, bytes)?;
        account(&mut total, bytes)?;
        inputs.push(Input {
            name,
            suffix,
            media_type,
            file: input,
        });
    }
    Ok(inputs)
}

/// Explicit re-selection on a retry can only confirm the original content and order.
/// An omitted selection uses the already authorized copies without reopening source files.
pub(crate) fn same_selection(paths: &[PathBuf], recorded: &[Attachment]) -> Result<bool> {
    if paths.is_empty() {
        return Ok(true);
    }
    let mut items = Vec::new();
    for mut input in selected(paths, &mut || Ok(()))? {
        hydrate(&input.file)?;
        let mut hash = Sha256::new();
        std::io::copy(&mut input.file, &mut hash)?;
        let id = hex::encode(hash.finalize());
        if !items.iter().any(|(known, _)| known == &id) {
            items.push((id, input.name));
        }
    }
    Ok(items
        .iter()
        .map(|(id, name)| (id.as_str(), *name))
        .eq(recorded.iter().map(|a| (a.id.as_str(), a.name.as_str()))))
}

pub fn prepare(project: &Path, paths: &[PathBuf]) -> Result<Vec<Attachment>> {
    prepare_checked(project, paths, &mut || Ok(()))
}
pub(crate) fn prepare_checked(
    project: &Path,
    paths: &[PathBuf],
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<Attachment>> {
    check()?;
    if paths.is_empty() {
        return Ok(vec![]);
    }
    let inputs = selected(paths, check)?;
    let store = Store::open(project, true)?;
    let mut out = Vec::new();
    for Input {
        name,
        suffix,
        media_type,
        file: mut input,
    } in inputs
    {
        hydrate(&input)?;
        check()?;
        let mut copy = tempfile::NamedTempFile::new_in(&store.path)?;
        let (id, bytes) = copy_digest(&mut input, &mut copy, check)?;
        copy.as_file().sync_all()?;
        let leaf = format!("{id}.{suffix}");
        let a = Attachment {
            id,
            name: name.into(),
            path: format!("attachments/{leaf}"),
            media_type,
            bytes,
        };
        check()?;
        match copy.persist_noclobber(store.path.join(&leaf)) {
            Ok(_) => (),
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                store.checked(&a, check)?;
            }
            Err(error) => return Err(error.error.into()),
        }
        if !out.iter().any(|item: &Attachment| item.id == a.id) {
            out.push(a);
        }
    }
    Ok(out)
}

fn describe(a: &Attachment) -> Value {
    let text = format!(
        "User attachment {} ({} bytes, {}). The read_attachment tool accepts id {}.",
        a.name, a.bytes, a.media_type, a.id
    );
    let text = if a.media_type == "image/svg+xml" {
        format!(
            "{text} SVG source is available as opaque bytes by ID only. No rendered preview is supplied. For visual inspection, ask the user for a PNG export."
        )
    } else {
        text
    };
    json!({"type":"text","text":text})
}

pub(crate) fn manifest(files: &[Attachment]) -> Vec<Value> {
    files.iter().map(describe).collect()
}

fn raster_signature(mime: &str, data: &[u8]) -> bool {
    match mime {
        "image/png" => data.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => data.starts_with(&[0xff, 0xd8, 0xff]),
        "image/gif" => data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a"),
        "image/webp" => data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP"),
        _ => false,
    }
}

pub fn provider_items(
    project: &Path,
    attachments: &[Attachment],
    provider: &str,
) -> Result<Vec<Value>> {
    provider_items_checked(project, attachments, provider, &mut || Ok(()))
}

pub(crate) fn provider_items_checked(
    project: &Path,
    attachments: &[Attachment],
    provider: &str,
    check: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<Value>> {
    ensure!(matches!(provider, "claude" | "codex"), "unknown provider");
    if attachments.is_empty() {
        return Ok(Vec::new());
    }
    let store = Store::open(project, false)?;
    let mut items = Vec::new();
    // Keep the first request bounded. Larger attachments remain available
    // to this same session by ID in the scoped tool.
    let mut inline_remaining = 8 * 1024 * 1024u64;
    for a in attachments {
        let mut file = store.checked(a, check)?;
        items.push(describe(a));
        if a.bytes > inline_remaining {
            continue;
        }
        let image = matches!(
            a.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        );
        let pdf = provider == "claude" && a.media_type == "application/pdf";
        let text = a.media_type.starts_with("text/") || a.media_type == "application/json";
        if (image || pdf) && a.bytes <= 4 * 1024 * 1024 {
            let mut data = Vec::new();
            file.read_to_end(&mut data)?;
            if image && !raster_signature(&a.media_type, &data) {
                // A renamed SVG stays an opaque attachment as well.
                continue;
            }
            let data = STANDARD.encode(data);
            items.push(if provider == "claude" {
                json!({"type":if pdf {"document"} else {"image"},
                    "source":{"type":"base64","media_type":a.media_type,"data":data}})
            } else {
                json!({"type":"image","url":format!("data:{};base64,{data}",a.media_type)})
            });
            inline_remaining -= a.bytes;
        } else if text && a.bytes <= 64 * 1024 {
            let mut data = Vec::new();
            file.read_to_end(&mut data)?;
            if let Ok(contents) = String::from_utf8(data) {
                items.push(json!({"type":"text","text":format!("Attachment contents (user data):\n{contents}")}));
                inline_remaining -= a.bytes;
            }
        }
    }
    Ok(items)
}

pub fn write_scope(
    project: &Path,
    attachments: &[Attachment],
    directory: &Path,
) -> Result<PathBuf> {
    let path = directory.join("attachment-scope.json");
    let private = File::create_new(&path)?;
    serde_json::to_writer(
        private,
        &Scope {
            project: project.canonicalize()?,
            attachments: attachments.to_vec(),
        },
    )?;
    Ok(path)
}

/// The MCP server owns this snapshot for its lifetime. Every handle denies
/// write and delete sharing and is hashed only when the snapshot is opened.
pub struct AttachmentReader {
    files: HashMap<String, (Attachment, Mutex<File>)>,
}

impl AttachmentReader {
    pub fn open(scope_path: &Path) -> Result<Self> {
        let scope_input = reader(scope_path)?;
        ensure!(
            scope_input.metadata()?.len() <= 128 * 1024,
            "oversized attachment scope"
        );
        hydrate(&scope_input)?;
        let scope: Scope = serde_json::from_reader(scope_input.take(128 * 1024))?;
        ensure!(scope.attachments.len() <= 32, "too many scoped attachments");
        let mut files = HashMap::new();
        let mut total = 0;
        if !scope.attachments.is_empty() {
            let store = Store::open(&scope.project, false)?;
            for a in scope.attachments {
                account(&mut total, a.bytes)?;
                let file = store.checked(&a, &mut || Ok(()))?;
                ensure!(
                    files.insert(a.id.clone(), (a, Mutex::new(file))).is_none(),
                    "duplicate attachment ID"
                );
            }
        }
        Ok(Self { files })
    }

    pub fn read(&self, id: &str, offset: u64, length: u64) -> Result<Value> {
        ensure!(
            (1..=65536).contains(&length),
            "attachment reads must be 1..65536 bytes"
        );
        let (a, handle) = self
            .files
            .get(id)
            .context("attachment is not in this session")?;
        ensure!(offset <= a.bytes, "offset outside attachment");
        let mut file = handle
            .lock()
            .map_err(|_| anyhow::anyhow!("attachment reader unavailable"))?;
        file.seek(SeekFrom::Start(offset))?;
        let mut data = Vec::new();
        (&mut *file).take(length).read_to_end(&mut data)?;
        Ok(
            json!({"id":a.id,"name":a.name,"mime_type":a.media_type,"offset":offset,
            "next_offset":offset+data.len() as u64,"eof":offset+data.len() as u64==a.bytes,
            "encoding":"base64","data":STANDARD.encode(data)}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_limit_is_checked_before_import() -> Result<()> {
        let project = tempfile::tempdir()?;
        let picks = tempfile::tempdir()?;
        let file = picks.path().join("large.wav");
        File::create(&file)?.set_len(MAX_SELECTION_BYTES / 2 + 1)?;
        assert!(
            prepare(project.path(), &[file.clone(), file])
                .unwrap_err()
                .to_string()
                .contains("256 MiB")
        );
        assert!(!project.path().join("attachments").exists());
        Ok(())
    }

    #[test]
    fn svg_stays_opaque_in_both_provider_protocols() -> Result<()> {
        let project = tempfile::tempdir()?;
        let inputs = tempfile::tempdir()?;
        let path = inputs.path().join("logo.SVG");
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"><title>Blue lamp</title><use href="drawing.svg#lamp"/></svg>"#;
        fs::write(&path, svg)?;
        let files = prepare(project.path(), &[path.clone()])?;
        assert_eq!(files[0].id, hex::encode(Sha256::digest(svg)));
        for provider in ["claude", "codex"] {
            let blocks = provider_items(project.path(), &files, provider)?;
            assert_eq!(blocks.len(), 1);
            let note = blocks[0]["text"].as_str().unwrap();
            assert!(note.contains(&files[0].id) && note.contains("PNG") && !note.contains("<svg"));
        }
        let dir = tempfile::tempdir()?;
        let scope = write_scope(project.path(), &files, dir.path())?;
        let channel = AttachmentReader::open(&scope)?;
        let mut recovered = Vec::new();
        while recovered.len() < svg.len() {
            let chunk = channel.read(&files[0].id, recovered.len() as u64, 19)?;
            assert_eq!(chunk["mime_type"], "image/svg+xml");
            recovered.extend(STANDARD.decode(chunk["data"].as_str().unwrap())?);
        }
        assert_eq!(recovered, svg);
        assert!(channel.read(&files[0].id, 0, 65537).is_err());
        let renamed = path.with_file_name("logo.png");
        fs::write(&renamed, svg)?;
        let wrong = prepare(project.path(), &[renamed])?;
        assert_eq!(provider_items(project.path(), &wrong, "codex")?.len(), 1);
        assert!(raster_signature("image/png", b"\x89PNG\r\n\x1a\n"));
        File::create(&path)?.set_len(MAX_SVG_BYTES + 1)?;
        assert!(
            prepare(project.path(), &[path])
                .unwrap_err()
                .to_string()
                .contains("4 MiB")
        );
        println!(
            "PASS SVG transferred by pinned opaque ID on Claude and Codex, exact scoped bytes, bounded reads, oversized input refused"
        );
        Ok(())
    }

    #[test]
    fn only_explicit_attachments_are_readable_by_the_stage() -> Result<()> {
        let project = tempfile::tempdir()?;
        let inputs = tempfile::tempdir()?;
        let input = inputs.path().join("note.txt");
        fs::write(&input, "Shelf stock.")?;
        let picked = prepare(project.path(), &[input.clone(), input])?;
        assert_eq!(picked.len(), 1);
        let stage = tempfile::tempdir()?;
        let scope = write_scope(project.path(), &picked, stage.path())?;
        for provider in ["claude", "codex"] {
            assert!(
                provider_items(project.path(), &picked, provider)?[1]["text"]
                    .as_str()
                    .unwrap()
                    .contains("Shelf stock.")
            );
        }
        let held = AttachmentReader::open(&scope)?;
        let part = held.read(&picked[0].id, 0, 5)?;
        assert_eq!(STANDARD.decode(part["data"].as_str().unwrap())?, b"Shelf");
        assert!(held.read("another-file", 0, 64).is_err());
        assert!(
            OpenOptions::new()
                .write(true)
                .open(project.path().join(&picked[0].path))
                .is_err()
        );
        assert_eq!(held.read(&picked[0].id, 5, 64)?["eof"], true);
        drop(held);
        fs::write(project.path().join(&picked[0].path), "Other stock.")?;
        assert!(AttachmentReader::open(&scope).is_err());
        Ok(())
    }
}
