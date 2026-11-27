//! This computer's hardware verdict (`crates/rw-hardware`, S8), in plain
//! words for the Hardware check screen: what narrates, what renders, and what
//! a driver update would change. [`check`] runs the detector (NVML, CUDA's
//! driver API and DXGI; no window, nothing installed); [`explain`] turns its
//! JSON report into sentences and is what the tests and the preview use.

use crate::StudioError;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

/// One graphics adapter, as the screen lists it.
#[derive(Debug, Clone, Serialize)]
pub struct Graphics {
    pub name: String,
    /// "Used for rendering", "Also present", "Software adapter".
    pub role: String,
    pub memory: String,
    /// "NVIDIA driver 596.21 · CUDA 13.2 · compute 8.9", when known.
    pub driver: Option<String>,
}

/// The verdict in plain words.
#[derive(Debug, Clone, Serialize)]
pub struct Verdict {
    /// The rw-hardware verdict code ("driver_update_recommended", ...).
    pub code: String,
    /// "cpu" or "cuda_candidate".
    pub voice_backend: String,
    /// One sentence: can this computer make films, and how.
    pub headline: String,
    /// Where narration runs and why.
    pub narration: String,
    /// Where rendering runs, and the recommended quality.
    pub rendering: String,
    /// What a driver update would change; None when nothing would.
    pub driver_update: Option<String>,
    pub graphics: Vec<Graphics>,
    pub processor: String,
    pub memory: String,
    pub disk: String,
    pub quality: String,
}

const GIB: f64 = (1u64 << 30) as f64;
fn gib(v: &Value) -> f64 {
    v.as_u64().unwrap_or(0) as f64 / GIB
}
/// True when version `a` is below version `b` (both `{major, minor}`).
fn older(a: Option<&Value>, b: &Value) -> bool {
    let pair = |v: &Value| Some((v.get("major")?.as_u64()?, v.get("minor")?.as_u64()?));
    matches!((a.and_then(pair), pair(b)), (Some(a), Some(b)) if a < b)
}
fn version(v: &Value) -> Option<String> {
    Some(format!("{}.{}", v.get("major")?.as_u64()?, v.get("minor")?.as_u64()?))
}

/// Run the hardware check on this computer. `volume` is a folder on the drive
/// the downloads and films go to; `setup_bytes` what they need there.
pub fn check(volume: &Path, setup_bytes: u64) -> Result<Verdict, StudioError> {
    let report = rw_hardware::check(volume, setup_bytes, true)
        .map_err(|_| StudioError::new("hardware", "The hardware check did not finish", "Windows did not answer the graphics and memory questions Reelwright asks.", "Check again. Films can still be made: narration uses the processor."))?;
    let value = serde_json::to_value(&report).map_err(|_| StudioError::new("hardware", "The hardware check did not finish", "Its report could not be read.", "Check again."))?;
    Ok(explain(&value))
}

/// The verdict from rw-hardware's JSON report (`rw-hardware check` prints the same).
pub fn explain(r: &Value) -> Verdict {
    let adapters = r["adapters"].as_array().cloned().unwrap_or_default();
    let selected = r["selected_adapter"].as_u64().map(|i| i as usize);
    let chosen = selected.and_then(|i| adapters.get(i));
    let toolkit = version(&r["cuda"]["toolkit"]).unwrap_or_else(|| "13.4".into());
    let recommended = r["cuda"]["recommended_driver"].as_u64().unwrap_or(615);
    let backend = r["voice_backend"].as_str().unwrap_or("cpu").to_owned();
    let code = r["verdict"].as_str().unwrap_or("no_usable_gpu").to_owned();
    let quality = r["recommended_quality"].as_str().unwrap_or("1080p30").to_owned();

    let graphics = adapters
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let n = &a["nvidia"];
            let driver = n.is_object().then(|| {
                let mut parts = vec![format!("NVIDIA driver {}", n["driver"].as_str().unwrap_or("unknown"))];
                if let Some(c) = version(&n["driver_cuda"]) {
                    parts.push(format!("CUDA {c}"));
                }
                if let Some(c) = version(&n["compute"]) {
                    parts.push(format!("compute {c}"));
                }
                parts.join(" · ")
            });
            Graphics {
                name: a["name"].as_str().unwrap_or("Graphics adapter").to_owned(),
                role: if a["software"] == true {
                    "Software adapter (not used)".into()
                } else if Some(i) == selected {
                    "Used for rendering".into()
                } else {
                    "Also present".into()
                },
                memory: format!("{:.1} GiB", gib(if n.is_object() { &n["total_memory_bytes"] } else { &a["dedicated_memory_bytes"] })),
                driver,
            }
        })
        .collect();

    let nvidia = chosen.map(|a| &a["nvidia"]).filter(|n| n.is_object());
    let gpu_name = chosen.and_then(|a| a["name"].as_str()).unwrap_or("graphics card").to_owned();
    let driver = nvidia.and_then(|n| n["driver"].as_str()).map(str::to_owned);
    let driver_cuda = nvidia.and_then(|n| version(&n["driver_cuda"]));
    let compute = nvidia.and_then(|n| version(&n["compute"]));
    let image = version(&r["cuda"]["voice_image_compute"]).unwrap_or_else(|| "8.9".into());

    // The GPU narrator's own adapter (rw-hardware's voice_adapter), which need not be the one that renders.
    let voice_name = r["voice_adapter"].as_u64().and_then(|i| adapters.get(i as usize)).and_then(|a| a["name"].as_str()).unwrap_or(&gpu_name).to_owned();
    let (narration, driver_update) = match (backend.as_str(), &driver, &driver_cuda) {
        ("cuda_candidate", _, _) => (
            format!("Narration can try the {voice_name}: its driver supports CUDA {toolkit}, which the GPU narrator needs. Until a first GPU narration passes here, the processor narrates."),
            None,
        ),
        (_, Some(d), Some(c)) if compute.as_deref() == Some(image.as_str()) && older(nvidia.map(|n| &n["driver_cuda"]), &r["cuda"]["toolkit"]) => (
            format!("Narration runs on the processor. Your NVIDIA driver {d} supports CUDA {c}; the GPU narrator needs CUDA {toolkit}."),
            Some(format!(
                "An NVIDIA driver that supports CUDA {toolkit} (Reelwright recommends driver {recommended} or newer) would let the GPU narrator use your {gpu_name}. Its speed on this computer has not been measured yet. Rendering already uses the {gpu_name}, so nothing else changes."
            )),
        ),
        (_, Some(d), Some(c)) if compute.as_deref() != Some(image.as_str()) => (
            format!("Narration runs on the processor. Your {gpu_name} (compute {}) is not one the current GPU narrator was built for (compute {image}). Driver {d} reports CUDA {c}.", compute.clone().unwrap_or_else(|| "unknown".into())),
            None,
        ),
        (_, Some(d), None) => (
            format!("Narration runs on the processor. NVIDIA driver {d} did not report which CUDA version it supports."),
            Some(format!("Updating the NVIDIA driver (Reelwright recommends {recommended} or newer) and checking again would show whether the GPU narrator can use your {gpu_name}.")),
        ),
        _ => ("Narration runs on the processor. That works on every computer; it takes a few seconds for each second of speech.".into(), None),
    };

    let rendering = match chosen {
        Some(a) if a["software"] != true => format!("Rendering uses the {gpu_name} ({:.1} GiB). Recommended quality: {quality}.", gib(if nvidia.is_some() { &nvidia.unwrap()["total_memory_bytes"] } else { &a["dedicated_memory_bytes"] })),
        _ => format!("Rendering uses the processor, which is slow for 3D. Recommended quality: {quality}."),
    };
    let headline = match code.as_str() {
        "ready" => format!("This computer is ready. The {gpu_name} meets Reelwright's recommended NVIDIA requirements."),
        "driver_update_recommended" => format!("This computer can make films. A newer NVIDIA driver is recommended for the {gpu_name}."),
        "driver_too_old" => "This computer can make films on the processor. The NVIDIA driver is too old for GPU work: update it and check again.".into(),
        "card_too_old" => "This computer can make films on the processor. The NVIDIA card is too old for GPU work.".into(),
        "amd_or_intel" => format!("This computer can make films. The {gpu_name} renders; the processor narrates."),
        _ => "This computer can make films on the processor. Renders will be slow.".into(),
    };
    let space = if r["enough_space"] == true { "enough" } else { "not enough" };
    Verdict {
        code,
        voice_backend: backend,
        headline,
        narration,
        rendering,
        driver_update,
        graphics,
        processor: format!(
            "{} · {} cores, {} threads · {}",
            r["cpu"].as_str().unwrap_or("Processor"),
            r["physical_cores"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "unknown".into()),
            r["logical_processors"].as_u64().unwrap_or(0),
            r["os"].as_str().unwrap_or("Windows")
        ),
        memory: format!("{:.0} GiB memory, {:.1} GiB free now", gib(&r["ram_bytes"]), gib(&r["available_ram_bytes"])),
        disk: format!("{:.1} GiB free, {space} for the {:.1} GiB the setup needs", gib(&r["free_disk_bytes"]), gib(&r["setup_bytes"])),
        quality,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// rw-hardware's real report for this laptop (spikes/s8-hardware-fixes/laptop.json).
    fn laptop() -> Value {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hardware-laptop.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn this_laptop_narrates_on_the_processor_until_the_driver_supports_cuda_13_4() {
        let v = explain(&laptop());
        assert_eq!(v.code, "driver_update_recommended");
        assert_eq!(v.voice_backend, "cpu");
        assert!(v.narration.contains("processor") && v.narration.contains("596.21") && v.narration.contains("CUDA 13.2") && v.narration.contains("CUDA 13.4"), "{}", v.narration);
        let update = v.driver_update.as_deref().unwrap();
        assert!(update.contains("CUDA 13.4") && update.contains("615") && update.contains("RTX 4090") && update.contains("not been measured"), "{update}");
        assert!(v.rendering.contains("RTX 4090") && v.rendering.contains("4K60"), "{}", v.rendering);
        assert_eq!(v.graphics.len(), 3);
        assert_eq!(v.graphics[0].role, "Used for rendering");
        assert_eq!(v.graphics[0].driver.as_deref(), Some("NVIDIA driver 596.21 · CUDA 13.2 · compute 8.9"));
        assert!(v.graphics[2].role.starts_with("Software"));
    }

    #[test]
    fn a_driver_with_cuda_13_4_makes_the_gpu_narrator_a_candidate() {
        let mut r = laptop();
        r["adapters"][0]["nvidia"]["driver"] = "615.10".into();
        r["adapters"][0]["nvidia"]["driver_cuda"] = serde_json::json!({ "major": 13, "minor": 4 });
        r["voice_backend"] = "cuda_candidate".into();
        r["verdict"] = "ready".into();
        let v = explain(&r);
        assert!(v.narration.contains("can try") && v.driver_update.is_none(), "{}", v.narration);
        assert!(v.headline.starts_with("This computer is ready"));
    }

    /// S10 review (P2): the GPU narrator's adapter is named, not the one that renders.
    #[test]
    fn the_cuda_narration_names_the_voice_adapter_not_the_rendering_one() {
        let mut r = laptop();
        r["adapters"][0]["nvidia"]["driver"] = "615.10".into();
        r["adapters"][0]["nvidia"]["driver_cuda"] = serde_json::json!({ "major": 13, "minor": 4 });
        r["voice_backend"] = "cuda_candidate".into();
        r["voice_adapter"] = 0.into();
        r["selected_adapter"] = 1.into();
        let v = explain(&r);
        assert!(v.narration.contains("NVIDIA GeForce RTX 4090 Laptop GPU") && !v.narration.contains("Intel"), "{}", v.narration);
        assert!(v.rendering.contains("Intel(R) Arc(TM) Graphics"), "{}", v.rendering);
    }

    #[test]
    fn no_nvidia_means_the_processor_narrates_with_no_update_offered() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hardware-without-nvidia.json")).unwrap();
        let v = explain(&serde_json::from_str(&text).unwrap());
        assert!(v.narration.starts_with("Narration runs on the processor"), "{}", v.narration);
        assert!(v.driver_update.is_none());
    }
}
