use super::*;
use rw_agents::session::director_tools::{Call, MAX_FRAME};
use serde_json::{Value, json};
use std::collections::BTreeMap;
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ById {
    id: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Words {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offset: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<u32>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetAdd {
    reviewed_revision: String,
    attachment_id: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AssetRemove {
    reviewed_revision: String,
    file: String,
    expected_id: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    draft: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Composition {
    reviewed_revision: String,
    script: BTreeMap<String, Value>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevisePendingDraft {
    /// Exact draft_revision from the pending proposal the user reviewed.
    #[schemars(regex(pattern = "^[0-9a-fA-F]{64}$"))]
    reviewed_draft_revision: String,
    /// Apply JSON Pointer edits under /script, /style, /brand or /aspect_ratio.
    /// Each /script/scenes/N/narration/M holds one complete sentence with final punctuation and numbers written as words.
    #[schemars(length(min = 1, max = 64))]
    edits: Vec<DraftEdit>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum DraftEdit {
    Add {
        #[schemars(length(min = 1, max = 1024), regex(pattern = "^/"))]
        path: String,
        value: Value,
    },
    Replace {
        #[schemars(length(min = 1, max = 1024), regex(pattern = "^/"))]
        path: String,
        value: Value,
    },
    Remove {
        #[schemars(length(min = 1, max = 1024), regex(pattern = "^/"))]
        path: String,
    },
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReplaceScene {
    reviewed_revision: String,
    scene_id: String,
    scene: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Preset {
    name: String,
    params: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PutLayer {
    reviewed_revision: String,
    scene_id: String,
    layer: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before_layer_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveLayer {
    reviewed_revision: String,
    scene_id: String,
    layer_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before_layer_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveLayer {
    reviewed_revision: String,
    scene_id: String,
    layer_id: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetStyle {
    reviewed_revision: String,
    style: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveLook {
    library_revision: String,
    style: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveBrand {
    library_revision: String,
    brand: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApplyDesign {
    reviewed_revision: String,
    library_revision: String,
    id: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sting {
    reviewed_revision: String,
    which: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before_scene_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Format {
    reviewed_revision: String,
    aspect_ratio: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mixer {
    reviewed_revision: String,
    settings: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Render {
    reviewed_revision: String,
    captions: String,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatePage {
    /// Defaults to published. Read pending before editing an unapproved proposal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    view: Option<FilmView>,
    /// With view pending, read the proposed design section. Use offset and limit for long sections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    section: Option<DraftSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offset: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<u32>,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum FilmView {
    Pending,
    Published,
}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
enum DraftSection {
    Style,
    Brand,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryPage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    offset: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limit: Option<u32>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reviewed {
    pub reviewed_revision: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicQuery {
    /// Search words to send to the public Openverse audio API.
    query: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MusicSelection {
    reviewed_revision: String,
    /// Openverse audio UUID from search_music.
    id: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sentence {
    reviewed_revision: String,
    scene_id: String,
    sentence_id: String,
    text: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SceneParams {
    reviewed_revision: String,
    scene_id: String,
    params: BTreeMap<String, Value>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddScene {
    reviewed_revision: String,
    scene: BTreeMap<String, Value>,
    before_scene_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveScene {
    reviewed_revision: String,
    scene_id: String,
    before_scene_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveScene {
    reviewed_revision: String,
    scene_id: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Take {
    reviewed_revision: String,
    scene_id: String,
    sentence_id: String,
    written_sha256: String,
    /// A previously generated seed for this sentence, or null to clear its selection.
    seed: Option<u64>,
}

impl ScriptEngine {
    pub async fn submit(&self, name: &str, args: impl Serialize) -> Result<String, ErrorData> {
        self.exchange(name, args)
            .await
            .map(|(_, v)| v.to_string())
            .map_err(|_| {
                ErrorData::invalid_params(
                    "The film tool could not complete the bounded request in this turn.",
                    None,
                )
            })
    }
    pub async fn poster(&self, args: ById) -> Result<rmcp::model::CallToolResult, ErrorData> {
        use rmcp::model::{CallToolResult, ContentBlock};
        let (id, receipt) = self
            .exchange("asset_poster", args)
            .await
            .map_err(|_| ErrorData::invalid_params("Poster request did not complete.", None))?;
        if receipt["ok"] != true {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                receipt.to_string(),
            )]));
        }
        let path = self
            .channel
            .as_ref()
            .unwrap()
            .join(format!("poster-{id}.jpg"));
        let bytes = rw_agents::session::director_tools::poster_payload(&path, &receipt);
        let _ = fs::remove_file(path);
        Ok(CallToolResult::success(vec![ContentBlock::image(
            bytes.map_err(|_| {
                ErrorData::invalid_params("The reviewed image is unavailable.", None)
            })?,
            "image/jpeg",
        )]))
    }

    async fn exchange(&self, name: &str, args: impl Serialize) -> Result<(String, Value)> {
        ensure!(self.role.permits(name), "film tools unavailable");
        let channel = self.channel.as_ref().context("no Director channel")?;
        let call = Call {
            id: uuid::Uuid::new_v4().to_string(),
            command: name.to_owned(),
            args: serde_json::to_value(args)?,
        };
        call.validate()?;
        // Providers may dispatch several read tools at once. Run them in order
        // over this turn's single request/receipt exchange.
        let _pending = self.edit_queue.lock().await;
        let request = channel.join("edit-request.json");
        let response = channel.join("edit-result.json");
        ensure!(!response.try_exists()?, "a film action is already waiting");
        let mut file = tempfile::NamedTempFile::new_in(channel)?;
        serde_json::to_writer(&mut file, &call)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&request)
            .context("another film action is still running")?;
        loop {
            let mut handle = match fs::OpenOptions::new()
                .read(true)
                .custom_flags(0x00200000)
                .open(&response)
            {
                Ok(handle) => handle,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    ensure!(channel.is_dir(), "Director turn has ended");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let meta = handle.metadata()?;
            ensure!(
                meta.is_file()
                    && meta.file_attributes() & 0x400 == 0
                    && meta.len() <= MAX_FRAME as u64,
                "invalid film result"
            );
            let frame: Value = serde_json::from_reader((&mut handle).take((MAX_FRAME + 1) as u64))?;
            drop(handle);
            ensure!(
                frame["id"] == json!(call.id) && frame["result"]["ok"].is_boolean(),
                "film receipt does not match this call"
            );
            // Remove the request before its receipt so the polling host never sees a consumed call.
            fs::remove_file(request)?;
            fs::remove_file(response)?;
            return Ok((call.id, frame["result"].clone()));
        }
    }
}
