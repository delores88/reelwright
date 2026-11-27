use anyhow::{Context, Result, ensure};
use rw_components::{Cancellation, Component, NO_SIGNATURE};
use std::{env, fs, io::BufRead, path::Path};

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
fn run() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [flag, version, op, args @ ..] = args.as_slice() else {
        anyhow::bail!("supply the calling Reelwright version: --app-version VERSION")
    };
    ensure!(
        flag == "--app-version",
        "supply the calling Reelwright version: --app-version VERSION"
    );
    let version = version.to_str().context("invalid calling app version")?;
    let op = op.to_str().context("invalid operation")?;
    if op == "locate" {
        ensure!(args.len() == 1, "usage: locate ROOT");
        println!(
            "{}",
            serde_json::to_string(&Component::locate_active(Path::new(&args[0]), version)?)?
        );
        return Ok(());
    }
    let [manifest, signature, rest @ ..] = args else {
        anyhow::bail!("supply MANIFEST SIGNATURE (SIGNATURE is - for none)")
    };
    // `-` names no signature file: only a build that pins the catalog's SHA-256
    // accepts it, and a build with a publisher key refuses it in Component::open.
    let signature = if signature == NO_SIGNATURE {
        NO_SIGNATURE.to_owned()
    } else {
        ensure!(
            fs::metadata(signature)?.len() <= 256,
            "oversized manifest or signature"
        );
        fs::read_to_string(signature)?
    };
    ensure!(
        fs::metadata(manifest)?.len() <= 256 * 1024,
        "oversized manifest or signature"
    );
    let c = Component::open(&fs::read(manifest)?, &signature, version)?;
    if matches!(op, "plan" | "list") {
        ensure!(rest.is_empty(), "usage: {op} MANIFEST SIGNATURE");
        if op == "plan" {
            println!("{}", serde_json::to_string_pretty(c.manifest())?)
        } else {
            println!("{}", serde_json::to_string(&c.list())?)
        }
        return Ok(());
    }
    ensure!(
        matches!(op, "fetch" | "verify" | "install" | "verify-installed"),
        "unknown operation"
    );
    let [root, options @ ..] = rest else {
        anyhow::bail!("supply the component store directory")
    };
    let root = Path::new(root);
    let include: Vec<_> = options
        .chunks(2)
        .map(|pair| -> Result<String> {
            let [flag, id] = pair else {
                anyhow::bail!("use --include COMPONENT")
            };
            ensure!(flag == "--include", "use --include COMPONENT");
            Ok(id.to_str().context("invalid component id")?.to_owned())
        })
        .collect::<Result<_>>()?;
    let notify = |e| {
        if let Ok(json) = serde_json::to_string(&e) {
            eprintln!("{json}")
        }
    };
    if op == "fetch" && include.is_empty() {
        println!("{}", c.fetch(root, notify)?.display());
    } else if op == "verify" && include.is_empty() {
        println!("{}", c.verify(root)?.display());
    } else if matches!(op, "verify" | "verify-installed") {
        println!(
            "{}",
            serde_json::to_string(&c.verify_selected(root, &include)?)?
        );
    } else {
        let stop = Cancellation::default();
        if op == "install" {
            // A host owns the pipe for this one attempt. Closing stdin leaves a
            // normal headless invocation running. An explicit cancel stops it.
            let signal = stop.clone();
            std::thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(|s| s.ok()) {
                    if line.trim() == "cancel" {
                        signal.cancel();
                        break;
                    }
                }
            });
        }
        println!(
            "{}",
            serde_json::to_string(&c.install(root, &include, &stop, notify)?)?
        );
    }
    Ok(())
}
