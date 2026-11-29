//! The setup tools (docs/SOCIAL-SETUP.md §5), served only with
//! `--setup-channel DIR`, to a Socials setup chat. Each call is forwarded to
//! the Reelwright app through DIR (`setup-request.json`, answered by
//! `setup-result.json`); the app does the work (rw_studio::setup_tools). No
//! tool here ever receives a secret: the capture and prompt tools answer with
//! the stored item's name only.
use super::*;
use serde_json::{Value, json};

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KbRead {
    /// youtube, linkedin, instagram or tiktok; leave out for the top level (file "readme" or "index").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
    /// playbook (guided steps), manual (do it yourself), explainer (why), ui-notes, errors, changelog or facts.
    file: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KbSearch {
    /// Words to find (every word must be on the line).
    q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForPlatform {
    /// youtube, linkedin, instagram or tiktok.
    platform: String,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChecklistSet {
    platform: String,
    /// The step's number in the platform's checklist (platform_status lists them).
    step: String,
    /// todo, doing, done, skipped or blocked.
    state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Handoff {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<String>,
    /// Exactly what the user does and where, in plain words. Never ask for a secret to be typed in the chat.
    instructions: String,
    /// Wait for Done or Cancel (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wait: Option<bool>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// The key's known prefix, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_length: Option<usize>,
    /// hex, alnum, base64url or printable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    charset: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    platform: String,
    /// client_secret (an app registration's secret; pass public_id), api_key, or another lower-case name.
    kind: String,
    /// What the copied value must look like; a mismatch stores nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expect: Option<Expect>,
    /// For client_secret: the app's public ID shown on the same page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Prompt {
    platform: String,
    /// password, api_key, client_secret (with public_id), or another lower-case name.
    kind: String,
    /// What it is for, shown in the dialog ("Choose a password for your new TikTok account").
    purpose: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_id: Option<String>,
}
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Drift {
    platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<String>,
    /// What the site shows now (labels, menus, errors). No names, emails or handles.
    observed: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

#[tool_router(router = setup_router, vis = "pub(crate)")]
impl ScriptEngine {
    #[tool(description = "List the setup knowledge base: its README, index, and which guides each platform has.")]
    async fn kb_index(&self, Parameters(args): Parameters<NoArgs>) -> Result<String, ErrorData> {
        self.setup("kb_index", args).await
    }
    #[tool(description = "Read one setup guide: a platform's playbook, manual, explainer, ui-notes, errors, changelog or facts.")]
    async fn kb_read(&self, Parameters(args): Parameters<KbRead>) -> Result<String, ErrorData> {
        self.setup("kb_read", args).await
    }
    #[tool(description = "Search the setup knowledge base, including the do-it-yourself and explainer guides.")]
    async fn kb_search(&self, Parameters(args): Parameters<KbSearch>) -> Result<String, ErrorData> {
        self.setup("kb_search", args).await
    }
    #[tool(description = "A platform's status in Reelwright: route, connected account names and expiry, checklist, stored item names. Never a secret.")]
    async fn platform_status(&self, Parameters(args): Parameters<ForPlatform>) -> Result<String, ErrorData> {
        self.setup("platform_status", args).await
    }
    #[tool(description = "Tick a step of the platform's checklist in the Socials view.")]
    async fn checklist_set(&self, Parameters(args): Parameters<ChecklistSet>) -> Result<String, ErrorData> {
        self.setup("checklist_set", args).await
    }
    #[tool(description = "Show the user a 'Your turn' card (a password, code, CAPTCHA or decision) and wait for Done or Cancel.")]
    async fn handoff(&self, Parameters(args): Parameters<Handoff>) -> Result<String, ErrorData> {
        self.setup("handoff", args).await
    }
    #[tool(description = "Run Reelwright's own Connect for a platform: its sign-in page opens and the user allows it. The token is kept by Reelwright, never returned.")]
    async fn connect_start(&self, Parameters(args): Parameters<ForPlatform>) -> Result<String, ErrorData> {
        self.setup("connect_start", args).await
    }
    #[tool(description = "After clicking a site's own Copy button for a key: Reelwright reads the clipboard, checks the format, stores it in Windows Credential Manager and clears the clipboard. The value is never returned.")]
    async fn secret_capture_clipboard(&self, Parameters(args): Parameters<Capture>) -> Result<String, ErrorData> {
        self.setup("secret_capture_clipboard", args).await
    }
    #[tool(description = "Ask the user for a secret in Reelwright's own masked dialog and store it in Windows Credential Manager. The value is never returned.")]
    async fn secret_prompt(&self, Parameters(args): Parameters<Prompt>) -> Result<String, ErrorData> {
        self.setup("secret_prompt", args).await
    }
    #[tool(description = "Report that a platform's site differs from the knowledge base (a moved button, a new screen, an unknown error).")]
    async fn kb_report_drift(&self, Parameters(args): Parameters<Drift>) -> Result<String, ErrorData> {
        self.setup("kb_report_drift", args).await
    }
}

impl ScriptEngine {
    /// Forward one setup tool call to the app and wait for its answer (one call at a time).
    pub(crate) async fn setup(&self, name: &str, args: impl Serialize) -> Result<String, ErrorData> {
        self.setup_exchange(name, args)
            .await
            .map(|v| v.to_string())
            .map_err(|e| ErrorData::invalid_params(format!("The setup tool did not complete: {e}"), None))
    }
    async fn setup_exchange(&self, name: &str, args: impl Serialize) -> Result<Value> {
        ensure!(self.role == Role::Setup, "setup tools unavailable");
        let channel = self.channel.as_ref().context("no setup channel")?;
        let _one = self.edit_queue.lock().await;
        let id = uuid::Uuid::new_v4().to_string();
        let request = channel.join("setup-request.json");
        let result = channel.join("setup-result.json");
        let mut file = tempfile::NamedTempFile::new_in(channel)?;
        serde_json::to_writer(&mut file, &json!({"id": id, "command": name, "args": serde_json::to_value(args)?}))?;
        file.flush()?;
        file.persist_noclobber(&request).context("another setup call is still waiting")?;
        loop {
            match fs::read(&result) {
                Ok(bytes) => {
                    let reply: Value = serde_json::from_slice(&bytes)?;
                    if reply["id"] == id.as_str() {
                        fs::remove_file(&result)?;
                        return Ok(reply["result"].clone());
                    }
                    // Someone else's answer: never ours to consume.
                    bail!("the app answered a different setup call");
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(e) => return Err(e.into()),
            }
        }
    }
}
