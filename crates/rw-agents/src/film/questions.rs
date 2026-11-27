use super::*;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionOptions {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub behavior: String,
}
impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            model: None,
            effort: None,
            behavior: "ask_before_large_changes".into(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Question {
    pub text: String,
    pub options: Vec<String>,
    pub allow_text: bool,
    pub scene_id: Option<String>,
    pub source: String,
}
/// JSON-lines event that the desktop stage observer can deserialize directly.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event")]
pub enum StageEvent {
    NeedsAnswer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        provider: String,
        stage: String,
        status: String,
        question_id: String,
        scene_id: Option<String>,
        question: String,
        options: Vec<String>,
        allow_text: bool,
        source: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Exchange {
    pub question_id: String,
    #[serde(flatten)]
    pub question: Question,
    pub answer: Option<String>,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Record {
    pub run: u128,
    pub provider: String,
    pub stage: String,
    pub status: String,
    #[serde(flatten)]
    pub provider_limit: Option<session::LimitFields>,
    pub session_id: Option<String>,
    pub brief: String,
    #[serde(default)]
    pub base_script: Option<ScriptRevision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composition: Option<Composition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_timeout_seconds: Option<NonZeroU32>,
    pub options: SessionOptions,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub attachments: Vec<crate::attachments::Attachment>,
    pub questions: Vec<Exchange>,
    pub result: Option<Value>,
}
pub(super) const RECORD: &str = ".rw-script-session.json";
impl Record {
    pub(super) fn seconds(&self) -> u32 {
        self.script_timeout_seconds
            .map(NonZeroU32::get)
            .unwrap_or(SCRIPT_TIMEOUT_SECONDS)
    }
    pub(super) fn accepts_budget(&self, incoming: Option<NonZeroU32>) -> bool {
        incoming.is_none_or(|s| s.get() == self.seconds())
    }
    pub(super) fn retryable_failure(&self, p: &Path) -> Result<bool> {
        Ok(self.status == "failed"
            && self.brief == read_file(&p.join("brief.md"))?
            && self.base_script.as_ref()
                == Some(&ScriptRevision::of(existing_script(p)?.as_deref())))
    }
    // An input we could not read is not evidence that its contents changed.
    pub(super) fn input_conflict(&self, p: &Path) -> Result<Option<&'static str>> {
        if read_file(&p.join("brief.md"))? != self.brief {
            return Ok(Some("script session conflict: brief changed"));
        }
        if let Some(composition) = &self.composition
            && !composition.library_matches()?
        {
            return Ok(Some(
                "The selected design library was replaced. Start a new writer request.",
            ));
        }
        let current = existing_script(p)?;
        Ok(
            (self.base_script.as_ref() != Some(&ScriptRevision::of(current.as_deref()))).then_some(
                "script session conflict: starting script changed or its revision is unavailable",
            ),
        )
    }
    pub(super) fn verify_inputs(&self, p: &Path) -> Result<()> {
        if let Some(reason) = self.input_conflict(p)? {
            anyhow::bail!(reason);
        }
        Ok(())
    }
    pub(super) fn check_inputs(&mut self, p: &Path) -> Result<()> {
        if let Err(error) = self.verify_inputs(p) {
            self.status = "conflict".into();
            self.provider_limit = None;
            self.save(p)?;
            return Err(error);
        }
        Ok(())
    }
    pub(super) fn completed(&mut self, p: &Path) -> Result<Value> {
        if self.composition.is_some() {
            binding::verify(p, self)?;
            return composition::completed(p, self);
        }
        let report = self
            .result
            .as_ref()
            .context("completed stage lacks receipt")?;
        if !self.published_script_matches(p, report)? {
            self.status = "conflict".into();
            self.save(p)?;
            anyhow::bail!("script session conflict: completed receipt no longer matches project");
        }
        Ok(report.clone())
    }
    pub(super) fn published_script_matches(&self, p: &Path, report: &Value) -> Result<bool> {
        let current = existing(&p.join("script.json"))?;
        Ok(report["status"] == "done"
            && matches!(ScriptRevision::of(current.as_deref()), ScriptRevision::Sha256(hash) if report["script_sha256"] == hash)
            && read_file(&p.join("brief.md"))? == self.brief)
    }
    pub(super) fn save(&self, p: &Path) -> Result<()> {
        replace(&p.join(RECORD), &serde_json::to_vec_pretty(self)?)
            .context("publish the film writer session record")
    }
    pub(super) fn read(p: &Path) -> Result<Option<Self>> {
        match read_bounded(&p.join(RECORD), 32 * FILE_LIMIT) {
            Ok(s) => Ok(Some(serde_json::from_str(&s)?)),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
    pub(super) fn waiting(&self) -> Result<Value> {
        let e = self
            .questions
            .last()
            .context("awaiting_user requires a question")?;
        ensure!(
            e.answer.is_none(),
            "awaiting_user requires an unanswered question"
        );
        Ok(serde_json::to_value(StageEvent::NeedsAnswer {
            request_id: Some(self.run.to_string()),
            provider: self.provider.clone(),
            stage: self.stage.clone(),
            status: "awaiting_user".into(),
            question_id: e.question_id.clone(),
            scene_id: e.question.scene_id.clone(),
            question: e.question.text.clone(),
            options: e.question.options.clone(),
            allow_text: e.question.allow_text,
            source: e.question.source.clone(),
        })?)
    }
    pub(super) fn take_answer(&mut self, p: &Path) -> Result<Option<String>> {
        let item = self.questions.last().context("missing pending question")?;
        let reply = existing(&answer_file(p, &item.question_id)?)
            .context("read the routed answer for the waiting film writer")?;
        let Some(reply) = reply else { return Ok(None) };
        let value: String = serde_json::from_str(&reply)?;
        validate_answer(&item.question, &value)?;
        self.check_inputs(p)
            .context("recheck the film inputs after its answer")?;
        self.questions.last_mut().unwrap().answer = Some(value.clone());
        self.status = "running".into();
        self.save(p)
            .context("record the accepted answer and resume the waiting stage")?;
        Ok(Some(value))
    }
}
fn answer_file(p: &Path, id: &str) -> Result<PathBuf> {
    let (run, n) = id.split_once("-q").context("invalid question id")?;
    ensure!(
        !run.is_empty()
            && !n.is_empty()
            && id.len() <= 64
            && [run, n]
                .iter()
                .all(|s| s.bytes().all(|b| b.is_ascii_digit())),
        "invalid question id"
    );
    Ok(p.join(format!(".rw-answer-{id}.json")))
}
fn validate_question(q: &Question) -> Result<()> {
    ensure!(
        !q.text.trim().is_empty()
            && q.text.len() <= 8192
            && q.options.len() <= 32
            && q.options
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 2048)
            && (q.allow_text || !q.options.is_empty()),
        "provider returned an invalid question"
    );
    Ok(())
}
fn validate_answer(q: &Question, answer: &str) -> Result<()> {
    ensure!(
        !answer.trim().is_empty() && answer.len() <= 8192,
        "answer requires 1–8192 bytes of text"
    );
    ensure!(
        q.allow_text || q.options.iter().any(|s| s == answer),
        "select one of the question's options"
    );
    Ok(())
}
pub(super) fn save_answer(p: &Path, id: &str, answer: &str, record: &Record) -> Result<bool> {
    let item = record
        .questions
        .iter()
        .find(|e| e.question_id == id)
        .context("unknown question id")?;
    if let Some(prior) = &item.answer {
        ensure!(
            prior == answer,
            "this question already has a different answer"
        );
        return Ok(false);
    }
    ensure!(
        record.status == "awaiting_user"
            && record.questions.last().is_some_and(|q| q.question_id == id),
        "question is no longer waiting"
    );
    validate_answer(&item.question, answer)?;
    let path = answer_file(p, id)?;
    let mut tmp = tempfile::NamedTempFile::new_in(p)?;
    serde_json::to_writer(&mut tmp, answer)?;
    tmp.as_file().sync_all()?;
    match tmp.persist_noclobber(&path) {
        Ok(_) => Ok(true),
        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                serde_json::from_str::<String>(&read_file(&path)?)? == answer,
                "a different answer already won this question"
            );
            Ok(false)
        }
        Err(err) => Err(err.into()),
    }
}
pub(super) struct Handler<'a> {
    pub project: &'a Path,
    pub record: &'a mut Record,
    stop: PathBuf,
    started: Instant,
    next_check: Instant,
    next_progress: Instant,
}
impl<'a> Handler<'a> {
    pub(super) fn new(project: &'a Path, record: &'a mut Record) -> Result<Self> {
        let now = Instant::now();
        let stop = binding::stop_file(project, record.run)?;
        Ok(Self {
            project,
            record,
            stop,
            started: now,
            next_check: now,
            next_progress: now + Duration::from_secs(10),
        })
    }
}
impl session::InputHandler for Handler<'_> {
    fn provider_timeout(&self) -> Duration {
        Duration::from_secs(u64::from(self.record.seconds()))
    }
    fn check_running(&mut self) -> Result<()> {
        let now = Instant::now();
        if now < self.next_check {
            return Ok(());
        }
        self.next_check = now + Duration::from_millis(50);
        ensure!(!self.stop.try_exists()?, "The selected writer was stopped.");
        if self.record.status == "running" && now >= self.next_progress {
            let event = json!({"event":"writer_progress","stage":"script","status":"writing","message":"Still writing",
                "request_id":self.record.run.to_string(),"elapsed_s":now.duration_since(self.started).as_secs(),"budget_seconds":self.record.seconds()});
            let mut out = std::io::stdout().lock();
            writeln!(out, "{event}")?;
            out.flush()?;
            self.next_progress = now + Duration::from_secs(10);
        }
        Ok(())
    }
    fn writer_run_id(&self) -> Option<String> {
        self.record
            .composition
            .as_ref()
            .map(|_| self.record.run.to_string())
    }
    fn composition_base(&self) -> Option<&str> {
        self.record
            .composition
            .as_ref()
            .map(|c| c.base_revision.as_str())
    }
    fn library(&self) -> Option<&Path> {
        self.record
            .composition
            .as_ref()?
            .library
            .as_ref()
            .map(|l| l.path.as_path())
    }
    fn validate_composition(&mut self, candidate: &Value) -> Result<()> {
        let stop = &self.stop;
        composition::validate_candidate_checked(self.project, self.record, candidate, &mut || {
            ensure!(!stop.try_exists()?, "The selected writer was stopped.");
            Ok(())
        })
        .map(|_| ())
    }
    fn started(&mut self, id: &str) -> Result<()> {
        ensure!(
            !id.is_empty() && id.len() <= 256,
            "invalid provider session id"
        );
        if let Some(old) = &self.record.session_id {
            ensure!(old == id, "provider resumed a different session");
        }
        super::binding::bind_session(self.project, self.record, id)?;
        self.record.session_id = Some(id.into());
        self.record.save(self.project)
    }
    fn ask(&mut self, q: Question) -> Result<String> {
        validate_question(&q)?;
        // Reuse an identical content clarification in this stage. A native
        // approval is a decision about one invocation and always asks again.
        if matches!(q.source.as_str(), "ask_user" | "final_message") {
            if let Some(prior) = self
                .record
                .questions
                .iter()
                .find(|e| e.question == q)
                .and_then(|e| e.answer.as_ref())
            {
                return Ok(prior.clone());
            }
        }
        ensure!(
            self.record.questions.len() < 64,
            "stage question budget exceeded"
        );
        self.record.questions.push(Exchange {
            question_id: format!("{}-q{}", self.record.run, self.record.questions.len() + 1),
            question: q,
            answer: None,
        });
        self.record.status = "awaiting_user".into();
        self.record.save(self.project)?;
        println!("{}", self.record.waiting()?);
        std::io::stdout().flush()?;
        let waiting = Instant::now();
        loop {
            self.check_running()?;
            if let Some(answer) = self.record.take_answer(self.project)? {
                let paused = waiting.elapsed();
                self.started += paused;
                self.next_progress += paused;
                println!(
                    "{}",
                    json!({"stage":"script","event":"answer_received","status":"running","question_id":self.record.questions.last().map(|q|&q.question_id)})
                );
                std::io::stdout()
                    .flush()
                    .context("flush the film writer's answer-received event")?;
                return Ok(answer);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::InputHandler;

    #[test]
    fn older_writer_records_get_fifteen_minutes_and_overrides_are_positive() -> Result<()> {
        let mut saved = json!({"run":12,"provider":"codex","stage":"script","status":"running","session_id":null,
            "brief":"Test","options":SessionOptions::default(),"model":null,"effort":null,"attachments":[],"questions":[],"result":null});
        let original: Record = serde_json::from_value(saved.clone())?;
        assert_eq!(original.seconds(), 900);
        assert!(original.accepts_budget(NonZeroU32::new(900)));
        saved["script_timeout_seconds"] = json!(5);
        let overridden: Record = serde_json::from_value(saved.clone())?;
        assert_eq!(overridden.seconds(), 5);
        assert!(overridden.accepts_budget(None));
        assert!(!overridden.accepts_budget(NonZeroU32::new(900)));
        saved["script_timeout_seconds"] = json!(0);
        assert!(serde_json::from_value::<Record>(saved).is_err());
        Ok(())
    }

    struct LocalProvider;
    impl Provider for LocalProvider {
        fn name(&self) -> &'static str {
            "codex"
        }
        fn generate(&self, _: &str, _: Instant) -> Result<Value> {
            Ok(json!({"title":"Local task","lines":["The independent stage finished."]}))
        }
    }

    #[test]
    fn a_waiting_stage_releases_other_work_and_routes_one_answer() -> Result<()> {
        let waiting = tempfile::tempdir()?;
        fs::write(waiting.path().join("brief.md"), "Choose one figure.")?;
        let other = tempfile::tempdir()?;
        let path = waiting.path().to_owned();
        let stage = std::thread::spawn(move || -> Result<String> {
            let lock = stage_lock(&path)?;
            lock.try_lock()?;
            let mut record = Record {
                provider_limit: None,
                run: 101,
                provider: "claude".into(),
                stage: "script".into(),
                status: "running".into(),
                session_id: Some("fixture-session".into()),
                brief: "Choose one figure.".into(),
                base_script: Some(ScriptRevision::Missing),
                composition: None,
                script_timeout_seconds: None,
                options: SessionOptions::default(),
                model: None,
                effort: None,
                attachments: vec![],
                questions: vec![],
                result: None,
            };
            Handler::new(&path, &mut record)?.ask(Question {
                text: "Which figure?".into(),
                options: vec!["Seven".into(), "Nine".into()],
                allow_text: false,
                scene_id: Some("s01".into()),
                source: "ask_user".into(),
            })
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while Record::read(waiting.path())?.is_none_or(|r| r.status != "awaiting_user") {
            ensure!(
                !stage.is_finished() && Instant::now() < deadline,
                "waiting fixture did not publish a question"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        fs::write(
            other.path().join("stage.json"),
            br#"{"brief":"An independent stage","timeout_seconds":5}"#,
        )?;
        run_stage(other.path(), &LocalProvider)?;
        ensure!(
            other.path().join("script.json").is_file(),
            "independent artifact missing"
        );
        ensure!(
            Record::read(waiting.path())?.unwrap().status == "awaiting_user",
            "pending question lost"
        );
        let bad = answer(waiting.path(), "101-q1", "Maybe").unwrap_err();
        ensure!(bad.to_string().contains("options"), "wrong refusal");
        ensure!(answer(waiting.path(), "101-q1", "Nine")?["status"] == "answer_routed");
        ensure!(stage.join().expect("fixture thread panicked")? == "Nine");
        println!(
            "PASS independent project committed script.json while stage A was awaiting_user; invalid choice refused; same-ID answer routed to the original waiter."
        );
        Ok(())
    }
}
