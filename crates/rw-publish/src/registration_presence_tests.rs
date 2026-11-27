use super::*;

// A stack-owned Win32 record. The fake blob contains only NUL code units, so
// attempting to decode it as an OAuth parameter would fail.
fn with_entry<T>(username: &str, blob: &mut [u8], f: impl FnOnce(&Entry) -> T) -> T {
    let mut username: Vec<u16> = username.encode_utf16().chain([0]).collect();
    let mut credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        UserName: username.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        ..Default::default()
    };
    // Only OS-owned allocations may be released with CredFree.
    f(&std::mem::ManuallyDrop::new(Entry(&mut credential)))
}

const CLIENT: &str = "test-desktop.apps.invalid";
const RESOURCE: &[u8] = b"RWYT1\0test-desktop.apps.invalid\0sample";

#[test]
fn registration_presence_uses_matching_vault_metadata_without_decoding_the_blob() {
    with_entry(CLIENT, &mut [0; 8], |entry| {
        assert!(registration_present_with(
            CLIENT,
            |id| stored_registration_present(Some(entry), id),
            || panic!("a matching vault entry takes precedence"),
        ));
        for other in [
            "Test-desktop.apps.invalid",
            "test-desktop",
            "test-desktop.apps.invalid-2",
        ] {
            assert!(!registration_present_with(
                other,
                |id| stored_registration_present(Some(entry), id),
                || Ok(None),
            ));
        }
    });
    for bytes in [0, 1, CRED_MAX_CREDENTIAL_BLOB_SIZE as usize + 2] {
        with_entry(CLIENT, &mut vec![0; bytes], |entry| {
            assert!(!registration_present_with(
                CLIENT,
                |id| stored_registration_present(Some(entry), id),
                || panic!("a malformed matching vault entry blocks fallback"),
            ));
        });
    }
}

#[test]
fn registration_presence_accepts_matching_embedded_registration_as_fallback() {
    with_entry("different-client", &mut [0; 8], |entry| {
        for stored in [None, Some(entry)] {
            assert!(registration_present_with(
                CLIENT,
                |id| stored_registration_present(stored, id),
                || Ok(Some(RESOURCE)),
            ));
        }
    });
    let oversized = [
        b"RWYT1\0test-desktop.apps.invalid\0".as_slice(),
        &[b'x'; 513],
    ]
    .concat();
    for resource in [
        None,
        Some(b"RWYT1\0other\0sample".as_slice()),
        Some(b"RWYT1\0test-desktop.apps.invalid\0"),
        Some(b"unknown\0test-desktop.apps.invalid\0sample"),
        Some(&oversized),
    ] {
        assert!(!registration_present_with(
            CLIENT,
            |_| Ok(false),
            || Ok(resource)
        ));
    }
}

#[test]
fn registration_presence_fails_closed_on_invalid_ids_and_unavailable_registration() {
    for invalid in ["", "bad\0id", "a space", &"x".repeat(256)] {
        assert!(!registration_present_with(
            invalid,
            |_| panic!("invalid ID must skip the vault"),
            || panic!("invalid ID must skip the resource"),
        ));
    }
    assert!(!registration_present_with(
        CLIENT,
        |_| anyhow::bail!("fixture read failure"),
        || panic!("the exchange cannot bypass a vault failure"),
    ));
    assert!(!registration_present_with(
        CLIENT,
        |_| Ok(false),
        || anyhow::bail!("fixture resource failure"),
    ));
    let _: fn(&str) -> bool = crate::youtube_registration_present;
}
