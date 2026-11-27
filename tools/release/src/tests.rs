use super::*;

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
