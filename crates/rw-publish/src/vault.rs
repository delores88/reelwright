use crate::{Platform, identifier};
use anyhow::{Result, bail, ensure};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Security::Credentials::*;
use zeroize::Zeroizing;

/// Deliberately implements neither Display, Debug, Serialize nor Clone.
pub(crate) struct Secret(pub(crate) Zeroizing<String>);
impl Secret {
    pub fn from_native_oauth(value: String) -> Result<Self> {
        let value = Zeroizing::new(value);
        ensure!(
            !value.is_empty() && !value.chars().any(char::is_control),
            "invalid secret"
        );
        Ok(Self(value))
    }
}
pub(crate) trait Vault: Send {
    fn get(&self, key: &str) -> Result<Option<Secret>>;
    fn youtube_client_secret(&self, _client_id: &str) -> Result<Option<Secret>> {
        Ok(None)
    }
    fn linkedin_client_secret(&self, _client_id: &str) -> Result<Option<Secret>> {
        Ok(None)
    }
    fn instagram_client_secret(&self, _app_id: &str) -> Result<Option<Secret>> {
        Ok(None)
    }
    fn put(&self, key: &str, value: &Secret) -> Result<()>;
    fn remove(&self, key: &str) -> Result<()>;
}

pub(crate) fn grant_key(platform: Platform, account: &str, kind: &str) -> Result<String> {
    ensure!(
        identifier(account) && matches!(kind, "access" | "refresh"),
        "invalid grant key"
    );
    let data = serde_json::to_vec(&(platform, account, kind))?;
    Ok(format!("grant-{}", hex::encode(Sha256::digest(data))))
}
pub(crate) struct WindowsVault;
fn target(key: &str) -> Result<Vec<u16>> {
    ensure!(identifier(key), "invalid vault key");
    Ok(format!("DeloresAI/Reelwright/Publishing/v1/{key}")
        .encode_utf16()
        .chain([0])
        .collect())
}
/// Windows owns the credential allocation until CredFree.
struct Entry(*mut CREDENTIALW);
impl Drop for Entry {
    fn drop(&mut self) {
        unsafe { CredFree(self.0.cast()) }
    }
}
impl Entry {
    fn read(name: &[u16]) -> Result<Option<Self>> {
        let mut ptr = std::ptr::null_mut();
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) } == 0 {
            if std::io::Error::last_os_error().raw_os_error() == Some(1168) {
                return Ok(None);
            }
            bail!("native credential read unavailable");
        }
        Ok(Some(Self(ptr)))
    }

    fn blob_len(&self) -> Result<usize> {
        let c = unsafe { &*self.0 };
        ensure!(
            c.Type == CRED_TYPE_GENERIC
                && c.CredentialBlobSize > 0
                && c.CredentialBlobSize <= CRED_MAX_CREDENTIAL_BLOB_SIZE
                && !c.CredentialBlob.is_null(),
            "invalid stored credential"
        );
        Ok(c.CredentialBlobSize as usize)
    }

    fn blob(&self) -> Result<&[u8]> {
        let len = self.blob_len()?;
        Ok(unsafe { std::slice::from_raw_parts((*self.0).CredentialBlob, len) })
    }

    fn desktop_secret(&self) -> Result<Secret> {
        // Windows Credential Manager stores a manually entered password as UTF-16LE.
        let bytes = self.blob()?;
        ensure!(bytes.len() % 2 == 0, "invalid desktop client registration");
        let wide = Zeroizing::new(
            bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>(),
        );
        let text = String::from_utf16(&wide)
            .map_err(|_| anyhow::anyhow!("invalid desktop client registration"))?;
        Secret::from_native_oauth(text)
    }

    fn registered_for(&self, client_id: &str) -> bool {
        let user = unsafe { (*self.0).UserName };
        // CredReadW supplies a NUL-terminated username. Stop at the first mismatch,
        // including an early NUL, before advancing to the next code unit.
        !user.is_null()
            && client_id
                .encode_utf16()
                .chain([0])
                .enumerate()
                .all(|(i, ch)| unsafe { *user.add(i) == ch })
    }

    /// The credential's public UserName (an app ID), never its blob.
    fn user_name(&self) -> Option<String> {
        let user = unsafe { (*self.0).UserName };
        if user.is_null() {
            return None;
        }
        let len = (0..256).find(|&i| unsafe { *user.add(i) } == 0)?;
        String::from_utf16(unsafe { std::slice::from_raw_parts(user, len) }).ok()
    }
}

fn youtube_credential() -> Result<Option<Entry>> {
    build_credential("Reelwright/build/youtube-client-secret")
}

fn linkedin_credential() -> Result<Option<Entry>> {
    build_credential("Reelwright/build/linkedin-client-secret")
}

fn instagram_credential() -> Result<Option<Entry>> {
    build_credential("Reelwright/build/instagram-client-secret")
}

fn build_credential(target: &str) -> Result<Option<Entry>> {
    let name: Vec<u16> = target.encode_utf16().chain([0]).collect();
    Entry::read(&name)
}

fn stored_registration_present(entry: Option<&Entry>, client_id: &str) -> Result<bool> {
    let Some(entry) = entry.filter(|entry| entry.registered_for(client_id)) else {
        return Ok(false);
    };
    ensure!(
        entry.blob_len()? % 2 == 0,
        "invalid desktop client registration"
    );
    Ok(true)
}

/// Whether the native host has a desktop registration for this exact public
/// YouTube client ID. Checks registration metadata only and returns false if
/// unavailable. Account grants and platform approval are separate.
pub fn youtube_registration_present(public_client_id: &str) -> bool {
    registration_present_with(
        public_client_id,
        |id| stored_registration_present(youtube_credential()?.as_ref(), id),
        embedded_youtube_registration,
    )
}

/// Whether Windows Credential Manager holds a registration for this exact
/// public LinkedIn client ID. Only the username and blob metadata are checked.
pub fn linkedin_registration_present(public_client_id: &str) -> bool {
    crate::oauth::valid_public_client_id(public_client_id)
        && linkedin_credential()
            .and_then(|entry| stored_registration_present(entry.as_ref(), public_client_id))
            .unwrap_or(false)
}

/// Whether Windows Credential Manager holds a local Instagram registration for
/// this exact public Instagram app ID. Only the username and blob metadata are checked.
pub fn instagram_registration_present(app_id: &str) -> bool {
    crate::oauth::valid_instagram_app_id(app_id)
        && instagram_credential()
            .and_then(|entry| stored_registration_present(entry.as_ref(), app_id))
            .unwrap_or(false)
}

/// The public Instagram app ID named by the local registration's UserName, for a
/// development build compiled without one. The secret blob is not read.
pub fn instagram_registered_app_id() -> Option<String> {
    let entry = instagram_credential().ok().flatten()?;
    let id = entry.user_name()?;
    (crate::oauth::valid_instagram_app_id(&id)
        && stored_registration_present(Some(&entry), &id).unwrap_or(false))
    .then_some(id)
}

fn registration_present_with<'a>(
    client_id: &str,
    stored: impl FnOnce(&str) -> Result<bool>,
    embedded: impl FnOnce() -> Result<Option<&'a [u8]>>,
) -> bool {
    if !crate::oauth::valid_public_client_id(client_id) {
        return false;
    }
    match stored(client_id) {
        Ok(true) => true,
        Err(_) => false,
        Ok(false) => embedded().ok().flatten().is_some_and(|bytes| {
            desktop_registration_fields(bytes).is_ok_and(|(id, _)| id == client_id.as_bytes())
        }),
    }
}

/// Read the private build's optional neutral-language RCDATA from this executable.
fn embedded_youtube_registration() -> Result<Option<&'static [u8]>> {
    use windows_sys::Win32::System::LibraryLoader::{
        FindResourceExW, GetModuleHandleW, LoadResource, LockResource, SizeofResource,
    };
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    ensure!(!module.is_null(), "native executable unavailable");
    let resource =
        unsafe { FindResourceExW(module, 10usize as *const u16, 31051usize as *const u16, 0) };
    if resource.is_null() {
        if matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(1812..=1815)
        ) {
            return Ok(None);
        }
        bail!("native desktop registration unavailable");
    }
    let size = unsafe { SizeofResource(module, resource) } as usize;
    ensure!(
        (1..=775).contains(&size),
        "invalid embedded desktop registration"
    );
    let handle = unsafe { LoadResource(module, resource) };
    ensure!(!handle.is_null(), "native desktop registration unavailable");
    let data = unsafe { LockResource(handle) };
    ensure!(!data.is_null(), "native desktop registration unavailable");
    // Windows keeps resource bytes mapped while the executable is loaded.
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) };
    Ok(Some(bytes))
}

fn desktop_registration_fields(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    let invalid = || anyhow::anyhow!("invalid embedded desktop registration");
    let payload = bytes.strip_prefix(b"RWYT1\0").ok_or_else(invalid)?;
    let separator = payload
        .iter()
        .take(257)
        .position(|&b| b == 0)
        .ok_or_else(invalid)?;
    ensure!(
        (1..=256).contains(&separator),
        "invalid embedded desktop registration"
    );
    let value = &payload[separator + 1..];
    ensure!(
        (1..=512).contains(&value.len()),
        "invalid embedded desktop registration"
    );
    Ok((&payload[..separator], value))
}

fn decode_desktop_registration(bytes: &[u8], client_id: &str) -> Result<Option<Secret>> {
    let (id, value) = desktop_registration_fields(bytes)?;
    ensure!(
        value.iter().all(u8::is_ascii_graphic),
        "invalid embedded desktop registration"
    );
    if id != client_id.as_bytes() {
        return Ok(None);
    }
    let value = std::str::from_utf8(value)?;
    Ok(Some(Secret::from_native_oauth(value.into())?))
}

impl Vault for WindowsVault {
    fn get(&self, key: &str) -> Result<Option<Secret>> {
        let Some(entry) = Entry::read(&target(key)?)? else {
            return Ok(None);
        };
        let text = std::str::from_utf8(entry.blob()?)
            .map_err(|_| anyhow::anyhow!("invalid stored credential"))?;
        Ok(Some(Secret::from_native_oauth(text.into())?))
    }

    fn youtube_client_secret(&self, client_id: &str) -> Result<Option<Secret>> {
        let Some(entry) = youtube_credential()?.filter(|entry| entry.registered_for(client_id))
        else {
            return match embedded_youtube_registration()? {
                Some(bytes) => decode_desktop_registration(bytes, client_id),
                None => Ok(None),
            };
        };
        Ok(Some(entry.desktop_secret()?))
    }

    fn linkedin_client_secret(&self, client_id: &str) -> Result<Option<Secret>> {
        if !crate::oauth::valid_public_client_id(client_id) {
            return Ok(None);
        }
        linkedin_credential()?
            .filter(|entry| entry.registered_for(client_id))
            .map(|entry| entry.desktop_secret())
            .transpose()
    }

    fn instagram_client_secret(&self, app_id: &str) -> Result<Option<Secret>> {
        if !crate::oauth::valid_instagram_app_id(app_id) {
            return Ok(None);
        }
        instagram_credential()?
            .filter(|entry| entry.registered_for(app_id))
            .map(|entry| entry.desktop_secret())
            .transpose()
    }

    fn put(&self, key: &str, value: &Secret) -> Result<()> {
        let mut name = target(key)?;
        let data = value.0.as_bytes();
        ensure!(
            data.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize,
            "secret too large for Credential Manager"
        );
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            CredentialBlobSize: data.len() as u32,
            CredentialBlob: data.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        ensure!(
            unsafe { CredWriteW(&cred, 0) } != 0,
            "native credential storage unavailable"
        );
        Ok(())
    }
    fn remove(&self, key: &str) -> Result<()> {
        let name = target(key)?;
        ensure!(
            unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0
                || std::io::Error::last_os_error().raw_os_error() == Some(1168),
            "native credential removal unavailable"
        );
        Ok(())
    }
}

/* ------------------------------------------------------------ setup-time secrets (docs/SOCIAL-SETUP.md §5, §7) */

/// The platforms a setup chat may store a secret for.
const SETUP_PLATFORMS: [&str; 4] = ["youtube", "linkedin", "instagram", "tiktok"];

fn setup_kind(kind: &str) -> bool {
    (1..=40).contains(&kind.len()) && kind.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The Credential Manager target of an app registration's private half: the
/// same `Reelwright/build/<platform>-client-secret` slot the sign-in reads,
/// with the public app ID as its UserName.
pub fn build_registration_target(platform: &str) -> Result<String> {
    ensure!(SETUP_PLATFORMS.contains(&platform), "unknown platform");
    Ok(format!("Reelwright/build/{platform}-client-secret"))
}

/// The Credential Manager target of another setup-time secret (a key or a
/// password the user chose to keep): Reelwright's own namespace, never a grant.
pub fn setup_secret_target(platform: &str, kind: &str) -> Result<String> {
    ensure!(SETUP_PLATFORMS.contains(&platform) && setup_kind(kind), "invalid setup secret name");
    let name: Vec<u16> = target(&format!("setup-{platform}-{}", kind.replace('_', "-")))?;
    Ok(String::from_utf16_lossy(&name[..name.len() - 1]))
}

fn write_generic(target: &str, user: Option<&str>, blob: &[u8]) -> Result<()> {
    ensure!(
        !blob.is_empty() && blob.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize,
        "secret too large for Credential Manager"
    );
    let mut name: Vec<u16> = target.encode_utf16().chain([0]).collect();
    let mut user: Option<Vec<u16>> = user.map(|u| u.encode_utf16().chain([0]).collect());
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        UserName: user.as_mut().map_or(std::ptr::null_mut(), |u| u.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    ensure!(
        unsafe { CredWriteW(&cred, 0) } != 0,
        "native credential storage unavailable"
    );
    Ok(())
}

/// Store an app registration's private half where the sign-in reads it
/// (UTF-16LE, as Credential Manager keeps a typed password), bound to its
/// public app ID. The value is never returned or logged.
pub fn store_build_registration(platform: &str, public_id: &str, value: &str) -> Result<String> {
    ensure!(crate::oauth::valid_public_client_id(public_id), "invalid public app ID");
    ensure!(!value.is_empty() && !value.chars().any(char::is_control), "invalid secret");
    let target = build_registration_target(platform)?;
    let wide = Zeroizing::new(value.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>());
    write_generic(&target, Some(public_id), &wide)?;
    Ok(target)
}

/// Store another setup-time secret (UTF-8) under Reelwright's own namespace.
pub fn store_setup_secret(platform: &str, kind: &str, value: &str) -> Result<String> {
    ensure!(!value.is_empty() && !value.chars().any(char::is_control), "invalid secret");
    let target = setup_secret_target(platform, kind)?;
    write_generic(&target, None, value.as_bytes())?;
    Ok(target)
}

/// Whether an app registration is stored for this platform, and the public app
/// ID it is bound to (its UserName; empty if it has none). The secret is not read.
pub fn stored_build_registration(platform: &str) -> Result<Option<String>> {
    Ok(build_credential(&build_registration_target(platform)?)?.map(|entry| entry.user_name().unwrap_or_default()))
}

/// Whether a setup-time secret of this kind is stored for this platform. The value is not read.
pub fn setup_secret_present(platform: &str, kind: &str) -> Result<bool> {
    let name: Vec<u16> = setup_secret_target(platform, kind)?.encode_utf16().chain([0]).collect();
    Ok(Entry::read(&name)?.is_some())
}

/// A stored setup-time item's value, by its target (only the two shapes
/// below), for the host's redaction list only: never logged or shown.
pub fn read_setup_target(target: &str) -> Result<Option<Zeroizing<String>>> {
    ensure!(is_setup_target(target), "not a setup secret");
    let Some(entry) = build_credential(target)? else { return Ok(None) };
    if target.starts_with("Reelwright/build/") {
        return Ok(Some(entry.desktop_secret()?.0));
    }
    let text = std::str::from_utf8(entry.blob()?).map_err(|_| anyhow::anyhow!("invalid stored credential"))?;
    Ok(Some(Zeroizing::new(text.to_owned())))
}

fn is_setup_target(target: &str) -> bool {
    SETUP_PLATFORMS.iter().any(|p| target == format!("Reelwright/build/{p}-client-secret"))
        || target.strip_prefix("DeloresAI/Reelwright/Publishing/v1/setup-").is_some_and(|rest| identifier(&format!("setup-{rest}")))
}

/// Delete a stored setup-time secret by its target (only the two shapes above).
pub fn remove_setup_target(target: &str) -> Result<()> {
    ensure!(is_setup_target(target), "not a setup secret");
    let name: Vec<u16> = target.encode_utf16().chain([0]).collect();
    ensure!(
        unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0
            || std::io::Error::last_os_error().raw_os_error() == Some(1168),
        "native credential removal unavailable"
    );
    Ok(())
}

#[cfg(test)]
mod registration_tests {
    use super::*;

    #[test]
    fn embedded_registration_is_bound_to_the_client_and_rejects_malformed_data() {
        let example = b"RWYT1\0fixture\0test-only";
        assert_eq!(
            decode_desktop_registration(example, "fixture")
                .unwrap()
                .unwrap()
                .0
                .as_str(),
            "test-only"
        );
        assert!(
            decode_desktop_registration(example, "other")
                .unwrap()
                .is_none()
        );
        for invalid in [
            b"bad-header\0fixture\0test-only".as_slice(),
            b"RWYT1\0fixture",
            b"RWYT1\0\0test-only",
            b"RWYT1\0fixture\0",
            b"RWYT1\0fixture\0test-only\0",
            b"RWYT1\0fixture\0test\nonly",
        ] {
            assert!(decode_desktop_registration(invalid, "fixture").is_err());
        }
    }
}

#[cfg(test)]
#[path = "registration_presence_tests.rs"]
mod registration_presence_tests;
