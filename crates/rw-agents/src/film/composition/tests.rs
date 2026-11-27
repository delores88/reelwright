use super::*;

fn running(project: &Path, library: Option<PathBuf>) -> Result<Record> {
    let brief = "An opening card.";
    fs::write(project.join("brief.md"), brief)?;
    let record = Record {
        run: 91,
        provider: "codex".into(),
        stage: "script".into(),
        status: "running".into(),
        session_id: None,
        provider_limit: None,
        brief: brief.into(),
        base_script: Some(ScriptRevision::Missing),
        composition: Some(Composition::new(&"a".repeat(64), library)?),
        script_timeout_seconds: None,
        options: SessionOptions::default(),
        model: None,
        effort: None,
        attachments: vec![],
        questions: vec![],
        result: None,
    };
    binding::save(project, &record)?;
    record.save(project)?;
    Ok(record)
}

fn pending(project: &Path, library: Option<PathBuf>) -> Result<FilmDraft> {
    let record = running(project, library)?;
    let draft = FilmDraft {
        run: record.run,
        provider: record.provider.clone(),
        attempts: 1,
        tokens: Some(7),
        brief: record.brief.clone(),
        base_script: record.base_script.clone(),
        record: Some(record),
        script: json!({"aspect_ratio":"16:9","style":null,"brand":null,
            "script":{"version":2,"title":"Card","scenes":[{"id":"opening",
                "timing":{"kind":"silent","duration_ms":700},"layers":[{"kind":"text","id":"name","style":"title","text":"Daybreak"}]}]}}),
    };
    let record = draft.record.as_ref().unwrap();
    binding::seal_candidate(project, record, &candidate_hash(&draft, record)?)?;
    replace(&project.join(FILM_PENDING), &serde_json::to_vec(&draft)?)?;
    Ok(draft)
}

// Redirect writer consent and provider paths without racing parallel tests' environment.
fn run_in_isolation(test: &str) -> Result<bool> {
    const CHILD: &str = "RW_TEST_FINAL_VALIDATION_STOP";
    if std::env::var_os(CHILD).is_none() {
        let local = tempfile::tempdir()?;
        let child = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                &format!("film::composition::tests::{test}"),
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("LOCALAPPDATA", local.path())
            .env("RW_CODEX_EXE", local.path().join("no-provider.exe"))
            .env("RW_CLAUDE_EXE", local.path().join("no-provider.exe"))
            .status()?;
        ensure!(child.success(), "The isolated {test} fixture failed.");
        return Ok(true);
    }
    Ok(false)
}

#[test]
fn interrupted_switch_preserves_only_proven_ancestors() -> Result<()> {
    if run_in_isolation("interrupted_switch_preserves_only_proven_ancestors")? {
        return Ok(());
    }
    let film = tempfile::tempdir()?;
    let project = film.path();
    let mut first = running(project, None)?;
    let mut middle = binding::switch(project, &mut first, "claude")?;
    let grant = binding::path(project)?;
    let intent = grant.with_extension("switch");
    let session = project.join(questions::RECORD);
    let prior = fs::read(&session)?;

    // Allow reads but deny replacement of the portable session. The new grant
    // and switch intent must survive this real interruption between the writes.
    let pin = OpenOptions::new().read(true).share_mode(1).open(&session)?;
    assert!(binding::switch(project, &mut middle, "codex").is_err());
    let saved_intent = fs::read(&intent)?;
    let change: Value = serde_json::from_slice(&saved_intent)?;
    let installed: Value = serde_json::from_slice(&fs::read(&grant)?)?;
    assert_eq!(installed["run"], change["to"]);
    assert_eq!(installed["provider"], "codex");
    assert_eq!(fs::read(&session)?, prior);
    drop(pin);

    let recovered = binding::recover_switch(project)?.context("missing interrupted switch")?;
    let from = |r: &Record, p: &Record| binding::switched_from(project, r, p.run, &p.provider);
    assert!(from(&recovered, &first)? && from(&recovered, &middle)?);
    assert!(!binding::switched_from(
        project, &recovered, first.run, "claude"
    )?);
    assert!(binding::recover_switch(project)?.is_none());

    // Old completed switches have no durable ancestry. If an old host instead
    // left a switch intent, that specific immediate edge can still be recovered.
    let mut legacy: Value = serde_json::from_slice(&fs::read(&grant)?)?;
    assert!(
        legacy
            .as_object_mut()
            .unwrap()
            .remove("switch_chain")
            .is_some()
    );
    fs::write(&grant, serde_json::to_vec(&legacy)?)?;
    for run in [first.run, middle.run] {
        fs::remove_file(grant.with_extension(format!("{run}.switch-origin")))?;
    }
    assert!(!from(&recovered, &first)? && !from(&recovered, &middle)?);
    fs::write(&intent, saved_intent)?;
    let migrated = binding::recover_switch(project)?.context("missing legacy switch intent")?;
    assert!(from(&migrated, &middle)?);
    assert!(!from(&migrated, &first)?);
    Ok(())
}

#[test]
fn final_validation_stop_and_handoff_recovery() -> Result<()> {
    if run_in_isolation("final_validation_stop_and_handoff_recovery")? {
        return Ok(());
    }
    let validated = json!({"ok":true,"draft_revision":"b".repeat(64),"scene_count":1});
    for during_poll in [true, false] {
        let film = tempfile::tempdir()?;
        let project = film.path();
        let draft = pending(project, None)?;
        let saved = draft.record.as_ref().unwrap();
        let report =
            publish_with_validation(project, "codex", &draft, saved, |_, record, _, check| {
                check()?;
                binding::request_stop(project, record)?;
                if during_poll {
                    let error = check().expect_err("Final native validation must observe Stop");
                    return Err(error);
                }
                // Stop lands after the native validator's last poll.
                Ok(validated.clone())
            })?;
        assert_eq!(report["status"], "cancelled");
        assert_eq!(change_request(project, "91", None)?, report);
        assert!(!project.join("handoffs/draft-91.json").exists());
        assert!(!project.join("script.json").exists());
        assert!(!project.join(FILM_PENDING).exists());
    }

    let failed = tempfile::tempdir()?;
    let project = failed.path();
    let draft = pending(project, None)?;
    let record = draft.record.as_ref().unwrap();
    let error = publish_with_validation(project, "codex", &draft, record, |_, r, _, check| {
        binding::request_stop(project, r)?;
        Err(check().unwrap_err().context(session::UnconfirmedExit))
    })
    .unwrap_err();
    assert!(error.is::<session::UnconfirmedExit>());
    assert_eq!(Record::read(project)?.unwrap().status, "failed");
    assert!(change_request(project, "91", None).is_err());
    assert!(!binding::is_cancelled(project, record.run)?);
    assert!(!project.join("handoffs").exists());

    // A writer may die after accepting Stop, including after revoking its grant.
    for revoke in [false, true] {
        let film = tempfile::tempdir()?;
        let project = film.path();
        let mut draft = pending(project, None)?;
        let record = draft.record.as_mut().unwrap();
        binding::request_stop(project, record)?;
        if revoke {
            binding::cancel(project, record)?;
        }
        let receipt = stage_request(
            project,
            "codex",
            Clone::clone,
            &[],
            record.composition.clone(),
            None,
            None,
        )?;
        assert_eq!(receipt["status"], "cancelled");
        assert!(!project.join(FILM_PENDING).exists());
        assert!(!project.join("handoffs").exists());
    }

    // Recover the pre-barrier format after its handoff write and before completion.
    let prior = tempfile::tempdir()?;
    let project = prior.path();
    let draft = pending(project, None)?;
    let record = draft.record.as_ref().unwrap();
    fs::create_dir(project.join("handoffs"))?;
    fs::write(
        project.join("handoffs/draft-91.json"),
        document(&draft, record)?,
    )?;
    assert!(change_request(project, "91", None).is_err());
    // Before the durable barrier existed a Stop could race this visible handoff.
    fs::write(binding::stop_file(project, record.run)?, [])?;
    assert!(recover_cancellation(project)?.is_none());
    let old = publish_with_validation(project, "codex", &draft, record, |_, _, _, check| {
        check()?;
        Ok(validated.clone())
    })?;
    assert_eq!(old["status"], "draft_ready");

    // Crash after committing but before the first handoff write. Stop refuses, and
    // a restarted writer completes the same candidate and original native receipt.
    let film = tempfile::tempdir()?;
    let project = film.path();
    let draft = pending(project, None)?;
    let record = draft.record.as_ref().unwrap();
    let validated = binding::Publication {
        draft_revision: "b".repeat(64),
        scene_count: 1,
    };
    assert!(binding::begin_publication(
        project,
        record,
        &candidate_hash(&draft, record)?,
        &validated
    )?);
    assert!(change_request(project, "91", None).is_err());
    assert!(binding::request_stop(project, record).is_err());
    assert!(!binding::stop_file(project, record.run)?.exists());
    let receipt = stage_request(
        project,
        "codex",
        Clone::clone,
        &[],
        record.composition.clone(),
        None,
        None,
    )?;
    assert_eq!(receipt["status"], "draft_ready");
    assert_eq!(receipt["draft_revision"], validated.draft_revision);
    assert_eq!(receipt["scenes"], 1);
    assert!(project.join("handoffs/draft-91.json").exists());
    assert!(!project.join(FILM_PENDING).exists());
    assert_eq!(
        stage_request(
            project,
            "codex",
            Clone::clone,
            &[],
            record.composition.clone(),
            None,
            None,
        )?,
        receipt
    );
    Ok(())
}

#[test]
fn committed_handoff_waits_for_readable_inputs() -> Result<()> {
    if run_in_isolation("committed_handoff_waits_for_readable_inputs")? {
        return Ok(());
    }
    for changed in [None, Some("library"), Some("brief"), Some("script")] {
        let film = tempfile::tempdir()?;
        let project = film.path();
        let library = project.join("library");
        let offline = project.join("library-offline");
        fs::create_dir(&library)?;
        let draft = pending(project, Some(library.clone()))?;
        let record = draft.record.as_ref().unwrap();
        let validation = binding::Publication {
            draft_revision: "b".repeat(64),
            scene_count: 1,
        };
        let hash = candidate_hash(&draft, record)?;
        assert!(binding::begin_publication(
            project,
            record,
            &hash,
            &validation
        )?);
        let retry = || {
            stage_request(
                project,
                "codex",
                Clone::clone,
                &[],
                record.composition.clone(),
                None,
                None,
            )
        };
        let journal = project.join(FILM_PENDING);
        let original = fs::read(&journal)?;
        let archives = || -> Result<Vec<PathBuf>> {
            let mut files = vec![];
            for entry in fs::read_dir(project)? {
                let entry = entry?;
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".rw-film-script.conflict-")
                {
                    files.push(entry.path());
                }
            }
            Ok(files)
        };
        fs::rename(&library, &offline)?;
        assert!(retry().is_err());
        assert_eq!(Record::read(project)?.unwrap().status, "running");
        assert_eq!(fs::read(&journal)?, original);
        assert!(archives()?.is_empty());
        assert!(!project.join("handoffs/draft-91.json").exists());

        if changed == Some("library") {
            fs::create_dir(&library)?;
        } else {
            fs::rename(&offline, &library)?;
        }
        if changed == Some("brief") {
            fs::write(project.join("brief.md"), "A different film.")?;
        } else if changed == Some("script") {
            fs::write(project.join("script.json"), "{}")?;
        }
        if changed.is_some() {
            let error = retry().unwrap_err();
            assert!(error.to_string().contains("draft conflict:"), "{error:#}");
            assert_eq!(Record::read(project)?.unwrap().status, "conflict");
            let files = archives()?;
            assert_eq!(files.len(), 1);
            assert_eq!(fs::read(&files[0])?, original);
            assert!(!project.join("handoffs/draft-91.json").exists());
        } else {
            let unavailable = OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(project.join("brief.md"))?;
            assert!(retry().is_err());
            assert_eq!(fs::read(&journal)?, original);
            assert_eq!(Record::read(project)?.unwrap().status, "running");
            drop(unavailable);
            let receipt = retry()?;
            assert_eq!(receipt["status"], "draft_ready");
            assert_eq!(receipt["draft_revision"], validation.draft_revision);
            assert_eq!(receipt["draft_sha256"], hash);
            assert_eq!(
                fs::read(project.join("handoffs/draft-91.json"))?,
                document(&draft, record)?
            );
            assert_eq!(retry()?, receipt);
            assert!(archives()?.is_empty());
        }
        assert!(!journal.exists());
    }
    Ok(())
}
