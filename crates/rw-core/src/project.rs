use crate::dirs::{check_file_if_present, disk};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub fn digest(v: &Value) -> Result<String> {
    let mut canonical = v.clone();
    canonical.sort_all_objects();
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&canonical)?)))
}
pub fn file_hash(p: &Path) -> Result<String> {
    hash_reader(File::open(p).with_context(|| format!("open {}", p.display()))?)
}
pub fn project_hash(p: &Path) -> Result<String> {
    hash_reader(disk::project_snapshot(p)?)
}
pub fn pin_hashed(p: &Path) -> Result<(File, String)> {
    let pin = disk::project_regular(p, false, false, false)?;
    let hash = hash_reader(&pin)?;
    Ok((pin, hash))
}
pub(crate) fn hash_reader(mut reader: impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut reader, &mut hash)?;
    Ok(hex::encode(hash.finalize()))
}
pub fn read(p: &Path) -> Result<Value> {
    let mut text = String::new();
    disk::project_snapshot(p)?.read_to_string(&mut text)?;
    Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("parse {}", p.display()))?)
}
fn prepare_json(p: &Path, v: &impl Serialize) -> Result<tempfile::NamedTempFile> {
    let mut temp = tempfile::NamedTempFile::new_in(p.parent().context("parent missing")?)?;
    serde_json::to_writer_pretty(&mut temp, v)?;
    writeln!(temp)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}
pub fn write(p: &Path, v: &impl Serialize) -> Result<()> {
    prepare_json(p, v)?
        .persist(p)
        .with_context(|| format!("publish {}", p.display()))?;
    Ok(())
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Stage {
    pub status: String,
    pub inputs: String,
    pub outputs: String,
    pub seconds: f64,
    pub report: Value,
}
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct State {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub music_assets: BTreeMap<String, crate::music::Asset>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending_music_removal: Option<String>,
    pub stages: BTreeMap<String, Stage>,
    pub settings: BTreeMap<String, Value>,
    pub approved_script: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_brief: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub reviews: BTreeMap<String, crate::review::GateRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice_settings_sha256: Option<String>,
    pub render_config: Option<String>,
    pub scenes: BTreeMap<String, Value>,
    pub history: Vec<Value>,
    pub(crate) pending_edit: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_draft: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) edit_stacks: Option<crate::history::Stacks>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) edit_receipts: BTreeMap<String, crate::history::Receipt>,
    #[serde(flatten)]
    pub(crate) other: BTreeMap<String, Value>,
}
pub struct Project {
    pub dir: PathBuf,
    pub state: State,
    pub(crate) root: disk::ProjectDir,
    stage_lock: Option<File>,
    _lock: Option<File>,
}
impl Project {
    pub fn open(dir: &Path) -> Result<Self> {
        let mut project = Self::lock_state(dir)?;
        project.finish_open()?;
        Ok(project)
    }

    /// A card retry must establish that it still owns the paused writer before
    /// creating film files or replaying another operation's recovery journal.
    pub fn open_for_make(dir: &Path, resume: Option<&str>, provider: Option<&str>) -> Result<Self> {
        let Some(id) = resume else { return Self::open(dir) };
        let root = disk::ProjectDir::root(dir, false)?;
        let dir = root.path().canonicalize()?;
        let stage_lock = rw_agents::film::lock_resume_stage(&dir)?;
        rw_agents::film::check_resume_request(&dir, id, provider)?;
        let project = Self::lock_state_with(root, Some(stage_lock))?;
        ensure!(project.state.pending_draft.is_none(), rw_agents::film::StaleWriterRequest);
        project.check_writer_inputs()?;
        Ok(project)
    }

    /// A completed answer can only consume its own handoff. Keep the stage
    /// lock from verification through the coordinator's review receipt.
    pub fn open_for_handoff(
        dir: &Path, id: &str, provider: Option<&str>, library: Option<&Path>,
    ) -> Result<(Self, Value)> {
        let root = disk::ProjectDir::root(dir, false)?;
        let dir = root.path().canonicalize()?;
        let stage_lock = rw_agents::film::lock_resume_stage(&dir).map_err(|e| {
            if e.is::<rw_agents::film::StaleWriterRequest>() { rw_agents::film::StaleWriterHandoff.into() } else { e }
        })?;
        let report = rw_agents::film::completed_handoff(&dir, id, provider, library)
            .map_err(rw_agents::film::handoff_check_error)?;
        let project = Self::lock_state_with(root, Some(stage_lock))?;
        project.check_writer_inputs()?;
        Ok((project, report))
    }

    fn check_writer_inputs(&self) -> Result<()> {
        // Recovering a half-applied edit can change the writer's inputs. Leave
        // its owner to finish it before attempting to resume this exact request.
        ensure!(self.state.pending_edit.is_none() && self.state.pending_music_removal.is_none()
            && !self.state.other.contains_key("pending_library_apply")
            && !self.state.other.contains_key("pending_director_format"),
            "Open the film to finish its pending edit, then retry the writer.");
        self.check_inputs()
    }

    /// A Director retry can read a committed receipt under both normal locks.
    /// Call finish_open before accessing or changing any other film data.
    pub(crate) fn lock_state(dir: &Path) -> Result<Self> {
        Self::lock_state_with(disk::ProjectDir::root(dir, false)?, None)
    }

    fn lock_state_with(root: disk::ProjectDir, stage_lock: Option<File>) -> Result<Self> {
        let root = root.for_publish()?;
        let dir = root.path().canonicalize()?;
        let lock = disk::project_regular(&dir.join(".rw-film.lock"), true, false, true)?;
        lock.try_lock()
            .context("another film operation is using this project")?;
        let stage_lock = match stage_lock {
            Some(lock) => lock,
            None => rw_agents::film::lock_stage(&dir)?,
        };
        let file = dir.join("state.json");
        check_file_if_present(&file)?;
        let state = if file.try_exists()? {
            serde_json::from_value(read(&file)?)?
        } else {
            State::default()
        };
        Ok(Self {
            dir,
            state,
            root,
            stage_lock: Some(stage_lock),
            _lock: Some(lock),
        })
    }

    fn check_inputs(&self) -> Result<()> {
        for name in ["brief.md", "script.json", ".rw-film-script.pending.json"] {
            check_file_if_present(&self.dir.join(name))?;
        }
        Ok(())
    }

    pub(crate) fn finish_open(&mut self) -> Result<()> {
        self.check_inputs()?;
        self.finish_edit()?;
        crate::director::finish_library_apply(self)?;
        crate::director::finish_format(self)?;
        crate::music::recover_removal(self)
    }

    /// The coordinating Make process holds the mutation lock. Its writer may
    /// inspect the reviewed inputs without attempting nested lock acquisition.
    pub(crate) fn inspect_writer<T>(folder: &Path, read: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let root = disk::ProjectDir::root(folder, false)?;
        let dir = root.path().canonicalize()?;
        let state: State = crate::design::optional_json(&dir.join("state.json"))?
            .map(serde_json::from_value).transpose()?.unwrap_or_default();
        anyhow::ensure!(state.pending_edit.is_none(), "Finish the pending film edit before inspecting its draft.");
        read(&Self { dir, state, root, stage_lock:None, _lock:None })
    }

    /// The delegated child takes the same stage lock as a standalone writer.
    /// Reconfirm its published revision after reacquiring the lock.
    pub fn delegate_writer(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<Value>,
    ) -> Result<Value> {
        drop(self.stage_lock.take());
        let report = run(self);
        self.stage_lock = Some(rw_agents::film::lock_stage(&self.dir)?);
        let report = report?;
        if matches!(
            report["status"].as_str(),
            Some("awaiting_user" | "needs_sign_in" | "provider_limit" | "cancelled")
        ) {
            return rw_agents::film::reconcile_pause(&self.dir, report);
        }
        if report["status"] == "draft_ready" {
            return Ok(report);
        }
        ensure!(
            report["script_sha256"].as_str()
                == Some(project_hash(&self.dir.join("script.json"))?.as_str()),
            "script changed after the delegated writer published it; retry film make"
        );
        Ok(report)
    }
    pub fn holds_stage_lock(&self) -> bool {
        self.stage_lock.is_some()
    }
    pub fn save(&self) -> Result<()> {
        let path = self.dir.join("state.json");
        let mut prepared = prepare_json(&path, &self.state)?;
        // MoveFileEx(REPLACE_EXISTING) can refuse even delete-sharing readers
        // of the destination on Windows. The Studio progress reader opens the
        // current state briefly. Keep this exact synced temp and project lock.
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            let err = match check_file_if_present(&path) {
                Err(err) => err,
                Ok(()) => match prepared.persist(&path) {
                    Ok(_) => return Ok(()),
                    Err(failure) => {
                        prepared = failure.file;
                        failure.error.into()
                    }
                },
            };
            let temporary = err
                .downcast_ref::<std::io::Error>()
                .and_then(|e| e.raw_os_error())
                .is_some_and(|code| matches!(code, 5 | 32 | 33));
            if !temporary || Instant::now() >= deadline {
                return Err(err).with_context(|| format!("publish {}", path.display()));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn script(&self) -> Result<Value> {
        read(&self.dir.join("script.json"))
    }
    pub fn mark(&mut self, key: &str, status: &str, inputs: &str) -> Result<()> {
        let stage = self.state.stages.entry(key.into()).or_default();
        stage.status = status.into();
        stage.inputs = inputs.into();
        self.save()
    }
    pub fn complete(
        &mut self,
        key: &str,
        inputs: String,
        outputs: String,
        seconds: f64,
        report: Value,
    ) -> Result<()> {
        self.state.stages.insert(
            key.into(),
            Stage {
                status: "done".into(),
                inputs,
                outputs,
                seconds,
                report,
            },
        );
        self.save()
    }
    pub fn matches(&self, key: &str, inputs: &str, outputs: &str) -> bool {
        self.state
            .stages
            .get(key)
            .is_some_and(|s| s.status == "done" && s.inputs == inputs && s.outputs == outputs)
    }
    pub fn outputs(&self) -> Result<crate::dirs::Outputs> {
        crate::dirs::Outputs::open(&self.root)
    }
}
pub use rw_agents::film::validate;
pub fn assign_ids(script: &mut Value) -> Result<bool> {
    if script["version"] == 2 { return Ok(false); }
    let mut changed = false;
    for scene in script["scenes"]
        .as_array_mut()
        .context("script needs scenes")?
    {
        let id = scene["id"].as_str().context("scene id")?.to_owned();
        let n = scene["narration"]
            .as_array()
            .context("missing narration")?
            .len();
        if scene.get("sentence_ids").is_none() {
            scene["sentence_ids"] =
                json!((1..=n).map(|i| format!("{id}-n{i:03}")).collect::<Vec<_>>());
            changed = true;
        }
        let mut keys = BTreeMap::new();
        for k in scene["params"]
            .as_object()
            .context("missing template params")?
            .keys()
        {
            keys.insert(
                k.clone(),
                scene["element_ids"]
                    .get(k)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{id}-{k}")),
            );
        }
        let keys = serde_json::to_value(keys)?;
        if scene["element_ids"] != keys {
            scene["element_ids"] = keys;
            changed = true
        }
    }
    Ok(changed)
}
