//! Resolve the pinned archive only through the authenticated S5 catalog.
//! The verifier is an installed sibling of the host, never selected via PATH.
use crate::{BLENDER_EXE, VERSION};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

const ZIP_SHA256: &str = "e258e90a1ebc14798ad65b3426bc5f11f5e0e013541c61cc7c3ee9bbf4ca0ce6";

/// The SIGNATURE argument meaning "no signature file". A release build of
/// rw-components pins its catalog's SHA-256 and accepts this; a build that
/// checks signatures refuses it.
pub(crate) const NO_SIGNATURE: &str = "-";

pub(crate) struct Catalog {
    root: PathBuf,
    snapshot: TempDir,
    manager: PathBuf,
    optional: bool,
    /// A signature file was given and copied into the snapshot.
    signed: bool,
    app_version: String,
}

fn limited(path: &Path, max: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= max, "oversized S5 input");
    Ok(bytes)
}

impl Catalog {
    /// `sig` is the catalog's signature file, or `-` ([`NO_SIGNATURE`]) for none.
    pub(crate) fn new(root: &Path, manifest: &Path, sig: &Path, app_version: &str) -> Result<Self> {
        let bytes = limited(manifest, 256 * 1024)?;
        let signature = if sig.as_os_str() == NO_SIGNATURE {
            None
        } else {
            Some(limited(sig, 256)?)
        };
        let catalog: Value = serde_json::from_slice(&bytes)?;
        let members = catalog["components"]
            .as_array()
            .context("expected S5 component catalog")?;
        let pin = members
            .iter()
            .find(|entry| entry["id"] == "blender")
            .context("catalog lacks Blender")?;
        let files = pin["files"].as_array().context("missing Blender archive")?;
        ensure!(
            pin["version"] == VERSION
                && files.len() == 1
                && files[0]["sha256"] == ZIP_SHA256
                && files[0]["sizeBytes"] == 398426797
                && files[0]["unpack"]["kind"] == "zip",
            "catalog does not contain the pinned official Blender archive"
        );
        // Pass the exact checked bytes to S5, even if a caller replaces its
        // original manifest or signature while the render is queued. With no
        // signature, S5 is told so and authenticates the bytes by its pin.
        let snapshot = tempfile::tempdir()?;
        fs::write(snapshot.path().join("catalog.json"), bytes)?;
        if let Some(signature) = &signature {
            fs::write(snapshot.path().join("catalog.sig"), signature)?;
        }
        let manager = std::env::current_exe()?.with_file_name("rw-components.exe");
        Ok(Self {
            root: std::path::absolute(root)?,
            snapshot,
            manager,
            optional: pin["optional"].as_bool() == Some(true),
            signed: signature.is_some(),
            app_version: app_version.to_owned(),
        })
    }

    /// The snapshot's signature file, or `-` when none was given.
    fn signature_arg(&self) -> OsString {
        if self.signed {
            self.snapshot.path().join("catalog.sig").into_os_string()
        } else {
            NO_SIGNATURE.into()
        }
    }

    pub(crate) fn operation(&self, op: &str) -> Result<()> {
        let mut command = Command::new(&self.manager);
        command
            .args(["--app-version", &self.app_version, op])
            .arg(self.snapshot.path().join("catalog.json"))
            .arg(self.signature_arg())
            .arg(&self.root);
        if self.optional {
            command.args(["--include", "blender"]);
        }
        let result = command
            .stdout(std::process::Stdio::null())
            .status()
            .with_context(|| format!("starting installed rw-components {op}"))?;
        ensure!(result.success(), "rw-components {op} failed: {result}");
        Ok(())
    }

    pub(crate) fn executable(&self) -> Result<PathBuf> {
        // S5 authenticates the catalog (signature or pin), then checks the current
        // activation, archive and installed tree. An interrupted update may have a
        // physical but inactive tree.
        self.operation("verify")?;
        let expected = self.root.canonicalize()?.join(BLENDER_EXE);
        let exe = expected
            .canonicalize()
            .context("verified component lacks blender.exe")?;
        ensure!(
            expected == exe,
            "Blender resolves outside the pinned installation"
        );
        Ok(exe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release has no catalog signature: `-` reaches rw-components as `-`,
    /// and no signature file is made up in the snapshot.
    #[test]
    fn no_signature_is_carried_through_the_snapshot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let manifest = dir.path().join("vendor.windows-x64.json");
        fs::write(
            &manifest,
            serde_json::to_vec(
                &serde_json::json!({"components":[{"id":"blender","version":VERSION,"optional":true,
                "files":[{"sizeBytes":398426797,"sha256":ZIP_SHA256,"unpack":{"kind":"zip"}}]}]}),
            )?,
        )?;
        let pinned = Catalog::new(
            dir.path(),
            &manifest,
            Path::new(NO_SIGNATURE),
            "0.0.1-beta.1",
        )?;
        assert_eq!(pinned.signature_arg(), OsString::from("-"));
        assert!(pinned.snapshot.path().join("catalog.json").is_file());
        assert!(!pinned.snapshot.path().join("catalog.sig").exists());

        let sig = dir.path().join("vendor.windows-x64.sig");
        fs::write(&sig, b"00")?;
        let signed = Catalog::new(dir.path(), &manifest, &sig, "0.0.1-beta.1")?;
        let arg = PathBuf::from(signed.signature_arg());
        assert_eq!(arg, signed.snapshot.path().join("catalog.sig"));
        assert_eq!(fs::read(arg)?, b"00");
        assert!(
            Catalog::new(
                dir.path(),
                &manifest,
                &dir.path().join("absent.sig"),
                "0.0.1-beta.1"
            )
            .is_err()
        );
        Ok(())
    }
}
