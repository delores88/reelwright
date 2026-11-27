//! Local Windows hardware discovery. Reports contain capabilities and capacities only.
#[allow(dead_code)]
#[path = "../../rw-components/src/disk.rs"]
mod disk;
mod nvidia;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    fmt,
    path::{Component, Path, Prefix},
};
use sysinfo::{CpuRefreshKind, System};
use windows::{
    Win32::{
        Graphics::Dxgi::*,
        Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW},
    },
    core::HSTRING,
};

pub const GIB: u64 = 1 << 30;
/// Initial setup estimate; callers can pass the byte total for a selected component set.
pub const DEFAULT_SETUP_BYTES: u64 = 5 * GIB;
#[derive(Clone, Copy, Debug, PartialOrd, Ord, PartialEq, Eq, Serialize)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}
#[derive(Clone, Copy, Serialize)]
pub struct CudaPolicy {
    pub toolkit: Version,
    pub minimum_driver: u32,
    pub recommended_driver: u32,
    pub minimum_compute: Version,
    /// Architecture of the current narrator build, including native kernels.
    pub voice_image_compute: Version,
}
pub const CUDA: CudaPolicy = CudaPolicy {
    toolkit: Version {
        major: 13,
        minor: 4,
    },
    minimum_driver: 580,
    recommended_driver: 615,
    minimum_compute: Version { major: 7, minor: 5 },
    voice_image_compute: Version { major: 8, minor: 9 },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Other,
}
#[derive(Debug, PartialEq, Clone, Serialize)]
pub struct Nvidia {
    pub driver: String,
    /// Maximum CUDA API level the installed driver advertises.
    pub driver_cuda: Option<Version>,
    pub total_memory_bytes: u64,
    pub compute: Version,
    pub source: &'static str,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceBackend {
    Cpu,
    CudaCandidate,
}
fn voice_backend(adapter: &Adapter) -> VoiceBackend {
    if adapter.cuda_ordinal.is_some()
        && matches!(
            adapter.verdict,
            Verdict::Ready | Verdict::DriverUpdateRecommended
        )
        && adapter.nvidia.as_ref().is_some_and(|n| {
            n.driver_cuda.is_some_and(|version| version >= CUDA.toolkit)
                && n.compute == CUDA.voice_image_compute
        })
    {
        VoiceBackend::CudaCandidate
    } else {
        VoiceBackend::Cpu
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Ready,
    DriverUpdateRecommended,
    DriverTooOld,
    CardTooOld,
    AmdOrIntel,
    NvidiaDetailsUnavailable,
    OtherGraphics,
    NoUsableGpu,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Quality {
    #[serde(rename = "4K60")]
    Uhd60,
    #[serde(rename = "1080p60")]
    Hd60,
    #[serde(rename = "1080p30")]
    Hd30,
}
impl fmt::Display for Quality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Uhd60 => "4K60",
            Self::Hd60 => "1080p60",
            Self::Hd30 => "1080p30",
        })
    }
}
#[derive(Serialize)]
pub struct Adapter {
    #[serde(skip)]
    slot: Option<nvidia::Slot>,
    #[serde(skip)]
    luid: u64,
    /// CUDA Driver API ordinal in this process. None if no unique identity matches.
    pub cuda_ordinal: Option<usize>,
    pub name: String,
    pub vendor: Vendor,
    pub dedicated_memory_bytes: u64,
    pub software: bool,
    pub nvidia: Option<Nvidia>,
    pub verdict: Verdict,
    pub quality: Quality,
}
pub fn verdict(
    vendor: Vendor,
    software: bool,
    driver_major: Option<u32>,
    compute: Option<Version>,
) -> Verdict {
    if software {
        return Verdict::NoUsableGpu;
    }
    match vendor {
        Vendor::Amd | Vendor::Intel => Verdict::AmdOrIntel,
        Vendor::Other => Verdict::OtherGraphics,
        Vendor::Nvidia if compute.is_some_and(|c| c < CUDA.minimum_compute) => Verdict::CardTooOld,
        Vendor::Nvidia if driver_major.is_some_and(|d| d < CUDA.minimum_driver) => {
            Verdict::DriverTooOld
        }
        Vendor::Nvidia => match (driver_major, compute) {
            (Some(driver), Some(_)) if driver >= CUDA.recommended_driver => Verdict::Ready,
            (Some(_), Some(_)) => Verdict::DriverUpdateRecommended,
            _ => Verdict::NvidiaDetailsUnavailable,
        },
    }
}
fn quality(software: bool, memory: u64) -> Quality {
    if !software && memory >= 12 * GIB {
        Quality::Uhd60
    } else if !software && memory >= 6 * GIB {
        Quality::Hd60
    } else {
        Quality::Hd30
    }
}
impl Verdict {
    fn priority(self) -> u8 {
        match self {
            Self::Ready => 7,
            Self::DriverUpdateRecommended => 6,
            Self::AmdOrIntel => 5,
            Self::OtherGraphics => 4,
            Self::DriverTooOld => 3,
            Self::CardTooOld => 2,
            Self::NvidiaDetailsUnavailable => 1,
            Self::NoUsableGpu => 0,
        }
    }
    fn sentence(self, name: &str, memory: u64) -> String {
        let memory_gib = memory as f64 / GIB as f64;
        match self {
            Self::Ready => format!(
                "Your {name} with {memory_gib:.1} GiB meets the recommended NVIDIA hardware and driver requirements."
            ),
            Self::DriverUpdateRecommended => format!("A newer NVIDIA driver is recommended for your {name}."),
            Self::DriverTooOld => "Your NVIDIA driver is too old for GPU acceleration. Update it and check again.".into(),
            Self::CardTooOld => "This card is too old for NVIDIA acceleration. Reelwright will use your processor, which is slower.".into(),
            Self::AmdOrIntel => format!("Reelwright will use your {name} for 3D and your processor for voice."),
            Self::NvidiaDetailsUnavailable => format!("Your {name} was detected. NVIDIA driver details are unavailable. Voice will use your processor."),
            Self::OtherGraphics => format!("Reelwright detected {name}. Voice will use your processor."),
            Self::NoUsableGpu => "Reelwright will use your processor. 3D renders will be slow.".into(),
        }
    }
}
#[derive(Serialize)]
pub struct Report {
    pub cuda: CudaPolicy,
    pub os: String,
    pub cpu: String,
    pub physical_cores: Option<usize>,
    pub logical_processors: usize,
    pub ram_bytes: u64,
    pub available_ram_bytes: u64,
    pub free_disk_bytes: u64,
    pub setup_bytes: u64,
    pub enough_space: bool,
    pub adapters: Vec<Adapter>,
    pub selected_adapter: Option<usize>,
    /// Index in adapters for narration; it may differ from the graphics choice.
    pub voice_adapter: Option<usize>,
    /// CUDA device number for the selected narrator, independent of DXGI order.
    pub voice_cuda_ordinal: Option<usize>,
    pub voice_backend: VoiceBackend,
    pub verdict: Verdict,
    pub recommended_quality: Quality,
}

fn local_disk_space(path: &Path) -> Result<u64> {
    let path = std::path::absolute(path)?;
    ensure!(
        matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_))),
        "choose a directory on a local drive"
    );
    let root = path.ancestors().last().context("missing drive root")?;
    // Local removable, fixed, optical and RAM volumes. Reject network drives
    // before opening a path. Pin ordinary directories so a nested junction
    // cannot redirect the space check to an SMB server.
    ensure!(
        matches!(
            unsafe { GetDriveTypeW(&HSTRING::from(root.as_os_str())) },
            2 | 3 | 5 | 6
        ),
        "choose a local volume"
    );
    let held = disk::Dir::root(&path, false)?;
    let mut free = 0;
    unsafe {
        GetDiskFreeSpaceExW(
            &HSTRING::from(held.path().as_os_str()),
            Some(&raw mut free),
            None,
            None,
        )
        .context("cannot check disk space at the requested folder")?;
    }
    Ok(free)
}
fn scan_adapters(include_nvidia: bool) -> Result<Vec<Adapter>> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut adapters = Vec::new();
    for i in 0.. {
        let card = match unsafe { factory.EnumAdapters1(i) } {
            Ok(v) => v,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.into()),
        };
        let desc = unsafe { card.GetDesc1()? };
        let name = String::from_utf16_lossy(
            &desc.Description[..desc
                .Description
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(desc.Description.len())],
        );
        let vendor = match desc.VendorId {
            0x10de => Vendor::Nvidia,
            0x1002 | 0x1022 => Vendor::Amd,
            0x8086 => Vendor::Intel,
            _ => Vendor::Other,
        };
        let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
        let memory = desc.DedicatedVideoMemory as u64;
        adapters.push(Adapter {
            luid: ((desc.AdapterLuid.HighPart as u32 as u64) << 32)
                | u64::from(desc.AdapterLuid.LowPart),
            cuda_ordinal: None,
            slot: if include_nvidia && !software && vendor == Vendor::Nvidia {
                nvidia::dxgi_slot(desc.AdapterLuid)
            } else {
                None
            },
            name,
            vendor,
            software,
            dedicated_memory_bytes: memory,
            quality: quality(software, memory),
            nvidia: None,
            verdict: verdict(vendor, software, None, None),
        });
    }
    if include_nvidia
        && adapters
            .iter()
            .any(|a| !a.software && a.vendor == Vendor::Nvidia)
    {
        nvidia::enrich(&mut adapters);
    }
    Ok(adapters)
}

fn voice_row(adapters: &[Adapter], requested: Option<usize>) -> Option<usize> {
    adapters
        .iter()
        .enumerate()
        .filter(|(_, a)| {
            voice_backend(a) == VoiceBackend::CudaCandidate
                && requested.is_none_or(|o| a.cuda_ordinal == Some(o))
        })
        .max_by_key(|(_, a)| a.dedicated_memory_bytes)
        .map(|(index, _)| index)
}

/// Recheck the visible device namespace inside the narrator process, immediately
/// before opening the Candle device. An explicitly requested ordinal must qualify too.
pub fn narration_ordinal(requested: Option<usize>) -> Result<usize> {
    let adapters = scan_adapters(true)?;
    let row = voice_row(&adapters, requested)
        .context("no verified CUDA narrator device meets the driver and kernel requirements; use CPU narration")?;
    adapters[row]
        .cuda_ordinal
        .context("CUDA ordinal unavailable")
}

pub fn check(path: &Path, setup_bytes: u64, include_nvidia: bool) -> Result<Report> {
    let free = local_disk_space(path)?;
    let adapters = scan_adapters(include_nvidia)?;
    let selected_adapter = adapters
        .iter()
        .enumerate()
        .filter(|(_, a)| !a.software)
        .max_by_key(|(_, a)| (a.verdict.priority(), a.dedicated_memory_bytes))
        .map(|(i, _)| i);
    let best = selected_adapter.map(|i| &adapters[i]);
    let (verdict, recommended_quality) = best
        .map(|a| (a.verdict, a.quality))
        .unwrap_or((Verdict::NoUsableGpu, Quality::Hd30));
    let voice_adapter = voice_row(&adapters, None);
    let voice_cuda_ordinal = voice_adapter.and_then(|i| adapters[i].cuda_ordinal);
    let voice_backend = if voice_adapter.is_some() {
        VoiceBackend::CudaCandidate
    } else {
        VoiceBackend::Cpu
    };
    let mut system = System::new();
    system.refresh_cpu_specifics(CpuRefreshKind::new());
    system.refresh_memory();
    Ok(Report {
        cuda: CUDA,
        os: System::long_os_version().unwrap_or_else(|| "Windows".into()),
        cpu: system
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_owned())
            .unwrap_or_else(|| "Unknown".into()),
        physical_cores: system.physical_core_count(),
        logical_processors: system.cpus().len(),
        ram_bytes: system.total_memory(),
        available_ram_bytes: system.available_memory(),
        free_disk_bytes: free,
        setup_bytes,
        enough_space: free >= setup_bytes,
        adapters,
        selected_adapter,
        voice_adapter,
        voice_cuda_ordinal,
        voice_backend,
        verdict,
        recommended_quality,
    })
}
impl Report {
    pub fn plain(&self) -> String {
        let mut lines = vec![format!(
            "{} · {} ({} physical cores, {} logical processors).",
            self.os,
            self.cpu,
            self.physical_cores
                .map(|n| n.to_string())
                .unwrap_or_else(|| "unknown".into()),
            self.logical_processors
        )];
        for (i, a) in self.adapters.iter().enumerate() {
            if a.software {
                lines.push(format!("{} is a software adapter.", a.name));
                continue;
            }
            if Some(i) == self.selected_adapter {
                lines.push(a.verdict.sentence(&a.name, a.dedicated_memory_bytes));
            } else {
                lines.push(format!(
                    "{} is also present with {:.2} GiB of dedicated memory.",
                    a.name,
                    a.dedicated_memory_bytes as f64 / GIB as f64
                ));
            }
            if let Some(n) = &a.nvidia {
                lines.push(format!(
                    "NVIDIA driver {}, compute capability {}.{}, {:.1} GiB total GPU memory.",
                    n.driver,
                    n.compute.major,
                    n.compute.minor,
                    n.total_memory_bytes as f64 / GIB as f64
                ));
                if Some(i) == self.selected_adapter {
                    let version = n
                        .driver_cuda
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "unknown".into());
                    lines.push(format!("The driver reports CUDA {version}."));
                    if self.voice_backend == VoiceBackend::Cpu {
                        lines.push(format!(
                            "Use CPU narration. The current GPU narrator needs CUDA {} driver support and a matching compute {} kernel image.",
                            CUDA.toolkit, CUDA.voice_image_compute
                        ));
                    }
                }
            }
        }
        if let Some(i) = self.voice_adapter {
            lines.push(format!(
                "{} meets the current GPU narrator's driver and kernel requirements.",
                self.adapters[i].name
            ));
        }
        if self.verdict == Verdict::NoUsableGpu {
            lines.push(self.verdict.sentence("", 0));
        }
        let space = if self.enough_space {
            "enough"
        } else {
            "insufficient"
        };
        lines.push(format!(
            "{:.1} GiB system memory. {:.1} GiB free disk space, {space} for the {:.1} GiB setup estimate.",
            self.ram_bytes as f64 / GIB as f64,
            self.free_disk_bytes as f64 / GIB as f64,
            self.setup_bytes as f64 / GIB as f64
        ));
        lines.push(format!(
            "Recommended quality: {}.",
            self.recommended_quality
        ));
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn required_synthetic_verdicts() {
        for (name, vendor, software, driver, capability, want) in [
            (
                "driver 572, Turing",
                Vendor::Nvidia,
                false,
                Some(572),
                Some(Version { major: 7, minor: 5 }),
                Verdict::DriverTooOld,
            ),
            (
                "driver 615, compute 6.1",
                Vendor::Nvidia,
                false,
                Some(615),
                Some(Version { major: 6, minor: 1 }),
                Verdict::CardTooOld,
            ),
            (
                "AMD only",
                Vendor::Amd,
                false,
                None,
                None,
                Verdict::AmdOrIntel,
            ),
            (
                "software only",
                Vendor::Other,
                true,
                None,
                None,
                Verdict::NoUsableGpu,
            ),
        ] {
            let got = verdict(vendor, software, driver, capability);
            println!("{name} -> {got:?}");
            assert_eq!(got, want)
        }
    }
}
