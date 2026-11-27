use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, VerifyingKey};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub generation: u64,
    pub minimum_app_version: String,
    pub components: Vec<Definition>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    #[serde(default)]
    pub optional: bool,
    /// Each value names a file relative to this component's immutable version directory.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub runtime_files: BTreeMap<String, String>,
    pub version: String,
    pub purpose: String,
    pub license: String,
    pub notices: String,
    pub files: Vec<Payload>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Payload {
    pub urls: Vec<String>,
    #[serde(default)]
    pub redirect_hosts: Vec<String>,
    pub size_bytes: u64,
    pub sha256: String,
    pub unpack: Rule,
    /// Signed unpacked-size declaration. Installations cannot exceed this value.
    #[serde(rename = "unpackedSizeBytes")]
    pub max_installed_bytes: u64,
    pub installed_bytes: Option<u64>,
}

impl Payload {
    /// The same signed filename is shown during planning and throughout a transfer.
    pub(crate) fn file_name(&self) -> Option<String> {
        match &self.unpack {
            Rule::Copy { path } => path.rsplit('/').next().map(str::to_owned),
            Rule::Zip => self.urls.iter().find_map(|raw| {
                let url = Url::parse(raw).ok()?;
                url.path_segments()?
                    .next_back()
                    .filter(|segment| !segment.is_empty())
                    .map(str::to_owned)
            }),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Rule {
    Copy { path: String },
    Zip,
}

pub(crate) fn checked_path(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && name.len() <= 4096,
        "invalid path length"
    );
    let mut result = PathBuf::new();
    for part in name.split('/') {
        ensure!(
            !part.is_empty() && part != "." && part != "..",
            "unsafe path {name:?}"
        );
        ensure!(
            !part.ends_with([' ', '.'])
                && !part.contains(['\\', ':', '*', '?', '"', '<', '>', '|', '~'])
                && !part.chars().any(char::is_control),
            "unsafe Windows path {name:?}"
        );
        let stem = part.split('.').next().unwrap().trim_end().to_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        ) || ["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p).is_some_and(|n| {
                matches!(
                    n,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
        ensure!(!device, "reserved Windows path {name:?}");
        result.push(part);
    }
    Ok(result)
}

pub(crate) fn identifier(s: &str) -> Result<()> {
    ensure!(
        s.len() <= 96
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b)),
        "invalid component identifier"
    );
    checked_path(s)?;
    Ok(())
}

pub(crate) fn allowed_url(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

impl Manifest {
    /// Check a detached Ed25519 signature over the exact bytes, then [`Self::admitted`].
    #[cfg_attr(all(rw_pinned_catalog, not(test)), allow(dead_code))]
    pub(crate) fn verified(
        json: &[u8],
        signature: &str,
        key: &[u8; 32],
        app_version: &str,
    ) -> Result<Self> {
        let signature = Signature::from_slice(
            &hex::decode(signature.trim()).context("signature must be hex")?,
        )?;
        VerifyingKey::from_bytes(key)?
            .verify_strict(json, &signature)
            .context("manifest signature rejected")?;
        Self::admitted(json, app_version)
    }

    /// Parse and check bytes whose origin is already authenticated (by a
    /// signature or by the SHA-256 compiled into this build).
    pub(crate) fn admitted(json: &[u8], app_version: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_slice(json).context("invalid manifest JSON")?;
        ensure!(manifest.format == 1, "unsupported manifest format");
        ensure!(
            manifest.generation > 0 && (1..=128).contains(&manifest.components.len()),
            "invalid manifest generation or component count"
        );
        let required = semver::Version::parse(&manifest.minimum_app_version)?;
        let running = semver::Version::parse(app_version)
            .context("invalid calling Reelwright app version")?;
        ensure!(
            running.cmp_precedence(&required).is_ge(),
            "catalog requires Reelwright {required} or later; calling app is {running}"
        );
        let mut ids = HashSet::new();
        let mut roles = HashSet::new();
        for component in &manifest.components {
            ensure!(
                ids.insert(component.id.to_ascii_lowercase()),
                "duplicate component id"
            );
            component.validate()?;
            for (role, path) in &component.runtime_files {
                ensure!(
                    matches!(role.as_str(), "weights" | "anchor" | "ffmpeg" | "blender")
                        && roles.insert(role),
                    "unknown or duplicate runtime role {role}"
                );
                checked_path(path)?;
            }
        }
        Ok(manifest)
    }
}

impl Definition {
    pub(crate) fn payload_identity(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        let mut files: Vec<_> = self
            .files
            .iter()
            .map(|file| (&file.sha256, file.size_bytes, &file.unpack))
            .collect();
        files.sort_by_key(|file| file.0);
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(&files)?)))
    }

    fn validate(&self) -> Result<()> {
        identifier(&self.id)?;
        identifier(&self.version)?;
        ensure!(
            [&self.purpose, &self.license, &self.notices]
                .iter()
                .all(|s| !s.trim().is_empty()),
            "missing disclosure"
        );
        ensure!(
            (1..=128).contains(&self.files.len()),
            "invalid payload count"
        );
        let mut digests = HashSet::new();
        for file in &self.files {
            ensure!(
                file.sha256.len() == 64
                    && file
                        .sha256
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "invalid SHA-256"
            );
            ensure!(digests.insert(&file.sha256), "duplicate payload digest");
            ensure!(
                file.size_bytes > 0
                    && file.size_bytes <= 16 << 30
                    && file.max_installed_bytes <= 64 << 30,
                "invalid size bound"
            );
            if let Some(n) = file.installed_bytes {
                ensure!(
                    n <= file.max_installed_bytes,
                    "installed size exceeds bound"
                );
            }
            if let Rule::Copy { path } = &file.unpack {
                checked_path(path)?;
                ensure!(
                    file.max_installed_bytes >= file.size_bytes
                        && file.installed_bytes.is_none_or(|n| n == file.size_bytes),
                    "copy size mismatch"
                );
            }
            ensure!((1..=16).contains(&file.urls.len()), "invalid mirror count");
            for address in &file.urls {
                ensure!(
                    allowed_url(&Url::parse(address)?),
                    "HTTPS required for payload"
                );
            }
            for host in &file.redirect_hosts {
                ensure!(url_host(host), "invalid redirect host");
            }
        }
        Ok(())
    }
    pub(crate) fn install_path(&self, root: &Path) -> PathBuf {
        root.join("installed").join(&self.id).join(&self.version)
    }
}

fn url_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        && !host.starts_with('.')
        && !host.ends_with('.')
}
