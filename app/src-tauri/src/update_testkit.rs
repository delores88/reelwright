//! Test-only support for the updater. This module is declared `#[cfg(test)]`
//! in main.rs, so nothing here exists in a debug or release build.
//!
//! - The overrides the updater's code consults only under `cfg(test)`: the
//!   Marketplace origin (a loopback fake), the update folder (a temporary
//!   one), the trusted keys (synthetic, made at test time), the app's own path
//!   (a stub program), and recorders for the browser and the Internet-zone
//!   mark, so a test never opens a browser or a Windows security prompt.
//! - A loopback fake Marketplace implementing the native-update protocol
//!   (docs/NATIVE-UPDATE-AUTHORIZATION.md) over real HTTP.
//! - A stub program (testdata/update_stub.rs), compiled with rustc at test
//!   time, standing in for Reelwright, its staged helper, its installer and
//!   its sidecars. It opens no window.
use crate::update_verify::{self as verify, Envelope};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use chrono::{DateTime, Utc};
use ed25519_dalek::Signer;
pub use ed25519_dalek::SigningKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

type Maps = (BTreeMap<String, String>, BTreeMap<String, String>);

/// Tests that set overrides hold this for their whole run.
static SERIAL: Mutex<()> = Mutex::new(());
pub fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

struct Overrides {
    origin: Option<String>,
    root: Option<PathBuf>,
    keys: Option<Maps>,
    exe: Option<PathBuf>,
    opened: Vec<String>,
    zone: bool,
    zoned: Vec<PathBuf>,
    setup_handle: SetupHandle,
    list_fails: bool,
    refuse_receipt: Option<fn(&Value) -> bool>,
    refused_receipts: usize,
    creation_unreadable: bool,
    sweep_after: Option<Duration>,
}
const NONE: Overrides = Overrides {
    origin: None,
    root: None,
    keys: None,
    exe: None,
    opened: Vec::new(),
    zone: false,
    zoned: Vec::new(),
    setup_handle: SetupHandle::Kept,
    list_fails: false,
    refuse_receipt: None,
    refused_receipts: 0,
    creation_unreadable: false,
    sweep_after: None,
};
static OVERRIDES: Mutex<Overrides> = Mutex::new(NONE);
fn with<T>(f: impl FnOnce(&mut Overrides) -> T) -> T {
    f(&mut OVERRIDES.lock().unwrap_or_else(|e| e.into_inner()))
}
pub fn clear() {
    with(|o| *o = NONE);
    set_staging_probe(None);
    crate::update_helper::new_launch();
}
pub fn origin() -> Option<String> {
    with(|o| o.origin.clone())
}
pub fn set_origin(origin: Option<String>) {
    with(|o| o.origin = origin);
}
pub fn root() -> Option<PathBuf> {
    with(|o| o.root.clone())
}
pub fn set_root(root: Option<PathBuf>) {
    with(|o| o.root = root);
}
pub fn authority() -> Option<Maps> {
    with(|o| o.keys.clone())
}
pub fn set_authority(keys: Option<Maps>) {
    with(|o| o.keys = keys);
}
pub fn current_exe() -> Option<PathBuf> {
    with(|o| o.exe.clone())
}
pub fn set_current_exe(exe: Option<PathBuf>) {
    with(|o| o.exe = exe);
}
pub fn opened(uri: &str) {
    with(|o| o.opened.push(uri.to_owned()));
}
pub fn opened_list() -> Vec<String> {
    with(|o| o.opened.clone())
}
/// Record the Internet-zone mark; write it for real only when a test asks.
pub fn zone(path: &Path) -> bool {
    with(|o| {
        o.zoned.push(path.to_owned());
        o.zone
    })
}
pub fn zoned() -> Vec<PathBuf> {
    with(|o| o.zoned.clone())
}
/// Write the Internet-zone mark for real (the rehearsal, where a person is present).
pub fn set_zone(real: bool) {
    with(|o| o.zone = real);
}

/// What the helper's launch of Windows setup gets back, for the failures
/// Windows cannot be made to produce on demand (Codex re-review of 5d25940,
/// P1). Setup itself really runs either way.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetupHandle {
    /// What Windows gives (the default).
    Kept,
    /// As if ShellExecuteExW had given no waitable handle.
    Dropped,
    /// As if the wait on it had failed at once (setup goes on running).
    WaitFails,
    /// Its exit is observed, but its exit code cannot be read.
    CodeUnreadable,
}
pub fn setup_handle() -> SetupHandle {
    with(|o| o.setup_handle)
}
pub fn set_setup_handle(mode: SetupHandle) {
    with(|o| o.setup_handle = mode);
}
/// As if Windows' list of running programs could not be read.
pub fn process_list_fails() -> bool {
    with(|o| o.list_fails)
}
pub fn set_process_list_fails(fails: bool) {
    with(|o| o.list_fails = fails);
}
/// As if a process running as the installer gave no start time (one
/// process's identity unreadable, the rest of the list read).
pub fn creation_unreadable() -> bool {
    with(|o| o.creation_unreadable)
}
pub fn set_creation_unreadable(unreadable: bool) {
    with(|o| o.creation_unreadable = unreadable);
}
/// How old an update session folder must be before a sweep removes it
/// (`None`: the shipped hour).
pub fn sweep_after() -> Option<Duration> {
    with(|o| o.sweep_after)
}
pub fn set_sweep_after(age: Option<Duration>) {
    with(|o| o.sweep_after = age);
}

/// Refuse receipt writes that `refuse` picks (as if the disk refused them),
/// counting each refused try.
pub fn set_receipt_refusal(refuse: Option<fn(&Value) -> bool>) {
    with(|o| {
        o.refuse_receipt = refuse;
        o.refused_receipts = 0;
    });
}
pub fn receipt_write_refused(value: &Value) -> bool {
    with(|o| {
        let refused = o.refuse_receipt.is_some_and(|refuse| refuse(value));
        o.refused_receipts += usize::from(refused);
        refused
    })
}
pub fn refused_receipts() -> usize {
    with(|o| o.refused_receipts)
}

/// A test's look into `update_helper::start` while it stages the helper:
/// called with "copied" (the helper's bytes are written, not yet pinned) and
/// "pinned" (pinned and verified, about to be launched).
pub type Probe = Box<dyn FnMut(&str, &Path) + Send>;
static PROBE: Mutex<Option<Probe>> = Mutex::new(None);
pub fn set_staging_probe(probe: Option<Probe>) {
    *PROBE.lock().unwrap_or_else(|e| e.into_inner()) = probe;
}
pub fn staging(stage: &str, helper: &Path) {
    if let Some(probe) = PROBE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        probe(stage, helper);
    }
}

/* ------------------------------------------------------------ synthetic authority */

/// A signing key made from fresh random bytes now; never written anywhere.
pub fn generated_key() -> SigningKey {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).unwrap();
    SigningKey::from_bytes(&bytes)
}
pub fn random_proof() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).unwrap();
    URL_SAFE_NO_PAD.encode(bytes)
}
pub fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}
pub fn maps(outer: &SigningKey, inner: &SigningKey) -> Maps {
    (
        BTreeMap::from([(
            "test-acquisition".into(),
            STANDARD.encode(outer.verifying_key().to_bytes()),
        )]),
        BTreeMap::from([(
            "test-review".into(),
            STANDARD.encode(inner.verifying_key().to_bytes()),
        )]),
    )
}
pub fn sign(value: &Value, key: &SigningKey, id: &str) -> Envelope {
    let bytes = serde_json::to_vec(value).unwrap();
    Envelope {
        payload: STANDARD.encode(&bytes),
        signature: STANDARD.encode(key.sign(&bytes).to_bytes()),
        key_id: id.into(),
    }
}
/// The source visibility Reelwright's release manifest declares
/// (tools/release/manifest.template.json, "private": the repository is
/// private), so the synthetic Marketplace signs what the real one will sign
/// for this product.
pub fn release_visibility() -> &'static str {
    static VISIBILITY: OnceLock<String> = OnceLock::new();
    VISIBILITY.get_or_init(|| {
        let manifest: Value = serde_json::from_str(include_str!("../../../tools/release/manifest.template.json")).unwrap();
        manifest["sourceVisibility"].as_str().unwrap_or("public").to_owned()
    })
}
/// A catalog artifact for this product, as the Marketplace lists it, with
/// Reelwright's own declared source visibility.
pub fn artifact_json(version: &str, size: u64, sha256: &str, now: DateTime<Utc>) -> Value {
    artifact_json_visible(version, size, sha256, now, Some(release_visibility()))
}
/// The same with a chosen `sourceVisibility` (`None` leaves the field out, as
/// a version-1 manifest's catalog entry once did).
pub fn artifact_json_visible(version: &str, size: u64, sha256: &str, now: DateTime<Utc>, visibility: Option<&str>) -> Value {
    let accepted = now - chrono::Duration::days(8);
    let expires = accepted + chrono::Duration::days(7);
    let name = verify::installer_name(version);
    let mut artifact = json!({"id":format!("artifact_{}", version.replace('.', "_")),"appId":verify::APP,"publisherId":verify::PUBLISHER,"repositoryId":verify::REPOSITORY,
        "releaseId":1,"assetId":2,"sourceCommit":"0".repeat(40),"manifestSha256":"0".repeat(64),
        "filename":name,"url":format!("https://github.com/delores88/reelwright/releases/download/v{version}/{name}"),
        "version":version,"channel":"stable","os":"windows","architectures":["x64"],"format":"nsis","installationAdapter":"windows-nsis","size":size,"sha256":sha256,
        "status":"accepted","revoked":false,"signing":"unsigned-disclosed","verificationLevel":"release-baseline","verificationMethod":"automated-static",
        "policyVersion":"2026-09-10.release.1","acceptancePolicy":"immutable-release","acceptedAt":accepted,"expiresAt":expires});
    if let Some(visibility) = visibility {
        artifact["sourceVisibility"] = json!(visibility);
    }
    artifact
}
/// The nested automated release review for `raw`, signed by `key`. Its rights
/// evidence carries the artifact's own visibility, as the Marketplace's static
/// review signs the manifest's declaration (DeloresAI static-review.ts:347).
pub fn review_envelope(raw: &Value, header_offset: u64, payload_sha: &str, key: &SigningKey, _now: DateTime<Utc>) -> Value {
    sign_review(&review_report(raw, header_offset, payload_sha), key)
}
/// Sign a release review report (see [`review_report`]) as the review key does.
pub fn sign_review(report: &Value, key: &SigningKey) -> Value {
    serde_json::to_value(sign(
        &json!({"purpose":"deloresai-release-review","keyId":"test-review","report":report}),
        key,
        "test-review",
    ))
    .unwrap()
}
/// The unsigned release review report for `raw`.
pub fn review_report(raw: &Value, header_offset: u64, payload_sha: &str) -> Value {
    let zero = "0".repeat(64);
    let visibility = raw["sourceVisibility"].as_str().unwrap_or("public");
    let verified = &raw["acceptedAt"];
    let checks: Vec<_> = ["file.identity", "package.identity", "publisher.authorization", "release.source-binding", "malware.scan", "artifact.sbom", "source.dependencies", "source.secrets"]
        .iter()
        .map(|id| json!({"id":id,"label":"fixture check","status":"passed","summary":"Synthetic verification fixture"}))
        .collect();
    let tools: Vec<_> = ["clamscan", "syft", "grype", "gitleaks"]
        .iter()
        .map(|name| json!({"tool":name,"version":"test","reportSha256":zero,"databaseUpdatedAt":verified}))
        .collect();
    json!({"schemaVersion":1,"policyVersion":"2026-09-10.release.1",
        "binding":{"appId":verify::APP,"publisherId":verify::PUBLISHER,"repositoryId":verify::REPOSITORY,"releaseId":raw["releaseId"],"assetId":raw["assetId"],"sourceCommit":raw["sourceCommit"],"sha256":raw["sha256"],"size":raw["size"],"os":"windows","architectures":["x64"],"format":"nsis"},
        "manifestSha256":raw["manifestSha256"],"verifiedAt":verified,"expiresAt":raw["expiresAt"],"verificationMethod":"automated-static","osSigning":"unsigned-disclosed","checks":checks,
        "automation":{"jobId":"fixture","executionId":"fixture","nonce":zero,"reportSha256":zero,"sourceArchiveSha256":zero,"tools":tools},
        "evidence":{"sha256":raw["sha256"],"size":raw["size"],"package":{"format":"nsis","architecture":"x64","headerOffset":header_offset,"payloadSha256":payload_sha},"rights":{"freeUse":true,"marketplaceDistribution":true,"sourceVisibility":visibility},
            "malware":{"engine":"ClamAV","engineVersion":"test","signatureVersion":"test","signatureUpdatedAt":verified,"scannedAt":verified,"result":"no-threats-found","exitCode":0}}})
}
/// The outer acquisition metadata (unsigned), valid for five minutes from `now`.
pub fn metadata_json(raw: &Value, review: Value, sequence: u64, now: DateTime<Utc>) -> Value {
    json!({"schemaVersion":1,"sequence":sequence,"issuedAt":now,"expiresAt":now+chrono::Duration::minutes(5),"artifact":raw,"purpose":"deloresai-native-acquisition","protocolVersion":2,"releaseReview":review})
}

/* ------------------------------------------------------------ stub program */

/// The stub program, compiled once per test run with the toolchain's rustc,
/// as a Windows (no console) program with an embedded asInvoker manifest.
pub fn stub_exe() -> PathBuf {
    static STUB: OnceLock<PathBuf> = OnceLock::new();
    STUB.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("reelwright-update-stub-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("update_stub.rs");
        fs::write(&source, include_str!("../testdata/update_stub.rs")).unwrap();
        let out = dir.join("stub.exe");
        let rustc = Path::new(env!("CARGO")).with_file_name("rustc.exe");
        let rustc = if rustc.is_file() { rustc } else { PathBuf::from("rustc") };
        let status = std::process::Command::new(rustc)
            .args(["--edition", "2024", "-C", "opt-level=1", "-C", "link-arg=/MANIFEST:EMBED", "-o"])
            .arg(&out)
            .arg(&source)
            .status()
            .expect("rustc runs");
        assert!(status.success(), "the stub program compiles");
        out
    })
    .clone()
}
pub struct Installer {
    pub bytes: Vec<u8>,
    pub header_offset: u64,
}
/// A synthetic "installer": the stub program with an NSIS first header
/// appended (Windows ignores data after the image).
pub fn installer_bytes(stub: &Path) -> Installer {
    let mut bytes = fs::read(stub).unwrap();
    let header_offset = bytes.len() as u64;
    bytes.extend(0u32.to_le_bytes());
    bytes.extend(0xdeadbeefu32.to_le_bytes());
    bytes.extend(b"NullsoftInst");
    bytes.extend(1u32.to_le_bytes());
    bytes.extend(28u32.to_le_bytes());
    Installer { bytes, header_offset }
}
/// Where a real NSIS installer's first header is (it sits on a 512-byte boundary).
pub fn find_nsis_header(bytes: &[u8]) -> Option<u64> {
    (0..bytes.len().saturating_sub(28))
        .step_by(512)
        .find(|&at| bytes[at + 4..at + 8] == 0xdeadbeefu32.to_le_bytes() && &bytes[at + 8..at + 20] == b"NullsoftInst")
        .map(|at| at as u64)
}
/// One line of a stub's `<exe>.log`.
#[derive(Debug, Clone)]
pub struct LogLine(BTreeMap<String, String>);
impl LogLine {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }
    pub fn at(&self) -> u128 {
        self.get("at").and_then(|v| v.parse().ok()).unwrap_or(0)
    }
}
pub fn read_log(exe: &Path) -> Vec<LogLine> {
    fs::read_to_string(format!("{}.log", exe.display()))
        .unwrap_or_default()
        .lines()
        .map(|line| {
            LogLine(
                line.split('\t')
                    .filter_map(|f| f.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
                    .collect(),
            )
        })
        .collect()
}
/// Wait (bounded) until `exe`'s log has at least `lines` lines.
pub fn wait_log(exe: &Path, lines: usize, seconds: u64) -> Vec<LogLine> {
    for _ in 0..seconds * 10 {
        let log = read_log(exe);
        if log.len() >= lines {
            return log;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    read_log(exe)
}

/* ------------------------------------------------------------ one test's world */

/// A temporary update folder and installation (`Reel Install\reelwright.exe`
/// is the stub, with an empty `bin\`), synthetic keys trusted for the test's
/// duration, and every override cleared when it ends.
pub struct Env {
    /// Holds the temporary folder until the test ends.
    #[allow(dead_code)]
    pub dir: tempfile::TempDir,
    pub root: PathBuf,
    pub install: PathBuf,
    pub app_exe: PathBuf,
    pub outer: SigningKey,
    pub inner: SigningKey,
}
impl Env {
    pub fn new() -> Self {
        clear();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("state").join("updates");
        fs::create_dir_all(&root).unwrap();
        let install = dir.path().join("Reel Install");
        fs::create_dir_all(install.join("bin")).unwrap();
        let app_exe = install.join("reelwright.exe");
        fs::copy(stub_exe(), &app_exe).unwrap();
        let (outer, inner) = (generated_key(), generated_key());
        set_root(Some(root.clone()));
        set_authority(Some(maps(&outer, &inner)));
        Self { dir, root, install, app_exe, outer, inner }
    }
}
impl Drop for Env {
    fn drop(&mut self) {
        clear();
    }
}
/// An origin where nothing listens.
pub fn closed_origin() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    format!("http://{address}")
}

/* ------------------------------------------------------------ fake Marketplace */

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
}
impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}
struct Pending {
    challenge: String,
    expires: DateTime<Utc>,
    approved: bool,
    polls: usize,
    exchanged: bool,
    grant: Option<String>,
    downloads: usize,
}
struct Market {
    origin: String,
    artifact: Value,
    bytes: Vec<u8>,
    header_offset: u64,
    outer: SigningKey,
    inner: SigningKey,
    sequence: u64,
    requests: HashMap<String, Pending>,
    seen: Vec<Seen>,
    tamper: bool,
    /// The catalog's artifacts when a test lists others (otherwise the one artifact).
    listed: Option<Vec<Value>>,
}
impl Market {
    fn metadata(&mut self) -> Envelope {
        self.sequence += 1;
        let now = Utc::now();
        let review = review_envelope(&self.artifact, self.header_offset, &"0".repeat(64), &self.inner, now);
        sign(&metadata_json(&self.artifact, review, self.sequence, now), &self.outer, "test-acquisition")
    }
}
/// The native-update protocol on 127.0.0.1, with synthetic signatures.
pub struct FakeMarketplace {
    pub origin: String,
    market: Arc<Mutex<Market>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl FakeMarketplace {
    pub fn start(env: &Env, version: &str, bytes: Vec<u8>, header_offset: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        let artifact = artifact_json(version, bytes.len() as u64, &verify::digest(&bytes), Utc::now());
        let market = Arc::new(Mutex::new(Market {
            origin: origin.clone(),
            artifact,
            bytes,
            header_offset,
            outer: env.outer.clone(),
            inner: env.inner.clone(),
            sequence: 0,
            requests: HashMap::new(),
            seen: Vec::new(),
            tamper: false,
            listed: None,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (market, stop) = (market.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            serve(stream, &market);
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
            })
        };
        Self { origin, market, stop, thread: Some(thread) }
    }
    fn with<T>(&self, f: impl FnOnce(&mut Market) -> T) -> T {
        f(&mut self.market.lock().unwrap_or_else(|e| e.into_inner()))
    }
    /// The person approves request `id` in the browser.
    pub fn approve(&self, id: &str) {
        self.with(|m| m.requests.get_mut(id).unwrap().approved = true);
    }
    pub fn tamper(&self, on: bool) {
        self.with(|m| m.tamper = on);
    }
    /// The catalog lists exactly these artifacts (`None`: the one artifact).
    pub fn list(&self, artifacts: Option<Vec<Value>>) {
        self.with(|m| m.listed = artifacts);
    }
    pub fn polls(&self, id: &str) -> usize {
        self.with(|m| m.requests.get(id).map_or(0, |r| r.polls))
    }
    pub fn downloads(&self, id: &str) -> usize {
        self.with(|m| m.requests.get(id).map_or(0, |r| r.downloads))
    }
    pub fn grant(&self, id: &str) -> Option<String> {
        self.with(|m| m.requests.get(id).and_then(|r| r.grant.clone()))
    }
    pub fn sequence(&self) -> u64 {
        self.with(|m| m.sequence)
    }
    pub fn seen(&self) -> Vec<Seen> {
        self.with(|m| m.seen.clone())
    }
    pub fn challenge_matches(&self, id: &str, verifier: &str) -> bool {
        self.with(|m| m.requests.get(id).is_some_and(|r| r.challenge == challenge(verifier)))
    }
    pub fn artifact(&self) -> Value {
        self.with(|m| m.artifact.clone())
    }
    /// A request already approved in the browser and exchanged by the app,
    /// as it stands when the app hands off to the helper. Returns its id.
    pub fn approved_request(&self, verifier: &str, expires: DateTime<Utc>) -> String {
        let id = request_name();
        self.with(|m| {
            m.requests.insert(
                id.clone(),
                Pending { challenge: challenge(verifier), expires, approved: true, polls: 1, exchanged: true, grant: None, downloads: 1 },
            )
        });
        id
    }
    /// Fresh signed acquisition metadata for the artifact (what poll returned).
    pub fn acquisition(&self) -> Envelope {
        self.with(|m| m.metadata())
    }
}
impl Drop for FakeMarketplace {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
fn request_name() -> String {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).unwrap();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn respond(stream: &mut TcpStream, status: u16, kind: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        410 => "Gone",
        _ => "Bad Request",
    };
    let head = format!("HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len());
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}
fn json_reply(stream: &mut TcpStream, status: u16, value: Value) {
    respond(stream, status, "application/json", value.to_string().as_bytes());
}
fn serve(mut stream: TcpStream, market: &Mutex<Market>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 65536 {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or("").to_owned(), first.next().unwrap_or("").to_owned());
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned())))
        .collect();
    let length = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0usize);
    let mut body = vec![0u8; length.min(1 << 20)];
    if stream.read_exact(&mut body).is_err() {
        return;
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let mut m = market.lock().unwrap_or_else(|e| e.into_inner());
    let seen = Seen { method: method.clone(), target: target.clone(), headers: headers.clone() };
    m.seen.push(seen.clone());
    let parts: Vec<&str> = target.trim_start_matches("/api/v1/native-updates/").split('/').collect();
    let now = Utc::now();
    match (method.as_str(), target.as_str()) {
        ("GET", "/api/v1/catalog/reelwright?acceptancePolicy=immutable-release") => {
            let artifacts = m.listed.clone().map_or_else(|| json!([m.artifact]), Value::from);
            json_reply(&mut stream, 200, json!({"app":{"id":"reelwright","slug":"reelwright"},"artifacts":artifacts}));
        }
        ("POST", "/api/v1/native-updates") => {
            if body["appId"] != "reelwright"
                || body["artifactId"] != m.artifact["id"]
                || body["codeChallengeMethod"] != "S256"
                || body["acceptancePolicy"] != "immutable-release"
                || body["codeChallenge"].as_str().is_none_or(|c| c.len() != 43)
            {
                return json_reply(&mut stream, 400, json!({"code":"INVALID"}));
            }
            let id = request_name();
            let expires = now + chrono::Duration::minutes(10);
            m.requests.insert(
                id.clone(),
                Pending { challenge: body["codeChallenge"].as_str().unwrap().into(), expires, approved: false, polls: 0, exchanged: false, grant: None, downloads: 0 },
            );
            let uri = format!("{}/native-updates/{id}", m.origin);
            json_reply(&mut stream, 200, json!({"requestId":id,"verificationUri":uri,"verificationCode":"RWUP-7K2Q","expiresAt":expires,"interval":5}));
        }
        ("POST", _) if parts.len() == 2 && parts[1] == "poll" => {
            let verifier = body["codeVerifier"].as_str().unwrap_or("").to_owned();
            let Some(r) = m.requests.get_mut(parts[0]) else { return json_reply(&mut stream, 404, json!({"code":"NATIVE_UPDATE_NOT_FOUND"})) };
            if r.challenge != challenge(&verifier) {
                return json_reply(&mut stream, 403, json!({"code":"NATIVE_UPDATE_PROOF_INVALID"}));
            }
            r.polls += 1;
            if !r.approved {
                return json_reply(&mut stream, 200, json!({"status":"pending"}));
            }
            if r.exchanged {
                return json_reply(&mut stream, 409, json!({"code":"NATIVE_UPDATE_ALREADY_EXCHANGED"}));
            }
            r.exchanged = true;
            let grant = random_proof();
            r.grant = Some(grant.clone());
            let id = parts[0].to_owned();
            let metadata = m.metadata();
            let url = format!("{}/api/v1/native-updates/{id}/download", m.origin);
            json_reply(&mut stream, 200, json!({"status":"approved","acquisitionId":"acq_fixture","artifact":m.artifact,"metadata":metadata,"downloadUrl":url,"downloadAuthorization":grant,"downloadExpiresAt":now+chrono::Duration::minutes(4)}));
        }
        ("GET", _) if parts.len() == 2 && parts[1] == "download" => {
            let (bytes, tamper) = (m.bytes.clone(), m.tamper);
            let Some(r) = m.requests.get_mut(parts[0]) else { return json_reply(&mut stream, 404, json!({"code":"NATIVE_UPDATE_NOT_FOUND"})) };
            r.downloads += 1;
            let bearer = seen.header("authorization").map(str::to_owned);
            let proof = seen.header("x-native-update-proof").unwrap_or("").to_owned();
            if r.downloads > 1 || r.grant.as_ref().map(|g| format!("Bearer {g}")) != bearer || r.challenge != challenge(&proof) {
                return json_reply(&mut stream, 403, json!({"code":"NATIVE_UPDATE_DOWNLOAD_INVALID"}));
            }
            let mut bytes = bytes;
            if tamper {
                let middle = bytes.len() / 2;
                bytes[middle] ^= 0x55;
            }
            respond(&mut stream, 200, "application/octet-stream", &bytes);
        }
        ("POST", _) if parts.len() == 2 && parts[1] == "revalidate" => {
            let verifier = body["codeVerifier"].as_str().unwrap_or("").to_owned();
            let Some(r) = m.requests.get(parts[0]) else { return json_reply(&mut stream, 404, json!({"code":"NATIVE_UPDATE_NOT_FOUND"})) };
            if r.challenge != challenge(&verifier) {
                return json_reply(&mut stream, 403, json!({"code":"NATIVE_UPDATE_PROOF_INVALID"}));
            }
            if r.expires <= now || !r.approved {
                return json_reply(&mut stream, 410, json!({"code":"NATIVE_UPDATE_EXPIRED"}));
            }
            let expires = r.expires;
            let metadata = m.metadata();
            json_reply(&mut stream, 200, json!({"artifact":m.artifact,"metadata":metadata,"expiresAt":expires}));
        }
        _ => json_reply(&mut stream, 404, json!({"code":"NATIVE_UPDATE_NOT_FOUND"})),
    }
}
