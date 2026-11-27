//! Attributed audio kept in the film independently of which tracks the current mix uses.
mod openverse;
mod removal;
pub(crate) use removal::recover_removal;
mod pixabay;

use crate::project::{self, Project};
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand, ValueEnum};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};

pub const OPENVERSE_NOTICE: &str =
    "Made using Openverse. Openverse does not endorse or certify Reelwright.";
const MAX_AUDIO: u64 = 256 * 1024 * 1024;

#[derive(Subcommand)]
pub enum Music {
    /// Search Openverse for CC BY or CC0 audio hosted by Wikimedia Commons.
    Search {
        query: String,
        #[arg(long, default_value_t = 10, value_parser=clap::value_parser!(u8).range(1..=20))]
        limit: u8,
    },
    /// Verify the selected Openverse item at its source and add it to the film.
    Get { project: PathBuf, id: String },
    /// Choose one Pixabay track with your provider in a visible browser.
    Pixabay {
        project: PathBuf,
        #[arg(long, value_parser = ["claude", "codex"])]
        session: String,
        #[arg(long, required_unless_present = "query", conflicts_with = "query")]
        track_url: Option<String>,
        #[arg(long, required_unless_present = "track_url")]
        query: Option<String>,
    },
    /// Copy a locally obtained audio file into a film with its licensing information.
    Import {
        project: PathBuf,
        file: PathBuf,
        #[command(flatten)]
        rights: ImportRights,
    },
    /// List the music and credits stored in this film.
    List { project: PathBuf },
    /// Remove a film audio asset, its mix rows and its unshared stored file.
    Remove { project: PathBuf, asset: String },
}

#[derive(Clone, ValueEnum)]
enum Source {
    Own,
    Licensed,
    Pixabay,
}

#[derive(Args)]
pub struct ImportRights {
    #[arg(long, value_enum)]
    provider: Source,
    #[arg(long)]
    title: String,
    #[arg(long)]
    artist: String,
    #[arg(long)]
    source_url: Option<String>,
    #[arg(long)]
    license: Option<String>,
    #[arg(long)]
    license_url: Option<String>,
    #[arg(long)]
    content_id_note: Option<String>,
}

impl Music {
    pub fn run(self) -> Result<Value> {
        match self {
            Self::Search { query, limit } => search(&query, limit),
            Self::Pixabay {
                project,
                session,
                track_url,
                query,
            } => pixabay::acquire(&project, &session, track_url.as_deref(), query.as_deref()),
            Self::Get { project, id } => {
                let mut film = Project::open(&project)?;
                Ok(
                    json!({"ok":true,"asset":acquire(&mut film, &id)?,"provider_notice":OPENVERSE_NOTICE}),
                )
            }
            Self::Import {
                project,
                file,
                rights,
            } => {
                let metadata = rights.metadata()?;
                let source = File::open(&file).context("open the selected music file")?;
                ensure!(
                    source.metadata()?.is_file(),
                    "expected a regular audio file"
                );
                let asset = store(&mut Project::open(&project)?, metadata, source)?;
                Ok(json!({"ok":true,"asset":asset}))
            }
            Self::List { project } => {
                let film = Project::open(&project)?;
                Ok(json!({"ok":true,"assets":film.state.music_assets}))
            }
            Self::Remove { project, asset } => {
                removal::remove(&mut Project::open(&project)?, &asset)
            }
        }
    }
}

pub fn search(query: &str, limit: u8) -> Result<Value> {
    openverse::search(query, limit)
}
pub fn acquire(project: &mut Project, id: &str) -> Result<Asset> {
    openverse::get(project, id)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub path: String,
    pub sha256: String,
    pub provider: String,
    pub title: String,
    pub artist: String,
    pub source_url: Option<String>,
    pub license: String,
    pub license_url: Option<String>,
    pub content_id_note: Option<String>,
    pub credit: String,
}

impl Asset {
    pub(crate) fn filename(&self) -> Result<&str> {
        let name = self
            .path
            .strip_prefix("music/")
            .context("invalid music path")?;
        let (sha, ext) = name.rsplit_once('.').context("invalid music path")?;
        ensure!(
            sha == self.sha256
                && sha.len() == 64
                && sha.bytes().all(|c| c.is_ascii_hexdigit())
                && matches!(ext, "mp3" | "wav" | "ogg" | "flac" | "m4a"),
            "invalid music asset path"
        );
        Ok(name)
    }
}

#[derive(Serialize)]
struct Metadata {
    provider: &'static str,
    title: String,
    artist: String,
    source_url: Option<String>,
    license: String,
    license_url: Option<String>,
    content_id_note: Option<String>,
}

fn label(value: &str, max: usize) -> Result<&str> {
    let value = value.trim();
    ensure!(
        !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control),
        "empty, multiline or oversized music metadata"
    );
    Ok(value)
}

fn link(value: &str) -> Result<Url> {
    let url = Url::parse(label(value, 2048)?)?;
    ensure!(
        matches!(url.scheme(), "https" | "http")
            && url.host_str().is_some()
            && url.password().is_none()
            && url.username().is_empty(),
        "expected a public HTTP(S) link"
    );
    Ok(url)
}

impl ImportRights {
    fn metadata(self) -> Result<Metadata> {
        let mut source_url = self.source_url.as_deref().map(link).transpose()?;
        let (provider, license, license_url) = match self.provider {
            Source::Own => (
                "own",
                self.license.as_deref().unwrap_or("Original work"),
                self.license_url.as_deref(),
            ),
            Source::Licensed => (
                "licensed",
                self.license
                    .as_deref()
                    .context("--license is required for licensed audio")?,
                self.license_url.as_deref(),
            ),
            Source::Pixabay => {
                let url = source_url.as_mut().context(
                    "--source-url must identify the manually downloaded Pixabay music track",
                )?;
                ensure!(
                    matches!(url.host_str(), Some("pixabay.com" | "www.pixabay.com"))
                        && url.path_segments().is_some_and(|parts| {
                            let mut parts = parts.skip_while(|p| *p != "music");
                            parts.next().is_some()
                                && parts.next().is_some_and(|slug| {
                                    slug.rsplit('-').next().is_some_and(|id| {
                                        !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
                                    })
                                })
                        }),
                    "expected a Pixabay music track page"
                );
                ensure!(
                    self.license.is_none() && self.license_url.is_none(),
                    "Pixabay import records the Pixabay Content License automatically"
                );
                url.set_fragment(None);
                url.set_query(None);
                (
                    "pixabay",
                    "Pixabay Content License",
                    Some("https://pixabay.com/service/terms/"),
                )
            }
        };
        let note = self
            .content_id_note
            .as_deref()
            .or((provider == "pixabay").then_some("Content ID status unknown"));
        Ok(Metadata {
            provider,
            title: label(&self.title, 512)?.to_owned(),
            artist: label(&self.artist, 1024)?.to_owned(),
            source_url: source_url.map(Into::into),
            license: label(license, 256)?.to_owned(),
            license_url: license_url.map(link).transpose()?.map(Into::into),
            content_id_note: note
                .map(|n| label(n, 1024).map(str::to_owned))
                .transpose()?,
        })
    }
}

fn audio_extension(buf: &[u8]) -> Result<&'static str> {
    if buf.starts_with(b"RIFF") && buf.get(8..12) == Some(b"WAVE") {
        Ok("wav")
    } else if buf.starts_with(b"fLaC") {
        Ok("flac")
    } else if buf.starts_with(b"OggS")
        && [b"vorbis".as_slice(), b"OpusHead", b"FLAC", b"Speex   "]
            .iter()
            .any(|magic| buf.windows(magic.len()).any(|w| w == *magic))
    {
        Ok("ogg")
    } else if buf.starts_with(b"ID3")
        || (buf.first() == Some(&0xff)
            && buf
                .get(1)
                .is_some_and(|b| b & 0xe0 == 0xe0 && b & 0x06 != 0 && b & 0x18 != 0x08))
    {
        Ok("mp3")
    } else if buf.get(4..8) == Some(b"ftyp")
        && buf
            .get(8..)
            .is_some_and(|b| b.windows(4).take(64).any(|w| w == b"M4A "))
    {
        Ok("m4a")
    } else {
        anyhow::bail!("expected MP3, WAV, Ogg audio, FLAC or M4A audio")
    }
}

fn store(p: &mut Project, metadata: Metadata, reader: impl Read) -> Result<Asset> {
    let dir = p.root.sub(Path::new("music"), true)?.for_publish()?;
    let mut temp = tempfile::NamedTempFile::new_in(dir.path())?;
    let mut input = reader.take(MAX_AUDIO + 1);
    let size = std::io::copy(&mut input, &mut temp)?;
    ensure!(
        (12..=MAX_AUDIO).contains(&size),
        "empty or oversized audio file (maximum 256 MiB)"
    );
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.rewind()?;
    let mut header = Vec::new();
    temp.as_file().take(512).read_to_end(&mut header)?;
    let ext = audio_extension(&header)?;
    temp.rewind()?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut temp, &mut hasher)?;
    let hash = hex::encode(hasher.finalize());
    let basename = format!("{hash}.{ext}");
    let path = dir.path().join(&basename);
    let id = project::digest(&json!([&hash, &metadata]))?;
    match temp.persist_noclobber(&path) {
        Ok(_) => {}
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    // The immutable bytes may already exist after a previous interrupted state save.
    // Keep the admitted bytes pinned until their record is durable.
    let (_pin, actual) = project::pin_hashed(&path)?;
    ensure!(actual == hash, "stored music bytes have changed");
    let mut credit = format!(
        "“{}” by {} ({})",
        metadata.title, metadata.artist, metadata.license
    );
    for url in [&metadata.source_url, &metadata.license_url]
        .into_iter()
        .flatten()
    {
        credit.push_str(" · ");
        credit.push_str(url);
    }
    if metadata.provider == "openverse" && metadata.license.starts_with("CC BY ") {
        credit.push_str(" · Mixed with film audio");
    }
    let asset = Asset {
        id: id.clone(),
        path: format!("music/{basename}"),
        sha256: hash,
        provider: metadata.provider.into(),
        title: metadata.title,
        artist: metadata.artist,
        source_url: metadata.source_url,
        license: metadata.license,
        license_url: metadata.license_url,
        content_id_note: metadata.content_id_note,
        credit,
    };
    p.state.music_assets.insert(id, asset.clone());
    p.save()?;
    Ok(asset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retried_import_keeps_one_credit_and_immutable_audio() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut p = Project::open(temp.path())?;
        let rights = || {
            ImportRights {
                provider: Source::Pixabay,
                title: "Track".into(),
                artist: "Musician".into(),
                source_url: Some("https://pixabay.com/music/ambient-track-1234/".into()),
                license: None,
                license_url: None,
                content_id_note: Some("Registered".into()),
            }
            .metadata()
        };
        let wav = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x04\0\0\0\0\0\0\0";
        let a = store(&mut p, rights()?, &wav[..])?;
        let b = store(&mut p, rights()?, &wav[..])?;
        assert_eq!(a.id, b.id);
        assert_eq!(std::fs::read(p.dir.join(&a.path))?, wav);
        assert_eq!(a.content_id_note.as_deref(), Some("Registered"));
        assert!(a.credit.contains("Musician"));
        assert!(store(&mut p, rights()?, "<html>error</html>".as_bytes()).is_err());
        drop(p);
        assert_eq!(Project::open(temp.path())?.state.music_assets.len(), 1);
        Ok(())
    }
}
