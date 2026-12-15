//! Composer provider rows from the installed session adapter's native model catalogs.
use serde::Serialize;
use serde_json::Value;
use std::{
    ffi::OsString,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Debug, Clone, Serialize)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub signed_in: bool,
    pub source: String,
    pub models: Vec<Model>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Model {
    pub id: String,
    pub label: String,
    pub description: Option<String>,
    pub efforts: Vec<Effort>,
    pub default_effort: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct Effort {
    pub id: String,
    pub description: Option<String>,
}

/// One provider's row. A read that failed or ran out of time gives it as not signed in, with no
/// models and the source "Model catalog unavailable"; a sign-out names the sign-in in its source.
/// The app tells the two apart by those words (app/src/state/chat.ts `unreadable`): after a failed
/// read it keeps the provider's last good lists and the chosen model, after a sign-out it doesn't.
fn row(id: &'static str, name: &'static str, result: Option<Value>) -> Provider {
    let mut provider = Provider {
        id,
        name,
        signed_in: false,
        source: "Model catalog unavailable".into(),
        models: Vec::new(),
    };
    let Some(data) = result else { return provider };
    if data["provider"] != id {
        return provider;
    }
    if data["event"] == "NeedsSignIn" {
        provider.source = match data["reason"].as_str() {
            Some("expired") => "Sign-in expired",
            Some("subscription_required") => "Subscription required",
            _ => "Sign-in required",
        }
        .into();
        return provider;
    }
    let Some(models) = data["models"].as_array() else {
        return provider;
    };
    provider.signed_in = true;
    provider.source = if data["may_be_out_of_date"] == true {
        "Signed-in CLI fallback; effort support unavailable"
    } else if id == "claude" {
        "Claude Code model catalog"
    } else {
        "Codex CLI model catalog"
    }
    .into();
    provider.models = models
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str()?;
            let efforts = m["effort_levels"]
                .as_array()?
                .iter()
                .filter_map(|e| {
                    let level = e.as_str()?;
                    Some(Effort {
                        id: level.into(),
                        description: m["effort_descriptions"][level].as_str().map(str::to_owned),
                    })
                })
                .collect();
            Some(Model {
                id: id.into(),
                label: m["display_name"].as_str().unwrap_or(id).into(),
                description: m["description"].as_str().map(str::to_owned),
                efforts,
                default_effort: m["default_effort"].as_str().map(str::to_owned),
            })
        })
        .collect();
    provider
}
fn query(exe: Option<&Path>, home: &Path, id: &'static str, name: &'static str) -> Provider {
    let Some(exe) = exe.filter(|p| {
        p.is_absolute() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    }) else {
        return row(id, name, None);
    };
    let mut cmd = Command::new(exe);
    cmd.args(["models", "--provider", id])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    // Production uses the caller's configured account directories. An explicit
    // alternative profile scopes its CLI separately without inspecting sign-in files.
    if std::env::var_os("USERPROFILE").as_deref() != Some(home.as_os_str()) {
        cmd.env("USERPROFILE", home)
            .env("HOME", home)
            .env("CODEX_HOME", home.join(".codex"))
            .env("CLAUDE_CONFIG_DIR", home.join(".claude"));
    }
    let result = cmd
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok());
    row(id, name, result)
}
/// Sign in to Claude Code or Codex from the app: the provider's own sign-in
/// program, its page and its status (Settings > Claude Code, the composer).
pub use rw_agents::login;
/// The provider's own program on this computer, found the way the script
/// stage finds it (rw_agents::film::provider_executable: RW_CLAUDE_EXE or
/// RW_CODEX_EXE, then PATH, then Claude's side-by-side installations), or
/// None. Nothing is run. The Claude Code setup step shows it.
pub fn program(id: &str) -> Option<PathBuf> {
    rw_agents::film::provider_executable(id).ok()
}
/// Both providers in the existing composer format. The session adapter enforces
/// a deadline on each metadata-only exchange and owns the provider process.
pub fn list(home: &Path) -> Vec<Provider> {
    let exe = std::env::var_os("RW_AGENTS_EXE")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .map(|p| p.with_file_name(OsString::from("rw-agents.exe")))
        });
    std::thread::scope(|s| {
        let claude = s.spawn(|| query(exe.as_deref(), home, "claude", "Claude"));
        let codex = query(exe.as_deref(), home, "codex", "Codex");
        vec![
            claude
                .join()
                .unwrap_or_else(|_| row("claude", "Claude", None)),
            codex,
        ]
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_catalog_preserves_provider_rows_and_efforts() {
        let v = serde_json::json!({"provider":"claude","models":[{"id":"one","display_name":"One","effort_levels":["low","xhigh"],"effort_descriptions":{"low":"Fast"}},{"id":"two","effort_levels":[]}]});
        let p = row("claude", "Claude", Some(v));
        assert!(p.signed_in);
        assert_eq!(
            p.models[0]
                .efforts
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["low", "xhigh"]
        );
        assert_eq!(p.models[0].efforts[0].description.as_deref(), Some("Fast"));
        assert!(p.models[1].efforts.is_empty());
        let p = row(
            "claude",
            "Claude",
            Some(serde_json::json!({"provider":"claude","event":"NeedsSignIn","reason":"expired"})),
        );
        assert!(!p.signed_in && p.models.is_empty());
    }
}
