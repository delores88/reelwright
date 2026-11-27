# Reelwright: Marketplace listing text and disclosures (0.4.7, early access)

**Status:** draft prepared overnight on 2026-11-25 for the lead's review, written against `main` at `ff7aab1`, and corrected the next night (interface slice 5, branch `claude/ui-slice5`) to what ships now: first launch downloads the narrator model and ffmpeg (3,118,262,289 bytes) and no Blender; microphone recording is included (the Recorder); direct posting to YouTube opens once Google approves Reelwright (its consent screen is in Testing and the desktop registration Google requires stays in the developer's private build), with guided export until then, and LinkedIn is guided export in this release; render helpers are early. Nothing here was uploaded, published or run, and the app was never launched. The manifest fields in `tools/release/manifest.template.json` and `tools/release/release-input.json` quote this file word for word. The Marketplace's own manifest schema accepted the result (section 8).

**Read "Ship gates" (section 6) before this text goes public.** A few sentences below depend on work outside the code: the Google and LinkedIn sign-in apps. (The component catalog no longer needs a publisher key or signature: the release pins it by SHA-256, docs/RELEASE-KEYS.md.) Each such sentence is tied to a gate.

Sources: the Marketplace checklist (`docs/inbox/4db3a2a1-8710-48f1-87c7-a8bcc8b7486c.md`), the Marketplace values answer (`docs/inbox/codex-marketplace-reelwright-values-20261125-01.md`), `docs/MARKETPLACE.md`, `docs/PUBLISHING.md`, `docs/ARCHITECTURE.md`, `docs/HARDWARE.md`, the `RESULT.md` files under `spikes/`, and the code.

## 1. Listing summary (one line, 179 of 240 characters)

> Make narrated films from a written brief with Claude. Your own Claude Code sign-in writes the script (Codex works too); narration and rendering run on your PC. Free, early access.

## 2. Description (manifest `description`, 6,126 of 12,000 characters)

Reelwright is a free Windows desktop app that turns a written brief, and the photos, video clips, audio and logos you drop in, into a finished film, with Claude writing and composing it. This is early access: expect rough edges.

What it does. You describe the film. Claude, through the Claude Code program and your own Claude subscription, writes the script and scene plan; Codex, through your ChatGPT plan, can write it instead. You read and approve the script before anything is voiced, and you choose which other steps (storyboard, voice, music, cut) stop for your review. Reelwright then narrates it with one built-in British English voice, renders 2D motion-graphics scenes and encodes a 60 fps MP4 with ffmpeg, all on your own computer, in the shape you pick: landscape 16:9 (1920x1080), vertical 9:16 for Shorts, TikTok and Reels (1080x1920), square 1:1 (1080x1080) or portrait 4:5 (1080x1350). Captions are optional: subtitle files (SRT and VTT), burned into the video, or both, timed to the narration by Windows' own English speech recognizer on your PC. Music: Claude or you can search openly licensed recordings on Wikimedia Commons through Openverse, or have your own Claude or Codex search Pixabay in a browser tab you can see and fetch the one track you pick. You can also import your own or licensed music, sound effects, ambience and Recorder clips. Each track's artist, license and page are recorded and credited in the post text. The mixer covers every sound: narration, music, effects, ambience and recordings, each with level, mute, solo and pan. Auto lowers everything under the narration and sets the loudness to -14 LUFS; Manual lets you set each track's start, trim and level changes by hand. You can listen to the mix before approving the music step, and remove tracks you no longer want. On the Publish card, Claude can draft post text for each destination you selected (title, description, hashtags, tags and chapters, each switchable, checked against that platform's length limit), which you edit before anything is posted. A Library keeps your films. If you change one line, only the affected narration and scenes are redone. A Recorder captures short microphone clips inside the app, for example how a name should sound; the microphone is on only while you record.

Your own files and free composition. Drop photos, video clips, audio, music, logos and fonts into a film (or drag them onto the app). Reelwright indexes them on your PC: length, size, a preview picture and a timed transcript of any speech. Claude then plans each scene freely around them: full-frame or picture-in-picture video and photos with slow pans and zooms, split screens, titles with words animated in one at a time, charts, logos and transitions, a clip's own sound, in 16:9, 9:16, 1:1 or 4:5. Looks, animation and a whole brand (palette, type from a bundled set of open-licensed fonts or your own, a vector logo, an intro and outro) are made by asking in chat, and saved looks and brands carry across films. A tool tray beside the chat offers quick-start prompts, short guided questions and standing preferences such as always vertical; everything it does is a message you could type yourself.

What you need. A Windows 11 PC with 8 GB of memory and about 8 GB of free disk, and the Claude Code program signed in with your Claude account (or, instead, the Codex app signed in with ChatGPT). On first start Reelwright checks that Claude Code is installed and signed in, shows its version, and links to Anthropic's install page if it is missing. Without Claude Code or Codex the script step cannot run. Getting music from Pixabay with Claude also needs Anthropic's Claude in Chrome browser extension; with Codex, its browser feature. Reelwright adds no charge, and your provider's usage limits apply. API keys are not used.

Setup. The installer carries the app and its film engine. On first launch Reelwright downloads the narrator voice model and ffmpeg: 3,118,262,289 bytes (about 3.1 GB). Blender is not included. The downloads come from the hosts listed under permissions, are checked against fixed SHA-256 hashes in a catalog that ships inside the installer, and are not scanned by the Marketplace. Narration runs on the processor, about 2.7 seconds per second of speech on a 16-core laptop and slower on weaker PCs. GPU narration is not working yet.

Early features. Render helpers: you can add other Windows PCs with NVIDIA RTX cards on your network, reached over SSH, and run test renders on them. Sending a film's own scenes to a helper is not part of this release. Publishing: direct posting to YouTube opens once Google approves Reelwright. Until then, Reelwright prepares the video and text and opens YouTube's upload page, where you post it yourself. LinkedIn, TikTok, Instagram, Facebook, X and Vimeo work the same way in this release. Once direct posting opens, you sign in on Google's own page, and nothing is uploaded until you review the destination, video and text on a review card and click Publish.

Updates. Reelwright checks deloresai.com for a newer approved release when it starts and once a day; you can turn this off in Settings. The check sends no account, file or usage information. You approve each update in your browser, Reelwright verifies the download, and it installs through ordinary Windows setup when you choose Install. Your films, components, settings and accounts stay where they are.

Reports. Help > Send a report gathers a small diagnostics file (the app and Windows versions, whether Claude Code and Codex are found and signed in, and the state of recent film jobs) and shows you every line of it first. It never contains your films, briefs, sign-ins or account names. Reelwright does not upload it: you attach it yourself on Reelwright's private report page on deloresai.com.

Not included yet: 3D scenes, screen recording, cutdowns and thumbnails and translated captions (0.3.2). Tags and subtitle files are not uploaded with a post; Reelwright tells you to add them on the platform's own page.

The Windows installer is unsigned. Windows SmartScreen may warn on first run.

*The last paragraph is added by `gen_release.mjs`: this one for an unsigned build (0.1.1), or "The Windows installer and all nine Reelwright programs are digitally signed." when the build is signed (`RW_SIGN_WINDOWS=1`). `manifest.template.json` holds the text without it; `release-input.json` and this section hold the generated text.*

## 3. How a reviewer can try the AI feature

**The AI feature.** A Claude session (or, instead, a Codex session) writes a film script and scene plan from a written brief, asks the user questions when the brief is thin or conflicts, and hands the result to local narration and rendering. The AI part is the writer session. Narration (Ming-3.0-tts-0.5B), motion rendering and encoding are local programs.

**What the reviewer needs**
- A Windows 11 PC with 8 GB of memory and about 8 GB of free disk, and an internet connection for first-launch setup (3,118,262,289 bytes, about 3.1 GB: the narrator model and ffmpeg).
- **One of:** the Claude Code program (`claude.exe`) signed in with a Claude account, or the Codex app or program signed in with ChatGPT. It is their own subscription. Reelwright supplies no keys, credits or test account.
- API keys are ignored on purpose. The app strips `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` and similar variables from the provider's environment (`crates/rw-agents/src/session.rs` lines 29 to 36) and refuses a Claude program that is not signed in with a Claude account (line 395).
- Nothing to buy from DeloresAI. The free-app rules are met: no trial, no paid unlock, no publisher-sold credits.

**Steps.** These come from the interface source and the slice 2 and 3 acceptance runs. I did not run them through the interface, because I was told never to launch the app.
1. Install Reelwright and start it. The Get the film engine screen lists the narrator model and ffmpeg with their sizes and sources; choose Download and wait until it finishes (Cancel keeps what arrived, Resume carries on).
2. In **Library**, choose **New film**.
3. In the composer, pick **Claude** or **Codex** and a model (the lists come from your signed-in program), then write a brief of two or three sentences. Example: "A 30-second film explaining why empty shelves point to a replenishment problem, for store managers. Three scenes."
4. The writer session runs. It may stop with a question card, for example when two figures disagree. Answer it. A measured script stage with a question used about 13,800 tokens on Claude and about 51,000 on Codex.
5. The script review opens. Read it, edit a line if you like, and choose **Approve script**. **Nothing is narrated or rendered before this click.**
6. Reelwright narrates, renders the 2D scenes and encodes the film. With the default review settings it stops once more at the cut: open Cut review from the card in the chat and choose **Approve cut** (Film > Review settings chooses which of the script, storyboard, voice, music and cut stop). In the integrated check, a 2.3-second one-scene film took 18 to 22 seconds from approval to a verified MP4 on a 16-core laptop. Narration costs about 2.7 seconds per second of speech there, so a one-minute film takes a few minutes of narration plus rendering. Play the result in Studio.
7. Edit one narration line and make again. Only that line's narration and its scene are redone (slice 2 acceptance).

**Without a sign-in.** The app shows a sign-in-needed card for that provider, sends nothing, and the script step does not run. The local parts still open: the Library, notes, script review of an existing script, the Machines screen. **A reviewer without a Claude or Codex subscription cannot exercise the AI feature**, and no sample project ships in 0.0.1-beta.1. The engine makes a film from a project folder that already holds an approved `script.json` without calling any provider (the integrated test did this with zero provider turns), but no menu path is built for that and I did not test it from the interface. Tell the Marketplace reviewers this plainly instead of promising a demo mode.

**Proof on file.** `spikes/s3-agents/RESULT.md` (both providers completed a live script stage with a question), `spikes/ui-slice2/RESULT.md` (brief to film through the app's own calls), `spikes/s9-integrated-sidecars/RESULT.md` (five-program film, 139 frames, decoded to the end).

## 4. Disclosures

One section per item of the Marketplace checklist. Quoted manifest text is marked with the field name.

### 4.1 Accounts, subscriptions and fees

| Service | Required? | Fee | Notes |
|---|---|---|---|
| Claude (Anthropic), through the Claude Code program | One of Claude or Codex is required for the script step | The user's own Claude subscription and its limits. Reelwright adds nothing | Claude account sign-in only |
| Codex (OpenAI), through the Codex app or program | The other half of that "one of" | The user's own ChatGPT plan and its Codex limits | ChatGPT sign-in only (`forced_login_method="chatgpt"`, `session.rs` line 802) |
| YouTube (Google) | Optional, publishing only | None from Reelwright. Google's API quota and YouTube's terms apply | Direct posting opens once Google approves Reelwright (gate G3). Until then Accounts shows YouTube as "Direct posting opens once Google approves Reelwright. Until then, Reelwright prepares the video and text and opens YouTube's upload page.", offers no Connect, and the Publish dock gives guided export |
| LinkedIn | Optional, publishing only | None from Reelwright. LinkedIn's API terms apply | No sign-in app in this release: guided export, and Accounts offers no Connect |
| TikTok, Instagram, Facebook, X, Vimeo | Not used | None | Export only. Reelwright makes no call to them |
| Hugging Face, GitHub | Not accounts. Anonymous downloads | None | Component hosts, section 5 (Blender is not included) |
| Render helpers | Optional | None | Other Windows PCs you own, with OpenSSH Server and an NVIDIA RTX card |

DeloresAI charges no model, compute or API fee. Local compute is the user's own PC. Reelwright creates no third-party account for the user.

### 4.2 Local editing, optional SSH/GPU helpers, and social publishing

| | Local film making | Optional render helpers (early) | Optional publishing (early) |
|---|---|---|---|
| What it does | Brief, script review, narration, 2D render, encode, Library, edits | Add another Windows PC with an NVIDIA RTX card and run a test render on it | Publish a finished film to YouTube or LinkedIn. Export for other sites |
| Who receives what | Nothing leaves the PC except the script step: your brief, script, notes, answers and attached files go to Anthropic (Claude) or OpenAI (Codex) through their own program | The helper program (`rw-worker.exe`, about 0.75 MB) and job files go to the helper over SSH. Result files come back, checked by size and SHA-256 | The video file, title, caption and your choices go to Google (YouTube) or LinkedIn. Account identifiers (channel ID and title, or member ID and name) are read at sign-in |
| When transfers begin | When you start the script step. The model list is fetched earlier and carries no film content | When you press a helper action (add, install worker, test render). Not in the background | Not at sign-in, not at review. The video leaves the PC only after you click **Publish** on a review card in the app. A session cannot press it |
| Retained where | In your folders. Provider retention is the provider's | On the helper in `%LOCALAPPDATA%\Reelwright\worker` until you remove the worker. Pins and profiles on this PC under `%LOCALAPPDATA%\Reelwright\bridge` | By YouTube or LinkedIn under your account. On this PC: a local record (`%LOCALAPPDATA%\Reelwright\Publishing\intents.sqlite`), a receipt in the film (`publishing\receipts`), and tokens in Windows Credential Manager |
| How you disconnect | Sign out in the Claude or Codex program. Reelwright holds no sign-in | Forget the helper, and optionally remove the worker. The SSH key you set up stays authorized on the helper until you remove it there | Disconnect the account in Reelwright. That deletes the account and its tokens from this PC. It does not call the provider's revoke endpoint, so also remove Reelwright from your Google or LinkedIn connected-apps page |
| Network | Internet for the script step and setup | Private addresses only (10/8, 172.16/12, 192.168/16, 169.254/16, 100.64/10). A public address is refused unless you explicitly allow that one helper (`crates/rw-bridge/src/net.rs`) | Internet, official HTTPS APIs only, redirects off, no proxy (`crates/rw-publish/src/transport.rs`) |

Social publishing as built (`crates/rw-publish`, `spikes/rw-publish/RESULT.md`):
- **YouTube** (once Google approves Reelwright; until then guided export). Google's installed-app sign-in with PKCE in your system browser (scopes `youtube.upload` and `youtube.readonly`). The channel is read back and must match the reviewed destination. Visibility, made-for-kids, altered or synthetic content and subscriber notification are your explicit choices, never defaults. The upload is resumable, and a receipt is written only after YouTube confirms the video.
- **LinkedIn.** Native PKCE sign-in (scopes `openid`, `profile`, `w_member_social`), Videos API upload, then one member post. Company pages are not built.
- **Other sites.** TikTok, Instagram, Facebook, X and Vimeo are manual. The video and caption are copied together into `publishing\manual` in the film and the site's own upload page is offered. Reelwright uses no browser automation and no passwords, cookies or profiles for any site (docs/PUBLISHING.md verdict).
- **Duplicates and failures.** A second click or an unresolved earlier dispatch stops a new upload. An ambiguous final LinkedIn post stops as "unknown" and needs a person to check the account.

### 4.3 File access

Manifest `permissions.filesystem`:
- Reads and writes the project folders you choose (default Videos\Reelwright) and the picture, audio and font files you import or attach.
- Stores downloaded components, settings, helper trust files and publishing records in Reelwright's own folders under %LOCALAPPDATA%.
- Writes each film's renders, narration and finished video inside that film's folder; exports publishing copies to publishing\manual there.
- Reads the SSH key file you point to for render helpers (not copied) and runs the system OpenSSH client.

Also true, and not a manifest field: the **microphone** is opened by the Recorder only while its timer runs (Record clip in the composer, the Recorder dock, or "Record how it should sound" in Voice review) and closed at Stop, Cancel or the time limit (`crates/rw-studio/src/recorder.rs`, `crates/rw-record`). Clips are 48 kHz mono WAV files in the film's `recordings` folder and leave the PC only if you attach one to a message. Windows asks for microphone permission the first time.

Also true, and not in the manifest for lack of room. Reelwright looks for its engine programs in its install folder and, if present, in fixed developer folders on the author's machine (`crates/rw-studio/src/tools.rs`, rule 5). It holds the engine programs open read-only while a film uses them. Attached files are copied into the film's attachment store, and the writer session can read only the files you attached (at most 32 files, 256 MiB, 64 KiB per read). It does not browse your disk.

### 4.4 Credentials

Manifest `permissions.credentials`:
- Reelwright holds no passwords or API keys. Claude and Codex keep their own sign-ins; API-key settings are ignored.
- If you connect YouTube or LinkedIn, sign-in tokens are kept in Windows Credential Manager and removed when you disconnect.
- Render helpers use an SSH key you point to; the key stays where it is.

Reelwright never sees a Claude or ChatGPT password or token, because the provider's own program holds it. The Publish step never hands a token to a Claude or Codex session. A session can only ask for a review card.

### 4.5 Network destinations

Section 5 is the audit. In short: component downloads (Hugging Face and GitHub; the three Blender hosts stay declared only because the catalog names Blender as an optional part, which this release never asks for) and, only if publishing is connected, the Google and LinkedIn APIs. The Claude and Codex programs make their own connections to Anthropic and OpenAI, and those hosts are deliberately not in the manifest list (section 5.1). Render helpers are reached by SSH at private addresses you type. The app window can load nothing from the internet: its content security policy allows only the app itself and its local media host (`app/src-tauri/tauri.conf.json` line 26).

### 4.6 Background activity and elevation

No administrator rights: the installer is per-user (`installMode: currentUser`, `tauri.conf.json` line 43). No Windows service, no scheduled task, no startup entry. Reelwright runs only while it is open; its update check (section 4.8) runs inside the app, when it starts and once a day while it stays open, and can be turned off in Settings > Updates. Child programs (writer, narrator, renderer, encoder) run only while a film is being made, in a Windows job so they stop with the app. On a render helper the worker runs only during a job, and jobs end with the SSH session (a known limit, `spikes/s7-bridge/RESULT.md`). Manifest: `elevation: false`, `backgroundServices: false`.

### 4.7 Downloaded models and executables

Fetched on first launch. The Marketplace does not scan them, and the listing says so.

| Component | Source (pinned) | Size | SHA-256 | License |
|---|---|---|---|---|
| Ming-3.0-tts-0.5B weights `model.safetensors` (manifest `models`) | `huggingface.co/inclusionAI/Ming-3.0-tts-0.5B`, revision `e5bd8da3...` | 2,959,055,504 B | `45c4d78d...d674c` | MIT. Safetensors, no pickle, no remote code |
| `campplus.onnx`, tokenizer and config files | same revision | 28,303,423 B and small files | `a6ac6a63...0d73` | **Not declared in the manifest. See section 7** |
| Blender 4.5.16 LTS | Not included: optional in the catalog, never requested by the app, and no longer in the manifest's `executableDownloads` | (398,426,797 B) | `e258e90a...0ce6` | GPL-3.0-or-later |
| ffmpeg 9.1 essentials with x264 (`executableDownloads`) | `github.com/GyanD/codexffmpeg` release 9.1 | 119,467,219 B | `b9bbbb3a...58fd` | GPL-3.0-or-later. Source offer needed |

First launch downloads every required part of the catalog (`components/vendor.windows-x64.json`, generation 3): the narrator's four files (2,998,795,070 B) and ffmpeg (119,467,219 B), **3,118,262,289 bytes** in all. The component manager (`crates/rw-components`) accepts only the catalog it was built with (its SHA-256 is compiled in, and the installer carries both; docs/RELEASE-KEYS.md), refuses older catalogs, checks every SHA-256 before unpacking, and switches in a complete set at once. Nothing is run from the download folder. The installer itself is not code-signed, so Windows SmartScreen may warn. **Not pinned and not downloaded in this release:** NVIDIA runtime libraries, a transcription model, a music library, 3D templates.

### 4.8 Updates and rollback

Reelwright has the DeloresAI native updater (`docs/UPDATER.md`), the same one CodaClauda and RTXBridge ship. When the app starts and once a day (Settings > Updates, on by default), it makes one anonymous request to deloresai.com's public catalog. If a newer accepted stable release exists, the app says so; nothing more happens without the user. The user approves the exact release in the browser (a code match and the terms), then chooses Download, then Install. The download is checked against two signed Marketplace envelopes, its size and its SHA-256. Install waits until no film job, Director message, publish upload, recording or render-helper action is running and nothing holds Reelwright's programs, then hands over to ordinary interactive Windows setup over the existing installation and reopens Reelwright. There is no silent install and no fallback to GitHub. Components change only through a new catalog, which arrives with a new app version, and switch in whole. This is the first release, so there is nothing to migrate or roll back to. Projects are plain folders that the installer never touches, and uninstalling leaves them and the downloaded components in place. Installing an older version over a newer one is not supported until a project-format version check exists. Manifest: `updater.mode: coordinated` (as CodaClauda 0.2.0 and RTXBridge publish it), `rollback.dataCompatible: true`, `backupRequired: false`.

### 4.9 Privacy and telemetry

Manifest `privacy`:
- *dataLeavesDevice:* Script step: your brief, the script and notes, your answers to the writer's questions and any files you attach (up to 32 files, 256 MB) go to the provider you chose, Anthropic (Claude) or OpenAI (Codex), through that provider's own program and sign-in, when you start that step. Listing models sends no film content. Narration, rendering and encoding run on your PC and send nothing. First-launch setup downloads components from the declared hosts and sends no project data. Render helpers: if you add one, the helper program and job files go to that computer over SSH, normally on your own network. Publishing is optional: after you sign in to YouTube (Google) or LinkedIn on their own pages and click Publish on a review card, the video, title, caption and your choices go to that service through its official API. TikTok, Instagram, Facebook, X and Vimeo are export only; Reelwright sends nothing to them. Microphone clips you record stay in the film's folder unless you attach them to a message. Update check: when Reelwright starts and once a day, unless you turn it off, it asks deloresai.com whether a newer approved release exists; the request carries only Reelwright's name and version. If you approve an update in your browser, the Marketplace records that approval with your DeloresAI account, as it does for any download, and delivers the installer. No film content or usage data is sent to DeloresAI.
- *retention:* Projects, scripts and finished films stay in folders you choose (default Videos\Reelwright) until you delete them; DeloresAI keeps no copy. Claude and Codex keep prompts and files under Anthropic's and OpenAI's own policies. A published video is kept by YouTube or LinkedIn under your account. Publishing keeps a local record and receipts on this PC and sign-in tokens in Windows Credential Manager until you disconnect the account; disconnecting removes them from this PC, and you revoke access at Google or LinkedIn separately. A render helper keeps the helper program and job files in Reelwright's folder on that PC until you remove them.
- *telemetry:* None. Reelwright sends no analytics, crash reports or usage data to DeloresAI or anyone else. Help > Send a report only saves a file you can read first; you choose whether to upload it on deloresai.com.

Checked in code: none of `reelwright.exe`, `rw-bridge`, `rw-worker`, `rw-studio`, `rw-core`, `rw-agents`, `rw-voice` or `rw-motion` has an HTTP client dependency (no `reqwest`, `ureq` or `hyper` in their own manifests or in the lock files of `rw-core`, `rw-agents`, `rw-voice` and `rw-motion`). The HTTP clients in the product source are in `rw-components` and `rw-publish`. Whether the Tauri runtime inside `reelwright.exe` uses `reqwest` itself is not determined (section 7).

## 5. Network destinations audit

**Method.** I searched `crates/` (every crate, shipped or not), `app/src-tauri`, `app/src`, `app/index.html`, `app/vite.config.ts`, `tools/release/` (`component-inventory.json`, `gen_release.mjs`, `src/`), `spikes/s5-components` and `spikes/s4-blender` for `http(s)://`, `ws(s)://` and bare hostnames, and read each hit. I also checked every Cargo manifest and lock file for HTTP client crates. Only `crates/rw-publish` has hostnames in code. The component hosts are data in the inventory and the catalog, because `crates/rw-components` has no URL in its code and fetches whatever an accepted catalog lists.

### 5.1 Hosts in the manifest (`permissions.domains`)

| Host | Where | Before | After |
|---|---|---|---|
| `deloresai.com` | `app/src-tauri/src/update_verify.rs` (`ORIGIN`) and `updates.rs`: the update check, approval requests and the approved installer download (`docs/UPDATER.md`) | no | **added** (the updater) |
| `huggingface.co` | `tools/release/component-inventory.json` lines 18, 24 (voice files) | yes | yes |
| `us.aws.cdn.hf.co` | Hugging Face redirect for the narrator model, measured 2026-11-25 by HEAD request (302 from huggingface.co, 2,959,055,504 bytes); region-dependent | no | added (measured) |
| `download.blender.org` | `component-inventory.json` lines 41, 46; `spikes/s5-components/blender.windows-x64.json` line 15 | yes | yes. Returns HTTP 403 to scripted clients |
| `mirrors.ocf.berkeley.edu` | `spikes/s5-components/blender.windows-x64.json` line 16 (signed fallback URL) | no | **added** |
| `mirror.clarkson.edu` | same file, line 17 | no | **added** |
| `github.com` | `component-inventory.json` line 57 (ffmpeg) | yes | yes |
| `release-assets.githubusercontent.com` | GitHub redirect for the ffmpeg archive, measured 2026-11-25 by HEAD request (302 from github.com, 119,467,219 bytes) | yes | yes (measured) |
| `cdn-lfs.hf.co`, `cas-bridge.xethub.hf.co`, `objects.githubusercontent.com` | assumed redirect targets; not seen in the measured chains | yes | removed 2026-11-25 |
| `www.googleapis.com` | `crates/rw-publish/src/youtube.rs` lines 9, 24, 42, 111; `oauth.rs` line 171 | no | **added** |
| `oauth2.googleapis.com` | `oauth.rs` lines 139, 285 | no | **added** |
| `api.linkedin.com` | `linkedin.rs` lines 16, 27, 88, 99, 126; `oauth.rs` line 176 | no | **added** |
| `www.linkedin.com` | `oauth.rs` line 140 (token); `linkedin.rs` line 61 (pre-signed upload under `/dms-uploads/`) | no | **added** |
| `api.anthropic.com` | no occurrence anywhere in the repo's code | yes | **removed** |
| `api.openai.com` | none | yes | **removed** |
| `chatgpt.com` | none | yes | **removed** |

**Why the three provider hosts were removed.** The repo contains no URL for them. The traffic is made by the user's own `claude` or `codex` program, whose real host list (sign-in, API and update hosts at Anthropic and OpenAI) cannot be read from this repo and is almost certainly longer than three entries. A short list would look exact and not be. The traffic is disclosed in prose instead (sections 4.2 and 4.9). If the lead prefers to declare them anyway, add them to `domains` in `component-inventory.json`, rerun `tools/release/gen_release.mjs`, and accept that I cannot vouch for the names.

### 5.2 Hosts found and deliberately not in the list

| Host | Where | Why not |
|---|---|---|
| `accounts.google.com` | `oauth.rs` line 43 | The sign-in page. The URL is shown for your browser to open after your Connect click, and Reelwright's process does not contact it |
| `www.linkedin.com/oauth/native-pkce/authorization` | `oauth.rs` line 45 | Same. The host is declared anyway for the other reasons above |
| `studio.youtube.com`, `x.com`, `www.tiktok.com`, `www.instagram.com`, `business.facebook.com`, `vimeo.com` | `types.rs` lines 21 to 27 | Upload pages offered for manual posting. Your browser opens them, and Reelwright does not contact them |
| `www.youtube.com` | `youtube.rs` line 105 | Builds a result link string only |
| `docs.x.com` | `types.rs` line 185 | A source note inside a JSON string |
| `127.0.0.1:<port>` | `oauth.rs` line 50 | Loopback sign-in callback, not a destination |
| `api.github.com`, `www.gyan.dev` | `component-inventory.json` lines 63, 64 | Evidence pointers for people and the release tool. The app never fetches them |
| `github.com/delores88/reelwright` | `gen_release.mjs` line 385; `tools/release/src/marketplace.rs` line 63 | Release tooling and manifest metadata, not the app |
| `schema.tauri.app`, `localhost:1420`, `rwmedia.localhost` | `app/src-tauri/tauri.conf.json` lines 2, 8, 26 | Schema URL, development server, and the app's own local media host |
| Helper addresses you type | `crates/rw-bridge/src/net.rs`; `ssh.rs` lines 379, 463, 475 | IPv4 literals reached by SSH (default port 22). They are not domain names, and the manifest accepts only domain names |
| `developer.download.nvidia.com` | `docs/HARDWARE.md` only | Planned NVIDIA runtime download. No pin and no code |
| Microsoft WebView2 and Windows services | not our code | The web view's own behavior, not determinable from this repo |

## 6. Ship gates: what the text above needs to be true

State on `claude/ui-slice5` (main at `6f5a151` and later merged in). The listing describes the release the lead decided on; each gate below must be met, or the matching sentence cut, before upload.

| Gate | Sentence it protects | State now |
|---|---|---|
| G1 Engine programs reach the user | "narrates, renders and encodes on your own computer" | **Met in code.** `tools/release/engine-programs.json` stages rw, rw-agents, rw-agent-mcp, rw-voice, rw-motion and now rw-pronounce in `<install>\bin\`; the slice 4 package (bf2e7b0) proved the first five in the expanded installer. rw-pronounce is in the list but **no package has been built with it yet** |
| G2 First-launch download is wired | "On first launch Reelwright downloads the narrator voice model and ffmpeg: 3,118,262,289 bytes" | **Wired; no key needed.** The Get the film engine screen drives the bundled `rw-components.exe` (slice 4). Since 2026-11-25 its release build pins the catalog's SHA-256 instead of needing a publisher key and signature (docs/RELEASE-KEYS.md), and `package.ps1` proves the staged manager accepts the staged catalog and refuses a changed one. Not yet shown: a package built this way and a real first-launch download on a clean install |
| G3 Publishing sign-in registered | the Publishing paragraph, the YouTube and LinkedIn integrations, four hosts | **Public build: guided export until Google approves (2026-11-25, branch claude/ui-wiring).** The Google client is registered, but Google's token endpoint requires the desktop client registration, which stays on Ben's laptop and only in the `build.ps1 -PrivateYouTubeClient` build. A copy without it shows YouTube as awaiting Google's approval, offers no Connect (the host refuses one too) and gives guided export; the private build keeps Connect. The Publishing paragraph, the YouTube integration and the feature line say so, word for word in LISTING.md, manifest.template.json and release-input.json. Earlier status: **Built; sign-in apps not registered.** Accounts and the Publish dock run on rw-publish; Connect refuses until `RW_YOUTUBE_CLIENT_ID` / `RW_LINKEDIN_CLIENT_ID` exist, and guided export works without them. The text now says so. No real sign-in or upload has happened. 2026-11-25: Codex will register the apps (Delores Google account, Ben's personal LinkedIn) once Ben approves in its chat. Google's Testing status limits YouTube Connect to listed test users until sensitive-scope verification (needs a Reelwright privacy notice); LinkedIn needs native PKCE enabled by LinkedIn, so it stays guided export for the first listing |
| G4 Blender decision | "Blender is not included" | **Decided: not included.** Removed from the manifest's `executableDownloads` and the text. The three Blender hosts remain in `permissions.domains` because the catalog still lists Blender as optional; delete them from `component-inventory.json` if the lead prefers |
| G5 Numbers in the description | "8 GB of memory and about 8 GB of free disk", "about 2.7 seconds per second of speech", "3,118,262,289 bytes" | Memory and disk are the manifest's existing `requirements`, not freshly measured. 2.7 s is measured on a 16-core Core Ultra 9 laptop (docs/HARDWARE.md). The byte count is the catalog's required parts |
| G6 Installer size | "The installer carries the app and its film engine" | The slice 4 package measured 15,094,959 bytes with five engine programs; rw-pronounce and the component manager add to it. The text gives no number |

## 7. What I could not determine

1. *(Settled since.)* **Where the component catalog comes from:** the installer (`bin\components\vendor.windows-x64.json`). It changes only with an app release, no host serves it, and `rw-components` has no URL of its own.
2. **The real redirect hosts** for Hugging Face and GitHub Releases. The four redirect entries come from the earlier release agent's expectation ("verify at first real download"). Nothing in this repo observed them.
3. **The Blender mirror list at release time.** The shipped catalog (`components/vendor.windows-x64.json`) lists download.blender.org and two mirrors for the optional Blender archive, which this release never requests. Re-check them before the app offers Blender.
4. **Undeclared files of the voice model.** The inventory pins `campplus.onnx` (28 MB, same host) and mentions `config.json`, `tokenizer.json` and others, but the manifest's `models` lists only `model.safetensors`. The app also needs the Charlotte anchor file (`UK_Charlotte_b3b81d99e2676f6e.json`), which no inventory entry or download covers. Whether these ship in the installer or are fetched is not decided anywhere I could find. If fetched, they need `models` entries, and I do not know the licenses of `campplus.onnx` or the anchor.
5. **Which hosts the Claude and Codex programs contact.** Not in this repo.
6. **Whether `reelwright.exe` uses the HTTP client that the Tauri crate pulls in** (`reqwest` appears under `tauri` in the root `Cargo.lock`). The app's own sources never call it and the window's policy blocks web access, but I did not inspect the linked binary.
7. *(Settled since.)* First launch opens the Get the film engine screen when the narrator's files or ffmpeg are missing; the user starts the download there (slice 4).
8. **Anything that needs a real account:** a live sign-in to Google or LinkedIn, a real upload, a real Claude or Codex run through the interface. None was possible overnight.
9. **The default Library folder on a clean PC.** It is `Videos\Reelwright` per `location.rs`. I did not test OneDrive-redirected Videos folders.

## 8. Validation

- The merged manifest (the `release-input.json` manifest plus placeholder repository, release and asset values) passed the Marketplace's own `manifestSchema` and `publicationArtworkIssues`. I ran them read-only from the pinned Marketplace checkout with the same Node call that `tools/release/src/marketplace.rs` uses. A negative check (300-character summary, malformed host) failed as expected.
- `tools/release/release-input.json` equals what `gen_release.mjs` writes from the template and inventory. I reproduced its manifest step with a script. I did not run the full generator, which needs a built installer.
- `cargo test` in `tools/release` and the secret scan results are in the lead's report.
- Slice 5 (no package build): `tools/release/manifest.template.json` and `release-input.json` carry the corrected description and feature notices word for word, ffmpeg is the only executable download, and `gen_release.mjs` computes the first-launch total from the signed catalog (3,118,262,289 bytes). `node --check` passed on `gen_release.mjs` and `provenance.mjs`; the Marketplace schema was not rerun on the changed text.
