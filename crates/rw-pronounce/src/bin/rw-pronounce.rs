//! rw-pronounce: rank spoken spellings against a recording, and manage the pronunciation dictionary.
//!
//!   rank --reference FILE --word W --candidate X [--candidate Y ...] | --candidates-file F
//!        [--trim-start S] [--trim-end S] --out-dir DIR --voice-exe rw-voice.exe --weights DIR --anchor FILE
//!        [--ffmpeg ffmpeg.exe] [--threads 6] [--seed 7]
//!   dict add    --dict F --written W --spoken S [--reference CLIP] [--chosen CLIP]
//!   dict list   --dict F
//!   dict remove --dict F --written W
//!   apply --dict F (--text T | --text-file F)     prints {"text": ..., "spans": [...]}
use anyhow::{Context, Result, anyhow};
use rw_pronounce::dict::{self, Dictionary};
use rw_pronounce::rank::{Narrator, RankRequest, rank};
use serde_json::json;
use std::path::PathBuf;

fn args_of(a: &[String], name: &str) -> Vec<String> {
    a.iter().enumerate().filter(|(_, x)| *x == name).filter_map(|(i, _)| a.get(i + 1).cloned()).collect()
}
fn arg(a: &[String], name: &str) -> Option<String> {
    args_of(a, name).into_iter().next()
}
fn need(a: &[String], name: &str) -> Result<String> {
    arg(a, name).ok_or_else(|| anyhow!("{name} is required"))
}
fn secs(a: &[String], name: &str) -> Result<Option<f64>> {
    arg(a, name).map(|s| s.parse::<f64>().with_context(|| format!("{name} must be seconds"))).transpose()
}

fn today() -> String {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400) as i64;
    // civil date from days since 1970-01-01
    let z = d + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{day:02}")
}

fn run(a: &[String]) -> Result<serde_json::Value> {
    match a.get(1).map(String::as_str) {
        Some("rank") => {
            let mut candidates = args_of(a, "--candidate");
            if let Some(f) = arg(a, "--candidates-file") {
                candidates.extend(std::fs::read_to_string(&f).with_context(|| format!("reading {f}"))?.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from));
            }
            let req = RankRequest {
                reference: PathBuf::from(need(a, "--reference")?),
                ffmpeg: arg(a, "--ffmpeg").map(PathBuf::from),
                word: need(a, "--word")?,
                trim_start: secs(a, "--trim-start")?,
                trim_end: secs(a, "--trim-end")?,
                candidates,
                out_dir: PathBuf::from(need(a, "--out-dir")?),
                narrator: Narrator {
                    voice_exe: PathBuf::from(need(a, "--voice-exe")?),
                    weights: PathBuf::from(need(a, "--weights")?),
                    anchor: PathBuf::from(need(a, "--anchor")?),
                    threads: arg(a, "--threads").map(|s| s.parse()).transpose().context("--threads")?.unwrap_or(6),
                    seed: arg(a, "--seed").map(|s| s.parse()).transpose().context("--seed")?.unwrap_or(7),
                },
            };
            Ok(rank(&req)?.json)
        }
        Some("dict") => {
            let path = PathBuf::from(need(a, "--dict")?);
            match a.get(2).map(String::as_str) {
                Some("add") => {
                    let r = arg(a, "--reference").map(PathBuf::from);
                    let c = arg(a, "--chosen").map(PathBuf::from);
                    let (w, sp) = (need(a, "--written")?, need(a, "--spoken")?);
                    let n = Dictionary::update(&path, |d| {
                        d.add(&path, &w, &sp, r.as_deref(), c.as_deref(), &today())?;
                        Ok(d.entries.len())
                    })?;
                    Ok(json!({"ok": true, "entries": n}))
                }
                Some("list") => Ok(json!(Dictionary::load(&path)?)),
                Some("remove") => {
                    let w = need(a, "--written")?;
                    let (gone, n) = Dictionary::update(&path, |d| Ok((d.remove(&w), d.entries.len())))?;
                    Ok(json!({"ok": gone, "entries": n}))
                }
                _ => Err(anyhow!("dict needs add, list or remove")),
            }
        }
        Some("apply") => {
            let d = Dictionary::load(&PathBuf::from(need(a, "--dict")?))?;
            let text = match (arg(a, "--text"), arg(a, "--text-file")) {
                (Some(t), None) => t,
                (None, Some(f)) => std::fs::read_to_string(&f).with_context(|| format!("reading {f}"))?,
                _ => return Err(anyhow!("give exactly one of --text and --text-file")),
            };
            let r = dict::apply(&text, &d);
            Ok(json!({"text": r.text, "spans": r.spans}))
        }
        _ => Err(anyhow!("usage: rw-pronounce rank|dict add|dict list|dict remove|apply (see the header of src/bin/rw-pronounce.rs)")),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match run(&a) {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default()),
        Err(e) => {
            eprintln!("rw-pronounce: {e:#}");
            std::process::exit(1);
        }
    }
}
