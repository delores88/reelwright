use super::*;
use std::collections::{HashMap, HashSet, VecDeque};

/// What a chat says when Codex's messages don't fit together (a step with no reply number, or one
/// from a reply that isn't this one): plain words, and what to do.
const UNREADABLE: &str = "Codex answered in a way this Reelwright can't follow, so this reply stopped. Send your message again to carry on; files it already finished are kept.";
const MIXED_UP: &str = "Codex mixed this reply up with another one, so it stopped. Send your message again to carry on; files it already finished are kept.";
const UNSAID: &str = "Codex kept sending work without saying whose it was, so this reply stopped. Send your message again to carry on; files it already finished are kept.";

/// A command as the chat lists it: what it does, where Codex says (a file read, a folder listed or
/// searched), or else the command itself without the shell it runs in. Codex 0.166 names the whole
/// invocation (`"C:\WINDOWS\...\powershell.exe" -Command '...'`), which the chat showed as is.
/// None when Codex doesn't say. An approval card still shows the command exactly as it will run.
fn step(item: &Value) -> Option<String> {
    let steps: Vec<String> = item["commandActions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let said = |k: &str| a[k].as_str().map(str::trim).filter(|v| !v.is_empty());
            let plain = match a["type"].as_str() {
                Some("read") => said("name").or(said("path")).map(|f| format!("Read {f}")),
                Some("listFiles") => Some(said("path").map_or("Listed the files".to_owned(), |p| format!("Listed the files in {p}"))),
                Some("search") => said("query").map(|q| match said("path") {
                    Some(p) => format!("Searched {p} for {q}"),
                    None => format!("Searched for {q}"),
                }),
                _ => None,
            };
            plain.or_else(|| said("command").map(str::to_owned))
        })
        .collect();
    (!steps.is_empty()).then(|| steps.join("\n"))
}

/// Answer a request from a thread that isn't the film's: a question is declined, anything else
/// refused. Its other frames are passed over.
fn decline(s: &Session, e: &Value) -> Result<()> {
    if e.get("id").is_none() || e.get("method").is_none() {
        return Ok(());
    }
    match e["method"].as_str() {
        Some("item/commandExecution/requestApproval" | "item/fileChange/requestApproval") => {
            s.message(json!({"id":e["id"],"result":{"decision":"decline"}}))
        }
        _ => s.message(json!({"id":e["id"],"error":{"code":-32601,"message":"Not this film's conversation."}})),
    }
}

/// Whether an event is the film thread's own work (true) or a helper's (false); anything else is
/// refused. A helper's turns are its own, so the film's turn is checked on the film's events only.
fn scope(params: &Value, thread: &str, turn: &mut Option<String>, helpers: &Helpers) -> Result<bool> {
    let id = params["turnId"]
        .as_str()
        .or_else(|| params["turn"]["id"].as_str());
    if params["threadId"] != thread {
        // Work from a thread not known by now (none named) was held or passed over before here.
        ensure!(params["threadId"].as_str().is_some_and(|t| helpers.known.contains(t)), UNREADABLE);
        ensure!(id.is_some_and(identifier), UNREADABLE);
        return Ok(false);
    }
    let id = id.context(UNREADABLE)?;
    ensure!(identifier(id), UNREADABLE);
    ensure!(turn.as_ref().is_none_or(|v| v == id), MIXED_UP);
    turn.get_or_insert_with(|| id.to_owned());
    Ok(true)
}

/// The threads Codex started for the film's thread: its helper agents (Codex's multi-agent mode)
/// and theirs. Their work is the film's. Codex names a helper on the thread that started it (a
/// `subAgentActivity` item, or a `collabAgentToolCall`'s receivers), but the helper's own frames
/// can come first. So a frame from a thread not known yet is held while Codex is asked
/// (`thread/read`) which thread started it: one started by the film's thread or by a helper joins.
/// Any other isn't the film's: Codex can run threads of its own in the chat's Codex (0.166 tidies
/// its memories in one, with no parent, under the user's own Codex settings; a film chat starts
/// Codex with its memories off, see `run`). The chat's Codex is started for this reply alone, so no
/// other film's work is in it. Their work is never shown, their questions are declined, and the
/// film's turn goes on (0.8.1 stopped it: "Codex reported work for a different film session").
/// They end with the reply: Codex exits as soon as its input closes, and the job ends anything it
/// started.
#[derive(Default)]
struct Helpers {
    known: HashSet<String>,
    /// Threads Codex said none of the film's threads started.
    others: HashSet<String>,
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
            // Named by one of the film's threads after Codex said otherwise: the film's word wins.
            self.others.remove(&t);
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

    /// Take `t` (and any thread waiting on it) as not the film's: its held frames are passed over,
    /// its questions declined.
    fn other(&mut self, s: &Session, t: &str) -> Result<()> {
        let mut leaving = vec![t.to_owned()];
        while let Some(t) = leaving.pop() {
            if self.known.contains(&t) || !self.others.insert(t.clone()) {
                continue;
            }
            let (theirs, rest): (Vec<Value>, Vec<Value>) = std::mem::take(&mut self.held).into_iter().partition(|e| e["params"]["threadId"] == t.as_str());
            self.held = rest;
            for e in &theirs {
                decline(s, e)?;
            }
            let (children, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|(_, parent)| *parent == t);
            self.pending = rest;
            leaving.extend(children.into_iter().map(|(child, _)| child));
        }
        Ok(())
    }

    fn ask(&mut self, s: &Session, t: &str) -> Result<()> {
        if self.known.contains(t) || self.asked.values().any(|a| a == t) || self.pending.iter().any(|(c, _)| c == t) {
            return Ok(());
        }
        let id = Self::FIRST_ASK + self.sent;
        self.sent += 1;
        s.message(json!({"id": id, "method": "thread/read", "params": {"threadId": t}}))?;
        self.asked.insert(id, t.to_owned());
        Ok(())
    }

    /// Hold a frame from a thread not known yet, and ask Codex whose it is; one from a thread that
    /// isn't the film's is passed over.
    fn hold(&mut self, s: &Session, e: Value, t: &str) -> Result<()> {
        if self.others.contains(t) || !identifier(t) {
            return decline(s, &e);
        }
        ensure!(self.held.len() < Self::MOST_HELD, UNSAID);
        self.ask(s, t)?;
        self.held.push(e);
        Ok(())
    }

    /// Codex's answer to `thread/read` (true when `e` was one): a thread whose parent is the film's
    /// thread or a helper joins; one whose parent is still being asked about waits for it; any
    /// other (no parent, a parent that isn't the film's, or no answer about it) isn't the film's.
    fn answer(&mut self, s: &Session, film: &str, e: &Value, queue: &mut VecDeque<Value>) -> Result<bool> {
        let Some(t) = e["id"].as_u64().and_then(|id| self.asked.remove(&id)) else {
            return Ok(false);
        };
        let read = &e["result"]["thread"];
        let parent = read["parentThreadId"]
            .as_str()
            .filter(|p| e.get("error").is_none() && read["id"] == t.as_str() && identifier(p));
        match parent {
            Some(p) if self.ours(film, p) => self.add(film, &t, queue),
            Some(p) if !self.others.contains(p) => {
                if !self.known.contains(&t) {
                    self.pending.push((t, p.to_owned()));
                    self.ask(s, p)?;
                }
            }
            _ => self.other(s, &t)?,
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
        _ => bail!("Codex is set up on this computer in a way Reelwright can't keep inside the film's folder, so it didn't start. Use Claude for this chat, or set Codex's sandbox back to its default."),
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
    } else {
        // Film chats: Codex's memories are off for the reply. With them on, Codex tidies them as it
        // starts, in a thread of its own (in its memories folder, under the user's own Codex
        // settings) that the chat doesn't show and the film can't undo; `features.memories` stops
        // that for this run (`memories.generate_memories` alone doesn't: 0.166 still started the
        // thread). `memories.generate_memories` keeps the film's own thread out of the memories
        // the user's own Codex makes later. Their Codex settings are left as they are. 0.153 and
        // 0.166 take both keys; a Codex that doesn't know a key starts anyway.
        for c in ["features.memories=false", "memories.generate_memories=false"] {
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
    let thread = start["thread"]["id"].as_str().context(UNREADABLE)?.to_owned();
    let dir = start["cwd"].as_str().context(UNREADABLE)?;
    ensure!(
        std::fs::canonicalize(dir)? == std::fs::canonicalize(&ui.film)?,
        "This chat's Codex conversation was started in another folder (was the film moved?), so it can't go on here. Start a new chat in this film."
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
                    bail!("Codex refused this reply's settings. Choose another model or effort and send your message again.");
                }
                let id = e["result"]["turn"]["id"].as_str().context(UNREADABLE)?;
                ensure!(identifier(id), UNREADABLE);
                ensure!(active.as_ref().is_none_or(|v| v == id), MIXED_UP);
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
                    let action = step(item)
                        .or_else(|| item["command"].as_str().or_else(|| item["tool"].as_str()).map(str::to_owned))
                        .unwrap_or_else(|| kind.to_owned());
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
                    bail!("Codex ended this reply before finishing it. Send your message again to carry on; files it already finished are kept.");
                }
                s.finish(Ok(()), &mut || ui.check())?;
                return Ok(thread);
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command as Codex 0.166 sends it (from a real chat's log): the whole PowerShell invocation,
    /// and what it does. The chat lists what it does, one line each; the shell is gone.
    #[test]
    fn a_step_is_what_the_command_does_not_the_shell_it_runs_in() {
        let item = json!({"type":"commandExecution","id":"exec-1","status":"inProgress","cwd":"C:/films/a",
            "command":r#""C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe" -Command 'Get-Content -Raw brief.md; rg -n exposure edit/timeline.json'"#,
            "commandActions":[
                {"type":"read","command":"Get-Content -Raw brief.md","name":"brief.md","path":"C:/films/a/brief.md"},
                {"type":"search","command":"rg -n exposure edit/timeline.json","query":"exposure","path":"edit/timeline.json"},
                {"type":"listFiles","command":"Get-ChildItem -Force"},
                {"type":"unknown","command":"ffprobe -v error assets/a.mp4"}]});
        assert_eq!(
            step(&item).as_deref(),
            Some("Read brief.md\nSearched edit/timeline.json for exposure\nListed the files\nffprobe -v error assets/a.mp4")
        );
        // Codex says nothing about it (older Codex): the caller shows the command as sent.
        assert_eq!(step(&json!({"type":"commandExecution","command":"make a preview"})), None);
        assert_eq!(step(&json!({"type":"commandExecution","command":"x","commandActions":[]})), None);
    }
}
