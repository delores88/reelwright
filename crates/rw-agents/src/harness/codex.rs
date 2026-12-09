use super::*;
use std::collections::{HashMap, HashSet, VecDeque};

const ELSEWHERE: &str = "Codex reported work for a different film session.";

/// Whether an event is the film thread's own work (true) or a helper's (false); anything else is
/// refused. A helper's turns are its own, so the film's turn is checked on the film's events only.
fn scope(params: &Value, thread: &str, turn: &mut Option<String>, helpers: &Helpers) -> Result<bool> {
    let id = params["turnId"]
        .as_str()
        .or_else(|| params["turn"]["id"].as_str());
    if params["threadId"] != thread {
        ensure!(params["threadId"].as_str().is_some_and(|t| helpers.known.contains(t)), ELSEWHERE);
        ensure!(id.is_some_and(identifier), "Missing Codex turn ID.");
        return Ok(false);
    }
    let id = id.context("Missing Codex turn ID.")?;
    ensure!(
        identifier(id) && turn.as_ref().is_none_or(|v| v == id),
        "Codex reported work for a different turn."
    );
    turn.get_or_insert_with(|| id.to_owned());
    Ok(true)
}

/// The threads Codex started for the film's thread: its helper agents (Codex's multi-agent mode)
/// and theirs. Their work is the film's. Codex names a helper on the thread that started it (a
/// `subAgentActivity` item, or a `collabAgentToolCall`'s receivers), but the helper's own frames
/// can come first. So a frame from a thread not known yet is held while Codex is asked
/// (`thread/read`) which thread started it: one started by the film's thread or by a helper joins,
/// and any other is refused, as before.
#[derive(Default)]
struct Helpers {
    known: HashSet<String>,
    /// `thread/read` requests in flight: request id, thread.
    asked: HashMap<u64, String>,
    /// Threads waiting on their own parent's answer: thread, parent.
    pending: Vec<(String, String)>,
    /// Frames from threads being asked about, in the order they came.
    held: Vec<Value>,
    sent: u64,
}

impl Helpers {
    /// Above the ids the turn's own requests use.
    const FIRST_ASK: u64 = 1000;
    /// More frames than any answer takes to arrive: past it, something is wrong.
    const MOST_HELD: usize = 10_000;

    fn ours(&self, film: &str, t: &str) -> bool {
        t == film || self.known.contains(t)
    }

    /// Take `t` (and any thread waiting on it) as a helper; its held frames are handled next, in order.
    fn add(&mut self, film: &str, t: &str, queue: &mut VecDeque<Value>) {
        let mut adding = vec![t.to_owned()];
        while let Some(t) = adding.pop() {
            if t == film || !identifier(&t) || !self.known.insert(t.clone()) {
                continue;
            }
            let (mine, rest): (Vec<Value>, Vec<Value>) = std::mem::take(&mut self.held).into_iter().partition(|e| e["params"]["threadId"] == t.as_str());
            self.held = rest;
            queue.extend(mine);
            let (children, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|(_, parent)| *parent == t);
            self.pending = rest;
            adding.extend(children.into_iter().map(|(child, _)| child));
        }
    }

    /// The helpers an item from one of the film's threads says it started.
    fn named(&mut self, film: &str, from: &str, item: &Value, queue: &mut VecDeque<Value>) {
        let mut named: Vec<String> = Vec::new();
        if item["type"] == "subAgentActivity" {
            named.extend(item["agentThreadId"].as_str().map(str::to_owned));
        }
        if item["type"] == "collabAgentToolCall" && item["senderThreadId"] == from {
            named.extend(item["receiverThreadIds"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned));
        }
        for t in named {
            self.add(film, &t, queue);
        }
    }

    fn ask(&mut self, s: &Session, t: &str) -> Result<()> {
        ensure!(identifier(t), ELSEWHERE);
        if self.known.contains(t) || self.asked.values().any(|a| a == t) || self.pending.iter().any(|(c, _)| c == t) {
            return Ok(());
        }
        let id = Self::FIRST_ASK + self.sent;
        self.sent += 1;
        s.message(json!({"id": id, "method": "thread/read", "params": {"threadId": t}}))?;
        self.asked.insert(id, t.to_owned());
        Ok(())
    }

    /// Hold a frame from a thread not known yet, and ask Codex whose it is.
    fn hold(&mut self, s: &Session, e: Value, t: &str) -> Result<()> {
        ensure!(self.held.len() < Self::MOST_HELD, ELSEWHERE);
        self.ask(s, t)?;
        self.held.push(e);
        Ok(())
    }

    /// Codex's answer to `thread/read` (true when `e` was one): a thread whose parent is the film's
    /// thread or a helper joins; one whose parent is still being asked about waits for it; any
    /// other is refused.
    fn answer(&mut self, s: &Session, film: &str, e: &Value, queue: &mut VecDeque<Value>) -> Result<bool> {
        let Some(t) = e["id"].as_u64().and_then(|id| self.asked.remove(&id)) else {
            return Ok(false);
        };
        let read = &e["result"]["thread"];
        let parent = read["parentThreadId"].as_str().filter(|p| identifier(p));
        ensure!(e.get("error").is_none() && read["id"] == t.as_str(), ELSEWHERE);
        let Some(parent) = parent else { bail!(ELSEWHERE) };
        if self.ours(film, parent) {
            self.add(film, &t, queue);
        } else if !self.known.contains(&t) {
            self.pending.push((t, parent.to_owned()));
            self.ask(s, parent)?;
        }
        Ok(true)
    }
}

fn approval(
    ui: &mut Turn,
    s: &Session,
    e: &Value,
    thread: &str,
    turn: &mut Option<String>,
    helpers: &Helpers,
) -> Result<()> {
    let p = &e["params"];
    let response=match e["method"].as_str(){
        Some("item/commandExecution/requestApproval"|"item/fileChange/requestApproval")=>{
            scope(p,thread,turn,helpers)?;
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
    let mut helpers = Helpers::default();
    // Held frames whose thread turned out to be a helper, handled before new ones.
    let mut queue = VecDeque::new();
    loop {
        let e = match queue.pop_front() {
            Some(e) => e,
            None => ui.frame(&s)?,
        };
        if e.get("method").is_none() && helpers.answer(&s, &thread, &e, &mut queue)? {
            continue;
        }
        // Work from a thread not known yet waits until Codex says who started it.
        let work = e.get("id").is_some() && e.get("method").is_some()
            || matches!(e["method"].as_str(), Some("turn/started" | "item/started" | "item/completed" | "turn/completed"));
        if work && let Some(t) = e["params"]["threadId"].as_str().filter(|t| !helpers.ours(&thread, t)) {
            let t = t.to_owned();
            helpers.hold(&s, e, &t)?;
            continue;
        }
        if e.get("id").is_some() {
            if e.get("method").is_some() {
                approval(ui, &s, &e, &thread, &mut active, &helpers)?;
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
            Some("turn/started") => {
                scope(p, &thread, &mut active, &helpers)?;
            }
            Some("item/started" | "item/completed") => {
                let own = scope(p, &thread, &mut active, &helpers)?;
                let item = &p["item"];
                if let Some(from) = p["threadId"].as_str() {
                    helpers.named(&thread, from, item, &mut queue);
                }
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
                } else if own && e["method"] == "item/completed" && kind == "agentMessage" {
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
                // A helper's turn ends inside the film's; the film's own ends the film turn.
                if !scope(p, &thread, &mut active, &helpers)? {
                    continue;
                }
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
