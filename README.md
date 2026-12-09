# Reelwright

A free Windows video studio you direct by chat. You describe the film, and your own Claude Code or Codex does the work on your PC: the script, motion graphics, 3D in Blender, the edit and the render. You watch it work, preview every piece before you commit to a render, and change anything by asking.

**Download:** [deloresai.com/apps/reelwright](https://deloresai.com/apps/reelwright) (Windows 10 or 11, 64-bit). Early access.

## What you need

- Windows 10 or 11 (64-bit).
- Claude Code or Codex, signed in with the plan you already have. No API key and no extra subscription. On first start Reelwright checks for Claude Code and links you to it if it's missing.
- On first launch, Reelwright downloads its film engine's parts (the narrator's voice model and FFmpeg), about 3 GB.
- Optional: Blender 4 or newer for editable 3D shots, an NVIDIA RTX graphics card for faster renders (without one it renders on the processor), and other Windows PCs on your network as render helpers.

## Getting started

1. Download and run the installer. It isn't code-signed yet, so Windows may ask first: choose **More info**, then **Run anyway**.
2. Open Reelwright. It finds the Claude Code or Codex on your PC and uses the sign-in you already have.
3. Make a new film, drop in your screen recordings, photos, logo and music, and describe what you want in the chat.
4. Preview it, change it by asking or by hand (look, sound, titles and the Blender animation itself), then render it in every shape you need: 16:9, vertical, square and 4:5.

You can also pick up a chat from your phone while your PC does the rendering.

## Editing by hand

- **Edit timeline:** the film's clips, sounds, titles and pictures on video and audio tracks under the player. Move, trim, split, ripple, roll and slip, add dissolves and markers, then preview the edit in the player or render it.
- **Transcript editing:** select words in a clip's transcript and delete them to cut them from the edit, or have Reelwright list filler words and long pauses for you to tick.
- **Other editors:** export the edit for DaVinci Resolve (OTIO), Final Cut Pro (FCPXML) or Premiere Pro (XML), or as a CMX 3600 EDL, and import any of those back.
- **Color:** in Look, color wheels for the shadows, midtones and highlights, curves, temperature and tint, sharpen and noise, your own .cube LUTs; beside it the Scopes dock shows one, two or three scopes side by side (waveform, RGB parade, vectorscope with a 2× zoom, and a histogram with luma) of the frame at the playhead, with its look.
- **Sound:** Voice in the Mixer cleans up speech in one click (noise reduction, a low cut, a three-band EQ, a compressor and a de-esser, levelled to -16 LUFS), each with its own control too, and Stems exports the edit's dialogue, music and effects.
- **Motion:** Fix steadies a shaky shot, changes a clip's speed with the pitch kept, and blurs faces, screens or number plates with boxes you place.
- **Graphics card:** on a PC with an NVIDIA card, **Use the graphics card** saves H.264 and HEVC on the card, and preview copies of footage the player can't open are made in the background.
- **On the timeline:** Look, Mixer and Fix change the clip selected on the Edit timeline, and Undo takes a change back.
- **The chat and you:** the film's chat sets every setting as a setting you can change. A value you set yourself is pinned and stays yours: if the chat changes it unasked, Reelwright puts it back and tells you. The chat never replaces your footage, and **Use the original** goes back to it.
- **Getting around:** the title bar switches between Edit, Library, Machines and Socials (Ctrl+1 to Ctrl+4), and **Back to** the film returns to it in one click. Esc closes the animation editor, and Reelwright reopens your last film when it starts.

## Source and license

This repository is the full source of Reelwright, under the [PolyForm Shield License 1.0.0](LICENSE). You may use it, change it and share it for free, including at work. You may not use it to offer a product that competes with Reelwright, and that includes reselling it. Third-party components keep their own licenses: each release lists them in its notices, and [PROVENANCE.md](PROVENANCE.md) covers code reused from other DeloresAI projects.

Pull requests aren't accepted; see [CONTRIBUTING.md](CONTRIBUTING.md). To report a problem, use **Help > Send a report** in the app.

## Building from source

Windows x64 with Rust (2024 edition), Node.js and the Tauri CLI. [tools/release/build.ps1](tools/release/build.ps1) builds the film-engine programs and the installer, and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the pieces fit together.

Copyright (c) 2026 Ben Van Dorn / DeloresAI.
