# Output settings, music, and looks beyond the explainer style

**The owner, 2026-11-24:** "We should be able to pick frame rate, resolution and bit rate like me telling you 4:2:2 4k 60fps but let users pick those things or have ai pick for them. We should have broad options for both video and audio. We should have a way to have it pick tracks or build tracks much like I've asked for as well. We should enable photo realness, cartoons, etc. not just the current style from past videos that are more informative. We want people to be able to make all manner of videos with a prompt"

Labels: **[built]** exists today, **[next]** is ordinary engineering on what exists, **[new]** is a new subsystem whose feasibility is being researched (`docs/GENERATORS.md`, in progress).

## 1. Output settings: say it, pick it, or let the app pick

**Three ways to set them, all ending in the same settings file in the project:**
1. **Say it:** "4K, 60 frames, 4:2:2 10-bit" in the prompt or the Director dock sets it.
2. **Pick it:** an Export dock with every option below.
3. **Let it pick ("Auto"):** the app chooses from where the film is going and what the machine can do, and shows what it chose and why in one line ("YouTube: 4K60, H.264, 45 Mbps, AAC 320 kbps, −14 LUFS"). Rules decide; the AI only chooses the destination when the user has not.

**Video options [next]** (all through the ffmpeg component):

| Setting | Choices |
|---|---|
| Frame size | 720p, 1080p, 1440p, 4K UHD, DCI 4K, 8K, or custom; landscape 16:9, vertical 9:16, square 1:1, portrait 4:5 |
| Frame rate | 23.976, 24, 25, 29.97, 30, 50, 59.94, 60, 120 |
| Codec and container | H.264, H.265 (HEVC), AV1, ProRes 422 and 4444, DNxHR; MP4, MOV, MKV, WebM |
| Color sampling and depth | 4:2:0, 4:2:2, 4:4:4; 8, 10 or 12 bit |
| Quality or size | constant quality (the default), a target bit rate, or a maximum bit rate; one-pass or two-pass |
| Encoder | software (best quality) or the graphics card's encoder (fastest): NVIDIA, Intel or AMD, where present |
| Color | Rec.709 now; HDR10 and HLG later |

**Audio options [next]:**

| Setting | Choices |
|---|---|
| Codec | AAC, Opus, MP3, FLAC, ALAC, WAV (16-bit, 24-bit, 32-bit float) |
| Sample rate and channels | 44.1, 48 or 96 kHz; mono or stereo; 5.1 later |
| Bit rate | 96 to 512 kbps for the lossy codecs |
| Loudness | −14 LUFS (streaming), −16 (web), −23 (EBU broadcast), −24 (US broadcast), or custom, with a true-peak limit |
| Extras | export stems separately (voice, music, effects); a captions file beside the film |

**Presets** bundle these: "Master (4K60 4:2:2 10-bit)", "YouTube 4K", "LinkedIn", "Vertical short", "Presentation", "Small file to send". Users can save their own. One film can export several at once.

**Honest limits to show the user:** the options a machine cannot produce are greyed out with the reason; H.264 4:2:2 10-bit encodes at about a third of real time at 4K60 on this laptop [measured in S2]; a bit rate too low for the frame size gets a warning before the export starts.

## 2. Music: pick tracks or build them

**Pick [next]:**
- **The app's library:** original tracks with stems, tagged by mood, tempo, energy and instruments.
- **Your own licensed tracks:** drop them in; the app records the license you state and reminds you at publish time.
- **How picking works:** the studio proposes three tracks against the cut and plays 15 seconds of each under the film. The user chooses by ear. The app then cuts the track to the film: beats on scene changes, a hit on each reveal, ducked under the voice, no dead stretches.
- Direction in words works: "high energy rock, deep bass on the reveals, no lulls".

**Build [new]:** generate an original track for this film, to its length and its beats.
- The owner's films used ACE-Step. It is a Python program, and the app ships no Python, so a no-Python way to run a music model has to be found or built. That is one of the research questions.
- Until then, "build" can be offered through a music service the user already pays for, where its terms allow.

## 3. Looks: all manner of videos, not only explainers

**A look** is the art direction of a film: explainer (the house style), photoreal, cartoon, clay, sketch, kinetic type, cinematic documentary, and more. The user names it in the prompt or picks it; a scene can override the film's look.

**Four ways a shot gets made.** The studio chooses per shot, and shows the time each will take:

| Shot source | Good for | Status |
|---|---|---|
| **Motion engine** (2D) | titles, charts, diagrams, captions, kinetic type | [built] |
| **Blender** (3D) with style presets | the explainer look [built in the films]; **photoreal** (path-traced materials and real-world lighting); **cartoon** (cel shading with outlines); clay; low-poly | photoreal and cartoon presets are [next] on the Blender driver |
| **Generated footage** from a text or image prompt | photoreal scenes, characters, places, painterly and animated styles that would take days to model | [new] |
| **Your own footage and photos** | you on camera, your product, your site | [next] (footage mode) |

**Rules that keep Reelwright's edge when footage is generated:**
- **Words and numbers are never generated.** Titles, captions, figures, charts, names and logos are always drawn by the motion engine on top of the shot. Generative models still get text and numbers wrong; this keeps every figure checkable against its source.
- **Generated shots are ingredients.** They enter the same timeline, with the same narrator, checks and export, so a film can mix looks.
- **Consistency:** a character, product or place is defined once (a reference image and description) and reused, so it looks the same in every shot. This is the hardest part of generated footage and is unproven here.
- **Every model's license is shown** and only models that allow commercial use of their output are offered.

**What generated footage costs** (from published comparisons of open models in 2026; unverified here):
- It needs a strong graphics card, roughly 16 to 24 GB, and takes on the order of a minute or more per few-second clip. A film is made of many clips.
- On weaker machines the choices are a render helper, or a video service the user already has an account with.
- The open models named most often are Wan 2.2, LTX-2, HunyuanVideo 1.5 and CogVideoX. Their licenses differ and must be read from the official pages before any is offered.

## 4. What this does to the plan
- **Output settings and music picking** are ordinary work on what exists and can follow the first end-to-end film directly.
- **Photoreal and cartoon through Blender** are presets on the Blender driver; they need the driver finished first (`spikes/s4-blender`).
- **Generated footage and generated music** are a new subsystem. The research in `docs/GENERATORS.md` decides which model to try first and how to run it without Python. Nothing is promised until one clip has been generated on this laptop by the app's own code.
- The order of work stays: first one short film end to end, then widen what kinds of film it can make.
