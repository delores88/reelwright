//! The Claude Code step (0.1.1 onboarding): on first run, and in Settings >
//! Claude Code, the window shows whether the Claude Code program is on this
//! computer and which version, whether it is signed in (from providers_list,
//! the same check the composer uses), and links to Anthropic's install page
//! when it is missing. Codex is shown as the alternative.
//!
//! `ai_programs` finds each program the way the script stage does
//! (`rw_studio::providers::program`) and asks it for `--version` only, with
//! no window, no input and a short time limit. Nothing signs in, and no film
//! content goes anywhere. `open_install_page` opens one of two fixed pages.
use rw_studio::StudioError;
use serde::Serialize;
use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

type StudioResult<T> = Result<T, StudioError>;

/// Anthropic's official Claude Code install and setup page.
pub const CLAUDE_INSTALL: &str = "https://code.claude.com/docs/en/setup";
/// OpenAI's Codex page (install and ChatGPT sign-in).
pub const CODEX_INSTALL: &str = "https://developers.openai.com/codex";

#[derive(Debug, Clone, Serialize)]
pub struct Program {
    pub id: &'static str,
    pub name: &'static str,
    pub found: bool,
    /// As the program reports it ("2.1.330"), or read from its install folder.
    pub version: Option<String>,
    pub install_page: &'static str,
}

/// The version in a program's `--version` output: "2.1.330 (Claude Code)" or
/// "codex-cli 0.166.0-alpha.5.1" give "2.1.330" and "0.166.0-alpha.5.1".
pub fn parse_version(output: &str) -> Option<String> {
    output.split_whitespace().map(|w| w.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | 'v'))).find(|w| {
        let core = w.split(['-', '+']).next().unwrap_or("");
        let parts: Vec<&str> = core.split('.').collect();
        parts.len() >= 2 && parts.len() <= 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 6 && p.chars().all(|c| c.is_ascii_digit()))
    }).map(|w| w.chars().take(40).collect())
}

/// Claude's side-by-side installations keep the version in the folder name
/// (`...\claude-code\2.1.330\<build>\claude.exe`).
pub fn version_from_path(exe: &Path) -> Option<String> {
    let version = exe.parent()?.parent()?;
    let under = version.parent()?.file_name()?.to_str()?;
    (under.eq_ignore_ascii_case("claude-code")).then(|| version.file_name()?.to_str().and_then(parse_version)).flatten()
}

/// `<exe> --version`: no window, no input, at most five seconds.
fn ask_version(exe: &Path) -> Option<String> {
    let mut cmd = Command::new(exe);
    cmd.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env("DISABLE_AUTOUPDATER", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().ok()?;
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    use std::io::Read;
    child.stdout.take()?.take(4096).read_to_string(&mut out).ok()?;
    parse_version(&out)
}

fn program(id: &'static str) -> Program {
    let (name, install_page) = if id == "claude" { ("Claude Code", CLAUDE_INSTALL) } else { ("Codex", CODEX_INSTALL) };
    let exe = rw_studio::providers::program(id);
    let version = exe.as_deref().and_then(|e| ask_version(e).or_else(|| version_from_path(e)));
    Program { id, name, found: exe.is_some(), version, install_page }
}

/// Claude Code first, then Codex: found or not, and the version.
#[tauri::command]
pub async fn ai_programs() -> StudioResult<Vec<Program>> {
    crate::studio::blocking(|| {
        let claude = std::thread::spawn(|| program("claude"));
        let codex = program("codex");
        Ok(vec![claude.join().unwrap_or(Program { id: "claude", name: "Claude Code", found: false, version: None, install_page: CLAUDE_INSTALL }), codex])
    })
    .await
}

/// The install page for `id` ("claude" or "codex"), in the browser. Only these two fixed pages.
#[tauri::command]
pub async fn open_install_page(id: String) -> StudioResult<()> {
    let page = match id.as_str() {
        "claude" => CLAUDE_INSTALL,
        "codex" => CODEX_INSTALL,
        _ => return Err(StudioError::refused("Only the Claude Code and Codex install pages can be opened here.")),
    };
    open(page).map_err(|_| StudioError::new("local", "The browser could not be opened", format!("Open {page} in your browser."), "Then choose Check again in Reelwright."))
}

fn open(page: &str) -> Result<(), String> {
    #[cfg(test)]
    {
        let _ = page;
        Ok(())
    }
    #[cfg(all(windows, not(test)))]
    {
        crate::update_helper::win::open(page).map_err(|e| e.to_string())
    }
    #[cfg(all(not(windows), not(test)))]
    {
        let _ = page;
        Err("Windows only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_each_programs_own_words() {
        assert_eq!(parse_version("2.1.330 (Claude Code)\n").as_deref(), Some("2.1.330"));
        assert_eq!(parse_version("codex-cli 0.166.0-alpha.5.1").as_deref(), Some("0.166.0-alpha.5.1"));
        assert_eq!(parse_version("Claude Code v2.2.0").as_deref(), Some("2.2.0"));
        assert_eq!(parse_version("error: unknown option"), None);
        assert_eq!(parse_version("build 20261125"), None);
    }

    #[test]
    fn a_side_by_side_claude_install_names_its_version_in_its_folder() {
        let exe = Path::new(r"C:\Users\x\AppData\Local\Claude-Data\anthropicpbc.claude_abc\claude-code\2.1.330\9424831ad51c\claude.exe");
        assert_eq!(version_from_path(exe).as_deref(), Some("2.1.330"));
        assert_eq!(version_from_path(Path::new(r"C:\Tools\claude.exe")), None);
    }

    #[test]
    fn only_the_two_install_pages_are_offered() {
        assert!(CLAUDE_INSTALL.starts_with("https://code.claude.com/") && CODEX_INSTALL.starts_with("https://developers.openai.com/"));
        let rt = tauri::async_runtime::block_on(open_install_page("https://example.com".into()));
        assert!(rt.is_err());
        assert!(tauri::async_runtime::block_on(open_install_page("claude".into())).is_ok());
    }
}
