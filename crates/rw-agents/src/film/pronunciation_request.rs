//! A single local suggestion request per film. The long-lived writer stage lock
//! serializes starts; a separate short lock lets another process cancel the turn.
use super::*;

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Running,
    Cancelled,
    Finished,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    request_id: String,
    writer_request_id: String,
    provider: String,
    status: Status,
}

impl Saved {
    fn read(path: &Path) -> Result<Self> {
        let raw = existing(path)?.context("no pronunciation request for this film")?;
        Ok(serde_json::from_str(&raw)?)
    }
    fn save(&self, path: &Path) -> Result<()> {
        replace(path, &serde_json::to_vec(self)?)
    }
}

fn path(project: &Path) -> Result<PathBuf> {
    Ok(binding::path(project)?.with_extension("pronunciation"))
}

fn transaction(path: &Path) -> Result<File> {
    let file = disk::regular(
        &path.with_extension("pronunciation.lock"),
        true,
        false,
        true,
    )?;
    file.lock()?;
    Ok(file)
}

// Keep both kinds of opaque request IDs decimal strings. Existing writer IDs
// are epoch nanoseconds; the high bit separates a suggestion from its writer.
const SUGGESTION: u128 = 1 << 127;
pub(super) fn is_suggestion(id: &str) -> bool {
    id.parse::<u128>()
        .is_ok_and(|v| v & SUGGESTION != 0 && v.to_string() == id)
}

pub(super) struct Request {
    path: PathBuf,
    pub id: String,
}

impl Request {
    pub fn begin(project: &Path, writer: u128, provider: &str) -> Result<Self> {
        let path = path(project)?;
        let _transaction = transaction(&path)?;
        let mut hash = Sha256::new();
        hash.update(
            path.file_stem()
                .and_then(|s| s.to_str())
                .context("invalid local film binding")?
                .as_bytes(),
        );
        hash.update(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)?
                .as_nanos()
                .to_le_bytes(),
        );
        hash.update(std::process::id().to_le_bytes());
        if let Some(previous) = existing(&path)? {
            hash.update(previous.as_bytes());
        }
        let raw = hash.finalize();
        let id = (SUGGESTION | u128::from_le_bytes(raw[..16].try_into()?)).to_string();
        Saved {
            request_id: id.clone(),
            writer_request_id: writer.to_string(),
            provider: provider.into(),
            status: Status::Running,
        }
        .save(&path)?;
        Ok(Self { path, id })
    }

    pub fn check_running(&self) -> Result<()> {
        let current = Saved::read(&self.path)?;
        ensure!(
            current.request_id == self.id && current.status == Status::Running,
            "pronunciation request stopped"
        );
        Ok(())
    }

    // Decide completion and cancellation under the same lock as the cancel command.
    pub fn finish(
        &self,
        word: &str,
        result: Result<PronunciationResult>,
    ) -> Result<PronunciationResult> {
        let _transaction = transaction(&self.path)?;
        let mut current = Saved::read(&self.path)?;
        ensure!(
            current.request_id == self.id,
            "pronunciation request changed"
        );
        if current.status == Status::Cancelled {
            return Ok(PronunciationResult::Cancelled {
                request_id: current.request_id,
                writer_request_id: current.writer_request_id,
                provider: current.provider,
                word: word.into(),
                event: "RequestCancelled",
            });
        }
        ensure!(
            current.status == Status::Running,
            "pronunciation request already finished"
        );
        current.status = Status::Finished;
        current.save(&self.path)?;
        result
    }
}

pub(super) fn cancel(project: &Path, id: &str) -> Result<Value> {
    let path = path(project)?;
    ensure!(path.try_exists()?, "no pronunciation request for this film");
    let _transaction = transaction(&path)?;
    let mut current = Saved::read(&path)?;
    ensure!(
        current.request_id == id,
        "pronunciation request changed; refresh the current request"
    );
    ensure!(
        current.status != Status::Finished,
        "pronunciation request already finished"
    );
    if current.status == Status::Running {
        current.status = Status::Cancelled;
        current.save(&path)?;
    }
    Ok(
        json!({"ok":true,"event":"RequestCancelled","stage":"pronunciation","status":"cancelled",
        "request_id":current.request_id,"writer_request_id":current.writer_request_id,"provider":current.provider}),
    )
}
