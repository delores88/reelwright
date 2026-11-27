use sha2::{Digest, Sha256};
use std::{env, path::Path};

/// The catalog that ships inside the installer beside rw-components.exe.
const CATALOG: &str = "../../components/vendor.windows-x64.json";

fn main() {
    println!("cargo:rerun-if-env-changed=RW_COMPONENT_PUBLIC_KEY_HEX");
    println!("cargo:rerun-if-changed={CATALOG}");
    println!("cargo:rustc-check-cfg=cfg(rw_debug_catalog_keys)");
    println!("cargo:rustc-check-cfg=cfg(rw_pinned_catalog)");
    match env::var("RW_COMPONENT_PUBLIC_KEY_HEX") {
        // A publisher key: catalogs are verified by signature (docs/RELEASE-KEYS.md, "Later").
        Ok(key) => {
            assert!(
                key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()),
                "RW_COMPONENT_PUBLIC_KEY_HEX must contain exactly 64 hex digits"
            );
            assert!(
                ![
                    include_str!("src/spike-public.hex"),
                    include_str!("src/spike-v2-public.hex"),
                    include_str!("src/dev-vendor-public.hex")
                ]
                .iter()
                .any(|spike| spike.trim().eq_ignore_ascii_case(&key)),
                "a spike catalog key cannot be used as the publisher key"
            );
        }
        Err(env::VarError::NotPresent) if env::var("PROFILE").as_deref() == Ok("debug") => {
            println!("cargo:rustc-cfg=rw_debug_catalog_keys");
        }
        // A release without a publisher key accepts exactly the catalog it ships with: the
        // SHA-256 of these bytes is compiled in, and the installer's own hash covers both.
        Err(env::VarError::NotPresent) => {
            let path = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join(CATALOG);
            let bytes = std::fs::read(&path).unwrap_or_else(|e| {
                panic!(
                    "a release build pins {}, which could not be read: {e}",
                    path.display()
                )
            });
            assert!(
                !bytes.is_empty() && bytes.len() <= 256 * 1024,
                "the pinned catalog must hold 1 to 262,144 bytes"
            );
            let digest = hex::encode(Sha256::digest(&bytes));
            println!("cargo:rustc-cfg=rw_pinned_catalog");
            println!("cargo:rustc-env=RW_COMPONENT_CATALOG_SHA256={digest}");
        }
        Err(env::VarError::NotUnicode(_)) => {
            panic!("RW_COMPONENT_PUBLIC_KEY_HEX must contain exactly 64 hex digits")
        }
    }
}
