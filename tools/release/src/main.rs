mod marketplace;
mod scans;
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    let name = cmd.get_program().to_owned();
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("launch {name:?}"))?;
    ensure!(
        output.status.success(),
        "{name:?} exited {} (diagnostic output suppressed)",
        output.status
    );
    Ok(output.stdout)
}

fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_reader(
        fs::File::open(path).with_context(|| path.display().to_string())?,
    )?)
}
fn write_json(path: &Path, data: &Value) -> Result<()> {
    let mut file = fs::File::create(path)?;
    serde_json::to_writer_pretty(&mut file, data)?;
    writeln!(file)?;
    Ok(())
}
fn hash_file(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(
        String::from_utf8(run(Command::new("git").current_dir(dir).args(args))?)?
            .trim()
            .into(),
    )
}
fn safe_name(s: &str) -> Result<&str> {
    ensure!(
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
        "unsafe filename or tag"
    );
    Ok(s)
}

#[derive(Default)]
struct Checks(Vec<Value>);
impl Checks {
    fn add(&mut self, label: &str, outcome: Result<String>) -> bool {
        let (ok, detail) = match outcome {
            Ok(detail) => (true, detail),
            Err(e) => (false, format!("{e:#}")),
        };
        let status = if ok { "PASS" } else { "FAIL" };
        println!("{status} {label} - {detail}");
        self.0
            .push(json!({"check":label,"status":status,"detail":detail}));
        ok
    }
}

// Materialize exactly the committed blobs. Worktree files, Git filters,
// export-ignore attributes and untracked configuration cannot change scan scope.
fn snapshot(repo: &Path, head: &str, dest: &Path) -> Result<usize> {
    use std::io::{BufRead, BufReader};
    let raw = run(Command::new("git")
        .current_dir(repo)
        .args(["ls-tree", "-rz", head]))?;
    let mut child = Command::new("git")
        .current_dir(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut send = child.stdin.take().context("git stdin")?;
    let mut receive = BufReader::new(child.stdout.take().context("git stdout")?);
    let mut count = 0;
    let result: Result<()> = (|| {
        for entry in raw.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let (meta, name) = std::str::from_utf8(entry)?
                .split_once('\t')
                .context("git tree entry")?;
            let fields: Vec<_> = meta.split(' ').collect();
            ensure!(
                fields.len() == 3
                    && matches!(fields[0], "100644" | "100755")
                    && fields[1] == "blob",
                "unsupported git entry {name}"
            );
            ensure!(
                name.split('/').all(|part| !part.is_empty()
                    && part != "."
                    && part != ".."
                    && !part.contains(['\\', ':'])),
                "invalid Git path"
            );
            writeln!(send, "{}", fields[2])?;
            send.flush()?;
            let mut line = String::new();
            receive.read_line(&mut line)?;
            let info: Vec<_> = line.split_whitespace().collect();
            ensure!(
                info.len() == 3 && info[0] == fields[2] && info[1] == "blob",
                "invalid git blob"
            );
            let size = info[2].parse::<u64>()?;
            let path = dest.join(name);
            fs::create_dir_all(path.parent().context("parent")?)?;
            let mut file = fs::File::create_new(path)?;
            ensure!(
                io::copy(&mut receive.by_ref().take(size), &mut file)? == size,
                "short git blob"
            );
            let mut newline = [0];
            receive.read_exact(&mut newline)?;
            ensure!(newline == [b'\n'], "invalid git terminator");
            count += 1;
        }
        Ok(())
    })();
    drop(send);
    drop(receive);
    let status = child.wait()?;
    result?;
    ensure!(status.success(), "git cat-file failed");
    Ok(count)
}

// Marketplace admission checks this dry run does not perform. A local pass is never admission-equivalent.
const NOT_COVERED: [&str; 2] = [
    "Malware scanning (ClamAV) is NOT covered locally: the Marketplace runs it on the installer and its contents and this dry run does not, so a local pass is not an admission-equivalent result.",
    "The Marketplace and this dry run scan neither first-launch downloads (narrator and ffmpeg) nor the optional Blender download.",
];

/// Assemble the publication files from the verified installer, the package's
/// distribution notices/SBOM/notes, and the manifest with the real GitHub IDs.
fn final_assets(out: &Path, installer: &Path, expected: &str, notes: &Path) -> Result<()> {
    ensure!(notes.file_name().and_then(|n| n.to_str()) == Some("RELEASE-NOTES.md"), "expected the package's RELEASE-NOTES.md");
    let package = notes.parent().context("release notes folder missing")?;
    let original = fs::read_to_string(package.join("SHA256SUMS")).context("read the original package checksums")?;
    let staging = tempfile::tempdir_in(out)?;
    let mut sums = String::new();
    for (name, source) in [
        ("deloresai.manifest.json", out.join("deloresai.manifest.json")),
        ("payload.cdx.json", package.join("payload.cdx.json")),
        ("THIRD-PARTY-NOTICES.txt", package.join("THIRD-PARTY-NOTICES.txt")),
        ("RELEASE-NOTES.md", notes.to_owned()),
        (expected, installer.to_owned()),
    ] {
        let dest = staging.path().join(name);
        fs::copy(&source, &dest).with_context(|| format!("copy release file {name}"))?;
        let row = format!("{}  {name}", hash_file(&dest)?);
        if name != "deloresai.manifest.json" {
            let mut matching = original.lines().filter(|line| line.split_once("  ").is_some_and(|(_, file)| file == name));
            ensure!(matching.next() == Some(row.as_str()) && matching.next().is_none(),
                "{name} differs from the original package checksums");
        }
        sums.push_str(&row);
        sums.push('\n');
    }
    fs::write(staging.path().join("SHA256SUMS"), sums)?;
    fs::rename(staging.path(), out.join("release"))?;
    Ok(())
}

fn dry_run() -> Result<bool> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    ensure!(
        (4..=6).contains(&args.len()) && args[0] == "dry-run",
        "usage: rw-release dry-run REPO MARKETPLACE_CHECKOUT NEW_OUTPUT_DIR [LOCAL_NSIS_INSTALLER [PACKAGE_RELEASE-NOTES.md]]"
    );
    let repo = PathBuf::from(&args[1]).canonicalize()?;
    let market = PathBuf::from(&args[2]).canonicalize()?;
    let out = PathBuf::from(&args[3]);
    let installer = args
        .get(4)
        .map(PathBuf::from)
        .map(fs::canonicalize)
        .transpose()?;
    let head = git(&repo, &["rev-parse", "HEAD"])?;
    let temp = tempfile::tempdir()?;
    let source = temp.path().join("source");
    fs::create_dir(&source)?;
    fs::create_dir(&out).context("output directory must be new, with an existing parent")?;
    let mut checks = Checks::default();
    let n = snapshot(&repo, &head, &source)?;
    let config = read_json(&source.join("tools/release/release-input.json"))?;
    println!("source {head} ({n} committed files)");
    let trusted = checks.add(
        "Marketplace tooling",
        marketplace::trusted_checkout(&market),
    );
    let expected = safe_name(config["installer"].as_str().context("installer name")?)?;
    let mut manifest = config["manifest"].clone();
    let asset = marketplace::identity(&config, &head, expected, &mut manifest, &mut checks);
    let manifest_path = out.join("deloresai.manifest.json");
    write_json(&manifest_path, &manifest)?;
    checks.add(
        "Marketplace runtime contract",
        if trusted {
            marketplace::validate(&market, &manifest_path)
        } else {
            Err(anyhow!("trusted runtime unavailable"))
        },
    );
    checks.add("component declarations", marketplace::components(&manifest));
    let installer_hash = installer.as_ref().map(|p| hash_file(p)).transpose()?;
    checks.add(
        "GitHub installer bytes",
        (|| {
            let received = installer_hash
                .as_ref()
                .context("local NSIS installer absent")?;
            let path = installer.as_ref().unwrap();
            ensure!(
                path.file_name().and_then(|p| p.to_str()) == Some(expected),
                "wrong installer filename"
            );
            let asset = asset.as_ref().context("release asset absent")?;
            ensure!(
                asset["digest"].as_str() == Some(&format!("sha256:{received}"))
                    && asset["size"].as_u64() == Some(path.metadata()?.len()),
                "GitHub and local installer differ"
            );
            Ok(format!("{expected} SHA-256 {received}"))
        })(),
    );
    let mut notices = String::new();
    scans::inspect(
        scans::Inputs {
            market: &market,
            trusted,
            temp: temp.path(),
            source: &source,
            out: &out,
            installer: installer.as_deref(),
            config: &config,
        },
        &mut checks,
        &mut notices,
    )?;
    fs::write(out.join("THIRD-PARTY-NOTICES.txt"), notices)?;
    let mut sums = String::new();
    for name in [
        "deloresai.manifest.json",
        "payload.cdx.json",
        "THIRD-PARTY-NOTICES.txt",
    ] {
        sums.push_str(&format!("{}  {name}\n", hash_file(&out.join(name))?));
    }
    if let (Some(path), Some(hash)) = (&installer, installer_hash) {
        let name = safe_name(
            path.file_name()
                .and_then(|s| s.to_str())
                .context("installer filename")?,
        )?;
        sums.push_str(&format!("{hash}  {name}\n"));
    }
    fs::write(out.join("SHA256SUMS"), sums)?;
    let passed = checks.0.iter().all(|c| c["status"] == "PASS");
    println!("NOT COVERED LOCALLY: {}", NOT_COVERED.join(" "));
    write_json(
        &out.join("dry-run.json"),
        &json!({"sourceCommit":head,"scope":"local backend release preflight","passed":passed,"checks":checks.0,"notCovered":NOT_COVERED}),
    )?;
    if passed && let Some(notes) = args.get(5) {
        final_assets(&out, installer.as_deref().context("missing installer")?, expected, Path::new(notes))?;
        println!("Final GitHub release files: {}", out.join("release").display());
    }
    Ok(passed)
}

fn main() -> ExitCode {
    match dry_run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::from(2)
        }
    }
}
