use anyhow::{Result, ensure};
use rw_publish::{Draft, manual_export, preview};
use serde_json::json;
use std::{
    io::{self, Read},
    path::PathBuf,
};
fn run() -> Result<serde_json::Value> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [operation, flag, project] = args.as_slice() else {
        anyhow::bail!("use review or export --project DIR with draft JSON on stdin")
    };
    ensure!(
        flag == "--project" && (operation == "review" || operation == "export"),
        "session command unavailable; publishing requires the native user's Publish click"
    );
    let mut bytes = Vec::new();
    io::stdin().take(32769).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 32768, "draft too large");
    let draft: Draft = serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("invalid session draft fields or missing explicit choices"))?;
    let project = PathBuf::from(project);
    if operation == "review" {
        preview(&project, &draft)
    } else {
        manual_export(&project, &draft)
    }
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(v) => {
            println!("{v}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{}", json!({"ok":false,"error":e.to_string()}));
            std::process::ExitCode::FAILURE
        }
    }
}
