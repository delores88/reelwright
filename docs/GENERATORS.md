# Generated footage, stills and music: what is real on 2026-11-24

Research for `STYLES-AND-OUTPUT.md` §2 "Build" and §3. Nothing was downloaded or run; every number below is from a page, not from this laptop.
Marks: **[V]** checked on the official page or repository; **[3P]** reported by third parties only; **[inf]** my inference.
Constraint used: native code first; since the owner's 2026-11-24 change, a hidden helper utility (for example embedded Python) is allowed where no native route exists. Each section gives both routes.

## Verdict

- **Video: go native, and test it now.** `stable-diffusion.cpp` (C++, MIT) runs Wan 2.1/2.2, LTX-2.3/2.5, HunyuanVideo 1.5 and LingBot-Video. It publishes Windows builds for CUDA 12, Vulkan, ROCm and CPU on every commit. That covers NVIDIA, AMD and Intel with no Python. Run it as a sidecar program, the way we run ffmpeg. Nobody has published its speed on a 4090, so the first experiment measures it.
- **First video model: Wan 2.2 TI2V-5B.** It is Apache 2.0, does text-to-video and image-to-video in one model, and makes 720p at 24 fps. It is the only strong model with clean terms that fits 16 GB. LTX-2.x is the quality upgrade, but it is not free for entities with $10M+ revenue. HunyuanVideo 1.5 and MiniMax-H3 have territory exclusions that rule them out for a worldwide app.
- **Stills: Z-Image-Turbo, FLUX.2 [klein] 4B and Qwen-Image / Qwen-Image-Edit**, all Apache 2.0 and all in the same runtime. Avoid Qwen-Image-2.1 (research licence only) and the FLUX non-commercial models.
- **Music: this changes D9.** `acestep.cpp` is a native C++/GGML port of ACE-Step 1.5 (MIT), runs on CUDA, Vulkan, ROCm and CPU, and needs about 5.7 GB of weights. A native "build a track" feature now looks feasible. The owner has to judge it by ear.
- **Cloud:** OpenAI's Sora API is gone (shut down 2026-09-24). A single Runway API key reaches Runway, Veo, Kling, Seedance, Wan 3 and Gemini Omni, plus Eleven Music. Google's Gemini API offers Veo/Omni and Lyria directly.
- **Helper-utility route (embedded Python + PyTorch):** keep it in reserve only. It costs about 2 GB compressed for torch alone, and AMD support on Windows covers only recent Radeon cards. Nothing on the shortlist needs it today.

## 1. Running video models without Python

| Route | What is real | Mark / source |
|---|---|---|
| **stable-diffusion.cpp** (leejet) | Video: "Wan2.1/Wan2.2", "MiniMax-H3", "LTX-2.3/LTX-2.5", "HunyuanVideo 1.5", "LingBot-Video". Backends: CPU, CUDA, Vulkan, Metal, OpenCL, SYCL. Weights: safetensors and GGUF, with a built-in convert-to-GGUF mode. LoRA support. MIT licence. News lists Wan support from 2025-09-06, LTX-2.5 from 2026-08-20 and MiniMax-H3-Image from 2026-11-11, so it is actively maintained. | [V] https://github.com/leejet/stable-diffusion.cpp (README, LICENSE) |
| Its Windows builds | Release `master-1127-79dc7ca` (2026-11-24) ships `sd-…-bin-win-cuda12-x64.zip`, `…-win-vulkan-x64.zip`, `…-win-rocm-10.1.0-x64.zip`, `…-win-cpu-x64.zip` and `cudart-sd-bin-win-cu12-x64.zip`. Releases are per-commit, not stable versions, so we must pin one build and verify it like any other component. | [V] https://github.com/leejet/stable-diffusion.cpp/releases |
| Memory controls | `--offload-to-cpu`, `--vae-tiling`, temporal tiling for the TI2V-5B VAE, flash attention, and a tiny VAE (taehv) to cut decode memory. | [V] docs/models/wan.md, docs/guides/performance.md in the repo |
| Measured speed | **No 16 GB or 24 GB NVIDIA figure is published.** One RX 7600 XT (16 GB, ROCm, Linux) user took "27 min 15 seconds for a 2 second clip" at 832×480 with the VAE on the CPU. The VAE wanted 20.9 GB at that size, and 12.2 GB at 640×360. A later reply says TI2V-5B "fits in maybe 6-8 GB memory with q4k_m quants" now that taehv is supported. | [3P] https://github.com/leejet/stable-diffusion.cpp/discussions/868 |
| Rust bindings `diffusion-rs` | They exist, but `diffusion-rs-sys` 0.1.19 is dated 2026-03-02, and its README reports Windows Vulkan/ROCm link problems. **Don't link it; run `sd-cli.exe` or `sd-server` as a sidecar.** | [3P] https://docs.rs/crate/diffusion-rs/latest |
| **candle** | Has image models (stable-diffusion, SD3, flux) and musicgen, but **no video model** (no Wan, LTX, Hunyuan, CogVideoX or Mochi). | [V] https://github.com/huggingface/candle/tree/main/candle-examples/examples |
| **ONNX Runtime / DirectML** | I found no official ONNX export of Wan, LTX or Hunyuan [inf: none listed on their model pages]. DirectML has moved to "sustained engineering", and Windows ML is Microsoft's preferred path. | [3P] ONNX Runtime PR #25901 via https://learn.microsoft.com/en-us/windows/ai/new-windows-ml/supported-execution-providers |
| **Helper utility** (embedded Python + PyTorch + official repos or diffusers) | `torch-2.14.1+cu130` for Windows/Python 3.12 is a **1.99 GB download** (HEAD request to download.pytorch.org). Installed with its dependencies: 5–8 GB [inf]. AMD on Windows: official ROCm PyTorch exists only for RX 7000/9000 and some Ryzen AI APUs, needs Python 3.12, and "the entire ROCm stack is not yet supported on Windows". Start-up adds roughly 10–30 s of imports per process [inf]. | [V] wheel size; [3P] https://rocm.docs.amd.com/projects/radeon-ryzen/en/latest/docs/compatibility/compatibilityrad/windows/windows_compatibility.html |

**Recommendation:** use stable-diffusion.cpp as a downloaded, pinned and hash-checked sidecar. Use the CUDA 12 build on NVIDIA, Vulkan on AMD and Intel, and the CPU build only for stills. Hold the helper route for a model sd.cpp lacks. Note that sd.cpp ships a CUDA 12 build, not the newest CUDA that D16 asks for. [inf: acceptable for a sidecar; flag it in HARDWARE.md]

## 2. Open video models and their licences

| Model | Licence (quoted) | Commercial outputs? | App may download for user? | Smallest useful VRAM | Clip / resolution | Modes |
|---|---|---|---|---|---|---|
| **Wan 2.2 TI2V-5B** | "The models in this repository are licensed under the Apache 2.0 License." "We claim no rights over the your generated contents" [V] https://huggingface.co/Wan-AI/Wan2.2-TI2V-5B | Yes | Yes (Apache 2.0) | Official: "at least 24GB VRAM (e.g, RTX 4090)" in PyTorch [V]. GGUF Q8_0 is 5.4 GB and Q4_K_M 3.43 GB [V, file sizes on https://huggingface.co/QuantStack/Wan2.2-TI2V-5B-GGUF]. Fits 16 GB [inf]. | 1280×704, 24 fps; "5-second 720P video in under 9 minutes on a single consumer-grade GPU" [V] | T2V + I2V |
| Wan 2.2 A14B (T2V, I2V) | Apache 2.0 [V] https://huggingface.co/Wan-AI/Wan2.2-T2V-A14B | Yes | Yes | Official command "can run on a GPU with at least 80GB VRAM" [V]. Workable at 720p on a 4090 with FP8 and T5 offload [3P]. | 480p/720p, about 5 s | Separate T2V and I2V; two experts (high and low noise) |
| Wan 2.5 and later, incl. "Wan 3" | **No open weights.** Wan-AI's newest Hugging Face uploads are Wan2.2-Animate-2 and Wan-Dancer (2026); Wan 3 appears only as a paid API model (`wan3` on Runway). | — | — | — | — | [V] https://huggingface.co/Wan-AI; https://docs.dev.runwayml.com/guides/pricing/ |
| **LTX-2.3 / 2.5** (22B, with audio) | "LTX-2.x Community License". "Entities with annual revenues of at least $10,000,000 … are required to obtain a paid license". "Licensor claims no rights in the Output you generate" [V] https://github.com/Lightricks/LTX-2/blob/main/LICENSE-2_x | Yes, under $10M revenue | Yes, but we must pass the licence and its use restrictions to users (§3.1–3.2) | Q4_K_M transformer 14.3 GB, plus a Gemma 3 12B (2.3) or Gemma 4 12B (2.5) text encoder [V file sizes, https://huggingface.co/unsloth/LTX-2.3-GGUF]. Fits 24 GB; tight on 16 GB with offload [inf]. | Examples run 121 frames at 1920×1088 and up to 4K via upscalers; frames must be 8n+1 [V] https://huggingface.co/Lightricks/LTX-2.5 | T2V, I2V, first/last frame, synced audio |
| HunyuanVideo 1.5 (8.3B) | "THIS LICENSE AGREEMENT DOES NOT APPLY IN THE EUROPEAN UNION, UNITED KINGDOM AND SOUTH KOREA" [V] https://huggingface.co/tencent/HunyuanVideo-1.5 (LICENSE) | Yes, inside the territory; "Tencent claims no rights in Outputs" | Only inside the territory | "Minimum GPU Memory: 14 GB (with model offloading enabled)"; a 4090 makes a 480p I2V clip "within 75 seconds" (step-distilled) [V] | 480p/720p, 121 frames by default, 1080p upscaler | T2V + I2V |
| MiniMax-H3 (33B, video + stereo audio) | "Excluded Territories" means "the European Union, the United Kingdom, the Republic of Korea and the United States of America" [V] https://huggingface.co/MiniMaxAI/MiniMax-H3 (LICENSE) | Not in the US/EU/UK/KR without a separate licence; it also requires showing "MiniMax H3" in the UI | No, for a worldwide app | Not stated | 4–15 s, 768p (2K via regenerate), 24 fps [V] | T2VA, I2VA, up to 9 reference images |
| LingBot-Video (dense 1.3B; MoE 30B-A3B) | "licensed under the Apache 2.0 License" [V] https://huggingface.co/robbyant/lingbot-video-dense-1.3b | Yes | Yes | Not stated; 1.3B is small [inf] | 24 fps; "dedicated to embodied intelligence" (robotics focus) [V] | T2I, T2V, TI2V |
| CogVideoX 1.5-5B | `license: other` (CogVideoX licence; I did not read the full text) [V tag] https://huggingface.co/zai-org/CogVideoX1.5-5B | Unverified | Unverified | "diffusers BF16: from 10GB" [V] | 5 or 10 s at 16 fps [V] | T2V, I2V. Superseded; skip. |

**Offer rule** [inf]: offer Wan 2.2 and LingBot-Video by default. Offer LTX-2.x only after the user confirms their organisation earns under $10M a year, and show the licence. Do not offer HunyuanVideo 1.5 or MiniMax-H3, because the app cannot enforce territory limits.

## 3. Image models (stills, storyboards, references)

All of these run in stable-diffusion.cpp [V README]. A helper route is not needed.

| Model | Licence | Notes |
|---|---|---|
| **Z-Image-Turbo** (6B) | Apache 2.0 [V] https://huggingface.co/Tongyi-MAI/Z-Image-Turbo | "fits comfortably within 16G VRAM", 8 steps, strong photoreal; GGUF Q8_0 7.22 GB [V] |
| **FLUX.2 [klein] 4B** | "Open weights available for commercial use under the Apache 2.0 license" [V] https://huggingface.co/black-forest-labs/FLUX.2-klein-4B | "~13GB VRAM", text-to-image and **multi-reference editing** in one model [V] |
| **Qwen-Image**, **Qwen-Image-Edit-2509/2511** | Apache 2.0 [V] https://huggingface.co/Qwen/Qwen-Image, https://huggingface.co/Qwen/Qwen-Image-Edit-2511 | Edit models are the tool for "same character, new pose or scene" stills |
| Qwen-Image-2.1 | "FOR NON-COMMERCIAL PURPOSES ONLY" (Qwen Research License) [V] https://huggingface.co/unsloth/Qwen-Image-2.1 (LICENSE) | Exclude |
| FLUX.1-dev, FLUX.2 [klein] 9B | Non-commercial licences [V tags] https://huggingface.co/black-forest-labs/FLUX.1-dev | Exclude |
| FLUX.1-schnell | Apache 2.0 [V tag] | Older; fine as a fallback |
| FLUX.3 Image Klein | "FLUX Kommunity License" [V tag, gated]. Free commercial use reportedly applies only under $5M revenue [3P] https://venturebeat.com/ai/black-forest-labs-opens-flux-3-image-klein-weights-with-free-commercial-use-limited-to-smaller-businesses | Read the licence before offering it |
| SDXL | CreativeML OpenRAIL++ [V tag] https://huggingface.co/stabilityai/stable-diffusion-xl-base-1.0 | Commercial use allowed with use restrictions; dated quality |

## 4. Keeping characters and style consistent across shots

- **Works now (open models):** generate a reference still once, then edit it into each shot's first frame (FLUX.2 klein 4B multi-reference, or Qwen-Image-Edit), then animate each still with **image-to-video**. Wan 2.2 TI2V/I2V, LTX first/last frame and Hunyuan I2V all do this, and sd.cpp supports `--init-img` / `--end-img` [V wan.md, ltx2.md]. Image-to-video is more consistent than text-to-video because the first frame carries the appearance [3P, several guides, e.g. https://openart.ai/blog/consistent-characters-in-ai-video/].
- **Reference-to-video:** Wan2.1 VACE (Apache 2.0) and Wan2.2 VACE-Fun run in sd.cpp [V]. MiniMax-H3 takes up to 9 reference images [V] but its licence rules it out (§2). LTX advertises a reference-sheet "ingredients" feature [3P; vendor page did not load].
- **LoRA:** a per-character LoRA is the strongest lock, and sd.cpp loads LoRAs [V]. Training one is a Python job, which is a helper-route or render-helper task [inf].
- **Still unreliable** [inf, plus 3P research: https://arxiv.org/html/2604.03738v1 says robust multi-shot, multi-reference methods "remain limited"]: faces drift over 5 s of motion, hands and small props change between clips, and wardrobe drifts. Two characters interacting is harder still, and text inside the frame is unreliable (our rule already draws text in the motion engine). Plan on 2–4 takes per shot and a human pick.

## 5. Cloud video with the user's own key

| Service | Public API | Price unit | Third-party desktop use |
|---|---|---|---|
| OpenAI Sora | **Gone.** "The Sora 2 models and Videos API were shut down on September 24, 2026" [V] https://developers.openai.com/api/docs/models/sora-2 | — | — |
| Google (Gemini API) | Yes: Veo 3.1 family and Gemini Omni 1.2 Flash | Omni: about $0.07/s at 720p, billed as 5,792 tokens/s [V] https://aistudio.google.com/docs/pricing. Veo 3.1 Lite $0.05/s (720p) and $0.08/s (1080p); Fast $0.10–0.30/s; Standard $0.40–0.60/s [3P] https://benchlm.ai/media-pricing/veo | User's own key [inf]; terms not read in full |
| **Runway** | Yes, and it **aggregates** many models | $0.01 per credit. gen4.5 12 credits/s ($0.12/s); veo3.1 20–40; kling3.0_pro 12–17; wan3 5–20; seedance2_5 20–110; gemini_omni_flash_1.2 2–21 [V] https://docs.dev.runwayml.com/guides/pricing/ | Keys are "for your use only". Apps serving end users must show "Powered by Runway" [3P quote of Runway terms, https://runwayml.com/terms-of-use]. A user pasting their own key into a local app fits "own use" [inf] |
| Luma | "Dream Machine API" (text and image to video) exists [V] https://docs.lumalabs.ai/docs/api | Not found | Not checked |
| Kling | Available through Runway's API [V]; direct API not checked | — | — |
| Pika | Not checked | — | — |

**Recommendation** [inf]: one "Bring your own key" connector for **Runway** first, because it reaches the most models through one key. **Gemini API** comes second, because it also covers Lyria music. Store keys in the OS keychain (studio-publish already does this). Show the estimated cost before every batch.

## 6. Music

| Option | Licence | Size / speed | Runtime |
|---|---|---|---|
| **ACE-Step 1.5** | MIT. "You can strictly use the generated music for commercial purposes"; trained on licensed, royalty-free and synthetic data [V] https://huggingface.co/ACE-Step/Ace-Step1.5 | "less than 4GB of VRAM"; a full song "under 10 seconds on an RTX 3090" [V, vendor claim] | Python officially |
| **acestep.cpp** (native port) | MIT [V] https://github.com/ServeurpersoCom/acestep.cpp | Q8 turbo set: DiT 2.55 GB + LM-1.7B 1.98 GB + Qwen3-Embedding-0.6B 0.78 GB + VAE 0.34 GB = **5.65 GB**; the 4B LM is 4.46 GB [V file sizes, https://huggingface.co/Serveurperso/ACE-Step-1.5-GGUF] | C++17/GGML; "Runs on CPU, CUDA, ROCm, Metal, Vulkan"; Windows `buildcuda.cmd` / `buildvulkan.cmd`; last push 2026-11-17, 466 stars [V]. **Community port, not by ACE-Step** |
| MusicGen | **Still CC-BY-NC-4.0** (weights) [V] https://huggingface.co/facebook/musicgen-large | — | candle has it [V], but the licence excludes it |
| Stable Audio Open 1.0 / small | "stable-audio-community" / "stability-ai-community" licence (revenue-capped, I did not read the text) [V tag] https://huggingface.co/stabilityai/stable-audio-open-1.0 | — | Python |
| Lyria (Gemini API) | Paid API | "Lyria 3.5 (Full Song): $0.08 per song"; 30 s clip $0.04 [V] https://aistudio.google.com/docs/pricing | Cloud |
| Eleven Music API | "cleared for nearly all commercial uses"; paid subscribers; 3 s to 5 min [V] https://elevenlabs.io/docs/overview/capabilities/music | Also on Runway: `eleven_music_v2_5`, about 0.33 credits/s [V] | Cloud |

**Native vs helper for music:** acestep.cpp is about 5.7 GB of weights and one small program, works on every GPU vendor, and starts in seconds [inf]. The helper route is the official ACE-Step in embedded Python, which adds the torch download (~2 GB) and an AMD gap. **Recommend acestep.cpp**. Keep the curated library (D9) as the instant, offline default and the fallback if the port's sound does not match the Python original.

## 7. First experiments (one day each, on the RTX 4090 laptop)

**Video: Wan 2.2 TI2V-5B on stable-diffusion.cpp, CUDA build.**
- Downloads (about 13 GB):
  - `sd-master-79dc7ca-bin-win-cuda12-x64.zip` and `cudart-sd-bin-win-cu12-x64.zip` from https://github.com/leejet/stable-diffusion.cpp/releases (pin that commit).
  - `Wan2.2-TI2V-5B-Q8_0.gguf` (5.4 GB) from https://huggingface.co/QuantStack/Wan2.2-TI2V-5B-GGUF.
  - `umt5-xxl-encoder-Q8_0.gguf` (6.04 GB) from https://huggingface.co/city96/umt5-xxl-encoder-gguf.
  - `wan2.2_vae.safetensors` (about 1.4 GB [inf]) from https://huggingface.co/Comfy-Org/Wan_2.2_ComfyUI_Repackaged.
- Run the documented `-M vid_gen` command from `docs/models/wan.md` at 1280×704 with 121 frames, then at 832×480 with 81 frames. Use `--offload-to-cpu --vae-tiling` and `--temporal-tiling` if needed. Log wall time and peak VRAM from `nvidia-smi`.
- Use five prompts: a photoreal person, a cartoon character, a product on a table, a landscape, and I2V from a Z-Image-Turbo still.
- Repeat one prompt with the **Vulkan** build to get the AMD/Intel path's speed on the same card.
- **Pass:** a 5 s 720p clip in 10 minutes or less, and at least 3 of 5 clips the owner would put in a film.
- **Kill local-first:** over 20 minutes per clip, or fewer than 2 usable clips. Footage would then come from render helpers (the 24 GB desktop) and Runway, and LTX-2.3 Q4 would be tried on the desktop.

**Music: ACE-Step 1.5 on acestep.cpp, CUDA build.**
- Build with `buildcuda.cmd`. That needs the CUDA Toolkit and Visual Studio on the dev machine only; I did not check whether prebuilt Windows binaries exist.
- Downloads (5.65 GB) from https://huggingface.co/Serveurperso/ACE-Step-1.5-GGUF: `acestep-v15-turbo-Q8_0.gguf`, `acestep-5Hz-lm-1.7B-Q8_0.gguf`, `Qwen3-Embedding-0.6B-Q8_0.gguf`, `vae-BF16.gguf`.
- Generate three 90 s instrumentals from the owner's own direction ("high energy rock, deep bass on the reveals, no lulls") plus one track timed to an existing cut. Log time and VRAM, then rebuild with Vulkan and repeat one.
- **Pass:** the owner, listening blind, rates them at least as good as their Python ACE-Step tracks.

## Least certain
1. stable-diffusion.cpp's real speed on a 4090 for Wan 2.2 5B. No published number exists, and the only data point is a slow AMD run with the VAE on the CPU.
2. Whether acestep.cpp matches the Python ACE-Step 1.5's sound. It is a third-party port, and no one has compared the two by ear here.
3. The Veo per-second prices and Runway's third-party-app terms. Both come from third-party snapshots, not from pages I read in full.
