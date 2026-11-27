//! Native offline stage fixtures. The voice child stops after checking its
//! revision and file handles; the test never allocates a speech model.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_BACKUP_SEMANTICS};

fn arg(key: &str) -> Result<String> {
    env::args()
        .skip_while(|a| a != key)
        .nth(1)
        .context("fixture argument missing")
}
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[path = "../../film-protocol.rs"]
mod film_protocol;

#[path = "fixtures/provider_limit.rs"]
mod provider_limit;

fn writer() -> Result<()> {
    let script = serde_json::to_vec(&json!({"title":"One frame","scenes":[{
        "id":"s01","template":"title","params":{"title":"One frame"},
        "narration":["Check the model."]}]}))?;
    fs::write(Path::new(&arg("--project")?).join("script.json"), &script)?;
    println!("{}", json!({"ok":true,"script_sha256":hash(&script)}));
    Ok(())
}
fn voice() -> Result<()> {
    let weights = PathBuf::from(arg("--weights")?);
    let model = weights.join("model.safetensors");
    let expected = hash(&fs::read(&model)?);
    let anchor = PathBuf::from(arg("--anchor")?);
    if anchor
        .file_name()
        .is_some_and(|name| name == "charlotte.preset.json")
    {
        let bytes = fs::read(&anchor)?;
        ensure!(
            bytes.len() == 5642
                && hash(&bytes)
                    == "b5f1a7d532b9a9003fe175ef97043abe2a787ff3076f6fbd59d5f1c0788849e7",
            "unexpected bundled preset bytes"
        );
        ensure!(
            OpenOptions::new().write(true).open(&anchor).is_err(),
            "bundled preset admits writes while the narrator is running"
        );
    }
    ensure!(
        arg("--revision")? == expected,
        "child received a different revision"
    );
    ensure!(
        OpenOptions::new().write(true).open(&model).is_err(),
        "model admits writes"
    );
    ensure!(
        OpenOptions::new()
            .access_mode(DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&weights)
            .is_err(),
        "model directory admits renames"
    );
    println!(
        "{}",
        json!({"ok":false,"code":"fixture_stop","message":"Verified model revision and file pins"})
    );
    Ok(())
}

fn make(project: &Path, weights: &Path, policy: &str) -> Result<Vec<Value>> {
    let stage = env::current_exe()?;
    let out = Command::new(env!("CARGO_BIN_EXE_rw"))
        .args(["film", "make"])
        .arg(project)
        .args(["--review-script", policy, "--agents"])
        .arg(&stage)
        .arg("--voice")
        .arg(weights.with_file_name("rw-voice.exe"))
        .arg("--motion")
        .arg(weights.with_file_name("rw-motion.exe"))
        .arg("--weights")
        .arg(weights)
        .arg("--anchor")
        .arg(weights.join("anchor"))
        .output()?;
    let events = std::str::from_utf8(&out.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<Vec<Value>, _>>()?;
    let last = events.last().context("no film events")?;
    if policy == "stop" {
        ensure!(
            out.status.success() && last["status"] == "awaiting_review",
            "{last}"
        );
        ensure!(!events.iter().any(|e| e["phase"] == "fingerprint"));
    } else {
        ensure!(
            !out.status.success()
                && last["message"] == "fixture_stop: Verified model revision and file pins",
            "{last}"
        );
    }
    Ok(events)
}
fn fingerprint(events: &[Value], reused: bool) -> Result<&Value> {
    let done = events
        .iter()
        .position(|e| {
            e["stage"] == "script" && e["done"] == 1 && e["total"] == 1 && e["reused"] == reused
        })
        .context("script completion missing")?;
    let start = events
        .iter()
        .position(|e| e["phase"] == "fingerprint")
        .context("hash start missing")?;
    let end = events
        .iter()
        .position(|e| e["phase"] == "model_fingerprinted")
        .context("hash result missing")?;
    ensure!(done < start && start < end, "progress out of order");
    Ok(&events[end])
}

fn main() -> Result<()> {
    match env::args().nth(1).as_deref() {
        Some(film_protocol::QUERY) => {
            let exe = env::current_exe()?;
            let role = exe
                .file_stem()
                .and_then(|name| name.to_str())
                .context("invalid fixture executable")?;
            ensure!(
                matches!(role, "rw-motion" | "rw-voice"),
                "unknown fixture sidecar"
            );
            println!("{}", film_protocol::declaration(role));
            return Ok(());
        }
        Some("stage") if env::var_os("RW_FIXTURE_PROVIDER_LIMIT").is_some() => {
            return provider_limit::writer();
        }
        Some("stage") => return writer(),
        Some("--provider-limit") => return provider_limit::verify(),
        Some("film") => {
            if let Err(error) = voice() {
                println!(
                    "{}",
                    json!({"ok":false,"code":"fixture_error","message":error.to_string()})
                );
            }
            return Ok(());
        }
        _ => {}
    }
    provider_limit::verify()?;
    let scratch = tempfile::tempdir()?;
    for name in ["rw-voice.exe", "rw-motion.exe"] {
        fs::copy(env::current_exe()?, scratch.path().join(name))?;
    }
    let weights = scratch.path().join("weights");
    fs::create_dir(&weights)?;
    let model = weights.join("model.safetensors");
    let n = 256 * 1024;
    fs::write(&model, vec![3u8; n])?;
    fs::write(weights.join("tokenizer.json"), "{}")?;
    fs::write(weights.join("anchor"), "fixture")?;
    let a = scratch.path().join("Film A");
    let b = scratch.path().join("Film B");
    for dir in [&a, &b] {
        fs::create_dir(dir)?;
        fs::write(dir.join("brief.md"), "Check the weights.")?;
    }
    let review = make(&a, &weights, "stop")?;
    ensure!(
        review
            .iter()
            .any(|e| e["stage"] == "script" && e["done"] == 1 && e["reused"] == false)
    );
    let first = make(&a, &weights, "skip")?;
    let second = make(&b, &weights, "skip")?;
    let cold = fingerprint(&first, true)?;
    let warm = fingerprint(&second, false)?;
    let available = cold["model_cache"] == "miss";
    let warm_bytes = if available { 0 } else { n };
    ensure!(cold["model_bytes_hashed"] == n && warm["model_bytes_hashed"] == warm_bytes);
    ensure!(warm["model_sha256"] == cold["model_sha256"]);
    let modified = fs::metadata(&model)?.modified()?;
    let mut f = File::options().write(true).open(&model)?;
    f.seek(SeekFrom::Start(100_000))?;
    f.write_all(&[4])?;
    drop(f);
    File::options()
        .write(true)
        .open(&model)?
        .set_modified(modified)?;
    ensure!(
        fs::metadata(&model)?.modified()? == modified && fs::metadata(&model)?.len() == n as u64
    );
    let third = make(&b, &weights, "skip")?;
    let changed = fingerprint(&third, true)?;
    ensure!(changed["model_bytes_hashed"] == n && changed["model_sha256"] != cold["model_sha256"]);
    println!(
        "Fresh/reused script completion, review stop, ordered hashing and child revision/pins passed."
    );
    println!("First: {cold}\nOther film: {warm}\nChanged bytes, restored write time: {changed}");
    Ok(())
}
