#![cfg(rw_debug_catalog_keys)]
use anyhow::Result;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{path::Path, process::Command};

#[test]
fn signed_catalog_plan_requires_host_version_and_supports_dev_rotation() -> Result<()> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    for (prefix, generation) in [("v1", 1), ("", 2)] {
        let base = directory.join(prefix);
        let plan = |opts: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_rw-components"))
                .args(opts)
                .arg("plan")
                .arg(base.join("blender.windows-x64.json"))
                .arg(base.join("blender.windows-x64.sig"))
                .output()
        };
        let missing = plan(&[])?;
        assert!(!missing.status.success());
        assert!(String::from_utf8(missing.stderr)?.contains("--app-version VERSION"));
        let too_old = plan(&["--app-version", "0.0.1-rc.1"])?;
        assert!(!too_old.status.success());
        assert!(String::from_utf8(too_old.stderr)?.contains("calling app is 0.0.1-rc.1"));
        let ready = plan(&["--app-version", "0.0.1"])?;
        assert!(
            ready.status.success(),
            "{}",
            String::from_utf8_lossy(&ready.stderr)
        );
        let parsed: Value = serde_json::from_slice(&ready.stdout)?;
        assert_eq!(parsed["generation"], generation);
        let out = Command::new(env!("CARGO_BIN_EXE_rw-components"))
            .args(["--app-version", "0.0.1", "list"])
            .arg(base.join("blender.windows-x64.json"))
            .arg(base.join("blender.windows-x64.sig"))
            .output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let list: Value = serde_json::from_slice(&out.stdout)?;
        let key = if generation == 1 {
            include_str!("../src/spike-public.hex")
        } else {
            include_str!("../src/spike-v2-public.hex")
        };
        let expected = format!(
            "sha256:{}",
            hex::encode(Sha256::digest(hex::decode(key.trim())?))
        );
        assert_eq!(list["trust"], "development");
        assert_eq!(list["signingKeyId"], expected);
        let payload = &parsed["components"][0]["files"][0];
        let file = &list["components"][0]["files"][0];
        assert_eq!(file["name"], "blender-4.5.16-windows-x64.zip");
        assert_eq!(file["sizeBytes"], payload["sizeBytes"]);
        assert_eq!(file["sha256"], payload["sha256"]);
        println!(
            "generation {generation} list: {} {expected} {}",
            list["trust"], file["name"]
        );
        let count = parsed["components"][0]["files"][0]["urls"]
            .as_array()
            .unwrap()
            .len();
        assert_eq!(count, if generation == 1 { 1 } else { 3 });
        println!(
            "verified generation {generation}, sources {count}; absent and pre-release caller versions refused"
        );
    }
    Ok(())
}

#[test]
fn signed_vendor_listing_checks_the_installed_preset_bytes() -> Result<()> {
    use std::fs;
    let package = tempfile::tempdir()?;
    let manager = package.path().join("rw-components.exe");
    fs::copy(env!("CARGO_BIN_EXE_rw-components"), &manager)?;
    let catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../components");
    let signature = package.path().join("vendor.windows-x64.sig");
    fs::copy(catalog.join("vendor.windows-x64.dev.sig"), &signature)?;
    let list = || -> Result<Value> {
        let out = Command::new(&manager)
            .args(["--app-version", "0.0.1-beta.1", "list"])
            .arg(catalog.join("vendor.windows-x64.json"))
            .arg(&signature)
            .output()?;
        anyhow::ensure!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(serde_json::from_slice(&out.stdout)?)
    };
    let absent = list()?;
    assert_eq!(absent["trust"], "development");
    assert_eq!(
        absent["signingKeyId"],
        format!(
            "sha256:{}",
            hex::encode(Sha256::digest(hex::decode(
                include_str!("../src/dev-vendor-public.hex").trim()
            )?))
        )
    );
    assert_eq!(
        absent["components"][0]["files"][0]["name"],
        "model.safetensors"
    );
    assert!(absent["bundledAnchor"].is_null());
    assert_eq!(
        absent["missingFirstLaunchRoles"],
        serde_json::json!(["anchor"])
    );
    let voice_dir = package.path().join("assets/voice");
    fs::create_dir_all(&voice_dir)?;
    let path = voice_dir.join("charlotte.preset.json");
    let mut bytes = include_bytes!("../../../assets/voice/charlotte.preset.json").to_vec();
    fs::write(&path, &bytes)?;
    assert_eq!(fs::metadata(&path)?.len(), 5642);
    let valid = list()?;
    assert_eq!(valid["missingFirstLaunchRoles"], serde_json::json!([]));
    assert_eq!(Path::new(valid["bundledAnchor"].as_str().unwrap()), path);
    bytes[0] ^= 1;
    fs::write(&path, bytes)?;
    let changed = list()?;
    assert!(changed["bundledAnchor"].is_null());
    assert_eq!(
        changed["missingFirstLaunchRoles"],
        absent["missingFirstLaunchRoles"]
    );
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/blender.windows-x64.sig"),
        &signature,
    )?;
    let rejected = Command::new(&manager)
        .args(["--app-version", "0.0.1-beta.1", "list"])
        .arg(catalog.join("vendor.windows-x64.json"))
        .arg(&signature)
        .output()?;
    assert!(!rejected.status.success() && rejected.stdout.is_empty());
    let error = String::from_utf8(rejected.stderr)?;
    assert!(error.contains("signature rejected"));
    println!(
        "development signature with production-looking filename: {}; wrong signature: {}",
        absent["signingKeyId"],
        error.trim()
    );
    Ok(())
}

/// A development build checks signatures, so `-` (no signature file) is refused
/// with plain words. Only a release built without a publisher key, which pins the
/// catalog's SHA-256, accepts `-` (proved on the release binary by
/// tools/release/check_catalog_pin.py).
#[test]
fn a_development_manager_refuses_a_missing_signature() -> Result<()> {
    let catalog =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../components/vendor.windows-x64.json");
    for op in ["plan", "list"] {
        let out = Command::new(env!("CARGO_BIN_EXE_rw-components"))
            .args(["--app-version", "0.0.1-beta.1", op])
            .arg(&catalog)
            .arg("-")
            .output()?;
        assert!(!out.status.success() && out.stdout.is_empty());
        let error = String::from_utf8(out.stderr)?;
        assert!(error.contains("no signature file was given"), "{error}");
    }
    Ok(())
}
