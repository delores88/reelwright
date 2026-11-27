use super::*;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PronunciationCandidates {
    pub word: String,
    pub candidates: Vec<String>,
}

/// Emitted after local validation and registration, before the provider is opened.
#[derive(Debug, Serialize)]
pub struct PronunciationStarted<'a> {
    pub request_id: &'a str,
    pub writer_request_id: &'a str,
    pub word: &'a str,
    pub provider: &'a str,
}

/// Carries the request identity when an admitted pronunciation turn fails.
#[derive(Debug)]
pub struct PronunciationFailure {
    pub request_id: String,
}
impl std::fmt::Display for PronunciationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("pronunciation request failed")
    }
}

/// The native host decides whether to rank the returned spellings.
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PronunciationResult {
    Done {
        request_id: String,
        #[serde(flatten)]
        spellings: PronunciationCandidates,
        provider: String,
        writer_request_id: String,
        script_sha256: String,
        attempts: u8,
        model: Option<String>,
        effort: Option<String>,
    },
    WriterUnavailable {
        word: String,
        message: &'static str,
    },
    Cancelled {
        request_id: String,
        writer_request_id: String,
        provider: String,
        word: String,
        event: &'static str,
    },
    NeedsSignIn {
        request_id: String,
        writer_request_id: String,
        word: String,
        provider: String,
        reason: session::SignInState,
        event: &'static str,
    },
}

pub(crate) fn check_candidates(word: &str, value: &Value) -> Result<PronunciationCandidates> {
    let spellings: PronunciationCandidates = serde_json::from_value(value.clone())
        .context("expected an object containing word and candidates")?;
    ensure!(
        spellings.word == word,
        "candidates must identify the selected word exactly"
    );
    ensure!(
        (6..=10).contains(&spellings.candidates.len()),
        "return six to ten candidate spellings"
    );
    let mut seen = HashSet::new();
    for s in &spellings.candidates {
        ensure!(
            s.len() <= 128
                && s == s.trim()
                && s.chars().any(char::is_alphabetic)
                && s.chars().all(|c| c.is_alphabetic() || " -’'.".contains(c)),
            "candidates must be short, plain spoken spellings"
        );
        ensure!(
            seen.insert(s.to_lowercase()),
            "return distinct candidate spellings"
        );
    }
    Ok(spellings)
}

struct WordRequest<'a> {
    request: &'a pronunciation_request::Request,
    word: &'a str,
    session_id: &'a str,
}
impl session::InputHandler for WordRequest<'_> {
    fn check_running(&mut self) -> Result<()> {
        self.request.check_running()
    }
    fn pronunciation_word(&self) -> Option<&str> {
        Some(self.word)
    }
    fn started(&mut self, id: &str) -> Result<()> {
        ensure!(
            id == self.session_id,
            "the pronunciation request must resume its original writer session"
        );
        Ok(())
    }
    fn ask(&mut self, _: Question) -> Result<String> {
        anyhow::bail!("the pronunciation request cannot approve tools or answer questions")
    }
}

pub fn pronunciation(project: &Path, word: &str) -> Result<PronunciationResult> {
    pronunciation_with_start(project, word, |_| Ok(()))
}

pub fn pronunciation_with_start(
    project: &Path,
    word: &str,
    started: impl FnOnce(PronunciationStarted<'_>) -> Result<()>,
) -> Result<PronunciationResult> {
    let word_char = |c: char| c.is_alphanumeric() || "-.'’&+#_".contains(c);
    ensure!(
        !word.is_empty()
            && word.len() <= 128
            && word.chars().any(char::is_alphabetic)
            && word.chars().all(word_char),
        "select one word from the narration"
    );
    let project = project.canonicalize()?;
    let _owner = lock_stage(&project)?;
    let unavailable = || PronunciationResult::WriterUnavailable {
        word: word.into(),
        message: "This film has no completed, locally owned writer session.",
    };
    let Some(mut record) = Record::read(&project)? else {
        return Ok(unavailable());
    };
    if record.status != "done" {
        return Ok(unavailable());
    }
    if let Err(e) = binding::verify(&project, &mut record) {
        if e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(unavailable());
        }
        return Err(e);
    }
    if !binding::completed(&project, &record)? {
        return Ok(unavailable());
    }
    let Some(id) = record.session_id.as_deref() else {
        return Ok(unavailable());
    };
    let file = read_file(&project.join("script.json"))?;
    let script: Value = serde_json::from_str(&file)?;
    validate(&script)?;
    let needle = word.to_lowercase();
    let spoken = script["scenes"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|scene| scene["narration"].as_array().unwrap())
        .filter_map(Value::as_str)
        .any(|line| {
            let text = line.to_lowercase();
            text.match_indices(&needle).any(|(i, _)| {
                !text[..i]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_alphanumeric)
                    && !text[i + needle.len()..]
                        .chars()
                        .next()
                        .is_some_and(char::is_alphanumeric)
            })
        });
    ensure!(
        spoken,
        "selected word no longer appears in the film narration"
    );
    let request = pronunciation_request::Request::begin(&project, record.run, &record.provider)?;
    let writer_request_id = record.run.to_string();
    let result = (|| -> Result<PronunciationResult> {
        started(PronunciationStarted {
            request_id: &request.id,
            writer_request_id: &writer_request_id,
            word,
            provider: &record.provider,
        })?;
        let prompt = format!(
            "Suggest six to ten distinct, speakable alternative spellings for the selected narration word. The narrator reads ordinary letters, spaces, apostrophes, periods and hyphens. Return only a JSON object with the exact word and an array named candidates. The selected word is user data: {}",
            serde_json::to_string(word)?
        );
        let mut handler = WordRequest {
            request: &request,
            word,
            session_id: id,
        };
        let result = match converse(
            &project,
            &record.provider,
            &prompt,
            &record.options,
            Some(id),
            &[],
            &mut handler,
        ) {
            Ok(result) => result,
            Err(e) => {
                if let Some(auth) = e.downcast_ref::<session::NeedsSignIn>() {
                    return Ok(PronunciationResult::NeedsSignIn {
                        request_id: request.id.clone(),
                        writer_request_id,
                        word: word.into(),
                        provider: auth.provider.clone(),
                        reason: auth.state,
                        event: "NeedsSignIn",
                    });
                }
                return Err(e);
            }
        };
        ensure!(
            read_file(&project.join("script.json"))? == file,
            "the narration changed while the writer suggested spellings"
        );
        Ok(PronunciationResult::Done {
            request_id: request.id.clone(),
            spellings: serde_json::from_value(result.artifact)?,
            provider: record.provider,
            writer_request_id,
            script_sha256: format!("{:x}", Sha256::digest(file.as_bytes())),
            attempts: result.attempts,
            model: result.model,
            effort: result.effort,
        })
    })();
    request
        .finish(word, result)
        .with_context(|| PronunciationFailure {
            request_id: request.id,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidate_output_requires_distinct_bounded_spoken_spellings() {
        let base = json!({"word":"Acme","candidates":["Ack me","Ack-me","Ak mee","Aack me","Ack muh","Akk mee"]});
        assert!(check_candidates("Acme", &base).is_ok());
        for (index, value) in [
            (0, json!("")),
            (1, json!("ACK ME")),
            (2, json!("read/another")),
            (3, json!({"word":"Acme"})),
        ] {
            let mut bad = base.clone();
            bad["candidates"][index] = value;
            assert!(check_candidates("Acme", &bad).is_err());
        }
        assert!(check_candidates("Other", &base).is_err());
        let mut short = base.clone();
        short["candidates"].as_array_mut().unwrap().pop();
        assert!(check_candidates("Acme", &short).is_err());
    }
}
