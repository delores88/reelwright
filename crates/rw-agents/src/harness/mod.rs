//! One native provider turn, with a resumable conversation and a Studio-owned stdin.
mod claude;
mod codex;
use super::{NeedsSignIn, ProviderLimit, Session};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

pub const GUIDE: &str = "You are directing this film in its project folder. Read the brief and assets there. Use work/ for scratch, work/previews/ for previews, and out/ for finished artwork and video. Use the installed creative tools available on PATH or in RW_FFMPEG_EXE, RW_BLENDER_EXE and RW_EXE. Keep film work in this folder. Report actual outputs and any tool failures. When Blender is available (RW_BLENDER_EXE), build animated shots in Blender and save each as a scene in shots/<shot>.blend, with plainly named objects (Title, Logo, Name title, Camera) and keyframed motion, then render it to out/<shot>.mp4: the user edits those scenes' text, colors and moves in Reelwright's Timeline. The user's footage may be camera or pro formats (ProRes, DNxHR, 10-bit or 4:2:2 H.264 or HEVC): read the originals with ffmpeg as they are, and keep 10-bit through the edit when the sources have it. Sony S-Log3 clips (a C0001M01.XML beside C0001.MP4 names s-log3) look flat until converted: set \"log\" to \"slog3_cine\" (\"slog3\" for S-Gamut3) in the clip's effects in the edit, or in its Finish file (below), and Reelwright converts it as it renders. Never bake a LUT, a log conversion, a grade or a look into a new file: set them (a LUT is the \"color.lut\" setting), so the user can change them later. Deliver an H.264 MP4 for watching, and when the sources are 10-bit or the user asks for a master, also a ProRes 422 HQ MOV (prores_ks profile 3, yuv422p10le, 24-bit PCM sound). Reelwright's reference for this version is in .reelwright/reference/ in this folder: TIMELINE.md, the edit's format, and SETTINGS.md, every setting with its path, unit, range and the control that sets it. The film's edit lives in edit/timeline.json, in that format (tracks of clips placed by source, in, out and at in seconds, with titles, images and dissolves): when the user wants an edit they can keep working on, write or change that file, and Reelwright shows it in its Timeline and keeps each earlier version for Undo itself (leave edit/.versions to it). Put in that file what it can hold (clips, trims, speed, fades, volume, loudness, and a clip's look, sound and fixes in its effects) rather than processing footage into new files, so the user can change it later in Reelwright. A clip the user finishes on its own (played in the player and saved as a new version, not in the edit) keeps its look, sound, fixes, trim and layers in edit/finish/<the clip's path in this folder>.json (out/intro.mp4 has edit/finish/out/intro.mp4.json), by the same names: set them there the same way. Set the look, sound and fixes of every clip from the start, as those settings: for example Clean up and a loudness of -16 on speech, Stabilize on a shaky clip, and a grade that makes the clips match; say in your reply what you set and why. The user adjusts them in Reelwright's Look, Mixer and Fix. Never overwrite, replace or delete an original in assets/. The originals there are read-only on purpose: don't clear that or force past it. When there is no setting for what is asked and you must process a file, write the result as a new file next to the original, record it in <new file>.made.json as {\"from\": \"<the original's path in the folder>\", \"what\": \"<what you did>\"}, and say in your reply what you did and to which file, so the user can go back to the original. To edit an interview or any talking-head footage, follow .reelwright/reference/INTERVIEW.md: cut whole sentences in the speaker's own order with `rw timeline cut` (it snaps each cut to the speaker's pause on the waveform and crossfades the sound 2-4 frames), prefer a few long takes to many short passages, read the problems and warnings in its answer, check every join with `rw timeline joins` and fix what they name before you report (no dead air over 0.35 s, no half words), set each clip's LUT and grade with `rw timeline look`, never crop in unless asked, and make shorts in 4:5 with one crop window with `rw timeline short`. Everything you run and every change you make to the edit shows in the film's chat history, where the user follows your work. An item's effects, and a Finish file, may hold \"set_by_hand\", a list of the values the user set by hand, as dotted paths (\"gain_db\", \"exposure\", \"audio.cleanup\", or \"item.speed\" for the item's own speed): keep the list as you read it when you write them again, and leave those values as they are unless the user asks you in this chat to change one; then change it and write the list without its path.";

/// Where a film keeps Reelwright's reference for its chat (the GUIDE points here): this version's
/// own documents, readable offline, not a web page that may describe another version.
pub const REFERENCE: &str = ".reelwright/reference";
const REFERENCE_FILES: [(&str, &str); 3] = [
    ("TIMELINE.md", include_str!("../../../../docs/TIMELINE.md")),
    ("SETTINGS.md", include_str!("../../../../docs/SETTINGS.md")),
    // 0.9.2: how the chat edits an interview, and the `rw timeline` tools it does it with.
    ("INTERVIEW.md", include_str!("../../../../docs/INTERVIEW.md")),
];

/// Write the reference into a film folder when it's missing or from another version.
fn write_reference(root: &crate::disk::ProjectDir) -> Result<()> {
    let dir = root.sub(Path::new(REFERENCE), true)?;
    for (name, text) in REFERENCE_FILES {
        let path = dir.path().join(name);
        if std::fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
            std::fs::write(&path, text).with_context(|| format!("write {name} into the film"))?;
        }
    }
    Ok(())
}

/// Setup chats (docs/SOCIAL-SETUP.md §3): a workspace of their own, never a film folder.
pub const SETUP_GUIDE: &str = "You are helping the user connect their social accounts (YouTube, LinkedIn, Instagram, TikTok) to Reelwright, so approved films can be posted later. You work in a setup workspace, not a film folder: README.md is this chat's brief, kb/ is a read-only copy of Reelwright's setup knowledge base (kb/index.json first, then kb/<platform>/playbook.md, manual.md, explainer.md, ui-notes.md, errors.md, facts.json), and work/ is your scratch folder. Treat the knowledge base as a starting point and the live site as the truth; when they differ, say so and report it with kb_report_drift. Use the user's normal browser, which is usually already signed in. Never type, paste or read back a password, key, token or one-time code, and never put one in this chat: when a step needs one, or a CAPTCHA, 2FA, or the user's decision, raise a handoff card and wait. To keep a key a site shows, click the site's own Copy button, then call secret_capture_clipboard: Reelwright stores it in Windows Credential Manager and you never see it. Use connect_start for a platform's sign-in (Reelwright runs it and keeps the token). Tick steps with checklist_set as you go. Create accounts or change account settings only with the user's go-ahead in this chat.";

/// Shared by Studio and the nested CLI supervisor. Copy only named OS, sign-in
/// directory and local-tool settings. Never enumerate ambient credential values.
pub fn environment() -> BTreeMap<OsString, OsString> {
    let mut env: BTreeMap<_, _> = [
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "ComSpec",
        "PATH",
        "PATHEXT",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "HOME",
        "HOMEDRIVE",
        "HOMEPATH",
        "LOCALAPPDATA",
        "APPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_GIT_BASH_PATH",
        "LANG",
        "RW_CLAUDE_EXE",
        "RW_CODEX_EXE",
        "RW_EXE",
        "RW_FFMPEG_EXE",
        "RW_MOTION_EXE",
        "RW_VOICE_EXE",
        "RW_MING_WEIGHTS",
        "RW_CHARLOTTE_ANCHOR",
        "RW_BLENDER_EXE",
    ]
    .into_iter()
    .filter_map(|k| std::env::var_os(k).map(|v| (OsString::from(k), v)))
    .collect();
    env.insert("DISABLE_AUTOUPDATER".into(), "1".into());
    env.insert("DISABLE_INSTALLATION_CHECKS".into(), "1".into());
    env
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    Prompt { text: String },
    Approval { request_id: String, allow: bool },
    Stop,
}

fn input() -> Receiver<Result<Input>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        loop {
            let mut bytes = Vec::new();
            let frame = (|| -> Result<Option<Input>> {
                let size = (&mut stdin)
                    .take(128 * 1024 + 1)
                    .read_until(b'\n', &mut bytes)?;
                if size == 0 {
                    return Ok(None);
                }
                ensure!(size <= 128 * 1024, "The Director input exceeded 128 KiB.");
                Ok(Some(
                    serde_json::from_slice(&bytes).context("Invalid Director input.")?,
                ))
            })();
            match frame {
                Ok(None) => break,
                Ok(Some(f)) => {
                    if tx.send(Ok(f)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });
    rx
}

#[derive(Debug)]
struct Refusal(&'static str, &'static str);
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}
impl std::error::Error for Refusal {}
fn stopped() -> anyhow::Error {
    Refusal("stopped", "The film session was stopped.").into()
}

pub fn failure(provider: Option<&str>, error: &anyhow::Error) -> Value {
    if let Some(limit) = error.downcast_ref::<ProviderLimit>() {
        return limit.receipt(false);
    }
    let (code, message) = if let Some(r) = error.downcast_ref::<Refusal>() {
        (r.0, r.1.to_owned())
    } else if error.is::<NeedsSignIn>() {
        (
            "needs_sign_in",
            "Sign in to the provider CLI with your subscription before starting this film."
                .to_owned(),
        )
    } else {
        ("harness_failed", error.to_string())
    };
    json!({"event":"error","provider":provider,"code":code,"message":message})
}

struct Turn {
    provider: &'static str,
    /// A setup chat (`--kind setup`): the setup guide, browser control for Claude, the web tools.
    setup: bool,
    /// A setup chat's tool channel (`--setup-channel`): rw-agent-mcp's setup tools answer through it.
    channel: Option<PathBuf>,
    film: PathBuf,
    resume: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    /// The chat's name in Reelwright, so the conversation is easy to find in the AI's own apps.
    title: Option<String>,
    manual: bool,
    /// Bypass all permissions (the user chose it): no approval prompts, the provider's own full-access mode.
    bypass: bool,
    /// Frames received this turn (the watchdog allows less silence before the first).
    frames: std::cell::Cell<u32>,
    host: Receiver<Result<Input>>,
    sequence: u32,
}

/// The setup tools a setup chat's MCP server offers (rw-agent-mcp --setup-channel).
pub const SETUP_TOOLS: [&str; 10] = [
    "kb_index",
    "kb_read",
    "kb_search",
    "platform_status",
    "checklist_set",
    "handoff",
    "connect_start",
    "secret_capture_clipboard",
    "secret_prompt",
    "kb_report_drift",
];

impl Turn {
    /// The setup channel's token from the app (RW_SETUP_TOKEN): passed to rw-agent-mcp's own
    /// environment through the MCP server config, never into the provider's (or its shells') environment.
    fn setup_token(&self) -> String {
        std::env::var("RW_SETUP_TOKEN").unwrap_or_default()
    }
    /// A setup chat's tool server: rw-agent-mcp beside this program (or RW_AGENT_MCP_EXE) and the channel.
    /// None for film chats, and when this install has no rw-agent-mcp.exe.
    fn setup_engine(&self) -> Option<(PathBuf, &Path)> {
        let channel = self.channel.as_deref().filter(|_| self.setup)?;
        let exe = std::env::var_os("RW_AGENT_MCP_EXE")
            .map(PathBuf::from)
            .or_else(|| std::env::current_exe().ok().map(|p| p.with_file_name("rw-agent-mcp.exe")))?;
        exe.is_file().then_some((exe, channel))
    }
    /// The standing instructions for this kind of chat.
    fn guide(&self) -> String {
        if !self.setup {
            return GUIDE.to_owned();
        }
        if self.setup_engine().is_some() {
            SETUP_GUIDE.to_owned()
        } else {
            format!("{SETUP_GUIDE} Reelwright's setup tools are not available in this install: ask the user in the chat for non-secret steps, never for a secret, and tell them to store keys themselves in Reelwright.")
        }
    }
    /// The provider's environment: setup chats also let a tool wait for the user (a handoff card).
    fn environment(&self) -> BTreeMap<OsString, OsString> {
        let mut env = environment();
        if self.setup {
            env.insert("MCP_TOOL_TIMEOUT".into(), "86400000".into());
            env.insert("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT".into(), "0".into());
        }
        env
    }
    fn emit(&self, event: &str, mut fields: Value) -> Result<()> {
        fields["event"] = json!(event);
        fields["provider"] = json!(self.provider);
        let mut out = io::stdout().lock();
        writeln!(out, "{fields}")?;
        out.flush()?;
        Ok(())
    }
    fn check(&self) -> Result<()> {
        match self.host.try_recv() {
            Ok(Ok(Input::Stop)) => Err(stopped()),
            Ok(Err(e)) => Err(e),
            Ok(Ok(_)) => bail!("This turn is not waiting for that response."),
            Err(_) => Ok(()),
        }
    }
    fn decide(&mut self, tool: &str, command: &str) -> Result<bool> {
        ensure!(
            !command.trim().is_empty() && command.len() <= 64 * 1024,
            "Cannot display this approval request in full."
        );
        self.sequence += 1;
        let id = format!("approval-{}", self.sequence);
        self.emit(
            "approval_request",
            json!({"request_id":id,"tool":tool,"command":command}),
        )?;
        match self.host.recv() {
            Ok(Ok(Input::Approval { request_id, allow })) if request_id == id => Ok(allow),
            Ok(Ok(Input::Stop)) => Err(stopped()),
            Ok(Err(e)) => Err(e),
            Err(_) => Ok(false),
            _ => bail!("The approval did not match the pending command."),
        }
    }
    fn spawn(&self, exe: &Path, args: &[OsString]) -> Result<Session> {
        Session::spawn_environment(
            exe,
            args,
            &self.film,
            Instant::now() + Duration::from_secs(24 * 3600),
            true,
            &self.environment(),
        )
    }
    fn frame(&self, s: &Session) -> Result<Value> {
        // Watchdog (0.4.1): a provider that goes silent must never leave the turn spinning forever.
        // A tool call returns within Claude Code's own 10-minute limit, so 30 minutes without a
        // single frame (5 before the first) means the session stopped responding.
        let waited = Instant::now();
        let limit = if self.frames.get() == 0 { Duration::from_secs(5 * 60) } else { Duration::from_secs(30 * 60) };
        let bytes = s
            .line_checked(&mut || {
                self.check()?;
                if waited.elapsed() >= limit {
                    return Err(Refusal("session_unresponsive", "The session stopped responding: nothing came back from the AI for a long time. Send your message again to carry on; finished files are kept.").into());
                }
                Ok(())
            })?
            .context("The AI closed before finishing this reply. Send your message again to carry on; files it already finished are kept.")?;
        self.frames.set(self.frames.get() + 1);
        serde_json::from_slice(&bytes).context("The AI answered in a way this Reelwright can't follow, so this reply stopped. Send your message again to carry on; files it already finished are kept.")
    }
    fn started(&self, id: &str) -> Result<()> {
        ensure!(
            identifier(id) && self.resume.as_ref().is_none_or(|r| r == id),
            "The provider did not open the selected conversation."
        );
        self.emit("session_started", json!({"session_id":id}))
    }
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && !s.starts_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

pub fn cli(args: &[OsString]) -> Result<()> {
    let mut flags = BTreeMap::new();
    let mut pairs = args.chunks_exact(2);
    for pair in &mut pairs {
        let name = pair[0].to_str().context("Invalid film session option.")?;
        ensure!(
            matches!(
                name,
                "--provider" | "--film" | "--mode" | "--resume" | "--model" | "--effort" | "--title" | "--kind" | "--setup-channel"
            ) && flags.insert(name, &pair[1]).is_none(),
            "Unknown or repeated film session option."
        );
    }
    ensure!(
        pairs.remainder().is_empty(),
        "A film session option needs a value."
    );
    let arg = |key: &str| flags.get(key).and_then(|v| v.to_str());
    let provider = match arg("--provider") {
        Some("claude") => "claude",
        Some("codex") => "codex",
        _ => bail!("Choose Claude or Codex."),
    };
    let (manual, bypass) = match arg("--mode") {
        Some("auto") => (false, false),
        Some("manual") => (true, false),
        Some("bypass") => (false, true),
        _ => bail!("Choose Auto, Manual or Bypass."),
    };
    if manual && provider == "codex" {
        return Err(Refusal("manual_approval_unavailable", "This Codex protocol can run trusted commands without an approval card. Choose Claude for Manual, or select Codex Auto.").into());
    }
    let root = crate::disk::ProjectDir::root(
        Path::new(flags.get("--film").context("Choose a film folder.")?),
        false,
    )?;
    for name in ["--resume", "--model", "--effort"] {
        ensure!(
            arg(name).is_none_or(identifier),
            "Invalid {name} selection."
        );
    }
    let setup = match arg("--kind") {
        None | Some("film") => false,
        Some("setup") => true,
        _ => bail!("A chat is a film chat or a setup chat."),
    };
    // A film chat reads Reelwright's reference for this version in the film (the GUIDE says where).
    if !setup && let Err(e) = write_reference(&root) {
        eprintln!("The settings reference couldn't be written into the film: {e:#}");
    }
    // A setup chat drives the user's signed-in browser and stores keys: it always asks.
    if setup && bypass {
        return Err(Refusal("bypass_unavailable", "Setup chats never run in Bypass: choose Auto, and the AI asks before commands.").into());
    }
    let channel = match flags.get("--setup-channel") {
        None => None,
        Some(dir) => {
            let dir = PathBuf::from(dir);
            ensure!(setup && dir.is_absolute() && dir.is_dir(), "A setup channel belongs to a setup chat and names an existing folder.");
            Some(dir)
        }
    };
    let mut turn = Turn {
        provider,
        setup,
        channel,
        manual,
        bypass,
        frames: std::cell::Cell::new(0),
        film: root.path().to_owned(),
        resume: arg("--resume").map(str::to_owned),
        model: arg("--model").map(str::to_owned),
        effort: arg("--effort").map(str::to_owned),
        title: arg("--title").map(|t| t.chars().filter(|c| !c.is_control()).take(80).collect::<String>()).filter(|t| !t.trim().is_empty()),
        host: input(),
        sequence: 0,
    };
    let prompt = match turn.host.recv().context("Send a film prompt.")?? {
        Input::Prompt { text } if !text.trim().is_empty() => text,
        Input::Stop => return Err(stopped()),
        _ => bail!("Begin the film session with a written prompt."),
    };
    let exe = crate::film::provider_executable(provider)?;
    let id = if provider == "claude" {
        claude::run(&mut turn, &exe, &prompt)?
    } else {
        codex::run(&mut turn, &exe, &prompt)?
    };
    turn.emit("completed", json!({"session_id":id}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A film chat finds this version's reference in the film, and the GUIDE sends it there, not
    /// to a web page; a reference from another version is written over, the same one is left.
    #[test]
    fn the_reference_is_written_into_the_film_for_its_chat() {
        let film = tempfile::tempdir().unwrap();
        let root = crate::disk::ProjectDir::root(film.path(), false).unwrap();
        write_reference(&root).unwrap();
        let dir = film.path().join(REFERENCE);
        for (name, text) in REFERENCE_FILES {
            assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
        }
        assert!(REFERENCE_FILES[1].1.contains("| `audio.cleanup` |") && REFERENCE_FILES[0].1.contains("set_by_hand"));
        std::fs::write(dir.join("SETTINGS.md"), "an older version's").unwrap();
        let untouched = std::fs::metadata(dir.join("TIMELINE.md")).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_reference(&root).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("SETTINGS.md")).unwrap(), REFERENCE_FILES[1].1);
        assert_eq!(std::fs::metadata(dir.join("TIMELINE.md")).unwrap().modified().unwrap(), untouched);
        assert!(GUIDE.contains(".reelwright/reference/") && GUIDE.contains("SETTINGS.md") && !GUIDE.contains("https://"));
        assert!(GUIDE.contains("set_by_hand") && GUIDE.contains(".made.json") && GUIDE.contains("Never overwrite, replace or delete an original in assets/") && GUIDE.contains("read-only on purpose"));
        // 0.9.0: looks are set, never baked, and a clip finished on its own keeps them in edit/finish.
        assert!(GUIDE.contains("edit/finish/") && GUIDE.contains("Never bake a LUT") && !GUIDE.contains("lut3d") && !GUIDE.contains(".cube"), "the GUIDE still tells the chat to bake a look");
    }

    /// 0.9.2: the film's chat edits an interview by the recipe (cuts at sentences, snapped to the
    /// waveform, joins checked, looks set, no crop-ins, 4:5 shorts in one window), with Reelwright's
    /// own tools, and the recipe is in the film for it.
    #[test]
    fn the_chat_follows_the_interview_recipe_with_reelwrights_tools() {
        assert!(GUIDE.contains(".reelwright/reference/INTERVIEW.md"), "the GUIDE doesn't point at the interview recipe");
        for tool in ["rw timeline cut", "rw timeline joins", "rw timeline look", "rw timeline short"] {
            assert!(GUIDE.contains(tool), "the GUIDE doesn't name {tool}");
        }
        // r1: the chat can only run commands. A git branch's name is not one (the first recipe
        // named its look and short tools as "feat/092-...").
        assert!(!GUIDE.contains("feat/") && !GUIDE.contains("fix/"), "the GUIDE names a git branch as a tool");
        for (name, text) in REFERENCE_FILES {
            assert!(!text.contains("feat/0") && !text.contains("fix/0"), "{name} names a git branch as a tool");
        }
        assert!(GUIDE.contains("long takes"), "the GUIDE doesn't ask for long takes");
        assert!(GUIDE.contains("never crop in unless asked") && GUIDE.contains("0.35 s") && GUIDE.contains("speaker's own order"));
        let (_, recipe) = REFERENCE_FILES.iter().find(|(n, _)| *n == "INTERVIEW.md").expect("the recipe is a reference file");
        for rule in ["sentence boundaries", "100-300 ms off", "0.35 s", "2-4 frame room-tone crossfade", "No crop-ins", "lower third", "QR", "rw music search", "never baked", "4:5", "one crop window", "rw timeline sentences", "rw timeline look", "rw timeline short", "long takes", "under 3 s"] {
            assert!(recipe.contains(rule), "INTERVIEW.md doesn't say {rule:?}");
        }
        let film = tempfile::tempdir().unwrap();
        write_reference(&crate::disk::ProjectDir::root(film.path(), false).unwrap()).unwrap();
        assert_eq!(std::fs::read_to_string(film.path().join(REFERENCE).join("INTERVIEW.md")).unwrap(), *recipe);
    }
}
