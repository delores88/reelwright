//! This computer: whatever graphics hardware it has, and its free disk.
//!
//! Reelwright runs on any graphics hardware (NVIDIA, AMD, Intel Arc or
//! integrated, or none), so nothing here assumes `nvidia-smi` exists. The
//! adapters come from DXGI, the list Windows itself draws with. When an
//! NVIDIA card is present and `nvidia-smi` answers, its reading adds the
//! memory in use and the driver version; when it doesn't, nothing is lost.

use crate::protocol::{NVIDIA_SMI_ARGS, parse_nvidia_smi};
use crate::ssh::{Ran, run_process};
use serde::Serialize;
use std::{path::Path, process::Command, time::Duration};

/// One graphics adapter on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalGpu {
    pub name: String,
    /// "nvidia", "amd", "intel", "qualcomm" or "other".
    pub vendor: String,
    /// Dedicated video memory. None for a chip that only shares system
    /// memory (most integrated graphics).
    pub vram_total_mb: Option<u32>,
    /// In use right now; known only for NVIDIA cards with a working driver.
    pub vram_used_mb: Option<u32>,
    pub driver: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LocalMachine {
    pub hostname: String,
    /// Empty means no graphics adapter was found: rendering uses the CPU.
    pub gpus: Vec<LocalGpu>,
    /// Free and total space on the drive that holds Reelwright's data.
    pub disk_free_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    pub disk_label: String,
}

pub fn vendor_name(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10DE => "nvidia",
        0x1002 | 0x1022 => "amd",
        0x8086 => "intel",
        0x5143 | 0x4D4F4351 => "qualcomm",
        _ => "other",
    }
}

/// An adapter as DXGI describes it.
#[derive(Clone, Debug)]
pub struct RawAdapter {
    pub name: String,
    pub vendor_id: u32,
    pub dedicated_bytes: u64,
    pub software: bool,
}

/// Dedicated memory below this is a placeholder an integrated chip reports,
/// not memory of its own.
const SHARED_ONLY_BELOW_MB: u64 = 512;

/// Turn DXGI's list into what is shown: software renderers are left out, an
/// adapter listed twice appears once, and real cards come before integrated
/// graphics.
pub fn adapters_to_gpus(raw: &[RawAdapter]) -> Vec<LocalGpu> {
    let mut gpus: Vec<LocalGpu> = Vec::new();
    for adapter in raw {
        let name = crate::error::display_text(&adapter.name, 96);
        // 0x1414 is Microsoft's software renderer and remote-display driver.
        if adapter.software || adapter.vendor_id == 0x1414 || name.is_empty() {
            continue;
        }
        let megabytes = adapter.dedicated_bytes / (1024 * 1024);
        let gpu = LocalGpu {
            name,
            vendor: vendor_name(adapter.vendor_id).to_owned(),
            vram_total_mb: (megabytes >= SHARED_ONLY_BELOW_MB).then_some(megabytes as u32),
            vram_used_mb: None,
            driver: None,
        };
        if !gpus.iter().any(|g| g.name == gpu.name && g.vendor == gpu.vendor) {
            gpus.push(gpu);
        }
    }
    gpus.sort_by_key(|gpu| std::cmp::Reverse(gpu.vram_total_mb.unwrap_or(0)));
    gpus
}

/// Add what `nvidia-smi` knows to the NVIDIA cards in `gpus`, matched by
/// name. `smi_output` is None when the tool is absent or failed.
pub fn enrich_nvidia(gpus: &mut [LocalGpu], smi_output: Option<&str>) {
    let Some(output) = smi_output else { return };
    let mut readings = parse_nvidia_smi(output);
    for gpu in gpus.iter_mut().filter(|g| g.vendor == "nvidia") {
        if let Some(at) = readings.iter().position(|r| r.name == gpu.name) {
            let reading = readings.remove(at);
            gpu.vram_total_mb = Some(reading.vram_total_mb);
            gpu.vram_used_mb = Some(reading.vram_used_mb);
            gpu.driver = Some(reading.driver);
        }
    }
}

#[cfg(windows)]
fn dxgi_adapters() -> Vec<RawAdapter> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    let mut found = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return found;
    };
    for index in 0..16 {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let length = desc
            .Description
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(desc.Description.len());
        found.push(RawAdapter {
            name: String::from_utf16_lossy(&desc.Description[..length]),
            vendor_id: desc.VendorId,
            dedicated_bytes: desc.DedicatedVideoMemory as u64,
            software: (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0,
        });
    }
    found
}
#[cfg(not(windows))]
fn dxgi_adapters() -> Vec<RawAdapter> {
    Vec::new()
}

#[cfg(windows)]
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    use windows::{Win32::Storage::FileSystem::GetDiskFreeSpaceExW, core::HSTRING};
    let (mut free, mut total) = (0u64, 0u64);
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(path.as_os_str()), Some(&mut free), Some(&mut total), None) }.ok()?;
    Some((free, total))
}
#[cfg(not(windows))]
pub fn disk_space(_: &Path) -> Option<(u64, u64)> {
    None
}

/// What this computer has. `data_dir` is where Reelwright keeps its data.
pub fn this_computer(data_dir: &Path) -> LocalMachine {
    let mut gpus = adapters_to_gpus(&dxgi_adapters());
    if gpus.iter().any(|g| g.vendor == "nvidia") {
        let mut command = Command::new("nvidia-smi");
        command.args(NVIDIA_SMI_ARGS);
        let output = match run_process(command, &[], Duration::from_secs(8)) {
            Ok(Ran::Exited((Some(0), stdout, _))) => Some(String::from_utf8_lossy(&stdout).into_owned()),
            _ => None,
        };
        enrich_nvidia(&mut gpus, output.as_deref());
    }
    // The nearest folder that exists, so the answer is about the right drive
    // even before the data folder has been created.
    let existing = data_dir.ancestors().find(|p| p.exists());
    let space = existing.and_then(disk_space);
    LocalMachine {
        hostname: crate::error::display_text(&std::env::var("COMPUTERNAME").unwrap_or_default(), 64),
        gpus,
        disk_free_bytes: space.map(|s| s.0),
        disk_total_bytes: space.map(|s| s.1),
        disk_label: data_dir
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(name: &str, vendor_id: u32, dedicated_mb: u64, software: bool) -> RawAdapter {
        RawAdapter {
            name: name.into(),
            vendor_id,
            dedicated_bytes: dedicated_mb * 1024 * 1024,
            software,
        }
    }

    #[test]
    fn any_vendor_is_listed_and_software_renderers_are_not() {
        // This laptop's shape: an Intel Arc chip sharing memory, an NVIDIA
        // card, and Microsoft's software renderer.
        let laptop = [
            raw("Intel(R) Arc(TM) Graphics", 0x8086, 128, false),
            raw("NVIDIA GeForce RTX 4090 Laptop GPU", 0x10DE, 16048, false),
            raw("Microsoft Basic Render Driver", 0x1414, 0, true),
            raw("NVIDIA GeForce RTX 4090 Laptop GPU", 0x10DE, 16048, false),
        ];
        let gpus = adapters_to_gpus(&laptop);
        assert_eq!(gpus.len(), 2);
        assert_eq!((gpus[0].vendor.as_str(), gpus[0].vram_total_mb), ("nvidia", Some(16048)));
        assert_eq!(gpus[1].name, "Intel(R) Arc(TM) Graphics");
        assert_eq!((gpus[1].vendor.as_str(), gpus[1].vram_total_mb), ("intel", None));
        // AMD and unknown vendors appear with what is known about them.
        let amd = adapters_to_gpus(&[raw("AMD Radeon RX 7900 XTX", 0x1002, 24560, false), raw("Mystery Card", 0xABCD, 8192, false)]);
        assert_eq!(amd[0].vendor, "amd");
        assert_eq!((amd[1].vendor.as_str(), amd[1].vram_total_mb), ("other", Some(8192)));
        // No adapter at all (a server, a virtual machine): CPU only.
        assert!(adapters_to_gpus(&[raw("Microsoft Basic Render Driver", 0x1414, 0, true)]).is_empty());
        assert!(adapters_to_gpus(&[]).is_empty());
    }

    #[test]
    fn nvidia_smi_only_adds_detail_and_its_absence_changes_nothing() {
        let adapters = [
            raw("NVIDIA GeForce RTX 4090 Laptop GPU", 0x10DE, 16048, false),
            raw("AMD Radeon(TM) Graphics", 0x1002, 512, false),
        ];
        let mut gpus = adapters_to_gpus(&adapters);
        let before = gpus.clone();
        enrich_nvidia(&mut gpus, None);
        assert_eq!(gpus, before, "no nvidia-smi, no change");
        enrich_nvidia(&mut gpus, Some("'nvidia-smi' is not recognized as an internal or external command"));
        assert_eq!(gpus, before, "a failing nvidia-smi, no change");
        enrich_nvidia(&mut gpus, Some("0, NVIDIA GeForce RTX 4090 Laptop GPU, 16376, 1809, 596.21, 3, 50\n"));
        assert_eq!(
            (gpus[0].vram_total_mb, gpus[0].vram_used_mb, gpus[0].driver.as_deref()),
            (Some(16376), Some(1809), Some("596.21"))
        );
        // The AMD chip is untouched by an NVIDIA tool.
        assert_eq!(gpus[1], before[1]);
    }

    #[test]
    fn this_computer_never_fails_whatever_hardware_is_here() {
        let machine = this_computer(Path::new("Z:\\does\\not\\exist\\Reelwright"));
        assert!(machine.gpus.len() <= 16);
        let machine = this_computer(&std::env::temp_dir().join("reelwright-not-created-yet"));
        if cfg!(windows) {
            assert!(machine.disk_total_bytes.unwrap_or(0) > 0);
            assert!(machine.disk_free_bytes <= machine.disk_total_bytes);
        }
    }
}
