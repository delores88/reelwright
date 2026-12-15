//! Read the signed-in CLI's picker metadata without starting a content turn.
use crate::session::{Session, check_claude, check_codex};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::OsString,
    path::Path,
    time::{Duration, Instant},
};

fn catalog(provider: &str, source: &str, stale: bool, models: Vec<Value>) -> Value {
    json!({"provider":provider,"source":source,"may_be_out_of_date":stale,"models":models})
}

fn fallback(provider: &str) -> Value {
    // Older signed-in CLIs can lack a picker endpoint. Never invent level support, and never name a
    // model the CLI didn't: Claude Code's own "default" alias, and no Codex model (Auto leaves the
    // choice to Codex's own default).
    let models = match provider {
        "claude" => vec![json!({"id":"default","display_name":"Claude Code default","effort_levels":[],"effort_levels_known":false})],
        _ => vec![],
    };
    catalog(provider, "fallback", true, models)
}

fn model(provider: &str, row: &Value) -> Result<Value> {
    let (id, display, levels, default) = match provider {
        "claude" => (
            &row["value"],
            &row["displayName"],
            row.get("supportedEffortLevels"),
            row.get("defaultEffortLevel"),
        ),
        _ => (
            &row["id"],
            &row["displayName"],
            row.get("supportedReasoningEfforts")
                .or_else(|| row.get("supported_reasoning_levels")),
            row.get("defaultReasoningEffort"),
        ),
    };
    let id = id
        .as_str()
        .filter(|s| !s.is_empty())
        .context("provider returned a model without an ID")?;
    let display = display.as_str().unwrap_or(id);
    let mut efforts = vec![];
    let mut descriptions = serde_json::Map::new();
    if let Some(levels) = levels {
        for item in levels
            .as_array()
            .context("invalid provider effort metadata")?
        {
            let effort = item
                .as_str()
                .or_else(|| item["reasoningEffort"].as_str())
                .or_else(|| item["effort"].as_str())
                .context("missing provider effort name")?;
            efforts.push(effort);
            if let Some(description) = item.get("description").and_then(Value::as_str) {
                descriptions.insert(effort.to_owned(), json!(description));
            }
        }
    }
    let known = levels.is_some() || (provider == "claude" && row["supportsEffort"] == false);
    let mut answer =
        json!({"id":id,"display_name":display,"effort_levels":efforts,"effort_levels_known":known});
    if !descriptions.is_empty() {
        answer["effort_descriptions"] = Value::Object(descriptions);
    }
    if let Some(description) = row["description"].as_str() {
        answer["description"] = json!(description);
    }
    if let Some(effort) = default.and_then(Value::as_str) {
        answer["default_effort"] = json!(effort);
    }
    if let Some(resolved) = row["resolvedModel"].as_str() {
        answer["resolved_id"] = json!(resolved);
    }
    if let Some(default) = row["isDefault"].as_bool() {
        answer["is_default"] = json!(default);
    }
    Ok(answer)
}

pub fn list_models(provider: &str, executable: &Path) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    let end = Instant::now() + Duration::from_secs(45);
    match provider {
        "claude" => {
            check_claude(executable, dir.path(), end)?;
            let args = [
                "-p",
                "--restricted",
                "--strict-mcp-config",
                "--mcp-config",
                r#"{"mcpServers":{}}"#,
                "--tools",
                "",
                "--permission-mode",
                "dontAsk",
                "--permission-prompts",
                "none",
                "--disable-slash-commands",
                "--no-chrome",
                "--no-session-persistence",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
            ]
            .map(OsString::from);
            let session = Session::spawn(executable, &args, dir.path(), end)?;
            session.message(json!({"type":"control_request","request_id":"rw-models","request":{"subtype":"initialize","hooks":{}}}))?;
            loop {
                let msg = session.event()?;
                if msg["type"] != "control_response" || msg["response"]["request_id"] != "rw-models"
                {
                    continue;
                }
                let response = &msg["response"];
                ensure!(
                    response["subtype"] == "success",
                    "Claude refused the metadata request"
                );
                let Some(rows) = response["response"].get("models") else {
                    return Ok(fallback(provider));
                };
                let models = rows
                    .as_array()
                    .context("invalid Claude model list")?
                    .iter()
                    .map(|r| model(provider, r))
                    .collect::<Result<_>>()?;
                return Ok(catalog(
                    provider,
                    "claude.stream-json.initialize",
                    false,
                    models,
                ));
            }
        }
        "codex" => {
            let args = [
                "--no-daemon",
                "app-server",
                "--listen",
                "stdio://",
                "-c",
                r#"forced_login_method="chatgpt""#,
                "-c",
                r#"model_provider="openai""#,
                "-c",
                r#"approval_policy="never""#,
                "-c",
                r#"sandbox_mode="read-only""#,
                "-c",
                r#"web_search="disabled""#,
            ]
            .map(OsString::from);
            let init = json!({"clientInfo":{"name":"reelwright","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}});
            let mut session = Session::spawn(executable, &args, dir.path(), end)?;
            if let Err(e) = session.rpc(1, "initialize", init.clone()) {
                // Codex 0.153 has no `--no-daemon` (its app-server never uses the shared daemon unless
                // asked): it refuses the option (exit code 2), and the model menu had no Codex models.
                // Started again without it.
                if session.exited() != Some(2) {
                    return Err(e);
                }
                session = Session::spawn(executable, &args[1..], dir.path(), end)?;
                session.rpc(1, "initialize", init)?;
            }
            session.message(json!({"method":"initialized"}))?;
            check_codex(&session)?;
            let mut cursor = Value::Null;
            let mut seen = HashSet::new();
            let mut models = Vec::new();
            for id in 10..110 {
                session.message(json!({"id":id,"method":"model/list","params":{"limit":100,"includeHidden":false,"cursor":cursor}}))?;
                let page = loop {
                    let event = session.event()?;
                    ensure!(
                        event.get("method").is_none() || event.get("id").is_none(),
                        "unexpected provider request during discovery"
                    );
                    if event["id"] != id {
                        continue;
                    }
                    if event["error"]["code"] == -32601 && models.is_empty() {
                        return Ok(fallback(provider));
                    }
                    ensure!(
                        event.get("error").is_none(),
                        "Codex refused the model list request"
                    );
                    break event["result"].clone();
                };
                for row in page["data"]
                    .as_array()
                    .context("invalid Codex model list")?
                {
                    if row["hidden"] != true {
                        models.push(model(provider, row)?);
                    }
                }
                let Some(next) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
                    return Ok(catalog(
                        provider,
                        "codex.app-server.model/list",
                        false,
                        models,
                    ));
                };
                ensure!(seen.insert(next.to_owned()), "repeated Codex model page");
                cursor = json!(next);
            }
            bail!("Codex model list exceeded the pagination limit")
        }
        _ => bail!("unknown provider"),
    }
}
