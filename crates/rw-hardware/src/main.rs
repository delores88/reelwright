use anyhow::Result;
use clap::{Parser, Subcommand};
use rw_hardware::{DEFAULT_SETUP_BYTES, check};
use std::path::PathBuf;
#[derive(Parser)]
#[command(about = "Check local graphics, processor, memory and installation space")]
struct Cli {
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    Check {
        /// Existing folder on the intended installation volume
        #[arg(long, default_value = ".")]
        path: PathBuf,
        /// Required bytes for the selected setup components and staging
        #[arg(long,default_value_t=DEFAULT_SETUP_BYTES)]
        setup_bytes: u64,
        /// Skip CUDA, NVML and nvidia-smi discovery
        #[arg(long)]
        without_nvidia: bool,
        #[arg(long)]
        plain: bool,
    },
}
fn main() -> Result<()> {
    let Action::Check {
        path,
        setup_bytes,
        without_nvidia,
        plain,
    } = Cli::parse().action;
    let result = check(&path, setup_bytes, !without_nvidia)?;
    if plain {
        println!("{}", result.plain())
    } else {
        println!("{}", serde_json::to_string_pretty(&result)?)
    }
    Ok(())
}
