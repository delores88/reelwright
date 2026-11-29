//! Engine tools for Reelwright's signed-in provider sessions.
mod director_tools;
mod setup_tools;
use anyhow::{Context, Result, bail, ensure};
use director_tools::*;
use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
    transport::stdio,
};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Question {
    question: String,
    #[serde(default)]
    options: Vec<String>,
    allow_text: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scene_id: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Attachment {
    /// Opaque attachment ID supplied by the stage.
    id: String,
    /// Byte position in the attached file.
    offset: u64,
    /// Number of bytes requested.
    length: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Script,
    Writer,
    Director,
    DraftDirector,
    /// A Socials setup chat (`--setup-channel`): the setup tools only, never the film tools.
    Setup,
}
impl Role {
    fn permits(self, tool: &str) -> bool {
        use rw_agents::session::director_tools::{COMMANDS, WRITER_COMMANDS, draft_command};
        match self {
            Self::Script => false,
            Self::Writer => WRITER_COMMANDS.contains(&tool),
            Self::Director => COMMANDS.contains(&tool),
            Self::DraftDirector => draft_command(tool),
            Self::Setup => false,
        }
    }
}

#[derive(Clone)]
struct ScriptEngine {
    role: Role,
    edit_queue: std::sync::Arc<tokio::sync::Mutex<()>>,
    tool_router: ToolRouter<Self>,
    channel: Option<PathBuf>,
    attachments: Option<std::sync::Arc<rw_agents::attachments::AttachmentReader>>,
}

#[derive(Deserialize)]
struct Answer {
    id: String,
    answer: String,
}

fn read_answer(path: &Path) -> Result<Option<Answer>> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x00200000)
        .open(path)
    {
        // FILE_FLAG_OPEN_REPARSE_POINT
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & 0x400 == 0 && meta.len() <= 65536,
        "invalid answer file"
    );
    let answer = serde_json::from_reader(file.take(65537))?;
    Ok(Some(answer))
}

impl ScriptEngine {
    async fn ask(&self, question: Question) -> Result<String> {
        let channel = self
            .channel
            .as_ref()
            .context("interactive questions unavailable in this session")?;
        ensure!(
            !question.question.trim().is_empty() && question.question.len() <= 8192,
            "invalid question length"
        );
        ensure!(
            question.options.len() <= 20
                && question
                    .options
                    .iter()
                    .all(|s| !s.trim().is_empty() && s.len() <= 512),
            "invalid answer options"
        );
        ensure!(
            question.allow_text || !question.options.is_empty(),
            "question needs an answer choice"
        );
        ensure!(
            question
                .scene_id
                .as_ref()
                .is_none_or(|v| !v.is_empty() && v.len() <= 100),
            "invalid scene ID"
        );
        let id = uuid::Uuid::new_v4().to_string();
        let request = channel.join("request.json");
        let answer = channel.join("answer.json");
        ensure!(!answer.try_exists()?, "unconsumed answer in channel");
        let choice = serde_json::json!({"id":id,"question":question.question,"options":question.options,"allow_text":question.allow_text,"scene_id":question.scene_id});
        let mut file = tempfile::NamedTempFile::new_in(channel)?;
        serde_json::to_writer(&mut file, &choice)?;
        file.flush()?;
        file.as_file().sync_all()?;
        // Single pending question in this specific host-owned session. Never overwrite one.
        file.persist_noclobber(&request)
            .context("a question is already waiting")?;
        loop {
            if let Some(response) = read_answer(&answer)? {
                ensure!(
                    response.id == id,
                    "answer ID does not match the pending question"
                );
                ensure!(
                    !response.answer.trim().is_empty() && response.answer.len() <= 8192,
                    "invalid answer length"
                );
                ensure!(
                    question.allow_text || question.options.contains(&response.answer),
                    "answer is not a listed choice"
                );
                // The host polls both names. Retire the request first so a
                // consumed question can never be published a second time.
                fs::remove_file(&request).context("retire the answered MCP question")?;
                fs::remove_file(&answer).context("retire the consumed MCP answer")?;
                return Ok(response.answer);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for ScriptEngine {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new("rw-agent-mcp", env!("CARGO_PKG_VERSION")),
        )
    }
}

#[tool_router]
impl ScriptEngine {
    #[tool(description = "Inspect the current asset's indexed visual poster as an image.")]
    async fn asset_poster(
        &self,
        Parameters(args): Parameters<ById>,
    ) -> Result<rmcp::model::CallToolResult, ErrorData> {
        self.poster(args).await
    }
    #[tool(
        description = "List a page of local film assets with content ids and measured metadata."
    )]
    async fn asset_list(
        &self,
        Parameters(args): Parameters<HistoryPage>,
    ) -> Result<String, ErrorData> {
        self.submit("asset_list", args).await
    }
    #[tool(description = "Read a page of source-relative transcript words and their times.")]
    async fn asset_words(&self, Parameters(args): Parameters<Words>) -> Result<String, ErrorData> {
        self.submit("asset_words", args).await
    }
    #[tool(description = "Rescan the current film's assets folder and refresh its index.")]
    async fn asset_index(
        &self,
        Parameters(args): Parameters<Reviewed>,
    ) -> Result<String, ErrorData> {
        self.submit("asset_index", args).await
    }
    #[tool(
        description = "Import a file explicitly attached to this turn into the current film assets."
    )]
    async fn asset_add(&self, Parameters(args): Parameters<AssetAdd>) -> Result<String, ErrorData> {
        self.submit("asset_add", args).await
    }
    #[tool(
        description = "Remove the selected indexed filename after checking its reviewed content id."
    )]
    async fn asset_remove(
        &self,
        Parameters(args): Parameters<AssetRemove>,
    ) -> Result<String, ErrorData> {
        self.submit("asset_remove", args).await
    }
    #[tool(
        description = "Check the full proposed layered script, aspect, look and brand together without publishing them."
    )]
    async fn validate_scenes(
        &self,
        Parameters(args): Parameters<Draft>,
    ) -> Result<String, ErrorData> {
        self.submit("validate_scenes", args).await
    }
    #[tool(description = "Replace the current layered script as one reversible film edit.")]
    async fn replace_composition(
        &self,
        Parameters(args): Parameters<Composition>,
    ) -> Result<String, ErrorData> {
        self.submit("replace_composition", args).await
    }
    #[tool(
        description = "Revise the pending proposal by JSON Pointer using the user's reviewed draft_revision. The revised proposal awaits approval."
    )]
    async fn revise_pending_draft(
        &self,
        Parameters(args): Parameters<RevisePendingDraft>,
    ) -> Result<String, ErrorData> {
        self.submit("revise_pending_draft", args).await
    }
    #[tool(
        description = "Convert an existing template film to editable layers as a reviewed edit."
    )]
    async fn upgrade_scenes(
        &self,
        Parameters(args): Parameters<Reviewed>,
    ) -> Result<String, ErrorData> {
        self.submit("upgrade_scenes", args).await
    }
    #[tool(
        description = "Replace a scene's timing, layers, layout or transition by stable scene id."
    )]
    async fn replace_scene(
        &self,
        Parameters(args): Parameters<ReplaceScene>,
    ) -> Result<String, ErrorData> {
        self.submit("replace_scene", args).await
    }
    #[tool(description = "Expand a title, statement or chart preset into editable layers.")]
    async fn expand_preset(
        &self,
        Parameters(args): Parameters<Preset>,
    ) -> Result<String, ErrorData> {
        self.submit("expand_preset", args).await
    }
    #[tool(
        description = "Insert or replace an editable layer with its keyframes, mask, effects and timing."
    )]
    async fn put_layer(&self, Parameters(args): Parameters<PutLayer>) -> Result<String, ErrorData> {
        self.submit("put_layer", args).await
    }
    #[tool(description = "Reorder a layer before another layer or bring it to the front.")]
    async fn move_layer(
        &self,
        Parameters(args): Parameters<MoveLayer>,
    ) -> Result<String, ErrorData> {
        self.submit("move_layer", args).await
    }
    #[tool(description = "Remove the specified layer from the scene.")]
    async fn remove_layer(
        &self,
        Parameters(args): Parameters<RemoveLayer>,
    ) -> Result<String, ErrorData> {
        self.submit("remove_layer", args).await
    }
    #[tool(description = "Read the current film style and revision.")]
    async fn get_style(&self) -> Result<String, ErrorData> {
        self.submit("get_style", serde_json::json!({})).await
    }
    #[tool(
        description = "Apply a prompt-authored palette, typography, motion, transitions and grade to this film."
    )]
    async fn set_style(&self, Parameters(args): Parameters<SetStyle>) -> Result<String, ErrorData> {
        self.submit("set_style", args).await
    }
    #[tool(description = "List the named looks and current revision of the selected Library.")]
    async fn list_looks(&self) -> Result<String, ErrorData> {
        self.submit("list_looks", serde_json::json!({})).await
    }
    #[tool(description = "Read a named Library look.")]
    async fn get_look(&self, Parameters(args): Parameters<ById>) -> Result<String, ErrorData> {
        self.submit("get_look", args).await
    }
    #[tool(description = "Save an authored look to the selected Library at its reviewed revision.")]
    async fn save_look(&self, Parameters(args): Parameters<SaveLook>) -> Result<String, ErrorData> {
        self.submit("save_look", args).await
    }
    #[tool(description = "Apply a named Library look to this film.")]
    async fn apply_look(
        &self,
        Parameters(args): Parameters<ApplyDesign>,
    ) -> Result<String, ErrorData> {
        self.submit("apply_look", args).await
    }
    #[tool(description = "List brands and the current revision of the selected Library.")]
    async fn list_brands(&self) -> Result<String, ErrorData> {
        self.submit("list_brands", serde_json::json!({})).await
    }
    #[tool(description = "Read a brand including its SVG logo, typography and stings.")]
    async fn get_brand(&self, Parameters(args): Parameters<ById>) -> Result<String, ErrorData> {
        self.submit("get_brand", args).await
    }
    #[tool(
        description = "Create or revise a Library brand's palette, type, SVG mark and intro or outro scenes."
    )]
    async fn save_brand(
        &self,
        Parameters(args): Parameters<SaveBrand>,
    ) -> Result<String, ErrorData> {
        self.submit("save_brand", args).await
    }
    #[tool(description = "Apply a selected brand and its pinned design files to the film.")]
    async fn apply_brand(
        &self,
        Parameters(args): Parameters<ApplyDesign>,
    ) -> Result<String, ErrorData> {
        self.submit("apply_brand", args).await
    }
    #[tool(description = "Insert the current brand's intro or outro with fresh identifiers.")]
    async fn insert_sting(&self, Parameters(args): Parameters<Sting>) -> Result<String, ErrorData> {
        self.submit("insert_sting", args).await
    }
    #[tool(description = "Set the film aspect to 16:9, 9:16, 1:1 or 4:5.")]
    async fn set_format(&self, Parameters(args): Parameters<Format>) -> Result<String, ErrorData> {
        self.submit("set_format", args).await
    }
    #[tool(
        description = "Set soundtrack tracks, narration, clip gain envelopes, pan, mute and solo."
    )]
    async fn set_mix(&self, Parameters(args): Parameters<Mixer>) -> Result<String, ErrorData> {
        self.submit("set_mix", args).await
    }
    #[tool(
        description = "Audition the current mix and present the audio preview for music review."
    )]
    async fn mix_preview(
        &self,
        Parameters(args): Parameters<Reviewed>,
    ) -> Result<String, ErrorData> {
        self.submit("mix_preview", args).await
    }
    #[tool(description = "Run production on the reviewed film using its saved review gates.")]
    async fn render_film(&self, Parameters(args): Parameters<Render>) -> Result<String, ErrorData> {
        self.submit("render_film", args).await
    }
    #[tool(
        description = "Read the published film revision or the pending proposal and its draft_revision. Page scenes, select one scene, or read a pending style or brand section."
    )]
    async fn film_state(
        &self,
        Parameters(args): Parameters<StatePage>,
    ) -> Result<String, ErrorData> {
        self.submit("film_state", args).await
    }
    #[tool(
        description = "Find licensed music with Openverse. Send only public search keywords. Each result includes a preview URL and creator credit details."
    )]
    async fn search_music(
        &self,
        Parameters(args): Parameters<MusicQuery>,
    ) -> Result<String, ErrorData> {
        self.submit("search_music", args).await
    }
    #[tool(
        description = "Verify the source license and import a selected Openverse result into the current film's music library. Returns its track ID for mixing."
    )]
    async fn get_music(
        &self,
        Parameters(args): Parameters<MusicSelection>,
    ) -> Result<String, ErrorData> {
        self.submit("get_music", args).await
    }
    #[tool(
        description = "Read a bounded page of attributed film edits and the shared undo/redo state."
    )]
    async fn film_history(
        &self,
        Parameters(args): Parameters<HistoryPage>,
    ) -> Result<String, ErrorData> {
        self.submit("film_history", args).await
    }
    #[tool(
        description = "Replace the spoken text of one stable sentence at the reviewed film revision."
    )]
    async fn set_sentence_text(
        &self,
        Parameters(args): Parameters<Sentence>,
    ) -> Result<String, ErrorData> {
        self.submit("set_sentence_text", args).await
    }
    #[tool(description = "Set a scene template's parameters at the reviewed film revision.")]
    async fn set_scene_params(
        &self,
        Parameters(args): Parameters<SceneParams>,
    ) -> Result<String, ErrorData> {
        self.submit("set_scene_params", args).await
    }
    #[tool(
        description = "Insert a scene before a stable scene ID, or append it when no target is supplied."
    )]
    async fn add_scene(&self, Parameters(args): Parameters<AddScene>) -> Result<String, ErrorData> {
        self.submit("add_scene", args).await
    }
    #[tool(description = "Move a scene before another scene, or to the end.")]
    async fn move_scene(
        &self,
        Parameters(args): Parameters<MoveScene>,
    ) -> Result<String, ErrorData> {
        self.submit("move_scene", args).await
    }
    #[tool(description = "Remove a reviewed scene by stable ID.")]
    async fn remove_scene(
        &self,
        Parameters(args): Parameters<RemoveScene>,
    ) -> Result<String, ErrorData> {
        self.submit("remove_scene", args).await
    }
    #[tool(
        description = "Select a reviewed generated take for the same sentence and written text digest."
    )]
    async fn take_pick(&self, Parameters(args): Parameters<Take>) -> Result<String, ErrorData> {
        self.submit("take_pick", args).await
    }
    #[tool(description = "Undo the most recent eligible shared film edit.")]
    async fn undo(&self, Parameters(args): Parameters<Reviewed>) -> Result<String, ErrorData> {
        self.submit("undo", args).await
    }
    #[tool(description = "Redo an eligible previously undone film edit.")]
    async fn redo(&self, Parameters(args): Parameters<Reviewed>) -> Result<String, ErrorData> {
        self.submit("redo", args).await
    }
    #[tool(description = "Read the engine's JSON schema for narration scripts.")]
    fn script_format(&self) -> Result<String, ErrorData> {
        if self.role != Role::Script {
            return rw_agents::film::composition_schema()
                .map(|s| s.to_string())
                .map_err(|_| ErrorData::internal_error("Layered film schema unavailable.", None));
        }
        if self.channel.is_some() {
            return rw_agents::film::writer_schema()
                .map(|schema| schema.to_string())
                .map_err(|_| ErrorData::internal_error("embedded film schema unavailable", None));
        }
        Ok(rw_agents::SCRIPT_SCHEMA.to_owned())
    }

    #[tool(
        description = "Ask the user a question and wait for their answer. Provide the available choices and whether free text is allowed."
    )]
    async fn ask_user(
        &self,
        Parameters(question): Parameters<Question>,
    ) -> Result<String, ErrorData> {
        self.ask(question)
            .await
            .map_err(|e| ErrorData::invalid_params(e.to_string(), None))
    }

    #[tool(
        description = "Read a bounded byte range from an explicitly attached stage file using its opaque ID."
    )]
    fn read_attachment(
        &self,
        Parameters(range): Parameters<Attachment>,
    ) -> Result<String, ErrorData> {
        let scope = self
            .attachments
            .as_ref()
            .ok_or_else(|| ErrorData::invalid_params("no attachments in this stage", None))?;
        scope
            .read(&range.id, range.offset, range.length)
            .map(|result| result.to_string())
            .map_err(|_| ErrorData::invalid_params("attachment range unavailable", None))
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let role = match args.get(1).and_then(|s| s.to_str()) {
        Some("--director-channel") => Role::Director,
        Some("--draft-director-channel") => Role::DraftDirector,
        Some("--writer-channel") => Role::Writer,
        Some("--setup-channel") => Role::Setup,
        _ => Role::Script,
    };
    let channel = match args.as_slice() {
        [mode] if mode == "mcp" => None,
        [mode, flag, path]
            if mode == "mcp" && (flag == "--question-channel" || role != Role::Script) =>
        {
            let path = PathBuf::from(path);
            let meta = fs::symlink_metadata(&path)?;
            ensure!(
                path.is_absolute() && meta.is_dir() && meta.file_attributes() & 0x400 == 0,
                "invalid question channel"
            );
            Some(path.canonicalize()?)
        }
        _ => bail!("usage: rw-agent-mcp mcp [--question-channel DIR]"),
    };
    let attachments = channel
        .as_ref()
        .and_then(|_| env::var_os("RW_ATTACHMENT_SCOPE"))
        .map(|path| {
            rw_agents::attachments::AttachmentReader::open(Path::new(&path))
                .map(std::sync::Arc::new)
        })
        .transpose()?;
    let tool_router = routes(role, channel.is_some(), attachments.is_some());
    ScriptEngine {
        role,
        edit_queue: Default::default(),
        tool_router,
        channel,
        attachments,
    }
    .serve(stdio())
    .await?
    .waiting()
    .await?;
    Ok(())
}

fn routes(role: Role, interactive: bool, attached: bool) -> ToolRouter<ScriptEngine> {
    // A setup chat gets the setup tools and nothing else; the film roles never get them.
    if role == Role::Setup {
        return ScriptEngine::setup_router();
    }
    let mut tool_router = ScriptEngine::tool_router();
    for name in rw_agents::session::director_tools::COMMANDS {
        if !role.permits(name) {
            tool_router.remove_route(name);
        }
    }
    if !interactive {
        tool_router.remove_route("ask_user");
    }
    if !attached {
        tool_router.remove_route("read_attachment");
    }
    tool_router
}

#[cfg(test)]
mod tests {
    use super::*;
    use rw_agents::session::director_tools::{COMMANDS, WRITER_COMMANDS};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;

    #[test]
    fn tool_inventory_matches_each_native_grant_exactly() {
        for (role, interactive, attached) in [
            (Role::Director, true, true),
            (Role::DraftDirector, true, true),
            (Role::Writer, true, false),
            (Role::Writer, true, true),
            (Role::Script, true, false),
            (Role::Script, false, false),
            (Role::Setup, true, false),
        ] {
            let router = routes(role, interactive, attached);
            let names = router
                .list_all()
                .into_iter()
                .map(|tool| tool.name.to_string())
                .collect::<BTreeSet<_>>();
            if role == Role::Setup {
                let setup = rw_agents::harness::SETUP_TOOLS.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
                assert_eq!(names, setup);
                continue;
            }
            // No film role ever sees a setup tool.
            assert!(rw_agents::harness::SETUP_TOOLS.iter().all(|t| !names.contains(*t)));
            let mut expected = BTreeSet::from(["script_format".to_owned()]);
            if interactive {
                expected.insert("ask_user".into());
            }
            if attached {
                expected.insert("read_attachment".into());
            }
            let grant = match role {
                Role::Director => COMMANDS,
                Role::Writer => WRITER_COMMANDS,
                Role::Script => &[][..],
                Role::Setup => unreachable!(),
                Role::DraftDirector => {
                    expected.extend(
                        [
                            "film_state",
                            "film_history",
                            "search_music",
                            "revise_pending_draft",
                        ]
                        .map(String::from),
                    );
                    WRITER_COMMANDS
                }
            };
            expected.extend(grant.iter().map(|s| s.to_string()));
            assert_eq!(names, expected);
            // The writer and tool-free opinion routes cannot modify the pending proposal.
            assert_eq!(
                names.contains("revise_pending_draft"),
                matches!(role, Role::Director | Role::DraftDirector)
            );
            assert_eq!(
                names.contains("film_state"),
                matches!(role, Role::Director | Role::DraftDirector)
            );
        }
    }

    #[test]
    fn pending_draft_schema_and_arguments_match_the_native_contract() -> Result<()> {
        let tool = routes(Role::Director, true, false)
            .list_all()
            .into_iter()
            .find(|t| t.name == "revise_pending_draft")
            .context("missing pending draft tool")?;
        let advertised = serde_json::to_value(tool)?;
        let schema = &advertised["inputSchema"];
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(
            schema["properties"]["reviewed_draft_revision"]["pattern"],
            "^[0-9a-fA-F]{64}$"
        );
        let edits = &schema["properties"]["edits"];
        assert_eq!(edits["minItems"], 1);
        assert_eq!(edits["maxItems"], 64);
        let items = &edits["items"];
        let shape = match items["$ref"].as_str() {
            Some(location) => schema
                .pointer(location.trim_start_matches('#'))
                .context("missing edit schema")?,
            None => items,
        };
        let alternatives = shape["oneOf"].as_array().context("missing edit variants")?;
        assert_eq!(alternatives.len(), 3);
        for variant in alternatives {
            assert_eq!(variant["additionalProperties"], false);
        }
        let args = |edit| json!({"reviewed_draft_revision":"1".repeat(64), "edits":[edit]});
        for edit in [
            json!({"op":"remove","path":"/script/scenes/0"}),
            json!({"op":"add","path":"/brand","value":{}}),
            json!({"op":"replace","path":"/brand","value":null}),
        ] {
            let original = args(edit);
            let restored = serde_json::to_value(serde_json::from_value::<RevisePendingDraft>(
                original.clone(),
            )?)?;
            assert_eq!(restored, original);
            rw_agents::session::director_tools::validate_args("revise_pending_draft", &restored)?;
        }
        for edit in [
            json!({"op":"copy","path":"/a","from":"/b"}),
            json!({"op":"remove","path":"/brand","value":null}),
            json!({"op":"replace","path":"/brand"}),
            json!({"op":"add","path":"/brand","value":null,"file":"other.json"}),
        ] {
            assert!(serde_json::from_value::<RevisePendingDraft>(args(edit)).is_err());
        }
        Ok(())
    }

    #[tokio::test]
    async fn verified_private_jpeg_reaches_mcp_as_an_image() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let channel = tmp.path().to_path_buf();
        let engine = ScriptEngine {
            role: Role::Writer,
            edit_queue: Default::default(),
            tool_router: routes(Role::Writer, true, false),
            channel: Some(channel.clone()),
            attachments: None,
        };
        let fixture = include_bytes!("../tests/pixel.jpg");
        let host = async {
            let req: Value = loop {
                match fs::read(channel.join("edit-request.json")) {
                    Ok(raw) => break serde_json::from_slice(&raw)?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        tokio::time::sleep(Duration::from_millis(5)).await
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            assert_eq!(req["command"], "asset_poster");
            let id = req["id"].as_str().context("Missing call id.")?;
            fs::write(channel.join(format!("poster-{id}.jpg")), fixture)?;
            let mut result = tempfile::NamedTempFile::new_in(&channel)?;
            serde_json::to_writer(
                &mut result,
                &json!({"id":id,"result":{"ok":true,"mime":"image/jpeg","byte_len":fixture.len(),
                "sha256":"c68647d9ae9133760df39ffb31d059e132398e8c09226a1e4567764f8ad4a69e"}}),
            )?;
            result.persist_noclobber(channel.join("edit-result.json"))?;
            Ok::<_, anyhow::Error>(())
        };
        let (reply, served) = tokio::time::timeout(Duration::from_secs(8), async {
            tokio::join!(
                engine.poster(serde_json::from_value(json!({"id":"a".repeat(64)})).unwrap()),
                host
            )
        })
        .await?;
        served?;
        let result = serde_json::to_value(
            reply.map_err(|_| anyhow::anyhow!("MCP image transport failed."))?,
        )?;
        assert_eq!(result["content"][0]["type"], "image");
        assert_eq!(result["content"][0]["mimeType"], "image/jpeg");
        assert!(
            result["content"][0]["data"]
                .as_str()
                .unwrap()
                .starts_with("/9j/")
        );
        assert!(fs::read_dir(&channel)?.next().is_none());
        Ok(())
    }
}
