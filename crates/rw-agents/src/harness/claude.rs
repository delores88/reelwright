use super::*;

/// What a chat says when Claude's messages don't fit together: plain words, and what to do.
const UNREADABLE: &str = "Claude answered in a way this Reelwright can't follow, so this reply stopped. Send your message again to carry on; files it already finished are kept.";

fn arguments(turn: &Turn) -> Vec<OsString> {
    // Keep the provider's actual deny/ask rules and permission mode in both
    // modes. Native ask rules are evaluated before any allow rule, even for ls.
    let mut args = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-prompts",
        "host",
        "--permission-prompt-tool",
        "stdio",
        "--tools",
        "Bash,PowerShell,Read,Edit,Write,Glob,Grep",
        "--disable-slash-commands",
        "--no-chrome",
        "--strict-mcp-config",
        "--mcp-config",
        r#"{"mcpServers":{}}"#,
    ]
    .map(OsString::from)
    .to_vec();
    args.extend(["--append-system-prompt".into(), turn.guide().into()]);
    if turn.setup {
        // Setup chats get Claude Code's browser integration (Claude in Chrome) instead of
        // --no-chrome, and the web tools to check the platforms' live pages. Film chats keep
        // --no-chrome and the film tool list.
        for a in args.iter_mut() {
            if a == "--no-chrome" {
                *a = "--chrome".into();
            } else if a == "Bash,PowerShell,Read,Edit,Write,Glob,Grep" {
                *a = "Bash,PowerShell,Read,Edit,Write,Glob,Grep,WebFetch,WebSearch".into();
            }
        }
        // The setup tools (rw-agent-mcp --setup-channel), and only them: pre-approved here, since
        // none returns a secret, and the ones that act for the user ask in Reelwright itself:
        // connect_start opens the sign-in page only after the user's Confirm on a card, and
        // replacing a stored registration or secret needs the same.
        if let Some((engine, channel)) = turn.setup_engine() {
            let config = json!({"mcpServers":{"reelwright":{"command":engine,"args":["mcp","--setup-channel",channel],
                "env":{"RW_SETUP_TOKEN":turn.setup_token()},"timeout":86_400_000}}});
            if let Some(at) = args.iter().position(|a| a == r#"{"mcpServers":{}}"#) {
                args[at] = config.to_string().into();
            }
            let allowed: Vec<String> = SETUP_TOOLS.iter().map(|t| format!("mcp__reelwright__{t}")).collect();
            args.extend(["--allowedTools".into(), allowed.join(",").into()]);
        }
    }
    if turn.bypass {
        // The user chose to bypass all permissions, as Claude Code itself allows: no approval prompts,
        // and no permission requests routed to the host at all, so the session never waits on one.
        args.retain(|a| a != "--permission-prompts" && a != "host" && a != "--permission-prompt-tool" && a != "stdio");
        args.extend(["--permission-mode", "bypassPermissions"].map(Into::into));
    }
    // Manual, and every setup chat: Claude asks before every Bash and PowerShell command,
    // whatever allow rules the user's own settings hold.
    if turn.manual || turn.setup {
        args.extend(
            [
                "--settings",
                r#"{"permissions":{"ask":["Bash","PowerShell"]}}"#,
            ]
            .map(Into::into),
        );
    }
    for (key, val) in [
        ("--resume", &turn.resume),
        ("--model", &turn.model),
        ("--effort", &turn.effort),
    ] {
        if let Some(v) = val {
            args.extend([OsString::from(key), v.into()]);
        }
    }
    args
}

fn request(turn: &mut Turn, s: &Session, frame: &Value) -> Result<()> {
    let id = frame["request_id"]
        .as_str()
        .context(UNREADABLE)?;
    let r = &frame["request"];
    let tool = r["tool_name"].as_str().unwrap_or("");
    let response = if r["subtype"] != "can_use_tool" {
        json!({"subtype":"error","request_id":id,"error":"Unsupported film session control."})
    } else {
        let command = match tool {
            "Bash" | "PowerShell" => r["input"]["command"].as_str().map(str::to_owned),
            "Read" | "Edit" | "Write" | "Glob" | "Grep" => {
                Some(serde_json::to_string(&r["input"])?)
            }
            // Setup chats: the browser, the web tools and the setup tools ask like any other step.
            _ if turn.setup && !tool.is_empty() => Some(format!("{tool} {}", serde_json::to_string(&r["input"])?)),
            _ => None,
        };
        let allow = if let Some(c) = command {
            turn.decide(tool, &c)?
        } else {
            false
        };
        let decision = if allow {
            json!({"behavior":"allow","updatedInput":r["input"]})
        } else {
            json!({"behavior":"deny","message":"The action was declined."})
        };
        json!({"subtype":"success","request_id":id,"response":decision})
    };
    s.message(json!({"type":"control_response","response":response}))
}

/// A step in a few words, for the film's history: a command as it ran, the file a Read, Edit
/// or Write touched (0.9.2: it was only "Write", so the history couldn't say which file), the
/// pattern a search used; the tool's name when there is nothing more to say.
fn step(tool: &str, input: &Value) -> String {
    let s = match tool {
        "Bash" | "PowerShell" => input["command"].as_str(),
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => input["file_path"].as_str().or(input["notebook_path"].as_str()),
        "Glob" | "Grep" => input["pattern"].as_str(),
        _ => input["command"].as_str(),
    };
    s.filter(|s| !s.trim().is_empty()).unwrap_or(tool).to_owned()
}

pub(super) fn run(turn: &mut Turn, exe: &Path, prompt: &str) -> Result<String> {
    let probe = turn.spawn(exe, &["--restricted", "auth", "status"].map(Into::into))?;
    super::super::check_claude_status(probe, &mut || turn.check())?;
    let mut s = turn.spawn(exe, &arguments(turn))?;
    s.message(json!({"type":"user","message":{"role":"user","content":prompt}}))?;
    let mut id = None;
    let mut last_text = None;
    let mut limit = None;
    loop {
        let e = turn.frame(&s)?;
        if let Some(current) = ProviderLimit::claude(&e) {
            if e["type"] == "assistant" {
                limit = Some(current);
                continue;
            }
            return Err(current.fallback(limit).into());
        }
        match e["type"].as_str() {
            Some("system") if e["subtype"] == "init" => {
                let session_id = e["session_id"]
                    .as_str()
                    .context(UNREADABLE)?;
                ensure!(id.is_none(), "Claude mixed this reply up with another one, so it stopped. Send your message again to carry on; files it already finished are kept.");
                turn.started(session_id)?;
                id = Some(session_id.to_string());
            }
            Some("control_request") => request(turn, &s, &e)?,
            Some("assistant") => {
                for block in e["message"]["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str() {
                        Some("text") => {
                            if let Some(t) = block["text"].as_str().filter(|s| !s.is_empty()) {
                                turn.emit("message", json!({"text":t}))?;
                                last_text = Some(t.to_owned());
                            }
                        }
                        Some("tool_use") => {
                            let tool = block["name"].as_str().unwrap_or("Tool");
                            turn.emit("activity",json!({"tool":tool,"action":step(tool, &block["input"])}))?;
                        }
                        _ => (),
                    }
                }
            }
            Some("result") => {
                if e["is_error"] == true || e["subtype"] != "success" {
                    if let Some(limit) = limit {
                        return Err(limit.into());
                    }
                    let said = [e["result"].as_str().unwrap_or(""), last_text.as_deref().unwrap_or("")].join(" ");
                    if let Some((code, words)) = claude_model_refusal(&said, turn.model.as_deref()) {
                        return Err(Refusal::says(code, words));
                    }
                    bail!("Claude ended this reply before finishing it. Send your message again to carry on; files it already finished are kept.");
                }
                let id = id.context(UNREADABLE)?;
                ensure!(
                    e["session_id"] == id,
                    "Claude mixed this reply up with another one, so it stopped. Send your message again to carry on; files it already finished are kept."
                );
                if let Some(t) = e["result"]
                    .as_str()
                    .filter(|t| !t.is_empty() && Some(*t) != last_text.as_deref())
                {
                    turn.emit("message", json!({"text":t}))?;
                }
                // One Studio process owns exactly one turn. Close the inbound
                // stream and verify the provider exited before reporting success.
                s.finish(Ok(()), &mut || turn.check())?;
                return Ok(id);
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The history says which file a step wrote and which command it ran (0.9.2).
    #[test]
    fn a_step_names_its_file_or_command() {
        assert_eq!(step("Write", &json!({"file_path": "edit/timeline.json", "content": "{}"})), "edit/timeline.json");
        assert_eq!(step("Edit", &json!({"file_path": "edit/timeline.json"})), "edit/timeline.json");
        assert_eq!(step("Bash", &json!({"command": "rw timeline joins ."})), "rw timeline joins .");
        assert_eq!(step("Grep", &json!({"pattern": "lut"})), "lut");
        assert_eq!(step("Write", &json!({})), "Write");
    }
}
