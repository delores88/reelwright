use anyhow::{Context, Result, bail};
use rw_blender::{Driver, cancel};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::AtomicBool;

fn print_event(e: &Value) {
    println!("{e}");
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let stop = AtomicBool::new(false);
    if let [cmd, job] = args.as_slice()
        && cmd == "cancel"
    {
        return cancel(Path::new(job));
    }
    let [flag, app_version, args @ ..] = args.as_slice() else {
        bail!("supply the calling Reelwright version: --app-version VERSION");
    };
    anyhow::ensure!(
        flag == "--app-version",
        "supply the calling Reelwright version: --app-version VERSION"
    );
    let app_version = app_version
        .to_str()
        .context("invalid calling app version")?;
    match args {
        [cmd, manifest, sig, root] if cmd == "fetch" || cmd == "devices" => {
            let driver = Driver::from_components(
                Path::new(root),
                Path::new(manifest),
                Path::new(sig),
                app_version,
            )?;
            if cmd == "fetch" {
                driver.fetch()?
            } else {
                driver.devices(&stop, print_event)?
            }
        }
        [cmd, manifest, sig, root, shot, job, device] if cmd == "render" => {
            Driver::from_components(
                Path::new(root),
                Path::new(manifest),
                Path::new(sig),
                app_version,
            )?
            .render(
                Path::new(shot),
                Path::new(job),
                device.to_str().context("invalid device selector")?,
                &stop,
                print_event,
            )?;
        }
        _ => bail!(
            "usage: rw-blender --app-version VERSION fetch|devices CATALOG SIGNATURE COMPONENT_ROOT | render CATALOG SIGNATURE COMPONENT_ROOT SHOT.json JOB_DIR auto|CPU|OPTIX|CUDA|HIP|ONEAPI|BACKEND:ID | cancel JOB_DIR (SIGNATURE is - for none)"
        ),
    }
    Ok(())
}
