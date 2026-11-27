#[path = "../../film-protocol.rs"]
mod film_protocol;

#[path = "../../bundled-voice.rs"]
mod bundled_voice;
use crate::{
    Make, Review, child, join,
    project::{self, Project, digest, file_hash, project_hash, read},
};
use anyhow::{Context, Result, ensure};
use rw_core::fingerprint::{Cache, Fingerprint, ModelPaths};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Instant,
};

pub(super) fn program(path: Option<&Path>, name: &str) -> Result<PathBuf> {
    let path = match path {
        Some(path) => path.to_owned(),
        None => std::env::current_exe()?.with_file_name(format!("{name}.exe")),
    };
    ensure!(
        path.is_file(),
        "missing {name} executable at {}",
        path.display()
    );
    let has_exe_suffix = |p: &Path| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    };
    let resolved = path.canonicalize()?;
    ensure!(
        has_exe_suffix(&path) && has_exe_suffix(&resolved),
        "{name} must be a native Windows .exe"
    );
    let mut file = fs::File::open(&resolved)?;
    let mut dos = [0; 64];
    ensure!(
        file.read_exact(&mut dos).is_ok() && &dos[..2] == b"MZ",
        "{name} has no executable header"
    );
    let pe_offset = u32::from_le_bytes(dos[60..64].try_into()?);
    file.seek(SeekFrom::Start(pe_offset.into()))?;
    let mut pe = [0; 24];
    ensure!(
        file.read_exact(&mut pe).is_ok() && &pe[..4] == b"PE\0\0",
        "{name} is not a Windows executable"
    );
    let flags = u16::from_le_bytes([pe[22], pe[23]]);
    ensure!(
        flags & 0x0002 != 0 && flags & 0x2000 == 0,
        "{name} must be an executable image"
    );
    Ok(resolved)
}
/// Hold the admitted executable against replacement until the workflow returns.
fn admit(path: Option<&Path>, name: &str) -> Result<(PathBuf, fs::File, Value)> {
    let path = program(path, name)?;
    let pin = rw_core::dirs::pin_sidecar(&path, name)?;
    let report = child::stage(&path, [film_protocol::QUERY], name)
        .with_context(|| format!("outdated or incompatible {name} at {}: install the matching sidecar for film protocol {}", path.display(), film_protocol::FILM_PROTOCOL))?;
    let expected = film_protocol::declaration(name);
    ensure!(
        report["sidecar"] == expected["sidecar"]
            && report["film_protocol"] == expected["film_protocol"],
        "incompatible {name} at {}: expected film protocol {} for {name}, received {report}",
        path.display(),
        film_protocol::FILM_PROTOCOL
    );
    Ok((path, pin, report))
}

fn file(p: Option<&Path>, flag: &str) -> Result<PathBuf> {
    p.with_context(|| format!("{flag} is required for narration"))?
        .canonicalize()
        .with_context(|| format!("invalid {flag} path"))
}

struct VoiceModel {
    hashes: BTreeMap<&'static str, String>,
    _files: Vec<fs::File>,
    _paths: ModelPaths,
}

fn pin_voice_model(
    cache: &Cache,
    weights: &Path,
    mut on_weights: impl FnMut(&Fingerprint) -> Result<()>,
) -> Result<VoiceModel> {
    let mut model = VoiceModel {
        hashes: BTreeMap::new(),
        _files: Vec::new(),
        _paths: ModelPaths::default(),
    };
    for name in ["model.safetensors", "tokenizer.json", "config.json"] {
        let path = weights.join(name);
        if name == "config.json" && !path.try_exists()? {
            continue;
        }
        model._paths.hold(&path)?;
        let fp = cache.fingerprint(&path)?;
        if name == "model.safetensors" {
            on_weights(&fp)?;
        }
        model.hashes.insert(name, fp.sha256);
        model._files.push(fp.file);
    }
    Ok(model)
}

pub(super) fn generate_line_take(
    args: &crate::LineTake,
    scratch: &Path,
    take: rw_core::TakeSynthesis<'_>,
) -> Result<()> {
    let identity = take.identity;
    let narrator = &identity["narrator"];
    let (voice, _pin, _) = admit(args.voice.as_deref(), "rw-voice")?;
    let weights = file(Some(&args.weights), "--weights")?;
    let model = pin_voice_model(&Cache::open(), &weights, |_| Ok(()))?;
    ensure!(
        model.hashes["model.safetensors"].eq_ignore_ascii_case(take.weights_sha256),
        "model weights changed since this line was voiced"
    );
    let anchor = bundled_voice::select(args.anchor.as_deref())?;
    let chunks = identity["prepared"]
        .as_array()
        .context("missing prepared chunks")?
        .len();
    let retries = narrator["settings"]["retries"]
        .as_u64()
        .context("missing narrator retry count")?;
    ensure!(
        retries
            .checked_mul(1000)
            .and_then(|r| r.checked_add(chunks.saturating_sub(1) as u64))
            .and_then(|offset| args.seed.checked_add(offset))
            .is_some(),
        "take seed overflows the narrator's per-chunk retry seeds"
    );
    let text = scratch.join("sentence.txt");
    fs::write(
        &text,
        identity["text"]
            .as_str()
            .context("missing spoken sentence")?,
    )?;
    let mut cmd = child::hidden(&voice);
    cmd.arg("take")
        .arg("--weights")
        .arg(weights)
        .arg("--anchor")
        .arg(&anchor.path)
        .arg("--text-file")
        .arg(text)
        .arg("--seed")
        .arg(args.seed.to_string())
        .arg("--revision")
        .arg(take.weights_sha256)
        .arg("--threads")
        .arg(take.threads.to_string())
        .arg("--out-dir")
        .arg(scratch);
    if narrator["backend"] == "cpu-candle-f32" {
        cmd.arg("--candle");
    }
    let output = cmd.output().context("start narrator for one line")?;
    ensure!(
        output.status.success(),
        "narrator take failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(())
}
fn seconds(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 1000.).round() / 1000.
}
fn stage_summary(skipped: bool, t: Instant, report: Value) -> Value {
    json!({"skipped":skipped,"seconds":seconds(t),"report":report})
}
fn progress(event: Value) -> Result<()> {
    child::progress(&event)
}

fn review_gate(
    p: &mut Project,
    stage: &str,
    next: &str,
    summary: &BTreeMap<String, Value>,
) -> Result<Option<Value>> {
    present_gate(rw_core::review::checkpoint(p,stage)?,next,summary)
}

fn present_gate(notice:Option<Value>,next:&str,summary:&BTreeMap<String,Value>)->Result<Option<Value>> {
    let Some(mut notice) = notice else {
        return Ok(None);
    };
    notice["next_stage"] = json!(next);
    if notice["status"] == "awaiting_review" {
        notice["stages"] = json!(summary);
        return Ok(Some(notice));
    }
    progress(notice)?;
    Ok(None)
}
fn voice_outputs(dir: &Path, ids: &[String]) -> Result<(String, BTreeMap<String, String>)> {
    let mut wavs = BTreeMap::new();
    for id in ids {
        wavs.insert(
            id.clone(),
            project_hash(&dir.join("voice/scenes").join(format!("{id}.wav")))?,
        );
    }
    Ok((
        digest(&json!([
            project_hash(&dir.join("voice/timeline.json"))?,
            wavs
        ]))?,
        wavs,
    ))
}

fn synthesize_spoken(
    p: &mut Project,
    args: &Make,
    script: &Value,
    ids: &[String],
    narration: &rw_core::review::NarrationInputs,
    cache: &Cache,
    mixed: bool,
    composed: bool,
) -> Result<(BTreeMap<String, String>, Value)> {
    let vt = Instant::now();
    let scenes = script["scenes"]
        .as_array()
        .context("Missing spoken scenes.")?;
    let (voice, _voice_pin, voice_protocol) = admit(args.voice.as_deref(), "rw-voice")?;
    ensure!(
        narration.is_default() || voice_protocol["narration_plan"] == 1,
        "The selected narrator does not support this film's pronunciation and take choices."
    );
    let narrations: Vec<_> = scenes
        .iter()
        .map(|s| json!([s["id"], s["narration"]]))
        .collect();
    let n: usize = scenes
        .iter()
        .map(|s| s["narration"].as_array().unwrap().len())
        .sum();
    let weights = file(args.weights.as_deref(), "--weights")?;
    let anchor_pin = bundled_voice::select(args.anchor.as_deref())?;
    let anchor = file(Some(&anchor_pin.path), "--anchor")?;
    progress(json!({"stage":"voice","phase":"fingerprint","done":0,"total":n}))?;
    let model = pin_voice_model(&cache, &weights, |fp| {
        progress(
            json!({"stage":"voice","phase":"model_fingerprinted","done":0,"total":n,
        "model_cache":fp.cache,"model_bytes_hashed":fp.bytes_hashed,"model_sha256":fp.sha256}),
        )
    })?;
    let mut voice_hash = digest(&json!([
        "voice-v1",
        narrations,
        model.hashes,
        file_hash(&anchor)?,
        cache.fingerprint(&voice)?.sha256,
        args.takes
    ]))?;
    if composed {
        voice_hash = digest(&json!([
            "composition-narration-v2",
            voice_hash,
            scenes
                .iter()
                .map(|s| &s["sentence_ids"])
                .collect::<Vec<_>>()
        ]))?;
    }
    if !narration.is_default() {
        voice_hash = digest(&json!([voice_hash, narration.sha256]))?;
    }
    let same_settings = p.state.voice_settings_sha256.as_ref().map_or_else(
        || narration.is_default(),
        |prior| prior == &narration.sha256,
    );
    let existing_voice = voice_outputs(&p.dir, ids).ok();
    let skip_voice = same_settings
        && existing_voice
            .as_ref()
            .is_some_and(|(h, _)| p.matches("voice", &voice_hash, h));
    let (wavs, voice_report) = if skip_voice {
        (
            existing_voice.unwrap().1,
            json!({"takes_voiced":0,"sentences_skipped":n}),
        )
    } else {
        p.mark("voice", "running", &voice_hash)?;
        progress(json!({"stage":"voice","done":0,"total":n}))?;
        let projected = if mixed {
            Some(rw_core::production::SpokenProject::open(p, script)?)
        } else {
            None
        };
        let folder = projected.as_ref().map(|v| v.path()).unwrap_or(&p.dir);
        let mut vo: Vec<OsString> = vec![
            "film".into(),
            "--project".into(),
            folder.as_os_str().into(),
            "--weights".into(),
            weights.into(),
            // The narrator's own fast fingerprint samples tensor data. Include
            // the full digest in every take's identity, including cached takes.
            "--revision".into(),
            model.hashes["model.safetensors"].as_str().into(),
            "--anchor".into(),
            anchor.into(),
            "--takes".into(),
            args.takes.to_string().into(),
        ];
        let plan = if narration.is_default() {
            None
        } else {
            Some(crate::narration_plan::prepare(script, narration)?)
        };
        if let Some(plan) = &plan {
            vo.extend([
                OsString::from("--narration-plan"),
                plan.path.as_os_str().to_owned(),
            ]);
        }
        let mut r = child::stage(&voice, vo, "voice")?;
        if composed {
            r["narrated_script_sha256"] = json!(rw_core::review::narrated_script_sha256(script)?);
        }
        if let Some(projected) = projected {
            projected.publish(ids)?;
        }
        let (outputs, wavs) = voice_outputs(&p.dir, ids)?;
        p.state.voice_settings_sha256 = Some(narration.sha256.clone());
        p.complete("voice", voice_hash, outputs, seconds(vt), r.clone())?;
        (wavs, r)
    };
    drop(model);
    Ok((wavs, stage_summary(skip_voice, vt, voice_report)))
}

pub fn make(p: &mut Project, args: &Make, finished: Option<Value>, mut writer_admitted: impl FnMut()) -> Result<Value> {
    let started = Instant::now();
    if let Some(report) = &finished {
        if report["status"] == "draft_ready" {
            rw_core::assets::check_retry_sources(p).map_err(rw_agents::film::handoff_check_error)?;
        }
        if let Some(pending) = &p.state.pending_draft {
            ensure!(pending["report"] == *report, rw_agents::film::StaleWriterHandoff);
            return rw_core::draft::review(p).map_err(rw_agents::film::handoff_check_error);
        }
    }
    if p.state.pending_draft.is_some() {
        match rw_core::draft::review(p) {
            Ok(review) => {
                let policy = args.review_script.map(Review::name).or_else(|| {
                    p.state
                        .settings
                        .get("script_review")?
                        .get("value")?
                        .as_str()
                });
                if policy == Some("stop") {
                    return Ok(review);
                }
                if policy == Some("notify") {
                    progress(review.clone())?;
                }
                rw_core::draft::approve(
                    p,
                    review["draft_revision"]
                        .as_str()
                        .context("Missing draft identity.")?,
                )?;
            }
            Err(error) if error.is::<rw_core::draft::InputsChanged>() => {
                // A changed brief, design or asset requires a newly bound proposal.
                p.state.pending_draft = None;
                if let Some(stage) = p.state.stages.get_mut("script") {
                    stage.status = "stale".into();
                }
                p.save()?;
            }
            Err(error) => return Err(error.context("Could not read the saved draft for review")),
        }
    }
    let outputs = if args.resume_request.is_some() || finished.is_some() {
        rw_core::dirs::Outputs::check_for_retry(p)?;
        None
    } else {
        Some(p.outputs()?)
    };
    let mut summary = BTreeMap::<String, Value>::new();
    let mut review_changed = false;
    for (stage, option) in [
        ("script", args.review_script),
        ("storyboard", args.review_storyboard),
        ("voice", args.review_voice),
        ("music", args.review_music),
        ("cut", args.review_cut),
    ] {
        if let Some(choice) = option {
            let key = format!("{stage}_review");
            if finished.is_some() {
                review_changed |= p.state.settings.get(&key).and_then(|v| v["value"].as_str()) != Some(choice.name());
            } else {
                p.state.settings.insert(key, json!({"value":choice.name(),"source":"user","pinned":true}));
            }
        }
    }
    let policy = if review_changed {
        // Window preferences changed while the writer waited. Leave its
        // bound settings alone and present the exact result for review.
        "stop".to_owned()
    } else {
        p.state
            .settings
            .entry("script_review".into())
            .or_insert_with(
                || json!({"value":Review::Notify.name(),"source":"auto","pinned":false}),
            )["value"]
            .as_str()
            .context("invalid script review policy")?
            .to_owned()
    };
    ensure!(
        matches!(policy.as_str(), "stop" | "notify" | "skip"),
        "unsupported script review policy"
    );
    let script_file = p.dir.join("script.json");
    let dir = p.dir.clone();
    let args_project = dir.as_os_str();
    let script_time = Instant::now();
    let brief = project_hash(&dir.join("brief.md"))?;
    let existing = p.state.stages.get("script");
    // Existing films bind their last approval to the completed script stage input.
    let approval_brief = p.state.approved_brief.as_deref().or_else(|| {
        existing
            .filter(|s| matches!(s.status.as_str(), "done" | "awaiting_review"))
            .map(|s| s.inputs.as_str())
    });
    let same_approved_brief = approval_brief == Some(brief.as_str());
    if !same_approved_brief {
        p.state.approved_script = None;
        p.state.approved_brief = None;
    }
    let continuing = finished.is_some();
    let reuse_script = !continuing && args.resume_request.is_none() && script_file.is_file()
        && existing.is_some_and(|s| {
            s.inputs == brief && matches!(s.status.as_str(), "done" | "awaiting_review")
        });
    let mut report = 'writer: {
        if let Some(report) = finished {
            break 'writer report;
        }
        if reuse_script {
            break 'writer existing.unwrap().report.clone();
        }
        let provider = match args.provider {
            Some(selected) => selected.name().to_owned(),
            None => rw_agents::film::retry_provider(&dir)?.unwrap_or_else(|| "claude".into()),
        };
        let mut writer_args: Vec<OsString> = vec![
            "stage".into(),
            "script".into(),
            "--project".into(),
            args_project.into(),
            "--provider".into(),
            provider.clone().into(),
        ];
        for (name, value) in [
            ("--resume-request", &args.resume_request),
            ("--model", &args.model),
            ("--effort", &args.effort),
            ("--behavior", &args.behavior),
        ] {
            if let Some(value) = value {
                writer_args.push(name.into());
                writer_args.push(value.into());
            }
        }
        for path in &args.attach {
            writer_args.push("--attach".into());
            writer_args.push(path.into());
        }
        if let Some(seconds) = args.script_timeout_seconds {
            writer_args.push("--script-timeout-seconds".into());
            writer_args.push(seconds.to_string().into());
        }
        let paused = existing.filter(|s| {
            matches!(
                s.status.as_str(),
                "awaiting_user" | "needs_sign_in" | "provider_limit"
            )
        });
        let first_draft = !script_file.try_exists()?;
        let composing = first_draft || p.script()?["version"] == 2;
        if composing {
            if args.resume_request.is_some() {
                rw_core::assets::check_retry_sources(p)?;
            } else {
                let installed = std::env::current_exe()?.with_file_name("ffmpeg.exe");
                let decoder = args
                    .ffmpeg
                    .as_deref()
                    .or_else(|| installed.is_file().then_some(installed.as_path()));
                let decoder = decoder
                    .map(|path| program(Some(path), "ffmpeg"))
                    .transpose()?;
                rw_core::assets::index(p, decoder.as_deref())?;
            }
            let base = rw_core::draft::base_revision(p)?;
            if args.resume_request.is_none() && first_draft
                && let Some(stage) = paused.filter(|s| s.inputs == brief)
                && let Some(receipt) = rw_agents::film::switched_first_draft(
                    &dir,
                    &provider,
                    &stage.report,
                    &base,
                    args.library.as_deref(),
                )?
            {
                break 'writer receipt;
            }
            writer_args.extend(["--composition-base".into(), base.into()]);
            if let Some(library) = &args.library {
                writer_args.extend(["--library".into(), library.as_os_str().to_owned()]);
            }
        }
        // Keep the paused request and its receipt until the writer admits the resume.
        if args.resume_request.is_none() && paused.is_none() {
            p.mark("script", "running", &brief)?;
        }
        let agents = program(args.agents.as_deref(), "rw-agents")?;
        if args.resume_request.is_none() {
            progress(
                json!({"stage":"script","done":0,"total":1,"provider":provider,"will_run_session":true}),
            )?;
        }
        p.delegate_writer(|p| {
            child::stage_with_events(&agents, writer_args, "script", |event| {
                // Persist the bound request once so other readers can identify
                // and stop it. Periodic elapsed-time reports only need stdout.
                let started = event["stage"] == "script" && event["status"] == "running"
                    && event["request_id"].is_string();
                if started && let Some(id) = args.resume_request.as_deref() {
                    ensure!(event["request_id"] == id, rw_agents::film::StaleWriterRequest);
                    writer_admitted();
                }
                if started || event["event"] == "NeedsAnswer" || event["event"] == "answer_received" {
                    let stage = p.state.stages.entry("script".into()).or_default();
                    stage.inputs = brief.clone();
                    stage.status = if event["event"] == "NeedsAnswer" {
                        "awaiting_user"
                    } else {
                        "running"
                    }
                    .into();
                    stage.report = event.clone();
                    p.save()?;
                }
                Ok(())
            })
        })?
    };
    if let Some(id) = args.resume_request.as_deref() {
        ensure!(report["request_id"] == id, rw_agents::film::StaleWriterRequest);
        writer_admitted();
    }
    if !reuse_script && report["status"] == "draft_ready" {
        rw_core::draft::receive(p, &report).map_err(|error| {
            if continuing && !error.is::<rw_core::draft::UnsavedReview>() {
                rw_agents::film::handoff_check_error(error)
            } else {
                error
            }
        })?;
        let review = rw_core::draft::review(p)?;
        if policy == "stop" {
            return Ok(review);
        }
        if policy == "notify" {
            progress(review.clone())?;
        }
        rw_core::draft::approve(
            p,
            review["draft_revision"]
                .as_str()
                .context("Missing draft identity.")?,
        )?;
        report = p.state.stages["script"].report.clone();
    }
    if matches!(
        report["status"].as_str(),
        Some("awaiting_user" | "needs_sign_in" | "provider_limit" | "cancelled")
    ) {
        let stage = p
            .state
            .stages
            .get_mut("script")
            .context("missing script stage")?;
        stage.status = report["status"].as_str().unwrap().into();
        stage.report = report.clone();
        p.save()?;
        return Ok(report);
    }
    if continuing {
        writer_admitted();
    }
    let mut script = p.script()?;
    let format = rw_core::format::current(p)?;
    let size = format!("{}x{}", format.width, format.height);
    let composed = script["version"] == 2;
    rw_core::production::validate(p, &script)?;
    let approved_before_ids =
        same_approved_brief && p.state.approved_script.as_deref() == Some(&digest(&script)?);
    if project::assign_ids(&mut script)? {
        project::validate(&script)?;
        project::write(&script_file, &script)?;
    }
    let script_hash = digest(&script)?;
    if approved_before_ids {
        p.state.approved_script = Some(script_hash.clone());
        p.state.approved_brief = Some(brief.clone());
    }
    p.complete(
        "script",
        brief,
        script_hash.clone(),
        seconds(script_time),
        report.clone(),
    )?;
    summary.insert(
        "script".into(),
        stage_summary(reuse_script, script_time, report),
    );
    progress(json!({"stage":"script","done":1,"total":1,"reused":reuse_script}))?;
    if policy == "stop" && p.state.approved_script.as_deref() != Some(&script_hash) {
        p.state.stages.get_mut("script").unwrap().status = "awaiting_review".into();
        p.save()?;
        return Ok(
            json!({"ok":true,"status":"awaiting_review","stage":"script","next_stage":"voice",
            "message":"Approve the script to start narration.","stages":summary}),
        );
    }

    let picture = if composed {
        let (notice, picture) = rw_core::review::picture_for_render(p, &script, format.aspect_ratio)?;
        if let Some(waiting) = present_gate(notice, "voice", &summary)? {
            return Ok(waiting);
        }
        picture.verify()?;
        Some(picture)
    } else {
        if let Some(waiting) = review_gate(p, "storyboard", "voice", &summary)? {
            return Ok(waiting);
        }
        None
    };
    let narration = rw_core::review::NarrationInputs::for_script(p, &script)?;
    let (motion, _motion_pin, motion_protocol) = admit(args.motion.as_deref(), "rw-motion")?;
    ensure!(
        !composed || motion_protocol["composition"] == 2,
        "Install a renderer with support for composed films."
    );
    ensure!(
        !args.captions.burn() || motion_protocol["captions"] == 1,
        "the selected motion engine does not support burned-in captions; install the matching renderer"
    );
    let mut outputs = match outputs {
        Some(outputs) => outputs,
        None => p.outputs()?,
    };
    outputs.prepare_render()?;
    let scenes = script["scenes"].as_array().context("missing scenes")?;
    let ids: Vec<String> = scenes
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect();
    let spoken: Vec<_> = scenes
        .iter()
        .filter(|s| !composed || s["timing"]["kind"] == "narration")
        .collect();
    let spoken_ids = spoken
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let cache = Cache::open();
    let (wavs, voice_summary) = if spoken.is_empty() {
        let report =
            json!({"ok":true,"stage":"voice","status":"not_applicable","reason":"no_narration"});
        let stage = p.state.stages.entry("voice".into()).or_default();
        stage.status = "not_applicable".into();
        stage.inputs.clear();
        stage.outputs.clear();
        stage.report = report.clone();
        p.state.reviews.remove("voice");
        p.state.voice_settings_sha256 = None;
        p.save()?;
        (BTreeMap::new(), report)
    } else {
        let mixed = spoken.len() != scenes.len();
        synthesize_spoken(
            p,
            args,
            &json!({"title":script["title"],"scenes":spoken}),
            &spoken_ids,
            &narration,
            &cache,
            mixed,
            composed,
        )?
    };
    summary.insert("voice".into(), voice_summary);
    let timeline = if composed {
        rw_core::timeline::schedule(&dir, &script)?
    } else {
        read(&dir.join("voice/timeline.json"))?
    };
    if let Some(waiting) = review_gate(p,"voice","music",&summary)? {return Ok(waiting);}
    let (notice,soundtrack)=rw_core::review::soundtrack_for_render(p)?;
    if let Some(waiting)=present_gate(notice,"render",&summary)? {return Ok(waiting);}
    if args.captions != crate::Captions::Off {
        let report = rw_core::captions::generate(p, &narration, args.captions.export())?;
        summary.insert("captions".into(), report);
    } else if p.state.stages.remove("captions").is_some() {
        p.save()?;
    }
    let ffmpeg = program(args.ffmpeg.as_deref(), "ffmpeg")?;
    let _ffmpeg_pin = rw_core::dirs::pin_sidecar(&ffmpeg, "ffmpeg")?;
    let rt = Instant::now();
    let config = digest(&json!([
        "render-v1",
        size,
        60,
        args.device,
        cache.fingerprint(&motion)?.sha256,
        cache.fingerprint(&ffmpeg)?.sha256
    ]))?;
    let design = picture.as_ref().map(|p| p.design.as_str());
    let render_inputs = if composed {
        digest(&json!([config, script_hash, timeline, design]))?
    } else {
        digest(&json!([config, script_hash, timeline]))?
    };
    let config_changed = p
        .state
        .render_config
        .as_ref()
        .is_some_and(|old| old != &config);
    let previously_done = p
        .state
        .stages
        .get("render")
        .is_some_and(|s| s.status == "done");
    for id in &ids {
        let receipt = dir
            .join("render")
            .join(rw_core::scenes::receipt_name(id, composed));
        // Motion checks the actual video bytes. For a completed run also
        // compare the small receipt with the coordinator's previous commit.
        let changed = config_changed
            || (previously_done
                && p.state.scenes.get(id).is_some_and(|old| {
                    read(&receipt).is_ok_and(|rec| rec["output_sha256"] != old["video_sha256"])
                }));
        if changed && receipt.try_exists()? {
            fs::remove_file(receipt)?;
        }
    }
    p.state.render_config = Some(config);
    // Motion owns template and scene-local timing identities and commits a
    // receipt for each finished scene. Asking it to plan again after a kill
    // preserves finished scenes even if rw never wrote a final stage record.
    p.mark("render", "running", &render_inputs)?;
    let mut mo: Vec<OsString> = vec![
        "film".into(),
        "--project".into(),
        args_project.into(),
        "--size".into(),
        size.into(),
        "--fps".into(),
        "60".into(),
        "--device".into(),
        args.device.clone().into(),
        "--ffmpeg".into(),
        ffmpeg.as_os_str().into(),
    ];
    if args.captions.burn() {
        mo.push("--burn-captions".into());
    }
    if let Some(picture) = &picture {
        picture.verify()?;
        mo.push("--reviewed-design".into());
        mo.push(picture.design.as_str().into());
    }
    let helper = if composed && let Some(id) = &args.render_helper {
        Some(crate::helper::prepare(
            p,
            id,
            &motion,
            &ffmpeg,
            &mo,
            args.captions.burn(),
        )?)
    } else {
        None
    };
    if let Some(picture) = &picture {
        picture.verify()?;
    }
    let mut rendered = child::stage(&motion, mo, "render")?;
    if let Some(report) = helper {
        rendered["helper"] = report;
    }
    if let Some(picture) = &picture {
        picture.verify()?;
        ensure!(rendered["design_sha256"] == picture.design,
            "The local renderer did not confirm the reviewed picture. Make the film again.");
        rendered["burned_caption_sha256"] = if args.captions.burn() {
            json!(project_hash(&dir.join("out/captions.json"))?)
        } else {
            Value::Null
        };
    }
    let done = rendered["rendered"]
        .as_array()
        .context("missing rendered scenes")?;
    let mut videos = BTreeMap::new();
    // FFmpeg opens the scene paths later. Keep these same verified files in
    // place and read-only until it has finished reading all of them.
    let mut scene_files = Vec::with_capacity(ids.len());
    let mut states = BTreeMap::new();
    for scene in scenes {
        let id = scene["id"].as_str().unwrap();
        let path = dir.join("render").join(format!("{id}.mp4"));
        let (pin, video) = project::pin_hashed(&path)?;
        scene_files.push(pin);
        let rec = read(
            &dir.join("render")
                .join(rw_core::scenes::receipt_name(id, composed)),
        )?;
        ensure!(
            rec["output_sha256"].as_str() == Some(video.as_str()),
            "scene {id} video does not match its committed render receipt"
        );
        ensure!(
            rec["width"] == format.width && rec["height"] == format.height,
            "scene {id} render dimensions differ from the selected {} format",
            format.aspect_ratio
        );
        let mut sentences = BTreeMap::new();
        for (sid, line) in scene["sentence_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .zip(scene["narration"].as_array().into_iter().flatten())
        {
            sentences.insert(sid.as_str().unwrap(), digest(line)?);
        }
        states.insert(
            id.to_string(),
            json!({"sentences":sentences,"render_input":rec["input_hash"],
            "video_sha256":video,"voice_sha256":wavs.get(id),"frames":rec["frames"]}),
        );
        videos.insert(id.to_string(), video);
    }
    p.state.scenes = states;
    p.complete(
        "render",
        render_inputs,
        digest(&json!(videos))?,
        seconds(rt),
        rendered.clone(),
    )?;
    summary.insert(
        "render".into(),
        stage_summary(
            done.is_empty()
                && rendered["helper"]["completed"]
                    .as_array()
                    .is_none_or(Vec::is_empty),
            rt,
            rendered,
        ),
    );
    let jt = Instant::now();
    let mix = soundtrack.mix();
    let base_inputs = digest(&json!([
        "join-v4",
        soundtrack.revision,
        ids,
        wavs,
        videos,
        timeline,
        cache.fingerprint(&ffmpeg)?.sha256
    ]))?;
    let join_inputs = if mix.has_custom_mix() {
        digest(&json!(["join-music-v1", base_inputs, mix.identity]))?
    } else {
        base_inputs
    };
    let film = dir.join("out/film.mp4");
    let existing_film = if film.is_file() {
        Some(project_hash(&film)?)
    } else {
        None
    };
    let skip_join = existing_film
        .as_ref()
        .is_some_and(|h| p.matches("join", &join_inputs, h));
    let duration = if skip_join {
        if let Some(picture) = &picture {
            picture.verify_current(p)?;
        }
        p.state.stages["join"].report["duration"]
            .as_f64()
            .context("missing saved film duration")?
    } else {
        p.mark("join", "running", &join_inputs)?;
        progress(json!({"stage":"join","done":0,"total":1}))?;
        let duration = join::mux_checked(&dir, &ids, &ffmpeg, mix, || {
            if let Some(picture) = &picture {
                picture.verify_current(p)?;
            }
            Ok(())
        })?;
        ensure!(duration.is_finite() && duration > 0., "invalid film length");
        let mut join_report = json!({"duration":duration,"soundtrack_revision":soundtrack.revision, "aspect_ratio":format.aspect_ratio, "music":if mix.has_custom_mix() {Some(&mix.identity)} else {None}, "credits":mix.credits});
        if composed {
            join_report["schedule_sha256"] = json!(digest(&timeline)?);
        }
        p.complete(
            "join",
            join_inputs,
            project_hash(&film)?,
            seconds(jt),
            join_report,
        )?;
        duration
    };
    summary.insert(
        "join".into(),
        stage_summary(
            skip_join,
            jt,
            json!({"duration":duration,"aspect_ratio":format.aspect_ratio}),
        ),
    );
    if let Some(waiting) = review_gate(p, "cut", "done", &summary)? {
        return Ok(waiting);
    }
    Ok(
        json!({"ok":true,"status":"done","film":film,"aspect_ratio":format.aspect_ratio,"width":format.width,"height":format.height,"duration":duration,"seconds":seconds(started),"stages":summary}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_windows_executable_images_are_accepted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for name in ["fixture.cmd", "fixture.exe"] {
            let path = dir.path().join(name);
            fs::write(&path, b"inert fixture")?;
            assert!(program(Some(&path), "fixture").is_err());
        }
        let exe = std::env::current_exe()?;
        assert_eq!(program(Some(&exe), "test")?, exe.canonicalize()?);
        Ok(())
    }
}
