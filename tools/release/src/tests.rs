use super::*;

/// Text files among `files` (paths under `root`) that hold a control character: anything below a
/// space but tab, line feed and carriage return, or DEL. A stray one is a typo the eye can't see
/// (a "\b" in a path once became a backspace and stopped packaging on the build PC). A file is
/// binary, and left alone, if it has a NUL in its first 8000 bytes, as Git decides.
fn control_characters(root: &Path, files: &[String]) -> Result<String> {
    let mut text = 0;
    let mut found = Vec::new();
    for name in files {
        let bytes = fs::read(root.join(name)).with_context(|| name.clone())?;
        if bytes[..bytes.len().min(8000)].contains(&0) {
            continue;
        }
        text += 1;
        let bad = |b: &u8| (*b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || *b == 0x7f;
        if let Some(at) = bytes.iter().position(bad) {
            let line = 1 + bytes[..at].iter().filter(|b| **b == b'\n').count();
            found.push(format!("{name}:{line} (byte 0x{:02x})", bytes[at]));
        }
    }
    ensure!(
        found.is_empty(),
        "control characters in {}: {}",
        found.len(),
        found.join(", ")
    );
    Ok(format!("{text} text files, none"))
}

/// Every file this repository tracks, as it is in the working tree.
fn tracked() -> Result<(PathBuf, Vec<String>)> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = PathBuf::from(git(here, &["rev-parse", "--show-toplevel"])?);
    let names = git(&root, &["ls-files", "-z"])?;
    let names = names
        .split('\0')
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect();
    Ok((root, names))
}

#[test]
fn the_repository_holds_no_control_characters() -> Result<()> {
    let (root, names) = tracked()?;
    let found = control_characters(&root, &names)?;
    assert!(found.ends_with(" text files, none"), "{found}");
    Ok(())
}

#[test]
fn a_control_character_is_found_in_text_and_binary_files_are_left_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(
        root.join("package.ps1"),
        "$ErrorActionPreference = 'Stop'\r\n\t. \"$PSScriptRoot\u{8}uild-guard.ps1\"\r\n",
    )?;
    fs::write(
        root.join("clean.rs"),
        "fn main() {\n\tprintln!(\"\\x1b\");\n}\n",
    )?;
    fs::write(
        root.join("icon.png"),
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\x08\x1b",
    )?;
    let all = ["package.ps1", "clean.rs", "icon.png"].map(String::from);
    let err = control_characters(root, &all).unwrap_err().to_string();
    assert_eq!(err, "control characters in 1: package.ps1:2 (byte 0x08)");
    assert_eq!(control_characters(root, &all[1..])?, "1 text files, none");
    Ok(())
}

#[test]
fn snapshot_uses_committed_binary_bytes_even_with_export_ignore() -> Result<()> {
    let repository = tempfile::tempdir()?;
    let output = tempfile::tempdir()?;
    let dir = repository.path();
    git(dir, &["init", "-q"])?;
    let bytes = b"binary\0fixture\xff";
    fs::write(dir.join("artifact.bin"), bytes)?;
    fs::write(
        dir.join(".gitattributes"),
        "artifact.bin export-ignore -text\n",
    )?;
    git(dir, &["add", "--", ".gitattributes", "artifact.bin"])?;
    git(
        dir,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "fixture",
        ],
    )?;
    fs::write(dir.join("artifact.bin"), b"changed")?;
    fs::write(dir.join("untracked"), b"untracked")?;
    assert_eq!(
        snapshot(dir, &git(dir, &["rev-parse", "HEAD"])?, output.path())?,
        2
    );
    assert_eq!(fs::read(output.path().join("artifact.bin"))?, bytes);
    assert!(!output.path().join("untracked").exists());
    Ok(())
}

#[test]
fn model_and_executable_hosts_must_be_declared() {
    let mut m = json!({"permissions":{"domains":["models.example.org","download.blender.org"]},
        "models":[{"source":"https://models.example.org/x","remoteCode":false,"unsafeDeserialization":false}],
        "executableDownloads":[{"purpose":"Blender renderer","url":"https://download.blender.org/x"},
        {"purpose":"ffmpeg encoder","url":"https://media.example.org/x"}]});
    assert!(marketplace::components(&m).is_err());
    m["permissions"]["domains"]
        .as_array_mut()
        .unwrap()
        .push(json!("media.example.org"));
    assert!(marketplace::components(&m).is_ok());
    let optional = m["executableDownloads"].as_array_mut().unwrap().remove(0);
    assert!(marketplace::components(&m).is_ok());
    m["executableDownloads"] = json!([optional]);
    assert!(
        marketplace::components(&m)
            .unwrap_err()
            .to_string()
            .contains("ffmpeg")
    );
}
