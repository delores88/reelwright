//! Where the Studio's settings function finds each engine part, for an
//! install folder: the proof that an installed copy finds the programs the
//! installer carries without any override.
//!
//!   cargo run -p rw-studio --example engine_report -- <install folder> [--developer]
//!
//! The install folder is what the app's resource folder is on Windows (the
//! folder `reelwright.exe` runs from). Without `--developer` the developer
//! builds on the developer's laptop are not looked at, as on a clean PC. The `RW_*`
//! overrides still apply, so the report names any that are set.
use rw_studio::tools::{self, Places};
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let install = PathBuf::from(args.next().expect("usage: engine_report <install folder> [--developer]"));
    let developer = args.any(|a| a == "--developer");
    let overrides: Vec<String> = ["RW_EXE", "RW_AGENTS_EXE", "RW_VOICE_EXE", "RW_MOTION_EXE", "RW_FFMPEG_EXE", "RW_MING_WEIGHTS", "RW_CHARLOTTE_ANCHOR"]
        .into_iter()
        .filter(|v| std::env::var_os(v).is_some())
        .map(str::to_owned)
        .collect();
    let places = Places {
        resources: Some(install.clone()),
        beside: Some(install.clone()),
        engine_json: None,
        local_app_data: std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        app_data: std::env::var_os("APPDATA").map(PathBuf::from),
        developer,
        app_version: Some("0.0.1-beta.1".into()),
    };
    let report = tools::report(&places);
    let mcp = install.join("bin").join("rw-agent-mcp.exe");
    let resolved = tools::resolve(&places).map(|_| "every part found".to_owned()).unwrap_or_else(|e| format!("{}: {}", e.title, e.detail));
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "install": install,
            "developer_builds_looked_at": developer,
            "overrides_set": overrides,
            "parts": report,
            "rw_agent_mcp_beside_rw_agents": mcp.is_file(),
            "resolve": resolved,
        }))
        .unwrap()
    );
}
