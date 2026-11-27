use anyhow::{Context, Result, bail};
use rw_agents::{
    film, run_stage,
    session::{Claude, Codex, NeedsSignIn},
};
use serde_json::json;
use std::{env, path::PathBuf, process::ExitCode};
fn run() -> Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [mode, args @ ..] if mode == "harness" => rw_agents::harness::cli(args),
        [mode, args @ ..] if mode == "director" => rw_agents::director::cli(args),
        [mode, stage, options @ ..]
            if (mode == "stage" || mode == "validate") && stage == "script" =>
        {
            film::cli(options, mode == "stage")
        }
        [mode, options @ ..] if mode == "cancel" || mode == "switch-provider" => {
            film::request_cli(options, mode == "switch-provider")
        }
        [mode, options @ ..] if mode == "pronunciation" => film::pronunciation_cli(options),
        [mode, options @ ..] if mode == "answer" => film::answer_cli(options),
        [mode, options @ ..] if mode == "models" => film::models_cli(options),
        [mode, provider, exe, project, engine @ ..] if mode == "run" && engine.len() <= 1 => {
            let executable = PathBuf::from(exe);
            let project = PathBuf::from(project);
            let engine = match engine.first() {
                Some(path) => PathBuf::from(path),
                None => env::var_os("RW_AGENT_MCP_EXE")
                    .map(PathBuf::from)
                    .unwrap_or(
                        env::current_exe()
                            .context("resolve engine executable")?
                            .with_file_name("rw-agent-mcp.exe"),
                    ),
            };
            if provider == "claude" {
                run_stage(&project, &Claude { executable, engine })?
            } else if provider == "codex" {
                run_stage(&project, &Codex { executable, engine })?
            } else {
                bail!("unsupported provider")
            }
            println!("script.json validated; handoff.md written");
            Ok(())
        }
        _ => bail!(
            "usage: rw-agents stage|validate script --project DIR [--provider NAME --model ID --effort LEVEL --attach FILE] | cancel --project DIR --request-id ID | switch-provider --project DIR --request-id ID --provider NEW | pronunciation --project DIR --word WORD | models --provider NAME | answer --project DIR --question-id ID --answer TEXT | run PROVIDER EXE DIR [ENGINE]"
        ),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if env::args_os().nth(1).is_some_and(|v| v == "harness") {
                let provider = env::args_os().skip_while(|v| v != "--provider").nth(1);
                let provider = provider.as_deref().and_then(|v| v.to_str()).filter(|v| matches!(*v, "claude" | "codex"));
                println!("{}", rw_agents::harness::failure(provider, &e));
                return ExitCode::FAILURE;
            }
            let issue = if let Some(request) = e.downcast_ref::<film::PronunciationFailure>() {
                json!({"ok":false,"code":"stage_failed","stage":"pronunciation","request_id":request.request_id,"message":format!("{e:#}")})
            } else if e.is::<film::StaleWriterRequest>() {
                json!({"ok":false,"code":"stale_writer_request","message":format!("{e:#}")})
            } else if let Some(limit) = e.downcast_ref::<rw_agents::session::ProviderLimit>() {
                limit.receipt(false)
            } else if let Some(reason) = e.downcast_ref::<NeedsSignIn>() {
                json!({"ok":false,"code":"needs_sign_in","event":"NeedsSignIn","provider":reason.provider,"reason":reason.state})
            } else {
                json!({"ok":false,"code":"stage_failed","message":format!("{e:#}")})
            };
            println!("{issue}");
            ExitCode::FAILURE
        }
    }
}
