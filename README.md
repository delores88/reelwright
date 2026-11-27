# Reelwright

A free DeloresAI desktop app: describe the film you need, and a production team of Claude and Codex sessions builds it at broadcast quality on your own machines — narrated, captioned, real 3D, checked — then cuts and publishes every version you need.

- Stack: Rust core, Tauri 2 shell, SolidJS interface. No Electron, no Python. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
- Experience: [docs/UX.md](docs/UX.md).
- Plan: [docs/ROADMAP.md](docs/ROADMAP.md). Current phase: M0 spikes in `spikes/`.
- Coordination with CodaClauda and the DeloresAI Marketplace: [docs/COORDINATION.md](docs/COORDINATION.md).

Build output goes outside OneDrive: create a local `.cargo/config.toml` with `[build] target-dir = "<a folder outside OneDrive>"` (it is gitignored).
