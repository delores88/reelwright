# Reelwright hardware: the NVIDIA path and the hardware check

**The owner, 2026-11-24:** "We want a latest version of cuda for Nvidia computers and a way to help users check if that's the hardware they have."

## 1. Which CUDA version

**Decision: build the NVIDIA path on CUDA 13.4** (13.4.3, released 2026-10-13), and move to each newer version as soon as our GPU library supports it.

| Fact | Value | Source (checked 2026-11-24) |
|---|---|---|
| Newest CUDA Toolkit | 13.5.0, November 2026 | NVIDIA release notes and toolkit archive |
| Newest CUDA our Rust GPU library supports | **13.4** (`cudarc` 0.19.10, used by `candle` 0.11.1, has features up to `cuda-13040`) | crates.io |
| Driver floor for CUDA 13.x minor compatibility | **580 or newer**. Applications that JIT newer PTX also need a driver that supports the compiler's PTX. | [NVIDIA minor version compatibility](https://docs.nvidia.com/deploy/cuda-compatibility/latest/minor-version-compatibility.html) |
| Driver branch that matches 13.4 fully | R615 | NVIDIA release notes, table 2 |
| Cards CUDA 13 no longer supports | Maxwell, Pascal and Volta, which means anything older than the Turing generation (GTX 900 and GTX 10 series, Titan V) | NVIDIA release notes |
| Driver bundled with the toolkit on Windows | No, since 13.1 | NVIDIA release notes |

**Why not 13.5 today:** the library that lets Rust talk to CUDA does not support it yet. Building against a version the library doesn't know would be guesswork. The component list below is versioned, so moving to 13.5 later is a rebuild and a new download for users, with no change to their projects.

**What users install: nothing.** Users never install the CUDA Toolkit. The app downloads NVIDIA's redistributable runtime files as one of its components, verified by hash like every other component. Users only need a recent enough NVIDIA driver, and the hardware check tells them if theirs is too old.

**What the build machine needs:** NVIDIA's CUDA 13.4.3 component archives, unpacked into a folder outside OneDrive. No system installer, no administrator rights and no change to PATH; our build points at the folder.

| Component (Windows x64) | Size | Needed for |
|---|---|---|
| `cuda_nvcc` 13.4.92 | 33.0 MB | compiling the GPU kernels |
| `libnvvm` 13.4.92 | 60.0 MB | the compiler's back end |
| `cuda_crt` 13.4.92 | 0.2 MB | compiler runtime headers |
| `cccl` 13.3.4.3.1 | 4.0 MB | C++ headers, including `nv/target`, for the narrator kernels |
| `cuda_cudart` 13.4.92 | 2.7 MB | CUDA runtime (also shipped to users) |
| `libcublas` 13.8.0.4 | 422.4 MB | linear algebra (also shipped) |
| `libcurand` 10.4.4.72 | 56.3 MB | random numbers (also shipped) |
| `cuda_nvrtc` 13.4.92 | 320.0 MB | runtime compilation (also shipped) |
| `libnvjitlink` 13.4.92 | 281.0 MB | only if the build asks for it |

About 0.9 GB without the last one, about 1.2 GB with it. Source: `https://developer.download.nvidia.com/compute/cuda/redist/redistrib_13.4.3.json`, which lists each archive with its SHA-256. **Downloading these needs the owner's yes.**

The CUDA 13.4.3 narrator built for the laptop's compute 8.9. Its first real synthesis stopped at PTX loading on driver 596.21, which reports CUDA 13.2. The latest measured Rust CPU baseline was 2.7 seconds per second of audio. GPU speed remains unmeasured. [S8 results](../spikes/s8-hardware/RESULT.md)

## 2. Three ways the narrator can run

| Machine | Narrator runs on | Status |
|---|---|---|
| NVIDIA with a matching narrator kernel image and driver-reported CUDA 13.4 or later | CUDA candidate | local build targets compute 8.9; synthesis qualification pending |
| NVIDIA with an older or unknown driver API, or without a matching kernel image | CPU | CPU works today |
| AMD or Intel graphics | CPU first; DirectML later if the CPU is too slow | CPU works today |
| No usable GPU, or an NVIDIA card older than Turing | CPU | works today |

Each is a separate small program, because a CUDA build cannot start on a machine without NVIDIA's files. The app picks one from the hardware check.

## 3. The hardware check

**Where users meet it:**
1. **First launch:** a "Check this computer" screen, before any big download.
2. **Machines screen:** the "This computer" card, with a "Check again" button, and the same check for each render helper.
3. **Before installing:** a "Can my PC run it?" section in the Marketplace listing and the README, with a one-line command for people who want to check first.

**What it reports, in plain words:**

| Finding | What the user sees |
|---|---|
| NVIDIA card, Turing or newer, driver 615 or newer | Meets recommended NVIDIA hardware and driver requirements. Check the driver-reported CUDA version and the compute target separately for GPU narration. |
| NVIDIA card, Turing or newer, driver 580 to 614 | "A newer NVIDIA driver is recommended." CPU narration is available if the current CUDA kernel image cannot run. |
| NVIDIA card, driver older than 580 | "Your NVIDIA driver is too old for GPU acceleration. Update it and check again." Until then the app uses the CPU |
| NVIDIA card older than Turing | "This card is too old for NVIDIA acceleration. Reelwright will use your processor, which is slower." |
| AMD or Intel graphics | "Reelwright will use your [name] for 3D and your processor for voice." |
| No usable graphics card | "Reelwright will use your processor. 3D renders will be slow; consider a render helper." |

It also reports memory, free disk space against what setup needs, and which quality tier it recommends (4K60, 1080p60 or 1080p30), with the choice left to the user.

**How it detects, without assuming any vendor:**
- Every graphics adapter through Windows' own DXGI interface: name, vendor, dedicated memory.
- For NVIDIA cards: driver version, driver-supported CUDA version, memory and compute capability through NVIDIA's management library (`nvml.dll`, which ships with the driver), with `nvidia-smi` as the fallback. Compute capability 7.5 or higher means Turing or newer.
- GPU narration matches the Windows adapter LUID against devices visible to the CUDA driver and checks the full PCI address against the management data. Each row reports its local `cuda_ordinal`. The selected narration row appears in `voice_adapter`, and its CUDA device number appears in `voice_cuda_ordinal`. Both selected fields are null for CPU narration. The GPU narrator resolves the device again inside its own process before opening the model. LUIDs and PCI addresses stay out of the report.
- Nothing is sent anywhere. The result is shown on screen and saved locally.

**The pre-install check** (for the listing and README):

```powershell
rw-hardware check --plain
```

The result names every available adapter, the recommended graphics tier and the local narration choice. A CUDA candidate has the driver support and compute target required by the current narrator build. An actual GPU synthesis run is still needed to measure speed.

## 4. Build pieces
- **`crates/rw-hardware`** (backend, Codex builder): the detection library, the verdicts above as data, and a small CLI.
- **First-launch screen and the "This computer" card** (interface, Claude): show the verdicts and the driver button.
- **`rw-voice` CUDA program** (Claude): built once the component archives are approved and downloaded.
- **Component manifest entries** for NVIDIA's runtime files, fetched only on NVIDIA machines that pass the check.
