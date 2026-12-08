//! Reelwright's deliberately narrow, locally anchored Marketplace update authority.
//! Ported from CodaClauda 58712b2 (adapted there from DeloresAI metadata.rs/review.rs);
//! see docs/UPDATER.md, "Provenance".
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub type Result<T> = std::result::Result<T, String>;
/// The only Marketplace origin a shipped build talks to. The loopback override
/// used by the updater's own tests exists only under `cfg(test)` (see [`origin`]).
pub const ORIGIN: &str = "https://deloresai.com";
pub const APP: &str = "reelwright";
pub const PUBLISHER: &str = "idFUpIv8h0zRX8OxpjsAWgQk";
/// delores88/reelwright on GitHub (numeric repository id).
pub const REPOSITORY: u64 = 1474699701;
/// The installer asset's product prefix. It must never change: an installed
/// copy accepts only `Reelwright_<version>_x64-setup.exe`, so a renamed asset
/// would strand every earlier install (RTXBridge had to keep its pre-rename name).
pub const ASSET_PREFIX: &str = "Reelwright";
/// Reelwright's page on the DeloresAI Marketplace (its `/apps/<slug>` page),
/// where a person gets a release this copy cannot verify. Never fetched.
pub const MARKETPLACE_PAGE: &str = "https://deloresai.com/apps/reelwright";
const POLICY: &str = "2026-09-10.release.1";
const REQUIRED: [&str; 8] = [
    "file.identity",
    "package.identity",
    "publisher.authorization",
    "release.source-binding",
    "malware.scan",
    "artifact.sbom",
    "source.dependencies",
    "source.secrets",
];
const INVALID: &str =
    "The signed Marketplace approval is invalid or does not authorize this Reelwright installer.";
/// A correctly signed approval that is not valid at this PC's time: most
/// often the PC's clock is wrong (review of 69dfe16, P3).
pub const CLOCK: &str = "The Marketplace's signed approval is not valid at this PC's current date and time. Check that the PC's date and time are right (Windows Settings > Time & language > Date & time), then request new browser approval.";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Envelope {
    pub payload: String,
    pub signature: String,
    pub key_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Metadata {
    schema_version: u32,
    sequence: u64,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    artifact: Value,
    purpose: String,
    protocol_version: u32,
    release_review: Envelope,
    #[serde(default)]
    install: Option<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReviewPayload {
    purpose: String,
    key_id: String,
    report: Value,
}
#[derive(Clone)]
pub struct Artifact {
    pub raw: Value,
    pub id: String,
    pub version: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Clone)]
pub struct Verified {
    pub artifact: Artifact,
    pub envelope: Envelope,
    pub expires_at: DateTime<Utc>,
    pub sequence: u64,
    pub payload_digest: String,
    pub header_offset: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Watermark {
    sequence: u64,
    payload_digest: String,
    observed_at: DateTime<Utc>,
}

/// The Marketplace origin for requests and approval addresses. Every shipped
/// build (debug or release) returns [`ORIGIN`]; only the updater's own test
/// build can point it at a loopback fake Marketplace.
pub fn origin() -> String {
    #[cfg(test)]
    if let Some(origin) = crate::update_testkit::origin() {
        return origin;
    }
    ORIGIN.to_owned()
}

/// The version this copy installs as: tauri.conf.json's `version`, which
/// names the installer (`Reelwright_<version>_x64-setup.exe`) and the Windows
/// Apps entry. Like Tauri, it falls back to the Cargo package version when the
/// field is absent. (The workspace's Cargo version can differ; it is not used.)
pub fn installed_version() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        serde_json::from_str::<Value>(include_str!("../tauri.conf.json"))
            .ok()
            .and_then(|config| config["version"].as_str().map(str::to_owned))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
    })
}

pub fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
pub fn sha(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn text(v: &Value) -> Result<&str> {
    v.as_str().ok_or_else(|| INVALID.into())
}
/// Non-blank text of at most `n` characters (counted as the Marketplace's own
/// client counts them, review.rs `bounded`: characters, not bytes).
fn bounded(v: &Value, n: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= n)
}
fn timestamp(v: &Value) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text(v)?)
        .map(|x| x.with_timezone(&Utc))
        .map_err(|_| INVALID.into())
}
/// `value` is a time no more than `days` before `at`, and no more than 30
/// seconds after it: the clock skew between the Marketplace's scanners that
/// its own client allows (review.rs `recent`).
fn recent(value: &Value, at: DateTime<Utc>, days: i64) -> bool {
    timestamp(value).is_ok_and(|t| {
        t <= at + chrono::Duration::seconds(30) && at - t <= chrono::Duration::days(days)
    })
}
fn require(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(INVALID.into()) }
}

/// The one installer name this product accepts for `version`.
pub fn installer_name(version: &str) -> String {
    format!("{ASSET_PREFIX}_{version}_x64-setup.exe")
}

/// The release's source visibility as the Marketplace signs it. Its catalog
/// copies the release manifest's declaration into the artifact, defaulting to
/// "public" when a version-1 manifest omits it (DeloresAI
/// services/api/src/catalog.ts:66 and :126); the release review signs the
/// same declaration into its rights evidence (static-review.ts:347), and
/// admission refuses a review whose rights differ from the manifest
/// (release-admission.ts:220). Reelwright's own release is public-source
/// (tools/release/manifest.template.json); a private-source release is signed
/// "private" in both places; anything other than "public" or "private" is
/// refused.
fn source_visibility(artifact: &Value) -> Result<&'static str> {
    match artifact.get("sourceVisibility") {
        None => Ok("public"),
        Some(v) if v == "public" => Ok("public"),
        Some(v) if v == "private" => Ok("private"),
        Some(_) => Err(INVALID.into()),
    }
}

pub fn artifact(value: &Value) -> Result<Artifact> {
    let id = text(&value["id"])?;
    let version = text(&value["version"])?;
    let parsed = semver::Version::parse(version).map_err(|_| INVALID.to_owned())?;
    let hash = text(&value["sha256"])?;
    let size = value["size"].as_u64().ok_or(INVALID)?;
    require(
        safe_id(id)
            && value["appId"] == APP
            && value["publisherId"] == PUBLISHER
            && value["repositoryId"] == REPOSITORY
            && value["status"] == "accepted"
            && value["revoked"] == false
            && value["channel"] == "stable"
            && parsed.pre.is_empty()
            && parsed.build.is_empty()
            && parsed.to_string() == version
            && value["os"] == "windows"
            && value["architectures"] == json!(["x64"])
            && value["format"] == "nsis"
            && value["installationAdapter"] == "windows-nsis"
            && value["verificationLevel"] == "release-baseline"
            && value["verificationMethod"] == "automated-static"
            && value["policyVersion"] == POLICY
            && value["acceptancePolicy"] == "immutable-release"
            && size > 0
            && size <= 2_000_000_000
            && sha(hash),
    )?;
    source_visibility(value)?;
    require(value["sourceCommit"].as_str().is_some_and(|s| {
        s.len() == 40
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }))?;
    for key in ["releaseId", "assetId"] {
        require(
            value[key]
                .as_u64()
                .is_some_and(|x| x > 0 && x <= 9_007_199_254_740_991),
        )?;
    }
    let filename = text(&value["filename"])?;
    // One installer name, forever (see ASSET_PREFIX). Every other identity and
    // hash check is unchanged from the ported verifier.
    require(filename == installer_name(version))?;
    // The upstream URL is identity evidence only. The client never fetches it.
    let expected =
        format!("https://github.com/delores88/reelwright/releases/download/v{version}/{filename}");
    require(value["url"] == expected)?;
    Ok(Artifact {
        raw: value.clone(),
        id: id.into(),
        version: version.into(),
        size,
        sha256: hash.into(),
    })
}
pub fn select(catalog: &Value, current: &str) -> Result<Option<Artifact>> {
    require(catalog["app"]["id"] == APP && catalog["app"]["slug"] == APP)?;
    let current = semver::Version::parse(current)
        .map_err(|_| "The installed version cannot be compared safely.")?;
    let list = catalog["artifacts"].as_array().ok_or(INVALID)?;
    let mut found: Option<(semver::Version, Artifact)> = None;
    for raw in list {
        if let Ok(a) = artifact(raw) {
            let v = semver::Version::parse(&a.version).map_err(|_| INVALID)?;
            if v > current && found.as_ref().is_none_or(|(old, _)| v > *old) {
                found = Some((v, a));
            }
        }
    }
    Ok(found.map(|(_, a)| a))
}
/// The newest Reelwright for this PC that the catalog lists but this copy
/// cannot verify, by its version (review of 69dfe16, P2): an accepted,
/// unrevoked, stable release of this app for Windows x64, newer than
/// `current`, that [`artifact`] refuses (a policy, verification level,
/// format or name this copy does not know). [`select`] skips such an entry;
/// this names it so Settings > Updates can say so instead of "no newer
/// release". It is never offered, approved or installed.
pub fn newer_unverifiable(catalog: &Value, current: &str) -> Option<String> {
    if catalog["app"]["id"] != APP || catalog["app"]["slug"] != APP {
        return None;
    }
    let current = semver::Version::parse(current).ok()?;
    let mut newest: Option<semver::Version> = None;
    for raw in catalog["artifacts"].as_array()? {
        if artifact(raw).is_ok() {
            continue;
        }
        let Some(version) = raw["version"].as_str().and_then(|v| semver::Version::parse(v).ok()) else {
            continue;
        };
        let for_this_pc = raw["appId"] == APP
            && raw["channel"] == "stable"
            && raw["status"] == "accepted"
            && raw["revoked"] != true
            && raw["os"] == "windows"
            && raw["architectures"]
                .as_array()
                .is_some_and(|list| list.iter().any(|a| a == "x64"));
        if for_this_pc
            && version.pre.is_empty()
            && version.build.is_empty()
            && version > current
            && newest.as_ref().is_none_or(|n| version > *n)
        {
            newest = Some(version);
        }
    }
    newest.map(|v| v.to_string())
}
/// The words for [`newer_unverifiable`]'s finding.
pub fn unverifiable_message(version: &str) -> String {
    format!("A newer Reelwright ({version}) exists that this copy cannot verify; get it from the DeloresAI Marketplace page: {MARKETPLACE_PAGE}")
}
fn decode(envelope: &Envelope, keys: &BTreeMap<String, String>) -> Result<Vec<u8>> {
    require(
        envelope.payload.len() <= 262_144
            && envelope.signature.len() <= 100
            && envelope.key_id.len() <= 128,
    )?;
    // A key this copy does not hold (a rotated key): say where the newer Reelwright is.
    let encoded = keys.get(&envelope.key_id).ok_or_else(|| format!("Marketplace signing key is not trusted by this Reelwright build; verification cannot be bypassed. Get the newer Reelwright from the DeloresAI Marketplace page: {MARKETPLACE_PAGE}"))?;
    let key: [u8; 32] = STANDARD
        .decode(encoded)
        .map_err(|_| INVALID)?
        .try_into()
        .map_err(|_| INVALID)?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| INVALID)?;
    let bytes = STANDARD.decode(&envelope.payload).map_err(|_| INVALID)?;
    let sig = Signature::from_slice(&STANDARD.decode(&envelope.signature).map_err(|_| INVALID)?)
        .map_err(|_| INVALID)?;
    key.verify_strict(&bytes, &sig).map_err(|_| INVALID)?;
    require(
        STANDARD.encode(&bytes) == envelope.payload
            && STANDARD.encode(sig.to_bytes()) == envelope.signature,
    )?;
    Ok(bytes)
}
pub fn verify(envelope: &Envelope, expected: &Artifact, now: DateTime<Utc>) -> Result<Verified> {
    // Test builds sign with synthetic keys made at test time; shipped builds
    // trust only the two bundled, separate, purpose-scoped maps.
    #[cfg(test)]
    if let Some((acquisition, review)) = crate::update_testkit::authority() {
        return verify_with_keys(envelope, expected, now, &acquisition, &review);
    }
    let acquisition =
        serde_json::from_str(include_str!("update-acquisition-keys.json")).map_err(|_| INVALID)?;
    let review =
        serde_json::from_str(include_str!("update-review-keys.json")).map_err(|_| INVALID)?;
    verify_with_keys(envelope, expected, now, &acquisition, &review)
}
fn verify_with_keys(
    envelope: &Envelope,
    expected: &Artifact,
    now: DateTime<Utc>,
    acquisition: &BTreeMap<String, String>,
    review: &BTreeMap<String, String>,
) -> Result<Verified> {
    let bytes = decode(envelope, acquisition)?;
    let m: Metadata = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    require(
        m.schema_version == 1
            && m.sequence > 0
            && m.purpose == "deloresai-native-acquisition"
            && m.protocol_version == 2
            && m.install.is_none()
            && m.expires_at > m.issued_at
            && m.expires_at - m.issued_at <= chrono::Duration::minutes(10)
            && m.artifact == expected.raw,
    )?;
    // Bounds against this PC's clock: checked last, so only an approval that
    // is otherwise valid is refused with words about the date and time.
    let mut on_time = m.issued_at <= now + chrono::Duration::seconds(30) && m.expires_at > now;
    let a = artifact(&m.artifact)?;
    let r: ReviewPayload =
        serde_json::from_slice(&decode(&m.release_review, review)?).map_err(|_| INVALID)?;
    require(r.purpose == "deloresai-release-review" && r.key_id == m.release_review.key_id)?;
    let r = &r.report;
    let v = &a.raw;
    let binding = json!({"appId":APP,"publisherId":PUBLISHER,"repositoryId":REPOSITORY,"sourceCommit":v["sourceCommit"],"releaseId":v["releaseId"],"assetId":v["assetId"],"sha256":a.sha256,"size":a.size,"os":"windows","architectures":["x64"],"format":"nsis"});
    let verified = timestamp(&r["verifiedAt"])?;
    let expired = timestamp(&r["expiresAt"])?;
    require(
        r["schemaVersion"] == 1
            && r["policyVersion"] == POLICY
            && r["verificationMethod"] == "automated-static"
            && r["binding"] == binding
            && r["manifestSha256"] == v["manifestSha256"]
            && sha(text(&r["manifestSha256"])?)
            && timestamp(&v["acceptedAt"])? == verified
            && timestamp(&v["expiresAt"])? == expired
            && expired > verified
            && expired - verified <= chrono::Duration::days(7)
            && matches!(text(&r["osSigning"])?, "unsigned-disclosed" | "verified")
            && v["signing"] == r["osSigning"],
    )?;
    // Protocol 2 retains immutable approval, including truthful historical scan dates.
    let e = &r["evidence"];
    let p = &e["package"];
    let malware = &e["malware"];
    on_time &= verified <= now + chrono::Duration::seconds(30);
    let offset = p["headerOffset"].as_u64().ok_or(INVALID)?;
    // Distribution rights: free use and Marketplace distribution are always
    // required. The signed visibility must equal the signed artifact's own
    // (both "private" for a private-source release, both "public" otherwise),
    // as the Marketplace's desktop client checks (DeloresAI apps/desktop/src-tauri/src/review.rs:229-235).
    let visibility = source_visibility(v)?;
    require(
        e["sha256"] == a.sha256
            && e["size"] == a.size
            && p["format"] == "nsis"
            && p["architecture"] == "x64"
            && sha(text(&p["payloadSha256"])?)
            && offset < a.size
            && offset < 16 * 1024 * 1024
            && e["rights"]["freeUse"] == true
            && e["rights"]["marketplaceDistribution"] == true
            && e["rights"]["sourceVisibility"] == visibility
            && malware["engine"] == "ClamAV"
            && bounded(&malware["engineVersion"], 80)
            && bounded(&malware["signatureVersion"], 80)
            && malware["result"] == "no-threats-found"
            && malware["exitCode"] == 0
            && recent(&malware["scannedAt"], verified, 1)
            && recent(
                &malware["signatureUpdatedAt"],
                timestamp(&malware["scannedAt"])?,
                3,
            ),
    )?;
    let auto = &r["automation"];
    require(
        bounded(&auto["jobId"], 128)
            && bounded(&auto["executionId"], 1000)
            && sha(text(&auto["nonce"])?)
            && sha(text(&auto["reportSha256"])?)
            && sha(text(&auto["sourceArchiveSha256"])?)
            && (auto["imageDigest"].is_null() || sha(text(&auto["imageDigest"])?)),
    )?;
    let tools = auto["tools"].as_array().ok_or(INVALID)?;
    require(tools.len() == 4)?;
    let mut seen = BTreeSet::new();
    for tool in tools {
        let name = text(&tool["tool"])?;
        require(
            ["clamscan", "syft", "grype", "gitleaks"].contains(&name)
                && seen.insert(name)
                && bounded(&tool["version"], 100)
                && sha(text(&tool["reportSha256"])?)
                && (!["clamscan", "grype"].contains(&name)
                    || recent(
                        &tool["databaseUpdatedAt"],
                        timestamp(&malware["scannedAt"])?,
                        3,
                    )),
        )?;
    }
    let checks = r["checks"].as_array().ok_or(INVALID)?;
    require((8..=30).contains(&checks.len()))?;
    let mut seen = BTreeMap::new();
    for c in checks {
        let id = text(&c["id"])?;
        let status = text(&c["status"])?;
        require(
            bounded(&c["id"], 120)
                && bounded(&c["label"], 180)
                && bounded(&c["summary"], 2000)
                && ["passed", "not-run", "not-required"].contains(&status)
                && seen.insert(id, status).is_none(),
        )?;
    }
    require(REQUIRED.iter().all(|id| seen.get(id) == Some(&"passed")))?;
    if !on_time {
        return Err(CLOCK.into());
    }
    Ok(Verified {
        artifact: a,
        envelope: envelope.clone(),
        expires_at: m.expires_at,
        sequence: m.sequence,
        payload_digest: digest(&bytes),
        header_offset: offset,
    })
}
pub fn persist(verified: &Verified, root: &Path, now: DateTime<Utc>) -> Result<()> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(root.join("trust.lock"))
        .map_err(|_| "Update trust storage is unavailable.")?;
    lock.lock().map_err(|_| "Update trust storage is busy.")?;
    let path = root.join("trust-stable.json");
    if path.exists() {
        require(std::fs::metadata(&path).map_err(|_| INVALID)?.len() < 8192)?;
        let old: Watermark = serde_json::from_slice(&std::fs::read(&path).map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
        require(
            verified.sequence >= old.sequence
                && (verified.sequence != old.sequence
                    || verified.payload_digest == old.payload_digest),
        )?;
        // This PC's clock is more than five minutes behind the last approval it saw.
        if now < old.observed_at - chrono::Duration::minutes(5) {
            return Err(CLOCK.into());
        }
    }
    crate::update_storage::atomic_json(
        &path,
        &Watermark {
            sequence: verified.sequence,
            payload_digest: verified.payload_digest.clone(),
            observed_at: now,
        },
    )
    .map_err(|_| "Update trust state could not be saved.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update_testkit::{self as kit, SigningKey};
    fn sign(value: &Value, key: &SigningKey, id: &str) -> Envelope {
        kit::sign(value, key, id)
    }
    /// A signed acquisition for a synthetic 1024-byte installer, with keys
    /// generated now (never committed, never production authority).
    fn fixture() -> (Artifact, Value, SigningKey, SigningKey, DateTime<Utc>) {
        let outer = kit::generated_key();
        let inner = kit::generated_key();
        let now = Utc::now();
        let hash = "0".repeat(64);
        let raw = kit::artifact_json("0.3.0", 1024, &hash, now);
        let review = kit::review_envelope(&raw, 32, &hash, &inner, now);
        let metadata = kit::metadata_json(&raw, review, 5, now);
        (artifact(&raw).unwrap(), metadata, outer, inner, now)
    }
    fn maps(
        outer: &SigningKey,
        inner: &SigningKey,
    ) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
        kit::maps(outer, inner)
    }
    #[test]
    fn accepts_exactly_the_one_reelwright_installer_filename() {
        let (_, m, _, _, _) = fixture();
        let with = |name: &str, url_name: &str| {
            let mut v = m["artifact"].clone();
            v["filename"] = json!(name);
            v["url"] = json!(format!(
                "https://github.com/delores88/reelwright/releases/download/v0.3.0/{url_name}"
            ));
            artifact(&v)
        };
        assert!(with("Reelwright_0.3.0_x64-setup.exe", "Reelwright_0.3.0_x64-setup.exe").is_ok());
        for bad in [
            "Reelwright_0.2.9_x64-setup.exe",
            "reelwright_0.3.0_x64-setup.exe",
            "Reelwright_0.3.0_x64-setup.exe.exe",
            "Reelwright Studio_0.3.0_x64-setup.exe",
            "ReelwrightStudio_0.3.0_x64-setup.exe",
            "Reelwright_0.3.0_arm64-setup.exe",
            "Reelwright_0.3.0_x64_en-US.msi",
            "CodaClauda_0.3.0_x64-setup.exe",
            "RTXBridge_0.3.0_x64-setup.exe",
        ] {
            assert!(with(bad, bad).is_err(), "{bad} should be refused");
        }
        // The URL must name the same file, in this product's own repository.
        assert!(with("Reelwright_0.3.0_x64-setup.exe", "Reelwright_0.2.9_x64-setup.exe").is_err());
        let mut v = m["artifact"].clone();
        v["url"] = json!(
            "https://github.com/delores88/codaclauda/releases/download/v0.3.0/Reelwright_0.3.0_x64-setup.exe"
        );
        assert!(artifact(&v).is_err());
    }
    /// One signed acquisition whose artifact carries `visibility` (`None`
    /// leaves the field out) and whose review rights `rights` may change,
    /// verified against the artifact the catalog offered (the same one).
    fn signed_visibility(visibility: Option<Value>, rights: impl FnOnce(&mut Value)) -> Result<Verified> {
        let (outer, inner) = (kit::generated_key(), kit::generated_key());
        let now = Utc::now();
        let hash = "0".repeat(64);
        let mut raw = kit::artifact_json_visible("0.3.0", 1024, &hash, now, None);
        if let Some(v) = visibility {
            raw["sourceVisibility"] = v;
        }
        let mut report = kit::review_report(&raw, 32, &hash);
        rights(&mut report["evidence"]["rights"]);
        let metadata = kit::metadata_json(&raw, kit::sign_review(&report, &inner), 5, now);
        let (o, i) = maps(&outer, &inner);
        let offered = artifact(&raw)?;
        verify_with_keys(&sign(&metadata, &outer, "test-acquisition"), &offered, now, &o, &i)
    }
    /// Reelwright's release is public-source (the repository is public;
    /// tools/release/manifest.template.json), and the Marketplace signs
    /// "public" into both the artifact and the release review's rights. The
    /// updater accepts exactly that, with free use, Marketplace distribution,
    /// both signatures and every binding intact. (Until 0.5.7 the release was
    /// private-source; a private release signed "private" on both sides is
    /// still accepted.)
    #[test]
    fn accepts_reelwrights_public_source_release_signed_public_on_both_sides() {
        let manifest: Value = serde_json::from_str(include_str!("../../../tools/release/manifest.template.json")).unwrap();
        assert_eq!(manifest["sourceVisibility"], "public");
        assert_eq!(manifest["distributionAuthorization"], json!({"freeUse": true, "marketplaceDistribution": true}));
        assert_eq!(kit::release_visibility(), "public");
        // The shared fixture (and so every end-to-end test) uses that contract.
        let (a, m, k, r, now) = fixture();
        assert_eq!(a.raw["sourceVisibility"], "public");
        let nested: Envelope = serde_json::from_value(m["releaseReview"].clone()).unwrap();
        let review: Value = serde_json::from_slice(&STANDARD.decode(nested.payload).unwrap()).unwrap();
        assert_eq!(review["report"]["evidence"]["rights"], json!({"freeUse": true, "marketplaceDistribution": true, "sourceVisibility": "public"}));
        let (outer, inner) = maps(&k, &r);
        verify_with_keys(&sign(&m, &k, "test-acquisition"), &a, now, &outer, &inner).unwrap();
        signed_visibility(Some(json!("public")), |_| {}).unwrap();
        signed_visibility(Some(json!("private")), |_| {}).unwrap();
        // Discovery offers it.
        let catalog = json!({"app":{"id":APP,"slug":APP},"artifacts":[a.raw]});
        assert!(select(&catalog, "0.2.0").unwrap().is_some());
        // Both signatures still matter for a public release.
        assert!(verify_with_keys(&sign(&m, &k, "test-acquisition"), &a, now, &BTreeMap::new(), &inner).is_err());
        assert!(verify_with_keys(&sign(&m, &k, "test-acquisition"), &a, now, &outer, &BTreeMap::new()).is_err());
    }
    /// A public-source release signed "public" on both sides (or an older
    /// catalog entry without the field, which the Marketplace reads as public).
    #[test]
    fn accepts_a_public_source_release_signed_public_on_both_sides() {
        signed_visibility(Some(json!("public")), |_| {}).unwrap();
        signed_visibility(None, |_| {}).unwrap();
    }
    /// Every mismatch between the signed artifact's visibility and the signed
    /// rights, every unknown visibility, and any missing distribution right is
    /// refused, although each payload is correctly signed.
    #[test]
    fn refuses_every_source_visibility_or_distribution_rights_mismatch() {
        let cases: Vec<(&str, Option<Value>, Box<dyn FnOnce(&mut Value)>)> = vec![
            ("private artifact, public rights", Some(json!("private")), Box::new(|r: &mut Value| r["sourceVisibility"] = json!("public"))),
            ("public artifact, private rights", Some(json!("public")), Box::new(|r: &mut Value| r["sourceVisibility"] = json!("private"))),
            ("unstated (public) artifact, private rights", None, Box::new(|r: &mut Value| r["sourceVisibility"] = json!("private"))),
            ("private artifact, rights without visibility", Some(json!("private")), Box::new(|r: &mut Value| drop(r.as_object_mut().unwrap().remove("sourceVisibility")))),
            ("private artifact, rights visibility null", Some(json!("private")), Box::new(|r: &mut Value| r["sourceVisibility"] = Value::Null)),
            ("private, no free use", Some(json!("private")), Box::new(|r: &mut Value| r["freeUse"] = json!(false))),
            ("private, no Marketplace distribution", Some(json!("private")), Box::new(|r: &mut Value| r["marketplaceDistribution"] = json!(false))),
            ("private, free use missing", Some(json!("private")), Box::new(|r: &mut Value| drop(r.as_object_mut().unwrap().remove("freeUse")))),
            ("public, no Marketplace distribution", Some(json!("public")), Box::new(|r: &mut Value| r["marketplaceDistribution"] = json!(false))),
            ("unknown visibility on both sides", Some(json!("internal")), Box::new(|_: &mut Value| {})),
            ("visibility in another case", Some(json!("Private")), Box::new(|r: &mut Value| r["sourceVisibility"] = json!("Private"))),
            ("null visibility", Some(Value::Null), Box::new(|r: &mut Value| r["sourceVisibility"] = Value::Null)),
            ("boolean visibility", Some(json!(true)), Box::new(|r: &mut Value| r["sourceVisibility"] = json!(true))),
        ];
        for (case, visibility, rights) in cases {
            assert!(signed_visibility(visibility, rights).is_err(), "{case} was accepted");
        }
        // The signed acquisition must also carry the very artifact the catalog
        // offered: a public offer (the fixture's, as Reelwright's manifest
        // declares) answered with a private artifact is refused.
        let (a, m, k, r, now) = fixture();
        assert_eq!(a.raw["sourceVisibility"], "public");
        let (outer, inner) = maps(&k, &r);
        let mut private = m.clone();
        private["artifact"]["sourceVisibility"] = json!("private");
        assert!(verify_with_keys(&sign(&private, &k, "test-acquisition"), &a, now, &outer, &inner).is_err());
    }
    #[test]
    fn authenticates_both_purposes_and_retains_historical_immutable_review() {
        let (a, m, k, r, now) = fixture();
        let (outer, inner) = maps(&k, &r);
        let e = sign(&m, &k, "test-acquisition");
        assert!(verify_with_keys(&e, &a, now, &outer, &inner).is_ok());
        assert!(verify_with_keys(&e, &a, now, &BTreeMap::new(), &inner).is_err());
        assert!(verify_with_keys(&e, &a, now, &outer, &BTreeMap::new()).is_err());
        assert!(verify_with_keys(&e, &a, now, &inner, &outer).is_err());
    }
    #[test]
    fn shipped_authority_maps_are_separate_and_hold_only_the_confirmed_review_key() {
        let parse = |text: &str| serde_json::from_str::<BTreeMap<String, String>>(text).unwrap();
        let acquisition = parse(include_str!("update-acquisition-keys.json"));
        let review = parse(include_str!("update-review-keys.json"));
        for map in [&acquisition, &review] {
            assert_eq!(map.keys().collect::<Vec<_>>(), ["deloresai-release-review-20260910"]);
            let key = STANDARD.decode(&map["deloresai-release-review-20260910"]).unwrap();
            assert!(VerifyingKey::from_bytes(&key.try_into().unwrap()).is_ok());
        }
        // A synthetic signature is refused by the shipped maps: an unknown key fails closed.
        let (a, m, k, _, now) = fixture();
        assert!(verify_with_keys(&sign(&m, &k, "test-acquisition"), &a, now, &acquisition, &review).is_err());
    }
    #[test]
    fn rejects_tampered_payload_expired_grant_and_full_install_claim() {
        let (a, m, k, r, now) = fixture();
        let (outer, inner) = maps(&k, &r);
        for (field, value) in [
            ("purpose", json!("other")),
            ("protocolVersion", json!(1)),
            ("install", json!({"automaticUpdateSafe":true})),
            ("expiresAt", json!(now - chrono::Duration::seconds(1))),
        ] {
            let mut bad = m.clone();
            bad[field] = value;
            assert!(
                verify_with_keys(&sign(&bad, &k, "test-acquisition"), &a, now, &outer, &inner)
                    .is_err(),
                "{field}"
            );
        }
        let mut e = sign(&m, &k, "test-acquisition");
        e.payload.replace_range(..1, "A");
        assert!(verify_with_keys(&e, &a, now, &outer, &inner).is_err());
    }
    #[test]
    fn rejects_correctly_signed_wrong_nested_binding_and_failed_check() {
        let (a, m, k, r, now) = fixture();
        let (outer, inner) = maps(&k, &r);
        for failure in ["binding", "check", "purpose"] {
            let nested: Envelope = serde_json::from_value(m["releaseReview"].clone()).unwrap();
            let mut payload: Value =
                serde_json::from_slice(&STANDARD.decode(nested.payload).unwrap()).unwrap();
            match failure {
                "binding" => payload["report"]["binding"]["assetId"] = json!(9),
                "check" => payload["report"]["checks"][0]["status"] = json!("not-run"),
                _ => payload["purpose"] = json!("native-full-install"),
            };
            let mut bad = m.clone();
            bad["releaseReview"] = serde_json::to_value(sign(&payload, &r, "test-review")).unwrap();
            assert!(
                verify_with_keys(&sign(&bad, &k, "test-acquisition"), &a, now, &outer, &inner)
                    .is_err()
            );
        }
    }
    /// (d) Identity binding: every field that names the product, its source,
    /// its platform or its channel is pinned, and so is the one asset name.
    #[test]
    fn pins_app_publisher_repo_platform_channel_version_and_url() {
        let (a, _, _, _, _) = fixture();
        for (field, value) in [
            ("appId", json!("other")),
            ("appId", json!("claudacoda")),
            ("appId", json!("dgxbridge")),
            ("publisherId", json!("other")),
            ("repositoryId", json!(2)),
            ("repositoryId", json!(1418202657u64)),
            ("architectures", json!(["arm64"])),
            ("architectures", json!(["x64", "arm64"])),
            ("os", json!("linux")),
            ("format", json!("msi")),
            ("installationAdapter", json!("windows-msi")),
            ("channel", json!("beta")),
            ("version", json!("0.3.0+changed")),
            ("version", json!("0.3.0-beta.1")),
            ("url", json!("https://example.com/setup.exe")),
            ("filename", json!("Reelwright-0.3.0-setup.exe")),
            ("revoked", json!(true)),
            ("status", json!("pending")),
            ("acceptancePolicy", json!("latest")),
            ("sourceCommit", json!("abc")),
            ("size", json!(0)),
        ] {
            let mut bad = a.raw.clone();
            bad[field] = value;
            assert!(artifact(&bad).is_err(), "{field}");
        }
        // A prerelease named consistently (file, URL and version agree) is still refused.
        let mut pre = a.raw.clone();
        pre["version"] = json!("0.3.0-beta.1");
        pre["filename"] = json!("Reelwright_0.3.0-beta.1_x64-setup.exe");
        pre["url"] = json!("https://github.com/delores88/reelwright/releases/download/v0.3.0-beta.1/Reelwright_0.3.0-beta.1_x64-setup.exe");
        assert!(artifact(&pre).is_err());
    }
    #[test]
    fn persists_replay_watermark_and_rejects_sequence_rollback_or_clock_rollback() {
        let (a, m, k, r, now) = fixture();
        let (outer, inner) = maps(&k, &r);
        let mut v =
            verify_with_keys(&sign(&m, &k, "test-acquisition"), &a, now, &outer, &inner).unwrap();
        let dir = tempfile::tempdir().unwrap();
        persist(&v, dir.path(), now).unwrap();
        persist(&v, dir.path(), now).unwrap();
        v.sequence -= 1;
        assert!(persist(&v, dir.path(), now).is_err());
        v.sequence += 1;
        assert!(persist(&v, dir.path(), now - chrono::Duration::minutes(6)).is_err());
        v.payload_digest = "f".repeat(64);
        assert!(persist(&v, dir.path(), now).is_err());
    }
    /// (d) Discovery never offers an older, equal, prerelease or foreign release.
    #[test]
    fn discovery_never_downgrades_or_accepts_beta_or_another_product() {
        let (a, _, _, _, _) = fixture();
        let catalog = json!({"app":{"id":APP,"slug":APP},"artifacts":[a.raw]});
        assert!(select(&catalog, "0.2.0").unwrap().is_some());
        // A prerelease install (0.3.0-beta.1 < 0.3.0) is offered the stable release.
        assert!(select(&catalog, "0.3.0-beta.1").unwrap().is_some());
        assert!(select(&catalog, "0.3.0").unwrap().is_none());
        assert!(select(&catalog, "0.4.0").unwrap().is_none());
        // The highest qualifying release wins; invalid entries are skipped, not fatal.
        let mut newer = a.raw.clone();
        newer["version"] = json!("0.5.0");
        newer["filename"] = json!("Reelwright_0.5.0_x64-setup.exe");
        newer["url"] = json!("https://github.com/delores88/reelwright/releases/download/v0.5.0/Reelwright_0.5.0_x64-setup.exe");
        let mut renamed = newer.clone();
        renamed["version"] = json!("0.9.0");
        renamed["filename"] = json!("ReelwrightStudio_0.9.0_x64-setup.exe");
        renamed["url"] = json!("https://github.com/delores88/reelwright/releases/download/v0.9.0/ReelwrightStudio_0.9.0_x64-setup.exe");
        // Named and versioned consistently, but on the beta channel.
        let mut beta = newer.clone();
        beta["channel"] = json!("beta");
        beta["version"] = json!("0.8.0");
        beta["filename"] = json!("Reelwright_0.8.0_x64-setup.exe");
        beta["url"] = json!("https://github.com/delores88/reelwright/releases/download/v0.8.0/Reelwright_0.8.0_x64-setup.exe");
        let catalog = json!({"app":{"id":APP,"slug":APP},"artifacts":[a.raw, newer, renamed, beta]});
        assert_eq!(select(&catalog, "0.2.0").unwrap().unwrap().version, "0.5.0");
        // Another product's catalog is refused outright.
        for app in ["claudacoda", "dgxbridge"] {
            let other = json!({"app":{"id":app,"slug":app},"artifacts":[a.raw]});
            assert!(select(&other, "0.2.0").is_err());
        }
    }
    /// `raw` as release `version`, named consistently (file, URL and version agree).
    fn as_version(raw: &Value, version: &str) -> Value {
        let mut v = raw.clone();
        v["version"] = json!(version);
        v["filename"] = json!(installer_name(version));
        v["url"] = json!(format!("https://github.com/delores88/reelwright/releases/download/v{version}/{}", installer_name(version)));
        v
    }
    /// Review of 69dfe16 (P2): a newer stable Reelwright for this PC that
    /// this copy cannot verify (here a later Marketplace policy, a rotated
    /// verification level, an MSI) is named, never offered. Other platforms,
    /// betas, prereleases, revoked or unaccepted entries, another app's
    /// entries and older or equal releases are not named.
    #[test]
    fn a_newer_release_this_copy_cannot_verify_is_named_never_offered() {
        let (a, _, _, _, _) = fixture();
        let catalog = |list: Vec<Value>| json!({"app":{"id":APP,"slug":APP},"artifacts":list});
        // A later policy: 0.4.0 cannot be verified by this copy.
        let mut later = as_version(&a.raw, "0.4.0");
        later["policyVersion"] = json!("2027-01-01.release.2");
        assert!(artifact(&later).is_err());
        let both = catalog(vec![a.raw.clone(), later.clone()]);
        // Installed 0.2.0: 0.3.0 is offered (it is verifiable); 0.4.0 is named too.
        assert_eq!(select(&both, "0.2.0").unwrap().unwrap().version, "0.3.0");
        assert_eq!(newer_unverifiable(&both, "0.2.0").as_deref(), Some("0.4.0"));
        // Installed 0.3.0: nothing to offer, and 0.4.0 is named instead of "no newer release".
        assert!(select(&both, "0.3.0").unwrap().is_none());
        assert_eq!(newer_unverifiable(&both, "0.3.0").as_deref(), Some("0.4.0"));
        assert_eq!(newer_unverifiable(&both, "0.4.0"), None);
        // The highest such release is named; other kinds of refusal count too.
        let mut msi = as_version(&a.raw, "0.6.0");
        msi["format"] = json!("msi");
        let mut level = as_version(&a.raw, "0.5.0");
        level["verificationLevel"] = json!("release-baseline-2");
        assert_eq!(newer_unverifiable(&catalog(vec![later.clone(), msi, level]), "0.3.0").as_deref(), Some("0.6.0"));
        // Not for this PC, not a stable release, or not released: not named.
        let not_named: Vec<(&str, Box<dyn Fn(&mut Value)>)> = vec![
            ("beta channel", Box::new(|v: &mut Value| v["channel"] = json!("beta"))),
            ("revoked", Box::new(|v: &mut Value| v["revoked"] = json!(true))),
            ("pending", Box::new(|v: &mut Value| v["status"] = json!("pending"))),
            ("macOS", Box::new(|v: &mut Value| v["os"] = json!("macos"))),
            ("arm64 only", Box::new(|v: &mut Value| v["architectures"] = json!(["arm64"]))),
            ("another app", Box::new(|v: &mut Value| v["appId"] = json!("claudacoda"))),
            ("no version", Box::new(|v: &mut Value| drop(v.as_object_mut().unwrap().remove("version")))),
        ];
        for (case, change) in not_named {
            let mut entry = later.clone();
            change(&mut entry);
            assert_eq!(newer_unverifiable(&catalog(vec![entry]), "0.3.0"), None, "{case}");
        }
        let mut pre = as_version(&a.raw, "0.9.0-beta.1");
        pre["policyVersion"] = json!("2027-01-01.release.2");
        assert_eq!(newer_unverifiable(&catalog(vec![pre]), "0.3.0"), None, "a prerelease");
        let mut older = as_version(&a.raw, "0.2.5");
        older["policyVersion"] = json!("2027-01-01.release.2");
        assert_eq!(newer_unverifiable(&catalog(vec![older]), "0.3.0"), None, "an older release");
        // Another product's catalog names nothing.
        assert_eq!(newer_unverifiable(&json!({"app":{"id":"claudacoda","slug":"claudacoda"},"artifacts":[later]}), "0.3.0"), None);
        // The words say so plainly, with the Marketplace page (Reelwright's /apps/ page there).
        assert_eq!(MARKETPLACE_PAGE, format!("{ORIGIN}/apps/{APP}"));
        let words = unverifiable_message("0.4.0");
        assert!(words.contains("A newer Reelwright (0.4.0) exists that this copy cannot verify") && words.ends_with(MARKETPLACE_PAGE), "{words}");
    }
    /// A key this copy does not hold (a rotated key) is refused, and the
    /// refusal says where the newer Reelwright is.
    #[test]
    fn an_untrusted_signing_key_points_to_the_marketplace_page() {
        let (a, m, k, r, now) = fixture();
        let (_, inner) = maps(&k, &r);
        let Err(refused) = verify_with_keys(&sign(&m, &k, "rotated-2027"), &a, now, &BTreeMap::new(), &inner) else {
            panic!("an untrusted key was accepted");
        };
        assert!(refused.contains("not trusted") && refused.contains(MARKETPLACE_PAGE), "{refused}");
    }
    /// Review of 69dfe16 (P3): as the Marketplace's own client does, a scan
    /// time up to 30 seconds after the time it is compared with is accepted
    /// (clock skew between its scanners), and text limits count characters,
    /// not bytes. Beyond either, the signed review is refused.
    #[test]
    fn scan_times_allow_thirty_seconds_of_skew_and_text_limits_count_characters() {
        let (outer, inner) = (kit::generated_key(), kit::generated_key());
        let (o, i) = maps(&outer, &inner);
        let now = Utc::now();
        let hash = "0".repeat(64);
        let raw = kit::artifact_json("0.3.0", 1024, &hash, now);
        let offered = artifact(&raw).unwrap();
        let check = |change: &dyn Fn(&mut Value)| {
            let mut report = kit::review_report(&raw, 32, &hash);
            change(&mut report);
            let metadata = kit::metadata_json(&raw, kit::sign_review(&report, &inner), 5, now);
            verify_with_keys(&sign(&metadata, &outer, "test-acquisition"), &offered, now, &o, &i).is_ok()
        };
        let at = |seconds: i64| json!(timestamp(&raw["acceptedAt"]).unwrap() + chrono::Duration::seconds(seconds));
        assert!(check(&|_| {}));
        // Scanned 20 s after the review's own time: accepted; 40 s: refused.
        assert!(check(&|r| r["evidence"]["malware"]["scannedAt"] = at(20)));
        assert!(!check(&|r| r["evidence"]["malware"]["scannedAt"] = at(40)));
        // Signatures and databases updated 20 s after the scan: accepted; 40 s: refused.
        assert!(check(&|r| r["evidence"]["malware"]["signatureUpdatedAt"] = at(20)));
        assert!(!check(&|r| r["evidence"]["malware"]["signatureUpdatedAt"] = at(40)));
        assert!(check(&|r| r["automation"]["tools"][0]["databaseUpdatedAt"] = at(20)));
        assert!(!check(&|r| r["automation"]["tools"][2]["databaseUpdatedAt"] = at(40)));
        // Still bounded below: a scan more than a day before the review is refused.
        assert!(!check(&|r| r["evidence"]["malware"]["scannedAt"] = at(-86_401)));
        // Characters, not bytes: 2,000 two-byte characters fit a 2,000 limit; 2,001 do not.
        assert!(check(&|r| r["checks"][0]["summary"] = json!("é".repeat(2000))));
        assert!(!check(&|r| r["checks"][0]["summary"] = json!("é".repeat(2001))));
        assert!(check(&|r| r["evidence"]["malware"]["engineVersion"] = json!("ü".repeat(80))));
        assert!(!check(&|r| r["evidence"]["malware"]["engineVersion"] = json!("ü".repeat(81))));
        assert!(check(&|r| r["checks"][1]["label"] = json!("✓".repeat(180))));
        assert!(!check(&|r| r["checks"][1]["label"] = json!(" ")), "blank text is still refused");
    }
    /// Review of 69dfe16 (P3): a correctly signed approval refused only
    /// because of this PC's clock (issued in its future, expired by it, a
    /// review dated in its future, or a clock gone back since the last
    /// approval) says to check the PC's date and time; any other refusal
    /// does not.
    #[test]
    fn an_approval_refused_by_this_pcs_clock_says_to_check_the_date_and_time() {
        let (a, m, k, r, now) = fixture();
        let (outer, inner) = maps(&k, &r);
        let e = sign(&m, &k, "test-acquisition");
        let at = |minutes: i64| verify_with_keys(&e, &a, now + chrono::Duration::minutes(minutes), &outer, &inner);
        assert!(at(0).is_ok());
        // Issued two minutes in this PC's future; expired six minutes ago; a month off.
        for minutes in [-2, 6, 60 * 24 * 30] {
            let Err(refused) = at(minutes) else { panic!("{minutes} minutes accepted") };
            assert_eq!(refused, CLOCK, "{minutes} minutes");
        }
        assert!(CLOCK.contains("date and time are right"));
        // A review dated three minutes in this PC's future (a clock that is behind).
        let future = now + chrono::Duration::minutes(3);
        let mut shifted = a.raw.clone();
        shifted["acceptedAt"] = json!(future);
        shifted["expiresAt"] = json!(future + chrono::Duration::days(1));
        let mut report = kit::review_report(&shifted, 32, &"0".repeat(64));
        report["verifiedAt"] = json!(future);
        report["evidence"]["malware"]["scannedAt"] = json!(future);
        let metadata = kit::metadata_json(&shifted, kit::sign_review(&report, &r), 5, now);
        let offered = artifact(&shifted).unwrap();
        let Err(refused) = verify_with_keys(&sign(&metadata, &k, "test-acquisition"), &offered, now, &outer, &inner) else { panic!("a future review accepted") };
        assert_eq!(refused, CLOCK);
        // The same review read three minutes later is accepted.
        assert!(verify_with_keys(&sign(&metadata, &k, "test-acquisition"), &offered, future, &outer, &inner).is_ok());
        // Other refusals keep their own words, even at a wrong time.
        let mut bad = m.clone();
        bad["purpose"] = json!("other");
        let Err(refused) = verify_with_keys(&sign(&bad, &k, "test-acquisition"), &a, now - chrono::Duration::minutes(2), &outer, &inner) else { panic!() };
        assert_eq!(refused, INVALID, "a wrong payload is never blamed on the clock");
        // The replay watermark: a clock gone back more than five minutes since the last approval.
        let Ok(v) = at(0) else { panic!() };
        let dir = tempfile::tempdir().unwrap();
        persist(&v, dir.path(), now).unwrap();
        let Err(refused) = persist(&v, dir.path(), now - chrono::Duration::minutes(6)) else { panic!() };
        assert_eq!(refused, CLOCK);
        let mut older = v.clone();
        older.sequence -= 1;
        let Err(refused) = persist(&older, dir.path(), now) else { panic!() };
        assert_eq!(refused, INVALID);
    }
    /// (d) The release tooling uploads the one name every installed copy accepts,
    /// Tauri's own NSIS output name (productName_version_x64-setup.exe).
    #[test]
    fn the_release_tooling_uploads_the_one_name_the_updater_accepts() {
        assert_eq!(installer_name("1.2.3"), "Reelwright_1.2.3_x64-setup.exe");
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["productName"], ASSET_PREFIX);
        let generator = include_str!("../../../tools/release/gen_release.mjs");
        assert!(generator.contains("const installerName = `Reelwright_${version}_x64-setup.exe`;"));
        let build = include_str!("../../../tools/release/build.ps1");
        assert!(build.contains(r"bundle\nsis\Reelwright_${version}_x64-setup.exe"));
    }
    #[test]
    fn installed_version_is_the_installer_version_from_tauri_conf() {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(installed_version(), config["version"].as_str().unwrap());
        assert!(semver::Version::parse(installed_version()).is_ok());
    }
    #[test]
    fn shipped_origin_is_the_fixed_https_marketplace() {
        assert_eq!(ORIGIN, "https://deloresai.com");
        let _serial = kit::serial();
        kit::clear();
        assert_eq!(origin(), ORIGIN);
    }
}
