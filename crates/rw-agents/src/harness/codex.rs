use super::*;

fn scope(params: &Value, thread: &str, turn: &mut Option<String>) -> Result<()> {
    ensure!(
        params["threadId"] == thread,
        "Codex reported work for a different film session."
    );
    let id = params["turnId"]
        .as_str()
        .or_else(|| params["turn"]["id"].as_str())
        .context("Missing Codex turn ID.")?;
    ensure!(
        identifier(id) && turn.as_ref().is_none_or(|v| v == id),
        "Codex reported work for a different turn."
    );
    turn.get_or_insert_with(|| id.to_owned());
    Ok(())
}

fn approval(
    ui: &mut Turn,
    s: &Session,
    e: &Value,
    thread: &str,
    turn: &mut Option<String>,
) -> Result<()> {
    let p = &e["params"];
    let response=match e["method"].as_str(){
        Some("item/commandExecution/requestApproval"|"item/fileChange/requestApproval")=>{
            scope(p,thread,turn)?;
            let (tool, action) = if e["method"]=="item/commandExecution/requestApproval" {
                let mut action=p["command"].as_str().map(str::to_owned);
                if let Some(text)=&mut action {
                    for k in ["cwd","reason","networkApprovalContext","additionalPermissions"] {
                        if !p[k].is_null() { text.push_str(&format!("\n{k}: {}",p[k])); }
                    }
                }
                ("Shell",action)
            } else {
                ("File change",p["reason"].as_str().map(|reason| format!("{reason}\nRequested file access: {}",p["grantRoot"])))
            };
            let allow=match action {Some(a)=>ui.decide(tool,&a)?,None=>false};
            json!({"decision":if allow {"accept"} else {"decline"}})
        }
        Some("item/permissions/requestApproval")=>json!({"permissions":{},"scope":"turn"}),
        Some("mcpServer/elicitation/request")=>json!({"action":"decline","content":null}),
        _=>return s.message(json!({"id":e["id"],"error":{"code":-32601,"message":"Unavailable in this film session."}})),
    };
    s.message(json!({"id":e["id"],"result":response}))
}

fn sandbox(start: &Value) -> Result<Option<Value>> {
    let policy = &start["sandbox"];
    match policy["type"].as_str() {
        Some("readOnly") => Ok(None),
        // Keep the user's read-only scope and deny rules whenever the provider
        // has already constrained this thread. Cap broader launch profiles.
        Some("workspaceWrite") => {
            let mut bounded = policy.clone();
            bounded["writableRoots"] = json!([]);
            bounded["excludeTmpdirEnvVar"] = json!(true);
            bounded["excludeSlashTmp"] = json!(true);
            Ok(Some(bounded))
        }
        Some("dangerFullAccess") => Ok(Some(json!({"type":"workspaceWrite","writableRoots":[],
            "networkAccess":false,"excludeTmpdirEnvVar":true,"excludeSlashTmp":true}))),
        _ => bail!("This Codex configuration cannot establish a film-folder sandbox."),
    }
}

pub(super) fn run(ui: &mut Turn, exe: &Path, prompt: &str) -> Result<String> {
    let mut args: Vec<OsString> = [
        "app-server",
        "-c",
        r#"forced_login_method="chatgpt""#,
        "-c",
        r#"model_provider="openai""#,
    ]
    .map(Into::into)
    .to_vec();
    // Setup chats: the setup tools (rw-agent-mcp --setup-channel), approved, with a long wait for
    // a "Your turn" card. Codex keeps its own tools otherwise; film chats get none of this.
    if let Some((engine, channel)) = ui.setup_engine() {
        let mut config = vec![
            format!("mcp_servers.reelwright.command={}", serde_json::to_string(&engine)?),
            format!("mcp_servers.reelwright.args={}", json!(["mcp", "--setup-channel", channel])),
            format!("mcp_servers.reelwright.env={{RW_SETUP_TOKEN={}}}", serde_json::to_string(&ui.setup_token())?),
            format!("mcp_servers.reelwright.enabled_tools={}", json!(SETUP_TOOLS)),
            "mcp_servers.reelwright.tool_timeout_sec=86400".to_owned(),
        ];
        config.extend(SETUP_TOOLS.iter().map(|t| format!("mcp_servers.reelwright.tools.{t}.approval_mode=\"approve\"")));
        for c in config {
            args.extend(["-c".into(), c.into()]);
        }
    }
    let mut s = ui.spawn(exe, &args)?;
    s.rpc_checked(
        1,
        "initialize",
        json!({"clientInfo":{"name":"reelwright","version":env!("CARGO_PKG_VERSION")}}),
        &mut || ui.check(),
    )?;
    s.message(json!({"method":"initialized"}))?;
    super::super::check_codex_checked(&s, &mut || ui.check())?;
    let mut setup = json!({});
    if let Some(model) = &ui.model {
        setup["model"] = json!(model);
    }
    let method = if let Some(id) = &ui.resume {
        setup["threadId"] = json!(id);
        "thread/resume"
    } else {
        setup["cwd"] = json!(ui.film);
        "thread/start"
    };
    let start = s.rpc_checked(3, method, setup, &mut || ui.check())?;
    let thread = start["thread"]["id"]
        .as_str()
        .context("Missing Codex conversation ID.")?
        .to_owned();
    let dir = start["cwd"]
        .as_str()
        .context("Missing Codex thread folder.")?;
    ensure!(
        std::fs::canonicalize(dir)? == std::fs::canonicalize(&ui.film)?,
        "That Codex conversation belongs to a different folder."
    );
    // Bypass (the user's choice): full access and no approval requests, as Codex itself allows.
    let policy = if ui.bypass { Some(json!({"type":"dangerFullAccess"})) } else { sandbox(&start)? };
    ui.started(&thread)?;
    // Name the thread after the Reelwright chat: Codex's own apps (the phone included) list it so.
    if let Some(title) = &ui.title {
        let _ = s.rpc_checked(5, "thread/name/set", json!({"threadId": thread, "name": format!("Reelwright · {title}")}), &mut || ui.check());
    }
    let mut params =
        json!({"threadId":thread,"input":[{"type":"text","text":format!("{}\n\n{prompt}", ui.guide())}]});
    if let Some(policy) = policy {
        params["sandboxPolicy"] = policy;
    }
    if ui.bypass {
        params["approvalPolicy"] = json!("never");
    } else if ui.setup {
        // Setup chats: Codex's strictest policy that still runs the (pre-approved) setup tools.
        // It asks before every command except the read-only ones Codex itself trusts (ls, cat,
        // ...), which it runs without a card: a known limit (docs/SOCIAL-SETUP.md §7).
        params["approvalPolicy"] = json!("untrusted");
    }
    if let Some(effort) = &ui.effort {
        params["effort"] = json!(effort);
    }
    s.message(json!({"id":4,"method":"turn/start","params":params}))?;
    let mut active = None;
    let mut limit = None;
    loop {
        let e = ui.frame(&s)?;
        if e.get("id").is_some() {
            if e.get("method").is_some() {
                approval(ui, &s, &e, &thread, &mut active)?;
                continue;
            }
            if e["id"] == 4 {
                if let Some(error) = e.get("error") {
                    super::super::codex_error(error)?;
                    bail!("Codex declined the film turn configuration.");
                }
                let id = e["result"]["turn"]["id"]
                    .as_str()
                    .context("Missing started Codex turn.")?;
                ensure!(
                    identifier(id) && active.as_ref().is_none_or(|v| v == id),
                    "Codex returned a different turn."
                );
                active = Some(id.to_owned());
            }
            continue;
        }
        let p = &e["params"];
        match e["method"].as_str() {
            Some("turn/started") => scope(p, &thread, &mut active)?,
            Some("item/started" | "item/completed") => {
                scope(p, &thread, &mut active)?;
                let item = &p["item"];
                let kind = item["type"].as_str().unwrap_or("Tool");
                if e["method"] == "item/started"
                    && matches!(
                        kind,
                        "commandExecution"
                            | "fileChange"
                            | "mcpToolCall"
                            | "imageGeneration"
                            | "webSearch"
                    )
                {
                    let action = item["command"]
                        .as_str()
                        .or_else(|| item["tool"].as_str())
                        .unwrap_or(kind);
                    ui.emit("activity", json!({"tool":kind,"action":action}))?;
                } else if e["method"] == "item/completed" && kind == "agentMessage" {
                    if let Some(text) = item["text"].as_str().filter(|s| !s.is_empty()) {
                        ui.emit("message", json!({"text":text}))?;
                    }
                }
            }
            Some("error") if p["threadId"] == thread => {
                if let Some(found) = ProviderLimit::error("codex", &p["error"]) {
                    limit = Some(found);
                }
            }
            Some("turn/completed") => {
                scope(p, &thread, &mut active)?;
                if p["turn"]["status"] != "completed" {
                    if let Some(l) = ProviderLimit::error("codex", &p["turn"]["error"]).or(limit) {
                        return Err(l.into());
                    }
                    bail!("Codex stopped before completing the film turn.");
                }
                s.finish(Ok(()), &mut || ui.check())?;
                return Ok(thread);
            }
            _ => (),
        }
    }
}
