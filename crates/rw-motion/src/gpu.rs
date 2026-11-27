//! GPU backends for Skia Ganesh: Direct3D 12 (the Windows default), Vulkan (headless, for comparison
//! and for Linux later), and a CPU raster fallback.

use skia_safe::{
    AlphaType, ColorType, ImageInfo, Surface,
    gpu::{self, Budgeted, DirectContext, SurfaceOrigin},
    surfaces,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    D3d,
    Vulkan,
    Cpu,
}

impl std::str::FromStr for Backend {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> anyhow::Result<Self> {
        Ok(match s {
            "d3d" | "d3d12" => Backend::D3d,
            "vk" | "vulkan" => Backend::Vulkan,
            "cpu" | "raster" => Backend::Cpu,
            _ => anyhow::bail!("unknown backend {s} (d3d | vulkan | cpu)"),
        })
    }
}

/// Keeps the native device objects alive for as long as the Skia context lives.
pub enum Keep {
    None,
    #[cfg(windows)]
    D3d(D3dDevice),
    Vulkan(VkDevice),
}

pub struct Gpu {
    pub ctx: Option<DirectContext>,
    pub keep: Keep,
    pub backend: Backend,
    pub adapter: String,
}

impl Gpu {
    /// The OS "high performance" adapter for `backend` (whatever vendor that is).
    pub fn new(backend: Backend) -> anyhow::Result<Self> {
        Self::new_on(backend, None)
    }

    /// `adapter` is a case-insensitive part of an adapter name ("intel", "arc", "amd", "nvidia", or
    /// "warp" for Microsoft's software D3D12). `None` takes the OS "high performance" choice.
    /// Nothing here is vendor specific: every adapter goes through the same D3D12 / Vulkan calls.
    pub fn new_on(backend: Backend, adapter: Option<&str>) -> anyhow::Result<Self> {
        match backend {
            Backend::Cpu => Ok(Self { ctx: None, keep: Keep::None, backend, adapter: "CPU raster".into() }),
            #[cfg(windows)]
            Backend::D3d => {
                let dev = D3dDevice::new(adapter)?;
                let ctx = dev.make_context()?;
                let adapter = dev.adapter_name.clone();
                Ok(Self { ctx: Some(ctx), keep: Keep::D3d(dev), backend, adapter })
            }
            #[cfg(not(windows))]
            Backend::D3d => anyhow::bail!("D3D12 is Windows only"),
            Backend::Vulkan => {
                let dev = VkDevice::new(adapter)?;
                let ctx = dev.make_context()?;
                let adapter = dev.adapter_name.clone();
                Ok(Self { ctx: Some(ctx), keep: Keep::Vulkan(dev), backend, adapter })
            }
        }
    }

    /// The shipping order: Direct3D 12 on the preferred adapter, then Vulkan, then CPU raster.
    /// Never fails; the second value lists what was tried and why it was skipped.
    pub fn auto(adapter: Option<&str>) -> (Self, Vec<String>) {
        let mut notes = Vec::new();
        for b in [Backend::D3d, Backend::Vulkan] {
            match Self::new_on(b, adapter) {
                Ok(g) => return (g, notes),
                Err(e) => notes.push(format!("{b:?} unavailable: {e}")),
            }
        }
        (Self::new_on(Backend::Cpu, None).expect("CPU raster always exists"), notes)
    }

    /// Adapter names per backend, in the order `new_on` would consider them.
    pub fn list_adapters() -> Vec<String> {
        let mut out = Vec::new();
        #[cfg(windows)]
        match D3dDevice::enumerate() {
            Ok(v) => out.extend(v.into_iter().map(|(_, name, soft)| format!("D3D12: {name}{}", if soft { " (software)" } else { "" }))),
            Err(e) => out.push(format!("D3D12: enumeration failed: {e}")),
        }
        match VkDevice::enumerate() {
            Ok(v) => out.extend(v.into_iter().map(|n| format!("Vulkan: {n}"))),
            Err(e) => out.push(format!("Vulkan: unavailable: {e}")),
        }
        out.push("CPU raster".into());
        out
    }

    /// An offscreen RGBA8 render target (GPU texture, or CPU raster memory).
    pub fn surface(&mut self, w: i32, h: i32) -> anyhow::Result<Surface> {
        let info = ImageInfo::new((w, h), ColorType::RGBA8888, AlphaType::Premul, None);
        match self.ctx.as_mut() {
            Some(ctx) => gpu::surfaces::render_target(ctx, Budgeted::Yes, &info, None, SurfaceOrigin::TopLeft, None, false, None)
                .ok_or_else(|| anyhow::anyhow!("failed to create a {w}x{h} GPU render target")),
            None => surfaces::raster(&info, None, None).ok_or_else(|| anyhow::anyhow!("failed to create a raster surface")),
        }
    }

    /// Submits pending GPU work and waits for it (no-op on CPU).
    pub fn flush_sync(&mut self) {
        if let Some(ctx) = self.ctx.as_mut() {
            let _ = ctx.flush_and_submit();
            ctx.submit(gpu::SyncCpu::Yes);
        }
    }

    pub fn flush(&mut self) {
        if let Some(ctx) = self.ctx.as_mut() {
            let _ = ctx.flush_and_submit();
        }
    }
}

/// Reads RGBA8 (unpremultiplied is not needed: the stage is opaque) into `buf`.
pub fn read_rgba(surface: &mut Surface, buf: &mut [u8]) -> anyhow::Result<()> {
    let (w, h) = (surface.width(), surface.height());
    let info = ImageInfo::new((w, h), ColorType::RGBA8888, AlphaType::Premul, None);
    anyhow::ensure!(buf.len() >= (w * h * 4) as usize, "buffer too small");
    anyhow::ensure!(surface.read_pixels(&info, buf, (w * 4) as usize, (0, 0)), "read_pixels failed");
    Ok(())
}

// ------------------------------------------------------------------------------------------------
// Direct3D 12
// ------------------------------------------------------------------------------------------------
#[cfg(windows)]
pub struct D3dDevice {
    pub factory: windows::Win32::Graphics::Dxgi::IDXGIFactory4,
    pub adapter: windows::Win32::Graphics::Dxgi::IDXGIAdapter1,
    pub device: windows::Win32::Graphics::Direct3D12::ID3D12Device,
    pub queue: windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue,
    pub adapter_name: String,
}

#[cfg(windows)]
impl D3dDevice {
    /// All DXGI adapters, fastest first by the OS's own ranking: (adapter, name, is_software).
    pub fn enumerate() -> anyhow::Result<Vec<(windows::Win32::Graphics::Dxgi::IDXGIAdapter1, String, bool)>> {
        use windows::Win32::Graphics::Dxgi::*;
        use windows::core::Interface;
        let mut out = Vec::new();
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            let f6: IDXGIFactory6 = factory.cast()?;
            for i in 0.. {
                let Ok(adapter) = f6.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) else { break };
                let desc = adapter.GetDesc1()?;
                let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();
                let soft = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
                out.push((adapter, name, soft));
            }
        }
        Ok(out)
    }

    /// With no hint: the first hardware adapter, in the OS "high performance" order, that gives a
    /// D3D12 device (on this laptop the RTX 4090, on an Intel- or AMD-only PC that GPU). With a hint:
    /// the first adapter whose name contains it. The software adapter (WARP) is used only when asked for.
    pub fn new(hint: Option<&str>) -> anyhow::Result<Self> {
        use windows::Win32::Graphics::{
            Direct3D::D3D_FEATURE_LEVEL_11_0,
            Direct3D12::*,
            Dxgi::*,
        };
        let hint = hint.map(|h| h.to_lowercase());
        let want_soft = matches!(hint.as_deref(), Some("warp") | Some("software") | Some("basic"));
        let mut skipped = Vec::new();
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            for (adapter, name, soft) in Self::enumerate()? {
                let take = match hint.as_deref() {
                    _ if want_soft => soft,
                    Some(h) => !soft && name.to_lowercase().contains(h),
                    None => !soft,
                };
                if !take {
                    continue;
                }
                let mut device: Option<ID3D12Device> = None;
                if let Err(e) = D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) {
                    skipped.push(format!("{name}: {e}"));
                    continue;
                }
                let Some(device) = device else { continue };
                let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })?;
                return Ok(Self { factory, adapter, device, queue, adapter_name: format!("D3D12: {name}") });
            }
        }
        anyhow::bail!("no Direct3D 12 adapter matched {:?} ({})", hint, skipped.join("; "))
    }

    pub fn make_context(&self) -> anyhow::Result<DirectContext> {
        let bc = gpu::d3d::BackendContext {
            adapter: self.adapter.clone(),
            device: self.device.clone(),
            queue: self.queue.clone(),
            memory_allocator: None,
            protected_context: gpu::Protected::No,
        };
        unsafe { gpu::direct_contexts::make_d3d(&bc, None) }
            .ok_or_else(|| anyhow::anyhow!("Skia could not create a D3D12 context"))
    }
}

// ------------------------------------------------------------------------------------------------
// Vulkan (headless). Uses the Vulkan loader that ships with the GPU driver; no SDK needed.
// ------------------------------------------------------------------------------------------------
pub struct VkDevice {
    entry: ash::Entry,
    instance: ash::Instance,
    pdev: ash::vk::PhysicalDevice,
    device: ash::Device,
    queue: ash::vk::Queue,
    qfi: u32,
    pub adapter_name: String,
}

impl VkDevice {
    pub fn enumerate() -> anyhow::Result<Vec<String>> {
        use ash::vk;
        unsafe {
            let entry = ash::Entry::load()?;
            let app = vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 1, 0));
            let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None)?;
            let names = instance
                .enumerate_physical_devices()?
                .iter()
                .map(|pd| {
                    let props = instance.get_physical_device_properties(*pd);
                    std::ffi::CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy().to_string()
                })
                .collect();
            instance.destroy_instance(None);
            Ok(names)
        }
    }

    /// With no hint: the first discrete GPU, else the first device. With a hint: the first device
    /// whose name contains it.
    pub fn new(hint: Option<&str>) -> anyhow::Result<Self> {
        use ash::vk;
        let hint = hint.map(|h| h.to_lowercase());
        unsafe {
            let entry = ash::Entry::load()?;
            let app = vk::ApplicationInfo::default().api_version(vk::make_api_version(0, 1, 1, 0));
            let instance = entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&app), None)?;
            let pdevs = instance.enumerate_physical_devices()?;
            let mut pick = None;
            for pd in &pdevs {
                let props = instance.get_physical_device_properties(*pd);
                if let Some(h) = hint.as_deref() {
                    let n = std::ffi::CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy().to_lowercase();
                    if n.contains(h) {
                        pick = Some((*pd, props));
                        break;
                    }
                    continue;
                }
                let discrete = props.device_type == vk::PhysicalDeviceType::DISCRETE_GPU;
                if pick.is_none() || discrete {
                    pick = Some((*pd, props));
                    if discrete {
                        break;
                    }
                }
            }
            let Some((pdev, props)) = pick else {
                instance.destroy_instance(None);
                anyhow::bail!("no Vulkan device matched {hint:?}");
            };
            let name = std::ffi::CStr::from_ptr(props.device_name.as_ptr()).to_string_lossy().to_string();
            let qfi = instance
                .get_physical_device_queue_family_properties(pdev)
                .iter()
                .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                .ok_or_else(|| anyhow::anyhow!("no graphics queue"))? as u32;
            let prio = [1.0f32];
            let qci = [vk::DeviceQueueCreateInfo::default().queue_family_index(qfi).queue_priorities(&prio)];
            let device = instance.create_device(pdev, &vk::DeviceCreateInfo::default().queue_create_infos(&qci), None)?;
            let queue = device.get_device_queue(qfi, 0);
            Ok(Self { entry, instance, pdev, device, queue, qfi, adapter_name: format!("Vulkan: {name}") })
        }
    }

    pub fn make_context(&self) -> anyhow::Result<DirectContext> {
        use ash::vk::Handle;
        let entry = self.entry.clone();
        let instance = self.instance.clone();
        let get_proc = move |of: gpu::vk::GetProcOf| -> *const std::ffi::c_void {
            unsafe {
                match of {
                    gpu::vk::GetProcOf::Instance(inst, name) => {
                        let inst = ash::vk::Instance::from_raw(inst as _);
                        match entry.get_instance_proc_addr(inst, name) {
                            Some(f) => f as *const std::ffi::c_void,
                            None => std::ptr::null(),
                        }
                    }
                    gpu::vk::GetProcOf::Device(dev, name) => {
                        let dev = ash::vk::Device::from_raw(dev as _);
                        match (instance.fp_v1_0().get_device_proc_addr)(dev, name) {
                            Some(f) => f as *const std::ffi::c_void,
                            None => std::ptr::null(),
                        }
                    }
                }
            }
        };
        let bc = unsafe { gpu::vk::BackendContext::new_builder(
            self.instance.handle().as_raw() as _,
            self.pdev.as_raw() as _,
            self.device.handle().as_raw() as _,
            (self.queue.as_raw() as _, self.qfi as usize),
            &get_proc,
            None,
        )
        .build() };
        gpu::direct_contexts::make_vulkan(&bc, None).ok_or_else(|| anyhow::anyhow!("Skia could not create a Vulkan context"))
    }
}

impl Drop for VkDevice {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}
