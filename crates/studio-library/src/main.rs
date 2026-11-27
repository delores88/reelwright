use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::path::PathBuf;
use studio_library::{Filter, Library, windows_ops};

#[derive(Parser)]
#[command(about = "Index and organize local Reelwright projects and films")]
struct Args {
    /// Root normally located under the Windows Documents known folder
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    /// Local folder containing index.sqlite3 and library.json
    #[arg(long, global = true)]
    state: Option<PathBuf>,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    Rebuild,
    Projects,
    AddFolder {
        path: PathBuf,
    },
    List {
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        after: Option<i64>,
        #[arg(long)]
        before: Option<i64>,
        #[arg(long)]
        view: Option<String>,
        #[arg(long)]
        sort: Option<String>,
        #[arg(long)]
        descending: bool,
    },
    Details {
        id: String,
    },
    Open {
        id: String,
    },
}
fn run(args: Args) -> Result<Value> {
    let root = match args.root {
        Some(p) => p,
        None => windows_ops::documents()?.join("Reelwright"),
    };
    let mut lib = match args.state {
        Some(path) => Library::open(&root, &path)?,
        None => Library::for_root(&root)?,
    };
    if !matches!(args.command, Action::Rebuild | Action::AddFolder { .. }) {
        lib.rebuild()?;
    }
    match args.command {
        Action::Rebuild => lib.rebuild(),
        Action::AddFolder { path } => lib.add_folder(&path),
        Action::Projects => Ok(json!(lib.projects()?)),
        Action::List {
            query,
            project,
            status,
            tag,
            after,
            before,
            view,
            sort,
            descending,
        } => Ok(json!(lib.films(&Filter {
            query,
            project,
            status,
            tag,
            after,
            before,
            view,
            sort,
            descending
        })?)),
        Action::Details { id } => Ok(json!(lib.details(&id)?)),
        Action::Open { id } => Ok(json!(lib.touch(&id)?)),
    }
}
fn main() {
    match run(Args::parse()) {
        Ok(data) => println!("{}", json!({"ok":true,"data":data})),
        Err(e) => {
            println!("{}", json!({"ok":false,"error":format!("{e:#}")}));
            std::process::exit(1);
        }
    }
}
