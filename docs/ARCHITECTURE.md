# Reelwright: architecture decisions

**Status:** working decisions, 2026-11-24. Each one names what would make us change it.
**Supersedes:** the stack sections (§5, §9, §11) of `Downloads/Delores-Video-Studio-Build-Plan.md`. That plan's agent design (§6) and publishing research (§16) still stand.
**Owner's constraints (2026-11-24):**
- Use a high-performance backend and frontend.
- No Electron and no Python.
- **Windows only for now, on any graphics hardware.** The owner, 2026-11-24: "3d should be in scope for users that don't have nvidia machines and need to render of an amd gpu, an intel arc, or even their cpu. Those should be options for local builds the bridge integration is the only thing that requires the nvidia gpu".
  - **Local rendering:** NVIDIA, AMD, Intel Arc or integrated graphics, or the CPU. 2D, voice and 3D must all work on each, at whatever speed the machine allows.
  - **Render helpers (the bridge):** NVIDIA only for now.
  - **Later, in the owner's order:** Intel and AMD helpers, NVIDIA on Linux, then Mac with Metal. Nothing below should close those off, but no work goes into them yet.
- Exactly one voice model, delivered with the app so users don't download it themselves, with **one fixed narrator at one fixed pace**. Users get no choice of voice or speed. See `VOICE.md`.
- Render helpers: RTX Bridge's SSH connection logic and Connection screen are built into the app (D15).

Labels used below: **[measured]** means checked on this machine or in this month's films. **[est]** means an estimate that a spike must confirm.

---

## The stack in one picture

```
┌──────────── Tauri 2 window ─────────────────────────────────────────┐
│  UI: SolidJS + TypeScript (no virtual DOM), Vite build              │
│  Draws the app's interface only. Never decodes or plays media.      │
│  ┌───────────────────────────────────────────────────────────────┐  │
│  │ Viewer / timeline thumbnails / scopes: pixels made by Rust    │  │
│  │ (GPU), shown through the path the M0 preview spike picks      │  │
│  └───────────────────────────────────────────────────────────────┘  │
└───────────────▲─────────────────────────────────────────────────────┘
                │ typed Tauri commands + events (tauri-specta)
┌───────────────┴──────────── Rust core (one process + workers) ──────┐
│ studio-core      project model, stage machine, undo, autosave        │
│ studio-agents    Claude (claude -p) and Codex (app-server) adapters  │
│ studio-mcp       engine tools the agents call (rmcp, stdio)          │
│ studio-motion    2D motion engine: Skia on the GPU + QuickJS scenes  │
│ studio-voice     Ming-3.0-tts in Rust (candle: CUDA / Metal / CPU)   │
│ studio-asr       whisper.cpp: word timings, voice checks, footage    │
│ studio-3d        Blender driver: shot specs, progress, slot locks    │
│ studio-render    job queue + render farm (local GPU + SSH helpers)   │
│ studio-media     ffmpeg sidecar, mixing, loudness (ebur128)          │
│ studio-gates     flicker, overlap, numbers, WER, loudness, palette   │
│ studio-library   SQLite index + tantivy full-text search             │
│ studio-publish   OAuth sign-in, OS keychain, platform uploads        │
│ studio-components  downloads, verifies and updates heavy parts       │
└─────▲──────────────▲─────────────────▲──────────────────▲────────────┘
      │              │                 │                  │
  Blender LTS     ffmpeg          claude / codex      SSH render helpers
  (external,      (external,      (user's own CLIs,   (a small worker
  official build) GPL, separate)  their own sign-in)  binary we install)
```

---

## D1. Rust for everything we write, except the UI layer

**Decision:** the core, workers, engines and tools are Rust. The interface is TypeScript running in the Tauri webview.

**Why:** process supervision, GPU work, file I/O and long jobs with no garbage-collection pauses. CodaClauda and PhaseForge already run on Rust, so session code and team know-how carry over.

**Would change if:** nothing foreseeable.

## D2. Tauri 2 shell with a SolidJS interface, and no media in the webview

**Decision:** Tauri 2 for the window, installers, updater, tray, deep links and keychain. SolidJS + TypeScript for the interface; it updates the screen directly, with no virtual DOM, so lists, cards and drag-and-drop stay fast. **The webview never decodes, plays or composites video.** Every frame in the viewer, timeline and scopes is produced by Rust on the GPU.

**Is Tauri right for Mac and Linux?**
- **macOS:** yes. WKWebView is Safari's engine, fast and well supported.
- **Linux:** this is where Tauri is weakest. Tauri still uses WebKitGTK on Linux, which has weaker video and WebGL support. Tauri's Chromium work is low-level bindings (`cef-rs`), not a shipping alternative [checked 2026-11-24].
  - We sidestep this by keeping all media out of the webview. WebKitGTK then only draws buttons, lists and text, which it does fine.
- **Precedent:** Cap, the open-source screen recorder and editor, ships on this stack: Tauri 2, a SolidJS interface, and a Rust + wgpu rendering pipeline.

**Rejected:**
- **Electron:** the owner's call, and not needed.
- **A fully native Rust interface (Slint, Iced, egui, GPUI):** these are faster at drawing, but slower to build a polished consumer interface with them (rich text editing, drag and drop, accessibility, sign-in flows). GPUI, Zed's framework, is the fastest but isn't a stable public library yet.

**Would change if:** the M0 preview spike can't show Rust-made frames smoothly inside a Tauri window on Linux. Then the viewer becomes a native child window, or the whole interface moves to Slint. The Rust core is unchanged either way.

## D3. No Python in the shipped app

> **Exception (the owner, 2026-11-24):** "You can add other utilities as needed if there are no workarounds for something." Rust and native code stay the default. Where something worth having has no native route (for example a music or video model that only runs under PyTorch), a helper utility is allowed under these conditions: it is a separate program downloaded as a verified component; the user never installs, configures or sees it; its license allows it; and the reason there was no workaround is written down next to it. Each such utility is named here when it is added. None has been added yet.

| Today (this month's films) | In the app |
|---|---|
| Ming voice through PyTorch (`tts_ming.py`) | **Ming ported to Rust with candle** (D6) |
| Whisper and alignment in Python | **whisper.cpp** via `whisper-rs` (C++ library, MIT) |
| `pyloudnorm`, numpy/scipy mixing and room tone | Rust: `ebur128`, our own mixer and DSP |
| Voice delivery checks (`v3_takes_qa.py`: pitch, pace, level) | Rust DSP (YIN pitch tracking, energy, pause detection) |
| ACE-Step music model | **No music model at runtime.** Ship an original library we generate offline (D9) |
| Node + headless Chrome capture of the 2D stage (`render_hq.mjs`) | **Rust 2D engine on Skia** (D4). No Node and no browser at render time |
| Blender scene scripts (`*.py` run by Blender) | Still Python, but **inside Blender's own embedded interpreter**. That's part of Blender, not a Python install. Users never see or install Python |

Python stays only as a **developer tool** in this repo: it produces reference outputs from the original PyTorch voice code so the Rust port can be tested against them. It is never packaged.

## D4. 2D motion graphics: a Rust engine on Skia

**Decision:**
- **Drawing:** Skia, through `skia-safe`, on the GPU (Direct3D on Windows, Metal on macOS, Vulkan on Linux), with a CPU fallback.
- **Scenes:** a JSON timeline with keyframes, plus small scene scripts in JavaScript run by an embedded QuickJS interpreter (`rquickjs`, a few MB).
  - The scripts only issue drawing commands; Skia draws.
  - Agents keep writing scene code in the language they're best at, and this month's `stage/projects/*.js` scenes can be ported.
- **Preview and final export use the same renderer and the same frame clock,** so what you preview is what you get.

**Why Skia over the alternatives:**
- The house look depends on glow, blur, gradients and crisp text at 4K. Skia has done all of these on the GPU for years; it is what Chrome uses to draw.
- Vello, the newer Rust-native renderer, doesn't yet have the blur and glow effects.
- Capturing through a headless browser would mean bundling Chromium, with frame timing we can't fully control.

**Would change if:** `skia-safe` builds become a problem on one OS. Vello is the fallback once it has blur filters.

## D5. 3D: Blender, downloaded from blender.org, driven by the core

**Decision:**
- **Install:** the official Blender LTS build, pinned to one version and checked against blender.org's published checksums, installed into the app's components folder.
- **How it runs:** the core launches it headless, passes it shot specs, reads its progress, and enforces this month's rules:
  - slot locks;
  - private copies per job;
  - an overlap check before rendering;
  - flicker scans after.
- **Templates:** the 3D scene templates (counter, shelves, network map, people) are `.blend` files plus parameter specs.

**Why download it instead of bundling it:** Blender is GPL. Fetching the official build means we don't redistribute it, and the user always gets a genuine, signed Blender.

### Rendering on any graphics hardware

The machine check picks the fastest device Blender supports on that PC, and the app always shows a time estimate before a render starts.

| Hardware | Eevee (the films' renderer) | Cycles (ray-traced hero shots) |
|---|---|---|
| NVIDIA RTX | yes | OptiX or CUDA |
| AMD Radeon | yes | HIP |
| Intel Arc or integrated | yes | oneAPI (Arc) |
| No usable GPU | needs a GPU; falls back to Cycles on the CPU | CPU |

- **Quality tiers follow the machine,** not the vendor: 4K60 on strong cards, 1080p30 by default on weak ones, with the choice shown to the user and overridable.
- **Speed is unmeasured outside NVIDIA.** This month's numbers (2 to 6 s per 4K frame) come from RTX 4090s. Spike S4 measures Intel Arc and CPU on the laptop, which has both. We have no AMD machine, so AMD stays untested until someone has one.
- **Long renders on slow machines** are what overnight mode and render helpers are for.

## D6. One voice model: Ming-3.0-tts-0.5B, in Rust

**Decision:** the app ships exactly one speech model, **Ming-3.0-tts-0.5B** from inclusionAI. Its code and weights are MIT-licensed [measured: model card and our setup receipt], so we may redistribute it. It runs through **candle** (Hugging Face's Rust ML framework), using CUDA on NVIDIA, Metal on Apple Silicon, and the CPU elsewhere.

**One narrator:** UK_Charlotte, a voice learned inside the weights, with the exact settings and pace of the owner's films (`VOICE.md`). The model's other voices are not exposed, and there is no voice cloning. The narrator's identity embedding ships as a constant, so the audio encoder and speaker encoder are never needed.

**What the model is made of** [measured from the weights file, 1.48B parameters in bf16, 2.96 GB]:

| Part | Parameters | Needed for |
|---|---|---|
| Language backbone (Qwen2.5-0.5B) | 494M | every voice |
| Audio VAE decoder (latents to waveform) | 361M | every voice |
| Flow-matching head (DiT) | 103M | every voice |
| Audio projection | 102M | every voice |
| Audio VAE encoder | 419M | not shipped |
| Speaker encoder (CAMPPlus, ONNX) | 28 MB file | not shipped |

The **built-in voices therefore need about 1.06B parameters, about 2.1 GB in bf16.**
- [est] About 1.1 GB if 8-bit weights keep the quality. We check that with transcription accuracy plus the owner's ear, never with transcription alone.

**Why candle:**
- It already implements Qwen2, the backbone.
- The other parts are standard transformer blocks.
- One code path covers CUDA, Metal and CPU.
- The result is a single native library, with no ONNX export to maintain.

**ONNX Runtime (`ort`)** is the fallback if a part won't port cleanly.

**Voice on non-NVIDIA machines:** candle has CUDA, Metal and CPU backends only. So AMD and Intel machines run the voice on the CPU at first. Spike S1 measures how fast that is. If it's too slow, ONNX Runtime with DirectML gives GPU speed on any Windows graphics card, and becomes the path for those machines.

**Risk:** this is the hardest item in the plan. Spike S1 must show that the Rust port sounds the same as PyTorch before anything else depends on it.

## D7. Transcription and timing: whisper.cpp

**Decision:** `whisper-rs` (whisper.cpp) for:
- word timings that drive cue-keyed animation;
- voice-take checks (did it say every word);
- transcripts for footage mode and library search.

**Why:** it's MIT-licensed, runs on CUDA, Metal or Vulkan, and needs no Python.

## D8. Encoding: ffmpeg as a separate program

**Decision:** a pinned ffmpeg build ships as a sidecar program. It includes x264, which is needed for the 4:2:2 10-bit H.264 masters that are the house standard.
- x264 is GPL, so ffmpeg stays a **separate executable** with its source offered, never linked into our binary.
- NVENC is used for fast previews where the GPU supports it.

## D9. Music without a music model

**Decision:**
- We generate a library of original tracks offline with ACE-Step (MIT), stems included, and ship them as a component.
- The core cuts, loops and ducks them to the edit.
- Users can also drop in licensed tracks, which get a rights check at publish time.

**Why:** the music model is 9.4 GB and Python-based [measured]; a curated library gives the same result with neither.

## D10. Heavy parts install automatically, not inside the installer

The owner asked whether the voice model can be bundled with the app. **It can, but it shouldn't be, and users won't be able to tell the difference.**

**What the user experiences:**
- They install one app.
- The first screen starts every download in the background, with one progress bar, while they connect their AI and set up a brand kit.
- 2D work is usable immediately. Voice is ready a few minutes later, and 3D after Blender lands.
- There is never a "download a model" step, and never a choice to make.

**Why not one big installer:**
1. **Every update would carry the weights.** Tauri's updater replaces the whole app, so a 5 MB fix would cost every user another 2+ GB. Components update on their own schedule, only when they change.
2. **Size limits.** GitHub caps release files at 2 GiB each, and Windows installer formats get unreliable above about 2 GB.
3. **Different machines need different parts:** CUDA libraries on NVIDIA, Metal on Macs, Blender per operating system. A single installer would ship all of them to everyone.
4. **Licensing.** Bundling Blender would make us its GPL redistributor. Fetching the official build doesn't.

**Components** [sizes est unless marked]:

| Component | Used for | Download | Host | When |
|---|---|---|---|---|
| App installer | everything | 40–60 MB | Marketplace / GitHub Releases | install |
| Voice core (Ming, built-in voices) | narration | 1.1–2.1 GB (2.1 GB measured at bf16) | Hugging Face (a DeloresAI org), mirrored on GitHub Releases | first launch, automatic |
| NVIDIA runtime libraries for the voice | GPU speed on NVIDIA | 0.3–0.8 GB | GitHub Releases (NVIDIA redistributables) | first launch, NVIDIA only |
| Transcription model (whisper base.en or small.en) | timing, checks, footage | 0.15–0.5 GB | Hugging Face | first launch |
| ffmpeg (with x264) | encoding | about 0.1 GB | GitHub Releases | first launch |
| Music library | soundtracks | about 0.3 GB | GitHub Releases | first launch |
| Blender LTS | 3D | about 0.4 GB download, about 1.2 GB installed | download.blender.org | first launch on 3D-capable machines, otherwise the first 3D film |
| 3D templates and people | 3D scenes | 0.3–0.6 GB | GitHub Releases | with Blender |

**First-run total:** about 3–4 GB on a 3D-capable NVIDIA machine; about 2 GB without 3D.

**Hosting cost: $0.** Hugging Face and GitHub Releases are free for public files, and every file is under 2 GiB. Cloudflare R2 has no download fees and is the fallback if either rate-limits us.

**How downloads stay safe:**
- The first release pins the component catalog: the component manager is built with the catalog's SHA-256 and accepts no other bytes, and the installer that carries both is admitted by its own SHA-256 (docs/RELEASE-KEYS.md). An ed25519 signature path, with the public key compiled in, remains for catalogs that ship apart from the app.
- **No rollbacks:** the manifest carries a version number that only goes up, each component's id, version, sizes and hashes, and the oldest app version it works with. The app remembers the newest manifest it has accepted and refuses an older one, even with a valid signature.
- **Size limits:** every file has a declared download size and unpacked size, and anything larger is refused. Redirects are followed only to hosts the manifest lists.
- **One complete set at a time:** a new set of components is switched in only after every file is verified, so an interrupted update leaves the previous working set in place.
- **A pinned catalog has no key to compromise.** If a signing key is used later and compromised, an app update ships a new key. The app updates through the Marketplace, which does not depend on that key.
- Every file has a SHA-256 hash and is verified before it is unpacked.
- Downloads use HTTPS only, are resumable, run in parallel and fall back to mirrors.
- Nothing runs from the download folder.
- An "offline pack" (one file with every component) can be imported for machines without internet. This comes later.

## D11. Agents: official harnesses, one stage per session

This is unchanged from the plan (§6):
- **Harnesses:** `claude -p` with stream-json, and `codex app-server` over JSON-RPC.
- **Film chats on Codex** (0.9.0) start it, one reply at a time, with `-c features.memories=false -c memories.generate_memories=false`. With memories on, Codex tidies them as it starts, in a thread of its own under the user's own Codex settings, which the chat doesn't show and the film can't undo; the first key stops that for the run (the second alone doesn't). The second keeps the film's thread out of the memories the user's own Codex makes later. The user's own Codex settings are left as they are. Any other thread Codex starts on its own is passed over: its work isn't shown and its questions are declined.
- **Sessions:** one stage, one session, one provider. Files are the only hand-off.
- **Review:** the reviewer runs on the other provider.
- **Tools:** engine tools are exposed over MCP (`rmcp`); agents never get raw access to credentials.

Reuse of CodaClauda's session code (`crates/coord-core`) is being agreed with the CodaClauda chat; see `docs/COORDINATION.md`.

## D12. Data

- **A project is a folder** with `project.json`, its stage files, a Git history for text and code, and media referenced by hash. See plan §10.
- **Library index:** SQLite (`rusqlite`), plus `tantivy` for full-text search over transcripts and scripts.
- **Secrets** go in the OS keychain (`keyring`), never in project files or logs.

## D13. Platform order

1. **Windows x64, any graphics hardware: the only target for now.** NVIDIA is measured, including 4K 3D [this month]. Intel and CPU rendering are measured in M0 on the laptop. AMD is in scope but stays unmeasured until we have an AMD machine.
2. **Render helpers:** NVIDIA on Windows first.
3. **Later, in this order:** Intel and AMD helpers, NVIDIA on Linux, then macOS with Metal.

Keep platform-specific code behind small modules so the later ports stay possible, but spend no time on them now.

## D14. Performance budgets (the app fails review if it misses these)

| What | Budget |
|---|---|
| App cold start to an interactive Home screen | under 1.5 s |
| Interface frame rate while jobs run | 60 fps, and jobs never block the interface thread |
| Preview: first frame after pressing play or scrubbing | under 300 ms |
| Preview playback | target: smooth playback at preview resolution; frames may drop. Unverified until S2 measures it |
| 2D export | at least real time at 4K60 on an RTX-class GPU [target; S2 measures it] |
| Voice | faster than real time on NVIDIA; usable on CPU [targets; S1 measures CPU, NVIDIA is unmeasured until a CUDA build exists] |
| Memory, app idle | under 300 MB |

## D15. Render helpers: RTX Bridge built in

**The owner, 2026-11-24:** "build in the ssh connection logic from rtx bridge directly in the app so users can offload tasks to other computers with strong Nvidia GPUs" and "We want the rtx bridge ui in the actual app to establish the ssh connection."

**Decision:** the **Machines** screen is RTX Bridge's Connection screen, adapted. Its connection code is copied from RTX Bridge (`delores88/nvidialink`, MIT, the owner's own app) into `crates/rw-bridge`, with provenance recorded for each piece.

**What carries over:**
- the system OpenSSH client, with strict host-key pinning (`StrictHostKeyChecking=yes`, `BatchMode=yes`);
- saved helper profiles that hold a *reference* to a key file, never the key;
- the test-connection flow and its plain-language error classification.

**What changes:**
- **Helpers are Windows PCs with NVIDIA RTX GPUs** running the Windows OpenSSH server, like the build PC. RTX Bridge targets a Linux DGX Spark with Docker. NVIDIA is a rule for helpers only; the user's own computer renders on whatever it has. Intel, AMD and Linux helpers come later.
- Dropped: Docker, relays, phone pairing and the Spark job scheduler.
- Added:
  - a GPU probe (`nvidia-smi`);
  - a small worker binary (`rw-worker`) installed on the helper;
  - per-GPU slot locks with a VRAM budget;
  - jobs that run in the foreground of a held-open SSH session and stream progress. Detached jobs died when the session closed; we measured that this month.

**Used for:** Blender renders first, then voice takes and 2D export on a helper's GPU.

## D16. The NVIDIA path uses the newest CUDA our library supports, and the app checks the hardware

See `HARDWARE.md`. In short: the NVIDIA build targets CUDA 13.4 today (13.5 exists, but the Rust GPU library does not support it yet); users install nothing and only need NVIDIA driver 580 or newer on a Turing-generation or newer card; and a hardware check on first launch, on the Machines screen and in the listing tells each user in plain words which path their computer will use.

## D17. One edit model: the film is data, every edit is a command

**The owner, 2026-11-24:** "we do need chat for prompting in case a user doesn't want to click anything at all" and "Enabling full edit via chat".

**Decision:** the project holds the film as data (scenes, sentences, elements with stable ids and names, timing, audio tracks, look and output settings). Every change to it is one **edit command**: a name, typed inputs, validation, and an exact inverse for undo. The commands are the only way to change a film.

- **One command set, four ways in:** the Director chat (through engine tools), the menus, the docks, and dragging in the player all issue the same commands. A command that has no tool cannot be added to a menu.
- **Each command says what it invalidates** (a sentence's take, a scene's render, the mix, the export), so only that work is redone.
- **Every command is recorded** in the project's history with who issued it (the user, or which session), which gives undo across user and studio edits and an audit trail.
- **Every setting carries who set it and whether it is pinned.** Auto mode lets the studio change unpinned settings; a value the user sets by hand in Manual mode is pinned and is changed only when the user asks (UX section 8, "Auto and Manual").
- **Order of building:** the command set and its tools come first (`crates/rw-core`), then the docks as views on them. Hand-editing docks for timeline, color and audio stay out of version 1; their commands do not.
