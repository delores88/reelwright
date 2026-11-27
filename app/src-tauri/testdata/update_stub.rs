#![windows_subsystem = "windows"]
//! Test-only stand-in for Reelwright's programs. The updater's tests
//! (app/src-tauri/src/update_testkit.rs) compile it with rustc at test time;
//! it is never part of a build or a release. It opens no window.
//!
//! - As the running app (`--sleep <ms>`): waits, then exits.
//! - As the staged helper (`--reelwright-update-helper <plan>`): reads the
//!   proof from stdin and answers READY, or stays silent when its session
//!   folder holds `stub-mode.txt` containing `silent`, or answers only after
//!   `<ms>` when it contains `late=<ms>` (a helper slowed by a virus scan).
//! - As the installer or a relaunch (anything else): records and exits 0.
//!   `stub-setup.txt` beside it can ask for `exit=<code>`, `sleep=<ms>`
//!   (setup keeps running that long, then logs an `end` line),
//!   `move-away=<path>` (that file is renamed, so the relaunch after setup
//!   fails) or `show=<path>` (that file's contents are logged as the run
//!   starts: a relaunched app's view of the receipt).
//!
//! Every run appends one tab-separated `key=value` line to `<exe>.log`,
//! including the raw command line Windows passed.
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCommandLineW() -> *const u16;
}

fn command_line() -> String {
    unsafe {
        let raw = GetCommandLineW();
        let mut len = 0;
        while *raw.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(raw, len))
    }
}

fn now() -> String {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0).to_string()
}

fn log(fields: &[(&str, String)]) {
    let Ok(exe) = std::env::current_exe() else { return };
    let pid = ("pid", std::process::id().to_string());
    let line: Vec<String> = fields.iter().chain(std::iter::once(&pid)).map(|(k, v)| format!("{k}={}", v.replace(['\t', '\r', '\n'], " "))).collect();
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(format!("{}.log", exe.display())) {
        let _ = writeln!(file, "{}", line.join("\t"));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmdline = command_line();
    match args.first().map(String::as_str) {
        Some("--sleep") => {
            let ms = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1000);
            log(&[("event", "start".into()), ("at", now()), ("cmdline", cmdline)]);
            std::thread::sleep(Duration::from_millis(ms));
            log(&[("event", "exit".into()), ("at", now())]);
        }
        Some("--reelwright-update-helper") => {
            let mut proof = String::new();
            let _ = std::io::stdin().read_to_string(&mut proof);
            let mode = args
                .get(1)
                .and_then(|plan| Path::new(plan).parent().map(|dir| dir.join("stub-mode.txt")))
                .and_then(|mode| fs::read_to_string(mode).ok())
                .unwrap_or_default();
            let silent = mode.trim() == "silent";
            let late = mode.trim().strip_prefix("late=").and_then(|ms| ms.parse::<u64>().ok());
            log(&[("event", "helper".into()), ("at", now()), ("cmdline", cmdline), ("stdin", proof)]);
            if let Some(ms) = late {
                std::thread::sleep(Duration::from_millis(ms));
            }
            if !silent {
                let mut out = std::io::stdout();
                let _ = writeln!(out, "REELWRIGHT_UPDATE_READY");
                let _ = out.flush();
            }
        }
        _ => {
            let mode = std::env::current_exe()
                .ok()
                .and_then(|exe| fs::read_to_string(exe.with_file_name("stub-setup.txt")).ok())
                .unwrap_or_default();
            // `show=<path>`: the file's contents as this run started (for example
            // the update receipt a relaunched app finds).
            let shown = mode
                .lines()
                .find_map(|line| line.strip_prefix("show="))
                .map(|path| fs::read_to_string(path.trim()).unwrap_or_else(|_| "(none)".into()));
            let mut fields = vec![("event", "run".to_owned()), ("at", now()), ("cmdline", cmdline)];
            if let Some(shown) = shown {
                fields.push(("shown", shown));
            }
            log(&fields);
            let mut code = 0;
            let mut sleep = 0u64;
            for line in mode.lines() {
                if let Some(value) = line.strip_prefix("exit=") {
                    code = value.trim().parse().unwrap_or(0);
                }
                if let Some(value) = line.strip_prefix("sleep=") {
                    sleep = value.trim().parse().unwrap_or(0);
                }
                if let Some(path) = line.strip_prefix("move-away=") {
                    let path = path.trim();
                    let _ = fs::rename(path, format!("{path}.moved"));
                }
            }
            // `sleep=<ms>`: setup still running that long, then an "end" line.
            if sleep > 0 {
                std::thread::sleep(Duration::from_millis(sleep));
                log(&[("event", "end".into()), ("at", now())]);
            }
            std::process::exit(code);
        }
    }
}
