use super::*;
use anyhow::Result;
use ed25519_dalek::{Signer, SigningKey};
use reqwest::Certificate;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Cursor, Write},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

struct Origin {
    dir: TempDir,
    server: Child,
    port: u16,
}

impl Drop for Origin {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// The python that runs the HTTPS test origin (tests/https_origin.py): RW_TEST_PYTHON when it is
/// set, else the first `python` on PATH. It runs isolated (`-I`), so its `cryptography` must be in
/// its own site-packages, not the user site (tests/README.md).
fn test_python() -> (PathBuf, &'static str) {
    match std::env::var_os("RW_TEST_PYTHON") {
        Some(p) if !p.is_empty() => (PathBuf::from(p), "RW_TEST_PYTHON"),
        _ => (PathBuf::from("python"), "the first python on PATH"),
    }
}

/// What to do when the origin can't start, after what went wrong.
const ORIGIN_FIX: &str = "The HTTPS test origin needs a Python whose cryptography package imports \
    in isolated mode (python -I, which leaves out the user site-packages and PYTHON* variables). \
    Install it into that Python's own site-packages (python -m pip install cryptography, without \
    --user), or set RW_TEST_PYTHON to the path of a python that has it \
    (crates/rw-components/tests/README.md).";

impl Origin {
    fn new() -> Result<Self> {
        let (python, from) = test_python();
        Self::start(&python, from, &[])
    }
    /// The origin under `python` (named by `from`), with `flags` before its own `-I -u`.
    fn start(python: &Path, from: &str, flags: &[&str]) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/https_origin.py");
        let mut server = Command::new(python)
            .args(flags)
            .args(["-I", "-u"])
            .arg(script)
            .arg(dir.path())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| {
                anyhow::anyhow!(
                    "{} ({from}) could not be started: {e}. {ORIGIN_FIX}",
                    python.display()
                )
            })?;
        let mut ready = String::new();
        BufReader::new(server.stdout.take().unwrap()).read_line(&mut ready)?;
        if let Ok(port) = ready.trim().parse() {
            return Ok(Self { dir, server, port });
        }
        let _ = server.kill();
        let status = server.wait()?;
        match ready.trim().split('\t').collect::<Vec<_>>()[..] {
            ["no-cryptography", exe, version, error] => anyhow::bail!(
                "{exe} (Python {version}, {from}) can't import cryptography in isolated mode: \
                 {error}. {ORIGIN_FIX}"
            ),
            _ => anyhow::bail!(
                "{} ({from}) ran tests/https_origin.py, which ended ({status}) without giving its \
                 port (its error, if any, is above; first line {:?}). {ORIGIN_FIX}",
                python.display(),
                ready.trim()
            ),
        }
    }
    fn store(&self) -> PathBuf {
        self.dir.path().join("components")
    }
    fn url(&self, path: &str) -> String {
        format!("https://127.0.0.1:{}/{path}", self.port)
    }
    fn spec(&self, bytes: &[u8], urls: &[&str], rule: serde_json::Value) -> serde_json::Value {
        json!({"urls":urls.iter().map(|v| self.url(v)).collect::<Vec<_>>(),
            "sizeBytes":bytes.len(), "sha256":hex::encode(Sha256::digest(bytes)), "unpack":rule,
            "unpackedSizeBytes":bytes.len(), "installedBytes":null})
    }
    fn make(&self, generation: u64, components: &[serde_json::Value]) -> Result<Component> {
        let bytes = serde_json::to_vec(
            &json!({"format":1,"generation":generation,"minimumAppVersion":"0.0.1","components":components}),
        )?;
        fs::write(self.dir.path().join("manifest.json"), &bytes)?;
        let signer = SigningKey::from_bytes(&[0x42; 32]);
        fs::write(
            self.dir.path().join("manifest.sig"),
            hex::encode(signer.sign(&bytes).to_bytes()),
        )?;
        load_signed(self.dir.path())
    }
    fn fetch(&self, c: &Component) -> Result<PathBuf> {
        fixture_fetch(c, self.dir.path())
    }
    fn requests(&self) -> Result<Vec<(String, String)>> {
        fs::read_to_string(self.dir.path().join("requests.jsonl"))?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    }
}

fn definition(id: &str, payload: serde_json::Value) -> serde_json::Value {
    json!({"id":id,"version":"1","purpose":"fixture","license":"CC0","notices":"Generated test data","files":[payload]})
}
fn load_signed(dir: &Path) -> Result<Component> {
    let key = SigningKey::from_bytes(&[0x42; 32]).verifying_key();
    Component::with_key(
        &fs::read(dir.join("manifest.json"))?,
        &fs::read_to_string(dir.join("manifest.sig"))?,
        key.as_bytes(),
        "0.0.1",
        "development",
    )
}
fn fixture_fetch(c: &Component, dir: &Path) -> Result<PathBuf> {
    let ca = Certificate::from_pem(&fs::read(dir.join("ca.pem"))?)?;
    c.fetch_with(&dir.join("components"), &|_| (), || {
        Client::builder()
            .no_proxy()
            .add_root_certificate(ca.clone())
    })
}

fn copy(path: &str) -> serde_json::Value {
    json!({"kind":"copy","path":path})
}

#[test]
fn tampered_manifest_refused_before_network() {
    let original = include_bytes!("../fixtures/blender.windows-x64.json");
    let signature = include_str!("../fixtures/blender.windows-x64.sig");
    let spike_key: [u8; 32] = hex::decode(include_str!("spike-v2-public.hex").trim())
        .unwrap()
        .try_into()
        .unwrap();
    assert!(Manifest::verified(original, signature, &spike_key, "0.0.1").is_ok());
    let mut changed = original.to_vec();
    changed.push(b' ');
    let error = Manifest::verified(&changed, signature, &spike_key, "0.0.1")
        .err()
        .unwrap();
    println!("{error:#}");
    assert!(error.to_string().contains("signature rejected"));
}

#[test]
fn a_python_that_cannot_import_cryptography_is_named_with_the_fix() {
    // `-S` leaves out every site-packages, so the test python itself stands in for one without
    // cryptography: the origin says which python it was and how to point the tests at another.
    let (python, from) = test_python();
    let error = Origin::start(&python, from, &["-S"])
        .err()
        .expect("no origin without cryptography");
    let text = error.to_string();
    println!("{text}");
    assert!(
        text.contains("can't import cryptography in isolated mode: No module named 'cryptography'"),
        "{text}"
    );
    assert!(
        text.contains(" (Python 3.") && text.contains(from),
        "{text}"
    );
    assert!(
        text.contains("RW_TEST_PYTHON") && text.contains("tests/README.md"),
        "{text}"
    );
    let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-python.exe");
    let text = Origin::start(&missing, "RW_TEST_PYTHON", &[])
        .err()
        .expect("no origin from a missing python")
        .to_string();
    assert!(
        text.contains("no-such-python.exe (RW_TEST_PYTHON) could not be started")
            && text.contains("RW_TEST_PYTHON to the path of a python"),
        "{text}"
    );
}

#[test]
fn tampered_payload_never_installed() -> Result<()> {
    let origin = Origin::new()?;
    let bytes = b"content pinned in manifest";
    fs::write(origin.dir.path().join("raw"), bytes)?;
    let c = origin.make(
        1,
        &[definition(
            "sample",
            origin.spec(bytes, &["bad"], copy("data")),
        )],
    )?;
    let error = origin.fetch(&c).unwrap_err();
    println!("{error:#}");
    assert!(format!("{error:#}").contains("SHA-256 mismatch"));
    assert!(!origin.store().join("installed/sample/1").exists());
    Ok(())
}

fn archive(name: &str) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(name, SimpleFileOptions::default())?;
    zip.write_all(b"ZIP fixture")?;
    Ok(zip.finish()?.into_inner())
}

#[test]
fn traversal_zip_is_rejected_atomically() -> Result<()> {
    let origin = Origin::new()?;
    let zip = archive("../outside")?;
    fs::write(origin.dir.path().join("zip"), &zip)?;
    let c = origin.make(
        1,
        &[definition(
            "sample",
            origin.spec(&zip, &["zip"], json!({"kind":"zip"})),
        )],
    )?;
    let error = origin.fetch(&c).unwrap_err();
    println!("{error:#}");
    assert!(format!("{error:#}").contains("unsafe path"));
    assert!(!origin.store().join("installed/sample/1").exists());
    assert!(!origin.store().join("staging/sample/outside").exists());
    Ok(())
}

#[test]
fn killed_process_resumes_from_durable_prefix() -> Result<()> {
    if let Some(dir) = std::env::var_os("RW_TEST_ORIGIN_DIR") {
        let dir = PathBuf::from(dir);
        fixture_fetch(&load_signed(&dir)?, &dir)?;
        return Ok(());
    }
    let o = Origin::new()?;
    let old = b"first active file";
    fs::write(o.dir.path().join("base"), old)?;
    let baseline = definition("base", o.spec(old, &["base"], copy("base.bin")));
    o.fetch(&o.make(1, std::slice::from_ref(&baseline))?)?;
    let bytes = vec![0x5a; 512 * 1024];
    fs::write(o.dir.path().join("raw"), &bytes)?;
    let mut payload = o.spec(&bytes, &["failed", "redirect"], copy("sample.bin"));
    payload["redirectHosts"] = json!(["localhost"]);
    let c = o.make(2, &[baseline, definition("sample", payload)])?;
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "tests::killed_process_resumes_from_durable_prefix",
        ])
        .env("RW_TEST_ORIGIN_DIR", o.dir.path())
        .stdout(Stdio::null())
        .spawn()?;
    let partial = o.store().join(format!(
        "cache/sample/1/{}.part",
        c.catalog.components[1].files[0].sha256
    ));
    let start = Instant::now();
    loop {
        if fs::metadata(&partial).is_ok_and(|v| v.len() >= 32768) {
            break;
        }
        if child.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("child did not produce a partial file");
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        Component::active(&o.store())?
            .context("baseline missing during update")?
            .generation,
        1
    );
    child.kill()?;
    let status = child.wait()?;
    let kept = fs::metadata(&partial)?.len();
    assert!(kept > 0 && kept < bytes.len() as u64 && !status.success());
    assert!(!o.store().join("installed/sample/1").exists());
    let registry = o.store().join("registry/state.json");
    let state: serde_json::Value = serde_json::from_reader(fs::File::open(&registry)?)?;
    assert_eq!(state["active"]["generation"], 1);
    assert_eq!(state["highestGeneration"], 2);
    let events = std::sync::Mutex::new(Vec::new());
    let observe = |e| events.lock().unwrap().push(e);
    let ca = Certificate::from_pem(&fs::read(o.dir.path().join("ca.pem"))?)?;
    let builder = || {
        Client::builder()
            .no_proxy()
            .add_root_certificate(ca.clone())
    };
    c.fetch_with(&o.store(), &observe, &builder)?;
    c.verify(&o.store())?;
    let state: serde_json::Value = serde_json::from_reader(fs::File::open(&registry)?)?;
    assert_eq!(state["active"]["generation"], 2);
    let result = o.store().join("installed/sample/1");
    let requests = o.requests()?;
    assert_eq!(requests.last().unwrap().1, format!("bytes={kept}-"));
    assert!(
        requests
            .iter()
            .any(|(host, range)| host == "failed" && range == &format!("bytes={kept}-"))
    );
    assert_eq!(fs::read(result.join("sample.bin"))?, bytes);
    {
        let events = events.lock().unwrap();
        for event in events.iter().filter(|event| event.component == "sample") {
            let encoded = serde_json::to_value(event)?;
            if event.phase == "download" {
                assert_eq!(encoded["name"], "sample.bin", "download payload name");
            } else {
                assert!(encoded["name"].is_null() && encoded["sourceHost"].is_null());
            }
        }
        let sources: Vec<_> = events
            .iter()
            .filter(|e| e.component == "sample" && e.phase == "download")
            .map(|e| {
                (
                    e.mirror,
                    e.source_kind,
                    e.source_host.as_deref(),
                    e.received,
                )
            })
            .collect();
        assert!(sources.contains(&(0, Some("request"), Some("127.0.0.1"), kept)));
        assert!(sources.contains(&(0, Some("response"), Some("127.0.0.1"), kept)));
        assert!(sources.contains(&(1, Some("request"), Some("127.0.0.1"), kept)));
        assert!(sources.contains(&(1, Some("response"), Some("localhost"), kept)));
        assert!(sources.contains(&(1, Some("response"), Some("localhost"), bytes.len() as u64)));
        assert!(!serde_json::to_string(&*events)?.contains("fixture=opaque"));
        println!(
            "download: failed primary, mirror[1] 127.0.0.1, redirected response localhost at {kept} and {} bytes",
            bytes.len()
        );
    }
    events.lock().unwrap().clear();
    let cached = Dir::root(&o.store().join("cache/sample/1"), false)?;
    download::acquire(
        &cached,
        "sample",
        &c.catalog.components[1].files[0],
        builder(),
        &observe,
        &Cancellation::default(),
    )?;
    let events = events.lock().unwrap();
    let hit = events
        .iter()
        .find(|e| e.phase == "download")
        .context("expected verified cache progress")?;
    assert!(hit.source_host.is_none() && hit.source_kind.is_none());
    assert_eq!(serde_json::to_value(hit)?["name"], "sample.bin");
    assert_eq!(hit.received, bytes.len() as u64);
    assert_eq!(requests, o.requests()?);
    println!(
        "verified cache: {} bytes, sourceHost null, zero new requests",
        hit.received
    );
    println!(
        "Child {status}; retained {kept} bytes; GET Range: bytes={kept}-; verified {} bytes",
        bytes.len()
    );
    Ok(())
}

#[test]
fn older_valid_signature_is_refused() -> Result<()> {
    let o = Origin::new()?;
    let item = definition("sample", o.spec(b"x", &["raw"], copy("x.bin")));
    fs::write(o.dir.path().join("raw"), b"x")?;
    o.fetch(&o.make(8, std::slice::from_ref(&item))?)?;
    let older = o.make(7, &[item])?;
    let error = o.fetch(&older).unwrap_err();
    println!("{error:#}");
    assert!(format!("{error:#}").contains("rollback refused: 7 < 8"));
    assert_eq!(o.requests()?.len(), 1);
    Ok(())
}

#[test]
fn signed_minimum_compares_the_calling_app_version() -> Result<()> {
    let original = include_bytes!("../fixtures/blender.windows-x64.json");
    let mut catalog: serde_json::Value = serde_json::from_slice(original)?;
    catalog["minimumAppVersion"] = json!("2.0.0");
    let bytes = serde_json::to_vec(&catalog)?;
    let signer = SigningKey::from_bytes(&[0x42; 32]);
    let sig = hex::encode(signer.sign(&bytes).to_bytes());
    let verify = |v| {
        Component::with_key(
            &bytes,
            &sig,
            signer.verifying_key().as_bytes(),
            v,
            "development",
        )
    };
    for version in ["0.0.1", "2.0.0-rc.1", "bad-version"] {
        let error = verify(version)
            .err()
            .context("unexpectedly accepted version")?;
        println!("caller {version}: {error}");
        assert!(
            error.to_string().contains("Reelwright") || error.to_string().contains("app version")
        );
    }
    for version in ["2.0.0", "2.0.0+build.5", "2.1.0"] {
        verify(version)?;
    }
    Ok(())
}

#[test]
fn immutable_version_and_legacy_migration_precede_network() -> Result<()> {
    for legacy in [false, true] {
        let o = Origin::new()?;
        let data = b"original";
        fs::write(o.dir.path().join("raw"), data)?;
        let payload = o.spec(data, &["raw"], copy("sample.bin"));
        let c = o.make(1, &[definition("sample", payload.clone())])?;
        let location = o.fetch(&c)?;
        let file = location.join("sample.bin");
        let modified = file.metadata()?.modified()?;
        let registry = o.store().join("registry/state.json");
        if legacy {
            let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&registry)?)?;
            state.as_object_mut().unwrap().remove("versions");
            fs::write(&registry, serde_json::to_vec(&state)?)?;
        }
        let before = fs::read(&registry)?;
        let try_changed = |payload| -> Result<()> {
            let new = o.make(2, &[definition("sample", payload)])?;
            let err = o.fetch(&new).unwrap_err();
            println!("legacy={legacy}: {err:#}");
            assert!(err.to_string().contains("immutable component sample/1"));
            assert_eq!(fs::read(&registry)?, before);
            assert_eq!(o.requests()?.len(), 1);
            assert_eq!(file.metadata()?.modified()?, modified);
            assert_eq!(fs::read(&file)?, data);
            Ok(())
        };
        try_changed(o.spec(b"modified", &["raw"], copy("sample.bin")))?;
        try_changed(o.spec(data, &["raw"], copy("moved.bin")))?;
        c.verify(&o.store())?;
        let mirror_only = o.make(
            2,
            &[definition(
                "sample",
                o.spec(data, &["failed", "raw"], copy("sample.bin")),
            )],
        )?;
        o.fetch(&mirror_only)?;
        mirror_only.verify(&o.store())?;
        assert_eq!(o.requests()?.len(), 1);
        assert_eq!(file.metadata()?.modified()?, modified);
    }
    Ok(())
}

/// Exercise the signed setup API without opening a socket. The transport below
/// supplies tiny byte slices at the retained prefix; publish and verify are real.
#[test]
fn first_launch_selection_cancel_resume_and_optional_addition() -> Result<()> {
    use std::{collections::BTreeMap, fs::OpenOptions, sync::Mutex};
    let home = tempfile::tempdir()?;
    let root = home.path().join("store");
    let signer = SigningKey::from_bytes(&[0x42; 32]);
    let bytes: BTreeMap<&str, &[u8]> = BTreeMap::from([
        ("ming", b"model data for the test".as_slice()),
        ("ffmpeg", b"ffmpeg fixture".as_slice()),
        ("blender", b"optional fixture".as_slice()),
    ]);
    let manifest = |generation: u64, include_blender: bool| -> Result<Component> {
        let mut defs = Vec::new();
        for (id, role, path, optional) in [
            ("ming", "weights", "model.safetensors", false),
            ("ffmpeg", "ffmpeg", "bin/ffmpeg.exe", false),
            ("blender", "blender", "bin/blender.exe", true),
        ] {
            if id == "blender" && !include_blender {
                continue;
            }
            let data = bytes[id];
            defs.push(json!({"id":id,"version":"1","purpose":"synthetic","license":"CC0","notices":"local synthetic data",
                "optional":optional,"runtimeFiles":{role:path},"files":[{"urls":["https://fixture.invalid/payload"],"sizeBytes":data.len(),"unpackedSizeBytes":data.len(),
                "installedBytes":data.len(),"sha256":hex::encode(Sha256::digest(data)),"unpack":{"kind":"copy","path":path}}]}));
        }
        let raw = serde_json::to_vec(
            &json!({"format":1,"generation":generation,"minimumAppVersion":"0.0.1","components":defs}),
        )?;
        Component::with_key(
            &raw,
            &hex::encode(signer.sign(&raw).to_bytes()),
            signer.verifying_key().as_bytes(),
            "0.0.1",
            "development",
        )
    };
    let old = manifest(1, false)?;
    let next = manifest(2, true)?;
    let listed = next.list();
    assert_eq!(
        listed.required_download_bytes,
        (bytes["ming"].len() + bytes["ffmpeg"].len()) as u64
    );
    assert!(
        listed
            .components
            .iter()
            .find(|c| c.id == "blender")
            .unwrap()
            .optional
    );
    let offsets = Mutex::new(Vec::new());
    let stream = |cache: &Dir,
                  id: &str,
                  payload: &Payload,
                  notify: download::Notify,
                  stop: &Cancellation|
     -> Result<()> {
        let path = cache.path().join(format!("{}.part", payload.sha256));
        let mut file = OpenOptions::new().append(true).create(true).open(path)?;
        let start = file.metadata()?.len() as usize;
        offsets.lock().unwrap().push((id.to_owned(), start));
        let mut at = start;
        for piece in bytes[id][start..].chunks(3) {
            stop.check()?;
            file.write_all(piece)?;
            at += piece.len();
            notify(Progress::download(id, payload, 0, at as u64, None));
        }
        Ok(())
    };
    let original = old.install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)?;
    assert_eq!(original.components.len(), 2);
    assert!(!original.first_launch_ready);
    assert_eq!(original.missing_first_launch_roles, ["anchor"]);
    assert!(
        original.runtime_files["weights"]
            .join("model.safetensors")
            .is_file()
    );
    assert!(!root.join("cache/blender").exists());
    let next_required =
        next.install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)?;
    assert_eq!(next_required.generation, 2);
    assert_eq!(next_required.components.len(), 2);
    let stop = Cancellation::default();
    let request = vec!["blender".to_owned()];
    let error = next
        .install_with(
            &root,
            &request,
            &stop,
            &|e| {
                if e.component == "blender" && e.received > 0 {
                    stop.cancel();
                }
            },
            &stream,
        )
        .unwrap_err();
    assert!(error.is::<Cancelled>());
    assert_eq!(Component::active(&root)?.unwrap().components.len(), 2);
    assert!(next.verify_selected(&root, &request).is_err());
    assert!(!root.join("installed/blender/1").exists());
    assert!(
        old.install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)
            .unwrap_err()
            .to_string()
            .contains("rollback")
    );
    let expanded =
        next.install_with(&root, &request, &Cancellation::default(), &|_| {}, &stream)?;
    assert_eq!(expanded.components.len(), 3);
    assert!(offsets.lock().unwrap().contains(&("blender".to_owned(), 3)));
    let req = download::request(&Client::new(), "https://fixture.invalid/unused", 3).build()?;
    assert_eq!(req.headers()[reqwest::header::RANGE], "bytes=3-");
    let stalled = Cancellation::default();
    let signal = stalled.clone();
    let native = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        signal.cancel()
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let error = rt
        .block_on(stalled.run_until_cancelled(std::future::pending::<Result<()>>()))
        .unwrap_err();
    assert!(error.is::<Cancelled>() && native.join().unwrap());

    next.install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)?;
    assert_eq!(
        next.verify_selected(&root, &request)?.runtime_files.len(),
        3
    );
    fs::write(&expanded.runtime_files["ffmpeg"], b"changed")?;
    assert!(next.verify_selected(&root, &[]).is_err());
    println!(
        "Signed required setup installed Ming and FFmpeg, optional Blender stayed absent. Cancel retained 3 bytes and the complete prior activation. Resume used the 3-byte prefix and added Blender. Required-only retry preserved Blender. Rollback and changed installed bytes were refused."
    );
    Ok(())
}

/// The release catalog, pinned by SHA-256 instead of signed (a release built
/// without a publisher key). Same parsing and app-version checks as a signed one.
#[test]
fn pinned_catalog_accepts_only_its_exact_bytes() -> Result<()> {
    let vendor = include_bytes!("../../../components/vendor.windows-x64.json");
    let pin = hex::encode(Sha256::digest(vendor));
    let c = Component::with_pin(vendor, &pin, "0.0.1-beta.1")?;
    let listed = c.list();
    assert_eq!(listed.trust, "pinned");
    assert_eq!(listed.signing_key_id, None);
    assert_eq!(listed.catalog_sha256, pin);
    let json = serde_json::to_value(&listed)?;
    assert!(
        json.get("signingKeyId").is_none(),
        "no key verified a pinned catalog"
    );
    assert_eq!(c.signature, NO_SIGNATURE);

    for at in [0, vendor.len() / 2, vendor.len() - 1] {
        let mut changed = vendor.to_vec();
        changed[at] ^= 1;
        let error = Component::with_pin(&changed, &pin, "0.0.1-beta.1")
            .err()
            .context("an altered catalog was accepted")?;
        assert!(
            error
                .to_string()
                .contains("accepts only the download catalog it was built with"),
            "{error:#}"
        );
    }
    let mut longer = vendor.to_vec();
    longer.push(b'\n');
    assert!(Component::with_pin(&longer, &pin, "0.0.1-beta.1").is_err());
    assert!(Component::with_pin(vendor, &pin.to_uppercase(), "0.0.1-beta.1").is_err());
    assert!(Component::with_pin(vendor, "", "0.0.1-beta.1").is_err());

    let error = Component::with_pin(vendor, &pin, "0.0.1-alpha.1")
        .err()
        .context("an older calling app was accepted")?;
    assert!(
        error.to_string().contains("calling app is 0.0.1-alpha.1"),
        "{error:#}"
    );
    assert!(Component::with_pin(vendor, &pin, "not-a-version").is_err());

    // A pin authenticates bytes; it does not make an invalid catalog valid.
    let mut catalog: serde_json::Value = serde_json::from_slice(vendor)?;
    catalog["components"][0]["files"][0]["urls"] = json!(["http://plain.example/file"]);
    let insecure = serde_json::to_vec(&catalog)?;
    let error = Component::with_pin(
        &insecure,
        &hex::encode(Sha256::digest(&insecure)),
        "0.0.1-beta.1",
    )
    .err()
    .context("a pinned plain-HTTP catalog was accepted")?;
    assert!(error.to_string().contains("HTTPS"), "{error:#}");
    let garbage = b"not json";
    assert!(
        Component::with_pin(
            garbage,
            &hex::encode(Sha256::digest(garbage)),
            "0.0.1-beta.1"
        )
        .is_err()
    );
    println!(
        "pinned {pin}: exact bytes accepted; three one-byte changes, an appended newline, an older caller and an invalid pinned catalog refused"
    );
    Ok(())
}

/// A build that checks signatures never treats `-` (no signature file) as one.
#[cfg(rw_debug_catalog_keys)]
#[test]
fn a_signature_build_refuses_a_missing_signature() {
    let vendor = include_bytes!("../../../components/vendor.windows-x64.json");
    for none in [NO_SIGNATURE, "", "  \n"] {
        let error = Component::open(vendor, none, "0.0.1-beta.1").err().unwrap();
        assert!(
            error.to_string().contains("no signature file was given"),
            "{error:#}"
        );
    }
    let dev = include_str!("../../../components/vendor.windows-x64.dev.sig");
    assert_eq!(
        Component::open(vendor, dev, "0.0.1-beta.1").unwrap().trust,
        "development"
    );
}

/// A pinned release installing over a store a development build filled with the
/// same catalog keeps working: the kept signature becomes `-`, and back.
#[test]
fn pinned_and_signed_installs_share_one_store() -> Result<()> {
    let home = tempfile::tempdir()?;
    let root = home.path().join("store");
    let data = b"pinned payload".as_slice();
    let raw = serde_json::to_vec(
        &json!({"format":1,"generation":1,"minimumAppVersion":"0.0.1","components":[
        {"id":"ffmpeg","version":"1","purpose":"synthetic","license":"CC0","notices":"local synthetic data",
         "runtimeFiles":{"ffmpeg":"bin/ffmpeg.exe"},"files":[{"urls":["https://fixture.invalid/payload"],
         "sizeBytes":data.len(),"unpackedSizeBytes":data.len(),"installedBytes":data.len(),
         "sha256":hex::encode(Sha256::digest(data)),"unpack":{"kind":"copy","path":"bin/ffmpeg.exe"}}]}]}),
    )?;
    let signer = SigningKey::from_bytes(&[0x42; 32]);
    let sig = hex::encode(signer.sign(&raw).to_bytes());
    let signed = Component::with_key(
        &raw,
        &sig,
        signer.verifying_key().as_bytes(),
        "0.0.1",
        "development",
    )?;
    let pinned = Component::with_pin(&raw, &hex::encode(Sha256::digest(&raw)), "0.0.1")?;
    let stream = |cache: &Dir,
                  _: &str,
                  payload: &Payload,
                  _: download::Notify,
                  _: &Cancellation|
     -> Result<()> {
        fs::write(cache.path().join(format!("{}.part", payload.sha256)), data)?;
        Ok(())
    };
    let kept = root.join(format!("registry/{}.sig", signed.digest));
    signed.install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)?;
    assert_eq!(fs::read_to_string(&kept)?, sig);
    let located = pinned.install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)?;
    assert!(located.runtime_files["ffmpeg"].is_file());
    assert_eq!(fs::read_to_string(&kept)?, NO_SIGNATURE);
    pinned.verify_selected(&root, &[])?;
    signed.install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)?;
    assert_eq!(fs::read_to_string(&kept)?, sig);
    // Two different real signatures for one catalog are still refused.
    let other = SigningKey::from_bytes(&[0x43; 32]);
    let resigned = Component::with_key(
        &raw,
        &hex::encode(other.sign(&raw).to_bytes()),
        other.verifying_key().as_bytes(),
        "0.0.1",
        "development",
    )?;
    let error = resigned
        .install_with(&root, &[], &Cancellation::default(), &|_| {}, &stream)
        .unwrap_err();
    assert!(
        error.to_string().contains("retained catalog changed"),
        "{error:#}"
    );
    Ok(())
}
