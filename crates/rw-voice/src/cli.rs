//! The command line shared by `rw-voice` (CPU) and `rw-voice-cuda` (NVIDIA).
//!
//!   film --project DIR --weights W [--anchor A] [--takes 3] [--tail 0.8] [--all-takes]
//!       Voice a film project (docs/SLICE.md): reads DIR/script.json, writes DIR/voice/takes/,
//!       DIR/voice/scenes/<scene_id>.wav and DIR/voice/timeline.json. JSON lines on standard output.
//!   prepare --text T | --text-file F
//!       Show how a narration is split into sentences and prepared for the voice. No model.
//!   take --model DIR [--voice FILE] (--text T | --text-file F) [--seed 7] --out-dir DIR [--label L]
//!       Voice one sentence into DIR (48 kHz 24-bit), or reuse the identical take already there.
//!   take ... --replay-noise FILE.safetensors --raw-out FILE.wav
//!       Comparison run: use noise recorded from PyTorch and write the model's raw 44.1 kHz output.
//!   script --model DIR [--voice FILE] --plan PLAN.json --out-dir DIR [--scenes a,b]
//!       Voice scenes sentence by sentence and join each with the film's gap rules.
//!       PLAN.json: {"scenes": [{"id": "...", "narration": "...", "seeds": [one per sentence]}]}
//!
//! Common options: --threads N (default 6), --revision LABEL, and on the CPU build --candle
//! (every weight as a candle f32 tensor instead of the mapped bf16 file).
//! Results are JSON on standard output; a failure is one line on standard error and exit code 1.

#[path = "../../bundled-voice.rs"]
mod bundled_voice;
use crate::audio;
use crate::chunk::split_script;
use crate::film::{FilmOptions, voice_film_with_plan};
use crate::model::Backend;
use crate::narrator::{Narrator, Options, Voice, join_scene};
use crate::text::prepare_text;
use anyhow::{Context, Result, anyhow};
use candle_core::Device;
use serde_json::{Value, json};
use std::path::PathBuf;

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}
fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}
fn need(args: &[String], name: &str) -> Result<String> {
    arg(args, name).ok_or_else(|| anyhow!("{name} is required"))
}

/// Peak working set and peak private bytes of this process, in bytes.
#[cfg(windows)]
fn peak_memory() -> (usize, usize) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb);
        (c.PeakWorkingSetSize, c.PeakPagefileUsage)
    }
}
#[cfg(not(windows))]
fn peak_memory() -> (usize, usize) {
    (0, 0)
}

fn memory_json() -> Value {
    let (ws, private) = peak_memory();
    json!({"peak_working_set_mb": (ws as f64 / 1e6).round(), "peak_private_mb": (private as f64 / 1e6).round()})
}

fn text_arg(args: &[String]) -> Result<String> {
    match (arg(args, "--text"), arg(args, "--text-file")) {
        (Some(t), None) => Ok(t),
        (None, Some(f)) => {
            let t = std::fs::read_to_string(&f).with_context(|| format!("reading {f}"))?;
            Ok(t.trim_start_matches('\u{feff}').to_string())
        }
        _ => Err(anyhow!("give exactly one of --text and --text-file")),
    }
}

#[cfg(feature = "cuda")]
fn cuda_backend(args: &[String], fallback: Option<usize>) -> Result<Backend> {
    let requested = if flag(args, "--gpu") {
        Some(need(args, "--gpu")?.parse().context("--gpu needs a CUDA ordinal")?)
    } else {
        fallback
    };
    Ok(Backend::Cuda(rw_hardware::narration_ordinal(requested)?))
}
#[cfg(not(feature = "cuda"))]
fn cuda_backend(_: &[String], _: Option<usize>) -> Result<Backend> {
    anyhow::bail!("CUDA narration requires the CUDA narrator build")
}

fn open(args: &[String], default: Option<Backend>) -> Result<Narrator> {
    let backend = match default {
        Some(Backend::CpuMapped) if flag(args, "--candle") => Backend::CpuCandle,
        Some(Backend::Cuda(i)) => cuda_backend(args, Some(i))?,
        Some(b) => b,
        None => cuda_backend(args, None)?,
    };
    // `film` names these --weights and --anchor (docs/SLICE.md); the other commands' --model and --voice mean the same.
    let weights = arg(args, "--weights").or_else(|| arg(args, "--model")).ok_or_else(|| anyhow!("--weights is required"))?;
    let override_path = arg(args, "--anchor").or_else(|| arg(args, "--voice")).map(PathBuf::from);
    let anchor = bundled_voice::select(override_path.as_deref())?;
    Narrator::open(Options {
        weights_dir: PathBuf::from(weights),
        voice: Voice::from_anchor_file(&anchor.path)?,
        backend,
        threads: arg(args, "--threads").map(|s| s.parse()).transpose().context("--threads")?.unwrap_or(6),
        revision: arg(args, "--revision"),
    })
}

fn prepare(args: &[String]) -> Result<Value> {
    let (clean, sentences) = split_script(&text_arg(args)?)?;
    let rows: Vec<Value> = sentences.iter().map(|s| json!({"text": s, "prepared": prepare_text(s)})).collect();
    Ok(json!({"narration": clean, "sentences": rows}))
}

fn take(args: &[String], default: Option<Backend>) -> Result<Value> {
    let text = text_arg(args)?;
    let mut n = open(args, default)?;
    if let Some(noise_file) = arg(args, "--replay-noise") {
        let raw_out = PathBuf::from(need(args, "--raw-out")?);
        let mut t = candle_core::safetensors::load(&noise_file, &Device::Cpu).with_context(|| format!("reading {noise_file}"))?;
        let noise = t.remove("noise").ok_or_else(|| anyhow!("{noise_file} has no tensor named noise"))?;
        let t = n.take_replaying(&text, noise)?;
        let c = &t.chunks[0];
        audio::write_wav_f32(&raw_out, &c.raw, audio::MODEL_SR)?;
        let secs = c.raw.len() as f64 / audio::MODEL_SR as f64;
        return Ok(json!({"mode": "replayed noise", "backend": n.backend().name(), "prepared": c.normalized, "steps": c.steps, "stopped": c.stopped,
            "model_audio_seconds": secs, "speech_seconds": c.seconds, "gen_seconds": c.gen_s, "seconds_per_audio_second": c.gen_s / secs,
            "load_seconds": n.load_seconds, "raw_wav": raw_out.display().to_string(), "memory": memory_json()}));
    }
    let seed: u64 = arg(args, "--seed").map(|s| s.parse()).transpose().context("--seed")?.unwrap_or(7);
    let out_dir = PathBuf::from(need(args, "--out-dir")?);
    let s = n.take_stored(&out_dir, &arg(args, "--label").unwrap_or_else(|| "take".into()), &text, seed)?;
    Ok(json!({"mode": "seed", "seed": seed, "backend": n.backend().name(), "wav": s.wav.display().to_string(), "sidecar": s.sidecar.display().to_string(),
        "reused": s.reused, "result": s.result, "load_seconds": n.load_seconds, "memory": memory_json()}))
}

fn script(args: &[String], default: Option<Backend>) -> Result<Value> {
    let plan_path = need(args, "--plan")?;
    let plan: Value = serde_json::from_str(&std::fs::read_to_string(&plan_path).with_context(|| format!("reading {plan_path}"))?).with_context(|| format!("parsing {plan_path}"))?;
    let out_dir = PathBuf::from(need(args, "--out-dir")?);
    let only: Option<Vec<String>> = arg(args, "--scenes").map(|s| s.split(',').map(str::to_string).collect());
    let scenes = plan["scenes"].as_array().ok_or_else(|| anyhow!("{plan_path} has no scenes list"))?;

    // Check the whole plan before loading the model or voicing anything.
    let mut todo: Vec<(String, String, Vec<String>, Vec<u64>)> = Vec::new();
    for sc in scenes {
        let id = sc["id"].as_str().ok_or_else(|| anyhow!("a scene has no id"))?.to_string();
        if only.as_ref().is_some_and(|o| !o.contains(&id)) {
            continue;
        }
        let narration = sc["narration"].as_str().ok_or_else(|| anyhow!("scene {id:?} has no narration"))?;
        let (clean, sentences) = split_script(narration)?;
        let seeds: Option<Vec<u64>> = sc["seeds"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect());
        let seeds = seeds.ok_or_else(|| anyhow!("scene {id:?} has no seeds list"))?;
        if seeds.len() != sentences.len() || sentences.is_empty() {
            return Err(anyhow!("scene {id:?} has {} sentences but {} seeds", sentences.len(), seeds.len()));
        }
        todo.push((id, clean, sentences, seeds));
    }
    if todo.is_empty() {
        return Err(anyhow!("no scene to voice"));
    }

    let mut n = open(args, default)?;
    let (mut scene_rows, mut take_rows) = (Vec::new(), Vec::new());
    let (mut words, mut seconds, mut gen_s, mut audio_s) = (0usize, 0f64, 0f64, 0f64);
    for (id, clean, sentences, seeds) in &todo {
        let mut waves: Vec<Vec<f32>> = Vec::new();
        for (i, (sentence, seed)) in sentences.iter().zip(seeds).enumerate() {
            let s = n.take_stored(&out_dir, &format!("{id}-{i:02}"), sentence, *seed).with_context(|| format!("scene {id:?}, sentence {}", i + 1))?;
            let steps: u64 = s.result["chunks"].as_array().map_or(0, |c| c.iter().filter_map(|x| x["steps"].as_u64()).sum());
            if !s.reused {
                gen_s += s.result["gen_seconds"].as_f64().unwrap_or(0.0);
                audio_s += s.result["model_audio_seconds"].as_f64().unwrap_or(0.0);
            }
            eprintln!("[rw-voice] {id} {i}: {steps} steps, {:.2} s{}", s.result["speech_seconds"].as_f64().unwrap_or(0.0), if s.reused { " (reused)" } else { "" });
            take_rows.push(json!({"scene": id, "i": i, "text": sentence, "seed": seed, "reused": s.reused, "steps": steps,
                "chunks": s.result["chunks"].as_array().map_or(0, Vec::len), "speech_seconds": s.result["speech_seconds"],
                "wav": s.wav.display().to_string()}));
            waves.push(s.wave48);
        }
        let refs: Vec<(&str, &[f32])> = sentences.iter().map(String::as_str).zip(waves.iter().map(Vec::as_slice)).collect();
        let (path, secs) = join_scene(&out_dir, id, &refs)?;
        let w = clean.split_whitespace().count();
        words += w;
        seconds += secs;
        scene_rows.push(json!({"scene": id, "sentences": sentences.len(), "words": w, "seconds": secs, "words_per_minute": 60.0 * w as f64 / secs, "wav": path.display().to_string()}));
    }
    let report = json!({
        "narrator": n.identity(), "load_seconds": n.load_seconds,
        "words": words, "seconds": seconds, "words_per_minute": 60.0 * words as f64 / seconds,
        "new_takes": {"gen_seconds": gen_s, "model_audio_seconds": audio_s,
            "seconds_per_audio_second": if audio_s > 0.0 { json!(gen_s / audio_s) } else { Value::Null }},
        "memory": memory_json(), "scenes": scene_rows, "takes": take_rows,
    });
    let report_path = out_dir.join("report.json");
    std::fs::write(&report_path, serde_json::to_string_pretty(&report)?).with_context(|| format!("writing {}", report_path.display()))?;
    Ok(report)
}

/// `film`: the project command of docs/SLICE.md. Progress and the result are JSON lines on
/// standard output; a failure is exactly one line `{"ok": false, "code": …, "message": …}`.
fn film(args: &[String], default: Option<Backend>) -> i32 {
    let fail = |code: &str, message: String| {
        println!("{}", json!({"ok": false, "code": code, "message": message}));
        1
    };
    let Some(project) = arg(args, "--project") else { return fail("usage", "--project DIR is required".into()) };
    let takes = match arg(args, "--takes").map(|s| s.parse::<usize>()) {
        None => 3,
        Some(Ok(n)) if n >= 1 => n,
        _ => return fail("usage", "--takes must be a whole number, 1 or more".into()),
    };
    let tail_seconds = match arg(args, "--tail").map(|s| s.parse::<f64>()) {
        None => 0.8,
        Some(Ok(t)) if (0.0..=10.0).contains(&t) => t,
        _ => return fail("usage", "--tail must be seconds between 0 and 10".into()),
    };
    let opts = FilmOptions { project: PathBuf::from(project), takes, all_takes: flag(args, "--all-takes"), tail_seconds };
    let plan = match arg(args, "--narration-plan") {
        None if flag(args, "--narration-plan") => return fail("usage", "--narration-plan needs a file".into()),
        None => None,
        Some(path) => {
            let read = || -> Result<Value> {
                use std::io::Read;
                let file = std::fs::File::open(&path)?;
                let mut raw = Vec::new();
                const MAX_PLAN_BYTES: usize = 16 * 1024 * 1024;
                file.take(MAX_PLAN_BYTES as u64 + 1).read_to_end(&mut raw)?;
                anyhow::ensure!(raw.len() <= MAX_PLAN_BYTES, "narration plan exceeds 16 MiB");
                Ok(serde_json::from_slice(&raw)?)
            };
            match read() {
                Ok(value) => Some(value),
                Err(e) => return fail("bad_plan", e.to_string()),
            }
        }
    };
    let mut n = match open(args, default) {
        Ok(n) => n,
        Err(e) => return fail(if e.downcast_ref::<crate::VoiceError>().is_some() { "model" } else { "cannot_start" }, format!("{e:#}")),
    };
    println!("{}", json!({"stage": "load", "seconds": (n.load_seconds * 1000.0).round() / 1000.0, "backend": n.backend().name()}));
    match voice_film_with_plan(&mut n, &opts, plan.as_ref(), &mut |line| println!("{line}")) {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(e) => fail(e.code, e.message),
    }
}

/// Run the command line; returns the process exit code.
#[path = "../../film-protocol.rs"]
mod film_protocol;

pub fn main(default: Backend) -> i32 {
    run(Some(default))
}
/// Resolve the narrator device inside this process once a synthesis command is selected.
#[cfg(feature = "cuda")]
pub fn cuda_main() -> i32 {
    run(None)
}

fn run(default: Option<Backend>) -> i32 {
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 2 && args[1] == film_protocol::QUERY {
        println!("{}", film_protocol::declaration("rw-voice"));
        return 0;
    }
    if args.get(1).map(String::as_str) == Some("film") {
        return film(&args, default);
    }
    let out = match args.get(1).map(String::as_str) {
        Some("prepare") => prepare(&args),
        Some("take") => take(&args, default),
        Some("script") => script(&args, default),
        _ => {
            eprintln!("usage: rw-voice film --project DIR --weights W [--anchor A] [--takes 3] | prepare --text T | take --model DIR [--voice FILE] --text T [--seed N] --out-dir DIR | script --model DIR [--voice FILE] --plan PLAN.json --out-dir DIR [--scenes a,b]");
            return 2;
        }
    };
    match out {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(e) => {
            eprintln!("rw-voice: {e:#}");
            1
        }
    }
}
