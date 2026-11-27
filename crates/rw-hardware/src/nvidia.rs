use super::{Adapter, Nvidia, Vendor, Version, verdict};
use libloading::os::windows::Library;
use std::{
    ffi::{OsString, c_char, c_int, c_uint, c_void},
    mem::size_of,
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows::Win32::{
    System::{Com::CoTaskMemFree, SystemInformation::GetSystemDirectoryW},
    UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};

type Device = *mut c_void;
type Status = c_int;
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}
#[repr(C)]
#[derive(Default)]
struct MemoryV2 {
    version: u32,
    total: u64,
    reserved: u64,
    free: u64,
    used: u64,
}
pub(super) type Slot = (u32, u32, u32);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PciAddress {
    domain: u32,
    slot: Slot,
}
struct CudaDevice {
    ordinal: usize,
    luid: u64,
    pci: Option<PciAddress>,
}

#[derive(Clone, Default)]
struct Metrics {
    driver: Option<String>,
    driver_cuda: Option<Version>,
    memory: Option<u64>,
    compute: Option<Version>,
}
impl Metrics {
    fn complete(&self) -> bool {
        self.driver.is_some()
            && self.driver_cuda.is_some()
            && self.memory.is_some()
            && self.compute.is_some()
    }
    fn fill(&mut self, other: &Self) -> bool {
        let supplied = (self.driver.is_none() && other.driver.is_some())
            || (self.driver_cuda.is_none() && other.driver_cuda.is_some())
            || (self.memory.is_none() && other.memory.is_some())
            || (self.compute.is_none() && other.compute.is_some());
        self.driver = self.driver.take().or_else(|| other.driver.clone());
        self.driver_cuda = self.driver_cuda.or(other.driver_cuda);
        self.memory = self.memory.or(other.memory);
        self.compute = self.compute.or(other.compute);
        supplied
    }
}
struct Row {
    pci: PciAddress,
    metrics: Metrics,
}
type Rows = Vec<Row>;

pub(super) fn dxgi_slot(luid: windows::Win32::Foundation::LUID) -> Option<Slot> {
    use windows::Wdk::Graphics::Direct3D::*;
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: luid,
        ..Default::default()
    };
    unsafe {
        D3DKMTOpenAdapterFromLuid(&raw mut open).ok().ok()?;
    }
    let mut address = D3DKMT_ADAPTERADDRESS::default();
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: open.hAdapter,
        Type: KMTQAITYPE_ADAPTERADDRESS,
        pPrivateDriverData: (&raw mut address).cast(),
        PrivateDriverDataSize: size_of::<D3DKMT_ADAPTERADDRESS>() as u32,
    };
    unsafe {
        let result = D3DKMTQueryAdapterInfo(&raw mut query);
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER {
            hAdapter: open.hAdapter,
        });
        result.ok().ok()?;
    }
    Some((
        address.BusNumber,
        address.DeviceNumber,
        address.FunctionNumber,
    ))
}
#[repr(C)]
#[derive(Default)]
struct PciInfo {
    legacy: [c_char; 16],
    domain: u32,
    bus: u32,
    device: u32,
    device_id: u32,
    subsystem_id: u32,
    bus_id: [c_char; 32],
}
fn pci_address(text: &str) -> Option<PciAddress> {
    let (domain, rest) = text.split_once(':')?;
    let (bus, rest) = rest.split_once(':')?;
    let (device, function) = rest.split_once('.')?;
    let hex = |v| u32::from_str_radix(v, 16).ok();
    Some(PciAddress {
        domain: hex(domain)?,
        slot: (hex(bus)?, hex(device)?, hex(function)?),
    })
}

// The driver returns the ordinals visible to this process, including CUDA's
// device filtering and ordering. Enumeration does not create a context or submit work.
fn cuda_devices(path: &Path) -> Option<Vec<CudaDevice>> {
    unsafe {
        let lib = Library::load_with_flags(path, 0x100 | 0x800).ok()?;
        let init = lib
            .get::<unsafe extern "system" fn(c_uint) -> Status>(b"cuInit\0")
            .ok()?;
        let count = lib
            .get::<unsafe extern "system" fn(*mut c_int) -> Status>(b"cuDeviceGetCount\0")
            .ok()?;
        let device = lib
            .get::<unsafe extern "system" fn(*mut c_int, c_int) -> Status>(b"cuDeviceGet\0")
            .ok()?;
        let luid = lib
            .get::<unsafe extern "system" fn(*mut c_char, *mut c_uint, c_int) -> Status>(
                b"cuDeviceGetLuid\0",
            )
            .ok()?;
        let pci = lib
            .get::<unsafe extern "system" fn(*mut c_char, c_int, c_int) -> Status>(
                b"cuDeviceGetPCIBusId\0",
            )
            .ok();
        let mut n = 0;
        if init(0) != 0 || count(&raw mut n) != 0 {
            return None;
        }
        let mut result = Vec::new();
        for ordinal in 0..n {
            let mut native = 0;
            let mut bytes = [0u8; 8];
            let mut node = 0;
            if device(&raw mut native, ordinal) != 0
                || luid(bytes.as_mut_ptr().cast(), &raw mut node, native) != 0
                || bytes == [0; 8]
                || node == 0
            {
                // An unidentified visible device might be another node of the
                // same linked adapter. Incomplete enumeration cannot prove uniqueness.
                return None;
            }
            let mut address = [0; 32];
            let pci = pci
                .as_ref()
                .filter(|f| f(address.as_mut_ptr(), address.len() as c_int, native) == 0)
                .and_then(|_| text(&address))
                .and_then(|s| pci_address(&s));
            result.push(CudaDevice {
                ordinal: ordinal as usize,
                luid: u64::from_le_bytes(bytes),
                pci,
            });
        }
        Some(result)
    }
}
fn system_directory() -> Option<PathBuf> {
    let mut buf = vec![0; 32768];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    (len > 0 && len < buf.len()).then(|| PathBuf::from(OsString::from_wide(&buf[..len])))
}
fn install_dirs(system: &Option<PathBuf>) -> Vec<PathBuf> {
    let mut dirs = system.iter().cloned().collect::<Vec<_>>();
    unsafe {
        if let Ok(raw) = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None) {
            dirs.push(
                PathBuf::from(OsString::from_wide(raw.as_wide())).join("NVIDIA Corporation/NVSMI"),
            );
            CoTaskMemFree(Some(raw.0.cast()));
        }
    }
    dirs
}
fn text(buf: &[c_char]) -> Option<String> {
    let n = buf.iter().position(|v| *v == 0)?;
    if n == 0 {
        return None;
    }
    String::from_utf8(buf[..n].iter().map(|v| *v as u8).collect()).ok()
}
// NVML v1 memory info is available on older Windows drivers. NVML v2
// includes reserved memory in its total. Driver and capability calls use
// the exact signatures in NVIDIA's public nvml.h.
fn nvml(path: &Path) -> Option<Rows> {
    unsafe {
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32.
        let lib = Library::load_with_flags(path, 0x100 | 0x800).ok()?;
        let init = lib
            .get::<unsafe extern "C" fn() -> Status>(b"nvmlInit_v2\0")
            .ok()?;
        let shutdown = *lib
            .get::<unsafe extern "C" fn() -> Status>(b"nvmlShutdown\0")
            .ok()?;
        if init() != 0 {
            return None;
        }
        struct Shutdown(unsafe extern "C" fn() -> Status);
        impl Drop for Shutdown {
            fn drop(&mut self) {
                unsafe {
                    (self.0)();
                }
            }
        }
        let _guard = Shutdown(shutdown);
        let get_driver = lib
            .get::<unsafe extern "C" fn(*mut c_char, c_uint) -> Status>(
                b"nvmlSystemGetDriverVersion\0",
            )
            .ok();
        let count = lib
            .get::<unsafe extern "C" fn(*mut c_uint) -> Status>(b"nvmlDeviceGetCount_v2\0")
            .ok()?;
        let device = lib
            .get::<unsafe extern "C" fn(c_uint, *mut Device) -> Status>(
                b"nvmlDeviceGetHandleByIndex_v2\0",
            )
            .ok()?;
        let cc = lib
            .get::<unsafe extern "C" fn(Device, *mut c_int, *mut c_int) -> Status>(
                b"nvmlDeviceGetCudaComputeCapability\0",
            )
            .ok();
        let pci = lib
            .get::<unsafe extern "C" fn(Device, *mut PciInfo) -> Status>(
                b"nvmlDeviceGetPciInfo_v3\0",
            )
            .ok();
        let mem2 = lib
            .get::<unsafe extern "C" fn(Device, *mut MemoryV2) -> Status>(
                b"nvmlDeviceGetMemoryInfo_v2\0",
            )
            .ok();
        let mem1 = lib
            .get::<unsafe extern "C" fn(Device, *mut Memory) -> Status>(
                b"nvmlDeviceGetMemoryInfo\0",
            )
            .ok();
        let mut data = [0; 96];
        let mut n = 0;
        if count(&raw mut n) != 0 {
            return None;
        }
        let driver = get_driver
            .filter(|f| f(data.as_mut_ptr(), data.len() as u32) == 0)
            .and_then(|_| text(&data))
            .filter(|v| {
                v.split('.')
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    .is_some()
            });
        let driver_cuda = lib
            .get::<unsafe extern "C" fn(*mut c_int) -> Status>(
                b"nvmlSystemGetCudaDriverVersion_v2\0",
            )
            .ok()
            .and_then(|get| {
                let mut raw = 0;
                (get(&raw mut raw) == 0 && raw > 0).then_some(Version {
                    major: (raw / 1000) as u32,
                    minor: ((raw % 1000) / 10) as u32,
                })
            });
        let mut rows = Rows::new();
        for i in 0..n {
            let mut handle = std::ptr::null_mut();
            if device(i, &raw mut handle) != 0 || handle.is_null() {
                continue;
            }
            let (mut major, mut minor) = (0, 0);
            let compute = cc
                .as_ref()
                .filter(|f| {
                    f(handle, &raw mut major, &raw mut minor) == 0 && major > 0 && minor >= 0
                })
                .map(|_| Version {
                    major: major as u32,
                    minor: minor as u32,
                });
            let mut m2 = MemoryV2 {
                version: (2 << 24) | size_of::<MemoryV2>() as u32,
                ..Default::default()
            };
            let mut m1 = Memory::default();
            let total = if mem2
                .as_ref()
                .is_some_and(|get| get(handle, &raw mut m2) == 0)
            {
                Some(m2.total)
            } else if mem1
                .as_ref()
                .is_some_and(|get| get(handle, &raw mut m1) == 0)
            {
                Some(m1.total)
            } else {
                None
            };
            let mut info = PciInfo::default();
            let slot = pci
                .as_ref()
                .filter(|get| get(handle, &raw mut info) == 0)
                .and_then(|_| text(&info.bus_id))
                .and_then(|id| pci_address(&id));
            if let Some(pci) = slot {
                rows.push(Row {
                    pci,
                    metrics: Metrics {
                        driver: driver.clone(),
                        driver_cuda,
                        memory: total.filter(|v| *v != 0),
                        compute,
                    },
                });
            }
        }
        Some(rows)
    }
}
fn smi_output(path: &Path, args: &[&str]) -> Option<String> {
    let mut child = Command::new(path)
        .current_dir(path.parent()?)
        .args(args)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() <= Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}
fn smi(path: &Path, primary: &Rows) -> Option<Rows> {
    let devices = smi_output(
        path,
        &[
            "--query-gpu=name,pci.bus_id,driver_version,memory.total,compute_cap",
            "--format=csv,noheader,nounits",
        ],
    );
    let driver_cuda = smi_output(path, &["--version"]).and_then(|out| {
        out.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            if key.trim() != "CUDA Version" {
                return None;
            }
            let (major, minor) = value.trim().split_once('.')?;
            Some(Version {
                major: major.parse().ok()?,
                minor: minor.parse().ok()?,
            })
        })
    });
    let mut rows: Rows = devices
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut fields = line.rsplitn(5, ',').map(str::trim);
            let compute = fields.next()?.split_once('.').and_then(|(major, minor)| {
                Some(Version {
                    major: major.parse().ok()?,
                    minor: minor.parse().ok()?,
                })
            });
            let memory = fields
                .next()?
                .parse::<u64>()
                .ok()
                .and_then(|v| v.checked_mul(1 << 20))
                .filter(|v| *v > 0);
            let driver = fields.next()?.to_owned();
            let driver = driver
                .split('.')
                .next()?
                .parse::<u32>()
                .ok()
                .map(|_| driver);
            let pci = pci_address(fields.next()?)?;
            Some(Row {
                pci,
                metrics: Metrics {
                    driver,
                    driver_cuda,
                    memory,
                    compute,
                },
            })
        })
        .collect();
    // --version is driver-wide and can succeed on an SMI that lacks one
    // of the per-GPU query fields. Attach only this global capability to
    // verified primary rows that did not receive a per-device answer.
    if driver_cuda.is_some() {
        for gpu in primary {
            if !rows.iter().any(|row| row.pci == gpu.pci) {
                rows.push(Row {
                    pci: gpu.pci,
                    metrics: Metrics {
                        driver_cuda,
                        ..Default::default()
                    },
                });
            }
        }
    }
    (!rows.is_empty()).then_some(rows)
}

fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next()?;
    items.next().is_none().then_some(first)
}

fn mapped<'a>(adapter: &Adapter, devices: &'a [CudaDevice]) -> Option<&'a CudaDevice> {
    let device = unique(
        devices
            .iter()
            .filter(|d| d.luid == adapter.luid && d.luid != 0),
    )?;
    if adapter
        .slot
        .zip(device.pci)
        .is_some_and(|(slot, pci)| slot != pci.slot)
    {
        return None;
    }
    Some(device)
}

fn metrics<'a>(adapter: &Adapter, device: Option<&CudaDevice>, rows: &'a Rows) -> Option<&'a Row> {
    let full = device.and_then(|d| d.pci);
    unique(rows.iter().filter(|r| match full {
        Some(pci) => r.pci == pci,
        None => Some(r.pci.slot) == adapter.slot,
    }))
}

fn combine(
    adapters: &mut [Adapter],
    devices: &[CudaDevice],
    nvml: &Rows,
    fallback: impl FnOnce() -> Rows,
) {
    // CUDA LUIDs and Windows locations never leave this process. For a CUDA
    // candidate, require a full PCI match to the management data as well.
    let bindings: Vec<_> = adapters
        .iter()
        .map(|a| {
            let unique_dxgi = adapters
                .iter()
                .filter(|other| {
                    !other.software && other.vendor == Vendor::Nvidia && other.luid == a.luid
                })
                .count()
                == 1;
            if unique_dxgi {
                mapped(a, devices)
            } else {
                None
            }
        })
        .collect();
    let needs_smi = adapters
        .iter()
        .zip(&bindings)
        .filter(|(a, _)| !a.software && a.vendor == Vendor::Nvidia)
        .any(|(a, device)| metrics(a, *device, nvml).is_none_or(|r| !r.metrics.complete()));
    let smi = if needs_smi { fallback() } else { Vec::new() };
    for (a, device) in adapters
        .iter_mut()
        .zip(bindings)
        .filter(|(a, _)| !a.software && a.vendor == Vendor::Nvidia)
    {
        let primary = metrics(a, device, nvml);
        let backup = metrics(a, device, &smi);
        let mut data = primary.map(|r| r.metrics.clone()).unwrap_or_default();
        let mut source = "nvml";
        if let Some(row) = backup {
            if primary.is_none_or(|r| r.pci == row.pci) && data.fill(&row.metrics) {
                source = if primary.is_some() {
                    "nvml+nvidia-smi"
                } else {
                    "nvidia-smi"
                };
            }
        }
        // Report a unique CUDA ordinal even on an old driver. Selection for
        // narration independently requires qualified driver and kernel details.
        a.cuda_ordinal = device.filter(|d| d.pci.is_some()).map(|d| d.ordinal);
        let (Some(driver), Some(memory), Some(compute)) = (data.driver, data.memory, data.compute)
        else {
            continue;
        };
        a.verdict = verdict(
            a.vendor,
            false,
            driver.split('.').next().and_then(|v| v.parse().ok()),
            Some(compute),
        );
        a.nvidia = Some(Nvidia {
            driver,
            driver_cuda: data.driver_cuda,
            total_memory_bytes: memory,
            compute,
            source,
        });
    }
}

pub(crate) fn enrich(adapters: &mut [Adapter]) {
    // The legacy NVSMI tools directory is never a CUDA driver location.
    let system = system_directory();
    let dirs = install_dirs(&system);
    let devices = system
        .and_then(|d| cuda_devices(&d.join("nvcuda.dll")))
        .unwrap_or_default();
    let rows = dirs
        .iter()
        .find_map(|d| nvml(&d.join("nvml.dll")))
        .unwrap_or_default();
    combine(adapters, &devices, &rows, || {
        dirs.iter()
            .find_map(|d| smi(&d.join("nvidia-smi.exe"), &rows))
            .unwrap_or_default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CUDA, GIB, Quality, voice_row};
    fn card(luid: u64, vendor: Vendor, bus: u32, memory: u64) -> Adapter {
        Adapter {
            name: if vendor == Vendor::Nvidia {
                "identical GPU".into()
            } else {
                "graphics".into()
            },
            luid,
            slot: Some((bus, 0, 0)),
            vendor,
            dedicated_memory_bytes: memory,
            software: false,
            nvidia: None,
            cuda_ordinal: None,
            quality: Quality::Hd60,
            verdict: verdict(vendor, false, None, None),
        }
    }

    #[test]
    fn mixed_devices_use_visible_ordinals_and_fill_only_missing_nvml_fields() {
        let a = PciAddress {
            domain: 0,
            slot: (1, 0, 0),
        };
        let b = PciAddress {
            domain: 1,
            slot: (2, 0, 0),
        };
        let devices = [
            CudaDevice {
                ordinal: 0,
                luid: 30,
                pci: Some(b),
            },
            CudaDevice {
                ordinal: 1,
                luid: 20,
                pci: Some(a),
            },
        ];
        let cards = || {
            vec![
                card(10, Vendor::Intel, 0, 0),
                card(20, Vendor::Nvidia, 1, 16 * GIB),
                card(30, Vendor::Nvidia, 2, 24 * GIB),
            ]
        };
        let complete = Metrics {
            driver: Some("615.10".into()),
            driver_cuda: Some(CUDA.toolkit),
            memory: Some(24 * GIB),
            compute: Some(CUDA.voice_image_compute),
        };
        let nvml = vec![
            Row {
                pci: a,
                metrics: Metrics {
                    memory: Some(16 * GIB),
                    ..complete.clone()
                },
            },
            Row {
                pci: b,
                metrics: Metrics {
                    driver_cuda: None,
                    memory: None,
                    ..complete.clone()
                },
            },
        ];
        let fallback = || {
            vec![
                Row {
                    pci: PciAddress {
                        domain: 0,
                        slot: b.slot,
                    },
                    metrics: Metrics {
                        memory: Some(2 * GIB),
                        ..complete.clone()
                    },
                },
                Row {
                    pci: b,
                    metrics: Metrics {
                        driver: Some("older conflicting value".into()),
                        ..complete.clone()
                    },
                },
            ]
        };
        let mut adapters = cards();
        combine(&mut adapters, &devices, &nvml, fallback);
        assert_eq!(voice_row(&adapters, None), Some(2));
        assert_eq!(adapters[2].cuda_ordinal, Some(0));
        assert_eq!(voice_row(&adapters, Some(1)), Some(1));
        assert_eq!(voice_row(&adapters, Some(2)), None);
        let n = adapters[2].nvidia.as_ref().unwrap();
        assert_eq!(
            (&n.driver[..], n.driver_cuda, n.total_memory_bytes, n.source),
            ("615.10", Some(CUDA.toolkit), 24 * GIB, "nvml+nvidia-smi")
        );
        println!(
            "DXGI row 2 selected CUDA ordinal 0; lower-memory row 1 mapped to ordinal 1. Matching full PCI address supplied missing driver CUDA and memory and preserved NVML driver."
        );

        let mut hidden = cards();
        combine(&mut hidden, &devices[..1], &nvml, fallback);
        assert_eq!(hidden[1].cuda_ordinal, None);
        assert_eq!(voice_row(&hidden, Some(1)), None);
        let mut ambiguous = cards();
        let same = [
            CudaDevice {
                ordinal: 0,
                luid: 20,
                pci: Some(a),
            },
            CudaDevice {
                ordinal: 1,
                luid: 20,
                pci: Some(b),
            },
        ];
        combine(&mut ambiguous, &same, &nvml, fallback);
        assert_eq!(voice_row(&ambiguous, None), None);
        let mut mismatch = cards();
        combine(
            &mut mismatch,
            &[CudaDevice {
                ordinal: 0,
                luid: 20,
                pci: Some(b),
            }],
            &nvml,
            fallback,
        );
        assert_eq!(voice_row(&mismatch, None), None);
        println!(
            "Hidden, ambiguous and conflicting adapter identities refused; equal GPU labels never supply an ordinal."
        );

        let mut duplicate_dxgi = vec![
            card(20, Vendor::Nvidia, 1, 16 * GIB),
            card(20, Vendor::Nvidia, 1, 16 * GIB),
        ];
        combine(&mut duplicate_dxgi, &devices, &nvml, fallback);
        assert_eq!(voice_row(&duplicate_dxgi, None), None);

        let mut full = vec![card(20, Vendor::Nvidia, 1, 16 * GIB)];
        combine(&mut full, &devices, &nvml, || {
            panic!("complete NVML should skip nvidia-smi")
        });
        assert_eq!(full[0].cuda_ordinal, Some(1));
    }
}
